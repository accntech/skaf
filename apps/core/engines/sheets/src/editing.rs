use std::collections::{BTreeMap, HashSet};

use opc::{LazyPackage, Limits};
use xml_tree::{Canonical, Doctype, El, Node, Options};

use crate::{Error, MAX_WORKBOOK_BYTES, Workbook};

mod formula;
mod grid;
pub mod session;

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
type CellEdits = BTreeMap<Coord, StoredValue>;

struct SharedStrings {
    root: El,
    indices: Vec<usize>,
}

/// A literal cell value. Text is stored as text, including any leading '='.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellValue<'a> {
    Text(&'a str),
    Number(f64),
    Boolean(bool),
    Blank,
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
        }
    }

    fn text_bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            _ => 0,
        }
    }

    fn as_text(&self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text.clone()),
            Self::Number(n) => Some(n.to_string()),
            Self::Boolean(b) => Some(if *b { "TRUE" } else { "FALSE" }.to_owned()),
            Self::Blank => None,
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
    main: String,
    extension: &'static str,
    sheets: Vec<Option<String>>,
    shared_strings: Option<String>,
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
        Ok(Self {
            date_1904: matches!(
                book.child("x:workbookPr").and_then(|e| e.attr("date1904")),
                Some("1" | "true")
            ),
            main,
            extension,
            sheets,
            shared_strings,
        })
    }

    fn save(
        &self,
        bytes: &[u8],
        changes: &BTreeMap<usize, CellEdits>,
        result: impl Fn(formula::Address) -> Option<formula::Scalar>,
    ) -> Result<Vec<u8>, Error> {
        let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
        let mut replacements = BTreeMap::new();
        let mut recalculate = false;
        let mut removed_shared_reference = false;
        let empty = CellEdits::new();
        for (index, part) in self.sheets.iter().enumerate() {
            let Some(part) = part else {
                continue;
            };
            let (mut original, canonical) = trees(&mut package, part)?;
            let edits = changes.get(&index).unwrap_or(&empty);
            let outcome = grid::rewrite(&mut original, &canonical, edits, |(row, col)| {
                result((index, row, col))
            })?;
            recalculate |= outcome.formulas;
            removed_shared_reference |= outcome.removed_shared_reference;
            if outcome.changed {
                replacements.insert(opc::normalize(part), opc::encode_xml(&original));
            }
        }
        if recalculate {
            let (mut book, canonical) = trees(&mut package, &self.main)?;
            mark_for_recalculation(&mut book, &canonical);
            replacements.insert(opc::normalize(&self.main), opc::encode_xml(&book));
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
        let bytes = opc::rewrite_parts(bytes, &PACKAGE_LIMITS, replacements)?;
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
