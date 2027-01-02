use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use gridcraft_engine::{
    core::{CellRef, RangeRef},
    formula::{Anchor, BinOp, Expr, RefKind, Reference, SheetSel, parse, print},
};

use super::{
    table_movement::{TableMove, TableReference},
    *,
};
use crate::editing::Coord;

impl WorkbookSession {
    /// Move a rectangular cell block and preserve formula references across workbooks.
    pub fn move_cells_to_workbook(
        &mut self,
        sheet: usize,
        source: CellMerge,
        source_path: Option<&Path>,
        target: &mut Self,
        target_sheet: usize,
        destination: Coord,
        target_path: Option<&Path>,
    ) -> Result<(), Error> {
        if source.first_row > source.last_row
            || source.first_col > source.last_col
            || source.area() > MAX_EDITS as u64
        {
            return Err(Error::Edit("Cut a smaller rectangular range."));
        }
        grid::coordinate(source.last_row, source.last_col)?;
        grid::coordinate(destination.0, destination.1)?;
        let last = (
            destination.0 + source.last_row - source.first_row,
            destination.1 + source.last_col - source.first_col,
        );
        grid::coordinate(last.0, last.1)?;
        let target_range = CellMerge {
            first_row: destination.0,
            first_col: destination.1,
            last_row: last.0,
            last_col: last.1,
        };
        let source_merges = contained_merges(self, sheet, source)?;
        let target_merges = contained_merges(target, target_sheet, target_range)?;
        for (book, sheet, area) in [
            (&*self, sheet, source),
            (&*target, target_sheet, target_range),
        ] {
            let index = book.sheet_at(sheet);
            if let Some(rules) = book.check_sheet(index)? {
                rules.check_protection()?;
            }
            for row in area.first_row..=area.last_row {
                for col in area.first_col..=area.last_col {
                    book.check_value_metadata((index, row, col))?;
                }
            }
        }
        let mapping = Move {
            from: RangeRef::new(
                CellRef::new(source.first_row, source.first_col),
                CellRef::new(source.last_row, source.last_col),
            ),
            to: CellRef::new(destination.0, destination.1),
        };
        let destination_name = target
            .sheet_names()
            .get(target_sheet)
            .ok_or(Error::SheetIndex(target_sheet))?;
        let mut source_formulas = Vec::new();
        let mut target_formulas = BTreeMap::new();
        let mut source_links = LinkCache::new(self);
        let mut target_links = LinkCache::new(target);
        let table_move =
            TableMove::prepare(self, sheet, source, target, target_sheet, target_range)?;
        let mut formula_move = FormulaMove {
            source: self,
            source_sheet: sheet,
            target_sheet,
            target_name: destination_name,
            mapping: &mapping,
            table_move: &table_move,
            source_links: &mut source_links,
            target_links: &mut target_links,
        };
        for (host, row, col) in self.formula_positions() {
            let Some(text) = self.cell(host, row, col)?.formula else {
                continue;
            };
            let carried = host == sheet && source.contains(row, col);
            let Some(expr) = parse(text.trim_start_matches('=')).ok() else {
                if carried {
                    return Err(Error::Edit("A moved formula could not be read."));
                }
                continue;
            };
            let (mapped, changed) = formula_move.map(expr, host, (row, col), carried)?;
            if carried {
                target_formulas.insert((row, col), print(&mapped));
            } else if changed {
                source_formulas.push((host, row, col, print(&mapped)));
            }
        }
        let mut table_formulas = Vec::new();
        for (slot, position, formula) in table_move.formulas() {
            let expression = parse(formula.trim_start_matches('='))
                .map_err(|_| Error::Edit("A table formula could not be read."))?;
            let (mapped, _) = formula_move.map(expression, sheet, position, true)?;
            table_formulas.push((slot, print(&mapped)));
        }
        let mut outgoing = apply_links(self, target_path, source_links, |source_sheet, new| {
            let original_row = source.first_row + new.0 - destination.0;
            let original_col = source.first_col + new.1 - destination.1;
            debug_assert_eq!(source_sheet, target_sheet);
            read_value(self, sheet, original_row, original_col)
        })?;
        let mut incoming = apply_links(target, source_path, target_links, |source_sheet, pos| {
            read_value(self, source_sheet, pos.0, pos.1)
        })?;
        let mut target_values = Vec::new();
        let mut target_styles = Vec::new();
        let mut source_styles = Vec::new();
        let mut target_validations = Vec::new();
        let mut source_validations = Vec::new();
        let mut target_comments = Vec::new();
        let mut source_comments = Vec::new();
        let mut source_edits = source_formulas
            .iter()
            .map(|(host, row, col, text)| CellEdit {
                sheet: *host,
                row: *row,
                column: *col,
                value: CellValue::Formula(text),
            })
            .collect::<Vec<_>>();
        for row in source.first_row..=source.last_row {
            for col in source.first_col..=source.last_col {
                let (new_row, new_col) = (
                    destination.0 + row - source.first_row,
                    destination.1 + col - source.first_col,
                );
                let value = if let Some(formula) = target_formulas.remove(&(row, col)) {
                    StoredValue::Formula(formula)
                } else {
                    read_value(self, sheet, row, col)?
                };
                target_values.push((new_row, new_col, value));
                source_edits.push(CellEdit {
                    sheet,
                    row,
                    column: col,
                    value: CellValue::Blank,
                });
                source_styles.push((
                    row,
                    col,
                    self.inherited_cell_style(sheet, col)
                        .cloned()
                        .unwrap_or_default(),
                ));
                target_styles.push((
                    new_row,
                    new_col,
                    self.resolved_cell_style(sheet, row, col)
                        .cloned()
                        .unwrap_or_default(),
                ));
                let rule = self.validation_rule(sheet, row, col);
                if rule.is_some() {
                    source_validations.push((row, col, None));
                }
                if rule.is_some()
                    || target
                        .validation_rule(target_sheet, new_row, new_col)
                        .is_some()
                {
                    target_validations.push((new_row, new_col, rule));
                }
                if let Some(comment) = self.clipboard_comment(sheet, row, col) {
                    source_comments.push((row, col));
                    target_comments.push((new_row, new_col, comment));
                }
            }
        }
        if !source_merges.is_empty() {
            outgoing.unmerge_selection(sheet, source)?;
        }
        if !target_merges.is_empty() {
            incoming.unmerge_selection(target_sheet, target_range)?;
        }
        incoming.edit_cells(
            &target_values
                .iter()
                .map(|(row, col, value)| CellEdit {
                    sheet: target_sheet,
                    row: *row,
                    column: *col,
                    value: as_cell_value(value),
                })
                .collect::<Vec<_>>(),
        )?;
        outgoing.edit_cells(&source_edits)?;
        incoming.set_cell_styles(target_sheet, target_styles)?;
        outgoing.set_cell_styles(sheet, source_styles)?;
        incoming.paste_validation_rules(target_sheet, &target_validations)?;
        outgoing.paste_validation_rules(sheet, &source_validations)?;
        incoming.paste_cell_comments(target_sheet, &target_comments)?;
        outgoing.clear_cell_comments(sheet, &source_comments)?;
        if !source_merges.is_empty() {
            let target_index = incoming.sheet_at(target_sheet);
            let mut layout = incoming
                .layout_for_sheet(target_index)
                .cloned()
                .unwrap_or_default();
            for merge in source_merges {
                layout.add_merge(CellMerge {
                    first_row: destination.0 + merge.first_row - source.first_row,
                    first_col: destination.1 + merge.first_col - source.first_col,
                    last_row: destination.0 + merge.last_row - source.first_row,
                    last_col: destination.1 + merge.last_col - source.first_col,
                });
            }
            Arc::make_mut(&mut incoming.changes)
                .layouts
                .insert(target_index, Arc::new(layout));
        }
        (outgoing, incoming) =
            table_move.apply(outgoing, sheet, incoming, target_sheet, table_formulas)?;
        (outgoing, incoming) = super::hyperlink_move::move_links(
            outgoing,
            sheet,
            source,
            source_path,
            incoming,
            target_sheet,
            target_range,
        )?;
        *self = outgoing;
        *target = incoming;
        Ok(())
    }
}

