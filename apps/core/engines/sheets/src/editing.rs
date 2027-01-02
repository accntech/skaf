use std::collections::{BTreeMap, HashSet};

use opc::{LazyPackage, Limits};
use xml_tree::{Canonical, Doctype, El, Local, Node, Options};

use crate::{Error, MAX_WORKBOOK_BYTES, Workbook};
use style::CellStyle;
use style_writer::{STYLES_TYPE, StyleWriter, starter_styles};

pub(crate) mod comments;
mod formula;
mod external_links;
mod formula_file;
mod formula_metadata;
mod formula_pivots;
mod formula_references;
mod spill_xml;
pub use formula_references::{FormulaReference, FormulaReferenceKind, FormulaReferenceSyntax, formula_reference_spans};
mod grid;
pub mod session;
mod sheet_names;
pub mod style;
mod style_writer;

const PACKAGE_LIMITS: Limits = Limits::new(20_000, 32 << 20, 256 << 20);
const MAX_EDIT_BYTES: usize = 8 << 20;
const MAX_EDITS: usize = 16_384;
const NAMES: Canonical<'static> = Canonical::new(&[
    (
        "x",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    ),
    ("x", "http://purl.oclc.org/ooxml/spreadsheetml/main"),
    (
        "r",
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    ),
    (
        "r",
        "http://purl.oclc.org/ooxml/officeDocument/relationships",
    ),
]);

type Coord = (u32, u32);
type CellEdits = BTreeMap<Coord, SavedCell>;

#[derive(Default)]
struct SavedCell {
    value: Option<StoredValue>,
    style: Option<u32>,
    spill_cache: Option<formula::Scalar>,
    replace_dynamic: bool,
}

enum StyleTarget {
    Cell(formula::Address),
    Column(usize, u32),
}

/// Copy an A1 formula between zero-based (row, column) positions. Relative
/// references shift with the copy, while absolute reference parts stay fixed.
/// Reference parts shifted beyond the worksheet grid become `#REF!`.
pub fn translate_formula(
    formula: &str,
    (source_row, source_column): (u32, u32),
    (target_row, target_column): (u32, u32),
) -> Result<String, Error> {
    grid::coordinate(source_row, source_column)?;
    grid::coordinate(target_row, target_column)?;
    formula::shared::translate(
        formula,
        i64::from(target_row) - i64::from(source_row),
        i64::from(target_column) - i64::from(source_column),
    )
    .ok_or(Error::Edit("The formula could not be copied."))
}

struct SharedStrings {
    root: El,
    indices: Vec<usize>,
}

/// A cell edit. Text is stored as text, including any leading '='.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellValue<'a> {
    Text(&'a str),
    Number(f64),
    Boolean(bool),
    Blank,
    /// An Excel formula, with or without its leading '='.
    Formula(&'a str),
}

/// The literal type to use when editing an existing worksheet cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CellKind {
    #[default]
    Text,
    Number,
    Boolean,
}

/// A saved value, retaining the original numeric spelling until edited.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GridCell {
    pub text: String,
    pub kind: CellKind,
}

#[derive(Clone, Debug)]
enum StoredValue {
    Text(String),
    Number(f64),
    Boolean(bool),
    Blank,
    Formula(String),
}

impl StoredValue {
    fn new(value: CellValue<'_>) -> Result<Self, Error> {
        match value {
            CellValue::Text(text)
                if text.encode_utf16().count() <= formats::sheet::MAX_CELL_CHARS
                    && text.chars().all(xml_tree::is_xml_char) =>
            {
                Ok(Self::Text(text.to_owned()))
            }
            CellValue::Text(_) => Err(Error::Edit("Cell text exceeds the format limits.")),
            CellValue::Number(n) if n.is_finite() => Ok(Self::Number(n)),
            CellValue::Number(_) => Err(Error::Edit("Cell numbers must be finite.")),
            CellValue::Boolean(b) => Ok(Self::Boolean(b)),
            CellValue::Blank => Ok(Self::Blank),
            CellValue::Formula(source) => {
                let source = source.trim();
                let source = source.strip_prefix('=').unwrap_or(source).trim();
                if source.is_empty()
                    || source.len() > 8192
                    || !source.chars().all(xml_tree::is_xml_char)
                {
                    return Err(Error::Edit("Enter a formula of up to 8,192 bytes."));
                }
                Ok(Self::Formula(source.to_owned()))
            }
        }
    }

    fn text_bytes(&self) -> usize {
        match self {
            Self::Text(text) | Self::Formula(text) => text.len(),
            _ => 0,
        }
    }

    fn as_text(&self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text.clone()),
            Self::Number(n) => Some(n.to_string()),
            Self::Boolean(b) => Some(if *b { "TRUE" } else { "FALSE" }.to_owned()),
            Self::Blank | Self::Formula(_) => None,
        }
    }
}

