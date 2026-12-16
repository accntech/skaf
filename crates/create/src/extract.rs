//! Export image XObjects as JPEG or PNG while retaining their PDF masks and sample mapping.

use std::borrow::Cow;
use std::collections::HashSet;

use craft_pdf::cos::{Dict, Document, ImageBudget, MAX_DECODED, ObjRef, Object, Stream};
use craft_pdf::filters::{Filter, FilterError};

#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedImage {
    pub page: usize,
    pub object: ObjRef,
    pub width: u32,
    pub height: u32,
    pub extension: &'static str,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageExport {
    pub images: Vec<ExtractedImage>,
    pub skipped: Vec<(usize, ObjRef, String)>,
}

const MAX_PIXELS: u64 = 100_000_000;
const PALETTE_LIMIT: usize = 64 << 10;
type Picture = (&'static str, Vec<u8>);

pub(crate) fn export_bytes(file_bytes: usize) -> usize {
    file_bytes.saturating_mul(2).max(2 << 30)
}

pub fn extract_images(doc: &Document, pages: &[usize], min_side: u32) -> ImageExport {
    extract_images_within(doc, pages, min_side, &mut ImageBudget::new(doc), export_bytes(doc.bytes().len()))
}

pub(crate) fn extract_images_within(doc: &Document, pages: &[usize], min_side: u32, budget: &mut ImageBudget, max_bytes: usize) -> ImageExport {
    let tree = baya_pdf_model::pages(doc);
    let mut converter = Decoder { doc, budget };
    let mut found = ImageExport::default();
    let mut remaining = max_bytes;
    let mut known = HashSet::new();
    for &page in pages {
        let Some(dictionary) = tree.get(page).map(|page| &page.dict) else { continue };
        visit_objects(doc, dictionary, 0, &mut HashSet::new(), &mut |reference, stream| {
            if !known.insert(reference) {
                return;
            }
            let Some(width) = stream.dict.int(b"Width").and_then(|n| u32::try_from(n).ok()) else { return };
            let Some(height) = stream.dict.int(b"Height").and_then(|n| u32::try_from(n).ok()) else { return };
            if width.min(height) < min_side.max(1) {
                return;
            }
            let image = if remaining == 0 { Err("more images than one export can hold".into()) } else { converter.export(stream) };
            match image {
                Ok((extension, data)) => {
                    // A successful image is returned in full. Once it consumes
                    // the holding allowance, do not start the next conversion.
                    remaining = remaining.saturating_sub(data.len());
                    found.images.push(ExtractedImage { page, object: reference, width, height, extension, data });
                }
                Err(why) => found.skipped.push((page, reference, why)),
            }
        });
    }
    found
}

pub fn image_file(doc: &Document, image: ObjRef) -> Result<Picture, String> {
    image_file_within(doc, image, &mut ImageBudget::new(doc))
}

pub fn image_file_within(doc: &Document, image: ObjRef, budget: &mut ImageBudget) -> Result<Picture, String> {
    let object = doc.get(image);
    if let Object::Stream(stream) = &*object
        && stream.dict.name(b"Subtype") == Some(b"Image")
    {
        Decoder { doc, budget }.export(stream)
    } else {
        Err("not an image".into())
    }
}

fn read_object<T>(doc: &Document, value: &Object, read: impl FnOnce(&Object) -> T) -> T {
    if value.as_ref().is_some() { read(&doc.resolve(value)) } else { read(value) }
}

fn visit_objects(doc: &Document, parent: &Dict, depth: usize, forms: &mut HashSet<ObjRef>, emit: &mut impl FnMut(ObjRef, &Stream)) {
    if depth > 12 {
        return;
    }
    let Some(resources) = parent.get(b"Resources") else { return };
    read_object(doc, resources, |object| {
        let Some(xobjects) = object.as_dict().and_then(|dict| dict.get(b"XObject")) else { return };
        read_object(doc, xobjects, |object| {
            let Some(names) = object.as_dict() else { return };
            for reference in names.iter().filter_map(|(_, object)| object.as_ref()) {
                let object = doc.get(reference);
                let Object::Stream(stream) = &*object else { continue };
                match stream.dict.name(b"Subtype") {
                    Some(b"Image") => emit(reference, stream),
                    Some(b"Form") if forms.insert(reference) => visit_objects(doc, &stream.dict, depth + 1, forms, emit),
                    _ => {}
                }
            }
        });
    });
}

struct Decoder<'a> {
    doc: &'a Document,
    budget: &'a mut ImageBudget,
}

