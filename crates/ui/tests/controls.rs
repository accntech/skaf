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

#[gpui::test]
fn number_buttons_and_keys_edit_the_same_bounded_draft(cx: &mut TestAppContext) {
    use gpui::{Entity, Styled as _};
    use gpui_component::input::InputEvent;
    use skaf_ui::{InputState, NumberControl};

    struct Percent {
        input: Entity<InputState>,
        changes: usize,
    }

    impl Render for Percent {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            NumberControl::new(&self.input, "Opacity", "%")
                .range(0., 100., 0.1)
                .build()
                .w(px(112.))
        }
    }

    cx.update(skaf_ui::init);
    let mut host = None;
    let window = cx.open_window(size(px(240.), px(160.)), |w, cx| {
        theme::set_theme(Colors::new(false), w, cx);
        let input = cx.new(|cx| InputState::new(w, cx).default_value("99.9"));
        let view = cx.new(|cx: &mut Context<Percent>| {
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.changes += 1;
                    cx.notify();
                }
            })
            .detach();
            Percent { input, changes: 0 }
        });
        host = Some(view.clone());
        Root::new(view, w, cx)
    });
    let host = host.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let check = |view: &mut VisualTestContext, expected: &str, changes| {
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let host = host.read(cx);
            assert_eq!(host.input.read(cx).value().as_str(), expected);
            assert_eq!(host.changes, changes);
        });
    };
    check(&mut view, "99.9", 0);
    let up = view.debug_bounds("Increase opacity").unwrap().center();
    let down = view.debug_bounds("Decrease opacity").unwrap().center();
    assert_eq!(up.x, down.x);
    assert!(up.y < down.y);
    view.simulate_click(up, Modifiers::default());
    check(&mut view, "100", 1);
    view.simulate_click(up, Modifiers::default());
    check(&mut view, "100", 1);
    view.simulate_click(down, Modifiers::default());
    check(&mut view, "99.9", 2);
    view.simulate_keystrokes("down");
    check(&mut view, "99.8", 3);
    view.simulate_keystrokes("up");
    check(&mut view, "99.9", 4);
    view.simulate_keystrokes("enter");
    view.update(|_, cx| {
        assert_eq!(host.read(cx).input.read(cx).value().as_str(), "99.9");
    });
}

#[gpui::test]
fn choices_keep_the_current_row_visible_and_align_with_the_field(cx: &mut TestAppContext) {
    use gpui::{Styled as _, div};
    use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
    use skaf_ui::Button;

    struct Choices;

    impl Render for Choices {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let field = |id: &'static str, width| {
                Button::new(id, "Style")
                    .outline()
                    .h(px(32.))
                    .w(px(width))
                    .px(px(8.))
                    .justify_between()
                    .child(
                        div()
                            .debug_selector(move || format!("{id}-value"))
                            .child("Pie"),
                    )
                    .child(skaf_ui::icon("chevron-down", 12.))
                    .choice_menu(|menu, _, _| {
                        menu.item(PopupMenuItem::new("3D Stacked Column").on_click(|_, _, _| {}))
                            .item(
                                PopupMenuItem::element(|_, _| {
                                    div().debug_selector(|| "current-value".into()).child("Pie")
                                })
                                .accessibility_label("Pie")
                                .checked(true)
                                .on_click(|_, _, _| {}),
                            )
                    })
            };
            col()
                .w_full()
                .items_end()
                .p(px(16.))
                .child(field("wide", 230.))
                .child(field("narrow", 80.))
        }
    }

    cx.update(skaf_ui::init);
    let window = cx.open_window(size(px(360.), px(260.)), |w, cx| {
        theme::set_theme(Colors::new(true), w, cx);
        w.activate_window();
        Root::new(cx.new(|_| Choices), w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |v: &mut VisualTestContext| {
        v.run_until_parked();
        v.update(|w, cx| w.draw(cx).clear(cx));
    };
    draw(&mut view);
    for id in ["wide", "narrow"] {
        let field = view.debug_bounds(id).unwrap();
        view.simulate_click(field.center(), Modifiers::default());
        draw(&mut view);
        let menu = view.debug_bounds("menu-panel").unwrap();
        assert_eq!(menu.right(), field.right(), "{id} {menu:?} {field:?}");
        let value = view.debug_bounds("current-value").unwrap();
        if id == "wide" {
            assert_eq!(menu.left(), field.left());
            assert_eq!(
                value.left(),
                view.debug_bounds("wide-value").unwrap().left()
            );
        } else {
            assert!(menu.left() < field.left());
        }
        view.simulate_keystrokes("down");
        draw(&mut view);
        let selected = view.debug_bounds("menu-current").unwrap();
        let cursor = view.debug_bounds("menu-highlight").unwrap();
        assert!(selected.contains(&value.center()));
        assert!(cursor.bottom() <= selected.top());
        view.simulate_keystrokes("escape");
        draw(&mut view);
        assert!(view.debug_bounds("menu-panel").is_none());
    }
}
