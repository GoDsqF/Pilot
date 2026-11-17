//! Умная очистка: давно не открытые вкладки уходят в архив (`archive.json` в профиле).
//! Время считается, только пока Pilot открыт и компьютер не спит (`Clock`): после выходных
//! вкладки не пропадают разом. Вкладки одного сайта живут вместе — если были на любой из них
//! или на этом сайте в другой вкладке, не уходит ни одна.

use super::i18n::Text;
use super::engine::{TabId, TabInfo};
use super::history;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const HOUR: u64 = 60 * 60;

/// Час очистки в секундах; `PILOT_TIDY_HOUR=<секунд>` — быстрее, для проверки.
pub fn hour() -> u64 {
    static HOUR_SECONDS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *HOUR_SECONDS.get_or_init(|| {
        std::env::var("PILOT_TIDY_HOUR").ok().and_then(|value| value.parse().ok()).filter(|&value| value > 0).unwrap_or(HOUR)
    })
}

/// Как часто проверять вкладки: при ускоренном часе — чаще.
pub fn tick() -> Duration {
    if hour() < HOUR { Duration::from_secs(1) } else { TICK }
}
/// Варианты срока в часах; 0 — не убирать.
pub const CHOICES: [(u32, Text); 5] = [
    (12, Text::new("12 часов", "12 hours")),
    (24, Text::new("1 день", "1 day")),
    (72, Text::new("3 дня", "3 days")),
    (168, Text::new("7 дней", "7 days")),
    (0, Text::new("Никогда", "Never")),
];
pub const DEFAULT_HOURS: u32 = 12;
const TICK: Duration = Duration::from_secs(30);
pub const FIRST_TICK: Duration = Duration::from_secs(3);
/// Больший промежуток между проверками — сон компьютера: засчитываем не больше этого.
const MAX_STEP: Duration = Duration::from_secs(90);
/// Сколько держим вкладку в архиве и сколько их там самое большее.
const KEEP_ARCHIVED: u64 = 30 * 24 * HOUR;
const MAX_ARCHIVED: usize = 500;

/// Часы использования: секунды, пока Pilot открыт и компьютер не спит.
pub struct Clock {
    total: u64,
    last: Instant,
    carry: Duration,
}

impl Clock {
    pub fn new(total: u64) -> Self {
        Self { total, last: Instant::now(), carry: Duration::ZERO }
    }

    pub fn now(&mut self) -> u64 {
        let now = Instant::now();
        self.carry += now.saturating_duration_since(self.last).min(MAX_STEP);
        self.last = now;
        self.total += self.carry.as_secs();
        self.carry = Duration::from_nanos(u64::from(self.carry.subsec_nanos()));
        self.total
    }
}

/// Сайт для очистки — регистрируемый домен: `mail.google.com` и `docs.google.com` — один сайт,
/// `a.github.io` и `b.github.io` — разные (список публичных суффиксов).
/// Адрес-IP — сайт целиком (`127.0.0.1`, не «0.1»).
pub fn site(url: &str) -> &str {
    let host = hostname(url);
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    psl::domain_str(host).unwrap_or(host)
}

/// Хост адреса без пользователя и порта.
pub fn hostname(url: &str) -> &str {
    let authority = history::host(url);
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    match host.strip_prefix('[') {
        Some(ipv6) => ipv6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    }
}

/// Вкладки, которые пора убрать: не закреплены, не `keep` (активная, со звуком, с камерой) и ни
/// на них, ни на их сайте не были `after` секунд.
pub fn stale(tabs: &[TabInfo], sites: &HashMap<String, u64>, now: u64, after: u64, keep: impl Fn(TabId) -> bool) -> Vec<TabId> {
    let mut last: HashMap<&str, u64> = HashMap::new();
    for tab in tabs {
        let site = site(&tab.page.url);
        let seen = sites.get(site).copied().unwrap_or(0).max(tab.used);
        let entry = last.entry(site).or_insert(0);
        *entry = (*entry).max(seen);
    }
    tabs.iter()
        .filter(|tab| !tab.pinned && !keep(tab.id))
        .filter(|tab| now.saturating_sub(last[site(&tab.page.url)]) >= after)
        .map(|tab| tab.id)
        .collect()
}

