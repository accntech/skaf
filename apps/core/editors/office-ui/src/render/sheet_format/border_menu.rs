use std::{cell::Cell, rc::Rc};

use gpui_base::actions::Cancel;
use gpui_component::{
    Sizable as _, WindowExt as _,
    dialog::{DialogClose, DialogFooter},
    input::InputEvent,
};
use skaf_sheets_engine::BorderStyle;
use ui::{
    InputState,
    color::{STANDARD_COLORS, palette_heading, parse_hex, theme_name},
};

use super::colors::theme_color;
use super::*;
use crate::render::grid::{BorderDrawMode, border_dash_pattern, border_thickness};

const PRESETS: [&[BorderChoice]; 3] = [
    &[
        BorderChoice::Bottom,
        BorderChoice::Top,
        BorderChoice::Left,
        BorderChoice::Right,
    ],
    &[
        BorderChoice::None,
        BorderChoice::All,
        BorderChoice::Outside,
        BorderChoice::ThickBox,
    ],
    &[
        BorderChoice::BottomDouble,
        BorderChoice::ThickBottom,
        BorderChoice::TopBottom,
        BorderChoice::TopThickBottom,
        BorderChoice::TopDoubleBottom,
    ],
];

const LINE_STYLES: &[(BorderStyle, &str)] = &[
    (BorderStyle::Thin, "Thin"),
    (BorderStyle::Hair, "Hairline"),
    (BorderStyle::Dotted, "Dotted"),
    (BorderStyle::Dashed, "Dashed"),
    (BorderStyle::DashDot, "Dash-dot"),
    (BorderStyle::DashDotDot, "Dash-dot-dot"),
    (BorderStyle::Double, "Double"),
    (BorderStyle::Medium, "Medium"),
    (BorderStyle::MediumDashed, "Medium dashed"),
    (BorderStyle::MediumDashDot, "Medium dash-dot"),
    (BorderStyle::MediumDashDotDot, "Medium dash-dot-dot"),
    (BorderStyle::SlantDashDot, "Slanted dash-dot"),
    (BorderStyle::Thick, "Thick"),
];

impl SheetFormatting {
    pub(super) fn border_options(
        &self,
        menu: PopupMenu,
        w: &mut Window,
        cx: &mut Context<PopupMenu>,
        flyout: Option<&Entity<flyout::Flyout>>,
    ) -> PopupMenu {
        let mut menu = menu
            .accessibility_label("Cell borders")
            .min_w(px(240.))
            .max_h(menu_height(w))
            .scrollable(true)
            .label("Borders");
        for (index, group) in PRESETS.into_iter().enumerate() {
            if index != 0 {
                menu = menu.separator();
            }
            for &choice in group {
                let (label, symbol) = choice.presentation();
                let target = self.target.clone();
                menu = menu.item(border_item(flyout, label, symbol, move |w, cx| {
                    target.apply_border(choice, w, cx);
                }));
            }
        }
        menu = menu.separator().label("Draw borders");
        for (mode, label, symbol) in [
            (BorderDrawMode::Outline, "Draw border", "sheet-border-draw"),
            (
                BorderDrawMode::Grid,
                "Draw border grid",
                "sheet-border-draw-grid",
            ),
            (BorderDrawMode::Erase, "Erase border", "eraser"),
        ] {
            let target = self.target.clone();
            menu = menu.item(border_item(flyout, label, symbol, move |w, cx| {
                target.set_border_draw_mode(mode, w, cx);
            }));
        }
        let color_target = self.target.clone();
        let style_target = self.target.clone();
        let dialog_target = self.target.clone();
        let (ink, theme, c) = (self.border_ink, self.border_theme, self.c);
        menu.submenu_with_icon(
            Some(icon("sheet-border-color", 16.)),
            "Line color",
            w,
            cx,
            move |menu, w, _| color_options(menu, w, color_target.clone(), ink.color, theme, c),
        )
        .submenu_with_icon(
            Some(icon("sheet-border-style", 16.)),
            "Line style",
            w,
            cx,
            move |menu, w, _| {
                let target = style_target.clone();
                line_options(menu, w, ink.style, c, move |style, w, cx| {
                    target.set_border_style(style, w, cx);
                })
            },
        )
        .separator()
        .item(border_item(
            flyout,
            "More borders…",
            "sliders-horizontal",
            move |w, cx| {
                open_more_borders(dialog_target.clone(), ink, c, w, cx);
            },
        ))
    }
}

fn menu_height(w: &Window) -> Pixels {
    (w.viewport_size().height - px(100.)).max(px(100.))
}

