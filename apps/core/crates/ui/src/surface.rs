//! Skaf surfaces use a continuous curve at the junction with each straight edge.
//! GPUI's rounded quads are still useful for the soft, blurred shadows underneath.
use gpui::{
    App, Background, Bounds, Canvas, Div, ElementId, FocusHandle, Hsla, InteractiveElement,
    ParentElement, PathBuilder, Pixels, Point, Rgba, Stateful, Styled, Window, canvas, div, point,
    px,
};
#[cfg(test)]
use gpui::{ContentMask, PaintedPath, black, size};

pub const CONTROL: Pixels = px(7.);
pub const DIALOG: Pixels = px(16.);

/// A symmetric quadratic spline. The first and last handles are on the
/// straight edges, and midpoint joins keep the tangent continuous throughout.
/// Use GPUI's native quadratics directly: its cubic approximation can bulge
/// beyond the straight edge by a fraction of a pixel on small controls.
fn corner(path: &mut PathBuilder, tip: Point<Pixels>, from: Point<Pixels>, to: Point<Pixels>) {
    let at = |a, b| tip + from * a + to * b;
    let handles = [
        at(0.91, 0.),
        at(0.69, 0.006),
        at(0.463, 0.041),
        at(0.262, 0.119),
        at(0.119, 0.262),
        at(0.041, 0.463),
        at(0.006, 0.69),
        at(0., 0.91),
    ];
    path.line_to(tip + from);
    for pair in handles.windows(2) {
        path.curve_to((pair[0] + pair[1]) * 0.5, pair[0]);
    }
    path.curve_to(tip + to, handles[handles.len() - 1]);
}

#[derive(Clone, Copy)]
enum Corners {
    All,
    Bottom,
    Left,
    Right,
}

fn contour(path: &mut PathBuilder, b: Bounds<Pixels>, radius: Pixels, corners: Corners) {
    let round_left = !matches!(corners, Corners::Right);
    let round_right = !matches!(corners, Corners::Left);
    let round_top = !matches!(corners, Corners::Bottom);
    // A squircle turns more gradually, so start farther along each edge
    // for the same apparent radius. Opposing corners must never overlap.
    let reach = (radius * 1.65)
        .min(if round_left && round_right {
            b.size.width * 0.5
        } else {
            b.size.width
        })
        .min(b.size.height * 0.5);
    let x = point(reach, px(0.));
    let y = point(px(0.), reach);
    let round_top_left = round_top && round_left;
    path.move_to(b.origin + if round_top_left { x } else { Point::default() });
    if round_top && round_right {
        corner(path, b.top_right(), -x, y);
    } else {
        path.line_to(b.top_right());
    }
    if round_right {
        corner(path, b.bottom_right(), -y, -x);
    } else {
        path.line_to(b.bottom_right());
    }
    if round_left {
        corner(path, b.bottom_left(), x, -y);
    } else {
        path.line_to(b.bottom_left());
    }
    if round_top_left {
        corner(path, b.origin, y, x);
    }
    path.close();
}

fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    radius: Pixels,
    corners: Corners,
    inset: Pixels,
    color: impl Into<Background>,
) {
    let color = color.into();
    if color.is_transparent() || bounds.is_empty() {
        return;
    }
    let scale = window.scale_factor();
    let snap = |p: Pixels| (p * scale).round() / scale;
    let b = Bounds::from_corners(bounds.origin.map(snap), bounds.bottom_right().map(snap));
    let mut path = PathBuilder::fill();
    contour(&mut path, b, radius, corners);
    // Even-odd filling leaves a transparent center for borders and focus rings.
    if inset > px(0.) && !b.inset(inset).is_empty() {
        contour(
            &mut path,
            b.inset(inset),
            (radius - inset).max(px(0.)),
            corners,
        );
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Add the surface before the content. Only the shadow uses GPUI's radius.
/// Absolute children start inside the layout border, so a framed surface
/// extends back out by one pixel to cover it.
pub trait SurfaceExt: Styled + ParentElement + Sized {
    fn squircle(self, radius: Pixels, color: impl Into<Background>) -> Self {
        self.rounded(radius).child(fill(radius, color))
    }

    fn squircle_frame(
        self,
        radius: Pixels,
        color: impl Into<Background>,
        edge: impl Into<Hsla>,
    ) -> Self {
        self.rounded(radius)
            .border_1()
            .child(fill(radius, color).inset(px(-1.)))
            .child(outline(radius, px(1.), edge))
    }
}

impl<T: Styled + ParentElement> SurfaceExt for T {}

/// Paint a framed control at a position supplied by a canvas.
pub(super) fn paint_frame(window: &mut Window, bounds: Bounds<Pixels>, fill: Rgba, edge: Rgba) {
    paint(window, bounds, CONTROL, Corners::All, px(0.), fill);
    paint(window, bounds, CONTROL, Corners::All, px(1.), edge);
}

pub fn fill(radius: Pixels, color: impl Into<Background>) -> Canvas<()> {
    let color = color.into();
    canvas(
        |_, _, _| (),
        move |b, _, w, _| paint_fill(w, b, radius, color),
    )
    .absolute()
    .inset_0()
}

/// Paint the shared control fill behind the contents of a named hover group.
pub fn control_background(
    radius: Pixels,
    colors: crate::theme::ControlColors,
    hover_group: Option<&'static str>,
) -> Stateful<Div> {
    let face = face_layer(
        colors.background.into(),
        gpui::transparent_black(),
        move |b, w, fill, _| {
            paint_fill(w, b, radius, fill);
        },
    );
    if let Some(group) = hover_group {
        face.group_hover(group, move |s| s.text_color(colors.hover))
    } else {
        face
    }
}

pub fn paint_fill(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    radius: Pixels,
    color: impl Into<Background>,
) {
    paint(window, bounds, radius, Corners::All, px(0.), color);
}

pub fn footer(color: Rgba) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            paint(w, b, DIALOG - px(1.), Corners::Bottom, px(0.), color);
        },
    )
    .absolute()
    .inset_0()
}

