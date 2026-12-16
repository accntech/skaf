//! baya-pdf-create — create PDFs from nothing, images, text or Office documents (L4). See the README.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString, Stream, serialize};

mod extract;
mod text_font;
mod upright_image;
#[cfg(test)]
use craft_image_codecs::jp2_probe::JP2_SIGNATURE;
use craft_image_codecs::jp2_probe::{is_jpx, probe_jpx};
use craft_image_codecs::jpeg_probe::probe_jpeg;
pub use extract::{ExtractedImage, ImageExport, extract_images, image_file, image_file_within};
pub use upright_image::jpeg_exif_orientation;
mod office;
use baya_pdf_fonts::wrap_with;
#[cfg(not(target_arch = "wasm32"))]
pub use office::libreoffice;
pub use office::{OFFICE_EXTENSIONS, OfficeMerge, is_office, office_to_pdf, office_to_pdf_prefer_microsoft};
use text_font::TextFont;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CreateError {
    #[error("{0}: {1}")]
    Image(String, String),
    #[error("{0}")]
    Invalid(String),
    /// An Office document couldn't be exported, or no suitable converter is installed.
    #[error("{0}")]
    Office(String),
}

/// US Letter in points.
pub const LETTER: (f64, f64) = (612.0, 792.0);

/// The largest page side PDF allows (ISO 32000-2 Annex C: 14 400 units).
const MAX_SIDE: f64 = 14_400.0;

const MIN_SIDE: f64 = 3.0;
const MAX_PAGES: usize = 10_000;

fn valid_dimensions((width, height): (f64, f64)) -> bool {
    [width, height].iter().all(|side| (MIN_SIDE..=MAX_SIDE).contains(side))
}

fn fields<const N: usize>(entries: [(&[u8], Object); N]) -> Dict {
    let mut dict = Dict::new();
    for (key, value) in entries {
        dict.set(key.to_vec(), value);
    }
    dict
}

struct DocumentPages {
    document: Document,
    parent: ObjRef,
    children: Vec<Object>,
}

impl DocumentPages {
    fn new(capacity: usize) -> Result<Self, CreateError> {
        let document = Document::new_empty();
        let parent = document
            .root()
            .and_then(|root| document.get(root).as_dict()?.reference(b"Pages"))
            .ok_or_else(|| CreateError::Invalid("the new document has no page tree".into()))?;
        Ok(Self { document, parent, children: Vec::with_capacity(capacity) })
    }

    fn push(&mut self, (width, height): (f64, f64), resources: Dict, contents: &[u8]) {
        let media =
            [0.0, 0.0, width, height].into_iter().enumerate().map(|(index, n)| if index < 2 { Object::Int(0) } else { Object::Real(n) }).collect();
        let mut page = fields([
            (b"Type", Object::name("Page")),
            (b"Parent", Object::Ref(self.parent)),
            (b"MediaBox", Object::Array(media)),
            (b"Resources", Object::Dict(resources)),
        ]);
        if !contents.is_empty() {
            let stream = self.document.add(Object::Stream(Stream::flate(Dict::new(), contents)));
            page.set(b"Contents".to_vec(), Object::Ref(stream));
        }
        self.children.push(Object::Ref(self.document.add(page)));
    }

    fn finish(mut self, title: Option<&str>) -> Result<Document, CreateError> {
        let count = i64::try_from(self.children.len()).map_err(|_| CreateError::Invalid("too many pages".into()))?;
        self.document
            .update_dict(self.parent, |node| {
                node.set(b"Count".to_vec(), Object::Int(count));
                node.set(b"Kids".to_vec(), Object::Array(self.children));
            })
            .map_err(|error| CreateError::Invalid(error.to_string()))?;
        if let Some(title) = title {
            let info = self
                .document
                .add(fields([(b"Title", Object::String(PdfString::text(title))), (b"Producer", Object::String(PdfString::text("Baya PDF")))]));
            self.document.trailer_mut().set(b"Info".to_vec(), Object::Ref(info));
        }
        Ok(self.document)
    }
}

/// Construct a PDF of blank pages sized in points.
pub fn blank(width: f64, height: f64, pages: usize) -> Result<Document, CreateError> {
    if !(1..=MAX_PAGES).contains(&pages) || !valid_dimensions((width, height)) {
        return Err(CreateError::Invalid("invalid page size or count".into()));
    }
    let mut builder = DocumentPages::new(pages)?;
    for _ in 0..pages {
        builder.push((width, height), Dict::new(), &[]);
    }
    builder.finish(None)
}

