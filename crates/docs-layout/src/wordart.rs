//! Paint outlined glyphs, effects, and DrawingML text warps.
//!
//! Guide shapes use the Office Open XML text geometry definitions in the
//! DrawingML Geometries attachment to ECMA-376 Part 1. Where a preset uses
//! several guide bands, the preview interpolates between them.

use std::sync::Arc;

use kurbo::{Affine, BezPath, PathEl, Point, Shape};
use skaf_docs_fonts::{FaceRef, FontDb};
use skaf_docs_geom::Rect;
use skaf_docs_model::{
    effects::{Shadow, bands},
    props::Rgb,
    resolve::ResolvedChar,
    wordart::{MAX_OUTLINE, TextEffects, TextFill, TextOutline, TextWarp},
};

use crate::display::Paint;

/// A path and its paint in back-to-front drawing order.
#[derive(Clone, Debug)]
pub struct ArtLayer {
    pub path: Arc<BezPath>,
    pub paint: Paint,
    pub stroke: Option<f32>,
    /// Fill and outline follow the text's contrast rules in dark view.
    pub letters: bool,
}

pub fn glyph_path(face: &FaceRef, size: f32, glyphs: &[(u32, f32, f32)], synth_italic: bool) -> BezPath {
    const MAX_OUTLINE_ELEMENTS: usize = 1_000_000;
    let scale = f64::from(size) / face.upem.max(1.);
    let mut path = BezPath::new();
    if !scale.is_finite() {
        return path;
    }
    let skew = if synth_italic { -0.21 * scale } else { 0.0 };
    let fonts = FontDb::global();
    for &(id, x, y) in glyphs {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        let glyph = fonts.outline(face, id);
        if glyph.elements().len() > MAX_OUTLINE_ELEMENTS - path.elements().len() {
            break;
        }
        let matrix = Affine::new([scale, 0., skew, scale, f64::from(x), f64::from(y)]);
        for &segment in glyph.elements() {
            path.push(matrix * segment);
        }
    }
    path
}

pub fn path_box(path: &BezPath) -> Option<kurbo::Rect> {
    if path.elements().is_empty() {
        return None;
    }
    let bounds = path.bounding_box();
    bounds.is_finite().then_some(bounds)
}

fn alpha_for(alpha: f32, transparency: f32) -> f32 {
    if transparency.is_finite() { alpha * (1. - transparency.clamp(0., 100.) / 100.) } else { alpha }
}

fn face_paint(fill: &TextFill, bounds: kurbo::Rect, alpha: f32) -> Option<Paint> {
    match fill {
        TextFill::None => None,
        TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency }) => Some(Paint::Solid(*color, alpha_for(alpha, *transparency))),
        TextFill::Gradient { stops, angle } => {
            let (sine, cosine) = f64::from(*angle).to_radians().sin_cos();
            let radius = (cosine.abs() * bounds.width() + sine.abs() * bounds.height()) * 0.5;
            let center = bounds.center();
            let end = |side| ((center.x + side * radius * cosine) as f32, (center.y + side * radius * sine) as f32);
            let stops = stops.iter().map(|stop| (stop.pos / 100., stop.ink.color, alpha_for(alpha, stop.ink.transparency))).collect();
            Some(Paint::Linear { p0: end(-1.), p1: end(1.), stops })
        }
    }
}

fn layer(path: &Arc<BezPath>, paint: Paint, stroke: Option<f32>, letters: bool) -> ArtLayer {
    ArtLayer { path: Arc::clone(path), paint, stroke, letters }
}

fn transform(path: &BezPath, matrix: Affine) -> Arc<BezPath> {
    Arc::new(path.elements().iter().map(|segment| matrix * *segment).collect())
}

