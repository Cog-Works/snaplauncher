//! Browser bookmarks, history, open tabs and recent documents found on disk.
use snap_core::model::BrowserEntry;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAX_ENTRIES: usize = 400;
const MAX_PROFILES: usize = 8;
const MAX_BOOKMARKS_PER_PROFILE: usize = 150;
const MAX_TABS_PER_PROFILE: usize = 80;
const MAX_HISTORY_PER_PROFILE: usize = 120;
const MAX_URL_LENGTH: usize = 2048;
const MAX_HISTORY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SESSION_BYTES: u64 = 16 * 1024 * 1024;
const MAX_RECENT_DOCUMENTS: usize = 100;

/// Bookmarks, history and open tabs from Chrome, Edge, Brave and Chromium.
///
/// Duplicates are skipped and the total is capped. Unreadable files are ignored.
pub fn browser_entries() -> Vec<BrowserEntry> {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for root in browser_user_data_roots() {
        for profile in profile_dirs(&root) {
            collect_bookmarks(&profile, &mut entries, &mut seen);
            collect_tabs(&profile, &mut entries, &mut seen);
            collect_history(&profile, &mut entries, &mut seen);
            if entries.len() >= MAX_ENTRIES {
                break;
            }
        }
        if entries.len() >= MAX_ENTRIES {
            break;
        }
    }
    entries.truncate(MAX_ENTRIES);
    entries
}

/// Recent documents (`.lnk` shortcuts in the Recent folder), newest first.
pub fn recent_documents() -> Vec<PathBuf> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let directory = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Recent");
    let Ok(read_dir) = fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !is_document_candidate(name) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        files.push((modified, path));
    }
    files.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    files
        .into_iter()
        .take(MAX_RECENT_DOCUMENTS)
        .map(|(_, path)| path)
        .collect()
}

fn is_document_candidate(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".lnk") && !lower.contains("snaplauncher")
}

fn browser_user_data_roots() -> Vec<PathBuf> {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return Vec::new();
    };
    let base = PathBuf::from(local);
    vec![
        base.join("Google").join("Chrome").join("User Data"),
        base.join("Microsoft").join("Edge").join("User Data"),
        base.join("BraveSoftware")
            .join("Brave-Browser")
            .join("User Data"),
        base.join("Chromium").join("User Data"),
    ]
}

fn profile_dirs(user_data: &Path) -> Vec<PathBuf> {
    let Ok(read_dir) = fs::read_dir(user_data) else {
        return Vec::new();
    };
    let mut profiles: Vec<PathBuf> = read_dir
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = path.file_name()?.to_str()?;
            let is_profile =
                name == "Default" || name == "Guest Profile" || name.starts_with("Profile ");
            is_profile.then_some(path)
        })
        .collect();
    profiles.sort();
    profiles.truncate(MAX_PROFILES);
    profiles
}

fn collect_bookmarks(profile: &Path, entries: &mut Vec<BrowserEntry>, seen: &mut HashSet<String>) {
    let path = profile.join("Bookmarks");
    let Ok(bytes) = read_capped(&path, 16 * 1024 * 1024) else {
        return;
    };
    let bookmarks = parse_bookmarks(&bytes);
    for (title, url) in bookmarks.into_iter().take(MAX_BOOKMARKS_PER_PROFILE) {
        push_entry(entries, seen, title, url, "Bookmark");
    }
}

fn collect_tabs(profile: &Path, entries: &mut Vec<BrowserEntry>, seen: &mut HashSet<String>) {
    for name in ["Current Tabs", "Current Session"] {
        let path = profile.join(name);
        let Ok(bytes) = read_capped(&path, MAX_SESSION_BYTES) else {
            continue;
        };
        let urls = extract_urls(&bytes);
        for url in urls.into_iter().take(MAX_TABS_PER_PROFILE) {
            push_entry(entries, seen, String::new(), url, "Open Tab");
        }
        if entries.len() >= MAX_ENTRIES {
            break;
        }
    }
}

