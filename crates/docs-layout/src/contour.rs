//! Exclusions for objects whose text wrapping follows a polygon or image opacity.

use std::collections::{
    HashMap,
    hash_map::{DefaultHasher, Entry},
};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use skaf_docs_geom::{Rect, finite, picture};
use skaf_docs_model::{
    para::{Float, InlineObject, Wrap},
    wrap::{ALPHA_GRID, MAX_WRAP_POINTS, alpha_outline, shape_outline},
};

type Point = (f32, f32);

/// Polygon coordinates are relative to the exclusion rectangle's origin.
#[derive(Clone, PartialEq)]
pub struct Contour {
    vertices: Vec<Point>,
    clearance: [f32; 3],
    allow_gaps: bool,
    fingerprint: u64,
}

impl std::fmt::Debug for Contour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Contour#")?;
        write!(f, "{:x}", self.fingerprint)
    }
}

impl Contour {
    pub fn new(points: &[Point], side: f32, above: f32, below: f32, through: bool) -> Option<(Rect, Self)> {
        let mut vertices = Vec::new();
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut top = f32::INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        for &(x, y) in points {
            if !(x.is_finite() && y.is_finite()) {
                continue;
            }
            vertices.push((x, y));
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
            if vertices.len() >= MAX_WRAP_POINTS {
                break;
            }
        }
        if vertices.len() < 3 {
            return None;
        }

        let clearance = [side, above, below].map(|n| finite(n).clamp(0., 1584.));
        let [side, above, below] = clearance;
        let [x, y, width, height] = [left - side, top - above, (right - left) + side * 2., (bottom - top) + above + below];
        if ![x, y, width, height].into_iter().all(f32::is_finite) {
            return None;
        }
        let rect = Rect::new(x, y, width, height);
        for (x, y) in &mut vertices {
            *x -= rect.x;
            *y -= rect.y;
        }
        Some((rect, Self::from_relative(vertices, clearance, through)))
    }

    fn hash_header(count: usize, clearance: [f32; 3], allow_gaps: bool) -> DefaultHasher {
        let mut key = DefaultHasher::new();
        count.hash(&mut key);
        clearance.map(f32::to_bits).hash(&mut key);
        allow_gaps.hash(&mut key);
        key
    }

    fn from_relative(vertices: Vec<Point>, clearance: [f32; 3], allow_gaps: bool) -> Self {
        let mut key = Self::hash_header(vertices.len(), clearance, allow_gaps);
        for &(x, y) in &vertices {
            [x.to_bits(), y.to_bits()].hash(&mut key);
        }
        Self { vertices, clearance, allow_gaps, fingerprint: key.finish() }
    }

    pub fn mirrored(&self, width: f32) -> Self {
        let Self { vertices, clearance, allow_gaps, .. } = self;
        // Transform each point and hash its transformed coordinates together.
        let mut key = Self::hash_header(vertices.len(), *clearance, *allow_gaps);
        let vertices = vertices
            .iter()
            .map(|&(x, y)| {
                let x = width - x;
                [x.to_bits(), y.to_bits()].hash(&mut key);
                (x, y)
            })
            .collect();
        Self { vertices, clearance: *clearance, allow_gaps: *allow_gaps, fingerprint: key.finish() }
    }

    pub(crate) fn band_edges(&self, origin_y: f32) -> impl Iterator<Item = (f32, f32)> + '_ {
        let [_, above, below] = self.clearance;
        self.vertices.iter().map(move |&(_, y)| (origin_y + (y - above), origin_y + (y + below)))
    }

    /// Horizontal projection of the intersection of this contour and a line band.
    pub fn occupied(&self, top: f32, bottom: f32) -> Vec<Point> {
        let [side, above, below] = self.clearance;
        let from_y = top - below;
        let to_y = bottom + above;
        if !(from_y.is_finite() && to_y.is_finite() && from_y <= to_y) {
            return Vec::new();
        }
        let mut ranges = Vec::new();
        let mut lower = Vec::new();
        let mut upper = Vec::new();
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        for (start, finish) in self.vertices.iter().copied().zip(self.vertices.iter().copied().cycle().skip(1)) {
            let ((x0, y0), (x1, y1)) = if start.1 <= finish.1 { (start, finish) } else { (finish, start) };
            if y1 < from_y || y0 > to_y {
                continue;
            }

            let dx = f64::from(x1) - f64::from(x0);
            let dy = f64::from(y1) - f64::from(y0);
            let intersect = |y: f32| (f64::from(x0) + dx * ((f64::from(y) - f64::from(y0)) / dy)) as f32;
            let (a, b) = if dy < 1e-6 { (x0, x1) } else { (intersect(from_y.max(y0)), intersect(to_y.min(y1))) };
            let projected = (a.min(b), a.max(b));
            if self.allow_gaps {
                ranges.push(projected);
                // Use a half-open edge interval so a shared vertex is counted once.
                if y0 <= from_y && from_y < y1 {
                    lower.push(intersect(from_y));
                }
                if y0 <= to_y && to_y < y1 {
                    upper.push(intersect(to_y));
                }
            } else {
                left = left.min(projected.0);
                right = right.max(projected.1);
            }
        }

        if !self.allow_gaps {
            return if left <= right { vec![(left - side, right + side)] } else { Vec::new() };
        }
        for mut crossings in [lower, upper] {
            crossings.sort_unstable_by(f32::total_cmp);
            ranges.extend(crossings.as_chunks::<2>().0.iter().map(|&[left, right]| (left, right)));
        }
        merge_projection(ranges, side)
    }
}

