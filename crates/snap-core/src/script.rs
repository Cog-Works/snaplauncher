//! Script commands: files in the scripts folder, described by Raycast-style
//! header comments (`@raycast.title`, `@raycast.description`, or `@snap.*`).
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const HEADER_BYTES: u64 = 4096;

/// A runnable command discovered in the scripts directory.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    /// Script or executable to launch.
    pub path: PathBuf,
    /// `title`, else the file's stem.
    pub title: String,
    /// Optional header description, empty when omitted.
    pub description: String,
}
/// .ps1 .bat .cmd .py .js .exe directly in `dir`, sorted by title. A missing
/// folder is empty; an unreadable file is skipped. Reads only each file's
/// first 4 KB, and nothing of an .exe.
pub fn discover(dir: &Path) -> Vec<Script> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut scripts = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
            continue;
        };
        let ext = ext.to_ascii_lowercase();
        if !matches!(ext.as_str(), "ps1" | "bat" | "cmd" | "py" | "js" | "exe") {
            continue;
        }
        let stem = path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if ext == "exe" {
            scripts.push(Script {
                path,
                title: stem,
                description: String::new(),
            });
            continue;
        }
        let mut bytes = Vec::with_capacity(HEADER_BYTES as usize);
        let Ok(file) = File::open(&path) else {
            continue;
        };
        if file.take(HEADER_BYTES).read_to_end(&mut bytes).is_err() {
            continue;
        }
        let text = decode_text(&bytes);
        let (title, description) = parse_header(&text);
        scripts.push(Script {
            path,
            title: title.filter(|value| !value.is_empty()).unwrap_or(stem),
            description: description.unwrap_or_default(),
        });
    }
    scripts.sort_by_cached_key(|script| {
        (
            script.title.to_lowercase(),
            script.title.clone(),
            script.path.clone(),
        )
    });
    scripts
}

fn decode_text(bytes: &[u8]) -> String {
    let (data, little_endian) = match bytes {
        [0xff, 0xfe, data @ ..] => (data, true),
        [0xfe, 0xff, data @ ..] => (data, false),
        _ => {
            let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
            return String::from_utf8_lossy(bytes).into_owned();
        }
    };
    // A bounded header read may end halfway through a UTF-16 unit.
    let (pairs, _) = data.as_chunks::<2>();
    let units = pairs.iter().map(|&pair| {
        if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn parse_header(text: &str) -> (Option<String>, Option<String>) {
    let mut title = None;
    let mut description = None;
    for line in text.lines() {
        let Some(comment) = comment_body(line) else {
            break;
        };
        if title.is_none() {
            title = metadata_value(comment, &["@raycast.title", "@snap.title"]).map(str::to_owned);
        }
        if description.is_none() {
            description = metadata_value(comment, &["@raycast.description", "@snap.description"])
                .map(str::to_owned);
        }
    }
    (title, description)
}

fn comment_body(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Some("");
    }
    if trimmed.starts_with("#!") {
        return Some("");
    }
    if let Some(rest) = trimmed.strip_prefix("/*") {
        let rest = rest.trim_start_matches('*').trim();
        return Some(rest.strip_suffix("*/").unwrap_or(rest).trim());
    }
    if let Some(rest) = trimmed.strip_prefix("//") {
        return Some(rest.trim_start_matches('/').trim());
    }
    if let Some(rest) = trimmed.strip_prefix('#') {
        return Some(rest.trim_start_matches('#').trim());
    }
    if let Some(rest) = trimmed.strip_prefix('*') {
        let rest = rest.trim_start_matches('*').trim();
        return Some(rest.strip_suffix("*/").unwrap_or(rest).trim());
    }
    if let Some(rest) = trimmed.strip_prefix("::") {
        return Some(rest.trim());
    }
    if let Some((prefix, rest)) = trimmed.split_at_checked(3)
        && prefix.eq_ignore_ascii_case("rem")
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return Some(rest.trim());
    }
    None
}

fn metadata_value<'a>(line: &'a str, keys: &[&str]) -> Option<&'a str> {
    let line = line.trim();
    for key in keys {
        let Some(prefix) = line.get(..key.len()) else {
            continue;
        };
        if !prefix.eq_ignore_ascii_case(key) {
            continue;
        }
        let rest = &line[key.len()..];
        if rest
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
        {
            continue;
        }
        let rest = rest.strip_prefix(':').unwrap_or(rest).trim();
        if rest.is_empty() {
            return None;
        }
        return Some(rest);
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let id = TEST_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("snap-core-script-{}-{id}", std::process::id()))
    }

    #[test]
    fn discovers_and_parses_headers() {
        let dir = temp_dir();
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(
            dir.join("a.ps1"),
            "# @snap.title Alpha\n# @snap.description First\nWrite-Host hi\n",
        )
        .unwrap();
        fs::write(
            dir.join("b.py"),
            "# @raycast.title Beta\n# @raycast.description Second\nprint('hi')\n",
        )
        .unwrap();
        fs::write(
            dir.join("c.js"),
            "/**\n * @raycast.title Gamma\n * @raycast.description Third\n */\nconsole.log('@raycast.title Fake');\n",
        )
        .unwrap();
        fs::write(
            dir.join("d.cmd"),
            ":: @raycast.title Delta\r\n:: @raycast.description Fourth\r\n@echo off\r\n",
        )
        .unwrap();
        fs::write(dir.join("e.exe"), [0xff, 0x00, 0xfe, 0x01]).unwrap();
        fs::write(dir.join("noheader.bat"), "echo hi\n").unwrap();
        fs::write(
            dir.join("single.js"),
            "/* @raycast.title Single */\n// @raycast.description Single Desc\n",
        )
        .unwrap();
        fs::write(dir.join("ignored.txt"), "# @raycast.title Ignored\n").unwrap();
        fs::write(dir.join("sub/inside.py"), "# @raycast.title Inside\n").unwrap();

        let scripts = discover(&dir);
        let titles: Vec<&str> = scripts.iter().map(|script| script.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["Alpha", "Beta", "Delta", "e", "Gamma", "noheader", "Single"]
        );
        let by_title = |title: &str| scripts.iter().find(|script| script.title == title).unwrap();
        assert_eq!(by_title("Alpha").description, "First");
        assert_eq!(by_title("Beta").description, "Second");
        assert_eq!(by_title("Gamma").description, "Third");
        assert_eq!(by_title("Delta").description, "Fourth");
        assert_eq!(by_title("Single").description, "Single Desc");
        assert_eq!(by_title("e").description, "");
        assert_eq!(by_title("noheader").description, "");
        assert!(discover(&dir.join("missing")).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
