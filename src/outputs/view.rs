use super::*;

impl Editor {
    pub(crate) fn output_fields(&self, form: &OutputForm, cx: &Context<Self>) -> Stateful<Div> {
        let colors = self.colors();
        let state = form.state.borrow();
        let mut fields = col()
            .id("output-fields")
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(12.))
            .mt(px(12.));
        let details = match form.kind {
            OutputKind::Split => {
                "Use {name} for the source name and {part}, {first} or {last} for numbers."
            }
            OutputKind::Extract => {
                "Enter pages in the order you want them, such as 3, 1-2. Save to a folder or open the result in a new tab."
            }
            OutputKind::SaveAs | OutputKind::Images | OutputKind::Text => {
                unreachable!("dedicated export controls")
            }
            OutputKind::StaticCopy => {
                "Drawn signatures, comments and form entries become part of the page. The original stays editable."
            }
        };
        fields = fields.child(div().text_color(colors.muted).child(details));
        if form.encrypted && matches!(form.kind, OutputKind::Split | OutputKind::Extract) {
            fields = fields.child(
                div()
                    .text_color(colors.muted)
                    .child("These output files open without the source PDF’s password."),
            );
        }
        if let Some(range) = &form.range {
            fields = fields.child(input_field("Pages or ranges", range, colors, false));
        }
        if let Some(split) = &form.split {
            if split.uses_bookmarks() {
                fields = fields.child(
                    div()
                        .text_color(colors.muted)
                        .child("Use {bookmark} to name files after bookmarks."),
                );
            }
            fields = fields.children(split.source_list(colors));
        }
        fields = fields.child(input_field(form.name_label(), &form.name, colors, false));
        fields = fields.child(self.output_destination(form, state.folder.as_deref(), cx));
        if form.kind == OutputKind::Split {
            fields = fields.child(
                div()
                    .text_color(colors.muted)
                    .child("Existing files are protected from overwrite."),
            );
        }
        if state.busy {
            fields = fields.child(div().text_color(colors.muted).child("Preparing output…"));
        }
        match form.plan(cx, false) {
            Ok(plan) => {
                let count = plan.files.len();
                let summarize = if count == 0 {
                    "File ranges will be calculated from the size limit when splitting.".into()
                } else if form
                    .split
                    .as_ref()
                    .is_some_and(|split| !split.sources.is_empty())
                {
                    format!("{count} files from the open PDF")
                } else if count == 1 {
                    "1 output file".into()
                } else {
                    format!("{count} output files")
                };
                fields = fields.child(
                    col()
                        .id("output-file-preview")
                        .gap(px(3.))
                        .max_h(px(138.))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(summarize),
                        )
                        .children(plan.files.into_iter().take(100).map(|file| {
                            row()
                                .flex_none()
                                .gap(px(12.))
                                .child(div().flex_1().min_w_0().truncate().child(file.name))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(colors.muted)
                                        .child(file.detail),
                                )
                        }))
                        .when(count > 100, |s| {
                            s.child(
                                div()
                                    .text_color(colors.muted)
                                    .child(format!("{} more files", count - 100)),
                            )
                        }),
                );
            }
            Err(error) => {
                if self.dialog.as_ref().is_none_or(|d| d.error.is_none()) {
                    fields = fields.child(div().text_color(colors.muted).child(error.to_string()));
                }
            }
        }
        if form.kind == OutputKind::Extract {
            let extract = form.clone();
            fields = fields.child(output_button(
                "output-as-extracted-tab",
                "Open in new tab",
                "external-link",
                colors,
                cx,
                move |this, w, cx| {
                    if let Err(error) = this.start_output(&extract, true, w, cx) {
                        this.error(error, w, cx);
                    }
                },
            ));
        }
        fields
    }

    pub(super) fn output_destination(
        &self,
        form: &OutputForm,
        folder: Option<&Path>,
        cx: &Context<Self>,
    ) -> Div {
        let colors = self.colors();
        let choosing = form.clone();
        let label = if folder.is_some() {
            "Change folder…"
        } else {
            "Choose folder…"
        };
        let location = folder.map_or_else(
            || "Choose where to save the files.".into(),
            |path| path.to_string_lossy().into_owned(),
        );
        row()
            .w_full()
            .gap(px(8.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Destination folder"),
                    )
                    .child(div().text_color(colors.muted).truncate().child(location)),
            )
            .child(output_button(
                "choose-output-folder",
                label,
                "folder-open",
                colors,
                cx,
                move |this, w, cx| {
                    this.choose_output_folder(choosing.clone(), false, w, cx);
                },
            ))
    }
}
