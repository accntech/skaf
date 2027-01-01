//! Styled underline samples and toolbar or inspector pickers.
use crate::controls::flyout;
use gpui::{prelude::*, *};
use gpui_component::{
    Side,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use std::rc::Rc;
use ui::{col, row};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Style {
    #[default]
    Single,
    Double,
    Thick,
    Dotted,
    Dash,
    DotDash,
    DotDotDash,
    Wave,
}

impl Style {
    pub const ALL: [Self; 8] = [Self::Single, Self::Double, Self::Thick, Self::Dotted, Self::Dash, Self::DotDash, Self::DotDotDash, Self::Wave];

    /// Alternating lengths of marks and gaps, in stroke widths.
    pub fn dashes(self) -> Option<&'static [f32]> {
        match self {
            Self::Dotted => Some(&[1.0, 2.0]),
            Self::Dash => Some(&[4.0, 2.0]),
            Self::DotDash => Some(&[4.0, 2.0, 1.0, 2.0]),
            Self::DotDotDash => Some(&[4.0, 2.0, 1.0, 2.0, 1.0, 2.0]),
            _ => None,
        }
    }
}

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

pub fn glyph(style: Style) -> Div {
    underlined_u(style, 13.)
}

pub fn panel_glyph(style: Style) -> Div {
    solar_glyph(style, 16.)
}

pub fn toolbar_glyph(style: Style) -> Div {
    solar_glyph(style, 15.)
}

fn solar_glyph(style: Style, size: f32) -> Div {
    let icon = ui::icon("underline", size);
    let glyph = div().relative().flex_none().size(px(size));
    if style == Style::Single {
        return glyph.child(icon);
    }

    // The Solar rule sits at y=21 in a 24-unit view box. Replace it with the selected style.
    let rule_y = size * 21. / 24.;
    let width = size - 5.;
    glyph
        .child(div().h(px(rule_y - 1.)).overflow_hidden().child(icon))
        .child(
            div()
                .absolute()
                .top(px(rule_y - 2.5))
                .left(px(2.5))
                .child(sample(style, width, 1.)),
        )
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

pub enum Trigger {
    Tool { id: &'static str, title: &'static str, action: flyout::Action, selected: bool, show_label: bool, glyph: fn(Style) -> Div },
    Split { id: &'static str, title: &'static str, action: flyout::Action, selected: bool },
    Inspector,
}

pub fn picker<T: 'static>(
    trigger: Trigger,
    current: Style,
    cx: &Context<T>,
    choose: impl Fn(&mut T, Style, &mut Window, &mut Context<T>) + 'static,
) -> Div {
    let editor = cx.weak_entity();
    let choose = Rc::new(choose);
    let (id, trigger) = match trigger {
        Trigger::Split { id, title, action, selected } => {
            use ::ui::surface::{CONTROL, SegmentEdge, SurfaceExt as _};
            let c = ::ui::palette(cx);
            let corner_id = SharedString::from(format!("{id}-corner"));
            let inner_radius = CONTROL - px(1.);
            let options_label = "Underline options";
            let main = ::ui::action_button(id, title, move |_, w, cx| {
                cx.stop_propagation();
                action(w, cx);
            })
            .segment(SegmentEdge::Left, inner_radius)
            .centered_tip(title)
            .panel_selected(selected)
            .flex_1()
            .min_w_0()
            .justify_center()
            .h(px(30.))
            .px_0()
            .child(panel_glyph(current));
            let menu_editor = editor.clone();
            let menu_choose = choose.clone();
            let chevron = ::ui::Button::new(corner_id.clone(), options_label)
                .debug_selector(move || corner_id.to_string())
                .segment(SegmentEdge::Right, inner_radius)
                .centered_tip(options_label)
                .w_full()
                .h(px(30.))
                .justify_center()
                .px_0()
                .child(::ui::icon("chevron-down", 11.).text_color(c.muted))
                .choice_menu(move |menu: PopupMenu, _, _| {
                    let mut menu = menu.accessibility_label("Underline style").min_w(px(232.)).check_side(Side::Right).scrollable(true);
                    for style in Style::ALL {
                        let name = label(style);
                        let editor = menu_editor.clone();
                        let choose = menu_choose.clone();
                        menu = menu.item(
                            PopupMenuItem::element(move |_, _| {
                                row()
                                    .id(name)
                                    .debug_selector(|| name.to_string())
                                    .flex_1()
                                    .h(px(28.))
                                    .gap(px(10.))
                                    .child(underlined_u(style, 22.))
                                    .child(name)
                            })
                            .accessibility_label(name)
                            .checked(style == current)
                            .on_click(move |_, w, cx| {
                                let _ = editor.update(cx, |e, cx| choose(e, style, w, cx));
                            }),
                        );
                    }
                    menu
                });
            return row()
                .relative()
                .flex_1()
                .flex_grow(1.35)
                .min_w_0()
                .h(px(32.))
                .squircle_frame(CONTROL, c.controls.background, c.controls.border)
                .child(main)
                .child(col().flex_1().flex_grow(0.65).min_w(px(16.)).child(chevron));
        }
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
        Trigger::Tool { id, title, action, selected, show_label, glyph } => (
            id,
            flyout::Trigger::Tool {
                title,
                tip: format!("{title} · Hold or right-click for styles"),
                action: Some(action),
                style: Box::new(move |b| {
                    b.selected(selected)
                        .when(show_label, |b| b.pl(px(6.)).pr(px(12.)).child("Underline"))
                        .when(!show_label, |b| b.w(px(32.)).child(glyph(current)))
                }),
            },
        ),
    };
    row().flex_none().child(flyout::Picker {
        id,
        trigger,
        menu: Box::new(move |menu, state, _, _| {
            let mut menu = menu.accessibility_label("Underline style").min_w(px(232.)).check_side(Side::Right).scrollable(true);
            for style in Style::ALL {
                let name = label(style);
                let editor = editor.clone();
                let choose = choose.clone();
                menu = menu.item(
                    flyout::item(
                        state,
                        name,
                        move || row().gap(px(10.)).child(underlined_u(style, 22.)).child(name),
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

pub fn sample(style: Style, length: f32, weight: f32) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            paint(style, bounds, weight, w.text_style().color.into(), w);
        },
    )
    .w(px(length))
    .h(px(5.))
}

pub fn paint(style: Style, bounds: Bounds<Pixels>, weight: f32, ink: Rgba, w: &mut Window) {
    let length = f32::from(bounds.size.width);
    if !length.is_finite() || !weight.is_finite() || length <= 0. || weight <= 0. {
        return;
    }
    let start = point(bounds.left(), bounds.center().y);
    let line = |w: &mut Window, y: f32, thickness: f32| {
        let origin = start + point(px(0.), px(y - thickness / 2.));
        w.paint_quad(fill(Bounds::new(origin, size(px(length), px(thickness))), ink));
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