/// Build pages from explicit resource dictionaries and decoded PDF content streams.
pub fn from_contents(specifications: &[(f64, f64, Dict, Vec<u8>)]) -> Result<Document, CreateError> {
    if !(1..=MAX_PAGES).contains(&specifications.len()) {
        return Err(CreateError::Invalid("invalid page count".into()));
    }
    let mut builder = DocumentPages::new(specifications.len())?;
    for (width, height, resources, contents) in specifications {
        let size = (*width, *height);
        if !valid_dimensions(size) {
            return Err(CreateError::Invalid("invalid page size".into()));
        }
        builder.push(size, resources.clone(), contents);
    }
    builder.finish(None)
}

// ── images ──────────────────────────────────────────────────────────────────────────────────

/// An image ready to embed: its XObject dictionary, encoded data, optional soft mask, the ICC
/// profile the file carried (checked against the colour space by `icc_for`), and size in pixels
/// and dots per inch.
struct Embedded {
    dict: Dict,
    data: Vec<u8>,
    filtered: bool,
    smask: Option<(Dict, Vec<u8>)>,
    icc: Option<Vec<u8>>,
    px: (u32, u32),
    dpi: (f64, f64),
}

fn image_fields(space: &'static str, depth: i64) -> Dict {
    fields([(b"ColorSpace", Object::name(space)), (b"BitsPerComponent", Object::Int(depth))])
}

fn image_header(dictionary: &mut Dict, (width, height): (u32, u32)) {
    for (key, value) in [
        (&b"Type"[..], Object::name("XObject")),
        (b"Subtype", Object::name("Image")),
        (b"Width", Object::Int(i64::from(width))),
        (b"Height", Object::Int(i64::from(height))),
    ] {
        dictionary.set(key.to_vec(), value);
    }
}

fn pack_rows(data: &[u8], (width, height): (u32, u32), channels: usize, white: impl Fn(&[u8]) -> Option<bool>) -> Option<Vec<u8>> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    let row_size = width.checked_mul(channels)?.max(1);
    let rows = data.get(..row_size.checked_mul(height)?)?.chunks_exact(row_size);
    let mut result = Vec::with_capacity(width.div_ceil(8).checked_mul(height)?);
    for row in rows {
        for tile in row.chunks(8 * channels) {
            let mut bits = 0;
            for (index, pixel) in tile.chunks_exact(channels).enumerate() {
                if white(pixel)? {
                    bits |= 1 << (7 - index);
                }
            }
            result.push(bits);
        }
    }
    Some(result)
}

fn monochrome(img: &Embedded, channels: usize) -> Option<Vec<u8>> {
    match (img.dict.int(b"BitsPerComponent"), channels) {
        (Some(1), 1) => {
            let (w, h) = img.px;
            let length = (w as usize).div_ceil(8).checked_mul(h as usize)?;
            img.data.get(..length).map(<[u8]>::to_vec)
        }
        (Some(8), 1 | 3) => pack_rows(&img.data, img.px, channels, |pixel| match pixel {
            [0] | [0, 0, 0] => Some(false),
            [255] | [255, 255, 255] => Some(true),
            _ => None,
        }),
        _ => None,
    }
}

fn bilevel_stream(mut dict: Dict, data: &[u8], (width, height): (u32, u32)) -> Stream {
    dict.set(b"BitsPerComponent".to_vec(), Object::Int(1));
    dict.set(b"ColorSpace".to_vec(), Object::name("DeviceGray"));
    let flate = Stream::flate(dict.clone(), data);
    let Ok(encoded) = craft_pdf::filters::encode_g4(data, width, height) else { return flate };
    dict.set(b"Filter".to_vec(), Object::name("CCITTFaxDecode"));
    dict.set(
        b"DecodeParms".to_vec(),
        Object::Dict(fields([(b"K", Object::Int(-1)), (b"Columns", Object::Int(i64::from(width))), (b"Rows", Object::Int(i64::from(height)))])),
    );
    let fax = Stream::from_raw(dict, encoded);
    let represented_size = |stream: &Stream| {
        let mut serial = Vec::new();
        serialize(&Object::Dict(stream.dict.clone()), &mut serial);
        stream.raw.len().saturating_add(serial.len())
    };
    if represented_size(&fax) < represented_size(&flate) { fax } else { flate }
}

type ProfileCache = std::collections::HashMap<Vec<u8>, ObjRef>;

