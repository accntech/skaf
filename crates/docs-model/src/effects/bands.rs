use super::{bounded, finite};

/// Composite successive copies of the silhouette to approximate a blur.
/// Each pair contains an outward expansion and the opacity of that layer.
pub fn bands(from: f32, to: f32, opacity: f32) -> Vec<(f32, f32)> {
    let target = bounded(opacity, 1.0);
    if target == 0.0 {
        return Vec::new();
    }
    let start = finite(from, 0.0).clamp(-1000.0, 1000.0);
    let end = finite(to, 0.0).clamp(-1000.0, 1000.0);
    let length = (end - start).max(0.0);
    if length < 0.25 {
        return vec![((start + end) / 2.0, target)];
    }

    let samples = ((length / 1.5).ceil() as usize).clamp(3, 12);
    let mut layers = Vec::with_capacity(samples);
    let mut remaining = 1.0;
    for ordinal in 1..=samples {
        let sample = ordinal as f32;
        let position = end - length * (sample - 0.5) / samples as f32;
        let next = 1.0 - target * sample / samples as f32;
        let added = 1.0 - next / remaining;
        layers.push((position, added.clamp(0.0, 1.0)));
        remaining = next;
    }
    layers
}
