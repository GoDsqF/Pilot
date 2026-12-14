//! Интерфейс на egui: сайдбар с адресной строкой и вкладками. С CEF говорит только через `Command`.

use super::engine::{ClearData, Command, EditAction, FAVORITE_ROW, PageMenu, PageState, Section, Space, SpaceId, TabId, TabInfo, TabsView};
use super::favicons::Favicons;
use super::history::{self, History};
use super::passwords::Key as PasswordKey;
use super::tidy::{self, Archive, Archived};
use super::downloads::{self, State as DownloadState};
use super::permissions::{self, Ask, State as PermissionState};
use super::site::Security;
use super::i18n::{Language, Text};
use super::settings::{self, Search, Settings, Theme};
use super::{default_browser, keys, platform, update};
use egui::containers::menu::{MenuConfig, SubMenuButton};
use egui::text::{CCursorRange, LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, Modifiers, Pos2, Popup, RectAlign, RichText, ColorImage, Event, FontData, FontId, FontInsert, Id, Key, Rect,
    ScrollArea, Sense, UiBuilder, emath, Shape, Stroke, TextEdit, TextFormat, TextureHandle, TextureOptions,
    Vec2, pos2, vec2,
};
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const NORMAL_BACKGROUND: Color32 = Color32::from_rgb(30, 30, 34);
/// Инкогнито: окно фиолетовеет — не перепутать, где ты.
const PRIVATE_BACKGROUND: Color32 = Color32::from_rgb(40, 30, 56);
const PRIVATE_ACCENT: Color32 = Color32::from_rgb(132, 98, 210);

/// Цвета пространств, как темы в Arc; 0 — без цвета (обычный фон).
pub const SPACE_COLORS: [Color32; 9] = [
    Color32::from_gray(150),
    Color32::from_rgb(86, 146, 240),
    Color32::from_rgb(78, 190, 124),
    Color32::from_rgb(232, 184, 72),
    Color32::from_rgb(240, 134, 74),
    Color32::from_rgb(234, 92, 104),
    Color32::from_rgb(226, 104, 182),
    Color32::from_rgb(152, 112, 232),
    Color32::from_rgb(62, 186, 198),
];

fn space_color(color: u8) -> Color32 {
    SPACE_COLORS[color as usize % SPACE_COLORS.len()]
}

fn format_clock_offset(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

fn parse_clock_offset(text: &str) -> Option<i32> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let (negative, hours) = if let Some(hours) = hours.strip_prefix(['-', '−']) {
        (true, hours)
    } else {
        (false, hours.strip_prefix('+').unwrap_or(hours))
    };
    if !hours.bytes().all(|digit| digit.is_ascii_digit())
        || minutes.len() != 2
        || !minutes.bytes().all(|digit| digit.is_ascii_digit())
    {
        return None;
    }
    let hours: i32 = hours.parse().ok()?;
    let minutes: i32 = minutes.parse().ok()?;
    if minutes >= 60 {
        return None;
    }
    let total = hours.checked_mul(60)?.checked_add(minutes)?;
    let signed = if negative { -total } else { total };
    (total <= super::site_clock::MAX_OFFSET_MINUTES).then_some(signed)
}

/// Обычный фон с долей цвета пространства: окно узнаётся, страница не спорит с ним.
fn space_background(color: u8) -> Color32 {
    if color == 0 {
        return NORMAL_BACKGROUND;
    }
    let tint = space_color(color);
    let mix = |from: u8, to: u8| (f32::from(from) + (f32::from(to) - f32::from(from)) * 0.12).round() as u8;
    Color32::from_rgb(mix(NORMAL_BACKGROUND.r(), tint.r()), mix(NORMAL_BACKGROUND.g(), tint.g()), mix(NORMAL_BACKGROUND.b(), tint.b()))
}

/// Переход между пространствами: список вкладок въезжает сбоку.
const SPACE_SWITCH_SECONDS: f64 = 0.2;
const SPACE_SLIDE: f32 = 24.0;
const SPACE_HEADER_HEIGHT: f32 = 26.0;
/// Значок пространства внизу сайдбара: ширина места под него.
const SPACE_DOT_WIDTH: f32 = 18.0;

const DISABLED: Color32 = Color32::from_gray(80);
const TAB_ACTIVE: Color32 = Color32::from_gray(56);
const TAB_HOVERED: Color32 = Color32::from_gray(42);
const ICON_BUTTON_SIZE: f32 = 24.0;
/// Верхняя строка: ниже системной в Windows 11 (32).
const BAR_HEIGHT: f32 = 28.0;
const WINDOW_BUTTON_WIDTH: f32 = 40.0;
const ADDRESS_MAX_WIDTH: f32 = 640.0;
const ICON_SIZE: f32 = 16.0;
const TAB_HEIGHT: f32 = 34.0;
/// Избранное — плитки сверху, как в Arc.
const TILE_HEIGHT: f32 = 44.0;
const TILE_GAP: f32 = 6.0;
const TILE_ICON: f32 = 20.0;
const TILE_FILL: Color32 = Color32::from_gray(40);
const TILE_HOVERED: Color32 = Color32::from_gray(48);
const TILE_ACTIVE: Color32 = Color32::from_gray(64);
const MENU_WIDTH: f32 = 200.0;
const PAGE_MENU_WIDTH: f32 = 240.0;
const LAUNCHER_WIDTH: f32 = 600.0;
/// Окно настроек: ширина, колонка разделов, колонка названий горячих клавиш.
const SETTINGS_WIDTH: f32 = 780.0;
const SETTINGS_NAV_WIDTH: f32 = 168.0;
const SHORTCUT_LABEL_WIDTH: f32 = 230.0;
const TALL_PANEL_HEIGHT: f32 = 640.0;
const LAUNCHER_FIELD: f32 = 50.0;
const LAUNCHER_ROW: f32 = 38.0;
/// Сколько открытых вкладок подсказывать.
const LAUNCHER_TABS: usize = 5;
const LAUNCHER_HISTORY: usize = 5;
const LAUNCHER_FILL: Color32 = Color32::from_rgb(40, 40, 45);
/// Предупреждение: подключение без шифрования, удаление.
const WARNING: Color32 = Color32::from_rgb(240, 130, 120);
/// Замечание: защищено не полностью.
const CAUTION: Color32 = Color32::from_rgb(230, 180, 90);
/// Значок сайта слева в строке адреса.
const SITE_BUTTON_WIDTH: f32 = 24.0;
/// Карточка сайта: строка разрешения — название и три выбора.
const SITE_CARD_WIDTH: f32 = 440.0;
/// Кнопка блокировщика: щит и место под число.
const SHIELD_WIDTH: f32 = 50.0;
pub const SIDEBAR_WIDTH: f32 = 260.0;
/// Сколько секунд «Очистить…» ждёт второго нажатия.
const CONFIRM_SECONDS: f64 = 4.0;
const CONFIRM_DELAY: f64 = 0.4;
const SIDEBAR_MIN_WIDTH: f32 = 200.0;
const SIDEBAR_MAX_WIDTH: f32 = 480.0;
/// За правый край сайдбара (внутри его поля) он тянется по ширине.
const SIDEBAR_GRIP: f32 = 6.0;
const SIDEBAR_PADDING: f32 = 10.0;
const DEV_PANEL_HEIGHT: f32 = 150.0;
const HOVER_HIDE_DELAY: f64 = 0.3;
const PAGE_MARGIN: f32 = 8.0;
const PAGE_CORNER: u8 = 8;
/// Зазор между панелями разделения: за него тянут их ширину.
pub const SPLIT_GAP: f32 = 8.0;
/// Панель разделения не уже, пока в окне есть место.
const PANE_MIN_WIDTH: f32 = 160.0;
const TOOLTIP_WIDTH: f32 = 400.0;
/// Подсказка под курсором, как у системных: ниже и правее острия.
const TOOLTIP_OFFSET: Vec2 = vec2(12.0, 20.0);

#[derive(Default)]
pub struct Sidebar {
    address: String,
    focus_requested: bool,
    release_requested: bool,
    editing: bool,
    /// Панель новой вкладки по центру окна (Ctrl+T), как в Arc.
    launcher: Option<Launcher>,
    /// Панель по центру окна: архив или настройки (кнопки внизу сайдбара).
    panel: Option<Panel>,
    extension_items: Vec<(String, String)>,
    extension_source: Option<(TabId, Rect)>,
    extension_store_item: Option<String>,
    /// Вопрос активной страницы о разрешении и где он на этом кадре.
    ask: Option<Ask>,
    ask_rect: Option<Rect>,
    /// «Сохранить пароль?» активной вкладки и где карточка на этом кадре.
    save_offer: Option<SaveOffer>,
    save_rect: Option<Rect>,
    /// Подсказка входов под полем страницы и где она на этом кадре.
    fill: Option<FillMenu>,
    fill_rect: Option<Rect>,
    /// Панель паролей: список (пароли — только показанные), строка поиска, удаление ждёт
    /// второго нажатия, итог импорта (и файл, который стоит удалить).
    passwords: PasswordsView,
    password_filter: String,
    password_delete: Option<(PasswordKey, f64)>,
    import_note: Option<(String, Option<PathBuf>)>,
    /// Строка поиска по странице (Ctrl+F) и где она на этом кадре.
    find: Option<FindBar>,
    find_rect: Option<Rect>,
    /// Что искали в прошлый раз: Ctrl+F подставит.
    find_last: String,
    /// Где страница на этом кадре.
    page: Option<Rect>,
    /// «Очистить…» в настройках ждёт второго нажатия: что и с какого времени.
    confirm: Option<(ClearData, f64)>,
    archive_count: usize,
    /// Кнопка загрузок: `None` — ничего не идёт, иначе общая доля (`NAN` — размер неизвестен).
    downloads_progress: Option<f32>,
    /// Блокировщик для активной вкладки: кнопка в верхней строке.
    shield: ShieldView,
    /// Карточка сайта активной вкладки: значок слева в строке адреса.
    site: SiteView,
    /// Поиск по сайтам в разделе разрешений настроек.
    permission_filter: String,
    /// Открытый раздел настроек.
    settings_page: SettingsPage,
    /// Горячие клавиши: какому действию записываем сочетание, что нажато (`None` — Esc) и
    /// пояснение под заголовком (`true` — предупреждение).
    recording: Option<keys::Action>,
    recorded: Option<Option<keys::Chord>>,
    shortcut_note: Option<(String, bool)>,
    /// Меню правого клика по странице: что под курсором и где (точки egui).
    page_menu: Option<(PageMenu, egui::Pos2)>,
    /// Короткая подсказка под верхней строкой («Адрес скопирован») и когда показана.
    toast: Option<(String, f64)>,
    icons: TabIcons,
    /// Значки сайтов архива с диска (`favicons`); `None` — значка нет.
    site_icons: HashMap<String, Option<TextureHandle>>,
    missing_icons: Vec<String>,
    drag: Option<TabId>,
    collapsed: bool,
    private: bool,
    /// Выдвинут наведением на левый край, держится, пока мышь над ним.
    peek_hover: bool,
    left_at: Option<f64>,
    /// 0 — сайдбар закреплён, 1 — свёрнут (Ctrl+S).
    dock: Slide,
    /// 0 — свёрнутый сайдбар выдвинут, 1 — спрятан.
    peek: Slide,
    /// Где сайдбар на этом кадре: клики туда не идут странице.
    visible: Option<Rect>,
    tuning: Tuning,
    /// `--pilot-dev`: ползунки `tuning` внизу сайдбара.
    dev: bool,
    /// Страница во весь экран (видео): ни сайдбара, ни полей.
    fullscreen: bool,
    /// Окно развёрнуто: кнопка «восстановить» вместо «развернуть».
    maximized: bool,
    /// Верхняя строка и её кнопки на этом кадре: пустые места строки — заголовок окна.
    caption: Option<(Rect, Vec<Rect>)>,
    width: f32,
    /// Тянут за край: ширина до начала, страница пока разложена под неё.
    width_drag: Option<f32>,
    width_changed: bool,
    /// Тянут зазор между панелями разделения: мышь страницам не идёт.
    split_drag: bool,
    /// Пространства из последнего `TabsView` и текущее.
    spaces: Vec<Space>,
    space: SpaceId,
    /// Переход между пространствами: когда начался и с какой стороны въезжает список (±1).
    space_switch: Option<(f64, f32)>,
    /// Имя пространства правится в заголовке списка; `true` — полю ещё дать фокус.
    renaming: Option<(SpaceId, String, bool)>,
    /// «Удалить пространство» ждёт второго нажатия: какое и с какого времени.
    space_delete: Option<(SpaceId, f64)>,
}

#[derive(Default)]
struct TabIcons {
    disk: Option<Favicons>,
    live: HashMap<TabId, Option<Arc<ColorImage>>>,
    textures: HashMap<TabId, TabIcon>,
}

struct TabIcon {
    url: String,
    frame: u64,
    texture: Option<TextureHandle>,
}

impl TabIcons {
    fn paint(&mut self, ui: &egui::Ui, tab: &TabInfo, rect: Rect, tint: Color32) -> bool {
        if !ui.is_rect_visible(rect) {
            return false;
        }
        let frame = ui.ctx().cumulative_frame_nr();
        let url = &tab.page.url;
        let load = || {
            let image = match self.live.get(&tab.id) {
                Some(image) => image.clone(),
                None if !tab.private => self.disk.as_ref()
                    .and_then(|disk| disk.load(url))
                    .and_then(|png| super::engine::decode_favicon(&png))
                    .map(Arc::new),
                None => None,
            };
            let texture = image.map(|image| {
                ui.ctx().load_texture(format!("favicon-{}", tab.id), egui::ImageData::Color(image), TextureOptions::LINEAR)
            });
            TabIcon { url: url.clone(), frame, texture }
        };
        let icon = self.textures.entry(tab.id).or_insert_with(&load);
        if icon.url != *url {
            *icon = load();
        }
        icon.frame = frame;
        let Some(texture) = &icon.texture else { return false };
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(texture.id(), rect, uv, tint);
        true
    }
}

/// Параметры анимации сайдбара; с `--pilot-dev` крутятся на лету.
#[derive(Clone, Copy)]
pub struct Tuning {
    pub slide_ms: f32,
    /// Ctrl+S: на какой доле пути (вокруг середины) снимок «до» растворяется в «после».
    /// Меньше — меньше двойного изображения, но сильнее растянут каждый снимок; 0 — резкая смена.
    pub blend: f32,
    /// Ctrl+S: на какой доле пути в конце поверх растянутого «после» проявляется оно же
    /// пиксель в пиксель на итоговом месте. Иначе растянутый текст чуть мыльный и в последнем
    /// кадре рывком становится резким. 0 — выключено.
    pub sharpen: f32,
    /// Замедление всего перехода, чтобы рассмотреть.
    pub slow_motion: f32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self { slide_ms: 180.0, blend: 0.6, sharpen: 0.4, slow_motion: 1.0 }
    }
}

impl Tuning {
    fn slide_seconds(&self) -> f64 {
        f64::from(self.slide_ms * self.slow_motion) / 1000.0
    }

