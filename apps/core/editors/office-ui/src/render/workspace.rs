use desktop_shell::controls::{DOCUMENT_STRIP_HEIGHT, INSPECTOR_HEADER_HEIGHT};
use gpui::{prelude::*, *};
use ui::{Button, Colors, action_button, col, row};

use super::{Contents, OfficeView, short_text};

pub(super) struct WorkspaceWidths {
    pub(super) navigation: Pixels,
    pub(super) inspector: Pixels,
}

impl WorkspaceWidths {
    pub(super) fn new(viewport: Pixels, navigation: bool, inspector: bool) -> Self {
        let width = f32::from(viewport);
        let navigation = if navigation {
            (width * 0.17).clamp(132., 220.)
        } else {
            0.
        };
        let inspector = if inspector {
            (width * 0.23).clamp(208., 300.)
        } else {
            0.
        };
        let budget = (width - 210.).max(0.);
        let scale = if navigation + inspector > budget {
            budget / (navigation + inspector)
        } else {
            1.
        };
        Self {
            navigation: px((navigation * scale).floor()),
            inspector: px((inspector * scale).floor()),
        }
    }
}

impl OfficeView {
    pub(super) fn workspace_toolbar(
        &self,
        contents: Option<&Contents>,
        compact: bool,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let navigation = match self.source.kind {
            crate::document::Kind::Workbook => "Worksheets",
            crate::document::Kind::Presentation => "Slides",
        };
        let leading = row()
            .child(
                action_button(
                    "office-toggle-navigation",
                    navigation,
                    cx.listener(|view, _, _, cx| {
                        view.show_navigation = !view.show_navigation;
                        cx.notify();
                    }),
                )
                .tool_icon("panel-left", navigation)
                .panel_selected(contents.is_some() && self.show_navigation)
                .enabled(contents.is_some()),
            )
            .child(self.history_button(false, cx))
            .child(self.history_button(true, cx));
        let tools = contents.and_then(|contents| match contents {
            Contents::Workbook { grid, .. } if !grid.is_empty() => {
                Some(row().child(self.cell_address(compact, cx)))
            }
            Contents::Slides { layout: Some(_) } => {
                Some(row().child(self.insert_text_box(compact, cx)))
            }
            _ => None,
        });
        let trailing = row().child(self.save_copy(compact, cx)).child(
            action_button(
                "office-toggle-inspector",
                "Properties and tools",
                cx.listener(|view, _, window, cx| {
                    view.show_inspector = !view.show_inspector;
                    if !view.show_inspector && view.focused_input(window, cx) {
                        window.focus(&view.focus, cx);
                    }
                    cx.notify();
                }),
            )
            .tool_icon("wrench", "Properties and tools")
            .panel_selected(contents.is_some() && self.show_inspector)
            .enabled(contents.is_some()),
        );
        ui::chrome::align_toolbar(
            ui::chrome::toolbar(compact, colors),
            ui::chrome::toolbar_alignment(cx),
            px(4.),
            leading,
            tools,
            trailing,
            None,
        )
    }

    fn save_copy(&self, compact: bool, cx: &Context<Self>) -> Button {
        let button = action_button(
            "save-office-copy",
            "Save a Copy",
            cx.listener(|view, _, window, cx| view.save(window, cx)),
        )
        .enabled(!self.busy && self.opened.is_some());
        if compact {
            button.tool_icon("save", "Save a Copy")
        } else {
            button.labeled("save", "Save a Copy")
        }
    }

    fn insert_text_box(&self, compact: bool, cx: &Context<Self>) -> Button {
        let button = action_button(
            "office-add-text-box",
            "Insert Text Box",
            cx.listener(|view, _, window, cx| {
                view.show_inspector = true;
                view.show_all_tools = false;
                view.add_text_box(window, cx);
                cx.notify();
            }),
        )
        .enabled(!self.busy);
        if compact {
            button.tool_icon("text-cursor-input", "Insert Text Box")
        } else {
            button.labeled("text-cursor-input", "Insert Text Box")
        }
    }

    fn cell_address(&self, compact: bool, cx: &Context<Self>) -> Div {
        let editable = !self.busy && self.tab_count() > 0;
        row()
            .gap_1()
            .child(
                div()
                    .w(px(if compact { 116. } else { 144. }))
                    .child(ui::field(&self.go_to, false, |input| {
                        input.aria_label("Cell reference").disabled(!editable)
                    })),
            )
            .child(
                action_button(
                    "office-go",
                    "Go to cell",
                    cx.listener(|view, _, window, cx| view.go_to(window, cx)),
                )
                .labeled("", "Go to Cell")
                .enabled(editable),
            )
    }

