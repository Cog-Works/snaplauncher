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
                        let sections = if query.trim().is_empty() {
                            recent_files(&paths, &usage, now)
                        } else {
                            let Some(mut sections) = index.search(&query, &usage, now, stale)
                            else {
                                continue;
                            };
                            if query.trim().chars().count() >= 3 {
                                let count: usize =
                                    sections.iter().map(|section| section.items.len()).sum();
                                if count < MAX_VIEW_ROWS {
                                    let found = snap_win::files::search_contents(
                                        &paths,
                                        query.trim(),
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
