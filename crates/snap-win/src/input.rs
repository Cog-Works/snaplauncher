//! Pasting.
use crate::image::{self, Pixels};
use core::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_V,
};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, IsWindow,
};
use windows::core::{PWSTR, w};

// WinUser.h's predefined clipboard formats. No OLE APIs are needed.
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const BITMAPINFOHEADER_BYTES: usize = 40;
const MAX_IMAGE_CLIP_BYTES: usize = 64 * 1024 * 1024;
const MAX_HISTORY_FILES: usize = 100;
const DROPFILES_HEADER_BYTES: usize = 20;
const PASTE_LEFT_DELAY: Duration = Duration::from_millis(30);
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

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: the handle came from OpenProcess and is owned by this guard.
            unsafe {
                let _ = CloseHandle(self.0);
            }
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

/// What the clipboard offered to history capture.
pub(crate) enum Copied {
    Text(String),
    Image(Vec<u8>),
    Files(Vec<PathBuf>),
}

/// Whether the clipboard content asks not to be kept by clipboard history
/// (password managers and similar). The clipboard must be open on this thread.
fn excluded_from_history() -> bool {
    // SAFETY: RegisterClipboardFormatW only registers or returns a format id.
    let exclude =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    // SAFETY: clipboard is open on this thread.
    if exclude != 0 && unsafe { IsClipboardFormatAvailable(exclude) }.is_ok() {
        return true;
    }
    // SAFETY: RegisterClipboardFormatW only registers or returns a format id.
    let include = unsafe { RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")) };
    // SAFETY: clipboard is open on this thread.
    if include != 0 && unsafe { IsClipboardFormatAvailable(include) }.is_ok() {
        // SAFETY: the format exists and the clipboard is open on this thread.
        let Some(data) = (unsafe { GetClipboardData(include) }).ok() else {
            return true;
        };
        let global = HGLOBAL(data.0);
        // SAFETY: the clipboard owns this HGLOBAL until it is closed.
        if unsafe { GlobalSize(global) } < size_of::<u32>() {
            return true;
        }
        // SAFETY: global is a valid clipboard HGLOBAL.
        let ptr = unsafe { GlobalLock(global) } as *const u32;
        if ptr.is_null() {
            return true;
        }
        // SAFETY: checked the block size and lock; no alignment assumption.
        let value = unsafe { ptr::read_unaligned(ptr) };
        unlock_global(global);
        if value == 0 {
            return true;
        }
    }
    false
}

fn read_format_bytes(format: u32) -> Option<Vec<u8>> {
    // SAFETY: format is one of the formats queried on the open clipboard.
    let data = unsafe { GetClipboardData(format) }.ok()?;
    let global = HGLOBAL(data.0);
    // SAFETY: GlobalSize reports the byte length of the clipboard block.
    let size = unsafe { GlobalSize(global) };
    if size == 0 || size > MAX_IMAGE_CLIP_BYTES {
        return None;
    }
    // SAFETY: global is a valid clipboard HGLOBAL.
    let ptr = unsafe { GlobalLock(global) } as *const u8;
    if ptr.is_null() {
        return None;
    }
    // SAFETY: the lock succeeded over `size` bytes; copy only within the block.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, size) }.to_vec();
    unlock_global(global);
    Some(bytes)
}

enum Captured {
    Png(Vec<u8>),
    Dib(Vec<u8>),
    Files(Vec<PathBuf>),
}

fn read_hdrop_paths() -> Option<Vec<PathBuf>> {
    // SAFETY: CF_HDROP was queried on the open clipboard.
    let data = unsafe { GetClipboardData(CF_HDROP) }.ok()?;
    let hdrop = HDROP(data.0);
    // SAFETY: DragQueryFileW with index 0xFFFFFFFF returns the file count.
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) }.min(MAX_HISTORY_FILES as u32);
    let mut paths = Vec::with_capacity(count as usize);
    for index in 0..count {
        // SAFETY: index is below the count reported by DragQueryFileW.
        let length = unsafe { DragQueryFileW(hdrop, index, None) };
        if length == 0 {
            continue;
        }
        let mut buffer = vec![0u16; length as usize + 1];
        // SAFETY: buffer has room for the reported length plus NUL.
        let copied = unsafe { DragQueryFileW(hdrop, index, Some(&mut buffer)) };
        if copied == 0 {
            continue;
        }
        let path = String::from_utf16_lossy(&buffer[..copied as usize]);
        if !path.is_empty() {
            paths.push(PathBuf::from(path));
        }
    }
    (!paths.is_empty()).then_some(paths)
}

