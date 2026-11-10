//! Win32: окно-родитель для страниц, курсор, композитор, шрифты, клавиатура.

use cef::*;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmFlush, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, VK_CAPITAL, VK_CONTROL, VK_F4, VK_MENU, VK_NUMLOCK,
    VK_RMENU, VK_SHIFT, VK_SPACE, VkKeyScanExW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

pub fn hwnd(window: &Window) -> *mut core::ffi::c_void {
    let handle = window.window_handle().expect("window handle");
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => handle.hwnd.get() as *mut _,
        _ => unreachable!("not a Win32 window"),
    }
}

pub fn parent_handle(window: &Window) -> sys::cef_window_handle_t {
    sys::HWND(hwnd(window).cast())
}

/// Окно без полосы заголовка, как у Arc и Dia: она отдана интерфейсу. Невидимые рамки
/// изменения размера, тень, прилипание к краям экрана остаются системными.
pub fn hide_title_bar(window: &Window) {
    let hwnd = hwnd(window);
    set_transitions(hwnd, false);
    unsafe {
        SetWindowSubclass(hwnd, Some(frame_proc), 1, 0);
        let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, flags);
    }
}

thread_local! {
    /// Развернуть/восстановить от системы (двойной клик по заголовку, Win+↑, меню окна): окно
    /// меняет размер само, с переходом (`Shell::toggle_maximize`).
    static ON_MAXIMIZE: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    /// Окно тащат (системный цикл перемещения): `is_moving`, по окончании — обработчик.
    static MOVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ON_MOVE_END: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
    /// Верхняя строка интерфейса и её кнопки, клиентские физические пиксели.
    static CAPTION: std::cell::RefCell<Option<(egui::Rect, Vec<egui::Rect>)>> = const { std::cell::RefCell::new(None) };
}

/// Пустые места строки — заголовок окна для системы: тащить, двойной клик, меню окна, прилипание.
/// `None` — заголовка нет (полноэкранный режим).
pub fn set_caption(caption: Option<(egui::Rect, Vec<egui::Rect>)>) {
    CAPTION.with(|current| *current.borrow_mut() = caption);
}

/// Окно тащат за заголовок (и развёрнутое при этом встаёт в рамку, а на другом мониторе может
/// развернуться снова): страницу на это время не перестраиваем.
pub fn is_moving() -> bool {
    MOVING.with(std::cell::Cell::get)
}

pub fn on_move_end(handler: impl Fn() + 'static) {
    ON_MOVE_END.with(|current| *current.borrow_mut() = Some(Box::new(handler)));
}

pub fn on_maximize_request(handler: impl Fn() + 'static) {
    ON_MAXIMIZE.with(|current| *current.borrow_mut() = Some(Box::new(handler)));
}

/// Системная анимация окна (развернуть, восстановить, свернуть). Выключена: переходы рисуем мы, а
/// система запускает свою позже, асинхронно — выключить её только на время вызова нельзя, она
/// проиграется второй раз после нашей. Включаем только перед сворачиванием в панель задач.
fn set_transitions(hwnd: HWND, enabled: bool) {
    let disabled = i32::from(!enabled);
    unsafe {
        DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED as u32, (&disabled as *const i32).cast(), 4);
    }
}

/// Окно меняет размер само (развернуть, во весь экран): переход рисуем мы.
pub fn change_window(window: &Window, change: impl FnOnce()) {
    set_transitions(hwnd(window), false);
    change();
}

/// Свернуть в панель задач — с системной анимацией.
pub fn minimize(window: &Window) {
    set_transitions(hwnd(window), true);
    window.set_minimized(true);
}

