use super::*;

impl Editor {
    pub(crate) fn combine_view(
        &mut self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if !cx.has_active_drag()
            && let Some(ws) = &mut self.combine
        {
            ws.clear_drag();
        }
        let ws = self.combine.as_ref().expect("active combine workspace");
        let c = self.colors();
        let compact = ui::compact_workspace(width);
        let locked = ws.merging || ws.overlay.is_some();
        let toolbar = row()
            .flex_none()
            .when(!compact, |s| s.h(px(53.)).px(px(INSET)).gap(px(8.)))
            .when(compact, |s| s.flex_wrap().px(px(8.)).py(px(4.)).gap(px(4.)))
            .bg(c.bg)
            .border_b_1()
            .border_color(c.line)
            .when(!compact, |s| {
                s.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(15.))
                        .mr(px(10.))
                        .child("Combine files"),
                )
            })
            .child(
                row()
                    .gap(px(2.))
                    .child(
                        combine_button(
                            "combine-add",
                            "Add files",
                            "file-plus",
                            cx,
                            |editor, w, cx| {
                                editor.choose_combine_paths(false, w, cx);
                            },
                        )
                        .enabled(!locked && !ws.choosing)
                        .outline(),
                    )
                    .child(
                        combine_icon(
                            "combine-sources",
                            "More ways to add files",
                            "chevron-down",
                            cx,
                            |editor, w, cx| {
                                editor.show_combine_overlay(Overlay::Sources, w, cx);
                            },
                        )
                        .enabled(!locked && !ws.choosing),
                    ),
            )
            .when(!compact, |s| {
                s.child(div().w(px(1.)).h(px(22.)).mx(px(2.)).bg(c.line))
            })
            .child(
                combine_icon(
                    "combine-remove",
                    "Remove selected item",
                    "trash",
                    cx,
                    |editor, _, cx| {
                        if let Some(ws) = editor.combine.as_mut()
                            && let Some(selected) = ws.selected
                        {
                            ws.remove(selected, cx);
                        }
                    },
                )
                .enabled(!locked && ws.selected.is_some()),
            )
            .child(
                row().gap(px(2.)).children(
                    [
                        (
                            ViewMode::Grid,
                            "combine-grid",
                            "Thumbnail view",
                            "layout-grid",
                        ),
                        (ViewMode::List, "combine-list", "List view", "list"),
                    ]
                    .map(|(mode, id, label, glyph)| {
                        combine_icon(id, label, glyph, cx, move |editor, _, _| {
                            if let Some(ws) = editor.combine.as_mut() {
                                ws.mode = mode;
                                ws.scroll = UniformListScrollHandle::new();
                                ws.clear_drag();
                                ws.reorder = None;
                            }
                        })
                        .enabled(!locked)
                        .selected(ws.mode == mode)
                    }),
                ),
            )
            .child(
                combine_icon(
                    "combine-options",
                    "Combine options",
                    "settings-2",
                    cx,
                    |editor, w, cx| {
                        editor.show_combine_overlay(Overlay::Options, w, cx);
                    },
                )
                .enabled(!locked),
            )
            .when(!compact, |s| s.child(div().flex_1()))
            .child(
                combine_button("combine-close", "Close", "x", cx, |editor, w, cx| {
                    editor.combine_escape(w, cx);
                })
                .enabled(ws.overlay.is_none()),
            )
            .child(
                combine_button(
                    "combine-submit",
                    if ws.merging {
                        "Combining…"
                    } else {
                        "Combine"
                    },
                    "combine",
                    cx,
                    |editor, w, cx| {
                        editor.start_combine(w, cx);
                    },
                )
                .primary()
                .enabled(!locked && ws.can_combine()),
            );

        let has_open = self.session.docs().iter().any(|doc| !ws.has_open_doc(doc));
        let body = col()
            .id(DROP_AREA)
            .group(DROP_AREA)
            .flex_1()
            .min_h_0()
            .relative()
            .bg(c.canvas)
            .border_1()
            .border_color(transparent_black())
            .can_drop(move |data, _, _| !locked && data.is::<ExternalPaths>())
            .drag_over::<ExternalPaths>(move |s, _, _, _| {
                s.border_color(rgb(0xea580c)).bg(c.footer)
            })
            .on_drop(cx.listener(|editor, paths: &ExternalPaths, w, cx| {
                editor.add_combine_paths(paths.paths().to_vec(), w, cx);
                cx.stop_propagation();
            }))
            .child(if ws.items.is_empty() {
                combine_empty(
                    has_open,
                    locked || ws.choosing,
                    self.prefs.dark,
                    compact,
                    cx,
                )
                .into_any_element()
            } else {
                self.combine_items(width, cx).into_any_element()
            });

        let pages: usize = ws
            .items
            .iter()
            .map(|item| item.pages.included().len())
            .sum();
        let file_count = ws.sources.len();
        let pending = ws
            .sources
            .values()
            .filter(|source| matches!(source.status, SourceStatus::Loading))
            .count();
        let errors = ws
            .sources
            .values()
            .filter(|source| matches!(source.status, SourceStatus::Failed(_)))
            .count();
        let office_queued = ws
            .sources
            .values()
            .any(|source| matches!(source.status, SourceStatus::QueuedOffice(_)));
        let files = if file_count == 1 { "file" } else { "files" };
        let summary = if office_queued {
            format!("{file_count} {files}")
        } else {
            format!(
                "{file_count} {files}  ·  {pages} {}",
                if pages == 1 { "page" } else { "pages" }
            )
        };
        let status = if let Some(error) = &ws.error {
            error.clone()
        } else if ws.merging && office_queued {
            "Converting Office files and combining pages…".into()
        } else if ws.merging {
            "Creating the combined PDF…".into()
        } else if pending > 0 {
            format!(
                "Preparing {pending} {}",
                if pending == 1 { "file…" } else { "files…" }
            )
        } else if errors > 0 {
            let label = if errors == 1 { "file" } else { "files" };
            if ws.options.skip_unavailable {
                format!("{errors} unavailable {label} will be skipped")
            } else {
                format!("Remove {errors} unavailable {label} to combine")
            }
        } else {
            String::new()
        };

        col()
            .id("combine-workspace")
            .track_focus(&ws.focus)
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .bg(c.bg)
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|editor, _, _, cx| {
                    if let Some(ws) = editor.combine.as_mut()
                        && ws.clear_drag()
                    {
                        cx.notify();
                    }
                }),
            )
            .child(toolbar)
            .child(body)
            .when(file_count > 0 || !status.is_empty(), |root| {
                root.child(
                    row()
                        .flex_none()
                        .min_h(px(37.))
                        .py(px(9.))
                        .px(px(INSET))
                        .gap(px(14.))
                        .border_t_1()
                        .border_color(c.line)
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(div().flex_none().child(summary))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(ws.error.is_none(), |status| status.truncate())
                                .text_color(if ws.error.is_some() || errors > 0 {
                                    c.danger
                                } else {
                                    c.muted
                                })
                                .child(status),
                        ),
                )
            })
            .when_some(ws.overlay, |root, panel| {
                root.child(self.combine_overlay(panel, width, c, window, cx))
            })
    }
}

