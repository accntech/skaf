//! Worksheet array ranges and their OOXML dynamic-array metadata.
use std::collections::{BTreeMap, HashSet};

use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{PACKAGE_LIMITS, Parts, formula::Address, grid, qualified, trees};
use crate::{Error, Workbook};

const KIND: &str = "XLDAPR";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const DYNAMIC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ArrayRange {
    pub last_row: u32,
    pub last_col: u32,
    pub dynamic: bool,
}

pub(super) fn array_range(
    cell: &El,
    row: u32,
    col: u32,
    dynamic_ids: &HashSet<u32>,
) -> Option<ArrayRange> {
    let formula = cell.child("x:f")?;
    if formula.attr("t") != Some("array") {
        return None;
    }
    let range = formula.attr("ref")?;
    let (first, last) = range.split_once(':').unwrap_or((range, range));
    let (last_row, last_col) = grid::cell_ref(last).ok()?;
    if grid::cell_ref(first).ok()? != (row, col) || last_row < row || last_col < col {
        return None;
    }
    let dynamic = cell
        .attr("cm")
        .and_then(|id| id.parse().ok())
        .is_some_and(|id| dynamic_ids.contains(&id));
    Some(ArrayRange {
        last_row,
        last_col,
        dynamic,
    })
}

fn metadata_path(package: &mut LazyPackage<'_>, main: &str) -> Result<Option<String>, Error> {
    Ok(package
        .rels(main)?
        .list
        .into_iter()
        .find(|r| r.kind() == "sheetMetadata" && !r.external)
        .map(|r| r.target))
}

/// Only single-purpose records are editable. Combined records can carry unrelated
/// cell metadata that must survive replacement.
pub(super) fn dynamic_metadata(
    package: &mut LazyPackage<'_>,
    main: &str,
) -> Result<HashSet<u32>, Error> {
    let Some(path) = metadata_path(package, main)? else {
        return Ok(HashSet::new());
    };
    let Some(bytes) = package.read(&path)? else {
        return Ok(HashSet::new());
    };
    let Ok(root) = xml_tree::parse(&bytes) else {
        return Ok(HashSet::new());
    };
    Ok(dynamic_ids(&root))
}

fn type_id(root: &El) -> Option<usize> {
    Some(
        root.child(Local("metadataTypes"))?
            .children(Local("metadataType"))
            .position(|entry| entry.attr("name") == Some(KIND))?
            + 1,
    )
}

fn dynamic_block(block: &El) -> bool {
    block
        .child(Local("extLst"))
        .into_iter()
        .flat_map(|e| e.children(Local("ext")))
        .filter(|e| {
            e.attr("uri")
                .is_some_and(|u| u.eq_ignore_ascii_case("{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}"))
        })
        .filter_map(|e| e.child(Local("dynamicArrayProperties")))
        .any(|props| matches!(props.attr("fDynamic"), Some("1" | "true")))
}

fn dynamic_ids(root: &El) -> HashSet<u32> {
    let Some(kind) = type_id(root) else {
        return HashSet::new();
    };
    let future: HashSet<_> = root
        .children(Local("futureMetadata"))
        .filter(|s| s.attr("name") == Some(KIND))
        .flat_map(|s| s.children(Local("bk")))
        .enumerate()
        .filter_map(|(n, block)| dynamic_block(block).then_some(n))
        .collect();
    root.child(Local("cellMetadata"))
        .into_iter()
        .flat_map(|list| list.children(Local("bk")))
        .enumerate()
        .filter_map(|(i, block)| {
            let mut records = block.elements();
            let entry = records.next()?;
            (entry.is(Local("rc"))
                && records.next().is_none()
                && entry.attr("t")?.parse::<usize>().ok()? == kind
                && future.contains(&entry.attr("v")?.parse::<usize>().ok()?))
            .then_some(i as u32 + 1)
        })
        .collect()
}

