//! Pasting.
use core::ffi::c_void;
use std::io;
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow};
use windows::core::w;

// WinUser.h's predefined clipboard format. No OLE APIs are needed.
const CF_UNICODETEXT: u32 = 13;
const OPEN_RETRIES: usize = 50;
const OPEN_RETRY_DELAY: Duration = Duration::from_millis(5);
const FOREGROUND_TIMEOUT: Duration = Duration::from_millis(500);
const FOREGROUND_POLL: Duration = Duration::from_millis(10);

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: the clipboard was opened by the matching open_clipboard call.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn open_clipboard() -> io::Result<ClipboardGuard> {
    let mut last_error = None;
    for attempt in 0..OPEN_RETRIES {
        // SAFETY: OpenClipboard takes no borrowed pointers and its handle is closed by the guard.
        match unsafe { OpenClipboard(None) } {
            Ok(()) => return Ok(ClipboardGuard),
            Err(error) => {
                last_error = Some(error);
                if attempt + 1 < OPEN_RETRIES {
                    thread::sleep(OPEN_RETRY_DELAY);
                }
            }
        }
    }
    let error = match last_error {
        Some(error) => io::Error::from(error),
        None => io::Error::new(io::ErrorKind::WouldBlock, "clipboard is busy"),
    };
    Err(error)
}

fn windows_text(text: &str) -> Vec<u16> {
    // Convert directly into the terminated UTF-16 buffer, without a second
    // full-size UTF-8 copy of the normalized text.
    let mut wide = Vec::with_capacity(text.len() + 1);
    let mut after_cr = false;
    for unit in text.encode_utf16() {
        match unit {
            13 => wide.extend_from_slice(&[13, 10]),
            10 if after_cr => {}
            10 => wide.extend_from_slice(&[13, 10]),
            _ => wide.push(unit),
        }
        after_cr = unit == 13;
    }
    wide.push(0);
    wide
}

fn decode_text(units: &[u16], max_bytes: usize) -> Option<String> {
    let mut text = String::with_capacity(units.len().min(max_bytes));
    let mut after_cr = false;
    for ch in char::decode_utf16(units.iter().copied()) {
        let ch = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
        match ch {
            '\r' => text.push('\n'),
            '\n' if after_cr => {}
            _ => text.push(ch),
        }
        if text.len() > max_bytes {
            return None;
        }
        after_cr = ch == '\r';
    }
    Some(text)
}

fn free_global(global: HGLOBAL) {
    // SAFETY: global came from GlobalAlloc and is unowned; windows 0.62 maps GlobalFree's NULL success result to Err, so ignore it.
    unsafe {
        let _ = GlobalFree(Some(global));
    }
}

fn unlock_global(global: HGLOBAL) {
    // SAFETY: global is locked by the caller; GlobalUnlock reports FALSE on the final unlock with ERROR_SUCCESS, so ignore it.
    unsafe {
        let _ = GlobalUnlock(global);
    }
}

fn read_unicode_text(max_bytes: usize) -> Option<String> {
    // SAFETY: CF_UNICODETEXT is a built-in format; the returned handle stays owned by the clipboard.
    let data = unsafe { GetClipboardData(CF_UNICODETEXT) }.ok()?;
    let global = HGLOBAL(data.0);
    // SAFETY: global is a valid clipboard HGLOBAL owned by the clipboard for this call.
    let ptr = unsafe { GlobalLock(global) } as *const u16;
    if ptr.is_null() {
        return None;
    }
    // SAFETY: GlobalSize reports the byte length of the locked clipboard block.
    let bytes = unsafe { GlobalSize(global) };
    // CRLF is the greatest possible contraction: two units per UTF-8 byte.
    // Check the terminator too; GlobalSize may include allocator padding.
    let limit = max_bytes.saturating_mul(2);
    let max_units = (bytes / size_of::<u16>()).min(limit.saturating_add(1));
    let mut len = 0usize;
    // SAFETY: only read within the locked block, stopping at its first NUL.
    while len < max_units && unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    let text = if len > limit {
        None
    } else {
        // SAFETY: the preceding scan established len initialized UTF-16 units.
        decode_text(unsafe { std::slice::from_raw_parts(ptr, len) }, max_bytes)
    };
    unlock_global(global);
    text
}

