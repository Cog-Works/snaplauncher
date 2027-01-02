//! The worker owns both the path list and its incremental match cache.
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
};

use snap_core::{
    engine::FileSearch,
    frecency::Frecency,
    model::{Item, Section},
};

use crate::app::now_secs;

const MAX_VIEW_ROWS: usize = 200;

enum Request {
    Replace(Vec<std::path::PathBuf>),
    Search {
        generation: u64,
        query: String,
        usage: Frecency,
    },
}

pub struct Searches {
    tx: Sender<Request>,
    generation: Arc<AtomicU64>,
}

impl Searches {
    pub fn spawn(deliver: impl Fn(u64, Vec<Section>) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let current = generation.clone();
        std::thread::spawn(move || {
            let mut index = FileSearch::default();
            let mut paths: Vec<PathBuf> = Vec::new();
            for request in rx {
                match request {
                    Request::Replace(files) => {
                        index = FileSearch::new(files.clone());
                        paths = files;
                    }
                    Request::Search {
                        generation,
                        query,
                        usage,
                    } => {
                        let stale = || current.load(Ordering::Relaxed) != generation;
                        let now = now_secs();
                        let filters = parse_filters(&query);
                        let effective_query = filters.text.clone();
                        let filtered_paths = if filters.is_empty() {
                            None
                        } else {
                            Some(
                                paths
                                    .iter()
                                    .filter(|path| filters.matches(path, now))
                                    .cloned()
                                    .collect::<Vec<_>>(),
                            )
                        };
                        let mut scoped_index;
                        let active_index = if let Some(filtered) = &filtered_paths {
                            scoped_index = FileSearch::new(filtered.clone());
                            &mut scoped_index
                        } else {
                            &mut index
                        };
                        let sections = if effective_query.trim().is_empty() && filters.is_empty() {
                            recent_files(&paths, &usage, now)
                        } else {
                            let Some(mut sections) =
                                active_index.search(&effective_query, &usage, now, stale)
                            else {
                                continue;
                            };
                            let searchable: &[PathBuf] =
                                filtered_paths.as_deref().unwrap_or(&paths);
                            if effective_query.trim().chars().count() >= 3 {
                                let count: usize =
                                    sections.iter().map(|section| section.items.len()).sum();
                                if count < MAX_VIEW_ROWS {
                                    let found = snap_win::files::search_contents(
                                        searchable,
                                        effective_query.trim(),
                                        20,
                                        stale,
                                    );
                                    if stale() {
                                        continue;
                                    }
                                    let mut seen: HashSet<String> = sections
                                        .iter()
                                        .flat_map(|section| {
                                            section.items.iter().map(|item| item.id.clone())
                                        })
                                        .collect();
                                    let mut extra: Vec<Arc<Item>> = Vec::new();
                                    for path in found {
                                        if count + extra.len() >= MAX_VIEW_ROWS {
                                            break;
                                        }
                                        let item = snap_core::engine::file_row(&path);
                                        if seen.insert(item.id.clone()) {
                                            extra.push(Arc::new(item));
                                        }
                                    }
                                    if !extra.is_empty() {
                                        if let Some(section) =
                                            sections.iter_mut().find(|s| s.title == "Files")
                                        {
                                            section.items.extend(extra);
                                        } else {
                                            sections.push(Section {
                                                title: "Files".to_owned(),
                                                items: extra,
                                            });
                                        }
                                    }
                                }
                            }
                            sections
                        };
                        if !stale() {
                            deliver(generation, sections);
                        }
                    }
                }
            }
        });
        Self { tx, generation }
    }

    pub fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::Relaxed) == generation
    }

    pub fn replace(&self, files: Vec<std::path::PathBuf>) -> Result<(), &'static str> {
        self.cancel();
        self.tx
            .send(Request::Replace(files))
            .map_err(|_| "File search stopped")
    }

    pub fn search(&self, query: String, usage: Frecency) -> Result<(), &'static str> {
        let generation = self
            .generation
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        self.tx
            .send(Request::Search {
                generation,
                query,
                usage,
            })
            .map_err(|_| "File search stopped")
    }
}

/// Parsed file filters. The remaining text is fuzzy matched as usual.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Filters {
    text: String,
    extensions: Vec<String>,
    min_size: Option<u64>,
    max_size: Option<u64>,
    modified_within: Option<u64>,
    in_folder: Option<String>,
}

impl Filters {
    fn is_empty(&self) -> bool {
        self.extensions.is_empty()
            && self.min_size.is_none()
            && self.max_size.is_none()
            && self.modified_within.is_none()
            && self.in_folder.is_none()
    }

