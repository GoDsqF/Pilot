//! Окно приложения: цикл событий winit, насос CEF, отрисовка и (в OSR) ввод для страницы.

use super::engine::{AppEvent, Command, Engine, TabId};
use super::gfx::{Gfx, PageSlot};
use super::osr::{self, Keyboard};
use super::platform;
use super::session::Store;
use super::ui::{BACKGROUND, PageGeometry, PageLayers, Sidebar, Tuning, resolve_input};
use cef::{ImplBrowser as _, ImplBrowserHost as _, MouseButtonType, MouseEvent, Rect, do_message_loop_work};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::window::WindowId;

/// CEF просит вызывать насос и без запроса: так делает эталонный cefclient.
const MAX_PUMP_INTERVAL: Duration = Duration::from_millis(33);
const SESSION_SAVE_DELAY: Duration = Duration::from_secs(2);
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
const WHEEL_NOTCH: f32 = 120.0;

#[derive(Clone, Copy, PartialEq)]
enum Placement {
    Hidden,
    Shown([i32; 4]),
}

/// OSR, переход Ctrl+S: снимок «до» и кадр итоговой ширины «после», смешанные по пути.
struct Morph {
    before: osr::Frame,
    /// Кадр итоговой ширины и когда пришёл первый такой.
    after: Option<(osr::Frame, Instant)>,
    /// Итоговая ширина раскладки, пиксели.
    target: u32,
    /// Пройденная доля пути на прошлом кадре (1 — движение закончилось).
    progress: f32,
    /// Итоговая область страницы, точки.
    final_rect: egui::Rect,
    /// Когда закончилось движение: «после» может ещё проявляться.
    settled: Option<Instant>,
}

/// Сколько ждать кадр «после» после остановки, если Chromium не успевает.
const MORPH_TIMEOUT: Duration = Duration::from_millis(1500);

impl Morph {
    fn new(before: osr::Frame) -> Self {
        Self { before, after: None, target: 0, progress: 0.0, final_rect: egui::Rect::NOTHING, settled: None }
    }

    fn update(&mut self, latest: osr::Frame, now: Instant) {
        if latest.texture.width().abs_diff(self.target) > 1 {
            return;
        }
        let arrived = self.after.as_ref().map_or(now, |(_, arrived)| *arrived);
        self.after = Some((latest, arrived));
    }

    fn after_alpha(&self, tuning: &Tuning, now: Instant) -> f32 {
        let Some((_, arrived)) = &self.after else {
            return 0.0;
        };
        let late = tuning.late_fade_seconds();
        let ramp = if late > 0.0 { ((now - *arrived).as_secs_f32() / late).min(1.0) } else { 1.0 };
        tuning.blend_at(self.progress).min(ramp)
    }

    /// Разворот посреди перехода: «до» — то, что сейчас преобладает на экране.
    fn reverse(&mut self, tuning: &Tuning) {
        let shown = self.after.take().filter(|_| tuning.blend_at(self.progress) > 0.5);
        if let Some((after, _)) = shown {
            self.before = after;
        }
        self.target = 0;
    }
}

/// OSR: мышь над страницей — состояние, которое CEF ждёт от окна.
#[derive(Default)]
struct PagePointer {
    /// Точки egui = DIP страницы.
    pos: Option<egui::Pos2>,
    inside: bool,
    /// Кнопка нажата над страницей: до отпускания события идут ей, даже вне её.
    captured: bool,
    buttons: u32,
    keys: u32,
    last_click: Option<(Instant, egui::Pos2, MouseButton, i32)>,
    cursor: Option<egui::CursorIcon>,
}

