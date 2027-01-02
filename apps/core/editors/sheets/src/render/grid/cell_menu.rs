use std::{cell::Cell, rc::Rc};

use gpui::{prelude::*, *};
use gpui_component::menu::{ContextMenu, ContextMenuExt as _, PopupMenu};

use super::{
    OfficeView, Position, Target,
    header_menu::{Copy, Cut, FormatCells, Paste, menu_item},
};
use crate::render::ranges::cell_paste::paste_special_submenu;

mod data;
#[cfg(test)]
mod tests;
mod thesaurus;

impl OfficeView {
    pub(super) fn worksheet_cell_menu(
        &self,
        grid: Stateful<Div>,
        cx: &Context<Self>,
    ) -> ContextMenu<Stateful<Div>> {
        // Keep one menu trigger for the grid. The right-button event supplies
        // the cell under the pointer. Shift+F10 uses the active cell.
        let pending = Rc::new(Cell::new(None));
        let editor = cx.weak_entity();
        grid.on_mouse_down(MouseButton::Right, {
            let pending = pending.clone();
            let editor = editor.clone();
            move |event, w, cx| {
                // Select and focus the grid before the popup captures the
                // focus it should restore when dismissed.
                let state = editor
                    .update(cx, |view, cx| {
                        view.prepare_cell_menu(Some(event.position), w, cx)
                    })
                    .ok()
                    .flatten();
                pending.set(Some(state));
            }
        })
        .context_menu(move |menu, w, cx| {
            let state = pending.take().unwrap_or_else(|| {
                editor
                    .update(cx, |view, cx| view.prepare_cell_menu(None, w, cx))
                    .ok()
                    .flatten()
            });
            let Some((cell, focus)) = state else {
                return menu;
            };
            build_menu(menu.action_context(focus), &editor, cell, w, cx)
        })
    }

    fn prepare_cell_menu(
        &mut self,
        at: Option<Point<Pixels>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Position, FocusHandle)> {
        if self.sheets.grid.inline_active() || !self.allow_navigation(cx) {
            return None;
        }
        let (row, column) = match at {
            Some(at) => self.sheets.grid.scroll.cell_at(at)?,
            None if self.sheets.grid.focus.is_focused(w) && !self.has_selected_drawing() => {
                let Target::Cell(_, row, column) = self.selection? else {
                    return None;
                };
                (row, column)
            }
            None => return None,
        };
        let cell = self.resolve_merge_anchor(row, column);
        self.dismiss_sheet_comment(w, cx);
        self.sheets.grid.clear_drawing_selection();
        if !self
            .selected_range()
            .is_some_and(|range| range.contains(cell))
        {
            self.select(Target::Cell(self.index, cell.0, cell.1), w, cx);
        }
        self.sheets.grid.focus(w, cx);
        cx.notify();
        Some((cell, self.sheets.grid.focus.clone()))
    }
}

fn build_menu(
    menu: PopupMenu,
    editor: &WeakEntity<OfficeView>,
    cell: Position,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(view) = editor.upgrade() else {
        return menu;
    };
    let view = view.read(cx);
    let Some(book) = view.workbook_session() else {
        return menu;
    };
    let sheet = view.index;
    let (row, column) = cell;
    let target = Target::Cell(sheet, row, column);
    let editable = view.can_edit_selected_cell();
    let can_paste = view.paste_special_modes(cx).0;
    let can_shift = !book.sheet_protected(sheet);
    let can_format = view.can_format_sheet_selection();
    let can_edit_cell_layout = book.can_format_cell(sheet, row, column);
    let has_comment = book.cell_comment_thread(sheet, row, column).is_some();
    let has_link = book.hyperlink_destination(sheet, row, column).is_some();
    let can_define_name = book.can_edit_sheet_structure();
    let can_pick_value = book.can_edit_cell(sheet, row, column);
    let can_show_thesaurus = thesaurus::can_show_thesaurus(view, target);
    let can_cut = editable && view.grouped_worksheet_targets().len() == 1;
    let max_height = (w.viewport_size().height - px(16.)).max(px(32.));

    let menu = menu
        .accessibility_label("Cell actions")
        .min_w(px(200.))
        .max_h(max_height)
        .scrollable(true)
        .item(
            menu_item(editor, "Cut", OfficeView::cut_cells)
                .action(Box::new(Cut))
                .disabled(!can_cut),
        )
        .item(menu_item(editor, "Copy", OfficeView::copy_cells).action(Box::new(Copy)))
        .item(
            menu_item(editor, "Paste", OfficeView::paste_cells)
                .action(Box::new(Paste))
                .disabled(!can_paste),
        );
    let menu = paste_special_submenu(menu, editor, can_paste, w, cx);
    let menu = menu
        .separator()
        .item(
            menu_item(editor, "Thesaurus…", move |view, w, cx| {
                thesaurus::show_thesaurus(view, target, w, cx);
            })
            .disabled(!can_show_thesaurus),
        )
        .separator()
        .item(
            menu_item(editor, "Insert…", |view, w, cx| {
                view.show_cell_shift(true, w, cx)
            })
            .disabled(!can_shift),
        )
        .item(
            menu_item(editor, "Delete…", |view, w, cx| {
                view.show_cell_shift(false, w, cx)
            })
            .disabled(!can_shift),
        )
        .item(menu_item(editor, "Clear Contents", OfficeView::clear_cells).disabled(!editable))
        .separator();
    data::with_data_menus(menu, editor, cell, w, cx)
        .separator()
        .item(if has_comment {
            menu_item(editor, "Show Comment", move |view, w, cx| {
                view.show_cell_comment(target, w, cx);
            })
        } else {
            menu_item(editor, "Insert Comment", move |view, w, cx| {
                view.new_sheet_thread(target, w, cx);
            })
            .disabled(!can_edit_cell_layout)
        })
        .separator()
        .item(
            menu_item(editor, "Format Cells…", OfficeView::show_format_cells)
                .action(Box::new(FormatCells))
                .disabled(!can_format),
        )
        .item(
            menu_item(editor, "Pick From Drop-down List…", move |view, w, cx| {
                if !view.open_cell_value_list(cell, w, cx) {
                    view.set_sheet_error(
                        anyhow::anyhow!("This column has no values to choose from."),
                        cx,
                    );
                }
            })
            .disabled(!can_pick_value),
        )
        .item(
            menu_item(editor, "Define Name…", OfficeView::open_define_name)
                .disabled(!can_define_name),
        )
        .separator()
        .item(
            menu_item(editor, "Hyperlink…", move |view, w, cx| {
                view.open_sheet_insert_link_at(target, w, cx);
            })
            .disabled(!can_edit_cell_layout),
        )
        .item(
            menu_item(editor, "Open Hyperlink", move |view, w, cx| {
                view.follow_cell_hyperlink(target, w, cx);
            })
            .disabled(!has_link),
        )
}
