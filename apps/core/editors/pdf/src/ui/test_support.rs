use gpui::{PathCurve, PathPaint, Window};

pub fn painted(window: &Window) -> impl Iterator<Item = (PathPaint, Vec<PathCurve>)> {
    window.rendered_scene().paths.iter().map(|path| {
        let mut paints = vec![];
        let mut curves = vec![];
        path.append_to(&mut paints, &mut curves, &mut vec![]);
        (paints[0], curves)
    })
}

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
