//! Read Excel's embedded external workbook cache. Only internal OPC parts are
//! read. The path in an external relationship is a label for matching formulas.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use super::{formula::MAX_CELLS, grid, options};
use crate::Error;
use gridcraft_engine::{
    core::{CellError, CellRef, Value},
    formula::{
        Expr, SheetSel,
        lexer::{Tok, tokenize},
    },
    model::{Cell, Sheet, StyleId, Workbook},
};
use opc::{LazyPackage, Rels};
use xml_tree::{El, Local};

pub(super) const CACHE_EXTENSION: &str = "urn:skaf:spreadsheet:complete-external-cache:v1";

#[derive(Debug, Default)]
pub(super) struct ExternalLinks {
    sheets: Vec<Arc<Sheet>>,
    reference_count: usize,
    pub(super) targets: BTreeMap<usize, (String, String)>,
    definitions: BTreeMap<(String, String), Expr>,
    complete: BTreeSet<String>,
    refreshed_sheets: BTreeMap<String, BTreeSet<String>>,
    files: BTreeMap<String, Option<usize>>,
}

pub(in crate::editing) fn is_external(name: &str) -> bool {
    name.starts_with('[') && name.contains(']')
}

impl ExternalLinks {
    pub(super) fn read(
        package: &mut LazyPackage<'_>,
        book: &El,
        rels: &Rels,
    ) -> Result<Self, Error> {
        let mut links = Self::default();
        let Some(list) = book.child("x:externalReferences") else {
            return Ok(links);
        };
        links.reference_count = list.children("x:externalReference").count();
        let mut bytes_left = 32 << 20;
        let mut cells_left = 4 * MAX_CELLS;
        for (index, item) in list.children("x:externalReference").take(256).enumerate() {
            let Some(rel) = item
                .attr("r:id")
                .and_then(|id| rels.by_id(id))
                .filter(|r| r.kind() == "externalLink" && !r.external)
            else {
                continue;
            };
            let Ok(Some(bytes)) = package.read_limited(&rel.target, bytes_left) else {
                continue;
            };
            bytes_left -= bytes.len() as u64;
            let Ok(root) = options().parse(&bytes) else {
                continue;
            };
            let Some(book) = root
                .child("x:externalBook")
                .filter(|_| root.is("x:externalLink"))
            else {
                continue;
            };
            let link_rels = package.rels(&rel.target).unwrap_or_default();
            let target = book
                .attr("r:id")
                .and_then(|id| link_rels.by_id(id))
                .filter(|r| r.external && r.kind() == "externalLinkPath")
                .map(|r| &r.target_raw);
            if let Some(target) = target {
                links
                    .targets
                    .insert(index + 1, (rel.target.clone(), target.clone()));
            }
            let filename = target
                .and_then(|r| r.split(['?', '#']).next())
                .and_then(|path| path.rsplit(['/', '\\']).next())
                .map(opc::percent_decode)
                .filter(|file| {
                    !file.is_empty() && !file.contains(['[', ']']) && file.parse::<usize>().is_err()
                });
            if let Some(filename) = &filename {
                links
                    .files
                    .entry(filename.to_lowercase())
                    .and_modify(|id| *id = None)
                    .or_insert(Some(index + 1));
            }
            let names: Vec<_> = book
                .child("x:sheetNames")
                .into_iter()
                .flat_map(|names| names.children("x:sheetName"))
                .map(|sheet| sheet.attr("val"))
                .collect();
            let prefix = (index + 1).to_string();
            if let Some(entries) = book.child("x:definedNames") {
                for def in entries.children("x:definedName") {
                    let (Some(name), Some(reference)) = (def.attr("name"), def.attr("refersTo"))
                    else {
                        continue;
                    };
                    let scope = match def.attr("sheetId") {
                        Some(id) => {
                            let Some(name) = id
                                .parse::<usize>()
                                .ok()
                                .and_then(|id| names.get(id))
                                .copied()
                                .flatten()
                            else {
                                continue;
                            };
                            Some(name)
                        }
                        None => None,
                    };
                    if let Some(expr) = linked_definition(reference, &prefix, scope) {
                        let key = format!("[{prefix}]{}", scope.unwrap_or_default()).to_lowercase();
                        links.definitions.insert((key, name.to_lowercase()), expr);
                    }
                }
            }
            let refresh = root
                .child("x:extLst")
                .into_iter()
                .flat_map(|list| list.children("x:ext"))
                .filter(|ext| ext.attr("uri") == Some(CACHE_EXTENSION))
                .find_map(|ext| ext.child(Local("completeSheets")));
            if refresh.is_some() {
                links.refreshed_sheets.insert(
                    format!("[{prefix}]"),
                    names.iter().flatten().map(|s| s.to_lowercase()).collect(),
                );
            }
            let complete: BTreeSet<usize> = refresh
                .into_iter()
                .flat_map(|list| list.children(Local("sheet")))
                .filter_map(|s| s.attr("id")?.parse().ok())
                .collect();
            let by_id: BTreeMap<usize, &El> = book
                .child("x:sheetDataSet")
                .into_iter()
                .flat_map(|data| data.children("x:sheetData"))
                .filter_map(|entry| Some((entry.attr("sheetId")?.parse().ok()?, entry)))
                .collect();
            for (id, sheet_name) in names.iter().enumerate() {
                let Some(sheet_name) = sheet_name else {
                    continue;
                };
                if sheet_name.contains(['[', ']']) || links.sheets.len() >= 4096 {
                    continue;
                }
                let mut sheet = Sheet::new(format!("[{prefix}]{sheet_name}"));
                let Some(entry) = by_id
                    .get(&id)
                    .filter(|entry| !matches!(entry.attr("refreshError"), Some("true" | "1")))
                else {
                    links.sheets.push(Arc::new(sheet));
                    continue;
                };
                let mut all_read = complete.contains(&id);
                for row in entry.children("x:row") {
                    for cached in row.children("x:cell") {
                        if cells_left == 0 {
                            all_read = false;
                            break;
                        }
                        cells_left -= 1;
                        let Some((r, c)) = cached.attr("r").and_then(|r| grid::cell_ref(r).ok())
                        else {
                            continue;
                        };
                        let Some(value) = cell_value(cached) else {
                            all_read = false;
                            continue;
                        };
                        // An explicitly cached blank must remain distinguishable from a
                        // cell whose value wasn't saved in the external link part.
                        let cell = if value == Value::Empty {
                            Cell::styled(value, StyleId(1))
                        } else {
                            Cell::value(value)
                        };
                        sheet.cells.set(CellRef::new(r, c), cell);
                    }
                }
                if all_read {
                    links.complete.insert(sheet.name.to_lowercase());
                }
                links.sheets.push(Arc::new(sheet));
            }
        }
        Ok(links)
    }

