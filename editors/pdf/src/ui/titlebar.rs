use super::*;
use ::ui::chrome::{self, DocumentTab};

const TITLEBAR_ICON_SIZE: f32 = 14.;

fn titlebar_icon(button: Button, symbol: &str, tip: SharedString, compact: bool) -> Button {
    if compact {
        button.tool_icon(symbol, tip)
    } else {
        button
            .size(px(24.))
            .child(icon(symbol, TITLEBAR_ICON_SIZE))
            .tip(tip)
    }
}

impl Editor {
    fn theme_button(&self, compact: bool, cx: &Context<Self>) -> Button {
        let current = self.prefs.theme_mode();
        let next = current.next();
        let (label, symbol) = current.presentation();
        let (next_label, _) = next.presentation();
        let tip = SharedString::from(format!("Theme, {label}. Switch to {next_label}"));
        titlebar_icon(
            button("theme", tip.clone(), Command::SetTheme(next), cx),
            symbol,
            tip,
            compact,
        )
    }

    pub(super) fn titlebar(&self, width: f32, window: &Window, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let compact = compact_workspace(width);
        let action = |id, symbol, tip: &'static str, command| {
            titlebar_icon(button(id, tip, command, cx), symbol, tip.into(), compact)
        };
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
                        .w(px(TOUCH_TARGET))
                } else {
                    button("home-back", "Back", command, cx)
                        .h(px(24.))
                        .px(px(10.))
                        .gap(px(7.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon("arrow-left", TITLEBAR_ICON_SIZE))
                        .child("Back")
                }
            })
        } else {
            Some(
                action("home", "home", "Home", Command::Home)
                    .when(compact && combine, |b| b.w(px(TOUCH_TARGET))),
            )
        };
        let bar = chrome::titlebar(compact, window, c)
            .capture_any_mouse_down(cx.listener(Self::keep_text_caret));
        let gap = if phone && title.is_some() {
            0.
        } else if compact {
            4.
        } else {
            8.
        };
        let side = || row().h_full().flex_1().gap(px(gap));
        let left = side()
            .children(navigation)
            .when(title.is_some(), |bar| {
                let (print_id, save_id) = if document.is_some() {
                    ("print", "save")
                } else {
                    ("word-print", "word-save")
                };
                bar.child(action(
                    print_id,
                    "printer",
                    "Print",
                    Command::Ask(Form::Print),
                ))
                .child(action(save_id, "save", "Save", Command::Save(false)))
            })
            .when(combine && !compact, |s| s.child(rule(c)))
            .when(combine, |bar| {
                let mut tabs = self.ordered_tabs();
                let regular = tabs.split_off(tabs.partition_point(|tab| tab.pinned));
                let render = |info| {
                    let navigation::TabInfo {
                        id,
                        name,
                        dirty,
                        pinned,
                        ..
                    } = info;
                    let (select, action) = id.controls(&name, pinned, cx);
                    let mut colors = c;
                    let symbol = if matches!(id, OpenDocument::Word(_)) {
                        colors.file_icon = FileFormat::Docs.color(c);
                        FileFormat::Docs.symbol()
                    } else {
                        "file-text"
                    };
                    let tab = DocumentTab {
                        name: name.into(),
                        symbol,
                        active: false,
                        dirty,
                    };
                    id.with_menu(tab.render(select, action, compact, colors), cx)
                };
                bar.when(!tabs.is_empty(), |bar| {
                    bar.child(::ui::smooth_scroll(
                        row()
                            .id("combine-pinned-tabs")
                            .min_w_0()
                            .max_w(relative(0.4))
                            .overflow_x_scroll()
                            .gap(px(4.))
                            .children(tabs.into_iter().map(render)),
                    ))
                })
                .child(::ui::smooth_scroll(
                    chrome::tab_strip(compact)
                        .debug_selector(|| "titlebar-tabs".into())
                        .children(regular.into_iter().map(render))
                        .child(
                            button(
                                "combine-workspace-tab",
                                "Combine files",
                                Command::Pick(Pick::Combine),
                                cx,
                            )
                            .h(px(chrome::TITLEBAR_TAB_HEIGHT))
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
            .when(phone || title.is_none(), |s| s.flex_none())
            .when(!phone && title.is_some(), |s| {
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
                        .h(px(24.))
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
                    .when(!phone || title.is_none(), |b| b.w(px(TOUCH_TARGET))),
                )
            })
            .when(!phone && document.is_some(), |s| {
                s.child(action(
                    "titlebar-focus",
                    "focus",
                    if cfg!(target_os = "macos") {
                        "Focus mode  ⇧⌘F"
                    } else {
                        "Focus mode  Ctrl+Shift+F"
                    },
                    Command::ToggleFocusMode,
                ))
            })
            .when(!phone, |s| {
                s.child(self.theme_button(compact, cx)).child(action(
                    "titlebar-settings",
                    "settings",
                    "Settings",
                    Command::Ask(Form::Settings(SettingsSection::General)),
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
                    .h(px(if compact { 32. } else { 28. }))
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
