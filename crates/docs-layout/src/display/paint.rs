//! Drawing fills in physical page coordinates. Stop offsets and opacity
//! use fractions. DrawingML input uses percentages.
use super::{Rect, Rgb};
use skaf_docs_model::{
    effects,
    fill::{Fill, GradientKind},
};

type Stop = (f32, Rgb, f32);
type Position = (f32, f32);

#[derive(PartialEq, Debug, Clone)]
pub enum Paint {
    Solid(Rgb, f32),
    Linear { p0: Position, p1: Position, stops: Vec<Stop> },
    Radial { c: Position, r: f32, stops: Vec<Stop> },
}

impl Paint {
    pub fn solid(color: Rgb) -> Self {
        Self::Solid(color, 1.)
    }

    pub fn faded(&self, opacity: f32) -> Self {
        let mut copy = self.clone();
        match &mut copy {
            Self::Solid(_, a) => *a *= opacity,
            Self::Linear { stops, .. } | Self::Radial { stops, .. } => {
                for (_, _, a) in stops {
                    *a *= opacity
                }
            }
        }
        copy
    }

    pub fn soft_bands(&self, radius: f32) -> Vec<(f32, Self)> {
        let strength = match self {
            Self::Solid(_, value) if value.is_finite() => value.clamp(0., 1.),
            _ => 1.,
        };
        effects::bands(-radius, 0., strength)
            .into_iter()
            .map(|(distance, opacity)| {
                // Each solid band's alpha already accounts for the alpha from
                // the bands underneath it.
                let layer = if let Self::Solid(color, _) = self { Self::Solid(*color, opacity) } else { self.faded(opacity) };
                (distance, layer)
            })
            .collect()
    }

    pub fn at(&self, x: f32, y: f32) -> (Rgb, f32) {
        match self {
            Self::Solid(rgb, alpha) => (*rgb, *alpha),
            Self::Radial { c: (cx, cy), r, stops } => sample(stops, (x - cx).hypot(y - cy) / r.max(1e-6)),
            Self::Linear { p0: (ax, ay), p1: (bx, by), stops } => {
                let dx = bx - ax;
                let dy = by - ay;
                let projection = (x - ax) * dx + (y - ay) * dy;
                sample(stops, projection / (dx * dx + dy * dy).max(1e-6))
            }
        }
    }
}

fn sample(colors: &[Stop], offset: f32) -> (Rgb, f32) {
    let Some((first, rest)) = colors.split_first() else { return (Rgb::BLACK, 0.) };
    let mut left = *first;
    let t = if offset.is_finite() { offset } else { 0. };
    if t <= left.0 {
        return (left.1, left.2);
    }
    for &right in rest {
        if right.0 >= t {
            let range = right.0 - left.0;
            if range.is_nan() || range <= 0. {
                return (left.1, left.2);
            }
            let fraction = (t - left.0) / range;
            let blend = |a: f32, b: f32| a + (b - a) * fraction;
            let channel = |a: u8, b: u8| blend(a.into(), b.into()).round() as u8;
            let (Rgb(r, g, b), Rgb(rr, gg, bb)) = (left.1, right.1);
            return (Rgb(channel(r, rr), channel(g, gg), channel(b, bb)), blend(left.2, right.2));
        }
        left = right;
    }
    (left.1, left.2)
}

fn endpoints(frame: Rect, degrees: f32, scaled: bool) -> (Position, Position) {
    let (mut y, mut x) = degrees.to_radians().sin_cos();
    if scaled && frame.w > 0. && frame.h > 0. {
        x /= frame.w;
        y /= frame.h
    }
    let norm = x.hypot(y);
    if norm.is_finite() && norm > 0. {
        x /= norm;
        y /= norm
    } else {
        x = 1.;
        y = 0.
    }
    let half = 0.5 * (x.abs() * frame.w + y.abs() * frame.h);
    let point = |distance: f32| (frame.x + 0.5 * frame.w + x * distance, frame.y + 0.5 * frame.h + y * distance);
    (point(-half), point(half))
}

