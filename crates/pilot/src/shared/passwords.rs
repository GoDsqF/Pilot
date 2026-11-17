//! Пароли сайтов: хранилище на диске зашифровано средствами ОС для учётной записи
//! (`platform::protect`, на Windows — DPAPI, как у Chrome). Предложить сохранить — после входа;
//! подставить — только по выбору человека в подсказке под полем и только на том же сайте.
//! Перенос — CSV: его выгружает и принимает любой браузер и менеджер паролей.
//!
//! Страница видит формы, а не хранилище: скрипт в изолированном мире DevTools (`video`) сообщает
//! «поле входа в фокусе», «форму отправили» и подставляет выбранное. Источник (`origin`) берём из
//! адреса вкладки, сообщение страницы с ним лишь сверяем.

use super::platform;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Скрипт формы входа: выполняется в мире замера (`video`), шлёт `pw:…` в его привязку.
pub const SCRIPT: &str = r#"(() => {
  const send = globalThis.pilotVideo;
  if (typeof send !== 'function' || globalThis.pilotPasswordsReady) return;
  globalThis.pilotPasswordsReady = true;
  const MAX = 1000;
  const shown = (el) => {
    if (!el.isConnected || el.disabled) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.height < 2) return false;
    const s = getComputedStyle(el);
    return s.visibility !== 'hidden' && s.display !== 'none' && parseFloat(s.opacity) > 0.05;
  };
  const isInput = (el) => el instanceof HTMLInputElement;
  const isPassword = (el) => isInput(el) && el.type === 'password';
  const isUserish = (el) => isInput(el) && ['text', 'email', 'tel'].includes(el.type) &&
    !/one-time-code|cc-|search/.test(el.autocomplete);
  const named = (el) => /\b(username|email)\b/.test(el.autocomplete);
  const area = (el) => (el && (el.form || el.closest('form'))) || document;
  const inputs = (root) => Array.from(root.querySelectorAll('input'));
  const passwords = (root) => inputs(root).filter((el) => isPassword(el) && shown(el));
  // Поле имени к полю пароля: помеченное `autocomplete`, иначе ближайшее видимое перед ним.
  const userFor = (root, before) => {
    const list = inputs(root);
    const marked = list.find((el) => isUserish(el) && named(el) && (shown(el) || el.value));
    if (marked) return marked;
    let found = null;
    for (const el of list) {
      if (el === before) break;
      if (isUserish(el) && shown(el)) { found = el; if (!before) break; }
    }
    return found;
  };
  // Что за поле: пароль, имя к паролю или имя на шаге без пароля (Google, Microsoft, Яндекс).
  const kind = (el) => {
    if (isPassword(el)) return /new-password/.test(el.autocomplete) ? null : 'pass';
    if (!isUserish(el)) return null;
    const root = area(el);
    const pass = passwords(root);
    if (pass.length) return userFor(root, pass[0]) === el ? 'user' : null;
    return named(el) || el.type === 'email' || /user|login|email|mail|phone|ident/i.test(el.name + ' ' + el.id) ? 'user' : null;
  };
  let field = null, last = '', tabbed = 0;
  const report = () => {
    if (!field || !field.isConnected || document.activeElement !== field) {
      field = null;
      if (last !== 'pw:blur') { last = 'pw:blur'; send(last); }
      return;
    }
    const r = field.getBoundingClientRect();
    const text = 'pw:focus:' + JSON.stringify({ o: location.origin, x: r.left / innerWidth, y: r.top / innerHeight,
      w: r.width / innerWidth, h: r.height / innerHeight });
    if (text !== last) { last = text; send(text); }
  };
  const hide = () => { field = null; report(); };
  // Подсказка — по щелчку в поле или Tab в него; не на автофокусе страницы.
  const offer = (el) => { if (kind(el)) { field = el; last = ''; report(); } else if (field) hide(); };
  const options = { capture: true, passive: true };
  addEventListener('click', (e) => { if (e.isTrusted) offer(e.target); }, options);
  addEventListener('keydown', (e) => {
    if (!e.isTrusted) return;
    if (e.key === 'Tab') tabbed = performance.now();
    else if (e.key === 'Escape' && field) hide();
    else if (e.key === 'Enter' && isInput(e.target)) attempt(area(e.target));
  }, options);
  addEventListener('focusin', (e) => {
    if (performance.now() - tabbed < 500) offer(e.target);
    else if (field && e.target !== field) hide();
  }, options);
  // Окно потеряло фокус (щелчок по подсказке) — подсказку не трогаем.
  addEventListener('focusout', () => setTimeout(() => { if (field && document.hasFocus() && document.activeElement !== field) hide(); }, 0), options);
  addEventListener('input', (e) => { if (e.isTrusted && e.target === field) hide(); }, options);
  const follow = () => { if (field) requestAnimationFrame(report); };
  addEventListener('scroll', follow, options);
  addEventListener('resize', follow, options);
  // Отправка формы: имя и пароль; несколько полей пароля — смена или регистрация, берём новый.
  const collect = (root) => {
    const list = passwords(root).filter((el) => el.value);
    if (!list.length) return null;
    const values = list.map((el) => el.value);
    let pass = values[0];
    const fresh = list.find((el) => /new-password/.test(el.autocomplete));
    if (fresh) pass = fresh.value;
    else if (values.length >= 3 && values[1] === values[2]) pass = values[1];
    else if (values.length >= 2) pass = values[0] === values[1] ? values[0] : values[1];
    const user = userFor(root, list[0]);
    return { o: location.origin, u: user ? user.value.trim().slice(0, MAX) : '', p: pass.slice(0, MAX) };
  };
  let watching = 0;
  // Вход без перехода (SPA): поле пароля исчезло — вошли.
  const watch = () => {
    clearInterval(watching);
    const until = performance.now() + 10000;
    watching = setInterval(() => {
      if (!passwords(document).length) { clearInterval(watching); send('pw:done:' + JSON.stringify({ o: location.origin })); }
      else if (performance.now() > until) clearInterval(watching);
    }, 500);
  };
  const attempt = (root) => {
    const found = collect(root) || (root !== document ? collect(document) : null);
    if (found) { send('pw:try:' + JSON.stringify(found)); watch(); return; }
    const user = userFor(root, null);
    if (user && user.value && kind(user) === 'user')
      send('pw:user:' + JSON.stringify({ o: location.origin, u: user.value.trim().slice(0, MAX) }));
  };
  addEventListener('submit', (e) => attempt(area(e.target)), options);
  addEventListener('click', (e) => {
    const button = e.isTrusted && e.target.closest && e.target.closest('button, input[type=submit], input[type=button], [role=button], a');
    if (button) attempt(area(button));
  }, options);
  // Новая страница: есть ли на ней поле пароля (вход не удался — форма снова).
  const page = () => send('pw:page:' + JSON.stringify({ o: location.origin, f: passwords(document).length > 0 }));
  if (document.readyState === 'complete') setTimeout(page, 500);
  else addEventListener('load', () => setTimeout(page, 500), { once: true });
  // Подставить выбранное: только если страница всё та же.
  globalThis.pilotFill = (expected, user, pass) => {
    if (location.origin !== expected) return false;
    const el = field && field.isConnected ? field : document.activeElement;
    if (!isInput(el)) return false;
    const root = area(el);
    const pw = isPassword(el) ? el : passwords(root)[0] || null;
    const name = pw ? userFor(root, pw) : isUserish(el) ? el : null;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    const set = (input, value) => {
      if (!input || input.readOnly || input.disabled) return;
      input.focus();
      setter.call(input, value);
      input.dispatchEvent(new Event('input', { bubbles: true }));
      input.dispatchEvent(new Event('change', { bubbles: true }));
    };
    if (name && user) set(name, user);
    if (pw) set(pw, pass);
    hide();
    return true;
  };
})();"#;

