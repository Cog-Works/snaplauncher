//! Script commands: files in the scripts folder, described by Raycast-style
//! header comments (`@raycast.title`, `@raycast.description`, or `@snap.*`).
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const HEADER_BYTES: u64 = 4096;

/// Kind of value a script argument asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArgumentKind {
    /// Free text input.
    #[default]
    Text,
    /// A path to a file.
    File,
    /// A path to a folder.
    Folder,
    /// One of the argument's `options`.
    Select,
    /// A yes/no toggle.
    Checkbox,
    /// A calendar date.
    Date,
}

/// One input a script asks for before it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Argument {
    /// Shown in the search field while this argument is being typed.
    pub placeholder: String,
    /// Whether an empty value may be submitted.
    pub optional: bool,
    /// What kind of value the argument takes.
    #[serde(alias = "type")]
    pub kind: ArgumentKind,
    /// Choices offered when `kind` is `ArgumentKind::Select`.
    pub options: Vec<String>,
}

/// An action a script requests from its output lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputAction {
    /// Put the text on the clipboard.
    Copy(String),
    /// Open a URL or path.
    Open(String),
    /// Show a notification with a title and body.
    Notify {
        /// Notification title.
        title: String,
        /// Notification body.
        body: String,
    },
    /// Run another script by title or path.
    Chain(String),
}

/// A runnable command discovered in the scripts directory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Script {
    /// Script or executable to launch.
    pub path: PathBuf,
    /// `title`, else the file's stem.
    pub title: String,
    /// Optional header description, empty when omitted.
    pub description: String,
    /// Header arguments `@raycast.argumentN` / `@snap.argumentN`, in order.
    pub arguments: Vec<Argument>,
    /// Whether the script's output is shown instead of run silently.
    pub output: bool,
    /// Whether finishing the script shows a notification (`@snap.notify`).
    pub notify: bool,
    /// Extra search terms from `@snap.keywords`.
    pub keywords: Vec<String>,
    /// Optional icon name or path from `@snap.icon`.
    pub icon: Option<String>,
    /// Optional working directory.
    pub working_dir: Option<PathBuf>,
    /// Extra environment variables set before running.
    pub environment: Vec<(String, String)>,
    /// Optional time limit in seconds from `@snap.timeout`.
    pub timeout_seconds: Option<u64>,
    /// Whether the script runs in the background.
    pub background: bool,
    /// Plugin name when the script comes from a plugin.
    pub plugin: Option<String>,
}
/// .ps1 .bat .cmd .py .js .exe directly in `dir`, sorted by title. A missing
/// folder is empty; an unreadable file is skipped. Reads only each file's
/// first 4 KB, and nothing of an .exe.
pub fn discover(dir: &Path) -> Vec<Script> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut scripts = Vec::new();
    let mut bytes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
            continue;
        };
        let executable = ext.eq_ignore_ascii_case("exe");
        if !executable
            && !["ps1", "bat", "cmd", "py", "js"]
                .iter()
                .any(|suffix| ext.eq_ignore_ascii_case(suffix))
        {
            continue;
        }
        // Directory enumeration supplies the type on Windows. Preserve the
        // previous follow-links behavior without reopening every regular file.
        let is_file = match entry.file_type() {
            Ok(kind) if !kind.is_symlink() => kind.is_file(),
            _ => path.is_file(),
        };
        if !is_file {
            continue;
        }
        let header = if executable {
            Header::default()
        } else {
            let Ok(file) = File::open(&path) else {
                continue;
            };
            bytes.clear();
            bytes.reserve(HEADER_BYTES as usize);
            if file.take(HEADER_BYTES).read_to_end(&mut bytes).is_err() {
                continue;
            }
            parse_header(&decode_text(&bytes))
        };
        let title = header.title.unwrap_or_else(|| {
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        scripts.push((
            title.to_lowercase(),
            Script {
                path,
                title,
                description: header.description.unwrap_or_default(),
                arguments: header.arguments,
                keywords: header.keywords,
                icon: header.icon,
                output: header.output,
                notify: header.notify,
                timeout_seconds: header.timeout_seconds,
                background: header.background,
                ..Script::default()
            },
        ));
    }
    scripts.sort_unstable_by(|(a_key, a), (b_key, b)| {
        a_key
            .cmp(b_key)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.path.cmp(&b.path))
    });
    scripts.into_iter().map(|(_, script)| script).collect()
}

