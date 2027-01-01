//! The file index.
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    ReadDirectoryChangesW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};

const SKIP_ATTRIBUTES: u32 =
    FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0 | FILE_ATTRIBUTE_REPARSE_POINT.0;

const SKIP_NAMES: [&str; 7] = [
    "node_modules",
    "target",
    "__pycache__",
    "bower_components",
    "venv",
    "$recycle.bin",
    "system volume information",
];

const WATCH_BUFFER_BYTES: usize = 4096;
const WATCH_SETTLE: Duration = Duration::from_millis(400);
const WATCH_POLL: Duration = Duration::from_millis(100);
const WATCH_DEBOUNCE_STEP: Duration = Duration::from_millis(25);
const WATCH_UNWATCHED_POLL: Duration = Duration::from_millis(500);
const MAX_WAIT_HANDLES: usize = 63;

const SEARCH_EXTENSIONS: [&str; 30] = [
    "txt", "md", "markdown", "rs", "toml", "json", "jsonc", "cs", "js", "ts", "tsx", "jsx", "py",
    "ps1", "bat", "cmd", "html", "htm", "css", "xml", "yaml", "yml", "ini", "cfg", "log", "csv",
    "sql", "c", "h", "cpp",
];
const MAX_SEARCH_FILE_BYTES: u64 = 512 * 1024;
const SEARCH_NUL_SCAN_BYTES: usize = 1024;

/// Files and folders under `roots` (Desktop, Documents, Downloads, Pictures,
/// Music and Videos when empty), breadth first, at most `limit`. Skips hidden
/// and system entries, reparse points, node_modules, target, .git and the
/// like. Slow: call off the UI thread.
pub fn index(roots: &[PathBuf], limit: usize) -> Vec<PathBuf> {
    index_cancellable(roots, limit, || false).unwrap_or_default()
}

