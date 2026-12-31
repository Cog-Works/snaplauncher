//! Clipboard history: text and images, newest first, pinned entries kept.
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

use crate::fuzzy;

/// Maximum UTF-8 byte length admitted to clipboard history.
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
/// Total size of unpinned images kept in clipboard history.
pub const MAX_IMAGE_BYTES: u64 = 200 * 1024 * 1024;
// Larger clips use the streaming matcher rather than retaining a second large string.
const MAX_FOLD_BYTES: usize = 64 * 1024;

/// A saved clipboard image stored as a file beside the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipImage {
    /// File name inside the clips folder.
    pub file: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// File size in bytes.
    pub bytes: u64,
}

/// One saved piece of plain text, or an image whose text is empty.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Clip {
    /// Identifier retained when the same content is copied again.
    pub id: u64,
    text: Arc<str>,
    #[serde(skip)]
    summary: OnceLock<Summary>,
    #[serde(skip)]
    folded: OnceLock<Arc<String>>,
    /// Unix seconds.
    pub at: u64,
    /// Protected from automatic trimming and bulk clearing.
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image: Option<ClipImage>,
}

#[derive(Clone, Debug)]
struct Summary {
    title: Arc<str>,
    chars: usize,
}

impl PartialEq for Clip {
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.at, self.pinned, &self.text, &self.image)
            == (other.id, other.at, other.pinned, &other.text, &other.image)
    }
}

impl Clip {
    /// Original, unmodified text for preview and paste.
    pub fn text(&self) -> &Arc<str> {
        &self.text
    }

    /// The image this clip holds, if any.
    pub fn image(&self) -> Option<&ClipImage> {
        self.image.as_ref()
    }

    fn summary(&self) -> &Summary {
        self.summary.get_or_init(|| {
            let line = self
                .text
                .trim_start()
                .lines()
                .next()
                .unwrap_or_default()
                .trim_end();
            let end = line.char_indices().nth(100).map_or(line.len(), |(i, _)| i);
            Summary {
                title: Arc::from(&line[..end]),
                chars: self.text.chars().count(),
            }
        })
    }

    /// Number of Unicode scalar values in the full clipboard text.
    pub fn char_count(&self) -> usize {
        self.summary().chars
    }

    pub(crate) fn title(&self) -> &str {
        &self.summary().title
    }

    pub(crate) fn matches(&self, query: &fuzzy::Query<'_>, folded: &str) -> bool {
        if folded.is_empty() {
            return true;
        }
        if let Some(image) = &self.image {
            let text = format!("image picture screenshot {}x{}", image.width, image.height);
            return query.contains_ascii(&text);
        }
        if !(128..=MAX_FOLD_BYTES).contains(&self.text.len()) {
            return query.contains(&self.text);
        }
        if let Some(text) = self.folded.get() {
            return text.contains(folded);
        }
        // A title hit shouldn't fold or even scan a whole multi-line clip.
        let prefix = &self.text[..self.text.floor_char_boundary(128)];
        if query.contains(prefix) {
            return true;
        }
        if self.text.is_ascii() {
            return query.contains_ascii(&self.text);
        }
        self.folded
            .get_or_init(|| {
                let mut text = String::with_capacity(self.text.len());
                text.extend(self.text.chars().filter_map(fuzzy::fold_char));
                Arc::new(text)
            })
            .contains(folded)
    }
}

