//! Горячие клавиши: одна таблица для интерфейса (egui) и для страницы (CEF). Пользователь
//! меняет её в настройках (`Settings::shortcuts`: id действия → сочетания), остальное — по умолчанию.

use super::engine::Command;
use super::i18n::Text;
use egui::Key;
use std::collections::BTreeMap;
use std::sync::RwLock;

/// Сочетание: Ctrl (на macOS — Cmd), Shift, Alt и клавиша.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Chord {
    pub const fn new(ctrl: bool, shift: bool, alt: bool, key: Key) -> Self {
        Chord { ctrl, shift, alt, key }
    }

    /// Одна клавиша — одно имя: «+» — это «=» с Shift (или «+» цифрового блока), «|» — «\» с Shift и т. п.
    pub fn normalized(self) -> Self {
        let (key, shifted) = match self.key {
            Key::Plus => (Key::Equals, false),
            Key::Pipe => (Key::Backslash, true),
            Key::Questionmark => (Key::Slash, true),
            Key::Colon => (Key::Semicolon, true),
            Key::OpenCurlyBracket => (Key::OpenBracket, true),
            Key::CloseCurlyBracket => (Key::CloseBracket, true),
            Key::Exclamationmark => (Key::Num1, true),
            key => (key, false),
        };
        Chord { shift: self.shift || shifted, key, ..self }
    }

    fn modifiers(self) -> String {
        let mut text = String::new();
        for (on, name) in [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")] {
            if on {
                text.push_str(name);
                text.push('+');
            }
        }
        text
    }

    /// Для показа: «Ctrl+Shift+T».
    pub fn label(self) -> String {
        let key = match self.key {
            Key::ArrowLeft => "←",
            Key::ArrowRight => "→",
            Key::ArrowUp => "↑",
            Key::ArrowDown => "↓",
            key => key.symbol_or_name(),
        };
        self.modifiers() + key
    }

    /// Для файла настроек: «Ctrl+Shift+Equals» (имена клавиш egui, без «+» внутри).
    pub fn to_text(self) -> String {
        self.modifiers() + self.key.name()
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut chord = Chord::new(false, false, false, Key::Escape);
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" => chord.ctrl = true,
                "shift" => chord.shift = true,
                "alt" => chord.alt = true,
                _ if key.is_none() => key = Some(Key::from_name(part)?),
                _ => return None,
            }
        }
        chord.key = key?;
        Some(chord.normalized())
    }

    /// Можно ли занять сочетание. `Err` — почему нет.
    pub fn check(self) -> Result<(), Text> {
        let function = FUNCTION.contains(&self.key);
        let arrow = matches!(self.key, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown);
        let editing = Text::new("Это сочетание нужно для правки текста.", "This combination is needed for editing text.");
        if matches!(self.key, Key::Escape | Key::Enter | Key::Backspace | Key::Copy | Key::Cut | Key::Paste) {
            return Err(Text::new("Эту клавишу назначить нельзя.", "This key can't be assigned."));
        }
        if !self.ctrl && !self.alt && !function {
            return Err(Text::new("Нужен Ctrl или Alt: без них клавиша печатает текст.", "Add Ctrl or Alt: without them the key types text."));
        }
        if self.ctrl && self.alt && !arrow && !function {
            return Err(Text::new("Ctrl+Alt — это AltGr: им печатают символы.", "Ctrl+Alt is AltGr: it types characters."));
        }
        if self.ctrl && !self.shift && !self.alt && matches!(self.key, Key::A | Key::C | Key::V | Key::X | Key::Z | Key::Y | Key::Insert) {
            return Err(editing);
        }
        if self.ctrl && self.shift && !self.alt && matches!(self.key, Key::V | Key::Z) {
            return Err(editing);
        }
        if !self.ctrl && !self.alt && self.shift && matches!(self.key, Key::Insert | Key::Delete) {
            return Err(editing);
        }
        if self.alt && !self.ctrl && !self.shift && self.key == Key::F4 {
            return Err(Text::new("Alt+F4 закрывает окно.", "Alt+F4 closes the window."));
        }
        if fixed(self).is_some() {
            return Err(Text::new("Занято переключением вкладок и пространств по номеру.", "Taken by switching tabs and spaces by number."));
        }
        Ok(())
    }
}

