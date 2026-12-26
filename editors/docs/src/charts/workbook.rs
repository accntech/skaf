//! Edit the referenced cells in place. Never rebuild an imported workbook from the plotted values.
use super::*;
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
};
use xml::{apply, attr, child, escape, parse, qualified};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(PartialEq, Eq, PartialOrd, Ord, Debug, Clone)]
pub(super) struct Key {
    sheet: String,
    row: u32,
    col: u32,
}
#[derive(Clone, PartialEq)]
pub(super) struct Value {
    pub text: String,
    pub numeric: bool,
}
pub(super) type Changes = BTreeMap<Key, Value>;

struct Sheet {
    path: String,
    xml: String,
    cells: BTreeMap<(u32, u32), String>,
}
pub(super) struct Book {
    sheets: BTreeMap<String, Sheet>,
}

fn address(s: &str) -> Result<(u32, u32)> {
    let s = s.replace('$', "");
    let idx = s
        .find(|c: char| c.is_ascii_digit())
        .context("Invalid cell")?;
    ensure!(
        (1..=3).contains(&idx) && s[..idx].bytes().all(|b| b.is_ascii_alphabetic()),
        "Invalid column"
    );
    let col = s[..idx].bytes().fold(0u32, |n, b| {
        n * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1)
    });
    let row = s[idx..].parse::<u32>()?;
    ensure!(
        (1..=1048576).contains(&row) && col <= 16384,
        "Cell outside worksheet"
    );
    Ok((row, col))
}

fn cell_name(row: u32, mut col: u32) -> String {
    let mut s = String::new();
    while col != 0 {
        col -= 1;
        s.insert(0, (b'A' + (col % 26) as u8) as char);
        col /= 26;
    }
    format!("{s}{row}")
}

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;
fn read(zip: &mut Archive<'_>, name: &str) -> Result<String> {
    let file = zip.by_name(name)?;
    let size = file.size();
    ensure!(size <= 16 * 1024 * 1024, "Excel part too large");
    let mut xml = String::new();
    file.take(size + 1).read_to_string(&mut xml)?;
    ensure!(size == xml.len() as u64, "Invalid Excel part");
    Ok(xml)
}
fn target(rels: &str, id: &str, folder: &str) -> Result<String> {
    let tree = parse(rels)?;
    let node = tree
        .root_element()
        .children()
        .find(|n| n.attribute("Id") == Some(id))
        .context("No relationship")?;
    ensure!(
        node.attribute("TargetMode") != Some("External"),
        "External worksheet"
    );
    let path = node.attribute("Target").context("No target")?;
    let mut result = if path.starts_with('/') {
        vec![]
    } else {
        folder.split('/').collect::<Vec<_>>()
    };
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                result.pop().context("Invalid path")?;
            }
            _ => result.push(part),
        }
    }
    Ok(result.join("/"))
}
fn text(n: roxmltree::Node<'_, '_>) -> String {
    n.descendants()
        .filter(|p| p.has_tag_name("t") && !p.parent().is_some_and(|x| x.has_tag_name("rPh")))
        .filter_map(|p| p.text())
        .collect()
}

