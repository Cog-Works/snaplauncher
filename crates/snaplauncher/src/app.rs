use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::mpsc::Sender,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use snap_core::{
    clipboard::{Clip, History},
    config::{Appearance, Config, expand_snippet},
    engine::Engine,
    frecency::Frecency,
    fuzzy,
    model::{Action, App as AppEntry, Effect, Item, View},
    script, storage,
};
use snap_win::{
    Pane, apps, files, gpu, host::{self, Host, HostEvent}, icon::Rgba, input, launcher::Launcher, shell, system, window,
};
use zgx::{
    compose::{NodeHandle, RowAlign, VariableHeights},
    reactive::{Effect as ReactiveEffect, Runtime, Signal},
};
use zgx_desktop::{
    DisplayInfo, RemoteWake, TaskSpawner, WindowFactory, WindowHandle,
};

use crate::icons::IconCache;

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
    Files { generation: u64, files: Vec<PathBuf> },
    Icon { name: String, rgba: Option<Rgba> },
    Paste(Result<(), String>),
    SaveError(String),
}

/// What a list row is made of. The list keeps a row for its place and kind,
/// and what it shows follows the results: typing remakes no rows.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum RowKind {
    Header(String),
    Item,
    Answer,
}

#[derive(Clone, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    pub item_index: Option<usize>,
}

