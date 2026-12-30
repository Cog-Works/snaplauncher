//! Which graphics API and card the launcher draws with.
use std::io;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1, IDXGIFactory6,
};
use windows::Win32::System::Environment::SetEnvironmentVariableW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, w};

const PREFERENCES: windows::core::PCWSTR = w!("Software\\Microsoft\\DirectX\\UserGpuPreferences");

/// Has zgx draw with Direct3D 11, which starts in half the time of its
/// Direct3D 12 and takes less memory. Without it, zgx goes on to that one.
/// Before the first window. `ZGX_D3D11=0` keeps it off.
pub fn use_direct3d_11() {
    if std::env::var_os("ZGX_D3D11").is_some() {
        return;
    }
    // SAFETY: both strings are static and terminated.
    let _ = unsafe { SetEnvironmentVariableW(w!("ZGX_D3D11"), w!("1")) };
}

/// zgx draws on the card that uses the least power. Where the display hangs
/// off another one, every frame is copied across and comes a refresh later:
/// there, asks Windows to draw this program on the fast card from its next
/// start. A choice the user made in Windows' graphics settings stands, and so
/// does the battery of a PC that has one.
pub fn draw_where_shown() -> io::Result<()> {
    if has_battery() || shown_by_low_power_card()? {
        return Ok(());
    }
    let program = HSTRING::from(std::env::current_exe()?.as_os_str());
    // SAFETY: only asks whether the value is there.
    let chosen = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PREFERENCES,
            &program,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    };
    if chosen == ERROR_SUCCESS {
        return Ok(());
    }
    let value: Vec<u16> = "GpuPreference=2;\0".encode_utf16().collect();
    // SAFETY: value is a terminated string of the length given, in bytes.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PREFERENCES,
            &program,
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            size_of_val(value.as_slice()) as u32,
        )
    }
    .ok()?;
    Ok(())
}

fn has_battery() -> bool {
    const NO_BATTERY: u8 = 128;
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: status is a valid out-pointer.
    unsafe { GetSystemPowerStatus(&mut status) }.is_err() || status.BatteryFlag & NO_BATTERY == 0
}

fn shown_by_low_power_card() -> io::Result<bool> {
    // SAFETY: plain DXGI calls on a factory made here.
    unsafe {
        let factory: IDXGIFactory6 = CreateDXGIFactory1()?;
        let card: IDXGIAdapter1 =
            factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_MINIMUM_POWER)?;
        Ok(card.EnumOutputs(0).is_ok())
    }
}
