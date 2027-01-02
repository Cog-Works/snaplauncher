//! Screenshots, cursor colour sampling, OCR and annotation of clipboard images.
use crate::image::{self, Pixels};
use crate::{input, shell};
use core::ffi::c_void;
use snap_core::model::ScreenshotKind;
use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC,
    HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowRect, SM_CXSCREEN, SM_CYSCREEN,
};

const MAX_CAPTURE_PIXELS: u64 = 40_000_000;
const OCR_TIMEOUT: Duration = Duration::from_secs(20);
const ANNOTATE_TIMEOUT: Duration = Duration::from_secs(10);
const OCR_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$img = $null
try {
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -AssemblyName System.Drawing
    $img = [System.Windows.Forms.Clipboard]::GetImage()
    if ($null -eq $img) {
        [Console]::Error.WriteLine('No image on the clipboard.')
        exit 2
    }
    $img.Save(__PNG__, [System.Drawing.Imaging.ImageFormat]::Png)
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    })[0]
    if ($null -eq $asTask) {
        [Console]::Error.WriteLine('Windows OCR is not available on this system.')
        exit 3
    }
    function Await-WinRt($operation, $type) {
        $task = $asTask.MakeGenericMethod($type).Invoke($null, @($operation))
        $task.Wait(-1) | Out-Null
        $task.Result
    }
    [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime] | Out-Null
    [Windows.Storage.Streams.IRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime] | Out-Null
    [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType = WindowsRuntime] | Out-Null
    [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType = WindowsRuntime] | Out-Null
    [Windows.Media.Ocr.OcrEngine, Windows.Media.Ocr, ContentType = WindowsRuntime] | Out-Null
    [Windows.Media.Ocr.OcrResult, Windows.Media.Ocr, ContentType = WindowsRuntime] | Out-Null
    $file = Await-WinRt ([Windows.Storage.StorageFile]::GetFileFromPathAsync(__PNG__)) ([Windows.Storage.StorageFile])
    $stream = Await-WinRt ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
    $decoder = Await-WinRt ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
    $bitmap = Await-WinRt ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
    $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
    if ($null -eq $engine) {
        [Console]::Error.WriteLine('No OCR language is installed.')
        exit 4
    }
    $result = Await-WinRt ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
    [System.IO.File]::WriteAllText(__TXT__, $result.Text, [System.Text.Encoding]::UTF8)
    exit 0
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
} finally {
    if ($null -ne $img) { $img.Dispose() }
}
"#;

const ANNOTATE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
try {
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -AssemblyName System.Drawing
    $img = [System.Windows.Forms.Clipboard]::GetImage()
    if ($null -eq $img) {
        [Console]::Error.WriteLine('No image on the clipboard.')
        exit 2
    }
    $img.Save(__PNG__, [System.Drawing.Imaging.ImageFormat]::Png)
    $img.Dispose()
    exit 0
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
"#;

struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the DC came from GetDC(None) and is released once.
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }
}

struct MemDc(HDC);

impl Drop for MemDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the DC came from CreateCompatibleDC and is deleted once.
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the bitmap came from CreateCompatibleBitmap and is deleted once.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

/// Captures a screenshot or starts Windows' region snipping tool, putting the
/// result on the clipboard.
pub fn screenshot_to_clipboard(kind: ScreenshotKind) -> io::Result<()> {
    match kind {
        ScreenshotKind::Region => shell::open("ms-screenclip:"),
        ScreenshotKind::Window => {
            let pixels = capture_foreground_window()?;
            copy_pixels(&pixels)
        }
        ScreenshotKind::FullScreen => {
            // SAFETY: GetSystemMetrics has no preconditions.
            let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            // SAFETY: GetSystemMetrics has no preconditions.
            let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
            let pixels = capture_rect(0, 0, width, height)?;
            copy_pixels(&pixels)
        }
    }
}

fn copy_pixels(pixels: &Pixels) -> io::Result<()> {
    let png = image::encode_png(pixels)?;
    input::set_clipboard_image(pixels, &png)
}

fn capture_foreground_window() -> io::Result<Pixels> {
    // SAFETY: GetForegroundWindow has no preconditions.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err(io::Error::other("no foreground window to capture"));
    }
    let mut visible = RECT::default();
    // SAFETY: visible is a valid RECT out-pointer and hwnd is a live handle.
    let has_visible = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut visible as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok()
        && visible.right > visible.left
        && visible.bottom > visible.top;
    if !has_visible {
        // SAFETY: visible is a valid RECT out-pointer for the live window.
        unsafe { GetWindowRect(hwnd, &mut visible)? };
    }
    capture_rect(
        visible.left,
        visible.top,
        visible.right - visible.left,
        visible.bottom - visible.top,
    )
}

fn capture_rect(x: i32, y: i32, width: i32, height: i32) -> io::Result<Pixels> {
    if width <= 0 || height <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "nothing to capture",
        ));
    }
    let pixel_count = u64::from(width as u32) * u64::from(height as u32);
    if pixel_count > MAX_CAPTURE_PIXELS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "capture area is too large",
        ));
    }
    // SAFETY: a null HWND asks for the whole screen.
    let screen = ScreenDc(unsafe { GetDC(None) });
    if screen.0.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: screen.0 is a valid DC.
    let memory = MemDc(unsafe { CreateCompatibleDC(Some(screen.0)) });
    // SAFETY: memory.0 is a valid DC or an invalid handle, which creation reports.
    if memory.0.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: screen.0 is valid; the bitmap is a fresh GDI object owned by `bitmap`.
    let bitmap = Bitmap(unsafe { CreateCompatibleBitmap(screen.0, width, height) });
    if bitmap.0.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both handles are valid; the previous selection is restored below.
    let previous = unsafe { SelectObject(memory.0, HGDIOBJ(bitmap.0.0)) };
    let result = (|| -> io::Result<Pixels> {
        // SAFETY: memory.0 has the bitmap selected; screen.0 is the desktop DC.
        unsafe {
            BitBlt(
                memory.0,
                0,
                0,
                width,
                height,
                Some(screen.0),
                x,
                y,
                SRCCOPY | CAPTUREBLT,
            )?;
        }
        read_bitmap(memory.0, &bitmap, width as u32, height as u32)
    })();
    if !previous.is_invalid() {
        // SAFETY: restores the DC's original object before the bitmap is deleted.
        unsafe {
            SelectObject(memory.0, previous);
        }
    }
    result
}

