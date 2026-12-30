//! Clipboard history: text only, newest first, pinned entries kept.
use serde::{Deserialize, Serialize};

const MAX_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: u64,
    pub text: String,
    /// Unix seconds.
    pub at: u64,
    pub pinned: bool,
}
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
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return false;
        }
        if let Some(pos) = self.clips.iter().position(|clip| clip.text == text) {
            let mut clip = self.clips.remove(pos);
            clip.at = at;
            self.clips.insert(0, clip);
            self.trim_to(max);
            return true;
        }
        self.next_id += 1;
        let id = self.next_id;
        self.clips.insert(0, Clip { id, text: text.to_owned(), at, pinned: false });
        self.trim_to(max);
        self.clips.iter().any(|clip| clip.id == id)
    }
    pub fn remove(&mut self, id: u64) {
        self.clips.retain(|clip| clip.id != id);
    }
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
        while self.clips.len() > max {
            let Some(pos) = self.clips.iter().rposition(|clip| !clip.pinned) else {
                break;
            };
            self.clips.remove(pos);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedupe_pin_limit_and_clear() {
        let mut history = History::default();
        assert!(!history.push("  \n\t", 1, 2));
        assert!(!history.push(&"x".repeat(MAX_TEXT_BYTES + 1), 1, 2));

        assert!(history.push("one", 1, 2));
        assert!(history.push("two", 2, 2));
        let one_id = history.iter().find(|clip| clip.text == "one").unwrap().id;
        history.toggle_pin(one_id);
        assert!(history.push("one", 5, 2));
        let clips: Vec<&Clip> = history.iter().collect();
        assert_eq!(clips.len(), 2);
        assert_eq!(clips[0].id, one_id);
        assert_eq!(clips[0].at, 5);
        assert!(clips[0].pinned);

        assert!(history.push("three", 6, 2));
        let texts: Vec<&str> = history.iter().map(|clip| clip.text.as_str()).collect();
        assert_eq!(texts, vec!["one", "three"]);

        history.toggle_pin(one_id);
        let texts: Vec<&str> = history.iter().map(|clip| clip.text.as_str()).collect();
        assert_eq!(texts, vec!["three", "one"]);

        history.toggle_pin(one_id);
        history.clear();
        let texts: Vec<&str> = history.iter().map(|clip| clip.text.as_str()).collect();
        assert_eq!(texts, vec!["one"]);
        let id = history.iter().next().unwrap().id;
        history.remove(id);
        assert_eq!(history.iter().count(), 0);
    }
}
