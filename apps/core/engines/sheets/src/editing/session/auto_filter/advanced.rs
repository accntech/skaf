//! Filter a worksheet in place using a range of criteria.
use std::collections::{BTreeMap, BTreeSet};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{
    Error, FilterComparison, FilterCondition, Scalar, WorkbookSession, grid, qualified, rule,
};
use crate::{
    Workbook,
    editing::{
        PACKAGE_LIMITS, Parts,
        session::dimensions::{DimensionChange, write_rows},
        style::{
            ADVANCED_FILTER_EXTENSION, CellMerge, advanced_filter_element, advanced_filter_rows,
        },
        trees,
    },
};

const DATA_CELLS: u64 = 16_384;
const CRITERIA_CELLS: u64 = 512;
const MAX_COMPARISONS: u64 = 2_000_000;
const PREFIX: &str = "skafAdvanced";

#[derive(Default)]
struct SavedFilter {
    ranges: Option<(CellMerge, CellMerge)>,
    owned: BTreeSet<u32>,
}

enum Command {
    Apply(CellMerge, CellMerge),
    Reapply,
    Clear,
}

struct Criterion {
    column: u32,
    condition: FilterCondition,
    numeric_ordering: bool,
}

impl Criterion {
    fn matches(&self, value: Scalar) -> bool {
        if matches!(value, Scalar::Unknown)
            || (self.numeric_ordering && !matches!(value, Scalar::Number(_)))
        {
            return false;
        }
        rule::compare(&value, &self.condition)
    }
}

impl WorkbookSession {
    pub fn has_advanced_filter(&self, sheet: usize) -> bool {
        self.sheet_layout(sheet)
            .is_some_and(|layout| layout.advanced_filtered_rows.is_some())
    }

    /// Filter worksheet rows using OR between criteria rows and AND within each row.
    pub fn set_advanced_filter(
        &mut self,
        sheet: usize,
        data: CellMerge,
        criteria: CellMerge,
    ) -> Result<bool, Error> {
        self.change_advanced_filter(sheet, Command::Apply(data, criteria))
    }

    /// Evaluate the saved criteria against the current worksheet values.
    pub fn reapply_advanced_filter(&mut self, sheet: usize) -> Result<bool, Error> {
        self.change_advanced_filter(sheet, Command::Reapply)
    }

    /// Remove the criteria and show rows hidden by this filter.
    pub fn clear_advanced_filter(&mut self, sheet: usize) -> Result<bool, Error> {
        self.change_advanced_filter(sheet, Command::Clear)
    }

