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
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsWindow};
use windows::core::w;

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

fn crlf(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                out.push_str("\r\n");
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            '\n' => out.push_str("\r\n"),
            _ => out.push(ch),
        }
    }
    out
}

fn lf(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            _ => out.push(ch),
        }
    }
    out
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

fn read_unicode_text() -> Option<String> {
    // SAFETY: CF_UNICODETEXT is a built-in format; the returned handle stays owned by the clipboard.
    let data = unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) }.ok()?;
    let global = HGLOBAL(data.0);
    // SAFETY: global is a valid clipboard HGLOBAL owned by the clipboard for this call.
    let ptr = unsafe { GlobalLock(global) } as *const u16;
    if ptr.is_null() {
        return None;
    }
    // SAFETY: GlobalSize reports the byte length of the locked clipboard block.
    let bytes = unsafe { GlobalSize(global) };
    let max_units = bytes / size_of::<u16>();
    let mut len = 0usize;
    // SAFETY: len stays below max_units and the clipboard text is NUL-terminated within the block.
    while len < max_units && unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: ptr points to len initialized UTF-16 units in the locked block.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    let text = String::from_utf16_lossy(slice);
    unlock_global(global);
    Some(lf(&text))
}

pub(crate) fn clipboard_text_for_history() -> Option<String> {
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
    read_unicode_text()
}

/// Replace the clipboard with Unicode text, normalizing newlines for Windows.
pub fn set_clipboard_text(text: &str) -> io::Result<()> {
    let normalized = crlf(text);
    let mut wide: Vec<u16> = normalized.encode_utf16().collect();
    wide.push(0);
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
    match unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(global.0))) } {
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
    read_unicode_text()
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
