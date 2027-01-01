//! System commands.
use snap_core::model::SystemCommand;
use std::io;
use std::thread;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NOT_ALL_ASSIGNED, ERROR_SUCCESS, GetLastError, HANDLE,
    LPARAM, LUID, POINT, RPC_E_CHANGED_MODE, S_FALSE, S_OK, SetLastError, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_BINARY, REG_VALUE_TYPE, RegCloseKey,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Shutdown::{
    EWX_FORCEIFHUNG, EWX_LOGOFF, EWX_REBOOT, EWX_SHUTDOWN, EXIT_WINDOWS_FLAGS, ExitWindowsEx,
    LockWorkStation, SHUTDOWN_REASON,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::Shell::SHEmptyRecycleBinW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HWND_BROADCAST, PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND,
};
use windows::core::{HSTRING, PCWSTR};

/// Request a system action, returning any immediate Windows error.
pub fn run(command: SystemCommand) -> io::Result<()> {
    match command {
        SystemCommand::Lock => {
            // SAFETY: LockWorkStation has no arguments or preconditions.
            unsafe { LockWorkStation() }.map_err(error_to_io)
        }
        SystemCommand::Sleep => {
            // SAFETY: SetSuspendState takes plain values; sleep (not hibernate), no force.
            if unsafe { SetSuspendState(false, false, false) } {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        SystemCommand::Restart => {
            enable_shutdown_privilege()?;
            exit_windows(EWX_REBOOT)
        }
        SystemCommand::ShutDown => {
            enable_shutdown_privilege()?;
            exit_windows(EWX_SHUTDOWN)
        }
        SystemCommand::SignOut => {
            enable_shutdown_privilege()?;
            exit_windows(EWX_LOGOFF)
        }
        SystemCommand::EmptyRecycleBin => {
            // SAFETY: null window and root, and zero flags means show the confirmation dialog.
            unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), 0) }.map_err(error_to_io)
        }
        SystemCommand::VolumeUp => send_volume_key(VK_VOLUME_UP),
        SystemCommand::VolumeDown => send_volume_key(VK_VOLUME_DOWN),
        SystemCommand::ToggleMute => send_volume_key(VK_VOLUME_MUTE),
        SystemCommand::DisplayOff => display_off(),
        SystemCommand::BrightnessUp => adjust_brightness(true),
        SystemCommand::BrightnessDown => adjust_brightness(false),
        SystemCommand::ToggleWifi => {
            toggle_radio(RadioKind::WiFi, "Turn Wi-Fi on in Windows Settings first.")
        }
        SystemCommand::ToggleBluetooth => toggle_radio(
            RadioKind::Bluetooth,
            "Turn Bluetooth on in Windows Settings first.",
        ),
        SystemCommand::ToggleNightLight => toggle_night_light(),
    }
}

fn display_off() -> io::Result<()> {
    // SAFETY: HWND_BROADCAST with WM_SYSCOMMAND and SC_MONITORPOWER takes plain values.
    unsafe {
        PostMessageW(
            Some(HWND_BROADCAST),
            WM_SYSCOMMAND,
            WPARAM(SC_MONITORPOWER as usize),
            LPARAM(2),
        )
    }
    .map_err(error_to_io)
}

fn brightness_unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "This display's brightness cannot be changed from here.",
    )
}

fn monitor_under_cursor() -> HMONITOR {
    let mut point = POINT::default();
    // SAFETY: point is a valid POINT out-pointer.
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        point = POINT { x: 0, y: 0 };
    }
    // SAFETY: MonitorFromPoint with MONITOR_DEFAULTTONEAREST always returns a monitor.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    if !monitor.0.is_null() {
        return monitor;
    }
    // SAFETY: the origin with MONITOR_DEFAULTTOPRIMARY yields the primary monitor.
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

struct PhysicalMonitors(Vec<PHYSICAL_MONITOR>);

impl Drop for PhysicalMonitors {
    fn drop(&mut self) {
        // SAFETY: the slice came from GetPhysicalMonitorsFromHMONITOR and is destroyed once.
        let _ = unsafe { DestroyPhysicalMonitors(&self.0) };
    }
}

