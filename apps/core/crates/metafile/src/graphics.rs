use std::{collections::HashMap, sync::Arc};

use kurbo::{Affine, BezPath, Ellipse, Point, Rect, Shape, Vec2};

use crate::{Cap, ClipPath, Clips, Color, Font, HAlign, Item, Join, LineStyle, Picture, Region, Seg, Text, TruncationReason, VAlign, bez_path};

pub(crate) const BLACK: Color = [0, 0, 0, 255];
pub(crate) const WHITE: Color = [255; 4];
const BYTES_LIMIT: usize = 256 * 1024 * 1024;
pub(crate) const ITEMS_LIMIT: usize = 200_000;
pub(crate) const PATH_LIMIT: usize = 500_000;

#[derive(Clone)]
pub(crate) enum Paint {
    None,
    Color(Color),
    Hatch(Color, u32),
    Bitmap(Arc<crate::Tile>),
}

impl Paint {
    pub(crate) fn brush(kind: u32, color: Color, hatch: u32) -> Option<Self> {
        Some(match kind {
            0 => Self::Color(color),
            1 => Self::None,
            2 if hatch < 6 => Self::Hatch(color, hatch),
            _ => return None,
        })
    }
}

#[derive(Clone)]
pub(crate) struct Pen {
    pub(crate) color: Color,
    width: f64,
    cosmetic: bool,
    line: LineStyle,
}

impl Pen {
    pub(crate) fn new(style: u32, width: f64, color: Color, geometric: bool, custom: &[f32]) -> Option<Self> {
        let dash = match style & 15 {
            0 | 6 | 8 => vec![],
            1 => vec![3., 1.],
            2 => vec![1., 1.],
            3 => vec![3., 1., 1., 1.],
            4 => vec![3., 1., 1., 1., 1., 1.],
            7 => custom.to_vec(),
            _ => return None,
        };
        let line = LineStyle { cap: Cap::decode(style), corner: crate::Corner::new(Join::decode(style), 10.), dash };
        Some(Self { color, width: width.abs(), cosmetic: !geometric && width.abs() <= 1., line })
    }
}

#[derive(Clone, Default)]
pub(crate) struct Face {
    pub(crate) font: Font,
    pub(crate) angle: f64,
}

#[derive(Clone)]
pub(crate) enum Object {
    Pen(Option<Arc<Pen>>),
    Brush(Paint),
    Font(Arc<Face>),
    Ignore,
}

#[derive(Clone)]
pub(crate) struct Dc {
    pub(crate) map_mode: u32,
    pub(crate) extents: [Vec2; 2],
    pub(crate) origins: [Vec2; 2],
    pub(crate) matrix: Affine,
    pub(crate) cursor: Point,
    pub(crate) pen: Option<Arc<Pen>>,
    pub(crate) brush: Paint,
    pub(crate) face: Arc<Face>,
    pub(crate) fg: Color,
    pub(crate) bg: Color,
    pub(crate) opaque: bool,
    pub(crate) align: u32,
    pub(crate) even_odd: bool,
    pub(crate) clip: Option<Arc<Vec<Rect>>>,
    pub(crate) paths: Clips,
    pub(crate) tile_origin: Vec2,
    pub(crate) miter_limit: f32,
    pub(crate) ccw: bool,
    pub(crate) pen_op: u32,
}

impl Default for Dc {
    fn default() -> Self {
        Self {
            map_mode: 1,
            extents: [Vec2::new(1., 1.); 2],
            origins: [Vec2::ZERO; 2],
            matrix: Affine::IDENTITY,
            cursor: Point::ORIGIN,
            pen: Pen::new(0, 0., BLACK, false, &[]).map(Arc::new),
            brush: Paint::Color(WHITE),
            face: Arc::new(Face::default()),
            fg: BLACK,
            bg: WHITE,
            opaque: true,
            align: 0,
            even_odd: true,
            clip: None,
            paths: Vec::new(),
            tile_origin: Vec2::ZERO,
            miter_limit: 10.,
            ccw: true,
            pen_op: 13,
        }
    }
}

