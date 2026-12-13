//! Внеэкранный режим (OSR): Chromium отдаёт кадры текстурами видеокарты
//! (или в памяти, если общих текстур нет), страницу рисуем сами вместе с интерфейсом.
//! Ввод передаём в CEF вручную.

use super::engine::{AppEvent, Command, Engine, TabId};
use super::gpu::Gpu;
use super::{keys, platform};
use cef::osr_texture_import::shared_texture_handle::SharedTextureHandle;
use cef::*;
use std::collections::HashMap;
use std::ffi::c_int;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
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
    /// Текстура из запаса (`import_win::Pool`) занята, пока кадр жив.
    #[cfg(target_os = "windows")]
    _lease: Option<super::import_win::Lease>,
}

#[derive(Clone, Default)]
pub struct Popup {
    /// В координатах страницы, DIP.
    pub rect: Rect,
    pub frame: Option<Frame>,
}

/// Где страница вкладки: размер в DIP и левый верхний угол на экране, физические пиксели (для
/// контекстного меню, `<select>`, IME).
#[derive(Clone, Copy, Default, PartialEq)]
pub struct View {
    pub size: (i32, i32),
    pub origin: (i32, i32),
}

#[derive(Clone, Copy, Default, PartialEq)]
struct DisplayView {
    view: View,
    scale: f32,
    screen: Option<(Bounds, Bounds)>,
}

#[derive(Default)]
struct State {
    /// Вкладки в окне: активная или панели её разделения, у каждой своё место.
    views: HashMap<TabId, DisplayView>,
    /// Вся область страниц: под неё раскладывается страница, которой в окне нет (создана в фоне).
    area: View,
    scale: f32,
    /// Монитор окна и его рабочая область (без панели задач), DIP.
    screen: Option<(Bounds, Bounds)>,
    serial: u64,
    frames: HashMap<TabId, Frame>,
    popups: HashMap<TabId, Popup>,
    /// Границы символов набираемого через IME текста, DIP от угла страницы.
    composition: HashMap<TabId, Vec<Rect>>,
}

#[cfg(target_os = "windows")]
type Lease = Option<super::import_win::Lease>;
#[cfg(not(target_os = "windows"))]
type Lease = ();

/// x, y, ширина, высота.
pub type Bounds = [i32; 4];

fn rect(bounds: Bounds) -> Rect {
    let [x, y, width, height] = bounds;
    Rect { x, y, width, height }
}

/// Что изменилось в `Osr::set_views`.
pub struct ViewChange {
    /// У этих вкладок другой размер страницы: `was_resized`.
    pub resized: Vec<TabId>,
    /// Масштаб или монитор: `notify_screen_info_changed`.
    pub screen: Vec<TabId>,
}

#[derive(Clone)]
pub struct Device {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// Номер устройства в `gpu::Gpu`.
    pub generation: u64,
}

/// Сколько неудачных импортов общей текстуры подряд терпим, прежде чем перейти на кадры в памяти.
const IMPORT_FAILURES: u32 = 3;

pub struct Osr {
    /// Частота кадров страниц: частота монитора окна.
    frame_rate: AtomicI32,
    proxy: EventLoopProxy<AppEvent>,
    state: Mutex<State>,
    /// `None` — устройство потеряно, ждём новое.
    device: Mutex<Option<Device>>,
    /// Для новых страниц; на открытых меняется только пересозданием.
    shared_textures: AtomicBool,
    import_failures: AtomicU32,
    /// Сообщить в журнал о первом кадре на новом устройстве.
    announce_frame: AtomicBool,
    /// Что страница сделает с перетаскиваемым (`update_drag_cursor`), маска CEF.
    drag_operation: AtomicI32,
    /// Страница начала перетаскивание: данные и разрешённые операции ждут цикла окна.
    drag: Mutex<Option<(TabId, DragData, DragOperationsMask)>>,
    /// Для `PILOT_FRAME_LOG`: время приёма кадров страницы (нс) и их число с прошлого опроса.
    import_nanos: AtomicU64,
    import_count: AtomicU32,
    #[cfg(target_os = "windows")]
    pool: Mutex<super::import_win::Pool>,
}

