//! Встроенный блокировщик рекламы и трекеров. Движок — adblock-rust (Brave), правила — списки,
//! которые uBlock Origin включает по умолчанию, плюс RU AdList. Списки качает сам Chromium
//! (`urlrequest_create`), раз в сутки; движок собирается в фоне и кешируется (`engine.dat`), запуск
//! его не ждёт. Запросы страниц проверяются в сетевом потоке CEF (`check`), рекламные блоки
//! скрывает скрипт замера (`video.rs`) по стилям отсюда (`cosmetic`, `generic_css`).

use super::engine::TabId;
use super::tidy;
use adblock::Engine as Rules;
use adblock::lists::{FilterSet, ParseOptions};
use cef::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

const UBO: &str = "https://ublockorigin.github.io/uAssets/filters/";
/// Имя файла в папке блокировщика и откуда список берётся.
const LISTS: [(&str, &str); 8] = [
    ("ublock-filters.txt", "filters.txt"),
    ("ublock-badware.txt", "badware.txt"),
    ("ublock-privacy.txt", "privacy.txt"),
    ("ublock-quick-fixes.txt", "quick-fixes.txt"),
    ("ublock-unbreak.txt", "unbreak.txt"),
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    ("ruadlist.txt", "https://raw.githubusercontent.com/dimisa-RUAdList/RUAdListCDN/main/lists/ruadlist.ubo.min.txt"),
];
const REFRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// Как часто смотреть, не пора ли обновить списки (и повторить неудачную загрузку).
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const MAX_LIST: usize = 16 * 1024 * 1024;
const ENGINE_FILE: &str = "engine.dat";
/// Сколько имён классов и id принимать за раз от страницы.
pub const MAX_NAMES: usize = 4000;

#[derive(Default)]
struct State {
    rules: RwLock<Option<Arc<Rules>>>,
    enabled: AtomicBool,
    off: RwLock<HashSet<String>>,
    blocked: Mutex<HashMap<TabId, u32>>,
    dir: OnceLock<PathBuf>,
    downloads: AtomicUsize,
    changed: AtomicBool,
    building: AtomicBool,
    checked: Mutex<Option<Instant>>,
}

fn state() -> &'static State {
    static STATE: OnceLock<State> = OnceLock::new();
    STATE.get_or_init(State::default)
}

fn rules() -> Option<Arc<Rules>> {
    state().rules.read().ok()?.clone()
}

/// Папка блокировщика; движок с прошлого раза поднимается в фоне.
pub fn start(dir: PathBuf) {
    let _ = state().dir.set(dir.clone());
    std::thread::spawn(move || {
        let started = Instant::now();
        let loaded = fs::read(dir.join(ENGINE_FILE)).ok().and_then(|data| {
            let mut rules = Rules::default();
            rules.deserialize(&data).ok().map(|()| rules)
        });
        match loaded {
            Some(rules) => {
                install(rules);
                eprintln!("[pilot] adblock: engine loaded in {:?}", started.elapsed());
            }
            // Кеша нет или он от другой версии движка: собрать из скачанных списков, если есть.
            None => build(&dir),
        }
    });
}

pub fn configure(enabled: bool, off: &[String]) {
    let state = state();
    state.enabled.store(enabled, Ordering::Relaxed);
    if let Ok(mut set) = state.off.write() {
        *set = off.iter().cloned().collect();
    }
}

fn install(rules: Rules) {
    if let Ok(mut slot) = state().rules.write() {
        *slot = Some(Arc::new(rules));
    }
}

fn build(dir: &Path) {
    let state = state();
    if state.building.swap(true, Ordering::AcqRel) {
        // Уже собирается: соберём ещё раз после, со свежими списками.
        state.changed.store(true, Ordering::Release);
        return;
    }
    loop {
        state.changed.store(false, Ordering::Release);
        let mut set = FilterSet::new(false);
        let mut any = false;
        for (file, _) in LISTS {
            if let Ok(text) = fs::read_to_string(dir.join(file)) {
                set.add_filter_list(text, ParseOptions::default());
                any = true;
            }
        }
        if any {
            let started = Instant::now();
            let rules = Rules::new_with_filter_set(set);
            let _ = write_atomic(&dir.join(ENGINE_FILE), &rules.serialize());
            install(rules);
            eprintln!("[pilot] adblock: engine built in {:?}", started.elapsed());
        }
        if !state.changed.load(Ordering::Acquire) {
            break;
        }
    }
    state.building.store(false, Ordering::Release);
}

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, data)?;
    fs::rename(&temp, path)
}

