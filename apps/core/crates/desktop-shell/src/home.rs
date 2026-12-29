//! Home layout. The host supplies actions and recent-file controls.
use gpui::{prelude::*, *};
use ui::{Colors, col, home::Actions, row};

pub fn home(width: f32, name: &'static str, c: Colors, actions: Actions, formats: Div, recents: Div) -> Stateful<Div> {
    let compact = width < 640.;
    let rail = width >= 844.;
    let mut root = row().id("start").flex_1().min_h_0().items_stretch();
    let mut content = col().w_full().max_w(px(1000.)).flex_none().gap(px(if compact { 16. } else { 24. }));
    if rail {
        root = root.child(actions.rail(name, c));
    } else {
        content = content.child(actions.compact_header(name, width < 520.));
    }
    let create = col()
        .gap(px(12.))
        .child(div().text_size(px(if compact { 18. } else { 22. })).font_weight(FontWeight::SEMIBOLD).child("Create new"))
        .child(formats);
    root.child(::ui::smooth_scroll(
        col()
            .id("home-content")
            .flex_1()
            .min_w_0()
            .items_center()
            .overflow_y_scroll()
            .px(px(if compact {
                16.
            } else if width < 940. {
                24.
            } else {
                40.
            }))
            .py(px(if compact { 16. } else { 28. }))
            .child(content.child(create).child(recents)),
    ))
}
