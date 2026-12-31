use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use snap_core::{
    clipboard::Clip,
    config::{Appearance, Config, expand_snippet},
    engine::Engine,
    fuzzy,
    model::{Action, App as AppEntry, Effect, Item, Section, View},
    script, storage,
};
use snap_win::{
    Pane, apps, files, gpu,
    host::{self, Host, HostEvent},
    icon::Rgba,
    input,
    launcher::Launcher,
    shell, system, window,
};
use zgx::{
    compose::{NodeHandle, RowAlign, VariableHeights},
    reactive::{Effect as ReactiveEffect, Runtime, Signal},
};
use zgx_desktop::{DisplayInfo, RemoteWake, TaskSpawner, WindowFactory, WindowHandle};

use crate::{
    file_search::Searches,
    icons::IconCache,
    snapshot::{Snapshot, SnapshotSaver},
    theme,
};

pub const WIDTH: f32 = 750.;
pub const HEIGHT: f32 = 480.;
/// The clear gap between the panel and the action bar under it.
pub const GAP: f32 = 8.;
pub const BAR_HEIGHT: f32 = 56.;
pub const PANEL_HEIGHT: f32 = HEIGHT - GAP - BAR_HEIGHT;
/// The corner radius of both.
pub const RADIUS: f32 = 16.;

pub const HEADER_HEIGHT: f32 = 32.;
pub const ITEM_HEIGHT: f32 = 44.;
pub const ANSWER_HEIGHT: f32 = 104.;

const PAGE_ITEMS: usize = 7;
const APP_RESCAN_AFTER: Duration = Duration::from_secs(5 * 60);
const FILE_INDEX_LIMIT: usize = 200_000;

#[derive(Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub clipboard: PathBuf,
    pub frecency: PathBuf,
    pub scripts: PathBuf,
}

pub enum Incoming {
    Host(HostEvent),
    Apps(Vec<AppEntry>),
    Files {
        generation: u64,
        files: Vec<PathBuf>,
    },
    FileResults {
        generation: u64,
        sections: Vec<Section>,
    },
    Icon {
        name: Arc<str>,
        rgba: Option<Rgba>,
    },
    Paste(Result<(), String>),
    SaveError(String),
}

/// Result positions count only selectable items, not section headers.
#[derive(PartialEq)]
pub enum Row {
    Header(String),
    Item(usize),
    Answer(usize),
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Self::Header(_) => HEADER_HEIGHT,
            Self::Item(_) => ITEM_HEIGHT,
            Self::Answer(_) => ANSWER_HEIGHT,
        }
    }
}

pub struct AppInit {
    pub window: WindowHandle,
    pub windows: WindowFactory,
    pub tasks: TaskSpawner,
    pub runtime: Runtime,
    pub tx: Sender<Incoming>,
    pub wake: RemoteWake,
    pub displays: Signal<Vec<DisplayInfo>>,
    pub engine: Engine,
    pub paths: Paths,
    pub icons: IconCache,
    pub blurred: Signal<bool>,
    pub appearance: Signal<Appearance>,
    pub startup_errors: Vec<String>,
    pub create_clipboard: bool,
    pub create_frecency: bool,
}

pub struct App {
    pub window: WindowHandle,
    pub windows: WindowFactory,
    pub tasks: TaskSpawner,
    pub runtime: Runtime,
    pub tx: Sender<Incoming>,
    pub wake: RemoteWake,
    pub displays: Signal<Vec<DisplayInfo>>,
    pub query: Signal<String>,
    pub view: Signal<View>,
    pub items: Signal<Vec<Arc<Item>>>,
    pub rows: Signal<Vec<Row>>,
    pub selection: Signal<usize>,
    pub panel_open: Signal<bool>,
    pub panel_actions: Signal<Rc<[Action]>>,
    pub panel_selection: Signal<usize>,
    pub status: Signal<Option<String>>,
    pub list_offset: Signal<f32>,
    pub panel_query: Signal<String>,
    pub preview_offset: Signal<f32>,
    pub heights: VariableHeights,
    pub field: RefCell<Option<NodeHandle>>,
    pub main_list: RefCell<Option<NodeHandle>>,
    pub panel_field: RefCell<Option<NodeHandle>>,
    pub engine: RefCell<Engine>,
    pub icons: IconCache,
    pub host: RefCell<Option<Host>>,
    pub paths: Paths,
    launcher: RefCell<Option<Launcher>>,
    /// Whether there is blur behind the panel and the action bar. Without it
    /// they are solid.
    blurred: Signal<bool>,
    appearance: Signal<Appearance>,
    /// Which of the appearance changes to save is the last one.
    appearance_change: Cell<u64>,
    settings: RefCell<Option<WindowHandle>>,
    /// Told when another app's window comes to the front.
    left: RefCell<Option<Box<dyn Fn()>>>,
    this: Weak<Self>,
    scale: Cell<f64>,
    visible: Cell<bool>,
    last_foreground: Cell<Option<isize>>,
    scanning_apps: Cell<bool>,
    last_scan: Cell<Option<Instant>>,
    files_generation: Arc<AtomicU64>,
    searches: Searches,
    file_search_pending: Cell<bool>,
    deferred_action: Cell<Option<usize>>,
    last_pointer: Cell<Option<(f32, f32)>>,
    pointer_moved: Cell<bool>,
    last_query: RefCell<String>,
    last_panel_query: RefCell<String>,
    effects: RefCell<Vec<ReactiveEffect>>,
    saver: SnapshotSaver,
}

