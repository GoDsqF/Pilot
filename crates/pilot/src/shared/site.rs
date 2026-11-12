//! Карточка сайта (значок слева в строке адреса): защищено ли подключение, кому выдан
//! сертификат, разрешения сайта.

use cef::{Browser, ImplBinaryValue, ImplBrowser, ImplBrowserHost, ImplNavigationEntry, ImplSslstatus, ImplX509CertPrincipal, ImplX509Certificate};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Security {
    /// Не веб-страница (новая вкладка, файл): значка нет.
    #[default]
    None,
    /// `http` на этом компьютере (`localhost`): шифровать незачем.
    Local,
    Insecure,
    /// HTTPS, но часть содержимого пришла без шифрования.
    Mixed,
    /// HTTPS с ошибкой сертификата, которую Chromium пропустил (не смог проверить отзыв и т. п.).
    CertWarning,
    Secure,
}

/// Сертификат для людей.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cert {
    /// Кому выдан (имя сайта в сертификате) и организация, если указана.
    pub subject: String,
    pub organization: String,
    /// Кто выдал.
    pub issuer: String,
    /// Действует с и по: `дд.мм.гггг`.
    pub valid_from: String,
    pub valid_to: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub security: Security,
    pub cert: Option<Cert>,
    /// TLS 1.3, QUIC…
    pub protocol: &'static str,
}

const CERT_STATUS_ERRORS: i32 = 0x0000_FFFF & !(16 | 32 | 1024 | 0x2000);
const CONTENT_INSECURE: i32 = 1 | 2;

/// Что известно о защите видимой страницы вкладки.
pub fn info(browser: &Browser, url: &str) -> Info {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") {
        let host = lower["http://".len()..].split(['/', '?', '#']).next().unwrap_or_default();
        let host = match host.find(']') {
            Some(end) if host.starts_with('[') => &host[..=end],
            _ => host.split(':').next().unwrap_or_default(),
        };
        let local = host == "localhost" || host.ends_with(".localhost") || host.starts_with("127.") || host == "[::1]";
        return Info { security: if local { Security::Local } else { Security::Insecure }, ..Info::default() };
    }
    if !lower.starts_with("https://") {
        return Info::default();
    }
    let Some(status) = browser.host().and_then(|host| host.visible_navigation_entry()).and_then(|entry| entry.sslstatus()) else {
        return Info { security: Security::Insecure, ..Info::default() };
    };
    let (cert_status, content_status) = raw_statuses(&status);
    let security = if status.is_secure_connection() == 0 {
        Security::Insecure
    } else if cert_status & CERT_STATUS_ERRORS != 0 {
        Security::CertWarning
    } else if content_status & CONTENT_INSECURE != 0 {
        Security::Mixed
    } else {
        Security::Secure
    };
    let protocol = match *status.sslversion().as_ref() as i32 {
        3 => "TLS 1.0",
        4 => "TLS 1.1",
        5 => "TLS 1.2",
        6 => "TLS 1.3",
        7 => "QUIC",
        _ => "",
    };
    let cert = status.x509_certificate().map(|cert| {
        let subject = cert.subject();
        let issuer = cert.issuer();
        let name = |principal: &Option<cef::X509CertPrincipal>| {
            principal.as_ref().map(|p| {
                let common = cef::CefString::from(&p.common_name()).to_string();
                if common.is_empty() { cef::CefString::from(&p.display_name()).to_string() } else { common }
            })
        };
        let organization = |principal: &Option<cef::X509CertPrincipal>| {
            principal.as_ref().map_or_else(String::new, |p| {
                let mut names = cef::CefStringList::new();
                p.organization_names(Some(&mut names));
                names.into_iter().collect::<Vec<String>>().join(", ")
            })
        };
        let issuer_org = organization(&issuer);
        let issuer_name = name(&issuer).unwrap_or_default();
        Cert {
            subject: name(&subject).unwrap_or_default(),
            organization: organization(&subject),
            issuer: if issuer_org.is_empty() || issuer_org == issuer_name { issuer_name } else { format!("{issuer_org} ({issuer_name})") },
            valid_from: date(cert.valid_start().val),
            valid_to: date(cert.valid_expiry().val),
        }
    });
    Info { security, cert, protocol }
}

/// Сертификат и цепочка выдавших (DER) — для окна сертификата.
pub fn chain(browser: &Browser) -> Vec<Vec<u8>> {
    let Some(cert) = browser
        .host()
        .and_then(|host| host.visible_navigation_entry())
        .and_then(|entry| entry.sslstatus())
        .and_then(|status| status.x509_certificate())
    else {
        return Vec::new();
    };
    let bytes = |value: &cef::BinaryValue| {
        let mut data = vec![0u8; value.size()];
        let read = value.data(Some(&mut data), 0);
        data.truncate(read);
        data
    };
    let mut all: Vec<Vec<u8>> = cert.derencoded().iter().map(bytes).collect();
    let mut issuers = Vec::with_capacity(cert.issuer_chain_size());
    cert.derencoded_issuer_chain(Some(&mut issuers));
    all.extend(issuers.iter().flatten().map(bytes));
    all.retain(|der| !der.is_empty());
    all
}

/// Флаги состояния сертификата и содержимого. В обвязке они перечисления, а приходят
/// сочетаниями битов — такое значение в перечислении Rust недопустимо, читаем как число.
fn raw_statuses(status: &cef::Sslstatus) -> (i32, i32) {
    type Getter = unsafe extern "C" fn(*mut cef::sys::_cef_sslstatus_t) -> i32;
    let raw = status.get_raw();
    if raw.is_null() {
        return (0, 0);
    }
    // SAFETY: `raw` жив, пока жив `status`. Функции возвращают C-перечисление (`int`): тот же
    // вызов с возвратом `i32` — то же ABI, но без недопустимого значения перечисления.
    unsafe {
        let cert = (*raw).get_cert_status.map_or(0, |getter| std::mem::transmute::<_, Getter>(getter)(raw));
        let content = (*raw).get_content_status.map_or(0, |getter| std::mem::transmute::<_, Getter>(getter)(raw));
        (cert, content)
    }
}

/// Микросекунды от 1601-01-01 UTC (`cef_basetime_t`) → `дд.мм.гггг`.
fn date(micros: i64) -> String {
    const WINDOWS_TO_UNIX_DAYS: i64 = 134_774;
    if micros <= 0 {
        return String::new();
    }
    let days = micros.div_euclid(86_400_000_000) - WINDOWS_TO_UNIX_DAYS;
    let (year, month, day) = civil(days);
    format!("{day:02}.{month:02}.{year}")
}

/// Дни от 1970-01-01 → год, месяц, день (алгоритм Хиннанта).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        // 1970-01-01 и 2026-11-12 в микросекундах от 1601-01-01.
        assert_eq!(date(11_644_473_600 * 1_000_000), "01.01.1970");
        assert_eq!(date((11_644_473_600 + 1_794_441_600) * 1_000_000), "12.11.2026");
        assert_eq!(date(0), "");
    }
}