    pub(super) fn document_tab(
        &self,
        source: String,
        unsaved: bool,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        row()
            .debug_selector(|| "office-document-tab-strip".into())
            .h(px(DOCUMENT_STRIP_HEIGHT))
            .flex_none()
            .bg(colors.soft)
            .border_b_1()
            .border_color(colors.line)
            .child(
                row()
                    .h_full()
                    .min_w_0()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .bg(colors.bg)
                    .border_r_1()
                    .border_color(colors.line)
                    .child(
                        ui::chrome::document_label(&source)
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .when(unsaved, |tab| {
                        tab.child(div().size(px(6.)).flex_none().rounded_full().bg(colors.fg))
                    })
                    .child(
                        action_button(
                            "office-close-document-tab",
                            "Close document",
                            cx.listener(|view, _, window, cx| {
                                if view.may_close(window, cx) {
                                    window.remove_window();
                                }
                            }),
                        )
                        .tool_icon("x", "Close document")
                        .size(px(24.))
                        .flex_none(),
                    ),
            )
    }

    pub(super) fn navigator(
        &self,
        contents: &Contents,
        width: Pixels,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let (heading, captions) = match contents {
            Contents::Workbook { names, .. } => ("Worksheets", names.clone()),
            Contents::Slides { .. } => (
                "Slides",
                self.opened
                    .as_ref()
                    .and_then(|opened| opened.edits.presentation())
                    .into_iter()
                    .flat_map(|deck| deck.slides())
                    .map(|slide| {
                        slide
                            .title
                            .as_deref()
                            .or(slide.name.as_deref())
                            .unwrap_or("Untitled slide")
                            .to_owned()
                    })
                    .collect(),
            ),
        };
        col()
            .debug_selector(|| "office-navigation-panel".into())
            .w(width)
            .flex_none()
            .bg(colors.bg)
            .border_r_1()
            .border_color(colors.line)
            .child(
                self.panel_heading(heading)
                    .border_b_1()
                    .border_color(colors.line),
            )
            .child(
                col()
                    .id("office-navigation-items")
                    .overflow_y_scroll()
                    .min_h_0()
                    .flex_1()
                    .p_2()
                    .gap_1()
                    .children(captions.into_iter().enumerate().map(|(index, caption)| {
                        action_button(
                            ("office-navigator-item", index),
                            caption.clone(),
                            cx.listener(move |view, _, window, cx| {
                                if view.index != index {
                                    view.select_tab(index, window, cx);
                                }
                            }),
                        )
                        .justify_start()
                        .flex_none()
                        .h(px(30.))
                        .px_2()
                        .gap_2()
                        .panel_selected(self.index == index)
                        .enabled(!self.busy)
                        .child(
                            div()
                                .text_xs()
                                .text_color(colors.muted)
                                .child((index + 1).to_string()),
                        )
                        .child(div().min_w_0().truncate().child(caption))
                    })),
            )
    }

    fn panel_heading(&self, heading: &'static str) -> Div {
        row()
            .h(px(40.))
            .flex_none()
            .px_3()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(heading))
    }

    pub(super) fn inspector(
        &self,
        contents: &Contents,
        width: Pixels,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let (title, alternate) = if self.show_all_tools {
            ("All tools", "Properties")
        } else {
            ("Properties", "All tools")
        };
        col()
            .debug_selector(|| "office-properties-panel".into())
            .w(width)
            .flex_none()
            .bg(colors.bg)
            .border_l_1()
            .border_color(colors.line)
            .child(
                row()
                    .h(px(INSPECTOR_HEADER_HEIGHT))
                    .flex_none()
                    .pl(px(15.))
                    .pr(px(10.))
                    .gap(px(4.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .line_height(relative(1.4))
                            .child(title),
                    )
                    .child(
                        action_button(
                            "office-properties-switch",
                            alternate,
                            cx.listener(|view, _, window, cx| {
                                if view.focused_input(window, cx) {
                                    window.focus(&view.focus, cx);
                                }
                                view.show_all_tools = !view.show_all_tools;
                                cx.notify();
                            }),
                        )
                        .text_color(colors.muted)
                        .text_size(px(12.))
                        .h(px(28.))
                        .px(px(6.))
                        .child(alternate),
                    )
                    .child(
                        action_button(
                            "office-close-inspector",
                            "Close inspector",
                            cx.listener(|view, _, window, cx| {
                                view.show_inspector = false;
                                window.focus(&view.focus, cx);
                                cx.notify();
                            }),
                        )
                        .tool_icon("x", "Close inspector")
                        .text_color(colors.muted),
                    ),
            )
            .child(
                col()
                    .id("office-properties-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(if self.show_all_tools {
                        self.all_tools(contents, colors, cx)
                    } else {
                        self.properties(contents, colors, cx)
                    }),
            )
    }

