//! Сторона CEF: вкладки, их состояние и команды к ним.
//! Все обработчики выполняются на UI-потоке внутри `do_message_loop_work`.

use super::keys;
use super::osr::{self, Osr};
use super::session::{Pin, SavedSpace, SavedTab, Session};
use super::downloads;
use super::permissions;
use super::settings::Settings;
use super::shield::Verdict;
use cef::*;
use std::collections::HashMap;
use std::ffi::c_int;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use winit::event_loop::EventLoopProxy;

const CLOSED_HISTORY: usize = 20;
const FAVICON_SIZE: u32 = 64;

const EVENTFLAG_SHIFT_DOWN: u32 = 2;
const EVENTFLAG_CONTROL_DOWN: u32 = 4;
const EVENTFLAG_ALT_DOWN: u32 = 8;

pub type TabId = u64;
pub type SpaceId = u32;

/// Пространство (как в Arc): свои закреплённые и обычные вкладки, избранное общее.
#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    pub id: SpaceId,
    pub name: String,
    /// Номер цвета (`ui::SPACE_COLORS`), 0 — без цвета.
    pub color: u8,
    pub site_time_offset_minutes: i32,
}

/// Имя первого пространства и пространства по умолчанию.
pub const FIRST_SPACE: super::i18n::Text = super::i18n::Text::new("Основное", "Main");

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// В активной вкладке; без вкладок открывает новую.
    Go(String),
    Open {
        url: String,
        background: bool,
        opener: Option<TabId>,
    },
    NewWindow(Option<SpaceId>),
    OpenExtensions(egui::Rect),
    RunExtension { tab: TabId, id: String, anchor: egui::Rect },
    InstallExtension(String),
    ExtensionInstallFinished(bool),
    /// Панель новой вкладки по центру окна: вкладка появится после ввода.
    NewTab,
    Select(TabId),
    /// `usize::MAX` — последняя.
    SelectIndex(usize),
    SelectOffset(isize),
    /// В раздел `section`, на место `index` в нём.
    Move {
        id: TabId,
        section: Section,
        index: usize,
    },
    /// В избранное: `rows` — ряды плиток после перемещения, `id` в одном из них.
    Arrange { id: TabId, rows: Vec<Vec<TabId>> },
    /// В конец раздела (избранное, закреплённые) или в начало обычных.
    Place(TabId, Section),
    TogglePin,
    /// К вкладке, где играет звук; их несколько — к следующей (Ctrl+Shift+M).
    SelectSounding,
    /// Закреплённой или избранной: её адресом становится текущий.
    Repin(TabId),
    /// Закреплённую или избранную — обратно на её адрес.
    GoPinned(TabId),
    /// Ссылка или файл извне: Pilot запущен с адресом (браузер по умолчанию, `default_browser`).
    OpenExternal(String),
    /// Зарегистрировать Pilot в Windows и открыть её выбор браузера по умолчанию.
    MakeDefaultBrowser,
    /// Проверить, нет ли новой версии Pilot (`update`).
    CheckUpdate,
    /// Закрыться и поставить скачанное обновление; установщик запустит Pilot снова.
    InstallUpdate,
    /// Через сколько часов использования убирать вкладки в архив; 0 — не убирать.
    SetTidyHours(u32),
    /// Блокировщик рекламы везде.
    SetAdblock(bool),
    /// Окно настроек (Ctrl+,, шестерёнка внизу сайдбара).
    OpenSettings,
    /// Новые настройки из окна: что изменилось, то и применяется.
    UpdateSettings(Box<Settings>),
    ClearData(ClearData),
    /// Ответ на вопрос страницы о разрешении (`permissions::Ask::id`).
    AnswerPermission(u64, super::permissions::Answer),
    /// Загрузки: панель, отменить идущую (номер Chromium), открыть файл, показать в папке,
    /// убрать законченные из списка, выбрать папку.
    OpenDownloads,
    CancelDownload(u32),
    OpenFile(std::path::PathBuf),
    ShowFile(std::path::PathBuf),
    DragFile(std::path::PathBuf),
    ClearDownloads,
    ChooseDownloadFolder,
    /// Сохранить cookies в `cookies.txt`: все или сайта этого адреса.
    ExportCookies(Option<String>),
    /// Пароли: панель; подставить вход в поле страницы (подсказка под полем); ответ на «Сохранить
    /// пароль?»; показать, скрыть, скопировать, удалить (показ и копирование — после проверки
    /// Windows); сайт из «Никогда не сохранять» — обратно; импорт и экспорт CSV; удалить CSV после
    /// импорта.
    OpenPasswords,
    FillPassword { tab: TabId, key: super::passwords::Key },
    AnswerSavePassword(u64, SaveAnswer),
    RevealPassword(super::passwords::Key),
    HidePasswords,
    CopyPassword(super::passwords::Key),
    DeletePassword(super::passwords::Key),
    ForgetNever(String),
    ImportPasswords,
    ExportPasswords,
    DeleteImportFile(std::path::PathBuf),
    /// Решение по сайту (карточка сайта, настройки): `None` — забыть (спросить снова); `once` —
    /// только пока сайт открыт.
    SetPermission { origin: String, kind: &'static str, allow: Option<bool>, once: bool },
    /// Сертификат активной страницы — в окне Windows.
    ShowCertificate,
    /// Инкогнито (Ctrl+Shift+N): войти — окно показывает только приватные вкладки, обычные
    /// спрятаны и живут; выйти — приватные закрываются, их данные стираются.
    TogglePrivate,
    /// Ссылку — в приватную вкладку (меню ссылки), окно — в инкогнито.
    OpenPrivate(String),
    /// Поиск по странице (Ctrl+F): строка поиска поверх страницы, клавиатура — ей.
    Find,
    /// Искать в активной вкладке и выделить совпадение: тот же текст — следующее (Enter),
    /// новый — ближайшее. Пустой текст — снять подсветку.
    FindText { text: String, forward: bool },
    /// F3, Shift+F3 (Ctrl+G, Ctrl+Shift+G): следующее или предыдущее совпадение.
    FindAgain(bool),
    /// Закрыть строку поиска (Esc, ✕): выделенным остаётся текущее совпадение, как в Chrome.
    FindClose,
    /// Масштаб страницы: 1 — крупнее, -1 — мельче, 0 — обычный (Ctrl+=, Ctrl+-, Ctrl+0).
    Zoom(i8),
    /// Адрес активной страницы — в буфер обмена (Ctrl+Shift+C).
    CopyUrl,
    /// Инструменты разработчика (F12, Ctrl+Shift+I): `None` — активной вкладки; иначе вкладки и
    /// элемент под точкой страницы (DIP), «Просмотреть код» в меню страницы.
    DevTools(Option<(TabId, i32, i32)>),
    /// Текст в буфер обмена, с подсказкой «Скопировано».
    CopyText(String),
    /// Изображение со страницы вкладки — картинкой в буфер обмена (меню страницы).
    CopyImage(TabId, String),
    /// Правка в странице (меню страницы): в фрейме с фокусом.
    Edit(EditAction),
    ReloadTab(TabId),
    /// Закрыть все обычные вкладки, кроме этой.
    CloseOthers(TabId),
    /// Закрыть обычные вкладки ниже этой.
    CloseBelow(TabId),
    /// Пространства: перейти (по номеру — Alt+1…9, `usize::MAX` — последнее; соседнее —
    /// Ctrl+Alt+←/→), создать, переименовать, сменить цвет, удалить (его вкладки — в архив),
    /// перенести вкладку в пространство.
    SelectSpace(SpaceId),
    SelectSpaceIndex(usize),
    SelectSpaceOffset(isize),
    NewSpace,
    RenameSpace(SpaceId, String),
    SetSpaceColor(SpaceId, u8),
    SetSpaceClock(SpaceId, i32),
    DeleteSpace(SpaceId),
    MoveToSpace(TabId, SpaceId),
    /// Разделение (вкладки рядом в окне): вкладку — рядом с активной; адрес — новой вкладкой рядом;
    /// панель новой вкладки, чей выбор откроется рядом (Ctrl+\); вынуть вкладку из разделения
    /// (`None` — активную, Ctrl+Shift+\); разъединить всё разделение вкладки; доли ширины панелей
    /// текущего разделения (тянут зазор).
    SplitWith(TabId),
    OpenBeside(String),
    NewTabBeside,
    Unsplit(Option<TabId>),
    UnsplitAll(TabId),
    ResizeSplit(Vec<f32>),
    /// Блокировщик на сайте (`tidy::site`): `false` — сайт в исключениях.
    SetAdblockSite(String, bool),
    ToggleSidebar,
    /// `None` — активная.
    Close(Option<TabId>),
    ReopenClosed,
    Back,
    Forward,
    Reload,
    Stop,
    FocusAddress,
    /// Клавиатура — странице (панель новой вкладки закрыта без выбора).
    FocusPage,
    /// Полноэкранный элемент страницы (видео) — обратно в окно.
    ExitFullscreen,
    /// Окно: кнопки и перетаскивание за пустые места интерфейса (заголовка у окна нет).
    Minimize,
    ToggleMaximize,
    CloseWindow,
    DragWindow,
}

/// Ответ на «Сохранить пароль?».
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SaveAnswer {
    Save,
    /// Больше не предлагать на этом сайте.
    Never,
    /// Закрыть: в этот раз не сохранять.
    Dismiss,
}

/// Что стереть (настройки → «Приватность»).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClearData {
    History,
    /// Cookies и данные сайтов: выход из всех аккаунтов.
    Cookies,
    Cache,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EditAction {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// Правый клик по странице: где и что под курсором. Меню рисует интерфейс (OSR: своего у CEF нет).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PageMenu {
    pub tab: TabId,
    /// Точка в области страницы, DIP.
    pub x: f32,
    pub y: f32,
    pub link: String,
    pub image: String,
    pub selection: String,
    pub editable: bool,
    /// `CM_EDITFLAG_*`: что можно сделать в поле.
    pub edit: i32,
}

pub enum AppEvent {
    Pump(i64),
    NewWindow(winit::window::WindowId, Option<SpaceId>),
    Repaint(winit::window::WindowId, Duration),
    ContextReady,
    TabsChanged,
    /// У вкладки появилась страница CEF (`on_after_created`): DevTools ей уже можно писать.
    BrowserReady(TabId),
    #[cfg(target_os = "windows")]
    ExtensionTabOpened(TabId),
    TabClosed(u64),
    /// Новый кадр страницы.
    RefreshWindows,
    PageFrame(TabId),
    /// Окно отпустили после перемещения: страницу — под итоговый размер.
    MoveEnded(winit::window::WindowId),
    WindowCommand(winit::window::WindowId, Command),
    /// Курсор над страницей вкладки.
    Cursor(TabId, egui::CursorIcon),
    /// Подсказка `title` под курсором; пустая — убрать.
    Tooltip(TabId, String),
    /// Страница вошла в полноэкранный режим (видео, `requestFullscreen`) или вышла.
    Fullscreen(TabId, bool),
    /// IME: сдвинулся набираемый текст, окно вариантов идёт за ним.
    ImeCaret(TabId),
    /// Страница начала перетаскивание (`Osr::take_drag`).
    StartDrag(TabId),
    /// Видеокарта потеряна (сброс драйвера, обновление, отключение); номер устройства.
    GpuLost(u64),
    /// Общие текстуры не открываются: страницы пересоздаём с кадрами в памяти.
    SharedTexturesFailed,
    /// Значок страницы и он же в PNG (для `favicons`); `None` — у страницы значка нет.
    Favicon(TabId, Option<(egui::ColorImage, Vec<u8>)>),
    /// Изображение для буфера обмена загружено (`Command::CopyImage`); `None` — не вышло.
    ImageCopied(Option<egui::ColorImage>),
    PageMenu(PageMenu),
    /// Вкладка уходит на новый адрес: скриптлеты блокировщика для него (`None` — никаких).
    Scriptlet(TabId, Option<String>),
    /// Страница сама уходит на адрес (`location.replace` через DevTools) — после скриптлетов,
    /// поставленных перед этим (первый переход попапа). Не `Page.navigate`: переход «от браузера»
    /// Chromium уводит в новую группу окон, и попап терял `window.opener`.
    Renavigate(TabId, String),
    /// DevTools зарегистрировал скрипт нового документа вкладки: его номер.
    ScriptletAdded(TabId, String),
    /// Блокировщик отклонил запрос страницы вкладки (`shield`).
    Blocked(TabId),
    /// Скрипт замера встал в документ вкладки: можно отдать ему стили скрытия рекламы.
    World(TabId),
    /// Новые классы и id на странице — для общих правил скрытия (`shield::generic_css`).
    Classes(TabId, Vec<String>, Vec<String>),
    /// Что слышно о звуке вкладки (`video::Hearing`): значок на вкладке; такую не убираем в архив.
    Sound(TabId, super::video::Heard),
    /// Страница пользуется камерой или микрофоном.
    MediaAccess(TabId, bool),
    /// Загрузка началась, продвинулась или закончилась.
    Download(TabId, super::downloads::Download),
    /// В окне выбора выбрана папка загрузок (`platform::pick_folder`).
    DownloadFolder(std::path::PathBuf),
    /// Cookies для экспорта собраны (`cookies::collect`): сайт (`None` — все) и они.
    CookiesCollected(Option<String>, Vec<super::cookies::Entry>),
    /// Экспорт cookies закончен: что сказать человеку.
    CookiesSaved(String),
    /// Страница просит разрешение: спросить человека (`Engine::answer`).
    Permission(super::permissions::Ask),
    /// Форма входа на странице вкладки (`passwords::Signal`).
    Password(TabId, super::passwords::Signal),
    /// Человек подтвердил (или нет) Windows Hello / паролем Windows: можно показать пароли.
    Verified(winit::window::WindowId, bool),
    /// Прочитан CSV для импорта паролей: файл и входы (с числом пропущенных строк) или ошибка.
    PasswordsRead(std::path::PathBuf, Result<(Vec<super::passwords::Login>, usize), String>),
    /// Экспорт паролей закончен: что сказать человеку.
    PasswordsSaved(String),
    /// Где видео на странице (`video::VideoRect`); `None` — видео нет.
    Video(TabId, Option<super::video::VideoRect>),
    /// Сообщения DevTools для страницы вкладки (замер видео, `video`).
    DevTools(TabId, Vec<String>),
    /// Замер раскладки страницы: «до» (`false`) или «после» смены размера окна.
    Layout(TabId, bool, super::video::Layout),
    /// Поиск по странице: номер текущего совпадения (с 1, 0 — нет) и сколько всего; `final_update` —
    /// Chromium досчитал (до этого число растёт).
    FindResult { tab: TabId, active: i32, count: i32, final_update: bool },
    Command(Command),
}