struct FormulaMove<'a> {
    source: &'a WorkbookSession,
    source_sheet: usize,
    target_sheet: usize,
    target_name: &'a str,
    mapping: &'a Move,
    table_move: &'a TableMove,
    source_links: &'a mut LinkCache,
    target_links: &'a mut LinkCache,
}

impl FormulaMove<'_> {
    fn map(
        &mut self,
        expr: Expr,
        host: usize,
        position: Coord,
        carried: bool,
    ) -> Result<(Expr, bool), Error> {
        let mut trouble = None;
        let mut changed = false;
        let mapped = expr.map(&mut |node| {
            let node = match self.table_move.resolve(&node, host, position, carried) {
                Ok(Some(TableReference::Keep(node))) => {
                    changed = true;
                    return node;
                }
                Ok(Some(TableReference::Cells(reference))) => Expr::Ref(reference),
                Ok(None) => node,
                Err(error) => {
                    trouble = Some(error);
                    return node;
                }
            };
            let Expr::Ref(mut reference) = node else {
                if carried
                    && match &node {
                        Expr::Struct(_) => true,
                        Expr::Name(name) | Expr::Call(name, _) => self
                            .source
                            .model
                            .parts
                            .formula_names
                            .iter()
                            .any(|defined| defined.name.eq_ignore_ascii_case(name)),
                        _ => false,
                    }
                {
                    trouble = Some(Error::Edit(
                        "A carried formula uses a local table or defined name.",
                    ));
                }
                return node;
            };
            let referred = match &reference.sheet {
                SheetSel::Current => Some(host),
                SheetSel::Named(name) => self
                    .source
                    .sheet_names()
                    .iter()
                    .position(|sheet| sheet.eq_ignore_ascii_case(name)),
                SheetSel::Span(..) => None,
            };
            let range = reference.range();
            let result: Result<Expr, Error> = (|| {
                if referred == Some(self.source_sheet) && self.mapping.from.intersects(&range) {
                    changed = true;
                    let moved = intersection(range, self.mapping.from);
                    let mut carried_reference = if moved == range {
                        reference.clone()
                    } else {
                        restrict(&reference, moved)
                    };
                    self.mapping.translate(&mut carried_reference);
                    if carried {
                        carried_reference.sheet = SheetSel::Current;
                    } else {
                        self.source_links.reference(
                            self.target_sheet,
                            self.target_name,
                            carried_reference.range(),
                            &mut carried_reference,
                        )?;
                    }
                    if moved == range {
                        return Ok(Expr::Ref(carried_reference));
                    }
                    let mut union = Expr::Ref(carried_reference);
                    for piece in subtract(range, moved) {
                        let mut refer = restrict(&reference, piece);
                        if carried {
                            let name = self
                                .source
                                .sheet_names()
                                .get(self.source_sheet)
                                .ok_or(Error::SheetIndex(self.source_sheet))?;
                            self.target_links.reference(
                                self.source_sheet,
                                name,
                                piece,
                                &mut refer,
                            )?;
                        }
                        union =
                            Expr::Binary(BinOp::Union, Box::new(union), Box::new(Expr::Ref(refer)));
                    }
                    return Ok(Expr::Paren(Box::new(union)));
                }
                if carried {
                    let sheet = referred.ok_or(Error::Edit(
                        "A moved formula has an unsupported external or 3-D reference.",
                    ))?;
                    let name = self
                        .source
                        .sheet_names()
                        .get(sheet)
                        .ok_or(Error::SheetIndex(sheet))?;
                    self.target_links
                        .reference(sheet, name, range, &mut reference)?;
                }
                Ok(Expr::Ref(reference.clone()))
            })();
            result.unwrap_or_else(|error| {
                trouble = Some(error);
                Expr::Ref(reference)
            })
        });
        if let Some(error) = trouble {
            return Err(error);
        }
        Ok((mapped, changed))
    }
}

