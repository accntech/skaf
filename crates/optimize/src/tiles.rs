//! Replace oversized images with a unit-square form containing lossless tiles.
//! Prepare every strip and its mask first so a rejected image stays untouched.
use super::{images, pool, predict};
use craft_pdf::{
    cos::{Dict, Document, ImageBudget, Object, Stream},
    filters::Filter,
};
use std::{collections::HashSet, fmt::Write};

pub const DOWNSAMPLED_ABOVE: u64 = 4 * 1024 * 1024;
const TILE: u32 = 2000;
const OVERLAP: u32 = 1;
type Pair = (u32, u32);
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq)]
pub struct TileReport {
    pub tiled: usize,
    pub left_whole: usize,
}

fn dimensions(stream: &Stream) -> Option<Pair> {
    let positive = |name: &[u8]| u32::try_from(stream.dict.int(name)?).ok().filter(|&n| n != 0);
    Some((positive(b"Width")?, positive(b"Height")?))
}
pub fn tile_large_images(doc: &mut Document) -> TileReport {
    let mut masks = HashSet::new();
    let mut queue = Vec::new();
    for (key, obj) in doc.scan_objects() {
        let Object::Stream(stream) = obj.as_ref() else { continue };
        if stream.dict.name(b"Subtype") != Some(b"Image") {
            continue;
        }
        for mask in [b"Mask".as_slice(), b"SMask"] {
            if let Some(target) = stream.dict.reference(mask) {
                masks.insert(target);
            }
        }
        if let Some((w, h)) = dimensions(stream)
            && u64::from(w) * u64::from(h) > DOWNSAMPLED_ABOVE
        {
            queue.push(key);
        }
    }
    let mut budget = ImageBudget::new(doc);
    let mut report = TileReport::default();
    for key in queue {
        if masks.contains(&key) {
            continue;
        }
        let obj = doc.get(key);
        let Object::Stream(input) = obj.as_ref() else { continue };
        if let Some(output) = make_form(doc, input, &mut budget) {
            doc.set(key, Object::Stream(output));
            report.tiled += 1;
        } else {
            report.left_whole += 1;
        }
    }
    report
}
struct StoredSamples {
    data: Vec<u8>,
    bits_per_pixel: usize,
    bits_per_component: i64,
}
impl StoredSamples {
    fn read(doc: &Document, src: &Stream, (w, h): Pair, soft: bool, budget: &mut ImageBudget) -> Option<Self> {
        if u64::from(w) * u64::from(h) > images::MAX_PIXELS {
            return None;
        }
        let d = &src.dict;
        let stencil = d.get(b"ImageMask").is_some_and(|v| matches!(doc.resolve(v).as_ref(), Object::Bool(true)));
        let jpeg = match src.filters().last().map(|entry| &entry.0) {
            Some(Filter::Jpx) => return None,
            Some(Filter::Dct) if stencil => return None,
            Some(Filter::Dct) => true,
            _ => false,
        };
        let channels = match d.get(b"ColorSpace") {
            _ if stencil => 1,
            Some(space) if jpeg => images::components(doc, space)?,
            Some(space) => predict::components(doc, space, 32)? as usize,
            None if soft => 1,
            None => return None,
        };
        if !(1..=32).contains(&channels) {
            return None;
        }
        let bits = if stencil {
            1
        } else if jpeg {
            8
        } else {
            d.int(b"BitsPerComponent")?
        };
        if !matches!(bits, 1 | 2 | 4 | 8 | 16) {
            return None;
        }
        let bits_per_pixel = bits as usize * channels;
        let row = (w as usize).checked_mul(bits_per_pixel)?.div_ceil(8);
        let len = row.checked_mul(h as usize)?;
        let mut data = if jpeg { images::pixels(doc, src, channels, budget)? } else { budget.decode(doc, src, images::allowance(len, h)?).ok()? };
        if data.len() < len {
            return None;
        }
        data.truncate(len);
        Some(Self { data, bits_per_pixel, bits_per_component: bits })
    }
    fn cut(&self, width: u32, (left, right): Pair, (top, bottom): Pair) -> Option<Vec<u8>> {
        if right > width || left >= right || top >= bottom {
            return None;
        }
        let bits = |n: u32| (n as usize).checked_mul(self.bits_per_pixel);
        let stride = bits(width)?.div_ceil(8);
        let start = bits(left)?;
        if !start.is_multiple_of(8) || stride == 0 {
            return None;
        }
        let start = start / 8;
        let end = bits(right)?.div_ceil(8);
        let rows = self.data.get((top as usize).checked_mul(stride)?..(bottom as usize).checked_mul(stride)?)?;
        if start == 0 && end == stride {
            return Some(rows.to_vec());
        }
        let mut output = Vec::with_capacity((end - start) * (bottom - top) as usize);
        for row in rows.chunks_exact(stride) {
            output.extend_from_slice(&row[start..end]);
        }
        Some(output)
    }
}
struct Plane {
    pixels: StoredSamples,
    attrs: Dict,
    width: u32,
}
impl Plane {
    fn load(doc: &Document, src: &Stream, dims: Pair, soft: bool, budget: &mut ImageBudget) -> Option<Self> {
        let pixels = StoredSamples::read(doc, src, dims, soft, budget)?;
        let mut attrs = Dict::new();
        attrs.set("Type", Object::name("XObject"));
        attrs.set("Subtype", Object::name("Image"));
        attrs.set("BitsPerComponent", Object::Int(pixels.bits_per_component));
        for key in ["ColorSpace", "Decode", "ImageMask", "Interpolate", "Matte", "Intent"] {
            if let Some(value) = src.dict.get(key.as_bytes()) {
                attrs.set(key, value.clone());
            }
        }
        if let Some(mask) = src.dict.get(b"Mask")
            && doc.resolve(mask).as_array().is_some()
        {
            attrs.set("Mask", mask.clone());
        }
        Some(Self { pixels, attrs, width: dims.0 })
    }
    fn tile(&self, x: Pair, y: Pair) -> Option<Stream> {
        let bytes = self.pixels.cut(self.width, x, y)?;
        let mut d = self.attrs.clone();
        d.set("Width", Object::Int((x.1 - x.0).into()));
        d.set("Height", Object::Int((y.1 - y.0).into()));
        Some(Stream::flate(d, &bytes))
    }
}
fn spans(len: u32, overlap: u32) -> impl Iterator<Item = Pair> {
    (0..len.max(1))
        .step_by(TILE as usize)
        .take_while(move |&x| x == 0 || len - x > overlap)
        .map(move |x| (x, x.saturating_add(TILE + overlap).min(len)))
}
fn tile_workers(bytes: usize, available: usize) -> usize {
    (bytes / (TILE as usize).pow(2)).min(available).clamp(1, 4)
}
fn number(value: f64) -> String {
    let text = format!("{value:.10}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}
fn make_form(doc: &mut Document, src: &Stream, budget: &mut ImageBudget) -> Option<Stream> {
    let dims = dimensions(src)?;
    let soft = src.dict.contains(b"SMask");
    let key = if soft { "SMask" } else { "Mask" };
    let mask = match src.dict.get(key.as_bytes()).map(|v| doc.resolve(v)).as_deref() {
        None | Some(Object::Null) => None,
        Some(Object::Array(_)) if !soft => None,
        Some(Object::Stream(s)) if dimensions(s) == Some(dims) => Some(Plane::load(doc, s, dims, soft, budget)?),
        _ => return None,
    };
    let picture = Plane::load(doc, src, dims, false, budget)?;
    let pad = if soft { 0 } else { OVERLAP };
    let grid: Vec<_> = spans(dims.1, pad).flat_map(|y| spans(dims.0, pad).map(move |x| (x, y))).collect();
    let total = picture.pixels.data.len().saturating_add(mask.as_ref().map_or(0, |plane| plane.pixels.data.len()));
    let encode = |&(x, y): &(Pair, Pair)| {
        let alpha = match &mask {
            None => None,
            Some(plane) => Some(plane.tile(x, y)?),
        };
        Some((picture.tile(x, y)?, alpha))
    };
    let results = pool::map(&grid, tile_workers(total, pool::workers(None)), encode, &mut |_| true).ok()?;
    let all = results.into_iter().map(Option::flatten).collect::<Option<Vec<_>>>()?;
    let mut names = Dict::new();
    let mut operators = String::with_capacity(grid.len() * 64);
    let (w, h) = (f64::from(dims.0), f64::from(dims.1));
    for (index, ((x, y), (mut piece, alpha))) in grid.into_iter().zip(all).enumerate() {
        if let Some(alpha) = alpha {
            piece.dict.set(key, Object::Ref(doc.add(Object::Stream(alpha))));
        }
        let name = format!("T{index}");
        names.set(name.as_bytes().to_vec(), Object::Ref(doc.add(Object::Stream(piece))));
        let [sx, sy, dx, dy] = [f64::from(x.1 - x.0) / w, f64::from(y.1 - y.0) / h, f64::from(x.0) / w, f64::from(dims.1 - y.1) / h].map(number);
        let _ = writeln!(operators, "q {sx} 0 0 {sy} {dx} {dy} cm /{name} Do Q");
    }
    let mut resources = Dict::new();
    resources.set("XObject", Object::Dict(names));
    let mut form = Dict::new();
    for (name, value) in [("Type", "XObject"), ("Subtype", "Form")] {
        form.set(name, Object::name(value));
    }
    form.set("Resources", Object::Dict(resources));
    form.set("BBox", Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(1), Object::Int(1)]));
    if let Some(layer) = src.dict.get(b"OC") {
        form.set("OC", layer.clone());
    }
    Some(Stream::flate(form, operators.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_are_cut_every_tile_with_an_overlap() {
        let spans = |len| spans(len, OVERLAP).collect::<Vec<_>>();
        assert_eq!(spans(1), [(0, 1)]);
        assert_eq!(spans(2000), [(0, 2000)]);
        // The 2001st pixel is the first tile's overlap: no tile of its own.
        assert_eq!(spans(2001), [(0, 2001)]);
        assert_eq!(spans(2002), [(0, 2001), (2000, 2002)]);
        assert_eq!(spans(6000), [(0, 2001), (2000, 4001), (4000, 6000)]);
        // Every pixel is in a tile, and no tile has more than its side and the overlap.
        for len in [1, 1999, 2000, 2001, 2002, 4001, 4002, 6000, 123_457] {
            let s = spans(len);
            let zero: Vec<_> = super::spans(len, 0).collect();
            assert!(zero.windows(2).all(|w| w[1].0 == w[0].1), "{len}: tiles without an overlap meet exactly");
            assert_eq!(s.first().map(|t| t.0), Some(0));
            assert_eq!(s.last().map(|t| t.1), Some(len));
            assert!(s.windows(2).all(|w| w[1].0 < w[0].1), "{len}: a gap");
            assert!(s.iter().all(|(a, b)| b - a <= TILE + OVERLAP && a % 8 == 0), "{len}");
        }
    }

    #[test]
    fn a_tile_takes_whole_bytes_of_each_row_at_any_bit_depth() {
        // Two rows of 4004 one-bit pixels: 501 bytes each, the last holding 4 pixels.
        let row: Vec<u8> = (0..501).map(|i| i as u8).collect();
        let samples = StoredSamples { data: [row.clone(), row.iter().map(|b| !b).collect()].concat(), bits_per_pixel: 1, bits_per_component: 1 };
        let tile = samples.cut(4004, (4000, 4004), (0, 2)).unwrap();
        assert_eq!(tile, [row[500], !row[500]]);
        let first = samples.cut(4004, (0, 2001), (1, 2)).unwrap();
        assert_eq!(first.len(), 251);
        assert_eq!(first[0], !row[0]);
        // Sixteen-bit RGB: six bytes a pixel.
        let rgb16 = StoredSamples { data: (0..=255u8).cycle().take(6 * 2002).collect(), bits_per_pixel: 48, bits_per_component: 16 };
        assert_eq!(rgb16.cut(2002, (2000, 2002), (0, 1)).unwrap(), rgb16.data[12_000..12_012]);
        // Rows past the data are no tile, not a panic.
        assert_eq!(samples.cut(4004, (0, 8), (1, 3)), None);
    }

    #[test]
    fn only_work_worth_a_thread_gets_one() {
        // A 1-bit A4 page at 600 ppi, about 1 MB decoded: a few ms of work, done where it is.
        assert_eq!(tile_workers(4960 * 7016 / 8, 8), 1);
        // The same page in RGB, 104 MB: more than one worker.
        assert!(tile_workers(4960 * 7016 * 3, 8) > 1);
        assert_eq!(tile_workers(4960 * 7016 * 3, 1), 1, "never more than available");
    }

    #[test]
    fn tile_cuts_reject_unaligned_origins_and_out_of_bounds_rows() {
        let one = StoredSamples { data: vec![255; 8], bits_per_pixel: 1, bits_per_component: 1 };
        assert!(one.cut(8, (1, 7), (0, 1)).is_none());
        assert!(one.cut(8, (0, 9), (0, 1)).is_none());
        assert!(one.cut(8, (0, 8), (1, u32::MAX)).is_none());
        assert_eq!(one.cut(8, (0, 8), (0, 8)).unwrap(), vec![255; 8]);
    }

    #[test]
    fn numbers_are_written_plainly() {
        assert_eq!(number(0.0), "0");
        assert_eq!(number(1.0), "1");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(2001.0 / 35_000.0), "0.0571714286");
        assert_eq!(number(1.0 - 4001.0 / 6000.0), "0.3331666667");
    }
}