/// Like [`index`], but stops and discards partial results when `cancelled` returns true.
pub fn index_cancellable(
    roots: &[PathBuf],
    limit: usize,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<PathBuf>> {
    index_filtered(roots, &[], limit, cancelled)
}

/// Like [`index_cancellable`], but skips entries whose path starts with any of
/// `excludes`, comparing components case-insensitively, and never descends
/// into an excluded directory.
pub fn index_filtered(
    roots: &[PathBuf],
    excludes: &[PathBuf],
    limit: usize,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<PathBuf>> {
    let excluded = normalize_excludes(excludes);
    let mut defaults = roots.is_empty().then(|| default_roots().into_iter());
    let mut roots = roots.iter();
    let mut out: Vec<PathBuf> = Vec::new();
    // Queue indices into the append-only output instead of cloning directory paths.
    let mut queue = VecDeque::<usize>::new();
    let mut children = Vec::new();
    let mut parent = PathBuf::new();
    loop {
        if cancelled() {
            return None;
        }
        if out.len() == limit {
            return Some(out);
        }
        let default = defaults.as_mut().and_then(Iterator::next);
        let Some(dir) = default
            .as_ref()
            .or_else(|| roots.next())
            .or_else(|| queue.pop_front().map(|i| &out[i]))
        else {
            return Some(out);
        };
        // An empty root must not turn into a wildcard in the working directory.
        if dir.as_os_str().is_empty() {
            continue;
        }
        if is_excluded(dir, &excluded) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let remaining = limit - out.len();
        let compare = |a: &(OsString, bool), b: &(OsString, bool)| a.0.cmp(&b.0);
        for entry in entries {
            if cancelled() {
                return None;
            }
            let Ok(entry) = entry else {
                continue;
            };
            // Windows already supplied these attributes during enumeration.
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.file_attributes() & SKIP_ATTRIBUTES != 0 {
                continue;
            }
            let name = entry.file_name();
            if !skip_name(&name) && !child_excluded(dir, &name, &excluded) {
                children.push((name, meta.is_dir()));
                // Near the global limit even one directory can have many
                // more children than will fit. Keep only the earliest names.
                if children.len() == remaining.saturating_mul(2) {
                    children.select_nth_unstable_by(remaining, compare);
                    children.truncate(remaining);
                }
            }
        }
        if children.len() > remaining {
            children.select_nth_unstable_by(remaining, compare);
            children.truncate(remaining);
        }
        children.sort_unstable_by(compare);
        let at_limit = children.len() == remaining;
        if children.is_empty() {
            continue;
        }
        // The parent may itself live in `out`, which can move on reserve.
        parent.clone_from(dir);
        out.reserve(children.len());
        for (name, is_dir) in children.drain(..) {
            if is_dir && !at_limit {
                queue.push_back(out.len());
            }
            let mut path = PathBuf::with_capacity(parent.as_os_str().len() + 1 + name.len());
            path.push(&parent);
            path.push(name);
            out.push(path);
        }
    }
}

fn skip_name(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    bytes.starts_with(b".")
        || SKIP_NAMES
            .iter()
            .any(|skip| bytes.eq_ignore_ascii_case(skip.as_bytes()))
}

fn component_key(component: Component<'_>) -> String {
    component.as_os_str().to_string_lossy().to_lowercase()
}

fn normalize_excludes(excludes: &[PathBuf]) -> Vec<Vec<String>> {
    excludes
        .iter()
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| path.components().map(component_key).collect::<Vec<_>>())
        .filter(|components| !components.is_empty())
        .collect()
}

fn is_excluded(path: &Path, excluded: &[Vec<String>]) -> bool {
    if excluded.is_empty() {
        return false;
    }
    let components: Vec<String> = path.components().map(component_key).collect();
    excluded.iter().any(|prefix| {
        prefix.len() <= components.len()
            && prefix
                .iter()
                .zip(&components)
                .all(|(expected, actual)| expected == actual)
    })
}

fn child_excluded(dir: &Path, name: &OsStr, excluded: &[Vec<String>]) -> bool {
    if excluded.is_empty() {
        return false;
    }
    let mut path = PathBuf::with_capacity(dir.as_os_str().len() + 1 + name.len());
    path.push(dir);
    path.push(name);
    is_excluded(&path, excluded)
}

/// Desktop, Documents, Downloads, Pictures, Music and Videos folders that exist.
pub fn default_roots() -> Vec<PathBuf> {
    [
        &FOLDERID_Desktop,
        &FOLDERID_Documents,
        &FOLDERID_Downloads,
        &FOLDERID_Pictures,
        &FOLDERID_Music,
        &FOLDERID_Videos,
    ]
    .into_iter()
    .filter_map(known_folder)
    .collect()
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: the handle came from CreateFileW or CreateEventW and is closed once here.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct DirectoryWatch {
    dir: OwnedHandle,
    event: OwnedHandle,
    overlapped: Box<OVERLAPPED>,
    buffer: Box<[u8]>,
    armed: bool,
}

impl Drop for DirectoryWatch {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // SAFETY: dir and overlapped belong to this watch and the read may still be pending.
        let _ = unsafe { CancelIoEx(self.dir.0, Some(&*self.overlapped)) };
        // SAFETY: wait for the canceled read (or an already-finished one) before the
        // buffer and OVERLAPPED fields are freed. INFINITE is u32::MAX.
        let _ = unsafe { WaitForSingleObject(self.event.0, u32::MAX) };
        let mut bytes = 0u32;
        // SAFETY: reap the completion so the kernel no longer references the fields.
        let _ = unsafe { GetOverlappedResult(self.dir.0, &*self.overlapped, &mut bytes, false) };
    }
}

impl DirectoryWatch {
    fn open(root: &Path) -> Option<Self> {
        let path = HSTRING::from(root);
        // SAFETY: path is a wide NUL-terminated string; the returned handle is owned.
        let dir = unsafe {
            CreateFileW(
                &path,
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .ok()?;
        let dir = OwnedHandle(dir);
        // SAFETY: CreateEventW returns an owned manual-reset event handle or an error.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        let overlapped = Box::new(OVERLAPPED {
            hEvent: event,
            ..Default::default()
        });
        let event = OwnedHandle(event);
        let mut watch = Self {
            dir,
            event,
            overlapped,
            buffer: vec![0u8; WATCH_BUFFER_BYTES].into_boxed_slice(),
            armed: false,
        };
        watch.arm().ok()?;
        Some(watch)
    }

    fn arm(&mut self) -> io::Result<()> {
        self.armed = false;
        // SAFETY: event is a valid manual-reset event created for this watch.
        unsafe { ResetEvent(self.event.0) }?;
        *self.overlapped = OVERLAPPED {
            hEvent: self.event.0,
            ..Default::default()
        };
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;
        // SAFETY: the directory handle is open with FILE_FLAG_OVERLAPPED; the buffer and
        // OVERLAPPED live in this watch until the operation completes or the handle closes.
        let result = unsafe {
            ReadDirectoryChangesW(
                self.dir.0,
                self.buffer.as_mut_ptr().cast(),
                self.buffer.len() as u32,
                true,
                filter,
                None,
                Some(&mut *self.overlapped),
                None,
            )
        };
        match result {
            Ok(()) => {
                self.armed = true;
                Ok(())
            }
            Err(error) => {
                // Overlapped reads report pending as an error; that is the normal path.
                if error.code() == ERROR_IO_PENDING.to_hresult() {
                    self.armed = true;
                    Ok(())
                } else {
                    Err(error.into())
                }
            }
        }
    }

    fn take_change(&mut self) -> bool {
        // SAFETY: event is a valid event handle owned by this watch.
        if unsafe { WaitForSingleObject(self.event.0, 0) } != WAIT_OBJECT_0 {
            return false;
        }
        let mut bytes = 0u32;
        // SAFETY: the pending overlapped read belongs to this directory handle and
        // completing it resets the overlapped state before re-arming.
        let _ = unsafe { GetOverlappedResult(self.dir.0, &*self.overlapped, &mut bytes, false) };
        self.armed = false;
        // A failed re-arm (for example a removed directory) leaves the event reset
        // and this watch simply stops reporting changes.
        let _ = self.arm();
        true
    }
}

fn drain_changes(watches: &mut [DirectoryWatch]) -> bool {
    let mut changed = false;
    for watch in watches {
        if watch.take_change() {
            changed = true;
        }
    }
    changed
}

fn wait_for_change(watches: &mut [DirectoryWatch], timeout: Duration) -> bool {
    if watches.is_empty() {
        return false;
    }
    if watches.len() <= MAX_WAIT_HANDLES {
        let handles: Vec<HANDLE> = watches.iter().map(|watch| watch.event.0).collect();
        let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: handles are valid event handles owned by the watches; waiting only polls them.
        let waited = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };
        if waited == WAIT_TIMEOUT {
            return false;
        }
        if waited == WAIT_FAILED {
            thread::sleep(timeout);
        }
    } else {
        thread::sleep(timeout);
    }
    drain_changes(watches)
}

