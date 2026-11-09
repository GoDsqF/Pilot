//! Журнал: `<профиль>\logs\pilot.log`. Наши строки и журнал Chromium (консоль страниц, ошибки
//! сети и т. п.) в одном файле, по времени; прошлый запуск — `pilot.prev.log`.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static FILE: Mutex<Journal> = Mutex::new(Journal { path: None, file: None, early: Vec::new() });

struct Journal {
    path: Option<PathBuf>,
    file: Option<File>,
    /// До `open`: Chromium при запуске пересоздаёт файл журнала.
    early: Vec<String>,
}

/// Строка в журнал (и в stderr: тесты перенаправляют его в свой файл).
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::shared::log::write(format_args!($($arg)*)) };
}

/// Журнал профиля: прошлый — в `pilot.prev.log`; путь — Chromium, он пишет туда же.
pub fn start(profile: &Path) -> Option<PathBuf> {
    let dir = profile.join("logs");
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join("pilot.log");
    // Не вышло (журнал держит другой экземпляр) — допишем в тот же.
    let _ = fs::rename(&path, dir.join("pilot.prev.log"));
    FILE.lock().ok()?.path = Some(path.clone());
    std::panic::set_hook(Box::new(|info| write(format_args!("PANIC: {info}"))));
    Some(path)
}

/// После запуска CEF: дописывать в файл, который он создал.
pub fn open() {
    let Ok(mut journal) = FILE.lock() else {
        return;
    };
    let Some(mut file) = journal.path.as_ref().and_then(|path| OpenOptions::new().create(true).append(true).open(path).ok())
    else {
        return;
    };
    let _ = file.write_all(journal.early.concat().as_bytes());
    journal.early.clear();
    journal.file = Some(file);
}

pub fn write(args: std::fmt::Arguments) {
    // Как у Chromium: `MMDD/HHMMSS.mmm`, местное время.
    let line = format!("[pilot:{}] {args}\n", stamp());
    eprint!("{line}");
    let Ok(mut journal) = FILE.lock() else {
        return;
    };
    let journal = &mut *journal;
    match &mut journal.file {
        Some(file) => {
            let _ = file.write_all(line.as_bytes());
        }
        None if journal.path.is_some() && journal.early.len() < 1000 => journal.early.push(line),
        None => {}
    }
}

#[cfg(target_os = "windows")]
fn stamp() -> String {
    let mut time = unsafe { std::mem::zeroed::<windows_sys::Win32::Foundation::SYSTEMTIME>() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time) };
    format!(
        "{:02}{:02}/{:02}{:02}{:02}.{:03}",
        time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond, time.wMilliseconds
    )
}

#[cfg(not(target_os = "windows"))]
fn stamp() -> String {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let day = since.as_secs() % 86400;
    format!("UTC/{:02}{:02}{:02}.{:03}", day / 3600, day / 60 % 60, day % 60, since.subsec_millis())
}
