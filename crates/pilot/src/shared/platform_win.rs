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

/// Язык интерфейса Windows — русский (по нему выбирается язык Pilot «как в Windows»).
pub fn system_language_is_russian() -> bool {
    const LANG_RUSSIAN: u16 = 0x19;
    let language = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    language & 0x3ff == LANG_RUSSIAN
}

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

/// Optional ABI of Pilot's experimental CEF build. Stock CEF has no such exports.
pub struct ExtensionWindows {
    window: unsafe extern "C" fn(u64, i32, i32),
    tab: unsafe extern "C" fn(i32, u64, i32, i32, i32),
    popup: Option<unsafe extern "C" fn(u64, i32)>,
}

type ExtensionItem = unsafe extern "C" fn(*mut core::ffi::c_void, *const core::ffi::c_char, *const core::ffi::c_char);
type ListExtensionActions = unsafe extern "C" fn(i32, *mut core::ffi::c_void, ExtensionItem);
type ClickExtensionAction = unsafe extern "C" fn(i32, *const core::ffi::c_char, *mut core::ffi::c_void, ExtensionItem);
type ExtensionInstallDone = unsafe extern "C" fn(u64, i32, *const core::ffi::c_char);
type InstallExtension = unsafe extern "C" fn(i32, *const core::ffi::c_char, u64, ExtensionInstallDone);
type ExtensionInstallCallbacks = std::collections::HashMap<u64, Box<dyn FnOnce(bool)>>;
type CreateExtensionTab = unsafe extern "C" fn(u64, i32, *const core::ffi::c_char, i32, i32, i32, i32) -> i32;
type SetExtensionTabCreator = unsafe extern "C" fn(CreateExtensionTab);

thread_local! {
    static EXTENSION_INSTALLS: std::cell::RefCell<ExtensionInstallCallbacks> = Default::default();
    static EXTENSION_ENGINE: std::cell::RefCell<std::sync::Weak<super::engine::Engine>> = Default::default();
}

pub fn register_extension_tab_creator(engine: &std::sync::Arc<super::engine::Engine>) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    unsafe extern "C" fn create(
        window: u64, source: i32, url: *const core::ffi::c_char, index: i32,
        active: i32, pinned: i32, focused: i32,
    ) -> i32 {
        if url.is_null() {
            return 0;
        }
        // SAFETY: the bridge passes a NUL-terminated URL valid during this call.
        let Ok(url) = (unsafe { std::ffi::CStr::from_ptr(url) }).to_str() else {
            return 0;
        };
        let engine = EXTENSION_ENGINE.with(|slot| slot.borrow().upgrade());
        engine.and_then(|engine| {
            engine.create_extension_tab(
                window, source, url, usize::try_from(index).ok(), active != 0, pinned != 0, focused != 0,
            )
        }).unwrap_or(0)
    }

    let lib: Vec<u16> = "libcef.dll\0".encode_utf16().collect();
    // SAFETY: CEF is initialized; the versioned export calls the callback on the UI thread.
    unsafe {
        let module = GetModuleHandleW(lib.as_ptr());
        if module.is_null() {
            return;
        }
        if let Some(set_creator) = GetProcAddress(module, c"pilot_extension_create_tab_v1".as_ptr().cast()) {
            EXTENSION_ENGINE.with(|slot| *slot.borrow_mut() = std::sync::Arc::downgrade(engine));
            std::mem::transmute::<_, SetExtensionTabCreator>(set_creator)(create);
        }
    }
}

/// Separate capability: older Pilot CEF builds may only support window snapshots.
pub struct ExtensionActions {
    list: ListExtensionActions,
    click: Option<ClickExtensionAction>,
    install: Option<InstallExtension>,
}

