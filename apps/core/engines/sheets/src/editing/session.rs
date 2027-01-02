//! A sparse workbook index shared by the editor, automation and history snapshots.
use super::{
    CellKind, CellValue, GridCell, LazyPackage, MAX_EDIT_BYTES, MAX_EDITS, PACKAGE_LIMITS, Parts,
    StoredValue, Workbook,
    comments::{self, CellComment, People},
    formula::{Address, Program, ReadMode, Scalar, gridcraft},
    formula_metadata, formula_pivots::PivotReports, grid, load_sheet, options, spill_xml::{self, ArrayRange},
    style::{
        CUSTOM_NUMBER_FORMAT_START, CellMerge, CellStyle, FormattedCell, HorizontalAlign,
        SheetLayout, StyleSheet, format_cell_value, format_code, parse_sheet_layout,
    },
};
use crate::Error;
use gridcraft_engine::{
    core::{CellRef, RangeRef, Value},
    model::{Cell, Formula, Workbook as CalculationBook},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque, hash_map::Entry},
    num::NonZeroUsize,
    sync::Arc,
};

mod autofill;
mod auto_filter;
mod goal_seek;
mod charts;
mod background;
mod calculation_options;
mod calculation_scope;
pub use calculation_options::{CalculationMode, CalculationOptions};
mod column_format;
mod clipboard_html;
mod clipboard_table;
pub(super) mod clipboard_metadata;
mod dimensions;
mod drawings;
mod formula_trace;
pub use dimensions::{DimensionChange, WorksheetAxis};
pub use formula_trace::FormulaTraceDirection;
pub(super) mod freeze_panes;
mod hyperlinks;
mod legacy_array;
mod linked_workbooks;
mod outline;
mod recorded_macros;
mod scenarios;
pub use scenarios::WorksheetScenario;
mod page_setup;
mod pictures;
mod shapes;
mod equations;
mod sparklines;
mod print_content;
mod pivot_insert;
mod pivot_chart;
mod custom_views;
pub use custom_views::CustomWorksheetView;
pub use pivot_chart::PivotChartSource;
mod print_titles;
mod workbook_settings;
mod sheet_controls;
pub use sheet_controls::MacroSource;
mod shortcut_structure;
mod structure;
mod tab_color;
mod tables;
mod text_queries;
mod validation;
pub use autofill::{AutofillMode, AutofillValue};
pub use auto_filter::{AutoFilterColumn, AutoFilterRule, FilterComparison, FilterCondition, FilterDateGroup, FilterPeriod};
pub use charts::{ChartData, ChartKind, ChartSeries, WorksheetChart};
pub use clipboard_metadata::ClipboardComment;
pub use clipboard_table::ClipboardTable;
pub use drawings::{DrawingMarker, DrawingObject};
pub use drawings::DrawingMarker as ChartMarker;
pub use hyperlinks::{CellHyperlink, HyperlinkDestination};
pub use linked_workbooks::ExternalWorkbookLink;
pub use outline::OutlineChange;
pub use recorded_macros::MAX_RECORDED_MACRO_BYTES;
pub use page_setup::{PageMargins, PageOrientation, PageScale, PageSetup};
pub use background::WorksheetBackground;
pub use pictures::{MAX_WORKSHEET_PICTURE_BYTES, PictureFormat, PictureLink, WorksheetPicture};
pub use shapes::{ShapePreset, WorksheetShape};
pub use equations::{EquationFace, EquationItem, EquationPathCommand, WorksheetEquation};
pub use sparklines::{SparklineKind, WorksheetSparkline};
pub use print_content::{HeaderFooterPage, ManualPageBreaks, PageBreakChange, PrintHeaderFooter};
pub use print_titles::PrintTitles;
pub use structure::SheetVisibility;
pub use tables::SheetTable;
pub use text_queries::TextQuerySource;
pub use validation::ValidationRule;
pub use workbook_settings::WorksheetNameLabels;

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

/// The shape and alignment of cells created by a merge command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MergeMode {
    /// Merge the rectangle and center its upper-left cell.
    Center,
    /// Merge each row of the rectangle separately, keeping the existing alignment.
    Across,
    /// Merge the rectangle, keeping the existing alignment.
    Cells,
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

impl CellInfo {
    fn display_value(self) -> Option<GridCell> {
        match self.state {
            CellState::Unavailable | CellState::Stale => Some(GridCell {
                text: "#RECALC!".to_owned(),
                kind: CellKind::Text,
            }),
            _ => self.value,
        }
    }

