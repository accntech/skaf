//! The Word command bar shares the PDF workspace's navigation and file controls.
use super::*;
use crate::ui::{btn, button, flyout, icon, labeled, rule, spacer};
use desktop_shell::underline::Style as UnderlineStyle;
use font_color::ColorTool;
use gpui_component::{
    Side,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    popover::Popover,
};
use serde_json::{Value, json};
use skaf_docs::doc::{
    props::{Align, Border, Borders, LineSpacing, Underline, VertAlign},
    resolve::{ResolvedChar, ResolvedPara},
    section::NumFormat,
};

pub(crate) mod lists;
pub(super) use lists::ListState;

const LISTS_WIDTH: f32 = 1100.;
pub(super) const FULL_WIDTH: f32 = 1280.;
pub(super) const MORE_WIDTH: Pixels = px(272.);
pub(super) const BACK_HEIGHT: Pixels = px(28.);
const ALIGNMENT: [(&str, &str, &str, Align); 4] = [
    (
        "Align left",
        "text-align-start",
        "para.alignLeft",
        Align::Left,
    ),
    (
        "Center",
        "text-align-center",
        "para.alignCenter",
        Align::Center,
    ),
    (
        "Align right",
        "text-align-end",
        "para.alignRight",
        Align::Right,
    ),
    (
        "Justify",
        "text-align-justify",
        "para.justify",
        Align::Justify,
    ),
];
const CASE_MODES: [(&str, &str); 5] = [
    ("Sentence case.", "sentence"),
    ("lowercase", "lower"),
    ("UPPERCASE", "upper"),
    ("Capitalize Each Word", "title"),
    ("tOGGLE cASE", "toggle"),
];
pub(super) struct MenuTarget<Editor: crate::Host> {
    editor: WeakEntity<Editor>,
    tab: WordId,
}
impl<Editor: crate::Host> Clone for MenuTarget<Editor> {
    fn clone(&self) -> Self {
        Self {
            editor: self.editor.clone(),
            tab: self.tab,
        }
    }
}

impl<Editor: crate::Host> MenuTarget<Editor> {
    pub(super) fn apply<F>(&self, action: F) -> impl Fn(&mut Window, &mut App) + use<Editor, F>
    where
        F: Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
    {
        let target = self.clone();
        move |window, cx| {
            let _ = target.editor.update(cx, |editor, cx| {
                if editor.active_word() == Some(target.tab) {
                    action(editor, window, cx);
                }
            });
        }
    }

    fn command(&self, label: impl Into<SharedString>, command: Command) -> PopupMenuItem {
        let apply = self.apply(move |editor, w, cx| editor.dispatch(command.clone(), w, cx));
        PopupMenuItem::new(label).on_click(move |_, w, cx| apply(w, cx))
    }

    fn format(
        &self,
        label: impl Into<SharedString>,
        id: &'static str,
        params: Value,
        checked: bool,
        enabled: bool,
    ) -> PopupMenuItem {
        let apply = self.apply(move |editor, w, cx| editor.run_word(id, params.clone(), w, cx));
        PopupMenuItem::new(label)
            .checked(checked)
            .disabled(!enabled)
            .on_click(move |_, w, cx| apply(w, cx))
    }
}

fn picker_item(
    state: Option<&Entity<flyout::Flyout>>,
    label: &'static str,
    apply: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    if let Some(state) = state {
        flyout::item(state, label, move || row().child(label), apply)
    } else {
        PopupMenuItem::element(move |_, _| {
            row()
                .id(label)
                .debug_selector(|| label.to_string())
                .flex_1()
                .h(px(28.))
                .child(label)
        })
        .accessibility_label(label)
        .on_click(move |_, w, cx| apply(w, cx))
    }
}

fn dropdown_button(
    id: &'static str,
    label: &'static str,
    value: String,
    width: f32,
    enabled: bool,
) -> ::ui::Button {
    ::ui::Button::new(id, format!("{label}, {value}"))
        .tip(label)
        .outline()
        .enabled(enabled)
        .w(px(width))
        .h(px(32.))
        .px(px(8.))
        .gap(px(4.))
        .justify_between()
        .child(div().truncate().min_w_0().child(value))
        .child(icon("chevron-down", 13.).flex_none())
}

impl<Editor: crate::Host> MenuTarget<Editor> {
    fn change_case(&self, mode: &'static str, w: &mut Window, cx: &mut App) {
        let _ = self.editor.update(cx, |editor, cx| {
            if editor.active_word() == Some(self.tab)
                && let Some(tab) = editor.word_mut()
                && !tab.storage.read_only()
            {
                tab.last_case = Some(mode);
                editor.run_word("format.changeCase", json!({"mode": mode}), w, cx);
            }
        });
    }
}

fn case_options<Editor: crate::Host>(
    menu: PopupMenu,
    target: &MenuTarget<Editor>,
    current: Option<&str>,
    state: Option<&Entity<flyout::Flyout>>,
) -> PopupMenu {
    let mut menu = menu
        .accessibility_label("Change case")
        .min_w(px(194.))
        .check_side(Side::Right);
    for (label, mode) in CASE_MODES {
        let target = target.clone();
        let apply = move |w: &mut Window, cx: &mut App| target.change_case(mode, w, cx);
        let item = picker_item(state, label, apply);
        menu = menu.item(item.checked(current == Some(mode)));
    }
    menu
}

fn case_button<Editor: crate::Host>(
    id: &'static str,
    target: MenuTarget<Editor>,
    tab: &WordTab,
) -> AnyElement {
    let style = |b: ::ui::Button| {
        b.size(px(32.)).child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .child("Aa"),
        )
    };
    if tab.storage.read_only() {
        return style(::ui::Button::new(id, "Change case").enabled(false)).into_any_element();
    }
    let current = tab.last_case;
    let last = CASE_MODES
        .into_iter()
        .find(|&(_, mode)| current == Some(mode));
    let tip = match last {
        Some((label, _)) => format!("Change case · {label} · Hold or right-click for options"),
        None => "Change case".into(),
    };
    let action = last.map(|(_, mode)| {
        let target = target.clone();
        Box::new(move |w: &mut Window, cx: &mut App| target.change_case(mode, w, cx))
            as flyout::Action
    });
    flyout::Picker {
        id,
        trigger: flyout::Trigger::Tool {
            title: "Change case",
            tip,
            action,
            style: Box::new(style),
        },
        menu: Box::new(move |menu, state| case_options(menu, &target, current, Some(state))),
    }
    .into_any_element()
}

