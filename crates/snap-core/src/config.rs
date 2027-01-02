//! The user's config.json. Missing fields take their defaults.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Persistent launcher settings, including user-defined search sources.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// "Alt+Space", "Ctrl+Shift+K", "Win+J"…
    pub hotkey: String,
    /// Interface language code: `"en"`, `"es"`, `"de"` or `"fr"`.
    pub language: String,
    /// Start the background host at sign-in.
    pub launch_at_login: bool,
    /// Text history capture and retention.
    pub clipboard: ClipboardConfig,
    /// Folders file search covers; empty means the user's own folders.
    pub file_roots: Vec<PathBuf>,
    /// Named destinations in root search.
    pub quicklinks: Vec<Quicklink>,
    /// Templates in the snippets view.
    pub snippets: Vec<Snippet>,
    /// `{query}` is replaced by what was typed, percent-encoded.
    pub web_searches: Vec<Quicklink>,
    /// Exact matches promoted above fuzzy results.
    pub aliases: Vec<Alias>,
    /// Shortcuts that open a single item without the launcher.
    pub hotkeys: Vec<ItemHotkey>,
    /// Colours and window material.
    pub appearance: Appearance,
    /// Online features; both on by default.
    pub online: OnlineConfig,
    /// Clipboard entries pinned by the user.
    pub pinned: Vec<String>,
    /// Folders and files left out of file search.
    pub file_excludes: Vec<PathBuf>,
    /// Launcher window size and target display.
    pub window: WindowConfig,
    /// Scripts defined by the user in Settings.
    pub custom_scripts: Vec<CustomScript>,
    /// Optional folder shared between machines.
    pub sync: SyncConfig,
    /// Plugin folder names that are turned off.
    pub disabled_plugins: Vec<String>,
    /// Accessibility preferences.
    pub accessibility: AccessibilityConfig,
    /// Saved groups of window positions.
    pub window_presets: Vec<WindowPreset>,
    /// Command chains run from the launcher.
    pub macros: Vec<Macro>,
    /// How many automatic local backup copies to keep in the data folder.
    pub backup_rotation: u8,
}

/// Accessibility preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccessibilityConfig {
    /// Suppress non-essential motion.
    pub reduced_motion: bool,
    /// Force the high-contrast palette.
    pub high_contrast: bool,
}

/// A saved group of window positions and sizes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPreset {
    /// Name shown in search.
    pub name: String,
    /// Windows captured with this preset.
    pub windows: Vec<PresetWindow>,
}

/// One window captured in a layout preset.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetWindow {
    /// Executable name used to find the window again.
    pub exe: String,
    /// Window title at capture time.
    pub title: String,
    /// Restored screen bounds.
    pub x: i32,
    /// Restored screen bounds.
    pub y: i32,
    /// Restored width.
    pub width: i32,
    /// Restored height.
    pub height: i32,
}

/// A named chain of launcher actions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Macro {
    /// Searchable name.
    pub name: String,
    /// Extra search terms.
    pub keywords: Vec<String>,
    /// Steps run in order.
    pub steps: Vec<MacroStep>,
}

/// One step in a macro.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MacroStep {
    /// What the step does.
    pub action: MacroAction,
    /// Target value: path, URL, script name, or pasted text.
    pub value: String,
    /// Delay before this step runs, in milliseconds.
    pub wait_ms: u64,
}

/// Action kinds supported by macros.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MacroAction {
    /// Open a path or executable.
    #[default]
    Open,
    /// Open a URL.
    Url,
    /// Run a script by title or path.
    Script,
    /// Paste text.
    Paste,
    /// Wait; the value is ignored and `wait_ms` is used.
    Wait,
}

/// Online features the launcher may contact the network for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnlineConfig {
    /// Ask GitHub for a newer release once a day.
    pub updates: bool,
    /// Fetch exchange rates after a conversion is typed.
    pub currency: bool,
    /// Which release channel to follow.
    pub channel: UpdateChannel,
    /// How updates are applied.
    pub update_policy: UpdatePolicy,
}

