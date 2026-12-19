use super::*;

impl Controls<'_> {
    pub(super) fn destination(&self) -> Div {
        let s = self.setup;
        let mut block = col()
            .flex_none()
            .gap(px(if self.compact { 6. } else { 8. }));
        if s.discovering.is_some() {
            return block.child(
                row()
                    .h(self.target())
                    .text_color(self.c.muted)
                    .child("Finding printers…"),
            );
        }
        let names = s
            .printers
            .iter()
            .map(printer_name)
            .chain(s.can_save.then(|| "Save as PDF".into()))
            .collect();
        let selected = s.printer.or_else(|| s.can_save.then_some(s.printers.len()));
        block = block
            .child(self.selector("Printer", names, selected, |i, e, w, cx| {
                if let Some(s) = e.dialog.as_mut().and_then(|d| d.print.as_deref_mut()) {
                    let index = (i < s.printers.len()).then_some(i);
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
            let step = |id, label, symbol, delta: i32| {
                ui::action_button(
                    id,
                    label,
                    self.cx.listener(move |editor, _, w, cx| {
                        if let Some(s) = editor.print_setup() {
                            s.step_copies(delta, w, cx);
                        }
                    }),
                )
                .enabled(
                    copies.as_ref().is_err()
                        || copies
                            .as_ref()
                            .is_ok_and(|n| if delta < 0 { *n > 1 } else { *n < 999 }),
                )
                .size(self.target())
                .child(icon(symbol, 15.))
            };
            block = block.child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .child(self.label("Copies"))
                    .child(ui::NumberControl {
                        label: "Copies",
                        style: ui::NumberStyle::Count(self.target()),
                        field: s.fields.copies.clone(),
                        invalid: copies.is_err(),
                        colors: self.c,
                        decrease: step("copies-less", "Fewer copies", "minus", -1),
                        increase: step("copies-more", "More copies", "plus", 1),
                    }),
            );
            if let Err(err) = copies {
                block = block.child(self.error(err.to_string()));
            }
            for (i, driver) in s.driver.iter().enumerate() {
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
                        if let Some(choice) = s.driver.get_mut(i) {
                            choice.selected = selected;
                        }
                    },
                ));
            }
            if pdf::spool::HAS_PRINTER_PREFERENCES {
                let name = printer.name.clone();
                block = block.child(
                    ui::action_button(
                        "printer-properties",
                        "Printer properties",
                        self.cx.listener(move |e, _, _, cx| {
                            if let Err(err) = pdf::open_printer_preferences(&name)
                                && let Some(s) = e.print_setup()
                            {
                                s.submission_error = Some(err.to_string());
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