#[derive(Clone, Copy)]
struct Dimensions {
    width: usize,
    height: usize,
}

impl Dimensions {
    fn read(dict: &Dict) -> Option<Self> {
        let width = usize::try_from(dict.int(b"Width")?).ok()?;
        let height = usize::try_from(dict.int(b"Height")?).ok()?;
        ((1..=MAX_PIXELS).contains(&(width as u64).checked_mul(height as u64)?)).then_some(Self { width, height })
    }

    fn pixels(self) -> usize {
        self.width * self.height
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Device {
    Gray,
    Rgb,
    Cmyk,
}

impl Device {
    fn name(name: &[u8]) -> Option<Self> {
        match name {
            b"G" | b"DeviceGray" | b"CalGray" => Some(Self::Gray),
            b"RGB" | b"DeviceRGB" | b"CalRGB" => Some(Self::Rgb),
            b"CMYK" | b"DeviceCMYK" => Some(Self::Cmyk),
            _ => None,
        }
    }

    fn length(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::Rgb => 3,
            Self::Cmyk => 4,
        }
    }

    fn to_rgb(self, color: impl Fn(usize) -> u8) -> [u8; 3] {
        match self {
            Self::Gray => [color(0); 3],
            Self::Rgb => [color(0), color(1), color(2)],
            Self::Cmyk => {
                let black = 255 - u32::from(color(3));
                std::array::from_fn(|index| ((255 - u32::from(color(index))) * black / 255) as u8)
            }
        }
    }
}

enum Color {
    Device(Device),
    Palette { base: Device, high_index: u8, bytes: Vec<u8> },
}

impl Color {
    fn channels(&self) -> usize {
        match *self {
            Self::Device(device) => device.length(),
            Self::Palette { .. } => 1,
        }
    }

    fn rgb(&self, sample: &[u8], intervals: &[[f64; 2]], depth: usize, inverted: bool) -> [u8; 3] {
        let get = |index: usize| sample.get(index).copied().unwrap_or_default();
        match self {
            Self::Device(device) => device.to_rgb(|index| {
                if let Some(&[lo, hi]) = intervals.get(index) {
                    quantize(interpolate(get(index), depth, lo, hi))
                } else {
                    let value = normalized(get(index), depth);
                    if inverted { 255 - value } else { value }
                }
            }),
            Self::Palette { base, high_index, bytes } => {
                let index = match intervals.first() {
                    Some(&[lo, hi]) => interpolate(get(0), depth, lo, hi).round().clamp(0.0, f64::from(*high_index)) as usize,
                    None => usize::from(get(0).min(*high_index)),
                };
                let n = base.length();
                let ink = bytes.get(index * n..(index + 1) * n).unwrap_or(&[0; 4][..n]);
                base.to_rgb(|i| ink[i])
            }
        }
    }
}

struct Filters<'a> {
    last: Option<&'a [u8]>,
    total: usize,
}

impl<'a> Filters<'a> {
    fn inspect(stream: &'a Stream) -> Self {
        let mut names = Self { last: None, total: 0 };
        match stream.dict.get(b"Filter") {
            Some(Object::Name(name)) => {
                names.last = Some(name);
                names.total = 1;
            }
            Some(Object::Array(values)) => {
                for name in values.iter().filter_map(Object::as_name) {
                    names.last = Some(name);
                    names.total += 1;
                }
            }
            _ => {}
        }
        names
    }