fn image_profile(img: &Embedded) -> Option<(usize, &'static str)> {
    let profile = img.icc.as_deref()?;
    if profile.len() < 128 || profile.get(36..40) != Some(b"acsp") {
        return None;
    }
    match (img.dict.name(b"ColorSpace")?, profile.get(16..20)?) {
        (b"DeviceGray", b"GRAY") => Some((1, "DeviceGray")),
        (b"DeviceRGB", b"RGB ") => Some((3, "DeviceRGB")),
        (b"DeviceCMYK", b"CMYK") => Some((4, "DeviceCMYK")),
        _ => None,
    }
}

fn add_image(doc: &mut Document, mut img: Embedded, profiles: &mut ProfileCache) -> ObjRef {
    image_header(&mut img.dict, img.px);
    let profile_kind = image_profile(&img);
    let channels = match img.dict.name(b"ColorSpace") {
        Some(b"DeviceGray") => 1,
        Some(b"DeviceRGB") if img.icc.is_none() => 3,
        _ => 0,
    };
    let packed = (!img.filtered).then(|| monochrome(&img, channels)).flatten();
    if let Some((dict, bytes)) = img.smask {
        let mask = doc.add(Object::Stream(Stream::flate(dict, &bytes)));
        img.dict.set(b"SMask".to_vec(), Object::Ref(mask));
    }
    let mut stream = match packed {
        Some(packed) => bilevel_stream(img.dict, &packed, img.px),
        None if img.filtered => Stream::from_raw(img.dict, img.data),
        None => Stream::flate(img.dict, &img.data),
    };
    if let Some((channels, device)) = profile_kind
        && let Some(profile) = img.icc
    {
        let handle = if let Some(&stored) = profiles.get(&profile) {
            stored
        } else {
            let description = fields([(b"N", Object::Int(channels as i64)), (b"Alternate", Object::name(device))]);
            let reference = doc.add(Object::Stream(Stream::flate(description, &profile)));
            profiles.insert(profile, reference);
            reference
        };
        stream.dict.set(b"ColorSpace".to_vec(), Object::Array(vec![Object::name("ICCBased"), Object::Ref(handle)]));
    }
    doc.add(Object::Stream(stream))
}

fn coded_image(bytes: &[u8], format: InboundImage) -> Result<Embedded, String> {
    match format {
        InboundImage::Jpeg => {
            let normalized = upright_image::upright(bytes);
            let probe = probe_jpeg(&normalized).map_err(|e| e.message())?;
            let mut dictionary = image_fields(probe.color_space, 8);
            dictionary.set(b"Filter".to_vec(), Object::name("DCTDecode"));
            if probe.invert_cmyk {
                dictionary.set(b"Decode".to_vec(), Object::Array((0..8).map(|i| Object::Int(i64::from(i % 2 == 0))).collect()));
            }
            Ok(Embedded {
                dict: dictionary,
                data: normalized.into_owned(),
                filtered: true,
                smask: None,
                icc: probe.icc,
                px: (probe.width, probe.height),
                dpi: probe.dpi,
            })
        }
        _ => {
            let probe = probe_jpx(bytes).map_err(|e| e.message().to_string())?;
            Ok(Embedded {
                dict: fields([(b"Filter", Object::name("JPXDecode"))]),
                data: bytes.to_vec(),
                filtered: true,
                smask: None,
                icc: None,
                px: (probe.width, probe.height),
                dpi: probe.dpi,
            })
        }
    }
}

fn sampling_dpi(dpi: Option<(f32, f32)>) -> (f64, f64) {
    dpi.filter(|(x, y)| x.is_finite() && y.is_finite() && *x > 0.0 && *y > 0.0).map_or((72.0, 72.0), |(x, y)| (f64::from(x), f64::from(y)))
}

fn soft_mask(bytes: Vec<u8>, dimensions: (u32, u32)) -> Option<(Dict, Vec<u8>)> {
    if bytes.iter().all(|&alpha| alpha == 255) {
        return None;
    }
    let mut dictionary = image_fields("DeviceGray", 8);
    image_header(&mut dictionary, dimensions);
    Some((dictionary, bytes))
}