/// Release channel followed by the update checker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// Only stable releases.
    #[default]
    Stable,
    /// Stable and prerelease versions.
    Beta,
}

/// How the launcher applies available updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdatePolicy {
    /// Notify and let the user install.
    #[default]
    Notify,
    /// Download, verify and install automatically.
    Automatic,
    /// Only check when the user explicitly asks.
    Manual,
}

impl Default for OnlineConfig {
    fn default() -> Self {
        Self {
            updates: true,
            currency: true,
            channel: UpdateChannel::Stable,
            update_policy: UpdatePolicy::Notify,
        }
    }
}

/// Visual preferences shared by the launcher and settings preview.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// Whether to follow Windows or use a fixed palette.
    pub theme: ThemeChoice,
    /// Selection and primary action colour.
    pub accent: Accent,
    /// Preferred panel material, subject to Windows transparency settings.
    pub background: Background,
    /// How frosted the glass is, in percent: its blur and its grain.
    pub frost: u8,
    /// How much the glass lets through, in percent, up to `MAX_TRANSPARENCY`.
    pub transparency: u8,
    /// The soft light in the bottom corners.
    pub glow: bool,
    /// The dots in the bottom corners. `None` follows `glow`, which used to
    /// stand for both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dots: Option<bool>,
    /// The dots' and the glow's colour. `None` matches the accent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dots_color: Option<Accent>,
    /// Optional interface font family; `None` uses the system font.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Multiplier applied to the interface font size.
    pub font_scale: f32,
    /// Optional solid panel background colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_color: Option<Accent>,
    /// Optional times when the palette switches between light and dark.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ThemeSchedule>,
}
impl Appearance {
    /// Whether the corners have dots.
    pub fn has_dots(&self) -> bool {
        self.dots.unwrap_or(self.glow)
    }
    /// Past it, text over a bright desktop is no longer easy to read.
    pub const MAX_TRANSPARENCY: u8 = 45;
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            accent: Accent::Orange,
            background: Background::Glass,
            frost: 60,
            transparency: 28,
            glow: true,
            dots: None,
            dots_color: None,
            font: None,
            font_scale: 1.0,
            background_color: None,
            schedule: None,
        }
    }
}

/// Which display the launcher opens on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplayChoice {
    /// The display under the mouse cursor.
    #[default]
    Cursor,
    /// The display holding the focused window.
    Focused,
    /// The primary display.
    Primary,
}

/// Launcher window size and target display.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    /// Window width in logical pixels.
    pub width: f32,
    /// Window height in logical pixels.
    pub height: f32,
    /// Display on which the launcher opens.
    pub display: DisplayChoice,
}
impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: 750.0,
            height: 480.0,
            display: DisplayChoice::Cursor,
        }
    }
}

/// Times of day for the automatic light and dark palettes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeSchedule {
    /// Time the light palette starts, as `HH:MM`.
    pub light_at: String,
    /// Time the dark palette starts, as `HH:MM`.
    pub dark_at: String,
}
impl Default for ThemeSchedule {
    fn default() -> Self {
        Self {
            light_at: "07:00".to_owned(),
            dark_at: "19:00".to_owned(),
        }
    }
}

/// Optional folder synchronized between machines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    /// Folder used for synchronization; `None` disables it.
    pub folder: Option<PathBuf>,
    /// Synchronize settings.
    pub settings: bool,
    /// Also synchronize clipboard history.
    pub clipboard: bool,
    /// Synchronize frecency data.
    pub frecency: bool,
    /// Encrypt synchronized files with a passphrase.
    pub encrypted: bool,
    /// Passphrase used when encryption is enabled. Never written to the sync folder.
    pub passphrase: Option<String>,
}
impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            folder: None,
            settings: true,
            clipboard: false,
            frecency: true,
            encrypted: false,
            passphrase: None,
        }
    }
}

