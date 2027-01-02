//! Finds out what is on this PC and runs the installer embedded in this
//! program. The files, registry record, uninstaller and every check before
//! them are the embedded Inno Setup installer's (`packaging/setup.iss`);
//! nothing is done twice.
use std::{
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use windows::{
    Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY,
        RegGetValueW,
    },
    core::HSTRING,
};

static INSTALLER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/inner-setup.exe"));
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const APP_EXE: &str = "snaplauncher.exe";
const INNO_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B4E7F1C2-3A5D-4E8B-9C1F-2D6A8B0E5F71}_is1";
const LEGACY_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\SnapLauncher";

/// The embedded installer without its own pages. It never restarts Windows.
pub const QUIET: &str = "/SP- /VERYSILENT /SUPPRESSMSGBOXES /NORESTART";

/// What is on this PC before setup changes anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Nothing,
    Same,
    /// An older version. Empty when the version could not be read.
    Older(String),
    Newer(String),
    /// This build has no installer inside.
    NoInstaller,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    /// Somebody said no or canceled the installer.
    Declined,
    /// The installer found something that it doesn't touch.
    Refused,
    Failed(String),
}

pub fn installed_version() -> Option<String> {
    for key in [INNO_KEY, LEGACY_KEY] {
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            if let Some(version) = reg_string(hive, key, "DisplayVersion") {
                return Some(version);
            }
        }
    }
    None
}

fn install_dir() -> Option<PathBuf> {
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Some(folder) = reg_string(hive, INNO_KEY, "InstallLocation") {
            let folder = PathBuf::from(folder);
            if !folder.as_os_str().is_empty() {
                return Some(folder);
            }
        }
    }
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("Programs").join("SnapLauncher"))
}

fn installed_exe() -> Option<PathBuf> {
    install_dir().map(|folder| folder.join(APP_EXE))
}

fn reg_string(hive: HKEY, subkey: &str, value: &str) -> Option<String> {
    let subkey = HSTRING::from(subkey);
    let value = HSTRING::from(value);
    // The installer is 64-bit; also try the default registry view for safety.
    for flags in [RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY, RRF_RT_REG_SZ] {
        let mut size = 0u32;
        // SAFETY: the strings outlive both calls; a null buffer asks for the size.
        let status =
            unsafe { RegGetValueW(hive, &subkey, &value, flags, None, None, Some(&mut size)) };
        if status.0 != 0 || size == 0 {
            continue;
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2).max(1)];
        let mut written = size;
        // SAFETY: buffer has room for `written` bytes.
        let status = unsafe {
            RegGetValueW(
                hive,
                &subkey,
                &value,
                flags,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut written),
            )
        };
        if status.0 != 0 {
            continue;
        }
        let len = (written as usize / 2).min(buffer.len());
        buffer.truncate(len);
        while buffer.last() == Some(&0) {
            buffer.pop();
        }
        if !buffer.is_empty() {
            let text = String::from_utf16_lossy(&buffer).trim().to_owned();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

fn parts(version: &str) -> Option<Vec<u64>> {
    if version.trim().is_empty() {
        return None;
    }
    version
        .split('.')
        .map(|part| part.trim().parse().ok())
        .collect()
}

fn compare_versions(installed: &str) -> Found {
    let (Some(mut there), Some(mut here)) = (parts(installed), parts(VERSION)) else {
        // The installer also refuses only a version it can prove is newer, so
        // an unreadable one is treated as an older install.
        return Found::Older(installed.to_owned());
    };
    let len = there.len().max(here.len());
    there.resize(len, 0);
    here.resize(len, 0);
    if there < here {
        Found::Older(installed.to_owned())
    } else if there == here {
        Found::Same
    } else {
        Found::Newer(installed.to_owned())
    }
}

/// Reads only. The installer checks all of it again.
pub fn look() -> Found {
    if INSTALLER.is_empty() {
        return Found::NoInstaller;
    }
    match installed_version() {
        Some(version) => compare_versions(&version),
        None if installed_exe().is_some_and(|path| path.is_file()) => Found::Older(String::new()),
        None => Found::Nothing,
    }
}

fn meaning(code: Option<i32>) -> Outcome {
    // https://jrsoftware.org/ishelp/topic_setupexitcodes.htm
    match code {
        Some(0) => Outcome::Installed,
        Some(2 | 5) => Outcome::Declined,
        Some(7 | 8) => Outcome::Refused,
        Some(code) => Outcome::Failed(format!("code {code}")),
        None => Outcome::Failed("no exit code".into()),
    }
}

/// Runs the installer and waits for it. Never call this on the UI thread.
pub fn run(args: &[String]) -> Outcome {
    match execute(args) {
        Ok(code) => {
            let outcome = meaning(code);
            if outcome == Outcome::Installed && !installed() {
                Outcome::Failed("SnapLauncher isn't where it should be".into())
            } else {
                outcome
            }
        }
        Err(error) => Outcome::Failed(error.to_string()),
    }
}

/// Runs the embedded installer with `args` and returns its exit code as-is,
/// for silent installs driven by winget, Scoop or `test-setup.ps1`.
pub fn run_raw(args: &[String]) -> io::Result<i32> {
    Ok(execute(args)?.unwrap_or(1))
}

fn execute(args: &[String]) -> io::Result<Option<i32>> {
    let temp = TempInstaller::extract()?;
    let status = Command::new(&temp.path).args(args).status()?;
    drop(temp);
    Ok(status.code())
}

fn installed() -> bool {
    installed_version().is_some_and(|version| compare_versions(&version) == Found::Same)
        && installed_exe().is_some_and(|path| path.is_file())
}

/// Starts SnapLauncher at the location the installer recorded.
pub fn launch_installed() -> io::Result<()> {
    let exe = installed_exe().ok_or(io::ErrorKind::NotFound)?;
    if !exe.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut command = Command::new(&exe);
    if let Some(folder) = exe.parent() {
        command.current_dir(folder);
    }
    command.spawn().map(drop)
}

/// True when the setup was called with an installer's silent switch.
pub fn is_silent(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.to_ascii_lowercase().as_str(),
            "/verysilent" | "/silent" | "/quiet" | "--silent" | "--quiet"
        )
    })
}

