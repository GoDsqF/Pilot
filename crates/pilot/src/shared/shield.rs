//! Встроенный блокировщик рекламы и трекеров. Движок — adblock-rust (Brave), правила — списки,
//! которые uBlock Origin включает по умолчанию, плюс RU AdList. Списки качает сам Chromium
//! (`urlrequest_create`), раз в сутки; движок собирается в фоне и кешируется (`engine.dat`), запуск
//! его не ждёт. Запросы страниц проверяются в сетевом потоке CEF (`check`), рекламные блоки
//! скрывает скрипт замера (`video.rs`) по стилям отсюда (`cosmetic`, `generic_css`).

use super::engine::TabId;
use super::tidy;
use adblock::Engine as Rules;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::resources::{MimeType, PermissionMask, Resource, ResourceType as Kind};
use base64::Engine as _;
use cef::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

const UBO: &str = "https://ublockorigin.github.io/uAssets/filters/";
/// Имя файла в папке блокировщика и откуда список берётся. Списки uBlock Origin — доверенные
/// (`TRUSTED`): им разрешены скриптлеты `trusted-*`.
const LISTS: [(&str, &str); 10] = [
    ("ublock-filters.txt", "filters.txt"),
    ("ublock-badware.txt", "badware.txt"),
    ("ublock-privacy.txt", "privacy.txt"),
    ("ublock-quick-fixes.txt", "quick-fixes.txt"),
    ("ublock-unbreak.txt", "unbreak.txt"),
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy.txt", "https://easylist.to/easylist/easyprivacy.txt"),
    ("ruadlist.txt", "https://raw.githubusercontent.com/dimisa-RUAdList/RUAdListCDN/main/lists/ruadlist.ubo.min.txt"),
    // Рекламные и следящие серверы целиком: Peter Lowe — в наборе uBlock Origin по умолчанию,
    // AdGuard DNS — телеметрия и трекеры, которые прочие списки ловят только по типу запроса.
    ("peterlowe.txt", "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=1&mimetype=plaintext"),
    ("adguard-dns.txt", "https://adguardteam.github.io/AdGuardSDNSFilter/Filters/filter.txt"),
];
const TRUSTED: PermissionMask = PermissionMask::from_bits(1);
/// Скриптлеты uBlock Origin в виде ресурсов движка (`fetch_resources`); имя меняется, когда меняется
/// разбор реестра.
const RESOURCES_FILE: &str = "resources-2.json";
const MAX_RESOURCES: usize = 8 * 1024 * 1024;
const REFRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// Как часто смотреть, не пора ли обновить списки (и повторить неудачную загрузку).
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const MAX_LIST: usize = 16 * 1024 * 1024;
/// Кеш движка; имя меняется, когда меняется то, как из списков собираются правила.
const ENGINE_FILE: &str = "engine-3.dat";
const OLD_FILES: [&str; 3] = ["engine.dat", "engine-2.dat", "resources.json"];
/// Свои правила поверх списков. Метки рекламных кампаний (`utm_*`) в адресе страницы: списки uBlock
/// Origin срезают личные метки щелчка (`gclid`, `fbclid`, `yclid`…), а эти оставляют.
const OWN_RULES: &str = "\
$doc,removeparam=utm_source
$doc,removeparam=utm_medium
$doc,removeparam=utm_campaign
$doc,removeparam=utm_term
$doc,removeparam=utm_content
$doc,removeparam=utm_id
$doc,removeparam=utm_source_platform
$doc,removeparam=utm_creative_format
$doc,removeparam=utm_marketing_tactic
$doc,removeparam=utm_referrer
";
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
    /// Движок поднимается с диска при запуске.
    loading: AtomicBool,
}

/// Сколько первая страница ждёт движок, поднимающийся с диска: иначе она откроется без скриптлетов.
const STARTUP_WAIT: Duration = Duration::from_millis(300);

const USER_FILE: &str = "user.txt";

fn options(file: &str) -> ParseOptions {
    let permissions = if file.starts_with("ublock-") || file == USER_FILE { TRUSTED } else { PermissionMask::default() };
    ParseOptions { permissions, ..ParseOptions::default() }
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
    for old in OLD_FILES {
        let _ = fs::remove_file(dir.join(old));
    }
    let _ = state().dir.set(dir.clone());
    state().loading.store(dir.join(ENGINE_FILE).exists(), Ordering::Release);
    std::thread::spawn(move || {
        let started = Instant::now();
        let loaded = fs::read(dir.join(ENGINE_FILE)).ok().and_then(|data| {
            let mut rules = Rules::default();
            rules.deserialize(&data).ok().map(|()| rules)
        });
        match loaded {
            Some(rules) => {
                install(with_resources(rules, &dir));
                crate::log!("adblock: engine loaded in {:?}", started.elapsed());
                crate::shared::memstat::mark("adblock loaded");
            }
            // Кеша нет или он от другой версии движка: собрать из скачанных списков, если есть.
            None => {
                state().loading.store(false, Ordering::Release);
                build(&dir);
            }
        }
        state().loading.store(false, Ordering::Release);
    });
}

pub fn configure(enabled: bool, off: &[String]) {
    let state = state();
    state.enabled.store(enabled, Ordering::Relaxed);
    if let Ok(mut set) = state.off.write() {
        *set = off.iter().cloned().collect();
    }
}