pub(super) fn alignment_buttons(
    active: Align,
    make_button: impl Fn(&'static str, &'static str, Align) -> ::ui::Button,
) -> [::ui::Button; 4] {
    ALIGNMENT.map(|(label, symbol, id, align)| {
        make_button(label, id, align)
            .selected(active == align)
            .tool_icon(symbol, label)
    })
}

pub(super) fn font_actions<Editor: crate::Host>(
    id: WordId,
    tab: &WordTab,
    panel: bool,
    cx: &Context<Editor>,
) -> Div {
    let enabled = !tab.storage.read_only();
    let (grow, shrink, case) = if panel {
        ("word-format-grow", "word-format-shrink", "word-format-case")
    } else {
        ("word-grow", "word-shrink", "word-case")
    };
    let step = |id: &'static str, label, command, arrow, size| {
        button(id, label, Command::Word(Action::Run(command)), cx)
            .enabled(enabled)
            .tip(label)
            .size(px(32.))
            .child(div().text_size(px(size)).child("A"))
            .child(icon(arrow, 12.).mt(px(-9.)))
    };
    let target = MenuTarget {
        editor: cx.weak_entity(),
        tab: id,
    };
    if panel {
        let c = ::ui::palette(cx);
        let step_panel = |id: &'static str, label, command, symbol| {
            button(id, label, Command::Word(Action::Run(command)), cx)
                .enabled(enabled)
                .reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .tip(label)
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .px_0()
                .child(icon(symbol, 16.))
        };
        return row()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(step_panel(
                        grow,
                        "Increase font size",
                        "format.growFont",
                        "font-increase",
                    ))
                    .child(step_panel(
                        shrink,
                        "Decrease font size",
                        "format.shrinkFont",
                        "font-decrease",
                    )),
            )
            .child(panel_case_button(case, target, tab, c, cx));
    }
    row()
        .flex_none()
        .gap(px(2.))
        .child(step(
            grow,
            "Increase font size",
            "format.growFont",
            "chevron-up",
            18.,
        ))
        .child(step(
            shrink,
            "Decrease font size",
            "format.shrinkFont",
            "chevron-down",
            15.,
        ))
        .child(case_button(case, target, tab))
}

