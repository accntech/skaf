use std::path::Path;

use gridcraft_engine::core::{CellRef, RangeRef};
use xml_tree::{El, Local, Node};

use super::{
    links::local_file_url,
    movement::{intersection, subtract},
    *,
};
use crate::editing::{qualified, trees};

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub(super) fn move_links(
    source: WorkbookSession,
    source_sheet: usize,
    source_range: CellMerge,
    source_path: Option<&Path>,
    target: WorkbookSession,
    target_sheet: usize,
    target_range: CellMerge,
) -> Result<(WorkbookSession, WorkbookSession), Error> {
    if !has_links(&source, source_sheet)? && !has_links(&target, target_sheet)? {
        return Ok((source, target));
    }
    let original = source.save_bytes()?;
    let copy = target.save_bytes()?;
    let from = address_range(source_range);
    let to = address_range(target_range);
    let source_session = WorkbookSession::open(Arc::from(original.as_slice()))?;
    let target_session = WorkbookSession::open(Arc::from(copy.as_slice()))?;
    let source_part = source_session
        .model
        .parts
        .sheets
        .get(source_sheet)
        .and_then(Option::as_deref)
        .ok_or(Error::UnsupportedEdit)?;
    let target_part = target_session
        .model
        .parts
        .sheets
        .get(target_sheet)
        .and_then(Option::as_deref)
        .ok_or(Error::UnsupportedEdit)?;
    let mut source_package = LazyPackage::open(&original, &PACKAGE_LIMITS)?;
    let mut target_package = LazyPackage::open(&copy, &PACKAGE_LIMITS)?;
    let (mut source_xml, _) = trees(&mut source_package, source_part)?;
    let (mut target_xml, _) = trees(&mut target_package, target_part)?;
    let captured = clear_hyperlinks(&mut source_xml, from);
    let removed = clear_hyperlinks(&mut target_xml, to);
    if captured.is_empty() && removed.is_empty() {
        return Ok((source, target));
    }
    let source_relations = source_package.rels(source_part)?;
    let relation_path = opc::rels_path(target_part);
    let mut relations = match target_package.read(&relation_path)? {
        Some(data) => {
            xml_tree::parse(&data).map_err(|_| Error::Edit("Invalid hyperlink relationships."))?
        }
        None => El::new("Relationships").with_attr("xmlns", opc::NS_RELATIONSHIPS),
    };
    let prefix = target_xml.prefix();
    let namespace = if prefix.is_empty() {
        "xmlns".to_owned()
    } else {
        format!("xmlns:{prefix}")
    };
    let relation_namespace = if target_xml
        .attr(&namespace)
        .is_some_and(|ns| ns.starts_with("http://purl.oclc.org/"))
    {
        "http://purl.oclc.org/ooxml/officeDocument/relationships"
    } else {
        REL
    };
    let mut relationships_changed = false;
    let link_destination = target_session
        .sheet_names()
        .get(target_sheet)
        .ok_or(Error::SheetIndex(target_sheet))?;
    for (range, link) in captured {
        let destination = translate(range, from, to);
        let list = hyperlink_list(&mut target_xml)?;
        let mut moved =
            El::new(qualified(list, "hyperlink")).with_attr("ref", range_text(destination));
        for attr in ["display", "tooltip", "location"] {
            if let Some(value) = link.attr(attr) {
                moved.set_attr(attr, value);
            }
        }
        let relationship =
            if let Some((_, rel)) = link.attrs.iter().find(|(key, _)| key.ends_with(":id")) {
                let rel = source_relations
                    .by_id(rel)
                    .filter(|rel| rel.kind() == "hyperlink" && rel.external)
                    .ok_or(Error::Edit("The cut hyperlink relationship is missing."))?;
                Some(absolutize_target(&rel.target_raw, source_path)?)
            } else if let Some(location) = link.attr("location") {
                match source_session.hyperlink_destination(
                    source_sheet,
                    range.start.row,
                    range.start.col,
                ) {
                    Some(HyperlinkDestination::Cell(sheet, row, col))
                        if sheet == source_sheet && from.contains(CellRef::new(row, col)) =>
                    {
                        let name = link_destination.replace('\'', "''");
                        let address = translate(RangeRef::cell(CellRef::new(row, col)), from, to);
                        moved.set_attr("location", format!("'{name}'!{}", range_text(address)));
                        None
                    }
                    _ => {
                        if !location.contains('!')
                            && grid::cell_ref(location.trim_start_matches('#')).is_ok()
                        {
                            let name = source_session
                                .sheet_names()
                                .get(source_sheet)
                                .ok_or(Error::SheetIndex(source_sheet))?
                                .replace('\'', "''");
                            moved.set_attr(
                                "location",
                                format!("'{name}'!{}", location.trim_start_matches('#')),
                            );
                        }
                        Some(local_file_url(source_path.ok_or(Error::Edit(
                            "Save the source workbook before moving an internal hyperlink.",
                        ))?)?)
                    }
                }
            } else {
                return Err(Error::Edit("A cut hyperlink has no destination."));
            };
        if let Some(destination) = relationship {
            let id = (1..)
                .map(|n| format!("rIdSkafHyperlink{n}"))
                .find(|id| {
                    !relations
                        .children(Local("Relationship"))
                        .any(|r| r.attr("Id") == Some(id))
                })
                .ok_or(Error::TooLarge)?;
            relations.push(
                El::new(qualified(&relations, "Relationship"))
                    .with_attr("Id", &id)
                    .with_attr("Target", destination)
                    .with_attr("TargetMode", "External")
                    .with_attr("Type", format!("{relation_namespace}/hyperlink")),
            );
            moved.set_attr("xmlns:skafLink", relation_namespace);
            moved.set_attr("skafLink:id", &id);
            relationships_changed = true;
        }
        list.push(moved);
    }
    let source_bytes = opc::rewrite_parts(
        &original,
        &PACKAGE_LIMITS,
        [(opc::normalize(source_part), opc::encode_xml(&source_xml))].into(),
    )?;
    let mut replacements =
        BTreeMap::from([(opc::normalize(target_part), opc::encode_xml(&target_xml))]);
    let mut additions = BTreeMap::new();
    if relationships_changed {
        if target_package.has(&relation_path) {
            replacements.insert(opc::normalize(&relation_path), opc::encode_xml(&relations));
        } else {
            additions.insert(relation_path, opc::encode_xml(&relations));
        }
    }
    let target_bytes =
        opc::rewrite_parts_with_additions(&copy, &PACKAGE_LIMITS, replacements, additions)?;
    let mut source = WorkbookSession::open(source_bytes.into())?;
    source.base = WorkbookBase::Rebased;
    let mut target = WorkbookSession::open(target_bytes.into())?;
    target.base = WorkbookBase::Rebased;
    Ok((source, target))
}

