use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{prelude::*, *};
use gpui_component::{
    WindowExt as _,
    dialog::{DialogClose, DialogFooter},
    input::InputEvent,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use skaf_sheets_engine::{
    CellAlignment, HorizontalAlign as H, TextOrientation, VerticalAlign as V,
};
use ui::{Button, InputState, action_button, col, icon, row};

use super::{FormatChoice, SheetFormatting, flyout};

const ORIENTATIONS: [(&str, TextOrientation, &str); 6] = [
    ("Horizontal", TextOrientation::Degrees(0), "text-horizontal"),
    (
        "Angle Counterclockwise",
        TextOrientation::Degrees(45),
        "text-orientation",
    ),
    (
        "Angle Clockwise",
        TextOrientation::Degrees(-45),
        "text-angle-clockwise",
    ),
    ("Vertical Text", TextOrientation::Vertical, "text-vertical"),
    (
        "Rotate Text Up",
        TextOrientation::Degrees(90),
        "text-rotate-up",
    ),
    (
        "Rotate Text Down",
        TextOrientation::Degrees(-90),
        "text-rotate-down",
    ),
];

pub(super) fn orientation_presentation(
    orientation: TextOrientation,
) -> Option<(&'static str, &'static str)> {
    ORIENTATIONS
        .iter()
        .find_map(|&(label, value, symbol)| (value == orientation).then_some((label, symbol)))
}

const HORIZONTAL: [(&str, H); 5] = [
    ("General", H::General),
    ("Left", H::Left),
    ("Center", H::Center),
    ("Right", H::Right),
    ("Center Across Selection", H::CenterContinuous),
];

const VERTICAL: [(&str, V); 3] = [
    ("Top", V::Top),
    ("Middle", V::Center),
    ("Bottom", V::Bottom),
];

/// A missing value represents a mixed selection or a field omitted from an edit.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct AlignmentFields {
    horizontal: Option<H>,
    vertical: Option<V>,
    wrap_text: Option<bool>,
    pub(super) indent: Option<u8>,
    orientation: Option<TextOrientation>,
}

impl From<CellAlignment> for AlignmentFields {
    fn from(value: CellAlignment) -> Self {
        Self {
            horizontal: Some(value.horizontal),
            vertical: Some(value.vertical),
            wrap_text: Some(value.wrap_text),
            indent: Some(value.indent),
            orientation: Some(value.orientation),
        }
    }
}

impl AlignmentFields {
    pub(super) fn retain_common(&mut self, value: CellAlignment) {
        *self = Self {
            horizontal: self.horizontal.filter(|&field| field == value.horizontal),
            vertical: self.vertical.filter(|&field| field == value.vertical),
            wrap_text: self.wrap_text.filter(|&field| field == value.wrap_text),
            indent: self.indent.filter(|&field| field == value.indent),
            orientation: self.orientation.filter(|&field| field == value.orientation),
        };
    }

    fn changes_since(self, initial: Self) -> Self {
        Self {
            horizontal: self
                .horizontal
                .filter(|&field| Some(field) != initial.horizontal),
            vertical: self
                .vertical
                .filter(|&field| Some(field) != initial.vertical),
            wrap_text: self
                .wrap_text
                .filter(|&field| Some(field) != initial.wrap_text),
            indent: self.indent.filter(|&field| Some(field) != initial.indent),
            orientation: self
                .orientation
                .filter(|&field| Some(field) != initial.orientation),
        }
    }

    fn apply(self, alignment: &mut CellAlignment) {
        if let Some(horizontal) = self.horizontal {
            alignment.horizontal = horizontal;
        }
        if let Some(vertical) = self.vertical {
            alignment.vertical = vertical;
        }
        if let Some(wrap_text) = self.wrap_text {
            alignment.wrap_text = wrap_text;
        }
        if let Some(indent) = self.indent {
            alignment.set_indent(indent);
        }
        if let Some(orientation) = self.orientation {
            alignment.orientation = orientation;
        }
    }
}

