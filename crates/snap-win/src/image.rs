//! Decoding, thumbnailing and encoding images with the Windows Imaging Component.
use crate::shell::ComGuard;
use std::io;
use std::path::Path;
use std::ptr;
use windows::Win32::Foundation::{GENERIC_READ, HGLOBAL};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    GUID_WICPixelFormat32bppRGBA, IWICBitmapFrameEncode, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, IPropertyBag2};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, ISequentialStream, IStream, STREAM_SEEK_END,
    STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{HSTRING, Interface};

const MAX_PIXELS: u64 = 40_000_000;
const BITMAPFILEHEADER_BYTES: usize = 14;
const BITMAPINFOHEADER_BYTES: usize = 40;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

/// Straight-alpha RGBA pixels, top-down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes of RGBA, top-down.
    pub rgba: Vec<u8>,
}

fn init_com() -> io::Result<ComGuard> {
    ComGuard::init().map_err(|hr| io::Error::from_raw_os_error(hr.0))
}

fn factory() -> io::Result<IWICImagingFactory> {
    // SAFETY: COM is initialized on this thread by the caller; the class and interface ids are valid.
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?;
    Ok(factory)
}

fn check_pixels(width: u32, height: u32) -> io::Result<usize> {
    if width == 0 || height == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "image has no pixels",
        ));
    }
    let count = u64::from(width) * u64::from(height);
    if count > MAX_PIXELS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "image is too large",
        ));
    }
    usize::try_from(count * 4)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "image is too large"))
}

/// Decodes PNG, JPEG, BMP, GIF or TIFF bytes into straight-alpha RGBA pixels.
pub fn decode(bytes: &[u8]) -> io::Result<Pixels> {
    if bytes.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty image data",
        ));
    }
    let _com = init_com()?;
    let factory = factory()?;
    // SAFETY: bytes is copied into the stream; null means the allocation failed.
    let stream = unsafe { SHCreateMemStream(Some(bytes)) }
        .ok_or_else(|| io::Error::other("could not create image stream"))?;
    // SAFETY: stream is a valid IStream; the decoder keeps it alive while decoding.
    let decoder = unsafe {
        factory.CreateDecoderFromStream(&stream, ptr::null(), WICDecodeMetadataCacheOnLoad)
    }?;
    // SAFETY: still image decoders provide frame 0.
    let frame = unsafe { decoder.GetFrame(0) }?;
    let source: IWICBitmapSource = frame.cast()?;
    read_rgba(&factory, &source)
}

/// Loads an image file and scales it to fit inside `max_width` by `max_height`,
/// keeping its aspect ratio and never enlarging it.
pub fn thumbnail(path: &Path, max_width: u32, max_height: u32) -> io::Result<Pixels> {
    if max_width == 0 || max_height == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "thumbnail size must not be zero",
        ));
    }
    let _com = init_com()?;
    let factory = factory()?;
    let wide = HSTRING::from(path);
    // SAFETY: wide outlives the call; the decoder reads the file at path.
    let decoder = unsafe {
        factory.CreateDecoderFromFilename(&wide, None, GENERIC_READ, WICDecodeMetadataCacheOnLoad)
    }?;
    // SAFETY: still image decoders provide frame 0.
    let frame = unsafe { decoder.GetFrame(0) }?;
    let source: IWICBitmapSource = frame.cast()?;
    let mut width = 0u32;
    let mut height = 0u32;
    // SAFETY: width and height are valid out pointers.
    unsafe { source.GetSize(&mut width, &mut height) }?;
    check_pixels(width, height)?;
    let (target_width, target_height) = scaled_size(width, height, max_width, max_height);
    if (target_width, target_height) == (width, height) {
        return read_rgba(&factory, &source);
    }
    // SAFETY: factory returns a new scaler object.
    let scaler = unsafe { factory.CreateBitmapScaler() }?;
    // SAFETY: source provides width x height pixels and the target dimensions are positive.
    unsafe {
        scaler.Initialize(
            &source,
            target_width,
            target_height,
            WICBitmapInterpolationModeFant,
        )
    }?;
    let scaled: IWICBitmapSource = scaler.cast()?;
    read_rgba(&factory, &scaled)
}