/// A script defined by the user in Settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomScript {
    /// Searchable title.
    pub name: String,
    /// Script path.
    pub path: String,
    /// Arguments asked for before running.
    pub arguments: Vec<crate::script::Argument>,
    /// Extra search terms.
    pub keywords: Vec<String>,
    /// Optional icon name or path.
    pub icon: Option<String>,
    /// Whether to show the script's output.
    pub output: bool,
    /// Whether to run it in the background.
    pub background: bool,
    /// Optional working directory.
    pub working_dir: Option<String>,
    /// Extra environment variables.
    pub environment: std::collections::BTreeMap<String, String>,
    /// Optional time limit in seconds.
    pub timeout_seconds: Option<u64>,
}

/// How to select the light or dark palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Windows' own light or dark.
    System,
    /// Always use the light palette.
    Light,
    /// Always use the dark palette.
    Dark,
}

/// Accent families with separate light and dark shades.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Accent {
    /// Default warm orange.
    Orange,
    /// Blue highlight.
    Blue,
    /// Blue-green highlight.
    Teal,
    /// Violet highlight.
    Violet,
    /// Muted grey-blue highlight.
    Slate,
    /// Windows' own accent, as it is now.
    Windows,
    /// Red, green and blue; `#rrggbb` in config.json.
    Custom([u8; 3]),
}

impl Accent {
    const NAMES: [(Self, &str); 6] = [
        (Self::Orange, "orange"),
        (Self::Blue, "blue"),
        (Self::Teal, "teal"),
        (Self::Violet, "violet"),
        (Self::Slate, "slate"),
        (Self::Windows, "windows"),
    ];

    /// A colour written as six hexadecimal digits, with or without a `#`.
    pub fn from_hex(text: &str) -> Option<Self> {
        let text = text.trim();
        let digits = text.strip_prefix('#').unwrap_or(text);
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
        Some(Self::Custom([r, g, b]))
    }
}

impl From<Accent> for String {
    fn from(accent: Accent) -> Self {
        if let Accent::Custom([r, g, b]) = accent {
            return format!("#{r:02x}{g:02x}{b:02x}");
        }
        Accent::NAMES
            .iter()
            .find(|(named, _)| *named == accent)
            .map_or_else(Self::new, |(_, name)| (*name).to_owned())
    }
}

impl TryFrom<String> for Accent {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::NAMES
            .iter()
            .find(|(_, name)| *name == text)
            .map(|(accent, _)| *accent)
            .or_else(|| Self::from_hex(&text))
            .ok_or_else(|| format!("{text:?} is not a color: use a name or #rrggbb"))
    }
}

/// Preferred background for the main panel and action bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Background {
    /// Blur the desktop when supported.
    Glass,
    /// Use an opaque fill.
    Solid,
}

/// Clipboard history policy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardConfig {
    /// Capture new clipboard text.
    pub enabled: bool,
    /// Target history size; pinned entries survive even above this limit.
    pub max_items: usize,
    /// Capture copied pictures and screenshots.
    pub images: bool,
    /// Capture copied files and folders.
    pub files: bool,
    /// Clear the history after this many seconds; 0 disables it.
    pub clear_after_seconds: u64,
    /// Executables whose clipboard content is never recorded.
    pub excluded_apps: Vec<String>,
}
impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_items: 200,
            images: true,
            files: true,
            clear_after_seconds: 0,
            excluded_apps: Vec::new(),
        }
    }
}

/// A named destination or web search template.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quicklink {
    /// Searchable label and prefix for a parameterized destination.
    pub name: String,
    /// A URL or a path; `{query}` takes what follows the link's name.
    pub target: String,
}

/// A named text template.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snippet {
    /// Searchable label.
    pub name: String,
    /// Raw text, expanded by [`expand_snippet`] on paste.
    pub text: String,
}
/// Typing exactly `alias` puts the item whose title is `title` first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alias {
    /// Case-insensitive query shortcut.
    pub alias: String,
    /// Display title of the target result.
    pub title: String,
}