pub fn art_layers(path: &BezPath, effects: &TextEffects, color: Rgb, alpha: f32) -> Vec<ArtLayer> {
    let Some(bounds) = path_box(path) else {
        return vec![];
    };
    let alpha = if alpha.is_finite() { alpha.clamp(0., 1.) } else { 1. };
    let fx = effects.sanitized();
    let fill = fx.fill.unwrap_or(TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency: 0. }));
    let line = fx.outline.as_ref().and_then(|rim| {
        let color = rim.ink.color?;
        Some((color, rim.width.max(0.25), alpha_for(alpha, rim.ink.transparency)))
    });
    let ink = fill.main_color().or(line.map(|(color, _, _)| color)).unwrap_or(color);
    let source = Arc::new(path.clone());
    let mut result = Vec::new();

    if let Some(reflection) = fx.reflection {
        let y = bounds.y1 + f64::from(reflection.projection.distance);
        let gradient = Paint::Linear {
            p0: (bounds.x0 as f32, y as f32),
            p1: (bounds.x0 as f32, y as f32 + bounds.height() as f32 * (reflection.fade.size / 100.).max(0.01)),
            stops: vec![(0., ink, alpha_for(alpha, reflection.fade.transparency)), (1., ink, 0.)],
        };
        let matrix = Affine::new([1., 0., 0., -1., 0., bounds.y1 + y]);
        result.push(ArtLayer { path: transform(path, matrix), paint: gradient, stroke: None, letters: false });
    }
    if let Some(shadow) = fx.shadow {
        let (x, y) = shadow.offset();
        let shadow_path = transform(path, Affine::translate((f64::from(x), f64::from(y))));
        for (spread, opacity) in bands(0., shadow.blur * 0.5, shadow.opacity() * alpha) {
            let paint = Paint::Solid(shadow.color, opacity);
            result.push(layer(&shadow_path, paint.clone(), None, false));
            if spread > 0.05 {
                result.push(layer(&shadow_path, paint, Some(spread * 2.), false));
            }
        }
    }
    if let Some(glow) = fx.glow {
        for (spread, opacity) in bands(0., glow.falloff.radius, glow.opacity() * alpha) {
            if spread > 0.05 {
                result.push(layer(&source, Paint::Solid(glow.color, opacity), Some(spread * 2.), false));
            }
        }
    }

    if let Some(relief) = fx.relief {
        let points = |emu: Option<u32>| (f64::from(emu.unwrap_or_default()) / 12_700.).clamp(0., 12.);
        let depth = points(relief.extrusion);
        let (extrusion, transparency) = relief.extrusion_color.unwrap_or((ink, 0.));
        let muted = |channel| (u16::from(channel) * 3 / 4) as u8;
        let ink = Rgb(muted(extrusion.0), muted(extrusion.1), muted(extrusion.2));
        let count = depth.ceil().min(3.) as u32;
        // Deep extrusions use three offset silhouettes at most.
        for i in (1..=count).rev() {
            let offset = depth * f64::from(i) / f64::from(count) * 0.5;
            result.push(ArtLayer {
                path: transform(path, Affine::translate((offset, offset))),
                paint: Paint::Solid(ink, alpha_for(alpha, transparency)),
                stroke: None,
                letters: false,
            });
        }
        let contour = points(relief.contour);
        if contour > 0. {
            let (ink, transparency) = relief.contour_color.unwrap_or((ink, 0.));
            result.push(layer(&source, Paint::Solid(ink, alpha_for(alpha, transparency)), Some((contour * 2.) as f32), false));
        }
    }

    if let Some(paint) = face_paint(&fill, bounds, alpha) {
        result.push(layer(&source, paint, None, true));
    }
    if let Some((ink, width, opacity)) = line {
        result.push(layer(&source, Paint::Solid(ink, opacity), Some(width), true));
    }
    result
}

pub fn run_effects(resolved: &ResolvedChar, color: Rgb, wordart: bool) -> Option<TextEffects> {
    let explicit = resolved.text_effects.as_deref().filter(|_| wordart);
    let hollow = resolved.outline;
    let relief = resolved.shadow || resolved.emboss || resolved.engrave;
    if !hollow && !relief {
        return explicit.cloned();
    }
    let direction = if resolved.engrave { 225. } else { 45. };
    let mut result = TextEffects {
        fill: hollow.then_some(TextFill::None),
        outline: hollow.then_some(TextOutline { width: 0.5, ink: From::from((Some(color), 0.)) }),
        shadow: relief.then_some(Shadow {
            color: Rgb(128, 128, 128),
            transparency: 0.,
            blur: 0.,
            distance: (resolved.size / 20.).clamp(0.5, 6.),
            angle: direction,
            rot_with_shape: false,
        }),
        ..TextEffects::default()
    };
    if let Some(explicit) = explicit {
        result.overlay(explicit);
    }
    Some(result)
}

pub fn embolden(effects: &mut TextEffects, color: Rgb, size: f32) {
    let delta = if size.is_finite() { (size * 0.03).clamp(0., MAX_OUTLINE) } else { 0. };
    if let Some(rim) = effects.outline.as_mut().filter(|rim| rim.ink.color.is_some()) {
        rim.width += delta;
        return;
    }
    let (color, transparency) = match effects.fill.as_ref() {
        None => (color, 0.),
        Some(TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency })) => (*color, *transparency),
        Some(TextFill::None | TextFill::Gradient { .. }) => return,
    };
    effects.outline = Some(TextOutline { width: delta, ink: From::from((Some(color), transparency)) });
}