impl ExtensionActions {
    pub fn get() -> Option<&'static Self> {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        static API: std::sync::OnceLock<Option<ExtensionActions>> = std::sync::OnceLock::new();
        API.get_or_init(|| {
            let lib: Vec<u16> = "libcef.dll\0".encode_utf16().collect();
            // SAFETY: CEF holds the module, and the versioned export has this signature.
            unsafe {
                let module = GetModuleHandleW(lib.as_ptr());
                if module.is_null() {
                    return None;
                }
                let list = GetProcAddress(module, c"pilot_extension_actions_v1".as_ptr().cast())?;
                let click = GetProcAddress(module, c"pilot_extension_click_v1".as_ptr().cast());
                let install = GetProcAddress(module, c"pilot_extension_install_v1".as_ptr().cast());
                Some(Self {
                    list: std::mem::transmute::<_, ListExtensionActions>(list),
                    click: click.map(|entry| std::mem::transmute::<_, ClickExtensionAction>(entry)),
                    install: install.map(|entry| std::mem::transmute::<_, InstallExtension>(entry)),
                })
            }
        }).as_ref()
    }

    pub fn list(&self, browser: &Browser) -> Vec<(String, String)> {
        let mut items: Vec<(String, String)> = Vec::new();
        // SAFETY: called on the CEF UI thread. The bridge does not retain the callback or context.
        unsafe { (self.list)(browser.identifier(), std::ptr::from_mut(&mut items).cast(), append_extension_item) }
        items.sort_by(|(id1, name1), (id2, name2)| name1.cmp(name2).then_with(|| id1.cmp(id2)));
        items
    }

    pub fn click(&self, browser: &Browser, id: &str) -> Option<(String, String)> {
        let click = self.click?;
        let id = std::ffi::CString::new(id).ok()?;
        let mut popup: Vec<(String, String)> = Vec::new();
        // SAFETY: called on the CEF UI thread. The bridge invokes the callback synchronously
        // only if the action has a popup; otherwise it handles the click itself.
        unsafe { click(browser.identifier(), id.as_ptr(), std::ptr::from_mut(&mut popup).cast(), append_extension_item) }
        popup.pop()
    }

    pub fn can_install(&self) -> bool {
        self.install.is_some()
    }

    pub fn install(&self, browser: &Browser, id: &str, window: u64, done: impl FnOnce(bool) + 'static) {
        let Some(install) = self.install else { return };
        let Ok(id) = std::ffi::CString::new(id) else { return };
        let inserted = EXTENSION_INSTALLS.with(|pending| {
            use std::collections::hash_map::Entry;
            if let Entry::Vacant(slot) = pending.borrow_mut().entry(window) {
                slot.insert(Box::new(done));
                true
            } else {
                false
            }
        });
        unsafe extern "C" fn complete(window: u64, success: i32, _error: *const core::ffi::c_char) {
            if let Some(done) = EXTENSION_INSTALLS.with(|pending| pending.borrow_mut().remove(&window)) {
                done(success != 0);
            }
        }
        if inserted {
            // SAFETY: called on CEF's UI thread. CEF copies the ID and completes on the same
            // thread; it never receives the Rust closure or a pointer to it.
            unsafe { install(browser.identifier(), id.as_ptr(), window, complete) }
        }
    }
}

unsafe extern "C" fn append_extension_item(
    context: *mut core::ffi::c_void,
    key: *const core::ffi::c_char,
    name: *const core::ffi::c_char,
) {
    if key.is_null() || name.is_null() {
        return;
    }
    // SAFETY: both synchronous bridge functions pass back our Vec pointer and two
    // NUL-terminated strings valid for the duration of this callback.
    unsafe {
        let items = &mut *context.cast::<Vec<(String, String)>>();
        let key = std::ffi::CStr::from_ptr(key).to_string_lossy().into_owned();
        let name = std::ffi::CStr::from_ptr(name).to_string_lossy().into_owned();
        items.push((key, name));
    }
}