fn read_bitmap(dc: HDC, bitmap: &Bitmap, width: u32, height: u32) -> io::Result<Pixels> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "capture area is too large"))?;
    let mut bgra = vec![0u8; len];
    // SAFETY: dc and bitmap are valid; bgra has room for height 32bpp rows; info is set.
    let lines = unsafe {
        GetDIBits(
            dc,
            bitmap.0,
            0,
            height,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if lines <= 0 || lines < height as i32 {
        return Err(io::Error::other("could not read the captured pixels"));
    }
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Ok(Pixels {
        width,
        height,
        rgba: bgra,
    })
}

/// The colour of the pixel under the cursor as `(r, g, b)`.
pub fn color_at_cursor() -> io::Result<(u8, u8, u8)> {
    let mut point = POINT::default();
    // SAFETY: point is a valid POINT out-pointer.
    unsafe { GetCursorPos(&mut point)? };
    let pixels = capture_rect(point.x, point.y, 1, 1)?;
    let Some(pixel) = pixels.rgba.first_chunk::<4>() else {
        return Err(io::Error::other(
            "could not sample the pixel under the cursor",
        ));
    };
    Ok((pixel[0], pixel[1], pixel[2]))
}

/// Recognises the text in the image on the clipboard using Windows OCR.
pub fn ocr_clipboard() -> io::Result<String> {
    let stamp = temp_stamp();
    let png = std::env::temp_dir().join(format!("snaplauncher-ocr-{stamp}.png"));
    let text = std::env::temp_dir().join(format!("snaplauncher-ocr-{stamp}.txt"));
    let png_literal = ps_literal(&png.to_string_lossy());
    let text_literal = ps_literal(&text.to_string_lossy());
    let script = OCR_SCRIPT
        .replace("__PNG__", &png_literal)
        .replace("__TXT__", &text_literal);
    let result = run_powershell(&script, OCR_TIMEOUT);
    let recognized = std::fs::read_to_string(&text);
    let _ = std::fs::remove_file(&png);
    let _ = std::fs::remove_file(&text);
    let output = result?;
    if !output.success {
        return Err(io::Error::other(script_error(&output, "OCR failed")));
    }
    let Ok(recognized) = recognized else {
        return Err(io::Error::other("OCR produced no text."));
    };
    let trimmed = recognized.trim();
    if trimmed.is_empty() {
        return Err(io::Error::other("No text was found in the image."));
    }
    Ok(trimmed.to_string())
}

/// Saves the clipboard image to a temporary PNG and opens it in Paint.
pub fn annotate_clipboard() -> io::Result<()> {
    let target = std::env::temp_dir().join("snaplauncher-annotate.png");
    let target_literal = ps_literal(&target.to_string_lossy());
    let script = ANNOTATE_SCRIPT.replace("__PNG__", &target_literal);
    let output = run_powershell(&script, ANNOTATE_TIMEOUT)?;
    if !output.success {
        let _ = std::fs::remove_file(&target);
        return Err(io::Error::other(script_error(
            &output,
            "Could not copy the image",
        )));
    }
    Command::new("mspaint.exe")
        .arg(&target)
        .spawn()
        .map(|_| ())
        .map_err(|error| io::Error::new(error.kind(), format!("Could not open Paint: {error}")))
}

fn temp_stamp() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{id}", std::process::id())
}

fn ps_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn script_error(output: &ScriptOutput, fallback: &str) -> String {
    if !output.stderr.is_empty() {
        return output.stderr.clone();
    }
    match output.code {
        Some(code) => format!("{fallback} (exit code {code})."),
        None => fallback.to_string(),
    }
}

struct ScriptOutput {
    success: bool,
    code: Option<i32>,
    stderr: String,
}

fn run_powershell(script: &str, timeout: Duration) -> io::Result<ScriptOutput> {
    let encoded = encode_command(script);
    let mut child = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            encoded.as_str(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|error| {
            io::Error::new(error.kind(), format!("Could not start PowerShell: {error}"))
        })?;
    let stderr_pipe = child.stderr.take();
    let reader = thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "The operation timed out.",
                    ));
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(error);
            }
        }
    };
    let stderr = reader
        .join()
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
        .unwrap_or_default();
    Ok(ScriptOutput {
        success: status.success(),
        code: status.code(),
        stderr,
    })
}

fn encode_command(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64(&bytes)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = chunk.get(1).map_or(0, |byte| u32::from(*byte));
        let third = chunk.get(2).map_or(0, |byte| u32::from(*byte));
        let packed = (first << 16) | (second << 8) | third;
        out.push(ALPHABET[((packed >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((packed >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((packed >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(packed & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn encoded_command_is_utf16le_base64() {
        // UTF-16LE "A" is bytes 41 00 -> "QQA=".
        assert_eq!(encode_command("A"), "QQA=");
    }

    #[test]
    fn powershell_literal_doubles_single_quotes() {
        assert_eq!(ps_literal(r"C:\it's here.png"), r"'C:\it''s here.png'");
    }
}
