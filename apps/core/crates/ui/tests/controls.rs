//! Exercise the public controls with a view that owns its own state and actions.
#![cfg(debug_assertions)]

use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, ParentElement as _, Render, TestAppContext, VisualTestContext, Window,
    px, size,
};
use ui::{Colors, Root, action_button, col, inspector, palette, theme};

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
    cx.update(ui::init);
    let mut host = None;
    let window = cx.open_window(size(px(240.), px(160.)), |w, cx| {
        theme::set_theme(Colors::new(true), theme::DEFAULT_FONT_FAMILY.into(), w, cx);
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
        if id == "bold" {
            for (key, checked) in [("enter", false), ("space", true)] {
                view.update(|w, cx| w.draw(cx).clear(cx));
                let keystroke = Keystroke::parse(key).unwrap();
                view.simulate_event(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                });
                view.simulate_event(KeyUpEvent { keystroke });
                view.update(|_, cx| assert_eq!(host.read(cx).bold, checked));
            }
        }
    }
}

#[gpui::test]
fn framed_controls_share_rest_and_hover_after_theme_changes(cx: &mut TestAppContext) {
    use gpui::{Entity, Styled as _, div, point};
    use gpui_component::select::{Select, SelectState};
    use ui::{Button, ComboControl, Input, InputState, NumberControl};

    const SELECTORS: [&str; 6] = [
        "outline-proof",
        "field-proof",
        "combo-proof",
        "number-proof",
        "native-proof",
        "select-proof",
    ];

    struct Controls {
        fields: [Entity<InputState>; 4],
        select: Entity<SelectState<Vec<String>>>,
    }

    impl Render for Controls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let c = palette(cx);
            let [field, combo, number, native] = &self.fields;
            let controls = [
                Button::new("outlined", "Button")
                    .outline()
                    .w_full()
                    .h(px(32.))
                    .into_any_element(),
                ui::field(field, false, |input| ui::input_height(input, px(32.)))
                    .m(px(-ui::FIELD_GUTTER))
                    .into_any_element(),
                ComboControl::new(
                    "combo",
                    combo,
                    "Combo",
                    ComboControl::trigger("toggle", "Options", true, c),
                )
                .build()
                .m(px(-ui::FIELD_GUTTER))
                .into_any_element(),
                NumberControl::new(number, "Number", "")
                    .height(px(32.))
                    .build()
                    .m(px(-ui::FIELD_GUTTER))
                    .into_any_element(),
                Input::new(native).into_any_element(),
                Select::new(&self.select).into_any_element(),
            ];
            col().w(px(160.)).p(px(12.)).gap(px(6.)).children(
                SELECTORS
                    .into_iter()
                    .zip(controls)
                    .map(|(selector, control)| {
                        div()
                            .id(selector)
                            .debug_selector(move || selector.into())
                            .h(px(32.))
                            .child(control)
                    }),
            )
        }
    }

    cx.update(|cx| {
        ui::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = cx.open_window(size(px(220.), px(260.)), |w, cx| {
        let fields = std::array::from_fn(|_| cx.new(|cx| InputState::new(w, cx)));
        let select = cx.new(|cx| SelectState::new(vec!["Option".into()], None, w, cx));
        let view = cx.new(|_| Controls { fields, select });
        Root::new(view, w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let assert_fill =
        |view: &mut VisualTestContext, selector: &'static str, color: gpui::Rgba| {
            let bounds = view.debug_bounds(selector).unwrap();
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let bounds = bounds.scale(w.scale_factor());
                let matches = |painted: gpui::Bounds<gpui::ScaledPixels>| {
                    painted.contains(&bounds.center()) && painted.size.width <= bounds.size.width
                };
                let color = Some(color.into());
                let scene = w.rendered_scene();
                let mut paints = Vec::new();
                let mut curves = Vec::new();
                let mut tiles = Vec::new();
                for path in &scene.paths {
                    path.append_to(&mut paints, &mut curves, &mut tiles);
                }
                assert!(
                    paints
                        .iter()
                        .any(|paint| matches(paint.bounds) && paint.color.as_solid() == color)
                        || scene.quads.iter().any(|quad| matches(quad.bounds)
                            && quad.background.as_solid() == color),
                    "{selector} did not paint {color:?}"
                );
            });
        };
    let custom = theme::ThemeValues {
        background: 0x1e1e2e,
        foreground: 0xcdd6f4,
        contrast: 85,
        ..theme::ThemeValues::base(true)
    };
    for colors in [Colors::new(true), custom.colors(true), Colors::new(false)] {
        view.simulate_mouse_move(point(px(205.), px(250.)), None, Modifiers::default());
        view.update(|w, cx| {
            theme::set_theme(colors, theme::DEFAULT_FONT_FAMILY.into(), w, cx);
            w.draw(cx).clear(cx);
        });
        for selector in SELECTORS {
            assert_fill(&mut view, selector, colors.controls.background);
            let center = view.debug_bounds(selector).unwrap().center();
            view.simulate_mouse_move(center, None, Modifiers::default());
            assert_fill(&mut view, selector, colors.controls.hover);
        }
    }
}

#[gpui::test]
fn number_buttons_and_keys_edit_the_same_bounded_draft(cx: &mut TestAppContext) {
    use gpui::{Entity, Styled as _};
    use gpui_component::input::InputEvent;
    use ui::{InputState, NumberControl};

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

    cx.update(ui::init);
    let mut host = None;
    let window = cx.open_window(size(px(240.), px(160.)), |w, cx| {
        theme::set_theme(Colors::new(false), theme::DEFAULT_FONT_FAMILY.into(), w, cx);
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
fn number_control_aligns_left_padding_with_choice_triggers(cx: &mut TestAppContext) {
    use gpui::{Entity, Styled as _, div};
    use ui::{Button, InputState, NumberControl, choice};

    struct PrintLike {
        copies: Entity<InputState>,
    }

    impl Render for PrintLike {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            col()
                .w(px(200.))
                .p(px(16.))
                .gap(px(8.))
                .child(
                    NumberControl::new(&self.copies, "Copies", "")
                        .height(px(32.))
                        .build()
                        .m(px(-ui::FIELD_GUTTER)),
                )
                .child(
                    Button::new("sides", "Sides")
                        .outline()
                        .w_full()
                        .h(px(32.))
                        .px(choice::TRIGGER_PADDING)
                        .justify_between()
                        .child(
                            div()
                                .debug_selector(|| "sides-value".into())
                                .child("One-sided"),
                        ),
                )
        }
    }

    cx.update(ui::init);
    let mut host = None;
    let window = cx.open_window(size(px(260.), px(160.)), |w, cx| {
        theme::set_theme(Colors::new(false), theme::DEFAULT_FONT_FAMILY.into(), w, cx);
        let copies = cx.new(|cx| InputState::new(w, cx).default_value("2"));
        let view = cx.new(|_| PrintLike { copies });
        host = Some(view.clone());
        Root::new(view, w, cx)
    });
    let host = host.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));

    let number = view.debug_bounds("number-Copies").unwrap();
    let sides = view.debug_bounds("sides").unwrap();
    let sides_value = view.debug_bounds("sides-value").unwrap();
    let number_text = view.update(|_, cx| host.read(cx).copies.read(cx).text_bounds().unwrap());

    assert_eq!(number.left(), sides.left());
    assert_eq!(number.right(), sides.right());
    assert_eq!(number.size.height, sides.size.height);
    assert_eq!(
        number_text.left(),
        sides_value.left(),
        "number text ({:?}) should align with choice trigger text ({:?})",
        number_text,
        sides_value,
    );
}

#[gpui::test]
fn number_and_combo_controls_omit_internal_dividers_and_align_with_choice_triggers(
    cx: &mut TestAppContext,
) {
    use gpui::{Entity, Styled as _, div};
    use ui::{Button, ComboControl, InputState, NumberControl, choice};

    struct Inputs {
        spacing: Entity<InputState>,
        size: Entity<InputState>,
    }

    impl Render for Inputs {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let c = palette(cx);
            let combo_trigger = ComboControl::trigger("combo-toggle", "Options", true, c)
                .debug_selector(|| "combo-toggle".into());
            let number_trailing = ComboControl::trigger("number-presets", "Presets", true, c)
                .debug_selector(|| "number-presets".into());
            col()
                .w(px(200.))
                .p(px(16.))
                .gap(px(8.))
                .child(
                    NumberControl::new(&self.spacing, "Before", "pt")
                        .height(px(32.))
                        .trailing(number_trailing)
                        .build()
                        .m(px(-ui::FIELD_GUTTER)),
                )
                .child(
                    ComboControl::new("combo-size", &self.size, "Size", combo_trigger)
                        .build()
                        .m(px(-ui::FIELD_GUTTER)),
                )
                .child(
                    Button::new("choice", "Choice")
                        .outline()
                        .w_full()
                        .h(px(32.))
                        .px(choice::TRIGGER_PADDING)
                        .justify_between()
                        .child(
                            div()
                                .debug_selector(|| "choice-value".into())
                                .child("Normal"),
                        ),
                )
        }
    }

    cx.update(ui::init);
    let mut host = None;
    let window = cx.open_window(size(px(260.), px(220.)), |w, cx| {
        theme::set_theme(Colors::new(true), theme::DEFAULT_FONT_FAMILY.into(), w, cx);
        let spacing = cx.new(|cx| InputState::new(w, cx).default_value("0"));
        let size = cx.new(|cx| InputState::new(w, cx).default_value("11"));
        let view = cx.new(|_| Inputs { spacing, size });
        host = Some(view.clone());
        Root::new(view, w, cx)
    });
    let host = host.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));

    let number = view.debug_bounds("number-Before").unwrap();
    let combo = view.debug_bounds("combo-size").unwrap();
    let combo_toggle = view.debug_bounds("combo-toggle").unwrap();
    let choice = view.debug_bounds("choice").unwrap();
    let choice_value = view.debug_bounds("choice-value").unwrap();
    let combo_text = view.update(|_, cx| host.read(cx).size.read(cx).text_bounds().unwrap());

    assert_eq!(combo.left(), choice.left());
    assert_eq!(combo.right(), choice.right());
    assert_eq!(combo.size.height, choice.size.height);
    assert_eq!(combo_toggle.size, size(px(22.), px(30.)));
    assert_eq!(combo_toggle.right(), combo.right() - px(1.));
    assert_eq!(combo_text.left(), choice_value.left());

    view.update(|w, cx| {
        let line: gpui::Hsla = palette(cx).line.into();
        let scale = w.scale_factor();
        let number_scaled = number.scale(scale);
        let combo_scaled = combo.scale(scale);
        for quad in &w.rendered_scene().quads {
            if quad.border_color == line {
                assert!(
                    !number_scaled.contains(&quad.bounds.center()),
                    "unexpected internal divider border inside NumberControl: {:?}",
                    quad.bounds
                );
                assert!(
                    !combo_scaled.contains(&quad.bounds.center()),
                    "unexpected internal divider border inside ComboControl: {:?}",
                    quad.bounds
                );
            }
        }
    });
}