/// Шторка (`Gfx::cover`) точно на `rect` (экран, физические пиксели): без фокуса, без скругления,
/// без анимации.
pub fn show_curtain(window: &Window, rect: egui::Rect) {
    let hwnd = hwnd(window);
    let corners = DWMWCP_DONOTROUND;
    // Иначе Windows 11 проигрывает анимацию появления и исчезновения окна — а на шторке тот же
    // кадр, и это выглядит как повтор нашего перехода.
    set_transitions(hwnd, false);
    unsafe {
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&corners as *const i32).cast(), 4);
        let (x, y) = (rect.min.x.round() as i32, rect.min.y.round() as i32);
        let (w, h) = (rect.width().round() as i32, rect.height().round() as i32);
        SetWindowPos(hwnd, HWND_TOP, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

pub fn hide_curtain(window: &Window) {
    unsafe { ShowWindow(hwnd(window), SW_HIDE) };
}

/// Клиентская область окна в рамке, каким оно станет после «восстановить», экран, физические пиксели.
pub fn restored_client_rect(window: &Window) -> Option<[i32; 4]> {
    let hwnd = hwnd(window);
    let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..unsafe { std::mem::zeroed() } };
    if unsafe { GetWindowPlacement(hwnd, &mut placement) } == 0 {
        return None;
    }
    // Место в рамке — в координатах рабочей области монитора, не экрана.
    let (monitor, work) = monitor_bounds(window)?;
    let (dx, dy) = (work[0] - monitor[0], work[1] - monitor[1]);
    let rect = placement.rcNormalPosition;
    let border = resize_border(hwnd);
    // Рамка — невидимые края слева, справа и снизу; сверху её нет (`WM_NCCALCSIZE`).
    Some([rect.left + dx + border, rect.top + dy, rect.right + dx - border, rect.bottom + dy - border])
}

fn in_caption(hwnd: HWND, x: i32, y: i32) -> bool {
    let mut point = POINT { x, y };
    if unsafe { ScreenToClient(hwnd, &mut point) } == 0 {
        return false;
    }
    let point = egui::pos2(point.x as f32 + 0.5, point.y as f32 + 0.5);
    CAPTION.with(|caption| {
        caption
            .borrow()
            .as_ref()
            .is_some_and(|(bar, holes)| bar.contains(point) && !holes.iter().any(|hole| hole.contains(point)))
    })
}

/// Обычное окно; во весь экран winit снимает рамку сам.
fn has_caption(hwnd: HWND) -> bool {
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION == WS_CAPTION }
}

fn is_zoomed(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd) != 0 }
}

/// Толщина рамки изменения размера, физические пиксели.
fn resize_border(hwnd: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

unsafe extern "system" fn frame_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let default = || unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    match msg {
        WM_NCCALCSIZE if wparam != 0 && has_caption(hwnd) => {
            let params = unsafe { &mut *(lparam as *mut NCCALCSIZE_PARAMS) };
            let top = params.rgrc[0].top;
            let result = default();
            // Сверху рамки нет. У развёрнутого окна края за экраном — отступаем и сверху.
            params.rgrc[0].top = top + if is_zoomed(hwnd) { resize_border(hwnd) } else { 0 };
            result
        }
        // Цикл перемещения идёт внутри обработки SC_MOVE и кончается, когда окно отпустили.
        WM_SYSCOMMAND if (wparam & 0xFFF0) as u32 == SC_MOVE => {
            MOVING.with(|moving| moving.set(true));
            let result = default();
            MOVING.with(|moving| moving.set(false));
            ON_MOVE_END.with(|handler| handler.borrow().as_ref().map(|handler| handler()));
            result
        }
        WM_SYSCOMMAND if has_caption(hwnd) && unsafe { IsIconic(hwnd) } == 0 => {
            let command = (wparam & 0xFFF0) as u32;
            if command == SC_MINIMIZE {
                set_transitions(hwnd, true);
            }
            let toggle = (command == SC_MAXIMIZE && !is_zoomed(hwnd)) || (command == SC_RESTORE && is_zoomed(hwnd));
            let handled = toggle && ON_MAXIMIZE.with(|handler| handler.borrow().as_ref().map(|handler| handler()).is_some());
            if handled { 0 } else { default() }
        }
        WM_NCHITTEST if has_caption(hwnd) => {
            let hit = default();
            if hit != HTCLIENT as LRESULT {
                return hit;
            }
            let (x, y) = (lparam as i16 as i32, (lparam >> 16) as i16 as i32);
            if !is_zoomed(hwnd) {
                // Верхняя рамка теперь внутри окна: её полоса тянет край, а не кликает в интерфейс.
                let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                unsafe { GetWindowRect(hwnd, &mut rect) };
                let border = resize_border(hwnd);
                if y < rect.top + border {
                    return if x < rect.left + 2 * border {
                        HTTOPLEFT
                    } else if x >= rect.right - 2 * border {
                        HTTOPRIGHT
                    } else {
                        HTTOP
                    } as LRESULT;
                }
            }
            if in_caption(hwnd, x, y) { HTCAPTION as LRESULT } else { hit }
        }
        _ => default(),
    }
}

