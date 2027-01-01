use std::time::Duration;

use gpui::{prelude::*, *};
use gpui_component::{
    input::{InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use skaf_sheets_engine::{CellComment, CommentMessage};
use ui::{Button, Colors, action_button, col, icon, row};

use super::grid::selection_accent;
use crate::{
    OfficeView,
    document::{Edits, Target, column_label},
};

const COMMENT_HOVER_GRACE: Duration = Duration::from_millis(180);

#[derive(Clone, Copy)]
struct CommentHover {
    cell: bool,
    card: bool,
}

#[derive(Clone, Copy)]
enum CommentHoverArea {
    Cell,
    Card,
}

#[derive(Clone)]
struct CommentCardData {
    pub(super) target: Target,
    focus: FocusHandle,
    input: Entity<TextareaState>,
    messages_scroll: ScrollHandle,
}

pub(crate) struct ActiveSheetComment {
    data: CommentCardData,
    mode: CommentMode,
}

enum CommentMode {
    Hovering(CommentHover),
    Closing { _timer: Task<()> },
    Pinned(CommentEditor),
}

#[derive(Clone, Copy)]
enum CommentEditor {
    Reply,
    Edit,
}

#[derive(Clone)]
pub(crate) struct SheetCommentCard {
    data: CommentCardData,
    editor: Option<CommentEditor>,
}

impl ActiveSheetComment {
    pub(super) fn snapshot(&self) -> SheetCommentCard {
        SheetCommentCard {
            data: self.data.clone(),
            editor: match self.mode {
                CommentMode::Pinned(editor) => Some(editor),
                _ => None,
            },
        }
    }

    pub(super) fn target(&self) -> Target {
        self.data.target
    }

    pub(super) fn is_preview(&self) -> bool {
        !matches!(self.mode, CommentMode::Pinned(_))
    }

    fn is_editing(&self) -> bool {
        matches!(self.mode, CommentMode::Pinned(CommentEditor::Edit))
    }

    fn pin(&mut self) {
        if self.is_preview() {
            self.mode = CommentMode::Pinned(CommentEditor::Reply);
        }
    }
}

impl OfficeView {
    pub(super) fn open_sheet_comment(
        &mut self,
        target: Target,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .sheet_comment
            .as_ref()
            .is_some_and(|card| card.data.target == target)
        {
            self.create_sheet_comment(target, None, w, cx);
        }
        if let Some(card) = &mut self.sheet_comment {
            card.pin();
            w.focus(&card.data.focus, cx);
        }
        cx.notify();
    }

    pub(super) fn hover_sheet_comment_cell(
        &mut self,
        target: Target,
        hovered: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if hovered
            && !self
                .sheet_comment
                .as_ref()
                .is_some_and(|card| card.data.target == target)
        {
            if self.busy()
                || self.sheets.grid.inline_active()
                || self.sheets.grid.border_draw_mode().is_some()
                || self.browsing_formula_sheet()
                || self.draft_changed(cx)
                || self
                    .sheet_comment
                    .as_ref()
                    .is_some_and(|card| !card.is_preview())
                || !matches!(target, Target::Cell(sheet, ..) if sheet == self.index)
            {
                return;
            }
            let hover = CommentHover {
                cell: true,
                card: false,
            };
            self.create_sheet_comment(target, Some(hover), w, cx);
            cx.notify();
        }
        self.update_sheet_comment_hover(target, CommentHoverArea::Cell, hovered, w, cx);
    }

    fn update_sheet_comment_hover(
        &mut self,
        target: Target,
        area: CommentHoverArea,
        hovered: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self
            .sheet_comment
            .as_mut()
            .filter(|card| card.data.target == target)
        else {
            return;
        };
        let mut hover = match &card.mode {
            CommentMode::Hovering(hover) => *hover,
            CommentMode::Closing { .. } => CommentHover {
                cell: false,
                card: false,
            },
            CommentMode::Pinned(_) => return,
        };
        match area {
            CommentHoverArea::Cell => hover.cell = hovered,
            CommentHoverArea::Card => hover.card = hovered,
        }
        if hover.cell || hover.card {
            card.mode = CommentMode::Hovering(hover);
        } else if !matches!(card.mode, CommentMode::Closing { .. }) {
            let input = card.data.input.downgrade();
            let timer = cx.spawn_in(w, async move |editor, cx| {
                cx.background_executor().timer(COMMENT_HOVER_GRACE).await;
                let _ = cx.update(|w, cx| {
                    let _ = editor.update(cx, |view, cx| {
                        if view.sheet_comment.as_ref().is_some_and(|card| {
                            input.upgrade().as_ref() == Some(&card.data.input)
                                && matches!(card.mode, CommentMode::Closing { .. })
                        }) {
                            view.dismiss_sheet_comment(w, cx);
                        }
                    });
                });
            });
            card.mode = CommentMode::Closing { _timer: timer };
        }
    }

    fn create_sheet_comment(
        &mut self,
        target: Target,
        hover: Option<CommentHover>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder("Reply")
                .submit_on_enter(true)
        });
        cx.subscribe_in(&input, w, |view, _, event, w, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => view.submit_sheet_comment(w, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        let focus = cx.focus_handle();
        self.sheet_comment = Some(ActiveSheetComment {
            data: CommentCardData {
                target,
                focus,
                input,
                messages_scroll: ScrollHandle::new(),
            },
            mode: hover.map_or(
                CommentMode::Pinned(CommentEditor::Reply),
                CommentMode::Hovering,
            ),
        });
    }

    pub(super) fn dismiss_sheet_comment(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(card) = self.sheet_comment.take() else {
            return false;
        };
        if card.data.focus.contains_focused(w, cx) {
            self.sheets.grid.focus(w, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn escape_sheet_comment(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.sheet_comment.as_ref().is_some_and(|card| card.is_editing()) {
            self.end_sheet_comment_edit(w, cx);
            true
        } else {
            self.dismiss_sheet_comment(w, cx)
        }
    }

    fn edit_sheet_comment(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(Target::Cell(sheet, row, column)) =
            self.sheet_comment.as_ref().map(|card| card.data.target)
        else {
            return;
        };
        let Some(text) = self
            .workbook_session()
            .and_then(|book| book.cell_comment_thread(sheet, row, column))
            .filter(|comment| comment.can_edit())
            .map(|comment| comment.root.text.clone())
        else {
            return;
        };
        let Some(card) = &mut self.sheet_comment else {
            return;
        };
        card.mode = CommentMode::Pinned(CommentEditor::Edit);
        card.data.input.update(cx, |input, cx| {
            input.set_placeholder("Edit comment", w, cx);
            input.set_value(text, w, cx);
            input.focus(w, cx);
        });
        cx.notify();
    }

    fn end_sheet_comment_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.sheet_comment {
            card.mode = CommentMode::Pinned(CommentEditor::Reply);
            card.data.input.update(cx, |input, cx| {
                input.set_placeholder("Reply", w, cx);
                input.set_value("", w, cx);
            });
            w.focus(&card.data.focus, cx);
            cx.notify();
        }
    }

    fn submit_sheet_comment(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self
            .sheet_comment
            .as_ref()
            .filter(|_| !self.busy())
            .map(ActiveSheetComment::snapshot)
        else {
            return;
        };
        let Target::Cell(sheet, row, column) = card.data.target else {
            return;
        };
        let text = card.data.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let editing = card.is_editing();
        self.run(
            w,
            cx,
            move || {
                let changed = if editing {
                    book.edit_cell_comment(sheet, row, column, &text)?
                } else {
                    book.reply_to_cell_comment(sheet, row, column, &text)?
                };
                Ok(changed.then_some(book))
            },
            move |view, result, w, cx| {
                if let (Some(opened), Some(book)) = (&mut view.opened, result) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                }
                if view
                    .sheet_comment
                    .as_ref()
                    .is_some_and(|open| open.data.input == card.data.input)
                {
                    if editing {
                        view.end_sheet_comment_edit(w, cx);
                    } else {
                        card.data.messages_scroll.scroll_to_bottom();
                        card.data.input.update(cx, |input, cx| {
                            input.set_value("", w, cx);
                            input.focus(w, cx);
                        });
                    }
                }
            },
        );
    }
}

impl SheetCommentCard {
    pub(super) fn target(&self) -> Target {
        self.data.target
    }

    fn is_preview(&self) -> bool {
        self.editor.is_none()
    }

    fn is_editing(&self) -> bool {
        matches!(self.editor, Some(CommentEditor::Edit))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render(
        &self,
        comment: &CellComment,
        cell: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
        can_reply: bool,
        busy: bool,
        colors: Colors,
        editor: &WeakEntity<OfficeView>,
        cx: &App,
    ) -> Option<AnyElement> {
        let available = viewport.intersect(&cell);
        if available.is_empty() || viewport.size.width < px(128.) || viewport.size.height < px(96.)
        {
            return None;
        }
        let margin = px(8.);
        let gap = px(5.);
        let width = px(332.).min(viewport.size.width - margin * 2.);
        let top = viewport.top() + margin;
        let bottom = viewport.bottom() - margin;
        let has_draft = !self.data.input.read(cx).value().trim().is_empty();
        let needed_height = if self.is_editing() {
            px(158.)
        } else {
            let controls = if has_draft {
                210.
            } else if can_reply {
                168.
            } else {
                114.
            };
            px(controls + 88. * comment.replies.len().min(3) as f32)
        }
        .min(px(320.))
        .min(bottom - top);
        let right = available.right() + gap;
        let left = available.left() - width - gap;
        let room_on_right = right + width <= viewport.right() - margin;
        let room_on_left = left >= viewport.left() + margin;
        let x = if room_on_right {
            right
        } else if room_on_left {
            left
        } else {
            right.clamp(viewport.left() + margin, viewport.right() - width - margin)
        };
        let below = available.bottom() + gap;
        let above = available.top() - gap;
        let (preferred_y, limit) = if room_on_right || room_on_left {
            (available.top(), bottom)
        } else if below + needed_height <= bottom {
            (below, bottom)
        } else if above - needed_height >= top {
            (above - px(320.), above)
        } else {
            (available.top(), bottom)
        };
        let y = preferred_y.clamp(top, limit - needed_height);
        let max_height = (limit - y).min(px(320.));
        let Target::Cell(_, r, c) = self.data.target else {
            return None;
        };
        let address = format!("{}{}", column_label(c), r + 1);
        let (background, border) = if colors.dark {
            (colors.bg, colors.primary)
        } else {
            (rgb(super::SHEET_BACKGROUND), selection_accent(colors))
        };
        let edit = editor.clone();
        let close = editor.clone();
        let text = comment.root.text.clone();
        let options = Button::new("sheet-comment-options", "Comment actions")
            .size(px(26.))
            .child(icon("ellipsis", 16.))
            .tip("Comment actions")
            .dropdown_menu(move |menu, _, _| {
                let text = text.clone();
                let close = close.clone();
                menu.accessibility_label("Comment actions")
                    .item(
                        PopupMenuItem::new("Copy comment")
                            .icon(icon("copy", 16.))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            }),
                    )
                    .item(
                        PopupMenuItem::new("Close comment")
                            .icon(icon("x", 16.))
                            .on_click(move |_, w, cx| {
                                let _ =
                                    close.update(cx, |view, cx| view.dismiss_sheet_comment(w, cx));
                            }),
                    )
            });
        let root = &comment.root;
        let target = self.data.target;
        let hover_editor = editor.clone();
        let pin_editor = editor.clone();
        let mut card = col()
            .id("sheet-comment-card")
            .debug_selector(|| "sheet-comment-card".into())
            .role(Role::Group)
            .aria_label(format!("Comment on {address}"))
            .track_focus(&self.data.focus)
            .absolute()
            .left(x)
            .top(y)
            .w(width)
            .max_h(max_height)
            .gap_2()
            .p_3()
            .bg(background)
            .text_color(colors.fg)
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .shadow_md()
            .occlude()
            .when(self.is_preview(), |card| {
                card.on_hover(move |hovered, w, cx| {
                    let _ = hover_editor.update(cx, |view, cx| {
                        view.update_sheet_comment_hover(
                            target,
                            CommentHoverArea::Card,
                            *hovered,
                            w,
                            cx,
                        );
                    });
                })
                .capture_any_mouse_down(move |_, _, cx| {
                    let _ = pin_editor.update(cx, |view, cx| {
                        if let Some(card) = view
                            .sheet_comment
                            .as_mut()
                            .filter(|card| card.data.target == target)
                        {
                            card.pin();
                            cx.notify();
                        }
                    });
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .gap_2()
                    .child(avatar(root, px(25.), colors))
                    .child(author(root).flex_1())
                    .child(div().text_xs().text_color(colors.muted).child(address))
                    .when(comment.can_edit() && !self.is_editing(), |header| {
                        header.child(
                            action_button("sheet-comment-edit", "Edit comment", move |_, w, cx| {
                                let _ = edit.update(cx, |view, cx| view.edit_sheet_comment(w, cx));
                            })
                            .size(px(26.))
                            .child(icon("pen", 15.))
                            .tip("Edit comment")
                            .enabled(!busy && !has_draft),
                        )
                    })
                    .child(options),
            )
            .when(comment.is_resolved(), |card| {
                card.child(div().text_xs().text_color(colors.muted).child("Resolved"))
            });
        if !self.is_editing() {
            card = card.child(
                col()
                    .id("sheet-comment-messages")
                    .debug_selector(|| "sheet-comment-messages".into())
                    .track_scroll(&self.data.messages_scroll)
                    .pl(px(33.))
                    .gap_2()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(message(root, colors))
                    .children(comment.replies.iter().enumerate().map(|(index, reply)| {
                        row()
                            .id(("sheet-comment-reply", index))
                            .debug_selector(move || format!("sheet-comment-reply-{index}"))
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
                                    .child(message(reply, colors)),
                            )
                    })),
            );
        }
        if self.is_editing() || can_reply {
            let label = if self.is_editing() {
                "Edit comment"
            } else {
                "Reply"
            };
            let submit_label = if self.is_editing() { "Save" } else { "Reply" };
            let line_height = px(20.);
            let input_height = if self.is_editing() || has_draft {
                px(64.)
            } else {
                line_height + gpui_component::Size::default().input_py() * 2. + px(2.)
            };
            let submit = editor.clone();
            let cancel = editor.clone();
            card = card
                .child(
                    div()
                        .id("sheet-comment-input")
                        .debug_selector(|| "sheet-comment-input".into())
                        .flex_none()
                        .child(
                            Textarea::new(&self.data.input)
                                .aria_label(label)
                                .line_height(line_height)
                                .h(input_height)
                                .disabled(busy),
                        ),
                )
                .when(self.is_editing() || has_draft, |card| {
                    card.child(
                        row()
                            .gap_2()
                            .justify_end()
                            .flex_none()
                            .when(self.is_editing(), |actions| {
                                actions.child(
                                    action_button(
                                        "sheet-comment-cancel",
                                        "Cancel",
                                        move |_, w, cx| {
                                            let _ = cancel.update(cx, |view, cx| {
                                                view.end_sheet_comment_edit(w, cx)
                                            });
                                        },
                                    )
                                    .labeled("", "Cancel")
                                    .h(px(27.))
                                    .enabled(!busy),
                                )
                            })
                            .child(
                                action_button(
                                    "sheet-comment-submit",
                                    submit_label,
                                    move |_, w, cx| {
                                        let _ = submit.update(cx, |view, cx| {
                                            view.submit_sheet_comment(w, cx)
                                        });
                                    },
                                )
                                .labeled("", submit_label)
                                .h(px(27.))
                                .primary()
                                .enabled(!busy && has_draft),
                            ),
                    )
                });
        }
        Some(card.into_any_element())
    }
}

fn author(message: &CommentMessage) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(
            message
                .author
                .clone()
                .unwrap_or_else(|| "Unknown author".into()),
        )
}

fn avatar(message: &CommentMessage, size: Pixels, colors: Colors) -> Div {
    let initial = message
        .author
        .as_deref()
        .and_then(|name| name.trim().chars().next())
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

fn message(message: &CommentMessage, colors: Colors) -> Div {
    let body = if message.text.trim().is_empty() {
        "This comment has no text.".to_owned()
    } else {
        message.text.clone()
    };
    col()
        .gap_1()
        .flex_none()
        .child(
            div()
                .text_sm()
                .line_height(px(19.))
                .whitespace_normal()
                .child(body),
        )
        .when_some(message.timestamp, |message, timestamp| {
            let hour = timestamp.hour() % 12;
            let period = if timestamp.hour() < 12 { "AM" } else { "PM" };
            let date = format!(
                "{} {}, {}, {}:{:02} {period} UTC",
                timestamp.month(),
                timestamp.day(),
                timestamp.year(),
                if hour == 0 { 12 } else { hour },
                timestamp.minute()
            );
            message.child(div().text_xs().text_color(colors.muted).child(date))
        })
}

#[cfg(test)]
mod tests;
