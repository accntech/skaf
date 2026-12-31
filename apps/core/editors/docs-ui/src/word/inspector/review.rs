//! Tracked changes and local threaded comments in the Docs inspector.
use super::formatting::word_choice_button;
use super::*;
use ::ui::surface::{self, SurfaceExt as _};
use gpui_component::input::Textarea;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{ActiveTheme as _, ElementExt as _};
use skaf_docs::doc::{Pos, StoryRef};
use skaf_docs::layout::DocLayout;
use skaf_docs::{
    ChangeSummary, change_summary, comment_anchor_ranges, comment_list, comment_range_at_caret,
    discussion_root, local_display_date,
};
use std::collections::{BTreeMap, HashSet};

pub(in crate::word) use crate::state::CommentFilter;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MarkupMode {
    All,
    Simple,
    None,
}

impl MarkupMode {
    fn current(session: &WordSession) -> Self {
        if !session.view.show_markup {
            Self::None
        } else if !session.prefs.markup.formatting {
            Self::Simple
        } else {
            Self::All
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All markup",
            Self::Simple => "Simple markup",
            Self::None => "No markup",
        }
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub(in crate::word) fn format_date(raw: &str) -> String {
    let local = local_display_date(raw);
    let trimmed = local.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let (date_part, time_part) = trimmed
        .split_once('T')
        .map_or((trimmed, ""), |(d, rest)| (d, rest.get(..5).unwrap_or("")));
    let mut parts = date_part.split('-');
    let (_year, month, day) = (parts.next(), parts.next(), parts.next());
    let short_date = match (
        month.and_then(|m| m.parse::<usize>().ok()),
        day.and_then(|d| d.parse::<u32>().ok()),
    ) {
        (Some(m @ 1..=12), Some(d)) => format!("{} {d}", MONTHS[m - 1]),
        _ => return trimmed.chars().take(16).collect(),
    };
    if time_part.len() == 5 && time_part.as_bytes()[2] == b':' {
        format!("{short_date}, {time_part}")
    } else {
        short_date
    }
}

fn truncate_chars(text: &str, max: usize) -> (String, bool) {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max).collect();
    let truncated = chars.next().is_some();
    (head, truncated)
}

fn review_section<Editor: crate::Host>(
    tab: &WordTab,
    id: &'static str,
    title: &'static str,
    badge: Option<String>,
    body: Div,
    c: ::ui::Colors,
    cx: &Context<Editor>,
) -> Div {
    let expanded = !tab.collapsed_groups.contains(id);
    let header = action_button(
        id,
        title,
        cx.listener(move |editor, _, _, cx| {
            if let Some(tab) = editor.word_mut() {
                if !tab.collapsed_groups.remove(id) {
                    tab.collapsed_groups.insert(id);
                }
                cx.notify();
            }
        }),
    )
    .reveal_on_focus(&tab.inspector_scroll)
    .disclosure(expanded, title);
    col()
        .flex_none()
        .text_size(px(13.))
        .child(
            row()
                .justify_between()
                .gap(px(6.))
                .when(badge.is_some(), |r| r.pr(px(6.)))
                .child(header)
                .when_some(badge, |r, text| {
                    r.child(
                        div()
                            .flex_none()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded(px(999.))
                            .bg(c.tint)
                            .text_size(px(11.))
                            .text_color(c.muted)
                            .child(text),
                    )
                }),
        )
        .child(::ui::collapsible(
            id,
            expanded,
            div().pt(px(4.)).child(body.px(px(6.))),
        ))
}

fn reveal_requested_comment(
    card: Stateful<Div>,
    scroll: &ScrollHandle,
    focus: &FocusHandle,
) -> Stateful<Div> {
    let scroll = scroll.clone();
    let focus = focus.clone();
    card.on_prepaint(move |bounds, w, _| {
        let viewport = scroll.bounds();
        if viewport.is_empty() || !focus.is_focused(w) {
            return;
        }
        let request = (focus.clone(), viewport.size.height);
        let changed = w.with_global_id("word-reveal-comment".into(), |key, w| {
            w.with_element_state(key, |previous: Option<(FocusHandle, Pixels)>, _| {
                (previous.as_ref() != Some(&request), request)
            })
        });
        if !changed {
            return;
        }
        let offset = scroll.offset();
        let top = viewport.top() - bounds.top();
        let bottom = viewport.bottom() - bounds.bottom();
        let adjustment = if bounds.size.height > viewport.size.height {
            top
        } else {
            bottom.min(px(0.)).max(top)
        };
        let target = (offset.y + adjustment).clamp(-scroll.max_offset().y, px(0.));
        if target != offset.y {
            let scroll = scroll.clone();
            let focus = focus.clone();
            w.on_next_frame(move |w, _| {
                if focus.is_focused(w) && scroll.offset() == offset {
                    scroll.set_offset(point(offset.x, target));
                    w.refresh();
                }
            });
        }
    })
}

pub(in crate::word) trait WordInspectorReviewExt: crate::Host {
    fn open_word_comment(&mut self, id: u32, w: &mut Window, cx: &mut Context<Self>) {
        let Some(comment) = self
            .word()
            .and_then(|tab| tab.session.doc.comments.get(&id))
        else {
            return;
        };
        let filter = if comment.resolved {
            CommentFilter::Resolved
        } else {
            CommentFilter::Open
        };
        self.dispatch(Command::Word(Action::Panel(DocsPanel::Review)), w, cx);
        let Some(tab) = self.word_mut() else { return };
        let focus = cx.focus_handle();
        tab.collapsed_groups.remove("word-review-comments");
        tab.review_ui.review_filter = filter;
        tab.review_ui.requested_comment = Some((id, focus.clone()));
        w.focus(&focus, cx);
        cx.notify();
    }

    fn submit_word_comment(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        if tab.storage.read_only() {
            return;
        }
        let input = tab.review_ui.inspector_comment.clone();
        let count = tab.session.doc.comments.len();
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.run_word("review.newComment", json!({"text": text}), w, cx);
        if let Some(tab) = self.word_mut()
            && tab.session.doc.comments.len() > count
        {
            tab.review_ui.review_filter = CommentFilter::Open;
            tab.review_ui.requested_comment = None;
            input.update(cx, |state, cx| state.set_value("", w, cx));
        }
    }