fn has_links(book: &WorkbookSession, sheet: usize) -> Result<bool, Error> {
    let Some(part) = book
        .model
        .parts
        .sheets
        .get(book.sheet_at(sheet))
        .and_then(Option::as_deref)
    else {
        return Ok(false);
    };
    let mut package = LazyPackage::open(&book.model.bytes, &PACKAGE_LIMITS)?;
    Ok(trees(&mut package, part)?.1.child("x:hyperlinks").is_some())
}

fn address_range(range: CellMerge) -> RangeRef {
    RangeRef::new(
        CellRef::new(range.first_row, range.first_col),
        CellRef::new(range.last_row, range.last_col),
    )
}

fn translate(range: RangeRef, from: RangeRef, to: RangeRef) -> RangeRef {
    let move_cell = |c: CellRef| {
        CellRef::new(
            c.row + to.start.row - from.start.row,
            c.col + to.start.col - from.start.col,
        )
    };
    RangeRef::new(move_cell(range.start), move_cell(range.end))
}

fn range_text(range: RangeRef) -> String {
    let first = grid::reference((range.start.row, range.start.col));
    if range.is_single() {
        first
    } else {
        format!(
            "{first}:{}",
            grid::reference((range.end.row, range.end.col))
        )
    }
}

fn clear_hyperlinks(sheet: &mut El, region: RangeRef) -> Vec<(RangeRef, El)> {
    let Some(list) = sheet.child_mut(Local("hyperlinks")) else {
        return vec![];
    };
    let mut moved = Vec::new();
    let mut retained = Vec::new();
    for node in std::mem::take(&mut list.children) {
        let Node::El(link) = &node else {
            retained.push(node);
            continue;
        };
        let Some(range) = link
            .attr("ref")
            .and_then(RangeRef::parse)
            .filter(|r| r.intersects(&region))
        else {
            retained.push(node);
            continue;
        };
        let selected = intersection(range, region);
        for rest in subtract(range, selected) {
            retained.push(link.clone().with_attr("ref", range_text(rest)).into());
        }
        moved.push((selected, link.clone()));
    }
    list.children = retained;
    if list.children(Local("hyperlink")).next().is_none() {
        sheet
            .children
            .retain(|node| !matches!(node, Node::El(el) if el.is(Local("hyperlinks"))));
    }
    moved
}

pub(in crate::editing::session) fn hyperlink_list(sheet: &mut El) -> Result<&mut El, Error> {
    if sheet.child(Local("hyperlinks")).is_none() {
        let index = sheet.children.iter().position(|node| matches!(node, Node::El(el) if matches!(el.local(),
            "printOptions" | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks"
                | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing" | "legacyDrawing"
                | "legacyDrawingHF" | "drawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst"
        ))).unwrap_or(sheet.children.len());
        sheet
            .children
            .insert(index, El::new(qualified(sheet, "hyperlinks")).into());
    }
    sheet.child_mut(Local("hyperlinks")).ok_or(Error::Edit(
        "The destination hyperlinks could not be written.",
    ))
}

fn absolutize_target(target: &str, source_path: Option<&Path>) -> Result<String, Error> {
    if target.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
    }) {
        return Ok(target.to_owned());
    }
    let path = Path::new(target);
    if path.is_absolute() {
        return local_file_url(path);
    }
    let directory = source_path.and_then(Path::parent).ok_or(Error::Edit(
        "Save the source workbook before moving a relative hyperlink.",
    ))?;
    let decoded = opc::percent_decode(target);
    local_file_url(&directory.join(decoded))
}