pub fn paint_for(fill: &Fill, frame: Rect) -> Option<Paint> {
    let gradient = match fill.sanitized()? {
        Fill::Gradient(value) => value,
        Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color, transparency }) => return Some(Paint::Solid(color, 1. - transparency / 100.)),
    };
    let stops = gradient.stops.iter().map(|point| (point.pos / 100., point.ink.color, 1. - point.ink.transparency / 100.)).collect();
    Some(match gradient.kind {
        GradientKind::Path { focus: [left, top, right, bottom], .. } => {
            // The farthest corner maximizes the distance on each axis
            // independently. Only one square root is necessary.
            let axis = |start: f32, span: f32, a: f32, b: f32| {
                let near = start + span * a / 100.;
                let far = start + span - span * b / 100.;
                let middle = (near + far) * 0.5;
                (middle, (middle - start).abs().max((start + span - middle).abs()))
            };
            let (x, dx) = axis(frame.x, frame.w, left, right);
            let (y, dy) = axis(frame.y, frame.h, top, bottom);
            Paint::Radial { c: (x, y), r: dx.hypot(dy).max(0.01), stops }
        }
        GradientKind::Linear { angle, scaled } => {
            let (p0, p1) = endpoints(frame, angle, scaled);
            Paint::Linear { p0, p1, stops }
        }
    })
}

/// Page border patterns fit a whole number of marks between the endpoints.
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum PageDash {
    Dots,
    ShortGaps,
    LongGaps,
    DashDot,
    DashDotDot,
}

impl PageDash {
    fn stroke(self) -> Stroke {
        match self {
            Self::Dots => Stroke::BorderDotted,
            Self::ShortGaps => Stroke::BorderDashed,
            Self::LongGaps => Stroke::BorderDashLargeGap,
            Self::DashDot => Stroke::BorderDotDash,
            Self::DashDotDot => Stroke::BorderDotDotDash,
        }
    }
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Stroke {
    Solid,
    Dotted,
    Dashed,
    DotDash,
    DotDotDash,
    Double,
    Triple,
    Wave,
    BorderDotted,
    BorderDashed,
    BorderDashLargeGap,
    BorderDotDash,
    BorderDotDotDash,
    FittedPageDash(PageDash),
}

impl Stroke {
    /// Alternating ink and gap lengths in multiples of pen width.
    pub fn dashes(self) -> Option<&'static [f32]> {
        use Stroke::*;
        let pattern: &[f32] = match self {
            Solid | Wave | Triple | Double => return None,
            BorderDotDash => &[3., 1., 1., 1.],
            BorderDotted => &[1., 1.],
            BorderDashed => &[3., 1.],
            DotDotDash | BorderDotDotDash => &[4., 2., 1., 2., 1., 2.],
            DotDash => &[4., 2., 1., 2.],
            Dashed | BorderDashLargeGap => &[4., 2.],
            Dotted => &[1., 2.],
            FittedPageDash(pattern) => return pattern.stroke().dashes(),
        };
        Some(pattern)
    }

    /// Fit complete repeats between identical end marks on a border. Keep each
    /// dot square and share the leftover length equally among the gaps.
    pub fn dash_lengths(self, width: f32, length: f32) -> Option<Vec<f32>> {
        use Stroke::*;
        let units = self.dashes()?;
        let mut lengths: Vec<_> = units.iter().map(|v| v * width).collect();
        if matches!(self, FittedPageDash(_)) && width > 0. && length.is_finite() && length > 0. {
            let period = lengths.iter().sum::<f32>();
            let remaining = length - lengths[0];
            let repeats = (remaining / period).round().max(1.);
            let ink = lengths.iter().step_by(2).sum::<f32>();
            let gap = (remaining / repeats - ink) / (lengths.len() / 2) as f32;
            if gap >= 0.4 * width {
                for slot in lengths.iter_mut().skip(1).step_by(2) {
                    *slot = gap;
                }
            } else {
                // Short samples still need one whole pattern with ink at both ends.
                let scale = length / (period + lengths[0]);
                for slot in &mut lengths {
                    *slot *= scale;
                }
            }
        }
        Some(lengths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_stops_have_a_sharp_edge() {
        let red = Rgb(255, 0, 0);
        let blue = Rgb(0, 0, 255);
        let colors = [(0., red, 1.), (0.5, red, 1.), (0.5, blue, 0.25), (1., blue, 0.25)];
        assert_eq!(sample(&colors, 0.5), (red, 1.));
        assert_eq!(sample(&colors, 0.5001), (blue, 0.25));
        assert_eq!(sample(&colors, f32::NAN), (red, 1.));
        assert_eq!(sample(&[], 0.4), (Rgb::BLACK, 0.));
    }
}
