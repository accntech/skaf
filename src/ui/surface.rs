//! Baya PDF surfaces use a continuous curve at the junction with each straight edge.
//! GPUI's rounded quads are still useful for the soft, blurred shadows underneath.
use gpui::{
    App, Bounds, Canvas, Div, ElementId, FocusHandle, Hsla, InteractiveElement, ParentElement,
    PathBuilder, Pixels, Point, Rgba, Stateful, Styled, Window, canvas, div, point, px,
};
#[cfg(test)]
use gpui::{ContentMask, PaintedPath, PathCurve, PathPaint, black, size};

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

fn contour(path: &mut PathBuilder, b: Bounds<Pixels>, radius: Pixels, bottom_only: bool) {
    // A squircle turns more gradually, so start farther along each edge
    // for the same apparent radius. Opposing corners must never overlap.
    let reach = (radius * 1.65)
        .min(b.size.width * 0.5)
        .min(b.size.height * 0.5);
    let x = point(reach, px(0.));
    let y = point(px(0.), reach);
    path.move_to(b.origin + if bottom_only { Point::default() } else { x });
    if bottom_only {
        path.line_to(b.top_right());
    } else {
        corner(path, b.top_right(), -x, y);
    }
    corner(path, b.bottom_right(), -y, -x);
    corner(path, b.bottom_left(), x, -y);
    if !bottom_only {
        corner(path, b.origin, y, x);
    }
    path.close();
}

fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    radius: Pixels,
    bottom_only: bool,
    inset: Pixels,
    color: Hsla,
) {
    if color.is_transparent() || bounds.is_empty() {
        return;
    }
    let scale = window.scale_factor();
    let snap = |p: Pixels| (p * scale).round() / scale;
    let b = Bounds::from_corners(bounds.origin.map(snap), bounds.bottom_right().map(snap));
    let mut path = PathBuilder::fill();
    contour(&mut path, b, radius, bottom_only);
    // Even-odd filling leaves a transparent center for borders and focus rings.
    if inset > px(0.) && !b.inset(inset).is_empty() {
        contour(
            &mut path,
            b.inset(inset),
            (radius - inset).max(px(0.)),
            bottom_only,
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
    fn squircle(self, radius: Pixels, color: impl Into<Hsla>) -> Self {
        self.rounded(radius).child(fill(radius, color))
    }

    fn squircle_frame(self, radius: Pixels, color: impl Into<Hsla>, edge: impl Into<Hsla>) -> Self {
        self.rounded(radius)
            .border_1()
            .child(fill(radius, color).inset(px(-1.)))
            .child(outline(radius, px(1.), edge))
    }
}

impl<T: Styled + ParentElement> SurfaceExt for T {}

fn fill(radius: Pixels, color: impl Into<Hsla>) -> Canvas<()> {
    let color = color.into();
    canvas(
        |_, _, _| (),
        move |b, _, w, _| paint(w, b, radius, false, px(0.), color),
    )
    .absolute()
    .inset_0()
}

pub fn footer(color: Rgba) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |b, _, w, _| {
            paint(w, b, DIALOG - px(1.), true, px(0.), color.into());
        },
    )
    .absolute()
    .inset_0()
}

pub fn outline(radius: Pixels, width: Pixels, color: impl Into<Hsla>) -> Canvas<()> {
    let color = color.into();
    canvas(
        |_, _, _| (),
        move |b, _, w, _| paint(w, b, radius, false, width, color),
    )
    .absolute()
    .inset(-width)
}

pub const GROUP: &str = "baya-pdf-control";

/// An isolated background layer uses the group's current colors, like a
/// tinted SVG. GPUI owns hover, press and drag state on the actual control.
pub fn face(fill: Hsla, border: Hsla) -> Stateful<Div> {
    div()
        .id("face")
        .absolute()
        .inset(px(-1.))
        .text_color(fill)
        .text_bg(border)
        .child(
            canvas(
                |_, _, _| (),
                |b, _, w, _| {
                    let colors = w.text_style();
                    paint(w, b, CONTROL, false, px(0.), colors.color);
                    if let Some(border) = colors.background_color {
                        paint(w, b, CONTROL, false, px(1.), border);
                    }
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

#[cfg(test)]
pub fn painted(window: &Window) -> impl Iterator<Item = (PathPaint, Vec<PathCurve>)> {
    window.rendered_scene().paths.iter().map(|path| {
        let mut paints = vec![];
        let mut curves = vec![];
        path.append_to(&mut paints, &mut curves, &mut vec![]);
        (paints[0], curves)
    })
}

#[cfg(test)]
pub fn assert_menu_contours(view: &mut gpui::VisualTestContext) {
    view.update(|w, cx| w.draw(cx).clear(cx));
    for selector in ["menu-panel", "menu-highlight"] {
        let bounds = view
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        view.update(|w, _| {
            let expected = bounds.scale(w.scale_factor());
            assert!(
                painted(w).any(|(paint, curves)| paint.bounds == expected && curves.len() >= 32),
                "{selector} must paint a continuous contour at {expected:?}"
            );
        });
    }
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
        contour(&mut builder, bounds, radius, false);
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