/// Сайты, на которых давно не были, ни от чего уже не защищают.
pub fn prune_sites(sites: &mut HashMap<String, u64>, now: u64) {
    let longest = CHOICES.iter().map(|(hours, _)| u64::from(*hours) * HOUR).max().unwrap_or(0);
    sites.retain(|_, used| now.saturating_sub(*used) < longest);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Archived {
    pub url: String,
    #[serde(default)]
    pub title: String,
    /// Когда убрана, секунды Unix.
    pub at: u64,
}

/// Убранные вкладки, новые первыми.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Archive {
    #[serde(default)]
    pub tabs: Vec<Archived>,
}

impl Archive {
    pub fn add(&mut self, url: &str, title: &str, at: u64) {
        self.forget(url);
        self.tabs.insert(0, Archived { url: url.to_owned(), title: title.to_owned(), at });
        self.tabs.truncate(MAX_ARCHIVED);
    }

    /// Адрес снова открыт — из архива он уходит.
    pub fn forget(&mut self, url: &str) -> bool {
        let before = self.tabs.len();
        self.tabs.retain(|tab| tab.url != url);
        self.tabs.len() != before
    }

    pub fn contains(&self, url: &str) -> bool {
        self.tabs.iter().any(|tab| tab.url == url)
    }

    pub fn prune(&mut self, now: u64) {
        self.tabs.retain(|tab| now.saturating_sub(tab.at) < KEEP_ARCHIVED);
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// «5 мин назад», «3 ч назад», «вчера», «4 дн назад».
pub fn ago(at: u64, now: u64) -> String {
    let seconds = now.saturating_sub(at);
    match seconds {
        0..60 => tr!("только что", "just now").to_owned(),
        60..3600 => trf!("{} мин назад", "{} min ago", seconds / 60),
        3600..86400 => trf!("{} ч назад", "{} h ago", seconds / 3600),
        86400..172800 => tr!("вчера", "yesterday").to_owned(),
        _ => trf!("{} дн назад", "{} days ago", seconds / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::engine::PageState;

    fn tab(id: TabId, url: &str, used: u64, pinned: bool) -> TabInfo {
        TabInfo {
            id,
            page: PageState { url: url.to_owned(), ..Default::default() },
            pinned,
            favorite: false,
            row_start: false,
            away: false,
            sound: false,
            sleeping: true,
            used,
            private: false,
            space: 0,
        }
    }

    #[test]
    fn sites_are_registrable_domains() {
        assert_eq!(site("https://mail.google.com/x"), "google.com");
        assert_eq!(site("https://www.bbc.co.uk/news"), "bbc.co.uk");
        assert_eq!(site("https://a.github.io/"), "a.github.io");
        assert_eq!(site("http://user@localhost:8080/"), "localhost");
        assert_eq!(site("http://[::1]:80/"), "::1");
        assert_eq!(site(""), "");
    }

    #[test]
    fn same_site_keeps_old_tabs() {
        let tabs = [
            tab(1, "https://old.io/", 0, false),
            tab(2, "https://docs.google.com/a", 0, false),
            tab(3, "https://mail.google.com/", 100, false),
            tab(4, "https://pinned.io/", 0, true),
            tab(5, "https://kept.io/", 0, false),
            tab(6, "https://visited.io/a", 0, false),
        ];
        let sites = HashMap::from([("visited.io".to_owned(), 95)]);
        let mut gone = stale(&tabs, &sites, 100, 10, |id| id == 5);
        gone.sort();
        assert_eq!(gone, [1]);
        assert!(stale(&tabs, &sites, 200, 10, |_| false).contains(&3));
    }

    #[test]
    fn clock_skips_long_gaps() {
        let mut clock = Clock::new(1000);
        clock.last -= Duration::from_secs(3 * 3600);
        assert_eq!(clock.now(), 1000 + MAX_STEP.as_secs());
    }

    #[test]
    fn archive_dedups_and_forgets() {
        let mut archive = Archive::default();
        archive.add("https://a.io/", "A", 1);
        archive.add("https://b.io/", "B", 2);
        archive.add("https://a.io/", "A2", 3);
        assert_eq!(archive.tabs.iter().map(|tab| tab.title.as_str()).collect::<Vec<_>>(), ["A2", "B"]);
        assert!(archive.forget("https://b.io/"));
        assert!(!archive.contains("https://b.io/"));
        archive.prune(3 + KEEP_ARCHIVED);
        assert!(archive.tabs.is_empty());
    }
}