/// Скриптлеты (`resources.json`) — движку: без них правила `+js(...)` не во что развернуть.
fn with_resources(mut rules: Rules, dir: &Path) -> Rules {
    let resources = fs::read_to_string(dir.join(RESOURCES_FILE)).ok();
    if let Some(resources) = resources.and_then(|text| serde_json::from_str::<Vec<Resource>>(&text).ok()) {
        rules.use_resources(resources);
    }
    rules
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
        // Свои правила (`user.txt`, пишет человек) — доверенные, как списки uBlock Origin.
        let user = [(USER_FILE, "")];
        for (file, _) in LISTS.iter().chain(&user) {
            if let Some(text) = list_text(dir, file) {
                set.add_filter_list(text, options(file));
                any = true;
            }
        }
        if any {
            set.add_filter_list(OWN_RULES.to_owned(), ParseOptions::default());
            let started = Instant::now();
            let rules = Rules::new_with_filter_set(set);
            let _ = write_atomic(&dir.join(ENGINE_FILE), &rules.serialize());
            install(with_resources(rules, dir));
            crate::log!("adblock: engine built in {:?}", started.elapsed());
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
    let max_age = fs::read_to_string(path).ok().and_then(|text| expires(&text)).map_or(REFRESH, |age| age.clamp(CHECK_EVERY, REFRESH));
    modified.map_or(true, |at| SystemTime::now().duration_since(at).map_or(false, |age| age > max_age))
}

/// Срок из шапки списка: `! Expires: 8 hours`, `! Expires: 4 days (update frequency)`. uBlock Origin
/// по нему обновляет, например, «быстрые исправления» для YouTube — раз в 8 часов.
fn expires(text: &str) -> Option<Duration> {
    let line = text.lines().take(40).find_map(|line| line.strip_prefix("! Expires:"))?;
    let mut words = line.split_whitespace();
    let count: u64 = words.next()?.parse().ok()?;
    let unit = words.next().unwrap_or("days");
    let secs = if unit.starts_with("hour") { 3600 } else if unit.starts_with("day") { 86400 } else { return None };
    Some(Duration::from_secs(count * secs))
}

/// Части, которые список подключает строками `!#include имя.txt` (основной список uBlock Origin
/// почти весь в них: `filters-general.txt`, `filters-2026.txt`…). Только имена рядом со списком.
fn includes(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.strip_prefix("!#include "))
        .map(str::trim)
        .filter(|name| name.ends_with(".txt") && name.len() < 100 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        .map(str::to_owned)
        .collect()
}

/// Файл части `name` списка `file`: `ublock-filters~filters-2026.txt`.
fn part_file(file: &str, name: &str) -> String {
    format!("{}~{name}", file.trim_end_matches(".txt"))
}

/// Адрес части — в той же папке, что список.
fn part_url(source: &str, name: &str) -> String {
    let url = list_url(source);
    let base = url.rfind('/').map_or(url.as_str(), |slash| &url[..=slash]);
    format!("{base}{name}")
}

/// Текст списка для движка: условия `!#if` разобраны, части `!#include` вставлены.
fn list_text(dir: &Path, file: &str) -> Option<String> {
    let text = preprocess(&fs::read_to_string(dir.join(file)).ok()?);
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        match includes(line).first() {
            Some(name) => {
                if let Ok(part) = fs::read_to_string(dir.join(part_file(file, name))) {
                    out.push_str(&preprocess(&part));
                }
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    Some(out)
}

/// Условия `!#if … !#else … !#endif` — как их видит uBlock Origin в Chromium (adblock-rust их не
/// разбирает и брал все ветки: правила для Firefox, Safari, телефонов и uBO Lite сразу).
fn preprocess(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // Для каждого открытого `!#if`: (ветка выше по вложенности включена, текущая ветка включена).
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let mut on = true;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(expr) = line.strip_prefix("!#if ") {
            let branch = condition(expr.trim());
            stack.push((on, branch));
            on = on && branch;
        } else if line.trim_end() == "!#else" {
            if let Some((outer, branch)) = stack.last_mut() {
                *branch = !*branch;
                on = *outer && *branch;
            }
        } else if line.trim_end() == "!#endif" {
            if let Some((outer, _)) = stack.pop() {
                on = outer;
            }
        } else if on {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Значение условия `!#if`: `env_chromium`, `!env_mobile`, `(a || b) && !c`. Неизвестное — ложь.
fn condition(expr: &str) -> bool {
    fn token(name: &str) -> bool {
        matches!(name, "env_chromium" | "cap_user_stylesheet" | "ext_ublock")
    }
    fn parse_or(tokens: &[&str], at: &mut usize) -> bool {
        let mut value = parse_and(tokens, at);
        while tokens.get(*at) == Some(&"||") {
            *at += 1;
            value |= parse_and(tokens, at);
        }
        value
    }
    fn parse_and(tokens: &[&str], at: &mut usize) -> bool {
        let mut value = parse_not(tokens, at);
        while tokens.get(*at) == Some(&"&&") {
            *at += 1;
            value &= parse_not(tokens, at);
        }
        value
    }
    fn parse_not(tokens: &[&str], at: &mut usize) -> bool {
        match tokens.get(*at).copied() {
            Some("!") => {
                *at += 1;
                !parse_not(tokens, at)
            }
            Some("(") => {
                *at += 1;
                let value = parse_or(tokens, at);
                if tokens.get(*at) == Some(&")") {
                    *at += 1;
                }
                value
            }
            Some(name) => {
                *at += 1;
                token(name)
            }
            None => false,
        }
    }
    let mut tokens = Vec::new();
    let mut rest = expr;
    while let Some(c) = rest.chars().next() {
        let len = match c {
            ' ' | '\t' => {
                rest = &rest[1..];
                continue;
            }
            '!' | '(' | ')' => 1,
            '&' | '|' => 2.min(rest.len()),
            _ => rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len()).max(c.len_utf8()),
        };
        tokens.push(&rest[..len]);
        rest = &rest[len..];
    }
    let mut at = 0;
    parse_or(&tokens, &mut at)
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
    if stale(&dir.join(RESOURCES_FILE)) {
        fetch_resources();
    }
    for (file, source) in LISTS {
        let path = dir.join(file);
        if stale(&path) {
            // Части скачаются вслед за свежим списком (`on_request_complete`).
            download(path, list_url(source), Some((file, source)));
            continue;
        }
        let text = fs::read_to_string(&path).unwrap_or_default();
        for name in includes(&text) {
            let part = dir.join(part_file(file, &name));
            if stale(&part) {
                download(part, part_url(source, &name), None);
            }
        }
    }
}

/// Скачать список `url` в `path`; `parent` — у списка, чьи части `!#include` качать следом.
fn download(path: PathBuf, url: String, parent: Option<(&'static str, &'static str)>) {
    let state = state();
    let Some(mut request) = request_create() else {
        return;
    };
    request.set_url(Some(&CefString::from(url.as_str())));
    request.set_method(Some(&CefString::from("GET")));
    let mut client = ListDownload::new(path, Arc::new(Mutex::new(Vec::new())), parent);
    state.downloads.fetch_add(1, Ordering::AcqRel);
    match urlrequest_create(Some(&mut request), Some(&mut client), None) {
        Some(running) => REQUESTS.with(|requests| requests.borrow_mut().push(running)),
        None => {
            state.downloads.fetch_sub(1, Ordering::AcqRel);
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
        parent: Option<(&'static str, &'static str)>,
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
                crate::log!("adblock: download failed: {}", self.path.display());
            }
            // Части свежего списка — до `download_finished`, чтобы движок собрался уже с ними.
            if let (true, Some((file, source)), Some(dir)) = (saved, self.parent, self.path.parent()) {
                for name in includes(&String::from_utf8_lossy(&data)) {
                    download(dir.join(part_file(file, &name)), part_url(source, &name), None);
                }
            }
            download_finished(saved);
        }
    }
}

thread_local! {
    /// Невидимая страница, читающая скриптлеты uBlock Origin, и когда она открыта.
    static RESOURCE_PAGE: RefCell<Option<(Browser, Option<Registration>, Instant)>> = const { RefCell::new(None) };
}

/// Скриптлеты — реестр `builtinScriptlets` uBlock Origin (последний выпуск, через jsDelivr). Его
/// читает сам Chromium в невидимой пустой странице: модуль JS, его не разобрать надёжно иначе.
const RESOURCES_SCRIPT: &str = r#"(async () => {
  const release = await (await fetch('https://api.github.com/repos/gorhill/uBlock/releases/latest')).json();
  const tag = String(release.tag_name || '');
  if (!/^[0-9][0-9a-z.\-]*$/i.test(tag)) throw new Error('bad tag ' + tag);
  const m = await import(`https://cdn.jsdelivr.net/gh/gorhill/uBlock@${tag}/src/js/resources/scriptlets.js`);
  return JSON.stringify({ tag, list: m.builtinScriptlets.map((s) => ({
    name: String(s.name), aliases: (s.aliases || []).map(String), dependencies: (s.dependencies || []).map(String),
    trusted: !!s.requiresTrust, code: String(s.fn),
  })) });
})()"#;
const RESOURCES_ID: i64 = 7;

fn fetch_resources() {
    let busy = RESOURCE_PAGE.with(|page| {
        let mut page = page.borrow_mut();
        match &*page {
            // Не ответила за две минуты (нет сети) — закрыть, попробуем в следующий раз.
            Some((browser, _, since)) if since.elapsed() > Duration::from_secs(120) => {
                if let Some(host) = browser.host() {
                    host.close_browser(1);
                }
                *page = None;
                false
            }
            Some(_) => true,
            None => false,
        }
    });
    if busy {
        return;
    }
    let window_info = WindowInfo::default().set_as_windowless(sys::HWND::default());
    let mut client = ResourceClient::new();
    let settings = BrowserSettings::default();
    if let Some(browser) = browser_host_create_browser_sync(
        Some(&window_info),
        Some(&mut client),
        Some(&CefString::from("about:blank")),
        Some(&settings),
        None,
        None,
    ) {
        RESOURCE_PAGE.with(|page| *page.borrow_mut() = Some((browser, None, Instant::now())));
    }
}

fn resources_received(json: &str) {
    if let Some((browser, _, _)) = RESOURCE_PAGE.with(|page| page.borrow_mut().take()) {
        if let Some(host) = browser.host() {
            host.close_browser(1);
        }
    }
    let Some(dir) = state().dir.get().cloned() else {
        return;
    };
    let Some(resources) = convert_resources(json) else {
        crate::log!("adblock: scriptlets: unexpected data");
        return;
    };
    let Ok(text) = serde_json::to_string(&resources) else {
        return;
    };
    let missing = missing_dependencies(&resources);
    if !missing.is_empty() {
        crate::log!("adblock: scriptlets: missing helpers {missing:?}");
    }
    if write_atomic(&dir.join(RESOURCES_FILE), text.as_bytes()).is_ok() {
        crate::log!("adblock: {} scriptlets", resources.len());
        std::thread::spawn(move || build(&dir));
    }
}

#[derive(serde::Deserialize)]
struct Scriptlet {
    name: String,
    aliases: Vec<String>,
    dependencies: Vec<String>,
    trusted: bool,
    code: String,
}

#[derive(serde::Deserialize)]
struct ScriptletList {
    list: Vec<Scriptlet>,
}

/// Реестр uBlock Origin → ресурсы движка: скриптлеты — `function имя(...)`, зависимости по именам;
/// `*.fn` — вспомогательные, среди них и классы (`JSONPath`, `ArglistParser`) и `async function`:
/// без них скриптлет падает на первом обращении (молча — вызовы обёрнуты в `try`). `trusted` —
/// только для доверенных списков.
fn convert_resources(json: &str) -> Option<Vec<Resource>> {
    if json.len() > MAX_RESOURCES {
        return None;
    }
    let list: ScriptletList = serde_json::from_str(json).ok()?;
    let resources: Vec<Resource> = list
        .list
        .into_iter()
        .filter(|item| !item.name.is_empty() && usable(&item.name, &item.code))
        .map(|item| Resource {
            kind: Kind::Mime(if item.name.ends_with(".fn") { MimeType::FnJavascript } else { MimeType::ApplicationJavascript }),
            content: base64::engine::general_purpose::STANDARD.encode(item.code),
            name: item.name,
            aliases: item.aliases,
            dependencies: item.dependencies,
            permission: if item.trusted { TRUSTED } else { PermissionMask::default() },
        })
        .collect();
    (resources.len() > 20).then_some(resources)
}

/// Зависимости, которых нет в наборе: новый вид записи в реестре uBlock Origin, который мы не берём.
fn missing_dependencies(resources: &[Resource]) -> Vec<String> {
    let names: HashSet<&str> = resources.iter().map(|r| r.name.as_str()).collect();
    let mut missing: Vec<String> =
        resources.iter().flat_map(|r| &r.dependencies).filter(|dep| !names.contains(dep.as_str())).cloned().collect();
    missing.sort();
    missing.dedup();
    missing
}

/// Движок вызывает скриптлет по имени функции (`function имя(`); вспомогательное вставляет как есть.
fn usable(name: &str, code: &str) -> bool {
    code.starts_with("function ")
        || (name.ends_with(".fn") && (code.starts_with("async function ") || code.starts_with("class ")))
}

wrap_client! {
    struct ResourceClient;

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(ResourceRender::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(ResourceLoad::new())
        }
    }
}

