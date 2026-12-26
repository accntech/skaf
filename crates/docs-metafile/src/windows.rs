use std::sync::Arc;

use kurbo::{Affine, Arc as CurveArc, BezPath, Point, Rect, RoundedRect, Shape, Vec2};

use crate::{
    Error, Font, Picture, SYMBOL_CHARSET, TruncationReason,
    graphics::{BLACK, Canvas, Face, Object, PATH_LIMIT, Paint, Pen, WHITE, finish, radius_shape, shape_precision},
};

mod bitmap;
mod plus;
mod region;

const PLACEABLE_MAGIC: u32 = 0x9ac6_cdd7;
const RECORD_LIMIT: usize = 1_000_000;
const MAX_OBJECTS: usize = 4096;
const MAX_TEXT: usize = 16_384;

#[derive(Clone, Copy)]
struct Record<'a>(&'a [u8]);

impl<'a> Record<'a> {
    fn span(self, start: usize, length: usize) -> Option<&'a [u8]> {
        self.0.get(start..start.checked_add(length)?)
    }

    fn array<const N: usize>(self, start: usize) -> Option<[u8; N]> {
        self.span(start, N)?.try_into().ok()
    }

    fn byte(self, start: usize) -> Option<u8> {
        self.0.get(start).copied()
    }
    fn word(self, start: usize) -> Option<u16> {
        self.array(start).map(u16::from_le_bytes)
    }
    fn short(self, start: usize) -> Option<f64> {
        self.array(start).map(i16::from_le_bytes).map(f64::from)
    }
    fn unsigned(self, start: usize) -> Option<u32> {
        self.array(start).map(u32::from_le_bytes)
    }
    fn signed(self, start: usize) -> Option<i32> {
        self.array(start).map(i32::from_le_bytes)
    }
    fn number(self, start: usize) -> Option<f64> {
        self.signed(start).map(f64::from)
    }
    fn float(self, start: usize) -> Option<f64> {
        self.array(start).map(f32::from_le_bytes).map(f64::from).filter(|value| value.is_finite())
    }

    fn point(self, start: usize, small: bool) -> Option<Point> {
        if small {
            Some(Point::new(self.short(start)?, self.short(start + 2)?))
        } else {
            Some(Point::new(self.number(start)?, self.number(start + 4)?))
        }
    }

    fn yx(self, start: usize) -> Option<Point> {
        Some(Point::new(self.short(start + 2)?, self.short(start)?))
    }

    fn bounds(self, start: usize) -> Option<Rect> {
        Some(Rect::from_points(self.point(start, false)?, self.point(start + 8, false)?))
    }

    fn reversed_rect(self, start: usize) -> Option<Rect> {
        Some(Rect::from_points(self.yx(start)?, self.yx(start + 4)?))
    }

    fn color(self, start: usize) -> Option<[u8; 4]> {
        let [r, g, b, _] = self.array::<4>(start)?;
        Some([r, g, b, 255])
    }

    fn affine(self, start: usize) -> Option<Affine> {
        Some(Affine::new([
            self.float(start)?,
            self.float(start + 4)?,
            self.float(start + 8)?,
            self.float(start + 12)?,
            self.float(start + 16)?,
            self.float(start + 20)?,
        ]))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Emf,
    Wmf,
}

pub fn sniff(input: &[u8]) -> Option<Kind> {
    let record = Record(input);
    if record.unsigned(0) == Some(1) && record.unsigned(40) == Some(0x464d_4520) {
        Some(Kind::Emf)
    } else if record.unsigned(0) == Some(PLACEABLE_MAGIC)
        || (matches!(record.word(0), Some(1 | 2)) && record.word(2) == Some(9) && matches!(record.word(4), Some(0x100 | 0x300)))
    {
        Some(Kind::Wmf)
    } else {
        None
    }
}

pub fn is_metafile(input: &[u8]) -> bool {
    sniff(input).is_some()
}

pub fn parse(input: &[u8]) -> Result<Picture, Error> {
    match sniff(input) {
        Some(Kind::Emf) => emf(Record(input)),
        Some(Kind::Wmf) => wmf(Record(input)),
        None => Err(Error::NotMetafile),
    }
}

pub fn size(input: &[u8]) -> Result<(f32, f32), Error> {
    let record = Record(input);
    if sniff(input) == Some(Kind::Emf)
        && let Some((_, record_start, Some((_, dimensions)))) = emf_header(record)
        && let Some((kind, _)) = next_emf(&mut Record(&input[record_start..]))
        && kind != 14
    {
        return Ok((dimensions[0] as f32, dimensions[1] as f32));
    }
    parse(input).map(|picture| (picture.extent[0], picture.extent[1]))
}

struct Session {
    canvas: Canvas,
    slots: Vec<Option<Object>>,
    plus: plus::Session,
    viewport_set: bool,
}

impl Session {
    fn new(canvas: Canvas) -> Self {
        Self { canvas, slots: Vec::new(), plus: plus::Session::default(), viewport_set: false }
    }