    fn properties(&self, contents: &Contents, colors: Colors, cx: &Context<Self>) -> Div {
        match self.slide_shape(contents) {
            Some(shape) => self.geometry_controls(shape, colors, cx),
            None => self.edit_bar(colors, cx),
        }
    }

    fn slide_shape<'a>(
        &self,
        contents: &'a Contents,
    ) -> Option<&'a skaf_slides_engine::SlideShape> {
        let Contents::Slides {
            layout: Some(layout),
        } = contents
        else {
            return None;
        };
        let id = self.selected_shape?;
        layout
            .shapes
            .iter()
            .find(|shape| shape.id == id && shape.editable)
    }

    fn all_tools(&self, contents: &Contents, colors: Colors, cx: &Context<Self>) -> Div {
        let label = match contents {
            Contents::Workbook { .. } => "Cell properties",
            Contents::Slides { .. } => "Text and object properties",
        };
        col()
            .gap_2()
            .p_3()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.muted)
                    .child("Edit"),
            )
            .child(
                action_button(
                    "office-open-properties",
                    label,
                    cx.listener(|view, _, _, cx| {
                        view.show_all_tools = false;
                        cx.notify();
                    }),
                )
                .labeled("", label)
                .justify_start(),
            )
            .when(
                matches!(contents, Contents::Slides { layout: Some(_) }),
                |tools| tools.child(self.insert_text_box(false, cx).justify_start()),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.muted)
                    .child("File"),
            )
            .child(self.save_copy(false, cx).justify_start())
    }

    pub(super) fn page_navigation(
        &self,
        contents: &Contents,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let total = self.tab_count();
        let (previous, next) = match contents {
            Contents::Workbook { .. } => ("Previous worksheet", "Next worksheet"),
            Contents::Slides { .. } => ("Previous slide", "Next slide"),
        };
        let caption = match contents {
            Contents::Workbook { names, .. } => names
                .get(self.index)
                .cloned()
                .unwrap_or_else(|| "No worksheets".to_owned()),
            Contents::Slides { .. } => self
                .opened
                .as_ref()
                .and_then(|opened| opened.edits.presentation())
                .and_then(|deck| deck.slides().get(self.index))
                .map_or_else(
                    || "No slides".to_owned(),
                    |slide| {
                        let name = slide
                            .title
                            .as_deref()
                            .or(slide.name.as_deref())
                            .unwrap_or("Untitled slide");
                        short_text(name, 67)
                    },
                ),
        };
        row()
            .px_2()
            .h(px(34.))
            .bg(colors.bg)
            .gap_2()
            .flex_none()
            .border_t_1()
            .border_color(colors.line)
            .child(
                action_button(
                    "office-prev-tab",
                    previous,
                    cx.listener(|view, _, window, cx| {
                        view.select_tab(view.index.saturating_sub(1), window, cx);
                    }),
                )
                .tool_icon("chevron-left", previous)
                .size(px(26.))
                .enabled(!self.busy && self.index > 0),
            )
            .child(
                action_button(
                    "office-next-tab",
                    next,
                    cx.listener(|view, _, window, cx| {
                        view.select_tab(view.index + 1, window, cx);
                    }),
                )
                .tool_icon("chevron-right", next)
                .size(px(26.))
                .enabled(!self.busy && self.index + 1 < total),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(caption),
            )
            .when(total > 0, |bar| {
                bar.child(
                    div()
                        .ml_2()
                        .flex_none()
                        .text_xs()
                        .text_color(colors.muted)
                        .child(format!("{} of {total}", self.index + 1)),
                )
            })
    }
}