    /// Доля снимка «после» на доле пути `progress`.
    pub fn blend_at(&self, progress: f32) -> f32 {
        if self.blend <= 0.0 {
            return if progress >= 0.5 { 1.0 } else { 0.0 };
        }
        let t = ((progress - 0.5) / self.blend + 0.5).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Доля резкого «после» на доле пути `progress`.
    pub fn sharpen_at(&self, progress: f32) -> f32 {
        if self.sharpen <= 0.0 {
            return 0.0;
        }
        let t = ((progress - (1.0 - self.sharpen)) / self.sharpen).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Снимок «после», пришедший с опозданием, проявляется за это время, а не скачком.
    pub fn late_fade_seconds(&self) -> f32 {
        0.06 * self.slow_motion
    }
}

/// Где страница на этом кадре и куда она едет при Ctrl+S.
pub struct PageGeometry {
    pub visible: Rect,
    /// Куда страница приедет: под этот размер Chromium её и раскладывает.
    pub to: Rect,
    /// Переход Ctrl+S: пройденная доля пути, 0…1.
    pub progress: Option<f32>,
    /// Сайдбар тянут за край: страница едет за ним, а раскладывается один раз — когда отпустят.
    pub sidebar_drag: bool,
    /// Страницы на этом кадре: панели разделения в `visible` или одна активная вкладка во всю неё.
    pub panes: Vec<(TabId, Rect)>,
}

impl PageGeometry {
    /// Где страница вкладки; её нет в окне — вся область.
    pub fn pane(&self, tab: Option<TabId>) -> Rect {
        self.panes.iter().find(|(pane, _)| Some(*pane) == tab).map_or(self.visible, |(_, rect)| *rect)
    }
}

/// Панели разделения в области страниц: столбцы с долями ширины `shares`, между ними зазор. Узкая
/// панель — не уже `PANE_MIN_WIDTH` за счёт остальных, пока место есть. Одна функция и для
/// раскладки страниц (`Shell`), и для рисования.
pub fn pane_rects(area: Rect, shares: &[f32]) -> Vec<Rect> {
    let count = shares.len();
    if count <= 1 {
        return vec![area; count];
    }
    let free = (area.width() - SPLIT_GAP * (count - 1) as f32).max(count as f32);
    let total: f32 = shares.iter().sum();
    let mut widths: Vec<f32> = shares.iter().map(|share| free * share / total.max(f32::EPSILON)).collect();
    let min = PANE_MIN_WIDTH.min(free / count as f32);
    let short: f32 = widths.iter().map(|width| (min - width).max(0.0)).sum();
    let spare: f32 = widths.iter().map(|width| (width - min).max(0.0)).sum();
    if short > 0.0 && spare > 0.0 {
        for width in &mut widths {
            *width = if *width < min { min } else { *width - (*width - min) * short / spare };
        }
    }
    let mut left = area.left();
    widths
        .iter()
        .enumerate()
        .map(|(index, width)| {
            let right = if index + 1 == count { area.right() } else { (left + width).round() };
            let rect = Rect::from_min_max(pos2(left, area.top()), pos2(right, area.bottom()));
            left = right + SPLIT_GAP;
            rect
        })
        .collect()
}

/// Как снимок страницы ложится в её область.
#[derive(Clone, Copy)]
pub enum PageFit {
    /// Растянут по области (Ctrl+S: совпадают центр и края раскладок).
    Stretch,
    /// 1:1 от левого верхнего угла, размер в точках: кадр не того размера вне переходов.
    Actual(Vec2),
    /// По ширине области с сохранением пропорций, размер в точках: смена размера окна.
    Width(Vec2),
}

/// Что рисовать на месте страницы.
pub struct PageLayers {
    /// Снимки снизу вверх с прозрачностью: вне перехода один живой кадр.
    pub stack: Vec<(egui::TextureId, f32, PageFit)>,
    /// Конец перехода: «после» без растяжения на итоговом месте, обрезанное по странице.
    pub crisp: Option<(egui::TextureId, Rect, f32)>,
    /// Всплывающий виджет страницы (`<select>`): прямоугольник в точках от угла страницы.
    pub popup: Option<(Rect, egui::TextureId)>,
    pub cursor: Option<egui::CursorIcon>,
    /// Подсказка `title` элемента под курсором.
    pub tooltip: Option<String>,
    /// Вход в полноэкранный режим или выход: вместо `stack`.
    pub zoom: Option<ZoomLayers>,
    /// Окно разворачивается или восстанавливается.
    pub window: Option<WindowFrame>,
    /// Раскладка перетекает (смена размера окна): вместо `stack`.
    pub flip: Option<FlipLayers>,
    /// Разделение: живые кадры панелей — вместо `stack`. Пусто — в окне одна вкладка.
    pub panes: Vec<PaneLayer>,
}

/// Панель разделения.
pub struct PaneLayer {
    pub tab: TabId,
    /// Живой кадр и его размер в точках. `None` — кадра ещё нет (страница просыпается) или панель
    /// летит (полноэкранный режим: её рисует `ZoomLayers`).
    pub frame: Option<(egui::TextureId, Vec2)>,
}

/// Перетекание раскладки: блоки страницы едут со старых мест на новые и меняют размер, их
/// содержимое сменяется, фон страницы («до» и «после» без блоков) растворяется одно в другом.
pub struct FlipLayers {
    /// Снимок «до» и его размер в точках.
    pub before: (egui::TextureId, Vec2),
    /// Кадр «после» и его размер в точках.
    pub after: Option<(egui::TextureId, Vec2)>,
    /// Доля «после», 0…1.
    pub fade: f32,
    pub blocks: Vec<FlipBlock>,
}

/// Блок: прямоугольники в точках от левого верхнего угла страницы.
pub struct FlipBlock {
    /// Где блок на этом кадре.
    pub at: Rect,
    /// Где он в снимке «до» и в кадре «после»; `None` — его там нет (или он за краем снимка).
    pub before: Option<Rect>,
    pub after: Option<Rect>,
    /// Картинка, видео, фон масштабируются с блоком; текст — нет, блок его обрезает.
    pub stretch: bool,
    /// Ближайший блок-предок: блок рисуется поверх него, его место в предке закрашено фоном.
    pub parent: Option<usize>,
}

/// Развернуть/восстановить: окно уже большое (развёрнуто), интерфейс едет из прежней рамки в
/// новую, вокруг неё рабочий стол.
pub struct WindowFrame {
    /// Рамка на этом кадре и куда она едет, точки окна.
    pub rect: Rect,
    pub to: Rect,
    /// Пройденная доля пути с замедлением, 0…1.
    pub progress: f32,
    /// Скругление углов рамки (у развёрнутого окна углов нет).
    pub corner: u8,
}

/// Переход в полноэкранный режим и обратно: страница плавно растёт до экрана (или сжимается
/// на место), снимок «до» растворяется в кадре «после», интерфейс гаснет (или проявляется).
pub struct ZoomLayers {
    /// Откуда идёт страница, точки окна (может выходить за окно).
    pub from: Rect,
    pub entering: bool,
    /// Окно в рамке и скругление его углов: при входе там гаснет прежний интерфейс, при выходе
    /// проявляется. Окно на переходе во весь экран, вокруг — рабочий стол.
    pub window: Option<(Rect, u8)>,
    /// Пройденная доля пути с замедлением, 0…1.
    pub progress: f32,
    /// Доля времени перехода, 0…1.
    pub linear: f32,
    /// Снимок «до» и отношение его сторон.
    pub before: (egui::TextureId, f32),
    /// Кадр «после», отношение сторон и непрозрачность.
    pub after: Option<(egui::TextureId, f32, f32)>,
    /// Непрозрачность страницы «после» целиком (видео может смениться раньше).
    pub after_page: f32,
    /// Летит только видео.
    pub video: Option<VideoZoom>,
}

/// Где видео, доли страницы: в снимке «до», в кадре «после» и куда оно садится.
#[derive(Clone, Copy)]
pub struct VideoZoom {
    pub before: Rect,
    pub after: Rect,
    pub land: Rect,
    /// Пройденная доля пути видео (при выходе оно ждёт, пока известно место плеера).
    pub flight: f32,
}

/// Самый большой прямоугольник с отношением сторон `aspect` в `rect`, по центру.
fn fit(rect: Rect, aspect: f32) -> Rect {
    let size = if rect.width() / rect.height() > aspect {
        vec2(rect.height() * aspect, rect.height())
    } else {
        vec2(rect.width(), rect.width() / aspect)
    };
    Rect::from_center_size(rect.center(), size)
}

fn lerp_rect(from: Rect, to: Rect, t: f32) -> Rect {
    Rect::from_min_max(from.min.lerp(to.min, t), from.max.lerp(to.max, t))
}

fn smoothstep(from: f32, to: f32, t: f32) -> f32 {
    let t = ((t - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Часть `uv` (доли) прямоугольника `rect`.
fn sub_rect(rect: Rect, uv: Rect) -> Rect {
    Rect::from_min_max(rect.lerp_inside(uv.min.to_vec2()), rect.lerp_inside(uv.max.to_vec2()))
}

fn paint_texture(ui: &egui::Ui, texture: egui::TextureId, rect: Rect, uv: Rect, alpha: f32, corner: f32) {
    if alpha <= 0.0 {
        return;
    }
    egui::Image::from_texture(egui::load::SizedTexture::new(texture, rect.size()))
        .uv(uv)
        .corner_radius(corner.round() as u8)
        .tint(Color32::from_white_alpha((alpha * 255.0).round() as u8))
        .paint_at(ui, rect);
}

/// Летит видео: от его места в снимке «до» к месту в кадре «после», со сменой снимка на живой
/// кадр посередине. Страница «до» гаснет на месте, «после» проявляется в конце — там, где видео
/// уже стоит пиксель в пиксель.
fn paint_video_zoom(ui: &egui::Ui, zoom: &ZoomLayers, to: Rect, corners: (f32, f32), video: VideoZoom) {
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let (before, before_aspect) = zoom.before;
    let from_page = fit(zoom.from, before_aspect);
    let to_page = zoom.after.map_or(to, |(_, aspect, _)| fit(to, aspect));
    // Полноэкранная страница — то же видео: на месте она двоила бы уменьшающееся. Её поля
    // чёрные, как фон перехода.
    if zoom.entering {
        paint_texture(ui, before, from_page, full, 1.0 - smoothstep(0.0, 0.35, zoom.linear), corners.0);
    }
    if let Some((after, _, _)) = zoom.after {
        paint_texture(ui, after, to_page, full, zoom.after_page, corners.1);
    }
    let rect = lerp_rect(sub_rect(from_page, video.before), sub_rect(to_page, video.land), video.flight);
    // Снимок под живым кадром непрозрачен: два полупрозрачных слоя поверх чёрного темнее обоих.
    let after_alpha = zoom.after.map_or(0.0, |(_, _, alpha)| alpha);
    paint_texture(ui, before, rect, video.before, if after_alpha < 1.0 { 1.0 } else { 0.0 }, 0.0);
    if let Some((after, _, alpha)) = zoom.after {
        paint_texture(ui, after, rect, video.after, alpha, 0.0);
    }
}

/// Снимки вписаны в растущий прямоугольник без искажений: в начале «до» точно на старом месте,
/// в конце «после» точно на новом.
fn paint_zoom(ui: &egui::Ui, zoom: &ZoomLayers, to: Rect, corners: (f32, f32)) {
    if let Some(video) = zoom.video {
        return paint_video_zoom(ui, zoom, to, corners, video);
    }
    let rect = lerp_rect(zoom.from, to, zoom.progress);
    let corner = egui::CornerRadius::same(emath::lerp(corners.0..=corners.1, zoom.progress).round() as u8);
    let after_alpha = zoom.after.map_or(0.0, |(_, _, alpha)| alpha);
    let layers = [Some((zoom.before.0, zoom.before.1, 1.0 - after_alpha)), zoom.after];
    for (texture, aspect, alpha) in layers.into_iter().flatten().filter(|layer| layer.2 > 0.0) {
        let rect = fit(rect, aspect);
        egui::Image::from_texture(egui::load::SizedTexture::new(texture, rect.size()))
            .corner_radius(corner)
            .tint(Color32::from_white_alpha((alpha * 255.0).round() as u8))
            .paint_at(ui, rect);
    }
}

/// Снимок 1:1 от левого верхнего угла страницы: так ведёт себя сама страница при смене размера
/// окна. Если он меньше страницы, зазор справа и снизу залит цветом у его левого нижнего угла
/// (обычно фон страницы): продолжать крайнюю строку нельзя — на ней бывает текст, он вытягивается
/// в полосы.
fn paint_anchored(ui: &egui::Ui, page: Rect, texture: egui::TextureId, size: Vec2, texels: Vec2, alpha: f32) {
    let painter = ui.painter().with_clip_rect(page.intersect(ui.clip_rect()));
    let tint = Color32::from_white_alpha((alpha * 255.0).round() as u8);
    let shown = Rect::from_min_size(page.min, size);
    let pixels = texels;
    // Левый нижний угол, чуть внутрь: справа полоса прокрутки (бывает тёмной), а крайние строка
    // и столбец кадра Chromium бывают пустыми.
    let corner = pos2(3.5 / pixels.x.max(4.0), 1.0 - 3.5 / pixels.y.max(4.0));
    let part = |rect: Rect, uv: Rect| {
        if rect.is_positive() {
            painter.add(egui::epaint::RectShape::filled(rect, 0, tint).with_texture(texture, uv));
        }
    };
    part(shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
    let fill = Rect::from_min_max(corner, corner);
    part(Rect::from_min_max(pos2(shown.right(), page.top()), page.max), fill);
    part(Rect::from_min_max(pos2(page.left(), shown.bottom()), pos2(shown.right().min(page.right()), page.bottom())), fill);
}

/// Где на экране окажется `inner` (прямоугольник снимка внутри `from`), если `from` нарисован в `to`.
fn map_into(inner: Rect, from: Rect, to: Rect, stretch: bool) -> Rect {
    if !stretch {
        return inner.translate(to.min - from.min);
    }
    let scale = to.size() / from.size().max(Vec2::splat(1e-3));
    Rect::from_min_max(to.min + (inner.min - from.min) * scale, to.min + (inner.max - from.min) * scale)
}

/// Где в снимке взять цвет фона вокруг блока `hole`: пиксель над его левым верхним углом.
fn hole_texel(hole: Rect, size: Vec2, texel: f32) -> egui::Pos2 {
    let at = (hole.min - Vec2::splat(texel)).clamp(pos2(texel, texel) * 0.5, (size - Vec2::splat(texel * 0.5)).to_pos2());
    (at.to_vec2() / size).to_pos2()
}

/// `dest` — часть снимка `uv`, кроме дыр: они залиты своим цветом (точка снимка). Дыры вырезаны,
/// а не нарисованы поверх: при полупрозрачном слое заплатка поверх не закрыла бы то, что под ней.
fn paint_holed(painter: &egui::Painter, texture: egui::TextureId, dest: Rect, uv: Rect, holes: &[(Rect, egui::Pos2)], tint: Color32) {
    if !dest.is_positive() {
        return;
    }
    let holes: Vec<(Rect, egui::Pos2)> =
        holes.iter().filter(|(hole, _)| hole.intersects(dest)).map(|(hole, color)| (hole.intersect(dest), *color)).collect();
    let mut ys: Vec<f32> = [dest.min.y, dest.max.y].into_iter().chain(holes.iter().flat_map(|(hole, _)| [hole.min.y, hole.max.y])).collect();
    ys.sort_by(f32::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    let map = |x: f32, y: f32| pos2(
        emath::remap(x, dest.x_range(), uv.x_range()),
        emath::remap(y, dest.y_range(), uv.y_range()),
    );
    let mut mesh = egui::Mesh::with_texture(texture);
    let mut row: Vec<&(Rect, egui::Pos2)> = Vec::new();
    for band in ys.windows(2) {
        let (top, bottom) = (band[0], band[1]);
        if bottom - top < 0.01 {
            continue;
        }
        let middle = (top + bottom) / 2.0;
        row.clear();
        row.extend(holes.iter().filter(|(hole, _)| hole.min.y <= middle && middle < hole.max.y));
        row.sort_by(|a, b| a.0.min.x.total_cmp(&b.0.min.x));
        let mut x = dest.min.x;
        let picture = |mesh: &mut egui::Mesh, from: f32, to: f32| {
            if to - from > 0.01 {
                let rect = Rect::from_min_max(pos2(from, top), pos2(to, bottom));
                mesh.add_rect_with_uv(rect, Rect::from_min_max(map(from, top), map(to, bottom)), tint);
            }
        };
        for (hole, color) in row.iter().copied() {
            if hole.max.x <= x {
                continue;
            }
            picture(&mut mesh, x, hole.min.x);
            let rect = Rect::from_min_max(pos2(hole.min.x.max(x), top), pos2(hole.max.x, bottom));
            mesh.add_rect_with_uv(rect, Rect::from_min_max(*color, *color), tint);
            x = hole.max.x;
        }
        picture(&mut mesh, x, dest.max.x);
    }
    painter.add(mesh);
}

/// Слой перетекания (снимок «до» или кадр «после»): фон страницы без блоков (`blocks == false`)
/// или блоки по порядку документа — каждый без своих детей-блоков, дети поверх.
fn paint_flip_layer(ui: &egui::Ui, page: Rect, flip: &FlipLayers, texture: egui::TextureId, size: Vec2, after: bool, blocks: bool, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let texel = 1.0 / ui.pixels_per_point();
    let tint = Color32::from_white_alpha((alpha * 255.0).round() as u8);
    let source = |block: &FlipBlock| if after { block.after } else { block.before };
    let painter = ui.painter().with_clip_rect(page.intersect(ui.clip_rect()));
    let offset = page.min.to_vec2();
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

    if blocks {
        return paint_flip_blocks(&painter, flip, texture, size, offset, after, texel, tint);
    }
    // Фон: снимок 1:1 от угла страницы, справа и снизу продолжен цветом у левого нижнего угла.
    let shown = Rect::from_min_size(page.min, size);
    let roots: Vec<(Rect, egui::Pos2)> = flip
        .blocks
        .iter()
        .filter(|block| block.parent.is_none())
        .filter_map(|block| source(block).map(|hole| (hole.translate(offset), hole_texel(hole, size, texel))))
        .collect();
    paint_holed(&painter, texture, shown, full, &roots, tint);
    let pixels = size * ui.pixels_per_point();
    let corner = pos2(3.5 / pixels.x.max(4.0), 1.0 - 3.5 / pixels.y.max(4.0));
    let fill = Rect::from_min_max(corner, corner);
    for gap in [
        Rect::from_min_max(pos2(shown.right(), page.top()), page.max),
        Rect::from_min_max(pos2(page.left(), shown.bottom()), pos2(shown.right().min(page.right()), page.bottom())),
    ] {
        if gap.is_positive() {
            painter.add(egui::epaint::RectShape::filled(gap, 0, tint).with_texture(texture, fill));
        }
    }
}

#[expect(clippy::too_many_arguments)]
fn paint_flip_blocks(
    painter: &egui::Painter,
    flip: &FlipLayers,
    texture: egui::TextureId,
    size: Vec2,
    offset: Vec2,
    after: bool,
    texel: f32,
    tint: Color32,
) {
    let source = |block: &FlipBlock| if after { block.after } else { block.before };
    for (index, block) in flip.blocks.iter().enumerate() {
        let Some(from) = source(block) else {
            continue;
        };
        let at = block.at.translate(offset);
        if !at.is_positive() {
            continue;
        }
        let uv = Rect::from_min_max((from.min.to_vec2() / size).to_pos2(), (from.max.to_vec2() / size).to_pos2());
        if block.stretch {
            let children: Vec<(Rect, egui::Pos2)> = flip
                .blocks
                .iter()
                .filter(|child| child.parent == Some(index))
                .filter_map(|child| source(child).map(|hole| (map_into(hole, from, at, true), hole_texel(hole, size, texel))))
                .collect();
            paint_holed(painter, texture, at, uv, &children, tint);
        } else {
            // Текст 1:1 от угла блока, обрезан его рамкой.
            let shown = Rect::from_min_size(at.min, from.size());
            let visible = shown.intersect(at);
            if visible.is_positive() {
                let part = Rect::from_min_max(
                    pos2(emath::remap(visible.min.x, shown.x_range(), uv.x_range()), emath::remap(visible.min.y, shown.y_range(), uv.y_range())),
                    pos2(emath::remap(visible.max.x, shown.x_range(), uv.x_range()), emath::remap(visible.max.y, shown.y_range(), uv.y_range())),
                );
                paint_holed(painter, texture, visible, part, &[], tint);
            }
        }
    }
}

fn paint_flip(ui: &egui::Ui, page: Rect, flip: &FlipLayers) {
    let (before, before_size) = flip.before;
    // Фон «до» под фоном «после» непрозрачен, пока тот не проявился целиком: иначе середина темнее.
    // Блоки смешиваются друг с другом поверх фонов: фон «после» их не застилает.
    let under = if flip.fade < 1.0 { 1.0 } else { 0.0 };
    paint_flip_layer(ui, page, flip, before, before_size, false, false, under);
    if let Some((after, after_size)) = flip.after {
        paint_flip_layer(ui, page, flip, after, after_size, true, false, flip.fade);
    }
    paint_flip_layer(ui, page, flip, before, before_size, false, true, 1.0 - flip.fade);
    if let Some((after, after_size)) = flip.after {
        paint_flip_layer(ui, page, flip, after, after_size, true, true, flip.fade);
    }
}

fn paint_page(ui: &egui::Ui, page: Rect, layers: &PageLayers, corner: u8) {
    if let Some(flip) = &layers.flip {
        paint_flip(ui, page, flip);
        if let Some((rect, texture)) = layers.popup {
            let rect = rect.translate(page.min.to_vec2());
            egui::Image::from_texture(egui::load::SizedTexture::new(texture, rect.size())).paint_at(ui, rect);
        }
        return;
    }
    let rounded = egui::CornerRadius::same(corner);
    // Ctrl+S: снимки растягиваем по текущей ширине — так центр, левый и правый края их раскладок
    // совпадают на каждом кадре. Смена размера окна и кадр не того размера — 1:1 (`paint_anchored`).
    let ppp = ui.pixels_per_point();
    for &(texture, alpha, fit) in &layers.stack {
        match fit {
            PageFit::Actual(size) if (size - page.size()).abs().max_elem() > 0.5 => {
                paint_anchored(ui, page, texture, size, size * ppp, alpha);
                continue;
            }
            PageFit::Width(size) if (size - page.size()).abs().max_elem() > 0.5 => {
                let shown = size * (page.width() / size.x.max(1.0));
                paint_anchored(ui, page, texture, shown, size * ppp, alpha);
                continue;
            }
            _ => {}
        }
        egui::Image::from_texture(egui::load::SizedTexture::new(texture, page.size()))
            .corner_radius(rounded)
            .tint(Color32::from_white_alpha((alpha * 255.0).round() as u8))
            .paint_at(ui, page);
    }
    if let Some((texture, rect, alpha)) = layers.crisp {
        let rect = emath::GuiRounding::round_to_pixels(rect, ui.pixels_per_point());
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let tint = Color32::from_white_alpha((alpha * 255.0).round() as u8);
        let shape = egui::epaint::RectShape::filled(rect, rounded, tint).with_texture(texture, uv);
        ui.painter().with_clip_rect(page).add(shape);
    }
    if let Some((rect, texture)) = layers.popup {
        let rect = rect.translate(page.min.to_vec2());
        egui::Image::from_texture(egui::load::SizedTexture::new(texture, rect.size())).paint_at(ui, rect);
    }
}

/// Панели разделения: живой кадр каждой в её прямоугольнике, вокруг активной — рамка. `moving` —
/// идёт переход (Ctrl+S, окно меняет размер): Chromium уже раскладывает страницы под итоговый
/// размер, а кадры растянуты по панелям на ходу.
fn paint_panes(ui: &egui::Ui, panes: &[(TabId, Rect)], layers: &PageLayers, active: Option<TabId>, moving: bool, private: bool) {
    let rounded = egui::CornerRadius::same(PAGE_CORNER);
    for &(tab, rect) in panes {
        let frame = layers.panes.iter().find(|pane| pane.tab == tab).and_then(|pane| pane.frame);
        if let Some((texture, size)) = frame {
            // Кадр не того размера вне перехода (тянут зазор, Chromium ещё не перестроил страницу) — 1:1.
            if !moving && (size - rect.size()).abs().max_elem() > 0.5 {
                paint_anchored(ui, rect, texture, size, size * ui.pixels_per_point(), 1.0);
            } else {
                egui::Image::from_texture(egui::load::SizedTexture::new(texture, rect.size())).corner_radius(rounded).paint_at(ui, rect);
            }
        }
        if Some(tab) != active {
            continue;
        }
        if let Some((popup, texture)) = layers.popup {
            let popup = popup.translate(rect.min.to_vec2());
            egui::Image::from_texture(egui::load::SizedTexture::new(texture, popup.size())).paint_at(ui, popup);
        }
        let color = if private { PRIVATE_ACCENT } else { ui.visuals().selection.stroke.color };
        ui.painter().rect_stroke(rect, rounded, Stroke::new(1.5, color), egui::StrokeKind::Outside);
    }
}

/// Сайдбар поверх страницы: свой фон и тень, иначе он сольётся с ней.
fn paint_overlay_panel(ui: &egui::Ui, rect: Rect, background: Color32) {
    let corner = egui::CornerRadius { nw: 0, sw: 0, ne: 12, se: 12 };
    let shadow = egui::Shadow { offset: [0, 0], blur: 24, spread: 0, color: Color32::from_black_alpha(120) };
    ui.painter().add(shadow.as_shape(rect, corner));
    ui.painter().rect_filled(rect, corner, background);
}

/// Положение сайдбара: 0 — открыт, 1 — спрятан. Время — часы egui, в секундах.
#[derive(Default)]
struct Slide {
    from: f32,
    to: f32,
    start: f64,
    duration: f64,
}

impl Slide {
    fn at(value: f32) -> Self {
        Self { from: value, to: value, ..Default::default() }
    }

    fn progress(&self, now: f64) -> f32 {
        if self.duration <= 0.0 {
            return 1.0;
        }
        ((now - self.start) / self.duration).clamp(0.0, 1.0) as f32
    }

    fn value(&self, now: f64) -> f32 {
        emath::lerp(self.from..=self.to, emath::easing::cubic_out(self.progress(now)))
    }

    fn is_moving(&self, now: f64) -> bool {
        self.from != self.to && self.progress(now) < 1.0
    }

    fn target(&self) -> f32 {
        self.to
    }

    fn eased(&self, now: f64) -> f32 {
        emath::easing::cubic_out(self.progress(now))
    }

    /// Разворот посреди движения — от текущего положения, за пропорциональное время.
    fn set_target(&mut self, to: f32, now: f64, full_duration: f64) {
        if to == self.to {
            return;
        }
        let from = self.value(now);
        *self = Self {
            from,
            to,
            start: now,
            duration: full_duration * f64::from((to - from).abs()),
        };
    }
}

impl Sidebar {
    pub fn with_dev(dev: bool, favicons: Favicons) -> Self {
        let mut tuning = Tuning::default();
        // `PILOT_SLOW_MOTION=<раз>`: переходы медленнее — для проверки по снимкам.
        if let Some(slow) = std::env::var("PILOT_SLOW_MOTION").ok().and_then(|value| value.parse::<f32>().ok()) {
            tuning.slow_motion = slow.clamp(0.1, 20.0);
        }
        let icons = TabIcons { disk: Some(favicons), ..Default::default() };
        Self { dev, tuning, icons, width: SIDEBAR_WIDTH, ..Default::default() }
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    }

    /// Ширину поменяли (отпустили край): пора сохранить сессию.
    pub fn take_width_changed(&mut self) -> bool {
        std::mem::take(&mut self.width_changed)
    }

    pub fn tuning(&self) -> Tuning {
        self.tuning
    }

    pub fn focus_address(&mut self) {
        self.launcher = None;
        self.panel = None;
        self.focus_requested = true;
    }

    pub fn start_new_tab(&mut self) {
        self.panel = None;
        self.launcher = Some(Launcher::default());
    }

    /// Панель новой вкладки, чей выбор откроется рядом с активной вкладкой (Ctrl+\).
    pub fn start_new_tab_beside(&mut self) {
        self.panel = None;
        self.launcher = Some(Launcher { beside: true, ..Default::default() });
    }

    pub fn set_site(&mut self, site: SiteView) {
        self.site = site;
    }

    pub fn set_shield(&mut self, shield: ShieldView) {
        self.shield = shield;
    }

    pub fn open_page_menu(&mut self, menu: PageMenu, at: egui::Pos2) {
        self.page_menu = Some((menu, at));
    }

    /// Подсказка показывается с ближайшего кадра.
    pub fn toast(&mut self, text: &str) {
        self.toast = Some((text.to_owned(), f64::NAN));
    }

    /// Адреса архива, чьих значков сайтов ещё нет: загрузить с диска (`set_site_icon`).
    pub fn take_missing_icons(&mut self) -> Vec<String> {
        std::mem::take(&mut self.missing_icons)
    }

    pub fn set_site_icon(&mut self, ctx: &egui::Context, url: &str, image: Option<ColorImage>) {
        let site = history::host(url).to_owned();
        let texture = image.map(|image| ctx.load_texture(format!("site-{site}"), image, TextureOptions::LINEAR));
        self.site_icons.insert(site, texture);
    }

    /// Клавиатура ушла странице: egui об этом не знает, отпускаем поле сами.
    pub fn release_focus(&mut self) {
        self.release_requested = true;
        self.editing = false;
        if let Some(bar) = &mut self.find {
            bar.release = true;
            bar.focused = false;
        }
        self.launcher = None;
        self.panel = None;
    }

    /// Строка поиска: открыть или взять клавиатуру и выделить текст. Только что открытая с
    /// прошлым текстом — его и искать (возвращает).
    pub fn open_find(&mut self) -> Option<String> {
        if let Some(bar) = &mut self.find {
            bar.focus = true;
            return None;
        }
        let query = self.find_last.clone();
        self.find = Some(FindBar { query: query.clone(), focus: true, ..Default::default() });
        (!query.is_empty()).then_some(query)
    }

    pub fn close_find(&mut self) {
        if let Some(bar) = self.find.take() {
            self.find_last = bar.query;
        }
    }

    pub fn is_find_open(&self) -> bool {
        self.find.is_some()
    }

    /// Что ищем сейчас (или искали в прошлый раз).
    pub fn find_query(&self) -> &str {
        self.find.as_ref().map_or(&self.find_last, |bar| &bar.query)
    }

    pub fn set_find_result(&mut self, result: Option<(i32, i32)>) {
        if let Some(bar) = &mut self.find {
            bar.result = result;
        }
    }

    pub fn set_ask(&mut self, ask: Option<Ask>) {
        self.ask = ask;
    }

    pub fn set_save_offer(&mut self, offer: Option<SaveOffer>) {
        self.save_offer = offer;
    }

    pub fn set_fill(&mut self, fill: Option<FillMenu>) {
        self.fill = fill;
    }

    /// Вкладка, у чьего поля сейчас подсказка входов.
    pub fn fill_tab(&self) -> Option<TabId> {
        self.fill.as_ref().map(|fill| fill.tab)
    }

    pub fn set_passwords(&mut self, view: PasswordsView) {
        self.passwords = view;
    }

    pub fn set_import_note(&mut self, note: Option<(String, Option<PathBuf>)>) {
        self.import_note = note;
    }

    pub fn open_passwords(&mut self) {
        self.launcher = None;
        self.page_menu = None;
        self.password_filter.clear();
        self.password_delete = None;
        self.panel = Some(Panel::Passwords);
    }

    pub fn open_downloads(&mut self) {
        self.launcher = None;
        self.page_menu = None;
        self.panel = Some(Panel::Downloads);
    }

    pub fn open_settings(&mut self) {
        self.launcher = None;
        self.page_menu = None;
        self.panel = Some(Panel::Settings);
    }

    pub fn open_extensions(&mut self, tab: TabId, anchor: Rect, items: Vec<(String, String)>, store_item: Option<String>) {
        self.launcher = None;
        self.extension_items = items;
        self.extension_source = Some((tab, anchor));
        self.extension_store_item = store_item;
        self.panel = Some(Panel::Extensions);
    }

    pub fn toggle(&mut self) {
        self.collapsed = !self.collapsed;
        self.peek_hover = false;
    }

    /// Без анимации: состояние из сессии при старте.
    pub fn set_collapsed(&mut self, collapsed: bool) {
        self.collapsed = collapsed;
        self.dock = Slide::at(if collapsed { 1.0 } else { 0.0 });
        self.peek = Slide::at(1.0);
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        self.fullscreen = fullscreen;
        self.peek_hover = false;
    }

    /// Сразу после создания: имя — в поле над вкладками.
    pub fn rename_space(&mut self, id: SpaceId, name: &str) {
        self.renaming = Some((id, name.to_owned(), true));
    }

    pub fn set_private(&mut self, private: bool) {
        self.private = private;
    }

    pub fn is_private(&self) -> bool {
        self.private
    }

    /// Фон окна: в инкогнито свой, в пространстве — с оттенком его цвета.
    pub fn background(&self) -> Color32 {
        if self.private {
            PRIVATE_BACKGROUND
        } else {
            space_background(self.spaces.iter().find(|space| space.id == self.space).map_or(0, |space| space.color))
        }
    }

    pub fn set_maximized(&mut self, maximized: bool) {
        self.maximized = maximized;
    }

    /// Верхняя строка и где в ней кнопки и адрес: за остальное окно тащит система.
    pub fn caption(&self) -> Option<&(Rect, Vec<Rect>)> {
        self.caption.as_ref()
    }

    /// Где сайдбар на последнем кадре (если виден).
    pub fn visible_rect(&self) -> Option<Rect> {
        self.visible
    }

    /// The collapsed sidebar is out on hover (it hides on its own timer).
    pub fn is_peeking(&self) -> bool {
        self.peek_hover
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn is_animating(&self, ctx: &egui::Context) -> bool {
        self.is_moving(ctx.input(|input| input.time))
    }

    /// Клавиатура у интерфейса: адресная строка или панель новой вкладки.
    pub fn is_editing(&self) -> bool {
        self.editing
            || self.renaming.is_some()
            || self.launcher.is_some()
            || self.panel.is_some()
            || self.find.as_ref().is_some_and(|bar| bar.focused)
    }

    pub fn set_icon(&mut self, tab: TabId, image: Option<Arc<ColorImage>>) {
        self.icons.live.insert(tab, image);
        self.icons.textures.remove(&tab);
    }

    /// Рисует сайдбар и возвращает область страницы в точках egui.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        view: &TabsView,
        history: &History,
        archive: &Archive,
        settings: &Settings,
        downloads: &downloads::List,
        empty_hint: bool,
        page_layers: &PageLayers,
        commands: &mut Vec<Command>,
    ) -> PageGeometry {
        if self.panel != Some(Panel::Settings) {
            self.recording = None;
        }
        let recording = self.recording.is_some();
        let first_pass = ui.ctx().current_pass_index() == 0;
        let mut recorded = None;
        ui.input_mut(|input| {
            input.events.retain(|event| {
                let Event::Key { key, physical_key, pressed: true, modifiers, .. } = event else {
                    return true;
                };
                let key = keys::from_egui(*key, *physical_key);
                // Запись сочетания в настройках: нажатое не выполняется, а запоминается.
                if recording {
                    if first_pass && recorded.is_none() {
                        recorded = Some((key != Key::Escape).then(|| keys::Chord::new(modifiers.command, modifiers.shift, modifiers.alt, key)));
                    }
                    return false;
                }
                match keys::shortcut(modifiers.command, modifiers.shift, modifiers.alt, key) {
                    Some(command) => {
                        if first_pass { commands.push(command); }
                        false
                    }
                    None => true,
                }
            });
        });
        if recorded.is_some() {
            self.recorded = recorded;
        }
        self.icons.live.retain(|id, _| view.tabs.iter().any(|tab| tab.id == *id) || view.hidden.contains(id));
        // Видеопамять занимают только значки недавних кадров — список вкладок общий для всех окон.
        let previous_frame = ui.ctx().cumulative_frame_nr().saturating_sub(1);
        self.icons.textures.retain(|_, icon| icon.frame >= previous_frame);
        if !self.spaces.is_empty() && self.space != view.space {
            let index = |id: SpaceId| view.spaces.iter().position(|space| space.id == id);
            let from_left = matches!((index(self.space), index(view.space)), (Some(old), Some(new)) if new < old);
            self.space_switch = Some((ui.input(|input| input.time), if from_left { -1.0 } else { 1.0 }));
            self.space_delete = None;
        }
        self.spaces.clone_from(&view.spaces);
        self.space = view.space;
        self.archive_count = archive.tabs.len();
        self.downloads_progress = downloads_progress(downloads);
        let geometry = self.layout(ui, view, empty_hint, page_layers, commands);
        if self.launcher.is_some() {
            // Строка сверху — не заголовок окна: клик мимо панели её закрывает.
            self.caption = None;
            self.launcher(ui, view, history, archive, commands);
        } else if let Some(panel) = self.panel {
            self.caption = None;
            match panel {
                Panel::Archive => self.archive_panel(ui, archive, settings.tidy_hours, commands),
                Panel::Settings => self.settings_panel(ui, settings, commands),
                Panel::Downloads => self.downloads_panel(ui, downloads, commands),
                Panel::Passwords => self.passwords_panel(ui, commands),
                Panel::Extensions => self.extensions_panel(ui, commands),
            }
        }
        // Панель закрыта любым путём: показанные пароли снова скрыты.
        if self.panel != Some(Panel::Passwords) && self.passwords.entries.iter().any(|entry| entry.revealed.is_some()) {
            for entry in &mut self.passwords.entries {
                entry.revealed = None;
            }
            self.import_note = None;
            commands.push(Command::HidePasswords);
        }
        self.ask_rect = None;
        if !self.fullscreen && self.panel.is_none() && self.launcher.is_none() {
            if let Some(ask) = self.ask.clone() {
                self.ask_rect = Some(ask_card(ui, &ask, self.is_private(), commands));
            }
        }
        self.save_rect = None;
        if !self.fullscreen && self.panel.is_none() && self.launcher.is_none() && self.ask.is_none() {
            if let Some(offer) = self.save_offer.clone() {
                self.save_rect = Some(save_card(ui, &offer, commands));
            }
        }
        self.find_rect = None;
        if !self.fullscreen && self.panel.is_none() && self.launcher.is_none() {
            self.find_rect = self.find_bar(ui, commands);
        }
        self.fill_rect = None;
        if !self.fullscreen && self.panel.is_none() && self.launcher.is_none() && self.page_menu.is_none() {
            self.fill_rect = self.fill_menu(ui, commands);
        }
        if self.page_menu.is_some() {
            self.page_menu(ui, view, commands);
        }
        self.paint_toast(ui);
        geometry
    }

    fn layout(
        &mut self,
        ui: &mut egui::Ui,
        view: &TabsView,
        empty_hint: bool,
        page_layers: &PageLayers,
        commands: &mut Vec<Command>,
    ) -> PageGeometry {
        let full = ui.max_rect();
        let opacity = ui.opacity();
        self.caption = None;
        if self.fullscreen {
            self.visible = None;
            match &page_layers.zoom {
                Some(zoom) => {
                    // Рабочий стол вокруг окна темнеет до чёрного.
                    ui.painter().rect_filled(full, 0, Color32::from_black_alpha((zoom.progress * 255.0).round() as u8));
                    if let Some((window, corner)) = zoom.window {
                        // Прежний интерфейс гаснет там, где было окно.
                        ui.set_opacity(opacity * (1.0 - zoom.progress));
                        ui.painter().rect_filled(window, corner, self.background());
                        self.windowed(ui, window, None, view, false, page_layers, commands);
                        self.visible = None;
                        self.caption = None;
                        ui.set_opacity(opacity);
                    }
                    paint_zoom(ui, zoom, full, (f32::from(PAGE_CORNER), 0.0));
                }
                None => {
                    paint_page(ui, full, page_layers, 0);
                    self.page_pointer(ui, &[full], page_layers);
                }
            }
            let panes = view.active.map(|tab| (tab, full)).into_iter().collect();
            return PageGeometry { visible: full, to: full, progress: None, sidebar_drag: false, panes };
        }
        let Some(zoom) = &page_layers.zoom else {
            let Some(frame) = &page_layers.window else {
                return self.windowed(ui, full, None, view, empty_hint, page_layers, commands);
            };
            // Окно меняет размер: рамка едет, вокруг неё рабочий стол.
            ui.painter().rect_filled(frame.rect, frame.corner, self.background());
            return self.windowed(ui, frame.rect, Some((frame.to, frame.progress)), view, empty_hint, page_layers, commands);
        };
        // Выход: окно ещё во весь экран. Чёрное вокруг уходит, интерфейс проявляется на месте
        // окна в рамке, страница сжимается на своё место.
        let (area, corner) = zoom.window.unwrap_or((full, 0));
        ui.painter().rect_filled(full, 0, Color32::from_black_alpha(((1.0 - zoom.progress) * 255.0).round() as u8));
        ui.set_opacity(opacity * zoom.progress);
        ui.painter().rect_filled(area, corner, self.background());
        let geometry = self.windowed(ui, area, None, view, empty_hint, page_layers, commands);
        self.caption = None;
        ui.set_opacity(opacity);
        // Из полноэкранного режима страница садится в свою панель.
        paint_zoom(ui, zoom, geometry.pane(view.active), (0.0, f32::from(PAGE_CORNER)));
        geometry
    }

    /// Окно с сайдбаром: `full` — его область (при входе в полноэкранный режим — где окно было).
    /// `resize`: рамка едет (развернуть/восстановить) — куда и пройденная доля пути. Страницу
    /// Chromium раскладывает сразу под итоговую рамку, на ходу её снимки масштабируются.
    fn windowed(
        &mut self,
        ui: &mut egui::Ui,
        full: Rect,
        resize: Option<(Rect, f32)>,
        view: &TabsView,
        empty_hint: bool,
        page_layers: &PageLayers,
        commands: &mut Vec<Command>,
    ) -> PageGeometry {
        let now = ui.input(|input| input.time);
        let width = self.width;
        let edge_at = |hidden: f32| emath::lerp(full.left() + width..=full.left() + PAGE_MARGIN, hidden);
        self.track_hover(ui, full.left(), edge_at(self.sidebar_hidden(now)), now);
        let duration = self.tuning.slide_seconds();
        self.dock.set_target(if self.collapsed { 1.0 } else { 0.0 }, now, duration);
        self.peek.set_target(if self.peek_hover { 0.0 } else { 1.0 }, now, duration);
        if self.is_moving(now) {
            ui.ctx().request_repaint();
        }

        // Ctrl+S двигает закрепление (`dock`), страница идёт за краем сайдбара. Chromium
        // перестраивает её один раз, сразу под итоговую ширину, а на ходу снимки «до» и «после»
        // растянуты по текущей ширине и смешаны по пройденному пути (`Shell::morph`): перестройка
        // на каждом кадре дёргает разметку (переносы строк), сколько кадров ни давай. Промежуточные
        // перестройки не успевают (первая треть пути — ~20 мс) и, запрошенные заранее, приходят
        // сжатыми — масштаб пилой. Выдвижение (`peek`: наведение, Ctrl+L) кладёт сайдбар поверх
        // страницы, не трогая её.
        let sidebar_hidden = self.sidebar_hidden(now);
        let bar = Rect::from_min_size(full.min, vec2(full.width(), BAR_HEIGHT));
        let page_in_at = |full: Rect, hidden: f32, width: f32| {
            let edge = emath::lerp(full.left() + width..=full.left() + PAGE_MARGIN, hidden);
            Rect::from_min_max(
                pos2(edge, full.top() + BAR_HEIGHT),
                pos2(full.right() - PAGE_MARGIN, full.bottom() - PAGE_MARGIN),
            )
        };
        let page_in = |full: Rect, hidden: f32| page_in_at(full, hidden, width);
        let page = page_in(full, self.dock.value(now));
        let resizing = resize.is_some();
        let (final_full, resize_progress) = resize.map_or((full, None), |(to, progress)| (to, Some(progress)));
        // Заголовка у окна нет: за пустые места интерфейса окно тащат и разворачивают. Кнопки
        // и вкладки добавлены позже и перехватывают нажатия сами.
        let chrome = (!self.fullscreen && !resizing).then(|| ui.interact(full, Id::unique("window-chrome"), Sense::click_and_drag()));
        // Пока тянут край закреплённого сайдбара, Chromium держит прежнюю ширину страницы.
        let docked = !self.collapsed && !self.dock.is_moving(now);
        let held = self.width_drag.filter(|_| docked && !resizing);
        // Разделение: панели столбцами; иначе одна активная вкладка во всю область.
        let split = view.panes.len() > 1 && !page_layers.panes.is_empty();
        let panes: Vec<(TabId, Rect)> = if split {
            let shares: Vec<f32> = view.panes.iter().map(|(_, share)| *share).collect();
            view.panes.iter().map(|(tab, _)| *tab).zip(pane_rects(page, &shares)).collect()
        } else {
            view.active.map(|tab| (tab, page)).into_iter().collect()
        };
        let geometry = PageGeometry {
            visible: page,
            to: page_in_at(final_full, self.dock.target(), held.unwrap_or(width)),
            progress: resize_progress
                .or_else(|| self.dock.is_moving(now).then(|| self.dock.eased(now)))
                .or(held.map(|_| 1.0)),
            sidebar_drag: held.is_some(),
            panes,
        };
        // Адресная строка, поиск, подсказки входов — у активной панели.
        self.page = Some(geometry.pane(view.active));
        if split {
            paint_panes(ui, &geometry.panes, page_layers, view.active, geometry.progress.is_some(), self.private);
            // Ручки — до сайдбара: выдвинутый поверх страниц, он их закрывает.
            if chrome.is_some() && geometry.progress.is_none() {
                self.split_grips(ui, &geometry.panes, commands);
            } else {
                self.split_drag = false;
            }
        } else {
            self.split_drag = false;
            paint_page(ui, page, page_layers, PAGE_CORNER);
        }

        self.visible = None;
        if sidebar_hidden < 1.0 {
            let rect = Rect::from_min_max(
                pos2(edge_at(sidebar_hidden) - width, bar.bottom()),
                pos2(edge_at(sidebar_hidden), full.bottom()),
            );
            if rect.right() > page.left() {
                paint_overlay_panel(ui, rect, self.background());
            }
            self.visible = Some(rect);
            let inner = Rect::from_min_max(rect.min + vec2(SIDEBAR_PADDING, 2.0), rect.max - Vec2::splat(SIDEBAR_PADDING));
            let mut sidebar = ui.new_child(UiBuilder::new().max_rect(inner));
            self.sidebar_contents(&mut sidebar, view, commands);
        }
        let holes = self.top_bar(ui, bar, view, commands);
        if !self.fullscreen && !resizing {
            self.caption = Some((bar, holes));
        }

        if let Some(chrome) = chrome {
            let sidebar = self.visible;
            let on_chrome = |pos: egui::Pos2| !page.contains(pos) || sidebar.is_some_and(|rect| rect.contains(pos));
            let origin = ui.input(|input| input.pointer.press_origin());
            if origin.is_some_and(on_chrome) {
                if chrome.double_clicked() {
                    commands.push(Command::ToggleMaximize);
                } else if chrome.drag_started() {
                    commands.push(Command::DragWindow);
                }
            }
        }

        // Без вкладок страницы нет, но курсор над её местом — обычный.
        let pages: Vec<Rect> = if geometry.panes.is_empty() { vec![page] } else { geometry.panes.iter().map(|(_, rect)| *rect).collect() };
        self.page_pointer(ui, &pages, page_layers);
        if let Some(rect) = self.visible.filter(|_| !resizing && !self.is_moving(now)) {
            self.width_grip(ui, rect, full);
        }
        if empty_hint && view.active.is_none() {
            ui.painter().text(
                page.center(),
                Align2::CENTER_CENTER,
                if self.is_private() {
                    let (new, exit) = (keys::hint(keys::Action::NewTab), keys::hint(keys::Action::TogglePrivate));
                    trf!("Инкогнито · {new} — новая вкладка · {exit} — выйти", "Incognito · {new} — new tab · {exit} — exit")
                } else if view.tabs.iter().any(|tab| view.shows(tab)) {
                    // Закреплённую закрыли — вкладки есть, просто ни одна не выбрана.
                    let new = keys::hint(keys::Action::NewTab);
                    trf!("Выберите вкладку · {new} — новая", "Pick a tab · {new} — new one")
                } else {
                    let new = keys::hint(keys::Action::NewTab);
                    trf!("Нет открытых вкладок · {new} — новая", "No open tabs · {new} — new one")
                },
                FontId::proportional(14.0),
                ui.visuals().weak_text_color(),
            );
        }
        geometry
    }

    /// Курсор и подсказка страницы, когда мышь над ней, а не над интерфейсом.
    fn page_pointer(&self, ui: &egui::Ui, pages: &[Rect], layers: &PageLayers) {
        let Some(pos) = ui.input(|input| input.pointer.hover_pos()) else {
            return;
        };
        if !pages.iter().any(|page| page.contains(pos)) || self.covers(ui.ctx(), pos) {
            return;
        }
        if let Some(icon) = layers.cursor {
            ui.ctx().set_cursor_icon(icon);
        }
        if let Some(text) = &layers.tooltip {
            egui::Area::new(Id::unique("page-tooltip"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pos + TOOLTIP_OFFSET)
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(TOOLTIP_WIDTH);
                        ui.label(text);
                    });
                });
        }
    }

    /// Зазоры между панелями разделения: тянуть — ширина двух соседних панелей, двойной щелчок —
    /// все панели поровну.
    fn split_grips(&mut self, ui: &egui::Ui, panes: &[(TabId, Rect)], commands: &mut Vec<Command>) {
        let widths: Vec<f32> = panes.iter().map(|(_, rect)| rect.width()).collect();
        let total: f32 = widths.iter().sum();
        let mut dragged = false;
        for index in 0..panes.len().saturating_sub(1) {
            let (left, right) = (panes[index].1, panes[index + 1].1);
            let gap = Rect::from_x_y_ranges(left.right()..=right.left(), left.y_range());
            let response = ui.interact(gap, Id::unique(("split-grip", index)), Sense::click_and_drag());
            if response.hovered() || response.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                let mark = Rect::from_center_size(gap.center(), vec2(3.0, 44.0f32.min(gap.height())));
                ui.painter().rect_filled(mark, 1.5, Color32::from_gray(130));
            }
            if response.double_clicked() {
                commands.push(Command::ResizeSplit(vec![1.0 / panes.len() as f32; panes.len()]));
            } else if response.dragged() {
                dragged = true;
                let Some(pos) = response.interact_pointer_pos() else {
                    continue;
                };
                let both = left.width() + right.width();
                let min = PANE_MIN_WIDTH.min(both / 2.0);
                let width = (pos.x - gap.width() / 2.0 - left.left()).clamp(min, both - min);
                if (width - left.width()).abs() >= 0.5 && total > 0.0 {
                    let mut widths = widths.clone();
                    widths[index] = width;
                    widths[index + 1] = both - width;
                    commands.push(Command::ResizeSplit(widths.iter().map(|width| width / total).collect()));
                }
            }
        }
        self.split_drag = dragged;
    }

    /// Край сайдбара: тянуть — ширина, двойной щелчок — обычная ширина.
    fn width_grip(&mut self, ui: &egui::Ui, sidebar: Rect, full: Rect) {
        let grip = Rect::from_x_y_ranges(sidebar.right() - SIDEBAR_GRIP..=sidebar.right(), sidebar.y_range());
        let response = ui.interact(grip, Id::unique("sidebar-grip"), Sense::click_and_drag());
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if response.double_clicked() {
            self.width = SIDEBAR_WIDTH;
            self.width_changed = true;
            return;
        }
        if response.drag_started() {
            self.width_drag = Some(self.width);
        }
        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                // Страница не уже половины окна.
                let max = (full.width() / 2.0).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
                self.width = (pos.x - full.left() + SIDEBAR_GRIP / 2.0).clamp(SIDEBAR_MIN_WIDTH, max).round();
            }
        }
        if self.width_drag.is_some() && !response.dragged() {
            self.width_drag = None;
            self.width_changed = true;
        }
    }

    fn sidebar_hidden(&self, now: f64) -> f32 {
        self.dock.value(now).min(self.peek.value(now))
    }

    fn is_moving(&self, now: f64) -> bool {
        self.dock.is_moving(now) || self.peek.is_moving(now)
    }

    /// Точка занята интерфейсом (сайдбар, меню egui), а не страницей.
    pub fn covers(&self, ctx: &egui::Context, pos: egui::Pos2) -> bool {
        self.visible.is_some_and(|rect| rect.contains(pos))
            || self.launcher.is_some()
            || self.panel.is_some()
            || self.ask_rect.is_some_and(|rect| rect.contains(pos))
            || self.find_rect.is_some_and(|rect| rect.contains(pos))
            || self.save_rect.is_some_and(|rect| rect.contains(pos))
            || self.fill_rect.is_some_and(|rect| rect.contains(pos))
            || self.page_menu.is_some()
            || self.width_drag.is_some()
            || self.split_drag
            || Popup::is_any_open(ctx)
    }

    /// Наведение на левый край выдвигает свёрнутый сайдбар; уход мыши прячет с задержкой.
    fn track_hover(&mut self, ui: &egui::Ui, left: f32, sidebar_right: f32, now: f64) {
        if !self.collapsed {
            self.peek_hover = false;
            return;
        }
        let pointer = ui.input(|input| input.pointer.hover_pos());
        if !self.peek_hover && pointer.is_some_and(|pos| pos.x <= left + PAGE_MARGIN) {
            self.peek_hover = true;
        }
        if !self.peek_hover {
            return;
        }
        let busy = self.is_editing() || self.drag.is_some() || Popup::is_any_open(ui.ctx());
        if busy || pointer.is_some_and(|pos| pos.x < sidebar_right) {
            self.left_at = None;
            return;
        }
        let left_at = *self.left_at.get_or_insert(now);
        let wait = HOVER_HIDE_DELAY - (now - left_at);
        if wait <= 0.0 {
            self.peek_hover = false;
            self.left_at = None;
        } else {
            ui.ctx().request_repaint_after_secs(wait as f32);
        }
    }

    /// Верхняя строка окна, как у Dia: сайдбар и навигация слева, адрес по центру, кнопки окна
    /// справа. Возвращает, где кнопки и адрес: остальное в ней — заголовок окна.
    fn top_bar(&mut self, ui: &mut egui::Ui, bar: Rect, view: &TabsView, commands: &mut Vec<Command>) -> Vec<Rect> {
        let empty = PageState::default();
        let page = view.active_page().unwrap_or(&empty);
        let mut holes = Vec::new();
        let left = Rect::from_min_max(bar.min + vec2(6.0, 0.0), bar.max);
        let mut row = ui.new_child(UiBuilder::new().max_rect(left).layout(egui::Layout::left_to_right(egui::Align::Center)));
        row.spacing_mut().item_spacing.x = 2.0;
        let (icon, command) = if page.loading { (Icon::Stop, Command::Stop) } else { (Icon::Reload, Command::Reload) };
        for (icon, enabled, command) in [
            (Icon::Sidebar, true, Command::ToggleSidebar),
            (Icon::Back, page.can_go_back, Command::Back),
            (Icon::Forward, page.can_go_forward, Command::Forward),
            (icon, view.active.is_some(), command),
        ] {
            let (clicked, rect) = icon_button(&mut row, icon, enabled);
            holes.push(rect);
            if clicked {
                commands.push(command);
            }
        }
        if self.is_private() {
            // Метка режима; щелчок — выйти из него.
            row.add_space(6.0);
            let text = RichText::new(tr!("Инкогнито", "Incognito")).size(12.0).color(Color32::WHITE);
            let badge = egui::Button::new(text).fill(PRIVATE_ACCENT).corner_radius(9).min_size(vec2(0.0, 20.0));
            let response = row.add(badge).on_hover_text({
                let exit = keys::with_hint(tr!("Выйти из инкогнито", "Exit incognito"), keys::Action::TogglePrivate);
                trf!("{exit}. Приватные вкладки закроются, их данные сотрутся", "{exit}. Private tabs will close and their data will be erased")
            });
            holes.push(response.rect);
            if response.clicked() {
                commands.push(Command::TogglePrivate);
            }
        }
        let nav_right = row.min_rect().right();

        let mut x = bar.right();
        let maximize = if self.maximized { WindowButton::Restore } else { WindowButton::Maximize };
        for (button, command) in [
            (WindowButton::Close, Command::CloseWindow),
            (maximize, Command::ToggleMaximize),
            (WindowButton::Minimize, Command::Minimize),
        ] {
            let rect = Rect::from_min_max(pos2(x - WINDOW_BUTTON_WIDTH, bar.top()), pos2(x, bar.bottom()));
            x = rect.left();
            holes.push(rect);
            if window_button(ui, rect, button) {
                commands.push(command);
            }
        }
        if view.active.is_some() {
            let rect = Rect::from_min_size(pos2(x - 8.0 - SHIELD_WIDTH, bar.center().y - ICON_BUTTON_SIZE / 2.0), vec2(SHIELD_WIDTH, ICON_BUTTON_SIZE));
            x = rect.left();
            holes.push(rect);
            shield_button(ui, rect, &self.shield, commands);
        }
        #[cfg(target_os = "windows")]
        if view.active.is_some() && !self.is_private() && super::platform::ExtensionActions::get().is_some() {
            let label = tr!("Расширения", "Extensions");
            let rect = Rect::from_min_size(
                pos2(x - 102.0, bar.center().y - ICON_BUTTON_SIZE / 2.0),
                vec2(96.0, ICON_BUTTON_SIZE),
            );
            if rect.left() > nav_right + 8.0 {
                x = rect.left();
                holes.push(rect);
                if ui.put(rect, egui::Button::new(label)).clicked() {
                    commands.push(Command::OpenExtensions(rect));
                }
            }
        }

        // Адрес по центру окна, пока помещается между кнопками.
        let room = Rect::from_min_max(pos2(nav_right + 16.0, bar.top()), pos2(x - 16.0, bar.bottom()));
        let width = room.width().min(ADDRESS_MAX_WIDTH);
        if width > 80.0 {
            let center = bar.center().x.clamp(room.left() + width / 2.0, room.right() - width / 2.0);
            let rect = Rect::from_center_size(pos2(center, bar.center().y), vec2(width, BAR_HEIGHT - 6.0));
            holes.push(rect);
            self.address_bar(ui, rect, page, commands);
        }
        holes
    }

    fn sidebar_contents(&mut self, ui: &mut egui::Ui, view: &TabsView, commands: &mut Vec<Command>) {
        let empty = PageState::default();
        let page = view.active_page().unwrap_or(&empty);
        if let Some(error) = &page.error {
            ui.colored_label(Color32::LIGHT_RED, trf!("Не загрузилось: {error}", "Failed to load: {error}"));
            ui.add_space(8.0);
        }
        let ready = match update::status() {
            update::Status::Ready(version) => Some(version),
            _ => None,
        };
        let update_height = if ready.is_some() { TAB_HEIGHT + 4.0 } else { 0.0 };
        let tabs_height = ui.available_height() - TAB_HEIGHT - 4.0 - update_height - if self.dev { DEV_PANEL_HEIGHT } else { 0.0 };
        ScrollArea::vertical()
            .auto_shrink(false)
            // Пустое место под вкладками тащит окно, а не прокрутку.
            .scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR | egui::scroll_area::ScrollSource::MOUSE_WHEEL)
            .max_height(tabs_height.max(0.0))
            .show(ui, |ui| self.tab_list(ui, view, commands));
        ui.add_space(4.0);
        if let Some(version) = ready {
            if update_button(ui, &version) {
                commands.push(Command::InstallUpdate);
            }
            ui.add_space(4.0);
        }
        let (archive, downloads, settings) = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let archive = archive_button(ui, self.panel == Some(Panel::Archive), self.archive_count);
                let strip = ui.available_width() - 2.0 * (TAB_HEIGHT + 4.0);
                self.space_strip(ui, strip.max(0.0), commands);
                let downloads = downloads_button(ui, self.panel == Some(Panel::Downloads), self.downloads_progress);
                (archive, downloads, settings_button(ui, self.panel == Some(Panel::Settings)))
            })
            .inner;
        let toggle = if archive {
            Some(Panel::Archive)
        } else if downloads {
            Some(Panel::Downloads)
        } else if settings {
            Some(Panel::Settings)
        } else {
            None
        };
        if let Some(panel) = toggle {
            self.launcher = None;
            if self.panel == Some(panel) {
                self.panel = None;
                commands.push(Command::FocusPage);
            } else {
                self.panel = Some(panel);
            }
        }
        if self.dev {
            dev_panel(ui, &mut self.tuning);
        }
    }

    /// Панель новой вкладки по центру окна, как в Arc: поле ввода и подсказки под ним —
    /// открыть адрес, искать, перейти на уже открытую вкладку. Стрелки/Tab выбирают, Enter —
    /// выполнить, Esc или клик мимо — закрыть.
    fn launcher(&mut self, ui: &mut egui::Ui, view: &TabsView, history: &History, archive: &Archive, commands: &mut Vec<Command>) {
        let Self { launcher: Some(launcher), icons, .. } = self else {
            return;
        };
        let (prev, next, enter, escape) = ui.input_mut(|input| {
            let prev = input.consume_key(Modifiers::SHIFT, Key::Tab) | input.consume_key(Modifiers::NONE, Key::ArrowUp);
            let next = input.consume_key(Modifiers::NONE, Key::Tab) | input.consume_key(Modifiers::NONE, Key::ArrowDown);
            (prev, next, input.consume_key(Modifiers::NONE, Key::Enter), input.consume_key(Modifiers::NONE, Key::Escape))
        });
        let full = ui.max_rect();
        let width = LAUNCHER_WIDTH.min(full.width() - 32.0);
        let top = full.top() + (full.height() * 0.2).max(BAR_HEIGHT + 16.0);
        let field = Rect::from_min_size(pos2(full.center().x - width / 2.0, top), vec2(width, LAUNCHER_FIELD));
        let mut chosen = None;
        let mut close = escape;

        egui::Area::new(Id::unique("launcher"))
            .order(egui::Order::Foreground)
            .fixed_pos(full.min)
            .constrain(false)
            .show(ui.ctx(), |ui| {
                let backdrop = ui.allocate_rect(full, Sense::click());
                ui.painter().rect_filled(full, 0, Color32::from_black_alpha(70));
                // Высота панели известна после поля ввода: фон рисуем под ним задним числом.
                let shadow = ui.painter().add(Shape::Noop);
                let background = ui.painter().add(Shape::Noop);

                let weak = ui.visuals().weak_text_color();
                paint_icon(ui, pos2(field.left() + 22.0, field.center().y), Icon::Search, weak);
                let text = Rect::from_min_max(pos2(field.left() + 40.0, field.top()), pos2(field.right() - 14.0, field.bottom()));
                let mut row = ui.new_child(UiBuilder::new().max_rect(text).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let response = TextEdit::singleline(&mut launcher.query)
                    .id(Id::unique("launcher-field"))
                    .hint_text(if launcher.beside { tr!("Поиск или адрес — откроется рядом", "Search or address — opens beside") } else { tr!("Поиск или адрес", "Search or address") })
                    .font(FontId::proportional(17.0))
                    .frame(egui::Frame::NONE)
                    // Стрелки и Tab выбирают подсказку, Esc закрывает — фокус они не уводят.
                    .event_filter(egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })
                    .desired_width(text.width())
                    .show(&mut row)
                    .response;
                // The field keeps the keyboard while the launcher is open. A window without Windows
                // focus can't hold egui focus: asking for it there redraws on every frame.
                if !response.has_focus() && ui.input(|input| input.focused) {
                    response.request_focus();
                    ui.ctx().request_repaint();
                }
                if response.changed() {
                    launcher.selected = 0;
                }

                let items = suggestions(&launcher.query, view, history, archive);
                let count = items.len();
                if count > 0 {
                    if next {
                        launcher.selected = (launcher.selected + 1) % count;
                    }
                    if prev {
                        launcher.selected = (launcher.selected + count - 1) % count;
                    }
                    launcher.selected = launcher.selected.min(count - 1);
                }
                if enter && count > 0 {
                    chosen = Some(launcher.selected);
                }

                let rows_top = field.bottom() + 4.0;
                if count > 0 {
                    ui.painter().hline(field.x_range(), field.bottom(), Stroke::new(1.0, Color32::from_gray(56)));
                }
                let moved = ui.input(|input| input.pointer.delta() != Vec2::ZERO);
                for (index, item) in items.iter().enumerate() {
                    let rect = Rect::from_min_size(
                        pos2(field.left() + 6.0, rows_top + index as f32 * LAUNCHER_ROW),
                        vec2(width - 12.0, LAUNCHER_ROW),
                    );
                    let response = ui.interact(rect, Id::unique(("launcher-item", index)), Sense::click());
                    // Мышь выбирает, только когда двигается: иначе спорила бы со стрелками.
                    if response.hovered() && moved {
                        launcher.selected = index;
                    }
                    if response.clicked() {
                        chosen = Some(index);
                    }
                    if index == launcher.selected {
                        ui.painter().rect_filled(rect, 8.0, TAB_ACTIVE);
                    }
                    let glyph = pos2(rect.left() + 16.0, rect.center().y);
                    let strong = ui.visuals().strong_text_color();
                    match item.glyph {
                        Glyph::Icon(icon) => paint_icon(ui, glyph, icon, strong),
                        Glyph::Tab(id) => {
                            let at = Rect::from_center_size(glyph, Vec2::splat(ICON_SIZE));
                            if !view.tabs.iter().find(|tab| tab.id == id).is_some_and(|tab| icons.paint(ui, tab, at, Color32::WHITE)) {
                                let at = Rect::from_center_size(glyph, Vec2::splat(12.0));
                                ui.painter().rect_stroke(at, 3.0, Stroke::new(1.3, weak), egui::StrokeKind::Middle);
                            }
                        }
                    }
                    let detail = ui.painter().layout_no_wrap(item.detail.clone(), FontId::proportional(12.5), weak);
                    let detail_x = rect.right() - 12.0 - detail.size().x;
                    let title_x = rect.left() + 36.0;
                    let title = ui.painter().layout_job(single_line(&item.title, detail_x - 16.0 - title_x, strong));
                    ui.painter().galley(pos2(title_x, rect.center().y - title.size().y / 2.0), title, strong);
                    ui.painter().galley(pos2(detail_x, rect.center().y - detail.size().y / 2.0), detail, weak);
                }

                let height = LAUNCHER_FIELD + if count > 0 { 8.0 + count as f32 * LAUNCHER_ROW } else { 0.0 };
                let panel = Rect::from_min_size(field.min, vec2(width, height));
                let corner = egui::CornerRadius::same(12);
                let blur = egui::Shadow { offset: [0, 8], blur: 32, spread: 0, color: Color32::from_black_alpha(140) };
                ui.painter().set(shadow, blur.as_shape(panel, corner));
                ui.painter().set(
                    background,
                    egui::epaint::RectShape::new(panel, corner, LAUNCHER_FILL, Stroke::new(1.0, Color32::from_gray(62)), egui::StrokeKind::Inside),
                );
                // Клик по пустому месту самой панели — не «мимо».
                if backdrop.clicked() && !backdrop.interact_pointer_pos().is_some_and(|pos| panel.contains(pos)) {
                    close = true;
                }
                if let Some(index) = chosen {
                    // Ctrl+\: выбранное встаёт рядом с активной вкладкой.
                    commands.push(match items[index].command.clone() {
                        Command::Open { url, .. } if launcher.beside => Command::OpenBeside(url),
                        Command::Select(tab) if launcher.beside => Command::SplitWith(tab),
                        command => command,
                    });
                }
            });

        if chosen.is_some() {
            self.launcher = None;
        } else if close {
            self.launcher = None;
            commands.push(Command::FocusPage);
        }
    }

    /// Меню правого клика по странице: ссылка, картинка, выделение, поле ввода, сама страница.
    fn page_menu(&mut self, ui: &mut egui::Ui, view: &TabsView, commands: &mut Vec<Command>) {
        let Some((menu, at)) = self.page_menu.clone() else {
            return;
        };
        let page = view.tabs.iter().find(|tab| tab.id == menu.tab).map(|tab| &tab.page);
        if page.is_none() || ui.input(|input| input.key_pressed(Key::Escape)) {
            self.page_menu = None;
            commands.push(Command::FocusPage);
            return;
        }
        let page = page.unwrap();
        let items = page_menu_items(&menu, page, view.can_split(), self.private);
        let mut chosen = None;
        let area = egui::Area::new(Id::unique("page-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_width(PAGE_MENU_WIDTH);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (index, item) in items.iter().enumerate() {
                        match item {
                            MenuItem::Separator => {
                                ui.separator();
                            }
                            MenuItem::Action { label, enabled, .. } => {
                                let button = egui::Button::new(label.as_str()).frame(false).min_size(vec2(PAGE_MENU_WIDTH, 24.0));
                                if ui.add_enabled(*enabled, button).clicked() {
                                    chosen = Some(index);
                                }
                            }
                        }
                    }
                });
            });
        if let Some(MenuItem::Action { commands: actions, .. }) = chosen.map(|index| &items[index]) {
            self.page_menu = None;
            commands.push(Command::FocusPage);
            commands.extend(actions.iter().cloned());
        } else if area.response.clicked_elsewhere() {
            self.page_menu = None;
            commands.push(Command::FocusPage);
        }
    }

    /// Строка поиска в правом верхнем углу страницы, как в Chrome: поле, счёт, ↑ ↓ ✕. Enter —
    /// следующее, Shift+Enter — предыдущее, Esc — закрыть. Ищет на каждый ввод: Chromium
    /// находит первое совпадение сразу, остальные досчитывает сам, не задерживая ввод.
    fn find_bar(&mut self, ui: &mut egui::Ui, commands: &mut Vec<Command>) -> Option<Rect> {
        const WIDTH: f32 = 330.0;
        const COUNT: f32 = 58.0;
        let page = self.page?;
        let bar = self.find.as_mut()?;
        let id = Id::unique("find-field");
        let focused = ui.ctx().memory(|memory| memory.has_focus(id));
        // Сначала Shift+Enter: Enter без модификаторов совпадает и с ним. Нажатий за кадр бывает
        // несколько — шагаем на каждое.
        let (back, enter, escape) = if focused {
            ui.input_mut(|input| {
                (
                    input.count_and_consume_key(Modifiers::SHIFT, Key::Enter),
                    input.count_and_consume_key(Modifiers::NONE, Key::Enter),
                    input.consume_key(Modifiers::NONE, Key::Escape),
                )
            })
        } else {
            (0, 0, false)
        };
        let width = WIDTH.min(page.width() - 20.0);
        // Левее полосы прокрутки страницы: на ней отметки совпадений.
        let at = pos2(page.right() - width - 24.0, page.top() + 8.0);
        let mut step = None;
        let mut close = escape;
        let area = egui::Area::new(Id::unique("find-bar")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).fill(LAUNCHER_FILL).corner_radius(8).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
                ui.set_width(width - 16.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let buttons = 3.0 * (ICON_BUTTON_SIZE + 2.0);
                    let output = TextEdit::singleline(&mut bar.query)
                        .id(id)
                        .hint_text(tr!("Найти на странице", "Find in page"))
                        .font(FontId::proportional(13.0))
                        .frame(egui::Frame::NONE)
                        // Esc закрывает строку, а не просто снимает фокус (это egui делает до нас).
                        .event_filter(egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: true })
                        .desired_width(ui.available_width() - buttons - COUNT)
                        .show(ui);
                    let response = &output.response;
                    if std::mem::take(&mut bar.release) {
                        response.surrender_focus();
                    }
                    if std::mem::take(&mut bar.focus) {
                        response.request_focus();
                        bar.select_all = true;
                        ui.ctx().request_repaint();
                    }
                    // egui ставит каретку в конец, получив фокус: выделяем после него.
                    if bar.select_all && (response.gained_focus() || focused) {
                        bar.select_all = false;
                        let mut state = output.state.clone();
                        state.cursor.set_char_range(Some(CCursorRange::select_all(&output.galley)));
                        state.store(ui.ctx(), id);
                        ui.ctx().request_repaint();
                    }
                    bar.focused = response.has_focus() || bar.select_all;
                    if response.changed() {
                        if bar.query.is_empty() {
                            bar.result = None;
                        }
                        commands.push(Command::FindText { text: bar.query.clone(), forward: true });
                    }
                    let found = bar.result.filter(|_| !bar.query.is_empty());
                    let (label, color) = match found {
                        Some((_, 0)) => ("0/0".to_owned(), Color32::from_rgb(230, 120, 110)),
                        Some((active, count)) => (format!("{active}/{count}"), ui.visuals().weak_text_color()),
                        None => (String::new(), ui.visuals().weak_text_color()),
                    };
                    ui.add_sized([COUNT, ICON_BUTTON_SIZE], egui::Label::new(RichText::new(label).size(12.0).color(color)));
                    let any = !bar.query.is_empty();
                    if icon_button(ui, Icon::Up, any).0 {
                        step = Some(false);
                    }
                    if icon_button(ui, Icon::Down, any).0 {
                        step = Some(true);
                    }
                    if icon_button(ui, Icon::Stop, true).0 {
                        close = true;
                    }
                });
            });
        });
        let steps = step.into_iter().chain(std::iter::repeat_n(true, enter)).chain(std::iter::repeat_n(false, back));
        for forward in steps.filter(|_| !bar.query.is_empty()) {
            commands.push(Command::FindText { text: bar.query.clone(), forward });
        }
        // Кнопка забрала фокус у поля: печатать дальше.
        bar.focus |= step.is_some();
        if close {
            commands.push(Command::FindClose);
        }
        Some(area.response.rect)
    }

    fn paint_toast(&mut self, ui: &mut egui::Ui) {
        const SHOW: f64 = 1.6;
        let now = ui.input(|input| input.time);
        let Some((text, since)) = &mut self.toast else {
            return;
        };
        if since.is_nan() {
            *since = now;
        }
        let age = now - *since;
        if age > SHOW {
            self.toast = None;
            return;
        }
        let alpha = ((SHOW - age) / 0.3).min(1.0) as f32;
        let full = ui.max_rect();
        let galley = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(13.0), Color32::WHITE.gamma_multiply(alpha));
        let rect = Rect::from_center_size(pos2(full.center().x, full.top() + BAR_HEIGHT + 22.0), galley.size() + vec2(28.0, 14.0));
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("toast")));
        painter.rect_filled(rect, 8.0, LAUNCHER_FILL.gamma_multiply(alpha));
        painter.rect_stroke(rect, 8.0, Stroke::new(1.0, Color32::from_gray(70).gamma_multiply(alpha)), egui::StrokeKind::Inside);
        painter.galley(rect.center() - galley.size() / 2.0, galley, Color32::WHITE);
        ui.ctx().request_repaint();
    }

    /// Архив по центру окна: срок очистки и убранные вкладки, клик — вернуть вкладку.
    fn archive_panel(&mut self, ui: &mut egui::Ui, archive: &Archive, tidy_hours: u32, commands: &mut Vec<Command>) {
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        let mut chosen = None;
        let now = tidy::unix_now();
        let Self { site_icons, missing_icons, .. } = self;
        let outside = center_panel(ui, "archive", |body| {
            body.label(RichText::new(tr!("Архив", "Archive")).size(17.0).strong());
            body.add_space(8.0);
            tidy_choice(body, tidy_hours, commands);
            body.add_space(10.0);
            let y = body.cursor().top();
            body.painter().hline(body.max_rect().x_range(), y, Stroke::new(1.0, Color32::from_gray(56)));
            body.add_space(8.0);
            if archive.tabs.is_empty() {
                body.label(RichText::new(tr!("Пока пусто.", "Nothing here yet.")).weak());
            } else {
                ScrollArea::vertical().auto_shrink([false, true]).show(body, |ui| {
                    for (index, tab) in archive.tabs.iter().enumerate() {
                        if archive_entry(ui, tab, now, site_icons, missing_icons) {
                            chosen = Some(index);
                        }
                    }
                });
            }
        });
        if let Some(index) = chosen {
            let url = archive.tabs[index].url.clone();
            commands.push(Command::Open { url, background: false, opener: None });
            self.panel = None;
        } else if escape || outside {
            self.panel = None;
            commands.push(Command::FocusPage);
        }
    }

    fn extensions_panel(&mut self, ui: &mut egui::Ui, commands: &mut Vec<Command>) {
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        let mut install = false;
        let mut chosen = None;
        let outside = center_panel(ui, "extensions", |body| {
            body.label(RichText::new(tr!("Расширения", "Extensions")).size(17.0).strong());
            body.add_space(8.0);
            if self.extension_store_item.is_some() {
                install = body.button(tr!("Установить из Chrome Web Store", "Install from Chrome Web Store")).clicked();
                body.add_space(8.0);
            }
            if self.extension_items.is_empty() {
                body.label(tr!("Нет активных расширений с кнопками.", "No enabled extensions with toolbar actions."));
            } else {
                ScrollArea::vertical().auto_shrink([false, true]).show(body, |ui| {
                    for (id, name) in &self.extension_items {
                        if ui.button(name).clicked() {
                            chosen = Some(id.clone());
                        }
                    }
                });
            }
        });
        if install || chosen.is_some() || escape || outside || self.is_private() {
            let source = self.extension_source.take();
            let item = self.extension_store_item.take();
            if let Some(((tab, anchor), id)) = source.zip(chosen).filter(|_| !self.is_private()) {
                commands.push(Command::RunExtension { tab, id, anchor });
            } else if let Some(id) = item.filter(|_| install && !self.is_private()) {
                commands.push(Command::InstallExtension(id));
            } else {
                commands.push(Command::FocusPage);
            }
            self.panel = None;
            self.extension_items.clear();
        }
    }

    /// Загрузки по центру окна: куда сохраняются, список (новые сверху) с ходом и действиями.
    /// Сохранённые входы под полем входа страницы (над ним, если внизу нет места). Щелчок —
    /// подставить; строка внизу — панель паролей.
    fn fill_menu(&mut self, ui: &mut egui::Ui, commands: &mut Vec<Command>) -> Option<Rect> {
        const ROW: f32 = 40.0;
        const SHOWN: usize = 5;
        let page = self.page?;
        let menu = self.fill.as_ref()?;
        let field = Rect::from_min_size(page.min + menu.field.min.to_vec2() * page.size(), menu.field.size() * page.size());
        if !page.intersects(field) {
            return None;
        }
        let width = field.width().clamp(240.0, 360.0).min(page.width() - 16.0);
        let height = ROW * menu.items.len().min(SHOWN) as f32 + 44.0;
        let below = field.bottom() + 4.0;
        let y = if below + height > page.bottom() && field.top() - 4.0 - height > page.top() { field.top() - 4.0 - height } else { below };
        let x = field.left().min(page.right() - width - 8.0).max(page.left() + 8.0);
        let mut chosen = None;
        let area = egui::Area::new(Id::unique("password-fill")).order(egui::Order::Foreground).fixed_pos(pos2(x, y)).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).fill(LAUNCHER_FILL).corner_radius(8).inner_margin(6).show(ui, |ui| {
                ui.set_width(width - 12.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                ScrollArea::vertical().max_height(ROW * SHOWN as f32).show(ui, |ui| {
                    for key in &menu.items {
                        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                        if response.hovered() {
                            ui.painter().rect_filled(rect, 6.0, TAB_HOVERED);
                        }
                        login_badge(ui, pos2(rect.left() + 20.0, rect.center().y), key);
                        let name = if key.username.is_empty() { tr!("Без имени", "No name") } else { key.username.as_str() };
                        let text = rect.left() + 42.0;
                        let strong = ui.visuals().strong_text_color();
                        ui.painter().text(pos2(text, rect.top() + 12.0), Align2::LEFT_CENTER, name, FontId::proportional(14.0), strong);
                        let mut detail = "••••••••".to_owned();
                        if key.origin != menu.origin {
                            detail = format!("{detail}  ·  {}", permissions::display(&key.origin));
                        }
                        let weak = ui.visuals().weak_text_color();
                        ui.painter().text(pos2(text, rect.top() + 29.0), Align2::LEFT_CENTER, detail, FontId::proportional(12.0), weak);
                        if response.clicked() {
                            chosen = Some(key.clone());
                        }
                    }
                });
                ui.separator();
                if ui.add(egui::Button::new(RichText::new(tr!("Управлять паролями…", "Manage passwords…")).size(12.5)).frame(false)).clicked() {
                    commands.push(Command::OpenPasswords);
                }
            });
        });
        if let Some(key) = chosen {
            commands.push(Command::FillPassword { tab: menu.tab, key });
        }
        Some(area.response.rect)
    }

    /// Сохранённые пароли: поиск, показать / скопировать (после проверки Windows), удалить;
    /// импорт и экспорт CSV; сайты, где сохранять не предлагаем.
    fn passwords_panel(&mut self, ui: &mut egui::Ui, commands: &mut Vec<Command>) {
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        let now = ui.input(|input| input.time);
        if self.password_delete.as_ref().is_some_and(|(_, since)| now - since > CONFIRM_SECONDS) {
            self.password_delete = None;
        }
        let mut delete = self.password_delete.take();
        let mut filter = std::mem::take(&mut self.password_filter);
        let view = &self.passwords;
        let import_note = &self.import_note;
        let outside = center_panel(ui, "passwords", |body| {
            body.horizontal(|ui| {
                ui.label(RichText::new(tr!("Пароли", "Passwords")).size(17.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !view.entries.is_empty() && ui.button(tr!("Экспорт…", "Export…")).on_hover_text(tr!("В файл CSV — для другого браузера", "To a CSV file, for another browser")).clicked() {
                        commands.push(Command::ExportPasswords);
                    }
                    if ui.button(tr!("Импорт…", "Import…")).on_hover_text(tr!("Из файла CSV другого браузера", "From another browser's CSV file")).clicked() {
                        commands.push(Command::ImportPasswords);
                    }
                });
            });
            note(
                body,
                tr!(
                    "Хранятся только на этом компьютере, зашифрованы Windows для вашей учётной записи. Показать, скопировать и \
                     выгрузить — после Windows Hello или пароля Windows.",
                    "Stored only on this computer, encrypted by Windows for your account. Showing, copying and \
                     exporting require Windows Hello or your Windows password."
                ),
            );
            if let Some((text, file)) = import_note {
                body.add_space(4.0);
                body.label(text);
                if let Some(path) = file {
                    body.horizontal_wrapped(|ui| {
                        note(ui, tr!("В файле CSV пароли не зашифрованы — лучше его удалить.", "Passwords in the CSV file aren't encrypted — better delete it."));
                        if ui.small_button(tr!("Удалить файл", "Delete file")).on_hover_text(path.display().to_string()).clicked() {
                            commands.push(Command::DeleteImportFile(path.clone()));
                        }
                    });
                }
            }
            egui::CollapsingHeader::new(RichText::new(tr!("Как перенести пароли из другого браузера", "How to move passwords from another browser")).size(12.5)).show(body, |ui| {
                for line in [
                    tr!("Chrome: chrome://password-manager/settings → «Экспортировать пароли».", "Chrome: chrome://password-manager/settings → “Export passwords”."),
                    tr!("Edge: edge://settings/passwords → «…» → «Экспорт паролей».", "Edge: edge://settings/passwords → “…” → “Export passwords”."),
                    tr!("Firefox: about:logins → «…» → «Экспорт паролей».", "Firefox: about:logins → “…” → “Export Passwords”."),
                    tr!("Яндекс Браузер, Opera, Brave, Vivaldi, Safari, Bitwarden, KeePass — тоже выгружают CSV.", "Yandex Browser, Opera, Brave, Vivaldi, Safari, Bitwarden and KeePass export CSV too."),
                    tr!("Затем здесь «Импорт…» и выберите файл. Совпадающие входы не дублируются, ваши пароли не заменяются.", "Then click “Import…” here and choose the file. Matching logins aren't duplicated, and your passwords aren't replaced."),
                ] {
                    note(ui, line);
                }
            });
            body.add_space(4.0);
            if view.entries.len() > 6 {
                body.add(TextEdit::singleline(&mut filter).hint_text(tr!("Поиск по сайту или имени", "Search by site or name")).desired_width(f32::INFINITY));
            }
            body.add_space(4.0);
            let y = body.cursor().top();
            body.painter().hline(body.max_rect().x_range(), y, Stroke::new(1.0, Color32::from_gray(56)));
            body.add_space(6.0);
            if view.entries.is_empty() {
                body.label(
                    RichText::new(tr!("Паролей пока нет. Pilot предложит сохранить пароль, когда вы войдёте на сайт, — или импортируйте их.", "No passwords yet. Pilot will offer to save one when you sign in to a site — or import them."))
                        .weak(),
                );
            }
            let needle = filter.trim().to_lowercase();
            let mut entries: Vec<&PasswordEntry> = view
                .entries
                .iter()
                .filter(|entry| {
                    needle.is_empty()
                        || entry.key.origin.to_lowercase().contains(&needle)
                        || entry.key.username.to_lowercase().contains(&needle)
                })
                .collect();
            entries.sort_by(|a, b| {
                let site = |entry: &PasswordEntry| permissions::display(&entry.key.origin).to_owned();
                site(a).cmp(&site(b)).then_with(|| a.key.username.cmp(&b.key.username))
            });
            ScrollArea::vertical().auto_shrink([false, true]).show(body, |ui| {
                for entry in entries {
                    ui.horizontal(|ui| {
                        ui.set_min_height(40.0);
                        let (badge, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                        login_badge(ui, badge.center(), &entry.key);
                        let actions = 250.0;
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - actions).max(80.0));
                            ui.add(egui::Label::new(RichText::new(permissions::display(&entry.key.origin)).strong()).truncate())
                                .on_hover_text(&entry.key.origin);
                            let name = if entry.key.username.is_empty() { tr!("без имени", "no name") } else { entry.key.username.as_str() };
                            let password = entry.revealed.as_deref().unwrap_or("••••••••");
                            ui.add(egui::Label::new(RichText::new(format!("{name} · {password}")).size(12.5).weak()).truncate());
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let asking = delete.as_ref().is_some_and(|(key, _)| *key == entry.key);
                            let settled = delete.as_ref().is_some_and(|(_, since)| now - since > CONFIRM_DELAY);
                            let text = if asking { RichText::new(tr!("Точно?", "Sure?")).color(Color32::from_rgb(240, 130, 120)) } else { RichText::new(tr!("Удалить", "Delete")) };
                            if ui.small_button(text).clicked() {
                                if !asking {
                                    delete = Some((entry.key.clone(), now));
                                } else if settled {
                                    delete = None;
                                    commands.push(Command::DeletePassword(entry.key.clone()));
                                }
                            }
                            if ui.small_button(tr!("Копировать", "Copy")).clicked() {
                                commands.push(Command::CopyPassword(entry.key.clone()));
                            }
                            if entry.revealed.is_some() {
                                if ui.small_button(tr!("Скрыть", "Hide")).clicked() {
                                    commands.push(Command::HidePasswords);
                                }
                            } else if ui.small_button(tr!("Показать", "Show")).clicked() {
                                commands.push(Command::RevealPassword(entry.key.clone()));
                            }
                        });
                    });
                }
                if !view.never.is_empty() {
                    section(ui, tr!("Не предлагать сохранять на сайтах", "Never offer to save on these sites"));
                    for origin in &view.never {
                        ui.horizontal(|ui| {
                            ui.label(permissions::display(origin));
                            if ui.small_button(tr!("Убрать", "Remove")).clicked() {
                                commands.push(Command::ForgetNever(origin.clone()));
                            }
                        });
                    }
                }
                ui.add_space(8.0);
            });
        });
        if delete.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(CONFIRM_SECONDS));
        }
        self.password_delete = delete;
        self.password_filter = filter;
        if escape || outside {
            self.panel = None;
            commands.push(Command::FocusPage);
        }
    }

    fn downloads_panel(&mut self, ui: &mut egui::Ui, list: &downloads::List, commands: &mut Vec<Command>) {
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        let folder = downloads::current_folder();
        let outside = center_panel(ui, "downloads", |body| {
            body.horizontal(|ui| {
                ui.label(RichText::new(tr!("Загрузки", "Downloads")).size(17.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if list.items.iter().any(|item| item.state != DownloadState::Active) && ui.button(tr!("Очистить список", "Clear list")).clicked() {
                        commands.push(Command::ClearDownloads);
                    }
                    if ui.button(tr!("Открыть папку", "Open folder")).clicked() {
                        commands.push(Command::OpenFile(folder.clone()));
                    }
                });
            });
            note(body, &trf!("Сохраняются в {} — сменить в настройках.", "Saved to {} — change it in settings.", folder.display()));
            body.add_space(8.0);
            let y = body.cursor().top();
            body.painter().hline(body.max_rect().x_range(), y, Stroke::new(1.0, Color32::from_gray(56)));
            body.add_space(8.0);
            if list.items.is_empty() {
                body.label(RichText::new(tr!("Пока ничего не загружали.", "Nothing downloaded yet.")).weak());
                return;
            }
            ScrollArea::vertical().auto_shrink([false, true]).show(body, |ui| {
                for item in &list.items {
                    download_row(ui, item, commands);
                }
            });
        });
        if escape || outside {
            self.panel = None;
            commands.push(Command::FocusPage);
        }
    }

    /// Настройки по центру окна: разделы слева, содержимое справа.
    fn settings_panel(&mut self, ui: &mut egui::Ui, settings: &Settings, commands: &mut Vec<Command>) {
        let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        let now = ui.input(|input| input.time);
        if self.confirm.is_some_and(|(_, since)| now - since > CONFIRM_SECONDS) {
            self.confirm = None;
        }
        let mut next = settings.clone();
        self.take_recorded(&mut next);
        let mut page = self.settings_page;
        let outside = center_panel_sized(ui, "settings", SETTINGS_WIDTH, true, |body| {
            body.label(RichText::new(tr!("Настройки", "Settings")).size(17.0).strong());
            body.add_space(6.0);
            let y = body.cursor().top();
            body.painter().hline(body.max_rect().x_range(), y, Stroke::new(1.0, Color32::from_gray(56)));
            body.add_space(8.0);
            let rest = body.available_rect_before_wrap();
            let nav_rect = Rect::from_min_size(rest.min, vec2(SETTINGS_NAV_WIDTH, rest.height()));
            let page_rect = Rect::from_min_max(pos2(nav_rect.right() + 18.0, rest.top()), rest.max);
            body.painter().vline(nav_rect.right() + 8.0, rest.y_range(), Stroke::new(1.0, Color32::from_gray(52)));
            let mut nav = body.new_child(UiBuilder::new().max_rect(nav_rect).layout(egui::Layout::top_down(egui::Align::Min)));
            nav.spacing_mut().item_spacing.y = 2.0;
            for (choice, label) in SettingsPage::ALL {
                if nav_item(&mut nav, page == choice, label.get()) {
                    page = choice;
                }
            }
            let mut content = body.new_child(UiBuilder::new().max_rect(page_rect).layout(egui::Layout::top_down(egui::Align::Min)));
            ScrollArea::vertical().id_salt(("settings-page", page as u8)).auto_shrink([false, false]).show(&mut content, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.set_max_width(page_rect.width() - 12.0);
                match page {
                    SettingsPage::General => general_page(ui, settings, &mut next, commands),
                    SettingsPage::Appearance => appearance_page(ui, &mut next),
                    SettingsPage::Privacy => self.privacy_page(ui, settings, &mut next, now, commands),
                    SettingsPage::Permissions => self.permissions_page(ui, settings, commands),
                    SettingsPage::Passwords => self.passwords_page(ui, &mut next, commands),
                    SettingsPage::Shortcuts => self.shortcuts_page(ui, &mut next),
                    SettingsPage::About => update_section(ui, &mut next, commands),
                }
                ui.add_space(8.0);
            });
            body.allocate_rect(rest, Sense::hover());
        });
        if page != self.settings_page {
            self.settings_page = page;
            self.recording = None;
            self.shortcut_note = None;
            self.confirm = None;
        }
        if self.confirm.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(CONFIRM_SECONDS));
        }
        if next != *settings {
            commands.push(Command::UpdateSettings(Box::new(next)));
        }
        if escape || outside {
            self.panel = None;
            self.confirm = None;
            self.recording = None;
            self.shortcut_note = None;
            commands.push(Command::FocusPage);
        }
    }

    /// Сочетание, нажатое в режиме записи (его ловит `show` раньше горячих клавиш).
    fn take_recorded(&mut self, next: &mut Settings) {
        let Some(pressed) = self.recorded.take() else {
            return;
        };
        let Some(action) = self.recording else {
            return;
        };
        let Some(chord) = pressed else {
            self.recording = None;
            self.shortcut_note = None;
            return;
        };
        let chord = chord.normalized();
        if let Err(why) = chord.check() {
            self.shortcut_note = Some((format!("{} — {}", chord.label(), why.get()), true));
            return;
        }
        self.recording = None;
        self.shortcut_note = keys::assign(&mut next.shortcuts, action, chord).map(|taken| {
            let label = chord.label();
            let old = taken.entry().label.get();
            (trf!("{label} больше не «{old}».", "{label} no longer does “{old}”."), false)
        });
    }

    fn privacy_page(&mut self, ui: &mut egui::Ui, settings: &Settings, next: &mut Settings, now: f64, commands: &mut Vec<Command>) {
        section_first(ui, tr!("Блокировщик рекламы", "Ad blocker"));
        ui.checkbox(&mut next.adblock, tr!("Блокировать рекламу и трекеры", "Block ads and trackers"));
        if settings.adblock_off.is_empty() {
            note(ui, tr!("Выключить на одном сайте — щит справа в верхней строке.", "To turn it off for one site, use the shield at the right of the top bar."));
        } else {
            ui.label(tr!("Выключен на сайтах:", "Off on these sites:"));
            let mut keep = Vec::new();
            for site in &settings.adblock_off {
                ui.horizontal(|ui| {
                    ui.label(site);
                    if !ui.small_button(tr!("Включить", "Turn on")).clicked() {
                        keep.push(site.clone());
                    }
                });
            }
            next.adblock_off = keep;
        }

        section(ui, tr!("Слежка", "Tracking"));
        ui.checkbox(&mut next.block_third_party_cookies, tr!("Блокировать сторонние cookies", "Block third-party cookies"));
        note(ui, tr!("Сайты не узнают вас на других сайтах. Редко ломает вход через чужие окна.", "Sites won't recognize you on other sites. Rarely breaks signing in through another site's window."));
        ui.checkbox(&mut next.do_not_track, tr!("Просить сайты не отслеживать (Do Not Track)", "Ask sites not to track (Do Not Track)"));
        ui.checkbox(&mut next.hide_ip, tr!("Скрывать IP-адрес в звонках (WebRTC)", "Hide IP address in calls (WebRTC)"));
        note(ui, tr!("Сайт не узнает адрес компьютера в обход прокси или VPN. Звонки идут через прокси, без него — запасным путём; если на сайте пропала связь, выключите.", "Sites won't learn the computer's address bypassing a proxy or VPN. Calls go through the proxy, or a fallback route without one; if calls on a site stop working, turn this off."));

        section(ui, tr!("Данные сайтов", "Site data"));
        let mut confirm = self.confirm;
        for (kind, label, warning) in [
            (ClearData::History, tr!("Очистить историю", "Clear history"), tr!("Точно очистить историю?", "Really clear history?")),
            (ClearData::Cache, tr!("Очистить кэш", "Clear cache"), tr!("Точно очистить кэш?", "Really clear the cache?")),
            (ClearData::Cookies, tr!("Удалить cookies и данные сайтов", "Delete cookies and site data"), tr!("Выйти со всех сайтов и удалить данные?", "Sign out of all sites and delete their data?")),
        ] {
            let asking = confirm.is_some_and(|(asked, _)| asked == kind);
            // Второе нажатие двойного щелчка — ещё не согласие.
            let settled = confirm.is_some_and(|(_, since)| now - since > CONFIRM_DELAY);
            let text = if asking { RichText::new(warning).color(WARNING) } else { RichText::new(label) };
            if ui.button(text).clicked() {
                if asking && !settled {
                } else if asking {
                    confirm = None;
                    commands.push(Command::ClearData(kind));
                } else {
                    confirm = Some((kind, now));
                }
            }
        }
        self.confirm = confirm;
        ui.add_space(6.0);
        if ui.button(tr!("Экспортировать cookies…", "Export cookies…")).clicked() {
            commands.push(Command::ExportCookies(None));
        }
        note(ui, tr!("Все сайты, файл cookies.txt — для yt-dlp, curl и других программ. В нём ваши входы на сайты: не отдавайте его никому. Cookies одного сайта — в меню его вкладки.", "All sites, as a cookies.txt file for yt-dlp, curl and other programs. It holds your site logins: don't give it to anyone. Cookies of one site are in its tab menu."));
    }

    fn permissions_page(&mut self, ui: &mut egui::Ui, settings: &Settings, commands: &mut Vec<Command>) {
        section_first(ui, tr!("Разрешения сайтов", "Site permissions"));
        note(ui, tr!("Разрешения открытого сайта — значок слева в строке адреса.", "Permissions of the open site are behind the icon at the left of the address bar."));
        if settings.site_permissions.is_empty() {
            note(ui, tr!("Сайты ещё не спрашивали камеру, местоположение и прочее.", "No site has asked for the camera, location or anything else yet."));
            return;
        }
        ui.add_space(4.0);
        ui.add(TextEdit::singleline(&mut self.permission_filter).hint_text(tr!("Найти сайт", "Find a site")).desired_width(240.0));
        let query = self.permission_filter.trim().to_lowercase();
        let shown: Vec<_> = settings
            .site_permissions
            .iter()
            .filter(|(origin, _)| query.is_empty() || origin.to_lowercase().contains(&query))
            .collect();
        if shown.is_empty() {
            note(ui, tr!("Таких сайтов нет.", "No such sites."));
        }
        for (origin, kinds) in shown {
            saved_site_permissions(ui, origin, kinds, commands);
        }
    }

    fn passwords_page(&mut self, ui: &mut egui::Ui, next: &mut Settings, commands: &mut Vec<Command>) {
        section_first(ui, tr!("Пароли", "Passwords"));
        ui.checkbox(&mut next.save_passwords, tr!("Предлагать сохранять пароли", "Offer to save passwords"));
        ui.horizontal_wrapped(|ui| {
            if ui.button(trf!("Сохранённые пароли ({})…", "Saved passwords ({})…", self.passwords.entries.len())).clicked() {
                commands.push(Command::OpenPasswords);
            }
            if ui.button(tr!("Импорт из другого браузера…", "Import from another browser…")).clicked() {
                commands.push(Command::ImportPasswords);
            }
        });
        note(ui, tr!("Подставить сохранённый — щёлкните по полю входа на сайте и выберите вход в подсказке.", "To fill in a saved one, click the sign-in field on the site and pick the login in the suggestion."));
    }

    /// Горячие клавиши: все действия по группам, у каждого — свои сочетания, «+» — записать новое.
    fn shortcuts_page(&mut self, ui: &mut egui::Ui, next: &mut Settings) {
        note(ui, tr!("«+» — записать сочетание: нажмите его, Esc — отмена. Щелчок по сочетанию убирает его. Занятое другим действием сочетание перейдёт к новому.", "“+” records a combination: press it, or Esc to cancel. Click a combination to remove it. A combination taken by another action moves to the new one."));
        if let Some((text, warning)) = &self.shortcut_note {
            let color = if *warning { WARNING } else { ui.visuals().strong_text_color() };
            ui.label(RichText::new(text).color(color));
        }
        for (group, title) in keys::Group::ALL {
            section(ui, title.get());
            for entry in keys::ENTRIES.iter().filter(|entry| entry.group == group) {
                self.shortcut_row(ui, entry, next);
            }
            let fixed = match group {
                keys::Group::Tabs => &keys::FIXED[..2],
                keys::Group::Spaces => &keys::FIXED[2..],
                _ => &[],
            };
            for (label, chords) in fixed {
                shortcut_label_row(ui, label.get(), |ui| {
                    ui.label(RichText::new(*chords).color(ui.visuals().weak_text_color()));
                });
            }
        }
        ui.add_space(10.0);
        if !next.shortcuts.is_empty() && ui.button(tr!("Вернуть все по умолчанию", "Reset all to defaults")).clicked() {
            next.shortcuts.clear();
            self.recording = None;
            self.shortcut_note = None;
        }
    }

    fn shortcut_row(&mut self, ui: &mut egui::Ui, entry: &keys::Entry, next: &mut Settings) {
        let action = entry.action;
        let recording = self.recording == Some(action);
        shortcut_label_row(ui, entry.label.get(), |ui| {
            for chord in keys::chords(&next.shortcuts, action) {
                let chip = egui::Button::new(RichText::new(chord.label()).size(12.5)).corner_radius(5).min_size(vec2(0.0, 22.0));
                if ui.add(chip).on_hover_text(tr!("Убрать", "Remove")).clicked() {
                    keys::unassign(&mut next.shortcuts, action, chord);
                    self.shortcut_note = None;
                }
            }
            if recording {
                let text = RichText::new(tr!("Нажмите сочетание…", "Press a combination…")).color(Color32::from_rgb(120, 190, 255));
                ui.label(text);
                if ui.small_button(tr!("Отмена", "Cancel")).clicked() {
                    self.recording = None;
                    self.shortcut_note = None;
                }
            } else if ui.add(egui::Button::new("+").min_size(vec2(22.0, 22.0)).corner_radius(5)).on_hover_text(tr!("Добавить сочетание", "Add a combination")).clicked() {
                self.recording = Some(action);
                self.shortcut_note = None;
            }
            if !keys::is_default(&next.shortcuts, action) {
                let reset = egui::Button::new(RichText::new("↺").size(17.0)).frame(false);
                if ui.add(reset).on_hover_text(tr!("Как по умолчанию", "Back to default")).clicked() {
                    keys::reset(&mut next.shortcuts, action);
                    self.shortcut_note = None;
                }
            }
        });
    }

    /// Адрес в строке: сайт и название страницы, клик — ввод адреса или поиска.
    fn address_bar(&mut self, ui: &mut egui::Ui, rect: Rect, page: &PageState, commands: &mut Vec<Command>) {
        let id = Id::unique("address");
        if !self.editing && self.address != page.url {
            self.address = page.url.clone();
        }
        if !(self.editing || self.focus_requested) {
            let response = ui.interact(rect, Id::unique("address-pill"), Sense::click());
            let site_button = (self.site.info.security != Security::None)
                .then(|| Rect::from_min_size(pos2(rect.left() + 3.0, rect.top() + 2.0), vec2(SITE_BUTTON_WIDTH, rect.height() - 4.0)));
            let site_hovered = site_button.is_some_and(|button| ui.rect_contains_pointer(button));
            let fill = if response.hovered() && !site_hovered { TAB_HOVERED } else { Color32::from_gray(38) };
            ui.painter().rect_filled(rect, 6.0, fill);
            if let Some(button) = site_button {
                site_button_ui(ui, button, &self.site, commands);
            }
            let visuals = ui.visuals();
            let mut job = LayoutJob::default();
            let font = FontId::proportional(13.0);
            let (site, title) = address_parts(page);
            if site.is_empty() {
                job.append(tr!("Поиск или адрес", "Search or address"), 0.0, TextFormat::simple(font.clone(), visuals.weak_text_color()));
            } else {
                job.append(&site, 0.0, TextFormat::simple(font.clone(), visuals.strong_text_color()));
                if !title.is_empty() {
                    job.append(&format!("  ·  {title}"), 0.0, TextFormat::simple(font, visuals.weak_text_color()));
                }
            }
            // Поля с обеих сторон под значок сайта: текст остаётся по центру.
            job.wrap = TextWrapping::truncate_at_width(rect.width() - 24.0 - 2.0 * SITE_BUTTON_WIDTH);
            job.halign = egui::Align::Center;
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(pos2(rect.center().x, rect.center().y - galley.size().y / 2.0), galley, Color32::WHITE);
            if response.clicked() && !site_hovered {
                self.focus_requested = true;
                ui.ctx().request_repaint();
            }
            return;
        }

        let mut field = ui.new_child(UiBuilder::new().max_rect(rect));
        let output = TextEdit::singleline(&mut self.address)
            .id(id)
            .hint_text(tr!("Поиск или адрес", "Search or address"))
            .font(FontId::proportional(13.0))
            .desired_width(rect.width())
            .margin(egui::Margin::symmetric(10, 3))
            .show(&mut field);

        let response = &output.response;
        if std::mem::take(&mut self.release_requested) {
            response.surrender_focus();
        }
        self.editing = response.has_focus();

        if std::mem::take(&mut self.focus_requested) {
            response.request_focus();
            // Фокус появится в следующем кадре: поле должно в нём остаться, а не смениться адресом.
            self.editing = true;
            ui.ctx().request_repaint();
        }
        if response.gained_focus() {
            let mut state = output.state.clone();
            state
                .cursor
                .set_char_range(Some(CCursorRange::select_all(&output.galley)));
            state.store(ui.ctx(), id);
            ui.ctx().request_repaint();
        }
        if response.lost_focus() {
            ui.ctx().request_repaint();
            let entered = ui.input(|input| input.key_pressed(Key::Enter));
            if let Some(url) = resolve_input(&self.address).filter(|_| entered) {
                commands.push(Command::Go(url));
            }
        }
    }

    /// Сверху избранное плитками, под ним закреплённые, под чертой — «Новая вкладка» и обычные.
    /// Перетаскивание между разделами переносит вкладку в раздел.
    fn tab_list(&mut self, ui: &mut egui::Ui, view: &TabsView, commands: &mut Vec<Command>) {
        ui.spacing_mut().item_spacing.y = 2.0;
        if self.drag.is_some_and(|id| !view.tabs.iter().any(|tab| tab.id == id)) {
            self.drag = None;
        }
        let dragging = self.drag.is_some();
        let favorites: Vec<&TabInfo> = view.tabs.iter().filter(|tab| tab.favorite).collect();
        let tiles = if favorites.is_empty() {
            if dragging {
                drop_zone(ui, TILE_HEIGHT, tr!("Сюда — в избранное", "Drop here to add to favorites"));
                ui.add_space(8.0);
            }
            Vec::new()
        } else {
            let tiles = self.favorites_grid(ui, &favorites, view.active, commands);
            ui.add_space(8.0);
            tiles
        };
        let favorites_end = ui.cursor().top();
        // Избранное общее; ниже — вкладки пространства, при смене пространства они въезжают сбоку.
        let (shift, alpha) = match self.space_switch {
            Some((start, side)) => {
                let progress = ((ui.input(|input| input.time) - start) / SPACE_SWITCH_SECONDS).clamp(0.0, 1.0) as f32;
                if progress >= 1.0 {
                    self.space_switch = None;
                }
                ui.ctx().request_repaint();
                let eased = emath::easing::cubic_out(progress);
                (side * SPACE_SLIDE * (1.0 - eased), eased)
            }
            None => (0.0, 1.0),
        };
        let area = ui.available_rect_before_wrap().translate(vec2(shift, 0.0));
        let (pinned, divider, rows) = ui
            .scope_builder(UiBuilder::new().max_rect(area).layout(*ui.layout()), |ui| {
                ui.multiply_opacity(alpha);
                if (view.spaces.len() > 1 || self.renaming.is_some()) && !self.is_private() {
                    if let Some(space) = view.current_space().cloned() {
                        self.space_header(ui, &space, commands);
                        ui.add_space(2.0);
                    }
                }
                let pinned: Vec<Rect> = view
                    .tabs
                    .iter()
                    .filter(|tab| tab.pinned && !tab.favorite && view.shows(tab))
                    .filter_map(|tab| self.list_row(ui, tab, view, commands))
                    .collect();
                if pinned.is_empty() && dragging {
                    drop_zone(ui, TAB_HEIGHT, tr!("Сюда — закрепить", "Drop here to pin"));
                }
                let divider = (!pinned.is_empty() || dragging).then(|| {
                    ui.add_space(4.0);
                    let y = ui.cursor().top();
                    let x = ui.max_rect().x_range();
                    ui.painter()
                        .hline(x.shrink(4.0), y, Stroke::new(1.0, Color32::from_gray(52)));
                    ui.add_space(6.0);
                    y
                });
                // Новые вкладки встают сверху обычных — кнопка там же.
                if new_tab_row(ui, self.launcher.is_some()) {
                    commands.push(Command::NewTab);
                }
                ui.add_space(4.0);
                let rows: Vec<Rect> = view
                    .tabs
                    .iter()
                    .filter(|tab| !tab.pinned && view.shows(tab))
                    .filter_map(|tab| self.list_row(ui, tab, view, commands))
                    .collect();
                (pinned, divider, rows)
            })
            .inner;
        if let Some(divider) = divider {
            self.drop_target(ui, &tiles, favorites_end, &pinned, divider, &rows, commands);
        }
    }

    /// Ряды плиток — как их сложил пользователь (`engine::favorite_rows`); ряд делится поровну.
    fn favorites_grid(
        &mut self,
        ui: &mut egui::Ui,
        tabs: &[&TabInfo],
        active: Option<TabId>,
        commands: &mut Vec<Command>,
    ) -> Vec<Vec<(TabId, Rect)>> {
        let mut rows: Vec<Vec<&TabInfo>> = Vec::new();
        for &tab in tabs {
            match rows.last_mut() {
                Some(row) if !tab.row_start => row.push(tab),
                _ => rows.push(vec![tab]),
            }
        }
        let width = ui.available_width();
        let height = rows.len() as f32 * (TILE_HEIGHT + TILE_GAP) - TILE_GAP;
        let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        rows.iter()
            .enumerate()
            .map(|(r, row)| {
                let tile_width = (width - TILE_GAP * (row.len() - 1) as f32) / row.len() as f32;
                row.iter()
                    .enumerate()
                    .map(|(i, tab)| {
                        let min = area.min + vec2(i as f32 * (tile_width + TILE_GAP), r as f32 * (TILE_HEIGHT + TILE_GAP));
                        let rect = Rect::from_min_size(min, vec2(tile_width, TILE_HEIGHT));
                        self.favorite_tile(ui, rect, tab, active == Some(tab.id), commands);
                        (tab.id, rect)
                    })
                    .collect()
            })
            .collect()
    }

    fn favorite_tile(&mut self, ui: &mut egui::Ui, rect: Rect, tab: &TabInfo, active: bool, commands: &mut Vec<Command>) {
        let response = ui.interact(rect, Id::unique(("favorite-tile", tab.id)), Sense::click_and_drag());
        if response.drag_started() {
            self.drag = Some(tab.id);
        }
        let hovered = response.hovered() || self.drag == Some(tab.id);
        let fill = if active {
            TILE_ACTIVE
        } else if hovered {
            TILE_HOVERED
        } else {
            TILE_FILL
        };
        ui.painter().rect_filled(rect, 10.0, fill);

        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(TILE_ICON));
        // Выгруженная — приглушённо: выбор её разбудит.
        let tint = if tab.sleeping { Color32::WHITE.gamma_multiply(0.55) } else { Color32::WHITE };
        if tab.page.loading {
            loading_mark(ui, icon_rect);
        } else if !self.icons.paint(ui, tab, icon_rect, tint) {
            let (site, _) = address_parts(&tab.page);
            let letter: String = site.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            let color = ui.visuals().text_color().gamma_multiply(if tab.sleeping { 0.55 } else { 1.0 });
            ui.painter().circle_stroke(icon_rect.center(), TILE_ICON / 2.0, Stroke::new(1.2, color));
            ui.painter()
                .text(icon_rect.center(), Align2::CENTER_CENTER, letter, FontId::proportional(12.0), color);
        }

        if tab.sound {
            paint_speaker(ui, rect.right_top() + vec2(-12.0, 11.0), 0.8, ui.visuals().text_color());
        }

        let response = if self.drag.is_none() { response.on_hover_text(tab_title(&tab.page)) } else { response };
        tab_menu(&response, tab, &[], SplitMenu::default(), commands);
        // Колесо по открытой избранной — выгрузить на её адрес, по выгруженной — убрать из избранного.
        if response.middle_clicked() && !tab.sleeping {
            commands.push(Command::Close(Some(tab.id)));
        } else if response.middle_clicked() {
            commands.push(Command::Place(tab.id, Section::Normal));
        } else if response.clicked() {
            commands.push(Command::Select(tab.id));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn drop_target(
        &mut self,
        ui: &egui::Ui,
        tiles: &[Vec<(TabId, Rect)>],
        favorites_end: f32,
        pinned: &[Rect],
        divider: f32,
        rows: &[Rect],
        commands: &mut Vec<Command>,
    ) {
        let (Some(id), Some(pointer)) = (self.drag, ui.ctx().pointer_latest_pos()) else {
            return;
        };
        let accent = Stroke::new(2.0, ui.visuals().selection.stroke.color);
        if pointer.y < favorites_end {
            let (rows, line) = favorite_drop(tiles, id, pointer, ui.max_rect().x_range(), favorites_end);
            match line {
                DropLine::Across(x, y) => ui.painter().hline(x, y, accent),
                DropLine::Between(x, y) => ui.painter().vline(x, y, accent),
            };
            if ui.input(|input| input.pointer.any_released()) {
                self.drag = None;
                commands.push(Command::Arrange { id, rows });
            }
            return;
        }
        let (section, index) = if pointer.y < divider {
            (Section::Pinned, row_drop(ui, pinned, pointer, divider - TAB_HEIGHT / 2.0 - 4.0, accent))
        } else {
            (Section::Normal, row_drop(ui, rows, pointer, divider + 6.0 + TAB_HEIGHT + 3.0, accent))
        };
        if ui.input(|input| input.pointer.any_released()) {
            self.drag = None;
            commands.push(Command::Move { id, section, index });
        }
    }

    /// Строка списка: вкладка или всё её разделение одной строкой (у первой его вкладки; у
    /// остальных — `None`).
    fn list_row(&mut self, ui: &mut egui::Ui, tab: &TabInfo, view: &TabsView, commands: &mut Vec<Command>) -> Option<Rect> {
        let split = view.split_of(tab.id);
        if split.is_some_and(|split| split[0] != tab.id) {
            return None;
        }
        // A long list (thousands of tabs) costs every redraw of every window: a row far outside
        // the visible part only takes its place (same auto id as a real row), unless it is dragged.
        let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), TAB_HEIGHT));
        let dragged = self.drag.is_some_and(|id| split.map_or(id == tab.id, |split| split.contains(&id)));
        if !dragged && !ui.is_rect_visible(rect.expand2(vec2(0.0, TAB_HEIGHT * 2.0))) {
            return Some(ui.allocate_space(rect.size()).1);
        }
        match split {
            Some(split) if split[0] != tab.id => None,
            Some(split) => {
                let tabs: Vec<&TabInfo> = split.iter().filter_map(|id| view.tabs.iter().find(|tab| tab.id == *id)).collect();
                Some(self.split_row(ui, &tabs, view, commands))
            }
            None => Some(self.tab_row(ui, tab, view.active == Some(tab.id), SplitMenu::of(view, tab), commands)),
        }
    }

    /// Строка разделения: одна на все его вкладки, поделена на части — значок и название каждой.
    /// Щелчок по части — её панель, колесо или крестик — закрыть её; тянут — всю строку.
    fn split_row(&mut self, ui: &mut egui::Ui, tabs: &[&TabInfo], view: &TabsView, commands: &mut Vec<Command>) -> Rect {
        const GAP: f32 = 2.0;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::hover());
        ui.painter().rect_filled(rect, 8.0, Color32::from_gray(38));
        let width = (rect.width() - GAP * (tabs.len() - 1) as f32) / tabs.len() as f32;
        for (index, tab) in tabs.iter().enumerate() {
            let part = Rect::from_min_size(pos2(rect.left() + index as f32 * (width + GAP), rect.top()), vec2(width, rect.height()));
            let response = ui.interact(part, Id::unique(("split-part", tab.id)), Sense::click_and_drag());
            if response.drag_started() {
                self.drag = Some(tab.id);
            }
            let active = view.active == Some(tab.id);
            let hovered = ui.rect_contains_pointer(part) || self.drag == Some(tab.id);
            if active || hovered {
                ui.painter().rect_filled(part, 8.0, if active { TAB_ACTIVE } else { Color32::from_gray(48) });
            }
            let icon_rect = Rect::from_center_size(pos2(part.left() + 8.0 + ICON_SIZE / 2.0, part.center().y), Vec2::splat(ICON_SIZE));
            if tab.page.loading {
                loading_mark(ui, icon_rect);
            } else if !self.icons.paint(ui, tab, icon_rect, Color32::WHITE) {
                ui.painter().circle_stroke(icon_rect.center(), ICON_SIZE / 2.0 - 1.5, Stroke::new(1.2, DISABLED));
            }
            // Узкой части хватает значка.
            let show_close = hovered && self.drag.is_none() && width >= 96.0;
            let close_rect = Rect::from_center_size(pos2(part.right() - 12.0, part.center().y), Vec2::splat(18.0));
            let text_left = icon_rect.right() + 6.0;
            let mut text_right = if show_close { close_rect.left() - 2.0 } else { part.right() - 6.0 };
            let visuals = ui.visuals();
            let color = if active { visuals.strong_text_color() } else { visuals.text_color() };
            if tab.sound && text_right - text_left > 20.0 {
                text_right -= 16.0;
                paint_speaker(ui, pos2(text_right + 9.0, part.center().y), 1.0, color);
            }
            if text_right - text_left > 14.0 {
                let galley = ui.painter().layout_job(single_line(tab_title(&tab.page), text_right - text_left, color));
                ui.painter().galley(pos2(text_left, part.center().y - galley.size().y / 2.0), galley, color);
            }
            let mut close = response.middle_clicked();
            if show_close {
                let button = ui.interact(close_rect, Id::unique(("close-part", tab.id)), Sense::click());
                if button.hovered() {
                    ui.painter().rect_filled(close_rect, 5.0, Color32::from_gray(70));
                }
                paint_cross(ui, close_rect.center(), 3.5, Stroke::new(1.3, visuals.text_color()));
                close |= button.clicked();
            }
            let response = if self.drag.is_none() { response.on_hover_text(tab_title(&tab.page)) } else { response };
            let spaces = if tab.private { &[][..] } else { &self.spaces[..] };
            tab_menu(&response, tab, spaces, SplitMenu::of(view, tab), commands);
            if close && tab.pinned && tab.sleeping {
                // Выгруженной закреплённой закрывать нечего: уходит из разделения.
                commands.push(Command::Unsplit(Some(tab.id)));
            } else if close {
                commands.push(Command::Close(Some(tab.id)));
            } else if response.clicked() {
                commands.push(Command::Select(tab.id));
            }
        }
        rect
    }

    fn tab_row(&mut self, ui: &mut egui::Ui, tab: &TabInfo, active: bool, split: SplitMenu, commands: &mut Vec<Command>) -> Rect {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::click_and_drag());
        if response.drag_started() {
            self.drag = Some(tab.id);
        }
        let hovered = ui.rect_contains_pointer(rect) || self.drag == Some(tab.id);
        // Спящей закреплённой нечего закрывать: она и так выгружена.
        let show_close = (active || hovered) && !(tab.pinned && tab.sleeping) && self.drag.is_none();
        let close_rect = Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(22.0));
        // За краем списка строка нужна для прокрутки и перетаскивания, но не для отрисовки.
        if ui.is_rect_visible(rect) {
            let fill = if active {
                TAB_ACTIVE
            } else if hovered {
                TAB_HOVERED
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, 8.0, fill);

            let icon_rect = Rect::from_center_size(
                pos2(rect.left() + 10.0 + ICON_SIZE / 2.0, rect.center().y),
                Vec2::splat(ICON_SIZE),
            );
            if tab.page.loading {
                loading_mark(ui, icon_rect);
            } else if !self.icons.paint(ui, tab, icon_rect, Color32::WHITE) {
                ui.painter()
                    .circle_stroke(icon_rect.center(), ICON_SIZE / 2.0 - 1.5, Stroke::new(1.2, DISABLED));
            }

            let text_left = icon_rect.right() + 10.0;
            let mut text_right = if show_close { close_rect.left() - 4.0 } else { rect.right() - 10.0 };
            let visuals = ui.visuals();
            let color = if active { visuals.strong_text_color() } else { visuals.text_color() };
            if tab.sound {
                // Звук — значком справа от названия, перед крестиком.
                text_right -= 16.0;
                paint_speaker(ui, pos2(text_right + 9.0, rect.center().y), 1.0, color);
            }
            let galley = ui.painter().layout_job(single_line(tab_title(&tab.page), text_right - text_left, color));
            let text_pos = pos2(text_left, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(text_pos, galley, color);
        }

        // Колесо по обычной — закрыть; по открытой закреплённой — выгрузить на её адрес, по выгруженной — открепить.
        let middle = response.middle_clicked();
        let mut close = middle && !(tab.pinned && tab.sleeping);
        if show_close {
            let button = ui.interact(close_rect, Id::unique(("close-tab", tab.id)), Sense::click());
            if button.hovered() {
                ui.painter().rect_filled(close_rect, 6.0, Color32::from_gray(70));
            }
            let stroke = Stroke::new(1.4, ui.visuals().text_color());
            if tab.pinned {
                // Минус: закреплённая выгружается, а не исчезает.
                let c = close_rect.center();
                ui.painter().line_segment([c - vec2(4.0, 0.0), c + vec2(4.0, 0.0)], stroke);
            } else {
                paint_cross(ui, close_rect.center(), 4.0, stroke);
            }
            close |= button.clicked();
        }
        let spaces = if tab.private { &[][..] } else { &self.spaces[..] };
        tab_menu(&response, tab, spaces, split, commands);
        if middle && tab.pinned && tab.sleeping {
            commands.push(Command::Place(tab.id, Section::Normal));
        } else if close {
            commands.push(Command::Close(Some(tab.id)));
        } else if response.clicked() {
            commands.push(Command::Select(tab.id));
        }
        rect
    }

    /// Имя текущего пространства над его вкладками; щелчок — меню пространства.
    fn space_header(&mut self, ui: &mut egui::Ui, space: &Space, commands: &mut Vec<Command>) {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), SPACE_HEADER_HEIGHT), Sense::click());
        if response.hovered() && self.renaming.is_none() {
            ui.painter().rect_filled(rect, 8.0, TAB_HOVERED);
        }
        let dot = pos2(rect.left() + 10.0 + ICON_SIZE / 2.0, rect.center().y);
        ui.painter().circle_filled(dot, 4.5, space_color(space.color));
        let text_left = dot.x + ICON_SIZE / 2.0 + 10.0;
        if let Some((_, name, focus)) = self.renaming.as_mut().filter(|(id, ..)| *id == space.id) {
            let field = Rect::from_min_max(pos2(text_left - 6.0, rect.top() + 2.0), pos2(rect.right() - 4.0, rect.bottom() - 2.0));
            let id = Id::unique(("space-name", space.id));
            let output = ui
                .scope_builder(UiBuilder::new().max_rect(field), |ui| {
                    TextEdit::singleline(name)
                        .id(id)
                        .font(FontId::proportional(13.0))
                        .desired_width(field.width())
                        .margin(egui::Margin::symmetric(5, 2))
                        .show(ui)
                })
                .inner;
            if std::mem::take(focus) {
                output.response.request_focus();
                let mut state = output.state.clone();
                state.cursor.set_char_range(Some(CCursorRange::select_all(&output.galley)));
                state.store(ui.ctx(), id);
            }
            let cancel = ui.input(|input| input.key_pressed(Key::Escape));
            if cancel || output.response.lost_focus() {
                let name = name.trim().to_owned();
                if !cancel && !name.is_empty() && name != space.name {
                    commands.push(Command::RenameSpace(space.id, name));
                }
                self.renaming = None;
                commands.push(Command::FocusPage);
            }
            return;
        }
        let color = ui.visuals().weak_text_color();
        let galley = ui.painter().layout_job(single_line(&space.name, rect.right() - 30.0 - text_left, color));
        ui.painter().galley(pos2(text_left, rect.center().y - galley.size().y / 2.0), galley, color);
        // Three dots on the right show that the header opens the space menu.
        let dots = if response.hovered() { ui.visuals().text_color() } else { color.gamma_multiply(0.6) };
        for step in -1..=1 {
            ui.painter().circle_filled(pos2(rect.right() - 16.0 + step as f32 * 5.0, rect.center().y), 1.6, dots);
        }
        let response = response.on_hover_text(tr!("Меню пространства: имя, цвет, удаление", "Space menu: name, color, delete"));
        // Закрывается щелчком мимо: удаление ждёт второго нажатия, цвет виден сразу.
        Popup::menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(MENU_WIDTH)
            .show(|ui| self.space_menu(ui, space, commands));
    }

    /// Внизу сайдбара: точка на пространство (текущее крупнее), «+» — новое. Alt+1…9 — по номеру.
    fn space_strip(&mut self, ui: &mut egui::Ui, width: f32, commands: &mut Vec<Command>) {
        let (strip, _) = ui.allocate_exact_size(vec2(width, TAB_HEIGHT), Sense::hover());
        if self.is_private() {
            return;
        }
        let spaces = self.spaces.clone();
        let single_space = spaces.len() == 1;
        let plus = TAB_HEIGHT - 8.0;
        let step = SPACE_DOT_WIDTH.min((width - plus) / spaces.len().max(1) as f32);
        let total = step * spaces.len() as f32 + plus;
        let mut x = strip.center().x - total / 2.0;
        for (index, space) in spaces.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(x, strip.top()), vec2(step, TAB_HEIGHT));
            x += step;
            let response = ui.interact(rect, Id::unique(("space-dot", space.id)), Sense::click());
            let current = space.id == self.space;
            let radius = if current { 5.0 } else if response.hovered() { 4.0 } else { 3.0 };
            let color = space_color(space.color);
            ui.painter().circle_filled(rect.center(), radius, if current || response.hovered() { color } else { color.gamma_multiply(0.7) });
            if current {
                ui.painter().circle_stroke(rect.center(), radius + 2.5, Stroke::new(1.0, color.gamma_multiply(0.6)));
            }
            let popup = if single_space {
                let response = response.on_hover_text(tr!("Настройки пространства", "Space settings"));
                Popup::menu(&response)
            } else {
                let key = match index {
                    0..8 => format!(" · Alt+{}", index + 1),
                    _ if index + 1 == spaces.len() => " · Alt+9".to_owned(),
                    _ => String::new(),
                };
                let response = response.on_hover_text(format!(
                    "{}{key}\n{}",
                    space.name,
                    tr!("Правый щелчок — меню (переименовать, удалить)", "Right-click for the menu (rename, delete)"),
                ));
                if response.clicked() {
                    commands.push(Command::SelectSpace(space.id));
                }
                Popup::context_menu(&response)
            };
            popup
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .width(MENU_WIDTH)
                .show(|ui| self.space_menu(ui, space, commands));
        }
        let rect = Rect::from_min_size(pos2(x + 4.0, strip.center().y - plus / 2.0), Vec2::splat(plus));
        let response = ui.interact(rect, Id::unique("new-space"), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 6.0, TAB_HOVERED);
        }
        let stroke = Stroke::new(1.3, ui.visuals().weak_text_color());
        let c = rect.center();
        ui.painter().line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], stroke);
        ui.painter().line_segment([c - vec2(0.0, 5.0), c + vec2(0.0, 5.0)], stroke);
        if response.on_hover_text(tr!("Новое пространство", "New space")).clicked() {
            commands.push(Command::NewSpace);
        }
    }

    /// Меню пространства: имя, цвет, удаление (второе нажатие; вкладки — в архив).
    fn space_menu(&mut self, ui: &mut egui::Ui, space: &Space, commands: &mut Vec<Command>) {
        if ui.button(tr!("Переименовать", "Rename")).clicked() {
            if space.id != self.space {
                commands.push(Command::SelectSpace(space.id));
            }
            self.renaming = Some((space.id, space.name.clone(), true));
            ui.close();
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (index, &color) in SPACE_COLORS.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                let chosen = usize::from(space.color) == index;
                ui.painter().circle_filled(rect.center(), if response.hovered() { 7.0 } else { 6.0 }, color);
                if chosen {
                    ui.painter().circle_stroke(rect.center(), 8.5, Stroke::new(1.2, ui.visuals().strong_text_color()));
                }
                let name = if index == 0 { tr!("Без цвета", "No color") } else { "" };
                let response = if name.is_empty() { response } else { response.on_hover_text(name) };
                if response.clicked() && !chosen {
                    commands.push(Command::SetSpaceColor(space.id, index as u8));
                }
            }
        });
        ui.separator();
        let now = ui.input(|input| input.time);
        let armed = self.space_delete.is_some_and(|(id, since)| id == space.id && now - since < CONFIRM_SECONDS);
        let label = if armed { tr!("Точно удалить? Вкладки — в архив", "Really delete? Tabs go to the archive") } else { tr!("Удалить пространство", "Delete space") };
        // Plain button text: a custom text color made the item look disabled.
        let label = if armed { RichText::new(label).color(WARNING) } else { RichText::new(label) };
        let button = ui.add_enabled(self.spaces.len() > 1, egui::Button::new(label));
        let button = if self.spaces.len() > 1 {
            button
        } else {
            button.on_disabled_hover_text(tr!("Единственное пространство удалить нельзя", "The only space can't be deleted"))
        };
        if button.clicked() {
            if armed && self.space_delete.is_some_and(|(_, since)| now - since > CONFIRM_DELAY) {
                self.space_delete = None;
                commands.push(Command::DeleteSpace(space.id));
                ui.close();
            } else if !armed {
                self.space_delete = Some((space.id, now));
            }
        }
        if armed {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        ui.separator();
        if ui.button(tr!("Открыть в новом окне", "Open in New Window")).clicked() {
            commands.push(Command::NewWindow(Some(space.id)));
            ui.close();
        }
        SubMenuButton::new(tr!("Время на сайтах", "Website time"))
            .config(MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
            .ui(ui, |ui| {
                let mut minutes = space.site_time_offset_minutes;
                let limit = super::site_clock::MAX_OFFSET_MINUTES;
                ui.horizontal(|ui| {
                    let label = ui.label(tr!("Сдвиг от системного времени", "Offset from system time"));
                    ui.add(
                        egui::DragValue::new(&mut minutes)
                            .range(-limit..=limit)
                            .custom_formatter(|value, _| format_clock_offset(value as i32))
                            .custom_parser(|text| parse_clock_offset(text).map(f64::from))
                            .update_while_editing(false),
                    ).labelled_by(label.id);
                    if ui.add_enabled(minutes != 0, egui::Button::new(tr!("Выключить", "Turn off"))).clicked() {
                        minutes = 0;
                    }
                });
                if minutes != space.site_time_offset_minutes {
                    commands.push(Command::SetSpaceClock(space.id, minutes));
                }
                note(ui, tr!(
                    "Введите сдвиг в формате +03:00 или -05:30. +00:00 — системное время.\nПерезапустите Pilot, чтобы применить изменения.",
                    "Enter an offset like +03:00 or -05:30. +00:00 uses system time.\nRestart Pilot to apply changes."
                ));
            });
    }
}