impl AppEvent {
    pub fn source_tab(&self) -> Option<TabId> {
        match self {
            #[cfg(target_os = "windows")]
            Self::ExtensionTabOpened(tab) => Some(*tab),
            Self::PageFrame(tab) | Self::ImeCaret(tab) | Self::StartDrag(tab) | Self::BrowserReady(tab) | Self::Blocked(tab) | Self::World(tab)
            | Self::Favicon(tab, _) | Self::Cursor(tab, _) | Self::Tooltip(tab, _)
            | Self::Fullscreen(tab, _) | Self::Scriptlet(tab, _) | Self::Renavigate(tab, _)
            | Self::ScriptletAdded(tab, _) | Self::Sound(tab, _) | Self::MediaAccess(tab, _)
            | Self::Download(tab, _) | Self::Password(tab, _) | Self::Video(tab, _)
            | Self::DevTools(tab, _) | Self::Classes(tab, _, _) | Self::Layout(tab, _, _)
            | Self::FindResult { tab, .. } => Some(*tab),
            Self::Permission(ask) => Some(ask.tab),
            Self::PageMenu(menu) => Some(menu.tab),
            Self::Command(Command::Open { opener, .. }) => *opener,
            Self::Command(Command::Close(tab)) => *tab,
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct PageState {
    pub url: String,
    pub title: String,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// Во вкладке начинала грузиться страница. Нет — вкладка открыта только ради файла: её
    /// закроем по окончании загрузки. `Browser::has_document` для этого не годится: CEF сбрасывает
    /// его на каждом переходе внутри страницы (`pushState`) до следующей полной загрузки.
    pub loaded: bool,
}

/// Сколько вкладок рядом в одном разделении, не больше.
pub const MAX_PANES: usize = 4;
/// Доля ширины панели, не меньше.
const MIN_PANE_SHARE: f32 = 0.05;

/// Сколько плиток избранного в ряду, не больше.
pub const FAVORITE_ROW: usize = 3;

/// Где начинаются ряды избранного: там, где ряд начат явно (`Pin::row`), и там, где полон предыдущий.
pub fn favorite_rows(flags: impl IntoIterator<Item = bool>) -> Vec<bool> {
    let mut len = 0;
    flags
        .into_iter()
        .enumerate()
        .map(|(i, flag)| {
            let start = i == 0 || flag || len == FAVORITE_ROW;
            len = if start { 1 } else { len + 1 };
            start
        })
        .collect()
}

/// Разделы списка вкладок, в этом порядке сверху вниз.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Favorite,
    Pinned,
    Normal,
}

#[derive(Clone)]
pub struct TabInfo {
    pub id: TabId,
    pub page: PageState,
    /// Избранное или закреплённая: выгружается, а не закрывается.
    pub pinned: bool,
    pub favorite: bool,
    /// Избранная, первая в своём ряду плиток.
    pub row_start: bool,
    /// Играет звук (`video::Hearing`); ставит `Shell`.
    pub sound: bool,
    /// Закреплённая ушла со своего адреса: вернётся на него после выгрузки или перезапуска.
    pub away: bool,
    /// Без страницы: восстановлена из сессии или выгружена. Проснётся при выборе.
    pub sleeping: bool,
    /// Когда была активной в последний раз (`tidy::Clock`).
    pub used: u64,
    /// Инкогнито: ни истории, ни сессии, ни значков на диске.
    pub private: bool,
    pub space: SpaceId,
}

/// Все вкладки режима окна (обычные или приватные) во всех пространствах; в сайдбаре — только
/// текущего пространства (`shows`).
#[derive(Default)]
pub struct TabsView {
    pub tabs: Vec<TabInfo>,
    pub active: Option<TabId>,
    pub spaces: Vec<Space>,
    pub space: SpaceId,
    /// Разделения: вкладки каждого, слева направо (в `tabs` они стоят подряд).
    pub splits: Vec<Vec<TabId>>,
    /// Что в окне сейчас: разделение активной вкладки с долями ширины, иначе она одна.
    pub panes: Vec<(TabId, f32)>,
    /// Вкладки другого режима (обычные, пока открыто инкогнито): не видны, но живы.
    pub hidden: Vec<TabId>,
}

impl TabsView {
    /// Разделение, в котором вкладка.
    pub fn split_of(&self, id: TabId) -> Option<&[TabId]> {
        self.splits.iter().find(|split| split.contains(&id)).map(Vec::as_slice)
    }

    /// Активную можно разделить ещё: она есть, не избранная (избранное общее для пространств),
    /// панелей меньше `MAX_PANES`.
    pub fn can_split(&self) -> bool {
        let active = self.active.and_then(|active| self.tabs.iter().find(|tab| tab.id == active));
        active.is_some_and(|tab| !tab.favorite) && self.panes.len() < MAX_PANES
    }

    /// В сайдбаре текущего пространства: его вкладки и общее избранное (инкогнито — все).
    pub fn shows(&self, tab: &TabInfo) -> bool {
        tab.favorite || tab.private || tab.space == self.space
    }

    pub fn current_space(&self) -> Option<&Space> {
        self.spaces.iter().find(|space| space.id == self.space)
    }

    pub fn active_page(&self) -> Option<&PageState> {
        let active = self.active?;
        self.tabs.iter().find(|tab| tab.id == active).map(|tab| &tab.page)
    }
}

struct Tab {
    id: TabId,
    page: PageState,
    browser: Option<Browser>,
    creating: bool,
    close_requested: bool,
    /// Закрывается, чтобы сразу создаться заново (смена способа отдачи кадров).
    restarting: bool,
    pin: Option<Pin>,
    /// Подписка на сообщения замера видео (`video::attach`), живёт со страницей.
    video_probe: Option<Registration>,
    used: u64,
    /// Открыта всплывающим окном этой вкладки: закроется — вернёмся туда, а не к соседней.
    opener: Option<TabId>,
    /// Попап, чей первый переход ещё впереди (`Engine::take_fresh_popup`).
    fresh_popup: bool,
    /// Отменённый первый переход попапа: повторить, когда встанет `about:blank`.
    popup_redo: Option<String>,
    /// Инкогнито: своё хранилище Chromium в памяти (`Engine::private_context`).
    private: bool,
    owner: u64,
    /// Хранилище страницы, в том числе у общего избранного.
    space: SpaceId,
    /// Старую страницу закрываем прежде, чем открыть адрес в новом хранилище.
    changing_space: bool,
}

impl Tab {
    fn new(id: TabId, url: &str, title: &str, pin: Option<Pin>, used: u64) -> Self {
        Self {
            id,
            page: PageState {
                url: url.to_owned(),
                title: title.to_owned(),
                ..Default::default()
            },
            browser: None,
            creating: false,
            close_requested: false,
            restarting: false,
            pin,
            video_probe: None,
            used,
            opener: None,
            fresh_popup: false,
            popup_redo: None,
            private: false,
            owner: 0,
            space: 0,
            changing_space: false,
        }
    }

    fn sleeping(&self) -> bool {
        self.browser.is_none() && !self.creating
    }

    fn live_browser(&self) -> Option<Browser> {
        if self.changing_space { None } else { self.browser.clone() }
    }

    fn change_space(&mut self, space: SpaceId) {
        if self.space == space || self.private {
            return;
        }
        self.space = space;
        let (url, title) = match self.pin.as_ref().filter(|pin| pin.favorite) {
            Some(pin) => (pin.url.clone(), pin.title.clone()),
            None => (self.page.url.clone(), self.page.title.clone()),
        };
        self.page = PageState { url, title, ..Default::default() };
        self.opener = None;
        self.fresh_popup = false;
        self.popup_redo = None;
        if !self.changing_space && !self.sleeping() {
            self.changing_space = true;
            self.close_requested = false;
        }
        self.restarting |= self.changing_space;
    }

    fn section(&self) -> Section {
        match &self.pin {
            Some(pin) if pin.favorite => Section::Favorite,
            Some(_) => Section::Pinned,
            None => Section::Normal,
        }
    }

    /// Адрес закреплённой и название под ним; название свежее, пока вкладка на этом адресе.
    fn pin_now(&self) -> Option<Pin> {
        let mut pin = self.pin.clone()?;
        if self.page.url == pin.url && !self.page.title.is_empty() {
            pin.title.clone_from(&self.page.title);
        }
        Some(pin)
    }

    fn away(&self) -> bool {
        self.pin.as_ref().is_some_and(|pin| pin.url != self.page.url)
    }
}

/// Разделение: вкладки рядом в окне, столбцами. В списке стоят подряд, в одном разделе и
/// пространстве; избранного в нём нет.
struct Split {
    /// Слева направо.
    tabs: Vec<TabId>,
    /// Доли ширины, в сумме 1.
    sizes: Vec<f32>,
}

/// Доли в сумме 1; негодные (ноль, не число) — поровну.
fn normalize(sizes: &mut [f32]) {
    let total: f32 = sizes.iter().sum();
    let valid = total.is_finite() && sizes.iter().all(|size| size.is_finite() && *size > 0.0);
    let equal = 1.0 / sizes.len().max(1) as f32;
    for size in sizes {
        *size = if valid { *size / total } else { equal };
    }
}

#[derive(Default)]
struct WindowSelection {
    active: Option<TabId>,
    private: bool,
    other_active: Option<TabId>,
    closed_private: Vec<String>,
    space: SpaceId,
    space_active: HashMap<SpaceId, TabId>,
}

struct Tabs {
    window: u64,
    windows: HashMap<u64, WindowSelection>,
    /// По разделам: избранное, закреплённые, обычные.
    list: Vec<Tab>,
    splits: Vec<Split>,
    active: Option<TabId>,
    next_id: TabId,
    closed: Vec<String>,
    /// Окно в инкогнито: в списке только приватные (`private`), обычные спрятаны.
    private: bool,
    /// Активная другого режима: к ней вернёмся.
    other_active: Option<TabId>,
    /// Закрытые приватные (Ctrl+Shift+T в инкогнито); забываются при выходе.
    closed_private: Vec<String>,
    exiting: bool,
    /// Часы использования на последней отметке (`Engine::tick`).
    clock: u64,
    /// Хотя бы одно; по порядку значков в сайдбаре.
    spaces: Vec<Space>,
    /// Текущее; в инкогнито не меняется (там пространств нет).
    space: SpaceId,
    /// Активная вкладка остальных пространств: туда и вернёмся.
    space_active: std::collections::HashMap<SpaceId, TabId>,
    next_space: SpaceId,
}

impl Default for Tabs {
    fn default() -> Self {
        Self {
            window: 0,
            windows: HashMap::new(),
            list: Vec::new(),
            splits: Vec::new(),
            active: None,
            next_id: 0,
            closed: Vec::new(),
            private: false,
            other_active: None,
            closed_private: Vec::new(),
            exiting: false,
            clock: 0,
            spaces: vec![Space { id: 0, name: FIRST_SPACE.get().to_owned(), color: 0, site_time_offset_minutes: 0 }],
            space: 0,
            space_active: std::collections::HashMap::new(),
            next_space: 1,
        }
    }
}

impl Tabs {
    fn use_window(&mut self, window: u64) {
        if window == self.window {
            self.validate_selection();
            return;
        }
        let mut selection = self.windows.remove(&window).unwrap_or_else(|| WindowSelection {
            space: self.space,
            ..Default::default()
        });
        std::mem::swap(&mut self.active, &mut selection.active);
        std::mem::swap(&mut self.other_active, &mut selection.other_active);
        std::mem::swap(&mut self.private, &mut selection.private);
        std::mem::swap(&mut self.space, &mut selection.space);
        std::mem::swap(&mut self.space_active, &mut selection.space_active);
        std::mem::swap(&mut self.closed_private, &mut selection.closed_private);
        self.windows.insert(self.window, selection);
        self.window = window;
        self.validate_selection();
    }

    fn validate_selection(&mut self) {
        if self.space_index(self.space).is_none() {
            self.space = self.spaces[0].id;
        }
        self.active = self.active.filter(|id| self.shown().any(|tab| tab.id == *id && tab.owner == self.window));
    }

    /// Автовыбор не забирает страницу, которую уже смотрят в другом окне.
    fn available(&self, id: TabId) -> bool {
        let group = self.group(id);
        !self.windows.values().any(|selection| selection.active.is_some_and(|active| group.contains(&active)))
    }

    fn claim_panes(&mut self) {
        let window = self.window;
        for (id, _) in self.panes() {
            let Some(tab) = self.get_mut(id) else { continue };
            if tab.owner == window { continue; }
            tab.owner = window;
            for selection in self.windows.values_mut() {
                if selection.active == Some(id) { selection.active = None; }
                if selection.other_active == Some(id) { selection.other_active = None; }
                selection.space_active.retain(|_, saved| *saved != id);
            }
        }
    }

    fn in_mode(&self, tab: &Tab) -> bool {
        tab.private == self.private && (!tab.private || tab.owner == self.window)
    }

    fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.list.iter_mut().find(|tab| tab.id == id)
    }

    /// Вкладки текущего режима окна (обычные или приватные), по порядку.
    fn visible(&self) -> impl Iterator<Item = &Tab> {
        self.list.iter().filter(|tab| self.in_mode(tab))
    }

    /// Вкладки другого режима: обычные, пока открыто инкогнито.
    fn hidden(&self) -> impl Iterator<Item = &Tab> {
        self.list.iter().filter(|tab| tab.private != self.private && (!tab.private || tab.owner == self.window))
    }

    /// В сайдбаре сейчас: режим окна и текущее пространство (избранное — во всех).
    fn shows(&self, tab: &Tab) -> bool {
        self.in_mode(tab) && (self.private || tab.space == self.space || tab.section() == Section::Favorite)
    }

    fn shown(&self) -> impl Iterator<Item = &Tab> {
        self.list.iter().filter(|tab| self.shows(tab))
    }

    fn extension_browser(&self, tab: &Tab) -> Option<Browser> {
        if self.private || tab.private || tab.owner != self.window || tab.space != self.space {
            return None;
        }
        tab.live_browser()
    }

    fn extension_tabs(&self) -> impl Iterator<Item = (i32, bool, bool)> + '_ {
        self.list.iter().filter_map(|tab| {
            let browser = self.extension_browser(tab)?;
            Some((browser.identifier(), self.active == Some(tab.id), tab.pin.is_some()))
        })
    }

    #[cfg(target_os = "windows")]
    fn extension_tab_position(&self, section: Section, index: Option<usize>) -> usize {
        let end = self.section_end(section);
        let Some(index) = index else { return end };
        let mut live = self.list.iter().filter(|tab| self.extension_browser(tab).is_some());
        let at = if let Some(next) = live.nth(index) {
            self.position(self.group(next.id)[0]).unwrap_or(end)
        } else {
            self.list.iter().rposition(|tab| self.extension_browser(tab).is_some()).map_or(end, |at| {
                let group = self.group(self.list[at].id);
                group.last().and_then(|id| self.position(*id)).map_or(end, |at| at + 1)
            })
        };
        at.clamp(self.list.partition_point(|tab| tab.section() < section), end)
    }

    /// В пространство `id`; возвращаемся к прежней вкладке, только если её страницы уже открыты.
    fn select_space(&mut self, id: SpaceId) {
        if self.private || id == self.space || !self.spaces.iter().any(|space| space.id == id) {
            return;
        }
        if let Some(active) = self.active {
            let clock = self.clock;
            if let Some(tab) = self.get_mut(active) {
                tab.used = clock;
            }
            self.space_active.insert(self.space, active);
        }
        self.space = id;
        self.active = self.space_active.remove(&id).filter(|&active| {
            self.available(active) && self.group(active).into_iter().all(|pane| {
                self.shown().any(|tab| {
                    tab.id == pane && tab.space == id && !tab.sleeping()
                        && !tab.close_requested && !tab.restarting && !tab.changing_space
                })
            })
        });
    }

    fn space_index(&self, id: SpaceId) -> Option<usize> {
        self.spaces.iter().position(|space| space.id == id)
    }

    /// Обычные: их помнит сессия, на них вернёт выход из инкогнито.
    fn normal_active(&self) -> Option<TabId> {
        if self.private { self.other_active } else { self.active }
    }

    fn enter_private(&mut self) {
        if !self.private {
            self.private = true;
            self.other_active = self.active.take();
        }
    }

    /// Обратно к обычным; приватные закрывает `Engine::leave_private`.
    fn leave_private(&mut self) {
        if self.private {
            self.private = false;
            self.active = self.other_active.take().filter(|id| self.available(*id) && self.shown().any(|tab| tab.id == *id));
            self.closed_private.clear();
        }
    }

    fn position(&self, id: TabId) -> Option<usize> {
        self.list.iter().position(|tab| tab.id == id)
    }

    fn split_index(&self, id: TabId) -> Option<usize> {
        self.splits.iter().position(|split| split.tabs.contains(&id))
    }

    /// Строка сайдбара: всё разделение вкладки или она одна, по порядку списка.
    fn group(&self, id: TabId) -> Vec<TabId> {
        self.split_index(id).map_or_else(|| vec![id], |at| self.splits[at].tabs.clone())
    }

    /// Что в окне: разделение активной вкладки с долями ширины, иначе она одна.
    fn panes(&self) -> Vec<(TabId, f32)> {
        let Some(active) = self.active else {
            return Vec::new();
        };
        match self.split_index(active) {
            Some(at) => {
                let split = &self.splits[at];
                split.tabs.iter().copied().zip(split.sizes.iter().copied()).collect()
            }
            None => vec![(active, 1.0)],
        }
    }

    /// Старую страницу нельзя показывать или будить, пока она закрывается при переносе.
    fn ready_panes(&self) -> Vec<(TabId, f32)> {
        let panes = self.panes();
        if panes.iter().any(|(id, _)| self.list.iter().any(|tab| {
            tab.id == *id && (tab.changing_space || (!tab.private && tab.space != self.space))
        })) {
            // Сохраняем геометрию разделения до закрытия старых страниц общим циклом CEF.
            return Vec::new();
        }
        panes
    }

    /// Соседняя панель разделения: справа, иначе слева.
    fn beside(&self, id: TabId) -> Option<TabId> {
        let split = &self.splits[self.split_index(id)?];
        let pane = split.tabs.iter().position(|&tab| tab == id)?;
        let left = pane.checked_sub(1).and_then(|left| split.tabs.get(left));
        split.tabs.get(pane + 1).or(left).copied()
    }

    /// Вынуть из разделения: остальные делят ширину в прежних долях, осталась одна — разделения
    /// нет. В списке вынутая встаёт под разделением: его вкладки стоят подряд.
    fn unsplit(&mut self, id: TabId) {
        let Some(at) = self.split_index(id) else {
            return;
        };
        let split = &mut self.splits[at];
        split.sizes.remove(split.tabs.iter().position(|&tab| tab == id).unwrap_or(0));
        split.tabs.retain(|&tab| tab != id);
        if split.tabs.len() < 2 {
            self.splits.remove(at);
            return;
        }
        normalize(&mut split.sizes);
        let last = split.tabs.last().copied();
        let last = last.and_then(|last| self.position(last));
        if let Some((from, last)) = self.position(id).zip(last).filter(|(from, last)| from < last) {
            let tab = self.list.remove(from);
            self.list.insert(last, tab);
        }
    }

    /// Вкладку — рядом с активной, справа от неё, и активной становится она. Встаёт в раздел и
    /// пространство активной (рядом с закреплённой — закреплена, рядом с обычной — обычная), из
    /// прежнего разделения уходит. `false` — нельзя: активной нет, одна из двух избранная (избранное
    /// общее для пространств), разный режим окна, панелей уже `MAX_PANES`.
    fn split_with(&mut self, id: TabId) -> bool {
        let Some(anchor) = self.active.filter(|&anchor| anchor != id) else {
            return false;
        };
        let (Some(anchor_tab), Some(tab)) = (self.list.iter().find(|tab| tab.id == anchor), self.list.iter().find(|tab| tab.id == id)) else {
            return false;
        };
        if anchor_tab.section() == Section::Favorite || tab.section() == Section::Favorite || !self.in_mode(tab) {
            return false;
        }
        let (space, pinned) = (anchor_tab.space, anchor_tab.pin.is_some());
        let own = self.split_index(anchor);
        if own.is_some_and(|at| self.splits[at].tabs.contains(&id)) {
            self.active = Some(id);
            return true;
        }
        if own.is_some_and(|at| self.splits[at].tabs.len() >= MAX_PANES) {
            return false;
        }
        self.unsplit(id);
        let Some(from) = self.position(id) else {
            return false;
        };
        let mut tab = self.list.remove(from);
        tab.change_space(space);
        tab.pin = match (pinned, tab.pin.take()) {
            (false, _) => None,
            (true, Some(pin)) => Some(pin),
            (true, None) => Some(Pin { url: tab.page.url.clone(), title: tab.page.title.clone(), favorite: false, row: false }),
        };
        let at = self.position(anchor).map_or(self.list.len(), |at| at + 1);
        self.list.insert(at, tab);
        match self.split_index(anchor) {
            Some(at) => {
                let split = &mut self.splits[at];
                let pane = split.tabs.iter().position(|&tab| tab == anchor).unwrap_or(0) + 1;
                // Новая панель — равная доля, остальные сжимаются в прежних пропорциях.
                let share = 1.0 / (split.tabs.len() + 1) as f32;
                for size in &mut split.sizes {
                    *size *= 1.0 - share;
                }
                split.tabs.insert(pane, id);
                split.sizes.insert(pane, share);
            }
            None => self.splits.push(Split { tabs: vec![anchor, id], sizes: vec![0.5, 0.5] }),
        }
        self.active = Some(id);
        true
    }

    /// Доли ширины панелей текущего разделения.
    fn resize_split(&mut self, sizes: &[f32]) {
        let Some(at) = self.active.and_then(|active| self.split_index(active)) else {
            return;
        };
        let split = &mut self.splits[at];
        if sizes.len() == split.sizes.len() && sizes.iter().all(|size| size.is_finite() && *size >= MIN_PANE_SHARE) {
            split.sizes = sizes.to_vec();
            normalize(&mut split.sizes);
        }
    }

    /// Строку сайдбара (вкладку или всё её разделение) — в раздел `section`, на место `index` среди
    /// его строк, как они показаны до перемещения (вместе с ней самой). Разделы не перемешиваются.
    fn move_group(&mut self, id: TabId, section: Section, index: usize) {
        let Some(from) = self.position(id) else {
            return;
        };
        // Приватную не закрепить: закреплённые живут в сессии. Место считаем среди показанных
        // вкладок, другие (инкогнито, пространства) не мешают.
        if (self.list[from].private && section != Section::Normal) || !self.shows(&self.list[from]) {
            return;
        }
        // В избранное (оно общее для пространств) — одна вкладка, без разделения.
        if section == Section::Favorite {
            self.unsplit(id);
        }
        let group = self.group(id);
        let Some(from) = self.position(group[0]) else {
            return;
        };
        self.freeze_rows();
        // Ушла первая в ряду — ряд остаётся, его начинает следующая.
        if section != Section::Favorite && self.list[from].section() == Section::Favorite {
            let start = self.list[from].pin.as_ref().is_some_and(|pin| pin.row);
            if let Some(next) = self.list.get_mut(from + 1).and_then(|tab| tab.pin.as_mut()).filter(|pin| pin.favorite) {
                next.row |= start;
            }
        }
        // Строки раздела: первая вкладка каждой.
        let mut rows: Vec<TabId> = self
            .shown()
            .filter(|tab| tab.section() == section && self.group(tab.id)[0] == tab.id)
            .map(|tab| tab.id)
            .collect();
        let own = rows.iter().position(|&row| row == group[0]);
        let index = if own.is_some_and(|own| own < index) { index - 1 } else { index };
        rows.retain(|&row| row != group[0]);
        let moved: Vec<Tab> = group.iter().filter_map(|&tab| self.position(tab)).collect::<Vec<_>>().into_iter().rev().map(|at| self.list.remove(at)).collect();
        let at = match (rows.get(index), rows.last()) {
            (Some(&row), _) => self.position(row),
            (None, Some(&last)) => self.group(last).last().and_then(|&tab| self.position(tab)).map(|at| at + 1),
            (None, None) => None,
        };
        // Показанных строк в разделе нет: закреплённая — в его конец, обычная — в его начало.
        let at = at.unwrap_or_else(|| self.section_end(section.min(Section::Pinned)));
        // `moved` — с конца: каждая встаёт на одно и то же место, перед вставленной до неё.
        for mut tab in moved {
            // Из избранного (общего) — в текущее пространство.
            if section != Section::Favorite {
                tab.change_space(self.space);
            }
            // Адрес, на который вернётся выгруженная, сохраняем и при переходе избранное ↔ закреплённые.
            let pin = tab.pin.take().unwrap_or_else(|| Pin {
                url: tab.page.url.clone(),
                title: tab.page.title.clone(),
                favorite: false,
                row: false,
            });
            // Пришедшая в избранное встаёт в последний ряд, если там есть место (`favorite_rows`).
            let row = pin.favorite && section == Section::Favorite && pin.row;
            tab.pin = match section {
                Section::Favorite => Some(Pin { favorite: true, row, ..pin }),
                Section::Pinned => Some(Pin { favorite: false, row: false, ..pin }),
                Section::Normal => None,
            };
            self.list.insert(at, tab);
        }
    }

