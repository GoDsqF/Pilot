//! Перетаскивание через OLE (Windows): файлы, ссылки и текст из других программ — на страницу,
//! ссылки на сайдбар — новой вкладкой; со страницы — в любое место, в т.ч. на неё же.
//! Как `DropTargetWin` в cefclient, но объект данных — готовый из оболочки (`SHCreateDataObject`).

use super::engine::{Command, Engine, MAX_PANES, TabId, is_web_url};
use super::osr::{self, Osr};
use cef::*;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HGLOBAL, HWND, POINT, POINTL,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
    DoDragDrop, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, MK_ALT, OleInitialize,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{
    BHID_DataObject, DragQueryFileW, HDROP, IShellItem, SHCreateDataObject, SHCreateItemFromParsingName,
    SHDoDragDrop,
};
use windows::core::{BOOL, HRESULT, HSTRING, Ref, Result, implement, w};
use winit::window::Window;

const DRAG_OPERATION_COPY: i32 = 1;
const DRAG_OPERATION_LINK: i32 = 2;
const DRAG_OPERATION_MOVE: i32 = 16;
/// Шаг насоса CEF и перерисовки, пока идёт своё перетаскивание (модальный цикл OLE).
const DRAG_TICK_MS: u32 = 8;

/// Где страницы (активная или панели разделения) и сайдбар на последнем кадре: точки egui.
#[derive(Clone, Copy)]
pub struct Zone {
    pub panes: [Option<(TabId, egui::Rect)>; MAX_PANES],
    pub sidebar: Option<egui::Rect>,
    pub scale: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Over {
    Nothing,
    /// Страница этой вкладки.
    Page(TabId),
    Sidebar,
}

struct Shared {
    hwnd: HWND,
    engine: Arc<Engine>,
    zone: Cell<Option<Zone>>,
    /// Своё перетаскивание: странице отдаём исходные данные (там и свои типы HTML5 DnD).
    own: RefCell<Option<DragData>>,
}

impl Shared {
    fn osr(&self) -> Option<&Arc<Osr>> {
        self.engine.osr()
    }

    fn host(&self, tab: TabId) -> Option<BrowserHost> {
        self.engine.browser(tab)?.host()
    }

    /// Точка экрана → точка egui в окне.
    fn point(&self, pt: POINTL) -> Option<(egui::Pos2, Zone)> {
        let zone = self.zone.get()?;
        let mut point = POINT { x: pt.x, y: pt.y };
        unsafe { ScreenToClient(self.hwnd, &mut point) }.ok().ok()?;
        Some((egui::pos2(point.x as f32 / zone.scale, point.y as f32 / zone.scale), zone))
    }

    fn over(&self, pt: POINTL) -> (Over, MouseEvent) {
        let Some((pos, zone)) = self.point(pt) else {
            return (Over::Nothing, MouseEvent::default());
        };
        if zone.sidebar.is_some_and(|rect| rect.contains(pos)) {
            return (Over::Sidebar, MouseEvent::default());
        }
        match zone.panes.iter().flatten().find(|(_, rect)| rect.contains(pos)) {
            Some((tab, rect)) => {
                let event = MouseEvent { x: (pos.x - rect.min.x).round() as i32, y: (pos.y - rect.min.y).round() as i32, modifiers: 0 };
                (Over::Page(*tab), event)
            }
            None => (Over::Nothing, MouseEvent::default()),
        }
    }

    /// Точка экрана в координатах страницы вкладки (может быть и вне её).
    fn point_in(&self, tab: TabId, pt: POINTL) -> (i32, i32) {
        let Some((pos, zone)) = self.point(pt) else {
            return (0, 0);
        };
        let origin = zone.panes.iter().flatten().find(|(pane, _)| *pane == tab).map_or(egui::Pos2::ZERO, |(_, rect)| rect.min);
        ((pos.x - origin.x).round() as i32, (pos.y - origin.y).round() as i32)
    }
}

/// Цель и источник OLE живут на UI-потоке (STA): OLE зовёт их там же.
pub struct Dnd {
    shared: Rc<Shared>,
}

impl Dnd {
    /// Своя цель OLE вместо winit (у неё нет координат перетаскивания).
    pub fn register(window: &Window, engine: Arc<Engine>) -> Option<Self> {
        let hwnd = HWND(super::platform::hwnd(window));
        let shared = Rc::new(Shared {
            hwnd,
            engine,
            zone: Cell::new(None),
            own: RefCell::new(None),
        });
        let target: IDropTarget = DropTarget {
            shared: shared.clone(),
            data: RefCell::new(None),
            over: Cell::new(Over::Nothing),
        }
        .into();
        // Chromium уже включил OLE на этом потоке: тогда это пустой вызов.
        let registered = unsafe { OleInitialize(None).and_then(|()| RegisterDragDrop(hwnd, &target)) };
        if let Err(error) = registered {
            crate::log!("drag and drop unavailable: {error}");
            return None;
        }
        Some(Self { shared })
    }