/// `spaces` — куда можно перенести вкладку (пусто — пункта нет: избранное общее, инкогнито без пространств).
/// Что меню вкладки предлагает о разделении.
#[derive(Clone, Copy, Default)]
struct SplitMenu {
    /// «Открыть рядом»: вкладку можно поставить рядом с активной.
    beside: bool,
    /// Вкладка в разделении.
    member: bool,
}

impl SplitMenu {
    fn of(view: &TabsView, tab: &TabInfo) -> Self {
        let shown = view.panes.iter().any(|(pane, _)| *pane == tab.id);
        Self { beside: view.can_split() && !tab.favorite && !shown, member: view.split_of(tab.id).is_some() }
    }
}

fn tab_menu(response: &egui::Response, tab: &TabInfo, spaces: &[Space], split: SplitMenu, commands: &mut Vec<Command>) {
    Popup::context_menu(response).width(MENU_WIDTH).show(|ui| {
        let mut item = |ui: &mut egui::Ui, label: &str, enabled: bool, command: Command| {
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                commands.push(command);
                ui.close();
            }
        };
        let url = tab.page.url.clone();
        let web = url.starts_with("http://") || url.starts_with("https://");
        item(ui, tr!("Копировать адрес", "Copy address"), !url.is_empty(), Command::CopyText(url.clone()));
        item(ui, tr!("Обновить", "Reload"), !tab.sleeping, Command::ReloadTab(tab.id));
        item(ui, tr!("Дублировать", "Duplicate"), web, Command::Open {
            url: url.clone(), background: false, opener: (!tab.favorite).then_some(tab.id),
        });
        item(ui, tr!("Экспорт cookies сайта…", "Export site cookies…"), web, Command::ExportCookies(Some(url)));
        ui.separator();
        // Разделение: избранное в него не входит (оно общее для пространств).
        if !tab.favorite {
            item(ui, tr!("Открыть рядом", "Open beside"), split.beside, Command::SplitWith(tab.id));
            if split.member {
                item(ui, tr!("Убрать из разделения", "Remove from split view"), true, Command::Unsplit(Some(tab.id)));
                item(ui, tr!("Разъединить все", "Unsplit all"), true, Command::UnsplitAll(tab.id));
            }
            ui.separator();
        }
        let place = |section| Command::Place(tab.id, section);
        if tab.favorite {
            item(ui, tr!("Убрать из избранного", "Remove from favorites"), true, place(Section::Normal));
            item(ui, tr!("Закрепить строкой", "Pin as a row"), true, place(Section::Pinned));
        } else if tab.pinned {
            item(ui, tr!("Открепить", "Unpin"), true, place(Section::Normal));
            item(ui, tr!("В избранное", "Add to favorites"), true, place(Section::Favorite));
        } else {
            item(ui, tr!("Закрепить", "Pin"), true, place(Section::Pinned));
            item(ui, tr!("В избранное", "Add to favorites"), true, place(Section::Favorite));
        }
        if tab.pinned {
            // Закреплённая хранит свой адрес: уйдя с него, можно вернуться или закрепить новый.
            item(ui, tr!("Закрепить текущий адрес", "Pin current address"), tab.away, Command::Repin(tab.id));
            item(ui, tr!("На закреплённый адрес", "Back to pinned address"), tab.away && !tab.sleeping, Command::GoPinned(tab.id));
            item(ui, tr!("Выгрузить", "Unload"), !tab.sleeping, Command::Close(Some(tab.id)));
        } else {
            item(ui, tr!("Закрыть", "Close"), true, Command::Close(Some(tab.id)));
            item(ui, tr!("Закрыть другие вкладки", "Close other tabs"), true, Command::CloseOthers(tab.id));
            item(ui, tr!("Закрыть вкладки ниже", "Close tabs below"), true, Command::CloseBelow(tab.id));
        }
        if spaces.len() > 1 {
            ui.separator();
            ui.menu_button(tr!("В пространство", "Move to space"), |ui| {
                for space in spaces.iter().filter(|space| space.id != tab.space) {
                    if space_item(ui, space).clicked() {
                        commands.push(Command::MoveToSpace(tab.id, space.id));
                        ui.close();
                    }
                }
            });
        }
    });
}