    fn begin_word_comment_edit(&mut self, id: u32, w: &mut Window, cx: &mut Context<Self>) {
        let active_doc = self.active_word();
        let Some(tab) = self.word_mut().filter(|tab| !tab.storage.read_only()) else {
            return;
        };
        let Some(comment) = tab.session.doc.comments.get(&id) else {
            return;
        };
        let key = (id, comment.part);
        tab.review_ui.reply_drafts.clear();
        tab.review_ui
            .edit_drafts
            .retain(|existing, _| existing == &key);
        let input = tab.review_ui.edit_drafts.entry(key).or_insert_with(|| {
            let existing = tab.session.doc.plain_text(StoryRef::part(key.1));
            let state = cx.new(|cx| {
                let mut state = InputState::new(w, cx).placeholder("Edit comment…");
                state.set_value(existing, w, cx);
                state
            });
            cx.subscribe_in(&state, w, move |this, _, event, w, cx| match event {
                InputEvent::PressEnter { .. } => this.submit_word_edit(active_doc, id, key, w, cx),
                InputEvent::Focus | InputEvent::Blur | InputEvent::Change => cx.notify(),
            })
            .detach();
            state
        });
        w.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn word_review_panel(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors();
        let (total_changes, active_change) = change_summary(&tab.session);
        let open_comments = tab
            .session
            .doc
            .comments
            .values()
            .filter(|note| note.parent.is_none() && !note.resolved)
            .count();
        let changes_badge = match total_changes {
            0 => None,
            1 => Some("1 change".to_owned()),
            n => Some(format!("{n} changes")),
        };
        let comments_badge = (open_comments > 0).then(|| format!("{open_comments} open"));

        let tracked_changes =
            self.word_tracked_changes_section(tab, total_changes, active_change.as_ref(), c, cx);
        let comments = self.word_comments_section(tab, layout, c, window, cx);
        crate::ui::section_list()
            .text_size(px(13.))
            .child(review_section(
                tab,
                "word-review-changes",
                "Tracked changes",
                changes_badge,
                tracked_changes,
                c,
                cx,
            ))
            .child(review_section(
                tab,
                "word-review-comments",
                "Comments",
                comments_badge,
                comments,
                c,
                cx,
            ))
    }
}
impl<T: crate::Host> WordInspectorReviewExt for T {}

trait WordInspectorReviewLocal: crate::Host {
    fn submit_word_reply(
        &mut self,
        active_doc: Option<WordId>,
        root_id: u32,
        key: (u32, u32),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_word() != active_doc {
            return;
        }
        let Some(tab) = self.word() else { return };
        let Some(input) = tab.review_ui.reply_drafts.get(&key) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            w.focus(&input.focus_handle(cx), cx);
            return;
        }
        let count = tab.session.doc.comments.len();
        self.run_word("review.reply", json!({"id": root_id, "text": text}), w, cx);
        if let Some(tab) = self.word_mut()
            && tab.session.doc.comments.len() > count
        {
            tab.review_ui.reply_drafts.remove(&key);
        }
    }

    fn submit_word_edit(
        &mut self,
        active_doc: Option<WordId>,
        id: u32,
        key: (u32, u32),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_word() != active_doc {
            return;
        }
        let Some(tab) = self.word() else { return };
        let Some(input) = tab.review_ui.edit_drafts.get(&key) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        if text.trim().is_empty() {
            w.focus(&input.focus_handle(cx), cx);
            return;
        }
        self.run_word("review.editComment", json!({"id": id, "text": text}), w, cx);
        if let Some(tab) = self.word_mut()
            && tab.session.doc.plain_text(StoryRef::part(key.1)) == text
        {
            tab.review_ui.edit_drafts.remove(&key);
        }
    }

    fn prune_word_review_drafts(&mut self) {
        let Some(tab) = self.word_mut() else { return };
        let comments = &tab.session.doc.comments;
        tab.review_ui.reply_drafts.retain(|(id, part), _| {
            comments
                .get(id)
                .is_some_and(|c| c.part == *part && !c.resolved)
        });
        tab.review_ui
            .edit_drafts
            .retain(|(id, part), _| comments.get(id).is_some_and(|c| c.part == *part));
        tab.review_ui
            .expanded_comments
            .retain(|id| comments.contains_key(id));
    }

    fn sync_comment_filter_to_caret(&mut self) {
        let Some(tab) = self.word_mut() else { return };
        tab.review_ui.requested_comment = None;
        if let Some(id) = comment_range_at_caret(&tab.session) {
            let root = discussion_root(&tab.session.doc, id);
            if let Some(comment) = tab.session.doc.comments.get(&root) {
                tab.review_ui.review_filter = if comment.resolved {
                    CommentFilter::Resolved
                } else {
                    CommentFilter::Open
                };
            }
        }
    }

    fn jump_to_comment(&mut self, start: Pos, end: Pos, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        tab.review_ui.requested_comment = None;
        let page = tab
            .session
            .layout()
            .caret_on(&start, 0)
            .map(|caret| caret.page);
        tab.session
            .set_selection(skaf_docs::Selection::new(start, end));
        if let Some(page) = page {
            tab.session.page_hint = page;
            tab.viewport.view.page = page;
        }
        tab.viewport.reveal = Some(stack::Reveal::Caret);
        cx.notify();
    }

