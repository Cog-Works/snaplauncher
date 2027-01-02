//! Clipboard history: text and images, newest first, pinned entries kept.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use crate::fuzzy;

/// Maximum UTF-8 byte length admitted to clipboard history.
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
// Unpinned entries kept by [`History::merge`].
const MAX_MERGED_UNPINNED: usize = 500;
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

/// File and folder paths copied together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipFiles {
    /// Copied paths in their original order.
    pub paths: Vec<PathBuf>,
}

/// One saved piece of plain text, or an image or file list whose text is empty.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files: Option<ClipFiles>,
}

#[derive(Clone, Debug)]
struct Summary {
    title: Arc<str>,
    chars: usize,
}

impl PartialEq for Clip {
    fn eq(&self, other: &Self) -> bool {
        (
            self.id,
            self.at,
            self.pinned,
            &self.text,
            &self.image,
            &self.files,
        ) == (
            other.id,
            other.at,
            other.pinned,
            &other.text,
            &other.image,
            &other.files,
        )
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

    /// The file list this clip holds, if any.
    pub fn files(&self) -> Option<&ClipFiles> {
        self.files.as_ref()
    }

    fn summary(&self) -> &Summary {
        self.summary.get_or_init(|| {
            if let Some(files) = &self.files {
                let title = if files.paths.len() == 1 {
                    files.paths[0]
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "1 file".to_owned())
                } else {
                    format!("{} files", files.paths.len())
                };
                return Summary {
                    title: Arc::from(title),
                    chars: 0,
                };
            }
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
        if let Some(files) = &self.files {
            let names: Vec<String> = files
                .paths
                .iter()
                .map(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                })
                .collect();
            let text = format!("file files {}", names.join(" "));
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

/// Clips removed together, kept so the action can be undone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TrashBatch {
    /// Removed clips in their original order.
    pub clips: Vec<Clip>,
}

/// Deduplicated clipboard entries in reverse copy order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    clips: Arc<Vec<Clip>>,
    next_id: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    trash: Vec<TrashBatch>,
}

fn same_content(a: &Clip, b: &Clip) -> bool {
    match (&a.image, &b.image) {
        (Some(x), Some(y)) => x.file == y.file,
        (Some(_), None) | (None, Some(_)) => false,
        (None, None) => match (&a.files, &b.files) {
            (Some(x), Some(y)) => x.paths == y.paths,
            (Some(_), None) | (None, Some(_)) => false,
            (None, None) => a.text == b.text,
        },
    }
}
impl History {
    /// Copying what is already there moves it to the front with its id and
    /// pin. Blank text and text over 1 MB are ignored. Unpinned entries past
    /// `max` are dropped, oldest first. True if anything changed.
    pub fn push(&mut self, text: &str, at: u64, max: usize) -> bool {
        if text.len() > MAX_TEXT_BYTES || text.trim().is_empty() {
            return false;
        }
        if let Some(pos) = self.clips.iter().position(|clip| {
            clip.image.is_none() && clip.files.is_none() && clip.text.as_ref() == text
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
                files: None,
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
                files: None,
            },
        );
        self.trim_images();
        true
    }
    /// Add a file clip, moving a clip with the same ordered paths to the front
    /// with its id and pin. An empty list is ignored and at most 100 paths are
    /// kept. Unpinned entries past `max` and unpinned images over 200 MiB are
    /// dropped, oldest first. True if anything changed.
    pub fn push_files(&mut self, paths: &[PathBuf], at: u64, max: usize) -> bool {
        if paths.is_empty() {
            return false;
        }
        let paths = &paths[..paths.len().min(100)];
        if let Some(pos) = self.clips.iter().position(|clip| {
            clip.files
                .as_ref()
                .is_some_and(|files| files.paths.as_slice() == paths)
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
                image: None,
                files: Some(ClipFiles {
                    paths: paths.to_vec(),
                }),
            },
        );
        self.trim_images();
        true
    }
    /// Replace the text of an existing text clip, keeping its id and pin and
    /// updating its copy time. False if the clip is missing, is not a text
    /// clip, is blank or is over 1 MB.
    pub fn update_text(&mut self, id: u64, text: &str, at: u64) -> bool {
        if text.len() > MAX_TEXT_BYTES || text.trim().is_empty() {
            return false;
        }
        let Some(clip) = Arc::make_mut(&mut self.clips)
            .iter_mut()
            .find(|clip| clip.id == id && clip.image.is_none() && clip.files.is_none())
        else {
            return false;
        };
        clip.text = Arc::from(text);
        clip.at = at;
        clip.summary = OnceLock::new();
        clip.folded = OnceLock::new();
        true
    }
    /// Image clips in the same order as [`History::iter`].
    pub fn images(&self) -> impl Iterator<Item = &Clip> {
        self.iter().filter(|clip| clip.image.is_some())
    }
    /// Delete an entry by ID, regardless of pin status. The clip is kept for
    /// [`History::undo`].
    pub fn remove(&mut self, id: u64) {
        let Some(pos) = self.clips.iter().position(|clip| clip.id == id) else {
            return;
        };
        let clip = Arc::make_mut(&mut self.clips).remove(pos);
        self.push_trash(TrashBatch { clips: vec![clip] });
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
    /// Remove only unpinned entries, keeping them for [`History::undo`].
    /// Returns whether a new snapshot is needed.
    pub fn clear(&mut self) -> bool {
        if self.clips.iter().all(|clip| clip.pinned) {
            return false;
        }
        let removed: Vec<Clip> = self
            .clips
            .iter()
            .filter(|clip| !clip.pinned)
            .cloned()
            .collect();
        Arc::make_mut(&mut self.clips).retain(|clip| clip.pinned);
        self.push_trash(TrashBatch { clips: removed });
        true
    }
    /// Restore the clips removed by the most recent delete or clear, at the
    /// front in their original order. False when nothing is left to restore.
    pub fn undo(&mut self) -> bool {
        let Some(batch) = self.trash.pop() else {
            return false;
        };
        let clips = Arc::make_mut(&mut self.clips);
        clips.splice(0..0, batch.clips);
        true
    }
    /// Whether [`History::undo`] can restore anything.
    pub fn has_trash(&self) -> bool {
        !self.trash.is_empty()
    }

    fn push_trash(&mut self, batch: TrashBatch) {
        const MAX_BATCHES: usize = 20;
        if self.trash.len() >= MAX_BATCHES {
            self.trash.remove(0);
        }
        self.trash.push(batch);
    }
    /// Pinned first, then newest first.
    pub fn iter(&self) -> impl Iterator<Item = &Clip> {
        self.clips
            .iter()
            .filter(|clip| clip.pinned)
            .chain(self.clips.iter().filter(|clip| !clip.pinned))
    }

    /// All clips in storage order, without pin reordering.
    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    /// Merges `other` into this history. Entries with the same content, or the
    /// same id, are combined: the newer `at` wins and either pin keeps the
    /// entry pinned. Entries are ordered newest first and unpinned entries
    /// past 500 are dropped; pinned entries stay.
    pub fn merge(&mut self, other: &History) {
        if other.clips.is_empty() {
            self.next_id = self.next_id.max(other.next_id);
            return;
        }
        let mut clips: Vec<Clip> = self.clips.iter().cloned().collect();
        let mut used: std::collections::HashSet<u64> = clips.iter().map(|clip| clip.id).collect();
        let mut next_id = self
            .next_id
            .max(other.next_id)
            .max(used.iter().copied().max().unwrap_or(0));
        for incoming in other.clips.iter() {
            if let Some(position) = clips.iter().position(|clip| same_content(clip, incoming)) {
                let existing = &mut clips[position];
                existing.pinned |= incoming.pinned;
                if incoming.at > existing.at {
                    existing.at = incoming.at;
                }
                continue;
            }
            let mut incoming = incoming.clone();
            if !used.insert(incoming.id) {
                next_id += 1;
                incoming.id = next_id;
                used.insert(next_id);
            }
            clips.push(incoming);
        }
        clips.sort_by_key(|clip| std::cmp::Reverse(clip.at));
        let mut unpinned = 0usize;
        clips.retain(|clip| {
            if clip.pinned {
                return true;
            }
            if unpinned >= MAX_MERGED_UNPINNED {
                return false;
            }
            unpinned += 1;
            true
        });
        let max_id = clips.iter().map(|clip| clip.id).max().unwrap_or(0);
        self.next_id = next_id.max(max_id);
        self.clips = Arc::new(clips);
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

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn file_clips_dedupe_match_names_and_load_old_history() {
        let mut history = History::default();
        assert!(!history.push_files(&[], 1, 10));
        assert!(history.push_files(&paths(&["C:\\a\\one.txt", "C:\\b\\two.pdf"]), 1, 10));
        assert!(!history.push_files(&paths(&["C:\\a\\one.txt", "C:\\b\\two.pdf"]), 1, 10));
        assert!(history.push_files(&paths(&["C:\\a\\one.txt", "C:\\b\\two.pdf"]), 2, 10));
        assert_eq!(history.iter().count(), 1);
        let clip = history.iter().next().unwrap();
        assert!(clip.text().is_empty());
        assert_eq!(
            clip.files().unwrap().paths,
            paths(&["C:\\a\\one.txt", "C:\\b\\two.pdf"])
        );
        assert_eq!(clip.title(), "2 files");
        assert_eq!(clip.char_count(), 0);
        for needle in ["file", "files", "one.txt", "two.pdf"] {
            let query = fuzzy::Query::new(needle);
            assert!(clip.matches(&query, &query.folded()), "{needle}");
        }
        // Text pushes never match a file clip's empty text.
        assert!(history.push("text", 3, 10));
        assert_eq!(history.iter().count(), 2);

        let mut single = History::default();
        assert!(single.push_files(&paths(&["C:\\docs\\report.docx"]), 1, 10));
        assert_eq!(single.iter().next().unwrap().title(), "report.docx");
        let many: Vec<String> = (0..101).map(|n| format!("C:\\f\\{n}.txt")).collect();
        let many: Vec<PathBuf> = many.into_iter().map(PathBuf::from).collect();
        assert!(single.push_files(&many, 2, 10));
        assert_eq!(single.clips[0].files().unwrap().paths.len(), 100);

        let old: History = serde_json::from_str(
            r#"{"clips":[{"id":1,"text":"hi","at":1,"pinned":false}],"next_id":1}"#,
        )
        .unwrap();
        assert!(old.clips[0].files().is_none());
        assert!(!old.has_trash());
    }

    #[test]
    fn update_text_edits_only_existing_text_clips() {
        let mut history = History::default();
        assert!(history.push_files(&paths(&["a.txt"]), 1, 10));
        let file_id = history.clips[0].id;
        assert!(history.push("before", 2, 10));
        let text_id = history
            .iter()
            .find(|clip| clip.text().as_ref() == "before")
            .unwrap()
            .id;
        assert!(!history.update_text(file_id, "changed", 3));
        assert!(!history.update_text(text_id, "   ", 3));
        assert!(!history.update_text(text_id, &"x".repeat(MAX_TEXT_BYTES + 1), 3));
        assert!(!history.update_text(999, "changed", 3));
        assert!(history.update_text(text_id, "after", 4));
        let clip = history.iter().find(|clip| clip.id == text_id).unwrap();
        assert_eq!(clip.text().as_ref(), "after");
        assert_eq!(clip.at, 4);
        assert_eq!(clip.title(), "after");
        assert_eq!(clip.char_count(), 5);
        history.toggle_pin(text_id);
        assert!(history.update_text(text_id, "later", 5));
        let clip = history.iter().find(|clip| clip.id == text_id).unwrap();
        assert!(clip.pinned);
        assert_eq!(clip.text().as_ref(), "later");
        assert_eq!(clip.title(), "later");
    }

    #[test]
    fn delete_and_clear_undo_restore_removed_clips() {
        let mut history = History::default();
        history.push("one", 1, 10);
        history.push("two", 2, 10);
        history.push("three", 3, 10);
        let id_of = |history: &History, text: &str| {
            history
                .iter()
                .find(|clip| clip.text().as_ref() == text)
                .unwrap()
                .id
        };
        let two_id = id_of(&history, "two");
        let one_id = id_of(&history, "one");
        history.remove(two_id);
        assert!(history.has_trash());
        assert!(history.undo());
        assert_eq!(
            history
                .clips
                .iter()
                .map(|clip| clip.text().as_ref())
                .collect::<Vec<_>>(),
            vec!["two", "three", "one"]
        );
        assert!(!history.undo());

        history.toggle_pin(one_id);
        assert!(history.clear());
        assert_eq!(history.iter().count(), 1);
        assert!(history.undo());
        assert_eq!(
            history
                .clips
                .iter()
                .map(|clip| clip.text().as_ref())
                .collect::<Vec<_>>(),
            vec!["two", "three", "one"]
        );
        assert!(!history.undo());

        // Trimming never adds an undo batch.
        let mut trimmed = History::default();
        assert!(trimmed.push("a", 1, 1));
        assert!(trimmed.push("b", 2, 1));
        assert!(!trimmed.has_trash());
    }

    #[test]
    fn merge_combines_entries_and_keeps_the_newest_unpinned() {
        let mut left = History::default();
        left.push("shared", 10, 10);
        left.push("left only", 30, 10);
        left.toggle_pin(left.clips[0].id); // "left only" pinned

        let mut right = History::default();
        right.push("shared", 20, 10);
        right.push("right only", 40, 10);
        right.push("older", 5, 10);
        // Give "shared" a pin on the right side too.
        let shared_right = right
            .iter()
            .find(|clip| clip.text().as_ref() == "shared")
            .unwrap()
            .id;
        right.toggle_pin(shared_right);

        left.merge(&right);
        let text_of = |history: &History| {
            history
                .iter()
                .map(|clip| (clip.text().to_string(), clip.at, clip.pinned))
                .collect::<Vec<_>>()
        };
        let merged = text_of(&left);
        assert_eq!(merged.len(), 4, "shared content was not duplicated");
        assert_eq!(
            merged
                .iter()
                .filter(|(text, _, _)| text == "shared")
                .count(),
            1
        );
        let shared = merged.iter().find(|(text, _, _)| text == "shared").unwrap();
        assert_eq!(shared.1, 20, "newer timestamp wins");
        assert!(shared.2, "pin is kept from either side");
        let right_only = left
            .clips
            .iter()
            .find(|clip| clip.text().as_ref() == "right only")
            .unwrap();
        assert_eq!(right_only.at, 40);
        let mut ids: Vec<u64> = left.iter().map(|clip| clip.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 4, "merged ids are unique");
        assert!(left.next_id >= ids.iter().copied().max().unwrap_or(0));
    }

    #[test]
    fn merge_drops_unpinned_entries_past_five_hundred_but_keeps_pins() {
        let mut left = History::default();
        for index in 0..300u64 {
            left.push(&format!("left {index}"), index, 1000);
        }
        let mut right = History::default();
        for index in 0..300u64 {
            right.push(&format!("right {index}"), 1000 + index, 1000);
        }
        right.toggle_pin(right.clips[0].id);
        left.merge(&right);
        assert_eq!(left.iter().filter(|clip| !clip.pinned).count(), 500);
        assert_eq!(left.iter().filter(|clip| clip.pinned).count(), 1);
        assert_eq!(
            left.iter()
                .find(|clip| !clip.pinned)
                .unwrap()
                .text()
                .as_ref(),
            "right 298"
        );
    }
}