/// Пункт меню с цветной точкой пространства.
fn space_item(ui: &mut egui::Ui, space: &Space) -> egui::Response {
    let response = ui.add(egui::Button::new(format!("      {}", space.name)).min_size(vec2(ui.available_width(), 0.0)));
    let dot = pos2(response.rect.left() + 12.0, response.rect.center().y);
    ui.painter().circle_filled(dot, 4.5, space_color(space.color));
    response
}

fn dev_panel(ui: &mut egui::Ui, tuning: &mut Tuning) {
    ui.separator();
    ui.label(RichText::new(tr!("Анимация (--pilot-dev)", "Animation (--pilot-dev)")).weak());
    ui.add(egui::Slider::new(&mut tuning.slide_ms, 60.0..=600.0).suffix(tr!(" мс", " ms")).text(tr!("ход", "travel")));
    ui.add(egui::Slider::new(&mut tuning.blend, 0.0..=1.0).text(tr!("растворение", "blend")));
    ui.add(egui::Slider::new(&mut tuning.sharpen, 0.0..=0.6).text(tr!("дорезка", "sharpen")));
    ui.add(egui::Slider::new(&mut tuning.slow_motion, 1.0..=10.0).suffix("×").text(tr!("замедление", "slow motion")));
    if ui.small_button(tr!("сбросить", "reset")).clicked() {
        *tuning = Tuning::default();
    }
}

