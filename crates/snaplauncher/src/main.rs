#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod file_search;
mod i18n;
mod icons;
mod library;
mod settings;
mod snapshot;
mod theme;
mod ui;

use std::{
    cell::RefCell,
    error::Error,
    rc::{Rc, Weak},
    sync::{Arc, mpsc},
};

use snap_core::{
    calc_history::CalcHistory,
    clipboard::History,
    config::Config,
    currency::Rates,
    engine::{Engine, Sources},
    frecency::Frecency,
    notes::Notes,
    storage,
    timers::Timers,
};
use snap_win::{
    gpu,
    host::{self, Host},
    shell,
};
use zgx::compose::column;
use zgx_desktop::{Application, FontData, WindowContext, WindowLevel, WindowOptions};

fn main() -> Result<(), Box<dyn Error>> {
    gpu::use_direct3d_11();
    let args: Vec<String> = std::env::args().collect();
    let initial_command = parse_command(&args);
    if let Some(command) = &initial_command
        && matches!(host::send_command(command), Ok(true))
    {
        return Ok(());
    }
    // Read the saved appearance and window size before the first window exists,
    // so the launcher opens at the right size and with the chosen font.
    let config = storage::load::<Config>(&shell::data_dir().join("config.json"))
        .ok()
        .flatten()
        .unwrap_or_default();
    i18n::apply(&config.language);
    let window_width = if config.window.width.is_finite() {
        config.window.width
    } else {
        app::WIDTH
    }
    .clamp(600., 1600.);
    let window_height = if config.window.height.is_finite() {
        config.window.height
    } else {
        app::HEIGHT
    }
    .clamp(360., 1200.);
    theme::set_text_scale(config.appearance.font_scale);
    let options = WindowOptions {
        title: "SnapLauncher".into(),
        width: f64::from(window_width),
        height: f64::from(window_height),
        decorations: false,
        resizable: false,
        visible: false,
        level: WindowLevel::AlwaysOnTop,
        // The blur shows through it from a window of its own (`Backdrop`).
        transparent: true,
        ..Default::default()
    };
    let geist = Arc::<[u8]>::from(include_bytes!("../fonts/Geist.ttf").as_slice());
    let mut application = Application::new().font(FontData::new(geist)?);
    let mut family = config.appearance.font.clone();
    if let Some(font) = &config.appearance.font
        && !font.trim().is_empty()
        && let Ok(bytes) = std::fs::read(font)
        && let Ok(data) = FontData::new(Arc::<[u8]>::from(bytes))
    {
        if let Some(loaded) = data.families().first() {
            family = Some(loaded.clone());
        }
        application = application.font(data);
    }
    theme::set_font_family(family);
    application
        .window(options)
        .quit_on_last_window_close(false)
        .run(move |cx| build(cx, window_width, window_height, initial_command))
}

fn parse_command(args: &[String]) -> Option<String> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--show" => return Some("show".to_owned()),
            "--search" => {
                let query = iter.next().cloned().unwrap_or_default();
                return Some(format!("search {}", query.trim()));
            }
            "--run" => {
                let target = iter.next().cloned().unwrap_or_default();
                return Some(format!("run {}", target.trim()));
            }
            "--settings" => return Some("settings".to_owned()),
            "--quit" => return Some("quit".to_owned()),
            "--open" => {
                let target = iter.next().cloned().unwrap_or_default();
                return Some(format!("open {}", target.trim()));
            }
            other
                if other
                    .get(..15)
                    .is_some_and(|head| head.eq_ignore_ascii_case("snaplauncher://")) =>
            {
                return parse_uri(other);
            }
            _ => {}
        }
    }
    None
}

