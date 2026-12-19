use super::*;

impl Editor {
    pub(crate) fn review_controls(&self, can_annotate: bool, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let author = self.prefs.annotation_author();
        let editor = cx.weak_entity();
        let selected = self.review.kind;
        let scope = row()
            .flex_1()
            .p(px(3.))
            .squircle(px(9.), c.footer)
            .children(
                ["All pages", "This page"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, label)| {
                        let current = i == 1;
                        let on = self.review.current == current;
                        action_button(
                            ("scope", i),
                            label,
                            cx.listener(move |s, _, _, cx| {
                                s.review.current = current;
                                cx.notify();
                            }),
                        )
                        .flex_1()
                        .h(px(28.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c.muted)
                        .selected(on)
                        .when(on, |b| b.outline().text_color(c.fg))
                        .child(label)
                    }),
            );
        let filter = menu_button("comment-filter", "list-filter", "Filter by type", 32.)
            .accessibility_label(format!("Filter by type, {}", TYPES[selected]))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                menu = menu.accessibility_label("Comment type").min_w(px(160.));
                for (i, label) in TYPES.into_iter().enumerate() {
                    let editor = editor.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(selected == i).on_click(
                        move |_, _, cx| {
                            _ = editor.update(cx, |s, cx| {
                                s.review.kind = i;
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            });
        col()
            .flex_none()
            .mx(px(14.))
            .pb(px(12.))
            .gap(px(10.))
            .border_b_1()
            .border_color(c.line)
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        button(
                            "comment-author",
                            format!("Set comment author, currently {author}"),
                            Command::Ask(Form::CommentAuthor),
                            cx,
                        )
                        .tip("Change comment author")
                        .flex_1()
                        .min_w_0()
                        .justify_start()
                        .h(px(32.))
                        .gap(px(6.))
                        .px(px(4.))
                        .text_color(c.muted)
                        .child(icon("user-round", 15.))
                        .child(
                            div()
                                .min_w_0()
                                .line_height(px(19.))
                                .truncate()
                                .child(author.to_owned()),
                        ),
                    )
                    .child(
                        ui::labeled(
                            "add-note",
                            "plus",
                            "Add note",
                            Command::Mode(Tool::Note),
                            cx,
                        )
                        .primary()
                        .enabled(can_annotate)
                        .tip("Add sticky note  N"),
                    ),
            )
            .child(row().gap(px(6.)).child(scope).child(filter))
            .when(selected != 0, |s| {
                s.child(
                    action_button(
                        "clear-comment-type",
                        "Clear type filter",
                        cx.listener(|s, _, _, cx| {
                            s.review.kind = 0;
                            cx.notify();
                        }),
                    )
                    .self_start()
                    .outline()
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(8.))
                    .text_size(px(12.))
                    .child(TYPES[selected])
                    .child(icon("x", 13.)),
                )
            })
    }

    pub(crate) fn review_panel(&self, cx: &Context<Self>) -> (Div, usize) {
        let c = self.colors();
        let Some(doc) = self.doc() else {
            return (div(), 0);
        };
        let structure = Threads::new(&doc.info.annotations);
        let mut panel = col().flex_none();
        let mut seen = HashSet::new();
        let mut shown = 0_usize;
        let note_icons = doc.note_icons();
        // A reply whose parent is missing is still reachable.
        for &root in structure
            .items
            .iter()
            .filter(|a| a.is_comment())
            .chain(&structure.items)
        {
            if seen.contains(&key(root)) {
                continue;
            }
            let lines = structure.branch(root, &mut seen);
            if self.review.kind != 0 && kind(root) != self.review.kind {
                continue;
            }
            if self.review.current && !lines.iter().any(|(a, _)| a.page == self.page()) {
                continue;
            }
            let mut thread = col().flex_none().py(px(5.));
            for (a, depth) in lines {
                shown += 1;
                thread = thread.child(self.comment_row(
                    a,
                    depth,
                    key(root),
                    doc,
                    note_icons.get(&key(a)).copied(),
                    cx,
                ));
            }
            panel = panel
                .child(thread)
                .child(div().mx(px(5.)).h(px(1.)).bg(c.line));
        }
        if shown == 0 {
            let (title, hint) = if structure.items.is_empty() {
                (
                    "No comments yet",
                    if doc.allows_annotation() {
                        "Choose Add note, then click on the page."
                    } else {
                        "This PDF doesn’t allow comments."
                    },
                )
            } else {
                (
                    "No matching comments",
                    "Try a different page or comment type.",
                )
            };
            panel = panel.child(
                col()
                    .items_center()
                    .text_center()
                    .px(px(16.))
                    .pt(px(32.))
                    .gap(px(6.))
                    .text_color(c.muted)
                    .child(icon("message-square", 22.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.fg)
                            .child(title),
                    )
                    .child(div().text_size(px(12.)).child(hint)),
            );
        }
        (panel, shown)
    }

