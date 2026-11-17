//! Язык интерфейса: русский или английский. Выбор в настройках (`Settings::language`), по
//! умолчанию — как в Windows: русский интерфейс системы — русский, иначе английский.
//!
//! Строки пишутся парой прямо на месте: `tr!("Закрыть", "Close")`, с форматом —
//! `trf!("Вкладок: {n}", "Tabs: {n}")`. Для констант — `Text`.

macro_rules! tr {
    ($ru:literal, $en:literal $(,)?) => {
        if $crate::shared::i18n::english() { $en } else { $ru }
    };
}

macro_rules! trf {
    ($ru:literal, $en:literal $(, $($arg:tt)*)?) => {
        if $crate::shared::i18n::english() { format!($en $(, $($arg)*)?) } else { format!($ru $(, $($arg)*)?) }
    };
}

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    Russian,
    English,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::System, Language::Russian, Language::English];

    /// Названия языков — каждое на своём языке, чтобы его нашёл тот, кто не читает текущий.
    pub fn label(self) -> &'static str {
        match self {
            Language::System => tr!("Как в Windows", "Same as Windows"),
            Language::Russian => "Русский",
            Language::English => "English",
        }
    }
}

const UNSET: u8 = 0;
const RUSSIAN: u8 = 1;
const ENGLISH: u8 = 2;
static CURRENT: AtomicU8 = AtomicU8::new(UNSET);

pub fn apply(language: Language) {
    let english = match language {
        Language::Russian => false,
        Language::English => true,
        Language::System => !super::platform::system_language_is_russian(),
    };
    CURRENT.store(if english { ENGLISH } else { RUSSIAN }, Ordering::Relaxed);
}

/// До загрузки настроек (регистрация в Windows, ранние ошибки) — язык системы.
pub fn english() -> bool {
    match CURRENT.load(Ordering::Relaxed) {
        UNSET => {
            apply(Language::System);
            CURRENT.load(Ordering::Relaxed) == ENGLISH
        }
        current => current == ENGLISH,
    }
}

/// Пара строк для констант и таблиц.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub ru: &'static str,
    pub en: &'static str,
}

impl Text {
    pub const fn new(ru: &'static str, en: &'static str) -> Self {
        Text { ru, en }
    }

    pub fn get(self) -> &'static str {
        if english() { self.en } else { self.ru }
    }

    /// Совпадает с этой строкой на любом из языков (например, имя, сохранённое при другом языке).
    pub fn is(self, text: &str) -> bool {
        text == self.ru || text == self.en
    }
}

