use gpui::{App, Context, Window};

use super::{MAX_ZOOM, MIN_ZOOM, OfficeView};

impl OfficeView {
    pub(super) fn zoom_to_sheet_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let (Some(range), Some(book)) = (self.selected_range(), self.workbook_session()) else {
            return;
        };
        let range = range.including_merges(book.sheet_layout(self.index));
        if let Some(zoom) = self.sheets.grid.fit_selection(range, MIN_ZOOM, MAX_ZOOM) {
            self.set_sheet_zoom(zoom, w, cx);
            self.origin = self.sheets.grid.origin();
        }
    }

    pub(super) fn toggle_sheet_formula_bar_visibility(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sheets.formula_bar_visible = !self.sheets.formula_bar_visible;
        cx.notify();
    }

    pub(super) fn show_sheet_formula_bar(&self, w: &Window, cx: &App) -> bool {
        self.sheets.formula_bar_visible
            || (self.editing_cell(w, cx)
                && (self.browsing_formula_sheet() || !self.sheets.grid.inline_active()))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};

    use crate::{OfficeView, Root, Target, document::GRID_ROWS};

    #[gpui::test]
    fn zoom_to_selection_uses_both_axes_and_keeps_the_selected_range(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            editor.update(cx, |book, cx| {
                book.go_to_range((0, 50, 20), (0, 50, 70), w, cx);
                book.zoom_to_sheet_selection(w, cx);
                assert!(book.sheets.zoom < 100.);
                assert_eq!(book.sheets.grid.origin(), (50, 20));
                assert_eq!(book.selected_range().unwrap().last, (50, 70));

                book.go_to_range((0, 50, 20), (0, 300, 20), w, cx);
                book.zoom_to_sheet_selection(w, cx);
                assert!(book.sheets.zoom < 100.);
                assert_eq!(book.sheets.grid.origin(), (50, 20));
                assert_eq!(book.selected_range().unwrap().last, (300, 20));

                book.go_to_range((0, 0, 20), (0, GRID_ROWS - 1, 20), w, cx);
                book.zoom_to_sheet_selection(w, cx);
                assert_eq!(book.sheets.zoom, super::MAX_ZOOM);
            });
        });
    }

    #[gpui::test]
    fn hiding_the_formula_bar_keeps_a_pending_draft_visible(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.select(Target::Cell(0, 0, 0), w, cx);
                book.input
                    .update(cx, |input, cx| input.set_value("=1+1", w, cx));
                book.toggle_sheet_formula_bar_visibility(w, cx);
            });
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("sheets-formula-bar").is_some());
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                assert_eq!(book.input.read(cx).value().as_str(), "=1+1");
                book.revert_draft(w, cx);
                book.sheets.grid.focus(w, cx);
            });
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("sheets-formula-bar").is_none());
    }
}