/// Borrowed compatibility API. All mutations and calculations use the same
/// session as desktop and automation. The original reader stays immutable.
#[derive(Debug)]
pub struct WorkbookEditor<'a> {
    workbook: Workbook<'a>,
    session: session::WorkbookSession,
}

impl<'a> WorkbookEditor<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_WORKBOOK_BYTES {
            return Err(Error::TooLarge);
        }
        let session = session::WorkbookSession::open(bytes.into())?;
        let workbook = Workbook {
            bytes,
            names: session.sheet_names().to_vec(),
        };
        Ok(Self { workbook, session })
    }
    pub fn workbook(&self) -> &Workbook<'a> {
        &self.workbook
    }
    pub fn extension(&self) -> &'static str {
        self.session.extension()
    }
    pub fn has_cell_grid(&self, sheet: usize) -> bool {
        self.session.has_cell_grid(sheet)
    }
    pub fn read_cell(&self, sheet: usize, row: u32, column: u32) -> Result<Option<String>, Error> {
        Ok(self.session.cell(sheet, row, column)?.value.map(|v| v.text))
    }
    pub fn cell(&self, sheet: usize, row: u32, column: u32) -> Result<session::CellInfo, Error> {
        self.session.cell(sheet, row, column)
    }
    pub fn read_grid(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
        rows: u32,
        columns: u32,
    ) -> Result<Vec<Vec<Option<String>>>, Error> {
        Ok(self
            .read_typed_grid(sheet, row, column, rows, columns)?
            .into_iter()
            .map(|line| line.into_iter().map(|cell| cell.map(|v| v.text)).collect())
            .collect())
    }
    pub fn read_typed_grid(
        &self,
        sheet: usize,
        row: u32,
        column: u32,
        rows: u32,
        columns: u32,
    ) -> Result<Vec<Vec<Option<GridCell>>>, Error> {
        self.session.read_grid(sheet, row, column, rows, columns)
    }
    pub fn set_cell(
        &mut self,
        sheet: usize,
        row: u32,
        column: u32,
        value: CellValue<'_>,
    ) -> Result<(), Error> {
        self.session.set_cell(sheet, row, column, value)
    }
    pub fn apply(&mut self, edits: &[session::CellEdit<'_>]) -> Result<(), Error> {
        self.session.apply(edits)
    }
    pub fn save_bytes(&self) -> Result<Vec<u8>, Error> {
        self.session.save_bytes()
    }
}

#[derive(Debug)]
struct Parts {
    date_1904: bool,
    calculate_on_save: bool,
    calculation_options: session::CalculationOptions,
    structure_locked: bool,
    read_only_recommended: bool,
    main: String,
    extension: &'static str,
    sheets: Vec<Option<String>>,
    visibility: Vec<session::SheetVisibility>,
    shared_strings: Option<String>,
    styles: Option<String>,
    theme: Option<String>,
    named_ranges: Vec<session::NamedRange>,
    formula_names: Vec<gridcraft_engine::model::DefinedName>,
    external_links: external_links::ExternalLinks,
    has_pivot_caches: bool,
}