impl Dc {
    pub(crate) fn mapping(&self, pixels_mm: [f64; 2]) -> Affine {
        let [base, viewport] = self.extents;
        let units = match self.map_mode {
            2 => Some(0.1),
            3 => Some(0.01),
            4 => Some(0.254),
            5 => Some(0.0254),
            6 => Some(25.4 / 1440.),
            _ => None,
        };
        let (mut x, mut y) = if let Some(mm) = units {
            (pixels_mm[0] * mm, -pixels_mm[1] * mm)
        } else if self.map_mode >= 7 {
            (viewport.x / base.x, viewport.y / base.y)
        } else {
            (1., 1.)
        };
        if self.map_mode == 7 {
            let k = x.abs().min(y.abs());
            x = k.copysign(x);
            y = k.copysign(y);
        }
        Affine::translate(self.origins[1]) * Affine::scale_non_uniform(x, y) * Affine::translate(-self.origins[0]) * self.matrix
    }

    pub(crate) fn select(&mut self, object: &Object) {
        match object {
            Object::Pen(pen) => self.pen.clone_from(pen),
            Object::Brush(brush) => self.brush.clone_from(brush),
            Object::Font(face) => self.face = Arc::clone(face),
            Object::Ignore => {}
        }
    }

    pub(crate) fn stock(&mut self, ident: u32) -> bool {
        let gray = |level| Paint::Color([level, level, level, 255]);
        match ident {
            0..=4 => self.brush = gray([255, 192, 128, 64, 0][ident as usize]),
            5 => self.brush = Paint::None,
            6 | 7 => self.pen = Pen::new(0, 0., if ident == 6 { WHITE } else { BLACK }, false, &[]).map(Arc::new),
            8 => self.pen = None,
            10..=14 | 16 | 17 => {
                let fixed = matches!(ident, 10 | 11 | 16);
                self.face = Arc::new(Face {
                    font: Font { family: if fixed { "Courier New".into() } else { "Arial".into() }, metrics: [16., 0.], ..Font::default() },
                    angle: 0.,
                });
            }
            15 => {}
            _ => return false,
        }
        true
    }
}

type TileKey = (Color, Option<Color>, u32, [u32; 2]);

#[derive(Default)]
pub(crate) enum PathBracket {
    #[default]
    Absent,
    Recording(BezPath),
    Ready(BezPath),
}

impl PathBracket {
    pub(crate) fn end(&mut self) {
        if let Self::Recording(path) = self {
            *self = Self::Ready(std::mem::take(path));
        }
    }

    pub(crate) fn path(&mut self) -> Option<&mut BezPath> {
        match self {
            Self::Absent => None,
            Self::Recording(path) | Self::Ready(path) => Some(path),
        }
    }

    pub(crate) fn take(&mut self) -> Option<BezPath> {
        match std::mem::take(self) {
            Self::Absent => None,
            Self::Recording(path) | Self::Ready(path) => Some(path),
        }
    }
}

pub(crate) struct Canvas {
    pub(crate) dc: Dc,
    pub(crate) picture: Picture,
    pub(crate) path: PathBracket,
    pub(crate) px_mm: [f64; 2],
    pub(crate) surface: Option<Rect>,
    pub(crate) brush_pixel: f64,
    tiles: HashMap<TileKey, Arc<crate::Tile>>,
    stack: Vec<Dc>,
    retained: usize,
    decoded_pixels: usize,
}

impl Canvas {
    pub(crate) fn new(px_mm: [f64; 2]) -> Self {
        Self {
            dc: Dc::default(),
            picture: Picture::default(),
            path: PathBracket::Absent,
            px_mm,
            surface: None,
            brush_pixel: 1.,
            tiles: HashMap::new(),
            stack: Vec::new(),
            retained: 0,
            decoded_pixels: 0,
        }
    }

