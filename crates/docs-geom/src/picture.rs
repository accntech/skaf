//! Probe raster headers before giving untrusted pixels to the decoder.

use std::borrow::Cow;
use std::fmt;
use std::io::Cursor;

use image::{DynamicImage, ExtendedColorType, ImageFormat, ImageReader, Limits};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

mod dib;
mod headers;
mod tiff_decode;

use headers::Header;

/// The reason the picture reader could not supply a decoded image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal<Cause = String> {
    /// The format is outside the supported raster formats.
    NotAPicture,
    /// The requested media entry was absent before format detection.
    MissingMedia,
    /// The decoder cannot be held to the picture's budget.
    Unsupported(&'static str),
    /// Dimensions or the decoded working set exceed the budget.
    TooLarge { width: u32, height: u32 },
    /// The picture's header or pixel data is damaged.
    Broken(Cause),
}

impl<Cause: fmt::Display> fmt::Display for Refusal<Cause> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Broken(reason) => write!(f, "the picture is damaged ({reason})"),
            Self::TooLarge { width, height } => write!(f, "Image dimensions exceed the limit ({width} × {height} pixels)"),
            Self::Unsupported(reason) => f.write_str(reason),
            Self::MissingMedia => f.write_str("picture data is unavailable"),
            Self::NotAPicture => f.write_str("Choose a PNG, JPEG, GIF, WebP, BMP or TIFF image"),
        }
    }
}

impl<Cause: fmt::Display + fmt::Debug> std::error::Error for Refusal<Cause> {}

impl<Cause> Refusal<Cause> {
    /// Retain decoder errors until the public string diagnostic is needed.
    pub fn map_cause<T>(self, convert: impl FnOnce(Cause) -> T) -> Refusal<T> {
        match self {
            Self::Broken(reason) => Refusal::Broken(convert(reason)),
            Self::NotAPicture => Refusal::NotAPicture,
            Self::MissingMedia => Refusal::MissingMedia,
            Self::Unsupported(reason) => Refusal::Unsupported(reason),
            Self::TooLarge { width, height } => Refusal::TooLarge { width, height },
        }
    }
}

/// Guess the supported raster format from its signature.
pub fn guess_format(bytes: &[u8]) -> Option<ImageFormat> {
    headers::detect(bytes)
}

/// Encode the image as PNG.
pub fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, String> {
    encode_format(img, ImageFormat::Png)
}

/// Encode the image in a supported raster format.
pub fn encode_format(img: &DynamicImage, format: ImageFormat) -> Result<Vec<u8>, String> {
    match format {
        ImageFormat::Jpeg => {
            let (width, height) = (img.width(), img.height());
            if let Some(gray) = img.as_luma8() {
                return save_jpeg(gray, width, height, 90, jpeg_encoder::ColorType::Luma);
            }
            let rgb = img.as_rgb8().map_or_else(|| Cow::Owned(img.to_rgb8()), Cow::Borrowed);
            return encode_jpeg(&rgb, width, height, 90);
        }
        ImageFormat::Png | ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Bmp | ImageFormat::Tiff => {}
        other => return Err(format!("unsupported format: {other:?}")),
    }
    let mut output = Cursor::new(Vec::new());
    let working = match img {
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => Cow::Owned(DynamicImage::ImageRgba8(img.to_rgba8())),
        _ => Cow::Borrowed(img),
    };
    working.write_to(&mut output, format).map_err(|err| err.to_string())?;
    Ok(output.into_inner())
}

/// Encode tightly packed RGB8 pixels as JPEG at the requested quality.
pub fn encode_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, String> {
    save_jpeg(rgb, width, height, quality, jpeg_encoder::ColorType::Rgb)
}

fn save_jpeg(data: &[u8], width: u32, height: u32, quality: u8, color: jpeg_encoder::ColorType) -> Result<Vec<u8>, String> {
    let w = u16::try_from(width).map_err(|e| e.to_string())?;
    let h = u16::try_from(height).map_err(|e| e.to_string())?;
    let channels = match color {
        jpeg_encoder::ColorType::Luma => 1,
        jpeg_encoder::ColorType::Rgb | jpeg_encoder::ColorType::Bgr | jpeg_encoder::ColorType::Ycbcr => 3,
        _ => 4,
    };
    let expected = u64::from(width) * u64::from(height) * channels;
    if w == 0 || h == 0 || data.len() as u64 != expected {
        return Err("invalid JPEG pixel buffer".into());
    }
    let mut output = Vec::new();
    jpeg_encoder::Encoder::new(&mut output, quality).encode(data, w, h, color).map_err(|e| e.to_string())?;
    Ok(output)
}

/// Read the dimensions without decoding the pixels.
pub fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let shape = headers::read(bytes, guess_format(bytes)?)?;
    Some((shape.width, shape.height))
}

/// Read whether the header declares transparency.
pub fn header_has_alpha(bytes: &[u8]) -> bool {
    guess_format(bytes).and_then(|format| headers::read(bytes, format)).is_some_and(|header| header.alpha)
}