fn border_item(
    flyout: Option<&Entity<flyout::Flyout>>,
    label: &'static str,
    symbol: &'static str,
    choose: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let item = if let Some(flyout) = flyout {
        flyout::item(
            flyout,
            label,
            move || div().flex().items_center().child(label),
            choose,
        )
    } else {
        PopupMenuItem::new(label).on_click(move |_, w, cx| choose(w, cx))
    };
    item.icon(icon(symbol, 16.))
}

fn color_options(
    menu: PopupMenu,
    w: &Window,
    target: StyleTarget,
    selected: Option<u32>,
    theme: [u32; 12],
    c: Colors,
) -> PopupMenu {
    let automatic = target.clone();
    let theme_target = target.clone();
    let standard_target = target.clone();
    menu.min_w(px(250.))
        .max_h(menu_height(w))
        .scrollable(true)
        .item(PopupMenuItem::new("Automatic").on_click(move |_, w, cx| {
            automatic.set_border_color(None, w, cx);
        }))
        .separator()
        .item(
            PopupMenuItem::element(move |_, _| {
                let base = row()
                    .gap(px(1.))
                    .children(
                        theme[..10]
                            .iter()
                            .copied()
                            .enumerate()
                            .map(|(index, color)| {
                                color_swatch(
                                    &theme_target,
                                    ("border-theme", index),
                                    theme_name(index),
                                    color,
                                    selected,
                                )
                            }),
                    );
                col()
                    .gap(px(4.))
                    .py(px(4.))
                    .child(palette_heading("Theme colors", c))
                    .child(base)
                    .child(col().children((1..=5).map(|shade| {
                        row()
                            .gap(px(1.))
                            .children(theme[..10].iter().copied().enumerate().map(
                                |(index, color)| {
                                    color_swatch(
                                        &theme_target,
                                        ("border-theme", shade * 10 + index),
                                        format!("{}, shade {shade}", theme_name(index)),
                                        theme_color(color, shade),
                                        selected,
                                    )
                                },
                            ))
                    })))
            })
            .accessibility_label("Theme colors"),
        )
        .item(
            PopupMenuItem::element(move |_, _| {
                col()
                    .gap(px(4.))
                    .py(px(4.))
                    .child(palette_heading("Standard colors", c))
                    .child(
                        row()
                            .gap(px(1.))
                            .children(STANDARD_COLORS.into_iter().enumerate().map(
                                |(index, (label, color))| {
                                    color_swatch(
                                        &standard_target,
                                        ("border-standard", index),
                                        label.into(),
                                        color,
                                        selected,
                                    )
                                },
                            )),
                    )
            })
            .accessibility_label("Standard colors"),
        )
        .separator()
        .item(
            PopupMenuItem::new("More colors…").on_click(move |_, w, cx| {
                open_more_colors(target.clone(), selected, c, w, cx);
            }),
        )
}

fn color_swatch(
    target: &StyleTarget,
    id: (&'static str, usize),
    label: String,
    color: u32,
    selected: Option<u32>,
) -> Button {
    let target = target.clone();
    let label = format!("{label} · #{color:06X}");
    action_button(id, label.clone(), move |_, w, cx| {
        cx.stop_propagation();
        w.dispatch_action(Box::new(Cancel), cx);
        target.set_border_color(Some(color), w, cx);
    })
    .tip(label)
    .size(px(22.))
    .color_option(rgb(color), px(17.), false)
    .selected(selected == Some(color))
}

fn line_options(
    mut menu: PopupMenu,
    w: &Window,
    selected: Option<BorderStyle>,
    c: Colors,
    choose: impl Fn(Option<BorderStyle>, &mut Window, &mut App) + 'static,
) -> PopupMenu {
    let choose = Rc::new(choose);
    let clear = choose.clone();
    menu = menu
        .min_w(px(122.))
        .max_h(menu_height(w))
        .scrollable(true)
        .item(PopupMenuItem::new("None").on_click(move |_, w, cx| clear(None, w, cx)))
        .separator();
    for &(style, label) in LINE_STYLES {
        let choose = choose.clone();
        let color = if Some(style) == selected {
            c.accent
        } else {
            c.fg
        };
        menu = menu.item(
            PopupMenuItem::element(move |_, _| stroke_preview(style, color).w(px(100.)))
                .accessibility_label(label)
                .on_click(move |_, w, cx| choose(Some(style), w, cx)),
        );
    }
    menu
}

fn stroke_preview(style: BorderStyle, color: Rgba) -> Div {
    div().h(px(16.)).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let y = bounds.origin.y + bounds.size.height / 2.;
                paint_stroke(
                    w,
                    bounds.origin.x,
                    bounds.bottom_right().x,
                    y,
                    false,
                    style,
                    color,
                );
            },
        )
        .size_full(),
    )
}