    pub(super) fn reference_count(&self) -> usize {
        self.reference_count
    }

    pub(super) fn complete_sheet(&self, name: &str) -> bool {
        self.complete.contains(&name.to_lowercase())
    }

    fn prefix(&self, file: &str) -> Option<String> {
        if let Ok(index) = file.parse::<usize>() {
            Some(index.to_string())
        } else {
            self.files
                .get(&file.to_lowercase())?
                .map(|id| id.to_string())
        }
    }

    fn canonical_sheet(&self, name: &str) -> Option<String> {
        let (file, sheet) = name.strip_prefix('[')?.split_once(']')?;
        Some(format!("[{}]{sheet}", self.prefix(file)?))
    }

    fn deleted_sheet(&self, qualified: &str) -> bool {
        let Some((file, sheet)) = qualified.split_once(']') else {
            return false;
        };
        !sheet.is_empty()
            && self
                .refreshed_sheets
                .get(&format!("{file}]"))
                .is_some_and(|names| !names.contains(&sheet.to_lowercase()))
    }

    fn resolve(&self, expr: Expr) -> Option<Expr> {
        let mut available = true;
        let expr = expr.map(&mut |mut node| {
            match &mut node {
                Expr::Ref(r) => match &mut r.sheet {
                    SheetSel::Named(s) if is_external(s) => match self.canonical_sheet(s) {
                        Some(canonical) if self.deleted_sheet(&canonical) => {
                            return Expr::Error(CellError::Ref);
                        }
                        Some(canonical) => *s = canonical,
                        None => available = false,
                    },
                    SheetSel::Span(first, last) if is_external(first) => {
                        if let Some(canonical) = self.canonical_sheet(first) {
                            let prefix = canonical.split_once(']').unwrap().0;
                            if is_external(last) {
                                match self.canonical_sheet(last).filter(|end| {
                                    end.split_once(']').map(|(p, _)| p) == Some(prefix)
                                }) {
                                    Some(end) => *last = end,
                                    None => available = false,
                                }
                            } else {
                                *last = format!("{prefix}]{last}");
                            }
                            if self.deleted_sheet(&canonical) || self.deleted_sheet(last) {
                                return Expr::Error(CellError::Ref);
                            }
                            *first = canonical;
                        } else {
                            available = false;
                        }
                    }
                    _ => {}
                },
                Expr::Name(n) => {
                    if let Some((scope, name)) = n.rsplit_once('!') {
                        let canonical = self.canonical_sheet(scope).or_else(|| {
                            self.files
                                .get(&scope.to_lowercase())
                                .and_then(|idx| idx.map(|id| format!("[{id}]")))
                        });
                        if let Some(scope) = canonical {
                            if self.deleted_sheet(&scope) {
                                return Expr::Error(CellError::Ref);
                            }
                            let name = name.to_lowercase();
                            let global = format!("{}]", scope.split_once(']').unwrap().0);
                            let refreshed = self.refreshed_sheets.contains_key(&global);
                            match self
                                .definitions
                                .get(&(scope.to_lowercase(), name.clone()))
                                .or_else(|| self.definitions.get(&(global, name)))
                            {
                                Some(value) => return value.clone(),
                                None if refreshed => return Expr::Error(CellError::Name),
                                None => available = false,
                            }
                        } else if is_external(scope) {
                            available = false;
                        }
                    }
                }
                _ => {}
            }
            node
        });
        available.then_some(expr)
    }