#[derive(Clone, Copy, Debug)]
enum Bend {
    Vertical(Profile),
    Horizontal { upper: f32, lower: f32 },
    ShiftedGuides { tilt: f32 },
    Arc { start: f32, sweep: f32, inner: f32, outside: bool },
    Button { start: f32, sweep: f32, inner: f32 },
    Ring { radius: f32, direction: f32 },
}

#[derive(Clone, Copy, Debug)]
enum Profile {
    Slant(f32),
    Bulge(f32),
    Wave { height: f32, frequency: f32, flip: bool, shift: f32 },
    Peak { height: f32, mode: Peak },
    Can(f32),
    Fade(f32),
    Curve(f32),
    Cascade(f32),
    Stop(f32),
    Upper(f32),
    Lower(f32),
    Bands { amount: f32, pairs: u8 },
}

#[derive(Clone, Copy, Debug)]
enum Peak {
    ChevronUp,
    ChevronDown,
    TriangleUp,
    TriangleDown,
}

#[derive(Clone, Copy, Debug)]
pub struct Warp {
    frame: Rect,
    bend: Bend,
}

fn adjustment(shape: &TextWarp, name: &str, default: f32, lower: f32, upper: f32) -> f32 {
    shape.adj_value(name).map_or(default, |word| (word as f32 / 100_000.).clamp(lower, upper))
}