impl SheetFormatting {
    pub(super) fn orientation_options(
        &self,
        mut menu: PopupMenu,
        flyout: Option<&Entity<flyout::Flyout>>,
    ) -> PopupMenu {
        menu = menu.label("Text orientation");
        for (label, orientation, symbol) in ORIENTATIONS {
            let target = self.target.clone();
            menu = menu.item(orientation_item(flyout, label, symbol, move |w, cx| {
                target.apply_choice(FormatChoice::Orientation(orientation), w, cx);
            }));
        }
        let format = self.clone();
        menu.separator().item(orientation_item(
            flyout,
            "Format Cell Alignment",
            "sheet-cell-alignment",
            move |w, cx| {
                let format = format.clone();
                w.defer(cx, move |w, cx| format.open_alignment_dialog(w, cx));
            },
        ))
    }

    fn open_alignment_dialog(&self, w: &mut Window, cx: &mut App) {
        let target = self.target.clone();
        let initial = self.mixed.alignment;
        let c = self.c;
        let fields = Rc::new(Cell::new(initial));
        let stacked = Rc::new(Cell::new(
            initial.orientation == Some(TextOrientation::Vertical),
        ));
        let indent = alignment_input(initial.indent.map(|indent| indent.to_string()), w, cx);
        let degrees = alignment_input(
            initial.orientation.map(|value| match value {
                TextOrientation::Degrees(angle) => angle.to_string(),
                TextOrientation::Vertical => "0".to_owned(),
            }),
            w,
            cx,
        );
        w.open_dialog(cx, move |dialog, w, cx| {
            let (indent_value, invalid_indent) = read_number::<u8>(indent.read(cx).value().trim());
            let (degree_value, invalid_angle) = read_number::<i8>(degrees.read(cx).value().trim());
            let is_stacked = stacked.get();
            let invalid_angle = !is_stacked
                && (invalid_angle
                    || degree_value.is_some_and(|angle| !(-90..=90).contains(&angle)));
            let orientation = if is_stacked {
                Some(TextOrientation::Vertical)
            } else {
                degree_value.map(TextOrientation::Degrees)
            };
            let draft = AlignmentFields {
                indent: indent_value,
                orientation,
                ..fields.get()
            };
            let changes = draft.changes_since(initial);
            let apply_target = target.clone();
            let toggle_stacked = stacked.clone();
            let toggle_degrees = degrees.clone();
            let body = col()
                .id("sheets-alignment-settings")
                .max_h((w.viewport_size().height - px(160.)).max(px(80.)))
                .overflow_y_scroll()
                .gap_3()
                .child(
                    row()
                        .gap_3()
                        .child(choice_field(
                            "sheets-alignment-horizontal",
                            "Horizontal",
                            &HORIZONTAL,
                            fields.clone(),
                            |f| f.horizontal,
                            |f, v| f.horizontal = Some(v),
                        ))
                        .child(choice_field(
                            "sheets-alignment-vertical",
                            "Vertical",
                            &VERTICAL,
                            fields.clone(),
                            |f| f.vertical,
                            |f, v| f.vertical = Some(v),
                        )),
                )
                .child(
                    row()
                        .gap_3()
                        .child(field(
                            "Indent",
                            ui::field(&indent, invalid_indent, |input| {
                                ui::input_height(input.aria_label("Indent"), px(32.))
                            }),
                        ))
                        .child(choice_field(
                            "sheets-alignment-wrap",
                            "Wrap text",
                            &[("Off", false), ("On", true)],
                            fields.clone(),
                            |f| f.wrap_text,
                            |f, v| f.wrap_text = Some(v),
                        )),
                )
                .child(
                    row()
                        .gap_3()
                        .child(field(
                            "Angle (degrees)",
                            ui::field(&degrees, invalid_angle, |input| {
                                ui::input_height(
                                    input.aria_label("Angle in degrees").disabled(is_stacked),
                                    px(32.),
                                )
                            }),
                        ))
                        .child(
                            action_button(
                                "sheets-alignment-stacked",
                                "Vertical text",
                                move |_, w, cx| {
                                    toggle_stacked.set(!is_stacked);
                                    if is_stacked
                                        && toggle_degrees.read(cx).value().trim().is_empty()
                                    {
                                        toggle_degrees
                                            .update(cx, |input, cx| input.set_value("0", w, cx));
                                    }
                                    w.refresh();
                                },
                            )
                            .outline()
                            .selected(is_stacked)
                            .child(icon("text-vertical", 16.))
                            .child("Vertical text")
                            .mt(px(21.))
                            .h(px(32.))
                            .flex_1(),
                        ),
                )
                .when(invalid_indent || invalid_angle, |body| {
                    body.child(
                        div()
                            .text_sm()
                            .text_color(c.danger)
                            .child(if invalid_indent {
                                "Enter an indent from 0 to 255."
                            } else {
                                "Enter an angle from -90 to 90 degrees."
                            }),
                    )
                });
            dialog
                .title("Format Cell Alignment")
                .centered()
                .width(px(402.))
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(
                            div()
                                .w(px(80.))
                                .child(DialogClose::new().trigger(|button| button.label("Cancel"))),
                        )
                        .child(
                            action_button("sheets-alignment-apply", "Apply", move |_, w, cx| {
                                w.close_dialog(cx);
                                apply_target.apply(
                                    Arc::new(move |style| changes.apply(&mut style.alignment)),
                                    w,
                                    cx,
                                );
                            })
                            .debug_selector(|| "sheets-alignment-apply".into())
                            .primary()
                            .w(px(80.))
                            .h(px(32.))
                            .enabled(
                                changes != AlignmentFields::default()
                                    && !invalid_indent
                                    && !invalid_angle,
                            )
                            .child("Apply"),
                        ),
                )
        });
    }
}

