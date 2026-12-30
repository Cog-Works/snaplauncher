//! Opening things, and where the app keeps its own.
use snap_core::config::LocalTime;
use std::ffi::OsString;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
    WIN32_ERROR,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FOLDERID_RoamingAppData, ILCreateFromPathW, ILFree, KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI,
    SHELLEXECUTEINFOW, SHGetKnownFolderPath, SHOpenFolderAndSelectItems, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW, SW_SHOWNORMAL};
use windows::core::{GUID, HRESULT, HSTRING, PCWSTR, PWSTR};

/// ShellExecuteEx with the default verb: paths, URLs, `shell:` names.
pub fn open(target: &str) -> io::Result<()> {
    shell_execute(None, target, None)
}

/// The `runas` verb. The user declining UAC is Ok.
pub fn open_as_admin(target: &str) -> io::Result<()> {
    shell_execute(Some("runas"), target, None)
}

/// Explorer, with `path` selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    let _com = ComGuard::init().map_err(hresult_to_io)?;
    let wide = HSTRING::from(path);
    // SAFETY: wide is a valid path string; the returned PIDL is owned by the guard.
    let pidl = unsafe { ILCreateFromPathW(&wide) };
    if !pidl.is_null() {
        let guard = PidlGuard(pidl);
        // SAFETY: guard owns a valid absolute PIDL; null apidl with cidl 0 selects it.
        if unsafe { SHOpenFolderAndSelectItems(guard.0, None, 0) }.is_ok() {
            return Ok(());
        }
    }
    let params = format!("/select,\"{}\"", path.to_string_lossy());
    shell_execute(None, "explorer.exe", Some(&params))
}

/// Runs a script command without a console window: .ps1 by powershell
/// (-NoProfile -ExecutionPolicy Bypass -File), .py by py, .js by node,
/// .bat/.cmd/.exe directly. Doesn't wait.
pub fn run_script(path: &Path) -> io::Result<()> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    let mut command = match extension.as_str() {
        "ps1" => {
            let mut command = Command::new("powershell.exe");
            command
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(path);
            command
        }
        "py" => {
            let mut command = Command::new("py.exe");
            command.arg(path);
            command
        }
        "js" => {
            let mut command = Command::new("node.exe");
            command.arg(path);
            command
        }
        "bat" | "cmd" => {
            let mut command = Command::new("cmd.exe");
            command.raw_arg(batch_command_line(path));
            command
        }
        "exe" => Command::new(path),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported script extension",
            ));
        }
    };
    command.creation_flags(CREATE_NO_WINDOW.0);
    command.spawn()?;
    Ok(())
}

fn batch_command_line(path: &Path) -> OsString {
    let mut line = OsString::from("/d /s /c \"\"");
    line.push(path.as_os_str());
    line.push("\"\"");
    line
}

fn shell_execute(verb: Option<&str>, target: &str, params: Option<&str>) -> io::Result<()> {
    let _com = ComGuard::init().map_err(hresult_to_io)?;
    let file = HSTRING::from(target);
    let verb_wide = verb.map(HSTRING::from);
    let params_wide = params.map(HSTRING::from);
    let lp_verb = match &verb_wide {
        Some(wide) => PCWSTR::from_raw(wide.as_ptr()),
        None => PCWSTR::null(),
    };
    let lp_params = match &params_wide {
        Some(wide) => PCWSTR::from_raw(wide.as_ptr()),
        None => PCWSTR::null(),
    };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: lp_verb,
        lpFile: PCWSTR::from_raw(file.as_ptr()),
        lpParameters: lp_params,
        lpDirectory: PCWSTR::null(),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every pointer in info references a live HSTRING for the duration of the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(()),
        Err(err) if is_cancelled(&err) => Ok(()),
        Err(err) => Err(error_to_io(err)),
    }
}

fn is_cancelled(err: &windows::core::Error) -> bool {
    win32_code(err.code().0 as u32) == Some(ERROR_CANCELLED.0)
}