fn panel_case_button<Editor: crate::Host>(
    id: &'static str,
    target: MenuTarget<Editor>,
    tab: &WordTab,
    c: ::ui::Colors,
    cx: &Context<Editor>,
) -> AnyElement {
    use ::ui::surface::{SegmentEdge, SurfaceExt as _};
    use gpui_component::ActiveTheme as _;
    let enabled = !tab.storage.read_only();
    let current = tab.last_case;
    let last = CASE_MODES
        .into_iter()
        .find(|&(_, mode)| current == Some(mode));
    let corner_id = SharedString::from(format!("{id}-corner"));
    if !enabled {
        return ::ui::Button::new(id, "Change case")
            .outline()
            .enabled(false)
            .h(px(32.))
            .px(px(7.))
            .gap(px(3.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Aa"),
            )
            .child(icon("chevron-down", 11.).text_color(c.muted))
            .into_any_element();
    }
    if let Some((label, mode)) = last {
        let inner_radius = ::ui::surface::CONTROL - px(1.);
        let apply_target = target.clone();
        let main = ::ui::action_button(id, "Change case", move |_, w, cx| {
            cx.stop_propagation();
            apply_target.change_case(mode, w, cx);
        })
        .segment(SegmentEdge::Left, inner_radius)
        .tip(format!("Change case · {label}"))
        .reveal_on_focus(&tab.inspector_scroll)
        .h(px(30.))
        .pl(px(7.))
        .pr(px(3.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .child("Aa"),
        );
        let menu_target = target;
        let chevron = ::ui::Button::new(corner_id.clone(), "Choose Change case")
            .debug_selector(move || corner_id.to_string())
            .segment(SegmentEdge::Right, inner_radius)
            .tip("Change case options")
            .reveal_on_focus(&tab.inspector_scroll)
            .h(px(30.))
            .w(px(19.))
            .px_0()
            .child(icon("chevron-down", 11.).text_color(c.muted))
            .choice_menu(move |menu, _, _| case_options(menu, &menu_target, current, None));
        let border: Hsla = if c.dark {
            white().alpha(0.15)
        } else {
            c.line.into()
        };
        return row()
            .flex_none()
            .h(px(32.))
            .squircle_frame(
                ::ui::surface::CONTROL,
                cx.theme().input_background(),
                border,
            )
            .child(main)
            .child(chevron)
            .into_any_element();
    }
    let menu_target = target;
    ::ui::Button::new(corner_id.clone(), "Change case")
        .debug_selector(move || corner_id.to_string())
        .outline()
        .tip("Change case")
        .reveal_on_focus(&tab.inspector_scroll)
        .h(px(32.))
        .px(px(7.))
        .gap(px(3.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .child("Aa"),
        )
        .child(icon("chevron-down", 11.).text_color(c.muted))
        .choice_menu(move |menu, _, _| case_options(menu, &menu_target, current, None))
        .into_any_element()
}

const SPACING_TITLE: &str = "Line and paragraph spacing";

fn spacing_options<Editor: crate::Host>(
    menu: PopupMenu,
    target: &MenuTarget<Editor>,
    paragraph: &ResolvedPara,
    state: Option<&Entity<flyout::Flyout>>,
) -> PopupMenu {
    let format = |label, id, params: Value| {
        let apply = target.apply(move |editor, w, cx| editor.run_word(id, params.clone(), w, cx));
        picker_item(state, label, apply)
    };
    let mut menu = menu
        .accessibility_label(SPACING_TITLE)
        .min_w(MORE_WIDTH)
        .check_side(Side::Right);
    for (label, value) in [
        ("1.0", 1.),
        ("1.15", 1.15),
        ("1.5", 1.5),
        ("2.0", 2.),
        ("2.5", 2.5),
        ("3.0", 3.),
    ] {
        let item = format(label, "para.lineSpacing", json!({"value": value}));
        menu = menu.item(item.checked(paragraph.line_spacing == LineSpacing::Multiple(value)));
    }

    let options = target.apply(|editor, w, cx| {
        editor.dispatch(Command::Word(Action::Panel(DocsPanel::Format)), w, cx);
        if let Some(inputs) = editor
            .word_mut()
            .and_then(|tab| tab.fields.paragraph_inputs.as_mut())
        {
            inputs.collapsed.remove("word-format-paragraph");
            cx.notify();
        }
    });
    // Both Skaf Docs commands toggle their side, despite their asymmetric names.
    let before = if paragraph.space_before > 0. {
        "Remove Space Before Paragraph"
    } else {
        "Add Space Before Paragraph"
    };
    let after = if paragraph.space_after > 0. {
        "Remove Space After Paragraph"
    } else {
        "Add Space After Paragraph"
    };
    menu.item(picker_item(state, "Line Spacing Options…", options))
        .separator()
        .item(format(before, "para.addSpaceBefore", json!({})))
        .item(format(after, "para.removeSpaceAfter", json!({})))
}

#[derive(Clone, Copy)]
pub(super) struct BorderChoice {
    label: &'static str,
    kind: &'static str,
}

impl BorderChoice {
    pub(super) const BOTTOM: Self = Self {
        label: "Bottom Border",
        kind: "bottom",
    };

    fn action<Editor: crate::Host>(self, target: &MenuTarget<Editor>) -> flyout::Action {
        Box::new(target.apply(move |editor, w, cx| {
            if let Some(tab) = editor.word_mut()
                && !tab.storage.read_only()
            {
                tab.last_border = self;
                editor.run_word("para.borders", json!({"kind": self.kind}), w, cx);
            }
        }))
    }

    pub(super) fn preview(kind: &'static str) -> impl IntoElement {
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let ink = w.text_style().color;
                let mut mark = |x, y, width, height| {
                    let origin = bounds.center() + point(px(x), px(y));
                    w.paint_quad(fill(Bounds::new(origin, size(px(width), px(height))), ink));
                };
                if kind == "horizontalLine" {
                    mark(-7., -0.75, 14., 1.5);
                    return;
                }
                let outside = matches!(kind, "outside" | "all");
                let inside = matches!(kind, "inside" | "all");
                // The same dotted grid as the paragraph borders menu icon.
                for (offset, horizontal, vertical) in [
                    (-5.5, outside || kind == "top", outside || kind == "left"),
                    (-0.5, inside, inside),
                    (4.5, outside || kind == "bottom", outside || kind == "right"),
                ] {
                    for dot in [-5.5, -3., -0.5, 2., 4.5] {
                        if !horizontal {
                            mark(dot, offset, 1., 1.);
                        }
                        if !vertical {
                            mark(offset, dot, 1., 1.);
                        }
                    }
                    if horizontal {
                        mark(-5.5, offset, 11., 1.);
                    }
                    if vertical {
                        mark(offset, -5.5, 1., 11.);
                    }
                }
            },
        )
        .size(px(::ui::TOOL_ICON_SIZE))
    }
}

fn border_options<Editor: crate::Host>(
    menu: PopupMenu,
    target: &MenuTarget<Editor>,
    borders: Option<Borders>,
    state: Option<&Entity<flyout::Flyout>>,
) -> PopupMenu {
    let borders = borders.unwrap_or_default();
    let visible = |side: Option<Border>| side.is_some_and(|b| b.is_visible());
    let outside = [
        borders.outer[0],
        borders.outer[2],
        borders.outer[3],
        borders.outer[1],
    ]
    .into_iter()
    .all(visible);
    let inside = visible(borders.seams[0]);
    let item = |label, kind, checked| {
        let choice = BorderChoice { label, kind };
        let content = move || {
            row()
                .gap(px(8.))
                .child(BorderChoice::preview(kind))
                .child(label)
        };
        let apply = choice.action(target);
        if let Some(state) = state {
            flyout::item(state, label, content, apply)
        } else {
            PopupMenuItem::element(move |_, _| {
                content()
                    .id(label)
                    .debug_selector(|| label.to_string())
                    .flex_1()
                    .h(px(28.))
            })
            .accessibility_label(label)
            .on_click(move |_, w, cx| apply(w, cx))
        }
        .checked(checked)
    };
    menu.accessibility_label("Paragraph borders")
        .min_w(px(200.))
        .check_side(Side::Right)
        .item(item(
            BorderChoice::BOTTOM.label,
            BorderChoice::BOTTOM.kind,
            visible(borders.outer[2]),
        ))
        .item(item("Top Border", "top", visible(borders.outer[0])))
        .item(item("Left Border", "left", visible(borders.outer[3])))
        .item(item("Right Border", "right", visible(borders.outer[1])))
        .separator()
        .item(item("No Border", "none", !borders.any_visible()))
        .item(item("All Borders", "all", outside && inside))
        .item(item("Outside Borders", "outside", outside && !inside))
        .item(item("Inside Borders", "inside", inside && !outside))
        .separator()
        .item(item("Horizontal Line", "horizontalLine", false))
}

fn paragraph_button(
    id: &'static str,
    title: &'static str,
    glyph: impl IntoElement + 'static,
    enabled: bool,
    primary: Option<(String, flyout::Action)>,
    menu: impl Fn(PopupMenu, &Entity<flyout::Flyout>) -> PopupMenu + 'static,
) -> AnyElement {
    let style = move |button: ::ui::Button| button.size(px(32.)).child(glyph);
    if !enabled {
        return style(::ui::Button::new(id, title).enabled(false)).into_any_element();
    }
    let (tip, action) = match primary {
        Some((tip, action)) => (tip, Some(action)),
        None => (title.into(), None),
    };
    flyout::Picker {
        id,
        trigger: flyout::Trigger::Tool {
            title,
            tip,
            action,
            style: Box::new(style),
        },
        menu: Box::new(menu),
    }
    .into_any_element()
}

pub(super) fn panel_borders_button<Editor: crate::Host>(
    id: WordId,
    tab: &WordTab,
    borders: Option<Borders>,
    c: ::ui::Colors,
    cx: &Context<Editor>,
) -> AnyElement {
    let enabled = !tab.storage.read_only();
    let target = MenuTarget {
        editor: cx.weak_entity(),
        tab: id,
    };
    let resolved = borders.unwrap_or_default();
    let visible = |side: Option<Border>| side.is_some_and(|b| b.is_visible());
    let (top, right, bottom, left, inside) = (
        visible(resolved.outer[0]),
        visible(resolved.outer[1]),
        visible(resolved.outer[2]),
        visible(resolved.outer[3]),
        visible(resolved.seams[0]),
    );
    let outside = top && right && bottom && left;
    let (state, preview_kind) = if !resolved.any_visible() {
        ("None", "none")
    } else if outside && inside {
        ("All", "all")
    } else if outside {
        ("Outside", "outside")
    } else if inside && !top && !right && !bottom && !left {
        ("Inside", "inside")
    } else if bottom && !top && !right && !left && !inside {
        ("Bottom", "bottom")
    } else if top && !bottom && !right && !left && !inside {
        ("Top", "top")
    } else if left && !top && !bottom && !right && !inside {
        ("Left", "left")
    } else if right && !top && !bottom && !left && !inside {
        ("Right", "right")
    } else {
        ("Custom", "outside")
    };
    let trigger = ::ui::Button::new("word-format-borders-corner", format!("Borders, {state}"))
        .debug_selector(|| "word-format-borders-corner".into())
        .outline()
        .enabled(enabled)
        .reveal_on_focus(&tab.inspector_scroll)
        .w_full()
        .h(px(36.))
        .px(px(8.))
        .gap(px(7.))
        .justify_between()
        .child(
            row()
                .flex_1()
                .min_w_0()
                .gap(px(7.))
                .child(
                    div()
                        .flex_none()
                        .text_color(if state == "None" { c.muted } else { c.fg })
                        .child(BorderChoice::preview(preview_kind)),
                )
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .line_height(px(14.))
                                .child("Borders"),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(10.5))
                                .line_height(px(12.))
                                .text_color(c.muted)
                                .child(state),
                        ),
                ),
        )
        .child(icon("chevron-down", 12.).text_color(c.muted));
    if !enabled {
        return trigger.into_any_element();
    }
    div()
        .flex_1()
        .min_w_0()
        .child(trigger.choice_menu(move |menu, _, _| border_options(menu, &target, borders, None)))
        .into_any_element()
}