    fn put(&mut self, id: usize, value: Object) {
        if id >= MAX_OBJECTS {
            self.canvas.skip();
            return;
        }
        if self.slots.len() <= id {
            self.slots.resize_with(id + 1, || None);
        }
        self.slots[id] = Some(value);
    }

    fn allocate(&mut self, value: Object) {
        let slot = self.slots.iter().position(Option::is_none).unwrap_or(self.slots.len());
        self.put(slot, value);
    }

    fn select(&mut self, id: u32, stock_mask: u32) {
        if id & stock_mask != 0 {
            if !self.canvas.dc.stock(id & !stock_mask) {
                self.canvas.skip();
            }
        } else if let Some(Some(obj)) = self.slots.get(id as usize) {
            self.canvas.dc.select(obj);
        }
    }

    fn delete(&mut self, id: u32) {
        if let Some(slot) = self.slots.get_mut(id as usize) {
            *slot = None;
        }
    }
}

type Frame = (Rect, [f64; 2]);

fn emf_header(input: Record<'_>) -> Option<([f64; 2], usize, Option<Frame>)> {
    let start = (input.unsigned(4)? as usize).max(88);
    input.span(0, start)?;
    let px = input.point(72, false)?;
    let mm = input.point(80, false)?;
    let known_device = [px.x, px.y, mm.x, mm.y].into_iter().all(|n| n > 0.);
    let density = if known_device { [px.x / mm.x, px.y / mm.y] } else { [96. / 25.4; 2] };
    let bounds = input.bounds(8)?;
    let mm_rect = input.bounds(24)?;
    let frame = if known_device && mm_rect.height() > 0. && mm_rect.width() > 0. {
        let shape = Affine::scale_non_uniform(density[0] / 100., density[1] / 100.).transform_rect_bbox(mm_rect);
        Some((shape, [mm_rect.width() * 72. / 2540., mm_rect.height() * 72. / 2540.]))
    } else if bounds.width() > 0. && bounds.height() > 0. {
        Some((bounds, [bounds.width(), bounds.height()]))
    } else {
        None
    };
    Some((density, start, frame))
}

fn next_emf<'a>(remaining: &mut Record<'a>) -> Option<(u32, Record<'a>)> {
    let size = remaining.unsigned(4)? as usize;
    if size < 8 || !size.is_multiple_of(4) {
        return None;
    }
    let tag = remaining.unsigned(0)?;
    let data = remaining.span(0, size)?;
    remaining.0 = remaining.0.get(size..)?;
    Some((tag, Record(data)))
}

fn emf(input: Record<'_>) -> Result<Picture, Error> {
    let (density, start, frame) = emf_header(input).ok_or(Error::BadHeader)?;
    let mut canvas = Canvas::new(density);
    canvas.surface = frame.map(|(r, _)| r);
    let mut state = Session::new(canvas);
    let mut remaining = Record(&input.0[start..]);
    let mut seen = 0;
    loop {
        let Some((tag, record)) = next_emf(&mut remaining) else {
            state.canvas.stop(TruncationReason::PrematureEof);
            break;
        };
        if tag == 14 {
            break;
        }
        if seen >= RECORD_LIMIT {
            state.canvas.stop(TruncationReason::OpcodeLimitExceeded);
            break;
        }
        seen += 1;
        if tag == 70 {
            let data = record.unsigned(8).and_then(|len| record.span(12, len as usize));
            if let Some(data) = data.filter(|data| data.starts_with(b"EMF+")) {
                state.plus.read(&mut state.canvas, &data[4..]);
            }
        } else if !state.plus.exclusive() && emf_record(&mut state, tag, record).is_none() {
            state.canvas.skip();
        }
        if state.canvas.picture.truncated() {
            break;
        }
    }
    if seen == 0 {
        return Err(Error::NoRecords);
    }
    Ok(finish(state.canvas.picture, frame))
}