/// Captures clipboard content for history. `images` includes copied pictures
/// and `files` includes copied file lists; non-blank text wins over both
/// because some apps offer them together. Only bytes and paths are copied
/// here; decoding happens off the host thread.
pub(crate) fn clipboard_for_history(images: bool, files: bool) -> Option<Copied> {
    let captured = {
        let _guard = open_clipboard().ok()?;
        if excluded_from_history() {
            return None;
        }
        if let Some(text) = read_unicode_text(snap_core::clipboard::MAX_TEXT_BYTES)
            && !text.trim().is_empty()
        {
            return Some(Copied::Text(text));
        }
        // SAFETY: IsClipboardFormatAvailable only queries a format id.
        let available = |format| unsafe { IsClipboardFormatAvailable(format) }.is_ok();
        let image = if images {
            // SAFETY: RegisterClipboardFormatW only registers or returns a format id.
            let png_format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
            if png_format != 0 && available(png_format) {
                read_format_bytes(png_format).map(Captured::Png)
            } else if available(CF_DIB) {
                read_format_bytes(CF_DIB).map(Captured::Dib)
            } else {
                None
            }
        } else {
            None
        };
        if image.is_some() {
            image
        } else if files && available(CF_HDROP) {
            read_hdrop_paths().map(Captured::Files)
        } else {
            None
        }
    }?;
    match captured {
        Captured::Png(bytes) => Some(Copied::Image(bytes)),
        Captured::Dib(bytes) => image::dib_to_bmp(&bytes).map(Copied::Image),
        Captured::Files(paths) => Some(Copied::Files(paths)),
    }
}

fn alloc_global<T: Copy>(items: &[T]) -> io::Result<HGLOBAL> {
    let bytes = items
        .len()
        .checked_mul(size_of::<T>())
        .filter(|bytes| *bytes > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty clipboard data"))?;
    // SAFETY: GlobalAlloc allocates movable global memory; failure returns Err.
    let global = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }?;
    // SAFETY: global is a valid HGLOBAL and remains locked until unlock_global.
    let locked = unsafe { GlobalLock(global) };
    if locked.is_null() {
        free_global(global);
        return Err(io::Error::last_os_error());
    }
    // SAFETY: locked points to at least bytes writable bytes, aligned for global memory.
    unsafe {
        ptr::copy_nonoverlapping(items.as_ptr(), locked as *mut T, items.len());
    }
    unlock_global(global);
    Ok(global)
}

fn empty_clipboard() -> io::Result<()> {
    // SAFETY: clipboard is open on this thread; emptying releases only the old contents.
    unsafe { EmptyClipboard() }.map_err(Into::into)
}

fn set_clipboard_data(format: u32, global: HGLOBAL) -> io::Result<()> {
    // SAFETY: ownership of global transfers to the clipboard on success; on failure we free it.
    match unsafe { SetClipboardData(format, Some(HANDLE(global.0))) } {
        Ok(_) => Ok(()),
        Err(error) => {
            free_global(global);
            Err(error.into())
        }
    }
}

/// Marks the open clipboard as written by SnapLauncher. The caller must keep
/// the clipboard open; failure is ignored because the primary format is what matters.
fn set_marker() {
    // SAFETY: RegisterClipboardFormatW only registers or returns a format id.
    let format = unsafe { RegisterClipboardFormatW(w!("SnapLauncherClipboardOwned")) };
    if format == 0 {
        return;
    }
    let Ok(global) = alloc_global(&[1u8]) else {
        return;
    };
    let _ = set_clipboard_data(format, global);
}

