//! The radius is measured at the center of the stroke, in PDF points.
//! Handles have a fixed screen size. Drawing and picking share the same local frame.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Corners {
    pub radius: f64,
    pub squircle: bool,
}

// GPUI takes the endpoint first. Reuse the saved PDF's normalized
// segments for the canvas, live drag, and inspector glyphs.
fn trace_corner(
    path: &mut PathBuilder,
    segments: &[[[f64; 2]; 3]],
    at: impl Fn([f64; 2]) -> Point<Pixels>,
) {
    for &[c1, c2, end] in segments {
        path.cubic_bezier_to(at(end), at(c1), at(c2));
    }
}

impl Corners {
    pub(super) fn read(doc: &Document, page: usize, index: usize) -> Self {
        Self {
            radius: doc.rectangle_radius(page, index).unwrap_or(0.),
            squircle: doc.rectangle_squircle(page, index),
        }
    }

    pub(crate) fn paint(
        self,
        shape: BoxFrame,
        style: &Style,
        origin: Point<Pixels>,
        zoom: f32,
        w: &mut Window,
    ) {
        let [width, height] = shape.size;
        let limit = width.min(height) * 0.5;
        let radius = self.radius.min(limit);
        let segments = skaf_pdf_engine::rectangle_corner_profile(self.squircle, radius, limit);
        let point_at = |xy| {
            let [x, y] = shape.world(xy);
            origin + point(px(x as f32 * zoom), px(y as f32 * zoom))
        };
        let draw = |mut path: PathBuilder, color: Rgba, w: &mut Window| {
            if color.a <= 0. {
                return;
            }
            path.move_to(point_at([radius, 0.]));
            for ([x, y], [a, b], [c, d]) in [
                ([width, 0.], [-1., 0.], [0., 1.]),
                ([width, height], [0., -1.], [-1., 0.]),
                ([0., height], [1., 0.], [0., -1.]),
                ([0., 0.], [0., 1.], [1., 0.]),
            ] {
                path.line_to(point_at([x + a * radius, y + b * radius]));
                if radius > 0. {
                    trace_corner(&mut path, &segments, |[u, v]| {
                        point_at([x + radius * (u * a + v * c), y + radius * (u * b + v * d)])
                    });
                }
            }
            path.close();
            if let Ok(path) = path.build() {
                w.paint_path(path, color);
            }
        };
        let ink = |rgb_value, opacity: f64| rgb(color_number(rgb_value)).alpha(opacity as f32);
        if let Some(fill) = style.fill {
            draw(
                PathBuilder::fill(),
                ink(fill, style.fill_opacity.unwrap_or(style.opacity)),
                w,
            );
        }
        if style.width > 0. {
            draw(
                PathBuilder::stroke(px(style.width as f32 * zoom)),
                ink(style.color, style.opacity),
                w,
            );
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Rectangle {
    pub corners: Corners,
    // Distances to the stroke centerline, including imported PDF /RD insets.
    pub(super) inset: [f64; 4],
}

impl Rectangle {
    pub(super) fn new(
        doc: &Document,
        a: &Annotation,
        shape: BoxFrame,
        rotated: bool,
    ) -> Option<Self> {
        let info = doc.info.pages.get(a.page)?;
        let path = doc.rectangle_path_bounds(a.page, a.index)?;
        let [l, t, r, b] = if !rotated {
            let [x, y] = shape.world([0., 0.]);
            let [l, t, r, b] = crate::geometry::user_to_view(info, a.shown(path, info.rotation));
            [l - x, t - y, r - x, b - y]
        } else {
            let [x, y, u, v] = a.rect.map(f64::from);
            let dx = (shape.size[0] - x - u) / 2.;
            let dy = (shape.size[1] + y + v) / 2.;
            [path[0] + dx, dy - path[3], path[2] + dx, dy - path[1]]
        };
        Some(Self {
            corners: Corners::read(doc, a.page, a.index),
            inset: [l, t, shape.size[0] - r, shape.size[1] - b].map(|x| x.max(0.)),
        })
    }

    pub(super) fn path(self, frame: BoxFrame) -> BoxFrame {
        let [l, t, r, b] = self.inset;
        let [w, h] = frame.size;
        BoxFrame {
            center: frame.world([(w + l - r) * 0.5, (h + t - b) * 0.5]),
            size: [(w - l - r).max(0.), (h - t - b).max(0.)],
            ..frame
        }
    }

    pub(super) fn limit(self, frame: BoxFrame) -> f64 {
        let [w, h] = self.path(frame).size;
        w.min(h) * 0.5
    }

    pub(super) fn widgets(
        self,
        frame: BoxFrame,
        zoom: f32,
    ) -> impl Iterator<Item = ([i8; 2], [f64; 2])> {
        let shape = self.path(frame);
        let half = self.limit(frame);
        let zoom = f64::from(zoom);
        // Keep sharp-corner widgets clear of the outer resize grips. At full
        // radius the arc centers coincide, so draw and hit just one per center.
        let inset = self
            .corners
            .radius
            .clamp((11. / zoom).min(half * 0.48), half);
        let [xs, ys] = shape.size.map(|length| -> &[i8] {
            if half * zoom < 10. {
                &[]
            } else if (length - 2. * inset) * zoom <= 0.5 {
                &[0]
            } else if length * zoom < 40. {
                &[-1]
            } else {
                &[-1, 1]
            }
        });
        ys.iter().flat_map(move |&y| {
            xs.iter().map(move |&x| {
                let dir = [x, y];
                let at = [0, 1].map(|i| match dir[i] {
                    -1 => inset,
                    0 => shape.size[i] * 0.5,
                    _ => shape.size[i] - inset,
                });
                (dir, shape.world(at))
            })
        })
    }

    pub(super) fn drag(
        self,
        frame: BoxFrame,
        dir: [i8; 2],
        from: [f64; 2],
        to: [f64; 2],
    ) -> Corners {
        // Project onto the local corner diagonal in page points. Moving
        // (d, d) changes both tangency distances by d at every zoom.
        let path = self.path(frame);
        let start = path.local(from);
        let end = path.local(to);
        // A center handle belongs to both corners on that axis. Pick its
        // side from the gesture in local space, including on rotated boxes.
        let dir = [0, 1].map(|i| match dir[i] {
            0 if end[i] < start[i] => -1,
            0 => 1,
            sign => sign,
        });
        let inward = [0, 1].map(|i| (start[i] - end[i]) * f64::from(dir[i]));
        let dr = (inward[0] + inward[1]) * 0.5;
        let limit = self.limit(frame);
        // Account for the initial padding when the pointer reaches the center.
        let distances = [0, 1].map(|i| {
            if dir[i] < 0 {
                end[i]
            } else {
                path.size[i] - end[i]
            }
        });
        let radius = if dr < 0. && distances.iter().any(|&d| d <= 0.) {
            0.
        } else if dr > 0. && distances.iter().all(|&d| d + 1e-6 >= limit) {
            limit
        } else {
            ((self.corners.radius + dr) * 10.).round() / 10.
        };
        Corners {
            radius: radius.clamp(0., limit),
            ..self.corners
        }
    }

    pub(super) fn draw(
        self,
        shape: BoxFrame,
        zoom: f32,
        active: Option<BoxControl>,
        parts: &mut Vec<AnyElement>,
    ) {
        for (dir, [x, y]) in self.widgets(shape, zoom) {
            let on = matches!(active, Some(BoxControl::Radius(d)) if
                (0..2).all(|i| d[i] == 0 || dir[i] == 0 || d[i] == dir[i]));
            let blue = rgb(0x116cca);
            parts.push(
                row()
                    .absolute()
                    .left(px(x as f32 * zoom - 5.5))
                    .top(px(y as f32 * zoom - 5.5))
                    .size(px(11.))
                    .rounded_full()
                    .border_1()
                    .border_color(blue)
                    .bg(if on { blue } else { rgb(0xffffff) })
                    .justify_center()
                    .cursor(CursorStyle::OpenHand)
                    .child(div().size(px(5.)).rounded_full().bg(if on {
                        rgb(0xffffff)
                    } else {
                        blue
                    }))
                    .into_any_element(),
            );
        }
    }
}

impl Inspector {
    pub(super) fn radius_limit(&self) -> f64 {
        let Some(size) = self.target.as_ref().and_then(|t| t.size.as_ref()) else {
            return f64::from(f32::MAX);
        };
        let Some(rect) = size.frame.rectangle else {
            return 0.;
        };
        let Some(frame) = size.frame.symbol else {
            return 0.;
        };
        let delta = self
            .target
            .as_ref()
            .map_or(0., |t| self.current.style.width - t.original.style.width);
        (rect.limit(frame) - delta * 0.5).max(0.)
    }

    pub(super) fn corner_controls(&self, c: Colors, cx: &Context<Editor>) -> Div {
        let max = self.radius_limit();
        col()
            .w_full()
            .gap(px(8.))
            .child(self.number_row(Property::Radius, cx))
            .child(
                ::ui::inspector::strip(c).children([(false, "Round"), (true, "Squircle")].map(
                    |(squircle, label)| {
                        let on = self.current.corners.squircle == squircle;
                        ::ui::inspector::panel_control(
                            ("corner-type", squircle as usize),
                            label,
                            on,
                            c,
                            cx,
                            move |s, w, cx| {
                                s.change_markup(
                                    |a| {
                                        a.corners.squircle = squircle;
                                        if a.corners.radius == 0. {
                                            a.corners.radius = 12_f64.min(max);
                                        }
                                    },
                                    w,
                                    cx,
                                )
                            },
                        )
                        .without_pressed_fill()
                        .aria_toggled(on.into())
                        .flex_1()
                        .min_w_0()
                        .px_0()
                        .h(px(32.))
                        .justify_center()
                        .gap(px(5.))
                        .child(
                            gpui::canvas(
                                |_, _, _| (),
                                move |b, _, w, _| {
                                    let mut path = PathBuilder::stroke(px(1.5));
                                    let at = |x, y| b.origin + point(px(x), px(y));
                                    path.move_to(at(1., 13.));
                                    path.line_to(at(1., 11.5));
                                    trace_corner(
                                        &mut path,
                                        skaf_pdf_engine::rectangle_corner_segments(squircle),
                                        |[u, v]| at(1. + 10. * v as f32, 1.5 + 10. * u as f32),
                                    );
                                    path.line_to(at(13., 1.5));
                                    if let Ok(path) = path.build() {
                                        w.paint_path(path, c.fg);
                                    }
                                },
                            )
                            .size(px(14.)),
                        )
                        .child(label)
                    },
                )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{BoxFrame, Corners, Rectangle};

    #[test]
    fn full_radius_shares_arc_centers_and_can_be_unrounded_toward_either_corner() {
        for (size, directions) in [
            ([220., 120.], &[[-1, 0], [1, 0]][..]),
            ([120., 220.], &[[0, -1], [0, 1]][..]),
            ([120., 120.], &[[0, 0]][..]),
        ] {
            for angle in [0., 37., -90.] {
                let frame = BoxFrame {
                    size,
                    angle,
                    center: [200., 185.],
                };
                for squircle in [false, true] {
                    let rect = Rectangle {
                        inset: [2.; 4],
                        corners: Corners {
                            radius: 58.,
                            squircle,
                        },
                    };
                    for zoom in [0.5, 1., 3.] {
                        let dots = rect.widgets(frame, zoom).collect::<Vec<_>>();
                        assert_eq!(dots.len(), directions.len());
                        for ((dir, at), expected) in dots.into_iter().zip(directions) {
                            assert_eq!(&dir, expected);
                            let local = frame.local(at);
                            for i in 0..2 {
                                let distance = local[i].min(size[i] - local[i]);
                                assert!((distance - 60.).abs() < 1e-6);
                            }
                            for side in [-1., 1.] {
                                let outward = [0, 1]
                                    .map(|i| if dir[i] == 0 { side } else { f64::from(dir[i]) });
                                let end = frame.world([0, 1].map(|i| local[i] + 12. * outward[i]));
                                let smaller = rect.drag(frame, dir, at, end);
                                assert_eq!(
                                    smaller,
                                    Corners {
                                        radius: 46.,
                                        squircle
                                    }
                                );
                                assert_eq!(
                                    Rectangle {
                                        corners: smaller,
                                        ..rect
                                    }
                                    .widgets(frame, zoom)
                                    .count(),
                                    4
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