fn drop_zone(ui: &mut egui::Ui, height: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let color = ui.visuals().weak_text_color();
    ui.painter()
        .rect_stroke(rect, 10.0, Stroke::new(1.0, Color32::from_gray(60)), egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(13.0),
        color,
    );
}

/// Место в списке строк под курсором; черта — над ним (`empty_y` — для пустого раздела).
fn row_drop(ui: &egui::Ui, rows: &[Rect], pointer: Pos2, empty_y: f32, stroke: Stroke) -> usize {
    let index = rows.iter().filter(|rect| rect.center().y < pointer.y).count();
    let y = match (rows.get(index), rows.last()) {
        (Some(rect), _) => rect.top() - 1.0,
        (None, Some(last)) => last.bottom() + 1.0,
        (None, None) => empty_y,
    };
    ui.painter().hline(ui.max_rect().x_range(), y, stroke);
    index
}

/// Куда в сетке плиток встанет перетаскиваемая: ряд — под курсором (или последний выше него),
/// в ряду — по серединам плиток.
/// Черта на месте броска: поперёк — новый ряд, между плитками — в этот ряд.
enum DropLine {
    Across(egui::Rangef, f32),
    Between(f32, egui::Rangef),
}

/// Ряды избранного после броска `id` в `pointer`. Край плитки по высоте (четверть сверху или снизу),
/// промежуток между рядами и полный ряд (`FAVORITE_ROW`) — новый ряд; середина — место в ряду.
fn favorite_drop(
    tiles: &[Vec<(TabId, Rect)>],
    id: TabId,
    pointer: Pos2,
    width: egui::Rangef,
    end: f32,
) -> (Vec<Vec<TabId>>, DropLine) {
    let mut rows: Vec<Vec<TabId>> = tiles.iter().map(|row| row.iter().map(|&(tab, _)| tab).filter(|&tab| tab != id).collect()).collect();
    let bands: Vec<egui::Rangef> = tiles.iter().filter_map(|row| row.first().map(|(_, rect)| rect.y_range())).collect();
    let Some(r) = bands.iter().position(|band| pointer.y < band.max + TILE_GAP / 2.0) else {
        // Ниже всех рядов (или рядов нет) — новый ряд в конце.
        let y = bands.last().map_or(end - 8.0 - TILE_HEIGHT / 2.0, |band| band.max + TILE_GAP / 2.0);
        rows.push(vec![id]);
        rows.retain(|row| !row.is_empty());
        return (rows, DropLine::Across(width, y));
    };
    let band = bands[r];
    let edge = TILE_HEIGHT / 4.0;
    let full = rows[r].len() >= FAVORITE_ROW;
    let line = if pointer.y < band.min + edge || (full && pointer.y < band.center()) {
        rows.insert(r, vec![id]);
        DropLine::Across(width, band.min - TILE_GAP / 2.0)
    } else if pointer.y > band.max - edge || full {
        rows.insert(r + 1, vec![id]);
        DropLine::Across(width, band.max + TILE_GAP / 2.0)
    } else {
        let others: Vec<Rect> = tiles[r].iter().filter(|&&(tab, _)| tab != id).map(|&(_, rect)| rect).collect();
        let at = others.iter().filter(|rect| rect.center().x < pointer.x).count();
        rows[r].insert(at, id);
        let x = match (others.get(at), others.last()) {
            (Some(rect), _) => rect.left() - TILE_GAP / 2.0,
            (None, Some(last)) => last.right() + TILE_GAP / 2.0,
            // Ряд только из неё самой — бросок на место.
            (None, None) => tiles[r][0].1.center().x,
        };
        DropLine::Between(x, band)
    };
    rows.retain(|row| !row.is_empty());
    (rows, line)
}

