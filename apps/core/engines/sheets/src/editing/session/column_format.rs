use super::*;

pub(super) fn is_column_range(first: (u32, u32), last: (u32, u32)) -> bool {
    first.0 == 0
        && last.0 == grid::MAX_ROWS - 1
        && (first.1 != 0 || last.1 != grid::MAX_COLUMNS - 1)
}

impl WorkbookSession {
    pub fn can_format_columns(&self, sheet: usize, first: u32, last: u32) -> bool {
        self.check_column_format(self.sheet_at(sheet), first, last)
            .is_ok()
    }

    /// Format whole columns with a per-column default and optional styles at the first
    /// and last rows. The update must be uniform between those rows, except at merges.
    pub fn format_columns_with_row_edges(
        &mut self,
        sheet: usize,
        first: u32,
        last: u32,
        update: impl Fn(CellMerge, &mut CellStyle),
    ) -> Result<bool, Error> {
        self.format_columns(sheet, first, last, true, update)
    }

    pub(super) fn column_style(&self, sheet: usize, column: u32) -> Option<&CellStyle> {
        self.changes
            .column_styles
            .get(&(sheet, column))
            .or_else(|| {
                self.model
                    .styles
                    .get(*self.model.column_styles.get(&(sheet, column))?)
            })
    }

    pub(super) fn original_style_id(&self, (sheet, row, column): Address) -> u32 {
        self.model
            .cell_styles
            .get(&(sheet, row, column))
            .or_else(|| self.model.column_styles.get(&(sheet, column)))
            .copied()
            .unwrap_or(0)
    }

    fn check_column_format(&self, sheet: usize, first: u32, last: u32) -> Result<(), Error> {
        grid::coordinate(0, first)?;
        grid::coordinate(0, last)?;
        if first > last {
            return Err(Error::Edit("Invalid formatting range."));
        }
        if let Some(rules) = self.check_sheet(sheet)? {
            rules.check_protection()?;
        }
        Ok(())
    }

    fn column_overrides(
        &self,
        sheet: usize,
        first: u32,
        last: u32,
    ) -> impl Iterator<Item = Address> + '_ {
        let addresses = (sheet, 0, 0)..=(sheet, grid::MAX_ROWS - 1, grid::MAX_COLUMNS - 1);
        self.model
            .cell_styles
            .range(addresses.clone())
            .map(|(&key, _)| key)
            .filter(|key| !self.changes.styles.contains_key(key))
            .chain(self.changes.styles.range(addresses).map(|(&key, _)| key))
            .filter(move |&(_, _, column)| (first..=last).contains(&column))
    }

    pub(super) fn column_range_styles(
        &self,
        position: usize,
        first: u32,
        last: u32,
    ) -> Result<Box<dyn Iterator<Item = Option<&CellStyle>> + '_>, Error> {
        let sheet = self.sheet_at(position);
        self.check_column_format(sheet, first, last)?;
        let defaults = (first..=last).map(move |column| {
            self.column_style(sheet, column)
                .or_else(|| self.default_style())
        });
        let overrides = self
            .column_overrides(sheet, first, last)
            .filter(move |&(_, row, column)| !self.is_merge_follower_on_sheet(sheet, row, column))
            .map(move |(_, row, column)| self.resolved_cell_style(position, row, column));
        Ok(Box::new(defaults.chain(overrides)))
    }

    pub(super) fn format_columns(
        &mut self,
        sheet: usize,
        first: u32,
        last: u32,
        row_edges: bool,
        update: impl Fn(CellMerge, &mut CellStyle),
    ) -> Result<bool, Error> {
        let sheet = self.sheet_at(sheet);
        self.check_column_format(sheet, first, last)?;
        let layout = self.layout_for_sheet(sheet);
        let large_merges: Vec<_> = layout
            .into_iter()
            .flat_map(|layout| &layout.merges)
            .filter(|merge| merge.area() > CellMerge::MAX_INDEXED_CELLS)
            .copied()
            .collect();
        let merge_at = |row, column| {
            layout
                .and_then(|layout| layout.merge_at(row, column))
                .or_else(|| {
                    large_merges
                        .iter()
                        .copied()
                        .find(|merge| merge.contains(row, column))
                })
        };
        let mut columns = self.changes.column_styles.clone();
        let mut styles = self.changes.styles.clone();
        let mut changed = false;
        let default = self.default_style().cloned().unwrap_or_default();
        for column in first..=last {
            let key = (sheet, column);
            let original = self
                .model
                .column_styles
                .get(&key)
                .and_then(|&id| self.model.styles.get(id))
                .unwrap_or(&default);
            let current = columns.get(&key).unwrap_or(original);
            // Row 2 represents ordinary cells between the first and last rows.
            let next =
                Self::updated_style(original, current, |style| update(cell(1, column), style))?;
            changed |= next != *current;
            if next == *original {
                columns.remove(&key);
            } else {
                columns.insert(key, next);
            }
        }
        let has_override = |key| {
            self.model.cell_styles.contains_key(&key) || self.changes.styles.contains_key(&key)
        };
        let edges = row_edges
            .then_some(first..=last)
            .into_iter()
            .flatten()
            .flat_map(|column| {
                [0, grid::MAX_ROWS - 1]
                    .into_iter()
                    .map(move |row| (sheet, row, column))
            })
            .filter(|&key| !has_override(key) && merge_at(key.1, key.2).is_none());
        let anchors = layout
            .into_iter()
            .flat_map(|layout| &layout.merges)
            .filter(|merge| (first..=last).contains(&merge.first_col))
            .map(|merge| (sheet, merge.first_row, merge.first_col))
            .filter(|&key| !has_override(key));
        for key @ (_, row, column) in self
            .column_overrides(sheet, first, last)
            .chain(edges)
            .chain(anchors)
        {
            let footprint = merge_at(row, column).unwrap_or_else(|| cell(row, column));
            if (row, column) != (footprint.first_row, footprint.first_col) {
                continue;
            }
            let fallback = columns.get(&(sheet, column)).or_else(|| {
                self.model
                    .styles
                    .get(*self.model.column_styles.get(&(sheet, column))?)
            });
            changed |=
                self.stage_style_with_column_default(&mut styles, key, fallback, |style| {
                    update(footprint, style);
                })?;
            if styles.len() > MAX_EDITS + self.changes.styles.len() {
                return Err(Error::Edit("Too many cell styles are staged."));
            }
        }
        self.publish_cell_styles(styles, changed)?;
        if changed {
            Arc::make_mut(&mut self.changes).column_styles = columns;
        }
        Ok(changed)
    }
}

fn cell(row: u32, column: u32) -> CellMerge {
    CellMerge {
        first_row: row,
        first_col: column,
        last_row: row,
        last_col: column,
    }
}