impl Parts {
    fn open(workbook: &Workbook<'_>) -> Result<Self, Error> {
        let bytes = workbook.bytes;
        if !bytes.starts_with(b"PK") {
            return Err(Error::UnsupportedEdit);
        }
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        let main = package
            .rels("")?
            .list
            .into_iter()
            .find(|rel| rel.kind() == "officeDocument" && !rel.external)
            .and_then(|rel| part_name(&package, &rel.target))
            .or_else(|| package.canonical("xl/workbook.xml"))
            .ok_or(Error::UnsupportedEdit)?;
        let book = package
            .read_xml(&main, &options())?
            .filter(|root| root.is("x:workbook"))
            .ok_or(Error::UnsupportedEdit)?;
        let relations = package.rels(&main)?;
        let external_links = external_links::ExternalLinks::read(&mut package, &book, &relations)?;
        let types = package.read_limited("[Content_Types].xml", 2 << 20)?;
        let types = types.as_deref().map(opc::ContentTypes::parse);
        let main_type = types.as_ref().and_then(|types| types.of(&main));
        if main_type.is_some_and(|kind| kind.contains("template") || kind.contains("addin")) {
            return Err(Error::UnsupportedEdit);
        }
        let has_macros = main_type.is_some_and(|kind| kind.contains("macroEnabled"))
            || relations.list.iter().any(|rel| rel.kind() == "vbaProject");
        let extension = if has_macros { "xlsm" } else { "xlsx" };
        let entries = book
            .child("x:sheets")
            .into_iter()
            .flat_map(|sheets| sheets.children("x:sheet"))
            .collect::<Vec<_>>();
        if entries.len() != workbook.names.len()
            || !entries
                .iter()
                .zip(&workbook.names)
                .all(|(sheet, name)| sheet.attr("name") == Some(name.as_str()))
        {
            return Err(Error::Edit("Worksheet order does not match the workbook."));
        }
        let mut seen = HashSet::new();
        let visibility = entries.iter().map(|entry| match entry.attr("state") {
            Some("hidden") => session::SheetVisibility::Hidden,
            Some("veryHidden") => session::SheetVisibility::VeryHidden,
            _ => session::SheetVisibility::Visible,
        }).collect();
        let mut sheets = Vec::with_capacity(entries.len());
        for entry in entries {
            let relation = entry
                .attr("r:id")
                .and_then(|id| relations.by_id(id))
                .filter(|rel| !rel.external)
                .ok_or(Error::Edit(
                    "A worksheet relationship is missing or external.",
                ))?;
            let sheet = match relation.kind() {
                "worksheet" => {
                    let path = part_name(&package, &relation.target)
                        .ok_or(Error::Edit("A worksheet part is missing."))?;
                    if !seen.insert(opc::normalize(&path)) {
                        return Err(Error::Edit("Multiple worksheets share a single part."));
                    }
                    Some(path)
                }
                "chartsheet" | "dialogsheet" => None,
                _ => return Err(Error::UnsupportedEdit),
            };
            sheets.push(sheet);
        }
        let shared_strings = relations
            .list
            .iter()
            .find(|rel| rel.kind() == "sharedStrings" && !rel.external)
            .map(|rel| {
                part_name(&package, &rel.target).ok_or(Error::Edit("Shared strings are missing."))
            })
            .transpose()?;
        let styles = relations
            .list
            .iter()
            .find(|rel| rel.kind() == "styles" && !rel.external)
            .and_then(|rel| part_name(&package, &rel.target));
        let theme = relations
            .list
            .iter()
            .find(|rel| rel.kind() == "theme" && !rel.external)
            .and_then(|rel| part_name(&package, &rel.target));
        let named_ranges = book
            .child("x:definedNames")
            .into_iter()
            .flat_map(|names| names.children("x:definedName"))
            .filter_map(|entry| {
                let name = entry.attr("name")?;
                if matches!(entry.attr("hidden"), Some("1" | "true")) || name.starts_with("_xlnm.")
                {
                    return None;
                }
                let scope = match entry.attr("localSheetId") {
                    Some(index) => Some(index.parse::<usize>().ok()?),
                    None => None,
                };
                let expression = entry.deep_text();
                let reference = expression.trim().trim_start_matches('=');
                if !reference.contains('!') && scope.is_none() {
                    return None;
                }
                let (first_cell, height, width) =
                    formula::direct_reference(reference, scope.unwrap_or(0), &workbook.names)?;
                sheets.get(first_cell.0)?.as_ref()?;
                Some(session::NamedRange {
                    name: name.to_owned(),
                    scope,
                    first_cell,
                    last_cell: (
                        first_cell.0,
                        first_cell.1 + height as u32 - 1,
                        first_cell.2 + width as u32 - 1,
                    ),
                })
            })
            .collect();
        Ok(Self {
            date_1904: matches!(
                book.child("x:workbookPr").and_then(|e| e.attr("date1904")),
                Some("1" | "true")
            ),
            calculate_on_save: matches!(book.child("x:calcPr").and_then(|el| el.attr("calcOnSave")), Some("1" | "true")),
            calculation_options: session::CalculationOptions::read(&book),
            structure_locked: matches!(
                book.child("x:workbookProtection")
                    .and_then(|el| el.attr("lockStructure")),
                Some("1" | "true")
            ),
            read_only_recommended: matches!(
                book.child("x:fileSharing").and_then(|el| el.attr("readOnlyRecommended")),
                Some("1" | "true")
            ),
            main,
            extension,
            sheets,
            visibility,
            shared_strings,
            styles,
            theme,
            named_ranges,
            formula_names: formula_metadata::defined_names(&book),
            external_links,
            has_pivot_caches: book.child("x:pivotCaches").is_some(),
        })
    }