impl ExtensionWindows {
    pub fn get() -> Option<&'static Self> {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        static API: std::sync::OnceLock<Option<ExtensionWindows>> = std::sync::OnceLock::new();
        API.get_or_init(|| {
            let lib: Vec<u16> = "libcef.dll\0".encode_utf16().collect();
            // SAFETY: CEF already holds the module for the lifetime of the shell. The
            // versioned exports have these signatures in scripts/setup/cef/pilot_extensions.inc.
            unsafe {
                let module = GetModuleHandleW(lib.as_ptr());
                if module.is_null() { return None; }
                let window = GetProcAddress(module, c"pilot_extension_window_v1".as_ptr().cast())?;
                let tab = GetProcAddress(module, c"pilot_extension_tab_v1".as_ptr().cast())?;
                let popup = GetProcAddress(module, c"pilot_extension_popup_v1".as_ptr().cast());
                Some(Self {
                    window: std::mem::transmute(window),
                    tab: std::mem::transmute(tab),
                    popup: popup.map(|entry| std::mem::transmute(entry)),
                })
            }
        }).as_ref()
    }

    pub fn publish(&self, serial: u64, focused: bool, private: bool, tabs: impl Iterator<Item = (i32, bool, bool)>) {
        // SAFETY: Shell calls this on CEF's UI thread with a complete window snapshot.
        unsafe {
            (self.window)(serial, i32::from(focused), i32::from(private));
            for (index, (id, active, pinned)) in tabs.enumerate() {
                (self.tab)(id, serial, index as i32, i32::from(active), i32::from(pinned));
            }
        }
    }

    pub fn remove(&self, serial: u64) {
        // SAFETY: Shell calls this on CEF's UI thread as it closes the window.
        unsafe { (self.window)(serial, 0, -1) }
    }

    pub fn link_popup(&self, serial: u64, browser: &Browser) {
        if let Some(popup) = self.popup {
            // SAFETY: called on CEF's UI thread with the popup's live browser ID.
            unsafe { popup(serial, browser.identifier()) }
        }
    }
}

/// Window icon for Alt+Tab and the taskbar, from pilot.exe resources. winit looks in its own
/// module, which is pilot.dll and has no icon; without WM_SETICON Windows draws a blank program
/// icon. Icons live as long as the process.
pub fn set_app_icon(window: &Window) {
    set_window_icon(hwnd(window));
}

/// Name of the exe's first icon group. Its ID varies: `stamp-exe.ps1` writes 1, while `rcedit` in
/// CI replaces bootstrap.exe's icon in place, which is 32512 in CEF 158.
enum IconName {
    Id(usize),
    Text(Vec<u16>),
}

fn app_icon_name(exe: windows_sys::Win32::Foundation::HMODULE) -> Option<IconName> {
    use windows_sys::Win32::System::LibraryLoader::EnumResourceNamesW;
    unsafe extern "system" fn first(
        _module: windows_sys::Win32::Foundation::HMODULE,
        _kind: windows_sys::core::PCWSTR,
        name: windows_sys::core::PCWSTR,
        found: isize,
    ) -> windows_sys::core::BOOL {
        let found = unsafe { &mut *(found as *mut Option<IconName>) };
        *found = Some(if (name as usize) >> 16 == 0 {
            IconName::Id(name as usize)
        } else {
            // SAFETY: the name string is valid until the callback returns, so copy it.
            let len = (0..).take_while(|&i| unsafe { *name.add(i) } != 0).count();
            let mut text = unsafe { std::slice::from_raw_parts(name, len) }.to_vec();
            text.push(0);
            IconName::Text(text)
        });
        0
    }
    let mut found: Option<IconName> = None;
    // RT_GROUP_ICON. Enumeration stops at the first group (the callback returns 0).
    unsafe { EnumResourceNamesW(exe, 14 as _, Some(first), &mut found as *mut _ as isize) };
    found
}

fn set_window_icon(hwnd: HWND) {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    thread_local! {
        static APP_ICONS: std::cell::RefCell<std::collections::HashMap<i32, HICON>> = Default::default();
        static ICON_NAME: Option<IconName> = app_icon_name(unsafe { GetModuleHandleW(std::ptr::null()) });
    }
    unsafe {
        let exe = GetModuleHandleW(std::ptr::null());
        let dpi = GetDpiForWindow(hwnd);
        for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let side = GetSystemMetricsForDpi(metric, dpi);
            let icon = APP_ICONS.with(|icons| {
                *icons.borrow_mut().entry(side).or_insert_with(|| {
                    ICON_NAME.with(|name| match name {
                        Some(IconName::Id(id)) => LoadImageW(exe, *id as _, IMAGE_ICON, side, side, LR_DEFAULTCOLOR),
                        Some(IconName::Text(text)) => LoadImageW(exe, text.as_ptr(), IMAGE_ICON, side, side, LR_DEFAULTCOLOR),
                        None => std::ptr::null_mut(),
                    })
                })
            });
            if icon.is_null() {
                crate::log!("window icon: not in pilot.exe");
                return;
            }
            SendMessageW(hwnd, WM_SETICON, kind as WPARAM, icon as LPARAM);
        }
    }
}

