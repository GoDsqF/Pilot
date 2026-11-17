//! Окно приложения: цикл событий winit, насос CEF, отрисовка и ввод для страницы.

use super::cookies;
use super::default_browser;
use super::dnd::{self, Dnd};
use super::engine::{self, AppEvent, ClearData, Command, Engine, MAX_PANES, TabId};
use super::favicons::Favicons;
use super::gfx::{Gfx, PageSlot};
use super::gpu::Gpu;
use super::history::History;
use super::i18n;
use super::osr::{self, Keyboard};
use super::passwords;
use super::update;
use super::platform;
use super::session::Store;
use super::downloads;
use super::permissions;
use super::site;
use super::settings::{self, Settings, Theme};
use super::shield;
use super::tidy::{self, Archive, Clock};
use super::ui::{self, SIDEBAR_WIDTH, FlipBlock, FlipLayers, PageFit, PageGeometry, PageLayers, PaneLayer, ShieldView, Sidebar, Tuning, VideoZoom, WindowFrame, ZoomLayers, resolve_input};
use super::video::{self, Layout, VideoRect};
use cef::{
    BrowserHost, CefString, CompositionUnderline, ImplBrowser as _, ImplBrowserHost as _, ImplCookieManager as _, ImplDictionaryValue as _,
    ImplRequestContext as _, ImplValue as _, MouseButtonType, MouseEvent,
    PaintElementType, Range, do_message_loop_work,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, Window, WindowId};

/// CEF просит вызывать насос и без запроса: так делает эталонный cefclient.
const MAX_PUMP_INTERVAL: Duration = Duration::from_millis(33);
const SESSION_SAVE_DELAY: Duration = Duration::from_secs(2);
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
const WHEEL_NOTCH: f32 = 120.0;
/// Проверка Windows действует столько: показать несколько паролей подряд без нового вопроса.
const VERIFIED_FOR: Duration = Duration::from_secs(60);
/// Отправленный вход ждёт признака успеха не дольше.
const PASSWORD_TRY_MEMORY: Duration = Duration::from_secs(60);
/// Имя с шага без пароля годится для шага с паролем столько.
const USERNAME_STEP_MEMORY: Duration = Duration::from_secs(600);

/// Отправленный вход: сайт, имя, пароль. `Debug` нет — пароль не должен уйти в журнал.
struct PasswordTry {
    origin: String,
    username: String,
    password: String,
    at: Instant,
}

/// «Сохранить пароль?» у вкладки. `sites` — сайт входа и страницы после него: уйдёт с них —
/// вопрос снимается.
struct SaveOffer {
    id: u64,
    tab: TabId,
    origin: String,
    username: String,
    password: String,
    update: bool,
    sites: [String; 2],
}

/// Действие с паролями, которое ждёт проверки Windows.
enum Guarded {
    Reveal(passwords::Key),
    Copy(passwords::Key),
    Export,
}
/// Подсказка `title` появляется не сразу, как системные.
const TOOLTIP_DELAY: Duration = Duration::from_millis(500);
/// Chromium: «нет диапазона» для IME.
const NO_RANGE: Range = Range { from: u32::MAX, to: u32::MAX };

fn test_input() -> bool {
    static TEST_INPUT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TEST_INPUT.get_or_init(|| std::env::var_os("PILOT_TEST_INPUT").is_some_and(|value| value == "1"))
}

/// Частота кадров страниц — частота монитора окна.
fn monitor_frame_rate(monitor: Option<&MonitorHandle>) -> i32 {
    monitor
        .and_then(MonitorHandle::refresh_rate_millihertz)
        .map_or(60, |millihertz| (millihertz as i32 + 500) / 1000)
        .clamp(30, 240)
}

/// Монитор и его рабочая область в DIP для `screen_info`.
fn screen_bounds(window: &Window, scale: f32) -> Option<(osr::Bounds, osr::Bounds)> {
    let dip = |bounds: osr::Bounds| bounds.map(|value| (value as f32 / scale).round() as i32);
    platform::monitor_bounds(window).map(|(monitor, work)| (dip(monitor), dip(work)))
}

fn utf16_len(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

/// Что история уже знает о вкладке.
struct Seen {
    url: String,
    title: String,
    sleeping: bool,
}

/// Видна ли вкладка (активная и её соседи по разделению): скрытые Chromium не рисует.
#[derive(Clone, Copy, PartialEq)]
enum Placement {
    Hidden,
    Shown,
}

/// Переход Ctrl+S: снимок «до» и кадр итоговой ширины «после», смешанные по пути.
struct Morph {
    before: osr::Frame,
    /// Кадр итоговой ширины и когда пришёл первый такой.
    after: Option<(osr::Frame, Instant)>,
    /// Итоговый размер раскладки, пиксели.
    target: (u32, u32),
    /// Пройденная доля пути на прошлом кадре (1 — движение закончилось).
    progress: f32,
    /// Итоговая область страницы, точки.
    final_rect: egui::Rect,
    /// Когда закончилось движение: «после» может ещё проявляться.
    settled: Option<Instant>,
    /// Окно меняет размер: снимки по ширине с сохранением пропорций (`PageFit::Width`), а не
    /// растянуты — по высоте окно меняется не в той же доле, что по ширине.
    by_width: bool,
    /// Перетекание раскладки по блокам страницы (смена размера окна); без замера — `by_width`.
    flip: Option<Flip>,
}

/// Сколько ждать замер раскладки «до», прежде чем перестроить страницу без него.
const FLIP_WAIT: Duration = Duration::from_millis(80);
/// Блоки едут со старых мест на новые с начала перехода — как рамка (`RESIZE_DURATION`).
const FLIP_MOTION: Duration = RESIZE_DURATION;
/// Сайт подвинул блоки ещё раз (YouTube перестраивает плеер скриптом) — цель переезжает плавно.
const FLIP_RETARGET: Duration = Duration::from_millis(140);
/// Как часто мерить раскладку «после», пока блоки едут.
const FLIP_ASK_EVERY: Duration = Duration::from_millis(60);

/// Перетекание раскладки (`ui::FlipLayers`): где блоки страницы до смены размера окна и после.
struct Flip {
    tab: TabId,
    /// Раскладка «до»; пока её нет (не дольше `FLIP_WAIT`), Chromium держим на прежней области.
    before: Option<Layout>,
    asked: Instant,
    hold: egui::Rect,
    /// Раскладка «после»: прежняя, последняя и когда пришла последняя.
    after: Option<(Option<Layout>, Layout, Instant)>,
    /// Когда пришла первая.
    first_after: Option<Instant>,
    next_ask: Option<Instant>,
}

impl Flip {
    fn motion(&self, now: Instant, slow_motion: f32) -> f32 {
        let t = (now - self.asked).as_secs_f32() / (FLIP_MOTION.as_secs_f32() * slow_motion);
        egui::emath::easing::cubic_out(t.clamp(0.0, 1.0))
    }

    /// Доля кадра «после»: по пути, но не раньше, чем он пришёл, — проявляется, а не вспыхивает.
    fn fade(&self, now: Instant, slow_motion: f32) -> f32 {
        let Some(first) = self.after.as_ref().map(|(_, _, since)| self.first_after.unwrap_or(*since)) else {
            return 0.0;
        };
        let ramp = (now.saturating_duration_since(first).as_secs_f32() / (0.1 * slow_motion)).min(1.0);
        smoothstep(0.25, 0.85, self.motion(now, slow_motion)).min(ramp)
    }

    fn done(&self, now: Instant, slow_motion: f32) -> bool {
        let finished = self.motion(now, slow_motion) >= 1.0 && self.fade(now, slow_motion) >= 1.0;
        finished || now - self.asked > MORPH_TIMEOUT
    }

    /// Блоки на этом кадре: `before`/`after` — размеры снимков в точках. Номера — как в замере
    /// «до» (на них ссылаются блоки-потомки).
    fn blocks(&self, before: egui::Vec2, after: Option<egui::Vec2>, now: Instant, slow_motion: f32) -> Vec<FlipBlock> {
        let Some(layout) = &self.before else {
            return Vec::new();
        };
        let points = |rect: egui::Rect, scale: f32| {
            egui::Rect::from_min_max((rect.min.to_vec2() * scale).to_pos2(), (rect.max.to_vec2() * scale).to_pos2())
        };
        // Блок за краем снимка из него не взять: только целиком внутри.
        let inside = |rect: egui::Rect, size: egui::Vec2| {
            egui::Rect::from_min_size(egui::Pos2::ZERO, size).expand(0.5).contains_rect(rect)
        };
        let scale_before = before.x / layout.viewport.x;
        let t = self.motion(now, slow_motion);
        let shift = self.after.as_ref().map_or(1.0, |(_, _, since)| {
            smoothstep(0.0, 1.0, (now - *since).as_secs_f32() / (FLIP_RETARGET.as_secs_f32() * slow_motion))
        });
        let lerp = |from: egui::Rect, to: egui::Rect, t: f32| egui::Rect::from_min_max(from.min.lerp(to.min, t), from.max.lerp(to.max, t));
        layout
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| {
                let Some(block) = *block else {
                    return FlipBlock { at: egui::Rect::NOTHING, before: None, after: None, stretch: false, parent: None };
                };
                let from = points(block.rect, scale_before);
                let (latest, target) = match (&self.after, after) {
                    (Some((prev, latest, _)), Some(size)) => {
                        let scale = size.x / latest.viewport.x;
                        let rect = |layout: &Layout| layout.blocks.get(index).copied().flatten().map(|block| points(block.rect, scale));
                        let latest_rect = rect(latest);
                        // Первая цель подхватывается с места блока: замер приходит, когда блоки уже
                        // в пути, и скачка быть не должно.
                        let prev = prev.as_ref().map_or(Some(from), |prev| rect(prev));
                        let target = match (prev, latest_rect) {
                            (Some(prev), Some(latest)) => Some(lerp(prev, latest, shift)),
                            (_, latest) => latest,
                        };
                        (latest_rect.filter(|rect| inside(*rect, size)), target)
                    }
                    _ => (None, None),
                };
                FlipBlock {
                    at: target.map_or(from, |to| lerp(from, to, t)),
                    before: Some(from).filter(|rect| inside(*rect, before)),
                    after: latest,
                    stretch: block.stretch,
                    parent: block.parent,
                }
            })
            .collect()
    }
}

/// Сколько ждать кадр «после» после остановки, если Chromium не успевает.
const MORPH_TIMEOUT: Duration = Duration::from_millis(1500);

impl Morph {
    fn new(before: osr::Frame) -> Self {
        Self {
            before,
            after: None,
            target: (0, 0),
            progress: 0.0,
            final_rect: egui::Rect::NOTHING,
            settled: None,
            by_width: false,
            flip: None,
        }
    }

    fn update(&mut self, latest: osr::Frame, now: Instant) {
        let size = (latest.texture.width(), latest.texture.height());
        if size.0.abs_diff(self.target.0) > 1 || size.1.abs_diff(self.target.1) > 1 {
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
        self.target = (0, 0);
    }
}

/// Развернуть/восстановить (`ui::WindowFrame`): окно сразу большое (развёрнуто), рамка
/// интерфейса едет из прежнего места в новое, вокруг рабочий стол. Страница, как при Ctrl+S
/// (`Morph`): Chromium раскладывает её один раз, сразу под итоговую рамку, а на ходу снимки «до» и
/// «после» масштабируются по ширине с сохранением пропорций и смешиваются по пути. Пробовали:
/// растянутые снимки двоились; снимки 1:1 — «резиновое» (плеер YouTube) перескакивало из размера
/// в размер; перестройка на каждом шаге — сайт не успевает за рамкой и меняет раскладку
/// ступенями, рывками. При «восстановить» окно встаёт в рамку в конце.
struct Resize {
    /// Клиентские области, экран, физические пиксели.
    from: egui::Rect,
    to: egui::Rect,
    /// Окно разворачивается (иначе — встаёт в рамку).
    maximize: bool,
    start: Instant,
}

const RESIZE_DURATION: Duration = Duration::from_millis(260);

impl Resize {
    fn progress(&self, now: Instant, slow_motion: f32) -> f32 {
        let t = (now - self.start).as_secs_f32() / (RESIZE_DURATION.as_secs_f32() * slow_motion);
        egui::emath::easing::cubic_out(t.clamp(0.0, 1.0))
    }

