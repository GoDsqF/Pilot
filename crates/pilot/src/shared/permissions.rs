//! Разрешения сайтов: камера, микрофон, местоположение, уведомления… Спрашиваем в интерфейсе
//! (`Ask`), решение по сайту и виду храним сами (`Settings::site_permissions`) и отвечаем по нему
//! без вопроса. Показ экрана не запоминаем: его каждый раз выбирают заново. «Только сейчас» —
//! решение на сеанс (`session`): живёт, пока сайт открыт хоть в одной вкладке.

use super::i18n::Text;
use cef::ContentSettingTypes;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};

/// Сайт (источник: схема, хост, порт) → вид (`Kind::key`) → разрешено ли.
pub type Decisions = BTreeMap<String, BTreeMap<String, bool>>;

#[derive(Debug, Clone, Copy)]
pub struct Kind {
    pub key: &'static str,
    pub name: Text,
    /// `cef_permission_request_types_t` в запросе (`on_show_permission_prompt`).
    prompt: u32,
    /// `cef_media_access_permission_types_t` (`on_request_media_access_permission`).
    media: u32,
    /// Как Chromium хранит решение у себя: при смене в настройках правим и там.
    content: Option<fn() -> ContentSettingTypes>,
    remember: bool,
    /// Можно разрешить только сейчас (уведомлениям это бессмысленно: им нужно и без сайта).
    pub once: bool,
}

const fn kind(key: &'static str, name: Text, prompt: u32, media: u32, content: Option<fn() -> ContentSettingTypes>) -> Kind {
    Kind { key, name, prompt, media, content, remember: true, once: true }
}

pub const KINDS: [Kind; 12] = [
    kind("camera", Text::new("камера", "camera"), 1 << 2, 1 << 1, Some(|| ContentSettingTypes::MEDIASTREAM_CAMERA)),
    kind("microphone", Text::new("микрофон", "microphone"), 1 << 12, 1 << 0, Some(|| ContentSettingTypes::MEDIASTREAM_MIC)),
    Kind { remember: false, once: false, ..kind("screen", Text::new("показ экрана", "screen sharing"), 0, (1 << 2) | (1 << 3), None) },
    kind("location", Text::new("местоположение", "location"), 1 << 8, 0, Some(|| ContentSettingTypes::GEOLOCATION)),
    Kind { once: false, ..kind("notifications", Text::new("уведомления", "notifications"), 1 << 15, 0, Some(|| ContentSettingTypes::NOTIFICATIONS)) },
    kind("clipboard", Text::new("чтение буфера обмена", "reading the clipboard"), 1 << 4, 0, Some(|| ContentSettingTypes::CLIPBOARD_READ_WRITE)),
    kind("downloads", Text::new("несколько загрузок подряд", "multiple downloads in a row"), 1 << 14, 0, Some(|| ContentSettingTypes::AUTOMATIC_DOWNLOADS)),
    kind("midi", Text::new("MIDI-устройства", "MIDI devices"), 1 << 13, 0, Some(|| ContentSettingTypes::MIDI_SYSEX)),
    kind("fonts", Text::new("шрифты компьютера", "the computer's fonts"), 1 << 7, 0, Some(|| ContentSettingTypes::LOCAL_FONTS)),
    kind("windows", Text::new("окна на всех экранах", "windows on all screens"), 1 << 23, 0, Some(|| ContentSettingTypes::WINDOW_MANAGEMENT)),
    kind("idle", Text::new("когда вы за компьютером", "when you're at the computer"), 1 << 11, 0, Some(|| ContentSettingTypes::IDLE_DETECTION)),
    kind("sensors", Text::new("датчики движения", "motion sensors"), 1 << 28, 0, Some(|| ContentSettingTypes::SENSORS)),
];

/// Ссылка не для браузера (`tg:`, `mailto:`…) — отдать Windows. Спрашиваем каждый раз, как Chrome.
pub const APPS: Kind = Kind { key: "apps", name: Text::new("открыть приложение", "opening an app"), prompt: 0, media: 0, content: None, remember: false, once: false };