/// A shortcut bound to one app, command, script or quicklink.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemHotkey {
    /// Keys as config.json has them, such as "Ctrl+Shift+K".
    pub hotkey: String,
    /// The item's stable ID, such as "cmd:view.clipboard".
    pub id: String,
    /// The item's display title, for messages and the settings list.
    pub title: String,
}

fn canonical_hotkey(hotkey: &str) -> Option<String> {
    let trimmed = hotkey.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (body, trailing_plus) = match trimmed.strip_suffix("++") {
        Some(body) => (body, true),
        None => (trimmed, false),
    };
    let (mut alt, mut ctrl, mut shift, mut win) = (false, false, false, false);
    let mut key: Option<String> = None;
    for raw in body.split('+').chain(trailing_plus.then_some("+")) {
        let token = raw.trim();
        if token.is_empty() {
            return None;
        }
        match token.to_ascii_uppercase().as_str() {
            "ALT" => alt = true,
            "CTRL" | "CONTROL" => ctrl = true,
            "SHIFT" => shift = true,
            "WIN" | "SUPER" => win = true,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(token.to_ascii_uppercase());
            }
        }
    }
    let mut out = String::new();
    for (held, name) in [(ctrl, "CTRL"), (alt, "ALT"), (shift, "SHIFT"), (win, "WIN")] {
        if held {
            out.push_str(name);
            out.push('+');
        }
    }
    out.push_str(&key?);
    Some(out)
}

fn same_hotkey(a: &str, b: &str) -> bool {
    match (canonical_hotkey(a), canonical_hotkey(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a.trim().eq_ignore_ascii_case(b.trim()),
    }
}

impl Config {
    /// The item shortcut `hotkey` would clash with, by its title. `skip_id`
    /// leaves out the item whose own shortcut is being changed.
    pub fn item_hotkey_conflict(&self, hotkey: &str, skip_id: Option<&str>) -> Option<&str> {
        self.hotkeys
            .iter()
            .find(|entry| Some(entry.id.as_str()) != skip_id && same_hotkey(&entry.hotkey, hotkey))
            .map(|entry| entry.title.as_str())
    }

    /// What already opens `hotkey` in the launcher, by title: "SnapLauncher"
    /// for the main shortcut, else an item's title.
    pub fn hotkey_conflict(&self, hotkey: &str, skip_id: Option<&str>) -> Option<&str> {
        if same_hotkey(&self.hotkey, hotkey) {
            return Some("SnapLauncher");
        }
        self.item_hotkey_conflict(hotkey, skip_id)
    }
}
impl Default for Config {
    /// Alt+Space, clipboard on with 200 items, Google and DuckDuckGo and
    /// GitHub web searches, nothing else.
    fn default() -> Self {
        Self {
            hotkey: "Alt+Space".to_owned(),
            launch_at_login: false,
            language: "en".to_owned(),
            clipboard: ClipboardConfig::default(),
            file_roots: Vec::new(),
            quicklinks: Vec::new(),
            snippets: Vec::new(),
            web_searches: vec![
                Quicklink {
                    name: "Google".to_owned(),
                    target: "https://www.google.com/search?q={query}".to_owned(),
                },
                Quicklink {
                    name: "DuckDuckGo".to_owned(),
                    target: "https://duckduckgo.com/?q={query}".to_owned(),
                },
                Quicklink {
                    name: "GitHub".to_owned(),
                    target: "https://github.com/search?q={query}".to_owned(),
                },
            ],
            aliases: Vec::new(),
            hotkeys: Vec::new(),
            appearance: Appearance::default(),
            online: OnlineConfig::default(),
            pinned: Vec::new(),
            file_excludes: Vec::new(),
            window: WindowConfig::default(),
            custom_scripts: Vec::new(),
            sync: SyncConfig::default(),
            disabled_plugins: Vec::new(),
            accessibility: AccessibilityConfig::default(),
            window_presets: Vec::new(),
            macros: Vec::new(),
            backup_rotation: 5,
        }
    }
}
/// `{date}`, `{time}`, `{datetime}` and `{clipboard}` in a snippet;
/// unknown placeholders stay as they are.
pub fn expand_snippet(text: &str, clipboard: &str, now: LocalTime) -> String {
    use std::cell::LazyCell;

    let date = LazyCell::new(|| format!("{:04}-{:02}-{:02}", now.year, now.month, now.day));
    let time = LazyCell::new(|| format!("{:02}:{:02}", now.hour, now.minute));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        rest = if let Some(tail) = after.strip_prefix("date}") {
            out.push_str(&date);
            tail
        } else if let Some(tail) = after.strip_prefix("time}") {
            out.push_str(&time);
            tail
        } else if let Some(tail) = after.strip_prefix("datetime}") {
            out.push_str(&date);
            out.push(' ');
            out.push_str(&time);
            tail
        } else if let Some(tail) = after.strip_prefix("clipboard}") {
            out.push_str(clipboard);
            tail
        } else {
            out.push('{');
            after
        };
    }
    out.push_str(rest);
    out
}

