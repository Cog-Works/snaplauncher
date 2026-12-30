//! The worker owns both the path list and its incremental match cache.
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{self, Sender},
};

use snap_core::{engine::FileSearch, frecency::Frecency, model::Section};

use crate::app::now_secs;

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
            for request in rx {
                match request {
                    Request::Replace(files) => index = FileSearch::new(files),
                    Request::Search {
                        generation,
                        query,
                        usage,
                    } => {
                        let stale = || current.load(Ordering::Relaxed) != generation;
                        if let Some(results) = index.search(&query, &usage, now_secs(), stale)
                            && !stale()
                        {
                            deliver(generation, results);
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