    pub(crate) fn mapping(&self) -> Affine {
        self.dc.mapping(self.px_mm)
    }

    pub(crate) fn save(&mut self) {
        if self.stack.len() < 1024 {
            self.stack.push(self.dc.clone());
        } else {
            self.stop(TruncationReason::OpcodeLimitExceeded);
        }
    }

    pub(crate) fn restore(&mut self, depth: i32) {
        let index = if depth < 0 { self.stack.len().checked_sub(depth.unsigned_abs() as usize) } else { (depth as usize).checked_sub(1) };
        if let Some(index) = index.filter(|&i| i < self.stack.len()) {
            self.stack.truncate(index + 1);
            if let Some(dc) = self.stack.pop() {
                self.dc = dc;
            }
        }
    }

    pub(crate) fn stop(&mut self, why: TruncationReason) {
        self.picture.stop(why);
    }

    pub(crate) fn reserve(&mut self, bytes: usize) -> bool {
        let used = self.retained.saturating_add(bytes);
        if used > BYTES_LIMIT || self.picture.items.len() >= ITEMS_LIMIT {
            self.stop(TruncationReason::OpcodeLimitExceeded);
            return false;
        }
        self.retained = used;
        true
    }

    pub(crate) fn decode_pixels(&mut self, count: usize) -> bool {
        if count == 0 || count > 40_000_000 || self.decoded_pixels.saturating_add(count) > 80_000_000 {
            self.picture.record_loss(crate::DecodeLoss::Bitmap);
            return false;
        }
        self.decoded_pixels += count;
        true
    }

    pub(crate) fn skip(&mut self) {
        self.picture.record_loss(crate::DecodeLoss::Unsupported);
    }

    pub(crate) fn region(&self) -> Region {
        self.dc.clip.as_ref().map(|region| region.iter().map(|&r| edges(r)).collect())
    }

    fn clip_cost(&self) -> usize {
        self.dc.paths.len() * std::mem::size_of::<Arc<ClipPath>>() + self.dc.clip.as_ref().map_or(0, |r| r.len() * std::mem::size_of::<[f32; 4]>())
    }

    pub(crate) fn intersect(&mut self, input: Rect, exclude: bool) {
        let rect = self.mapping().transform_rect_bbox(input);
        let Some(old) = self.dc.clip.clone().or_else(|| self.surface.map(|r| Arc::new(vec![r]))).or_else(|| (!exclude).then(|| Arc::new(vec![rect])))
        else {
            self.picture.record_loss(crate::DecodeLoss::Clip);
            return;
        };
        let mut parts = Vec::new();
        for &shape in old.iter() {
            let cut = shape.intersect(rect);
            if !exclude {
                if cut.area() > 0. {
                    parts.push(cut);
                }
            } else if cut.area() <= 0. {
                parts.push(shape);
            } else {
                parts.extend(
                    [
                        Rect::new(shape.x0, shape.y0, cut.x0, shape.y1),
                        Rect::new(cut.x1, shape.y0, shape.x1, shape.y1),
                        Rect::new(cut.x0, shape.y0, cut.x1, cut.y0),
                        Rect::new(cut.x0, cut.y1, cut.x1, shape.y1),
                    ]
                    .into_iter()
                    .filter(|r| r.width() > 0. && r.height() > 0.),
                );
            }
        }
        if parts.len() > 512 {
            self.stop(TruncationReason::OpcodeLimitExceeded);
            return;
        }
        self.dc.clip = Some(Arc::new(parts));
    }

    pub(crate) fn shift_clip(&mut self, shift: Vec2) {
        let transform = self.mapping();
        let shift = transform * shift.to_point() - transform * Point::ORIGIN;
        if let Some(clip) = &mut self.dc.clip {
            for rect in Arc::make_mut(clip) {
                *rect = *rect + shift;
            }
        }
    }