    fn jpeg(&self) -> bool {
        matches!(self.last, Some(b"DCTDecode" | b"DCT"))
    }

    fn jpx(&self) -> bool {
        self.last == Some(b"JPXDecode")
    }
}

impl Decoder<'_> {
    fn export(&mut self, stream: &Stream) -> Result<Picture, String> {
        let filters = Filters::inspect(stream);
        if filters.jpx() {
            return Err("JPEG 2000 images can't be exported yet".into());
        }
        let jpeg = filters.jpeg().then(|| self.jpeg_data(stream, &filters)).transpose()?;
        let as_jpg = || {
            jpeg.as_ref().map(|bytes| ("jpg", bytes.to_vec())).ok_or_else(|| {
                let width = stream.dict.int(b"Width").unwrap_or_default();
                let height = stream.dict.int(b"Height").unwrap_or_default();
                if width <= 0 || height <= 0 { "the image has no size".into() } else { format!("{width} × {height} is too large to export") }
            })
        };
        let Some(size) = Dimensions::read(&stream.dict) else { return as_jpg() };
        let stencil = is_stencil(self.doc, stream);
        let refused = self.budget.refused();
        let mut opacity = if stencil { None } else { self.opacity(stream, size) };
        if self.budget.refused() > refused {
            return Err(FilterError::Spent.to_string());
        }
        let transparent_ranges = if stencil { None } else { key_ranges(self.doc, stream) };
        let inverted = (jpeg.is_some() || stencil) && inverted_decode(self.doc, stream);
        let probed = if jpeg.is_some() && !inverted { Some(self.color(stream)) } else { None };
        let negative_cmyk = matches!(&probed, Some(Ok(Color::Device(Device::Cmyk))));
        if jpeg.is_some() && opacity.is_none() && transparent_ranges.is_none() && !negative_cmyk {
            return as_jpg();
        }
        let mut color = if stencil { Color::Device(Device::Gray) } else { probed.unwrap_or_else(|| self.color(stream))? };
        let (samples, depth) = if let Some(bytes) = &jpeg {
            if !self.budget.pay_jpeg((size.pixels() as u64).saturating_mul(color.channels() as u64), bytes) {
                return Err(FilterError::Spent.to_string());
            }
            let Some((data, device)) = jpeg_pixels(bytes, &color, size) else { return as_jpg() };
            color = Color::Device(device);
            (data, 8)
        } else {
            let depth = sample_depth(stream, stencil).map_err(|depth| format!("{depth} bits per component isn't supported"))?;
            let source = self.budget.decode(self.doc, stream, MAX_DECODED).map_err(|e| e.to_string())?;
            let data = expand(source, size, color.channels(), depth).ok_or("the image data is shorter than its size says")?;
            (data, depth)
        };
        let channels = color.channels();
        let intervals = if jpeg.is_some() || stencil { None } else { number_pairs(self.doc, &stream.dict, b"Decode", 4, Some(channels)) };
        let intervals = intervals.as_deref().unwrap_or_default();
        if opacity.is_none()
            && let Some(key) = transparent_ranges.as_deref().filter(|key| key.len() == channels)
        {
            let shift = if depth == 16 { 8 } else { 0 };
            opacity = Some(
                samples
                    .chunks_exact(channels)
                    .map(|pixel| {
                        let hidden = pixel.iter().zip(key).all(|(&sample, &[lo, hi])| {
                            let range = (lo.clamp(0.0, 65_535.0) as u32 >> shift)..=(hi.clamp(0.0, 65_535.0) as u32 >> shift);
                            range.contains(&u32::from(sample))
                        });
                        if hidden { 0 } else { 255 }
                    })
                    .collect(),
            );
        }
        if jpeg.is_some() && opacity.is_none() && !negative_cmyk {
            return as_jpg();
        }
        let inverted = inverted ^ stencil;
        let rgb = if matches!(color, Color::Device(Device::Rgb)) && depth == 8 && !inverted && intervals.is_empty() {
            samples
        } else {
            samples.chunks_exact(channels).flat_map(|pixel| color.rgb(pixel, intervals, depth, inverted)).collect()
        };
        let matte = opacity.as_ref().and_then(|_| self.matte(stream, &color));
        png(size, rgb, opacity, matte).map(|image| ("png", image))
    }

    fn jpeg_data<'a>(&mut self, stream: &'a Stream, filters: &Filters<'_>) -> Result<Cow<'a, [u8]>, String> {
        if filters.total == 1 {
            return Ok(Cow::Borrowed(&stream.raw));
        }
        let dictionary = self.doc.with_direct_parms(stream);
        let chain = dictionary.filters();
        let Some(((Filter::Dct, _), before)) = chain.split_last() else { return Err("invalid JPEG filter chain".into()) };
        self.budget.decode_chain(before, &stream.raw, MAX_DECODED).map(Cow::Owned).map_err(|e| e.to_string())
    }

    fn color(&mut self, stream: &Stream) -> Result<Color, String> {
        let object = stream.dict.get(b"ColorSpace").ok_or("the image has no colour space")?;
        read_object(self.doc, object, |space| {
            let Some(parts) = space.as_array().filter(|a| matches!(a.first().and_then(Object::as_name), Some(b"Indexed" | b"I"))) else {
                return self.device(space).map(Color::Device);
            };
            let base = parts.get(1).ok_or("the image has no colour space")?;
            let base = read_object(self.doc, base, |base| self.device(base))?;
            let index = parts
                .get(2)
                .and_then(|index| {
                    read_object(self.doc, index, |value| if let Object::Int(number) = value { u8::try_from(*number).ok() } else { None })
                })
                .ok_or("an indexed colour space with an invalid hival")?;
            let lookup = parts.get(3).ok_or("an indexed colour space without a lookup table")?;
            let bytes = read_object(self.doc, lookup, |lookup| match lookup {
                Object::String(text) => Ok(text.bytes[..text.bytes.len().min((usize::from(index) + 1) * base.length())].to_vec()),
                Object::Stream(stream) => {
                    let refused = self.budget.refused();
                    self.budget.decode_filters(self.doc, stream, PALETTE_LIMIT).map_err(|_| {
                        if self.budget.refused() > refused {
                            FilterError::Spent.to_string()
                        } else {
                            "an indexed colour space with an oversized or damaged lookup table".into()
                        }
                    })
                }
                _ => Err("an indexed colour space without a lookup table".into()),
            })?;
            Ok(Color::Palette { base, high_index: index, bytes })
        })
    }

    fn device(&self, definition: &Object) -> Result<Device, String> {
        let name = definition.as_name().or_else(|| definition.as_array()?.first()?.as_name()).ok_or("a damaged colour space")?;
        match name {
            b"ICCBased" if definition.as_array().is_some() => {
                let profile = definition.as_array().and_then(|values| values.get(1)).ok_or("a damaged ICC colour space")?;
                read_object(self.doc, profile, |profile| {
                    let Object::Stream(profile) = profile else { return Err("a damaged ICC colour space".into()) };
                    match profile.dict.int(b"N") {
                        Some(1) => Ok(Device::Gray),
                        Some(3) => Ok(Device::Rgb),
                        Some(4) => Ok(Device::Cmyk),
                        _ => Err("an ICC colour space with an unusual number of components".into()),
                    }
                })
            }
            b"Indexed" | b"I" => Err("nested indexed colour spaces aren't valid".into()),
            name => Device::name(name).ok_or_else(|| format!("{} images can't be exported yet", String::from_utf8_lossy(name))),
        }
    }

    fn opacity(&mut self, image: &Stream, size: Dimensions) -> Option<Vec<u8>> {
        for (key, inverse) in [(&b"SMask"[..], false), (b"Mask", true)] {
            let Some(reference) = image.dict.reference(key) else { continue };
            let object = self.doc.get(reference);
            let Object::Stream(mask) = &*object else { continue };
            if let Some(mut alpha) = self.alpha_plane(mask, size) {
                if inverse {
                    for value in &mut alpha {
                        *value = 255 - *value;
                    }
                }
                return Some(alpha);
            }
        }
        None
    }

    fn alpha_plane(&mut self, mask: &Stream, target: Dimensions) -> Option<Vec<u8>> {
        let source = Dimensions::read(&mask.dict)?;
        let filter = Filters::inspect(mask);
        let (mut samples, depth) = if filter.jpeg() {
            if filter.total != 1 || !self.budget.pay_jpeg(source.pixels() as u64, &mask.raw) {
                return None;
            }
            if !crate::upright_image::decodable_metadata(&mask.raw) {
                return None;
            }
            let (decoded, count) = decode_jpeg(&mask.raw, source, false)?;
            (if count == 4 { return None } else { to_gray(decoded, count)? }, 8)
        } else {
            if filter.jpx() {
                return None;
            }
            let depth = sample_depth(mask, is_stencil(self.doc, mask)).ok()?;
            let data = self.budget.decode(self.doc, mask, MAX_DECODED).ok()?;
            (expand(data, source, 1, depth)?, depth)
        };
        let mapping = number_pairs(self.doc, &mask.dict, b"Decode", 1, Some(1)).and_then(|v| v.first().copied());
        for sample in &mut samples {
            let byte = normalized(*sample, depth);
            *sample = mapping.map_or(byte, |[lo, hi]| quantize(interpolate(byte, 8, lo, hi)));
        }
        if source.width == target.width && source.height == target.height {
            Some(samples)
        } else {
            let image = image::GrayImage::from_raw(source.width as u32, source.height as u32, samples)?;
            Some(scaled(&image, target.width as u32, target.height as u32).into_raw())
        }
    }

    fn matte(&self, image: &Stream, color: &Color) -> Option<[u8; 3]> {
        let object = self.doc.get(image.dict.reference(b"SMask")?);
        let Object::Stream(mask) = &*object else { return None };
        let matte = mask.dict.get(b"Matte")?;
        read_object(self.doc, matte, |object| {
            let components = object.as_array()?;
            let read = |component| read_object(self.doc, component, Object::as_f64).map(quantize);
            match (color, components.as_slice()) {
                (Color::Device(Device::Gray), [gray]) => Some([read(gray)?; 3]),
                (Color::Device(Device::Rgb), [r, g, b]) => Some([read(r)?, read(g)?, read(b)?]),
                _ => None,
            }
        })
    }
}

