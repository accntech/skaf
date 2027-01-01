use std::{collections::HashMap, sync::Arc};

use kurbo::{Affine, BezPath, Point, Rect, Shape, Vec2};

use crate::{
    Color, Font, TruncationReason,
    graphics::{Canvas, Face, Paint, PathBracket, Pen, radius_shape},
};

use super::{Record, append_poly, arc, bitmap::Pixels, region, wide};

#[derive(Clone)]
enum Resource {
    Bitmap(Arc<Pixels>),
    Brush(Paint),
    Pen(Arc<Pen>),
    Path(Arc<BezPath>),
    Region(Arc<Vec<Rect>>),
    Face(Arc<Face>),
    Unavailable,
}

#[derive(Clone)]
struct State {
    transform: Affine,
    page: f64,
    clip: Option<Arc<Vec<Rect>>>,
    paths: crate::Clips,
}

impl Default for State {
    fn default() -> Self {
        Self { transform: Affine::IDENTITY, page: 1., clip: None, paths: Vec::new() }
    }
}

#[derive(Default)]
enum PlaybackMode {
    #[default]
    BeforeHeader,
    Dual,
    Exclusive,
    /// GetDC temporarily lets ordinary GDI records run in an otherwise exclusive stream.
    ExclusiveGdi,
}

impl PlaybackMode {
    fn begin_record(&mut self) {
        if matches!(self, Self::ExclusiveGdi) {
            *self = Self::Exclusive;
        }
    }

    fn get_dc(&mut self) {
        if matches!(self, Self::Exclusive) {
            *self = Self::ExclusiveGdi;
        }
    }
}

struct ObjectFragment {
    identity: u16,
    bytes: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Session {
    objects: HashMap<u8, Resource>,
    saved: Vec<(u32, State)>,
    state: State,
    mode: PlaybackMode,
    dpi: f64,
    records: usize,
    clip_work: usize,
    object_bytes: usize,
    fragment: Option<ObjectFragment>,
}

impl Session {
    pub(super) fn exclusive(&self) -> bool {
        matches!(self.mode, PlaybackMode::Exclusive)
    }

    pub(super) fn read(&mut self, cv: &mut Canvas, data: &[u8]) {
        let mut pending = data;
        while !pending.is_empty() && !cv.picture.truncated() {
            let r = Record(pending);
            let Some((tag, flags, len, content)) =
                r.word(0).zip(r.word(2)).zip(r.unsigned(4)).zip(r.unsigned(8)).map(|(((a, b), c), d)| (a, b, c as usize, d as usize))
            else {
                cv.stop(TruncationReason::PrematureEof);
                return;
            };
            if len < 12 || len > pending.len() || content > len - 12 {
                cv.stop(TruncationReason::PrematureEof);
                return;
            }
            self.records += 1;
            if self.records > super::RECORD_LIMIT {
                cv.stop(TruncationReason::OpcodeLimitExceeded);
                return;
            }
            self.mode.begin_record();
            if self.apply(cv, tag, flags, Record(&pending[12..12 + content])).is_none() {
                cv.skip();
            }
            pending = &pending[len..];
        }
    }

    fn transform(&self) -> Affine {
        self.state.transform * Affine::scale(self.state.page)
    }