/// A CEF Views window cannot take a winit window as its parent through CEF.
/// Give the top-level HWND a Win32 owner before it becomes visible.
pub fn set_popup_owner(popup: sys::cef_window_handle_t, owner: HWND) {
    let hwnd: HWND = popup.0.cast();
    if !hwnd.is_null() {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner as isize); }
        set_window_icon(hwnd);
    }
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

#[derive(Default)]
struct FrameState {
    on_maximize: Option<Box<dyn Fn()>>,
    on_move_end: Option<Box<dyn Fn()>>,
    moving: bool,
    caption: Option<(egui::Rect, Vec<egui::Rect>)>,
}

thread_local! {
    static FRAMES: std::cell::RefCell<std::collections::HashMap<HWND, FrameState>> = Default::default();
}

/// Пустые места строки — заголовок окна для системы: тащить, двойной клик, меню окна, прилипание.
/// `None` — заголовка нет (полноэкранный режим).
pub fn set_caption(window: &Window, caption: Option<(egui::Rect, Vec<egui::Rect>)>) {
    FRAMES.with(|all| all.borrow_mut().entry(hwnd(window)).or_default().caption = caption);
}

/// Окно тащат за заголовок (и развёрнутое при этом встаёт в рамку, а на другом мониторе может
/// развернуться снова): страницу на это время не перестраиваем.
pub fn is_moving(window: &Window) -> bool {
    FRAMES.with(|all| all.borrow().get(&hwnd(window)).is_some_and(|state| state.moving))
}

pub fn on_move_end(window: &Window, handler: impl Fn() + 'static) {
    FRAMES.with(|all| all.borrow_mut().entry(hwnd(window)).or_default().on_move_end = Some(Box::new(handler)));
}

pub fn on_maximize_request(window: &Window, handler: impl Fn() + 'static) {
    FRAMES.with(|all| all.borrow_mut().entry(hwnd(window)).or_default().on_maximize = Some(Box::new(handler)));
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

/// Открыт ли уже Pilot с этой папкой Chromium (`root_cache_path`): его окно-приёмник запусков —
/// по нему же второй экземпляр Chromium находит первый. Не нашли, а он есть — не беда: Chromium
/// проверит сам, только позже.
pub fn instance_running(cef_root: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let class = wide(std::ffi::OsStr::new("Chrome_MessageWindow"));
    let title = wide(cef_root.as_os_str());
    !unsafe { FindWindowExW(HWND_MESSAGE, std::ptr::null_mut(), class.as_ptr(), title.as_ptr()) }.is_null()
}

/// Версия Pilot — из сведений о файле `pilot.exe` (`stamp-exe.ps1`), напр. `0.0.1-dev.20261115.1200`.
pub fn app_version() -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let exe = std::env::current_exe().ok()?;
    let path: Vec<u16> = exe.to_string_lossy().encode_utf16().chain([0]).collect();
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut()) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let key: Vec<u16> = "\\StringFileInfo\\040904B0\\ProductVersion".encode_utf16().chain([0]).collect();
    let mut value = std::ptr::null_mut();
    let mut chars = 0u32;
    if unsafe { VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut value, &mut chars) } == 0 || value.is_null() {
        return None;
    }
    // SAFETY: строка UTF-16 из `data` длиной `chars` (с нулём на конце).
    let text = unsafe { std::slice::from_raw_parts(value as *const u16, chars as usize) };
    let text = String::from_utf16_lossy(text).trim_end_matches('\0').trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Pilot поставлен установщиком (рядом его деинсталлятор), а не сборка разработчика.
pub fn installed() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.with_file_name("unins000.exe").is_file())
}

/// Идёт установка Pilot (`SetupMutex` в `installer/pilot.iss`): файлы меняются, запускаться нельзя.
pub fn setup_running() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let name: Vec<u16> = "PilotSetup".encode_utf16().chain([0]).collect();
    let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    unsafe { CloseHandle(handle) };
    true
}