impl Osr {
    pub fn new(
        device: Device,
        shared_textures: bool,
        frame_rate: i32,
        proxy: EventLoopProxy<AppEvent>,
    ) -> Arc<Self> {
        Arc::new(Self {
            frame_rate: AtomicI32::new(frame_rate),
            proxy,
            state: Mutex::new(State {
                scale: 1.0,
                ..Default::default()
            }),
            device: Mutex::new(Some(device)),
            shared_textures: AtomicBool::new(shared_textures),
            import_failures: AtomicU32::new(0),
            announce_frame: AtomicBool::new(false),
            drag_operation: AtomicI32::new(0),
            drag: Mutex::new(None),
            import_nanos: AtomicU64::new(0),
            import_count: AtomicU32::new(0),
            #[cfg(target_os = "windows")]
            pool: Mutex::default(),
        })
    }

    /// Микросекунды приёма кадров и их число с прошлого вызова.
    pub fn take_import_stats(&self) -> (u64, u32) {
        (self.import_nanos.swap(0, Ordering::Relaxed) / 1000, self.import_count.swap(0, Ordering::Relaxed))
    }

    fn count_import(&self, since: std::time::Instant) {
        self.import_nanos.fetch_add(since.elapsed().as_nanos() as u64, Ordering::Relaxed);
        self.import_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn frame_rate(&self) -> i32 {
        self.frame_rate.load(Ordering::Relaxed)
    }

    /// Возвращает `true`, если частота изменилась (открытым страницам — `set_windowless_frame_rate`).
    pub fn set_frame_rate(&self, frame_rate: i32) -> bool {
        self.frame_rate.swap(frame_rate, Ordering::Relaxed) != frame_rate
    }

    pub fn drag_operation(&self) -> i32 {
        self.drag_operation.load(Ordering::Relaxed)
    }

    pub fn set_drag_operation(&self, operation: i32) {
        self.drag_operation.store(operation, Ordering::Relaxed);
    }

    pub fn take_drag(&self) -> Option<(TabId, DragData, DragOperationsMask)> {
        self.drag.lock().unwrap().take()
    }

    pub fn shared_textures(&self) -> bool {
        self.shared_textures.load(Ordering::Relaxed)
    }

    /// Новое устройство после потери. Кадры старого недействительны: страницы перерисуются.
    /// Возвращает `true`, если общие текстуры пропали и открытые страницы надо пересоздать.
    pub fn set_device(&self, device: Device, shared_textures: bool) -> bool {
        {
            let mut state = self.state.lock().unwrap();
            state.frames.clear();
            for popup in state.popups.values_mut() {
                popup.frame = None;
            }
        }
        // Запас — текстуры прежнего устройства.
        #[cfg(target_os = "windows")]
        self.pool.lock().unwrap().clear();
        *self.device.lock().unwrap() = Some(device);
        self.import_failures.store(0, Ordering::Relaxed);
        self.announce_frame.store(true, Ordering::Relaxed);
        self.shared_textures.swap(shared_textures, Ordering::Relaxed) && !shared_textures
    }

    /// On exit, before the window's GPU device goes away: drops page frames, the texture pool and
    /// its fence. Released after `cef::shutdown`, the fence crashed in `D3D12Core.dll` on every exit.
    pub fn release_gpu(&self) {
        {
            let mut state = self.state.lock().unwrap();
            state.frames.clear();
            for popup in state.popups.values_mut() {
                popup.frame = None;
            }
        }
        #[cfg(target_os = "windows")]
        self.pool.lock().unwrap().clear();
        *self.device.lock().unwrap() = None;
    }

    /// Место каждой вкладки в окне (`panes`) и вся область страниц (`area`).
    pub fn set_views(&self, area: View, panes: &[(TabId, View)], tabs: impl Iterator<Item = TabId>, scale: f32, screen: Option<(Bounds, Bounds)>) -> ViewChange {
        let mut state = self.state.lock().unwrap();
        let sized = |view: View| View { size: (view.size.0.max(1), view.size.1.max(1)), ..view };
        let mut change = ViewChange { resized: Vec::new(), screen: Vec::new() };
        for id in tabs {
            let view = panes.iter().find(|(pane, _)| *pane == id).map_or(area, |(_, view)| *view);
            let display = DisplayView { view: sized(view), scale, screen };
            let previous = state.views.insert(id, display);
            if previous.is_none_or(|old| old.scale != scale || old.view.size != display.view.size) {
                change.resized.push(id);
            }
            if previous.is_none_or(|old| old.scale != scale || old.screen != screen) {
                change.screen.push(id);
            }
        }
        state.area = sized(area);
        state.scale = scale;
        state.screen = screen;
        change
    }

    /// Где IME рисует окно вариантов: символ `index` набираемого текста (или за последним), DIP.
    pub fn composition_caret(&self, tab: TabId, index: usize) -> Option<Rect> {
        let state = self.state.lock().unwrap();
        let bounds = state.composition.get(&tab)?;
        match bounds.get(index) {
            Some(rect) => Some(rect.clone()),
            None => bounds.last().map(|last| Rect { x: last.x + last.width, width: 1, ..last.clone() }),
        }
    }

    pub fn frame(&self, tab: TabId) -> Option<Frame> {
        self.state.lock().unwrap().frames.get(&tab).cloned()
    }

    pub fn popup(&self, tab: TabId) -> Option<Popup> {
        self.state.lock().unwrap().popups.get(&tab).cloned()
    }

    pub fn remove(&self, tab: TabId) {
        let mut state = self.state.lock().unwrap();
        state.views.remove(&tab);
        state.frames.remove(&tab);
        state.popups.remove(&tab);
        state.composition.remove(&tab);
    }

    /// Возвращает `false`, если кадр не открылся и его стоит запросить снова.
    fn import(&self, tab: TabId, popup: bool, info: &AcceleratedPaintInfo) -> bool {
        let Some(device) = self.device.lock().unwrap().clone() else {
            return true;
        };
        // `PILOT_IMPORT_FAIL=1`: проверка перехода на кадры в памяти.
        let result = if std::env::var_os("PILOT_IMPORT_FAIL").is_some() {
            Err("PILOT_IMPORT_FAIL".to_owned())
        } else {
            self.copy_shared(&device, info)
        };
        match result {
            Ok((texture, lease)) => {
                self.import_failures.store(0, Ordering::Relaxed);
                self.store(tab, popup, texture, lease);
                true
            }
            // Устройство потеряно: импорт не виноват, ждём новое.
            Err(_) if Gpu::is_lost(device.generation) => true,
            Err(error) => {
                crate::log!("shared texture import failed: {error}");
                let failures = self.import_failures.fetch_add(1, Ordering::Relaxed) + 1;
                if failures < IMPORT_FAILURES {
                    return false;
                }
                if failures == IMPORT_FAILURES && self.shared_textures.swap(false, Ordering::Relaxed) {
                    let _ = self.proxy.send_event(AppEvent::SharedTexturesFailed);
                }
                true
            }
        }
    }

    /// Копия общей текстуры кадра в свою.
    fn copy_shared(&self, device: &Device, info: &AcceleratedPaintInfo) -> Result<(wgpu::Texture, Lease), String> {
        // SAFETY (оба пути): кадр действителен до выхода из обработчика, копия забирается до
        // возврата. Устройство на том же адаптере, что GPU-процесс Chromium (`gpu::Gpu`).
        #[cfg(target_os = "windows")]
        {
            let mut pool = self.pool.lock().unwrap();
            if let Some(result) = unsafe { super::import_win::import(&device.device, &device.queue, info, &mut pool) } {
                return result.map(|(texture, lease)| (texture, Some(lease)));
            }
        }
        let handle = SharedTextureHandle::new(info);
        unsafe { handle.import_texture(&device.device, &device.queue) }
            .map(|texture| (texture, None))
            .map_err(|error| format!("{error:?}"))
    }

    /// Кадр в памяти (BGRA, без общих текстур): копируем в текстуру видеокарты.
    fn upload(&self, tab: TabId, popup: bool, pixels: &[u8], width: u32, height: u32) {
        let Some(Device { device, queue, .. }) = self.device.lock().unwrap().clone() else {
            return;
        };
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("CEF frame"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            size,
        );
        self.store(tab, popup, texture, None);
    }

    fn store(&self, tab: TabId, popup: bool, texture: wgpu::Texture, lease: Lease) {
        if self.announce_frame.swap(false, Ordering::Relaxed) {
            crate::log!("first page frame on the new device");
        }
        let mut state = self.state.lock().unwrap();
        state.serial += 1;
        #[cfg(not(target_os = "windows"))]
        let () = lease;
        let frame = Frame {
            texture,
            serial: state.serial,
            #[cfg(target_os = "windows")]
            _lease: lease,
        };
        if popup {
            state.popups.entry(tab).or_default().frame = Some(frame);
        } else {
            state.frames.insert(tab, frame);
        }
        drop(state);
        let _ = self.proxy.send_event(AppEvent::PageFrame(tab));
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
                let state = self.osr.state.lock().unwrap();
                let (width, height) = state.views.get(&self.tab).map_or(state.area, |v| v.view).size;
                *rect = Rect { x: 0, y: 0, width: width.max(1), height: height.max(1) };
            }
        }