fn metadata_group<'a>(root: &'a mut El, name: &str, ordinal: usize) -> &'a mut El {
    let is_group =
        |el: &El| el.is(Local(name)) && (name != "futureMetadata" || el.attr("name") == Some(KIND));
    let i = root.children.iter().position(|n| matches!(n, Node::El(e) if is_group(e))).unwrap_or_else(|| {
        let index = root.children.iter().position(|n| matches!(n, Node::El(e) if
            ["metadataTypes", "metadataStrings", "mdxMetadata", "futureMetadata", "cellMetadata", "valueMetadata", "extLst"]
                .iter().position(|tag| *tag == e.local()).is_some_and(|order| order > ordinal)))
                .unwrap_or(root.children.len());
        let mut group = El::new(qualified(root, name));
        if name == "futureMetadata" { group.set_attr("name", KIND); }
        root.children.insert(index, group.into());
        index
    });
    match &mut root.children[i] {
        Node::El(group) => group,
        _ => unreachable!("selected or created an element"),
    }
}

fn append_counted(parent: &mut El, child: El) -> usize {
    let name = child.local().to_owned();
    let count = parent.children(Local(&name)).count() + 1;
    parent.children.push(child.into());
    parent.set_attr("count", count);
    count
}

fn ensure_dynamic_id(root: &mut El) -> u32 {
    if let Some(id) = dynamic_ids(root).into_iter().min() {
        return id;
    }
    let kind = type_id(root).unwrap_or_else(|| {
        let types = metadata_group(root, "metadataTypes", 0);
        let mut entry = El::new(qualified(types, "metadataType"))
            .with_attr("name", KIND)
            .with_attr("minSupportedVersion", 120000);
        for attr in [
            "copy",
            "pasteAll",
            "pasteValues",
            "merge",
            "splitFirst",
            "rowColShift",
            "clearFormats",
            "clearComments",
            "assign",
            "coerce",
            "cellMeta",
        ] {
            entry.set_attr(attr, 1);
        }
        append_counted(types, entry)
    });
    let future = metadata_group(root, "futureMetadata", 3);
    let previous = future.children(Local("bk")).position(dynamic_block);
    let item = previous.unwrap_or_else(|| {
        let ext = El::new(qualified(future, "ext"))
            .with_attr("uri", "{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}")
            .with_child(
                El::new("xda:dynamicArrayProperties")
                    .with_attr("xmlns:xda", DYNAMIC)
                    .with_attr("fDynamic", 1)
                    .with_attr("fCollapsed", 0),
            );
        let block = El::new(qualified(future, "bk"))
            .with_child(El::new(qualified(future, "extLst")).with_child(ext));
        append_counted(future, block) - 1
    });
    let cell = metadata_group(root, "cellMetadata", 4);
    let entry = El::new(qualified(cell, "rc"))
        .with_attr("t", kind)
        .with_attr("v", item);
    let block = El::new(qualified(cell, "bk")).with_child(entry);
    append_counted(cell, block) as u32
}

type PartEdits = BTreeMap<String, Vec<u8>>;

