use super::*;

impl Editor {
    pub(crate) fn output_fields(
        &self,
        form: &OutputForm,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = self.colors();
        let state = form.state.borrow();
        let mut fields = col()
            .id("output-fields")
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(12.))
            .mt(px(8.));
        if form.kind == OutputKind::StaticCopy {
            fields = fields.child(output_note(
                "Drawn signatures, comments and form entries become part of the page. The original stays editable.",
                colors,
            ));
        }
        if let Some(range) = &form.range {
            let range = col()
                .gap(px(4.))
                .child(output_input("Pages or ranges", range, colors))
                .child(output_note(
                    "Enter pages in output order, such as 3, 1-2.",
                    colors,
                ));
            fields = fields.child(output_section("Selection", range, colors));
        }
        let mut naming =
            col()
                .gap(px(4.))
                .child(output_input(form.name_label(), &form.name, colors));
        if let Some(split) = &form.split {
            let tokens = if split.uses_bookmarks() {
                "Use {name} for the source name, {bookmark} for the bookmark or {part}, {first} and {last} for numbers."
            } else {
                "Use {name} for the source name or {part}, {first} and {last} for numbers."
            };
            naming = naming.child(output_note(tokens, colors));
            if let Some(sources) = split.source_list(colors) {
                fields = fields.child(output_section("PDFs to split", sources, colors));
            }
        }
        fields = fields.child(output_section("File naming", naming, colors));
        let destination = col()
            .gap(px(6.))
            .child(self.destination_controls(form, state.folder.as_deref(), cx))
            .when(form.kind == OutputKind::Split, |s| {
                s.child(output_note(
                    "Existing files are protected from overwrite.",
                    colors,
                ))
            })
            .when(
                form.encrypted && matches!(form.kind, OutputKind::Split | OutputKind::Extract),
                |s| {
                    s.child(output_note(
                        "These output files open without the source PDF’s password.",
                        colors,
                    ))
                },
            );
        fields = fields.child(output_section("Destination folder", destination, colors));
        if state.busy {
            fields = fields.child(output_note("Preparing output…", colors));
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
                let files = col()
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
                    });
                fields = fields.child(output_section(
                    "Preview",
                    col().child(skaf_ui::smooth_scroll(files)),
                    colors,
                ));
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
        skaf_ui::smooth_scroll(fields)
    }

    pub(super) fn output_destination(
        &self,
        form: &OutputForm,
        folder: Option<&Path>,
        cx: &Context<Self>,
    ) -> Div {
        output_section(
            "Destination folder",
            self.destination_controls(form, folder, cx),
            self.colors(),
        )
    }

    fn destination_controls(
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
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(colors.muted)
                    .child(location),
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

fn output_note(text: &'static str, colors: Colors) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(colors.muted)
        .child(text)
}

fn output_section(title: &'static str, body: Div, colors: Colors) -> Div {
    col()
        .flex_none()
        .gap(px(6.))
        .border_t_1()
        .border_color(colors.line)
        .pt(px(8.))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(13.))
                .child(title),
        )
        .child(body)
}

fn output_input(label: &'static str, state: &Entity<InputState>, colors: Colors) -> Div {
    labeled_input(
        label,
        colors,
        ui::field(state, false, |input| {
            ui::input_height(input.aria_label(label), px(32.))
        }),
    )
}