    pub(super) fn append_to(&self, workbook: &mut Workbook) {
        if self.targets.is_empty() && self.sheets.is_empty() {
            return;
        }
        let visible_count = workbook.sheets.len();
        for name in &mut workbook.names {
            let source = normalize_source(&name.formula);
            if let Ok(expr) = gridcraft_engine::formula::parse_name(&source)
                && let Some(expr) = self.resolve(expr)
            {
                name.formula =
                    gridcraft_engine::formula::print(&with_sheet_count(expr, visible_count));
            }
        }
        workbook.sheets.extend(self.sheets.iter().cloned());
    }

    /// An XLSX formula identifies an external workbook by its one-based
    /// position in the workbook's externalReferences table.
    pub(super) fn file_spelling<'a>(&self, source: &'a str) -> Cow<'a, str> {
        if self.reference_count == 0 || !source.contains('!') {
            return source.into();
        }
        let normalized = normalize_source(source);
        let Ok(tokens) = tokenize(&normalized) else {
            return normalized;
        };
        let mut output = String::new();
        let mut cursor = 0;
        for token in tokens {
            let Tok::Sheet(sheet, last) = token.tok else {
                continue;
            };
            let qualified = is_external(&sheet);
            let (file, sheet) = sheet
                .strip_prefix('[')
                .and_then(|s| s.split_once(']'))
                .unwrap_or((&sheet, ""));
            let sheet = match last {
                Some(last) => format!(
                    "{sheet}:{}",
                    last.strip_prefix(&format!("[{file}]")).unwrap_or(&last)
                ),
                None => sheet.to_owned(),
            };
            let index = if qualified {
                self.prefix(file)
            } else {
                self.files
                    .get(&file.to_lowercase())
                    .and_then(|index| index.map(|id| id.to_string()))
            };
            let Some(index) = index else {
                continue;
            };
            output.push_str(&normalized[cursor..token.start]);
            if sheet.is_empty() {
                output.push_str(&format!("[{index}]!"));
            } else {
                output.push_str(&format!("'[{index}]{}'!", sheet.replace('\'', "''")));
            }
            cursor = token.end;
        }
        if cursor == 0 {
            return normalized;
        }
        output.push_str(&normalized[cursor..]);
        output.into()
    }
}

