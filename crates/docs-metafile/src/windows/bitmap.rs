use kurbo::{Affine, Rect};

use super::{Record, raster_fill};
use crate::graphics::Canvas;

const BITMAP_BUDGET: u64 = 240 * 1024 * 1024;

pub(super) struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Pixels {
    fn cost(width: u32, height: u32) -> Option<usize> {
        if width > crate::MAX_BITMAP_SIDE || height > crate::MAX_BITMAP_SIDE {
            return None;
        }
        let n = (width as usize).checked_mul(height as usize)?;
        (n != 0 && n <= 40_000_000).then_some(n)
    }

    pub(super) fn compressed(cv: &mut Canvas, data: &[u8]) -> Option<Self> {
        let probe = skaf_docs_geom::picture::probe(data).ok()?;
        let (width, height) = skaf_docs_geom::picture::dimensions(data)?;
        let pixels = Self::cost(width, height)?;
        if !cv.decode_pixels(pixels) {
            return None;
        }
        let image = probe.decode(BITMAP_BUDGET).ok()?.into_rgba8();
        let (width, height) = image.dimensions();
        Some(Self { width, height, data: image.into_raw() })
    }

    pub(super) fn unpacked(cv: &mut Canvas, r: Record<'_>) -> Option<Self> {
        let width = r.unsigned(8)?;
        let height = r.unsigned(12)?;
        let stride = r.signed(16)?;
        let format = r.unsigned(20)?;
        let data = r.0.get(28..)?;
        let dot = if format == 0x0002_1808 {
            3
        } else if matches!(format, 0x0002_2009 | 0x0026_200a | 0x000e_200b) {
            4
        } else {
            return None;
        };
        let pixels = Self::cost(width, height)?;
        let stride_bytes = stride.unsigned_abs() as usize;
        let width_bytes = (width as usize).checked_mul(dot)?;
        if stride_bytes < width_bytes || stride_bytes.checked_mul(height as usize)? > data.len() || !cv.decode_pixels(pixels) {
            return None;
        }
        let mut output = Vec::new();
        output.try_reserve_exact(pixels * 4).ok()?;
        for y in 0..height as usize {
            let scan = if stride >= 0 { y } else { height as usize - 1 - y };
            for bgra in data.get(scan * stride_bytes..scan * stride_bytes + width_bytes)?.chunks_exact(dot) {
                let [r, g, b] = [bgra[2], bgra[1], bgra[0]];
                let alpha = if matches!(format, 0x0026_200a | 0x000e_200b) { bgra[3] } else { 255 };
                output.extend(if format == 0x000e_200b { straight([r, g, b, alpha]) } else { [r, g, b, alpha] });
            }
        }
        Some(Self { width, height, data: output })
    }

    pub(super) fn draw(self, cv: &mut Canvas, transform: Affine, [x, y, w, h]: [f64; 4]) {
        if ![x, y, w, h].into_iter().all(f64::is_finite) {
            return;
        }
        if w <= 0. || h <= 0. {
            cv.draw_bitmap(transform, self.width, self.height, self.data);
            return;
        }
        let x0 = x.floor().max(0.).min(f64::from(self.width)) as usize;
        let y0 = y.floor().max(0.).min(f64::from(self.height)) as usize;
        let x1 = (x + w).ceil().max(0.).min(f64::from(self.width)) as usize;
        let y1 = (y + h).ceil().max(0.).min(f64::from(self.height)) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if x0 == 0
            && y0 == 0
            && x1 == self.width as usize
            && y1 == self.height as usize
            && x == 0.
            && y == 0.
            && w == f64::from(self.width)
            && h == f64::from(self.height)
        {
            cv.draw_bitmap(transform, self.width, self.height, self.data);
            return;
        }
        let (crop_w, crop_h) = (x1 - x0, y1 - y0);
        let mut cropped = Vec::new();
        if cropped.try_reserve_exact(crop_w * crop_h * 4).is_err() {
            return;
        }
        for row in y0..y1 {
            let start = (row * self.width as usize + x0) * 4;
            cropped.extend_from_slice(&self.data[start..start + crop_w * 4]);
        }
        let fit = Affine::new([crop_w as f64 / w, 0., 0., crop_h as f64 / h, (x0 as f64 - x) / w, (y0 as f64 - y) / h]);
        cv.draw_bitmap(transform * fit, crop_w as u32, crop_h as u32, cropped);
    }
}