fn pixels(mut image: craft_image_codecs::Image, mode: InboundImage, bilevel: bool) -> Result<Embedded, String> {
    use craft_image_codecs::{ChannelLayout as Layout, SampleType};
    let px = (image.width(), image.height());
    let png = mode == InboundImage::Png;
    let dpi = if matches!(mode, InboundImage::Png | InboundImage::Tiff | InboundImage::WebP) { sampling_dpi(image.meta.dpi) } else { (72.0, 72.0) };
    let icc = if matches!(mode, InboundImage::Png | InboundImage::WebP) { image.icc.take() } else { None };
    if matches!(mode, InboundImage::Bmp | InboundImage::Gif) {
        image = image.convert(Layout::Rgba, SampleType::U8);
    }
    let layout = image.layout();
    let raw = if image.sample_type() == SampleType::U8 {
        image.into_data()
    } else if let Some(samples) = image.to_u16_samples() {
        samples.into_iter().map(|sample| (sample >> 8) as u8).collect()
    } else {
        return Err(match mode {
            InboundImage::Png => "expected 8-bit or 16-bit PNG samples".into(),
            _ => "this TIFF sample format isn't supported".into(),
        });
    };
    let (space, depth, data, mask) = match layout {
        Layout::Gray if bilevel => ("DeviceGray", 1, pack_rows(&raw, px, 1, |sample| Some(sample[0] >= 128)).ok_or("missing bilevel rows")?, None),
        Layout::Gray => ("DeviceGray", 8, raw, None),
        Layout::Rgb => ("DeviceRGB", 8, raw, None),
        Layout::Cmyk if !png => ("DeviceCMYK", 8, raw, None),
        Layout::GrayA => {
            let (samples, alpha): (Vec<_>, Vec<_>) = raw.as_chunks::<2>().0.iter().map(|p| (p[0], p[1])).unzip();
            ("DeviceGray", 8, samples, soft_mask(alpha, px))
        }
        Layout::Rgba => {
            let pixels = raw.as_chunks::<4>().0;
            let gray = !png && icc.is_none() && pixels.iter().all(|[r, g, b, _]| r == g && g == b);
            let alpha = soft_mask(pixels.iter().map(|p| p[3]).collect(), px);
            if gray {
                ("DeviceGray", 8, pixels.iter().map(|p| p[0]).collect(), alpha)
            } else {
                ("DeviceRGB", 8, pixels.iter().flat_map(|p| [p[0], p[1], p[2]]).collect(), alpha)
            }
        }
        _ if png => return Err("unexpected palette output".into()),
        other => return Err(format!("{other:?} TIFF images aren't supported yet")),
    };
    Ok(Embedded { dict: image_fields(space, depth), data, smask: mask, filtered: false, icc, px, dpi })
}

const MAX_RASTER_BYTES: usize = 2 << 30;
const MAX_TIFF_BYTES: usize = MAX_RASTER_BYTES.saturating_mul(2);

fn limits() -> craft_image_codecs::DecodeOptions {
    craft_image_codecs::DecodeOptions {
        keep_orientation: true,
        limits: craft_image_codecs::Limits { max_alloc: MAX_RASTER_BYTES as u64, ..Default::default() },
    }
}

struct PcxRaster<'a> {
    source: std::borrow::Cow<'a, [u8]>,
    dpi: (f64, f64),
}

fn pcx_bytes(bytes: &[u8]) -> Result<PcxRaster<'_>, String> {
    use std::borrow::Cow;
    let header: &[u8; 128] = bytes.get(..128).and_then(|p| p.try_into().ok()).ok_or("a damaged PCX header")?;
    let word = |index| u16::from_le_bytes([header[index], header[index + 1]]);
    let bits = usize::from(header[3]);
    let planes = usize::from(header[65]);
    let stride = usize::from(word(66));
    let width = usize::from(word(8).checked_sub(word(4)).ok_or("a damaged PCX header")?) + 1;
    let height = usize::from(word(10).checked_sub(word(6)).ok_or("a damaged PCX header")?) + 1;
    if planes == 0 || stride == 0 || stride < (width * bits).div_ceil(8) {
        return Err("a damaged PCX header".into());
    }
    if !matches!((bits, planes), (8, 1 | 3) | (1, 1..=4)) {
        return Err("this PCX plane layout is not supported".into());
    }
    if (planes * stride).saturating_mul(height).max(width.saturating_mul(height).saturating_mul(3)) > MAX_RASTER_BYTES {
        return Err("unusual PCX image size".into());
    }
    let monochrome = bits == 1 && planes == 1;
    let vga = bytes.len().checked_sub(769).is_some_and(|start| start >= 128 && bytes[start] == 12);
    let gray_fallback = bits == 8 && planes == 1 && !vga;
    let adapt = header[1] == 4 || monochrome || gray_fallback;
    let source = if adapt {
        if bytes.len() > MAX_RASTER_BYTES {
            return Err("unusual PCX input size".into());
        }
        let mut copy = Vec::new();
        copy.try_reserve_exact(bytes.len()).map_err(|_| "not enough memory for this image")?;
        copy.extend_from_slice(bytes);
        if header[1] == 4 {
            copy[1] = 5;
        }
        if monochrome {
            copy[16..22].copy_from_slice(b"\0\0\0\xff\xff\xff");
        }
        if gray_fallback {
            copy[68..70].copy_from_slice(&2u16.to_le_bytes());
        }
        Cow::Owned(copy)
    } else {
        Cow::Borrowed(bytes)
    };
    let dpi = sampling_dpi(Some((f32::from(word(12)), f32::from(word(14)))));
    Ok(PcxRaster { source, dpi })
}

