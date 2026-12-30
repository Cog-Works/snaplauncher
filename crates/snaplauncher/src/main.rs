#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod icons;
mod settings;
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
    let mut application = Application::new();
    for font in [
        include_bytes!("../fonts/Geist.ttf").as_slice(),
        include_bytes!("../fonts/GeistMono.ttf").as_slice(),
    ] {
        application = application.font(FontData::new(Arc::<[u8]>::from(font))?);
    }
    application
        .window(options)
        .quit_on_last_window_close(false)
        .run(|cx| build(cx))
}

fn build(cx: &mut WindowContext) {
    let runtime = cx.ui.runtime.clone();

    let (tx, rx) = mpsc::channel::<app::Incoming>();
    let app_cell: Rc<RefCell<Option<Weak<app::App>>>> = Rc::new(RefCell::new(None));
    let wake_cell = app_cell.clone();
    let wake = cx.windows.remote_wake(move || {
        while let Ok(event) = rx.try_recv() {
            let app = {
                let cell = wake_cell.borrow();
                cell.as_ref().and_then(Weak::upgrade)
            };
            if let Some(app) = app {
                app.on_incoming(event);
            }
        }
    });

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
    };
    let mut errors = Vec::new();
    if let Err(e) = std::fs::create_dir_all(&paths.scripts) {
        errors.push(format!("{}: {e}", paths.scripts.display()));
    }

    let fallback = Config::default();
    let (config, config_error) = app::load_config(&paths.config, &fallback);
    if let Some(error) = config_error {
        errors.push(error);
    }

    let blurred = runtime.signal(false);
    let appearance = runtime.signal(config.appearance);
    let look = theme::install(&runtime, cx.ui.theme(), blurred.clone(), appearance.clone());

    let (history, create_clipboard) = match storage::load::<History>(&paths.clipboard) {
        Ok(Some(history)) => (history, false),
        Ok(None) => (History::default(), true),
        Err(e) => {
            errors.push(e.to_string());
            (History::default(), false)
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
    let sources = Sources {
        config: config.clone(),
        apps: Vec::new(),
        scripts,
        files: Vec::new(),
        windows: Vec::new(),
        history,
        frecency,
    };
    let mut engine = Engine::new(sources);
    engine.rebuild();

    let displays = cx.window_info.displays.clone();
    let app = app::App::new(app::AppInit {
        window: cx.window.clone(),
        windows: cx.windows.clone(),
        tasks: cx.tasks.clone(),
        runtime,
        tx: tx.clone(),
        wake: wake.clone(),
        displays,
        engine,
        paths,
        icons: icon_cache,
        blurred,
        appearance,
        startup_errors: errors,
        create_clipboard,
        create_frecency,
    });
    app.keep(look);
    *app_cell.borrow_mut() = Some(Rc::downgrade(&app));

    let host_result = Host::start({
        let tx = tx.clone();
        let wake = wake.clone();
        move |event| {
            let _ = tx.send(app::Incoming::Host(event));
            wake.wake();
        }
    });
    match host_result {
        Ok(Some(host)) => {
            *app.host.borrow_mut() = Some(host);
        }
        Ok(None) => {
            cx.render(column());
            cx.windows.quit();
            return;
        }
        Err(e) => app.add_startup_error(format!("Background host: {e}")),
    }

    if let Some(host) = app.host.borrow().as_ref() {
        if let Err(e) = host.set_hotkey(&config.hotkey) {
            app.add_startup_error(format!("Hotkey {:?}: {e}", config.hotkey));
        }
    }
    if let Err(e) = shell::set_launch_at_login(config.launch_at_login) {
        app.add_startup_error(format!("Launch at login: {e}"));
    }

    app.start_background();
    cx.render(ui::root(app.clone()));
    app.style_when_ready(cx.window_info.ready.clone());
    if std::env::var("SNAPLAUNCHER_SHOW").is_ok_and(|value| value == "1") {
        app.show();
    }
}