pub struct Shell {
    /// Страницы рисуем сами (`--pilot-osr`), иначе это дочерние окна CEF.
    osr: bool,
    keyboard: Arc<Keyboard>,
    pointer: PagePointer,
    /// Область страницы в точках egui на последнем кадре.
    page_area: egui::Rect,
    /// Под какой размер Chromium раскладывает страницу (в переходе Ctrl+S — итоговый).
    layout_area: egui::Rect,
    morph: Option<Morph>,
    engine: Arc<Engine>,
    proxy: EventLoopProxy<AppEvent>,
    gfx: Option<Gfx>,
    sidebar: Sidebar,
    context_ready: bool,
    started: bool,
    page_rect: Option<Rect>,
    placed: HashMap<TabId, Placement>,
    title: String,
    session: Store,
    save_at: Option<Instant>,
    /// `PILOT_FRAME_LOG=<файл>`: время, положение страницы и работа каждого кадра.
    frame_log: Option<std::fs::File>,
    focus_in_shell: bool,
    next_pump: Instant,
    next_repaint: Option<Instant>,
}

impl Shell {
    pub fn new(
        engine: Arc<Engine>,
        proxy: EventLoopProxy<AppEvent>,
        session: Store,
        osr: bool,
        dev: bool,
        keyboard: Arc<Keyboard>,
    ) -> Self {
        Self {
            osr,
            keyboard,
            pointer: PagePointer::default(),
            page_area: egui::Rect::NOTHING,
            layout_area: egui::Rect::NOTHING,
            morph: None,
            engine,
            proxy,
            gfx: None,
            sidebar: Sidebar::with_dev(dev),
            context_ready: false,
            started: false,
            page_rect: None,
            placed: HashMap::new(),
            title: String::new(),
            session,
            save_at: None,
            frame_log: std::env::var_os("PILOT_FRAME_LOG").and_then(|path| std::fs::File::create(path).ok()),
            focus_in_shell: false,
            next_pump: Instant::now(),
            next_repaint: None,
        }
    }

    fn pump(&mut self) {
        do_message_loop_work();
        self.next_pump = Instant::now() + MAX_PUMP_INTERVAL;
    }

    fn request_redraw(&self) {
        if let Some(gfx) = &self.gfx {
            gfx.window().request_redraw();
        }
    }

    /// Клавиатура уходит интерфейсу.
    fn focus_shell(&mut self) {
        self.focus_in_shell = true;
        if let Some(gfx) = &self.gfx {
            platform::focus_shell(gfx.window());
        }
        if self.osr {
            self.keyboard.set_page_focused(false);
            if let Some(host) = self.engine.active_browser().and_then(|browser| browser.host()) {
                host.set_focus(0);
            }
        }
    }

    fn focus_address(&mut self, new_tab: bool) {
        self.focus_shell();
        if new_tab {
            self.sidebar.start_new_tab();
        } else {
            self.sidebar.focus_address();
        }
        self.request_redraw();
    }

    fn focus_page(&mut self) {
        if let Some(host) = self.engine.active_browser().and_then(|browser| browser.host()) {
            self.sidebar.release_focus();
            self.focus_in_shell = false;
            self.keyboard.set_page_focused(true);
            host.set_focus(1);
        }
    }

    fn open_tab(&mut self, url: &str, background: bool, opener: Option<TabId>) {
        let id = self.engine.add(url, background, opener);
        // Фоновые вкладки по ссылкам грузятся сразу, как в обычных браузерах.
        self.wake(id);
        self.on_tabs_changed();
    }

    fn wake(&self, id: TabId) {
        if let (Some(gfx), Some(rect)) = (&self.gfx, &self.page_rect) {
            self.engine.wake(id, platform::parent_handle(gfx.window()), rect);
        }
    }

    fn start(&mut self) {
        self.started = true;
        let session = self.session.load();
        self.sidebar.set_collapsed(session.sidebar_collapsed);
        self.engine.restore(session, |url| resolve_input(url).as_deref() == Some(url));
        match Engine::url_switch() {
            Some(url) => self.open_tab(&url, false, None),
            None if self.engine.is_empty() => self.open_tab(Engine::home_url(), false, None),
            None => self.on_tabs_changed(),
        }
    }