    fn word_tracked_changes_section(
        &self,
        tab: &WordTab,
        total_changes: usize,
        active_change: Option<&(usize, ChangeSummary)>,
        c: ::ui::Colors,
        cx: &Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let tracking = session.doc.settings.track_changes;
        let read_only = tab.storage.read_only();
        let active_doc = self.active_word();
        let has_changes = total_changes > 0;
        let can_decide = has_changes && !read_only;
        let markup_mode = MarkupMode::current(session);

        let editor = cx.weak_entity();
        let markup_menu =
            word_choice_button("word-markup-mode", "Markup view", markup_mode.label())
                .w_full()
                .reveal_on_focus(&tab.inspector_scroll)
                .tip("Choose how tracked changes appear")
                .choice_menu(move |mut menu, _, _| {
                    menu = menu.accessibility_label("Markup view").min_w(px(150.));
                    for mode in [MarkupMode::All, MarkupMode::Simple, MarkupMode::None] {
                        let editor = editor.clone();
                        menu = menu.item(
                            PopupMenuItem::new(mode.label())
                                .checked(markup_mode == mode)
                                .on_click(move |_, w, cx| {
                                    _ = editor.update(cx, |this, cx| match mode {
                                        MarkupMode::All => {
                                            this.run_word(
                                                "review.markup",
                                                json!({"value": "allMarkup"}),
                                                w,
                                                cx,
                                            );
                                            this.run_word(
                                                "review.trackingOptions",
                                                json!({
                                                    "insertionsDeletions": true,
                                                    "formatting": true,
                                                    "comments": true
                                                }),
                                                w,
                                                cx,
                                            );
                                        }
                                        MarkupMode::Simple => {
                                            this.run_word(
                                                "review.markup",
                                                json!({"value": "allMarkup"}),
                                                w,
                                                cx,
                                            );
                                            this.run_word(
                                                "review.trackingOptions",
                                                json!({
                                                    "insertionsDeletions": true,
                                                    "formatting": false,
                                                    "comments": true
                                                }),
                                                w,
                                                cx,
                                            );
                                        }
                                        MarkupMode::None => {
                                            this.run_word(
                                                "review.markup",
                                                json!({"value": "noMarkup"}),
                                                w,
                                                cx,
                                            );
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                });

        let track_toggle = action_button(
            "word-track-changes",
            if tracking {
                "Track changes, on"
            } else {
                "Track changes, off"
            },
            cx.listener(|this, _, w, cx| {
                this.run_word("review.trackChanges", json!({}), w, cx);
            }),
        )
        .enabled(tab.command_enabled("review.trackChanges"))
        .reveal_on_focus(&tab.inspector_scroll)
        .outline()
        .selected(tracking)
        .w_full()
        .h(px(32.))
        .px(px(10.))
        .justify_between()
        .child(
            row()
                .gap(px(6.))
                .child(::ui::icon("pen", 13.))
                .child("Track changes"),
        )
        .child(
            row()
                .gap(px(5.))
                .child(
                    div()
                        .size(px(7.))
                        .rounded_full()
                        .when(tracking, |dot| dot.bg(c.accent))
                        .when(!tracking, |dot| dot.border_1().border_color(c.muted)),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(if tracking { c.accent } else { c.muted })
                        .child(if tracking { "On" } else { "Off" }),
                ),
        )
        .tip(if tracking {
            "Recording changes (click to pause)"
        } else {
            "Record edits as tracked changes"
        });

        let markup_row = row()
            .justify_between()
            .gap(px(8.))
            .child(div().text_size(px(12.)).text_color(c.muted).child("Markup"))
            .child(div().flex_1().min_w_0().child(markup_menu));

        let change_card =
            self.word_active_change_card(tab, total_changes, active_change, can_decide, c, cx);

        let bulk_section = if !can_decide {
            None
        } else if let Some(accept) = tab.review_ui.confirm_bulk_changes {
            let prompt = match (accept, total_changes) {
                (true, 1) => "Accept 1 change?".to_owned(),
                (true, n) => format!("Accept all {n} changes?"),
                (false, 1) => "Reject 1 change?".to_owned(),
                (false, n) => format!("Reject all {n} changes?"),
            };
            let cmd = if accept {
                "review.acceptAll"
            } else {
                "review.rejectAll"
            };
            let confirm_btn = action_button(
                "word-bulk-confirm",
                if accept { "Accept all" } else { "Reject all" },
                cx.listener(move |this, _, w, cx| {
                    if this.active_word() != active_doc {
                        return;
                    }
                    if let Some(tab) = this.word_mut() {
                        tab.review_ui.confirm_bulk_changes = None;
                    }
                    this.run_word(cmd, json!({}), w, cx);
                }),
            )
            .reveal_on_focus(&tab.inspector_scroll)
            .h(px(28.))
            .px(px(10.))
            .text_size(px(12.))
            .child(if accept { "Accept all" } else { "Reject all" });
            let confirm_btn = if accept {
                confirm_btn.primary()
            } else {
                confirm_btn.danger()
            };
            Some(
                col()
                    .pt(px(2.))
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(prompt),
                    )
                    .child(
                        row()
                            .gap(px(6.))
                            .child(confirm_btn.flex_1().min_w_0())
                            .child(
                                action_button(
                                    "word-bulk-cancel",
                                    "Cancel",
                                    cx.listener(move |this, _, _, cx| {
                                        if this.active_word() == active_doc
                                            && let Some(tab) = this.word_mut()
                                        {
                                            tab.review_ui.confirm_bulk_changes = None;
                                            cx.notify();
                                        }
                                    }),
                                )
                                .reveal_on_focus(&tab.inspector_scroll)
                                .outline()
                                .h(px(28.))
                                .px(px(10.))
                                .text_size(px(12.))
                                .child("Cancel"),
                            ),
                    ),
            )
        } else {
            Some(
                row()
                    .pt(px(2.))
                    .justify_between()
                    .gap(px(4.))
                    .child(
                        action_button(
                            "word-accept-all",
                            "Accept all changes",
                            cx.listener(move |this, _, _, cx| {
                                if this.active_word() == active_doc
                                    && let Some(tab) = this.word_mut()
                                {
                                    tab.review_ui.confirm_bulk_changes = Some(true);
                                    cx.notify();
                                }
                            }),
                        )
                        .reveal_on_focus(&tab.inspector_scroll)
                        .h(px(26.))
                        .px(px(8.))
                        .text_size(px(11.5))
                        .text_color(c.muted)
                        .child("Accept all"),
                    )
                    .child(
                        action_button(
                            "word-reject-all",
                            "Reject all changes",
                            cx.listener(move |this, _, _, cx| {
                                if this.active_word() == active_doc
                                    && let Some(tab) = this.word_mut()
                                {
                                    tab.review_ui.confirm_bulk_changes = Some(false);
                                    cx.notify();
                                }
                            }),
                        )
                        .reveal_on_focus(&tab.inspector_scroll)
                        .danger_on_hover()
                        .h(px(26.))
                        .px(px(8.))
                        .text_size(px(11.5))
                        .text_color(c.muted)
                        .child("Reject all"),
                    ),
            )
        };

        col()
            .gap(px(8.))
            .child(track_toggle)
            .child(markup_row)
            .child(change_card)
            .when_some(bulk_section, |s, bulk| s.child(bulk))
    }

    fn word_active_change_card(
        &self,
        tab: &WordTab,
        total_changes: usize,
        active_change: Option<&(usize, ChangeSummary)>,
        can_decide: bool,
        c: ::ui::Colors,
        cx: &Context<Self>,
    ) -> Div {
        if total_changes == 0 {
            return row()
                .gap(px(6.))
                .px(px(2.))
                .py(px(2.))
                .text_size(px(12.))
                .text_color(c.muted)
                .child(::ui::icon("check", 13.))
                .child("No tracked changes");
        }

        let nav_buttons = row()
            .flex_none()
            .gap(px(4.))
            .child(
                action_button(
                    "word-prev-change",
                    "Previous change",
                    cx.listener(|this, _, w, cx| {
                        this.run_word("review.previousChange", json!({}), w, cx);
                    }),
                )
                .reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .size(px(26.))
                .child(::ui::icon("chevron-left", 13.))
                .tip("Previous change"),
            )
            .child(
                action_button(
                    "word-next-change",
                    "Next change",
                    cx.listener(|this, _, w, cx| {
                        this.run_word("review.nextChange", json!({}), w, cx);
                    }),
                )
                .reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .size(px(26.))
                .child(::ui::icon("chevron-right", 13.))
                .tip("Next change"),
            );

        let card_radius = surface::CONTROL + px(3.);
        let mut card =
            col()
                .relative()
                .gap(px(8.))
                .p(px(9.))
                .squircle_frame(card_radius, c.soft, c.line);

        if let Some((index, summary)) = active_change {
            let meta = if summary.author.is_empty() {
                summary.kind_label.to_owned()
            } else {
                format!("{} · {}", summary.kind_label, summary.author)
            };
            let date = format_date(&summary.date);
            let counter = if date.is_empty() {
                format!("{} of {total_changes}", index + 1)
            } else {
                format!("{} of {total_changes} · {date}", index + 1)
            };
            card = card
                .child(
                    row()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            col()
                                .min_w_0()
                                .flex_1()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(meta),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(c.muted)
                                        .child(counter),
                                ),
                        )
                        .child(nav_buttons),
                )
                .when(
                    !summary.text.is_empty() || summary.placeholder.is_some(),
                    |card| {
                        let is_placeholder = summary.text.is_empty();
                        let snippet = if is_placeholder {
                            summary.placeholder.unwrap_or_default().to_owned()
                        } else {
                            let (head, clipped) = truncate_chars(&summary.text, 84);
                            if clipped { format!("{head}…") } else { head }
                        };
                        let mut preview = div()
                            .min_w_0()
                            .overflow_hidden()
                            .px(px(7.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(c.bg)
                            .border_1()
                            .border_color(c.line)
                            .text_size(px(12.))
                            .child(snippet);
                        if is_placeholder {
                            preview = preview.italic().text_color(c.muted);
                        } else if summary.is_deletion {
                            preview = preview.line_through().text_color(c.danger);
                        } else if summary.is_insertion {
                            preview = preview.underline();
                        }
                        card.child(preview)
                    },
                );
        } else {
            let count_label = if total_changes == 1 {
                "1 change".to_owned()
            } else {
                format!("{total_changes} changes")
            };
            card = card.child(
                row()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        col()
                            .min_w_0()
                            .flex_1()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(count_label),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(c.muted)
                                    .child("Jump to review"),
                            ),
                    )
                    .child(nav_buttons),
            );
        }

        let accept_btn = action_button(
            "word-accept-next",
            "Accept and move to next",
            cx.listener(|this, _, w, cx| {
                if let Some(tab) = this.word_mut() {
                    tab.review_ui.confirm_bulk_changes = None;
                }
                this.run_word("review.acceptAndNext", json!({}), w, cx);
            }),
        )
        .enabled(can_decide)
        .reveal_on_focus(&tab.inspector_scroll)
        .outline()
        .h(px(30.))
        .px(px(10.))
        .flex_1()
        .min_w_0()
        .gap(px(5.))
        .text_size(px(12.))
        .child(::ui::icon("check", 13.))
        .child("Accept")
        .tip("Accept change and move to next");

        let reject_btn = action_button(
            "word-reject-next",
            "Reject and move to next",
            cx.listener(|this, _, w, cx| {
                if let Some(tab) = this.word_mut() {
                    tab.review_ui.confirm_bulk_changes = None;
                }
                this.run_word("review.rejectAndNext", json!({}), w, cx);
            }),
        )
        .enabled(can_decide)
        .reveal_on_focus(&tab.inspector_scroll)
        .outline()
        .danger_on_hover()
        .h(px(30.))
        .px(px(10.))
        .flex_1()
        .min_w_0()
        .gap(px(5.))
        .text_size(px(12.))
        .child(::ui::icon("x", 13.))
        .child("Reject")
        .tip("Reject change and move to next");

        card.child(row().gap(px(6.)).child(accept_btn).child(reject_btn))
    }

    fn word_comments_section(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        c: ::ui::Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let read_only = tab.storage.read_only();
        let active_doc = self.active_word();
        let has_comments = !session.doc.comments.is_empty();
        let ranges = comment_anchor_ranges(session);
        let requested_root = tab.review_ui.requested_comment.as_ref().map(|(id, _)| *id);
        let active_root = tab
            .review_ui
            .requested_comment
            .as_ref()
            .filter(|(_, focus)| focus.is_focused(window))
            .map(|(id, _)| *id)
            .or_else(|| {
                comment_range_at_caret(session).map(|id| discussion_root(&session.doc, id))
            });

        // Group comments into parent threads ordered by document anchor order.
        let mut root_order: Vec<u32> = Vec::new();
        let mut seen_roots: HashSet<u32> = HashSet::new();
        let mut replies_by_root: BTreeMap<u32, Vec<u32>> = BTreeMap::new();

        for (id, _) in comment_list(session) {
            let root = discussion_root(&session.doc, id);
            if seen_roots.insert(root) {
                root_order.push(root);
            }
            if id != root {
                replies_by_root.entry(root).or_default().push(id);
            }
        }
        // Ensure any unanchored or orphaned comment still appears under its root.
        for &id in session.doc.comments.keys() {
            let root = discussion_root(&session.doc, id);
            if seen_roots.insert(root) {
                root_order.push(root);
            }
            if id != root {
                let list = replies_by_root.entry(root).or_default();
                if !list.contains(&id) {
                    list.push(id);
                }
            }
        }

        let open_count = root_order
            .iter()
            .filter(|id| session.doc.comments.get(id).is_some_and(|c| !c.resolved))
            .count();
        let resolved_count = root_order.len().saturating_sub(open_count);

        let filter = tab.review_ui.review_filter;
        let filtered_roots: Vec<u32> = root_order
            .into_iter()
            .filter(|id| {
                session
                    .doc
                    .comments
                    .get(id)
                    .is_some_and(|comment| match filter {
                        CommentFilter::Open => !comment.resolved,
                        CommentFilter::Resolved => comment.resolved,
                    })
            })
            .collect();

        let open_label = if open_count == 0 {
            "Open".to_owned()
        } else {
            format!("Open ({open_count})")
        };
        let resolved_label = if resolved_count == 0 {
            "Resolved".to_owned()
        } else {
            format!("Resolved ({resolved_count})")
        };

        let triggers = [
            (CommentFilter::Open, open_label),
            (CommentFilter::Resolved, resolved_label),
        ]
        .map(|(target, label)| {
            action_button(
                (
                    "word-comment-filter",
                    usize::from(target == CommentFilter::Resolved),
                ),
                label.clone(),
                cx.listener(move |this, _, _, cx| {
                    if this.active_word() == active_doc
                        && let Some(tab) = this.word_mut()
                    {
                        tab.review_ui.review_filter = target;
                        tab.review_ui.requested_comment = None;
                        cx.notify();
                    }
                }),
            )
            .reveal_on_focus(&tab.inspector_scroll)
            .child(div().min_w_0().truncate().child(label))
        });
        let filter_tabs = ::ui::tabs::segmented(
            ("word-comments-filter", active_doc.map_or(0, |id| id.0)),
            "Comment filter",
            usize::from(filter == CommentFilter::Resolved),
            triggers,
            c,
            window,
            cx,
        )
        .w_full();

        let composer = (!read_only).then(|| {
            let draft_non_empty = !tab
                .review_ui
                .inspector_comment
                .read(cx)
                .value()
                .trim()
                .is_empty();
            let author = self.annotation_author();
            let add_btn = action_button(
                "word-new-comment",
                "Add comment",
                cx.listener(|this, _, w, cx| {
                    this.submit_word_comment(w, cx);
                }),
            )
            .reveal_on_focus(&tab.inspector_scroll)
            .h(px(28.))
            .px(px(10.))
            .gap(px(5.))
            .text_size(px(12.))
            .enabled(draft_non_empty)
            .child(::ui::icon("plus", 13.))
            .child("Add comment");
            let add_btn = if draft_non_empty {
                add_btn.primary()
            } else {
                add_btn.outline()
            };

            let composer_focus = tab.review_ui.inspector_comment.read(cx).focus_handle(cx);
            let composer_focused = tab
                .review_ui
                .inspector_comment
                .read(cx)
                .has_selection_focus(window, cx);
            let theme = cx.theme();
            let composer_edge = if composer_focused {
                theme.ring
            } else {
                theme.input
            };
            let composer_ring =
                (composer_focused && theme.focus_ring).then_some(theme.ring.opacity(0.5));
            let composer_box = col()
                .id("review-comment-composer")
                .group("review-comment-composer")
                .relative()
                .w_full()
                .min_w_0()
                .gap(px(4.))
                .p(px(9.))
                .rounded(surface::CONTROL)
                .child(surface::control_background(
                    surface::CONTROL,
                    c.controls,
                    Some("review-comment-composer"),
                ))
                .child(surface::outline(surface::CONTROL, px(1.), composer_edge).inset_0())
                .when_some(composer_ring, |s, color| {
                    let band = px(3.);
                    s.child(surface::outline(surface::CONTROL + band, band, color))
                })
                .child(
                    Textarea::new(&tab.review_ui.inspector_comment)
                        .appearance(false)
                        .aria_label("Comment text")
                        .h(px(44.))
                        .text_size(px(12.5))
                        .line_height(px(17.))
                        .px(px(2.))
                        .py(px(2.)),
                )
                .child(
                    row()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            crate::ui::button(
                                "word-comment-author",
                                format!("Set comment author, currently {author}"),
                                Command::Ask(Form::CommentAuthor),
                                cx,
                            )
                            .reveal_on_focus(&tab.inspector_scroll)
                            .tip("Change comment author")
                            .flex_1()
                            .min_w_0()
                            .justify_start()
                            .h(px(28.))
                            .gap(px(5.))
                            .px(px(2.))
                            .text_size(px(11.5))
                            .text_color(c.muted)
                            .child(::ui::icon("user-round", 13.))
                            .child(div().min_w_0().truncate().child(author.to_owned())),
                        )
                        .child(add_btn),
                );
            ::ui::reveal_focused(
                div()
                    .flex_none()
                    .min_w_0()
                    .p(px(::ui::FIELD_GUTTER))
                    .m(px(-::ui::FIELD_GUTTER))
                    .child(composer_box),
                "word-comment-composer",
                &tab.inspector_scroll,
                composer_focus,
            )
        });

        let nav_utility_row = has_comments.then(|| {
            let show_delete_resolved =
                filter == CommentFilter::Resolved && resolved_count > 0 && !read_only;
            let status = if show_delete_resolved {
                action_button(
                    "word-delete-resolved",
                    "Delete resolved comments",
                    cx.listener(|this, _, w, cx| {
                        this.run_word("review.deleteComment", json!({"resolved": true}), w, cx);
                        this.prune_word_review_drafts();
                    }),
                )
                .reveal_on_focus(&tab.inspector_scroll)
                .danger_on_hover()
                .h(px(26.))
                .px(px(6.))
                .gap(px(4.))
                .text_size(px(12.))
                .child(::ui::icon("trash", 12.))
                .child("Delete resolved")
                .into_any_element()
            } else {
                let count_text = match filtered_roots.len() {
                    1 => "1 thread".to_owned(),
                    n => format!("{n} threads"),
                };
                div()
                    .text_size(px(11.5))
                    .text_color(c.muted)
                    .child(count_text)
                    .into_any_element()
            };
            row().justify_between().gap(px(6.)).child(status).child(
                row()
                    .gap(px(4.))
                    .child(
                        action_button(
                            "word-prev-comment",
                            "Previous comment",
                            cx.listener(|this, _, w, cx| {
                                this.run_word("review.previousComment", json!({}), w, cx);
                                this.sync_comment_filter_to_caret();
                            }),
                        )
                        .reveal_on_focus(&tab.inspector_scroll)
                        .outline()
                        .size(px(26.))
                        .child(::ui::icon("chevron-left", 13.))
                        .tip("Previous comment"),
                    )
                    .child(
                        action_button(
                            "word-next-comment",
                            "Next comment",
                            cx.listener(|this, _, w, cx| {
                                this.run_word("review.nextComment", json!({}), w, cx);
                                this.sync_comment_filter_to_caret();
                            }),
                        )
                        .reveal_on_focus(&tab.inspector_scroll)
                        .outline()
                        .size(px(26.))
                        .child(::ui::icon("chevron-right", 13.))
                        .tip("Next comment"),
                    ),
            )
        });

        let total_filtered = filtered_roots.len();
        // Keep the requested thread available without rendering every earlier thread.
        let extra_thread = filtered_roots
            .iter()
            .skip(tab.review_ui.visible_comments)
            .any(|id| Some(*id) == requested_root);
        let hidden_threads = total_filtered
            .saturating_sub(tab.review_ui.visible_comments + usize::from(extra_thread));
        let thread_cards = filtered_roots
            .into_iter()
            .enumerate()
            .filter(|(index, id)| {
                *index < tab.review_ui.visible_comments || Some(*id) == requested_root
            })
            .filter_map(|(_, root_id)| {
                let replies = replies_by_root
                    .get(&root_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                self.word_comment_thread_card(
                    tab,
                    layout,
                    root_id,
                    replies,
                    ranges.get(&root_id),
                    active_root == Some(root_id),
                    c,
                    cx,
                )
            });

        let empty_state = if total_filtered == 0 {
            let (title, hint) = if !has_comments {
                (
                    "No comments yet",
                    if read_only {
                        "This document is read-only."
                    } else {
                        "Select text in the document and add a comment above."
                    },
                )
            } else if filter == CommentFilter::Open {
                ("No open comments", "All comment threads are resolved.")
            } else {
                ("No resolved comments", "Resolved threads will appear here.")
            };
            Some(
                col()
                    .items_center()
                    .text_center()
                    .py(px(16.))
                    .px(px(10.))
                    .gap(px(4.))
                    .text_color(c.muted)
                    .child(::ui::icon("message-square", 18.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.fg)
                            .child(title),
                    )
                    .child(div().text_size(px(12.)).child(hint)),
            )
        } else {
            None
        };

        col()
            .gap(px(8.))
            .when_some(composer, |s, box_el| s.child(box_el))
            .when(has_comments, |s| s.child(filter_tabs))
            .when_some(nav_utility_row, |s, bar| s.child(bar))
            .when_some(empty_state, |s, empty| s.child(empty))
            .children(thread_cards)
            .when(hidden_threads > 0, |s| {
                s.child(
                    action_button(
                        "word-more-comments",
                        "Show more comments",
                        cx.listener(|this, _, _, cx| {
                            if let Some(tab) = this.word_mut() {
                                tab.review_ui.visible_comments =
                                    tab.review_ui.visible_comments.saturating_add(30);
                                cx.notify();
                            }
                        }),
                    )
                    .reveal_on_focus(&tab.inspector_scroll)
                    .outline()
                    .h(px(30.))
                    .text_size(px(12.))
                    .child(format!("Show more ({hidden_threads} left)")),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn word_comment_thread_card(
        &self,
        tab: &WordTab,
        layout: &DocLayout,
        root_id: u32,
        replies: &[u32],
        anchor: Option<&(Pos, Pos)>,
        is_active: bool,
        c: ::ui::Colors,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let session = &tab.session;
        let root = session.doc.comments.get(&root_id)?;
        let read_only = tab.storage.read_only();
        let active_doc = self.active_word();
        let key = (root_id, root.part);
        let resolved = root.resolved;
        let requested_focus = tab
            .review_ui
            .requested_comment
            .as_ref()
            .and_then(|(id, focus)| (*id == root_id).then_some(focus));

        let anchor_banner = anchor.and_then(|(start, end)| {
            let quoted = session.doc.copy_range(start, end).plain_text();
            let quoted = quoted.split_whitespace().collect::<Vec<_>>().join(" ");
            let page = layout.caret_on(start, 0).map(|caret| caret.page + 1);
            if quoted.is_empty() && page.is_none() {
                return None;
            }
            let (snippet, clipped) = truncate_chars(&quoted, 44);
            let label = match (snippet.is_empty(), page) {
                (false, Some(p)) if clipped => format!("“{snippet}…” · p. {p}"),
                (false, Some(p)) => format!("“{snippet}” · p. {p}"),
                (false, None) if clipped => format!("“{snippet}…”"),
                (false, None) => format!("“{snippet}”"),
                (true, Some(p)) => format!("Page {p}"),
                (true, None) => return None,
            };
            let jump_start = start.clone();
            let jump_end = end.clone();
            Some(
                action_button(
                    ("word-comment-anchor", root_id as usize),
                    format!("Jump to comment anchor: {label}"),
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.active_word() == active_doc {
                            this.jump_to_comment(jump_start.clone(), jump_end.clone(), cx);
                        }
                    }),
                )
                .when_some(requested_focus, |button, focus| button.track_focus(focus))
                .reveal_on_focus(&tab.inspector_scroll)
                .outline()
                .w_full()
                .justify_start()
                .h(px(24.))
                .px(px(6.))
                .text_size(px(11.))
                .text_color(c.muted)
                .child(div().min_w_0().truncate().child(label))
                .tip("Jump to comment in document"),
            )
        });

        let card_radius = surface::CONTROL + px(3.);
        let mut card = col()
            .id(("word-thread", root_id as usize))
            .relative()
            .min_w_0()
            .gap(px(6.))
            .p(px(9.))
            .squircle_frame(
                card_radius,
                if is_active {
                    c.bg.blend(c.tint.alpha(if c.dark { 0.4 } else { 0.55 }))
                } else {
                    c.soft
                },
                if is_active { c.ring } else { c.line },
            )
            .when(resolved, |card| card.opacity(0.78));

        if let Some((start, end)) = anchor.cloned() {
            card = card
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.active_word() == active_doc {
                        this.jump_to_comment(start.clone(), end.clone(), cx);
                    }
                }));
        }

        card = card
            .when_some(anchor_banner, |card, banner| card.child(banner))
            .child(self.word_comment_entry(tab, root_id, root, false, c, cx));

        if !replies.is_empty() {
            let reply_items = replies.iter().filter_map(|&reply_id| {
                let reply = session.doc.comments.get(&reply_id)?;
                Some(self.word_comment_entry(tab, reply_id, reply, true, c, cx))
            });
            card = card.child(
                col()
                    .pl(px(10.))
                    .ml(px(2.))
                    .border_l_2()
                    .border_color(c.line)
                    .gap(px(8.))
                    .children(reply_items),
            );
        }

        if let Some(focus) = requested_focus {
            card = reveal_requested_comment(card, &tab.inspector_scroll, focus);
        }
        if read_only {
            return Some(card);
        }

        let draft = tab.review_ui.reply_drafts.get(&key);
        let reply_box = draft.filter(|_| !resolved).map(|input| {
            let focus = input.read(cx).focus_handle(cx);
            ::ui::reveal_focused(
                col()
                    .id(("word-reply-box", root_id as usize))
                    .pt(px(2.))
                    .gap(px(8.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        field(input, false, |field| {
                            input_height(field.aria_label("Reply text"), px(30.))
                        })
                        .m(px(-::ui::FIELD_GUTTER)),
                    )
                    .child(
                        tool_row()
                            .child(
                                action_button(
                                    ("word-post", root_id as usize),
                                    "Add reply",
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        this.submit_word_reply(active_doc, root_id, key, w, cx);
                                    }),
                                )
                                .reveal_on_focus(&tab.inspector_scroll)
                                .primary()
                                .h(px(28.))
                                .px(px(10.))
                                .text_size(px(12.))
                                .child("Add reply"),
                            )
                            .child(
                                action_button(
                                    ("word-cancel-reply", root_id as usize),
                                    "Cancel reply",
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        if this.active_word() == active_doc
                                            && let Some(tab) = this.word_mut()
                                        {
                                            tab.review_ui.reply_drafts.remove(&key);
                                            w.focus(this.focus(), cx);
                                            cx.notify();
                                        }
                                    }),
                                )
                                .reveal_on_focus(&tab.inspector_scroll)
                                .h(px(28.))
                                .px(px(8.))
                                .text_size(px(12.))
                                .child("Cancel"),
                            ),
                    ),
                ("word-reply-reveal", root_id as usize),
                &tab.inspector_scroll,
                focus,
            )
        });

        let footer = (draft.is_none() || resolved).then(|| {
            row()
                .justify_between()
                .gap(px(6.))
                .pt(px(2.))
                .child(
                    row()
                        .gap(px(4.))
                        .when(!resolved, |row| {
                            row.child(
                                action_button(
                                    ("word-reply", root_id as usize),
                                    "Reply",
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        if this.active_word() != active_doc {
                                            return;
                                        }
                                        let input = {
                                            let Some(tab) = this.word_mut() else { return };
                                            tab.review_ui.edit_drafts.clear();
                                            tab.review_ui
                                                .reply_drafts
                                                .retain(|existing, _| existing == &key);
                                            tab.review_ui
                                                .reply_drafts
                                                .entry(key)
                                                .or_insert_with(|| {
                                                    let state = cx.new(|cx| {
                                                        InputState::new(w, cx)
                                                            .placeholder("Write a reply…")
                                                    });
                                                    cx.subscribe_in(
                                                        &state,
                                                        w,
                                                        move |this, _, event, w, cx| match event {
                                                            InputEvent::PressEnter { .. } => {
                                                                this.submit_word_reply(
                                                                    active_doc, root_id, key, w, cx,
                                                                );
                                                            }
                                                            InputEvent::Focus
                                                            | InputEvent::Blur
                                                            | InputEvent::Change => cx.notify(),
                                                        },
                                                    )
                                                    .detach();
                                                    state
                                                })
                                                .clone()
                                        };
                                        w.focus(&input.focus_handle(cx), cx);
                                        cx.notify();
                                    }),
                                )
                                .reveal_on_focus(&tab.inspector_scroll)
                                .outline()
                                .h(px(26.))
                                .px(px(8.))
                                .gap(px(4.))
                                .text_size(px(12.))
                                .child(::ui::icon("message-square", 12.))
                                .child("Reply"),
                            )
                        })
                        .when(resolved, |row| {
                            row.child(
                                action_button(
                                    ("word-reopen", root_id as usize),
                                    "Reopen",
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        if this.active_word() == active_doc {
                                            this.run_word(
                                                "review.resolveComment",
                                                json!({"id": root_id, "value": false}),
                                                w,
                                                cx,
                                            );
                                            this.prune_word_review_drafts();
                                        }
                                    }),
                                )
                                .reveal_on_focus(&tab.inspector_scroll)
                                .outline()
                                .h(px(26.))
                                .px(px(8.))
                                .gap(px(4.))
                                .text_size(px(12.))
                                .child(::ui::icon("undo-2", 12.))
                                .child("Reopen"),
                            )
                        }),
                )
                .child(if resolved {
                    action_button(
                        ("word-delete-resolved-thread", root_id as usize),
                        "Delete thread",
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            if this.active_word() == active_doc {
                                this.run_word(
                                    "review.deleteComment",
                                    json!({"id": root_id}),
                                    w,
                                    cx,
                                );
                                this.prune_word_review_drafts();
                            }
                        }),
                    )
                    .reveal_on_focus(&tab.inspector_scroll)
                    .danger_on_hover()
                    .h(px(26.))
                    .px(px(8.))
                    .gap(px(4.))
                    .text_size(px(12.))
                    .child(::ui::icon("trash", 12.))
                    .child("Delete")
                } else {
                    action_button(
                        ("word-resolve", root_id as usize),
                        "Resolve",
                        cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            if this.active_word() == active_doc {
                                this.run_word(
                                    "review.resolveComment",
                                    json!({"id": root_id, "value": true}),
                                    w,
                                    cx,
                                );
                                this.prune_word_review_drafts();
                            }
                        }),
                    )
                    .reveal_on_focus(&tab.inspector_scroll)
                    .h(px(26.))
                    .px(px(8.))
                    .gap(px(4.))
                    .text_size(px(12.))
                    .child(::ui::icon("check", 12.))
                    .child("Resolve")
                })
        });

        card = card
            .when_some(reply_box, |card, box_el| card.child(box_el))
            .when_some(footer, |card, footer| card.child(footer));

        Some(card)
    }

    fn word_comment_entry(
        &self,
        tab: &WordTab,
        id: u32,
        comment: &skaf_docs::doc::Comment,
        is_reply: bool,
        c: ::ui::Colors,
        cx: &Context<Self>,
    ) -> Div {
        let session = &tab.session;
        let read_only = tab.storage.read_only();
        let active_doc = self.active_word();
        let key = (id, comment.part);
        let full_body = session.doc.plain_text(StoryRef::part(comment.part));
        let date = format_date(&comment.date);
        let edit_draft = (!read_only)
            .then(|| tab.review_ui.edit_drafts.get(&key))
            .flatten();

        let header = row()
            .justify_between()
            .items_start()
            .gap(px(4.))
            .child(
                col()
                    .min_w_0()
                    .flex_1()
                    .gap(px(1.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(comment.author.clone()),
                    )
                    .when(!date.is_empty(), |col| {
                        col.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(c.muted)
                                .child(date),
                        )
                    }),
            )
            .when(!read_only && edit_draft.is_none(), |r| {
                r.child(
                    row()
                        .flex_none()
                        .gap(px(2.))
                        .child(
                            action_button(
                                ("word-edit-comment", id as usize),
                                if is_reply {
                                    "Edit reply"
                                } else {
                                    "Edit comment"
                                },
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    if this.active_word() == active_doc {
                                        this.begin_word_comment_edit(id, w, cx);
                                    }
                                }),
                            )
                            .reveal_on_focus(&tab.inspector_scroll)
                            .size(px(24.))
                            .child(::ui::icon("pencil", 12.))
                            .tip(if is_reply {
                                "Edit reply"
                            } else {
                                "Edit comment"
                            }),
                        )
                        .child(
                            action_button(
                                ("word-delete-comment", id as usize),
                                if is_reply {
                                    "Delete reply"
                                } else {
                                    "Delete comment"
                                },
                                cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    if this.active_word() == active_doc {
                                        this.run_word(
                                            "review.deleteComment",
                                            json!({"id": id}),
                                            w,
                                            cx,
                                        );
                                        this.prune_word_review_drafts();
                                    }
                                }),
                            )
                            .reveal_on_focus(&tab.inspector_scroll)
                            .danger_on_hover()
                            .size(px(24.))
                            .child(::ui::icon("trash", 12.))
                            .tip(if is_reply {
                                "Delete reply"
                            } else {
                                "Delete comment"
                            }),
                        ),
                )
            });

        let body = if let Some(input) = edit_draft {
            let focus = input.read(cx).focus_handle(cx);
            ::ui::reveal_focused(
                col()
                    .id(("word-edit-box", id as usize))
                    .pt(px(3.))
                    .gap(px(8.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        field(input, false, |field| {
                            input_height(field.aria_label("Edit comment text"), px(30.))
                        })
                        .m(px(-::ui::FIELD_GUTTER)),
                    )
                    .child(
                        tool_row()
                            .child(
                                action_button(
                                    ("word-save-edit", id as usize),
                                    "Save comment",
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        this.submit_word_edit(active_doc, id, key, w, cx);
                                    }),
                                )
                                .reveal_on_focus(&tab.inspector_scroll)
                                .primary()
                                .h(px(26.))
                                .px(px(8.))
                                .text_size(px(12.))
                                .child("Save"),
                            )
                            .child(
                                action_button(
                                    ("word-cancel-edit", id as usize),
                                    "Cancel edit",
                                    cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        if this.active_word() == active_doc
                                            && let Some(tab) = this.word_mut()
                                        {
                                            tab.review_ui.edit_drafts.remove(&key);
                                            w.focus(this.focus(), cx);
                                            cx.notify();
                                        }
                                    }),
                                )
                                .reveal_on_focus(&tab.inspector_scroll)
                                .h(px(26.))
                                .px(px(8.))
                                .text_size(px(12.))
                                .child("Cancel"),
                            ),
                    ),
                ("word-edit-reveal", id as usize),
                &tab.inspector_scroll,
                focus,
            )
            .into_any_element()
        } else {
            let expanded = tab.review_ui.expanded_comments.contains(&id);
            let (display, clipped) = if expanded {
                (full_body, false)
            } else {
                truncate_chars(&full_body, 300)
            };
            let display = if clipped {
                format!("{display}…")
            } else {
                display
            };
            col()
                .min_w_0()
                .gap(px(2.))
                .child(div().min_w_0().text_size(px(12.5)).child(display))
                .when(clipped || expanded, |s| {
                    s.child(
                        action_button(
                            ("word-expand-comment", id as usize),
                            if expanded { "Show less" } else { "Show more" },
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.active_word() == active_doc
                                    && let Some(tab) = this.word_mut()
                                {
                                    if !tab.review_ui.expanded_comments.remove(&id) {
                                        tab.review_ui.expanded_comments.insert(id);
                                    }
                                    cx.notify();
                                }
                            }),
                        )
                        .reveal_on_focus(&tab.inspector_scroll)
                        .self_start()
                        .h(px(22.))
                        .px(px(4.))
                        .text_size(px(11.))
                        .text_color(c.muted)
                        .child(if expanded {
                            "Show less"
                        } else {
                            "Show more"
                        }),
                    )
                })
                .into_any_element()
        };

        col().min_w_0().gap(px(3.)).child(header).child(body)
    }
}
impl<T: crate::Host> WordInspectorReviewLocal for T {}
