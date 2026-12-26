//! A T.88 Huffman text-region encoder with lossless connected-component symbols.
use super::{Result, image, number, page_with_number, segment_limit};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SYMBOL_PIXELS: usize = 1 << 24;
const MAX_SYMBOLS: usize = 4096;
const MAX_PLACEMENTS: usize = 131_072;
const MAX_GLYPH_PIXELS: usize = 32_768;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Glyph {
    h: u32,
    w: u32,
    bits: Vec<u8>,
}

struct Scan {
    w: u32,
    h: u32,
    // Each glyph stores black component samples only, as T.88 bitmap bits.
    marks: BTreeMap<Glyph, Vec<(u32, u32)>>,
}

fn scan(data: &[u8], w: u32, h: u32, stride: usize) -> Option<Scan> {
    let width = w as usize;
    let height = h as usize;
    let size = width.checked_mul(height)?;
    if size > MAX_SYMBOL_PIXELS {
        return None;
    }
    let mut scanned = vec![0u8; size.div_ceil(8)];
    let mut marks: BTreeMap<Glyph, Vec<(u32, u32)>> = BTreeMap::new();
    let mut stack = Vec::new();
    let mut area = Vec::new();
    let mut count = 0;
    let mut symbol_pixels = 0;
    let mut mark_black = |x: usize, y: usize| {
        let idx = y * width + x;
        let mask = 128 >> (idx % 8);
        let visited = &mut scanned[idx / 8];
        if *visited & mask != 0 || data[y * stride + x / 8] & (128 >> (x % 8)) != 0 {
            return None;
        }
        *visited |= mask;
        Some((x, y))
    };
    for y in 0..height {
        for x in 0..width {
            let Some(start) = mark_black(x, y) else {
                continue;
            };
            count += 1;
            if count > MAX_PLACEMENTS {
                return None;
            }
            let (mut left, mut right, mut top, mut bottom) = (x, x, y, y);
            stack.push(start);
            area.clear();
            while let Some((cx, cy)) = stack.pop() {
                area.push((cx, cy));
                if area.len() > MAX_GLYPH_PIXELS {
                    return None;
                }
                left = left.min(cx);
                right = right.max(cx);
                top = top.min(cy);
                bottom = bottom.max(cy);
                for ny in cy.saturating_sub(1)..=(cy + 1).min(height - 1) {
                    for nx in cx.saturating_sub(1)..=(cx + 1).min(width - 1) {
                        if let Some(point) = mark_black(nx, ny) {
                            stack.push(point);
                        }
                    }
                }
            }
            let (gw, gh) = (right + 1 - left, bottom + 1 - top);
            if gw * gh > MAX_GLYPH_PIXELS {
                return None;
            }
            let pitch = gw.div_ceil(8);
            let mut bits = vec![0u8; pitch * gh];
            for &(x, y) in &area {
                let x = x - left;
                bits[(y - top) * pitch + x / 8] |= 128 >> (x % 8);
            }
            let glyph = Glyph {
                h: gh as u32,
                w: gw as u32,
                bits,
            };
            let list = marks.entry(glyph).or_default();
            if list.is_empty() {
                symbol_pixels += gw * gh;
                if symbol_pixels > MAX_SYMBOL_PIXELS {
                    return None;
                }
            }
            list.push((left as u32, top as u32));
            if marks.len() > MAX_SYMBOLS {
                return None;
            }
        }
    }

    Some(Scan { w, h, marks })
}

struct BitStream {
    bytes: Vec<u8>,
    used: usize,
}

impl BitStream {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            used: 0,
        }
    }
    fn put(&mut self, value: u32, len: usize) {
        for i in (0..len).rev() {
            if self.used == 0 {
                self.bytes.push(0);
            }
            if value & (1 << i) != 0 {
                let idx = self.bytes.len() - 1;
                self.bytes[idx] |= 128 >> self.used;
            }
            self.used = (self.used + 1) % 8;
        }
    }
    fn align(&mut self) {
        self.used = 0;
    }
}