    fn apply(&mut self, cv: &mut Canvas, tag: u16, flags: u16, r: Record<'_>) -> Option<()> {
        let short = flags & 0x4000 != 0;
        let id = (flags & 255) as u8;
        let point_stride = if short { 4 } else { 8 };
        let rect_stride = point_stride * 2;
        match tag {
            0x4001 => {
                self.mode = if flags & 1 != 0 { PlaybackMode::Dual } else { PlaybackMode::Exclusive };
                self.dpi = f64::from(r.unsigned(8)?).clamp(1., 10_000.);
            }
            0x4004 => self.mode.get_dc(),
            0x4008 => self.object(cv, flags, r)?,
            0x4009 => {
                let bounds = cv.surface?;
                let mut dc = cv.dc.clone();
                dc.matrix = Affine::IDENTITY;
                dc.map_mode = 1;
                dc.origins = [Vec2::ZERO; 2];
                dc.brush = Paint::Color(color(r.unsigned(0)?));
                let old = std::mem::replace(&mut cv.dc, dc);
                cv.draw(bounds.to_path(0.1), true, false);
                cv.dc = old;
            }
            0x400a | 0x400b => {
                let fill = tag == 0x400a;
                let offset = if fill { 4 } else { 0 };
                let cnt = r.unsigned(offset)? as usize;
                if cnt > super::PATH_LIMIT || r.span(offset + 4, cnt.checked_mul(rect_stride)?).is_none() {
                    return None;
                }
                let (brush, pen) = if fill { (self.brush(flags, r.unsigned(0)?)?, None) } else { (Paint::None, Some(self.pen(id)?)) };
                for i in 0..cnt {
                    let rect = rect(r, offset + 4 + i * rect_stride, short)?;
                    self.paint(cv, rect.to_path(0.1), brush.clone(), pen.clone());
                    if cv.picture.truncated() {
                        break;
                    }
                }
            }
            0x400c | 0x400d | 0x4019 => {
                let polygon = tag == 0x400c;
                let offset = if polygon { 4 } else { 0 };
                let cnt = r.unsigned(offset)? as usize;
                if cnt > super::PATH_LIMIT || flags & 0x800 != 0 {
                    return None;
                }
                let coords = Record(r.span(offset + 4, cnt.checked_mul(point_stride)?)?);
                let pts = (0..cnt).map(|i| point(coords, i * point_stride, short)).collect::<Option<Vec<_>>>()?;
                let mut path = BezPath::new();
                append_poly(&mut path, pts.into_iter(), tag == 0x4019, None, polygon || flags & 0x2000 != 0);
                let (brush, pen) = if polygon { (self.brush(flags, r.unsigned(0)?)?, None) } else { (Paint::None, Some(self.pen(id)?)) };
                self.paint(cv, path, brush, pen);
            }
            0x400e | 0x400f => {
                let fill = tag == 0x400e;
                let shape = radius_shape(rect(r, if fill { 4 } else { 0 }, short)?);
                let (brush, pen) = if fill { (self.brush(flags, r.unsigned(0)?)?, None) } else { (Paint::None, Some(self.pen(id)?)) };
                self.paint(cv, shape, brush, pen);
            }
            0x4010..=0x4012 => {
                let fill = tag == 0x4010;
                let offset = if fill { 4 } else { 0 };
                let start = r.float(offset)?.to_radians();
                let end = start + r.float(offset + 4)?.to_radians();
                let bounds = rect(r, offset + 8, short)?;
                let center = bounds.center();
                let point = |a: f64| center + Vec2::new(a.cos() * bounds.width(), a.sin() * bounds.height()) * 0.5;
                let pen = if fill { None } else { Some(self.pen(id)?) };
                let brush = if fill { self.brush(flags, r.unsigned(0)?)? } else { Paint::None };
                let old = self.setup(cv, brush, pen);
                cv.dc.ccw = end < start;
                arc(cv, bounds, point(start), point(end), if tag == 0x4012 { 0 } else { 2 });
                cv.dc = old;
            }
            0x4014 | 0x4015 => {
                let Resource::Path(shape) = self.objects.get(&id)? else { return None };
                let (brush, pen) = if tag == 0x4014 {
                    (self.brush(flags, r.unsigned(0)?)?, None)
                } else {
                    (Paint::None, Some(self.pen(r.unsigned(0)?.try_into().ok()?)?))
                };
                self.paint(cv, shape.as_ref().clone(), brush, pen);
            }
            0x401a | 0x401b => {
                let Resource::Bitmap(bitmap) = self.objects.get(&id)? else {
                    cv.picture.record_loss(crate::DecodeLoss::Bitmap);
                    return Some(());
                };
                let unit = r.unsigned(4)?;
                let factor = self.unit(unit);
                let source = [r.float(8)?, r.float(12)?, r.float(16)?, r.float(20)?].map(|v| v * factor);
                let dst = if tag == 0x401a {
                    let rc = rect(r, 24, short)?;
                    Affine::new([rc.width(), 0., 0., rc.height(), rc.x0, rc.y0])
                } else {
                    if r.unsigned(24)? != 3 {
                        return None;
                    }
                    let tl = point(r, 28, short)?;
                    let tr = point(r, 28 + point_stride, short)?;
                    let bl = point(r, 28 + point_stride * 2, short)?;
                    let x = tr - tl;
                    let y = bl - tl;
                    Affine::new([x.x, x.y, y.x, y.y, tl.x, tl.y])
                };
                if !cv.decode_pixels((bitmap.width as usize).checked_mul(bitmap.height as usize)?) {
                    return Some(());
                }
                let mut data = Vec::new();
                data.try_reserve_exact(bitmap.data.len()).ok()?;
                data.extend_from_slice(&bitmap.data);
                let transform = cv.mapping() * self.transform() * dst;
                let previous = cv.dc.clone();
                self.apply_clip(cv);
                Pixels { width: bitmap.width, height: bitmap.height, data }.draw(cv, transform, source);
                cv.dc = previous;
            }
            0x401c => {
                let Resource::Face(face) = self.objects.get(&id)? else { return None };
                let brush = self.brush(flags, r.unsigned(0)?)?;
                let color = match brush {
                    Paint::Color(color) | Paint::Hatch(color, _) => color,
                    Paint::None | Paint::Bitmap(_) => return Some(()),
                };
                let len = (r.unsigned(8)? as usize).min(super::MAX_TEXT);
                let box_ = rect(r, 12, false)?;
                let text = wide(r.span(28, len * 2)?);
                let old = self.setup(cv, Paint::None, None);
                cv.dc.opaque = false;
                cv.dc.fg = color;
                cv.dc.face.clone_from(face);
                cv.dc.align = 0;
                cv.draw_text(box_.origin(), text, vec![], 4, Some(box_));
                cv.dc = old;
            }
            0x4025 => {
                if self.saved.len() >= 1024 {
                    return None;
                }
                self.saved.push((r.unsigned(0)?, self.state.clone()));
            }
            0x4026 | 0x4029 => {
                let index = r.unsigned(0)?;
                if let Some(at) = self.saved.iter().rposition(|(id, _)| *id == index) {
                    self.saved.truncate(at + 1);
                    self.state = self.saved.pop()?.1;
                }
            }
            0x402a => self.state.transform = r.affine(0)?,
            0x402b => self.state.transform = Affine::IDENTITY,
            0x402c..=0x402f => {
                let step = match tag {
                    0x402c => r.affine(0)?,
                    0x402d => Affine::translate((r.float(0)?, r.float(4)?)),
                    0x402e => Affine::scale_non_uniform(r.float(0)?, r.float(4)?),
                    _ => Affine::rotate(r.float(0)?.to_radians()),
                };
                self.state.transform = if flags & 0x2000 != 0 { self.state.transform * step } else { step * self.state.transform };
            }
            0x4030 => self.state.page = (r.float(0)? * self.unit(u32::from(id))).clamp(1e-6, 1e6),
            0x4031 => {
                self.state.clip = None;
                self.state.paths.clear();
            }
            0x4032 | 0x4034 => {
                let matrix = cv.mapping() * self.transform();
                let mode = u32::from((flags >> 8) & 15);
                let rectangle;
                let input = if tag == 0x4032 {
                    rectangle = [rect(r, 0, false)?];
                    &rectangle[..]
                } else {
                    let Resource::Region(areas) = self.objects.get(&id)? else {
                        return None;
                    };
                    areas.as_slice()
                };
                self.clip_work = self.clip_work.saturating_add(input.len() + 1);
                if self.clip_work > region::MAX_WORK {
                    cv.stop(TruncationReason::OpcodeLimitExceeded);
                    return None;
                }
                let values = region::mapped(input, matrix)?;
                if mode > 1 && !self.state.paths.is_empty() {
                    cv.picture.record_loss(crate::DecodeLoss::Clip);
                    return None;
                }
                let surface = cv.surface;
                let old = self.state.clip.as_deref().map_or(surface.as_slice(), Vec::as_slice);
                let mut available = region::MAX_WORK.saturating_sub(self.clip_work);
                let result = if mode == 0 || mode == 1 && self.state.clip.is_none() {
                    Some(values)
                } else {
                    region::combine(mode, old, &values, &mut available)
                };
                self.clip_work = region::MAX_WORK - available;
                let Some(result) = result else {
                    cv.stop(TruncationReason::OpcodeLimitExceeded);
                    return None;
                };
                self.state.clip = Some(Arc::new(result));
                if mode == 0 {
                    self.state.paths.clear();
                }
            }
            0x4033 => {
                let mode = (flags >> 8) & 15;
                if mode > 1 {
                    cv.picture.record_loss(crate::DecodeLoss::Clip);
                    return None;
                }
                let Resource::Path(path) = self.objects.get(&id)? else {
                    return None;
                };
                let len = path.elements().len();
                if self.clip_work.saturating_add(len) > region::MAX_WORK {
                    cv.stop(TruncationReason::OpcodeLimitExceeded);
                    return None;
                }
                self.clip_work += len;
                let projected = (cv.mapping() * self.transform()) * path.as_ref();
                let saved = std::mem::replace(&mut cv.path, PathBracket::Recording(projected));
                std::mem::swap(&mut cv.dc.paths, &mut self.state.paths);
                std::mem::swap(&mut cv.dc.clip, &mut self.state.clip);
                cv.choose_clip(if mode == 0 { 5 } else { 1 });
                std::mem::swap(&mut cv.dc.paths, &mut self.state.paths);
                std::mem::swap(&mut cv.dc.clip, &mut self.state.clip);
                cv.path = saved;
            }
            0x4035 => {
                let m = cv.mapping() * self.transform();
                let delta = m * Point::new(r.float(0)?, r.float(4)?) - m * Point::ORIGIN;
                if let Some(clip) = &mut self.state.clip {
                    for area in Arc::make_mut(clip) {
                        *area = *area + delta;
                    }
                }
                for path in &mut self.state.paths {
                    self.clip_work = self.clip_work.saturating_add(path.geometry().len());
                    if self.clip_work > region::MAX_WORK || !cv.reserve(path.geometry().len() * std::mem::size_of::<crate::Seg>()) {
                        cv.stop(TruncationReason::OpcodeLimitExceeded);
                        return None;
                    }
                    let (dx, dy) = (delta.x as f32, delta.y as f32);
                    for seg in &mut Arc::make_mut(path).shape {
                        use crate::Seg;
                        match seg {
                            Seg::Begin([x, y]) | Seg::Extend([x, y]) => {
                                *x += dx;
                                *y += dy;
                            }
                            Seg::Bezier([[x1, y1], [x2, y2], [x3, y3]]) => {
                                *x1 += dx;
                                *y1 += dy;
                                *x2 += dx;
                                *y2 += dy;
                                *x3 += dx;
                                *y3 += dy;
                            }
                            Seg::Seal => {}
                        }
                    }
                }
            }
            0x4002 | 0x4003 | 0x401d..=0x4024 => {}
            _ => return None,
        }
        Some(())
    }

