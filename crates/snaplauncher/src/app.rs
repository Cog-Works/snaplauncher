use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap},
    io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use snap_core::{
    clipboard::{Clip, ClipImage, History},
    config::{Appearance, Config, ItemHotkey, expand_snippet},
    currency::{self, Rates},
    dates::Date,
    engine::Engine,
    fuzzy,
    model::{Action, App as AppEntry, Effect, Item, Section, View},
    script::{self, Script},
    storage,
    update::{self, Release},
};
use snap_win::{
    Pane, apps, files, gpu,
    host::{self, Host, HostEvent},
    http,
    icon::Rgba,
    image::{self, Pixels},
    input,
    launcher::Launcher,
    shell::{self, RunningScript},
    system, window,
};
use zgx::{
    compose::{NodeHandle, RowAlign, VariableHeights},
    image::ImageData,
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
const HOST_MISSING: &str = "SnapLauncher's background part isn't running. Restart it.";
const APP_RESCAN_AFTER: Duration = Duration::from_secs(5 * 60);
const FILE_INDEX_LIMIT: usize = 200_000;
const UPDATE_INTERVAL: u64 = 24 * 60 * 60;
const UPDATE_RETRY: u64 = 60 * 60;
const RATES_INTERVAL: u64 = 12 * 60 * 60;
const RATES_RETRY: u64 = 60;
const PREVIEW_MAX_WIDTH: u32 = 808;
const PREVIEW_MAX_HEIGHT: u32 = 560;

#[derive(Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub clipboard: PathBuf,
    pub frecency: PathBuf,
    pub scripts: PathBuf,
    pub updates: PathBuf,
    pub rates: PathBuf,
    pub clips: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct UpdateState {
    checked_at: u64,
    release: Release,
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
    Copy(Result<(), String>),
    SaveError(String),
    ClipImage(ClipImage),
    ClipError(String),
    ClipPreview {
        file: String,
        image: Option<Arc<ImageData>>,
    },
    Script {
        generation: u64,
        output: Result<shell::ScriptOutput, String>,
    },
    Update(Option<(Release, u64)>),
    Rates(Result<Rates, String>),
}

/// What accepting a script argument did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgOutcome {
    /// More arguments follow.
    Next,
    /// All arguments are in; the script can run.
    Ready,
}

/// A script being asked for arguments, running, or showing its output.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptRun {
    pub script: Script,
    /// Values accepted so far, in argument order.
    pub values: Vec<String>,
    pub phase: ScriptPhase,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScriptPhase {
    Asking,
    Running,
    Done { text: String, code: Option<i32> },
}

impl ScriptRun {
    /// Takes `input` for the next argument. A blank required argument is
    /// refused with the status to show.
    pub fn accept(&mut self, input: &str) -> Result<ArgOutcome, String> {
        let Some(argument) = self.script.arguments.get(self.values.len()) else {
            return Ok(ArgOutcome::Ready);
        };
        let value = input.trim();
        if value.is_empty() && !argument.optional {
            return Err(format!("{}: enter a value", argument.placeholder));
        }
        self.values.push(value.to_owned());
        if self.values.len() < self.script.arguments.len() {
            Ok(ArgOutcome::Next)
        } else {
            Ok(ArgOutcome::Ready)
        }
    }
}

/// Shared with the thread starting a script so Escape can stop it.
#[derive(Default)]
struct ScriptJob {
    state: Mutex<ScriptJobState>,
}

#[derive(Default)]
struct ScriptJobState {
    cancelled: bool,
    running: Option<Arc<RunningScript>>,
}

impl ScriptJob {
    fn kill(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.cancelled = true;
        if let Some(running) = state.running.as_ref() {
            running.kill();
        }
    }

    fn attach(&self, running: Arc<RunningScript>) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.cancelled {
            running.kill();
        } else {
            state.running = Some(running);
        }
    }
}

/// Told when a shortcut is assigned to an open settings window.
type HotkeyAssigned = Rc<dyn Fn(&str, &str)>;

#[derive(Default)]
struct ClipFilesState {
    referenced: BTreeSet<String>,
    pending: HashMap<String, usize>,
}

enum ClipTask {
    Save { file: String, pixels: Pixels },
    Delete(Vec<String>),
    Cleanup { started: SystemTime },
}

/// The one thread that writes and deletes clipboard image files, in order.
#[derive(Clone)]
struct ClipFiles {
    sender: mpsc::Sender<ClipTask>,
    state: Arc<Mutex<ClipFilesState>>,
}

impl ClipFiles {
    fn new(
        folder: PathBuf,
        history: &History,
        cleanup: bool,
        tx: Sender<Incoming>,
        wake: RemoteWake,
    ) -> Self {
        let state = Arc::new(Mutex::new(ClipFilesState {
            referenced: image_files(history),
            pending: HashMap::new(),
        }));
        let (sender, receiver) = mpsc::channel::<ClipTask>();
        let worker_state = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("snap-clips".into())
            .spawn(move || run_clip_files(folder, worker_state, receiver, tx, wake));
        let clips = Self { sender, state };
        if cleanup {
            clips.queue(ClipTask::Cleanup {
                started: SystemTime::now(),
            });
        }
        clips
    }

    fn queue(&self, task: ClipTask) {
        let _ = self.sender.send(task);
    }

    fn save(&self, file: String, pixels: Pixels) {
        {
            let mut state = lock_clip_state(&self.state);
            *state.pending.entry(file.clone()).or_default() += 1;
        }
        if let Err(error) = self.sender.send(ClipTask::Save { file, pixels })
            && let ClipTask::Save { file, .. } = error.0
        {
            self.release_pending(&file);
        }
    }

    fn release_pending(&self, file: &str) {
        let mut state = lock_clip_state(&self.state);
        release_pending_in(&mut state, file);
    }

    fn update_referenced(&self, history: &History) -> Vec<String> {
        let after = image_files(history);
        let mut state = lock_clip_state(&self.state);
        let removed = unreferenced_files(&state.referenced, &after);
        state.referenced = after;
        removed
    }
}