    fn display_number_format(&self) -> bool {
        !matches!(
            self.state,
            CellState::Error | CellState::Unavailable | CellState::Stale
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedRange {
    pub name: String,
    pub scope: Option<usize>,
    pub first_cell: (usize, u32, u32),
    pub last_cell: (usize, u32, u32),
}

#[derive(Debug)]
struct Model {
    bytes: Arc<[u8]>,
    names: Vec<String>,
    parts: Parts,
    rules: Vec<Option<grid::TargetRules>>,
    styles: StyleSheet,
    layouts: Vec<Option<SheetLayout>>,
    hyperlinks: Vec<hyperlinks::SheetHyperlinks>,
    tables: Vec<Vec<SheetTable>>,
    charts: Vec<Vec<WorksheetChart>>,
    pictures: Vec<Vec<WorksheetPicture>>,
    backgrounds: Vec<Option<WorksheetBackground>>,
    shapes: Vec<Vec<WorksheetShape>>,
    equations: Vec<Vec<WorksheetEquation>>,
    sparklines: Vec<Vec<WorksheetSparkline>>,
    filters: Vec<Vec<auto_filter::FilterRange>>,
    pivot_reports: PivotReports,
    people: Option<People>,
    cell_styles: BTreeMap<Address, u32>,
    column_styles: BTreeMap<(usize, u32), u32>,
    source: BTreeMap<Address, Source>,
    programs: BTreeMap<Address, Program>,
    dependents: BTreeMap<Address, Vec<Address>>,
    initial: BTreeMap<Address, Scalar>,
    dynamic: Vec<Address>,
    untracked: Vec<Address>,
    validations: Vec<Vec<validation::ValidationRegion>>,
    icon_formats: Vec<Vec<auto_filter::IconFormatting>>,
    arrays: BTreeMap<Address, ArrayRange>,
    array_owners: BTreeMap<Address, Address>,
    editable_arrays: HashSet<Address>,
    replaceable_legacy: HashSet<Address>,
}

#[derive(Debug, Clone, Default)]
struct Changes {
    edits: BTreeMap<Address, StoredValue>,
    styles: BTreeMap<Address, CellStyle>,
    column_styles: BTreeMap<(usize, u32), CellStyle>,
    clipboard_columns: BTreeMap<usize, BTreeMap<u32, u32>>,
    layouts: BTreeMap<usize, Arc<SheetLayout>>,
    comments: BTreeMap<Address, Arc<CellComment>>,
    removed_comments: HashSet<Address>,
    comment_parts: comments::PartEdits,
    tables: BTreeMap<(usize, usize), tables::TableEdit>,
    filters: auto_filter::FilterEdits,
    validation_edits: validation::ValidationEdits,
    tab_colors: BTreeMap<usize, Option<u32>>,
    visibility: BTreeMap<usize, SheetVisibility>,
    programs: BTreeMap<Address, Arc<Program>>,
    dependents: BTreeMap<Address, Vec<Address>>,
    results: BTreeMap<Address, Scalar>,
    spill_ranges: BTreeMap<Address, RangeRef>,
    spill_values: BTreeMap<Address, (Address, Scalar)>,
    legacy_arrays: BTreeMap<Address, ArrayRange>,
    spill_bytes: usize,
    all_names: Vec<String>,
    text_bytes: usize,
    result_bytes: usize,
    refresh_calculation: bool,
}

/// Cloning takes a snapshot. Edits copy only staged changes and recalculated
/// results when an earlier snapshot is still in use.
#[derive(Debug, Clone)]
pub struct WorkbookSession {
    model: Arc<Model>,
    changes: Arc<Changes>,
    order: Option<Arc<SheetOrder>>,
    base: WorkbookBase,
    recalculated: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkbookBase {
    Opened,
    Rebased,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PackageOutput {
    Workbook,
    RecoveryBase,
}

#[derive(Debug)]
pub(super) struct SheetOrder {
    // Cell addresses and formula dependencies keep their original indexes.
    pub(super) by_position: Vec<usize>,
    pub(super) by_sheet: Vec<usize>,
    names: Vec<String>,
    named_ranges: Vec<NamedRange>,
}

impl WorkbookSession {
    pub fn open(bytes: Arc<[u8]>) -> Result<Self, Error> {
        let workbook = Workbook::open(&bytes)?;
        let parts = Parts::open(&workbook)?;
        let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let styles = StyleSheet::load(
            &mut package,
            parts.styles.as_deref(),
            parts.theme.as_deref(),
            &options(),
        );
        let mut strings = None;
        let initial_names = workbook.names.clone();
        let people = People::load(&mut package, &parts.main);
        let dynamic_ids = spill_xml::dynamic_metadata(&mut package, &parts.main)?;
        let pivot_reports = PivotReports::read(&bytes, parts.has_pivot_caches, &initial_names);
        let mut model = Model {
            bytes: bytes.clone(),
            names: workbook.names,
            parts,
            rules: Vec::new(),
            styles,
            layouts: Vec::new(),
            hyperlinks: Vec::new(),
            tables: Vec::new(),
            charts: Vec::new(),
            pictures: Vec::new(),
            backgrounds: Vec::new(),
            shapes: Vec::new(),
            equations: Vec::new(),
            sparklines: Vec::new(),
            filters: Vec::new(),
            pivot_reports,
            people,
            cell_styles: BTreeMap::new(),
            column_styles: BTreeMap::new(),
            source: BTreeMap::new(),
            programs: BTreeMap::new(),
            dependents: BTreeMap::new(),
            initial: BTreeMap::new(),
            dynamic: Vec::new(),
            untracked: Vec::new(),
            validations: Vec::new(),
            icon_formats: Vec::new(),
            arrays: BTreeMap::new(),
            array_owners: BTreeMap::new(),
            editable_arrays: HashSet::new(),
            replaceable_legacy: HashSet::new(),
        };
        let mut budget = 2_000_000;
        let mut remaining = 256usize << 20;
        let mut picture_package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
        let mut picture_budget = pictures::PictureBudget::default();
        for (sheet, part) in model.parts.sheets.iter().enumerate() {
            let Some(part) = part else {
                model.rules.push(None);
                model.layouts.push(None);
                model.hyperlinks.push(hyperlinks::SheetHyperlinks::default());
                model.tables.push(Vec::new());
                model.charts.push(Vec::new());
                model.pictures.push(Vec::new());
                model.backgrounds.push(None);
                model.shapes.push(Vec::new());
                model.equations.push(Vec::new());
                model.sparklines.push(Vec::new());
                model.filters.push(Vec::new());
                model.validations.push(Vec::new());
                model.icon_formats.push(Vec::new());
                continue;
            };
            let tree = load_sheet(&mut package, part)?;
            model.charts.push(charts::read_worksheet_charts(&tree, &mut package, part, &model.names[sheet]));
            model.pictures.push(pictures::read_worksheet_pictures(&tree, &mut picture_package, part, &model.names[sheet], &mut picture_budget));
            model.backgrounds.push(background::read_background(&tree, &mut picture_package, part, &mut picture_budget));
            model.shapes.push(shapes::read_worksheet_shapes(&tree, &mut picture_package, part));
            model.equations.push(equations::read_worksheet_equations(&tree, &mut picture_package, part));
            model.sparklines.push(sparklines::read_sparklines(&tree));
            model.validations.push(validation::read_validations(&tree));
            model.icon_formats.push(auto_filter::read_icons(&tree));
            model.hyperlinks.push(hyperlinks::SheetHyperlinks::read(&tree, &mut package, part));
            let tables = tables::read(&tree, &mut package, part);
            let colors = &model.styles.differential_colors;
            let filters = auto_filter::read_filter(&tree, None, colors).into_iter().chain(tables.iter().filter_map(|table| {
                let (_, canonical) = super::trees(&mut package, &table.part).ok()?;
                auto_filter::read_filter(&canonical, Some(table.part.clone()), colors)
            })).collect();
            model.tables.push(tables);
            model.filters.push(filters);
            model.column_styles.extend(
                grid::column_style_ids(&tree).map(|(column, id)| ((sheet, column), id)),
            );
            let rules = grid::TargetRules::read(&tree)?;
            let comments = comments::load(&mut package, part, model.people.as_ref());
            let layout = parse_sheet_layout(&tree, &model.styles, rules.merges(), comments);
            model.rules.push(Some(rules));
            model.layouts.push(Some(layout));
            let mut shared = BTreeMap::new();
            grid::visit_region(&tree, 0..1_048_576, 0..16_384, |r, c, cell, _| {
                let key = (sheet, r, c);
                if let Some(style_id) = cell.attr("s").and_then(|s| s.parse::<u32>().ok()) {
                    model.cell_styles.insert(key, style_id);
                }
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
                let array = spill_xml::array_range(cell, r, c, &dynamic_ids);
                if let Some(array) = array {
                    let range = RangeRef::new(CellRef::new(r, c), CellRef::new(array.last_row, array.last_col));
                    if range.count() <= super::formula::MAX_CELLS as u64
                        && model.array_owners.len() as u64 + range.count() <= 500_000
                    {
                        model.arrays.insert(key, array);
                        model.array_owners.extend(range.iter().skip(1).map(|at| ((sheet, at.row, at.col), key)));
                        if array.dynamic && !cell.has_attr("vm") {
                            model.editable_arrays.insert(key);
                        }
                        if !array.dynamic && !cell.has_attr("vm") && !cell.has_attr("cm") {
                            model.replaceable_legacy.insert(key);
                        }
                    }
                }
                let read_only = grid::check_cell(cell).is_err() && !model.editable_arrays.contains(&key);
                let formula = cell.child("x:f").map(|f| {
                    let source = super::formula_file::from_file(&cell.child_text("x:f").unwrap_or_default());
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
                if !read_only && value.is_none() && formula.is_none() {
                    return Ok(());
                }
                remaining = remaining
                    .checked_sub(
                        160 + value.as_ref().map_or(0, |v| v.text.len())
                            + formula.as_ref().map_or(0, String::len),
                    )
                    .ok_or(Error::TooLarge)?;
                if let Some(text) = &formula
                    && let Some(program) = if model.arrays.contains_key(&key) {
                        Program::compile_array(text, sheet, &model.parts.formula_names, &mut budget)
                    } else if matches!(cell.child("x:f").and_then(|f| f.attr("t")), None | Some("normal" | "shared")) {
                        Program::compile_with_metadata(text, sheet, &model.names, &model.parts.named_ranges, &model.parts.formula_names, &mut budget)
                    } else { None }
                {
                    for &dep in &program.dependencies {
                        model.dependents.entry(dep).or_default().push(key);
                    }
                    if program.dynamic {
                        model.dynamic.push(key);
                    }
                    model.programs.insert(key, program);
                } else if formula.is_some() {
                    model.untracked.push(key);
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
        let mut initial = Changes {
            all_names: initial_names.clone(),
            ..Changes::default()
        };
        for (&(sheet, row, col), array) in &model.arrays {
            let range = RangeRef::new(CellRef::new(row, col), CellRef::new(array.last_row, array.last_col));
            initial.spill_ranges.insert((sheet, row, col), range);
        }
        for (&key, &owner) in &model.array_owners {
            let value = model.source.get(&key).map_or(Scalar::Blank, source_scalar);
            initial.spill_bytes += value.text_len();
            initial.spill_values.insert(key, (owner, value));
        }
        if model.parts.calculation_options.mode != CalculationMode::Manual {
            model.calculate(
                &mut initial,
                model
                    .programs
                    .keys()
                    .map(|&key| (key, FormulaPhase::Ready))
                    .collect(),
                None,
            );
        }
        model.initial = initial.results;
        Ok(Self {
            model: Arc::new(model),
            changes: Arc::new(Changes {
                all_names: initial_names,
                spill_ranges: initial.spill_ranges,
                spill_values: initial.spill_values,
                spill_bytes: initial.spill_bytes,
                ..Changes::default()
            }),
            order: None,
            base: WorkbookBase::Opened,
            recalculated: 0,
        })
    }
    pub fn sheet_names(&self) -> &[String] {
        self.order
            .as_ref()
            .map_or(&self.changes.all_names, |order| &order.names)
    }

    fn sheet_at(&self, position: usize) -> usize {
        self.order
            .as_ref()
            .and_then(|order| order.by_position.get(position).copied())
            .unwrap_or(position)
    }

    fn position_of(&self, sheet: usize) -> usize {
        self.order
            .as_ref()
            .map_or(sheet, |order| order.by_sheet[sheet])
    }

    fn set_sheet_order(&mut self, by_position: Vec<usize>) {
        if by_position.iter().copied().eq(0..by_position.len()) {
            self.order = None;
            return;
        }
        let mut by_sheet = vec![0; by_position.len()];
        for (position, &sheet) in by_position.iter().enumerate() {
            by_sheet[sheet] = position;
        }
        let names = by_position
            .iter()
            .map(|&sheet| self.changes.all_names[sheet].clone())
            .collect();
        let mut named_ranges = self.model.parts.named_ranges.clone();
        for range in &mut named_ranges {
            range.scope = range
                .scope
                .map(|sheet| by_sheet.get(sheet).copied().unwrap_or(sheet));
            range.first_cell.0 = by_sheet[range.first_cell.0];
            range.last_cell.0 = by_sheet[range.last_cell.0];
        }
        self.order = Some(Arc::new(SheetOrder {
            by_position,
            by_sheet,
            names,
            named_ranges,
        }));
    }

    pub fn can_move_sheets(&self) -> bool {
        !self.model.parts.structure_locked && self.sheet_names().len() > 1
    }

    pub fn can_edit_sheet_structure(&self) -> bool {
        !self.model.parts.structure_locked
    }

    /// Whether two sessions share the workbook, staged changes, and calculation caches.
    pub fn shares_content_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.model, &other.model)
            && Arc::ptr_eq(&self.changes, &other.changes)
            && match (&self.order, &other.order) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }

    pub fn same_sheet_order(&self, other: &Self) -> bool {
        self.sheet_names().len() == other.sheet_names().len()
            && match (&self.order, &other.order) {
                (Some(left), Some(right)) => left.by_position == right.by_position,
                (None, None) => true,
                _ => false,
            }
    }

    pub fn rename_sheet(&mut self, position: usize, name: &str) -> Result<bool, Error> {
        let sheet = self.sheet_at(position);
        let names = &self.changes.all_names;
        let old = names.get(sheet).ok_or(Error::SheetIndex(position))?;
        if old == name {
            return Ok(false);
        }
        if !self.can_edit_sheet_structure() {
            return Err(Error::Edit("The workbook structure is protected."));
        }
        super::sheet_names::validate(name, names.iter().enumerate()
            .filter_map(|(index, existing)| (index != sheet).then_some(existing)))?;
        let rename = [(old.as_str(), name)];
        let mut text_bytes = self.changes.text_bytes;
        let mut formulas = Vec::new();
        for (&key, value) in &self.changes.edits {
            if let StoredValue::Formula(source) = value
                && let Some(rewritten) = super::sheet_names::rewrite_reference(source, &rename)
            {
                if rewritten.len() > 8192 {
                    return Err(Error::Edit("A formula would exceed 8,192 bytes after renaming."));
                }
                text_bytes = text_bytes - source.len() + rewritten.len();
                formulas.push((key, StoredValue::Formula(rewritten)));
            }
        }
        if text_bytes > MAX_EDIT_BYTES {
            return Err(Error::Edit("Too many workbook changes are staged."));
        }
        let changes = Arc::make_mut(&mut self.changes);
        changes.all_names[sheet] = name.to_owned();
        changes.edits.extend(formulas);
        changes.text_bytes = text_bytes;
        if let Some(order) = &self.order {
            self.set_sheet_order(order.by_position.clone());
        }
        self.recalculate_if_automatic();
        Ok(true)
    }

    fn renamed_sheets(&self) -> Vec<(&str, &str)> {
        self.model.names.iter().zip(&self.changes.all_names)
            .filter_map(|(old, new)| (old != new).then_some((old.as_str(), new.as_str())))
            .collect()
    }

    /// Move a sheet to its final zero-based tab position.
    pub fn move_sheet(&mut self, from: usize, to: usize) -> Result<bool, Error> {
        let count = self.sheet_names().len();
        for position in [from, to] {
            if position >= count {
                return Err(Error::SheetIndex(position));
            }
        }
        if from == to {
            return Ok(false);
        }
        if !self.can_move_sheets() {
            return Err(Error::Edit("The workbook structure is protected."));
        }
        let mut order: Vec<_> = (0..count).map(|position| self.sheet_at(position)).collect();
        let sheet = order.remove(from);
        order.insert(to, sheet);
        self.set_sheet_order(order);
        self.recalculate_if_automatic();
        Ok(true)
    }
    pub fn extension(&self) -> &'static str {
        self.model.parts.extension
    }
    pub fn has_cell_grid(&self, sheet: usize) -> bool {
        let sheet = self.sheet_at(sheet);
        if sheet < self.model.rules.len() {
            self.model.rules[sheet].is_some()
        } else {
            sheet < self.changes.all_names.len()
        }
    }
    /// Add a new blank worksheet with the next available `SheetN` name.
    pub fn add_sheet(&mut self) -> Result<usize, Error> {
        let mut n = self.changes.all_names.len() + 1;
        let name = loop {
            let candidate = format!("Sheet{n}");
            if !self
                .changes
                .all_names
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&candidate))
            {
                break candidate;
            }
            n += 1;
        };
        let changes = Arc::make_mut(&mut self.changes);
        let index = changes.all_names.len();
        changes.all_names.push(name);
        if let Some(order) = &self.order {
            let mut by_position = order.by_position.clone();
            by_position.push(index);
            self.set_sheet_order(by_position);
        }
        Ok(index)
    }
    /// Return the visual layout metadata (column widths, row heights, merges, gridlines, comments) for a worksheet.
    pub fn sheet_layout(&self, sheet: usize) -> Option<&SheetLayout> {
        self.layout_for_sheet(self.sheet_at(sheet))
    }

    fn layout_for_sheet(&self, sheet: usize) -> Option<&SheetLayout> {
        self.changes.layouts.get(&sheet).map(Arc::as_ref)
            .or_else(|| self.model.layouts.get(sheet)?.as_ref())
    }
    /// Return the workbook's default cell style (index 0 in `cellXfs`), if present.
    pub fn default_style(&self) -> Option<&CellStyle> {
        self.model.styles.default_style()
    }

    /// Workbook theme colors in SpreadsheetML order, starting with light and dark.
    pub fn theme_colors(&self) -> &[u32; 12] {
        &self.model.styles.theme
    }
    /// Return the explicit cell style for a cell, or `None` if it uses the workbook default style.
    pub fn cell_style(&self, sheet: usize, row: u32, column: u32) -> Option<&CellStyle> {
        let sheet = self.sheet_at(sheet);
        if let Some(style) = self.changes.styles.get(&(sheet, row, column)) {
            return Some(style);
        }
        let id = self.model.cell_styles.get(&(sheet, row, column)).copied()?;
        self.model.styles.get(id)
    }
    /// Return the explicit cell style, column style, or workbook default, in that order.
    pub fn resolved_cell_style(&self, sheet: usize, row: u32, column: u32) -> Option<&CellStyle> {
        self.cell_style(sheet, row, column)
            .or_else(|| self.inherited_cell_style(sheet, column))
    }

    /// Style a cell uses when it has no explicit formatting.
    pub fn inherited_cell_style(&self, sheet: usize, column: u32) -> Option<&CellStyle> {
        self.column_style(self.sheet_at(sheet), column)
            .or_else(|| self.default_style())
    }

    /// Positions with an explicit worksheet cell style, including styled blank cells.
    pub fn styled_cell_positions(&self, sheet: usize) -> impl Iterator<Item = (u32, u32)> + '_ {
        let sheet = self.sheet_at(sheet);
        let range = (sheet, 0, 0)..=(sheet, u32::MAX, u32::MAX);
        self.model
            .cell_styles
            .range(range.clone())
            .map(|(&(_, row, column), _)| (row, column))
            .chain(
                self.changes
                    .styles
                    .range(range)
                    .map(|(&(_, row, column), _)| (row, column)),
            )
    }
    /// Return the comment text attached to a cell, if any.
    pub fn cell_comment(&self, sheet: usize, row: u32, column: u32) -> Option<&str> {
        self.cell_comment_thread(sheet, row, column)
            .map(|comment| comment.root.text.as_str())
    }

    /// Return the author, body, and replies attached to a cell.
    pub fn cell_comment_thread(&self, sheet: usize, row: u32, column: u32) -> Option<&CellComment> {
        let sheet = self.sheet_at(sheet);
        if self.changes.removed_comments.contains(&(sheet, row, column)) { return None; }
        self.changes.comments.get(&(sheet, row, column)).map(Arc::as_ref)
            .or_else(|| self.layout_for_sheet(sheet)?.comments.get(&(row, column)))
    }

    pub fn can_reply_to_comment(&self, sheet: usize, row: u32, column: u32) -> bool {
        !self.sheet_protected(sheet) && self.cell_comment_thread(sheet, row, column).is_some_and(|comment| {
            if comment.is_thread() {
                !comment.is_resolved() && (self.model.people.is_some()
                    || self.changes.comment_parts.has_new_people(&self.model.parts.main))
            } else {
                comment.can_edit()
            }
        })
    }

    /// Stage a new body for an existing cell note or comment.
    pub fn edit_cell_comment(
        &mut self, sheet: usize, row: u32, column: u32, text: &str,
    ) -> Result<bool, Error> {
        self.change_comment(sheet, row, column, text, false)
    }

    /// Stage a reply, converting a legacy note to a thread when needed.
    pub fn reply_to_cell_comment(
        &mut self, sheet: usize, row: u32, column: u32, text: &str,
    ) -> Result<bool, Error> {
        self.change_comment(sheet, row, column, text, true)
    }

    /// Attach a new Excel note to an uncommented cell.
    pub fn create_cell_note(&mut self, sheet: usize, row: u32, column: u32, text: &str) -> Result<bool, Error> {
        self.create_comment(sheet, row, column, text, false)
    }

    /// Start an Excel threaded comment on an uncommented cell.
    pub fn create_threaded_comment(&mut self, sheet: usize, row: u32, column: u32, text: &str) -> Result<bool, Error> {
        self.create_comment(sheet, row, column, text, true)
    }

    fn create_comment(&mut self, sheet: usize, row: u32, column: u32, text: &str, threaded: bool) -> Result<bool, Error> {
        let index = self.sheet_at(sheet);
        self.check_layout_target(index, row, column)?;
        let text = note_body(text)?;
        if self.cell_comment_thread(sheet, row, column).is_some() {
            return Err(Error::Edit("This cell already has a note or comment."));
        }
        let Some(worksheet) = self.model.parts.sheets.get(index).and_then(Option::as_deref) else {
            let mut next = Self::open(self.save_bytes()?.into())?;
            next.base = WorkbookBase::Rebased;
            let added = next.create_comment(sheet, row, column, text, threaded)?;
            *self = next;
            return Ok(added);
        };
        let (note, parts) = if threaded {
            comments::create_thread((row, column), text, &self.model.parts.main, worksheet, &self.model.bytes, &self.changes.comment_parts)?
        } else {
            comments::create_note((row, column), text, worksheet, &self.model.bytes, &self.changes.comment_parts)?
        };
        let changes = Arc::make_mut(&mut self.changes);
        changes.removed_comments.remove(&(index, row, column));
        changes.comments.insert((index, row, column), Arc::new(note));
        changes.comment_parts.extend(parts);
        Ok(true)
    }

    fn change_comment(
        &mut self, sheet: usize, row: u32, column: u32, text: &str, reply: bool,
    ) -> Result<bool, Error> {
        if self.sheet_protected(sheet) {
            return Err(Error::Edit("The worksheet is protected."));
        }
        let text = note_body(text)?;
        let mut comment = self.cell_comment_thread(sheet, row, column).cloned()
            .ok_or(Error::Edit("This cell has no comment."))?;
        let bytes = &self.model.bytes;
        let edits = &self.changes.comment_parts;
        let sheet_index = self.sheet_at(sheet);
        let parts = if reply {
            if !self.can_reply_to_comment(sheet, row, column) {
                return Err(Error::Edit("This comment does not accept replies."));
            }
            let sheet_part = self.model.parts.sheets.get(sheet_index).and_then(Option::as_deref)
                .ok_or(Error::Edit("The worksheet is missing."))?;
            comments::reply(&mut comment, (row, column), text, &self.model.parts.main, sheet_part, bytes, edits)?
        } else {
            if comment.root.text == text {
                return Ok(false);
            }
            let sheet_part = self.model.parts.sheets.get(sheet_index).and_then(Option::as_deref)
                .ok_or(Error::Edit("The worksheet is missing."))?;
            comments::edit(&mut comment, (row, column), text, sheet_part, bytes, edits)?
        };
        let changes = Arc::make_mut(&mut self.changes);
        changes.comments.insert((sheet_index, row, column), Arc::new(comment));
        changes.comment_parts.extend(parts);
        Ok(true)
    }
    /// Format a cell's displayed value according to its Excel number/date format.
    pub fn formatted_cell(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
    ) -> Result<Option<FormattedCell>, Error> {
        let info = self.cell(sheet, row, column)?;
        let style = if info.display_number_format() {
            self.resolved_cell_style(sheet, row, column)
        } else {
            None
        };
        let Some(cell) = info.display_value() else {
            return Ok(None);
        };
        Ok(Some(format_cell_value(
            &cell.text,
            cell.kind,
            style,
            self.model.parts.date_1904,
        )))
    }

    /// Display the active value with a draft format, including calculated formula results.
    pub fn preview_number_format(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
        code: &str,
    ) -> Option<FormattedCell> {
        let info = self.cell(sheet, row, column).ok()?;
        let code = if info.display_number_format() {
            code
        } else {
            "General"
        };
        let cell = info.display_value()?;
        Some(format_code(&cell.text, cell.kind, code, self.model.parts.date_1904))
    }

    /// Format a numeric example with the same engine and date system as this workbook.
    pub fn preview_number_value(&self, value: f64, code: &str) -> FormattedCell {
        format_code(
            &value.to_string(),
            CellKind::Number,
            code,
            self.model.parts.date_1904,
        )
    }

    /// List workbook custom codes by stored ID followed by newly staged codes.
    pub fn custom_number_formats(&self) -> Vec<String> {
        let saved = self
            .model
            .styles
            .number_formats
            .values()
            .map(String::as_str);
        let staged = self
            .changes
            .styles
            .values()
            .chain(self.changes.column_styles.values())
            .filter(|style| style.num_fmt_id >= CUSTOM_NUMBER_FORMAT_START)
            .filter_map(|style| style.num_fmt.as_deref());
        let mut seen = HashSet::new();
        saved
            .chain(staged)
            .filter(|code| seen.insert(*code))
            .map(str::to_owned)
            .collect()
    }
    fn check_sheet(&self, sheet: usize) -> Result<Option<&grid::TargetRules>, Error> {
        if sheet < self.model.rules.len() {
            Ok(Some(
                self.model.rules[sheet]
                    .as_ref()
                    .ok_or(Error::UnsupportedEdit)?,
            ))
        } else if sheet < self.changes.all_names.len() {
            Ok(None)
        } else {
            Err(Error::SheetIndex(sheet))
        }
    }
    fn check_edit_target(&self, (sheet, row, column): Address) -> Result<(), Error> {
        self.check_layout_target(sheet, row, column)?;
        self.check_value_metadata((sheet, row, column))
    }

    fn check_value_metadata(&self, address: Address) -> Result<(), Error> {
        if self.changes.spill_values.contains_key(&address)
            || self.model.array_owners.get(&address).is_some_and(|key| !self.model.arrays[key].dynamic)
            || self.staged_legacy_owner(address).is_some()
        {
            return Err(Error::Edit("Edit the formula at the start of the spill range."));
        }
        if self
            .model
            .source
            .get(&address)
            .is_some_and(|cell| cell.read_only)
        {
            return Err(Error::Edit(
                "Shared or array formulas and cells with value metadata are read-only.",
            ));
        }
        Ok(())
    }

    /// Whether the cell is an available worksheet edit target.
    pub fn can_edit_cell(&self, sheet: usize, row: u32, column: u32) -> bool {
        self.check_edit_target((self.sheet_at(sheet), row, column))
            .is_ok()
    }

    pub fn can_format_cell(&self, sheet: usize, row: u32, column: u32) -> bool {
        self.check_layout_target(self.sheet_at(sheet), row, column)
            .is_ok()
    }

    fn check_layout_target(&self, sheet: usize, row: u32, column: u32) -> Result<(), Error> {
        grid::coordinate(row, column)?;
        if let Some(rules) = self.check_sheet(sheet)? {
            rules.check_protection()?;
        }
        if self.is_merge_follower_on_sheet(sheet, row, column) {
            return Err(Error::Edit("Use the first cell in the merged range."));
        }
        Ok(())
    }

    pub fn is_merged_follower(&self, sheet: usize, row: u32, column: u32) -> bool {
        self.is_merge_follower_on_sheet(self.sheet_at(sheet), row, column)
    }

    fn is_merge_follower_on_sheet(&self, sheet: usize, row: u32, column: u32) -> bool {
        self.layout_for_sheet(sheet).is_some_and(|layout| {
            layout.merge_at(row, column).or_else(|| {
                layout.merges.iter().copied().find(|merge| {
                    merge.area() > CellMerge::MAX_INDEXED_CELLS && merge.contains(row, column)
                })
            }).is_some_and(|merge| (row, column) != (merge.first_row, merge.first_col))
        })
    }

    /// Check whether a merge can preserve every value and comment in the selection.
    pub fn validate_merge(
        &self,
        sheet: usize,
        merge: CellMerge,
        mode: MergeMode,
    ) -> Result<(), Error> {
        let sheet = self.sheet_at(sheet);
        let first = grid::coordinate(merge.first_row, merge.first_col)?;
        let last = grid::coordinate(merge.last_row, merge.last_col)?;
        if first == last || first.0 > last.0 || first.1 > last.1 {
            return Err(Error::Edit("Select two or more cells to merge."));
        }
        if mode == MergeMode::Across && first.1 == last.1 {
            return Err(Error::Edit("Select at least two columns to merge across."));
        }
        if merge.area() > CellMerge::MAX_INDEXED_CELLS {
            return Err(Error::Edit("Choose a merge range with at most 4,096 cells."));
        }
        if let Some(rules) = self.check_sheet(sheet)? {
            rules.check_protection()?;
        }
        let layout = self.layout_for_sheet(sheet);
        if layout.is_some_and(|layout| layout.merges.iter().any(|existing| existing.overlaps(merge))) {
            return Err(Error::Edit("Unmerge overlapping cells first."));
        }
        for row in first.0..=last.0 {
            for column in first.1..=last.1 {
                let address = (sheet, row, column);
                self.check_value_metadata(address)?;
                let is_anchor = column == first.1 && (row == first.0 || mode == MergeMode::Across);
                if !is_anchor {
                    let has_contents = self.changes.edits.get(&address).map_or_else(
                        || self.model.source.get(&address).is_some_and(|source| {
                            source.value.is_some() || source.formula.is_some() || source.error
                        }),
                        |edit| !matches!(edit, StoredValue::Blank),
                    );
                    if has_contents || layout.is_some_and(|layout| layout.comment_at(row, column).is_some()) {
                        return Err(Error::MergeBlocked(grid::reference((row, column))));
                    }
                }
            }
        }
        Ok(())
    }

    /// Check the current selection before offering to merge and center it.
    pub fn validate_merge_and_center(&self, sheet: usize, merge: CellMerge) -> Result<(), Error> {
        self.validate_merge(sheet, merge, MergeMode::Center)
    }

    /// Merge an inclusive rectangle and center its upper-left cell in one edit.
    pub fn merge_and_center(&mut self, sheet: usize, merge: CellMerge) -> Result<(), Error> {
        self.merge_cells(sheet, merge, MergeMode::Center)
    }

    /// Merge an inclusive rectangle, or merge each of its rows independently.
    pub fn merge_cells(
        &mut self,
        sheet: usize,
        merge: CellMerge,
        mode: MergeMode,
    ) -> Result<(), Error> {
        self.validate_merge(sheet, merge, mode)?;
        if mode == MergeMode::Center {
            let first = (merge.first_row, merge.first_col);
            self.format_cells(sheet, first, first, |style| {
                style.alignment.horizontal = HorizontalAlign::Center;
            })?;
        }
        let mut layout = self.sheet_layout(sheet).cloned().unwrap_or_default();
        if mode == MergeMode::Across {
            for row in merge.first_row..=merge.last_row {
                layout.add_merge(CellMerge {
                    first_row: row,
                    last_row: row,
                    ..merge
                });
            }
        } else {
            layout.add_merge(merge);
        }
        self.stage_layout(self.sheet_at(sheet), layout);
        Ok(())
    }

    pub fn unmerge_cells(&mut self, sheet: usize, merge: CellMerge) -> Result<(), Error> {
        self.unmerge_matching(sheet, |existing| existing == merge)
    }

    /// Check whether the selection intersects an existing merge on an editable sheet.
    pub fn validate_unmerge_selection(
        &self,
        sheet: usize,
        selection: CellMerge,
    ) -> Result<(), Error> {
        Self::check_unmerge_range(selection)?;
        self.unmerge_layout(sheet, |merge| merge.overlaps(selection))?;
        Ok(())
    }

    /// Unmerge all merged cells that intersect the selection, preserving their alignment.
    pub fn unmerge_selection(&mut self, sheet: usize, selection: CellMerge) -> Result<(), Error> {
        Self::check_unmerge_range(selection)?;
        self.unmerge_matching(sheet, |merge| merge.overlaps(selection))
    }

    fn check_unmerge_range(selection: CellMerge) -> Result<(), Error> {
        let first = grid::coordinate(selection.first_row, selection.first_col)?;
        let last = grid::coordinate(selection.last_row, selection.last_col)?;
        if first.0 > last.0 || first.1 > last.1 {
            return Err(Error::Edit("Select a merged cell to unmerge."));
        }
        Ok(())
    }

    fn unmerge_layout(
        &self,
        sheet: usize,
        matches: impl Fn(CellMerge) -> bool,
    ) -> Result<&SheetLayout, Error> {
        let sheet = self.sheet_at(sheet);
        if let Some(rules) = self.check_sheet(sheet)? {
            rules.check_protection()?;
        }
        self.layout_for_sheet(sheet)
            .filter(|layout| layout.merges.iter().copied().any(matches))
            .ok_or(Error::Edit("Select a merged cell to unmerge."))
    }

    fn unmerge_matching(
        &mut self,
        sheet: usize,
        matches: impl Fn(CellMerge) -> bool,
    ) -> Result<(), Error> {
        let mut layout = self.unmerge_layout(sheet, &matches)?.clone();
        layout.remove_merges(matches);
        self.stage_layout(self.sheet_at(sheet), layout);
        Ok(())
    }

    fn stage_layout(&mut self, sheet: usize, layout: SheetLayout) {
        let original = self.model.layouts.get(sheet).and_then(Option::as_ref);
        let layouts = &mut Arc::make_mut(&mut self.changes).layouts;
        if layout.merges == original.map_or(&[][..], |base| &base.merges) {
            layouts.remove(&sheet);
        } else {
            layouts.insert(sheet, Arc::new(layout));
        }
    }

    fn format_targets(
        &self,
        sheet: usize,
        first: (u32, u32),
        last: (u32, u32),
    ) -> Result<impl Iterator<Item = (u32, u32)> + '_, Error> {
        grid::coordinate(first.0, first.1)?;
        grid::coordinate(last.0, last.1)?;
        if first.0 > last.0 || first.1 > last.1 {
            return Err(Error::Edit("Invalid formatting range."));
        }
        let count = u64::from(last.0 - first.0 + 1) * u64::from(last.1 - first.1 + 1);
        if count > MAX_EDITS as u64 {
            return Err(Error::Edit("Choose a formatting range with at most 16,384 cells."));
        }
        let sheet = self.sheet_at(sheet);
        let layout = self.layout_for_sheet(sheet);
        let mut large_merges = Vec::new();
        if first == last {
            self.check_layout_target(sheet, first.0, first.1)?;
        } else {
            if let Some(rules) = self.check_sheet(sheet)? {
                rules.check_protection()?;
            }
            let selection = CellMerge {
                first_row: first.0,
                first_col: first.1,
                last_row: last.0,
                last_col: last.1,
            };
            for merge in layout
                .into_iter()
                .flat_map(|layout| &layout.merges)
                .filter(|merge| selection.overlaps(**merge))
            {
                if !selection.contains(merge.first_row, merge.first_col)
                    || !selection.contains(merge.last_row, merge.last_col)
                {
                    return Err(Error::Edit("Select the entire merged range before formatting."));
                }
                if merge.area() > CellMerge::MAX_INDEXED_CELLS {
                    large_merges.push(*merge);
                }
            }
        }

        Ok((first.0..=last.0)
            .flat_map(move |row| (first.1..=last.1).map(move |column| (row, column)))
            .filter(move |&(row, column)| {
                layout
                    .and_then(|layout| layout.merge_at(row, column))
                    .or_else(|| large_merges.iter().copied().find(|merge| merge.contains(row, column)))
                    .is_none_or(|merge| (row, column) == (merge.first_row, merge.first_col))
            }))
    }

    /// Resolve styles for the same cells targeted by an inclusive rectangle format edit.
    /// A fully selected merge contributes its anchor's style once.
    pub fn range_cell_styles(
        &self,
        sheet: usize,
        first: (u32, u32),
        last: (u32, u32),
    ) -> Result<Box<dyn Iterator<Item = Option<&CellStyle>> + '_>, Error> {
        if column_format::is_column_range(first, last) {
            return self.column_range_styles(sheet, first.1, last.1);
        }
        Ok(Box::new(self
            .format_targets(sheet, first, last)?
            .map(move |(row, column)| self.resolved_cell_style(sheet, row, column))))
    }

    /// Format an inclusive rectangle in one edit, treating a fully selected merge as one cell.
    pub fn format_cells(
        &mut self,
        sheet: usize,
        first: (u32, u32),
        last: (u32, u32),
        update: impl Fn(&mut CellStyle),
    ) -> Result<bool, Error> {
        if column_format::is_column_range(first, last) {
            return self.format_columns(sheet, first.1, last.1, false, |_, style| update(style));
        }
        self.format_cells_with_bounds(sheet, first, last, |_, style| update(style))
    }

    /// Format a rectangle in one edit, passing each cell's footprint, including merged cells.
    pub fn format_cells_with_bounds(
        &mut self,
        sheet: usize,
        first: (u32, u32),
        last: (u32, u32),
        update: impl Fn(CellMerge, &mut CellStyle),
    ) -> Result<bool, Error> {
        let targets = self.format_targets(sheet, first, last)?;
        let sheet = self.sheet_at(sheet);
        let layout = self.layout_for_sheet(sheet);
        let large_merges: Vec<_> = layout
            .into_iter()
            .flat_map(|layout| &layout.merges)
            .filter(|merge| merge.area() > CellMerge::MAX_INDEXED_CELLS)
            .collect();
        let mut styles = self.changes.styles.clone();
        let mut changed = false;
        for (row, column) in targets {
            let cell = layout
                .and_then(|layout| layout.merge_at(row, column))
                .or_else(|| {
                    large_merges.iter().find_map(|merge| {
                        ((row, column) == (merge.first_row, merge.first_col)).then_some(**merge)
                    })
                })
                .unwrap_or(CellMerge {
                    first_row: row,
                    first_col: column,
                    last_row: row,
                    last_col: column,
                });
            changed |= self.stage_cell_style(&mut styles, (sheet, row, column), |style| {
                update(cell, style)
            })?;
        }
        self.publish_cell_styles(styles, changed)
    }

    /// Replace the styles at the given destinations in one validated batch.
    pub fn set_cell_styles(
        &mut self,
        sheet: usize,
        replacements: Vec<(u32, u32, CellStyle)>,
    ) -> Result<(), Error> {
        if replacements.len() > MAX_EDITS {
            return Err(Error::Edit(
                "Choose a formatting range with at most 16,384 cells.",
            ));
        }
        let sheet = self.sheet_at(sheet);
        let mut styles = self.changes.styles.clone();
        let mut changed = false;
        for (row, column, style) in replacements {
            self.check_layout_target(sheet, row, column)?;
            changed |=
                self.stage_cell_style(&mut styles, (sheet, row, column), |next| *next = style)?;
        }
        self.publish_cell_styles(styles, changed)?;
        Ok(())
    }

    fn stage_cell_style(
        &self,
        styles: &mut BTreeMap<Address, CellStyle>,
        key: Address,
        update: impl FnOnce(&mut CellStyle),
    ) -> Result<bool, Error> {
        let inherited = self.column_style(key.0, key.2);
        self.stage_style_with_column_default(styles, key, inherited, update)
    }

    fn stage_style_with_column_default(
        &self,
        styles: &mut BTreeMap<Address, CellStyle>,
        key: Address,
        next_column_style: Option<&CellStyle>,
        update: impl FnOnce(&mut CellStyle),
    ) -> Result<bool, Error> {
        let default = CellStyle::default();
        let original_id = self.model.cell_styles.get(&key).copied();
        let original = self.model.styles.get(self.original_style_id(key)).unwrap_or(&default);
        let current = styles.get(&key)
            .or_else(|| original_id.and_then(|id| self.model.styles.get(id)))
            .or_else(|| self.column_style(key.0, key.2))
            .or_else(|| self.default_style())
            .unwrap_or(&default);
        let next = Self::updated_style(original, current, update)?;
        let fallback = if original_id.is_some() {
            original
        } else {
            next_column_style.or_else(|| self.default_style()).unwrap_or(&default)
        };
        let changed = next != *current;
        if next == *fallback {
            styles.remove(&key);
        } else {
            styles.insert(key, next);
        }
        Ok(changed)
    }

    fn updated_style(
        original: &CellStyle,
        current: &CellStyle,
        update: impl FnOnce(&mut CellStyle),
    ) -> Result<CellStyle, Error> {
        let mut next = current.clone();
        update(&mut next);
        if next.number_format_code() == original.number_format_code()
            && (original.num_fmt.is_some() || original.num_fmt_id == 0)
        {
            next.num_fmt_id = original.num_fmt_id;
            next.num_fmt.clone_from(&original.num_fmt);
        }
        super::style_writer::validate(original, &next)?;
        Ok(next)
    }

    fn publish_cell_styles(
        &mut self,
        styles: BTreeMap<Address, CellStyle>,
        changed: bool,
    ) -> Result<bool, Error> {
        if styles.len() > MAX_EDITS {
            return Err(Error::Edit("Too many cell styles are staged."));
        }
        if changed {
            Arc::make_mut(&mut self.changes).styles = styles;
        }
        Ok(changed)
    }

    pub fn has_layout_edits(&self) -> bool {
        self.base == WorkbookBase::Rebased
            || !self.changes.visibility.is_empty()
            || !self.changes.styles.is_empty()
            || !self.changes.column_styles.is_empty()
            || !self.changes.clipboard_columns.is_empty()
            || !self.changes.validation_edits.is_empty()
            || !self.changes.layouts.is_empty()
            || !self.changes.comment_parts.is_empty()
            || !self.changes.tables.is_empty()
            || !self.changes.legacy_arrays.is_empty()
            || !self.changes.tab_colors.is_empty()
            || self.changes.all_names != self.model.names
            || self.order.is_some()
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
    /// Commit a cell edit from an authoring workflow, allowing a literal or blank
    /// to replace an ordinary formula.
    pub fn edit_cell(
        &mut self,
        sheet: usize,
        row: u32,
        column: u32,
        value: CellValue<'_>,
    ) -> Result<(), Error> {
        self.edit_cells(&[CellEdit {
            sheet,
            row,
            column,
            value,
        }])
    }
    /// Commit a batch of authoring edits atomically.
    pub fn edit_cells(&mut self, edits: &[CellEdit<'_>]) -> Result<(), Error> {
        self.commit(edits, true)
    }
    /// Validate the complete command before publishing any changes. Duplicate
    /// destinations are rejected so success cannot depend on input ordering.
    pub fn apply(&mut self, edits: &[CellEdit<'_>]) -> Result<(), Error> {
        self.commit(edits, false)
    }

    fn commit(&mut self, edits: &[CellEdit<'_>], replace_formulas: bool) -> Result<(), Error> {
        self.commit_values(edits, replace_formulas, None)
    }

    fn commit_values(&mut self, edits: &[CellEdit<'_>], replace_formulas: bool, legacy: Option<(Address, ArrayRange)>) -> Result<(), Error> {
        if edits.len() > MAX_EDITS {
            return Err(Error::Edit("Too many workbook changes are staged."));
        }
        let mut count = self.changes.edits.len();
        let mut bytes = self.changes.text_bytes;
        let mut pending = BTreeMap::new();
        let mut programs = BTreeMap::new();
        let mut budget = 2_000_000;
        for edit in edits {
            let key = (self.sheet_at(edit.sheet), edit.row, edit.column);
            if legacy.is_none() {
                self.check_edit_target(key)?;
            }
            if !replace_formulas
                && !matches!(edit.value, CellValue::Formula(_))
                && self
                    .model
                    .source
                    .get(&key)
                    .is_some_and(|cell| cell.formula.is_some())
            {
                return Err(Error::Edit(
                    "Use a formula edit to replace an existing formula.",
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
            if let StoredValue::Formula(source) = &value {
                let legacy_anchor = legacy.is_some_and(|(anchor, _)| anchor == key);
                let program = if legacy_anchor {
                    Program::compile_array(source, key.0, &self.model.parts.formula_names, &mut budget)
                } else { Program::compile_with_metadata(
                    source,
                    key.0,
                    &self.changes.all_names,
                    &self.model.parts.named_ranges,
                    &self.model.parts.formula_names,
                    &mut budget,
                ) };
                if let Some(program) = program {
                    programs.insert(key, Arc::new(program));
                } else if legacy_anchor || !tables::valid_structured_formula(source) {
                    return Err(Error::Edit(
                        "This formula is incomplete or uses unsupported syntax.",
                    ));
                }
            }
            bytes += value.text_bytes();
            if bytes > MAX_EDIT_BYTES * 2 || count > MAX_EDITS {
                return Err(Error::Edit("Too many workbook changes are staged."));
            }
            pending.insert(key, value);
        }
        if bytes > MAX_EDIT_BYTES {
            return Err(Error::Edit("Too many workbook changes are staged."));
        }
        let changed = pending.keys().copied().collect::<Vec<_>>();
        for (&key, program) in &self.changes.programs {
            if !pending.contains_key(&key) {
                budget = budget
                    .checked_sub(program.dependencies.len())
                    .ok_or(Error::Edit("Too many formula references are staged."))?;
            }
        }
        let graph_changed = !programs.is_empty()
            || changed
                .iter()
                .any(|key| self.changes.programs.contains_key(key));
        let changes = Arc::make_mut(&mut self.changes);
        if let Some((anchor, range)) = legacy {
            changes.legacy_arrays.insert(anchor, range);
        }
        for key in &changed {
            if let Some(old) = changes.results.remove(key) {
                changes.result_bytes -= old.text_len();
            }
        }
        if graph_changed {
            for key in &changed {
                changes.programs.remove(key);
            }
            changes.programs.extend(programs);
            changes.dependents.clear();
            for (&key, program) in &changes.programs {
                for &dependency in &program.dependencies {
                    changes.dependents.entry(dependency).or_default().push(key);
                }
            }
        }
        // Preserve valid table formulas that need Excel's calculation engine.
        // Any cache from the value being replaced no longer belongs to this formula.
        for (&key, value) in &pending {
            if matches!(value, StoredValue::Formula(_))
                && (self.model.parts.calculation_options.mode == CalculationMode::Manual
                    || !changes.programs.contains_key(&key))
            {
                changes.results.insert(key, Scalar::Unknown);
            }
        }
        changes.edits.extend(pending);
        changes.text_bytes = bytes;
        self.recalculated = self.model.recalculate_with_order(changes, changed, self.order.as_deref());
        Ok(())
    }
    /// Conservative size estimate for an undo entry, excluding the shared source.
    pub fn snapshot_weight(&self) -> usize {
        let order_bytes = self.order.as_ref().map_or(0, |order| {
            let sheets = order
                .names
                .iter()
                .map(|name| size_of::<String>() + name.len() + 2 * size_of::<usize>())
                .sum::<usize>();
            let ranges = order
                .named_ranges
                .iter()
                .map(|range| size_of::<NamedRange>() + range.name.len())
                .sum::<usize>();
            sheets + ranges
        });
        order_bytes
            + match self.base {
                WorkbookBase::Opened => 0,
                WorkbookBase::Rebased => self.model.bytes.len(),
            }
            + self.changes.text_bytes
            + self.changes.result_bytes
            + self.changes.spill_bytes
            + self.changes.spill_values.len() * 128
            + self.changes.edits.len() * 144
            + self.changes.styles.len() * 480
            + self.changes.column_styles.len() * 480
            + self.changes.layouts.values().flat_map(|layout| &layout.merges)
                .map(|merge| merge.area().min(CellMerge::MAX_INDEXED_CELLS) as usize * 48)
                .sum::<usize>()
            + self.changes.results.len() * 112
            + self.changes.comment_parts.snapshot_weight()
            + self.changes.tables.values().map(|edit| edit.bytes.len()).sum::<usize>()
            + self
                .changes
                .programs
                .values()
                .map(|p| p.dependencies.len() * 48)
                .sum::<usize>()
    }

    /// Iterate formula positions in sheet, row and column order.
    pub fn formula_positions(&self) -> impl Iterator<Item = (usize, u32, u32)> + '_ {
        (0..self.sheet_names().len()).flat_map(|position| {
            self.formula_positions_on_sheet(self.sheet_at(position))
                .map(move |(_, row, column)| (position, row, column))
        })
    }

    /// Formulas that must follow a rectangle moved within its worksheet.
    pub fn moved_formula_references(
        &self,
        sheet: usize,
        from: CellMerge,
        to: (u32, u32),
    ) -> impl Iterator<Item = (usize, u32, u32, String)> + '_ {
        use gridcraft_engine::{
            core::{CellRef, RangeRef},
            formula::{
                adjust::{Edit, adjust_if_changed},
                parse, print,
            },
        };
        let block = RangeRef::new(
            CellRef::new(from.first_row, from.first_col),
            CellRef::new(from.last_row, from.last_col),
        );
        let movement = Edit::Move { from: block, to_row: to.0, to_col: to.1 };
        self.formula_positions().filter_map(move |(host, row, column)| {
            let syntax = self.cell(host, row, column).ok()?.formula?;
            let parsed = parse(syntax.strip_prefix('=').unwrap_or(&syntax)).ok()?;
            let changed = adjust_if_changed(
                &parsed, self.sheet_names().get(host)?, self.sheet_names().get(sheet)?, &movement,
            )?;
            Some((host, row, column, print(&changed)))
        })
    }

    /// Rewrite references after a drag inserts a block, optionally cutting it first.
    pub fn inserted_formula_references(
        &self,
        sheet: usize,
        cut: Option<CellMerge>,
        destination: CellMerge,
        down: bool,
    ) -> impl Iterator<Item = (usize, u32, u32, String)> + '_ {
        use gridcraft_engine::{
            core::{CellRef, RangeRef},
            formula::{Expr, adjust::{Axis, Edit, adjust_if_changed}, parse, print},
        };
        let range = |merge: CellMerge| RangeRef::new(
            CellRef::new(merge.first_row, merge.first_col),
            CellRef::new(merge.last_row, merge.last_col),
        );
        let axis = if down { Axis::Rows } else { Axis::Cols };
        let insert = Edit::InsertCells { axis, range: range(destination) };
        let cut = cut.map(|source| {
            let from = range(source);
            let delete = Edit::DeleteCells { axis, range: from };
            let movement = Edit::Move { from, to_row: destination.first_row, to_col: destination.first_col };
            (from, delete, movement)
        });
        self.formula_positions().filter_map(move |(host, row, column)| {
            let syntax = self.cell(host, row, column).ok()?.formula?;
            let parsed = parse(syntax.strip_prefix('=').unwrap_or(&syntax)).ok()?;
            let host_name = self.sheet_names().get(host)?;
            let target = self.sheet_names().get(sheet)?;
            let changed = parsed.clone().map(&mut |node| {
                let Expr::Ref(reference) = &node else { return node };
                if let Some((from, delete, movement)) = &cut {
                    // A reference entirely in the cut follows the carried cells.
                    if from.contains_range(&reference.range()) {
                        return adjust_if_changed(&node, host_name, target, movement).unwrap_or(node);
                    }
                    let node = adjust_if_changed(&node, host_name, target, delete).unwrap_or(node);
                    adjust_if_changed(&node, host_name, target, &insert).unwrap_or(node)
                } else {
                    adjust_if_changed(&node, host_name, target, &insert).unwrap_or(node)
                }
            });
            (parsed != changed).then(|| (host, row, column, print(&changed)))
        })
    }

    fn formula_positions_on_sheet(&self, sheet: usize) -> impl Iterator<Item = Address> + '_ {
        let range = (sheet, 0, 0)..(sheet + 1, 0, 0);
        let mut original = self
            .model
            .source
            .range(range.clone())
            .filter_map(|(&key, cell)| {
                (cell.formula.is_some() && !self.changes.edits.contains_key(&key)).then_some(key)
            })
            .peekable();
        let mut changed = self
            .changes
            .edits
            .range(range)
            .filter_map(|(&key, value)| matches!(value, StoredValue::Formula(_)).then_some(key))
            .peekable();
        std::iter::from_fn(move || {
            if changed
                .peek()
                .is_some_and(|next| original.peek().is_none_or(|key| next < key))
            {
                changed.next()
            } else {
                original.next()
            }
        })
    }

    /// Visible, directly addressable workbook names and their first cell.
    pub fn named_ranges(&self) -> &[NamedRange] {
        self.order
            .as_ref()
            .map_or(&self.model.parts.named_ranges, |order| &order.named_ranges)
    }

    /// Search populated cells and staged edits without walking empty grid space.
    pub fn find_cells(&self, query: &str, limit: usize) -> Vec<((usize, u32, u32), String)> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        self.model
            .source
            .keys()
            .chain(
                self.changes
                    .edits
                    .keys()
                    .filter(|key| !self.model.source.contains_key(*key)),
            )
            .filter_map(|&(sheet, row, column)| {
                let info = self.cell_on_sheet(sheet, row, column).ok()?;
                [info.value.map(|value| value.text), info.formula]
                    .into_iter()
                    .flatten()
                    .find(|text| text.to_lowercase().contains(&query))
                    .map(|text| ((self.position_of(sheet), row, column), text))
            })
            .take(limit)
            .collect()
    }

    pub fn recalculated_cells(&self) -> usize {
        self.recalculated
    }

    /// Refresh every indexed formula using the current workbook and clock.
    pub fn recalculate_all(&mut self) -> usize {
        let changes = Arc::make_mut(&mut self.changes);
        let dirty = self.model.programs.keys().filter(|key| !changes.edits.contains_key(key))
            .chain(changes.programs.keys())
            .map(|&key| (key, FormulaPhase::Ready))
            .collect();
        self.recalculated = self.model.calculate(changes, dirty, self.order.as_deref());
        changes.refresh_calculation |= self.recalculated > 0;
        self.recalculated
    }

    /// Return the local date and time as separate Excel serial values.
    pub fn current_date_time(&self) -> (f64, f64) {
        let serial = current_serial() - if self.model.parts.date_1904 { 1462. } else { 0. };
        (serial.floor(), serial.rem_euclid(1.))
    }
    pub fn draft_cells(&self) -> impl Iterator<Item = CellEdit<'_>> {
        self.changes
            .edits
            .iter()
            .filter(|(key, _)| self.staged_legacy_owner(**key).is_none())
            .map(|(&(sheet, row, column), v)| CellEdit {
                sheet: self.position_of(sheet),
                row,
                column,
                value: match v {
                    StoredValue::Boolean(b) => CellValue::Boolean(*b),
                    StoredValue::Number(n) => CellValue::Number(*n),
                    StoredValue::Text(t) => CellValue::Text(t),
                    StoredValue::Blank => CellValue::Blank,
                    StoredValue::Formula(text) => CellValue::Formula(text),
                },
            })
    }
    pub fn cell(&self, sheet: usize, row: u32, column: u32) -> Result<CellInfo, Error> {
        self.cell_on_sheet(self.sheet_at(sheet), row, column)
    }

    fn cell_on_sheet(&self, sheet: usize, row: u32, column: u32) -> Result<CellInfo, Error> {
        self.check_sheet(sheet)?;
        grid::coordinate(row, column)?;
        let key = (sheet, row, column);
        let original = self.model.source.get(&key);
        let saved = original.and_then(|o| o.value.clone());
        let edit = self.changes.edits.get(&key);
        let formula = match edit {
            Some(StoredValue::Formula(source)) => Some(source.clone()),
            Some(_) => None,
            None => original.and_then(|o| o.formula.as_ref()).map(|source| {
                if source.contains('!') {
                    super::sheet_names::rewrite_reference(source, &self.renamed_sheets())
                        .unwrap_or_else(|| source.clone())
                } else {
                    source.clone()
                }
            }),
        };
        let (value, state) = if let Some((_, spilled)) = self.changes.spill_values.get(&key) {
            let state = if matches!(spilled, Scalar::Error(_)) { CellState::Error } else { CellState::Calculated };
            (scalar_grid_value(spilled), state)
        } else if let Some(v) = edit.filter(|v| !matches!(v, StoredValue::Formula(_)))
        {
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
                Some(Scalar::Blank) => (None, CellState::Calculated),
                _ if saved.is_none() => (None, CellState::Unavailable),
                _ if self.changes.results.contains_key(&key) => (None, CellState::Stale),
                _ => (saved.clone(), CellState::Cached),
            }
        } else {
            let value = saved.clone().filter(|_| !self.model.array_owners.contains_key(&key));
            let state = if value.is_some() && original.is_some_and(|o| o.error) {
                CellState::Error
            } else if value.is_some() {
                CellState::Literal
            } else {
                CellState::Blank
            };
            (value, state)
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
        let sheet = self.sheet_at(sheet);
        self.check_sheet(sheet)?;
        let mut rows = BTreeMap::new();
        let range = (sheet, 0, 0)..(sheet + 1, 0, 0);
        for (&(s, r, c), cell) in self.model.source.range(range.clone()) {
            if !self.changes.edits.contains_key(&(s, r, c))
                && !self.model.array_owners.contains_key(&(s, r, c))
                && (cell.value.is_some() || cell.formula.is_some())
            {
                rows.insert(r, c);
            }
        }
        for (&(_, r, c), value) in self.changes.edits.range(range.clone()) {
            if !matches!(value, StoredValue::Blank) {
                let last = rows.entry(r).or_default();
                *last = (*last).max(c);
            }
        }
        for (&(_, row, col), _) in self.changes.spill_values.range(range) {
            let last = rows.entry(row).or_default();
            *last = (*last).max(col);
        }
        Ok(rows)
    }

    /// Occupied columns in a row, including staged edits and formulas.
    pub fn row_cell_columns(
        &self,
        sheet: usize,
        row: u32,
    ) -> Result<impl Iterator<Item = u32> + '_, Error> {
        let sheet = self.sheet_at(sheet);
        self.check_sheet(sheet)?;
        grid::coordinate(row, 0)?;
        let range = (sheet, row, 0)..=(sheet, row, u32::MAX);
        let original = self
            .model
            .source
            .range(range.clone())
            .filter_map(|(key, cell)| {
                ((cell.value.is_some() || cell.formula.is_some())
                    && !self.model.array_owners.contains_key(key)
                    && !self.changes.edits.contains_key(key))
                .then_some(key.2)
            });
        let edited = self
            .changes
            .edits
            .range(range.clone())
            .filter_map(|(key, value)| (!matches!(value, StoredValue::Blank)).then_some(key.2));
        let spilled = self.changes.spill_values.range(range).map(|(key, _)| key.2);
        Ok(original.chain(edited).chain(spilled))
    }

    /// Whether a worksheet cell has a stored value, formula, or spilled value.
    pub fn cell_is_occupied(&self, sheet: usize, row: u32, column: u32) -> bool {
        let address = (self.sheet_at(sheet), row, column);
        if self.changes.spill_values.contains_key(&address) {
            return true;
        }
        match self.changes.edits.get(&address) {
            Some(value) => !matches!(value, StoredValue::Blank),
            None => self.model.source.get(&address).is_some_and(|cell| {
                (cell.value.is_some() || cell.formula.is_some() || cell.error)
                    && !self.model.array_owners.contains_key(&address)
            }),
        }
    }

    /// Coordinates with stored values or formulas in the requested rows.
    pub fn occupied_cell_positions(
        &self,
        sheet: usize,
        first_row: u32,
        last_row: u32,
    ) -> impl Iterator<Item = (u32, u32)> + '_ {
        let sheet = self.sheet_at(sheet);
        let range = (sheet, first_row, 0)..=(sheet, last_row, u32::MAX);
        let original = self.model.source.range(range.clone()).filter_map(|(key, cell)| {
            ((cell.value.is_some() || cell.formula.is_some() || cell.error)
                && !self.model.array_owners.contains_key(key)
                && !self.changes.edits.contains_key(key)).then_some((key.1, key.2))
        });
        let staged = self.changes.edits.range(range.clone()).filter_map(|(key, value)| {
            (!matches!(value, StoredValue::Blank)).then_some((key.1, key.2))
        });
        let spilled = self.changes.spill_values.range(range).map(|(key, _)| (key.1, key.2));
        original.chain(staged).chain(spilled)
    }

    pub fn read_grid(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
        rows: u32,
        columns: u32,
    ) -> Result<Vec<Vec<Option<GridCell>>>, Error> {
        self.check_sheet(self.sheet_at(sheet))?;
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
                        let value = self.grid_cell(sheet, r, c)?;
                        remaining = remaining
                            .checked_sub(value.as_ref().map_or(0, |v| v.text.len()))
                            .ok_or(Error::Edit("The requested cell grid has too much text."))?;
                        Ok(value)
                    })
                    .collect()
            })
            .collect()
    }

    /// The value displayed in a worksheet cell, including stale formula markers.
    pub fn grid_cell(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
    ) -> Result<Option<GridCell>, Error> {
        Ok(self.cell(sheet, row, column)?.display_value())
    }
    pub fn save_bytes(&self) -> Result<Vec<u8>, Error> {
        self.encode(PackageOutput::Workbook)
    }

    /// Package layout edits for recovery while leaving staged values for the recovery manifest.
    pub fn save_recovery_base(&self) -> Result<Vec<u8>, Error> {
        self.encode(PackageOutput::RecoveryBase)
    }

    fn encode(&self, output: PackageOutput) -> Result<Vec<u8>, Error> {
        let added = &self.changes.all_names[self.model.names.len()..];
        let include_values = output == PackageOutput::Workbook
            && (!self.changes.edits.is_empty() || !added.is_empty() || self.changes.refresh_calculation);
        if !include_values && !self.has_layout_edits() {
            return Ok(self.model.bytes.to_vec());
        }
        let mut edits: BTreeMap<usize, super::CellEdits> = BTreeMap::new();
        let inherits_column = |key @ (sheet, row, column)| {
            !self.model.cell_styles.contains_key(&key)
                && !self.is_merge_follower_on_sheet(sheet, row, column)
        };
        for (&(sheet, r, c), v) in &self.changes.edits {
            // A clear inside a new merge must travel with the layout. Recovery
            // cannot replay it after the covered cell is no longer editable.
            if include_values || self.staged_legacy_owner((sheet, r, c)).is_some() || self.is_merge_follower_on_sheet(sheet, r, c) {
                let edit = edits.entry(sheet).or_default().entry((r, c)).or_default();
                edit.value = Some(match v {
                    StoredValue::Formula(source) => StoredValue::Formula(self.model.parts.external_links.file_spelling(source).into_owned()),
                    other => other.clone(),
                });
                edit.replace_dynamic = self.model.editable_arrays.contains(&(sheet, r, c))
                    || self.changes.legacy_arrays.contains_key(&(sheet, r, c));
                if !matches!(v, StoredValue::Blank)
                    && !self.changes.column_styles.contains_key(&(sheet, c))
                    && inherits_column((sheet, r, c))
                {
                    edit.style = self.model.column_styles.get(&(sheet, c)).copied();
                }
            }
        }
        let mut anchors = BTreeMap::new();
        for (&(sheet, row, col), &array) in &self.changes.legacy_arrays {
            anchors.insert((self.position_of(sheet), row, col), array);
        }
        for (&(sheet, row, col), (owner, value)) in &self.changes.spill_values {
            if include_values || self.changes.legacy_arrays.contains_key(owner) {
                edits.entry(sheet).or_default().entry((row, col)).or_default().spill_cache = Some(value.clone());
            }
        }
        if include_values {
            for &(sheet, row, col) in self.model.array_owners.keys() {
                let key = (sheet, row, col);
                if !self.changes.spill_values.contains_key(&key) && !self.changes.edits.contains_key(&key) {
                    edits.entry(sheet).or_default().entry((row, col)).or_default().spill_cache = Some(Scalar::Blank);
                }
            }
            for (&(sheet, row, col), range) in &self.changes.spill_ranges {
                let original = self.model.arrays.get(&(sheet, row, col));
                anchors.entry((self.position_of(sheet), row, col)).or_insert(ArrayRange {
                    last_row: range.end.row,
                    last_col: range.end.col,
                    dynamic: original.is_none_or(|array| array.dynamic),
                });
            }
            for (&(sheet, row, col), value) in &self.changes.results {
                let key = (sheet, row, col);
                if self.formula_is_dynamic(key, value) {
                    anchors.entry((self.position_of(sheet), row, col)).or_insert(ArrayRange { last_row: row, last_col: col, dynamic: true });
                }
            }
        }
        let styles = self.changes.styles.iter().map(|(key, style)| {
            let id = self.original_style_id(*key);
            (super::StyleTarget::Cell(*key), id, self.model.styles.get(id), style)
        });
        let column_styles = self.changes.column_styles.iter().map(|(&(sheet, column), style)| {
            let id = self.model.column_styles.get(&(sheet, column)).copied().unwrap_or(0);
            (super::StyleTarget::Column(sheet, column), id, self.model.styles.get(id), style)
        });
        let (color_ids, new_colors) = auto_filter::filter_colors(&self.model.styles.differential_colors, &self.changes.filters);
        let mut table_parts: BTreeMap<_, _> = self.changes.tables.values().map(|edit| {
            (opc::normalize(&edit.table.part), edit.bytes.as_ref().clone())
        }).collect();
        if !self.changes.filters.columns.is_empty() {
            let mut package = LazyPackage::open(&self.model.bytes, &PACKAGE_LIMITS)?;
            for (sheet, filters) in self.model.filters.iter().enumerate() {
                for (part, col, values) in auto_filter::table_filter_edits(sheet, filters, &self.changes.filters) {
                    let part = opc::normalize(part);
                    let mut table = if let Some(bytes) = table_parts.get(&part) {
                        xml_tree::parse(bytes).map_err(|_| Error::Edit("The edited table XML is invalid."))?
                    } else {
                        super::trees(&mut package, &part)?.0
                    };
                    auto_filter::write_column(&mut table, col, values, &color_ids);
                    table_parts.insert(part, opc::encode_xml(&table));
                }
            }
        }
        let bytes = self.model.parts.save(
            &self.model.bytes,
            edits,
            styles.chain(column_styles),
            &self.changes.layouts,
            &self.changes.clipboard_columns,
            &new_colors,
            &self.changes.tab_colors,
            &self.changes.visibility,
            added,
            &self.renamed_sheets(),
            self.order.as_deref(),
            include_values,
            &self.changes.comment_parts,
            table_parts.into_iter(),
            |sheet| self.changes.validation_edits.range((sheet, 0, 0)..=(sheet, u32::MAX, u32::MAX)).next().is_some(),
            |root, sheet| {
                let filter = auto_filter::write_sheet_filter(root, sheet, self.model.filters.get(sheet).map_or(&[], Vec::as_slice), &self.changes.filters, &color_ids);
                validation::write_validations(root, sheet, &self.changes.validation_edits) || filter
            },
            inherits_column,
            |key| {
                self.changes
                    .results
                    .get(&key)
                    .or_else(|| {
                        if self
                            .model
                            .source
                            .get(&key)
                            .is_some_and(|cell| cell.value.is_some())
                        {
                            return None;
                        }
                        self.model
                            .initial
                            .get(&key)
                            .filter(|value| **value != Scalar::Unknown)
                    })
                    .cloned()
            })?;
        spill_xml::finish(bytes, &anchors)
    }

    fn formula_is_dynamic(&self, key: Address, value: &Scalar) -> bool {
        matches!(value, Scalar::Error("#SPILL!"))
            || (self.model.arrays.get(&key).is_some_and(|array| array.dynamic) && !self.changes.edits.contains_key(&key))
    }
}

