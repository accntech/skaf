use std::ops::Range;

use gpui::{App, Context, Focusable, Window};

use super::{OfficeView, ranges::CellRange};
use crate::document::{Target, column_label};

type Cell = (u32, u32);

#[derive(Default)]
pub(crate) struct FormulaReferences {
    sheet: Option<usize>,
    drag: Option<ReferenceDrag>,
    picked: Option<PickedReference>,
}

struct ReferenceDrag {
    sheet: usize,
    anchor: Cell,
    end: Cell,
    replace: Range<usize>,
}

struct PickedReference {
    sheet: usize,
    anchor: Cell,
    end: Cell,
    span: Range<usize>,
    text: String,
}

impl PickedReference {
    fn can_replace(&self, text: &str, selection: &Range<usize>) -> bool {
        text.get(self.span.clone()) == Some(self.text.as_str())
            && (*selection == self.span
                || (selection.is_empty() && selection.start == self.span.end))
    }
}

impl OfficeView {
    pub(super) fn displayed_sheet(&self) -> usize {
        self.formula_references.sheet.unwrap_or(self.index)
    }

    pub(crate) fn browsing_formula_sheet(&self) -> bool {
        self.formula_references.sheet.is_some()
    }

    fn reference_slot(&self, w: &Window, cx: &App) -> Option<Range<usize>> {
        let input = self.input.read(cx);
        let editing = input.focus_handle(cx).is_focused(w)
            || self.sheets.grid.inline_active()
            || self.draft_changed(cx)
            || self.browsing_formula_sheet();
        if !self.can_edit_selected_cell() || !editing || self.selected_cell_uses_text_format() {
            return None;
        }
        let text = input.value();
        let selection = input.selected_range();
        self.formula_references
            .picked
            .as_ref()
            .filter(|picked| picked.can_replace(&text, &selection))
            .map(|picked| picked.span.clone())
            .or_else(|| insertion_slot(&text, selection))
    }

    pub(super) fn try_show_reference_sheet(
        &mut self,
        sheet: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if sheet == self.displayed_sheet()
            || self.reference_slot(w, cx).is_none()
            || !self
                .workbook_session()
                .is_some_and(|book| book.has_cell_grid(sheet))
        {
            return false;
        }
        if !self.browsing_formula_sheet() {
            self.origin = self.sheets.grid.origin();
            self.remember_sheet_view();
        }
        self.formula_references.sheet = (sheet != self.index).then_some(sheet);
        self.show_sheet_grid(sheet, w, cx);
        // Keep the editor anchored on the original cell and show its draft in
        // the formula bar while another worksheet is in view.
        self.input.update(cx, |input, cx| input.focus(w, cx));
        cx.notify();
        true
    }

    pub(super) fn begin_formula_reference(
        &mut self,
        target: Target,
        extend: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Target::Cell(sheet, row, column) = target else {
            return false;
        };
        let Some(replace) = self.reference_slot(w, cx) else {
            return false;
        };
        let end = (row, column);
        let anchor = self
            .formula_references
            .picked
            .as_ref()
            .filter(|picked| extend && picked.sheet == sheet && picked.span == replace)
            .map_or(end, |picked| picked.anchor);
        self.formula_references.drag = Some(ReferenceDrag {
            sheet,
            anchor,
            end,
            replace,
        });
        cx.notify();
        true
    }

    pub(super) fn update_formula_reference(&mut self, end: Cell, cx: &mut Context<Self>) -> bool {
        let Some(drag) = &mut self.formula_references.drag else {
            return false;
        };
        if drag.end != end {
            drag.end = end;
            cx.notify();
        }
        true
    }