    fn save<'a>(
        &self,
        bytes: &[u8],
        mut changes: BTreeMap<usize, CellEdits>,
        styles: impl Iterator<Item = (StyleTarget, u32, Option<&'a CellStyle>, &'a CellStyle)>,
        layouts: &BTreeMap<usize, std::sync::Arc<style::SheetLayout>>,
        clipboard_columns: &BTreeMap<usize, BTreeMap<u32, u32>>,
        filter_colors: &[(bool, u32)],
        tab_colors: &BTreeMap<usize, Option<u32>>,
        visibility: &BTreeMap<usize, session::SheetVisibility>,
        added_sheets: &[String],
        renamed_sheets: &[(&str, &str)],
        order: Option<&session::SheetOrder>,
        refresh_formulas: bool,
        comment_parts: &comments::PartEdits,
        table_parts: impl Iterator<Item = (String, Vec<u8>)>,
        extra_sheet_edits: impl Fn(usize) -> bool,
        write_sheet_metadata: impl Fn(&mut El, usize) -> bool,
        inherits_column: impl Fn(formula::Address) -> bool,
        result: impl Fn(formula::Address) -> Option<formula::Scalar>,
    ) -> Result<Vec<u8>, Error> {
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        let mut replacements: BTreeMap<_, _> = table_parts.collect();
        let mut additions = BTreeMap::new();
        let mut recalculate = !replacements.is_empty();
        let mut formula_changed = false;
        let mut removed_shared_reference = false;
        let empty = CellEdits::new();
        let mut styles = styles.peekable();
        let mut column_styles = BTreeMap::<usize, BTreeMap<u32, u32>>::new();
        let mut new_styles = None;
        let dir = self.main.rsplit_once('/').map_or("", |(prefix, _)| prefix);
        if styles.peek().is_some() || !filter_colors.is_empty() {
            let root = if let Some(part) = &self.styles {
                let (original, canonical) = trees(&mut package, part)?;
                if !canonical.is("x:styleSheet") {
                    return Err(Error::Edit("Invalid workbook style table."));
                }
                original
            } else {
                let (book, _) = trees(&mut package, &self.main)?;
                let namespace = if book.prefix().is_empty() {
                    book.attr("xmlns")
                } else {
                    book.attr(&format!("xmlns:{}", book.prefix()))
                }.ok_or(Error::Edit("Workbook namespace is missing."))?;
                starter_styles(namespace)
            };
            let mut writer = StyleWriter::new(root);
            writer.add_filter_colors(filter_colors);
            for (target, id, base, style) in styles {
                let style_id = writer.apply(id, base.unwrap_or(&CellStyle::default()), style);
                match target {
                    StyleTarget::Cell((sheet, row, column)) => {
                        changes.entry(sheet).or_default().entry((row, column)).or_default().style = Some(style_id);
                    }
                    StyleTarget::Column(sheet, column) => {
                        column_styles.entry(sheet).or_default().insert(column, style_id);
                    }
                }
            }
            if let Some(part) = &self.styles {
                replacements.insert(opc::normalize(part), writer.finish());
            } else {
                for index in 0.. {
                    let name = if index == 0 { "styles.xml".to_owned() } else { format!("styles{index}.xml") };
                    let part = if dir.is_empty() { name.clone() } else { format!("{dir}/{name}") };
                    if package.canonical(&part).is_none() {
                        additions.insert(part.clone(), writer.finish());
                        new_styles = Some((name, part));
                        break;
                    }
                }
            }
        }
        for (&sheet, columns) in &column_styles {
            if let Some(edits) = changes.get_mut(&sheet) {
                for (&(row, column), edit) in edits {
                    if edit.style.is_none()
                        && !matches!(edit.value, None | Some(StoredValue::Blank))
                        && let Some(&id) = columns.get(&column)
                        && inherits_column((sheet, row, column))
                    {
                        edit.style = Some(id);
                    }
                }
            }
        }
        for (index, part) in self.sheets.iter().enumerate() {
            let Some(part) = part else {
                continue;
            };
            let layout = layouts.get(&index);
            let columns = column_styles.get(&index);
            let widths = clipboard_columns.get(&index);
            let tab_color = tab_colors.get(&index);
            let grid_changed = refresh_formulas || changes.contains_key(&index)
                || layout.is_some() || columns.is_some();
            if !grid_changed && widths.is_none() && tab_color.is_none() && renamed_sheets.is_empty() && !extra_sheet_edits(index) {
                continue;
            }
            let (mut original, canonical) = trees(&mut package, part)?;
            let mut changed = !renamed_sheets.is_empty()
                && sheet_names::rewrite_elements(&mut original, renamed_sheets);
            if grid_changed {
                let edits = changes.get(&index).unwrap_or(&empty);
                let outcome = grid::rewrite(
                    &mut original, &canonical, edits, refresh_formulas,
                    |(row, column)| {
                        let id = *columns?.get(&column)?;
                        inherits_column((index, row, column)).then_some(id)
                    },
                    |(row, column)| result((index, row, column)),
                )?;
                recalculate |= outcome.formulas;
                formula_changed |= outcome.formula_changed;
                removed_shared_reference |= outcome.removed_shared_reference;
                changed |= outcome.changed;
            }
            if let Some(layout) = layout {
                grid::write_merges(&mut original, &layout.merges);
            }
            if let Some(columns) = columns {
                grid::write_column_styles(&mut original, columns);
            }
            if let Some(widths) = widths {
                grid::write_column_widths(&mut original, widths);
                changed = true;
            }
            if let Some(&color) = tab_color {
                grid::write_tab_color(&mut original, color);
                changed = true;
            }
            changed |= write_sheet_metadata(&mut original, index);
            if changed || layout.is_some() || columns.is_some() {
                replacements.insert(opc::normalize(part), opc::encode_xml(&original));
            }
        }
        let reset_chain = formula_changed
            || changes
                .range(self.sheets.len()..)
                .flat_map(|(_, edits)| edits.values())
                .any(|edit| matches!(edit.value, Some(StoredValue::Formula(_))));
        let chain = if reset_chain {
            package
                .rels(&self.main)?
                .list
                .into_iter()
                .find(|rel| rel.kind() == "calcChain" && !rel.external)
                .map(|rel| rel.id)
        } else {
            None
        };
        let mut new_parts: Vec<(String, String, String)> = Vec::new();
        if !added_sheets.is_empty() || chain.is_some() || new_styles.is_some() {
            let rels_part = workbook_rels_path(&self.main);
            let rels_bytes = package
                .read(&rels_part)?
                .ok_or(Error::Edit("Workbook relationships are missing."))?;
            let (mut rels_xml, _) = opc::editable_xml(
                &rels_part,
                &rels_bytes,
                &Canonical::new(&[(
                    "pr",
                    "http://schemas.openxmlformats.org/package/2006/relationships",
                )]),
            )?;
            if let Some(chain) = &chain {
                // Calc chains are optional. Detach the old chain after a formula
                // edit so Excel rebuilds its dependency order on open.
                rels_xml
                    .children
                    .retain(|node| !matches!(node, Node::El(el) if el.attr("Id") == Some(chain)));
            }
            let mut used_ids: HashSet<String> = rels_xml
                .elements()
                .filter_map(|el| el.attr("Id").map(str::to_owned))
                .collect();
            let mut next_rel = used_ids.len() + 1;
            let mut next_id = || loop {
                let candidate = format!("rId{next_rel}");
                next_rel += 1;
                if used_ids.insert(candidate.clone()) {
                    break candidate;
                }
            };
            if let Some((name, _)) = &new_styles {
                if let Some(relation) = rels_xml.children.iter_mut().find_map(|node| match node {
                    Node::El(el) if el.is(Local("Relationship"))
                        && el.attr("Type").is_some_and(|kind| kind.ends_with("/styles"))
                        && el.attr("TargetMode") != Some("External") => Some(el),
                    _ => None,
                }) {
                    relation.set_attr("Target", name);
                } else {
                    let relationship_prefix = rels_xml.elements()
                        .filter_map(|element| element.attr("Type"))
                        .find_map(|kind| kind.strip_suffix("/worksheet"))
                        .unwrap_or("http://schemas.openxmlformats.org/officeDocument/2006/relationships");
                    let element = El::new(qualified(&rels_xml, "Relationship"))
                        .with_attr("Id", next_id())
                        .with_attr("Type", format!("{relationship_prefix}/styles"))
                        .with_attr("Target", name);
                    rels_xml.children.push(element.into());
                }
            }
            let mut next_sheet_file = self.sheets.len() + 1;
            for (offset, name) in added_sheets.iter().enumerate() {
                let sheet_index = self.sheets.len() + offset;
                let part_path = loop {
                    let candidate = if dir.is_empty() {
                        format!("worksheets/sheet{next_sheet_file}.xml")
                    } else {
                        format!("{dir}/worksheets/sheet{next_sheet_file}.xml")
                    };
                    next_sheet_file += 1;
                    if package.canonical(&candidate).is_none()
                        && !additions.contains_key(&candidate)
                    {
                        break candidate;
                    }
                };
                let rel_id = next_id();
                let rel_target = if dir.is_empty() {
                    part_path.clone()
                } else {
                    part_path
                        .strip_prefix(&format!("{dir}/"))
                        .unwrap_or(&part_path)
                        .to_owned()
                };
                let rel_el = El::new(qualified(&rels_xml, "Relationship"))
                    .with_attr("Id", &rel_id)
                    .with_attr(
                        "Type",
                        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet",
                    )
                    .with_attr("Target", &rel_target);
                rels_xml.children.push(rel_el.into());

                let mut sheet_xml = El::new("worksheet")
                    .with_attr(
                        "xmlns",
                        "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
                    )
                    .with_child(El::new("sheetData"));
                let edits = changes.get(&sheet_index).unwrap_or(&empty);
                if !edits.is_empty() {
                    let raw = opc::encode_xml(&sheet_xml);
                    let (mut orig, canon) = opc::editable_xml(&part_path, &raw, &NAMES)?;
                    let outcome = grid::rewrite(&mut orig, &canon, edits, refresh_formulas, |_| None, |(row, col)| {
                        result((sheet_index, row, col))
                    })?;
                    recalculate |= outcome.formulas;
                    sheet_xml = orig;
                }
                if let Some(layout) = layouts.get(&sheet_index) {
                    grid::write_merges(&mut sheet_xml, &layout.merges);
                }
                if let Some(columns) = column_styles.get(&sheet_index) {
                    grid::write_column_styles(&mut sheet_xml, columns);
                }
                if let Some(widths) = clipboard_columns.get(&sheet_index) {
                    grid::write_column_widths(&mut sheet_xml, widths);
                }
                if let Some(&color) = tab_colors.get(&sheet_index) {
                    grid::write_tab_color(&mut sheet_xml, color);
                }
                write_sheet_metadata(&mut sheet_xml, sheet_index);
                additions.insert(part_path.clone(), opc::encode_xml(&sheet_xml));
                new_parts.push((name.clone(), rel_id, part_path));
            }
            replacements.insert(opc::normalize(&rels_part), opc::encode_xml(&rels_xml));

            if (!new_parts.is_empty() || new_styles.is_some())
                && let Some(ct_bytes) = package.read("[Content_Types].xml")?
            {
                let (mut ct_xml, _) = opc::editable_xml(
                    "[Content_Types].xml",
                    &ct_bytes,
                    &Canonical::new(&[(
                        "ct",
                        "http://schemas.openxmlformats.org/package/2006/content-types",
                    )]),
                )?;
                let new_content = new_parts.iter().map(|(_, _, part)| {
                    (part, "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml")
                }).chain(new_styles.iter().map(|(_, part)| (part, STYLES_TYPE)));
                for (part_path, content_type) in new_content {
                    let part_name = format!("/{}", part_path.trim_start_matches('/'));
                    let over = El::new(qualified(&ct_xml, "Override"))
                        .with_attr("PartName", part_name)
                        .with_attr("ContentType", content_type);
                    ct_xml.children.push(over.into());
                }
                replacements.insert(
                    opc::normalize("[Content_Types].xml"),
                    opc::encode_xml(&ct_xml),
                );
            }
        }
        if recalculate || !new_parts.is_empty() || order.is_some() || !renamed_sheets.is_empty() || !visibility.is_empty() {
            let (mut book, canonical) = trees(&mut package, &self.main)?;
            if !renamed_sheets.is_empty() {
                if let Some(sheets) = book.elements_mut().find(|element| element.is(Local("sheets"))) {
                    for sheet in sheets.elements_mut().filter(|element| element.is(Local("sheet"))) {
                        if let Some((_, new)) = renamed_sheets.iter().find(|(old, _)| sheet.attr("name") == Some(*old)) {
                            sheet.set_attr("name", *new);
                        }
                    }
                }
                sheet_names::rewrite_elements(&mut book, renamed_sheets);
            }
            if !new_parts.is_empty() {
                append_workbook_sheets(&mut book, &canonical, &new_parts)?;
            }
            if !visibility.is_empty() {
                let sheets = book.elements_mut().find(|child| child.is(Local("sheets")))
                    .ok_or(Error::Edit("Workbook sheets list is missing."))?;
                for (index, sheet) in sheets.elements_mut().filter(|sheet| sheet.is(Local("sheet"))).enumerate() {
                    match visibility.get(&index) {
                        Some(session::SheetVisibility::Visible) => { sheet.remove_attr("state"); }
                        Some(session::SheetVisibility::Hidden) => { sheet.set_attr("state", "hidden"); }
                        Some(session::SheetVisibility::VeryHidden) => { sheet.set_attr("state", "veryHidden"); }
                        None => {}
                    }
                }
            }
            if let Some(order) = order {
                reorder_workbook_sheets(&mut book, &canonical, order)?;
            }
            if recalculate || order.is_some() || !renamed_sheets.is_empty() {
                mark_for_recalculation(&mut book, &canonical);
            }
            if !visibility.is_empty() {
                show_visible_sheet(&mut book);
            }
            replacements.insert(opc::normalize(&self.main), opc::encode_xml(&book));
        }
        if !renamed_sheets.is_empty()
            && let Some(types) = package.read_limited("[Content_Types].xml", 2 << 20)?
        {
            let types = opc::ContentTypes::parse(&types);
            let parts = package.names().into_iter().filter(|part| matches!(types.of(part),
                Some("application/vnd.openxmlformats-officedocument.drawingml.chart+xml"
                    | "application/vnd.openxmlformats-officedocument.drawing+xml"
                    | "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"
                    | "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml")
            )).map(str::to_owned).collect::<Vec<_>>();
            for part in parts {
                let key = opc::normalize(&part);
                let mut tree = if let Some(bytes) = replacements.get(&key) {
                    opc::editable_xml(&part, bytes, &NAMES)?.0
                } else {
                    trees(&mut package, &part)?.0
                };
                if sheet_names::rewrite_elements(&mut tree, renamed_sheets) {
                    replacements.insert(key, opc::encode_xml(&tree));
                }
            }
        }
        if removed_shared_reference {
            let part = self
                .shared_strings
                .as_deref()
                .ok_or(Error::Edit("Shared strings are missing."))?;
            let (mut strings, canonical) = trees(&mut package, part)?;
            if !canonical.is("x:sst") {
                return Err(Error::Edit("Invalid shared string table."));
            }
            if strings.remove_attr("count").is_some() {
                replacements.insert(opc::normalize(part), opc::encode_xml(&strings));
            }
        }
        comment_parts.write_to_package(&mut package, &mut replacements, &mut additions)?;
        let bytes =
            opc::rewrite_parts_with_additions(bytes, &PACKAGE_LIMITS, replacements, additions)?;
        if bytes.len() > MAX_WORKBOOK_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(bytes)
    }

    fn load_shared_strings(&self, package: &mut LazyPackage<'_>) -> Result<SharedStrings, Error> {
        let part = self
            .shared_strings
            .as_deref()
            .ok_or(Error::Edit("Shared strings are missing."))?;
        let root = package
            .read_xml(part, &options())?
            .filter(|root| root.is("x:sst"))
            .ok_or(Error::Edit("Invalid shared string table."))?;
        let indices = root
            .children
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                matches!(node, Node::El(item) if item.is("x:si")).then_some(index)
            })
            .collect();
        Ok(SharedStrings { root, indices })
    }

    fn read_value(
        &self,
        cell: &El,
        package: &mut LazyPackage<'_>,
        strings: &mut Option<SharedStrings>,
    ) -> Result<Option<String>, Error> {
        let raw = cell.child_text("x:v");
        match cell.attr("t") {
            Some("s") => {
                let index = raw
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or(Error::Edit("Invalid shared string index."))?;
                if strings.is_none() {
                    *strings = Some(self.load_shared_strings(package)?);
                }
                let item = strings
                    .as_ref()
                    .and_then(|strings| {
                        strings
                            .indices
                            .get(index)
                            .and_then(|&position| strings.root.children.get(position))
                    })
                    .and_then(|node| match node {
                        Node::El(item) => Some(item),
                        _ => None,
                    })
                    .ok_or(Error::Edit("Invalid shared string index."))?;
                Ok(Some(grid::rich_string(item)))
            }
            Some("inlineStr") => Ok(cell.child("x:is").map(grid::rich_string)),
            Some("b") => {
                Ok(raw.map(|value| if value == "1" { "TRUE" } else { "FALSE" }.to_owned()))
            }
            Some("str") => Ok(cell
                .child("x:v")
                .map(|_| grid::decode_text(raw.as_deref().unwrap_or_default()))),
            _ => Ok(raw.map(std::borrow::Cow::into_owned)),
        }
    }
}

