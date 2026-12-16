//! Clearing the pixels of an image under redaction regions. The image is decoded, every pixel
//! whose footprint intersects a region is set to zero (no ink for image masks), and the result is
//! written as a new image, Flate, or for a one-bit image of one component Group 4, or JBIG2 when it
//! was JBIG2, whichever is smallest; the original object is untouched (other pages may use it).
//! CCITT fax and JBIG2 images decode through `ImageBudget::decode`, but for Group 3 on
//! bytes, which Baya PDF's renderer may draw as other rows, and a JBIG2 page of other rows than the
//! image's. Images whose codec Baya PDF can't decode (DCT, JPX), and those, return `None`, and the
//! caller removes the whole image instead; that is fail-closed.

use std::ops::Range;

use craft_pdf::cos::content::{Matrix, overlaps};
use craft_pdf::cos::{Dict, Document, ImageBudget, Object, Stream};

/// Most pixels an image may have to be cleared in place (larger ones are removed), or to be stored
/// again without shared `/JBIG2Globals` (see [`crate::globals::without_dictionary`]).
pub(crate) const MAX_PIXELS: u64 = craft_pdf::cos::MAX_REDACTED_IMAGE_PIXELS;

/// The components of image `s`'s colour space, through any references (`None` when unknown).
pub(crate) fn components(doc: &Document, s: &Stream) -> Option<usize> {
    let value = crate::globals::followed(doc, s.dict.get(b"ColorSpace")?);
    let operands = value.as_array();
    let name = value.as_name().or_else(|| operands?.first()?.as_name())?;
    if name == b"ICCBased" {
        let profile = crate::globals::followed(doc, operands?.get(1)?);
        let Object::Stream(profile) = &*profile else { return None };
        let count = profile.dict.int(b"N")?;
        return matches!(count, 1 | 3 | 4).then_some(count as usize);
    }
    base_components(name)
}

pub(crate) fn base_components(name: &[u8]) -> Option<usize> {
    match name {
        b"DeviceGray" | b"G" | b"CalGray" | b"Indexed" | b"I" | b"Separation" => Some(1),
        b"DeviceRGB" | b"RGB" | b"CalRGB" | b"Lab" => Some(3),
        b"DeviceCMYK" | b"CMYK" => Some(4),
        _ => None,
    }
}

/// `Ok(Some(copy))` with the covered pixels cleared, `Ok(None)` when no pixel intersects,
/// `Err(())` when the image can't be cleared (the caller removes it).
#[allow(clippy::result_unit_err)]
pub(crate) fn clear(doc: &Document, s: &Stream, ctm: &Matrix, rects: &[[f64; 4]], budget: &mut ImageBudget) -> Result<Option<Stream>, ()> {
    decode_and_clear(doc, s, ctm, rects, budget).ok_or(())
}

fn decode_and_clear(doc: &Document, s: &Stream, ctm: &Matrix, rects: &[[f64; 4]], budget: &mut ImageBudget) -> Option<Option<Stream>> {
    let format = RasterLayout::read(doc, s)?;
    let mut raster = budget.decode(doc, s, format.decode_limit()?).ok()?;
    if raster.len() < format.bytes {
        return None;
    }
    raster.truncate(format.bytes);
    let blank = format.mask && !inverted_mask(doc, s);
    if !clear_rows(&mut raster, &format, ctm, rects, blank)? {
        return Some(None);
    }
    let mut dict = s.dict.clone();
    for key in [b"Length".as_slice(), b"DecodeParms", b"DP", b"Alternates"] {
        dict.remove(key);
    }
    if !data_elsewhere(doc, s) {
        dict.remove(b"FFilter");
        dict.remove(b"FDecodeParms");
    }
    Some(Some(smallest(dict, &raster, format.width, format.height, format.bits_per_pixel == 1, format.codec == Codec::Jbig2)))
}

#[derive(PartialEq, Eq)]
enum Codec {
    Ordinary,
    Fax,
    Jbig2,
}

