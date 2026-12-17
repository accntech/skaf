//! Save As uses the native file picker for PDFs and the page export workflow for images.
use super::*;
use crate::saving::{self, IMAGE_DPI};
use baya_pdf_engine::render::{device_pixels, effective_scale};
use gpui_component::live_region::LiveRegion;

#[derive(Clone, Copy, PartialEq)]
enum Pages {
    Current,
    All,
    Custom,
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Pdf,
    Image(ImageFormat),
    Text,
}

#[derive(Clone)]
pub(super) struct ExportOptions {
    current: usize,
    pages: Pages,
    range: Entity<InputState>,
    format: Format,
    dpi: Option<u32>,
    jpeg_quality: u8,
    custom_dpi: Entity<InputState>,
    rename: bool,
    scroll: ScrollHandle,
}

#[derive(Clone, Copy)]
enum Choice {
    Format(Format),
    Pages(Pages),
    Resolution(Option<u32>),
    Rename,
}

impl ExportOptions {
    pub(super) fn new(
        kind: OutputKind,
        current: usize,
        defaults: &saving::Settings,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let format = match kind {
            OutputKind::SaveAs => Format::Pdf,
            OutputKind::Images => {
                Format::Image(defaults.image_format.format(defaults.jpeg_quality))
            }
            OutputKind::Text => Format::Text,
            _ => unreachable!("expected a page export"),
        };
        let dpi = defaults.dpi.clamp(*IMAGE_DPI.start(), *IMAGE_DPI.end());
        Self {
            current,
            pages: if format == Format::Text {
                Pages::All
            } else {
                Pages::Current
            },
            range: output_input((current + 1).to_string(), w, cx),
            format,
            dpi: [72, 144, 300].contains(&dpi).then_some(dpi),
            jpeg_quality: defaults.jpeg_quality.clamp(1, 100),
            custom_dpi: output_input(dpi.to_string(), w, cx),
            rename: false,
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn saves_pdf(&self) -> bool {
        self.format == Format::Pdf
    }

    pub(super) fn plan(&self, pattern: &str, count: usize, cx: &App) -> Result<Plan> {
        ensure!(!self.saves_pdf(), "Choose a PDF destination with Save As.");
        let mut pages = match self.pages {
            Pages::Current => {
                ensure!(self.current < count, "There is no current page to export.");
                vec![self.current]
            }
            Pages::All => parse_pages("All", count)?,
            Pages::Custom => parse_pages(&self.range.read(cx).value(), count)?,
        };
        let Format::Image(format) = self.format else {
            let detail = match pages.as_slice() {
                [page] => format!("Selectable text from page {}", page + 1),
                _ => format!("Selectable text from {} pages", pages.len()),
            };
            return Ok(Plan {
                operation: Operation::Text(pages),
                files: vec![OutputFile {
                    name: output_name(pattern, "txt")?,
                    detail,
                }],
            });
        };
        let mut seen = BTreeSet::new();
        pages.retain(|page| seen.insert(*page));
        let dpi = self
            .dpi
            .or_else(|| self.custom_dpi.read(cx).value().trim().parse().ok())
            .filter(|dpi| IMAGE_DPI.contains(dpi))
            .context("Enter a resolution between 18 and 1,200 dpi.")?;
        let ext = format.extension();
        // Replace a typed PDF or image extension when changing formats.
        let pattern = pattern.trim();
        let pattern = pattern
            .rsplit_once('.')
            .filter(|(_, suffix)| {
                ["pdf", "png", "jpeg", "jpg", "tiff", "tif"]
                    .iter()
                    .any(|ext| suffix.eq_ignore_ascii_case(ext))
            })
            .map_or(pattern, |(stem, _)| stem);
        ensure!(!matches!(pattern, "" | "." | ".."), "Enter a filename.");
        let number = pages.len() > 1 && !pattern.contains("{page}");
        let files = pages
            .iter()
            .map(|p| {
                let page = (p + 1).to_string();
                let name = if number {
                    format!("{pattern} {page}")
                } else {
                    pattern.replace("{page}", &page)
                };
                Ok(OutputFile {
                    name: output_name(&name, ext)?,
                    detail: String::new(),
                })
            })
            .collect::<Result<_>>()?;
        Ok(Plan {
            operation: Operation::Images(pages, f64::from(dpi), format),
            files,
        })
    }

    fn action(&self) -> &'static str {
        match self.format {
            Format::Pdf => "Save PDF…",
            Format::Image(ImageFormat::Png) => "Export PNG…",
            Format::Image(ImageFormat::Jpeg { .. }) => "Export JPEG…",
            Format::Image(ImageFormat::Tiff) => "Export TIFF…",
            Format::Text => "Export TXT…",
        }
    }
}

impl Editor {
    fn change_export(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let Form::Output(form) = &mut dialog.form else {
            return;
        };
        let Some(export) = &mut form.export else {
            return;
        };
        if form.state.borrow().busy || form.state.borrow().choosing_folder {
            return;
        }
        let mut focus = None;
        match choice {
            Choice::Pages(pages) => {
                export.pages = pages;
                if pages == Pages::Custom {
                    // Plain text has no format row.
                    export
                        .scroll
                        .scroll_to_item(usize::from(export.format != Format::Text) + 1);
                    focus = Some(&export.range);
                }
            }
            Choice::Format(format) => export.format = format,
            Choice::Resolution(dpi) => {
                export.dpi = dpi;
                if dpi.is_none() {
                    let page_rows = usize::from(form.page_count > 1)
                        + usize::from(export.pages == Pages::Custom);
                    export.scroll.scroll_to_item(2 + page_rows);
                    focus = Some(&export.custom_dpi);
                }
            }
            Choice::Rename => {
                export.rename = !export.rename;
                if export.rename {
                    export.scroll.scroll_to_bottom();
                    focus = Some(&form.name);
                }
            }
        }
        dialog.error = None;
        if let Some(field) = focus {
            field.update(cx, |field, cx| {
                field.focus(w, cx);
                field.select_all(w, cx);
            });
        }
        cx.notify();
    }

