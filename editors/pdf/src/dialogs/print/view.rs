use super::*;
mod destination;
mod header;
mod preview;
mod settings;
use gpui_component::live_region::LiveRegion;

pub(super) fn scrollbar(scroll: &ScrollHandle) -> Div {
    use gpui_component::scroll::{Scrollbar, ScrollbarMode};
    div().absolute().inset_0().child(
        Scrollbar::vertical(scroll)
            .mode(ScrollbarMode::Always)
            .viewport_from_layout(),
    )
}

fn printer_name(p: &Printer) -> String {
    if p.description.is_empty() {
        p.name.clone()
    } else {
        p.description.clone()
    }
}

struct Controls<'a> {
    setup: &'a Setup,
    cx: &'a Context<'a, Editor>,
    c: Colors,
    compact: bool,
}

impl Controls<'_> {
    fn target(&self) -> Pixels {
        px(if self.compact { 44. } else { 32. })
    }

    fn label(&self, label: &'static str) -> Div {
        div()
            .flex_none()
            .min_w(px(if self.compact { 74. } else { 94. }))
            .child(label)
    }

    fn button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        change: impl Fn(&mut Setup) + 'static,
        refresh: bool,
    ) -> ::ui::Button {
        ::ui::action_button(
            id,
            label,
            self.cx.listener(move |editor, _, w, cx| {
                if let Some(s) = editor.print_setup() {
                    let pages = s.pages;
                    change(s);
                    let entering_range = s.pages == Pages::Range && s.pages != pages;
                    if refresh {
                        s.changed = true;
                    }
                    if entering_range {
                        editor.focus_print_range(pages, w, cx);
                    }
                    if refresh {
                        editor.refresh_print(w, cx);
                    }
                    cx.notify();
                }
            }),
        )
        .h(self.target())
        .min_w_0()
        .gap(px(6.))
        .justify_center()
    }

    fn checkbox(
        &self,
        id: &'static str,
        title: &'static str,
        value: bool,
        change: fn(&mut Setup, bool),
    ) -> ::ui::Checkbox {
        ::ui::Checkbox::new(
            id,
            title,
            value,
            self.cx.listener(move |editor, checked: &bool, w, cx| {
                if let Some(s) = editor.print_setup() {
                    change(s, *checked);
                    s.changed = true;
                    editor.refresh_print(w, cx);
                }
            }),
        )
        .w_full()
        .h(self.target())
        .px(px(4.))
    }

    fn choices<T: Copy + PartialEq + 'static>(
        &self,
        items: &[(&'static str, T)],
        current: T,
        change: fn(&mut Setup, T),
    ) -> Div {
        row()
            .flex_none()
            .gap(px(4.))
            .children(items.iter().map(|&(title, value)| {
                self.button(title, title, move |s| change(s, value), current != value)
                    .flex_1()
                    .outline()
                    .when(self.compact, |b| b.text_size(px(12.)))
                    .selected(current == value)
                    .child(title)
            }))
    }

    fn picker<T: Copy + PartialEq + 'static>(
        &self,
        label: &'static str,
        options: &[(&str, T)],
        selected: T,
        change: fn(&mut Setup, T),
    ) -> Div {
        self.picker_with(label, options, selected, change, true)
    }

    fn picker_no_refresh<T: Copy + PartialEq + 'static>(
        &self,
        label: &'static str,
        options: &[(&str, T)],
        selected: T,
        change: fn(&mut Setup, T),
    ) -> Div {
        self.picker_with(label, options, selected, change, false)
    }

    fn picker_with<T: Copy + PartialEq + 'static>(
        &self,
        label: &'static str,
        options: &[(&str, T)],
        selected: T,
        change: fn(&mut Setup, T),
        refresh: bool,
    ) -> Div {
        let value = options.iter().position(|(_, v)| *v == selected);
        let names = options
            .iter()
            .map(|(s, _)| s.to_string())
            .collect::<Vec<_>>();
        let values = options.iter().map(|(_, v)| *v).collect::<Vec<_>>();
        self.selector(label, names, value, move |i, e, w, cx| {
            if let Some(s) = e.print_setup() {
                s.changed = true;
                change(s, values[i]);
                if refresh {
                    e.refresh_print(w, cx);
                } else {
                    cx.notify();
                }
            }
        })
    }

    fn selector(
        &self,
        label: &'static str,
        names: Vec<String>,
        selected: Option<usize>,
        select: impl Fn(usize, &mut Editor, &mut Window, &mut Context<Editor>) + 'static,
    ) -> Div {
        let printer = label == "Printer";
        let loading = label == "Paper"
            && (self.setup.driver_lookup.is_some() || self.setup.discovering.is_some());
        let value = if loading {
            "Loading sizes".to_string()
        } else {
            selected
                .and_then(|i| names.get(i))
                .cloned()
                .unwrap_or_else(|| "Choose a printer".into())
        };
        let enabled = !loading && !names.is_empty();
        let trigger = self.setup.trigger_info(label, self.cx);
        let open = self.setup.picker.as_ref().is_some_and(|p| p.label == label);
        let select = std::rc::Rc::new(select);
        let button = ::ui::action_button(
            if printer { "print-destination" } else { label },
            format!("{label}, {value}"),
            self.cx.listener(move |e, _, w, cx| {
                if let Some(s) = e.print_setup() {
                    s.open_choices(label, names.clone(), selected, select.clone(), w, cx);
                }
            }),
        )
        .track_focus(&trigger.focus)
        .enabled(enabled)
        .expanded(open)
        .outline()
        .flex_1()
        .min_w_0()
        .min_h(self.target())
        .px(::ui::choice::TRIGGER_PADDING)
        .py(px(5.))
        .gap(px(4.))
        .when(printer, |b| {
            b.child(icon(
                if self.setup.printer.is_some() {
                    "printer"
                } else {
                    "file-output"
                },
                16.,
            ))
        })
        .child(
            div()
                .min_w_0()
                .flex_1()
                .line_height(px(18.))
                .whitespace_normal()
                .child(value),
        )
        .child(icon(if open { "chevron-up" } else { "chevron-down" }, 14.));
        row()
            .on_children_prepainted(move |children, w, _| {
                if let Some(bounds) = children.last()
                    && trigger.bounds.replace(*bounds) != *bounds
                    && open
                {
                    w.refresh();
                }
            })
            .gap(px(8.))
            .flex_none()
            .when(!printer, |r| r.child(self.label(label)))
            .child(button)
    }

    fn error(&self, error: String) -> Div {
        div()
            .flex_none()
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(self.c.danger)
            .debug_selector(|| "print-field-error".into())
            .child(LiveRegion::new("print-field-error", error).assertive())
            .on_children_prepainted({
                let reveal = self.setup.reveal_error.clone();
                let scroll = self.setup.scroll.clone();
                move |bounds, w, _| {
                    if !reveal.replace(false) {
                        return;
                    }
                    if let Some(error) = bounds.first() {
                        let mut offset = scroll.offset();
                        offset.y += scroll.bounds().center().y - error.center().y;
                        scroll.set_offset(offset);
                        w.refresh();
                    }
                }
            })
    }

    fn field(&self, label: &'static str, field: &Entity<InputState>) -> Div {
        let input = ::ui::field(field, self.setup.invalid.as_ref() == Some(field), |input| {
            ::ui::input_height(input.aria_label(label), self.target())
        });
        self.field_row(label, field, input)
    }

    fn number_field(&self, field: plan::Field) -> Div {
        let (label, unit, min, max, fallback) = match field {
            plan::Field::Scale | plan::Field::Tile => (
                if field == plan::Field::Scale {
                    "Custom scale"
                } else {
                    "Tile scale"
                },
                "%",
                *plan::SCALE_RANGE.start(),
                *plan::SCALE_RANGE.end(),
                100.,
            ),
            plan::Field::Overlap => ("Overlap", "mm", 0., f64::MAX, 5.),
            _ => unreachable!("Page and sheet ranges take text"),
        };
        let field = self.setup.fields.input(field);
        let input = ::ui::NumberControl::new(field, label, unit)
            .invalid(self.setup.invalid.as_ref() == Some(field))
            .height(self.target())
            .range(min, max, 1.)
            .fallback(fallback)
            .build();
        self.field_row(label, field, input)
    }

    fn field_row(&self, label: &'static str, field: &Entity<InputState>, input: Div) -> Div {
        let invalid = self.setup.invalid.as_ref() == Some(field);
        col()
            .flex_none()
            .gap(px(5.))
            .child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(self.label(label))
                    .child(input.flex_1().m(px(-::ui::FIELD_GUTTER))),
            )
            .when(invalid, |s| {
                s.child(self.error(self.setup.problem.clone().unwrap_or_default()))
            })
    }
}