    pub fn set_zone(&self, zone: Zone) {
        self.shared.zone.set(Some(zone));
    }

    pub fn drag_file(&self, path: &Path, tick: &mut dyn FnMut()) {
        let path = HSTRING::from(path.as_os_str());
        let item: IShellItem = match unsafe { SHCreateItemFromParsingName(&path, None) } {
            Ok(item) => item,
            Err(error) => {
                crate::log!("file drag: SHCreateItemFromParsingName failed: {error}");
                return;
            }
        };
        let object: IDataObject = match unsafe { item.BindToHandler(None, &BHID_DataObject) } {
            Ok(object) => object,
            Err(error) => {
                crate::log!("file drag: BindToHandler failed: {error}");
                return;
            }
        };
        let result = Ticker::run(tick, || unsafe {
            SHDoDragDrop(Some(self.shared.hwnd), &object, None, DROPEFFECT_COPY | DROPEFFECT_LINK)
        });
        if let Err(error) = result {
            crate::log!("file drag: SHDoDragDrop failed: {error}");
        }
    }

    /// Перетаскивание со страницы: системный модальный цикл, пока кнопка мыши не отпущена.
    /// `tick` — насос CEF и перерисовка окна: цикл winit всё это время стоит.
    /// Возвращает операцию, которую выбрала цель, и точку отпускания на странице вкладки `tab`,
    /// откуда тащили.
    pub fn run(&self, tab: TabId, data: &DragData, allowed: DragOperationsMask, tick: &mut dyn FnMut()) -> (DragOperationsMask, (i32, i32)) {
        let shared = &self.shared;
        let none = (mask(0), (0, 0));
        let Ok(object) = data_object(data) else {
            return none;
        };
        // Файлы обратно на страницу не пускают (`drag_target_drag_enter`).
        let own = ImplDragData::clone(data);
        if let Some(own) = &own {
            own.reset_file_contents();
        }
        *shared.own.borrow_mut() = own;
        let source: IDropSource = DropSource.into();
        let mut effect = DROPEFFECT_NONE;
        let result = Ticker::run(tick, || unsafe { DoDragDrop(&object, &source, drop_effect(bits(allowed)), &mut effect) });
        *shared.own.borrow_mut() = None;
        let mut cursor = POINT::default();
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor) };
        let point = shared.point_in(tab, POINTL { x: cursor.x, y: cursor.y });
        let operation = if result == DRAGDROP_S_DROP { drag_operation(effect) } else { 0 };
        (mask(operation), point)
    }
}

impl Drop for Dnd {
    fn drop(&mut self) {
        let _ = unsafe { RevokeDragDrop(self.shared.hwnd) };
    }
}

/// Таймер потока на время модального цикла OLE: зовёт `tick`.
struct Ticker;

thread_local! {
    static TICK: Cell<Option<*mut (dyn FnMut() + 'static)>> = const { Cell::new(None) };
}

impl Ticker {
    fn run<R>(tick: &mut dyn FnMut(), body: impl FnOnce() -> R) -> R {
        unsafe extern "system" fn on_timer(_: windows_sys::Win32::Foundation::HWND, _: u32, _: usize, _: u32) {
            if let Some(tick) = TICK.with(|cell| cell.take()) {
                // SAFETY: указатель живёт, пока идёт `Ticker::run`; на время вызова он убран из
                // ячейки, так что повторный вход до него не доберётся.
                unsafe { (*tick)() };
                TICK.with(|cell| cell.set(Some(tick)));
            }
        }
        // SAFETY: время жизни стираем только на время `body`, после — указатель убран.
        let tick: *mut (dyn FnMut() + 'static) = unsafe { std::mem::transmute(tick as *mut dyn FnMut()) };
        TICK.with(|cell| cell.set(Some(tick)));
        let timer = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetTimer(std::ptr::null_mut(), 0, DRAG_TICK_MS, Some(on_timer)) };
        let result = body();
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::KillTimer(std::ptr::null_mut(), timer) };
        TICK.with(|cell| cell.set(None));
        result
    }
}

fn mask(bits: i32) -> DragOperationsMask {
    DragOperationsMask::from(sys::cef_drag_operations_mask_t(bits))
}

