//! Точка входа браузерного процесса: CEF + цикл событий winit.

use cef::*;
use winit::event_loop::EventLoop;

pub mod cookies;
#[cfg_attr(target_os = "windows", path = "default_win.rs")]
pub mod default_browser;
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
pub mod passwords;
pub mod permissions;
#[cfg_attr(target_os = "windows", path = "platform_win.rs")]
pub mod platform;
pub mod session;
pub mod settings;
pub mod shell;
pub mod shield;
pub mod site;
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
    // Установщик: записать Pilot в список браузеров Windows; при удалении — убрать запись.
    if switch("pilot-register") {
        let _ = default_browser::register();
        return;
    }
    if switch("pilot-unregister") {
        return default_browser::unregister();
    }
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

    let cef_root = profile.join("cef");
    // Pilot с этим профилем уже открыт (ссылка из другой программы): этот запуск только отдаст
    // ему командную строку. Видеокарта для этого не нужна, а её выбор — две трети времени запуска.
    let second = platform::instance_running(&cef_root);
    // Видеокарту выбираем до Chromium и отдаём ему её же: кадры страниц живут на ней.
    let gpu = (!second).then(|| gpu::Gpu::new(software, None, &proxy));
    let mut switches = Vec::new();
    if let Some(luid) = gpu.as_ref().and_then(|gpu| gpu.luid).filter(|_| !software) {
        switches.push(("use-adapter-luid".to_owned(), Some(luid.switch_value())));
    }
    if software {
        switches.push(("disable-gpu".to_owned(), None));
        switches.push(("disable-gpu-compositing".to_owned(), None));
    }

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
    if initialize(Some(main_args), Some(&settings), Some(&mut app), sandbox_info) != 1 {
        // Pilot с этим профилем уже открыт: командная строка ушла ему
        // (`on_already_running_app_relaunch`), он откроет ссылку и выйдет вперёд. Иначе — сбой.
        let code = get_exit_code();
        let notified = sys::cef_resultcode_t::CEF_RESULT_CODE_NORMAL_EXIT_PROCESS_NOTIFIED as i32;
        assert_eq!(code, notified, "cannot start the browser engine");
        return;
    }
    log::open();
    // Первый экземпляр закрылся, пока мы запускались, и браузер теперь мы; видеокарту Chromium
    // уже выбрал сам (разойдётся с нашей — кадры пойдут через память, `SharedTexturesFailed`).
    let gpu = gpu.unwrap_or_else(|| gpu::Gpu::new(software, None, &proxy));

    {
        shield::start(profile.join("Shield"));
        let store = session::Store::new(profile.join("session.json"));
        let archive = session::Store::new(profile.join("archive.json"));
        let settings = session::Store::new(profile.join("settings.json"));
        let downloads = session::Store::new(profile.join("downloads.json"));
        let favicons = favicons::Favicons::new(profile.join("Favicons"));
        let history = history::History::load(profile.join("history.json"));
        let passwords = passwords::Vault::load(profile.join("passwords.dat"));
        let mut shell = shell::Shell::new(engine, proxy, store, archive, settings, downloads, favicons, history, passwords, gpu, dev, keyboard);
        event_loop.run_app(&mut shell).expect("event loop failed");
    }

    shutdown();
}