fn adjust_brightness(up: bool) -> io::Result<()> {
    let monitor = monitor_under_cursor();
    let mut count = 0u32;
    // SAFETY: monitor is valid and count is a valid out-pointer.
    if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) }.is_err()
        || count == 0
    {
        return Err(brightness_unsupported());
    }
    let mut physical = vec![PHYSICAL_MONITOR::default(); count as usize];
    // SAFETY: physical has count entries, matching the array size the call expects.
    if unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, &mut physical) }.is_err() {
        return Err(brightness_unsupported());
    }
    let physical = PhysicalMonitors(physical);
    for monitor in &physical.0 {
        let handle = monitor.hPhysicalMonitor;
        let mut minimum = 0u32;
        let mut current = 0u32;
        let mut maximum = 0u32;
        // SAFETY: handle is a live physical monitor handle; out-pointers are valid.
        let supported =
            unsafe { GetMonitorBrightness(handle, &mut minimum, &mut current, &mut maximum) };
        if supported == 0 || minimum >= maximum {
            continue;
        }
        let step = (maximum.saturating_sub(minimum) / 10).max(1);
        let next = if up {
            current.saturating_add(step).min(maximum)
        } else {
            current.saturating_sub(step).max(minimum)
        };
        // SAFETY: handle is live and next is clamped to the supported range.
        if unsafe { SetMonitorBrightness(handle, next) } == 0 {
            return Err(brightness_unsupported());
        }
        return Ok(());
    }
    Err(brightness_unsupported())
}

fn toggle_radio(kind: RadioKind, off_hint: &'static str) -> io::Result<()> {
    // WinRT async and COM should not run on the UI thread's apartment, so the
    // whole toggle runs on a short-lived MTA worker.
    thread::Builder::new()
        .name("snaplauncher-radio".to_owned())
        .spawn(move || {
            // SAFETY: initializes COM for this worker thread; matched by CoUninitialize below.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let uninit = hr == S_OK || hr == S_FALSE;
            if !uninit && hr != RPC_E_CHANGED_MODE {
                return Err(io::Error::from_raw_os_error(hr.0));
            }
            let result = toggle_radio_here(kind, off_hint);
            if uninit {
                // SAFETY: balances the successful CoInitializeEx above.
                unsafe { CoUninitialize() };
            }
            result
        })
        .map_err(io::Error::other)?
        .join()
        .map_err(|_| io::Error::other("the radio worker stopped unexpectedly"))?
}

fn toggle_radio_here(kind: RadioKind, off_hint: &'static str) -> io::Result<()> {
    let radios = Radio::GetRadiosAsync()
        .map_err(error_to_io)?
        .join()
        .map_err(error_to_io)?;
    let radio = radios
        .into_iter()
        .find(|radio| radio.Kind().ok() == Some(kind))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such radio was found"))?;
    let state = radio.State().map_err(error_to_io)?;
    let target = match state {
        RadioState::On => RadioState::Off,
        RadioState::Off => RadioState::On,
        _ => return Err(io::Error::new(io::ErrorKind::Unsupported, off_hint)),
    };
    let status = radio
        .SetStateAsync(target)
        .map_err(error_to_io)?
        .join()
        .map_err(error_to_io)?;
    if status != RadioAccessStatus::Allowed {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Windows did not allow changing the radio",
        ));
    }
    Ok(())
}

/// Toggles the night-light registry value, or opens the Settings page when
/// the undocumented value is missing or has an unfamiliar shape.
fn toggle_night_light() -> io::Result<()> {
    const KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\Cache\DefaultAccount\$$windows.data.bluelightreduction.bluelightreductionstate\Current";
    const VALUE_NAME: &str = "Data";
    const SETTINGS_URI: &str = "ms-settings:nightlight";
    let key_path = HSTRING::from(KEY_PATH);
    let value_name = HSTRING::from(VALUE_NAME);
    let mut raw = HKEY::default();
    // SAFETY: key_path is valid; raw receives the opened handle on success.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &key_path,
            None,
            KEY_READ | KEY_WRITE,
            &mut raw,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return crate::shell::open(SETTINGS_URI);
    }
    if status != ERROR_SUCCESS {
        return Err(win32_error_to_io(status));
    }
    let key = RegistryKey(raw);
    let mut kind = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    // SAFETY: key is valid; a null data pointer asks for the value's size.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            &value_name,
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return crate::shell::open(SETTINGS_URI);
    }
    if status != ERROR_SUCCESS {
        return Err(win32_error_to_io(status));
    }
    if kind != REG_BINARY {
        return crate::shell::open(SETTINGS_URI);
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: data has exactly size bytes; value_name outlives the call.
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            &value_name,
            None,
            Some(&mut kind),
            Some(data.as_mut_ptr()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(win32_error_to_io(status));
    }
    data.truncate(size as usize);
    // The night-light state is stored in an undocumented binary layout; if it
    // does not match what we know, send the user to the Settings page instead.
    let Some(toggled) = toggled_night_light_data(&data) else {
        return crate::shell::open(SETTINGS_URI);
    };
    // SAFETY: key is valid; value_name outlives the call; toggled is the new data.
    let status = unsafe { RegSetValueExW(key.0, &value_name, None, REG_BINARY, Some(&toggled)) };
    if status != ERROR_SUCCESS {
        return Err(win32_error_to_io(status));
    }
    Ok(())
}