    pub(crate) fn export_fields(
        &self,
        form: &OutputForm,
        compact: bool,
        cx: &Context<Self>,
    ) -> Option<(Stateful<Div>, &'static str, bool)> {
        let export = form.export.as_ref()?;
        let state = form.state.borrow();
        let mut fields = col()
            .id("export-fields")
            .track_scroll(&export.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(12.))
            .mt(px(20.))
            .pb(px(ui::FIELD_GUTTER))
            .mb(px(-ui::FIELD_GUTTER))
            .px(px(ui::FIELD_GUTTER))
            .mx(px(-ui::FIELD_GUTTER));
        if state.busy {
            return Some((
                fields.child(LiveRegion::new("export-status", "Saving files…")),
                "Exporting…",
                false,
            ));
        }
        fields = self.export_settings(fields, form, export, compact, cx);
        if export.saves_pdf() {
            let Some(doc) = form.document.and_then(|(id, _)| self.session.get(id)) else {
                return Some((
                    fields.child("The source PDF was closed."),
                    export.action(),
                    false,
                ));
            };
            let pages = if form.page_count == 1 {
                "1 page".into()
            } else {
                format!("All {} pages", form.page_count)
            };
            let summary =
                dialogs::document_summary(doc.name.clone().into(), pages.into(), self.colors());
            return Some((
                fields.child(summary),
                export.action(),
                !state.choosing_folder,
            ));
        }
        let plan = form.plan(cx, false);
        let enabled = plan.is_ok() && !state.choosing_folder;
        let preview = self.export_preview(form, export, plan, compact, cx);
        let action = if let Some(folder) = &state.folder {
            fields = fields.child(self.output_destination(form, Some(folder), cx));
            export.action().trim_end_matches('…')
        } else {
            export.action()
        };
        Some((fields.child(preview), action, enabled))
    }

