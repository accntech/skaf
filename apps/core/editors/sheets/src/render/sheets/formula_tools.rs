use gpui::{Context, Window};
use skaf_sheets_engine::FunctionHelp;

use super::{OfficeView, SheetPanel};
use crate::document::Edits;

mod trace;
mod watch;
pub(super) use skaf_sheets_engine::FormulaTraceDirection;
pub(super) use trace::TraceState;
pub(super) use watch::WatchWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::render) enum FunctionCategory {
    Recent,
    Financial,
    Logical,
    Text,
    DateTime,
    LookupReference,
    MathTrig,
    More,
}

impl FunctionCategory {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Recent => "Recently Used",
            Self::Financial => "Financial",
            Self::Logical => "Logical",
            Self::Text => "Text",
            Self::DateTime => "Date & Time",
            Self::LookupReference => "Lookup & Reference",
            Self::MathTrig => "Math & Trig",
            Self::More => "More Functions",
        }
    }

    pub(super) fn symbol(self) -> &'static str {
        match self {
            Self::Recent => "star",
            Self::Financial => "database",
            Self::Logical => "list-checks",
            Self::Text => "type",
            Self::DateTime => "calendar",
            Self::LookupReference => "search",
            Self::MathTrig => "sum",
            Self::More => "equation",
        }
    }

    pub(super) fn rank(self, function: &FunctionHelp, recent: &[String]) -> Option<usize> {
        let category = function.category.as_str();
        let matches = match self {
            Self::Recent => return recent.iter().position(|name| name == &function.name),
            Self::Financial => category == "Financial",
            Self::Logical => category == "Logical",
            Self::Text => category == "Text",
            Self::DateTime => category == "DateTime",
            Self::LookupReference => category == "Lookup",
            Self::MathTrig => category == "MathTrig",
            Self::More => !matches!(
                category,
                "Financial" | "Logical" | "Text" | "DateTime" | "Lookup" | "MathTrig"
            ),
        };
        matches.then_some(0)
    }
}

impl OfficeView {
    pub(super) fn open_sheet_function_category(
        &mut self,
        category: FunctionCategory,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_sheet_panel(SheetPanel::Functions, w, cx);
        self.sheets.function_category = Some(category);
    }

    pub(in crate::render) fn recalculate_current_sheet(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let sheet = self.index;
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                book.recalculate_sheet(sheet)?;
                Ok(book)
            },
            |view, book, w, cx| {
                if let Some(opened) = &mut view.opened {
                    opened.edits = Edits::Workbook(book);
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px, size};
    use skaf_sheets_engine::{CellMerge, CellValue};

    use crate::{Root, Target};

    #[test]
    fn function_categories_use_the_engine_catalog_and_recent_order() {
        let library = skaf_sheets_engine::function_library().unwrap();
        for (category, example) in [
            (FunctionCategory::Financial, "PMT"),
            (FunctionCategory::Logical, "IF"),
            (FunctionCategory::Text, "LEFT"),
            (FunctionCategory::DateTime, "TODAY"),
            (FunctionCategory::LookupReference, "XLOOKUP"),
            (FunctionCategory::MathTrig, "SUM"),
            (FunctionCategory::More, "AVERAGE"),
        ] {
            let function = library
                .iter()
                .find(|function| function.name == example)
                .unwrap();
            assert_eq!(category.rank(function, &[]), Some(0), "{example}");
        }
        let recent = vec!["LEFT".to_owned(), "SUM".to_owned()];
        let sum = library
            .iter()
            .find(|function| function.name == "SUM")
            .unwrap();
        let today = library
            .iter()
            .find(|function| function.name == "TODAY")
            .unwrap();
        assert_eq!(FunctionCategory::Recent.rank(sum, &recent), Some(1));
        assert_eq!(FunctionCategory::Recent.rank(today, &recent), None);
    }

    #[gpui::test]
    fn function_category_search_and_named_range_picker_use_the_active_cell(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1100.), px(680.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                let mut workbook = view.workbook_session().unwrap().clone();
                workbook.edit_cell(0, 0, 0, CellValue::Number(12.)).unwrap();
                workbook
                    .define_range(
                        "Revenue",
                        0,
                        CellMerge {
                            first_row: 0,
                            first_col: 0,
                            last_row: 0,
                            last_col: 0,
                        },
                    )
                    .unwrap();
                view.opened.as_mut().unwrap().edits = Edits::Workbook(workbook);
                view.select(Target::Cell(0, 0, 1), w, cx);
                view.open_sheet_function_category(FunctionCategory::Financial, w, cx);
                view.sheets
                    .query
                    .update(cx, |query, cx| query.set_value("XLOOKUP", w, cx));
            });
            w.draw(cx).clear(cx);
        });
        assert!(visual.debug_bounds("sheets-function-XLOOKUP").is_none());
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.sheets
                    .query
                    .update(cx, |query, cx| query.set_value("PMT", w, cx));
            });
            w.draw(cx).clear(cx);
        });
        assert!(visual.debug_bounds("sheets-function-PMT").is_some());
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| view.use_sheet_name_in_formula(w, cx));
            w.draw(cx).clear(cx);
        });
        let insert = visual.debug_bounds("sheets-paste-name-apply").unwrap();
        visual.simulate_click(insert.center(), Modifiers::default());
        visual.run_until_parked();
        visual.update(|_, cx| {
            let view = editor.read(cx);
            assert_eq!(view.selection, Some(Target::Cell(0, 0, 1)));
            assert_eq!(view.input.read(cx).value().as_str(), "=Revenue");
        });
    }
}
