#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod file_search;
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
    clipboard::History,
    config::Config,
    engine::{Engine, Sources},
    frecency::Frecency,
    script, storage,
};
use snap_win::{gpu, host::Host, shell};
use zgx::compose::column;
use zgx_desktop::{Application, FontData, WindowContext, WindowLevel, WindowOptions};

fn main() -> Result<(), Box<dyn Error>> {
    gpu::use_direct3d_11();
    let options = WindowOptions {
        title: "SnapLauncher".into(),
        width: f64::from(app::WIDTH),
        height: f64::from(app::HEIGHT),
        decorations: false,
        resizable: false,
        visible: false,
        level: WindowLevel::AlwaysOnTop,
        // The blur shows through it from a window of its own (`Backdrop`).
        transparent: true,
        ..Default::default()
    };
    let geist = Arc::<[u8]>::from(include_bytes!("../fonts/Geist.ttf").as_slice());
    Application::new()
        .font(FontData::new(geist)?)
        .window(options)
        .quit_on_last_window_close(false)
        .run(build)
}

fn build(cx: &mut WindowContext) {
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
    };
    let mut errors = Vec::new();
    if let Err(e) = std::fs::create_dir_all(&paths.scripts) {
        errors.push(format!("{}: {e}", paths.scripts.display()));
    }

    let (config, config_error) = app::load_config(&paths.config, Config::default);
    if let Some(error) = config_error {
        errors.push(error);
    }

    if let Ok(Some(host)) = &host
        && config.clipboard.enabled
        && let Err(e) = host.set_clipboard(true, config.clipboard.images)
    {
        errors.push(format!("Clipboard history: {e}"));
    }

    let blurred = runtime.signal(false);
    let appearance = runtime.signal(config.appearance);
    let look = theme::install(&runtime, cx.ui.theme(), blurred.clone(), appearance.clone());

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

    let scripts = script::discover(&paths.scripts);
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
                        }
                    }
                }
                Err(e) => app.add_startup_error(format!("Shortcuts: {e}")),
            }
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