enum FormulaPhase {
    Ready,
    Waiting(NonZeroUsize),
    Unavailable,
}

struct CalculationSchedule {
    pending: HashMap<Address, FormulaPhase>,
    ready: VecDeque<Address>,
    waiting_on: BTreeMap<Address, Vec<Address>>,
    range_reads: BTreeMap<Address, Vec<(usize, RangeRef)>>,
    worksheet: Option<usize>,
}

fn current_serial() -> f64 {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    gridcraft_engine::calc::now_serial() + f64::from(offset.whole_seconds()) / 86_400.
}

fn note_body(text: &str) -> Result<&str, Error> {
    let text = text.trim();
    if text.is_empty() || text.encode_utf16().count() > formats::sheet::MAX_CELL_CHARS
        || !text.chars().all(xml_tree::is_xml_char)
    {
        return Err(Error::Edit("Enter between 1 and 32,767 valid characters."));
    }
    Ok(text)
}

fn sheet_position(order: Option<&SheetOrder>, sheet: usize) -> usize {
    order.and_then(|order| order.by_sheet.get(sheet)).copied().unwrap_or(sheet)
}

fn scalar_grid_value(value: &Scalar) -> Option<GridCell> {
    let (text, kind) = match value {
        Scalar::Number(n) => (n.to_string(), CellKind::Number),
        Scalar::Boolean(b) => (if *b { "TRUE" } else { "FALSE" }.into(), CellKind::Boolean),
        Scalar::Text(text) => (text.clone(), CellKind::Text),
        Scalar::Error(error) => ((*error).into(), CellKind::Text),
        Scalar::Blank | Scalar::Unknown => return None,
    };
    Some(GridCell { text, kind })
}