fn lock_clip_state(state: &Mutex<ClipFilesState>) -> std::sync::MutexGuard<'_, ClipFilesState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn release_pending_in(state: &mut ClipFilesState, file: &str) {
    if let Some(count) = state.pending.get_mut(file) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            state.pending.remove(file);
        }
    }
}

fn image_files(history: &History) -> BTreeSet<String> {
    history
        .images()
        .filter_map(|clip| clip.image().map(|image| image.file.clone()))
        .collect()
}

fn unreferenced_files(before: &BTreeSet<String>, after: &BTreeSet<String>) -> Vec<String> {
    before.difference(after).cloned().collect()
}

fn run_clip_files(
    folder: PathBuf,
    state: Arc<Mutex<ClipFilesState>>,
    receiver: mpsc::Receiver<ClipTask>,
    tx: Sender<Incoming>,
    wake: RemoteWake,
) {
    while let Ok(task) = receiver.recv() {
        match task {
            ClipTask::Save { file, pixels } => match save_clip_image(&folder, &file, &pixels) {
                Ok(bytes) => {
                    let image = ClipImage {
                        file,
                        width: pixels.width,
                        height: pixels.height,
                        bytes,
                    };
                    let _ = tx.send(Incoming::ClipImage(image));
                    wake.wake();
                }
                Err(error) => {
                    {
                        let mut state = lock_clip_state(&state);
                        release_pending_in(&mut state, &file);
                    }
                    let _ = tx.send(Incoming::ClipError(error.to_string()));
                    wake.wake();
                }
            },
            ClipTask::Delete(files) => {
                let state = lock_clip_state(&state);
                for file in files {
                    if state.referenced.contains(&file)
                        || state.pending.get(&file).is_some_and(|count| *count > 0)
                    {
                        continue;
                    }
                    let _ = std::fs::remove_file(folder.join(file));
                }
            }
            ClipTask::Cleanup { started } => cleanup_clip_files(&folder, &state, started),
        }
    }
}

