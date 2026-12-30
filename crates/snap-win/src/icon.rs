//! Shell icons.
use std::ffi::c_void;
use std::mem::size_of;
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ, RGBQUAD,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON,
    SHGFI_LARGEICON, SHGFI_SMALLICON, SHGetFileInfoW, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::{HRESULT, HSTRING, Interface};

/// Straight (not premultiplied) RGBA8, `size * size * 4` bytes.
pub struct Rgba {
    /// Side length of the square icon in pixels.
    pub size: u32,
    /// Top-down rows of red, green, blue and alpha bytes.
    pub pixels: Vec<u8>,
}

/// The shell's icon for a path or `shell:AppsFolder\…` name. Slow: call off
/// the UI thread; it initialises COM itself.
pub fn load(name: &str, size: u32) -> Option<Rgba> {
    if size == 0 {
        return None;
    }
    let com = ComGuard::init().ok();
    let image = if com.is_some() {
        load_via_factory(name, size)
    } else {
        None
    };
    image.or_else(|| load_via_file_info(name, size))
}

fn load_via_factory(name: &str, size: u32) -> Option<Rgba> {
    let name = HSTRING::from(name);
    // SAFETY: name is a valid HSTRING; a null bind context is accepted.
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&name, None) }.ok()?;
    let factory: IShellItemImageFactory = item.cast().ok()?;
    let px = i32::try_from(size).ok()?;
    // SAFETY: GetImage returns an HBITMAP on success; the guard releases it on every path.
    let hbm = unsafe { factory.GetImage(SIZE { cx: px, cy: px }, SIIGBF_ICONONLY) }.ok()?;
    let bitmap = BitmapGuard(hbm);
    if bitmap.0.is_invalid() {
        return None;
    }
    let pixels = read_bitmap_32bpp(bitmap.0)?;
    let rgba = pixels_to_rgba(
        &pixels.bgra,
        pixels.width,
        pixels.height,
        !pixels.top_down,
        true,
        size as usize,
    )?;
    Some(Rgba { size, pixels: rgba })
}

fn load_via_file_info(name: &str, size: u32) -> Option<Rgba> {
    let wide = HSTRING::from(name);
    let mut info = SHFILEINFOW::default();
    let flags = SHGFI_ICON
        | if size <= 20 {
            SHGFI_SMALLICON
        } else {
            SHGFI_LARGEICON
        };
    // SAFETY: wide is valid; info is a correctly sized SHFILEINFOW output buffer.
    let ret = unsafe {
        SHGetFileInfoW(
            &wide,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        )
    };
    if ret == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let icon = IconGuard(info.hIcon);
    icon_to_rgba(icon.0, size)
}

fn icon_to_rgba(icon: HICON, size: u32) -> Option<Rgba> {
    let mut info = ICONINFO::default();
    // SAFETY: icon is valid; GetIconInfo fills info and allocates bitmaps owned below.
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    let mask = BitmapGuard(info.hbmMask);
    let color = BitmapGuard(info.hbmColor);
    if color.0.is_invalid() {
        return None;
    }
    let pixels = read_bitmap_32bpp(color.0)?;
    let mut bgra = pixels.bgra;
    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0);
    if !has_alpha
        && !mask.0.is_invalid()
        && let Some(mask) = read_mask_1bpp(mask.0)
        && mask.width == pixels.width
        && (mask.height == pixels.height || mask.height == pixels.height * 2)
    {
        for y in 0..pixels.height {
            let row = if pixels.top_down {
                y
            } else {
                pixels.height - 1 - y
            };
            for x in 0..pixels.width {
                let index = (row * pixels.width + x) * 4;
                bgra[index + 3] = if mask_bit(&mask, x, y) { 0 } else { 255 };
            }
        }
    }
    let rgba = pixels_to_rgba(
        &bgra,
        pixels.width,
        pixels.height,
        !pixels.top_down,
        false,
        size as usize,
    )?;
    Some(Rgba { size, pixels: rgba })
}

struct BitmapPixels {
    width: usize,
    height: usize,
    bgra: Vec<u8>,
    top_down: bool,
}

fn bitmap_dimensions(bitmap: HBITMAP) -> Option<(i32, i32)> {
    let mut bm = BITMAP::default();
    // SAFETY: bitmap is a valid handle and bm is a correctly sized output buffer.
    let got = unsafe {
        GetObjectW(
            HGDIOBJ((bitmap).0),
            size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut c_void),
        )
    };
    if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return None;
    }
    Some((bm.bmWidth, bm.bmHeight))
}