    fn unit(&self, unit: u32) -> f64 {
        let dpi = self.dpi.max(1.);
        match unit {
            3 => dpi / 72.,
            4 => dpi,
            5 => dpi / 300.,
            6 => dpi / 25.4,
            _ => 1.,
        }
    }

    fn apply_clip(&self, cv: &mut Canvas) {
        if self.state.clip.is_some() {
            cv.dc.clip.clone_from(&self.state.clip);
        }
        cv.dc.paths.extend(self.state.paths.iter().cloned());
    }

    fn setup(&self, cv: &mut Canvas, brush: Paint, pen: Option<Arc<Pen>>) -> crate::graphics::Dc {
        let old = cv.dc.clone();
        cv.dc.matrix = old.matrix * self.transform();
        cv.dc.brush = brush;
        cv.dc.pen = pen;
        cv.dc.opaque = false;
        self.apply_clip(cv);
        old
    }

    fn paint(&self, cv: &mut Canvas, shape: BezPath, brush: Paint, pen: Option<Arc<Pen>>) {
        let fill = !matches!(brush, Paint::None);
        let stroke = pen.is_some();
        let old = self.setup(cv, brush, pen);
        cv.draw(shape, fill, stroke);
        cv.dc = old;
    }

    fn brush(&self, flags: u16, value: u32) -> Option<Paint> {
        if flags & 0x8000 != 0 {
            return Some(Paint::Color(color(value)));
        }
        match self.objects.get(&u8::try_from(value).ok()?)? {
            Resource::Brush(brush) => Some(brush.clone()),
            _ => None,
        }
    }

