//! HLG display luminance adjustment used by image decoding and encoding.

pub mod hlg {
    pub const REFERENCE_PEAK_NITS: f64 = 1000.0;
    const BT2020_RED: f32 = 0.2627;
    const BT2020_BLUE: f32 = 0.0593;
    const BT2020_LUMA: [f32; 3] = [BT2020_RED, 1.0 - BT2020_RED - BT2020_BLUE, BT2020_BLUE];

    /// Display transform from ITU-R BT.2100 with the BT.2390 extension for peak luminance.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Ootf {
        coefficients: [f32; 3],
        powers: [f32; 2],
    }

    impl Ootf {
        pub fn new(peak_nits: f64) -> Self {
            Self::with_weights(peak_nits, BT2020_LUMA)
        }

        pub fn with_weights(peak_nits: f64, coefficients: [f32; 3]) -> Self {
            let peak = if peak_nits > 0.0 {
                peak_nits.min(10_000.0)
            } else {
                REFERENCE_PEAK_NITS
            };
            // Subtract logarithms to keep the result defined even for subnormal peaks.
            let relative_stops = peak.log2() - REFERENCE_PEAK_NITS.log2();
            let gamma = 1.2 * 1.111_f64.powf(relative_stops);
            Self {
                coefficients,
                powers: [
                    (gamma - 1.0) as f32,
                    channel(((1.0 - gamma) / gamma) as f32),
                ],
            }
        }

        pub fn apply(&self, scene_light: [f32; 3]) -> [f32; 3] {
            self.adjust(scene_light, self.powers[0])
        }

        pub fn apply_inverse(&self, display_light: [f32; 3]) -> [f32; 3] {
            self.adjust(display_light, self.powers[1])
        }

        fn adjust(&self, rgb: [f32; 3], power: f32) -> [f32; 3] {
            let bounded = rgb.map(channel);
            let [red, green, blue] = std::array::from_fn(|i| bounded[i] * self.coefficients[i]);
            let luminance = red + green + blue;
            if luminance > 0.0 {
                let scale = luminance.powf(power);
                bounded.map(|value| channel(value * scale))
            } else {
                [0.0; 3]
            }
        }
    }

    fn channel(value: f32) -> f32 {
        match value.classify() {
            std::num::FpCategory::Nan => 0.0,
            std::num::FpCategory::Infinite => f32::MAX.copysign(value),
            _ => value,
        }
    }
}
