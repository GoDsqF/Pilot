//! Загрузки: куда сохранять, список (`downloads.json` в профиле) и его вид в панели.

use super::i18n::Text;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Сколько загрузок помнить в списке.
const KEEP: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Active,
    Done,
    Canceled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Download {
    /// Номер у Chromium: живёт до перезапуска.
    #[serde(skip)]
    pub id: u32,
    pub url: String,
    pub path: PathBuf,
    #[serde(default)]
    pub received: i64,
    /// -1 — размер неизвестен.
    #[serde(default)]
    pub total: i64,
    /// Байт в секунду.
    #[serde(skip)]
    pub speed: i64,
    pub state: State,
    /// Начало, секунды Unix.
    #[serde(default)]
    pub at: u64,
    /// Из инкогнито: в списке до выхода из него, на диск не пишется (файл остаётся).
    #[serde(skip)]
    pub private: bool,
}

impl Download {
    pub fn name(&self) -> String {
        self.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| self.url.clone())
    }

    /// «3,2 из 10 МБ · 1,2 МБ/с», «Готово · 10 МБ», «Отменена».
    pub fn status(&self) -> String {
        match self.state {
            State::Active if self.total > 0 => {
                let speed = if self.speed > 0 { trf!(" · {}/с", " · {}/s", size(self.speed)) } else { String::new() };
                trf!("{} из {}{speed}", "{} of {}{speed}", size(self.received), size(self.total))
            }
            State::Active => size(self.received),
            State::Done => trf!("Готово · {}", "Done · {}", size(self.received.max(self.total))),
            State::Canceled => tr!("Отменена", "Canceled").to_owned(),
            State::Failed => tr!("Не загрузилось", "Download failed").to_owned(),
        }
    }

    /// Доля для полосы, `None` — размер неизвестен.
    pub fn progress(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.received as f32 / self.total as f32).clamp(0.0, 1.0))
    }
}

pub fn size(bytes: i64) -> String {
    const UNITS: [Text; 4] = [Text::new("Б", "B"), Text::new("КБ", "KB"), Text::new("МБ", "MB"), Text::new("ГБ", "GB")];
    let mut value = bytes.max(0) as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let text = if unit == 0 || value >= 100.0 { format!("{value:.0}") } else { if super::i18n::english() { format!("{value:.1}") } else { format!("{value:.1}").replace('.', ",") } };
    format!("{text} {}", UNITS[unit].get())
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct List {
    /// Новые первыми.
    #[serde(default)]
    pub items: Vec<Download>,
}

impl List {
    /// Новость от Chromium: новая загрузка встаёт первой, известная — обновляется.
    /// A canceled download arrives without a path (Chromium deleted the file): keep the earlier path and size.
    pub fn update(&mut self, download: Download) {
        match self.items.iter_mut().find(|item| item.id == download.id && download.id != 0) {
            Some(item) if download.path.as_os_str().is_empty() => {
                *item = Download { at: item.at, path: std::mem::take(&mut item.path), received: item.received, total: item.total, ..download }
            }
            Some(item) => *item = Download { at: item.at, ..download },
            None if download.path.as_os_str().is_empty() => {}
            None => {
                self.items.insert(0, download);
                self.items.truncate(KEEP);
            }
        }
    }

    /// Убрать из списка законченные (файлы остаются на диске).
    pub fn clear_finished(&mut self) {
        self.items.retain(|item| item.state == State::Active);
    }

    /// Прежнее состояние загрузки с этим номером (этого запуска).
    pub fn state_of(&self, id: u32) -> Option<State> {
        self.items.iter().find(|item| item.id == id && id != 0).map(|item| item.state)
    }

    pub fn active(&self) -> impl Iterator<Item = &Download> {
        self.items.iter().filter(|item| item.state == State::Active)
    }

    /// Что пишется на диск: без загрузок инкогнито.
    pub fn saved(&self) -> Self {
        Self { items: self.items.iter().filter(|item| !item.private).cloned().collect() }
    }

    /// Инкогнито кончилось: его загрузки — из списка.
    pub fn forget_private(&mut self) {
        self.items.retain(|item| !item.private);
    }

    /// После перезапуска незаконченные — прерваны: Chromium их не продолжит.
    pub fn after_restart(&mut self) {
        for item in &mut self.items {
            if item.state == State::Active {
                item.state = State::Failed;
            }
        }
    }
}

/// Папка загрузок из настроек (пусто — системная «Загрузки»): её читает поток CEF.
fn folder() -> &'static Mutex<PathBuf> {
    static FOLDER: OnceLock<Mutex<PathBuf>> = OnceLock::new();
    FOLDER.get_or_init(Default::default)
}

