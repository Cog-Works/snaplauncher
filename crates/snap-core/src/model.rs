//! What every slice shares: rows, their actions, and what an action does.
use std::{path::PathBuf, sync::Arc};

/// One row of results. `actions[0]` runs on Enter; the rest are in the Ctrl+K panel.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Stable across restarts: frecency is keyed by it ("app:…", "cmd:…", "file:…").
    pub id: String,
    /// Primary result label.
    pub title: String,
    /// Context for the selected result, such as its path.
    pub subtitle: String,
    /// Right-aligned label: "Application", "Command", "Quicklink"…
    pub kind: &'static str,
    /// Leading image or built-in symbol.
    pub icon: Icon,
    /// Extra text matched below the title's rank.
    pub keywords: Vec<String>,
    /// Menu order, with the primary action first.
    pub actions: Vec<Action>,
}

/// Source for the image displayed beside a result.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    /// The shell's icon for a path or a `shell:AppsFolder\…` name.
    Shell(Arc<str>),
    /// Symbol rendered without a Windows shell lookup.
    Glyph(Glyph),
    /// A short text glyph rendered as itself, such as an emoji.
    Text(Arc<str>),
}

/// Built-in symbols for results and commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    /// Inline calculation.
    Calculator,
    /// Clipboard history.
    Clipboard,
    /// Generic command.
    Command,
    /// Emoji and symbol picker.
    Emoji,
    /// File without a shell icon.
    File,
    /// Directory or reveal action.
    Folder,
    /// Web search or URL.
    Globe,
    /// Image file.
    Image,
    /// Local quicklink.
    Link,
    /// Lock the session.
    Lock,
    /// Power or session command.
    Power,
    /// Running process.
    Process,
    /// Recent calculator answer or history entry.
    History,
    /// Exit the launcher.
    Quit,
    /// Search field or command.
    Search,
    /// Preferences.
    Settings,
    /// Saved text template.
    Snippet,
    /// Script command.
    Terminal,
    /// Recycle Bin or deletion.
    Trash,
    /// Audio control.
    Volume,
    /// Window switching or placement.
    Window,
}

/// A named operation offered by a result.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    /// Searchable label in the actions menu.
    pub title: &'static str,
    /// Operation to dispatch when chosen.
    pub effect: Effect,
}

