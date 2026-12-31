//! The user's config.json. Missing fields take their defaults.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Persistent launcher settings, including user-defined search sources.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// "Alt+Space", "Ctrl+Shift+K", "Win+J"…
    pub hotkey: String,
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
}

/// Online features the launcher may contact the network for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnlineConfig {
    /// Ask GitHub for a newer release once a day.
    pub updates: bool,
    /// Fetch exchange rates after a conversion is typed.
    pub currency: bool,
}
impl Default for OnlineConfig {
    fn default() -> Self {
        Self {
            updates: true,
            currency: true,
        }
    }
}

/// Visual preferences shared by the launcher and settings preview.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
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
        }
    }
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
}
impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_items: 200,
            images: true,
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
}
