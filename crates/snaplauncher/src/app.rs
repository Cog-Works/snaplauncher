use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap},
    io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use snap_core::{
    calc,
    clipboard::{Clip, ClipImage, History},
    config::{
        Appearance, ClipboardConfig, Config, DisplayChoice, ItemHotkey, expand_snippet,
        expand_snippet_with, snippet_prompts,
    },
    currency::{self, Rates},
    dates::Date,
    engine::Engine,
    frecency::Frecency,
    fuzzy,
    model::{Action, App as AppEntry, Effect, Item, ProcessEntry, Section, View},
    plugin,
    script::{self, Script},
    storage,
    update::{self, Release},
};
use snap_win::{
    Pane, apps, files, gpu,
    host::{self, ClipboardOptions, Host, HostEvent},
    http,
    icon::Rgba,
    image::{self, Pixels},
    input,
    launcher::Launcher,
    process,
    shell::{self, RunningScript, ScriptOptions},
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
const PROCESS_REFRESH: Duration = Duration::from_secs(3);
const CALC_HISTORY_MAX: usize = 100;
const SCRIPT_OUTPUT_CAP: usize = 1024 * 1024;
const SCRIPT_OUTPUT_MARKER: &str = "… output cut";
const SYNC_INTERVAL: Duration = Duration::from_secs(60);
const SYNC_PULL_MARGIN: Duration = Duration::from_secs(1);
const UPDATE_MAX_BYTES: u64 = 64 * 1024 * 1024;
const MOVE_DISPLAY_TITLES: [&str; 16] = [
    "Move to Display 1",
    "Move to Display 2",
    "Move to Display 3",
    "Move to Display 4",
    "Move to Display 5",
    "Move to Display 6",
    "Move to Display 7",
    "Move to Display 8",
    "Move to Display 9",
    "Move to Display 10",
    "Move to Display 11",
    "Move to Display 12",
    "Move to Display 13",
    "Move to Display 14",
    "Move to Display 15",
    "Move to Display 16",
];

/// Exported and imported settings, clipboard history and frecency.
#[derive(Serialize, Deserialize)]
struct Backup {
    config: Config,
    clipboard: History,
    frecency: Frecency,
}

#[derive(Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub clipboard: PathBuf,
    pub frecency: PathBuf,
    pub scripts: PathBuf,
    pub updates: PathBuf,
    pub rates: PathBuf,
    pub clips: PathBuf,
    pub calc_history: PathBuf,
    pub vars: PathBuf,
    pub plugins: PathBuf,
    pub rates_history: PathBuf,
}

/// Host clipboard settings derived from the saved configuration.
pub fn clipboard_options(config: &ClipboardConfig) -> ClipboardOptions {
    ClipboardOptions {
        enabled: config.enabled,
        images: config.images,
        files: config.files,
        clear_after_seconds: config.clear_after_seconds,
        excluded_apps: config.excluded_apps.clone(),
    }
}

/// Scripts from the scripts folder, custom scripts in Settings and enabled
/// plugins, merged for the engine.
pub fn discover_scripts(paths: &Paths, config: &Config) -> Vec<Script> {
    let mut scripts = script::discover(&paths.scripts);
    for custom in &config.custom_scripts {
        let name = custom.name.trim();
        let path = custom.path.trim();
        if name.is_empty() || path.is_empty() {
            continue;
        }
        scripts.push(Script {
            path: PathBuf::from(path),
            title: name.to_owned(),
            description: String::new(),
            arguments: custom.arguments.clone(),
            output: custom.output,
            keywords: custom.keywords.clone(),
            icon: custom.icon.clone(),
            working_dir: custom.working_dir.as_deref().map(PathBuf::from),
            environment: custom
                .environment
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            timeout_seconds: custom.timeout_seconds,
            background: custom.background,
            plugin: None,
        });
    }
    if let Ok(entries) = std::fs::read_dir(&paths.plugins) {
        let mut folders: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        folders.sort();
        for folder in folders {
            let Ok(bytes) = std::fs::read(folder.join("plugin.json")) else {
                continue;
            };
            let Some(manifest) = plugin::parse_manifest(&bytes) else {
                continue;
            };
            if config
                .disabled_plugins
                .iter()
                .any(|name| name == &manifest.name)
            {
                continue;
            }
            scripts.extend(manifest.scripts(&folder));
        }
    }
    scripts.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.path.cmp(&b.path))
    });
    scripts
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
    FilesChanged,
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
    ScriptChunk {
        generation: u64,
        bytes: Vec<u8>,
    },
    Processes(Vec<ProcessEntry>),
    CompressDone(Result<PathBuf, String>),
    Update(Option<(Release, u64)>),
    UpdateInstall(Result<(), String>),
    Rates(Result<Rates, String>),
    HistoricalRates {
        date: String,
        result: Result<Rates, String>,
    },
    SyncPulled(Option<Box<SyncPulled>>),
}

/// A snapshot of remote files newer than the local copies.
pub struct SyncPulled {
    config: Option<Config>,
    history: Option<History>,
    frecency: Option<Frecency>,
    folder: PathBuf,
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
    Running { text: String },
    Done { text: String, code: Option<i32> },
}

/// One input of a prompt view.
#[derive(Clone, Debug, PartialEq)]
pub struct PromptStep {
    /// Shown in the field while this step is asked.
    pub placeholder: String,
    /// Whether an empty value may be submitted.
    pub optional: bool,
    /// Whether the answer is typed in a text area.
    pub multiline: bool,
    /// Pre-filled answer.
    pub initial: String,
}

/// What a prompt does with its answers once all steps are accepted.
#[derive(Clone, Debug, PartialEq)]
pub enum PromptDone {
    /// Expand a snippet with the answers, then paste it.
    Snippet { text: Arc<str>, back: View },
    /// Copy or move paths into the folder in the first answer.
    Transfer {
        paths: Arc<[PathBuf]>,
        copy: bool,
        back: View,
    },
    /// Replace the text of a clipboard history entry.
    EditClip { id: u64 },
}