fn collect_history(profile: &Path, entries: &mut Vec<BrowserEntry>, seen: &mut HashSet<String>) {
    let path = profile.join("History");
    let Ok(bytes) = read_capped(&path, MAX_HISTORY_BYTES) else {
        return;
    };
    let urls = extract_urls(&bytes);
    for url in urls.into_iter().take(MAX_HISTORY_PER_PROFILE) {
        push_entry(entries, seen, String::new(), url, "History");
    }
}

fn read_capped(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn push_entry(
    entries: &mut Vec<BrowserEntry>,
    seen: &mut HashSet<String>,
    title: String,
    url: String,
    source: &str,
) {
    if entries.len() >= MAX_ENTRIES {
        return;
    }
    let url = url.trim().to_string();
    if !is_web_url(&url) {
        return;
    }
    if !seen.insert(dedupe_key(&url)) {
        return;
    }
    let title = title.trim();
    let title = if title.is_empty() {
        display_title(&url)
    } else {
        title.to_string()
    };
    entries.push(BrowserEntry {
        title,
        url,
        source: source.to_string(),
    });
}

fn is_web_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    match rest {
        Some(rest) => !rest.is_empty() && !rest.starts_with('/'),
        None => false,
    }
}

fn dedupe_key(url: &str) -> String {
    let trimmed = url.trim();
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let without_slash = without_fragment
        .strip_suffix('/')
        .unwrap_or(without_fragment);
    match without_slash.split_once("://") {
        Some((scheme, rest)) => {
            let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
            let (authority, tail) = rest.split_at(authority_end);
            format!(
                "{}://{}{}",
                scheme.to_ascii_lowercase(),
                authority.to_ascii_lowercase(),
                tail
            )
        }
        None => without_slash.to_string(),
    }
}

fn display_title(url: &str) -> String {
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() {
        url.to_string()
    } else {
        host.to_string()
    }
}

fn extract_urls(bytes: &[u8]) -> Vec<String> {
    let mut urls = Vec::new();
    let mut index = 0usize;
    while index + 8 <= bytes.len() {
        let rest = &bytes[index..];
        if !rest.starts_with(b"https://") && !rest.starts_with(b"http://") {
            index += 1;
            continue;
        }
        let start = index;
        let mut end = index;
        while end < bytes.len() && end - start < MAX_URL_LENGTH && is_url_byte(bytes[end]) {
            end += 1;
        }
        let raw = &bytes[start..end];
        let text = match std::str::from_utf8(raw) {
            Ok(text) => text,
            Err(error) => std::str::from_utf8(&raw[..error.valid_up_to()]).unwrap_or(""),
        };
        let text = text.trim_end_matches(['.', ',', ';', ')']);
        if is_web_url(text) {
            urls.push(text.to_string());
        }
        index = end.max(index + 1);
    }
    urls
}

fn is_url_byte(byte: u8) -> bool {
    if byte <= 0x20 || byte == 0x7f {
        return false;
    }
    if byte >= 0x80 {
        return true;
    }
    !matches!(
        byte,
        b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}'
    )
}

fn parse_bookmarks(bytes: &[u8]) -> Vec<(String, String)> {
    let Some(root) = JsonParser::new(bytes).parse() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Json::Object(entries) = &root else {
        return out;
    };
    if let Some((_, Json::Object(roots))) = entries.iter().find(|(key, _)| key == "roots") {
        for (_, value) in roots {
            collect_bookmark_nodes(value, &mut out);
        }
    }
    out
}

fn collect_bookmark_nodes(node: &Json, out: &mut Vec<(String, String)>) {
    let Json::Object(entries) = node else {
        return;
    };
    let get = |key: &str| {
        entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    };
    let kind = get("type").and_then(Json::as_str);
    if kind == Some("url") {
        if let (Some(url), Some(Json::String(name))) =
            (get("url").and_then(Json::as_str), get("name"))
            && is_web_url(url)
        {
            out.push((name.clone(), url.to_string()));
        }
        return;
    }
    if let Some(Json::Array(children)) = get("children") {
        for child in children {
            collect_bookmark_nodes(child, out);
        }
    }
}