/// Схемы, которые Chromium открывает сам: их `external_scheme` не трогает.
const BROWSER_SCHEMES: [&str; 16] = [
    "http", "https", "about", "blob", "data", "file", "filesystem", "javascript", "view-source", "ws", "wss",
    "chrome", "chrome-error", "chrome-untrusted", "devtools", "chrome-extension",
];

/// Не отдаём никогда: через них в Windows запускали чужой код или читали файлы (как в Chrome).
const DENIED_SCHEMES: [&str; 20] = [
    "afp", "disk", "disks", "hcp", "ie.http", "its", "mk", "ms-help", "ms-its", "ms-msdt", "ms-officecmd",
    "ms-cxh", "ms-cxh-full", "nntp", "res", "search", "search-ms", "shell", "vbscript", "vnd.ms.radio",
];

pub enum External {
    Ask(String),
    Denied(String),
}

/// Схема ссылки не для браузера: спросить человека или отказать молча; `None` — ссылка браузера.
pub fn external_scheme(url: &str) -> Option<External> {
    let (scheme, _) = url.split_once(':')?;
    let valid = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    if !valid {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    if BROWSER_SCHEMES.contains(&scheme.as_str()) {
        None
    } else if DENIED_SCHEMES.contains(&scheme.as_str()) {
        Some(External::Denied(scheme))
    } else {
        Some(External::Ask(scheme))
    }
}

/// Запрос без своего вида в списке: решение не запоминаем, имя общее.
const OTHER: Kind = Kind { key: "other", name: Text::new("особый доступ", "special access"), prompt: 0, media: 0, content: None, remember: false, once: false };

/// Вид узнаётся по ключу.
impl PartialEq for Kind {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Kind {
    pub fn by_key(key: &str) -> Option<&'static Kind> {
        KINDS.iter().find(|kind| kind.key == key)
    }

    /// Решение запоминается (не спрашивается каждый раз, как показ экрана).
    pub fn remembered(&self) -> bool {
        self.remember
    }

    pub fn content_type(&self) -> Option<ContentSettingTypes> {
        self.content.map(|content| content())
    }
}

/// Виды в запросе страницы; незнакомые биты — один `OTHER`.
pub fn from_prompt(mask: u32) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = KINDS.iter().filter(|kind| kind.prompt & mask != 0).copied().collect();
    let known = KINDS.iter().fold(0, |all, kind| all | kind.prompt);
    if mask & !known != 0 {
        kinds.push(OTHER);
    }
    kinds
}

pub fn from_media(mask: u32) -> Vec<Kind> {
    KINDS.iter().filter(|kind| kind.media & mask != 0).copied().collect()
}

/// `https://site.io:8443/` → `https://site.io:8443`: так CEF присылает источник, так и храним.
pub fn origin(spec: &str) -> String {
    spec.trim_end_matches('/').to_owned()
}

/// Сайт для людей: без схемы и `www.`.
pub fn display(origin: &str) -> &str {
    let host = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    host.strip_prefix("www.").unwrap_or(host)
}

fn decisions() -> &'static Mutex<Decisions> {
    static DECISIONS: OnceLock<Mutex<Decisions>> = OnceLock::new();
    DECISIONS.get_or_init(Default::default)
}

/// `None` — общий обычный профиль; `Some(window)` — отдельный сеанс инкогнито.
fn session() -> &'static Mutex<HashMap<Option<u64>, Decisions>> {
    static SESSION: OnceLock<Mutex<HashMap<Option<u64>, Decisions>>> = OnceLock::new();
    SESSION.get_or_init(Default::default)
}

/// Решения из настроек — для ответов без вопроса (потоки CEF).
pub fn configure(decided: &Decisions) {
    *decisions().lock().unwrap() = decided.clone();
}

/// Решение на сеанс; `None` — снять.
pub fn set_session(scope: Option<u64>, origin: &str, kinds: &[Kind], allow: Option<bool>) {
    let mut sessions = session().lock().unwrap();
    let all = sessions.entry(scope).or_default();
    match allow {
        Some(allow) => remember(all, origin, kinds, allow),
        None => {
            if let Some(site) = all.get_mut(origin) {
                for kind in kinds {
                    site.remove(kind.key);
                }
                if site.is_empty() {
                    all.remove(origin);
                }
            }
        }
    }
}