impl Row {
    fn height(&self) -> f32 {
        match self.kind {
            RowKind::Header(_) => HEADER_HEIGHT,
            RowKind::Item => ITEM_HEIGHT,
            RowKind::Answer => ANSWER_HEIGHT,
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
    pub items: Signal<Vec<Item>>,
    pub rows: Signal<Vec<Row>>,
    pub selection: Signal<usize>,
    pub panel_open: Signal<bool>,
    pub panel_actions: Signal<Vec<Action>>,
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
    files_generation: Cell<u64>,
    last_pointer: Cell<Option<(f32, f32)>>,
    pointer_moved: Cell<bool>,
    last_query: RefCell<String>,
    last_panel_query: RefCell<String>,
    effects: RefCell<Vec<ReactiveEffect>>,
    history_saver: HistorySaver,
    frecency_saver: FrecencySaver,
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
        let history_saver = HistorySaver::spawn(paths.clipboard.clone(), tx.clone(), wake.clone());
        let frecency_saver = FrecencySaver::spawn(paths.frecency.clone(), tx.clone(), wake.clone());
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
            panel_actions: runtime.signal(Vec::new()),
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
            files_generation: Cell::new(0),
            last_pointer: Cell::new(None),
            pointer_moved: Cell::new(false),
            last_query: RefCell::new(String::new()),
            last_panel_query: RefCell::new(String::new()),
            effects: RefCell::new(Vec::new()),
            history_saver,
            frecency_saver,
        });
        app.refresh(true);
        app.install_query_effect();
        if create_clipboard {
            let history = app.engine.borrow().sources.history.clone();
            if let Err(e) = app.history_saver.save(history) {
                app.add_startup_error(format!("Save clipboard: {e}"));
            }
        }
        if create_frecency {
            let frecency = app.engine.borrow().sources.frecency.clone();
            if let Err(e) = app.frecency_saver.save(frecency) {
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
                let _ = app.query.get();
                app.sync_query();
            }
        });
        self.effects.borrow_mut().push(effect);
        let weak = Rc::downgrade(self);
        let effect = self.runtime.effect(move || {
            if let Some(app) = weak.upgrade() {
                let _ = app.panel_query.get();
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
        if !self.visible.replace(false) {
            return;
        }
        if let Some(launcher) = self.launcher.borrow().as_ref() {
            launcher.hide(self.last_foreground.get());
        }
        self.last_pointer.set(None);
        self.pointer_moved.set(false);
        // Drawn now, while nobody waits for it.
        self.enter_view(View::Root);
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

    pub fn focus_field(&self) {
        let field = if self.panel_open.with_untracked(|open| *open) {
            &self.panel_field
        } else {
            &self.field
        };
        let handle = field.borrow().clone();
        if let Some(handle) = handle {
            handle.focus();
            let delayed = handle.clone();
            self.tasks.spawn(async move {
                zgx::timer::sleep(Duration::from_millis(35)).await;
                delayed.focus();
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
                engine.sources.apps = apps;
                engine.rebuild();
                drop(engine);
                self.refresh(false);
            }
            Incoming::Files { generation, files } => {
                if generation == self.files_generation.get() {
                    self.engine.borrow_mut().sources.files = files;
                    self.refresh(false);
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
            engine
                .sources
                .history
                .push(&text, now_secs(), max)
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
        let query = self.panel_query.with_untracked(Clone::clone);
        if *self.last_panel_query.borrow() != query {
            *self.last_panel_query.borrow_mut() = query;
            self.refresh_panel(true);
        }
    }

    fn sync_query(&self) {
        let query = self.query.with_untracked(Clone::clone);
        let changed = {
            let mut last = self.last_query.borrow_mut();
            if *last == query {
                false
            } else {
                *last = query;
                true
            }
        };
        if changed {
            self.selection.set(0);
            self.list_offset.set(0.0);
            self.refresh(true);
        }
    }

    fn refresh(&self, reset_scroll: bool) {
        let view = self.current_view();
        let query = self.query.with_untracked(Clone::clone);
        let sections = {
            let engine = self.engine.borrow();
            engine.search(view, &query, now_secs())
        };
        let mut items = Vec::new();
        let mut rows = Vec::new();
        for section in sections {
            if section.items.is_empty() {
                continue;
            }
            rows.push(Row { kind: RowKind::Header(section.title), item_index: None });
            for item in section.items {
                rows.push(Row {
                    kind: if item.kind == "Calculator" { RowKind::Answer } else { RowKind::Item },
                    item_index: Some(items.len()),
                });
                items.push(item);
            }
        }
        let heights: Vec<f32> = rows.iter().map(Row::height).collect();
        self.items.set(items);
        self.rows.set(rows);
        if let Err(e) = self.heights.replace(heights) {
            self.push_error(format!("Layout: {e}"));
        }
        let len = self.items.with_untracked(Vec::len);
        let old = self.selection.with_untracked(|s| *s);
        let next = if len == 0 { 0 } else { old.min(len - 1) };
        if next != old {
            self.selection.set(next);
        }
        if reset_scroll || len == 0 {
            self.list_offset.set(0.0);
        }
        if self.panel_open.with_untracked(|open| *open) {
            self.refresh_panel(false);
        }
    }

    fn refresh_panel(&self, reset_selection: bool) {
        if !self.panel_open.with_untracked(|open| *open) {
            self.panel_actions.set(Vec::new());
            self.panel_selection.set(0);
            return;
        }
        let Some(item) = self.selected_item_untracked() else {
            self.panel_actions.set(Vec::new());
            self.panel_selection.set(0);
            return;
        };
        let query = self.panel_query.with_untracked(Clone::clone);
        let trimmed = query.trim();
        let mut scored: Vec<(u32, usize, Action)> = item
            .actions
            .into_iter()
            .enumerate()
            .filter_map(|(index, action)| {
                if trimmed.is_empty() {
                    Some((0, index, action))
                } else {
                    fuzzy::score(trimmed, &action.title).map(|score| (score, index, action))
                }
            })
            .collect();
        if !trimmed.is_empty() {
            scored.sort_by_key(|(score, index, _)| (std::cmp::Reverse(*score), *index));
        }
        let actions: Vec<Action> = scored.into_iter().map(|(_, _, action)| action).collect();
        let len = actions.len();
        self.panel_actions.set(actions);
        let old = self.panel_selection.with_untracked(|s| *s);
        let next = if len == 0 {
            0
        } else if reset_selection {
            0
        } else {
            old.min(len - 1)
        };
        if next != old {
            self.panel_selection.set(next);
        }
    }

    fn selected_item_untracked(&self) -> Option<Item> {
        let index = self.selection.with_untracked(|s| *s);
        self.items.with_untracked(|items| items.get(index).cloned())
    }

    /// `read` of the selected item, following it.
    pub fn with_selected<R>(&self, read: impl FnOnce(&Item) -> R) -> Option<R> {
        let index = self.selection.get();
        self.items.with(|items| items.get(index).map(read))
    }

    pub fn preview_text(&self) -> String {
        let Some(item) = self.with_selected(Item::clone) else {
            return String::new();
        };
        let mut best: Option<String> = None;
        for action in &item.actions {
            let text = match &action.effect {
                Effect::Copy(text) | Effect::Paste(text) => Some(text),
                _ => None,
            };
            if let Some(text) = text
                && best.as_ref().is_none_or(|b| text.len() > b.len())
            {
                best = Some(text.clone());
            }
        }
        if let Some(text) = best {
            text
        } else if item.subtitle.is_empty() {
            item.title
        } else {
            format!("{}\n{}", item.title, item.subtitle)
        }
    }

    /// What Enter runs now: the open menu's action, else the item's first.
    pub fn enter_title(&self) -> Option<String> {
        if self.panel_open.get() {
            let index = self.panel_selection.get();
            return self
                .panel_actions
                .with(|actions| actions.get(index).map(|action| action.title.clone()));
        }
        self.with_selected(|item| item.actions.first().map(|action| action.title.clone()))?
    }

    /// Runs what Enter does.
    pub fn run_enter(&self) {
        if self.panel_open.with_untracked(|open| *open) {
            self.run_panel_action(self.panel_selection.with_untracked(|s| *s));
        } else {
            self.run_primary();
        }
    }

    /// The clip a clipboard row stands for.
    pub fn clip(&self, item: &Item) -> Option<Clip> {
        let id: u64 = item.id.strip_prefix("clip:")?.parse().ok()?;
        self.engine.borrow().sources.history.iter().find(|clip| clip.id == id).cloned()
    }

    pub fn enter_view(&self, view: View) {
        self.panel_open.set(false);
        self.panel_actions.set(Vec::new());
        self.panel_selection.set(0);
        self.view.set(view);
        self.last_query.borrow_mut().clear();
        self.query.set(String::new());
        self.selection.set(0);
        self.list_offset.set(0.0);
        self.refresh(true);
        self.focus_field();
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
        let (key, modifiers, repeat) = match &cx.event {
            InputEvent::KeyDown {
                key,
                modifiers,
                repeat,
            } => (key.clone(), *modifiers, *repeat),
            _ => return,
        };
        self.sync_query();
        self.sync_panel_query();
        if self.handle_key(&key, modifiers, repeat) {
            cx.prevent_default();
            cx.stop_propagation();
        }
    }

    fn handle_key(&self, key: &zgx::input::Key, modifiers: zgx::input::Modifiers, repeat: bool) -> bool {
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
                    if ctrl {
                        self.run_secondary();
                    } else {
                        self.run_primary();
                    }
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
        } else {
            self.hide();
        }
    }

    pub fn toggle_panel(&self) {
        if self.panel_open.with_untracked(|open| *open) {
            self.close_panel();
            return;
        }
        let Some(item) = self.selected_item_untracked() else {
            return;
        };
        if item.actions.is_empty() {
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
        self.panel_actions.set(Vec::new());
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
        let len = self.panel_actions.with_untracked(Vec::len);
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
                .position(|row| row.item_index == Some(selected))
        });
        if let Some(row) = row
            && let Some(handle) = self.main_list.borrow().as_ref()
            && handle.is_mounted()
        {
            handle.scroll_to_row(row, RowAlign::Nearest);
        }
    }

    fn run_primary(&self) {
        let Some(item) = self.selected_item_untracked() else {
            return;
        };
        let Some(action) = item.actions.first().cloned() else {
            return;
        };
        self.run_item_action(item.id, action, self.current_view());
    }

    fn run_secondary(&self) {
        let Some(item) = self.selected_item_untracked() else {
            return;
        };
        let Some(action) = item.actions.get(1).cloned() else {
            return;
        };
        self.run_item_action(item.id, action, self.current_view());
    }

    fn run_panel_action(&self, index: usize) {
        let Some(action) = self
            .panel_actions
            .with_untracked(|actions| actions.get(index).cloned())
        else {
            return;
        };
        let Some(item) = self.selected_item_untracked() else {
            return;
        };
        let view = self.current_view();
        self.close_panel();
        self.run_item_action(item.id, action, view);
    }

    fn run_item_action(&self, item_id: String, action: Action, from_view: View) {
        self.status.set(None);
        self.record_use(&item_id);
        // "Search Files" offered for what was typed: it goes along.
        let carried = (item_id == "web:search-files").then(|| self.query.with_untracked(Clone::clone));
        self.run_effect(action.effect, from_view);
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
                let expanded = if from_view == View::Snippets {
                    let clipboard = input::clipboard_text().unwrap_or_default();
                    expand_snippet(&text, &clipboard, shell::local_time())
                } else {
                    text
                };
                if let Err(e) = input::set_clipboard_text(&expanded) {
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
                self.engine.borrow_mut().sources.history.clear();
                self.save_history();
                self.refresh(false);
            }
            Effect::OpenSettings => self.open_settings(),
            Effect::EditConfig => {
                let path = self.paths.config.clone();
                if let Err(e) = shell::open(&path.to_string_lossy()) {
                    self.report_error(format!("Open config failed: {e}"));
                }
            }
            Effect::Reload => self.reload(),
            Effect::Quit => {
                self.host.borrow_mut().take();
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
        if let Err(e) = self.frecency_saver.save(snapshot) {
            self.report_error(format!("Save frecency: {e}"));
        }
    }

    fn save_history(&self) {
        let snapshot = self.engine.borrow().sources.history.clone();
        if let Err(e) = self.history_saver.save(snapshot) {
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
        let generation = self.files_generation.get().wrapping_add(1);
        self.files_generation.set(generation);
        let roots = self.engine.borrow().sources.config.file_roots.clone();
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let files = files::index(&roots, FILE_INDEX_LIMIT);
            let _ = tx.send(Incoming::Files { generation, files });
            wake.wake();
        });
    }

    /// The settings window, in front: the one open already, if any.
    fn open_settings(&self) {
        let open = self.settings.borrow().as_ref().filter(|window| !window.is_closed()).cloned();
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
        let old = match storage::load::<Config>(&self.paths.config) {
            Ok(config) => config.unwrap_or_else(|| self.config()),
            Err(e) => return Err(format!("Can't read your settings file, so nothing was changed. {e}")),
        };
        let mut config = old.clone();
        change(&mut config);
        if config.hotkey != old.hotkey {
            self.use_hotkey(&config.hotkey)?;
        }
        if config.launch_at_login != old.launch_at_login {
            shell::set_launch_at_login(config.launch_at_login)
                .map_err(|e| format!("Windows refused to change its startup apps: {e}"))?;
        }
        if let Err(e) = storage::save(&self.paths.config, &config) {
            // As it was: what is in use is what the file says.
            if config.hotkey != old.hotkey {
                let _ = self.use_hotkey(&old.hotkey);
            }
            if config.launch_at_login != old.launch_at_login {
                let _ = shell::set_launch_at_login(old.launch_at_login);
            }
            return Err(format!("Couldn't save your settings: {e}"));
        }
        self.appearance.set(config.appearance);
        {
            let mut engine = self.engine.borrow_mut();
            engine.sources.config = config;
            engine.rebuild();
        }
        self.refresh(false);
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
        let host = host.as_ref().ok_or("SnapLauncher's background part isn't running. Restart it.")?;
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
        self.use_hotkey(&self.config().hotkey)
    }

    pub fn open_path(&self, path: &Path) -> Result<(), String> {
        shell::open(&path.to_string_lossy()).map_err(|e| format!("Couldn't open {}: {e}", path.display()))
    }

    fn reload(&self) {
        let current = self.engine.borrow().sources.config.clone();
        let (config, error) = load_config(&self.paths.config, &current);
        let mut errors = Vec::new();
        if let Some(error) = error {
            errors.push(error);
        }
        if let Err(e) = std::fs::create_dir_all(&self.paths.scripts) {
            errors.push(format!("{}: {e}", self.paths.scripts.display()));
        }
        let scripts = script::discover(&self.paths.scripts);
        {
            let mut engine = self.engine.borrow_mut();
            engine.sources.config = config.clone();
            engine.sources.scripts = scripts;
            engine.rebuild();
        }
        self.appearance.set(config.appearance);
        self.refresh(false);
        if let Some(host) = self.host.borrow().as_ref() {
            if let Err(e) = host.set_hotkey(&config.hotkey) {
                errors.push(format!("Hotkey {:?}: {e}", config.hotkey));
            }
        } else {
            errors.push("Background host is not running".into());
        }
        if let Err(e) = shell::set_launch_at_login(config.launch_at_login) {
            errors.push(format!("Launch at login: {e}"));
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
        if index >= self.items.with_untracked(Vec::len) {
            return;
        }
        self.selection.set(index);
        self.run_primary();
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

/// Read and validate config.json, writing defaults when it is missing.
/// A malformed file falls back without being overwritten.
pub fn load_config(path: &Path, fallback: &Config) -> (Config, Option<String>) {
    match storage::load::<Config>(path) {
        Ok(Some(config)) => (config, None),
        Ok(None) => {
            let config = Config::default();
            let error = storage::save(path, &config)
                .err()
                .map(|e| format!("Save config: {e}"));
            (config, error)
        }
        Err(e) => (fallback.clone(), Some(e.to_string())),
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

struct HistorySaver {
    tx: Sender<History>,
}

impl HistorySaver {
    fn spawn(path: PathBuf, tx: Sender<Incoming>, wake: RemoteWake) -> Self {
        let (send, recv) = std::sync::mpsc::channel::<History>();
        std::thread::spawn(move || {
            while let Ok(mut latest) = recv.recv() {
                while let Ok(next) = recv.try_recv() {
                    latest = next;
                }
                if let Err(e) = storage::save(&path, &latest) {
                    let _ = tx.send(Incoming::SaveError(format!(
                        "Save clipboard: {e}"
                    )));
                    wake.wake();
                }
            }
        });
        Self { tx: send }
    }

    fn save(&self, history: History) -> Result<(), String> {
        self.tx.send(history).map_err(|e| e.to_string())
    }
}

struct FrecencySaver {
    tx: Sender<Frecency>,
}

impl FrecencySaver {
    fn spawn(path: PathBuf, tx: Sender<Incoming>, wake: RemoteWake) -> Self {
        let (send, recv) = std::sync::mpsc::channel::<Frecency>();
        std::thread::spawn(move || {
            while let Ok(mut latest) = recv.recv() {
                while let Ok(next) = recv.try_recv() {
                    latest = next;
                }
                if let Err(e) = storage::save(&path, &latest) {
                    let _ = tx.send(Incoming::SaveError(format!(
                        "Save frecency: {e}"
                    )));
                    wake.wake();
                }
            }
        });
        Self { tx: send }
    }

    fn save(&self, frecency: Frecency) -> Result<(), String> {
        self.tx.send(frecency).map_err(|e| e.to_string())
    }
}