#[derive(Debug, PartialEq)]
enum Json {
    Null,
    Bool,
    Number,
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(text) => Some(text),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            depth: 0,
        }
    }

    fn parse(mut self) -> Option<Json> {
        self.skip_whitespace();
        self.value()
    }

    fn value(&mut self) -> Option<Json> {
        self.skip_whitespace();
        match *self.bytes.get(self.pos)? {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => self.string().map(Json::String),
            b't' => self.literal(b"true", Json::Bool),
            b'f' => self.literal(b"false", Json::Bool),
            b'n' => self.literal(b"null", Json::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => None,
        }
    }

    fn object(&mut self) -> Option<Json> {
        self.enter()?;
        self.pos += 1;
        let mut entries = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Some(Json::Object(entries));
        }
        loop {
            self.skip_whitespace();
            let key = self.string()?;
            self.skip_whitespace();
            if self.peek()? != b':' {
                return None;
            }
            self.pos += 1;
            let value = self.value()?;
            entries.push((key, value));
            self.skip_whitespace();
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Some(Json::Object(entries));
                }
                _ => return None,
            }
        }
    }

    fn array(&mut self) -> Option<Json> {
        self.enter()?;
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Some(Json::Array(items));
        }
        loop {
            let value = self.value()?;
            items.push(value);
            self.skip_whitespace();
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Some(Json::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn enter(&mut self) -> Option<()> {
        self.depth += 1;
        (self.depth <= 64).then_some(())
    }

    fn string(&mut self) -> Option<String> {
        if self.peek()? != b'"' {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let byte = *self.bytes.get(self.pos)?;
            self.pos += 1;
            match byte {
                b'"' => return Some(out),
                b'\\' => {
                    let escape = *self.bytes.get(self.pos)?;
                    self.pos += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&first) {
                                if self.bytes.get(self.pos..self.pos + 2) != Some(&b"\\u"[..]) {
                                    return None;
                                }
                                self.pos += 2;
                                let second = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&second) {
                                    return None;
                                }
                                0x10000
                                    + ((u32::from(first) - 0xD800) << 10)
                                    + (u32::from(second) - 0xDC00)
                            } else {
                                u32::from(first)
                            };
                            out.push(char::from_u32(code)?);
                        }
                        _ => return None,
                    }
                }
                0..=0x1f => return None,
                _ if byte < 0x80 => out.push(byte as char),
                _ => {
                    let start = self.pos - 1;
                    let width = utf8_width(byte)?;
                    let end = start + width;
                    let text = std::str::from_utf8(self.bytes.get(start..end)?).ok()?;
                    out.push_str(text);
                    self.pos = end;
                }
            }
        }
    }

    fn hex4(&mut self) -> Option<u16> {
        let slice = self.bytes.get(self.pos..self.pos + 4)?;
        let mut value = 0u16;
        for byte in slice {
            let digit = char::from(*byte).to_digit(16)? as u16;
            value = (value << 4) | digit;
        }
        self.pos += 4;
        Some(value)
    }

    fn number(&mut self) -> Option<Json> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if matches!(self.peek(), Some(b'.')) {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        (self.pos > start).then_some(Json::Number)
    }

    fn literal(&mut self, text: &[u8], value: Json) -> Option<Json> {
        if self.bytes.get(self.pos..self.pos + text.len()) == Some(text) {
            self.pos += text.len();
            Some(value)
        } else {
            None
        }
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }
}