fn raster_image(bytes: &[u8], mode: InboundImage) -> Result<Embedded, String> {
    use craft_image_codecs::Format;
    let (format, bytes, dpi) = match mode {
        InboundImage::Png => (Format::Png, bytes.into(), None),
        InboundImage::WebP => (Format::WebP, bytes.into(), None),
        InboundImage::Gif => {
            if let Some(&[w0, w1, h0, h1]) = bytes.get(6..10)
                && u32::from(u16::from_le_bytes([w0, w1])) * u32::from(u16::from_le_bytes([h0, h1])) > (1 << 24)
            {
                return Err("the GIF's screen is larger than 4096×4096 pixels".into());
            }
            (Format::Gif, bytes.into(), None)
        }
        InboundImage::Bmp => (Format::Bmp, baya_pdf_xfa::image::bmp_with_pixel_offset(bytes), None),
        InboundImage::Pcx => {
            let PcxRaster { source, dpi } = pcx_bytes(bytes)?;
            (Format::Pcx, source, Some(dpi))
        }
        _ => return Err("unsupported raster image".into()),
    };
    let decode = craft_image_codecs::DecodeOptions { keep_orientation: mode != InboundImage::WebP, ..limits() };
    let decoded = craft_image_codecs::decode_as_with(format, &bytes, &decode).map_err(|error| match error {
        craft_image_codecs::CodecError::LimitExceeded(message) if mode == InboundImage::Png => format!("image too large: {message}"),
        error => error.to_string(),
    })?;
    if mode == InboundImage::Pcx
        && (decoded.layout() != craft_image_codecs::ChannelLayout::Rgb || decoded.sample_type() != craft_image_codecs::SampleType::U8)
    {
        return Err("unexpected PCX pixel layout".into());
    }
    let mut image = pixels(decoded, mode, false)?;
    if let Some(dpi) = dpi {
        image.dpi = dpi;
    }
    Ok(image)
}

fn tiff_bilevel(bytes: &[u8], directory: u64) -> bool {
    use craft_tiff::{ByteOrder, ParseOptions};
    let order = match bytes.get(..2) {
        Some(b"II") => ByteOrder::Little,
        Some(b"MM") => ByteOrder::Big,
        _ => return false,
    };
    craft_tiff::parse_ifd_at(bytes, directory, order, 0, order.read_u16(bytes, 2) == Some(43), &ParseOptions::default())
        .is_ok_and(|(tags, _)| tags.u64s(craft_tiff::tags::BITS_PER_SAMPLE).is_some_and(|samples| samples.as_slice() == [1]))
}

fn scan_tiff(name: &str, bytes: &[u8], count: usize, max: usize, mut accept: impl FnMut(Embedded)) -> Result<(), CreateError> {
    use craft_image_codecs::{TiffPageKind, decode_tiff_page, tiff_info};
    let invalid = |message| CreateError::Image(name.into(), message);
    let index = tiff_info(bytes).map_err(|e| invalid(e.to_string()))?;
    let opts = limits();
    let mut left = max;
    for (number, page) in index.pages.into_iter().enumerate().filter(|(_, page)| page.kind != TiffPageKind::ReducedResolution).take(count) {
        let image = decode_tiff_page(bytes, number, &opts).map_err(|e| invalid(e.to_string()))?;
        let bilevel = image.layout() == craft_image_codecs::ChannelLayout::Gray && tiff_bilevel(bytes, page.ifd_offset);
        let page = pixels(image, InboundImage::Tiff, bilevel).map_err(invalid)?;
        let used = page.data.len().saturating_add(page.smask.as_ref().map_or(0, |(_, alpha)| alpha.len()));
        left = left.checked_sub(used).ok_or_else(|| invalid(format!("the TIFF's pages take more than {} MiB together", max >> 20)))?;
        accept(page);
    }
    Ok(())
}

#[cfg(test)]
fn tiff_pages_within(name: &str, bytes: &[u8], wanted: usize, budget: usize) -> Result<Vec<Embedded>, CreateError> {
    let mut images = Vec::new();
    scan_tiff(name, bytes, wanted, budget, |page| images.push(page))?;
    Ok(images)
}