fn scaled_size(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width <= max_width && height <= max_height {
        return (width, height);
    }
    let w = u64::from(width);
    let h = u64::from(height);
    let mw = u64::from(max_width);
    let mh = u64::from(max_height);
    if mw * h <= mh * w {
        let scaled_height = (h * mw + w / 2) / w;
        (max_width, scaled_height.clamp(1, mh) as u32)
    } else {
        let scaled_width = (w * mh + h / 2) / h;
        (scaled_width.clamp(1, mw) as u32, max_height)
    }
}

fn read_rgba(factory: &IWICImagingFactory, source: &IWICBitmapSource) -> io::Result<Pixels> {
    let mut width = 0u32;
    let mut height = 0u32;
    // SAFETY: width and height are valid out pointers.
    unsafe { source.GetSize(&mut width, &mut height) }?;
    let len = check_pixels(width, height)?;
    let stride = width * 4;
    // SAFETY: factory returns a new format converter object.
    let converter = unsafe { factory.CreateFormatConverter() }?;
    // SAFETY: source is a valid bitmap source; the destination format is straight RGBA8.
    unsafe {
        converter.Initialize(
            source,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }?;
    let mut rgba = vec![0u8; len];
    // SAFETY: rgba holds stride * height bytes; a null rect converts the whole image.
    unsafe { converter.CopyPixels(ptr::null(), stride, &mut rgba) }?;
    Ok(Pixels {
        width,
        height,
        rgba,
    })
}

/// Encodes straight-alpha RGBA pixels as PNG bytes.
pub fn encode_png(pixels: &Pixels) -> io::Result<Vec<u8>> {
    let expected = check_pixels(pixels.width, pixels.height)?;
    if pixels.rgba.len() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pixel buffer has the wrong size",
        ));
    }
    let _com = init_com()?;
    let factory = factory()?;
    // SAFETY: a null HGLOBAL asks for a new growable memory stream owned by the IStream.
    let stream: IStream = unsafe { CreateStreamOnHGlobal(HGLOBAL(ptr::null_mut()), true) }?;
    // SAFETY: factory is valid and null selects the default vendor for the PNG encoder.
    let encoder = unsafe { factory.CreateEncoder(&GUID_ContainerFormatPng, ptr::null()) }?;
    // SAFETY: stream is a valid writable IStream.
    unsafe { encoder.Initialize(&stream, WICBitmapEncoderNoCache) }?;
    let mut frame_output: Option<IWICBitmapFrameEncode> = None;
    let mut properties: Option<IPropertyBag2> = None;
    // SAFETY: encoder is valid and both out pointers are valid.
    unsafe { encoder.CreateNewFrame(&mut frame_output, &mut properties) }?;
    let frame = frame_output.ok_or_else(|| io::Error::other("PNG encoder returned no frame"))?;
    // SAFETY: frame is valid; no encoder options are needed.
    unsafe { frame.Initialize(None) }?;
    // SAFETY: dimensions are nonzero and validated.
    unsafe { frame.SetSize(pixels.width, pixels.height) }?;
    let mut format = GUID_WICPixelFormat32bppRGBA;
    // SAFETY: format is a valid GUID that the encoder may adjust.
    unsafe { frame.SetPixelFormat(&mut format) }?;
    let stride = pixels.width * 4;
    if format == GUID_WICPixelFormat32bppRGBA {
        // SAFETY: rgba holds width * height * 4 bytes matching the size and format just set.
        unsafe { frame.WritePixels(pixels.height, stride, &pixels.rgba) }?;
    } else if format == GUID_WICPixelFormat32bppBGRA {
        let mut bgra = Vec::with_capacity(pixels.rgba.len());
        for pixel in pixels.rgba.as_chunks::<4>().0 {
            bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        // SAFETY: bgra holds width * height * 4 bytes in the format the encoder selected.
        unsafe { frame.WritePixels(pixels.height, stride, &bgra) }?;
    } else {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "PNG encoder rejected RGBA pixels",
        ));
    }
    // SAFETY: frame is valid and committed once.
    unsafe { frame.Commit() }?;
    // SAFETY: encoder is valid and committed once.
    unsafe { encoder.Commit() }?;
    let sequence: ISequentialStream = stream.cast()?;
    let mut size = 0u64;
    // SAFETY: stream is valid; seeking to the end reports the encoded length.
    unsafe { stream.Seek(0, STREAM_SEEK_END, Some(&mut size)) }?;
    // SAFETY: stream is valid; rewind before reading.
    unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }?;
    let length = usize::try_from(size).map_err(|_| io::Error::other("PNG output is too large"))?;
    let mut png = vec![0u8; length];
    let mut offset = 0usize;
    while offset < length {
        let chunk = (length - offset).min(u32::MAX as usize) as u32;
        let mut read = 0u32;
        // SAFETY: the destination slice covers chunk bytes from offset; read receives the count.
        let hr = unsafe {
            sequence.Read(
                png[offset..].as_mut_ptr() as *mut core::ffi::c_void,
                chunk,
                Some(&mut read),
            )
        };
        hr.ok()?;
        if read == 0 {
            png.truncate(offset);
            break;
        }
        offset += read as usize;
    }
    Ok(png)
}

