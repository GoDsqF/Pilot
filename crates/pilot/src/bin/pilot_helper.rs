use cef::{args::Args, *};

#[path = "../shared/site_clock.rs"]
mod site_clock;

fn main() {
    let args = Args::new();

    #[cfg(all(target_os = "macos", feature = "sandbox"))]
    let _sandbox = {
        let mut sandbox = cef::sandbox::Sandbox::new();
        sandbox.initialize(args.as_main_args());
        sandbox
    };

    #[cfg(target_os = "macos")]
    let _loader = {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), true);
        assert!(loader.load());
        loader
    };

    // Initialize the CEF API version.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let mut app = args.as_cmd_line().and_then(|line| site_clock::renderer_app(&line));
    execute_process(
        Some(args.as_main_args()),
        app.as_mut(),
        std::ptr::null_mut(),
    );
}