/// Whether the open clipboard carries the SnapLauncher ownership marker.
fn marker_available() -> bool {
    // SAFETY: RegisterClipboardFormatW only registers or returns a format id.
    let format = unsafe { RegisterClipboardFormatW(w!("SnapLauncherClipboardOwned")) };
    if format == 0 {
        return false;
    }
    // SAFETY: clipboard is open on this thread when this helper is called.
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

/// Whether the clipboard currently holds content written by SnapLauncher.
pub fn clipboard_owned_by_launcher() -> bool {
    let Ok(_guard) = open_clipboard() else {
        return false;
    };
    marker_available()
}

/// Empties the clipboard when SnapLauncher wrote it. Returns whether it was cleared.
pub fn clear_if_owned() -> bool {
    let Ok(_guard) = open_clipboard() else {
        return false;
    };
    if !marker_available() {
        return false;
    }
    empty_clipboard().is_ok()
}

/// Replace the clipboard with Unicode text, normalizing newlines for Windows.
pub fn set_clipboard_text(text: &str) -> io::Result<()> {
    let wide = windows_text(text);
    let _guard = open_clipboard()?;
    let global = alloc_global(&wide)?;
    if let Err(error) = empty_clipboard() {
        free_global(global);
        return Err(error);
    }
    let result = set_clipboard_data(CF_UNICODETEXT, global);
    if result.is_ok() {
        set_marker();
    }
    result
}

/// Replace the clipboard with a 32-bit bitmap and its PNG bytes.
pub fn set_clipboard_image(pixels: &Pixels, png: &[u8]) -> io::Result<()> {
    if png.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty PNG image",
        ));
    }
    let dib = dib_from_pixels(pixels)?;
    // SAFETY: RegisterClipboardFormatW only registers or returns a format id.
    let png_format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    if png_format == 0 {
        return Err(io::Error::last_os_error());
    }
    let _guard = open_clipboard()?;
    let png_global = alloc_global(png)?;
    let dib_global = match alloc_global(&dib) {
        Ok(global) => global,
        Err(error) => {
            free_global(png_global);
            return Err(error);
        }
    };
    if let Err(error) = empty_clipboard() {
        free_global(png_global);
        free_global(dib_global);
        return Err(error);
    }
    // Either format alone still pastes, and each call takes or frees its memory.
    let png = set_clipboard_data(png_format, png_global);
    let dib = set_clipboard_data(CF_DIB, dib_global);
    let result = dib.or(png);
    if result.is_ok() {
        set_marker();
    }
    result
}

fn dropfiles_payload(paths: &[PathBuf]) -> Vec<u8> {
    let mut wide_units = 0usize;
    for path in paths {
        wide_units += path.as_os_str().encode_wide().count() + 1;
    }
    // One NUL terminates each path and a second terminates the list.
    let mut payload = Vec::with_capacity(DROPFILES_HEADER_BYTES + (wide_units + 1) * 2);
    payload.extend_from_slice(&(DROPFILES_HEADER_BYTES as u32).to_le_bytes());
    payload.extend_from_slice(&0i32.to_le_bytes());
    payload.extend_from_slice(&0i32.to_le_bytes());
    payload.extend_from_slice(&0i32.to_le_bytes());
    payload.extend_from_slice(&1i32.to_le_bytes());
    for path in paths {
        for unit in path.as_os_str().encode_wide() {
            payload.extend_from_slice(&unit.to_le_bytes());
        }
        payload.extend_from_slice(&0u16.to_le_bytes());
    }
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload
}

/// Replace the clipboard with a file list (CF_HDROP).
pub fn set_clipboard_files(paths: &[PathBuf]) -> io::Result<()> {
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no files to copy",
        ));
    }
    let payload = dropfiles_payload(paths);
    let _guard = open_clipboard()?;
    let global = alloc_global(&payload)?;
    if let Err(error) = empty_clipboard() {
        free_global(global);
        return Err(error);
    }
    let result = set_clipboard_data(CF_HDROP, global);
    if result.is_ok() {
        set_marker();
    }
    result
}