fn cell_value(cell: &El) -> Option<Value> {
    let v = cell.child_text("x:v");
    match cell.attr("t").unwrap_or("n") {
        "n" if v.is_none() => Some(Value::Empty),
        "n" => Some(Value::Number(
            v?.parse::<f64>().ok().filter(|n| n.is_finite())?,
        )),
        "b" => match v?.as_ref() {
            "0" | "false" => Some(Value::Bool(false)),
            "1" | "true" => Some(Value::Bool(true)),
            _ => None,
        },
        "str" => Some(Value::from(grid::decode_text(
            v.as_deref().unwrap_or_default(),
        ))),
        "e" => Some(Value::Error(CellError::parse(&v?)?)),
        "nil" => Some(Value::Empty),
        _ => None,
    }
}

/// Excel stores unquoted references as [1]Data!B2, which the general formula
/// lexer sees as an adjacent bracket expression and sheet token.
pub(in crate::editing) fn normalize_source(source: &str) -> Cow<'_, str> {
    if !source.contains('[') || !source.contains('!') {
        return source.into();
    }
    let quoted = quote_book_names(source);
    let Ok(tokens) = tokenize(&quoted) else {
        return quoted;
    };
    let source = quoted.as_ref();
    let mut output = String::new();
    let mut cursor = 0;
    for pair in tokens.windows(2) {
        let (Tok::Struct(book), Tok::Sheet(sheet, end)) = (&pair[0].tok, &pair[1].tok) else {
            continue;
        };
        if pair[0].end != pair[1].start || book.is_empty() || book.contains(['[', ']']) {
            continue;
        }
        output.push_str(&source[cursor..pair[0].start]);
        output.push('\'');
        let sheet = end
            .as_ref()
            .map_or_else(|| sheet.to_owned(), |end| format!("{sheet}:{end}"));
        output.push_str(&format!("[{book}]{sheet}").replace('\'', "''"));
        output.push_str("'!");
        cursor = pair[1].end;
    }
    if cursor == 0 {
        return quoted;
    }
    output.push_str(&source[cursor..]);
    output.into()
}

