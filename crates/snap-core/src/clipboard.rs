//! Clipboard history: text only, newest first, pinned entries kept.
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// One saved piece of plain text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    /// Identifier retained when the same text is copied again.
    pub id: u64,
    /// Full text used for search, preview and paste.
    pub text: Arc<str>,
    /// Unix seconds.
    pub at: u64,
    /// Protected from automatic trimming and bulk clearing.
    pub pinned: bool,
}

/// Deduplicated clipboard entries in reverse copy order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    clips: Vec<Clip>,
    next_id: u64,
}
impl History {
    /// Copying what is already there moves it to the front with its id and
    /// pin. Blank text and text over 1 MB are ignored. Unpinned entries past
    /// `max` are dropped, oldest first. True if anything changed.
    pub fn push(&mut self, text: &str, at: u64, max: usize) -> bool {
        if text.len() > MAX_TEXT_BYTES || text.trim().is_empty() {
            return false;
        }
        if let Some(pos) = self
            .clips
            .iter()
            .position(|clip| clip.text.as_ref() == text)
        {
            if pos == 0 && self.clips[0].at == at && self.clips.len() <= max {
                return false;
            }
            self.clips[..=pos].rotate_right(1);
            self.clips[0].at = at;
            self.trim_to(max);
            return true;
        }
        self.next_id += 1;
        let id = self.next_id;
        self.clips.insert(
            0,
            Clip {
                id,
                text: Arc::from(text),
                at,
                pinned: false,
            },
        );
        self.trim_to(max);
        self.clips.first().is_some_and(|clip| clip.id == id)
    }
    /// Delete an entry by ID, regardless of pin status.
    pub fn remove(&mut self, id: u64) {
        self.clips.retain(|clip| clip.id != id);
    }
    /// Toggle an existing entry's pin without changing its copy time.
    pub fn toggle_pin(&mut self, id: u64) {
        if let Some(clip) = self.clips.iter_mut().find(|clip| clip.id == id) {
            clip.pinned = !clip.pinned;
        }
    }
    /// Keeps pinned entries.
    pub fn clear(&mut self) {
        self.clips.retain(|clip| clip.pinned);
    }
    /// Pinned first, then newest first.
    pub fn iter(&self) -> impl Iterator<Item = &Clip> {
        self.clips
            .iter()
            .filter(|clip| clip.pinned)
            .chain(self.clips.iter().filter(|clip| !clip.pinned))
    }

    fn trim_to(&mut self, max: usize) {
        if self.clips.len() <= max {
            return;
        }
        // A lower limit may evict many entries. Reserve room for pins first.
        let pinned = self.clips.iter().filter(|clip| clip.pinned).count();
        let mut slots = max.saturating_sub(pinned);
        self.clips.retain(|clip| {
            if clip.pinned {
                return true;
            }
            if slots == 0 {
                return false;
            }
            slots -= 1;
            true
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinking_limit_keeps_pins_and_the_newest_unpinned_entries() {
        let mut history = History::default();
        for text in ["first", "second", "third", "fourth", "fifth"] {
            history.push(text, 1, 5);
            if matches!(text, "first" | "third") {
                history.toggle_pin(history.clips[0].id);
            }
        }
        history.push("newest", 2, 3);
        assert!(
            history
                .iter()
                .map(|clip| clip.text.as_ref())
                .eq(["third", "first", "newest"])
        );
        assert!(!history.push("discarded", 3, 0));
        assert!(
            history
                .iter()
                .map(|clip| clip.text.as_ref())
                .eq(["third", "first"])
        );
    }

    #[test]
    fn repeated_notification_keeps_timestamp_and_does_not_request_another_save() {
        let mut history = History::default();
        assert!(history.push("same", 1, 2));
        assert!(!history.push("same", 1, 2));
        assert!(history.push("same", 2, 2));
        assert_eq!(history.iter().next().unwrap().at, 2);
    }

    #[test]
    fn dedupe_pin_limit_and_clear() {
        let mut history = History::default();
        assert!(!history.push("  \n\t", 1, 2));
        assert!(!history.push(&"x".repeat(MAX_TEXT_BYTES + 1), 1, 2));

        assert!(history.push("one", 1, 2));
        assert!(history.push("two", 2, 2));
        let one_id = history
            .iter()
            .find(|clip| clip.text.as_ref() == "one")
            .unwrap()
            .id;
        history.toggle_pin(one_id);
        assert!(history.push("one", 5, 2));
        let clips: Vec<&Clip> = history.iter().collect();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].id, one_id);
        assert_eq!(clips[0].at, 5);
        assert!(clips[0].pinned);

        assert!(history.push("three", 6, 2));
        let texts: Vec<&str> = history.iter().map(|clip| clip.text.as_ref()).collect();
        assert_eq!(texts, vec!["one", "three"]);

        history.toggle_pin(one_id);
        let texts: Vec<&str> = history.iter().map(|clip| clip.text.as_ref()).collect();
        assert_eq!(texts, vec!["three", "one"]);

        history.toggle_pin(one_id);
        history.clear();
        let texts: Vec<&str> = history.iter().map(|clip| clip.text.as_ref()).collect();
        assert_eq!(texts, vec!["one"]);
        let id = history.iter().next().unwrap().id;
        history.remove(id);
        assert_eq!(history.iter().count(), 0);
    }
}