impl Codec {
    fn read(filter: Option<&Object>) -> Option<Self> {
        let entries = match filter {
            None => return Some(Self::Ordinary),
            Some(Object::Array(chain)) => chain.as_slice(),
            Some(name @ Object::Name(_)) => std::slice::from_ref(name),
            _ => return None,
        };
        let mut terminal = Self::Ordinary;
        for entry in entries {
            let name = entry.as_name()?;
            if name == b"Crypt" {
                continue;
            }
            if terminal != Self::Ordinary {
                return None;
            }
            terminal = match name {
                b"CCITTFaxDecode" | b"CCF" => Self::Fax,
                b"JBIG2Decode" => Self::Jbig2,
                b"FlateDecode" | b"Fl" | b"LZWDecode" | b"LZW" | b"ASCII85Decode" | b"A85" | b"ASCIIHexDecode" | b"AHx" | b"RunLengthDecode"
                | b"RL" => Self::Ordinary,
                _ => return None,
            };
        }
        Some(terminal)
    }
}

struct RasterLayout {
    width: usize,
    height: usize,
    bits_per_pixel: usize,
    stride: usize,
    bytes: usize,
    codec: Codec,
    mask: bool,
}

impl RasterLayout {
    fn read(doc: &Document, image: &Stream) -> Option<Self> {
        let dict = &image.dict;
        if dict.contains(b"SMask") || dict.contains(b"Mask") {
            return None;
        }
        let codec = Codec::read(dict.get(b"Filter"))?;
        if codec == Codec::Fax && doc.fax_params(image).is_none_or(|params| params.k >= 0 && params.encoded_byte_align) {
            return None;
        }
        let width = usize::try_from(dict.int(b"Width")?).ok()?;
        let height = usize::try_from(dict.int(b"Height")?).ok()?;
        let pixels = width.checked_mul(height)?;
        if pixels == 0 || pixels as u64 > MAX_PIXELS {
            return None;
        }
        let mask = matches!(dict.get(b"ImageMask"), Some(Object::Bool(true)));
        let (channels, bits) = if mask { (1, 1) } else { (components(doc, image)?, usize::try_from(dict.int(b"BitsPerComponent")?).ok()?) };
        if !matches!(bits, 1 | 2 | 4 | 8 | 16) || (codec == Codec::Jbig2 && (channels, bits) != (1, 1)) {
            return None;
        }
        let bits_per_pixel = channels.checked_mul(bits)?;
        let stride = width.checked_mul(bits_per_pixel)?.div_ceil(8);
        let bytes = stride.checked_mul(height)?;
        bytes.checked_mul(8)?;
        Some(Self { width, height, bits_per_pixel, stride, bytes, codec, mask })
    }

    fn decode_limit(&self) -> Option<usize> {
        let intermediate = if self.codec == Codec::Fax {
            self.width.checked_mul(self.height)?.checked_add(self.height.checked_mul(4)?)?
        } else {
            self.bytes.checked_add(self.height)?.checked_mul(3)?
        };
        intermediate.checked_add(4096)
    }
}

fn inverted_mask(doc: &Document, stream: &Stream) -> bool {
    let Some(decode) = stream.dict.get(b"Decode").map(|value| crate::globals::followed(doc, value)) else { return false };
    let Some(first) = decode.as_array().and_then(|values| values.first()) else { return false };
    crate::globals::followed(doc, first).as_f64() == Some(1.0)
}