impl Book {
    pub(super) fn open(bytes: &[u8]) -> Result<Self> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        ensure!(
            zip.len() <= 2048 && bytes.len() <= 32 * 1024 * 1024,
            "Workbook too large"
        );
        let mut budget = 64 * 1024 * 1024u64;
        for i in 0..zip.len() {
            let part = zip.by_index(i)?;
            budget = budget
                .checked_sub(part.size())
                .context("Workbook too large")?;
            let name = part.name()?.to_ascii_lowercase();
            ensure!(
                !name.starts_with("_xmlsignatures/") && !name.contains("vbaproject"),
                "Signed or macro workbook"
            );
        }
        let shared = if zip
            .file_names()
            .any(|n| n.is_ok_and(|s| s == "xl/sharedStrings.xml"))
        {
            let data = read(&mut zip, "xl/sharedStrings.xml")?;
            parse(&data)?
                .root_element()
                .children()
                .filter(|n| n.has_tag_name("si"))
                .map(text)
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        let wb = read(&mut zip, "xl/workbook.xml")?;
        let rels = read(&mut zip, "xl/_rels/workbook.xml.rels")?;
        let root = parse(&wb)?;
        ensure!(
            child(root.root_element(), "workbookProtection").is_none(),
            "Protected workbook"
        );
        let mut sheets = BTreeMap::new();
        let mut paths = std::collections::HashSet::new();
        let mut size_left = 32 * 1024 * 1024usize;
        for sheet in root.descendants().filter(|n| n.has_tag_name("sheet")) {
            let path = target(
                &rels,
                attr(sheet, "id").context("Missing sheet relationship")?,
                "xl",
            )?;
            if !path.starts_with("xl/worksheets/") {
                continue;
            }
            ensure!(
                paths.insert(path.to_lowercase()),
                "Two sheets reference one worksheet part"
            );
            let name = sheet
                .attribute("name")
                .context("Missing sheet name")?
                .to_lowercase();
            let xml = read(&mut zip, &path)?;
            size_left = size_left
                .checked_sub(xml.len())
                .context("Worksheets too large")?;
            let tree = parse(&xml)?;
            let mut cells = BTreeMap::new();
            for cell in tree.descendants().filter(|n| n.has_tag_name("c")) {
                let key = address(cell.attribute("r").context("Missing cell address")?)?;
                let raw = child(cell, "v").and_then(|v| v.text()).unwrap_or_default();
                let value = match cell.attribute("t") {
                    Some("s") => shared
                        .get(raw.parse::<usize>()?)
                        .context("Unknown shared string")?
                        .as_str()
                        .to_owned(),
                    Some("inlineStr") => text(cell),
                    _ => raw.to_owned(),
                };
                size_left = size_left
                    .checked_sub(value.len())
                    .context("Shared strings too large")?;
                ensure!(cells.insert(key, value).is_none(), "Duplicate cell");
            }
            ensure!(
                sheets.insert(name, Sheet { path, xml, cells }).is_none(),
                "Duplicate sheet"
            );
        }
        Ok(Self { sheets })
    }

    pub(super) fn range(&self, formula: &str) -> Result<Vec<Key>> {
        let (sheet, range) = formula
            .trim()
            .trim_start_matches('=')
            .rsplit_once('!')
            .context("Expected worksheet range")?;
        let sheet = sheet
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .unwrap_or(sheet)
            .replace("''", "'")
            .to_lowercase();
        ensure!(
            sheet.chars().count() <= 31 && self.sheets.contains_key(&sheet),
            "Unknown sheet"
        );
        let (a, b) = range.split_once(':').unwrap_or((range, range));
        let ((r, c), (y, x)) = (address(a)?, address(b)?);
        ensure!(
            y >= r && x >= c && (r == y || c == x) && (y - r + x - c) < MAX_POINTS as u32,
            "Invalid series range"
        );
        Ok((r..=y)
            .flat_map(|row| (c..=x).map(move |col| (row, col)))
            .map(|(row, col)| Key {
                sheet: sheet.clone(),
                row,
                col,
            })
            .collect())
    }

    pub(super) fn value(&self, key: &Key) -> Result<String> {
        let cell = self.sheets[&key.sheet].cells.get(&(key.row, key.col));
        ensure!(
            cell.is_none_or(|v| v.chars().count() <= MAX_TEXT),
            "Oversized label"
        );
        Ok(cell.cloned().unwrap_or_default())
    }

