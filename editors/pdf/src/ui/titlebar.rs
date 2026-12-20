use super::*;
use skaf_ui::chrome::{self, DocumentTab};

impl Editor {
    fn theme_button(&self, cx: &Context<Self>) -> Button {
        let current = self.prefs.theme_mode();
        let next = current.next();
        let (label, symbol) = current.presentation();
        let (next_label, _) = next.presentation();
        let tip = SharedString::from(format!("Theme, {label}. Switch to {next_label}"));
        button("theme", tip.clone(), Command::SetTheme(next), cx).tool_icon(symbol, tip)
    }

    pub(super) fn titlebar(&self, width: f32, window: &Window, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let compact = compact_workspace(width);
        let phone = width < 520.;
        let combine = self.combine_open();
        let document = self.doc().filter(|_| !combine);
        let title = document
            .map(Document::display_name)
            .or_else(|| self.word().filter(|_| !combine).map(|tab| tab.name.clone()));
        let home = !combine && title.is_none();
        let navigation = if home {
            self.home_back_command().map(|command| {
                if compact {
                    btn("home-back", "arrow-left", "Back to document", command, cx)
                        .size(px(TOUCH_TARGET))
                } else {
                    labeled("home-back", "arrow-left", "Back", command, cx)
                }
            })
        } else {
            Some(
                btn("home", "house", "Home", Command::Home, cx)
                    .when(compact, |b| b.size(px(TOUCH_TARGET))),
            )
        };
        let tabs = self.session.docs().iter().map(|doc| {
            let id = doc.id;
            let tab = DocumentTab {
                name: doc.display_name().into(),
                symbol: "file-text",
                active: false,
                dirty: doc.dirty,
            };
            let select = bind(
                ("tab", id.0 as usize),
                tab.name.clone(),
                Command::Switch(id),
                cx,
            );
            let close = button(
                ("close", id.0 as usize),
                "Close tab",
                Command::Close(id),
                cx,
            );
            tab.render(select, close, compact, c)
        });
        let bar = chrome::titlebar(compact, window, c)
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret));
        let side = || {
            row()
                .h_full()
                .flex_1()
                .gap(px(if compact { 4. } else { 8. }))
        };
        let left = side()
            .children(navigation)
            .when(combine && !compact, |s| s.child(rule(c)))
            .when(combine, |bar| {
                bar.child(skaf_ui::smooth_scroll(
                    chrome::tab_strip(compact)
                        .debug_selector(|| "titlebar-tabs".into())
                        .children(tabs)
                        .children(self.words.tabs.iter().map(|(&id, t)| {
                            let tab = DocumentTab {
                                name: t.name.clone().into(),
                                symbol: FileFormat::Docs.symbol(),
                                active: false,
                                dirty: t.session.dirty,
                            };
                            let select = bind(
                                ("word-tab", id.0),
                                tab.name.clone(),
                                Command::Word(word::Action::Switch(id)),
                                cx,
                            );
                            let close = button(
                                ("word-close", id.0),
                                "Close document",
                                Command::Word(word::Action::Close(id)),
                                cx,
                            );
                            let mut colors = c;
                            colors.file_icon = FileFormat::Docs.color(c);
                            tab.render(select, close, compact, colors)
                        }))
                        .child(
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
                        ),
                ))
            })
            .child(chrome::drag_region(compact && combine).min_w(px(8.)));
        let right = side()
            .when(title.is_none(), |s| s.flex_none())
            .when(title.is_some(), |s| {
                // Balance the native controls so the title lines up with the picker.
                s.flex_basis(chrome::titlebar_inset(compact, window))
                    .child(chrome::drag_region(false).min_w(px(8.)))
            })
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
            });
        bar.child(left)
            .when_some(title, |bar, name| {
                let tip = format!("{name} — Search documents");
                bar.child(
                    button(
                        "titlebar-document",
                        tip.clone(),
                        Command::Ask(Form::Documents),
                        cx,
                    )
                    .tip(tip)
                    .h(px(if compact { TOUCH_TARGET } else { 28. }))
                    .max_w(px(420.))
                    .min_w_0()
                    .flex_shrink(1.)
                    .px(px(8.))
                    .gap(px(7.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon("search", 14.).text_color(c.muted))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .child(name),
                    ),
                )
            })
            .child(right)
    }
}