fn clear_rows(data: &mut [u8], layout: &RasterLayout, ctm: &Matrix, rects: &[[f64; 4]], blank: bool) -> Option<bool> {
    if !ctm.0.iter().all(|v| v.is_finite()) || !ctm.bbox([0.0, 0.0, 1.0, 1.0]).iter().all(|v| v.is_finite()) {
        return None;
    }
    let mut cleared = false;
    let mut spans = Vec::new();
    for (index, row) in data.chunks_exact_mut(layout.stride).enumerate() {
        let y0 = 1.0 - (index + 1) as f64 / layout.height as f64;
        let y1 = 1.0 - index as f64 / layout.height as f64;
        let row_box = ctm.bbox([0.0, y0, 1.0, y1]);
        if !row_box.iter().all(|v| v.is_finite()) {
            return None;
        }
        let pixel = |column: usize| ctm.bbox([column as f64 / layout.width as f64, y0, (column + 1) as f64 / layout.width as f64, y1]);
        spans.clear();
        for &rect in rects {
            if !overlaps(rect, row_box, 0.0) {
                continue;
            }
            let horizontal = covered_span(&pixel, 0..layout.width, rect, 0, ctm.0[0] >= 0.0);
            let span = covered_span(&pixel, horizontal, rect, 1, ctm.0[1] >= 0.0);
            if !span.is_empty() {
                spans.push(span);
            }
        }
        spans.sort_unstable_by_key(|span| span.start);
        let mut written = 0;
        for span in spans.drain(..) {
            let start = span.start.max(written);
            if start < span.end {
                write_bits(row, start * layout.bits_per_pixel..span.end * layout.bits_per_pixel, blank);
                written = span.end;
                cleared = true;
            }
        }
    }
    Some(cleared)
}

/// On a row of a transformed image, a pixel's projected lower and upper edges are both
/// monotone in its column index. Intersect the interval of overlapping pixels on each axis.
/// The same corner projection as the single-pixel test keeps edge behavior consistent.
fn covered_span(pixel: &impl Fn(usize) -> [f64; 4], span: Range<usize>, rect: [f64; 4], axis: usize, increasing: bool) -> Range<usize> {
    let lower = axis;
    let upper = axis + 2;
    let before = |column| {
        let pixel = pixel(column);
        if increasing { pixel[upper] <= rect[lower] } else { pixel[lower] >= rect[upper] }
    };
    let within = |column| {
        let pixel = pixel(column);
        if increasing { pixel[lower] < rect[upper] } else { pixel[upper] > rect[lower] }
    };
    let start = partition(span.clone(), before);
    let end = partition(start..span.end, within);
    start..end
}

fn partition(span: Range<usize>, left: impl Fn(usize) -> bool) -> usize {
    let (mut lower, mut upper) = (span.start, span.end);
    while lower < upper {
        let middle = lower + (upper - lower) / 2;
        if left(middle) {
            lower = middle + 1;
        } else {
            upper = middle;
        }
    }
    lower
}