/// Курсор в координатах окна (физические пиксели).
pub fn cursor_position(window: &Window) -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    let ok = unsafe { GetCursorPos(&mut point) != 0 && ScreenToClient(hwnd(window), &mut point) != 0 };
    ok.then_some((point.x, point.y))
}

/// Монитор окна и его рабочая область (без панели задач): x, y, ширина, высота в физических пикселях.
pub fn monitor_bounds(window: &Window) -> Option<([i32; 4], [i32; 4])> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..unsafe { std::mem::zeroed() } };
    let ok = unsafe {
        let monitor = MonitorFromWindow(hwnd(window), MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info) != 0
    };
    let bounds = |r: windows_sys::Win32::Foundation::RECT| [r.left, r.top, r.right - r.left, r.bottom - r.top];
    ok.then(|| (bounds(info.rcMonitor), bounds(info.rcWork)))
}

/// Ждёт следующую композицию DWM: ровный шаг кадров анимации.
pub fn wait_for_compositor() {
    unsafe { DwmFlush() };
}

/// Системный шрифт для письменности, которой нет во встроенных шрифтах egui.
pub fn fallback_font(c: char) -> PathBuf {
    let file = match u32::from(c) {
        0x0900..=0x0DFF => "Nirmala.ttc",
        0x0E00..=0x0EFF | 0x1780..=0x17FF => "LeelawUI.ttf",
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => "malgun.ttf",
        0x2E80..=0x2FFF | 0x3000..=0x312F | 0x3190..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF
        | 0x20000..=0x3FFFF => "msyh.ttc",
        0x2190..=0x2BFF => "seguisym.ttf",
        0x1F000..=0x1FAFF => "seguiemj.ttf",
        _ => "segoeui.ttf",
    };
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&windows).join("Fonts").join(file)
}

/// Профиль: `%LOCALAPPDATA%\Pilot`.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Pilot")
}

pub struct KeyMessage {
    pub event: KeyEvent,
    /// Alt+F4, Alt+Пробел: системе, а не странице.
    pub system_command: bool,
}

const EVENTFLAG_CAPS_LOCK_ON: u32 = 1;
const EVENTFLAG_NUM_LOCK_ON: u32 = 256;
const EVENTFLAG_IS_KEY_PAD: u32 = 512;
const EVENTFLAG_ALTGR_DOWN: u32 = 4096;
const EVENTFLAG_IS_REPEAT: u32 = 8192;
const KF_EXTENDED_BIT: isize = 1 << 24;

fn key_down(vk: u16) -> bool {
    unsafe { GetKeyState(i32::from(vk)) as u16 & 0x8000 != 0 }
}

fn key_toggled(vk: u16) -> bool {
    unsafe { GetKeyState(i32::from(vk)) & 1 != 0 }
}

/// Сообщение клавиатуры Windows → событие CEF, как `OsrWindowWin::OnKeyEvent` в cefclient.
/// Сообщение окну Chromium (инструменты разработчика — обычное окно со своей клавиатурой).
pub fn chromium_window(msg: *const core::ffi::c_void) -> bool {
    let msg = unsafe { &*(msg as *const MSG) };
    let mut name = [0u16; 32];
    let length = unsafe { GetClassNameW(GetAncestor(msg.hwnd, GA_ROOT), name.as_mut_ptr(), name.len() as i32) };
    let name = String::from_utf16_lossy(&name[..length.max(0) as usize]);
    name.starts_with("Cef") || name.starts_with("Chrome_")
}