fn watch_loop(
    mut watches: Vec<DirectoryWatch>,
    stop: Arc<AtomicBool>,
    changed: impl Fn() + Send + 'static,
) {
    if watches.is_empty() {
        while !stop.load(Ordering::Relaxed) {
            thread::sleep(WATCH_UNWATCHED_POLL);
        }
        return;
    }
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if !wait_for_change(&mut watches, WATCH_POLL) {
            continue;
        }
        let mut deadline = Instant::now() + WATCH_SETTLE;
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if drain_changes(&mut watches) {
                deadline = Instant::now() + WATCH_SETTLE;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            thread::sleep(WATCH_DEBOUNCE_STEP.min(deadline - now));
        }
        changed();
    }
}

/// Watches `roots` (the default folders when empty) recursively for changes on
/// one background thread. A burst of changes settles for 400 ms before
/// `changed` is called. Stops when `stop` becomes true.
pub fn watch(roots: &[PathBuf], stop: Arc<AtomicBool>, changed: impl Fn() + Send + 'static) {
    let roots = if roots.is_empty() {
        default_roots()
    } else {
        roots.to_vec()
    };
    // A failed thread spawn has nowhere to report, and the caller can still retry.
    let _ = thread::Builder::new()
        .name("snap-files-watch".into())
        .spawn(move || {
            let watches = roots
                .iter()
                .filter(|root| !root.as_os_str().is_empty())
                .filter_map(|root| DirectoryWatch::open(root))
                .collect();
            watch_loop(watches, stop, changed);
        });
}