fn source_scalar(cell: &Source) -> Scalar {
    if cell.error {
        return cell.value.as_ref().map_or(Scalar::Unknown, |v| Scalar::error(&v.text));
    }
    let Some(value) = &cell.value else { return Scalar::Blank; };
    match value.kind {
        CellKind::Number => value.text.parse::<f64>().ok().filter(|n| n.is_finite()).map_or(Scalar::Unknown, Scalar::Number),
        CellKind::Boolean => Scalar::Boolean(value.text == "TRUE"),
        CellKind::Text => Scalar::Text(value.text.clone()),
    }
}

fn legacy_array_result(result: gridcraft::FormulaResult, rows: usize, columns: usize) -> gridcraft::FormulaResult {
    use gridcraft::FormulaResult::{Array, Scalar as Single};
    let values = match result {
        Single(Scalar::Unknown) => return Single(Scalar::Unknown),
        Single(ref value) if value.text_len() * rows * columns > 8 << 20 => return Single(Scalar::Unknown),
        Single(value) => vec![value; rows * columns],
        Array { rows: height, columns: width, values } => {
            let text_bytes: usize = values.iter().map(Scalar::text_len).sum();
            let repeats = if height == 1 { rows } else { 1 } * if width == 1 { columns } else { 1 };
            if text_bytes.saturating_mul(repeats) > 8 << 20 {
                return Single(Scalar::Unknown);
            }
            (0..rows).flat_map(|row| {
                let data = &values;
                (0..columns).map(move |col| {
                    let source_row = if height == 1 { 0 } else { row };
                    let source_col = if width == 1 { 0 } else { col };
                    if source_row < height && source_col < width {
                        data[source_row * width + source_col].clone()
                    } else {
                        Scalar::Error("#N/A")
                    }
                })
            }).collect()
        }
    };
    Array { rows, columns, values }
}