/// Сохранённый вход. `Debug` без пароля: такие значения не должны попасть в журнал.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Login {
    /// `https://accounts.example.com` — схема, хост, порт.
    pub origin: String,
    pub username: String,
    pub password: String,
    /// Секунды Unix.
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub used: u64,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login").field("origin", &self.origin).field("username", &self.username).finish_non_exhaustive()
    }
}

/// Вход в списке: сайт и имя — его ключ.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub origin: String,
    pub username: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    logins: Vec<Login>,
    /// Сайты, где сохранять не предлагаем («Никогда для этого сайта»).
    #[serde(default)]
    never: Vec<String>,
}

pub struct Vault {
    path: PathBuf,
    data: Data,
}

/// Что предложить после входа.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Offer {
    Save,
    /// У этого имени на сайте другой пароль.
    Update,
}

/// Чем кончился импорт.
#[derive(Debug, Default, PartialEq)]
pub struct Merged {
    pub added: usize,
    /// Уже были такими же.
    pub same: usize,
    /// У имени на сайте уже другой пароль: оставили свой.
    pub kept: usize,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

impl Vault {
    /// Не расшифровался (чужая учётная запись, перенос с другой машины) — файл откладывается
    /// рядом, хранилище начинается пустым: прежний файл не перезаписываем.
    pub fn load(path: PathBuf) -> Self {
        let data = match std::fs::read(&path) {
            Ok(bytes) => match platform::unprotect(&bytes).and_then(|plain| serde_json::from_slice(&plain).ok()) {
                Some(data) => data,
                None => {
                    let aside = path.with_extension(format!("unreadable-{}", now()));
                    crate::log!("passwords: {} does not decrypt, moved to {}", path.display(), aside.display());
                    let _ = std::fs::rename(&path, &aside);
                    Data::default()
                }
            },
            Err(_) => Data::default(),
        };
        Self { path, data }
    }

