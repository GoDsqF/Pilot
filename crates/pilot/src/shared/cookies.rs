//! Экспорт cookies в `cookies.txt` (формат Netscape): его понимают yt-dlp, curl, wget и
//! расширения «импорт cookies». Все cookies профиля или только одного сайта.

use cef::*;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

/// Одна cookie — то, что нужно для строки файла.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    pub secure: bool,
    pub http_only: bool,
    /// Секунды Unix; `None` — до закрытия браузера.
    pub expires: Option<i64>,
}

/// Файл `cookies.txt`, заголовок — ASCII (Python читает его кодировкой системы). Сессионные cookies — со сроком 0 (так их пишут расширения и читает
/// yt-dlp); `HttpOnly` — с приставкой `#HttpOnly_`, как у curl.
pub fn netscape(entries: &[Entry]) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n# Exported by Pilot. These cookies sign you in to sites: do not share this file.\n\n");
    for entry in entries {
        // Табуляция или перевод строки сломают строку файла (Chromium таких не хранит).
        let broken = |text: &str| text.contains(['\t', '\n', '\r']);
        if entry.domain.is_empty() || [&entry.domain, &entry.path, &entry.name, &entry.value].iter().any(|text| broken(text)) {
            continue;
        }
        let flag = |on: bool| if on { "TRUE" } else { "FALSE" };
        let _ = writeln!(
            out,
            "{}{}\t{}\t{}\t{}\t{}\t{}\t{}",
            if entry.http_only { "#HttpOnly_" } else { "" },
            entry.domain,
            flag(entry.domain.starts_with('.')),
            if entry.path.is_empty() { "/" } else { &entry.path },
            flag(entry.secure),
            entry.expires.unwrap_or(0),
            entry.name,
            entry.value,
        );
    }
    out
}

/// Cookie принадлежит сайту `site` (`tidy::site`: домен без поддоменов): `.patreon.com`,
/// `www.patreon.com` и `patreon.com` — одному.
pub fn belongs(domain: &str, site: &str) -> bool {
    let host = domain.trim_start_matches('.');
    !site.is_empty() && super::tidy::site(&format!("https://{host}/")).eq_ignore_ascii_case(site)
}

/// Время Chromium (микросекунды от 1601 года) — в секунды Unix.
fn unix(chromium: i64) -> i64 {
    chromium / 1_000_000 - 11_644_473_600
}

/// Что собрано; отдаётся в `done`, когда CEF отпустит обходчик (после последней cookie, или
/// сразу, если их нет).
struct Collected {
    site: Option<String>,
    entries: Mutex<Vec<Entry>>,
    done: Mutex<Option<Box<dyn FnOnce(Vec<Entry>) + Send>>>,
}

impl Drop for Collected {
    fn drop(&mut self) {
        if let Some(done) = self.done.get_mut().unwrap().take() {
            done(std::mem::take(self.entries.get_mut().unwrap()));
        }
    }
}

wrap_cookie_visitor! {
    struct Visitor {
        collected: Arc<Collected>,
    }

    impl CookieVisitor {
        fn visit(&self, cookie: Option<&cef::Cookie>, _count: i32, _total: i32, _delete: Option<&mut i32>) -> i32 {
            if let Some(cookie) = cookie {
                let domain = cookie.domain.to_string();
                if self.collected.site.as_deref().is_none_or(|site| belongs(&domain, site)) {
                    self.collected.entries.lock().unwrap().push(Entry {
                        domain,
                        path: cookie.path.to_string(),
                        name: cookie.name.to_string(),
                        value: cookie.value.to_string(),
                        secure: cookie.secure != 0,
                        http_only: cookie.httponly != 0,
                        expires: (cookie.has_expires != 0).then(|| unix(cookie.expires.val)),
                    });
                }
            }
            1
        }
    }
}

/// Собрать cookies профиля (`site` — только этого сайта). `false` — хранилище недоступно.
pub fn collect(context: &cef::RequestContext, site: Option<String>, done: impl FnOnce(Vec<Entry>) + Send + 'static) -> bool {
    let Some(manager) = context.cookie_manager(None) else {
        return false;
    };
    let collected = Arc::new(Collected { site, entries: Mutex::default(), done: Mutex::new(Some(Box::new(done))) });
    let mut visitor = Visitor::new(collected);
    manager.visit_all_cookies(Some(&mut visitor)) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(domain: &str, name: &str) -> Entry {
        Entry {
            domain: domain.into(),
            path: "/".into(),
            name: name.into(),
            value: "v".into(),
            secure: true,
            http_only: false,
            expires: Some(1_800_000_000),
        }
    }

    #[test]
    fn lines() {
        let session = Entry { expires: None, http_only: true, secure: false, ..entry("www.example.com", "sid") };
        let text = netscape(&[entry(".example.com", "a"), session]);
        let lines: Vec<_> = text.lines().filter(|line| !line.is_empty() && !line.starts_with("# ")).collect();
        assert_eq!(lines, [".example.com\tTRUE\t/\tTRUE\t1800000000\ta\tv", "#HttpOnly_www.example.com\tFALSE\t/\tFALSE\t0\tsid\tv"]);
        assert!(text.starts_with("# Netscape HTTP Cookie File\n"));
    }

    #[test]
    fn skips_broken() {
        let bad = Entry { value: "a\tb".into(), ..entry(".example.com", "x") };
        assert!(!netscape(&[bad]).contains("\tx\t"));
    }

    #[test]
    fn site_match() {
        assert!(belongs(".patreon.com", "patreon.com"));
        assert!(belongs("www.patreon.com", "patreon.com"));
        assert!(belongs("c10.patreonusercontent.com", "patreonusercontent.com"));
        assert!(!belongs("notpatreon.com", "patreon.com"));
        assert!(!belongs(".patreon.com", ""));
        assert!(belongs("a.b.co.uk", "b.co.uk"));
        assert!(belongs("127.0.0.1", "127.0.0.1"));
        assert!(!belongs("10.0.0.1", "127.0.0.1"));
    }

    #[test]
    fn time() {
        // 1970-01-01 в счёте Chromium.
        assert_eq!(unix(11_644_473_600_000_000), 0);
    }
}