fn searchable_extension(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            SEARCH_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Returns paths of text files under `paths` whose contents contain `query`,
/// ignoring case. Only files up to 512 KiB with a known text extension are
/// read, and files with a NUL byte in their first 1 KiB are skipped. Stops at
/// `limit` matches or when `cancelled` returns true. Call off the UI thread.
pub fn search_contents(
    paths: &[PathBuf],
    query: &str,
    limit: usize,
    cancelled: impl Fn() -> bool,
) -> Vec<PathBuf> {
    let needle = query.to_lowercase();
    if needle.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for path in paths {
        if matches.len() >= limit || cancelled() {
            break;
        }
        if !searchable_extension(path) {
            continue;
        }
        let Ok(metadata) = std::fs::metadata(path) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if bytes.len() as u64 > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        if bytes[..bytes.len().min(SEARCH_NUL_SCAN_BYTES)].contains(&0) {
            continue;
        }
        if String::from_utf8_lossy(&bytes)
            .to_lowercase()
            .contains(&needle)
        {
            matches.push(path.clone());
        }
    }
    matches
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: id is a valid static known-folder GUID and no token handle is supplied.
    let pw = unsafe { SHGetKnownFolderPath(std::ptr::from_ref(id), KF_FLAG_DEFAULT, None) }.ok()?;
    let pw = CoTaskPwstr(pw);
    if pw.0.is_null() {
        return None;
    }
    // SAFETY: the guard owns a null-terminated string valid until drop.
    let s = unsafe { pw.0.to_string() }.ok()?;
    Some(PathBuf::from(s))
}

struct CoTaskPwstr(PWSTR);

impl Drop for CoTaskPwstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer is a shell allocation owned by this guard and freed once.
            unsafe { CoTaskMemFree(Some(self.0.as_ptr() as *const core::ffi::c_void)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows::Win32::Storage::FileSystem::SetFileAttributesW;
    use windows::core::HSTRING;

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "snap-win-files-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&root).expect("create test root");
        root
    }

    #[test]
    fn index_cancels_during_directory_enumeration() {
        let root = temp_root("cancel");
        for i in 0..8 {
            std::fs::write(root.join(i.to_string()), []).expect("create indexed file");
        }
        let polls = Cell::new(0);
        let result = index_cancellable(std::slice::from_ref(&root), 8, || {
            polls.set(polls.get() + 1);
            polls.get() >= 4
        });
        std::fs::remove_dir_all(&root).expect("remove test root");

        assert_eq!(result, None);
    }

    #[test]
    fn index_skips_system_subtrees_but_scans_explicit_roots_first() {
        let root = temp_root("system");
        let system = root.join("admin");
        let explicit = root.join("TaRgEt");
        let visible = root.join("visible");
        for dir in [&system, &explicit, &visible] {
            std::fs::create_dir(dir).expect("create subtree");
            std::fs::write(dir.join("child"), []).expect("create child");
        }
        // SAFETY: system is an existing test directory, valid for the duration of the call.
        unsafe { SetFileAttributesW(&HSTRING::from(system.as_path()), FILE_ATTRIBUTE_SYSTEM) }
            .expect("mark directory as system");

        let result = index(&[root.clone(), explicit.clone()], 10);
        std::fs::remove_dir_all(&root).expect("remove test root");

        assert_eq!(
            result,
            [
                visible.clone(),
                explicit.join("child"),
                visible.join("child")
            ]
        );
    }

    #[test]
    fn index_walks_breadth_first_skips_ignored_and_honours_limit() {
        let root = temp_root("breadth");
        let sub = root.join("sub");
        let deep = sub.join("deep");
        let node_modules = root.join("node_modules");
        let target = root.join("target");
        let git = root.join(".git");
        assert!(std::fs::create_dir_all(&sub).is_ok());
        assert!(std::fs::create_dir_all(&deep).is_ok());
        assert!(std::fs::create_dir_all(&node_modules).is_ok());
        assert!(std::fs::create_dir_all(&target).is_ok());
        assert!(std::fs::create_dir_all(&git).is_ok());
        for (path, contents) in [
            (root.join("alpha.txt"), "a"),
            (root.join("beta.txt"), "b"),
            (root.join(".hidden"), "h"),
            (root.join("marked-hidden.txt"), "h"),
            (node_modules.join("pkg.js"), "n"),
            (target.join("debug.bin"), "t"),
            (git.join("config"), "g"),
            (sub.join("gamma.txt"), "g"),
            (sub.join("delta.txt"), "d"),
            (deep.join("inside.txt"), "i"),
        ] {
            assert!(std::fs::write(path, contents).is_ok());
        }
        let hidden_path = root.join("marked-hidden.txt");
        // SAFETY: marked-hidden.txt is an existing path; the call only updates its attributes.
        let hidden = unsafe {
            SetFileAttributesW(&HSTRING::from(hidden_path.as_path()), FILE_ATTRIBUTE_HIDDEN)
        };
        assert!(hidden.is_ok(), "mark a file hidden");

        let four = index(std::slice::from_ref(&root), 4);
        let one = index(std::slice::from_ref(&root), 1);
        let none = index(std::slice::from_ref(&root), 0);
        assert!(std::fs::remove_dir_all(&root).is_ok());

        assert_eq!(four.len(), 4);
        assert_eq!(
            four,
            vec![
                root.join("alpha.txt"),
                root.join("beta.txt"),
                root.join("sub"),
                sub.join("deep"),
            ]
        );
        assert_eq!(one, vec![root.join("alpha.txt")]);
        assert!(none.is_empty());
    }

    #[test]
    fn index_filtered_skips_excluded_subtrees_by_component_case_insensitively() {
        let root = temp_root("excludes");
        let cache = root.join("Cache");
        let keep = root.join("Keep");
        let cache_other = root.join("cache-other");
        for dir in [&cache, &keep, &cache_other] {
            assert!(std::fs::create_dir_all(dir).is_ok());
        }
        for path in [
            cache.join("hidden.txt"),
            keep.join("kept.txt"),
            cache_other.join("kept.txt"),
            root.join("top.txt"),
        ] {
            assert!(std::fs::write(path, "x").is_ok());
        }
        let result = index_filtered(
            std::slice::from_ref(&root),
            &[root.join("cAcHe")],
            20,
            || false,
        )
        .expect("index result");
        assert!(std::fs::remove_dir_all(&root).is_ok());

        assert!(result.contains(&keep.join("kept.txt")));
        assert!(result.contains(&cache_other.join("kept.txt")));
        assert!(result.contains(&root.join("top.txt")));
        assert!(!result.iter().any(|path| path.starts_with(&cache)));
    }

    #[test]
    fn search_contents_matches_text_ignoring_case_and_skips_binary_or_other_types() {
        let root = temp_root("search");
        let matching = root.join("notes.txt");
        let other = root.join("other.md");
        let binary = root.join("binary.log");
        let ignored = root.join("ignored.bin");
        assert!(std::fs::write(&matching, "Hello WÖRLD").is_ok());
        assert!(std::fs::write(&other, "nothing here").is_ok());
        assert!(std::fs::write(&binary, b"needle\0needle").is_ok());
        assert!(std::fs::write(&ignored, "needle").is_ok());
        let paths = vec![
            matching.clone(),
            other,
            binary,
            ignored,
            root.join("missing.txt"),
        ];
        let found = search_contents(&paths, "wörld", 10, || false);
        assert!(std::fs::remove_dir_all(&root).is_ok());

        assert_eq!(found, vec![matching]);
    }
}
