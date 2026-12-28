//! A picture in a visible signature, where the signer's name would be large (Acrobat: Configure
//! Signature Appearance ▸ Draw or Image, and typed signatures). Drawn as Fill & Sign draws its
//! signatures: ink smoothed and stroked with round ends, typed outlines filled with the non-zero
//! winding rule, images with their alpha as a soft mask.

use std::{fmt::Write, sync::Arc};

use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

use crate::SignError;

/// Bounds the content stream a graphic from settings or an agent can produce. A typed name in
/// the script font stays under 262,144 points.
const MAX_POINTS: usize = 300_000;
/// Image limits: a side and the whole picture (the UI keeps signature images under 4 MP).
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 1 << 24;

#[derive(Clone, PartialEq)]
pub enum Graphic {
    /// Drawn strokes, y up, in units where the drawing pad is 1 wide (as Fill & Sign saves them).
    Strokes(Vec<Vec<[f64; 2]>>),
    /// Closed outlines, y up, filled with the non-zero winding rule: a typed signature in the script font.
    Outlines(Vec<Vec<[f64; 2]>>),
    /// Straight (not premultiplied) RGBA pixels, rows from the top.
    Image { width: u32, height: u32, rgba: Arc<Vec<u8>> },
}

/// Sizes only: a graphic can hold megabytes of pixels or points.
impl std::fmt::Debug for Graphic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, unit, paths) = match self {
            Self::Strokes(paths) => ("Strokes", "strokes", paths),
            Self::Outlines(paths) => ("Outlines", "contours", paths),
            Self::Image { width, height, rgba } => return write!(f, "Image({width}x{height}, {} bytes)", rgba.len()),
        };
        let points: usize = paths.iter().map(Vec::len).sum();
        write!(f, "{kind}({} {unit}, {points} points)", paths.len())
    }
}

fn bad(why: &str) -> SignError {
    SignError::Pdf(format!("the signature graphic {why}"))
}

type Point = [f64; 2];

#[derive(Clone, Copy)]
struct Extent {
    left: Point,
    right: Point,
}

impl Extent {
    fn of(points: impl IntoIterator<Item = Point>) -> Result<Self, SignError> {
        let mut points = points.into_iter();
        let first = points.next().ok_or_else(|| bad("is empty"))?;
        let mut extent = Self { left: first, right: first };
        extent.include(first)?;
        for point in points {
            extent.include(point)?;
        }
        (0..2).all(|axis| (extent.right[axis] - extent.left[axis]).is_finite()).then_some(extent).ok_or_else(|| bad("is too large"))
    }

    fn include(&mut self, [x, y]: Point) -> Result<(), SignError> {
        if !(x.is_finite() && y.is_finite()) {
            return Err(bad("has a point that isn't a number"));
        }
        self.left = [self.left[0].min(x), self.left[1].min(y)];
        self.right = [self.right[0].max(x), self.right[1].max(y)];
        Ok(())
    }

    fn scale_to(self, [x, y, w, h]: [f64; 4]) -> Placement {
        let span = [self.right[0] - self.left[0], self.right[1] - self.left[1]];
        let scale = (w / span[0].max(1e-9)).min(h / span[1].max(1e-9));
        let origin = [x + (w - span[0] * scale) / 2.0, y + (h - span[1] * scale) / 2.0];
        Placement { scale, origin, from: self.left }
    }
}

struct Placement {
    scale: f64,
    origin: Point,
    from: Point,
}

impl Placement {
    fn coordinate(&self, [x, y]: Point) -> Point {
        [self.origin[0] + (x - self.from[0]) * self.scale, self.origin[1] + (y - self.from[1]) * self.scale]
    }

    fn emit(&self, out: &mut String, point: Point, operator: &str) {
        let [x, y] = self.coordinate(point);
        let _ = writeln!(out, "{} {} {operator}", crate::pdf::fmt(x), crate::pdf::fmt(y));
    }
}

/// Consecutive Hermite segments with Catmull-Rom tangents, expressed as Bézier controls.
/// Missing neighbors at endpoints are the endpoints themselves.
fn curves(points: &[Point]) -> impl Iterator<Item = [Point; 3]> + '_ {
    points.windows(2).enumerate().map(move |(i, edge)| {
        let [p, q] = [edge[0], edge[1]];
        let before = points[i.saturating_sub(1)];
        let after = points.get(i + 2).copied().unwrap_or(q);
        [[p[0] + (q[0] - before[0]) / 6.0, p[1] + (q[1] - before[1]) / 6.0], [q[0] - (after[0] - p[0]) / 6.0, q[1] - (after[1] - p[1]) / 6.0], q]
    })
}

