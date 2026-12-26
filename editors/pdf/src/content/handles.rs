//! Text box, picture and note geometry is measured in page points. Only grip sizes, line thickness
//! and pointer tolerances are measured in screen pixels.
use super::*;
use skaf_pdf_engine::TextFrame;
type Point2 = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BoxFrame {
    pub center: Point2,
    pub size: Point2,
    pub angle: f64, // clockwise in the displayed page
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Control {
    Resize([i8; 2]),
    Radius([i8; 2]),
    Move,
    Rotate,
}

const GRIPS: [[i8; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [1, 0],
    [1, 1],
    [0, 1],
    [-1, 1],
    [-1, 0],
];

pub(crate) fn resize_handle(center: Point<Pixels>, accent: Rgba, active: bool) -> Div {
    let radius = px(4.);
    div()
        .absolute()
        .left(center.x - radius)
        .top(center.y - radius)
        .size(radius * 2.)
        .rounded_full()
        .border_1()
        .border_color(accent)
        .bg(if active { accent } else { rgb(0xffffff) })
}

fn spin([x, y]: Point2, angle: f64) -> Point2 {
    let (s, c) = angle.to_radians().sin_cos();
    [c * x - s * y, s * x + c * y]
}

pub(crate) fn normalize(angle: f64) -> f64 {
    (angle + 180.).rem_euclid(360.) - 180.
}

pub(super) fn unit(page: &PageInfo) -> f64 {
    let [x, y] = page.view_to_user_f64(0., 0.);
    let [u, v] = page.view_to_user_f64(1., 0.);
    (x - u).hypot(y - v).max(1e-6)
}

pub(crate) fn bounds_of(points: impl IntoIterator<Item = Point2>) -> Rect {
    points.into_iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |[l, t, r, b], [x, y]| [l.min(x), t.min(y), r.max(x), b.max(y)],
    )
}

impl BoxFrame {
    pub fn from_rect([l, t, r, b]: Rect) -> Self {
        Self {
            center: [(l + r) * 0.5, (t + b) * 0.5],
            size: [(r - l).max(0.1), (b - t).max(0.1)],
            angle: 0.,
        }
    }
    pub fn from_pdf(frame: TextFrame, page: &PageInfo) -> Self {
        Self {
            center: page.user_to_view_f64(frame.center[0], frame.center[1]),
            size: frame.size.map(|v| v / unit(page)),
            angle: normalize(f64::from(page.rotation) - frame.rotation),
        }
    }
    pub fn pdf(self, page: &PageInfo) -> TextFrame {
        TextFrame {
            center: page.view_to_user_f64(self.center[0], self.center[1]),
            size: self.size.map(|v| v * unit(page)),
            rotation: normalize(f64::from(page.rotation) - self.angle),
        }
    }
    pub fn local(self, [x, y]: Point2) -> Point2 {
        let [u, v] = spin([x - self.center[0], y - self.center[1]], -self.angle);
        [u + self.size[0] / 2., v + self.size[1] / 2.]
    }
    pub fn world(self, [x, y]: Point2) -> Point2 {
        let [u, v] = spin([x - self.size[0] / 2., y - self.size[1] / 2.], self.angle);
        [u + self.center[0], v + self.center[1]]
    }
    pub fn rect(self) -> Rect {
        [0., 0., self.size[0], self.size[1]]
    }
    pub fn unrotated_bounds(self) -> Rect {
        let [x, y] = self.center;
        let [w, h] = self.size.map(|v| v / 2.);
        [x - w, y - h, x + w, y + h]
    }
    pub fn bounds(self) -> Rect {
        bounds_of(corners(self.rect()).map(|p| self.world(p)))
    }
    pub fn with_size(self, size: Point2) -> Self {
        let center = self.world(size.map(|v| v / 2.));
        Self {
            center,
            size,
            ..self
        }
    }
    // Keep tiny text editable between opposite grips, even when zoomed out.
    pub fn outline(self, px: f64) -> Self {
        Self {
            size: [
                (self.size[0] + 5. * px).max(36. * px),
                (self.size[1] + 5. * px).max(22. * px),
            ],
            ..self
        }
    }
    pub(crate) fn grip(self, dir: [i8; 2]) -> Point2 {
        self.world(std::array::from_fn(|i| {
            self.size[i] * (1. + f64::from(dir[i])) / 2.
        }))
    }
    pub(crate) fn rotation_handle(self, px: f64, page: Point2) -> (Point2, Point2) {
        let fits = |p: Point2| (0..2).all(|i| p[i] >= 6. * px && p[i] <= page[i] - 6. * px);
        // Use the opposite edge when the usual top handle is outside the paper.
        let outside = Self {
            size: self.size.map(|v| v + 39. * px),
            ..self
        };
        for dir in [[0, -1], [0, 1], [1, 0], [-1, 0]] {
            let knob = outside.grip(dir);
            if fits(knob) {
                return (self.grip(dir), knob);
            }
        }
        // A full-page scan has no room outside the frame. Put the knob inside.
        let stem = self.grip([0, -1]);
        let inside = self.world([self.size[0] / 2., 19.5 * px]);
        let knob = std::array::from_fn(|i| {
            let margin = (6. * px).min(page[i] / 2.);
            inside[i].clamp(margin, page[i] - margin)
        });
        (stem, knob)
    }
    pub fn pick(self, at: Point2, px: f64, page: Point2) -> Option<Control> {
        self.pick_with_rotation(at, px, Some(page))
    }

    pub(crate) fn pick_with_rotation(
        self,
        at: Point2,
        px: f64,
        rotation_page: Option<Point2>,
    ) -> Option<Control> {
        let border = self.outline(px);
        let dist = |p: Point2| (at[0] - p[0]).hypot(at[1] - p[1]) / px;
        if rotation_page.is_some_and(|page| dist(border.rotation_handle(px, page).1) <= 8.) {
            return Some(Control::Rotate);
        }
        let nearest = GRIPS
            .map(|d| (d, dist(border.grip(d))))
            .into_iter()
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((dir, d)) = nearest
            && d <= 6.
        {
            return Some(Control::Resize(dir));
        }
        let p = border.local(at);
        (contains(border.rect(), p, 4. * px) && !contains(border.rect(), p, -3.5 * px))
            .then_some(Control::Move)
    }
    pub fn drag(
        self,
        control: Control,
        from: Point2,
        to: Point2,
        shift: bool,
        page: Point2,
    ) -> Self {
        self.drag_with_minimum(control, from, to, shift, page, [12., 6.])
    }

    pub fn drag_with_minimum(
        self,
        control: Control,
        from: Point2,
        to: Point2,
        shift: bool,
        page: Point2,
        minimum: Point2,
    ) -> Self {
        let mut delta = [to[0] - from[0], to[1] - from[1]];
        if delta == [0., 0.] {
            return self;
        }
        match control {
            Control::Radius(_) => self, // Changes the path inside the frame.
            Control::Rotate => {
                let angle = |p: Point2| (p[1] - self.center[1]).atan2(p[0] - self.center[0]);
                let turn = self.angle + (angle(to) - angle(from)).to_degrees();
                Self {
                    angle: normalize(if shift {
                        (turn / 15.).round() * 15.
                    } else {
                        turn
                    }),
                    ..self
                }
            }
            Control::Move => {
                if shift {
                    delta[usize::from(delta[0].abs() >= delta[1].abs())] = 0.;
                }
                let bounds = self.bounds();
                let center = std::array::from_fn(|i| {
                    let half = (bounds[i + 2] - bounds[i]) / 2.;
                    (self.center[i] + delta[i])
                        .clamp(half.min(page[i] * 0.5), (page[i] - half).max(page[i] * 0.5))
                });
                Self { center, ..self }
            }
            Control::Resize(dir) => {
                self.resize(dir, delta, !dir.contains(&0) && !shift, page, minimum)
            }
        }
    }

    pub(crate) fn resize(
        self,
        dir: [i8; 2],
        delta: Point2,
        lock: bool,
        page: Point2,
        minimum: Point2,
    ) -> Self {
        let delta = spin(delta, -self.angle);
        let dir = dir.map(f64::from);
        let mut target: Point2 = std::array::from_fn(|i| self.size[i] + dir[i] * delta[i]);
        let min = [minimum[0].min(self.size[0]), minimum[1].min(self.size[1])];
        let [w, h] = self.size;
        if lock && w > 0. && h > 0. {
            let factor = if dir[0] == 0. {
                target[1] / h
            } else if dir[1] == 0. {
                target[0] / w
            } else {
                (target[0] * w + target[1] * h) / (w * w + h * h)
            };
            let factor = factor.max((min[0] / w).max(min[1] / h));
            target = [w * factor, h * factor];
        }
        let growth: Point2 = std::array::from_fn(|i| target[i].max(min[i]) - self.size[i]);
        // Limit travel so every corner stays on the page and the opposite grip stays anchored.
        let mut limit = 1_f64;
        for corner in [[-1, -1], [1, -1], [1, 1], [-1, 1]] {
            let p = self.grip(corner);
            let step = spin(
                std::array::from_fn(|i| (dir[i] + f64::from(corner[i])) * growth[i] / 2.),
                self.angle,
            );
            for i in 0..2 {
                if step[i] > 0. {
                    limit = limit.min((page[i] - p[i]) / step[i]);
                }
                if step[i] < 0. {
                    limit = limit.min(-p[i] / step[i]);
                }
            }
        }
        let change = growth.map(|v| v * limit.max(0.));
        let shift = spin(std::array::from_fn(|i| dir[i] * change[i] / 2.), self.angle);
        Self {
            size: std::array::from_fn(|i| self.size[i] + change[i]),
            center: std::array::from_fn(|i| self.center[i] + shift[i]),
            ..self
        }
    }

    pub fn draw(
        self,
        zoom: f32,
        page: Point2,
        accent: Rgba,
        active: Option<Control>,
        read_only: bool,
        result: &mut Vec<AnyElement>,
    ) {
        self.draw_with_rotation(zoom, Some(page), accent, active, read_only, result);
    }

    pub(crate) fn draw_with_rotation(
        self,
        zoom: f32,
        rotation_page: Option<Point2>,
        accent: Rgba,
        active: Option<Control>,
        read_only: bool,
        result: &mut Vec<AnyElement>,
    ) {
        let pt = 1. / f64::from(zoom);
        let outline = self.outline(pt);
        if let Some(page) = rotation_page {
            outline.draw_rotation(zoom, page, accent, read_only, true, result);
        } else {
            result.push(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if let Ok(path) = outline.outline_path(bounds.origin, zoom).build() {
                            window.paint_path(path, accent);
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full()
                .into_any_element(),
            );
        }
        for dir in GRIPS {
            let [x, y] = outline.grip(dir).map(|v| px((v * f64::from(zoom)) as f32));
            let action = Control::Resize(dir);
            result.push(
                resize_handle(point(x, y), accent, active == Some(action))
                    .debug_selector(move || format!("frame-grip-{}-{}", dir[0], dir[1]))
                    .when(!read_only, |grip| grip.cursor(action.cursor(self.angle)))
                    .into_any_element(),
            );
        }
    }

    pub(crate) fn outline_path(self, origin: Point<Pixels>, zoom: f32) -> PathBuilder {
        let position = |[x, y]: Point2| origin + point(px(x as f32 * zoom), px(y as f32 * zoom));
        let mut line = PathBuilder::stroke(px(1.));
        line.move_to(position(self.grip([-1, -1])));
        for corner in [[1, -1], [1, 1], [-1, 1]] {
            line.line_to(position(self.grip(corner)));
        }
        line.close();
        line
    }

    pub(super) fn draw_rotation(
        self,
        zoom: f32,
        page: Point2,
        accent: Rgba,
        read_only: bool,
        draw_border: bool,
        result: &mut Vec<AnyElement>,
    ) {
        let pt = 1. / f64::from(zoom);
        let (stem, knob) = self.rotation_handle(pt, page);
        result.push(
            gpui::canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let position =
                        |[x, y]: Point2| b.origin + point(px(x as f32 * zoom), px(y as f32 * zoom));
                    let mut line = if draw_border {
                        self.outline_path(b.origin, zoom)
                    } else {
                        PathBuilder::stroke(px(1.))
                    };
                    line.move_to(position(stem));
                    line.line_to(position(knob));
                    if let Ok(path) = line.build() {
                        w.paint_path(path, accent);
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element(),
        );
        let [x, y] = knob;
        let r = 6. * pt;
        result.push(
            frame([x - r, y - r, x + r, y + r], zoom)
                .debug_selector(|| "frame-rotate".into())
                .rounded_full()
                .bg(accent)
                .flex()
                .items_center()
                .justify_center()
                .text_color(white())
                .child(icon(if read_only { "lock" } else { "rotate-handle" }, 9.))
                .when(!read_only, |knob| knob.cursor(CursorStyle::OpenHand))
                .into_any_element(),
        );
    }
}

impl Control {
    pub fn cursor(self, angle: f64) -> CursorStyle {
        match self {
            Self::Move | Self::Rotate | Self::Radius(_) => CursorStyle::OpenHand,
            Self::Resize([x, y]) => {
                let angle = angle + f64::from(y).atan2(f64::from(x)).to_degrees();
                match ((angle / 45.).round() as i32).rem_euclid(4) {
                    0 => CursorStyle::ResizeLeftRight,
                    1 => CursorStyle::ResizeUpLeftDownRight,
                    2 => CursorStyle::ResizeUpDown,
                    _ => CursorStyle::ResizeUpRightDownLeft,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BoxFrame, Control, GRIPS, Point2};
    const PAGE: Point2 = [600., 800.];

    #[test]
    fn all_eight_grips_and_rotation_pick_at_any_zoom() {
        for angle in [0., 38., -90., 165.] {
            let f = BoxFrame {
                center: [200., 200.],
                size: [70., 12.],
                angle,
            };
            for pt in [0.25, 1., 3.] {
                let b = f.outline(pt);
                for dir in GRIPS {
                    let at = b.grip(dir);
                    assert_eq!(f.pick(at, pt, PAGE), Some(Control::Resize(dir)));
                    assert_eq!(
                        f.pick_with_rotation(at, pt, None),
                        Some(Control::Resize(dir))
                    );
                    let moved = f.drag(
                        Control::Resize(dir),
                        at,
                        [at[0] + 15., at[1] + 10.],
                        false,
                        PAGE,
                    );
                    let opposite = dir.map(|v| -v);
                    let start = f.grip(opposite);
                    let end = moved.grip(opposite);
                    assert!((end[0] - start[0]).hypot(end[1] - start[1]) < 1e-6);
                    if !dir.contains(&0) {
                        assert!((moved.size[0] / moved.size[1] - 70. / 12.).abs() < 1e-6);
                    }
                }
                assert_eq!(
                    f.pick(b.rotation_handle(pt, PAGE).1, pt, PAGE),
                    Some(Control::Rotate)
                );
                assert_eq!(
                    f.pick_with_rotation(b.rotation_handle(pt, PAGE).1, pt, None),
                    None
                );
                assert_eq!(f.pick(f.center, pt, PAGE), None);
                assert_eq!(
                    f.pick(b.world([b.size[0] * 0.3, 0.]), pt, PAGE),
                    Some(Control::Move)
                );
            }
        }
    }

    #[test]
    fn border_and_rotation_respect_shift_and_page_bounds() {
        let frame = BoxFrame::from_rect([100., 100., 300., 130.]);
        let moved = frame.drag(Control::Move, [0., 0.], [420., 95.], true, PAGE);
        assert_eq!(moved.bounds(), [400., 100., 600., 130.]);
        let rotated = frame.drag(Control::Rotate, [200., 80.], [235., 114.], true, PAGE);
        assert_eq!(rotated.angle, 90.);
        assert_eq!(rotated.center, frame.center);
        let sized = frame.drag(
            Control::Resize([1, 1]),
            [300., 130.],
            [355., 208.],
            true,
            PAGE,
        );
        assert_eq!(sized.bounds(), [100., 100., 355., 208.]);
    }
}
