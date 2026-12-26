//! Compute image memory requirements from dimensions before reserving any pixel buffers. Raster
//! generation and picture import have separate limits.

/// Default ceiling of 512 MiB for an RGBA8 decode, matching the image decoder's allocation budget.
pub const MAX_DECODED_BYTES: u64 = 512 * 1024 * 1024;

/// Allow 100 million pixels per rendered page. At four bytes per pixel this reserves at most 400 MB
/// for the raster.
pub const MAX_RASTER_PIXELS: u64 = 100_000_000;

fn area(w: u32, h: u32) -> u64 {
    u64::from(w) * u64::from(h)
}

fn fits(w: u32, h: u32, limit: u64) -> bool {
    w != 0 && h != 0 && area(w, h) <= limit
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "The scale is between zero and one and the result is clamped to the original dimension."
)]
fn scaled_side(side: u32, scale: f64) -> u32 {
    (f64::from(side) * scale).max(1.0).min(f64::from(side)) as u32
}

/// Return the RGBA8 storage size in bytes, or `None` if it would exceed `u64`.
pub fn rgba_bytes(w: u32, h: u32) -> Option<u64> {
    area(w, h).checked_mul(4)
}

/// Reject empty rasters and check the cost of one four-channel byte buffer.
pub fn rgba_fits(w: u32, h: u32, budget: u64) -> bool {
    fits(w, h, budget / 4)
}

/// Reserve space for two live RGBA8 buffers while converting or premultiplying a picture. Use
/// [`decode_peak_fits`] when the decoder's native representation has a different size.
pub fn decode_fits(w: u32, h: u32, budget: u64) -> bool {
    fits(w, h, budget / 8)
}

/// Check both stages of conversion against a byte limit. Each pixel needs `native` bytes of source
/// storage plus four for RGBA8. Premultiplication later needs eight. Charge the larger peak,
/// including 16-bit and floating-point sources.
pub fn decode_peak_fits(w: u32, h: u32, native: u64, budget: u64) -> bool {
    native.checked_add(4).is_some_and(|bytes_per_pixel| fits(w, h, budget / bytes_per_pixel.max(8)))
}

/// Scale both dimensions together to meet the pixel limit. A zero limit or side is treated as one,
/// and rounding cannot empty a thin image.
pub fn fit_pixels(w: u32, h: u32, max_pixels: u64) -> (u32, u32) {
    let (w, h) = (w.max(1), h.max(1));
    let budget = max_pixels.max(1);
    let total = area(w, h);
    if total <= budget {
        return (w, h);
    }

    #[expect(clippy::cast_precision_loss, reason = "The exact integer budget is enforced after approximating the scale.")]
    let scale = (budget as f64 / total as f64).sqrt();
    let (width, height) = (scaled_side(w, scale), scaled_side(h, scale));

    // Floor and clamp both sides to keep thin rasters nonempty. When a side reaches one
    // pixel, cap the other side using the exact integer budget.
    if area(width, height) <= budget {
        return (width, height);
    }
    if width >= height {
        let cap = u32::try_from(budget / u64::from(height)).unwrap_or(u32::MAX);
        (width.min(cap.max(1)), height)
    } else {
        let cap = u32::try_from(budget / u64::from(width)).unwrap_or(u32::MAX);
        (width, height.min(cap.max(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_buffer_sizes_and_one_byte_short() {
        for (x, y) in [(16, 8), (27, 41), (1, 1), (89_000, 2)] {
            let count = u64::from(x) * u64::from(y);
            assert_eq!(rgba_bytes(x, y), Some(count * 4));
            for (check, bytes) in [(rgba_fits as fn(u32, u32, u64) -> bool, 4), (decode_fits, 8)] {
                assert!(check(x, y, count * bytes));
                assert!(!check(x, y, count * bytes - 1));
                assert!(!check(0, y, u64::MAX));
                assert!(!check(x, 0, u64::MAX));
            }
        }
    }

    #[test]
    fn charge_both_native_pixels_and_conversion_storage() {
        for (channels, stride) in [(1, 8), (4, 8), (8, 12), (16, 20)] {
            let threshold = stride * 128;
            assert!(!decode_peak_fits(16, 8, channels, threshold - 1));
            assert!(decode_peak_fits(16, 8, channels, threshold));
        }
        assert!(!decode_peak_fits(1, 1, u64::MAX, u64::MAX));
        assert!(!decode_peak_fits(u32::MAX, u32::MAX, u64::MAX, u64::MAX));
        assert_eq!(rgba_bytes(u32::MAX, u32::MAX), None);
    }

    #[test]
    fn constrained_sizes_respect_area_even_for_one_pixel_strips() {
        assert_eq!(fit_pixels(612, 792, MAX_RASTER_PIXELS), (612, 792));
        assert_eq!(fit_pixels(16_000, 16_000, 1_000_000), (1_000, 1_000));
        assert_eq!(fit_pixels(0, 5, 10), (1, 5));
        for (width, height) in [(1, 16_000), (16_000, 1), (u32::MAX, u32::MAX), (0, 0), (7, 121)] {
            for limit in [0, 1, 100, 3_000_000, u64::MAX] {
                let (x, y) = fit_pixels(width, height, limit);
                assert!((1..=width.max(1)).contains(&x));
                assert!((1..=height.max(1)).contains(&y));
                assert!(u64::from(x) * u64::from(y) <= limit.max(1));
            }
        }
    }
}