    /// Строку сайдбара — в другое пространство, наверх своего раздела; избранное общее, его не
    /// переносим.
    fn move_to_space(&mut self, id: TabId, space: SpaceId) {
        let Some(from) = self.position(id) else {
            return;
        };
        let tab = &self.list[from];
        if tab.private || tab.space == space || tab.section() == Section::Favorite || self.space_index(space).is_none() {
            return;
        }
        let group = self.group(id);
        for tab in self.list.iter_mut().filter(|tab| group.contains(&tab.id)) {
            tab.change_space(space);
        }
        if self.active.is_some_and(|active| group.contains(&active)) {
            self.select_neighbor(from);
        }
        // Закреплённая — в конец закреплённых, обычная — первой среди обычных: это одно место.
        let moved: Vec<Tab> = group.iter().filter_map(|&tab| self.position(tab)).collect::<Vec<_>>().into_iter().rev().map(|at| self.list.remove(at)).collect();
        let at = self.section_end(Section::Pinned);
        for tab in moved {
            self.list.insert(at, tab);
        }
    }

    /// Ряды избранного — явно, чтобы перемещения не переставляли остальные плитки.
    fn freeze_rows(&mut self) {
        let favorites = || self.list.iter().filter_map(|tab| tab.pin.as_ref().filter(|pin| pin.favorite));
        let rows = favorite_rows(favorites().map(|pin| pin.row));
        let pins = self.list.iter_mut().filter_map(|tab| tab.pin.as_mut().filter(|pin| pin.favorite));
        for (pin, start) in pins.zip(rows) {
            pin.row = start;
        }
    }

    /// Где кончается раздел `section` (список упорядочен по разделам).
    fn section_end(&self, section: Section) -> usize {
        self.list.iter().take_while(|tab| tab.section() <= section).count()
    }

    fn active_browser(&self) -> Option<Browser> {
        let active = self.active?;
        let tab = self.list.iter().find(|tab| tab.id == active)?;
        if !tab.private && tab.space != self.space { return None; }
        tab.live_browser()
    }

    fn insert(&mut self, tab: Tab, opener: Option<TabId>) -> TabId {
        let id = tab.id;
        let pinned = self.section_end(Section::Pinned);
        let index = if tab.pin.is_some() {
            self.section_end(tab.section())
        } else {
            // Под открывшей; она в разделении — под ним: его вкладки стоят подряд.
            opener
                .and_then(|opener| self.group(opener).last().and_then(|&last| self.position(last)))
                .map_or(pinned, |index| (index + 1).max(pinned))
        };
        self.list.insert(index, tab);
        id
    }

    /// Вкладки сессии, спящими.
    fn restore(&mut self, session: Session, allowed: impl Fn(&str) -> bool) {
        if !session.spaces.is_empty() {
            let (ids, next) = session.space_ids();
            self.spaces = session
                .spaces
                .iter()
                .zip(ids)
                .map(|(saved, id)| Space {
                    id,
                    name: saved.name.clone(),
                    color: saved.color,
                    site_time_offset_minutes: super::site_clock::offset(saved.site_time_offset_minutes).unwrap_or(0),
                })
                .collect();
            self.next_space = next;
        }
        let ids: Vec<_> = self.spaces.iter().map(|space| space.id).collect();
        let space_of = |index: usize| ids[index.min(ids.len() - 1)];
        self.space = space_of(session.space);
        let mut active = None;
        let mut space_active = std::collections::HashMap::new();
        let mut groups: Vec<(u32, Vec<(TabId, f32)>)> = Vec::new();
        for (index, saved) in session.tabs.into_iter().enumerate() {
            // Закреплённая возвращается на свой адрес, а не туда, куда с него ушли.
            let (url, title) = match &saved.pin {
                Some(pin) => (&pin.url, &pin.title),
                None => (&saved.url, &saved.title),
            };
            if !allowed(url) {
                continue;
            }
            let id = self.allocate_id();
            // В порядке сессии, а не как новые вкладки (те встают сверху).
            let mut tab = Tab::new(id, url, title, saved.pin.clone(), saved.used);
            tab.owner = self.window;
            tab.space = space_of(saved.space);
            let at = self.section_end(tab.section());
            self.list.insert(at, tab);
            if let Some(number) = saved.split {
                match groups.iter_mut().find(|(group, _)| *group == number) {
                    Some((_, members)) => members.push((id, saved.split_size)),
                    None => groups.push((number, vec![(id, saved.split_size)])),
                }
            }
            if session.active == Some(index) {
                active = Some(id);
            }
            for (space, saved_space) in session.spaces.iter().enumerate() {
                if saved_space.active == Some(index) {
                    space_active.insert(space_of(space), id);
                }
            }
        }
        for (_, mut members) in groups {
            members.truncate(MAX_PANES);
            // Файл могли править: разделение — только вкладки подряд, одного раздела и пространства.
            let at = |index: usize| self.position(members[index].0).map(|at| &self.list[at]);
            let together = (1..members.len()).all(|index| {
                let (Some(first), Some(tab)) = (at(0), at(index)) else {
                    return false;
                };
                self.position(tab.id) == self.position(first.id).map(|at| at + index) && tab.section() == first.section() && tab.space == first.space
            });
            let favorite = at(0).is_none_or(|tab| tab.section() == Section::Favorite);
            if members.len() >= 2 && together && !favorite {
                let (tabs, mut sizes): (Vec<TabId>, Vec<f32>) = members.into_iter().unzip();
                normalize(&mut sizes);
                self.splits.push(Split { tabs, sizes });
            }
        }
        space_active.remove(&self.space);
        self.space_active = space_active;
        self.active = active
            .filter(|&id| self.shown().any(|tab| tab.id == id))
            .or_else(|| self.shown().next().map(|tab| tab.id));
    }

    fn allocate_id(&mut self) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Как в вертикальных списках: активной становится следующая ниже, иначе выше (того же режима).
    fn select_neighbor(&mut self, index: usize) {
        let same = |tab: &&Tab| self.shows(tab) && self.available(tab.id);
        let below = self.list.iter().skip(index + 1).find(same);
        let next = below.or_else(|| self.list[..index.min(self.list.len())].iter().rev().find(same));
        self.active = next.map(|tab| tab.id);
    }

    /// Выгруженная закреплённая в окне не остаётся: из разделения уходит, активной — соседняя
    /// панель; одна в окне — окно пустое, соседняя строка сама не открывается.
    fn put_to_sleep(&mut self, id: TabId) {
        if self.active == Some(id) {
            self.active = self.beside(id);
        }
        self.unsplit(id);
    }

    fn remove(&mut self, id: TabId) {
        let Some(index) = self.position(id) else {
            return;
        };
        if self.active == Some(id) {
            // Закрыта панель разделения — активной становится соседняя панель, а не соседняя строка.
            let opener = self.list[index].opener.filter(|&opener| self.available(opener) && self.shown().any(|tab| tab.id == opener));
            match self.beside(id).or(opener) {
                Some(next) => self.active = Some(next),
                None => self.select_neighbor(index),
            }
        }
        self.unsplit(id);
        let Some(index) = self.position(id) else {
            return;
        };
        let tab = self.list.remove(index);
        if !self.exiting && tab.pin.is_none() && !tab.page.url.is_empty() && tab.private == self.private {
            let closed = if tab.private { &mut self.closed_private } else { &mut self.closed };
            if closed.len() == CLOSED_HISTORY {
                closed.remove(0);
            }
            closed.push(tab.page.url);
        }
        // Закрыта последняя приватная — инкогнито кончилось, как с последним окном в Chrome.
        if tab.private && self.private && tab.owner == self.window && !self.list.iter().any(|tab| tab.private && tab.owner == self.window) {
            self.leave_private();
        }
    }
}

pub struct Engine {
    proxy: EventLoopProxy<AppEvent>,
    tabs: Mutex<Tabs>,
    tabs_changed_pending: AtomicBool,
    cef_root: PathBuf,
    // Renderer time zones use a snapshot taken before Chromium starts.
    site_time_offsets: HashMap<SpaceId, i32>,
    space_contexts: Mutex<HashMap<SpaceId, RequestContext>>,
    profile_prefs: Arc<Mutex<ProfilePrefs>>,
    download_ids: Mutex<HashMap<(SpaceId, u32), u32>>,
    /// Отдельное хранилище Chromium в памяти для каждого окна в режиме инкогнито.
    private_context: Mutex<HashMap<u64, RequestContext>>,
    /// Настройки, которые нужны и приватному хранилищу (`PrivatePrefs`).
    private_prefs: Mutex<PrivatePrefs>,
    /// Адрес компьютера сайтам через WebRTC не отдавать (`set_hide_ip`).
    hide_ip: AtomicBool,
    global_prefs_ready: AtomicBool,
    /// Кадры страниц; появляется вместе с окном, до первой вкладки.
    osr: OnceLock<Arc<Osr>>,
}

impl Engine {
    pub fn new(proxy: EventLoopProxy<AppEvent>, cef_root: PathBuf, site_time_offsets: HashMap<SpaceId, i32>) -> Arc<Self> {
        Arc::new(Self {
            proxy,
            tabs: Mutex::default(),
            tabs_changed_pending: AtomicBool::new(false),
            cef_root,
            site_time_offsets,
            space_contexts: Mutex::default(),
            profile_prefs: Arc::default(),
            download_ids: Mutex::default(),
            private_context: Mutex::default(),
            private_prefs: Mutex::default(),
            hide_ip: AtomicBool::new(true),
            global_prefs_ready: AtomicBool::new(false),
            osr: OnceLock::new(),
        })
    }

    fn site_time_offset(&self, space: SpaceId, private: bool) -> i32 {
        if private {
            return 0;
        }
        self.site_time_offsets.get(&space).copied().unwrap_or(0)
    }

    pub fn use_window(&self, window: u64) {
        self.tabs().use_window(window);
    }

    pub fn open_window(&self, window: u64, space: Option<SpaceId>) {
        let mut tabs = self.tabs();
        tabs.use_window(window);
        if let Some(space) = space.filter(|id| tabs.space_index(*id).is_some()) {
            tabs.space = space;
        }
    }

    pub fn claim_panes(&self) {
        self.tabs().claim_panes();
    }

    pub fn sync_space_browsers(&self) {
        let closing = {
            let mut tabs = self.tabs();
            let (space, window) = (tabs.space, tabs.window);
            if let Some(tab) = tabs.active.and_then(|id| tabs.get_mut(id))
                .filter(|tab| tab.owner == window && tab.section() == Section::Favorite)
            {
                tab.change_space(space);
            }
            tabs.list.iter_mut().filter_map(|tab| {
                if !tab.changing_space || tab.close_requested { return None; }
                let browser = tab.browser.clone()?;
                tab.close_requested = true;
                Some((tab.id, browser))
            }).collect::<Vec<_>>()
        };
        for (id, browser) in closing {
            if let Some(osr) = self.osr() { osr.remove(id); }
            if let Some(host) = browser.host() { host.close_browser(1); }
        }
    }

    pub fn owner(&self, id: TabId) -> Option<u64> {
        self.tabs().get_mut(id).map(|tab| tab.owner)
    }

    pub fn private_owner(&self, id: TabId) -> Option<u64> {
        self.tabs().get_mut(id).filter(|tab| tab.private).map(|tab| tab.owner)
    }

    pub fn contains(&self, id: TabId) -> bool {
        self.tabs().position(id).is_some()
    }

    pub fn pages(&self) -> Vec<(TabId, String, Option<u64>)> {
        self.tabs().list.iter().filter(|tab| !tab.changing_space)
            .map(|tab| (tab.id, tab.page.url.clone(), tab.private.then_some(tab.owner))).collect()
    }

    pub fn extension_tabs(&self) -> Vec<(i32, bool, bool)> {
        self.tabs().extension_tabs().collect()
    }

    pub fn forget_window(&self, closed: u64) {
        let mut tabs = self.tabs();
        tabs.windows.remove(&closed);
        let window = tabs.window;
        for tab in tabs.list.iter_mut().filter(|tab| !tab.private && tab.owner == closed) {
            tab.owner = window;
        }
    }

    pub fn attach_osr(&self, osr: Arc<Osr>) {
        let _ = self.osr.set(osr);
    }

    pub fn osr(&self) -> Option<&Arc<Osr>> {
        self.osr.get()
    }

    pub fn send(&self, command: Command) {
        self.notify(AppEvent::Command(command));
    }

    fn notify(&self, event: AppEvent) {
        // Заголовок, URL и загрузка меняются почти вместе. Пока обновление уже
        // в очереди, оно прочитает последнее состояние вкладок сразу для всех окон.
        if matches!(event, AppEvent::TabsChanged) && self.tabs_changed_pending.swap(true, Ordering::Relaxed) {
            return;
        }
        // Ошибка только одна: цикл событий уже завершён.
        let _ = self.proxy.send_event(event);
    }

    pub fn acknowledge_tabs_changed(&self) {
        // Сбрасываем до чтения вкладок: изменения во время обновления поставят новое событие.
        self.tabs_changed_pending.store(false, Ordering::Relaxed);
    }

    /// Вопрос странице — в интерфейс; ответ придёт `answer`.
    fn ask(&self, tab: TabId, origin: String, kinds: Vec<permissions::Kind>, reply: permissions::Reply) {
        self.ask_detailed(tab, origin, kinds, String::new(), reply);
    }

