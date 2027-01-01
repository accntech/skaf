//! Comment cards attached to ranges on the document canvas.
use super::*;
use crate::comments::{AnchorCache, Anchors, Key};
use gpui_base::{POPUP_PRIORITY, Placement, Positioner, Presence, Transition};
use gpui_component::{
    input::{InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use serde_json::json;
use skaf_docs::{
    discussion_root,
    doc::{Comment, StoryRef},
};
use std::time::Duration;

const ENTER_MS: u64 = 110;
const EXIT_MS: u64 = 80;

#[derive(Clone)]
struct Card {
    key: Key,
    part: u32,
    generation: usize,
    focus: FocusHandle,
    input: Entity<TextareaState>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    messages_scroll: ScrollHandle,
    mode: CardMode,
}

#[derive(Clone, Copy)]
enum CardMode {
    Hover,
    PinnedReply,
    PinnedEdit,
}

impl Card {
    fn is_pinned(&self) -> bool {
        !matches!(self.mode, CardMode::Hover)
    }

    fn is_editing(&self) -> bool {
        matches!(self.mode, CardMode::PinnedEdit)
    }

    fn pin(&mut self) {
        if matches!(self.mode, CardMode::Hover) {
            self.mode = CardMode::PinnedReply;
        }
    }
}

#[derive(Default)]
enum ActiveCard {
    #[default]
    Idle,
    Showing(Card),
    WaitingToClose {
        card: Card,
        token: Rc<()>,
        _timer: Task<()>,
    },
    Hiding(Card),
}

impl ActiveCard {
    fn card(&self) -> Option<&Card> {
        match self {
            Self::Idle => None,
            Self::Showing(card) | Self::WaitingToClose { card, .. } | Self::Hiding(card) => {
                Some(card)
            }
        }
    }

    fn is_showing(&self) -> bool {
        matches!(self, Self::Showing(_) | Self::WaitingToClose { .. })
    }

    fn cancel_close(&mut self) {
        if matches!(self, Self::WaitingToClose { .. })
            && let Some(card) = self.take()
        {
            *self = Self::Showing(card);
        }
    }

    fn take(&mut self) -> Option<Card> {
        match std::mem::take(self) {
            Self::Idle => None,
            Self::Showing(card) | Self::WaitingToClose { card, .. } | Self::Hiding(card) => {
                Some(card)
            }
        }
    }
}

#[derive(Default)]
enum OutgoingCard {
    #[default]
    Idle,
    Fading(Card),
}

#[derive(Default)]
pub(super) struct State {
    active: ActiveCard,
    outgoing: OutgoingCard,
    generation: usize,
    trigger_bounds: Bounds<Pixels>,
    focus: BTreeMap<Key, (FocusHandle, [Subscription; 2])>,
    pub(super) geometry: AnchorCache,
}

impl State {
    fn active_key(&self) -> Option<Key> {
        self.active.card().map(|card| card.key)
    }

    pub(super) fn has_focus(&self, w: &Window, cx: &App) -> bool {
        self.active
            .card()
            .is_some_and(|card| card.focus.contains_focused(w, cx))
    }

    pub(super) fn dismiss(&mut self) -> bool {
        if !self.active.is_showing() {
            return false;
        }
        if let Some(card) = self.active.take() {
            self.active = ActiveCard::Hiding(card);
        }
        true
    }
}

fn active_card<Editor: crate::Host>(
    editor: &mut Editor,
    doc: WordId,
    key: Key,
) -> Option<&mut Card> {
    if editor.active_word() != Some(doc) {
        return None;
    }
    let state = &mut editor.word_mut()?.comment_preview;
    match &mut state.active {
        ActiveCard::Showing(card) | ActiveCard::WaitingToClose { card, .. } if card.key == key => {
            Some(card)
        }
        _ => None,
    }
}

fn open<Editor: crate::Host>(
    editor: &mut Editor,
    doc: WordId,
    key: Key,
    pin: bool,
    w: &mut Window,
    cx: &mut Context<Editor>,
) {
    if editor.active_word() != Some(doc) {
        return;
    }
    let Some(tab) = editor.word_mut() else { return };
    let Some(comment) = tab.session.doc.comments.get(&key.thread) else {
        return;
    };
    let state = &mut tab.comment_preview;
    let pinned = state.active.card().is_some_and(Card::is_pinned);
    let was_open = state.active.is_showing();
    if was_open && pinned && !pin {
        return;
    }
    state.active.cancel_close();
    let replace = state.active_key() != Some(key) || (!was_open && pinned);
    if replace {
        state.outgoing = state
            .active
            .take()
            .map_or(OutgoingCard::Idle, OutgoingCard::Fading);
        state.generation = state.generation.wrapping_add(1);
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder("Reply")
                .submit_on_enter(true)
        });
        cx.subscribe_in(&input, w, move |editor, _, event, w, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => submit(editor, doc, key, w, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        state.active = ActiveCard::Showing(Card {
            key,
            part: comment.part,
            generation: state.generation,
            focus: cx.focus_handle(),
            input,
            bounds: Rc::default(),
            messages_scroll: ScrollHandle::new(),
            mode: if pin {
                CardMode::PinnedReply
            } else {
                CardMode::Hover
            },
        });
    }
    if let Some(mut card) = state.active.take() {
        if pin {
            card.pin();
            w.focus(&card.focus, cx);
        }
        state.active = ActiveCard::Showing(card);
    }
    if replace || pin || !was_open {
        cx.notify();
    }
}

fn leave<Editor: crate::Host>(
    editor: &mut Editor,
    doc: WordId,
    key: Key,
    w: &Window,
    cx: &mut Context<Editor>,
) {
    if editor.active_word() != Some(doc) {
        return;
    }
    let Some(tab) = editor.word_mut() else { return };
    let state = &mut tab.comment_preview;
    let ActiveCard::Showing(card) = &state.active else {
        return;
    };
    if card.key != key || card.is_pinned() {
        return;
    }
    let pointer = w.mouse_position();
    let bounds = card.bounds.get();
    let crossing = !bounds.is_empty() && state.trigger_bounds.union(&bounds).contains(&pointer);
    let delay = Duration::from_millis(if crossing { 180 } else { 55 });
    let token = Rc::new(());
    let expected = Rc::clone(&token);
    let timer = cx.spawn_in(w, async move |editor, cx| {
        cx.background_executor().timer(delay).await;
        let _ = cx.update(|w, cx| {
            let _ = editor.update(cx, |editor, cx| {
                if editor.active_word() != Some(doc) {
                    return;
                }
                let Some(tab) = editor.word_mut() else { return };
                let state = &mut tab.comment_preview;
                let ActiveCard::WaitingToClose { card, token, .. } = &state.active else {
                    return;
                };
                if !Rc::ptr_eq(token, &expected) {
                    return;
                }
                let anchor_focused = state
                    .focus
                    .get(&key)
                    .is_some_and(|(focus, _)| focus.is_focused(w));
                if !card.is_pinned()
                    && !anchor_focused
                    && !card.bounds.get().contains(&w.mouse_position())
                    && !card.focus.contains_focused(w, cx)
                {
                    state.dismiss();
                    cx.notify();
                } else {
                    state.active.cancel_close();
                }
            });
        });
    });
    if let Some(card) = state.active.take() {
        state.active = ActiveCard::WaitingToClose {
            card,
            token,
            _timer: timer,
        };
    }
}

fn close<Editor: crate::Host>(
    editor: &mut Editor,
    doc: WordId,
    w: &mut Window,
    cx: &mut Context<Editor>,
) {
    if editor.active_word() != Some(doc) {
        return;
    }
    if let Some(tab) = editor.word_mut()
        && tab.comment_preview.dismiss()
    {
        w.focus(editor.focus(), cx);
        cx.notify();
    }
}

fn begin_edit<Editor: crate::Host>(
    editor: &mut Editor,
    doc: WordId,
    key: Key,
    w: &mut Window,
    cx: &mut Context<Editor>,
) {
    let Some(tab) = editor.word().filter(|tab| !tab.storage.read_only()) else {
        return;
    };
    let Some(comment) = tab.session.doc.comments.get(&key.thread) else {
        return;
    };
    let part = comment.part;
    let text = tab.session.doc.plain_text(StoryRef::part(part));
    let Some(card) = active_card(editor, doc, key).filter(|card| card.part == part) else {
        return;
    };
    card.mode = CardMode::PinnedEdit;
    card.input.update(cx, |input, cx| {
        input.set_placeholder("Edit comment", w, cx);
        input.set_value(text, w, cx);
        input.focus(w, cx);
    });
    cx.notify();
}

fn end_edit(card: &mut Card, w: &mut Window, cx: &mut App) {
    card.mode = CardMode::PinnedReply;
    card.input.update(cx, |input, cx| {
        input.set_placeholder("Reply", w, cx);
        input.set_value("", w, cx);
    });
    w.focus(&card.focus, cx);
}

fn resolve<Editor: crate::Host>(
    editor: &mut Editor,
    doc: WordId,
    key: Key,
    w: &mut Window,
    cx: &mut Context<Editor>,
) {
    let Some(card) = active_card(editor, doc, key)
        .filter(|card| !card.is_editing() && card.input.read(cx).value().trim().is_empty())
    else {
        return;
    };
    let part = card.part;
    let Some(tab) = editor.word().filter(|tab| !tab.storage.read_only()) else {
        return;
    };
    if !tab
        .session
        .doc
        .comments
        .get(&key.thread)
        .is_some_and(|comment| comment.part == part && !comment.resolved)
    {
        return;
    }
    editor.apply_word(
        "review.resolveComment",
        json!({"id": key.thread, "value": true}),
        false,
        w,
        cx,
    );
    if editor
        .word()
        .and_then(|tab| tab.session.doc.comments.get(&key.thread))
        .is_some_and(|comment| comment.part == part && comment.resolved)
        && let Some(card) = active_card(editor, doc, key)
    {
        card.pin();
        w.focus(&card.focus, cx);
    }
}

fn submit<Editor: crate::Host>(
    editor: &mut Editor,
    doc: WordId,
    key: Key,
    w: &mut Window,
    cx: &mut Context<Editor>,
) {
    let Some(card) = active_card(editor, doc, key).cloned() else {
        return;
    };
    let Some(tab) = editor.word().filter(|tab| !tab.storage.read_only()) else {
        return;
    };
    let comments = &tab.session.doc.comments;
    let Some(comment) = comments
        .get(&key.thread)
        .filter(|comment| comment.part == card.part && (card.is_editing() || !comment.resolved))
    else {
        return;
    };
    let text = card.input.read(cx).value().trim().to_owned();
    if text.is_empty() {
        return;
    }
    if card.is_editing() && tab.session.doc.plain_text(StoryRef::part(comment.part)) == text {
        if let Some(card) = active_card(editor, doc, key) {
            end_edit(card, w, cx);
            cx.notify();
        }
        return;
    }
    let revision = tab.session.rev();
    let command = if card.is_editing() {
        "review.editComment"
    } else {
        "review.reply"
    };
    editor.apply_word(
        command,
        json!({"id": key.thread, "text": text}),
        false,
        w,
        cx,
    );
    if editor
        .word()
        .is_some_and(|tab| tab.session.rev() != revision)
        && let Some(card) = active_card(editor, doc, key)
    {
        if card.is_editing() {
            end_edit(card, w, cx);
        } else {
            card.pin();
            card.messages_scroll.scroll_to_bottom();
            card.input.update(cx, |input, cx| {
                input.set_value("", w, cx);
                input.focus(w, cx);
            });
        }
        cx.notify();
    }
}

pub(super) fn targets<Editor: crate::Host>(
    state: &mut State,
    anchors: &Anchors,
    page: usize,
    doc: WordId,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Vec<AnyElement> {
    let accent = ::ui::palette(cx).primary;
    let mut targets = Vec::new();
    for (&key, &bounds) in anchors.bounds.iter().filter(|(key, _)| key.page == page) {
        let focus = (anchors.first.get(&key.thread) == Some(&key)).then(|| {
            state
                .focus
                .entry(key)
                .or_insert_with(|| {
                    let focus = cx.focus_handle().tab_stop(true);
                    let enter = cx.on_focus(&focus, w, move |editor, w, cx| {
                        open(editor, doc, key, false, w, cx)
                    });
                    let exit = cx.on_focus_out(&focus, w, move |editor, _, w, cx| {
                        leave(editor, doc, key, w, cx);
                    });
                    (focus, [enter, exit])
                })
                .0
                .clone()
        });
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(w));
        targets.push(
            div()
                .id(format!("word-comment-range-{}-{}", key.anchor, key.index))
                .debug_selector(move || format!("word-page-comment-{}", key.thread))
                .absolute()
                .left(bounds.left())
                .top(bounds.top())
                .w(bounds.size.width)
                .h(bounds.size.height)
                .when(bounds.size.width == px(3.), |target| {
                    target
                        .bg(accent)
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(
                            cx.listener(move |editor, _, w, cx| {
                                open(editor, doc, key, true, w, cx)
                            }),
                        )
                })
                .when(focused, |target| target.border_1().border_color(accent))
                .on_hover(cx.listener(move |editor, hovered, w, cx| {
                    if *hovered {
                        open(editor, doc, key, false, w, cx);
                    } else if !focused {
                        leave(editor, doc, key, w, cx);
                    }
                }))
                // Highlight clicks still place the caret. The focus target opens the card.
                .children(focus.map(|focus| {
                    div()
                        .id("word-comment-focus")
                        .absolute()
                        .size(px(0.))
                        .track_focus(&focus)
                        .role(gpui::Role::Button)
                        .aria_label("Comment on highlighted text")
                        .on_click(cx.listener(move |editor, _, w, cx| {
                            open(editor, doc, key, true, w, cx);
                            cx.stop_propagation();
                        }))
                }))
                .into_any_element(),
        );
    }
    targets
}

pub(super) fn note<Editor: crate::Host>(
    tab: &mut WordTab,
    anchors: &Anchors,
    doc: WordId,
    colors: Colors,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Vec<AnyElement> {
    tab.comment_preview
        .focus
        .retain(|key, _| anchors.first.get(&key.thread) == Some(key));
    let mut notes = Vec::with_capacity(2);
    if let OutgoingCard::Fading(card) = &tab.comment_preview.outgoing {
        let card = card.clone();
        if let Some(note) = render_note(tab, anchors, doc, colors, &card, false, w, cx) {
            notes.push(note);
        } else {
            tab.comment_preview.outgoing = OutgoingCard::Idle;
        }
    }
    if let Some(card) = tab.comment_preview.active.card().cloned() {
        let showing = tab.comment_preview.active.is_showing();
        if let Some(note) = render_note(tab, anchors, doc, colors, &card, showing, w, cx) {
            notes.push(note);
        } else {
            tab.comment_preview.active = ActiveCard::Idle;
        }
    }
    notes
}

#[allow(clippy::too_many_arguments)]
fn render_note<Editor: crate::Host>(
    tab: &mut WordTab,
    anchors: &Anchors,
    doc: WordId,
    colors: Colors,
    card: &Card,
    open: bool,
    w: &mut Window,
    cx: &mut Context<Editor>,
) -> Option<AnyElement> {
    let key = card.key;
    let mut trigger = *anchors.bounds.get(&key)?;
    trigger.origin += tab.bounds.get().origin + tab.viewport.stack.sheet(key.page).origin;
    let viewport = tab.viewport.scroll.bounds();
    if !viewport.intersects(&trigger) || viewport.size.height < px(96.) {
        return None;
    }
    if open {
        tab.comment_preview.trigger_bounds = trigger;
    }
    let animation_id = (
        "word-comment-note",
        format!("{}-{}", doc.0, card.generation),
    );
    let timing = if open { ENTER_MS } else { EXIT_MS };
    let sample = Presence::new(animation_id, open)
        .transition(Transition::new(Duration::from_millis(timing)).ease(::ui::motion::ease_out))
        .sample(w, cx);
    if !sample.should_render() {
        return None;
    }
    let document = &tab.session.doc;
    let comment = document
        .comments
        .get(&key.thread)
        .filter(|comment| comment.part == card.part)?;
    let text = document.plain_text(StoryRef::part(comment.part));
    let read_only = tab.storage.read_only();
    let can_reply = !read_only && !comment.resolved;
    let has_draft = !card.input.read(cx).value().trim().is_empty();
    let width = px(332.).min(viewport.size.width - px(16.));
    if width < px(128.) {
        return None;
    }
    let editor = cx.weak_entity();
    let options = ::ui::Button::new(
        ("word-comment-preview-options", key.thread as usize),
        "Comment actions",
    )
    .debug_selector(move || format!("word-comment-preview-options-{}", key.thread))
    .size(px(26.))
    .child(icon("ellipsis", 16.))
    .tip("Comment actions")
    .enabled(open)
    .dropdown_menu(move |menu, _, _| {
        let text = text.clone();
        let review = editor.clone();
        let dismiss = editor.clone();
        menu.accessibility_label("Comment actions")
            .item(
                PopupMenuItem::new("Copy comment")
                    .icon(icon("copy", 16.))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }),
            )
            .item(
                PopupMenuItem::new("Open in Review")
                    .icon(icon("message-square", 16.))
                    .on_click(move |_, w, cx| {
                        let _ = review.update(cx, |editor, cx| {
                            if editor.active_word() == Some(doc) {
                                close(editor, doc, w, cx);
                                editor.open_word_comment(key.thread, w, cx);
                            }
                        });
                    }),
            )
            .item(
                PopupMenuItem::new("Close comment")
                    .icon(icon("x", 16.))
                    .on_click(move |_, w, cx| {
                        let _ = dismiss.update(cx, |editor, cx| close(editor, doc, w, cx));
                    }),
            )
    });
    let header = row()
        .gap_2()
        .child(avatar(comment, px(25.), colors))
        .child(author(comment).flex_1())
        .child(
            div()
                .text_xs()
                .text_color(colors.muted)
                .child(format!("p. {}", key.page + 1)),
        )
        .when(!read_only && !card.is_editing(), |header| {
            header.child(
                ::ui::action_button(
                    ("word-comment-preview-edit", key.thread as usize),
                    "Edit comment",
                    cx.listener(move |editor, _, w, cx| begin_edit(editor, doc, key, w, cx)),
                )
                .debug_selector(move || format!("word-comment-preview-edit-{}", key.thread))
                .size(px(26.))
                .child(icon("pen", 15.))
                .tip("Edit comment")
                .enabled(open && !has_draft),
            )
        })
        .child(options);
    let mut surface = col()
        .id(("word-comment-preview", card.generation))
        .debug_selector(move || format!("word-comment-preview-{}", key.thread))
        .role(gpui::Role::Group)
        .aria_label(format!("Comment on page {}", key.page + 1))
        .w(width)
        .max_h(px(320.).min(viewport.size.height - px(16.)))
        .gap_2()
        .p_3()
        .bg(colors.bg)
        .border_1()
        .border_color(colors.primary)
        .rounded(px(8.))
        .shadow_md()
        .text_color(colors.fg)
        .opacity(sample.progress)
        .when(open, |surface| {
            surface
                .track_focus(&card.focus)
                .on_hover(cx.listener(move |editor, hovered, w, cx| {
                    if *hovered {
                        if active_card(editor, doc, key).is_some()
                            && let Some(tab) = editor.word_mut()
                        {
                            tab.comment_preview.active.cancel_close();
                        }
                    } else {
                        leave(editor, doc, key, w, cx);
                    }
                }))
                .capture_any_mouse_down(cx.listener(move |editor, _, _, _| {
                    if let Some(card) = active_card(editor, doc, key) {
                        card.pin();
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(move |editor, ev: &KeyDownEvent, w, cx| {
                    if ev.keystroke.key == "escape" {
                        if let Some(card) =
                            active_card(editor, doc, key).filter(|card| card.is_editing())
                        {
                            end_edit(card, w, cx);
                            cx.notify();
                        } else {
                            close(editor, doc, w, cx);
                        }
                        w.prevent_default();
                        cx.stop_propagation();
                    }
                }))
        })
        .child(header)
        .when(comment.resolved, |surface| {
            surface.child(div().text_xs().text_color(colors.muted).child("Resolved"))
        });
    if !card.is_editing() {
        let replies = document.comments.iter().filter(|(id, comment)| {
            **id != key.thread
                && comment.parent.is_some()
                && discussion_root(document, **id) == key.thread
        });
        surface = surface.child(
            col()
                .id("word-comment-body")
                .track_scroll(&card.messages_scroll)
                .pl(px(33.))
                .gap_2()
                .min_h_0()
                .overflow_y_scroll()
                .child(message(comment, document, colors))
                .children(replies.map(|(&id, reply)| {
                    row()
                        .id(("word-comment-preview-reply", id as usize))
                        .debug_selector(move || format!("word-comment-preview-reply-{id}"))
                        .flex_none()
                        .gap_2()
                        .border_t_1()
                        .border_color(colors.line)
                        .pt_2()
                        .items_start()
                        .child(avatar(reply, px(19.), colors))
                        .child(
                            col()
                                .min_w_0()
                                .flex_1()
                                .child(author(reply))
                                .child(message(reply, document, colors)),
                        )
                })),
        );
    }
    if card.is_editing() || can_reply {
        let label = if card.is_editing() {
            "Edit comment"
        } else {
            "Reply"
        };
        let submit_label = if card.is_editing() { "Save" } else { "Reply" };
        let expanded = card.is_editing() || has_draft;
        let line_height = px(20.);
        let input_height = if expanded {
            px(64.)
        } else {
            line_height + gpui_component::Size::default().input_py() * 2. + px(2.)
        };
        surface = surface
            .child(
                div()
                    .id("word-comment-preview-input")
                    .debug_selector(move || format!("word-comment-preview-input-{}", key.thread))
                    .flex_none()
                    .child(
                        Textarea::new(&card.input)
                            .aria_label(label)
                            .line_height(line_height)
                            .h(input_height)
                            .disabled(!open),
                    ),
            )
            .child(
                row()
                    .gap_2()
                    .justify_end()
                    .flex_none()
                    .when(card.is_editing(), |actions| {
                        actions.child(
                            ::ui::action_button(
                                ("word-comment-preview-cancel", key.thread as usize),
                                "Cancel",
                                cx.listener(move |editor, _, w, cx| {
                                    if let Some(card) = active_card(editor, doc, key) {
                                        end_edit(card, w, cx);
                                        cx.notify();
                                    }
                                }),
                            )
                            .labeled("", "Cancel")
                            .h(px(27.))
                            .enabled(open),
                        )
                    })
                    .when(!expanded, |actions| {
                        actions.child(
                            ::ui::action_button(
                                ("word-comment-preview-resolve", key.thread as usize),
                                "Resolve comment",
                                cx.listener(move |editor, _, w, cx| {
                                    resolve(editor, doc, key, w, cx)
                                }),
                            )
                            .debug_selector(move || {
                                format!("word-comment-preview-resolve-{}", key.thread)
                            })
                            .labeled("check", "Resolve")
                            .outline()
                            .h(px(27.))
                            .text_size(px(12.))
                            .enabled(open),
                        )
                    })
                    .when(expanded, |actions| {
                        actions.child(
                            ::ui::action_button(
                                ("word-comment-preview-submit", key.thread as usize),
                                submit_label,
                                cx.listener(move |editor, _, w, cx| {
                                    submit(editor, doc, key, w, cx)
                                }),
                            )
                            .debug_selector(move || {
                                format!("word-comment-preview-submit-{}", key.thread)
                            })
                            .labeled("", submit_label)
                            .h(px(27.))
                            .primary()
                            .enabled(open && has_draft),
                        )
                    }),
            );
    }
    let card_bounds = card.bounds.clone();
    Some(
        deferred(
            Positioner::side(trigger)
                .placement(Placement::Top)
                .boundary(viewport)
                .margin(px(8.))
                .offset(px(12.))
                .when(open, |positioner| {
                    positioner
                        .occlude()
                        .on_position(move |layout| card_bounds.set(layout.bounds))
                })
                .child(surface),
        )
        .with_priority(if open {
            POPUP_PRIORITY - 1
        } else {
            POPUP_PRIORITY - 2
        })
        .into_any_element(),
    )
}

fn author(comment: &Comment) -> Div {
    let author = if comment.author.trim().is_empty() {
        "Unknown author"
    } else {
        &comment.author
    };
    div()
        .min_w_0()
        .truncate()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(author.to_owned())
}

fn avatar(comment: &Comment, size: Pixels, colors: Colors) -> Div {
    let initial = comment
        .author
        .trim()
        .chars()
        .next()
        .map_or_else(|| "?".to_owned(), |ch| ch.to_uppercase().collect());
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded_full()
        .bg(colors.button_primary)
        .text_color(colors.button_primary_fg)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial)
}

fn message(comment: &Comment, document: &WordDocument, colors: Colors) -> Div {
    let text = document.plain_text(StoryRef::part(comment.part));
    let date = inspector::comment_date(&comment.date);
    col()
        .gap_1()
        .flex_none()
        .child(
            div()
                .text_sm()
                .line_height(px(19.))
                .whitespace_normal()
                .child(text),
        )
        .when(!date.is_empty(), |message| {
            message.child(div().text_xs().text_color(colors.muted).child(date))
        })
}