    fn matches(&self, path: &std::path::Path, now: u64) -> bool {
        if !self.extensions.is_empty() {
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or_default()
                .to_lowercase();
            if !self
                .extensions
                .iter()
                .any(|wanted| wanted == &ext || wanted == "*")
            {
                return false;
            }
        }
        if let Some(folder) = &self.in_folder {
            let lower = path.to_string_lossy().to_lowercase();
            if !lower
                .replace('/', "\\")
                .contains(&folder.to_lowercase().replace('/', "\\"))
            {
                return false;
            }
        }
        if self.min_size.is_some() || self.max_size.is_some() || self.modified_within.is_some() {
            let Ok(meta) = std::fs::metadata(path) else {
                return false;
            };
            let size = meta.len();
            if self.min_size.is_some_and(|min| size < min) {
                return false;
            }
            if self.max_size.is_some_and(|max| size > max) {
                return false;
            }
            if let Some(within) = self.modified_within {
                let Ok(modified) = meta.modified() else {
                    return false;
                };
                let Ok(elapsed) = std::time::SystemTime::now()
                    .duration_since(modified)
                    .map(|d| d.as_secs())
                    .or_else(|_| {
                        modified
                            .duration_since(std::time::SystemTime::now())
                            .map(|_| 0)
                    })
                else {
                    return false;
                };
                let _ = now;
                if elapsed > within {
                    return false;
                }
            }
        }
        true
    }
}

fn parse_size(text: &str) -> Option<u64> {
    let lower = text.trim().to_ascii_lowercase();
    let (digits, multiplier) = if let Some(value) = lower.strip_suffix("gb") {
        (value, 1024 * 1024 * 1024)
    } else if let Some(value) = lower.strip_suffix("mb") {
        (value, 1024 * 1024)
    } else if let Some(value) = lower.strip_suffix("kb") {
        (value, 1024)
    } else if let Some(value) = lower.strip_suffix('g') {
        (value, 1024 * 1024 * 1024)
    } else if let Some(value) = lower.strip_suffix('m') {
        (value, 1024 * 1024)
    } else if let Some(value) = lower.strip_suffix('k') {
        (value, 1024)
    } else if let Some(value) = lower.strip_suffix('b') {
        (value, 1)
    } else {
        (lower.as_str(), 1)
    };
    digits
        .parse::<f64>()
        .ok()
        .map(|n| (n * multiplier as f64) as u64)
}

fn parse_age(text: &str) -> Option<u64> {
    let lower = text.trim().to_ascii_lowercase();
    let (digits, multiplier) = if let Some(value) = lower.strip_suffix("min") {
        (value, 60)
    } else if let Some(value) = lower.strip_suffix('h') {
        (value, 3_600)
    } else if let Some(value) = lower.strip_suffix('d') {
        (value, 86_400)
    } else if let Some(value) = lower.strip_suffix('w') {
        (value, 7 * 86_400)
    } else if let Some(value) = lower.strip_suffix('m') {
        (value, 30 * 86_400)
    } else {
        (lower.strip_suffix('y')?, 365 * 86_400)
    };
    digits
        .trim()
        .parse::<u64>()
        .ok()
        .map(|n| n.saturating_mul(multiplier))
}

fn parse_filters(query: &str) -> Filters {
    let mut filters = Filters::default();
    let mut words = Vec::new();
    for token in query.split_whitespace() {
        let lower = token.to_lowercase();
        if let Some(pattern) = lower.strip_prefix("*.")
            && !pattern.is_empty()
            && !pattern.contains('*')
        {
            filters.extensions.push(pattern.to_owned());
            continue;
        }
        if let Some(ext) = lower.strip_prefix("ext:") {
            let ext = ext.trim_start_matches('.');
            if !ext.is_empty() {
                filters.extensions.push(ext.to_owned());
                continue;
            }
        }
        if let Some(size) = lower.strip_prefix("size:") {
            let (op, value) = if let Some(value) = size.strip_prefix(">=") {
                (">=", value)
            } else if let Some(value) = size.strip_prefix("<=") {
                ("<=", value)
            } else if let Some(value) = size.strip_prefix('>') {
                (">", value)
            } else if let Some(value) = size.strip_prefix('<') {
                ("<", value)
            } else {
                ("=", size)
            };
            if let Some(bytes) = parse_size(value) {
                match op {
                    ">=" | ">" => {
                        let value = if op == ">" {
                            bytes.saturating_add(1)
                        } else {
                            bytes
                        };
                        filters.min_size =
                            Some(filters.min_size.map_or(value, |old| old.max(value)));
                    }
                    "<=" | "<" => {
                        let value = if op == "<" {
                            bytes.saturating_sub(1)
                        } else {
                            bytes
                        };
                        filters.max_size =
                            Some(filters.max_size.map_or(value, |old| old.min(value)));
                    }
                    _ => {
                        filters.min_size = Some(bytes);
                        filters.max_size = Some(bytes);
                    }
                }
                continue;
            }
        }
        if let Some(age) = lower.strip_prefix("modified:") {
            let age = age.trim_start_matches(['<', '=']);
            if let Some(seconds) = parse_age(age) {
                filters.modified_within = Some(
                    filters
                        .modified_within
                        .map_or(seconds, |old| old.min(seconds)),
                );
                continue;
            }
        }
        if let Some(folder) = lower.strip_prefix("in:")
            && !folder.is_empty()
        {
            filters.in_folder = Some(folder.trim_matches(['"', '\'']).to_owned());
            continue;
        }
        words.push(token);
    }
    filters.text = words.join(" ");
    filters
}