// Base value, prefix bits, prefix length, and additional bits for the prescribed T.88 tables.
// High tails extend from their base and use 32 additional bits.
type Code = (u32, usize, usize);
type Table = &'static [(i32, Code)];
const A: Table = &[
    (0, (0, 1, 4)),
    (16, (2, 2, 8)),
    (272, (6, 3, 16)),
    (65_808, (7, 3, 32)),
];
const B: Table = &[
    (0, (0, 1, 0)),
    (1, (2, 2, 0)),
    (2, (6, 3, 0)),
    (3, (14, 4, 3)),
    (11, (30, 5, 6)),
    (75, (62, 6, 32)),
];
const D: Table = &[
    (1, (0, 1, 0)),
    (2, (2, 2, 0)),
    (3, (6, 3, 0)),
    (4, (14, 4, 3)),
    (12, (30, 5, 6)),
    (76, (31, 5, 32)),
];
const F: Table = &[
    (-2048, (28, 5, 10)),
    (-1024, (8, 4, 9)),
    (-512, (9, 4, 8)),
    (-256, (10, 4, 7)),
    (-128, (29, 5, 6)),
    (-64, (30, 5, 5)),
    (-32, (11, 4, 5)),
    (0, (0, 2, 7)),
    (128, (2, 3, 7)),
    (256, (3, 3, 8)),
    (512, (12, 4, 9)),
    (1024, (13, 4, 10)),
    (2048, (63, 6, 32)),
];
const H: Table = &[
    (-15, (252, 8, 3)),
    (-7, (508, 9, 1)),
    (-5, (253, 8, 1)),
    (-3, (509, 9, 0)),
    (-2, (124, 7, 0)),
    (-1, (10, 4, 0)),
    (0, (0, 2, 1)),
    (2, (26, 5, 0)),
    (3, (58, 6, 0)),
    (4, (4, 3, 4)),
    (20, (59, 6, 1)),
    (22, (11, 4, 4)),
    (38, (12, 4, 5)),
    (70, (27, 5, 6)),
    (134, (28, 5, 7)),
    (262, (60, 6, 7)),
    (390, (125, 7, 8)),
    (646, (61, 6, 10)),
    (1670, (511, 9, 32)),
];
const K: Table = &[
    (1, (0, 1, 0)),
    (2, (2, 2, 1)),
    (4, (12, 4, 0)),
    (5, (13, 4, 1)),
    (7, (28, 5, 1)),
    (9, (29, 5, 2)),
    (13, (60, 6, 2)),
    (17, (122, 7, 2)),
    (21, (123, 7, 3)),
    (29, (124, 7, 4)),
    (45, (125, 7, 5)),
    (77, (126, 7, 6)),
    (141, (127, 7, 32)),
];

fn table(bits: &mut BitStream, table: Table, value: i32) -> Result<()> {
    if let Some(&(base, (prefix, len, tail))) = table.iter().rev().find(|row| row.0 <= value) {
        bits.put(prefix, len);
        bits.put((value - base) as u32, tail);
        return Ok(());
    }
    let (base, prefix, len) = match table.first().map(|row| row.0) {
        Some(-2048) => (-2049, 62, 6),
        Some(-15) => (-16, 510, 9),
        _ => return Err(segment_limit()),
    };
    bits.put(prefix, len);
    bits.put((base - value) as u32, 32);
    Ok(())
}

