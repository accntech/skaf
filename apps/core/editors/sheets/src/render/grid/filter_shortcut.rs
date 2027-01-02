use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use gpui::{App, Context, Window, div, prelude::*, px};
use gpui_component::{WindowExt as _, input::InputState};
use skaf_sheets_engine::{AutoFilterRule, CellMerge};
use ui::{Checkbox, action_button, col};

use super::{OfficeView, Position};
use crate::document::Edits;

mod advanced;

impl OfficeView {
    pub(in crate::render) fn toggle_sheet_filter(
        &mut self,
        (row, col): Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let sheet = self.index;
        let range = self
            .selected_range()
            .map(|range| CellMerge {
                first_row: range.first.0,
                first_col: range.first.1,
                last_row: range.last.0,
                last_col: range.last.1,
            })
            .unwrap_or(CellMerge {
                first_row: row,
                first_col: col,
                last_row: row,
                last_col: col,
            });
        let range = if range.first_row == range.last_row && range.first_col == range.last_col {
            let data = book.row_extents(sheet).unwrap_or_default();
            match (data.first_key_value(), data.last_key_value()) {
                (Some((&first, _)), Some((&last, _))) if first <= row && row <= last => CellMerge {
                    first_row: first,
                    first_col: book
                        .occupied_cell_positions(sheet, first, first)
                        .map(|(_, col)| col)
                        .min()
                        .unwrap_or(col),
                    last_row: last,
                    last_col: data.values().copied().max().unwrap_or(col),
                },
                _ => range,
            }
        } else {
            range
        };
        self.run(
            w,
            cx,
            move || {
                book.toggle_sheet_auto_filter(sheet, range)?;
                Ok(book)
            },
            |view, book, w, cx| {
                if let Some(opened) = &mut view.opened {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.sheets.grid.focus(w, cx);
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }

    pub(in crate::render) fn open_sheet_filter(
        &mut self,
        (row, column): Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let sheet = self.index;
        let Some(filter) = self
            .workbook_session()
            .and_then(|book| book.auto_filter(sheet, row, column))
        else {
            return false;
        };
        if !self.allow_navigation(cx) {
            return true;
        }

        let date_labels = if crate::render::sheets::document_properties::group_filter_dates(cx) {
            self.workbook_session()
                .map(|book| book.auto_filter_date_labels(sheet, row, column))
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        let colors = ui::palette(cx);
        let selected = Rc::new(RefCell::new(
            filter
                .selected
                .clone()
                .unwrap_or_else(|| filter.values.clone())
                .into_iter()
                .collect::<BTreeSet<_>>(),
        ));
        let select_blanks = Rc::new(Cell::new(filter.blanks_selected));
        let editor = cx.weak_entity();
        let search = cx.new(|cx| InputState::new(w, cx).placeholder("Search values"));
        w.open_dialog(cx, move |dialog, _, app| {
            let apply = {
                let selected = selected.clone();
                let select_blanks = select_blanks.clone();
                let editor = editor.clone();
                move |clear: bool, w: &mut Window, cx: &mut App| {
                    let entries = (!clear).then(|| selected.borrow().iter().cloned().collect());
                    let blanks = select_blanks.get();
                    let _ = editor.update(cx, |view, cx| {
                        view.apply_sheet_filter(sheet, (row, column), entries, blanks, w, cx);
                    });
                }
            };
            let all = {
                let selected = selected.clone();
                let select_blanks = select_blanks.clone();
                let options = filter.values.clone();
                Checkbox::new(
                    "sheets-filter-select-all",
                    "Select all",
                    selected.borrow().len() == options.len()
                        && (!filter.has_blanks || select_blanks.get()),
                    {
                        let selected = selected.clone();
                        let select_blanks = select_blanks.clone();
                        move |check, w, _| {
                            *selected.borrow_mut() = if *check {
                                options.iter().cloned().collect()
                            } else {
                                BTreeSet::new()
                            };
                            select_blanks.set(*check);
                            w.refresh();
                        }
                    },
                )
            };
            let advanced_rule = filter.rule.clone();
            let (advanced_editor, advanced_position) = (editor.clone(), (row, column));
            let mut contents = col()
                .gap_2()
                .child(
                    action_button("sheets-clear-filter", "Clear Filter", {
                        let apply = apply.clone();
                        move |_, w, cx| {
                            w.close_dialog(cx);
                            apply(true, w, cx);
                        }
                    })
                    .labeled("funnel-clear", "Clear Filter")
                    .outline()
                    .enabled(filter.has_rule),
                )
                .child(
                    action_button(
                        "sheets-advanced-filter",
                        "Custom filter",
                        move |_, w, cx| {
                            w.close_dialog(cx);
                            let rule = advanced_rule.clone();
                            let editor = advanced_editor.clone();
                            w.defer(cx, move |w, cx| {
                                let _ = editor.update(cx, |view, cx| {
                                    view.open_advanced_filter(sheet, advanced_position, rule, w, cx)
                                });
                            });
                        },
                    )
                    .labeled("funnel-advanced", "Custom filter")
                    .outline()
                    .debug_selector(|| "sheets-advanced-filter".into()),
                )
                .child(ui::field(&search, false, |input| {
                    input.aria_label("Search filter values")
                }))
                .child(all);
            if filter.has_blanks {
                contents = contents.child(Checkbox::new(
                    "sheets-filter-blanks",
                    "(Blanks)",
                    select_blanks.get(),
                    {
                        let select_blanks = select_blanks.clone();
                        move |checked, w, _| {
                            select_blanks.set(*checked);
                            w.refresh();
                        }
                    },
                ));
            }
            let query = search.read(app).value().to_lowercase();
            let mut groups = BTreeMap::<(bool, &str), Vec<_>>::new();
            for (index, value) in filter.values.iter().enumerate() {
                let (group, label) = date_labels
                    .get(value)
                    .map_or(((true, ""), value.as_str()), |(group, label)| {
                        ((false, group.as_str()), label.as_str())
                    });
                if label.to_lowercase().contains(&query) || value.to_lowercase().contains(&query) {
                    groups
                        .entry(group)
                        .or_default()
                        .push((index, value, label.to_owned()));
                }
            }
            let mut values = col();
            for ((other, group), mut entries) in groups {
                if !other {
                    entries.sort_by(|left, right| left.2.cmp(&right.2));
                }
                if !date_labels.is_empty() {
                    let caption = if other {
                        "Other values".to_owned()
                    } else {
                        group.to_owned()
                    };
                    values = values.child(
                        div()
                            .pt_2()
                            .text_xs()
                            .text_color(colors.muted)
                            .child(caption),
                    );
                }
                values = values.children(entries.into_iter().map(|(index, value, label)| {
                    let selected = selected.clone();
                    let value = value.clone();
                    let checked = selected.borrow().contains(&value);
                    Checkbox::named(
                        ("sheets-filter-entry", index),
                        label,
                        checked,
                        move |checked, w, _| {
                            if *checked {
                                selected.borrow_mut().insert(value.clone());
                            } else {
                                selected.borrow_mut().remove(&value);
                            }
                            w.refresh();
                        },
                    )
                }));
            }
            contents = contents.child(
                div()
                    .id("sheets-filter-value-scroll")
                    .max_h(px(315.))
                    .overflow_y_scroll()
                    .child(values),
            );
            let primary = action_button("sheets-filter-apply", "Apply", {
                let apply = apply.clone();
                move |_, w, cx| {
                    w.close_dialog(cx);
                    apply(false, w, cx);
                }
            })
            .primary()
            .labeled("", "Apply");
            ui::dialog::form(
                dialog,
                "sheets-auto-filter",
                "Filter column",
                contents,
                primary,
                colors,
            )
            .width(px(340.))
            .on_ok(move |_, w, cx| {
                apply(false, w, cx);
                true
            })
        });
        true
    }

    fn apply_sheet_filter(
        &mut self,
        sheet: usize,
        (row, column): Position,
        selected: Option<Vec<String>>,
        blanks: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rule = selected.map(|items| AutoFilterRule::Values {
            values: items.into_iter().collect(),
            blanks,
            dates: Vec::new(),
        });
        self.commit_filter_rule(sheet, (row, column), rule, w, cx);
    }

    pub(in crate::render) fn clear_sheet_column_filter(
        &mut self,
        position: Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_filter_rule(self.index, position, None, w, cx);
    }

    pub(in crate::render) fn reapply_sheet_column_filter(
        &mut self,
        (row, column): Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sheet = self.index;
        self.update_filter_rule(
            move |book| book.reapply_auto_filter(sheet, row, column),
            w,
            cx,
        );
    }

    pub(in crate::render) fn commit_filter_rule(
        &mut self,
        sheet: usize,
        (row, column): Position,
        rule: Option<AutoFilterRule>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_filter_rule(
            move |book| book.set_auto_filter_rule(sheet, row, column, rule),
            w,
            cx,
        );
    }

    pub(in crate::render) fn update_filter_rule(
        &mut self,
        edit: impl FnOnce(
            &mut skaf_sheets_engine::WorkbookSession,
        ) -> Result<bool, skaf_sheets_engine::Error>
        + Send
        + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                let changed = edit(&mut book)?;
                Ok(changed.then_some(book))
            },
            |view, book, w, cx| {
                if let (Some(opened), Some(book)) = (&mut view.opened, book) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.sheets.grid.focus(w, cx);
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }
}