/// Клавиша из события egui. Знаки препинания — по месту на клавиатуре: в другой раскладке там
/// другой символ (в русской «\» с Shift — «/»), а страница (CEF) видит их по месту.
pub fn from_egui(key: Key, physical: Option<Key>) -> Key {
    match physical {
        Some(place) if is_punctuation(place) => place,
        _ => key,
    }
}

fn is_punctuation(key: Key) -> bool {
    matches!(
        key,
        Key::Comma | Key::Period | Key::Slash | Key::Backslash | Key::Semicolon | Key::Quote | Key::OpenBracket | Key::CloseBracket | Key::Backtick | Key::Minus | Key::Equals
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    NewWindow,
    NewTab,
    ReopenClosed,
    CloseTab,
    NextTab,
    PreviousTab,
    TogglePin,
    SelectSounding,
    NewTabBeside,
    Unsplit,
    FocusAddress,
    Reload,
    Back,
    Forward,
    CopyUrl,
    Find,
    FindNext,
    FindPrevious,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    DevTools,
    ToggleSidebar,
    TogglePrivate,
    OpenDownloads,
    OpenPasswords,
    OpenSettings,
    NextSpace,
    PreviousSpace,
    NewSpace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Tabs,
    Page,
    Window,
    Spaces,
}

impl Group {
    pub const ALL: [(Group, Text); 4] = [
        (Group::Tabs, Text::new("Вкладки", "Tabs")),
        (Group::Page, Text::new("Страница", "Page")),
        (Group::Window, Text::new("Окно и панели", "Window and panels")),
        (Group::Spaces, Text::new("Пространства", "Spaces")),
    ];
}

pub struct Entry {
    pub action: Action,
    /// В файле настроек.
    pub id: &'static str,
    pub group: Group,
    pub label: Text,
    pub defaults: &'static [Chord],
}

const fn ctrl(key: Key) -> Chord {
    Chord::new(true, false, false, key)
}
const fn ctrl_shift(key: Key) -> Chord {
    Chord::new(true, true, false, key)
}
const fn alt(key: Key) -> Chord {
    Chord::new(false, false, true, key)
}
const fn plain(key: Key) -> Chord {
    Chord::new(false, false, false, key)
}

macro_rules! entry {
    ($action:ident, $id:literal, $group:ident, $ru:literal, $en:literal, [$($chord:expr),* $(,)?]) => {
        Entry { action: Action::$action, id: $id, group: Group::$group, label: Text::new($ru, $en), defaults: &[$($chord),*] }
    };
}

pub const ENTRIES: &[Entry] = &[
    entry!(NewWindow, "new_window", Tabs, "Новое окно", "New window", [ctrl(Key::N)]),
    entry!(NewTab, "new_tab", Tabs, "Новая вкладка", "New tab", [ctrl(Key::T)]),
    entry!(ReopenClosed, "reopen_closed", Tabs, "Вернуть закрытую вкладку", "Reopen closed tab", [ctrl_shift(Key::T)]),
    entry!(CloseTab, "close_tab", Tabs, "Закрыть вкладку", "Close tab", [ctrl(Key::W), ctrl(Key::F4)]),
    entry!(NextTab, "next_tab", Tabs, "Следующая вкладка", "Next tab", [ctrl(Key::Tab), ctrl(Key::PageDown)]),
    entry!(PreviousTab, "previous_tab", Tabs, "Предыдущая вкладка", "Previous tab", [ctrl_shift(Key::Tab), ctrl(Key::PageUp)]),
    entry!(TogglePin, "toggle_pin", Tabs, "Закрепить или открепить вкладку", "Pin or unpin tab", [ctrl(Key::D)]),
    entry!(SelectSounding, "select_sounding", Tabs, "К вкладке со звуком", "Go to the tab playing sound", [ctrl_shift(Key::M)]),
    entry!(NewTabBeside, "split_new", Tabs, "Разделение: новая вкладка рядом", "Split: new tab beside", [ctrl(Key::Backslash)]),
    entry!(Unsplit, "unsplit", Tabs, "Вынуть вкладку из разделения", "Take tab out of split", [ctrl_shift(Key::Backslash)]),
    entry!(FocusAddress, "focus_address", Page, "Строка адреса", "Address bar", [ctrl(Key::L)]),
    entry!(Reload, "reload", Page, "Обновить страницу", "Reload page", [ctrl(Key::R), plain(Key::F5)]),
    entry!(Back, "back", Page, "Назад", "Back", [alt(Key::ArrowLeft)]),
    entry!(Forward, "forward", Page, "Вперёд", "Forward", [alt(Key::ArrowRight)]),
    entry!(CopyUrl, "copy_url", Page, "Копировать адрес", "Copy address", [ctrl_shift(Key::C)]),
    entry!(Find, "find", Page, "Найти на странице", "Find in page", [ctrl(Key::F)]),
    entry!(FindNext, "find_next", Page, "Следующее совпадение", "Next match", [plain(Key::F3), ctrl(Key::G)]),
    entry!(FindPrevious, "find_previous", Page, "Предыдущее совпадение", "Previous match", [Chord::new(false, true, false, Key::F3), ctrl_shift(Key::G)]),
    entry!(ZoomIn, "zoom_in", Page, "Крупнее", "Zoom in", [ctrl(Key::Equals), ctrl_shift(Key::Equals)]),
    entry!(ZoomOut, "zoom_out", Page, "Мельче", "Zoom out", [ctrl(Key::Minus)]),
    entry!(ZoomReset, "zoom_reset", Page, "Обычный масштаб", "Reset zoom", [ctrl(Key::Num0)]),
    entry!(DevTools, "dev_tools", Page, "Инструменты разработчика", "Developer tools", [plain(Key::F12), ctrl_shift(Key::I)]),
    entry!(ToggleSidebar, "toggle_sidebar", Window, "Свернуть или закрепить сайдбар", "Collapse or dock sidebar", [ctrl(Key::S)]),
    entry!(TogglePrivate, "toggle_private", Window, "Инкогнито", "Incognito", [ctrl_shift(Key::N)]),
    entry!(OpenDownloads, "downloads", Window, "Загрузки", "Downloads", [ctrl(Key::J)]),
    entry!(OpenPasswords, "passwords", Window, "Пароли", "Passwords", []),
    entry!(OpenSettings, "settings", Window, "Настройки", "Settings", [ctrl(Key::Comma)]),
    entry!(NextSpace, "next_space", Spaces, "Следующее пространство", "Next space", [Chord::new(true, false, true, Key::ArrowRight)]),
    entry!(PreviousSpace, "previous_space", Spaces, "Предыдущее пространство", "Previous space", [Chord::new(true, false, true, Key::ArrowLeft)]),
    entry!(NewSpace, "new_space", Spaces, "Новое пространство", "New space", []),
];

impl Action {
    pub fn entry(self) -> &'static Entry {
        ENTRIES.iter().find(|entry| entry.action == self).expect("every action has an entry")
    }

    pub fn command(self) -> Command {
        use Command::*;
        match self {
            Action::NewWindow => NewWindow(None),
            Action::NewTab => NewTab,
            Action::ReopenClosed => ReopenClosed,
            Action::CloseTab => Close(None),
            Action::NextTab => SelectOffset(1),
            Action::PreviousTab => SelectOffset(-1),
            Action::TogglePin => TogglePin,
            Action::SelectSounding => SelectSounding,
            Action::NewTabBeside => NewTabBeside,
            Action::Unsplit => Unsplit(None),
            Action::FocusAddress => FocusAddress,
            Action::Reload => Reload,
            Action::Back => Back,
            Action::Forward => Forward,
            Action::CopyUrl => CopyUrl,
            Action::Find => Find,
            Action::FindNext => FindAgain(true),
            Action::FindPrevious => FindAgain(false),
            Action::ZoomIn => Zoom(1),
            Action::ZoomOut => Zoom(-1),
            Action::ZoomReset => Zoom(0),
            Action::DevTools => DevTools(None),
            Action::ToggleSidebar => ToggleSidebar,
            Action::TogglePrivate => TogglePrivate,
            Action::OpenDownloads => OpenDownloads,
            Action::OpenPasswords => OpenPasswords,
            Action::OpenSettings => OpenSettings,
            Action::NextSpace => SelectSpaceOffset(1),
            Action::PreviousSpace => SelectSpaceOffset(-1),
            Action::NewSpace => NewSpace,
        }
    }
}