fn new_tab_row(ui: &mut egui::Ui, pending: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::click());
    if pending || response.hovered() {
        ui.painter().rect_filled(rect, 8.0, TAB_HOVERED);
    }
    let color = ui.visuals().weak_text_color();
    let center = pos2(rect.left() + 10.0 + ICON_SIZE / 2.0, rect.center().y);
    let stroke = Stroke::new(1.4, color);
    ui.painter().line_segment([center - vec2(5.0, 0.0), center + vec2(5.0, 0.0)], stroke);
    ui.painter().line_segment([center - vec2(0.0, 5.0), center + vec2(0.0, 5.0)], stroke);
    ui.painter().text(
        pos2(center.x + ICON_SIZE / 2.0 + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        tr!("Новая вкладка", "New tab"),
        FontId::proportional(14.0),
        color,
    );
    response.clicked()
}

enum MenuItem {
    Separator,
    Action { label: String, enabled: bool, commands: Vec<Command> },
}

fn action(label: &str, enabled: bool, commands: Vec<Command>) -> MenuItem {
    MenuItem::Action { label: label.to_owned(), enabled, commands }
}

/// Пункты меню страницы, как в обычных браузерах: сначала то, по чему кликнули.
fn page_menu_items(menu: &PageMenu, page: &PageState, beside: bool, private: bool) -> Vec<MenuItem> {
    const CAN_UNDO: i32 = 1;
    const CAN_REDO: i32 = 2;
    const CAN_CUT: i32 = 4;
    const CAN_COPY: i32 = 8;
    const CAN_PASTE: i32 = 16;
    const CAN_SELECT_ALL: i32 = 64;
    let open = |url: &str, background: bool| Command::Open { url: url.to_owned(), background, opener: Some(menu.tab) };
    let inspect = || action(tr!("Просмотреть код", "Inspect"), true, vec![Command::DevTools(Some((menu.tab, menu.x.round() as i32, menu.y.round() as i32)))]);
    let mut items = Vec::new();
    let web = |url: &str| url.starts_with("http://") || url.starts_with("https://");
    if web(&menu.link) {
        items.push(action(tr!("Открыть ссылку в новой вкладке", "Open link in new tab"), true, vec![open(&menu.link, false)]));
        items.push(action(tr!("Открыть в фоновой вкладке", "Open in background tab"), true, vec![open(&menu.link, true)]));
        items.push(action(tr!("Открыть ссылку рядом", "Open link beside"), beside, vec![Command::OpenBeside(menu.link.clone())]));
        if !private {
            items.push(action(tr!("Открыть ссылку в инкогнито", "Open link in incognito"), true, vec![Command::OpenPrivate(menu.link.clone())]));
        }
        items.push(action(tr!("Копировать адрес ссылки", "Copy link address"), true, vec![Command::CopyText(menu.link.clone())]));
        items.push(MenuItem::Separator);
    }
    if !menu.image.is_empty() {
        if web(&menu.image) {
            items.push(action(tr!("Открыть изображение в новой вкладке", "Open image in new tab"), true, vec![open(&menu.image, false)]));
        }
        items.push(action(tr!("Копировать изображение", "Copy image"), true, vec![Command::CopyImage(menu.tab, menu.image.clone())]));
        if web(&menu.image) {
            items.push(action(tr!("Копировать адрес изображения", "Copy image address"), true, vec![Command::CopyText(menu.image.clone())]));
        }
        items.push(MenuItem::Separator);
    }
    if menu.editable {
        let can = |flag: i32| menu.edit & flag != 0;
        items.push(action(tr!("Отменить", "Undo"), can(CAN_UNDO), vec![Command::Edit(EditAction::Undo)]));
        items.push(action(tr!("Повторить", "Redo"), can(CAN_REDO), vec![Command::Edit(EditAction::Redo)]));
        items.push(MenuItem::Separator);
        items.push(action(tr!("Вырезать", "Cut"), can(CAN_CUT), vec![Command::Edit(EditAction::Cut)]));
        items.push(action(tr!("Копировать", "Copy"), can(CAN_COPY), vec![Command::Edit(EditAction::Copy)]));
        items.push(action(tr!("Вставить", "Paste"), can(CAN_PASTE), vec![Command::Edit(EditAction::Paste)]));
        items.push(action(tr!("Выделить всё", "Select all"), can(CAN_SELECT_ALL), vec![Command::Edit(EditAction::SelectAll)]));
        items.push(MenuItem::Separator);
        items.push(inspect());
        return items;
    }
    let selection = menu.selection.trim();
    if !selection.is_empty() {
        items.push(action(tr!("Копировать", "Copy"), true, vec![Command::Edit(EditAction::Copy)]));
        let short: String = selection.chars().take(24).collect();
        let label = if short.len() < selection.len() { trf!("Искать «{short}…»", "Search for “{short}…”") } else { trf!("Искать «{short}»", "Search for “{short}”") };
        let url = format!("{}{}", settings::search().query_url(), percent_encode(&selection.chars().take(400).collect::<String>()));
        items.push(action(&label, true, vec![open(&url, false)]));
        items.push(MenuItem::Separator);
    }
    items.push(action(tr!("Назад", "Back"), page.can_go_back, vec![Command::Back]));
    items.push(action(tr!("Вперёд", "Forward"), page.can_go_forward, vec![Command::Forward]));
    items.push(action(tr!("Обновить", "Reload"), true, vec![Command::Reload]));
    items.push(MenuItem::Separator);
    items.push(action(tr!("Копировать адрес страницы", "Copy page address"), !page.url.is_empty(), vec![Command::CopyUrl]));
    items.push(action(tr!("Выделить всё", "Select all"), true, vec![Command::Edit(EditAction::SelectAll)]));
    items.push(MenuItem::Separator);
    items.push(inspect());
    items
}

/// Блокировщик для активной вкладки, как его видит верхняя строка.
#[derive(Clone, Default)]
pub struct ShieldView {
    /// Сколько запросов страницы отклонено.
    pub blocked: u32,
    pub enabled: bool,
    /// Сайт вкладки (`tidy::site`); пусто — не веб-страница.
    pub site: String,
    pub site_on: bool,
    /// Правила загружены.
    pub ready: bool,
}

/// Щит и число заблокированного на странице; клик — что заблокировано и выключатели.
fn shield_button(ui: &mut egui::Ui, rect: Rect, shield: &ShieldView, commands: &mut Vec<Command>) {
    let response = ui.interact(rect, Id::unique("shield"), Sense::click());
    let active = shield.enabled && shield.site_on && !shield.site.is_empty();
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, TAB_HOVERED);
    }
    let color = if active { ui.visuals().text_color() } else { DISABLED };
    let center = pos2(rect.left() + 12.0, rect.center().y);
    paint_icon(ui, center, Icon::Shield, color);
    if active && shield.blocked > 0 {
        let count = if shield.blocked > 999 { "999+".to_owned() } else { shield.blocked.to_string() };
        ui.painter().text(pos2(center.x + 10.0, rect.center().y), Align2::LEFT_CENTER, count, FontId::proportional(11.5), color);
    }
    Popup::menu(&response).align(RectAlign::BOTTOM_END).width(260.0).show(|ui| {
        ui.label(RichText::new(tr!("Блокировка рекламы и трекеров", "Ad and tracker blocking")).strong());
        ui.add_space(4.0);
        if !shield.ready && shield.enabled {
            ui.label(RichText::new(tr!("Списки правил загружаются…", "Loading filter lists…")).weak());
        } else if active {
            ui.label(trf!("Заблокировано на этой странице: {}", "Blocked on this page: {}", shield.blocked));
        }
        ui.add_space(4.0);
        if !shield.site.is_empty() {
            let mut on = shield.site_on;
            let label = trf!("Блокировать на {}", "Block on {}", shield.site);
            if ui.add_enabled(shield.enabled, egui::Checkbox::new(&mut on, label)).changed() {
                commands.push(Command::SetAdblockSite(shield.site.clone(), on));
            }
        }
        let mut everywhere = shield.enabled;
        if ui.checkbox(&mut everywhere, tr!("Блокировать везде", "Block everywhere")).changed() {
            commands.push(Command::SetAdblock(everywhere));
        }
    });
}

/// Панель по центру окна поверх затемнения (архив, настройки): рамка с тенью по высоте
/// содержимого. `true` — клик мимо панели.
fn center_panel(ui: &mut egui::Ui, id: &str, add_body: impl FnOnce(&mut egui::Ui)) -> bool {
    center_panel_sized(ui, id, LAUNCHER_WIDTH, false, add_body)
}

/// `tall` — постоянной высоты (до низа окна, не выше `TALL_PANEL_HEIGHT`), а не по содержимому:
/// смена раздела настроек не дёргает панель.
fn center_panel_sized(ui: &mut egui::Ui, id: &str, width: f32, tall: bool, add_body: impl FnOnce(&mut egui::Ui)) -> bool {
    let full = ui.max_rect();
    let width = width.min(full.width() - 32.0);
    let share = if tall { 0.08 } else { 0.12 };
    let top = full.top() + (full.height() * share).max(BAR_HEIGHT + 16.0);
    let mut bottom = (full.bottom() - 24.0).max(top + 160.0);
    if tall {
        bottom = bottom.min(top + TALL_PANEL_HEIGHT);
    }
    let left = full.center().x - width / 2.0;
    let padding = vec2(18.0, 16.0);
    let mut outside = false;
    egui::Area::new(Id::unique(id))
        .order(egui::Order::Foreground)
        .fixed_pos(full.min)
        .constrain(false)
        .show(ui.ctx(), |ui| {
            let backdrop = ui.allocate_rect(full, Sense::click());
            ui.painter().rect_filled(full, 0, Color32::from_black_alpha(70));
            let shadow = ui.painter().add(Shape::Noop);
            let background = ui.painter().add(Shape::Noop);
            let inner = Rect::from_min_max(pos2(left, top), pos2(left + width, bottom)).shrink2(padding);
            let mut body = ui.new_child(UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
            add_body(&mut body);
            let panel_bottom = if tall { bottom } else { body.min_rect().bottom() + padding.y };
            let panel = Rect::from_min_max(pos2(left, top), pos2(left + width, panel_bottom));
            let corner = egui::CornerRadius::same(12);
            let blur = egui::Shadow { offset: [0, 8], blur: 32, spread: 0, color: Color32::from_black_alpha(140) };
            ui.painter().set(shadow, blur.as_shape(panel, corner));
            ui.painter().set(
                background,
                egui::epaint::RectShape::new(panel, corner, LAUNCHER_FILL, Stroke::new(1.0, Color32::from_gray(62)), egui::StrokeKind::Inside),
            );
            outside = backdrop.clicked() && !backdrop.interact_pointer_pos().is_some_and(|pos| panel.contains(pos));
        });
    outside
}

/// Настройки → «Обновления»: версия, что с обновлением, проверка вручную.
fn update_section(ui: &mut egui::Ui, next: &mut Settings, commands: &mut Vec<Command>) {
    use update::Status;
    section_first(ui, tr!("Обновления", "Updates"));
    ui.label(format!("Pilot {}", update::version()));
    let status = update::status();
    if status == Status::Off {
        note(ui, tr!("Сборка разработчика: обновляется только Pilot, поставленный установщиком.", "Developer build: only a Pilot set up by the installer updates itself."));
        return;
    }
    ui.checkbox(&mut next.auto_update, tr!("Скачивать новые версии автоматически", "Download new versions automatically"));
    ui.checkbox(&mut next.beta_updates, tr!("Получать бета-версии", "Receive beta versions"));
    note(ui, tr!("Проверка раз в несколько часов. Новая версия ставится при перезапуске Pilot.", "Checked every few hours. A new version is installed when Pilot restarts."));
    let line = match &status {
        Status::Off | Status::Idle => String::new(),
        Status::Checking => tr!("Проверяем…", "Checking…").to_owned(),
        Status::Latest => tr!("У вас последняя версия.", "You have the latest version.").to_owned(),
        Status::Downloading(Some(part)) => trf!("Скачиваем новую версию: {:.0} %", "Downloading the new version: {:.0}%", part * 100.0),
        Status::Downloading(None) => tr!("Скачиваем новую версию…", "Downloading the new version…").to_owned(),
        Status::Ready(version) => trf!("Версия {version} скачана и проверена.", "Version {version} is downloaded and verified."),
        Status::Failed(error) => trf!("Не вышло: {error}.", "Failed: {error}."),
    };
    if !line.is_empty() {
        let color = if matches!(status, Status::Failed(_)) { WARNING } else { ui.visuals().text_color() };
        ui.label(RichText::new(line).color(color));
    }
    ui.horizontal(|ui| {
        if matches!(status, Status::Ready(_)) {
            if ui.button(tr!("Перезапустить и обновить", "Restart and update")).clicked() {
                commands.push(Command::InstallUpdate);
            }
        } else if ui.add_enabled(!matches!(status, Status::Checking | Status::Downloading(_)), egui::Button::new(tr!("Проверить обновления", "Check for updates"))).clicked() {
            commands.push(Command::CheckUpdate);
        }
    });
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SettingsPage {
    #[default]
    General,
    Appearance,
    Privacy,
    Permissions,
    Passwords,
    Shortcuts,
    About,
}

impl SettingsPage {
    const ALL: [(SettingsPage, Text); 7] = [
        (SettingsPage::General, Text::new("Основные", "General")),
        (SettingsPage::Appearance, Text::new("Вид", "Appearance")),
        (SettingsPage::Privacy, Text::new("Приватность", "Privacy")),
        (SettingsPage::Permissions, Text::new("Разрешения сайтов", "Site permissions")),
        (SettingsPage::Passwords, Text::new("Пароли", "Passwords")),
        (SettingsPage::Shortcuts, Text::new("Горячие клавиши", "Shortcuts")),
        (SettingsPage::About, Text::new("О Pilot", "About Pilot")),
    ];
}

/// Раздел настроек в левой колонке.
fn nav_item(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    if selected || response.hovered() {
        ui.painter().rect_filled(rect, 7.0, if selected { Color32::from_white_alpha(20) } else { Color32::from_white_alpha(9) });
    }
    let color = if selected { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
    ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(13.5), color);
    response.clicked()
}

/// Строка горячей клавиши: название слева, сочетания и кнопки справа от него.
fn shortcut_label_row(ui: &mut egui::Ui, label: &str, add_chords: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(SHORTCUT_LABEL_WIDTH, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(SHORTCUT_LABEL_WIDTH);
            ui.add(egui::Label::new(label).truncate());
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            add_chords(ui);
        });
    });
}