pub fn clear_session(window: u64) {
    session().lock().unwrap().remove(&Some(window));
}

/// Снять решения сеанса сайтов, которых больше нет ни в одной вкладке: что снято.
pub fn expire_session(scope: Option<u64>, open: impl Fn(&str) -> bool) -> Vec<(String, Vec<&'static Kind>)> {
    let mut sessions = session().lock().unwrap();
    let Some(all) = sessions.get_mut(&scope) else { return Vec::new() };
    let gone: Vec<String> = all.keys().filter(|origin| !open(origin)).cloned().collect();
    gone.into_iter()
        .filter_map(|origin| {
            let site = all.remove(&origin)?;
            Some((origin, site.keys().filter_map(|key| Kind::by_key(key)).collect()))
        })
        .collect()
}

/// Как сейчас решено для сайта.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ask,
    Allow,
    Block,
    /// Разрешено только сейчас (или в инкогнито).
    AllowOnce,
    BlockOnce,
}

pub fn state(scope: Option<u64>, origin: &str, kind: &Kind) -> State {
    let saved = decisions().lock().unwrap().get(origin).and_then(|site| site.get(kind.key)).copied();
    let once = session().lock().unwrap().get(&scope).and_then(|all| all.get(origin)).and_then(|site| site.get(kind.key)).copied();
    match (once, saved) {
        (Some(true), _) => State::AllowOnce,
        (Some(false), _) => State::BlockOnce,
        (None, Some(true)) => State::Allow,
        (None, Some(false)) => State::Block,
        (None, None) => State::Ask,
    }
}

/// Ответ без вопроса: `Some(true)` — все виды разрешены, `Some(false)` — хоть один запрещён,
/// `None` — надо спросить. Решение сеанса важнее сохранённого.
pub fn decided(scope: Option<u64>, origin: &str, kinds: &[Kind]) -> Option<bool> {
    let all = decisions().lock().unwrap();
    let once = session().lock().unwrap();
    let site = all.get(origin);
    let site_once = once.get(&scope).and_then(|all| all.get(origin));
    let mut allowed = true;
    for kind in kinds {
        let decision = site_once.and_then(|site| site.get(kind.key)).or_else(|| site.and_then(|site| site.get(kind.key)));
        match decision.filter(|_| kind.remember) {
            Some(false) => return Some(false),
            Some(true) => {}
            None => allowed = false,
        }
    }
    allowed.then_some(true)
}

/// Записать ответ человека (запоминаемые виды).
pub fn remember(decided: &mut Decisions, origin: &str, kinds: &[Kind], allow: bool) {
    let site = decided.entry(origin.to_owned()).or_default();
    for kind in kinds.iter().filter(|kind| kind.remember) {
        site.insert(kind.key.to_owned(), allow);
    }
    if site.is_empty() {
        decided.remove(origin);
    }
}

/// Ответ человека в карточке вопроса.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Разрешить всегда (для сайта).
    Allow,
    /// Только сейчас: пока сайт открыт.
    Once,
    Block,
    /// Закрыть: спросят снова.
    Dismiss,
}

/// Вопрос странице, ждущий ответа в интерфейсе.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub id: u64,
    pub tab: super::engine::TabId,
    pub origin: String,
    pub kinds: Vec<Kind>,
    /// Уточнение в скобках: схема ссылки для `APPS`.
    pub detail: String,
}

impl Ask {
    /// «камера и микрофон», «местоположение».
    pub fn what(&self) -> String {
        let names: Vec<&str> = self.kinds.iter().map(|kind| kind.name.get()).collect();
        let what = match names.split_last() {
            Some((last, [])) => (*last).to_owned(),
            Some((last, rest)) => trf!("{} и {last}", "{} and {last}", rest.join(", ")),
            None => String::new(),
        };
        if self.detail.is_empty() { what } else { format!("{what} ({})", self.detail) }
    }
}

