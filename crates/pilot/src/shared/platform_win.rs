//! Win32: родитель для страниц, их положение, закрытие, фокус и шрифты.

use cef::*;
use std::path::{Path, PathBuf};
use std::ptr;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::{Dwm::DwmFlush, Gdi::ScreenToClient};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, SetFocus, VK_CAPITAL, VK_CONTROL, VK_F4, VK_MENU, VK_NUMLOCK,
    VK_RMENU, VK_SHIFT, VK_SPACE, VkKeyScanExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

fn hwnd(window: &Window) -> *mut core::ffi::c_void {
    let handle = window.window_handle().expect("window handle");
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => handle.hwnd.get() as *mut _,
        _ => unreachable!("not a Win32 window"),
    }
}

fn page_hwnd(browser: &Browser) -> Option<*mut core::ffi::c_void> {
    let handle = browser.host()?.window_handle().0;
    (!handle.is_null()).then_some(handle.cast())
}

pub fn parent_handle(window: &Window) -> sys::cef_window_handle_t {
    sys::HWND(hwnd(window).cast())
}

pub fn show_page(browser: &Browser, rect: &Rect) {
    let Some(page) = page_hwnd(browser) else {
        return;
    };
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    unsafe { SetWindowPos(page, ptr::null_mut(), rect.x, rect.y, rect.width, rect.height, flags) };
}

pub fn hide_page(browser: &Browser) {
    if let Some(page) = page_hwnd(browser) {
        unsafe { ShowWindow(page, SW_HIDE) };
    }
}

/// После `do_close`: CEF увидит разрушение окна и вызовет `on_before_close`.
pub fn destroy_page(browser: &Browser) {
    if let Some(page) = page_hwnd(browser) {
        unsafe { DestroyWindow(page) };
    }
}

/// Курсор в координатах окна (физические пиксели).
pub fn cursor_position(window: &Window) -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    let ok = unsafe { GetCursorPos(&mut point) != 0 && ScreenToClient(hwnd(window), &mut point) != 0 };
    ok.then_some((point.x, point.y))
}

/// Ждёт следующую композицию DWM: ровный шаг кадров анимации.
pub fn wait_for_compositor() {
    unsafe { DwmFlush() };
}

/// Забирает клавиатуру у страницы: без этого ввод идёт в дочернее окно CEF.
pub fn focus_shell(window: &Window) {
    unsafe { SetFocus(hwnd(window)) };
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
