//! Worksheet comment navigation and deletion.

use gpui::{App, Context, Div, Window, div, prelude::*, px, uniform_list};
use gpui_component::WindowExt as _;
use ui::{Colors, action_button, col, icon};

use super::{CommentEditor, CommentMode, Edits, OfficeView, Target, column_label};
use crate::render::short_text;

impl OfficeView {
    pub(in crate::render) fn open_sheet_comment_list(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_sheet_comments_panel(w, cx);
    }

    pub(in crate::render) fn sheet_review_comments(&self, c: Colors, cx: &Context<Self>) -> Div {
        let sheet = self.index;
        let cells = self
            .workbook_session()
            .map(|book| book.cell_comment_positions(sheet))
            .unwrap_or_default();
        if cells.is_empty() {
            return col()
                .p_2()
                .text_color(c.muted)
                .child("No comments or notes on this sheet.");
        }
        let count = cells.len();
        col()
            .debug_selector(|| "sheets-comment-review".into())
            .child(
                uniform_list(
                    "sheets-comment-results",
                    count,
                    cx.processor(move |view, visible: std::ops::Range<usize>, _, cx| {
                        let Some(book) = view.workbook_session().filter(|_| sheet == view.index)
                        else {
                            return Vec::new();
                        };
                        visible
                            .filter_map(|index| {
                                let &(row, column) = cells.get(index)?;
                                let comment = book.cell_comment_thread(sheet, row, column)?;
                                let address = format!("{}{}", column_label(column), row + 1);
                                let text = short_text(&comment.root.text, 180);
                                let target = Target::Cell(sheet, row, column);
                                let symbol = if comment.is_thread() {
                                    "message-square"
                                } else {
                                    "bookmark"
                                };
                                Some(
                                    action_button(
                                        ("sheets-comment-result", index),
                                        format!("{address}: {text}"),
                                        cx.listener(move |view, _, w, cx| {
                                            view.open_review_comment(row, column, w, cx)
                                        }),
                                    )
                                    .w_full()
                                    .h(px(48.))
                                    .px_2()
                                    .gap_2()
                                    .justify_start()
                                    .selected(view.selection == Some(target))
                                    .child(icon(symbol, 16.).text_color(c.accent).flex_none())
                                    .child(
                                        col()
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(c.muted)
                                                    .truncate()
                                                    .child(address),
                                            )
                                            .child(div().truncate().child(text)),
                                    ),
                                )
                            })
                            .collect()
                    }),
                )
                .h(px(48. * count.min(9) as f32))
                .w_full(),
            )
    }

    pub(in crate::render) fn navigate_sheet_comment(
        &mut self,
        next: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(book) = self.workbook_session() else {
            return;
        };
        let cells = book.cell_comment_positions(self.index);
        let anchor = self.selection.and_then(|target| match target {
            Target::Cell(sheet, row, column) if sheet == self.index => Some((row, column)),
            _ => None,
        });
        let candidate = if next {
            cells
                .iter()
                .copied()
                .find(|cell| anchor.is_none_or(|start| *cell > start))
                .or_else(|| cells.first().copied())
        } else {
            cells
                .iter()
                .rev()
                .copied()
                .find(|cell| anchor.is_none_or(|start| *cell < start))
                .or_else(|| cells.last().copied())
        };
        if let Some((row, column)) = candidate {
            self.open_review_comment(row, column, w, cx);
        } else {
            self.set_sheet_error(anyhow::anyhow!("No comments or notes on this sheet."), cx);
        }
    }

    fn review_comment_draft_changed(&self, cx: &App) -> bool {
        let Some(card) = self.sheet_comment.as_ref() else {
            return false;
        };
        let CommentMode::Pinned(mode) = card.mode else {
            return false;
        };
        let input = card.data.input.read(cx).value();
        if matches!(mode, CommentEditor::Edit) {
            let Target::Cell(sheet, row, column) = card.target() else {
                return false;
            };
            return self
                .workbook_session()
                .and_then(|book| book.cell_comment(sheet, row, column))
                .is_some_and(|original| original != input.as_str());
        }
        !input.trim().is_empty()
    }

    fn allow_comment_review_action(&mut self, cx: &mut Context<Self>) -> bool {
        if self.review_comment_draft_changed(cx) {
            self.set_sheet_error(
                anyhow::anyhow!("Save or cancel the comment draft first."),
                cx,
            );
            return false;
        }
        !self.sheets.grid.inline_active() && self.allow_navigation(cx)
    }

    fn open_review_comment(
        &mut self,
        row: u32,
        column: u32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = Target::Cell(self.index, row, column);
        if self
            .sheet_comment
            .as_ref()
            .is_some_and(|card| card.target() == target && !card.is_preview())
        {
            self.open_sheet_comment(target, w, cx);
        } else if self.allow_comment_review_action(cx) {
            self.show_cell_comment(target, w, cx);
        }
    }

    pub(in crate::render) fn can_delete_selected_comment(&self) -> bool {
        self.selected_comment().is_some()
    }

    fn selected_comment(&self) -> Option<(usize, u32, u32)> {
        let Target::Cell(sheet, row, column) = self.selection? else {
            return None;
        };
        let book = self.workbook_session()?;
        (!book.sheet_protected(sheet) && book.cell_comment_thread(sheet, row, column).is_some())
            .then_some((sheet, row, column))
    }

    pub(in crate::render) fn confirm_delete_selected_comment(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_comment_review_action(cx) {
            return;
        }
        let Some((sheet, row, column)) = self.selected_comment() else {
            return;
        };
        let revision = self.history.revision();
        let address = format!("{}{}", column_label(column), row + 1);
        let title = format!("Delete comment or note on {address}?");
        let editor = cx.weak_entity();
        w.defer(cx, move |w, cx| {
            w.open_dialog(cx, move |dialog, _, cx| {
                let editor = editor.clone();
                let delete = action_button(
                    "sheets-delete-comment-confirm",
                    "Delete",
                    move |_, w, cx| {
                        w.close_dialog(cx);
                        let _ = editor.update(cx, |view, cx| {
                            if view.history.revision() == revision
                                && view.selected_comment() == Some((sheet, row, column))
                            {
                                view.delete_review_comment(sheet, row, column, w, cx);
                            }
                        });
                    },
                )
                .danger()
                .labeled("", "Delete");
                ui::dialog::form(
                    dialog,
                    "sheets-delete-comment",
                    title.clone(),
                    div().child("This removes the comment or note and any replies."),
                    delete,
                    ui::palette(cx),
                )
                .width(px(370.))
            });
        });
    }

    fn delete_review_comment(
        &mut self,
        sheet: usize,
        row: u32,
        column: u32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                let changed = book.delete_cell_comment(sheet, row, column)?;
                Ok(changed.then_some(book))
            },
            move |view, result, w, cx| {
                if let (Some(opened), Some(book)) = (&mut view.opened, result) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    if view
                        .sheet_comment
                        .as_ref()
                        .is_some_and(|card| card.target() == Target::Cell(sheet, row, column))
                    {
                        view.dismiss_sheet_comment(w, cx);
                    }
                    view.refresh_sheet_results(w, cx);
                    cx.notify();
                }
            },
        );
    }
}