/// What a file picked for Create is, by its bytes (and, for text, its name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Pdf,
    Image,
    Text,
    /// A Word, Excel, PowerPoint or OpenDocument file, exported through an Office application.
    Office,
}

/// File extensions of the images Create converts to PDF.
pub const IMAGE_EXTENSIONS: [&str; 12] = ["png", "jpg", "jpeg", "tif", "tiff", "gif", "bmp", "jp2", "j2k", "jpx", "pcx", "webp"];

/// File extensions of the plain-text files Create converts to PDF.
pub const TEXT_EXTENSIONS: [&str; 2] = ["txt", "text"];

/// File extensions Create converts to PDF itself: [`IMAGE_EXTENSIONS`] and [`TEXT_EXTENSIONS`]
/// (Office documents use an installed application, see [`OFFICE_EXTENSIONS`]).
pub const CONVERTIBLE: [&str; 14] = ["png", "jpg", "jpeg", "tif", "tiff", "gif", "bmp", "jp2", "j2k", "jpx", "pcx", "webp", "txt", "text"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum InboundImage {
    Jpeg,
    Jpx,
    Png,
    Tiff,
    Bmp,
    Gif,
    Pcx,
    WebP,
}

fn image_format(bytes: &[u8]) -> Option<InboundImage> {
    use InboundImage::*;
    Some(match bytes {
        [0xff, 0xd8, ..] => Jpeg,
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Png,
        [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => Tiff,
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Gif,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => WebP,
        [10, 0 | 2..=5, 1, 1 | 8, ..] => Pcx,
        [b'B', b'M', ..]
            if bytes.get(14..18).and_then(|b| b.try_into().ok()).is_some_and(|b| matches!(u32::from_le_bytes(b), 12 | 40 | 52 | 56 | 108 | 124)) =>
        {
            Bmp
        }
        _ if is_jpx(bytes) => Jpx,
        _ => return None,
    })
}

pub fn source_kind(name: &str, bytes: &[u8]) -> Option<SourceKind> {
    if bytes[..bytes.len().min(1024)].windows(5).any(|segment| segment == b"%PDF-") {
        Some(SourceKind::Pdf)
    } else if image_format(bytes).is_some() {
        Some(SourceKind::Image)
    } else if is_office(name, bytes) {
        Some(SourceKind::Office)
    } else {
        let (_, ext) = name.rsplit_once('.')?;
        TEXT_EXTENSIONS.iter().any(|candidate| ext.eq_ignore_ascii_case(candidate)).then_some(SourceKind::Text)
    }
}

fn visit_images(name: &str, bytes: &[u8], wanted: usize, mut visit: impl FnMut(Embedded)) -> Result<(), CreateError> {
    let invalid = |reason| CreateError::Image(name.into(), reason);
    let kind = image_format(bytes)
        .or_else(|| bytes.starts_with(b"BM").then_some(InboundImage::Bmp))
        .ok_or_else(|| invalid("use a PNG, JPEG, JPEG 2000, TIFF, GIF, BMP, PCX or WebP image".into()))?;
    match kind {
        InboundImage::Tiff => scan_tiff(name, bytes, wanted, MAX_TIFF_BYTES, visit)?,
        InboundImage::Jpeg | InboundImage::Jpx => visit(coded_image(bytes, kind).map_err(invalid)?),
        _ => visit(raster_image(bytes, kind).map_err(invalid)?),
    }
    Ok(())
}

impl Embedded {
    fn size(&self, resolution: ImageResolution) -> (f64, f64) {
        let (dx, dy) = match resolution {
            ImageResolution::Embedded => self.dpi,
            ImageResolution::Dpi(dpi) => (dpi, dpi),
        };
        (f64::from(self.px.0) * 72.0 / dx, f64::from(self.px.1) * 72.0 / dy)
    }
}

pub fn image_xobject(doc: &mut Document, name: &str, bytes: &[u8]) -> Result<(ObjRef, (f64, f64)), CreateError> {
    let mut first = None;
    visit_images(name, bytes, 1, |image| first = Some(image))?;
    let image = first.ok_or_else(|| CreateError::Image(name.into(), "the file has no image".into()))?;
    let dimensions = image.size(ImageResolution::Embedded);
    Ok((add_image(doc, image, &mut ProfileCache::new()), dimensions))
}

/// Resolution used to size PDF pages. Image pixels are never resampled.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ImageResolution {
    /// Embedded resolution, falling back to 72 dpi when absent.
    #[default]
    Embedded,
    /// Override both axes with a finite resolution between 1 and 1200 dpi.
    Dpi(f64),
}

/// How the page an image is placed on is sized.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ImagePage {
    /// The page is the image's own size at its resolution, so a page is as large as its photo
    /// (a 4000 × 3000 phone picture with no stored resolution gives a 4000 × 3000 pt page).
    #[default]
    Image,
    /// Every page is this size in points, with the image scaled to fit inside it and centred,
    /// so a set of photos of different pixel sizes gives one paper size throughout.
    Fixed {
        width: f64,
        height: f64,
        /// Turn the sheet to match each image, so a landscape photo gets a landscape page
        /// instead of being shrunk into a portrait one.
        turn: bool,
    },
}