fn merge_projection(mut ranges: Vec<Point>, clearance: f32) -> Vec<Point> {
    ranges.sort_unstable_by(|lhs, rhs| f32::total_cmp(&lhs.0, &rhs.0));
    let mut written = 0;
    for index in 0..ranges.len() {
        let (a, b) = ranges[index];
        let band = (a - clearance, b + clearance);
        if written > 0 && band.0 <= ranges[written - 1].1 + 0.01 {
            ranges[written - 1].1 = ranges[written - 1].1.max(band.1);
        } else {
            ranges[written] = band;
            written += 1;
        }
    }
    ranges.truncate(written);
    ranges
}

pub fn wrap_outline(
    object: &InlineObject,
    (width, height): (f32, f32),
    picture: impl FnOnce(&str, [f32; 4]) -> Option<Arc<Vec<Point>>>,
) -> Option<Arc<Vec<Point>>> {
    let (_, _, anchor) = object.frame()?;
    match anchor.wrap {
        Wrap::Tight | Wrap::Through => {}
        _ => return None,
    }
    if let Some(path) = &anchor.wrap_polygon {
        return Some(Arc::new(path.unit()));
    }
    let path = match object {
        InlineObject::Image { media, crop, .. } => return picture(media, *crop),
        InlineObject::Shape { kind, extra, .. } => shape_outline(*kind, width, height, extra.corner),
        _ => None,
    };
    path.map(Arc::new)
}

pub fn contour_area(frame: Rect, anchor: &Float, outline: &[Point]) -> Option<(Rect, Contour)> {
    let transform = anchor.spin();
    let center_x = frame.x + frame.w * 0.5;
    let center_y = frame.y + frame.h * 0.5;
    let vertices: Vec<_> = outline
        .iter()
        .take(MAX_WRAP_POINTS)
        .map(|&(u, v)| transform.apply(center_x, center_y, frame.x + frame.w * u, frame.y + frame.h * v))
        .collect();
    Contour::new(&vertices, anchor.dist, anchor.dist_top, anchor.dist_bottom, anchor.wrap == Wrap::Through)
}

const MAX_PICTURE_SIDE: u32 = 8192;
pub(crate) const MAX_DECODED_PIXELS: u64 = 1 << 28;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OverBudget;

enum AlphaState {
    Charged(u64),
    Read { cost: u64, raster: Option<AlphaRaster> },
    Refused,
}

/// Cache entries borrow identity from document media, which outlive this layout pass.
#[derive(Default)]
pub(crate) struct Alphas {
    pictures: HashMap<(usize, usize), AlphaState>,
    pub(crate) decoded: u64,
}

fn storage_key(bytes: &[u8]) -> (usize, usize) {
    (bytes.as_ptr() as usize, bytes.len())
}

impl Alphas {
    pub(crate) fn outline(&mut self, bytes: &[u8], crop: [f32; 4]) -> Result<Option<Vec<Point>>, OverBudget> {
        let known = match self.pictures.entry(storage_key(bytes)) {
            Entry::Occupied(cell) => cell.into_mut(),
            Entry::Vacant(cell) => cell.insert(AlphaState::Charged(0)),
        };
        let reserved = match known {
            AlphaState::Refused => return Err(OverBudget),
            AlphaState::Read { raster, .. } => return Ok(raster.as_ref().and_then(|image| image.trace(crop))),
            AlphaState::Charged(amount) => *amount,
        };
        let attempt = alpha_header(bytes);
        let cost = attempt.as_ref().map_or(0, |image| u64::from(image.width) * u64::from(image.height));
        if reserved == 0 && !spend(&mut self.decoded, cost) {
            *known = AlphaState::Refused;
            return Err(OverBudget);
        }
        let raster = attempt.and_then(|image| image.decode(skaf_docs_geom::MAX_DECODED_BYTES).ok()).map(AlphaRaster::from_image);
        let answer = raster.as_ref().and_then(|image| image.trace(crop));
        *known = AlphaState::Read { cost: reserved.max(cost), raster };
        Ok(answer)
    }