    fn save_session(&mut self) {
        self.save_at = None;
        if !self.engine.is_exiting() {
            // Сессия — удобство: ошибка записи не должна ронять браузер.
            let mut session = self.engine.session();
            session.sidebar_collapsed = self.sidebar.is_collapsed();
            let _ = self.session.save(&session);
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::FocusAddress => self.focus_address(false),
            Command::NewTab => self.focus_address(true),
            Command::Open { url, background, opener } => self.open_tab(&url, background, opener),
            Command::Go(url) if self.engine.active().is_none() => self.open_tab(&url, false, None),
            Command::Select(id) => {
                self.engine.select(id);
                self.on_tabs_changed();
                self.focus_page();
            }
            Command::SelectIndex(index) => {
                self.engine.select_index(index);
                self.on_tabs_changed();
                self.focus_page();
            }
            Command::SelectOffset(offset) => {
                self.engine.select_offset(offset);
                self.on_tabs_changed();
                self.focus_page();
            }
            Command::Close(id) => self.engine.close(id),
            Command::Move { id, pinned, index } => {
                self.engine.move_tab(id, pinned, index);
                self.on_tabs_changed();
            }
            Command::Pin(id, pinned) => {
                self.engine.set_pinned(id, pinned);
                self.on_tabs_changed();
            }
            Command::ToggleSidebar => {
                let tuning = self.sidebar.tuning();
                match &mut self.morph {
                    Some(morph) => morph.reverse(&tuning),
                    None => {
                        let frame = self.engine.osr().zip(self.engine.active()).and_then(|(osr, tab)| osr.frame(tab));
                        self.morph = frame.map(Morph::new);
                    }
                }
                self.sidebar.toggle();
                self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
                self.request_redraw();
            }
            Command::TogglePin => {
                self.engine.toggle_pin();
                self.on_tabs_changed();
            }
            Command::ReopenClosed => {
                if let Some(url) = self.engine.reopen_url() {
                    self.open_tab(&url, false, None);
                }
            }
            command => self.engine.run(command),
        }
    }

    /// Активной вкладке — область страницы, остальные скрыты.
    fn place_pages(&mut self) {
        if let Some(id) = self.engine.sleeping_active() {
            self.wake(id);
        }
        if self.osr {
            return self.place_osr_pages();
        }
        let active = self.engine.active();
        let browsers = self.engine.browsers();
        self.placed.retain(|id, _| browsers.iter().any(|(tab, _)| tab == id));
        for (id, browser) in browsers {
            let placement = match &self.page_rect {
                Some(rect) if Some(id) == active => Placement::Shown([rect.x, rect.y, rect.width, rect.height]),
                _ => Placement::Hidden,
            };
            if self.placed.get(&id) == Some(&placement) {
                continue;
            }
            match (placement, &self.page_rect) {
                (Placement::Shown(_), Some(rect)) => platform::show_page(&browser, rect),
                _ => platform::hide_page(&browser),
            }
            self.placed.insert(id, placement);
        }
    }

    /// OSR: размер страницы сообщаем CEF; скрытые вкладки не рисуются и притормаживают.
    fn place_osr_pages(&mut self) {
        let (Some(gfx), Some(osr)) = (&self.gfx, self.engine.osr()) else {
            return;
        };
        let area = self.layout_area;
        if !area.is_positive() {
            return;
        }
        let scale = gfx.ctx().pixels_per_point();
        let window = gfx.window().inner_position().map(|pos| (pos.x, pos.y)).unwrap_or_default();
        let origin = (
            window.0 + (area.min.x * scale).round() as i32,
            window.1 + (area.min.y * scale).round() as i32,
        );
        let size = (area.width().round() as i32, area.height().round() as i32);
        let resized = osr.set_view(size, origin, scale);
        let active = self.engine.active();
        let browsers = self.engine.browsers();
        self.placed.retain(|id, _| browsers.iter().any(|(tab, _)| tab == id));
        for (id, browser) in browsers {
            let Some(host) = browser.host() else {
                continue;
            };
            let placement = if Some(id) == active { Placement::Shown([0, 0, size.0, size.1]) } else { Placement::Hidden };
            let previous = self.placed.insert(id, placement);
            match placement {
                Placement::Shown(_) if previous != Some(placement) || resized => {
                    if previous == Some(Placement::Hidden) || previous.is_none() {
                        host.was_hidden(0);
                    }
                    host.was_resized();
                }
                Placement::Hidden if previous != Some(Placement::Hidden) => host.was_hidden(1),
                _ => {}
            }
        }
    }

