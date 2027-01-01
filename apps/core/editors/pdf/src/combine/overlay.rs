//! Combine overlay presentation. Workspace owns focus, selection and preview lifetime.
use super::{Overlay, PreviewKey, Source, SourceStatus, Workspace, combine_button, combine_icon};
use crate::{Colors, Editor, col, icon, motion, row};
use ::ui::dialog;
use gpui::{prelude::*, *};
use gpui_component::FocusTrapElement as _;

impl Editor {
    pub(super) fn combine_overlay(
        &self,
        ws: &Workspace,
        overlay: Overlay,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use ::ui::surface::SurfaceExt as _;

        let close = |editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>| {
            editor.dismiss_combine_overlay(w, cx);
        };
        let c = self.colors();
        let max_width = width - 24.;
        let content = match overlay {
            Overlay::Sources => div()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .max_h_full()
                .squircle_frame(px(12.), c.bg, c.line)
                .shadow_lg()
                .overflow_hidden()
                .child(self.combine_sources_menu(ws, cx))
                .into_any_element(),
            Overlay::Options => self.combine_options_content(ws, max_width, c, window, cx),
            Overlay::OpenFiles => self.combine_open_files_content(ws, max_width, c, cx),
            Overlay::Preview(key) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(self.combine_preview_content(ws, key, c, cx))
                .into_any_element(),
        };
        let source_menu = overlay == Overlay::Sources;
        let progress = if source_menu {
            1.
        } else {
            motion::overlay("combine-dialog", true, window, cx).progress
        };
        div()
            .id("combine-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .opacity(progress)
            .when(!source_menu, |s| s.child(::ui::dialog_backdrop(c)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, _, w, cx| close(editor, w, cx)),
            )
            .child(
                div()
                    .id("combine-overlay-card")
                    .when(!source_menu, |card| {
                        card.relative().top(px((1. - progress) * 12.))
                    })
                    .max_h(relative(0.95))
                    .when(source_menu && !super::compact_sources(width), |card| {
                        card.absolute().left(px(144.)).top(px(48.))
                    })
                    .when(source_menu && super::compact_sources(width), |card| {
                        card.absolute().top(px(44.))
                    })
                    .when(matches!(overlay, Overlay::Preview(_)), |card| {
                        card.size_full().flex().items_center().justify_center()
                    })
                    .child(content)
                    .focus_trap("combine-options-focus", &ws.overlay_focus),
            )
    }

    fn combine_sources_menu(&self, ws: &Workspace, cx: &Context<Self>) -> AnyElement {
        col()
            .w(px(280.))
            .gap(px(4.))
            .p(px(12.))
            .child(
                combine_button(
                    "combine-menu-file",
                    "Add files…",
                    "file-plus",
                    cx,
                    |editor, w, cx| editor.choose_combine_paths(false, w, cx),
                )
                .justify_start(),
            )
            .child(
                combine_button(
                    "combine-menu-folder",
                    "Add folders…",
                    "folder-open",
                    cx,
                    |editor, w, cx| editor.choose_combine_paths(true, w, cx),
                )
                .justify_start(),
            )
            .child(
                combine_button(
                    "combine-menu-open",
                    "Add open files…",
                    "files",
                    cx,
                    |editor, w, cx| editor.show_combine_overlay(Overlay::OpenFiles, w, cx),
                )
                .justify_start()
                .enabled(
                    self.workspace
                        .primary
                        .session
                        .docs()
                        .iter()
                        .any(|doc| !ws.has_open_doc(doc)),
                ),
            )
            .into_any_element()
    }

    fn combine_options_content(
        &self,
        ws: &Workspace,
        max_width: f32,
        c: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let close = |editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>| {
            editor.dismiss_combine_overlay(w, cx);
        };
        let output = option_row(
            "combine-reduce",
            "Reduce file size",
            "Compress the new PDF after combining.",
            ws.options.reduce_size,
            c,
            cx,
            Workspace::toggle_reduce_size,
        );
        let source_files = option_row(
            "combine-skip",
            "Skip unavailable files",
            "Combine the remaining files if an input can’t be opened.",
            ws.options.skip_unavailable,
            c,
            cx,
            Workspace::toggle_skip_unavailable,
        );
        let mut group = |id: &'static str, title: &'static str, body: Div| {
            // Combine can open from Home without an active PDF tab.
            let state = window.use_keyed_state((id, ws.id as usize), cx, |_, _| true);
            let expanded = *state.read(cx);
            let header = ::ui::action_button(
                id,
                title,
                cx.listener(move |_, _, _, cx| {
                    state.update(cx, |expanded, _| *expanded = !*expanded);
                    cx.notify();
                }),
            );
            crate::ui::property_section(header, title, expanded, body.px(px(6.)).pb(px(8.)))
        };
        let output = group("combine-section-output", "Output", output);
        let source_files = group("combine-section-sources", "Source files", source_files);
        dialog::card("combine-options-dialog", "Combine options", c)
            .w(px(440_f32.min(max_width)))
            .max_h_full()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .flex_none()
                    .px(dialog::PADDING)
                    .py(px(8.))
                    .gap_2()
                    .child(dialog::title("Combine options").flex_1())
                    .child(combine_icon(
                        "combine-overlay-close",
                        "Close panel",
                        "x",
                        cx,
                        close,
                    )),
            )
            .child(::ui::smooth_scroll(
                col()
                    .id("combine-option-fields")
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .pb(px(8.))
                    .text_size(px(13.))
                    .child(output)
                    .child(source_files),
            ))
            .child(
                dialog::footer(c, dialog::PADDING, true)
                    .justify_end()
                    .child(combine_button("combine-options-done", "Done", "", cx, close).primary()),
            )
            .into_any_element()
    }

