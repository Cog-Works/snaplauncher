//! System commands.
use snap_core::model::SystemCommand;
use std::io;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOT_ALL_ASSIGNED, ERROR_SUCCESS, GetLastError, HANDLE, LUID, SetLastError,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Power::SetSuspendState;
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
use windows::core::PCWSTR;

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