    pub(super) fn write(&self, bytes: &[u8], changes: Changes) -> Result<Vec<u8>> {
        let mut updates = BTreeMap::new();
        for (name, sheet) in &self.sheets {
            let mut edits = changes
                .iter()
                .filter(|(k, _)| k.sheet == *name)
                .map(|(k, v)| ((k.row, k.col), v))
                .collect::<BTreeMap<_, _>>();
            if edits.is_empty() {
                continue;
            }
            let tree = parse(&sheet.xml)?;
            let root = tree.root_element();
            ensure!(
                child(root, "sheetProtection").is_none(),
                "This worksheet is protected."
            );
            let data = child(root, "sheetData").context("Missing sheet data")?;
            let mut patches = vec![];
            let mut headers = BTreeMap::new();
            for row in data.children().filter(|n| n.has_tag_name("row")) {
                let mut existing = vec![];
                for cell in row.children().filter(|n| n.has_tag_name("c")) {
                    let xy = address(cell.attribute("r").context("Missing address")?)?;
                    existing.push((xy.1, cell.range().start));
                    let Some(value) = edits.remove(&xy) else {
                        continue;
                    };
                    ensure!(
                        child(cell, "f").is_none(),
                        "A selected value is calculated by an Excel formula. Edit its inputs in Excel."
                    );
                    ensure!(
                        child(cell, "extLst").is_none()
                            && cell.attribute("cm").is_none()
                            && cell.attribute("vm").is_none(),
                        "This cell has linked metadata."
                    );
                    if !value.numeric {
                        headers.insert(xy, value.text.clone());
                    }
                    let mut attrs = String::new();
                    for a in cell.attributes().filter(|a| a.name() != "t") {
                        let full = &sheet.xml[a.range()];
                        attrs.push(' ');
                        attrs.push_str(full);
                    }
                    patches.push((cell.range(), cell_xml(cell, &attrs, value)));
                }
                if edits.is_empty() {
                    break;
                }
                let Some(r) = row.attribute("r").and_then(|s| s.parse::<u32>().ok()) else {
                    continue;
                };
                let missing = edits
                    .range((r, 0)..=(r, u32::MAX))
                    .map(|(xy, _)| *xy)
                    .collect::<Vec<_>>();
                for xy in missing {
                    let value = edits.remove(&xy).context("Missing value")?;
                    let end = row.range();
                    let pos = existing
                        .iter()
                        .find(|(c, _)| *c > xy.1)
                        .map(|(_, pos)| *pos)
                        .or_else(|| sheet.xml[end.clone()].rfind("</").map(|i| i + end.start))
                        .context("Empty worksheet row")?;
                    patches.push((
                        pos..pos,
                        cell_xml(row, &format!(" r=\"{}\"", cell_name(r, xy.1)), value),
                    ));
                }
            }
            ensure!(edits.is_empty(), "This chart references missing rows.");
            updates.insert(sheet.path.clone(), apply(&sheet.xml, patches)?);
            if !headers.is_empty()
                && let Some(tables) = child(root, "tableParts")
            {
                let (dir, file) = sheet.path.rsplit_once('/').context("Invalid sheet name")?;
                let mut zip = ZipArchive::new(Cursor::new(bytes))?;
                let rels = read(&mut zip, &format!("{dir}/_rels/{file}.rels"))?;
                for part in tables.children().filter(|n| n.has_tag_name("tablePart")) {
                    let path = target(&rels, attr(part, "id").context("No table id")?, dir)?;
                    ensure!(path.starts_with("xl/tables/"), "Invalid Excel table");
                    let source = read(&mut zip, &path)?;
                    let table = parse(&source)?;
                    let t = table.root_element();
                    if t.attribute("headerRowCount") == Some("0") {
                        continue;
                    }
                    let (r, c) = address(
                        t.attribute("ref")
                            .context("Missing table range")?
                            .split(':')
                            .next()
                            .unwrap_or_default(),
                    )?;
                    let mut patches = vec![];
                    let mut names = std::collections::HashSet::new();
                    for (i, col) in t
                        .descendants()
                        .filter(|n| n.has_tag_name("tableColumn"))
                        .enumerate()
                    {
                        let attr = col.attribute_node("name").context("Invalid table column")?;
                        let name = if let Some(value) = headers.get(&(r, c + i as u32)) {
                            patches.push((attr.range_value(), escape(value)));
                            value.as_str()
                        } else {
                            attr.value()
                        };
                        ensure!(
                            !name.is_empty() && names.insert(name.to_lowercase()),
                            "Excel table column names must be unique and nonempty."
                        );
                    }
                    if !patches.is_empty() {
                        ensure!(
                            !self.sheets.values().any(|s| s.xml.contains('[')
                                && parse(&s.xml).is_ok_and(|doc| doc
                                    .descendants()
                                    .any(|n| n.has_tag_name("f")
                                        && n.text().is_some_and(|t| t.contains('[')))))
                                && !source.contains("calculatedColumnFormula"),
                            "Rename columns with structured formulas in Excel."
                        );
                        updates.insert(path, apply(&source, patches)?);
                    }
                }
            }
        }
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        let mut out = ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..zip.len() {
            let part = zip.by_index(i)?;
            let name = part.name()?.into_owned();
            if let Some(xml) = updates.remove(&name) {
                out.start_file(name, SimpleFileOptions::default())?;
                out.write_all(xml.as_bytes())?;
            } else {
                out.raw_copy_file(part)?;
            }
        }
        ensure!(updates.is_empty(), "Missing Excel part");
        Ok(out.finish()?.into_inner())
    }
}

fn cell_xml(node: roxmltree::Node<'_, '_>, attrs: &str, value: &Value) -> String {
    let q = |n| qualified(node, n);
    let c = q("c");
    let text = escape(&value.text);
    if text.is_empty() {
        return format!("<{c}{attrs}/>");
    }
    if value.numeric {
        let v = q("v");
        format!("<{c}{attrs}><{v}>{text}</{v}></{c}>")
    } else {
        let (is, t) = (q("is"), q("t"));
        format!(
            "<{c}{attrs} t=\"inlineStr\"><{is}><{t} xml:space=\"preserve\">{text}</{t}></{is}></{c}>"
        )
    }
}
