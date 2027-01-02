use std::{collections::BTreeMap, ops::RangeInclusive};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::WorkbookSession;
use crate::{
    Error, Workbook,
    editing::{PACKAGE_LIMITS, Parts, grid, qualified, trees},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorksheetAxis {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DimensionChange {
    Resize(f64),
    Hide,
    Unhide,
}

impl WorkbookSession {
    /// Edit worksheet dimensions in logical pixels, preserving existing sizes when hiding.
    pub fn change_dimensions(
        &mut self,
        sheets: &[usize],
        axis: WorksheetAxis,
        indices: RangeInclusive<u32>,
        change: DimensionChange,
    ) -> Result<bool, Error> {
        let limit = match axis {
            WorksheetAxis::Row => grid::MAX_ROWS,
            WorksheetAxis::Column => grid::MAX_COLUMNS,
        };
        if indices.is_empty() || *indices.end() >= limit {
            return Err(Error::Edit(
                "The selected rows or columns are out of bounds.",
            ));
        }
        if let DimensionChange::Resize(size) = change
            && (!size.is_finite() || !(4. ..=1200.).contains(&size))
        {
            return Err(Error::Edit("The worksheet size is out of bounds."));
        }
        let mut edits = BTreeMap::new();
        for &sheet in sheets {
            if let Some(rules) = self.check_sheet(self.sheet_at(sheet))? {
                rules.check_protection()?;
            }
            let layout = self.sheet_layout(sheet).ok_or(Error::UnsupportedEdit)?;
            let hidden = match axis {
                WorksheetAxis::Row => &layout.hidden_rows,
                WorksheetAxis::Column => &layout.hidden_cols,
            };
            let affected: Vec<_> = match change {
                DimensionChange::Resize(_) => indices.clone().collect(),
                DimensionChange::Hide => indices
                    .clone()
                    .filter(|index| !hidden.contains(index))
                    .collect(),
                DimensionChange::Unhide => {
                    let mut first = *indices.start();
                    let mut last = *indices.end();
                    while first > 0 && hidden.contains(&(first - 1)) {
                        first -= 1;
                    }
                    while last + 1 < limit && hidden.contains(&(last + 1)) {
                        last += 1;
                    }
                    hidden
                        .iter()
                        .copied()
                        .filter(|index| (first..=last).contains(index))
                        .collect()
                }
            };
            if change == DimensionChange::Hide && affected.len() + hidden.len() >= limit as usize {
                return Err(Error::Edit("Leave at least one row or column visible."));
            }
            if !affected.is_empty() {
                edits.insert(
                    sheet,
                    affected.into_iter().map(|index| (index, change)).collect(),
                );
            }
        }
        self.write_dimension_changes(axis, edits)
    }

    pub(super) fn paste_row_heights(
        &mut self,
        sheets: &[usize],
        heights: &BTreeMap<u32, DimensionChange>,
    ) -> Result<bool, Error> {
        if heights.is_empty() {
            return Ok(false);
        }
        self.write_dimension_changes(
            WorksheetAxis::Row,
            sheets.iter().map(|&sheet| (sheet, heights.clone())).collect(),
        )
    }

    fn write_dimension_changes(
        &mut self,
        axis: WorksheetAxis,
        edits: BTreeMap<usize, BTreeMap<u32, DimensionChange>>,
    ) -> Result<bool, Error> {
        if edits.is_empty() {
            return Ok(false);
        }

        let bytes = self.save_bytes()?;
        let parts = Parts::open(&Workbook::open(&bytes)?)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut replacements = BTreeMap::new();
        for (sheet, edits) in edits {
            let part = parts
                .sheets
                .get(sheet)
                .and_then(Option::as_deref)
                .ok_or(Error::UnsupportedEdit)?;
            let (mut worksheet, _) = trees(&mut package, part)?;
            match axis {
                WorksheetAxis::Row => write_rows(&mut worksheet, &edits)?,
                WorksheetAxis::Column => {
                    grid::write_column_properties(&mut worksheet, &edits, |mut col, change| {
                        write_dimension(&mut col, axis, change);
                        col
                    })
                }
            }
            replacements.insert(opc::normalize(part), opc::encode_xml(&worksheet));
        }
        self.install_structural_bytes(opc::rewrite_parts(&bytes, &PACKAGE_LIMITS, replacements)?)?;
        if axis == WorksheetAxis::Row {
            self.recalculate_all();
        }
        Ok(true)
    }
}

pub(super) fn write_rows(sheet: &mut El, edits: &BTreeMap<u32, DimensionChange>) -> Result<(), Error> {
    let data = sheet
        .child_mut(Local("sheetData"))
        .ok_or(Error::Edit("Missing sheet data."))?;
    let tag = qualified(data, "row");
    let new_row = |index, change| {
        let mut row = El::new(&tag).with_attr("r", index + 1);
        write_dimension(&mut row, WorksheetAxis::Row, change);
        row.into()
    };
    let mut edits = edits.iter().peekable();
    let mut next = 0;
    let mut nodes = Vec::with_capacity(data.children.len());
    for mut node in std::mem::take(&mut data.children) {
        if let Node::El(row) = &mut node
            && row.is(Local("row"))
        {
            let index = row
                .attr("r")
                .and_then(|number| number.parse::<u32>().ok())
                .and_then(|number| number.checked_sub(1))
                .unwrap_or(next);
            while let Some((&index, &change)) = edits.next_if(|(key, _)| **key < index) {
                nodes.push(new_row(index, change));
            }
            if let Some((_, &change)) = edits.next_if(|(key, _)| **key == index) {
                write_dimension(row, WorksheetAxis::Row, change);
            }
            // An inserted explicit row must not renumber a following implicit row.
            if row.attr("r").is_none() {
                row.set_attr("r", index + 1);
            }
            next = index + 1;
        }
        nodes.push(node);
    }
    nodes.extend(edits.map(|(&index, &change)| new_row(index, change)));
    data.children = nodes;
    Ok(())
}

fn write_dimension(element: &mut El, axis: WorksheetAxis, change: DimensionChange) {
    let (size, custom, scale) = match axis {
        WorksheetAxis::Row => ("ht", "customHeight", 0.75),
        WorksheetAxis::Column => ("width", "customWidth", 1. / 7.),
    };
    match change {
        DimensionChange::Hide => {
            element.set_attr("hidden", 1);
        }
        DimensionChange::Unhide => {
            element.remove_attr("hidden");
            if element
                .attr(size)
                .and_then(|value| value.parse::<f64>().ok())
                .is_some_and(|value| value <= 0.)
            {
                element.remove_attr(size);
                element.remove_attr(custom);
            }
        }
        DimensionChange::Resize(pixels) => {
            element.set_attr(size, pixels * scale);
            element.set_attr(custom, 1);
            element.remove_attr("hidden");
            if axis == WorksheetAxis::Column {
                element.remove_attr("bestFit");
            }
        }
    }
}
