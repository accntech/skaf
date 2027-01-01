use super::*;

impl Controls<'_> {
    pub(super) fn destination(&self) -> Div {
        let s = self.setup;
        let mut block = col()
            .flex_none()
            .gap(px(if self.compact { 6. } else { 8. }));
        if s.discovering_printers() {
            return block.child(
                row()
                    .h(self.target())
                    .text_color(self.c.muted)
                    .child("Finding printers…"),
            );
        }
        let names = s
            .printers()
            .iter()
            .map(printer_name)
            .chain(s.can_save.then(|| "Save as PDF".into()))
            .collect();
        let selected = s.printer.or_else(|| s.can_save.then_some(s.printers().len()));
        block = block
            .child(self.selector("Printer", names, selected, |i, e, w, cx| {
                if let Some(s) = e.dialog.as_mut().and_then(|d| d.body.print_mut()) {
                    let index = (i < s.printers().len()).then_some(i);
                    if s.printer != index {
                        s.load_printer(index, &e.prefs.printing, w, cx);
                        e.refresh_print(w, cx);
                    }
                }
            }))
            .when_some(s.destination_problem(), |b, msg| {
                b.child(self.error(msg.into()))
            });
        if let Some(printer) = s.printer() {
            let copies = s.copies(self.cx);
            block = block.child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(self.label("Copies"))
                    .child(
                        ::ui::NumberControl::new(&s.fields.copies, "Copies", "")
                            .invalid(copies.is_err())
                            .height(self.target())
                            .digits_only()
                            .selectors("copies-more", "copies-less")
                            .button_labels("More copies", "Fewer copies")
                            .step_enabled(
                                !copies.as_ref().is_ok_and(|n| *n == 999),
                                !copies.as_ref().is_ok_and(|n| *n == 1),
                            )
                            .on_step(self.cx.listener(move |editor, direction: &f64, w, cx| {
                                if let Some(s) = editor.print_setup() {
                                    s.step_copies(if *direction > 0. { 1 } else { -1 }, w, cx);
                                }
                            }))
                            .build()
                            .flex_1()
                            .m(px(-::ui::FIELD_GUTTER)),
                    ),
            );
            if let Err(err) = copies {
                block = block.child(self.error(err.to_string()));
            } else if s.is_docs() && copies.as_ref().is_ok_and(|&n| n > 1) {
                block = block.child(self.picker_no_refresh(
                    "Collate",
                    &[
                        ("Collated (1, 2, 3)", true),
                        ("Uncollated (1, 1, 1)", false),
                    ],
                    s.options.collate,
                    |s, v| s.options.collate = v,
                ));
            }
            for (i, driver) in s.driver_choices().iter().enumerate() {
                let choices = std::iter::once(("Printer default", (i, None)))
                    .chain(
                        driver
                            .option
                            .choices
                            .iter()
                            .enumerate()
                            .map(|(j, (_, label))| (label.as_str(), (i, Some(j)))),
                    )
                    .collect::<Vec<_>>();
                block = block.child(self.picker(
                    driver.label,
                    &choices,
                    (i, driver.selected),
                    |s, (i, selected)| {
                        if let Some(choice) = s.driver_choice_mut(i) {
                            choice.selected = selected;
                        }
                    },
                ));
            }
            if pdf::spool::HAS_PRINTER_PREFERENCES {
                let name = printer.name.clone();
                block = block.child(
                    ::ui::action_button(
                        "printer-properties",
                        "Printer properties",
                        self.cx.listener(move |e, _, _, cx| {
                            if let Err(err) = pdf::open_printer_preferences(&name)
                                && let Some(s) = e.print_setup()
                            {
                                s.set_submission_error(Some(err.to_string()));
                                cx.notify();
                            }
                        }),
                    )
                    .outline()
                    .h(self.target())
                    .child("Printer properties"),
                );
            }
            if printer.two_sided != Some(false) && s.options.mode != Mode::Booklet {
                block = block.child(self.picker(
                    "Sides",
                    &[
                        ("One-sided", Duplex::Off),
                        ("Flip on long edge", Duplex::LongEdge),
                        ("Flip on short edge", Duplex::ShortEdge),
                    ],
                    s.options.duplex,
                    |s, v| s.options.duplex = v,
                ));
            }
        }
        block
    }
}