pub(crate) fn clipboard_text_for_history() -> Option<String> {
    // SAFETY: querying available formats does not require opening the clipboard.
    unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.ok()?;
    let _guard = open_clipboard().ok()?;
    // SAFETY: RegisterClipboardFormatW only registers/returns a format id.
    let exclude =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    // SAFETY: clipboard is open on this thread.
    if exclude != 0 && unsafe { IsClipboardFormatAvailable(exclude) }.is_ok() {
        return None;
    }
    // SAFETY: RegisterClipboardFormatW only registers/returns a format id.
    let include = unsafe { RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")) };
    // SAFETY: clipboard is open on this thread.
    if include != 0 && unsafe { IsClipboardFormatAvailable(include) }.is_ok() {
        // SAFETY: the format exists and the clipboard is open on this thread.
        let data = unsafe { GetClipboardData(include) }.ok()?;
        let global = HGLOBAL(data.0);
        // SAFETY: the clipboard owns this HGLOBAL until we close it.
        if unsafe { GlobalSize(global) } < size_of::<u32>() {
            return None;
        }
        // SAFETY: global is a valid clipboard HGLOBAL.
        let ptr = unsafe { GlobalLock(global) } as *const u32;
        if ptr.is_null() {
            return None;
        }
        // SAFETY: checked the block size and lock; no alignment assumption.
        let value = unsafe { ptr::read_unaligned(ptr) };
        unlock_global(global);
        if value == 0 {
            return None;
        }
    }
    read_unicode_text(snap_core::clipboard::MAX_TEXT_BYTES)
}

/// Replace the clipboard with Unicode text, normalizing newlines for Windows.
pub fn set_clipboard_text(text: &str) -> io::Result<()> {
    let wide = windows_text(text);
    let bytes = wide.len() * size_of::<u16>();
    let _guard = open_clipboard()?;
    // SAFETY: GlobalAlloc allocates movable global memory; failure returns Err.
    let global = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }?;
    // SAFETY: global is a valid HGLOBAL and remains locked until unlock_global.
    let locked = unsafe { GlobalLock(global) };
    if locked.is_null() {
        free_global(global);
        return Err(io::Error::last_os_error());
    }
    // SAFETY: locked points to at least bytes bytes of writable global memory.
    unsafe {
        ptr::copy_nonoverlapping(wide.as_ptr(), locked as *mut u16, wide.len());
    }
    unlock_global(global);
    // SAFETY: clipboard is open on this thread; emptying releases only the old contents.
    if let Err(error) = unsafe { EmptyClipboard() } {
        free_global(global);
        return Err(error.into());
    }
    // SAFETY: ownership of global transfers to the clipboard on success; on failure we free it.
    match unsafe { SetClipboardData(CF_UNICODETEXT, Some(HANDLE(global.0))) } {
        Ok(_) => Ok(()),
        Err(error) => {
            free_global(global);
            Err(error.into())
        }
    }
}

/// Read Unicode text for an explicit paste, not for history capture.
pub fn clipboard_text() -> Option<String> {
    let _guard = open_clipboard().ok()?;
    read_unicode_text(usize::MAX)
}

fn modifier(released: &mut Vec<INPUT>, vk: VIRTUAL_KEY) {
    // SAFETY: GetAsyncKeyState only reads the thread's key state.
    let state = unsafe { GetAsyncKeyState(i32::from(vk.0)) };
    if (state as u16 & 0x8000) == 0 {
        return;
    }
    released.push(keyboard_input(vk, KEYEVENTF_KEYUP));
}

fn keyboard_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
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
    }
}

fn release_modifiers() -> io::Result<()> {
    let mut inputs = Vec::new();
    for vk in [
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_LMENU,
        VK_RMENU,
        VK_LWIN,
        VK_RWIN,
    ] {
        modifier(&mut inputs, vk);
    }
    if inputs.is_empty() {
        return Ok(());
    }
    // SAFETY: inputs is a valid slice of INPUT structs with the correct size.
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn send_ctrl_v() -> io::Result<()> {
    let inputs = [
        keyboard_input(VK_LCONTROL, KEYBD_EVENT_FLAGS(0)),
        keyboard_input(VK_V, KEYBD_EVENT_FLAGS(0)),
        keyboard_input(VK_V, KEYEVENTF_KEYUP),
        keyboard_input(VK_LCONTROL, KEYEVENTF_KEYUP),
    ];
    // SAFETY: inputs is a valid array of INPUT structs with the correct size.
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Focuses `hwnd`, waits until it is in front (at most 500 ms), releases held
/// modifiers and sends Ctrl+V. Call off the UI thread.
pub fn paste_into(hwnd: isize) -> io::Result<()> {
    let target = HWND(hwnd as *mut c_void);
    // SAFETY: IsWindow validates the caller-provided handle.
    if !unsafe { IsWindow(Some(target)) }.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "window does not exist",
        ));
    }
    // Activation is asynchronous: an error now may still come good below.
    let focused = crate::window::focus(hwnd);
    let started = Instant::now();
    let mut front = false;
    while started.elapsed() < FOREGROUND_TIMEOUT {
        // SAFETY: GetForegroundWindow has no preconditions.
        if unsafe { GetForegroundWindow() } == target {
            front = true;
            break;
        }
        thread::sleep(FOREGROUND_POLL);
    }
    if !front {
        // SAFETY: GetForegroundWindow has no preconditions.
        front = unsafe { GetForegroundWindow() } == target;
    }
    if !front {
        focused?;
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "window did not come to the front",
        ));
    }
    release_modifiers()?;
    send_ctrl_v()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_utf16_handles_mixed_newlines_surrogates_and_utf8_limits() {
        let wide = windows_text("é\r\n水\n𐐀\r\rZ");
        let expected: Vec<_> = "é\r\n水\r\n𐐀\r\n\r\nZ\0".encode_utf16().collect();
        assert_eq!(wide, expected);
        let text = "é\n水\n𐐀\n\nZ";
        let units = &wide[..wide.len() - 1];
        assert_eq!(decode_text(units, text.len()).as_deref(), Some(text));
        assert_eq!(decode_text(units, text.len() - 1), None);
        assert_eq!(decode_text(&[13, 10, 13, 10], 2).as_deref(), Some("\n\n"));
        assert_eq!(decode_text(&[0xd800], 3).as_deref(), Some("\u{fffd}"));
    }

    #[test]
    fn clipboard_round_trip_preserves_non_ascii_text() {
        let original = "héllo wörld\n日本語 🚀\nlast";
        set_clipboard_text(original).expect("set clipboard");
        assert_eq!(clipboard_text().as_deref(), Some(original));
    }

    #[test]
    fn clipboard_normalizes_line_endings() {
        set_clipboard_text("one\r\ntwo\nthree\rfour").expect("set clipboard");
        assert_eq!(clipboard_text().as_deref(), Some("one\ntwo\nthree\nfour"));
    }
}