fn dictionary(glyphs: &[&Glyph]) -> Result<Vec<u8>> {
    let mut header = vec![0, 1]; // Huffman, no refinement. Tables D, B and A.
    number(&mut header, glyphs.len() as u32);
    number(&mut header, glyphs.len() as u32);
    let mut bits = BitStream::new();
    let mut old_height = 0;
    for class in glyphs.chunk_by(|a, b| a.h == b.h) {
        let height = class[0].h;
        table(&mut bits, D, (height - old_height) as i32)?;
        old_height = height;
        let mut last = 0;
        let mut total_width = 0;
        for g in class {
            table(&mut bits, B, (g.w - last) as i32)?;
            last = g.w;
            total_width += g.w as usize;
        }
        bits.put(63, 6); // Table B out-of-band ends the width list.
        table(&mut bits, A, 0)?; // An uncompressed collective bitmap.
        bits.align();
        let stride = total_width.div_ceil(8);
        for row in 0..height as usize {
            let old_len = bits.bytes.len();
            bits.bytes.resize(old_len + stride, 0);
            let dest = &mut bits.bytes[old_len..];
            let mut x = 0;
            for g in class {
                let pitch = (g.w as usize).div_ceil(8);
                let row_bits = &g.bits[row * pitch..(row + 1) * pitch];
                for i in 0..g.w as usize {
                    if row_bits[i / 8] & (128 >> (i % 8)) != 0 {
                        dest[(x + i) / 8] |= 128 >> ((x + i) % 8);
                    }
                }
                x += g.w as usize;
            }
        }
    }
    table(&mut bits, A, 0)?; // No non-exported symbols.
    table(&mut bits, A, glyphs.len() as i32)?;
    header.extend_from_slice(&bits.bytes);
    Ok(header)
}

fn text_region(scan: &Scan, shared: &[&Glyph], local: &[&Glyph]) -> Result<Vec<u8>> {
    let glyphs: Vec<_> = shared.iter().chain(local).copied().collect();
    let ids: BTreeMap<_, _> = glyphs
        .iter()
        .copied()
        .enumerate()
        .map(|(id, g)| (g, id))
        .collect();
    let mut locations: Vec<_> = scan
        .marks
        .iter()
        .flat_map(|(glyph, places)| places.iter().map(|&(x, y)| (y, x, ids[glyph])))
        .collect();
    locations.sort_unstable();
    let mut header = Vec::new();
    for value in [scan.w, scan.h, 0, 0] {
        number(&mut header, value);
    }
    header.extend_from_slice(&[0, 0, 0x11, 0, 0]); // OR, top-left, 1-row strips, Huffman defaults.
    number(&mut header, locations.len() as u32);

    // Construct a canonical complete binary tree with only two adjacent code lengths.
    let large_len = glyphs.len().next_power_of_two().ilog2().max(1);
    let small = if glyphs.len() < 2 {
        0
    } else {
        (1 << large_len) - glyphs.len()
    };
    let small_len = if small == 0 {
        large_len + 1
    } else {
        large_len - 1
    };
    let mut bits = BitStream::new();
    for code in 0..35 {
        bits.put(u32::from(code == small_len || code == large_len), 4);
    }
    let small_code = u32::from(small_len > large_len);
    for id in 0..glyphs.len() {
        bits.put(
            if id < small {
                small_code
            } else {
                1 - small_code
            },
            1,
        );
    }
    bits.align();

    table(&mut bits, K, 1)?; // Initial strip coordinate is negated by the decoder.
    let mut above = -1;
    let mut previous_first_x = 0;
    for strip in locations.chunk_by(|a, b| a.0 == b.0) {
        let (row, first_x, _) = strip[0];
        table(&mut bits, K, row as i32 - above)?;
        above = row as i32;
        table(&mut bits, F, first_x as i32 - previous_first_x)?;
        previous_first_x = first_x as i32;
        let mut previous_edge = first_x as i32;
        for (i, &(_, x, id)) in strip.iter().enumerate() {
            if i != 0 {
                table(&mut bits, H, x as i32 - previous_edge)?;
            }
            previous_edge = (x + glyphs[id].w - 1) as i32;
            if id < small {
                bits.put(id as u32, small_len as usize);
            } else {
                bits.put((id + small) as u32, large_len as usize);
            }
        }
        bits.put(1, 2); // Table H out-of-band ends this strip.
    }
    header.extend_from_slice(&bits.bytes);
    Ok(header)
}