pub(super) fn panel_line_spacing_button<Editor: crate::Host>(
    id: WordId,
    tab: &WordTab,
    paragraph: &ResolvedPara,
    mode_label: &'static str,
    cx: &Context<Editor>,
) -> AnyElement {
    let enabled = tab.command_enabled("para.lineSpacing");
    let target = MenuTarget {
        editor: cx.weak_entity(),
        tab: id,
    };
    let line = paragraph.line_spacing;
    let trigger = ::ui::Button::new(
        "word-format-spacing-corner",
        format!("Line spacing mode, {mode_label}"),
    )
    .debug_selector(|| "word-format-spacing-corner".into())
    .outline()
    .enabled(enabled)
    .reveal_on_focus(&tab.inspector_scroll)
    .w_full()
    .h(px(32.))
    .px(px(8.))
    .gap(px(6.))
    .justify_between()
    .child(div().min_w_0().truncate().child(mode_label))
    .child(icon("chevron-down", 13.));
    if !enabled {
        return trigger.into_any_element();
    }
    trigger
        .choice_menu(move |mut menu, _, _| {
            let format = |label: &'static str, params: Value, checked: bool| {
                let apply = target.apply(move |editor, w, cx| {
                    editor.run_word("para.lineSpacing", params.clone(), w, cx);
                });
                picker_item(None, label, apply).checked(checked)
            };
            menu = menu
                .accessibility_label(SPACING_TITLE)
                .min_w(px(164.))
                .check_side(Side::Right)
                .item(format(
                    "Multiple",
                    json!({"value": match line {
                        LineSpacing::Multiple(v) => v,
                        _ => 1.0,
                    }}),
                    matches!(line, LineSpacing::Multiple(_)),
                ))
                .item(format(
                    "At least",
                    json!({"atLeast": match line {
                        LineSpacing::Physical { length, .. } => length,
                        LineSpacing::Multiple(_) => 12.0,
                    }}),
                    matches!(line, LineSpacing::Physical { exact: false, .. }),
                ))
                .item(format(
                    "Exactly",
                    json!({"exactly": match line {
                        LineSpacing::Physical { length, .. } => length,
                        LineSpacing::Multiple(_) => 12.0,
                    }}),
                    matches!(line, LineSpacing::Physical { exact: true, .. }),
                ))
                .separator();
            for (label, value) in [
                ("1.0", 1.),
                ("1.15", 1.15),
                ("1.5", 1.5),
                ("2.0", 2.),
                ("2.5", 2.5),
                ("3.0", 3.),
            ] {
                menu = menu.item(format(
                    label,
                    json!({"value": value}),
                    line == LineSpacing::Multiple(value),
                ));
            }
            menu
        })
        .into_any_element()
}

pub(super) fn paragraph_buttons<Editor: crate::Host>(
    palette: font_color::Palette<'_, '_, Editor>,
    paragraph: &ResolvedPara,
    panel: bool,
) -> [AnyElement; 3] {
    let enabled = !palette.tab.storage.read_only();
    let target = MenuTarget {
        editor: palette.cx.weak_entity(),
        tab: palette.id,
    };
    let spacing_target = target.clone();
    let borders = paragraph.borders;
    let border = palette.tab.last_border;
    let paragraph = paragraph.clone();
    [
        paragraph_button(
            if panel {
                "word-format-spacing"
            } else {
                "word-line-spacing"
            },
            SPACING_TITLE,
            icon("line-spacing", ::ui::TOOL_ICON_SIZE),
            enabled,
            None,
            move |menu, state| spacing_options(menu, &spacing_target, &paragraph, Some(state)),
        ),
        palette
            .button(ColorTool::Shading { panel })
            .into_any_element(),
        paragraph_button(
            if panel {
                "word-format-borders"
            } else {
                "word-borders"
            },
            "Paragraph borders",
            BorderChoice::preview(border.kind),
            enabled,
            Some((
                format!("{} · Hold or right-click for borders", border.label),
                border.action(&target),
            )),
            move |menu, state| border_options(menu, &target, borders, Some(state)),
        ),
    ]
}