fn clear_spill(changes: &mut Changes, key: Address) -> BTreeMap<Address, Scalar> {
    let Some(range) = changes.spill_ranges.remove(&key) else { return BTreeMap::new(); };
    range.iter().filter_map(|cell| {
        let address = (key.0, cell.row, cell.col);
        if address == key {
            return None;
        }
        let (_, value) = changes.spill_values.remove(&address)?;
        changes.spill_bytes -= value.text_len();
        Some((address, value))
    }).collect()
}

impl CalculationSchedule {
    fn new(pending: HashMap<Address, FormulaPhase>, worksheet: Option<usize>) -> Self {
        let mut ready = VecDeque::from_iter(pending.keys().copied());
        ready.make_contiguous().sort_unstable();
        Self {
            pending,
            ready,
            waiting_on: BTreeMap::new(),
            range_reads: BTreeMap::new(),
            worksheet,
        }
    }

    fn wait(&mut self, formula: Address, inputs: HashSet<Address>, remaining: NonZeroUsize) {
        self.pending
            .insert(formula, FormulaPhase::Waiting(remaining));
        for input in inputs {
            self.waiting_on.entry(input).or_default().push(formula);
        }
    }

    fn complete(&mut self, formula: Address) {
        self.pending.remove(&formula);
        for dependant in self.waiting_on.remove(&formula).unwrap_or_default() {
            if let Some(phase) = self.pending.get_mut(&dependant)
                && let FormulaPhase::Waiting(remaining) = *phase
            {
                if let Some(remaining) = NonZeroUsize::new(remaining.get() - 1) {
                    *phase = FormulaPhase::Waiting(remaining);
                } else {
                    *phase = FormulaPhase::Ready;
                    self.ready.push_back(dependant);
                }
            }
        }
    }