fn paint_stroke(
    w: &mut Window,
    start: Pixels,
    end: Pixels,
    cross: Pixels,
    vertical: bool,
    style: BorderStyle,
    color: Rgba,
) {
    let mut paint = |start, cross, length, thickness| {
        let bounds = if vertical {
            Bounds::new(point(cross, start), size(thickness, length))
        } else {
            Bounds::new(point(start, cross), size(length, thickness))
        };
        w.paint_quad(fill(bounds, color));
    };
    if style == BorderStyle::Double {
        paint(start, cross - px(1.5), end - start, px(1.));
        paint(start, cross + px(0.5), end - start, px(1.));
        return;
    }
    let thickness = px(border_thickness(style));
    let cross = cross - thickness / 2.;
    let dash = border_dash_pattern(style);
    if dash.is_empty() {
        paint(start, cross, end - start, thickness);
        return;
    }
    let mut offset = start;
    for pair in dash.chunks_exact(2).cycle() {
        if offset >= end {
            break;
        }
        paint(offset, cross, (end - offset).min(px(pair[0])), thickness);
        offset += px(pair[0] + pair[1]);
    }
}

fn open_more_colors(
    target: StyleTarget,
    selected: Option<u32>,
    c: Colors,
    w: &mut Window,
    cx: &mut App,
) {
    let input = color_input(&target, selected.or(Some(0)), w, cx);
    w.open_dialog(cx, move |dialog, _, cx| {
        let color = parse_hex(&input.read(cx).value());
        let apply = target.clone();
        dialog
            .title("More line colors")
            .centered()
            .width(px(300.))
            .close_button(false)
            .child(color_field(&input, color, color.is_none(), c).p(px(ui::FIELD_GUTTER)))
            .footer(dialog_footer(
                action_button("border-color-apply", "Apply", move |_, w, cx| {
                    let Some(color) = color else { return };
                    w.close_dialog(cx);
                    apply.set_border_color(Some(color), w, cx);
                })
                .primary()
                .enabled(color.is_some())
                .child("Apply"),
            ))
    });
}

fn open_more_borders(target: StyleTarget, ink: BorderInk, c: Colors, w: &mut Window, cx: &mut App) {
    let input = color_input(&target, ink.color, w, cx);
    let style = Rc::new(Cell::new(ink.style));
    let edges = Rc::new(Cell::new(BorderEdges::default()));
    w.open_dialog(cx, move |dialog, _, cx| {
        let text = input.read(cx).value();
        let color = parse_hex(&text);
        let invalid = !text.trim().is_empty() && color.is_none();
        let stroke = style.get();
        let selected = edges.get();
        let active_style = style.clone();
        let selected_style = stroke
            .and_then(|style| {
                LINE_STYLES
                    .iter()
                    .find_map(|&(value, label)| (value == style).then_some(label))
            })
            .unwrap_or("None");
        let style_button = Button::new("more-borders-line-style", "Line style")
            .outline()
            .w_full()
            .h(px(32.))
            .px(px(10.))
            .gap(px(8.))
            .justify_between()
            .description(selected_style)
            .child(div().min_w_0().truncate().child(selected_style))
            .child(icon("chevron-down", 12.))
            .dropdown_menu(move |menu, w, _| {
                let style = active_style.clone();
                line_options(menu, w, stroke, c, move |new_style, w, _| {
                    style.set(new_style);
                    w.refresh();
                })
            });
        let heading = |text| palette_heading(text, c).px_0().line_height(px(18.));
        let body = col()
            .flex_none()
            .text_size(px(14.))
            .gap(px(12.))
            .child(
                col()
                    .gap(px(6.))
                    .child(heading("Line style"))
                    .child(style_button),
            )
            .child(
                col()
                    .gap(px(6.))
                    .child(heading("Line color"))
                    .child(color_field(&input, color, invalid, c)),
            )
            .child(col().gap(px(4.)).child(heading("Apply to")).children(
                EDGE_TOGGLES.chunks(2).map(|pair| {
                    row()
                        .items_start()
                        .gap(px(12.))
                        .children(pair.iter().copied().map(|(label, get, set)| {
                            col().flex_1().min_w_0().child(border_checkbox(
                                label,
                                get(selected),
                                set,
                                edges.clone(),
                            ))
                        }))
                }),
            ))
            .child(
                col()
                    .gap(px(6.))
                    .child(heading("Preview"))
                    .child(custom_preview(selected, stroke, color, c)),
            );
        let can_apply = !invalid && EDGE_TOGGLES.iter().any(|(_, get, _)| get(selected));
        let target = target.clone();
        let apply = move |w: &mut Window, cx: &mut App| {
            target.apply_custom_borders(
                selected,
                BorderInk {
                    style: stroke,
                    color,
                },
                w,
                cx,
            );
        };
        let confirm = apply.clone();
        let primary = action_button("more-borders-apply", "Apply", move |_, w, cx| {
            if can_apply {
                w.close_dialog(cx);
                apply(w, cx);
            }
        })
        .primary()
        .enabled(can_apply)
        .labeled("", "Apply");
        ui::dialog::form(dialog, "more-borders", "More borders", body, primary, c)
            .width(px(350.))
            .on_ok(move |_, w, cx| {
                if can_apply {
                    confirm(w, cx);
                }
                can_apply
            })
    });
}