fn toggled_night_light_data(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 21 {
        return None;
    }
    let mut out = data.to_vec();
    if out[20] == 16 {
        if out.len() < 22 {
            return None;
        }
        out.drain(20..22);
    } else {
        out.splice(20..20, [16u8, 0]);
    }
    Some(out)
}

fn win32_error_to_io(status: windows::Win32::Foundation::WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(status.0 as i32)
}

struct RegistryKey(HKEY);

impl Drop for RegistryKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the guard owns this registry key handle and closes it once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

fn exit_windows(flags: EXIT_WINDOWS_FLAGS) -> io::Result<()> {
    // SAFETY: the shutdown privilege was enabled before this call; reason zero is valid.
    unsafe { ExitWindowsEx(flags | EWX_FORCEIFHUNG, SHUTDOWN_REASON(0)) }.map_err(error_to_io)
}

fn enable_shutdown_privilege() -> io::Result<()> {
    let mut token = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a pseudo-handle; token is a valid out pointer.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    }
    .map_err(error_to_io)?;
    let token = TokenGuard(token);
    let mut luid = LUID::default();
    // SAFETY: SE_SHUTDOWN_NAME is a static string and luid is a valid out pointer.
    unsafe { LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid) }
        .map_err(error_to_io)?;
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: clears the calling thread's last error before checking the adjustment result.
    unsafe { SetLastError(ERROR_SUCCESS) };
    // SAFETY: token is valid and privileges is a correctly sized TOKEN_PRIVILEGES value.
    let adjusted = unsafe {
        AdjustTokenPrivileges(
            token.0,
            false,
            Some(&privileges as *const TOKEN_PRIVILEGES),
            0,
            None,
            None,
        )
    };
    // SAFETY: reads the calling thread's last error immediately after the token call.
    let last_error = unsafe { GetLastError() };
    adjusted.map_err(error_to_io)?;
    if last_error == ERROR_NOT_ALL_ASSIGNED {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "shutdown privilege was not granted",
        ));
    }
    Ok(())
}

fn send_volume_key(vk: VIRTUAL_KEY) -> io::Result<()> {
    let mut inputs = [INPUT::default(); 2];
    inputs[0] = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: KEYBD_EVENT_FLAGS(0),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    inputs[1] = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    // SAFETY: inputs is a valid two-element INPUT array and cbSize is its exact size.
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent == inputs.len() as u32 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn error_to_io(err: windows::core::Error) -> io::Error {
    let hr = err.code().0 as u32;
    let code = if hr & 0xFFFF_0000 == 0x8007_0000 {
        hr & 0xFFFF
    } else {
        hr
    };
    io::Error::from_raw_os_error(code as i32)
}

struct TokenGuard(HANDLE);

impl Drop for TokenGuard {
    fn drop(&mut self) {
        // SAFETY: the guard owns this process token handle and closes it once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn night_light_data_toggles_at_byte_twenty() {
        let mut off = vec![7u8; 20];
        off.extend_from_slice(&[0, 0, 5]);
        let on = toggled_night_light_data(&off).expect("off data toggles");
        assert_eq!(on.len(), off.len() + 2);
        assert_eq!(&on[20..22], &[16, 0]);
        assert_eq!(on[..20], off[..20]);
        assert_eq!(on[22..], off[20..]);
        let back = toggled_night_light_data(&on).expect("on data toggles");
        assert_eq!(back, off);
    }

    #[test]
    fn night_light_data_rejects_short_values() {
        assert_eq!(toggled_night_light_data(&[0u8; 20]), None);
        let mut short_on = vec![0u8; 21];
        short_on[20] = 16;
        assert_eq!(toggled_night_light_data(&short_on), None);
    }
}
