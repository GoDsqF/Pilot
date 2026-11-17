//! Браузер по умолчанию (Windows). Назначить себя программа не может: выбор делает человек в
//! «Параметрах». Мы записываем Pilot в реестр пользователя как браузер (тогда он есть в списке)
//! и открываем «Параметры» на его странице. Ссылку Windows отдаёт командной строкой
//! (`engine::launch_target`).

use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegSetKeyValueW};
use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

/// Имя в списке приложений Windows и класс «документ или ссылка для Pilot».
const APP: &str = "Pilot";
const PROG_ID: &str = "PilotHTML";
const PROTOCOLS: [&str; 2] = ["http", "https"];
const FILES: [&str; 2] = [".htm", ".html"];

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn client_key(app: &str) -> String {
    format!(r"Software\Clients\StartMenuInternet\{app}")
}

/// Значения в `HKEY_CURRENT_USER`: ключ, имя, значение.
fn entries(app: &str, prog_id: &str, exe: &str) -> Vec<(String, String, String)> {
    let class = format!(r"Software\Classes\{prog_id}");
    let client = client_key(app);
    let capabilities = format!(r"{client}\Capabilities");
    let icon = format!("{exe},0");
    let about = tr!("Pilot — быстрый приватный браузер", "Pilot, a fast private browser");
    let mut list = vec![
        (class.clone(), String::new(), format!("{app} HTML Document")),
        (format!(r"{class}\DefaultIcon"), String::new(), icon.clone()),
        (format!(r"{class}\Application"), "ApplicationName".into(), app.into()),
        (format!(r"{class}\Application"), "ApplicationIcon".into(), icon.clone()),
        (format!(r"{class}\Application"), "ApplicationDescription".into(), about.into()),
        // `--single-argument`: всё после него Chromium берёт одним аргументом — адрес с пробелами
        // и «ключами» внутри не станет ключами командной строки.
        (format!(r"{class}\shell\open\command"), String::new(), format!("\"{exe}\" --single-argument %1")),
        (client.clone(), String::new(), app.into()),
        (format!(r"{client}\DefaultIcon"), String::new(), icon.clone()),
        (format!(r"{client}\shell\open\command"), String::new(), format!("\"{exe}\"")),
        (capabilities.clone(), "ApplicationName".into(), app.into()),
        (capabilities.clone(), "ApplicationIcon".into(), icon),
        (capabilities.clone(), "ApplicationDescription".into(), about.into()),
        (format!(r"{capabilities}\StartMenu"), "StartMenuInternet".into(), app.into()),
        (r"Software\RegisteredApplications".into(), app.into(), capabilities.clone()),
    ];
    for protocol in PROTOCOLS {
        list.push((format!(r"{capabilities}\URLAssociations"), protocol.into(), prog_id.into()));
    }
    for file in FILES {
        list.push((format!(r"{capabilities}\FileAssociations"), file.into(), prog_id.into()));
        list.push((format!(r"Software\Classes\{file}\OpenWithProgids"), prog_id.into(), String::new()));
    }
    list
}

fn write(app: &str, prog_id: &str, exe: &str) -> Result<(), u32> {
    for (key, name, value) in entries(app, prog_id, exe) {
        let (key, name, value) = (wide(&key), wide(&name), wide(&value));
        let size = (value.len() * 2) as u32;
        let status = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, value.as_ptr().cast(), size) };
        if status != ERROR_SUCCESS {
            return Err(status);
        }
    }
    Ok(())
}

fn erase(app: &str, prog_id: &str) {
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, wide(&format!(r"Software\Classes\{prog_id}")).as_ptr());
        RegDeleteTreeW(HKEY_CURRENT_USER, wide(&client_key(app)).as_ptr());
        RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(r"Software\RegisteredApplications").as_ptr(), wide(app).as_ptr());
        for file in FILES {
            let key = wide(&format!(r"Software\Classes\{file}\OpenWithProgids"));
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), wide(prog_id).as_ptr());
        }
    }
}

fn associations_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
}

/// Записать Pilot (этот самый exe) в список браузеров Windows. Ошибка — код Windows.
pub fn register() -> Result<(), u32> {
    let exe = std::env::current_exe().map_err(|_| 0u32)?;
    write(APP, PROG_ID, &exe.to_string_lossy())?;
    associations_changed();
    Ok(())
}

/// Убрать запись (удаление программы).
pub fn unregister() {
    erase(APP, PROG_ID);
    associations_changed();
}

/// «Параметры» Windows: в 11 — сразу страница Pilot с кнопкой «По умолчанию», в 10 — общий список.
pub fn choose() {
    super::platform::open_external(&format!("ms-settings:defaultapps?registeredAppUser={APP}"));
}

