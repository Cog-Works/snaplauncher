//! What every slice shares: rows, their actions, and what an action does.
use std::path::PathBuf;

/// One row of results. `actions[0]` runs on Enter; the rest are in the Ctrl+K panel.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Stable across restarts: frecency is keyed by it ("app:…", "cmd:…", "file:…").
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// Right-aligned label: "Application", "Command", "Quicklink"…
    pub kind: &'static str,
    pub icon: Icon,
    /// Extra text matched below the title's rank.
    pub keywords: Vec<String>,
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    /// The shell's icon for a path or a `shell:AppsFolder\…` name.
    Shell(String),
    Glyph(Glyph),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Calculator, Clipboard, Command, File, Folder, Globe, Image, Link, Lock,
    Power, Quit, Search, Settings, Snippet, Terminal, Trash, Volume, Window,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub title: String,
    pub effect: Effect,
}

/// Everything an action can do. The app crate's dispatcher is the only consumer.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Path, `shell:AppsFolder\…`, with the shell's default verb.
    Open(String),
    OpenAsAdmin(String),
    Reveal(PathBuf),
    OpenUrl(String),
    Copy(String),
    /// Copy, hide, then Ctrl+V into the window that was in front.
    Paste(String),
    RunScript(PathBuf),
    System(SystemCommand),
    FocusWindow(isize),
    CloseWindow(isize),
    /// Places the window that was in front before the launcher.
    Place(Placement),
    /// Goes to another view, keeping the launcher open.
    Push(View),
    DeleteClip(u64),
    TogglePinClip(u64),
    ClearClips,
    OpenSettings,
    /// Opens config.json in the default editor.
    EditConfig,
    Reload,
    Quit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum View {
    #[default]
    Root,
    Clipboard,
    Files,
    Windows,
    Snippets,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemCommand {
    Lock, Sleep, Restart, ShutDown, SignOut, EmptyRecycleBin,
    VolumeUp, VolumeDown, ToggleMute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    LeftHalf, RightHalf, TopHalf, BottomHalf,
    TopLeft, TopRight, BottomLeft, BottomRight,
    LeftThird, CenterThird, RightThird,
    Maximize, Center, Restore, NextDisplay,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    pub items: Vec<Item>,
}

/// An installed app, as the platform crate finds it.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub name: String,
    /// Passed to `Effect::Open` and `Icon::Shell` as it is.
    pub target: String,
    /// The .lnk or .exe on disk; None for packaged (UWP) apps.
    pub path: Option<PathBuf>,
}

/// A top-level window, front to back.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenWindow {
    pub hwnd: isize,
    pub title: String,
    pub exe: PathBuf,
}