/// Standard Inno switches pass through; our own `--silent` maps to a quiet install.
pub fn silent_arguments(args: &[String]) -> Vec<String> {
    let standard = args.iter().any(|arg| {
        matches!(
            arg.to_ascii_lowercase().as_str(),
            "/verysilent" | "/silent" | "/quiet"
        )
    });
    if standard {
        args.to_vec()
    } else {
        QUIET.split_whitespace().map(str::to_owned).collect()
    }
}

/// The installer extracted from memory. Holding `held` open with only read
/// sharing keeps another program of this user from changing the file while it
/// runs, and it is removed when this value drops.
struct TempInstaller {
    folder: PathBuf,
    path: PathBuf,
    held: Option<std::fs::File>,
}

impl TempInstaller {
    fn extract() -> io::Result<Self> {
        const SHARE_READ: u32 = 1;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let folder =
            std::env::temp_dir().join(format!("snaplauncher-setup-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(format!("SnapLauncher-{VERSION}-installer.exe"));
        let mut file = std::fs::File::create_new(&path)?;
        file.write_all(INSTALLER)?;
        file.sync_all()?;
        drop(file);
        let mut held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ)
            .open(&path)?;
        let mut written = Vec::with_capacity(INSTALLER.len());
        Read::by_ref(&mut held)
            .take(INSTALLER.len() as u64 + 1)
            .read_to_end(&mut written)?;
        if written != INSTALLER {
            drop(held);
            let _ = std::fs::remove_dir_all(&folder);
            return Err(io::Error::other("the installer was changed"));
        }
        Ok(Self {
            folder,
            path,
            held: Some(held),
        })
    }
}

impl Drop for TempInstaller {
    fn drop(&mut self) {
        self.held.take();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert_eq!(compare_versions(VERSION), Found::Same);
        assert_eq!(compare_versions("0.0.1"), Found::Older("0.0.1".into()));
        assert_eq!(compare_versions("0.6.0"), Found::Older("0.6.0".into()));
        for newer in ["999.0.0", "999.10.0"] {
            assert_eq!(compare_versions(newer), Found::Newer(newer.into()));
        }
        assert_eq!(
            compare_versions("what is this"),
            Found::Older("what is this".into())
        );
    }

    #[test]
    fn only_a_clean_exit_counts_as_installed() {
        assert_eq!(meaning(Some(0)), Outcome::Installed);
        assert_eq!(meaning(Some(2)), Outcome::Declined);
        assert_eq!(meaning(Some(5)), Outcome::Declined);
        assert_eq!(meaning(Some(7)), Outcome::Refused);
        assert_eq!(meaning(Some(8)), Outcome::Refused);
        for code in [Some(1), Some(3), Some(4), Some(6), Some(259), None] {
            assert!(matches!(meaning(code), Outcome::Failed(_)), "{code:?}");
        }
    }

    #[test]
    fn silent_switches_are_detected_and_forwarded() {
        let verysilent = vec!["/VERYSILENT".to_owned(), "/DIR=C:\\Temp\\x".to_owned()];
        assert!(is_silent(&verysilent));
        assert_eq!(silent_arguments(&verysilent), verysilent);
        let own = vec!["--silent".to_owned()];
        assert!(is_silent(&own));
        assert_eq!(silent_arguments(&own)[0], "/SP-");
        assert!(!is_silent(&["--show".to_owned()]));
    }
}