fn list_url(source: &str) -> String {
    if source.starts_with("https://") { source.to_owned() } else { format!("{UBO}{source}") }
}

fn stale(path: &Path) -> bool {
    let modified = fs::metadata(path).and_then(|meta| meta.modified());
    modified.map_or(true, |at| SystemTime::now().duration_since(at).map_or(false, |age| age > REFRESH))
}

thread_local! {
    /// Идущие загрузки: держим, пока не закончатся.
    static REQUESTS: RefCell<Vec<Urlrequest>> = const { RefCell::new(Vec::new()) };
}

/// Скачивает устаревшие списки (не чаще раза в час). Только из потока интерфейса CEF.
pub fn refresh_lists() {
    let state = state();
    let Some(dir) = state.dir.get() else {
        return;
    };
    {
        let Ok(mut checked) = state.checked.lock() else {
            return;
        };
        if checked.is_some_and(|at| at.elapsed() < CHECK_EVERY) || state.downloads.load(Ordering::Acquire) > 0 {
            return;
        }
        *checked = Some(Instant::now());
    }
    for (file, source) in LISTS {
        let path = dir.join(file);
        if !stale(&path) {
            continue;
        }
        let Some(mut request) = request_create() else {
            continue;
        };
        request.set_url(Some(&CefString::from(list_url(source).as_str())));
        request.set_method(Some(&CefString::from("GET")));
        let mut client = ListDownload::new(path, Arc::new(Mutex::new(Vec::new())));
        state.downloads.fetch_add(1, Ordering::AcqRel);
        match urlrequest_create(Some(&mut request), Some(&mut client), None) {
            Some(running) => REQUESTS.with(|requests| requests.borrow_mut().push(running)),
            None => {
                state.downloads.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }
}

fn download_finished(saved: bool) {
    let state = state();
    if saved {
        state.changed.store(true, Ordering::Release);
    }
    if state.downloads.fetch_sub(1, Ordering::AcqRel) == 1 {
        REQUESTS.with(|requests| requests.borrow_mut().clear());
        if state.changed.load(Ordering::Acquire) {
            if let Some(dir) = state.dir.get().cloned() {
                std::thread::spawn(move || build(&dir));
            }
        }
    }
}

wrap_urlrequest_client! {
    struct ListDownload {
        path: PathBuf,
        data: Arc<Mutex<Vec<u8>>>,
    }

    impl UrlrequestClient {
        fn on_download_data(&self, _request: Option<&mut Urlrequest>, data: *const u8, data_length: usize) {
            if data.is_null() {
                return;
            }
            // SAFETY: CEF отдаёт `data_length` байт по `data` на время вызова.
            let chunk = unsafe { std::slice::from_raw_parts(data, data_length) };
            if let Ok(mut buffer) = self.data.lock() {
                if buffer.len() + chunk.len() <= MAX_LIST {
                    buffer.extend_from_slice(chunk);
                }
            }
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let ok = request.is_some_and(|request| {
                let success = sys::cef_urlrequest_status_t::from(request.request_status())
                    == sys::cef_urlrequest_status_t::UR_SUCCESS;
                success && request.response().is_some_and(|response| response.status() == 200)
            });
            let data = self.data.lock().map(|mut data| std::mem::take(&mut *data)).unwrap_or_default();
            // Список — текст правил; страница ошибки или обрезанный файл не годятся.
            let saved = ok
                && data.len() < MAX_LIST
                && std::str::from_utf8(&data).is_ok_and(|text| text.lines().any(|line| line.starts_with('!') || line.starts_with('[')))
                && write_atomic(&self.path, &data).is_ok();
            if !ok {
                eprintln!("[pilot] adblock: download failed: {}", self.path.display());
            }
            download_finished(saved);
        }
    }
}

/// Тип запроса Chromium → тип правил. Главный фрейм не проверяем: переход делает сам человек.
fn kind(resource: ResourceType) -> Option<&'static str> {
    use sys::cef_resource_type_t::*;
    Some(match sys::cef_resource_type_t::from(resource) {
        RT_MAIN_FRAME | RT_NAVIGATION_PRELOAD_MAIN_FRAME => return None,
        RT_SUB_FRAME | RT_NAVIGATION_PRELOAD_SUB_FRAME => "sub_frame",
        RT_STYLESHEET => "stylesheet",
        RT_SCRIPT | RT_WORKER | RT_SHARED_WORKER | RT_SERVICE_WORKER => "script",
        RT_IMAGE | RT_FAVICON => "image",
        RT_FONT_RESOURCE => "font",
        RT_OBJECT | RT_PLUGIN_RESOURCE => "object",
        RT_MEDIA => "media",
        RT_XHR => "xmlhttprequest",
        RT_PING => "ping",
        RT_CSP_REPORT => "csp_report",
        _ => "other",
    })
}

/// Выключен ли блокировщик для страницы `page_url`.
fn off_for(page_url: &str) -> bool {
    let state = state();
    !state.enabled.load(Ordering::Relaxed)
        || state.off.read().is_ok_and(|off| off.contains(tidy::site(page_url)))
}

/// Запрос страницы: блокировать? `page_url` — адрес вкладки, `frame_url` — документа, который
/// просит (для своих и чужих сайтов в правилах). Сетевой поток CEF.
pub fn check(url: &str, page_url: &str, frame_url: &str, resource: ResourceType) -> bool {
    let Some(kind) = kind(resource) else {
        return false;
    };
    if off_for(page_url) || !(url.starts_with("http") || url.starts_with("ws")) {
        return false;
    }
    let Some(rules) = rules() else {
        return false;
    };
    let source = if kind == "sub_frame" || !frame_url.starts_with("http") { page_url } else { frame_url };
    adblock::request::Request::new(url, source, kind, "get").is_ok_and(|request| rules.check_network_request(&request).should_block())
}

pub fn note_blocked(tab: TabId) {
    if let Ok(mut blocked) = state().blocked.lock() {
        *blocked.entry(tab).or_insert(0) += 1;
    }
}

/// Новая страница во вкладке: счёт сначала.
pub fn reset(tab: TabId) {
    if let Ok(mut blocked) = state().blocked.lock() {
        blocked.remove(&tab);
    }
}

pub fn blocked(tab: TabId) -> u32 {
    state().blocked.lock().ok().and_then(|blocked| blocked.get(&tab).copied()).unwrap_or(0)
}

pub fn is_ready() -> bool {
    rules().is_some()
}

/// Скрытие на странице: стиль по правилам сайта и, если общие правила не выключены, исключения
/// для `generic_css`.
pub struct Cosmetic {
    pub css: String,
    pub generic: Option<HashSet<String>>,
}

pub fn cosmetic(page_url: &str) -> Option<Cosmetic> {
    if off_for(page_url) || !page_url.starts_with("http") {
        return None;
    }
    let resources = rules()?.url_cosmetic_resources(page_url);
    Some(Cosmetic {
        css: hide_css(resources.hide_selectors.iter()),
        generic: (!resources.generichide).then_some(resources.exceptions),
    })
}

/// Стиль для классов и id, появившихся на странице (общие правила вида `##.ad-banner`).
pub fn generic_css(classes: &[String], ids: &[String], exceptions: &HashSet<String>) -> String {
    rules().map_or_else(String::new, |rules| hide_css(rules.hidden_class_id_selectors(classes, ids, exceptions).iter()))
}

/// Правило на селектор: неверный селектор ломает только себя, а не весь список.
fn hide_css<'a>(selectors: impl Iterator<Item = &'a String>) -> String {
    let mut css = String::new();
    for selector in selectors {
        if !selector.contains(['{', '}']) {
            css.push_str(selector);
            css.push_str("{display:none!important}\n");
        }
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_block_and_hide() {
        let mut set = FilterSet::new(false);
        set.add_filter_list("||ads.example^\n@@||ads.example/ok.js\nnews.io##.promo\n##.ad-banner\n".to_owned(), ParseOptions::default());
        install(Rules::new_with_filter_set(set));
        configure(true, &[]);
        let script = ResourceType::from(sys::cef_resource_type_t::RT_SCRIPT);
        assert!(check("https://ads.example/x.js", "https://news.io/", "https://news.io/", script));
        assert!(!check("https://ads.example/ok.js", "https://news.io/", "https://news.io/", script));
        assert!(!check("https://cdn.io/x.js", "https://news.io/", "https://news.io/", script));
        let main = ResourceType::from(sys::cef_resource_type_t::RT_MAIN_FRAME);
        assert!(!check("https://ads.example/", "https://ads.example/", "", main), "pages the person opens");
        let page = cosmetic("https://www.news.io/a").unwrap();
        assert_eq!(page.css, ".promo{display:none!important}\n");
        let generic = generic_css(&["ad-banner".to_owned(), "text".to_owned()], &[], &page.generic.unwrap());
        assert_eq!(generic, ".ad-banner{display:none!important}\n");
        configure(true, &["news.io".to_owned()]);
        assert!(!check("https://ads.example/x.js", "https://news.io/", "https://news.io/", script), "site turned off");
        assert!(cosmetic("https://news.io/").is_none());
        configure(true, &[]);
    }
}