    fn invalidate(&mut self, results: &mut BTreeMap<Address, Scalar>, result_bytes: &mut usize, key: Address, anchor: Address) -> bool {
        if key == anchor
            || self.worksheet.is_some_and(|sheet| sheet != key.0)
            || self.pending.contains_key(&key)
        {
            return false;
        }
        if let Some(value) = results.remove(&key) {
            *result_bytes -= value.text_len();
        }
        self.range_reads.remove(&key);
        self.pending.insert(key, FormulaPhase::Ready);
        self.ready.push_back(key);
        true
    }
}

impl Model {
    fn formula_source<'a>(&'a self, changes: &'a Changes, key: Address) -> Option<&'a str> {
        match changes.edits.get(&key) {
            Some(StoredValue::Formula(source)) => Some(source),
            Some(_) => None,
            None => self.source.get(&key)?.formula.as_deref(),
        }
    }

    fn rewrite_calculation_formula(&self, changes: &Changes, source: &str) -> Option<String> {
        if !source.contains('!') || self.names.as_slice() == &changes.all_names[..self.names.len()] {
            return None;
        }
        let renames: Vec<_> = self.names.iter().zip(&changes.all_names)
            .filter(|(old, new)| old != new)
            .map(|(old, new)| (old.as_str(), new.as_str()))
            .collect();
        super::sheet_names::rewrite_reference(source, &renames)
    }

