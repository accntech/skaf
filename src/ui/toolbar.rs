use super::*;

impl Editor {
    pub(super) fn toolbar(&self, width: f32, cx: &Context<Self>) -> Div {
        if compact_workspace(width) {
            return self.compact_toolbar(width, cx);
        }
        let c = self.colors();
        let doc = self.doc();
        let compact = width < 970.;
        let icon_actions = width < 890.;
        let modes = [
            (Tool::Select, "Select text or move marks  V"),
            (
                Tool::Move,
                "Move · Drag selection or Shift-click to add or remove  G",
            ),
            (Tool::Pan, "Pan  H"),
            (Tool::Text, "Text · Add, edit or move  T"),
            (Tool::Highlight, "Highlight  M"),
            (Tool::Underline, "Underline  U"),
            (Tool::Pen, "Draw  P"),
            (Tool::Box, review::RECTANGLE_TOOLTIP),
            (Tool::Note, "Add note  N"),
            (Tool::QrCode, "Add or edit QR code  Q"),
            (Tool::Sign, "Draw signature · editable ink  S"),
        ];
        let tools = row().gap(px(3.)).children(
            modes
                .into_iter()
                .filter(|(mode, _)| !compact || !overflow_tool(*mode))
                .enumerate()
                .map(|(i, (mode, tip))| {
                    let on = self.tool == mode && !self.grid && !self.in_studio();
                    row()
                        .when(i == 3, |s| s.child(rule(c)))
                        .child(btn(tip, mode.icon(), tip, Command::Mode(mode), cx).selected(on))
                        .when(mode == Tool::Text, |s| {
                            s.gap(px(3.)).child(Self::add_image_button("add-image", cx))
                        })
                }),
        );
        let can_undo = doc.is_some_and(|d| d.can_undo().is_some());
        let can_redo = doc.is_some_and(|d| d.can_redo().is_some());
        row()
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret))
            .h(px(TOOLBAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(c.bg)
            .px(px(14.))
            .gap(px(4.))
            .border_b_1()
            .border_color(c.line)
            .child(
                btn(
                    "left",
                    "panel-left",
                    "Show or hide pages",
                    Command::ToggleLeft,
                    cx,
                )
                .selected(self.show_navigation(width)),
            )
            .child(
                if icon_actions {
                    btn("open", "folder-open", "Open", Command::Pick(Pick::Open), cx)
                } else {
                    labeled("open", "folder-open", "Open", Command::Pick(Pick::Open), cx)
                }
                .outline(),
            )
            .child(rule(c))
            .child(btn("undo", "undo-2", "Undo  ⌘Z", Command::Undo, cx).enabled(can_undo))
            .child(btn("redo", "redo-2", "Redo  ⇧⌘Z", Command::Redo, cx).enabled(can_redo))
            .child(spacer())
            .child(tools)
            .when(compact, |s| {
                s.child(
                    labeled("more-tools", "", "More", Command::Ask(Form::More), cx)
                        .selected(overflow_tool(self.tool))
                        .px(px(6.))
                        .child(icon("chevron-down", 13.)),
                )
            })
            .child(spacer())
            .child(
                if icon_actions {
                    btn("search", "search", "Find", Command::Search, cx)
                } else {
                    labeled("search", "search", "Find", Command::Search, cx).px(px(6.))
                }
                .selected(self.panel == Some(Panel::Search)),
            )
            .child(
                btn(
                    "comments",
                    "message-square",
                    "Comments",
                    Command::TogglePanel(Panel::Comments),
                    cx,
                )
                .selected(
                    self.panel == Some(Panel::Comments)
                        && (!self.grid || self.organizer.inspector_open),
                ),
            )
            .child(
                btn(
                    "tools",
                    "panel-right",
                    "All tools",
                    Command::TogglePanel(Panel::Tools),
                    cx,
                )
                .selected(
                    self.panel == Some(Panel::Tools)
                        && (!self.grid || self.organizer.inspector_open),
                ),
            )
            .when(width >= 1040., |s| {
                s.child(btn(
                    "print",
                    "printer",
                    "Print",
                    Command::Ask(Form::Print),
                    cx,
                ))
            })
            .child(rule(c))
            .child(
                if icon_actions {
                    btn("save", "save", "Save", Command::Save(false), cx)
                } else {
                    labeled("save", "save", "Save", Command::Save(false), cx)
                }
                .primary(),
            )
    }

    fn compact_toolbar(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let action =
            |id, glyph, label, command| btn(id, glyph, label, command, cx).size(px(TOUCH_TARGET));
        let inline_organizer = self.grid && !compact_organizer(width);
        let (navigation_icon, navigation_label, navigation_command) = if inline_organizer {
            ("arrow-left", "Return to reader", Command::Grid)
        } else if self.grid {
            ("layout-grid", "Page actions", Command::ToggleLeft)
        } else {
            ("panel-left", "Pages and bookmarks", Command::ToggleLeft)
        };
        row()
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret))
            .h(px(TOOLBAR_HEIGHT))
            .w_full()
            .flex_none()
            .px(px(8.))
            .gap(px(4.))
            .bg(c.bg)
            .border_b_1()
            .border_color(c.line)
            .child(
                action(
                    "left",
                    navigation_icon,
                    navigation_label,
                    navigation_command,
                )
                .selected(self.compact_navigation_open && !inline_organizer),
            )
            .child(action(
                "open",
                "folder-open",
                "Open file",
                Command::Pick(Pick::Open),
            ))
            .child(
                action(
                    "more-tools",
                    if self.in_studio() {
                        panels::STUDIO_ICON
                    } else {
                        self.tool.icon()
                    },
                    "Choose tool",
                    Command::Ask(Form::CompactTools),
                )
                .w(px(54.))
                .gap(px(3.))
                .child(icon("chevron-down", 12.)),
            )
            .when(width >= 412., |s| {
                s.child(Self::add_image_button("add-image", cx).size(px(TOUCH_TARGET)))
            })
            .child(spacer())
            .child(
                action("search", "search", "Find", Command::Search)
                    .selected(self.compact_inspector_open && self.panel == Some(Panel::Search)),
            )
            .child(
                action_button(
                    "tools",
                    "Toggle inspector",
                    cx.listener(|this, _, w, cx| {
                        this.compact_navigation_open = false;
                        this.compact_inspector_open = !this.compact_inspector_open;
                        if this.compact_inspector_open && this.panel.is_none() {
                            this.panel = Some(Panel::Tools);
                        }
                        if !this.compact_inspector_open {
                            w.focus(&this.focus, cx);
                        }
                        cx.notify();
                    }),
                )
                .size(px(TOUCH_TARGET))
                .selected(self.compact_inspector_open && self.panel != Some(Panel::Search))
                .tip("Toggle inspector")
                .child(icon("panel-right", TOOL_ICON_SIZE)),
            )
            .child(action("save", "save", "Save", Command::Save(false)).primary())
    }
}