fn utf8_width(lead: u8) -> Option<usize> {
    match lead {
        0xC2..=0xDF => Some(2),
        0xE0..=0xEF => Some(3),
        0xF0..=0xF4 => Some(4),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bookmark_tree_from_synthetic_json() {
        let json = br#"{
            "checksum": "abc",
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "name": "Bar",
                    "children": [
                        {"type": "url", "name": "Example", "url": "https://example.com/"},
                        {"type": "folder", "name": "Nested", "children": [
                            {"type": "url", "name": "Nested \"Page\" \u00e9", "url": "http://nested.example/path"}
                        ]},
                        {"type": "url", "name": "Script", "url": "javascript:alert(1)"}
                    ]
                },
                "other": {
                    "type": "folder",
                    "children": [
                        {"type": "url", "name": "Other", "url": "https://other.example/a?b=c"}
                    ]
                },
                "synced": {"type": "folder"}
            }
        }"#;
        let bookmarks = parse_bookmarks(json);
        assert_eq!(
            bookmarks,
            vec![
                ("Example".to_string(), "https://example.com/".to_string()),
                (
                    "Nested \"Page\" é".to_string(),
                    "http://nested.example/path".to_string()
                ),
                (
                    "Other".to_string(),
                    "https://other.example/a?b=c".to_string()
                ),
            ]
        );
    }

    #[test]
    fn malformed_bookmarks_json_yields_nothing() {
        assert!(parse_bookmarks(b"{not json").is_empty());
        assert!(parse_bookmarks(b"").is_empty());
    }

    #[test]
    fn extracts_urls_from_synthetic_sqlite_bytes() {
        let mut bytes = vec![0x00, 0x53, 0x51, 0x4c, 0x69];
        bytes.extend_from_slice(b"https://example.com/a?x=1\0binary");
        bytes.extend_from_slice(b"\x15http://second.example/page\x00");
        bytes.extend_from_slice(b"https://example.com/a?x=1\x00");
        bytes.extend_from_slice(b"not a url https://third.example/caf\xc3\xa9\x01");
        bytes.extend_from_slice(b"chrome://settings\x00");
        let urls = extract_urls(&bytes);
        assert_eq!(
            urls,
            vec![
                "https://example.com/a?x=1".to_string(),
                "http://second.example/page".to_string(),
                "https://example.com/a?x=1".to_string(),
                "https://third.example/café".to_string(),
            ]
        );
    }

    #[test]
    fn extracts_urls_bounded_by_binary_noise() {
        // A UTF-16 session-style fragment is not valid ASCII until the URL bytes.
        let mut bytes = vec![0xFF, 0xFE, 0x41, 0x00];
        bytes.extend_from_slice(b"https://open.example/tab");
        bytes.push(0x00);
        bytes.extend_from_slice(&[0x80, 0xFF]);
        assert_eq!(
            extract_urls(&bytes),
            vec!["https://open.example/tab".to_string()]
        );
    }

    #[test]
    fn dedupe_key_ignores_scheme_host_case_and_trailing_slash() {
        assert_eq!(
            dedupe_key("HTTPS://Example.COM/Path/#frag"),
            dedupe_key("https://example.com/Path")
        );
        assert_ne!(
            dedupe_key("https://example.com/Path"),
            dedupe_key("https://example.com/path")
        );
        assert_eq!(display_title("https://www.example.com/a/b"), "example.com");
    }

    #[test]
    fn recent_document_filter_accepts_links_and_skips_launcher() {
        assert!(is_document_candidate("Report.docx.lnk"));
        assert!(is_document_candidate("notes.LNK"));
        assert!(!is_document_candidate("Report.docx"));
        assert!(!is_document_candidate("SnapLauncher.lnk"));
        assert!(!is_document_candidate("snaplauncher-settings.lnk"));
        assert!(!is_document_candidate("snapLauncher.LNK"));
    }

    #[test]
    fn web_url_filter_accepts_only_http_and_https() {
        assert!(is_web_url("http://a.example"));
        assert!(is_web_url("HTTPS://a.example/x"));
        assert!(!is_web_url("https://"));
        assert!(!is_web_url("chrome://settings"));
        assert!(!is_web_url("file:///C:/x"));
    }

    #[test]
    fn unreadable_profile_directories_do_not_panic() {
        let missing = std::env::temp_dir().join("snaplauncher-does-not-exist-profile");
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        collect_bookmarks(&missing, &mut entries, &mut seen);
        collect_tabs(&missing, &mut entries, &mut seen);
        collect_history(&missing, &mut entries, &mut seen);
        assert!(entries.is_empty());
    }
}