impl Graphic {
    /// Check the graphic and draw it into the appearance's `[x, y, w, h]` area.
    pub(crate) fn draw(&self, doc: &mut Document, area: [f64; 4]) -> Result<(String, Option<ObjRef>), SignError> {
        let n = crate::pdf::fmt;
        match self {
            Graphic::Strokes(strokes) => {
                check_count(strokes)?;
                let points = strokes.iter().flatten().copied();
                let control = strokes.iter().flat_map(|stroke| curves(stroke)).flat_map(|[p, q, _]| [p, q]);
                let extent = Extent::of(points.chain(control))?;
                let width = (extent.scale_to(area).scale * 0.01).clamp(0.3, 4.0);
                let [x, y, w, h] = area;
                let place = extent.scale_to([x + width / 2.0, y + width / 2.0, (w - width).max(0.0), (h - width).max(0.0)]);
                let mut pdf = format!("q 0 G {} w 1 J 1 j\n", n(width));
                for stroke in strokes {
                    let Some(&start) = stroke.first() else { continue };
                    place.emit(&mut pdf, start, "m");
                    if stroke.len() == 1 {
                        place.emit(&mut pdf, start, "l");
                    }
                    for segment in curves(stroke) {
                        let [[a, b], [c, d], [x, y]] = segment.map(|p| place.coordinate(p));
                        let _ = writeln!(pdf, "{} {} {} {} {} {} c", n(a), n(b), n(c), n(d), n(x), n(y));
                    }
                    pdf.push_str("S\n");
                }
                pdf.push_str("Q\n");
                Ok((pdf, None))
            }
            Graphic::Outlines(contours) => {
                let closed = || contours.iter().filter(|c| c.len() > 2);
                if closed().next().is_none() {
                    return Err(bad("has no outline that encloses anything"));
                }
                check_count(contours)?;
                let placement = Extent::of(closed().flatten().copied())?.scale_to(area);
                let mut pdf = String::from("q 0 g\n");
                for contour in closed() {
                    for (i, point) in contour.iter().copied().enumerate() {
                        placement.emit(&mut pdf, point, if i == 0 { "m" } else { "l" });
                    }
                    pdf.push_str("h\n");
                }
                pdf.push_str("f\nQ\n");
                Ok((pdf, None))
            }
            Graphic::Image { width, height, rgba } => {
                let (width, height) = (*width, *height);
                let pixels = u64::from(width) * u64::from(height);
                if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) || pixels > MAX_PIXELS {
                    return Err(bad(&format!("image is {width} x {height} pixels; at most {MAX_SIDE} per side and 16 megapixels")));
                }
                if rgba.len() as u64 != pixels * 4 {
                    return Err(bad("image's pixels don't match its size"));
                }
                let [w, h] = [f64::from(width), f64::from(height)];
                let placement = Extent { left: [0.0, 0.0], right: [w, h] }.scale_to(area);
                let [x, y] = placement.origin;
                let scale = placement.scale;
                let image = image_xobject(doc, width, height, rgba);
                Ok((format!("q {} 0 0 {} {} {} cm /Im1 Do Q\n", n(w * scale), n(h * scale), n(x), n(y)), Some(image)))
            }
        }
    }
}

fn check_count(paths: &[Vec<Point>]) -> Result<(), SignError> {
    let points = paths.iter().map(Vec::len).sum::<usize>();
    if points > MAX_POINTS {
        return Err(bad(&format!("has {points} points; at most {MAX_POINTS}")));
    }
    Ok(())
}

fn image_xobject(doc: &mut Document, width: u32, height: u32, rgba: &[u8]) -> ObjRef {
    let dict = |space: &str| {
        [
            (b"Type".as_slice(), Object::name("XObject")),
            (b"Subtype", Object::name("Image")),
            (b"Width", Object::Int(i64::from(width))),
            (b"Height", Object::Int(i64::from(height))),
            (b"ColorSpace", Object::name(space)),
            (b"BitsPerComponent", Object::Int(8)),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_vec(), value))
        .collect::<Dict>()
    };
    let pixels = rgba.as_chunks::<4>().0;
    let mut rgb = Vec::with_capacity(pixels.len() * 3);
    let mut transparent = false;
    for &[r, g, b, alpha] in pixels {
        rgb.extend_from_slice(&[r, g, b]);
        transparent |= alpha != 255;
    }
    let mut image = dict("DeviceRGB");
    if transparent {
        let alpha: Vec<u8> = pixels.iter().map(|pixel| pixel[3]).collect();
        let mask = doc.add(Object::Stream(Stream::flate(dict("DeviceGray"), &alpha)));
        image.set(b"SMask".to_vec(), Object::Ref(mask));
    }
    doc.add(Object::Stream(Stream::flate(image, &rgb)))
}