    pub(crate) fn cost(&self, bytes: &[u8]) -> u64 {
        match self.pictures.get(&storage_key(bytes)) {
            Some(AlphaState::Charged(cost) | AlphaState::Read { cost, .. }) => *cost,
            _ => 0,
        }
    }

    pub(crate) fn charge(&mut self, bytes: &[u8], cost: u64) -> Result<(), OverBudget> {
        match self.pictures.entry(storage_key(bytes)) {
            Entry::Vacant(cell) if cost != 0 => {
                if spend(&mut self.decoded, cost) {
                    cell.insert(AlphaState::Charged(cost));
                } else {
                    cell.insert(AlphaState::Refused);
                    return Err(OverBudget);
                }
            }
            Entry::Occupied(cell) if matches!(cell.get(), AlphaState::Refused) => return Err(OverBudget),
            _ => {}
        }
        Ok(())
    }
}

fn spend(total: &mut u64, cost: u64) -> bool {
    let Some(next) = total.checked_add(cost).filter(|&n| n <= MAX_DECODED_PIXELS) else { return false };
    *total = next;
    true
}

fn alpha_header(bytes: &[u8]) -> Option<picture::Probe<'_>> {
    let header = picture::probe(bytes).ok()?;
    (header.width <= MAX_PICTURE_SIDE && header.height <= MAX_PICTURE_SIDE && header.has_alpha()).then_some(header)
}

struct AlphaRaster {
    dimensions: [u32; 2],
    pixels: Vec<u8>,
}

impl AlphaRaster {
    fn from_image(image: image::DynamicImage) -> Self {
        let rgba = image.into_rgba8();
        let dimensions = [rgba.width(), rgba.height()];
        let pixels = rgba.as_raw().as_chunks::<4>().0.iter().map(|p| p[3]).collect();
        Self { dimensions, pixels }
    }

    fn trace(&self, crop: [f32; 4]) -> Option<Vec<Point>> {
        let [x, y, w, h] = crate::crop_window(crop);
        let mut axes = [SampleAxis::new(self.dimensions[0], x, w)?, SampleAxis::new(self.dimensions[1], y, h)?];
        let span = axes.iter().map(|a| a.past - a.first).max()?;
        let cell = span.div_ceil(ALPHA_GRID as u32);
        let step = (cell / 8).max(1) as usize;
        for axis in &mut axes {
            axis.count = (axis.past - axis.first).div_ceil(cell);
        }
        let [horizontal, vertical] = axes;
        let stride = self.dimensions[0] as usize;
        let opaque = |i: usize, j: usize| {
            let rows = vertical.samples(j as u32, cell);
            let columns = horizontal.samples(i as u32, cell);
            rows.step_by(step).any(|row| {
                let start = row as usize * stride;
                columns.clone().step_by(step).any(|column| self.pixels[start + column as usize] >= 128)
            })
        };
        let outline = alpha_outline(horizontal.count as usize, vertical.count as usize, opaque)?;
        Some(outline.into_iter().map(|(x, y)| (horizontal.unit(x, cell), vertical.unit(y, cell))).collect())
    }
}

struct SampleAxis {
    first: u32,
    past: u32,
    origin: f64,
    length: f64,
    count: u32,
}

impl SampleAxis {
    fn new(pixels: u32, start: f64, span: f64) -> Option<Self> {
        let scale = f64::from(pixels);
        let origin = start * scale;
        let length = span * scale;
        let first = (origin.floor() as u32).min(pixels);
        let past = (((start + span) * scale).ceil() as u32).min(pixels);
        (first < past && length > 0.).then_some(Self { first, past, origin, length, count: 0 })
    }

    fn samples(&self, index: u32, cell: u32) -> std::ops::Range<u32> {
        let from = self.first + index * cell;
        from..(from + cell).min(self.past)
    }

