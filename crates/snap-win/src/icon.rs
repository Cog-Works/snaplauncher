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

/// A shell icon session. Construct it on the worker that will load the icons.
pub struct Loader {
    com: Option<ComGuard>,
    // CoUninitialize must run on the thread that called CoInitializeEx.
    thread_bound: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl Default for Loader {
    fn default() -> Self {
        Self {
            com: ComGuard::init().ok(),
            thread_bound: std::marker::PhantomData,
        }
    }
}

impl Loader {
    /// Load a file or AppsFolder icon, falling back to file info when necessary.
    pub fn load(&self, name: &str, size: u32) -> Option<Rgba> {
        if size == 0 {
            return None;
        }
        let name = HSTRING::from(name);
        self.com
            .as_ref()
            .and_then(|_| load_via_factory(&name, size))
            .or_else(|| load_via_file_info(&name, size))
    }
}

fn load_via_factory(name: &HSTRING, size: u32) -> Option<Rgba> {
    // SAFETY: name is a valid HSTRING; a null bind context is accepted.
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(name, None) }.ok()?;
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
        pixels.bgra,
        pixels.width,
        pixels.height,
        !pixels.top_down,
        true,
        size as usize,
    )?;
    Some(Rgba { size, pixels: rgba })
}

fn load_via_file_info(wide: &HSTRING, size: u32) -> Option<Rgba> {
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
            wide,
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
        bgra,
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
    mut src: Vec<u8>,
    width: usize,
    height: usize,
    bottom_up: bool,
    premultiplied: bool,
    out_size: usize,
) -> Option<Vec<u8>> {
    if width == 0
        || height == 0
        || out_size == 0
        || src.len() != width.checked_mul(height)?.checked_mul(4)?
    {
        return None;
    }
    let (pixels, _) = src.as_chunks_mut::<4>();
    if bottom_up {
        let (top, bottom) = pixels.split_at_mut(width * (height / 2));
        for (a, b) in top
            .chunks_exact_mut(width)
            .zip(bottom.rchunks_exact_mut(width))
        {
            a.swap_with_slice(b);
        }
    }
    let has_alpha = pixels.iter().any(|pixel| pixel[3] != 0);
    if !has_alpha {
        for pixel in pixels.iter_mut() {
            pixel[3] = 255;
        }
    } else if !premultiplied {
        for [b, g, r, a] in pixels.iter_mut() {
            if *a != 255 {
                for channel in [b, g, r] {
                    *channel = ((u16::from(*channel) * u16::from(*a) + 127) / 255) as u8;
                }
            }
        }
    }
    // The shell normally gives us exactly the requested dimensions. Reuse
    // that allocation for both conversion and the final image.
    if width == out_size && height == out_size {
        for pixel in pixels {
            *pixel = rgba(*pixel);
        }
        return Some(src);
    }
    let mut out = Vec::with_capacity(out_size.checked_mul(out_size)?.checked_mul(4)?);
    for y in 0..out_size {
        let fy = ((y as f32 + 0.5) * height as f32 / out_size as f32) - 0.5;
        for x in 0..out_size {
            let fx = ((x as f32 + 0.5) * width as f32 / out_size as f32) - 0.5;
            out.extend_from_slice(&rgba(bilinear(pixels, width, height, fx, fy)));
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

fn rgba([b, g, r, a]: [u8; 4]) -> [u8; 4] {
    match a {
        0 => return [0; 4],
        255 => return [r, g, b, a],
        _ => {}
    }
    let unpremultiply =
        |channel: u8| ((channel as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
    [unpremultiply(r), unpremultiply(g), unpremultiply(b), a]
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
    fn odd_bottom_up_image_keeps_middle_row_and_unpremultiplies_alpha() {
        let source = [[0, 0, 0, 0], [0, 64, 0, 128], [10, 0, 255, 255]]
            .into_iter()
            .flat_map(|pixel| pixel.repeat(3))
            .collect();
        let out = pixels_to_rgba(source, 3, 3, true, true, 3).unwrap();
        assert_eq!(
            out,
            [[255, 0, 10, 255], [0, 128, 0, 128], [0; 4]]
                .into_iter()
                .flat_map(|pixel| pixel.repeat(3))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn resize_interpolates_premultiplied_channels_without_a_transparent_colour_fringe() {
        let source = vec![0, 0, 255, 255, 255, 0, 0, 0];
        assert_eq!(
            pixels_to_rgba(source, 2, 1, false, false, 1).unwrap(),
            [255, 0, 0, 128]
        );
    }

    #[test]
    fn loads_notepad_icon() {
        let icon = Loader::default()
            .load(r"C:\windows\system32\notepad.exe", 32)
            .expect("notepad icon");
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