/// Изменения пользователя: id действия → сочетания текстом. Нет id — по умолчанию.
pub type Overrides = BTreeMap<String, Vec<String>>;

/// Сочетания действия с учётом изменений; непонятные записи файла пропускаются.
pub fn chords(overrides: &Overrides, action: Action) -> Vec<Chord> {
    let entry = action.entry();
    match overrides.get(entry.id) {
        Some(texts) => texts.iter().filter_map(|text| Chord::parse(text)).filter(|chord| chord.check().is_ok()).collect(),
        None => entry.defaults.to_vec(),
    }
}

fn table(overrides: &Overrides) -> Vec<(Chord, Action)> {
    ENTRIES.iter().flat_map(|entry| chords(overrides, entry.action).into_iter().map(move |chord| (chord, entry.action))).collect()
}

/// Действующая таблица; `None` — всё по умолчанию.
static TABLE: RwLock<Option<Vec<(Chord, Action)>>> = RwLock::new(None);

pub fn apply(overrides: &Overrides) {
    let table = (!overrides.is_empty()).then(|| table(overrides));
    *TABLE.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = table;
}

/// Первое сочетание действия — для подсказок; пусто, если клавиши нет.
pub fn hint(action: Action) -> String {
    let guard = TABLE.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    let found = match guard.as_deref() {
        Some(table) => table.iter().find(|(_, bound)| *bound == action).map(|(chord, _)| *chord),
        None => action.entry().defaults.first().copied(),
    };
    found.map(Chord::label).unwrap_or_default()
}

