//! Installed apps.
use snap_core::model::App;
use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::core::{GUID, HRESULT, Interface, PWSTR};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PropVariantToStringAlloc, PROPVARIANT,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, FOLDERID_CommonPrograms, FOLDERID_Programs,
    IEnumShellItems, IShellItem, IShellItem2, KF_FLAG_DEFAULT, SHGetKnownFolderItem,
    SHGetKnownFolderPath, SIGDN, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING,
};

/// Everything in `shell:AppsFolder` (desktop and packaged apps, as Start
/// lists them), plus both Start Menu folders' .lnk files where that finds
/// nothing. Without uninstallers, readmes, help files and duplicates; sorted
/// by name. Slow (COM, disk): call off the UI thread; it initialises COM itself.
pub fn installed() -> Vec<App> {
    let mut apps = apps_from_folder().unwrap_or_default();
    if apps.is_empty() {
        apps = lnk_fallback();
    }
    dedupe_and_sort(&mut apps);
    apps
}

fn apps_from_folder() -> Option<Vec<App>> {
    let _com = ComGuard::init().ok()?;
    // SAFETY: the AppsFolder GUID is static and no token handle is supplied.
    let root: IShellItem = unsafe {
        SHGetKnownFolderItem(std::ptr::from_ref(&FOLDERID_AppsFolder), KF_FLAG_DEFAULT, None)
    }
    .ok()?;
    // SAFETY: root is a valid shell item and BHID_EnumItems names its item enumerator.
    let enumerator: IEnumShellItems = unsafe {
        root.BindToHandler(None, std::ptr::from_ref(&BHID_EnumItems))
    }
    .ok()?;
    let mut apps = Vec::new();
    loop {
        let mut items = [None::<IShellItem>];
        let mut fetched = 0u32;
        // SAFETY: items is a valid one-element output buffer and fetched is a valid out pointer.
        let next = unsafe { enumerator.Next(&mut items, Some(&mut fetched)) };
        if next.is_err() || fetched == 0 {
            break;
        }
        let Some(item) = items[0].take() else {
            break;
        };
        if let Some(app) = app_from_item(&item) {
            apps.push(app);
        }
    }
    Some(apps)
}

fn app_from_item(item: &IShellItem) -> Option<App> {
    let name = display_name_raw(item, SIGDN_NORMALDISPLAY)?.trim().to_string();
    if name.is_empty() || !keep_name(&name) {
        return None;
    }
    let parsing = display_name_raw(item, SIGDN_PARENTRELATIVEPARSING)?;
    let parsing = parsing.trim();
    if parsing.is_empty() {
        return None;
    }
    let target = format!("shell:AppsFolder\\{parsing}");
    let path = link_target(item).or_else(|| filesystem_path(item));
    Some(App {
        name,
        target,
        path,
    })
}

fn display_name_raw(item: &IShellItem, sig: SIGDN) -> Option<String> {
    // SAFETY: item is a valid shell item; the returned string is freed by the guard.
    let pw = unsafe { item.GetDisplayName(sig) }.ok()?;
    let pw = CoTaskPwstr(pw);
    if pw.0.is_null() {
        return None;
    }
    // SAFETY: the guard owns a null-terminated string valid until drop.
    unsafe { pw.0.to_string() }.ok()
}

fn link_target(item: &IShellItem) -> Option<PathBuf> {
    let item2: IShellItem2 = item.cast().ok()?;
    // SAFETY: item2 is a valid IShellItem2; GPS_DEFAULT yields its default property store.
    let store: IPropertyStore = unsafe { item2.GetPropertyStore(GPS_DEFAULT) }.ok()?;
    // SAFETY: the property key is static and GetValue returns an owned PROPVARIANT.
    let pv = unsafe { store.GetValue(std::ptr::from_ref(&PKEY_Link_TargetParsingPath)) }.ok()?;
    let pv = PropVariantGuard(pv);
    let s = propvar_string(&pv.0)?;
    let path = PathBuf::from(s);
    path.is_absolute().then_some(path)
}

