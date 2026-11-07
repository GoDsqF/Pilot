//! Внеэкранный режим (OSR, `--pilot-osr`): Chromium отдаёт кадры текстурами видеокарты,
//! страницу рисуем сами вместе с интерфейсом. Ввод передаём в CEF вручную.

use super::engine::{AppEvent, Engine, TabId};
use super::{keys, platform};
use cef::osr_texture_import::shared_texture_handle::SharedTextureHandle;
use cef::*;
use std::collections::HashMap;
use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use winit::event_loop::EventLoopProxy;

pub const EVENTFLAG_SHIFT_DOWN: u32 = 2;
pub const EVENTFLAG_CONTROL_DOWN: u32 = 4;
pub const EVENTFLAG_ALT_DOWN: u32 = 8;
pub const EVENTFLAG_LEFT_MOUSE_BUTTON: u32 = 16;
pub const EVENTFLAG_MIDDLE_MOUSE_BUTTON: u32 = 32;
pub const EVENTFLAG_RIGHT_MOUSE_BUTTON: u32 = 64;

/// Последний кадр вкладки или её всплывающего виджета (`<select>`).
#[derive(Clone)]
pub struct Frame {
    pub texture: wgpu::Texture,
    /// Растёт с каждым кадром: по нему видно, что текстуру egui пора обновить.
    pub serial: u64,
}

#[derive(Clone, Default)]
pub struct Popup {
    /// В координатах страницы, DIP.
    pub rect: Rect,
    pub frame: Option<Frame>,
}

#[derive(Default)]
struct State {
    /// Размер области страницы в DIP: один на все вкладки, видна только активная.
    view: (i32, i32),
    /// Левый верхний угол страницы на экране, физические пиксели (для контекстного меню).
    origin: (i32, i32),
    scale: f32,
    serial: u64,
    frames: HashMap<TabId, Frame>,
    popups: HashMap<TabId, Popup>,
}

pub struct Osr {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub frame_rate: i32,
    proxy: EventLoopProxy<AppEvent>,
    state: Mutex<State>,
}

impl Osr {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, frame_rate: i32, proxy: EventLoopProxy<AppEvent>) -> Arc<Self> {
        Arc::new(Self {
            device,
            queue,
            frame_rate,
            proxy,
            state: Mutex::new(State {
                scale: 1.0,
                ..Default::default()
            }),
        })
    }

    /// Возвращает `true`, если размер страницы изменился (CEF надо сообщить `was_resized`).
    pub fn set_view(&self, size: (i32, i32), origin: (i32, i32), scale: f32) -> bool {
        let mut state = self.state.lock().unwrap();
        let size = (size.0.max(1), size.1.max(1));
        let changed = state.view != size || state.scale != scale;
        state.view = size;
        state.origin = origin;
        state.scale = scale;
        changed
    }

    pub fn frame(&self, tab: TabId) -> Option<Frame> {
        self.state.lock().unwrap().frames.get(&tab).cloned()
    }

    pub fn popup(&self, tab: TabId) -> Option<Popup> {
        self.state.lock().unwrap().popups.get(&tab).cloned()
    }

    pub fn remove(&self, tab: TabId) {
        let mut state = self.state.lock().unwrap();
        state.frames.remove(&tab);
        state.popups.remove(&tab);
    }

    fn store(&self, tab: TabId, popup: bool, texture: wgpu::Texture) {
        let mut state = self.state.lock().unwrap();
        state.serial += 1;
        let frame = Frame {
            texture,
            serial: state.serial,
        };
        if popup {
            state.popups.entry(tab).or_default().frame = Some(frame);
        } else {
            state.frames.insert(tab, frame);
        }
        drop(state);
        let _ = self.proxy.send_event(AppEvent::PageFrame);
    }
}

pub fn render_handler(osr: Arc<Osr>, tab: TabId) -> RenderHandler {
    PilotRenderHandler::new(osr, tab)
}

wrap_render_handler! {
    struct PilotRenderHandler {
        osr: Arc<Osr>,
        tab: TabId,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let (width, height) = self.osr.state.lock().unwrap().view;
                *rect = Rect { x: 0, y: 0, width: width.max(1), height: height.max(1) };
            }
        }

        fn screen_info(&self, _browser: Option<&mut Browser>, info: Option<&mut ScreenInfo>) -> c_int {
            let Some(info) = info else {
                return 0;
            };
            info.device_scale_factor = self.osr.state.lock().unwrap().scale;
            1
        }

        fn screen_point(
            &self,
            _browser: Option<&mut Browser>,
            view_x: c_int,
            view_y: c_int,
            screen_x: Option<&mut c_int>,
            screen_y: Option<&mut c_int>,
        ) -> c_int {
            let state = self.osr.state.lock().unwrap();
            let (Some(screen_x), Some(screen_y)) = (screen_x, screen_y) else {
                return 0;
            };
            *screen_x = state.origin.0 + (view_x as f32 * state.scale).round() as c_int;
            *screen_y = state.origin.1 + (view_y as f32 * state.scale).round() as c_int;
            1
        }

        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: c_int) {
            if show == 0 {
                self.osr.state.lock().unwrap().popups.remove(&self.tab);
                let _ = self.osr.proxy.send_event(AppEvent::PageFrame);
            }
        }

        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            if let Some(rect) = rect {
                self.osr.state.lock().unwrap().popups.entry(self.tab).or_default().rect = rect.clone();
            }
        }

        fn on_accelerated_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            info: Option<&AcceleratedPaintInfo>,
        ) {
            let Some(info) = info else {
                return;
            };
            let handle = SharedTextureHandle::new(info);
            // SAFETY: кадр действителен до выхода из обработчика; копия забирается до возврата.
            // Устройство wgpu создано на адаптере по умолчанию — том же, что у GPU-процесса Chromium.
            if let Ok(texture) = unsafe { handle.import_texture(&self.osr.device, &self.osr.queue) } {
                let popup = type_ != PaintElementType::default();
                self.osr.store(self.tab, popup, texture);
            }
        }
    }
}