impl App {
    pub fn new(init: AppInit) -> Rc<Self> {
        let AppInit {
            window,
            windows,
            tasks,
            runtime,
            tx,
            wake,
            displays,
            engine,
            paths,
            icons,
            blurred,
            appearance,
            startup_errors,
            create_clipboard,
            create_frecency,
        } = init;
        let clipboard = paths.clipboard.clone();
        let frecency = paths.frecency.clone();
        let report_save_error = {
            let tx = tx.clone();
            let wake = wake.clone();
            move |error| {
                let _ = tx.send(Incoming::SaveError(error));
                wake.wake();
            }
        };
        let saver = SnapshotSaver::spawn(
            move |snapshot| match snapshot {
                Snapshot::Clipboard(value) => storage::save_snapshot(&clipboard, value),
                Snapshot::Frecency(value) => storage::save_snapshot(&frecency, value),
            },
            report_save_error,
        );
        let searches = {
            let tx = tx.clone();
            let wake = wake.clone();
            Searches::spawn(move |generation, sections| {
                let _ = tx.send(Incoming::FileResults {
                    generation,
                    sections,
                });
                wake.wake();
            })
        };
        let status = if startup_errors.is_empty() {
            None
        } else {
            Some(startup_errors.join(" · "))
        };
        let heights = VariableHeights::new(&runtime, 0, ITEM_HEIGHT);
        let app = Rc::new_cyclic(|this| Self {
            window,
            windows,
            tasks,
            query: runtime.signal(String::new()),
            view: runtime.signal(View::Root),
            items: runtime.signal(Vec::new()),
            rows: runtime.signal(Vec::new()),
            selection: runtime.signal(0_usize),
            panel_open: runtime.signal(false),
            panel_actions: runtime.signal(Rc::default()),
            panel_selection: runtime.signal(0_usize),
            status: runtime.signal(status),
            list_offset: runtime.signal(0.0_f32),
            panel_query: runtime.signal(String::new()),
            preview_offset: runtime.signal(0.0_f32),
            heights,
            field: RefCell::new(None),
            main_list: RefCell::new(None),
            panel_field: RefCell::new(None),
            engine: RefCell::new(engine),
            icons,
            host: RefCell::new(None),
            paths,
            tx,
            wake,
            displays,
            runtime,
            launcher: RefCell::new(None),
            blurred,
            appearance,
            appearance_change: Cell::new(0),
            settings: RefCell::new(None),
            left: RefCell::new(None),
            this: this.clone(),
            scale: Cell::new(1.),
            visible: Cell::new(false),
            last_foreground: Cell::new(None),
            scanning_apps: Cell::new(false),
            last_scan: Cell::new(None),
            files_generation: Arc::new(AtomicU64::new(0)),
            searches,
            file_search_pending: Cell::new(false),
            deferred_action: Cell::new(None),
            last_pointer: Cell::new(None),
            pointer_moved: Cell::new(false),
            last_query: RefCell::new(String::new()),
            last_panel_query: RefCell::new(String::new()),
            effects: RefCell::new(Vec::new()),
            saver,
        });
        app.refresh(true);
        app.install_query_effect();
        if create_clipboard {
            let history = app.engine.borrow().sources.history.clone();
            if let Err(e) = app.saver.save(Snapshot::Clipboard(history)) {
                app.add_startup_error(format!("Save clipboard: {e}"));
            }
        }
        if create_frecency {
            let frecency = app.engine.borrow().sources.frecency.clone();
            if let Err(e) = app.saver.save(Snapshot::Frecency(frecency)) {
                app.add_startup_error(format!("Save frecency: {e}"));
            }
        }
        app
    }

    /// Keeps `effect` running as long as the app.
    pub fn keep(&self, effect: ReactiveEffect) {
        self.effects.borrow_mut().push(effect);
    }

