//! What the user runs, weighted by how often and how lately.
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};

const HALF_LIFE: f64 = 7.0 * 86_400.0;
const PRUNE_BELOW: f64 = 0.01;

/// Exponentially decayed use counts with a 7-day half-life.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Frecency {
    entries: Arc<HashMap<String, Entry>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    score: f64,
    /// Unix seconds `score` was last brought up to.
    at: u64,
}
impl Entry {
    fn score_at(&self, now: u64) -> f64 {
        decay(self.score, now.saturating_sub(self.at))
    }
}

impl Frecency {
    /// Count a use of `id` at `now` (Unix seconds).
    pub fn record(&mut self, id: &str, now: u64) {
        let entries = Arc::make_mut(&mut self.entries);
        let Some(entry) = entries.get_mut(id) else {
            entries.insert(
                id.to_owned(),
                Entry {
                    score: 1.0,
                    at: now,
                },
            );
            return;
        };
        if now > entry.at {
            entry.score = decay(entry.score, now - entry.at);
            entry.at = now;
        }
        entry.score += 1.0;
    }
    /// 0.0 for what was never run.
    pub fn score(&self, id: &str, now: u64) -> f64 {
        self.entries
            .get(id)
            .map_or(0.0, |entry| entry.score_at(now))
    }
    /// Merges another frecency table. Each entry keeps the higher score and
    /// the newer timestamp.
    pub fn merge(&mut self, other: &Frecency) {
        if other.entries.is_empty() {
            return;
        }
        let entries = Arc::make_mut(&mut self.entries);
        for (id, incoming) in other.entries.iter() {
            match entries.get_mut(id) {
                Some(entry) => {
                    if incoming.score > entry.score {
                        entry.score = incoming.score;
                    }
                    if incoming.at > entry.at {
                        entry.at = incoming.at;
                    }
                }
                None => {
                    entries.insert(id.clone(), incoming.clone());
                }
            }
        }
    }
    /// Drops entries decayed below 0.01, so the file stays bounded.
    pub fn prune(&mut self, now: u64) {
        Arc::make_mut(&mut self.entries).retain(|_, entry| {
            if now > entry.at {
                entry.score = decay(entry.score, now - entry.at);
                entry.at = now;
            }
            entry.score >= PRUNE_BELOW
        });
    }

    /// Borrow paths directly from history instead of constructing "file:…" for
    /// every candidate. A cancelled or empty search never builds the lookup.
    pub(crate) fn file_scorer(&self, now: u64) -> impl Fn(&str) -> f64 + '_ {
        let scores = std::cell::LazyCell::new(move || {
            self.entries
                .iter()
                .filter_map(|(id, entry)| {
                    let path = id.strip_prefix("file:")?;
                    Some((path, entry.score_at(now)))
                })
                .collect::<HashMap<_, _>>()
        });
        move |path| scores.get(path).copied().unwrap_or(0.0)
    }

    /// The lengths of the file paths in use: a path of another length needs no lookup.
    pub(crate) fn file_lengths(&self) -> Lengths {
        let mut lengths = Lengths([0; 4]);
        for id in self.entries.keys() {
            if let Some(path) = id.strip_prefix("file:") {
                lengths.0[path.len() / 64 % 4] |= 1 << (path.len() % 64);
            }
        }
        lengths
    }
}

/// A set of lengths, modulo 256.
pub(crate) struct Lengths([u64; 4]);
impl Lengths {
    pub(crate) fn contains(&self, len: usize) -> bool {
        self.0[len / 64 % 4] & (1 << (len % 64)) != 0
    }
}

fn decay(score: f64, elapsed: u64) -> f64 {
    if elapsed == 0 || score == 0.0 {
        return score;
    }
    score * 0.5_f64.powf(elapsed as f64 / HALF_LIFE)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decays_with_seven_day_half_life() {
        let mut frecency = Frecency::default();
        assert_eq!(frecency.score("app:x", 0), 0.0);
        frecency.record("app:x", 0);
        assert!((frecency.score("app:x", 0) - 1.0).abs() < 1e-9);
        let week = 7 * 86_400;
        assert!((frecency.score("app:x", week) - 0.5).abs() < 1e-9);
        assert!((frecency.score("app:x", 2 * week) - 0.25).abs() < 1e-9);
        frecency.record("app:x", week);
        assert!((frecency.score("app:x", week) - 1.5).abs() < 1e-9);
        assert!((frecency.score("app:x", 2 * week) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn file_score_preserves_long_unicode_paths_without_leaking_into_the_next_match() {
        let mut history = Frecency::default();
        let path = "目录/".repeat(200);
        history.record(&format!("file:{path}"), 0);
        history.record("file:x", 604800);
        let score = history.file_scorer(604800);
        assert_eq!(score(&path), 0.5);
        assert_eq!(score("x"), 1.0);
        assert_eq!(score("unseen"), 0.0);
    }

    #[test]
    fn merge_keeps_higher_scores_and_newer_timestamps() {
        let mut left = Frecency::default();
        left.record("shared", 100);
        left.record("shared", 100);
        left.record("left", 10);
        let mut right = Frecency::default();
        right.record("shared", 200);
        right.record("right", 50);
        right.record("right", 50);
        left.merge(&right);
        assert_eq!(left.score("shared", 200), 2.0, "max score kept as is");
        assert_eq!(left.entries.get("shared").map(|entry| entry.at), Some(200));
        assert!((left.score("left", 10) - 1.0).abs() < 1e-9);
        assert!((left.score("right", 50) - 2.0).abs() < 1e-9);
        assert_eq!(left.score("unseen", 50), 0.0);
    }

    #[test]
    fn prune_drops_tiny_entries() {
        let mut frecency = Frecency::default();
        frecency.record("fresh", 0);
        for _ in 0..20 {
            frecency.record("old", 0);
        }
        let ten_weeks = 10 * 7 * 86_400u64;
        frecency.prune(ten_weeks);
        assert_eq!(frecency.score("fresh", ten_weeks), 0.0);
        assert!(!frecency.entries.contains_key("fresh"));
        assert!(frecency.entries.contains_key("old"));
        assert!((frecency.score("old", ten_weeks) - 20.0 / 1024.0).abs() < 1e-9);
    }
}