/// Paint an active bottom tab with outward concave squircle fillets at the top
/// junctions, convex squircle bottom corners, a continuous 1 px border along
/// the left/bottom/right contour, and an open top edge joining seamlessly into
/// the surface above.
pub fn bottom_tab(
    radius: Pixels,
    fill: impl Into<Background>,
    edge: impl Into<Background>,
) -> Canvas<()> {
    let fill = fill.into();
    let edge = edge.into();
    canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            if b.is_empty() {
                return;
            }
            let scale = w.scale_factor();
            let snap = |p: Pixels| (p * scale).round() / scale;
            let outer = Bounds::from_corners(b.origin.map(snap), b.bottom_right().map(snap));
            let ear = (radius * 1.15)
                .min(outer.size.height * 0.36)
                .min(outer.size.width * 0.22);
            let inner_width = (outer.size.width - ear * 2.).max(px(0.));
            let bot = (radius * 1.65)
                .min(inner_width * 0.5)
                .min(outer.size.height * 0.45);

            let build_tab = |left: Pixels,
                             right: Pixels,
                             top: Pixels,
                             bottom: Pixels,
                             ear_r: Pixels,
                             bot_r: Pixels,
                             top_inset_y: Pixels| {
                let mut path = PathBuilder::fill();
                let x_l = left + ear_r;
                let x_r = right - ear_r;
                let y_ear = top + top_inset_y;
                let ex = point(ear_r, px(0.));
                let ey = point(px(0.), ear_r);
                let bx = point(bot_r, px(0.));
                let by = point(px(0.), bot_r);

                path.move_to(point(left, top));
                if top_inset_y > px(0.) {
                    path.line_to(point(left, y_ear));
                }
                // Top-left outward concave squircle fillet.
                corner(&mut path, point(x_l, y_ear), -ex, ey);
                // Bottom-left convex squircle corner.
                corner(&mut path, point(x_l, bottom), -by, bx);
                // Bottom-right convex squircle corner.
                corner(&mut path, point(x_r, bottom), -bx, -by);
                // Top-right outward concave squircle fillet.
                corner(&mut path, point(x_r, y_ear), ey, ex);
                if top_inset_y > px(0.) {
                    path.line_to(point(right, top));
                }
                path.close();
                path.build().ok()
            };

            // Continuous 1 px border following both top concave fillets and bottom squircle corners.
            if let Some(path) = build_tab(
                outer.left(),
                outer.right(),
                outer.top(),
                outer.bottom(),
                ear,
                bot,
                px(1.),
            ) {
                w.paint_path(path, edge);
            }
            // Pure white/surface fill inset by 1 px on left, right, and bottom, open at top.
            if let Some(path) = build_tab(
                outer.left(),
                outer.right(),
                outer.top(),
                outer.bottom() - px(1.),
                ear + px(1.),
                (bot - px(1.65)).max(px(0.)),
                px(0.),
            ) {
                w.paint_path(path, fill);
            }
        },
    )
    .absolute()
    .inset_0()
}

pub fn outline(radius: Pixels, width: Pixels, color: impl Into<Hsla>) -> Canvas<()> {
    let color = color.into();
    canvas(
        |_, _, _| (),
        move |b, _, w, _| paint(w, b, radius, Corners::All, width, color),
    )
    .absolute()
    .inset(-width)
}

pub const GROUP: &str = "skaf-control";

/// An isolated background layer uses the group's current colors, like a
/// tinted SVG. GPUI owns hover, press and drag state on the actual control.
pub fn face(fill: Hsla, border: Hsla) -> Stateful<Div> {
    control_face(fill, border, false)
}