/// A recognized picture and the memory required to decode it.
#[derive(Clone, Debug)]
pub struct Probe<'a> {
    bytes: Cow<'a, [u8]>,
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    peak: u64,
    alpha: bool,
    adobe: bool,
}

const CMYK_BAND_PIXELS: usize = 16_384;

fn too_large(width: u32, height: u32) -> Refusal {
    Refusal::TooLarge { width, height }
}

fn peak_bytes(width: u32, height: u32, native: u64, held: u64) -> Option<u64> {
    let pixels = u64::from(width) * u64::from(height);
    let working = native.checked_mul(pixels)?;
    let rgba = crate::rgba_bytes(width, height)?;
    let codec = working.checked_add(held)?;
    let color = working.checked_add(rgba)?;
    let drawing = rgba.checked_mul(2)?;
    Some(codec.max(color).max(drawing))
}

fn cmyk_conversion_bytes(width: u32, height: u32) -> Option<u64> {
    let pixels = u64::from(width) * u64::from(height);
    // Retain the conservative CMYK conversion charge for callers' shared image budgets.
    pixels.checked_mul(8)?.checked_add(pixels.min(CMYK_BAND_PIXELS as u64) * 36)
}

impl<'a> Probe<'a> {
    fn from_header(bytes: Cow<'a, [u8]>, format: ImageFormat, header: Header) -> Result<Self, Refusal> {
        let Header { width, height, bytes_per_pixel, alpha, scratch, inks, adobe } = header;
        let peak = peak_bytes(width, height, bytes_per_pixel, scratch).ok_or_else(|| too_large(width, height))?;
        let peak = if inks {
            cmyk_conversion_bytes(width, height)
                .and_then(|conversion| conversion.checked_add(scratch))
                .filter(|&required| required <= crate::MAX_DECODED_BYTES)
                .map_or(u64::MAX, |required| peak.max(required))
        } else {
            peak
        };
        Ok(Self { bytes, format, width, height, peak, alpha, adobe })
    }

    /// Bytes held at the decoding peak.
    pub fn peak_bytes(&self) -> u64 {
        self.peak
    }

    /// Whether the header declares transparency.
    pub fn has_alpha(&self) -> bool {
        self.alpha
    }

    /// Whether this picture can be decoded within the caller's budget.
    pub fn fits(&self, budget: u64) -> bool {
        self.width != 0 && self.height != 0 && self.peak != u64::MAX && self.peak <= budget
    }

    /// Decode with the provided working-set budget.
    pub fn decode(&self, budget: u64) -> Result<DynamicImage, Refusal> {
        if !self.fits(budget) {
            return Err(too_large(self.width, self.height));
        }
        if self.format == ImageFormat::Jpeg {
            return decode_jpeg(&self.bytes, self.width, self.height, self.adobe);
        }
        if self.format == ImageFormat::Tiff {
            return tiff_decode::decode(&self.bytes, self.width, self.height, budget);
        }
        let snapshot = self.read_pixels(budget).map_err(|err| err.map_cause(|reason| reason.to_string()))?;
        // The public decode path returns 8-bit drawing pixels for higher-depth sources.
        Ok(match snapshot.color() {
            image::ColorType::L16
            | image::ColorType::La16
            | image::ColorType::Rgb16
            | image::ColorType::Rgba16
            | image::ColorType::Rgb32F
            | image::ColorType::Rgba32F => DynamicImage::ImageRgba8(snapshot.into_rgba8()),
            _ => snapshot,
        })
    }