fn write_bits(row: &mut [u8], bits: Range<usize>, blank: bool) {
    let first = bits.start / 8;
    let last = (bits.end - 1) / 8;
    let start_mask = 0xff >> (bits.start % 8);
    let end_mask = 0xff << (7 - (bits.end - 1) % 8);
    let apply = |byte: &mut u8, mask: u8| {
        if blank {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    };
    if first == last {
        apply(&mut row[first], start_mask & end_mask);
    } else {
        apply(&mut row[first], start_mask);
        row[first + 1..last].fill(if blank { 0xff } else { 0 });
        apply(&mut row[last], end_mask);
    }
}

/// Whether `s`'s data is in another file, which a reader may draw instead of what is here: a `/F`
/// that isn't null, through any references (a null entry is as if absent, and a reference to no
/// object is null, ISO 32000-2 §7.3.7 and §7.3.10). A ring of references counts as a file.
pub(crate) fn data_elsewhere(doc: &Document, s: &Stream) -> bool {
    s.dict.get(b"F").is_some_and(|f| !matches!(&*crate::globals::followed(doc, f), Object::Null))
}

/// The cleared samples `data` of a `w` × `h` image as a stream with `dict`: Flate, or, for one bit
/// of one component (`bilevel`, a scan as a rule, which Flate stores several times larger), CCITT
/// Group 4, or JBIG2 when the image was JBIG2 (`jbig2`; JBIG2 is PDF 1.4, which such a file already
/// is), whichever is smallest as stored, dictionary included (a tiny image can lose by Group 4's
/// parameters). Both decode to `data`, cleared before it is coded, so nothing of the original's
/// code is carried over; Group 4 or JBIG2 that can't code the rows (too wide) is left out.
pub(crate) fn smallest(dict: Dict, data: &[u8], w: usize, h: usize, bilevel: bool, jbig2: bool) -> Stream {
    let mut best = Stream::flate(dict.clone(), data);
    if !bilevel {
        return best;
    }
    let (Ok(columns), Ok(rows)) = (u32::try_from(w), u32::try_from(h)) else { return best };
    let mut cost = stored_len(&best);
    if let Ok(encoded) = craft_pdf::filters::encode_g4(data, columns, rows) {
        let mut descriptor = dict.clone();
        let parameters = Dict::from_iter([
            (b"K".to_vec(), Object::Int(-1)),
            (b"Columns".to_vec(), Object::Int(i64::from(columns))),
            (b"Rows".to_vec(), Object::Int(i64::from(rows))),
        ]);
        descriptor.set(b"Filter".to_vec(), Object::name("CCITTFaxDecode"));
        descriptor.set(b"DecodeParms".to_vec(), Object::Dict(parameters));
        let candidate = Stream::from_raw(descriptor, encoded);
        let size = stored_len(&candidate);
        if size < cost {
            cost = size;
            best = candidate;
        }
    }
    if jbig2 && let Ok(encoded) = craft_pdf::filters::encode_jbig2(data, columns, rows) {
        let mut descriptor = dict;
        descriptor.set(b"Filter".to_vec(), Object::name("JBIG2Decode"));
        let candidate = Stream::from_raw(descriptor, encoded);
        if stored_len(&candidate) < cost {
            return candidate;
        }
    }
    best
}

/// The bytes stream `s` takes in a file: its data and its dictionary as written.
fn stored_len(s: &Stream) -> usize {
    let mut dict = Vec::new();
    craft_pdf::cos::serialize(&Object::Dict(s.dict.clone()), &mut dict);
    dict.len().saturating_add(s.raw.len())
}

#[cfg(test)]
mod span_tests {
    use super::*;

    #[test]
    fn raster_spans_match_pixel_intersections() {
        let transforms = [
            Matrix::IDENTITY,
            Matrix([-2., 1., 0.3, -1., 2., 7.]),
            Matrix([0., 1., -1., 0., 1., 0.]),
            Matrix([1., 0.25, -0.8, 0.75, 1.2, 0.4]),
            Matrix([1., 0., 0., 1., 0., 1.]),
        ];
        let regions = [[0.12, 0.37, 0.31, 7.4], [0.25, 0.75, 1.25, 1.75], [1.1, 0.7, 1.25, 1.0], [-1., 4.9, 0.25, 6.9]];
        for ctm in transforms {
            for width in [1_usize, 7, 8, 9, 31] {
                let height = 17;
                for bits_per_pixel in [1, 2, 4, 8, 12, 24, 48] {
                    let stride = (width * bits_per_pixel).div_ceil(8);
                    let layout = RasterLayout { width, height, bits_per_pixel, stride, bytes: stride * height, codec: Codec::Ordinary, mask: false };
                    for blank in [false, true] {
                        let mut actual: Vec<u8> = (0..layout.bytes).map(|i| i.wrapping_mul(137) as u8).collect();
                        let mut expected = actual.clone();
                        let mut changed = false;
                        for y in 0..height {
                            let y0 = 1.0 - (y + 1) as f64 / height as f64;
                            let y1 = 1.0 - y as f64 / height as f64;
                            for x in 0..width {
                                let pixel = ctm.bbox([x as f64 / width as f64, y0, (x + 1) as f64 / width as f64, y1]);
                                if !regions.iter().any(|r| overlaps(*r, pixel, 0.0)) {
                                    continue;
                                }
                                changed = true;
                                let first = y * stride * 8 + x * bits_per_pixel;
                                for bit in first..first + bits_per_pixel {
                                    let mask = 1 << (7 - bit % 8);
                                    if blank {
                                        expected[bit / 8] |= mask;
                                    } else {
                                        expected[bit / 8] &= !mask;
                                    }
                                }
                            }
                        }
                        assert_eq!(clear_rows(&mut actual, &layout, &ctm, &regions, blank), Some(changed));
                        assert_eq!(actual, expected, "{ctm:?}, width {width}, {bits_per_pixel} bits, blank {blank}");
                    }
                }
            }
        }
    }
}
