//! Настройки пользователя: `settings.json` в профиле. Каждая что-то меняет в браузере.

use super::i18n::{Language, Text};
use super::permissions::Decisions;
use super::{keys, tidy};
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Через сколько часов использования убирать вкладки в архив; 0 — не убирать.
    #[serde(default = "default_tidy_hours")]
    pub tidy_hours: u32,
    /// Встроенный блокировщик рекламы и трекеров (`shield`).
    #[serde(default = "yes")]
    pub adblock: bool,
    /// Сайты (`tidy::site`), где блокировщик выключен.
    #[serde(default)]
    pub adblock_off: Vec<String>,
    #[serde(default)]
    pub search: Search,
    /// При запуске — вкладки прошлого раза; иначе только закреплённые, остальные — в архив.
    #[serde(default = "yes")]
    pub restore_tabs: bool,
    /// Светлая или тёмная тема для сайтов (`prefers-color-scheme`).
    #[serde(default)]
    pub site_theme: Theme,
    /// Масштаб страниц по умолчанию, проценты.
    #[serde(default = "default_zoom")]
    pub zoom: u32,
    #[serde(default = "yes")]
    pub block_third_party_cookies: bool,
    #[serde(default)]
    pub do_not_track: bool,
    /// Не отдавать сайтам адрес компьютера через WebRTC.
    #[serde(default = "yes")]
    pub hide_ip: bool,
    /// Папка загрузок; пусто — системная «Загрузки».
    #[serde(default)]
    pub download_folder: String,
    /// Решения о разрешениях по сайтам (`permissions`).
    #[serde(default)]
    pub site_permissions: Decisions,
    /// Предлагать сохранить пароль после входа (`passwords`).
    #[serde(default = "yes")]
    pub save_passwords: bool,
    /// Скачивать новые версии Pilot сами (`update`).
    #[serde(default = "yes")]
    pub auto_update: bool,
    #[serde(default)]
    pub beta_updates: bool,
    /// Язык интерфейса (`i18n`). В файле прежних версий его нет: там интерфейс был русским.
    #[serde(default = "russian")]
    pub language: Language,
    /// Горячие клавиши, изменённые пользователем (`keys::Overrides`); остальные — по умолчанию.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shortcuts: keys::Overrides,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tidy_hours: tidy::DEFAULT_HOURS,
            adblock: true,
            adblock_off: Vec::new(),
            search: Search::default(),
            restore_tabs: true,
            site_theme: Theme::default(),
            zoom: 100,
            block_third_party_cookies: true,
            do_not_track: false,
            hide_ip: true,
            download_folder: String::new(),
            site_permissions: Decisions::new(),
            save_passwords: true,
            auto_update: true,
            beta_updates: false,
            language: Language::System,
            shortcuts: keys::Overrides::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Search {
    #[default]
    DuckDuckGo,
    Google,
    Yandex,
    Bing,
    Brave,
}

impl Search {
    pub const ALL: [Search; 5] = [Search::DuckDuckGo, Search::Google, Search::Yandex, Search::Bing, Search::Brave];

    pub fn name(self) -> &'static str {
        match self {
            Search::DuckDuckGo => "DuckDuckGo",
            Search::Google => "Google",
            Search::Yandex => tr!("Яндекс", "Yandex"),
            Search::Bing => "Bing",
            Search::Brave => "Brave Search",
        }
    }

    /// Адрес поиска: запрос дописывается в конец.
    pub fn query_url(self) -> &'static str {
        match self {
            Search::DuckDuckGo => "https://duckduckgo.com/?q=",
            Search::Google => "https://www.google.com/search?q=",
            Search::Yandex => "https://yandex.ru/search/?text=",
            Search::Bing => "https://www.bing.com/search?q=",
            Search::Brave => "https://search.brave.com/search?q=",
        }
    }

    pub fn home_url(self) -> &'static str {
        match self {
            Search::DuckDuckGo => "https://duckduckgo.com/",
            Search::Google => "https://www.google.com/",
            Search::Yandex => "https://ya.ru/",
            Search::Bing => "https://www.bing.com/",
            Search::Brave => "https://search.brave.com/",
        }
    }
}

/// Поисковик для адресной строки: читается отовсюду, где ввод превращается в адрес.
static SEARCH: AtomicU8 = AtomicU8::new(0);

pub fn set_search(search: Search) {
    SEARCH.store(Search::ALL.iter().position(|&s| s == search).unwrap_or(0) as u8, Ordering::Relaxed);
}

pub fn search() -> Search {
    Search::ALL.get(usize::from(SEARCH.load(Ordering::Relaxed))).copied().unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [(Theme, Text); 3] = [
        (Theme::System, Text::new("Как в системе", "Same as system")),
        (Theme::Light, Text::new("Светлая", "Light")),
        (Theme::Dark, Text::new("Тёмная", "Dark")),
    ];
}

pub const ZOOMS: [u32; 8] = [67, 75, 80, 90, 100, 110, 125, 150];

/// Уровень масштаба Chromium: 1,2 в степени уровня — множитель.
pub fn zoom_level(percent: u32) -> f64 {
    (f64::from(percent.max(25)) / 100.0).ln() / 1.2f64.ln()
}

fn default_tidy_hours() -> u32 {
    tidy::DEFAULT_HOURS
}

fn default_zoom() -> u32 {
    100
}

fn russian() -> Language {
    Language::Russian
}

fn yes() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_file_gets_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"tidy_hours": 168}"#).unwrap();
        assert_eq!(settings, Settings { tidy_hours: 168, language: Language::Russian, ..Settings::default() });
    }

    #[test]
    fn search_round_trip() {
        let settings: Settings = serde_json::from_str(r#"{"search": "yandex", "site_theme": "dark"}"#).unwrap();
        assert_eq!(settings.search, Search::Yandex);
        assert_eq!(settings.site_theme, Theme::Dark);
        // Глобальный `SEARCH` не трогаем: тесты адресной строки идут параллельно.
    }

    #[test]
    fn zoom_levels() {
        assert_eq!(zoom_level(100), 0.0);
        assert!((zoom_level(120) - 1.0).abs() < 1e-9);
        assert!(zoom_level(90) < 0.0);
    }
}
