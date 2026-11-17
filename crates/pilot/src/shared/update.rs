//! Автообновление: выпуски — релизы проекта на GitLab, установщик — пакет `pilot-windows`.
//!
//! Раз в 6 часов (и по «Проверить») — последний релиз; новее нашего — его `update.json` (версия,
//! файл, размер, SHA-256, подпись Ed25519 ключом выпусков — `pilot-sign`), затем установщик в
//! `<профиль>\Update`. Подпись или хэш не сошлись — не ставится. Готовое ставится по кнопке
//! «Обновить» (Pilot закрывается, установщик ждёт его выхода и запускает снова) или при следующем
//! запуске. Только у Pilot, поставленного установщиком: сборки разработчика не обновляются.

use super::engine::AppEvent;
use super::platform;
use cef::*;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use winit::event_loop::EventLoopProxy;

const API: &str = "https://gitlab.godsq.ru/api/v4/projects/6";
const PACKAGE: &str = "pilot-windows";
/// Открытый ключ выпусков (`pilot-sign keygen`); закрытый — только у того, кто выпускает.
const PUBLIC_KEY: &str = "2e9eeeeced5e4914acb353b1a9ea6132db78422c336396264e5e910b97c8e33c";
const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
const RETRY: Duration = Duration::from_secs(3600);
/// Загрузка молчит дольше — бросаем, попробуем позже.
const STALL: Duration = Duration::from_secs(300);
const MAX_JSON: usize = 1 << 20;
const MAX_INSTALLER: u64 = 1 << 30;
/// Установщик не сработал столько раз — готовое обновление выбрасываем.
const MAX_TRIES: u32 = 2;
const READY_FILE: &str = "ready.json";

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Сборка разработчика: не обновляется.
    Off,
    Idle,
    Checking,
    Latest,
    /// Доля скачанного, если сервер назвал размер.
    Downloading(Option<f32>),
    /// Скачано и проверено: версия.
    Ready(String),
    Failed(String),
}

impl Status {
    fn busy(&self) -> bool {
        matches!(self, Status::Checking | Status::Downloading(_))
    }
}

/// `update.json` выпуска; в `ready.json` — он же с числом попыток установки.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Manifest {
    version: String,
    file: String,
    size: u64,
    sha256: String,
    signature: String,
    #[serde(default)]
    tries: u32,
}

struct State {
    dir: PathBuf,
    current: String,
    status: Mutex<Status>,
    next_check: Mutex<Instant>,
    activity: Mutex<Instant>,
    install_on_exit: AtomicBool,
    proxy: EventLoopProxy<AppEvent>,
}

static STATE: OnceLock<State> = OnceLock::new();
/// Запущен установщиком (`--pilot-after-setup`): вкладки прошлого раза вернуть в любом случае.
static AFTER_SETUP: AtomicBool = AtomicBool::new(false);

pub fn set_after_setup() {
    AFTER_SETUP.store(true, Ordering::Relaxed);
}

pub fn after_setup() -> bool {
    AFTER_SETUP.load(Ordering::Relaxed)
}

thread_local! {
    /// Идущий запрос: держим, пока не закончится.
    static REQUEST: RefCell<Option<Urlrequest>> = const { RefCell::new(None) };
}

/// Отладочная сборка: сервер и ключ из `PILOT_UPDATE_URL` / `PILOT_UPDATE_KEY` (тест
/// `run-update.ps1`); в выпуске их нет.
fn test_override(name: &str) -> Option<String> {
    cfg!(debug_assertions).then(|| std::env::var(name).ok()).flatten().filter(|value| !value.is_empty())
}

fn api() -> String {
    test_override("PILOT_UPDATE_URL").unwrap_or_else(|| API.to_owned())
}

fn enabled() -> bool {
    platform::installed() || test_override("PILOT_UPDATE_URL").is_some()
}