fn segment(out: &mut Vec<u8>, id: u8, kind: u8, page: u8, refs: &[u8], data: &[u8]) -> Result<()> {
    number(out, u32::from(id));
    let retention = (1 << (refs.len() + 1)) - 1;
    out.extend_from_slice(&[kind, ((refs.len() as u8) << 5) | retention]);
    out.extend_from_slice(refs);
    out.push(page);
    number(out, u32::try_from(data.len()).map_err(|_| segment_limit())?);
    out.extend_from_slice(data);
    Ok(())
}

fn symbol_page(scan: &Scan, shared: &[&Glyph], local: &[&Glyph]) -> Result<Vec<u8>> {
    let huffman = assemble_page(scan, shared, local, false)?;
    let arithmetic = assemble_page(scan, shared, local, true)?;
    Ok(if huffman.len() <= arithmetic.len() {
        huffman
    } else {
        arithmetic
    })
}

fn assemble_page(
    scan: &Scan,
    shared: &[&Glyph],
    local: &[&Glyph],
    arithmetic: bool,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut refs = Vec::new();
    let mut id = if shared.is_empty() {
        1
    } else {
        refs.push(1);
        2
    };
    page_with_number(&mut out, scan.w, scan.h, u32::from(id))?;
    id += 1;
    if !local.is_empty() {
        let payload = if arithmetic {
            arithmetic_dictionary(local)
        } else {
            dictionary(local)?
        };
        segment(&mut out, id, 0, 1, &[], &payload)?;
        refs.push(id);
        id += 1;
    }
    let payload = if arithmetic {
        arithmetic_text_region(scan, shared, local)
    } else {
        text_region(scan, shared, local)?
    };
    segment(&mut out, id, 7, 1, &refs, &payload)?;
    Ok(out)
}

pub fn encode(data: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let generic = super::encode_jbig2_generic(data, w, h)?;
    let (data, stride) = image(data, w, h)?;
    let Some(scan) = scan(data, w, h, stride) else {
        return Ok(generic);
    };
    if scan.marks.is_empty() {
        return Ok(generic);
    }
    let local = scan.marks.keys().collect::<Vec<_>>();
    let coded = symbol_page(&scan, &[], &local)?;
    Ok(if coded.len() < generic.len() {
        coded
    } else {
        generic
    })
}

#[derive(Debug)]
pub struct SharedJbig2 {
    pub globals: Vec<u8>,
    pub images: Vec<Option<Vec<u8>>>,
}

pub fn encode_shared(images: &[(&[u8], u32, u32)]) -> Result<Option<SharedJbig2>> {
    let mut scans = Vec::new();
    let mut batch_pixels = 1 << 27;
    for &(data, w, h) in images {
        let (data, stride) = image(data, w, h)?;
        let pixels = u64::from(w) * u64::from(h);
        if pixels <= batch_pixels && pixels <= MAX_SYMBOL_PIXELS as u64 {
            batch_pixels -= pixels;
            scans.push(scan(data, w, h, stride));
        } else {
            scans.push(None);
        }
    }
    let mut repeated = BTreeMap::new();
    for scan in scans.iter().flatten() {
        for key in scan.marks.keys() {
            *repeated.entry(key).or_insert(0) += 1;
        }
    }
    let shared: Vec<_> = repeated
        .into_iter()
        .filter_map(|(mark, count)| (count > 1).then_some(mark))
        .take(MAX_SYMBOLS)
        .collect();
    if shared.len() < 2 {
        return Ok(None);
    }
    let selected: BTreeSet<_> = shared.iter().copied().collect();
    let huffman = dictionary(&shared)?;
    let arithmetic = arithmetic_dictionary(&shared);
    // Both formats export symbols in the same order. The page streams can
    // therefore choose their text-region coding independently of the globals.
    let payload = if huffman.len() <= arithmetic.len() {
        huffman
    } else {
        arithmetic
    };
    let mut globals = Vec::new();
    segment(&mut globals, 1, 0, 0, &[], &payload)?;
    let mut coded = Vec::new();
    for scan in scans.iter().map(Option::as_ref) {
        let Some(scan) = scan else {
            coded.push(None);
            continue;
        };
        if !scan.marks.keys().any(|g| selected.contains(g)) {
            coded.push(None);
            continue;
        }
        let local: Vec<_> = scan
            .marks
            .keys()
            .filter(|g| !selected.contains(*g))
            .collect();
        let page = symbol_page(scan, &shared, &local)?;
        coded.push(Some(page));
    }
    Ok(Some(SharedJbig2 {
        globals,
        images: coded,
    }))
}