    fn install_query_effect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let effect = self.runtime.effect(move || {
            if let Some(app) = weak.upgrade() {
                app.query.with(|_| ());
                // Only edits should rerun this effect, not the layout signals it updates.
                app.runtime.untracked(|| app.sync_query());
            }
        });
        self.effects.borrow_mut().push(effect);
        let weak = Rc::downgrade(self);
        let effect = self.runtime.effect(move || {
            if let Some(app) = weak.upgrade() {
                app.panel_query.with(|_| ());
                app.sync_panel_query();
            }
        });
        self.effects.borrow_mut().push(effect);
    }

    /// The native window is made after its content is built.
    pub fn style_when_ready(self: &Rc<Self>, ready: Signal<bool>) {
        let weak = Rc::downgrade(self);
        let effect = self.runtime.effect(move || {
            if !ready.get() {
                return;
            }
            let Some(app) = weak.upgrade() else {
                return;
            };
            let made = window::own("SnapLauncher")
                .ok_or_else(|| "its own window wasn't found".to_owned())
                .and_then(|hwnd| Launcher::new(hwnd).map_err(|e| e.to_string()));
            match made {
                Ok(launcher) => {
                    *app.launcher.borrow_mut() = Some(launcher);
                    app.shape(1.);
                    if app.visible.get() {
                        app.put_on_screen();
                    }
                }
                Err(e) => app.add_startup_error(format!("Window: {e}")),
            }
            // Drawn, then shown for good: cloaked, unless it is wanted already.
            app.window.set_visible(true);
        });
        self.effects.borrow_mut().push(effect);
    }

    pub fn add_startup_error(&self, message: impl Into<String>) {
        self.push_error(message.into());
    }

    fn push_error(&self, message: String) {
        let next = match self.status.with_untracked(Clone::clone) {
            Some(old) if !old.is_empty() => format!("{old} · {message}"),
            _ => message,
        };
        self.status.set(Some(next));
    }

    pub fn report_error(&self, message: impl Into<String>) {
        self.push_error(message.into());
        if self.visible.get() {
            self.window.wake();
        } else {
            self.reveal();
        }
    }

    fn reveal(&self) {
        if self.visible.replace(true) {
            return;
        }
        self.put_on_screen();
    }

    pub fn start_background(&self) {
        // Only a frame's delay hangs on it: nothing to report where it fails.
        std::thread::spawn(|| drop(gpu::draw_where_shown()));
        self.maybe_scan_apps();
        self.spawn_files_index();
    }

    /// The root is drawn and waiting (`hide`): on screen first, the rest after.
    pub fn show(&self) {
        self.reveal();
        let list = window::list();
        // The z-order's first may be an always-on-top window nobody is using:
        // only where the tracked one is gone.
        let tracked = self.last_foreground.get();
        if !list.iter().any(|w| Some(w.hwnd) == tracked) {
            self.last_foreground.set(list.first().map(|w| w.hwnd));
        }
        self.engine.borrow_mut().sources.windows = list;
        self.focus_field();
        self.maybe_scan_apps();
    }

    pub fn hide(&self) {
        if self.hide_window() {
            // An action may have changed frecency even with an empty query.
            self.reset_view(View::Root);
        }
    }

    fn hide_window(&self) -> bool {
        if !self.visible.replace(false) {
            return false;
        }
        if let Some(launcher) = self.launcher.borrow().as_ref() {
            launcher.hide(self.last_foreground.get());
        }
        self.last_pointer.set(None);
        self.pointer_moved.set(false);
        true
    }

    pub fn on_pointer_move(&self, x: f32, y: f32) {
        let moved = self
            .last_pointer
            .get()
            .is_some_and(|(last_x, last_y)| (last_x - x).abs() > 0.01 || (last_y - y).abs() > 0.01);
        self.last_pointer.set(Some((x, y)));
        self.pointer_moved.set(moved);
    }

    pub fn pointer_moved(&self) -> bool {
        self.pointer_moved.get()
    }

    pub fn toggle(&self) {
        if self.visible.get() {
            self.hide();
        } else {
            self.show();
        }
    }

    fn put_on_screen(&self) {
        let launcher = self.launcher.borrow();
        let Some(launcher) = launcher.as_ref() else {
            return;
        };
        // A 1x1 window's place says which display the pointer is on.
        let (x, y) = window::launcher_position((1, 1));
        let scale = self.displays.with_untracked(|displays| {
            displays
                .iter()
                .find(|d| {
                    let (left, top) = d.position;
                    (left..left + d.size.0 as i32).contains(&x)
                        && (top..top + d.size.1 as i32).contains(&y)
                })
                .or_else(|| displays.iter().find(|d| d.primary))
                .map_or(1.0, |d| d.scale_factor)
        });
        let width = (f64::from(WIDTH) * scale).round() as u32;
        let height = (f64::from(HEIGHT) * scale).round() as u32;
        let (x, y) = window::launcher_position((width, height));
        self.shape(scale);
        launcher.show((x, y, width as i32, height as i32));
    }

    /// Puts the blur behind the panel and the action bar, clear of their gap.
    fn shape(&self, scale: f64) {
        if let Some(launcher) = self.launcher.borrow().as_ref() {
            let frost = self.appearance.with_untracked(|a| a.frost);
            launcher.frost(theme::frost_sigma(frost) * scale as f32);
        }
        if self.scale.replace(scale) == scale && self.blurred.with_untracked(|on| *on) {
            return;
        }
        let launcher = self.launcher.borrow();
        let Some(launcher) = launcher.as_ref() else {
            return;
        };
        let scale = scale as f32;
        let pane = |y: f32, height: f32| Pane {
            x: 0.,
            y: y * scale,
            width: WIDTH * scale,
            height: height * scale,
        };
        let panes = [pane(0., PANEL_HEIGHT), pane(PANEL_HEIGHT + GAP, BAR_HEIGHT)];
        self.blurred.set(launcher.shape(&panes, RADIUS * scale));
    }

    fn active_field(&self) -> Option<NodeHandle> {
        if self.panel_open.with_untracked(|open| *open) {
            self.panel_field.borrow().clone()
        } else {
            self.field.borrow().clone()
        }
    }

    fn focus_field(&self) {
        if let Some(handle) = self.active_field() {
            handle.focus();
            // Native activation can finish after the first focus request.
            // Never send its retry to a dismissed window or a stale field.
            let weak = self.this.clone();
            self.tasks.spawn(async move {
                zgx::timer::sleep(Duration::from_millis(35)).await;
                if let Some(app) = weak.upgrade()
                    && app.visible.get()
                    && let Some(field) = app.active_field()
                {
                    field.focus();
                }
            });
        }
    }

    pub fn on_incoming(&self, event: Incoming) {
        match event {
            Incoming::Host(event) => self.on_host_event(event),
            Incoming::Apps(apps) => {
                self.scanning_apps.set(false);
                self.last_scan.set(Some(Instant::now()));
                let mut engine = self.engine.borrow_mut();
                if engine.sources.apps != apps {
                    engine.sources.apps = apps;
                    engine.rebuild();
                    drop(engine);
                    if self.current_view() == View::Root {
                        self.refresh(false);
                    }
                }
            }
            Incoming::Files { generation, files } => {
                if generation != self.files_generation.load(Ordering::Relaxed) {
                    return;
                }
                if let Err(error) = self.searches.replace(files) {
                    self.report_error(error);
                } else if self.current_view() == View::Files {
                    self.refresh(false);
                }
            }
            Incoming::FileResults {
                generation,
                sections,
            } => {
                if self.current_view() != View::Files || !self.searches.is_current(generation) {
                    return;
                }
                self.file_search_pending.set(false);
                self.apply_sections(sections, false);
                if let Some(index) = self.deferred_action.take() {
                    self.run_action(index);
                }
            }
            Incoming::Icon { name, rgba } => {
                self.icons.store(name, rgba);
            }
            Incoming::Paste(result) => {
                if let Err(e) = result {
                    self.report_error(format!("Paste failed: {e}"));
                }
            }
            Incoming::SaveError(message) => {
                self.report_error(message);
            }
        }
    }

    fn on_host_event(&self, event: HostEvent) {
        match event {
            HostEvent::Toggle => self.toggle(),
            HostEvent::ClipboardText(text) => self.on_clipboard_text(text),
            HostEvent::ForegroundChanged(hwnd) => {
                self.last_foreground.set(Some(hwnd));
                if let Some(left) = self.left.borrow().as_ref() {
                    left();
                }
                if self.visible.get() {
                    self.hide();
                }
            }
            HostEvent::TraySettings => self.open_settings(),
            HostEvent::TrayQuit => self.run_effect(Effect::Quit, View::Root),
        }
    }

    fn on_clipboard_text(&self, text: String) {
        let (enabled, max) = {
            let engine = self.engine.borrow();
            (
                engine.sources.config.clipboard.enabled,
                engine.sources.config.clipboard.max_items,
            )
        };
        if !enabled {
            return;
        }
        let changed = {
            let mut engine = self.engine.borrow_mut();
            engine.sources.history.push(&text, now_secs(), max)
        };
        if changed {
            self.save_history();
            if self.current_view() == View::Clipboard {
                self.refresh(false);
            }
        }
    }

    fn current_view(&self) -> View {
        self.view.with_untracked(|v| *v)
    }

    fn sync_panel_query(&self) {
        if query_changed(&self.panel_query, &self.last_panel_query) {
            self.refresh_panel(true);
        }
    }

    fn sync_query(&self) {
        if query_changed(&self.query, &self.last_query) {
            self.selection.set(0);
            self.refresh(true);
        }
    }

    fn refresh(&self, reset_scroll: bool) {
        let view = self.current_view();
        if view == View::Files {
            if reset_scroll {
                self.list_offset.set(0.0);
                self.deferred_action.set(None);
            }
            let query = self.query.with_untracked(Clone::clone);
            let usage = self.engine.borrow().sources.frecency.clone();
            self.file_search_pending.set(true);
            if let Err(error) = self.searches.search(query, usage) {
                self.file_search_pending.set(false);
                self.apply_sections(Vec::new(), true);
                self.report_error(error);
            }
            return;
        }
        let sections = self
            .query
            .with_untracked(|query| self.engine.borrow().search(view, query, now_secs()));
        self.apply_sections(sections, reset_scroll);
    }

    fn apply_sections(&self, sections: Vec<Section>, reset_scroll: bool) {
        let len = sections
            .iter()
            .map(|section| section.items.len())
            .sum::<usize>();
        let mut items = Vec::new();
        let mut rows = Vec::with_capacity(len + sections.len());
        for section in sections {
            if section.items.is_empty() {
                continue;
            }
            rows.push(Row::Header(section.title));
            for (i, item) in section.items.iter().enumerate() {
                let index = items.len() + i;
                rows.push(if item.kind == "Calculator" {
                    Row::Answer(index)
                } else {
                    Row::Item(index)
                });
            }
            if section.items.len() == len {
                items = section.items;
            } else {
                items.reserve(len - items.len());
                items.extend(section.items);
            }
        }
        // Publish one consistent list. A changed title or item is not a change
        // to the virtual list's height index or mounted row kinds.
        self.runtime.batch(|| {
            let layout_changed = self.rows.with_untracked(|old| {
                old.len() != rows.len()
                    || old.iter().zip(&rows).any(|(a, b)| a.height() != b.height())
            });
            if layout_changed && let Err(e) = self.heights.replace(rows.iter().map(Row::height)) {
                self.push_error(format!("Layout: {e}"));
            }
            self.rows.set(rows);
            self.items.set(items);
            let old = self.selection.with_untracked(|s| *s);
            let next = old.min(len.saturating_sub(1));
            if next != old {
                self.selection.set(next);
            }
            if reset_scroll || len == 0 {
                self.list_offset.set(0.0);
            }
            if self.panel_open.with_untracked(|open| *open) {
                self.refresh_panel(false);
            }
        });
    }

    fn refresh_panel(&self, reset_selection: bool) {
        if !self.panel_open.with_untracked(|open| *open) {
            return;
        }
        let actions = self
            .with_selected_untracked(|item| {
                self.panel_query
                    .with_untracked(|query| filtered_actions(&item.actions, query.trim()))
            })
            .unwrap_or_default();
        let len = actions.len();
        self.panel_actions.set(actions);
        let old = self.panel_selection.with_untracked(|s| *s);
        let next = if reset_selection {
            0
        } else {
            old.min(len.saturating_sub(1))
        };
        if next != old {
            self.panel_selection.set(next);
        }
    }

    fn with_selected_untracked<R>(&self, read: impl FnOnce(&Item) -> R) -> Option<R> {
        let index = self.selection.with_untracked(|s| *s);
        self.items
            .with_untracked(|items| items.get(index).map(Arc::as_ref).map(read))
    }

    /// `read` of the selected item, following it.
    pub fn with_selected<R>(&self, read: impl FnOnce(&Item) -> R) -> Option<R> {
        let index = self.selection.get();
        self.items
            .with(|items| items.get(index).map(Arc::as_ref).map(read))
    }

    pub fn preview_text(&self) -> String {
        self.with_selected(|item| {
            // max_by_key keeps the last tie; prefer the first action in menu order.
            let best = item
                .actions
                .iter()
                .rev()
                .filter_map(|action| match &action.effect {
                    Effect::Copy(text) | Effect::Paste(text) => Some(text),
                    _ => None,
                })
                .max_by_key(|text| text.len());
            match best {
                Some(text) => text.to_string(),
                None if item.subtitle.is_empty() => item.title.clone(),
                None => format!("{}\n{}", item.title, item.subtitle),
            }
        })
        .unwrap_or_default()
    }

    /// What Enter runs now: the open menu's action, else the item's first.
    pub fn enter_title(&self) -> Option<&'static str> {
        if self.panel_open.get() {
            let index = self.panel_selection.get();
            return self
                .panel_actions
                .with(|actions| actions.get(index).map(|action| action.title));
        }
        self.with_selected(|item| item.actions.first().map(|action| action.title))?
    }

    /// Runs what Enter does.
    pub fn run_enter(&self) {
        if self.panel_open.with_untracked(|open| *open) {
            self.run_panel_action(self.panel_selection.with_untracked(|s| *s));
        } else {
            self.run_action(0);
        }
    }

    /// Read a clipboard row's metadata without copying the saved text.
    pub fn with_clip<R>(&self, item: &Item, read: impl FnOnce(&Clip) -> R) -> Option<R> {
        let id: u64 = item.id.strip_prefix("clip:")?.parse().ok()?;
        self.engine
            .borrow()
            .sources
            .history
            .iter()
            .find(|clip| clip.id == id)
            .map(read)
    }

    pub fn enter_view(&self, view: View) {
        self.reset_view(view);
        self.focus_field();
    }

    fn reset_view(&self, view: View) {
        if self.file_search_pending.replace(false) {
            self.searches.cancel();
        }
        self.deferred_action.set(None);
        self.panel_open.set(false);
        self.panel_actions.set(Rc::default());
        self.panel_selection.set(0);
        self.view.set(view);
        if view == View::Files {
            self.apply_sections(Vec::new(), true);
        }
        self.last_query.borrow_mut().clear();
        self.query.set(String::new());
        self.selection.set(0);
        self.list_offset.set(0.0);
        self.refresh(true);
    }

    pub fn leave_view(&self) {
        if self.current_view() != View::Root {
            self.enter_view(View::Root);
        }
    }

    pub fn on_key(&self, cx: &mut zgx::input::EventContext) {
        use zgx::input::{EventPhase, InputEvent};
        if cx.phase == EventPhase::Bubble {
            return;
        }
        let InputEvent::KeyDown {
            key,
            modifiers,
            repeat,
        } = &cx.event
        else {
            return;
        };
        // Text edits reach the field after this handler. Only commands that
        // consume results need to flush a pending edit before the next effect.
        use zgx::input::Key;
        if matches!(key, Key::Character(_)) && !modifiers.control {
            return;
        }
        if matches!(
            key,
            Key::ArrowDown | Key::ArrowUp | Key::PageDown | Key::PageUp | Key::Enter
        ) || matches!(key, Key::Character(ch) if modifiers.control && ch.eq_ignore_ascii_case("k"))
        {
            if self.panel_open.with_untracked(|open| *open) {
                self.sync_panel_query();
            } else {
                self.sync_query();
            }
        }
        if self.handle_key(key, *modifiers, *repeat) {
            cx.prevent_default();
            cx.stop_propagation();
        }
    }

    fn handle_key(
        &self,
        key: &zgx::input::Key,
        modifiers: zgx::input::Modifiers,
        repeat: bool,
    ) -> bool {
        use zgx::input::Key;
        let ctrl = modifiers.control;
        if self.panel_open.with_untracked(|open| *open) {
            return match key {
                Key::ArrowDown => {
                    self.move_panel_selection(1);
                    true
                }
                Key::ArrowUp => {
                    self.move_panel_selection(-1);
                    true
                }
                Key::Enter => {
                    if !repeat {
                        self.run_enter();
                    }
                    true
                }
                Key::Escape => {
                    if !repeat {
                        self.close_panel();
                    }
                    true
                }
                Key::Character(ch) if ctrl && ch.eq_ignore_ascii_case("k") => {
                    if !repeat {
                        self.close_panel();
                    }
                    true
                }
                _ => false,
            };
        }
        match key {
            Key::ArrowDown => {
                self.move_selection(1);
                true
            }
            Key::ArrowUp => {
                self.move_selection(-1);
                true
            }
            Key::PageDown => {
                self.move_selection_page(1);
                true
            }
            Key::PageUp => {
                self.move_selection_page(-1);
                true
            }
            Key::Enter => {
                if !repeat {
                    self.run_action(usize::from(ctrl));
                }
                true
            }
            Key::Escape => {
                if !repeat {
                    self.escape();
                }
                true
            }
            Key::Backspace
                if !modifiers.control
                    && !modifiers.alt
                    && !modifiers.meta
                    && self.query.with_untracked(String::is_empty)
                    && self.current_view() != View::Root =>
            {
                self.leave_view();
                true
            }
            Key::Character(ch) if ctrl && ch.eq_ignore_ascii_case("k") => {
                if !repeat {
                    self.toggle_panel();
                }
                true
            }
            _ => false,
        }
    }

    pub fn escape(&self) {
        if self.panel_open.with_untracked(|open| *open) {
            self.close_panel();
        } else if !self.query.with_untracked(String::is_empty) {
            self.query.set(String::new());
            self.sync_query();
            self.focus_field();
        } else if self.current_view() != View::Root {
            self.leave_view();
        } else if self.hide_window() {
            // Escape ran no action: the empty root results are already current.
            self.selection.set(0);
            self.list_offset.set(0.0);
        }
    }

    pub fn toggle_panel(&self) {
        if self.file_search_pending.get() {
            return;
        }
        if self.panel_open.with_untracked(|open| *open) {
            self.close_panel();
            return;
        }
        if self
            .with_selected_untracked(|item| item.actions.is_empty())
            .unwrap_or(true)
        {
            return;
        }
        self.panel_query.set(String::new());
        self.panel_open.set(true);
        self.refresh_panel(true);
        self.focus_field();
    }

    pub fn close_panel(&self) {
        if !self.panel_open.with_untracked(|open| *open) {
            return;
        }
        self.panel_open.set(false);
        self.panel_actions.set(Rc::default());
        self.panel_selection.set(0);
        self.focus_field();
    }

    fn move_selection(&self, delta: isize) {
        let len = self.items.with_untracked(Vec::len);
        if len == 0 {
            return;
        }
        let current = self.selection.with_untracked(|s| *s).min(len - 1);
        let next = if delta >= 0 {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.selection.set(next);
        self.scroll_to_selected();
    }

    fn move_selection_page(&self, direction: isize) {
        let len = self.items.with_untracked(Vec::len);
        if len == 0 {
            return;
        }
        let current = self.selection.with_untracked(|s| *s).min(len - 1);
        let next = if direction >= 0 {
            (current + PAGE_ITEMS).min(len - 1)
        } else {
            current.saturating_sub(PAGE_ITEMS)
        };
        if next != current {
            self.selection.set(next);
            self.scroll_to_selected();
        }
    }

    fn move_panel_selection(&self, delta: isize) {
        let len = self.panel_actions.with_untracked(|actions| actions.len());
        if len == 0 {
            return;
        }
        let current = self.panel_selection.with_untracked(|s| *s).min(len - 1);
        let next = if delta >= 0 {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.panel_selection.set(next);
    }

    fn scroll_to_selected(&self) {
        let selected = self.selection.with_untracked(|s| *s);
        let row = self.rows.with_untracked(|rows| {
            rows.iter()
                .position(|row| matches!(row, Row::Item(i) | Row::Answer(i) if *i == selected))
        });
        if let Some(row) = row
            && let Some(handle) = self.main_list.borrow().as_ref()
            && handle.is_mounted()
        {
            handle.scroll_to_row(row, RowAlign::Nearest);
        }
    }

    fn run_action(&self, index: usize) {
        // Enter may arrive before the worker. Never dispatch an earlier query's row.
        if self.file_search_pending.get() {
            self.deferred_action.set(Some(index));
            return;
        }
        let selected = self.with_selected_untracked(|item| {
            item.actions
                .get(index)
                .map(|action| (item.id.clone(), action.effect.clone()))
        });
        if let Some(Some((id, effect))) = selected {
            self.run_item_action(id, effect, self.current_view());
        }
    }

    fn run_panel_action(&self, index: usize) {
        if self.file_search_pending.get() {
            return;
        }
        let Some(effect) = self
            .panel_actions
            .with_untracked(|actions| actions.get(index).map(|action| action.effect.clone()))
        else {
            return;
        };
        let Some(id) = self.with_selected_untracked(|item| item.id.clone()) else {
            return;
        };
        let view = self.current_view();
        self.close_panel();
        self.run_item_action(id, effect, view);
    }

    fn run_item_action(&self, item_id: String, effect: Effect, from_view: View) {
        self.status.set(None);
        self.record_use(&item_id);
        // "Search Files" offered for what was typed: it goes along.
        let carried =
            (item_id == "web:search-files").then(|| self.query.with_untracked(Clone::clone));
        self.run_effect(effect, from_view);
        if let Some(query) = carried {
            self.query.set(query);
            self.sync_query();
        }
    }

    fn run_effect(&self, effect: Effect, from_view: View) {
        let hides = !matches!(
            effect,
            Effect::Push(_)
                | Effect::DeleteClip(_)
                | Effect::TogglePinClip(_)
                | Effect::ClearClips
                | Effect::Reload
                | Effect::Paste(_)
        );
        if hides {
            self.hide();
        }
        self.dispatch_effect(effect, from_view);
    }

    fn dispatch_effect(&self, effect: Effect, from_view: View) {
        match effect {
            Effect::Open(target) => {
                if let Err(e) = shell::open(&target) {
                    self.report_error(format!("Open failed: {e}"));
                }
            }
            Effect::OpenAsAdmin(target) => {
                if let Err(e) = shell::open_as_admin(&target) {
                    self.report_error(format!("Open as administrator failed: {e}"));
                }
            }
            Effect::Reveal(path) => {
                if let Err(e) = shell::reveal(&path) {
                    self.report_error(format!("Reveal failed: {e}"));
                }
            }
            Effect::OpenUrl(url) => {
                if let Err(e) = shell::open(&url) {
                    self.report_error(format!("Open URL failed: {e}"));
                }
            }
            Effect::Copy(text) => {
                if let Err(e) = input::set_clipboard_text(&text) {
                    self.report_error(format!("Copy failed: {e}"));
                }
            }
            Effect::Paste(text) => {
                let expanded;
                let content = if from_view == View::Snippets && text.contains('{') {
                    let clipboard = if text.contains("{clipboard}") {
                        input::clipboard_text().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    expanded = expand_snippet(&text, &clipboard, shell::local_time());
                    expanded.as_str()
                } else {
                    text.as_ref()
                };
                if let Err(e) = input::set_clipboard_text(content) {
                    self.report_error(format!("Clipboard failed: {e}"));
                    return;
                }
                let Some(hwnd) = self.last_foreground.get() else {
                    self.report_error("Paste failed: no previous window");
                    return;
                };
                self.hide();
                let tx = self.tx.clone();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    let result = input::paste_into(hwnd).map_err(|e| e.to_string());
                    let _ = tx.send(Incoming::Paste(result));
                    wake.wake();
                });
            }
            Effect::RunScript(path) => {
                if let Err(e) = shell::run_script(&path) {
                    self.report_error(format!("Run script failed: {e}"));
                }
            }
            Effect::System(command) => {
                if let Err(e) = system::run(command) {
                    self.report_error(format!("System command failed: {e}"));
                }
            }
            Effect::FocusWindow(hwnd) => {
                if let Err(e) = window::focus(hwnd) {
                    self.report_error(format!("Focus window failed: {e}"));
                }
            }
            Effect::CloseWindow(hwnd) => {
                if let Err(e) = window::close(hwnd) {
                    self.report_error(format!("Close window failed: {e}"));
                }
            }
            Effect::Place(placement) => {
                if let Some(hwnd) = self.last_foreground.get() {
                    if let Err(e) = window::place(hwnd, placement) {
                        self.report_error(format!("Place window failed: {e}"));
                    }
                } else {
                    self.report_error("Place failed: no previous window");
                }
            }
            Effect::Push(view) => {
                self.enter_view(view);
            }
            Effect::DeleteClip(id) => {
                self.engine.borrow_mut().sources.history.remove(id);
                self.save_history();
                self.refresh(false);
            }
            Effect::TogglePinClip(id) => {
                self.engine.borrow_mut().sources.history.toggle_pin(id);
                self.save_history();
                self.refresh(false);
            }
            Effect::ClearClips => {
                if self.engine.borrow_mut().sources.history.clear() {
                    self.save_history();
                    self.refresh(false);
                }
            }
            Effect::OpenSettings => self.open_settings(),
            Effect::EditConfig => {
                if let Err(e) = shell::open(&self.paths.config.to_string_lossy()) {
                    self.report_error(format!("Open config failed: {e}"));
                }
            }
            Effect::Reload => self.reload(),
            Effect::Quit => {
                self.host.borrow_mut().take();
                self.files_generation.fetch_add(1, Ordering::Relaxed);
                self.searches.cancel();
                if let Err(message) = self.saver.close() {
                    shell::error_box(&message);
                }
                self.windows.quit();
            }
        }
    }

    fn record_use(&self, id: &str) {
        if ["win:", "clip:", "calc:", "web:"]
            .iter()
            .any(|prefix| id.starts_with(prefix))
        {
            return;
        }
        let now = now_secs();
        let snapshot = {
            let mut engine = self.engine.borrow_mut();
            engine.sources.frecency.record(id, now);
            engine.sources.frecency.prune(now);
            engine.sources.frecency.clone()
        };
        if let Err(e) = self.saver.save(Snapshot::Frecency(snapshot)) {
            self.report_error(format!("Save frecency: {e}"));
        }
    }

    fn save_history(&self) {
        let snapshot = self.engine.borrow().sources.history.clone();
        if let Err(e) = self.saver.save(Snapshot::Clipboard(snapshot)) {
            self.report_error(format!("Save clipboard: {e}"));
        }
    }

    fn maybe_scan_apps(&self) {
        if self.scanning_apps.get() {
            return;
        }
        let due = self
            .last_scan
            .get()
            .is_none_or(|at| at.elapsed() >= APP_RESCAN_AFTER);
        if !due {
            return;
        }
        self.scanning_apps.set(true);
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let apps = apps::installed();
            let _ = tx.send(Incoming::Apps(apps));
            wake.wake();
        });
    }

    fn spawn_files_index(&self) {
        let current = self.files_generation.clone();
        let generation = current.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let roots = self.engine.borrow().sources.config.file_roots.clone();
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let Some(files) = files::index_cancellable(&roots, FILE_INDEX_LIMIT, || {
                current.load(Ordering::Relaxed) != generation
            }) else {
                return;
            };
            let _ = tx.send(Incoming::Files { generation, files });
            wake.wake();
        });
    }

    /// The settings window, in front: the one open already, if any.
    fn open_settings(&self) {
        let open = self
            .settings
            .borrow()
            .as_ref()
            .filter(|window| !window.is_closed())
            .cloned();
        if open.is_none()
            && let Some(app) = self.this.upgrade()
        {
            *self.settings.borrow_mut() = Some(crate::settings::open(&self.windows, app));
        } else if let Some(hwnd) = window::own(crate::settings::TITLE) {
            // Refused, its taskbar button still brings it up.
            let _ = window::focus(hwnd);
        }
    }

    pub fn config(&self) -> Config {
        self.engine.borrow().sources.config.clone()
    }

    /// Changes config.json and what follows from it. Err, with nothing
    /// changed, says what is in the way.
    pub fn change_config(&self, change: impl FnOnce(&mut Config)) -> Result<(), String> {
        // What the file says by now: it may have been edited by hand since.
        let mut config = match storage::load::<Config>(&self.paths.config) {
            Ok(config) => config.unwrap_or_else(|| self.config()),
            Err(e) => {
                return Err(format!(
                    "Can't read your settings file, so nothing was changed. {e}"
                ));
            }
        };
        let old_hotkey = config.hotkey.clone();
        let old_login = config.launch_at_login;
        change(&mut config);
        self.apply_config(config, old_hotkey, old_login)
    }

    // Keep registration, rollback and persistence out of the per-control closure.
    fn apply_config(
        &self,
        config: Config,
        old_hotkey: String,
        old_login: bool,
    ) -> Result<(), String> {
        let hotkey_changed = config.hotkey != old_hotkey;
        let login_changed = config.launch_at_login != old_login;
        if hotkey_changed {
            self.use_hotkey(&config.hotkey)?;
        }
        if login_changed && let Err(e) = shell::set_launch_at_login(config.launch_at_login) {
            if hotkey_changed {
                let _ = self.use_hotkey(&old_hotkey);
            }
            return Err(format!("Windows refused to change its startup apps: {e}"));
        }
        let was_capturing = self.engine.borrow().sources.config.clipboard.enabled;
        let capture_changed = config.clipboard.enabled != was_capturing;
        if capture_changed
            && let Some(host) = self.host.borrow().as_ref()
            && let Err(e) = host.set_clipboard_enabled(config.clipboard.enabled)
        {
            if hotkey_changed {
                let _ = self.use_hotkey(&old_hotkey);
            }
            if login_changed {
                let _ = shell::set_launch_at_login(old_login);
            }
            return Err(format!("Couldn't change clipboard history: {e}"));
        }
        if let Err(e) = storage::save(&self.paths.config, &config) {
            if capture_changed && let Some(host) = self.host.borrow().as_ref() {
                let _ = host.set_clipboard_enabled(was_capturing);
            }
            if hotkey_changed {
                let _ = self.use_hotkey(&old_hotkey);
            }
            if login_changed {
                let _ = shell::set_launch_at_login(old_login);
            }
            return Err(format!("Couldn't save your settings: {e}"));
        }
        self.appearance.set(config.appearance);
        let mut engine = self.engine.borrow_mut();
        let old = &engine.sources.config;
        let links_changed = old.quicklinks != config.quicklinks;
        let roots_changed = old.file_roots != config.file_roots;
        let refresh = match self.current_view() {
            View::Root => {
                links_changed
                    || old.aliases != config.aliases
                    || old.web_searches != config.web_searches
            }
            View::Snippets => old.snippets != config.snippets,
            _ => false,
        };
        engine.sources.config = config;
        if links_changed {
            engine.rebuild();
        }
        drop(engine);
        if refresh {
            self.refresh(false);
        }
        if roots_changed {
            self.spawn_files_index();
        }
        Ok(())
    }

    /// Shows `appearance` at once, and saves it when no other follows soon:
    /// a slider being dragged makes many.
    pub fn change_appearance(&self, appearance: Appearance) {
        self.appearance.set(appearance);
        let change = self.appearance_change.get().wrapping_add(1);
        self.appearance_change.set(change);
        let this = self.this.clone();
        self.tasks.spawn(async move {
            zgx::timer::sleep(Duration::from_millis(400)).await;
            let Some(app) = this.upgrade() else {
                return;
            };
            if app.appearance_change.get() == change
                && let Err(e) = app.change_config(|config| config.appearance = appearance)
            {
                app.report_error(e);
            }
        });
    }

    fn use_hotkey(&self, hotkey: &str) -> Result<(), String> {
        let host = self.host.borrow();
        let host = host
            .as_ref()
            .ok_or("SnapLauncher's background part isn't running. Restart it.")?;
        host.set_hotkey(hotkey).map_err(|e| {
            if host::is_taken(&e) {
                format!("Another app already uses {hotkey}. Try a different shortcut.")
            } else {
                format!("Windows refused {hotkey}: {e}")
            }
        })
    }

    pub fn on_left(&self, told: Option<Box<dyn Fn()>>) {
        *self.left.borrow_mut() = told;
    }

    /// Lets the hotkey through to the settings window while it records one.
    pub fn pause_hotkey(&self) {
        if let Some(host) = self.host.borrow().as_ref() {
            // Still held, pressing it only opens the launcher.
            let _ = host.pause_hotkey();
        }
    }

    /// Puts back the hotkey `pause_hotkey` let go of.
    pub fn resume_hotkey(&self) -> Result<(), String> {
        self.use_hotkey(&self.engine.borrow().sources.config.hotkey)
    }

    pub fn open_path(&self, path: &Path) -> Result<(), String> {
        shell::open(&path.to_string_lossy())
            .map_err(|e| format!("Couldn't open {}: {e}", path.display()))
    }

    fn reload(&self) {
        let (config, error) = load_config(&self.paths.config, || self.config());
        let mut errors = Vec::new();
        if let Some(error) = error {
            errors.push(error);
        }
        if let Err(e) = std::fs::create_dir_all(&self.paths.scripts) {
            errors.push(format!("{}: {e}", self.paths.scripts.display()));
        }
        let scripts = script::discover(&self.paths.scripts);
        if let Some(host) = self.host.borrow().as_ref() {
            if let Err(e) = host.set_clipboard_enabled(config.clipboard.enabled) {
                errors.push(format!("Clipboard history: {e}"));
            }
            if let Err(e) = host.set_hotkey(&config.hotkey) {
                errors.push(format!("Hotkey {:?}: {e}", config.hotkey));
            }
        } else {
            errors.push("Background host is not running".into());
        }
        if let Err(e) = shell::set_launch_at_login(config.launch_at_login) {
            errors.push(format!("Launch at login: {e}"));
        }
        let appearance = config.appearance;
        {
            let mut engine = self.engine.borrow_mut();
            let rebuild = engine.sources.config.quicklinks != config.quicklinks
                || engine.sources.scripts != scripts;
            engine.sources.config = config;
            engine.sources.scripts = scripts;
            if rebuild {
                engine.rebuild();
            }
        }
        self.appearance.set(appearance);
        if matches!(self.current_view(), View::Root | View::Snippets) {
            self.refresh(false);
        }
        self.spawn_files_index();
        if errors.is_empty() {
            self.status.set(None);
        } else {
            self.status.set(Some(errors.join(" · ")));
            if !self.visible.get() {
                self.reveal();
            }
        }
    }

    pub fn select_hover(&self, index: usize) {
        if self.selection.with_untracked(|s| *s) != index {
            self.selection.set(index);
        }
    }

    pub fn click_item(&self, index: usize) {
        if self.file_search_pending.get() || index >= self.items.with_untracked(Vec::len) {
            return;
        }
        self.selection.set(index);
        self.run_action(0);
    }

    pub fn select_panel_hover(&self, index: usize) {
        if self.panel_selection.with_untracked(|s| *s) != index {
            self.panel_selection.set(index);
        }
    }

    pub fn click_panel_action(&self, index: usize) {
        self.run_panel_action(index);
    }
}