/// Версия этой сборки.
pub fn version() -> String {
    platform::app_version().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

/// Включить обновления (только у установленного Pilot). Остатки прошлых обновлений убираем.
pub fn start(profile: &Path, proxy: EventLoopProxy<AppEvent>) {
    if !enabled() {
        return;
    }
    let dir = profile.join("Update");
    let current = version();
    let status = match read_ready(&dir) {
        Some(ready) if newer(&ready.version, &current) && dir.join(&ready.file).is_file() => Status::Ready(ready.version),
        _ => {
            let _ = fs::remove_dir_all(&dir);
            Status::Idle
        }
    };
    let now = Instant::now();
    let _ = STATE.set(State {
        dir,
        current,
        status: Mutex::new(status),
        next_check: Mutex::new(now + if test_override("PILOT_UPDATE_URL").is_some() { Duration::ZERO } else { FIRST_CHECK }),
        activity: Mutex::new(now),
        install_on_exit: AtomicBool::new(false),
        proxy,
    });
}

pub fn status() -> Status {
    STATE.get().and_then(|state| state.status.lock().ok().map(|status| status.clone())).unwrap_or(Status::Off)
}

fn set_status(status: Status) {
    let Some(state) = STATE.get() else {
        return;
    };
    if let Ok(mut current) = state.status.lock() {
        if *current == status {
            return;
        }
        *current = status;
    }
    let _ = state.proxy.send_event(AppEvent::Repaint(Duration::ZERO));
}

/// Раз в полминуты из потока интерфейса CEF: пора — проверить; `auto` — настройка пользователя.
pub fn tick(auto: bool) {
    let Some(state) = STATE.get() else {
        return;
    };
    let status = status();
    if status.busy() {
        if state.activity.lock().is_ok_and(|at| at.elapsed() > STALL) {
            crate::log!("update: no response, giving up for now");
            fail(tr!("Сервер не отвечает", "The server isn't responding"));
        }
        return;
    }
    let due = state.next_check.lock().is_ok_and(|at| Instant::now() >= *at);
    if auto && due && !matches!(status, Status::Ready(_)) {
        check();
    }
}

/// «Проверить обновления» в настройках.
pub fn check_now() {
    if STATE.get().is_some() && !status().busy() {
        check();
    }
}

fn check() {
    let Some(state) = STATE.get() else {
        return;
    };
    if let Ok(mut next) = state.next_check.lock() {
        *next = Instant::now() + CHECK_EVERY;
    }
    set_status(Status::Checking);
    fetch(format!("{}/releases/permalink/latest", api()), Step::Release, None);
}

fn fail(text: &str) {
    REQUEST.with(|request| {
        if let Some(request) = request.borrow_mut().take() {
            request.cancel();
        }
    });
    if let Some(state) = STATE.get() {
        if let Ok(mut next) = state.next_check.lock() {
            *next = Instant::now() + RETRY;
        }
    }
    set_status(Status::Failed(text.to_owned()));
}

/// Кнопка «Обновить»: Pilot закрывается, после выхода запускается установщик (`finish`).
pub fn install_on_exit() {
    if let Some(state) = STATE.get() {
        state.install_on_exit.store(true, Ordering::Release);
    }
}

/// После выхода из цикла событий и остановки Chromium.
pub fn finish() {
    if let Some(state) = STATE.get().filter(|state| state.install_on_exit.load(Ordering::Acquire)) {
        install(&state.dir, &state.current);
    }
}

/// При запуске: готовое обновление — поставить сейчас (Pilot не запускается, его запустит
/// установщик). `true` — установщик запущен.
pub fn install_pending(profile: &Path) -> bool {
    enabled() && install(&profile.join("Update"), &version())
}

fn install(dir: &Path, current: &str) -> bool {
    let Some(mut ready) = read_ready(dir) else {
        return false;
    };
    let file = dir.join(&ready.file);
    let usable = newer(&ready.version, current) && ready.tries < MAX_TRIES && verify(&ready) && file_matches(&file, &ready);
    if !usable {
        crate::log!("update: dropping {} (tries {})", ready.version, ready.tries);
        let _ = fs::remove_dir_all(dir);
        return false;
    }
    ready.tries += 1;
    if write_ready(dir, &ready).is_err() {
        return false;
    }
    crate::log!("update: installing {} over {current}", ready.version);
    // `/PILOTUPDATE` — установщик ждёт, пока Pilot закроется (`installer/pilot.iss`).
    match std::process::Command::new(&file).args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/PILOTUPDATE"]).spawn() {
        Ok(_) => true,
        Err(error) => {
            crate::log!("update: installer did not start: {error}");
            false
        }
    }
}

fn read_ready(dir: &Path) -> Option<Manifest> {
    let ready: Manifest = serde_json::from_slice(&fs::read(dir.join(READY_FILE)).ok()?).ok()?;
    valid_file_name(&ready.file).then_some(ready)
}