    fn tile(&mut self, color: Color, hatch: u32) -> Option<Arc<crate::Tile>> {
        let bg = self.dc.opaque.then_some(self.dc.bg);
        let origin = [self.dc.tile_origin.x as f32, self.dc.tile_origin.y as f32];
        let key = (color, bg, hatch, origin.map(f32::to_bits));
        if let Some(tile) = self.tiles.get(&key) {
            return Some(Arc::clone(tile));
        }
        if !self.reserve(256) {
            return None;
        }
        let mut rgba = Vec::with_capacity(256);
        for y in 0..8 {
            for x in 0..8 {
                let active = match hatch {
                    0 => y == 3,
                    1 => x == 3,
                    2 => x == y,
                    3 => 7 - y == x,
                    4 => x == 3 || y == 3,
                    _ => x == y || 7 - y == x,
                };
                rgba.extend(if active { color } else { bg.unwrap_or([0; 4]) });
            }
        }
        let tile = Arc::new(crate::Tile::pattern(8, 8, rgba, [self.brush_pixel as f32; 2], origin)?);
        self.tiles.insert(key, Arc::clone(&tile));
        Some(tile)
    }

    pub(crate) fn draw(&mut self, path: BezPath, fill: bool, stroke: bool) {
        let path = self.mapping() * path;
        if let PathBracket::Recording(bracket) = &mut self.path {
            if path.elements().len().saturating_add(bracket.elements().len()) <= PATH_LIMIT {
                bracket.extend(path.elements().iter().copied());
            } else {
                self.stop(TruncationReason::OpcodeLimitExceeded);
            }
        } else {
            self.paint(path, fill, stroke);
        }
    }

    pub(crate) fn paint(&mut self, path: BezPath, fill: bool, stroke: bool) {
        if path.elements().is_empty() || !path.is_finite() {
            return;
        }
        let brush = if fill { self.dc.brush.clone() } else { Paint::None };
        let fill = match brush {
            Paint::Color(color) => Some(color),
            _ => None,
        };
        let mut line = LineStyle::default();
        let stroke = (stroke && self.dc.pen_op != 11).then_some(self.dc.pen.as_deref()).flatten().map(|pen| {
            line.clone_from(&pen.line);
            line.corner.miter_limit = self.dc.miter_limit;
            let magnification = axis_scale(self.mapping());
            let factor = if pen.cosmetic { 1. } else { magnification as f32 };
            line.rescale_dashes(factor);
            (
                match self.dc.pen_op {
                    1 => BLACK,
                    16 => WHITE,
                    _ => pen.color,
                },
                if pen.cosmetic { 0. } else { (pen.width * magnification) as f32 },
            )
        });
        let Some(segs) = segments(path) else { return };
        let draw_cost = segs.len() * std::mem::size_of::<Seg>() + self.clip_cost() + std::mem::size_of::<Item>();
        let tile = match brush {
            Paint::Hatch(color, hatch) => self.tile(color, hatch),
            Paint::Bitmap(tile) => Some(tile),
            _ => None,
        };
        if let Some(tile) = tile {
            if !self.reserve(draw_cost) {
                return;
            }
            {
                self.picture.items.push(Item::Pattern {
                    segs: segs.clone(),
                    even_odd: self.dc.even_odd,
                    tile,
                    region: self.region(),
                    clips: self.dc.paths.clone(),
                });
            }
        }
        if (fill.is_some() || stroke.is_some()) && self.reserve(draw_cost) {
            self.picture.items.push(Item::Path {
                segs,
                fill,
                stroke,
                line,
                even_odd: self.dc.even_odd,
                region: self.region(),
                clips: self.dc.paths.clone(),
            });
        }
    }

    pub(crate) fn choose_clip(&mut self, mode: u32) {
        let Some(path) = self.path.take() else { return };
        if !matches!(mode, 1 | 5) {
            self.picture.record_loss(crate::DecodeLoss::Clip);
            return;
        }
        if mode == 5 {
            self.dc.paths.clear();
            self.dc.clip = None;
        }
        if self.dc.paths.len() >= 32 || !self.reserve(path.elements().len() * std::mem::size_of::<Seg>()) {
            self.stop(TruncationReason::OpcodeLimitExceeded);
            return;
        }
        if let Some(segs) = segments(path) {
            self.dc.paths.push(Arc::new(ClipPath::new(segs, self.dc.even_odd)));
        }
    }