fn combine_empty(
    unadded_open_files: bool,
    locked: bool,
    dark: bool,
    compact: bool,
    cx: &Context<Editor>,
) -> Stateful<Div> {
    let c = Colors::new(dark);
    let formats = row()
        .gap(px(if compact { 5. } else { 8. }))
        .children(
            [
                FileLogo::Word("DOCX".into()),
                FileLogo::Excel("XLSX".into()),
                FileLogo::PowerPoint("PPTX".into()),
            ]
            .map(|logo| logo.view(compact, dark)),
        )
        .child(icon("arrow-right", if compact { 16. } else { 21. }).text_color(c.muted))
        .child(file_extension_icon("PDF", 0xc43232, compact, dark));
    let actions = row()
        .w_full()
        .flex_wrap()
        .justify_center()
        .gap(px(8.))
        .child(
            combine_button(
                "combine-empty-add",
                "Add files",
                "plus",
                cx,
                |editor, w, cx| editor.choose_combine_paths(false, w, cx),
            )
            .primary()
            .enabled(!locked),
        )
        .child(
            combine_button(
                "combine-empty-open",
                "Add open files",
                "files",
                cx,
                |editor, w, cx| editor.show_combine_overlay(Overlay::OpenFiles, w, cx),
            )
            .outline()
            .enabled(!locked && unadded_open_files),
        );
    let card = col()
        // The card needs a hitbox for GPUI to apply the parent’s drag-over style.
        .group("combine-drop-card")
        .debug_selector(|| "combine-drop-card".to_string())
        .w_full()
        .max_w(px(556.))
        .flex_none()
        .items_center()
        .gap(px(if compact { 10. } else { 22. }))
        .px(px(if compact { 12. } else { 28. }))
        .py(px(if compact { 12. } else { 44. }))
        .rounded(px(16.))
        .border_1()
        .border_dashed()
        .border_color(c.ring)
        .bg(c.bg)
        .when(!locked, |card| {
            card.group_drag_over::<ExternalPaths>(DROP_AREA, |s| {
                s.border_color(rgb(0xea580c))
                    .bg(rgb(if dark { 0x301f16 } else { 0xfff7ed }))
            })
        })
        .child(formats)
        .child(
            col()
                .w_full()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(if compact { 17. } else { 21. }))
                        .line_height(px(if compact { 22. } else { 28. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Drop files here"),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_color(c.muted)
                        .line_height(px(18.))
                        .child("Combine PDFs, images, text, and Office files into one PDF."),
                ),
        )
        .child(actions);
    col()
        .id("combine-empty-scroll")
        .size_full()
        .overflow_y_scroll()
        .items_center()
        .p(px(if compact { 8. } else { INSET }))
        .child(ui::spacer())
        .child(card)
        .child(ui::spacer())
}