fn write_ready(dir: &Path, ready: &Manifest) -> std::io::Result<()> {
    let temp = dir.join("ready.tmp");
    fs::write(&temp, serde_json::to_vec(ready).map_err(std::io::Error::other)?)?;
    fs::rename(temp, dir.join(READY_FILE))
}

/// Подписанный текст; тот же собирает `pilot-sign`.
fn message(manifest: &Manifest) -> String {
    format!("pilot-update-v1\n{}\n{}\n{}\n{}\n", manifest.version, manifest.file, manifest.size, manifest.sha256)
}

fn verify(manifest: &Manifest) -> bool {
    verify_with(manifest, &test_override("PILOT_UPDATE_KEY").unwrap_or_else(|| PUBLIC_KEY.to_owned()))
}

fn verify_with(manifest: &Manifest, key: &str) -> bool {
    let key = unhex(key).and_then(|key| <[u8; 32]>::try_from(key).ok()).and_then(|key| VerifyingKey::from_bytes(&key).ok());
    let signature = unhex(&manifest.signature).and_then(|bytes| <[u8; 64]>::try_from(bytes).ok()).map(|bytes| Signature::from_bytes(&bytes));
    match (key, signature) {
        (Some(key), Some(signature)) => key.verify_strict(message(manifest).as_bytes(), &signature).is_ok(),
        _ => false,
    }
}

fn file_matches(path: &Path, manifest: &Manifest) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                hasher.update(&buffer[..read]);
                size += read as u64;
            }
            Err(_) => return false,
        }
    }
    size == manifest.size && hex(&hasher.finalize()) == manifest.sha256
}