/// Empty file queries list recently opened files first, else the index head.
fn recent_files(paths: &[PathBuf], usage: &Frecency, now: u64) -> Vec<Section> {
    let mut scored: Vec<(f64, usize)> = paths
        .iter()
        .enumerate()
        .filter_map(|(index, path)| {
            let id = format!("file:{}", path.to_string_lossy());
            let score = usage.score(&id, now);
            (score > 0.0).then_some((score, index))
        })
        .collect();
    if !scored.is_empty() {
        scored.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let items = scored
            .into_iter()
            .take(MAX_VIEW_ROWS)
            .map(|(_, index)| Arc::new(snap_core::engine::file_row(&paths[index])))
            .collect();
        return vec![Section {
            title: "Recent Files".to_owned(),
            items,
        }];
    }
    let items = paths
        .iter()
        .take(MAX_VIEW_ROWS)
        .map(|path| Arc::new(snap_core::engine::file_row(path)))
        .collect();
    if paths.is_empty() {
        Vec::new()
    } else {
        vec![Section {
            title: "Files".to_owned(),
            items,
        }]
    }
}

impl Drop for Searches {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn content_matches_are_appended_when_the_name_does_not_match() {
        let dir = std::env::temp_dir().join(format!(
            "snaplauncher-filesearch-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.txt");
        std::fs::write(&path, "something uniquelyphrase inside").unwrap();
        let (tx, rx) = mpsc::channel();
        let searches = Searches::spawn(move |id, rows| tx.send((id, rows)).unwrap());
        searches.replace(vec![path]).unwrap();
        searches
            .search("uniquelyphrase".into(), Frecency::default())
            .unwrap();
        let (_, rows) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(rows[0].items[0].title, "notes.txt");
    }

    #[test]
    fn file_filters_parse_extensions_and_size() {
        let parsed = parse_filters("budget *.pdf ext:docx size:>=2mb modified:7d in:Projects");
        assert_eq!(parsed.text, "budget");
        assert_eq!(parsed.extensions, vec!["pdf", "docx"]);
        assert_eq!(parsed.min_size, Some(2 * 1024 * 1024));
        assert_eq!(parsed.modified_within, Some(7 * 86_400));
        assert_eq!(parsed.in_folder.as_deref(), Some("projects"));
    }

    #[test]
    fn file_filters_match_extensions_and_size() {
        let dir =
            std::env::temp_dir().join(format!("snaplauncher-filter-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.pdf");
        let big = dir.join("big.txt");
        std::fs::write(&small, b"x").unwrap();
        std::fs::write(&big, vec![0u8; 4096]).unwrap();
        let filters = parse_filters("*.pdf");
        assert!(filters.matches(&small, 0));
        assert!(!filters.matches(&big, 0));
        let big_filter = parse_filters("size:>1kb");
        assert!(big_filter.matches(&big, 0));
        assert!(!big_filter.matches(&small, 0));
        let folder_filter = parse_filters("in:snaplauncher-filter-test");
        assert!(folder_filter.matches(&small, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_results_cannot_replace_new_index_or_follow_user_out_of_files() {
        let (tx, rx) = mpsc::channel();
        let searches = Searches::spawn(move |id, rows| tx.send((id, rows)).unwrap());
        searches.replace(vec!["old.txt".into()]).unwrap();
        searches.search("old".into(), Frecency::default()).unwrap();
        let (old, _) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        searches.replace(vec!["new.txt".into()]).unwrap();
        searches.search("new".into(), Frecency::default()).unwrap();
        let (new, rows) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(!searches.is_current(old));
        assert!(searches.is_current(new));
        assert_eq!(rows[0].items[0].title, "new.txt");
        searches.cancel();
        assert!(!searches.is_current(new));
    }
}