/// One input a snippet asks for before it is pasted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    /// Label shown in the prompt.
    pub label: String,
    /// Whether an empty value may be submitted.
    pub optional: bool,
}

fn parse_prompt_label(raw: &str) -> Option<(&str, bool)> {
    let trimmed = raw.trim();
    let (label, optional) = match trimmed.strip_suffix('?') {
        Some(label) => (label.trim_end(), true),
        None => (trimmed, false),
    };
    if label.is_empty() || label.contains('{') || label.contains('}') {
        return None;
    }
    Some((label, optional))
}

/// The `{prompt:Label}` and `{prompt:Label?}` prompts in a snippet, in first-seen
/// order. Labels are compared case-sensitively; any required use makes the
/// prompt required.
pub fn snippet_prompts(text: &str) -> Vec<Prompt> {
    let mut prompts: Vec<Prompt> = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{prompt:") {
        let after = &rest[start + "{prompt:".len()..];
        let mut close = None;
        let mut invalid = false;
        for (index, ch) in after.char_indices() {
            match ch {
                '}' => {
                    close = Some(index);
                    break;
                }
                '{' => {
                    invalid = true;
                    break;
                }
                _ => {}
            }
        }
        let Some(index) = close.filter(|_| !invalid) else {
            rest = after;
            continue;
        };
        if let Some((label, optional)) = parse_prompt_label(&after[..index]) {
            if let Some(existing) = prompts.iter_mut().find(|prompt| prompt.label == label) {
                if !optional {
                    existing.optional = false;
                }
            } else {
                prompts.push(Prompt {
                    label: label.to_owned(),
                    optional,
                });
            }
        }
        rest = &after[index + 1..];
    }
    prompts
}

fn prompt_end(text: &str) -> Option<(&str, &str)> {
    let mut close = None;
    for (index, ch) in text.char_indices() {
        match ch {
            '}' => {
                close = Some(index);
                break;
            }
            '{' => return None,
            _ => {}
        }
    }
    let index = close?;
    let (label, _) = parse_prompt_label(&text[..index])?;
    Some((label, &text[index + 1..]))
}

