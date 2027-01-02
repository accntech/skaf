use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use gridcraft_engine::{
    core::{CellRef, DateSystem, RangeRef, date::datetime_from_serial},
    model::{AutoFilter, FilterCriterion, Sheet},
};
use xml_tree::{El, Local, Node};

use super::{Changes, Scalar, WorkbookSession, grid};
use crate::{
    Error,
    editing::{qualified, style::CellMerge},
};

mod advanced;
mod icons;
mod range;
mod rule;
pub(in crate::editing) use icons::{IconFormatting, read_icons};
pub use rule::{AutoFilterRule, FilterComparison, FilterCondition, FilterDateGroup, FilterPeriod};
use rule::{Matcher, compile_rules, display};

const MAX_FILTER_ROWS: u32 = 100_000;

#[derive(Clone, Debug)]
pub(in crate::editing) struct FilterRange {
    range: CellMerge,
    table_part: Option<String>,
    columns: BTreeMap<u32, Option<AutoFilterRule>>,
}

/// A filter header's available values and currently checked choices.
#[derive(Clone, Debug)]
pub struct AutoFilterColumn {
    pub values: Vec<String>,
    pub has_blanks: bool,
    pub selected: Option<Vec<String>>,
    pub blanks_selected: bool,
    pub rule: Option<AutoFilterRule>,
    pub has_rule: bool,
}

#[derive(Clone, Debug, Default)]
pub(in crate::editing) struct FilterEdits {
    pub columns: BTreeMap<(usize, usize, u32), Option<AutoFilterRule>>,
    pub rows: BTreeMap<usize, BTreeMap<u32, bool>>,
}

pub(super) fn read_filter(
    container: &El,
    table_part: Option<String>,
    colors: &[(Option<u32>, Option<u32>)],
) -> Option<FilterRange> {
    let filter = container.child(Local("autoFilter"))?;
    let (first, last) = filter.attr("ref")?.split_once(':')?;
    let (first_row, first_col) = grid::cell_ref(first).ok()?;
    let (last_row, last_col) = grid::cell_ref(last).ok()?;
    if first_row >= last_row || first_col > last_col || last_row - first_row > MAX_FILTER_ROWS {
        return None;
    }
    let columns = filter
        .children(Local("filterColumn"))
        .filter_map(|column| {
            let index = column.attr("colId")?.parse::<u32>().ok()?;
            if !column.elements().any(|child| !child.is(Local("extLst"))) {
                return None;
            }
            (index <= last_col - first_col).then(|| (index, AutoFilterRule::parse(column, colors)))
        })
        .collect();
    Some(FilterRange {
        range: CellMerge {
            first_row,
            first_col,
            last_row,
            last_col,
        },
        table_part,
        columns,
    })
}

impl WorkbookSession {
    fn filter_header(&self, sheet: usize, row: u32, col: u32) -> Option<(usize, &FilterRange)> {
        self.model
            .filters
            .get(sheet)?
            .iter()
            .enumerate()
            .find(|(_, filter)| {
                filter.range.first_row == row
                    && (filter.range.first_col..=filter.range.last_col).contains(&col)
            })
    }

    /// Report whether this cell heads a filter column and whether a rule is active.
    pub fn auto_filter_rule_active(&self, sheet: usize, row: u32, col: u32) -> Option<bool> {
        let sheet = self.sheet_at(sheet);
        let (id, filter) = self.filter_header(sheet, row, col)?;
        let index = col - filter.range.first_col;
        Some(
            match self.changes.filters.columns.get(&(sheet, id, index)) {
                Some(rule) => rule.is_some(),
                None => filter.columns.contains_key(&index),
            },
        )
    }