/// Everything an action can do. The app crate's dispatcher is the only consumer.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Path, `shell:AppsFolder\…`, with the shell's default verb.
    Open(Arc<str>),
    /// Request elevation for an executable or shortcut.
    OpenAsAdmin(Arc<str>),
    /// Select the path in Explorer.
    Reveal(PathBuf),
    /// Open a URL with its registered handler.
    OpenUrl(String),
    /// Replace the clipboard with plain text.
    Copy(Arc<str>),
    /// Copy a saved clipboard image file into the clipboard.
    CopyImage(Arc<str>),
    /// Copy, hide, then Ctrl+V into the window that was in front.
    Paste(Arc<str>),
    /// Copy a saved clipboard image file, hide, then Ctrl+V into the window that was in front.
    PasteImage(Arc<str>),
    /// Launch a discovered script without waiting for completion.
    RunScript(PathBuf),
    /// Invoke a Windows command.
    System(SystemCommand),
    /// Bring the given native window to the foreground.
    FocusWindow(isize),
    /// Ask the given native window to close.
    CloseWindow(isize),
    /// Terminate the process that owns the given native window.
    EndTask(isize),
    /// Terminate a process by its process ID.
    EndProcess(u32),
    /// Move a path to the Recycle Bin.
    RecyclePath(PathBuf),
    /// Open the "Open with" chooser for a path.
    OpenWith(PathBuf),
    /// Copy saved files back to the clipboard, then paste them.
    PasteFiles(Arc<[PathBuf]>),
    /// Move the paths to a folder the user chooses.
    MovePathsTo(Arc<[PathBuf]>),
    /// Copy the paths to a folder the user chooses.
    CopyPathsTo(Arc<[PathBuf]>),
    /// Copy the paths to the clipboard as files.
    CopyPaths(Arc<[PathBuf]>),
    /// Compress the paths into an archive.
    CompressPaths(Arc<[PathBuf]>),
    /// Minimize the given native window.
    MinimizeWindow(isize),
    /// Toggle always-on-top for the given native window.
    ToggleAlwaysOnTop(isize),
    /// Toggle full-screen for the given native window.
    ToggleFullScreen(isize),
    /// Move the given native window to a display by index.
    MoveWindowToDisplay(isize, usize),
    /// Edit a clipboard history entry's text.
    EditClip(u64),
    /// Restore the most recently deleted clipboard entries.
    RestoreClips,
    /// Pin or unpin a launcher item by its stable ID.
    TogglePinned {
        /// The item's stable ID.
        id: Arc<str>,
        /// The item's display title.
        title: Arc<str>,
    },
    /// Download and install a launcher update.
    InstallUpdate {
        /// Release page or download URL.
        url: String,
        /// Optional expected SHA-256 digest.
        digest: Option<String>,
    },
    /// Write a backup of settings and history.
    ExportBackup,
    /// Restore settings and history from a backup.
    ImportBackup,
    /// Reset all settings to their defaults.
    ResetSettings,
    /// Open the plugins folder in Explorer.
    OpenPluginsFolder,
    /// Synchronize settings and history now.
    SyncNow,
    /// Places the window that was in front before the launcher.
    Place(Placement),
    /// Goes to another view, keeping the launcher open.
    Push(View),
    /// Remove a history entry by ID, even if pinned.
    DeleteClip(u64),
    /// Toggle a history entry's protection from automatic removal.
    TogglePinClip(u64),
    /// Remove only unpinned entries.
    ClearClips,
    /// Show the launcher's settings window.
    OpenSettings,
    /// Opens the settings window to record a shortcut for one item.
    SetHotkey {
        /// The item's stable ID.
        id: Arc<str>,
        /// The item's display title.
        title: Arc<str>,
    },
    /// Opens config.json in the default editor.
    EditConfig,
    /// Reload configuration, scripts and search sources.
    Reload,
    /// Start a countdown timer or reminder.
    StartTimer {
        /// Seconds until the timer fires.
        seconds: u64,
        /// Label shown in the notification.
        label: String,
        /// Whether to announce it as a reminder.
        reminder: bool,
    },
    /// Cancel an active timer.
    CancelTimer(u64),
    /// Add a quick note by opening a text prompt.
    AddNote,
    /// Delete a quick note.
    DeleteNote(u64),
    /// Capture the screen or a window to the clipboard.
    Screenshot(ScreenshotKind),
    /// Run OCR on the clipboard image and copy the text.
    OcrClipboard,
    /// Open the clipboard image in Paint for annotation.
    AnnotateClipboard,
    /// Open the live color picker view.
    PickColor,
    /// Generate and copy a random password.
    GeneratePassword(usize),
    /// Save the current window layout under a chosen name.
    SaveWindowLayout,
    /// Restore a saved window layout.
    RestoreWindowLayout(String),
    /// Delete a saved window layout.
    DeleteWindowLayout(String),
    /// Run a configured command-chain macro.
    RunMacro(String),
    /// Install a plugin from a URL.
    InstallPlugin,
    /// Update installed plugins from their update URLs.
    UpdatePlugins,
    /// Restore the previous launcher executable saved before an update.
    Rollback,
    /// Connect to a stored Wi-Fi profile by name.
    ConnectWifi(String),
    /// Stop the background host and exit.
    Quit,
}

/// Screenshot targets offered by the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenshotKind {
    /// Let the user drag a screen region.
    Region,
    /// Capture the foreground window.
    Window,
    /// Capture the primary screen.
    FullScreen,
}

/// Scope in which the engine interprets a query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum View {
    /// Combined launcher search.
    #[default]
    Root,
    /// Saved clipboard text, pinned entries first.
    Clipboard,
    /// Indexed files and folders.
    Files,
    /// Open application windows.
    Windows,
    /// Configured text templates.
    Snippets,
    /// Emoji and typographic symbols.
    Emoji,
    /// A script's arguments, progress or output.
    Script,
    /// A snippet's prompts before it is pasted.
    Prompt,
    /// Running processes.
    Processes,
    /// Recent calculator answers.
    CalcHistory,
    /// Active countdown timers and reminders.
    Timers,
    /// Quick notes.
    Notes,
    /// Live color picker.
    ColorPicker,
}