fn color_input(
    target: &StyleTarget,
    selected: Option<u32>,
    w: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        let value = selected
            .map(|value| format!("#{value:06X}"))
            .unwrap_or_default();
        InputState::new(w, cx)
            .default_value(value)
            .placeholder("Automatic")
    });
    let _ = target.editor.update(cx, |_, cx| {
        cx.subscribe_in(&input, w, |_, _, event, w, _| {
            if matches!(event, InputEvent::Change) {
                w.refresh();
            }
        })
        .detach();
    });
    input
}

fn color_field(input: &Entity<InputState>, color: Option<u32>, invalid: bool, c: Colors) -> Div {
    col()
        .gap(px(6.))
        .child(
            ui::field(input, invalid, |field| {
                ui::input_height(
                    field
                        .small()
                        .aria_label("Line color in hexadecimal")
                        .prefix(ui::inspector::hex_prefix(color.map(rgb), c)),
                    px(32.),
                )
            })
            .m(px(-ui::FIELD_GUTTER)),
        )
        .when(invalid, |body| {
            body.child(
                div()
                    .text_size(px(12.))
                    .text_color(c.danger)
                    .child("Enter a hex color like #175AC7."),
            )
        })
}

fn dialog_footer(apply: Button) -> DialogFooter {
    DialogFooter::new()
        .child(
            div()
                .w(px(80.))
                .child(DialogClose::new().trigger(|button| button.label("Cancel"))),
        )
        .child(apply.w(px(80.)).h(px(32.)))
}

type EdgeToggle = (
    &'static str,
    fn(BorderEdges) -> bool,
    fn(&mut BorderEdges, bool),
);
const EDGE_TOGGLES: [EdgeToggle; 6] = [
    ("Top", |e| e.top, |e, checked| e.top = checked),
    ("Bottom", |e| e.bottom, |e, checked| e.bottom = checked),
    ("Left", |e| e.left, |e, checked| e.left = checked),
    ("Right", |e| e.right, |e, checked| e.right = checked),
    (
        "Inside horizontal",
        |e| e.inside_horizontal,
        |e, checked| e.inside_horizontal = checked,
    ),
    (
        "Inside vertical",
        |e| e.inside_vertical,
        |e, checked| e.inside_vertical = checked,
    ),
];

fn border_checkbox(
    label: &'static str,
    checked: bool,
    set: fn(&mut BorderEdges, bool),
    edges: Rc<Cell<BorderEdges>>,
) -> ui::Checkbox {
    ui::Checkbox::named(
        format!("sheet-border-edge-{label}"),
        label,
        checked,
        move |checked, w, _| {
            let mut value = edges.get();
            set(&mut value, *checked);
            edges.set(value);
            w.refresh();
        },
    )
    .w_full()
    .min_h(px(28.))
    .line_height(px(18.))
}

fn custom_preview(
    edges: BorderEdges,
    style: Option<BorderStyle>,
    color: Option<u32>,
    c: Colors,
) -> Div {
    div().flex_none().h(px(56.)).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let x = bounds.left() + px(2.);
                let y = bounds.top() + px(2.);
                let right = bounds.right() - px(2.);
                let bottom = bounds.bottom() - px(2.);
                let color = color.map_or(c.fg, rgb);
                let lines = [
                    (edges.top, x, right, y, false),
                    (edges.bottom, x, right, bottom, false),
                    (edges.left, y, bottom, x, true),
                    (edges.right, y, bottom, right, true),
                    (edges.inside_horizontal, x, right, (y + bottom) / 2., false),
                    (edges.inside_vertical, y, bottom, (x + right) / 2., true),
                ];
                for (enabled, start, end, cross, vertical) in lines {
                    if let Some(style) = style.filter(|_| enabled) {
                        paint_stroke(w, start, end, cross, vertical, style, color);
                    } else {
                        paint_stroke(
                            w,
                            start,
                            end,
                            cross,
                            vertical,
                            BorderStyle::Dotted,
                            c.muted.alpha(0.6),
                        );
                    }
                }
            },
        )
        .size_full(),
    )
}
