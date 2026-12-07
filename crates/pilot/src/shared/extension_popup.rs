//! Extension actions use a separate CEF view, never a Pilot tab or an address-bar navigation.

use cef::*;
use std::{cell::Cell, rc::Rc};
use windows_sys::Win32::Foundation::HWND;

use super::platform;

const INITIAL_SIZE: Size = Size { width: 320, height: 180 };
const SHOW_TIMEOUT_MS: i64 = 500;

pub struct Popup {
    window: Window,
    view: BrowserView,
}

impl Popup {
    pub fn open(
        owner: &winit::window::Window, serial: u64, anchor: egui::Rect, source: &Browser, id: &str, url: &str,
        name: &str, downloads: DownloadHandler,
    ) -> Option<Self> {
        if !allows_url(id, url) {
            return None;
        }
        let pixels = Rect {
            x: anchor.min.x.round() as i32, y: anchor.min.y.round() as i32,
            width: anchor.width().round() as i32, height: anchor.height().round() as i32,
        };
        let placement = Rc::new(Placement {
            anchor: display_convert_screen_rect_from_pixels(Some(&pixels)),
            work: display_get_matching_bounds(Some(&pixels), 1)?.work_area(),
            positioned: Cell::new(false),
        });
        let mut context = source.host()?.request_context()?;
        let mut client = PopupClient::new(id.to_owned(), downloads, placement.clone());
        let mut view_delegate = PopupView::new();
        let view = browser_view_create(
            Some(&mut client),
            Some(&CefString::from(url)),
            Some(&BrowserSettings::default()),
            None,
            Some(&mut context),
            Some(&mut view_delegate),
        )?;
        let name: String = name.chars().filter(|ch| !ch.is_control()).take(80).collect();
        let mut window_delegate = PopupWindow::new(
            view.clone(), format!("Pilot — {name}"), platform::hwnd(owner), placement,
        );
        let window = window_create_top_level(Some(&mut window_delegate))?;
        if let Some((bridge, browser)) = platform::ExtensionWindows::get().zip(view.browser()) {
            bridge.link_popup(serial, &browser);
        }
        Some(Self { window, view })
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        if self.window.is_closed() == 0 {
            if let Some(host) = self.view.browser().and_then(|browser| browser.host()) {
                host.close_browser(1);
            } else {
                self.window.close();
            }
        }
    }
}

struct Placement {
    anchor: Rect,
    work: Rect,
    positioned: Cell<bool>,
}

impl Placement {
    fn bounds(&self, size: Size, current: Option<&Rect>, work: &Rect) -> Rect {
        let width = size.width.clamp(1, work.width.max(1));
        let height = size.height.clamp(1, work.height.max(1));
        let right = work.x + work.width;
        let bottom = work.y + work.height;
        let below = self.anchor.y + self.anchor.height + 4;
        let above = self.anchor.y - 4 - height;
        let x = current.map_or(self.anchor.x + self.anchor.width - width, |bounds| bounds.x);
        let y = current.map_or(
            if below + height > bottom && above >= work.y { above } else { below },
            |bounds| bounds.y,
        );
        Rect {
            x: x.clamp(work.x, right - width),
            y: y.clamp(work.y, bottom - height),
            width,
            height,
        }
    }
}

fn show(window: &Window, view: &BrowserView) {
    if window.is_closed() == 0 && window.is_visible() == 0
        && !std::env::var_os("PILOT_TEST_OFFSCREEN").is_some_and(|value| value == "1")
    {
        window.show();
        view.request_focus();
    }
}

fn allows_url(id: &str, address: &str) -> bool {
    id.len() == 32
        && id.bytes().all(|byte| (b'a'..=b'p').contains(&byte))
        && url::Url::parse(address).is_ok_and(|url| {
            url.scheme() == "chrome-extension"
                && url.host_str() == Some(id)
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

wrap_client! {
    struct PopupClient { id: String, downloads: DownloadHandler, placement: Rc<Placement> }
    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(PopupNavigation::new(self.id.clone()))
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(PopupLifeSpan::new())
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(self.downloads.clone())
        }
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(PopupDisplay::new(self.id.clone(), self.placement.clone()))
        }
    }
}