/// Ответить на вопрос: `id` → обратный вызов CEF. Номера — наши (у CEF свои только у запросов
/// `on_show_permission_prompt`), общие для обоих видов запросов.
pub enum Reply {
    Prompt(cef::PermissionPromptCallback),
    Media(cef::MediaAccessCallback, u32),
    /// Разрешили — адрес уходит Windows (`platform::open_external`).
    External(String),
}

pub fn pending() -> &'static Mutex<HashMap<u64, Reply>> {
    static PENDING: OnceLock<Mutex<HashMap<u64, Reply>>> = OnceLock::new();
    PENDING.get_or_init(Default::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_from_masks() {
        let keys = |kinds: Vec<Kind>| kinds.iter().map(|kind| kind.key).collect::<Vec<_>>();
        assert_eq!(keys(from_prompt((1 << 2) | (1 << 12))), ["camera", "microphone"]);
        assert_eq!(keys(from_prompt(1 << 8)), ["location"]);
        assert_eq!(keys(from_prompt(1 << 29)), ["other"]);
        assert_eq!(keys(from_media(3)), ["camera", "microphone"]);
        assert_eq!(keys(from_media(8)), ["screen"]);
    }

    #[test]
    fn decisions_answer_without_asking() {
        let site = "https://meet.example";
        let camera = from_media(2);
        let both = from_media(3);
        let mut decided = Decisions::new();
        remember(&mut decided, site, &camera, true);
        configure(&decided);
        assert_eq!(super::decided(None, site, &camera), Some(true));
        assert_eq!(super::decided(None, site, &both), None, "microphone not decided yet");
        remember(&mut decided, site, &from_media(1), false);
        configure(&decided);
        assert_eq!(super::decided(None, site, &both), Some(false));
        assert_eq!(super::decided(None, "https://other.example", &camera), None);
        let screen = from_media(8);
        remember(&mut decided, site, &screen, true);
        configure(&decided);
        assert_eq!(super::decided(None, site, &screen), None, "screen is asked every time");
        configure(&Decisions::new());
    }

    #[test]
    fn session_decisions_expire_with_the_site() {
        let site = "https://maps.example";
        let location = from_prompt(1 << 8);
        let scope = Some(123);
        assert_eq!(super::decided(scope, site, &location), None);
        set_session(scope, site, &location, Some(true));
        assert_eq!(super::decided(scope, site, &location), Some(true));
        assert_eq!(super::decided(None, site, &location), None);
        assert_eq!(super::decided(Some(124), site, &location), None);
        assert_eq!(state(scope, site, &location[0]), State::AllowOnce);
        assert!(expire_session(scope, |origin| origin == site).is_empty(), "site still open");
        let gone = expire_session(scope, |_| false);
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].1[0].key, "location");
        assert_eq!(super::decided(scope, site, &location), None);
        assert_eq!(state(scope, site, &location[0]), State::Ask);
    }

    #[test]
    fn names() {
        crate::shared::i18n::apply(crate::shared::i18n::Language::Russian);
        let ask = Ask { id: 1, tab: Default::default(), origin: "https://www.meet.example".into(), kinds: from_media(3), detail: String::new() };
        assert_eq!(ask.what(), "камера и микрофон");
        assert_eq!(display(&ask.origin), "meet.example");
        assert_eq!(origin("https://a.io/"), "https://a.io");
        let apps = Ask { kinds: vec![APPS], detail: "tg:".into(), ..ask };
        assert_eq!(apps.what(), "открыть приложение (tg:)");
    }

    #[test]
    fn external_schemes() {
        let kind = |url| match external_scheme(url) {
            None => "browser".to_owned(),
            Some(External::Ask(scheme)) => format!("ask {scheme}"),
            Some(External::Denied(scheme)) => format!("deny {scheme}"),
        };
        assert_eq!(kind("tg://resolve?domain=durov"), "ask tg");
        assert_eq!(kind("MailTo:a@b.c"), "ask mailto");
        assert_eq!(kind("https://telegram.me/durov"), "browser");
        assert_eq!(kind("about:blank"), "browser");
        assert_eq!(kind("ms-msdt:/id PCWDiagnostic"), "deny ms-msdt");
        assert_eq!(kind("Search-MS:query=x"), "deny search-ms");
        assert_eq!(kind("no scheme here"), "browser");
    }
}