wrap_render_handler! {
    struct ResourceRender;

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                *rect = Rect { x: 0, y: 0, width: 16, height: 16 };
            }
        }
    }
}

wrap_load_handler! {
    struct ResourceLoad;

    impl LoadHandler {
        fn on_load_end(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: std::ffi::c_int) {
            if !frame.is_some_and(|frame| frame.is_main() != 0) {
                return;
            }
            let Some(host) = browser.and_then(|browser| browser.host()) else {
                return;
            };
            let mut observer = ResourceProbe::new();
            let registration = host.add_dev_tools_message_observer(Some(&mut observer));
            RESOURCE_PAGE.with(|page| {
                if let Some(page) = page.borrow_mut().as_mut() {
                    page.1 = registration;
                }
            });
            let params = serde_json::json!({ "expression": RESOURCES_SCRIPT, "awaitPromise": true, "returnByValue": true });
            let message = serde_json::json!({ "id": RESOURCES_ID, "method": "Runtime.evaluate", "params": params }).to_string();
            host.send_dev_tools_message(Some(message.as_bytes()));
        }
    }
}

wrap_dev_tools_message_observer! {
    struct ResourceProbe;

    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> std::ffi::c_int {
            let Some(message) = message.and_then(|message| serde_json::from_slice::<serde_json::Value>(message).ok()) else {
                return 1;
            };
            if message["id"].as_i64() != Some(RESOURCES_ID) {
                return 1;
            }
            match message["result"]["result"]["value"].as_str() {
                Some(json) => resources_received(json),
                None => crate::log!("adblock: scriptlets: {}", message["result"]["exceptionDetails"]),
            }
            1
        }
    }
}

