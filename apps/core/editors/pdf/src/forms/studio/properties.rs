use super::*;
use crate::ui::{button, inspector, labeled};
use panel::{note, property_block};
use skaf_pdf_engine::FieldLookPatch;

impl Measure {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Top => "Top",
            Self::Width => "Width",
            Self::Height => "Height",
        }
    }
    pub(super) fn value(self, [x, y, right, bottom]: [f64; 4]) -> f64 {
        match self {
            Self::Left => x,
            Self::Top => y,
            Self::Width => right - x,
            Self::Height => bottom - y,
        }
    }
    pub(super) fn display(self, rect: [f64; 4]) -> String {
        let value = format!("{:.2}", self.value(rect));
        value.trim_end_matches('0').trim_end_matches('.').to_owned()
    }

    pub(super) fn updated(self, rect: [f64; 4], text: &str, page: [f64; 2]) -> Result<[f64; 4]> {
        let value = text
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.)
            .context("Enter a positive measurement in points or zero.")?;
        let [x, y, right, bottom] = rect;
        let width = right - x;
        let height = bottom - y;
        let (next_width, next_height) = match self {
            Self::Width => (value, height),
            Self::Height => (width, value),
            _ => (width, height),
        };
        let next = match self {
            Self::Left => [value, y, value + width, bottom],
            Self::Top => [x, value, right, value + height],
            Self::Width => [x, y, x + value, bottom],
            Self::Height => [x, y, right, y + value],
        };
        ensure!(
            next_width >= 4. && next_height >= 4.,
            "A field must be at least 4 points wide and high."
        );
        ensure!(
            next[2] <= page[0] + 0.001 && next[3] <= page[1] + 0.001,
            "Keep the field inside the page."
        );
        Ok(next)
    }
}

impl Editor {
    pub(super) fn toggle_appearance(&mut self, border: bool, cx: &mut Context<Self>) -> Result<()> {
        let (field, _) = self.studio_editable()?;
        let look = self
            .doc()
            .context("The document was closed.")?
            .field_look(&field.name)
            .context("Appearance unavailable.")?;
        let mut patch = FieldLookPatch::default();
        if border {
            patch.border = Some(look.border.is_none().then_some([0.; 3]));
            if look.border.is_none() && look.width == 0. {
                patch.width = Some(1.);
            }
        } else {
            patch.fill = Some(look.fill.is_none().then_some([1.; 3]));
        }
        self.studio_props(
            FieldProps {
                appearance: Some(patch),
                ..Default::default()
            },
            cx,
        )
    }