impl ImagePage {
    pub fn fixed((width, height): (f64, f64), turn: bool) -> Self {
        Self::Fixed { width, height, turn }
    }

    pub fn check(self) -> Result<(), CreateError> {
        match self {
            Self::Fixed { width, height, .. } if !valid_dimensions((width, height)) => {
                Err(CreateError::Invalid(format!("the page must be between 3 and {MAX_SIDE} points on each side")))
            }
            _ => Ok(()),
        }
    }

    fn placement(self, (width, height): (f64, f64)) -> ((f64, f64), [f64; 4]) {
        let scale = (MAX_SIDE / width.max(height)).min(1.0);
        let (width, height) = (width * scale, height * scale);
        let Self::Fixed { width: mut page_width, height: mut page_height, turn } = self else {
            return ((width, height), [width, height, 0.0, 0.0]);
        };
        if turn && width != height && (width > height) != (page_width > page_height) {
            std::mem::swap(&mut page_width, &mut page_height);
        }
        let scale = (page_width / width).min(page_height / height);
        let (w, h) = (width * scale, height * scale);
        ((page_width, page_height), [w, h, (page_width - w) / 2.0, (page_height - h) / 2.0])
    }
}

pub fn from_images(images: &[(String, Vec<u8>)]) -> Result<Document, CreateError> {
    from_images_with_resolution(images, ImageResolution::Embedded)
}

pub fn from_images_with_resolution(images: &[(String, Vec<u8>)], resolution: ImageResolution) -> Result<Document, CreateError> {
    from_images_with(images, resolution, ImagePage::Image)
}

pub fn from_images_with(images: &[(String, Vec<u8>)], resolution: ImageResolution, page: ImagePage) -> Result<Document, CreateError> {
    if matches!(resolution, ImageResolution::Dpi(dpi) if !(1.0..=1200.0).contains(&dpi)) {
        return Err(CreateError::Invalid("image DPI must be finite and between 1 and 1200".into()));
    }
    page.check()?;
    let Some((name, _)) = images.first() else { return Err(CreateError::Invalid("no images".into())) };
    let mut builder = DocumentPages::new(images.len())?;
    let mut profiles = ProfileCache::new();
    for (name, source) in images {
        visit_images(name, source, usize::MAX, |image| {
            let (size, [w, h, x, y]) = page.placement(image.size(resolution));
            let handle = add_image(&mut builder.document, image, &mut profiles);
            let resources = fields([(b"XObject", Object::Dict(fields([(b"Im0", Object::Ref(handle))])))]);
            let commands = format!("q {w:.3} 0 0 {h:.3} {x:.3} {y:.3} cm /Im0 Do Q\n");
            builder.push(size, resources, commands.as_bytes());
        })?;
    }
    let title = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem);
    builder.finish(Some(title))
}

pub fn decode_text(bytes: &[u8]) -> String {
    use encoding_rs::{Encoding, WINDOWS_1252, WINDOWS_1254};
    if let Some((encoding, marker)) = Encoding::for_bom(bytes) {
        return encoding.decode_without_bom_handling(&bytes[marker..]).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(literal) => literal.to_owned(),
        Err(_) => {
            let mut turkish = false;
            for byte in bytes {
                match byte {
                    0xc1 | 0xcd | 0xd3 | 0xda | 0xe1 | 0xed | 0xf3 | 0xfa => {
                        turkish = false;
                        break;
                    }
                    0xd0 | 0xdd | 0xde | 0xf0 | 0xfd | 0xfe => turkish = true,
                    _ => {}
                }
            }
            let codec = if turkish { WINDOWS_1254 } else { WINDOWS_1252 };
            codec.decode_without_bom_handling(bytes).0.into_owned()
        }
    }
}