    fn read_pixels(&self, budget: u64) -> Result<DynamicImage, Refusal<image::ImageError>> {
        let mut reader = ImageReader::with_format(Cursor::new(self.bytes.as_ref()), self.format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(self.width);
        limits.max_image_height = Some(self.height);
        limits.max_alloc = Some(budget);
        reader.limits(limits);
        reader.decode().map_err(|error| match error {
            image::ImageError::Limits(_) => Refusal::TooLarge { width: self.width, height: self.height },
            cause => Refusal::Broken(cause),
        })
    }
}

fn decode_jpeg(bytes: &[u8], width: u32, height: u32, adobe: bool) -> Result<DynamicImage, Refusal> {
    // Zune accepts a borrowed stream, avoiding a copy of the compressed file.
    let opts = DecoderOptions::default().set_max_width(width as usize).set_max_height(height as usize);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), opts);
    decoder.decode_headers().map_err(|e| Refusal::Broken(format!("{e:?}")))?;
    if decoder.dimensions() != Some((width as usize, height as usize)) {
        return Err(Refusal::Broken("inconsistent JPEG dimensions".into()));
    }
    let (color, layout) = match decoder.input_colorspace() {
        Some(ColorSpace::Luma) => (ColorSpace::Luma, ExtendedColorType::L8),
        Some(ColorSpace::CMYK) if !adobe => (ColorSpace::CMYK, ExtendedColorType::Rgba8),
        Some(ColorSpace::CMYK | ColorSpace::YCCK) => (ColorSpace::RGBA, ExtendedColorType::Rgba8),
        _ => (ColorSpace::RGB, ExtendedColorType::Rgb8),
    };
    decoder.set_options(opts.jpeg_set_out_colorspace(color));
    let mut pixels = decoder.decode().map_err(|e| Refusal::Broken(format!("{e:?}")))?;
    if color == ColorSpace::CMYK {
        // Without the Adobe marker, the samples represent amounts of ink.
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let black = u16::from(255 - pixel[3]);
            for ink in &mut pixel[..3] {
                *ink = ((u16::from(255 - *ink) * black + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
    }
    let invalid = || Refusal::Broken("invalid JPEG pixel buffer".into());
    match layout {
        ExtendedColorType::L8 => image::GrayImage::from_raw(width, height, pixels).map(DynamicImage::ImageLuma8).ok_or_else(invalid),
        ExtendedColorType::Rgb8 => image::RgbImage::from_raw(width, height, pixels).map(DynamicImage::ImageRgb8).ok_or_else(invalid),
        _ => image::RgbaImage::from_raw(width, height, pixels).map(DynamicImage::ImageRgba8).ok_or_else(invalid),
    }
}

#[cfg(test)]
fn tiff_compression(bytes: &[u8]) -> Option<u16> {
    Some(headers::tiff(bytes)?.compression)
}

/// Read the dimensions and decoding budget of a PNG, JPEG, GIF, WebP, BMP or TIFF.
pub fn probe(bytes: &[u8]) -> Result<Probe<'_>, Refusal> {
    let format = guess_format(bytes).ok_or(Refusal::NotAPicture)?;
    let header = if format == ImageFormat::Tiff {
        use tiff::tags::CompressionMethod as Codec;
        // Keep the directory we just validated. Some images have thousands
        // of fields, so parsing it again just for the dimensions is expensive.
        headers::tiff(bytes)
            .filter(|info| {
                matches!(
                    Codec::from_u16_exhaustive(info.compression),
                    Codec::None | Codec::Fax4 | Codec::LZW | Codec::Deflate | Codec::OldDeflate | Codec::PackBits
                )
            })
            .ok_or(Refusal::Unsupported("This TIFF uses JPEG or an unrecognized compression method"))?
            .header()
    } else {
        headers::read(bytes, format)
    }
    .ok_or_else(|| Refusal::Broken("unreadable image header".into()))?;
    Probe::from_header(Cow::Borrowed(bytes), format, header)
}

/// Wrap a Windows clipboard DIB as BMP and inspect its decoded size.
pub fn probe_dib(dib: Vec<u8>) -> Result<Probe<'static>, Refusal> {
    let (data, header) = dib::wrap(dib)?;
    Probe::from_header(Cow::Owned(data), ImageFormat::Bmp, header)
}

/// Probe and decode a picture within the supplied memory budget.
pub fn decode(bytes: &[u8], budget: u64) -> Result<DynamicImage, Refusal> {
    decode_for_drawing(bytes, budget, u32::MAX)
}

/// Decode a supported image using the drawing memory limit.
pub fn decode_memory(bytes: &[u8]) -> Result<DynamicImage, Refusal> {
    decode(bytes, crate::MAX_DECODED_BYTES)
}

/// Why a picture can't be drawn, as reported by strict export (#6005).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawFailure {
    /// The drawing format is recognized but the decoder refused the picture.
    Undecodable,
    /// The drawing format is unsupported.
    UnsupportedFormat,
}

impl DrawFailure {
    /// The label used in reports.
    pub fn label(self) -> &'static str {
        if let Self::Undecodable = self { "undecodable" } else { "unsupported format" }
    }
}

impl<Cause> From<&Refusal<Cause>> for DrawFailure {
    fn from(error: &Refusal<Cause>) -> Self {
        match error {
            Refusal::MissingMedia | Refusal::NotAPicture | Refusal::Unsupported(_) => Self::UnsupportedFormat,
            Refusal::Broken(_) | Refusal::TooLarge { .. } => Self::Undecodable,
        }
    }
}

/// Decode a picture under both the drawing side limit and the memory budget.
pub fn decode_for_drawing(bytes: &[u8], budget: u64, max_side: u32) -> Result<DynamicImage, Refusal> {
    let picture = probe(bytes)?;
    if picture.width > max_side || picture.height > max_side {
        return Err(too_large(picture.width, picture.height));
    }
    picture.decode(budget)
}

/// Maximum pixel area of a page-background picture.
pub const MAX_BACKGROUND_PIXELS: u64 = 64 * 1024 * 1024;

/// Return a page-background picture's dimensions if they are within the pixel cap.
pub fn background_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let (width, height) = dimensions(bytes)?;
    let pixels = u64::from(width) * u64::from(height);
    (pixels != 0 && pixels <= MAX_BACKGROUND_PIXELS).then_some((width, height))
}

/// Check the same header, side and memory limits the renderer uses.
pub fn check_for_drawing(bytes: &[u8], max_side: u32) -> Result<(), DrawFailure> {
    decode_for_drawing(bytes, crate::MAX_DECODED_BYTES, max_side).map(|_| ()).map_err(|error| DrawFailure::from(&error))
}

#[cfg(test)]
mod tests;