fn emf_record(s: &mut Session, tag: u32, r: Record<'_>) -> Option<()> {
    let cv = &mut s.canvas;
    match tag {
        2..=6 | 85..=89 => emf_poly(cv, r, tag)?,
        7 | 8 | 90 | 91 => emf_poly_group(cv, r, tag)?,
        9 | 11 => cv.dc.extents[usize::from(tag == 11)] = r.point(8, false)?.to_vec2(),
        10 | 12 => cv.dc.origins[usize::from(tag == 12)] = r.point(8, false)?.to_vec2(),
        13 => cv.dc.tile_origin = r.point(8, false)?.to_vec2(),
        15 => dot(cv, r.point(8, false)?, r.color(16)?),
        17 => cv.dc.map_mode = r.unsigned(8)?,
        18 => cv.dc.opaque = r.unsigned(8)? == 2,
        19 => cv.dc.even_odd = r.unsigned(8)? == 1,
        20 => cv.dc.pen_op = r.unsigned(8)?,
        22 => cv.dc.align = r.unsigned(8)?,
        24 => cv.dc.fg = r.color(8)?,
        25 => cv.dc.bg = r.color(8)?,
        26 => cv.shift_clip(r.point(8, false)?.to_vec2()),
        27 => move_to(cv, r.point(8, false)?),
        28 => {
            cv.dc.clip = None;
            cv.dc.paths.clear();
        }
        29 | 30 => cv.intersect(r.bounds(8)?, tag == 29),
        31 | 32 => {
            let idx = usize::from(tag == 31);
            let scale = [r.number(8)? / r.number(12)?, r.number(16)? / r.number(20)?];
            if scale.iter().all(|v| v.is_finite() && *v != 0.) {
                let extents = &mut cv.dc.extents[idx];
                *extents = Vec2::new(extents.x * scale[0], extents.y * scale[1]);
            }
        }
        33 => cv.save(),
        34 => cv.restore(r.signed(8)?),
        35 => cv.dc.matrix = r.affine(8)?,
        36 => {
            let new = r.affine(8)?;
            cv.dc.matrix = match r.unsigned(32)? {
                1 => Affine::IDENTITY,
                2 => new * cv.dc.matrix,
                3 => cv.dc.matrix * new,
                4 => new,
                _ => return None,
            };
        }
        37 => s.select(r.unsigned(8)?, 0x8000_0000),
        38 => {
            let pen = Pen::new(r.unsigned(12)?, r.number(16)?, r.color(24)?, false, &[]);
            s.put(r.unsigned(8)? as usize, Object::Pen(pen.map(Arc::new)));
        }
        39 => {
            let brush = Paint::brush(r.unsigned(12)?, r.color(16)?, r.unsigned(20)?);
            if brush.is_none() {
                cv.skip();
            }
            s.put(r.unsigned(8)? as usize, Object::Brush(brush.unwrap_or(Paint::None)));
        }
        40 => s.delete(r.unsigned(8)?),
        42 => cv.draw(radius_shape(r.bounds(8)?), true, true),
        43 => cv.draw(r.bounds(8)?.to_path(0.1), true, true),
        44 => rounded(cv, r.bounds(8)?, r.point(24, false)?),
        45..=47 | 55 => arc(
            cv,
            r.bounds(8)?,
            r.point(24, false)?,
            r.point(32, false)?,
            match tag {
                46 => 1,
                47 => 2,
                55 => 3,
                _ => 0,
            },
        ),
        48..=52 => {}
        54 => line_to(cv, r.point(8, false)?),
        57 => cv.dc.ccw = r.unsigned(8)? == 1,
        58 => cv.dc.miter_limit = r.unsigned(8)? as f32,
        59 => cv.path = Some((BezPath::new(), true)),
        60 => {
            if let Some((_, recording)) = &mut cv.path {
                *recording = false;
            }
        }
        61 => {
            if let Some((path, _)) = &mut cv.path
                && !path.elements().is_empty()
            {
                path.close_path();
            }
        }
        62..=64 => {
            if let Some((path, _)) = cv.path.take() {
                cv.paint(path, tag != 64, tag != 62);
            }
        }
        67 => cv.choose_clip(r.unsigned(8)?),
        68 => cv.path = None,
        75 => emf_clip_region(cv, r)?,
        76 | 77 | 80 | 81 | 114 => bitmap::emf(cv, r, tag)?,
        82 => {
            let face = face(r, 12, false)?;
            s.put(r.unsigned(8)? as usize, Object::Font(Arc::new(face)));
        }
        83 | 84 => emf_text(cv, r, 36, tag == 84)?,
        93 | 94 => {
            let brush = bitmap::emf_pattern(cv, r, tag == 93);
            if brush.is_none() {
                cv.picture.record_loss(crate::DecodeLoss::Bitmap);
            }
            s.put(r.unsigned(8)? as usize, Object::Brush(brush.unwrap_or(Paint::None)));
        }
        95 => {
            let style = r.unsigned(28)?;
            let count = (r.unsigned(48)? as usize).min(64);
            let pattern: Vec<_> = (0..count).map(|i| r.unsigned(52 + i * 4).map(|n| n as f32)).collect::<Option<_>>()?;
            let pen = Pen::new(style, r.number(32)?, r.color(40)?, style & 0x10000 != 0, &pattern);
            s.put(r.unsigned(8)? as usize, Object::Pen(pen.map(Arc::new)));
        }
        96 | 97 => {
            let count = r.unsigned(36)? as usize;
            if count > 4096 {
                return None;
            }
            for index in 0..count {
                emf_text(cv, r, 40 + index * 40, tag == 97)?;
            }
        }
        108 => small_text(cv, r)?,
        1 | 16 | 21 | 23 | 41 | 69 | 98..=104 | 109..=113 | 119..=122 => {}
        _ => return None,
    }
    Some(())
}

fn move_to(cv: &mut Canvas, point: Point) {
    cv.dc.cursor = point;
    let device = cv.mapping() * point;
    if let Some((path, true)) = &mut cv.path {
        path.move_to(device);
    }
}

