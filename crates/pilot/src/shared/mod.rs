//! Точка входа браузерного процесса: CEF + цикл событий winit.

use cef::*;
use winit::event_loop::EventLoop;

#[cfg_attr(target_os = "windows", path = "dnd_win.rs")]
pub mod dnd;
pub mod downloads;
pub mod engine;
pub mod favicons;
pub mod gfx;
pub mod gpu;
pub mod history;
#[cfg(target_os = "windows")]
pub mod import_win;
pub mod keys;
pub mod log;
pub mod osr;
pub mod permissions;
#[cfg_attr(target_os = "windows", path = "platform_win.rs")]
pub mod platform;
pub mod resources;
pub mod session;
pub mod settings;
pub mod shell;
pub mod shield;
pub mod tidy;
pub mod ui;
pub mod video;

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

    let switch = |name: &str| cmd_line.has_switch(Some(&CefString::from(name))) == 1;
    // `--pilot-software`: как на машине без видеокарты (WARP, Chromium без GPU, кадры в памяти).
    let software = switch("pilot-software");
    // `--pilot-dev`: ползунки параметров анимации в сайдбаре.
    let dev = switch("pilot-dev");
    // `--pilot-profile=<папка>`: отдельный профиль (тесты, второй экземпляр).
    let profile = Some(cmd_line.switch_value(Some(&CefString::from("pilot-profile"))))
        .map(|value| CefString::from(&value).to_string())
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(platform::data_dir);
    let log_file = log::start(&profile);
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

    // Видеокарту выбираем до Chromium и отдаём ему её же: кадры страниц живут на ней.
    let gpu = gpu::Gpu::new(software, None, &proxy);
    let mut switches = Vec::new();
    if let Some(luid) = gpu.luid.filter(|_| !software) {
        switches.push(("use-adapter-luid".to_owned(), Some(luid.switch_value())));
    }
    if software {
        switches.push(("disable-gpu".to_owned(), None));
        switches.push(("disable-gpu-compositing".to_owned(), None));
    }

    let cef_root = profile.join("cef");
    let path = |path: &std::path::Path| CefString::from(path.to_string_lossy().as_ref());

    let mut app = engine::PilotApp::new(engine.clone(), switches);
    let settings = Settings {
        no_sandbox: !cfg!(feature = "sandbox") as _,
        external_message_pump: 1,
        // Страницы рисуем сами (OSR): Chromium отдаёт кадры, окон страниц нет.
        windowless_rendering_enabled: 1,
        root_cache_path: path(&cef_root),
        cache_path: path(&cef_root.join("Default")),
        // Консоль страниц и ошибки Chromium — в наш журнал (INFO: с консолью).
        log_file: log_file.as_deref().map(path).unwrap_or_default(),
        log_severity: LogSeverity::INFO,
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
    log::open();

    {
        shield::start(profile.join("Shield"));
        let store = session::Store::new(profile.join("session.json"));
        let archive = session::Store::new(profile.join("archive.json"));
        let settings = session::Store::new(profile.join("settings.json"));
        let downloads = session::Store::new(profile.join("downloads.json"));
        let favicons = favicons::Favicons::new(profile.join("Favicons"));
        let history = history::History::load(profile.join("history.json"));
        let mut shell = shell::Shell::new(engine, proxy, store, archive, settings, downloads, favicons, history, gpu, dev, keyboard);
        event_loop.run_app(&mut shell).expect("event loop failed");
    }

    shutdown();
}
