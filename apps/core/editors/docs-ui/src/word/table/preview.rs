//! Paint the live stroke in screen coordinates without rasterizing a page on every move.
use super::*;
use skaf_docs::{
    doc::props::{BorderStyle, Rgb},
    layout::display::Stroke,
};

impl inspector::BorderPen {
    pub(super) fn preview(self, stroke: table_draw::Stroke, scale: f32) -> Div {
        use table_draw::Stroke::*;
        let (x, y, width, height) = match stroke {
            Rect(r) => (r.x, r.y, r.w, r.h),
            Cut(table_draw::CutDirection::Vertical, x, [y0, y1]) => (x, y0, 0., y1 - y0),
            Cut(table_draw::CutDirection::Horizontal, y, [x0, x1]) => (x0, y, x1 - x0, 0.),
        };
        let mut segments = Vec::new();
        if width > 0. {
            segments.push([(0., 0.), (width, 0.)]);
        }
        if height > 0. {
            segments.push([(0., 0.), (0., height)]);
        }
        if matches!(stroke, Rect(_)) {
            segments.extend([
                [(0., height), (width, height)],
                [(width, 0.), (width, height)],
            ]);
        }
        div()
            .absolute()
            .debug_selector(|| "word-table-preview".into())
            .left(px(x * scale))
            .top(px(y * scale))
            .w(px((width * scale).max(2.)))
            .h(px((height * scale).max(2.)))
            .children(
                segments
                    .into_iter()
                    .map(|segment| self.border_preview(segment, scale)),
            )
    }

    pub(super) fn border_preview(self, [(x0, y0), (x1, y1)]: [(f32, f32); 2], scale: f32) -> Div {
        let vertical = x0 == x1;
        let weight = (self.width * scale).max(1.);
        let length = if vertical { y1 - y0 } else { x1 - x0 } * scale;
        // Hide the existing rule through the gaps in a patterned stroke.
        let footprint = match self.line {
            BorderStyle::Double => 2.4,
            BorderStyle::Triple => 4.2,
            BorderStyle::Wave => 3.2,
            _ => 1.,
        };
        let band = (weight * footprint).max(2.) + 1.;
        let (width, height) = if vertical {
            (band, length)
        } else {
            (length, band)
        };
        div()
            .absolute()
            .left(px((x0 + x1) * scale * 0.5 - width * 0.5))
            .top(px((y0 + y1) * scale * 0.5 - height * 0.5))
            .w(px(width))
            .h(px(height))
            .bg(rgb(0xeaf1fc))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let start = if vertical {
                            point(bounds.center().x, bounds.top())
                        } else {
                            point(bounds.left(), bounds.center().y)
                        };
                        self.line_preview(start, length, vertical, weight, w);
                    },
                )
                .size_full(),
            )
    }

    fn line_preview(
        self,
        start: Point<Pixels>,
        length: f32,
        vertical: bool,
        weight: f32,
        w: &mut Window,
    ) {
        let at = |along, offset| {
            start
                + if vertical {
                    point(px(offset), px(along))
                } else {
                    point(px(along), px(offset))
                }
        };
        let thickness = match self.line {
            BorderStyle::Double | BorderStyle::Triple => 0.6 * weight,
            BorderStyle::Wave => 0.8 * weight,
            _ => weight,
        };
        let mut path = PathBuilder::stroke(px(thickness));
        let style = match self.line {
            BorderStyle::Dotted => Stroke::BorderDotted,
            BorderStyle::Dashed => Stroke::BorderDashed,
            BorderStyle::DotDash => Stroke::BorderDotDash,
            BorderStyle::Double => Stroke::Double,
            BorderStyle::Triple => Stroke::Triple,
            BorderStyle::Wave => Stroke::Wave,
            _ => Stroke::Solid,
        };
        if let Some(pattern) = style.dashes() {
            let mut x = 0.;
            for pair in pattern.as_chunks::<2>().0.iter().cycle().take(16_384) {
                if x >= length {
                    break;
                }
                path.move_to(at(x, 0.));
                x += pair[0] * weight;
                path.line_to(at(x.min(length), 0.));
                x += pair[1] * weight;
            }
        } else if style == Stroke::Wave {
            let amp = 1.2 * weight;
            let steps = (length / (2. * amp)).ceil().clamp(1., 16_384.) as usize;
            let step = length / steps as f32;
            path.move_to(start);
            for i in 0..steps {
                let y = if i % 2 == 0 { -amp } else { amp };
                path.curve_to(
                    at((i + 1) as f32 * step, 0.),
                    at((i as f32 + 0.5) * step, y),
                );
            }
        } else {
            let offsets: &[f32] = match style {
                Stroke::Double => &[-0.9, 0.9],
                Stroke::Triple => &[-1.8, 0., 1.8],
                _ => &[0.],
            };
            for offset in offsets {
                path.move_to(at(0., offset * weight));
                path.line_to(at(length, offset * weight));
            }
        }
        if let Ok(path) = path.build() {
            let Rgb(r, g, b) = self.color;
            w.paint_path(path, rgb(u32::from_be_bytes([0, r, g, b])));
        }
    }
}
