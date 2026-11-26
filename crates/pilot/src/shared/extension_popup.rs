//! Extension actions use a separate CEF view, never a Pilot tab or an address-bar navigation.

use cef::*;

pub struct Popup {
    window: Window,
    view: BrowserView,
}

impl Popup {
    pub fn open(source: &Browser, id: &str, url: &str, name: &str) -> Option<Self> {
        if !allows_url(id, url) {
            return None;
        }
        let mut context = source.host()?.request_context()?;
        let mut client = PopupClient::new(id.to_owned());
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
        let mut window_delegate = PopupWindow::new(view.clone(), format!("Pilot — {name}"));
        let window = window_create_top_level(Some(&mut window_delegate))?;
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
    struct PopupClient { id: String }
    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(PopupNavigation::new(self.id.clone()))
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(PopupLifeSpan::new())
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
        fn browser_runtime_style(&self) -> RuntimeStyle { RuntimeStyle::ALLOY }
    }
}

wrap_window_delegate! {
    struct PopupWindow { view: BrowserView, title: String }
    impl ViewDelegate {}
    impl PanelDelegate {}
    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            window.set_to_fill_layout();
            window.add_child_view(Some(&mut View::from(&self.view)));
            window.set_title(Some(&CefString::from(self.title.as_str())));
            window.center_window(Some(&Size { width: 420, height: 560 }));
            if !std::env::var_os("PILOT_TEST_OFFSCREEN").is_some_and(|value| value == "1") {
                window.show();
                self.view.request_focus();
            }
        }
        fn can_close(&self, _window: Option<&mut Window>) -> i32 {
            self.view.browser().and_then(|browser| browser.host())
                .map_or(1, |host| host.try_close_browser())
        }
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