    pub(super) fn insert_formula_reference(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.formula_references.drag.take() else {
            return;
        };
        let Some(name) = self
            .workbook_session()
            .and_then(|book| book.sheet_names().get(drag.sheet))
        else {
            return;
        };
        let text = format_reference(
            (drag.sheet != self.index).then_some(name.as_str()),
            CellRange::new(drag.anchor, drag.end),
        );
        let span = drag.replace.start..drag.replace.start + text.len();
        self.input.update(cx, |input, cx| {
            input.set_selected_range(drag.replace, cx);
            input.replace(text.clone(), w, cx);
            input.focus(w, cx);
        });
        self.formula_references.picked = Some(PickedReference {
            sheet: drag.sheet,
            anchor: drag.anchor,
            end: drag.end,
            span,
            text,
        });
        cx.notify();
    }

    pub(super) fn picked_formula_range(&self, cx: &App) -> Option<CellRange> {
        let sheet = self.displayed_sheet();
        if let Some(drag) = &self.formula_references.drag {
            return (drag.sheet == sheet).then(|| CellRange::new(drag.anchor, drag.end));
        }
        let picked = self.formula_references.picked.as_ref()?;
        let input = self.input.read(cx);
        (picked.sheet == sheet && picked.can_replace(&input.value(), &input.selected_range()))
            .then(|| CellRange::new(picked.anchor, picked.end))
    }

    pub(crate) fn finish_formula_references(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.formula_references).sheet.is_some() {
            self.show_sheet_grid(self.index, w, cx);
        }
    }
}

fn insertion_slot(text: &str, selection: Range<usize>) -> Option<Range<usize>> {
    let before = text.get(..selection.start)?;
    let after = text.get(selection.end..)?;
    if !before.starts_with('=') {
        return None;
    }
    let mut quoted = None;
    let mut chars = before.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(quote) = quoted {
            if ch == quote && chars.next_if_eq(&quote).is_none() {
                quoted = None;
            }
        } else if matches!(ch, '"' | '\'') {
            quoted = Some(ch);
        }
    }
    let operand_separator = |ch| {
        matches!(
            ch,
            '=' | '+' | '-' | '*' | '/' | '^' | '&' | '<' | '>' | '(' | ',' | ';' | ':'
        )
    };
    (quoted.is_none()
        && before.trim_end().ends_with(operand_separator)
        && after
            .trim_start()
            .chars()
            .next()
            .is_none_or(|ch| ch == ')' || ch == '%' || (ch != '(' && operand_separator(ch))))
    .then_some(selection)
}

