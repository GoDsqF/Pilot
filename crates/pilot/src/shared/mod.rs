//! Точка входа браузерного процесса: CEF + цикл событий winit.

use cef::*;
use winit::event_loop::EventLoop;

pub mod engine;
pub mod gfx;
pub mod keys;
pub mod osr;
#[cfg_attr(target_os = "windows", path = "platform_win.rs")]
pub mod platform;
pub mod resources;
pub mod session;
pub mod shell;
pub mod ui;

#[cfg(target_os = "macos")]
pub type Library = library_loader::LibraryLoader;

#[cfg(not(target_os = "macos"))]
pub struct Library;

#[allow(dead_code)]
pub fn load_cef() -> Library {
    #[cfg(target_os = "macos")]
    let library = {
        let loader = library_loader::LibraryLoader::new(&std::env::current_exe().unwrap(), false);
        assert!(loader.load());
        loader
    };
    #[cfg(not(target_os = "macos"))]
    let library = Library;

    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    library
}

#[allow(dead_code)]
pub fn run_main(main_args: &MainArgs, cmd_line: &CommandLine, sandbox_info: *mut u8) {
    let switch = CefString::from("type");
    let is_browser_process = cmd_line.has_switch(Some(&switch)) != 1;

    let ret = execute_process(Some(main_args), None, sandbox_info);
    if !is_browser_process {
        assert!(ret >= 0, "cannot execute non-browser process");
        return;
    }
    assert_eq!(ret, -1, "cannot execute browser process");

    // `--pilot-osr`: страницу рисуем сами (прототип), иначе она — дочернее окно CEF.
    let osr = cmd_line.has_switch(Some(&CefString::from("pilot-osr"))) == 1;
    // `--pilot-dev`: ползунки параметров анимации в сайдбаре.
    let dev = cmd_line.has_switch(Some(&CefString::from("pilot-dev"))) == 1;
    let keyboard = osr::Keyboard::new();

    // Цикл событий создаём до CEF: насос сообщений шлёт в него события с момента initialize.
    let mut builder = EventLoop::<engine::AppEvent>::with_user_event();
    #[cfg(target_os = "windows")]
    {
        use winit::platform::windows::EventLoopBuilderExtWindows as _;
        let keyboard = keyboard.clone();
        builder.with_msg_hook(move |msg| keyboard.handle(msg));
    }
    let event_loop = builder.build().expect("failed to create event loop");
    let proxy = event_loop.create_proxy();
    let engine = engine::Engine::new(proxy.clone());
    keyboard.attach(engine.clone());

    // `--pilot-profile=<папка>`: отдельный профиль (тесты, второй экземпляр).
    let profile = Some(cmd_line.switch_value(Some(&CefString::from("pilot-profile"))))
        .map(|value| CefString::from(&value).to_string())
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(platform::data_dir);
    let cef_root = profile.join("cef");
    let path = |path: &std::path::Path| CefString::from(path.to_string_lossy().as_ref());

    let mut app = engine::PilotApp::new(engine.clone());
    let settings = Settings {
        no_sandbox: !cfg!(feature = "sandbox") as _,
        external_message_pump: 1,
        windowless_rendering_enabled: i32::from(osr),
        root_cache_path: path(&cef_root),
        cache_path: path(&cef_root.join("Default")),
        ..Default::default()
    };
    assert_eq!(
        initialize(
            Some(main_args),
            Some(&settings),
            Some(&mut app),
            sandbox_info,
        ),
        1
    );

    {
        let store = session::Store::new(profile.join("session.json"));
        let mut shell = shell::Shell::new(engine, proxy, store, osr, dev, keyboard);
        event_loop.run_app(&mut shell).expect("event loop failed");
    }

    shutdown();
}