fn parse_uri(uri: &str) -> Option<String> {
    let rest = uri.get(15..)?;
    let (head, query) = match rest.split_once('?') {
        Some((head, query)) => (head, Some(query)),
        None => (rest, None),
    };
    let action = head.trim_matches('/').to_ascii_lowercase();
    let argument = |key: &str| -> Option<String> {
        let query = query?;
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            if name.eq_ignore_ascii_case(key) {
                let decoded = value.replace('+', " ");
                return Some(percent_decode(&decoded));
            }
        }
        None
    };
    match action.as_str() {
        "show" => Some("show".to_owned()),
        "settings" => Some("settings".to_owned()),
        "search" => Some(format!(
            "search {}",
            argument("q").unwrap_or_default().trim()
        )),
        "run" => Some(format!(
            "run {}",
            argument("name").unwrap_or_default().trim()
        )),
        "open" => Some(format!(
            "open {}",
            argument("target").unwrap_or_default().trim()
        )),
        _ => None,
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn build(
    cx: &mut WindowContext,
    window_width: f32,
    window_height: f32,
    initial_command: Option<String>,
) {
    let runtime = cx.ui.runtime.clone();

    let (tx, rx) = mpsc::channel::<app::Incoming>();
    let app_cell = Rc::new(RefCell::new(Weak::<app::App>::new()));
    let wake_cell = app_cell.clone();
    let wake = cx.windows.remote_wake(move || {
        while let Ok(event) = rx.try_recv() {
            let app = wake_cell.borrow().upgrade();
            if let Some(app) = app {
                app.on_incoming(event);
            }
        }
    });

    // A second launch only toggles the first. Don't load history, build an
    // index or start disk writers before we know this instance owns the host.
    let host_tx = tx.clone();
    let host_wake = wake.clone();
    let host = match Host::start(move |event| {
        let _ = host_tx.send(app::Incoming::Host(event));
        host_wake.wake();
    }) {
        Ok(None) => {
            cx.render(column());
            cx.windows.quit();
            return;
        }
        result => result,
    };

    let icon_tx = tx.clone();
    let icon_wake = wake.clone();
    let icon_cache = icons::IconCache::new(&runtime, move |name, rgba| {
        let _ = icon_tx.send(app::Incoming::Icon { name, rgba });
        icon_wake.wake();
    });

    let data_dir = shell::data_dir();
    let paths = app::Paths {
        config: data_dir.join("config.json"),
        clipboard: data_dir.join("clipboard.json"),
        frecency: data_dir.join("frecency.json"),
        scripts: data_dir.join("scripts"),
        updates: data_dir.join("updates.json"),
        rates: data_dir.join("rates.json"),
        clips: data_dir.join("clips"),
        calc_history: data_dir.join("calc_history.json"),
        vars: data_dir.join("vars.json"),
        plugins: data_dir.join("plugins"),
        rates_history: data_dir.join("rates_history.json"),
        notes: data_dir.join("notes.json"),
        timers: data_dir.join("timers.json"),
        backups: data_dir.join("backups"),
        rollback_dir: data_dir.join("rollback"),
        rollback_exe: data_dir.join("rollback").join("previous.exe"),
        rollback_meta: data_dir.join("rollback.json"),
    };
    let mut errors = Vec::new();
    for dir in [
        &paths.scripts,
        &paths.plugins,
        &paths.backups,
        &paths.rollback_dir,
    ] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            errors.push(format!("{}: {e}", dir.display()));
        }
    }

    let (config, config_error) = app::load_config(&paths.config, Config::default);
    if let Some(error) = config_error {
        errors.push(error);
    }

    if let Ok(Some(host)) = &host
        && let Err(e) = host.set_clipboard(app::clipboard_options(&config.clipboard))
    {
        errors.push(format!("Clipboard history: {e}"));
    }

    let blurred = runtime.signal(false);
    let appearance = runtime.signal(config.appearance.clone());
    let accessibility = runtime.signal(config.accessibility);
    let look = theme::install(
        &runtime,
        cx.ui.theme(),
        blurred.clone(),
        appearance.clone(),
        accessibility.clone(),
        cx.tasks.clone(),
    );

    let (history, create_clipboard, cleanup_clips) =
        match storage::load::<History>(&paths.clipboard) {
            Ok(Some(history)) => (history, false, true),
            Ok(None) => (History::default(), true, true),
            Err(e) => {
                errors.push(e.to_string());
                (History::default(), false, false)
            }
        };
    let (frecency, create_frecency) = match storage::load::<Frecency>(&paths.frecency) {
        Ok(Some(frecency)) => (frecency, false),
        Ok(None) => (Frecency::default(), true),
        Err(e) => {
            errors.push(e.to_string());
            (Frecency::default(), false)
        }
    };

    let scripts = app::discover_scripts(&paths, &config);
    let calc_history = storage::load::<CalcHistory>(&paths.calc_history)
        .ok()
        .flatten()
        .unwrap_or_default();
    let variables = storage::load::<std::collections::HashMap<String, f64>>(&paths.vars)
        .ok()
        .flatten()
        .unwrap_or_default();
    let historical_rates =
        storage::load::<std::collections::HashMap<String, Rates>>(&paths.rates_history)
            .ok()
            .flatten()
            .unwrap_or_default();
    let notes_store = match storage::load::<Notes>(&paths.notes) {
        Ok(Some(notes)) => notes,
        Ok(None) => Notes::new(),
        Err(e) => {
            errors.push(e.to_string());
            Notes::new()
        }
    };
    let timers_store = match storage::load::<Timers>(&paths.timers) {
        Ok(Some(timers)) => timers,
        Ok(None) => Timers::new(),
        Err(e) => {
            errors.push(e.to_string());
            Timers::new()
        }
    };
    let time = shell::local_time();
    let today =
        snap_core::dates::Date::new(i32::from(time.year), time.month, time.day).unwrap_or_default();
    let sources = Sources {
        config,
        apps: Vec::new(),
        scripts,
        files: Vec::new(),
        windows: Vec::new(),
        history,
        frecency,
        today,
        update: None,
        rates: None,
        processes: Vec::new(),
        calc_history,
        variables,
        historical_rates,
        browser_entries: Vec::new(),
        recent_documents: Vec::new(),
        notes: notes_store.list().to_vec(),
        timers: timers_store.list().to_vec(),
        color: None,
    };
    let engine = Engine::new(sources);

    let displays = cx.window_info.displays.clone();
    let app = app::App::new(app::AppInit {
        window: cx.window.clone(),
        windows: cx.windows.clone(),
        tasks: cx.tasks.clone(),
        runtime,
        tx,
        wake,
        displays,
        engine,
        paths,
        icons: icon_cache,
        blurred,
        appearance,
        accessibility,
        notes_store,
        timers_store,
        startup_errors: errors,
        create_clipboard,
        create_frecency,
        cleanup_clips,
        window_width,
        window_height,
    });
    app.keep(look);
    *app_cell.borrow_mut() = Rc::downgrade(&app);

    match host {
        Ok(host) => *app.host.borrow_mut() = host,
        Err(e) => app.add_startup_error(format!("Background host: {e}")),
    }

    {
        let engine = app.engine.borrow();
        let config = &engine.sources.config;
        if let Some(host) = app.host.borrow().as_ref() {
            if let Err(e) = host.set_hotkey(&config.hotkey) {
                app.add_startup_error(format!("Hotkey {:?}: {e}", config.hotkey));
                app.set_hotkey_ok(false);
            }
            let hotkeys: Vec<String> = config
                .hotkeys
                .iter()
                .map(|entry| entry.hotkey.clone())
                .collect();
            match host.set_item_hotkeys(&hotkeys) {
                Ok(results) => {
                    for (entry, result) in config.hotkeys.iter().zip(results) {
                        if let Err(e) = result {
                            app.add_startup_error(format!("Shortcut {:?}: {e}", entry.hotkey));
                            app.set_hotkey_ok(false);
                        }
                    }
                }
                Err(e) => {
                    app.add_startup_error(format!("Shortcuts: {e}"));
                    app.set_hotkey_ok(false);
                }
            }
        } else {
            app.set_hotkey_ok(false);
        }
        if let Err(e) = shell::set_launch_at_login(config.launch_at_login) {
            app.add_startup_error(format!("Launch at login: {e}"));
        }
    }

    app.start_background();
    cx.render(ui::root(app.clone()));
    app.style_when_ready(cx.window_info.ready.clone());
    if std::env::var("SNAPLAUNCHER_SHOW").is_ok_and(|value| value == "1") {
        app.show();
    }
    if let Some(command) = initial_command {
        app.handle_command(&command);
    }
}