fn contained_merges(
    book: &WorkbookSession,
    sheet: usize,
    area: CellMerge,
) -> Result<Vec<CellMerge>, Error> {
    let merges = book
        .sheet_layout(sheet)
        .into_iter()
        .flat_map(|layout| layout.merges.iter().copied())
        .filter(|merge| merge.overlaps(area))
        .collect::<Vec<_>>();
    if merges.iter().any(|merge| {
        !area.contains(merge.first_row, merge.first_col)
            || !area.contains(merge.last_row, merge.last_col)
    }) {
        return Err(Error::Edit(
            "Select the entire merged cell before cutting or pasting.",
        ));
    }
    Ok(merges)
}

pub(super) fn intersection(first: RangeRef, second: RangeRef) -> RangeRef {
    RangeRef::new(
        CellRef::new(
            first.start.row.max(second.start.row),
            first.start.col.max(second.start.col),
        ),
        CellRef::new(
            first.end.row.min(second.end.row),
            first.end.col.min(second.end.col),
        ),
    )
}

/// Partition the retained cells around a non-empty intersection without expanding coordinates.
pub(super) fn subtract(whole: RangeRef, removed: RangeRef) -> Vec<RangeRef> {
    let mut parts = Vec::with_capacity(4);
    let mut add = |first_row, first_col, last_row, last_col| {
        parts.push(RangeRef::new(
            CellRef::new(first_row, first_col),
            CellRef::new(last_row, last_col),
        ));
    };
    if whole.start.row < removed.start.row {
        add(
            whole.start.row,
            whole.start.col,
            removed.start.row - 1,
            whole.end.col,
        );
    }
    if removed.end.row < whole.end.row {
        add(
            removed.end.row + 1,
            whole.start.col,
            whole.end.row,
            whole.end.col,
        );
    }
    if whole.start.col < removed.start.col {
        add(
            removed.start.row,
            whole.start.col,
            removed.end.row,
            removed.start.col - 1,
        );
    }
    if removed.end.col < whole.end.col {
        add(
            removed.start.row,
            removed.end.col + 1,
            removed.end.row,
            whole.end.col,
        );
    }
    parts
}

