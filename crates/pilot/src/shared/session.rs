//! Сессия: вкладки между запусками, файл `session.json` в папке профиля.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

const VERSION: u32 = 1;

/// Закреплённая вкладка при выгрузке возвращается на этот адрес.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pin: Option<Pin>,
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
}

impl Session {
    pub fn new(tabs: Vec<SavedTab>, active: Option<usize>) -> Self {
        Self {
            version: VERSION,
            tabs,
            active,
            sidebar_collapsed: false,
            sidebar_width: None,
        }
    }
}

pub struct Store {
    path: PathBuf,
    saved: String,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            saved: String::new(),
        }
    }

    /// Битый файл не теряем молча: откладываем в `.bad` и начинаем с пустой сессии.
    pub fn load(&mut self) -> Session {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return Session::default();
        };
        // BOM оставляют Блокнот и PowerShell 5: файл правили руками, он не битый.
        match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
            Ok(session) => {
                self.saved = text;
                session
            }
            Err(_) => {
                let _ = fs::rename(&self.path, self.path.with_extension("json.bad"));
                Session::default()
            }
        }
    }

    /// Пишет, только если сессия изменилась. Через временный файл: сбой не оставит половину.
    pub fn save(&mut self, session: &Session) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(session).map_err(std::io::Error::other)?;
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
                    pin: Some(Pin { url: "https://a.io/".into(), title: "A".into() }),
                },
                SavedTab { url: "https://b.io/".into(), title: String::new(), pin: None },
            ],
            Some(1),
        );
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
        assert_eq!(session.active, None);
    }
}