pub fn cursor_icon(cursor: CursorType) -> egui::CursorIcon {
    use egui::CursorIcon as Icon;
    use sys::cef_cursor_type_t::*;
    match sys::cef_cursor_type_t::from(cursor) {
        CT_HAND => Icon::PointingHand,
        CT_IBEAM => Icon::Text,
        CT_VERTICALTEXT => Icon::VerticalText,
        CT_WAIT => Icon::Wait,
        CT_PROGRESS => Icon::Progress,
        CT_HELP => Icon::Help,
        CT_CROSS => Icon::Crosshair,
        CT_CELL => Icon::Cell,
        CT_CONTEXTMENU => Icon::ContextMenu,
        CT_ALIAS => Icon::Alias,
        CT_COPY => Icon::Copy,
        CT_MOVE => Icon::Move,
        CT_NODROP | CT_NOTALLOWED => Icon::NotAllowed,
        CT_NONE => Icon::None,
        CT_GRAB => Icon::Grab,
        CT_GRABBING => Icon::Grabbing,
        CT_ZOOMIN => Icon::ZoomIn,
        CT_ZOOMOUT => Icon::ZoomOut,
        CT_EASTRESIZE => Icon::ResizeEast,
        CT_WESTRESIZE => Icon::ResizeWest,
        CT_NORTHRESIZE => Icon::ResizeNorth,
        CT_SOUTHRESIZE => Icon::ResizeSouth,
        CT_NORTHEASTRESIZE => Icon::ResizeNorthEast,
        CT_NORTHWESTRESIZE => Icon::ResizeNorthWest,
        CT_SOUTHEASTRESIZE => Icon::ResizeSouthEast,
        CT_SOUTHWESTRESIZE => Icon::ResizeSouthWest,
        CT_EASTWESTRESIZE | CT_COLUMNRESIZE => Icon::ResizeHorizontal,
        CT_NORTHSOUTHRESIZE | CT_ROWRESIZE => Icon::ResizeVertical,
        CT_NORTHEASTSOUTHWESTRESIZE => Icon::ResizeNeSw,
        CT_NORTHWESTSOUTHEASTRESIZE => Icon::ResizeNwSe,
        CT_MIDDLEPANNING | CT_EASTPANNING | CT_NORTHPANNING | CT_NORTHEASTPANNING
        | CT_NORTHWESTPANNING | CT_SOUTHPANNING | CT_SOUTHEASTPANNING | CT_SOUTHWESTPANNING
        | CT_WESTPANNING | CT_MIDDLE_PANNING_VERTICAL => Icon::AllScroll,
        _ => Icon::Default,
    }
}

/// Клавиатура страницы в OSR: сырые сообщения Windows до winit (как osr_window_win в cefclient),
/// иначе раскладки, AltGr и повторы не передать точно. Горячие клавиши браузера — до страницы.
pub struct Keyboard {
    engine: OnceLock<Arc<Engine>>,
    page_focused: AtomicBool,
}

impl Keyboard {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            engine: OnceLock::new(),
            page_focused: AtomicBool::new(false),
        })
    }

    pub fn attach(&self, engine: Arc<Engine>) {
        let _ = self.engine.set(engine);
    }

    pub fn set_page_focused(&self, focused: bool) {
        self.page_focused.store(focused, Ordering::Relaxed);
    }

    /// `true` — сообщение отдано странице, winit его не увидит.
    pub fn handle(&self, msg: *const std::ffi::c_void) -> bool {
        let Some(engine) = self.engine.get().filter(|engine| engine.osr().is_some()) else {
            return false;
        };
        if !self.page_focused.load(Ordering::Relaxed) {
            return false;
        }
        let Some(key) = platform::key_message(msg) else {
            return false;
        };
        if key.system_command {
            return false;
        }
        let event = key.event;
        if event.type_ == KeyEventType::RAWKEYDOWN {
            let flag = |mask: u32| event.modifiers & mask != 0;
            let command = keys::from_virtual_key(event.windows_key_code).and_then(|vk| {
                keys::shortcut(
                    flag(EVENTFLAG_CONTROL_DOWN),
                    flag(EVENTFLAG_SHIFT_DOWN),
                    flag(EVENTFLAG_ALT_DOWN),
                    vk,
                )
            });
            if let Some(command) = command {
                engine.send(command);
                return true;
            }
            // Без winit WM_CHAR сам не появится.
            platform::translate_message(msg);
        }
        if let Some(host) = engine.active_browser().and_then(|browser| browser.host()) {
            host.send_key_event(Some(&event));
        }
        true
    }
}