fn options() -> Options<'static> {
    Options {
        doctype: Doctype::Reject,
        ..Options::canonical(&NAMES).strict()
    }
}

fn part_name(package: &LazyPackage<'_>, name: &str) -> Option<String> {
    package.canonical(name).or_else(|| {
        name.contains('%')
            .then(|| opc::percent_decode(name))
            .and_then(|decoded| package.canonical(&decoded))
    })
}

fn load_sheet(package: &mut LazyPackage<'_>, part: &str) -> Result<El, Error> {
    package
        .read_xml(part, &options())?
        .filter(|root| root.is("x:worksheet"))
        .ok_or(Error::Edit("Invalid worksheet XML."))
}

fn trees(package: &mut LazyPackage<'_>, part: &str) -> Result<(El, El), Error> {
    let bytes = package
        .read(part)?
        .ok_or(Error::Edit("A workbook part is missing."))?;
    Ok(opc::editable_xml(part, &bytes, &NAMES)?)
}

fn qualified(parent: &El, local: &str) -> String {
    if parent.prefix().is_empty() {
        local.to_owned()
    } else {
        format!("{}:{local}", parent.prefix())
    }
}

fn workbook_rels_path(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

fn show_visible_sheet(book: &mut El) {
    let Some(sheets) = book.child(Local("sheets")) else { return };
    let visible: Vec<_> = sheets.elements().filter(|el| el.is(Local("sheet")))
        .map(|sheet| !matches!(sheet.attr("state"), Some("hidden" | "veryHidden")))
        .collect();
    let Some(first) = visible.iter().position(|visible| *visible) else { return };
    let Some(views) = book.elements_mut().find(|el| el.is(Local("bookViews"))) else { return };
    for view in views.elements_mut().filter(|el| el.is(Local("workbookView"))) {
        for attr in ["activeTab", "firstSheet"] {
            let position = view.attr(attr).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            if visible.get(position) != Some(&true) {
                view.set_attr(attr, first.to_string());
            }
        }
    }
}

fn append_workbook_sheets(
    book: &mut El,
    canonical: &El,
    new_parts: &[(String, String, String)],
) -> Result<(), Error> {
    let sheets_idx = canonical
        .children
        .iter()
        .position(|node| matches!(node, Node::El(el) if el.is("x:sheets")))
        .ok_or(Error::Edit("Workbook sheets list is missing."))?;
    let Some(Node::El(sheets_el)) = book.children.get_mut(sheets_idx) else {
        return Err(Error::Edit("Workbook sheets list is missing."));
    };
    let mut max_sheet_id = 0u32;
    let mut rel_attr_name = "r:id".to_owned();
    for child in sheets_el.elements() {
        if let Some(id) = child.attr("sheetId").and_then(|v| v.parse::<u32>().ok()) {
            max_sheet_id = max_sheet_id.max(id);
        }
        for (k, _) in &child.attrs {
            if k.ends_with(":id") {
                rel_attr_name = k.clone();
            }
        }
    }
    let sheet_tag = qualified(sheets_el, "sheet");
    for (name, rel_id, _) in new_parts {
        max_sheet_id += 1;
        let el = El::new(&sheet_tag)
            .with_attr("name", name)
            .with_attr("sheetId", max_sheet_id)
            .with_attr(&rel_attr_name, rel_id);
        sheets_el.children.push(el.into());
    }
    Ok(())
}

fn reorder_workbook_sheets(
    book: &mut El,
    canonical: &El,
    order: &session::SheetOrder,
) -> Result<(), Error> {
    for (node, canonical) in book.children.iter_mut().zip(&canonical.children) {
        let (Node::El(node), Node::El(canonical)) = (node, canonical) else {
            continue;
        };
        match canonical.name.as_str() {
            "x:sheets" => {
                let mut slots: Vec<_> = node
                    .children
                    .iter_mut()
                    .filter(|child| matches!(child, Node::El(el) if el.is(Local("sheet"))))
                    .collect();
                if slots.len() != order.by_position.len() {
                    return Err(Error::Edit("Worksheet order does not match the workbook."));
                }
                let original: Vec<_> = slots.iter().map(|slot| (**slot).clone()).collect();
                for (slot, &sheet) in slots.iter_mut().zip(&order.by_position) {
                    **slot = original[sheet].clone();
                }
            }
            "x:definedNames" => {
                for child in &mut node.children {
                    if let Node::El(name) = child
                        && name.is(Local("definedName"))
                    {
                        remap_sheet_attribute(name, "localSheetId", None, &order.by_sheet);
                    }
                }
            }
            "x:bookViews" => {
                for child in &mut node.children {
                    if let Node::El(view) = child
                        && view.is(Local("workbookView"))
                    {
                        remap_sheet_attribute(view, "activeTab", Some("0"), &order.by_sheet);
                        remap_sheet_attribute(view, "firstSheet", None, &order.by_sheet);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn remap_sheet_attribute(el: &mut El, attribute: &str, default: Option<&str>, positions: &[usize]) {
    if let Some(sheet) = el
        .attr(attribute)
        .or(default)
        .and_then(|s| s.parse::<usize>().ok())
        && let Some(&position) = positions.get(sheet)
        && position != sheet
    {
        el.set_attr(attribute, position.to_string());
    }
}

fn mark_for_recalculation(book: &mut El, canonical: &El) {
    let mut index = canonical.children.len();
    for (position, node) in canonical.children.iter().enumerate() {
        let Node::El(node) = node else {
            continue;
        };
        match node.name.as_str() {
            "x:calcPr" => {
                if let Some(Node::El(settings)) = book.children.get_mut(position) {
                    settings.set_attr("fullCalcOnLoad", "1");
                    settings.set_attr("calcCompleted", "0");
                }
                return;
            }
            "x:oleSize"
            | "x:customWorkbookViews"
            | "x:pivotCaches"
            | "x:smartTagPr"
            | "x:smartTagTypes"
            | "x:webPublishing"
            | "x:fileRecoveryPr"
            | "x:webPublishObjects"
            | "x:extLst" => {
                index = position;
                break;
            }
            _ => {}
        }
    }
    let settings = El::new(qualified(book, "calcPr"))
        .with_attr("fullCalcOnLoad", "1")
        .with_attr("calcCompleted", "0");
    book.children.insert(index, settings.into());
}