fn more_button() -> ::ui::Button {
    ::ui::Button::new("word-more", "More formatting").tool_icon("ellipsis", "More formatting")
}

fn menu_icon(name: &str) -> gpui_component::Icon {
    icon(name, 16.).mr(px(4.))
}

pub(super) fn more_height(window: &Window) -> Pixels {
    use ::ui::chrome::{TITLEBAR_HEIGHT, TOOLBAR_HEIGHT};
    (window.viewport_size().height - px(TITLEBAR_HEIGHT + TOOLBAR_HEIGHT + 8.)).max(px(32.))
}

pub(super) fn picker_panel(
    content: impl IntoElement,
    inset: Pixels,
    back: Option<::ui::Button>,
    cx: &App,
) -> Div {
    let surfaces = cx.global::<gpui_component::menu::MenuSurfaces>();
    let body = col().children(back).child(content);
    div()
        .relative()
        .w(MORE_WIDTH)
        .p(inset)
        .child((surfaces.panel)(cx, true))
        .child(
            body.with_animation("word-more-reveal", motion::enter(110), |body, t| {
                body.opacity(0.6 + 0.4 * t)
            }),
        )
}

fn more_menu<Editor: crate::Host>(
    target: MenuTarget<Editor>,
    state: FormatState,
    wide: bool,
    medium: bool,
    show_emphasis: bool,
    show_color: bool,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    move |menu, window, cx| {
        let enabled = state.enabled;
        let max_height = more_height(window);
        let run = |label, symbol: &str, id, selected| {
            target
                .format(label, id, json!({}), selected, enabled)
                .icon(menu_icon(symbol))
        };
        let mut menu = menu
            .accessibility_label("More formatting")
            .check_side(Side::Right)
            .min_w(if wide { px(220.) } else { MORE_WIDTH })
            .max_h(max_height)
            .scrollable(true);
        if enabled {
            let style_target = target.clone();
            let current_style = state.paragraph.style.clone();
            let has_title = state.has_title_style;
            menu = menu
                .submenu_with_icon(
                    Some(menu_icon("case-sensitive")),
                    "Paragraph style",
                    window,
                    cx,
                    move |mut menu, _, _| {
                        menu = menu.check_side(Side::Right).item(style_target.format(
                            "Normal",
                            "para.normal",
                            json!({}),
                            current_style == "Normal",
                            true,
                        ));
                        if has_title {
                            menu = menu.item(style_target.format(
                                "Title",
                                "para.style",
                                json!({"style": "Title"}),
                                current_style == "Title",
                                true,
                            ));
                        }
                        menu = menu.separator();
                        for level in 1..=6_u8 {
                            let id = format!("Heading{level}");
                            let label = format!("Heading {level}");
                            menu = menu.item(style_target.format(
                                label,
                                "outline.level",
                                json!({"level": level}),
                                current_style == id,
                                true,
                            ));
                        }
                        menu
                    },
                )
                .separator();
        }
        if !wide && enabled {
            if !medium {
                let case_target = target.clone();
                menu = menu
                    .item(run(
                        "Increase font size",
                        "font-increase",
                        "format.growFont",
                        false,
                    ))
                    .item(run(
                        "Decrease font size",
                        "font-decrease",
                        "format.shrinkFont",
                        false,
                    ))
                    .submenu_with_icon(
                        Some(menu_icon("change-case")),
                        "Change case",
                        window,
                        cx,
                        move |menu, _, _| case_options(menu, &case_target, state.last_case, None),
                    )
                    .separator();
            }
            if !show_emphasis {
                menu = menu
                    .item(run("Bold", "bold", "format.bold", state.character.bold))
                    .item(run(
                        "Italic",
                        "italic",
                        "format.italic",
                        state.character.italic,
                    ))
                    .item(run(
                        "Underline",
                        "underline",
                        "format.underline",
                        state.character.underline != Underline::None,
                    ));
            }
            menu = menu.item(run(
                "Strikethrough",
                "strikethrough",
                "format.strikethrough",
                state.character.strike,
            ));
            let color_item = |label: &'static str, symbol: &str, kind| {
                let target = target.clone();
                PopupMenuItem::new(label)
                    .icon(menu_icon(symbol))
                    .on_click(move |_, w, cx| {
                        let _ = target.editor.update(cx, |editor, cx| {
                            editor.show_menu_color_picker(target.tab, kind, w, cx);
                        });
                    })
            };
            if !show_color {
                menu = menu.item(color_item(
                    "Font color…",
                    "font-color",
                    ColorTool::Font { panel: false },
                ));
            }
            menu = menu.item(color_item(
                "Text highlight color…",
                "highlighter",
                ColorTool::Highlighter { panel: false },
            ));
            let (align_target, active) = (target.clone(), state.alignment());
            menu = menu.submenu_with_icon(
                Some(menu_icon("text-align-start")),
                "Alignment",
                window,
                cx,
                move |menu, _, _| {
                    ALIGNMENT.into_iter().fold(
                        menu.check_side(Side::Right),
                        |menu, (label, symbol, id, align)| {
                            menu.item(
                                align_target
                                    .format(label, id, json!({}), active == align, true)
                                    .icon(menu_icon(symbol)),
                            )
                        },
                    )
                },
            );
            if f32::from(window.viewport_size().width) < LISTS_WIDTH {
                menu = menu
                    .item(run(
                        "Bulleted list",
                        "list",
                        "para.bullets",
                        state.bullets == Some(true),
                    ))
                    .item(run(
                        "Numbered list",
                        "list-ordered",
                        "para.numbering",
                        state.bullets == Some(false),
                    ));
                menu = lists::menu_items(menu, &target);
            }
            menu = menu.separator();
        }
        menu = menu
            .item(run(
                "Superscript",
                "superscript",
                "format.superscript",
                state.character.vert_align == VertAlign::Superscript,
            ))
            .item(run(
                "Subscript",
                "subscript",
                "format.subscript",
                state.character.vert_align == VertAlign::Subscript,
            ))
            .item(run(
                "Clear formatting",
                "clear-formatting",
                "format.clear",
                false,
            ))
            .separator();
        if enabled {
            let target = target.clone();
            let spacing_target = target.clone();
            let paragraph = state.paragraph.clone();
            menu = menu.submenu_with_icon(
                Some(menu_icon("line-spacing")),
                "Line spacing",
                window,
                cx,
                move |menu, _, _| spacing_options(menu, &spacing_target, &paragraph, None),
            );
            if !wide {
                let tab = target.tab;
                let shade = target.apply(move |editor, w, cx| {
                    editor.show_menu_color_picker(tab, ColorTool::Shading { panel: false }, w, cx);
                });
                let borders = state.paragraph.borders;
                menu = menu
                    .item(
                        PopupMenuItem::new("Paragraph shading…")
                            .icon(menu_icon("paragraph-shading"))
                            .on_click(move |_, w, cx| shade(w, cx)),
                    )
                    .submenu_with_icon(
                        Some(menu_icon("paragraph-borders")),
                        "Paragraph borders",
                        window,
                        cx,
                        move |menu, _, _| border_options(menu, &target, borders, None),
                    );
            }
        } else {
            menu = menu.item(
                PopupMenuItem::new("Line spacing")
                    .icon(menu_icon("line-spacing"))
                    .disabled(true),
            );
        }
        menu.item(run(
            "Decrease indent",
            "indent-decrease",
            "para.outdent",
            false,
        ))
        .item(run(
            "Increase indent",
            "indent-increase",
            "para.indent",
            false,
        ))
        .item(
            target
                .command(
                    "Paragraph settings…",
                    Command::Word(Action::Panel(DocsPanel::Format)),
                )
                .icon(menu_icon("settings-2")),
        )
        .item(
            target
                .command(
                    "Format answer choices…",
                    Command::Word(Action::FormatExamChoices),
                )
                .icon(menu_icon("list"))
                .disabled(!enabled),
        )
        .item(
            target
                .command(
                    "Drop cap…",
                    Command::Word(Action::Panel(DocsPanel::DropCap)),
                )
                .icon(menu_icon("drop-cap")),
        )
        .separator()
        .item(
            target
                .format(
                    "Formatting marks",
                    "view.marks",
                    json!({}),
                    state.marks,
                    true,
                )
                .icon(menu_icon("pilcrow")),
        )
        .item(
            target
                .command("Show ruler", Command::Word(Action::Rulers))
                .icon(menu_icon("scale"))
                .checked(state.rulers),
        )
        .item(
            target
                .format(
                    "Outline view",
                    if state.outline_view {
                        "outline.close"
                    } else {
                        "view.outline"
                    },
                    json!({}),
                    state.outline_view,
                    true,
                )
                .icon(menu_icon("list-multilevel")),
        )
    }
}

