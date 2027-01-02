//! System commands.
use crate::shell::decode_oem;
use snap_core::model::{DesktopAction, PowerMode, SystemCommand};
use std::io;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::ptr;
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
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, EDataFlow, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
    eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_BINARY, REG_VALUE_TYPE, RegCloseKey,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Shutdown::{
    EWX_FORCEIFHUNG, EWX_LOGOFF, EWX_REBOOT, EWX_SHUTDOWN, EXIT_WINDOWS_FLAGS, ExitWindowsEx,
    LockWorkStation, SHUTDOWN_REASON,
};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_D, VK_F4, VK_LEFT, VK_LWIN, VK_MEDIA_NEXT_TRACK,
    VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_MEDIA_STOP, VK_RIGHT, VK_VOLUME_DOWN,
    VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::Shell::SHEmptyRecycleBinW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HWND_BROADCAST, PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND,
};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, PCWSTR, PWSTR};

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
        SystemCommand::SetVolume(percent) => set_volume(percent),
        SystemCommand::ToggleMicMute => toggle_mic_mute(),
        SystemCommand::MediaPlayPause => send_volume_key(VK_MEDIA_PLAY_PAUSE),
        SystemCommand::MediaNext => send_volume_key(VK_MEDIA_NEXT_TRACK),
        SystemCommand::MediaPrevious => send_volume_key(VK_MEDIA_PREV_TRACK),
        SystemCommand::MediaStop => send_volume_key(VK_MEDIA_STOP),
        SystemCommand::NextAudioOutput => next_audio_output(),
        SystemCommand::SetBrightness(percent) => set_brightness(percent),
        SystemCommand::PowerMode(mode) => set_power_mode(mode),
        SystemCommand::Desktop(action) => desktop_action(action),
        SystemCommand::NextWifiProfile => next_wifi_profile(),
    }
}

fn com_guard() -> io::Result<crate::shell::ComGuard> {
    crate::shell::ComGuard::init().map_err(|hr| error_to_io(hr.into()))
}

fn default_endpoint_volume(data_flow: EDataFlow) -> io::Result<IAudioEndpointVolume> {
    // SAFETY: COM is initialized by the caller on this thread and the enumerator coclass is registered.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(error_to_io)?;
    // SAFETY: enumerator is valid; eConsole is a valid role for the requested data flow.
    let device =
        unsafe { enumerator.GetDefaultAudioEndpoint(data_flow, eConsole) }.map_err(error_to_io)?;
    // SAFETY: device is a valid endpoint and no activation parameters are needed for volume control.
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.map_err(error_to_io)
}

fn set_volume(percent: u8) -> io::Result<()> {
    let _com = com_guard()?;
    let volume = default_endpoint_volume(eRender)?;
    let level = f32::from(percent.min(100)) / 100.0;
    // SAFETY: volume is a live endpoint; a null event context is allowed.
    unsafe { volume.SetMasterVolumeLevelScalar(level, ptr::null()) }.map_err(error_to_io)?;
    // SAFETY: volume is a live endpoint; setting the level explicitly unmutes output.
    unsafe { volume.SetMute(false, ptr::null()) }.map_err(error_to_io)
}

fn toggle_mic_mute() -> io::Result<()> {
    let _com = com_guard()?;
    let volume = default_endpoint_volume(eCapture)?;
    // SAFETY: volume is a live capture endpoint.
    let muted = unsafe { volume.GetMute() }.map_err(error_to_io)?.as_bool();
    // SAFETY: volume is a live capture endpoint; a null event context is allowed.
    unsafe { volume.SetMute(!muted, ptr::null()) }.map_err(error_to_io)
}

fn device_id(device: &IMMDevice) -> Option<String> {
    // SAFETY: device is a live endpoint; the returned string is freed by the guard.
    let id = unsafe { device.GetId() }.ok()?;
    let id = CoTaskPwstr(id);
    if id.0.is_null() {
        return None;
    }
    // SAFETY: the guard owns a null-terminated string valid until drop.
    unsafe { id.0.to_string() }.ok()
}

struct CoTaskPwstr(PWSTR);

impl Drop for CoTaskPwstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer is a COM allocation owned by this guard and freed once.
            unsafe { CoTaskMemFree(Some(self.0.as_ptr() as *const core::ffi::c_void)) };
        }
    }
}