    /// Report whether any column has an active rule in the filter at this header.
    pub fn auto_filter_has_rules(&self, sheet: usize, row: u32, col: u32) -> bool {
        let sheet = self.sheet_at(sheet);
        let Some((id, filter)) = self.filter_header(sheet, row, col) else {
            return false;
        };
        let edits = &self.changes.filters.columns;
        filter
            .columns
            .keys()
            .any(|&col| edits.get(&(sheet, id, col)).is_none_or(Option::is_some))
            || edits
                .range((sheet, id, 0)..=(sheet, id, u32::MAX))
                .any(|(_, rule)| rule.is_some())
    }

    /// Locate the filter header above this cell, including a cell in the data body.
    pub fn auto_filter_header_row(&self, sheet: usize, row: u32, col: u32) -> Option<u32> {
        self.auto_filter_range(sheet, row, col)
            .map(|range| range.first_row)
    }

    /// Return the filter range containing a worksheet cell.
    pub fn auto_filter_range(&self, sheet: usize, row: u32, col: u32) -> Option<CellMerge> {
        self.model
            .filters
            .get(self.sheet_at(sheet))?
            .iter()
            .find(|filter| filter.range.contains(row, col))
            .map(|filter| filter.range)
    }

    /// A worksheet can have one range filter in addition to any table filters.
    pub fn has_worksheet_auto_filter(&self, sheet: usize) -> bool {
        self.model
            .filters
            .get(self.sheet_at(sheet))
            .is_some_and(|filters| filters.iter().any(|filter| filter.table_part.is_none()))
    }

    /// Return the value key used by the filter, independent of number formatting.
    pub fn auto_filter_value(&self, sheet: usize, row: u32, col: u32) -> Option<String> {
        display(&self.model.lookup(&self.changes, (self.sheet_at(sheet), row, col)))
    }

    pub fn auto_filter(&self, sheet: usize, row: u32, col: u32) -> Option<AutoFilterColumn> {
        let sheet = self.sheet_at(sheet);
        let (id, filter) = self.filter_header(sheet, row, col)?;
        let index = col - filter.range.first_col;
        let mut values = BTreeSet::new();
        let mut has_blanks = false;
        for row in row + 1..=filter.range.last_row {
            if let Some(value) = display(&self.model.lookup(&self.changes, (sheet, row, col))) {
                values.insert(value);
            } else {
                has_blanks = true;
            }
        }
        let key = (sheet, id, index);
        let (has_rule, selection) = match self.changes.filters.columns.get(&key) {
            Some(selection) => (selection.is_some(), selection.as_ref()),
            None => (
                filter.columns.contains_key(&index),
                filter.columns.get(&index).and_then(Option::as_ref),
            ),
        };
        let (selected, blanks_selected) = match selection {
            Some(AutoFilterRule::Values { values, blanks, .. }) => {
                (Some(values.iter().cloned().collect()), *blanks)
            }
            _ => (None, true),
        };
        Some(AutoFilterColumn {
            values: values.into_iter().collect(),
            has_blanks,
            selected,
            blanks_selected,
            rule: selection.cloned(),
            has_rule,
        })
    }

    /// Display groups and labels for typed date values in a column filter.
    /// Keys are the original filter values, so selection and persisted rules stay exact.
    pub fn auto_filter_date_labels(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
    ) -> BTreeMap<String, (String, String)> {
        let host = self.sheet_at(sheet);
        let Some((_, filter)) = self.filter_header(host, row, column) else {
            return BTreeMap::new();
        };
        let system = if self.model.parts.date_1904 {
            DateSystem::D1904
        } else {
            DateSystem::D1900
        };
        let mut labels = BTreeMap::new();
        for row in row + 1..=filter.range.last_row {
            let value = self.model.lookup(&self.changes, (host, row, column));
            let Some(key) = display(&value) else {
                continue;
            };
            let date = match value {
                Scalar::Number(serial)
                    if self
                        .resolved_cell_style(sheet, row, column)
                        .is_some_and(|style| style.displays_calendar_date(serial)) =>
                {
                    datetime_from_serial(system, serial).map(|date| {
                        let group = format!("{:04}-{:02}", date.year, date.month);
                        let mut label = format!("{group}-{:02}", date.day);
                        if date.hour != 0 || date.minute != 0 || date.second != 0 {
                            label.push_str(&format!(
                                " {:02}:{:02}:{:02}",
                                date.hour, date.minute, date.second
                            ));
                        }
                        (group, label)
                    })
                }
                _ => None,
            };
            labels
                .entry(key)
                .and_modify(|prior| {
                    if *prior != date {
                        *prior = None;
                    }
                })
                .or_insert(date);
        }
        labels
            .into_iter()
            .filter_map(|(key, date)| date.map(|date| (key, date)))
            .collect()
    }