fn orientation_item(
    flyout: Option<&Entity<flyout::Flyout>>,
    label: &'static str,
    symbol: &'static str,
    choose: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let item = if let Some(flyout) = flyout {
        flyout::item(flyout, label, move || row().child(label), choose)
    } else {
        PopupMenuItem::new(label).on_click(move |_, w, cx| choose(w, cx))
    };
    item.icon(icon(symbol, 16.))
}

fn alignment_input(value: Option<String>, w: &mut Window, cx: &mut App) -> Entity<InputState> {
    let is_mixed = value.is_none();
    let input = cx.new(|cx| {
        InputState::new(w, cx)
            .default_value(value.unwrap_or_default())
            .placeholder(if is_mixed { "Mixed" } else { "" })
    });
    cx.subscribe(&input, |_, _: &InputEvent, cx| cx.refresh_windows())
        .detach();
    input
}

fn read_number<T: std::str::FromStr>(value: &str) -> (Option<T>, bool) {
    let number = value.parse().ok();
    let invalid = !value.is_empty() && number.is_none();
    (number, invalid)
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    col()
        .debug_selector(|| label.into())
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(div().text_sm().child(label))
        .child(control)
}

fn choice_field<T: Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    options: &'static [(&'static str, T)],
    fields: Rc<Cell<AlignmentFields>>,
    get: fn(AlignmentFields) -> Option<T>,
    set: fn(&mut AlignmentFields, T),
) -> Div {
    let current = get(fields.get());
    let value = options
        .iter()
        .find_map(|&(label, value)| (Some(value) == current).then_some(label));
    field(
        label,
        Button::new(id, label)
            .outline()
            .justify_between()
            .w_full()
            .h(px(32.))
            .child(
                div()
                    .truncate()
                    .child(value.unwrap_or(if current.is_some() {
                        "From workbook"
                    } else {
                        "Mixed"
                    })),
            )
            .child(icon("chevron-down", 11.))
            .dropdown_menu(move |mut menu, _, _| {
                for &(label, value) in options {
                    let fields = fields.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(Some(value) == current)
                            .on_click(move |_, w, _| {
                                let mut next = fields.get();
                                set(&mut next, value);
                                fields.set(next);
                                w.refresh();
                            }),
                    );
                }
                menu
            }),
    )
}