/// Версия годится в адрес и имя файла.
fn valid_version(version: &str) -> bool {
    !version.is_empty() && version.len() <= 64 && version.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

fn valid_file_name(name: &str) -> bool {
    name.strip_prefix("Pilot-").and_then(|rest| rest.strip_suffix("-setup.exe")).is_some_and(valid_version)
}

/// `a` новее `b`: `0.0.2` > `0.0.1` > `0.0.1-dev.20261115.1200` > `0.0.1-dev.20261114.0900`.
pub fn newer(a: &str, b: &str) -> bool {
    fn key(version: &str) -> (Vec<u64>, bool, Vec<u64>) {
        let (core, pre) = version.split_once('-').map_or((version, None), |(core, pre)| (core, Some(pre)));
        let numbers = |text: &str| text.split('.').filter_map(|part| part.parse().ok()).collect::<Vec<u64>>();
        (numbers(core), pre.is_none(), pre.map(numbers).unwrap_or_default())
    }
    key(a) > key(b)
}

#[derive(Clone)]
enum Step {
    Release,
    Manifest(String),
    Installer(Box<Manifest>),
}

/// Куда идут данные ответа: в память (JSON) или в файл установщика.
struct Sink {
    data: Vec<u8>,
    file: Option<(PathBuf, fs::File)>,
    hasher: Sha256,
    size: u64,
    broken: bool,
}

fn fetch(url: String, step: Step, file: Option<(PathBuf, fs::File)>) {
    let Some(mut request) = request_create() else {
        return fail(tr!("Не вышло начать загрузку", "Couldn't start the download"));
    };
    request.set_url(Some(&CefString::from(url.as_str())));
    request.set_method(Some(&CefString::from("GET")));
    // Мимо кэша Chromium: установщик — 150 МБ, а ответы о выпусках должны быть свежими.
    request.set_flags((sys::cef_urlrequest_flags_t::UR_FLAG_SKIP_CACHE.0 | sys::cef_urlrequest_flags_t::UR_FLAG_DISABLE_CACHE.0) as _);
    let sink = Sink { data: Vec::new(), file, hasher: Sha256::new(), size: 0, broken: false };
    let mut client = Fetch::new(step, Arc::new(Mutex::new(sink)));
    if let Some(state) = STATE.get() {
        if let Ok(mut at) = state.activity.lock() {
            *at = Instant::now();
        }
    }
    match urlrequest_create(Some(&mut request), Some(&mut client), None) {
        Some(running) => REQUEST.with(|request| *request.borrow_mut() = Some(running)),
        None => fail(tr!("Не вышло начать загрузку", "Couldn't start the download")),
    }
}

wrap_urlrequest_client! {
    struct Fetch {
        step: Step,
        sink: Arc<Mutex<Sink>>,
    }

    impl UrlrequestClient {
        fn on_download_data(&self, _request: Option<&mut Urlrequest>, data: *const u8, data_length: usize) {
            if data.is_null() {
                return;
            }
            // SAFETY: CEF отдаёт `data_length` байт по `data` на время вызова.
            let chunk = unsafe { std::slice::from_raw_parts(data, data_length) };
            let Ok(mut sink) = self.sink.lock() else {
                return;
            };
            let sink = &mut *sink;
            sink.size += chunk.len() as u64;
            match &mut sink.file {
                Some((_, file)) => {
                    sink.hasher.update(chunk);
                    if sink.size > MAX_INSTALLER || file.write_all(chunk).is_err() {
                        sink.broken = true;
                    }
                }
                None if sink.data.len() + chunk.len() <= MAX_JSON => sink.data.extend_from_slice(chunk),
                None => sink.broken = true,
            }
        }

        fn on_download_progress(&self, _request: Option<&mut Urlrequest>, current: i64, total: i64) {
            if let Some(state) = STATE.get() {
                if let Ok(mut at) = state.activity.lock() {
                    *at = Instant::now();
                }
            }
            if matches!(self.step, Step::Installer(_)) {
                // Шаг в 1 %: перерисовка не чаще.
                let part = (total > 0).then(|| (current * 100 / total) as f32 / 100.0);
                set_status(Status::Downloading(part));
            }
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let (ok, code) = request.map_or((false, 0), |request| {
                let success = sys::cef_urlrequest_status_t::from(request.request_status()) == sys::cef_urlrequest_status_t::UR_SUCCESS;
                (success, request.response().map_or(0, |response| response.status()))
            });
            let sink = self.sink.lock().map(|mut sink| {
                std::mem::replace(&mut *sink, Sink { data: Vec::new(), file: None, hasher: Sha256::new(), size: 0, broken: true })
            });
            let Ok(sink) = sink else {
                return fail(tr!("Ошибка загрузки", "Download error"));
            };
            REQUEST.with(|request| request.borrow_mut().take());
            if !ok {
                crate::log!("update: request failed");
                return fail(tr!("Нет связи с сервером обновлений", "No connection to the update server"));
            }
            match &self.step {
                Step::Release => release_received(code, &sink.data),
                Step::Manifest(version) => manifest_received(code, &sink.data, version),
                Step::Installer(manifest) => installer_received(code, sink, manifest),
            }
        }
    }
}

fn release_received(code: i32, data: &[u8]) {
    // Релизов ещё нет.
    if code == 404 {
        return set_status(Status::Latest);
    }
    let Some(state) = STATE.get() else {
        return;
    };
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }
    let release = (code == 200).then(|| serde_json::from_slice::<Release>(data).ok()).flatten();
    let Some(version) = release.map(|release| release.tag_name.trim_start_matches('v').to_owned()).filter(|v| valid_version(v)) else {
        crate::log!("update: unexpected answer about releases ({code})");
        return fail(tr!("Сервер обновлений ответил не так", "Unexpected answer from the update server"));
    };
    if !newer(&version, &state.current) {
        crate::log!("update: {} is the latest", state.current);
        return set_status(Status::Latest);
    }
    crate::log!("update: {version} is out, have {}", state.current);
    fetch(format!("{}/packages/generic/{PACKAGE}/{version}/update.json", api()), Step::Manifest(version), None);
}

fn manifest_received(code: i32, data: &[u8], version: &str) {
    let Some(state) = STATE.get() else {
        return;
    };
    let manifest = (code == 200).then(|| serde_json::from_slice::<Manifest>(data).ok()).flatten();
    let Some(manifest) = manifest else {
        crate::log!("update: no update.json for {version} ({code})");
        return fail(tr!("Выпуск без файла обновления", "The release has no update file"));
    };
    let fits = manifest.version == version && valid_file_name(&manifest.file) && manifest.size <= MAX_INSTALLER;
    if !fits || !verify(&manifest) {
        crate::log!("update: {version}: signature or manifest does not match, not downloading");
        return fail(tr!("Подпись обновления не сошлась", "The update signature doesn't match"));
    }
    let manifest = Manifest { tries: 0, ..manifest };
    let _ = fs::remove_dir_all(&state.dir);
    let part = state.dir.join(format!("{}.part", manifest.file));
    let file = fs::create_dir_all(&state.dir).and_then(|()| fs::File::create(&part));
    let Ok(file) = file else {
        return fail(tr!("Не вышло записать файл обновления", "Couldn't write the update file"));
    };
    set_status(Status::Downloading(None));
    let url = format!("{}/packages/generic/{PACKAGE}/{version}/{}", api(), manifest.file);
    fetch(url, Step::Installer(Box::new(manifest)), Some((part, file)));
}