    fn on_tabs_changed(&mut self) {
        self.place_pages();
        self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
        let Some(gfx) = &self.gfx else {
            return;
        };
        let title = self
            .engine
            .view()
            .active_page()
            .map(|page| page.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "Pilot".to_owned());
        if title != self.title {
            gfx.window().set_title(&title);
            self.title = title;
        }
        gfx.window().request_redraw();
    }

    fn page_layers(&mut self) -> Option<PageLayers> {
        let Some(Gfx::Wgpu(gfx)) = &mut self.gfx else {
            return None;
        };
        let osr = self.engine.osr()?;
        let active = self.engine.active();
        let frame = active.and_then(|tab| osr.frame(tab));
        let mut crisp = None;
        let stack = match (&mut self.morph, frame) {
            (Some(morph), frame) => {
                let now = Instant::now();
                if let Some(frame) = frame {
                    morph.update(frame, now);
                }
                let tuning = self.sidebar.tuning();
                let alpha = morph.after_alpha(&tuning, now);
                let mut stack = vec![(gfx.page_texture(PageSlot::Before, &morph.before), 1.0)];
                if let Some((after, _)) = morph.after.as_ref().filter(|_| alpha > 0.0) {
                    let texture = gfx.page_texture(PageSlot::View, after);
                    stack.push((texture, alpha));
                    let sharp = alpha * tuning.sharpen_at(morph.progress);
                    crisp = (sharp > 0.0).then_some((texture, morph.final_rect, sharp));
                }
                stack
            }
            (None, Some(frame)) => vec![(gfx.page_texture(PageSlot::View, &frame), 1.0)],
            (None, None) => Vec::new(),
        };
        let popup = active.and_then(|tab| osr.popup(tab)).and_then(|popup| {
            let frame = popup.frame?;
            let rect = egui::Rect::from_min_size(
                egui::pos2(popup.rect.x as f32, popup.rect.y as f32),
                egui::vec2(popup.rect.width as f32, popup.rect.height as f32),
            );
            Some((rect, gfx.page_texture(PageSlot::Popup, &frame)))
        });
        Some(PageLayers { stack, crisp, popup, cursor: self.pointer.cursor })
    }