pub fn key_message(msg: *const core::ffi::c_void) -> Option<KeyMessage> {
    let msg = unsafe { &*(msg as *const MSG) };
    let type_ = match msg.message {
        WM_KEYDOWN | WM_SYSKEYDOWN => KeyEventType::RAWKEYDOWN,
        WM_KEYUP | WM_SYSKEYUP => KeyEventType::KEYUP,
        WM_CHAR | WM_SYSCHAR => KeyEventType::CHAR,
        _ => return None,
    };
    let system = matches!(msg.message, WM_SYSKEYDOWN | WM_SYSKEYUP | WM_SYSCHAR);
    let code = msg.wParam as u16;
    let mut modifiers = 0;
    for (on, flag) in [
        (key_down(VK_SHIFT), super::osr::EVENTFLAG_SHIFT_DOWN),
        (key_down(VK_CONTROL), super::osr::EVENTFLAG_CONTROL_DOWN),
        (key_down(VK_MENU), super::osr::EVENTFLAG_ALT_DOWN),
        (key_toggled(VK_CAPITAL), EVENTFLAG_CAPS_LOCK_ON),
        (key_toggled(VK_NUMLOCK), EVENTFLAG_NUM_LOCK_ON),
        (msg.lParam & (1 << 30) != 0 && type_ != KeyEventType::KEYUP, EVENTFLAG_IS_REPEAT),
    ] {
        if on {
            modifiers |= flag;
        }
    }
    let extended = msg.lParam & KF_EXTENDED_BIT != 0;
    let keypad = match code {
        0x60..=0x6F | 0x90 | 0x0C => true,              // цифры и знаки цифрового блока, NumLock, Clear
        0x0D => extended,                                // Enter цифрового блока
        0x21..=0x28 | 0x2D | 0x2E => !extended,          // стрелки и Home/End/… без NumLock
        _ => false,
    };
    if keypad {
        modifiers |= EVENTFLAG_IS_KEY_PAD;
    }
    // AltGr приходит как Ctrl+Alt: для символа это не сочетание, а третий слой раскладки.
    if type_ == KeyEventType::CHAR && key_down(VK_RMENU) {
        let scan = unsafe { VkKeyScanExW(code, GetKeyboardLayout(0)) };
        if (scan >> 8) & 0xFF == (2 | 4) {
            modifiers &= !(super::osr::EVENTFLAG_CONTROL_DOWN | super::osr::EVENTFLAG_ALT_DOWN);
            modifiers |= EVENTFLAG_ALTGR_DOWN;
        }
    }
    let system_command = system && matches!(code, VK_F4 | VK_SPACE);
    Some(KeyMessage {
        event: KeyEvent {
            type_,
            modifiers,
            windows_key_code: i32::from(code),
            native_key_code: msg.lParam as i32,
            is_system_key: i32::from(system),
            ..Default::default()
        },
        system_command,
    })
}

pub fn translate_message(msg: *const core::ffi::c_void) {
    unsafe { TranslateMessage(msg as *const MSG) };
}

/// Системная папка «Загрузки» (её можно перенести — спрашиваем Windows, а не собираем путь).
pub fn downloads_dir() -> PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        match SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            Ok(path) => {
                let dir = PathBuf::from(String::from_utf16_lossy(path.as_wide()));
                windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const _));
                dir
            }
            Err(_) => std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Downloads"),
        }
    }
}

/// Открыть файл программой по умолчанию (как двойной щелчок в Проводнике).
pub fn open_path(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let file = wide(path.as_os_str());
    let verb = wide(std::ffi::OsStr::new("open"));
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

/// Ссылку не для браузера (`tg:`, `mailto:`…) — приложению, которое Windows для неё назначила.
pub fn open_external(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (file, verb) = (wide(url), wide("open"));
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

/// Проводник с выделенным файлом; файла нет — его папка.
pub fn show_in_folder(path: &Path) {
    use std::os::windows::process::CommandExt;
    let mut explorer = std::process::Command::new("explorer.exe");
    if path.exists() {
        explorer.raw_arg(format!("/select,\"{}\"", path.display()));
    } else if let Some(dir) = path.parent() {
        explorer.arg(dir);
    }
    let _ = explorer.spawn();
}

/// Окно выбора папки Windows поверх `window` (своим потоком: страницы не замирают). Ответ —
/// в `done`, из того потока; `None` — отменили.
pub fn pick_folder(window: &Window, title: &str, start: &Path, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    let owner = hwnd(window) as isize;
    let title = title.to_owned();
    let start = start.to_owned();
    std::thread::spawn(move || done(pick_folder_now(owner, &title, &start)));
}

fn pick_folder_now(owner: isize, title: &str, start: &Path) -> Option<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::core::HSTRING;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> windows::core::Result<PathBuf> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None) {
                let _ = dialog.SetFolder(&folder);
            }
            dialog.Show(Some(HWND(owner as *mut _)))?;
            let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let chosen = PathBuf::from(String::from_utf16_lossy(path.as_wide()));
            CoTaskMemFree(Some(path.0 as *const _));
            Ok(chosen)
        })();
        CoUninitialize();
        result.ok()
    }
}