fn bits(mask: DragOperationsMask) -> i32 {
    sys::cef_drag_operations_mask_t::from(mask).0
}

fn drop_effect(operation: i32) -> DROPEFFECT {
    let mut effect = DROPEFFECT_NONE;
    for (flag, value) in [
        (DRAG_OPERATION_COPY, DROPEFFECT_COPY),
        (DRAG_OPERATION_LINK, DROPEFFECT_LINK),
        (DRAG_OPERATION_MOVE, DROPEFFECT_MOVE),
    ] {
        if operation & flag != 0 {
            effect |= value;
        }
    }
    effect
}

fn drag_operation(effect: DROPEFFECT) -> i32 {
    let mut operation = 0;
    for (value, flag) in [
        (DROPEFFECT_COPY, DRAG_OPERATION_COPY),
        (DROPEFFECT_LINK, DRAG_OPERATION_LINK),
        (DROPEFFECT_MOVE, DRAG_OPERATION_MOVE),
    ] {
        if effect.0 & value.0 != 0 {
            operation |= flag;
        }
    }
    operation
}

/// Клавиши и кнопки во время перетаскивания → флаги CEF.
fn modifiers(keys: MODIFIERKEYS_FLAGS) -> u32 {
    [
        (MK_SHIFT.0, osr::EVENTFLAG_SHIFT_DOWN),
        (MK_CONTROL.0, osr::EVENTFLAG_CONTROL_DOWN),
        (MK_ALT, osr::EVENTFLAG_ALT_DOWN),
        (MK_LBUTTON.0, osr::EVENTFLAG_LEFT_MOUSE_BUTTON),
        (MK_MBUTTON.0, osr::EVENTFLAG_MIDDLE_MOUSE_BUTTON),
        (MK_RBUTTON.0, osr::EVENTFLAG_RIGHT_MOUSE_BUTTON),
    ]
    .into_iter()
    .filter(|(key, _)| keys.0 & key != 0)
    .fold(0, |flags, (_, flag)| flags | flag)
}

fn url_format() -> u16 {
    unsafe { RegisterClipboardFormatW(w!("UniformResourceLocatorW")) as u16 }
}

fn format(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// Данные формата `format` из памяти HGLOBAL.
fn read_global<T>(object: &IDataObject, format_id: u16, read: impl FnOnce(HGLOBAL) -> Option<T>) -> Option<T> {
    let mut medium = unsafe { object.GetData(&format(format_id)) }.ok()?;
    let value = (medium.tymed == TYMED_HGLOBAL.0 as u32).then(|| read(unsafe { medium.u.hGlobal })).flatten();
    unsafe { ReleaseStgMedium(&mut medium) };
    value
}

fn read_text(object: &IDataObject, format_id: u16) -> Option<String> {
    read_global(object, format_id, |global| unsafe {
        let size = GlobalSize(global) / 2;
        let data = GlobalLock(global) as *const u16;
        if data.is_null() {
            return None;
        }
        let units = std::slice::from_raw_parts(data, size);
        let len = units.iter().position(|&unit| unit == 0).unwrap_or(size);
        let text = String::from_utf16_lossy(&units[..len]);
        let _ = GlobalUnlock(global);
        Some(text)
    })
}

fn read_files(object: &IDataObject) -> Vec<String> {
    read_global(object, CF_HDROP.0, |global| unsafe {
        let drop = HDROP(global.0);
        let count = DragQueryFileW(drop, u32::MAX, None);
        let files = (0..count)
            .filter_map(|index| {
                let len = DragQueryFileW(drop, index, None) as usize;
                let mut path = vec![0u16; len + 1];
                let copied = DragQueryFileW(drop, index, Some(&mut path)) as usize;
                (copied > 0).then(|| String::from_utf16_lossy(&path[..copied]))
            })
            .collect();
        Some(files)
    })
    .unwrap_or_default()
}

/// Перетаскивание из другой программы → данные CEF.
fn drag_data(object: &IDataObject) -> Option<DragData> {
    let data = drag_data_create()?;
    for path in read_files(object) {
        let name = std::path::Path::new(&path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        data.add_file(Some(&CefString::from(path.as_str())), Some(&CefString::from(name.as_str())));
    }
    if let Some(url) = read_text(object, url_format()) {
        data.set_link_url(Some(&CefString::from(url.as_str())));
    }
    if let Some(text) = read_text(object, CF_UNICODETEXT.0) {
        data.set_fragment_text(Some(&CefString::from(text.as_str())));
    }
    Some(data)
}

fn link(data: &DragData) -> Option<String> {
    (data.is_link() != 0).then(|| CefString::from(&data.link_url()).to_string()).filter(|url| !url.is_empty())
}

fn write_text(object: &IDataObject, format_id: u16, text: &str) -> Result<()> {
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        let global = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2)?;
        let data = GlobalLock(global) as *mut u16;
        if !data.is_null() {
            std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
            let _ = GlobalUnlock(global);
        }
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: global },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        };
        // Память теперь принадлежит объекту данных.
        object.SetData(&format(format_id), &medium, true)
    }
}

