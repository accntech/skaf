use desktop_shell::controls::{DOCUMENT_STRIP_HEIGHT, INSPECTOR_HEADER_HEIGHT};
use gpui::{prelude::*, *};
use ui::{Button, Colors, action_button, col, row};

use super::{Contents, OfficeView};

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
            Contents::Slides { layout: Some(_) } => {
                Some(self.slide_format_toolbar(compact, colors, cx))
            }
            _ => None,
        });
        let trailing = row()
            .when(
                self.embedded && matches!(self.source.kind, crate::document::Kind::Presentation),
                |toolbar| {
                    toolbar.child(
                        action_button(
                            "slides-embedded-find-tools",
                            "Find slide tools",
                            cx.listener(|view, _, window, cx| view.find_slide_tool(window, cx)),
                        )
                        .tool_icon("search", "Find slide tools")
                        .enabled(contents.is_some())
                        .panel_selected(self.slides.show_find),
                    )
                },
            )
            .child(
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

    pub(super) fn save_copy(&self, compact: bool, cx: &Context<Self>) -> Button {
        let button = action_button(
            "save-office-copy",
            "Save a Copy",
            cx.listener(|view, _, window, cx| view.save(window, cx)),
        )
        .enabled(!self.busy() && self.opened.is_some());
        if compact {
            button.tool_icon("save", "Save a Copy")
        } else {
            button.labeled("save", "Save a Copy")
        }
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

    pub(super) fn inspector(
        &self,
        _contents: &Contents,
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
                        self.slide_tools(colors, cx)
                    } else {
                        self.slide_properties(colors, cx)
                    }),
            )
    }
}