    fn ask_detailed(&self, tab: TabId, origin: String, kinds: Vec<permissions::Kind>, detail: String, reply: permissions::Reply) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        permissions::pending().lock().unwrap().insert(id, reply);
        self.notify(AppEvent::Permission(permissions::Ask { id, tab, origin, kinds, detail }));
    }

    /// Ответ на вопрос `id`: разрешить, запретить или `None` — закрыт без ответа (спросят снова).
    pub fn answer(&self, id: u64, allow: Option<bool>) {
        let Some(reply) = permissions::pending().lock().unwrap().remove(&id) else {
            return;
        };
        match (reply, allow) {
            (permissions::Reply::Prompt(callback), Some(true)) => callback.cont(PermissionRequestResult::ACCEPT),
            (permissions::Reply::Prompt(callback), Some(false)) => callback.cont(PermissionRequestResult::DENY),
            (permissions::Reply::Prompt(callback), None) => callback.cont(PermissionRequestResult::DISMISS),
            (permissions::Reply::Media(callback, requested), Some(true)) => callback.cont(requested),
            (permissions::Reply::Media(callback, _), _) => callback.cancel(),
            (permissions::Reply::External(url), Some(true)) => {
                crate::log!("external: open {}", scheme_of(&url));
                super::platform::open_external(&url);
            }
            (permissions::Reply::External(_), _) => {}
        }
    }

    fn tabs(&self) -> MutexGuard<'_, Tabs> {
        self.tabs.lock().unwrap()
    }

    /// Вкладка пустая: страница в ней не грузилась (`PageState::loaded`).
    fn blank(&self, id: TabId, space: SpaceId) -> bool {
        self.tabs().get_mut(id).is_some_and(|tab| !tab.changing_space && tab.space == space && !tab.page.loaded)
    }

    fn download_id(&self, space: SpaceId, chromium_id: u32) -> u32 {
        // Chromium assigns download IDs per profile; Pilot has one shared download list.
        let mut ids = self.download_ids.lock().unwrap();
        let next = ids.len() as u32 + 1;
        *ids.entry((space, chromium_id)).or_insert(next)
    }

    fn update(&self, id: TabId, change: impl FnOnce(&mut PageState)) {
        if let Some(tab) = self.tabs().get_mut(id).filter(|tab| !tab.changing_space) {
            change(&mut tab.page);
        }
        self.notify(AppEvent::TabsChanged);
    }

    pub fn view(&self) -> TabsView {
        let tabs = self.tabs();
        let rows = favorite_rows(tabs.visible().filter_map(|tab| tab.pin.as_ref().filter(|pin| pin.favorite)).map(|pin| pin.row));
        let mut rows = rows.into_iter();
        TabsView {
            tabs: tabs
                .visible()
                .map(|tab| {
                    let shortcut = tab.pin.as_ref().filter(|pin| pin.favorite && tab.space != tabs.space);
                    TabInfo {
                        id: tab.id,
                        page: shortcut.map_or_else(|| tab.page.clone(), |pin| PageState {
                            url: pin.url.clone(), title: pin.title.clone(), ..Default::default()
                        }),
                        pinned: tab.pin.is_some(),
                        favorite: tab.section() == Section::Favorite,
                        row_start: tab.section() == Section::Favorite && rows.next().unwrap_or(false),
                        away: shortcut.is_none() && tab.away(),
                        sound: false,
                        sleeping: shortcut.is_some() || tab.changing_space || tab.sleeping(),
                        used: tab.used,
                        private: tab.private,
                        space: tab.space,
                    }
                })
                .collect(),
            active: tabs.active,
            spaces: tabs.spaces.clone(),
            space: tabs.space,
            splits: tabs
                .splits
                .iter()
                .filter(|split| tabs.visible().any(|tab| split.tabs.contains(&tab.id)))
                .map(|split| split.tabs.clone())
                .collect(),
            panes: tabs.ready_panes(),
            hidden: tabs.hidden().map(|tab| tab.id).collect(),
        }
    }

    pub fn active(&self) -> Option<TabId> {
        self.tabs().active
    }

    pub fn active_browser(&self) -> Option<Browser> {
        self.tabs().active_browser()
    }

    pub fn browsers(&self) -> Vec<(TabId, Browser)> {
        let tabs = self.tabs();
        tabs.list
            .iter()
            .filter_map(|tab| Some((tab.id, tab.live_browser()?)))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs().list.is_empty()
    }

    pub fn is_exiting(&self) -> bool {
        self.tabs().exiting
    }

    /// Первая вкладка нового профиля — главная поисковика из настроек.
    pub fn home_url() -> &'static str {
        super::settings::search().home_url()
    }

    /// Адрес из командной строки запуска (см. `launch_target`).
    pub fn launch_url() -> Option<String> {
        launch_target(&command_line_get_global()?)
    }

    pub fn session(&self) -> Session {
        let tabs = self.tabs();
        let normal = || tabs.list.iter().filter(|tab| !tab.private);
        let space_index = |id: SpaceId| tabs.space_index(id).unwrap_or(0);
        let saved = normal()
            .map(|tab| {
                let split = tabs.split_index(tab.id);
                let share = split.and_then(|at| {
                    let split = &tabs.splits[at];
                    split.tabs.iter().position(|&member| member == tab.id).map(|pane| split.sizes[pane])
                });
                SavedTab {
                    url: tab.page.url.clone(),
                    title: tab.page.title.clone(),
                    pin: tab.pin_now(),
                    used: tab.used,
                    space: if tab.section() == Section::Favorite { 0 } else { space_index(tab.space) },
                    split: split.map(|at| at as u32),
                    split_size: share.unwrap_or(0.0),
                }
            })
            .collect();
        let position = |id: Option<TabId>| id.and_then(|id| normal().position(|tab| tab.id == id));
        let active = position(tabs.normal_active());
        let mut session = Session::new(saved, active);
        session.space = space_index(tabs.space);
        // Одно пространство с настройками по умолчанию — как сессия до пространств.
        let default = tabs.next_space == 1 && tabs.spaces.len() == 1 && FIRST_SPACE.is(&tabs.spaces[0].name)
            && tabs.spaces[0].color == 0 && tabs.spaces[0].site_time_offset_minutes == 0;
        if !default {
            session.next_space = Some(tabs.next_space);
            session.spaces = tabs
                .spaces
                .iter()
                .map(|space| SavedSpace {
                    id: Some(space.id),
                    name: space.name.clone(),
                    color: space.color,
                    site_time_offset_minutes: space.site_time_offset_minutes,
                    active: if space.id == tabs.space { active } else { position(tabs.space_active.get(&space.id).copied()) },
                })
                .collect();
        }
        session
    }

    /// Вкладки сессии восстанавливаются спящими: страницу создаст только выбор вкладки.
    pub fn restore(&self, session: Session, allowed: impl Fn(&str) -> bool) {
        self.tabs().restore(session, allowed);
        self.notify(AppEvent::TabsChanged);
    }

    /// Новая вкладка встаёт под `opener` (ссылки) или первой среди обычных. Страницы ещё нет: см. `wake`.
    pub fn add(&self, url: &str, background: bool, opener: Option<TabId>) -> TabId {
        let mut tabs = self.tabs();
        tabs.exiting = false;
        let id = tabs.allocate_id();
        let used = tabs.clock;
        let mut tab = Tab::new(id, url, "", None, used);
        // Из страницы — в её режиме и пространстве: ссылка из приватной не уйдёт в обычные.
        let opener_tab = opener.and_then(|opener| tabs.list.iter().find(|tab| tab.id == opener));
        tab.owner = opener_tab.map_or(tabs.window, |opener| opener.owner);
        tab.private = opener_tab.map_or(tabs.private, |opener| opener.private);
        tab.space = opener_tab.map_or(tabs.space, |opener| opener.space);
        let shown = tabs.shows(&tab);
        tabs.insert(tab, opener);
        if shown && (!background || tabs.active.is_none()) {
            tabs.active = Some(id);
        }
        id
    }

    /// Спящие вкладки, которым пора в окно: активная и её соседи по разделению.
    pub fn sleeping_panes(&self) -> Vec<TabId> {
        let tabs = self.tabs();
        let panes = tabs.ready_panes();
        tabs.list
            .iter()
            .filter(|tab| tab.sleeping() && panes.iter().any(|(pane, _)| *pane == tab.id))
            .map(|tab| tab.id)
            .collect()
    }

    /// Создаёт страницу спящей вкладки.
    pub fn wake(self: &Arc<Self>, id: TabId, parent: sys::cef_window_handle_t) {
        let Some(osr) = self.osr() else {
            return;
        };
        let (url, private, space, minutes) = {
            let mut tabs = self.tabs();
            let Some(tab) = tabs.get_mut(id).filter(|tab| tab.sleeping()) else {
                return;
            };
            tab.creating = true;
            tab.page.loading = true;
            let (url, private, space) = (tab.page.url.clone(), tab.private, tab.space);
            (url, private, space, self.site_time_offset(space, private))
        };

        let (window_info, settings) = page_setup(osr, parent);
        let mut client = PilotClient::new(self.clone(), id, private, space);
        let context = if private { self.private_context(id) } else { self.space_context(space) };
        let created = if let Some(mut context) = context {
            let mut extra_info = super::site_clock::browser_info(minutes);
            browser_host_create_browser(
                Some(&window_info),
                Some(&mut client),
                Some(&CefString::from(url.as_str())),
                Some(&settings),
                extra_info.as_mut(),
                Some(&mut context),
            )
        } else {
            crate::log!("tab {id}: request context unavailable");
            0
        };
        if created == 0 {
            if let Some(tab) = self.tabs().get_mut(id) {
                tab.creating = false;
                tab.page.loading = false;
            }
        }
        self.notify(AppEvent::TabsChanged);
    }

    #[cfg(target_os = "windows")]
    pub fn create_extension_tab(
        self: &Arc<Self>, window: u64, source: i32, url: &str, index: Option<usize>,
        active: bool, pinned: bool, focused: bool,
    ) -> Option<i32> {
        let osr = self.osr()?;
        let bridge = super::platform::ExtensionWindows::get()?;
        let (id, host, space, minutes) = {
            let mut tabs = self.tabs();
            let previous = tabs.window;
            if tabs.exiting || (window != previous && !tabs.windows.contains_key(&window)) {
                return None;
            }
            tabs.use_window(window);
            let opener = tabs.list.iter().find_map(|tab| {
                let browser = tabs.extension_browser(tab)?;
                if browser.identifier() != source {
                    return None;
                }
                Some((tab.id, browser.host()?))
            });
            let Some((opener, host)) = opener else {
                tabs.use_window(previous);
                return None;
            };
            let id = tabs.allocate_id();
            let pin = pinned.then(|| Pin { url: url.to_owned(), title: String::new(), favorite: false, row: false });
            let mut tab = Tab::new(id, url, "", pin, tabs.clock);
            tab.owner = window;
            tab.space = tabs.space;
            tab.opener = Some(opener);
            tab.creating = true;
            tab.page.loading = true;
            // Extension indices count live tabs; sections and split rows keep their order.
            let position = tabs.extension_tab_position(tab.section(), index);
            let space = tab.space;
            let minutes = self.site_time_offset(space, false);
            tabs.list.insert(position, tab);
            tabs.use_window(previous);
            (id, host, space, minutes)
        };

        let (window_info, settings) = page_setup(osr, host.window_handle());
        let mut client = PilotClient::new(self.clone(), id, false, space);
        let mut extra_info = super::site_clock::browser_info(minutes);
        // tabs.create must return a real Chromium tab ID, also for background tabs.
        let browser = host.request_context().and_then(|mut context| {
            browser_host_create_browser_sync(
                Some(&window_info), Some(&mut client), Some(&CefString::from(url)),
                Some(&settings), extra_info.as_mut(), Some(&mut context),
            )
        });
        let mut tabs = self.tabs();
        let Some(browser) = browser else {
            if let Some(position) = tabs.position(id) {
                tabs.list.remove(position);
            }
            return None;
        };
        let previous = tabs.window;
        tabs.use_window(window);
        let selected = active || tabs.active.is_none();
        if selected {
            let (clock, previous_active) = (tabs.clock, tabs.active);
            if let Some(tab) = previous_active.and_then(|tab| tabs.get_mut(tab)) {
                tab.used = clock;
            }
            tabs.active = Some(id);
        }
        // Publish before Chromium builds its response or handles a follow-up query.
        bridge.publish(window, focused, false, tabs.extension_tabs());
        tabs.use_window(previous);
        drop(tabs);
        if selected {
            self.notify(AppEvent::ExtensionTabOpened(id));
        }
        Some(browser.identifier())
    }

    pub fn select(&self, id: TabId) {
        let mut tabs = self.tabs();
        // Вкладка другого пространства (подсказка, звук, загрузка): идём в её пространство.
        let space = tabs.list.iter().find(|tab| tab.id == id && tabs.in_mode(tab) && !tabs.shows(tab)).map(|tab| tab.space);
        if let Some(space) = space {
            tabs.select_space(space);
        }
        if tabs.visible().any(|tab| tab.id == id) {
            // Уходим с вкладки — она использована до этой минуты.
            let (clock, previous) = (tabs.clock, tabs.active);
            if let Some(tab) = previous.and_then(|previous| tabs.get_mut(previous)) {
                tab.used = clock;
            }
            tabs.active = Some(id);
        }
        drop(tabs);
        self.notify(AppEvent::TabsChanged);
    }

    pub fn select_index(&self, index: usize) {
        let id = {
            let tabs = self.tabs();
            let count = tabs.shown().count();
            tabs.shown().nth(index.min(count.saturating_sub(1))).map(|tab| tab.id)
        };
        if let Some(id) = id {
            self.select(id);
        }
    }

    pub fn select_offset(&self, offset: isize) {
        let id = {
            let tabs = self.tabs();
            let ids: Vec<TabId> = tabs.shown().map(|tab| tab.id).collect();
            let current = tabs.active.and_then(|id| ids.iter().position(|&tab| tab == id));
            current.map(|current| ids[(current as isize + offset).rem_euclid(ids.len() as isize) as usize])
        };
        if let Some(id) = id {
            self.select(id);
        }
    }

    /// Строку сайдбара (вкладку или её разделение) — в раздел, на место `index` среди его строк.
    pub fn move_tab(&self, id: TabId, section: Section, index: usize) {
        self.tabs().move_group(id, section, index);
        self.notify(AppEvent::TabsChanged);
    }

    /// Перетаскивание в избранное: на место в `rows` и с этими рядами.
    pub fn arrange(&self, id: TabId, rows: &[Vec<TabId>]) {
        let Some(at) = rows.iter().flatten().position(|&tab| tab == id) else {
            return;
        };
        // `move_tab` считает место среди плиток до перемещения, вместе с самой вкладкой.
        let index = {
            let tabs = self.tabs();
            let favorites: Vec<TabId> =
                tabs.list.iter().filter(|tab| tab.section() == Section::Favorite).map(|tab| tab.id).collect();
            match favorites.iter().position(|&tab| tab == id) {
                Some(own) if own <= at => at + 1,
                _ => at,
            }
        };
        self.move_tab(id, Section::Favorite, index);
        let mut tabs = self.tabs();
        let starts: Vec<TabId> = rows.iter().filter_map(|row| row.first().copied()).collect();
        for tab in &mut tabs.list {
            let starts_row = starts.contains(&tab.id);
            if let Some(pin) = tab.pin.as_mut().filter(|pin| pin.favorite) {
                pin.row = starts_row;
            }
        }
        drop(tabs);
        self.notify(AppEvent::TabsChanged);
    }

    /// Ctrl+D: обычную закрепить, закреплённую или избранную — вернуть в обычные.
    pub fn toggle_pin(&self) {
        let active = {
            let tabs = self.tabs();
            tabs.active
                .and_then(|id| tabs.list.iter().find(|tab| tab.id == id))
                .map(|tab| (tab.id, tab.pin.is_none()))
        };
        if let Some((id, pin)) = active {
            self.place(id, if pin { Section::Pinned } else { Section::Normal });
        }
    }

    /// Адресом закреплённой становится текущий.
    pub fn repin(&self, id: TabId) {
        if let Some(tab) = self.tabs().get_mut(id) {
            if let Some(pin) = tab.pin.as_mut().filter(|_| !tab.page.url.is_empty()) {
                pin.url.clone_from(&tab.page.url);
                pin.title.clone_from(&tab.page.title);
            }
        }
        self.notify(AppEvent::TabsChanged);
    }

    /// Закреплённую — на её адрес; выгруженная уже на нём.
    pub fn go_pinned(&self, id: TabId) {
        let target = {
            let tabs = self.tabs();
            let tab = tabs.list.iter().find(|tab| tab.id == id);
            tab.filter(|tab| tab.space == tabs.space).and_then(|tab| Some((tab.live_browser()?, tab.pin.as_ref()?.url.clone())))
        };
        if let Some((browser, url)) = target {
            if let Some(frame) = browser.main_frame() {
                frame.load_url(Some(&CefString::from(url.as_str())));
            }
        }
    }

    /// В конец избранного или закреплённых, в начало обычных.
    pub fn place(&self, id: TabId, section: Section) {
        let index = if section == Section::Normal { 0 } else { usize::MAX };
        self.move_tab(id, section, index);
    }

    /// Закрытие идёт через CEF: страница может спросить `onbeforeunload`.
    /// Обычная вкладка уходит из списка, закреплённая засыпает (`on_closed`).
    pub fn close(&self, id: Option<TabId>) {
        let mut tabs = self.tabs();
        let exiting = tabs.exiting;
        let Some(id) = id.or(tabs.active) else {
            return;
        };
        let Some(tab) = tabs.get_mut(id) else {
            return;
        };
        if tab.sleeping() {
            if tab.pin.is_none() || exiting {
                drop(tabs);
                self.on_closed(id);
            }
            return;
        }
        tab.restarting = false;
        tab.close_requested = true;
        let browser = tab.browser.clone();
        drop(tabs);
        if let Some(host) = browser.and_then(|browser| browser.host()) {
            host.close_browser(0);
        }
    }

    /// Отметка часов использования: вкладки в окне (активная и её разделение) используются сейчас.
    pub fn tick(&self, now: u64) {
        let mut tabs = self.tabs();
        tabs.clock = now;
        for (id, _) in tabs.panes() {
            if let Some(tab) = tabs.get_mut(id) {
                tab.used = now;
            }
        }
    }

    /// Убрать в архив: закрыть без вопросов `onbeforeunload` — вкладку никто не смотрит.
    pub fn discard(&self, id: TabId) {
        let mut tabs = self.tabs();
        let Some(tab) = tabs.get_mut(id).filter(|tab| tab.pin.is_none()) else {
            return;
        };
        if tab.sleeping() {
            drop(tabs);
            return self.on_closed(id);
        }
        tab.restarting = false;
        tab.close_requested = true;
        let browser = tab.browser.clone();
        drop(tabs);
        if let Some(host) = browser.and_then(|browser| browser.host()) {
            host.close_browser(1);
        }
    }

    /// Отдельным окном, как открепленные инструменты в Chrome.
    pub fn show_dev_tools(&self, id: TabId, at: Option<(i32, i32)>) {
        let browser = self.tabs().list.iter().find(|tab| tab.id == id).and_then(|tab| tab.browser.clone());
        let Some(host) = browser.and_then(|browser| browser.host()) else {
            return;
        };
        let window_info = WindowInfo::default().set_as_popup(sys::cef_window_handle_t::default(), tr!("Инструменты разработчика", "Developer tools"));
        let point = at.map(|(x, y)| Point { x, y });
        host.show_dev_tools(Some(&window_info), None, Some(&BrowserSettings::default()), point.as_ref());
    }

    pub fn reload_tab(&self, id: TabId) {
        let browser = self.tabs().list.iter().find(|tab| tab.id == id).and_then(|tab| tab.browser.clone());
        if let Some(browser) = browser {
            browser.reload();
        }
    }

    /// Картинку загружает сама страница (`DownloadImage`: её cookie, кэш, `data:`), ответ — `ImageCopied`.
    pub fn copy_image(self: &Arc<Self>, id: TabId, url: &str) {
        let browser = self.tabs().list.iter().find(|tab| tab.id == id).and_then(|tab| tab.browser.clone());
        let Some(host) = browser.and_then(|browser| browser.host()) else {
            self.notify(AppEvent::ImageCopied(None));
            return;
        };
        let mut callback = CopyImageCallback::new(self.clone());
        host.download_image(Some(&CefString::from(url)), 0, 0, 0, Some(&mut callback));
    }

    /// Обычные вкладки, кроме `keep` и её соседей по разделению; `below` — только ниже них.
    pub fn close_others(&self, keep: TabId, below: bool) {
        let ids: Vec<TabId> = {
            let tabs = self.tabs();
            let keep = tabs.group(keep);
            let Some(at) = keep.iter().filter_map(|&tab| tabs.position(tab)).max() else {
                return;
            };
            tabs.list
                .iter()
                .enumerate()
                .filter(|(index, tab)| !keep.contains(&tab.id) && tab.pin.is_none() && tabs.shows(tab) && (!below || *index > at))
                .map(|(_, tab)| tab.id)
                .collect()
        };
        for id in ids {
            self.close(Some(id));
        }
    }

    /// Возвращает `false`, если закрывать нечего и можно выходить сразу.
    pub fn close_all(&self) -> bool {
        let ids: Vec<TabId> = {
            let mut tabs = self.tabs();
            tabs.exiting = true;
            tabs.list.iter().map(|tab| tab.id).collect()
        };
        for &id in &ids {
            self.close(Some(id));
        }
        !self.is_empty()
    }

    /// Закрывает страницы без вопросов `onbeforeunload` и будит их заново: активная создастся
    /// сразу, остальные при выборе. Состояние страниц (формы, прокрутка) теряется.
    pub fn restart_pages(&self) {
        let browsers: Vec<Browser> = {
            let mut tabs = self.tabs();
            tabs.list
                .iter_mut()
                .filter_map(|tab| {
                    // Создающуюся закроет `on_after_created`.
                    tab.restarting = tab.browser.is_some() || tab.creating;
                    tab.browser.clone()
                })
                .collect()
        };
        for browser in browsers {
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
        }
    }

    pub fn reopen_url(&self) -> Option<String> {
        let mut tabs = self.tabs();
        if tabs.private { tabs.closed_private.pop() } else { tabs.closed.pop() }
    }

    pub fn is_private(&self) -> bool {
        self.tabs().private
    }

    pub fn select_space(&self, id: SpaceId) {
        self.tabs().select_space(id);
        self.notify(AppEvent::TabsChanged);
    }

    /// По номеру в списке (`usize::MAX` — последнее) или соседнее, по кругу.
    pub fn select_space_at(&self, index: Option<usize>, offset: isize) {
        let mut tabs = self.tabs();
        let count = tabs.spaces.len();
        let current = tabs.space_index(tabs.space).unwrap_or(0);
        let at = match index {
            Some(index) => index.min(count - 1),
            None => (current as isize + offset).rem_euclid(count as isize) as usize,
        };
        let id = tabs.spaces[at].id;
        tabs.select_space(id);
        drop(tabs);
        self.notify(AppEvent::TabsChanged);
    }

    /// Новое пространство — следующим цветом, и сразу в него.
    pub fn new_space(&self, name: String, color: u8) -> SpaceId {
        let mut tabs = self.tabs();
        // Сбой до записи session.json мог оставить папку профиля без пространства.
        while self.space_path(tabs.next_space).exists() {
            tabs.next_space += 1;
        }
        let id = tabs.next_space;
        tabs.next_space += 1;
        tabs.spaces.push(Space { id, name, color, site_time_offset_minutes: 0 });
        tabs.select_space(id);
        drop(tabs);
        self.notify(AppEvent::TabsChanged);
        id
    }

    pub fn space_count(&self) -> usize {
        self.tabs().spaces.len()
    }

    pub fn edit_space(&self, id: SpaceId, change: impl FnOnce(&mut Space)) {
        if let Some(space) = self.tabs().spaces.iter_mut().find(|space| space.id == id) {
            change(space);
        }
        self.notify(AppEvent::TabsChanged);
    }

    /// Удалить пространство (последнее не удаляется): его закреплённые и обычные вкладки
    /// закрываются без вопросов страниц, как при уборке в архив. Возвращает их адреса и названия.
    pub fn delete_space(&self, id: SpaceId) -> Vec<(String, String)> {
        let mut tabs = self.tabs();
        let Some(index) = tabs.space_index(id).filter(|_| tabs.spaces.len() > 1) else {
            return Vec::new();
        };
        if tabs.space == id {
            let next = tabs.spaces[if index + 1 < tabs.spaces.len() { index + 1 } else { index - 1 }].id;
            if tabs.private {
                tabs.space = next;
            } else {
                tabs.select_space(next);
            }
        }
        tabs.spaces.remove(index);
        tabs.space_active.remove(&id);
        let remaining = tabs.space;
        for tab in tabs.list.iter_mut().filter(|tab| tab.space == id && tab.section() == Section::Favorite) {
            tab.change_space(remaining);
        }
        let mut gone = Vec::new();
        let ids: Vec<TabId> = tabs
            .list
            .iter_mut()
            .filter(|tab| !tab.private && tab.space == id && tab.section() != Section::Favorite)
            .map(|tab| {
                let (url, title) = match &tab.pin {
                    Some(pin) if tab.sleeping() => (pin.url.clone(), pin.title.clone()),
                    _ => (tab.page.url.clone(), tab.page.title.clone()),
                };
                gone.push((url, title));
                // Без закрепления — закроется совсем, а не уснёт.
                tab.pin = None;
                tab.id
            })
            .collect();
        drop(tabs);
        for id in ids {
            self.discard(id);
        }
        self.space_contexts.lock().unwrap().remove(&id);
        self.notify(AppEvent::TabsChanged);
        gone
    }

    /// Вкладку (с её разделением) — в другое пространство.
    pub fn move_to_space(&self, id: TabId, space: SpaceId) {
        self.tabs().move_to_space(id, space);
        self.notify(AppEvent::TabsChanged);
    }

    /// Вкладку — рядом с активной (`Tabs::split_with`); `false` — нельзя.
    pub fn split_with(&self, id: TabId) -> bool {
        let done = self.tabs().split_with(id);
        self.notify(AppEvent::TabsChanged);
        done
    }

    /// Вынуть вкладку из разделения (`None` — активную): она остаётся открытой, сама по себе.
    pub fn unsplit(&self, id: Option<TabId>) {
        let mut tabs = self.tabs();
        if let Some(id) = id.or(tabs.active) {
            tabs.unsplit(id);
        }
        drop(tabs);
        self.notify(AppEvent::TabsChanged);
    }

    /// Разъединить разделение вкладки: все его вкладки — сами по себе.
    pub fn unsplit_all(&self, id: TabId) {
        let mut tabs = self.tabs();
        if let Some(at) = tabs.split_index(id) {
            tabs.splits.remove(at);
        }
        drop(tabs);
        self.notify(AppEvent::TabsChanged);
    }

    pub fn resize_split(&self, sizes: &[f32]) {
        self.tabs().resize_split(sizes);
        self.notify(AppEvent::TabsChanged);
    }

    /// Что в окне: разделение активной вкладки с долями ширины, иначе она одна.
    pub fn panes(&self) -> Vec<(TabId, f32)> {
        self.tabs().ready_panes()
    }

    pub fn browser(&self, id: TabId) -> Option<Browser> {
        self.tabs().list.iter().find(|tab| tab.id == id)?.live_browser()
    }

    /// Клавиатура — странице активной панели; у остальных панелей её забираем: иначе в каждой
    /// мигал бы курсор и выделение было бы «активным».
    pub fn focus_pane(&self) {
        let (active, browsers) = {
            let tabs = self.tabs();
            let browsers: Vec<(TabId, Browser)> = tabs
                .ready_panes()
                .iter()
                .filter_map(|(id, _)| tabs.list.iter().find(|tab| tab.id == *id))
                .filter_map(|tab| Some((tab.id, tab.browser.clone()?)))
                .collect();
            (tabs.active, browsers)
        };
        for focus in [false, true] {
            for (_, browser) in browsers.iter().filter(|(id, _)| (Some(*id) == active) == focus) {
                if let Some(host) = browser.host() {
                    host.set_focus(i32::from(focus));
                }
            }
        }
    }

    /// Первый переход попапа: да — один раз. Окно, открытое сразу с адресом, до него без документа,
    /// и скрипт нового документа (скриптлеты) Chromium применяет только со следующего.
    fn take_fresh_popup(&self, id: TabId) -> bool {
        self.tabs().get_mut(id).is_some_and(|tab| std::mem::take(&mut tab.fresh_popup))
    }

    fn set_popup_redo(&self, id: TabId, redo: String) {
        if let Some(tab) = self.tabs().get_mut(id) {
            tab.popup_redo = Some(redo);
        }
    }

    fn take_popup_redo(&self, id: TabId) -> Option<String> {
        self.tabs().get_mut(id).and_then(|tab| tab.popup_redo.take())
    }

    pub fn is_private_tab(&self, id: TabId) -> bool {
        self.tabs().list.iter().any(|tab| tab.id == id && tab.private)
    }

    pub fn set_profile_prefs(&self, settings: &Settings) {
        let prefs = ProfilePrefs {
            cookies: settings.block_third_party_cookies,
            do_not_track: settings.do_not_track,
            zoom: settings.zoom,
            hide_ip: settings.hide_ip,
            #[cfg(target_os = "windows")]
            download_folder: super::platform::ExtensionActions::get()
                .map(|_| PathBuf::from(&settings.download_folder)),
        };
        let old = std::mem::replace(&mut *self.profile_prefs.lock().unwrap(), prefs.clone());
        self.hide_ip.store(prefs.hide_ip, Ordering::Relaxed);
        if self.global_prefs_ready.load(Ordering::Relaxed) {
            if let Some(context) = request_context_get_global_context() {
                prefs.apply(&context, Some(&old));
            }
        }
        for context in self.space_contexts.lock().unwrap().values() {
            prefs.apply(context, Some(&old));
        }
        if old.hide_ip != prefs.hide_ip {
            for context in self.private_context.lock().unwrap().values() {
                set_ip_policy(context, prefs.hide_ip);
            }
        }
    }

    #[cfg(target_os = "windows")]
    pub fn extension_popup_download_handler(self: &Arc<Self>, tab: TabId) -> Option<DownloadHandler> {
        let space = self.tabs().get_mut(tab).filter(|tab| !tab.private)?.space;
        Some(PilotDownloadHandler::new(self.clone(), tab, false, space, false))
    }

    /// Окно — в инкогнито. Первую приватную вкладку откроет человек (панель новой вкладки).
    pub fn enter_private(&self, prefs: PrivatePrefs) {
        *self.private_prefs.lock().unwrap() = prefs;
        self.tabs().enter_private();
        self.notify(AppEvent::TabsChanged);
    }

    /// Обратно к обычным вкладкам; приватные закрываются без вопросов `onbeforeunload`, их
    /// хранилище отпускаем — Chromium сотрёт его с последней страницей.
    pub fn leave_private(&self) {
        let (window, ids) = {
            let mut tabs = self.tabs();
            tabs.leave_private();
            tabs.claim_panes();
            let ids: Vec<_> = tabs.list.iter().filter(|tab| tab.private && tab.owner == tabs.window).map(|tab| tab.id).collect();
            (tabs.window, ids)
        };
        for id in ids {
            self.discard(id);
        }
        self.clear_private_context(window);
        self.notify(AppEvent::TabsChanged);
    }

    fn clear_private_context(&self, window: u64) {
        self.private_context.lock().unwrap().remove(&window);
        permissions::clear_session(window);
        download_callbacks().lock().unwrap().retain(|(scope, _), _| *scope != Some(window));
        download_tabs().lock().unwrap().retain(|(scope, _), _| *scope != Some(window));
        download_renames().lock().unwrap().retain(|(scope, _), _| *scope != Some(window));
    }

    /// Хранилище инкогнито: создаётся с первой приватной страницей.
    fn private_context(&self, tab: TabId) -> Option<RequestContext> {
        let window = self.owner(tab)?;
        let mut contexts = self.private_context.lock().unwrap();
        if let Some(context) = contexts.get(&window) { return Some(context.clone()); }
        let settings = RequestContextSettings::default();
        let mut handler = PrivateContextHandler::new(*self.private_prefs.lock().unwrap(), self.hide_ip.load(Ordering::Relaxed));
        let context = request_context_create_context(Some(&settings), Some(&mut handler))?;
        contexts.insert(window, context.clone());
        crate::log!("private storage: created");
        Some(context)
    }

    pub fn space_profile_name(space: SpaceId) -> String {
        if space == 0 { "Default".to_owned() } else { format!("Space-{space}") }
    }

    fn space_path(&self, space: SpaceId) -> PathBuf {
        self.cef_root.join(Self::space_profile_name(space))
    }

    fn space_context(&self, space: SpaceId) -> Option<RequestContext> {
        // Только исходное пространство наследует профиль старых версий.
        if space == 0 { return request_context_get_global_context(); }
        let mut contexts = self.space_contexts.lock().unwrap();
        if let Some(context) = contexts.get(&space) { return Some(context.clone()); }
        let path = self.space_path(space);
        let path = path.to_str().filter(|_| path.is_absolute())?;
        let settings = RequestContextSettings { cache_path: CefString::from(path), ..Default::default() };
        let mut handler = SpaceContextHandler::new(self.profile_prefs.clone());
        let context = request_context_create_context(Some(&settings), Some(&mut handler))?;
        contexts.insert(space, context.clone());
        Some(context)
    }

    pub fn current_context(&self) -> Option<RequestContext> {
        let (space, active, private) = {
            let tabs = self.tabs();
            (tabs.space, tabs.active, tabs.private)
        };
        if private { self.private_context(active?) } else { self.space_context(space) }
    }

    pub fn current_space_browser(&self) -> Option<TabId> {
        let tabs = self.tabs();
        tabs.active.filter(|_| tabs.active_browser().is_some()).or_else(|| {
            tabs.shown().find(|tab| (tab.private || tab.space == tabs.space) && tab.live_browser().is_some()).map(|tab| tab.id)
        })
    }

    pub fn release_contexts(&self) {
        self.space_contexts.lock().unwrap().clear();
        self.private_context.lock().unwrap().clear();
    }

    /// Журнал: кто закрывает страницу — Pilot (`close`) или сама страница (`window.close()`, загрузка).
    fn on_closing(&self, id: TabId) {
        let tabs = self.tabs();
        let Some(tab) = tabs.list.iter().find(|tab| tab.id == id) else {
            return;
        };
        let by = if tab.close_requested || tab.restarting || tabs.exiting { "Pilot" } else { "the page" };
        crate::log!("tab {id}: closing, asked by {by}");
    }

    fn on_closed(&self, id: TabId) {
        crate::log!("tab {id}: closed");
        if let Some(osr) = self.osr() {
            osr.remove(id);
        }
        let mut tabs = self.tabs();
        let exiting = tabs.exiting;
        let Some(index) = tabs.position(id) else {
            return;
        };
        let tab = &mut tabs.list[index];
        tab.browser = None;
        tab.video_probe = None;
        tab.creating = false;
        tab.close_requested = false;
        tab.changing_space = false;
        if std::mem::take(&mut tab.restarting) && !exiting {
            tab.page.loading = false;
            drop(tabs);
            return self.notify(AppEvent::TabsChanged);
        }
        let pin = tab.pin_now();
        let owner = tab.owner;
        let private = tab.private;
        let previous = tabs.window;
        if tabs.windows.contains_key(&owner) { tabs.use_window(owner); }
        match pin {
            Some(pin) if !exiting => {
                let tab = &mut tabs.list[index];
                tab.pin = Some(pin.clone());
                tab.page = PageState {
                    url: pin.url,
                    title: pin.title,
                    ..Default::default()
                };
                tabs.put_to_sleep(id);
            }
            _ => tabs.remove(id),
        }
        let private_ended = private && !tabs.list.iter().any(|tab| tab.private && tab.owner == owner);
        tabs.claim_panes();
        tabs.use_window(previous);
        drop(tabs);
        if private_ended {
            self.clear_private_context(owner);
        }
        self.notify(AppEvent::TabClosed(owner));
    }

    pub fn run(&self, command: Command) {
        let Some(browser) = self.active_browser() else {
            return;
        };
        match command {
            Command::Go(url) => {
                if let Some(frame) = browser.main_frame() {
                    frame.load_url(Some(&CefString::from(url.as_str())));
                }
                if let Some(host) = browser.host() {
                    host.set_focus(1);
                }
            }
            Command::Back => browser.go_back(),
            Command::Forward => browser.go_forward(),
            Command::Reload => browser.reload(),
            Command::Stop => browser.stop_load(),
            Command::Zoom(step) => {
                if let Some(host) = browser.host() {
                    let command = match step {
                        1.. => ZoomCommand::IN,
                        0 => ZoomCommand::RESET,
                        _ => ZoomCommand::OUT,
                    };
                    host.zoom(command);
                }
            }
            Command::Edit(action) => {
                let Some(frame) = browser.focused_frame().or_else(|| browser.main_frame()) else {
                    return;
                };
                match action {
                    EditAction::Undo => frame.undo(),
                    EditAction::Redo => frame.redo(),
                    EditAction::Cut => frame.cut(),
                    EditAction::Copy => frame.copy(),
                    EditAction::Paste => frame.paste(),
                    EditAction::SelectAll => frame.select_all(),
                }
            }
            _ => {}
        }
    }

    fn on_after_created(&self, id: TabId, browser: &Browser) {
        // Здесь, а не событием: первый переход страницы начнётся только после этого вызова, и
        // ни один скрипт не застанет профиль без политики WebRTC.
        if !self.global_prefs_ready.load(Ordering::Relaxed) && !self.is_private_tab(id) {
            if let Some(context) = browser.host().and_then(|host| host.request_context()) {
                if context.is_global() != 0 {
                    let prefs = self.profile_prefs.lock().unwrap().clone();
                    prefs.apply(&context, None);
                    set_safe_browsing_off(&context);
                    self.global_prefs_ready.store(true, Ordering::Relaxed);
                }
            }
        }
        let (close, active) = {
            let mut tabs = self.tabs();
            let active = tabs.active == Some(id);
            let Some(tab) = tabs.get_mut(id) else {
                return;
            };
            tab.browser = Some(browser.clone());
            tab.creating = false;
            tab.video_probe = super::video::attach(browser, id, self.proxy.clone());
            (tab.close_requested, active)
        };
        let restarting = self.tabs().get_mut(id).is_some_and(|tab| tab.restarting);
        if !restarting {
            self.notify(AppEvent::BrowserReady(id));
        }
        if restarting {
            if let Some(host) = browser.host() {
                host.close_browser(1);
            }
        } else if close {
            self.close(Some(id));
        } else if active {
            if let Some(host) = browser.host() {
                host.set_focus(1);
            }
        }
        self.notify(AppEvent::TabsChanged);
    }

    /// Всплывающее окно страницы (вход через Google и т. п.) — новая вкладка под `opener`, но
    /// страницу создаёт сам CEF: так у неё остаётся `window.opener`, а `window.close()` закроет вкладку.
    fn adopt_popup(
        self: &Arc<Self>,
        opener: TabId,
        url: &str,
        background: bool,
        parent: sys::cef_window_handle_t,
    ) -> Option<(TabId, WindowInfo, BrowserSettings)> {
        let osr = self.osr()?;
        let mut tabs = self.tabs();
        let previous = tabs.window;
        let owner = tabs.get_mut(opener).filter(|tab| !tab.changing_space)?.owner;
        if owner != previous && !tabs.windows.contains_key(&owner) {
            return None;
        }
        tabs.use_window(owner);
        tabs.exiting = false;
        let id = tabs.allocate_id();
        let mut tab = Tab::new(id, url, "", None, tabs.clock);
        tab.creating = true;
        tab.page.loading = true;
        tab.opener = Some(opener);
        tab.fresh_popup = true;
        // Хранилище попапу Chromium даёт от открывшей страницы: и режим — её.
        let opener_tab = tabs.list.iter().find(|tab| tab.id == opener);
        tab.owner = opener_tab.map_or(tabs.window, |opener| opener.owner);
        tab.private = opener_tab.is_some_and(|opener| opener.private);
        tab.space = opener_tab.map_or(tabs.space, |opener| opener.space);
        let shown = tabs.shows(&tab);
        tabs.insert(tab, Some(opener));
        if shown && (!background || tabs.active.is_none()) {
            tabs.active = Some(id);
        }
        tabs.claim_panes();
        tabs.use_window(previous);
        drop(tabs);
        crate::log!("tab {id}: popup of tab {opener}: {url}");
        self.notify(AppEvent::TabsChanged);
        let (window_info, settings) = page_setup(osr, parent);
        Some((id, window_info, settings))
    }

    fn open_from_page(&self, opener: TabId, url: &str, background: bool) {
        if !self.tabs().get_mut(opener).is_some_and(|tab| !tab.changing_space) { return; }
        self.notify(AppEvent::Command(Command::Open {
            url: url.to_owned(),
            background,
            opener: Some(opener),
        }));
    }
}