// Each named integer procedure in T.88 Annex A has independent contexts.
struct Integers([u8; 512]);
impl Default for Integers {
    fn default() -> Self {
        Self([0; 512])
    }
}
impl Integers {
    fn write(&mut self, coder: &mut super::arithmetic::Encoder, value: Option<i32>) {
        let magnitude = value.unwrap_or(0).unsigned_abs();
        let mut prev = 1;
        let mut put = |bit| {
            coder.encode(&mut self.0[prev], bit);
            let next = (prev << 1) | usize::from(bit);
            prev = if prev < 256 { next } else { (next & 511) | 256 };
        };
        put(value.is_none_or(|n| n < 0));
        let ranges = [(0, 2), (4, 4), (20, 6), (84, 8), (340, 12), (4436, 32)];
        for (i, (base, len)) in ranges.into_iter().enumerate() {
            let later = ranges
                .get(i + 1)
                .is_some_and(|(next, _)| magnitude >= *next);
            if i + 1 < ranges.len() {
                put(later);
            }
            if later {
                continue;
            }
            for bit in (0..len).rev() {
                put((magnitude - base) & (1 << bit) != 0);
            }
            break;
        }
    }
}

fn arithmetic_dictionary(glyphs: &[&Glyph]) -> Vec<u8> {
    use super::{TEMPLATE_ZERO, arithmetic::Encoder, encode_bitmap};
    let mut out = vec![0, 0]; // Arithmetic coding, generic template 0.
    out.extend_from_slice(&TEMPLATE_ZERO);
    number(&mut out, glyphs.len() as u32);
    number(&mut out, glyphs.len() as u32);
    let mut coder = Encoder::new();
    let mut dh = Integers::default();
    let mut dw = Integers::default();
    let mut export = Integers::default();
    let mut contexts = vec![0; 1 << 16];
    let mut height = 0;
    for class in glyphs.chunk_by(|a, b| a.h == b.h) {
        dh.write(&mut coder, Some((class[0].h - height) as i32));
        height = class[0].h;
        let mut width = 0;
        for g in class {
            dw.write(&mut coder, Some((g.w - width) as i32));
            width = g.w;
            encode_bitmap(&mut coder, &mut contexts, &g.bits, g.w, g.h, true);
        }
        dw.write(&mut coder, None);
    }
    export.write(&mut coder, Some(0));
    export.write(&mut coder, Some(glyphs.len() as i32));
    out.extend_from_slice(&coder.finish());
    out
}