// The general lexer understands quoted sheet tokens, including a workbook-only qualifier.
fn quote_book_names(source: &str) -> Cow<'_, str> {
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut out = String::new();
    let mut start = 0;
    while i < bytes.len() {
        match bytes[i] {
            quote @ (b'\'' | b'"') => {
                let opening = i;
                i += 1;
                while i < bytes.len() {
                    let c = bytes[i];
                    i += 1;
                    if c == quote {
                        if bytes.get(i) == Some(&quote) {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                }
                // Excel's display spelling may include a directory in the qualifier.
                // Match only a known workbook alias. Opening the formula never opens that path.
                if quote == b'\'' && bytes.get(i) == Some(&b'!') {
                    let qualifier = &source[opening + 1..i - 1];
                    if let Some((_, file)) = qualifier.rsplit_once(['/', '\\'])
                        && file.starts_with('[')
                        && file.contains(']')
                    {
                        out.push_str(&source[start..=opening]);
                        out.push_str(file);
                        out.push('\'');
                        start = i;
                    }
                }
            }
            b'[' => {
                let Some(end) = source[i + 1..].find(']').map(|n| i + 1 + n) else {
                    break;
                };
                if bytes.get(end + 1) == Some(&b'!') && !source[i + 1..end].contains('[') {
                    out.push_str(&source[start..i]);
                    out.push('\'');
                    out.push_str(&source[i..=end].replace('\'', "''"));
                    out.push('\'');
                    start = end + 1;
                }
                i = end + 1;
            }
            _ => i += 1,
        }
    }
    if start == 0 {
        return source.into();
    }
    out.push_str(&source[start..]);
    out.into()
}

/// The OOXML grammar requires a workbook-only name prefix to be written as `[1]!`.
pub(super) fn file_book_names(source: String) -> String {
    if !source.contains("]'!") {
        return source;
    }
    let Ok(tokens) = tokenize(&source) else {
        return source;
    };
    let mut result = String::new();
    let mut cursor = 0;
    for token in tokens {
        if let Tok::Sheet(sheet, None) = token.tok
            && let Some(index) = sheet
                .strip_prefix('[')
                .and_then(|text| text.strip_suffix(']'))
            && index.parse::<usize>().is_ok()
        {
            result.push_str(&source[cursor..token.start]);
            result.push_str(&sheet);
            result.push('!');
            cursor = token.end;
        }
    }
    if cursor == 0 {
        return source;
    }
    result.push_str(&source[cursor..]);
    result
}

/// External defined names store constants or references to their supporting workbook.
pub(super) fn linked_definition(source: &str, file: &str, scope: Option<&str>) -> Option<Expr> {
    let expr =
        gridcraft_engine::formula::parse_name(&normalize_source(source.trim_start_matches('=')))
            .ok()?;
    let qualify = |sheet: &str| {
        let sheet = sheet.strip_prefix("[0]").unwrap_or(sheet);
        (!sheet.contains(['[', ']'])).then(|| format!("[{file}]{sheet}"))
    };
    match expr {
        Expr::Number(_) | Expr::Text(_) | Expr::Bool(_) | Expr::Error(_) | Expr::Array(_) => {
            Some(expr)
        }
        Expr::Ref(mut r) => {
            r.sheet = match r.sheet {
                SheetSel::Current => SheetSel::Named(qualify(scope?)?),
                SheetSel::Named(name) => SheetSel::Named(qualify(&name)?),
                SheetSel::Span(a, b) => SheetSel::Span(qualify(&a)?, qualify(&b)?),
            };
            Some(Expr::Ref(r))
        }
        _ => None,
    }
}

/// Keep calculations unavailable when a workbook did not store the referenced
/// cells. The sheet count seen by worksheet functions excludes cached link data.
pub(in crate::editing) fn prepare<'a>(
    expr: &'a Expr,
    workbook: &Workbook,
    links: &ExternalLinks,
) -> Option<Cow<'a, Expr>> {
    let mut transformed = false;
    expr.walk(&mut |n| match n {
        Expr::Name(name) if name.contains('!') => transformed = true,
        Expr::Ref(r) if matches!(&r.sheet, SheetSel::Span(a,_) | SheetSel::Named(a) if is_external(a)) => transformed = true,
        _ => {}
    });
    let expr = if transformed {
        Cow::Owned(links.resolve(expr.clone())?)
    } else {
        Cow::Borrowed(expr)
    };
    let mut available = true;
    let mut counts_sheets = false;
    expr.walk(&mut |node| match node {
        Expr::Ref(r)
            if let SheetSel::Named(name) = &r.sheet
                && is_external(name) =>
        {
            // The host checks each cached value when the evaluator actually
            // reads it. An unused IF branch may refer to an uncached cell.
            available &= workbook.sheet_index(name).is_some();
        }
        Expr::Ref(r)
            if let SheetSel::Span(a, b) = &r.sheet
                && is_external(a) =>
        {
            available &= workbook.sheet_index(a).is_some() && workbook.sheet_index(b).is_some();
        }
        Expr::Call(f, args) if f == "SHEETS" && args.is_empty() => counts_sheets = true,
        _ => {}
    });
    if !available {
        return None;
    }
    if counts_sheets && workbook.sheets.last().is_some_and(|s| is_external(&s.name)) {
        let count = workbook
            .sheets
            .iter()
            .take_while(|s| !is_external(&s.name))
            .count();
        Some(Cow::Owned(with_sheet_count(expr.into_owned(), count)))
    } else {
        Some(expr)
    }
}