    fn change_advanced_filter(&mut self, sheet: usize, command: Command) -> Result<bool, Error> {
        let physical = self.sheet_at(sheet);
        self.check_layout_target(physical, 0, 0)?;
        let layout = self.sheet_layout(sheet).ok_or(Error::UnsupportedEdit)?;
        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let path = parts
            .sheets
            .get(sheet)
            .and_then(Option::as_ref)
            .ok_or(Error::UnsupportedEdit)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let (mut xml, _) = trees(&mut package, path)?;
        let previous = read_filter(&xml);
        let ranges = match command {
            Command::Apply(data, criteria) => Some((data, criteria)),
            Command::Reapply => Some(previous.ranges.ok_or(Error::Edit(
                "The saved filter ranges are unavailable. Clear the filter and apply it again.",
            ))?),
            Command::Clear if layout.advanced_filtered_rows.is_some() => None,
            Command::Clear => return Ok(false),
        };
        let ordinary_filters = self
            .model
            .filters
            .get(physical)
            .into_iter()
            .flatten()
            .map(|filter| filter.range)
            .chain(self.sheet_tables(sheet).map(|(_, table)| table.range));
        for area in ordinary_filters {
            if previous
                .owned
                .range(area.first_row..=area.last_row)
                .next()
                .is_some()
                || ranges.is_some_and(|(data, _)| {
                    data.first_row < area.last_row && area.first_row <= data.last_row
                })
            {
                return Err(Error::Edit(
                    "Select rows outside tables and ordinary filters.",
                ));
            }
        }

        let mut owned = BTreeSet::new();
        if let Some((data, criteria)) = ranges {
            validate_ranges(data, criteria)?;
            let data_rows = data.first_row + 1..=data.last_row;
            if has_outline_rows(&xml, |row| {
                data_rows.contains(&row) || previous.owned.contains(&row)
            })? {
                return Err(Error::Edit(
                    "Ungroup the affected rows before applying an advanced filter.",
                ));
            }
            let value = |row, col| self.model.lookup(&self.changes, (physical, row, col));
            let tests = build_criteria(data, criteria, value)?;
            for row in data_rows {
                if (previous.owned.contains(&row) || !layout.hidden_rows.contains(&row))
                    && !tests.iter().any(|group| {
                        group
                            .iter()
                            .all(|test| test.matches(value(row, test.column)))
                    })
                {
                    owned.insert(row);
                }
            }
        } else if has_outline_rows(&xml, |row| previous.owned.contains(&row))? {
            return Err(Error::Edit(
                "Ungroup the advanced filter rows before clearing the filter.",
            ));
        }

        let mut changes = BTreeMap::new();
        for &row in previous.owned.difference(&owned) {
            if layout.hidden_rows.contains(&row) {
                changes.insert(row, DimensionChange::Unhide);
            }
        }
        for &row in &owned {
            if !layout.hidden_rows.contains(&row) {
                changes.insert(row, DimensionChange::Hide);
            }
        }
        if ranges.is_some()
            && ranges == previous.ranges
            && owned == previous.owned
            && changes.is_empty()
        {
            return Ok(false);
        }
        if !changes.is_empty() {
            write_rows(&mut xml, &changes)?;
        }
        write_filter(&mut xml, ranges, &owned);
        let next = opc::rewrite_parts(
            &bytes,
            &PACKAGE_LIMITS,
            BTreeMap::from([(path.clone(), opc::encode_xml(&xml))]),
        )?;
        self.install_structural_bytes(next)?;
        self.recalculate_all();
        Ok(true)
    }
}

fn validate_ranges(data: CellMerge, criteria: CellMerge) -> Result<(), Error> {
    for (range, limit) in [(data, DATA_CELLS), (criteria, CRITERIA_CELLS)] {
        grid::coordinate(range.first_row, range.first_col)?;
        grid::coordinate(range.last_row, range.last_col)?;
        if range.first_row >= range.last_row || range.first_col > range.last_col {
            return Err(Error::Edit(
                "The data and criteria ranges each need a header and at least one row.",
            ));
        }
        if u64::from(range.last_row - range.first_row + 1)
            * u64::from(range.last_col - range.first_col + 1)
            > limit
        {
            return Err(Error::Edit("Select smaller data or criteria ranges."));
        }
    }
    if data.overlaps(criteria) {
        return Err(Error::Edit(
            "The criteria range must be outside the data range.",
        ));
    }
    Ok(())
}