#[derive(Default)]
struct MoreState {
    menu: Option<Entity<PopupMenu>>,
    viewport: Size<Pixels>,
    visible: bool,
}

// Both the toolbar trigger and Back open the menu in the same popover.
struct CompactMore<Editor: crate::Host> {
    target: MenuTarget<Editor>,
    medium: bool,
    show_emphasis: bool,
    show_color: bool,
    state: Entity<MoreState>,
}

impl<Editor: crate::Host> CompactMore<Editor> {
    fn open(&self, w: &mut Window, cx: &mut App) {
        let _ = self.target.editor.update(cx, |editor, cx| {
            if editor.active_word() != Some(self.target.tab) {
                return;
            }
            let Some(tab) = editor.word_mut() else { return };
            self.state.update(cx, |state, cx| {
                // Preserve the menu's scroll position on Back. A new menu would
                // scroll to the first checked command under the stationary pointer.
                let returning = tab.font_color.open_tool().is_some() || tab.lists.picker.is_some();
                tab.lists.dismiss();
                tab.font_picker = None;
                tab.font_size.dismiss();
                tab.font_color.dismiss();
                if !returning || state.viewport != w.viewport_size() {
                    state.menu = None;
                }
                state.viewport = w.viewport_size();
                let menu = state.menu.get_or_insert_with(|| {
                    let build = more_menu(
                        self.target.clone(),
                        FormatState::read(tab),
                        false,
                        self.medium,
                        self.show_emphasis,
                        self.show_color,
                    );
                    let menu = PopupMenu::build(w, cx, build);
                    cx.subscribe(&menu, |state, _, _: &DismissEvent, cx| {
                        state.visible = false;
                        cx.notify();
                    })
                    .detach();
                    menu
                });
                state.visible = true;
                menu.focus_handle(cx).focus(w, cx);
                cx.notify();
            });
        });
    }

    fn back_button(self) -> ::ui::Button {
        ::ui::action_button(
            "word-more-back",
            "Back to More formatting",
            move |_, w, cx| {
                self.open(w, cx);
            },
        )
        .size(BACK_HEIGHT)
        .child(icon("arrow-left", 16.))
    }

    fn back(self) -> ::ui::Button {
        self.back_button()
            .w_full()
            .h(BACK_HEIGHT)
            .flex_none()
            .justify_start()
            .px(px(6.))
            .gap(px(6.))
            .child("More formatting")
    }

    fn menu(self, popup: Popover, cx: &App) -> Popover {
        let state = self.state.read(cx);
        popup
            .appearance(false)
            .overlay_closable(false)
            .open(state.visible)
            .when_some(state.menu.clone(), |popup, menu| popup.child(menu))
            .on_open_change(move |open, w, cx| {
                if *open {
                    self.open(w, cx);
                } else {
                    self.state.update(cx, |state, cx| {
                        *state = MoreState::default();
                        cx.notify();
                    });
                }
            })
    }
}

#[derive(Clone)]
struct FormatState {
    paragraph: ResolvedPara,
    character: ResolvedChar,
    last_case: Option<&'static str>,
    bullets: Option<bool>,
    enabled: bool,
    marks: bool,
    rulers: bool,
    outline_view: bool,
    has_title_style: bool,
}

