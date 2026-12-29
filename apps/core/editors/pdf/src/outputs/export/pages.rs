//! A bounded set of PDF previews for the custom export range.
use super::*;

pub(super) const THUMBNAILS: usize = 6;

impl Editor {
    pub(crate) fn export_thumbnail_pages(&self, id: DocId, cx: &App) -> Vec<usize> {
        let Some(Form::Output(form)) = self.dialog.as_ref().map(|dialog| &dialog.form) else {
            return Vec::new();
        };
        if form.kind != OutputKind::Images
            || form.document.is_none_or(|(source, _)| source != id)
            || form.state.borrow().busy
        {
            return Vec::new();
        }
        let Some(export) = form.export.as_deref() else {
            return Vec::new();
        };
        let mut pages: Vec<_> = match export.pages {
            Pages::Current => vec![export.current],
            Pages::All => vec![0],
            Pages::Custom => export.thumbnail_range(form.page_count).collect(),
        };
        if export.pages == Pages::Custom {
            let input = export.range.read(cx).value();
            let first = input
                .split([',', '-', '–', '—'])
                .next()
                .unwrap_or_default()
                .trim();
            let page = if first.eq_ignore_ascii_case("all") {
                Some(0)
            } else {
                first
                    .parse::<usize>()
                    .ok()
                    .and_then(|number| number.checked_sub(1))
            };
            if let Some(page) = page
                && page < form.page_count
                && !pages.contains(&page)
            {
                pages.push(page);
            }
        }
        pages
    }

    pub(super) fn export_page_paper(
        &self,
        doc: &Document,
        page: usize,
        max_w: Pixels,
        max_h: Pixels,
    ) -> Option<Div> {
        let info = doc.info.pages.get(page)?;
        let aspect = (info.width / info.height.max(1.)).max(0.01);
        let height = max_h.min(max_w / aspect);
        let preview = (self.pdf_active() == Some(doc.id))
            .then(|| {
                self.preview
                    .image(page, false)
                    .or_else(|| self.preview.image(page, true))
            })
            .flatten();
        Some(canvas::thumbnail_paper(size(height * aspect, height), preview).shadow_sm())
    }

    pub(super) fn export_page_picker(
        &self,
        form: &OutputForm,
        export: &ExportOptions,
        range: &Result<Vec<usize>>,
        compact: bool,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let selected: BTreeSet<_> = range
            .as_deref()
            .unwrap_or_default()
            .iter()
            .copied()
            .collect();
        let doc = form
            .document
            .and_then(|(id, _)| self.workspace.primary.session.get(id));
        let visible = export.thumbnail_range(form.page_count);
        let shown: Vec<_> = visible.clone().collect();
        let columns = if compact { 3 } else { THUMBNAILS };
        let error = range.as_ref().err();
        let count = selected.len();
        let field = ::ui::reveal_focused(
            labeled_input(
                "Pages or ranges",
                c,
                ::ui::field(&export.range, error.is_some(), |input| {
                    input.aria_label("Pages or ranges")
                }),
            ),
            "export-range-focus",
            &export.scroll,
            export.range.focus_handle(cx),
        );
        let field_row = row()
            .items_end()
            .gap(px(8.))
            .flex_wrap()
            .child(field.flex_1().max_w(px(240.)))
            .child(
                div()
                    .pb(px(7.))
                    .text_color(c.muted)
                    .text_size(px(12.))
                    .child(LiveRegion::new(
                        "export-selection-count",
                        format!("{count} of {} pages selected", form.page_count),
                    )),
            );
        let sheet = col()
            .id("export-page-picker")
            .role(Role::Group)
            .aria_label("Select pages to export")
            .gap(px(6.))
            .children(shown.chunks(columns).map(|chunk| {
                row().gap(px(6.)).children(chunk.iter().map(|&page| {
                    let selected = selected.contains(&page);
                    let paper =
                        doc.and_then(|doc| self.export_page_paper(doc, page, px(44.), px(54.)));
                    let number = page + 1;
                    Self::export_button(
                        ("export-page", page),
                        format!("Page {number}").into(),
                        Choice::TogglePage(page),
                        cx,
                    )
                    .debug_selector(move || format!("export-page-{number}"))
                    .reveal_on_focus(&export.scroll)
                    .outline()
                    .selected(selected)
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .max_w(px(if compact { 104. } else { 72. }))
                    .h(px(86.))
                    .px(px(4.))
                    .child(row().h(px(54.)).justify_center().children(paper))
                    .child(
                        row()
                            .gap(px(3.))
                            .justify_center()
                            .text_size(px(12.))
                            .child(
                                div()
                                    .w(px(13.))
                                    .when(selected, |s| s.child(icon("check", 13.))),
                            )
                            .child(number.to_string()),
                    )
                }))
            }));
        col()
            .gap(px(5.))
            .child(field_row)
            .children(error.map(|error| export_error("export-range-error", error, c)))
            .child(sheet)
            .when(form.page_count > THUMBNAILS, |s| {
                s.child(
                    row()
                        .justify_between()
                        .gap(px(6.))
                        .child(div().text_color(c.muted).text_size(px(12.)).child(format!(
                            "Showing pages {}–{}",
                            visible.start + 1,
                            visible.end
                        )))
                        .child(
                            row().gap(px(4.)).children(
                                [
                                    (
                                        "export-prev-pages",
                                        "Previous pages",
                                        "chevron-left",
                                        false,
                                        visible.start > 0,
                                    ),
                                    (
                                        "export-next-pages",
                                        "Next pages",
                                        "chevron-right",
                                        true,
                                        visible.end < form.page_count,
                                    ),
                                ]
                                .map(
                                    |(id, label, glyph, forward, enabled)| {
                                        Self::export_button(
                                            id,
                                            label.into(),
                                            Choice::ThumbnailStep(forward),
                                            cx,
                                        )
                                        .reveal_on_focus(&export.scroll)
                                        .outline()
                                        .enabled(enabled)
                                        .size(px(28.))
                                        .tip(label)
                                        .child(icon(glyph, 14.))
                                    },
                                ),
                            ),
                        ),
                )
            })
    }
}

impl ExportOptions {
    fn thumbnail_range(&self, count: usize) -> Range<usize> {
        self.thumbnail_start.min(count)..(self.thumbnail_start + THUMBNAILS).min(count)
    }
}