pub const ESCAPED_NOTE: &str = "Characters Helvetica can't draw are written as [U+XXXX] code points.";

fn standard_supports(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{c}') || baya_pdf_fonts::first_undrawable(character.encode_utf8(&mut [0; 4])).is_none()
}

fn normalize_inter(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\u{ad}') { text.chars().map(text_font::drawn_as).collect::<String>().into() } else { text.into() }
}

pub fn from_text(title: &str, text: &str, page: (f64, f64), font_size: f64) -> Result<Document, CreateError> {
    if text.chars().all(standard_supports) {
        return set_text(title, text, page, font_size, false);
    }
    if let Some((row, character)) = text_font::first_missing(text) {
        Err(CreateError::Invalid(text_font::undrawable_message(row, character)))
    } else {
        set_text(title, &normalize_inter(text), page, font_size, true)
    }
}

pub fn from_text_escaped(title: &str, text: &str, page: (f64, f64), font_size: f64) -> Result<(Document, usize), CreateError> {
    use std::fmt::Write as _;
    if text.chars().all(standard_supports) {
        return Ok((set_text(title, text, page, font_size, false)?, 0));
    }
    if text_font::first_missing(text).is_none() {
        return Ok((set_text(title, &normalize_inter(text), page, font_size, true)?, 0));
    }
    let mut replacement = String::with_capacity(text.len().saturating_add(ESCAPED_NOTE.len() + 2));
    let _ = writeln!(replacement, "{ESCAPED_NOTE}\n");
    let mut count = 0;
    for character in text.chars() {
        if standard_supports(character) {
            replacement.push(character);
        } else {
            let _ = write!(replacement, "[U+{:04X}]", u32::from(character));
            count += 1;
        }
    }
    Ok((set_text(title, &replacement, page, font_size, false)?, count))
}

fn set_text(title: &str, text: &str, sheet: (f64, f64), size: f64, bundled: bool) -> Result<Document, CreateError> {
    let size = if size.is_finite() && size > 0.0 { size.clamp(4.0, 72.0) } else { 11.0 };
    let line_height = 1.25 * size;
    let rows = ((sheet.1 - 144.0) / line_height).floor().max(1.0) as usize;
    let max_width = (sheet.0 - 144.0).max(36.0);
    let header = format!("BT /F1 {size} Tf {line_height:.3} TL 72 {:.3} Td\n", sheet.1 - 72.0 - size);
    let mut builder = DocumentPages::new(1)?;
    let font = if bundled { TextFont::inter(&mut builder.document)? } else { TextFont::helvetica(&mut builder.document) };
    let resources = fields([(b"Font", Object::Dict(fields([(b"F1", Object::Ref(font.font()))])))]);
    let mut body = Vec::new();
    let mut emit = |lines: &[String]| -> Result<(), CreateError> {
        body.clear();
        body.extend_from_slice(header.as_bytes());
        for line in lines {
            body.extend(font.show(line)?);
            body.extend_from_slice(b" Tj T*\n");
        }
        body.extend_from_slice(b"ET\n");
        builder.push(sheet, resources.clone(), &body);
        Ok(())
    };
    for section in text.split('\u{c}') {
        let clean = if section.contains('\t') || section.contains("\r\n") {
            std::borrow::Cow::Owned(section.replace("\r\n", "\n").replace('\t', "    "))
        } else {
            std::borrow::Cow::Borrowed(section)
        };
        let lines = wrap_with(&clean, size, max_width, |text, size| font.width(text, size));
        if lines.is_empty() {
            emit(&[])?;
        } else {
            for lines in lines.chunks(rows) {
                emit(lines)?;
            }
        }
    }
    builder.finish(Some(title))
}

#[cfg(test)]
fn pcx(name: &str, bytes: &[u8]) -> Result<Embedded, CreateError> {
    raster_image(bytes, InboundImage::Pcx).map_err(|error| CreateError::Image(name.into(), error))
}

#[cfg(test)]
fn jpeg(name: &str, bytes: &[u8]) -> Result<Embedded, CreateError> {
    coded_image(bytes, InboundImage::Jpeg).map_err(|error| CreateError::Image(name.into(), error))
}

#[cfg(test)]
fn is_image(bytes: &[u8]) -> bool {
    image_format(bytes).is_some()
}

#[cfg(test)]
impl ImagePage {
    fn place(self, w: f64, h: f64) -> ((f64, f64), (f64, f64, f64, f64)) {
        let (sheet, [w, h, x, y]) = self.placement((w, h));
        (sheet, (w, h, x, y))
    }
}

#[cfg(test)]
mod tests;