    pub(crate) fn draw_bitmap(&mut self, transform: Affine, width: u32, height: u32, rgba: Vec<u8>) {
        let bounds = transform.transform_rect_bbox(Rect::new(0., 0., 1., 1.));
        if bounds.area() <= 0. || !bounds.is_finite() || !self.reserve(rgba.len().saturating_add(self.clip_cost() + std::mem::size_of::<Item>())) {
            return;
        }
        self.picture.items.push(Item::Bitmap {
            rect: [bounds.x0 as f32, bounds.y0 as f32, bounds.width() as f32, bounds.height() as f32],
            transform: transform.as_coeffs(),
            width,
            height,
            rgba,
            region: self.region(),
            clips: self.dc.paths.clone(),
        });
    }

    pub(crate) fn draw_text(&mut self, mut origin: Point, text: String, dx: Vec<f32>, options: u32, rect: Option<Rect>) {
        let face = self.dc.face.clone();
        let rotate = Affine::rotate(-face.angle);
        if self.dc.align & 1 != 0 {
            origin = self.dc.cursor;
            let advance = dx.iter().copied().sum::<f32>();
            self.dc.cursor += rotate * Point::new(f64::from(advance), 0.) - Point::ORIGIN;
        }
        if options & 2 != 0
            && let Some(rect) = rect
        {
            let old = std::mem::replace(&mut self.dc.brush, Paint::Color(self.dc.bg));
            self.draw(rect.to_path(0.1), true, false);
            self.dc.brush = old;
        }
        if text.is_empty() || !self.reserve(text.len().saturating_add(dx.len() * 4 + self.clip_cost() + std::mem::size_of::<Text>())) {
            return;
        }
        let map = self.mapping();
        let transform = map * Affine::translate(origin.to_vec2()) * rotate;
        let [a, b, mut c, mut d, e, f] = transform.as_coeffs();
        if transform.determinant() < 0. {
            c = -c;
            d = -d;
        }
        let transform = [a, b, c, d, e, f];
        if !transform.iter().all(|v| v.is_finite()) {
            return;
        }
        self.picture.items.push(Item::Text(Box::new(Text {
            transform,
            text,
            dx,
            font: face.font.clone(),
            color: self.dc.fg,
            background: self.dc.opaque.then_some(self.dc.bg),
            h_align: HAlign::decode(self.dc.align),
            v_align: VAlign::decode(self.dc.align),
            clip: rect.filter(|_| options & 4 != 0).map(|rect| edges(map.transform_rect_bbox(rect))),
            region: self.region(),
            clips: self.dc.paths.clone(),
        })));
    }
}

pub(crate) fn radius_shape(rect: Rect) -> BezPath {
    Ellipse::from_rect(rect).to_path(shape_precision(rect))
}

pub(crate) fn shape_precision(rect: Rect) -> f64 {
    (rect.width().max(rect.height()) / 1e7).max(0.1)
}

pub(crate) fn edges(rect: Rect) -> [f32; 4] {
    [rect.x0, rect.y0, rect.x1, rect.y1].map(|v| v as f32)
}

pub(crate) fn axis_scale(matrix: Affine) -> f64 {
    let [a, b, c, d, _, _] = matrix.as_coeffs();
    0.5 * (a.hypot(b) + c.hypot(d))
}

fn segments(path: BezPath) -> Option<Vec<Seg>> {
    let mut segments = Vec::with_capacity(path.elements().len());
    let mut prev = Point::ORIGIN;
    for element in path.elements() {
        let seg = Seg::from_curve(*element, &mut prev);
        if ![prev.x, prev.y].into_iter().all(|n| n.abs() <= 1e12) {
            return None;
        }
        segments.push(seg.mapped(|x, y| (x as f32, y as f32)));
    }
    Some(segments)
}

