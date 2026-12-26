//! Signal conversions for the CICP paths in the image codecs.
//!
//! PQ follows SMPTE ST 2084. HLG follows ARIB STD-B67 and ITU-R BT.2100.

pub const REFERENCE_WHITE_NITS: f64 = 203.0;
pub const PQ_PEAK_NITS: f64 = 10_000.0;

const PQ_LIGHT_EXPONENT: f32 = 2610.0 / 16384.0;
const PQ_SIGNAL_EXPONENT: f32 = 2523.0 / 32.0;
const PQ_OFFSET: f32 = 3424.0 / 4096.0;
const PQ_NUMERATOR: f32 = 2413.0 / 128.0;
const PQ_DENOMINATOR: f32 = 2392.0 / 128.0;

const HLG_LOG_SCALE: f32 = 0.178_832_77;
const HLG_LOG_OFFSET: f32 = 1.0 - 4.0 * HLG_LOG_SCALE;
const HLG_SIGNAL_OFFSET: f32 = 0.559_910_7;

/// Decodes a PQ signal to display light relative to 10,000 cd/m².
pub fn pq_eotf(signal: f32) -> f32 {
    let root = signal.max(0.0).powf(PQ_SIGNAL_EXPONENT.recip());
    let contrast = (root - PQ_OFFSET).max(0.0);
    let divisor = PQ_NUMERATOR - PQ_DENOMINATOR * root;
    (contrast / divisor).powf(PQ_LIGHT_EXPONENT.recip())
}

/// Encodes display light relative to reference white. Invalid light encodes as black.
pub fn linear_to_pq(light: f32) -> f32 {
    let nits = if light.is_finite() {
        light.max(0.0) * REFERENCE_WHITE_NITS as f32
    } else {
        0.0
    };
    let normalized = (nits / PQ_PEAK_NITS as f32).min(1.0);
    let power = normalized.powf(PQ_LIGHT_EXPONENT);
    let numerator = PQ_OFFSET + PQ_NUMERATOR * power;
    let denominator = 1.0 + PQ_DENOMINATOR * power;
    (numerator / denominator).powf(PQ_SIGNAL_EXPONENT)
}

/// Encodes relative scene light as HLG.
pub fn hlg_oetf(light: f32) -> f32 {
    if light <= 1.0 / 12.0 {
        (light.max(0.0) * 3.0).sqrt()
    } else {
        let log_input = light * 12.0 - HLG_LOG_OFFSET;
        log_input.ln() * HLG_LOG_SCALE + HLG_SIGNAL_OFFSET
    }
}

/// Decodes an HLG signal to relative scene light.
pub fn hlg_inverse_oetf(signal: f32) -> f32 {
    if signal <= 0.5 {
        return signal.powi(2) / 3.0;
    }
    let logarithm = (signal - HLG_SIGNAL_OFFSET) / HLG_LOG_SCALE;
    (logarithm.exp() + HLG_LOG_OFFSET) / 12.0
}