    /// Пишется сразу при каждой правке: файл маленький, а потерять сохранённый пароль хуже.
    pub fn save(&self) {
        let Ok(plain) = serde_json::to_vec(&self.data) else {
            return;
        };
        let Some(sealed) = platform::protect(&plain) else {
            crate::log!("passwords: encryption failed, not saved");
            return;
        };
        let temp = self.path.with_extension("tmp");
        if let Err(error) = std::fs::write(&temp, sealed).and_then(|()| std::fs::rename(&temp, &self.path)) {
            crate::log!("passwords: cannot write {}: {error}", self.path.display());
        }
    }

    pub fn logins(&self) -> &[Login] {
        &self.data.logins
    }

    pub fn never(&self) -> &[String] {
        &self.data.never
    }

    pub fn find(&self, key: &Key) -> Option<&Login> {
        self.data.logins.iter().find(|login| login.origin == key.origin && login.username == key.username)
    }

    /// Подсказки для поля: сначала этого источника (недавние выше), потом того же сайта на
    /// других поддоменах по https (`mail.example.com` для `example.com`) — их видно по имени сайта.
    pub fn suggestions(&self, origin: &str) -> Vec<Key> {
        let mut exact: Vec<&Login> = self.data.logins.iter().filter(|login| login.origin == origin).collect();
        exact.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.username.cmp(&b.username)));
        let site = super::tidy::site(origin);
        let mut related: Vec<&Login> = if origin.starts_with("https://") {
            self.data
                .logins
                .iter()
                .filter(|login| login.origin != origin && login.origin.starts_with("https://") && super::tidy::site(&login.origin) == site)
                .collect()
        } else {
            Vec::new()
        };
        related.sort_by(|a, b| b.used.cmp(&a.used));
        exact.into_iter().chain(related).map(|login| Key { origin: login.origin.clone(), username: login.username.clone() }).collect()
    }

    /// Предложить ли сохранить то, с чем вошли. Без имени (форма только с паролем) и с одним
    /// входом на сайте — обновить его.
    pub fn offer(&self, origin: &str, username: &str, password: &str) -> Option<(Offer, String)> {
        if password.is_empty() || self.data.never.iter().any(|never| never == origin) {
            return None;
        }
        let here: Vec<&Login> = self.data.logins.iter().filter(|login| login.origin == origin).collect();
        if let Some(login) = here.iter().find(|login| login.username == username) {
            return (login.password != password).then(|| (Offer::Update, username.to_owned()));
        }
        if username.is_empty() {
            if here.iter().any(|login| login.password == password) {
                return None;
            }
            if let [only] = here.as_slice() {
                return Some((Offer::Update, only.username.clone()));
            }
        }
        Some((Offer::Save, username.to_owned()))
    }

    /// Сохранить или обновить пароль имени на сайте.
    pub fn store(&mut self, origin: &str, username: &str, password: &str) {
        let time = now();
        match self.data.logins.iter_mut().find(|login| login.origin == origin && login.username == username) {
            Some(login) => {
                login.password = password.to_owned();
                login.used = time;
            }
            None => self.data.logins.push(Login {
                origin: origin.to_owned(),
                username: username.to_owned(),
                password: password.to_owned(),
                created: time,
                used: time,
            }),
        }
        self.save();
    }

    pub fn touch(&mut self, key: &Key) {
        if let Some(login) = self.data.logins.iter_mut().find(|login| login.origin == key.origin && login.username == key.username) {
            login.used = now();
            self.save();
        }
    }

    pub fn remove(&mut self, key: &Key) {
        self.data.logins.retain(|login| !(login.origin == key.origin && login.username == key.username));
        self.save();
    }

    pub fn set_never(&mut self, origin: &str, never: bool) {
        self.data.never.retain(|other| other != origin);
        if never {
            self.data.never.push(origin.to_owned());
        }
        self.save();
    }

    /// Импорт: новые добавляются; у имени на сайте уже есть пароль — свой не трогаем.
    pub fn merge(&mut self, logins: Vec<Login>) -> Merged {
        let mut merged = Merged::default();
        for login in logins {
            match self.data.logins.iter().find(|have| have.origin == login.origin && have.username == login.username) {
                Some(have) if have.password == login.password => merged.same += 1,
                Some(_) => merged.kept += 1,
                None => {
                    self.data.logins.push(login);
                    merged.added += 1;
                }
            }
        }
        if merged.added > 0 {
            self.save();
        }
        merged
    }

    /// CSV в формате Chrome (`name,url,username,password,note`): его принимают все.
    pub fn export_csv(&self) -> String {
        let mut logins: Vec<&Login> = self.data.logins.iter().collect();
        logins.sort_by(|a, b| a.origin.cmp(&b.origin).then_with(|| a.username.cmp(&b.username)));
        let mut out = String::from("name,url,username,password,note\n");
        for login in logins {
            let name = super::permissions::display(&login.origin);
            let fields = [name, &format!("{}/", login.origin), &login.username, &login.password, ""];
            out.push_str(&fields.iter().map(|field| csv_field(field)).collect::<Vec<_>>().join(","));
            out.push('\n');
        }
        out
    }
}