impl Warp {
    pub fn new(warp: &TextWarp, frame: Rect, aspect: f32) -> Option<Self> {
        use std::f32::consts::{FRAC_PI_2, PI, TAU};
        if ![frame.x, frame.y, frame.w, frame.h].into_iter().all(f32::is_finite) || frame.w <= 0.5 || frame.h <= 0.5 {
            return None;
        }
        let factor = |default, lower, upper| adjustment(warp, "adj", default, lower, upper);
        let preset = warp.preset.as_str();
        let profile = match preset {
            "textSlantUp" => Profile::Slant(factor(0.4, 0., 0.9)),
            "textSlantDown" => Profile::Slant(-factor(0.4, 0., 0.9)),
            "textInflate" => Profile::Bulge(factor(0.3, 0., 0.45)),
            "textDeflate" => Profile::Bulge(-factor(0.3, 0., 0.45)),
            "textWave1" | "textWave2" | "textDoubleWave1" | "textWave4" => {
                let double = matches!(preset, "textDoubleWave1" | "textWave4");
                let default = if double { 0.0625 } else { factor(0.125, 0., 0.3) };
                let height = adjustment(warp, "adj1", default, 0., if double { 0.125 } else { 0.2 });
                let shift = adjustment(warp, "adj2", 0., -0.1, 0.1) * 2.;
                Profile::Wave { height, frequency: if double { 2. } else { 1. }, flip: preset == "textWave2", shift }
            }
            "textChevron" => Profile::Peak { height: factor(0.4, 0., 0.9), mode: Peak::ChevronUp },
            "textChevronInverted" => Profile::Peak { height: factor(0.4, 0., 0.9), mode: Peak::ChevronDown },
            "textTriangle" => Profile::Peak { height: factor(0.5, 0., 0.9), mode: Peak::TriangleUp },
            "textTriangleInverted" => Profile::Peak { height: factor(0.5, 0., 0.9), mode: Peak::TriangleDown },
            "textCanUp" => Profile::Can(1. - factor(0.85714, 0.66667, 1.)),
            "textCanDown" => Profile::Can(-factor(0.14286, 0., 0.33333)),
            "textFadeLeft" => Profile::Fade(factor(0.33333, 0., 0.49999)),
            "textFadeRight" => Profile::Fade(-factor(0.33333, 0., 0.49999)),
            "textCurveUp" => Profile::Curve(factor(0.45977, 0., 0.56338)),
            "textCurveDown" => Profile::Curve(-factor(0.45977, 0., 0.56338)),
            "textCascadeUp" => Profile::Cascade(factor(0.44444, 0.28570, 1.)),
            "textCascadeDown" => Profile::Cascade(-factor(0.44444, 0.28570, 1.)),
            "textStop" => Profile::Stop(factor(0.25, 0.14286, 0.5)),
            "textDeflateTop" => Profile::Upper(factor(0.5, 0., 0.9375)),
            "textInflateTop" => Profile::Upper(-factor(0.4, 0., 0.5)),
            "textDeflateBottom" => Profile::Lower((1. - factor(0.5, 0.0625, 1.) * frame.w.min(frame.h) / frame.h).clamp(0., 1.)),
            "textInflateBottom" => Profile::Lower(factor(0.6, 0.6, 1.) - 1.),
            "textDeflateInflate" => Profile::Bands { amount: factor(0.35, 0.05, 0.95), pairs: 1 },
            "textDeflateInflateDeflate" => Profile::Bands { amount: factor(0.25, 0.03, 0.47), pairs: 2 },
            _ => {
                let bend = match preset {
                    "textFadeDown" | "textFadeUp" => {
                        let k = factor(0.33333, 0., 0.49999);
                        let (upper, lower) = if preset == "textFadeUp" { (k, 0.) } else { (0., k) };
                        Bend::Horizontal { upper, lower }
                    }
                    "textPlain" => {
                        let k = factor(0.5, 0.3, 0.7) - 0.5;
                        if k == 0. {
                            return None;
                        }
                        Bend::ShiftedGuides { tilt: k * 2. }
                    }
                    "textRingInside" | "textRingOutside" => {
                        let radius = factor(0.6, 0.5, 0.99) * 0.5;
                        Bend::Ring { radius, direction: if preset == "textRingInside" { 1. } else { -1. } }
                    }
                    "textArchUp" | "textArchDown" | "textCircle" | "textArchUpPour" | "textArchDownPour" | "textCirclePour" => {
                        let sweep = warp.adj_value("adj").map_or(PI, |s| (s as f32 / 60_000.).clamp(10., 350.).to_radians());
                        let pour = preset.ends_with("Pour");
                        let outside = !preset.starts_with("textArchDown");
                        let circle = preset.starts_with("textCircle");
                        let turn = if circle { TAU - 0.04 } else { sweep };
                        let start = if circle {
                            PI * 1.5 - 0.02
                        } else if outside {
                            FRAC_PI_2 + turn * 0.5
                        } else {
                            PI * 1.5 - turn * 0.5
                        };
                        let stretch = if aspect.is_finite() { aspect.clamp(0., 10.) } else { 0.2 };
                        let inner = if pour {
                            adjustment(warp, "adj2", if outside { 0.5 } else { 0.25 }, 0., 0.99)
                        } else {
                            1. - (turn * stretch).clamp(0.08, 0.6)
                        };
                        let arc = if pour && let Some(angle) = warp.adj_value("adj1") {
                            // The start guide is a polar angle increasing clockwise from the right.
                            let from_right = (angle.rem_euclid(21_600_000) as f32 / 60_000.).to_radians();
                            let sweep = if circle {
                                let from_left = (from_right - PI).abs();
                                if from_left < 1e-5 { TAU - 0.04 } else { 2. * (PI - from_left) }
                            } else if outside {
                                (PI - 2. * from_right).rem_euclid(TAU)
                            } else {
                                (PI - 2. * (PI - from_right)).rem_euclid(TAU)
                            };
                            let start = if outside { -from_right } else { from_right - PI };
                            Some((start, if outside { -sweep } else { sweep }))
                        } else {
                            None
                        };
                        let (start, sweep) = arc.unwrap_or((start, if outside { -turn } else { turn }));
                        Bend::Arc { start, sweep, inner, outside }
                    }
                    "textButton" | "textButtonPour" => {
                        let scale = if preset.ends_with("Pour") { adjustment(warp, "adj2", 0.5, 0.4, 0.99) } else { 0.66 };
                        let start = warp.adj_value("adj1").or_else(|| warp.adj_value("adj")).unwrap_or(10_800_000);
                        let angle = ((start.rem_euclid(21_600_000) - 10_800_000) as f32 / 60_000.).to_radians().abs().min(FRAC_PI_2);
                        Bend::Button { start: PI - angle, sweep: -PI + 2. * angle, inner: scale }
                    }
                    _ => return None,
                };
                return Some(Self { frame, bend });
            }
        };
        Some(Self { frame, bend: Bend::Vertical(profile) })
    }

    pub fn map(&self, u: f32, v: f32) -> (f32, f32) {
        let [u, v] = [u, v].map(|xyz| if xyz.is_finite() { xyz } else { 0. });
        let (x, y) = match self.bend {
            Bend::Vertical(profile) => profile.map(u, v),
            Bend::Horizontal { upper, lower } => {
                let taper = lerp(upper, lower, v);
                (lerp(taper, 1. - taper, u), v)
            }
            Bend::ShiftedGuides { tilt } => {
                let shift = lerp((-tilt).max(0.), tilt.max(0.), v);
                (shift + (1. - tilt.abs()) * u, v)
            }
            Bend::Arc { start, sweep, inner, outside } => {
                let rho = if outside { lerp(1., inner, v) } else { lerp(inner, 1., v) };
                ellipse(start + sweep * u, rho)
            }
            Bend::Ring { radius, direction } => {
                let (sin, cos) = (std::f32::consts::TAU * u).sin_cos();
                (0.5 - cos * 0.5, lerp(radius, 1. - radius, v) - radius * sin * direction)
            }
            Bend::Button { start, sweep, inner } => {
                let (x, outside) = ellipse(start + sweep * u, 1.);
                let (_, middle) = ellipse(start + sweep * u, inner);
                // Bend the two curved bands toward the straight center line
                // without a step when a glyph spans that line.
                let y = if v < 0.25 {
                    lerp(outside, middle, 4. * v)
                } else if v > 0.75 {
                    lerp(1. - middle, 1. - outside, 4. * (v - 0.75))
                } else {
                    lerp(middle, 1. - middle, 2. * (v - 0.25))
                };
                (lerp(x, u, 1. - (v - 0.5).abs() * 2.), y)
            }
        };
        (self.frame.x + x * self.frame.w, self.frame.y + y * self.frame.h)
    }
}