/// Deduplicated clipboard entries in reverse copy order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    clips: Arc<Vec<Clip>>,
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
            .position(|clip| clip.image.is_none() && clip.text.as_ref() == text)
        {
            let moved = pos != 0 || self.clips[0].at != at;
            if moved {
                let clips = Arc::make_mut(&mut self.clips);
                clips[..=pos].rotate_right(1);
                clips[0].at = at;
            }
            let trimmed = self.trim_to(max);
            let images = self.trim_images();
            return trimmed || images || moved;
        }
        if self.clips.len() >= max {
            // Make room before inserting so a full buffer never doubles its capacity.
            let trimmed = self.trim_to(max.saturating_sub(1));
            let images = self.trim_images();
            if self.clips.len() >= max {
                return trimmed || images;
            }
        }
        self.next_id += 1;
        let id = self.next_id;
        Arc::make_mut(&mut self.clips).insert(
            0,
            Clip {
                id,
                text: Arc::from(text),
                summary: OnceLock::new(),
                folded: OnceLock::new(),
                at,
                pinned: false,
                image: None,
            },
        );
        self.trim_images();
        true
    }
    /// Add an image clip, moving a clip with the same file to the front with
    /// its id and pin. Unpinned entries past `max` and unpinned images over
    /// 200 MiB are dropped, oldest first. True if anything changed.
    pub fn push_image(&mut self, image: ClipImage, at: u64, max: usize) -> bool {
        if let Some(pos) = self.clips.iter().position(|clip| {
            clip.image
                .as_ref()
                .is_some_and(|existing| existing.file == image.file)
        }) {
            let moved = pos != 0 || self.clips[0].at != at;
            if moved {
                let clips = Arc::make_mut(&mut self.clips);
                clips[..=pos].rotate_right(1);
                clips[0].at = at;
            }
            let trimmed = self.trim_to(max);
            let images = self.trim_images();
            return trimmed || images || moved;
        }
        if self.clips.len() >= max {
            let trimmed = self.trim_to(max.saturating_sub(1));
            let images = self.trim_images();
            if self.clips.len() >= max {
                return trimmed || images;
            }
        }
        self.next_id += 1;
        let id = self.next_id;
        Arc::make_mut(&mut self.clips).insert(
            0,
            Clip {
                id,
                text: Arc::from(""),
                summary: OnceLock::new(),
                folded: OnceLock::new(),
                at,
                pinned: false,
                image: Some(image),
            },
        );
        self.trim_images();
        true
    }
    /// Image clips in the same order as [`History::iter`].
    pub fn images(&self) -> impl Iterator<Item = &Clip> {
        self.iter().filter(|clip| clip.image.is_some())
    }
    /// Delete an entry by ID, regardless of pin status.
    pub fn remove(&mut self, id: u64) {
        Arc::make_mut(&mut self.clips).retain(|clip| clip.id != id);
    }
    /// Toggle an existing entry's pin without changing its copy time.
    pub fn toggle_pin(&mut self, id: u64) {
        if let Some(clip) = Arc::make_mut(&mut self.clips)
            .iter_mut()
            .find(|clip| clip.id == id)
        {
            clip.pinned = !clip.pinned;
        }
    }
    /// Remove only unpinned entries. Returns whether a new snapshot is needed.
    pub fn clear(&mut self) -> bool {
        if self.clips.iter().all(|clip| clip.pinned) {
            return false;
        }
        Arc::make_mut(&mut self.clips).retain(|clip| clip.pinned);
        true
    }
    /// Pinned first, then newest first.
    pub fn iter(&self) -> impl Iterator<Item = &Clip> {
        self.clips
            .iter()
            .filter(|clip| clip.pinned)
            .chain(self.clips.iter().filter(|clip| !clip.pinned))
    }

    fn trim_images(&mut self) -> bool {
        let mut total: u64 = self
            .clips
            .iter()
            .filter(|clip| !clip.pinned)
            .filter_map(|clip| clip.image.as_ref())
            .map(|image| image.bytes)
            .sum();
        if total <= MAX_IMAGE_BYTES {
            return false;
        }
        let clips = Arc::make_mut(&mut self.clips);
        let mut removed = false;
        while total > MAX_IMAGE_BYTES {
            let Some(pos) = clips
                .iter()
                .rposition(|clip| !clip.pinned && clip.image.is_some())
            else {
                break;
            };
            let bytes = clips[pos].image.as_ref().map_or(0, |image| image.bytes);
            total = total.saturating_sub(bytes);
            clips.remove(pos);
            removed = true;
        }
        removed
    }

    fn trim_to(&mut self, max: usize) -> bool {
        if self.clips.len() <= max {
            return false;
        }
        // Usually there is only one excess entry, and it is the last one.
        if self.clips.len() - max == 1 {
            let Some(oldest) = self.clips.iter().rposition(|clip| !clip.pinned) else {
                return false;
            };
            Arc::make_mut(&mut self.clips).remove(oldest);
            return true;
        }
        let pinned = self.clips.iter().filter(|clip| clip.pinned).count();
        if pinned == self.clips.len() {
            return false;
        }
        let mut slots = max.saturating_sub(pinned);
        Arc::make_mut(&mut self.clips).retain(|clip| {
            if clip.pinned {
                return true;
            }
            if slots == 0 {
                return false;
            }
            slots -= 1;
            true
        });
        true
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
        assert!(history.push("discarded", 3, 0)); // Dropped the previous unpinned item.
        assert!(!history.push("discarded", 4, 0));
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
    fn title_hits_and_cross_boundary_matches_preserve_the_original_text() {
        let mut history = History::default();
        let original = format!("Café {}東京", "a".repeat(121));
        history.push(&original, 1, 1);
        let clip = &history.clips[0];
        let title = fuzzy::Query::new("Cafe");
        assert!(clip.matches(&title, &title.folded()));
        let across = fuzzy::Query::new("a東京");
        assert!(clip.matches(&across, &across.folded()));
        assert_eq!(clip.text().as_ref(), original);
    }

    #[test]
    fn normalized_search_matches_streaming_search_across_cache_boundaries() {
        for len in [5, 128, 1024, MAX_FOLD_BYTES, MAX_FOLD_BYTES + 1] {
            let mut history = History::default();
            let text = format!("{} ÉCOLE A\u{301}B 𐐀 東京", "é".repeat(len / 2));
            history.push(&text, 1, 1);
            let clip = &history.clips[0];
            for needle in ["ecole", "Éco", "AB", "𐐨", "京", "missing", "\u{301}"] {
                let query = fuzzy::Query::new(needle);
                assert_eq!(
                    clip.matches(&query, &query.folded()),
                    query.contains(&text),
                    "{len}: {needle}"
                );
            }
        }
    }

    #[test]
    fn warmed_history_preserves_snapshot_json_and_unchanged_pins_do_not_trigger_writes() {
        let mut history = History::default();
        history.push("  \n\n  Café", 1, 1);
        let id = history.clips[0].id;
        let before = history.clone();
        let bytes = serde_json::to_vec(&before).unwrap();
        let clip = &history.clips[0];
        assert!(clip.matches(&fuzzy::Query::new("CAFE"), "cafe"));
        assert_eq!(clip.title(), "Café");
        assert_eq!(clip.char_count(), 10);
        assert_eq!(serde_json::to_vec(&history).unwrap(), bytes);
        history.toggle_pin(id);
        assert!(!history.push("discarded", 2, 1));
        assert!(!history.clear());
        assert!(!before.clips[0].pinned);
        assert_eq!(serde_json::to_vec(&before).unwrap(), bytes);
        let restored: History = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.clips, before.clips);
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

    fn image(file: &str, width: u32, height: u32, bytes: u64) -> ClipImage {
        ClipImage {
            file: file.to_owned(),
            width,
            height,
            bytes,
        }
    }

    #[test]
    fn the_same_image_twice_keeps_one_entry_and_matches_by_size() {
        let mut history = History::default();
        assert!(history.push_image(image("a.png", 1920, 1080, 10), 1, 10));
        assert!(!history.push_image(image("a.png", 1920, 1080, 10), 1, 10));
        assert!(history.push_image(image("a.png", 1920, 1080, 10), 2, 10));
        assert_eq!(history.images().count(), 1);
        assert_eq!(history.iter().next().unwrap().at, 2);
        let clip = history.images().next().unwrap();
        assert!(clip.text().is_empty());
        for needle in ["image", "picture", "screenshot", "1920x1080"] {
            let query = fuzzy::Query::new(needle);
            assert!(clip.matches(&query, &query.folded()), "{needle}");
        }
        // Text pushes never match the image's empty text.
        assert!(history.push("text", 3, 10));
        assert_eq!(history.images().count(), 1);
        assert_eq!(history.iter().count(), 2);
    }

    #[test]
    fn history_compares_images_and_reads_old_files_without_one() {
        let mut history = History::default();
        history.push_image(image("a.png", 10, 20, 30), 1, 10);
        let mut other = history.clone();
        assert_eq!(history.clips, other.clips);
        let mut different_image = history.clips[0].clone();
        different_image.image = Some(image("b.png", 10, 20, 30));
        assert_ne!(history.clips[0], different_image);
        other.toggle_pin(history.clips[0].id);
        assert_ne!(history.clips[0], other.clips[0]);
        let old: History = serde_json::from_str(
            r#"{"clips":[{"id":1,"text":"hi","at":1,"pinned":false}],"next_id":1}"#,
        )
        .unwrap();
        assert_eq!(old.clips[0].text().as_ref(), "hi");
        assert!(old.clips[0].image().is_none());
    }

    #[test]
    fn unpinned_images_over_the_size_limit_drop_oldest_while_pins_stay() {
        let mut history = History::default();
        let big = MAX_IMAGE_BYTES / 2 + 1;
        assert!(history.push_image(image("old.png", 1, 1, big), 1, 10));
        assert!(history.push_image(image("mid.png", 1, 1, big), 2, 10));
        assert_eq!(history.images().count(), 1);
        assert_eq!(
            history.images().next().unwrap().image().unwrap().file,
            "mid.png"
        );

        let mid_id = history.clips[0].id;
        history.toggle_pin(mid_id);
        assert!(history.push_image(image("new.png", 1, 1, big), 3, 10));
        let files: Vec<&str> = history
            .images()
            .map(|clip| clip.image().unwrap().file.as_str())
            .collect();
        assert_eq!(files, vec!["mid.png", "new.png"]);
    }
}