fn query_changed(query: &Signal<String>, last: &RefCell<String>) -> bool {
    query.with_untracked(|query| {
        let mut last = last.borrow_mut();
        if *last == *query {
            return false;
        }
        last.clone_from(query);
        true
    })
}

fn filtered_actions(actions: &[Action], query: &str) -> Rc<[Action]> {
    if query.is_empty() {
        return Rc::from(actions);
    }
    let mut matches: Vec<_> = actions
        .iter()
        .filter_map(|action| fuzzy::score(query, action.title).map(|score| (score, action)))
        .collect();
    matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    matches
        .into_iter()
        .map(|(_, action)| action.clone())
        .collect()
}

/// Read and validate config.json, writing defaults when it is missing.
/// A malformed file falls back without being overwritten.
pub fn load_config(path: &Path, fallback: impl FnOnce() -> Config) -> (Config, Option<String>) {
    match storage::load::<Config>(path) {
        Ok(Some(config)) => (config, None),
        Ok(None) => {
            let config = Config::default();
            let error = storage::save(path, &config)
                .err()
                .map(|e| format!("Save config: {e}"));
            (config, error)
        }
        Err(e) => (fallback(), Some(e.to_string())),
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn view_name(view: View) -> &'static str {
    match view {
        View::Root => "Root",
        View::Clipboard => "Clipboard",
        View::Files => "Files",
        View::Windows => "Windows",
        View::Snippets => "Snippets",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtering_tied_actions_preserves_their_targets_and_order() {
        let actions = [
            Action {
                title: "Open",
                effect: Effect::Open("first".into()),
            },
            Action {
                title: "Delete",
                effect: Effect::DeleteClip(42),
            },
            Action {
                title: "Open",
                effect: Effect::Open("second".into()),
            },
        ];
        let matches = filtered_actions(&actions, "open");
        assert_eq!(matches.as_ref(), &[actions[0].clone(), actions[2].clone()]);
    }
}