/// A prompt view's state: one or more inputs asked in turn.
#[derive(Clone, Debug, PartialEq)]
pub struct PromptState {
    pub title: String,
    pub hint: String,
    pub steps: Vec<PromptStep>,
    pub answers: Vec<String>,
    pub step: usize,
    pub kind: PromptDone,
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
    pub window_width: f32,
    pub window_height: f32,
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
    pub prompt: Signal<Option<Rc<PromptState>>>,
    pub prompt_text: Signal<String>,
    pub window_width: f32,
    pub window_height: f32,
    pub heights: VariableHeights,
    pub field: RefCell<Option<NodeHandle>>,
    pub main_list: RefCell<Option<NodeHandle>>,
    pub panel_field: RefCell<Option<NodeHandle>>,
    pub prompt_field: RefCell<Option<NodeHandle>>,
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
    files_indexing: Cell<bool>,
    watch_stop: RefCell<Option<Arc<AtomicBool>>>,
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
    processes_loading: Cell<bool>,
    processes_last: Cell<Option<Instant>>,
    update_downloading: Cell<bool>,
    historical_fetching: RefCell<Option<String>>,
    historical_last_failure: Cell<Option<u64>>,
    sync_checking: Cell<bool>,
    hotkey_ok: Cell<bool>,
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
            window_width,
            window_height,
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
            prompt: runtime.signal(None),
            prompt_text: runtime.signal(String::new()),
            window_width,
            window_height,
            heights,
            field: RefCell::new(None),
            main_list: RefCell::new(None),
            panel_field: RefCell::new(None),
            prompt_field: RefCell::new(None),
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
            files_indexing: Cell::new(false),
            watch_stop: RefCell::new(None),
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
            processes_loading: Cell::new(false),
            processes_last: Cell::new(None),
            update_downloading: Cell::new(false),
            historical_fetching: RefCell::new(None),
            historical_last_failure: Cell::new(None),
            sync_checking: Cell::new(false),
            hotkey_ok: Cell::new(true),
        });
        app.refresh(true);
        app.install_query_effect();
        app.start_timers();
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

    /// Periodic work: process list refresh while visible, and sync checks.
    fn start_timers(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.tasks.spawn(async move {
            loop {
                zgx::timer::sleep(Duration::from_secs(1)).await;
                let Some(app) = weak.upgrade() else {
                    break;
                };
                if app.visible.get() && app.current_view() == View::Processes {
                    app.maybe_load_processes(false);
                }
            }
        });
        let weak = Rc::downgrade(self);
        self.tasks.spawn(async move {
            loop {
                zgx::timer::sleep(SYNC_INTERVAL).await;
                let Some(app) = weak.upgrade() else {
                    break;
                };
                app.maybe_pull_sync();
            }
        });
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
        self.restart_watcher();
        self.spawn_files_index();
        self.maybe_load_processes(false);
        self.maybe_pull_sync();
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
        if self.current_view() == View::Processes {
            self.maybe_load_processes(false);
        }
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

    fn cursor_scale(&self) -> f64 {
        // A 1x1 window's place says which display the pointer is on.
        let (x, y) = window::launcher_position((1, 1));
        self.displays.with_untracked(|displays| {
            displays
                .iter()
                .find(|d| {
                    let (left, top) = d.position;
                    (left..left + d.size.0 as i32).contains(&x)
                        && (top..top + d.size.1 as i32).contains(&y)
                })
                .or_else(|| displays.iter().find(|d| d.primary))
                .map_or(1.0, |d| d.scale_factor)
        })
    }

    fn display_scale_for_work(&self, work: (i32, i32, i32, i32)) -> f64 {
        let (cx, cy) = (
            work.0 + (work.2 - work.0) / 2,
            work.1 + (work.3 - work.1) / 2,
        );
        self.displays.with_untracked(|displays| {
            displays
                .iter()
                .find(|d| {
                    let (left, top) = d.position;
                    (left..left + d.size.0 as i32).contains(&cx)
                        && (top..top + d.size.1 as i32).contains(&cy)
                })
                .or_else(|| displays.iter().find(|d| d.primary))
                .map_or(1.0, |d| d.scale_factor)
        })
    }

    fn put_on_screen(&self) {
        let launcher = self.launcher.borrow();
        let Some(launcher) = launcher.as_ref() else {
            return;
        };
        let display = self.engine.borrow().sources.config.window.display;
        let (scale, work) = match display {
            DisplayChoice::Cursor => (self.cursor_scale(), None),
            DisplayChoice::Primary => match window::primary_work_area() {
                Some(work) => (self.display_scale_for_work(work), Some(work)),
                None => (self.cursor_scale(), None),
            },
            DisplayChoice::Focused => match self
                .last_foreground
                .get()
                .and_then(window::monitor_work_for_window)
            {
                Some(work) => (self.display_scale_for_work(work), Some(work)),
                None => (self.cursor_scale(), None),
            },
        };
        let width = (f64::from(self.window_width) * scale).round() as u32;
        let height = (f64::from(self.window_height) * scale).round() as u32;
        let (x, y) = match work {
            Some(work) => position_in_work((width, height), work),
            None => window::launcher_position((width, height)),
        };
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
        let panel_height = (self.window_height - GAP - BAR_HEIGHT).max(0.);
        let pane = |y: f32, height: f32| Pane {
            x: 0.,
            y: y * scale,
            width: self.window_width * scale,
            height: height * scale,
        };
        let panes = [pane(0., panel_height), pane(panel_height + GAP, BAR_HEIGHT)];
        self.blurred.set(launcher.shape(&panes, RADIUS * scale));
    }

    fn active_field(&self) -> Option<NodeHandle> {
        if self.panel_open.with_untracked(|open| *open) {
            self.panel_field.borrow().clone()
        } else if self.current_view() == View::Prompt && self.current_prompt_multiline() {
            self.prompt_field.borrow().clone()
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
                self.files_indexing.set(false);
                let engine_files = files.clone();
                self.engine.borrow_mut().set_files(engine_files);
                if let Err(error) = self.searches.replace(files) {
                    self.report_error(error);
                } else {
                    match self.current_view() {
                        View::Files => self.refresh(false),
                        View::Root => self.refresh(false),
                        _ => {}
                    }
                }
            }
            Incoming::FilesChanged => {
                if !self.files_indexing.get() {
                    self.spawn_files_index();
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
            Incoming::ScriptChunk { generation, bytes } => {
                if generation != self.script_generation.get() {
                    return;
                }
                let Some(run) = self.script.with_untracked(Clone::clone) else {
                    return;
                };
                let ScriptPhase::Running { text } = &run.phase else {
                    return;
                };
                let mut next = (*run).clone();
                let mut text = text.clone();
                append_script_chunk(&mut text, &bytes);
                next.phase = ScriptPhase::Running { text };
                self.script.set(Some(Rc::new(next)));
            }
            Incoming::Processes(processes) => {
                self.processes_loading.set(false);
                self.processes_last.set(Some(Instant::now()));
                self.engine.borrow_mut().sources.processes = processes;
                if self.current_view() == View::Processes {
                    self.refresh(false);
                }
            }
            Incoming::CompressDone(result) => match result {
                Ok(path) => {
                    self.status.set(Some(format!("Created {}", path.display())));
                    self.spawn_files_index();
                    if matches!(self.current_view(), View::Root | View::Files) {
                        self.refresh(false);
                    }
                }
                Err(e) => self.report_error(format!("Compress failed: {e}")),
            },
            Incoming::UpdateInstall(result) => {
                self.update_downloading.set(false);
                match result {
                    Ok(()) => self.run_effect(Effect::Quit, View::Root),
                    Err(e) => {
                        self.status.set(None);
                        self.report_error(e);
                    }
                }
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
                        let all_crypto = currency::CRYPTO_IDS
                            .iter()
                            .all(|(code, _)| rates.rates.contains_key(*code));
                        if all_crypto {
                            self.rates_last_failure.set(None);
                        } else {
                            // Without crypto prices, back off before asking again.
                            self.rates_last_failure.set(Some(now_secs()));
                        }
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
            Incoming::HistoricalRates { date, result } => {
                self.historical_fetching.borrow_mut().take();
                match result {
                    Ok(rates) => {
                        self.historical_last_failure.set(None);
                        let snapshot = {
                            let mut engine = self.engine.borrow_mut();
                            engine.sources.historical_rates.insert(date, rates);
                            engine.sources.historical_rates.clone()
                        };
                        if let Err(e) = storage::save(&self.paths.rates_history, &snapshot) {
                            self.report_error(format!("Save currency rates: {e}"));
                        }
                        if self.current_view() == View::Root {
                            self.refresh(false);
                        }
                    }
                    Err(e) => {
                        self.historical_last_failure.set(Some(now_secs()));
                        self.report_error(format!("Currency rates: {e}"));
                    }
                }
            }
            Incoming::SyncPulled(pulled) => {
                self.sync_checking.set(false);
                if let Some(pulled) = pulled {
                    self.apply_sync_pulled(*pulled);
                }
            }
        }
    }

    fn on_host_event(&self, event: HostEvent) {
        match event {
            HostEvent::Toggle => self.toggle(),
            HostEvent::ClipboardText(text) => self.on_clipboard_text(text),
            HostEvent::ClipboardImage(bytes) => self.on_clipboard_image(bytes),
            HostEvent::ClipboardFiles(paths) => self.on_clipboard_files(paths),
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
            HostEvent::TrayToggleClipboard => self.toggle_clipboard_history(),
            HostEvent::TrayQuit => self.run_effect(Effect::Quit, View::Root),
        }
    }

    fn toggle_clipboard_history(&self) {
        let result = self.change_config(|config| {
            config.clipboard.enabled = !config.clipboard.enabled;
            Ok(())
        });
        match result {
            Ok(()) => {
                let on = self.config().clipboard.enabled;
                self.status.set(Some(
                    if on {
                        "Clipboard history on."
                    } else {
                        "Clipboard history paused."
                    }
                    .to_owned(),
                ));
            }
            Err(e) => self.report_error(e),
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

    fn on_clipboard_files(&self, paths: Vec<PathBuf>) {
        let (enabled, capture, max) = {
            let engine = self.engine.borrow();
            let clipboard = &engine.sources.config.clipboard;
            (clipboard.enabled, clipboard.files, clipboard.max_items)
        };
        if !enabled || !capture || paths.is_empty() {
            return;
        }
        let changed = {
            let mut engine = self.engine.borrow_mut();
            engine.sources.history.push_files(&paths, now_secs(), max)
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

    /// The version and changelog of the selected update item, when it has notes.
    pub fn selected_changelog(&self) -> Option<(String, String)> {
        let version =
            self.with_selected(|item| item.id.strip_prefix("update:").map(str::to_owned))??;
        let engine = self.engine.borrow();
        let release = engine.sources.update.as_ref()?;
        if version_text(release.version) != version {
            return None;
        }
        let changelog = release.changelog.trim();
        (!changelog.is_empty()).then(|| (version, changelog.to_owned()))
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
        // Script and Prompt use the field for input, not result filtering.
        if matches!(self.current_view(), View::Script | View::Prompt) {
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
        if view == View::Root {
            let query = self.query.with_untracked(Clone::clone);
            let assignment = {
                let engine = self.engine.borrow();
                calc::assign(&query, &engine.sources.variables)
            };
            if let Some((name, value, _)) = assignment {
                let changed = {
                    let mut engine = self.engine.borrow_mut();
                    if engine.sources.variables.get(&name).copied() == Some(value) {
                        false
                    } else {
                        engine.sources.variables.insert(name, value);
                        true
                    }
                };
                if changed {
                    let variables = self.engine.borrow().sources.variables.clone();
                    if let Err(e) = storage::save(&self.paths.vars, &variables) {
                        self.report_error(format!("Save variables: {e}"));
                    }
                }
            }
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
        let view = self.current_view();
        let query = self.panel_query.with_untracked(Clone::clone);
        let pinned = self.engine.borrow().sources.config.pinned.clone();
        let display_count = self.displays.with_untracked(Vec::len);
        let actions = self
            .with_selected_untracked(|item| {
                let mut all = item.actions.clone();
                if view == View::Root && takes_shortcut(&item.id) {
                    all.push(Action {
                        title: "Set Shortcut…",
                        effect: Effect::SetHotkey {
                            id: Arc::from(item.id.as_str()),
                            title: Arc::from(item.title.as_str()),
                        },
                    });
                }
                let eligible = match view {
                    View::Root => {
                        self.engine.borrow().root_by_id(&item.id).is_some()
                            || item.id.starts_with("file:")
                            || item.id.starts_with("snippet:")
                    }
                    View::Files => item.id.starts_with("file:"),
                    View::Snippets => item.id.starts_with("snippet:"),
                    _ => false,
                };
                if eligible {
                    let is_pinned = pinned.iter().any(|id| id == &item.id);
                    all.push(Action {
                        title: if is_pinned { "Unpin" } else { "Pin to Top" },
                        effect: Effect::TogglePinned {
                            id: Arc::from(item.id.as_str()),
                            title: Arc::from(item.title.as_str()),
                        },
                    });
                }
                if display_count > 1
                    && let Some(hwnd) = item
                        .id
                        .strip_prefix("win:")
                        .and_then(|id| id.parse::<isize>().ok())
                {
                    for (index, title) in MOVE_DISPLAY_TITLES
                        .iter()
                        .enumerate()
                        .take(display_count.min(MOVE_DISPLAY_TITLES.len()))
                    {
                        all.push(Action {
                            title,
                            effect: Effect::MoveWindowToDisplay(hwnd, index),
                        });
                    }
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
        let previous = self.current_view();
        if previous == View::Script && view != View::Script {
            self.discard_script();
        }
        if previous == View::Prompt && view != View::Prompt {
            self.prompt.set(None);
            self.prompt_text.set(String::new());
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
        if view == View::Processes {
            self.maybe_load_processes(true);
        }
    }

    pub fn leave_view(&self) {
        if self.current_view() == View::Prompt {
            self.prompt_cancel();
            return;
        }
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
        if self.current_view() == View::Prompt {
            let multiline = self.current_prompt_multiline();
            return match key {
                Key::Enter if !multiline || ctrl => {
                    if !repeat {
                        self.prompt_accept();
                    }
                    true
                }
                Key::Escape => {
                    if !repeat {
                        self.prompt_cancel();
                    }
                    true
                }
                Key::Backspace
                    if !modifiers.control
                        && !modifiers.alt
                        && !modifiers.meta
                        && if multiline {
                            self.prompt_text.with_untracked(String::is_empty)
                        } else {
                            self.query.with_untracked(String::is_empty)
                        } =>
                {
                    if !repeat {
                        self.prompt_cancel();
                    }
                    true
                }
                _ => false,
            };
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
        if ctrl
            && let Key::Character(ch) = key
            && ch.eq_ignore_ascii_case("z")
        {
            if matches!(self.current_view(), View::Clipboard | View::Root)
                && self.query.with_untracked(String::is_empty)
            {
                if !repeat {
                    self.restore_clips();
                }
                return true;
            }
            return false;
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
        } else if self.current_view() == View::Prompt {
            self.prompt_cancel();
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
        if from_view == View::Root
            && item_id.starts_with("calc:")
            && let Effect::Copy(copy) | Effect::Paste(copy) = &effect
        {
            self.record_calc(&item_id, copy);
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

    fn record_calc(&self, item_id: &str, copy: &str) {
        let entry = self.items.with_untracked(|items| {
            items
                .iter()
                .find(|item| item.id == item_id && item.kind == "Calculator")
                .map(|item| (item.subtitle.clone(), item.title.clone()))
        });
        let Some((expression, display)) = entry else {
            return;
        };
        let snapshot = {
            let mut engine = self.engine.borrow_mut();
            engine.sources.calc_history.push(
                expression,
                display,
                copy.to_owned(),
                now_secs(),
                CALC_HISTORY_MAX,
            );
            engine.sources.calc_history.clone()
        };
        if let Err(e) = storage::save(&self.paths.calc_history, &snapshot) {
            self.report_error(format!("Save calculator history: {e}"));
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
        let generation = self.script_generation.get().wrapping_add(1);
        self.script_generation.set(generation);
        let run = ScriptRun {
            script,
            values: Vec::new(),
            phase: if has_arguments {
                ScriptPhase::Asking
            } else {
                ScriptPhase::Running {
                    text: String::new(),
                }
            },
        };
        self.preview_offset.set(0.0);
        self.script.set(Some(Rc::new(run)));
        self.enter_view(View::Script);
        if !has_arguments && output {
            let script = self
                .script
                .with_untracked(|run| run.as_ref().map(|run| run.script.clone()));
            if let Some(script) = script {
                self.spawn_script(&script, Vec::new(), generation);
            }
        }
    }

    fn spawn_script(&self, script: &Script, values: Vec<String>, generation: u64) {
        let job = Arc::new(ScriptJob::default());
        *self.script_job.borrow_mut() = Some(Arc::clone(&job));
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let options = script_options(script, values);
        let path = script.path.clone();
        let timeout = script.timeout_seconds.map(Duration::from_secs);
        std::thread::spawn(move || {
            let (chunk_tx, chunk_rx) = mpsc::channel::<Vec<u8>>();
            match RunningScript::start_streaming(&path, &options, chunk_tx) {
                Ok(running) => {
                    let running = Arc::new(running);
                    job.attach(Arc::clone(&running));
                    let forward_tx = tx.clone();
                    let forward_wake = wake.clone();
                    let forward = std::thread::spawn(move || {
                        while let Ok(bytes) = chunk_rx.recv() {
                            if forward_tx
                                .send(Incoming::ScriptChunk { generation, bytes })
                                .is_err()
                            {
                                break;
                            }
                            forward_wake.wake();
                        }
                    });
                    let output = running.wait_timeout(timeout);
                    let _ = forward.join();
                    let _ = tx.send(Incoming::Script {
                        generation,
                        output: Ok(output),
                    });
                    wake.wake();
                }
                Err(error) => {
                    let _ = tx.send(Incoming::Script {
                        generation,
                        output: Err(error.to_string()),
                    });
                    wake.wake();
                }
            }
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
            ScriptPhase::Running { .. } => {}
        }
    }

    fn run_accepted_script(&self, mut run: ScriptRun) {
        self.status.set(None);
        self.last_query.borrow_mut().clear();
        self.query.set(String::new());
        if !run.script.output {
            self.hide();
            let options = script_options(&run.script, run.values.clone());
            if let Err(e) = shell::run_script_with(&run.script.path, &options) {
                self.report_error(format!("Run script failed: {e}"));
            }
            return;
        }
        let generation = self.script_generation.get().wrapping_add(1);
        self.script_generation.set(generation);
        run.phase = ScriptPhase::Running {
            text: String::new(),
        };
        let script = run.script.clone();
        let values = run.values.clone();
        self.script.set(Some(Rc::new(run)));
        self.preview_offset.set(0.0);
        self.spawn_script(&script, values, generation);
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
            | Effect::PasteImage(_)
            | Effect::EditClip(_)
            | Effect::RestoreClips
            | Effect::MovePathsTo(_)
            | Effect::CopyPathsTo(_)
            | Effect::TogglePinned { .. }
            | Effect::EndProcess(_)
            | Effect::RecyclePath(_)
            | Effect::CompressPaths(_)
            | Effect::InstallUpdate { .. } => false,
            Effect::RunScript(path) => match self.script_for(path) {
                None => true,
                Some(script) => {
                    script.background || (script.arguments.is_empty() && !script.output)
                }
            },
            _ => true,
        }
    }

    fn run_effect(&self, effect: Effect, from_view: View) {
        let asks_snippet = from_view == View::Snippets
            && matches!(&effect, Effect::Paste(text) if !snippet_prompts(text).is_empty());
        if !asks_snippet && self.effect_hides(&effect) {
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
                if from_view == View::Snippets {
                    let prompts = snippet_prompts(&text);
                    if !prompts.is_empty() {
                        let steps = prompts
                            .into_iter()
                            .map(|prompt| PromptStep {
                                placeholder: prompt.label,
                                optional: prompt.optional,
                                multiline: false,
                                initial: String::new(),
                            })
                            .collect();
                        self.open_prompt(PromptState {
                            title: "Snippet".to_owned(),
                            hint: String::new(),
                            steps,
                            answers: Vec::new(),
                            step: 0,
                            kind: PromptDone::Snippet {
                                text,
                                back: View::Snippets,
                            },
                        });
                        return;
                    }
                }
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
            Effect::CopyPaths(paths) => {
                if let Err(e) = input::set_clipboard_files(&paths) {
                    self.report_error(format!("Copy failed: {e}"));
                }
            }
            Effect::PasteFiles(paths) => {
                if paths.iter().any(|path| !path.exists()) {
                    self.report_error("Paste failed: files are gone");
                    return;
                }
                if let Err(e) = input::set_clipboard_files(&paths) {
                    self.report_error(format!("Paste failed: {e}"));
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
            Effect::MovePathsTo(paths) => self.open_transfer(paths, false, from_view),
            Effect::CopyPathsTo(paths) => self.open_transfer(paths, true, from_view),
            Effect::CompressPaths(paths) => {
                let Some(path) = paths.first().cloned() else {
                    return;
                };
                let tx = self.tx.clone();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    let result = shell::compress_zip(&path).map_err(|e| e.to_string());
                    let _ = tx.send(Incoming::CompressDone(result));
                    wake.wake();
                });
            }
            Effect::OpenWith(path) => {
                if let Err(e) = shell::open_with(&path) {
                    self.report_error(format!("Open with failed: {e}"));
                }
            }
            Effect::RecyclePath(path) => {
                if let Err(e) = shell::recycle_paths(std::slice::from_ref(&path)) {
                    self.report_error(format!("Delete failed: {e}"));
                } else {
                    self.status.set(Some("Moved to Recycle Bin.".to_owned()));
                    self.spawn_files_index();
                    if matches!(self.current_view(), View::Root | View::Files) {
                        self.refresh(false);
                    }
                }
            }
            Effect::RunScript(path) => match self.script_for(&path) {
                Some(script) if script.background => {
                    let options = script_options(&script, Vec::new());
                    if let Err(e) = shell::run_script_with(&script.path, &options) {
                        self.report_error(format!("Run script failed: {e}"));
                    }
                }
                None => {
                    if let Err(e) = shell::run_script_with(&path, &ScriptOptions::default()) {
                        self.report_error(format!("Run script failed: {e}"));
                    }
                }
                Some(script) if script.arguments.is_empty() && !script.output => {
                    let options = script_options(&script, Vec::new());
                    if let Err(e) = shell::run_script_with(&script.path, &options) {
                        self.report_error(format!("Run script failed: {e}"));
                    }
                }
                Some(script) => self.start_script(script),
            },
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
            Effect::EndProcess(pid) => {
                if let Err(e) = process::end(pid) {
                    self.report_error(format!("End process failed: {e}"));
                } else {
                    self.maybe_load_processes(true);
                }
            }
            Effect::MinimizeWindow(hwnd) => {
                if let Err(e) = window::minimize(hwnd) {
                    self.report_error(format!("Minimize window failed: {e}"));
                }
            }
            Effect::ToggleAlwaysOnTop(hwnd) => {
                if let Err(e) = window::toggle_always_on_top(hwnd) {
                    self.report_error(format!("Always on top failed: {e}"));
                }
            }
            Effect::ToggleFullScreen(hwnd) => {
                if let Err(e) = window::toggle_fullscreen(hwnd) {
                    self.report_error(format!("Full screen failed: {e}"));
                }
            }
            Effect::MoveWindowToDisplay(hwnd, index) => {
                if let Err(e) = window::move_to_display(hwnd, index) {
                    self.report_error(format!("Move to display failed: {e}"));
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
                self.status
                    .set(Some("Deleted. Ctrl+Z restores.".to_owned()));
            }
            Effect::EditClip(id) => self.open_edit_clip(id),
            Effect::RestoreClips => self.restore_clips(),
            Effect::TogglePinClip(id) => {
                self.engine.borrow_mut().sources.history.toggle_pin(id);
                self.save_history();
                self.refresh(false);
            }
            Effect::ClearClips => {
                if self.engine.borrow_mut().sources.history.clear() {
                    self.save_history();
                    self.refresh(false);
                    self.status
                        .set(Some("History cleared. Ctrl+Z restores.".to_owned()));
                }
            }
            Effect::TogglePinned { id, title: _ } => {
                let id = id.to_string();
                let result = self.change_config(|config| {
                    if let Some(position) = config.pinned.iter().position(|entry| entry == &id) {
                        config.pinned.remove(position);
                    } else {
                        config.pinned.push(id);
                    }
                    Ok(())
                });
                if let Err(e) = result {
                    self.report_error(e);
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
            Effect::InstallUpdate { url, digest } => {
                let Some(digest) = digest.filter(|digest| {
                    digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit())
                }) else {
                    return;
                };
                if self.update_downloading.replace(true) {
                    return;
                }
                self.status.set(Some("Downloading update…".to_owned()));
                let tx = self.tx.clone();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    let result = (|| -> Result<(), String> {
                        let dest = std::env::temp_dir()
                            .join(format!("SnapLauncher-Setup-{}.exe", std::process::id()));
                        let agent = format!("SnapLauncher/{}", env!("CARGO_PKG_VERSION"));
                        http::download(&url, &agent, &dest, UPDATE_MAX_BYTES)
                            .map_err(|e| format!("Update install failed: {e}"))?;
                        let actual = http::sha256_file(&dest)
                            .map_err(|e| format!("Update install failed: {e}"))?;
                        if !actual.eq_ignore_ascii_case(&digest) {
                            let _ = std::fs::remove_file(&dest);
                            return Err(
                                "The downloaded update didn't match its checksum. Nothing was installed."
                                    .to_owned(),
                            );
                        }
                        std::process::Command::new(&dest)
                            .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
                            .spawn()
                            .map_err(|e| {
                                let _ = std::fs::remove_file(&dest);
                                format!("Update install failed: {e}")
                            })?;
                        Ok(())
                    })();
                    let _ = tx.send(Incoming::UpdateInstall(result));
                    wake.wake();
                });
            }
            Effect::ExportBackup => match self.export_backup() {
                Ok(message) => {
                    self.status.set(Some(message));
                }
                Err(e) => self.report_error(e),
            },
            Effect::ImportBackup => match self.import_backup() {
                Ok(message) => {
                    self.status.set(Some(message));
                }
                Err(e) => self.report_error(e),
            },
            Effect::ResetSettings => match self.reset_settings() {
                Ok(message) => {
                    self.status.set(Some(message));
                }
                Err(e) => self.report_error(e),
            },
            Effect::OpenPluginsFolder => {
                let folder = self.plugins_folder();
                if let Err(e) = shell::open(&folder.to_string_lossy()) {
                    self.report_error(format!("Open plugins folder failed: {e}"));
                }
            }
            Effect::SyncNow => match self.sync_now() {
                Ok(message) => {
                    self.status.set(Some(message));
                }
                Err(e) => self.report_error(e),
            },
            Effect::Reload => self.reload(),
            Effect::Quit => {
                self.stop_watcher();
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
        if let Err(e) = self.saver.save(Snapshot::Frecency(snapshot.clone())) {
            self.report_error(format!("Save frecency: {e}"));
        }
        let folder = self.engine.borrow().sources.config.sync.folder.clone();
        if let Some(folder) = folder {
            let _ = std::thread::Builder::new()
                .name("snap-sync-frecency".into())
                .spawn(move || {
                    let _ = push_sync_frecency(&folder, &snapshot);
                });
        }
    }

    fn save_history(&self) {
        let (snapshot, folder, clipboard) = {
            let engine = self.engine.borrow();
            (
                engine.sources.history.clone(),
                engine.sources.config.sync.folder.clone(),
                engine.sources.config.sync.clipboard,
            )
        };
        let removed = self.clips.update_referenced(&snapshot);
        if !removed.is_empty() {
            self.clips.queue(ClipTask::Delete(removed));
        }
        if let Err(e) = self.saver.save(Snapshot::Clipboard(snapshot.clone())) {
            self.report_error(format!("Save clipboard: {e}"));
        }
        if let Some(folder) = folder {
            let clips = self.paths.clips.clone();
            let _ = std::thread::Builder::new()
                .name("snap-sync-clipboard".into())
                .spawn(move || {
                    let _ = push_sync_history(&folder, &clips, clipboard, &snapshot);
                });
        }
    }

    fn restore_clips(&self) {
        let restored = self.engine.borrow_mut().sources.history.undo();
        if restored {
            self.save_history();
            self.refresh(false);
            self.status.set(Some("Restored deleted clips.".to_owned()));
        } else {
            self.status.set(Some("Nothing to restore.".to_owned()));
        }
    }

    fn open_edit_clip(&self, id: u64) {
        let clip = {
            let engine = self.engine.borrow();
            engine
                .sources
                .history
                .iter()
                .find(|clip| clip.id == id)
                .cloned()
        };
        let Some(clip) = clip else {
            self.report_error("That clip can't be edited.");
            return;
        };
        if clip.image().is_some() || clip.files().is_some() {
            self.report_error("That clip can't be edited.");
            return;
        }
        self.open_prompt(PromptState {
            title: "Edit Clip".to_owned(),
            hint: "Change the text, then save.".to_owned(),
            steps: vec![PromptStep {
                placeholder: "Text".to_owned(),
                optional: false,
                multiline: true,
                initial: clip.text().to_string(),
            }],
            answers: Vec::new(),
            step: 0,
            kind: PromptDone::EditClip { id },
        });
    }

    fn open_transfer(&self, paths: Arc<[PathBuf]>, copy: bool, back: View) {
        self.open_prompt(PromptState {
            title: if copy {
                "Copy to Folder"
            } else {
                "Move to Folder"
            }
            .to_owned(),
            hint: format!(
                "{} {} item(s). Enter a folder path, then choose {}.",
                if copy { "Copy" } else { "Move" },
                paths.len(),
                if copy { "Copy" } else { "Move" }
            ),
            steps: vec![PromptStep {
                placeholder: "Folder path".to_owned(),
                optional: false,
                multiline: false,
                initial: String::new(),
            }],
            answers: Vec::new(),
            step: 0,
            kind: PromptDone::Transfer { paths, copy, back },
        });
    }

    fn open_prompt(&self, state: PromptState) {
        self.status.set(None);
        let initial = state
            .steps
            .first()
            .map(|step| step.initial.clone())
            .unwrap_or_default();
        let multiline = state.steps.first().is_some_and(|step| step.multiline);
        self.prompt.set(Some(Rc::new(state)));
        self.prompt_text.set(if multiline {
            initial.clone()
        } else {
            String::new()
        });
        self.enter_view(View::Prompt);
        if !multiline {
            self.query.set(initial);
        }
        self.focus_field();
    }

    fn current_prompt_multiline(&self) -> bool {
        self.prompt.with_untracked(|prompt| {
            prompt.as_ref().is_some_and(|prompt| {
                prompt
                    .steps
                    .get(prompt.step)
                    .is_some_and(|step| step.multiline)
            })
        })
    }

    /// Whether the current prompt step types into a text area.
    pub fn prompt_multiline(&self) -> bool {
        self.prompt.with(|prompt| {
            prompt.as_ref().is_some_and(|prompt| {
                prompt
                    .steps
                    .get(prompt.step)
                    .is_some_and(|step| step.multiline)
            })
        })
    }

    pub fn prompt_title(&self) -> String {
        self.prompt
            .with(|prompt| prompt.as_ref().map(|prompt| prompt.title.clone()))
            .unwrap_or_default()
    }

    pub fn prompt_hint(&self) -> String {
        self.prompt
            .with(|prompt| prompt.as_ref().map(|prompt| prompt.hint.clone()))
            .unwrap_or_default()
    }

    pub fn prompt_placeholder(&self) -> String {
        self.prompt
            .with(|prompt| {
                prompt.as_ref().and_then(|prompt| {
                    prompt
                        .steps
                        .get(prompt.step)
                        .map(|step| step.placeholder.clone())
                })
            })
            .unwrap_or_default()
    }

    pub fn prompt_detail(&self) -> String {
        self.prompt
            .with(|prompt| {
                prompt.as_ref().and_then(|prompt| {
                    (prompt.steps.len() > 1).then(|| {
                        crate::i18n::t_args(
                            "Argument {n} of {m}",
                            &[
                                ("n", &(prompt.step + 1).to_string()),
                                ("m", &prompt.steps.len().to_string()),
                            ],
                        )
                    })
                })
            })
            .unwrap_or_default()
    }

    /// Answers paired with their step labels, in order.
    pub fn prompt_answers(&self) -> Vec<(String, String)> {
        self.prompt.with(|prompt| {
            prompt.as_ref().map_or_else(Vec::new, |prompt| {
                prompt
                    .steps
                    .iter()
                    .zip(&prompt.answers)
                    .map(|(step, answer)| (step.placeholder.clone(), answer.clone()))
                    .collect()
            })
        })
    }

    pub fn prompt_button_label(&self) -> &'static str {
        self.prompt.with(|prompt| {
            prompt.as_ref().map_or("Save", |prompt| match &prompt.kind {
                PromptDone::Transfer { copy: false, .. } => "Move",
                PromptDone::Transfer { copy: true, .. } => "Copy",
                _ if prompt.step + 1 >= prompt.steps.len() => "Save",
                _ => "Next",
            })
        })
    }

    /// Accepts the current prompt step, advancing or finishing the prompt.
    pub fn prompt_accept(&self) {
        let Some(run) = self.prompt.with_untracked(Clone::clone) else {
            return;
        };
        let multiline = run.steps.get(run.step).is_some_and(|step| step.multiline);
        let raw = if multiline {
            self.prompt_text.with_untracked(Clone::clone)
        } else {
            self.query.with_untracked(Clone::clone)
        };
        match accept_prompt_step((*run).clone(), &raw) {
            Err(message) => {
                self.status.set(Some(message));
                self.focus_field();
            }
            Ok(PromptStepOutcome::Next(next)) => {
                let next_step = &next.steps[next.step];
                let initial = next_step.initial.clone();
                let next_multiline = next_step.multiline;
                self.status.set(None);
                self.prompt.set(Some(Rc::new(next)));
                if next_multiline {
                    self.prompt_text.set(initial);
                    self.query.set(String::new());
                } else {
                    self.prompt_text.set(String::new());
                    self.query.set(initial);
                }
                self.last_query.borrow_mut().clear();
                self.focus_field();
            }
            Ok(PromptStepOutcome::Done(next)) => {
                self.prompt.set(Some(Rc::new(next.clone())));
                self.finish_prompt(&next);
            }
        }
    }

    fn finish_prompt(&self, run: &PromptState) {
        match &run.kind {
            PromptDone::Snippet { text, back: _ } => {
                let clipboard = if text.contains("{clipboard}") {
                    input::clipboard_text().unwrap_or_default()
                } else {
                    String::new()
                };
                let answers: Vec<(String, String)> = run
                    .steps
                    .iter()
                    .zip(&run.answers)
                    .map(|(step, answer)| (step.placeholder.clone(), answer.clone()))
                    .collect();
                let (expanded, left) =
                    expand_snippet_with(text, &clipboard, shell::local_time(), &answers);
                if let Err(e) = input::set_clipboard_text(&expanded) {
                    self.prompt.set(None);
                    self.enter_view(View::Snippets);
                    self.report_error(format!("Clipboard failed: {e}"));
                    return;
                }
                let Some(hwnd) = self.last_foreground.get() else {
                    self.prompt.set(None);
                    self.enter_view(View::Snippets);
                    self.report_error("Paste failed: no previous window");
                    return;
                };
                self.prompt.set(None);
                self.hide();
                let tx = self.tx.clone();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    let result = input::paste_into_with_left(hwnd, left).map_err(|e| e.to_string());
                    let _ = tx.send(Incoming::Paste(result));
                    wake.wake();
                });
            }
            PromptDone::Transfer { paths, copy, back } => {
                let destination = run
                    .answers
                    .first()
                    .map(|answer| answer.trim().to_owned())
                    .unwrap_or_default();
                let dest = PathBuf::from(&destination);
                if destination.is_empty() || !dest.is_dir() {
                    self.status
                        .set(Some("Destination folder does not exist.".to_owned()));
                    self.focus_field();
                    return;
                }
                let mut moved = 0_usize;
                let mut failed = None;
                for path in paths.iter() {
                    let result = if *copy {
                        shell::copy_to_folder(path, &dest)
                    } else {
                        shell::move_to_folder(path, &dest)
                    };
                    match result {
                        Ok(_) => moved += 1,
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
                self.prompt.set(None);
                self.spawn_files_index();
                if let Some(e) = failed {
                    self.enter_view(*back);
                    self.report_error(format!(
                        "{} failed: {e}",
                        if *copy { "Copy" } else { "Move" }
                    ));
                    return;
                }
                self.enter_view(*back);
                self.refresh(false);
                self.status.set(Some(format!(
                    "{} {moved} item(s) to {destination}",
                    if *copy { "Copied" } else { "Moved" }
                )));
            }
            PromptDone::EditClip { id } => {
                let text = run.answers.first().cloned().unwrap_or_default();
                if text.trim().is_empty() {
                    self.status.set(Some("Enter some text.".to_owned()));
                    self.focus_field();
                    return;
                }
                let updated = {
                    let mut engine = self.engine.borrow_mut();
                    engine.sources.history.update_text(*id, &text, now_secs())
                };
                self.prompt.set(None);
                if !updated {
                    self.enter_view(View::Clipboard);
                    self.report_error("That clip can't be edited.");
                    return;
                }
                self.save_history();
                self.enter_view(View::Clipboard);
            }
        }
    }

    pub fn prompt_cancel(&self) {
        let Some(run) = self.prompt.with_untracked(Clone::clone) else {
            return;
        };
        let back = match &run.kind {
            PromptDone::Snippet { back, .. } | PromptDone::Transfer { back, .. } => *back,
            PromptDone::EditClip { .. } => View::Clipboard,
        };
        self.prompt.set(None);
        self.prompt_text.set(String::new());
        self.status.set(None);
        self.enter_view(back);
    }

    fn maybe_load_processes(&self, force: bool) {
        if self.processes_loading.get() {
            return;
        }
        if !force
            && self
                .processes_last
                .get()
                .is_some_and(|at| at.elapsed() < PROCESS_REFRESH)
        {
            return;
        }
        self.processes_loading.set(true);
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let entries = process::list()
                .into_iter()
                .map(|process| ProcessEntry {
                    pid: process.pid,
                    name: process.name,
                    title: process.title,
                    memory_mb: process.memory_mb,
                })
                .collect();
            let _ = tx.send(Incoming::Processes(entries));
            wake.wake();
        });
    }

    fn stop_watcher(&self) {
        if let Some(stop) = self.watch_stop.borrow_mut().take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn restart_watcher(&self) {
        self.stop_watcher();
        let roots = self.engine.borrow().sources.config.file_roots.clone();
        let stop = Arc::new(AtomicBool::new(false));
        *self.watch_stop.borrow_mut() = Some(Arc::clone(&stop));
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        files::watch(&roots, stop, move || {
            let _ = tx.send(Incoming::FilesChanged);
            wake.wake();
        });
    }

    fn queue_sync_config(&self, config: &Config) {
        let Some(folder) = config.sync.folder.clone() else {
            return;
        };
        let config = config.clone();
        let _ = std::thread::Builder::new()
            .name("snap-sync-config".into())
            .spawn(move || {
                let _ = push_sync_config(&folder, &config);
            });
    }

    fn maybe_pull_sync(&self) {
        if self.sync_checking.replace(true) {
            return;
        }
        let (folder, clipboard) = {
            let engine = self.engine.borrow();
            (
                engine.sources.config.sync.folder.clone(),
                engine.sources.config.sync.clipboard,
            )
        };
        let Some(folder) = folder else {
            self.sync_checking.set(false);
            return;
        };
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let pulled = pull_sync_snapshot(&folder, &paths, clipboard).map(Box::new);
            let _ = tx.send(Incoming::SyncPulled(pulled));
            wake.wake();
        });
    }

    fn apply_sync_pulled(&self, pulled: SyncPulled) {
        if let Some(config) = pulled.config {
            let old_hotkey = self.config().hotkey;
            let old_login = self.config().launch_at_login;
            if let Err(e) = self.apply_config(config, old_hotkey, old_login) {
                self.report_error(format!("Sync: {e}"));
            }
        }
        if let Some(history) = pulled.history {
            self.engine.borrow_mut().sources.history = history;
            self.save_history();
            let files: Vec<String> = self
                .engine
                .borrow()
                .sources
                .history
                .images()
                .filter_map(|clip| clip.image().map(|image| image.file.clone()))
                .collect();
            let sync_clips = pulled.folder.join("clips");
            let local_clips = self.paths.clips.clone();
            if !files.is_empty() {
                std::thread::spawn(move || {
                    let _ = std::fs::create_dir_all(&local_clips);
                    for file in files {
                        let dest = local_clips.join(&file);
                        if dest.exists() {
                            continue;
                        }
                        let source = sync_clips.join(&file);
                        if !source.exists() {
                            continue;
                        }
                        let temp = dest.with_extension(format!("tmp-{}", std::process::id()));
                        if std::fs::copy(&source, &temp).is_ok() {
                            if std::fs::rename(&temp, &dest).is_err() {
                                let _ = std::fs::remove_file(&temp);
                            }
                        } else {
                            let _ = std::fs::remove_file(&temp);
                        }
                    }
                });
            }
        }
        if let Some(frecency) = pulled.frecency {
            self.engine.borrow_mut().sources.frecency = frecency;
            let snapshot = self.engine.borrow().sources.frecency.clone();
            if let Err(e) = self.saver.save(Snapshot::Frecency(snapshot)) {
                self.report_error(format!("Save frecency: {e}"));
            }
        }
        if matches!(self.current_view(), View::Clipboard | View::Root) {
            self.refresh(false);
        }
    }

    pub fn plugins_folder(&self) -> PathBuf {
        if let Err(e) = std::fs::create_dir_all(&self.paths.plugins) {
            self.report_error(format!("Plugins folder: {e}"));
        }
        self.paths.plugins.clone()
    }

    pub fn export_backup(&self) -> Result<String, String> {
        let Some(path) = shell::pick_save_file(
            "Export SnapLauncher Backup",
            "SnapLauncher backup\0*.json",
            "json",
        ) else {
            return Err("Nothing was exported.".to_owned());
        };
        let backup = {
            let engine = self.engine.borrow();
            Backup {
                config: engine.sources.config.clone(),
                clipboard: engine.sources.history.clone(),
                frecency: engine.sources.frecency.clone(),
            }
        };
        storage::save(&path, &backup).map_err(|e| format!("Couldn't save that backup: {e}"))?;
        Ok(path.display().to_string())
    }

    pub fn import_backup(&self) -> Result<String, String> {
        let Some(path) =
            shell::pick_open_file("Import SnapLauncher Backup", "SnapLauncher backup\0*.json")
        else {
            return Err("Nothing was imported.".to_owned());
        };
        let backup: Backup = match storage::load(&path) {
            Ok(Some(backup)) => backup,
            Ok(None) => {
                return Err(format!(
                    "Couldn't read that backup: {} is empty",
                    path.display()
                ));
            }
            Err(e) => return Err(format!("Couldn't read that backup: {e}")),
        };
        let old_hotkey = self.config().hotkey;
        let old_login = self.config().launch_at_login;
        self.apply_config(backup.config, old_hotkey, old_login)?;
        {
            let mut engine = self.engine.borrow_mut();
            engine.sources.history = backup.clipboard;
            engine.sources.frecency = backup.frecency;
        }
        self.engine.borrow_mut().rebuild();
        self.save_history();
        let frecency = self.engine.borrow().sources.frecency.clone();
        if let Err(e) = self.saver.save(Snapshot::Frecency(frecency)) {
            self.report_error(format!("Save frecency: {e}"));
        }
        self.spawn_files_index();
        self.refresh(false);
        Ok(format!("Settings restored from {}.", path.display()))
    }

    pub fn reset_settings(&self) -> Result<String, String> {
        let old_hotkey = self.config().hotkey;
        let old_login = self.config().launch_at_login;
        self.apply_config(Config::default(), old_hotkey, old_login)?;
        Ok("Settings reset to defaults.".to_owned())
    }

    pub fn sync_now(&self) -> Result<String, String> {
        let (folder, clipboard) = {
            let engine = self.engine.borrow();
            (
                engine.sources.config.sync.folder.clone(),
                engine.sources.config.sync.clipboard,
            )
        };
        let Some(folder) = folder else {
            return Err("No sync folder is set.".to_owned());
        };
        if let Some(pulled) = pull_sync_snapshot(&folder, &self.paths, clipboard) {
            self.apply_sync_pulled(pulled);
        }
        let config = self.config();
        std::fs::create_dir_all(&folder).map_err(|e| format!("Sync failed: {e}"))?;
        push_sync_config(&folder, &config).map_err(|e| format!("Sync failed: {e}"))?;
        let (history, frecency) = {
            let engine = self.engine.borrow();
            (
                engine.sources.history.clone(),
                engine.sources.frecency.clone(),
            )
        };
        push_sync_frecency(&folder, &frecency).map_err(|e| format!("Sync failed: {e}"))?;
        if config.sync.clipboard {
            push_sync_history(&folder, &self.paths.clips, true, &history)
                .map_err(|e| format!("Sync failed: {e}"))?;
        }
        Ok("Synced.".to_owned())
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
        let Some(conversion) = currency::parse(&query) else {
            return;
        };
        let now = now_secs();
        if let Some(date) = conversion.date.clone() {
            let (enabled, present) = {
                let engine = self.engine.borrow();
                (
                    engine.sources.config.online.currency,
                    engine.sources.historical_rates.contains_key(&date),
                )
            };
            if !enabled || present || self.historical_fetching.borrow().is_some() {
                return;
            }
            if self
                .historical_last_failure
                .get()
                .is_some_and(|at| !elapsed_at_least(now, at, RATES_RETRY))
            {
                return;
            }
            *self.historical_fetching.borrow_mut() = Some(date.clone());
            let tx = self.tx.clone();
            let wake = self.wake.clone();
            let agent = format!("SnapLauncher/{}", env!("CARGO_PKG_VERSION"));
            std::thread::spawn(move || {
                let result = (|| {
                    let body = http::get(
                        "api.frankfurter.dev",
                        &format!("/v1/{date}?base=USD"),
                        &agent,
                    )
                    .map_err(|e| e.to_string())?;
                    Rates::parse(&body, now_secs()).ok_or_else(|| "unexpected response".to_owned())
                })();
                let _ = tx.send(Incoming::HistoricalRates { date, result });
                wake.wake();
            });
            return;
        }
        let (enabled, fetched_at, crypto_missing) = {
            let engine = self.engine.borrow();
            let rates = engine.sources.rates.as_ref();
            let has_crypto = currency::CRYPTO_IDS
                .iter()
                .any(|(code, _)| *code == conversion.from || *code == conversion.to);
            let crypto_missing = has_crypto
                && rates.is_none_or(|rates| {
                    !rates.rates.contains_key(&conversion.from)
                        || !rates.rates.contains_key(&conversion.to)
                });
            (
                engine.sources.config.online.currency,
                rates.map(|rates| rates.fetched_at),
                crypto_missing,
            )
        };
        let due = rates_fetch_due(
            enabled,
            true,
            now,
            fetched_at,
            self.rates_last_failure.get(),
            self.rates_fetching.get(),
            crypto_missing,
        );
        if !due {
            return;
        }
        self.rates_fetching.set(true);
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let rates_file = self.paths.rates.clone();
        let agent = format!("SnapLauncher/{}", env!("CARGO_PKG_VERSION"));
        std::thread::spawn(move || {
            let result = (|| {
                let body = http::get("api.frankfurter.dev", "/v1/latest?base=USD", &agent)
                    .map_err(|e| e.to_string())?;
                let mut rates = Rates::parse(&body, now_secs())
                    .ok_or_else(|| "unexpected response".to_owned())?;
                let ids = currency::CRYPTO_IDS
                    .iter()
                    .map(|(_, id)| *id)
                    .collect::<Vec<_>>()
                    .join(",");
                let coin_path = format!("/api/v3/simple/price?ids={ids}&vs_currencies=usd");
                if let Ok(body) = http::get("api.coingecko.com", &coin_path, &agent) {
                    rates.merge_crypto(&body, now_secs());
                }
                // Without the cache, they still serve until the app closes.
                let _ = storage::save(&rates_file, &rates);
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
            Some(release) => crate::i18n::t_args(
                "{version} is available.",
                &[("version", &version_text(release.version))],
            ),
            None => crate::i18n::t_args(
                "You have {version}. Asks GitHub once a day.",
                &[("version", env!("CARGO_PKG_VERSION"))],
            ),
        }
    }

    fn spawn_files_index(&self) {
        self.files_indexing.set(true);
        let current = self.files_generation.clone();
        let generation = current.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let (roots, excludes) = {
            let engine = self.engine.borrow();
            (
                engine.sources.config.file_roots.clone(),
                engine.sources.config.file_excludes.clone(),
            )
        };
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let Some(files) = files::index_filtered(&roots, &excludes, FILE_INDEX_LIMIT, || {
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
        let scripts_changed = old_config.custom_scripts != config.custom_scripts
            || old_config.disabled_plugins != config.disabled_plugins;
        let new_scripts = if scripts_changed {
            discover_scripts(&self.paths, &config)
        } else {
            Vec::new()
        };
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
                            self.hotkey_ok.set(false);
                            return Err(Self::shortcut_error(&entry.hotkey, &error));
                        }
                    }
                }
                Err(error) => {
                    self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
                    self.hotkey_ok.set(false);
                    return Err(format!("Shortcuts failed: {error}"));
                }
            }
        }
        if login_changed && let Err(e) = shell::set_launch_at_login(config.launch_at_login) {
            self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
            return Err(format!("Windows refused to change its startup apps: {e}"));
        }
        let old_options = clipboard_options(&old_config.clipboard);
        let new_options = clipboard_options(&config.clipboard);
        let capture_changed = old_options != new_options;
        if capture_changed && let Err(e) = self.apply_clipboard_options(new_options) {
            self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
            if login_changed {
                let _ = shell::set_launch_at_login(old_login);
            }
            return Err(format!("Couldn't change clipboard history: {e}"));
        }
        if let Err(e) = storage::save(&self.paths.config, &config) {
            if capture_changed {
                let _ = self.apply_clipboard_options(old_options);
            }
            self.restore_hotkeys(hotkey_changed, &old_hotkey, &old_items);
            if login_changed {
                let _ = shell::set_launch_at_login(old_login);
            }
            return Err(format!("Couldn't save your settings: {e}"));
        }
        let appearance = config.appearance.clone();
        self.appearance.set(appearance.clone());
        theme::set_text_scale(appearance.font_scale);
        apply_font_family(&appearance.font);
        self.queue_sync_config(&config);
        let sync_folder_changed = old_config.sync.folder != config.sync.folder;
        let sync_enabled = config.sync.folder.is_some();
        let mut engine = self.engine.borrow_mut();
        let old = &engine.sources.config;
        let links_changed = old.quicklinks != config.quicklinks;
        let roots_changed = old.file_roots != config.file_roots;
        let excludes_changed = old.file_excludes != config.file_excludes;
        let pinned_changed = old.pinned != config.pinned;
        let online_changed = old.online != config.online;
        let updates_was_on = old.online.updates;
        let refresh = match self.current_view() {
            View::Root => {
                links_changed
                    || online_changed
                    || pinned_changed
                    || old.aliases != config.aliases
                    || old.web_searches != config.web_searches
                    || scripts_changed
            }
            View::Files => pinned_changed,
            View::Snippets => old.snippets != config.snippets || pinned_changed,
            _ => false,
        };
        if scripts_changed {
            engine.sources.scripts = new_scripts;
        }
        engine.sources.config = config;
        let updates_on = engine.sources.config.online.updates;
        if links_changed || scripts_changed {
            engine.rebuild();
        }
        drop(engine);
        if refresh {
            self.refresh(false);
        }
        if updates_on && !updates_was_on {
            self.maybe_check_updates();
        }
        if roots_changed || excludes_changed {
            self.spawn_files_index();
        }
        if roots_changed || excludes_changed {
            self.restart_watcher();
        }
        if sync_folder_changed && sync_enabled {
            self.maybe_pull_sync();
        }
        Ok(())
    }

    /// Shows `appearance` at once, and saves it when no other follows soon:
    /// a slider being dragged makes many.
    pub fn change_appearance(&self, appearance: Appearance) {
        self.appearance.set(appearance.clone());
        theme::set_text_scale(appearance.font_scale);
        apply_font_family(&appearance.font);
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

    fn apply_clipboard_options(&self, options: ClipboardOptions) -> Result<(), String> {
        let host = self.host.borrow();
        let Some(host) = host.as_ref() else {
            return Err(HOST_MISSING.to_owned());
        };
        host.set_clipboard(options).map_err(|e| e.to_string())
    }

    fn use_hotkey(&self, hotkey: &str) -> Result<(), String> {
        let result = {
            let host = self.host.borrow();
            let Some(host) = host.as_ref() else {
                self.hotkey_ok.set(false);
                return Err(HOST_MISSING.to_owned());
            };
            host.set_hotkey(hotkey)
                .map_err(|e| Self::shortcut_error(hotkey, &e))
        };
        self.hotkey_ok.set(result.is_ok());
        result
    }

    /// Records whether shortcut registration last succeeded.
    pub fn set_hotkey_ok(&self, ok: bool) {
        self.hotkey_ok.set(ok);
    }

    /// Whether registering the main or an item shortcut failed.
    pub fn hotkey_failed(&self) -> bool {
        !self.hotkey_ok.get()
    }

    /// Tries to register the main and item shortcuts again after a failure.
    pub fn retry_hotkey(&self) -> Result<(), String> {
        let config = self.config();
        let main = self.use_hotkey(&config.hotkey);
        if main.is_err() {
            self.hotkey_ok.set(false);
        }
        let items = self.register_item_hotkeys(&config.hotkeys);
        if main.is_ok() && items.is_ok() {
            self.hotkey_ok.set(true);
        }
        match (main, items) {
            (Err(e), _) => Err(e),
            (Ok(()), Err(e)) => Err(e),
            (Ok(()), Ok(())) => Ok(()),
        }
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
        let Some(host) = host.as_ref() else {
            self.hotkey_ok.set(false);
            return Err(HOST_MISSING.to_owned());
        };
        let results = match host.set_item_hotkeys(&hotkeys) {
            Ok(results) => results,
            Err(e) => {
                self.hotkey_ok.set(false);
                return Err(format!("Shortcuts failed: {e}"));
            }
        };
        for (entry, result) in entries.iter().zip(results) {
            if let Err(error) = result {
                self.hotkey_ok.set(false);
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
        let items = self.register_item_hotkeys(&config.hotkeys);
        if main.is_ok() && items.is_ok() {
            self.hotkey_ok.set(true);
        }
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
        for dir in [&self.paths.scripts, &self.paths.plugins] {
            if let Err(e) = std::fs::create_dir_all(dir) {
                errors.push(format!("{}: {e}", dir.display()));
            }
        }
        let scripts = discover_scripts(&self.paths, &config);
        let old_config = self.engine.borrow().sources.config.clone();
        let mut hotkey_ok = true;
        match self.apply_clipboard_options(clipboard_options(&config.clipboard)) {
            Ok(()) => {}
            Err(e) if e == HOST_MISSING => {}
            Err(e) => errors.push(format!("Clipboard history: {e}")),
        }
        if let Some(host) = self.host.borrow().as_ref() {
            if let Err(e) = host.set_hotkey(&config.hotkey) {
                hotkey_ok = false;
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
                            hotkey_ok = false;
                            errors.push(format!("Shortcut {:?}: {e}", entry.hotkey));
                        }
                    }
                }
                Err(e) => {
                    hotkey_ok = false;
                    errors.push(format!("Shortcuts: {e}"));
                }
            }
        } else {
            hotkey_ok = false;
            errors.push("Background host is not running".into());
        }
        self.hotkey_ok.set(hotkey_ok);
        if let Err(e) = shell::set_launch_at_login(config.launch_at_login) {
            errors.push(format!("Launch at login: {e}"));
        }
        let appearance = config.appearance.clone();
        theme::set_text_scale(appearance.font_scale);
        apply_font_family(&appearance.font);
        {
            let mut engine = self.engine.borrow_mut();
            let rebuild = engine.sources.config.quicklinks != config.quicklinks
                || engine.sources.config.aliases != config.aliases
                || engine.sources.config.web_searches != config.web_searches
                || engine.sources.scripts != scripts;
            engine.sources.config = config;
            engine.sources.scripts = scripts;
            if rebuild {
                engine.rebuild();
            }
        }
        self.appearance.set(appearance);
        if matches!(
            self.current_view(),
            View::Root | View::Snippets | View::Files
        ) {
            self.refresh(false);
        }
        self.restart_watcher();
        self.spawn_files_index();
        if old_config.sync.folder != self.config().sync.folder
            && self.config().sync.folder.is_some()
        {
            self.maybe_pull_sync();
        }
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

impl Drop for App {
    fn drop(&mut self) {
        if let Some(stop) = self.watch_stop.borrow_mut().take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(job) = self.script_job.borrow_mut().take() {
            job.kill();
        }
    }
}

fn position_in_work(size: (u32, u32), work: (i32, i32, i32, i32)) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    let width = i64::from((right - left).max(0));
    let height = i64::from((bottom - top).max(0));
    let window_width = i64::from(size.0.min(i32::MAX as u32));
    let x = i64::from(left) + (width - window_width) / 2;
    let y = i64::from(top) + height / 5;
    (x as i32, y as i32)
}

enum PromptStepOutcome {
    Next(PromptState),
    Done(PromptState),
}

/// Applies one answer to the current prompt step, refusing a blank required one.
fn accept_prompt_step(mut state: PromptState, raw: &str) -> Result<PromptStepOutcome, String> {
    let Some(step) = state.steps.get(state.step) else {
        return Err("Nothing to answer.".to_owned());
    };
    let multiline = step.multiline;
    let value = if multiline {
        raw.to_owned()
    } else {
        raw.trim().to_owned()
    };
    if value.trim().is_empty() && !(step.optional && !multiline) {
        return Err(if multiline {
            "Enter some text.".to_owned()
        } else {
            format!("{}: enter a value", step.placeholder)
        });
    }
    state.answers.push(value);
    if state.step + 1 < state.steps.len() {
        state.step += 1;
        Ok(PromptStepOutcome::Next(state))
    } else {
        Ok(PromptStepOutcome::Done(state))
    }
}

/// Updates the font family for non-file family names; custom font files load at startup.
fn apply_font_family(font: &Option<String>) {
    match font {
        None => theme::set_font_family(None),
        Some(name) if !Path::new(name).is_file() => theme::set_font_family(Some(name.clone())),
        Some(_) => {}
    }
}

fn script_options(script: &Script, values: Vec<String>) -> ScriptOptions {
    ScriptOptions {
        arguments: values,
        working_dir: script.working_dir.clone(),
        environment: script.environment.clone(),
    }
}

/// Appends a chunk of streaming output, stopping at the cap with a marker.
fn append_script_chunk(text: &mut String, bytes: &[u8]) {
    if text.ends_with(SCRIPT_OUTPUT_MARKER) {
        return;
    }
    if text.len() >= SCRIPT_OUTPUT_CAP {
        text.push('\n');
        text.push_str(SCRIPT_OUTPUT_MARKER);
        return;
    }
    let chunk = String::from_utf8_lossy(bytes);
    let remaining = SCRIPT_OUTPUT_CAP - text.len();
    if chunk.len() <= remaining {
        text.push_str(&chunk);
    } else {
        let mut end = remaining;
        while end > 0 && !chunk.is_char_boundary(end) {
            end -= 1;
        }
        text.push_str(&chunk[..end]);
        text.push('\n');
        text.push_str(SCRIPT_OUTPUT_MARKER);
    }
}

fn push_sync_config(folder: &Path, config: &Config) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    storage::save(&folder.join("config.json"), config)
}

fn push_sync_frecency(folder: &Path, frecency: &Frecency) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    storage::save(&folder.join("frecency.json"), frecency)
}

fn push_sync_history(
    folder: &Path,
    clips_dir: &Path,
    clipboard: bool,
    history: &History,
) -> io::Result<()> {
    if !clipboard {
        return Ok(());
    }
    std::fs::create_dir_all(folder)?;
    storage::save(&folder.join("clipboard.json"), history)?;
    let sync_clips = folder.join("clips");
    for clip in history.images() {
        let Some(image) = clip.image() else {
            continue;
        };
        let dest = sync_clips.join(&image.file);
        if dest.exists() {
            continue;
        }
        let source = clips_dir.join(&image.file);
        if !source.exists() {
            continue;
        }
        std::fs::create_dir_all(&sync_clips)?;
        let temp = dest.with_extension(format!("tmp-{}", std::process::id()));
        if std::fs::copy(&source, &temp).is_ok() {
            if let Err(e) = std::fs::rename(&temp, &dest) {
                let _ = std::fs::remove_file(&temp);
                return Err(e);
            }
        } else {
            let _ = std::fs::remove_file(&temp);
            return Err(io::Error::other("could not copy clipboard image"));
        }
    }
    Ok(())
}

fn pull_sync_snapshot(folder: &Path, paths: &Paths, clipboard: bool) -> Option<SyncPulled> {
    let newer = |remote: &Path, local: &Path| -> bool {
        let Ok(remote_time) = std::fs::metadata(remote).and_then(|meta| meta.modified()) else {
            return false;
        };
        match std::fs::metadata(local).and_then(|meta| meta.modified()) {
            Ok(local_time) => remote_time
                .duration_since(local_time)
                .is_ok_and(|elapsed| elapsed >= SYNC_PULL_MARGIN),
            Err(_) => true,
        }
    };
    let mut pulled = SyncPulled {
        config: None,
        history: None,
        frecency: None,
        folder: folder.to_path_buf(),
    };
    let mut any = false;
    let config_path = folder.join("config.json");
    if newer(&config_path, &paths.config)
        && let Ok(Some(config)) = storage::load::<Config>(&config_path)
    {
        pulled.config = Some(config);
        any = true;
    }
    let frecency_path = folder.join("frecency.json");
    if newer(&frecency_path, &paths.frecency)
        && let Ok(Some(frecency)) = storage::load::<Frecency>(&frecency_path)
    {
        pulled.frecency = Some(frecency);
        any = true;
    }
    if clipboard {
        let clipboard_path = folder.join("clipboard.json");
        if newer(&clipboard_path, &paths.clipboard)
            && let Ok(Some(history)) = storage::load::<History>(&clipboard_path)
        {
            pulled.history = Some(history);
            any = true;
        }
    }
    any.then_some(pulled)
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
        View::Prompt => "Prompt",
        View::Processes => "Processes",
        View::CalcHistory => "Calculator History",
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
    crypto_missing: bool,
) -> bool {
    if !enabled || !has_conversion || in_flight {
        return false;
    }
    let stale =
        crypto_missing || fetched_at.is_none_or(|at| elapsed_at_least(now, at, RATES_INTERVAL));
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
        assert!(!rates_fetch_due(true, false, now, None, None, false, false));
        assert!(!rates_fetch_due(false, true, now, None, None, false, false));
        assert!(rates_fetch_due(true, true, now, None, None, false, false));
        assert!(!rates_fetch_due(
            true,
            true,
            now,
            Some(now - RATES_INTERVAL + 1),
            None,
            false,
            false
        ));
        assert!(rates_fetch_due(
            true,
            true,
            now,
            Some(now - RATES_INTERVAL),
            None,
            false,
            false
        ));
        assert!(!rates_fetch_due(
            true,
            true,
            now,
            Some(now - RATES_INTERVAL),
            Some(now - RATES_RETRY + 1),
            false,
            false
        ));
        assert!(rates_fetch_due(
            true,
            true,
            now,
            Some(now - RATES_INTERVAL),
            Some(now - RATES_RETRY),
            false,
            false
        ));
        assert!(!rates_fetch_due(true, true, now, None, None, true, false));
        assert!(rates_fetch_due(
            true,
            true,
            now,
            Some(now + 5_000),
            None,
            false,
            false
        ));
        // A crypto conversion without its code fetches even when fiat rates are fresh.
        assert!(rates_fetch_due(
            true,
            true,
            now,
            Some(now - 1),
            None,
            false,
            true
        ));
    }

    #[test]
    fn prompt_steps_require_values_and_keep_multiline_text_untrimmed() {
        let snippet = PromptState {
            title: "Snippet".to_owned(),
            hint: String::new(),
            steps: vec![
                PromptStep {
                    placeholder: "Name".to_owned(),
                    optional: false,
                    multiline: false,
                    initial: String::new(),
                },
                PromptStep {
                    placeholder: "Note".to_owned(),
                    optional: true,
                    multiline: false,
                    initial: String::new(),
                },
            ],
            answers: Vec::new(),
            step: 0,
            kind: PromptDone::Snippet {
                text: Arc::from("Hi {prompt:Name} {prompt:Note?}"),
                back: View::Snippets,
            },
        };
        assert_eq!(
            accept_prompt_step(snippet.clone(), "  ").err(),
            Some("Name: enter a value".to_owned())
        );
        let Ok(PromptStepOutcome::Next(next)) = accept_prompt_step(snippet, " Ada ") else {
            panic!("first answer should advance");
        };
        assert_eq!(next.answers, vec!["Ada".to_owned()]);
        assert_eq!(next.step, 1);
        let Ok(PromptStepOutcome::Done(done)) = accept_prompt_step(next, "   ") else {
            panic!("optional blank should finish");
        };
        assert_eq!(done.answers, vec!["Ada".to_owned(), String::new()]);

        let edit = PromptState {
            title: "Edit Clip".to_owned(),
            hint: String::new(),
            steps: vec![PromptStep {
                placeholder: "Text".to_owned(),
                optional: false,
                multiline: true,
                initial: "old".to_owned(),
            }],
            answers: Vec::new(),
            step: 0,
            kind: PromptDone::EditClip { id: 7 },
        };
        assert_eq!(
            accept_prompt_step(edit.clone(), "   ").err(),
            Some("Enter some text.".to_owned())
        );
        let Ok(PromptStepOutcome::Done(done)) = accept_prompt_step(edit, "  first\nsecond  ")
        else {
            panic!("multiline answer should finish");
        };
        assert_eq!(done.answers, vec!["  first\nsecond  ".to_owned()]);
    }

    #[test]
    fn script_output_stops_at_the_cap_with_a_marker() {
        let mut text = String::new();
        for _ in 0..200 {
            append_script_chunk(&mut text, &[b'x'; 16 * 1024]);
        }
        assert!(text.ends_with(SCRIPT_OUTPUT_MARKER));
        assert!(text.len() <= SCRIPT_OUTPUT_CAP + SCRIPT_OUTPUT_MARKER.len() + 2);
        let len = text.len();
        append_script_chunk(&mut text, b"more");
        assert_eq!(text.len(), len);
    }

    #[test]
    fn backup_round_trip_keeps_config_clipboard_and_frecency() {
        let mut history = History::default();
        history.push("kept", 50, 10);
        let mut frecency = Frecency::default();
        frecency.record("app:kept", 60);
        let config = Config {
            hotkey: "Ctrl+Shift+Space".to_owned(),
            pinned: vec!["cmd:view.files".to_owned()],
            ..Config::default()
        };
        let backup = Backup {
            config,
            clipboard: history,
            frecency,
        };
        let path = std::env::temp_dir().join(format!(
            "snaplauncher-backup-test-{}.json",
            std::process::id()
        ));
        storage::save(&path, &backup).expect("backup saves");
        let loaded: Backup = storage::load(&path)
            .expect("backup loads")
            .expect("backup exists");
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.config.hotkey, "Ctrl+Shift+Space");
        assert_eq!(loaded.config.pinned, vec!["cmd:view.files".to_owned()]);
        assert_eq!(
            loaded
                .clipboard
                .iter()
                .next()
                .map(|clip| clip.text().to_string()),
            Some("kept".to_owned())
        );
        assert!(loaded.frecency.score("app:kept", 60) > 0.0);
    }

    #[test]
    fn work_area_position_centres_horizontally_and_a_fifth_down() {
        assert_eq!(
            position_in_work((400, 200), (100, 50, 1300, 850)),
            (500, 210)
        );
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