fn restrict(reference: &Reference, range: RangeRef) -> Reference {
    let (first_absolute, last_absolute) = match reference.kind {
        RefKind::Range(first, last) => {
            ((first.row_abs, first.col_abs), (last.row_abs, last.col_abs))
        }
        RefKind::Cell(at) => ((at.row_abs, at.col_abs), (at.row_abs, at.col_abs)),
        RefKind::Rows(_, first, _, last) => ((first, false), (last, false)),
        RefKind::Cols(_, first, _, last) => ((false, first), (false, last)),
    };
    let anchor = |at: CellRef, (row_abs, col_abs)| Anchor {
        row: at.row,
        col: at.col,
        row_abs,
        col_abs,
    };
    let kind = if range.is_single() {
        RefKind::Cell(anchor(range.start, first_absolute))
    } else {
        RefKind::Range(
            anchor(range.start, first_absolute),
            anchor(range.end, last_absolute),
        )
    };
    Reference {
        sheet: reference.sheet.clone(),
        kind,
    }
}

struct Move {
    from: RangeRef,
    to: CellRef,
}

impl Move {
    fn translate(&self, reference: &mut Reference) {
        let shift = |anchor: &mut Anchor| {
            anchor.row = anchor.row + self.to.row - self.from.start.row;
            anchor.col = anchor.col + self.to.col - self.from.start.col;
        };
        match &mut reference.kind {
            RefKind::Cell(anchor) => shift(anchor),
            RefKind::Range(first, last) => {
                shift(first);
                shift(last);
            }
            _ => {}
        }
    }
}