fn with_sheet_count(expr: Expr, count: usize) -> Expr {
    expr.map(&mut |node| match node {
        Expr::Call(f, args) if f == "SHEETS" && args.is_empty() => Expr::Number(count as f64),
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CellValue, WorkbookSession};
    use opc::{PackageOut, RelsOut};

    fn book_with_cache() -> Result<Vec<u8>, Error> {
        const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let mut out = PackageOut::default();
        let mut root = RelsOut::default();
        root.add("officeDocument", "xl/workbook.xml", false);
        out.rels("", &root);
        let mut workbook = RelsOut::default();
        let ws = workbook.add("worksheet", "worksheets/sheet1.xml", false);
        let ext = workbook.add("externalLink", "externalLinks/book1.xml", false);
        out.rels("xl/workbook.xml", &workbook);
        let mut links = RelsOut::default();
        let remote = links.add(
            "externalLinkPath",
            "file:///never/fetched/Budget.xlsx",
            true,
        );
        out.rels("xl/externalLinks/book1.xml", &links);
        out.xml_part("xl/workbook.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
            format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{R}"><sheets><sheet name="Home" sheetId="1" r:id="{ws}"/></sheets><externalReferences><externalReference r:id="{ext}"/></externalReferences></workbook>"#).into_bytes());
        out.xml_part("xl/externalLinks/book1.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml",
            format!(r#"<externalLink xmlns="{MAIN}" xmlns:r="{R}"><externalBook r:id="{remote}"><sheetNames><sheetName val="Data"/></sheetNames><sheetDataSet><sheetData sheetId="0"><row r="1"><cell r="A1"><v>3</v></cell><cell r="B1" t="str"><v>forecast</v></cell></row><row r="2"><cell r="A2"><v>5</v></cell></row></sheetData></sheetDataSet></externalBook></externalLink>"#).into_bytes());
        out.xml_part("xl/worksheets/sheet1.xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml",
            format!(r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><f>SUM([1]Data!A1:A2)</f><v>99</v></c><c r="B1"><f>[1]Data!C3</f><v>42</v></c></row></sheetData></worksheet>"#).into_bytes());
        Ok(out.finish()?)
    }

    #[test]
    fn reads_linked_cells_ranges_and_file_alias_only_from_the_embedded_cache() -> Result<(), Error>
    {
        let input = book_with_cache()?;
        let mut book = WorkbookSession::open(input.into())?;
        assert_eq!(book.sheet_names(), ["Home"]);
        assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "8");
        assert_eq!(book.cell(0, 0, 1)?.value.unwrap().text, "42");
        book.edit_cell(
            0,
            1,
            0,
            CellValue::Formula(r#"CONCAT('[Budget.xlsx]Data'!B1," ",SHEETS())"#),
        )?;
        assert_eq!(book.cell(0, 1, 0)?.value.unwrap().text, "forecast 1");
        book.edit_cell(0, 2, 0, CellValue::Formula("IF(FALSE,[1]Data!C3,19)"))?;
        assert_eq!(book.cell(0, 2, 0)?.value.unwrap().text, "19");
        let saved = book.save_bytes()?;
        let mut package = LazyPackage::open(&saved, &crate::editing::PACKAGE_LIMITS)?;
        let sheet = package
            .read_xml("xl/worksheets/sheet1.xml", &options())?
            .unwrap();
        let formula = sheet
            .child("x:sheetData")
            .unwrap()
            .children("x:row")
            .nth(1)
            .unwrap()
            .child("x:c")
            .unwrap()
            .child_text("x:f")
            .unwrap();
        assert!(
            formula.contains("[1]Data") && !formula.contains("Budget.xlsx"),
            "{formula}"
        );
        assert!(package.read("xl/externalLinks/book1.xml")?.is_some());
        assert!(package.rels("xl/externalLinks/book1.xml")?.list[0].external);
        let reopened = WorkbookSession::open(saved.into())?;
        assert_eq!(reopened.cell(0, 1, 0)?.value.unwrap().text, "forecast 1");
        Ok(())
    }

    #[test]
    fn explicit_refresh_reads_local_values_and_names_and_survives_reopening() -> Result<(), Error> {
        let mut input = WorkbookSession::open(crate::new_workbook()?.into())?;
        input.rename_sheet(0, "Data")?;
        input.edit_cell(0, 0, 0, CellValue::Number(13.))?;
        input.add_sheet()?;
        input.rename_sheet(1, "Last")?;
        input.edit_cell(1, 0, 0, CellValue::Number(7.))?;
        let bytes = input.save_bytes()?;
        let mut package = LazyPackage::open(&bytes, &crate::editing::PACKAGE_LIMITS)?;
        let main = package
            .rels("")?
            .list
            .into_iter()
            .find(|r| r.kind() == "officeDocument")
            .unwrap()
            .target;
        let (mut xml, _) = crate::editing::trees(&mut package, &main)?;
        let mut defined = El::new(crate::editing::qualified(&xml, "definedNames"));
        for (name, local, formula) in [
            ("BudgetTotal", None, "Data!$A$1"),
            ("ScopedTotal", Some(1), "Last!$A$1"),
        ] {
            let mut entry = El::new(crate::editing::qualified(&xml, "definedName"))
                .with_attr("name", name)
                .with_text(formula);
            if let Some(local) = local {
                entry.set_attr("localSheetId", local);
            }
            defined.push(entry);
        }
        let pos = xml
            .children
            .iter()
            .position(|n| matches!(n, xml_tree::Node::El(el) if el.is(Local("sheets"))))
            .unwrap();
        xml.children.insert(pos + 1, defined.into());
        let bytes = opc::rewrite_parts(
            &bytes,
            &crate::editing::PACKAGE_LIMITS,
            BTreeMap::from([(opc::normalize(&main), opc::encode_xml(&xml))]),
        )?;
        let path = std::env::temp_dir().join(format!("skaf-linked-{}.xlsx", uuid::Uuid::new_v4()));
        std::fs::write(&path, &bytes).unwrap();
        let mut dest = WorkbookSession::open(book_with_cache()?.into())?;
        assert_eq!(dest.external_workbooks()[0].index, 1);
        assert!(
            dest.refresh_external_workbook(
                1,
                std::path::Path::new("https://example.invalid/Budget.xlsx")
            )
            .is_err()
        );
        let before = std::fs::read(&path).unwrap();
        let previous = dest.clone();
        assert!(dest.refresh_external_workbook(1, &path)?);
        assert!(!dest.refresh_external_workbook(1, &path)?);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_file(path).unwrap();
        assert_eq!(previous.cell(0, 0, 0)?.value.unwrap().text, "8");
        for (row, formula, text) in [
            (2, "SUM([1]Data:Last!A1)", "20"),
            (3, "SUM('[Budget.xlsx]Data:Last'!A1)", "20"),
            (4, "[1]!BudgetTotal", "13"),
            (5, "Budget.xlsx!BudgetTotal", "13"),
            (6, "'[Budget.xlsx]Last'!ScopedTotal", "7"),
            (7, "SUM([1]Data!A:A)", "13"),
            (8, "ISBLANK([1]Last!Z99)", "TRUE"),
            (9, "LET(amount,[1]!BudgetTotal,amount+7)", "20"),
            (11, "[1]Removed!A1", "#REF!"),
            (12, "[1]!RemovedName", "#NAME?"),
            (
                10,
                r"SUM('C:\Financial files\[Budget.xlsx]Data:Last'!A1)",
                "20",
            ),
        ] {
            dest.edit_cell(0, row, 0, CellValue::Formula(formula))?;
            assert_eq!(
                dest.cell(0, row, 0)?.value.map(|v| v.text),
                Some(text.to_owned()),
                "{formula}"
            );
        }
        assert_eq!(dest.cell(0, 0, 0)?.value.unwrap().text, "13");
        dest.create_threaded_comment(0, 0, 3, "Original")?;
        dest.edit_cell_comment(0, 0, 3, "Revised root")?;
        dest.reply_to_cell_comment(0, 0, 3, "Reply")?;
        let saved = dest.save_bytes()?;
        if let Some(folder) = std::env::var_os("SKAF_SHEETS_INTEROP_CAPTURE") {
            let folder = std::path::PathBuf::from(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("linked-threaded.xlsx"), &saved).unwrap();
        }
        let reopened = WorkbookSession::open(saved.into())?;
        assert_eq!(reopened.cell(0, 9, 0)?.value.unwrap().text, "20");
        let comment = reopened.cell_comment_thread(0, 0, 3).unwrap();
        assert!(comment.is_thread() && comment.root.timestamp.is_some());
        assert_eq!(comment.root.text, "Revised root");
        assert_eq!(comment.replies[0].text, "Reply");
        assert_eq!(reopened.cell(0, 3, 0)?.value.unwrap().text, "20");
        assert_eq!(reopened.cell(0, 5, 0)?.value.unwrap().text, "13");
        Ok(())
    }

    #[test]
    fn quoting_an_external_index_preserves_literals_and_table_column_names() {
        let source = r#"CONCAT("[1]Data!A1",Table[Column],[1]Data!A1)"#;
        assert_eq!(
            normalize_source(source),
            r#"CONCAT("[1]Data!A1",Table[Column],'[1]Data'!A1)"#
        );
    }
}
