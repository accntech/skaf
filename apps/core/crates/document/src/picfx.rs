//! Convert stored picture adjustments into a byte transfer curve and opacity.

use serde::{Deserialize, Serialize};

/// DrawingML measures unity as 100,000.
pub const FX_MAX: i32 = 100_000;
const UNITS: f64 = FX_MAX as f64;
const MID: f64 = 127.5;
const IDENTITY: [u8; 256] = {
    let mut ramp = [0; 256];
    let mut i = 0;
    while i < ramp.len() {
        ramp[i] = i as u8;
        i += 1;
    }
    ramp
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(default)]
pub struct PicFx {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft_edge_emu: Option<u32>,

    pub bright: i32,
    pub contrast: i32,
    pub transparency: i32,
}

const MAX_SOFT_EDGE_EMU: u32 = (crate::effects::MAX_SOFT_EDGE * units::EMU_PER_PT) as u32;

fn correction(value: i32) -> i32 {
    value.clamp(-FX_MAX, FX_MAX)
}

fn fraction(value: i32) -> f64 {
    f64::from(correction(value)) / UNITS
}

fn encode(fraction: f64) -> i32 {
    (fraction * UNITS).round().clamp(-UNITS, UNITS) as i32
}

fn tone(sample: f64) -> u8 {
    sample.round().clamp(0.0, 255.0) as u8
}

impl PicFx {
    pub fn new(bright: i32, contrast: i32, transparency: i32) -> Self {
        Self { bright, contrast, transparency, soft_edge_emu: None }.clamped()
    }

    /// Preserve the DrawingML soft-edge radius in English Metric Units.
    pub fn with_soft_edge_emu(mut self, radius: i64) -> Self {
        self.soft_edge_emu = (radius > 0).then(|| radius.min(i64::from(MAX_SOFT_EDGE_EMU)) as u32);
        self
    }

    pub fn clamped(mut self) -> Self {
        self.bright = correction(self.bright);
        self.contrast = correction(self.contrast);
        self.transparency = self.transparency.clamp(0, FX_MAX);
        self.soft_edge_emu = self.soft_edge_emu.filter(|radius| *radius > 0).map(|radius| radius.min(MAX_SOFT_EDGE_EMU));
        self
    }

    pub fn is_identity(&self) -> bool {
        !self.changes_pixels() && self.transparency == 0 && self.soft_edge_emu.is_none()
    }

    pub fn changes_pixels(&self) -> bool {
        (self.bright, self.contrast) != (0, 0)
    }

    pub fn opacity(&self) -> f32 {
        let transparent = self.transparency.clamp(0, FX_MAX) as f32;
        1.0 - transparent / FX_MAX as f32
    }

    /// Convert VML's gain and black level into DrawingML's correction units.
    pub fn from_vml(gain: f64, blacklevel: f64) -> Self {
        let slope = if gain.is_finite() { gain.clamp(0.0, 1_000_000.0) } else { 1.0 };
        let black = if blacklevel.is_finite() { blacklevel.clamp(-0.5, 0.5) } else { 0.0 };
        let contrast = if slope > 1.0 { 1.0 - slope.recip() } else { slope - 1.0 };
        Self::new(encode(black * 2.0), encode(contrast), 0)
    }

    pub fn to_vml(&self) -> (f64, f64) {
        (self.contrast_slope(), fraction(self.bright) / 2.0)
    }

    fn contrast_slope(&self) -> f64 {
        let contrast = fraction(self.contrast);
        if contrast > 0.0 { (1.0 - contrast).max(1.0 / 255.0).recip().min(255.0) } else { 1.0 + contrast }
    }

    /// One lookup per color channel gives the same result for color and gray
    /// inputs. Contrast works around the midpoint. Brightness is split evenly
    /// around that step, so the slope affects half of the brightness shift.
    pub fn table(&self) -> [u8; 256] {
        if !self.changes_pixels() {
            return IDENTITY;
        }
        match correction(self.bright) {
            value if value == -FX_MAX => [0; 256],
            FX_MAX => [255; 256],
            _ => {
                let slope = self.contrast_slope();
                let shift = MID * fraction(self.bright) * (1.0 + slope);
                if slope == 0.0 {
                    return [tone(MID + shift); 256];
                }
                std::array::from_fn(|n| tone((n as f64 - MID) * slope + MID + shift))
            }
        }
    }