    fn redraw(&mut self) {
        let frame_start = Instant::now();
        let layers = self.page_layers();
        let Some(gfx) = &mut self.gfx else {
            return;
        };
        let view = self.engine.view();
        let sidebar = &mut self.sidebar;
        let empty_hint = self.started;
        let mut commands = Vec::new();
        let mut geometry = None;
        gfx.run(|ui| {
            geometry = Some(sidebar.show(ui, &view, empty_hint, layers.as_ref(), &mut commands));
        });
        let Some(geometry) = geometry else {
            return;
        };
        let scale = gfx.ctx().pixels_per_point();
        let area = geometry.visible;
        self.page_area = area;
        self.page_rect = Some(Rect {
            x: (area.min.x * scale).round() as i32,
            y: (area.min.y * scale).round() as i32,
            width: (area.width() * scale).round().max(1.0) as i32,
            height: (area.height() * scale).round().max(1.0) as i32,
        });
        let animating = self.sidebar.is_animating(gfx.ctx());
        self.layout_area = self.morph_layout(&geometry, scale);
        // Страницу двигаем до показа кадра: сайдбар и страница попадут в одну композицию.
        self.place_pages();

        let Some(gfx) = &mut self.gfx else {
            return;
        };
        gfx.present(BACKGROUND);
        gfx.window().set_visible(true);
        let scale = self.gfx.as_ref().map_or(1.0, |gfx| gfx.ctx().pixels_per_point());
        if let (Some(log), Some(rect)) = (&mut self.frame_log, &self.page_rect) {
            use std::io::Write as _;
            let micros = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_micros();
            let work = frame_start.elapsed().as_micros();
            let anim = u8::from(animating);
            let layout = (self.layout_area.width() * scale).round() as i32;
            let _ = writeln!(log, "{micros} anim={anim} x={} w={} lw={layout} work={work}us", rect.x, rect.width);
        }
        if animating {
            // В анимации ждём композитор (~1 кадр экрана): иначе кадры идут чаще экрана впустую.
            // OpenGL без vsync, а у wgpu на DX12 present не тормозит (замер: ~700 к/с).
            platform::wait_for_compositor();
        }

        if self.context_ready && !self.started {
            self.start();
        }
        for command in commands {
            self.command(command);
        }
    }

    /// Под какой размер просить Chromium: в переходе — сразу итоговый, перестройка одна.
    fn morph_layout(&mut self, geometry: &PageGeometry, scale: f32) -> egui::Rect {
        let tuning = self.sidebar.tuning();
        let Some(morph) = &mut self.morph else {
            return geometry.visible;
        };
        morph.target = (geometry.to.width() * scale).round() as u32;
        morph.final_rect = geometry.to;
        if let Some(progress) = geometry.progress {
            morph.progress = progress;
            morph.settled = None;
            return geometry.to;
        }
        morph.progress = 1.0;
        let now = Instant::now();
        let settled = *morph.settled.get_or_insert(now);
        if morph.after_alpha(&tuning, now) >= 1.0 || now - settled > MORPH_TIMEOUT {
            self.morph = None;
        } else {
            // «После» ещё проявляется.
            self.request_redraw();
        }
        geometry.visible
    }

