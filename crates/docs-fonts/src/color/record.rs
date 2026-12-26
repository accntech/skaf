//! A rejected paint graph stays rejected. This also drops its allocated
//! commands even when the font walker continues to issue callbacks.
use super::*;

#[derive(Default)]
struct Stream {
    commands: Vec<ColorOp>,
    open: Vec<Scope>,
    used: usize,
}

pub struct Recorder<'a, F> {
    colors: Palette<'a>,
    outline: F,
    stream: Option<Stream>,
}

impl<'a, F: Fn(GlyphId, usize) -> Option<BezPath>> Recorder<'a, F> {
    pub fn new(palette: &'a [[u8; 4]], outline: F) -> Self {
        Self::start(Palette::Values(palette), outline)
    }

    pub(super) fn start(colors: Palette<'a>, outline: F) -> Self {
        Self { colors, outline, stream: Some(Stream::default()) }
    }

    pub fn finish(self) -> Option<Vec<ColorOp>> {
        self.stream.filter(|s| s.open.is_empty()).map(|s| s.commands)
    }

    fn append(&mut self, build: impl FnOnce(&Palette<'_>, &F, usize) -> Option<ColorOp>) {
        let Some(s) = self.stream.as_mut() else { return };
        if s.commands.len() >= MAX_OPS {
            self.stream = None;
            return;
        }
        let Some(command) = build(&self.colors, &self.outline, MAX_PAYLOAD - s.used) else {
            self.stream = None;
            return;
        };
        use ColorOp::*;
        let valid = match &command {
            End(scope) => s.open.pop() == Some(*scope),
            PushLayer(_) => {
                s.open.push(Scope::Group);
                true
            }
            PushTransform(matrix) => {
                s.open.push(Scope::Matrix);
                matrix.is_finite()
            }
            PushClip(path) => {
                s.open.push(Scope::Mask);
                s.used += command.clip_elements();
                s.used <= MAX_PAYLOAD && path.is_finite()
            }
            Fill(_) => true,
        };
        if valid { s.commands.push(command) } else { self.stream = None }
    }
}

fn ramp(entries: &[ColorStop], palette: &Palette<'_>) -> Vec<Stop> {
    let mut result = Vec::with_capacity(entries.len());
    result.extend(entries.iter().filter_map(|item| Stop::from_font(item, palette)));
    if !result.is_sorted_by(|a, b| a.position() <= b.position()) {
        // A repeated offset describes a sharp color transition. Keep source order.
        result.sort_by(|a, b| a.position().partial_cmp(&b.position()).unwrap_or(std::cmp::Ordering::Equal));
    }
    result
}

fn paint(brush: Brush<'_>, palette: &Palette<'_>) -> Option<ColorPaint> {
    let point = |v: skrifa::raw::types::Point<f32>| {
        let p = Point::new(v.x.into(), v.y.into());
        p.is_finite().then_some(p)
    };
    use Brush::*;
    Some(match brush {
        Solid { palette_index, alpha } => ColorPaint::Solid(palette.resolve(palette_index, alpha)),
        LinearGradient { p0, p1, extend, color_stops } => {
            ColorPaint::Linear { p0: point(p0)?, p1: point(p1)?, extend, stops: ramp(color_stops, palette) }
        }
        RadialGradient { c0, c1, r0, r1, extend, color_stops } if r0.is_finite() && r1.is_finite() => {
            ColorPaint::Radial { c0: point(c0)?, c1: point(c1)?, r0, r1, extend, stops: ramp(color_stops, palette) }
        }
        SweepGradient { c0, start_angle, end_angle, extend, color_stops } if start_angle.is_finite() && end_angle.is_finite() => {
            ColorPaint::Sweep { c0: point(c0)?, start_angle, end_angle, extend, stops: ramp(color_stops, palette) }
        }
        _ => return None,
    })
}

impl<F: Fn(GlyphId, usize) -> Option<BezPath>> ColorPainter for Recorder<'_, F> {
    fn fill(&mut self, brush: Brush<'_>) {
        let charge = match &brush {
            Brush::Solid { .. } => 0,
            Brush::LinearGradient { color_stops, .. } | Brush::RadialGradient { color_stops, .. } | Brush::SweepGradient { color_stops, .. } => {
                color_stops.len()
            }
        };
        self.append(|colors, _, remaining| {
            if charge > remaining {
                return None;
            }
            paint(brush, colors).map(ColorOp::Fill)
        });
        if let Some(stream) = &mut self.stream {
            stream.used += charge
        }
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        self.append(|_, _, _| Some(ColorOp::PushLayer(mode)))
    }
    fn pop_layer(&mut self) {
        self.append(|_, _, _| Some(ColorOp::End(Scope::Group)))
    }
    fn push_clip_glyph(&mut self, id: GlyphId) {
        self.append(|_, draw, left| if left == 0 { None } else { draw(id, left).map(ColorOp::PushClip) })
    }
    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        self.append(|_, _, _| {
            let bounds = Rect::new(b.x_min.into(), b.y_min.into(), b.x_max.into(), b.y_max.into());
            Some(ColorOp::PushClip(bounds.to_path(0.1)))
        })
    }
    fn pop_clip(&mut self) {
        self.append(|_, _, _| Some(ColorOp::End(Scope::Mask)))
    }
    fn push_transform(&mut self, m: Transform) {
        self.append(|_, _, _| {
            let mat = Affine::new([m.xx.into(), m.yx.into(), m.xy.into(), m.yy.into(), m.dx.into(), m.dy.into()]);
            Some(ColorOp::PushTransform(mat))
        })
    }
    fn pop_transform(&mut self) {
        self.append(|_, _, _| Some(ColorOp::End(Scope::Matrix)))
    }
}