fn propvar_string(pv: &PROPVARIANT) -> Option<String> {
    // SAFETY: pv is a valid initialized PROPVARIANT; the returned string is freed by the guard.
    let pw = unsafe { PropVariantToStringAlloc(pv) }.ok()?;
    let pw = CoTaskPwstr(pw);
    if pw.0.is_null() {
        return None;
    }
    // SAFETY: the guard owns a null-terminated string valid until drop.
    let s = unsafe { pw.0.to_string() }.ok()?;
    if s.is_empty() { None } else { Some(s) }
}

fn filesystem_path(item: &IShellItem) -> Option<PathBuf> {
    let s = display_name_raw(item, SIGDN_FILESYSPATH)?;
    let path = PathBuf::from(s);
    path.is_absolute().then_some(path)
}

fn lnk_fallback() -> Vec<App> {
    let mut roots = Vec::new();
    let user = known_folder(&FOLDERID_Programs).or_else(|| {
        std::env::var_os("APPDATA")
            .map(|base| PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs"))
    });
    if let Some(root) = user {
        roots.push(root);
    }
    let common = known_folder(&FOLDERID_CommonPrograms).or_else(|| {
        std::env::var_os("ProgramData")
            .map(|base| PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs"))
    });
    if let Some(root) = common {
        roots.push(root);
    }
    let mut apps = Vec::new();
    for root in roots {
        walk_lnks(&root, &mut apps);
    }
    apps
}

fn walk_lnks(dir: &Path, out: &mut Vec<App>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let attrs = meta.file_attributes();
        if attrs
            & (FILE_ATTRIBUTE_HIDDEN.0
                | FILE_ATTRIBUTE_SYSTEM.0
                | FILE_ATTRIBUTE_REPARSE_POINT.0)
            != 0
        {
            continue;
        }
        if meta.is_dir() {
            walk_lnks(&path, out);
            continue;
        }
        if !is_lnk(&path) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let name = stem.trim();
        if name.is_empty() || !keep_name(name) {
            continue;
        }
        out.push(App {
            name: name.to_string(),
            target: path.to_string_lossy().into_owned(),
            path: Some(path),
        });
    }
}

fn is_lnk(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: id is a valid known-folder GUID and no token handle is supplied.
    let pw = unsafe { SHGetKnownFolderPath(std::ptr::from_ref(id), KF_FLAG_DEFAULT, None) }.ok()?;
    let pw = CoTaskPwstr(pw);
    if pw.0.is_null() {
        return None;
    }
    // SAFETY: the guard owns a null-terminated string valid until drop.
    let s = unsafe { pw.0.to_string() }.ok()?;
    Some(PathBuf::from(s))
}

fn keep_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut lower = trimmed.to_lowercase();
    if lower.ends_with(".lnk") || lower.ends_with(".url") {
        lower.truncate(lower.len() - 4);
    }
    let lower = lower.trim_end_matches([' ', '.', '-', '_']);
    if lower.is_empty() || lower.ends_with(".chm") || lower.ends_with(".hlp") {
        return false;
    }
    // Whole words: "HelpNDoc" is an app, "Calculator Help" isn't.
    !lower.contains("read me")
        && !lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| matches!(word, "uninstall" | "uninstaller" | "readme" | "help"))
}

fn dedupe_and_sort(apps: &mut Vec<App>) {
    let mut seen = HashSet::new();
    apps.retain(|app| seen.insert(app.name.trim().to_lowercase()));
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
}

struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self, HRESULT> {
        // SAFETY: no pointer arguments; initializes COM for the calling thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self { uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { uninit: false })
        } else {
            Err(hr)
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: balances a successful CoInitializeEx on this thread.
            unsafe { CoUninitialize() };
        }
    }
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

struct PropVariantGuard(PROPVARIANT);

impl Drop for PropVariantGuard {
    fn drop(&mut self) {
        // SAFETY: the guard owns this PROPVARIANT value and clears it exactly once.
        let _ = unsafe { PropVariantClear(&mut self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lnk_filter_names() {
        assert!(keep_name("Notepad"));
        assert!(keep_name("Command Prompt.lnk"));
        assert!(!keep_name("Uninstall Notepad"));
        assert!(!keep_name("Uninstall Notepad.lnk"));
        assert!(!keep_name("Readme"));
        assert!(!keep_name("Read me first"));
        assert!(!keep_name("Calculator Help"));
        assert!(keep_name("HelpNDoc"));
        assert!(!keep_name("app.chm"));
        assert!(!keep_name("   "));
    }
}