/// Источник страницы для паролей: только http(s); хост в нижнем регистре, порт по умолчанию
/// опущен (`url`). Иначе `None` — такие страницы не сохраняем и не заполняем.
pub fn origin(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) || field.starts_with(' ') || field.ends_with(' ') {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

/// Строки CSV (RFC 4180: кавычки, `""` внутри, переводы строк в кавычках).
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Пароли из CSV любого браузера или менеджера: столбцы ищем по заголовку — Chrome, Edge, Opera,
/// Яндекс (`url, username, password`), Firefox (`url, username, password, httpRealm…`), Safari
/// (`URL, Username, Password`), Bitwarden (`login_uri, login_username, login_password`),
/// KeePass, 1Password. Строки без адреса сайта или пароля пропускаются (их число — вторым).
pub fn import_csv(text: &str) -> Result<(Vec<Login>, usize), String> {
    let mut rows = parse_csv(text).into_iter();
    let header: Vec<String> = rows.next().unwrap_or_default().iter().map(|name| name.trim().to_lowercase()).collect();
    let column = |names: &[&str]| header.iter().position(|name| names.contains(&name.as_str()));
    let url = column(&["url", "login_uri", "website", "web site", "uri", "login url", "hostname", "origin_url"]);
    let user = column(&["username", "login_username", "user name", "login name", "login", "email"]);
    let pass = column(&["password", "login_password"]);
    let (Some(url), Some(pass)) = (url, pass) else {
        return Err(tr!("Не похоже на файл паролей: нет столбцов адреса и пароля", "Doesn't look like a password file: no address and password columns").to_owned());
    };
    let time = now();
    let (mut logins, mut skipped) = (Vec::<Login>::new(), 0);
    for row in rows {
        if row.iter().all(|field| field.trim().is_empty()) {
            continue;
        }
        let get = |index: Option<usize>| index.and_then(|index| row.get(index)).map(String::as_str).unwrap_or_default();
        let address = get(Some(url)).trim();
        let address = if address.contains("://") { address.to_owned() } else { format!("https://{address}") };
        let (Some(site), password) = (origin(&address), get(Some(pass))) else {
            skipped += 1;
            continue;
        };
        let username = get(user).trim();
        if password.is_empty() || password.len() > 4096 || username.len() > 4096 {
            skipped += 1;
            continue;
        }
        if logins.iter().any(|have| have.origin == site && have.username == username) {
            continue;
        }
        logins.push(Login { origin: site, username: username.to_owned(), password: password.to_owned(), created: time, used: 0 });
    }
    Ok((logins, skipped))
}

/// Прочитать CSV для импорта (своим потоком: файл может быть большим).
pub fn read_csv(path: &Path) -> Result<(Vec<Login>, usize), String> {
    const MAX: u64 = 32 * 1024 * 1024;
    let size = std::fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > MAX {
        return Err(tr!("Файл слишком большой для файла паролей", "The file is too big for a password file").to_owned());
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    import_csv(&String::from_utf8_lossy(&bytes))
}

/// Сообщение скрипта формы (`SCRIPT`). Сайт в нём — только для сверки с адресом вкладки.
#[derive(Clone, PartialEq)]
pub enum Signal {
    /// Поле входа в фокусе: где оно (доли области страницы).
    Focus { origin: String, field: egui::Rect },
    /// Фокус ушёл, начали печатать, Esc: подсказку убрать.
    Blur,
    /// Форму отправили с паролем: запомнить до признака успеха.
    Try { origin: String, username: String, password: String },
    /// Отправили шаг только с именем: пригодится на шаге с паролем.
    User { origin: String, username: String },
    /// Поле пароля исчезло после отправки без перехода (SPA): вошли.
    Done { origin: String },
    /// Новая страница вкладки: есть ли на ней поле пароля.
    Page { origin: String, form: bool },
}

impl std::fmt::Debug for Signal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Signal::Focus { origin, .. } => write!(f, "Focus({origin})"),
            Signal::Blur => write!(f, "Blur"),
            Signal::Try { origin, .. } => write!(f, "Try({origin})"),
            Signal::User { origin, .. } => write!(f, "User({origin})"),
            Signal::Done { origin } => write!(f, "Done({origin})"),
            Signal::Page { origin, form } => write!(f, "Page({origin}, form {form})"),
        }
    }
}