fn page_setup(osr: &Osr, parent: sys::cef_window_handle_t) -> (WindowInfo, BrowserSettings) {
    let settings = BrowserSettings {
        windowless_frame_rate: osr.frame_rate(),
        // Без этого OSR рисует прозрачно: страницы без своего фона станут цвета интерфейса.
        background_color: 0xFFFF_FFFF,
        ..Default::default()
    };
    let window_info = WindowInfo {
        shared_texture_enabled: i32::from(osr.shared_textures()),
        ..Default::default()
    }
    .set_as_windowless(parent);
    (window_info, settings)
}

/// С чем запущен Pilot: `--url=…` или первый аргумент — так Windows отдаёт ссылку или файл
/// браузеру по умолчанию (`--single-argument %1`: всё после ключа — один аргумент, не ключи).
fn launch_target(line: &CommandLine) -> Option<String> {
    let value = line.switch_value(Some(&CefString::from("url")));
    let url = CefString::from(&value).to_string();
    if !url.is_empty() {
        return Some(url);
    }
    let mut arguments = CefStringList::new();
    line.arguments(Some(&mut arguments));
    // Строки списка приходят с завершающим нулём.
    let first = arguments.into_iter().next()?;
    let first = first.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!first.is_empty()).then(|| first.to_owned())
}

/// `load_url` привилегирован: цели от страницы пускаем только в http(s), иначе она
/// получит `file://` и другие схемы, закрытые для обычной навигации из рендерера.
pub fn is_web_url(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    url.starts_with("http://") || url.starts_with("https://")
}

