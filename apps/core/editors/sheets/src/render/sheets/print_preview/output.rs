use std::{cell::Cell, io::Write, rc::Rc};

use anyhow::{Result, anyhow};
use gpui::{Context, Window, prelude::*, px};
use gpui_component::WindowExt as _;
use ui::{action_button, col};

use super::{OfficeView, Preview};

pub(super) fn choose_pdf(
    office: &mut OfficeView,
    preview: Preview,
    w: &mut Window,
    cx: &mut Context<OfficeView>,
) {
    let path = office.tab_path().map(ToOwned::to_owned);
    let suggested = path
        .as_ref()
        .and_then(|path| path.file_stem())
        .and_then(|s| s.to_str())
        .map_or_else(|| "Worksheet.pdf".to_owned(), |stem| format!("{stem}.pdf"));
    let directory = path
        .as_deref()
        .and_then(|path| path.parent())
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    let answer = desktop_shell::file_picker::save(w, cx, &directory, &suggested);
    cx.spawn_in(w, async move |editor, cx| {
        let mut destination = match answer.await {
            Ok(Some(path)) => path,
            Ok(None) => return,
            Err(error) => {
                let _ = cx
                    .update(|_, cx| editor.update(cx, |view, cx| view.set_sheet_error(error, cx)));
                return;
            }
        };
        if destination
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("pdf"))
        {
            destination.set_extension("pdf");
        }
        let existed = destination.exists();
        if existed {
            let Ok(confirm) =
                cx.update(|w, cx| desktop_shell::file_picker::confirm_replace(w, cx, &destination))
            else {
                return;
            };
            if !confirm.await {
                return;
            }
        }
        let _ = cx.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.run(
                    w,
                    cx,
                    move || {
                        let bytes = preview.pdf_bytes()?;
                        save_pdf(&destination, &bytes, existed)?;
                        Ok(())
                    },
                    |view, (), w, cx| {
                        w.close_dialog(cx);
                        view.status = Some((false, "Worksheet PDF saved.".into()));
                        cx.notify();
                    },
                );
            })
        });
    })
    .detach();
}

fn save_pdf(destination: &std::path::Path, bytes: &[u8], replace: bool) -> Result<()> {
    let directory = destination
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .ok_or_else(|| anyhow!("Choose a folder for the worksheet PDF."))?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(destination)?;
    } else {
        file.persist_noclobber(destination)?;
    }
    Ok(())
}

pub(super) fn choose_printer(
    office: &mut OfficeView,
    preview: Preview,
    w: &mut Window,
    cx: &mut Context<OfficeView>,
) {
    office.run(
        w,
        cx,
        move || Ok(print::spool::printer_queues()),
        move |_, printers, w, cx| {
            let selected = Rc::new(Cell::new(
                printers
                    .iter()
                    .position(|printer| printer.default)
                    .unwrap_or(0),
            ));
            let editor = cx.weak_entity();
            w.open_dialog(cx, move |dialog, _, app| {
                let colors = ui::palette(app);
                let body = if printers.is_empty() {
                    col().child("There are no available printers.")
                } else {
                    col()
                        .gap_1()
                        .children(printers.iter().enumerate().map(|(index, printer)| {
                            let selected = selected.clone();
                            let label = if printer.description.is_empty() {
                                printer.name.clone()
                            } else {
                                printer.description.clone()
                            };
                            let is_selected = index == selected.get();
                            action_button(
                                ("sheets-output-printer", index),
                                label.clone(),
                                move |_, w, _| {
                                    selected.set(index);
                                    w.refresh();
                                },
                            )
                            .selected(is_selected)
                            .labeled("printer", label)
                        }))
                };
                let submit = action_button("sheets-output-print", "Print", {
                    let preview = preview.clone();
                    let selected = selected.clone();
                    let printers = printers.clone();
                    let editor = editor.clone();
                    move |_, w, cx| {
                        let Some(printer) = printers.get(selected.get()) else {
                            return;
                        };
                        let queue = printer.name.clone();
                        let preview = preview.clone();
                        let _ = editor.update(cx, |view, cx| {
                            w.close_dialog(cx);
                            view.run(
                                w,
                                cx,
                                move || {
                                    let bytes = preview.pdf_bytes()?;
                                    let portrait = (
                                        preview.paper.0.min(preview.paper.1) * 72.,
                                        preview.paper.0.max(preview.paper.1) * 72.,
                                    );
                                    let mut job = print::spool::Job {
                                        title: "Worksheet".into(),
                                        printer: Some(queue),
                                        options: vec![print::paper_media_option(None, portrait)],
                                        ..Default::default()
                                    };
                                    print::add_cups_orientation(
                                        &mut job.options,
                                        &[print::Sheet {
                                            size: (preview.paper.0 * 72., preview.paper.1 * 72.),
                                            ..Default::default()
                                        }],
                                    );
                                    print::spool::submit(&bytes, &job)?;
                                    Ok(())
                                },
                                |view, (), w, cx| {
                                    w.close_dialog(cx);
                                    view.status =
                                        Some((false, "Worksheet sent to the printer.".into()));
                                    cx.notify();
                                },
                            );
                        });
                    }
                })
                .enabled(!printers.is_empty())
                .primary()
                .labeled("printer", "Print");
                ui::dialog::form(
                    dialog,
                    "sheets-printer-picker",
                    "Choose Printer",
                    body,
                    submit,
                    colors,
                )
                .width(px(360.))
            });
        },
    );
}