#[derive(Deserialize)]
struct Payload {
    o: String,
    #[serde(default)]
    u: String,
    #[serde(default)]
    p: String,
    #[serde(default)]
    f: bool,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default)]
    w: f32,
    #[serde(default)]
    h: f32,
}

/// `pw:<вид>:<json>` из привязки мира замера; чужое и негодное — `None`.
pub fn parse(payload: &str) -> Option<Signal> {
    let rest = payload.strip_prefix("pw:")?;
    if rest == "blur" {
        return Some(Signal::Blur);
    }
    if rest.len() > 8 * 1024 {
        return None;
    }
    let (kind, json) = rest.split_once(':')?;
    let data: Payload = serde_json::from_str(json).ok()?;
    if data.o.len() > 512 || data.u.len() > 4096 || data.p.len() > 4096 {
        return None;
    }
    let origin = data.o;
    Some(match kind {
        "focus" => {
            let values = [data.x, data.y, data.w, data.h];
            if values.iter().any(|value| !value.is_finite() || value.abs() > 4.0) || data.w <= 0.0 || data.h <= 0.0 {
                return None;
            }
            Signal::Focus { origin, field: egui::Rect::from_min_size(egui::pos2(data.x, data.y), egui::vec2(data.w, data.h)) }
        }
        "try" => Signal::Try { origin, username: data.u, password: data.p },
        "user" => Signal::User { origin, username: data.u },
        "done" => Signal::Done { origin },
        "page" => Signal::Page { origin, form: data.f },
        _ => return None,
    })
}

