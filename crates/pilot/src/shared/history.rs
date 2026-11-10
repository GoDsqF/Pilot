//! История посещений: `history.json` в профиле. Своя, а не Chromium: её ищет панель новой вкладки.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Сверх этого забываются давно не открытые адреса.
const MAX_ENTRIES: usize = 10_000;
const DAY: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub visits: u32,
    /// Последнее посещение, секунды Unix.
    #[serde(default)]
    pub last: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    entries: Vec<Entry>,
}

#[derive(Default)]
pub struct History {
    path: PathBuf,
    entries: Vec<Entry>,
    /// Для поиска, по записи на адрес: заголовок и адрес строчными через `\n`. Поиск идёт на
    /// каждом кадре панели новой вкладки; приводить регистр 10 000 записей на кадр — 5 мс.
    lower: Vec<String>,
    index: HashMap<String, usize>,
    dirty: bool,
}

fn lower(entry: &Entry) -> String {
    let mut text = entry.title.to_lowercase();
    text.push('\n');
    text.push_str(&entry.url.to_lowercase());
    text
}

impl History {
    /// Битый файл откладываем в `.bad`, как сессию.
    pub fn load(path: PathBuf) -> Self {
        let file = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<File>(text.trim_start_matches('\u{feff}')).unwrap_or_else(|_| {
                let _ = fs::rename(&path, path.with_extension("json.bad"));
                File::default()
            }),
            Err(_) => File::default(),
        };
        let mut history = Self { path, ..Default::default() };
        for entry in file.entries {
            if !history.index.contains_key(&entry.url) {
                history.index.insert(entry.url.clone(), history.entries.len());
                history.lower.push(lower(&entry));
                history.entries.push(entry);
            }
        }
        history
    }

    pub fn visit(&mut self, url: &str) {
        self.visit_at(url, now());
    }

    fn visit_at(&mut self, url: &str, at: u64) {
        match self.index.get(url) {
            Some(&index) => {
                let entry = &mut self.entries[index];
                entry.visits = entry.visits.saturating_add(1);
                entry.last = at;
            }
            None => {
                self.index.insert(url.to_owned(), self.entries.len());
                let entry = Entry { url: url.to_owned(), title: String::new(), visits: 1, last: at };
                self.lower.push(lower(&entry));
                self.entries.push(entry);
            }
        }
        self.dirty = true;
    }

    pub fn retitle(&mut self, url: &str, title: &str) {
        if let Some(&index) = self.index.get(url) {
            let entry = &mut self.entries[index];
            if entry.title != title {
                entry.title = title.to_owned();
                self.lower[index] = lower(entry);
                self.dirty = true;
            }
        }
    }

    /// Все слова запроса — в заголовке или адресе. Сначала адреса, где сайт начинается
    /// с запроса, затем по частоте и давности посещений.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&Entry> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let now = now();
        let mut hits: Vec<(bool, f64, &Entry)> = self
            .entries
            .iter()
            .zip(&self.lower)
            .filter_map(|(entry, lower)| {
                // Слово запроса без пробельных символов: через `\n` между заголовком и адресом не совпадёт.
                if !words.iter().all(|word| lower.contains(word.as_str())) {
                    return None;
                }
                let url = lower.rsplit_once('\n').map_or(lower.as_str(), |(_, url)| url);
                let host = host(url);
                let prefix = host.starts_with(&words[0]) || host.strip_prefix("www.").is_some_and(|host| host.starts_with(&words[0]));
                Some((prefix, frecency(entry, now), entry))
            })
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
        hits.into_iter().take(limit).map(|(_, _, entry)| entry).collect()
    }

    /// Всё забыть (настройки → «Очистить историю»).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.lower.clear();
        self.index.clear();
        self.dirty = true;
    }

    /// Сайты из истории без повторов: чьи данные стирать при очистке.
    pub fn hosts(&self) -> Vec<&str> {
        let mut hosts: Vec<&str> = self.entries.iter().map(|entry| host(&entry.url)).filter(|host| !host.is_empty()).collect();
        hosts.sort_unstable();
        hosts.dedup();
        hosts
    }

    /// Пишет, только если что-то изменилось. Ошибки записи молча: история — удобство.
    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        if self.entries.len() > MAX_ENTRIES {
            let now = now();
            self.entries.sort_by(|a, b| frecency(b, now).total_cmp(&frecency(a, now)));
            self.entries.truncate(MAX_ENTRIES);
            self.lower = self.entries.iter().map(lower).collect();
            self.index = self.entries.iter().enumerate().map(|(index, entry)| (entry.url.clone(), index)).collect();
        }
        let file = File { entries: self.entries.clone() };
        let Ok(text) = serde_json::to_string(&file) else {
            return;
        };
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let temp = self.path.with_extension("json.tmp");
        if fs::write(&temp, text).is_ok() {
            let _ = fs::rename(&temp, &self.path);
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Посещения, убывающие вдвое за месяц.
fn frecency(entry: &Entry, now: u64) -> f64 {
    let age_days = now.saturating_sub(entry.last) as f64 / DAY as f64;
    f64::from(entry.visits.max(1)) * 0.5f64.powf(age_days / 30.0)
}

pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pilot-test-history-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("history.json")
    }

    #[test]
    fn records_and_finds() {
        let mut history = History::load(temp("find"));
        let now = now();
        history.visit_at("https://www.rust-lang.org/learn", now - 40 * DAY);
        history.retitle("https://www.rust-lang.org/learn", "Learn Rust");
        history.visit_at("https://doc.rust-lang.org/book/", now);
        history.visit_at("https://doc.rust-lang.org/book/", now);
        history.retitle("https://doc.rust-lang.org/book/", "The Rust Programming Language");
        history.visit_at("https://example.com/trust", now);

        let urls = |query| history.search(query, 10).into_iter().map(|entry| entry.url.as_str()).collect::<Vec<_>>();
        // Сайт начинается с запроса (www. не в счёт) — выше частых и свежих.
        assert_eq!(urls("rust"), ["https://www.rust-lang.org/learn", "https://doc.rust-lang.org/book/", "https://example.com/trust"]);
        assert_eq!(urls("RUST learn"), ["https://www.rust-lang.org/learn"]);
        assert_eq!(urls("programming"), ["https://doc.rust-lang.org/book/"]);
        assert!(urls("  ").is_empty());
        assert_eq!(history.search("rust", 1).len(), 1);
    }

    fn sample(count: usize) -> History {
        let mut history = History::load(temp("bench"));
        let sites = ["youtube.com/watch?v=", "github.com/rust-lang/rust/issues/", "ru.wikipedia.org/wiki/Статья_", "habr.com/ru/articles/", "news.ycombinator.com/item?id="];
        let titles = ["Видео о котиках и собаках — YouTube", "Tracking issue for const generics · rust-lang/rust", "Браузер — Википедия", "Как мы ускоряли приложение / Хабр", "Show HN: A new browser"];
        let now = now();
        for index in 0..count {
            let url = format!("https://{}{index}", sites[index % sites.len()]);
            history.visit_at(&url, now - (index as u64 % 90) * DAY);
            history.retitle(&url, &format!("{} #{index}", titles[index % titles.len()]));
        }
        history
    }

    /// `cargo test --release -p pilot --lib bench_search -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_search() {
        for count in [1_000, MAX_ENTRIES] {
            let history = sample(count);
            for query in ["you", "браузер вики", "rust issue 99", "zzzz"] {
                let mut samples: Vec<f64> = (0..15)
                    .map(|_| {
                        let started = std::time::Instant::now();
                        for _ in 0..20 {
                            std::hint::black_box(history.search(std::hint::black_box(query), 13));
                        }
                        started.elapsed().as_nanos() as f64 / 20.0 / 1000.0
                    })
                    .collect();
                samples.sort_by(f64::total_cmp);
                println!("search {count:>5} entries {query:?}: {} hits, us median {:.0}, min {:.0}, max {:.0}", history.search(query, 13).len(), samples[7], samples[0], samples[14]);
            }
        }
    }

    #[test]
    fn saves_and_loads() {
        let path = temp("save");
        let mut history = History::load(path.clone());
        history.visit("https://a.io/");
        history.retitle("https://a.io/", "A");
        history.visit("https://a.io/");
        history.save();
        let loaded = History::load(path.clone());
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].visits, 2);
        assert_eq!(loaded.entries[0].title, "A");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
