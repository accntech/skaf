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
                    .child(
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
                            .when(!self.prefs.recent.is_empty(), |s| {
                                s.child(
                                    labeled("clear", "", "Clear list", Command::ClearRecent, cx)
                                        .text_color(c.muted),
                                )
                            }),
                    )
                    .child(if self.prefs.recent.is_empty() {
                        div()
                            .text_color(c.muted)
                            .child("Drop a file here or open a document to get started.")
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
                    })
                    .child(
                        labeled(
                            "example",
                            "book-open",
                            if compact_workspace(width) {
                                "Open Alpine Field Notes"
                            } else {
                                "Open Alpine Field Notes  ·  Sample PDF"
                            },
                            Command::Example,
                            cx,
                        )
                        .text_color(c.accent)
                        .self_start(),
                    ),
            )
    }
}