    fn rect_at(&self, progress: f32) -> egui::Rect {
        egui::Rect::from_min_max(self.from.min.lerp(self.to.min, progress), self.from.max.lerp(self.to.max, progress))
    }
}

/// Вход в полноэкранный режим и выход (`ui::ZoomLayers`). Окно меняется сразу, а страница
/// в нём плавно едет со старого места экрана на новое, как «режим театра». Если известно, где
/// видео (`video`), летит только оно, а страница вокруг гаснет и проявляется.
struct Zoom {
    tab: TabId,
    /// Видео в раскладке окна: при входе — откуда летит, при выходе — куда.
    video: Option<VideoRect>,
    /// Откуда страница: экран, физические пиксели.
    from: egui::Rect,
    /// Вход — откуда: окно гаснет на старом месте; выход — куда: окно проявляется там.
    entering: bool,
    /// Окно в рамке (клиентская область), экран, физические пиксели.
    window: Option<egui::Rect>,
    before: osr::Frame,
    /// Кадр новой раскладки и когда пришёл.
    after: Option<(osr::Frame, Instant)>,
    /// Ширина кадра новой раскладки, пиксели.
    target: u32,
    start: Instant,
    /// Выход: куда садится видео (доли страницы) — замер может уточнить место на ходу,
    /// тогда цель плавно переезжает (откуда, куда, с какого момента).
    landing: Option<(egui::Rect, egui::Rect, Instant)>,
    /// Выход: с какого момента живой кадр может сменить летящий снимок — когда сайт перестал
    /// двигать плеер (замеры смолкли). Раньше — живое видео ещё не на своём месте и при посадке
    /// подпрыгивает.
    settled_at: Option<Instant>,
    /// Выход: первый замер новой раскладки — с него видно, где живое видео, и летит уже оно.
    fresh_at: Option<Instant>,
    /// Когда видео полетело. При выходе — когда известно, куда (`aim`): сразу после выхода сайт
    /// ещё держит плеер во всю страницу, и полёт туда, а потом на место выглядел как два полёта.
    flight_start: Option<Instant>,
    /// Выход: место плеера по последнему годному замеру.
    aim: Option<egui::Rect>,
}

/// Сколько ждать места плеера при выходе, прежде чем лететь на прежнее (до входа).
const AIM_WAIT: Duration = Duration::from_millis(200);

/// Сколько тишины в замерах считать, что сайт перестроил плеер, и сколько ждать без замеров.
const LAYOUT_QUIET: Duration = Duration::from_millis(180);
const LAYOUT_WAIT: Duration = Duration::from_millis(450);

/// За сколько цель видео переезжает на уточнённое место.
const LANDING_SHIFT: Duration = Duration::from_millis(150);

const ZOOM_DURATION: Duration = Duration::from_millis(320);
/// Скругление углов окна в Windows 11: на переходе окно рисуем сами.
const WINDOW_CORNER: u8 = 8;
const VIDEO_ZOOM_DURATION: Duration = Duration::from_millis(360);

/// Плавный шаг 0→1 на отрезке `from…to`.
fn smoothstep(from: f32, to: f32, t: f32) -> f32 {
    let t = ((t - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Где картинка с отношением сторон `aspect` на странице с отношением `page`: вписана по центру
/// (как видео во весь экран), доли страницы. `None` (фрейм) — вся страница.
fn fit_uv(aspect: Option<f32>, page: f32) -> egui::Rect {
    let size = match aspect {
        Some(aspect) if aspect > page => egui::vec2(1.0, page / aspect),
        Some(aspect) => egui::vec2(aspect / page, 1.0),
        None => egui::vec2(1.0, 1.0),
    };
    egui::Rect::from_center_size(egui::pos2(0.5, 0.5), size)
}

impl Zoom {
    fn new(
        tab: TabId,
        entering: bool,
        from: egui::Rect,
        window: Option<egui::Rect>,
        before: osr::Frame,
        video: Option<VideoRect>,
    ) -> Self {
        let start = Instant::now();
        Self {
            flight_start: (entering || video.is_none()).then_some(start),
            aim: None,
            tab,
            video,
            entering,
            from,
            window,
            before,
            after: None,
            target: 0,
            start,
            landing: None,
            settled_at: None,
            fresh_at: None,
        }
    }

    /// Доля времени перехода, без замедления к концу.
    fn linear(&self, now: Instant, slow_motion: f32) -> f32 {
        ((now - self.start).as_secs_f32() / self.duration(slow_motion)).clamp(0.0, 1.0)
    }

    fn duration(&self, slow_motion: f32) -> f32 {
        let duration = if self.video.is_some() { VIDEO_ZOOM_DURATION } else { ZOOM_DURATION };
        duration.as_secs_f32() * slow_motion
    }

    /// Доля пути видео по времени.
    fn flight_linear(&self, now: Instant, slow_motion: f32) -> f32 {
        self.flight_start.map_or(0.0, |start| (now.saturating_duration_since(start).as_secs_f32() / self.duration(slow_motion)).clamp(0.0, 1.0))
    }

    fn flight(&self, now: Instant, slow_motion: f32) -> f32 {
        egui::emath::easing::cubic_out(self.flight_linear(now, slow_motion))
    }

    /// Выход: место плеера по замеру `credible` (`None` — ещё не известно). Полёт — как только
    /// известно, или, не дождавшись, на прежнее место.
    fn aim_at(&mut self, credible: Option<egui::Rect>, now: Instant, slow_motion: f32) {
        if credible.is_some() {
            self.aim = credible;
        }
        if self.flight_start.is_none() && (credible.is_some() || now > self.start + AIM_WAIT.mul_f32(slow_motion)) {
            self.flight_start = Some(now);
        }
    }

    fn update(&mut self, latest: osr::Frame, now: Instant) {
        if latest.serial <= self.before.serial || latest.texture.width().abs_diff(self.target) > 1 {
            return;
        }
        let arrived = self.after.as_ref().map_or(now, |(_, arrived)| *arrived);
        self.after = Some((latest, arrived));
    }

    fn progress(&self, now: Instant, slow_motion: f32) -> f32 {
        egui::emath::easing::cubic_out(self.linear(now, slow_motion))
    }

    /// «После» проявляется с первой трети пути до двух третей; опоздавшее — за 60 мс.
    /// Видео сменяется по времени, а не по пути: путь почти весь пройден в первой трети, а
    /// страница «после» к тому времени ещё перестраивается.
    fn after_alpha(&self, progress: f32, now: Instant, slow_motion: f32) -> f32 {
        let Some((_, arrived)) = &self.after else {
            return 0.0;
        };
        let ramp_from = |at: Instant| (now.saturating_duration_since(at).as_secs_f32() / (0.06 * slow_motion)).min(1.0);
        if !self.entering && self.video.is_some() {
            // Выход: живое видео вырезаем там, где оно сейчас на странице, — сразу, как известно где.
            return self.fresh_at.map_or(0.0, |fresh| ramp_from(fresh.max(*arrived)));
        }
        let ramp = ramp_from(*arrived);
        let blend = match self.video {
            Some(_) => smoothstep(0.3, 0.7, self.linear(now, slow_motion)),
            None => smoothstep(0.15, 0.65, progress),
        };
        blend.min(ramp)
    }

    /// Выход с видео: когда сайт перестроил плеер — по последнему замеру после начала выхода
    /// (`measured`), однажды наступив, не откатывается.
    fn settle(&mut self, measured: Option<Instant>, now: Instant, slow_motion: f32) {
        if self.entering || self.video.is_none() || self.settled_at.is_some_and(|at| at <= now) {
            return;
        }
        let scaled = |duration: Duration| duration.mul_f32(slow_motion);
        self.settled_at = Some(match measured.filter(|at| *at > self.start) {
            Some(at) => (at + scaled(LAYOUT_QUIET)).min(self.start + scaled(LAYOUT_WAIT)),
            None => self.start + scaled(LAYOUT_WAIT),
        });
    }

    /// Куда садится видео сейчас, если последний замер — `latest`.
    fn land(&mut self, latest: egui::Rect, now: Instant) -> egui::Rect {
        let at = |(from, to, since): (egui::Rect, egui::Rect, Instant)| {
            let t = smoothstep(0.0, 1.0, (now - since).as_secs_f32() / LANDING_SHIFT.as_secs_f32());
            egui::Rect::from_min_max(from.min.lerp(to.min, t), from.max.lerp(to.max, t))
        };
        let landing = match self.landing {
            // Видео ещё не полетело: цель меняется незаметно.
            _ if self.flight_start.is_none() => (latest, latest, now),
            Some(landing) if landing.1 == latest => landing,
            Some(landing) => (at(landing), latest, now),
            None => (latest, latest, now),
        };
        self.landing = Some(landing);
        at(landing)
    }

    /// Страница «после» целиком: в конце пути; при выходе с видео — когда сайт перестроил плеер.
    fn page_alpha(&self, progress: f32, now: Instant, slow_motion: f32) -> f32 {
        let alpha = self.after_alpha(progress, now, slow_motion) * smoothstep(0.6, 1.0, self.flight_linear(now, slow_motion));
        match self.settled_at.filter(|_| !self.entering && self.video.is_some()) {
            Some(settled) => alpha.min(now.saturating_duration_since(settled).as_secs_f32() / (0.1 * slow_motion)),
            None => alpha,
        }
        .clamp(0.0, 1.0)
    }

    fn finished(&self, now: Instant, slow_motion: f32) -> bool {
        let progress = self.progress(now, slow_motion);
        let shown = if self.video.is_some() {
            self.page_alpha(progress, now, slow_motion)
        } else {
            self.after_alpha(progress, now, slow_motion)
        };
        progress >= 1.0 && self.flight(now, slow_motion) >= 1.0 && (shown >= 1.0 || now - self.start > MORPH_TIMEOUT)
    }
}

/// Размер кадра в точках egui.
fn frame_points(frame: &osr::Frame, scale: f32) -> egui::Vec2 {
    egui::vec2(frame.texture.width() as f32, frame.texture.height() as f32) / scale
}

fn aspect(frame: &osr::Frame) -> f32 {
    frame.texture.width() as f32 / frame.texture.height().max(1) as f32
}

/// Клиентская область окна на экране, физические пиксели.
fn client_rect(window: &Window) -> egui::Rect {
    let origin = window.inner_position().map(|pos| egui::pos2(pos.x as f32, pos.y as f32)).unwrap_or_default();
    let size = window.inner_size();
    egui::Rect::from_min_size(origin, egui::vec2(size.width as f32, size.height as f32))
}

/// Мышь над страницей — состояние, которое CEF ждёт от окна.
#[derive(Default)]
struct PagePointer {
    /// Точки egui = DIP страницы.
    pos: Option<egui::Pos2>,
    /// Над страницей какой вкладки курсор (в разделении — над какой панелью).
    over: Option<TabId>,
    /// Кнопка нажата над страницей вкладки: до отпускания события идут ей, даже вне её.
    captured: Option<TabId>,
    buttons: u32,
    keys: u32,
    last_click: Option<(Instant, egui::Pos2, MouseButton, i32)>,
}

struct Tooltip {
    tab: TabId,
    text: String,
    since: Instant,
}

pub struct Shell {
    /// Видеокарта до создания окна.
    pending_gpu: Option<Gpu>,
    /// `PILOT_GPU_LOSS_AFTER=<мс>`: проверка восстановления — устройство уничтожается само.
    gpu_loss_at: Option<Instant>,
    keyboard: Arc<Keyboard>,
    pointer: PagePointer,
    /// Курсор, который просила страница каждой вкладки: показываем тот, что у вкладки под мышью.
    cursors: HashMap<TabId, egui::CursorIcon>,
    /// Страница активной вкладки (в разделении — её панель) в точках egui на последнем кадре.
    page_area: egui::Rect,
    /// Страницы в окне на последнем кадре: панели разделения или одна активная вкладка.
    panes: Vec<(TabId, egui::Rect)>,
    /// Разделение в окне, о котором уже написано в журнал.
    split_logged: Vec<TabId>,
    /// Под какой размер Chromium раскладывает страницы — вся их область (в переходе Ctrl+S —
    /// итоговая); панели разделения делят её (`layout_panes`).
    layout_area: egui::Rect,
    morph: Option<Morph>,
    /// На прошлом кадре тянули край сайдбара (`ui::PageGeometry::sidebar_drag`).
    sidebar_drag: bool,
    /// Окно тащат: область страницы до начала, Chromium держит раскладку под неё.
    move_hold: Option<egui::Rect>,
    zoom: Option<Zoom>,
    resize: Option<Resize>,
    /// Где видео на страницах вкладок (`video`), последний замер.
    videos: HashMap<TabId, VideoRect>,
    /// Видео, развёрнутое во весь экран: туда оно и вернётся.
    fullscreen_video: Option<VideoRect>,
    /// Кнопка закрытия окна: закрываем из `about_to_wait`, там есть цикл событий.
    close_requested: bool,
    engine: Arc<Engine>,
    proxy: EventLoopProxy<AppEvent>,
    /// Перетаскивание: цель OLE окна и запуск своего. Поле до `gfx`: снимаем до закрытия окна.
    dnd: Option<Rc<Dnd>>,
    gfx: Option<Gfx>,
    sidebar: Sidebar,
    context_ready: bool,
    started: bool,
    placed: HashMap<TabId, Placement>,
    title: String,
    session: Store,
    favicons: Favicons,
    history: History,
    visited: HashMap<TabId, Seen>,
    /// Умная очистка (`tidy`): часы использования, когда были на каких сайтах, архив, срок.
    clock: Clock,
    sites: HashMap<String, u64>,
    archive: Archive,
    archive_store: Store<Archive>,
    settings: Settings,
    settings_store: Store<Settings>,
    /// Настройки профиля Chromium ещё не записаны: ждём первую страницу (`apply_prefs`).
    prefs_pending: bool,
    downloads: downloads::List,
    downloads_store: Store<downloads::List>,
    /// Вопросы страниц о разрешениях, по порядку; показывается первый у активной вкладки.
    asks: Vec<permissions::Ask>,
    /// Решения «только сейчас» (`permissions::set_session`): сайт → вкладки и их сайт, где
    /// решили (вопрос мог прийти из фрейма чужого сайта). Живёт, пока одна из них на том сайте
    /// или сайт открыт в любой вкладке.
    once_sites: HashMap<String, Vec<(TabId, String)>>,
    /// Защита страницы активной вкладки (`site::info`) и для какой вкладки, адреса и загрузки:
    /// спрашиваем CEF, только когда что-то из них сменилось.
    site_info: Option<((TabId, String, bool), site::Info)>,
    passwords: passwords::Vault,
    /// Отправленный вход вкладки: ждёт признака успеха (переход, поле пароля исчезло).
    password_tries: HashMap<TabId, PasswordTry>,
    /// Имя с шага без пароля (Google, Microsoft): сайт, имя, когда — для шага с паролем.
    password_users: HashMap<TabId, (String, String, Instant)>,
    /// «Сохранить пароль?» по вкладкам; показывается у активной, если нет вопроса о разрешении.
    save_offers: Vec<SaveOffer>,
    next_offer: u64,
    /// Проверка Windows пройдена: до этого времени показ и копирование без нового вопроса.
    verified_until: Option<Instant>,
    /// Что сделать, когда проверка пройдёт; `Some` — окно проверки открыто.
    after_verify: Option<Guarded>,
    /// Пароли, показанные в панели.
    revealed: HashSet<passwords::Key>,
    tidy_at: Instant,
    /// Вкладки со звуком и с камерой/микрофоном: их не убираем.
    hearing: HashMap<TabId, video::Hearing>,
    capturing: HashSet<TabId>,
    /// Вкладки с общими правилами скрытия: исключения страницы (`shield::Cosmetic::generic`).
    cosmetic: HashMap<TabId, HashSet<String>>,
    /// Скрипт нового документа вкладки (скриптлеты блокировщика): номер у DevTools.
    scriptlets: HashMap<TabId, String>,
    /// Сообщения DevTools вкладке, чья страница ещё не создана: попап (ссылка в новой вкладке) уходит
    /// на адрес раньше `on_after_created` — скриптлеты иначе терялись, и реклама шла.
    dev_tools_pending: HashMap<TabId, Vec<String>>,
    save_at: Option<Instant>,
    /// `PILOT_FRAME_LOG=<файл>`: время, положение страницы и работа каждого кадра.
    frame_log: Option<std::fs::File>,
    focus_in_shell: bool,
    /// Вкладка, где идёт поиск по странице, и её адрес тогда (сменился — счёт устарел).
    find_tab: Option<(TabId, String)>,
    /// Когда отдан последний запрос поиска и пришёл ли первый ответ: в журнал — за сколько
    /// Chromium показал первое совпадение и досчитал остальные.
    find_at: Option<(Instant, Option<Duration>)>,
    tooltip: Option<Tooltip>,
    /// Вкладка, развёрнутая на весь экран (видео): окно без рамки, без сайдбара.
    fullscreen: Option<TabId>,
    /// Окно во весь экран: где оно было в рамке (клиентская область, экран, физические пиксели)
    /// и скруглены ли углы (не развёрнуто). При выходе окно остаётся во весь экран, пока идёт
    /// переход, и только потом встаёт сюда: иначе переход обрезан маленьким окном.
    restore: Option<(egui::Rect, bool)>,
    /// Идёт набор через IME: положение каретки в набираемом тексте, UTF-16.
    composition: Option<usize>,
    /// Монитор окна: при переезде на другой меняется частота кадров страниц.
    monitor: Option<MonitorHandle>,
    next_pump: Instant,
    next_repaint: Option<Instant>,
    /// Начало прошлой перерисовки окна: перерисовки по просьбе egui — не чаще кадра монитора.
    last_redraw: Instant,
}

impl Shell {
    pub fn new(
        engine: Arc<Engine>,
        proxy: EventLoopProxy<AppEvent>,
        session: Store,
        archive_store: Store<Archive>,
        settings_store: Store<Settings>,
        downloads_store: Store<downloads::List>,
        favicons: Favicons,
        history: History,
        passwords: passwords::Vault,
        gpu: Gpu,
        dev: bool,
        keyboard: Arc<Keyboard>,
    ) -> Self {
        let gpu_loss_at = std::env::var("PILOT_GPU_LOSS_AFTER")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        Self {
            pending_gpu: Some(gpu),
            gpu_loss_at,
            keyboard,
            pointer: PagePointer::default(),
            cursors: HashMap::new(),
            page_area: egui::Rect::NOTHING,
            panes: Vec::new(),
            split_logged: Vec::new(),
            layout_area: egui::Rect::NOTHING,
            morph: None,
            sidebar_drag: false,
            move_hold: None,
            zoom: None,
            resize: None,
            videos: HashMap::new(),
            fullscreen_video: None,
            close_requested: false,
            engine,
            proxy,
            gfx: None,
            sidebar: Sidebar::with_dev(dev),
            context_ready: false,
            started: false,
            placed: HashMap::new(),
            title: String::new(),
            session,
            favicons,
            history,
            visited: HashMap::new(),
            clock: Clock::new(0),
            sites: HashMap::new(),
            archive: Archive::default(),
            archive_store,
            settings: Settings::default(),
            settings_store,
            prefs_pending: true,
            asks: Vec::new(),
            once_sites: HashMap::new(),
            site_info: None,
            passwords,
            password_tries: HashMap::new(),
            password_users: HashMap::new(),
            save_offers: Vec::new(),
            next_offer: 1,
            verified_until: None,
            after_verify: None,
            revealed: HashSet::new(),
            downloads: downloads::List::default(),
            downloads_store,
            tidy_at: Instant::now() + tidy::tick(),
            hearing: HashMap::new(),
            capturing: HashSet::new(),
            cosmetic: HashMap::new(),
            scriptlets: HashMap::new(),
            dev_tools_pending: HashMap::new(),
            save_at: None,
            frame_log: std::env::var_os("PILOT_FRAME_LOG").and_then(|path| std::fs::File::create(path).ok()),
            focus_in_shell: false,
            find_tab: None,
            find_at: None,
            tooltip: None,
            fullscreen: None,
            restore: None,
            composition: None,
            monitor: None,
            dnd: None,
            next_pump: Instant::now(),
            next_repaint: None,
            last_redraw: Instant::now(),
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
        self.keyboard.set_page_focused(false);
        if let Some(host) = self.engine.active_browser().and_then(|browser| browser.host()) {
            // Недонабранное через IME остаётся в поле, как при уходе из поля в Chrome.
            if self.composition.take().is_some() {
                host.ime_finish_composing_text(0);
            }
            host.set_focus(0);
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

    /// Вкладка без браузера (только что открыта) получит фокус в `on_after_created`.
    fn focus_page(&mut self) {
        if self.engine.active().is_none() {
            return;
        }
        self.sidebar.release_focus();
        self.focus_in_shell = false;
        self.keyboard.set_page_focused(true);
        self.engine.focus_pane();
        // Включить IME для страницы может только кадр egui.
        self.request_redraw();
    }

    fn set_tooltip(&mut self, tab: TabId, text: String) {
        if text.trim().is_empty() {
            self.tooltip = None;
        } else if self.tooltip.as_ref().is_none_or(|tooltip| tooltip.tab != tab || tooltip.text != text) {
            self.tooltip = Some(Tooltip { tab, text, since: Instant::now() });
        }
        self.request_redraw();
    }

    fn enter_fullscreen(&mut self, tab: TabId) {
        let Some(gfx) = &self.gfx else {
            return;
        };
        let window = client_rect(gfx.window());
        // Повторный вход посреди выхода: окно ещё во весь экран, а место в рамке прежнее.
        let rounded = !gfx.window().is_maximized();
        let (restore, _) = *self.restore.get_or_insert((window, rounded));
        let scale = gfx.ctx().pixels_per_point();
        let page = egui::Rect::from_min_max(
            window.min + self.page_area.min.to_vec2() * scale,
            window.min + self.page_area.max.to_vec2() * scale,
        );
        let before = self.engine.osr().and_then(|osr| osr.frame(tab));
        // Замер годен, если раскладка с тех пор не менялась.
        let page_aspect = self.page_area.width() / self.page_area.height().max(1.0);
        self.fullscreen_video =
            self.videos.get(&tab).copied().filter(|video| (video.viewport / page_aspect - 1.0).abs() < 0.02);
        self.zoom = before.map(|before| Zoom::new(tab, true, page, Some(restore), before, self.fullscreen_video));
        self.fullscreen = Some(tab);
        self.morph = None;
        self.sidebar.set_fullscreen(true);
        self.keyboard.set_fullscreen(true);
        if gfx.window().fullscreen().is_none() {
            self.swap_window(|window| window.set_fullscreen(Some(Fullscreen::Borderless(None))));
        }
    }

    /// Развернуть или восстановить окно — с переходом. Посреди перехода — обратно оттуда, где рамка.
    fn toggle_maximize(&mut self) {
        let Some(gfx) = &self.gfx else {
            return;
        };
        if self.fullscreen.is_some() || self.zoom.is_some() {
            return;
        }
        let window = gfx.window();
        let now = Instant::now();
        let slow_motion = self.sidebar.tuning().slow_motion;
        let from = match &self.resize {
            Some(resize) => resize.rect_at(resize.progress(now, slow_motion)),
            None => client_rect(window),
        };
        let maximize = self.resize.as_ref().map_or(!window.is_maximized(), |resize| !resize.maximize);
        let grow = maximize && !window.is_maximized();
        let rect = |[x, y, w, h]: [i32; 4]| {
            egui::Rect::from_min_size(egui::pos2(x as f32, y as f32), egui::vec2(w as f32, h as f32))
        };
        let to = if !maximize {
            let Some([left, top, right, bottom]) = platform::restored_client_rect(window) else {
                return window.set_maximized(false);
            };
            egui::Rect::from_min_max(egui::pos2(left as f32, top as f32), egui::pos2(right as f32, bottom as f32))
        } else if grow {
            // Развёрнутое окно без рамки — ровно рабочая область монитора.
            let Some((_, work)) = platform::monitor_bounds(window) else {
                return window.set_maximized(true);
            };
            rect(work)
        } else {
            client_rect(window)
        };
        // В разделении снимков нет: живые кадры панелей растянуты по рамке на ходу.
        if self.morph.is_none() && !self.split() {
            let frame = self.engine.osr().zip(self.engine.active()).and_then(|(osr, tab)| osr.frame(tab));
            self.morph = frame.map(Morph::new);
        }
        let tab = self.engine.active();
        let ask = tab.and_then(|tab| Some((tab, video::layout_request(tab, false)?)));
        let hold = self.layout_area;
        if let Some(morph) = &mut self.morph {
            morph.by_width = true;
            // Сначала — где блоки сейчас, потом Chromium перестраивает страницу.
            if let (Some((tab, request)), None) = (&ask, &morph.flip) {
                morph.flip = Some(Flip { tab: *tab, before: None, asked: now, hold, after: None, first_after: None, next_ask: None });
                self.send_dev_tools(*tab, request);
            }
        }
        self.resize = Some(Resize { from, to, maximize, start: now });
        if grow {
            // Первый кадр — рамка на прежнем месте: на экране ничего не сдвинулось.
            self.swap_window(|window| window.set_maximized(true));
            if let (Some(gfx), Some(resize)) = (&self.gfx, &mut self.resize) {
                resize.to = client_rect(gfx.window());
            }
        } else {
            self.request_redraw();
        }
    }

    fn send_dev_tools(&self, tab: TabId, message: &str) {
        let browser = self.engine.browsers().into_iter().find(|(id, _)| *id == tab);
        if let Some(host) = browser.and_then(|(_, browser)| browser.host()) {
            host.send_dev_tools_message(Some(message.as_bytes()));
        }
    }

    /// Перетекание раскладки: пока блоки едут, мерим раскладку «после» — сайт может двигать их и
    /// после перестройки.
    fn ask_layout(&mut self) {
        let now = Instant::now();
        let Some(morph) = &mut self.morph else {
            return;
        };
        let Some(flip) = morph.flip.as_mut().filter(|flip| flip.before.is_some() && morph.after.is_some()) else {
            return;
        };
        if flip.next_ask.is_some_and(|at| at > now) || flip.done(now, self.sidebar.tuning().slow_motion) {
            return;
        }
        flip.next_ask = Some(now + FLIP_ASK_EVERY);
        let tab = flip.tab;
        if let Some(request) = video::layout_request(tab, true) {
            self.send_dev_tools(tab, &request);
        }
    }

    /// Окно сменило размер само (полноэкранный режим): кадр нового размера — сразу, не дожидаясь
    /// `Resized`. Иначе система покажет старый кадр в окне нового размера, со сдвигом.
    fn window_resized(&mut self) {
        let Some(gfx) = &mut self.gfx else {
            return;
        };
        let size = gfx.window().inner_size();
        gfx.resize(size.width, size.height);
        self.redraw();
    }

    /// Окно меняет размер само: на это время поверх него шторка с последним кадром (`Gfx::cover`),
    /// под ней — новый размер и кадр под него. На экране всё время одна и та же картинка.
    fn swap_window(&mut self, change: impl FnOnce(&Window)) {
        self.note("swap_window");
        let Some(gfx) = &mut self.gfx else {
            return;
        };
        let window = gfx.window_arc();
        let covered = gfx.cover(client_rect(&window));
        // Две композиции: кадр шторки точно на экране.
        let settle = || (0..2).for_each(|_| platform::wait_for_compositor());
        if covered {
            settle();
        }
        platform::change_window(&window, || change(&window));
        self.window_resized();
        if covered {
            settle();
            if let Some(gfx) = &self.gfx {
                gfx.uncover();
            }
        }
    }

    /// Окно обратно в рамку: после перехода выхода или сразу.
    fn restore_window(&mut self) {
        self.note("restore_window");
        if self.restore.take().is_some() {
            self.swap_window(|window| window.set_fullscreen(None));
        }
    }

    /// Страница уже вышла из полноэкранного режима или выйдет сама. `animate`: видео (страница)
    /// возвращается на место, окно встаёт в рамку в конце (не при смене вкладки — там другая
    /// страница).
    fn leave_fullscreen(&mut self, animate: bool) {
        self.note("leave_fullscreen");
        let Some(gfx) = &self.gfx else {
            return;
        };
        let from = client_rect(gfx.window());
        let before = self.fullscreen.zip(self.engine.osr()).and_then(|(tab, osr)| Some((tab, osr.frame(tab)?)));
        let video = self.fullscreen_video.take();
        let window = self.restore.map(|(rect, _)| rect);
        self.morph = None;
        self.zoom = before
            .filter(|_| animate && window.is_some())
            .map(|(tab, before)| Zoom::new(tab, false, from, window, before, video));
        self.fullscreen = None;
        self.sidebar.set_fullscreen(false);
        self.keyboard.set_fullscreen(false);
        if self.zoom.is_some() {
            self.request_redraw();
        } else {
            self.restore_window();
        }
    }

    /// Esc, Ctrl+L, смена вкладки: страницу просим выйти из полноэкранного режима, окно — сразу.
    fn exit_fullscreen(&mut self, animate: bool) {
        let Some(tab) = self.fullscreen else {
            return;
        };
        let browser = self.engine.browsers().into_iter().find(|(id, _)| *id == tab);
        if let Some(host) = browser.and_then(|(_, browser)| browser.host()) {
            host.exit_fullscreen(1);
        }
        self.leave_fullscreen(animate);
    }

    /// Окно переехало на другой монитор: страницы рисуют с его частотой.
    fn refresh_monitor(&mut self) {
        let (Some(gfx), Some(osr)) = (&self.gfx, self.engine.osr()) else {
            return;
        };
        let monitor = gfx.window().current_monitor();
        if monitor == self.monitor {
            return;
        }
        let frame_rate = monitor_frame_rate(monitor.as_ref());
        self.monitor = monitor;
        if osr.set_frame_rate(frame_rate) {
            for (_, browser) in self.engine.browsers() {
                if let Some(host) = browser.host() {
                    host.set_windowless_frame_rate(frame_rate);
                }
            }
        }
    }

    /// Страница начала перетаскивание (текст, ссылка, картинка, HTML5 DnD): системный цикл OLE.
    fn drag_from_page(&mut self) {
        let Some((tab, data, allowed)) = self.engine.osr().and_then(|osr| osr.take_drag()) else {
            return;
        };
        let browser = self.engine.browsers().into_iter().find(|(id, _)| *id == tab);
        let Some(host) = browser.and_then(|(_, browser)| browser.host()) else {
            return;
        };
        self.tooltip = None;
        let (operation, (x, y)) = match self.dnd.clone() {
            Some(dnd) => {
                let this: *mut Shell = self;
                // Цикл winit стоит, пока идёт перетаскивание: насос CEF и кадры — по таймеру.
                // SAFETY: до возврата `run` к `self` обращается только `tick`, по одному вызову.
                dnd.run(tab, &data, allowed, &mut || unsafe {
                    (*this).pump();
                    (*this).redraw();
                })
            }
            None => (Default::default(), (0, 0)),
        };
        // Кнопку отпустили внутри цикла OLE: winit этого не видел.
        self.pointer.buttons = 0;
        self.pointer.captured = None;
        host.drag_source_ended_at(x, y, operation);
        host.drag_source_system_drag_ended();
    }

    /// Набор через IME (иероглифы, корейский, японский) — в поле страницы.
    fn page_ime(&mut self, ime: &Ime) {
        let Some(host) = self.engine.active_browser().and_then(|browser| browser.host()) else {
            return;
        };
        match ime {
            Ime::Preedit(text, cursor) if !text.is_empty() => {
                let len = utf16_len(text);
                // winit даёт каретку в байтах UTF-8, Chromium ждёт UTF-16.
                let caret = cursor
                    .and_then(|(_, end)| text.get(..end))
                    .map_or(len, utf16_len);
                let underline = CompositionUnderline { range: Range { from: 0, to: len }, ..Default::default() };
                let text = CefString::from(text.as_str());
                let selection = Range { from: caret, to: caret };
                host.ime_set_composition(Some(&text), Some(&[underline]), Some(&NO_RANGE), Some(&selection));
                self.composition = Some(caret as usize);
            }
            // Пустой набор: отмена (Esc) или перед `Commit` — тогда текст вставит он.
            Ime::Preedit(..) | Ime::Disabled => {
                if self.composition.take().is_some() {
                    host.ime_cancel_composition();
                }
            }
            Ime::Commit(text) => {
                self.composition = None;
                host.ime_commit_text(Some(&CefString::from(text.as_str())), Some(&NO_RANGE), 0);
            }
            Ime::Enabled => {}
        }
    }

    /// Куда IME ставит окно вариантов: каретка набираемого текста, иначе конец прошлого набора.
    fn page_ime_area(&self) -> Option<egui::Rect> {
        if !self.keyboard.is_page_focused() || self.sidebar.is_editing() {
            return None;
        }
        let osr = self.engine.osr()?;
        let caret = self
            .engine
            .active()
            .and_then(|tab| osr.composition_caret(tab, self.composition.unwrap_or(usize::MAX)));
        let origin = self.page_area.min.to_vec2();
        Some(match caret {
            Some(rect) => egui::Rect::from_min_size(
                egui::pos2(rect.x as f32, rect.y as f32) + origin,
                egui::vec2(rect.width.max(1) as f32, rect.height as f32),
            ),
            None => egui::Rect::from_min_size(self.page_area.min, egui::vec2(1.0, 16.0)),
        })
    }

    fn open_tab(&mut self, url: &str, background: bool, opener: Option<TabId>) {
        let id = self.engine.add(url, background, opener);
        // Фоновые вкладки по ссылкам грузятся сразу, как в обычных браузерах.
        self.wake(id);
        self.on_tabs_changed();
    }

    fn wake(&self, id: TabId) {
        if let Some(gfx) = &self.gfx {
            self.engine.wake(id, platform::parent_handle(gfx.window()));
        }
    }

    fn start(&mut self) {
        self.started = true;
        let mut session = self.session.load();
        self.clock = Clock::new(session.clock);
        self.sites = std::mem::take(&mut session.sites);
        let settings_saved = self.settings_store.exists();
        self.settings = self.settings_store.load();
        // Профиль прежних версий без своих настроек: интерфейс был русским — не меняем его сам.
        if !settings_saved && !session.tabs.is_empty() {
            self.settings.language = i18n::Language::Russian;
        }
        shield::configure(self.settings.adblock, &self.settings.adblock_off);
        permissions::configure(&self.settings.site_permissions);
        downloads::set_folder(std::path::Path::new(&self.settings.download_folder));
        self.downloads = self.downloads_store.load();
        self.downloads.after_restart();
        self.apply_browser_settings(None);
        self.archive = self.archive_store.load();
        self.archive.prune(tidy::unix_now());
        // После обновления — вкладки прошлого раза при любой настройке: перезапуск был не ради
        // чистого листа.
        if !self.settings.restore_tabs && !update::after_setup() {
            // Чистый лист: остаются закреплённые, остальное не пропадает — оно в архиве.
            let at = tidy::unix_now();
            for tab in session.tabs.iter().filter(|tab| tab.pin.is_none()) {
                if engine::is_web_url(&tab.url) {
                    self.archive.add(&tab.url, &tab.title, at);
                }
            }
            session.tabs.retain(|tab| tab.pin.is_some());
            session.active = None;
            for space in &mut session.spaces {
                space.active = None;
            }
        }
        // Первая проверка вскоре после старта: вкладки могли устареть ещё в прошлый раз.
        self.tidy_at = Instant::now() + tidy::FIRST_TICK;
        self.sidebar.set_collapsed(session.sidebar_collapsed);
        if let Some(width) = session.sidebar_width {
            self.sidebar.set_width(width);
        }
        self.engine.restore(session, |url| resolve_input(url).as_deref() == Some(url));
        self.load_favicons();
        match Engine::launch_url().and_then(|argument| default_browser::target(&argument)) {
            Some(url) => self.open_tab(&url, false, None),
            None if self.engine.is_empty() => self.open_tab(Engine::home_url(), false, None),
            None => self.on_tabs_changed(),
        }
    }

    /// Значки восстановленных вкладок с диска: видно, какая где, до загрузки страниц.
    fn load_favicons(&mut self) {
        let tabs = self.engine.view().tabs;
        if let Some(gfx) = &self.gfx {
            for tab in &tabs {
                let image = self.favicons.load(&tab.page.url).and_then(|png| engine::decode_favicon(&png));
                if image.is_some() {
                    self.sidebar.set_icon(gfx.ctx(), tab.id, image);
                }
            }
        }
        self.favicons.prune(tabs.iter().map(|tab| tab.page.url.as_str()));
    }

    fn save_session(&mut self) {
        self.save_at = None;
        self.history.save();
        if !self.engine.is_exiting() {
            // Сессия — удобство: ошибка записи не должна ронять браузер.
            let mut session = self.engine.session();
            session.sidebar_collapsed = self.sidebar.is_collapsed();
            session.sidebar_width = Some(self.sidebar.width()).filter(|width| *width != SIDEBAR_WIDTH);
            session.clock = self.clock.now();
            session.sites = self.sites.clone();
            let _ = self.session.save(&session);
        }
        let _ = self.archive_store.save(&self.archive);
        let _ = self.settings_store.save(&self.settings);
        let _ = self.downloads_store.save(&self.downloads.saved());
    }

    fn copy(&mut self, text: String, note: &str) {
        if let Some(gfx) = &self.gfx {
            gfx.ctx().copy_text(text);
            self.sidebar.toast(note);
            gfx.window().request_redraw();
        }
    }

    /// Настройки для страниц. Поисковик — сразу; тема сайтов — каждой вкладке через DevTools
    /// (`ColorVariant` CEF до страниц без окна не доходит); сторонние cookies, «не отслеживать»,
    /// масштаб — в настройки профиля Chromium, когда он готов (`prefs_pending`, первая страница).
    /// `old` — прежние: меняем только изменившееся; `None` — всё.
    fn apply_browser_settings(&mut self, old: Option<&Settings>) {
        i18n::apply(self.settings.language);
        super::keys::apply(&self.settings.shortcuts);
        settings::set_search(self.settings.search);
        if old.is_none_or(|old| old.hide_ip != self.settings.hide_ip) {
            self.engine.set_hide_ip(self.settings.hide_ip);
        }
        if old.is_some_and(|old| old.site_theme != self.settings.site_theme) {
            for (tab, _) in self.engine.browsers() {
                self.send_dev_tools_all(tab, [video::color_scheme_message(self.settings.site_theme)]);
            }
        }
        if !self.prefs_pending {
            self.prefs_pending = !self.apply_prefs(old);
        }
    }

    /// `false` — профиль Chromium ещё не готов (нет ни одной страницы), повторить позже.
    fn apply_prefs(&self, old: Option<&Settings>) -> bool {
        let new = &self.settings;
        // Контекст живой страницы: у общего (`request_context_get_global_context`) до первой
        // страницы профиль не поднят, запись молча не проходит.
        let Some(context) = self
            .engine
            .browsers()
            .into_iter()
            .filter(|(id, _)| !self.engine.is_private_tab(*id))
            .find_map(|(_, browser)| browser.host()?.request_context())
        else {
            return false;
        };
        let changed = |field: fn(&Settings) -> u32| old.is_none_or(|old| field(old) != field(new));
        let pref = |name: &str, set: &dyn Fn(&cef::Value)| {
            engine::set_pref(&context, name, set);
        };
        if changed(|s| u32::from(s.block_third_party_cookies)) {
            // 1 — kBlockThirdParty, 0 — kOff (`content_settings::CookieControlsMode`).
            pref("profile.cookie_controls_mode", &|value| {
                value.set_int(i32::from(new.block_third_party_cookies));
            });
        }
        if changed(|s| u32::from(s.do_not_track)) {
            pref("enable_do_not_track", &|value| {
                value.set_bool(i32::from(new.do_not_track));
            });
        }
        if changed(|s| s.zoom) {
            // Масштаб по умолчанию основного хранилища (ключ "x" — `ChromeZoomLevelPrefs::GetPartitionKey`
            // для пустого пути). Chromium читает его при запуске: на ходу не применить без своего патча.
            if let Some(levels) = cef::dictionary_value_create() {
                levels.set_double(Some(&CefString::from("x")), settings::zoom_level(new.zoom));
                pref("partition.default_zoom_level", &|value| {
                    value.set_dictionary(Some(&mut levels.clone()));
                });
            }
        }
        true
    }

    fn sounds(&self, tab: TabId) -> bool {
        self.hearing.get(&tab).is_some_and(video::Hearing::sounding)
    }

    fn update_settings(&mut self, new: Settings) {
        let old = std::mem::replace(&mut self.settings, new);
        self.apply_browser_settings(Some(&old));
        downloads::set_folder(std::path::Path::new(&self.settings.download_folder));
        if old.adblock != self.settings.adblock || old.adblock_off != self.settings.adblock_off {
            self.adblock_changed();
        }
        self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
        self.request_redraw();
    }

    /// Ответ человека: странице и в настройки (или на сеанс); такие же вопросы того же сайта —
    /// тем же ответом.
    fn answer_permission(&mut self, id: u64, answer: permissions::Answer) {
        use permissions::Answer;
        let Some(index) = self.asks.iter().position(|ask| ask.id == id) else {
            return;
        };
        let ask = self.asks.remove(index);
        let allow = match answer {
            Answer::Allow | Answer::Once => Some(true),
            Answer::Block => Some(false),
            Answer::Dismiss => None,
        };
        self.engine.answer(id, allow);
        if let Some(allow) = allow {
            // Ответ в инкогнито — на сеанс: на диск не запоминаем.
            if answer == Answer::Once || self.engine.is_private_tab(ask.tab) {
                let kinds: Vec<_> = ask.kinds.iter().copied().filter(|kind| kind.once || !allow).collect();
                permissions::set_session(&ask.origin, &kinds, Some(allow));
                let top = self.tab_url(ask.tab).and_then(|url| passwords::origin(&url)).unwrap_or_default();
                self.once_sites.entry(ask.origin.clone()).or_default().push((ask.tab, top));
            } else {
                permissions::remember(&mut self.settings.site_permissions, &ask.origin, &ask.kinds, allow);
                permissions::configure(&self.settings.site_permissions);
                self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
            }
            let (settled, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.asks)
                .into_iter()
                .partition(|other| other.origin == ask.origin && permissions::decided(&other.origin, &other.kinds).is_some());
            self.asks = waiting;
            for other in settled {
                self.engine.answer(other.id, permissions::decided(&other.origin, &other.kinds));
            }
        }
        self.show_ask();
        self.focus_page();
    }

    /// Решение из карточки сайта или настроек: у себя и в хранилище Chromium (иначе он ответит
    /// по-старому сам). `once` — только на сеанс (и всегда в инкогнито).
    fn set_permission(&mut self, origin: &str, key: &str, allow: Option<bool>, once: bool) {
        let Some(kind) = permissions::Kind::by_key(key) else {
            return;
        };
        let private = self.engine.active().is_some_and(|tab| self.engine.is_private_tab(tab));
        if once || private {
            permissions::set_session(origin, &[*kind], allow);
            if let Some(tab) = self.engine.active() {
                self.once_sites.entry(origin.to_owned()).or_default().push((tab, origin.to_owned()));
            }
            self.sync_chromium(origin, kind, allow, true);
            return self.request_redraw();
        }
        permissions::set_session(origin, &[*kind], None);
        match allow {
            Some(allow) => permissions::remember(&mut self.settings.site_permissions, origin, &[*kind], allow),
            None => {
                if let Some(site) = self.settings.site_permissions.get_mut(origin) {
                    site.remove(key);
                    if site.is_empty() {
                        self.settings.site_permissions.remove(origin);
                    }
                }
            }
        }
        permissions::configure(&self.settings.site_permissions);
        self.sync_chromium(origin, kind, allow, false);
        self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
        self.request_redraw();
    }

    /// Решение — в хранилище Chromium: обычного профиля или всех (`everywhere`: сеанс и инкогнито).
    fn sync_chromium(&self, origin: &str, kind: &permissions::Kind, allow: Option<bool>, everywhere: bool) {
        let Some(content) = kind.content_type() else {
            return;
        };
        let mut contexts: Vec<cef::RequestContext> = Vec::new();
        for (tab, browser) in self.engine.browsers() {
            if !everywhere && self.engine.is_private_tab(tab) {
                continue;
            }
            let Some(mut context) = browser.host().and_then(|host| host.request_context()) else {
                continue;
            };
            if !contexts.iter().any(|known| known.is_same(Some(&mut context)) != 0) {
                contexts.push(context);
            }
        }
        let url = CefString::from(format!("{origin}/").as_str());
        let value = match allow {
            Some(true) => cef::ContentSettingValues::ALLOW,
            Some(false) => cef::ContentSettingValues::BLOCK,
            None => cef::ContentSettingValues::DEFAULT,
        };
        for context in contexts {
            context.set_content_setting(Some(&url), Some(&url), content, value);
        }
    }

    /// Сайты, которых больше нет во вкладках: их «только сейчас» снимается (и в Chromium).
    /// Вкладка ушла с сайта, где решили, — не в счёт, даже если вернётся.
    fn expire_once_permissions(&mut self) {
        let tops: HashMap<TabId, String> = self
            .engine
            .view()
            .tabs
            .iter()
            .filter_map(|tab| Some((tab.id, passwords::origin(&tab.page.url)?)))
            .collect();
        for places in self.once_sites.values_mut() {
            places.retain(|(tab, top)| tops.get(tab) == Some(top));
        }
        self.once_sites.retain(|_, places| !places.is_empty());
        let once_sites = &self.once_sites;
        let expired = permissions::expire_session(|origin| tops.values().any(|top| top == origin) || once_sites.contains_key(origin));
        for (origin, kinds) in expired {
            crate::log!("permissions: once-decisions of a closed site expired ({})", kinds.len());
            for kind in kinds {
                if permissions::decided(&origin, &[*kind]).is_none() {
                    self.sync_chromium(&origin, kind, None, true);
                }
            }
        }
    }

    /// Карточка сайта активной вкладки: защита подключения и решения по разрешениям.
    fn site_view(&mut self, view: &engine::TabsView) -> ui::SiteView {
        let (Some(tab), Some(page)) = (view.active, view.active_page()) else {
            return ui::SiteView::default();
        };
        let key = (tab, page.url.clone(), page.loading);
        if self.site_info.as_ref().is_none_or(|(known, _)| *known != key) {
            let info = self.engine.active_browser().map(|browser| site::info(&browser, &page.url)).unwrap_or_default();
            self.site_info = Some((key, info));
        }
        let info = self.site_info.as_ref().map(|(_, info)| info.clone()).unwrap_or_default();
        let origin = passwords::origin(&page.url).unwrap_or_default();
        let permissions = if origin.is_empty() {
            Vec::new()
        } else {
            permissions::KINDS
                .iter()
                .filter(|kind| kind.remembered())
                .map(|kind| (kind, permissions::state(&origin, kind)))
                .collect()
        };
        ui::SiteView { origin, info, permissions, private: self.engine.is_private_tab(tab) }
    }

    /// Сертификат активной страницы — в окне Windows.
    fn show_certificate(&mut self) {
        let (Some(browser), Some(gfx)) = (self.engine.active_browser(), &self.gfx) else {
            return;
        };
        let chain = site::chain(&browser);
        if chain.is_empty() {
            return self.sidebar.toast(tr!("У этой страницы нет сертификата", "This page has no certificate"));
        }
        let url = self.engine.view().active_page().map(|page| page.url.clone()).unwrap_or_default();
        let title = trf!("Сертификат {}", "Certificate for {}", permissions::display(&passwords::origin(&url).unwrap_or_default()));
        platform::show_certificate(gfx.window(), chain, &title);
    }

    /// Адрес страницы вкладки сейчас.
    fn tab_url(&self, tab: TabId) -> Option<String> {
        self.engine.view().tabs.into_iter().find(|info| info.id == tab).map(|info| info.page.url)
    }

    /// Сообщение формы входа. Сайт — из адреса вкладки; сообщение прежней страницы (адрес уже
    /// другой) не в счёт.
    fn password_signal(&mut self, tab: TabId, signal: passwords::Signal) {
        use passwords::Signal;
        let Some(origin) = self.tab_url(tab).and_then(|url| passwords::origin(&url)) else {
            return;
        };
        let private = self.engine.is_private_tab(tab);
        match signal {
            Signal::Focus { origin: claimed, field } if claimed == origin && self.engine.active() == Some(tab) => {
                let items = self.passwords.suggestions(&origin);
                let menu = (!items.is_empty()).then(|| ui::FillMenu { tab, origin, field, items });
                self.sidebar.set_fill(menu);
                self.request_redraw();
            }
            Signal::Focus { .. } => {}
            Signal::Blur => {
                if self.sidebar.fill_tab() == Some(tab) {
                    self.sidebar.set_fill(None);
                    self.request_redraw();
                }
            }
            // Инкогнито: подставить можно, а сохранять — нет (на диск из него ничего не пишем).
            Signal::Try { origin: claimed, mut username, password } if claimed == origin && !private && self.settings.save_passwords => {
                if username.is_empty() {
                    if let Some((_, user, _)) = self.password_users.get(&tab).filter(|(site, _, at)| {
                        *site == super::tidy::site(&origin) && at.elapsed() < USERNAME_STEP_MEMORY
                    }) {
                        username = user.clone();
                    }
                }
                self.password_tries.insert(tab, PasswordTry { origin, username, password, at: Instant::now() });
            }
            Signal::Try { .. } => {}
            Signal::User { origin: claimed, username } if claimed == origin && !private => {
                self.password_users.insert(tab, (super::tidy::site(&origin).to_owned(), username, Instant::now()));
            }
            Signal::User { .. } => {}
            Signal::Done { origin: claimed } if claimed == origin => {
                if let Some(attempt) = self.password_tries.remove(&tab).filter(|attempt| attempt.origin == origin) {
                    self.offer_save(tab, attempt, &origin);
                }
            }
            Signal::Done { .. } => {}
            Signal::Page { origin: claimed, form } if claimed == origin => {
                // Вкладка ушла дальше с сайта входа и страницы после него: вопрос снимается.
                let site = super::tidy::site(&origin).to_owned();
                let before = self.save_offers.len();
                self.save_offers.retain(|offer| offer.tab != tab || offer.sites.contains(&site));
                let dropped = before != self.save_offers.len();
                // После отправки снова форма с паролем на том же сайте — вход не удался.
                if let Some(attempt) = self.password_tries.remove(&tab) {
                    let failed = form && attempt.origin == origin;
                    if attempt.at.elapsed() < PASSWORD_TRY_MEMORY && !failed {
                        self.offer_save(tab, attempt, &origin);
                    }
                }
                if dropped {
                    self.show_ask();
                }
            }
            Signal::Page { .. } => {}
        }
    }

    /// Вход удался: предложить сохранить или обновить, если в хранилище не то же самое.
    fn offer_save(&mut self, tab: TabId, attempt: PasswordTry, landing: &str) {
        let Some((offer, username)) = self.passwords.offer(&attempt.origin, &attempt.username, &attempt.password) else {
            return;
        };
        crate::log!("passwords: tab {tab}: offer to {} for {}", if offer == passwords::Offer::Update { "update" } else { "save" }, attempt.origin);
        self.save_offers.retain(|offer| offer.tab != tab);
        let id = self.next_offer;
        self.next_offer += 1;
        let sites = [super::tidy::site(&attempt.origin).to_owned(), super::tidy::site(landing).to_owned()];
        self.save_offers.push(SaveOffer {
            id,
            tab,
            origin: attempt.origin,
            username,
            password: attempt.password,
            update: offer == passwords::Offer::Update,
            sites,
        });
        self.show_ask();
    }

    fn answer_save_password(&mut self, id: u64, answer: engine::SaveAnswer) {
        let Some(index) = self.save_offers.iter().position(|offer| offer.id == id) else {
            return;
        };
        let offer = self.save_offers.remove(index);
        match answer {
            engine::SaveAnswer::Save => {
                self.passwords.store(&offer.origin, &offer.username, &offer.password);
                crate::log!("passwords: {} for {}", if offer.update { "updated" } else { "saved" }, offer.origin);
                self.sidebar.toast(if offer.update { tr!("Пароль обновлён", "Password updated") } else { tr!("Пароль сохранён", "Password saved") });
                self.refresh_passwords();
            }
            engine::SaveAnswer::Never => {
                self.passwords.set_never(&offer.origin, true);
                self.sidebar.toast(tr!("На этом сайте Pilot не будет предлагать сохранить пароль", "Pilot won't offer to save passwords on this site"));
                self.refresh_passwords();
            }
            engine::SaveAnswer::Dismiss => {}
        }
        self.show_ask();
        self.focus_page();
    }

    /// Подставить выбранный вход: только в источник вкладки и только из его подсказок.
    fn fill_password(&mut self, tab: TabId, key: &passwords::Key) {
        self.sidebar.set_fill(None);
        let Some(origin) = self.tab_url(tab).and_then(|url| passwords::origin(&url)) else {
            return;
        };
        if !self.passwords.suggestions(&origin).contains(key) {
            return;
        }
        let Some(login) = self.passwords.find(key) else {
            return;
        };
        let expression = passwords::fill_expression(&origin, &login.username, &login.password);
        self.send_dev_tools_all(tab, video::evaluate(tab, &expression));
        self.passwords.touch(key);
        self.focus_page();
        self.request_redraw();
    }

    /// Показ, копирование, экспорт — после проверки Windows (раз в `VERIFIED_FOR`).
    fn guarded(&mut self, action: Guarded) {
        if self.verified_until.is_some_and(|until| Instant::now() < until) {
            return self.run_guarded(action);
        }
        let asking = self.after_verify.replace(action).is_some();
        let Some(gfx) = self.gfx.as_ref().filter(|_| !asking) else {
            return;
        };
        let message = match self.after_verify {
            Some(Guarded::Export) => tr!("Pilot выгрузит сохранённые пароли в файл. Подтвердите, что это вы.", "Pilot will export saved passwords to a file. Confirm that it's you."),
            _ => tr!("Pilot покажет сохранённый пароль. Подтвердите, что это вы.", "Pilot will show a saved password. Confirm that it's you."),
        };
        let proxy = self.proxy.clone();
        platform::verify_user(gfx.window(), message, move |verified| {
            let _ = proxy.send_event(AppEvent::Verified(verified));
        });
    }

    fn run_guarded(&mut self, action: Guarded) {
        match action {
            Guarded::Reveal(key) => {
                self.revealed.insert(key);
                self.refresh_passwords();
            }
            Guarded::Copy(key) => {
                if let Some(login) = self.passwords.find(&key) {
                    let password = login.password.clone();
                    self.copy(password, tr!("Пароль скопирован", "Password copied"));
                }
            }
            Guarded::Export => self.export_passwords(),
        }
    }

    /// CSV в формате Chrome — в файл, который выберет человек.
    fn export_passwords(&mut self) {
        let Some(gfx) = &self.gfx else {
            return;
        };
        let text = self.passwords.export_csv();
        let count = self.passwords.logins().len();
        crate::log!("passwords: export of {count}");
        let proxy = self.proxy.clone();
        let title = tr!("Экспорт паролей", "Export passwords");
        platform::save_file(gfx.window(), title, &downloads::current_folder(), "Pilot Passwords.csv", platform::CSV_FILE, move |chosen| {
            let Some(path) = chosen else {
                return;
            };
            let note = match std::fs::write(&path, text) {
                Ok(()) => trf!("Паролей выгружено: {count}. Файл не зашифрован — удалите его после переноса", "Passwords exported: {count}. The file isn't encrypted — delete it after the transfer"),
                Err(error) => trf!("Не удалось сохранить файл: {error}", "Couldn't save the file: {error}"),
            };
            let _ = proxy.send_event(AppEvent::PasswordsSaved(note));
        });
    }

    fn passwords_read(&mut self, path: std::path::PathBuf, result: Result<(Vec<passwords::Login>, usize), String>) {
        let note = match result {
            Ok((logins, skipped)) => {
                let merged = self.passwords.merge(logins);
                crate::log!("passwords: import: {merged:?}, skipped {skipped}");
                let mut note = trf!("Добавлено паролей: {}", "Passwords added: {}", merged.added);
                if merged.same > 0 {
                    note.push_str(&trf!(", уже были: {}", ", already there: {}", merged.same));
                }
                if merged.kept > 0 {
                    note.push_str(&trf!(", оставлены ваши (в файле другой пароль): {}", ", kept yours (the file has a different password): {}", merged.kept));
                }
                if skipped > 0 {
                    note.push_str(&trf!(", пропущено строк без сайта или пароля: {skipped}", ", skipped rows without a site or password: {skipped}"));
                }
                note.push('.');
                (note, Some(path))
            }
            Err(error) => {
                crate::log!("passwords: import failed: {error}");
                (error, None)
            }
        };
        self.sidebar.set_import_note(Some(note));
        self.refresh_passwords();
    }

    /// Список паролей для панели: показанные — с паролем, остальные без.
    fn refresh_passwords(&mut self) {
        let entries = self
            .passwords
            .logins()
            .iter()
            .map(|login| {
                let key = passwords::Key { origin: login.origin.clone(), username: login.username.clone() };
                let revealed = self.revealed.contains(&key).then(|| login.password.clone());
                ui::PasswordEntry { key, revealed }
            })
            .collect();
        self.sidebar.set_passwords(ui::PasswordsView { entries, never: self.passwords.never().to_vec() });
        self.request_redraw();
    }

    /// Вопрос активной вкладки — в интерфейс (во весь экран не показываем: ждёт выхода).
    fn show_ask(&mut self) {
        let active = self.engine.active();
        let ask = self.asks.iter().find(|ask| Some(ask.tab) == active).cloned();
        let offer = if ask.is_some() { None } else { self.save_offers.iter().find(|offer| Some(offer.tab) == active) };
        self.sidebar.set_save_offer(offer.map(|offer| ui::SaveOffer {
            id: offer.id,
            origin: offer.origin.clone(),
            username: offer.username.clone(),
            update: offer.update,
        }));
        self.sidebar.set_ask(ask);
        if self.sidebar.fill_tab().is_some_and(|tab| Some(tab) != active) {
            self.sidebar.set_fill(None);
        }
        self.request_redraw();
    }

    /// Вкладка ушла на другой адрес или закрыта: её вопросы остаются без ответа.
    fn drop_asks(&mut self, keep: impl Fn(&permissions::Ask) -> bool) {
        let (kept, dropped): (Vec<_>, Vec<_>) = std::mem::take(&mut self.asks).into_iter().partition(|ask| keep(ask));
        self.asks = kept;
        if !dropped.is_empty() {
            for ask in dropped {
                self.engine.answer(ask.id, None);
            }
            self.show_ask();
        }
    }

    /// Собранные cookies — в файл, который выберет человек (`platform::save_text_file`).
    fn save_cookies(&mut self, site: Option<String>, entries: Vec<cookies::Entry>) {
        if entries.is_empty() {
            return self.sidebar.toast(if site.is_some() { tr!("У этого сайта нет cookies", "This site has no cookies") } else { tr!("Cookies нет", "No cookies") });
        }
        let Some(gfx) = &self.gfx else {
            return;
        };
        // Сам файл и значения — не в журнал: это входы на сайты.
        crate::log!("cookies: export of {} ({})", entries.len(), site.as_deref().unwrap_or("all sites"));
        let name = site.as_ref().map_or_else(|| "cookies.txt".to_owned(), |site| format!("cookies-{site}.txt"));
        let text = cookies::netscape(&entries);
        let count = entries.len();
        let proxy = self.proxy.clone();
        platform::save_text_file(gfx.window(), tr!("Сохранить cookies", "Save cookies"), &downloads::current_folder(), &name, move |chosen| {
            let Some(path) = chosen else {
                return;
            };
            let note = match std::fs::write(&path, text) {
                Ok(()) => trf!("Cookies сохранены ({count}): {}", "Cookies saved ({count}): {}", path.file_name().unwrap_or_default().to_string_lossy()),
                Err(error) => trf!("Не удалось сохранить cookies: {error}", "Couldn't save cookies: {error}"),
            };
            let _ = proxy.send_event(AppEvent::CookiesSaved(note));
        });
    }

    fn clear_data(&mut self, kind: ClearData) {
        match kind {
            ClearData::History => {
                self.history.clear();
                self.history.save();
                self.sidebar.toast(tr!("История очищена", "History cleared"));
            }
            ClearData::Cache => {
                if let Some(context) = cef::request_context_get_global_context() {
                    context.clear_http_cache(None);
                }
                self.sidebar.toast(tr!("Кэш очищен", "Cache cleared"));
            }
            ClearData::Cookies => {
                if let Some(cookies) = cef::cookie_manager_get_global_manager(None) {
                    cookies.delete_cookies(None, None, None);
                }
                // Хранилища сайтов (localStorage, IndexedDB, Service Worker…) Chromium стирает по
                // источникам: известные нам — из истории и открытых вкладок.
                let view = self.engine.view();
                let mut hosts: Vec<String> = self.history.hosts().into_iter().map(str::to_owned).collect();
                hosts.extend(view.tabs.iter().map(|tab| super::history::host(&tab.page.url).to_owned()));
                hosts.sort_unstable();
                hosts.dedup();
                let messages = hosts.iter().filter(|host| !host.is_empty()).flat_map(|host| {
                    ["https", "http"].map(|scheme| {
                        video::devtools_command(
                            "Storage.clearDataForOrigin",
                            serde_json::json!({ "origin": format!("{scheme}://{host}"), "storageTypes": "all" }),
                        )
                    })
                });
                let messages: Vec<String> = messages.collect();
                if let Some(tab) = view.active.or_else(|| view.tabs.iter().find(|tab| !tab.sleeping).map(|tab| tab.id)) {
                    self.send_dev_tools_all(tab, messages);
                }
                self.sidebar.toast(tr!("Cookies и данные сайтов удалены", "Cookies and site data deleted"));
            }
        }
        self.request_redraw();
    }

    /// Блокировщик включили или выключили: страница грузится заново, уже с новыми правилами.
    fn adblock_changed(&mut self) {
        shield::configure(self.settings.adblock, &self.settings.adblock_off);
        self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
        self.engine.run(Command::Reload);
        self.request_redraw();
    }

    /// Сообщения DevTools странице вкладки; страницы ещё нет — дождутся её (`BrowserReady`).
    fn send_dev_tools_all(&mut self, tab: TabId, messages: impl IntoIterator<Item = String>) {
        let browser = self.engine.browsers().into_iter().find(|(id, _)| *id == tab);
        match browser.and_then(|(_, browser)| browser.host()) {
            Some(host) => {
                for message in messages {
                    host.send_dev_tools_message(Some(message.as_bytes()));
                }
            }
            None => {
                if self.engine.view().tabs.iter().any(|info| info.id == tab) {
                    self.dev_tools_pending.entry(tab).or_default().extend(messages);
                }
            }
        }
    }

    /// Скрипт замера встал в новый документ: стили скрытия рекламы по правилам сайта и, если
    /// можно, сбор классов страницы для общих правил.
    fn apply_cosmetic(&mut self, tab: TabId) {
        self.cosmetic.remove(&tab);
        let view = self.engine.view();
        let Some(url) = view.tabs.iter().find(|info| info.id == tab).map(|info| info.page.url.clone()) else {
            return;
        };
        let Some(cosmetic) = shield::cosmetic(&url) else {
            return;
        };
        let mut messages = Vec::new();
        if !cosmetic.css.is_empty() {
            messages.extend(video::evaluate(tab, &format!("pilotHide({})", serde_json::Value::String(cosmetic.css))));
        }
        if let Some(exceptions) = cosmetic.generic {
            self.cosmetic.insert(tab, exceptions);
            messages.extend(video::evaluate(tab, "pilotCollect()"));
        }
        self.send_dev_tools_all(tab, messages);
    }

    /// Отметка часов: активная вкладка и её сайт используются сейчас.
    fn touch(&mut self) -> u64 {
        let now = self.clock.now();
        self.engine.tick(now);
        let view = self.engine.view();
        let active = view.tabs.iter().find(|tab| Some(tab.id) == view.active && !tab.private);
        if let Some(page) = active.map(|tab| &tab.page).filter(|page| engine::is_web_url(&page.url)) {
            self.sites.insert(tidy::site(&page.url).to_owned(), now);
        }
        now
    }

    /// Давно не открытые вкладки — в архив (`tidy::stale`).
    fn tidy(&mut self) {
        self.tidy_at = Instant::now() + tidy::tick();
        if self.context_ready {
            shield::refresh_lists();
            update::tick(self.settings.auto_update);
        }
        let now = self.touch();
        tidy::prune_sites(&mut self.sites, now);
        // В инкогнито список — приватные: их в архив (на диск) не убираем.
        if self.settings.tidy_hours == 0 || self.fullscreen.is_some() || self.engine.is_private() {
            return;
        }
        let view = self.engine.view();
        let after = u64::from(self.settings.tidy_hours) * tidy::hour();
        // Вкладки в окне (активная и её разделение) не убираем.
        let keep = |id: TabId| view.panes.iter().any(|(pane, _)| *pane == id) || self.sounds(id) || self.capturing.contains(&id);
        let stale = tidy::stale(&view.tabs, &self.sites, now, after, keep);
        if stale.is_empty() {
            return;
        }
        let at = tidy::unix_now();
        for tab in view.tabs.iter().filter(|tab| stale.contains(&tab.id)) {
            if engine::is_web_url(&tab.page.url) {
                self.archive.add(&tab.page.url, &tab.page.title, at);
            }
            self.engine.discard(tab.id);
        }
        self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
    }

    fn command(&mut self, command: Command) {
        if matches!(command, Command::FocusAddress | Command::NewTab | Command::NewTabBeside | Command::ToggleSidebar)
            && self.fullscreen.is_some()
        {
            // Адресная строка и сайдбар — в окне, не поверх видео.
            self.exit_fullscreen(true);
            if command == Command::ToggleSidebar {
                return;
            }
        }
        match command {
            Command::ExitFullscreen => self.exit_fullscreen(true),
            Command::ToggleMaximize => self.toggle_maximize(),
            Command::Minimize | Command::DragWindow => {
                if let Some(gfx) = &self.gfx {
                    let window = gfx.window();
                    match command {
                        Command::Minimize => platform::minimize(window),
                        // Системное перемещение: прилипание к краям, встряхивание — как у заголовка.
                        _ => drop(window.drag_window()),
                    }
                }
            }
            Command::CloseWindow => self.close_requested = true,
            Command::FocusAddress => self.focus_address(false),
            Command::NewTab => self.focus_address(true),
            Command::FocusPage => self.focus_page(),
            Command::Open { url, background, opener } => {
                self.open_tab(&url, background, opener);
                if !background {
                    self.focus_page();
                }
            }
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
            Command::SelectSpace(id) => {
                self.engine.select_space(id);
                self.space_switched();
            }
            Command::SelectSpaceIndex(index) => {
                self.engine.select_space_at(Some(index), 0);
                self.space_switched();
            }
            Command::SelectSpaceOffset(offset) => {
                self.engine.select_space_at(None, offset);
                self.space_switched();
            }
            Command::NewSpace if !self.engine.is_private() => {
                // Следующий цвет по кругу, без «без цвета»: новое сразу отличается от остальных.
                let count = self.engine.space_count();
                let name = trf!("Пространство {}", "Space {}", count + 1);
                let color = (count % (ui::SPACE_COLORS.len() - 1) + 1) as u8;
                let id = self.engine.new_space(name.clone(), color);
                self.space_switched();
                if self.sidebar.is_collapsed() {
                    self.command(Command::ToggleSidebar);
                }
                self.sidebar.rename_space(id, &name);
                self.focus_shell();
            }
            Command::RenameSpace(id, name) => {
                self.engine.edit_space(id, |space| space.name = name);
                self.on_tabs_changed();
            }
            Command::SetSpaceColor(id, color) => {
                self.engine.edit_space(id, |space| space.color = color);
                self.on_tabs_changed();
            }
            Command::DeleteSpace(id) => {
                // Вкладки удалённого пространства не пропадают: они в архиве.
                let at = tidy::unix_now();
                for (url, title) in self.engine.delete_space(id) {
                    if engine::is_web_url(&url) {
                        self.archive.add(&url, &title, at);
                    }
                }
                self.space_switched();
            }
            Command::MoveToSpace(tab, space) => {
                self.engine.move_to_space(tab, space);
                self.on_tabs_changed();
            }
            Command::SplitWith(id) => {
                if !self.engine.split_with(id) {
                    // Рядом нельзя (избранное, уже `MAX_PANES` панелей): просто переходим на неё.
                    self.sidebar.toast(&trf!("Рядом не открыть: избранное или уже {MAX_PANES} вкладки", "Can't open beside: it's a favorite, or {MAX_PANES} tabs are already open side by side"));
                    self.engine.select(id);
                }
                self.on_tabs_changed();
                self.focus_page();
            }
            Command::OpenBeside(url) => {
                // Новая вкладка — в фоне под активной, затем рядом с ней; нельзя — обычной вкладкой.
                let id = self.engine.add(&url, true, self.engine.active());
                self.wake(id);
                if !self.engine.split_with(id) {
                    self.engine.select(id);
                }
                self.on_tabs_changed();
                self.focus_page();
            }
            Command::NewTabBeside => {
                if self.engine.active().is_none() {
                    self.focus_address(true);
                } else if self.engine.view().can_split() {
                    self.focus_shell();
                    self.sidebar.start_new_tab_beside();
                    self.request_redraw();
                } else {
                    self.sidebar.toast(&trf!("Рядом не открыть: избранное или уже {MAX_PANES} вкладки", "Can't open beside: it's a favorite, or {MAX_PANES} tabs are already open side by side"));
                }
            }
            Command::Unsplit(id) => {
                self.engine.unsplit(id);
                self.on_tabs_changed();
                self.focus_page();
            }
            Command::UnsplitAll(id) => {
                self.engine.unsplit_all(id);
                self.on_tabs_changed();
                self.focus_page();
            }
            Command::ResizeSplit(sizes) => {
                self.engine.resize_split(&sizes);
                self.on_tabs_changed();
            }
            Command::Move { id, section, index } => {
                self.engine.move_tab(id, section, index);
                self.on_tabs_changed();
            }
            Command::Arrange { id, rows } => {
                self.engine.arrange(id, &rows);
                self.on_tabs_changed();
            }
            Command::Place(id, section) => {
                self.engine.place(id, section);
                self.on_tabs_changed();
            }
            Command::ToggleSidebar => {
                let tuning = self.sidebar.tuning();
                let split = self.split();
                match &mut self.morph {
                    Some(morph) => morph.reverse(&tuning),
                    // В разделении снимков нет: живые кадры панелей растянуты по ходу.
                    None if split => {}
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
            Command::SelectSounding => {
                // Следующая звучащая после активной, по кругу.
                let view = self.engine.view();
                let from = view.active.and_then(|id| view.tabs.iter().position(|tab| tab.id == id)).map_or(0, |at| at + 1);
                let next = view.tabs.iter().cycle().skip(from).take(view.tabs.len()).find(|tab| self.sounds(tab.id));
                if let Some(id) = next.map(|tab| tab.id).filter(|&id| view.active != Some(id)) {
                    self.engine.select(id);
                    self.on_tabs_changed();
                    self.focus_page();
                }
            }
            Command::Repin(id) => {
                self.engine.repin(id);
                self.on_tabs_changed();
            }
            Command::GoPinned(id) => self.engine.go_pinned(id),
            Command::OpenExternal(argument) => {
                let url = default_browser::target(&argument);
                crate::log!("launched again: {}", url.as_deref().map_or("no address", engine::scheme_of));
                if let Some(url) = url {
                    self.open_tab(&url, false, None);
                    self.focus_page();
                }
                if let Some(gfx) = &self.gfx {
                    platform::bring_to_front(gfx.window());
                }
            }
            Command::CheckUpdate => {
                update::check_now();
                self.request_redraw();
            }
            Command::InstallUpdate => {
                update::install_on_exit();
                self.close_requested = true;
                self.request_redraw();
            }
            Command::MakeDefaultBrowser => {
                if let Err(code) = default_browser::register() {
                    crate::log!("default browser: registry write failed, code {code}");
                }
                default_browser::choose();
            }
            Command::SetTidyHours(hours) => {
                self.settings.tidy_hours = hours;
                self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
                self.request_redraw();
            }
            Command::OpenSettings => {
                if self.fullscreen.is_some() {
                    self.exit_fullscreen(true);
                }
                self.refresh_passwords();
                self.sidebar.open_settings();
                self.focus_shell();
                self.request_redraw();
            }
            Command::UpdateSettings(new) => self.update_settings(*new),
            Command::AnswerPermission(id, answer) => self.answer_permission(id, answer),
            Command::OpenDownloads => {
                self.sidebar.open_downloads();
                self.focus_shell();
                self.request_redraw();
            }
            Command::CancelDownload(id) => engine::cancel_download(id),
            Command::OpenFile(path) => platform::open_path(&path),
            Command::ShowFile(path) => platform::show_in_folder(&path),
            Command::ClearDownloads => {
                self.downloads.clear_finished();
                self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
                self.request_redraw();
            }
            Command::ChooseDownloadFolder => {
                if let Some(gfx) = &self.gfx {
                    crate::log!("downloads: folder dialog");
                    let proxy = self.proxy.clone();
                    platform::pick_folder(gfx.window(), tr!("Папка загрузок", "Downloads folder"), &downloads::current_folder(), move |chosen| {
                        if let Some(path) = chosen {
                            let _ = proxy.send_event(AppEvent::DownloadFolder(path));
                        }
                    });
                }
            }
            Command::ExportCookies(_) if self.engine.is_private() => {
                self.sidebar.toast(tr!("В инкогнито cookies не выгружаются", "Cookies can't be exported in incognito"));
            }
            Command::ExportCookies(url) => {
                let site = url.map(|url| super::tidy::site(&url).to_owned());
                let proxy = self.proxy.clone();
                let only = site.clone();
                if !cookies::collect(site.clone(), move |entries| {
                    let _ = proxy.send_event(AppEvent::CookiesCollected(only, entries));
                }) {
                    self.sidebar.toast(tr!("Хранилище cookies недоступно", "Cookie storage is unavailable"));
                }
            }
            Command::OpenPasswords => {
                if self.fullscreen.is_some() {
                    self.exit_fullscreen(true);
                }
                self.refresh_passwords();
                self.sidebar.open_passwords();
                self.focus_shell();
                self.request_redraw();
            }
            Command::FillPassword { tab, key } => self.fill_password(tab, &key),
            Command::AnswerSavePassword(id, answer) => self.answer_save_password(id, answer),
            Command::RevealPassword(key) => self.guarded(Guarded::Reveal(key)),
            Command::CopyPassword(key) => self.guarded(Guarded::Copy(key)),
            Command::ExportPasswords => {
                if self.passwords.logins().is_empty() {
                    self.sidebar.toast(tr!("Сохранённых паролей нет", "No saved passwords"));
                } else {
                    self.guarded(Guarded::Export);
                }
            }
            Command::HidePasswords => {
                self.revealed.clear();
                self.refresh_passwords();
            }
            Command::DeletePassword(key) => {
                self.passwords.remove(&key);
                self.revealed.remove(&key);
                crate::log!("passwords: removed one for {}", key.origin);
                self.sidebar.toast(tr!("Пароль удалён", "Password deleted"));
                self.refresh_passwords();
            }
            Command::ForgetNever(origin) => {
                self.passwords.set_never(&origin, false);
                self.refresh_passwords();
            }
            Command::ImportPasswords => {
                if let Some(gfx) = &self.gfx {
                    let proxy = self.proxy.clone();
                    let title = tr!("Импорт паролей из CSV", "Import passwords from CSV");
                    platform::open_file(gfx.window(), title, &downloads::current_folder(), platform::CSV_FILE, move |chosen| {
                        if let Some(path) = chosen {
                            let result = passwords::read_csv(&path);
                            let _ = proxy.send_event(AppEvent::PasswordsRead(path, result));
                        }
                    });
                }
            }
            Command::DeleteImportFile(path) => {
                let note = match std::fs::remove_file(&path) {
                    Ok(()) => tr!("Файл удалён", "File deleted").to_owned(),
                    Err(error) => trf!("Не удалось удалить файл: {error}", "Couldn't delete the file: {error}"),
                };
                self.sidebar.set_import_note(None);
                self.sidebar.toast(&note);
            }
            Command::SetPermission { origin, kind, allow, once } => self.set_permission(&origin, kind, allow, once),
            Command::ShowCertificate => self.show_certificate(),
            Command::ClearData(kind) => self.clear_data(kind),
            Command::CopyUrl => {
                let url = self.engine.view().active_page().map(|page| page.url.clone()).unwrap_or_default();
                if !url.is_empty() {
                    self.copy(url, tr!("Адрес скопирован", "Address copied"));
                }
            }
            Command::CopyText(text) => self.copy(text, tr!("Скопировано", "Copied")),
            Command::ReloadTab(id) => self.engine.reload_tab(id),
            Command::CopyImage(id, url) => self.engine.copy_image(id, &url),
            Command::DevTools(target) => {
                let target = target.map(|(id, x, y)| (id, Some((x, y)))).or_else(|| Some((self.engine.active()?, None)));
                if let Some((id, at)) = target {
                    self.engine.show_dev_tools(id, at);
                }
            }
            Command::CloseOthers(id) => self.engine.close_others(id, false),
            Command::CloseBelow(id) => self.engine.close_others(id, true),
            Command::SetAdblock(on) => {
                self.settings.adblock = on;
                self.adblock_changed();
            }
            Command::SetAdblockSite(site, on) => {
                self.settings.adblock_off.retain(|off| *off != site);
                if !on {
                    self.settings.adblock_off.push(site);
                }
                self.adblock_changed();
            }
            Command::ReopenClosed => {
                if let Some(url) = self.engine.reopen_url() {
                    self.open_tab(&url, false, None);
                }
            }
            Command::TogglePrivate => {
                if self.fullscreen.is_some() {
                    self.exit_fullscreen(true);
                }
                if self.engine.is_private() {
                    self.engine.leave_private();
                    self.sync_private();
                } else {
                    self.enter_private();
                    // Первая приватная — из панели новой вкладки.
                    self.focus_address(true);
                }
            }
            Command::OpenPrivate(url) => {
                self.enter_private();
                self.open_tab(&url, false, None);
                self.focus_page();
            }
            // Ctrl+F: прошлый текст только подсвечиваем. F3: сразу к совпадению, и с закрытой строкой.
            Command::Find | Command::FindAgain(_) => {
                if self.engine.active().is_none() || self.fullscreen.is_some() {
                    return;
                }
                let reopened = if self.sidebar.is_find_open() {
                    None
                } else {
                    self.focus_shell();
                    self.sidebar.open_find()
                };
                match command {
                    Command::FindAgain(forward) => {
                        let text = self.sidebar.find_query().to_owned();
                        self.find(&text, forward, true);
                    }
                    _ => {
                        self.focus_shell();
                        self.sidebar.open_find();
                        if let Some(text) = reopened {
                            self.find(&text, true, false);
                        }
                    }
                }
                self.request_redraw();
            }
            Command::FindText { text, forward } => self.find(&text, forward, true),
            Command::FindClose => {
                // Текущее совпадение остаётся выделенным, как в Chrome.
                self.stop_find(false);
                self.focus_page();
            }
            command => self.engine.run(command),
        }
    }

    /// В окне не одна вкладка (разделение), и ни одна не развёрнута на весь экран.
    fn split(&self) -> bool {
        self.fullscreen.is_none() && self.engine.panes().len() > 1
    }

    /// Под какие прямоугольники Chromium раскладывает страницы окна: панели разделения делят
    /// `layout_area`; в полноэкранном режиме — одна его вкладка на всю область.
    fn layout_panes(&self) -> Vec<(TabId, egui::Rect)> {
        if let Some(tab) = self.fullscreen {
            return vec![(tab, self.layout_area)];
        }
        let panes = self.engine.panes();
        let shares: Vec<f32> = panes.iter().map(|(_, share)| *share).collect();
        panes.iter().map(|(tab, _)| *tab).zip(ui::pane_rects(self.layout_area, &shares)).collect()
    }

    fn pane_rect(&self, tab: TabId) -> Option<egui::Rect> {
        self.panes.iter().find(|(pane, _)| *pane == tab).map(|(_, rect)| *rect)
    }

    /// Страница под точкой окна (точки egui): её вкладка; интерфейс поверх страницы — не она.
    fn pane_at(&self, pos: egui::Pos2) -> Option<TabId> {
        let gfx = self.gfx.as_ref()?;
        if self.sidebar.covers(gfx.ctx(), pos) {
            return None;
        }
        self.panes.iter().find(|(_, rect)| rect.contains(pos)).map(|(tab, _)| *tab)
    }

    /// Панель разделения становится активной (щелчок в ней, её меню, её видео на весь экран):
    /// адресная строка и клавиатура — её.
    fn activate_pane(&mut self, tab: TabId) {
        if self.engine.active() == Some(tab) {
            return;
        }
        self.engine.select(tab);
        if let Some(rect) = self.pane_rect(tab) {
            self.page_area = rect;
        }
        self.on_tabs_changed();
    }

    /// Размеры страниц сообщаем CEF; скрытые вкладки не рисуются и притормаживают.
    fn place_pages(&mut self) {
        // Спящие панели разделения (после перезапуска) просыпаются вместе с активной.
        for id in self.engine.sleeping_panes() {
            self.wake(id);
        }
        let (Some(gfx), Some(osr)) = (&self.gfx, self.engine.osr()) else {
            return;
        };
        let area = self.layout_area;
        if !area.is_positive() {
            return;
        }
        let scale = gfx.ctx().pixels_per_point();
        let window = gfx.window().inner_position().map(|pos| (pos.x, pos.y)).unwrap_or_default();
        let view = |rect: egui::Rect| osr::View {
            size: (rect.width().round() as i32, rect.height().round() as i32),
            origin: (window.0 + (rect.min.x * scale).round() as i32, window.1 + (rect.min.y * scale).round() as i32),
        };
        let panes: Vec<(TabId, osr::View)> = self.layout_panes().into_iter().map(|(tab, rect)| (tab, view(rect))).collect();
        let change = osr.set_views(view(area), &panes, scale, screen_bounds(gfx.window(), scale));
        let browsers = self.engine.browsers();
        if change.screen {
            // Другой масштаб или монитор: Chromium перечитает `screen_info`.
            for (_, browser) in &browsers {
                if let Some(host) = browser.host() {
                    host.notify_screen_info_changed();
                }
            }
        }
        self.placed.retain(|id, _| browsers.iter().any(|(tab, _)| tab == id));
        for (id, browser) in browsers {
            let Some(host) = browser.host() else {
                continue;
            };
            let shown = panes.iter().any(|(tab, _)| *tab == id);
            let placement = if shown { Placement::Shown } else { Placement::Hidden };
            let previous = self.placed.insert(id, placement);
            match placement {
                Placement::Shown if previous != Some(placement) || change.resized.contains(&id) => {
                    if previous != Some(Placement::Shown) {
                        host.was_hidden(0);
                    }
                    host.was_resized();
                }
                Placement::Hidden if previous != Some(Placement::Hidden) => host.was_hidden(1),
                _ => {}
            }
        }
    }

    /// Поиск по активной вкладке: ищет и подсвечивает Chromium, счёт придёт `AppEvent::FindResult`.
    /// `select` — выделить совпадение (тот же текст — следующее) и прокрутить к нему; без него
    /// только подсветка и счёт: строка открылась с прошлым текстом, страницу не дёргаем, как Chrome.
    /// (В CEF это `find_next`, на деле — `find_match` Chromium.)
    fn find(&mut self, text: &str, forward: bool, select: bool) {
        let Some((tab, browser)) = self.engine.active().zip(self.engine.active_browser()) else {
            return;
        };
        let Some(host) = browser.host() else {
            return;
        };
        if text.is_empty() {
            host.stop_finding(1);
            self.sidebar.set_find_result(None);
            return;
        }
        let url = self.engine.view().active_page().map(|page| page.url.clone()).unwrap_or_default();
        self.find_tab = Some((tab, url));
        self.find_at = Some((Instant::now(), None));
        host.find(Some(&CefString::from(text)), i32::from(forward), 0, i32::from(select));
    }

    fn enter_private(&mut self) {
        if self.engine.is_private() {
            return;
        }
        if self.fullscreen.is_some() {
            self.exit_fullscreen(true);
        }
        self.stop_find(true);
        self.engine.enter_private(engine::PrivatePrefs { do_not_track: self.settings.do_not_track });
        self.sync_private();
    }

    /// Вид окна — по режиму движка. Инкогнито кончилось (выход или закрыта последняя приватная) —
    /// его загрузки уходят из списка, клавиатура — обычной вкладке.
    fn sync_private(&mut self) {
        let private = self.engine.is_private();
        if self.sidebar.is_private() == private {
            return;
        }
        self.sidebar.set_private(private);
        crate::log!("private mode: {}", if private { "on" } else { "off" });
        if !private {
            self.downloads.forget_private();
            self.sidebar.toast(tr!("Инкогнито закрыто, его данные стёрты", "Incognito closed, its data erased"));
            self.focus_page();
        }
        self.request_redraw();
    }

    /// Закрыть строку поиска; `clear` — снять и выделение совпадения.
    fn stop_find(&mut self, clear: bool) {
        self.sidebar.close_find();
        let Some((tab, _)) = self.find_tab.take() else {
            return;
        };
        let browser = self.engine.browsers().into_iter().find(|(id, _)| *id == tab);
        if let Some(host) = browser.and_then(|(_, browser)| browser.host()) {
            host.stop_finding(i32::from(clear));
        }
        self.request_redraw();
    }

    /// Другое пространство: свёрнутый сайдбар его не покажет — имя подсказкой.
    fn space_switched(&mut self) {
        self.on_tabs_changed();
        if self.sidebar.is_collapsed() {
            let view = self.engine.view();
            if let Some(space) = view.current_space().filter(|_| view.spaces.len() > 1) {
                self.sidebar.toast(&space.name);
            }
        }
        if self.engine.active().is_some() {
            self.focus_page();
        }
    }

    fn on_tabs_changed(&mut self) {
        if self.fullscreen.is_some_and(|tab| self.engine.active() != Some(tab)) {
            self.exit_fullscreen(false);
        }
        self.sync_private();
        // Журнал: какие вкладки в окне рядом.
        let split: Vec<TabId> = self.engine.panes().into_iter().map(|(tab, _)| tab).filter(|_| self.split()).collect();
        if split != self.split_logged {
            if split.is_empty() {
                crate::log!("split: off");
            } else {
                crate::log!("split: tabs {split:?} side by side, active {:?}", self.engine.active());
            }
            self.split_logged = split;
        }
        if self.sidebar.is_find_open() {
            let active = self.engine.active();
            let url = self.engine.view().active_page().map(|page| page.url.clone());
            match &self.find_tab {
                // Строка поиска — у своей вкладки: на другой вкладке её нет.
                Some((tab, _)) if Some(*tab) != active => self.stop_find(true),
                None if active.is_none() => self.sidebar.close_find(),
                // Новый адрес — новая страница: прежний счёт к ней не относится.
                Some((_, was)) if url.as_ref() != Some(was) => self.sidebar.set_find_result(None),
                _ => {}
            }
        }
        self.place_pages();
        let placed = &self.placed;
        self.videos.retain(|id, _| placed.contains_key(id));
        // Без страницы нет ни звука, ни камеры.
        self.hearing.retain(|id, _| placed.contains_key(id));
        self.capturing.retain(|id| placed.contains_key(id));
        self.cosmetic.retain(|id, _| placed.contains_key(id));
        self.scriptlets.retain(|id, _| placed.contains_key(id));
        self.cursors.retain(|id, _| placed.contains_key(id));
        let alive: HashSet<TabId> = self.engine.view().tabs.iter().map(|tab| tab.id).collect();
        self.drop_asks(|ask| alive.contains(&ask.tab));
        self.dev_tools_pending.retain(|id, _| alive.contains(id));
        self.expire_once_permissions();
        self.save_offers.retain(|offer| alive.contains(&offer.tab));
        self.password_tries.retain(|id, _| alive.contains(id));
        self.password_users.retain(|id, _| alive.contains(id));
        self.show_ask();
        self.touch();
        self.record_history();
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

    /// Новый адрес во вкладке или проснувшаяся вкладка — посещение; заголовок приходит позже,
    /// его дописываем.
    fn record_history(&mut self) {
        let view = self.engine.view();
        self.visited.retain(|id, _| view.tabs.iter().any(|tab| tab.id == *id));
        for tab in view.tabs.iter().filter(|tab| !tab.private) {
            let page = &tab.page;
            let seen = self.visited.entry(tab.id).or_insert_with(|| Seen { url: String::new(), title: String::new(), sleeping: true });
            let woke = seen.sleeping && !tab.sleeping;
            seen.sleeping = tab.sleeping;
            if seen.url != page.url || woke {
                // Заголовок пока от прежней страницы.
                seen.url = page.url.clone();
                seen.title.clear();
                if !tab.sleeping && engine::is_web_url(&page.url) {
                    self.history.visit(&page.url);
                    if self.archive.forget(&page.url) {
                        self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
                    }
                }
            }
            if !tab.sleeping && !page.loading && seen.title != page.title {
                seen.title = page.title.clone();
                self.history.retitle(&page.url, &page.title);
            }
        }
    }

    fn page_layers(&mut self) -> Option<PageLayers> {
        let gfx = self.gfx.as_mut()?;
        let osr = self.engine.osr()?;
        let active = self.engine.active();
        let frame = active.and_then(|tab| osr.frame(tab));
        // Разделение: живые кадры панелей. На весь экран — одна вкладка, но пока она туда летит,
        // остальные панели гаснут на своих местах вместе с интерфейсом.
        let split = self.engine.panes();
        let split = if split.len() > 1 && (self.fullscreen.is_none() || self.zoom.is_some()) { split } else { Vec::new() };
        let flying = self.zoom.as_ref().map(|zoom| zoom.tab);
        let mut crisp = None;
        let zoom = self.zoom.as_mut().map(|zoom| {
            let now = Instant::now();
            if let Some(frame) = &frame {
                zoom.update(frame.clone(), now);
            }
            let slow_motion = self.sidebar.tuning().slow_motion;
            let progress = zoom.progress(now, slow_motion);
            let scale = gfx.ctx().pixels_per_point();
            let origin = client_rect(gfx.window()).min.to_vec2();
            let points = |rect: egui::Rect| egui::Rect::from_min_max(
                ((rect.min - origin).to_vec2() / scale).to_pos2(),
                ((rect.max - origin).to_vec2() / scale).to_pos2(),
            );
            let measured = self.videos.get(&zoom.tab).map(|video| video.at);
            zoom.settle(measured, now, slow_motion);
            // Замер новой раскладки (после начала выхода, та же раскладка окна, что до входа).
            let fresh = zoom.video.filter(|_| !zoom.entering).and_then(|video| {
                self.videos
                    .get(&zoom.tab)
                    .filter(|latest| latest.at > zoom.start && (latest.viewport / video.viewport - 1.0).abs() < 0.02)
                    .copied()
            });
            if let Some(fresh) = fresh {
                zoom.fresh_at.get_or_insert(fresh.at);
            } else if !zoom.entering && now > zoom.start + LAYOUT_WAIT.mul_f32(slow_motion) {
                zoom.fresh_at.get_or_insert(now);
            }
            let alpha = zoom.after_alpha(progress, now, slow_motion);
            let page_alpha = zoom.page_alpha(progress, now, slow_motion);
            let after = zoom
                .after
                .as_ref()
                .map(|(after, _)| (gfx.page_texture(PageSlot::View, after), aspect(after), alpha));
            // Где видео в снимке «до» и в кадре «после», доли страницы.
            let video = zoom.video.map(|video| {
                if zoom.entering {
                    let size = gfx.window().inner_size();
                    let after = fit_uv(video.aspect, size.width as f32 / size.height.max(1) as f32);
                    VideoZoom { before: video.rect, after, land: after, flight: progress }
                } else {
                    // Где видео на странице сейчас (сайт его ещё двигает) — оттуда и вырезаем. Садится
                    // оно на место плеера: замер, где плеер ещё во всю страницу (раскладка
                    // полноэкранного режима), — не место, если до входа он таким не был.
                    let now_at = fresh.map_or(video.rect, |fresh| fresh.rect);
                    let fills = |rect: egui::Rect, viewport: f32| {
                        let full = fit_uv(video.aspect, viewport);
                        (rect.min - full.min).length() < 0.02 && (rect.max - full.max).length() < 0.02
                    };
                    let credible = fresh
                        .filter(|fresh| !fills(fresh.rect, fresh.viewport) || fills(video.rect, video.viewport))
                        .map(|fresh| fresh.rect);
                    zoom.aim_at(credible, now, slow_motion);
                    let land = zoom.land(zoom.aim.unwrap_or(video.rect), now);
                    let flight = zoom.flight(now, slow_motion);
                    VideoZoom { before: fit_uv(video.aspect, aspect(&zoom.before)), after: now_at, land, flight }
                }
            });
            let corner = if self.restore.is_some_and(|(_, rounded)| rounded) { WINDOW_CORNER } else { 0 };
            ZoomLayers {
                from: points(zoom.from),
                entering: zoom.entering,
                window: zoom.window.map(|window| (points(window), corner)),
                progress,
                linear: zoom.linear(now, slow_motion),
                before: (gfx.page_texture(PageSlot::Before, &zoom.before), aspect(&zoom.before)),
                after,
                after_page: page_alpha,
                video,
            }
        });
        let frame = frame.filter(|_| zoom.is_none() && split.is_empty());
        let scale = gfx.ctx().pixels_per_point();
        let panes: Vec<PaneLayer> = split
            .iter()
            .enumerate()
            .map(|(index, (tab, _))| {
                let frame = osr.frame(*tab).filter(|_| flying != Some(*tab));
                let frame = frame.map(|frame| (gfx.page_texture(PageSlot::Pane(index as u8), &frame), frame_points(&frame, scale)));
                PaneLayer { tab: *tab, frame }
            })
            .collect();
        gfx.keep_panes(panes.len());
        let stack = match (&mut self.morph, frame) {
            (Some(morph), frame) => {
                let now = Instant::now();
                if let Some(frame) = frame {
                    morph.update(frame, now);
                }
                let tuning = self.sidebar.tuning();
                let alpha = morph.after_alpha(&tuning, now);
                let fit = |frame: &osr::Frame| {
                    if morph.by_width { PageFit::Width(frame_points(frame, scale)) } else { PageFit::Stretch }
                };
                let mut stack = Vec::new();
                // «До» под «после», пока оно не проявилось целиком: полупрозрачные оба — темнее.
                if alpha < 1.0 {
                    stack.push((gfx.page_texture(PageSlot::Before, &morph.before), 1.0, fit(&morph.before)));
                }
                if let Some((after, _)) = morph.after.as_ref().filter(|_| alpha > 0.0) {
                    let texture = gfx.page_texture(PageSlot::View, after);
                    stack.push((texture, alpha, fit(after)));
                    let sharp = alpha * tuning.sharpen_at(morph.progress);
                    // Пока тянут край сайдбара, итоговой области ещё нет: только растянутый кадр.
                    crisp = (sharp > 0.0 && !morph.by_width && !self.sidebar_drag).then_some((texture, morph.final_rect, sharp));
                }
                stack
            }
            // Кадр не того размера (окно тянут за край, Chromium ещё не перестроил страницу) — 1:1,
            // как у обычного окна, которое тянут за край.
            (None, Some(frame)) => vec![(gfx.page_texture(PageSlot::View, &frame), 1.0, PageFit::Actual(frame_points(&frame, scale)))],
            (None, None) => Vec::new(),
        };
        let flip = self.morph.as_mut().and_then(|morph| {
            let flip = morph.flip.as_mut().filter(|flip| flip.before.is_some())?;
            let now = Instant::now();
            let slow_motion = self.sidebar.tuning().slow_motion;
            let before = (gfx.page_texture(PageSlot::Before, &morph.before), frame_points(&morph.before, scale));
            let after = morph
                .after
                .as_ref()
                .filter(|_| flip.after.is_some())
                .map(|(after, _)| (gfx.page_texture(PageSlot::View, after), frame_points(after, scale)));
            let blocks = flip.blocks(before.1, after.map(|(_, size)| size), now, slow_motion);
            let fade = if after.is_some() { flip.fade(now, slow_motion) } else { 0.0 };
            Some(FlipLayers { before, after, fade, blocks })
        });
        let popup = active.and_then(|tab| osr.popup(tab)).and_then(|popup| {
            let frame = popup.frame?;
            let rect = egui::Rect::from_min_size(
                egui::pos2(popup.rect.x as f32, popup.rect.y as f32),
                egui::vec2(popup.rect.width as f32, popup.rect.height as f32),
            );
            Some((rect, gfx.page_texture(PageSlot::Popup, &frame)))
        });
        let tooltip = self
            .tooltip
            .as_ref()
            .filter(|tooltip| self.pointer.over == Some(tooltip.tab) && self.pointer.captured.is_none());
        let shown_at = tooltip.map(|tooltip| tooltip.since + TOOLTIP_DELAY);
        let tooltip = tooltip.filter(|_| shown_at.is_some_and(|at| at <= Instant::now())).map(|tooltip| tooltip.text.clone());
        if let Some(at) = shown_at.filter(|_| tooltip.is_none()) {
            // Слот перерисовки один: ставим заново на каждом кадре, пока подсказка ждёт.
            self.next_repaint = Some(self.next_repaint.map_or(at, |next| next.min(at)));
        }
        let window = self.resize.as_ref().map(|resize| {
            let progress = resize.progress(Instant::now(), self.sidebar.tuning().slow_motion);
            let scale = gfx.ctx().pixels_per_point();
            let origin = client_rect(gfx.window()).min.to_vec2();
            let points = |rect: egui::Rect| {
                egui::Rect::from_min_max(((rect.min - origin).to_vec2() / scale).to_pos2(), ((rect.max - origin).to_vec2() / scale).to_pos2())
            };
            // У развёрнутого окна углов нет, у окна в рамке скруглены.
            let corners = if resize.maximize { (1.0, 0.0) } else { (0.0, 1.0) };
            let corner = egui::emath::lerp(corners.0..=corners.1, progress) * f32::from(WINDOW_CORNER);
            WindowFrame { rect: points(resize.rect_at(progress)), to: points(resize.to), progress, corner: corner.round() as u8 }
        });
        let cursor = self.pointer.over.or(active).and_then(|tab| self.cursors.get(&tab).copied());
        Some(PageLayers { stack, crisp, popup, cursor, tooltip, zoom, window, flip, panes })
    }

    fn note(&mut self, text: &str) {
        if let Some(log) = &mut self.frame_log {
            use std::io::Write as _;
            let micros = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_micros();
            let _ = writeln!(log, "{micros} # {text}");
        }
    }

    fn redraw(&mut self) {
        let frame_start = Instant::now();
        self.last_redraw = frame_start;
        let split = self.split();
        if split {
            // Снимки «до/после» и перетекание блоков — только у одиночной вкладки.
            self.morph = None;
        }
        let Some(layers) = self.page_layers() else {
            return;
        };
        self.ask_layout();
        let page_ime = self.page_ime_area();
        let mut view = self.engine.view();
        let site_view = self.site_view(&view);
        self.sidebar.set_site(site_view);
        let Some(gfx) = &mut self.gfx else {
            return;
        };
        for tab in &mut view.tabs {
            tab.sound = self.hearing.get(&tab.id).is_some_and(video::Hearing::sounding);
        }
        self.sidebar.set_maximized(gfx.window().is_maximized());
        let page_url = view.active_page().map(|page| page.url.as_str()).unwrap_or_default();
        let site = if engine::is_web_url(page_url) { tidy::site(page_url).to_owned() } else { String::new() };
        self.sidebar.set_shield(ShieldView {
            blocked: view.active.map_or(0, shield::blocked),
            enabled: self.settings.adblock,
            site_on: !self.settings.adblock_off.contains(&site),
            site,
            ready: shield::is_ready(),
        });
        let sidebar = &mut self.sidebar;
        let history = &self.history;
        let archive = &self.archive;
        let settings = &self.settings;
        let downloads = &self.downloads;
        let empty_hint = self.started;
        let mut commands = Vec::new();
        let mut geometry = None;
        gfx.run(
            |ui| {
                geometry = Some(sidebar.show(ui, &view, history, archive, settings, downloads, empty_hint, &layers, &mut commands));
            },
            page_ime,
        );
        let Some(geometry) = geometry else {
            return;
        };
        let missing = self.sidebar.take_missing_icons();
        if !missing.is_empty() {
            for url in &missing {
                let image = self.favicons.load(url).and_then(|png| engine::decode_favicon(&png));
                self.sidebar.set_site_icon(gfx.ctx(), url, image);
            }
            gfx.window().request_redraw();
        }
        let scale = gfx.ctx().pixels_per_point();
        let px = |rect: &egui::Rect| egui::Rect::from_min_max((rect.min.to_vec2() * scale).to_pos2(), (rect.max.to_vec2() * scale).to_pos2());
        platform::set_caption(self.sidebar.caption().map(|(bar, holes)| (px(bar), holes.iter().map(px).collect())));
        let area = geometry.visible;
        self.page_area = geometry.pane(view.active);
        self.panes.clone_from(&geometry.panes);
        if let Some(dnd) = &self.dnd {
            let mut panes = [None; MAX_PANES];
            for (slot, pane) in panes.iter_mut().zip(&self.panes) {
                *slot = Some(*pane);
            }
            dnd.set_zone(dnd::Zone { panes, sidebar: self.sidebar.visible_rect(), scale });
        }
        let animating = self.sidebar.is_animating(gfx.ctx()) || self.zoom.is_some() || self.resize.is_some();
        self.track_sidebar_drag(&geometry);
        let geometry = self.hold_while_moving(geometry);
        self.layout_area = if split {
            // Разделение: Chromium раскладывает панели один раз, сразу под итоговую область.
            if geometry.progress.is_some() { geometry.to } else { geometry.visible }
        } else {
            self.morph_layout(&geometry, scale)
        };
        let slow_motion = self.sidebar.tuning().slow_motion;
        if let Some(resize) = &self.resize {
            if resize.progress(Instant::now(), slow_motion) >= 1.0 {
                let restore = !resize.maximize;
                self.resize = None;
                if restore {
                    // Рамка на месте: окно встаёт в неё.
                    return self.swap_window(|window| window.set_maximized(false));
                }
            }
            self.request_redraw();
        }
        // Летящая страница (полноэкранный режим) раскладывается под свою панель.
        let flying = self.zoom.as_ref().map(|zoom| zoom.tab);
        let landing = self.layout_panes().into_iter().find(|(pane, _)| Some(*pane) == flying).map_or(self.layout_area, |(_, rect)| rect);
        if let Some(zoom) = &mut self.zoom {
            zoom.target = (landing.width() * scale).round() as u32;
            if zoom.finished(Instant::now(), slow_motion) {
                self.zoom = None;
                if self.fullscreen.is_none() {
                    // Последний кадр перехода уже на экране: окно в рамку, кадр уже в ней.
                    return self.restore_window();
                }
            }
            self.request_redraw();
        }
        // Страницу двигаем до показа кадра: сайдбар и страница попадут в одну композицию.
        self.place_pages();

        let Some(gfx) = &mut self.gfx else {
            return;
        };
        // На переходе вне окна виден рабочий стол.
        let transparent = self.zoom.is_some() || self.resize.is_some();
        let present_start = Instant::now();
        gfx.present(if transparent { egui::Color32::TRANSPARENT } else { super::ui::background() });
        let present = present_start.elapsed().as_micros();
        gfx.window().set_visible(true);
        if let Some(log) = &mut self.frame_log {
            use std::io::Write as _;
            let micros = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_micros();
            let work = frame_start.elapsed().as_micros();
            let anim = u8::from(animating);
            let px = |value: f32| (value * scale).round() as i32;
            let (x, w, layout) = (px(area.min.x), px(area.width()), px(self.layout_area.width()));
            // Номер кадра страницы: перерисовки бывают и без новых кадров (окно тащат).
            let serial = self.engine.osr().zip(self.engine.active()).and_then(|(osr, tab)| osr.frame(tab)).map_or(0, |frame| frame.serial);
            let size = gfx.window().inner_size();
            let zoom = self.zoom.as_ref().map(|zoom| {
                let now = Instant::now();
                let progress = zoom.progress(now, slow_motion);
                format!(
                    " zoom lin={:.3} flight={:.3} after={:.2} page={:.2} fresh={} settled={} land={:?}",
                    zoom.linear(now, slow_motion),
                    zoom.flight_linear(now, slow_motion),
                    zoom.after_alpha(progress, now, slow_motion),
                    zoom.page_alpha(progress, now, slow_motion),
                    zoom.fresh_at.is_some(),
                    zoom.settled_at.is_some_and(|at| at <= now),
                    zoom.landing.map(|l| l.1),
                )
            });
            let (import, imports) = self.engine.osr().map_or((0, 0), |osr| osr.take_import_stats());
            let _ = writeln!(
                log,
                "{micros} anim={anim} x={x} w={w} lw={layout} work={work}us page={serial} win={}x{} present={present}us import={import}us/{imports}{}",
                size.width,
                size.height,
                zoom.unwrap_or_default()
            );
        }
        if animating {
            // В анимации ждём композитор (~1 кадр экрана): иначе кадры идут чаще экрана впустую.
            // У wgpu на DX12 present не тормозит (замер: ~700 к/с).
            platform::wait_for_compositor();
        }

        if self.context_ready && !self.started {
            self.start();
        }
        for command in commands {
            self.command(command);
        }
    }

    /// Край сайдбара тянут: на ходу живой кадр прежней раскладки растянут по странице
    /// (`Morph` с пройденным путём), отпустили — он же снимок «до», новая раскладка проявляется.
    fn track_sidebar_drag(&mut self, geometry: &PageGeometry) {
        if geometry.sidebar_drag && self.morph.is_none() && !self.split() {
            let frame = self.engine.osr().zip(self.engine.active()).and_then(|(osr, tab)| osr.frame(tab));
            self.morph = frame.map(Morph::new);
        }
        if !geometry.sidebar_drag && self.sidebar_drag {
            if let Some(morph) = &mut self.morph {
                morph.reverse(&self.sidebar.tuning());
            }
        }
        self.sidebar_drag = geometry.sidebar_drag;
        if self.sidebar.take_width_changed() {
            self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
            self.request_redraw();
        }
    }

    /// Окно тащат: развёрнутое при этом встаёт в рамку, на другом мониторе может развернуться
    /// снова — каждая перестройка тяжёлой страницы (YouTube) подвешивает её. Пока тащат, Chromium
    /// держит прежнюю раскладку, живой кадр масштабирован по ширине страницы (`Morph`, как у
    /// развернуть/восстановить); отпустили — перестройка одна, и только если размер другой.
    fn hold_while_moving(&mut self, mut geometry: PageGeometry) -> PageGeometry {
        // В разделении раскладку не держим: панели перестраиваются как при обычной смене размера.
        let moving = platform::is_moving() && self.fullscreen.is_none() && self.zoom.is_none() && self.resize.is_none() && !self.split();
        if !moving {
            if self.move_hold.take().is_some() {
                if let Some(morph) = &mut self.morph {
                    morph.reverse(&self.sidebar.tuning());
                }
            }
            return geometry;
        }
        let hold = *self.move_hold.get_or_insert(self.layout_area);
        if !hold.is_positive() {
            return geometry;
        }
        let same = (hold.size() - geometry.visible.size()).length() < 0.5;
        if same && self.morph.is_none() {
            return geometry;
        }
        if self.morph.is_none() {
            let frame = self.engine.osr().zip(self.engine.active()).and_then(|(osr, tab)| osr.frame(tab));
            self.morph = frame.map(|frame| Morph { by_width: true, ..Morph::new(frame) });
        }
        geometry.to = egui::Rect::from_min_size(geometry.visible.min, hold.size());
        geometry.progress = Some(1.0);
        geometry
    }

    /// Под какой размер просить Chromium: в переходе — сразу итоговый, перестройка одна.
    fn morph_layout(&mut self, geometry: &PageGeometry, scale: f32) -> egui::Rect {
        let tuning = self.sidebar.tuning();
        let Some(morph) = &mut self.morph else {
            return geometry.visible;
        };
        let px = |value: f32| (value * scale).round() as u32;
        let now = Instant::now();
        // Ждём замер «до»: страница пока в прежней раскладке.
        if let Some(hold) = morph.flip.as_ref().filter(|flip| flip.before.is_none() && now - flip.asked < FLIP_WAIT).map(|flip| flip.hold) {
            self.request_redraw();
            return hold;
        }
        if morph.flip.as_ref().is_some_and(|flip| flip.before.is_none()) {
            // Страница не ответила: без перетекания, снимки по ширине.
            morph.flip = None;
        }
        morph.target = (px(geometry.to.width()), px(geometry.to.height()));
        morph.final_rect = geometry.to;
        if let Some(flip) = &morph.flip {
            if geometry.progress.is_none() && flip.done(now, tuning.slow_motion) {
                self.morph = None;
                return geometry.visible;
            }
            self.request_redraw();
            return geometry.to;
        }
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

    /// Событие мыши странице вкладки: точка — от угла её панели.
    fn pane_event(&self, tab: TabId, pos: egui::Pos2, flags: u32) -> Option<(BrowserHost, MouseEvent)> {
        let rect = self.pane_rect(tab)?;
        let host = self.engine.browser(tab)?.host()?;
        let event = MouseEvent { x: (pos.x - rect.min.x).round() as i32, y: (pos.y - rect.min.y).round() as i32, modifiers: flags };
        Some((host, event))
    }

    /// Курсор над страницей вкладки; `leave` — ушёл с неё.
    fn send_move(&self, tab: TabId, pos: egui::Pos2, flags: u32, leave: bool) {
        if let Some((host, event)) = self.pane_event(tab, pos, flags) {
            host.send_mouse_move_event(Some(&event), i32::from(leave));
        }
    }

    /// OSR: мышь над страницей — в CEF. egui события получает тоже: ему нужно положение курсора.
    /// В разделении наведение и прокрутка идут панели под курсором, нажатие делает её активной.
    fn page_mouse(&mut self, event: &WindowEvent) {
        let Some(scale) = self.gfx.as_ref().map(|gfx| gfx.ctx().pixels_per_point()) else {
            return;
        };
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let pos = egui::pos2(position.x as f32 / scale, position.y as f32 / scale);
                self.pointer.pos = Some(pos);
                let over = self.pane_at(pos);
                let (keys, buttons) = (self.pointer.keys, self.pointer.buttons);
                match self.pointer.captured {
                    Some(tab) => self.send_move(tab, pos, keys | buttons, false),
                    None => {
                        // Курсор перешёл в другую панель или ушёл со страниц: прежней — «ушёл».
                        if let Some(left) = self.pointer.over.filter(|left| Some(*left) != over) {
                            self.send_move(left, pos, keys, true);
                        }
                        if let Some(tab) = over {
                            self.send_move(tab, pos, keys | buttons, false);
                        }
                    }
                }
                self.pointer.over = over;
            }
            WindowEvent::CursorLeft { .. } => {
                if let Some((tab, pos)) = self.pointer.over.zip(self.pointer.pos).filter(|_| self.pointer.captured.is_none()) {
                    self.send_move(tab, pos, self.pointer.keys, true);
                }
                self.pointer.over = None;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(pos) = self.pointer.pos else {
                    return;
                };
                let pressed = *state == ElementState::Pressed;
                let over = self.pane_at(pos);
                let (kind, flag) = match button {
                    MouseButton::Left => (MouseButtonType::LEFT, osr::EVENTFLAG_LEFT_MOUSE_BUTTON),
                    MouseButton::Middle => (MouseButtonType::MIDDLE, osr::EVENTFLAG_MIDDLE_MOUSE_BUTTON),
                    MouseButton::Right => (MouseButtonType::RIGHT, osr::EVENTFLAG_RIGHT_MOUSE_BUTTON),
                    MouseButton::Back | MouseButton::Forward if pressed => {
                        let Some(tab) = over else {
                            return;
                        };
                        self.activate_pane(tab);
                        return self.engine.send(if *button == MouseButton::Back { Command::Back } else { Command::Forward });
                    }
                    _ => return,
                };
                // Нажатие — странице под курсором (или той, что уже держит мышь); отпускание — ей же.
                let Some(tab) = self.pointer.captured.or(over.filter(|_| pressed)) else {
                    return;
                };
                self.tooltip = None;
                let pointer = &mut self.pointer;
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
                    pointer.captured = Some(tab);
                    count
                } else {
                    pointer.buttons &= !flag;
                    if pointer.buttons == 0 {
                        pointer.captured = None;
                    }
                    pointer.last_click.map_or(1, |click| click.3)
                };
                let flags = pointer.keys | pointer.buttons | if pressed { 0 } else { flag };
                if pressed {
                    // Нажатие в другой панели разделения делает её активной.
                    self.activate_pane(tab);
                }
                if let Some((host, event)) = self.pane_event(tab, pos, flags) {
                    host.send_mouse_click_event(Some(&event), kind, i32::from(!pressed), count);
                }
                if pressed {
                    self.focus_page();
                } else if self.pointer.captured.is_none() && over != Some(tab) {
                    // Отпустили вне своей страницы: курсор с неё ушёл.
                    self.send_move(tab, pos, self.pointer.keys, true);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let Some((pos, tab)) = self.pointer.pos.and_then(|pos| Some((pos, self.pane_at(pos)?))) else {
                    return;
                };
                let (x, y) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x * WHEEL_NOTCH, y * WHEEL_NOTCH),
                    MouseScrollDelta::PixelDelta(delta) => (delta.x as f32 / scale, delta.y as f32 / scale),
                };
                if let Some((host, event)) = self.pane_event(tab, pos, self.pointer.keys) {
                    host.send_mouse_wheel_event(Some(&event), x.round() as i32, y.round() as i32);
                }
                self.tooltip = None;
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.pointer.keys = [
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

    /// Видеокарта потеряна: новое устройство (тот же адаптер, если он ещё есть), всё заново.
    fn recover_gpu(&mut self) {
        let Some(gfx) = &mut self.gfx else {
            return;
        };
        let software = gfx.gpu.adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        let prefer = gfx.gpu.luid;
        let gpu = Gpu::new(software, prefer, &self.proxy);
        let device = osr::Device {
            device: gpu.device.clone(),
            queue: gpu.queue.clone(),
            generation: gpu.generation,
        };
        // Chromium остаётся на адаптере, выбранном при запуске: с другого кадры не открыть.
        let same_adapter = gpu.luid == prefer;
        let shared = gpu.shared_textures && same_adapter;
        gfx.rebuild(gpu);
        crate::log!("GPU recovered, shared textures: {shared}");
        self.morph = None;
        if let Some(osr) = self.engine.osr() {
            if osr.set_device(device, shared && osr.shared_textures()) {
                self.engine.restart_pages();
            } else {
                for (_, browser) in self.engine.browsers() {
                    if let Some(host) = browser.host() {
                        host.invalidate(PaintElementType::default());
                    }
                }
            }
        }
        self.request_redraw();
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
        let Some(gpu) = self.pending_gpu.take() else {
            return;
        };
        let gfx = Gfx::new(event_loop, gpu);
        let proxy = self.proxy.clone();
        gfx.ctx().set_request_repaint_callback(move |info| {
            let _ = proxy.send_event(AppEvent::Repaint(info.delay));
        });
        self.monitor = gfx.window().current_monitor();
        let frame_rate = monitor_frame_rate(self.monitor.as_ref());
        let device = osr::Device {
            device: gfx.gpu.device.clone(),
            queue: gfx.gpu.queue.clone(),
            generation: gfx.gpu.generation,
        };
        let osr = osr::Osr::new(device, gfx.gpu.shared_textures, frame_rate, self.proxy.clone());
        self.engine.attach_osr(osr);
        self.dnd = Dnd::register(gfx.window(), self.engine.clone()).map(Rc::new);
        let proxy = self.proxy.clone();
        platform::on_maximize_request(move || {
            let _ = proxy.send_event(AppEvent::Command(Command::ToggleMaximize));
        });
        let proxy = self.proxy.clone();
        platform::on_move_end(move || {
            let _ = proxy.send_event(AppEvent::MoveEnded);
        });
        self.gfx = Some(gfx);
        // Скрытое окно не получает WM_PAINT: первый кадр рисуем напрямую, он же его покажет.
        self.redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.gfx.as_ref().is_some_and(|gfx| gfx.is_curtain(id)) {
            return;
        }
        // `PILOT_TEST_INPUT=1`: посланный тестом ввод. Настоящий курсор не над окном, и Windows сразу
        // шлёт WM_MOUSELEAVE — egui забывает указатель до нажатия. Уход курсора не учитываем, и вход
        // тоже: на входе спрашиваем Windows, где настоящий курсор, а он там, где его держит человек.
        if matches!(event, WindowEvent::CursorLeft { .. } | WindowEvent::CursorEntered { .. }) && test_input() {
            return;
        }
        match &event {
            WindowEvent::CloseRequested => return self.on_close_requested(event_loop),
            WindowEvent::RedrawRequested => return self.redraw(),
            WindowEvent::Resized(size) => {
                self.note(&format!("resized {}x{}", size.width, size.height));
                if let Some(gfx) = &mut self.gfx {
                    gfx.resize(size.width, size.height);
                }
            }
            WindowEvent::Moved(_) => {
                self.refresh_monitor();
                // Новое место окна: меню страницы и `screen_info` — на новом мониторе.
                self.place_pages();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.refresh_monitor(),
            WindowEvent::Ime(ime) if self.keyboard.is_page_focused() => return self.page_ime(ime),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                ..
            } => {
                let on_page = self.pointer.pos.is_some_and(|pos| self.pane_at(pos).is_some());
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

        self.page_mouse(&event);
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
                // egui просит «ещё кадр» сразу (анимация, значок загрузки): чаще кадра монитора
                // рисовать незачем, а без этого окно перерисовывалось тысячи раз в секунду.
                let frame = Duration::from_secs(1) / monitor_frame_rate(self.monitor.as_ref()) as u32;
                if let Some(at) = Instant::now().checked_add(delay).map(|at| at.max(self.last_redraw + frame)) {
                    self.next_repaint = Some(self.next_repaint.map_or(at, |next| next.min(at)));
                }
            }
            AppEvent::ContextReady => {
                self.context_ready = true;
                self.request_redraw();
            }
            AppEvent::TabsChanged => self.on_tabs_changed(),
            AppEvent::BrowserReady(tab) => {
                if let Some(messages) = self.dev_tools_pending.remove(&tab) {
                    crate::log!("tab {tab}: {} DevTools messages sent after the page appeared", messages.len());
                    self.send_dev_tools_all(tab, messages);
                }
            }
            AppEvent::TabClosed => {
                if self.engine.is_empty() && self.engine.is_exiting() {
                    return event_loop.exit();
                }
                self.on_tabs_changed();
                if !self.sidebar.is_editing() {
                    self.focus_page();
                }
            }
            AppEvent::ImageCopied(image) => {
                if let Some(gfx) = &self.gfx {
                    let note = match image {
                        Some(image) => {
                            gfx.ctx().copy_image(image);
                            tr!("Изображение скопировано", "Image copied")
                        }
                        None => tr!("Не удалось скопировать изображение", "Couldn't copy the image"),
                    };
                    self.sidebar.toast(note);
                    gfx.window().request_redraw();
                }
            }
            AppEvent::Favicon(tab, icon) => {
                let (image, png) = icon.unzip();
                if let Some(png) = png.filter(|png| !png.is_empty() && !self.engine.is_private_tab(tab)) {
                    let view = self.engine.view();
                    if let Some(tab) = view.tabs.iter().find(|info| info.id == tab) {
                        self.favicons.save(&tab.page.url, &png);
                    }
                }
                if let Some(gfx) = &self.gfx {
                    self.sidebar.set_icon(gfx.ctx(), tab, image);
                    gfx.window().request_redraw();
                }
            }
            AppEvent::PageFrame | AppEvent::MoveEnded => self.request_redraw(),
            AppEvent::Tooltip(tab, text) => self.set_tooltip(tab, text),
            AppEvent::Fullscreen(tab, true) if self.engine.panes().iter().any(|(pane, _)| *pane == tab) => {
                // Видео из панели разделения: на весь экран — одна она, выход — обратно в панель.
                self.activate_pane(tab);
                self.enter_fullscreen(tab);
            }
            AppEvent::Fullscreen(tab, true) => {
                // Фоновая вкладка не разворачивается поверх активной.
                let browser = self.engine.browsers().into_iter().find(|(id, _)| *id == tab);
                if let Some(host) = browser.and_then(|(_, browser)| browser.host()) {
                    host.exit_fullscreen(1);
                }
            }
            AppEvent::Fullscreen(tab, false) => {
                self.note("page-fullscreen-off");
                if self.fullscreen == Some(tab) {
                    self.leave_fullscreen(true);
                }
            }
            AppEvent::ImeCaret => self.request_redraw(),
            AppEvent::Video(tab, Some(video)) => {
                self.note(&format!("video {:?} vp={:.3}", video.rect, video.viewport));
                self.videos.insert(tab, video);
            }
            AppEvent::DevTools(tab, messages) => self.send_dev_tools_all(tab, messages),
            AppEvent::Password(tab, signal) => self.password_signal(tab, signal),
            AppEvent::Verified(verified) => {
                let action = self.after_verify.take();
                if verified {
                    self.verified_until = Some(Instant::now() + VERIFIED_FOR);
                    if let Some(action) = action {
                        self.run_guarded(action);
                    }
                } else {
                    crate::log!("passwords: verification declined");
                    self.sidebar.toast(tr!("Не подтверждено — пароли скрыты", "Not confirmed — passwords stay hidden"));
                }
                self.request_redraw();
            }
            AppEvent::PasswordsRead(path, result) => self.passwords_read(path, result),
            AppEvent::PasswordsSaved(note) => {
                self.sidebar.set_import_note(Some((note, None)));
                self.request_redraw();
            }
            AppEvent::World(tab) => self.apply_cosmetic(tab),
            AppEvent::Download(download) => {
                // Подсказка — на смене состояния: началась, закончилась.
                let note = match (self.downloads.state_of(download.id), download.state) {
                    (None, downloads::State::Active) => Some(tr!("Загружается", "Downloading")),
                    (None | Some(downloads::State::Active), downloads::State::Done) => Some(tr!("Загружено", "Downloaded")),
                    (None | Some(downloads::State::Active), downloads::State::Failed) => Some(tr!("Не загрузилось", "Download failed")),
                    _ => None,
                };
                if let Some(note) = note {
                    crate::log!("download: {note} {} ({})", download.path.display(), download.status());
                    self.sidebar.toast(&format!("{note}: {}", download.name()));
                }
                let finished = download.state != downloads::State::Active;
                self.downloads.update(download);
                if finished {
                    self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
                }
                self.request_redraw();
            }
            AppEvent::CookiesCollected(site, entries) => self.save_cookies(site, entries),
            AppEvent::CookiesSaved(note) => self.sidebar.toast(&note),
            AppEvent::DownloadFolder(path) => {
                self.settings.download_folder = path.to_string_lossy().into_owned();
                downloads::set_folder(&path);
                self.save_at.get_or_insert_with(|| Instant::now() + SESSION_SAVE_DELAY);
                self.request_redraw();
            }
            AppEvent::Permission(ask) => {
                // Пока вопрос ждал в очереди, на него мог появиться ответ.
                match permissions::decided(&ask.origin, &ask.kinds) {
                    Some(allow) => self.engine.answer(ask.id, Some(allow)),
                    None => {
                        self.asks.push(ask);
                        self.show_ask();
                    }
                }
            }
            AppEvent::Scriptlet(tab, source) => {
                // Переход: вопросы прежней страницы снимаются (как в Chrome).
                self.drop_asks(|ask| ask.tab != tab);
                let old = self.scriptlets.remove(&tab);
                let size = source.as_ref().map_or(0, String::len);
                crate::log!("adblock: tab {tab:?}: navigation, scriptlets {size} bytes");
                let mut messages = video::scriptlet_messages(old.as_deref(), source.as_deref());
                if self.settings.site_theme != Theme::System {
                    messages.push(video::color_scheme_message(self.settings.site_theme));
                }
                self.send_dev_tools_all(tab, messages);
                if self.prefs_pending {
                    self.prefs_pending = !self.apply_prefs(None);
                }
            }
            AppEvent::Renavigate(tab, url) => {
                let expression = format!("location.replace({})", serde_json::Value::String(url));
                let message = video::devtools_command("Runtime.evaluate", serde_json::json!({ "expression": expression }));
                self.send_dev_tools_all(tab, [message]);
            }
            AppEvent::ScriptletAdded(tab, identifier) => {
                // Два перехода подряд: прежний скрипт, если успел встать, — снять.
                if let Some(old) = self.scriptlets.insert(tab, identifier) {
                    self.send_dev_tools_all(tab, video::scriptlet_messages(Some(&old), None));
                }
            }
            AppEvent::PageMenu(menu) => {
                if self.engine.panes().iter().any(|(pane, _)| *pane == menu.tab) && self.fullscreen.is_none() {
                    self.activate_pane(menu.tab);
                    // Клавиатура — меню (Esc), после выбора вернётся странице.
                    self.focus_shell();
                    let at = self.page_area.min + egui::vec2(menu.x, menu.y);
                    self.sidebar.open_page_menu(menu, at);
                    self.request_redraw();
                }
            }
            AppEvent::Classes(tab, classes, ids) => {
                if let Some(exceptions) = self.cosmetic.get(&tab) {
                    let css = shield::generic_css(&classes, &ids, exceptions);
                    if !css.is_empty() {
                        let messages = video::evaluate(tab, &format!("pilotHide({})", serde_json::Value::String(css)));
                        self.send_dev_tools_all(tab, messages);
                    }
                }
            }
            AppEvent::Blocked(tab) => {
                if self.engine.active() == Some(tab) {
                    self.request_redraw();
                }
            }
            AppEvent::Layout(tab, after, layout) => {
                if let Some(flip) = self.morph.as_mut().and_then(|morph| morph.flip.as_mut()).filter(|flip| flip.tab == tab) {
                    if !after {
                        flip.before.get_or_insert(layout);
                    } else if flip.after.as_ref().is_none_or(|(_, latest, _)| *latest != layout) {
                        let prev = flip.after.take().map(|(_, latest, _)| latest);
                        flip.after = Some((prev, layout, Instant::now()));
                        flip.first_after.get_or_insert_with(Instant::now);
                    }
                    self.request_redraw();
                }
            }
            AppEvent::Video(tab, None) => {
                self.videos.remove(&tab);
            }
            AppEvent::FindResult { tab, active, count, final_update } => {
                if self.find_tab.as_ref().is_some_and(|(id, _)| *id == tab) {
                    self.sidebar.set_find_result(Some((active, count)));
                    self.request_redraw();
                }
                if let Some((at, first)) = &mut self.find_at {
                    let first = *first.get_or_insert_with(|| at.elapsed());
                    if final_update {
                        let all = at.elapsed().as_millis();
                        crate::log!("find: tab {tab} {active}/{count}, first {} ms, all {all} ms", first.as_millis());
                    }
                }
            }
            AppEvent::Sound(tab, heard) => {
                if self.placed.contains_key(&tab) {
                    let before = self.sounds(tab);
                    self.hearing.entry(tab).or_default().hear(heard, Instant::now());
                    if self.sounds(tab) != before {
                        crate::log!("tab {tab}: sound {}", if before { "off" } else { "on" });
                        self.request_redraw();
                    }
                }
            }
            AppEvent::MediaAccess(tab, on) => {
                if on && self.placed.contains_key(&tab) {
                    self.capturing.insert(tab);
                } else {
                    self.capturing.remove(&tab);
                }
            }
            AppEvent::StartDrag => self.drag_from_page(),
            AppEvent::Cursor(tab, icon) => {
                if self.placed.contains_key(&tab) {
                    self.cursors.insert(tab, icon);
                    self.request_redraw();
                }
            }
            AppEvent::GpuLost(generation) if Gpu::is_current(generation) => self.recover_gpu(),
            AppEvent::GpuLost(_) => {}
            AppEvent::SharedTexturesFailed => {
                crate::log!("shared textures unavailable, pages switch to CPU frames");
                self.morph = None;
                self.engine.restart_pages();
            }
            AppEvent::Command(command) => self.command(command),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if std::mem::take(&mut self.close_requested) {
            self.on_close_requested(event_loop);
        }
        let now = Instant::now();
        if now >= self.next_pump {
            self.pump();
        }
        if self.next_repaint.is_some_and(|at| now >= at) {
            self.next_repaint = None;
            self.request_redraw();
        }
        if self.started && now >= self.tidy_at {
            self.tidy();
        }
        if self.save_at.is_some_and(|at| now >= at) {
            self.save_session();
        }
        if self.gpu_loss_at.is_some_and(|at| now >= at) {
            self.gpu_loss_at = None;
            if let Some(gfx) = &self.gfx {
                crate::log!("PILOT_GPU_LOSS_AFTER: destroying the GPU device");
                gfx.gpu.device.destroy();
                // Потерю wgpu замечает при обращении к устройству, как после сбоя драйвера.
                let _ = gfx.gpu.device.poll(wgpu::PollType::Poll);
                self.request_redraw();
            }
        }
        let wake = [self.next_repaint, self.save_at, self.gpu_loss_at, Some(self.tidy_at)]
            .into_iter()
            .flatten()
            .fold(self.next_pump, Instant::min);
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}
