//! Settings and previews for image and text exports.
use super::plan::{ExportRequest, Format, Pages, image_dpi, image_pages};
use super::*;
use crate::saving::{self, IMAGE_DPI};
use gpui_component::live_region::LiveRegion;
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use skaf_pdf_engine::render::{device_pixels, effective_scale};

mod pages;

#[derive(Clone, Copy)]
struct ExportLayout {
    compact: bool,
    scroll_preview: bool,
    batch: bool,
}

#[derive(Clone)]
pub(super) struct ExportOptions {
    current: usize,
    pages: Pages,
    range: Entity<InputState>,
    format: Format,
    default_name: String,
    jpeg_quality: Entity<InputState>,
    png_transparent: bool,
    tiff_uncompressed: bool,
    resolution: Entity<InputState>,
    thumbnail_start: usize,
    rename: bool,
    file_list: bool,
    scroll: ScrollHandle,
}

#[derive(Clone, Copy)]
enum Choice {
    Format(Format),
    Pages(Pages),
    Resolution(u32),
    TogglePage(usize),
    ThumbnailStep(bool),
    PngBackground(bool),
    TiffCompression(bool),
    Rename,
    FileList,
}

impl ExportOptions {
    pub(super) fn new(
        kind: OutputKind,
        current: usize,
        defaults: &saving::Settings,
        default_name: &str,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let format = match kind {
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
            default_name: default_name.to_owned(),
            jpeg_quality: output_input(defaults.jpeg_quality.clamp(1, 100).to_string(), w, cx),
            png_transparent: defaults.png_transparent,
            tiff_uncompressed: defaults.tiff_uncompressed,
            resolution: output_input(dpi.to_string(), w, cx),
            thumbnail_start: current / pages::THUMBNAILS * pages::THUMBNAILS,
            rename: false,
            file_list: false,
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn plan(&self, pattern: &str, count: usize, cx: &App) -> Result<Plan> {
        let range = self.range.read(cx).value();
        let resolution = self.resolution.read(cx).value();
        ExportRequest {
            current: self.current,
            pages: self.pages,
            range: &range,
            format: self.format_for_output(cx)?,
            dpi: None,
            custom_dpi: &resolution,
        }
        .plan(
            if self.image_count(count, cx) == Some(1) {
                &self.default_name
            } else {
                pattern
            },
            count,
        )
    }

    fn image_count(&self, count: usize, cx: &App) -> Option<usize> {
        if self.format == Format::Text {
            return None;
        }
        match self.pages {
            Pages::Current => Some(1),
            Pages::All => Some(count),
            Pages::Custom => image_pages(&self.range.read(cx).value(), count)
                .ok()
                .map(|pages| pages.len()),
        }
    }

    fn format_for_output(&self, cx: &App) -> Result<Format> {
        Ok(match self.format {
            Format::Image(ImageFormat::Png) if self.png_transparent => {
                Format::Image(ImageFormat::PngTransparent)
            }
            Format::Image(ImageFormat::Tiff) if self.tiff_uncompressed => {
                Format::Image(ImageFormat::TiffUncompressed)
            }
            Format::Image(ImageFormat::Jpeg { .. }) => Format::Image(ImageFormat::Jpeg {
                quality: self
                    .jpeg_quality
                    .read(cx)
                    .value()
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|quality| (1..=100).contains(quality))
                    .context("Enter a JPEG quality between 1 and 100.")?,
            }),
            format => format,
        })
    }

    fn action(&self, count: usize, has_folder: bool) -> SharedString {
        match self.format {
            Format::Image(_) if count > 1 => format!("Export {count} images").into(),
            Format::Image(_) => "Save As".into(),
            Format::Text if has_folder => "Export TXT".into(),
            Format::Text => "Export TXT…".into(),
        }
    }

    fn preview_scrolls(&self, viewport: Size<Pixels>) -> bool {
        viewport.width < px(600.) || viewport.height < px(500.) || self.rename && self.file_list
    }
}

impl Editor {
    pub(crate) fn image_export_summary(&self, form: &OutputForm) -> Option<SharedString> {
        if form.kind != OutputKind::Images {
            return None;
        }
        let doc = self.session.get(form.document?.0)?;
        let count = form.page_count;
        let unit = if count == 1 { "page" } else { "pages" };
        Some(format!("{} · {count} {unit}", doc.name).into())
    }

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
                    export.scroll.scroll_to_item(0);
                    focus = Some(&export.range);
                }
            }
            Choice::Format(format) => export.format = format,
            Choice::Resolution(dpi) => export.resolution.update(cx, |field, cx| {
                field.set_value(dpi.to_string(), w, cx);
            }),
            Choice::TogglePage(page) => {
                let input = export.range.read(cx).value();
                let mut selected = image_pages(&input, form.page_count).unwrap_or_default();
                if let Some(index) = selected.iter().position(|&selected| selected == page) {
                    selected.remove(index);
                } else {
                    selected.push(page);
                }
                let range = document::range_text(selected, |number| number.to_string());
                export
                    .range
                    .update(cx, |field, cx| field.set_value(range, w, cx));
            }
            Choice::ThumbnailStep(forward) => {
                let limit =
                    form.page_count.saturating_sub(1) / pages::THUMBNAILS * pages::THUMBNAILS;
                export.thumbnail_start = if forward {
                    (export.thumbnail_start + pages::THUMBNAILS).min(limit)
                } else {
                    export.thumbnail_start.saturating_sub(pages::THUMBNAILS)
                };
            }
            Choice::PngBackground(transparent) => export.png_transparent = transparent,
            Choice::TiffCompression(uncompressed) => export.tiff_uncompressed = uncompressed,
            Choice::Rename => {
                export.rename = !export.rename;
                if export.rename {
                    if export.preview_scrolls(w.viewport_size()) {
                        export.scroll.scroll_to_bottom();
                    }
                    focus = Some(&form.name);
                }
            }
            Choice::FileList => {
                export.file_list = !export.file_list;
                if export.file_list && export.preview_scrolls(w.viewport_size()) {
                    export.scroll.scroll_to_bottom();
                }
            }
        }
        if !matches!(
            choice,
            Choice::ThumbnailStep(_) | Choice::FileList | Choice::Rename
        ) {
            dialog.error = None;
        }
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
        viewport: Size<Pixels>,
        cx: &Context<Self>,
    ) -> Option<(impl IntoElement + use<>, SharedString, bool)> {
        let export = form.export.as_ref()?;
        let state = form.state.borrow();
        let mut fields = col()
            .id("export-fields")
            .track_scroll(&export.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(12.))
            .mt(px(20.))
            .pb(px(::ui::FIELD_GUTTER))
            .mb(px(-::ui::FIELD_GUTTER))
            .px(px(::ui::FIELD_GUTTER))
            .mx(px(-::ui::FIELD_GUTTER));
        if state.busy {
            return Some((
                col().min_h_0().child(::ui::smooth_scroll_with(
                    fields.child(LiveRegion::new("export-status", "Saving files…")),
                    &export.scroll,
                )),
                "Exporting…".into(),
                false,
            ));
        }
        let (settings, inline_error) = self.export_settings(fields, form, export, compact, cx);
        fields = settings;
        let plan = form.plan(cx, false);
        let enabled = plan.is_ok() && !state.choosing_folder;
        let count = export.image_count(form.page_count, cx).unwrap_or(0);
        let action = export.action(count, state.folder.is_some());
        let layout = ExportLayout {
            compact,
            scroll_preview: export.preview_scrolls(viewport),
            batch: count > 1,
        };
        let preview = self.export_preview(form, export, plan, inline_error, layout, cx);
        if let Some(folder) = &state.folder
            && (form.kind != OutputKind::Images || layout.batch)
        {
            fields = fields.child(self.output_destination(form, Some(folder), cx));
        }
        let (fields, pinned_preview) = if layout.scroll_preview {
            (fields.child(preview), None)
        } else {
            (fields, Some(preview))
        };
        let body = col()
            .min_h_0()
            .child(
                col()
                    .relative()
                    .min_h_0()
                    .child(::ui::smooth_scroll_with(fields, &export.scroll))
                    .child(
                        div().absolute().inset_0().right(px(-12.)).child(
                            Scrollbar::vertical(&export.scroll)
                                .mode(ScrollbarMode::Always)
                                .viewport_from_layout(),
                        ),
                    ),
            )
            .children(pinned_preview);
        Some((body, action, enabled))
    }

    fn export_button(
        id: impl Into<ElementId>,
        label: SharedString,
        choice: Choice,
        cx: &Context<Self>,
    ) -> ::ui::Button {
        ::ui::action_button(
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
    ) -> (Stateful<Div>, bool) {
        let c = self.colors();
        let images = matches!(export.format, Format::Image(_));
        let mut invalid = false;
        let option = |id: &'static str, label: SharedString, choice, selected| {
            Self::export_button(id, label.clone(), choice, cx)
                .flex_1()
                .min_w_0()
                .outline()
                .selected(selected)
                .reveal_on_focus(&export.scroll)
                .when(selected && !compact, |s| s.child(icon("check", 14.)))
                .child(label)
        };
        let setting = |label: &'static str, buttons: Div, extras: Option<Div>| {
            row()
                .flex_none()
                .items_start()
                .gap(px(if compact { 6. } else { 12. }))
                .when(compact, |s| s.flex_col())
                .child(
                    div()
                        .when(!compact, |s| s.w(px(88.)).pt(px(6.)))
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .child(
                    col()
                        .min_w_0()
                        .gap(px(8.))
                        .when(compact, |s| s.w_full())
                        .when(!compact, |s| s.flex_1())
                        .child(
                            buttons
                                .id(label)
                                .role(Role::Group)
                                .aria_label(label)
                                .gap(px(6.)),
                        )
                        .children(extras),
                )
        };
        if form.page_count > 1 {
            let choices = [
                (
                    "export-current",
                    format!("Page {}", export.current + 1),
                    Pages::Current,
                ),
                (
                    "export-all",
                    format!("All {} pages", form.page_count),
                    Pages::All,
                ),
                ("export-range", "Page range".into(), Pages::Custom),
            ];
            let extras = if export.pages != Pages::Custom {
                None
            } else if images {
                let pages = image_pages(&export.range.read(cx).value(), form.page_count);
                invalid = pages.is_err();
                Some(self.export_page_picker(form, export, &pages, compact, cx))
            } else {
                Some(input_field(
                    "Pages or ranges (e.g. 1, 3-5)",
                    &export.range,
                    c,
                ))
            };
            fields = fields.child(setting(
                "Pages",
                row().children(choices.map(|(id, label, pages)| {
                    option(
                        id,
                        label.into(),
                        Choice::Pages(pages),
                        export.pages == pages,
                    )
                })),
                extras,
            ));
        }
        if images {
            let formats = [
                ImageFormat::Png,
                ImageFormat::Jpeg { quality: 90 },
                ImageFormat::Tiff,
            ];
            fields = fields.child(setting(
                "Format",
                row().children(formats.map(|format| {
                    let label = format.label();
                    option(
                        label,
                        label.into(),
                        Choice::Format(Format::Image(format)),
                        matches!(export.format, Format::Image(selected) if selected.label() == label),
                    )
                })),
                None,
            ));
            let error = export.format_for_output(cx).err();
            invalid |= error.is_some();
            let (label, options) = match export.format {
                Format::Image(ImageFormat::Jpeg { .. }) => (
                    "JPEG quality",
                    ::ui::reveal_focused(
                        export_number(
                            "export-quality-error",
                            ::ui::NumberControl::new(&export.jpeg_quality, "JPEG quality", "%")
                                .range(1., 100., 1.)
                                .fallback(f64::from(self.prefs.saving.jpeg_quality)),
                            error,
                            c,
                        ),
                        "export-quality-focus",
                        &export.scroll,
                        export.jpeg_quality.focus_handle(cx),
                    ),
                ),
                Format::Image(ImageFormat::Png) => (
                    "Background",
                    row().children([
                        option(
                            "export-png-white",
                            "White".into(),
                            Choice::PngBackground(false),
                            !export.png_transparent,
                        ),
                        option(
                            "export-png-transparent",
                            "Transparent".into(),
                            Choice::PngBackground(true),
                            export.png_transparent,
                        ),
                    ]),
                ),
                Format::Image(ImageFormat::Tiff) => (
                    "Compression",
                    row().children([
                        option(
                            "export-tiff-lzw",
                            "LZW (lossless)".into(),
                            Choice::TiffCompression(false),
                            !export.tiff_uncompressed,
                        ),
                        option(
                            "export-tiff-uncompressed",
                            "Uncompressed".into(),
                            Choice::TiffCompression(true),
                            export.tiff_uncompressed,
                        ),
                    ]),
                ),
                _ => unreachable!("expected image format"),
            };
            fields = fields.child(setting(label, options, None));

            let dpi = image_dpi(None, &export.resolution.read(cx).value());
            invalid |= dpi.is_err();
            let field = ::ui::NumberControl::new(&export.resolution, "Resolution", "dpi")
                .range(
                    f64::from(*IMAGE_DPI.start()),
                    f64::from(*IMAGE_DPI.end()),
                    1.,
                )
                .fallback(f64::from(self.prefs.saving.dpi))
                .hide_step_buttons()
                .invalid(dpi.is_err())
                .digits_only()
                .build()
                .m(px(-::ui::FIELD_GUTTER));
            let field = ::ui::reveal_focused(
                div().w(px(96.)).flex_none().child(field),
                "export-dpi-focus",
                &export.scroll,
                export.resolution.focus_handle(cx),
            );
            let presets = [("72 dpi", 72), ("144 dpi", 144), ("300 dpi", 300)];
            fields = fields.child(setting(
                "Resolution",
                row().child(field).child(
                    row()
                        .id("export-resolution-presets")
                        .role(Role::Group)
                        .aria_label("Resolution presets")
                        .flex_wrap()
                        .gap(px(4.))
                        .children(presets.map(|(label, value)| {
                            Self::export_button(label, label.into(), Choice::Resolution(value), cx)
                                .reveal_on_focus(&export.scroll)
                                .h(px(28.))
                                .px(px(6.))
                                .text_size(px(12.))
                                .outline()
                                .child(label)
                        })),
                ),
                dpi.as_ref()
                    .err()
                    .map(|error| export_error("export-dpi-error", error, c)),
            ));
        }
        (fields, invalid)
    }

    fn export_preview(
        &self,
        form: &OutputForm,
        export: &ExportOptions,
        plan: Result<Plan>,
        inline_error: bool,
        layout: ExportLayout,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let images = matches!(export.format, Format::Image(_));
        let doc = form.document.and_then(|(id, _)| self.session.get(id));
        let label = if export.rename {
            "Done"
        } else if images {
            "Name files"
        } else {
            "Rename"
        };
        let edit = Self::export_button("export-rename", label.into(), Choice::Rename, cx)
            .px(px(10.))
            .outline()
            .expanded(export.rename)
            .when(layout.scroll_preview, |s| s.reveal_on_focus(&export.scroll))
            .child(label);
        let plan = plan.as_ref();
        let list_open = images && export.file_list && plan.is_ok_and(|plan| plan.files.len() > 1);
        let thumbnail = plan
            .ok()
            .and_then(|plan| match &plan.operation {
                Operation::Images(pages, ..) => pages.first().copied(),
                _ => None,
            })
            .zip(doc)
            .and_then(|(page, doc)| self.export_page_paper(doc, page, px(34.), px(44.)));
        let no_thumbnail = thumbnail.is_none();
        let fallback = if images { "file-image" } else { "file-text" };
        let (title, detail) = match plan {
            Ok(_) if list_open => ("Output files".into(), None),
            Ok(plan) => (plan.files[0].name.clone(), Some(plan.export_detail(0, doc))),
            Err(_) => ("Output preview".into(), None),
        };
        let header = row()
            .gap(px(10.))
            .child(
                row()
                    .w(px(34.))
                    .flex_none()
                    .justify_center()
                    .when_some(thumbnail, |s, paper| s.child(paper))
                    .when(no_thumbnail, |s| {
                        s.child(icon(fallback, 22.).text_color(c.muted))
                    }),
            )
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .text_ellipsis_middle()
                            .child(title),
                    )
                    .children(
                        detail.map(|text| div().text_size(px(12.)).text_color(c.muted).child(text)),
                    ),
            )
            .when(!images || layout.batch, |s| s.child(edit));
        let mut preview = col()
            .flex_none()
            .mt(px(4.))
            .pt(px(12.))
            .gap(px(8.))
            .child(header);
        let invalid_name = plan.is_err() && !inline_error;
        if export.rename && (!images || layout.batch) {
            let label = if images {
                "Filename pattern"
            } else {
                "Filename"
            };
            let input = labeled_input(
                label,
                c,
                ::ui::field(&form.name, invalid_name, |input| input.aria_label(label)),
            );
            preview = if layout.scroll_preview {
                preview.child(::ui::reveal_focused(
                    input,
                    "export-name-focus",
                    &export.scroll,
                    form.name.focus_handle(cx),
                ))
            } else {
                preview.child(input)
            };
            if images {
                preview = preview.child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child("Use {page} for the original page number."),
                );
            }
        }
        if let Err(error) = plan
            && !inline_error
        {
            preview = preview.child(export_error("export-validation", error, c));
        }
        if let Ok(plan) = plan
            && images
            && plan.files.len() > 1
        {
            let label = if list_open {
                "Hide filenames"
            } else {
                "Show filenames"
            };
            let toggle =
                Self::export_button("export-filenames", label.into(), Choice::FileList, cx)
                    .expanded(list_open)
                    .when(layout.scroll_preview, |s| s.reveal_on_focus(&export.scroll))
                    .justify_start()
                    .px(px(8.))
                    .child(icon(
                        if list_open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        14.,
                    ))
                    .child(label);
            preview = preview.child(col().items_start().ml(px(36.)).child(toggle));
            if list_open {
                let files = col()
                    .id("export-preview")
                    .max_h(px(116.))
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .children(plan.files.iter().take(100).enumerate().map(|(i, file)| {
                        row()
                            .flex_none()
                            .gap(px(8.))
                            .when(layout.compact, |s| s.flex_col().items_start().gap_0())
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .when(!layout.compact, |s| s.flex_1())
                                    .child(file.name.clone()),
                            )
                            .child(
                                div()
                                    .text_color(c.muted)
                                    .text_size(px(12.))
                                    .child(plan.export_detail(i, doc)),
                            )
                    }))
                    .when(plan.files.len() > 100, |s| {
                        s.child(format!("{} more files", plan.files.len() - 100))
                    });
                preview = preview.child(::ui::smooth_scroll(files));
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

fn export_number(
    id: &'static str,
    number: ::ui::NumberControl,
    error: Option<anyhow::Error>,
    c: Colors,
) -> Div {
    col()
        .child(
            div().max_w(px(140.)).child(
                number
                    .invalid(error.is_some())
                    .digits_only()
                    .build()
                    .m(px(-::ui::FIELD_GUTTER)),
            ),
        )
        .children(error.as_ref().map(|error| export_error(id, error, c)))
}

fn export_error(id: &'static str, error: &anyhow::Error, c: Colors) -> Div {
    div()
        .text_size(px(13.))
        .text_color(c.danger)
        .child(LiveRegion::new(id, error.to_string()))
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