fn decode_text(bytes: &[u8]) -> Cow<'_, str> {
    let (data, little_endian) = match bytes {
        [0xff, 0xfe, data @ ..] => (data, true),
        [0xfe, 0xff, data @ ..] => (data, false),
        _ => {
            let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
            return String::from_utf8_lossy(bytes);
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
    Cow::Owned(
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

#[derive(Default)]
struct Header {
    title: Option<String>,
    description: Option<String>,
    arguments: Vec<Argument>,
    output: bool,
    notify: bool,
    background: bool,
    timeout_seconds: Option<u64>,
    icon: Option<String>,
    keywords: Vec<String>,
}

fn argument_value(line: &str) -> Option<(usize, &str)> {
    let line = line.trim();
    for prefix in ["@raycast.argument", "@snap.argument"] {
        let Some(head) = line.get(..prefix.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(prefix) {
            continue;
        }
        let rest = &line[prefix.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            continue;
        }
        let Ok(number) = rest[..digits].parse::<usize>() else {
            continue;
        };
        if !(1..=10).contains(&number) {
            continue;
        }
        let rest = &rest[digits..];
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
        return Some((number, rest));
    }
    None
}

fn parse_header(text: &str) -> Header {
    let mut title = None;
    let mut description = None;
    let mut arguments: [Option<Argument>; 10] = std::array::from_fn(|_| None);
    let mut mode = None;
    let mut timeout = None;
    let mut icon = None;
    let mut keywords: Option<Vec<String>> = None;
    let mut notify = false;
    for line in text.lines() {
        let Some(comment) = comment_body(line) else {
            continue;
        };
        if title.is_none() {
            title = metadata_value(comment, &["@raycast.title", "@snap.title"]).map(str::to_owned);
        }
        if description.is_none() {
            description = metadata_value(comment, &["@raycast.description", "@snap.description"])
                .map(str::to_owned);
        }
        if let Some((number, value)) = argument_value(comment) {
            let slot = &mut arguments[number - 1];
            if slot.is_none() {
                *slot = Some(parse_argument(value, number));
            }
        }
        if mode.is_none() {
            mode = metadata_value(comment, &["@raycast.mode", "@snap.mode"]).map(str::to_owned);
        }
        if timeout.is_none() {
            timeout = metadata_value(comment, &["@snap.timeout"])
                .and_then(|value| value.trim().parse::<u64>().ok())
                .filter(|seconds| *seconds > 0);
        }
        if icon.is_none() {
            icon = metadata_value(comment, &["@snap.icon"]).map(str::to_owned);
        }
        if !notify && let Some(value) = metadata_value(comment, &["@snap.notify"]) {
            let value = value.trim();
            notify = value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("yes")
                || value == "1";
        }
        if keywords.is_none()
            && let Some(value) = metadata_value(comment, &["@snap.keywords"])
        {
            keywords = Some(
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|keyword| !keyword.is_empty())
                    .map(str::to_owned)
                    .collect(),
            );
        }
    }
    let (output, background) = match mode.as_deref().map(str::trim) {
        Some(mode) if mode.eq_ignore_ascii_case("background") => (false, true),
        Some(mode)
            if mode.eq_ignore_ascii_case("fullOutput")
                || mode.eq_ignore_ascii_case("compact")
                || mode.eq_ignore_ascii_case("inline") =>
        {
            (true, false)
        }
        _ => (false, false),
    };
    Header {
        title,
        description,
        arguments: arguments.into_iter().flatten().collect(),
        output,
        notify,
        background,
        timeout_seconds: timeout,
        icon,
        keywords: keywords.unwrap_or_default(),
    }
}

/// Read `::copy::`, `::open::`, `::notify::title::body` and `::chain::`
/// markers from script output. Malformed lines are ignored.
pub fn parse_output_actions(text: &str) -> Vec<OutputAction> {
    let mut actions = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("::copy::") {
            if !rest.trim().is_empty() {
                actions.push(OutputAction::Copy(rest.to_owned()));
            }
        } else if let Some(rest) = line.strip_prefix("::open::") {
            if !rest.trim().is_empty() {
                actions.push(OutputAction::Open(rest.to_owned()));
            }
        } else if let Some(rest) = line.strip_prefix("::notify::") {
            if let Some((title, body)) = rest.split_once("::") {
                let title = title.trim();
                let body = body.trim();
                if !title.is_empty() && !body.is_empty() {
                    actions.push(OutputAction::Notify {
                        title: title.to_owned(),
                        body: body.to_owned(),
                    });
                }
            }
        } else if let Some(rest) = line.strip_prefix("::chain::") {
            let target = rest.trim();
            if !target.is_empty() {
                actions.push(OutputAction::Chain(target.to_owned()));
            }
        }
    }
    actions
}

fn parse_argument(value: &str, number: usize) -> Argument {
    let fallback = format!("Argument {number}");
    if let Some(map) = serde_json::from_str::<serde_json::Value>(value)
        .ok()
        .and_then(|value| match value {
            serde_json::Value::Object(map) => Some(map),
            _ => None,
        })
    {
        let placeholder = map
            .get("placeholder")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|placeholder| !placeholder.is_empty())
            .map_or(fallback, str::to_owned);
        let optional = map
            .get("optional")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let kind = map
            .get("type")
            .or_else(|| map.get("kind"))
            .and_then(serde_json::Value::as_str)
            .and_then(parse_argument_kind)
            .unwrap_or_default();
        let options = if kind == ArgumentKind::Select {
            map.get("options")
                .and_then(serde_json::Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        return Argument {
            placeholder,
            optional,
            kind,
            options,
        };
    }
    let placeholder = value.trim();
    Argument {
        placeholder: if placeholder.is_empty() {
            fallback
        } else {
            placeholder.to_owned()
        },
        optional: false,
        ..Argument::default()
    }
}

fn parse_argument_kind(value: &str) -> Option<ArgumentKind> {
    let value = value.trim();
    [
        ArgumentKind::Text,
        ArgumentKind::File,
        ArgumentKind::Folder,
        ArgumentKind::Select,
        ArgumentKind::Checkbox,
        ArgumentKind::Date,
    ]
    .into_iter()
    .find(|kind| {
        let name = match kind {
            ArgumentKind::Text => "text",
            ArgumentKind::File => "file",
            ArgumentKind::Folder => "folder",
            ArgumentKind::Select => "select",
            ArgumentKind::Checkbox => "checkbox",
            ArgumentKind::Date => "date",
        };
        value.eq_ignore_ascii_case(name)
    })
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
    fn mixed_case_extensions_and_utf16_headers_sort_by_title_then_path() {
        let dir = temp_dir();
        fs::create_dir_all(dir.join("ignored.Py")).unwrap();
        let header: Vec<u8> = "\u{feff}# @snap.title Run\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        fs::write(dir.join("b.Ps1"), header).unwrap();
        fs::write(dir.join("a.JS"), "\u{feff}// @snap.title Run\n").unwrap();
        fs::write(dir.join("run.ExE"), []).unwrap();
        let scripts = discover(&dir);
        fs::remove_dir_all(dir).unwrap();
        let names = scripts
            .iter()
            .map(|script| script.path.file_name().unwrap().to_str().unwrap());
        assert!(names.eq(["a.JS", "b.Ps1", "run.ExE"]));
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

    #[test]
    fn header_arguments_and_mode_are_read_after_title_and_description() {
        let header = parse_header(
            "# @snap.title Run\n\
             # @snap.description Does things\n\
             # @raycast.argument1 {\"placeholder\": \"Project\", \"optional\": true}\n\
             # @raycast.argument2 plain text\n\
             # @snap.argument3 {\"placeholder\": \"\"}\n\
             # @raycast.mode fullOutput\n",
        );
        assert_eq!(header.title.as_deref(), Some("Run"));
        assert_eq!(header.description.as_deref(), Some("Does things"));
        assert_eq!(
            header.arguments,
            vec![
                Argument {
                    placeholder: "Project".to_owned(),
                    optional: true,
                    ..Argument::default()
                },
                Argument {
                    placeholder: "plain text".to_owned(),
                    optional: false,
                    ..Argument::default()
                },
                Argument {
                    placeholder: "Argument 3".to_owned(),
                    optional: false,
                    ..Argument::default()
                },
            ]
        );
        assert!(header.output);

        let header = parse_header("# @snap.title Quiet\n# @snap.mode silent\n");
        assert_eq!(header.title.as_deref(), Some("Quiet"));
        assert!(header.arguments.is_empty());
        assert!(!header.output);
    }

    #[test]
    fn header_without_arguments_or_mode_keeps_the_old_shape() {
        let header = parse_header("# @snap.title Plain\n# @snap.description Just a script\n");
        assert_eq!(header.title.as_deref(), Some("Plain"));
        assert_eq!(header.description.as_deref(), Some("Just a script"));
        assert!(header.arguments.is_empty());
        assert!(!header.output);
        assert!(!header.background);
        assert_eq!(header.timeout_seconds, None);
        assert_eq!(header.icon, None);
        assert!(header.keywords.is_empty());
    }

    #[test]
    fn arguments_with_any_positive_number_are_sorted_and_capped_at_ten() {
        let header = parse_header(
            "# @snap.argument9 {\"placeholder\": \"Last\", \"optional\": true}\n\
             # @raycast.argument2 Plain\n\
             # @snap.argument5 {\"placeholder\": \"\"}\n\
             # @snap.argument11 ignored\n\
             # @raycast.argument0 ignored\n\
             # @snap.argument2 Later duplicate\n",
        );
        assert_eq!(
            header.arguments,
            vec![
                Argument {
                    placeholder: "Plain".to_owned(),
                    optional: false,
                    ..Argument::default()
                },
                Argument {
                    placeholder: "Argument 5".to_owned(),
                    optional: false,
                    ..Argument::default()
                },
                Argument {
                    placeholder: "Last".to_owned(),
                    optional: true,
                    ..Argument::default()
                },
            ]
        );
    }

    #[test]
    fn background_mode_timeout_icon_and_keywords_are_read() {
        let header = parse_header(
            "# @snap.title Bg\n\
             # @snap.mode background\n\
             # @snap.timeout 30\n\
             # @snap.timeout 0\n\
             # @snap.icon terminal\n\
             # @snap.keywords one, two ,, three\n",
        );
        assert_eq!(header.title.as_deref(), Some("Bg"));
        assert!(header.background);
        assert!(!header.output);
        assert_eq!(header.timeout_seconds, Some(30));
        assert_eq!(header.icon.as_deref(), Some("terminal"));
        assert_eq!(header.keywords, vec!["one", "two", "three"]);

        let header = parse_header("# @snap.timeout 0\n# @snap.mode fullOutput\n");
        assert_eq!(header.timeout_seconds, None);
        assert!(header.output);
        assert!(!header.background);
        assert!(!header.notify);
    }

    #[test]
    fn typed_arguments_parse_type_kind_options_and_fall_back_to_text() {
        let header = parse_header(
            "# @snap.argument1 {\"placeholder\": \"Pick\", \"type\": \"select\", \"options\": [\"One\", \"Two\", 3]}\n\
             # @snap.argument2 {\"placeholder\": \"File\", \"kind\": \"FILE\"}\n\
             # @snap.argument3 {\"placeholder\": \"Bogus\", \"type\": \"nope\", \"options\": [\"Ignored\"]}\n\
             # @snap.argument4 {\"placeholder\": \"Date\", \"type\": \"date\"}\n\
             # @snap.argument5 {\"placeholder\": \"Check\", \"type\": \"checkbox\"}\n\
             # @snap.argument6 {\"placeholder\": \"Dir\", \"type\": \"folder\"}\n\
             # @snap.argument7 plain\n",
        );
        assert_eq!(
            header.arguments,
            vec![
                Argument {
                    placeholder: "Pick".to_owned(),
                    optional: false,
                    kind: ArgumentKind::Select,
                    options: vec!["One".to_owned(), "Two".to_owned()],
                },
                Argument {
                    placeholder: "File".to_owned(),
                    kind: ArgumentKind::File,
                    ..Argument::default()
                },
                Argument {
                    placeholder: "Bogus".to_owned(),
                    ..Argument::default()
                },
                Argument {
                    placeholder: "Date".to_owned(),
                    kind: ArgumentKind::Date,
                    ..Argument::default()
                },
                Argument {
                    placeholder: "Check".to_owned(),
                    kind: ArgumentKind::Checkbox,
                    ..Argument::default()
                },
                Argument {
                    placeholder: "Dir".to_owned(),
                    kind: ArgumentKind::Folder,
                    ..Argument::default()
                },
                Argument {
                    placeholder: "plain".to_owned(),
                    ..Argument::default()
                },
            ]
        );
    }

    #[test]
    fn notify_header_sets_notify_flag() {
        let header = parse_header("# @snap.title Ping\n# @snap.notify true\n");
        assert!(header.notify);
        let header = parse_header("# @snap.title Ping\n# @snap.notify\n");
        assert!(!header.notify);
        let header = parse_header("# @snap.title Ping\n# @snap.notify false\n");
        assert!(!header.notify);
    }

    #[test]
    fn output_actions_are_read_from_line_markers() {
        let text = "hello\n\
                    ::copy::copied text\n\
                    ::open::https://example.com\n\
                    ::notify::Build done::All green\n\
                    ::chain::Deploy\n\
                    ::notify::missing body\n\
                    ::copy::\n\
                    ::open::   \n\
                    ::chain::\n\
                    ::unknown::thing\n";
        assert_eq!(
            parse_output_actions(text),
            vec![
                OutputAction::Copy("copied text".to_owned()),
                OutputAction::Open("https://example.com".to_owned()),
                OutputAction::Notify {
                    title: "Build done".to_owned(),
                    body: "All green".to_owned(),
                },
                OutputAction::Chain("Deploy".to_owned()),
            ]
        );
        assert!(parse_output_actions("nothing here").is_empty());
    }
}