    fn export_button(
        id: &'static str,
        label: SharedString,
        choice: Choice,
        cx: &Context<Self>,
    ) -> ui::Button {
        ui::action_button(
            id,
            label,
            cx.listener(move |this, _, w, cx| this.change_export(choice, w, cx)),
        )
        .h(px(32.))
        .justify_center()
        .gap(px(4.))
        .font_weight(FontWeight::MEDIUM)
    }

    fn export_settings(
        &self,
        mut fields: Stateful<Div>,
        form: &OutputForm,
        export: &ExportOptions,
        compact: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let c = self.colors();
        let option = |id: &'static str, label: SharedString, choice, selected| {
            Self::export_button(id, label.clone(), choice, cx)
                .flex_1()
                .min_w_0()
                .outline()
                .selected(selected)
                .when(selected && !compact, |s| s.child(icon("check", 14.)))
                .child(label)
        };
        let setting = |label: &'static str, buttons: Div| {
            div()
                .flex()
                .flex_none()
                .gap(px(if compact { 6. } else { 12. }))
                .when(compact, |s| s.flex_col())
                .when(!compact, |s| s.items_center())
                .child(
                    div()
                        .w(px(88.))
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .child(
                    buttons
                        .id(label)
                        .role(Role::Group)
                        .aria_label(label)
                        .gap(px(6.))
                        .min_w_0()
                        .when(!compact, |s| s.flex_1()),
                )
        };
        let custom = |label, input: &Entity<InputState>, digits| {
            input_field(label, input, c, digits)
                .flex_none()
                .when(!compact, |s| s.ml(px(100.)))
        };
        if export.format != Format::Text {
            let formats = [
                ImageFormat::Png,
                ImageFormat::Jpeg {
                    quality: export.jpeg_quality,
                },
                ImageFormat::Tiff,
            ];
            fields = fields.child(setting(
                "Format",
                row()
                    .when(form.kind == OutputKind::SaveAs, |s| {
                        s.child(option(
                            "PDF",
                            "PDF".into(),
                            Choice::Format(Format::Pdf),
                            export.saves_pdf(),
                        ))
                    })
                    .children(formats.map(|format| {
                        option(
                            format.label(),
                            format.label().into(),
                            Choice::Format(Format::Image(format)),
                            export.format == Format::Image(format),
                        )
                    })),
            ));
        }
        if export.saves_pdf() {
            return fields;
        }
        if form.page_count > 1 {
            let pages = [
                (
                    "export-current",
                    format!("Current ({})", export.current + 1),
                    Pages::Current,
                ),
                (
                    "export-all",
                    format!("All ({})", form.page_count),
                    Pages::All,
                ),
                ("export-range", "Custom".into(), Pages::Custom),
            ];
            fields = fields.child(setting(
                "Pages",
                row().children(pages.map(|(id, label, pages)| {
                    option(
                        id,
                        label.into(),
                        Choice::Pages(pages),
                        export.pages == pages,
                    )
                })),
            ));
            if export.pages == Pages::Custom {
                fields = fields.child(custom(
                    "Pages or ranges (e.g. 1, 3-5)",
                    &export.range,
                    false,
                ));
            }
        }
        if matches!(export.format, Format::Image(_)) {
            let presets = [
                ("72 dpi", Some(72)),
                ("144 dpi", Some(144)),
                ("300 dpi", Some(300)),
                ("Custom", None),
            ];
            fields = fields.child(setting(
                "Resolution",
                row().children(presets.map(|(label, dpi)| {
                    option(
                        label,
                        label.into(),
                        Choice::Resolution(dpi),
                        export.dpi == dpi,
                    )
                })),
            ));
            if export.dpi.is_none() {
                fields = fields.child(custom(
                    "Custom resolution (18–1,200 dpi)",
                    &export.custom_dpi,
                    true,
                ));
            }
        }
        fields
    }