/// Окно — вперёд, из свёрнутого тоже: Pilot запустили ещё раз или отдали ему ссылку.
pub fn bring_to_front(window: &Window) {
    let hwnd = hwnd(window);
    unsafe {
        if IsIconic(hwnd) != 0 {
            set_transitions(hwnd, true);
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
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
    FRAMES.with(|all| {
        all.borrow().get(&hwnd).and_then(|state| state.caption.as_ref())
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
        WM_NCDESTROY => {
            FRAMES.with(|all| all.borrow_mut().remove(&hwnd));
            default()
        }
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
            FRAMES.with(|all| all.borrow_mut().entry(hwnd).or_default().moving = true);
            let result = default();
            FRAMES.with(|all| {
                if let Some(state) = all.borrow_mut().get_mut(&hwnd) {
                    state.moving = false;
                    if let Some(handler) = &state.on_move_end { handler(); }
                }
            });
            result
        }
        WM_SYSCOMMAND if has_caption(hwnd) && unsafe { IsIconic(hwnd) } == 0 => {
            let command = (wparam & 0xFFF0) as u32;
            if command == SC_MINIMIZE {
                set_transitions(hwnd, true);
            }
            let toggle = (command == SC_MAXIMIZE && !is_zoomed(hwnd)) || (command == SC_RESTORE && is_zoomed(hwnd));
            let handled = toggle && FRAMES.with(|all| all.borrow().get(&hwnd)
                .and_then(|state| state.on_maximize.as_ref()).map(|handler| handler()).is_some());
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
    pub hwnd: usize,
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
        hwnd: msg.hwnd as usize,
        event: KeyEvent {
            type_,
            modifiers,
            windows_key_code: i32::from(code),
            native_key_code: native_key_code(msg.lParam),
            is_system_key: i32::from(system),
            ..Default::default()
        },
        system_command,
    })
}

/// Chromium derives `KeyboardEvent.code` from `native_key_code` as a Windows scan code
/// (bits 16-23 of `lParam`, extended keys with the 0xE0 prefix). The raw `lParam` matches
/// no key, so pages got an empty `code` and shortcuts keyed on it (Foundry VTT) did nothing.
fn native_key_code(lparam: isize) -> i32 {
    let scan = ((lparam >> 16) & 0xFF) as i32;
    if lparam & KF_EXTENDED_BIT != 0 { scan | 0xE000 } else { scan }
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

/// Окно сертификата Windows поверх `window` (своим потоком): сертификат сайта первым, за ним
/// выдавшие (DER) — по ним Windows строит цепочку, даже если промежуточных нет в системе.
pub fn show_certificate(window: &Window, chain: Vec<Vec<u8>>, title: &str) {
    let owner = hwnd(window) as isize;
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    std::thread::spawn(move || {
        use windows_sys::Win32::Security::Cryptography::UI::CryptUIDlgViewContext;
        use windows_sys::Win32::Security::Cryptography::{
            CERT_CONTEXT, CERT_STORE_ADD_ALWAYS, CERT_STORE_CERTIFICATE_CONTEXT, CERT_STORE_PROV_MEMORY, CertAddEncodedCertificateToStore,
            CertCloseStore, CertFreeCertificateContext, CertOpenStore, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
        };
        let encoding = X509_ASN_ENCODING | PKCS_7_ASN_ENCODING;
        // SAFETY: хранилище в памяти и контекст сертификата живут до закрытия ниже; DER — наши
        // буферы, длина из них же.
        unsafe {
            let store = CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, std::ptr::null());
            if store.is_null() {
                return;
            }
            let mut leaf: *mut CERT_CONTEXT = std::ptr::null_mut();
            for (index, der) in chain.iter().enumerate() {
                let out = if index == 0 { &mut leaf as *mut _ } else { std::ptr::null_mut() };
                CertAddEncodedCertificateToStore(store, encoding, der.as_ptr(), der.len() as u32, CERT_STORE_ADD_ALWAYS, out);
            }
            if !leaf.is_null() {
                CryptUIDlgViewContext(CERT_STORE_CERTIFICATE_CONTEXT, leaf.cast(), owner as _, title.as_ptr(), 0, std::ptr::null());
                CertFreeCertificateContext(leaf);
            }
            CertCloseStore(store, 0);
        }
    });
}

/// Вид файла в окнах «Открыть» и «Сохранить как»: название и расширение без точки.
#[derive(Clone, Copy)]
pub struct FileKind {
    pub name: super::i18n::Text,
    pub ext: &'static str,
}

pub const TEXT_FILE: FileKind = FileKind { name: super::i18n::Text::new("Текстовый файл (*.txt)", "Text file (*.txt)"), ext: "txt" };
pub const CSV_FILE: FileKind = FileKind { name: super::i18n::Text::new("Таблица CSV (*.csv)", "CSV table (*.csv)"), ext: "csv" };

/// Окно «Сохранить как» Windows поверх `window` (своим потоком): папка `start`, имя `name`,
/// только `.txt`. Ответ — в `done`, из того потока; `None` — отменили.
pub fn save_text_file(window: &Window, title: &str, start: &Path, name: &str, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    save_file(window, title, start, name, TEXT_FILE, done);
}

/// Окно «Сохранить как» для файла вида `kind`.
pub fn save_file(window: &Window, title: &str, start: &Path, name: &str, kind: FileKind, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    let owner = hwnd(window) as isize;
    // Тесты вне экрана (`PILOT_TEST_OFFSCREEN`): окно Windows всё равно вышло бы на экран —
    // путь берём из `PILOT_TEST_SAVE_TO`.
    if let Some(path) = test_path("PILOT_TEST_SAVE_TO") {
        return done(Some(path));
    }
    let (title, start, name) = (title.to_owned(), start.to_owned(), name.to_owned());
    std::thread::spawn(move || done(file_dialog_now(owner, &title, &start, Some(&name), kind)));
}

/// Окно «Открыть» Windows для файла вида `kind` (своим потоком). Тесты вне экрана — путь из
/// `PILOT_TEST_OPEN`.
pub fn open_file(window: &Window, title: &str, start: &Path, kind: FileKind, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    let owner = hwnd(window) as isize;
    if let Some(path) = test_path("PILOT_TEST_OPEN") {
        return done(Some(path));
    }
    let (title, start) = (title.to_owned(), start.to_owned());
    std::thread::spawn(move || done(file_dialog_now(owner, &title, &start, None, kind)));
}

fn test_path(variable: &str) -> Option<PathBuf> {
    let offscreen = std::env::var_os("PILOT_TEST_OFFSCREEN").is_some_and(|value| value == "1");
    offscreen.then(|| std::env::var_os(variable).map(PathBuf::from)).flatten()
}

/// `save` — имя для «Сохранить как»; `None` — окно «Открыть».
fn file_dialog_now(owner: isize, title: &str, start: &Path, save: Option<&str>, kind: FileKind) -> Option<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileOpenDialog, FileSaveDialog, IFileDialog, IShellItem,
        SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    };
    use windows::core::{HSTRING, PCWSTR};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> windows::core::Result<PathBuf> {
            let dialog: IFileDialog = match save {
                Some(_) => CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?,
                None => CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?,
            };
            let extra = if save.is_some() { FOS_OVERWRITEPROMPT } else { FOS_FILEMUSTEXIST };
            dialog.SetOptions(dialog.GetOptions()? | extra | FOS_FORCEFILESYSTEM)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            let (name, spec, ext) = (HSTRING::from(kind.name.get()), HSTRING::from(format!("*.{}", kind.ext)), HSTRING::from(kind.ext));
            let types = [COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(spec.as_ptr()) }];
            dialog.SetFileTypes(&types)?;
            dialog.SetDefaultExtension(&ext)?;
            if let Some(file) = save {
                dialog.SetFileName(&HSTRING::from(file))?;
            }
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

/// Дополнительный ключ DPAPI: чужая программа той же учётной записи без него файл не откроет
/// одним `CryptUnprotectData` вслепую (защита от случайного, не от целевой атаки).
const PROTECT_ENTROPY: &[u8] = b"Pilot passwords v1";

/// Зашифровать для текущей учётной записи Windows (DPAPI, как ключ паролей Chrome).
pub fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    dpapi(plain, true)
}