/// System operations supported by the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemCommand {
    /// Lock the workstation.
    Lock,
    /// Suspend the computer.
    Sleep,
    /// Restart Windows.
    Restart,
    /// Power off the computer.
    ShutDown,
    /// End the current user session.
    SignOut,
    /// Ask Windows to empty the Recycle Bin.
    EmptyRecycleBin,
    /// Increase output volume.
    VolumeUp,
    /// Decrease output volume.
    VolumeDown,
    /// Toggle audio output mute.
    ToggleMute,
    /// Turn the display off.
    DisplayOff,
    /// Increase display brightness.
    BrightnessUp,
    /// Decrease display brightness.
    BrightnessDown,
    /// Toggle Wi-Fi.
    ToggleWifi,
    /// Toggle Bluetooth.
    ToggleBluetooth,
    /// Toggle the night light.
    ToggleNightLight,
    /// Set output volume to a percentage.
    SetVolume(u8),
    /// Toggle the microphone mute state.
    ToggleMicMute,
    /// Play or pause the current media.
    MediaPlayPause,
    /// Skip to the next track.
    MediaNext,
    /// Go to the previous track.
    MediaPrevious,
    /// Stop media playback.
    MediaStop,
    /// Switch to the next audio output device.
    NextAudioOutput,
    /// Set the brightness of the display under the cursor.
    SetBrightness(u8),
    /// Switch Windows power plan.
    PowerMode(PowerMode),
    /// Control virtual desktops.
    Desktop(DesktopAction),
    /// Connect to the next stored Wi-Fi profile.
    NextWifiProfile,
}

/// Windows power plans selectable through the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerMode {
    /// Balanced plan.
    Balanced,
    /// High performance plan.
    HighPerformance,
    /// Battery saver plan.
    PowerSaver,
}

/// Virtual desktop actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopAction {
    /// Show the desktop to the left.
    Left,
    /// Show the desktop to the right.
    Right,
    /// Create a new desktop.
    New,
    /// Close the current desktop.
    Close,
}

/// Window layout relative to the display's usable work area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Left half, full height.
    LeftHalf,
    /// Right half, full height.
    RightHalf,
    /// Upper half, full width.
    TopHalf,
    /// Lower half, full width.
    BottomHalf,
    /// Upper left quarter.
    TopLeft,
    /// Upper right quarter.
    TopRight,
    /// Lower left quarter.
    BottomLeft,
    /// Lower right quarter.
    BottomRight,
    /// Left column of three.
    LeftThird,
    /// Middle column of three.
    CenterThird,
    /// Right column of three.
    RightThird,
    /// Use the native maximized state.
    Maximize,
    /// Center on the current display.
    Center,
    /// Return to the native restored state.
    Restore,
    /// Move to the next monitor.
    NextDisplay,
}

/// A named group of ordered search results.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// Heading shown above this group.
    pub title: String,
    /// Immutable results in display order. Indexed rows can outlive a rebuild.
    pub items: Vec<Arc<Item>>,
}

/// An installed app, as the platform crate finds it.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// Searchable display name.
    pub name: String,
    /// Passed to `Effect::Open` and `Icon::Shell` as it is.
    pub target: String,
    /// The .lnk or .exe on disk; None for packaged (UWP) apps.
    pub path: Option<PathBuf>,
}

/// A top-level window, front to back.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenWindow {
    /// Native handle, valid only while the window exists.
    pub hwnd: isize,
    /// Current caption, or empty if unavailable.
    pub title: String,
    /// Owning executable, also used to match queries.
    pub exe: PathBuf,
}

/// A browser bookmark, history entry or open tab found on this machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserEntry {
    /// Page title, when available.
    pub title: String,
    /// Page URL.
    pub url: String,
    /// Where the entry came from: "Bookmark", "History" or "Open Tab".
    pub source: String,
}

/// A running process, as the processes view shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessEntry {
    /// Process ID.
    pub pid: u32,
    /// Executable name.
    pub name: String,
    /// Main window title, empty when there is none.
    pub title: String,
    /// Resident memory in megabytes.
    pub memory_mb: u64,
}