/// Undocumented `IPolicyConfig` from mmdevapi, used to change the default audio endpoint.
#[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn get_mix_format(&self, device_name: PCWSTR, format: *mut *mut core::ffi::c_void) -> HRESULT;
    fn get_device_format(
        &self,
        device_name: PCWSTR,
        default: i32,
        format: *mut *mut core::ffi::c_void,
    ) -> HRESULT;
    fn reset_device_format(&self, device_name: PCWSTR) -> HRESULT;
    fn set_device_format(
        &self,
        device_name: PCWSTR,
        endpoint: *mut core::ffi::c_void,
        mix: *mut core::ffi::c_void,
    ) -> HRESULT;
    fn get_processing_period(
        &self,
        device_name: PCWSTR,
        default: i32,
        period: *mut i64,
        min_period: *mut i64,
    ) -> HRESULT;
    fn set_processing_period(&self, device_name: PCWSTR, period: *mut i64) -> HRESULT;
    fn get_share_mode(&self, device_name: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
    fn set_share_mode(&self, device_name: PCWSTR, mode: *mut core::ffi::c_void) -> HRESULT;
    fn get_property_value(
        &self,
        device_name: PCWSTR,
        key: *const core::ffi::c_void,
        value: *mut core::ffi::c_void,
    ) -> HRESULT;
    fn set_property_value(
        &self,
        device_name: PCWSTR,
        key: *const core::ffi::c_void,
        value: *mut core::ffi::c_void,
    ) -> HRESULT;
    fn set_default_endpoint(&self, device_name: PCWSTR, role: u32) -> HRESULT;
    fn set_endpoint_visibility(&self, device_name: PCWSTR, visible: i32) -> HRESULT;
}

const POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

fn next_audio_output() -> io::Result<()> {
    let _com = com_guard()?;
    // SAFETY: COM is initialized and the enumerator coclass is registered.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(error_to_io)?;
    // SAFETY: enumerator is valid; eRender lists playback endpoints.
    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(error_to_io)?;
    // SAFETY: collection is valid.
    let count = unsafe { collection.GetCount() }.map_err(error_to_io)?;
    let mut ids = Vec::new();
    for index in 0..count {
        // SAFETY: index is within the collection's count.
        if let Ok(device) = unsafe { collection.Item(index) }
            && let Some(id) = device_id(&device)
        {
            ids.push(id);
        }
    }
    if ids.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Only one audio output device is available. Choose another in Windows sound settings.",
        ));
    }
    // SAFETY: enumerator is valid; a missing default endpoint is handled as None.
    let current = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .ok()
        .and_then(|device| device_id(&device));
    let next = match current.and_then(|id| ids.iter().position(|candidate| *candidate == id)) {
        Some(index) => (index + 1) % ids.len(),
        None => 0,
    };
    // SAFETY: COM is initialized; the policy config coclass is registered on supported Windows versions.
    let policy: IPolicyConfig = unsafe { CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "Switching audio output is not supported on this Windows version. Choose a device in Windows sound settings.",
            )
        })?;
    let device_name = HSTRING::from(ids[next].as_str());
    // SAFETY: device_name outlives every call below; its pointer is NUL-terminated.
    let device_name = PCWSTR(device_name.as_ptr());
    for role in [eConsole, eMultimedia, eCommunications] {
        // SAFETY: policy is valid, device_name is a live endpoint id, and role is a valid ERole.
        unsafe { policy.set_default_endpoint(device_name, role.0 as u32) }
            .ok()
            .map_err(error_to_io)?;
    }
    Ok(())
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
    with_brightness(|minimum, current, maximum| {
        let step = (maximum.saturating_sub(minimum) / 10).max(1);
        if up {
            current.saturating_add(step).min(maximum)
        } else {
            current.saturating_sub(step).max(minimum)
        }
    })
}

fn set_brightness(percent: u8) -> io::Result<()> {
    let percent = u64::from(percent.min(100));
    with_brightness(|minimum, _current, maximum| {
        let span = u64::from(maximum.saturating_sub(minimum));
        minimum + (span * percent / 100) as u32
    })
}

/// Applies `target` to the first physical monitor under the cursor that supports
/// brightness control, given its (minimum, current, maximum) levels.
fn with_brightness(target: impl FnOnce(u32, u32, u32) -> u32) -> io::Result<()> {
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
        let next = target(minimum, current, maximum).clamp(minimum, maximum);
        // SAFETY: handle is live and next is clamped to the supported range.
        if unsafe { SetMonitorBrightness(handle, next) } == 0 {
            return Err(brightness_unsupported());
        }
        return Ok(());
    }
    Err(brightness_unsupported())
}

fn set_power_mode(mode: PowerMode) -> io::Result<()> {
    let (guid, name) = match mode {
        PowerMode::Balanced => ("381b4222-f694-41f0-9685-ff5bb260df2e", "Balanced"),
        PowerMode::HighPerformance => ("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", "High performance"),
        PowerMode::PowerSaver => ("a1841308-3541-4fab-bc81-f71556f20b4a", "Power saver"),
    };
    let status = Command::new("powercfg.exe")
        .args(["/setactive", guid])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Windows could not switch to the {name} power plan. It may be hidden in Windows power settings."
        )))
    }
}

fn desktop_action(action: DesktopAction) -> io::Result<()> {
    match action {
        DesktopAction::Left => send_shortcut(&[VK_LWIN, VK_CONTROL], VK_LEFT),
        DesktopAction::Right => send_shortcut(&[VK_LWIN, VK_CONTROL], VK_RIGHT),
        DesktopAction::New => send_shortcut(&[VK_LWIN, VK_CONTROL], VK_D),
        DesktopAction::Close => send_shortcut(&[VK_LWIN, VK_CONTROL], VK_F4),
    }
}