pub fn set_folder(path: &Path) {
    *folder().lock().unwrap() = path.to_owned();
}

pub fn current_folder() -> PathBuf {
    resolve_folder(folder().lock().unwrap().clone())
}

pub fn resolve_folder(chosen: PathBuf) -> PathBuf {
    if chosen.as_os_str().is_empty() { super::platform::downloads_dir() } else { chosen }
}

/// Свободное имя в папке: `файл.zip`, `файл (1).zip`, … Имя от сайта — только последняя часть,
/// без разделителей и запрещённых в Windows знаков.
pub fn target(dir: &Path, suggested: &str) -> PathBuf {
    let clean: String = suggested
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    let clean = if clean.is_empty() { "download" } else { clean };
    let path = dir.join(clean);
    if !path.exists() {
        return path;
    }
    let (stem, extension) = match clean.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (clean, String::new()),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){extension}")))
        .find(|path| !path.exists())
        .unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        crate::shared::i18n::apply(crate::shared::i18n::Language::Russian);
        assert_eq!(size(512), "512 Б");
        assert_eq!(size(1536), "1,5 КБ");
        assert_eq!(size(10 * 1024 * 1024), "10,0 МБ");
        assert_eq!(size(300 * 1024 * 1024), "300 МБ");
    }

    #[test]
    fn free_names() {
        let dir = std::env::temp_dir().join(format!("pilot-test-downloads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(target(&dir, "a.zip"), dir.join("a.zip"));
        std::fs::write(dir.join("a.zip"), b"").unwrap();
        assert_eq!(target(&dir, "a.zip"), dir.join("a (1).zip"));
        assert_eq!(target(&dir, "../../evil.exe"), dir.join("evil.exe"));
        assert_eq!(target(&dir, "C:\\x\\b?.txt"), dir.join("b_.txt"));
        assert_eq!(target(&dir, ".."), dir.join("download"));
        std::fs::write(dir.join("README"), b"").unwrap();
        assert_eq!(target(&dir, "README"), dir.join("README (1)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_updates_in_place() {
        let item = |id, state, received| Download {
            id,
            url: "https://a.io/f.zip".into(),
            path: "f.zip".into(),
            received,
            total: 100,
            speed: 0,
            state,
            at: 7,
            private: false,
        };
        let mut list = List::default();
        list.update(item(1, State::Active, 0));
        list.update(item(2, State::Active, 0));
        list.update(Download { at: 99, ..item(1, State::Done, 100) });
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.items[1].state, State::Done);
        assert_eq!(list.items[1].at, 7, "start time kept");
        list.update(item(2, State::Active, 40));
        list.update(Download { path: PathBuf::new(), total: -1, ..item(2, State::Canceled, 0) });
        assert_eq!(list.items[0].state, State::Canceled, "canceled without a path still updates");
        assert_eq!(list.items[0].path, PathBuf::from("f.zip"));
        assert_eq!((list.items[0].received, list.items[0].total), (40, 100), "size kept");
        list.update(Download { path: PathBuf::new(), ..item(3, State::Canceled, 0) });
        assert_eq!(list.items.len(), 2, "unknown download without a path is ignored");
        list.update(item(2, State::Active, 0));
        list.after_restart();
        assert_eq!(list.items[0].state, State::Failed);
        list.clear_finished();
        assert!(list.items.is_empty());
    }
}