/// «Настройки (Ctrl+,)» или просто «Настройки», если клавиши нет.
pub fn with_hint(text: &str, action: Action) -> String {
    match hint(action) {
        hint if hint.is_empty() => text.to_owned(),
        hint => format!("{text} ({hint})"),
    }
}

pub fn shortcut(ctrl: bool, shift: bool, alt: bool, key: Key) -> Option<Command> {
    let chord = Chord::new(ctrl, shift, alt, key).normalized();
    let guard = TABLE.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    let bound = match guard.as_deref() {
        Some(table) => lookup(table, chord),
        None => ENTRIES.iter().find(|entry| entry.defaults.contains(&chord)).map(|entry| entry.action),
    };
    bound.map(Action::command).or_else(|| fixed(chord))
}

fn lookup(table: &[(Chord, Action)], chord: Chord) -> Option<Action> {
    table.iter().find(|(bound, _)| *bound == chord).map(|(_, action)| *action)
}

/// Не меняются: Ctrl+1…8 — вкладка по номеру, Ctrl+9 — последняя; Alt+1…9 — пространства.
fn fixed(chord: Chord) -> Option<Command> {
    let digit = DIGITS.iter().position(|&digit| digit == chord.key)?;
    let index = if digit == 8 { usize::MAX } else { digit };
    match (chord.ctrl, chord.shift, chord.alt) {
        (true, false, false) => Some(Command::SelectIndex(index)),
        (false, false, true) => Some(Command::SelectSpaceIndex(index)),
        _ => None,
    }
}

/// Строки «не меняются» для настроек.
pub const FIXED: [(Text, &str); 4] = [
    (Text::new("Вкладка 1–8", "Tab 1–8"), "Ctrl+1…8"),
    (Text::new("Последняя вкладка", "Last tab"), "Ctrl+9"),
    (Text::new("Пространство 1–8", "Space 1–8"), "Alt+1…8"),
    (Text::new("Последнее пространство", "Last space"), "Alt+9"),
];

/// Назначить сочетание действию: у другого действия оно снимается. Возвращает, у кого сняли.
pub fn assign(overrides: &mut Overrides, action: Action, chord: Chord) -> Option<Action> {
    let mut taken = None;
    for entry in ENTRIES {
        let mut list = chords(overrides, entry.action);
        if entry.action == action {
            if !list.contains(&chord) {
                list.push(chord);
                store(overrides, entry.action, &list);
            }
        } else if list.contains(&chord) {
            list.retain(|bound| *bound != chord);
            store(overrides, entry.action, &list);
            taken = Some(entry.action);
        }
    }
    taken
}

