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
        let Some(ws) = &self.combine else {
            return div().id("combine-workspace");
        };
        let c = self.colors();
        let compact = super::compact_sources(width);
        let locked = ws.merging() || ws.overlay().is_some();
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
                        .enabled(!locked && !ws.choosing())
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
                        .enabled(!locked && !ws.choosing()),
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
                                ws.reset_drag();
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
            .child(div().flex_1())
            .child(
                combine_icon(
                    "combine-close",
                    "Close Combine files",
                    "x",
                    cx,
                    |editor, w, cx| {
                        editor.combine_escape(w, cx);
                    },
                )
                .enabled(ws.overlay().is_none()),
            );

        let has_open = self
            .workspace
            .primary
            .session
            .docs()
            .iter()
            .any(|doc| !ws.has_open_doc(doc));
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
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(c.primary).bg(c.footer))
            .on_drop(cx.listener(|editor, paths: &ExternalPaths, w, cx| {
                editor.add_combine_paths(paths.paths().to_vec(), w, cx);
                cx.stop_propagation();
            }))
            .child(if ws.items.is_empty() {
                combine_empty(has_open, locked || ws.choosing(), c, compact, cx).into_any_element()
            } else {
                self.combine_items(ws, width, cx).into_any_element()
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
        } else if ws.merging() && office_queued {
            "Converting Office files and combining pages…".into()
        } else if ws.merging() {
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
            .child(
                row()
                    .flex_none()
                    .items_center()
                    .px(px(if compact { 12. } else { INSET }))
                    .py(px(8.))
                    .gap(px(10.))
                    .border_t_1()
                    .border_color(c.line)
                    .bg(c.footer)
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .child(div().font_weight(FontWeight::MEDIUM).child(
                                if file_count == 0 {
                                    "No files selected".into()
                                } else {
                                    summary
                                },
                            ))
                            .when(!status.is_empty(), |footer| {
                                footer.child(
                                    div()
                                        .when(ws.error.is_none(), |status| status.truncate())
                                        .text_color(if ws.error.is_some() || errors > 0 {
                                            c.danger
                                        } else {
                                            c.muted
                                        })
                                        .child(status),
                                )
                            }),
                    )
                    .child(
                        combine_button(
                            "combine-submit",
                            if ws.merging() {
                                "Combining…"
                            } else {
                                "Combine"
                            },
                            "combine",
                            cx,
                            |editor, w, cx| editor.start_combine(w, cx),
                        )
                        .primary()
                        .enabled(!locked && ws.can_combine()),
                    ),
            )
            .when_some(ws.overlay(), |root, panel| {
                root.child(self.combine_overlay(ws, panel, width, window, cx))
            })
    }
}

fn combine_empty(
    unadded_open_files: bool,
    locked: bool,
    c: Colors,
    compact: bool,
    cx: &Context<Editor>,
) -> impl IntoElement + use<> {
    let formats = row()
        .gap(px(if compact { 5. } else { 8. }))
        .children(
            [
                ("DOCX", 0x17539b, 0x9acafa),
                ("XLSX", 0x14623b, 0x8ad4a6),
                ("PPTX", 0x934510, 0xffbb82),
            ]
            .map(|(label, light, dark)| format_page(label, light, dark, compact, c)),
        )
        .child(icon("arrow-right", if compact { 16. } else { 21. }).text_color(c.muted))
        .child(format_page("PDF", 0xa22d37, 0xff9faa, compact, c));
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
                s.border_color(c.primary).bg(c.tint)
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
    let area = col()
        .id("combine-empty-scroll")
        .size_full()
        .overflow_y_scroll()
        .items_center()
        .p(px(if compact { 8. } else { INSET }))
        .child(::ui::spacer())
        .child(card)
        .child(::ui::spacer());
    ::ui::smooth_scroll(area)
}

fn format_page(label: &'static str, light: u32, dark: u32, compact: bool, c: Colors) -> Div {
    let scale = if compact { 0.82 } else { 1. };
    let scaled = move |value: f32| px(value * scale);
    let ink = rgb(if c.dark { dark } else { light });
    let paper = c.bg.blend(ink.alpha(0.06));
    let edge = paper.blend(ink.alpha(0.35));
    let fold = paper.blend(ink.alpha(0.15));

    div()
        .relative()
        .flex_none()
        .w(scaled(42.))
        .h(scaled(52.))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let at = |x, y| bounds.origin + point(scaled(x), scaled(y));
                    let outline = |mut path: PathBuilder| {
                        path.move_to(at(6., 1.));
                        path.line_to(at(27., 1.));
                        path.line_to(at(41., 15.));
                        path.line_to(at(41., 46.));
                        path.curve_to(at(36., 51.), at(41., 51.));
                        path.line_to(at(6., 51.));
                        path.curve_to(at(1., 46.), at(1., 51.));
                        path.line_to(at(1., 6.));
                        path.curve_to(at(6., 1.), at(1., 1.));
                        path.close();
                        path.build()
                    };
                    if let Ok(path) = outline(PathBuilder::fill()) {
                        window.paint_path(path, paper);
                    }
                    let mut corner = PathBuilder::fill();
                    corner.move_to(at(27., 1.));
                    corner.line_to(at(41., 15.));
                    corner.line_to(at(30., 15.));
                    corner.curve_to(at(27., 12.), at(27., 15.));
                    corner.close();
                    if let Ok(path) = corner.build() {
                        window.paint_path(path, fold);
                    }
                    if let Ok(path) = outline(PathBuilder::stroke(scaled(1.25))) {
                        window.paint_path(path, edge);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .child(
            col()
                .absolute()
                .left(scaled(8.))
                .top(scaled(16.))
                .gap(scaled(4.))
                .children(
                    [13., 22.]
                        .map(|width| div().w(scaled(width)).h(scaled(2.)).rounded_full().bg(edge)),
                ),
        )
        .child(
            row()
                .absolute()
                .left(scaled(5.))
                .right(scaled(5.))
                .bottom(scaled(5.))
                .h(scaled(16.))
                .justify_center()
                .rounded(scaled(3.))
                .bg(fold)
                .text_color(ink)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(if compact { 9. } else { 10.5 }))
                .line_height(scaled(16.))
                .child(label),
        )
}
