use super::*;

impl WorkbookSession {
    /// Whether the selection can reopen an existing fixed array for editing.
    pub fn can_replace_legacy_array(&self, sheet: usize, range: CellMerge) -> bool {
        let index = self.sheet_at(sheet);
        let key = (index, range.first_row, range.first_col);
        let fixed = self.changes.legacy_arrays.get(&key).or_else(|| {
            self.model
                .replaceable_legacy
                .contains(&key)
                .then(|| self.model.arrays.get(&key))
                .flatten()
        });
        fixed.is_some_and(|array| rectangle(key, *array) == range)
            && self
                .check_layout_target(index, range.first_row, range.first_col)
                .is_ok()
            && !self
                .layout_for_sheet(index)
                .is_some_and(|layout| layout.merges.iter().any(|m| range.overlaps(*m)))
            && !self
                .sheet_tables(sheet)
                .any(|(_, table)| range.overlaps(table.range))
    }

    /// Enter one array formula across a fixed worksheet rectangle. An existing
    /// fixed array can be replaced by selecting its entire original rectangle.
    pub fn edit_legacy_array(
        &mut self,
        sheet: usize,
        range: CellMerge,
        source: &str,
    ) -> Result<(), Error> {
        if range.first_row > range.last_row || range.first_col > range.last_col {
            return Err(Error::Edit("The array selection is reversed."));
        }
        grid::coordinate(range.last_row, range.last_col)?;
        if range.area() > super::super::formula::MAX_CELLS as u64 {
            return Err(Error::Edit("The array selection is too large."));
        }
        let index = self.sheet_at(sheet);
        let owner = (index, range.first_row, range.first_col);
        self.check_layout_target(index, range.first_row, range.first_col)?;
        if self
            .layout_for_sheet(index)
            .is_some_and(|layout| layout.merges.iter().any(|m| range.overlaps(*m)))
            || self
                .sheet_tables(sheet)
                .any(|(_, table)| range.overlaps(table.range))
        {
            return Err(Error::Edit(
                "Array formulas need a selection outside tables and merged cells.",
            ));
        }
        let mut replacing = false;
        for (&key, original) in self
            .model
            .arrays
            .range((index, 0, 0)..=(index, u32::MAX, u32::MAX))
        {
            if self.changes.edits.contains_key(&key) {
                continue;
            }
            let existing = rectangle(key, *original);
            if !range.overlaps(existing) {
                continue;
            }
            if existing != range
                || original.dynamic
                || !self.model.replaceable_legacy.contains(&key)
            {
                return Err(Error::Edit(
                    "Select the entire fixed array to change its formula.",
                ));
            }
            replacing = true;
        }
        for (&key, fixed) in self
            .changes
            .legacy_arrays
            .range((index, 0, 0)..=(index, u32::MAX, u32::MAX))
        {
            let existing = rectangle(key, *fixed);
            if range.overlaps(existing) {
                if range != existing {
                    return Err(Error::Edit(
                        "Select the entire fixed array to change its formula.",
                    ));
                }
                replacing = true;
            }
        }
        let target = RangeRef::new(
            CellRef::new(range.first_row, range.first_col),
            CellRef::new(range.last_row, range.last_col),
        );
        if self
            .changes
            .spill_ranges
            .range((index, 0, 0)..=(index, u32::MAX, u32::MAX))
            .any(|(&key, spill)| spill.intersects(&target) && !(key == owner && replacing))
        {
            return Err(Error::Edit("The selection overlaps a spilled array."));
        }
        let mut edits = vec![CellEdit {
            sheet,
            row: range.first_row,
            column: range.first_col,
            value: CellValue::Formula(source),
        }];
        for cell in target.iter() {
            let address = (index, cell.row, cell.col);
            if self
                .model
                .source
                .get(&address)
                .is_some_and(|source| source.read_only)
                && !(replacing && address == owner)
            {
                return Err(Error::Edit(
                    "The selection contains a read-only formula or cell.",
                ));
            }
            if address == owner || replacing {
                continue;
            }
            // Clear previously occupied cells so their formulas, dependencies and
            // stored values cannot compete with the new cached array results.
            let occupied = self.changes.edits.get(&address).map_or_else(
                || self.model.source.contains_key(&address),
                |value| !matches!(value, StoredValue::Blank),
            );
            if occupied {
                edits.push(CellEdit {
                    sheet,
                    row: cell.row,
                    column: cell.col,
                    value: CellValue::Blank,
                });
            }
        }
        self.commit_values(
            &edits,
            true,
            Some((
                owner,
                ArrayRange {
                    last_row: range.last_row,
                    last_col: range.last_col,
                    dynamic: false,
                },
            )),
        )
    }