fn straight([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a == 0 {
        return [0; 4];
    }
    let component = |value| (u16::from(value) * 255 / u16::from(a)).min(255) as u8;
    [component(r), component(g), component(b), a]
}

fn raster(cv: &mut Canvas, header: Record<'_>, bytes: &[u8], alpha: Option<(u8, bool)>) -> Option<Pixels> {
    let length = header.unsigned(0)? as usize;
    let compression = if length >= 40 { header.unsigned(16)? } else { 0 };
    if matches!(compression, 4 | 5) {
        return Pixels::compressed(cv, bytes);
    }
    let (width, height, signed, bpp, palette_entry) = if length == 12 {
        let height = u32::from(header.word(6)?);
        (u32::from(header.word(4)?), height, height as i32, header.word(10)?, 3)
    } else if length >= 40 {
        let height = header.signed(8)?;
        (u32::try_from(header.signed(4)?).ok()?, height.unsigned_abs(), height, header.word(14)?, 4)
    } else {
        return None;
    };
    let pixels = Pixels::cost(width, height)?;
    if !cv.decode_pixels(pixels) {
        return None;
    }
    if !matches!(compression, 0 | 3 | 6) {
        let mut combined = Vec::new();
        combined.try_reserve_exact(header.0.len().checked_add(bytes.len())?).ok()?;
        combined.extend_from_slice(header.0);
        combined.extend_from_slice(bytes);
        let probe = skaf_docs_geom::picture::probe_dib(combined).ok()?;
        let image = probe.decode(BITMAP_BUDGET).ok()?.into_rgba8();
        return Some(Pixels { width: image.width(), height: image.height(), data: image.into_raw() });
    }
    if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let pitch = (width as usize).checked_mul(usize::from(bpp))?.div_ceil(32) * 4;
    if bytes.len() < pitch.checked_mul(height as usize)? {
        return None;
    }
    let use_masks = matches!(compression, 3 | 6);
    let masks = if use_masks {
        [header.unsigned(40)?, header.unsigned(44)?, header.unsigned(48)?, if compression == 6 || length >= 56 { header.unsigned(52)? } else { 0 }]
    } else if bpp == 16 {
        [0x7c00, 0x3e0, 0x1f, 0]
    } else {
        [0xff0000, 0xff00, 0xff, 0]
    };
    let palette_at = length + if length == 40 && use_masks { if compression == 6 { 16 } else { 12 } } else { 0 };
    let colors = if bpp <= 8 {
        let full = 1usize << bpp;
        let count = if length == 12 { full } else { (header.unsigned(32).unwrap_or(0) as usize).min(full) };
        let available = header.0.len().saturating_sub(palette_at) / palette_entry;
        if count == 0 { full.min(available) } else { count.min(available) }
    } else {
        0
    };
    let palette: Vec<_> = (0..colors)
        .filter_map(|i| {
            let [b, g, r] = header.array(palette_at + i * palette_entry)?;
            Some([r, g, b, 255])
        })
        .collect();
    let component = |value: u32, field: u32| -> u8 {
        if field == 0 {
            return 255;
        }
        let shift = field.trailing_zeros();
        (u64::from((value & field) >> shift) * 255 / u64::from(field >> shift)) as u8
    };
    let mut output = Vec::new();
    output.try_reserve_exact(pixels * 4).ok()?;
    for y in 0..height as usize {
        let scan = if signed < 0 { y } else { height as usize - 1 - y };
        let row = Record(bytes.get(scan * pitch..(scan + 1) * pitch)?);
        for x in 0..width as usize {
            let mut color = match bpp {
                1 => *palette.get(((row.byte(x / 8)? >> (7 - x % 8)) & 1) as usize)?,
                4 => *palette.get(((row.byte(x / 2)? >> (if x % 2 == 0 { 4 } else { 0 })) & 15) as usize)?,
                8 => *palette.get(row.byte(x)? as usize)?,
                24 => {
                    let [b, g, r] = row.array(x * 3)?;
                    [r, g, b, 255]
                }
                16 | 32 => {
                    let sample = if bpp == 16 { row.word(x * 2)?.into() } else { row.unsigned(x * 4)? };
                    let mut color = masks.map(|mask| component(sample, mask));
                    if bpp == 32 && alpha.is_some_and(|(_, per_pixel)| per_pixel) {
                        color[3] = (sample >> 24) as u8;
                        color = straight(color);
                    }
                    color
                }
                _ => return None,
            };
            if let Some((constant, _)) = alpha {
                color[3] = (u16::from(color[3]) * u16::from(constant) / 255) as u8;
            }
            output.extend(color);
        }
    }
    Some(Pixels { width, height, data: output })
}

fn uses_source(rop: u32) -> bool {
    let op = (rop >> 16) & 0xff;
    op & 0x33 != (op & 0xcc) >> 2
}

fn blit(cv: &mut Canvas, dib: Option<Pixels>, dest: [f64; 4], source: [f64; 4], rop: u32) {
    let Some(mut bitmap) = dib else {
        cv.picture.record_loss(crate::DecodeLoss::Bitmap);
        return;
    };
    if rop != 0x00cc_0020 {
        if matches!(rop, 0x0088_00c6 | 0x00ee_0086 | 0x0066_0046) {
            for rgba in bitmap.data.as_chunks_mut::<4>().0 {
                let transparent = if rop == 0x0088_00c6 { rgba[..3].iter().all(|c| *c == 255) } else { rgba[..3] == [0, 0, 0] };
                if transparent {
                    rgba[3] = 0;
                }
            }
        } else {
            cv.picture.record_loss(crate::DecodeLoss::RasterOperation);
        }
    }
    let [x, y, w, h] = dest;
    if w.abs() > 0. && h.abs() > 0. {
        let place = cv.mapping() * Affine::new([w, 0., 0., h, x, y]);
        bitmap.draw(cv, place, source);
    }
}

fn fill(cv: &mut Canvas, rop: u32, [x, y, w, h]: [f64; 4]) {
    raster_fill(cv, rop, Rect::new(x.min(x + w), y.min(y + h), x.max(x + w), y.max(y + h)));
}

pub(super) fn emf(cv: &mut Canvas, r: Record<'_>, tag: u32) -> Option<()> {
    let (dest, source, at, rop, alpha) = match tag {
        80 | 81 => {
            let (w, h) = (r.number(40)?, r.number(44)?);
            let (dw, dh) = if tag == 81 { (r.number(72)?, r.number(76)?) } else { (w, h) };
            let src_y = r.number(36)? - if tag == 80 { f64::from(r.unsigned(68)?) } else { 0. };
            let rop = if tag == 81 { r.unsigned(68)? } else { 0x00cc_0020 };
            ([r.number(24)?, r.number(28)?, dw, dh], [r.number(32)?, src_y, w, h], 48, rop, None)
        }
        _ => {
            let (w, h) = (r.number(32)?, r.number(36)?);
            let (sw, sh) = if tag == 76 { (w, h) } else { (r.number(100)?, r.number(104)?) };
            let rop = if tag == 114 { 0x00cc_0020 } else { r.unsigned(40)? };
            let alpha = if tag == 114 { Some((r.byte(42)?, r.byte(43)? & 1 != 0)) } else { None };
            ([r.number(24)?, r.number(28)?, w, h], [r.number(44)?, r.number(48)?, sw, sh], 84, rop, alpha)
        }
    };
    if !uses_source(rop) {
        fill(cv, rop, dest);
        return Some(());
    }
    let head = r.span(r.unsigned(at)? as usize, r.unsigned(at + 4)? as usize);
    let data = r.span(r.unsigned(at + 8)? as usize, r.unsigned(at + 12)? as usize);
    let image = head.zip(data).and_then(|(head, data)| raster(cv, Record(head), data, alpha));
    blit(cv, image, dest, source, rop);
    Some(())
}

pub(super) fn wmf(cv: &mut Canvas, r: Record<'_>, tag: u16) -> Option<()> {
    let rop = r.unsigned(6)?;
    let (mut at, src, has_bitmap) = match tag {
        0x0940 => (14, None, r.0.len() / 2 > 12),
        0x0b41 => (18, Some([r.short(16)?, r.short(14)?, r.short(12)?, r.short(10)?]), r.0.len() / 2 > 14),
        _ => (20, Some([r.short(18)?, r.short(16)?, r.short(14)?, r.short(12)?]), true),
    };
    if !has_bitmap {
        at += 2;
    }
    let dest = [r.short(at + 6)?, r.short(at + 4)?, r.short(at + 2)?, r.short(at)?];
    if !has_bitmap || !uses_source(rop) {
        fill(cv, rop, dest);
        return Some(());
    }
    let src = if let Some(coords) = src { coords } else { [r.short(12)?, r.short(10)?, dest[2], dest[3]] };
    let data = Record(r.0.get(at + 8..)?);
    let length = data.unsigned(0)? as usize;
    let (bpp, n, external, bytes_color) = if length == 12 {
        (data.word(10)?, 0, 0, 3)
    } else if length >= 40 {
        let compression = data.unsigned(16)?;
        (
            data.word(14)?,
            data.unsigned(32)? as usize,
            if length == 40 && compression == 3 {
                12
            } else if length == 40 && compression == 6 {
                16
            } else {
                0
            },
            4,
        )
    } else {
        return None;
    };
    let colors = if bpp <= 8 && n == 0 { 1usize << bpp } else { n.min(256) };
    let pixels = length.checked_add(external)?.checked_add(colors * bytes_color)?;
    let image = if let Some(head) = data.span(0, pixels) { raster(cv, Record(head), data.0.get(pixels..)?, None) } else { None };
    blit(cv, image, dest, src, rop);
    Some(())
}

fn pattern(cv: &mut Canvas, image: Pixels) -> Option<crate::graphics::Paint> {
    if image.width > 256 || image.height > 256 || !cv.reserve(image.data.len()) {
        return None;
    }
    let origin = cv.dc.tile_origin;
    let tile = crate::Tile::pattern(image.width, image.height, image.data, [cv.brush_pixel as f32; 2], [origin.x as f32, origin.y as f32])?;
    Some(crate::graphics::Paint::Bitmap(std::sync::Arc::new(tile)))
}

pub(super) fn emf_pattern(cv: &mut Canvas, r: Record<'_>, mono: bool) -> Option<crate::graphics::Paint> {
    let header = r.span(r.unsigned(16)? as usize, r.unsigned(20)? as usize)?;
    let data = r.span(r.unsigned(24)? as usize, r.unsigned(28)? as usize)?;
    let mut bitmap = raster(cv, Record(header), data, None)?;
    if mono {
        for pixel in bitmap.data.as_chunks_mut::<4>().0 {
            *pixel = if pixel[0] >= 128 { cv.dc.bg } else { cv.dc.fg };
        }
    }
    pattern(cv, bitmap)
}

pub(super) fn wmf_pattern(cv: &mut Canvas, record: Record<'_>) -> Option<crate::graphics::Paint> {
    let r = Record(record.0.get(10..)?);
    let len = r.unsigned(0)? as usize;
    let pixel_start = if len >= 40 {
        let bpp = r.word(14)?;
        let palette = r.unsigned(32)? as usize;
        let colors = if palette == 0 && bpp <= 8 { 1usize << bpp } else { palette.min(256) };
        let masks = if len == 40 {
            match r.unsigned(16)? {
                3 => 12,
                6 => 16,
                _ => 0,
            }
        } else {
            0
        };
        len.checked_add(masks)?.checked_add(colors * 4)?
    } else if len == 12 {
        let bpp = r.word(10)?;
        len + if bpp <= 8 { 3 * (1usize << bpp) } else { 0 }
    } else {
        return None;
    };
    let header = Record(r.span(0, pixel_start)?);
    let bitmap = raster(cv, header, r.0.get(pixel_start..)?, None)?;
    pattern(cv, bitmap)
}