        fn screen_info(&self, _browser: Option<&mut Browser>, info: Option<&mut ScreenInfo>) -> c_int {
            let Some(info) = info else {
                return 0;
            };
            let state = self.osr.state.lock().unwrap();
            let display = state.views.get(&self.tab);
            info.device_scale_factor = display.map_or(state.scale, |v| v.scale);
            // Без монитора Chromium считает экран размером со страницу: `<select>` у нижнего края
            // окна не раскрылся бы вниз за его пределы, `screen.width` врал бы сайтам.
            if let Some((screen, available)) = display.map_or(state.screen, |v| v.screen) {
                info.rect = rect(screen);
                info.available_rect = rect(available);
            }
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
            let display = state.views.get(&self.tab);
            let origin = display.map_or(state.area, |v| v.view).origin;
            let scale = display.map_or(state.scale, |v| v.scale);
            *screen_x = origin.0 + (view_x as f32 * scale).round() as c_int;
            *screen_y = origin.1 + (view_y as f32 * scale).round() as c_int;
            1
        }

        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: c_int) {
            if show == 0 {
                self.osr.state.lock().unwrap().popups.remove(&self.tab);
                let _ = self.osr.proxy.send_event(AppEvent::PageFrame(self.tab));
            }
        }

        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            if let Some(rect) = rect {
                self.osr.state.lock().unwrap().popups.entry(self.tab).or_default().rect = rect.clone();
            }
        }

        // Системный цикл перетаскивания запускаем из цикла окна, а не изнутри насоса CEF:
        // CEF разрешает закончить его позже (`drag_source_ended_at`).
        fn start_dragging(
            &self,
            _browser: Option<&mut Browser>,
            drag_data: Option<&mut DragData>,
            allowed_ops: DragOperationsMask,
            _x: c_int,
            _y: c_int,
        ) -> c_int {
            let Some(data) = drag_data else {
                return 0;
            };
            *self.osr.drag.lock().unwrap() = Some((self.tab, Clone::clone(data), allowed_ops));
            let _ = self.osr.proxy.send_event(AppEvent::StartDrag(self.tab));
            1
        }

        fn update_drag_cursor(&self, _browser: Option<&mut Browser>, operation: DragOperationsMask) {
            self.osr.set_drag_operation(sys::cef_drag_operations_mask_t::from(operation).0);
        }

        fn on_ime_composition_range_changed(
            &self,
            _browser: Option<&mut Browser>,
            _selected_range: Option<&Range>,
            character_bounds: Option<&[Rect]>,
        ) {
            let bounds = character_bounds.unwrap_or_default().to_vec();
            self.osr.state.lock().unwrap().composition.insert(self.tab, bounds);
            let _ = self.osr.proxy.send_event(AppEvent::ImeCaret(self.tab));
        }

        fn on_accelerated_paint(
            &self,
            browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            info: Option<&AcceleratedPaintInfo>,
        ) {
            let Some(info) = info else {
                return;
            };
            let since = std::time::Instant::now();
            let imported = self.osr.import(self.tab, type_ != PaintElementType::default(), info);
            self.osr.count_import(since);
            // Неподвижная страница второго кадра не пришлёт: просим его сами.
            if !imported {
                if let Some(host) = browser.and_then(|browser| browser.host()) {
                    host.invalidate(type_);
                }
            }
        }

        // Без общих текстур: нет видеокарты у Chromium или у нас, либо импорт не удался.
        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: c_int,
            height: c_int,
        ) {
            let (Ok(width @ 1..), Ok(height @ 1..)) = (u32::try_from(width), u32::try_from(height)) else {
                return;
            };
            if buffer.is_null() {
                return;
            }
            let len = width as usize * height as usize * 4;
            // SAFETY: CEF отдаёт буфер BGRA width×height, действительный до выхода из обработчика.
            let pixels = unsafe { std::slice::from_raw_parts(buffer, len) };
            let since = std::time::Instant::now();
            self.osr.upload(self.tab, type_ != PaintElementType::default(), pixels, width, height);
            self.osr.count_import(since);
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
    window: std::sync::atomic::AtomicUsize,
    page_focused: AtomicBool,
    /// Esc выводит страницу из полноэкранного режима, как в обычных браузерах.
    fullscreen: AtomicBool,
}

