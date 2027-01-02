use std::collections::BTreeSet;

use super::{Address, Error, WorkbookSession, grid};
use crate::formula_reference_spans;

const MAX_TRACE_TARGETS: usize = 128;
const MAX_DYNAMIC_CANDIDATES: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaTraceDirection {
    Precedents,
    Dependents,
}

impl WorkbookSession {
    /// Return worksheet positions for directly referenced cells or formulas.
    /// Ranges in a precedent trace use their first cell as the arrow anchor.
    pub fn trace_formula(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
        direction: FormulaTraceDirection,
    ) -> Result<Vec<(usize, u32, u32)>, Error> {
        if sheet >= self.sheet_names().len() {
            return Err(Error::SheetIndex(sheet));
        }
        self.check_sheet(self.sheet_at(sheet))?;
        grid::coordinate(row, column)?;
        let target = (sheet, row, column);
        let mut cells = BTreeSet::new();
        match direction {
            FormulaTraceDirection::Precedents => {
                let ranges = self.trace_reference_ranges(target);
                cells.extend(
                    ranges
                        .iter()
                        .map(|(anchor, _)| *anchor)
                        .filter(|&anchor| anchor != target)
                        .take(MAX_TRACE_TARGETS),
                );
                if let Some(program) = self
                    .model
                    .program(&self.changes, &(self.sheet_at(sheet), row, column))
                {
                    for &(sheet, row, column) in &program.dependencies {
                        let position = (self.position_of(sheet), row, column);
                        if cells.len() == MAX_TRACE_TARGETS {
                            break;
                        }
                        if position != target
                            && !ranges
                                .iter()
                                .any(|&(first, last)| contains(first, last, position))
                        {
                            cells.insert(position);
                        }
                    }
                }
            }
            FormulaTraceDirection::Dependents => {
                let key = (self.sheet_at(sheet), row, column);
                let indexed = self
                    .model
                    .dependents
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .filter(|key| !self.changes.edits.contains_key(*key))
                    .chain(self.changes.dependents.get(&key).into_iter().flatten());
                cells.extend(
                    indexed
                        .filter(|&&cell| cell != key)
                        .take(MAX_TRACE_TARGETS)
                        .map(|&(sheet, row, column)| (self.position_of(sheet), row, column)),
                );
                // Large references and extended formulas may not have entries in the regular index.
                let dynamic = self
                    .model
                    .dynamic
                    .iter()
                    .filter(|key| !self.changes.edits.contains_key(*key))
                    .chain(
                        self.changes
                            .programs
                            .iter()
                            .filter_map(|(key, program)| program.dynamic.then_some(key)),
                    );
                for &(sheet, row, column) in dynamic.take(MAX_DYNAMIC_CANDIDATES) {
                    if cells.len() == MAX_TRACE_TARGETS {
                        break;
                    }
                    let candidate = (self.position_of(sheet), row, column);
                    if candidate != target
                        && !cells.contains(&candidate)
                        && self
                            .trace_reference_ranges(candidate)
                            .into_iter()
                            .any(|(first, last)| contains(first, last, target))
                    {
                        cells.insert(candidate);
                    }
                }
            }
        }
        Ok(cells.into_iter().collect())
    }

    fn trace_reference_ranges(&self, target: Address) -> Vec<(Address, Address)> {
        let (sheet, row, column) = target;
        let Some(source) = self
            .cell(sheet, row, column)
            .ok()
            .and_then(|cell| cell.formula)
        else {
            return Vec::new();
        };
        let syntax = if source.starts_with('=') {
            source
        } else {
            format!("={source}")
        };
        formula_reference_spans(&syntax)
            .into_iter()
            .filter_map(|reference| {
                if let Some((qualifier, first, last, _)) = reference.syntax.direct() {
                    let owner = match qualifier {
                        None => sheet,
                        Some(qualifier) => self
                            .sheet_names()
                            .iter()
                            .position(|name| name.eq_ignore_ascii_case(qualifier))?,
                    };
                    return Some(((owner, first.0, first.1), (owner, last.0, last.1)));
                }
                let name = reference.syntax.name()?;
                let compatible = self
                    .named_ranges()
                    .iter()
                    .filter(|range| range.name.eq_ignore_ascii_case(name));
                compatible
                    .clone()
                    .find(|range| range.scope == Some(sheet))
                    .or_else(|| compatible.filter(|range| range.scope.is_none()).next())
                    .map(|range| (range.first_cell, range.last_cell))
            })
            .take(MAX_TRACE_TARGETS)
            .collect()
    }
}

fn contains(first: Address, last: Address, target: Address) -> bool {
    first.0 == target.0
        && (first.1..=last.1).contains(&target.1)
        && (first.2..=last.2).contains(&target.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, new_workbook};

    #[test]
    fn traces_whole_column_references_without_expanding_the_grid() -> Result<(), Error> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_cell(0, 50_000, 0, CellValue::Number(4.))?;
        book.set_cell(0, 0, 1, CellValue::Formula("SUM(A:A)"))?;
        assert_eq!(
            book.trace_formula(0, 0, 1, FormulaTraceDirection::Precedents)?,
            [(0, 0, 0)]
        );
        assert_eq!(
            book.trace_formula(0, 50_000, 0, FormulaTraceDirection::Dependents)?,
            [(0, 0, 1)]
        );
        Ok(())
    }

    #[test]
    fn traces_direct_ranges_and_cross_sheet_dependents_after_edits_and_reorder() -> Result<(), Error>
    {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let peer = book.add_sheet()?;
        book.set_cell(0, 0, 0, CellValue::Number(4.))?;
        book.set_cell(0, 0, 1, CellValue::Formula("SUM(A1:A4)"))?;
        book.set_cell(peer, 0, 1, CellValue::Formula("Sheet1!A1*2"))?;
        let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
        assert!(book.move_sheet(peer, 0)?);
        assert_eq!(
            book.trace_formula(1, 0, 1, FormulaTraceDirection::Precedents)?,
            [(1, 0, 0)]
        );
        assert_eq!(
            book.trace_formula(1, 0, 0, FormulaTraceDirection::Dependents)?,
            [(0, 0, 1), (1, 0, 1)]
        );
        book.set_cell(1, 0, 1, CellValue::Formula("A2+1"))?;
        assert_eq!(
            book.trace_formula(1, 0, 0, FormulaTraceDirection::Dependents)?,
            [(0, 0, 1)]
        );
        Ok(())
    }
}