/// Выражение для мира замера: подставить имя и пароль, если страница всё та же.
pub fn fill_expression(origin: &str, username: &str, password: &str) -> String {
    let quote = |text: &str| serde_json::Value::String(text.to_owned()).to_string();
    format!("pilotFill({}, {}, {})", quote(origin), quote(username), quote(password))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault(logins: &[(&str, &str, &str)]) -> Vault {
        let logins = logins
            .iter()
            .map(|&(origin, username, password)| Login {
                origin: origin.to_owned(),
                username: username.to_owned(),
                password: password.to_owned(),
                created: 0,
                used: 0,
            })
            .collect();
        Vault { path: PathBuf::from("unused"), data: Data { logins, never: vec!["https://never.io".to_owned()] } }
    }

    #[test]
    fn origins() {
        assert_eq!(origin("https://Accounts.Google.com:443/signin?x=1").as_deref(), Some("https://accounts.google.com"));
        assert_eq!(origin("http://127.0.0.1:8765/login.html").as_deref(), Some("http://127.0.0.1:8765"));
        assert_eq!(origin("file:///C:/a.html"), None);
        assert_eq!(origin("android://abc@com.app/"), None);
        assert_eq!(origin("chrome://settings"), None);
    }

    #[test]
    fn offers() {
        let v = vault(&[("https://a.io", "ann", "one"), ("https://b.io", "bob", "two"), ("https://b.io", "ben", "three")]);
        assert_eq!(v.offer("https://a.io", "ann", "one"), None, "already saved");
        assert_eq!(v.offer("https://a.io", "ann", "new"), Some((Offer::Update, "ann".into())));
        assert_eq!(v.offer("https://a.io", "amy", "x"), Some((Offer::Save, "amy".into())));
        assert_eq!(v.offer("https://a.io", "", "new"), Some((Offer::Update, "ann".into())), "change form without a name");
        assert_eq!(v.offer("https://b.io", "", "new"), Some((Offer::Save, String::new())), "two accounts: which one is unknown");
        assert_eq!(v.offer("https://b.io", "", "two"), None);
        assert_eq!(v.offer("https://never.io", "x", "y"), None);
        assert_eq!(v.offer("https://c.io", "x", ""), None);
    }

    #[test]
    fn suggestions_same_origin_first_then_same_site() {
        let v = vault(&[
            ("https://mail.example.com", "m", "1"),
            ("https://example.com", "e", "2"),
            ("http://login.example.com", "h", "3"),
            ("https://example.org", "o", "4"),
        ]);
        let users = |origin: &str| v.suggestions(origin).into_iter().map(|key| key.username).collect::<Vec<_>>();
        assert_eq!(users("https://example.com"), ["e", "m"]);
        assert_eq!(users("http://example.com"), Vec::<String>::new(), "not over plain http");
    }

    #[test]
    fn csv_round_trip_and_browsers() {
        let v = vault(&[("https://a.io", "ann", "p,\"q\"\nr"), ("https://b.io:8443", "", "plain")]);
        let text = v.export_csv();
        let (back, skipped) = import_csv(&text).unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(back.len(), 2);
        assert_eq!((back[0].origin.as_str(), back[0].username.as_str(), back[0].password.as_str()), ("https://a.io", "ann", "p,\"q\"\nr"));
        assert_eq!(back[1].origin, "https://b.io:8443");

        let firefox = "\u{feff}\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\"\r\n\
            \"https://www.mozilla.org\",\"me\",\"secret\",,\"https://www.mozilla.org\",\"{1}\"\r\n";
        let (logins, _) = import_csv(firefox).unwrap();
        assert_eq!(logins[0].origin, "https://www.mozilla.org");
        assert_eq!(logins[0].password, "secret");

        let bitwarden = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n\
            ,,login,Site,,,0,site.io/login,u@x,pw,\n,,note,Note,text,,0,,,,\n";
        let (logins, skipped) = import_csv(bitwarden).unwrap();
        assert_eq!((logins.len(), skipped), (1, 1));
        assert_eq!(logins[0].origin, "https://site.io", "address without a scheme");

        assert!(import_csv("a,b\n1,2\n").is_err());
    }

    #[test]
    fn merge_keeps_own_passwords() {
        let mut v = vault(&[("https://a.io", "ann", "mine")]);
        v.path = std::env::temp_dir().join(format!("pilot-merge-test-{}.dat", std::process::id()));
        let (logins, _) = import_csv("url,username,password\nhttps://a.io,ann,theirs\nhttps://a.io,ann2,x\nhttps://a.io/,ann,mine\n").unwrap();
        let merged = v.merge(logins);
        assert_eq!(merged, Merged { added: 1, same: 0, kept: 1 }, "the third line repeats the first: dropped on read");
        assert_eq!(v.find(&Key { origin: "https://a.io".into(), username: "ann".into() }).unwrap().password, "mine");
        let _ = std::fs::remove_file(&v.path);
    }

    #[test]
    fn vault_is_encrypted_on_disk() {
        let path = std::env::temp_dir().join(format!("pilot-vault-test-{}.dat", std::process::id()));
        let mut v = Vault::load(path.clone());
        v.store("https://a.io", "ann-name", "secret-value");
        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("secret-value") && !text.contains("ann-name") && !text.contains("a.io"));
        let back = Vault::load(path.clone());
        assert_eq!(back.find(&Key { origin: "https://a.io".into(), username: "ann-name".into() }).unwrap().password, "secret-value");
        // Не расшифровался: файл откладывается, а не перезаписывается.
        std::fs::write(&path, b"not sealed").unwrap();
        let broken = Vault::load(path.clone());
        assert!(broken.logins().is_empty());
        assert!(!path.exists());
        let dir = path.parent().unwrap();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            if entry.file_name().to_string_lossy().starts_with(&stem) {
                assert_eq!(std::fs::read(entry.path()).unwrap(), b"not sealed");
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    #[test]
    fn signals() {
        assert_eq!(parse("pw:blur"), Some(Signal::Blur));
        assert_eq!(
            parse(r#"pw:try:{"o":"https://a.io","u":"ann","p":"x"}"#),
            Some(Signal::Try { origin: "https://a.io".into(), username: "ann".into(), password: "x".into() })
        );
        assert!(matches!(parse(r#"pw:focus:{"o":"https://a.io","x":0.1,"y":0.2,"w":0.3,"h":0.05}"#), Some(Signal::Focus { .. })));
        assert_eq!(parse(r#"pw:focus:{"o":"https://a.io","x":0.1,"y":0.2,"w":0,"h":0.05}"#), None);
        assert_eq!(parse(r#"pw:page:{"o":"https://a.io","f":true}"#), Some(Signal::Page { origin: "https://a.io".into(), form: true }));
        assert_eq!(parse("sound:1"), None);
        assert_eq!(parse("pw:what:{}"), None);
        assert_eq!(format!("{:?}", parse(r#"pw:try:{"o":"https://a.io","u":"ann","p":"secret"}"#).unwrap()), "Try(https://a.io)");
    }
}
