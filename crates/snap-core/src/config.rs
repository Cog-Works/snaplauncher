//! The user's config.json. Missing fields take their defaults.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// "Alt+Space", "Ctrl+Shift+K", "Win+J"…
    pub hotkey: String,
    pub launch_at_login: bool,
    pub clipboard: ClipboardConfig,
    /// Folders file search covers; empty means the user's own folders.
    pub file_roots: Vec<PathBuf>,
    pub quicklinks: Vec<Quicklink>,
    pub snippets: Vec<Snippet>,
    /// `{query}` is replaced by what was typed, percent-encoded.
    pub web_searches: Vec<Quicklink>,
    pub aliases: Vec<Alias>,
    pub appearance: Appearance,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub accent: Accent,
    pub background: Background,
    /// How much the glass lets through, in percent, up to `MAX_TRANSPARENCY`.
    pub transparency: u8,
    /// The glow and dots in the bottom corners.
    pub glow: bool,
}
impl Appearance {
    /// Past it, text over a bright desktop is no longer easy to read.
    pub const MAX_TRANSPARENCY: u8 = 45;
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            accent: Accent::Orange,
            background: Background::Glass,
            transparency: 24,
            glow: true,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Windows' own light or dark.
    System,
    Light,
    Dark,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    Orange,
    Blue,
    Teal,
    Violet,
    Slate,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Background {
    Glass,
    Solid,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardConfig {
    pub enabled: bool,
    pub max_items: usize,
}
impl Default for ClipboardConfig {
    fn default() -> Self {
        Self { enabled: true, max_items: 200 }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quicklink {
    pub name: String,
    /// A URL or a path; `{query}` takes what follows the link's name.
    pub target: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    pub text: String,
}
/// Typing exactly `alias` puts the item whose title is `title` first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alias {
    pub alias: String,
    pub title: String,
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
            appearance: Appearance::default(),
        }
    }
}
/// `{date}`, `{time}`, `{datetime}` and `{clipboard}` in a snippet;
/// unknown placeholders stay as they are.
pub fn expand_snippet(text: &str, clipboard: &str, now: LocalTime) -> String {
    let date = format!("{:04}-{:02}-{:02}", now.year, now.month, now.day);
    let time = format!("{:02}:{:02}", now.hour, now.minute);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('{') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let replacement = if after.starts_with("{date}") {
            Some((date.as_str(), 6))
        } else if after.starts_with("{time}") {
            Some((time.as_str(), 6))
        } else if after.starts_with("{datetime}") {
            // Recomputed only when used; keeps the common path allocation-free.
            out.push_str(&date);
            out.push(' ');
            out.push_str(&time);
            rest = &after[10..];
            continue;
        } else if after.starts_with("{clipboard}") {
            Some((clipboard, 11))
        } else {
            None
        };
        if let Some((value, len)) = replacement {
            out.push_str(value);
            rest = &after[len..];
        } else {
            out.push('{');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}
/// Local wall-clock time, from the platform crate.
#[derive(Clone, Copy, Debug)]
pub struct LocalTime {
    pub year: u16, pub month: u8, pub day: u8, pub hour: u8, pub minute: u8,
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
    use super::*;

    #[test]
    fn defaults_and_missing_fields() {
        let defaults = Config::default();
        assert_eq!(defaults.hotkey, "Alt+Space");
        assert!(!defaults.launch_at_login);
        assert!(defaults.clipboard.enabled);
        assert_eq!(defaults.clipboard.max_items, 200);
        assert!(defaults.file_roots.is_empty());
        assert!(defaults.quicklinks.is_empty());
        assert!(defaults.snippets.is_empty());
        let names: Vec<&str> = defaults.web_searches.iter().map(|link| link.name.as_str()).collect();
        assert_eq!(names, vec!["Google", "DuckDuckGo", "GitHub"]);
        assert!(defaults.web_searches.iter().all(|link| link.target.contains("{query}")));
        assert!(defaults.aliases.is_empty());

        let parsed: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, defaults);
        let partial: Config = serde_json::from_str(
            r#"{"hotkey":"Ctrl+Shift+K","clipboard":{"max_items":7}}"#,
        )
        .unwrap();
        assert_eq!(partial.hotkey, "Ctrl+Shift+K");
        assert!(partial.clipboard.enabled);
        assert_eq!(partial.clipboard.max_items, 7);
        assert_eq!(partial.web_searches, defaults.web_searches);
        assert!(!partial.launch_at_login);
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
        assert_eq!(config.appearance.transparency, Appearance::default().transparency);
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn snippets_expand_known_placeholders_only() {
        let now = LocalTime { year: 2026, month: 12, day: 30, hour: 9, minute: 5 };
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
}
