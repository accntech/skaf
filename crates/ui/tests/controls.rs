//! Exercise the public controls with a view that owns its own state and actions.
#![cfg(debug_assertions)]

use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, Modifiers, ParentElement as _,
    Render, TestAppContext, VisualTestContext, Window, px, size,
};
use skaf_ui::{Colors, Root, action_button, col, inspector, palette, theme};

#[derive(Default)]
struct Formatting {
    bold: bool,
}

impl Render for Formatting {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bold =
            inspector::checkbox("bold", "Bold", self.bold, palette(cx), cx, |view, _, cx| {
                view.bold = !view.bold;
                cx.notify();
            })
            .debug_selector(|| "bold".into());
        let reset = action_button(
            "reset",
            "Reset",
            cx.listener(|view, _, _, cx| {
                view.bold = false;
                cx.notify();
            }),
        )
        .labeled("", "Reset")
        .enabled(self.bold);
        col().child(bold).child(reset)
    }
}

#[gpui::test]
fn inspector_and_button_update_the_host_view(cx: &mut TestAppContext) {
    cx.update(skaf_ui::init);
    let mut host = None;
    let window = cx.open_window(size(px(240.), px(160.)), |w, cx| {
        theme::set_theme(Colors::new(true), w, cx);
        let view = cx.new(|_| Formatting::default());
        host = Some(view.clone());
        Root::new(view, w, cx)
    });
    let host = host.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    for (id, expected) in [("bold", true), ("reset", false)] {
        view.update(|w, cx| w.draw(cx).clear(cx));
        let center = view.debug_bounds(id).unwrap().center();
        view.simulate_click(center, Modifiers::default());
        view.update(|_, cx| {
            assert!(palette(cx).dark);
            assert_eq!(host.read(cx).bold, expected);
        });
    }
}