    pub(super) fn staged_legacy_owner(&self, address: Address) -> Option<Address> {
        self.changes
            .legacy_arrays
            .range((address.0, 0, 0)..=address)
            .find_map(|(&key, fixed)| {
                rectangle(key, *fixed)
                    .contains(address.1, address.2)
                    .then_some(key)
            })
    }
}

fn rectangle((_, row, col): Address, array: ArrayRange) -> CellMerge {
    CellMerge {
        first_row: row,
        first_col: col,
        last_row: array.last_row,
        last_col: array.last_col,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_array_requires_its_whole_rectangle_and_saves_cached_followers() -> Result<(), Error> {
        let mut session = WorkbookSession::open(crate::new_workbook()?.into())?;
        let range = CellMerge {
            first_row: 1,
            first_col: 1,
            last_row: 2,
            last_col: 2,
        };
        session.edit_cell(0, 2, 2, CellValue::Formula("1+1"))?;
        session.edit_legacy_array(0, range, "SEQUENCE(2,2)")?;
        assert_eq!(session.grid_cell(0, 2, 2)?.unwrap().text, "4");
        assert!(session.edit_cell(0, 1, 1, CellValue::Number(9.)).is_err());
        assert!(
            session
                .edit_legacy_array(
                    0,
                    CellMerge {
                        last_row: 1,
                        ..range
                    },
                    "1"
                )
                .is_err()
        );
        let recovered = WorkbookSession::open(session.save_recovery_base()?.into())?;
        assert_eq!(recovered.grid_cell(0, 2, 2)?.unwrap().text, "4");
        assert!(!recovered.model.arrays[&(0, 1, 1)].dynamic);
        let saved = session.save_bytes()?;
        use calamine::{Data, Reader, Xlsx};
        let mut independent = Xlsx::new(std::io::Cursor::new(&saved)).unwrap();
        let cells = independent.worksheet_range_at(0).unwrap().unwrap();
        assert_eq!(cells.get_value((2, 2)), Some(&Data::Float(4.)));
        let mut session = WorkbookSession::open(saved.into())?;
        assert!(!session.model.arrays[&(0, 1, 1)].dynamic);
        assert!(session.can_replace_legacy_array(0, range));
        assert!(!session.can_replace_legacy_array(
            0,
            CellMerge {
                last_row: 1,
                ..range
            }
        ));
        assert!(session.edit_cell(0, 2, 2, CellValue::Blank).is_err());
        session.edit_legacy_array(0, range, "42")?;
        let saved = session.save_bytes()?;
        let session = WorkbookSession::open(saved.into())?;
        assert_eq!(session.grid_cell(0, 2, 2)?.unwrap().text, "42");
        assert!(!session.model.arrays[&(0, 1, 1)].dynamic);
        Ok(())
    }
    #[test]
    fn fixed_array_entry_rejects_invalid_ranges_without_changing_existing_cells()
    -> Result<(), Error> {
        let mut session = WorkbookSession::open(crate::new_workbook()?.into())?;
        session.edit_cell(0, 0, 0, CellValue::Number(12.))?;
        let range = CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 0,
            last_col: 1,
        };
        assert!(
            session
                .edit_legacy_array(
                    0,
                    CellMerge {
                        first_row: 1,
                        ..range
                    },
                    "42"
                )
                .is_err()
        );
        assert!(
            session
                .edit_legacy_array(
                    0,
                    CellMerge {
                        last_row: u32::MAX,
                        ..range
                    },
                    "42"
                )
                .is_err()
        );
        assert!(session.edit_legacy_array(0, range, "SUM(").is_err());
        assert_eq!(session.grid_cell(0, 0, 0)?.unwrap().text, "12");
        session.edit_cell(0, 0, 1, CellValue::Formula("SEQUENCE(2)"))?;
        assert!(session.edit_legacy_array(0, range, "42").is_err());
        assert_eq!(session.grid_cell(0, 1, 1)?.unwrap().text, "2");
        Ok(())
    }
}
