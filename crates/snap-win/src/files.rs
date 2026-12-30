//! The file index.
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{GUID, PWSTR};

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
    let mut defaults = roots.is_empty().then(default_roots);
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
            if !skip_name(&name) {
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

fn default_roots() -> impl Iterator<Item = PathBuf> {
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
}