    fn calculation_book(&self, changes: &Changes, order: Option<&SheetOrder>) -> CalculationBook {
        let names = order.map_or(changes.all_names.as_slice(), |order| &order.names);
        let mut defined = self.parts.formula_names.clone();
        for name in &mut defined {
            name.scope = name.scope.map(|sheet| sheet_position(order, sheet));
            if let Some(source) = self.rewrite_calculation_formula(changes, &name.formula) {
                name.formula = source;
            }
        }
        let tables = self.tables.iter().enumerate().flat_map(|(sheet, tables)| {
            tables.iter().enumerate().map(move |(index, table)| {
                (sheet_position(order, sheet), changes.tables.get(&(sheet, index)).map_or(table, |edit| &edit.table))
            })
        });
        let mut book = formula_metadata::workbook(names, self.parts.date_1904, &defined, tables);
        for sheet in 0..names.len() {
            let Some(target) = book.sheet_mut(sheet_position(order, sheet)) else { continue; };
            let layout = changes.layouts.get(&sheet).map(AsRef::as_ref)
                .or_else(|| self.layouts.get(sheet).and_then(Option::as_ref));
            if let Some(layout) = layout {
                for &row in &layout.hidden_rows {
                    target.rows.entry(row).or_default().hidden = true;
                }
            }
            for (id, filter) in self.filters.get(sheet).into_iter().flatten().enumerate() {
                filter.project(sheet, id, &changes.filters, target);
            }
        }
        let source_keys = self.source.iter()
            .filter(|(key, cell)| !changes.edits.contains_key(key) && !self.array_owners.contains_key(key) && (cell.value.is_some() || cell.formula.is_some()))
            .map(|(&key, _)| key);
        let edits = changes.edits.iter().filter_map(|(&key, value)| (!matches!(value, StoredValue::Blank)).then_some(key));
        for key @ (sheet, row, col) in source_keys.chain(edits) {
            let cell = if let Some(source) = self.formula_source(changes, key) {
                Cell::formula(Formula {
                    text: if changes.edits.contains_key(&key) {
                        source.to_owned()
                    } else {
                        self.rewrite_calculation_formula(changes, source).unwrap_or_else(|| source.to_owned())
                    },
                    expr: None,
                    array: None,
                    dynamic: false,
                })
            } else {
                // The host reads live values. A placeholder keeps the sparse index occupied.
                Cell::value(Value::Bool(false))
            };
            if let Some(sheet) = book.sheet_mut(sheet_position(order, sheet)) {
                sheet.cells.set(CellRef::new(row, col), cell);
            }
        }
        for &(sheet, row, col) in changes.spill_values.keys() {
            if let Some(sheet) = book.sheet_mut(sheet_position(order, sheet)) {
                sheet.spill.insert(CellRef::new(row, col), Value::Empty);
            }
        }
        for (&(sheet, row, col), &range) in &changes.spill_ranges {
            if let Some(sheet) = book.sheet_mut(sheet_position(order, sheet)) {
                sheet.spill_ranges.insert(CellRef::new(row, col), range);
            }
        }
        self.parts.external_links.append_to(&mut book);
        self.pivot_reports.project(&mut book, |sheet| sheet_position(order, sheet), |key| self.lookup(changes, key));
        book
    }

    fn publish_array_result(
        &self,
        changes: &mut Changes,
        key @ (sheet, row, col): Address,
        result: gridcraft::FormulaResult,
        projection: Option<&mut CalculationBook>,
        order: Option<&SheetOrder>,
    ) -> (Scalar, Vec<Address>) {
        let mut affected = clear_spill(changes, key);
        let mut projected = projection.and_then(|book| book.sheet_mut(sheet_position(order, sheet)));
        let anchor = CellRef::new(row, col);
        if let Some(target) = &mut projected
            && let Some(previous) = target.spill_ranges.remove(&anchor)
        {
            target.clear_spill(previous);
        }
        let result = match result {
            gridcraft::FormulaResult::Scalar(value) => value,
            gridcraft::FormulaResult::Array { rows, columns, values } => {
                let end = CellRef::new(row + rows as u32 - 1, col + columns as u32 - 1);
                let range = RangeRef::new(anchor, end);
                let layout = changes.layouts.get(&sheet).map(AsRef::as_ref)
                    .or_else(|| self.layouts.get(sheet).and_then(Option::as_ref));
                let blocked = !end.is_valid()
                    || layout.is_some_and(|layout| layout.merges.iter().any(|merge| {
                        range.intersects(&RangeRef::new(CellRef::new(merge.first_row, merge.first_col), CellRef::new(merge.last_row, merge.last_col)))
                    }))
                    || projected.as_ref().is_some_and(|sheet| {
                        sheet.tables.iter().any(|table| table.range.intersects(&range))
                            || sheet.cells.iter_range(range).any(|(cell, _)| cell != anchor)
                    })
                    || range.iter().any(|cell| changes.spill_values.contains_key(&(sheet, cell.row, cell.col)));
                let text_bytes = values.iter().map(Scalar::text_len).sum::<usize>();
                if blocked {
                    Scalar::Error("#SPILL!")
                } else if changes.spill_values.len() + values.len() > 500_000 || changes.spill_bytes + text_bytes > 64 << 20 {
                    Scalar::Unknown
                } else {
                    changes.spill_ranges.insert(key, range);
                    if let Some(target) = &mut projected {
                        target.spill_ranges.insert(anchor, range);
                    }
                    let mut data = values.into_iter();
                    let value = data.next().unwrap_or(Scalar::Blank);
                    for (cell, scalar) in range.iter().skip(1).zip(data) {
                        let address = (sheet, cell.row, cell.col);
                        if affected.get(&address) == Some(&scalar) {
                            affected.remove(&address);
                        } else {
                            affected.insert(address, Scalar::Blank);
                        }
                        changes.spill_bytes += scalar.text_len();
                        changes.spill_values.insert(address, (key, scalar));
                        if let Some(target) = &mut projected {
                            target.spill.insert(cell, Value::Empty);
                        }
                    }
                    value
                }
            }
        };
        (result, affected.into_keys().collect())
    }

