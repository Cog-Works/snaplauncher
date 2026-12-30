//! The file index.
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use windows::core::{GUID, HSTRING, PWSTR};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    SHGetKnownFolderPath, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
    FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DEFAULT,
};

const SKIP_ATTRIBUTES: u32 = FILE_ATTRIBUTE_HIDDEN.0
    | FILE_ATTRIBUTE_SYSTEM.0
    | FILE_ATTRIBUTE_REPARSE_POINT.0;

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
    if limit == 0 {
        return Vec::new();
    }
    let roots: Vec<PathBuf> = if roots.is_empty() {
        default_roots()
    } else {
        roots.to_vec()
    };
    let mut out = Vec::new();
    let mut queue: VecDeque<PathBuf> = roots.into_iter().collect();
    while let Some(dir) = queue.pop_front() {
        let Some(attrs) = file_attributes(&dir) else {
            continue;
        };
        if attrs & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .collect();
        paths.sort();
        for path in paths {
            if out.len() >= limit {
                return out;
            }
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy())
                .unwrap_or_default();
            if skip_name(&name) {
                continue;
            }
            let Some(attrs) = file_attributes(&path) else {
                continue;
            };
            if attrs & SKIP_ATTRIBUTES != 0 {
                continue;
            }
            let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
            if is_dir {
                queue.push_back(path.clone());
            }
            out.push(path);
            if out.len() == limit {
                return out;
            }
        }
    }
    out
}

fn skip_name(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    SKIP_NAMES
        .iter()
        .any(|skip| name.eq_ignore_ascii_case(skip))
}

fn file_attributes(path: &Path) -> Option<u32> {
    // SAFETY: the temporary HSTRING is a valid null-terminated copy of path for the call.
    let attrs = unsafe { GetFileAttributesW(&HSTRING::from(path)) };
    (attrs != INVALID_FILE_ATTRIBUTES).then_some(attrs)
}

fn default_roots() -> Vec<PathBuf> {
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
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};

    #[test]
    fn index_walks_breadth_first_skips_ignored_and_honours_limit() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "snap-win-files-{}-{nanos}",
            std::process::id()
        ));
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