fn save_clip_image(folder: &Path, file: &str, pixels: &Pixels) -> io::Result<u64> {
    let path = folder.join(file);
    if !path.exists() {
        let png = image::encode_png(pixels)?;
        std::fs::create_dir_all(folder)?;
        let temp = folder.join(format!("{file}.tmp"));
        if let Err(error) = std::fs::write(&temp, &png) {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(&temp, &path) {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
    }
    Ok(std::fs::metadata(&path)?.len())
}

fn cleanup_clip_files(folder: &Path, state: &Mutex<ClipFilesState>, started: SystemTime) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let state = lock_clip_state(state);
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        if modified >= started {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".tmp")
            || (name.ends_with(".png") && !state.referenced.contains(name.as_ref()))
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn fnv1a64(bytes: impl IntoIterator<Item = u8>) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn image_file_name(pixels: &Pixels) -> String {
    let hash = fnv1a64(
        pixels
            .width
            .to_le_bytes()
            .into_iter()
            .chain(pixels.height.to_le_bytes())
            .chain(pixels.rgba.iter().copied()),
    );
    format!("{hash:016x}.png")
}

fn spawn_clip_preview(
    folder: PathBuf,
    tx: Sender<Incoming>,
    wake: RemoteWake,
) -> mpsc::Sender<String> {
    let (sender, receiver) = mpsc::channel::<String>();
    let _ = std::thread::Builder::new()
        .name("snap-clip-preview".into())
        .spawn(move || {
            while let Ok(mut file) = receiver.recv() {
                while let Ok(newer) = receiver.try_recv() {
                    file = newer;
                }
                let image =
                    image::thumbnail(&folder.join(&file), PREVIEW_MAX_WIDTH, PREVIEW_MAX_HEIGHT)
                        .ok()
                        .and_then(|pixels| {
                            ImageData::new(pixels.width, pixels.height, pixels.rgba).ok()
                        })
                        .map(Arc::new);
                let _ = tx.send(Incoming::ClipPreview { file, image });
                wake.wake();
            }
        });
    sender
}

fn load_clip_image(path: &Path) -> Result<(Pixels, Vec<u8>), String> {
    let png = match std::fs::read(path) {
        Ok(png) => png,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err("the image file is gone".to_owned());
        }
        Err(error) => return Err(error.to_string()),
    };
    let pixels = image::decode(&png).map_err(|error| error.to_string())?;
    Ok((pixels, png))
}

fn copy_image_file(path: &Path) -> Result<(), String> {
    let (pixels, png) = load_clip_image(path)?;
    input::set_clipboard_image(&pixels, &png).map_err(|error| error.to_string())
}

fn paste_image_file(path: &Path, hwnd: isize) -> Result<(), String> {
    let (pixels, png) = load_clip_image(path)?;
    input::set_clipboard_image(&pixels, &png).map_err(|error| error.to_string())?;
    input::paste_into(hwnd).map_err(|error| error.to_string())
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
    pub cleanup_clips: bool,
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
    pub preview_image: Signal<Option<(String, Option<Arc<ImageData>>)>>,
    pub script: Signal<Option<Rc<ScriptRun>>>,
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
    /// A shortcut assignment from the launcher, waiting for Settings.
    pending_hotkey: RefCell<Option<(String, String)>>,
    /// Told when a shortcut is assigned while Settings is already open.
    hotkey_assigned: RefCell<Option<HotkeyAssigned>>,
    this: Weak<Self>,
    scale: Cell<f64>,
    visible: Cell<bool>,
    last_foreground: Cell<Option<isize>>,
    scanning_apps: Cell<bool>,
    last_scan: Cell<Option<Instant>>,
    update_checking: Cell<bool>,
    update_last_success: Cell<Option<u64>>,
    update_last_failure: Cell<Option<u64>>,
    rates_fetching: Cell<bool>,
    rates_last_failure: Cell<Option<u64>>,
    script_job: RefCell<Option<Arc<ScriptJob>>>,
    script_generation: Cell<u64>,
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
    clips: ClipFiles,
    preview_tx: mpsc::Sender<String>,
    preview_file: RefCell<Option<String>>,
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
            cleanup_clips,
        } = init;
        let mut engine = engine;
        let clips = ClipFiles::new(
            paths.clips.clone(),
            &engine.sources.history,
            cleanup_clips,
            tx.clone(),
            wake.clone(),
        );
        let preview_tx = spawn_clip_preview(paths.clips.clone(), tx.clone(), wake.clone());
        let update_last_success = match storage::load::<UpdateState>(&paths.updates) {
            Ok(Some(state)) => {
                if state.release.is_newer(env!("CARGO_PKG_VERSION")) {
                    engine.sources.update = Some(state.release);
                }
                Some(state.checked_at)
            }
            _ => None,
        };
        if let Ok(Some(rates)) = storage::load::<Rates>(&paths.rates) {
            engine.sources.rates = Some(rates);
        }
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
            preview_image: runtime.signal(None),
            script: runtime.signal(None),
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
            pending_hotkey: RefCell::new(None),
            hotkey_assigned: RefCell::new(None),
            this: this.clone(),
            scale: Cell::new(1.),
            visible: Cell::new(false),
            last_foreground: Cell::new(None),
            scanning_apps: Cell::new(false),
            last_scan: Cell::new(None),
            update_checking: Cell::new(false),
            update_last_success: Cell::new(update_last_success),
            update_last_failure: Cell::new(None),
            rates_fetching: Cell::new(false),
            rates_last_failure: Cell::new(None),
            script_job: RefCell::new(None),
            script_generation: Cell::new(0),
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
            clips,
            preview_tx,
            preview_file: RefCell::new(None),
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
        self.maybe_check_updates();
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
        self.maybe_check_updates();
        self.update_clip_preview();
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
        self.clear_clip_preview();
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
            Incoming::Copy(result) => {
                if let Err(e) = result {
                    self.report_error(format!("Copy failed: {e}"));
                }
            }
            Incoming::ClipImage(image) => self.on_clip_image(image),
            Incoming::ClipError(message) => {
                self.report_error(format!("Clipboard image: {message}"));
            }
            Incoming::ClipPreview { file, image } => {
                let current = self.preview_file.borrow().clone();
                if current.as_deref() == Some(file.as_str())
                    && self.current_view() == View::Clipboard
                    && self.visible.get()
                {
                    self.preview_image.set(Some((file, image)));
                }
            }
            Incoming::SaveError(message) => {
                self.report_error(message);
            }
            Incoming::Script { generation, output } => {
                self.on_script_output(generation, output);
            }
            Incoming::Update(result) => {
                self.update_checking.set(false);
                match result {
                    Some((release, checked_at)) => {
                        self.update_last_success.set(Some(checked_at));
                        self.update_last_failure.set(None);
                        let newer = release
                            .is_newer(env!("CARGO_PKG_VERSION"))
                            .then_some(release);
                        let changed = {
                            let mut engine = self.engine.borrow_mut();
                            let changed = engine.sources.update != newer;
                            engine.sources.update = newer;
                            changed
                        };
                        if changed && self.current_view() == View::Root {
                            self.refresh(false);
                        }
                    }
                    None => self.update_last_failure.set(Some(now_secs())),
                }
            }
            Incoming::Rates(result) => {
                self.rates_fetching.set(false);
                match result {
                    Ok(rates) => {
                        self.rates_last_failure.set(None);
                        self.engine.borrow_mut().sources.rates = Some(rates);
                        if self.current_view() == View::Root {
                            self.refresh(false);
                        }
                    }
                    Err(e) => {
                        self.rates_last_failure.set(Some(now_secs()));
                        let missing = self.engine.borrow().sources.rates.is_none();
                        if missing {
                            self.report_error(format!("Currency rates: {e}"));
                        }
                    }
                }
            }
        }
    }

    fn on_host_event(&self, event: HostEvent) {
        match event {
            HostEvent::Toggle => self.toggle(),
            HostEvent::ClipboardText(text) => self.on_clipboard_text(text),
            HostEvent::ClipboardImage(bytes) => self.on_clipboard_image(bytes),
            HostEvent::ForegroundChanged(hwnd) => {
                self.last_foreground.set(Some(hwnd));
                // Hiding the launcher hands the front to the last app for a
                // moment: by now it may be back with the settings window.
                if window::is_front(hwnd)
                    && let Some(left) = self.left.borrow().as_ref()
                {
                    left();
                }
                if self.visible.get() {
                    self.hide();
                }
            }
            HostEvent::ItemHotkey(hotkey) => self.on_item_hotkey(&hotkey),
            HostEvent::TraySettings => self.open_settings(),
            HostEvent::TrayQuit => self.run_effect(Effect::Quit, View::Root),
        }
    }

    fn on_item_hotkey(&self, hotkey: &str) {
        let entry = {
            let engine = self.engine.borrow();
            engine
                .sources
                .config
                .hotkeys
                .iter()
                .find(|entry| entry.hotkey == hotkey)
                .map(|entry| (entry.id.clone(), entry.title.clone()))
        };
        let Some((id, title)) = entry else {
            return;
        };
        let item = self.engine.borrow().root_by_id(&id).cloned();
        let Some(item) = item else {
            if let Some(target) = id.strip_prefix("app:") {
                let target: Arc<str> = Arc::from(target);
                self.run_item_action(id, Effect::Open(target), View::Root);
            } else {
                self.report_error(format!("Shortcut {hotkey}: {title} is no longer available"));
            }
            return;
        };
        let Some(action) = item.actions.first().cloned() else {
            self.report_error(format!("Shortcut {hotkey}: {title} is no longer available"));
            return;
        };
        let parameterized = item.kind == "Quicklink"
            && match &action.effect {
                Effect::Open(target) => target.contains("{query}"),
                Effect::OpenUrl(target) => target.contains("{query}"),
                _ => false,
            };
        if parameterized {
            self.show();
            self.enter_view(View::Root);
            self.query.set(format!("{} ", item.title));
            self.sync_query();
            self.focus_field();
            return;
        }
        match action.effect {
            Effect::Push(view) => {
                if self.visible.get() && self.current_view() == view {
                    self.hide();
                } else {
                    self.show();
                    self.enter_view(view);
                }
            }
            effect => {
                // It asks for input or shows output: there must be a window.
                if matches!(effect, Effect::RunScript(_)) && !self.effect_hides(&effect) {
                    self.show();
                }
                self.run_item_action(item.id, effect, View::Root);
            }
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

    fn on_clipboard_image(&self, bytes: Vec<u8>) {
        let (enabled, images) = {
            let engine = self.engine.borrow();
            (
                engine.sources.config.clipboard.enabled,
                engine.sources.config.clipboard.images,
            )
        };
        if !enabled || !images {
            return;
        }
        let clips = self.clips.clone();
        std::thread::spawn(move || {
            let Ok(pixels) = image::decode(&bytes) else {
                return;
            };
            clips.save(image_file_name(&pixels), pixels);
        });
    }

    fn on_clip_image(&self, image: ClipImage) {
        let (enabled, images, max) = {
            let engine = self.engine.borrow();
            let clipboard = &engine.sources.config.clipboard;
            (clipboard.enabled, clipboard.images, clipboard.max_items)
        };
        if enabled && images {
            let changed =
                self.engine
                    .borrow_mut()
                    .sources
                    .history
                    .push_image(image.clone(), now_secs(), max);
            if changed {
                self.save_history();
                if self.current_view() == View::Clipboard {
                    self.refresh(false);
                }
            }
        }
        self.clips.release_pending(&image.file);
        // The worker checks references and pending saves when this runs, so a
        // dropped or removed capture is cleaned up without touching one in use.
        self.clips.queue(ClipTask::Delete(vec![image.file]));
    }

    /// The selected item's image file when it is a clipboard image.
    pub fn selected_image_file(&self) -> Option<String> {
        self.with_selected(|item| {
            item.actions.iter().find_map(|action| match &action.effect {
                Effect::PasteImage(file) => Some(file.to_string()),
                _ => None,
            })
        })
        .flatten()
    }

    fn clear_clip_preview(&self) {
        *self.preview_file.borrow_mut() = None;
        if self.preview_image.with_untracked(Option::is_some) {
            self.preview_image.set(None);
        }
    }

    fn update_clip_preview(&self) {
        let file = if self.current_view() == View::Clipboard && self.visible.get() {
            self.selected_image_file()
        } else {
            None
        };
        {
            let mut current = self.preview_file.borrow_mut();
            if *current == file {
                return;
            }
            *current = file.clone();
        }
        if self.preview_image.with_untracked(Option::is_some) {
            self.preview_image.set(None);
        }
        if let Some(file) = file {
            let _ = self.preview_tx.send(file);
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
        // The script view uses the field for arguments, not results.
        if self.current_view() == View::Script {
            return;
        }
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
        let sections = self.query.with_untracked(|query| {
            let mut engine = self.engine.borrow_mut();
            if view == View::Root {
                let time = shell::local_time();
                if let Some(today) = Date::new(i32::from(time.year), time.month, time.day) {
                    engine.sources.today = today;
                }
            }
            engine.search(view, query, now_secs())
        });
        self.apply_sections(sections, reset_scroll);
        if view == View::Root {
            self.maybe_fetch_rates();
        }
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
        self.update_clip_preview();
    }

    fn refresh_panel(&self, reset_selection: bool) {
        if !self.panel_open.with_untracked(|open| *open) {
            return;
        }
        let actions = self
            .with_selected_untracked(|item| {
                let query = self.panel_query.with_untracked(Clone::clone);
                let mut all = item.actions.clone();
                if self.current_view() == View::Root && takes_shortcut(&item.id) {
                    all.push(Action {
                        title: "Set Shortcut…",
                        effect: Effect::SetHotkey {
                            id: Arc::from(item.id.as_str()),
                            title: Arc::from(item.title.as_str()),
                        },
                    });
                }
                filtered_actions(&all, query.trim())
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
        if self.current_view() == View::Script && view != View::Script {
            self.discard_script();
        }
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
            if self.current_view() == View::Script
                && let Some(job) = self.script_job.borrow_mut().take()
            {
                job.kill();
            }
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
        if matches!(key, Key::Character(_))
            && !modifiers.control
            && !(self.current_view() == View::Script && !self.script_asking())
        {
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
        if matches!(key, Key::Character(_))
            && self.current_view() == View::Script
            && !self.script_asking()
        {
            return true;
        }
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
                    if self.current_view() == View::Script {
                        self.script_enter();
                    } else {
                        self.run_action(usize::from(ctrl));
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
        } else if self.current_view() == View::Script {
            self.leave_view();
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
        self.update_clip_preview();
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
            self.update_clip_preview();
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
        if !matches!(&effect, Effect::SetHotkey { .. }) {
            self.record_use(&item_id);
        }
        // "Search Files" offered for what was typed: it goes along.
        let carried =
            (item_id == "web:search-files").then(|| self.query.with_untracked(Clone::clone));
        self.run_effect(effect, from_view);
        if let Some(query) = carried {
            self.query.set(query);
            self.sync_query();
        }
    }

    fn script_for(&self, path: &Path) -> Option<Script> {
        self.engine
            .borrow()
            .sources
            .scripts
            .iter()
            .find(|script| script.path.as_path() == path)
            .cloned()
    }

    fn script_asking(&self) -> bool {
        self.script.with_untracked(|run| {
            matches!(
                run.as_deref().map(|run| &run.phase),
                Some(ScriptPhase::Asking)
            )
        })
    }

    /// Starts an interactive run: scripts with arguments ask for them first,
    /// and output scripts open the script view.
    fn start_script(&self, script: Script) {
        if let Some(job) = self.script_job.borrow_mut().take() {
            job.kill();
        }
        self.status.set(None);
        let has_arguments = !script.arguments.is_empty();
        let output = script.output;
        let path = script.path.clone();
        let generation = self.script_generation.get().wrapping_add(1);
        self.script_generation.set(generation);
        let run = ScriptRun {
            script,
            values: Vec::new(),
            phase: if has_arguments {
                ScriptPhase::Asking
            } else {
                ScriptPhase::Running
            },
        };
        self.preview_offset.set(0.0);
        self.script.set(Some(Rc::new(run)));
        self.enter_view(View::Script);
        if !has_arguments && output {
            self.spawn_script(path, Vec::new(), generation);
        }
    }

    fn spawn_script(&self, path: PathBuf, values: Vec<String>, generation: u64) {
        let job = Arc::new(ScriptJob::default());
        *self.script_job.borrow_mut() = Some(Arc::clone(&job));
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let output = match RunningScript::start(&path, &values) {
                Ok(running) => {
                    let running = Arc::new(running);
                    job.attach(Arc::clone(&running));
                    Ok(running.wait())
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = tx.send(Incoming::Script { generation, output });
            wake.wake();
        });
    }

    /// Drops the script view without stopping its process, so a late result is ignored.
    fn discard_script(&self) {
        self.script_generation
            .set(self.script_generation.get().wrapping_add(1));
        self.script_job.borrow_mut().take();
        self.script.set(None);
    }

    fn on_script_output(&self, generation: u64, output: Result<shell::ScriptOutput, String>) {
        if generation != self.script_generation.get() {
            return;
        }
        let Some(run) = self.script.with_untracked(Clone::clone) else {
            return;
        };
        self.script_job.borrow_mut().take();
        self.preview_offset.set(0.0);
        let mut next = (*run).clone();
        match output {
            Ok(output) => {
                next.phase = ScriptPhase::Done {
                    text: output.text,
                    code: output.code,
                };
                self.script.set(Some(Rc::new(next)));
            }
            Err(error) => {
                next.phase = ScriptPhase::Done {
                    text: String::new(),
                    code: None,
                };
                self.script.set(Some(Rc::new(next)));
                self.report_error(format!("Run script failed: {error}"));
            }
        }
    }

    /// Enter in the script view: accepts a value, or copies the output.
    pub fn script_enter(&self) {
        if self.current_view() != View::Script {
            return;
        }
        let Some(run) = self.script.with_untracked(Clone::clone) else {
            return;
        };
        match &run.phase {
            ScriptPhase::Asking => {
                let input = self.query.with_untracked(Clone::clone);
                let mut next = (*run).clone();
                match next.accept(&input) {
                    Err(message) => {
                        self.status.set(Some(message));
                        self.focus_field();
                    }
                    Ok(ArgOutcome::Next) => {
                        self.status.set(None);
                        self.script.set(Some(Rc::new(next)));
                        self.last_query.borrow_mut().clear();
                        self.query.set(String::new());
                        self.focus_field();
                    }
                    Ok(ArgOutcome::Ready) => self.run_accepted_script(next),
                }
            }
            ScriptPhase::Done { text, .. } => {
                if !text.is_empty()
                    && let Err(e) = input::set_clipboard_text(text)
                {
                    self.report_error(format!("Copy failed: {e}"));
                    return;
                }
                self.hide();
            }
            ScriptPhase::Running => {}
        }
    }

    fn run_accepted_script(&self, mut run: ScriptRun) {
        self.status.set(None);
        self.last_query.borrow_mut().clear();
        self.query.set(String::new());
        if !run.script.output {
            self.hide();
            if let Err(e) = shell::run_script(&run.script.path, &run.values) {
                self.report_error(format!("Run script failed: {e}"));
            }
            return;
        }
        let generation = self.script_generation.get().wrapping_add(1);
        self.script_generation.set(generation);
        run.phase = ScriptPhase::Running;
        let path = run.script.path.clone();
        let values = run.values.clone();
        self.script.set(Some(Rc::new(run)));
        self.preview_offset.set(0.0);
        self.spawn_script(path, values, generation);
        self.focus_field();
    }

    fn effect_hides(&self, effect: &Effect) -> bool {
        match effect {
            Effect::Push(_)
            | Effect::DeleteClip(_)
            | Effect::TogglePinClip(_)
            | Effect::ClearClips
            | Effect::Reload
            | Effect::Paste(_)
            | Effect::PasteImage(_) => false,
            Effect::RunScript(path) => self
                .script_for(path)
                .is_none_or(|script| script.arguments.is_empty() && !script.output),
            _ => true,
        }
    }

    fn run_effect(&self, effect: Effect, from_view: View) {
        if self.effect_hides(&effect) {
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
            Effect::CopyImage(file) => {
                let path = self.paths.clips.join(file.as_ref());
                let tx = self.tx.clone();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    let result = copy_image_file(&path);
                    let _ = tx.send(Incoming::Copy(result));
                    wake.wake();
                });
            }
            Effect::PasteImage(file) => {
                let Some(hwnd) = self.last_foreground.get() else {
                    self.report_error("Paste failed: no previous window");
                    return;
                };
                self.hide();
                let path = self.paths.clips.join(file.as_ref());
                let tx = self.tx.clone();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    let result = paste_image_file(&path, hwnd);
                    let _ = tx.send(Incoming::Paste(result));
                    wake.wake();
                });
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
                if let Some(script) = self
                    .script_for(&path)
                    .filter(|script| !script.arguments.is_empty() || script.output)
                {
                    self.start_script(script);
                } else if let Err(e) = shell::run_script(&path, &[]) {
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
            Effect::EndTask(hwnd) => {
                if let Err(e) = window::end_task(hwnd) {
                    self.report_error(format!("End task failed: {e}"));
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
            Effect::SetHotkey { id, title } => {
                *self.pending_hotkey.borrow_mut() = Some((id.to_string(), title.to_string()));
                self.open_settings();
            }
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
        if ["win:", "clip:", "calc:", "web:", "update:"]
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
        let removed = self.clips.update_referenced(&snapshot);
        if !removed.is_empty() {
            self.clips.queue(ClipTask::Delete(removed));
        }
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

    fn maybe_check_updates(&self) {
        let enabled = self.engine.borrow().sources.config.online.updates;
        let due = update_check_due(
            enabled,
            now_secs(),
            self.update_last_success.get(),
            self.update_last_failure.get(),
            self.update_checking.get(),
        );
        if !due {
            return;
        }
        self.update_checking.set(true);
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let path = self.paths.updates.clone();
        let agent = format!("SnapLauncher/{}", env!("CARGO_PKG_VERSION"));
        std::thread::spawn(move || {
            let release = http::get(
                "api.github.com",
                "/repos/Cog-Works/snaplauncher/releases/latest",
                &agent,
            )
            .ok()
            .and_then(|body| update::parse(&body));
            let result = release.map(|release| {
                let checked_at = now_secs();
                let state = UpdateState {
                    checked_at,
                    release: release.clone(),
                };
                // A cache that won't save still leaves this session checked.
                let _ = storage::save(&path, &state);
                (release, checked_at)
            });
            let _ = tx.send(Incoming::Update(result));
            wake.wake();
        });
    }

    fn maybe_fetch_rates(&self) {
        let query = self.query.with_untracked(Clone::clone);
        let has_conversion = currency::parse(&query).is_some();
        let (enabled, fetched_at) = {
            let engine = self.engine.borrow();
            (
                engine.sources.config.online.currency,
                engine.sources.rates.as_ref().map(|rates| rates.fetched_at),
            )
        };
        let due = rates_fetch_due(
            enabled,
            has_conversion,
            now_secs(),
            fetched_at,
            self.rates_last_failure.get(),
            self.rates_fetching.get(),
        );
        if !due {
            return;
        }
        self.rates_fetching.set(true);
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let path = self.paths.rates.clone();
        let agent = format!("SnapLauncher/{}", env!("CARGO_PKG_VERSION"));
        std::thread::spawn(move || {
            let result = (|| {
                let body = http::get("api.frankfurter.dev", "/v1/latest?base=USD", &agent)
                    .map_err(|e| e.to_string())?;
                let rates = Rates::parse(&body, now_secs())
                    .ok_or_else(|| "unexpected response".to_owned())?;
                // Without the cache, they still serve until the app closes.
                let _ = storage::save(&path, &rates);
                Ok(rates)
            })();
            let _ = tx.send(Incoming::Rates(result));
            wake.wake();
        });
    }

    /// The settings window's live update hint.
    pub fn update_hint(&self) -> String {
        let engine = self.engine.borrow();
        match &engine.sources.update {
            Some(release) => format!("{} is available.", version_text(release.version)),
            None => format!(
                "You have {}. Asks GitHub once a day.",
                env!("CARGO_PKG_VERSION")
            ),
        }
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
        } else {
            if let Some(hwnd) = window::own(crate::settings::TITLE) {
                // Refused, its taskbar button still brings it up.
                let _ = window::focus(hwnd);
            }
            let pair = self.pending_hotkey.borrow_mut().take();
            if let Some((id, title)) = pair {
                let told = self.hotkey_assigned.borrow().clone();
                match told {
                    Some(told) => told(&id, &title),
                    None => *self.pending_hotkey.borrow_mut() = Some((id, title)),
                }
            }
        }
    }

    pub fn config(&self) -> Config {
        self.engine.borrow().sources.config.clone()
    }

    /// What config.json says now, or the config in use where it can't be read.
    pub fn saved_config(&self) -> Config {
        match storage::load(&self.paths.config) {
            Ok(Some(config)) => config,
            _ => self.config(),
        }
    }

    /// Changes config.json and what follows from it. Err, with nothing
    /// changed, says what is in the way.
    pub fn change_config(
        &self,
        change: impl FnOnce(&mut Config) -> Result<(), String>,
    ) -> Result<(), String> {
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
        change(&mut config)?;
        self.apply_config(config, old_hotkey, old_login)
    }

    // Keep registration, rollback and persistence out of the per-control closure.
    fn apply_config(
        &self,
        config: Config,
        old_hotkey: String,
        old_login: bool,
    ) -> Result<(), String> {
        let old_config = self.engine.borrow().sources.config.clone();
        let old_items: Vec<String> = old_config
            .hotkeys
            .iter()
            .map(|entry| entry.hotkey.clone())
            .collect();
        let new_items: Vec<String> = config
            .hotkeys
            .iter()
            .map(|entry| entry.hotkey.clone())
            .collect();
        let hotkey_changed = config.hotkey != old_hotkey;
        let login_changed = config.launch_at_login != old_login;
        if hotkey_changed && let Some(title) = config.item_hotkey_conflict(&config.hotkey, None) {
            return Err(format!("{} already opens {title}.", config.hotkey));
        }
        for entry in &config.hotkeys {
            let unchanged = old_config
                .hotkeys
                .iter()
                .any(|old| old.id == entry.id && old.hotkey == entry.hotkey);
            if unchanged {
                continue;
            }
            if let Some(title) = config.hotkey_conflict(&entry.hotkey, Some(&entry.id)) {
                return Err(format!("{} already opens {title}.", entry.hotkey));
            }
        }
        if hotkey_changed {
            self.use_hotkey(&config.hotkey)?;
        }
        if hotkey_changed || new_items != old_items {
            let host = self.host.borrow();
            let Some(host) = host.as_ref() else {
                return Err(HOST_MISSING.to_owned());
            };
            match host.set_item_hotkeys(&new_items) {
                Ok(results) => {
                    for (entry, result) in config.hotkeys.iter().zip(results) {
                        let Err(error) = result else {
                            continue;
                        };
                        let existed = old_config
                            .hotkeys
                            .iter()
                            .any(|old| old.id == entry.id && old.hotkey == entry.hotkey);
                        if !existed {
                            self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
                            return Err(Self::shortcut_error(&entry.hotkey, &error));
                        }
                    }
                }
                Err(error) => {
                    self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
                    return Err(format!("Shortcuts failed: {error}"));
                }
            }
        }
        if login_changed && let Err(e) = shell::set_launch_at_login(config.launch_at_login) {
            self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
            return Err(format!("Windows refused to change its startup apps: {e}"));
        }
        let was_capturing = old_config.clipboard.enabled;
        let were_images = old_config.clipboard.images;
        let capture_changed =
            config.clipboard.enabled != was_capturing || config.clipboard.images != were_images;
        if capture_changed
            && let Some(host) = self.host.borrow().as_ref()
            && let Err(e) = host.set_clipboard(config.clipboard.enabled, config.clipboard.images)
        {
            self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
            if login_changed {
                let _ = shell::set_launch_at_login(old_login);
            }
            return Err(format!("Couldn't change clipboard history: {e}"));
        }
        if let Err(e) = storage::save(&self.paths.config, &config) {
            if capture_changed && let Some(host) = self.host.borrow().as_ref() {
                let _ = host.set_clipboard(was_capturing, were_images);
            }
            self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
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
        let online_changed = old.online != config.online;
        let updates_was_on = old.online.updates;
        let refresh = match self.current_view() {
            View::Root => {
                links_changed
                    || online_changed
                    || old.aliases != config.aliases
                    || old.web_searches != config.web_searches
            }
            View::Snippets => old.snippets != config.snippets,
            _ => false,
        };
        engine.sources.config = config;
        let updates_on = engine.sources.config.online.updates;
        if links_changed {
            engine.rebuild();
        }
        drop(engine);
        if refresh {
            self.refresh(false);
        }
        if updates_on && !updates_was_on {
            self.maybe_check_updates();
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
                && let Err(e) = app.change_config(|config| {
                    config.appearance = appearance;
                    Ok(())
                })
            {
                app.report_error(e);
            }
        });
    }

    fn use_hotkey(&self, hotkey: &str) -> Result<(), String> {
        let host = self.host.borrow();
        let host = host.as_ref().ok_or(HOST_MISSING)?;
        host.set_hotkey(hotkey)
            .map_err(|e| Self::shortcut_error(hotkey, &e))
    }

    fn shortcut_error(hotkey: &str, error: &io::Error) -> String {
        if host::is_taken(error) {
            format!("Another app already uses {hotkey}. Try a different shortcut.")
        } else {
            format!("Windows refused {hotkey}: {error}")
        }
    }

    /// Puts back the shortcuts a failed change took away.
    fn restore_hotkeys(&self, hotkey_changed: bool, old_hotkey: &str, old_items: &[String]) {
        if hotkey_changed {
            let _ = self.use_hotkey(old_hotkey);
        }
        if let Some(host) = self.host.borrow().as_ref() {
            let _ = host.set_item_hotkeys(old_items);
        }
    }

    fn register_item_hotkeys(&self, entries: &[ItemHotkey]) -> Result<(), String> {
        let hotkeys: Vec<String> = entries.iter().map(|entry| entry.hotkey.clone()).collect();
        let host = self.host.borrow();
        let host = host.as_ref().ok_or(HOST_MISSING)?;
        let results = host
            .set_item_hotkeys(&hotkeys)
            .map_err(|e| format!("Shortcuts failed: {e}"))?;
        for (entry, result) in entries.iter().zip(results) {
            if let Err(error) = result {
                return Err(Self::shortcut_error(&entry.hotkey, &error));
            }
        }
        Ok(())
    }

    pub fn on_left(&self, told: Option<Box<dyn Fn()>>) {
        *self.left.borrow_mut() = told;
    }

    /// Sets the callback told when a shortcut is assigned to an open Settings.
    pub fn on_hotkey_assigned(&self, told: Option<HotkeyAssigned>) {
        *self.hotkey_assigned.borrow_mut() = told;
    }

    /// The shortcut assignment waiting for Settings to build, if any.
    pub fn take_pending_hotkey(&self) -> Option<(String, String)> {
        self.pending_hotkey.borrow_mut().take()
    }

    /// Lets the hotkeys through to the settings window while it records one.
    pub fn pause_hotkey(&self) {
        if let Some(host) = self.host.borrow().as_ref() {
            // Still held, pressing one only opens the launcher.
            let _ = host.pause_hotkey();
        }
    }

    /// Puts back the hotkeys `pause_hotkey` let go of.
    pub fn resume_hotkey(&self) -> Result<(), String> {
        let config = self.config();
        let main = self.use_hotkey(&config.hotkey);
        let _ = self.register_item_hotkeys(&config.hotkeys);
        main
    }

    /// Puts back the main shortcut when a change left only it unregistered.
    pub fn resume_main_hotkey(&self) -> Result<(), String> {
        let hotkey = self.config().hotkey;
        self.use_hotkey(&hotkey)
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
            if let Err(e) = host.set_clipboard(config.clipboard.enabled, config.clipboard.images) {
                errors.push(format!("Clipboard history: {e}"));
            }
            if let Err(e) = host.set_hotkey(&config.hotkey) {
                errors.push(format!("Hotkey {:?}: {e}", config.hotkey));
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
                            errors.push(format!("Shortcut {:?}: {e}", entry.hotkey));
                        }
                    }
                }
                Err(e) => errors.push(format!("Shortcuts: {e}")),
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
            self.update_clip_preview();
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

fn takes_shortcut(id: &str) -> bool {
    ["app:", "cmd:", "script:", "quicklink:"]
        .iter()
        .any(|prefix| id.starts_with(prefix))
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
        View::Emoji => "Emoji",
        View::Script => "Script",
    }
}

fn version_text(version: [u32; 3]) -> String {
    format!("{}.{}.{}", version[0], version[1], version[2])
}

/// Whether `at` is at least `wait` seconds before `now`. A timestamp later
/// than `now` means the clock moved back, so the check is due now.
fn elapsed_at_least(now: u64, at: u64, wait: u64) -> bool {
    now < at || now.saturating_sub(at) >= wait
}

fn update_check_due(
    enabled: bool,
    now: u64,
    last_success: Option<u64>,
    last_failure: Option<u64>,
    in_flight: bool,
) -> bool {
    if !enabled || in_flight {
        return false;
    }
    let stale = last_success.is_none_or(|at| elapsed_at_least(now, at, UPDATE_INTERVAL));
    stale && last_failure.is_none_or(|at| elapsed_at_least(now, at, UPDATE_RETRY))
}

fn rates_fetch_due(
    enabled: bool,
    has_conversion: bool,
    now: u64,
    fetched_at: Option<u64>,
    last_failure: Option<u64>,
    in_flight: bool,
) -> bool {
    if !enabled || !has_conversion || in_flight {
        return false;
    }
    let stale = fetched_at.is_none_or(|at| elapsed_at_least(now, at, RATES_INTERVAL));
    stale && last_failure.is_none_or(|at| elapsed_at_least(now, at, RATES_RETRY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_check_due_respects_interval_retry_toggle_and_future_times() {
        let now = 1_000_000;
        assert!(!update_check_due(
            true,
            now,
            Some(now - UPDATE_INTERVAL + 1),
            None,
            false
        ));
        assert!(update_check_due(
            true,
            now,
            Some(now - UPDATE_INTERVAL),
            None,
            false
        ));
        assert!(update_check_due(true, now, None, None, false));
        assert!(!update_check_due(
            true,
            now,
            Some(now - UPDATE_INTERVAL),
            Some(now - UPDATE_RETRY + 1),
            false
        ));
        assert!(update_check_due(
            true,
            now,
            Some(now - UPDATE_INTERVAL),
            Some(now - UPDATE_RETRY),
            false
        ));
        assert!(!update_check_due(false, now, None, None, false));
        assert!(!update_check_due(true, now, None, None, true));
        assert!(update_check_due(true, now, Some(now + 5_000), None, false));
        assert!(update_check_due(
            true,
            now,
            Some(now - UPDATE_INTERVAL),
            Some(now + 5_000),
            false
        ));
    }

    #[test]
    fn rates_fetch_due_needs_a_conversion_and_respects_backoff() {
        let now = 1_000_000;
        assert!(!rates_fetch_due(true, false, now, None, None, false));
        assert!(!rates_fetch_due(false, true, now, None, None, false));
        assert!(rates_fetch_due(true, true, now, None, None, false));
        assert!(!rates_fetch_due(
            true,
            true,
            now,
            Some(now - RATES_INTERVAL + 1),
            None,
            false
        ));
        assert!(rates_fetch_due(
            true,
            true,
            now,
            Some(now - RATES_INTERVAL),
            None,
            false
        ));
        assert!(!rates_fetch_due(
            true,
            true,
            now,
            Some(now - RATES_INTERVAL),
            Some(now - RATES_RETRY + 1),
            false
        ));
        assert!(rates_fetch_due(
            true,
            true,
            now,
            Some(now - RATES_INTERVAL),
            Some(now - RATES_RETRY),
            false
        ));
        assert!(!rates_fetch_due(true, true, now, None, None, true));
        assert!(rates_fetch_due(
            true,
            true,
            now,
            Some(now + 5_000),
            None,
            false
        ));
    }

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

    #[test]
    fn version_text_joins_the_three_parts() {
        assert_eq!(version_text([0, 4, 1]), "0.4.1");
    }

    fn script_run(arguments: Vec<script::Argument>) -> ScriptRun {
        ScriptRun {
            script: Script {
                title: "Build".to_owned(),
                arguments,
                ..Script::default()
            },
            values: Vec::new(),
            phase: ScriptPhase::Asking,
        }
    }

    #[test]
    fn script_arguments_refuse_a_blank_required_value() {
        let mut run = script_run(vec![script::Argument {
            placeholder: "Project".to_owned(),
            optional: false,
        }]);
        assert_eq!(run.accept("  "), Err("Project: enter a value".to_owned()));
        assert!(run.values.is_empty());
        assert_eq!(run.accept("Snap"), Ok(ArgOutcome::Ready));
        assert_eq!(run.values, vec!["Snap".to_owned()]);
    }

    #[test]
    fn script_arguments_take_an_optional_blank_and_advance_to_the_last() {
        let mut run = script_run(vec![
            script::Argument {
                placeholder: "Project".to_owned(),
                optional: false,
            },
            script::Argument {
                placeholder: "Note".to_owned(),
                optional: true,
            },
            script::Argument {
                placeholder: "Tag".to_owned(),
                optional: false,
            },
        ]);
        assert_eq!(run.accept("Snap"), Ok(ArgOutcome::Next));
        assert_eq!(run.accept(""), Ok(ArgOutcome::Next));
        assert_eq!(run.accept("nightly"), Ok(ArgOutcome::Ready));
        assert_eq!(
            run.values,
            vec!["Snap".to_owned(), String::new(), "nightly".to_owned()]
        );
    }

    #[test]
    fn fnv1a64_names_images_by_content() {
        assert_eq!(fnv1a64(*b"hello"), 0xa430_d846_80aa_bd0b);
        let pixels = Pixels {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 128, 0, 255, 0, 255],
        };
        let name = image_file_name(&pixels);
        assert_eq!(name.len(), 20);
        assert!(name.ends_with(".png"));
        assert!(name[..16].bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(name, image_file_name(&pixels));
        let mut other = pixels;
        other.rgba[0] = 0;
        assert_ne!(name, image_file_name(&other));
    }

    #[test]
    fn unreferenced_files_keeps_only_files_that_left_history() {
        let before: BTreeSet<String> = ["a.png", "b.png"].into_iter().map(str::to_owned).collect();
        let after: BTreeSet<String> = ["b.png", "c.png"].into_iter().map(str::to_owned).collect();
        assert_eq!(
            unreferenced_files(&before, &after),
            vec!["a.png".to_owned()]
        );
    }
}