impl Setup {
    pub(super) fn autofill_summary(&self) -> Option<String> {
        let docs = self.docs.as_ref()?;
        let records = docs.autofill_records?;
        let record_label = if records == 1 { "record" } else { "records" };
        let mut summary = format!("{records} {record_label}");
        if let Some((_, _, pages)) = docs
            .rendered
            .as_ref()
            .filter(|(key, ..)| *key == (docs.markup, self.printer.is_none()))
        {
            let pages = pages.len();
            let page_label = if pages == 1 { "page" } else { "pages" };
            summary.push_str(&format!(" · {pages} {page_label} in batch"));
        }
        Some(summary)
    }

    pub(super) fn job_summary(&self, cx: &App) -> (String, String) {
        let destination = self.printer().map(printer_name).unwrap_or_else(|| {
            if self.can_save {
                "Save as PDF".into()
            } else {
                "Choose a printer".into()
            }
        });
        if self.discovering.is_some() || self.driver_lookup.is_some() {
            return (destination, "Checking printer settings…".into());
        }
        let paper = self.paper_label();
        let Some(job) = &self.prepared else {
            return (destination, paper);
        };
        let sides = job.sheets().len();
        let Ok(copies) = self.copies(cx) else {
            return (destination, paper);
        };
        if self.printer.is_none() {
            return (
                destination,
                format!(
                    "{paper}  ·  {sides} {}",
                    if sides == 1 { "page" } else { "pages" }
                ),
            );
        }
        let sheets = if self.duplex() == Duplex::Off {
            sides
        } else {
            sides.div_ceil(2)
        } * copies as usize;
        let duplex = match self.duplex() {
            Duplex::Off => "One-sided",
            Duplex::LongEdge => "Two-sided, long edge",
            Duplex::ShortEdge => "Two-sided, short edge",
        };
        let count = if sheets == 1 {
            "1 sheet".into()
        } else {
            format!("{sheets} sheets")
        };
        let copies_label = if copies == 1 {
            "1 copy".into()
        } else {
            format!("{copies} copies")
        };
        let details = if self.is_docs() && copies > 1 {
            let collate = if self.options.collate {
                "Collated"
            } else {
                "Uncollated"
            };
            format!("{paper}  ·  {copies_label}  ·  {collate}  ·  {duplex}")
        } else {
            format!("{paper}  ·  {copies_label}  ·  {duplex}")
        };
        (format!("{destination}  ·  {count}"), details)
    }