/// Тип запроса Chromium → тип правил. Главный фрейм не проверяем: переход делает сам человек.
fn kind(resource: ResourceType) -> &'static str {
    use sys::cef_resource_type_t::*;
    match sys::cef_resource_type_t::from(resource) {
        RT_MAIN_FRAME | RT_NAVIGATION_PRELOAD_MAIN_FRAME => DOCUMENT,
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
    }
}

/// Сама страница вкладки: её не блокируем, только чистим адрес.
const DOCUMENT: &str = "document";

/// Что делать с запросом страницы.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Block,
    /// Запрос идёт по этому адресу: из него убраны метки отслеживания (правила `$removeparam`).
    Clean(String),
}

/// Выключен ли блокировщик для страницы `page_url`.
fn off_for(page_url: &str) -> bool {
    let state = state();
    !state.enabled.load(Ordering::Relaxed)
        || state.off.read().is_ok_and(|off| off.contains(tidy::site(page_url)))
}

/// Запрос страницы: блокировать, пропустить или пустить по адресу без меток отслеживания.
/// `page_url` — адрес вкладки, `frame_url` — документа, который просит (для своих и чужих сайтов
/// в правилах), `method` — GET, POST… (правила `method=`). Переход самой вкладки не блокируется.
/// Сетевой поток CEF. Заблокированное у самого сайта и его данные (не картинки и скрипты
/// рекламных серверов) — в журнал: так видно, что блокировщик сломал на странице.
pub fn check(url: &str, page_url: &str, frame_url: &str, resource: ResourceType, method: &str) -> Verdict {
    let kind = kind(resource);
    // Вкладка уходит на `url`: и выключатель сайта, и правила — по нему, а не по прежней странице.
    let page_url = if kind == DOCUMENT { url } else { page_url };
    if off_for(page_url) || !(url.starts_with("http") || url.starts_with("ws")) {
        return Verdict::Pass;
    }
    let Some(rules) = rules() else {
        return Verdict::Pass;
    };
    let source = if matches!(kind, DOCUMENT | "sub_frame") || !frame_url.starts_with("http") { page_url } else { frame_url };
    let method = if method.is_empty() { "get" } else { method };
    let Ok(request) = adblock::request::Request::new(url, source, kind, method) else {
        return Verdict::Pass;
    };
    let result = rules.check_network_request(&request);
    if kind != DOCUMENT && result.should_block() {
        if !request.is_third_party || matches!(kind, "xmlhttprequest" | "media" | "websocket" | "other") {
            crate::log!("adblock: blocked {method} {kind} {}", url.chars().take(160).collect::<String>());
        }
        return Verdict::Block;
    }
    // Предзагрузку перехода (navigation preload) ждёт service worker сайта, и перенаправление ему —
    // не ответ: оболочка YouTube (вход выполнен, `pp=` в ссылках на ролики) оставалась пустой.
    if preload(resource) {
        return Verdict::Pass;
    }
    result.rewritten_url.map_or(Verdict::Pass, Verdict::Clean)
}