/// Настройки → «Основные».
fn general_page(ui: &mut egui::Ui, settings: &Settings, next: &mut Settings, commands: &mut Vec<Command>) {
    // Названия языков — каждое на своём языке: найдёт и тот, кто не читает текущий.
    section_first(ui, "Язык · Language");
    ui.horizontal_wrapped(|ui| {
        for language in Language::ALL {
            ui.selectable_value(&mut next.language, language, language.label());
        }
    });

    section(ui, tr!("Поиск", "Search"));
    ui.label(tr!("Поисковик в адресной строке и в панели новой вкладки:", "Search engine for the address bar and the new tab panel:"));
    ui.horizontal_wrapped(|ui| {
        for search in Search::ALL {
            ui.selectable_value(&mut next.search, search, search.name());
        }
    });

    section(ui, tr!("Браузер по умолчанию", "Default browser"));
    if default_browser::is_default() {
        ui.label(tr!("Pilot — браузер по умолчанию: ссылки из других программ открываются в нём.", "Pilot is the default browser: links from other programs open in it."));
    } else {
        if ui.button(tr!("Сделать Pilot браузером по умолчанию", "Make Pilot the default browser")).clicked() {
            commands.push(Command::MakeDefaultBrowser);
        }
        note(ui, tr!("Выбор делается в «Параметрах» Windows — они откроются на нужной странице.", "The choice is made in Windows Settings — they will open on the right page."));
    }

    section(ui, tr!("Запуск", "Startup"));
    ui.radio_value(&mut next.restore_tabs, true, tr!("Открывать вкладки прошлого раза", "Open tabs from last time"));
    ui.radio_value(&mut next.restore_tabs, false, tr!("Только закреплённые, остальные — в архив", "Only pinned tabs, the rest go to the archive"));

    section(ui, tr!("Вкладки", "Tabs"));
    tidy_choice(ui, settings.tidy_hours, commands);

    section(ui, tr!("Загрузки", "Downloads"));
    let folder = downloads::current_folder();
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!("Сохранять в", "Save to"));
        ui.label(RichText::new(folder.display().to_string()).strong());
    });
    ui.horizontal(|ui| {
        if ui.button(tr!("Изменить…", "Change…")).clicked() {
            commands.push(Command::ChooseDownloadFolder);
        }
        if ui.button(tr!("Открыть папку", "Open folder")).clicked() {
            commands.push(Command::OpenFile(folder.clone()));
        }
        if !settings.download_folder.is_empty() && ui.button(tr!("Системная «Загрузки»", "System Downloads folder")).clicked() {
            next.download_folder.clear();
        }
    });
}

/// Настройки → «Вид».
fn appearance_page(ui: &mut egui::Ui, next: &mut Settings) {
    section_first(ui, tr!("Тема сайтов", "Site theme"));
    ui.horizontal_wrapped(|ui| {
        for (theme, label) in Theme::ALL {
            ui.selectable_value(&mut next.site_theme, theme, label.get());
        }
    });
    note(ui, tr!("Сайты, которые умеют светлую и тёмную тему, покажут выбранную.", "Sites that support light and dark themes will show the chosen one."));

    section(ui, tr!("Масштаб страниц", "Page zoom"));
    ui.horizontal_wrapped(|ui| {
        for zoom in settings::ZOOMS {
            ui.selectable_value(&mut next.zoom, zoom, format!("{zoom}%"));
        }
    });
    let (bigger, smaller, reset) = (keys::hint(keys::Action::ZoomIn), keys::hint(keys::Action::ZoomOut), keys::hint(keys::Action::ZoomReset));
    note(ui, &trf!("Применится после перезапуска Pilot. Для одного сайта — {bigger}, {smaller} и {reset}.", "Takes effect after Pilot restarts. For one site: {bigger}, {smaller} and {reset}."));
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(title).size(14.5).strong());
}

/// Заголовок первого раздела страницы: без отступа сверху.
fn section_first(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(14.5).strong());
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).weak());
}

/// Срок очистки вкладок: в архиве и в настройках.
fn tidy_choice(ui: &mut egui::Ui, tidy_hours: u32, commands: &mut Vec<Command>) {
    ui.label(tr!("Убирать в архив вкладки, которые не открывали:", "Move tabs to the archive when not opened for:"));
    ui.horizontal_wrapped(|ui| {
        for (hours, label) in tidy::CHOICES {
            if ui.selectable_label(tidy_hours == hours, label.get()).clicked() && tidy_hours != hours {
                commands.push(Command::SetTidyHours(hours));
            }
        }
    });
    note(
        ui,
        tr!(
            "Считается время, пока Pilot открыт. Закреплённые, текущая и вкладки со звуком остаются; \
             вкладки сайта, на котором вы недавно были, — тоже.",
            "Only time while Pilot is open counts. Pinned tabs, the current one and tabs playing sound stay, \
             and so do tabs of a site you visited recently."
        ),
    );
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Вопрос страницы о разрешении: карточка под адресом в верхней строке, как у Chrome.
/// «Разрешить всегда» и «Запретить» запоминаются для сайта, «Только сейчас» — пока сайт открыт;
/// крестик — закрыть, спросят снова. В инкогнито ответ живёт, пока сайт открыт.
fn ask_card(ui: &mut egui::Ui, ask: &Ask, private: bool, commands: &mut Vec<Command>) -> Rect {
    use permissions::Answer;
    const WIDTH: f32 = 380.0;
    let full = ui.max_rect();
    let at = pos2(full.center().x - WIDTH / 2.0, full.top() + BAR_HEIGHT + 6.0);
    let remembered = ask.kinds.iter().all(|kind| kind.once);
    let area = egui::Area::new(Id::unique("permission-ask")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).fill(LAUNCHER_FILL).corner_radius(10).inner_margin(14).show(ui, |ui| {
            ui.set_width(WIDTH - 28.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(permissions::display(&ask.origin)).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new("✕").frame(false)).on_hover_text(tr!("Спросить в следующий раз", "Ask next time")).clicked() {
                        commands.push(Command::AnswerPermission(ask.id, Answer::Dismiss));
                    }
                });
            });
            ui.label(trf!("просит доступ: {}", "asks for access to: {}", ask.what()));
            if private && remembered {
                note(ui, tr!("В инкогнито ответ действует, пока сайт открыт.", "In incognito the answer lasts while the site is open."));
            }
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let size = vec2(0.0, 26.0);
                let (allow, answer) = if remembered && !private { (tr!("Разрешить всегда", "Always allow"), Answer::Allow) } else { (tr!("Разрешить", "Allow"), Answer::Allow) };
                if ui.add(egui::Button::new(RichText::new(allow).strong()).min_size(size)).clicked() {
                    commands.push(Command::AnswerPermission(ask.id, answer));
                }
                if remembered && !private {
                    let once = ui.add(egui::Button::new(tr!("Только сейчас", "Only this time")).min_size(size)).on_hover_text(tr!("Пока сайт открыт; потом спросит снова", "While the site is open; it will ask again later"));
                    if once.clicked() {
                        commands.push(Command::AnswerPermission(ask.id, Answer::Once));
                    }
                }
                if ui.add(egui::Button::new(tr!("Запретить", "Block")).min_size(size)).clicked() {
                    commands.push(Command::AnswerPermission(ask.id, Answer::Block));
                }
            });
        });
    });
    area.response.rect
}

/// Сохранённые решения одного сайта в настройках.
fn saved_site_permissions(ui: &mut egui::Ui, origin: &str, kinds: &std::collections::BTreeMap<String, bool>, commands: &mut Vec<Command>) {
    ui.label(RichText::new(permissions::display(origin)).strong());
    for (key, &allowed) in kinds {
        let Some(kind) = permissions::Kind::by_key(key) else {
            continue;
        };
        let state = if allowed { PermissionState::Allow } else { PermissionState::Block };
        permission_row(ui, origin, kind, state, commands);
    }
}

/// Вид разрешения и выбор: спрашивать, разрешить, запретить.
fn permission_row(ui: &mut egui::Ui, origin: &str, kind: &permissions::Kind, state: PermissionState, commands: &mut Vec<Command>) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(200.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(200.0);
            let label = ui.add(egui::Label::new(capitalized(kind.name.get())).truncate());
            if matches!(state, PermissionState::AllowOnce | PermissionState::BlockOnce) {
                label.on_hover_text(tr!("Только сейчас: пока сайт открыт", "Only this time: while the site is open"));
            }
        });
        let current = match state {
            PermissionState::Ask => None,
            PermissionState::Allow | PermissionState::AllowOnce => Some(true),
            PermissionState::Block | PermissionState::BlockOnce => Some(false),
        };
        let once = matches!(state, PermissionState::AllowOnce | PermissionState::BlockOnce);
        for (choice, label) in [(None, tr!("Спрашивать", "Ask")), (Some(true), tr!("Разрешить", "Allow")), (Some(false), tr!("Запретить", "Block"))] {
            let text = if once && choice == current && choice.is_some() { trf!("{label} сейчас", "{label} for now") } else { label.to_owned() };
            if ui.selectable_label(current == choice, text).clicked() && (current != choice || once) {
                commands.push(Command::SetPermission { origin: origin.to_owned(), kind: kind.key, allow: choice, once: false });
            }
        }
    });
}

/// Сайт активной вкладки, как его показывает карточка в строке адреса.
#[derive(Clone, Default)]
pub struct SiteView {
    /// Источник для разрешений (`permissions::origin`); пусто — разрешений у страницы нет.
    pub origin: String,
    pub info: super::site::Info,
    /// Все запоминаемые виды и решение по каждому.
    pub permissions: Vec<(&'static permissions::Kind, PermissionState)>,
    pub private: bool,
}

/// Значок защиты подключения; клик — карточка сайта: подключение, сертификат, разрешения.
fn site_button_ui(ui: &mut egui::Ui, rect: Rect, site: &SiteView, commands: &mut Vec<Command>) {
    let response = ui.interact(rect, Id::unique("site-button"), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 5.0, TAB_HOVERED);
    }
    let (icon, color) = match site.info.security {
        Security::Secure => (Icon::Lock, ui.visuals().weak_text_color()),
        Security::Mixed | Security::CertWarning => (Icon::Lock, CAUTION),
        Security::Insecure => (Icon::Unlock, WARNING),
        Security::Local | Security::None => (Icon::Info, ui.visuals().weak_text_color()),
    };
    paint_icon(ui, rect.center(), icon, color);
    let response = response.on_hover_text(tr!("Сведения о сайте и разрешения", "Site info and permissions"));
    Popup::menu(&response)
        .align(RectAlign::BOTTOM_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(SITE_CARD_WIDTH)
        .show(|ui| site_card(ui, site, commands));
}

fn site_card(ui: &mut egui::Ui, site: &SiteView, commands: &mut Vec<Command>) {
    ui.set_width(SITE_CARD_WIDTH);
    ui.add_space(2.0);
    ui.label(RichText::new(permissions::display(&site.origin)).size(14.5).strong());
    ui.add_space(4.0);
    let (title, text, color) = match site.info.security {
        Security::Secure => (tr!("Подключение защищено", "Connection is secure"), tr!("Данные между вами и сайтом зашифрованы.", "Data between you and the site is encrypted."), ui.visuals().strong_text_color()),
        Security::Mixed => (tr!("Защищено не полностью", "Not fully secure"), tr!("Часть содержимого страницы загружена без шифрования.", "Part of the page was loaded without encryption."), CAUTION),
        Security::CertWarning => (tr!("Сертификат с замечанием", "Certificate with a warning"), tr!("Сертификат не удалось проверить до конца (например, не отозван ли он).", "The certificate couldn't be fully checked (for example, whether it was revoked)."), CAUTION),
        Security::Insecure => (tr!("Подключение не защищено", "Connection is not secure"), tr!("Не вводите здесь пароли и данные карт: их могут перехватить.", "Don't enter passwords or card details here: they can be intercepted."), WARNING),
        Security::Local | Security::None => (tr!("Сайт на этом компьютере", "Site on this computer"), tr!("Без шифрования, но данные не покидают компьютер.", "No encryption, but the data doesn't leave the computer."), ui.visuals().strong_text_color()),
    };
    ui.label(RichText::new(title).color(color).strong());
    note(ui, text);
    if let Some(cert) = &site.info.cert {
        ui.add_space(6.0);
        egui::Grid::new("site-cert").num_columns(2).spacing(vec2(10.0, 2.0)).show(ui, |ui| {
            let mut row = |name: &str, value: &str| {
                if !value.is_empty() {
                    ui.label(RichText::new(name).size(12.0).weak());
                    ui.add(egui::Label::new(RichText::new(value).size(12.0)).truncate());
                    ui.end_row();
                }
            };
            row(tr!("Выдан", "Issued to"), &cert.subject);
            row(tr!("Владелец", "Organization"), &cert.organization);
            row(tr!("Кем выдан", "Issued by"), &cert.issuer);
            if !cert.valid_to.is_empty() {
                row(tr!("Действует", "Valid"), &format!("{} — {}", cert.valid_from, cert.valid_to));
            }
            row(tr!("Протокол", "Protocol"), site.info.protocol);
        });
        ui.add_space(4.0);
        if ui.button(tr!("Сертификат…", "Certificate…")).on_hover_text(tr!("Окно сертификата Windows: цепочка, отпечатки, поля", "Windows certificate window: chain, fingerprints, fields")).clicked() {
            commands.push(Command::ShowCertificate);
        }
    }

    if site.origin.is_empty() || site.permissions.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.separator();
    ui.label(RichText::new(tr!("Разрешения", "Permissions")).strong());
    if site.private {
        note(ui, tr!("В инкогнито решения действуют, пока сайт открыт.", "In incognito decisions last while the site is open."));
    }
    let (decided, rest): (Vec<_>, Vec<_>) = site.permissions.iter().partition(|(_, state)| *state != PermissionState::Ask);
    if decided.is_empty() {
        note(ui, tr!("Сайт пока ничего не просил. Всё, что попросит, Pilot спросит у вас.", "The site hasn't asked for anything yet. Pilot will ask you about anything it requests."));
    }
    for (kind, state) in &decided {
        permission_row(ui, &site.origin, kind, *state, commands);
    }
    if !rest.is_empty() {
        egui::CollapsingHeader::new(if decided.is_empty() { tr!("Все разрешения", "All permissions") } else { tr!("Остальные разрешения", "Other permissions") })
            .id_salt("site-permissions-rest")
            .show(ui, |ui| {
                for (kind, state) in &rest {
                    permission_row(ui, &site.origin, kind, *state, commands);
                }
            });
    }
    if !decided.is_empty() {
        ui.add_space(4.0);
        if ui.button(tr!("Сбросить разрешения", "Reset permissions")).on_hover_text(tr!("Сайт снова спросит, когда понадобится", "The site will ask again when it needs to")).clicked() {
            for (kind, _) in &decided {
                commands.push(Command::SetPermission { origin: site.origin.clone(), kind: kind.key, allow: None, once: false });
            }
        }
    }
}

/// «Сохранить пароль?» после входа: карточка там же, где вопросы о разрешениях.
fn save_card(ui: &mut egui::Ui, offer: &SaveOffer, commands: &mut Vec<Command>) -> Rect {
    use super::engine::SaveAnswer;
    const WIDTH: f32 = 360.0;
    let full = ui.max_rect();
    let at = pos2(full.center().x - WIDTH / 2.0, full.top() + BAR_HEIGHT + 6.0);
    let area = egui::Area::new(Id::unique("password-save")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).fill(LAUNCHER_FILL).corner_radius(10).inner_margin(14).show(ui, |ui| {
            ui.set_width(WIDTH - 28.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(if offer.update { tr!("Обновить пароль?", "Update password?") } else { tr!("Сохранить пароль?", "Save password?") }).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new("✕").frame(false)).on_hover_text(tr!("Не сейчас", "Not now")).clicked() {
                        commands.push(Command::AnswerSavePassword(offer.id, SaveAnswer::Dismiss));
                    }
                });
            });
            ui.label(permissions::display(&offer.origin));
            let name = if offer.username.is_empty() { tr!("без имени", "no name") } else { offer.username.as_str() };
            ui.label(RichText::new(format!("{name} · ••••••••")).weak());
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = if offer.update { tr!("Обновить", "Update") } else { tr!("Сохранить", "Save") };
                if ui.add(egui::Button::new(RichText::new(text).strong()).min_size(vec2(96.0, 26.0))).clicked() {
                    commands.push(Command::AnswerSavePassword(offer.id, SaveAnswer::Save));
                }
                if !offer.update && ui.add(egui::Button::new(tr!("Никогда для этого сайта", "Never for this site")).min_size(vec2(96.0, 26.0))).clicked() {
                    commands.push(Command::AnswerSavePassword(offer.id, SaveAnswer::Never));
                }
            });
        });
    });
    area.response.rect
}

/// Значок входа в подсказках и панели: первая буква имени (или сайта) в кружке.
fn login_badge(ui: &egui::Ui, center: Pos2, key: &PasswordKey) {
    let source = if key.username.is_empty() { permissions::display(&key.origin) } else { key.username.as_str() };
    let letter = source.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    ui.painter().circle_filled(center, 12.0, Color32::from_rgb(20, 126, 158));
    ui.painter().text(center, Align2::CENTER_CENTER, letter, FontId::proportional(12.5), Color32::WHITE);
}

/// Строка загрузки: имя, состояние, полоса хода; щелчок по готовой — открыть файл.
fn download_row(ui: &mut egui::Ui, item: &downloads::Download, commands: &mut Vec<Command>) {
    ui.horizontal(|ui| {
        ui.set_min_height(44.0);
        let done = item.state == DownloadState::Done;
        let draggable = done && cfg!(target_os = "windows");
        let icon_sense = if draggable { Sense::click_and_drag() } else { Sense::hover() };
        let (icon, icon_response) = ui.allocate_exact_size(Vec2::splat(ICON_SIZE + 8.0), icon_sense);
        let color = if done { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
        paint_icon(ui, icon.center(), Icon::Download, color);
        let actions = 190.0;
        ui.vertical(|ui| {
            ui.set_width(ui.available_width() - actions);
            let name_sense = if draggable { Sense::click_and_drag() } else { Sense::click() };
            let name = ui.add(egui::Label::new(RichText::new(item.name()).color(color)).truncate().sense(name_sense));
            if done {
                let path = item.path.display();
                let file = if draggable {
                    (name | icon_response).on_hover_cursor(egui::CursorIcon::Grab).on_hover_text(format!(
                        "{path}\n{}",
                        tr!("Перетащите файл или нажмите, чтобы открыть", "Drag the file or click to open"),
                    ))
                } else {
                    name.on_hover_text(path.to_string())
                };
                if file.drag_started_by(egui::PointerButton::Primary) {
                    commands.push(Command::DragFile(item.path.clone()));
                } else if file.clicked() {
                    commands.push(Command::OpenFile(item.path.clone()));
                }
            }
            ui.label(RichText::new(item.status()).size(12.0).weak());
            if item.state == DownloadState::Active {
                let bar = egui::ProgressBar::new(item.progress().unwrap_or(0.0)).desired_height(3.0).animate(item.progress().is_none());
                ui.add(bar);
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match item.state {
            DownloadState::Active => {
                if ui.button(tr!("Отменить", "Cancel")).clicked() {
                    commands.push(Command::CancelDownload(item.id));
                }
            }
            DownloadState::Done => {
                if ui.button(tr!("В папке", "Show in folder")).clicked() {
                    commands.push(Command::ShowFile(item.path.clone()));
                }
                if ui.button(tr!("Открыть", "Open")).clicked() {
                    commands.push(Command::OpenFile(item.path.clone()));
                }
            }
            DownloadState::Canceled | DownloadState::Failed => {}
        });
    });
}

/// Общий ход идущих загрузок для кнопки; `NAN` — у какой-то размер неизвестен.
fn downloads_progress(list: &downloads::List) -> Option<f32> {
    let (mut received, mut total, mut unknown, mut any) = (0i64, 0i64, false, false);
    for item in list.active() {
        any = true;
        unknown |= item.total <= 0;
        received += item.received;
        total += item.total.max(0);
    }
    any.then(|| if unknown || total == 0 { f32::NAN } else { (received as f32 / total as f32).clamp(0.0, 1.0) })
}

/// Кнопка загрузок между архивом и настройками; пока идут — дуга хода вокруг.
fn downloads_button(ui: &mut egui::Ui, open: bool, progress: Option<f32>) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(TAB_HEIGHT), Sense::click());
    if open || response.hovered() {
        ui.painter().rect_filled(rect, 8.0, TAB_HOVERED);
    }
    let active = progress.is_some();
    let color = if active { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
    paint_icon(ui, rect.center(), Icon::Download, color);
    if let Some(progress) = progress {
        let radius = TAB_HEIGHT / 2.0 - 3.0;
        let (start, sweep) = if progress.is_nan() {
            // Размер неизвестен: дуга бежит по кругу.
            let time = ui.input(|input| input.time) as f32;
            (time * TAU, 0.25 * TAU)
        } else {
            (-TAU / 4.0, progress * TAU)
        };
        let points: Vec<Pos2> = (0..=32).map(|step| rect.center() + radius * Vec2::angled(start + sweep * step as f32 / 32.0)).collect();
        ui.painter().circle_stroke(rect.center(), radius, Stroke::new(2.0, Color32::from_gray(56)));
        ui.painter().add(Shape::line(points, Stroke::new(2.0, Color32::from_rgb(90, 160, 250))));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(if progress.is_nan() { 16 } else { 250 }));
    }
    response.on_hover_text(keys::with_hint(tr!("Загрузки", "Downloads"), keys::Action::OpenDownloads)).clicked()
}

/// Скачанное обновление: Pilot перезапустится новой версией.
fn update_button(ui: &mut egui::Ui, version: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), TAB_HEIGHT), Sense::click());
    let accent = Color32::from_rgb(90, 160, 250);
    let fill = if response.hovered() { accent.gamma_multiply(0.35) } else { accent.gamma_multiply(0.22) };
    ui.painter().rect_filled(rect, 8.0, fill);
    let icon = pos2(rect.left() + 18.0, rect.center().y);
    paint_icon(ui, icon, Icon::Up, accent);
    let text = ui.painter().layout_no_wrap(tr!("Обновить Pilot", "Update Pilot").to_owned(), FontId::proportional(13.0), ui.visuals().strong_text_color());
    ui.painter().galley(pos2(icon.x + ICON_SIZE / 2.0 + 8.0, rect.center().y - text.size().y / 2.0), text, Color32::WHITE);
    response
        .on_hover_text(trf!("Версия {version} скачана. Pilot перезапустится, вкладки останутся.", "Version {version} is downloaded. Pilot will restart, your tabs will stay."))
        .clicked()
}

/// Шестерёнка справа от архива: окно настроек.
fn settings_button(ui: &mut egui::Ui, open: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(TAB_HEIGHT), Sense::click());
    if open || response.hovered() {
        ui.painter().rect_filled(rect, 8.0, TAB_HOVERED);
    }
    paint_icon(ui, rect.center(), Icon::Gear, ui.visuals().weak_text_color());
    response.on_hover_text(keys::with_hint(tr!("Настройки", "Settings"), keys::Action::OpenSettings)).clicked()
}

/// Кнопка архива внизу сайдбара: коробка и сколько в ней вкладок.
fn archive_button(ui: &mut egui::Ui, open: bool, count: usize) -> bool {
    let font = FontId::proportional(12.0);
    let color = ui.visuals().weak_text_color();
    let label = (count > 0).then(|| ui.painter().layout_no_wrap(count.to_string(), font, color));
    let width = TAB_HEIGHT + label.as_ref().map_or(0.0, |galley| galley.size().x + 2.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, TAB_HEIGHT), Sense::click());
    if open || response.hovered() {
        ui.painter().rect_filled(rect, 8.0, TAB_HOVERED);
    }
    let center = pos2(rect.left() + TAB_HEIGHT / 2.0, rect.center().y);
    paint_icon(ui, center, Icon::Archive, color);
    if let Some(galley) = label {
        let at = pos2(center.x + ICON_SIZE / 2.0 + 3.0, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, color);
    }
    response.on_hover_text(tr!("Архив", "Archive")).clicked()
}

/// Строка архива: значок сайта, заголовок, сайт и когда убрана.
fn archive_entry(
    ui: &mut egui::Ui,
    tab: &Archived,
    now: u64,
    site_icons: &HashMap<String, Option<TextureHandle>>,
    missing_icons: &mut Vec<String>,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), LAUNCHER_ROW), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 8.0, TAB_ACTIVE);
    }
    let site = history::host(&tab.url);
    let glyph = pos2(rect.left() + 16.0, rect.center().y);
    let weak = ui.visuals().weak_text_color();
    let strong = ui.visuals().strong_text_color();
    match site_icons.get(site) {
        Some(Some(texture)) => {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), Rect::from_center_size(glyph, Vec2::splat(ICON_SIZE)), uv, Color32::WHITE);
        }
        known => {
            if known.is_none() && !missing_icons.contains(&tab.url) {
                missing_icons.push(tab.url.clone());
            }
            paint_icon(ui, glyph, Icon::History, weak);
        }
    }
    let detail = format!("{} · {}", site.trim_start_matches("www."), tidy::ago(tab.at, now));
    let detail = ui.painter().layout_no_wrap(detail, FontId::proportional(12.5), weak);
    let detail_x = rect.right() - 12.0 - detail.size().x;
    let title_x = rect.left() + 36.0;
    let title = if tab.title.is_empty() { &tab.url } else { &tab.title };
    let title = ui.painter().layout_job(single_line(title, detail_x - 16.0 - title_x, strong));
    ui.painter().galley(pos2(title_x, rect.center().y - title.size().y / 2.0), title, strong);
    ui.painter().galley(pos2(detail_x, rect.center().y - detail.size().y / 2.0), detail, weak);
    response.clicked()
}

