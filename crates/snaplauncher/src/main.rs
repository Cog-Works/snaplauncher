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
    storage,
};
use snap_win::{gpu, host::Host, shell};
use zgx::compose::column;
use zgx_desktop::{Application, FontData, WindowContext, WindowLevel, WindowOptions};

fn main() -> Result<(), Box<dyn Error>> {
    gpu::use_direct3d_11();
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
        .run(move |cx| build(cx, window_width, window_height))
}

fn build(cx: &mut WindowContext, window_width: f32, window_height: f32) {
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
    };
    let mut errors = Vec::new();
    for dir in [&paths.scripts, &paths.plugins] {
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
    let look = theme::install(
        &runtime,
        cx.ui.theme(),
        blurred.clone(),
        appearance.clone(),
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
}
