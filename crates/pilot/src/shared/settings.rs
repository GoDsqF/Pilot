//! Настройки пользователя: `settings.json` в профиле. Каждая что-то меняет в браузере.

use super::tidy;
use serde::{Deserialize, Serialize};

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
}

impl Default for Settings {
    fn default() -> Self {
        Self { tidy_hours: tidy::DEFAULT_HOURS, adblock: true, adblock_off: Vec::new() }
    }
}

fn default_tidy_hours() -> u32 {
    tidy::DEFAULT_HOURS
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
        assert_eq!(settings, Settings { tidy_hours: 168, ..Settings::default() });
    }
}