/// Открывает ли Windows ссылки в Pilot. Спрашиваем не чаще раза в секунду: зовут на каждый кадр настроек.
pub fn is_default() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let Ok(mut last) = LAST.lock() else {
        return false;
    };
    match *last {
        Some((at, value)) if at.elapsed() < Duration::from_secs(1) => value,
        _ => {
            let value = PROTOCOLS.iter().all(|protocol| handler(protocol).as_deref() == Some(PROG_ID));
            *last = Some((Instant::now(), value));
            value
        }
    }
}

/// Класс программы, которой Windows сейчас отдаёт ссылки `protocol`.
fn handler(protocol: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::{AL_EFFECTIVE, AT_URLPROTOCOL, ApplicationAssociationRegistration, IApplicationAssociationRegistration};
    use windows::core::HSTRING;
    unsafe {
        let registration: IApplicationAssociationRegistration = CoCreateInstance(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER).ok()?;
        let prog_id = registration.QueryCurrentDefault(&HSTRING::from(protocol), AT_URLPROTOCOL, AL_EFFECTIVE).ok()?;
        let text = String::from_utf16_lossy(prog_id.as_wide());
        CoTaskMemFree(Some(prog_id.0 as *const _));
        Some(text)
    }
}

/// Аргумент запуска → адрес вкладки: веб-адрес как есть, файл на диске — `file:`-адресом.
/// Остальное (поисковые слова, чужие схемы) извне не принимаем.
pub fn target(argument: &str) -> Option<String> {
    let text = argument.trim().trim_matches('"');
    if super::ui::resolve_input(text).as_deref() == Some(text) {
        return Some(text.to_owned());
    }
    let path = std::path::Path::new(text);
    (path.is_absolute() && path.is_file()).then(|| file_url(text))
}

/// `C:\a b\c.html` → `file:///C:/a%20b/c.html`; `\\server\share\c.html` → `file://server/share/c.html`.
fn file_url(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut url = String::from(if path.starts_with("//") { "file:" } else { "file:///" });
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => url.push(byte as char),
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};

    fn read(key: &str, name: &str) -> Option<String> {
        let mut buffer = [0u16; 512];
        let mut size = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        (status == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]))
    }

    #[test]
    fn registry_round_trip() {
        // Под своим именем: настоящую запись Pilot тест не трогает.
        let app = format!("PilotTest{}", std::process::id());
        let prog_id = format!("{app}HTML");
        let exe = r"C:\Program Files\Пилот\pilot.exe";
        write(&app, &prog_id, exe).unwrap();
        let command = read(&format!(r"Software\Classes\{prog_id}\shell\open\command"), "");
        assert_eq!(command.as_deref(), Some(r#""C:\Program Files\Пилот\pilot.exe" --single-argument %1"#));
        let capabilities = format!(r"Software\Clients\StartMenuInternet\{app}\Capabilities");
        assert_eq!(read(&format!(r"{capabilities}\URLAssociations"), "https"), Some(prog_id.clone()));
        assert_eq!(read(r"Software\RegisteredApplications", &app), Some(capabilities.clone()));
        assert_eq!(read(r"Software\Classes\.html\OpenWithProgids", &prog_id), Some(String::new()));

        erase(&app, &prog_id);
        assert_eq!(read(&format!(r"Software\Classes\{prog_id}\shell\open\command"), ""), None);
        assert_eq!(read(&format!(r"{capabilities}\URLAssociations"), "https"), None);
        assert_eq!(read(r"Software\RegisteredApplications", &app), None);
        assert_eq!(read(r"Software\Classes\.html\OpenWithProgids", &prog_id), None);
    }

    #[test]
    fn launch_targets() {
        assert_eq!(target("https://a.io/x?y=1 2"), Some("https://a.io/x?y=1 2".into()));
        assert_eq!(target(" \"http://a.io/\" "), Some("http://a.io/".into()));
        assert_eq!(target("about:blank"), Some("about:blank".into()));
        // Не адрес и не файл: ни поиска, ни чужих схем.
        assert_eq!(target("купить слона"), None);
        assert_eq!(target("javascript:alert(1)"), None);
        assert_eq!(target("chrome://settings"), None);
        assert_eq!(target(r"C:\no\such\file.html"), None);
        assert_eq!(target(""), None);

        let dir = std::env::temp_dir().join(format!("pilot test {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("стр 1.html");
        std::fs::write(&file, "<p>").unwrap();
        let url = target(&file.to_string_lossy()).unwrap();
        assert!(url.starts_with("file:///") && url.ends_with("/%D1%81%D1%82%D1%80%201.html"), "{url}");
        assert!(!url.contains('\\'));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_urls() {
        assert_eq!(file_url(r"C:\a b\c#1.html"), "file:///C:/a%20b/c%231.html");
        assert_eq!(file_url(r"\\server\share\c.html"), "file://server/share/c.html");
    }
}