    fn unit(&self, grid: f32, cell: u32) -> f32 {
        let pixel = f64::from(self.first) + f64::from(grid) * f64::from(self.count * cell);
        ((pixel - self.origin) / self.length).clamp(0., 1.) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_band_clips_slanted_edges_and_applies_the_correct_padding() {
        let diamond = [(40., 0.), (80., 40.), (40., 80.), (0., 40.)];
        let (area, polygon) = Contour::new(&diamond, 5., 3., 7., false).unwrap();
        assert_eq!(area, Rect::new(-5., -3., 90., 90.));
        assert_eq!(polygon.occupied(0., 10.), [(30., 60.)]);
        assert_eq!(polygon.occupied(40., 50.), [(0., 90.)]);
        assert!(polygon.occupied(91., 110.).is_empty());
    }

    #[test]
    fn through_wrapping_preserves_holes_between_projected_edges() {
        let outline = [(0., 0.), (20., 0.), (20., 50.), (70., 50.), (70., 0.), (100., 0.), (100., 70.), (0., 70.)];
        let (_, polygon) = Contour::new(&outline, 0., 0., 0., true).unwrap();
        assert_eq!(polygon.occupied(20., 25.), [(0., 20.), (70., 100.)]);
        assert_eq!(polygon.occupied(49., 50.), [(0., 100.)]);
        assert_eq!(polygon.mirrored(100.).occupied(20., 25.), [(0., 30.), (80., 100.)]);
        let (_, tight) = Contour::new(&outline, 2., 0., 0., false).unwrap();
        assert_eq!(tight.occupied(20., 25.), [(0., 104.)]);
    }

    #[test]
    fn malformed_geometry_does_not_create_invalid_exclusions() {
        let points = [(f32::MAX, 0.), (f32::MIN, 1.), (10., 10.)];
        assert!(Contour::new(&points, 0., 0., 0., false).is_none());
        assert!(Contour::new(&[(0., 0.), (f32::INFINITY, 1.), (10., 10.)], 0., 0., 0., false).is_none());
        let (_, valid) = Contour::new(&[(0., 0.), (20., 20.), (0., 40.)], 0., 0., 0., false).unwrap();
        assert!(valid.occupied(f32::NAN, 0.).is_empty());
        assert!(valid.occupied(21., 20.).is_empty());
    }

    fn rgba_bytes(w: u32, h: u32, alpha: impl Fn(u32, u32) -> bool) -> Vec<u8> {
        let image = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([10, 20, 30, if alpha(x, y) { 255 } else { 0 }]));
        picture::encode_format(&image.into(), image::ImageFormat::Png).unwrap()
    }

    #[test]
    fn image_crop_uses_pixel_edges_for_the_visible_partial_cell() {
        let mut cache = Alphas::default();
        let bytes = rgba_bytes(10, 10, |x, y| x == 2 && y < 5);
        let projection = cache.outline(&bytes, [0.25, 0., 0.45, 0.]).unwrap().unwrap();
        let right = projection.iter().map(|p| p.0).fold(0., f32::max);
        assert!((right - 1. / 6.).abs() < 0.0001);
        assert_eq!(cache.decoded, 100);
        assert!(cache.outline(&bytes, [0.5, 0., 0., 0.]).unwrap().is_none());
        assert_eq!(cache.decoded, 100);
    }

    #[test]
    fn crop_keeps_fractional_slivers_and_clamps_the_last_sampling_cell() {
        let mut cache = Alphas::default();
        let bytes = rgba_bytes(100, 100, |x, y| x >= 50 && y >= 50);
        for (crop, axis) in [([0.6, 0., 0.6, 0.], 1), ([0.6, 0., 0.398, 0.], 1), ([0., 0.6, 0., 0.6], 0)] {
            let polygon = cache.outline(&bytes, crop).unwrap().unwrap();
            assert!(polygon.iter().all(|&(x, y)| [x, y][axis] > 0.4 && (0. ..=1.).contains(&x) && (0. ..=1.).contains(&y)));
        }
        let alt = rgba_bytes(100, 20, |x, y| (70..100).contains(&x) && y < 10);
        let polygon = cache.outline(&alt, [0.7, 0., 0., 0.]).unwrap().unwrap();
        assert!(polygon.iter().any(|p| p.0 < 1e-6));
        assert!(polygon.iter().any(|p| p.0 > 1. - 1e-6));
    }

    #[test]
    fn alpha_budget_accounts_for_cached_outlines_and_ignores_opaque_images() {
        let mut cache = Alphas::default();
        let disc = rgba_bytes(64, 64, |x, y| (x as i32 - 32).pow(2) + (y as i32 - 32).pow(2) <= 18 * 18);
        cache.charge(&disc, 4096).unwrap();
        let polygon = cache.outline(&disc, [0.; 4]).unwrap().unwrap();
        assert!((8..=skaf_docs_model::wrap::MAX_DERIVED_POINTS).contains(&polygon.len()));
        assert!(polygon.iter().all(|&(x, y)| (0.17..0.84).contains(&x) && (0.17..0.84).contains(&y)));
        assert_eq!(cache.decoded, 4096);
        let opaque = picture::encode_format(&image::RgbImage::new(4, 4).into(), image::ImageFormat::Png).unwrap();
        assert!(cache.outline(&opaque, [0.; 4]).unwrap().is_none());
        assert!(cache.outline(b"not image bytes", [0.; 4]).unwrap().is_none());
        assert_eq!(cache.decoded, 4096);
    }
}