fn line_to(cv: &mut Canvas, point: Point) {
    let previous = std::mem::replace(&mut cv.dc.cursor, point);
    let transform = cv.mapping();
    if let Some((path, true)) = &mut cv.path {
        if path.elements().len() >= PATH_LIMIT {
            cv.stop(TruncationReason::OpcodeLimitExceeded);
            return;
        }
        if path.elements().is_empty() {
            path.move_to(transform * previous);
        }
        path.line_to(transform * point);
    } else {
        let mut line = BezPath::new();
        line.move_to(previous);
        line.line_to(point);
        cv.draw(line, false, true);
    }
}

fn dot(cv: &mut Canvas, p: Point, value: [u8; 4]) {
    let previous = std::mem::replace(&mut cv.dc.brush, Paint::Color(value));
    cv.draw(Rect::from_origin_size(p, (1., 1.)).to_path(0.1), true, false);
    cv.dc.brush = previous;
}

fn rounded(cv: &mut Canvas, bounds: Rect, radius: Point) {
    let rx = radius.x.abs().min(bounds.width());
    let ry = radius.y.abs().min(bounds.height());
    if rx < 1e-6 || ry < 1e-6 {
        cv.draw(bounds.to_path(0.1), true, true);
    } else {
        let stretch = Affine::scale_non_uniform(1., ry / rx);
        let round = RoundedRect::from_rect(stretch.inverse().transform_rect_bbox(bounds), rx * 0.5);
        cv.draw(stretch * round.to_path(shape_precision(bounds)), true, true);
    }
}

fn arc(cv: &mut Canvas, rect: Rect, start: Point, end: Point, kind: u32) {
    let center = rect.center();
    let radii = Vec2::new(rect.width() * 0.5, rect.height() * 0.5);
    if radii.x == 0. || radii.y == 0. {
        return;
    }
    let angle = |p: Point| ((p.y - center.y) / radii.y).atan2((p.x - center.x) / radii.x);
    let start = angle(start);
    let end = angle(end);
    let turn = std::f64::consts::TAU;
    let sweep = if cv.dc.ccw { -((start - end).rem_euclid(turn)) } else { (end - start).rem_euclid(turn) };
    let sweep = if sweep.abs() < 1e-8 && cv.dc.ccw {
        -turn
    } else if sweep.abs() < 1e-8 {
        turn
    } else {
        sweep
    };
    let curve = CurveArc::new(center, radii, start, sweep, 0.);
    let mut path = BezPath::new();
    let start_point = center + Vec2::new(start.cos() * radii.x, start.sin() * radii.y);
    match kind {
        2 => {
            path.move_to(center);
            path.line_to(start_point);
        }
        3 => {
            path.move_to(cv.dc.cursor);
            path.line_to(start_point);
            cv.dc.cursor = center + Vec2::new(end.cos() * radii.x, end.sin() * radii.y);
        }
        _ => path.move_to(start_point),
    }
    curve.to_cubic_beziers(shape_precision(rect), |a, b, end| path.curve_to(a, b, end));
    if matches!(kind, 1 | 2) {
        path.close_path();
    }
    cv.draw(path, matches!(kind, 1 | 2), true);
}

fn append_poly(path: &mut BezPath, points: impl Iterator<Item = Point>, bezier: bool, start: Option<Point>, close: bool) {
    let mut points = points;
    let Some(first) = start.or_else(|| points.next()) else {
        return;
    };
    path.move_to(first);
    if bezier {
        while let (Some(a), Some(b), Some(end)) = (points.next(), points.next(), points.next()) {
            path.curve_to(a, b, end);
        }
    } else {
        for point in points {
            path.line_to(point);
        }
    }
    if close {
        path.close_path();
    }
}

fn emf_poly(cv: &mut Canvas, r: Record<'_>, tag: u32) -> Option<()> {
    let small = tag >= 85;
    let variant = if small { tag - 83 } else { tag };
    let stride = if small { 4 } else { 8 };
    let count = r.unsigned(24)? as usize;
    if count > PATH_LIMIT {
        return None;
    }
    let count_bytes = count.checked_mul(stride)?;
    let data = Record(r.span(28, count_bytes)?);
    let to = matches!(variant, 5 | 6);
    let mut path = BezPath::new();
    append_poly(
        &mut path,
        (0..count).filter_map(|i| data.point(i * stride, small)),
        matches!(variant, 2 | 5),
        to.then_some(cv.dc.cursor),
        variant == 3,
    );
    if to && count > 0 {
        cv.dc.cursor = data.point((count - 1) * stride, small)?;
    }
    cv.draw(path, variant == 3, true);
    Some(())
}

fn emf_poly_group(cv: &mut Canvas, r: Record<'_>, tag: u32) -> Option<()> {
    let groups = r.unsigned(24)? as usize;
    let total = r.unsigned(28)? as usize;
    let small = tag >= 90;
    let closed = matches!(tag, 8 | 91);
    let stride = if small { 4 } else { 8 };
    if groups > PATH_LIMIT || total > PATH_LIMIT {
        return None;
    }
    let table = Record(r.span(32, groups.checked_mul(4)?)?);
    let points = Record(r.span(32 + groups * 4, total.checked_mul(stride)?)?);
    let mut cursor: usize = 0;
    let mut path = BezPath::new();
    for index in 0..groups {
        let end = cursor.checked_add(table.unsigned(index * 4)? as usize)?;
        if end > total {
            return None;
        }
        append_poly(&mut path, (cursor..end).filter_map(|i| points.point(i * stride, small)), false, None, closed);
        cursor = end;
    }
    cv.draw(path, closed, true);
    Some(())
}