    fn export_preview(
        &self,
        form: &OutputForm,
        export: &ExportOptions,
        plan: Result<Plan>,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let rename = if export.rename { "Done" } else { "Rename" };
        let edit = Self::export_button("export-rename", rename.into(), Choice::Rename, cx)
            .px(px(10.))
            .outline()
            .child(rename);
        let mut preview = col()
            .flex_none()
            .mt(px(4.))
            .border_t_1()
            .border_color(c.line)
            .pt(px(16.))
            .gap(px(10.));
        let glyph = if matches!(export.format, Format::Image(_)) {
            "file-image"
        } else {
            "file-text"
        };
        let header = row()
            .gap(px(12.))
            .child(icon(glyph, 22.).text_color(c.muted));
        match plan {
            Ok(plan) => {
                let count = plan.files.len();
                let doc = form.document.and_then(|(id, _)| self.session.get(id));
                let detail = |i| plan.export_detail(i, doc);
                let (title, subtitle) = if count == 1 {
                    (plan.files[0].name.clone(), detail(0))
                } else {
                    (format!("{count} images"), "One file per page".into())
                };
                preview = preview.child(
                    header
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .text_ellipsis_middle()
                                        .child(title),
                                )
                                .child(
                                    div().text_color(c.muted).text_size(px(12.)).child(subtitle),
                                ),
                        )
                        .child(edit),
                );
                if count > 1 {
                    preview = preview.child(
                        col()
                            .id("export-preview")
                            .max_h(px(96.))
                            .overflow_y_scroll()
                            .gap(px(4.))
                            .children(plan.files.iter().take(100).enumerate().map(|(i, file)| {
                                row()
                                    .flex_none()
                                    .gap(px(8.))
                                    .when(compact, |s| s.flex_col().items_start().gap_0())
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_ellipsis_middle()
                                            .when(!compact, |s| s.flex_1())
                                            .child(file.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_color(c.muted)
                                            .text_size(px(12.))
                                            .child(detail(i)),
                                    )
                            }))
                            .when(count > 100, |s| {
                                s.child(format!("{} more files", count - 100))
                            }),
                    );
                }
            }
            Err(error) => {
                preview = preview.child(
                    header
                        .child(
                            div()
                                .flex_1()
                                .text_color(c.danger)
                                .child(LiveRegion::new("export-validation", error.to_string())),
                        )
                        .child(edit),
                );
            }
        }
        if export.rename {
            let label = if matches!(export.format, Format::Image(_)) {
                "Filename pattern"
            } else {
                "Filename"
            };
            preview = preview.child(input_field(label, &form.name, c, false));
            if matches!(export.format, Format::Image(_)) {
                preview = preview.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child("Files are numbered automatically. Use {page} to move the number."),
                );
            }
        }
        if form.encrypted {
            preview = preview.child(
                div()
                    .text_color(c.muted)
                    .child("Exported files won’t require the PDF’s password."),
            );
        }
        preview
    }
}

impl Plan {
    fn export_detail(&self, index: usize, doc: Option<&Document>) -> String {
        let Operation::Images(pages, dpi, _) = &self.operation else {
            return self.files[index].detail.clone();
        };
        let page = pages[index];
        let Some(info) = doc.and_then(|doc| doc.info.pages.get(page)) else {
            return format!("Page {} · up to {dpi} dpi", page + 1);
        };
        let requested = (*dpi / 72.) as f32;
        let scale = effective_scale(info.width, info.height, requested);
        let [w, h] = [info.width, info.height].map(|side| device_pixels(side, scale));
        if scale < requested {
            format!("{w} × {h} px · Limited to {:.1} dpi", scale * 72.)
        } else {
            format!("{w} × {h} px · {dpi} dpi")
        }
    }
}

#[cfg(all(test, debug_assertions))]
mod tests;