fn lerp(first: f32, last: f32, position: f32) -> f32 {
    first + (last - first) * position
}

fn ellipse(angle: f32, radius: f32) -> (f32, f32) {
    let (sin, cos) = angle.sin_cos();
    (0.5 + radius * cos * 0.5, 0.5 - radius * sin * 0.5)
}

impl Profile {
    fn map(self, u: f32, v: f32) -> (f32, f32) {
        use std::f32::consts::{PI, TAU};
        let x = u.clamp(-1., 2.);
        let bump = 4. * x.clamp(0., 1.) * (1. - x.clamp(0., 1.));
        let height = |amount: f32| if amount > 0. { 1. - x } else { x };
        let (a, b) = match self {
            Self::Slant(k) => {
                let p = k.abs() * height(k);
                (p, 1. - k.abs() + p)
            }
            Self::Bulge(k) => {
                let pad = if k > 0. { k * (1. - (PI * x).sin()) } else { -k * (PI * x).sin() };
                (pad, 1. - pad)
            }
            Self::Wave { height, frequency, flip, shift } => {
                let phase = (x * TAU * frequency).sin();
                let y = if flip { height * phase } else { -height * phase };
                let x1 = u * (1. - shift.abs()) + shift.max(0.);
                let x2 = u * (1. - shift.abs()) + (-shift).max(0.);
                return (lerp(x1, x2, v), lerp(height + y, 1. - height + y, v));
            }
            Self::Peak { height, mode } => {
                let triangle = (2. * x - 1.).abs();
                let edge = height * triangle;
                match mode {
                    Peak::ChevronUp => (edge, 1. - height + edge),
                    Peak::ChevronDown => (height - edge, 1. - edge),
                    Peak::TriangleUp => (edge, 1.),
                    Peak::TriangleDown => (0., 1. - edge),
                }
            }
            Self::Can(k) => {
                let shift = k * bump.sqrt();
                let top = if k >= 0. { k - shift } else { -shift };
                (top, top + 1. - k.abs())
            }
            Self::Fade(k) => {
                let pad = k.abs() * height(k);
                (pad, 1. - pad)
            }
            Self::Curve(k) => {
                let y = height(k);
                // Both ends of the upper guide have horizontal control points
                // spaced by thirds. Parameterize by the horizontal position.
                let cubic = y.powi(3) + 2.25 * (1. - y).powi(2) * y + 3.75 * (1. - y) * y * y;
                (k.abs() * cubic, 1. - k.abs() * (0.375 - bump * 0.375))
            }
            Self::Cascade(k) => {
                let shorter = k.abs();
                let toward_end = if k > 0. { x } else { 1. - x };
                ((1. - toward_end) * (1. - shorter) * 0.25, lerp(1., shorter, toward_end))
            }
            Self::Stop(k) => {
                let pad = k * (1. - 3. * x.min(1. - x)).max(0.);
                (pad, 1. - pad)
            }
            Self::Upper(k) => {
                let top = if k < 0. { -k * (1. - bump * 0.5) } else { k * bump };
                (top, 1.)
            }
            Self::Lower(k) => {
                let bottom = if k < 0. { 1. + k * (1. - bump * 0.5) } else { 1. - k * bump };
                (0., bottom)
            }
            Self::Bands { amount, pairs } => {
                // Cubic and quadratic envelope groups allow different
                // compression above and below a middle band of the text.
                let (edge, separation, lower_edge) = if pairs == 1 { (0.45, 0.05, 0.55) } else { (0.3, 0.03, 0.36) };
                let lifted = lerp(edge, amount - separation, bump);
                let dropped = lerp(lower_edge, amount + separation, bump);
                let mut anchors = [(0., 0.), (edge, lifted), (lower_edge, dropped), (1., 1.), (1., 1.), (1., 1.)];
                let last = if pairs == 1 {
                    3
                } else {
                    anchors[3..].copy_from_slice(&[(0.63, 1. - dropped), (0.70, 1. - lifted), (1., 1.)]);
                    5
                };
                let index = anchors[1..last].partition_point(|&(position, _)| position <= v);
                let (first, final_) = (anchors[index], anchors[index + 1]);
                let t = (v - first.0) / (final_.0 - first.0);
                return (u, lerp(first.1, final_.1, t));
            }
        };
        (u, lerp(a, b, v))
    }
}