    pub(in crate::dialogs) fn summary(
        &self,
        c: Colors,
        narrow: bool,
        inset: bool,
        cx: &Context<Editor>,
    ) -> Div {
        let batch_summary = self.autofill_summary().map(|summary| {
            div()
                .debug_selector(|| "autofill-print-summary".into())
                .text_color(c.muted)
                .child(summary)
        });
        if inset {
            let count = row()
                .flex_1()
                .min_w_0()
                .debug_selector(|| "print-count".into())
                .gap(px(2.))
                .text_size(px(12.))
                .when_some(self.prepared.as_ref(), |row, job| {
                    let sides = job.sheets().len();
                    let current = self.index + 1;
                    let count = if sides < 100 {
                        format!("{current} of {sides}")
                    } else {
                        format!("{current} / {sides}")
                    };
                    row.child(self.expand_button(true, cx))
                        .child(div().min_w_0().child(count))
                });
            if let Some(batch_summary) = batch_summary {
                return col()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .child(count)
                    .child(batch_summary);
            }
            return count;
        }
        let (destination, details) = self.job_summary(cx);
        col()
            .min_w_0()
            .when(narrow, |s| s.w_full().flex_none())
            .when(!narrow, |s| s.flex_1())
            .debug_selector(|| "print-count".into())
            .text_size(px(12.))
            .line_height(px(17.))
            .child(::ui::smooth_scroll(
                col()
                    .id("print-summary")
                    .max_h(px(51.))
                    .overflow_y_scroll()
                    .child(div().font_weight(FontWeight::MEDIUM).child(destination))
                    .children(batch_summary)
                    .child(div().text_color(c.muted).child(details)),
            ))
    }