struct LinkCache {
    first_index: usize,
    sheets: BTreeMap<usize, (usize, String, BTreeSet<Coord>)>,
}

impl LinkCache {
    fn new(destination: &WorkbookSession) -> Self {
        Self {
            first_index: destination.model.parts.external_links.reference_count() + 1,
            sheets: BTreeMap::new(),
        }
    }

    fn reference(
        &mut self,
        sheet: usize,
        name: &str,
        range: RangeRef,
        reference: &mut Reference,
    ) -> Result<(), Error> {
        if range.count() > MAX_EDITS as u64 {
            return Err(Error::Edit(
                "A moved formula's external reference is too large to cache.",
            ));
        }
        let next = self.first_index + self.sheets.len();
        let (index, _, cached) = self
            .sheets
            .entry(sheet)
            .or_insert_with(|| (next, name.to_owned(), BTreeSet::new()));
        cached.extend(range.iter().map(|cell| (cell.row, cell.col)));
        if cached.len() > MAX_EDITS {
            return Err(Error::TooLarge);
        }
        reference.sheet = SheetSel::Named(format!("[{index}]{name}"));
        Ok(())
    }
}

fn apply_links(
    destination: &WorkbookSession,
    path: Option<&Path>,
    links: LinkCache,
    value: impl Fn(usize, Coord) -> Result<StoredValue, Error>,
) -> Result<WorkbookSession, Error> {
    if links.sheets.is_empty() {
        return Ok(destination.clone());
    }
    let source = path.ok_or(Error::Edit(
        "Save both workbooks before moving cells with linked formulas.",
    ))?;
    let url = links::local_file_url(source)?;
    let mut bytes = destination.save_bytes()?;
    let mut sheets = links.sheets.into_iter().collect::<Vec<_>>();
    sheets.sort_unstable_by_key(|(_, (index, ..))| *index);
    for (sheet, (index, name, coords)) in sheets {
        let data = coords
            .into_iter()
            .map(|pos| Ok((pos, value(sheet, pos)?)))
            .collect::<Result<Vec<_>, Error>>()?;
        let data = data
            .iter()
            .map(|(pos, value)| (*pos, *pos, as_cell_value(value)))
            .collect::<Vec<_>>();
        let (next, actual) =
            links::create_external_link(&bytes, &destination.model.parts.main, &url, &name, &data)?;
        if actual != index {
            return Err(Error::Edit("The workbook link index has changed."));
        }
        bytes = next;
    }
    let mut result = WorkbookSession::open(bytes.into())?;
    result.base = WorkbookBase::Rebased;
    Ok(result)
}

fn read_value(
    book: &WorkbookSession,
    sheet: usize,
    row: u32,
    col: u32,
) -> Result<StoredValue, Error> {
    match book
        .model
        .lookup(&book.changes, (book.sheet_at(sheet), row, col))
    {
        Scalar::Blank => Ok(StoredValue::Blank),
        Scalar::Number(value) => Ok(StoredValue::Number(value)),
        Scalar::Boolean(value) => Ok(StoredValue::Boolean(value)),
        Scalar::Text(value) => Ok(StoredValue::Text(value)),
        _ => Err(Error::Edit(
            "A cut or linked cell has no usable cached value.",
        )),
    }
}

fn as_cell_value(value: &StoredValue) -> CellValue<'_> {
    match value {
        StoredValue::Blank => CellValue::Blank,
        StoredValue::Number(value) => CellValue::Number(*value),
        StoredValue::Boolean(value) => CellValue::Boolean(*value),
        StoredValue::Text(value) => CellValue::Text(value),
        StoredValue::Formula(value) => CellValue::Formula(value),
    }
}
