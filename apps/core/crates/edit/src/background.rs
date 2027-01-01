//! Read a page's first opaque, plain rectangle fill as its export background.

use craft_pdf::cos::content::{Matrix, Op};
use craft_pdf::cos::{Dict, Document, Object};

use crate::{EditError, Rgb};

const MAX_SAVES: usize = 64;
const MAX_CLIPS: usize = 64;

type Point = (f64, f64);
type Quad = [Point; 4];

#[derive(Clone, Copy)]
enum Space {
    Gray,
    Rgb,
    Cmyk,
    Other,
}

impl Space {
    fn named(name: Option<&[u8]>) -> Self {
        match name {
            Some(b"DeviceGray" | b"G") => Self::Gray,
            Some(b"DeviceRGB" | b"RGB") => Self::Rgb,
            Some(b"DeviceCMYK" | b"CMYK") => Self::Cmyk,
            _ => Self::Other,
        }
    }

    fn colour(self, operator: &Op, exact: bool) -> Option<Rgb> {
        let count = operator.operands.len();
        match self {
            Self::Gray if !exact || count == 1 => operator.nums::<1>().map(|[gray]| [gray; 3]),
            Self::Rgb if !exact || count == 3 => operator.nums::<3>(),
            Self::Cmyk if !exact || count == 4 => operator.nums::<4>().map(|[c, m, y, k]| [c, m, y].map(|ink| (1.0 - ink) * (1.0 - k))),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum PageClip {
    Covers(usize),
    Obscures,
}

#[derive(Clone, Copy)]
struct Graphics {
    matrix: Matrix,
    space: Space,
    color: Option<Rgb>,
    alpha: f64,
    ordinary: bool,
    // Intersecting another rectangle cannot extend a clipping path back over the page.
    clip: PageClip,
}

impl Default for Graphics {
    fn default() -> Self {
        Self { matrix: Matrix::IDENTITY, space: Space::Gray, color: Some([0.0; 3]), alpha: 1.0, ordinary: true, clip: PageClip::Covers(0) }
    }
}

impl Graphics {
    fn use_color(&mut self, space: Space, op: &Op) {
        self.space = space;
        self.color = space.colour(op, false);
    }

    fn load_ext_state(&mut self, doc: &Document, dict: &Dict) {
        if let Some(alpha) = dict.get(b"ca").and_then(|object| doc.resolve(object).as_f64()) {
            self.alpha = if alpha.is_finite() { alpha } else { 0.0 };
        }
        if let Some(mask) = dict.get(b"SMask") {
            self.ordinary &= doc.resolve(mask).as_name() == Some(b"None");
        }
        if let Some(blend) = dict.get(b"BM") {
            let blend = doc.resolve(blend);
            let mode = match blend.as_ref() {
                Object::Array(modes) => modes.first().map(|first| doc.resolve(first)),
                _ => Some(blend),
            };
            self.ordinary &= matches!(mode.as_deref().and_then(Object::as_name), Some(b"Normal" | b"Compatible"));
        }
    }
}

#[derive(Default)]
enum PathGeometry {
    #[default]
    Empty,
    Rectangles {
        count: usize,
        winding: Winding,
        covers_page: bool,
    },
    Complex,
}

enum Winding {
    Uniform(bool),
    Mixed,
}

#[derive(Default)]
enum PathUse {
    #[default]
    Paint,
    Clip,
}

#[derive(Default)]
struct Path {
    geometry: PathGeometry,
    purpose: PathUse,
}

impl Path {
    fn add_rectangle(&mut self, graphics: Graphics, op: &Op, viewport: &Quad) {
        let Some([x, y, width, height]) = op.nums::<4>() else {
            self.geometry = PathGeometry::Complex;
            return;
        };
        let [a, b, c, d, _, _] = graphics.matrix.0;
        let ccw = (width * height) * (a * d - b * c) > 0.0;
        let covers_viewport = || {
            let corners = [(x, y), (x + width, y), (x + width, y + height), (x, y + height)].map(|(x, y)| graphics.matrix.apply(x, y));
            covers(corners, viewport)
        };
        match &mut self.geometry {
            PathGeometry::Empty => {
                self.geometry = PathGeometry::Rectangles { count: 1, winding: Winding::Uniform(ccw), covers_page: covers_viewport() };
            }
            PathGeometry::Rectangles { count, winding, covers_page } => {
                *count += 1;
                if matches!(winding, Winding::Uniform(first) if *first != ccw) {
                    *winding = Winding::Mixed;
                }
                *covers_page = *covers_page || covers_viewport();
            }
            PathGeometry::Complex => {}
        }
    }

    fn finish(self, graphics: &mut Graphics) {
        if matches!(self.purpose, PathUse::Clip) {
            graphics.clip = match (self.geometry, graphics.clip) {
                (PathGeometry::Rectangles { count: 1, covers_page: true, .. }, PageClip::Covers(depth)) if depth < MAX_CLIPS => {
                    PageClip::Covers(depth + 1)
                }
                _ => PageClip::Obscures,
            };
        }
    }

    fn background(&self, graphics: Graphics, even_odd: bool) -> Option<Rgb> {
        let PathGeometry::Rectangles { count, winding, covers_page: true } = &self.geometry else { return None };
        let solid = *count == 1 || (!even_odd && matches!(winding, Winding::Uniform(_)));
        let visible = matches!(self.purpose, PathUse::Paint) && matches!(graphics.clip, PageClip::Covers(_));
        graphics
            .color
            .filter(|_| solid && visible && graphics.ordinary && graphics.alpha >= 0.999)
            .map(|rgb| rgb.map(|channel| channel.clamp(0.0, 1.0)))
    }
}

/// The page's first painted opaque, device-color rectangle, if it covers the visible page.
/// A different first paint, a complex clipping path, or no paint yields `None`.
pub fn page_background(doc: &Document, page: usize) -> Result<Option<Rgb>, EditError> {
    let pages = model::pages(doc);
    let page = pages.get(page).ok_or(EditError::NoSuchPage(page))?;
    let viewport = inset_quad(page.crop(doc));
    let resources = page.dict.get(b"Resources").map(|value| doc.resolve(value));
    let states = resources.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(b"ExtGState")).map(|value| doc.resolve(value));
    let states = states.as_deref().and_then(Object::as_dict);
    let streams = crate::text::content_streams(doc, &page.dict)?;
    let drawing = crate::text::joined(&streams).parse().ops;
    let mut graphics = Graphics::default();
    let mut saves = Vec::new();
    let mut extra_depth = 0usize;
    let mut path = Path::default();

    for op in &drawing {
        match op.op.as_slice() {
            b"q" if saves.len() < MAX_SAVES => saves.push(graphics),
            b"q" => extra_depth = extra_depth.saturating_add(1),
            b"Q" if extra_depth > 0 => extra_depth -= 1,
            b"Q" => graphics = saves.pop().unwrap_or(graphics),
            b"cm" => {
                if let Some(transform) = Matrix::from_operands(&op.operands) {
                    graphics.matrix = transform.then(&graphics.matrix);
                }
            }
            b"g" => graphics.use_color(Space::Gray, op),
            b"rg" => graphics.use_color(Space::Rgb, op),
            b"k" => graphics.use_color(Space::Cmyk, op),
            b"cs" => {
                graphics.space = Space::named(op.name(0));
                graphics.color = None;
            }
            b"sc" | b"scn" => graphics.color = graphics.space.colour(op, true),
            b"gs" => {
                if let Some(raw) = op.name(0).and_then(|name| states?.get(name)) {
                    let mut resolved = None;
                    if let Some(dict) = crate::text::dict_in_place(doc, raw, &mut resolved) {
                        graphics.load_ext_state(doc, dict);
                    }
                }
            }
            b"re" => path.add_rectangle(graphics, op, &viewport),
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" => path.geometry = PathGeometry::Complex,
            b"W" | b"W*" => path.purpose = PathUse::Clip,
            b"n" => std::mem::take(&mut path).finish(&mut graphics),
            b"f" | b"F" | b"B" => return Ok(path.background(graphics, false)),
            b"f*" | b"B*" => return Ok(path.background(graphics, true)),
            b"S" | b"s" | b"b" | b"b*" | b"Tj" | b"TJ" | b"'" | b"\"" | b"Do" | b"sh" | b"BI" => return Ok(None),
            _ => {}
        }
    }
    Ok(None)
}

fn inset_quad([x0, y0, x1, y1]: [f64; 4]) -> Quad {
    let dx = (x1 - x0).abs() * 0.005;
    let dy = (y1 - y0).abs() * 0.005;
    let (left, right) = (x0.min(x1) + dx, x0.max(x1) - dx);
    let (bottom, top) = (y0.min(y1) + dy, y0.max(y1) - dy);
    [(left, bottom), (right, bottom), (right, top), (left, top)]
}

/// Test all viewport corners against each edge, using edge-relative coordinates so a large
/// common translation does not cancel away a small rectangle's area.
fn covers(shape: Quad, viewport: &Quad) -> bool {
    let cross = |(x, y): Point, (u, v): Point| x * v - y * u;
    let delta = |(x, y): Point, (u, v): Point| (x - u, y - v);
    let twice_area = 2.0 * cross(delta(shape[1], shape[0]), delta(shape[3], shape[0]));
    if !twice_area.is_finite() || twice_area.abs() < f64::EPSILON || shape.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
        return false;
    }
    let direction = twice_area.signum();
    for i in 0..4 {
        let origin = shape[i];
        let edge = delta(shape[(i + 1) % 4], origin);
        if !viewport.iter().all(|&corner| cross(edge, delta(corner, origin)) * direction >= 0.0) {
            return false;
        }
    }
    true
}