pub fn unassign(overrides: &mut Overrides, action: Action, chord: Chord) {
    let mut list = chords(overrides, action);
    list.retain(|bound| *bound != chord);
    store(overrides, action, &list);
}

/// Вернуть действию сочетания по умолчанию; у других действий они снимаются.
pub fn reset(overrides: &mut Overrides, action: Action) {
    overrides.remove(action.entry().id);
    for &chord in action.entry().defaults {
        for entry in ENTRIES.iter().filter(|entry| entry.action != action) {
            let mut list = chords(overrides, entry.action);
            if list.contains(&chord) {
                list.retain(|bound| *bound != chord);
                store(overrides, entry.action, &list);
            }
        }
    }
}

pub fn is_default(overrides: &Overrides, action: Action) -> bool {
    chords(overrides, action) == action.entry().defaults
}

fn store(overrides: &mut Overrides, action: Action, list: &[Chord]) {
    let entry = action.entry();
    if list == entry.defaults {
        overrides.remove(entry.id);
    } else {
        overrides.insert(entry.id.to_owned(), list.iter().map(|chord| chord.to_text()).collect());
    }
}

const DIGITS: [Key; 9] = [
    Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9,
];

const LETTERS: [Key; 26] = [
    Key::A, Key::B, Key::C, Key::D, Key::E, Key::F, Key::G, Key::H, Key::I, Key::J, Key::K, Key::L, Key::M,
    Key::N, Key::O, Key::P, Key::Q, Key::R, Key::S, Key::T, Key::U, Key::V, Key::W, Key::X, Key::Y, Key::Z,
];

const FUNCTION: [Key; 24] = [
    Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10, Key::F11, Key::F12,
    Key::F13, Key::F14, Key::F15, Key::F16, Key::F17, Key::F18, Key::F19, Key::F20, Key::F21, Key::F22, Key::F23, Key::F24,
];