const VK_ESCAPE: i32 = 0x1B;

impl Keyboard {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            engine: OnceLock::new(),
            window: std::sync::atomic::AtomicUsize::new(0),
            page_focused: AtomicBool::new(false),
            fullscreen: AtomicBool::new(false),
        })
    }

    pub fn attach(&self, engine: Arc<Engine>) {
        let _ = self.engine.set(engine);
    }

    pub fn set_page_focused(&self, focused: bool) {
        self.page_focused.store(focused, Ordering::Relaxed);
    }

    pub fn set_window(&self, window: &winit::window::Window) {
        self.window.store(platform::hwnd(window) as usize, Ordering::Relaxed);
    }

    pub fn is_page_focused(&self) -> bool {
        self.page_focused.load(Ordering::Relaxed)
    }

    pub fn set_fullscreen(&self, fullscreen: bool) {
        self.fullscreen.store(fullscreen, Ordering::Relaxed);
    }

    /// `true` — сообщение отдано странице, winit его не увидит.
    pub fn handle(&self, msg: *const std::ffi::c_void) -> bool {
        let Some(engine) = self.engine.get().filter(|engine| engine.osr().is_some()) else {
            return false;
        };
        if !self.page_focused.load(Ordering::Relaxed) {
            return false;
        }
        let Some(key) = platform::key_message(msg).filter(|key| key.hwnd == self.window.load(Ordering::Relaxed)) else {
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
            let escape = event.windows_key_code == VK_ESCAPE && self.fullscreen.load(Ordering::Relaxed);
            if let Some(command) = command.or(escape.then_some(Command::ExitFullscreen)) {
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