/// The outer edge of a segment inside a rounded control.
pub enum SegmentEdge {
    Left,
    Right,
}

/// Paint a segment with curved outer corners and a flat edge at the divider.
pub fn segment_face(edge: SegmentEdge, radius: Pixels, fill: Hsla, border: Hsla) -> Stateful<Div> {
    let corners = match edge {
        SegmentEdge::Left => Corners::Left,
        SegmentEdge::Right => Corners::Right,
    };
    face_layer(fill, border, move |b, w, fill, border| {
        paint(w, b, radius, corners, px(0.), fill);
        paint(w, b, radius, corners, px(1.), border);
    })
}

pub(super) fn control_face(fill: Hsla, border: Hsla, square: bool) -> Stateful<Div> {
    face_layer(fill, border, move |b, w, fill, border| {
        if square {
            w.paint_quad(gpui::quad(
                b,
                px(0.),
                fill,
                px(1.),
                border,
                gpui::BorderStyle::Solid,
            ));
        } else {
            paint(w, b, CONTROL, Corners::All, px(0.), fill);
            paint(w, b, CONTROL, Corners::All, px(1.), border);
        }
    })
    .inset(px(if square { 0. } else { -1. }))
}

fn face_layer(
    fill: Hsla,
    border: Hsla,
    paint: impl Fn(Bounds<Pixels>, &mut Window, Hsla, Hsla) + 'static,
) -> Stateful<Div> {
    div()
        .id("face")
        .absolute()
        .inset_0()
        .text_color(fill)
        .text_bg(border)
        .child(
            canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let colors = w.text_style();
                    paint(
                        b,
                        w,
                        colors.color,
                        colors
                            .background_color
                            .unwrap_or_else(gpui::transparent_black),
                    );
                },
            )
            .size_full(),
        )
}

pub fn focus_handle(id: ElementId, w: &mut Window, cx: &mut App) -> FocusHandle {
    w.use_keyed_state(id, cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone()
}

#[test]
fn corners_meet_the_edge_tangentially_without_overshooting() {
    for (width, height, radius) in [
        (21., 21., CONTROL),
        (80., 32., CONTROL),
        (576., 224., DIALOG),
    ] {
        let bounds = Bounds::new(Point::default(), size(px(width), px(height)));
        let mut builder = PathBuilder::fill();
        contour(&mut builder, bounds, radius, Corners::All);
        let path = builder.build().unwrap();
        for scale in [1., 1.5, 2.] {
            let painted =
                PaintedPath::new(path.clone(), scale, ContentMask { bounds }, black().into());
            let (mut paints, mut curves) = (vec![], vec![]);
            painted.append_to(&mut paints, &mut curves, &mut vec![]);
            assert_eq!(paints[0].bounds, bounds.scale(scale));
            // The linear coefficient of a quadratic is its tangent at t=0.
            let start = curves.iter().find(|c| c.p0.y == 0. && c.p1.y > 0.).unwrap();
            assert_eq!(start.b.y, 0.);
            assert_ne!(start.b.x, 0.);
        }
    }
}

#[test]
fn segment_faces_match_the_inner_frame_corners() {
    let frame = Bounds::new(Point::default(), size(px(72.), px(32.))).inset(px(1.));
    let curves = |bounds, corners| {
        let mut builder = PathBuilder::fill();
        contour(&mut builder, bounds, CONTROL - px(1.), corners);
        let path = PaintedPath::new(
            builder.build().unwrap(),
            2.,
            ContentMask { bounds: frame },
            black().into(),
        );
        let mut curves = vec![];
        path.append_to(&mut vec![], &mut curves, &mut vec![]);
        curves
            .into_iter()
            .filter(|curve| curve.a != Point::default())
            .collect::<Vec<_>>()
    };
    let frame_curves = curves(frame, Corners::All);
    let segment_width = px(21.);
    for (left, corners) in [
        (frame.left(), Corners::Left),
        (frame.right() - segment_width, Corners::Right),
    ] {
        let segment = Bounds::new(
            point(left, frame.top()),
            size(segment_width, frame.size.height),
        );
        let scaled = segment.scale(2.);
        let segment_curves = curves(segment, corners);
        let matching_frame_curves = frame_curves
            .iter()
            .filter(|curve| scaled.left().0 <= curve.p0.x && curve.p0.x <= scaled.right().0)
            .collect::<Vec<_>>();
        assert!(!segment_curves.is_empty());
        assert!(
            segment_curves
                .iter()
                .all(|curve| matching_frame_curves.contains(&curve))
        );
        assert!(
            matching_frame_curves
                .iter()
                .all(|curve| segment_curves.contains(curve))
        );
    }
}
