//! Pictures in templates and data: JPEG (embedded as is), PNG, GIF, BMP and TIFF (decoded to
//! 8-bit samples with a soft mask for transparency). Sizes are read from the headers without
//! decoding, so layout stays cheap; decoding happens once, when the PDF is written.

/// Most pixels an image may have once decoded: decoding keeps up to 8 bytes per pixel alive
/// (the decoder's buffer, the colour samples and the coverage), so this is 160 MB at most.
pub const MAX_PIXELS: u64 = 20_000_000;
/// Widest or tallest an image may be (PNG headers can claim billions).
const MAX_SIDE: u32 = 65_535;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Gif,
    Bmp,
    Tiff,
}

/// What the bytes are, by their signature (the declared content type is often wrong).
pub fn kind(data: &[u8]) -> Option<Kind> {
    let kind = match data {
        [0xff, 0xd8, ..] => Kind::Jpeg,
        [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..] => Kind::Png,
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Kind::Gif,
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => Kind::Tiff,
        [b'B', b'M', ..] if matches!(read32(data, 14)?, 12 | 16 | 40 | 52 | 56 | 64 | 108 | 124) => Kind::Bmp,
        _ => return None,
    };
    Some(kind)
}

fn read32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

fn read16(data: &[u8], at: usize) -> Option<u32> {
    Some(u16::from_le_bytes(*data.get(at..)?.first_chunk()?).into())
}

pub fn bmp_with_pixel_offset(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let mut output = std::borrow::Cow::Borrowed(data);
    if let Some(offset) = bmp_pixel_offset_repair(data) {
        output.to_mut()[10..14].copy_from_slice(&offset.to_le_bytes());
    }
    output
}

fn bmp_pixel_offset_repair(data: &[u8]) -> Option<u32> {
    if kind(data) != Some(Kind::Bmp) {
        return None;
    }
    let header = read32(data, 14)?;
    let current = read32(data, 10)?;
    let prefix = header + 14;
    if current > prefix {
        return None;
    }
    let (bits, palette, stride, masks) = match header {
        12 => (read16(data, 24)?, 0, 3, 0),
        16 => return None,
        size => {
            let masks = if size != 40 {
                0
            } else {
                match read32(data, 30)? {
                    3 => 12,
                    6 => 16,
                    _ => 0,
                }
            };
            (read16(data, 28)?, read32(data, 46)?, 4, masks)
        }
    };
    let colors = if palette == 0 && (1..=8).contains(&bits) { 1 << bits } else { palette };
    let corrected = colors.checked_mul(stride)?.checked_add(prefix + masks)?;
    (corrected > current && corrected as usize <= data.len()).then_some(corrected)
}

pub fn size(data: &[u8]) -> Option<(u32, u32)> {
    let dimensions = header_size(data)?;
    fits(dimensions.0, dimensions.1).then_some(dimensions)
}

fn fits(w: u32, h: u32) -> bool {
    (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) && u64::from(w) * u64::from(h) <= MAX_PIXELS
}

fn header_size(data: &[u8]) -> Option<(u32, u32)> {
    let dims = match kind(data)? {
        Kind::Jpeg => crate::pdf::jpeg_size(data)?,
        Kind::Png => {
            let header = data.get(12..)?.strip_prefix(b"IHDR")?;
            let (w, h) = header.split_at_checked(4)?;
            (u32::from_be_bytes(*w.first_chunk()?), u32::from_be_bytes(*h.first_chunk()?))
        }
        Kind::Gif => (read16(data, 6)?, read16(data, 8)?),
        Kind::Bmp => craft_image_codecs::probe_size(&bmp_with_pixel_offset(data)).ok()?,
        Kind::Tiff => {
            let info = craft_image_codecs::tiff_info(data).ok()?;
            let page = info.pages.get(info.default_page()?)?;
            match craft_image_codecs::tiff_orientation(data) {
                5..=8 => (page.height, page.width),
                _ => (page.width, page.height),
            }
        }
    };
    (dims.0 != 0 && dims.1 != 0).then_some(dims)
}