    pub(in crate::dialogs) fn view(
        &self,
        c: Colors,
        compact: bool,
        layout: PreviewLayout,
        window: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Div {
        let mut content = col()
            .min_h_0()
            .flex_1()
            .mt(px(if compact { 8. } else { 16. }))
            .gap(px(8.));
        if self.expanded {
            return content.child(self.expanded_preview(c, compact, layout, window, cx));
        }
        let controls = Controls {
            setup: self,
            cx,
            c,
            compact,
        };
        if self.submitting {
            return content
                .items_center()
                .justify_center()
                .child(LiveRegion::new(
                    "print-submitting",
                    if self.printer.is_some() {
                        "Sending to printer…"
                    } else {
                        "Saving PDF…"
                    },
                ));
        }
        if compact {
            content = content.child(if self.show_preview {
                self.preview(&controls, layout, window)
            } else {
                controls.settings()
            });
        } else {
            content = content.child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(24.))
                    .child(controls.settings())
                    .child(self.preview(&controls, layout, window)),
            );
        }
        let validation = self.validation(cx);
        let inline = self.invalid.is_some()
            || self.copies(cx).is_err()
            || self.destination_problem().is_some();
        let preview_error = compact && self.show_preview && validation.is_some();
        if let Some(error) = validation
            .filter(|_| !inline || preview_error)
            .or_else(|| self.submission_error.clone())
        {
            content = content.child(
                row()
                    .flex_none()
                    .gap(px(6.))
                    .child(::ui::smooth_scroll(
                        div()
                            .id("print-error")
                            .flex_1()
                            .min_w_0()
                            .max_h(px(60.))
                            .overflow_y_scroll()
                            .text_color(c.danger)
                            .child(LiveRegion::new("print-validation", error).assertive()),
                    ))
                    .when(preview_error, |r| {
                        r.child(
                            ::ui::action_button(
                                "print-fix",
                                "Edit settings",
                                cx.listener(|e, _, w, cx| {
                                    if let Some(s) = e.print_setup() {
                                        s.show_preview = false;
                                        s.reveal_error.set(true);
                                        let field = s.invalid.clone().or_else(|| {
                                            s.copies(cx).is_err().then(|| s.fields.copies.clone())
                                        });
                                        if let Some(field) = field {
                                            field.update(cx, |f, cx| {
                                                f.focus(w, cx);
                                                f.select_all(w, cx);
                                            });
                                        } else {
                                            s.scroll.set_offset(Point::default());
                                            w.focus(&s.trigger("Printer", cx), cx);
                                        }
                                        cx.notify();
                                    }
                                }),
                            )
                            .h(px(44.))
                            .px(px(10.))
                            .outline()
                            .child("Edit"),
                        )
                    }),
            );
        } else if let Some(job) = &self.prepared {
            let crop = self.options.mode == Mode::Size
                && job.sheets().iter().any(|sheet| {
                    sheet.placed.iter().any(|p| {
                        let [left, bottom, right, top] = p.matrix.bbox(p.clip);
                        left < -0.01
                            || bottom < -0.01
                            || right > sheet.size.0 + 0.01
                            || top > sheet.size.1 + 0.01
                    })
                });
            if crop {
                content = content.child(
                    div()
                        .flex_none()
                        .text_color(c.danger)
                        .child("Content will be cropped."),
                );
            }
        }
        content
    }
}