fn dib_from_pixels(pixels: &Pixels) -> io::Result<Vec<u8>> {
    let width = pixels.width;
    let height = pixels.height;
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "image dimensions are out of range",
        ));
    }
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "image is too large"))?;
    let pixel_bytes = row_bytes
        .checked_mul(height)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "image is too large"))?;
    let expected = pixel_bytes as usize;
    if pixels.rgba.len() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pixel buffer has the wrong size",
        ));
    }
    let mut dib = Vec::with_capacity(BITMAPINFOHEADER_BYTES + expected);
    dib.extend_from_slice(&(BITMAPINFOHEADER_BYTES as u32).to_le_bytes());
    dib.extend_from_slice(&(width as i32).to_le_bytes());
    dib.extend_from_slice(&(height as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&pixel_bytes.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    for row_index in (0..height).rev() {
        let start = (row_index * row_bytes) as usize;
        let row = &pixels.rgba[start..start + row_bytes as usize];
        for pixel in row.as_chunks::<4>().0 {
            dib.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    Ok(dib)
}

/// Read Unicode text for an explicit paste, not for history capture.
pub fn clipboard_text() -> Option<String> {
    let _guard = open_clipboard().ok()?;
    read_unicode_text(usize::MAX)
}

/// File name of the process owning the foreground window, lowercased.
pub fn foreground_process_name() -> Option<String> {
    // SAFETY: GetForegroundWindow has no preconditions.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: hwnd is a live window; pid is a valid out-pointer.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }
    // SAFETY: OpenProcess returns a valid handle or an error.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let _guard = OwnedHandle(handle);
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    // SAFETY: handle is a valid process handle; buffer and length are valid for writing.
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .ok()?;
    let full = String::from_utf16_lossy(&buffer[..length as usize]);
    let name = Path::new(&full)
        .file_name()?
        .to_string_lossy()
        .to_lowercase();
    (!name.is_empty()).then_some(name)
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

fn send_left_presses(target: HWND, left: usize) -> io::Result<()> {
    if left == 0 {
        return Ok(());
    }
    thread::sleep(PASTE_LEFT_DELAY);
    for _ in 0..left {
        // SAFETY: GetForegroundWindow has no preconditions.
        if unsafe { GetForegroundWindow() } != target {
            break;
        }
        let inputs = [
            keyboard_input(VK_LEFT, KEYBD_EVENT_FLAGS(0)),
            keyboard_input(VK_LEFT, KEYEVENTF_KEYUP),
        ];
        // SAFETY: inputs is a valid array of INPUT structs with the correct size.
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        if sent != inputs.len() as u32 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Focuses `hwnd`, waits until it is in front (at most 500 ms), releases held
/// modifiers and sends Ctrl+V. Call off the UI thread.
pub fn paste_into(hwnd: isize) -> io::Result<()> {
    paste_into_with_left(hwnd, 0)
}

/// Like [`paste_into`], then after the paste moves the caret left `left`
/// times when the target is still in front.
pub fn paste_into_with_left(hwnd: isize, left: usize) -> io::Result<()> {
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
    send_ctrl_v()?;
    send_left_presses(target, left)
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

    #[test]
    fn dropfiles_payload_has_wide_header_and_terminators() {
        let paths = vec![PathBuf::from(r"C:\one.txt"), PathBuf::from(r"C:\two b.txt")];
        let payload = dropfiles_payload(&paths);
        assert_eq!(&payload[..4], &20u32.to_le_bytes());
        assert_eq!(&payload[4..8], &0i32.to_le_bytes());
        assert_eq!(&payload[8..12], &0i32.to_le_bytes());
        assert_eq!(&payload[12..16], &0i32.to_le_bytes());
        assert_eq!(&payload[16..20], &1i32.to_le_bytes());
        let units: Vec<u16> = payload[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes(*chunk))
            .collect();
        let expected: Vec<u16> = paths
            .iter()
            .flat_map(|path| path.as_os_str().encode_wide().chain(std::iter::once(0)))
            .chain(std::iter::once(0))
            .collect();
        assert_eq!(units, expected);
        assert_eq!(&units[units.len() - 2..], &[0, 0]);
    }

    #[test]
    fn foreground_process_name_is_lowercase_or_missing() {
        if let Some(name) = foreground_process_name() {
            assert!(!name.is_empty());
            assert_eq!(name, name.to_lowercase());
        }
    }
}