    fn combine_open_files_content(
        &self,
        ws: &Workspace,
        max_width: f32,
        c: Colors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let close = |editor: &mut Editor, w: &mut Window, cx: &mut Context<Editor>| {
            editor.dismiss_combine_overlay(w, cx);
        };
        dialog::card("combine-open-files-dialog", "Add open files", c)
            .w(px(470_f32.min(max_width)))
            .max_h_full()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                dialog::title("Add open files")
                    .flex_none()
                    .px(dialog::PADDING)
                    .pt(dialog::PADDING),
            )
            .child(::ui::smooth_scroll(
                col()
                    .id("combine-open-documents")
                    .min_h_0()
                    .max_h(px(270.))
                    .overflow_y_scroll()
                    .gap(px(3.))
                    .p(px(16.))
                    .children(
                        self.workspace
                            .primary
                            .session
                            .docs()
                            .iter()
                            .filter(|doc| !ws.has_open_doc(doc))
                            .map(|doc| {
                                let id = doc.id;
                                let checked = ws.open_selection.contains(&id);
                                let name = doc.display_name();
                                ::ui::action_button(
                                    ("combine-open-doc", id.0),
                                    name.clone(),
                                    cx.listener(move |editor, _, _, cx| {
                                        if let Some(ws) = editor.combine.as_mut() {
                                            ws.toggle_open_document(id);
                                        }
                                        cx.notify();
                                    }),
                                )
                                .w_full()
                                .justify_start()
                                .h(px(32.))
                                .px(px(8.))
                                .gap(px(8.))
                                .selected(checked)
                                .child(icon(if checked { "square-check" } else { "square" }, 15.))
                                .child(div().min_w_0().truncate().child(name))
                            }),
                    ),
            ))
            .child(
                dialog::footer(c, dialog::PADDING, true)
                    .justify_end()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .truncate()
                            .child(format!("{} selected", ws.open_selection.len())),
                    )
                    .child(combine_button("combine-open-cancel", "Cancel", "", cx, close).outline())
                    .child(
                        combine_button(
                            "combine-open-confirm",
                            "Add files",
                            "",
                            cx,
                            |editor, w, cx| editor.add_open_sources(w, cx),
                        )
                        .primary()
                        .enabled(!ws.open_selection.is_empty()),
                    ),
            )
            .into_any_element()
    }

    fn combine_preview_content(
        &self,
        ws: &Workspace,
        key: PreviewKey,
        c: Colors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(
            source @ Source {
                status: SourceStatus::Ready(ready),
                ..
            },
        ) = ws.sources.get(&key.source)
        else {
            return div()
                .text_color(c.muted)
                .child("Preview unavailable.")
                .into_any_element();
        };
        let page = key.page;
        let page_count = ready.render.sizes.len();
        let (previous, next) = key.neighbors(page_count);
        let presented = ws.presented_preview;
        let page_label = format!(
            "Page {} of {page_count}",
            presented.map_or(page, |shown| shown.page) + 1
        );
        let preview = match presented.and_then(|shown| ws.images.get(&shown)) {
            Some(Some(image)) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Some(None) => div()
                .text_color(c.muted)
                .child("Couldn’t display this page.")
                .into_any_element(),
            None => div()
                .text_color(c.muted)
                .child("Loading preview…")
                .into_any_element(),
        };
        col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(relative(0.84))
            .max_w(px(850.))
            .h(relative(0.90))
            .min_h_0()
            .bg(c.bg)
            .rounded(px(10.))
            .overflow_hidden()
            .child(preview_heading(&source.name, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(16.))
                    .bg(c.canvas)
                    .child(preview),
            )
            .child(
                row()
                    .debug_selector(|| page_label.clone())
                    .h(px(52.))
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(
                        combine_icon(
                            "combine-preview-prev",
                            "Previous page",
                            "chevron-left",
                            cx,
                            move |editor, w, cx| {
                                if let Some(target) = previous {
                                    editor.show_combine_overlay(Overlay::Preview(target), w, cx);
                                }
                            },
                        )
                        .enabled(previous.is_some()),
                    )
                    .child(page_label)
                    .child(
                        combine_icon(
                            "combine-preview-next",
                            "Next page",
                            "chevron-right",
                            cx,
                            move |editor, w, cx| {
                                if let Some(target) = next {
                                    editor.show_combine_overlay(Overlay::Preview(target), w, cx);
                                }
                            },
                        )
                        .enabled(next.is_some()),
                    ),
            )
            .into_any_element()
    }
}

fn preview_heading(title: &str, cx: &Context<Editor>) -> Div {
    row()
        .h(px(42.))
        .flex_none()
        .px(px(16.))
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15.))
                .line_height(relative(1.4))
                .child(title.to_string()),
        )
        .child(combine_icon(
            "combine-overlay-close",
            "Close panel",
            "x",
            cx,
            |editor, w, cx| {
                editor.dismiss_combine_overlay(w, cx);
            },
        ))
}

fn option_row(
    id: &'static str,
    label: &'static str,
    detail: &'static str,
    checked: bool,
    colors: Colors,
    cx: &Context<Editor>,
    update: impl Fn(&mut Workspace) + 'static,
) -> Div {
    col()
        .child(
            ::ui::Checkbox::new(
                id,
                label,
                checked,
                cx.listener(move |editor, _, _, cx| {
                    if let Some(ws) = editor.combine.as_mut() {
                        update(ws);
                    }
                    cx.notify();
                }),
            )
            .w_full()
            .h(px(32.)),
        )
        .child(
            div()
                .pl(px(24.))
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(colors.muted)
                .child(detail),
        )
}
