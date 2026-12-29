//! A sparse workbook index shared by the editor, automation and history snapshots.
use super::{
    CellKind, CellValue, GridCell, LazyPackage, MAX_EDIT_BYTES, MAX_EDITS, PACKAGE_LIMITS, Parts,
    StoredValue, Workbook,
    formula::{Address, Program, ReadMode, Scalar},
    grid, load_sheet,
};
use crate::Error;
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellEdit<'a> {
    pub sheet: usize,
    pub row: u32,
    pub column: u32,
    pub value: CellValue<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellState {
    Blank,
    Literal,
    Calculated,
    Cached,
    Stale,
    Unavailable,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Source {
    value: Option<GridCell>,
    formula: Option<String>,
    read_only: bool,
    error: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellInfo {
    pub value: Option<GridCell>,
    pub formula: Option<String>,
    pub state: CellState,
    pub saved: Option<GridCell>,
}

#[derive(Debug)]
struct Model {
    bytes: Arc<[u8]>,
    names: Vec<String>,
    parts: Parts,
    rules: Vec<Option<grid::TargetRules>>,
    source: BTreeMap<Address, Source>,
    programs: BTreeMap<Address, Program>,
    dependents: BTreeMap<Address, Vec<Address>>,
    initial: BTreeMap<Address, Scalar>,
    dynamic: Vec<Address>,
    hidden_rows: HashSet<(usize, u32)>,
}

#[derive(Debug, Clone, Default)]
struct Changes {
    edits: BTreeMap<Address, StoredValue>,
    results: BTreeMap<Address, Scalar>,
    text_bytes: usize,
    result_bytes: usize,
}

/// Cloning takes a snapshot. Edits copy only staged changes and recalculated
/// results when an earlier snapshot is still in use.
#[derive(Debug, Clone)]
pub struct WorkbookSession {
    model: Arc<Model>,
    changes: Arc<Changes>,
    recalculated: usize,
}

impl WorkbookSession {
    pub fn open(bytes: Arc<[u8]>) -> Result<Self, Error> {
        let workbook = Workbook::open(&bytes)?;
        let parts = Parts::open(&workbook)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut strings = None;
        let mut model = Model {
            bytes: bytes.clone(),
            names: workbook.names,
            parts,
            rules: Vec::new(),
            source: BTreeMap::new(),
            programs: BTreeMap::new(),
            dependents: BTreeMap::new(),
            initial: BTreeMap::new(),
            dynamic: Vec::new(),
            hidden_rows: HashSet::new(),
        };
        let mut budget = 2_000_000;
        let mut remaining = 256usize << 20;
        for (sheet, part) in model.parts.sheets.iter().enumerate() {
            let Some(part) = part else {
                model.rules.push(None);
                continue;
            };
            let tree = load_sheet(&mut package, part)?;
            model.rules.push(Some(grid::TargetRules::read(&tree)?));
            let mut shared = BTreeMap::new();
            grid::visit_region(&tree, 0..1_048_576, 0..16_384, |r, c, cell, hidden| {
                if hidden {
                    model.hidden_rows.insert((sheet, r));
                }
                let key = (sheet, r, c);
                let kind = match cell.attr("t") {
                    Some("b") => CellKind::Boolean,
                    None | Some("n") => CellKind::Number,
                    _ => CellKind::Text,
                };
                let value = model
                    .parts
                    .read_value(cell, &mut package, &mut strings)?
                    .filter(|s| kind != CellKind::Number || !s.is_empty())
                    .map(|text| GridCell { text, kind });
                let read_only = grid::check_cell(cell).is_err();
                if !read_only && value.is_none() {
                    return Ok(());
                }
                let formula = cell.child("x:f").map(|f| {
                    let source = cell.child_text("x:f").unwrap_or_default().into_owned();
                    if f.attr("t") == Some("shared")
                        && let Some(id) = f.attr("si").and_then(|s| s.parse::<u32>().ok())
                    {
                        if !source.is_empty() && source.len() <= 8192 {
                            if let Some((first, last)) =
                                f.attr("ref").and_then(|v| v.split_once(':'))
                                && let (Ok(start), Ok(end)) =
                                    (grid::cell_ref(first), grid::cell_ref(last))
                                && start == (r, c)
                            {
                                shared.insert(id, (start, end, source.clone()));
                            }
                        } else if source.is_empty()
                            && let Some(&((sr, sc), (er, ec), ref master)) = shared.get(&id)
                            && (sr..=er).contains(&r)
                            && (sc..=ec).contains(&c)
                        {
                            return super::formula::shared::translate(
                                master,
                                i64::from(r - sr),
                                i64::from(c - sc),
                            )
                            .unwrap_or_default();
                        }
                    }
                    source
                });
                remaining = remaining
                    .checked_sub(
                        160 + value.as_ref().map_or(0, |v| v.text.len())
                            + formula.as_ref().map_or(0, String::len),
                    )
                    .ok_or(Error::TooLarge)?;
                if let Some(text) = &formula
                    && matches!(
                        cell.child("x:f").and_then(|f| f.attr("t")),
                        None | Some("normal" | "shared")
                    )
                    && let Some(program) = Program::compile(text, sheet, &model.names, &mut budget)
                {
                    for &dep in &program.dependencies {
                        model.dependents.entry(dep).or_default().push(key);
                    }
                    if program.dynamic {
                        model.dynamic.push(key);
                    }
                    model.programs.insert(key, program);
                }
                model.source.insert(
                    key,
                    Source {
                        value,
                        formula,
                        read_only,
                        error: cell.attr("t") == Some("e"),
                    },
                );
                Ok(())
            })?;
        }
        let mut initial = Changes::default();
        model.calculate(&mut initial, model.programs.keys().copied().collect());
        model.initial = initial.results;
        Ok(Self {
            model: Arc::new(model),
            changes: Arc::default(),
            recalculated: 0,
        })
    }
    pub fn sheet_names(&self) -> &[String] {
        &self.model.names
    }
    pub fn extension(&self) -> &'static str {
        self.model.parts.extension
    }
    pub fn has_cell_grid(&self, sheet: usize) -> bool {
        self.model.rules.get(sheet).is_some_and(Option::is_some)
    }
    fn rules(&self, sheet: usize) -> Result<&grid::TargetRules, Error> {
        self.model
            .rules
            .get(sheet)
            .ok_or(Error::SheetIndex(sheet))?
            .as_ref()
            .ok_or(Error::UnsupportedEdit)
    }
    pub fn set_cell(
        &mut self,
        sheet: usize,
        row: u32,
        column: u32,
        value: CellValue<'_>,
    ) -> Result<(), Error> {
        self.apply(&[CellEdit {
            sheet,
            row,
            column,
            value,
        }])
    }
    /// Validate the complete command before publishing any changes. Duplicate
    /// destinations are rejected so success cannot depend on input ordering.
    pub fn apply(&mut self, edits: &[CellEdit<'_>]) -> Result<(), Error> {
        if edits.len() > MAX_EDITS {
            return Err(Error::Edit("Too many workbook changes are staged."));
        }
        let mut count = self.changes.edits.len();
        let mut bytes = self.changes.text_bytes;
        let mut pending = BTreeMap::new();
        for edit in edits {
            let key = (edit.sheet, edit.row, edit.column);
            self.rules(edit.sheet)?
                .check(grid::coordinate(edit.row, edit.column)?)?;
            if self
                .model
                .source
                .get(&key)
                .is_some_and(|cell| cell.read_only)
            {
                return Err(Error::Edit(
                    "Formula results and cells with value metadata are read-only.",
                ));
            }
            if pending.contains_key(&key) {
                return Err(Error::Edit("Duplicate cell in a workbook command."));
            }
            if let Some(old) = self.changes.edits.get(&key) {
                bytes -= old.text_bytes();
            } else {
                count += 1;
            }
            let value = StoredValue::new(edit.value)?;
            bytes += value.text_bytes();
            if bytes > MAX_EDIT_BYTES * 2 || count > MAX_EDITS {
                return Err(Error::Edit("Too many workbook changes are staged."));
            }
            pending.insert(key, value);
        }
        if bytes > MAX_EDIT_BYTES {
            return Err(Error::Edit("Too many workbook changes are staged."));
        }
        let mut dirty = HashSet::new();
        let mut queue: VecDeque<_> = pending.keys().copied().collect();
        if !pending.is_empty() {
            dirty.extend(self.model.dynamic.iter().copied());
            queue.extend(self.model.dynamic.iter().copied());
        }
        while let Some(key) = queue.pop_front() {
            for &next in self.model.dependents.get(&key).into_iter().flatten() {
                if dirty.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        let changes = Arc::make_mut(&mut self.changes);
        changes.edits.extend(pending);
        changes.text_bytes = bytes;
        self.recalculated = self.model.calculate(changes, dirty);
        Ok(())
    }
    /// Conservative size estimate for an undo entry, excluding the shared source.
    pub fn snapshot_weight(&self) -> usize {
        self.changes.text_bytes
            + self.changes.result_bytes
            + self.changes.edits.len() * 144
            + self.changes.results.len() * 112
    }

    /// Iterate formula positions in sheet, row and column order.
    pub fn formula_positions(&self) -> impl Iterator<Item = (usize, u32, u32)> + '_ {
        self.model
            .source
            .iter()
            .filter_map(|(&key, cell)| cell.formula.is_some().then_some(key))
    }

    pub fn recalculated_cells(&self) -> usize {
        self.recalculated
    }
    pub fn draft_cells(&self) -> impl Iterator<Item = CellEdit<'_>> {
        self.changes
            .edits
            .iter()
            .map(|(&(sheet, row, column), v)| CellEdit {
                sheet,
                row,
                column,
                value: match v {
                    StoredValue::Boolean(b) => CellValue::Boolean(*b),
                    StoredValue::Number(n) => CellValue::Number(*n),
                    StoredValue::Text(t) => CellValue::Text(t),
                    StoredValue::Blank => CellValue::Blank,
                },
            })
    }
    pub fn cell(&self, sheet: usize, row: u32, column: u32) -> Result<CellInfo, Error> {
        self.rules(sheet)?;
        grid::coordinate(row, column)?;
        let key = (sheet, row, column);
        let original = self.model.source.get(&key);
        let saved = original.and_then(|o| o.value.clone());
        let formula = original.and_then(|o| o.formula.clone());
        let (value, state) = if let Some(v) = self.changes.edits.get(&key) {
            let kind = match v {
                StoredValue::Number(_) => CellKind::Number,
                StoredValue::Boolean(_) => CellKind::Boolean,
                _ => CellKind::Text,
            };
            let value = v.as_text().map(|text| GridCell { text, kind });
            let state = if value.is_some() {
                CellState::Literal
            } else {
                CellState::Blank
            };
            (value, state)
        } else if formula.is_some() {
            match self
                .changes
                .results
                .get(&key)
                .or_else(|| self.model.initial.get(&key))
            {
                Some(Scalar::Number(n)) => (
                    Some(GridCell {
                        text: n.to_string(),
                        kind: CellKind::Number,
                    }),
                    CellState::Calculated,
                ),
                Some(Scalar::Boolean(b)) => (
                    Some(GridCell {
                        text: if *b { "TRUE" } else { "FALSE" }.to_owned(),
                        kind: CellKind::Boolean,
                    }),
                    CellState::Calculated,
                ),
                Some(Scalar::Text(text)) => (
                    Some(GridCell {
                        text: text.clone(),
                        kind: CellKind::Text,
                    }),
                    CellState::Calculated,
                ),
                Some(Scalar::Error(e)) => (
                    Some(GridCell {
                        text: (*e).to_owned(),
                        kind: CellKind::Text,
                    }),
                    CellState::Error,
                ),
                _ if saved.is_none() => (None, CellState::Unavailable),
                _ if !self.changes.edits.is_empty() => (None, CellState::Stale),
                _ => (saved.clone(), CellState::Cached),
            }
        } else {
            let state = if original.is_some_and(|o| o.error) {
                CellState::Error
            } else if saved.is_some() {
                CellState::Literal
            } else {
                CellState::Blank
            };
            (saved.clone(), state)
        };
        Ok(CellInfo {
            value,
            state,
            formula,
            saved,
        })
    }
    /// Source row numbers and last occupied columns, both zero-based.
    pub fn row_extents(&self, sheet: usize) -> Result<BTreeMap<u32, u32>, Error> {
        self.rules(sheet)?;
        let mut rows = BTreeMap::new();
        let range = (sheet, 0, 0)..(sheet + 1, 0, 0);
        for (&(s, r, c), cell) in self.model.source.range(range.clone()) {
            if !self.changes.edits.contains_key(&(s, r, c))
                && (cell.value.is_some() || cell.formula.is_some())
            {
                rows.insert(r, c);
            }
        }
        for (&(_, r, c), value) in self.changes.edits.range(range) {
            if !matches!(value, StoredValue::Blank) {
                let last = rows.entry(r).or_default();
                *last = (*last).max(c);
            }
        }
        Ok(rows)
    }
    pub fn read_grid(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
        rows: u32,
        columns: u32,
    ) -> Result<Vec<Vec<Option<GridCell>>>, Error> {
        self.rules(sheet)?;
        grid::coordinate(row, column)?;
        if rows > 64 || columns > 64 {
            return Err(Error::Edit("The requested cell grid is too large."));
        }
        let mut remaining = MAX_EDIT_BYTES;
        (row..row + rows)
            .map(|r| {
                (column..column + columns)
                    .map(|c| {
                        if grid::coordinate(r, c).is_err() {
                            return Ok(None);
                        }
                        let info = self.cell(sheet, r, c)?;
                        let value = match info.state {
                            CellState::Unavailable | CellState::Stale => Some(GridCell {
                                text: "#RECALC!".to_owned(),
                                kind: CellKind::Text,
                            }),
                            _ => info.value,
                        };
                        remaining = remaining
                            .checked_sub(value.as_ref().map_or(0, |v| v.text.len()))
                            .ok_or(Error::Edit("The requested cell grid has too much text."))?;
                        Ok(value)
                    })
                    .collect()
            })
            .collect()
    }
    pub fn save_bytes(&self) -> Result<Vec<u8>, Error> {
        if self.changes.edits.is_empty() {
            return Ok(self.model.bytes.to_vec());
        }
        let mut edits: BTreeMap<usize, super::CellEdits> = BTreeMap::new();
        for (&(sheet, r, c), v) in &self.changes.edits {
            edits.entry(sheet).or_default().insert((r, c), v.clone());
        }
        self.model.parts.save(&self.model.bytes, &edits, |key| {
            self.changes
                .results
                .get(&key)
                .or_else(|| self.model.initial.get(&key))
                .cloned()
        })
    }
}

impl Model {
    // Track actual reads, including dynamic references, without recursing down
    // long chains. A formula waits for all unfinished inputs it used. Cycles
    // stay pending and never fall back to an old result.
    fn calculate(&self, changes: &mut Changes, mut dirty: HashSet<Address>) -> usize {
        let mut ready = VecDeque::from_iter(dirty.iter().copied());
        ready.make_contiguous().sort_unstable();
        let mut waiting: BTreeMap<Address, Vec<Address>> = BTreeMap::new();
        let mut counts = BTreeMap::new();
        let mut calculated = 0;
        let mut reads = 8_000_000usize;
        for key in &dirty {
            if let Some(old) = changes.results.remove(key) {
                changes.result_bytes -= old.text_len();
            }
        }
        while let Some(key) = ready.pop_front() {
            if reads == 0 {
                break;
            }
            let mut blocked = HashSet::new();
            let mut result = self.programs[&key].evaluate(
                key,
                &self.names,
                self.parts.date_1904,
                |dep, mode| {
                    if mode != ReadMode::Normal
                        && (self.programs.get(&dep).is_some_and(|p| p.subtotal)
                            || (mode == ReadMode::VisibleSubtotal
                                && self.hidden_rows.contains(&(dep.0, dep.1))))
                    {
                        return Scalar::Blank;
                    }
                    reads = reads.saturating_sub(1);
                    if dirty.contains(&dep) {
                        blocked.insert(dep);
                        Scalar::Unknown
                    } else {
                        self.lookup(changes, dep)
                    }
                },
            );
            if !blocked.is_empty() {
                counts.insert(key, blocked.len());
                for dep in blocked {
                    waiting.entry(dep).or_default().push(key);
                }
                continue;
            }
            if changes.result_bytes + result.text_len() > 64 << 20 {
                result = Scalar::Unknown;
            }
            changes.result_bytes += result.text_len();
            calculated += usize::from(result != Scalar::Unknown);
            changes.results.insert(key, result);
            dirty.remove(&key);
            for child in waiting.remove(&key).unwrap_or_default() {
                if let Some(n) = counts.get_mut(&child) {
                    *n -= 1;
                    if *n == 0 {
                        ready.push_back(child);
                    }
                }
            }
        }
        for key in dirty {
            changes.results.insert(key, Scalar::Unknown);
        }
        calculated
    }
    fn lookup(&self, changes: &Changes, key: Address) -> Scalar {
        if let Some(v) = changes.edits.get(&key) {
            return match v {
                StoredValue::Boolean(b) => Scalar::Boolean(*b),
                StoredValue::Number(n) => Scalar::Number(*n),
                StoredValue::Text(text) => Scalar::Text(text.clone()),
                StoredValue::Blank => Scalar::Blank,
            };
        }
        let Some(cell) = self.source.get(&key) else {
            return Scalar::Blank;
        };
        if cell.formula.is_some() {
            return changes
                .results
                .get(&key)
                .or_else(|| self.initial.get(&key))
                .cloned()
                .unwrap_or(Scalar::Unknown);
        }
        if cell.error {
            return cell
                .value
                .as_ref()
                .map_or(Scalar::Unknown, |v| Scalar::error(&v.text));
        }
        let Some(value) = &cell.value else {
            return Scalar::Blank;
        };
        match value.kind {
            CellKind::Number => value
                .text
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map_or(Scalar::Unknown, Scalar::Number),
            CellKind::Boolean => Scalar::Boolean(value.text == "TRUE"),
            CellKind::Text => Scalar::Text(value.text.clone()),
        }
    }
}