    pub(super) fn studio_properties(&self, f: &FormField, i: usize, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let radio = f.kind == FormFieldKind::Radio;
        let mut block = col().flex_none().w_full();
        if let Err(error) = self.studio_editable() {
            return block
                .px(px(6.))
                .child(div().truncate().child(f.name.clone()))
                .child(note(error.to_string(), c));
        }
        let edit = |id: &'static str, title: &'static str, value: String, prop: Property| {
            let tip = format!("{title} · {value}");
            button(id, tip.clone(), Command::Ask(Form::Studio(prop)), cx)
                .outline()
                .reveal_on_focus(&self.studio.scroll)
                .tip(tip)
                .w_full()
                .min_w_0()
                .h(px(32.))
                .px(px(8.))
                .gap(px(8.))
                .child(div().flex_1().min_w_0().truncate().child(value))
                .child(icon("pencil", 14.).text_color(c.muted))
        };
        let check = |id, label, checked, action| {
            inspector::checkbox(id, label, checked, c, cx, move |e, w, cx| {
                e.dispatch(Command::Studio(action), w, cx)
            })
            .reveal_on_focus(&self.studio.scroll)
            .h(px(32.))
            .text_size(px(13.))
        };
        let title = if radio { "Group name" } else { "Field name" };
        let mut field =
            col()
                .gap(px(4.))
                .child(self.studio_property_input(0, "studio-rename", title, cx));
        field = field.child(check(
            "studio-required",
            if radio {
                "Require a selection"
            } else {
                "Required"
            },
            f.has(field_flags::REQUIRED),
            Action::Required,
        ));
        field = match f.kind {
            FormFieldKind::Text if f.is_comb() => field.child(edit(
                "studio-cells",
                "Number of cells",
                format!("{} cells", f.max_len.unwrap_or_default()),
                Property::Cells,
            )),
            FormFieldKind::Text
                if !matches!(
                    f.actions.format,
                    skaf_pdf_engine::form_scripts::Format::Date(_)
                ) && !f.has(field_flags::PASSWORD) =>
            {
                field.child(check(
                    "studio-multiline",
                    "Multiline",
                    f.has(field_flags::MULTILINE),
                    Action::Multiline,
                ))
            }
            FormFieldKind::List | FormFieldKind::Combo
                if f.options.iter().all(|(v, s)| v == s && !s.contains(',')) =>
            {
                field.child(edit(
                    "studio-choices",
                    "Edit choices",
                    format!("Edit choices ({})", f.options.len()),
                    Property::Options,
                ))
            }
            FormFieldKind::Signature => field.child(note(
                "Sign this field in a viewer that supports digital signatures.",
                c,
            )),
            _ => field,
        };
        block = block.gap(px(crate::ui::SECTION_GAP)).child(property_block(
            if radio { "Group" } else { "Field" },
            "sliders-horizontal",
            field,
            c,
        ));
        if radio {
            let options = col()
                .gap(px(4.))
                .child(edit(
                    "studio-export",
                    "Option value",
                    f.export_of(i).unwrap_or("Option").to_owned(),
                    Property::Export,
                ))
                .children(
                    f.widgets
                        .iter()
                        .enumerate()
                        .filter(|(_, option)| option.page == Some(self.page()) && !option.hidden)
                        .filter_map(|(widget, _)| {
                            let field = self.studio.selected?.field;
                            let label = f
                                .export_of(widget)
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("Option {}", widget + 1));
                            Some(
                                inspector::panel_control(
                                    ("studio-radio-option", widget),
                                    label.clone(),
                                    widget == i,
                                    c,
                                    cx,
                                    move |e, w, cx| {
                                        e.dispatch(
                                            Command::Studio(Action::Select(field, widget)),
                                            w,
                                            cx,
                                        )
                                    },
                                )
                                .without_pressed_fill()
                                .aria_selected(widget == i)
                                .text_size(px(13.))
                                .reveal_on_focus(&self.studio.scroll)
                                .h(px(32.))
                                .w_full()
                                .min_w_0()
                                .px(px(8.))
                                .gap(px(8.))
                                .child(icon(if widget == i { "circle-dot" } else { "circle" }, 14.))
                                .child(div().truncate().child(label)),
                            )
                        }),
                )
                .child(
                    labeled(
                        "studio-radio-add",
                        "plus",
                        "Add option to group",
                        Command::Studio(Action::AddOption),
                        cx,
                    )
                    .outline()
                    .reveal_on_focus(&self.studio.scroll)
                    .w_full(),
                )
                .when(f.widgets.len() > 1, |s| {
                    s.child(
                        labeled(
                            "studio-delete",
                            "trash",
                            "Remove option",
                            Command::Studio(Action::Delete),
                            cx,
                        )
                        .reveal_on_focus(&self.studio.scroll)
                        .text_color(c.danger),
                    )
                });
            block = block.child(property_block("Radio options", "circle-dot", options, c));
        }
        let Some(doc) = self.doc() else { return block };
        let number = |measure: Measure| {
            let id = match measure {
                Measure::Left => "studio-left",
                Measure::Top => "studio-top",
                Measure::Width => "studio-width",
                Measure::Height => "studio-height",
            };
            self.studio_property_input(measure as usize + 1, id, measure.title(), cx)
        };
        let overlaps = self.studio_overlap_count();
        block = block.child(property_block(
            "Transform",
            "move",
            col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .child(number(Measure::Left))
                        .child(number(Measure::Top)),
                )
                .child(
                    div()
                        .flex()
                        .items_start()
                        .child(number(Measure::Width))
                        .child(number(Measure::Height)),
                )
                .when(overlaps > 0, |s| {
                    s.child(
                        note(
                            format!(
                                "Overlaps {overlaps} other field{}.",
                                if overlaps == 1 { "" } else { "s" }
                            ),
                            c,
                        )
                        .text_color(c.danger),
                    )
                })
                .child(note(
                    "Enter to apply · Esc to revert\nArrows move 1 pt, Shift + arrows 10 pt.",
                    c,
                )),
            c,
        ));
        if let Some(look) = doc.field_look(&f.name) {
            let appearance = col()
                .gap(px(4.))
                .child(check(
                    "studio-border",
                    "Border",
                    look.border.is_some(),
                    Action::ToggleBorder,
                ))
                .child(check(
                    "studio-fill-color",
                    "Background fill",
                    look.fill.is_some(),
                    Action::ToggleFill,
                ));
            block = block.child(property_block(
                if radio {
                    "Group appearance"
                } else {
                    "Appearance"
                },
                "palette",
                appearance,
                c,
            ));
        }
        let (label, delete) = if radio {
            ("Delete group", Action::DeleteGroup)
        } else if f.widgets.len() > 1 {
            ("Remove instance", Action::Delete)
        } else {
            ("Delete field", Action::Delete)
        };
        let actions = col().child(
            labeled(
                "studio-delete-field",
                "trash",
                label,
                Command::Studio(delete),
                cx,
            )
            .w_full()
            .reveal_on_focus(&self.studio.scroll)
            .text_color(c.danger),
        );
        block.child(property_block("Quick actions", "ellipsis", actions, c))
    }
}