#[gpui::test]
fn choices_keep_the_current_row_visible_and_align_with_the_field(cx: &mut TestAppContext) {
    use gpui::{Styled as _, div};
    use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
    use ui::Button;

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
                    .child(ui::icon("chevron-down", 12.))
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

    cx.update(ui::init);
    let window = cx.open_window(size(px(360.), px(260.)), |w, cx| {
        theme::set_theme(Colors::new(true), theme::DEFAULT_FONT_FAMILY.into(), w, cx);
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

#[gpui::test]
fn truncated_button_labels_keep_room_for_descenders(cx: &mut TestAppContext) {
    use gpui::{Styled as _, div};
    use ui::Button;

    struct Labels;

    impl Render for Labels {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let entry = |id: &'static str, font_size: f32, label: &'static str| {
                Button::new(id, label)
                    .w(px(140.))
                    .h(px(32.))
                    .px(px(4.))
                    .justify_start()
                    .text_size(px(font_size))
                    .child(
                        div()
                            .debug_selector(move || format!("{id}-label"))
                            .min_w_0()
                            .truncate()
                            .child(label),
                    )
            };
            col()
                .child(entry("twelve", 12., "Blank page"))
                .child(entry("thirteen", 13., "Page Setup"))
                .child(entry("fourteen", 14., "Page numbers"))
        }
    }

    cx.update(ui::init);
    let window = cx.open_window(size(px(240.), px(160.)), |w, cx| {
        theme::set_theme(Colors::new(false), theme::DEFAULT_FONT_FAMILY.into(), w, cx);
        Root::new(cx.new(|_| Labels), w, cx)
    });
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.update(|w, cx| w.draw(cx).clear(cx));

    for (id, font_size, text) in [
        ("twelve-label", 12., "Blank page"),
        ("thirteen-label", 13., "Page Setup"),
        ("fourteen-label", 14., "Page numbers"),
    ] {
        let bounds = view.debug_bounds(id).unwrap();
        let glyph_height = view.update(|w, _| {
            let run = w.text_style().to_run(text.len());
            let line = w
                .text_system()
                .layout_line(text, px(font_size), &[run], None);
            line.ascent + line.descent
        });
        assert!(
            bounds.size.height >= px(font_size * 1.35) && bounds.size.height >= glyph_height,
            "{id}: truncated label height {:?} (font_size={font_size}, glyph_height={glyph_height:?})",
            bounds.size.height,
        );
    }
}

#[gpui::test]
fn collapsible_animates_height_and_unmounts_when_settled_closed(cx: &mut TestAppContext) {
    use gpui::{Styled as _, div};
    use std::time::Duration;
    use ui::collapsible;

    struct Section {
        open: bool,
    }

    impl Render for Section {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let toggle = action_button(
                "section-toggle",
                "Appearance",
                cx.listener(|this, _, _, cx| {
                    this.open = !this.open;
                    cx.notify();
                }),
            )
            .debug_selector(|| "section-toggle".into())
            .disclosure(self.open, "Appearance");
            col()
                .child(toggle)
                .child(collapsible(
                    "section-toggle",
                    self.open,
                    div().debug_selector(|| "section-body".into()).h(px(80.)),
                ))
                .child(div().debug_selector(|| "after".into()).h(px(20.)))
        }
    }

    cx.update(ui::init);
    cx.update(|cx| cx.set_reduce_motion(false));
    let mut host = None;
    let window = cx.open_window(size(px(240.), px(240.)), |w, cx| {
        theme::set_theme(Colors::new(true), theme::DEFAULT_FONT_FAMILY.into(), w, cx);
        let view = cx.new(|_| Section { open: true });
        host = Some(view.clone());
        Root::new(view, w, cx)
    });
    let host = host.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| {
        view.update(|w, cx| w.draw(cx).clear(cx));
    };

    // Initial open render settles at full height without animating in.
    draw(&mut view);
    let open_after_y = view.debug_bounds("after").unwrap().origin.y;
    let header_bottom = view.debug_bounds("section-toggle").unwrap().bottom();
    assert_eq!(open_after_y - header_bottom, px(80.));

    // Collapsing animates through intermediate heights before unmounting.
    view.update(|_, cx| {
        host.update(cx, |this, cx| {
            this.open = false;
            cx.notify();
        });
    });
    draw(&mut view);
    cx.background_executor
        .advance_clock(Duration::from_millis(50));
    draw(&mut view);
    let mid_close_y = view.debug_bounds("after").unwrap().origin.y;
    assert!(
        mid_close_y > header_bottom && mid_close_y < open_after_y,
        "expected intermediate height while closing, got after.y={mid_close_y:?} between {header_bottom:?} and {open_after_y:?}"
    );

    cx.background_executor
        .advance_clock(Duration::from_millis(150));
    draw(&mut view);
    assert!(view.debug_bounds("section-body").is_none());
    assert_eq!(view.debug_bounds("after").unwrap().origin.y, header_bottom);

    // Expanding animates back from 0 through intermediate heights to full height.
    view.update(|_, cx| {
        host.update(cx, |this, cx| {
            this.open = true;
            cx.notify();
        });
    });
    draw(&mut view);
    cx.background_executor
        .advance_clock(Duration::from_millis(50));
    draw(&mut view);
    let mid_open_y = view.debug_bounds("after").unwrap().origin.y;
    assert!(
        mid_open_y > header_bottom && mid_open_y < open_after_y,
        "expected intermediate height while opening, got after.y={mid_open_y:?} between {header_bottom:?} and {open_after_y:?}"
    );

    // Reversing mid-open continues smoothly without jumping to full height or 0.
    view.update(|_, cx| {
        host.update(cx, |this, cx| {
            this.open = false;
            cx.notify();
        });
    });
    draw(&mut view);
    let reverse_start_y = view.debug_bounds("after").unwrap().origin.y;
    assert!(
        (reverse_start_y - mid_open_y).abs() < px(1.),
        "reversing should start from the current height ({mid_open_y:?}), got {reverse_start_y:?}"
    );

    cx.background_executor
        .advance_clock(Duration::from_millis(250));
    draw(&mut view);
    assert!(view.debug_bounds("section-body").is_none());
}

#[gpui::test]
fn collapsible_respects_reduce_motion(cx: &mut TestAppContext) {
    use gpui::{Styled as _, div};
    use ui::collapsible;

    struct Section {
        open: bool,
    }

    impl Render for Section {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            col()
                .child(div().debug_selector(|| "header".into()).h(px(32.)))
                .child(collapsible(
                    "reduced-section",
                    self.open,
                    div().debug_selector(|| "body".into()).h(px(64.)),
                ))
                .child(div().debug_selector(|| "after".into()).h(px(20.)))
        }
    }

    cx.update(ui::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut host = None;
    let window = cx.open_window(size(px(240.), px(240.)), |w, cx| {
        theme::set_theme(Colors::new(true), theme::DEFAULT_FONT_FAMILY.into(), w, cx);
        let view = cx.new(|_| Section { open: false });
        host = Some(view.clone());
        Root::new(view, w, cx)
    });
    let host = host.unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    let draw = |view: &mut VisualTestContext| {
        view.update(|w, cx| w.draw(cx).clear(cx));
    };

    draw(&mut view);
    let header_bottom = view.debug_bounds("header").unwrap().bottom();
    assert!(view.debug_bounds("body").is_none());
    assert_eq!(view.debug_bounds("after").unwrap().origin.y, header_bottom);

    view.update(|_, cx| {
        host.update(cx, |this, cx| {
            this.open = true;
            cx.notify();
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("body").is_some());
    assert_eq!(
        view.debug_bounds("after").unwrap().origin.y,
        header_bottom + px(64.)
    );

    view.update(|_, cx| {
        host.update(cx, |this, cx| {
            this.open = false;
            cx.notify();
        });
    });
    draw(&mut view);
    assert!(view.debug_bounds("body").is_none());
    assert_eq!(view.debug_bounds("after").unwrap().origin.y, header_bottom);
}