pub fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
    dpapi(sealed, false)
}

fn dpapi(input: &[u8], seal: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
    let blob = |bytes: &[u8]| CRYPT_INTEGER_BLOB { cbData: bytes.len() as u32, pbData: bytes.as_ptr() as *mut u8 };
    let (data, entropy) = (blob(input), blob(PROTECT_ENTROPY));
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: входные буферы живы на время вызова и только читаются; выход выделяет система,
    // освобождаем `LocalFree` после копирования.
    unsafe {
        let ok = if seal {
            CryptProtectData(&data, std::ptr::null(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&data, std::ptr::null_mut(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 || out.pbData.is_null() {
            return None;
        }
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        std::ptr::write_bytes(out.pbData, 0, out.cbData as usize);
        LocalFree(out.pbData as _);
        Some(result)
    }
}

/// Подтвердить, что за компьютером владелец учётной записи: Windows Hello (PIN, лицо, палец);
/// без него — пароль Windows (так же делает Chrome перед показом паролей). Своим потоком,
/// ответ — в `done`.
pub fn verify_user(window: &Window, message: &str, done: impl FnOnce(bool) + Send + 'static) {
    let owner = hwnd(window) as isize;
    // Тесты без рук: только в отладочной сборке.
    if cfg!(debug_assertions) && std::env::var_os("PILOT_TEST_VERIFY").is_some_and(|value| value == "1") {
        return done(true);
    }
    let message = message.to_owned();
    std::thread::spawn(move || {
        let verified = match verify_hello(owner, &message) {
            Some(verified) => verified,
            None => verify_password(owner, &message),
        };
        done(verified);
    });
}

/// `None` — Windows Hello не настроен или недоступен: спросить пароль.
fn verify_hello(owner: isize, message: &str) -> Option<bool> {
    use windows::Security::Credentials::UI::{UserConsentVerificationResult as Result, UserConsentVerifier};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    use windows_future::IAsyncOperation;
    // SAFETY: COM этого потока; окно-владелец живо, пока открыт Pilot.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = (|| -> windows::core::Result<Result> {
            let interop = windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
            let operation: IAsyncOperation<Result> =
                interop.RequestVerificationForWindowAsync(HWND(owner as *mut _), &windows::core::HSTRING::from(message))?;
            operation.join()
        })();
        CoUninitialize();
        match result {
            Ok(Result::Verified) => Some(true),
            Ok(Result::Canceled | Result::RetriesExhausted) => Some(false),
            Ok(other) => {
                crate::log!("passwords: Windows Hello unavailable ({}), asking for the Windows password", other.0);
                None
            }
            Err(error) => {
                crate::log!("passwords: Windows Hello failed ({error}), asking for the Windows password");
                None
            }
        }
    }
}

/// Пароль (или PIN, смарт-карта) учётной записи в окне Windows; проверка — входом через LSA и
/// сверкой SID с текущим: в окне можно выбрать и чужую учётную запись. Пароля у учётной записи
/// нет — пропускаем, как Chrome.
fn verify_password(owner: isize, message: &str) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCOUNT_RESTRICTION, GetLastError, HANDLE, LUID};
    use windows_sys::Win32::Security::Authentication::Identity::{
        GetUserNameExW, LSA_STRING, LsaConnectUntrusted, LsaDeregisterLogonProcess, LsaFreeReturnBuffer, LsaLogonUser, NameSamCompatible,
        SECURITY_LOGON_TYPE,
    };
    use windows_sys::Win32::Security::Credentials::{CREDUI_INFOW, CREDUIWIN_ENUMERATE_CURRENT_USER, CredUIPromptForWindowsCredentialsW};
    use windows_sys::Win32::Security::{AllocateLocallyUniqueId, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, LogonUserW, QUOTA_LIMITS, TOKEN_SOURCE};
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // SAFETY: все буферы живут до конца вызовов; описатели закрываются здесь же.
    unsafe {
        let mut name = [0u16; 514];
        let mut length = name.len() as u32;
        if !GetUserNameExW(NameSamCompatible, name.as_mut_ptr(), &mut length) {
            return false;
        }
        let full = String::from_utf16_lossy(&name[..length as usize]);
        let user = full.rsplit_once('\\').map_or(full.as_str(), |(_, user)| user);
        // Пустой ли пароль — раз за запуск: неудачная попытка входа идёт в счёт блокировки.
        static BLANK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let blank = *BLANK.get_or_init(|| {
            let (user_w, dot, empty) = (wide(user), wide("."), wide(""));
            let mut token: HANDLE = std::ptr::null_mut();
            if LogonUserW(user_w.as_ptr(), dot.as_ptr(), empty.as_ptr(), LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, &mut token) != 0 {
                CloseHandle(token);
                return true;
            }
            // Так Windows отвечает на вход без пароля, когда такие входы разрешены только у экрана.
            GetLastError() == ERROR_ACCOUNT_RESTRICTION
        });
        if blank {
            return true;
        }
        let Some(current) = token_sid(None) else {
            return false;
        };
        let mut lsa: HANDLE = std::ptr::null_mut();
        if LsaConnectUntrusted(&mut lsa) != 0 {
            return false;
        }
        let (text, caption) = (wide(message), wide("Pilot"));
        let info = CREDUI_INFOW {
            cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32,
            hwndParent: owner as _,
            pszMessageText: text.as_ptr(),
            pszCaptionText: caption.as_ptr(),
            hbmBanner: std::ptr::null_mut(),
        };
        let mut error = 0;
        let mut verified = false;
        for _ in 0..3 {
            let (mut package, mut buffer, mut size) = (0u32, std::ptr::null_mut(), 0u32);
            error = CredUIPromptForWindowsCredentialsW(
                &info, error, &mut package, std::ptr::null(), 0, &mut buffer, &mut size, std::ptr::null_mut(), CREDUIWIN_ENUMERATE_CURRENT_USER,
            );
            if error != 0 {
                break;
            }
            let origin_name = b"Pilot\0";
            let origin = LSA_STRING { Length: 5, MaximumLength: 6, Buffer: origin_name.as_ptr() as *mut u8 };
            let mut source = TOKEN_SOURCE { SourceName: [b'P' as i8, b'i' as i8, b'l' as i8, b'o' as i8, b't' as i8, 0, 0, 0], SourceIdentifier: LUID { LowPart: 0, HighPart: 0 } };
            AllocateLocallyUniqueId(&mut source.SourceIdentifier);
            let (mut profile, mut profile_size, mut luid) = (std::ptr::null_mut(), 0u32, LUID { LowPart: 0, HighPart: 0 });
            let (mut logon, mut quotas, mut substatus): (HANDLE, QUOTA_LIMITS, i32) = (std::ptr::null_mut(), std::mem::zeroed(), 0);
            let status = LsaLogonUser(
                lsa, &origin, SECURITY_LOGON_TYPE::Interactive, package, buffer, size, std::ptr::null(), &source, &mut profile,
                &mut profile_size, &mut luid, &mut logon, &mut quotas, &mut substatus,
            );
            std::ptr::write_bytes(buffer as *mut u8, 0, size as usize);
            CoTaskMemFree(buffer);
            if !profile.is_null() {
                LsaFreeReturnBuffer(profile);
            }
            if status == 0 {
                verified = token_sid(Some(logon)).is_some_and(|sid| sid == current);
                CloseHandle(logon);
            }
            if verified {
                break;
            }
            error = windows_sys::Win32::Foundation::ERROR_LOGON_FAILURE;
        }
        LsaDeregisterLogonProcess(lsa);
        verified
    }
}