const WARP_SEGMENTS: usize = 1_000_000;

fn subdivide(a: Point, b: Point, c: Point, d: Point) -> ([Point; 4], [Point; 4]) {
    let middle = |p: Point, q| p.lerp(q, 0.5);
    let p = middle(a, b);
    let q = middle(b, c);
    let r = middle(c, d);
    let s = middle(p, q);
    let t = middle(q, r);
    let seam = middle(s, t);
    ([a, p, s, seam], [seam, t, r, d])
}

fn flatten_cubic(control: [Point; 4], remaining: u8, emit: &mut impl FnMut(Point) -> bool) -> bool {
    let [a, b, c, d] = control;
    if remaining == 0 || (a.lerp(d, 1. / 3.).distance_squared(b) <= 0.0025 && a.lerp(d, 2. / 3.).distance_squared(c) <= 0.0025) {
        return emit(d);
    }
    let (left, right) = subdivide(a, b, c, d);
    flatten_cubic(left, remaining - 1, emit) && flatten_cubic(right, remaining - 1, emit)
}

pub fn warp_path(path: &BezPath, src: kurbo::Rect, warp: &Warp) -> BezPath {
    if !src.is_finite() || !path.is_finite() {
        return BezPath::new();
    }
    let width = src.width().max(0.001);
    let height = src.height().max(0.001);
    let step = (width / 96.).max(0.25);
    let map = |point: Point| {
        let (x, y) = warp.map(((point.x - src.x0) / width) as f32, ((point.y - src.y0) / height) as f32);
        Point::new(f64::from(x), f64::from(y))
    };
    let mut result = BezPath::new();
    let (mut pos, mut start) = (None, None);
    for &element in path.elements() {
        if result.elements().len() >= WARP_SEGMENTS {
            return path.clone();
        }
        if let PathEl::MoveTo(next) = element {
            let point = map(next);
            if !point.is_finite() {
                return path.clone();
            }
            result.move_to(point);
            (pos, start) = (Some(next), Some(next));
            continue;
        }
        let Some(from) = pos else { continue };
        let mut previous = from;
        let mut emit = |end: Point| {
            let count = (previous.distance(end) / step).ceil().clamp(1., 256.) as usize;
            if result.elements().len() + count > WARP_SEGMENTS {
                return false;
            }
            for i in 1..=count {
                let point = map(previous.lerp(end, i as f64 / count as f64));
                if !point.is_finite() {
                    return false;
                }
                result.line_to(point);
            }
            previous = end;
            true
        };
        let (end, good) = match element {
            PathEl::LineTo(next) => (next, emit(next)),
            PathEl::QuadTo(control, next) => {
                let controls = [from, from.lerp(control, 2. / 3.), next.lerp(control, 2. / 3.), next];
                (next, flatten_cubic(controls, 10, &mut emit))
            }
            PathEl::CurveTo(one, two, next) => (next, flatten_cubic([from, one, two, next], 10, &mut emit)),
            PathEl::ClosePath => {
                let origin = start.unwrap_or(from);
                let ok = origin == from || emit(origin);
                result.close_path();
                (origin, ok)
            }
            PathEl::MoveTo(_) => continue,
        };
        if !good {
            // Render the original flat outlines if bending would exceed the
            // path limit or create an invalid output coordinate.
            return path.clone();
        }
        pos = Some(end);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{CharProps, Document, Paragraph, Revision, RevisionKind, para_block, props::TextDirection, styles::StyleSheet};

    fn warp(id: &str, frame: Rect) -> Warp {
        Warp::new(&TextWarp::new(id).expect("known preset"), frame, 0.25).expect("bend")
    }

    #[test]
    fn arch_baselines_lie_on_the_arc() {
        let frame = Rect::new(10., 20., 200., 100.);
        let up = warp("textArchUp", frame);
        let down = warp("textArchDown", frame);
        for line in [0., 0.8] {
            let mut radius = None;
            let mut previous_x = f32::NEG_INFINITY;
            for i in 0..=10 {
                let (x, y) = up.map(i as f32 * 0.1, line);
                let size = ((x - 110.) / 100.).hypot((y - 70.) / 50.);
                assert!(x > previous_x && y <= 70.001);
                let first: &mut f32 = radius.get_or_insert(size);
                assert!((size - *first).abs() < 0.001);
                previous_x = x;
            }
        }
        assert!((up.map(0.5, 0.).1 - 20.).abs() < 0.001);
        assert!(down.map(0.5, 1.).1 > 119.);
    }

    #[test]
    fn legacy_font_effects_are_drawn_as_text_effects() {
        let ink = Rgb(200, 0, 0);
        let sheet = StyleSheet::default();
        let effects = |char_props: CharProps, allow| {
            let appearance = sheet.resolve_char(None, &CharProps { size: Some(20.), ..char_props });
            run_effects(&appearance, ink, allow)
        };
        assert!(effects(CharProps::default(), true).is_none());
        let outline = effects(CharProps { outline: Some(true), ..CharProps::default() }, true).unwrap();
        assert_eq!(outline.fill, Some(TextFill::None));
        assert_eq!(outline.outline.as_ref().and_then(|rim| rim.ink.color), Some(ink));
        assert!(outline.shadow.is_none());
        let corners = [
            CharProps { shadow: Some(true), ..CharProps::default() },
            CharProps { emboss: Some(true), ..CharProps::default() },
            CharProps { engrave: Some(true), ..CharProps::default() },
        ];
        let [one, two, three] = corners.map(|flags| effects(flags, true).unwrap().shadow.unwrap().offset());
        assert!(one.0 > 0.5 && one.1 > 0.5);
        assert_eq!(one, two);
        assert!(three.0 < -0.5 && three.1 < -0.5);

        let fill = TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color: ink, transparency: 0. });
        let shape = TextEffects { fill: Some(fill.clone()), ..TextEffects::default() };
        let overlay = CharProps { text_effects: Some(Box::new(shape)), ..CharProps::default() };
        let both = CharProps { outline: Some(true), ..overlay.clone() };
        assert_eq!(effects(both.clone(), true).unwrap().fill, Some(fill));
        let review = effects(both, false).unwrap();
        assert_eq!(review.fill, Some(TextFill::None));
        assert_eq!(review.outline.and_then(|rim| rim.ink.color), Some(ink));
        assert!(effects(overlay, false).is_none());
        use kurbo::Shape as _;
        let glyph = kurbo::Rect::new(0., 0., 10., 10.).to_path(0.05);
        assert_eq!(art_layers(&glyph, &outline, ink, 1.).len(), 1);
    }

    #[test]
    fn embolden_widens_or_adds_the_outline() {
        let ink = Rgb(200, 0, 0);
        let mut ordinary = TextEffects::default();
        let mut hollow = TextEffects { fill: Some(TextFill::None), outline: Some(TextOutline::default()), ..TextEffects::default() };
        let mut clear = TextEffects { fill: Some(TextFill::None), ..TextEffects::default() };
        let mut glass = TextEffects {
            fill: Some(TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color: ink, transparency: 40. })),
            ..TextEffects::default()
        };
        let gradient = TextFill::Gradient { stops: vec![skaf_docs_model::wordart::GradStop::new(0., ink, 0.)], angle: 0. };
        let mut blended = TextEffects { fill: Some(gradient), ..TextEffects::default() };
        for effect in [&mut ordinary, &mut hollow, &mut glass, &mut blended] {
            embolden(effect, ink, 20.);
        }
        embolden(&mut clear, ink, f32::NAN);
        assert_eq!(ordinary.outline, Some(TextOutline::new(Some(ink), 20. * 0.03, 0.)));
        assert_eq!(hollow.outline.map(|rim| rim.width), Some(0.75 + 20. * 0.03));
        assert!(clear.outline.is_none());
        assert_eq!(glass.outline.map(|rim| (rim.ink.color, rim.ink.transparency, rim.width)), Some((Some(ink), 40., 20. * 0.03)));
        assert!(blended.outline.is_none());
    }

    #[test]
    fn effects_on_tracked_and_turned_text() {
        use crate::display::{DisplayOptions, Draw, InsertMark, page_display};
        let mut doc = Document::new();
        let mut view = DisplayOptions { markup: true, ..DisplayOptions::default() };
        view.revisions.addition.mark = InsertMark::Bold;
        let strokes = |doc: &Document| {
            let pages = crate::layout(doc, &mut crate::LayoutCache::new(), &crate::LayoutOptions::default());
            let mut pending = page_display(doc, &pages.pages[0], &view);
            let mut widths = Vec::new();
            while let Some(command) = pending.pop() {
                match command {
                    Draw::Turned { items, .. } => pending.extend(items),
                    Draw::Art { fx, .. } => widths.extend(fx.outline.map(|rim| rim.width)),
                    _ => {}
                }
            }
            widths
        };
        doc.revisions.push(Revision { kind: RevisionKind::Insert, author: "Ada".into(), move_name: None, timing: From::from((String::new(), None)) });
        for (content, props, turn, expected) in [
            (
                "Inserted",
                CharProps { outline: Some(true), size: Some(20.), ins: Some(0), ..CharProps::default() },
                TextDirection::Horizontal,
                vec![0.5 + 20. * 0.03],
            ),
            (
                "WordArt",
                CharProps {
                    size: Some(20.),
                    text_effects: Some(Box::new(TextEffects { outline: Some(TextOutline::default()), ..TextEffects::default() })),
                    ..CharProps::default()
                },
                TextDirection::Down,
                vec![0.75],
            ),
            (
                "日本語",
                CharProps {
                    size: Some(20.),
                    text_effects: Some(Box::new(TextEffects { outline: Some(TextOutline::default()), ..TextEffects::default() })),
                    ..CharProps::default()
                },
                TextDirection::Down,
                vec![],
            ),
        ] {
            doc.last_section.text_direction = turn;
            doc.body = vec![para_block(Paragraph::with_text(content, props))];
            assert_eq!(strokes(&doc), expected, "{content}");
        }
    }

    #[test]
    fn flat_and_unknown_warps_draw_flat() {
        let frame = Rect::new(0., 0., 100., 50.);
        let mut plain = TextWarp::new("textPlain").unwrap();
        assert!(Warp::new(&plain, frame, 0.2).is_none());
        plain.preset = "unrecognized".into();
        assert!(Warp::new(&plain, frame, 0.2).is_none());
        let mut skew = TextWarp::new("textSlantUp").unwrap();
        skew.set_adj("adj", i64::MAX);
        let shape = Warp::new(&skew, frame, f32::NAN).unwrap();
        for (u, v) in [(0., 0.), (1., 1.), (f32::NAN, 0.5)] {
            let (x, y) = shape.map(u, v);
            assert!((0. ..=100.).contains(&x) && (0. ..=50.).contains(&y));
        }
    }

    #[test]
    fn can_fade_and_ring_use_their_frame_guides() {
        let frame = Rect::new(0., 0., 200., 100.);
        let up = warp("textCanUp", frame);
        assert!(up.map(0., 0.).1 > 14.);
        assert!(up.map(0.5, 0.).1.abs() < 0.001);
        let fade = warp("textFadeDown", frame);
        assert_eq!(fade.map(0., 0.), (0., 0.));
        assert!((fade.map(0., 1.).0 - 66.666).abs() < 0.01);
        let inner = warp("textRingInside", frame);
        let outer = warp("textRingOutside", frame);
        assert!(inner.map(0.25, 0.).1 < outer.map(0.25, 0.).1);
    }

    #[test]
    fn drawingml_presets_have_finite_continuous_guide_geometry() {
        use skaf_docs_model::wordart::WARP_PRESETS;
        let canvas = Rect::new(5., 10., 200., 100.);
        for preset in WARP_PRESETS {
            if matches!(preset, "textNoShape" | "textPlain") {
                continue;
            }
            let bend = warp(preset, canvas);
            for col in 0..=8 {
                let x = col as f32 / 8.;
                let top = bend.map(x, 0.);
                let bottom = bend.map(x, 1.);
                assert!([top.0, top.1, bottom.0, bottom.1].into_iter().all(f32::is_finite), "{preset}");
                let above = bend.map(x, 0.5 - 1e-5);
                let below = bend.map(x, 0.5 + 1e-5);
                assert!((above.0 - below.0).hypot(above.1 - below.1) < 0.1, "{preset}");
            }
        }
        let mut skew = TextWarp::new("textPlain").unwrap();
        skew.set_adj("adj", 70_000);
        let tilted = Warp::new(&skew, canvas, 0.25).unwrap();
        assert_eq!(tilted.map(0., 0.).0, canvas.x);
        assert!((tilted.map(1., 1.).0 - canvas.right()).abs() < 0.001);
    }

    #[test]
    fn effect_layers_share_outlines_by_geometry() {
        use skaf_docs_model::effects::Glow;
        let body = kurbo::Rect::new(0., 0., 12., 20.).to_path(0.05);
        let appearance =
            TextEffects { glow: Some(Glow::new(Rgb(0, 0, 255), 20., 25.)), outline: Some(TextOutline::default()), ..TextEffects::default() };
        let out = art_layers(&body, &appearance, Rgb::BLACK, 1.);
        assert!(out.len() > 3);
        assert!(out.iter().all(|layer| Arc::ptr_eq(&out[0].path, &layer.path)));
    }
}
