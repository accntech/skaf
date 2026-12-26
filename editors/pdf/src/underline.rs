//! Line samples shared by the Docs and PDF underline pickers and PDF drag preview.
use super::*;
use crate::ui::flyout;
use gpui_component::Side;
use skaf_pdf_engine::UnderlineStyle as Style;

fn label(style: Style) -> &'static str {
    match style {
        Style::Single => "Single underline",
        Style::Double => "Double underline",
        Style::Thick => "Thick underline",
        Style::Dotted => "Dotted underline",
        Style::Dash => "Dashed underline",
        Style::DotDash => "Dot-dash underline",
        Style::DotDotDash => "Dot-dot-dash underline",
        Style::Wave => "Wavy underline",
    }
}

pub(super) fn glyph(style: Style) -> Div {
    underlined_u(style, 13.)
}

fn underlined_u(style: Style, width: f32) -> Div {
    col()
        .flex_none()
        .items_center()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .child(div().line_height(px(15.)).child("U"))
        .child(sample(style, width, 1.))
}

pub(super) enum Trigger {
    Tool {
        id: &'static str,
        action: fn() -> Command,
        selected: bool,
        show_label: bool,
    },
    Inspector,
}

pub(super) fn picker(
    trigger: Trigger,
    current: Style,
    cx: &Context<Editor>,
    choose: impl Fn(&mut Editor, Style, &mut Window, &mut Context<Editor>) + 'static,
) -> Div {
    let editor = cx.weak_entity();
    let (id, trigger) = match trigger {
        Trigger::Inspector => {
            let id = "markup-underline-style";
            let button = ::ui::Button::new(id, "Underline style")
                .outline()
                .tip("Underline style")
                .h(px(32.))
                .w(px(64.))
                .gap(px(8.))
                .child(underlined_u(current, 22.))
                .child(::ui::icon("chevron-down", 13.));
            (id, flyout::Trigger::Dropdown(Box::new(button)))
        }
        Trigger::Tool {
            id,
            action,
            selected,
            show_label,
        } => {
            let editor = editor.clone();
            let title = if matches!(action(), Command::Mode(_)) {
                id
            } else {
                "Underline"
            };
            (
                id,
                flyout::Trigger::Tool {
                    title,
                    tip: format!("{title} · Hold or right-click for styles"),
                    action: Some(Box::new(move |w, cx| {
                        let _ = editor.update(cx, |e, cx| e.dispatch(action(), w, cx));
                    })),
                    style: Box::new(move |b| {
                        b.selected(selected)
                            .when(show_label, |b| b.pl(px(6.)).pr(px(12.)).child("Underline"))
                            .when(!show_label, |b| b.w(px(32.)).child(glyph(current)))
                    }),
                },
            )
        }
    };
    let choose = Rc::new(choose);
    row().flex_none().child(flyout::Picker {
        id,
        trigger,
        menu: Box::new(move |menu, state| {
            let mut menu = menu
                .accessibility_label("Underline style")
                .min_w(px(232.))
                .check_side(Side::Right)
                .scrollable(true);
            for style in Style::ALL {
                let name = label(style);
                let editor = editor.clone();
                let choose = choose.clone();
                menu = menu.item(
                    flyout::item(
                        state,
                        name,
                        move || {
                            row()
                                .gap(px(10.))
                                .child(underlined_u(style, 22.))
                                .child(name)
                        },
                        move |w, cx| {
                            let _ = editor.update(cx, |e, cx| choose(e, style, w, cx));
                        },
                    )
                    .checked(style == current),
                );
            }
            menu
        }),
    })
}

pub(super) fn sample(style: Style, length: f32, weight: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            paint(style, bounds, weight, w.text_style().color.into(), w);
        },
    )
    .w(px(length))
    .h(px(5.))
}

pub(super) fn paint(style: Style, bounds: Bounds<Pixels>, weight: f32, ink: Rgba, w: &mut Window) {
    let length = f32::from(bounds.size.width);
    if !length.is_finite() || !weight.is_finite() || length <= 0. || weight <= 0. {
        return;
    }
    let start = point(bounds.left(), bounds.center().y);
    let line = |w: &mut Window, y: f32, thickness: f32| {
        let origin = start + point(px(0.), px(y - thickness / 2.));
        w.paint_quad(fill(
            Bounds::new(origin, size(px(length), px(thickness))),
            ink,
        ));
    };
    match style {
        Style::Single => line(w, 0., weight),
        Style::Thick => line(w, 0., weight * 2.),
        Style::Double => {
            line(w, -weight * 0.9, weight * 0.6);
            line(w, weight * 0.9, weight * 0.6);
        }
        Style::Wave => {
            let mut path = PathBuilder::stroke(px(weight * 0.8));
            path.move_to(start);
            let amplitude = weight * 1.2;
            let steps = ((length / (2. * amplitude)).ceil() as usize).clamp(2, 10_002);
            for i in 0..steps {
                let x = (i as f32 + 0.5) * length / steps as f32;
                let y = if i % 2 == 0 { amplitude } else { -amplitude };
                path.line_to(start + point(px(x), px(y)));
            }
            path.line_to(start + point(px(length), px(0.)));
            if let Ok(path) = path.build() {
                w.paint_path(path, ink);
            }
        }
        _ => {
            let Some(pattern) = style.dashes() else {
                return;
            };
            let mut path = PathBuilder::stroke(px(weight));
            let mut x = 0.;
            for pair in pattern.as_chunks::<2>().0.iter().cycle().take(16_384) {
                if x >= length {
                    break;
                }
                path.move_to(start + point(px(x), px(0.)));
                x += pair[0] * weight;
                path.line_to(start + point(px(x.min(length)), px(0.)));
                x += pair[1] * weight;
            }
            if let Ok(path) = path.build() {
                w.paint_path(path, ink);
            }
        }
    }
}