    pub fn set_auto_filter(
        &mut self,
        sheet: usize,
        row: u32,
        col: u32,
        selected: Option<&[String]>,
        blanks: bool,
    ) -> Result<bool, Error> {
        let rule = selected.map(|values| AutoFilterRule::Values {
            values: values.iter().cloned().collect(),
            blanks,
            dates: Vec::new(),
        });
        self.set_auto_filter_rule(sheet, row, col, rule)
    }

    pub fn set_auto_filter_rule(
        &mut self,
        sheet: usize,
        row: u32,
        col: u32,
        rule: Option<AutoFilterRule>,
    ) -> Result<bool, Error> {
        self.update_auto_filter(sheet, row, col, Some(rule))
    }

    /// Re-evaluate the existing rules of the filter at this header.
    pub fn reapply_auto_filter(&mut self, sheet: usize, row: u32, col: u32) -> Result<bool, Error> {
        self.update_auto_filter(sheet, row, col, None)
    }

    fn update_auto_filter(
        &mut self,
        sheet: usize,
        row: u32,
        col: u32,
        replacement: Option<Option<AutoFilterRule>>,
    ) -> Result<bool, Error> {
        if let Some(Some(rule)) = &replacement {
            rule.validate()?;
        }
        let sheet = self.sheet_at(sheet);
        self.check_layout_target(sheet, row, col)?;
        let (id, filter) = self
            .filter_header(sheet, row, col)
            .ok_or(Error::Edit("No filter is defined at this header."))?;
        let index = col - filter.range.first_col;
        let author = (sheet, id, index);
        let original = filter.columns.get(&index);
        let unknown = original.is_some_and(Option::is_none);
        let saved = original.and_then(Option::as_ref);
        let prior = self.changes.filters.columns.get(&author);
        let mut staged = self.changes.filters.clone();
        let reapply = replacement.is_none().then_some(id);
        if let Some(rule) = replacement {
            if (!unknown || prior.is_some()) && prior.map_or(saved, Option::as_ref) == rule.as_ref()
            {
                return Ok(false);
            }
            if !unknown && rule.as_ref() == saved {
                staged.columns.remove(&author);
            } else {
                staged.columns.insert(author, rule);
            }
        }
        let base_layout = self
            .model
            .layouts
            .get(sheet)
            .and_then(Option::as_ref)
            .ok_or(Error::UnsupportedEdit)?;
        let prior_layout = self
            .changes
            .layouts
            .get(&sheet)
            .map_or(base_layout, Arc::as_ref);
        let mut layout = prior_layout.clone();
        let mut rows = BTreeMap::new();
        let filters = &self.model.filters[sheet];
        let system = if self.model.parts.date_1904 {
            DateSystem::D1904
        } else {
            DateSystem::D1900
        };
        let now = gridcraft_engine::core::date::serial_in_system(system, super::current_serial());
        let needs_icons = filters
            .iter()
            .flat_map(|filter| filter.columns.values())
            .chain(staged.columns.values())
            .any(|rule| matches!(rule, Some(AutoFilterRule::Icon { .. })));
        let icons = if needs_icons {
            self.filter_icons(sheet, |_| true)
        } else {
            Vec::new()
        };
        let baseline = Changes::default();
        for (id, filter) in filters.iter().enumerate() {
            if reapply != Some(id)
                && !staged
                    .columns
                    .keys()
                    .any(|&(owner, target, _)| owner == sheet && target == id)
                && !self
                    .changes
                    .filters
                    .columns
                    .keys()
                    .any(|&(owner, target, _)| owner == sheet && target == id)
            {
                continue;
            }
            let original: Vec<_> = filter
                .columns
                .iter()
                .filter_map(|(&column, selection)| {
                    selection.as_ref().map(|values| (column, values))
                })
                .collect();
            let mut active: BTreeMap<_, _> = original.iter().copied().collect();
            for (&(_, _, column), selection) in
                staged.columns.range((sheet, id, 0)..=(sheet, id, u32::MAX))
            {
                if let Some(values) = selection {
                    active.insert(column, values);
                } else {
                    active.remove(&column);
                }
            }
            let preserved = filter.columns.iter().any(|(&col, selection)| {
                selection.is_none() && !staged.columns.contains_key(&(sheet, id, col))
            });
            let before_unknown = filter.columns.values().any(Option::is_none);
            let fails = |changes: &Changes, row, rules: &[(u32, Matcher<'_>)]| {
                rules.iter().any(|(col, rule)| {
                    let col = filter.range.first_col + *col;
                    let value = self.model.lookup(changes, (sheet, row, col));
                    !rule.matches(
                        &value,
                        |fill| {
                            let style =
                                self.resolved_cell_style(self.position_of(sheet), row, col)?;
                            if fill { style.fill } else { style.font.color }
                        },
                        || icons::IconMatch::at(&icons, row, col, &value),
                    )
                })
            };
            let numbers = |changes: &Changes, col, simple: &[(u32, Matcher<'_>)]| {
                (filter.range.first_row + 1..=filter.range.last_row)
                    .filter(|&row| !fails(changes, row, simple))
                    .filter_map(|row| {
                        match self
                            .model
                            .lookup(changes, (sheet, row, filter.range.first_col + col))
                        {
                            Scalar::Number(n) => Some(n),
                            _ => None,
                        }
                    })
                    .collect()
            };
            let original = compile_rules(original, now, system, |col, simple| {
                numbers(&baseline, col, simple)
            });
            let active = compile_rules(active.into_iter().collect(), now, system, |col, simple| {
                numbers(&self.changes, col, simple)
            });
            for row in filter.range.first_row + 1..=filter.range.last_row {
                let old_hidden = base_layout.hidden_rows.contains(&row);
                let hidden = fails(&self.changes, row, &active)
                    || (old_hidden
                        && (preserved || (!before_unknown && !fails(&baseline, row, &original))));
                rows.entry(row)
                    .and_modify(|earlier| *earlier |= hidden)
                    .or_insert(hidden);
            }
        }
        for (&row, &hidden) in &rows {
            if hidden {
                layout.hidden_rows.insert(row);
            } else {
                layout.hidden_rows.remove(&row);
            }
        }
        if reapply.is_some() && layout.hidden_rows == prior_layout.hidden_rows {
            return Ok(false);
        }
        let changes = Arc::make_mut(&mut self.changes);
        let effective_rows = staged.rows.entry(sheet).or_default();
        effective_rows.extend(rows);
        effective_rows.retain(|row, hidden| base_layout.hidden_rows.contains(row) != *hidden);
        changes.layouts.insert(sheet, Arc::new(layout));
        changes.filters = staged;
        self.recalculate_all();
        Ok(true)
    }
}

impl FilterRange {
    pub(super) fn applies_to_row(
        &self,
        sheet: usize,
        id: usize,
        row: u32,
        edits: &FilterEdits,
    ) -> bool {
        if row <= self.range.first_row || row > self.range.last_row {
            return false;
        }
        self.columns.keys().any(|&col| {
            edits
                .columns
                .get(&(sheet, id, col))
                .is_none_or(Option::is_some)
        }) || edits
            .columns
            .range((sheet, id, 0)..=(sheet, id, u32::MAX))
            .any(|(_, selected)| selected.is_some())
    }

    pub(super) fn project(&self, sheet: usize, id: usize, edits: &FilterEdits, target: &mut Sheet) {
        // Gridcraft's calculation path only needs the presence and extent of a filter.
        let marker = || FilterCriterion::Values {
            values: Vec::new(),
            blanks: false,
            identities: Vec::new(),
        };
        let mut settings: BTreeMap<_, _> = self
            .columns
            .iter()
            .map(|(&col, _)| (col, marker()))
            .collect();
        for (&(_, _, col), selection) in edits.columns.range((sheet, id, 0)..=(sheet, id, u32::MAX))
        {
            if selection.is_some() {
                settings.insert(col, marker());
            } else {
                settings.remove(&col);
            }
        }
        let range = RangeRef::new(
            CellRef::new(self.range.first_row, self.range.first_col),
            CellRef::new(self.range.last_row, self.range.last_col),
        );
        let criteria = settings.into_iter().collect();
        if self.table_part.is_some() {
            if let Some(table) = target
                .tables
                .iter_mut()
                .find(|table| table.range.start == range.start)
            {
                table.filter = criteria;
            }
        } else {
            target.autofilter = Some(AutoFilter { range, criteria });
        }
    }
}

pub(super) fn table_filter_edits<'a>(
    sheet: usize,
    filters: &'a [FilterRange],
    edits: &'a FilterEdits,
) -> impl Iterator<Item = (&'a str, u32, Option<&'a AutoFilterRule>)> {
    edits
        .columns
        .range((sheet, 0, 0)..=(sheet, usize::MAX, u32::MAX))
        .filter_map(move |(&(_, id, col), values)| {
            Some((
                filters.get(id)?.table_part.as_deref()?,
                col,
                values.as_ref(),
            ))
        })
}

pub(in crate::editing) fn write_sheet_filter(
    sheet: &mut El,
    index: usize,
    filters: &[FilterRange],
    edits: &FilterEdits,
    color_ids: &BTreeMap<(bool, u32), u32>,
) -> bool {
    let mut changed = false;
    for (&(_, id, col), values) in edits
        .columns
        .range((index, 0, 0)..=(index, usize::MAX, u32::MAX))
    {
        if filters
            .get(id)
            .is_some_and(|filter| filter.table_part.is_none())
        {
            changed |= write_column(sheet, col, values.as_ref(), color_ids);
        }
    }
    let Some(rows) = edits.rows.get(&index).filter(|rows| !rows.is_empty()) else {
        return changed;
    };
    let Some(data) = sheet.child_mut(Local("sheetData")) else {
        return changed;
    };
    let tag = qualified(data, "row");
    let mut rows = rows.iter().peekable();
    let mut coordinate = 0;
    let mut nodes = Vec::with_capacity(data.children.len());
    for mut node in std::mem::take(&mut data.children) {
        if let Node::El(row) = &mut node
            && row.is(Local("row"))
        {
            if let Some(number) = row.attr("r").and_then(|r| r.parse::<u32>().ok()) {
                coordinate = number.saturating_sub(1);
            }
            while let Some((&number, &hidden)) = rows.next_if(|(number, _)| **number < coordinate) {
                if hidden {
                    nodes.push(
                        El::new(&tag)
                            .with_attr("r", number + 1)
                            .with_attr("hidden", 1)
                            .into(),
                    );
                }
            }
            if let Some((_, hidden)) = rows.next_if(|(number, _)| **number == coordinate) {
                if *hidden {
                    row.set_attr("hidden", 1);
                } else {
                    row.remove_attr("hidden");
                }
            }
            coordinate += 1;
        }
        nodes.push(node);
    }
    nodes.extend(rows.filter(|(_, hidden)| **hidden).map(|(row, _)| {
        El::new(&tag)
            .with_attr("r", row + 1)
            .with_attr("hidden", 1)
            .into()
    }));
    data.children = nodes;
    true
}

pub(in crate::editing) fn write_column(
    root: &mut El,
    column: u32,
    values: Option<&AutoFilterRule>,
    color_ids: &BTreeMap<(bool, u32), u32>,
) -> bool {
    let Some(filter) = root.child_mut(Local("autoFilter")) else {
        return false;
    };
    let original = filter.children.iter().position(|node| matches!(node, Node::El(el) if el.is(Local("filterColumn")) && el.attr("colId").and_then(|val| val.parse().ok()) == Some(column)));
    let mut list = match original.and_then(|index| filter.children.get(index)) {
        Some(Node::El(element)) => element.clone(),
        _ if values.is_none() => return false,
        _ => El::new(qualified(filter, "filterColumn")).with_attr("colId", column),
    };
    list.children.retain(|node| !matches!(node, Node::El(e) if matches!(e.local(), "filters" | "customFilters" | "top10" | "dynamicFilter" | "colorFilter" | "iconFilter")));
    if let Some(values) = values {
        let Some(criteria) = values.xml(filter, color_ids) else {
            return false;
        };
        list.children.insert(0, criteria.into());
    } else if list.attrs.len() == 1 && list.elements().next().is_none() {
        if let Some(index) = original {
            filter.children.remove(index);
        }
        return true;
    }
    if let Some(index) = original {
        filter.children[index] = list.into();
    } else {
        let index = filter
            .children
            .iter()
            .position(|node| matches!(node, Node::El(el) if !el.is(Local("filterColumn"))))
            .unwrap_or(filter.children.len());
        filter.children.insert(index, list.into());
    }
    true
}

pub(super) fn filter_colors(
    styles: &[(Option<u32>, Option<u32>)],
    edits: &FilterEdits,
) -> (BTreeMap<(bool, u32), u32>, Vec<(bool, u32)>) {
    let mut ids = BTreeMap::new();
    let mut new = Vec::new();
    for (index, &(fill, font)) in styles.iter().enumerate() {
        if let Some(rgb) = fill {
            ids.entry((true, rgb)).or_insert(index as u32);
        }
        if let Some(rgb) = font {
            ids.entry((false, rgb)).or_insert(index as u32);
        }
    }
    for edit in edits.columns.values() {
        if let Some(AutoFilterRule::Color { fill, rgb }) = edit {
            ids.entry((*fill, *rgb)).or_insert_with(|| {
                let id = (styles.len() + new.len()) as u32;
                new.push((*fill, *rgb));
                id
            });
        }
    }
    (ids, new)
}

#[cfg(test)]
mod date_label_tests {
    use super::*;
    use crate::CellValue;

    #[test]
    fn filter_dates_keep_the_workbooks_raw_filter_keys() -> Result<(), Error> {
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        book.edit_cell(0, 0, 0, CellValue::Text("Date"))?;
        book.edit_cell(0, 1, 0, CellValue::Number(45_000.))?;
        book.edit_cell(0, 2, 0, CellValue::Number(45_001.))?;
        book.edit_cell(0, 3, 0, CellValue::Text("45001"))?;
        book.format_cells(0, (1, 0), (2, 0), |style| {
            style.set_builtin_number_format(14)
        })?;
        book.toggle_sheet_auto_filter(
            0,
            CellMerge {
                first_row: 0,
                first_col: 0,
                last_row: 3,
                last_col: 0,
            },
        )?;
        let labels = book.auto_filter_date_labels(0, 0, 0);
        assert_eq!(
            labels.get("45000").map(|(_, day)| day.as_str()),
            Some("2023-03-15")
        );
        assert!(!labels.contains_key("45001"));
        assert_eq!(
            book.auto_filter(0, 0, 0).unwrap().values,
            ["45000", "45001"]
        );
        Ok(())
    }
}