/// SID пользователя маркера (`None` — своего процесса) байтами: для сравнения.
fn token_sid(token: Option<windows_sys::Win32::Foundation::HANDLE>) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: буфер под `TOKEN_USER` нужного размера; SID внутри него читаем до освобождения.
    unsafe {
        let (handle, own) = match token {
            Some(token) => (token, false),
            None => {
                let mut own: HANDLE = std::ptr::null_mut();
                if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut own) == 0 {
                    return None;
                }
                (own, true)
            }
        };
        let mut size = 0u32;
        GetTokenInformation(handle, TokenUser, std::ptr::null_mut(), 0, &mut size);
        let mut buffer = vec![0u64; (size as usize).div_ceil(8).max(1)];
        let ok = GetTokenInformation(handle, TokenUser, buffer.as_mut_ptr() as *mut _, size, &mut size) != 0;
        let sid = ok.then(|| {
            let user = &*(buffer.as_ptr() as *const TOKEN_USER);
            std::slice::from_raw_parts(user.User.Sid as *const u8, GetLengthSid(user.User.Sid) as usize).to_vec()
        });
        if own {
            CloseHandle(handle);
        }
        sid
    }
}

#[cfg(test)]
mod tests {
    use super::native_key_code;

    #[test]
    fn native_key_code_is_scan_code() {
        // WM_KEYDOWN lParam: repeat count 1, scan code in bits 16-23, bit 24 = extended key.
        assert_eq!(native_key_code(0x0039_0001), 0x39); // Space
        assert_eq!(native_key_code(0x001E_0001), 0x1E); // A
        assert_eq!(native_key_code(0x0148_0001), 0xE048); // Arrow Up (extended)
        // WM_KEYUP sets bits 30-31; they must not leak into the code.
        assert_eq!(native_key_code(0xC039_0001_u32 as i32 as isize), 0x39);
    }
}
