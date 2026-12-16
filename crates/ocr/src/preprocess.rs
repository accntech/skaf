//! Optional scan cleanup. Every geometric operation supplies the transform
//! that maps its output pixel coordinates back to the input.
use crate::{MAX_PIXELS, MAX_SIDE, OcrError, OcrImage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreprocessOptions {
    pub auto_rotate: bool,
    pub deskew: bool,
    pub denoise: bool,
    pub binarize: bool,
}
impl PreprocessOptions {
    pub fn any(&self) -> bool {
        self.denoise || self.binarize || self.auto_rotate || self.deskew
    }
}
#[derive(Debug)]
pub struct Preprocessed {
    pub image: OcrImage,
    pub inverse_transform: InverseTransform,
    pub dpi: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InverseTransform([f64; 6]);
impl InverseTransform {
    pub fn identity() -> Self {
        Self::scale(1.)
    }
    fn scale(factor: f64) -> Self {
        Self([factor, 0., 0., factor, 0., 0.])
    }
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (x * a + y * c + e, x * b + y * d + f)
    }
    fn after(self, next: Self) -> Self {
        let [a, b, c, d, tx, ty] = next.0;
        let [u, v, w, z, _, _] = self.0;
        let (x, y) = self.apply(tx, ty);
        Self([u * a + w * b, v * a + z * b, u * c + w * d, v * c + z * d, x, y])
    }
    pub fn map_rect(&self, rect: [f32; 4]) -> [f32; 4] {
        let [l, t, r, b] = rect.map(f64::from);
        let mut result = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for (x, y) in [(l, t), (l, b), (r, t), (r, b)] {
            let (u, v) = self.apply(x, y);
            if u.is_finite() && v.is_finite() {
                result = [result[0].min(u), result[1].min(v), result[2].max(u), result[3].max(v)];
            }
        }
        if result[0].is_finite() { result.map(|n| n.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32) } else { rect }
    }
}
fn scaled_size(w: u32, h: u32, scale: f64) -> Result<(u32, u32), OcrError> {
    let [a, b] = [w, h].map(|x| (f64::from(x) * scale).round() as u32);
    if a == 0 || b == 0 || a.max(b) > MAX_SIDE || a * b > MAX_PIXELS {
        return Err(OcrError::ImageTooLarge);
    }
    Ok((a, b))
}
fn sample(src: &OcrImage, w: u32, h: u32, map: InverseTransform) -> OcrImage {
    let mut rgba = vec![255; w as usize * h as usize * 4];
    let pixels = src.rgba.as_chunks::<4>().0;
    let stride = src.width as usize;
    for (j, row) in rgba.chunks_exact_mut(w as usize * 4).enumerate() {
        for (i, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = map.apply(i as f64 + 0.5, j as f64 + 0.5);
            if x < 0. || y < 0. || x >= f64::from(src.width) || y >= f64::from(src.height) {
                continue;
            }
            let (u, v) = ((x - 0.5).max(0.), (y - 0.5).max(0.));
            let (left, top) = (u as usize, v as usize);
            let off = top * stride + left;
            let right = usize::from(left + 1 < stride);
            let below = usize::from(top + 1 < src.height as usize) * stride;
            let (a, b) = (u.fract(), v.fract());
            if a == 0. && b == 0. {
                *pixel = pixels[off];
                continue;
            }
            for (k, out) in pixel.iter_mut().enumerate() {
                let mix = |i: usize| f64::from(pixels[i][k]) * (1. - a) + f64::from(pixels[i + right][k]) * a;
                *out = (mix(off) * (1. - b) + mix(off + below) * b).round() as u8;
            }
        }
    }
    OcrImage { width: w, height: h, rgba }
}
fn resize_bilinear(image: &OcrImage, scale: f64) -> Result<OcrImage, OcrError> {
    let (w, h) = scaled_size(image.width, image.height, scale)?;
    Ok(sample(image, w, h, InverseTransform::scale(scale.recip())))
}
pub(super) fn luma([r, g, b, _]: [u8; 4]) -> u8 {
    let value = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114;
    (value / 1000) as u8
}

fn detect_orientation(image: &OcrImage) -> u32 {
    if image.min_side() < 32 {
        return 0;
    }
    let (w, h) = (image.width as usize, image.height as usize);
    let mut rows = vec![0u64; h];
    let mut cols = vec![0u64; w];
    for (row, total) in image.rgba.as_chunks::<4>().0.chunks_exact(w).zip(&mut rows) {
        for (pixel, col) in row.iter().zip(&mut cols) {
            if luma(*pixel) < 160 {
                *total += 1;
                *col += 1;
            }
        }
    }
    let ink: u64 = rows.iter().sum();
    if ink < 40 || ink * 2 > (w * h) as u64 {
        return 0;
    }
    let strength = |v: &[u64]| v.iter().map(|x| x * x).sum::<u64>();
    let sideways = strength(&cols) > strength(&rows) * 2;
    let direction = if sideways { &cols } else { &rows };
    let mut tilt = 0.;
    let mut weight = 0.;
    for band in direction.split(|&n| n == 0).filter(|b| b.len() > 3) {
        for (i, &n) in band.iter().enumerate() {
            tilt += n as f64 * ((i as f64 + 0.5) / band.len() as f64 - 0.5);
            weight += n as f64;
        }
    }
    if sideways {
        if tilt > 0. { 1 } else { 3 }
    } else if tilt < -0.06 * weight {
        2
    } else {
        0
    }
}
fn estimate_skew(src: &OcrImage) -> Option<f64> {
    if src.min_side() < 48 {
        return None;
    }
    let (w, h) = (src.width as usize, src.height as usize);
    let step = w.max(h).div_ceil(1200);
    let mut edges = Vec::new();
    let pixels = src.rgba.as_chunks::<4>().0;
    // Sample transitions, not filled areas, so paper shading and the
    // interior of large graphics do not dominate the projection.
    for y in (step..h).step_by(step) {
        for x in (0..w).step_by(step) {
            if luma(pixels[y * w + x]) < 140 && luma(pixels[(y - step) * w + x]) >= 140 {
                edges.push((x as f64 - w as f64 * 0.5, y as f64));
                if edges.len() > 120_000 {
                    return None;
                }
            }
        }
    }
    if edges.len() < 25 {
        return None;
    }
    let mut counts = vec![0u32; h + 2 * w + 2];
    let mut score = |deg: f64| {
        counts.fill(0);
        let slope = deg.to_radians().tan();
        let mut s = 0u64;
        for &(x, y) in &edges {
            let slot = &mut counts[((y - x * slope).round() + w as f64) as usize];
            s += 2 * u64::from(*slot) + 1;
            *slot += 1;
        }
        s
    };
    let zero = score(0.);
    let mut best = (0., zero);
    for quarter in -28..=28 {
        let angle = f64::from(quarter) / 4.;
        let quality = score(angle);
        if quality > best.1 {
            best = (angle, quality);
        }
    }
    (best.0.abs() >= 0.5 && best.1 > zero + zero / 10).then_some(best.0)
}
fn median(image: &mut OcrImage) {
    let width = image.width as usize;
    let height = image.height as usize;
    if width < 3 || height < 3 {
        return;
    }
    let pixels = image.rgba.as_chunks_mut::<4>().0;
    let mut rows = vec![0u8; width * 3];
    for y in 0..height {
        let start = (y % 3) * width;
        for x in 0..width {
            rows[start + x] = luma(pixels[y * width + x]);
        }
        if y < 2 {
            continue;
        }
        for x in 1..width - 1 {
            let mut box9 = [0; 9];
            for (dest, src) in box9.as_chunks_mut::<3>().0.iter_mut().zip(rows.chunks_exact(width)) {
                dest.copy_from_slice(&src[x - 1..x + 2]);
            }
            let m = *box9.select_nth_unstable(4).1;
            pixels[(y - 1) * width + x][..3].fill(m);
        }
    }
}
fn sauvola_mask(image: &OcrImage) -> Vec<bool> {
    // A moving sum and sum of squares per column is sufficient for the
    // local threshold. No page-sized integral tables are needed.
    // The eight-pixel window includes the four pixels before each
    // centre, the centre itself and the following three pixels.
    const R: usize = 4;
    let (w, h) = (image.width as usize, image.height as usize);
    let pixels = image.rgba.as_chunks::<4>().0;
    let mut cols = vec![(0i32, 0i32); w + 8];
    let mut mask = vec![false; w * h];
    let update = |cols: &mut [(i32, i32)], row: usize, sign: i32| {
        for (column, &pixel) in cols[R..R + w].iter_mut().zip(&pixels[row * w..][..w]) {
            let v = i32::from(luma(pixel));
            column.0 += sign * v;
            column.1 += sign * v * v;
        }
    };
    for y in 0..h.min(R) {
        update(&mut cols, y, 1);
    }
    let mut sums = vec![(0, 0); w];
    for (y, (scanline, out)) in pixels.chunks_exact(w).zip(mask.chunks_exact_mut(w)).enumerate() {
        if y > 0 && y + R <= h {
            update(&mut cols, y + R - 1, 1);
        }
        if y > R {
            update(&mut cols, y - R - 1, -1);
        }
        let height = (y + R).min(h) - y.saturating_sub(R);
        let (mut s, mut sq) = (0, 0);
        for &(v, p) in &cols[..7] {
            s += v;
            sq += p;
        }
        for (x, total) in sums.iter_mut().enumerate() {
            let (v, p) = cols[x + 7];
            s += v;
            sq += p;
            *total = (s, sq);
            s -= cols[x].0;
            sq -= cols[x].1;
        }
        let test = |px: [u8; 4], (s, sq): (i32, i32), n: f64| {
            let mean = f64::from(s) / n;
            let stdev = (f64::from(sq) / n - mean * mean).max(0.).sqrt();
            f64::from(luma(px)) <= mean * (1. + 0.34 * (stdev / 128. - 1.))
        };
        let left = R.min(w);
        let end = w.saturating_sub(R - 1).max(left);
        // Interior columns all have the same divisor. Separate the edge
        // calculations and loop-carried sums from the threshold operation.
        for x in 0..left {
            out[x] = test(scanline[x], sums[x], (height * w.min(x + R)) as f64);
        }
        for x in left..end {
            out[x] = test(scanline[x], sums[x], (height * 8) as f64);
        }
        for x in end..w {
            out[x] = test(scanline[x], sums[x], (height * (w - x + R)) as f64);
        }
    }
    mask
}
fn binarize(src: &mut OcrImage) {
    let mask = sauvola_mask(src);
    let (w, h) = (src.width as usize, src.height as usize);
    // Factor the square dilation into two one-dimensional passes. The
    // empty border handles the left and right edges without per-pixel tests.
    let mut vertical = vec![false; w + 2];
    let pixels = src.rgba.as_chunks_mut::<4>().0;
    for (y, row) in pixels.chunks_exact_mut(w).enumerate() {
        let start = y.saturating_sub(1) * w;
        let end = (y + 1).min(h - 1) * w;
        let center = &mask[y * w..(y + 1) * w];
        let above = &mask[start..start + w];
        let below = &mask[end..end + w];
        for x in 0..w {
            vertical[x + 1] = above[x] | center[x] | below[x];
        }
        for (px, neighbors) in row.iter_mut().zip(vertical.windows(3)) {
            let white = !(neighbors[0] | neighbors[1] | neighbors[2]);
            px[..3].fill(u8::from(white) * 255);
        }
    }
}
pub fn preprocess(mut image: OcrImage, mut source_dpi: f32, options: &PreprocessOptions) -> Result<Preprocessed, OcrError> {
    let mut map = InverseTransform::identity();
    if options.any() && source_dpi > 0. && source_dpi < 300. {
        let scale = 300. / f64::from(source_dpi);
        image = resize_bilinear(&image, scale)?;
        source_dpi = 300.;
        map = InverseTransform::scale(scale.recip());
    }
    if options.auto_rotate {
        let (w, h) = (image.width, image.height);
        let (a, b) = (f64::from(w), f64::from(h));
        let work = match detect_orientation(&image) {
            1 => Some((h, w, [0., -1., 1., 0., 0., b])),
            2 => Some((w, h, [-1., 0., 0., -1., a, b])),
            3 => Some((h, w, [0., 1., -1., 0., a, 0.])),
            _ => None,
        };
        if let Some((x, y, m)) = work {
            image = sample(&image, x, y, InverseTransform(m));
            map = map.after(InverseTransform(m));
        }
    }
    if options.deskew
        && let Some(angle) = estimate_skew(&image)
    {
        let (s, c) = angle.to_radians().sin_cos();
        let (x, y) = (f64::from(image.width) / 2., f64::from(image.height) / 2.);
        let turn = InverseTransform([c, s, -s, c, x - x * c + y * s, y - y * c - x * s]);
        image = sample(&image, image.width, image.height, turn);
        map = map.after(turn);
    }
    if options.denoise {
        median(&mut image);
    }
    if options.binarize {
        binarize(&mut image);
    }
    Ok(Preprocessed { image, inverse_transform: map, dpi: source_dpi })
}

#[cfg(test)]
fn grayscale(image: &OcrImage) -> Vec<u8> {
    image.rgba.as_chunks::<4>().0.iter().copied().map(luma).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sides under MAX_SIDE whose area passes MAX_PIXELS (9500 × 9500, 90 MP) are refused
    /// when the size is worked out, before the 360 MB buffer is allocated rather than after.
    #[test]
    fn an_upscale_over_the_area_cap_is_refused_before_allocating() {
        assert!(matches!(scaled_size(1000, 1000, 9.5), Err(OcrError::ImageTooLarge)));
        assert_eq!(scaled_size(1000, 1000, 2.0).unwrap(), (2000, 2000), "under the caps it still scales");
        assert_eq!(scaled_size(8000, 8000, 1.0).unwrap(), (8000, 8000), "exactly 64 MP is allowed");
        assert!(matches!(scaled_size(8001, 8000, 1.0), Err(OcrError::ImageTooLarge)), "one row over is not");
        assert!(matches!(scaled_size(1000, 1000, 10.5), Err(OcrError::ImageTooLarge)), "a side over MAX_SIDE");
        assert!(matches!(scaled_size(1000, 1000, 0.0), Err(OcrError::ImageTooLarge)), "a side under one pixel");
        assert!(matches!(scaled_size(1000, 1000, f64::NAN), Err(OcrError::ImageTooLarge)));
        let small = OcrImage::new(100, 100, vec![255; 100 * 100 * 4]).unwrap();
        assert!(matches!(resize_bilinear(&small, 100.5), Err(OcrError::ImageTooLarge)));
        assert_eq!(resize_bilinear(&small, 2.0).unwrap().width, 200);
    }

    fn white(w: u32, h: u32) -> OcrImage {
        OcrImage::new(w, h, vec![255; (w * h * 4) as usize]).unwrap()
    }

    /// Ink bounding box of a raster (None when blank).
    fn ink_bbox(image: &OcrImage) -> Option<[f32; 4]> {
        let gray = grayscale(image);
        let (Some(lo), Some(hi)) = (gray.iter().min(), gray.iter().max()) else { return None };
        let t = (*lo as u32 + *hi as u32) / 2;
        let (mut l, mut tp, mut r, mut b) = (u32::MAX, u32::MAX, 0u32, 0u32);
        let mut any = false;
        for (i, &g) in gray.iter().enumerate() {
            if (g as u32) >= t {
                continue;
            }
            any = true;
            let (x, y) = ((i as u32) % image.width, (i as u32) / image.width);
            l = l.min(x);
            r = r.max(x);
            tp = tp.min(y);
            b = b.max(y);
        }
        any.then_some([l as f32, tp as f32, r as f32, b as f32])
    }

    /// A horizontal line of three bottom-heavy block glyphs (L shapes) on white — the fixture
    /// for orientation detection (240 × 64 at 300 dpi).
    fn l_line() -> OcrImage {
        let (w, h) = (240u32, 64u32);
        let mut img = white(w, h);
        for gx in [20u32, 100, 180] {
            fill(&mut img, gx, 12, 12, 40);
            fill(&mut img, gx, 40, 36, 12);
        }
        img
    }

    fn fill(img: &mut OcrImage, x0: u32, y0: u32, w: u32, h: u32) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let o = ((y * img.width + x) * 4) as usize;
                if let Some(p) = img.rgba.get_mut(o..o + 3) {
                    p.copy_from_slice(&[0, 0, 0]);
                }
            }
        }
    }

    /// The same fixture pre-rotated by k quarter turns clockwise, built independently of the
    /// crate's rotation (so the test cannot pass by a shared bug).
    fn rotated(k: u32) -> OcrImage {
        let src = l_line();
        let (w, h) = (src.width as usize, src.height as usize);
        let (nw, nh) = if k.is_multiple_of(2) { (src.width, src.height) } else { (src.height, src.width) };
        let mut out = white(nw, nh);
        for (y, row) in src.rgba.chunks_exact(w * 4).enumerate() {
            for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
                if px[0] != 0 {
                    continue;
                }
                let (nx, ny) = match k {
                    1 => (h - 1 - y, x),
                    2 => (w - 1 - x, h - 1 - y),
                    3 => (y, w - 1 - x),
                    _ => (x, y),
                };
                fill(&mut out, nx as u32, ny as u32, 1, 1);
            }
        }
        out
    }

    /// A ruled fixture sheared by `degrees` (lines running downhill to the right for positive
    /// angles): four 8-px bars across a 300 × 120 page.
    fn sheared(degrees: f64) -> OcrImage {
        let (w, h) = (300u32, 120u32);
        let mut img = white(w, h);
        let slope = degrees.to_radians().tan();
        for (base, height) in [(20u32, 8u32), (45, 8), (70, 8), (95, 8)] {
            for x in 20..280u32 {
                let y = (base as f64 + (x as f64 - 150.0) * slope).round().clamp(0.0, f64::from(h - height - 1)) as u32;
                fill(&mut img, x, y, 1, height);
            }
        }
        img
    }

    /// With the four opt-in flags off and a dpi at or above 300, the raster passes through
    /// untouched and the inverse transform is exact.
    #[test]
    fn flags_off_and_adequate_dpi_is_an_identity_pass_through() {
        let src = l_line();
        let p = preprocess(src.clone(), 300.0, &PreprocessOptions::default()).unwrap();
        assert_eq!(p.image.rgba, src.rgba);
        assert_eq!(p.dpi, 300.0);
        assert_eq!(p.inverse_transform, InverseTransform::identity());
        assert_eq!(p.inverse_transform.map_rect([3.0, 7.0, 41.0, 19.0]), [3.0, 7.0, 41.0, 19.0]);
    }

    /// With a step on, a scan below 300 dpi is enlarged by 300/src first, and its boxes map
    /// back to the original raster.
    #[test]
    fn low_dpi_scans_are_upscaled_for_the_steps_and_boxes_map_back() {
        let src = white(100, 50);
        let on = PreprocessOptions { denoise: true, ..Default::default() };
        let p = preprocess(src.clone(), 150.0, &on).unwrap();
        assert_eq!((p.image.width, p.image.height), (200, 100));
        assert_eq!(p.dpi, 300.0);
        assert_eq!(p.inverse_transform.map_rect([0.0, 0.0, 200.0, 100.0]), [0.0, 0.0, 100.0, 50.0]);
        assert_eq!(p.inverse_transform.apply(2.0, 4.0), (1.0, 2.0));
        // 300 and 600 dpi are not resampled; a broken dpi is left alone.
        assert_eq!(preprocess(src.clone(), 600.0, &on).unwrap().image.width, 100);
        assert_eq!(preprocess(src, f32::NAN, &on).unwrap().image.width, 100);
    }

    /// With every step off a low-dpi render is read exactly as rendered: not resampled, with
    /// the identity as its way back. (Reading a 72 dpi scan through a 4x enlargement changed
    /// what the models read: "due: \€250" came back as "ue: ?250".)
    #[test]
    fn with_every_step_off_a_low_dpi_render_is_not_resampled() {
        let src = l_line();
        let p = preprocess(src.clone(), 72.0, &PreprocessOptions::default()).unwrap();
        assert_eq!(p.image.rgba, src.rgba);
        assert_eq!((p.image.width, p.image.height), (src.width, src.height));
        assert_eq!(p.dpi, 72.0, "the render's own resolution");
        assert_eq!(p.inverse_transform, InverseTransform::identity());
    }

    /// The upscale refuses to break the side cap.
    #[test]
    fn upscaling_respects_the_side_cap() {
        let src = white(9999, 10);
        let r = preprocess(src, 72.0, &PreprocessOptions { denoise: true, ..Default::default() });
        assert!(matches!(r, Err(OcrError::ImageTooLarge)), "upscale past the cap: {r:?}");
    }

    /// An upright page is left alone by the orientation detector.
    #[test]
    fn upright_pages_are_not_rotated() {
        let p = preprocess(l_line(), 300.0, &PreprocessOptions { auto_rotate: true, ..Default::default() }).unwrap();
        assert_eq!(p.inverse_transform, InverseTransform::identity());
    }

    /// Pages scanned at 90/180/270 are detected, turned upright, and their word boxes map back
    /// onto the scanned raster's ink.
    #[test]
    fn quarter_turns_are_detected_corrected_and_mapped_back() {
        for k in 1..=3 {
            let scanned = rotated(k);
            let p = preprocess(scanned.clone(), 300.0, &PreprocessOptions { auto_rotate: true, ..Default::default() }).unwrap();
            let corrected = ink_bbox(&p.image).unwrap_or_else(|| panic!("k={k}: the corrected page still has ink"));
            // The corrected reading is a horizontal line again: wider than tall.
            assert!(corrected[2] - corrected[0] > corrected[3] - corrected[1], "k={k}: {corrected:?}");
            // And the box maps back onto the scanned raster's own ink box.
            let back = p.inverse_transform.map_rect(corrected);
            let original = ink_bbox(&scanned).unwrap();
            for i in 0..4 {
                assert!((back[i] - original[i]).abs() <= 2.0, "k={k}: {back:?} vs {original:?}");
            }
        }
    }

    /// Images under 32 px on a side are never judged; the step is a no-op.
    #[test]
    fn tiny_images_skip_orientation() {
        let src = white(31, 31);
        let p = preprocess(src, 300.0, &PreprocessOptions { auto_rotate: true, ..Default::default() }).unwrap();
        assert_eq!(p.inverse_transform, InverseTransform::identity());
    }

    /// Blank pages are inconclusive: every step leaves them alone.
    #[test]
    fn blank_pages_are_a_noop() {
        let src = white(200, 200);
        let p = preprocess(src, 300.0, &PreprocessOptions { auto_rotate: true, deskew: true, denoise: true, binarize: true }).unwrap();
        assert_eq!(p.inverse_transform, InverseTransform::identity());
    }

    /// The skew estimator sees a 3° shear (either direction) and leaves a straight page alone.
    #[test]
    fn skew_is_estimated_and_straight_pages_are_left_alone() {
        for degrees in [3.0, -3.0] {
            let angle = estimate_skew(&sheared(degrees)).unwrap_or_else(|| panic!("{degrees}° should be found"));
            assert!((angle - degrees).abs() <= 0.5, "{degrees}°: got {angle}");
        }
        assert!(estimate_skew(&sheared(0.0)).is_none(), "a straight page is a no-op");
        assert!(estimate_skew(&l_line()).is_none(), "glyph lines without a shear are a no-op");
    }

    /// Deskew straightens ±3° lines (the vertical span tightens) and the centre maps back to
    /// itself.
    #[test]
    fn deskew_corrects_plus_and_minus_three_degrees() {
        for degrees in [3.0, -3.0] {
            let src = sheared(degrees);
            let before = ink_bbox(&src).unwrap();
            let p = preprocess(src.clone(), 300.0, &PreprocessOptions { deskew: true, ..Default::default() }).unwrap();
            let after = ink_bbox(&p.image).unwrap();
            assert!(after[3] - after[1] < before[3] - before[1], "{degrees}°: {before:?} → {after:?}");
            // The exact inverse maps the corrected centre back to the scanned centre.
            let (cx, cy) = (f64::from(src.width) / 2.0, f64::from(src.height) / 2.0);
            let (bx, by) = p.inverse_transform.apply(cx, cy);
            assert!((bx - cx).abs() < 1.0 && (by - cy).abs() < 1.0, "{degrees}°: ({bx}, {by})");
        }
    }

    /// Deskew no-ops on small images (under 64 px) — the detector is never consulted.
    #[test]
    fn small_images_skip_deskew() {
        let src = white(63, 63);
        let p = preprocess(src, 300.0, &PreprocessOptions { deskew: true, ..Default::default() }).unwrap();
        assert_eq!(p.inverse_transform, InverseTransform::identity());
    }

    /// The median filter removes isolated specks, keeps solid strokes, and never changes the
    /// dimensions.
    #[test]
    fn denoise_removes_specks_and_keeps_dimensions() {
        let mut src = white(32, 32);
        fill(&mut src, 15, 15, 1, 1); // salt
        fill(&mut src, 4, 4, 5, 5); // a solid stroke
        let p = preprocess(src, 300.0, &PreprocessOptions { denoise: true, ..Default::default() }).unwrap();
        assert_eq!((p.image.width, p.image.height), (32, 32));
        assert_eq!(p.image.byte(15.0, 15.0, 0), 255, "an isolated speck is gone");
        assert_eq!(p.image.byte(6.0, 6.0, 0), 0, "the inside of a solid block stays");
        assert_eq!(p.inverse_transform, InverseTransform::identity());
    }

    /// Sauvola keeps the polarity (dark ink stays dark, paper stays light) and the metadata.
    /// The fixture is a thin grey stroke: its windows mix ink and paper, so the local
    /// threshold separates them (a perfectly flat mid-tone area has no contrast and whitens,
    /// which is Sauvola working as designed).
    #[test]
    fn binarize_keeps_polarity_and_metadata() {
        let (w, h) = (64u32, 64u32);
        let mut src = white(w, h);
        for y in 26..30 {
            for x in 8..56 {
                let o = ((y * w + x) * 4) as usize;
                if let Some(p) = src.rgba.get_mut(o..o + 3) {
                    p.copy_from_slice(&[70, 70, 70]); // a grey scan's ink, far below paper
                }
            }
        }
        let p = preprocess(src, 300.0, &PreprocessOptions { binarize: true, ..Default::default() }).unwrap();
        assert_eq!((p.image.width, p.image.height), (w, h));
        assert_eq!(p.dpi, 300.0);
        assert_eq!(p.image.byte(30.0, 28.0, 0), 0, "ink stays dark");
        assert_eq!(p.image.byte(2.0, 2.0, 0), 255, "paper stays light");
        for px in p.image.rgba.as_chunks::<4>().0.iter() {
            assert!((px[0] == 0 || px[0] == 255) && px[0] == px[1] && px[1] == px[2], "{px:?}");
        }
    }

    /// The inverse transform composes: an upscaled, turned, deskewed page maps corrected
    /// points back inside the original raster.
    #[test]
    fn inverse_transform_maps_points_back_through_every_step() {
        let scanned = rotated(1); // a page photographed on its side
        let p = preprocess(scanned.clone(), 150.0, &PreprocessOptions { auto_rotate: true, deskew: true, ..Default::default() }).unwrap();
        let (w, h) = (f64::from(p.image.width), f64::from(p.image.height));
        for (x, y) in [(0.0, 0.0), (w - 1.0, 0.0), (0.0, h - 1.0), (w - 1.0, h - 1.0), (w / 2.0, h / 2.0)] {
            let (bx, by) = p.inverse_transform.apply(x, y);
            assert!((-2.0..=f64::from(scanned.width) + 2.0).contains(&bx), "x {x} → {bx}");
            assert!((-2.0..=f64::from(scanned.height) + 2.0).contains(&by), "y {y} → {by}");
        }
        // The scale step, alone, is exact.
        assert_eq!(InverseTransform::scale(0.5).apply(4.0, 10.0), (2.0, 5.0));
    }

    /// A realistic letter page (one line of type on white, at 300 dpi) reads as upright: the
    /// row axis bands decisively sharper than the column axis, and the near-balanced
    /// bottom-heaviness of real mixed-case text is below the 15% flip bar, so the page is left
    /// alone rather than risk flipping a good scan upside down.
    #[test]
    fn realistic_letter_pages_are_left_upright() {
        let (w, h) = (1200u32, 1650u32);
        let mut img = white(w, h);
        let mut x = 120u32;
        let base = 300u32;
        let mut seed = 7u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        while x < 1000 {
            let word = rnd() % 5 + 2;
            for _ in 0..word {
                let kind = rnd() % 4;
                let wl = rnd() % 8 + 3;
                match kind {
                    0 => fill(&mut img, x, base - 20, wl, 20), // x-height
                    1 => fill(&mut img, x, base - 34, wl, 34), // ascender
                    2 => fill(&mut img, x, base - 20, wl, 28), // descender
                    _ => {
                        fill(&mut img, x, base - 20, 2, 20);
                        fill(&mut img, x + 3, base - 14, 2, 14); // stems
                    }
                }
                x += wl + 2;
            }
            x += 12; // space
        }
        assert_eq!(detect_orientation(&img), 0);
        let p = preprocess(img, 300.0, &PreprocessOptions { auto_rotate: true, ..Default::default() }).unwrap();
        assert_eq!(p.inverse_transform, InverseTransform::identity());
    }

    /// Hostile inputs are errors or no-ops, never panics: 1×1 rasters, all-black pages, NaN
    /// boxes through the inverse map.
    #[test]
    fn hostile_inputs_never_panic() {
        let tiny = white(1, 1);
        let all = PreprocessOptions { auto_rotate: true, deskew: true, denoise: true, binarize: true };
        let p = preprocess(tiny, 300.0, &all).unwrap();
        assert_eq!((p.image.width, p.image.height), (1, 1));
        // All-black: no paper, nothing to judge.
        let mut black = white(80, 80);
        for px in black.rgba.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[0, 0, 0, 255]);
        }
        let p = preprocess(black, 300.0, &all).unwrap();
        assert_eq!(p.inverse_transform, InverseTransform::identity(), "all-black is inconclusive");
        // NaN boxes never poison downstream math: the finite corners bound the mapped box,
        // and a box with no finite corners comes back unchanged.
        let mapped = p.inverse_transform.map_rect([f32::NAN, 0.0, 5.0, 5.0]);
        assert!(mapped.iter().all(|v| v.is_finite()), "{mapped:?}");
        let unchanged = InverseTransform::identity().map_rect([f32::NAN; 4]);
        assert!(unchanged.iter().all(|v| v.is_nan()), "{unchanged:?}");
    }

    #[test]
    fn moving_threshold_matches_clipped_eight_by_eight_windows() {
        for (w, h) in [(1usize, 1usize), (2, 5), (7, 4), (9, 9), (29, 21)] {
            let mut img = white(w as u32, h as u32);
            for (i, pixel) in img.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = [(i * 37) as u8, (i * 193) as u8, (i * 11) as u8, 255];
            }
            let pixels = img.rgba.as_chunks::<4>().0;
            let mask = sauvola_mask(&img);
            for y in 0..h {
                for x in 0..w {
                    let (mut sum, mut sq, mut count) = (0., 0., 0.);
                    for row in y.saturating_sub(4)..(y + 4).min(h) {
                        for col in x.saturating_sub(4)..(x + 4).min(w) {
                            let v = f64::from(luma(pixels[row * w + col]));
                            sum += v;
                            sq += v * v;
                            count += 1.;
                        }
                    }
                    let mean = sum / count;
                    let dev = (sq / count - mean * mean).max(0.).sqrt();
                    let expected = f64::from(luma(pixels[y * w + x])) <= mean * (1. + 0.34 * (dev / 128. - 1.));
                    assert_eq!(mask[y * w + x], expected, "pixel {x},{y} on {w} by {h}");
                }
            }
        }
    }

    /// The one-pixel dilation is load-bearing, pinned with a fixture that fragments without
    /// it: a thin anti-aliased-looking stroke on a grey scan (alternating dark and light
    /// pixels) — the raw Sauvola mask drops the light runs (the local window sits on a grey
    /// page, so the threshold falls below them), while the binarized image keeps the stroke
    /// whole.
    #[test]
    fn binarize_without_the_dilation_the_stroke_fragments_and_with_it_stays_whole() {
        let (w, h) = (64u32, 64u32);
        let mut src = white(w, h);
        let set = |img: &mut OcrImage, x: u32, y: u32, v: u8| {
            let o = ((y * w + x) * 4) as usize;
            if let Some(p) = img.rgba.get_mut(o..o + 3) {
                p.copy_from_slice(&[v, v, v]);
            }
        };
        for px in src.rgba.as_chunks_mut::<4>().0.iter_mut() {
            px[..3].copy_from_slice(&[210, 210, 210]); // a grey scan's paper
        }
        // The stroke: one pixel tall, alternating dark (reads as ink) and light (an
        // anti-aliased shoulder the threshold alone drops) in runs of two.
        for x in 8..56u32 {
            let v = if (x / 2) % 2 == 0 { 110 } else { 170 };
            set(&mut src, x, 32, v);
        }
        let mask = sauvola_mask(&src);
        let at = |x: u32, y: u32| mask[y as usize * w as usize + x as usize];
        let dropped: Vec<u32> = (12..52).filter(|&x| !at(x, 32)).collect();
        assert!(!dropped.is_empty(), "without the dilation the stroke fragments: these stroke pixels fall under the threshold at {dropped:?}");
        let p = preprocess(src, 300.0, &PreprocessOptions { binarize: true, ..Default::default() }).unwrap();
        // With the dilation the stroke is whole: every position on it has ink within its
        // 8-neighbourhood.
        for x in 12..=51u32 {
            let ink_near = (-1i32..=1).any(|dy| {
                (-1i32..=1).any(|dx| {
                    let (nx, ny) = (x as i32 + dx, 32 + dy);
                    p.image.byte(f64::from(nx), f64::from(ny), 0) == 0
                })
            });
            assert!(ink_near, "the stroke is broken at x={x}");
        }
    }

    /// The deskew inverse, checked at OFF-CENTRE points (the centre maps to itself under any
    /// rotation, so it cannot catch a wrong sign): a point on a straightened line maps back
    /// onto the sheared source line, uphill and downhill.
    #[test]
    fn deskew_inverse_maps_off_centre_points_back_onto_the_source_line() {
        for degrees in [3.0, -3.0] {
            let src = sheared(degrees);
            let p = preprocess(src, 300.0, &PreprocessOptions { deskew: true, ..Default::default() }).unwrap();
            let slope = degrees.to_radians().tan();
            // The corrected first line sits at y = 20 (the fixture's base); the same ink was
            // at 20 + (x − 150)·slope in the source. Well off centre on purpose. The
            // rotation moves x a little too (it mixes in y: at most sin(5°)·40 ≈ 3.5 px
            // here), so the line is checked at the mapped x — a wrong sign still misses it
            // by ±(x−150)·slope, 6+ px at these offsets.
            for x in [30.0f64, 150.0, 270.0] {
                let (sx, sy) = p.inverse_transform.apply(x, 20.0);
                assert!((sx - x).abs() < 4.0, "{degrees}° x={x}: mapped to ({sx}, {sy})");
                let expected = 20.0 + (sx - 150.0) * slope;
                assert!((sy - expected).abs() < 2.0, "{degrees}° x={x}: ({sx}, {sy}), the source line is at {expected}");
            }
        }
    }
}
