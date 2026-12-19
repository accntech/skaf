use super::*;

impl Editor {
    fn theme_button(&self, cx: &Context<Self>) -> Button {
        let current = self.prefs.theme_mode();
        let next = match current {
            ThemeMode::System => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::System,
        };
        let (label, symbol) = current.presentation();
        let (next_label, _) = next.presentation();
        let tip = SharedString::from(format!("Theme, {label}. Switch to {next_label}"));
        button("theme", tip.clone(), Command::SetTheme(next), cx)
            .size(px(32.))
            .tip(tip)
            .child(icon(symbol, TOOL_ICON_SIZE))
    }

    pub(super) fn titlebar(&self, width: f32, window: &Window, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let compact = compact_workspace(width);
        let phone = width < 520.;
        let document = self.doc().filter(|_| !self.combine_open());
        let tabs = self.session.docs().iter().map(|doc| {
            let on = self.active == Some(doc.id) && !self.combine_open();
            let id = doc.id;
            let name = doc.display_name();
            bind(
                ("tab", id.0 as usize),
                name.clone(),
                Command::Switch(id),
                cx,
            )
            .without_pressed_fill()
            .h(px(if compact { TOUCH_TARGET } else { 33. }))
            .min_w(px(if compact { 112. } else { 95. }))
            .max_w(px(225.))
            .flex_shrink(1.)
            .gap(px(8.))
            .pl(px(10.))
            .pr(px(4.))
            .text_color(if on { c.fg } else { c.muted })
            .font_weight(FontWeight::MEDIUM)
            .when(on, |s| {
                s.debug_selector(|| "active-tab".into())
                    .surface(c.bg, Some(c.line))
            })
            .child(icon("file-text", 15.).text_color(if on { c.file_icon } else { c.muted }))
            .child(div().min_w_0().truncate().child(name))
            .when(doc.dirty, |s| {
                s.child(div().size(px(6.)).rounded_full().bg(c.accent))
            })
            .child(
                button(
                    ("close", id.0 as usize),
                    "Close tab",
                    Command::Close(id),
                    cx,
                )
                .size(px(if compact { 36. } else { 21. }))
                .justify_center()
                .child(icon("x", 13.).text_color(c.muted)),
            )
        });
        row()
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret))
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex_none()
            .bg(c.soft)
            .px(px(if compact { 8. } else { 14. }))
            .gap(px(if compact { 4. } else { 8. }))
            .border_b_1()
            .border_color(c.line)
            .when(cfg!(target_os = "macos") && !window.is_fullscreen(), |s| {
                s.pl(px(84.))
            })
            .child(
                btn("home", "house", "Home", Command::Home, cx)
                    .when(compact, |b| b.size(px(TOUCH_TARGET))),
            )
            .when(!compact, |s| s.child(rule(c)))
            .child(
                row()
                    .id("tabs")
                    .min_w_0()
                    .when(compact, |s| s.flex_1())
                    .overflow_x_scroll()
                    .gap(px(4.))
                    .children(tabs)
                    .when(self.combine_open(), |strip| {
                        strip.child(
                            button(
                                "combine-workspace-tab",
                                "Combine files",
                                Command::Pick(Pick::Combine),
                                cx,
                            )
                            .h(px(if compact { TOUCH_TARGET } else { 33. }))
                            .px(px(10.))
                            .gap(px(7.))
                            .selected(true)
                            .child(icon("combine", 15.))
                            .child("Combine files"),
                        )
                    }),
            )
            .when(!phone, |s| {
                s.child(btn("new-tab", "plus", "New PDF  ⌘N", Command::New, cx))
            })
            .child(
                div()
                    .when(compact, |s| s.w(px(8.)).flex_none())
                    .when(!compact, |s| s.flex_1())
                    .h_full()
                    .on_mouse_down(MouseButton::Left, |ev, w, _| {
                        if ev.click_count == 2 {
                            w.zoom_window()
                        } else {
                            w.start_window_move()
                        }
                    }),
            )
            .when_some(
                document.filter(|doc| !compact && doc.security_pending()),
                |s, doc| {
                    s.child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(c.accent)
                            .child(if doc.security_summary().is_some() {
                                "Save to protect"
                            } else {
                                "Save to remove protection"
                            }),
                    )
                },
            )
            .when(!compact, |s| {
                s.child(
                    button("commands", "Commands", Command::Ask(Form::Commands), cx)
                        .h(px(28.))
                        .gap(px(10.))
                        .px(px(8.))
                        .outline()
                        .text_color(c.muted)
                        .text_size(px(12.))
                        .child(icon("search", 14.))
                        .child("Find a tool")
                        .child(div().ml(px(24.)).child("⌘K")),
                )
            })
            .when(compact, |s| {
                s.child(
                    btn(
                        "commands",
                        "command",
                        "Find a tool",
                        Command::Ask(Form::Commands),
                        cx,
                    )
                    .size(px(TOUCH_TARGET)),
                )
            })
            .when(!phone && document.is_some(), |s| {
                s.child(btn(
                    "titlebar-focus",
                    "focus",
                    if cfg!(target_os = "macos") {
                        "Focus mode  ⇧⌘F"
                    } else {
                        "Focus mode  Ctrl+Shift+F"
                    },
                    Command::ToggleFocusMode,
                    cx,
                ))
            })
            .when(!phone, |s| {
                s.child(self.theme_button(cx)).child(btn(
                    "titlebar-settings",
                    "settings",
                    "Settings",
                    Command::Ask(Form::Settings(SettingsSection::General)),
                    cx,
                ))
            })
    }
}