fn read_bitmap_32bpp(bitmap: HBITMAP) -> Option<BitmapPixels> {
    let (width, height) = bitmap_dimensions(bitmap)?;
    let width = width as usize;
    let height = height as usize;
    let mut bmi = BITMAPINFO {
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
    let mut bgra = vec![0u8; width.checked_mul(height)?.checked_mul(4)?];
    let dc = DcGuard::new()?;
    // SAFETY: dc and bitmap are valid; bgra has room for height 32bpp rows; bmi is initialized.
    let lines = unsafe {
        GetDIBits(
            dc.0,
            bitmap,
            0,
            height as u32,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines <= 0 || (lines as usize) < height || bmi.bmiHeader.biHeight == 0 {
        return None;
    }
    Some(BitmapPixels {
        width,
        height,
        bgra,
        top_down: bmi.bmiHeader.biHeight < 0,
    })
}

struct MaskBits {
    width: usize,
    height: usize,
    stride: usize,
    bits: Vec<u8>,
    top_down: bool,
}

fn read_mask_1bpp(bitmap: HBITMAP) -> Option<MaskBits> {
    let (width, height) = bitmap_dimensions(bitmap)?;
    let width = width as usize;
    let height = height as usize;
    let stride = width.div_ceil(32) * 4;
    let mut bits = vec![0u8; stride.checked_mul(height)?];
    #[repr(C)]
    struct MaskInfo {
        header: BITMAPINFOHEADER,
        colors: [RGBQUAD; 2],
    }
    let mut info = MaskInfo {
        header: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 1,
            biCompression: BI_RGB.0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        colors: [
            RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            },
            RGBQUAD {
                rgbBlue: 255,
                rgbGreen: 255,
                rgbRed: 255,
                rgbReserved: 0,
            },
        ],
    };
    let dc = DcGuard::new()?;
    // SAFETY: dc and bitmap are valid; bits has room for height 1bpp rows; info is initialized.
    let lines = unsafe {
        GetDIBits(
            dc.0,
            bitmap,
            0,
            height as u32,
            Some(bits.as_mut_ptr() as *mut c_void),
            &mut info as *mut MaskInfo as *mut BITMAPINFO,
            DIB_RGB_COLORS,
        )
    };
    if lines <= 0 || (lines as usize) < height || info.header.biHeight == 0 {
        return None;
    }
    Some(MaskBits {
        width,
        height,
        stride,
        bits,
        top_down: info.header.biHeight < 0,
    })
}

fn mask_bit(mask: &MaskBits, x: usize, y: usize) -> bool {
    if x >= mask.width || y >= mask.height {
        return false;
    }
    let row = if mask.top_down {
        y
    } else {
        mask.height - 1 - y
    };
    let byte = mask.bits[row * mask.stride + (x / 8)];
    byte & (0x80 >> (x % 8)) != 0
}

fn pixels_to_rgba(
    src: &[u8],
    width: usize,
    height: usize,
    bottom_up: bool,
    premultiplied: bool,
    out_size: usize,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || out_size == 0 || src.len() < width * height * 4 {
        return None;
    }
    let has_alpha = src.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0);
    let mut work = vec![[0u8; 4]; width * height];
    for y in 0..height {
        let source_y = if bottom_up { height - 1 - y } else { y };
        for x in 0..width {
            let index = (source_y * width + x) * 4;
            let b = src[index] as u32;
            let g = src[index + 1] as u32;
            let r = src[index + 2] as u32;
            let a = if has_alpha {
                src[index + 3] as u32
            } else {
                255
            };
            let (pb, pg, pr) = if premultiplied || !has_alpha {
                (b, g, r)
            } else {
                (
                    (b * a + 127) / 255,
                    (g * a + 127) / 255,
                    (r * a + 127) / 255,
                )
            };
            work[y * width + x] = [pb as u8, pg as u8, pr as u8, a as u8];
        }
    }
    let mut out = Vec::with_capacity(out_size * out_size * 4);
    if width == out_size && height == out_size {
        for pixel in &work {
            push_rgba(&mut out, pixel[0], pixel[1], pixel[2], pixel[3]);
        }
    } else {
        for y in 0..out_size {
            let fy = ((y as f32 + 0.5) * height as f32 / out_size as f32) - 0.5;
            for x in 0..out_size {
                let fx = ((x as f32 + 0.5) * width as f32 / out_size as f32) - 0.5;
                let pixel = bilinear(&work, width, height, fx, fy);
                push_rgba(&mut out, pixel[0], pixel[1], pixel[2], pixel[3]);
            }
        }
    }
    Some(out)
}

fn bilinear(work: &[[u8; 4]], width: usize, height: usize, fx: f32, fy: f32) -> [u8; 4] {
    let x = fx.clamp(0.0, (width - 1) as f32);
    let y = fy.clamp(0.0, (height - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;
    let p00 = work[y0 * width + x0];
    let p10 = work[y0 * width + x1];
    let p01 = work[y1 * width + x0];
    let p11 = work[y1 * width + x1];
    let mut out = [0u8; 4];
    for channel in 0..4 {
        let top = p00[channel] as f32 * (1.0 - tx) + p10[channel] as f32 * tx;
        let bottom = p01[channel] as f32 * (1.0 - tx) + p11[channel] as f32 * tx;
        let value = top * (1.0 - ty) + bottom * ty;
        out[channel] = value.round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn push_rgba(out: &mut Vec<u8>, b: u8, g: u8, r: u8, a: u8) {
    if a == 0 {
        out.extend_from_slice(&[0, 0, 0, 0]);
        return;
    }
    let unpremultiply =
        |channel: u8| ((channel as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
    out.extend_from_slice(&[unpremultiply(r), unpremultiply(g), unpremultiply(b), a]);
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

struct BitmapGuard(HBITMAP);

impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the guard owns this HBITMAP and deletes it once.
            let _ = unsafe { DeleteObject(HGDIOBJ((self.0).0)) };
        }
    }
}

struct DcGuard(HDC);

impl DcGuard {
    fn new() -> Option<Self> {
        // SAFETY: a null HDC asks for a memory DC compatible with the screen.
        let dc = unsafe { CreateCompatibleDC(None) };
        (!dc.is_invalid()).then_some(Self(dc))
    }
}

impl Drop for DcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the guard owns this HDC and deletes it once.
            let _ = unsafe { DeleteDC(self.0) };
        }
    }
}

struct IconGuard(HICON);

impl Drop for IconGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the guard owns this HICON and destroys it once.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_notepad_icon() {
        let icon = load(r"C:\windows\system32\notepad.exe", 32).expect("notepad icon");
        assert_eq!(icon.size, 32);
        assert_eq!(icon.pixels.len(), 32 * 32 * 4);
        assert!(
            icon.pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[3] == 255)
        );
    }
}