/// Like [`expand_snippet`], and also replaces each snippet prompt with its
/// answer (`answers` is label/value pairs; a missing answer is empty). Removes
/// the first `{|}` cursor marker and returns the number of UTF-16 code units
/// after it in the final text, or 0 when there is no marker.
pub fn expand_snippet_with(
    text: &str,
    clipboard: &str,
    now: LocalTime,
    answers: &[(String, String)],
) -> (String, usize) {
    use std::cell::LazyCell;

    let date = LazyCell::new(|| format!("{:04}-{:02}-{:02}", now.year, now.month, now.day));
    let time = LazyCell::new(|| format!("{:02}:{:02}", now.hour, now.minute));
    let mut out = String::with_capacity(text.len());
    let mut cursor = None;
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        rest = if let Some(tail) = after.strip_prefix("date}") {
            out.push_str(&date);
            tail
        } else if let Some(tail) = after.strip_prefix("time}") {
            out.push_str(&time);
            tail
        } else if let Some(tail) = after.strip_prefix("datetime}") {
            out.push_str(&date);
            out.push(' ');
            out.push_str(&time);
            tail
        } else if let Some(tail) = after.strip_prefix("clipboard}") {
            out.push_str(clipboard);
            tail
        } else if let Some(tail) = after.strip_prefix("prompt:") {
            if let Some((label, tail)) = prompt_end(tail) {
                if let Some((_, answer)) = answers.iter().find(|(name, _)| name == label) {
                    out.push_str(answer);
                }
                tail
            } else {
                out.push('{');
                after
            }
        } else if let Some(tail) = after.strip_prefix("|}") {
            if cursor.is_none() {
                cursor = Some(out.len());
                tail
            } else {
                out.push('{');
                after
            }
        } else {
            out.push('{');
            after
        };
    }
    out.push_str(rest);
    let cursor = cursor.map_or(0, |byte| out[byte..].encode_utf16().count());
    (out, cursor)
}
/// Local wall-clock time, from the platform crate.
#[derive(Clone, Copy, Debug)]
pub struct LocalTime {
    /// Calendar year.
    pub year: u16,
    /// Month, starting at one.
    pub month: u8,
    /// Day of the month, starting at one.
    pub day: u8,
    /// Hour on the 24-hour clock.
    pub hour: u8,
    /// Minute within the hour.
    pub minute: u8,
}
/// Percent-encodes for a URL's query (RFC 3986 unreserved kept, UTF-8 bytes).
pub fn percent_encode(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len().saturating_mul(3));
    for &byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}