fn send_shortcut(modifiers: &[VIRTUAL_KEY], key: VIRTUAL_KEY) -> io::Result<()> {
    let key_input = |vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let mut inputs = Vec::with_capacity((modifiers.len() + 1) * 2);
    for modifier in modifiers {
        inputs.push(key_input(*modifier, KEYBD_EVENT_FLAGS(0)));
    }
    inputs.push(key_input(key, KEYBD_EVENT_FLAGS(0)));
    inputs.push(key_input(key, KEYEVENTF_KEYUP));
    for modifier in modifiers.iter().rev() {
        inputs.push(key_input(*modifier, KEYEVENTF_KEYUP));
    }
    // SAFETY: inputs is a valid INPUT slice and size_of::<INPUT>() is its element size.
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent == inputs.len() as u32 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn netsh_wlan(args: &[&str]) -> io::Result<String> {
    let output = Command::new("netsh.exe")
        .arg("wlan")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()?;
    if !output.status.success() {
        let stderr = decode_oem(&output.stderr);
        let stdout = decode_oem(&output.stdout);
        let message = if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        };
        return Err(io::Error::other(format!(
            "netsh wlan failed: {}",
            message.trim()
        )));
    }
    Ok(decode_oem(&output.stdout))
}

fn parse_wifi_ssid(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("SSID") else {
            continue;
        };
        if rest.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_') {
            continue;
        }
        let Some((_, value)) = rest.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        return Some(value.to_owned());
    }
    None
}

fn parse_wifi_profiles(output: &str) -> Vec<String> {
    let mut profiles = Vec::new();
    for line in output.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if !key.to_ascii_lowercase().contains("profile") {
            continue;
        }
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if !profiles.iter().any(|profile| profile == value) {
            profiles.push(value.to_owned());
        }
    }
    profiles
}

fn choose_next_wifi_profile<'a>(
    profiles: &'a [String],
    current: Option<&str>,
) -> Option<&'a String> {
    if profiles.is_empty() {
        return None;
    }
    let index = current
        .and_then(|current| profiles.iter().position(|profile| profile == current))
        .map_or(0, |index| (index + 1) % profiles.len());
    profiles.get(index)
}

/// Connects to the stored Wi-Fi profile named `profile` with `netsh wlan connect`.
pub fn connect_wifi(profile: &str) -> io::Result<()> {
    let profile = profile.trim();
    if profile.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "A Wi-Fi profile name is required.",
        ));
    }
    netsh_wlan(&["connect", &format!("name={profile}")]).map(|_| ())
}

fn next_wifi_profile() -> io::Result<()> {
    let interfaces = netsh_wlan(&["show", "interfaces"])?;
    let current = parse_wifi_ssid(&interfaces);
    let profiles_output = netsh_wlan(&["show", "profiles"])?;
    let profiles = parse_wifi_profiles(&profiles_output);
    let next = choose_next_wifi_profile(&profiles, current.as_deref()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "No saved Wi-Fi networks were found.",
        )
    })?;
    connect_wifi(next)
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

    #[test]
    fn wifi_interface_ssid_is_read_without_confusing_bssid() {
        let output = "There is 1 interface on the system:\r\n\r\n    Name                   : Wi-Fi\r\n    State                  : connected\r\n    SSID                   : HomeNet\r\n    BSSID                  : aa:bb:cc:dd:ee:ff\r\n";
        assert_eq!(parse_wifi_ssid(output).as_deref(), Some("HomeNet"));
        let disconnected = "    Name                   : Wi-Fi\r\n    SSID                   : \r\n    BSSID                  : aa:bb:cc:dd:ee:ff\r\n";
        assert_eq!(parse_wifi_ssid(disconnected), None);
        let with_bssid_only = "    BSSID                  : aa:bb:cc:dd:ee:ff\r\n";
        assert_eq!(parse_wifi_ssid(with_bssid_only), None);
    }

    #[test]
    fn wifi_profiles_are_listed_in_order_without_headers() {
        let output = "Profiles on interface Wi-Fi:\r\n\r\nGroup policy profiles (read only)\r\n---------------------------------\r\n\r\nUser profiles\r\n-------------\r\n    All User Profile     : HomeNet\r\n    All User Profile     : Café 5G\r\n    All User Profile     : HomeNet\r\n";
        assert_eq!(parse_wifi_profiles(output), vec!["HomeNet", "Café 5G"]);
    }

    #[test]
    fn next_wifi_profile_cycles_from_the_current_network() {
        let profiles = vec!["HomeNet".to_owned(), "Cafe".to_owned(), "Office".to_owned()];
        assert_eq!(
            choose_next_wifi_profile(&profiles, Some("HomeNet")).map(String::as_str),
            Some("Cafe")
        );
        assert_eq!(
            choose_next_wifi_profile(&profiles, Some("Office")).map(String::as_str),
            Some("HomeNet")
        );
        assert_eq!(
            choose_next_wifi_profile(&profiles, Some("Unknown")).map(String::as_str),
            Some("HomeNet")
        );
        assert_eq!(
            choose_next_wifi_profile(&profiles, None).map(String::as_str),
            Some("HomeNet")
        );
        assert_eq!(choose_next_wifi_profile(&[], None), None);
    }
}