fn is_stencil(doc: &Document, stream: &Stream) -> bool {
    stream.dict.get(b"ImageMask").is_some_and(|flag| read_object(doc, flag, |flag| matches!(flag, Object::Bool(true))))
}

fn inverted_decode(doc: &Document, stream: &Stream) -> bool {
    stream
        .dict
        .get(b"Decode")
        .and_then(|array| {
            read_object(doc, array, |array| {
                let [a, b, ..] = array.as_array()?.as_slice() else { return None };
                let read = |value| read_object(doc, value, Object::as_f64).filter(|v| v.is_finite());
                Some(read(a)? > read(b)?)
            })
        })
        .unwrap_or(false)
}

fn number_pairs(doc: &Document, dictionary: &Dict, key: &[u8], cap: usize, expected: Option<usize>) -> Option<Vec<[f64; 2]>> {
    read_object(doc, dictionary.get(key)?, |object| {
        let (pairs, remainder) = object.as_array()?.as_chunks::<2>();
        if !remainder.is_empty() || pairs.len() > cap || expected.is_some_and(|n| pairs.len() != n) {
            return None;
        }
        pairs
            .iter()
            .map(|[a, b]| {
                let number = |v| read_object(doc, v, Object::as_f64).filter(|v| v.is_finite());
                Some([number(a)?, number(b)?])
            })
            .collect()
    })
}