pub(super) fn paragraph_state(tab: &WordTab) -> (ResolvedPara, Option<bool>) {
    let session = &tab.session;
    let document = &session.doc;
    let paragraph = skaf_docs::selection_para(session);
    let bullets = paragraph
        .numbering
        .and_then(|numbering| document.numbering.level(numbering.num(), numbering.level()))
        .and_then(|level| match level.format {
            NumFormat::None => None,
            NumFormat::Bullet => Some(true),
            _ => Some(false),
        });
    (paragraph, bullets)
}

impl FormatState {
    fn read(tab: &WordTab) -> Self {
        let session = &tab.session;
        let (paragraph, bullets) = paragraph_state(tab);
        let character = tab.marker_character().unwrap_or_else(|| {
            session
                .doc
                .styles
                .resolve_char(Some(&paragraph.style), &session.caret_props())
        });
        Self {
            paragraph,
            character,
            last_case: tab.last_case,
            bullets,
            enabled: !tab.storage.read_only(),
            marks: session.view.marks,
            rulers: tab.viewport.rulers,
            outline_view: session.view.mode == skaf_docs::layout::ViewMode::Outline,
            has_title_style: session.doc.styles.find("Title").is_some(),
        }
    }

    fn alignment(&self) -> Align {
        self.paragraph.align.visual(self.paragraph.bidi)
    }
}

fn doc_underline(style: UnderlineStyle) -> Underline {
    match style {
        UnderlineStyle::Single => Underline::Single,
        UnderlineStyle::Double => Underline::Double,
        UnderlineStyle::Thick => Underline::Thick,
        UnderlineStyle::Dotted => Underline::Dotted,
        UnderlineStyle::Dash => Underline::Dash,
        UnderlineStyle::DotDash => Underline::DotDash,
        UnderlineStyle::DotDotDash => Underline::DotDotDash,
        UnderlineStyle::Wave => Underline::Wave,
    }
}

pub(super) fn underline_toggle(tab: &WordTab) -> Value {
    if FormatState::read(tab).character.underline == Underline::None {
        json!({"style": doc_underline(tab.underline_style).ooxml()})
    } else {
        json!({"value": false})
    }
}

pub(super) fn emphasis_buttons<Editor: crate::Host>(
    id: WordId,
    tab: &WordTab,
    character: &ResolvedChar,
    panel: bool,
    cx: &Context<Editor>,
) -> [AnyElement; 3] {
    let [bold, italic] = [
        (
            "Bold",
            "bold",
            "B",
            "format.bold",
            "word-format-bold",
            character.bold,
        ),
        (
            "Italic",
            "italic",
            "I",
            "format.italic",
            "word-format-italic",
            character.italic,
        ),
    ]
    .map(|(label, symbol, text, command, panel_id, selected)| {
        let key = if panel { panel_id } else { command };
        let b = button(key, label, Command::Word(Action::Run(command)), cx)
            .tip(label)
            .enabled(!tab.storage.read_only())
            .selected(selected);
        if panel {
            let c = ::ui::palette(cx);
            b.reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .selected(selected)
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .px_0()
                .when(selected, |b| {
                    b.child(::ui::surface::outline(::ui::surface::CONTROL, px(1.), c.fg))
                })
                .child(icon(symbol, 16.))
                .into_any_element()
        } else {
            b.size(px(32.))
                .child(
                    div()
                        .when(text == "B", |s| s.font_weight(FontWeight::BOLD))
                        .when(text == "I", |s| s.italic())
                        .child(text),
                )
                .into_any_element()
        }
    });
    [
        bold,
        italic,
        underline_button(id, tab, character.underline, panel, cx).into_any_element(),
    ]
}

fn underline_button<Editor: crate::Host>(
    id: WordId,
    tab: &WordTab,
    active: Underline,
    panel: bool,
    cx: &Context<Editor>,
) -> Div {
    let toggle = if panel {
        "word-format-underline"
    } else {
        "format.underline"
    };
    let current = UnderlineStyle::ALL
        .into_iter()
        .find(|&s| doc_underline(s) == active)
        .unwrap_or(tab.underline_style);
    if tab.storage.read_only() {
        return row().when(panel, |r| r.flex_1().min_w_0()).child(
            ::ui::Button::new(toggle, "Underline")
                .enabled(false)
                .when_else(
                    panel,
                    |b| b.outline().flex_1().h(px(32.)).px_0(),
                    |b| b.size(px(32.)),
                )
                .child(underline::glyph(current)),
        );
    }
    let weak = cx.weak_entity();
    let action: flyout::Action = Box::new(move |w, cx| {
        let _ = weak.update(cx, |editor, cx| {
            editor.dispatch(Command::Word(Action::Run("format.underline")), w, cx)
        });
    });
    let trigger = if panel {
        underline::Trigger::Split {
            id: toggle,
            title: "Underline",
            action,
            selected: active != Underline::None,
        }
    } else {
        underline::Trigger::Tool {
            id: toggle,
            title: "Underline",
            action,
            selected: active != Underline::None,
            show_label: false,
        }
    };
    underline::picker(trigger, current, cx, move |editor, style, w, cx| {
        if editor.active_word() == Some(id)
            && let Some(tab) = editor.word_mut()
        {
            tab.underline_style = style;
            editor.run_word(
                "format.underline",
                json!({"style": doc_underline(style).ooxml()}),
                w,
                cx,
            );
        }
    })
}