#[cfg(test)]
mod tests {
    #[test]
    fn colors_are_names_or_hex_and_nothing_else() {
        let read = |json: &str| serde_json::from_str::<Accent>(json);
        for (json, accent) in [
            ("\"teal\"", Accent::Teal),
            ("\"windows\"", Accent::Windows),
            ("\"#0a78d4\"", Accent::Custom([0x0a, 0x78, 0xd4])),
        ] {
            assert_eq!(read(json).unwrap(), accent);
            assert_eq!(serde_json::to_string(&accent).unwrap(), json);
        }
        for wrong in ["\"\"", "\"#fff\"", "\"#12345g\"", "\"+12345\"", "\"pink\""] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_glow_turned_off_before_there_were_two_settings_keeps_the_dots_off() {
        let read = |json: &str| serde_json::from_str::<Appearance>(json).unwrap();
        assert!(read("{}").has_dots());
        assert!(!read(r#"{"glow":false}"#).has_dots());
        assert!(read(r#"{"glow":false,"dots":true}"#).has_dots());
        assert!(!read(r#"{"dots":false}"#).has_dots());
    }

    use super::*;

    #[test]
    fn defaults_and_missing_fields() {
        let defaults = Config::default();
        assert_eq!(defaults.hotkey, "Alt+Space");
        assert!(!defaults.launch_at_login);
        assert!(defaults.clipboard.enabled);
        assert_eq!(defaults.clipboard.max_items, 200);
        assert!(defaults.clipboard.images);
        assert!(defaults.file_roots.is_empty());
        assert!(defaults.quicklinks.is_empty());
        assert!(defaults.snippets.is_empty());
        let names: Vec<&str> = defaults
            .web_searches
            .iter()
            .map(|link| link.name.as_str())
            .collect();
        assert_eq!(names, vec!["Google", "DuckDuckGo", "GitHub"]);
        assert!(
            defaults
                .web_searches
                .iter()
                .all(|link| link.target.contains("{query}"))
        );
        assert!(defaults.aliases.is_empty());
        assert!(defaults.hotkeys.is_empty());

        let parsed: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, defaults);
        let partial: Config =
            serde_json::from_str(r#"{"hotkey":"Ctrl+Shift+K","clipboard":{"max_items":7}}"#)
                .unwrap();
        assert_eq!(partial.hotkey, "Ctrl+Shift+K");
        assert!(partial.clipboard.enabled);
        assert_eq!(partial.clipboard.max_items, 7);
        assert_eq!(partial.web_searches, defaults.web_searches);
        assert!(!partial.launch_at_login);
    }

    #[test]
    fn an_old_config_without_online_keeps_both_features_on() {
        let config: Config = serde_json::from_str(r#"{"hotkey":"Alt+Space"}"#).unwrap();
        assert!(config.online.updates);
        assert!(config.online.currency);
        let config: Config = serde_json::from_str(r#"{"online":{"updates":false}}"#).unwrap();
        assert!(!config.online.updates);
        assert!(config.online.currency);
    }

    #[test]
    fn appearance_reads_partly_and_survives_a_round_trip() {
        let config: Config = serde_json::from_str(
            r#"{"appearance":{"theme":"light","accent":"teal","background":"solid"}}"#,
        )
        .unwrap();
        assert_eq!(config.appearance.theme, ThemeChoice::Light);
        assert_eq!(config.appearance.accent, Accent::Teal);
        assert_eq!(config.appearance.background, Background::Solid);
        assert_eq!(
            config.appearance.transparency,
            Appearance::default().transparency
        );
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn snippets_expand_known_placeholders_only() {
        let now = LocalTime {
            year: 2026,
            month: 12,
            day: 30,
            hour: 9,
            minute: 5,
        };
        let expanded = expand_snippet(
            "D={date} T={time} DT={datetime} C={clipboard} U={unknown}",
            "copied",
            now,
        );
        assert_eq!(
            expanded,
            "D=2026-12-30 T=09:05 DT=2026-12-30 09:05 C=copied U={unknown}"
        );
    }

    #[test]
    fn percent_encoding_keeps_unreserved_and_encodes_utf8() {
        assert_eq!(
            percent_encode("a b/c?d=e&f~._-"),
            "a%20b%2Fc%3Fd%3De%26f~._-"
        );
        assert_eq!(percent_encode("café"), "caf%C3%A9");
        assert_eq!(percent_encode("A_Z9"), "A_Z9");
    }

    #[test]
    fn item_hotkeys_round_trip_and_old_configs_have_none() {
        let old: Config = serde_json::from_str(r#"{"hotkey":"Alt+Space"}"#).unwrap();
        assert!(old.hotkeys.is_empty());

        let mut config = Config::default();
        config.hotkeys.push(ItemHotkey {
            hotkey: "Ctrl+Shift+C".to_owned(),
            id: "cmd:view.clipboard".to_owned(),
            title: "Clipboard History".to_owned(),
        });
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn a_shortcut_in_use_says_what_it_opens() {
        let config = Config {
            hotkey: "Alt+Space".to_owned(),
            hotkeys: vec![
                ItemHotkey {
                    hotkey: "Ctrl+Shift+C".to_owned(),
                    id: "cmd:view.clipboard".to_owned(),
                    title: "Clipboard History".to_owned(),
                },
                ItemHotkey {
                    hotkey: "Ctrl+Alt+K".to_owned(),
                    id: "app:notepad".to_owned(),
                    title: "Notepad".to_owned(),
                },
            ],
            ..Config::default()
        };
        assert_eq!(
            config.hotkey_conflict("alt+space", None),
            Some("SnapLauncher")
        );
        assert_eq!(
            config.hotkey_conflict("control+shift+c", None),
            Some("Clipboard History")
        );
        assert_eq!(
            config.item_hotkey_conflict("Ctrl+Shift+C", None),
            Some("Clipboard History")
        );
        assert_eq!(
            config.hotkey_conflict("Ctrl+Shift+C", Some("cmd:view.clipboard")),
            None
        );
        assert_eq!(config.item_hotkey_conflict("Alt+Space", None), None);
        assert_eq!(config.hotkey_conflict("Ctrl+Shift+K", None), None);
    }

    #[test]
    fn old_config_without_new_fields_uses_defaults() {
        let config: Config =
            serde_json::from_str(r#"{"hotkey":"Ctrl+Space","clipboard":{"max_items":5}}"#).unwrap();
        assert!(config.clipboard.files);
        assert_eq!(config.language, "en");
        assert_eq!(config.clipboard.clear_after_seconds, 0);
        assert!(config.clipboard.excluded_apps.is_empty());
        assert!(config.pinned.is_empty());
        assert!(config.file_excludes.is_empty());
        assert_eq!(config.window, WindowConfig::default());
        assert_eq!(config.window.width, 750.0);
        assert_eq!(config.window.height, 480.0);
        assert_eq!(config.window.display, DisplayChoice::Cursor);
        assert!(config.custom_scripts.is_empty());
        assert_eq!(config.sync, SyncConfig::default());
        assert!(config.sync.folder.is_none());
        assert!(!config.sync.clipboard);
        assert!(config.disabled_plugins.is_empty());
        assert_eq!(config.appearance.font, None);
        assert_eq!(config.appearance.font_scale, 1.0);
        assert_eq!(config.appearance.background_color, None);
        assert_eq!(config.appearance.schedule, None);
        let schedule = ThemeSchedule::default();
        assert_eq!(schedule.light_at, "07:00");
        assert_eq!(schedule.dark_at, "19:00");
    }

    #[test]
    fn new_config_fields_round_trip() {
        let mut config = Config::default();
        config.pinned.push("first".to_owned());
        config.file_excludes.push(PathBuf::from("C:\\temp"));
        config.window.display = DisplayChoice::Primary;
        config.window.width = 900.0;
        config.custom_scripts.push(CustomScript {
            name: "Build".to_owned(),
            path: "build.ps1".to_owned(),
            output: true,
            timeout_seconds: Some(30),
            ..CustomScript::default()
        });
        config.sync.folder = Some(PathBuf::from("C:\\sync"));
        config.sync.clipboard = true;
        config.disabled_plugins.push("old-plugin".to_owned());
        config.appearance.font = Some("Cascadia Mono".to_owned());
        config.appearance.font_scale = 1.2;
        config.appearance.background_color = Some(Accent::Teal);
        config.appearance.schedule = Some(ThemeSchedule {
            light_at: "06:30".to_owned(),
            dark_at: "20:00".to_owned(),
        });
        config.clipboard.files = false;
        config.clipboard.clear_after_seconds = 60;
        config
            .clipboard
            .excluded_apps
            .push("keepass.exe".to_owned());
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn snippet_prompts_parse_dedupe_and_keep_required() {
        let prompts = snippet_prompts(
            "Hi {prompt:Name?}, {prompt:Project} and {prompt:Name} \
             {prompt:  City  ?} {prompt:} {prompt:a{b} {not:a}",
        );
        assert_eq!(
            prompts,
            vec![
                Prompt {
                    label: "Name".to_owned(),
                    optional: false,
                },
                Prompt {
                    label: "Project".to_owned(),
                    optional: false,
                },
                Prompt {
                    label: "City".to_owned(),
                    optional: true,
                },
            ]
        );
    }

    #[test]
    fn snippet_prompts_expand_and_report_the_cursor() {
        let now = LocalTime {
            year: 2026,
            month: 12,
            day: 30,
            hour: 9,
            minute: 5,
        };
        let answers = [
            ("Name".to_owned(), "Ada".to_owned()),
            ("City".to_owned(), "Zürich".to_owned()),
        ];
        let (text, cursor) = expand_snippet_with(
            "Hi {prompt:Name} from {prompt:City?} {prompt:Missing}: {|}\u{1f600}{date}",
            "clip",
            now,
            &answers,
        );
        assert_eq!(text, "Hi Ada from Zürich : \u{1f600}2026-12-30");
        assert_eq!(cursor, 12);
        let (text, cursor) = expand_snippet_with("x {prompt:Name}", "", now, &[]);
        assert_eq!(text, "x ");
        assert_eq!(cursor, 0);
        assert_eq!(
            expand_snippet("x {prompt:Name} {|}", "c", now),
            "x {prompt:Name} {|}"
        );
    }
}