    fn comment_row(
        &self,
        a: &Annotation,
        depth: usize,
        root: Key,
        doc: &Document,
        note_icon: Option<baya_pdf_engine::NoteIcon>,
        cx: &Context<Self>,
    ) -> Div {
        let c = self.colors();
        let can_annotate = doc.allows_annotation();
        let (label, symbol) = comment_title(a, depth > 0);
        let symbol = note_icon
            .filter(|_| depth == 0)
            .map_or(symbol, markup::note_glyph);
        let row_key = key(a);
        let page = a.page + 1;
        let author = a.author.as_deref().filter(|name| !name.trim().is_empty());
        let content = a
            .contents
            .as_deref()
            .filter(|t| !t.trim().is_empty() && !drawn_signature(a));
        let excerpt = self.excerpt(a);
        let mut description = format!("{label} on page {page}");
        for detail in [author, content, excerpt.as_deref()].into_iter().flatten() {
            description.push_str(", ");
            description.push_str(detail);
        }
        if a.locked {
            description.push_str(", locked");
        }
        let color = a
            .color
            .map(|rgb| gpui::rgb(crate::color::color_number(rgb.map(f64::from))))
            .unwrap_or(c.muted);
        let mut title = row()
            .gap(px(6.))
            .h(px(28.))
            .child(
                row()
                    .flex_none()
                    .size(px(26.))
                    .justify_center()
                    .squircle(
                        ui::surface::CONTROL,
                        c.bg.blend(color.alpha(if self.prefs.dark { 0.24 } else { 0.14 })),
                    )
                    .child(icon(symbol, 15.).text_color(
                        color.blend(c.fg.alpha(if self.prefs.dark { 0.5 } else { 0.38 })),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(c.muted)
                    .child(format!("p. {page}")),
            );
        let change = CommentTarget::for_row(doc, a);
        if a.locked {
            title = title.child(
                button("unlock-comment", "Unlock", change.lock_command(), cx)
                    .size(px(28.))
                    .text_color(c.muted)
                    .enabled(can_annotate)
                    .tip(if can_annotate { "Unlock" } else { "Locked" })
                    .child(icon("lock", 14.)),
            );
        }
        if can_annotate {
            title = title.child(comment_menu(a, change, cx));
        }
        let body = col()
            .pl(px(32.))
            .pr(px(2.))
            .gap(px(2.))
            .when_some(content, |s, text| {
                s.child(div().w_full().child(text.to_owned()))
            })
            .when_some(excerpt, |s, text| {
                s.child(
                    div()
                        .w_full()
                        .when(content.is_some(), |s| {
                            s.text_size(px(12.)).text_color(c.muted)
                        })
                        .child(text),
                )
            })
            .when(author.is_some() || (can_annotate && !a.fill_sign), |s| {
                s.child(
                    row()
                        .h(px(28.))
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .gap(px(4.))
                        .child(div().flex_1().min_w_0().when_some(author, |s, name| {
                            let name = SharedString::from(name.to_owned());
                            s.child(
                                div()
                                    .id("byline")
                                    .truncate()
                                    .child(name.clone())
                                    .tooltip(move |_, cx| ui::tooltip(name.clone(), cx)),
                            )
                        }))
                        .when(can_annotate && !a.fill_sign, |r| {
                            r.child(
                                button(
                                    "reply",
                                    "Reply",
                                    Command::Ask(Form::Reply(a.page, a.index)),
                                    cx,
                                )
                                .h(px(28.))
                                .px(px(5.))
                                .gap(px(5.))
                                .text_color(c.muted)
                                .child(icon("reply", 13.))
                                .child("Reply"),
                            )
                        }),
                )
            });
        div()
            .ml(px(depth.min(3) as f32 * 12.))
            .when(depth > 0, |s| {
                s.border_l_2().border_color(c.line).pl(px(4.))
            })
            .child(
                ui::active(
                    bind(
                        format!("comment-{}-{}", a.page, a.index),
                        description,
                        Command::SelectComment(root.0, root.1),
                        cx,
                    ),
                    self.markup.selected_comment(self.doc(), self.page()) == Some(row_key),
                    c,
                )
                .debug_selector(move || format!("comment-{}-{}", row_key.0, row_key.1))
                .w_full()
                .px(px(5.))
                .py(px(4.))
                .child(col().w_full().gap(px(3.)).child(title).child(body)),
            )
    }
}

const TYPES: [&str; 5] = [
    "All types",
    "Notes",
    "Text marks",
    "Drawings",
    "Fill & sign",
];

fn comment_title(a: &Annotation, reply: bool) -> (&str, &'static str) {
    if reply {
        return ("Reply", "corner-down-right");
    }
    if drawn_signature(a) {
        return ("Signature", Tool::Sign.icon());
    }
    if a.fill_sign {
        return ("Fill & sign", Tool::Sign.icon());
    }
    let label = match baya_pdf_engine::comment_kind(a) {
        "Sticky Note" => "Sticky note",
        "Text Box" => "Text box",
        other => other,
    };
    let symbol = match a.subtype.as_str() {
        "Text" => Tool::Note.icon(),
        "FreeText" => Tool::Text.icon(),
        "Highlight" => Tool::Highlight.icon(),
        "Underline" => Tool::Underline.icon(),
        "StrikeOut" => "strikethrough",
        "Squiggly" => "spline",
        "Square" => Tool::Box.icon(),
        "Circle" => "circle",
        "Ink" => Tool::Pen.icon(),
        "Stamp" => "stamp",
        "FileAttachment" => "paperclip",
        _ => "message-square",
    };
    (label, symbol)
}

fn menu_button(id: &'static str, symbol: &'static str, tip: &'static str, size: f32) -> MenuButton {
    MenuButton::new(id)
        .debug_selector(|| id.to_owned())
        .ghost()
        .size(px(size))
        .p_0()
        .tooltip(tip)
        .child(icon(symbol, 16.))
        // DropdownMenu opens on mouse-down. Expose a press action to accessibility
        // clients and keep the click from also jumping to the annotation's page.
        .on_click(|_, _, cx| cx.stop_propagation())
}

fn comment_menu(
    a: &Annotation,
    change: CommentTarget,
    cx: &Context<Editor>,
) -> impl IntoElement + use<> {
    let editor = cx.weak_entity();
    let (page, index) = key(a);
    let edit = !a.fill_sign && !a.locked;
    let format = markup::editable_tool(a).is_some();
    menu_button("comment-actions", "ellipsis", "More actions", 28.).dropdown_menu_with_anchor(
        Anchor::TopRight,
        move |menu, _, _| {
            let item = |label, symbol, command: Command| {
                let editor = editor.clone();
                PopupMenuItem::new(label)
                    .icon(icon(symbol, 15.))
                    .on_click(move |_, w, cx| {
                        _ = editor.update(cx, |s, cx| s.dispatch(command.clone(), w, cx));
                    })
            };
            let menu = menu.accessibility_label("Comment actions").min_w(px(172.));
            if change.locked {
                return menu.item(item("Unlock", "lock-open", change.lock_command()));
            }
            menu.when(edit, |m| {
                m.item(item("Edit comment", "pencil", Command::EditComment(change)))
            })
            .when(format, |m| {
                m.item(item(
                    "Format annotation",
                    "sliders-horizontal",
                    Command::FormatMark(page, index),
                ))
            })
            .item(item("Lock", "lock", change.lock_command()))
            .separator()
            .item(item("Delete comment", "trash", Command::RemoveNote(change)).danger())
        },
    )
}