    /// Apply the curve to straight RGBA. Alpha and an incomplete final pixel
    /// stay untouched. Transparency is applied by the drawing backend.
    pub fn apply_rgba(&self, bytes: &mut [u8]) {
        if bytes.len() < 4 || !self.changes_pixels() {
            return;
        }
        let curve = self.table();
        // Only complete RGBA pixels participate. Alpha stays in the source buffer.
        for [r, g, b, _] in bytes.as_chunks_mut::<4>().0 {
            [r, g, b].into_iter().for_each(|component| *component = curve[usize::from(*component)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FX_MAX, IDENTITY, PicFx};

    #[test]
    fn points_from_the_office_reference_curves() {
        let washout = PicFx::from_vml(19661.0 / 65536.0, 22938.0 / 65536.0);
        let adjust = |bright, contrast| PicFx::new(bright, contrast, 0);
        for (fx, samples) in [
            (washout, [205, 244, 255]),
            (adjust(20_000, 0), [51, 179, 255]),
            (adjust(0, 80_000), [0, 130, 255]),
            (adjust(-40_000, 40_000), [0, 0, 203]),
            (adjust(80_000, -80_000), [224, 249, 255]),
            (adjust(40_000, -40_000), [132, 209, 255]),
        ] {
            let mapped = fx.table();
            for (index, reference) in [(0, samples[0]), (128, samples[1]), (255, samples[2])] {
                assert!(mapped[index].abs_diff(reference) <= 2);
            }
        }
        let saturate = adjust(0, FX_MAX).table();
        assert_eq!([saturate[0], saturate[127], saturate[128], saturate[255]], [0, 0, 255, 255]);
    }

    #[test]
    fn drawing_opacity_and_pixel_transfers_stay_separate() {
        let mut pixels = [255, 0, 0, 77, 0, 128, 255, 255, 1, 2];
        PicFx::new(80_000, -80_000, 0).apply_rgba(&mut pixels);
        assert_eq!(pixels, [255, 224, 224, 77, 224, 250, 255, 255, 1, 2]);
        let opacity_only = PicFx::new(0, 0, 25_000);
        assert_eq!(opacity_only.opacity(), 0.75);
        assert_eq!(opacity_only.table(), IDENTITY);
        assert!(!opacity_only.changes_pixels());
        opacity_only.apply_rgba(&mut pixels);
        assert_eq!(pixels, [255, 224, 224, 77, 224, 250, 255, 255, 1, 2]);
    }

    #[test]
    fn unusual_vml_inputs_and_integer_limits_stay_in_range() {
        let black = PicFx::from_vml(1.0, 0.2);
        let gain = PicFx::from_vml(2.0, 0.0);
        assert_eq!(black, PicFx::new(40_000, 0, 0));
        assert_eq!(gain, PicFx::new(0, 50_000, 0));
        assert_eq!(gain.to_vml(), (2.0, 0.0));
        let washout = PicFx::from_vml(19661.0 / 65536.0, 22938.0 / 65536.0);
        assert!((washout.bright - 70_000).abs() <= 2 && (washout.contrast + 70_000).abs() <= 2);
        assert!(PicFx::from_vml(1.0, 0.0).is_identity());
        for (slope, black) in [(f64::NAN, f64::INFINITY), (-1e30, 1e30), (1e300, -7.0), (0.0, 0.0)] {
            let fx = PicFx::from_vml(slope, black);
            assert_eq!(fx, fx.clamped());
            assert_eq!(fx.table(), fx.clamped().table());
        }
        for extreme in [i32::MIN, -100_001, 0, 100_001, i32::MAX] {
            let fx = PicFx { bright: extreme, contrast: extreme, transparency: extreme, soft_edge_emu: None };
            assert_eq!(fx.table(), fx.clamped().table());
            assert!((0.0..=1.0).contains(&fx.opacity()));
            let mut pixel = [1, 2, 3, 4];
            fx.apply_rgba(&mut pixel);
            assert_eq!(pixel[3], 4);
        }
    }
}