fn decode_limits() -> craft_image_codecs::Limits {
    craft_image_codecs::Limits { max_width: MAX_SIDE, max_height: MAX_SIDE, max_pixels: MAX_PIXELS, max_alloc: MAX_PIXELS * 4 }
}

/// Samples ready for an image XObject.
#[derive(Debug)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// `DeviceGray` or `DeviceRGB`.
    pub color_space: &'static str,
    /// 8-bit samples, row by row.
    pub samples: Vec<u8>,
    /// 8-bit coverage per pixel when any pixel is not opaque.
    pub alpha: Option<Vec<u8>>,
}

fn too_big() -> String {
    format!("an image has more than {} million pixels and is left out", MAX_PIXELS / 1_000_000)
}

/// Decode a PNG, GIF (its first frame), BMP or TIFF (its first page). JPEGs are embedded as they
/// are and are not decoded here. The error is the warning to show.
pub fn decode(data: &[u8]) -> Result<Decoded, String> {
    use craft_image_codecs::{ChannelLayout, CodecError, DecodeOptions, Format};
    use std::borrow::Cow;
    let invalid = |s: &str| format!("an image could not be decoded and is left out: {s}");
    let (w, h) = header_size(data).ok_or_else(|| invalid("unreadable header"))?;
    if !fits(w, h) {
        return Err(too_big());
    }
    let (format, input) = match kind(data) {
        Some(Kind::Bmp) => (Format::Bmp, bmp_with_pixel_offset(data)),
        Some(Kind::Gif) => (Format::Gif, Cow::Borrowed(data)),
        Some(Kind::Tiff) => (Format::Tiff, Cow::Borrowed(data)),
        Some(Kind::Png) => (Format::Png, Cow::Borrowed(data)),
        _ => return Err(invalid("not a PNG, GIF, BMP or TIFF")),
    };
    let png = matches!(format, Format::Png);
    let opts = DecodeOptions { keep_orientation: png, limits: decode_limits() };
    let image = craft_image_codecs::decode_as_with(format, &input, &opts)
        .map_err(|e| if matches!(e, CodecError::LimitExceeded(_)) { too_big() } else { invalid(&e.to_string()) })?;
    let (width, height) = (image.width(), image.height());
    if !fits(width, height) {
        return Err(too_big());
    }
    let (pixels, channels, opacity, gray) = if png {
        let (channels, opacity, gray) = match image.layout() {
            ChannelLayout::Gray => (1, false, true),
            ChannelLayout::GrayA => (2, true, true),
            ChannelLayout::Rgb => (3, false, false),
            ChannelLayout::Rgba => (4, true, false),
            _ => return Err(invalid("unexpected PNG colour layout")),
        };
        let packed = match image.as_u8() {
            Some(bytes) => Cow::Borrowed(bytes),
            None => Cow::Owned(
                image.to_u16_samples().ok_or_else(|| invalid("expected 8-bit or 16-bit samples"))?.into_iter().map(|v| v.to_be_bytes()[0]).collect(),
            ),
        };
        (packed, channels, opacity, gray)
    } else {
        let rgba = image.to_rgba8();
        let gray = rgba.as_chunks::<4>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2]);
        (Cow::Owned(rgba), 4, true, gray)
    };
    let count = width as usize * height as usize;
    if pixels.len() != count * channels {
        return Err(invalid("inconsistent decoded dimensions"));
    }
    let color_channels = if gray { 1 } else { 3 };
    let alpha = (opacity && pixels.chunks_exact(channels).any(|p| p[channels - 1] != 255))
        .then(|| pixels.chunks_exact(channels).map(|p| p[channels - 1]).collect());
    let samples = if channels == color_channels {
        pixels.into_owned()
    } else {
        let mut plane = Vec::with_capacity(count * color_channels);
        for pixel in pixels.chunks_exact(channels) {
            plane.extend_from_slice(&pixel[..color_channels]);
        }
        plane
    };
    Ok(Decoded { width, height, color_space: if gray { "DeviceGray" } else { "DeviceRGB" }, samples, alpha })
}
