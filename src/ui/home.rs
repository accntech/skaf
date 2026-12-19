use super::*;

impl Editor {
    pub(super) fn home(&self, width: f32, cx: &Context<Self>) -> Stateful<Div> {
        let c = self.colors();
        col()
            .id("start")
            .flex_1()
            .items_center()
            .overflow_y_scroll()
            .px(px(16.))
            .py(px(if compact_workspace(width) { 32. } else { 60. }))
            .child(
                col()
                    .w_full()
                    .max_w(px(626.))
                    .gap(px(20.))
                    .child(
                        row().gap(px(10.)).child(brand_icon(34.)).child(
                            div()
                                .text_size(px(26.))
                                .font_weight(FontWeight::BOLD)
                                .child(APP_NAME),
                        ),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .gap(px(10.))
                            .child(
                                labeled(
                                    "open-file",
                                    "folder-open",
                                    "Open file",
                                    Command::Pick(Pick::Open),
                                    cx,
                                )
                                .primary(),
                            )
                            .child(
                                labeled("new", "file-plus", "New PDF", Command::New, cx).outline(),
                            )
                            .child(
                                labeled(
                                    "merge",
                                    "combine",
                                    "Combine files",
                                    Command::Pick(Pick::Combine),
                                    cx,
                                )
                                .outline(),
                            ),
                    )
                    .when(!self.prefs.recent.is_empty(), |home| {
                        home.child(
                            row()
                                .mt(px(18.))
                                .border_b_1()
                                .border_color(c.line)
                                .pb(px(10.))
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Recent documents"),
                                )
                                .child(spacer())
                                .child(
                                    labeled("clear", "", "Clear list", Command::ClearRecent, cx)
                                        .text_color(c.muted),
                                ),
                        )
                    })
                    .child(if self.prefs.recent.is_empty() {
                        self.empty_recents(cx)
                    } else {
                        col()
                            .gap(px(4.))
                            .children(self.prefs.recent.iter().enumerate().map(|(i, p)| {
                                let name = SharedString::from(document::name(p));
                                let missing = self.missing_recents.contains(p);
                                let muted = if missing {
                                    c.muted.opacity(0.6)
                                } else {
                                    c.muted
                                };
                                let label = if missing {
                                    format!("{name}, file not found").into()
                                } else {
                                    name.clone()
                                };
                                bind(("recent", i), label, Command::Recent(p.clone()), cx)
                                    .debug_selector(move || format!("recent-{i}"))
                                    .w_full()
                                    .h(px(40.))
                                    .pl(px(6.))
                                    .pr(px(7.))
                                    .gap(px(10.))
                                    .child(icon("file-text", 18.).text_color(if missing {
                                        muted
                                    } else {
                                        c.accent
                                    }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(name.clone())
                                            .when(missing, |s| s.text_color(muted)),
                                    )
                                    .when(missing, |s| {
                                        s.child(
                                            div()
                                                .debug_selector(move || {
                                                    format!("missing-recent-{i}")
                                                })
                                                .flex_none()
                                                .text_color(c.muted)
                                                .child("Not found"),
                                        )
                                    })
                                    .child(spacer())
                                    .child(
                                        div()
                                            .min_w_0()
                                            .max_w(px(300.))
                                            .truncate()
                                            .text_color(muted)
                                            .child(
                                                p.parent().map(document::name).unwrap_or_default(),
                                            ),
                                    )
                                    .child(
                                        button(
                                            ("remove-recent", i),
                                            format!("Remove {name} from recent documents"),
                                            Command::RemoveRecent(p.clone()),
                                            cx,
                                        )
                                        .size(px(24.))
                                        .text_color(c.muted)
                                        .child(icon("x", 13.))
                                        .tip("Remove from recent documents"),
                                    )
                            }))
                    }),
            )
    }

    fn empty_recents(&self, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let title = if self.prefs.remember_recent {
            "No recent documents"
        } else {
            "Recent file history is off"
        };
        div().mt(px(12.)).child(
            bind("empty-recents", "Open file", Command::Pick(Pick::Open), cx)
                .aria_description(title)
                .debug_selector(|| "empty-recents".into())
                .w_full()
                .flex_col()
                .px(px(16.))
                .py(px(32.))
                .gap(px(4.))
                .border_dashed()
                .border_color(c.muted.opacity(0.45))
                .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(c.primary).bg(c.tint))
                .text_center()
                .child(
                    svg()
                        .data(include_bytes!("../../assets/empty-recents.svg"))
                        .w(px(80.))
                        .h(px(64.))
                        .mb(px(12.))
                        .text_color(c.accent),
                )
                .child(
                    div()
                        .text_size(px(16.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .w_full()
                        .text_color(c.muted)
                        .child("Drop a file here or click to browse."),
                ),
        )
    }
}