pub(crate) fn finish(mut picture: Picture, frame: Option<(Rect, [f64; 2])>) -> Picture {
    let frame = frame.or_else(|| {
        let mut rectangles = picture.items.iter().map(|record| match record {
            Item::Path { segs, .. } | Item::Pattern { segs, .. } => bez_path(segs).bounding_box(),
            Item::Bitmap { transform, .. } => Affine::new(*transform).transform_rect_bbox(Rect::new(0., 0., 1., 1.)),
            Item::Text(text) => {
                let height = f64::from(text.font.metrics[0]).abs().max(1.);
                let width = text.dx.iter().copied().sum::<f32>().abs() as f64;
                Affine::new(text.transform).transform_rect_bbox(Rect::from_origin_size(Point::ORIGIN, (width.max(height), height)))
            }
        });
        let bounds = rectangles.next().map(|first| rectangles.fold(first, |a, b| a.union(b)))?;
        let bounds = Rect::from_origin_size(bounds.origin(), (bounds.width().max(1.), bounds.height().max(1.)));
        Some((bounds, [bounds.width(), bounds.height()]))
    });
    let Some((bounds, [width, height])) = frame else { return picture };
    if bounds.width() <= 0. || bounds.height() <= 0. {
        return picture;
    }
    picture.extent = [width as f32, height as f32];
    let map = Affine::scale_non_uniform(width / bounds.width(), height / bounds.height()) * Affine::translate(-bounds.origin().to_vec2());
    if map == Affine::IDENTITY {
        return picture;
    }
    let [x, _, _, y, tx, ty] = map.as_coeffs().map(|v| v as f32);
    let scale = 0.5 * (x.abs() + y.abs());
    let mapped = |px, py| (px * x + tx, py * y + ty);
    let coords = |[l, t, r, b]: [f32; 4]| [l * x + tx, t * y + ty, r * x + tx, b * y + ty];
    let path = |segs: &mut [Seg]| {
        for command in segs {
            *command = command.mapped(&mapped);
        }
    };
    let mut clip_cache = HashMap::<*const ClipPath, Arc<ClipPath>>::new();
    let mut tile_cache = HashMap::<*const crate::Tile, Arc<crate::Tile>>::new();
    for item in &mut picture.items {
        let (region, clips) = match item {
            Item::Path { segs, stroke, line, region, clips, .. } => {
                path(segs);
                if let Some((_, width)) = stroke {
                    *width *= scale;
                }
                // Cosmetic dashes are specified in output pixels.
                if stroke.is_some_and(|(_, width)| width > 0.) {
                    line.rescale_dashes(scale);
                }
                (region, clips)
            }
            Item::Bitmap { rect, transform, region, clips, .. } => {
                let [left, top, w, h] = *rect;
                *rect = [left * x + tx, top * y + ty, w * x, h * y];
                *transform = (map * Affine::new(*transform)).as_coeffs();
                (region, clips)
            }
            Item::Pattern { segs, tile, region, clips, .. } => {
                path(segs);
                let replaced = tile_cache.entry(Arc::as_ptr(tile)).or_insert_with(|| Arc::new(tile.as_ref().clone().coordinate_map(mapped, [x, y])));
                tile.clone_from(replaced);
                (region, clips)
            }
            Item::Text(text) => {
                text.transform = (map * Affine::new(text.transform)).as_coeffs();
                text.clip = text.clip.map(coords);
                (&mut text.region, &mut text.clips)
            }
        };
        if let Some(region) = region {
            for rect in region {
                *rect = coords(*rect);
            }
        }
        for clip in clips {
            let next = clip_cache.entry(Arc::as_ptr(clip)).or_insert_with(|| Arc::new(clip.mapped(mapped)));
            clip.clone_from(next);
        }
    }
    picture
}