fn win32_code(hr: u32) -> Option<u32> {
    if hr & 0xFFFF_0000 == 0x8007_0000 {
        Some(hr & 0xFFFF)
    } else if hr <= 0xFFFF {
        Some(hr)
    } else {
        None
    }
}

fn error_to_io(err: windows::core::Error) -> io::Error {
    let hr = err.code().0 as u32;
    io::Error::from_raw_os_error(win32_code(hr).unwrap_or(hr) as i32)
}

fn hresult_to_io(hr: HRESULT) -> io::Error {
    let raw = hr.0 as u32;
    io::Error::from_raw_os_error(win32_code(raw).unwrap_or(raw) as i32)
}

fn win32_error_to_io(status: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(status.0 as i32)
}

/// %APPDATA%\SnapLauncher
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| known_folder(&FOLDERID_RoamingAppData));
    base.map_or_else(
        || PathBuf::from("SnapLauncher"),
        |base| base.join("SnapLauncher"),
    )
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

/// HKCU\…\Run, for this executable.
pub fn set_launch_at_login(on: bool) -> io::Result<()> {
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "SnapLauncher";
    let run_key = HSTRING::from(RUN_KEY);
    let value_name = HSTRING::from(VALUE_NAME);
    if on {
        let exe = std::env::current_exe()?;
        let mut wide = Vec::new();
        wide.push(b'"' as u16);
        wide.extend(exe.as_os_str().encode_wide());
        wide.push(b'"' as u16);
        wide.push(0);
        let mut data = Vec::with_capacity(wide.len() * 2);
        for unit in wide {
            data.extend_from_slice(&unit.to_le_bytes());
        }
        let mut key = HKEY::default();
        // SAFETY: run_key is valid; key receives the opened handle on success.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &run_key,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_error_to_io(status));
        }
        let key = KeyGuard(key);
        // SAFETY: key is valid; value_name and data outlive the call; data includes a null.
        let status = unsafe { RegSetValueExW(key.0, &value_name, None, REG_SZ, Some(&data)) };
        if status != ERROR_SUCCESS {
            return Err(win32_error_to_io(status));
        }
        Ok(())
    } else {
        let mut key = HKEY::default();
        // SAFETY: run_key is valid; key receives the opened handle on success.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &run_key, None, KEY_SET_VALUE, &mut key) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(win32_error_to_io(status));
        }
        let key = KeyGuard(key);
        // SAFETY: key is valid and value_name outlives the call.
        let status = unsafe { RegDeleteValueW(key.0, &value_name) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(win32_error_to_io(status))
        }
    }
}

/// Read the local calendar and clock for snippet expansion.
pub fn local_time() -> LocalTime {
    // SAFETY: GetLocalTime takes no arguments and returns a SYSTEMTIME value.
    let time = unsafe { GetLocalTime() };
    LocalTime {
        year: time.wYear,
        month: time.wMonth as u8,
        day: time.wDay as u8,
        hour: time.wHour as u8,
        minute: time.wMinute as u8,
    }
}

/// A blocking error box, for failures before there is a window.
pub fn error_box(message: &str) {
    let text = HSTRING::from(message);
    let caption = HSTRING::from("SnapLauncher");
    // SAFETY: both HSTRING buffers outlive the call and MessageBoxW only reads them.
    let _ = unsafe { MessageBoxW(None, &text, &caption, MB_OK | MB_ICONERROR) };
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

struct PidlGuard(*mut ITEMIDLIST);

impl Drop for PidlGuard {
    fn drop(&mut self) {
        // SAFETY: the guard owns this PIDL allocated by ILCreateFromPathW and frees it once.
        unsafe { ILFree(Some(self.0 as *const ITEMIDLIST)) };
    }
}

struct KeyGuard(HKEY);

impl Drop for KeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the guard owns this registry key handle and closes it once.
            let _ = unsafe { RegCloseKey(self.0) };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_ends_in_snaplauncher() {
        let dir = data_dir();
        assert_eq!(
            dir.file_name().and_then(|name| name.to_str()),
            Some("SnapLauncher")
        );
    }
}