    fn pen(&self, id: u8) -> Option<Arc<Pen>> {
        match self.objects.get(&id)? {
            Resource::Pen(pen) => Some(Arc::clone(pen)),
            _ => None,
        }
    }

    fn object(&mut self, cv: &mut Canvas, flags: u16, r: Record<'_>) -> Option<()> {
        let identity = flags & 0x7fff;
        if flags & 0x8000 != 0 {
            let total = r.unsigned(0)? as usize;
            if total > 64 * 1024 * 1024 {
                return None;
            }
            let data = r.0.get(4..)?;
            if self.fragment.as_ref().is_none_or(|fragment| fragment.identity != identity) {
                self.fragment = Some(ObjectFragment { identity, bytes: Vec::new() });
            }
            let buf = &mut self.fragment.as_mut()?.bytes;
            if buf.len().checked_add(data.len())? > total {
                self.fragment = None;
                return None;
            }
            buf.try_reserve(data.len()).ok()?;
            buf.extend(data);
            return Some(());
        }
        let pending = self.fragment.take().filter(|fragment| fragment.identity == identity);
        let mut buffer;
        let r = if let Some(ObjectFragment { bytes, .. }) = pending {
            buffer = bytes;
            if buffer.len().saturating_add(r.0.len()) > 64 * 1024 * 1024 {
                return None;
            }
            buffer.try_reserve(r.0.len()).ok()?;
            buffer.extend_from_slice(r.0);
            Record(&buffer)
        } else {
            r
        };
        let id = flags as u8;
        let value = match (flags >> 8) & 127 {
            1 => Resource::Brush(match r.unsigned(4)? {
                0 => Paint::Color(color(r.unsigned(8)?)),
                1 => Paint::Hatch(color(r.unsigned(12)?), r.unsigned(8)?),
                _ => return None,
            }),
            2 => {
                // The mandatory pen data is followed by fields selected in PenDataFlags.
                // Width and the solid brush cover uncomplicated outline pens.
                if r.unsigned(8)? != 0 {
                    return None;
                }
                let width = r.float(16)? * self.unit(r.unsigned(12)?);
                if r.unsigned(24)? != 0 {
                    return None;
                }
                Resource::Pen(Arc::new(Pen::new(0, width, color(r.unsigned(28)?), true, &[])?))
            }
            3 => Resource::Path(Arc::new(read_path(r)?)),
            4 => {
                let mut work = region::MAX_WORK.saturating_sub(self.clip_work);
                let result = region::decode(r, cv.surface, &mut work);
                self.clip_work = region::MAX_WORK - work;
                Resource::Region(Arc::new(result?))
            }
            5 => {
                let data = if r.unsigned(4)? != 1 {
                    None
                } else if r.unsigned(24)? == 1 {
                    Pixels::compressed(cv, r.0.get(28..)?)
                } else {
                    Pixels::unpacked(cv, r)
                };
                data.map_or(Resource::Unavailable, |pixels| Resource::Bitmap(Arc::new(pixels)))
            }
            6 => {
                let size = r.float(4)? * self.unit(r.unsigned(8)?);
                let style = r.unsigned(12)?;
                let count = (r.unsigned(20)? as usize).min(256);
                let font = Font::logfont(
                    wide(r.span(24, count * 2)?),
                    [-(size as f32), 0.],
                    if style & 1 != 0 { 700 } else { 400 },
                    [(style & 2) as u8, (style & 4) as u8, (style & 8) as u8, 0],
                );
                Resource::Face(Arc::new(Face { font, angle: 0. }))
            }
            _ => return None,
        };
        // The object table reuses IDs. Account for the replacement, including
        // transitions to unsupported objects, before enforcing its memory cap.
        fn cost(value: &Resource) -> usize {
            match value {
                Resource::Bitmap(image) => image.data.len(),
                Resource::Path(path) => std::mem::size_of_val(path.elements()),
                Resource::Region(rects) => std::mem::size_of_val(rects.as_slice()),
                _ => 0,
            }
        }
        self.object_bytes = self.object_bytes.saturating_sub(self.objects.get(&id).map_or(0, cost));
        let next = self.object_bytes.saturating_add(cost(&value));
        if next > 160 * 1024 * 1024 {
            self.objects.insert(id, Resource::Unavailable);
            return None;
        }
        self.object_bytes = next;
        self.objects.insert(id, value);
        Some(())
    }
}

fn color(argb: u32) -> Color {
    let [b, g, r, a] = argb.to_le_bytes();
    [r, g, b, a]
}

fn point(data: Record<'_>, at: usize, short: bool) -> Option<Point> {
    if short { data.point(at, true) } else { Some(Point::new(data.float(at)?, data.float(at + 4)?)) }
}

pub(super) fn rect(data: Record<'_>, at: usize, short: bool) -> Option<Rect> {
    let p = point(data, at, short)?;
    let size = point(data, at + if short { 4 } else { 8 }, short)?;
    Some(Rect::from_points(p, p + size.to_vec2()))
}

fn read_path(r: Record<'_>) -> Option<BezPath> {
    let n = r.unsigned(4)? as usize;
    let flags = r.word(8)?;
    if n > super::PATH_LIMIT || flags & (0x800 | 0x1000) != 0 {
        return None;
    }
    let short = flags & 0x4000 != 0;
    let stride = if short { 4 } else { 8 };
    let tags = r.span(12 + n.checked_mul(stride)?, n)?;
    let mut path = BezPath::new();
    let mut index = 0;
    while index < n {
        let p = point(r, 12 + index * stride, short)?;
        let kind = tags[index];
        match kind & 7 {
            0 => path.move_to(p),
            1 if index > 0 => path.line_to(p),
            3 if index > 0 && index + 2 < n => {
                let b = point(r, 12 + (index + 1) * stride, short)?;
                let c = point(r, 12 + (index + 2) * stride, short)?;
                path.curve_to(p, b, c);
                index += 2;
            }
            _ => return None,
        }
        if tags[index] & 128 != 0 {
            path.close_path();
        }
        index += 1;
    }
    Some(path)
}