/// Данные CEF → объект OLE для других программ: ссылка и текст.
fn data_object(data: &DragData) -> Result<IDataObject> {
    let object: IDataObject = unsafe { SHCreateDataObject(None, None, None::<&IDataObject>) }?;
    if let Some(url) = link(data) {
        write_text(&object, url_format(), &url)?;
        write_text(&object, CF_UNICODETEXT.0, &url)?;
    } else if data.is_fragment() != 0 {
        let text = CefString::from(&data.fragment_text()).to_string();
        write_text(&object, CF_UNICODETEXT.0, &text)?;
    }
    Ok(object)
}

#[implement(IDropTarget)]
struct DropTarget {
    shared: Rc<Shared>,
    /// Что тащат сейчас (между `DragEnter` и `Drop`/`DragLeave`).
    data: RefCell<Option<DragData>>,
    over: Cell<Over>,
}

impl DropTarget {
    fn update(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Over {
        let shared = &self.shared;
        let (over, mut event) = shared.over(*pt);
        event.modifiers = modifiers(keys);
        let allowed = if effect.is_null() { DROPEFFECT_NONE } else { unsafe { *effect } };
        let allowed = mask(drag_operation(allowed));
        let host = |over: Over| match over {
            Over::Page(tab) => shared.host(tab),
            _ => None,
        };
        let was = self.over.replace(over);
        if was == over {
            if let Some(host) = host(over) {
                host.drag_target_drag_over(Some(&event), allowed);
            }
        } else {
            // С одной страницы на другую (панели разделения): прежней — «ушло», новой — те же данные.
            if let Some(host) = host(was) {
                host.drag_target_drag_leave();
            }
            if let Some(host) = host(over) {
                if let Some(osr) = shared.osr() {
                    osr.set_drag_operation(0);
                }
                if let Some(data) = self.data.borrow_mut().as_mut() {
                    host.drag_target_drag_enter(Some(data), Some(&event), allowed);
                }
            }
        }
        let result = match over {
            // Страница отвечает с задержкой (`update_drag_cursor`): показываем её прошлый ответ.
            Over::Page(_) if host(over).is_some() => drop_effect(shared.osr().map_or(0, |osr| osr.drag_operation())),
            Over::Sidebar if self.data.borrow().as_ref().and_then(link).is_some() => DROPEFFECT_LINK | DROPEFFECT_COPY,
            _ => DROPEFFECT_NONE,
        };
        if !effect.is_null() {
            unsafe { *effect = result & *effect };
        }
        over
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        object: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let own = self.shared.own.borrow().clone();
        let data = own.or_else(|| object.as_ref().and_then(drag_data));
        *self.data.borrow_mut() = data;
        self.over.set(Over::Nothing);
        if let Some(osr) = self.shared.osr() {
            osr.set_drag_operation(0);
        }
        self.update(keys, pt, effect);
        Ok(())
    }

    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.update(keys, pt, effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Over::Page(tab) = self.over.replace(Over::Nothing) {
            if let Some(host) = self.shared.host(tab) {
                host.drag_target_drag_leave();
            }
        }
        *self.data.borrow_mut() = None;
        Ok(())
    }

    fn Drop(&self, _object: Ref<IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let over = self.update(keys, pt, effect);
        let data = self.data.borrow_mut().take();
        let shared = &self.shared;
        match over {
            Over::Page(tab) => {
                if let Some(host) = shared.host(tab) {
                    let (_, mut event) = shared.over(*pt);
                    event.modifiers = modifiers(keys);
                    host.drag_target_drop(Some(&event));
                }
            }
            // Ссылка на сайдбар — новой вкладкой; страница сама по себе адрес не выбирает.
            Over::Sidebar => {
                if let Some(url) = data.as_ref().and_then(link).filter(|url| is_web_url(url)) {
                    shared.engine.send(Command::Open { url, background: false, opener: None });
                }
            }
            Over::Nothing => {}
        }
        self.over.set(Over::Nothing);
        Ok(())
    }
}

#[implement(IDropSource)]
struct DropSource;

impl IDropSource_Impl for DropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 {
            DRAGDROP_S_DROP
        } else {
            HRESULT(0)
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}
