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
        match self.entries.get(id) {
            Some(entry) if now > entry.at => decay(entry.score, now - entry.at),
            Some(entry) => entry.score,
            None => 0.0,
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

    pub(crate) fn score_file(&self, path: &str, now: u64) -> f64 {
        if self.entries.is_empty() {
            return 0.0;
        }
        let prefix = "file:";
        let total = prefix.len() + path.len();
        if total <= 512 {
            let mut buffer = [0u8; 512];
            buffer[..prefix.len()].copy_from_slice(prefix.as_bytes());
            buffer[prefix.len()..total].copy_from_slice(path.as_bytes());
            if let Ok(id) = std::str::from_utf8(&buffer[..total]) {
                return self.score(id, now);
            }
        }
        self.score(&format!("{prefix}{path}"), now)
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