fn key_ranges(doc: &Document, stream: &Stream) -> Option<Vec<[f64; 2]>> {
    number_pairs(doc, &stream.dict, b"Mask", 4, None).filter(|pairs| !pairs.is_empty())
}

fn normalized(sample: u8, depth: usize) -> u8 {
    (u32::from(sample) * 255 / ((1 << depth.min(8)) - 1)) as u8
}

fn interpolate(sample: u8, depth: usize, lower: f64, upper: f64) -> f64 {
    let fraction = f64::from(sample) / f64::from((1 << depth.min(8)) - 1);
    lower * (1.0 - fraction) + upper * fraction
}

fn quantize(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn sample_depth(stream: &Stream, stencil: bool) -> Result<usize, i64> {
    match if stencil { 1 } else { stream.dict.int(b"BitsPerComponent").unwrap_or(8) } {
        n @ (1 | 2 | 4 | 8 | 16) => Ok(n as usize),
        n => Err(n),
    }
}

fn expand(mut bytes: Vec<u8>, size: Dimensions, channels: usize, depth: usize) -> Option<Vec<u8>> {
    let count = size.width.checked_mul(channels)?;
    let row_bytes = count.checked_mul(depth)?.div_ceil(8);
    let used = row_bytes.checked_mul(size.height)?;
    if bytes.len() < used {
        return None;
    }
    bytes.truncate(used);
    if depth == 8 {
        return Some(bytes);
    }
    let expanded = count.checked_mul(size.height)?;
    if depth == 16 {
        for i in 0..expanded {
            bytes[i] = bytes[i * 2];
        }
        bytes.truncate(expanded);
        return Some(bytes);
    }
    let mut samples = Vec::with_capacity(expanded);
    let per_byte = 8 / depth;
    let mask = (1 << depth) - 1;
    for row in bytes.chunks_exact(row_bytes) {
        for pixel in 0..count {
            let packed = row[pixel / per_byte];
            samples.push((packed >> (8 - depth * (pixel % per_byte + 1))) & mask);
        }
    }
    Some(samples)
}

#[cfg(test)]
thread_local! {
    pub(crate) static JPEGS_DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn jpeg_tags(bytes: &[u8]) -> Option<((usize, usize), Option<u8>)> {
    use craft_image_codecs::jpeg_probe::{JpegVisit, is_sof_marker, walk_jpeg_segments};
    let mut dimensions = None;
    let mut adobe = None;
    let _ = walk_jpeg_segments(bytes, |marker, _, segment| {
        if is_sof_marker(marker)
            && let Some(&[_, h0, h1, w0, w1]) = segment.get(..5)
        {
            dimensions = Some((usize::from(u16::from_be_bytes([w0, w1])), usize::from(u16::from_be_bytes([h0, h1]))));
        }
        if marker == 0xee && segment.starts_with(b"Adobe") && adobe.is_none() {
            adobe = segment.get(11).copied();
        }
        Ok(JpegVisit::Continue)
    });
    Some((dimensions?, adobe))
}

fn decode_jpeg(data: &[u8], expected: Dimensions, cmyk: bool) -> Option<(Vec<u8>, u8)> {
    let stripped;
    let data = if crate::upright_image::decodable_metadata(data) {
        data
    } else {
        stripped = crate::upright_image::without_extended_xmp(data);
        &stripped
    };
    let ((w, h), adobe) = jpeg_tags(data)?;
    if (w, h) != (expected.width, expected.height) {
        return None;
    }
    #[cfg(test)]
    JPEGS_DECODED.with(|n| n.set(n.get() + 1));
    let mut limits = craft_jpeg::Limits::default();
    limits.max_pixels = MAX_PIXELS;
    let decoded = craft_jpeg::decode(data, &limits, if cmyk { adobe } else { None }).ok()?;
    let craft_jpeg::Samples::U8(bytes) = decoded.samples else { return None };
    if bytes.len() != expected.pixels().checked_mul(usize::from(decoded.components))? {
        return None;
    }
    Some((bytes, decoded.components))
}

fn to_gray(bytes: Vec<u8>, channels: u8) -> Option<Vec<u8>> {
    match channels {
        1 => Some(bytes),
        3 | 4 => Some(
            bytes
                .chunks_exact(usize::from(channels))
                .map(|p| {
                    let k = p.get(3).copied().unwrap_or_default();
                    let [r, g, b] = [p[0], p[1], p[2]].map(|v| u32::from(if channels == 4 { 255 - v.saturating_add(k) } else { v }));
                    ((2126 * r + 7152 * g + 722 * b + 5000) / 10_000) as u8
                })
                .collect(),
        ),
        _ => None,
    }
}

fn jpeg_pixels(data: &[u8], color: &Color, size: Dimensions) -> Option<(Vec<u8>, Device)> {
    let Color::Device(device) = *color else { return None };
    let (mut samples, channels) = decode_jpeg(data, size, device == Device::Cmyk)?;
    let bytes = match (device, channels) {
        (Device::Cmyk, 4) => {
            for sample in &mut samples {
                *sample = 255 - *sample;
            }
            samples
        }
        (Device::Cmyk, _) => return None,
        (Device::Gray, n) => to_gray(samples, n)?,
        (Device::Rgb, 1) => samples.into_iter().flat_map(|value| [value; 3]).collect(),
        (Device::Rgb, 3) => samples,
        (Device::Rgb, 4) => samples.as_chunks::<4>().0.iter().flat_map(|&[c, m, y, k]| [c, m, y].map(|v| 255 - v.saturating_add(k))).collect(),
        _ => return None,
    };
    Some((bytes, device))
}

pub(crate) fn scaled(image: &image::GrayImage, w: u32, h: u32) -> image::GrayImage {
    use image::imageops::{FilterType::Triangle, resize};
    let width = u64::from(image.width());
    let height = u64::from(image.height());
    let natural = width * height;
    let target = u64::from(w) * u64::from(h);
    let horizontal_first = (width * u64::from(h)).saturating_mul(4) > natural.max(target).saturating_mul(5);
    let intermediate = horizontal_first.then(|| resize(image, w, image.height(), Triangle));
    resize(intermediate.as_ref().unwrap_or(image), w, h, Triangle)
}

fn png(size: Dimensions, rgb: Vec<u8>, opacity: Option<Vec<u8>>, matte: Option<[u8; 3]>) -> Result<Vec<u8>, String> {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, PngCompression};
    let (layout, pixels) = if let Some(alpha) = opacity {
        let rgba = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .zip(alpha)
            .flat_map(|(&[r, g, b], alpha)| {
                let mut pixel = [r, g, b, alpha];
                if let Some(matte) = matte
                    && alpha > 0
                {
                    for (channel, m) in pixel[..3].iter_mut().zip(matte.map(i32::from)) {
                        *channel = (m + (i32::from(*channel) - m) * 255 / i32::from(alpha)).clamp(0, 255) as u8;
                    }
                }
                pixel
            })
            .collect();
        (ChannelLayout::Rgba, rgba)
    } else {
        (ChannelLayout::Rgb, rgb)
    };
    let image = Image::from_u8(size.width as u32, size.height as u32, layout, pixels).map_err(|e| e.to_string())?;
    craft_image_codecs::encode(&image, Format::Png, &EncodeOptions { png_compression: PngCompression::Fast, ..EncodeOptions::default() })
        .map_err(|e| e.to_string())
}
