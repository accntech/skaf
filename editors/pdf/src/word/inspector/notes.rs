use super::*;
use gpui_base::ElementExt as _;
use skaf_docs::{
    doc::{
        SectionProps, StoryRef,
        para::NoteKind,
        section::{NoteOptions, NotePos, NoteRestart, NumFormat},
    },
    layout::DocLayout,
};
use ui::surface::SurfaceExt as _;

#[derive(Default)]
pub(crate) struct NoteSettings {
    open: bool,
    kind: NoteKind,
    section: bool,
}

const NOTE_OPTIONS: &str = "references.noteOptions";

fn kind_name(kind: NoteKind) -> &'static str {
    match kind {
        NoteKind::Footnote => "Footnote",
        NoteKind::Endnote => "Endnote",
    }
}

fn placement(pos: NotePos) -> &'static str {
    match pos {
        NotePos::PageBottom => "Bottom of this page",
        NotePos::BeneathText => "Below this page’s text",
        NotePos::SectEnd => "End of this section",
        NotePos::DocEnd => "End of the document",
    }
}

fn restart_label(restart: NoteRestart) -> &'static str {
    match restart {
        NoteRestart::Continuous => "Continuous",
        NoteRestart::EachSect => "Each section",
        NoteRestart::EachPage => "Each page",
    }
}

fn number_sample(format: NumFormat) -> String {
    let first = format.format(1);
    if first.is_empty() {
        return "No number".into();
    }
    format!("{first}, {}, {}", format.format(2), format.format(3))
}

fn section_at<'a>(sections: &[(usize, &'a SectionProps)], at: &Pos) -> Option<&'a SectionProps> {
    let block = *at.path.0.first()? as usize;
    sections
        .iter()
        .find(|(end, _)| *end >= block)
        .map(|&(_, sect)| sect)
}

fn reveal_note_entry(row: Div, scroll: &ScrollHandle, id: u32, selected: bool) -> Div {
    struct ActiveViewport(Option<Pixels>);

    let scroll = scroll.clone();
    row.on_prepaint(move |bounds, w, _| {
        let viewport = scroll.bounds();
        let height = (selected && !viewport.is_empty()).then_some(viewport.size.height);
        let changed = w.with_global_id(
            ElementId::from(("word-note-reveal", id as usize)),
            |key, w| {
                w.with_element_state(key, |previous: Option<ActiveViewport>, _| {
                    (
                        previous.and_then(|state| state.0) != height,
                        ActiveViewport(height),
                    )
                })
            },
        );
        if height.is_none() || !changed {
            return;
        }
        let offset = scroll.offset();
        // Move just enough to show both edges, or align the top of an oversized row.
        let top = viewport.top() - bounds.top();
        let bottom = viewport.bottom() - bounds.bottom();
        let adjustment = bottom.min(px(0.)).max(top);
        let target_y = (offset.y + adjustment).clamp(-scroll.max_offset().y, px(0.));
        if target_y != offset.y {
            let scroll = scroll.clone();
            w.on_next_frame(move |w, _| {
                if scroll.offset() == offset {
                    scroll.set_offset(point(offset.x, target_y));
                    w.refresh();
                }
            });
        }
    })
}