fn tab_title(page: &PageState) -> &str {
    if !page.title.is_empty() {
        &page.title
    } else if !page.url.is_empty() {
        &page.url
    } else {
        tr!("Новая вкладка", "New tab")
    }
}

fn single_line(text: &str, width: f32, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat::simple(FontId::proportional(14.0), color),
    );
    job.wrap = TextWrapping {
        max_width: width.max(0.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    job
}

/// Динамик с двумя волнами: на вкладке играет звук.
fn paint_speaker(ui: &egui::Ui, c: Pos2, scale: f32, color: Color32) {
    let painter = ui.painter();
    let at = |x: f32, y: f32| c + vec2(x, y) * scale;
    painter.rect_filled(Rect::from_min_max(at(-6.0, -1.8), at(-3.4, 1.8)), 0.5, color);
    painter.add(Shape::convex_polygon(vec![at(-3.6, -1.8), at(-0.6, -4.6), at(-0.6, 4.6), at(-3.6, 1.8)], color, Stroke::NONE));
    for radius in [2.6, 5.2] {
        let points = (0..=8)
            .map(|step| at(-0.2, 0.0) + radius * scale * Vec2::angled(emath::lerp(-0.9..=0.9, step as f32 / 8.0)))
            .collect();
        painter.add(Shape::line(points, Stroke::new(1.2 * scale, color)));
    }
}

fn paint_cross(ui: &egui::Ui, center: egui::Pos2, half: f32, stroke: Stroke) {
    let painter = ui.painter();
    painter.line_segment([center + vec2(-half, -half), center + vec2(half, half)], stroke);
    painter.line_segment([center + vec2(-half, half), center + vec2(half, -half)], stroke);
}

/// Шрифты для письменностей вне встроенных (CJK, арабский, индийские…): файл читается
/// только при первой встрече такого символа, старт от этого не замедляется.
pub fn install_font_fallback(ctx: &egui::Context) {
    let loaded: Mutex<HashMap<PathBuf, Option<FontData>>> = Mutex::default();
    let provider = move |request: &egui::FallbackRequest<'_>| {
        let path = platform::fallback_font(request.cluster.chars().next()?);
        let mut loaded = loaded.lock().unwrap();
        let data = loaded
            .entry(path.clone())
            .or_insert_with(|| std::fs::read(&path).ok().map(FontData::from_owned))
            .clone()?;
        Some(FontInsert::new(&path.to_string_lossy(), data, Vec::new()))
    };
    ctx.add_font_provider(Arc::new(provider));
}

/// Панель новой вкладки: что введено и какая подсказка выбрана.
/// Строка поиска по странице.
#[derive(Default)]
struct FindBar {
    query: String,
    /// Текущее совпадение (с 1) и сколько всего; `None` — ещё не искали.
    result: Option<(i32, i32)>,
    /// Взять клавиатуру и выделить текст (Ctrl+F).
    focus: bool,
    select_all: bool,
    /// Клавиатура ушла странице.
    release: bool,
    focused: bool,
}

#[derive(Default)]
struct Launcher {
    query: String,
    selected: usize,
    /// Выбранное откроется рядом с активной вкладкой, в разделении (Ctrl+\).
    beside: bool,
}

enum Glyph {
    Icon(Icon),
    Tab(TabId),
}

struct Suggestion {
    glyph: Glyph,
    title: String,
    detail: String,
    command: Command,
}

/// Подсказки панели новой вкладки: адрес или поиск, открытые вкладки с этим текстом, история.
fn suggestions(query: &str, view: &TabsView, history: &History, archive: &Archive) -> Vec<Suggestion> {
    let text = query.trim();
    let mut items = Vec::new();
    let open = |url: String| Command::Open { url, background: false, opener: None };
    let search = |text: &str| Suggestion {
        glyph: Glyph::Icon(Icon::Search),
        title: text.to_owned(),
        detail: trf!("Поиск {}", "Search with {}", settings::search().name()),
        command: open(format!("{}{}", settings::search().query_url(), percent_encode(text))),
    };
    match resolve_input(text) {
        None => return items,
        Some(url) if url.starts_with(settings::search().query_url()) => items.push(search(text)),
        Some(url) => {
            items.push(Suggestion { glyph: Glyph::Icon(Icon::Forward), title: url.clone(), detail: tr!("Открыть", "Open").to_owned(), command: open(url) });
            items.push(search(text));
        }
    }
    let needle = text.to_lowercase();
    let matches = |tab: &&TabInfo| {
        tab.page.title.to_lowercase().contains(&needle) || tab.page.url.to_lowercase().contains(&needle)
    };
    items.extend(view.tabs.iter().filter(matches).take(LAUNCHER_TABS).map(|tab| Suggestion {
        glyph: Glyph::Tab(tab.id),
        title: tab_title(&tab.page).to_owned(),
        detail: tr!("Перейти на вкладку", "Switch to tab").to_owned(),
        command: Command::Select(tab.id),
    }));
    // Уже открытые адреса подсказаны вкладками.
    let hits = history.search(text, LAUNCHER_HISTORY + view.tabs.len());
    items.extend(
        hits.into_iter()
            .filter(|entry| !view.tabs.iter().any(|tab| tab.page.url == entry.url))
            .take(LAUNCHER_HISTORY)
            .map(|entry| Suggestion {
                glyph: Glyph::Icon(Icon::History),
                title: if entry.title.is_empty() { entry.url.clone() } else { entry.title.clone() },
                detail: if archive.contains(&entry.url) {
                    tr!("Из архива", "From the archive").to_owned()
                } else {
                    history::host(&entry.url).trim_start_matches("www.").to_owned()
                },
                command: open(entry.url.clone()),
            }),
    );
    items
}

#[derive(Clone, Copy)]
enum Icon {
    Sidebar,
    Back,
    Forward,
    Reload,
    Stop,
    Search,
    History,
    Archive,
    Shield,
    Gear,
    Download,
    Up,
    Down,
    Lock,
    Unlock,
    Info,
}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Archive,
    Downloads,
    Settings,
    Passwords,
    Extensions,
}

/// «Сохранить пароль?» — что показать (сам пароль остаётся в `Shell`).
#[derive(Clone, Debug, PartialEq)]
pub struct SaveOffer {
    pub id: u64,
    pub origin: String,
    pub username: String,
    pub update: bool,
}

/// Подсказка входов под полем страницы: поле — доли области страницы.
#[derive(Clone, Debug, PartialEq)]
pub struct FillMenu {
    pub tab: TabId,
    pub origin: String,
    pub field: Rect,
    pub items: Vec<PasswordKey>,
}

/// Сохранённый вход в панели; пароль — только если показан (после проверки Windows).
#[derive(Clone, PartialEq)]
pub struct PasswordEntry {
    pub key: PasswordKey,
    pub revealed: Option<String>,
}

#[derive(Clone, Default, PartialEq)]
pub struct PasswordsView {
    pub entries: Vec<PasswordEntry>,
    /// Сайты, где сохранять не предлагаем.
    pub never: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum WindowButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Кнопки окна в правом краю строки, как в Windows: во всю её высоту, «закрыть» краснеет.
fn window_button(ui: &mut egui::Ui, rect: Rect, button: WindowButton) -> bool {
    let response = ui.interact(rect, Id::unique(("window-button", button as u8)), Sense::click());
    let close = button == WindowButton::Close;
    let hovered = response.hovered();
    if hovered {
        let fill = if close { Color32::from_rgb(196, 43, 28) } else { TAB_HOVERED };
        ui.painter().rect_filled(rect, 0.0, fill);
    }
    let color = if hovered && close { Color32::WHITE } else { ui.visuals().widgets.inactive.fg_stroke.color };
    let stroke = Stroke::new(1.0, color);
    let c = rect.center();
    let painter = ui.painter();
    match button {
        WindowButton::Minimize => {
            painter.line_segment([c + vec2(-5.0, 0.0), c + vec2(5.0, 0.0)], stroke);
        }
        WindowButton::Maximize => {
            painter.rect_stroke(Rect::from_center_size(c, Vec2::splat(9.0)), 1.5, stroke, egui::StrokeKind::Middle);
        }
        WindowButton::Restore => {
            let front = Rect::from_center_size(c + vec2(-1.0, 1.0), Vec2::splat(7.5));
            painter.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Middle);
            let back = front.translate(vec2(2.5, -2.5));
            painter.line_segment([pos2(back.left(), front.top()), back.left_top()], stroke);
            painter.line_segment([back.left_top(), back.right_top()], stroke);
            painter.line_segment([back.right_top(), back.right_bottom()], stroke);
            painter.line_segment([back.right_bottom(), pos2(front.right(), back.bottom())], stroke);
        }
        WindowButton::Close => paint_cross(ui, c, 4.5, stroke),
    }
    response.clicked()
}

/// Сайт (без `www.`) и название страницы для строки адреса.
fn address_parts(page: &PageState) -> (String, String) {
    let url = page.url.trim();
    let site = match url.split_once("://") {
        Some(("file", path)) => path.rsplit('/').next().unwrap_or(path).to_owned(),
        Some((_, rest)) => {
            let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
            host.strip_prefix("www.").unwrap_or(host).to_owned()
        }
        None => url.to_owned(),
    };
    let title = page.title.trim();
    let title = if title == url || title == site { "" } else { title };
    (site, title.to_owned())
}

fn icon_button(ui: &mut egui::Ui, icon: Icon, enabled: bool) -> (bool, Rect) {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(ICON_BUTTON_SIZE, ICON_BUTTON_SIZE), sense);
    let visuals = if enabled {
        ui.style().interact(&response)
    } else {
        &ui.visuals().widgets.noninteractive
    };
    let color = if enabled { visuals.fg_stroke.color } else { DISABLED };
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, visuals.bg_fill);
    }

    paint_icon(ui, rect.center(), icon, color);
    (enabled && response.clicked(), rect)
}

/// Значки рисуем линиями: стрелок нет в шрифтах egui, а на системные полагаться нельзя.
fn paint_icon(ui: &egui::Ui, c: Pos2, icon: Icon, color: Color32) {
    let painter = ui.painter();
    let stroke = Stroke::new(1.6, color);
    let line = |from: Vec2, to: Vec2| painter.line_segment([c + from, c + to], stroke);
    match icon {
        Icon::Back | Icon::Forward => {
            let x = if matches!(icon, Icon::Back) { 1.0 } else { -1.0 };
            line(vec2(-6.0 * x, 0.0), vec2(6.0 * x, 0.0));
            line(vec2(-6.0 * x, 0.0), vec2(-1.0 * x, -5.0));
            line(vec2(-6.0 * x, 0.0), vec2(-1.0 * x, 5.0));
        }
        Icon::Stop => paint_cross(ui, c, 5.0, stroke),
        Icon::Up | Icon::Down => {
            let y = if matches!(icon, Icon::Up) { 1.0 } else { -1.0 };
            painter.add(Shape::line(vec![c + vec2(-5.0, 2.5 * y), c + vec2(0.0, -2.5 * y), c + vec2(5.0, 2.5 * y)], stroke));
        }
        Icon::Sidebar => {
            let frame = Rect::from_center_size(c, vec2(14.0, 11.0));
            let thin = Stroke::new(1.3, color);
            painter.rect_stroke(frame, 2.0, thin, egui::StrokeKind::Middle);
            painter.line_segment([pos2(frame.left() + 4.5, frame.top()), pos2(frame.left() + 4.5, frame.bottom())], thin);
        }
        Icon::Reload => {
            // Дуга по часовой стрелке с разрывом справа сверху, на конце — наконечник.
            let radius = 5.5;
            let start = -0.05 * TAU;
            let end = start + 0.78 * TAU;
            let points = (0..=24)
                .map(|step| c + radius * Vec2::angled(emath::lerp(start..=end, step as f32 / 24.0)))
                .collect();
            painter.add(Shape::line(points, stroke));
            let tip = c + radius * Vec2::angled(end);
            let along = Vec2::angled(end + TAU / 4.0);
            let out = Vec2::angled(end);
            painter.add(Shape::convex_polygon(vec![tip + along * 4.2, tip - out * 3.6, tip + out * 3.6], color, Stroke::NONE));
        }
        Icon::History => {
            painter.circle_stroke(c, 6.0, Stroke::new(1.4, color));
            let thin = Stroke::new(1.4, color);
            painter.line_segment([c, c + vec2(0.0, -3.8)], thin);
            painter.line_segment([c, c + vec2(2.8, 1.6)], thin);
        }
        Icon::Shield => {
            let thin = Stroke::new(1.4, color);
            let points = vec![
                c + vec2(0.0, -7.0),
                c + vec2(6.0, -4.5),
                c + vec2(5.5, 1.5),
                c + vec2(3.0, 5.0),
                c + vec2(0.0, 7.0),
                c + vec2(-3.0, 5.0),
                c + vec2(-5.5, 1.5),
                c + vec2(-6.0, -4.5),
            ];
            painter.add(Shape::closed_line(points, thin));
        }
        Icon::Archive => {
            // Коробка: крышка шире ящика, на ящике — ручка.
            let thin = Stroke::new(1.3, color);
            painter.rect_stroke(Rect::from_center_size(c + vec2(0.0, -4.0), vec2(13.0, 3.5)), 1.0, thin, egui::StrokeKind::Middle);
            painter.rect_stroke(Rect::from_center_size(c + vec2(0.0, 2.0), vec2(11.0, 8.0)), 1.0, thin, egui::StrokeKind::Middle);
            painter.line_segment([c + vec2(-2.0, 0.5), c + vec2(2.0, 0.5)], thin);
        }
        Icon::Download => {
            // Стрелка вниз в лоток.
            let thin = Stroke::new(1.5, color);
            painter.line_segment([c + vec2(0.0, -6.5), c + vec2(0.0, 2.5)], thin);
            painter.line_segment([c + vec2(-3.5, -1.0), c + vec2(0.0, 2.5)], thin);
            painter.line_segment([c + vec2(3.5, -1.0), c + vec2(0.0, 2.5)], thin);
            painter.add(Shape::line(vec![c + vec2(-6.0, 3.0), c + vec2(-6.0, 6.0), c + vec2(6.0, 6.0), c + vec2(6.0, 3.0)], thin));
        }
        Icon::Gear => {
            // Восемь зубцов вокруг кольца.
            let thin = Stroke::new(1.4, color);
            painter.circle_stroke(c, 4.6, thin);
            painter.circle_stroke(c, 1.8, thin);
            for tooth in 0..8 {
                let along = Vec2::angled(tooth as f32 * TAU / 8.0);
                painter.line_segment([c + along * 4.6, c + along * 7.0], Stroke::new(2.2, color));
            }
        }
        Icon::Lock | Icon::Unlock => {
            // Корпус и дужка; у открытого дужка поднята, левая ножка выходит из корпуса.
            let thin = Stroke::new(1.4, color);
            let body = Rect::from_center_size(c + vec2(0.0, 2.5), vec2(10.0, 7.5));
            painter.rect_stroke(body, 1.5, thin, egui::StrokeKind::Middle);
            let open = matches!(icon, Icon::Unlock);
            let top = c + vec2(0.0, if open { -5.5 } else { -3.0 });
            let points: Vec<Pos2> = (0..=12).map(|step| top + 3.0 * Vec2::angled(TAU / 2.0 + step as f32 / 12.0 * TAU / 2.0)).collect();
            painter.add(Shape::line(points, thin));
            painter.line_segment([top + vec2(3.0, 0.0), pos2(top.x + 3.0, body.top())], thin);
            if !open {
                painter.line_segment([top + vec2(-3.0, 0.0), pos2(top.x - 3.0, body.top())], thin);
            }
        }
        Icon::Info => {
            painter.circle_stroke(c, 6.0, Stroke::new(1.3, color));
            painter.circle_filled(c + vec2(0.0, -2.8), 0.9, color);
            painter.line_segment([c + vec2(0.0, -0.8), c + vec2(0.0, 3.5)], Stroke::new(1.4, color));
        }
        Icon::Search => {
            let lens = c + vec2(-1.5, -1.5);
            painter.circle_stroke(lens, 4.5, stroke);
            line(vec2(1.7, 1.7), vec2(6.0, 6.0));
        }
    }
}

/// Превращает ввод в URL. Неизвестные схемы (`javascript:`, `data:`) уходят в поиск:
/// из адресной строки они выполнились бы в контексте открытой страницы.
pub fn resolve_input(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let has_allowed_scheme = ["http://", "https://", "file://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme));
    if has_allowed_scheme || lower == "about:blank" {
        return Some(text.to_owned());
    }
    if !text.contains(char::is_whitespace) {
        if let Some(scheme) = scheme_for_host(text) {
            return Some(format!("{scheme}://{text}"));
        }
    }
    Some(format!("{}{}", settings::search().query_url(), percent_encode(text)))
}

fn scheme_for_host(text: &str) -> Option<&'static str> {
    let authority = text.split(['/', '?', '#']).next()?;
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if port.is_some_and(|port| port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    if host.eq_ignore_ascii_case("localhost") || host.parse::<Ipv4Addr>().is_ok() {
        return Some("http");
    }
    let valid_label = |label: &str| {
        !label.is_empty() && label.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    let top_level = host.rsplit('.').next()?;
    let is_domain = host.contains('.')
        && host.split('.').all(valid_label)
        && top_level.chars().count() >= 2
        && !top_level.bytes().all(|b| b.is_ascii_digit());
    is_domain.then_some("https")
}

fn percent_encode(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, byte| {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
        out
    })
}

/// Значок загрузки вкладки — как `egui::Spinner`, но тот просит новый кадр окна немедленно;
/// такому значку хватает 60 кадров в секунду.
fn loading_mark(ui: &egui::Ui, rect: Rect) {
    ui.ctx().request_repaint_after_secs(1.0 / 60.0);
    let radius = rect.height().min(rect.width()) / 2.0 - 2.0;
    let points = (radius.round() as u32).clamp(8, 128);
    let time = ui.input(|input| input.time);
    let start = time * std::f64::consts::TAU;
    let end = start + 240f64.to_radians() * time.sin();
    let arc = (0..=points)
        .map(|i| {
            let (sin, cos) = emath::lerp(start..=end, f64::from(i) / f64::from(points)).sin_cos();
            rect.center() + radius * vec2(cos as f32, sin as f32)
        })
        .collect();
    ui.painter().add(Shape::line(arc, Stroke::new(3.0, ui.visuals().strong_text_color())));
}

#[cfg(test)]
mod tests {
    use super::{DropLine, History, Tuning, favorite_drop, resolve_input, suggestions};
    use crate::shared::engine::{Command, PageState, TabInfo, TabsView};

    #[test]
    fn clock_offset_uses_signed_hours_and_minutes() {
        use super::{format_clock_offset, parse_clock_offset};
        for (minutes, text) in [
            (0, "+00:00"),
            (345, "+05:45"),
            (-30, "-00:30"),
            (5_256_000, "+87600:00"),
        ] {
            assert_eq!(format_clock_offset(minutes), text);
            assert_eq!(parse_clock_offset(text), Some(minutes));
        }
        assert_eq!(parse_clock_offset("−05:30"), Some(-330));
        for invalid in ["60", "+05:60", "+05:3", "--05:30", "+87600:01"] {
            assert_eq!(parse_clock_offset(invalid), None);
        }
    }

    #[test]
    fn favorite_drops() {
        use egui::{Rangef, Rect, pos2, vec2};
        // Ряды 2+1, плитки 40×40, ряды с шагом 50: [1, 2] на y 0..40, [3] на 50..90.
        let tile = |x: f32, y: f32| Rect::from_min_size(pos2(x, y), vec2(40.0, 40.0));
        let tiles = vec![vec![(1, tile(0.0, 0.0)), (2, tile(50.0, 0.0))], vec![(3, tile(0.0, 50.0))]];
        let width = Rangef::new(0.0, 90.0);
        let drop = |id, x, y| favorite_drop(&tiles, id, pos2(x, y), width, 100.0).0;
        assert_eq!(drop(9, 45.0, 20.0), [vec![1, 9, 2], vec![3]], "between tiles: into the row");
        assert_eq!(drop(9, 60.0, 70.0), [vec![1, 2], vec![3, 9]], "after the lone tile");
        assert_eq!(drop(9, 20.0, 2.0), [vec![9], vec![1, 2], vec![3]], "top edge: new row above");
        assert_eq!(drop(9, 20.0, 45.0), [vec![1, 2], vec![9], vec![3]], "gap between rows: new row");
        assert_eq!(drop(9, 20.0, 95.0), [vec![1, 2], vec![3], vec![9]], "below all: new last row");
        assert_eq!(drop(3, 20.0, 2.0), [vec![3], vec![1, 2]], "own tile up: 1+2");
        assert_eq!(drop(1, 60.0, 70.0), [vec![2], vec![3, 1]], "own tile down: 1+2");
        assert_eq!(drop(2, 70.0, 20.0), [vec![1, 2], vec![3]], "own place: no change");
        let full = vec![vec![(1, tile(0.0, 0.0)), (2, tile(30.0, 0.0)), (4, tile(60.0, 0.0))]];
        let rows = favorite_drop(&full, 9, pos2(35.0, 25.0), width, 50.0).0;
        assert_eq!(rows, [vec![1, 2, 4], vec![9]], "full row: new row below");
        let (rows, line) = favorite_drop(&[], 9, pos2(10.0, 10.0), width, 52.0);
        assert_eq!(rows, [vec![9]]);
        assert!(matches!(line, DropLine::Across(..)));
    }

    #[test]
    fn panes_share_the_width() {
        use super::{PANE_MIN_WIDTH, SPLIT_GAP, pane_rects};
        use egui::{Rect, pos2, vec2};
        let area = Rect::from_min_size(pos2(100.0, 40.0), vec2(1000.0 + SPLIT_GAP, 600.0));
        assert_eq!(pane_rects(area, &[1.0]), [area], "one tab: the whole area");
        let panes = pane_rects(area, &[0.5, 0.5]);
        assert_eq!((panes[0].left(), panes[0].width(), panes[1].width(), panes[1].right()), (100.0, 500.0, 500.0, area.right()));
        assert_eq!(panes[1].left() - panes[0].right(), SPLIT_GAP);
        assert!(panes.iter().all(|pane| pane.y_range() == area.y_range()));
        let panes = pane_rects(area, &[0.7, 0.3]);
        assert_eq!((panes[0].width(), panes[1].width()), (700.0, 300.0));
        // Узкая панель — не уже минимума, за счёт широкой.
        let panes = pane_rects(area, &[0.95, 0.05]);
        assert_eq!((panes[0].width(), panes[1].width()), (1000.0 - PANE_MIN_WIDTH, PANE_MIN_WIDTH));
        // Места нет и на минимум — поровну; панели не перекрываются и не выходят из области.
        let narrow = Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 600.0));
        let panes = pane_rects(narrow, &[0.8, 0.1, 0.05, 0.05]);
        assert_eq!(panes.len(), 4);
        assert!(panes.windows(2).all(|pair| (pair[1].left() - pair[0].right() - SPLIT_GAP).abs() < 0.01));
        assert!(panes.iter().all(|pane| pane.width() > 60.0 && narrow.contains_rect(*pane)), "{panes:?}");
    }

    #[test]
    fn launcher_suggestions() {
        let tab = |id, url: &str, title: &str| TabInfo {
            id,
            page: PageState { url: url.into(), title: title.into(), ..Default::default() },
            pinned: false,
            favorite: false,
            row_start: false,
            away: false,
            sound: false,
            sleeping: false,
            used: 0,
            private: false,
            space: 0,
        };
        let view = TabsView {
            tabs: vec![tab(1, "https://example.com/", "Example Domain"), tab(2, "https://rust-lang.org/", "Rust")],
            active: Some(1),
            ..Default::default()
        };
        let mut history = History::default();
        history.visit("https://example.com/");
        history.visit("https://www.rust-lang.org/learn");
        history.retitle("https://www.rust-lang.org/learn", "Learn Rust");
        let archive = super::Archive::default();
        let commands = |query| suggestions(query, &view, &history, &archive).into_iter().map(|item| item.command).collect::<Vec<_>>();
        let open = |url: &str| Command::Open { url: url.into(), background: false, opener: None };
        assert!(commands("   ").is_empty());
        assert_eq!(commands("rust book"), [open("https://duckduckgo.com/?q=rust%20book")]);
        assert_eq!(
            commands("example.com"),
            [open("https://example.com"), open("https://duckduckgo.com/?q=example.com"), Command::Select(1)]
        );
        assert_eq!(commands("RUST")[1..], [Command::Select(2), open("https://www.rust-lang.org/learn")]);
    }

    #[test]
    fn blend_window_is_centered() {
        let tuning = |blend| Tuning { blend, ..Tuning::default() };
        let narrow = tuning(0.6);
        assert_eq!(narrow.blend_at(0.0), 0.0);
        assert_eq!(narrow.blend_at(0.2), 0.0, "before the window: only «before»");
        assert_eq!(narrow.blend_at(0.5), 0.5);
        assert_eq!(narrow.blend_at(0.8), 1.0, "after the window: only «after»");
        assert!(narrow.blend_at(0.4) < narrow.blend_at(0.6));
        assert_eq!(tuning(0.0).blend_at(0.49), 0.0);
        assert_eq!(tuning(0.0).blend_at(0.5), 1.0);
        assert_eq!(tuning(1.0).blend_at(1.0), 1.0);
    }

    #[test]
    fn sharpen_only_at_the_end() {
        let tuning = Tuning { sharpen: 0.3, ..Tuning::default() };
        assert_eq!(tuning.sharpen_at(0.69), 0.0);
        assert!(tuning.sharpen_at(0.85) > 0.0 && tuning.sharpen_at(0.85) < 1.0);
        assert_eq!(tuning.sharpen_at(1.0), 1.0);
        assert_eq!(Tuning { sharpen: 0.0, ..tuning }.sharpen_at(1.0), 0.0);
    }

    fn resolved(input: &str) -> String {
        resolve_input(input).unwrap()
    }

    #[test]
    fn keeps_urls() {
        assert_eq!(resolved(" https://a.io/x "), "https://a.io/x");
        assert_eq!(resolved("about:blank"), "about:blank");
    }

    #[test]
    fn completes_hosts() {
        assert_eq!(resolved("example.com/a?b=1"), "https://example.com/a?b=1");
        assert_eq!(resolved("пример.рф"), "https://пример.рф");
        assert_eq!(resolved("localhost:3000"), "http://localhost:3000");
        assert_eq!(resolved("192.168.0.1"), "http://192.168.0.1");
    }

    #[test]
    fn searches_everything_else() {
        assert_eq!(resolved("rust book"), "https://duckduckgo.com/?q=rust%20book");
        assert_eq!(resolved("1.5"), "https://duckduckgo.com/?q=1.5");
        assert!(resolved("user@example.com").contains("?q="));
    }

    #[test]
    fn never_runs_script_schemes() {
        for input in [
            "javascript:alert(1)",
            "JavaScript:alert.call(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:x",
        ] {
            assert!(resolved(input).starts_with("https://duckduckgo.com/?q="), "{input}");
        }
    }

    #[test]
    fn ignores_blank_input() {
        assert_eq!(resolve_input("   "), None);
    }
}