fn read_u16(dib: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = dib.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32(dib: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = dib.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_i32(dib: &[u8], offset: usize) -> Option<i32> {
    let bytes: [u8; 4] = dib.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(i32::from_le_bytes(bytes))
}

/// Converts a clipboard `CF_DIB` to a `.bmp` file, validating every length.
pub fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < BITMAPINFOHEADER_BYTES {
        return None;
    }
    let header_size = usize::try_from(read_u32(dib, 0)?).ok()?;
    if header_size < BITMAPINFOHEADER_BYTES || header_size > dib.len() {
        return None;
    }
    let width = read_i32(dib, 4)?;
    let height = read_i32(dib, 8)?;
    let planes = read_u16(dib, 12)?;
    let bit_count = read_u16(dib, 14)?;
    let compression = read_u32(dib, 16)?;
    let colors_used = read_u32(dib, 32)?;
    if width <= 0 || height == 0 || planes != 1 {
        return None;
    }
    if !matches!(bit_count, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    if compression != BI_RGB && compression != BI_BITFIELDS {
        return None;
    }
    let masks = if compression == BI_BITFIELDS && header_size == BITMAPINFOHEADER_BYTES {
        12usize
    } else {
        0
    };
    let palette_entries = if bit_count <= 8 {
        let entries = if colors_used == 0 {
            1u64 << bit_count
        } else {
            u64::from(colors_used)
        };
        if entries > 256 {
            return None;
        }
        entries as usize
    } else {
        usize::try_from(colors_used).ok()?
    };
    let offset_bits = header_size
        .checked_add(masks)?
        .checked_add(palette_entries.checked_mul(4)?)?;
    let stride = (u64::from(width.unsigned_abs()) * u64::from(bit_count)).div_ceil(32) * 4;
    let pixel_bytes = stride.checked_mul(u64::from(height.unsigned_abs()))?;
    let pixel_bytes = usize::try_from(pixel_bytes).ok()?;
    let data_end = offset_bits.checked_add(pixel_bytes)?;
    if data_end > dib.len() {
        return None;
    }
    let total = BITMAPFILEHEADER_BYTES.checked_add(data_end)?;
    let file_size = u32::try_from(total).ok()?;
    let data_offset = u32::try_from(BITMAPFILEHEADER_BYTES.checked_add(offset_bits)?).ok()?;
    let mut bmp = Vec::with_capacity(total);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u16.to_le_bytes());
    bmp.extend_from_slice(&0u16.to_le_bytes());
    bmp.extend_from_slice(&data_offset.to_le_bytes());
    bmp.extend_from_slice(&dib[..offset_bits]);
    bmp.extend_from_slice(&dib[offset_bits..data_end]);
    Some(bmp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn dib_header(width: i32, height: i32, bit_count: u16, compression: u32) -> Vec<u8> {
        let mut header = Vec::with_capacity(40);
        header.extend_from_slice(&40u32.to_le_bytes());
        header.extend_from_slice(&width.to_le_bytes());
        header.extend_from_slice(&height.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&bit_count.to_le_bytes());
        header.extend_from_slice(&compression.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes()); // size image
        header.extend_from_slice(&0i32.to_le_bytes());
        header.extend_from_slice(&0i32.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        header
    }

    fn u32_at(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("four bytes"))
    }

    #[test]
    fn dib_24_bit_converts_to_bmp() {
        let mut dib = dib_header(2, 2, 24, BI_RGB);
        dib.extend_from_slice(&[7u8; 16]); // two padded 8-byte rows
        let bmp = dib_to_bmp(&dib).expect("24-bit DIB converts");
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32_at(&bmp, 2), 70);
        assert_eq!(u32_at(&bmp, 10), 54);
        assert_eq!(&bmp[14..], &dib[..]);
    }

    #[test]
    fn dib_32_bit_converts_to_bmp() {
        let mut dib = dib_header(1, 1, 32, BI_RGB);
        dib.extend_from_slice(&[1, 2, 3, 255]);
        let bmp = dib_to_bmp(&dib).expect("32-bit DIB converts");
        assert_eq!(u32_at(&bmp, 2), 58);
        assert_eq!(u32_at(&bmp, 10), 54);
        assert_eq!(&bmp[54..], &[1, 2, 3, 255]);
    }

    #[test]
    fn dib_bitfields_with_40_byte_header_includes_masks() {
        let mut dib = dib_header(1, 1, 32, BI_BITFIELDS);
        dib.extend_from_slice(&0x00ff_0000u32.to_le_bytes());
        dib.extend_from_slice(&0x0000_ff00u32.to_le_bytes());
        dib.extend_from_slice(&0x0000_00ffu32.to_le_bytes());
        dib.extend_from_slice(&[9, 8, 7, 6]);
        let bmp = dib_to_bmp(&dib).expect("BI_BITFIELDS DIB converts");
        assert_eq!(u32_at(&bmp, 2), 70);
        assert_eq!(u32_at(&bmp, 10), 66);
        assert_eq!(&bmp[14..66], &dib[..52]);
        assert_eq!(&bmp[66..], &[9, 8, 7, 6]);
    }

    #[test]
    fn truncated_dib_gives_none() {
        let mut dib = dib_header(2, 2, 24, BI_RGB);
        dib.extend_from_slice(&[7u8; 16]);
        assert!(dib_to_bmp(&dib[..dib.len() - 1]).is_none());
        assert!(dib_to_bmp(&dib[..20]).is_none());
        let mut bitfields = dib_header(1, 1, 32, BI_BITFIELDS);
        bitfields.extend_from_slice(&[0u8; 8]);
        assert!(dib_to_bmp(&bitfields).is_none());
    }

    #[test]
    fn png_round_trip_keeps_half_transparent_pixels() {
        let pixels = Pixels {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 128, 0, 255, 0, 255],
        };
        let png = encode_png(&pixels).expect("encode PNG");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let decoded = decode(&png).expect("decode PNG");
        assert_eq!(decoded.width, 2);
        assert_eq!(decoded.height, 1);
        assert_eq!(decoded.rgba, pixels.rgba);
    }

    fn temp_png(name: &str, pixels: &Pixels) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "snaplauncher-test-{}-{name}.png",
            std::process::id()
        ));
        std::fs::write(&path, encode_png(pixels).expect("encode temp PNG"))
            .expect("write temp PNG");
        path
    }

    #[test]
    fn thumbnail_keeps_aspect_ratio() {
        let pixels = Pixels {
            width: 200,
            height: 100,
            rgba: vec![200; 200 * 100 * 4],
        };
        let path = temp_png("thumb", &pixels);
        let small = thumbnail(&path, 64, 64).expect("thumbnail");
        let _ = std::fs::remove_file(&path);
        assert_eq!((small.width, small.height), (64, 32));
        assert_eq!(small.rgba.len(), 64 * 32 * 4);
    }
}
