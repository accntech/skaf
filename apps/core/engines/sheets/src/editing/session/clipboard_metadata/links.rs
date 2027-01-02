use std::{collections::BTreeMap, path::Path};

use xml_tree::{El, Local, Node};

use super::*;
use crate::editing::{Coord, qualified, trees};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

impl WorkbookSession {
    /// Create links to a saved local workbook using the copied cells as the initial cache.
    pub fn paste_external_links(
        &mut self,
        sheets: &[usize],
        source: &Path,
        source_sheet: &str,
        cells: &[(Coord, Coord, CellValue<'_>)],
    ) -> Result<(), Error> {
        if cells.is_empty() || sheets.is_empty() {
            return Ok(());
        }
        if cells.len().saturating_mul(sheets.len()) > MAX_EDITS {
            return Err(Error::TooLarge);
        }
        let url = local_file_url(source)?;
        let bytes = self.save_bytes()?;
        let (package, index) =
            create_external_link(&bytes, &self.model.parts.main, &url, source_sheet, cells)?;
        let mut next = Self::open(package.into())?;
        next.base = WorkbookBase::Rebased;
        let source_sheet = source_sheet.replace('\'', "''");
        let formulas = cells
            .iter()
            .map(|&(dest, from, _)| {
                let from = grid::reference(from);
                let digits = from
                    .find(|ch: char| ch.is_ascii_digit())
                    .unwrap_or(from.len());
                let (column, row) = from.split_at(digits);
                (dest, format!("'[{index}]{source_sheet}'!${column}${row}"))
            })
            .collect::<Vec<_>>();
        let edits = sheets
            .iter()
            .flat_map(|&sheet| {
                formulas.iter().map(move |&(dest, ref formula)| CellEdit {
                    sheet,
                    row: dest.0,
                    column: dest.1,
                    value: CellValue::Formula(formula),
                })
            })
            .collect::<Vec<_>>();
        next.edit_cells(&edits)?;
        *self = next;
        Ok(())
    }
}

pub(super) fn create_external_link(
    bytes: &[u8],
    main: &str,
    url: &str,
    sheet: &str,
    cells: &[(Coord, Coord, CellValue<'_>)],
) -> Result<(Vec<u8>, usize), Error> {
    let mut rows = BTreeMap::new();
    for &(_, position, value) in cells {
        grid::coordinate(position.0, position.1)?;
        let value = match value {
            CellValue::Blank => Scalar::Blank,
            CellValue::Number(n) if n.is_finite() => Scalar::Number(n),
            CellValue::Boolean(value) => Scalar::Boolean(value),
            CellValue::Text(text) => Scalar::Text(text.to_owned()),
            _ => Scalar::Unknown,
        };
        let cell = cached_cell(position, &value).ok_or(Error::Edit(
            "The external link needs a calculated source value.",
        ))?;
        rows.entry(position.0)
            .or_insert_with(BTreeMap::new)
            .insert(position.1, cell);
    }
    let mut data = El::new("sheetData").with_attr("sheetId", 0);
    for (row, cells) in rows {
        let mut element = El::new("row").with_attr("r", row + 1);
        element.children.extend(cells.into_values().map(Node::El));
        data.push(element);
    }
    let external_book = El::new("externalBook")
        .with_child(El::new("sheetNames").with_child(El::new("sheetName").with_attr("val", sheet)))
        .with_child(El::new("sheetDataSet").with_child(data));
    add_external_link(bytes, main, url, external_book)
}

pub(in crate::editing) fn cached_cell(position: Coord, value: &Scalar) -> Option<El> {
    let cell = El::new("cell").with_attr("r", grid::reference(position));
    let (kind, text) = match value {
        Scalar::Blank => return Some(cell),
        Scalar::Number(n) => ("n", n.to_string()),
        Scalar::Boolean(value) => ("b", u8::from(*value).to_string()),
        Scalar::Text(text) => ("str", grid::encode_text(text)),
        Scalar::Error(error) => ("e", (*error).to_owned()),
        Scalar::Unknown => return None,
    };
    Some(
        cell.with_attr("t", kind)
            .with_child(El::new("v").with_text(text)),
    )
}

pub(in crate::editing) fn add_external_link(
    bytes: &[u8],
    main: &str,
    url: &str,
    external_book: El,
) -> Result<(Vec<u8>, usize), Error> {
    let mut package = LazyPackage::open(bytes, &PACKAGE_LIMITS)?;
    let mut additions = BTreeMap::new();
    let mut replacements = BTreeMap::new();
    let (mut workbook, canonical) = trees(&mut package, main)?;
    let rel_path = opc::rels_path(main);
    let mut relations = read_xml(&mut package, &rel_path)?;
    let relation_namespace = relations
        .children(Local("Relationship"))
        .filter_map(|r| r.attr("Type"))
        .find_map(|kind| kind.strip_suffix("/worksheet"))
        .unwrap_or(REL)
        .to_owned();
    let sheet_namespace = if relation_namespace.starts_with("http://purl.oclc.org/") {
        "http://purl.oclc.org/ooxml/spreadsheetml/main"
    } else {
        MAIN
    };
    if canonical.child("x:externalReferences").is_none() {
        let index = workbook.children.iter().position(|node| matches!(node, Node::El(e) if matches!(e.local(),
            "definedNames" | "calcPr" | "oleSize" | "customWorkbookViews" | "pivotCaches" | "smartTagPr" | "smartTagTypes"
                | "webPublishing" | "fileRecoveryPr" | "webPublishObjects" | "extLst"
        ))).unwrap_or(workbook.children.len());
        workbook.children.insert(
            index,
            El::new(qualified(&workbook, "externalReferences")).into(),
        );
    }
    let refs = workbook
        .child_mut(Local("externalReferences"))
        .ok_or(Error::Edit("The external link list is unavailable."))?;
    let index = refs.children(Local("externalReference")).count() + 1;
    if index > 256 {
        return Err(Error::TooLarge);
    }
    let dir = opc::dir_of(main);
    let path = (1..)
        .map(|n| {
            let suffix = format!("externalLinks/skaf-externalLink{n}.xml");
            if dir.is_empty() {
                suffix
            } else {
                format!("{dir}/{suffix}")
            }
        })
        .find(|path| {
            package.canonical(path).is_none() && package.canonical(&opc::rels_path(path)).is_none()
        })
        .ok_or(Error::TooLarge)?;
    let id = (1..)
        .map(|n| format!("rIdSkafLink{n}"))
        .find(|id| {
            !relations
                .children(Local("Relationship"))
                .any(|rel| rel.attr("Id") == Some(id))
        })
        .ok_or(Error::TooLarge)?;
    refs.push(
        El::new(qualified(refs, "externalReference"))
            .with_attr("xmlns:skafR", &relation_namespace)
            .with_attr("skafR:id", &id),
    );
    relations.push(
        El::new(qualified(&relations, "Relationship"))
            .with_attr("Id", &id)
            .with_attr("Type", format!("{relation_namespace}/externalLink"))
            .with_attr("Target", opc::relative(main, &path)),
    );
    replacements.insert(opc::normalize(main), opc::encode_xml(&workbook));
    replacements.insert(opc::normalize(&rel_path), opc::encode_xml(&relations));

    let mut types = read_xml(&mut package, "[Content_Types].xml")?;
    types.push(
        El::new(qualified(&types, "Override"))
            .with_attr("PartName", format!("/{path}"))
            .with_attr(
                "ContentType",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml",
            ),
    );
    replacements.insert(
        opc::normalize("[Content_Types].xml"),
        opc::encode_xml(&types),
    );
    let link = El::new("externalLink")
        .with_attr("xmlns", sheet_namespace)
        .with_attr("xmlns:r", &relation_namespace)
        .with_child(external_book.with_attr("r:id", "rId1"));
    let link = opc::encode_xml(&link);
    if link.len() > 32 << 20 {
        return Err(Error::Edit("The linked workbook cache exceeds 32 MiB."));
    }
    let rels = El::new("Relationships")
        .with_attr("xmlns", opc::NS_RELATIONSHIPS)
        .with_child(
            El::new("Relationship")
                .with_attr("Id", "rId1")
                .with_attr("Type", format!("{relation_namespace}/externalLinkPath"))
                .with_attr("TargetMode", "External")
                .with_attr("Target", url),
        );
    additions.insert(opc::rels_path(&path), opc::encode_xml(&rels));
    additions.insert(path, link);
    Ok((
        opc::rewrite_parts_with_additions(bytes, &PACKAGE_LIMITS, replacements, additions)?,
        index,
    ))
}

fn read_xml(package: &mut LazyPackage<'_>, part: &str) -> Result<El, Error> {
    let data = package
        .read(part)?
        .ok_or(Error::Edit("The workbook package is incomplete."))?;
    xml_tree::parse(&data).map_err(|_| Error::Edit("The workbook package contains invalid XML."))
}

pub(in crate::editing) fn local_file_url(path: &Path) -> Result<String, Error> {
    let Some(text) = path.to_str().filter(|_| path.is_absolute()) else {
        return Err(Error::Edit(
            "A workbook link needs an absolute local file path.",
        ));
    };
    let path = if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    };
    let mut url = if path.starts_with('/') {
        "file://".to_owned()
    } else {
        "file:///".to_owned()
    };
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/:".contains(&byte) {
            url.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(url, "%{byte:02X}").map_err(|_| Error::TooLarge)?;
        }
    }
    Ok(url)
}