fn preload(resource: ResourceType) -> bool {
    use sys::cef_resource_type_t::*;
    matches!(sys::cef_resource_type_t::from(resource), RT_NAVIGATION_PRELOAD_MAIN_FRAME | RT_NAVIGATION_PRELOAD_SUB_FRAME)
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

/// Скриптлеты uBlock Origin для страницы `url` (`+js(...)`): выполнить в главном мире до её
/// скриптов (`Page.addScriptToEvaluateOnNewDocument`). Только для документа этого хоста: скрипт
/// живёт до следующего перехода и мог бы сработать во фрейме другого сайта.
pub fn scriptlet(url: &str) -> Option<String> {
    if off_for(url) || !url.starts_with("http") {
        return None;
    }
    wait_ready();
    let script = rules()?.url_cosmetic_resources(url).injected_script;
    if script.is_empty() {
        return None;
    }
    let host = serde_json::Value::String(tidy::hostname(url).to_ascii_lowercase());
    // Отметка в консоли страницы (а значит, в журнале): скриптлеты встали в документ.
    // `scriptletGlobals` скриптлетам даёт расширение uBlock Origin; у нас — пустой.
    Some(format!(
        "if (location.hostname === {host}) (function() {{\nconsole.debug('[pilot] scriptlets', location.href);\nconst scriptletGlobals = {{}};\n{script}\n}})();"
    ))
}

/// Движок поднимается с диска (запуск): подождать его недолго.
fn wait_ready() {
    let state = state();
    let since = Instant::now();
    while state.loading.load(Ordering::Acquire) && rules().is_none() && since.elapsed() < STARTUP_WAIT {
        std::thread::sleep(Duration::from_millis(5));
    }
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

    /// Скриптлет по спискам профиля: `PILOT_ADBLOCK_SHIELD=<папка Shield>`, `PILOT_ADBLOCK_URL`,
    /// весь текст — в `PILOT_ADBLOCK_OUT`.
    #[test]
    #[ignore]
    fn eval_scriptlet() {
        let dir = PathBuf::from(std::env::var("PILOT_ADBLOCK_SHIELD").unwrap());
        let mut set = FilterSet::new(false);
        for (file, _) in LISTS {
            set.add_filter_list(list_text(&dir, file).unwrap(), options(file));
        }
        install(with_resources(Rules::new_with_filter_set(set), &dir));
        configure(true, &[]);
        let url = std::env::var("PILOT_ADBLOCK_URL").unwrap();
        let resources = rules().unwrap().url_cosmetic_resources(&url);
        println!("injected {} bytes; scriptlet: {:?}", resources.injected_script.len(), scriptlet(&url).map(|s| s.chars().take(300).collect::<String>()));
        if let Ok(out) = std::env::var("PILOT_ADBLOCK_OUT") {
            fs::write(out, &resources.injected_script).unwrap();
        }
    }

    /// Оценка наборов списков на адресах теста блокировщиков: `PILOT_ADBLOCK_EVAL=<папка>` со
    /// списками и `hosts.txt`. `cargo test -p pilot --lib eval_lists -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn eval_lists() {
        let dir = PathBuf::from(std::env::var("PILOT_ADBLOCK_EVAL").expect("PILOT_ADBLOCK_EVAL"));
        let hosts = fs::read_to_string(dir.join("hosts.txt")).unwrap();
        let ours: Vec<&str> = LISTS.iter().map(|(file, _)| *file).collect();
        let sets: [(&str, Vec<&str>); 4] = [
            ("ours", ours.clone()),
            ("ours + peter lowe", [ours.clone(), vec!["peterlowe.txt"]].concat()),
            ("ours + adguard dns", [ours.clone(), vec!["adguard-dns.txt"]].concat()),
            ("ours + both", [ours.clone(), vec!["peterlowe.txt", "adguard-dns.txt"]].concat()),
        ];
        for (name, files) in sets {
            let mut set = FilterSet::new(false);
            for file in files {
                let text = fs::read_to_string(dir.join(file)).or_else(|_| fs::read_to_string(dir.join("lists").join(file))).unwrap();
                set.add_filter_list(text, ParseOptions::default());
            }
            let rules = Rules::new_with_filter_set(set);
            let missed: Vec<&str> = hosts
                .lines()
                .filter(|host| {
                    let url = format!("https://{host}/fakepage.html");
                    let request = adblock::request::Request::new(&url, "https://adblock.turtlecute.org/", "xmlhttprequest", "get").unwrap();
                    !rules.check_network_request(&request).should_block()
                })
                .collect();
            let total = hosts.lines().count();
            println!("{name}: {}/{total} blocked; missed: {missed:?}", total - missed.len());
        }
    }

    /// Какие правила режут запросы: списки из `PILOT_ADBLOCK_SHIELD`, запросы из `PILOT_ADBLOCK_URLS`
    /// (строки `метод тип адрес`, страница — `PILOT_ADBLOCK_URL`).
    #[test]
    #[ignore]
    fn eval_urls() {
        let dir = PathBuf::from(std::env::var("PILOT_ADBLOCK_SHIELD").unwrap());
        let page = std::env::var("PILOT_ADBLOCK_URL").unwrap();
        let mut set = FilterSet::new(true);
        for (file, _) in LISTS {
            set.add_filter_list(list_text(&dir, file).unwrap(), options(file));
        }
        let rules = Rules::new_with_filter_set(set);
        for line in fs::read_to_string(std::env::var("PILOT_ADBLOCK_URLS").unwrap()).unwrap().lines() {
            let mut parts = line.split_whitespace();
            let (Some(method), Some(kind), Some(url)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let request = adblock::request::Request::new(url, &page, kind, method).unwrap();
            let result = rules.check_network_request(&request);
            println!("{} {method} {kind} {url}\n    filter={:?} exception={:?} redirect={:?}", if result.should_block() { "BLOCK" } else { "ok   " }, result.filter, result.exception, result.redirect);
        }
    }

    /// Цена проверки запроса: `PILOT_ADBLOCK_SHIELD=<папка Shield>`.
    /// `cargo test --release -p pilot --lib bench_check -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_check() {
        let dir = PathBuf::from(std::env::var("PILOT_ADBLOCK_SHIELD").unwrap());
        let mut engine = Rules::default();
        engine.deserialize(&fs::read(dir.join(ENGINE_FILE)).unwrap()).unwrap();
        install(with_resources(engine, &dir));
        configure(true, &["example.org".to_owned()]);
        let page = "https://www.youtube.com/watch?v=OHAjc-ayhus&list=RD-HkuI3EOBCk&index=4";
        let urls = [
            ("https://www.youtube.com/s/desktop/abcd1234/jsbin/desktop_polymer.vflset/desktop_polymer.js", "RT_SCRIPT"),
            ("https://i.ytimg.com/vi/OHAjc-ayhus/hqdefault.jpg?sqp=-oaymwEcCNACELwBSFXyq4qpAw4IARUAAIhCGAFwAcABBg==&rs=AOn4CLBabc", "RT_IMAGE"),
            ("https://rr5---sn-q4fzen7y.googlevideo.com/videoplayback?expire=1762700000&ei=uUf-MOVHPqr5dwft5ziXGy3&ip=97.33.87.63&id=o-AF8jHKzN677uDtOTmh5TMET1k5PuFywEAdjFPiQ&itag=399&source=youtube&requiressl=yes&mime=video%2Fmp4&range=0-100000", "RT_XHR"),
            ("https://googleads.g.doubleclick.net/pagead/id", "RT_XHR"),
            ("https://www.youtube.com/youtubei/v1/log_event?alt=json", "RT_XHR"),
            ("https://www.youtube.com/youtubei/v1/player?prettyPrint=false", "RT_XHR"),
            ("https://fonts.gstatic.com/s/roboto/v30/KFOmCnqEu92Fr1Mu4mxK.woff2", "RT_FONT_RESOURCE"),
            ("https://www.gstatic.com/youtube/img/branding/favicon/favicon_144x144.png", "RT_IMAGE"),
            ("https://www.google-analytics.com/analytics.js", "RT_SCRIPT"),
            ("https://yt3.ggpht.com/ytc/AIdro_abcdefghijklmnopqrstuvwxyz=s88-c-k-c0x00ffffff-no-rj", "RT_IMAGE"),
            ("https://www.youtube.com/api/stats/qoe?fmt=399&afmt=251&cpn=BWfKNkpx9ZrexWME&el=detailpage&ns=yt", "RT_XHR"),
            ("https://static.doubleclick.net/instream/ad_status.js", "RT_SCRIPT"),
            ("https://www.youtube.com/s/player/abcd1234/player_ias.vflset/en_US/base.js", "RT_SCRIPT"),
            ("https://accounts.google.com/RotateCookiesPage?og_pid=1&rot=3&origin=https%3A%2F%2Fwww.youtube.com", "RT_SUB_FRAME"),
            ("https://cdn.jsdelivr.net/npm/bootstrap@5.3.0/dist/css/bootstrap.min.css", "RT_STYLESHEET"),
            ("https://upload.wikimedia.org/wikipedia/commons/thumb/a/a9/Example.jpg/320px-Example.jpg", "RT_IMAGE"),
        ];
        use sys::cef_resource_type_t::*;
        let kind_of = |name: &str| ResourceType::from(match name {
            "RT_SCRIPT" => RT_SCRIPT, "RT_IMAGE" => RT_IMAGE, "RT_XHR" => RT_XHR, "RT_FONT_RESOURCE" => RT_FONT_RESOURCE,
            "RT_SUB_FRAME" => RT_SUB_FRAME, _ => RT_STYLESHEET,
        });
        let requests: Vec<(&str, ResourceType)> = urls.iter().map(|(url, kind)| (*url, kind_of(kind))).collect();
        let blocked = requests.iter().filter(|(url, kind)| check(url, page, page, *kind, "GET") == Verdict::Block).count();
        let mut samples = Vec::new();
        for _ in 0..15 {
            let started = Instant::now();
            for _ in 0..2000 {
                for (url, kind) in &requests {
                    std::hint::black_box(check(std::hint::black_box(url), page, page, *kind, "GET"));
                }
            }
            samples.push(started.elapsed().as_nanos() as f64 / (2000 * requests.len()) as f64);
        }
        samples.sort_by(f64::total_cmp);
        println!("check: {} of {} blocked; ns per request: median {:.0}, min {:.0}, max {:.0}", blocked, requests.len(), samples[7], samples[0], samples[14]);
        let rules = rules().unwrap();
        let parse = Instant::now();
        for _ in 0..2000 {
            for (url, _) in &requests {
                let _ = std::hint::black_box(adblock::request::Request::new(std::hint::black_box(url), page, "script", "get"));
            }
        }
        let parse = parse.elapsed().as_nanos() as f64 / (2000 * requests.len()) as f64;
        let parsed: Vec<_> = requests.iter().map(|(url, _)| adblock::request::Request::new(url, page, "script", "get").unwrap()).collect();
        let matching = Instant::now();
        for _ in 0..2000 {
            for request in &parsed {
                std::hint::black_box(rules.check_network_request(std::hint::black_box(request)).should_block());
            }
        }
        let matching = matching.elapsed().as_nanos() as f64 / (2000 * requests.len()) as f64;
        println!("  parts, ns per request: Request::new {parse:.0}, check_network_request {matching:.0}");
        for (url, kind) in &requests {
            let started = Instant::now();
            for _ in 0..20000 {
                std::hint::black_box(check(std::hint::black_box(url), page, page, *kind, "GET"));
            }
            println!("  {:>6.0} ns  {}", started.elapsed().as_nanos() as f64 / 20000.0, &url[..url.len().min(70)]);
        }
    }

    #[test]
    fn helpers_classes_and_async_kept() {
        let json = serde_json::json!({ "list": (0..25).map(|i| serde_json::json!({
            "name": format!("s{i}.js"), "aliases": [], "dependencies": ["jsonpath.fn", "wait.fn"], "trusted": false,
            "code": format!("function s{i}() {{ JSONPath.create(''); }}"),
        })).chain([
            serde_json::json!({ "name": "jsonpath.fn", "aliases": [], "dependencies": [], "trusted": false, "code": "class JSONPath {}" }),
            serde_json::json!({ "name": "wait.fn", "aliases": [], "dependencies": [], "trusted": false, "code": "async function waitFn() {}" }),
            serde_json::json!({ "name": "bad.js", "aliases": [], "dependencies": [], "trusted": false, "code": "class Bad {}" }),
        ]).collect::<Vec<_>>() });
        let resources = convert_resources(&json.to_string()).unwrap();
        assert!(missing_dependencies(&resources).is_empty());
        assert!(!resources.iter().any(|r| r.name == "bad.js"));
        let mut set = FilterSet::new(false);
        set.add_filter_list("example.com##+js(s1)".to_string(), ParseOptions::default());
        let mut rules = Rules::new_with_filter_set(set);
        rules.use_resources(convert_resources(&json.to_string()).unwrap());
        let script = rules.url_cosmetic_resources("https://example.com/").injected_script;
        assert!(script.contains("class JSONPath {}") && script.contains("s1()"), "{script}");
    }

    #[test]
    fn preprocess_like_ubo_in_chromium() {
        let text = "a\n!#if env_firefox\nfirefox\n!#else\nnot-firefox\n!#endif\n!#if !env_mobile\n!#if cap_html_filtering\nhtml\n!#else\nno-html\n!#endif\n!#endif\n!#if (env_chromium && !ext_ubol) || env_safari\nchromium\n!#endif\nz\n";
        assert_eq!(preprocess(text), "a\nnot-firefox\nno-html\nchromium\nz\n");
        assert_eq!(includes("x\n!#include filters-2026.txt\n!#include ../evil.txt\n"), ["filters-2026.txt"]);
        assert_eq!(part_url("filters.txt", "filters-2026.txt"), format!("{UBO}filters-2026.txt"));
        assert_eq!(expires("! Title: x\n! Expires: 8 hours\n"), Some(Duration::from_secs(8 * 3600)));
        assert_eq!(expires("! Expires: 4 days (update frequency)\n"), Some(Duration::from_secs(4 * 86400)));
    }

    #[test]
    fn rules_block_and_hide() {
        let mut set = FilterSet::new(false);
        // Как в списках uBlock Origin: метка щелчка — в любом запросе, у одного сайта — своя.
        let lists = "||ads.example^\n@@||ads.example/ok.js\nnews.io##.promo\n##.ad-banner\n$removeparam=fbclid\n||shop.io^$doc,removeparam=ref\n";
        set.add_filter_list(lists.to_owned(), ParseOptions::default());
        set.add_filter_list(OWN_RULES.to_owned(), ParseOptions::default());
        install(Rules::new_with_filter_set(set));
        configure(true, &[]);
        let script = ResourceType::from(sys::cef_resource_type_t::RT_SCRIPT);
        let news = "https://news.io/";
        assert_eq!(check("https://ads.example/x.js", news, news, script, "GET"), Verdict::Block);
        assert_eq!(check("https://ads.example/ok.js", news, news, script, "GET"), Verdict::Pass);
        assert_eq!(check("https://cdn.io/x.js", news, news, script, "GET"), Verdict::Pass);
        let main = ResourceType::from(sys::cef_resource_type_t::RT_MAIN_FRAME);
        assert_eq!(check("https://ads.example/", "https://ads.example/", "", main, "GET"), Verdict::Pass, "pages the person opens");
        // Метки отслеживания: из адреса страницы уходят, остальное на месте и в том же порядке.
        let clean = |url: &str| check(url, news, "", main, "GET");
        assert_eq!(clean("https://shop.io/item?id=7&utm_source=mail&fbclid=abc&utm_medium=x&color=red#top"), Verdict::Clean("https://shop.io/item?id=7&color=red#top".into()));
        assert_eq!(clean("https://shop.io/?utm_campaign=sale"), Verdict::Clean("https://shop.io/".into()));
        assert_eq!(clean("https://shop.io/?ref=friend&id=1"), Verdict::Clean("https://shop.io/?id=1".into()));
        let preload = ResourceType::from(sys::cef_resource_type_t::RT_NAVIGATION_PRELOAD_MAIN_FRAME);
        assert_eq!(check("https://shop.io/?ref=friend&id=1", news, "", preload, "GET"), Verdict::Pass, "a service worker waits for this answer");
        assert_eq!(clean("https://other.io/?ref=friend&id=1"), Verdict::Pass, "a rule of another site");
        assert_eq!(clean("https://shop.io/item?id=7&source=utm_source"), Verdict::Pass, "names, not values");
        // Метки кампаний — только у самой страницы; метка щелчка — ещё во фреймах и запросах
        // данных (так правило без вида запроса читает adblock-rust), но не в скриптах и картинках.
        let data = ResourceType::from(sys::cef_resource_type_t::RT_XHR);
        assert_eq!(check("https://api.io/x?utm_source=a", news, news, data, "GET"), Verdict::Pass);
        assert_eq!(check("https://api.io/x?fbclid=a&v=2", news, news, data, "GET"), Verdict::Clean("https://api.io/x?v=2".into()));
        assert_eq!(check("https://cdn.io/x.js?fbclid=a&v=2", news, news, script, "GET"), Verdict::Pass);
        let page = cosmetic("https://www.news.io/a").unwrap();
        assert_eq!(page.css, ".promo{display:none!important}\n");
        let generic = generic_css(&["ad-banner".to_owned(), "text".to_owned()], &[], &page.generic.unwrap());
        assert_eq!(generic, ".ad-banner{display:none!important}\n");
        configure(true, &["news.io".to_owned(), "shop.io".to_owned()]);
        assert_eq!(check("https://ads.example/x.js", news, news, script, "GET"), Verdict::Pass, "site turned off");
        assert_eq!(clean("https://shop.io/?utm_campaign=sale"), Verdict::Pass, "the site the tab goes to is turned off");
        assert!(cosmetic("https://news.io/").is_none());
        configure(true, &[]);
    }
}