    /// OSR: мышь над страницей — в CEF. egui события получает тоже: ему нужно положение курсора.
    fn page_mouse(&mut self, event: &WindowEvent) {
        let (Some(gfx), Some(host)) = (&self.gfx, self.engine.active_browser().and_then(|browser| browser.host()))
        else {
            return;
        };
        let scale = gfx.ctx().pixels_per_point();
        let over_page = |pos: egui::Pos2| self.page_area.contains(pos) && !self.sidebar.covers(gfx.ctx(), pos);
        let pointer = &mut self.pointer;
        let cef_event = |pos: egui::Pos2, flags: u32| MouseEvent {
            x: (pos.x - self.page_area.min.x).round() as i32,
            y: (pos.y - self.page_area.min.y).round() as i32,
            modifiers: flags,
        };
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let pos = egui::pos2(position.x as f32 / scale, position.y as f32 / scale);
                pointer.pos = Some(pos);
                let inside = over_page(pos);
                if inside || pointer.captured {
                    host.send_mouse_move_event(Some(&cef_event(pos, pointer.keys | pointer.buttons)), 0);
                } else if pointer.inside {
                    host.send_mouse_move_event(Some(&cef_event(pos, pointer.keys)), 1);
                }
                pointer.inside = inside;
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some(pos) = pointer.pos.filter(|_| pointer.inside && !pointer.captured) {
                    host.send_mouse_move_event(Some(&cef_event(pos, pointer.keys)), 1);
                }
                pointer.inside = false;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(pos) = pointer.pos else {
                    return;
                };
                let (kind, flag) = match button {
                    MouseButton::Left => (MouseButtonType::LEFT, osr::EVENTFLAG_LEFT_MOUSE_BUTTON),
                    MouseButton::Middle => (MouseButtonType::MIDDLE, osr::EVENTFLAG_MIDDLE_MOUSE_BUTTON),
                    MouseButton::Right => (MouseButtonType::RIGHT, osr::EVENTFLAG_RIGHT_MOUSE_BUTTON),
                    MouseButton::Back if *state == ElementState::Pressed && over_page(pos) => {
                        return self.engine.send(Command::Back);
                    }
                    MouseButton::Forward if *state == ElementState::Pressed && over_page(pos) => {
                        return self.engine.send(Command::Forward);
                    }
                    _ => return,
                };
                let pressed = *state == ElementState::Pressed;
                if pressed && !over_page(pos) {
                    return;
                }
                if !pressed && !pointer.captured {
                    return;
                }
                let count = if pressed {
                    let now = Instant::now();
                    let count = match pointer.last_click {
                        Some((at, last, last_button, count))
                            if last_button == *button && now - at < DOUBLE_CLICK && (pos - last).length() < 4.0 =>
                        {
                            count % 3 + 1
                        }
                        _ => 1,
                    };
                    pointer.last_click = Some((now, pos, *button, count));
                    pointer.buttons |= flag;
                    pointer.captured = true;
                    count
                } else {
                    pointer.buttons &= !flag;
                    pointer.captured = pointer.buttons != 0;
                    pointer.last_click.map_or(1, |click| click.3)
                };
                let flags = pointer.keys | pointer.buttons | if pressed { 0 } else { flag };
                host.send_mouse_click_event(Some(&cef_event(pos, flags)), kind, i32::from(!pressed), count);
                if pressed {
                    self.focus_page();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let Some(pos) = pointer.pos.filter(|&pos| over_page(pos)) else {
                    return;
                };
                let (x, y) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x * WHEEL_NOTCH, y * WHEEL_NOTCH),
                    MouseScrollDelta::PixelDelta(delta) => (delta.x as f32 / scale, delta.y as f32 / scale),
                };
                host.send_mouse_wheel_event(Some(&cef_event(pos, pointer.keys)), x.round() as i32, y.round() as i32);
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                pointer.keys = [
                    (state.shift_key(), osr::EVENTFLAG_SHIFT_DOWN),
                    (state.control_key(), osr::EVENTFLAG_CONTROL_DOWN),
                    (state.alt_key(), osr::EVENTFLAG_ALT_DOWN),
                ]
                .into_iter()
                .filter(|(on, _)| *on)
                .fold(0, |keys, (_, flag)| keys | flag);
            }
            _ => {}
        }
    }

    fn on_close_requested(&mut self, event_loop: &ActiveEventLoop) {
        // Выход — когда закроются все вкладки (`TabClosed`): страницы могут спросить onbeforeunload.
        self.save_session();
        if !self.engine.close_all() {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler<AppEvent> for Shell {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let gfx = Gfx::new(event_loop, self.osr);
        let proxy = self.proxy.clone();
        gfx.ctx().set_request_repaint_callback(move |info| {
            let _ = proxy.send_event(AppEvent::Repaint(info.delay));
        });
        if let Gfx::Wgpu(wgpu) = &gfx {
            let frame_rate = gfx
                .window()
                .current_monitor()
                .and_then(|monitor| monitor.refresh_rate_millihertz())
                .map_or(60, |millihertz| (millihertz as i32 + 500) / 1000)
                .clamp(30, 240);
            let osr = osr::Osr::new(wgpu.device.clone(), wgpu.queue.clone(), frame_rate, self.proxy.clone());
            self.engine.attach_osr(osr);
        }
        self.gfx = Some(gfx);
        // Скрытое окно не получает WM_PAINT: первый кадр рисуем напрямую, он же его покажет.
        self.redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match &event {
            WindowEvent::CloseRequested => return self.on_close_requested(event_loop),
            WindowEvent::RedrawRequested => return self.redraw(),
            WindowEvent::Resized(size) => {
                if let Some(gfx) = &mut self.gfx {
                    gfx.resize(size.width, size.height);
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } => {
                // В оконном режиме клики по странице сюда не приходят: это всегда интерфейс.
                let on_page = self.osr
                    && self.pointer.pos.zip(self.gfx.as_ref()).is_some_and(|(pos, gfx)| {
                        self.page_area.contains(pos) && !self.sidebar.covers(gfx.ctx(), pos)
                    });
                if !on_page {
                    self.focus_shell();
                }
            }
            WindowEvent::CursorEntered { .. } => {
                // winit молчит о позиции, если курсор вернулся в ту же точку, откуда ушёл:
                // без неё egui не увидит курсор у левого края и не выдвинет сайдбар.
                if let Some(gfx) = &mut self.gfx {
                    if let Some((x, y)) = platform::cursor_position(gfx.window()) {
                        let scale = gfx.ctx().pixels_per_point();
                        let pos = egui::pos2(x as f32 / scale, y as f32 / scale);
                        gfx.input_mut().events.push(egui::Event::PointerMoved(pos));
                    }
                }
            }
            WindowEvent::Focused(false) => self.focus_in_shell = false,
            WindowEvent::Focused(true) => {
                // Возврат в окно (Alt+Tab) отдаёт клавиатуру странице.
                if !self.focus_in_shell && !self.sidebar.is_editing() {
                    self.focus_page();
                }
            }
            _ => {}
        }

        if self.osr {
            self.page_mouse(&event);
        }
        if let Some(gfx) = &mut self.gfx {
            if gfx.on_window_event(&event) {
                gfx.window().request_redraw();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Pump(delay) if delay <= 0 => self.pump(),
            AppEvent::Pump(delay) => {
                let at = Instant::now() + Duration::from_millis(delay as u64);
                self.next_pump = self.next_pump.min(at);
            }
            AppEvent::Repaint(delay) => {
                if let Some(at) = Instant::now().checked_add(delay) {
                    self.next_repaint = Some(self.next_repaint.map_or(at, |next| next.min(at)));
                }
            }
            AppEvent::ContextReady => {
                self.context_ready = true;
                self.request_redraw();
            }
            AppEvent::TabsChanged => self.on_tabs_changed(),
            AppEvent::TabClosed => {
                if self.engine.is_empty() && self.engine.is_exiting() {
                    return event_loop.exit();
                }
                self.on_tabs_changed();
                if !self.sidebar.is_editing() {
                    self.focus_page();
                }
            }
            AppEvent::DestroyPage(tab) => {
                let browsers = self.engine.browsers();
                if let Some((_, browser)) = browsers.iter().find(|(id, _)| *id == tab) {
                    platform::destroy_page(browser);
                }
            }
            AppEvent::Favicon(tab, image) => {
                if let Some(gfx) = &self.gfx {
                    self.sidebar.set_icon(gfx.ctx(), tab, image);
                    gfx.window().request_redraw();
                }
            }
            AppEvent::PageFrame => self.request_redraw(),
            AppEvent::Cursor(tab, icon) => {
                if self.engine.active() == Some(tab) {
                    self.pointer.cursor = Some(icon);
                    self.request_redraw();
                }
            }
            AppEvent::Command(command) => self.command(command),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_pump {
            self.pump();
        }
        if self.next_repaint.is_some_and(|at| now >= at) {
            self.next_repaint = None;
            self.request_redraw();
        }
        if self.save_at.is_some_and(|at| now >= at) {
            self.save_session();
        }
        let wake = [self.next_repaint, self.save_at]
            .into_iter()
            .flatten()
            .fold(self.next_pump, Instant::min);
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}