fn register_metadata(
    package: &mut LazyPackage<'_>,
    main: &str,
    replacements: &mut PartEdits,
    additions: &mut PartEdits,
) -> Result<u32, Error> {
    if let Some(path) = metadata_path(package, main)? {
        let bytes = package
            .read(&path)?
            .ok_or(Error::Edit("The worksheet metadata part is missing."))?;
        let mut root =
            xml_tree::parse(&bytes).map_err(|_| Error::Edit("Invalid worksheet metadata XML."))?;
        if !root.is(Local("metadata")) {
            return Err(Error::Edit("Invalid worksheet metadata."));
        }
        if let Some(id) = dynamic_ids(&root).into_iter().min() {
            return Ok(id);
        }
        let id = ensure_dynamic_id(&mut root);
        replacements.insert(opc::normalize(&path), opc::encode_xml(&root));
        return Ok(id);
    }

    let dir = opc::dir_of(main);
    let path = (0..)
        .map(|i| {
            let name = if i == 0 {
                "metadata.xml".into()
            } else {
                format!("metadata{i}.xml")
            };
            if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            }
        })
        .find(|candidate| package.canonical(candidate).is_none())
        .ok_or(Error::TooLarge)?;
    let rel_path = opc::rels_path(main);
    let bytes = package
        .read(&rel_path)?
        .ok_or(Error::Edit("Workbook relationships are missing."))?;
    let mut rels =
        xml_tree::parse(&bytes).map_err(|_| Error::Edit("Invalid workbook relationships."))?;
    let id = (1..)
        .map(|n| format!("rId{n}"))
        .find(|id| !rels.elements().any(|r| r.attr("Id") == Some(id)))
        .ok_or(Error::TooLarge)?;
    let rel_type = rels
        .elements()
        .filter_map(|e| e.attr("Type"))
        .find_map(|t| t.strip_suffix("/worksheet"))
        .unwrap_or("http://schemas.openxmlformats.org/officeDocument/2006/relationships");
    let relation = El::new(qualified(&rels, "Relationship"))
        .with_attr("Id", id)
        .with_attr("Type", format!("{rel_type}/sheetMetadata"))
        .with_attr("Target", opc::relative(main, &path));
    let strict = rel_type.starts_with("http://purl.oclc.org/");
    rels.children.push(relation.into());
    replacements.insert(opc::normalize(&rel_path), opc::encode_xml(&rels));

    let bytes = package
        .read("[Content_Types].xml")?
        .ok_or(Error::Edit("Package content types are missing."))?;
    let mut types =
        xml_tree::parse(&bytes).map_err(|_| Error::Edit("Invalid package content types."))?;
    let entry = El::new(qualified(&types, "Override"))
        .with_attr("PartName", format!("/{path}"))
        .with_attr(
            "ContentType",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml",
        );
    types.children.push(entry.into());
    replacements.insert(
        opc::normalize("[Content_Types].xml"),
        opc::encode_xml(&types),
    );
    let ns = if strict {
        "http://purl.oclc.org/ooxml/spreadsheetml/main"
    } else {
        MAIN
    };
    let mut metadata = El::new("metadata").with_attr("xmlns", ns);
    let id = ensure_dynamic_id(&mut metadata);
    additions.insert(path, opc::encode_xml(&metadata));
    Ok(id)
}