/// CEF на всех ОС отдаёт коды клавиш Windows (`windows_key_code`).
pub fn from_virtual_key(code: i32) -> Option<Key> {
    let key = match code {
        0x09 => Key::Tab,
        0x20 => Key::Space,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x23 => Key::End,
        0x24 => Key::Home,
        0x25 => Key::ArrowLeft,
        0x26 => Key::ArrowUp,
        0x27 => Key::ArrowRight,
        0x28 => Key::ArrowDown,
        0x2D => Key::Insert,
        0x2E => Key::Delete,
        0x30 | 0x60 => Key::Num0,
        0x31..=0x39 => DIGITS[(code - 0x31) as usize],
        0x61..=0x69 => DIGITS[(code - 0x61) as usize],
        0x41..=0x5A => LETTERS[(code - 0x41) as usize],
        0x70..=0x87 => FUNCTION[(code - 0x70) as usize],
        0x6B | 0xBB => Key::Equals,
        0x6D | 0xBD => Key::Minus,
        0xBA => Key::Semicolon,
        0xBC => Key::Comma,
        0xBE => Key::Period,
        0xBF => Key::Slash,
        0xC0 => Key::Backtick,
        0xDB => Key::OpenBracket,
        0xDC | 0xE2 => Key::Backslash,
        0xDD => Key::CloseBracket,
        0xDE => Key::Quote,
        _ => return None,
    };
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key) -> Option<Command> {
        shortcut(true, false, false, key)
    }

    #[test]
    fn tab_shortcuts() {
        assert_eq!(press(Key::T), Some(Command::NewTab));
        assert_eq!(shortcut(true, true, false, Key::T), Some(Command::ReopenClosed));
        assert_eq!(press(Key::W), Some(Command::Close(None)));
        assert_eq!(press(Key::D), Some(Command::TogglePin));
        assert_eq!(shortcut(true, true, false, Key::M), Some(Command::SelectSounding));
        assert_eq!(press(Key::M), None);
        assert_eq!(press(Key::S), Some(Command::ToggleSidebar));
        assert_eq!(press(Key::Backslash), Some(Command::NewTabBeside));
        assert_eq!(shortcut(true, true, false, Key::Backslash), Some(Command::Unsplit(None)));
        assert_eq!(shortcut(true, true, false, Key::Pipe), Some(Command::Unsplit(None)), "Shift+\\ types |");
        assert_eq!(shortcut(false, false, false, Key::Backslash), None);
        assert_eq!(press(Key::Tab), Some(Command::SelectOffset(1)));
        assert_eq!(shortcut(true, true, false, Key::Tab), Some(Command::SelectOffset(-1)));
        assert_eq!(press(Key::Num1), Some(Command::SelectIndex(0)));
        assert_eq!(press(Key::Num8), Some(Command::SelectIndex(7)));
        assert_eq!(press(Key::Num9), Some(Command::SelectIndex(usize::MAX)));
        assert_eq!(shortcut(true, true, false, Key::C), Some(Command::CopyUrl));
        assert_eq!(shortcut(false, false, false, Key::F12), Some(Command::DevTools(None)));
        assert_eq!(shortcut(true, true, false, Key::I), Some(Command::DevTools(None)));
        assert_eq!(press(Key::Comma), Some(Command::OpenSettings));
        assert_eq!(press(Key::J), Some(Command::OpenDownloads));
        assert_eq!(press(Key::F), Some(Command::Find));
        assert_eq!(shortcut(true, true, false, Key::N), Some(Command::TogglePrivate));
        assert_eq!(press(Key::N), Some(Command::NewWindow(None)));
        assert_eq!(shortcut(false, false, false, Key::F3), Some(Command::FindAgain(true)));
        assert_eq!(shortcut(false, true, false, Key::F3), Some(Command::FindAgain(false)));
        assert_eq!(press(Key::G), Some(Command::FindAgain(true)));
        assert_eq!(shortcut(true, true, false, Key::G), Some(Command::FindAgain(false)));
        assert_eq!(shortcut(false, false, false, Key::F), None);
        assert_eq!(press(Key::Equals), Some(Command::Zoom(1)));
        assert_eq!(press(Key::Plus), Some(Command::Zoom(1)), "numpad +");
        assert_eq!(shortcut(true, true, false, Key::Plus), Some(Command::Zoom(1)), "Ctrl+Shift+= is Ctrl++");
        assert_eq!(press(Key::Minus), Some(Command::Zoom(-1)));
        assert_eq!(press(Key::Num0), Some(Command::Zoom(0)));
        assert_eq!(press(Key::C), None, "Ctrl+C stays with the page");
        assert_eq!(press(Key::A), None);
        assert_eq!(shortcut(false, false, false, Key::T), None);
    }

    #[test]
    fn space_shortcuts() {
        let alt = |key| shortcut(false, false, true, key);
        assert_eq!(alt(Key::Num1), Some(Command::SelectSpaceIndex(0)));
        assert_eq!(alt(Key::Num3), Some(Command::SelectSpaceIndex(2)));
        assert_eq!(alt(Key::Num9), Some(Command::SelectSpaceIndex(usize::MAX)));
        assert_eq!(alt(Key::ArrowLeft), Some(Command::Back), "Alt+arrows stay history");
        assert_eq!(shortcut(true, false, true, Key::ArrowRight), Some(Command::SelectSpaceOffset(1)));
        assert_eq!(shortcut(true, false, true, Key::ArrowLeft), Some(Command::SelectSpaceOffset(-1)));
        assert_eq!(shortcut(true, false, true, Key::Num1), None, "AltGr+digit types a character");
        assert_eq!(alt(Key::T), None);
    }

    #[test]
    fn defaults_are_valid_and_unique() {
        let mut seen = Vec::new();
        for entry in ENTRIES {
            for &chord in entry.defaults {
                assert_eq!(chord.check(), Ok(()), "{}", chord.label());
                assert_eq!(chord, chord.normalized(), "{}", chord.label());
                assert!(!seen.contains(&chord), "{} twice", chord.label());
                seen.push(chord);
            }
        }
        let mut ids: Vec<_> = ENTRIES.iter().map(|entry| entry.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ENTRIES.len());
    }

    #[test]
    fn chord_text_round_trip() {
        for chord in [ctrl_shift(Key::Equals), ctrl(Key::Comma), alt(Key::ArrowLeft), plain(Key::F5), ctrl(Key::Backslash), ctrl(Key::Minus)] {
            assert_eq!(Chord::parse(&chord.to_text()), Some(chord), "{}", chord.to_text());
        }
        assert_eq!(Chord::parse("Ctrl+Plus"), Some(ctrl(Key::Equals)));
        assert_eq!(Chord::parse("Ctrl+Nonsense"), None);
        assert_eq!(Chord::parse("Ctrl+T+R"), None);
        assert_eq!(ctrl_shift(Key::T).label(), "Ctrl+Shift+T");
        assert_eq!(Chord::new(true, false, true, Key::ArrowLeft).label(), "Ctrl+Alt+←");
    }

    #[test]
    fn check_rejects_typing_and_reserved() {
        assert!(plain(Key::K).check().is_err());
        assert!(Chord::new(false, true, false, Key::K).check().is_err());
        assert!(ctrl(Key::C).check().is_err());
        assert!(ctrl(Key::Num3).check().is_err());
        assert!(alt(Key::Num3).check().is_err());
        assert!(Chord::new(true, false, true, Key::K).check().is_err(), "AltGr");
        assert!(alt(Key::F4).check().is_err());
        assert!(ctrl(Key::Escape).check().is_err());
        assert!(ctrl(Key::K).check().is_ok());
        assert!(alt(Key::K).check().is_ok());
        assert!(plain(Key::F7).check().is_ok());
    }

    #[test]
    fn assign_moves_and_reset_restores() {
        let mut overrides = Overrides::new();
        assert_eq!(assign(&mut overrides, Action::OpenPasswords, ctrl(Key::T)), Some(Action::NewTab));
        assert_eq!(lookup(&table(&overrides), ctrl(Key::T)), Some(Action::OpenPasswords));
        assert!(chords(&overrides, Action::NewTab).is_empty());
        assert_eq!(overrides["new_tab"], Vec::<String>::new());
        assert_eq!(overrides["passwords"], vec!["Ctrl+T".to_owned()]);
        reset(&mut overrides, Action::NewTab);
        assert_eq!(chords(&overrides, Action::NewTab), vec![ctrl(Key::T)]);
        assert!(chords(&overrides, Action::OpenPasswords).is_empty());
        assert!(!overrides.contains_key("new_tab"));
        unassign(&mut overrides, Action::Reload, plain(Key::F5));
        assert_eq!(lookup(&table(&overrides), plain(Key::F5)), None);
        assert_eq!(lookup(&table(&overrides), ctrl(Key::R)), Some(Action::Reload));
        assert!(!is_default(&overrides, Action::Reload));
        assign(&mut overrides, Action::Reload, plain(Key::F5));
        assert!(is_default(&overrides, Action::Reload));
        assert!(!overrides.contains_key("reload"), "back to defaults — nothing stored");
    }

    #[test]
    fn broken_file_entries_are_skipped() {
        let mut overrides = Overrides::new();
        overrides.insert("reload".into(), vec!["Ctrl+Nonsense".into(), "K".into(), "Ctrl+K".into()]);
        overrides.insert("future_action".into(), vec!["Ctrl+Q".into()]);
        assert_eq!(chords(&overrides, Action::Reload), vec![ctrl(Key::K)]);
        assert_eq!(lookup(&table(&overrides), ctrl(Key::Q)), None);
    }

    #[test]
    fn virtual_keys_match_table() {
        assert_eq!(from_virtual_key(0x31), Some(Key::Num1));
        assert_eq!(from_virtual_key(0x39), Some(Key::Num9));
        assert_eq!(from_virtual_key(0x54), Some(Key::T));
        assert_eq!(from_virtual_key(0x41), Some(Key::A));
        assert_eq!(from_virtual_key(0x5A), Some(Key::Z));
        assert_eq!(from_virtual_key(0x70), Some(Key::F1));
        assert_eq!(from_virtual_key(0x72), Some(Key::F3));
        assert_eq!(from_virtual_key(0x7B), Some(Key::F12));
        assert_eq!(from_virtual_key(0xDC), Some(Key::Backslash));
        assert_eq!(from_virtual_key(0xBB), Some(Key::Equals));
        assert_eq!(from_virtual_key(0x1B), None, "Escape");
    }
}
