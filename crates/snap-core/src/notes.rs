//! Quick notes saved from the launcher.
use serde::{Deserialize, Serialize};

/// One short note.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Stable identifier.
    pub id: u64,
    /// Note text.
    pub text: String,
    /// Creation time, Unix seconds.
    pub created_at: u64,
}

/// Stored quick notes, newest first, with monotonically increasing ids.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Notes {
    /// Stored notes, newest first.
    pub notes: Vec<Note>,
    next_id: u64,
}

impl Notes {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stored notes, newest first.
    pub fn list(&self) -> &[Note] {
        &self.notes
    }

    /// Add a non-blank note at the front and return its id. Blank text is
    /// ignored.
    pub fn add(&mut self, text: &str, created_at: u64) -> Option<u64> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let id = self.next_id();
        self.next_id = id;
        self.notes.insert(
            0,
            Note {
                id,
                text: text.to_owned(),
                created_at,
            },
        );
        Some(id)
    }

    /// Remove the note with `id`. True when a note was removed.
    pub fn delete(&mut self, id: u64) -> bool {
        let len = self.notes.len();
        self.notes.retain(|note| note.id != id);
        self.notes.len() != len
    }

    /// The note with `id`, when it exists.
    pub fn get(&self, id: u64) -> Option<&Note> {
        self.notes.iter().find(|note| note.id == id)
    }

    /// The id the next added note will receive.
    pub fn next_id(&self) -> u64 {
        let highest = self.notes.iter().map(|note| note.id).max().unwrap_or(0);
        self.next_id.max(highest) + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_add_list_delete_with_unique_ids() {
        let mut notes = Notes::default();
        assert_eq!(notes.add("   ", 1), None);
        let first = notes.add("  first  ", 10).unwrap();
        let second = notes.add("second", 20).unwrap();
        assert_ne!(first, second);
        assert_eq!(notes.list().len(), 2);
        assert_eq!(notes.list()[0].text, "second");
        assert_eq!(notes.get(first).unwrap().text, "first");
        assert!(notes.delete(first));
        assert!(!notes.delete(first));
        assert_eq!(notes.list().len(), 1);
        let third = notes.add("third", 30).unwrap();
        assert!(third > second, "ids are never reused");
    }

    #[test]
    fn notes_from_old_json_continue_after_the_highest_id() {
        let mut notes: Notes =
            serde_json::from_str(r#"{"notes":[{"id":7,"text":"old","created_at":1}]}"#).unwrap();
        assert_eq!(notes.add("new", 2), Some(8));
    }
}