wrap_display_handler! {
    struct PopupDisplay { id: String, placement: Rc<Placement> }
    impl DisplayHandler {
        fn on_auto_resize(&self, browser: Option<&mut Browser>, size: Option<&Size>) -> i32 {
            let (Some(browser), Some(size)) = (browser, size) else { return 1 };
            // A provisional empty page can report a size before the extension loads.
            if !browser.main_frame().is_some_and(|frame| {
                allows_url(&self.id, &CefString::from(&frame.url()).to_string())
            }) {
                return 1;
            }
            let Some(view) = browser_view_get_for_browser(Some(browser)) else { return 1 };
            let Some(window) = view.window() else { return 1 };
            let bounds = window.bounds();
            let client = window.client_area_bounds_in_screen();
            let outer_size = Size {
                width: size.width + (bounds.width - client.width).max(0),
                height: size.height + (bounds.height - client.height).max(0),
            };
            let positioned = self.placement.positioned.replace(true);
            let display = positioned.then(|| window.display()).flatten();
            let work = display.map_or_else(|| self.placement.work.clone(), |display| display.work_area());
            let target = self.placement.bounds(outer_size, positioned.then_some(&bounds), &work);
            if (bounds.x, bounds.y, bounds.width, bounds.height) != (target.x, target.y, target.width, target.height) {
                window.set_bounds(Some(&target));
            }
            show(&window, &view);
            1
        }
    }
}

wrap_task! {
    struct ShowPopup { view: BrowserView, placement: Rc<Placement> }
    impl Task {
        fn execute(&self) {
            if let Some(window) = self.view.window() {
                self.placement.positioned.set(true);
                show(&window, &self.view);
            }
        }
    }
}

wrap_request_handler! {
    struct PopupNavigation { id: String }
    impl RequestHandler {
        fn on_before_browse(
            &self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>,
            request: Option<&mut Request>, _gesture: i32, _redirect: i32,
        ) -> i32 {
            if frame.is_some_and(|frame| frame.is_main() == 0) {
                return 0;
            }
            let allowed = request.is_some_and(|request| {
                allows_url(&self.id, &CefString::from(&request.url()).to_string())
            });
            i32::from(!allowed)
        }
        fn on_open_urlfrom_tab(
            &self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>,
            _url: Option<&CefString>, _disposition: WindowOpenDisposition, _gesture: i32,
        ) -> i32 {
            1
        }
    }
}

wrap_life_span_handler! {
    struct PopupLifeSpan;
    impl LifeSpanHandler {
        fn on_before_popup(
            &self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _popup_id: i32,
            _url: Option<&CefString>, _target: Option<&CefString>, _disposition: WindowOpenDisposition,
            _gesture: i32, _features: Option<&PopupFeatures>, _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>, _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>, _no_javascript_access: Option<&mut i32>,
        ) -> i32 {
            1
        }
    }
}

wrap_browser_view_delegate! {
    struct PopupView {}
    impl ViewDelegate {}
    impl BrowserViewDelegate {
        fn on_browser_created(&self, _view: Option<&mut BrowserView>, browser: Option<&mut Browser>) {
            if let Some(host) = browser.and_then(|browser| browser.host()) {
                // Use Chromium's extension popup content limits, in device-independent pixels.
                host.set_auto_resize_enabled(
                    1,
                    Some(&Size { width: 25, height: 25 }),
                    Some(&Size { width: 800, height: 600 }),
                );
            }
        }
        fn browser_runtime_style(&self) -> RuntimeStyle { RuntimeStyle::ALLOY }
    }
}

wrap_window_delegate! {
    struct PopupWindow { view: BrowserView, title: String, owner: HWND, placement: Rc<Placement> }
    impl ViewDelegate {}
    impl PanelDelegate {}
    impl WindowDelegate {
        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect {
            self.placement.bounds(INITIAL_SIZE, None, &self.placement.work)
        }
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            platform::set_popup_owner(window.window_handle(), self.owner);
            window.set_to_fill_layout();
            window.set_title(Some(&CefString::from(self.title.as_str())));
            window.add_child_view(Some(&mut View::from(&self.view)));
            // Show at the first measured size, with a fallback for pages that don't auto-resize.
            let mut task = ShowPopup::new(self.view.clone(), self.placement.clone());
            if post_delayed_task(ThreadId::UI, Some(&mut task), SHOW_TIMEOUT_MS) == 0 {
                task.execute();
            }
        }
        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            self.view.browser().and_then(|browser| browser.host())
                .map_or(1, |host| host.try_close_browser())
        }
        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 { 0 }
        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 { 0 }
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 { 0 }
        fn window_runtime_style(&self) -> RuntimeStyle { RuntimeStyle::ALLOY }
    }
}

#[cfg(test)]
#[test]
fn popup_is_bound_to_its_extension_origin() {
    let id = "abcdefghijklmnopabcdefghijklmnop";
    assert!(allows_url(id, &format!("chrome-extension://{id}/popup.html#view")));
    assert!(!allows_url(id, &format!("https://{id}/popup.html")));
    assert!(!allows_url(id, &format!("chrome-extension://{id}.example/popup.html")));
    assert!(!allows_url(id, &format!("chrome-extension://other@{id}/popup.html")));
    assert!(!allows_url(id, "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/popup.html"));
}