fn emf_clip_region(cv: &mut Canvas, r: Record<'_>) -> Option<()> {
    let length = r.unsigned(8)? as usize;
    let mode = r.unsigned(12)?;
    if length == 0 {
        cv.dc.clip = None;
        cv.dc.paths.clear();
        return Some(());
    }
    if !matches!(mode, 1 | 5) {
        cv.picture.record_loss(crate::DecodeLoss::Clip);
        return Some(());
    }
    let region = Record(r.span(16, length)?);
    let count = region.unsigned(8)? as usize;
    if count > 512 {
        return None;
    }
    let transform = cv.mapping();
    let mut areas = (0..count).map(|i| region.bounds(32 + i * 16).map(|r| transform.transform_rect_bbox(r))).collect::<Option<Vec<_>>>()?;
    if mode == 1
        && let Some(previous) = &cv.dc.clip
    {
        let mut result = Vec::new();
        for first in previous.iter() {
            for second in &areas {
                let rect = first.intersect(*second);
                if rect.area() > 0. {
                    if result.len() >= 512 {
                        return None;
                    }
                    result.push(rect);
                }
            }
        }
        areas = result;
    } else if mode == 5 {
        cv.dc.paths.clear();
    }
    cv.dc.clip = Some(Arc::new(areas));
    Some(())
}

fn face(record: Record<'_>, at: usize, m16: bool) -> Option<Face> {
    let stride = if m16 { 2 } else { 4 };
    let num = |at| if m16 { record.short(at) } else { record.number(at) };
    let flags = at + 5 * stride;
    let family = if m16 {
        let name = record.0.get(flags + 8..)?;
        narrow(&name[..name.len().min(32)], 0)
    } else {
        wide(record.span(flags + 8, 64)?)
    };
    let mut family = family;
    if let Some(end) = family.find('\0') {
        family.truncate(end);
    }
    let dimensions = [num(at)? as f32, num(at + stride)? as f32];
    let weight = num(at + 4 * stride)?.clamp(0., f64::from(u16::MAX)) as u16;
    let emphasis = record.span(flags, 4)?.try_into().ok()?;
    let font = Font::logfont(family, dimensions, weight, emphasis);
    let angle = num(at + 2 * stride)? * std::f64::consts::PI / 1800.;
    Some(Face { font, angle })
}

fn wide(data: &[u8]) -> String {
    char::decode_utf16(data.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes)).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