fn format_reference(sheet: Option<&str>, range: CellRange) -> String {
    let mut reference = String::new();
    if let Some(sheet) = sheet {
        let plain = sheet.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
            && sheet
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.'));
        if plain {
            reference.push_str(sheet);
        } else {
            reference.push('\'');
            reference.push_str(&sheet.replace('\'', "''"));
            reference.push('\'');
        }
        reference.push('!');
    }
    reference.push_str(&format!(
        "{}{}",
        column_label(range.first.1),
        range.first.0 + 1
    ));
    if range.last != range.first {
        reference.push_str(&format!(
            ":{}{}",
            column_label(range.last.1),
            range.last.0 + 1
        ));
    }
    reference
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PreparedOffice, Root};
    use gpui::{
        AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size,
    };
    use gpui_component::input::Position;
    use skaf_sheets_engine::{CellValue, WorkbookSession};

    #[test]
    fn picking_requires_an_operand_position_and_quotes_sheet_names() {
        assert_eq!(insertion_slot("=SUM()", 5..5), Some(5..5));
        assert_eq!(insertion_slot("=A1+B2", 4..6), Some(4..6));
        assert_eq!(insertion_slot("=A1+B2", 6..6), None);
        assert_eq!(insertion_slot("=\"a+b\"", 4..4), None);
        assert_eq!(insertion_slot("='a+b'!C1", 4..4), None);
        assert_eq!(
            format_reference(Some("Year's data"), CellRange::new((2, 3), (0, 1))),
            "'Year''s data'!B1:D3",
        );
    }

    #[gpui::test]
    fn clicks_and_drags_pick_references_without_leaving_the_formula_cell(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("formula-references.xlsx");
        let mut book =
            WorkbookSession::open(skaf_sheets_engine::new_workbook().unwrap().into()).unwrap();
        let second_sheet = book.add_sheet().unwrap();
        book.set_cell(0, 0, 0, CellValue::Number(3.)).unwrap();
        book.set_cell(0, 1, 0, CellValue::Number(4.)).unwrap();
        book.set_cell(second_sheet, 0, 1, CellValue::Number(12.))
            .unwrap();
        let second_name = book.sheet_names()[second_sheet].clone();
        std::fs::write(&path, book.save_bytes().unwrap()).unwrap();
        let prepared = PreparedOffice::open(path).unwrap();

        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let workbook = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
            editor = Some(workbook.clone());
            Root::new(workbook, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        draw(&mut view);

        let d1 = view.debug_bounds("sheet-cell-D1").unwrap().center();
        view.simulate_click(d1, Modifiers::default());
        view.simulate_keystrokes("f2");
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.input.update(cx, |input, cx| {
                    input.set_value("=SUM()", w, cx);
                    input.set_cursor_position(Position::new(0, 5), w, cx);
                });
            });
        });
        draw(&mut view);
        let a1 = view.debug_bounds("sheet-cell-A1").unwrap().center();
        let a2 = view.debug_bounds("sheet-cell-A2").unwrap().center();
        view.simulate_click(a1, Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| {
            assert_eq!(editor.read(cx).input.read(cx).value().as_str(), "=SUM(A1)")
        });
        view.simulate_mouse_down(a1, MouseButton::Left, Modifiers::default());
        view.simulate_mouse_move(a2, MouseButton::Left, Modifiers::default());
        view.simulate_mouse_up(a2, MouseButton::Left, Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.selection, Some(Target::Cell(0, 0, 3)));
            assert_eq!(book.input.read(cx).value().as_str(), "=SUM(A1:A2)");
        });
        view.simulate_keystrokes("enter");
        draw(&mut view);
        view.update(|_, cx| {
            assert_eq!(
                editor.read(cx).value(Target::Cell(0, 0, 3)).unwrap().text,
                "7"
            );
        });

        view.simulate_keystrokes("f2");
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.input.update(cx, |input, cx| {
                    input.set_value("=", w, cx);
                    input.set_cursor_position(Position::new(0, 1), w, cx);
                });
            });
        });
        draw(&mut view);
        let tab = view.debug_bounds("worksheet-tab-1").unwrap().center();
        view.simulate_click(tab, Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.displayed_sheet(), second_sheet);
            assert_eq!(book.selection, Some(Target::Cell(0, 1, 3)));
        });
        let b1 = view.debug_bounds("sheet-cell-B1").unwrap().center();
        view.simulate_click(b1, Modifiers::default());
        draw(&mut view);
        view.update(|_, cx| {
            assert_eq!(
                editor.read(cx).input.read(cx).value().as_str(),
                format!("={second_name}!B1")
            );
        });
        view.simulate_keystrokes("enter");
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.displayed_sheet(), 0);
            assert_eq!(book.value(Target::Cell(0, 1, 3)).unwrap().text, "12");
            assert_eq!(book.selection, Some(Target::Cell(0, 2, 3)));
        });

        view.simulate_keystrokes("f2");
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.input.update(cx, |input, cx| {
                    input.set_value("=", w, cx);
                    input.set_cursor_position(Position::new(0, 1), w, cx);
                });
            });
        });
        draw(&mut view);
        let tab = view.debug_bounds("worksheet-tab-1").unwrap().center();
        view.simulate_click(tab, Modifiers::default());
        draw(&mut view);
        let b1 = view.debug_bounds("sheet-cell-B1").unwrap().center();
        view.simulate_click(b1, Modifiers::default());
        view.simulate_keystrokes("escape");
        draw(&mut view);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert_eq!(book.displayed_sheet(), 0);
            assert_eq!(book.selection, Some(Target::Cell(0, 2, 3)));
            assert!(book.value(Target::Cell(0, 2, 3)).is_none());
            assert!(!book.draft_changed(cx));
        });
    }
}