fn build_criteria(
    data: CellMerge,
    criteria: CellMerge,
    value: impl Fn(u32, u32) -> Scalar,
) -> Result<Vec<Vec<Criterion>>, Error> {
    let header = |row, col| match value(row, col) {
        Scalar::Text(text) if !text.trim().is_empty() => Some(text.trim().to_lowercase()),
        _ => None,
    };
    let mut headers = BTreeMap::new();
    for column in data.first_col..=data.last_col {
        if let Some(title) = header(data.first_row, column) {
            headers
                .entry(title)
                .and_modify(|column| *column = None)
                .or_insert(Some(column));
        }
    }
    let matching = (criteria.first_col..=criteria.last_col)
        .map(|column| {
            header(criteria.first_row, column)
                .and_then(|title| headers.get(&title).copied().flatten())
                .map(|data_column| (column, data_column))
                .ok_or(Error::Edit(
                    "Each criteria heading must match one data heading.",
                ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut groups = Vec::new();
    let mut count = 0;
    for row in criteria.first_row + 1..=criteria.last_row {
        let mut tests = Vec::new();
        for &(criteria_column, data_column) in &matching {
            if let Some(test) = condition(data_column, value(row, criteria_column))? {
                tests.push(test);
            }
        }
        if !tests.is_empty() {
            count += tests.len() as u64;
            groups.push(tests);
        }
    }
    if groups.is_empty() {
        return Err(Error::Edit(
            "Enter at least one criterion below the headings.",
        ));
    }
    if count * u64::from(data.last_row - data.first_row) > MAX_COMPARISONS {
        return Err(Error::Edit("Select smaller ranges or use fewer criteria."));
    }
    Ok(groups)
}

fn condition(column: u32, value: Scalar) -> Result<Option<Criterion>, Error> {
    use FilterComparison::*;
    let (comparison, value) = match value {
        Scalar::Number(value) => (Equal, value.to_string()),
        Scalar::Boolean(value) => (Equal, value.to_string()),
        Scalar::Blank => return Ok(None),
        Scalar::Text(text) if text.is_empty() => return Ok(None),
        Scalar::Text(text) => {
            let operators = [
                ("<=", LessOrEqual),
                (">=", GreaterOrEqual),
                ("<>", NotEqual),
                ("<", Less),
                (">", Greater),
                ("=", Equal),
            ];
            operators
                .into_iter()
                .find_map(|(op, comparison)| {
                    text.strip_prefix(op)
                        .map(|value| (comparison, value.to_owned()))
                })
                .unwrap_or_else(|| {
                    (
                        Equal,
                        text.replace('~', "~~")
                            .replace('*', "~*")
                            .replace('?', "~?"),
                    )
                })
        }
        _ => {
            return Err(Error::Edit(
                "A criteria cell contains an error or unavailable value.",
            ));
        }
    };
    let numeric_ordering = !matches!(comparison, Equal | NotEqual)
        && value.trim().parse::<f64>().is_ok_and(f64::is_finite);
    Ok(Some(Criterion {
        column,
        condition: FilterCondition { comparison, value },
        numeric_ordering,
    }))
}

fn has_outline_rows(xml: &El, affected: impl Fn(u32) -> bool) -> Result<bool, Error> {
    let Some(data) = xml.child(Local("sheetData")) else {
        return Ok(false);
    };
    let mut next = 0;
    for row in data.children(Local("row")) {
        let index = grid::row_number(row, &mut next)?;
        if affected(index)
            && (row.flag("collapsed", false)
                || row.attr("outlineLevel").is_some_and(|level| level != "0"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_filter(sheet: &El) -> SavedFilter {
    let Some(extension) = advanced_filter_element(sheet) else {
        return SavedFilter::default();
    };
    let reference = |kind| {
        extension
            .children(Local("formula"))
            .find(|item| item.attr("kind") == Some(kind))
            .and_then(|item| {
                let text = item.deep_text();
                let (first, last) = text.split_once(':')?;
                let (first_row, first_col) = grid::cell_ref(first).ok()?;
                let (last_row, last_col) = grid::cell_ref(last).ok()?;
                Some(CellMerge {
                    first_row,
                    first_col,
                    last_row,
                    last_col,
                })
            })
    };
    SavedFilter {
        ranges: reference("data").zip(reference("criteria")),
        owned: advanced_filter_rows(extension),
    }
}

fn write_filter(sheet: &mut El, ranges: Option<(CellMerge, CellMerge)>, owned: &BTreeSet<u32>) {
    let tag = qualified(sheet, "extLst");
    if sheet.child(Local("extLst")).is_none() && ranges.is_some() {
        sheet.children.push(El::new(tag).into());
    }
    let Some(list) = sheet.child_mut(Local("extLst")) else {
        return;
    };
    list.children.retain(|node| !matches!(node, Node::El(el) if el.is(Local("ext")) && el.attr("uri") == Some(ADVANCED_FILTER_EXTENSION)));
    if let Some((data, criteria)) = ranges {
        // Formula references follow the workbook's structural edits.
        let formula = |kind, reference: String| {
            El::new(format!("{PREFIX}:formula"))
                .with_attr("kind", kind)
                .with_text(reference)
        };
        let reference = |range: CellMerge| {
            format!(
                "{}:{}",
                grid::reference((range.first_row, range.first_col)),
                grid::reference((range.last_row, range.last_col))
            )
        };
        let mut filter = El::new(format!("{PREFIX}:filter"))
            .with_attr(&format!("xmlns:{PREFIX}"), ADVANCED_FILTER_EXTENSION)
            .with_child(formula("data", reference(data)))
            .with_child(formula("criteria", reference(criteria)));
        for row in owned {
            let row = row + 1;
            filter.push(formula("row", format!("{row}:{row}")));
        }
        list.children.push(
            El::new(qualified(list, "ext"))
                .with_attr("uri", ADVANCED_FILTER_EXTENSION)
                .with_child(filter)
                .into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, WorksheetAxis, new_workbook};

    fn area(top: u32, left: u32, bottom: u32, right: u32) -> CellMerge {
        CellMerge {
            first_row: top,
            first_col: left,
            last_row: bottom,
            last_col: right,
        }
    }

    #[test]
    fn criteria_rows_union_and_reapply_preserves_manual_visibility() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        for (col, heading) in [(0, "Region"), (1, "Amount"), (3, "region"), (4, "amount")] {
            book.edit_cell(0, 0, col, CellValue::Text(heading))?;
        }
        for (row, region, amount) in [
            (1, "North", Some(15.)),
            (2, "North", Some(2.)),
            (3, "South", Some(6.)),
            (4, "South", Some(15.)),
            (5, "South", None),
            (6, "West", Some(20.)),
        ] {
            book.edit_cell(0, row, 0, CellValue::Text(region))?;
            if let Some(amount) = amount {
                book.edit_cell(0, row, 1, CellValue::Number(amount))?;
            }
        }
        for (row, region, comparison) in [(1, "north", ">=10"), (2, "south", "<10")] {
            book.edit_cell(0, row, 3, CellValue::Text(region))?;
            book.edit_cell(0, row, 4, CellValue::Text(comparison))?;
        }
        book.edit_cell(0, 0, 7, CellValue::Formula("SUBTOTAL(9,B2:B7)"))?;
        book.change_dimensions(&[0], WorksheetAxis::Row, 6..=7, DimensionChange::Hide)?;
        assert!(book.set_advanced_filter(0, area(0, 0, 6, 1), area(0, 3, 2, 4))?);
        let hidden = |book: &WorkbookSession| {
            book.sheet_layout(0)
                .unwrap()
                .hidden_rows
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
        };

        let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
        assert!(book.has_advanced_filter(0));
        assert_eq!(hidden(&book), BTreeSet::from([2, 4, 5, 6, 7]));
        assert_eq!(book.cell(0, 0, 7)?.value.unwrap().text, "41");
        book.edit_cell(0, 1, 4, CellValue::Text(">=1"))?;
        assert!(book.reapply_advanced_filter(0)?);
        assert_eq!(hidden(&book), BTreeSet::from([4, 5, 6, 7]));
        assert_eq!(book.cell(0, 0, 7)?.value.unwrap().text, "43");
        assert!(!book.reapply_advanced_filter(0)?);

        book.shift_cells_with_metadata(0, area(0, 0, 0, grid::MAX_COLUMNS - 1), true, true)?;
        assert!(book.clear_advanced_filter(0)?);
        assert!(!book.has_advanced_filter(0));
        assert_eq!(hidden(&book), BTreeSet::from([7, 8]));
        assert_eq!(book.cell(0, 1, 7)?.value.unwrap().text, "58");
        Ok(())
    }
}
