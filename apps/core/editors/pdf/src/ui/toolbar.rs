use super::*;

impl Editor {
    pub(super) fn toolbar(&self, width: f32, cx: &Context<Self>) -> Div {
        if compact_workspace(width) {
            return self.compact_toolbar(width, cx);
        }
        let c = self.colors();
        let doc = self.doc();
        let compact = width < 970.;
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
                    let on = self.tool == mode && !self.grid() && !self.in_studio();
                    if mode == Tool::Underline {
                        return self.underline_picker(tip, on, cx);
                    }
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
        let leading = row()
            .child(
                btn(
                    "left",
                    "panel-left",
                    "Show or hide pages",
                    Command::ToggleLeft,
                    cx,
                )
                .panel_selected(self.show_navigation(width)),
            )
            .child(rule(c))
            .child(btn("undo", "undo-2", "Undo  ⌘Z", Command::Undo, cx).enabled(can_undo))
            .child(btn("redo", "redo-2", "Redo  ⇧⌘Z", Command::Redo, cx).enabled(can_redo));
        let main = row().child(tools).when(compact, |s| {
            s.child(
                labeled("more-tools", "", "More", Command::Ask(Form::More), cx)
                    .selected(overflow_tool(self.tool))
                    .px(px(6.))
                    .child(icon("chevron-down", 13.)),
            )
        });
        let trailing = row()
            .child(
                if width < 890. {
                    btn("search", "search", "Find", Command::Search, cx)
                } else {
                    labeled("search", "search", "Find", Command::Search, cx).px(px(6.))
                }
                .panel_selected(self.panel == Some(Panel::Search)),
            )
            .child(
                btn(
                    "comments",
                    "message-square",
                    "Comments",
                    Command::TogglePanel(Panel::Comments),
                    cx,
                )
                .panel_selected(
                    self.panel == Some(Panel::Comments)
                        && (!self.grid() || self.organizer.inspector_open),
                ),
            )
            .child(
                btn(
                    "tools",
                    "wrench",
                    "All tools",
                    Command::TogglePanel(Panel::Tools),
                    cx,
                )
                .panel_selected(
                    self.panel == Some(Panel::Tools)
                        && (!self.grid() || self.organizer.inspector_open),
                ),
            );
        ::ui::chrome::align_toolbar(
            ::ui::chrome::toolbar(false, c)
                .capture_any_mouse_down(cx.listener(Self::keep_text_caret)),
            ::ui::chrome::toolbar_alignment(cx),
            px(4.),
            leading,
            Some(main),
            trailing,
            Some(rule(c)),
        )
    }

    fn compact_toolbar(&self, width: f32, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let action =
            |id, glyph, label, command| btn(id, glyph, label, command, cx).size(px(TOUCH_TARGET));
        let inline_organizer = self.grid() && !compact_organizer(width);
        let (navigation_icon, navigation_label, navigation_command) = if inline_organizer {
            ("arrow-left", "Return to reader", Command::Grid)
        } else if self.grid() {
            ("layout-grid", "Page actions", Command::ToggleLeft)
        } else {
            ("panel-left", "Pages and bookmarks", Command::ToggleLeft)
        };
        let leading = row().child(
            action(
                "left",
                navigation_icon,
                navigation_label,
                navigation_command,
            )
            .panel_selected(self.compact_drawers.navigation() && !inline_organizer),
        );
        let main = row()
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
            });
        let trailing = row()
            .child(
                action("search", "search", "Find", Command::Search).panel_selected(
                    self.compact_drawers.inspector() && self.panel == Some(Panel::Search),
                ),
            )
            .child(
                action_button(
                    "tools",
                    "Toggle inspector",
                    cx.listener(|this, _, w, cx| {
                        this.compact_drawers.set_inspector(
                            !this.compact_drawers.inspector(),
                            this.grid() || !desktop_shell::sidebar::below_page(w),
                        );
                        if this.compact_drawers.inspector() && this.panel.is_none() {
                            this.panel = Some(Panel::Tools);
                        }
                        if !this.compact_drawers.inspector() {
                            w.focus(&this.focus, cx);
                        }
                        cx.notify();
                    }),
                )
                .size(px(TOUCH_TARGET))
                .panel_selected(self.compact_drawers.inspector() && self.panel != Some(Panel::Search))
                .tip("Toggle inspector")
                .child(icon("wrench", TOOL_ICON_SIZE)),
            );
        ::ui::chrome::align_toolbar(
            ::ui::chrome::toolbar(true, c)
                .capture_any_mouse_down(cx.listener(Self::keep_text_caret)),
            ::ui::chrome::toolbar_alignment(cx),
            px(4.),
            leading,
            Some(main),
            trailing,
            None,
        )
    }
}
