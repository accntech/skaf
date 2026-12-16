//! Structural similarity on BT.601 luminance. The Wang et al. index uses
//! an 11-pixel Gaussian window with sigma 1.5 and constants for 8-bit samples.
use super::regions::Raster;

const WINDOW: usize = 11;
const BAND: usize = 64;
type Moments = [f64; 5];

/// Returns the mean score over the windows wholly inside two equally
/// sized RGBA images. Small images use one equally weighted window.
pub fn structural_similarity(a: (&[u8], u32, u32), b: (&[u8], u32, u32)) -> Option<f64> {
    let (a, b) = (Raster::checked(a)?, Raster::checked(b)?);
    if (a.width, a.height) != (b.width, b.height) {
        return None;
    }
    if a.bytes == b.bytes {
        return Some(1.0);
    }
    if a.width < WINDOW || a.height < WINDOW {
        let count = (a.bytes.len() / 4) as f64;
        let accum = luma(a.bytes).zip(luma(b.bytes)).fold([0.0; 5], |mut accum, (x, y)| {
            let (x, y) = (f64::from(x), f64::from(y));
            add_weighted(&mut accum, 1.0, (x, y));
            accum
        });
        return Some(index_of(accum.map(|total| total / count)));
    }

    let weights = kernel();
    let columns = a.width - WINDOW + 1;
    let rows = a.height - WINDOW + 1;
    let mut score = 0.0;
    // A vertical strip has a fixed working set even for very wide pages.
    // Applying the vertical weights first lets horizontal windows share
    // their weighted columns without storing a whole image of moments.
    let mut ring = [[[0u8; 2]; BAND + WINDOW - 1]; WINDOW];
    let mut vertically_weighted = [[0.0; 5]; BAND + WINDOW - 1];
    for start in (0..columns).step_by(BAND) {
        let width = BAND.min(columns - start);
        let span = width + WINDOW - 1;
        for y in 0..a.height {
            let slots = &mut ring[y % WINDOW][..span];
            let a = &a.row(y)[start..start + span];
            let b = &b.row(y)[start..start + span];
            for ((slot, p), q) in slots.iter_mut().zip(a).zip(b) {
                *slot = [pixel_luma(p), pixel_luma(q)];
            }
            if y + 1 < WINDOW {
                continue;
            }
            let anchors = &mut vertically_weighted[..span];
            anchors.fill([0.0; 5]);
            for (dy, weight) in weights.into_iter().enumerate() {
                let samples = &ring[(y + 1 - WINDOW + dy) % WINDOW][..span];
                for (moments, &[x, z]) in anchors.iter_mut().zip(samples) {
                    add_weighted(moments, weight, (f64::from(x), f64::from(z)));
                }
            }
            for window in anchors.windows(WINDOW) {
                let mut moments = [0.0; 5];
                for (&weight, column) in weights.iter().zip(window) {
                    for (dst, src) in moments.iter_mut().zip(column) {
                        *dst += weight * src;
                    }
                }
                score += index_of(moments);
            }
        }
    }
    Some(score / (columns * rows) as f64)
}

fn pixel_luma(&[r, g, b, _]: &[u8; 4]) -> u8 {
    (f64::from(r) * 0.299 + f64::from(g) * 0.587 + f64::from(b) * 0.114).round() as u8
}

fn luma(rgba: &[u8]) -> impl Iterator<Item = u8> + '_ {
    rgba.as_chunks::<4>().0.iter().map(pixel_luma)
}

fn kernel() -> [f64; WINDOW] {
    let weights: [f64; WINDOW] = std::array::from_fn(|i| (-((i as f64 - 5.0) / 1.5).powi(2) / 2.0).exp());
    let mass: f64 = weights.iter().sum();
    weights.map(|term| term / mass)
}

fn add_weighted(m: &mut Moments, weight: f64, (x, y): (f64, f64)) {
    m[0] += weight * x;
    m[1] += weight * y;
    m[2] += weight * (x * x);
    m[3] += weight * (y * y);
    m[4] += weight * (x * y);
}

fn index_of([x, y, xx, yy, xy]: Moments) -> f64 {
    const C1: f64 = 6.5025;
    const C2: f64 = 58.5225;
    let light = (2.0 * x * y + C1) / (x * x + y * y + C1);
    let detail = (2.0 * (xy - x * y) + C2) / ((xx - x * x) + (yy - y * y) + C2);
    light * detail
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `w` × `h` RGBA picture with detail everywhere, each pixel moved by `noise(i)`.
    fn picture(w: u32, h: u32, noise: impl Fn(usize) -> i16) -> Vec<u8> {
        (0..(w * h) as usize)
            .flat_map(|i| {
                let (x, y) = (i % w as usize, i / w as usize);
                let v = ((x * 7 + y * 13) % 200) as i16 + 28 + noise(i);
                let v = v.clamp(0, 255) as u8;
                [v, v, v, 255]
            })
            .collect()
    }

    #[test]
    fn identical_pictures_score_highest_and_more_damage_scores_lower() {
        for (w, h) in [(40, 30), (5, 7)] {
            let a = picture(w, h, |_| 0);
            let same = structural_similarity((&a, w, h), (&a, w, h)).unwrap_or(0.0);
            let flip = |amp: i16| move |i: usize| if i.is_multiple_of(2) { amp } else { -amp };
            let light = picture(w, h, flip(4));
            let heavy = picture(w, h, flip(40));
            let light = structural_similarity((&a, w, h), (&light, w, h)).unwrap_or(1.0);
            let heavy = structural_similarity((&a, w, h), (&heavy, w, h)).unwrap_or(1.0);
            assert!(same > light && light > heavy, "{w}x{h}: {same} {light} {heavy}");
        }
    }

    #[test]
    fn windowed_score_matches_each_full_window() {
        let (w, h) = (BAND + 14, 18);
        let a = picture(w as u32, h as u32, |_| 0);
        let b = picture(w as u32, h as u32, |i| ((i * 7) % 19) as i16 - 9);
        let k = kernel();
        let mut expected = 0.0;
        for y in 0..=h - WINDOW {
            for x in 0..=w - WINDOW {
                let mut moments = [0.0; 5];
                for (dy, ky) in k.iter().enumerate() {
                    for (dx, kx) in k.iter().enumerate() {
                        let start = ((y + dy) * w + x + dx) * 4;
                        let p = luma(&a[start..start + 4]).sum::<u8>();
                        let q = luma(&b[start..start + 4]).sum::<u8>();
                        add_weighted(&mut moments, ky * kx, (f64::from(p), f64::from(q)));
                    }
                }
                expected += index_of(moments);
            }
        }
        expected /= ((w - WINDOW + 1) * (h - WINDOW + 1)) as f64;
        let got = structural_similarity((&a, w as u32, h as u32), (&b, w as u32, h as u32)).unwrap_or(0.0);
        assert!((got - expected).abs() < 1e-12, "{got} != {expected}");
    }

    #[test]
    fn pictures_that_cannot_be_compared_have_no_score() {
        let a = picture(20, 20, |_| 0);
        assert_eq!(structural_similarity((&a, 20, 20), (&a, 20, 19)), None, "sizes differ");
        assert_eq!(structural_similarity((&a, 20, 20), (&a[..40], 20, 20)), None, "buffer short");
        assert_eq!(structural_similarity((&[], 0, 0), (&[], 0, 0)), None, "empty");
        assert_eq!(structural_similarity((&a, u32::MAX, u32::MAX), (&a, u32::MAX, u32::MAX)), None, "absurd size");
    }
}