/// `https://a.io:8443/path?q` → `https://a.io:8443`; не веб-адрес — пусто.
fn origin_of(url: &str) -> &str {
    let Some((scheme, rest)) = url.split_once("://") else {
        return "";
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    &url[..scheme.len() + 3 + host.len()]
}

/// Только схема — в журнал: адрес ссылки может нести личные данные.
pub fn scheme_of(url: &str) -> &str {
    url.split_once(':').map_or("", |(scheme, _)| scheme)
}

fn site(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or_default()
}

fn is_background(disposition: WindowOpenDisposition) -> bool {
    sys::cef_window_open_disposition_t::from(disposition)
        == sys::cef_window_open_disposition_t::CEF_WOD_NEW_BACKGROUND_TAB
}

fn opens_new_tab(disposition: WindowOpenDisposition) -> bool {
    use sys::cef_window_open_disposition_t::*;
    matches!(
        sys::cef_window_open_disposition_t::from(disposition),
        CEF_WOD_NEW_FOREGROUND_TAB | CEF_WOD_NEW_BACKGROUND_TAB | CEF_WOD_NEW_WINDOW | CEF_WOD_NEW_POPUP
    )
}

fn shortcut(event: &KeyEvent) -> Option<Command> {
    let flag = |mask: u32| event.modifiers & mask != 0;
    let key = keys::from_virtual_key(event.windows_key_code)?;
    keys::shortcut(
        flag(EVENTFLAG_CONTROL_DOWN),
        flag(EVENTFLAG_SHIFT_DOWN),
        flag(EVENTFLAG_ALT_DOWN),
        key,
    )
}

/// Пиксели фавиконки от страницы: размеры сверяем с буфером, прежде чем доверять.
fn favicon_pixels(image: &Image) -> Option<egui::ColorImage> {
    image_pixels(image, 2.0)
}

fn image_pixels(image: &Image, scale: f32) -> Option<egui::ColorImage> {
    if image.is_empty() != 0 {
        return None;
    }
    let (mut width, mut height) = (0, 0);
    let bitmap = image.as_bitmap(
        scale,
        ColorType::RGBA_8888,
        AlphaType::POSTMULTIPLIED,
        Some(&mut width),
        Some(&mut height),
    )?;
    let size = [usize::try_from(width).ok()?, usize::try_from(height).ok()?];
    let expected = size[0].checked_mul(size[1])?.checked_mul(4)?;
    if expected == 0 || expected != bitmap.size() {
        return None;
    }
    let mut pixels = vec![0; expected];
    bitmap.data(Some(&mut pixels), 0);
    Some(egui::ColorImage::from_rgba_unmultiplied(size, &pixels))
}

fn favicon_png(image: &Image) -> Option<Vec<u8>> {
    let (mut width, mut height) = (0, 0);
    let png = image.as_png(2.0, 1, Some(&mut width), Some(&mut height))?;
    let mut bytes = vec![0; png.size()];
    (png.data(Some(&mut bytes), 0) == bytes.len()).then_some(bytes)
}

/// Значок из `favicons` (PNG с диска) — через декодер Chromium, как и значки страниц.
pub fn decode_favicon(png: &[u8]) -> Option<egui::ColorImage> {
    let image = image_create()?;
    if image.add_png(2.0, Some(png)) == 0 {
        return None;
    }
    favicon_pixels(&image)
}

/// Возможности Chromium, выключенные в Pilot для совместимости и приватности.
/// О фоновых обращениях и слежке — в docs/SECURITY.md.
pub const OFF_FEATURES: &[&str] = &[
    // В CEF OSR встроенный платёжный диалог не открывается. Без PaymentRequest
    // Google Pay использует веб-попап: https://github.com/chromiumembedded/cef/issues/4165
    "WebPayments",
    // FedCM (browser-mediated sign-in, used by Google One Tap): Chromium's account chooser needs a
    // Chrome tab, so with Alloy-style OSR pages the browser process crashed (musescore.com). Without
    // it, sites fall back to their own sign-in iframe or popup. Test: scripts/tests/run-fedcm.ps1.
    "FedCm",
    // «Режим ИИ» поиска Google: при запуске спрашивает www.google.com, положен ли он (страна, язык).
    "AimEnabled",
    // Предварительное соединение с поисковиком при старте и смене фокуса.
    "PreconnectToSearch",
    // Серверы (в том числе CDN списков фильтров) могут просить отчёты о сетевых запросах.
    "NetworkErrorLogging",
    // Сверка часов с clients2.google.com.
    "NetworkTimeServiceQuerying",
    // Подсказки «оптимизации страниц» с серверов Google.
    "OptimizationHints",
    // Рекламные интерфейсы Privacy Sandbox: браузер сам считает интересы человека по истории,
    // хранит рекламные группы, проводит аукционы и шлёт рекламным сетям отчёты о покупках.
    "BrowsingTopics",
    "Fledge",
    "AdInterestGroupAPI",
    "ConversionMeasurement",
    "FencedFrames",
];

/// Их же части, которые выключаются только со стороны страницы (имена Blink).
pub const OFF_PAGE_FEATURES: &[&str] = &["TopicsAPI", "AttributionReporting", "PrivateStateTokens", "FencedFrames"];

wrap_app! {
    pub struct PilotApp {
        engine: Arc<Engine>,
        // Ключи Chromium браузерного процесса: имя и значение.
        switches: Vec<(String, Option<String>)>,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let browser_process = process_type.is_none_or(|kind| kind.to_string().is_empty());
            let Some(command_line) = command_line.filter(|_| browser_process) else {
                return;
            };
            for (name, value) in &self.switches {
                let list = name.ends_with("-features");
                let name = CefString::from(name.as_str());
                match value {
                    Some(value) => {
                        // Списки возможностей дополняем: у CEF и в командной строке могут быть свои,
                        // а повторный ключ заменил бы их.
                        let old = CefString::from(&command_line.switch_value(Some(&name))).to_string();
                        let value = if list && !old.is_empty() { format!("{old},{value}") } else { value.clone() };
                        command_line.append_switch_with_value(Some(&name), Some(&CefString::from(value.as_str())));
                    }
                    None => command_line.append_switch(Some(&name)),
                }
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(PilotProcessHandler::new(self.engine.clone()))
        }
    }
}

wrap_browser_process_handler! {
    struct PilotProcessHandler {
        engine: Arc<Engine>,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            self.engine.notify(AppEvent::ContextReady);
        }

        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            self.engine.notify(AppEvent::Pump(delay_ms));
        }

        /// Pilot запустили ещё раз (ссылка из другой программы, ярлык): второй экземпляр отдал
        /// свою командную строку и вышел. Открываем здесь.
        fn on_already_running_app_relaunch(
            &self,
            command_line: Option<&mut CommandLine>,
            _current_directory: Option<&CefString>,
        ) -> c_int {
            let target = command_line.and_then(|line| launch_target(line));
            self.engine.send(Command::OpenExternal(target.unwrap_or_default()));
            1
        }
    }
}

wrap_client! {
    struct PilotClient {
        engine: Arc<Engine>,
        tab: TabId,
        private: bool,
        space: SpaceId,
    }

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(PilotDisplayHandler::new(self.engine.clone(), self.tab))
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(PilotKeyboardHandler::new(self.engine.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(PilotLifeSpanHandler::new(self.engine.clone(), self.tab, self.space))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(PilotLoadHandler::new(self.engine.clone(), self.tab))
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(PilotContextMenu::new(self.engine.clone(), self.tab))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(PilotRequestHandler::new(self.engine.clone(), self.tab))
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(PilotDownloadHandler::new(self.engine.clone(), self.tab, self.private, self.space, true))
        }

        fn audio_handler(&self) -> Option<AudioHandler> {
            Some(PilotAudioHandler::new(self.engine.clone(), self.tab))
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(PilotPermissionHandler::new(self.engine.clone(), self.tab))
        }

        fn find_handler(&self) -> Option<FindHandler> {
            Some(PilotFindHandler::new(self.engine.clone(), self.tab))
        }

        fn render_handler(&self) -> Option<RenderHandler> {
            let osr = self.engine.osr()?.clone();
            Some(osr::render_handler(osr, self.tab))
        }
    }
}

/// Настройки, которые приватное хранилище берёт из обычных: свои у него с нуля.
#[derive(Clone, Copy, Debug, Default)]
pub struct PrivatePrefs {
    pub do_not_track: bool,
}

#[derive(Clone, Default)]
struct ProfilePrefs {
    cookies: bool,
    do_not_track: bool,
    zoom: u32,
    hide_ip: bool,
    #[cfg(target_os = "windows")]
    download_folder: Option<PathBuf>,
}

impl ProfilePrefs {
    fn apply(&self, context: &RequestContext, old: Option<&Self>) {
        if old.is_none_or(|old| old.cookies != self.cookies) {
            set_pref(context, "profile.cookie_controls_mode", &|value| {
                value.set_int(i32::from(self.cookies));
            });
        }
        if old.is_none_or(|old| old.do_not_track != self.do_not_track) {
            set_pref(context, "enable_do_not_track", &|value| {
                value.set_bool(i32::from(self.do_not_track));
            });
        }
        if old.is_none_or(|old| old.zoom != self.zoom) {
            if let Some(levels) = dictionary_value_create() {
                levels.set_double(Some(&CefString::from("x")), super::settings::zoom_level(self.zoom));
                set_pref(context, "partition.default_zoom_level", &|value| {
                    value.set_dictionary(Some(&mut levels.clone()));
                });
            }
        }
        if old.is_none_or(|old| old.hide_ip != self.hide_ip) {
            set_ip_policy(context, self.hide_ip);
        }
        #[cfg(target_os = "windows")]
        if let Some(folder) = &self.download_folder {
            if old.is_none_or(|old| old.download_folder.as_ref() != Some(folder)) {
                // The extension API uses Chromium's own download target determiner.
                let folder = downloads::resolve_folder(folder.clone());
                set_pref(context, "download.default_directory", &|value| {
                    value.set_string(Some(&CefString::from(folder.to_string_lossy().as_ref())));
                });
            }
        }
    }
}

wrap_request_context_handler! {
    struct SpaceContextHandler {
        prefs: Arc<Mutex<ProfilePrefs>>,
    }

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, context: Option<&mut RequestContext>) {
            if let Some(context) = context {
                let prefs = self.prefs.lock().unwrap().clone();
                prefs.apply(context, None);
                set_safe_browsing_off(context);
            }
        }
    }
}

/// Настройка профиля Chromium. `false` — не принята (причина в журнале).
fn set_pref(context: &RequestContext, name: &str, fill: &dyn Fn(&Value)) -> bool {
    let Some(mut value) = value_create() else {
        return false;
    };
    fill(&value);
    // Не пустая: пустую `CefString` cef-rs передаёт нулевым указателем, и CEF сразу отвечает
    // отказом (`error` — обязательный параметр).
    let mut error = CefString::from(" ");
    let set = context.set_preference(Some(&CefString::from(name)), Some(&mut value), Some(&mut error)) != 0;
    if !set {
        crate::log!("settings: {name}: {error}");
    }
    set
}

/// WebRTC (звонки, видеосвязь) умеет слать пакеты мимо прокси, и сайт видит настоящий адрес
/// компьютера. `disable_non_proxied_udp`: только через прокси, без прокси — только TCP; адресов
/// компьютера страница не получает вовсе. Ключ `--force-webrtc-ip-handling-policy` не годится:
/// его читает один content_shell.
fn set_ip_policy(context: &RequestContext, hide: bool) -> bool {
    let policy = if hide { "disable_non_proxied_udp" } else { "default" };
    set_pref(context, "webrtc.ip_handling_policy", &|value| {
        value.set_string(Some(&CefString::from(policy)));
    })
}

/// Safe Browsing без ключа Google не работает (на запрос списков сервер отвечает 400), но раз в
/// полчаса стучится к safebrowsing.googleapis.com. Выключаем, пока защиты за ним нет.
fn set_safe_browsing_off(context: &RequestContext) {
    set_pref(context, "safebrowsing.enabled", &|value| {
        value.set_bool(0);
    });
}

// Приватное хранилище готово: его настройки. Сторонние cookies в нём закрыты всегда, как в Chrome.
wrap_request_context_handler! {
    struct PrivateContextHandler {
        prefs: PrivatePrefs,
        hide_ip: bool,
    }

    impl RequestContextHandler {
        fn on_request_context_initialized(&self, context: Option<&mut RequestContext>) {
            let Some(context) = context else {
                return;
            };
            set_pref(context, "profile.cookie_controls_mode", &|value| {
                value.set_int(1);
            });
            set_pref(context, "enable_do_not_track", &|value| {
                value.set_bool(i32::from(self.prefs.do_not_track));
            });
            set_ip_policy(context, self.hide_ip);
            set_safe_browsing_off(context);
        }
    }
}

// Совпадения ищет и подсвечивает сам Chromium (в процессе страницы): сюда — только счёт.
wrap_find_handler! {
    struct PilotFindHandler {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: c_int,
            count: c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: c_int,
            final_update: c_int,
        ) {
            self.engine.notify(AppEvent::FindResult {
                tab: self.tab,
                active: active_match_ordinal,
                count,
                final_update: final_update != 0,
            });
        }
    }
}

// Звук не перехватываем (перехват его глушит): отказ от перехвата — всё, что здесь нужно. Но
// спрашивает CEF каждый раз, когда вкладка зазвучала, — единственный его знак о звуке.
wrap_audio_handler! {
    struct PilotAudioHandler {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl AudioHandler {
        fn audio_parameters(&self, _browser: Option<&mut Browser>, _params: Option<&mut AudioParameters>) -> c_int {
            self.engine.notify(AppEvent::Sound(self.tab, super::video::Heard::Audible));
            0
        }
    }
}

// Загрузки: сразу в папку из настроек (без вопроса, как в Chrome по умолчанию), ход — в интерфейс.
wrap_download_handler! {
    struct PilotDownloadHandler {
        engine: Arc<Engine>,
        tab: TabId,
        private: bool,
        space: SpaceId,
        close_blank_tab: bool,
    }

    impl DownloadHandler {
        fn can_download(&self, _browser: Option<&mut Browser>, _url: Option<&CefString>, _method: Option<&CefString>) -> c_int {
            1
        }

        fn on_before_download(
            &self,
            browser: Option<&mut Browser>,
            item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> c_int {
            let Some(callback) = callback else {
                return 0;
            };
            let dir = downloads::current_folder();
            let _ = std::fs::create_dir_all(&dir);
            let suggested = suggested_name.map(CefString::to_string).unwrap_or_default();
            let text = |value: CefStringUserfree| CefString::from(&value).to_string();
            let guess = item.as_deref().and_then(|item| {
                downloads::guessed_text(&text(item.url()), &text(item.mime_type()), &text(item.suggested_file_name()), &suggested)
            });
            let path = downloads::target(&dir, guess.as_deref().unwrap_or(&suggested));
            callback.cont(Some(&CefString::from(path.to_string_lossy().as_ref())), 0);
            if let Some(item) = item.as_deref().filter(|_| guess.is_some()) {
                let id = if self.private { item.id() } else { self.engine.download_id(self.space, item.id()) };
                download_renames().lock().unwrap().insert((self.engine.private_owner(self.tab), id), None);
            }
            // Вкладка открыта только ради файла (ссылка в новой вкладке, адрес файла): пустую
            // закроем, как Chrome, — но когда файл загрузится: с вкладкой CEF отменяет и загрузку.
            if let Some(item) = item.filter(|_| self.close_blank_tab && self.engine.blank(self.tab, self.space)) {
                let id = if self.private { item.id() } else { self.engine.download_id(self.space, item.id()) };
                download_tabs().lock().unwrap().insert((self.engine.private_owner(self.tab), id), self.tab);
            }
            1
        }

        fn on_download_updated(&self, _browser: Option<&mut Browser>, item: Option<&mut DownloadItem>, callback: Option<&mut DownloadItemCallback>) {
            let Some(item) = item.filter(|item| item.is_valid() != 0) else {
                return;
            };
            let text = |value: CefStringUserfree| CefString::from(&value).to_string();
            let path = text(item.full_path());
            let state = if item.is_complete() != 0 {
                downloads::State::Done
            } else if item.is_canceled() != 0 {
                downloads::State::Canceled
            } else if item.is_interrupted() != 0 {
                downloads::State::Failed
            } else {
                downloads::State::Active
            };
            let scope = self.engine.private_owner(self.tab);
            if self.private && scope.is_none() {
                return;
            }
            let id = if self.private { item.id() } else { self.engine.download_id(self.space, item.id()) };
            let key = (scope, id);
            let mut callbacks = download_callbacks().lock().unwrap();
            match (state, callback) {
                (downloads::State::Active, Some(callback)) => {
                    callbacks.insert(key, callback.clone());
                }
                _ => {
                    callbacks.remove(&key);
                }
            }
            drop(callbacks);
            if state != downloads::State::Active {
                let tab = download_tabs().lock().unwrap().remove(&key);
                // Пока файл грузился, во вкладке могли открыть страницу: тогда оставляем.
                if let Some(tab) = tab.filter(|&tab| self.engine.blank(tab, self.space) && self.engine.tabs().list.len() > 1) {
                    self.engine.notify(AppEvent::Command(Command::Close(Some(tab))));
                }
            }
            // Before `on_before_download` there is no path yet: skip such updates. On cancel Chromium
            // clears the path (the file is deleted), but the update still matters: `List::update`
            // keeps the earlier path.
            if path.is_empty() && state == downloads::State::Active {
                return;
            }
            // The extension was Chromium's guess (`downloads::guessed_text`): by content once done.
            // Later updates still carry the old path. A canceled or failed one is forgotten.
            let path = {
                let mut renames = download_renames().lock().unwrap();
                if matches!(state, downloads::State::Canceled | downloads::State::Failed) {
                    renames.remove(&key);
                }
                match renames.get_mut(&key) {
                    Some(renamed @ None) if state == downloads::State::Done && !path.is_empty() => {
                        let fixed = downloads::fix_extension(std::path::Path::new(&path));
                        crate::log!("download: extension by content: {}", fixed.display());
                        *renamed = Some(fixed.clone());
                        fixed
                    }
                    Some(Some(renamed)) => renamed.clone(),
                    _ => path.into(),
                }
            };
            self.engine.notify(AppEvent::Download(self.tab, downloads::Download {
                id,
                private: self.private,
                url: text(item.url()),
                path,
                received: item.received_bytes(),
                total: item.total_bytes(),
                speed: item.current_speed(),
                state,
                at: super::tidy::unix_now(),
            }));
        }
    }
}

/// Идущие загрузки: номер → чем их отменить.
type DownloadKey = (Option<u64>, u32);

fn download_callbacks() -> &'static Mutex<HashMap<DownloadKey, DownloadItemCallback>> {
    static CALLBACKS: OnceLock<Mutex<HashMap<DownloadKey, DownloadItemCallback>>> = OnceLock::new();
    CALLBACKS.get_or_init(Default::default)
}

/// Downloads named by Chromium's text guess: number → the path after the content check
/// (`None` until the file is done).
fn download_renames() -> &'static Mutex<HashMap<DownloadKey, Option<std::path::PathBuf>>> {
    static RENAMES: OnceLock<Mutex<HashMap<DownloadKey, Option<std::path::PathBuf>>>> = OnceLock::new();
    RENAMES.get_or_init(Default::default)
}

/// Загрузки из пустых вкладок: номер → вкладка, закрыть по окончании.
fn download_tabs() -> &'static Mutex<HashMap<DownloadKey, TabId>> {
    static TABS: OnceLock<Mutex<HashMap<DownloadKey, TabId>>> = OnceLock::new();
    TABS.get_or_init(Default::default)
}

pub fn cancel_download(scope: Option<u64>, id: u32) {
    let callback = download_callbacks().lock().unwrap().remove(&(scope, id));
    if let Some(callback) = callback {
        callback.cancel();
    }
}

