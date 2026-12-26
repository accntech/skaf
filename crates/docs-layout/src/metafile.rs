//! Shared picture crop and pen calculations for display and export.

/// Maximum density of dash and gap segments on a single path.
pub const MAX_METAFILE_DASHES: f64 = 100_000.0;

/// Left, top, right and bottom crop fractions, with negative and invalid sides cleared.
pub fn crop_sides(crop: [f32; 4]) -> [f32; 4] {
    crop.map(|side| if side > 0.0 && side.is_finite() { side } else { 0.0 })
}

/// Visible source rectangle as left, top, width and height fractions.
pub fn crop_window(crop: [f32; 4]) -> [f64; 4] {
    skaf_docs_metafile::crop_window(crop_sides(crop))
}

pub fn metafile_miter_limit(limit: f32) -> f32 {
    match limit {
        n if n >= 1.0 && n.is_finite() => n,
        _ => 10.0,
    }
}

/// Validate the pattern before allocating it. A hairline pen uses device-pixel units.
pub fn metafile_dashes(dash: &[f32], cosmetic: bool, pixel: f64, length: f64) -> Option<Vec<f64>> {
    if dash.is_empty() || !pixel.is_finite() || pixel <= 0.0 || !length.is_finite() {
        return None;
    }

    let mut shortest = f64::INFINITY;
    for &part in dash {
        if !part.is_finite() || part < 0.0 {
            return None;
        }
        if part != 0.0 {
            shortest = shortest.min(f64::from(part));
        }
    }
    let scale = if cosmetic { pixel / shortest } else { 1.0 };
    let points = || dash.iter().map(|&part| f64::from(part) * scale);
    let period: f64 = points().sum();
    if !period.is_finite() || period < pixel || (length.max(0.0) / period) * dash.len() as f64 > MAX_METAFILE_DASHES {
        return None;
    }
    Some(points().collect())
}

/// Average of straight RGBA pixels, weighting each color channel by alpha.
pub fn metafile_average_color(px: &[u8]) -> [u8; 4] {
    let (pixels, _) = px.as_chunks::<4>();
    let mut sums = [0u64; 4];
    for &[r, g, b, a] in pixels {
        let alpha = u64::from(a);
        sums[0] += u64::from(r) * alpha;
        sums[1] += u64::from(g) * alpha;
        sums[2] += u64::from(b) * alpha;
        sums[3] += alpha;
    }
    let [red, green, blue, alpha] = sums;
    if alpha == 0 {
        return [0; 4];
    }
    [(red / alpha) as u8, (green / alpha) as u8, (blue / alpha) as u8, (alpha / pixels.len() as u64) as u8]
}
