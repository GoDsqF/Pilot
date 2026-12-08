//! Сессия: вкладки между запусками, файл `session.json` в папке профиля.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::marker::PhantomData;
use std::path::PathBuf;

const VERSION: u32 = 1;

/// Закреплённая вкладка при выгрузке возвращается на этот адрес.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub url: String,
    pub title: String,
    /// Избранное — плиткой над закреплёнными (как в Arc), а не строкой.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// Избранная начинает новый ряд плиток (`engine::favorite_rows`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub row: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pin: Option<Pin>,
    /// Когда была активной в последний раз, по часам `Session::clock` (`tidy`).
    #[serde(default)]
    pub used: u64,
    /// Номер пространства в `Session::spaces`; у избранного не важен (оно общее).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub space: usize,
    /// Разделение (split view): номер группы; вкладки одной группы стоят в окне рядом.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<u32>,
    /// Доля ширины панели в разделении.
    #[serde(default, skip_serializing_if = "is_zero_share")]
    pub split_size: f32,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn is_zero_share(value: &f32) -> bool {
    *value == 0.0
}

/// Пространство, как в Arc: свои закреплённые и обычные вкладки, избранное — общее.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSpace {
    /// Stable Chromium profile ID; older sessions only stored the list position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    pub name: String,
    /// Номер цвета (`ui::SPACE_COLORS`), 0 — без цвета.
    #[serde(default)]
    pub color: u8,
    /// Website clock offset in minutes; zero uses the system clock.
    #[serde(default, skip_serializing_if = "is_zero_clock_offset")]
    pub site_time_offset_minutes: i32,
    /// Активная вкладка пространства — номер в `Session::tabs`.
    #[serde(default)]
    pub active: Option<usize>,
}

fn is_zero_clock_offset(value: &i32) -> bool {
    *value == 0
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
    #[serde(default)]
    pub active: Option<usize>,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    #[serde(default)]
    pub sidebar_width: Option<f32>,
    /// Секунды, пока Pilot открыт и компьютер не спит (`tidy::Clock`).
    #[serde(default)]
    pub clock: u64,
    /// Сайт → когда на нём были в последний раз, по тем же часам.
    #[serde(default)]
    pub sites: HashMap<String, u64>,
    /// Пусто — одно пространство по умолчанию (сессии до пространств).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spaces: Vec<SavedSpace>,
    /// Текущее пространство, номер в `spaces`; `active` — вкладка в нём.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub space: usize,
    /// IDs of deleted profiles must not be reused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_space: Option<u32>,
}

impl Session {
    /// Older sessions used positions as IDs; repair duplicates before using profile paths.
    pub fn space_ids(&self) -> (Vec<u32>, u32) {
        let mut used = HashSet::new();
        let ids: Vec<_> = self.spaces.iter().enumerate().map(|(index, space)| {
            let id = space.id.unwrap_or(index as u32);
            used.insert(id).then_some(id)
        }).collect();
        let mut next = self.next_space.unwrap_or(1).max(used.iter().max().copied().unwrap_or(0) + 1);
        let ids = ids.into_iter().map(|id| id.unwrap_or_else(|| {
            let id = next;
            next += 1;
            id
        })).collect();
        (ids, next)
    }

    pub fn new(tabs: Vec<SavedTab>, active: Option<usize>) -> Self {
        Self {
            version: VERSION,
            tabs,
            active,
            sidebar_collapsed: false,
            sidebar_width: None,
            clock: 0,
            sites: HashMap::new(),
            spaces: Vec::new(),
            space: 0,
            next_space: None,
        }
    }
}

/// JSON-файл в профиле: сессия, архив, настройки.
pub struct Store<T = Session> {
    path: PathBuf,
    saved: String,
    kind: PhantomData<T>,
}

impl<T: Serialize + DeserializeOwned + Default> Store<T> {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            saved: String::new(),
            kind: PhantomData,
        }
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    /// Чтение до запуска Chromium: второй экземпляр не меняет файлы профиля.
    pub fn read(&self) -> T {
        fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| Self::decode(&text).ok())
            .unwrap_or_default()
    }

    fn decode(text: &str) -> serde_json::Result<T> {
        // BOM оставляют Блокнот и PowerShell 5: файл правили руками, он не битый.
        serde_json::from_str(text.trim_start_matches('\u{feff}'))
    }

    /// Битый файл не теряем молча: откладываем в `.bad` и начинаем с пустого.
    pub fn load(&mut self) -> T {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return T::default();
        };
        match Self::decode(&text) {
            Ok(value) => {
                self.saved = text;
                value
            }
            Err(_) => {
                let _ = fs::rename(&self.path, self.path.with_extension("json.bad"));
                T::default()
            }
        }
    }

    /// Пишет, только если содержимое изменилось. Через временный файл: сбой не оставит половину.
    pub fn save(&mut self, value: &T) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
        if text == self.saved {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = self.path.with_extension("json.tmp");
        fs::write(&temp, &text)?;
        fs::rename(&temp, &self.path)?;
        self.saved = text;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("pilot-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::new(dir.join("session.json"))
    }

    #[test]
    fn round_trip() {
        let session = Session::new(
            vec![
                SavedTab {
                    url: "https://a.io/".into(),
                    title: "A \"quoted\"\n".into(),
                    pin: Some(Pin { url: "https://a.io/".into(), title: "A".into(), favorite: false, row: false }),
                    used: 7,
                    space: 0,
                    split: Some(0),
                    split_size: 0.25,
                },
                SavedTab { url: "https://b.io/".into(), title: String::new(), pin: None, used: 0, space: 1, split: Some(0), split_size: 0.75 },
            ],
            Some(1),
        );
        let session = Session {
            spaces: vec![
                SavedSpace { id: Some(0), name: "Работа".into(), color: 0, site_time_offset_minutes: 0, active: Some(0) },
                SavedSpace { id: Some(4), name: "Дом".into(), color: 3, site_time_offset_minutes: -90, active: Some(1) },
            ],
            space: 1,
            next_space: Some(5),
            ..session
        };
        let mut store = temp_store("round");
        store.save(&session).unwrap();
        assert_eq!(temp_store_at(&store).load(), session);
    }

    fn temp_store_at(store: &Store) -> Store {
        Store::new(store.path.clone())
    }

    #[test]
    fn broken_file_is_set_aside() {
        let mut store = temp_store("broken");
        fs::create_dir_all(store.path.parent().unwrap()).unwrap();
        fs::write(&store.path, "{ not json").unwrap();
        assert_eq!(store.load(), Session::default());
        assert!(store.path.with_extension("json.bad").exists());
    }

    #[test]
    fn missing_fields_default() {
        let session: Session = serde_json::from_str(r#"{"tabs":[{"url":"https://a.io/"}]}"#).unwrap();
        assert_eq!(session.tabs[0].pin, None);
        assert_eq!(session.tabs[0].split, None);
        assert_eq!(session.active, None);
        // Без разделений файл сессии прежний.
        let text = serde_json::to_string(&session.tabs[0]).unwrap();
        assert!(!text.contains("split"), "{text}");
    }
}