// Камера, местоположение и прочее: решение из настроек или вопрос в интерфейсе (`permissions`).
wrap_permission_handler! {
    struct PilotPermissionHandler {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> c_int {
            let Some(callback) = callback else {
                return 0;
            };
            let origin = permissions::origin(&requesting_origin.map(CefString::to_string).unwrap_or_default());
            let kinds = permissions::from_media(requested_permissions);
            match permissions::decided(self.engine.private_owner(self.tab), &origin, &kinds) {
                Some(true) => callback.cont(requested_permissions),
                Some(false) => callback.cancel(),
                None => self.engine.ask(self.tab, origin, kinds, permissions::Reply::Media(callback.clone(), requested_permissions)),
            }
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> c_int {
            let Some(callback) = callback else {
                return 0;
            };
            let origin = permissions::origin(&requesting_origin.map(CefString::to_string).unwrap_or_default());
            let kinds = permissions::from_prompt(requested_permissions);
            match permissions::decided(self.engine.private_owner(self.tab), &origin, &kinds) {
                Some(true) => callback.cont(PermissionRequestResult::ACCEPT),
                Some(false) => callback.cont(PermissionRequestResult::DENY),
                None => self.engine.ask(self.tab, origin, kinds, permissions::Reply::Prompt(callback.clone())),
            }
            1
        }
    }
}

wrap_display_handler! {
    struct PilotDisplayHandler {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if !frame.is_some_and(|frame| frame.is_main() != 0) {
                return;
            }
            let url = url.map(CefString::to_string).unwrap_or_default();
            let mut new_site = false;
            self.engine.update(self.tab, |page| {
                new_site = site(&page.url) != site(&url);
                page.url = url;
            });
            if new_site {
                self.engine.notify(AppEvent::Favicon(self.tab, None));
            }
        }

        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: CursorHandle,
            type_: CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> c_int {
            self.engine.notify(AppEvent::Cursor(self.tab, osr::cursor_icon(type_)));
            1
        }

        fn on_tooltip(&self, _browser: Option<&mut Browser>, text: Option<&mut CefString>) -> c_int {
            let text = text.map(|text| text.to_string()).unwrap_or_default();
            self.engine.notify(AppEvent::Tooltip(self.tab, text));
            1
        }

        fn on_media_access_change(&self, _browser: Option<&mut Browser>, video: c_int, audio: c_int) {
            self.engine.notify(AppEvent::MediaAccess(self.tab, video != 0 || audio != 0));
        }

        fn on_fullscreen_mode_change(&self, _browser: Option<&mut Browser>, fullscreen: c_int) {
            self.engine.notify(AppEvent::Fullscreen(self.tab, fullscreen != 0));
        }

        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(CefString::to_string).unwrap_or_default();
            self.engine.update(self.tab, |page| page.title = title);
        }

        fn on_favicon_urlchange(
            &self,
            browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            // `clone()` списка в cef-rs даёт пустую копию: забираем сам список.
            let url = icon_urls.and_then(|urls| std::mem::take(urls).into_iter().next());
            let host = browser.and_then(|browser| browser.host());
            let (Some(url), Some(host)) = (url, host) else {
                self.engine.notify(AppEvent::Favicon(self.tab, None));
                return;
            };
            let mut callback = FaviconCallback::new(self.engine.clone(), self.tab);
            // is_favicon: без cookie и через кэш фавиконок.
            host.download_image(Some(&CefString::from(url.as_str())), 1, FAVICON_SIZE, 0, Some(&mut callback));
        }
    }
}

wrap_download_image_callback! {
    struct FaviconCallback {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            _image_url: Option<&CefString>,
            _http_status_code: c_int,
            image: Option<&mut Image>,
        ) {
            let Some(image) = image else {
                return;
            };
            if let Some(pixels) = favicon_pixels(image) {
                let png = favicon_png(image);
                self.engine.notify(AppEvent::Favicon(self.tab, Some((pixels, png.unwrap_or_default()))));
            }
        }
    }
}

wrap_download_image_callback! {
    struct CopyImageCallback {
        engine: Arc<Engine>,
    }

    impl DownloadImageCallback {
        fn on_download_image_finished(
            &self,
            _image_url: Option<&CefString>,
            _http_status_code: c_int,
            image: Option<&mut Image>,
        ) {
            // В исходном размере: представление для масштаба 1.
            let image = image.and_then(|image| image_pixels(image, 1.0));
            self.engine.notify(AppEvent::ImageCopied(image));
        }
    }
}

wrap_keyboard_handler! {
    struct PilotKeyboardHandler {
        engine: Arc<Engine>,
    }

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut sys::MSG>,
            _is_keyboard_shortcut: Option<&mut c_int>,
        ) -> c_int {
            let Some(event) = event.filter(|event| event.type_ == KeyEventType::RAWKEYDOWN) else {
                return 0;
            };
            match shortcut(event) {
                Some(command) => {
                    self.engine.notify(AppEvent::Command(command));
                    1
                }
                None => 0,
            }
        }
    }
}

wrap_life_span_handler! {
    struct PilotLifeSpanHandler {
        engine: Arc<Engine>,
        tab: TabId,
        space: SpaceId,
    }

    impl LifeSpanHandler {
        // Попап — вкладка с `window.opener` (`adopt_popup`). Без жеста пользователя — блокируем.
        // Пустой адрес/about:blank: окно открывают пустым и ведут скриптом (так делают входы).
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: c_int,
            _popup_features: Option<&PopupFeatures>,
            window_info: Option<&mut WindowInfo>,
            client: Option<&mut Option<Client>>,
            settings: Option<&mut BrowserSettings>,
            extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut c_int>,
        ) -> c_int {
            let url = target_url.map(CefString::to_string).unwrap_or_default();
            let blank = url.is_empty() || url == "about:blank";
            if user_gesture == 0 || !(is_web_url(&url) || blank) {
                crate::log!("popup blocked: {url}");
                return 1;
            }
            let background = is_background(target_disposition);
            let parent = browser.and_then(|browser| browser.host()).map(|host| host.window_handle());
            if let (Some(parent), Some(window_info), Some(client), Some(settings)) = (parent, window_info, client, settings) {
                if let Some((id, info, page)) = self.engine.adopt_popup(self.tab, &url, background, parent) {
                    *window_info = info;
                    *settings = page;
                    let private = self.engine.is_private_tab(id);
                    *client = Some(PilotClient::new(self.engine.clone(), id, private, self.space));
                    if let Some(extra_info) = extra_info {
                        let minutes = self.engine.site_time_offset(self.space, private);
                        *extra_info = super::site_clock::browser_info(minutes);
                    }
                    return 0;
                }
            }
            if !blank {
                self.engine.open_from_page(self.tab, &url, background);
            }
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                self.engine.on_after_created(self.tab, browser);
            }
        }

        fn do_close(&self, _browser: Option<&mut Browser>) -> c_int {
            self.engine.on_closing(self.tab);
            0
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            self.engine.on_closed(self.tab);
        }
    }
}

wrap_load_handler! {
    struct PilotLoadHandler {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: c_int,
            can_go_back: c_int,
            can_go_forward: c_int,
        ) {
            self.engine.update(self.tab, |page| {
                page.loading = is_loading != 0;
                page.can_go_back = can_go_back != 0;
                page.can_go_forward = can_go_forward != 0;
            });
        }

        fn on_load_start(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            if let Some(frame) = frame.filter(|frame| frame.is_main() != 0) {
                // Новая страница считает, что клавиатура у неё (до первого документа `set_focus`
                // не действует). В окне она может стоять рядом с активной (разделение): курсор
                // мигал бы в обеих.
                if self.engine.active() != Some(self.tab) {
                    if let Some(host) = browser.and_then(|browser| browser.host()) {
                        host.set_focus(0);
                    }
                }
                if CefString::from(&frame.url()).to_string() == "about:blank" {
                    if let Some(url) = self.engine.take_popup_redo(self.tab) {
                        self.engine.notify(AppEvent::Renavigate(self.tab, url));
                    }
                }
                self.engine.update(self.tab, |page| {
                    page.error = None;
                    page.loaded = true;
                });
                self.engine.notify(AppEvent::DevTools(self.tab, super::video::setup()));
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            _failed_url: Option<&CefString>,
        ) {
            let aborted = sys::cef_errorcode_t::from(error_code) == sys::cef_errorcode_t::ERR_ABORTED;
            if !aborted && frame.is_some_and(|frame| frame.is_main() != 0) {
                let text = error_text.map(CefString::to_string).unwrap_or_default();
                self.engine.update(self.tab, |page| page.error = Some(text));
            }
        }
    }
}