pub(super) fn writing_bar<Editor: crate::Host>(
    id: WordId,
    tab: &WordTab,
    width: f32,
    pages: bool,
    c: ::ui::Colors,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Div {
    let state = FormatState::read(tab);
    tab.font_size.sync(false, state.character.size, w, cx);
    // Each icon consumes a 32-point target plus toolbar spacing. Keep the
    // complete desktop groups together once the file and view controls fit.
    let wide = width >= FULL_WIDTH;
    let medium = width >= 860.;
    let tight = wide && width < 1420.;
    let labels = width >= 965. && !tight;
    let target = MenuTarget {
        editor: cx.weak_entity(),
        tab: id,
    };
    let table_tools = tab.table_tools(target.clone());
    let show_emphasis = width >= 620.;
    let show_color = width >= 660.;
    let compact = (!wide).then(|| CompactMore {
        target: target.clone(),
        medium,
        show_emphasis,
        show_color,
        state: w.use_keyed_state(("word-more-menu", id.0), cx, |_, _| MoreState::default()),
    });
    let action = |id, symbol, label, run, selected| {
        btn(id, symbol, label, Command::Word(Action::Run(run)), cx)
            .selected(selected)
            .enabled(state.enabled)
    };
    let gap = px(
        if table_tools.is_some() && (width < 390. || (tight && width < FULL_WIDTH + 36.)) {
            1.
        } else if tight || (table_tools.is_some() && medium && width < 1460.) {
            2.
        } else {
            4.
        },
    );
    let leading = row()
        .child(
            btn(
                "word-pages",
                "panel-left",
                "Show or hide pages",
                Command::Word(Action::Pages),
                cx,
            )
            .panel_selected(pages),
        )
        .when(width >= 540., |bar| {
            bar.child(rule(c))
                .child(
                    btn("word-undo", "undo-2", "Undo", Command::Undo, cx)
                        .enabled(state.enabled && tab.history_available(false)),
                )
                .child(
                    btn("word-redo", "redo-2", "Redo", Command::Redo, cx)
                        .enabled(state.enabled && tab.history_available(true)),
                )
        });
    let font = state.character.font.clone();
    let font_width = if width >= 1420. {
        (width * 0.13).clamp(170., 226.)
    } else if width >= 980. {
        154.
    } else if width >= 760. {
        142.
    } else if width >= 390. {
        96.
    } else {
        72.
    };
    let trigger = dropdown_button(
        "word-font",
        "Font family",
        font.clone(),
        font_width,
        state.enabled,
    );
    let mut tools = row()
        .child(if state.enabled {
            fonts::popover(trigger, tab, font, false, cx).into_any_element()
        } else {
            trigger.into_any_element()
        })
        .child(font_size::control(
            id,
            tab,
            state.character.size,
            false,
            state.enabled,
            w,
            cx,
        ));
    if medium {
        tools = tools.child(font_actions(id, tab, false, cx)).child(rule(c));
    }
    if show_emphasis {
        tools = tools.children(emphasis_buttons(id, tab, &state.character, false, cx));
    }
    if wide {
        tools = tools.child(action(
            "word-strike",
            "strikethrough",
            "Strikethrough",
            "format.strikethrough",
            state.character.strike,
        ));
    }
    let palette = font_color::Palette::new(id, tab, &state.character, &state.paragraph, c, cx);
    if show_color {
        tools = tools.child(palette.button(ColorTool::Font { panel: false }));
    }
    if wide {
        tools = tools
            .child(palette.button(ColorTool::Highlighter { panel: false }))
            .child(rule(c));
        tools = tools.children(alignment_buttons(state.alignment(), |label, id, _| {
            button(id, label, Command::Word(Action::Run(id)), cx).enabled(state.enabled)
        }));
        tools = tools.children(paragraph_buttons(palette, &state.paragraph, false));
    }
    let show_lists = width >= LISTS_WIDTH;
    if show_lists {
        tools = tools
            .child(rule(c))
            .children(lists::buttons(id, tab, &state, c, w, cx));
    }
    let find = if labels {
        labeled("word-search", "search", "Find", Command::Search, cx).px(px(6.))
    } else {
        btn("word-search", "search", "Find", Command::Search, cx)
    };
    let open = |panel| tab.inspector && tab.panel == panel;
    let overflow_color = tab.font_color.open_tool().filter(|kind| match kind {
        ColorTool::Font { panel: false } => !show_color,
        ColorTool::Highlighter { panel: false } | ColorTool::Shading { panel: false } => !wide,
        ColorTool::Font { panel: true }
        | ColorTool::Highlighter { panel: true }
        | ColorTool::Shading { panel: true } => false,
    });
    // Keep the same measured trigger when a picker replaces the menu. A new
    // popover would spend its first frame measuring the button.
    let more = if let Some(compact) = compact {
        let popup = Popover::new("word-compact-more").trigger(more_button());
        if !show_lists && let Some(picker) = &tab.lists.picker {
            picker.in_menu(tab, popup, compact, c, w, cx)
        } else if let Some(kind) = overflow_color {
            palette.in_menu(kind, popup, compact.back(), w)
        } else {
            compact.menu(popup, cx)
        }
        .into_any_element()
    } else {
        more_button()
            .dropdown_menu(more_menu(
                target,
                state,
                wide,
                medium,
                show_emphasis,
                show_color,
            ))
            .into_any_element()
    };
    let inspector_panel = if tab.panel == DocsPanel::Format
        && (tab.inspector || !crate::ui::compact_workspace(width))
    {
        DocsPanel::Format
    } else {
        DocsPanel::Tools
    };
    let trailing = row()
        .child(find.panel_selected(open(DocsPanel::Find)))
        .when(width >= 720., |bar| {
            bar.child(
                btn(
                    "word-styles",
                    "paint-brush",
                    "Styles",
                    Command::Word(Action::Run("styles.pane")),
                    cx,
                )
                .panel_selected(open(DocsPanel::Styles)),
            )
        })
        .when(width >= 540., |bar| {
            bar.child(
                btn(
                    "word-review",
                    "message-square",
                    "Review",
                    Command::Word(Action::TogglePanel(DocsPanel::Review)),
                    cx,
                )
                .panel_selected(open(DocsPanel::Review)),
            )
        })
        .child(
            btn(
                "word-inspector",
                "wrench",
                "Show or hide the inspector",
                Command::Word(Action::TogglePanel(inspector_panel)),
                cx,
            )
            .panel_selected(open(DocsPanel::Tools) || open(DocsPanel::Format)),
        );
    ::ui::chrome::align_toolbar(
        ::ui::chrome::toolbar(!medium, c),
        ::ui::chrome::toolbar_alignment(cx),
        gap,
        leading,
        Some(tools.children(table_tools).child(more)),
        trailing,
        (width >= 760.).then(|| rule(c)),
    )
}
