//! Page clock fallback for offsets without a native CEF time zone.

use cef::*;
use std::cell::RefCell;

const OFFSET_KEY: &str = "pilot-site-time-offset-minutes";
pub const MAX_OFFSET_MINUTES: i32 = 5_256_000;

pub fn offset(minutes: i32) -> Option<i32> {
    (minutes != 0 && (-MAX_OFFSET_MINUTES..=MAX_OFFSET_MINUTES).contains(&minutes))
        .then_some(minutes)
}

#[allow(dead_code)] // pilot_helper only uses the renderer side of this module.
pub fn browser_info(minutes: i32) -> Option<DictionaryValue> {
    let minutes = offset(minutes)?;
    let info = dictionary_value_create()?;
    info.set_int(Some(&CefString::from(OFFSET_KEY)), minutes);
    Some(info)
}

pub fn renderer_app(line: &CommandLine) -> Option<App> {
    let kind = line.switch_value(Some(&CefString::from("type")));
    // The native time zone already provides the requested local time.
    (CefString::from(&kind).to_string() == "renderer"
        && line.has_switch(Some(&CefString::from("pilot-site-time-zone"))) == 0)
        .then(|| SiteClockApp::new(SiteClockHandler::new(RefCell::default())))
}

wrap_app! {
    struct SiteClockApp {
        handler: RenderProcessHandler,
    }

    impl App {
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(self.handler.clone())
        }
    }
}

wrap_render_process_handler! {
    struct SiteClockHandler {
        // CEF can have overlapping browser objects with the same identifier
        // during cross-origin navigation. Match by object identity instead.
        sources: RefCell<Vec<(Browser, String)>>,
    }

    impl RenderProcessHandler {
        fn on_browser_created(
            &self,
            browser: Option<&mut Browser>,
            extra_info: Option<&mut DictionaryValue>,
        ) {
            let (Some(browser), Some(info)) = (browser, extra_info) else {
                return;
            };
            if let Some(minutes) = offset(info.int(Some(&CefString::from(OFFSET_KEY)))) {
                let milliseconds = i64::from(minutes) * 60_000;
                let source = format!("({})({milliseconds});", include_str!("site_clock.js"));
                self.sources.borrow_mut().push((browser.clone(), source));
            }
        }

        fn on_browser_destroyed(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                self.sources.borrow_mut().retain_mut(|(created, _)| browser.is_same(Some(created)) == 0);
            }
        }

        fn on_context_created(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            context: Option<&mut V8Context>,
        ) {
            if let (Some(browser), Some(context)) = (browser, context) {
                let source = self.sources.borrow_mut().iter_mut().find_map(|(created, source)| {
                    (browser.is_same(Some(created)) != 0).then(|| CefString::from(source.as_str()))
                });
                let Some(source) = source else { return };
                let script_url = CefString::from("pilot-site-clock.js");
                let mut result = None;
                let mut exception = None;
                context.eval(Some(&source), Some(&script_url), 1, Some(&mut result), Some(&mut exception));
            }
        }
    }
}
