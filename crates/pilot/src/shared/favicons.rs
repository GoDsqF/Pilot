//! Значки сайтов на диске (`Favicons/<сайт>.png` в профиле): спящие вкладки после перезапуска
//! показывают значок сразу, до загрузки страницы.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// Значки сайтов, которых нет во вкладках, живут столько с последнего посещения.
const KEEP_UNUSED: Duration = Duration::from_secs(60 * 60 * 24 * 60);
const MAX_PNG: u64 = 256 * 1024;

#[derive(Clone)]
pub struct Favicons {
    dir: PathBuf,
}

impl Favicons {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn load(&self, url: &str) -> Option<Vec<u8>> {
        let path = self.dir.join(file_name(&key(url)?));
        if fs::metadata(&path).ok()?.len() > MAX_PNG {
            return None;
        }
        fs::read(path).ok()
    }

    /// Ошибки записи молча: значки — удобство.
    pub fn save(&self, url: &str, png: &[u8]) {
        let Some(key) = key(url) else {
            return;
        };
        if png.is_empty() || png.len() as u64 > MAX_PNG {
            return;
        }
        let path = self.dir.join(file_name(&key));
        if fs::read(&path).is_ok_and(|old| old == png) {
            // Тот же значок: только отметка «сайт посещали».
            if let Ok(file) = fs::File::options().write(true).open(&path) {
                let _ = file.set_modified(SystemTime::now());
            }
            return;
        }
        let _ = fs::create_dir_all(&self.dir);
        let temp = path.with_extension("png.tmp");
        if fs::write(&temp, png).is_ok() {
            let _ = fs::rename(&temp, &path);
        }
    }

    /// Убирает значки сайтов, которых нет в `urls` и которые давно не открывали.
    pub fn prune<'a>(&self, urls: impl IntoIterator<Item = &'a str>) {
        let keep: HashSet<String> = urls.into_iter().filter_map(key).map(|key| file_name(&key)).collect();
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if keep.contains(&name) {
                continue;
            }
            let stale = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .map_or(true, |at| now.duration_since(at).is_ok_and(|age| age > KEEP_UNUSED));
            if stale || name.ends_with(".tmp") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Сайт адреса: хост с портом, только http(s). Символы вне `[a-z0-9.-]` — `_`
/// (двоеточие порта и прочее, что не годится в имя файла).
fn key(url: &str) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    if host.is_empty() || host.len() > 200 {
        return None;
    }
    let key: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
        .collect();
    // «.» и «..» — не имена файлов.
    (!key.chars().all(|c| c == '.')).then_some(key)
}

fn file_name(key: &str) -> String {
    format!("{key}.png")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_sites() {
        assert_eq!(key("https://www.YouTube.com/watch?v=1").as_deref(), Some("www.youtube.com"));
        assert_eq!(key("http://a.io:8080#x").as_deref(), Some("a.io_8080"));
        assert_eq!(key("https://user:pw@a.io/").as_deref(), Some("a.io"));
        assert_eq!(key("https://[::1]/").as_deref(), Some("___1_"));
        assert_eq!(key("https://../x"), None);
        assert_eq!(key("file:///c:/x"), None);
        assert_eq!(key("https://"), None);
    }

    #[test]
    fn save_load_prune() {
        let dir = std::env::temp_dir().join(format!("pilot-test-favicons-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let icons = Favicons::new(dir.clone());
        icons.save("https://a.io/1", b"png-a");
        icons.save("https://b.io/", b"png-b");
        assert_eq!(icons.load("https://a.io/other").as_deref(), Some(&b"png-a"[..]));
        let old = SystemTime::now() - KEEP_UNUSED - Duration::from_secs(60);
        fs::File::options().write(true).open(dir.join("b.io.png")).unwrap().set_modified(old).unwrap();
        icons.prune(["https://a.io/"]);
        assert!(icons.load("https://a.io/").is_some());
        assert!(icons.load("https://b.io/").is_none(), "old and not in tabs");
        let _ = fs::remove_dir_all(&dir);
    }
}