impl Editor {
    pub(super) fn word_notes_panel(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        c: ui::Colors,
        cx: &Context<Self>,
    ) -> Div {
        let doc = &tab.session.doc;
        let entries = super::super::notes::entries(tab, layout);
        let active = super::super::notes::active(tab);
        let in_body = tab.session.sel.focus.story == StoryRef::Body;
        let sections = doc.sections();
        let defaults = SectionProps::default();
        let (_, at) = tab.session.sel.ordered();
        let insert_section = section_at(&sections, &at).unwrap_or(&defaults);
        let accent = FileFormat::Docs.color(c);
        let insert = |selector, id, label, pos| {
            self.word_note_insert_button(selector, id, label, placement(pos), c, cx)
        };
        let block = col()
            .gap(px(6.))
            .child(insert(
                "word-insert-footnote",
                "references.footnote",
                "Insert footnote",
                doc.note_options(insert_section, false).pos,
            ))
            .child(insert(
                "word-insert-endnote",
                "references.endnote",
                "Insert endnote",
                doc.note_options(insert_section, true).pos,
            ))
            .when(
                !in_body && active.is_none() && !tab.storage.read_only(),
                |panel| {
                    panel.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child("Place the cursor in the document body to insert a note."),
                    )
                },
            )
            .when(!entries.is_empty(), |panel| {
                panel.child(
                    col()
                        .mt(px(10.))
                        .pt(px(12.))
                        .gap(px(4.))
                        .border_t_1()
                        .border_color(c.line)
                        .child(
                            div()
                                .mb(px(2.))
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.muted)
                                .child("In this document"),
                        )
                        .children(entries.into_iter().map(|entry| {
                            let id = entry.id;
                            let selected = active == Some(id);
                            let detail = if selected {
                                c.fg.blend(accent.alpha(0.22))
                            } else {
                                c.muted
                            };
                            let kind = kind_name(entry.kind);
                            let label = if entry.number.is_empty() {
                                kind.into()
                            } else {
                                format!("{kind} {}", entry.number)
                            };
                            let page = format!("Page {}", entry.page + 1);
                            let excerpt = if entry.excerpt.is_empty() {
                                "Empty note".into()
                            } else {
                                entry.excerpt
                            };
                            let accessible = format!("{label}, {page}, {excerpt}");
                            let button = action_button(
                                ("word-note-entry", id as usize),
                                accessible,
                                cx.listener(move |this, _, w, cx| this.go_to_word_note(id, w, cx)),
                            )
                            .debug_selector(move || format!("word-note-entry-{id}"))
                            .reveal_on_focus(&tab.inspector_scroll)
                            .selected(selected)
                            .w_full()
                            .h(px(48.))
                            .px(px(8.))
                            .when(selected, |entry| {
                                entry.child(div().absolute().inset(px(1.)).squircle_frame(
                                    ui::surface::CONTROL,
                                    c.bg.blend(accent.alpha(0.16)),
                                    c.bg.blend(accent.alpha(0.35)),
                                ))
                            })
                            .child(
                                col()
                                    .w_full()
                                    .min_w_0()
                                    .line_height(px(16.))
                                    .child(
                                        row()
                                            .gap(px(8.))
                                            .justify_between()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c.fg)
                                                    .child(label),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(11.))
                                                    .text_color(detail)
                                                    .child(page),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.))
                                            .text_color(detail)
                                            .child(excerpt),
                                    ),
                            );
                            let row = col().child(button).when(selected, |row| {
                                row.child(
                                    action_button(
                                        "word-note-back-to-reference",
                                        "Back to reference",
                                        cx.listener(|this, _, w, cx| {
                                            this.back_to_word_reference(w, cx)
                                        }),
                                    )
                                    .reveal_on_focus(&tab.inspector_scroll)
                                    .w_full()
                                    .h(px(32.))
                                    .px(px(8.))
                                    .gap(px(8.))
                                    .justify_start()
                                    .text_color(accent)
                                    .child(ui::icon("arrow-left", 16.))
                                    .child("Back to reference"),
                                )
                            });
                            reveal_note_entry(row, &tab.inspector_scroll, id, selected)
                        })),
                )
            });
        let settings_section = if tab.note_settings.section && in_body {
            section_at(&sections, &tab.session.sel.focus).unwrap_or(&defaults)
        } else {
            &defaults
        };
        block.child(self.word_note_settings(
            tab,
            doc.note_options(
                settings_section,
                tab.note_settings.kind == NoteKind::Endnote,
            ),
            in_body,
            c,
            cx,
        ))
    }

    fn word_note_insert_button(
        &self,
        selector: &'static str,
        id: &'static str,
        label: &'static str,
        position: &'static str,
        c: ui::Colors,
        cx: &Context<Self>,
    ) -> Button {
        action_button(
            selector,
            format!("{label}, {position}"),
            cx.listener(move |this, _, w, cx| {
                if this.word_note_insert_enabled(id) {
                    this.run_word(id, json!({}), w, cx);
                }
            }),
        )
        .enabled(self.word_note_insert_enabled(id))
        .outline()
        .w_full()
        .h(px(48.))
        .px(px(8.))
        .gap(px(8.))
        .justify_start()
        .child(ui::icon("plus", 16.))
        .child(
            col()
                .min_w_0()
                .line_height(px(16.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(c.muted)
                        .child(position),
                ),
        )
    }

    fn word_note_settings(
        &self,
        tab: &WordTab,
        options: NoteOptions,
        in_body: bool,
        c: ui::Colors,
        cx: &Context<Self>,
    ) -> Div {
        let settings = &tab.note_settings;
        let available = self.word_command_enabled(NOTE_OPTIONS);
        let endnote = settings.kind == NoteKind::Endnote;
        let scope = if settings.section {
            "section"
        } else {
            "document"
        };
        let kind = if endnote { "endnote" } else { "footnote" };
        let change = |key: &str, value: &str| json!({"kind": kind, "scope": scope, (key): value});
        let option = |id, label, value, choices| {
            col()
                .gap(px(2.))
                .child(div().text_size(px(12.)).text_color(c.muted).child(label))
                .child(self.word_choice(id, label, value, NOTE_OPTIONS, choices, cx))
        };
        let positions = if endnote {
            [NotePos::DocEnd, NotePos::SectEnd]
        } else {
            [NotePos::PageBottom, NotePos::BeneathText]
        };
        let scope_label = if tab.session.sel.is_collapsed() {
            "This section"
        } else {
            "Selection’s sections"
        };
        col()
            .mt(px(6.))
            .border_t_1()
            .border_color(c.line)
            .child(
                action_button(
                    "word-note-settings",
                    "Note settings",
                    cx.listener(|this, _, _, cx| {
                        if let Some(tab) = this.word_mut() {
                            tab.note_settings.open = !tab.note_settings.open;
                            cx.notify();
                        }
                    }),
                )
                .enabled(available)
                .expanded(settings.open)
                .w_full()
                .h(px(36.))
                .px(px(8.))
                .justify_between()
                .text_color(c.muted)
                .child("Note settings…")
                .child(ui::icon(
                    if settings.open {
                        "chevron-up"
                    } else {
                        "chevron-down"
                    },
                    13.,
                )),
            )
            .when(settings.open && available, |panel| {
                panel.child(
                    col()
                        .gap(px(8.))
                        .child(
                            row().gap(px(4.)).children(
                                [
                                    ("Footnotes", NoteKind::Footnote),
                                    ("Endnotes", NoteKind::Endnote),
                                ]
                                .map(|(label, kind)| {
                                    action_button(
                                        (ElementId::from("word-note-settings-kind"), label),
                                        label,
                                        cx.listener(move |this, _, _, cx| {
                                            if let Some(tab) = this.word_mut() {
                                                tab.note_settings.kind = kind;
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .selected(settings.kind == kind)
                                    .h(px(32.))
                                    .px(px(8.))
                                    .child(label)
                                }),
                            ),
                        )
                        .child(
                            col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(c.muted)
                                        .child("Apply to"),
                                )
                                .child(row().flex_wrap().gap(px(4.)).children(
                                    [("Whole document", false), (scope_label, true)].map(
                                        |(label, section)| {
                                            action_button(
                                                ("word-note-settings-scope", section as usize),
                                                label,
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(tab) = this.word_mut() {
                                                        tab.note_settings.section = section;
                                                        cx.notify();
                                                    }
                                                }),
                                            )
                                            .selected(settings.section == section)
                                            .h(px(32.))
                                            .px(px(8.))
                                            .child(label)
                                        },
                                    ),
                                )),
                        )
                        .when(settings.section && !in_body, |options| {
                            options.child(div().text_size(px(12.)).text_color(c.muted).child(
                                "Place the cursor in the document body to change section settings.",
                            ))
                        })
                        .when(!settings.section || in_body, |settings| {
                            settings
                                .child(option(
                                    "word-note-placement",
                                    "Placement",
                                    placement(options.pos).into(),
                                    positions
                                        .into_iter()
                                        .map(|pos| {
                                            (
                                                placement(pos).into(),
                                                change("pos", pos.ooxml()),
                                                pos == options.pos,
                                            )
                                        })
                                        .collect(),
                                ))
                                .child(option(
                                    "word-note-number-format",
                                    "Number format",
                                    number_sample(options.num_fmt),
                                    [
                                        NumFormat::Decimal,
                                        NumFormat::LowerRoman,
                                        NumFormat::UpperRoman,
                                        NumFormat::LowerLetter,
                                        NumFormat::UpperLetter,
                                    ]
                                    .into_iter()
                                    .map(|format| {
                                        (
                                            number_sample(format),
                                            change("numFmt", format.ooxml()),
                                            format == options.num_fmt,
                                        )
                                    })
                                    .collect(),
                                ))
                                .child(option(
                                    "word-note-restart",
                                    "Restart numbering",
                                    restart_label(options.num_restart).into(),
                                    [
                                        NoteRestart::Continuous,
                                        NoteRestart::EachSect,
                                        NoteRestart::EachPage,
                                    ]
                                    .into_iter()
                                    .filter(|&restart| restart != NoteRestart::EachPage || !endnote)
                                    .map(|restart| {
                                        (
                                            restart_label(restart).into(),
                                            change("numRestart", restart.ooxml()),
                                            restart == options.num_restart,
                                        )
                                    })
                                    .collect(),
                                ))
                        }),
                )
            })
    }
}