fn narrow(data: &[u8], charset: u8) -> String {
    use encoding_rs::*;
    if charset == SYMBOL_CHARSET {
        return data.iter().map(|code| char::from_u32(0xf000 + u32::from(*code)).unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    }
    let enc = match charset {
        77 => MACINTOSH,
        128 => SHIFT_JIS,
        129 => EUC_KR,
        134 => GBK,
        136 => BIG5,
        161 => WINDOWS_1253,
        162 => WINDOWS_1254,
        163 => WINDOWS_1258,
        177 => WINDOWS_1255,
        178 => WINDOWS_1256,
        186 => WINDOWS_1257,
        204 => WINDOWS_1251,
        222 => WINDOWS_874,
        238 => WINDOWS_1250,
        _ => WINDOWS_1252,
    };
    enc.decode_without_bom_handling(data).0.into_owned()
}

fn text_charset(font: &Font) -> u8 {
    if font.charset == 1 && (font.family.eq_ignore_ascii_case("Symbol") || font.family.eq_ignore_ascii_case("Symbol (PCL6)")) {
        SYMBOL_CHARSET
    } else {
        font.charset
    }
}

fn collapse_advances<I>(units: I, advances: &[f32]) -> Vec<f32>
where
    I: IntoIterator<Item = usize>,
{
    if advances.is_empty() {
        return vec![];
    }
    let mut input = advances.iter();
    units.into_iter().map(|width| input.by_ref().take(width).copied().sum()).collect()
}

fn multibyte(bytes: &[u8], charset: u8, advances: &[f32]) -> (String, Vec<f32>) {
    if advances.is_empty() || !matches!(charset, 128 | 129 | 130 | 134 | 136) {
        return (narrow(bytes, charset), advances.to_vec());
    }
    let mut widths = Vec::new();
    let mut output = String::new();
    let mut offset = 0;
    while let Some(&byte) = bytes.get(offset) {
        let candidate = if byte >= 0x80 {
            bytes.get(offset..offset + 2).and_then(|pair| {
                let decoded = narrow(pair, charset);
                let mut chars = decoded.chars();
                let first = chars.next()?;
                (chars.next().is_none() && first != char::REPLACEMENT_CHARACTER).then_some(first)
            })
        } else {
            None
        };
        let width = if let Some(ch) = candidate {
            output.push(ch);
            2
        } else {
            output.push_str(&narrow(&[byte], charset));
            1
        };
        offset += width;
        widths.push(width);
    }
    (output, collapse_advances(widths, advances))
}

fn emf_text(cv: &mut Canvas, r: Record<'_>, start: usize, is_wide: bool) -> Option<()> {
    let origin = r.point(start, false)?;
    let count = (r.unsigned(start + 8)? as usize).min(MAX_TEXT);
    let offset = r.unsigned(start + 12)? as usize;
    let opts = r.unsigned(start + 16)?;
    let rect = (opts & 6 != 0).then(|| r.bounds(start + 20)).flatten();
    let dx_start = r.unsigned(start + 36).unwrap_or(0) as usize;
    let data = r.span(offset, count * if is_wide { 2 } else { 1 })?;
    if opts & 16 != 0 {
        cv.skip();
        return Some(());
    }
    let stride = if opts & 0x2000 != 0 { 8 } else { 4 };
    let dx = if dx_start > 0 && r.span(dx_start, count * stride).is_some() {
        (0..count).filter_map(|i| r.signed(dx_start + i * stride).map(|v| v as f32)).collect()
    } else {
        vec![]
    };
    let (text, dx) = if is_wide {
        let text = wide(data);
        let dx = collapse_advances(text.chars().map(char::len_utf16), &dx);
        (text, dx)
    } else {
        multibyte(data, text_charset(&cv.dc.face.font), &dx)
    };
    cv.draw_text(origin, text, dx, opts, rect);
    Some(())
}

fn small_text(cv: &mut Canvas, r: Record<'_>) -> Option<()> {
    let origin = r.point(8, false)?;
    let count = (r.unsigned(16)? as usize).min(MAX_TEXT);
    let opts = r.unsigned(20)?;
    let rect = if opts & 0x100 == 0 { r.bounds(36) } else { None };
    let at = if rect.is_some() { 52 } else { 36 };
    let text = if opts & 0x200 != 0 { narrow(r.span(at, count)?, text_charset(&cv.dc.face.font)) } else { wide(r.span(at, count * 2)?) };
    cv.draw_text(origin, text, vec![], opts, rect);
    Some(())
}

fn wmf(input: Record<'_>) -> Result<Picture, Error> {
    let placeable = input.unsigned(0) == Some(PLACEABLE_MAGIC);
    let base = if placeable { 22 } else { 0 };
    let words = input.word(base + 2).ok_or(Error::BadHeader)? as usize;
    if words < 9 {
        return Err(Error::BadHeader);
    }
    let offset = base + 2 * words;
    let mut remaining = Record(input.0.get(offset..).ok_or(Error::BadHeader)?);
    let physical = if placeable {
        let (Some(tl), Some(br), Some(inch)) = (input.point(6, true), input.point(10, true), input.word(14)) else {
            return Err(Error::BadHeader);
        };
        let rect = Rect::from_points(tl, br);
        let inch = if inch == 0 { 1440. } else { f64::from(inch) };
        (rect.area() > 0.).then(|| (rect, [rect.width() * 72. / inch, rect.height() * 72. / inch]))
    } else {
        None
    };
    let mut canvas = Canvas::new([96. / 25.4; 2]);
    let mut target = None;
    if let Some((r, [width, height])) = physical {
        canvas.dc.origins[0] = r.origin().to_vec2();
        canvas.dc.extents = [Vec2::new(r.width(), r.height()), Vec2::new(width, height)];
        canvas.dc.map_mode = 8;
        canvas.brush_pixel = 0.75;
        target = Some((Rect::new(0., 0., width, height), [width, height]));
        canvas.surface = target.map(|(r, _)| r);
    }
    let mut state = Session::new(canvas);
    let mut embedded = EnhancedCopy::default();
    let mut seen = 0;
    loop {
        let entry = remaining.unsigned(0).and_then(|length| (length as usize).checked_mul(2)).filter(|&n| n >= 6).and_then(|n| remaining.span(0, n));
        let Some(entry) = entry else {
            state.canvas.stop(TruncationReason::PrematureEof);
            break;
        };
        let record = Record(entry);
        let tag = record.word(4).ok_or(Error::BadHeader)?;
        if tag == 0 {
            break;
        }
        if seen >= RECORD_LIMIT {
            state.canvas.stop(TruncationReason::OpcodeLimitExceeded);
            break;
        }
        seen += 1;
        remaining.0 = remaining.0.get(entry.len()..).ok_or(Error::BadHeader)?;
        if tag == 0x0626 && record.word(6) == Some(15) && record.unsigned(10) == Some(0x4346_4d57) {
            if !embedded.add(record) {
                state.canvas.skip();
            }
        } else if wmf_record(&mut state, tag, record).is_none() {
            state.canvas.skip();
        }
        if tag == 0x020c && target.is_none() && !state.viewport_set {
            let view = state.canvas.dc.extents[0];
            let (width, height) = (view.x.abs(), view.y.abs());
            if width > 0. && height > 0. {
                state.canvas.dc.extents[1] = Vec2::new(width, height);
                target = Some((Rect::new(0., 0., width, height), [width, height]));
                state.canvas.surface = target.map(|(r, _)| r);
            }
        }
        if state.canvas.picture.truncated() {
            break;
        }
    }
    if seen == 0 {
        return Err(Error::NoRecords);
    }
    if state.canvas.picture.items.is_empty()
        && embedded.complete()
        && sniff(&embedded.bytes) == Some(Kind::Emf)
        && let Ok(mut picture) = emf(Record(&embedded.bytes))
    {
        picture.outcome.omitted(crate::DecodeLoss::Unsupported, state.canvas.picture.outcome.losses(crate::DecodeLoss::Unsupported));
        return Ok(picture);
    }
    let frame = match (physical, target, state.viewport_set) {
        (Some((bounds, size)), _, true) => Some((state.canvas.mapping().transform_rect_bbox(bounds), size)),
        (_, Some(frame), _) => Some(frame),
        _ if state.viewport_set => {
            let view = state.canvas.dc.extents[1];
            let (w, h) = (view.x.abs(), view.y.abs());
            (w > 0. && h > 0.).then_some((Rect::from_origin_size(state.canvas.dc.origins[1].to_point(), (w, h)), [w, h]))
        }
        _ => None,
    };
    Ok(finish(state.canvas.picture, frame))
}

#[derive(Default)]
struct EnhancedCopy {
    bytes: Vec<u8>,
    expected: Option<(usize, u32)>,
    count: u32,
    failed: bool,
}

impl EnhancedCopy {
    fn complete(&self) -> bool {
        !self.failed && self.expected == Some((self.bytes.len(), self.count))
    }

    fn add(&mut self, record: Record<'_>) -> bool {
        if self.failed {
            return false;
        }
        if self.complete() {
            return true;
        }
        let ok = self.append(record).is_some();
        if !ok {
            self.bytes.clear();
            self.failed = true;
        }
        ok
    }

    fn append(&mut self, record: Record<'_>) -> Option<()> {
        if record.unsigned(14)? != 1 || record.unsigned(18)? != 0x10000 || record.unsigned(24)? != 0 {
            return None;
        }
        let count = record.unsigned(28)?;
        let sent = record.unsigned(32)? as usize;
        let left = record.unsigned(36)? as usize;
        let total = record.unsigned(40)? as usize;
        if count == 0 || sent == 0 || total > 64 * 1024 * 1024 || sent + 34 > record.word(8)? as usize {
            return None;
        }
        let expected = self.expected.get_or_insert((total, count));
        if *expected != (total, count) || self.count >= count || self.bytes.len().checked_add(sent)?.checked_add(left)? != total {
            return None;
        }
        self.bytes.try_reserve(sent).ok()?;
        self.bytes.extend_from_slice(record.span(44, sent)?);
        self.count += 1;
        Some(())
    }
}

fn wmf_record(s: &mut Session, tag: u16, r: Record<'_>) -> Option<()> {
    let cv = &mut s.canvas;
    match tag {
        0x001e => cv.save(),
        0x0102 => cv.dc.opaque = r.word(6)? == 2,
        0x0103 => cv.dc.map_mode = u32::from(r.word(6)?),
        0x0104 => cv.dc.pen_op = u32::from(r.word(6)?),
        0x0106 => cv.dc.even_odd = r.word(6)? == 1,
        0x0127 => cv.restore(r.short(6)? as i32),
        0x012d => s.select(r.word(6)?.into(), 0x8000),
        0x012e => cv.dc.align = u32::from(r.word(6)?),
        0x01f0 => s.delete(r.word(6)?.into()),
        0x0201 => cv.dc.bg = r.color(6)?,
        0x0209 => cv.dc.fg = r.color(6)?,
        0x020b | 0x020d => cv.dc.origins[usize::from(tag == 0x020d)] = r.yx(6)?.to_vec2(),
        0x020c | 0x020e => {
            let viewport = tag == 0x020e;
            cv.dc.extents[usize::from(viewport)] = r.yx(6)?.to_vec2();
            s.viewport_set |= viewport;
        }
        0x020f | 0x0211 => cv.dc.origins[usize::from(tag == 0x0211)] += r.yx(6)?.to_vec2(),
        0x0213 => line_to(cv, r.yx(6)?),
        0x0214 => move_to(cv, r.yx(6)?),
        0x0220 => cv.shift_clip(r.yx(6)?.to_vec2()),
        0x02fa => {
            let pen = Pen::new(r.word(6)?.into(), r.short(8)?, r.color(12)?, false, &[]);
            s.allocate(Object::Pen(pen.map(Arc::new)));
        }
        0x02fb => s.allocate(Object::Font(Arc::new(face(r, 6, true)?))),
        0x02fc => {
            let value = Paint::brush(r.word(6)?.into(), r.color(8)?, r.word(12)?.into());
            if value.is_none() {
                cv.skip();
            }
            s.allocate(Object::Brush(value.unwrap_or(Paint::None)));
        }
        0x0142 => {
            let brush = bitmap::wmf_pattern(cv, r);
            if brush.is_none() {
                cv.picture.record_loss(crate::DecodeLoss::Bitmap);
            }
            s.allocate(Object::Brush(brush.unwrap_or(Paint::None)));
        }
        0x00f7 | 0x01f9 | 0x06ff => s.allocate(Object::Ignore),
        0x0324 | 0x0325 => {
            let count = r.word(6)? as usize;
            let points = Record(r.span(8, count * 4)?);
            let mut path = BezPath::new();
            let close = tag == 0x0324;
            append_poly(&mut path, (0..count).filter_map(|i| points.point(i * 4, true)), false, None, close);
            cv.draw(path, close, true);
        }
        0x0410 | 0x0412 => {
            let (sx, sy) = (r.short(12)? / r.short(10)?, r.short(8)? / r.short(6)?);
            if [sx, sy].into_iter().all(|n| n.is_finite() && n != 0.) {
                let prev = &mut cv.dc.extents[usize::from(tag == 0x0412)];
                *prev = Vec2::new(prev.x * sx, prev.y * sy);
            }
        }
        0x0415 | 0x0416 => cv.intersect(r.reversed_rect(6)?, tag == 0x0415),
        0x0418 => cv.draw(radius_shape(r.reversed_rect(6)?), true, true),
        0x041b => cv.draw(r.reversed_rect(6)?.to_path(0.1), true, true),
        0x041f => dot(cv, r.yx(10)?, r.color(6)?),
        0x0521 | 0x0a32 => wmf_text(cv, r, tag == 0x0a32)?,
        0x0538 => {
            let groups = r.word(6)? as usize;
            let table = Record(r.span(8, groups.checked_mul(2)?)?);
            let points = Record(r.0.get(8 + groups * 2..)?);
            let mut path = BezPath::new();
            let mut start: usize = 0;
            for index in 0..groups {
                let end = start.checked_add(table.word(index * 2)? as usize)?;
                if end > PATH_LIMIT || end.checked_mul(4)? > points.0.len() {
                    return None;
                }
                append_poly(&mut path, (start..end).filter_map(|i| points.point(i * 4, true)), false, None, true);
                start = end;
            }
            cv.draw(path, true, true);
        }
        0x061c => rounded(cv, r.reversed_rect(10)?, r.yx(6)?),
        0x061d => {
            let point = r.yx(14)?;
            let extent = r.yx(10)?;
            raster_fill(cv, r.unsigned(6)?, Rect::from_points(point, point + extent.to_vec2()));
        }
        0x0817 | 0x081a | 0x0830 => {
            let kind = match tag {
                0x081a => 2,
                0x0830 => 1,
                _ => 0,
            };
            arc(cv, r.reversed_rect(14)?, r.yx(10)?, r.yx(6)?, kind);
        }
        0x0940 | 0x0b41 | 0x0f43 => bitmap::wmf(cv, r, tag)?,
        0x0105 | 0x0107 | 0x0108 | 0x020a | 0x0231 | 0x0234 | 0x0035 | 0x0037 | 0x0139 | 0x0436 | 0x0149 | 0x0626 => {}
        _ => return None,
    }
    Some(())
}

fn wmf_text(cv: &mut Canvas, r: Record<'_>, extended: bool) -> Option<()> {
    if extended {
        let n = r.word(10)? as usize;
        let opts = u32::from(r.word(12)?);
        let has_rect = opts & 6 != 0;
        let start = if has_rect { 22 } else { 14 };
        let rect = if has_rect { Some(Rect::from_points(r.point(14, true)?, r.point(18, true)?)) } else { None };
        let data = r.span(start, n)?;
        let advances = start + n.next_multiple_of(2);
        let mut dx = Vec::new();
        if n <= MAX_TEXT && r.span(advances, n * 2).is_some() {
            dx.extend((0..n).filter_map(|i| r.short(advances + 2 * i).map(|advance| advance as f32)));
        }
        if opts & 16 != 0 {
            cv.skip();
            return Some(());
        }
        let (text, dx) = multibyte(&data[..n.min(MAX_TEXT)], text_charset(&cv.dc.face.font), &dx);
        cv.draw_text(r.yx(6)?, text, dx, opts, rect);
    } else {
        let count = r.word(6)? as usize;
        let bytes = r.span(8, count)?;
        let origin = r.yx(8 + count.next_multiple_of(2))?;
        cv.draw_text(origin, narrow(&bytes[..count.min(MAX_TEXT)], text_charset(&cv.dc.face.font)), vec![], 0, None);
    }
    Some(())
}

fn raster_fill(cv: &mut Canvas, code: u32, rect: Rect) {
    let paint = match code {
        0x00f0_0021 => cv.dc.brush.clone(),
        0x0000_0042 => Paint::Color(BLACK),
        0x00ff_0062 => Paint::Color(WHITE),
        _ => {
            cv.picture.record_loss(crate::DecodeLoss::RasterOperation);
            return;
        }
    };
    let previous = std::mem::replace(&mut cv.dc.brush, paint);
    cv.draw(rect.to_path(0.1), true, false);
    cv.dc.brush = previous;
}