/// Add the range marker to each array after Skaf's grid writer has written
/// the formula and cached values. Sheet indexes use the order in the saved file.
pub(super) fn finish(
    bytes: Vec<u8>,
    anchors: &BTreeMap<Address, ArrayRange>,
) -> Result<Vec<u8>, Error> {
    if anchors.is_empty() {
        return Ok(bytes);
    }
    let source = Workbook::open(&bytes)?;
    let parts = Parts::open(&source)?;
    for (&(sheet, row, col), range) in anchors {
        if parts.sheets.get(sheet).is_none_or(Option::is_none)
            || range.last_row < row
            || range.last_col < col
        {
            return Err(Error::Edit("Invalid worksheet array range."));
        }
        grid::coordinate(range.last_row, range.last_col)?;
    }
    let mut package = LazyPackage::open(&bytes, &PACKAGE_LIMITS)?;
    let mut replacements = BTreeMap::new();
    let mut additions = BTreeMap::new();
    let cm = if anchors.values().any(|range| range.dynamic) {
        Some(register_metadata(
            &mut package,
            &parts.main,
            &mut replacements,
            &mut additions,
        )?)
    } else {
        None
    };
    for (index, sheet) in parts.sheets.iter().enumerate() {
        let expected = anchors
            .range((index, 0, 0)..=(index, u32::MAX, u32::MAX))
            .count();
        if expected == 0 {
            continue;
        }
        let path = sheet
            .as_deref()
            .ok_or(Error::Edit("The array worksheet is missing."))?;
        let (mut root, canonical) = trees(&mut package, path)?;
        let data = root
            .elements_mut()
            .zip(canonical.elements())
            .find(|(_, c)| c.is("x:sheetData"))
            .ok_or(Error::Edit("Missing sheet data."))?;
        let mut next_row = 0;
        let mut written = 0;
        for (row, source_row) in data
            .0
            .elements_mut()
            .zip(data.1.elements())
            .filter(|(_, c)| c.is("x:row"))
        {
            let r = grid::row_number(source_row, &mut next_row)?;
            let mut next_col = 0;
            for (cell, source_cell) in row
                .elements_mut()
                .zip(source_row.elements())
                .filter(|(_, c)| c.is("x:c"))
            {
                let c = grid::cell_column(source_cell, r, &mut next_col)?;
                let Some(range) = anchors.get(&(index, r, c)) else {
                    continue;
                };
                if range.dynamic {
                    cell.set_attr(
                        "cm",
                        cm.ok_or(Error::Edit("Missing dynamic array metadata."))?,
                    );
                }
                let (formula, _) = cell
                    .elements_mut()
                    .zip(source_cell.elements())
                    .find(|(_, e)| e.is("x:f"))
                    .ok_or(Error::Edit("An array anchor has no formula."))?;
                let first = grid::reference((r, c));
                let reference = if (r, c) == (range.last_row, range.last_col) {
                    first
                } else {
                    format!(
                        "{first}:{}",
                        grid::reference((range.last_row, range.last_col))
                    )
                };
                formula.set_attr("t", "array");
                formula.set_attr("ref", reference);
                written += 1;
            }
        }
        if written != expected {
            return Err(Error::Edit(
                "An array anchor is missing from the saved sheet.",
            ));
        }
        replacements.insert(opc::normalize(path), opc::encode_xml(&root));
    }
    Ok(opc::rewrite_parts_with_additions(
        &bytes,
        &PACKAGE_LIMITS,
        replacements,
        additions,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gridcraft_engine::{
        core::{CellRef, Value},
        io::open_bytes,
    };

    #[test]
    fn extends_existing_metadata_without_reassigning_records() {
        let mut root = xml_tree::parse(br#"<metadata xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><metadataTypes count="1"><metadataType name="Unrelated"/></metadataTypes><futureMetadata name="Unrelated" count="1"><bk/></futureMetadata><cellMetadata count="1"><bk><rc t="1" v="0"/></bk></cellMetadata><valueMetadata count="0"/></metadata>"#).unwrap();
        let id = ensure_dynamic_id(&mut root);
        assert_eq!(id, 2);
        let previous = root.clone();
        assert_eq!(ensure_dynamic_id(&mut root), id);
        assert_eq!(root, previous);
        assert_eq!(dynamic_ids(&root), HashSet::from([2]));
        assert_eq!(
            root.child(Local("cellMetadata"))
                .unwrap()
                .children(Local("bk"))
                .next()
                .unwrap()
                .child_attr(Local("rc"), "t"),
            Some("1")
        );
    }

    #[test]
    fn editing_an_imported_dynamic_anchor_clears_old_spill_caches() -> Result<(), Error> {
        use crate::{CellValue, WorkbookSession};
        let original = crate::new_workbook()?;
        let mut session = WorkbookSession::open(original.clone().into())?;
        session.edit_cell(0, 0, 0, CellValue::Formula("SEQUENCE(3,2)"))?;
        assert_eq!(session.grid_cell(0, 2, 1)?.unwrap().text, "6");
        let first_save = session.save_bytes()?;
        let mut session = WorkbookSession::open(first_save.clone().into())?;
        assert_eq!(
            session.cell(0, 0, 0)?.formula.as_deref(),
            Some("SEQUENCE(3,2)")
        );
        assert!(session.edit_cell(0, 1, 0, CellValue::Number(9.)).is_err());
        session.edit_cell(0, 0, 0, CellValue::Formula("SEQUENCE(2)"))?;
        let second_save = session.save_bytes()?;
        use calamine::{Data, Reader, Xlsx};
        let mut independent = Xlsx::new(std::io::Cursor::new(&second_save)).unwrap();
        let saved_cells = independent.worksheet_range_at(0).unwrap().unwrap();
        assert_eq!(saved_cells.get_value((1, 0)), Some(&Data::Float(2.)));
        assert!(matches!(
            saved_cells.get_value((0, 1)),
            None | Some(Data::Empty)
        ));
        assert!(matches!(
            saved_cells.get_value((2, 1)),
            None | Some(Data::Empty)
        ));
        let mut session = WorkbookSession::open(second_save.into())?;
        session.edit_cell(0, 0, 0, CellValue::Number(42.))?;
        let (book, _) = open_bytes("replaced.xlsx", &session.save_bytes()?).unwrap();
        let sheet = book.sheet(0).unwrap();
        assert_eq!(sheet.value(CellRef::new(0, 0)), Value::Number(42.));
        assert_eq!(sheet.value(CellRef::new(1, 0)), Value::Empty);
        assert!(sheet.spill_ranges.is_empty());
        let original = Workbook::open(&original)?;
        assert!(original.read_sheet(0)?.rows.is_empty());
        assert_eq!(
            WorkbookSession::open(first_save.into())?
                .grid_cell(0, 2, 1)?
                .unwrap()
                .text,
            "6"
        );
        Ok(())
    }

    #[test]
    fn saves_dynamic_and_fixed_arrays_and_reopens_with_an_independent_reader() -> Result<(), Error>
    {
        let source = crate::new_workbook()?;
        let sheet = br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><f>_xlfn.SEQUENCE(2)</f><v>1</v></c><c r="C1"><f>A1:A2*3</f><v>3</v></c></row><row r="2"><c r="A2"><v>2</v></c><c r="C2"><v>6</v></c></row></sheetData></worksheet>"#;
        let part = "xl/worksheets/sheet1.xml";
        let before = opc::rewrite_parts_with_additions(
            &source,
            &PACKAGE_LIMITS,
            BTreeMap::from([(part.to_owned(), sheet.to_vec())]),
            BTreeMap::new(),
        )?;
        let anchors = BTreeMap::from([
            (
                (0, 0, 0),
                ArrayRange {
                    last_row: 1,
                    last_col: 0,
                    dynamic: true,
                },
            ),
            (
                (0, 0, 2),
                ArrayRange {
                    last_row: 1,
                    last_col: 2,
                    dynamic: false,
                },
            ),
        ]);
        let saved = finish(before.clone(), &anchors)?;
        let mut old = LazyPackage::open(&before, &PACKAGE_LIMITS)?;
        assert!(old.read("xl/metadata.xml")?.is_none());
        let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
        let ids = dynamic_metadata(&mut package, "xl/workbook.xml")?;
        assert_eq!(ids, HashSet::from([1]));
        let (_, canonical) = trees(&mut package, part)?;
        grid::visit_region(&canonical, 0..1, 0..3, |r, c, cell, _| {
            assert_eq!(
                array_range(cell, r, c, &ids),
                anchors.get(&(0, r, c)).copied()
            );
            Ok(())
        })?;
        let (mut book, _) = open_bytes("arrays.xlsx", &saved).unwrap();
        gridcraft_engine::calc::Calc::new().recalc_all(&mut book);
        let first = book.sheet(0).unwrap();
        assert!(
            first
                .cell(CellRef::new(0, 0))
                .unwrap()
                .formula
                .as_ref()
                .unwrap()
                .dynamic
        );
        assert!(
            first
                .cell(CellRef::new(0, 2))
                .unwrap()
                .formula
                .as_ref()
                .unwrap()
                .array
                .is_some()
        );
        assert_eq!(first.value(CellRef::new(1, 0)), Value::Number(2.));
        assert_eq!(first.value(CellRef::new(1, 2)), Value::Number(6.));
        Ok(())
    }
}