fn arithmetic_text_region(scan: &Scan, shared: &[&Glyph], local: &[&Glyph]) -> Vec<u8> {
    use super::arithmetic::Encoder;
    let glyphs: Vec<_> = shared.iter().chain(local).copied().collect();
    let ids: BTreeMap<_, _> = glyphs
        .iter()
        .copied()
        .enumerate()
        .map(|(id, g)| (g, id))
        .collect();
    let mut places: Vec<_> = scan
        .marks
        .iter()
        .flat_map(|(glyph, places)| places.iter().map(|&(x, y)| (y, x, ids[glyph])))
        .collect();
    places.sort_unstable();
    let mut out = Vec::new();
    for value in [scan.w, scan.h, 0, 0] {
        number(&mut out, value);
    }
    out.extend_from_slice(&[0, 0, 0x10]); // OR, top-left, one-row strips, arithmetic.
    number(&mut out, places.len() as u32);
    let (mut dt, mut fs, mut ds) = (
        Integers::default(),
        Integers::default(),
        Integers::default(),
    );
    let id_bits = glyphs.len().next_power_of_two().ilog2();
    let mut id_contexts = vec![0; 1 << id_bits];
    let mut coder = Encoder::new();
    dt.write(&mut coder, Some(1));
    let (mut above, mut old_first) = (-1, 0);
    for strip in places.chunk_by(|a, b| a.0 == b.0) {
        let (row, first, _) = strip[0];
        dt.write(&mut coder, Some(row as i32 - above));
        above = row as i32;
        fs.write(&mut coder, Some(first as i32 - old_first));
        old_first = first as i32;
        let mut edge = old_first;
        for (i, &(_, x, id)) in strip.iter().enumerate() {
            if i != 0 {
                ds.write(&mut coder, Some(x as i32 - edge));
            }
            edge = (x + glyphs[id].w - 1) as i32;
            let mut prev = 1;
            for offset in (0..id_bits).rev() {
                let bit = id & (1 << offset) != 0;
                coder.encode(&mut id_contexts[prev], bit);
                prev = (prev << 1) | usize::from(bit);
            }
        }
        ds.write(&mut coder, None);
    }
    out.extend_from_slice(&coder.finish());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jbig2_decode::decode_jbig2_within;

    fn print(w: u32, h: u32, displacement: u32, extra: bool) -> Vec<u8> {
        let stride = (w as usize).div_ceil(8);
        let mut data = vec![255; stride * h as usize];
        let mut black =
            |x: u32, y: u32| data[y as usize * stride + x as usize / 8] &= !(128u8 >> (x % 8));
        for y in (2..h - 8).step_by(13) {
            for x in (2 + displacement..w - 6).step_by(9) {
                let l = (x / 9) % 2 == 0;
                for j in 0..7 {
                    for i in 0..5 {
                        if (l && (i == 0 || j == 6)) || (!l && (i == 2 || j == 3)) {
                            black(x + i, y + j);
                        }
                    }
                }
            }
        }
        if extra {
            for stripe in 0..6 {
                black(w - 2, h - 2 - stripe);
            }
        }
        data
    }

    fn check(coded: &[u8], globals: Option<&[u8]>, original: &[u8], w: u32, h: u32) {
        let max = original.len();
        let bits = decode_jbig2_within(coded, globals, w, h, max, &mut { u64::MAX }).unwrap();
        let stride = (w as usize).div_ceil(8);
        let selector = 0xffu8 << (8 - (w % 8).max(1));
        for (a, b) in bits.chunks_exact(stride).zip(original.chunks_exact(stride)) {
            assert_eq!(a[..stride - 1], b[..stride - 1]);
            if w.is_multiple_of(8) {
                assert_eq!(a[stride - 1], b[stride - 1]);
            } else {
                assert_eq!(a[stride - 1] & selector, b[stride - 1] & selector);
            }
        }
    }

    #[test]
    fn huffman_text_regions_decode_without_a_global_stream() {
        let (w, h) = (513, 102);
        let source = print(w, h, 1, true);
        let (samples, stride) = image(&source, w, h).unwrap();
        let scan = scan(samples, w, h, stride).unwrap();
        let symbols = scan.marks.keys().collect::<Vec<_>>();
        assert!(symbols.len() >= 2);
        let result = symbol_page(&scan, &[], &symbols).unwrap();
        check(&result, None, &source, w, h);
        let best = encode(&source, w, h).unwrap();
        assert!(
            best.len()
                < super::super::encode_jbig2_generic(&source, w, h)
                    .unwrap()
                    .len()
        );
        check(&best, None, &source, w, h);
    }

    #[test]
    fn global_and_local_symbols_decode_together() {
        let (w, h) = (129, 47);
        let left = print(w, h, 2, true);
        let right = print(w, h, 3, false);
        let result = encode_shared(&[(&left, w, h), (&right, w, h)])
            .unwrap()
            .unwrap();
        for (original, coded) in [&left, &right].into_iter().zip(&result.images) {
            check(
                coded.as_deref().unwrap(),
                Some(&result.globals),
                original,
                w,
                h,
            );
        }
    }
}