    fn invalidate_spill_dependents(&self, changes: &mut Changes, schedule: &mut CalculationSchedule, anchor: Address, affected: Vec<Address>) {
        let cells: BTreeSet<_> = affected.iter().copied().collect();
        let range_readers: Vec<_> = schedule.range_reads.iter().filter_map(|(&key, reads)| {
            reads.iter().any(|&(sheet, span)| cells.range(
                (sheet, span.start.row, 0)..=(sheet, span.end.row, u32::MAX)
            ).any(|&(_, _, col)| (span.start.col..=span.end.col).contains(&col))).then_some(key)
        }).collect();
        let mut queue = VecDeque::from(affected);
        for key in range_readers {
            if schedule.invalidate(&mut changes.results, &mut changes.result_bytes, key, anchor) {
                queue.push_back(key);
            }
        }
        while let Some(input) = queue.pop_front() {
            for &key in self.dependents.get(&input).into_iter().flatten()
                .filter(|key| !changes.edits.contains_key(key))
                .chain(changes.dependents.get(&input).into_iter().flatten())
            {
                if schedule.invalidate(&mut changes.results, &mut changes.result_bytes, key, anchor) {
                    queue.push_back(key);
                }
            }
        }
    }

    fn program<'a>(&'a self, changes: &'a Changes, key: &Address) -> Option<&'a Program> {
        changes.programs.get(key).map(Arc::as_ref).or_else(|| {
            (!changes.edits.contains_key(key))
                .then(|| self.programs.get(key))
                .flatten()
        })
    }

    fn recalculate_with_order(&self, changes: &mut Changes, mut changed: Vec<Address>, order: Option<&SheetOrder>) -> usize {
        if self.parts.calculation_options.mode == CalculationMode::Manual {
            for key in changed {
                clear_spill(changes, key);
            }
            return 0;
        }
        if changed.is_empty() {
            return 0;
        }
        let affected_spills: Vec<_> = changed.iter().copied()
            .filter(|key| changes.spill_ranges.contains_key(key))
            .collect();
        for anchor in affected_spills {
            if self.program(changes, &anchor).is_none_or(|p| p.extended.is_none()) {
                changed.extend(clear_spill(changes, anchor).into_keys());
            }
        }
        let original_sheet_changed = changed.iter().any(|key| key.0 < self.names.len());
        let changed_sheets: HashSet<_> = changed.iter().map(|key| key.0).collect();
        let mut dirty = HashMap::new();
        let mut queue = VecDeque::new();
        for &key in &changed {
            queue.push_back(key);
            if changes.programs.contains_key(&key) {
                dirty.insert(key, FormulaPhase::Ready);
            }
        }
        for key in self
            .dynamic
            .iter()
            .copied()
            .filter(|key| !changes.edits.contains_key(key))
            .chain(
                changes
                    .programs
                    .iter()
                    .filter_map(|(&key, p)| p.dynamic.then_some(key)),
            )
        {
            if !original_sheet_changed && key.0 < self.names.len()
                && let Some(expr) = self.program(changes, &key).and_then(|p| p.extended.as_ref())
            {
                use gridcraft_engine::formula::{Expr, SheetSel};
                let mut relevant = false;
                expr.walk(&mut |node| {
                    relevant |= match node {
                        Expr::Call(name, _) => matches!(name.as_str(), "INDIRECT" | "OFFSET" | "SHEETS" | "LET" | "LAMBDA"),
                        Expr::Ref(reference) => match &reference.sheet {
                            SheetSel::Named(name) => changed_sheets.iter().any(|&sheet| changes.all_names[sheet].eq_ignore_ascii_case(name)),
                            SheetSel::Span(..) => true,
                            SheetSel::Current => false,
                        },
                        Expr::Name(_) | Expr::Invoke(..) => true,
                        _ => false,
                    };
                });
                if !relevant {
                    continue;
                }
            }
            if let Entry::Vacant(slot) = dirty.entry(key) {
                slot.insert(FormulaPhase::Ready);
                queue.push_back(key);
            }
        }
        // When a formula's syntax cannot be indexed, an edit on an original worksheet
        // can invalidate the cache. An appended sheet is outside its static references.
        for &key in &self.untracked {
            if changes.edits.contains_key(&key) {
                continue;
            }
            let may_reference_new_sheet =
                self.source[&key].formula.as_ref().is_some_and(|source| {
                    let source = source.to_ascii_uppercase();
                    source.contains("INDIRECT") || source.contains("OFFSET")
                });
            if original_sheet_changed || may_reference_new_sheet {
                if let Some(old) = changes.results.insert(key, Scalar::Unknown) {
                    changes.result_bytes -= old.text_len();
                }
                queue.push_back(key);
            }
        }
        while let Some(key) = queue.pop_front() {
            for &next in self
                .dependents
                .get(&key)
                .into_iter()
                .flatten()
                .filter(|key| !changes.edits.contains_key(key))
                .chain(changes.dependents.get(&key).into_iter().flatten())
            {
                if let Entry::Vacant(slot) = dirty.entry(next) {
                    slot.insert(FormulaPhase::Ready);
                    queue.push_back(next);
                }
            }
        }
        self.calculate(changes, dirty, order)
    }

    // Track actual reads, including dynamic references, without recursing down
    // long chains. A formula waits for all unfinished inputs it used. Cycles
    // stay pending and never fall back to an old result.
    fn calculate(&self, changes: &mut Changes, dirty: HashMap<Address, FormulaPhase>, order: Option<&SheetOrder>) -> usize {
        self.calculate_scope(changes, dirty, order, None)
    }

    fn calculate_scope(
        &self,
        changes: &mut Changes,
        dirty: HashMap<Address, FormulaPhase>,
        order: Option<&SheetOrder>,
        worksheet: Option<usize>,
    ) -> usize {
        let mut schedule = CalculationSchedule::new(dirty, worksheet);
        let mut calculated = 0;
        let mut reads = 8_000_000usize;
        let mut attempts = 500_000usize;
        let now = current_serial();
        let mut projection = None;
        for key in schedule.pending.keys() {
            if let Some(old) = changes.results.remove(key) {
                changes.result_bytes -= old.text_len();
            }
        }
        while let Some(key) = schedule.ready.pop_front() {
            if reads == 0 || attempts == 0 {
                break;
            }
            attempts -= 1;
            let mut blocked = HashSet::new();
            let Some(program) = self.program(changes, &key) else {
                schedule.pending.insert(key, FormulaPhase::Unavailable);
                continue;
            };
            let mut range_reads = Vec::new();
            let mut empty_reads = Vec::new();
            let mut read = |dep, mode| {
                    let owner = changes.spill_values.get(&dep).map_or(dep, |value| value.0);
                    if mode != ReadMode::Normal
                        && (self.program(changes, &dep).is_some_and(|p| p.subtotal)
                            || (self.row_hidden(changes, dep.0, dep.1)
                                && (mode == ReadMode::VisibleSubtotal || self.row_filtered(changes, dep.0, dep.1))))
                    {
                        return Scalar::Blank;
                    }
                    reads = reads.saturating_sub(1);
                    if schedule.pending.contains_key(&owner) {
                        blocked.insert(owner);
                        Scalar::Unknown
                    } else {
                        let result = self.lookup(changes, dep);
                        if program.extended.is_some() && result == Scalar::Blank && empty_reads.len() < 512 {
                            let address = CellRef::new(dep.1, dep.2);
                            empty_reads.push((dep.0, RangeRef::cell(address)));
                        }
                        result
                    }
                };
            let result = if let Some(expr) = &program.extended {
                let book = projection.get_or_insert_with(|| self.calculation_book(changes, order));
                let rewritten = self.formula_source(changes, key).and_then(|source| {
                    if changes.edits.contains_key(&key) && source.contains('!') {
                        gridcraft::parse(source)
                    } else {
                        self.rewrite_calculation_formula(changes, source).and_then(|rewritten| gridcraft::parse(&rewritten))
                    }
                });
                let origin = (sheet_position(order, key.0), key.1, key.2);
                gridcraft::evaluate_tracking_ranges(
                    rewritten.as_ref().unwrap_or(expr), origin, book, &self.parts.external_links, now,
                    &mut |(sheet, row, col), mode| {
                        read((order.map_or(sheet, |order| order.by_position[sheet]), row, col), mode)
                    },
                    &mut |sheet, range| {
                        if range_reads.len() < 512 {
                            range_reads.push((order.map_or(sheet, |order| order.by_position[sheet]), range));
                        }
                    },
                )
            } else {
                gridcraft::FormulaResult::Scalar(program.evaluate(
                    key, &changes.all_names, self.parts.date_1904, read,
                ))
            };
            if let Some(remaining) = NonZeroUsize::new(blocked.len()) {
                schedule.wait(key, blocked, remaining);
                continue;
            }
            let result = if let Some(array) = changes.legacy_arrays.get(&key).or_else(|| self.arrays.get(&key)).filter(|array| !array.dynamic) {
                legacy_array_result(result, (array.last_row - key.1 + 1) as usize, (array.last_col - key.2 + 1) as usize)
            } else { result };
            let (mut result, affected) = self.publish_array_result(changes, key, result, projection.as_mut(), order);
            if changes.result_bytes + result.text_len() > 64 << 20 {
                result = Scalar::Unknown;
            }
            changes.result_bytes += result.text_len();
            calculated += usize::from(result != Scalar::Unknown);
            changes.results.insert(key, result);
            schedule.complete(key);
            if !range_reads.is_empty() || !empty_reads.is_empty() {
                range_reads.extend(empty_reads);
                schedule.range_reads.insert(key, range_reads);
            }
            if !affected.is_empty() {
                self.invalidate_spill_dependents(changes, &mut schedule, key, affected);
            }
        }
        calculated += self.recalculate_iterative(changes, &mut schedule, order);
        for (key, _) in schedule.pending {
            clear_spill(changes, key);
            changes.results.insert(key, Scalar::Unknown);
        }
        calculated
    }
    fn row_hidden(&self, changes: &Changes, sheet: usize, row: u32) -> bool {
        changes.layouts.get(&sheet).map_or_else(
            || self.layouts.get(sheet).and_then(Option::as_ref).is_some_and(|layout| layout.hidden_rows.contains(&row)),
            |layout| layout.hidden_rows.contains(&row),
        )
    }

    fn row_filtered(&self, changes: &Changes, sheet: usize, row: u32) -> bool {
        let layout = changes.layouts.get(&sheet).map(AsRef::as_ref)
            .or_else(|| self.layouts.get(sheet).and_then(Option::as_ref));
        layout.and_then(|layout| layout.advanced_filtered_rows.as_ref()).is_some_and(|rows| rows.contains(&row))
        || self.filters.get(sheet).is_some_and(|filters| filters.iter().enumerate().any(|(id, filter)| {
            filter.applies_to_row(sheet, id, row, &changes.filters)
        }))
    }
    fn lookup(&self, changes: &Changes, key: Address) -> Scalar {
        if let Some((_, value)) = changes.spill_values.get(&key) {
            return value.clone();
        }
        if let Some(v) = changes.edits.get(&key) {
            return match v {
                StoredValue::Boolean(b) => Scalar::Boolean(*b),
                StoredValue::Number(n) => Scalar::Number(*n),
                StoredValue::Text(text) => Scalar::Text(text.clone()),
                StoredValue::Blank => Scalar::Blank,
                StoredValue::Formula(_) => changes
                    .results
                    .get(&key)
                    .cloned()
                    .unwrap_or(Scalar::Unknown),
            };
        }
        if self.array_owners.contains_key(&key) {
            return Scalar::Blank;
        }
        let Some(cell) = self.source.get(&key) else {
            return Scalar::Blank;
        };
        if cell.formula.is_some() {
            if let Some(result) = changes.results.get(&key) {
                return result.clone();
            }
            if let Some(result) = self
                .initial
                .get(&key)
                .filter(|value| **value != Scalar::Unknown)
            {
                return result.clone();
            }
            if changes.edits.is_empty() {
                return Scalar::Unknown;
            }
        }
        source_scalar(cell)
    }
}