wrap_request_handler! {
    struct PilotRequestHandler {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl RequestHandler {
        // До запроса главного документа: скриптлеты для нового адреса успеют встать раньше
        // его скриптов (`Page.addScriptToEvaluateOnNewDocument`).
        // Ссылки не для браузера (`tg:`…) Chromium не открывает («unknown url scheme»): переход
        // отменяем и спрашиваем, отдать ли адрес Windows.
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: c_int,
            is_redirect: c_int,
        ) -> c_int {
            if let Some(request) = request.as_deref() {
                let url = CefString::from(&request.url()).to_string();
                match permissions::external_scheme(&url) {
                    Some(permissions::External::Denied(scheme)) => {
                        crate::log!("external: denied {scheme}:");
                        return 1;
                    }
                    Some(permissions::External::Ask(scheme)) => {
                        let page = frame.as_deref().map(|frame| CefString::from(&frame.url()).to_string()).unwrap_or_default();
                        let origin = permissions::origin(&format!("{}/", origin_of(&page)));
                        let detail = format!("{scheme}:");
                        self.engine.ask_detailed(self.tab, origin, vec![permissions::APPS], detail, permissions::Reply::External(url));
                        return 1;
                    }
                    None => {}
                }
            }
            if frame.is_some_and(|frame| frame.is_main() != 0) {
                if let Some(request) = request {
                    let url = CefString::from(&request.url()).to_string();
                    let scriptlet = super::shield::scriptlet(&url);
                    // Попап (ссылка в новой вкладке): его первый документ скриптлеты не получат —
                    // реклама YouTube проходила. Переход отменяем, окно ставим на `about:blank`, с него
                    // идём на адрес (`on_load_start`) — оба раза переходом самой страницы, так
                    // `window.opener` остаётся. POST не повторить — его не трогаем.
                    let get = CefString::from(&request.method()).to_string().eq_ignore_ascii_case("GET");
                    let web = url.starts_with("http:") || url.starts_with("https:");
                    let redo = web && self.engine.take_fresh_popup(self.tab) && scriptlet.is_some() && get && is_redirect == 0;
                    self.engine.notify(AppEvent::Scriptlet(self.tab, scriptlet));
                    if redo {
                        crate::log!("tab {}: popup navigation redone after scriptlets", self.tab);
                        self.engine.set_popup_redo(self.tab, url);
                        self.engine.notify(AppEvent::Renavigate(self.tab, "about:blank".to_owned()));
                        return 1;
                    }
                }
            }
            0
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: c_int,
            _is_download: c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut c_int>,
        ) -> Option<ResourceRequestHandler> {
            Some(PilotResourceHandler::new(self.engine.clone(), self.tab))
        }

        // Ctrl+клик и средний клик по ссылке приходят сюда, а не в `on_before_popup`.
        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: c_int,
        ) -> c_int {
            if !opens_new_tab(target_disposition) {
                return 0;
            }
            let url = target_url.map(CefString::to_string).unwrap_or_default();
            if user_gesture != 0 && is_web_url(&url) {
                self.engine.open_from_page(self.tab, &url, is_background(target_disposition));
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    struct PilotContextMenu {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl ContextMenuHandler {
        // Меню CEF не показываем: своё рисует интерфейс, действия — через `Command`.
        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> c_int {
            if let Some(callback) = callback {
                callback.cancel();
            }
            let Some(params) = params else {
                return 1;
            };
            let text = |value: CefStringUserfree| CefString::from(&value).to_string();
            let image = if params.has_image_contents() != 0 { text(params.source_url()) } else { String::new() };
            let menu = PageMenu {
                tab: self.tab,
                x: params.xcoord() as f32,
                y: params.ycoord() as f32,
                link: text(params.link_url()),
                image,
                selection: text(params.selection_text()),
                editable: params.is_editable() != 0,
                edit: sys::cef_context_menu_edit_state_flags_t::from(params.edit_state_flags()).0,
            };
            self.engine.notify(AppEvent::PageMenu(menu));
            1
        }
    }
}

// Сетевой поток CEF: каждый запрос страницы — через блокировщик (`shield`).
wrap_resource_request_handler! {
    struct PilotResourceHandler {
        engine: Arc<Engine>,
        tab: TabId,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CONTINUE;
            };
            let resource = request.resource_type();
            let main = sys::cef_resource_type_t::from(resource) == sys::cef_resource_type_t::RT_MAIN_FRAME;
            if main {
                super::shield::reset(self.tab);
            }
            let url = CefString::from(&request.url()).to_string();
            let page = browser
                .and_then(|browser| browser.main_frame())
                .map(|frame| CefString::from(&frame.url()).to_string())
                .unwrap_or_default();
            let document = frame.map(|frame| CefString::from(&frame.url()).to_string()).unwrap_or_default();
            let method = CefString::from(&request.method()).to_string();
            match super::shield::check(&url, &page, &document, resource, &method) {
                Verdict::Block => {
                    super::shield::note_blocked(self.tab);
                    self.engine.notify(AppEvent::Blocked(self.tab));
                    return ReturnValue::CANCEL;
                }
                // Новый адрес запроса Chromium принимает как перенаправление.
                Verdict::Clean(clean) => {
                    request.set_url(Some(&CefString::from(clean.as_str())));
                    if main {
                        log_cleaned(&self.engine, self.tab, &url, &clean);
                    }
                }
                Verdict::Pass => {}
            }
            ReturnValue::CONTINUE
        }

        // Метки отслеживания часто дописывает сервер, перенаправляя (щелчок по рекламе, рассылка).
        fn on_resource_redirect(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _response: Option<&mut Response>,
            new_url: Option<&mut CefString>,
        ) {
            let (Some(request), Some(new_url)) = (request, new_url) else {
                return;
            };
            let resource = request.resource_type();
            let url = new_url.to_string();
            let page = browser
                .and_then(|browser| browser.main_frame())
                .map(|frame| CefString::from(&frame.url()).to_string())
                .unwrap_or_default();
            let document = frame.map(|frame| CefString::from(&frame.url()).to_string()).unwrap_or_default();
            let method = CefString::from(&request.method()).to_string();
            if let Verdict::Clean(clean) = super::shield::check(&url, &page, &document, resource, &method) {
                if new_url.try_set(&clean) && sys::cef_resource_type_t::from(resource) == sys::cef_resource_type_t::RT_MAIN_FRAME {
                    log_cleaned(&self.engine, self.tab, &url, &clean);
                }
            }
        }
    }
}

/// В журнал — сайт и сколько меток убрано; адреса приватных вкладок в журнал не идут.
fn log_cleaned(engine: &Engine, tab: TabId, url: &str, clean: &str) {
    if !engine.is_private_tab(tab) {
        let count = |url: &str| url.split_once('?').map_or(0, |(_, query)| query.split('#').next().unwrap_or("").split('&').count());
        crate::log!("adblock: tab {tab}: {} tracking parameters removed, {}", count(url).saturating_sub(count(clean)), super::tidy::hostname(clean));
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_PANES, Section, Space, Tab, TabId, Tabs, favorite_rows, is_web_url, site};
    use crate::shared::session::{Pin, SavedSpace, SavedTab, Session};

    #[test]
    fn spaces_keep_their_tabs_and_share_favorites() {
        let mut tabs = Tabs::default();
        tabs.spaces.push(Space { id: 1, name: "Дом".into(), color: 2, site_time_offset_minutes: 0 });
        let favorite = Pin { url: "https://mail.test/".into(), title: "Mail".into(), favorite: true, row: false };
        tabs.list.push(Tab::new(0, "https://mail.test/", "", Some(favorite), 0));
        for (id, space) in [(2, 1), (1, 0), (3, 0), (4, 1)] {
            let pin = (id == 2).then(|| Pin { url: "https://a.test/".into(), title: "Pinned".into(), favorite: false, row: false });
            let mut tab = Tab::new(id, "https://a.test/", "", pin, 0);
            tab.space = space;
            tab.creating = id == 3;
            tabs.list.push(tab);
        }
        let shown = |tabs: &Tabs| tabs.shown().map(|tab| tab.id).collect::<Vec<_>>();
        tabs.active = Some(3);
        assert_eq!(shown(&tabs), [0, 1, 3]);
        tabs.select_space(1);
        assert_eq!(shown(&tabs), [0, 2, 4], "favorites in every space");
        assert_eq!(tabs.active, None, "the first pinned tab isn't opened automatically");
        tabs.select_space(0);
        assert_eq!(tabs.active, Some(3), "return to the page that was already opening");
        tabs.remove(3);
        assert_eq!(tabs.active, Some(1), "neighbour in the same space");

        // Сессия: пространства, их активные вкладки, вкладки по пространствам.
        let session = Session {
            spaces: vec![
                SavedSpace { id: None, name: "Работа".into(), color: 0, site_time_offset_minutes: 0, active: Some(1) },
                SavedSpace { id: None, name: "Дом".into(), color: 2, site_time_offset_minutes: 0, active: Some(2) },
            ],
            space: 1,
            ..Session::new(
                vec![
                    SavedTab { url: "https://w.test/".into(), ..Default::default() },
                    SavedTab { url: "https://x.test/".into(), ..Default::default() },
                    SavedTab { url: "https://h.test/".into(), space: 1, ..Default::default() },
                    SavedTab { url: "https://lost.test/".into(), space: 7, ..Default::default() },
                ],
                Some(2),
            )
        };
        let mut tabs = Tabs::default();
        tabs.restore(session, |_| true);
        assert_eq!(tabs.spaces.iter().map(|space| space.name.as_str()).collect::<Vec<_>>(), ["Работа", "Дом"]);
        assert_eq!(tabs.space, 1);
        assert_eq!(tabs.list[tabs.position(tabs.active.unwrap()).unwrap()].page.url, "https://h.test/");
        assert_eq!(tabs.list.iter().find(|tab| tab.page.url == "https://lost.test/").unwrap().space, 1, "unknown space: the last one");
        let remembered = tabs.space_active[&0];
        assert_eq!(tabs.list[tabs.position(remembered).unwrap()].page.url, "https://x.test/");
        tabs.select_space(0);
        assert_eq!(tabs.active, None, "a remembered sleeping tab stays asleep");
        assert!(tabs.list.iter().all(|tab| tab.section() == Section::Normal));
    }

    #[test]
    fn restored_spaces_keep_profile_ids_after_deletion() {
        let session = Session {
            spaces: vec![
                SavedSpace { id: Some(4), name: "Work".into(), color: 1, site_time_offset_minutes: 90, active: Some(0) },
                SavedSpace { id: Some(7), name: "Home".into(), color: 2, site_time_offset_minutes: 0, active: Some(1) },
            ],
            next_space: Some(12),
            space: 1,
            ..Session::new(vec![
                SavedTab { url: "https://example.test/work".into(), ..Default::default() },
                SavedTab { url: "https://example.test/home".into(), space: 1, ..Default::default() },
            ], Some(1))
        };
        let mut tabs = Tabs::default();
        tabs.restore(session, |_| true);
        assert_eq!(tabs.next_space, 12);
        assert_eq!(tabs.space, 7);
        assert_eq!(tabs.list[0].space, 4);
        assert_eq!(tabs.list[1].space, 7);
        assert_eq!(tabs.spaces[0].site_time_offset_minutes, 90);
        assert_eq!(tabs.spaces[1].site_time_offset_minutes, 0);
        tabs.select_space(4);
        assert_eq!(tabs.space, 4);
        assert!(tabs.shown().map(|tab| tab.id).eq([tabs.list[0].id]));
    }

    #[test]
    fn changing_a_favorites_space_resets_the_page_before_reopening() {
        let pin = Pin { url: "https://example.test/".into(), title: "Home".into(), favorite: true, row: false };
        let mut tab = Tab::new(1, "https://example.test/account", "Account", Some(pin), 0);
        tab.creating = true;
        tab.page.loaded = true;
        tab.change_space(4);
        assert_eq!(tab.space, 4);
        assert_eq!(tab.page.url, "https://example.test/");
        assert!(!tab.page.loaded);
        assert!(tab.changing_space && tab.restarting);
    }

    #[test]
    fn pinned_tab_keeps_its_address() {
        let pin = Pin { url: "https://mail.test/".into(), title: "Mail".into(), favorite: true, row: false };
        let mut tab = Tab::new(1, "https://mail.test/", "Mail (3)", Some(pin.clone()), 0);
        assert!(!tab.away());
        assert_eq!(tab.pin_now().unwrap().title, "Mail (3)", "title follows the page while on the address");
        tab.page.url = "https://other.test/".into();
        tab.page.title = "Other".into();
        assert!(tab.away());
        assert_eq!(tab.pin_now(), Some(pin.clone()), "navigation does not move the pin");

        // Перезапуск: закреплённая — на своём адресе, обычная — где была.
        let saved = |url: &str, pin| SavedTab { url: url.into(), title: "Other".into(), pin, ..Default::default() };
        let session = Session::new(vec![saved("https://other.test/", Some(pin)), saved("https://b.test/", None)], Some(0));
        let mut tabs = Tabs::default();
        tabs.restore(session, |_| true);
        assert_eq!(tabs.list[0].page.url, "https://mail.test/");
        assert_eq!(tabs.list[0].page.title, "Mail");
        assert_eq!(tabs.list[1].page.url, "https://b.test/");
    }

    #[test]
    fn private_mode_hides_normal_tabs() {
        let mut tabs = Tabs::default();
        for id in 0..3 {
            tabs.list.push(Tab::new(id, "https://a.test/", "", None, 0));
        }
        tabs.active = Some(1);
        tabs.enter_private();
        assert_eq!(tabs.visible().count(), 0, "a fresh private window is empty");
        assert_eq!(tabs.normal_active(), Some(1));
        for id in [7, 8] {
            let mut tab = Tab::new(id, "https://p.test/", "", None, 0);
            tab.private = true;
            tabs.list.insert(2, tab);
        }
        tabs.active = Some(7);
        let shown: Vec<_> = tabs.visible().map(|tab| tab.id).collect();
        assert_eq!(shown, [8, 7]);
        let hidden: Vec<_> = tabs.hidden().map(|tab| tab.id).collect();
        assert_eq!(hidden, [0, 1, 2], "normal tabs stay alive (their icons too) while hidden");
        tabs.remove(7);
        assert_eq!(tabs.active, Some(8), "neighbour of the same mode, not a hidden normal tab");
        assert_eq!(tabs.closed_private, ["https://p.test/"]);
        assert!(tabs.closed.is_empty(), "private closures stay out of the normal journal");
        tabs.remove(8);
        assert!(!tabs.private, "the last private tab ends incognito");
        assert_eq!(tabs.active, Some(1), "back to the normal tab");
        assert!(tabs.closed_private.is_empty());
    }

    #[test]
    fn windows_share_tabs_without_stealing_the_active_split() {
        let mut tabs = Tabs::default();
        tabs.spaces.push(Space { id: 1, name: "Work".into(), color: 1, site_time_offset_minutes: 0 });
        for id in 1..=3 {
            let mut tab = Tab::new(id, "https://a.test/", "", None, 0);
            tab.space = 1;
            tab.creating = true;
            tabs.list.push(tab);
        }
        tabs.select_space(1);
        tabs.active = Some(1);
        assert!(tabs.split_with(2));
        tabs.claim_panes();

        tabs.use_window(1);
        assert_eq!(tabs.shown().count(), 3);
        assert!(tabs.panes().is_empty(), "opening a window doesn't steal a page");
        tabs.select_space(0);
        tabs.space_active.insert(1, 1);
        tabs.select_space(1);
        assert_eq!(tabs.active, None, "switching spaces doesn't steal a remembered split");
        tabs.active = Some(1); // Explicit click on a panel of the split.
        tabs.claim_panes();
        assert_eq!(tabs.panes(), [(1, 0.5), (2, 0.5)]);
        assert!(tabs.list.iter().map(|tab| tab.owner).eq([1, 1, 0]));
        tabs.use_window(0);
        assert_eq!(tabs.space, 1);
        assert!(tabs.panes().is_empty(), "the split is no longer in the first window");
    }

    #[test]
    fn closing_last_private_tab_only_exits_incognito_in_its_window() {
        let mut tabs = Tabs::default();
        for (window, id) in [(0, 7), (1, 8)] {
            tabs.use_window(window);
            tabs.enter_private();
            let mut tab = Tab::new(id, "https://private.test/", "", None, 0);
            tab.private = true;
            tab.owner = window;
            tabs.list.push(tab);
            tabs.active = Some(id);
        }
        assert_eq!(tabs.visible().map(|tab| tab.id).collect::<Vec<_>>(), [8]);
        tabs.remove(8);
        assert!(!tabs.private);
        assert_eq!(tabs.hidden().count(), 0);
        tabs.use_window(0);
        assert!(tabs.private);
        assert_eq!(tabs.active, Some(7));
    }

    #[test]
    fn closed_popup_returns_to_opener() {
        let mut tabs = Tabs::default();
        for id in 0..3 {
            tabs.list.push(Tab::new(id, "https://a.test/", "", None, 0));
        }
        let mut popup = Tab::new(9, "https://accounts.test/", "", None, 0);
        popup.opener = Some(2);
        tabs.list.insert(1, popup);
        tabs.active = Some(9);
        tabs.remove(9);
        assert_eq!(tabs.active, Some(2), "back to the opener, not the next tab");

        tabs.list.insert(1, Tab::new(8, "https://b.test/", "", None, 0));
        tabs.active = Some(8);
        tabs.remove(8);
        assert_eq!(tabs.active, Some(1), "plain tab: the next one");
    }

    #[test]
    fn closed_pinned_tab_leaves_the_window_empty() {
        let pin = Pin { url: "https://mail.test/".into(), title: "Mail".into(), favorite: false, row: false };
        let mut tabs = Tabs::default();
        tabs.list.push(Tab::new(0, "https://mail.test/", "", Some(pin), 0));
        for id in 1..3 {
            tabs.list.push(Tab::new(id, "https://a.test/", "", None, 0));
        }
        tabs.active = Some(0);
        tabs.put_to_sleep(0);
        assert_eq!(tabs.active, None, "no next tab opens by itself");
        assert_eq!(tabs.list.len(), 3, "the pinned tab stays in the list");

        tabs.active = Some(1);
        tabs.put_to_sleep(0);
        assert_eq!(tabs.active, Some(1), "a background pinned tab changes nothing");

        tabs.splits.push(super::Split { tabs: vec![0, 2], sizes: vec![0.5, 0.5] });
        tabs.active = Some(0);
        tabs.put_to_sleep(0);
        assert_eq!(tabs.active, Some(2), "in a split: the pane beside it");
        assert!(tabs.splits.is_empty());
    }

    #[test]
    fn favorite_rows_are_explicit_or_full() {
        assert_eq!(favorite_rows([false; 5]), [true, false, false, true, false], "3+2 by default");
        assert_eq!(favorite_rows([false, false, true]), [true, false, true], "2+1");
        assert_eq!(favorite_rows([true, true, false, false, false]), [true, true, false, false, true], "1+3+1");
        assert!(favorite_rows([]).is_empty());
    }

    /// Вкладки с номерами по порядку, в разделах `sections`.
    fn tabs_of(sections: &[Section]) -> Tabs {
        let mut tabs = Tabs::default();
        for (id, section) in sections.iter().enumerate() {
            let pin = (*section != Section::Normal).then(|| Pin {
                url: "https://a.test/".into(),
                title: String::new(),
                favorite: *section == Section::Favorite,
                row: false,
            });
            tabs.list.push(Tab::new(id as TabId, "https://a.test/", "", pin, 0));
        }
        tabs
    }

    fn order(tabs: &Tabs) -> Vec<TabId> {
        tabs.list.iter().map(|tab| tab.id).collect()
    }

    #[test]
    fn moves_keep_sections_in_order() {
        use super::Section::{Favorite as F, Normal as N, Pinned as P};
        let moved = |sections: &[Section], id: TabId, section: Section, index: usize| {
            let mut tabs = tabs_of(sections);
            tabs.move_group(id, section, index);
            assert_eq!(tabs.list.iter().find(|tab| tab.id == id).unwrap().section(), section);
            assert!(tabs.list.windows(2).all(|pair| pair[0].section() <= pair[1].section()), "sections stay in order");
            order(&tabs)
        };
        // [P0, P1, U2, U3, U4]
        let list = [P, P, N, N, N];
        assert_eq!(moved(&list, 3, N, 0), [0, 1, 3, 2, 4], "U3 to top of unpinned");
        assert_eq!(moved(&list, 2, N, 3), [0, 1, 3, 4, 2], "U2 to the end");
        assert_eq!(moved(&list, 4, P, 0), [4, 0, 1, 2, 3], "pin U4 first");
        assert_eq!(moved(&list, 4, P, 2), [0, 1, 4, 2, 3], "pin U4 last");
        assert_eq!(moved(&list, 0, N, 0), [1, 0, 2, 3, 4], "unpin P0 to top of unpinned");
        assert_eq!(moved(&list, 0, N, 9), [1, 2, 3, 4, 0], "clamped to the end");
        assert_eq!(moved(&list, 1, P, 9), [0, 1, 2, 3, 4], "clamped inside pinned");
        assert_eq!(moved(&[N], 0, P, 0), [0], "first pin");
        // [F0, F1, P2, U3]
        let list = [F, F, P, N];
        assert_eq!(moved(&list, 3, F, 1), [0, 3, 1, 2], "U3 between the favorites");
        assert_eq!(moved(&list, 0, F, 2), [1, 0, 2, 3], "F0 to the end of favorites");
        assert_eq!(moved(&list, 0, P, 0), [1, 0, 2, 3], "F0 to top of pinned");
        assert_eq!(moved(&list, 2, F, 0), [2, 0, 1, 3], "P2 first favorite");
        assert_eq!(moved(&list, 3, P, 9), [0, 1, 2, 3], "U3 last pinned");

        // Вкладки другого пространства порядку разделов не мешают: [P0, P1 (другое), P2].
        let mut tabs = tabs_of(&[P, P, P]);
        tabs.spaces.push(Space { id: 1, name: "Дом".into(), color: 0, site_time_offset_minutes: 0 });
        tabs.list[1].space = 1;
        tabs.move_group(0, N, 0);
        tabs.move_group(2, N, 0);
        assert_eq!(order(&tabs), [1, 2, 0], "unpinned after every pinned tab, also a hidden one");
    }

    #[test]
    fn split_keeps_tabs_side_by_side() {
        use super::Section::{Favorite as F, Normal as N, Pinned as P};
        let panes = |tabs: &Tabs| tabs.panes().iter().map(|(id, _)| *id).collect::<Vec<_>>();
        let shares = |tabs: &Tabs| tabs.panes().iter().map(|(_, share)| (share * 100.0).round() as u32).collect::<Vec<_>>();
        // [F0, P1, U2, U3, U4, U5, U6, U7]
        let mut tabs = tabs_of(&[F, P, N, N, N, N, N, N]);
        tabs.active = Some(2);
        assert_eq!(panes(&tabs), [2], "no split: the active tab alone");
        assert!(tabs.split_with(5));
        assert_eq!(order(&tabs), [0, 1, 2, 5, 3, 4, 6, 7], "the added tab stands right after the active one");
        assert_eq!((panes(&tabs), shares(&tabs), tabs.active), (vec![2, 5], vec![50, 50], Some(5)));
        tabs.active = Some(2);
        assert!(tabs.split_with(7));
        assert_eq!(panes(&tabs), [2, 7, 5], "to the right of the active pane");
        assert_eq!(shares(&tabs), [33, 33, 33]);
        assert!(!tabs.split_with(0), "favorites are shared between spaces: never in a split");
        assert!(tabs.split_with(3));
        assert_eq!(panes(&tabs).len(), MAX_PANES);
        assert!(!tabs.split_with(4), "four panes at most");
        assert_eq!(order(&tabs), [0, 1, 2, 7, 3, 5, 4, 6], "members stay together");
        tabs.active = Some(4);
        assert_eq!(panes(&tabs), [4], "another tab: alone in the window");
        assert!(tabs.split_with(3), "a member of another split moves over");
        assert_eq!(panes(&tabs), [4, 3]);
        tabs.active = Some(2);
        assert_eq!((panes(&tabs), shares(&tabs)), (vec![2, 7, 5], vec![33, 33, 33]), "the rest share the width");

        // Доли ширины.
        tabs.resize_split(&[0.5, 0.25, 0.25]);
        assert_eq!(shares(&tabs), [50, 25, 25]);
        tabs.resize_split(&[0.5, 0.5]);
        tabs.resize_split(&[0.99, 0.005, 0.005]);
        tabs.resize_split(&[f32::NAN, 0.5, 0.5]);
        assert_eq!(shares(&tabs), [50, 25, 25], "wrong count, a sliver, not a number: ignored");

        // Закрыта активная панель — активной становится соседняя панель, не соседняя строка.
        tabs.active = Some(7);
        tabs.remove(7);
        assert_eq!((tabs.active, panes(&tabs), shares(&tabs)), (Some(5), vec![2, 5], vec![67, 33]));
        tabs.remove(5);
        assert_eq!((tabs.active, panes(&tabs)), (Some(2), vec![2]), "one left: a plain tab");
        assert_eq!(tabs.splits.len(), 1, "the other split is untouched");

        // Вынутая из середины встаёт под разделением.
        let mut tabs = tabs_of(&[N, N, N, N]);
        tabs.active = Some(0);
        tabs.split_with(1);
        tabs.split_with(2);
        assert_eq!(panes(&tabs), [0, 1, 2]);
        tabs.active = Some(1);
        tabs.unsplit(1);
        assert_eq!((order(&tabs), panes(&tabs)), (vec![0, 2, 1, 3], vec![1]), "active stays the one it was, now alone");
        tabs.active = Some(0);
        assert_eq!(panes(&tabs), [0, 2]);

        // Рядом с закреплённой — закреплена, рядом с обычной — обычная.
        let mut tabs = tabs_of(&[P, N, N]);
        tabs.active = Some(0);
        assert!(tabs.split_with(2));
        assert_eq!(order(&tabs), [0, 2, 1]);
        assert_eq!(tabs.list[1].section(), P);
        tabs.active = Some(1);
        assert!(tabs.split_with(2));
        assert_eq!((order(&tabs), tabs.list[2].section()), (vec![0, 1, 2], N));
        assert_eq!(tabs.splits.len(), 1, "the pinned tab is alone again");
    }

    #[test]
    fn split_moves_as_one_row() {
        use super::Section::{Favorite as F, Normal as N, Pinned as P};
        // [P0, U1, U2, U3, U4], разделение 2+3.
        let split = || {
            let mut tabs = tabs_of(&[P, N, N, N, N]);
            tabs.active = Some(2);
            tabs.split_with(3);
            tabs
        };
        let mut tabs = split();
        tabs.move_group(3, N, 0);
        assert_eq!(order(&tabs), [0, 2, 3, 1, 4], "the whole split to the top");
        tabs.move_group(1, N, 3);
        assert_eq!(order(&tabs), [0, 2, 3, 4, 1], "rows are counted, not tabs: [2+3, 1, 4] -> the end");
        tabs.move_group(2, P, 0);
        assert_eq!(order(&tabs), [2, 3, 0, 4, 1]);
        assert!(tabs.list[..3].iter().all(|tab| tab.section() == P), "pinned together");
        tabs.move_group(3, F, 0);
        assert_eq!(order(&tabs), [3, 2, 0, 4, 1], "to favorites: alone");
        assert!(tabs.splits.is_empty());

        // Новая вкладка от панели — под разделением, а не внутри него.
        let mut tabs = split();
        tabs.insert(Tab::new(9, "https://a.test/", "", None, 0), Some(2));
        assert_eq!(order(&tabs), [0, 1, 2, 3, 9, 4]);

        // В другое пространство — вместе.
        tabs.spaces.push(Space { id: 1, name: "Дом".into(), color: 0, site_time_offset_minutes: 0 });
        tabs.move_to_space(3, 1);
        assert_eq!(tabs.active, Some(9), "the next row of this space");
        assert!(tabs.list.iter().filter(|tab| tab.space == 1).map(|tab| tab.id).eq([2, 3]));
        tabs.select_space(1);
        assert!(tabs.panes().is_empty(), "moving a split doesn't open it");
        tabs.active = Some(3);
        assert_eq!(tabs.panes().len(), 2);
        tabs.get_mut(3).unwrap().creating = true;
        tabs.select_space(0);
        tabs.select_space(1);
        assert!(tabs.panes().is_empty(), "a remembered split doesn't wake a sleeping pane");
    }

    #[test]
    fn split_survives_restart() {
        use super::Section::Normal as N;
        let mut tabs = tabs_of(&[N, N, N, N]);
        for (id, url) in ["https://a.test/", "https://b.test/", "https://c.test/", "https://d.test/"].into_iter().enumerate() {
            tabs.list[id].page.url = url.into();
        }
        tabs.active = Some(1);
        tabs.split_with(3);
        tabs.resize_split(&[0.7, 0.3]);
        let saved: Vec<SavedTab> = tabs
            .list
            .iter()
            .map(|tab| {
                let pane = tabs.panes().into_iter().find(|(id, _)| *id == tab.id);
                SavedTab { url: tab.page.url.clone(), split: pane.map(|_| 0), split_size: pane.map_or(0.0, |(_, share)| share), ..Default::default() }
            })
            .collect();
        let urls = |tabs: &Tabs| tabs.panes().iter().map(|(id, share)| (tabs.list[tabs.position(*id).unwrap()].page.url.clone(), (share * 100.0).round() as u32)).collect::<Vec<_>>();
        let mut restored = Tabs::default();
        restored.restore(Session::new(saved.clone(), Some(1)), |_| true);
        assert_eq!(urls(&restored), [("https://b.test/".to_owned(), 70), ("https://d.test/".to_owned(), 30)]);

        // Сессия без разделений и правленая руками (вкладки группы не рядом) — обычные вкладки.
        let mut apart = saved.clone();
        apart.swap(2, 3);
        let mut restored = Tabs::default();
        restored.restore(Session::new(apart, Some(1)), |_| true);
        assert!(restored.splits.is_empty());
        // Одна из вкладок не восстановилась: вторая — сама по себе.
        let mut restored = Tabs::default();
        restored.restore(Session::new(saved, Some(1)), |url| !url.contains("d.test"));
        assert!(restored.splits.is_empty());
        assert_eq!(restored.list.len(), 3);
    }

    #[test]
    fn site_is_scheme_and_host_agnostic() {
        assert_eq!(site("https://a.io/x?y"), "a.io");
        assert_eq!(site("https://a.io"), "a.io");
        assert_eq!(site("http://a.io:8080#z"), "a.io:8080");
        assert_ne!(site("https://a.io/1"), site("https://b.io/1"));
    }

    #[test]
    fn pages_open_only_web_urls() {
        assert!(is_web_url("HTTPS://a.io"));
        assert!(!is_web_url("file:///c:/x"));
        assert!(!is_web_url("javascript:alert(1)"));
    }
}
