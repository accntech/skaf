use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{WorkbookSession, WorksheetAxis};
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, grid, qualified, trees},
};

const MAX_LEVEL: u32 = 7;
const MAX_DETAIL_SPAN: usize = 100_000;
const VISIBILITY_EXTENSION: &str = "urn:skaf:worksheet-outline-visibility";
const VISIBILITY_PREFIX: &str = "skafOutline";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineChange {
    Group,
    Ungroup,
    ShowDetail,
    HideDetail,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct State {
    level: u32,
    collapsed: bool,
    hidden: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Group {
    detail: RangeInclusive<u32>,
    summary: u32,
}

impl WorkbookSession {
    /// Change a worksheet outline for an inclusive, zero-based range of rows or columns.
    pub fn change_outline(
        &mut self,
        sheets: &[usize],
        axis: WorksheetAxis,
        indices: RangeInclusive<u32>,
        change: OutlineChange,
    ) -> Result<bool, Error> {
        let limit = axis_limit(axis);
        if indices.is_empty() || *indices.end() >= limit {
            return Err(Error::Edit(
                "The selected rows or columns are out of bounds.",
            ));
        }
        if indices.clone().count() > MAX_DETAIL_SPAN {
            return Err(Error::Edit("Select a smaller range of rows or columns."));
        }
        let targets = sheets.iter().copied().collect::<BTreeSet<_>>();
        if targets.is_empty() {
            return Ok(false);
        }
        for &sheet in &targets {
            if let Some(rules) = self.check_sheet(self.sheet_at(sheet))? {
                rules.check_protection()?;
            }
            if !self.has_cell_grid(sheet) {
                return Err(Error::UnsupportedEdit);
            }
        }

        // Save the staged edits first so the physical worksheet parts match logical positions.
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut replacements = BTreeMap::new();
        for sheet in targets {
            let part = parts
                .sheets
                .get(sheet)
                .and_then(Option::as_deref)
                .ok_or(Error::UnsupportedEdit)?;
            let (mut worksheet, _) = trees(&mut package, part)?;
            let physical = self.sheet_at(sheet);
            let has_filter = |row| {
                axis == WorksheetAxis::Row
                    && self.model.filters[physical]
                        .iter()
                        .enumerate()
                        .any(|(id, filter)| {
                            filter.applies_to_row(physical, id, row, &self.changes.filters)
                        })
            };
            let staged_filtered = |row| {
                axis == WorksheetAxis::Row
                    && self
                        .changes
                        .filters
                        .rows
                        .get(&physical)
                        .and_then(|rows| rows.get(&row))
                        .copied()
                        .unwrap_or(false)
            };
            if edit_outline(
                &mut worksheet,
                axis,
                indices.clone(),
                change,
                has_filter,
                staged_filtered,
            )? {
                replacements.insert(opc::normalize(part), opc::encode_xml(&worksheet));
            }
        }
        if replacements.is_empty() {
            return Ok(false);
        }
        self.install_structural_bytes(opc::rewrite_parts(&bytes, &PACKAGE_LIMITS, replacements)?)?;
        if axis == WorksheetAxis::Row
            && matches!(
                change,
                OutlineChange::ShowDetail | OutlineChange::HideDetail
            )
        {
            self.recalculate_all();
        }
        Ok(true)
    }
}

fn edit_outline(
    worksheet: &mut El,
    axis: WorksheetAxis,
    selection: RangeInclusive<u32>,
    change: OutlineChange,
    has_filter: impl Fn(u32) -> bool,
    staged_filtered: impl Fn(u32) -> bool,
) -> Result<bool, Error> {
    let limit = axis_limit(axis);
    let original = read_states(worksheet, axis)?;
    let mut states = original.clone();
    let summary_after = worksheet
        .child(Local("sheetPr"))
        .and_then(|properties| properties.child(Local("outlinePr")))
        .is_none_or(|outline| {
            outline.flag(
                match axis {
                    WorksheetAxis::Row => "summaryBelow",
                    WorksheetAxis::Column => "summaryRight",
                },
                true,
            )
        });
    let collapsed = collapsed_groups(&states, summary_after, limit);
    let before = coverage(&collapsed);
    let mut protected = read_protected(worksheet, axis);
    let mut owned_summaries = read_outline_set(worksheet, ownership_attribute(axis));
    match change {
        OutlineChange::Group | OutlineChange::Ungroup => {
            if collapsed.iter().any(|group| {
                overlaps(&selection, &group.detail) || selection.contains(&group.summary)
            }) {
                return Err(Error::Edit(
                    "Show the outline detail before changing its grouping.",
                ));
            }
            for index in selection {
                let level = &mut states.entry(index).or_default().level;
                match change {
                    OutlineChange::Group if *level == MAX_LEVEL => {
                        return Err(Error::Edit(
                            "Worksheet outlines support at most seven levels.",
                        ));
                    }
                    OutlineChange::Group => *level += 1,
                    _ => *level = level.saturating_sub(1),
                }
            }
        }
        OutlineChange::HideDetail => {
            let groups = selected_groups(&states, &selection, summary_after, limit)?;
            for group in groups {
                if states
                    .get(&group.summary)
                    .is_some_and(|state| state.collapsed)
                {
                    continue;
                }
                states.entry(group.summary).or_default().collapsed = true;
                owned_summaries.insert(group.summary);
                for index in group.detail {
                    let row = states.entry(index).or_default();
                    if row.hidden && !covered(&before, index) {
                        protected.insert(index);
                    }
                    row.hidden = true;
                }
            }
        }
        OutlineChange::ShowDetail => {
            let groups = selected_collapsed(&collapsed, &selection);
            let imported = coverage(
                &groups
                    .iter()
                    .filter(|group| !owned_summaries.contains(&group.summary))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
            for group in groups {
                states.entry(group.summary).or_default().collapsed = false;
                owned_summaries.remove(&group.summary);
            }
            let still_hidden = coverage(&collapsed_groups(&states, summary_after, limit));
            for (&index, state) in &mut states {
                if covered(&before, index) && !covered(&still_hidden, index) {
                    let manually_hidden = protected.remove(&index);
                    // An imported collapsed outline does not identify independently filtered
                    // rows. Keep its hidden rows inside active filters when opening it.
                    if !manually_hidden
                        && !staged_filtered(index)
                        && !(covered(&imported, index) && has_filter(index))
                    {
                        state.hidden = false;
                    }
                }
            }
        }
    }
    if matches!(change, OutlineChange::HideDetail)
        && states.values().filter(|state| state.hidden).count() >= limit as usize
    {
        return Err(Error::Edit("Leave at least one row or column visible."));
    }
    let edits: BTreeMap<_, _> = states
        .iter()
        .filter_map(|(&index, &state)| {
            (state != state_at(&original, index)).then_some((index, state))
        })
        .collect();
    if edits.is_empty() {
        return Ok(false);
    }
    match axis {
        WorksheetAxis::Row => write_rows(worksheet, &edits)?,
        WorksheetAxis::Column => {
            grid::write_column_properties(worksheet, &edits, |mut column, state| {
                write_state(&mut column, state);
                column
            })
        }
    }
    set_depth(
        worksheet,
        axis,
        states.values().map(|state| state.level).max().unwrap_or(0),
    );
    write_protected(worksheet, axis, &protected, &owned_summaries);
    Ok(true)
}

fn axis_limit(axis: WorksheetAxis) -> u32 {
    match axis {
        WorksheetAxis::Row => grid::MAX_ROWS,
        WorksheetAxis::Column => grid::MAX_COLUMNS,
    }
}

fn state_at(states: &BTreeMap<u32, State>, index: u32) -> State {
    states.get(&index).copied().unwrap_or_default()
}

fn read_states(worksheet: &El, axis: WorksheetAxis) -> Result<BTreeMap<u32, State>, Error> {
    let mut states = BTreeMap::new();
    match axis {
        WorksheetAxis::Row => {
            let data = worksheet
                .child(Local("sheetData"))
                .ok_or(Error::Edit("Missing sheet data."))?;
            let mut next = 0;
            for row in data.children(Local("row")) {
                let index = row
                    .attr_u32("r")
                    .and_then(|value| value.checked_sub(1))
                    .unwrap_or(next);
                if index < grid::MAX_ROWS {
                    let state = read_state(row);
                    if state != State::default() {
                        states.insert(index, state);
                    }
                }
                next = index.saturating_add(1);
            }
        }
        WorksheetAxis::Column => {
            for col in worksheet
                .children(Local("cols"))
                .flat_map(|cols| cols.children(Local("col")))
            {
                let Some(first) = col.attr_u32("min").and_then(|value| value.checked_sub(1)) else {
                    continue;
                };
                let Some(last) = col.attr_u32("max").and_then(|value| value.checked_sub(1)) else {
                    continue;
                };
                let state = read_state(col);
                for index in first..=last.min(grid::MAX_COLUMNS - 1) {
                    if state == State::default() {
                        states.remove(&index);
                    } else {
                        states.insert(index, state);
                    }
                }
            }
        }
    }
    Ok(states)
}

fn read_state(element: &El) -> State {
    State {
        level: element.attr_u32("outlineLevel").unwrap_or(0).min(MAX_LEVEL),
        collapsed: element.flag("collapsed", false),
        hidden: element.flag("hidden", false),
    }
}

fn adjacent(summary: u32, summary_after: bool, limit: u32) -> Option<u32> {
    if summary_after {
        summary.checked_sub(1)
    } else {
        (summary + 1 < limit).then_some(summary + 1)
    }
}

fn from_summary(
    states: &BTreeMap<u32, State>,
    summary: u32,
    summary_after: bool,
    limit: u32,
) -> Option<Group> {
    let depth = state_at(states, summary).level + 1;
    let neighbor = adjacent(summary, summary_after, limit)?;
    if state_at(states, neighbor).level < depth {
        return None;
    }
    let mut edge = neighbor;
    while let Some(next) = adjacent(edge, summary_after, limit) {
        if state_at(states, next).level < depth {
            break;
        }
        edge = next;
    }
    Some(Group {
        detail: edge.min(neighbor)..=edge.max(neighbor),
        summary,
    })
}

fn collapsed_groups(states: &BTreeMap<u32, State>, summary_after: bool, limit: u32) -> Vec<Group> {
    states
        .iter()
        .filter(|(_, state)| state.collapsed)
        .filter_map(|(&index, _)| from_summary(states, index, summary_after, limit))
        .collect()
}

fn selected_groups(
    states: &BTreeMap<u32, State>,
    selection: &RangeInclusive<u32>,
    summary_after: bool,
    limit: u32,
) -> Result<Vec<Group>, Error> {
    let mut groups = Vec::new();
    let mut remaining = selection.clone().peekable();
    while let Some(index) = remaining.next() {
        let mut level = state_at(states, index).level;
        if level == 0 {
            continue;
        }
        while let Some(&next) = remaining.peek() {
            let depth = state_at(states, next).level;
            if depth == 0 {
                break;
            }
            level = level.min(depth);
            remaining.next();
        }
        let mut first = index;
        let mut last = index;
        while first > 0 && state_at(states, first - 1).level >= level {
            first -= 1;
        }
        while last + 1 < limit && state_at(states, last + 1).level >= level {
            last += 1;
        }
        let summary = if summary_after {
            (last + 1 < limit).then_some(last + 1)
        } else {
            first.checked_sub(1)
        }
        .ok_or(Error::Edit(
            "Leave room for the outline summary row or column.",
        ))?;
        let group = from_summary(states, summary, summary_after, limit)
            .filter(|group| group.detail == (first..=last))
            .ok_or(Error::Edit("Select a group with its own outline summary."))?;
        groups.push(group);
    }
    if groups.is_empty()
        && selection.start() == selection.end()
        && let Some(group) = from_summary(states, *selection.start(), summary_after, limit)
    {
        groups.push(group);
    }
    let size: usize = groups
        .iter()
        .map(|group| group.detail.clone().count())
        .sum();
    if size > MAX_DETAIL_SPAN {
        return Err(Error::Edit("Select a smaller outline."));
    }
    if groups.is_empty() {
        return Err(Error::Edit(
            "Select grouped rows or columns to hide detail.",
        ));
    }
    Ok(groups)
}

fn selected_collapsed(groups: &[Group], selection: &RangeInclusive<u32>) -> Vec<Group> {
    // A selected summary is a stronger signal than a selected hidden detail cell.
    let explicit_summary = groups
        .iter()
        .any(|group| selection.contains(&group.summary));
    let mut selected = groups
        .iter()
        .filter(|group| {
            selection.contains(&group.summary)
                || (!explicit_summary && overlaps(&group.detail, selection))
        })
        .cloned()
        .collect::<Vec<_>>();
    selected.sort_unstable_by_key(|group| {
        (
            *group.detail.start(),
            std::cmp::Reverse(*group.detail.end()),
        )
    });
    let mut outer = Vec::<Group>::new();
    for group in selected {
        if !outer
            .last()
            .is_some_and(|prior| prior.detail.contains(group.detail.end()))
        {
            outer.push(group);
        }
    }
    outer
}

fn overlaps(left: &RangeInclusive<u32>, right: &RangeInclusive<u32>) -> bool {
    left.start() <= right.end() && right.start() <= left.end()
}

fn coverage(groups: &[Group]) -> Vec<RangeInclusive<u32>> {
    let mut ranges: Vec<_> = groups.iter().map(|group| group.detail.clone()).collect();
    ranges.sort_unstable_by_key(|range| *range.start());
    let mut merged: Vec<RangeInclusive<u32>> = Vec::new();
    for range in ranges {
        if let Some(prior) = merged.last_mut()
            && *range.start() <= *prior.end() + 1
        {
            *prior = *prior.start()..=(*prior.end()).max(*range.end());
        } else {
            merged.push(range);
        }
    }
    merged
}

fn covered(coverage: &[RangeInclusive<u32>], index: u32) -> bool {
    coverage
        .get(coverage.partition_point(|range| *range.end() < index))
        .is_some_and(|range| range.contains(&index))
}

fn write_rows(worksheet: &mut El, edits: &BTreeMap<u32, State>) -> Result<(), Error> {
    let data = worksheet
        .child_mut(Local("sheetData"))
        .ok_or(Error::Edit("Missing sheet data."))?;
    let tag = qualified(data, "row");
    let new_row = |index, state| {
        let mut row = El::new(&tag).with_attr("r", index + 1);
        write_state(&mut row, state);
        Node::El(row)
    };
    let mut pending = edits.iter().peekable();
    let mut next = 0;
    let mut ordered = Vec::with_capacity(data.children.len());
    for mut node in std::mem::take(&mut data.children) {
        if let Node::El(row) = &mut node
            && row.is(Local("row"))
        {
            let index = row
                .attr_u32("r")
                .and_then(|value| value.checked_sub(1))
                .unwrap_or(next);
            while let Some((&missing, &state)) = pending.next_if(|(key, _)| **key < index) {
                ordered.push(new_row(missing, state));
            }
            if let Some((_, &state)) = pending.next_if(|(key, _)| **key == index) {
                write_state(row, state);
            }
            // Keep implicit rows in place after new explicit rows have been inserted.
            if row.attr("r").is_none() {
                row.set_attr("r", index + 1);
            }
            next = index.saturating_add(1);
        }
        ordered.push(node);
    }
    ordered.extend(pending.map(|(&index, &state)| new_row(index, state)));
    data.children = ordered;
    Ok(())
}

fn write_state(element: &mut El, state: State) {
    if state.level > 0 {
        element.set_attr("outlineLevel", state.level);
    } else {
        element.remove_attr("outlineLevel");
    }
    for (key, enabled) in [("collapsed", state.collapsed), ("hidden", state.hidden)] {
        if enabled {
            element.set_attr(key, 1);
        } else {
            element.remove_attr(key);
        }
    }
}

fn set_depth(worksheet: &mut El, axis: WorksheetAxis, depth: u32) {
    let key = match axis {
        WorksheetAxis::Row => "outlineLevelRow",
        WorksheetAxis::Column => "outlineLevelCol",
    };
    if let Some(format) = worksheet.child_mut(Local("sheetFormatPr")) {
        if depth > 0 {
            format.set_attr(key, depth);
        } else {
            format.remove_attr(key);
        }
    } else if depth > 0 {
        let Some(position) = worksheet.children.iter().position(|node| {
            matches!(node, Node::El(el) if el.is(Local("cols")) || el.is(Local("sheetData")))
        }) else { return };
        let format = El::new(qualified(worksheet, "sheetFormatPr"))
            .with_attr("defaultRowHeight", 15)
            .with_attr(key, depth);
        worksheet.children.insert(position, format.into());
    }
}

fn protected_attribute(axis: WorksheetAxis) -> &'static str {
    match axis {
        WorksheetAxis::Row => "rows",
        WorksheetAxis::Column => "columns",
    }
}

fn ownership_attribute(axis: WorksheetAxis) -> &'static str {
    match axis {
        WorksheetAxis::Row => "rowSummaries",
        WorksheetAxis::Column => "columnSummaries",
    }
}

fn read_protected(worksheet: &El, axis: WorksheetAxis) -> BTreeSet<u32> {
    read_outline_set(worksheet, protected_attribute(axis))
}

fn read_outline_set(worksheet: &El, key: &str) -> BTreeSet<u32> {
    worksheet
        .child(Local("extLst"))
        .and_then(|list| {
            list.children(Local("ext"))
                .find(|ext| ext.attr("uri") == Some(VISIBILITY_EXTENSION))
        })
        .and_then(|ext| ext.child_attr(Local("visibility"), key))
        .into_iter()
        .flat_map(|value| value.split(',').filter_map(|index| index.parse().ok()))
        .collect()
}

fn write_protected(
    worksheet: &mut El,
    axis: WorksheetAxis,
    protected: &BTreeSet<u32>,
    owned_summaries: &BTreeSet<u32>,
) {
    let row = axis == WorksheetAxis::Row;
    let rows = if row {
        protected.clone()
    } else {
        read_protected(worksheet, WorksheetAxis::Row)
    };
    let cols = if row {
        read_protected(worksheet, WorksheetAxis::Column)
    } else {
        protected.clone()
    };
    let row_summaries = if row {
        owned_summaries.clone()
    } else {
        read_outline_set(worksheet, "rowSummaries")
    };
    let col_summaries = if row {
        read_outline_set(worksheet, "columnSummaries")
    } else {
        owned_summaries.clone()
    };
    let tag = qualified(worksheet, "extLst");
    if worksheet.child(Local("extLst")).is_none() {
        if rows.is_empty()
            && cols.is_empty()
            && row_summaries.is_empty()
            && col_summaries.is_empty()
        {
            return;
        }
        worksheet.children.push(El::new(tag).into());
    }
    let list = worksheet
        .child_mut(Local("extLst"))
        .expect("extension list exists");
    list.children.retain(|node| !matches!(node, Node::El(el) if el.is(Local("ext")) && el.attr("uri") == Some(VISIBILITY_EXTENSION)));
    if !rows.is_empty()
        || !cols.is_empty()
        || !row_summaries.is_empty()
        || !col_summaries.is_empty()
    {
        let mut visibility = El::new(format!("{VISIBILITY_PREFIX}:visibility"))
            .with_attr(&format!("xmlns:{VISIBILITY_PREFIX}"), VISIBILITY_EXTENSION);
        for (key, values) in [
            ("rows", rows),
            ("columns", cols),
            ("rowSummaries", row_summaries),
            ("columnSummaries", col_summaries),
        ] {
            if !values.is_empty() {
                visibility.set_attr(
                    key,
                    values
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                );
            }
        }
        list.children.push(
            El::new(qualified(list, "ext"))
                .with_attr("uri", VISIBILITY_EXTENSION)
                .with_child(visibility)
                .into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, DimensionChange};

    #[test]
    fn row_outline_reopens_and_keeps_manually_hidden_rows_and_sizes() -> Result<(), Error> {
        use OutlineChange::*;
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        book.set_cell(0, 2, 1, CellValue::Text("Keep this value"))?;
        book.change_dimensions(
            &[0],
            WorksheetAxis::Row,
            2..=2,
            DimensionChange::Resize(44.),
        )?;
        book.change_dimensions(&[0], WorksheetAxis::Row, 2..=2, DimensionChange::Hide)?;
        assert!(book.change_outline(&[0], WorksheetAxis::Row, 1..=4, Group)?);
        assert!(book.change_outline(&[0], WorksheetAxis::Row, 1..=4, HideDetail)?);
        let bytes = book.save_bytes()?;
        let path = &Parts::open(&Workbook::open(&bytes)?)?.sheets[0];
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (sheet, _) = trees(&mut package, path.as_deref().unwrap())?;
        let rows = read_states(&sheet, WorksheetAxis::Row)?;
        assert_eq!(rows[&1].level, 1);
        assert!(rows[&5].collapsed);
        assert_eq!(
            read_protected(&sheet, WorksheetAxis::Row),
            BTreeSet::from([2])
        );

        let mut book = WorkbookSession::open(bytes.into())?;
        assert_eq!(
            book.sheet_layout(0).unwrap().hidden_rows,
            [1, 2, 3, 4].into_iter().collect()
        );
        assert!(book.change_outline(&[0], WorksheetAxis::Row, 5..=5, ShowDetail)?);
        assert!(book.change_outline(&[0], WorksheetAxis::Row, 1..=4, Ungroup)?);
        let layout = book.sheet_layout(0).unwrap();
        assert_eq!(layout.hidden_rows, [2].into_iter().collect());
        assert_eq!(layout.row_heights_px.get(&2), Some(&44.));
        assert_eq!(book.cell(0, 2, 1)?.value.unwrap().text, "Keep this value");
        assert!(!book.change_outline(&[0], WorksheetAxis::Row, 1..=4, Ungroup)?);
        Ok(())
    }

    #[test]
    fn column_outline_opens_outer_group_without_opening_inner_group() -> Result<(), Error> {
        use OutlineChange::*;
        let axis = WorksheetAxis::Column;
        let mut book = WorkbookSession::open(crate::new_workbook()?.into())?;
        book.change_dimensions(&[0], axis, 1..=6, DimensionChange::Resize(144.))?;
        let sizes = book.sheet_layout(0).unwrap().col_widths_px.clone();
        book.change_outline(&[0], axis, 1..=6, Group)?;
        book.change_outline(&[0], axis, 2..=3, Group)?;
        book.change_outline(&[0], axis, 2..=2, HideDetail)?;
        book.change_outline(&[0], axis, 1..=1, HideDetail)?;
        assert!(book.change_outline(&[0], axis, 7..=7, ShowDetail)?);
        assert_eq!(
            book.sheet_layout(0).unwrap().hidden_cols,
            [2, 3].into_iter().collect()
        );
        assert!(book.change_outline(&[0], axis, 4..=4, ShowDetail)?);
        let layout = book.sheet_layout(0).unwrap();
        assert!(layout.hidden_cols.is_empty());
        assert_eq!(layout.col_widths_px, sizes);
        Ok(())
    }

    #[test]
    fn outline_respects_summary_above_and_writes_missing_implicit_rows_in_order() {
        let mut sheet = El::new("worksheet")
            .with_child(
                El::new("sheetPr").with_child(El::new("outlinePr").with_attr("summaryBelow", 0)),
            )
            .with_child(
                El::new("sheetData")
                    .with_child(El::new("row").with_child(El::new("c").with_attr("r", "A1")))
                    .with_child(El::new("row").with_child(El::new("c").with_attr("r", "A2")))
                    .with_child(El::new("row").with_attr("r", 4)),
            );
        for action in [OutlineChange::Group, OutlineChange::HideDetail] {
            assert!(
                edit_outline(
                    &mut sheet,
                    WorksheetAxis::Row,
                    1..=2,
                    action,
                    |_| false,
                    |_| false
                )
                .unwrap()
            );
        }
        let rows = sheet
            .child(Local("sheetData"))
            .unwrap()
            .children(Local("row"))
            .collect::<Vec<_>>();
        assert_eq!(
            rows.iter().map(|row| row.attr("r")).collect::<Vec<_>>(),
            vec![Some("1"), Some("2"), Some("3"), Some("4")]
        );
        assert!(rows[0].flag("collapsed", false));
        assert_eq!(rows[1].child(Local("c")).unwrap().attr("r"), Some("A2"));
        assert!(rows[2].flag("hidden", false));
        assert!(
            edit_outline(
                &mut sheet,
                WorksheetAxis::Row,
                0..=0,
                OutlineChange::ShowDetail,
                |_| false,
                |_| false
            )
            .unwrap()
        );
        assert!(
            read_states(&sheet, WorksheetAxis::Row)
                .unwrap()
                .values()
                .all(|row| !row.collapsed && !row.hidden)
        );
    }
}