fn installer_received(code: i32, sink: Sink, manifest: &Manifest) {
    let Some(state) = STATE.get() else {
        return;
    };
    let Some((part, file)) = sink.file else {
        return;
    };
    let flushed = file.sync_all().is_ok();
    drop(file);
    let sha256 = hex(&sink.hasher.finalize());
    if code != 200 || sink.broken || !flushed || sink.size != manifest.size || sha256 != manifest.sha256 {
        crate::log!("update: installer {} broken ({code}, {} of {} bytes)", manifest.version, sink.size, manifest.size);
        let _ = fs::remove_file(&part);
        return fail(tr!("Файл обновления повреждён", "The update file is damaged"));
    }
    let saved = fs::rename(&part, state.dir.join(&manifest.file)).and_then(|()| write_ready(&state.dir, manifest));
    if saved.is_err() {
        return fail(tr!("Не вышло записать файл обновления", "Couldn't write the update file"));
    }
    crate::log!("update: {} downloaded and verified", manifest.version);
    set_status(Status::Ready(manifest.version.clone()));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn versions_order() {
        assert!(newer("0.0.1-dev.20261115.1200", "0.0.1-dev.20261114.0900"));
        assert!(newer("0.0.1-dev.20261115.1201", "0.0.1-dev.20261115.1200"));
        assert!(newer("0.0.1", "0.0.1-dev.20261115.1200"));
        assert!(newer("0.0.2-dev.20261101.0000", "0.0.1"));
        assert!(newer("0.1.0", "0.0.9"));
        assert!(!newer("0.0.1-dev.20261113.0103", "0.0.1-dev.20261113.0103"));
        assert!(!newer("0.0.1-dev.20261113.0103", "0.0.1-dev.20261114.0000"));
    }

    #[test]
    fn names_and_versions_are_checked() {
        assert!(valid_file_name("Pilot-0.0.1-dev.20261115.1200-setup.exe"));
        assert!(!valid_file_name("Pilot-../../x-setup.exe"));
        assert!(!valid_file_name("evil.exe"));
        assert!(!valid_version("1.0/../x"));
        assert!(!valid_version(""));
    }

    /// Выпуск 1.0.0 с GitLab: `pilot-sign` и Pilot читают подпись одинаково, ключ — тот.
    #[test]
    fn published_release_verifies() {
        let manifest: Manifest = serde_json::from_str(
            r#"{"file": "Pilot-1.0.1-setup.exe",
                "sha256": "69604a41f9606147b4ff2b993df4fff3935c9d8597a8afb78e3c503105f9a1f4",
                "signature": "e152c4bddeba1f484d127e8571a9b1ab9c269d9e2bf8d3535157d14adb7425949d4b128b26cf3fedd57d58ed68aef333130d57e592ce1d553f3099f70850f209",
                "size": 152254797, "version": "1.0.1"}"#,
        )
        .unwrap();
        assert!(verify_with(&manifest, PUBLIC_KEY));
        assert!(!verify_with(&Manifest { version: "1.0.2".into(), ..manifest }, PUBLIC_KEY));
    }

    #[test]
    fn signature_binds_every_field() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let public = hex(&key.verifying_key().to_bytes());
        let mut manifest = Manifest {
            version: "0.0.1-dev.20261115.1200".into(),
            file: "Pilot-0.0.1-dev.20261115.1200-setup.exe".into(),
            size: 123,
            sha256: "ab".repeat(32),
            signature: String::new(),
            tries: 0,
        };
        manifest.signature = hex(&key.sign(message(&manifest).as_bytes()).to_bytes());
        assert!(verify_with(&manifest, &public));
        // Попытки установки — не часть подписи.
        assert!(verify_with(&Manifest { tries: 1, ..manifest.clone() }, &public));
        assert!(!verify_with(&Manifest { size: 124, ..manifest.clone() }, &public));
        assert!(!verify_with(&Manifest { version: "0.0.2".into(), ..manifest.clone() }, &public));
        assert!(!verify_with(&Manifest { sha256: "cd".repeat(32), ..manifest.clone() }, &public));
        assert!(!verify_with(&manifest, PUBLIC_KEY));
    }
}
