use std::collections::BTreeMap;

use gridcraft_engine::formula::adjust::Edit;
use opc::LazyPackage;
use xml_tree::{El, Local, Node};

use super::{
    Coord, Shift, cells::adjusted_formula, print_range, put_text, range_coords, worksheet,
};
use crate::{
    Error,
    editing::{qualified, trees},
};

mod attachments;
mod tables;

pub(super) fn adjust_defined_names(book: &mut El, names: &[String], target: &str, edit: &Edit) {
    let Some(definitions) = book.child_mut(Local("definedNames")) else {
        return;
    };
    for name in definitions
        .elements_mut()
        .filter(|el| el.is(Local("definedName")))
    {
        let host = name
            .attr("localSheetId")
            .and_then(|value| value.parse::<usize>().ok())
            .and_then(|sheet| names.get(sheet))
            .map_or("", String::as_str);
        if let Some(value) = adjusted_formula(&name.deep_text(), host, target, edit) {
            put_text(name, value);
        }
    }
}

pub(super) fn adjust_formula_elements(
    root: &mut El,
    host: &str,
    target: &str,
    edit: &Edit,
) -> bool {
    let mut changed = false;
    match root.local() {
        "formula"
        | "formula1"
        | "formula2"
        | "calculatedColumnFormula"
        | "totalsRowFormula"
        | "f"
            if !root.has_attr("ref") =>
        {
            if let Some(value) = adjusted_formula(&root.deep_text(), host, target, edit) {
                put_text(root, value);
                return true;
            }
        }
        "hyperlink" if !root.attrs.iter().any(|(name, _)| name.ends_with(":id")) => {
            if let Some(source) = root.attr("location") {
                let (hash, formula) = source
                    .strip_prefix('#')
                    .map_or(("", source), |tail| ("#", tail));
                if let Some(value) = adjusted_formula(formula, host, target, edit) {
                    root.set_attr("location", format!("{hash}{value}"));
                    changed = true;
                }
            }
        }
        _ => {}
    }
    // Sheet cells already have their own shared/array-aware formula pass.
    if !root.is(Local("sheetData")) {
        for element in root.elements_mut() {
            changed |= adjust_formula_elements(element, host, target, edit);
        }
    }
    changed
}

pub(super) fn shift_sheet(sheet: &mut El, shift: Shift) -> Result<(), Error> {
    shift_columns(sheet, shift)?;
    for child in &mut sheet.children {
        let Node::El(el) = child else {
            continue;
        };
        if el.is(Local("dimension")) {
            update_dimension(el, shift)?;
        } else if el.is(Local("sheetViews")) {
            shift_views(el, shift)?;
        } else if el.is(Local("autoFilter")) {
            if let Some(reference) = el.attr("ref") {
                let (first, last) = range_coords(reference)?;
                if shift.rectangles(first, last)?.is_empty() {
                    *child = Node::Text(String::new());
                    continue;
                }
            }
            tables::shift_filter(el, shift)?;
        } else if el.is(Local("scenarios")) {
            shift_scenarios(el, shift)?;
        } else if el.is(Local("rowBreaks")) || el.is(Local("colBreaks")) {
            shift_page_breaks(el, shift)?;
        }
    }
    shift_metadata_nodes(sheet, shift)?;
    Ok(())
}

fn shift_scenarios(collection: &mut El, shift: Shift) -> Result<(), Error> {
    if let Some(reference) = collection.attr("sqref") {
        let shifted = sqref(reference, shift)?;
        if shifted.is_empty() {
            collection.remove_attr("sqref");
        } else {
            collection.set_attr("sqref", shifted);
        }
    }
    for scenario in collection.elements_mut().filter(|element| element.is(Local("scenario"))) {
        for cell in scenario.elements_mut().filter(|element| element.is(Local("inputCells"))) {
            if matches!(cell.attr("deleted"), Some("1" | "true")) {
                continue;
            }
            let Some(address) = cell.attr("r") else {
                continue;
            };
            let target = worksheet::cell_ref(address)?;
            match shift.point(target)? {
                Some(position) if position != target => cell.set_attr("r", worksheet::reference(position)),
                None => cell.set_attr("deleted", "1"),
                _ => {}
            }
        }
    }
    Ok(())
}

fn shift_page_breaks(section: &mut El, shift: Shift) -> Result<(), Error> {
    if !shift.whole_lines() {
        return Ok(());
    }
    let aligned = section.is(Local("rowBreaks")) == shift.vertical;
    let mut output = Vec::with_capacity(section.children.len());
    let mut manual = 0;
    let mut count = 0;
    for mut child in std::mem::take(&mut section.children) {
        if let Node::El(entry) = &mut child
            && entry.is(Local("brk"))
        {
            if aligned {
                let Some(index) = entry
                    .attr("id")
                    .and_then(|id| id.parse::<u32>().ok())
                    .filter(|&i| i < shift.axis_limit())
                else {
                    return Err(Error::Edit(
                        "A worksheet page break has an invalid position.",
                    ));
                };
                let Some((new_index, _)) = shift
                    .point(shift.orient((index, 0)))?
                    .map(|pos| shift.orient(pos))
                else {
                    continue;
                };
                entry.set_attr("id", new_index);
            } else {
                let interval = |name| entry.attr(name).and_then(|value| value.parse::<u32>().ok());
                if let (Some(first), Some(last)) = (interval("min"), interval("max")) {
                    if first > last || last >= shift.axis_limit() {
                        return Err(Error::Edit("A worksheet page break has an invalid range."));
                    }
                    if last != shift.axis_limit() - 1 || first != 0 {
                        let Some((first, last)) = shift.interval(first, last)? else {
                            continue;
                        };
                        entry.set_attr("min", first);
                        entry.set_attr("max", last);
                    }
                }
            }
            count += 1;
            manual += usize::from(matches!(entry.attr("man"), Some("1" | "true")));
        }
        output.push(child);
    }
    section.children = output;
    section.set_attr("count", count);
    section.set_attr("manualBreakCount", manual);
    Ok(())
}

fn update_dimension(dimension: &mut El, shift: Shift) -> Result<(), Error> {
    let Some(original) = dimension.attr("ref") else {
        return Ok(());
    };
    let (first, last) = range_coords(original)?;
    // A dimension is cached, may cover the full grid, and never contains data.
    // Clip it at the boundary independently from the checked cell moves.
    let mapped_last = shift.point(last).ok().flatten().unwrap_or(last);
    let mapped_first = shift.point(first).ok().flatten().unwrap_or(first);
    let top = (mapped_first.0.min(first.0), mapped_first.1.min(first.1));
    let end = (mapped_last.0.max(top.0), mapped_last.1.max(top.1));
    dimension.set_attr("ref", print_range(top, end));
    Ok(())
}

fn shift_columns(sheet: &mut El, shift: Shift) -> Result<(), Error> {
    if shift.vertical || !shift.whole_lines() {
        return Ok(());
    }
    for cols in sheet.elements_mut().filter(|el| el.is(Local("cols"))) {
        let mut output = Vec::with_capacity(cols.children.len());
        for node in std::mem::take(&mut cols.children) {
            let mut col = match node {
                Node::El(el) if el.is(Local("col")) => el,
                other => {
                    output.push(other);
                    continue;
                }
            };
            let first = column_bound(&col, "min")?;
            let last = column_bound(&col, "max")?;
            // A trailing column formatting span can end at XFD without occupying data.
            let interval = shift.property_interval(first, last);
            if let Some((first, last)) = interval {
                col.set_attr("min", first + 1);
                col.set_attr("max", last + 1);
                output.push(Node::El(col));
            }
        }
        cols.children = output;
    }
    Ok(())
}

fn column_bound(col: &El, attr: &str) -> Result<u32, Error> {
    col.attr(attr)
        .and_then(|value| value.parse::<u32>().ok())
        .and_then(|v| v.checked_sub(1))
        .filter(|&i| i < worksheet::MAX_COLUMNS)
        .ok_or(Error::Edit("A worksheet column span is invalid."))
}

fn shift_views(views: &mut El, shift: Shift) -> Result<(), Error> {
    for view in views
        .elements_mut()
        .filter(|view| view.is(Local("sheetView")))
    {
        shift_view_anchor(view, "topLeftCell", shift);
        for element in view.elements_mut() {
            match element.local() {
                "pane" => shift_view_anchor(element, "topLeftCell", shift),
                "selection" => {
                    shift_view_anchor(element, "activeCell", shift);
                    if let Some(selected) = element.attr("sqref") {
                        let mapped = sqref(selected, shift).unwrap_or_else(|_| selected.to_owned());
                        if !mapped.is_empty() {
                            element.set_attr("sqref", mapped);
                        } else if let Some(active) = element.attr("activeCell") {
                            element.set_attr("sqref", active.to_owned());
                        } else {
                            element.remove_attr("sqref");
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn shift_view_anchor(el: &mut El, attr: &str, shift: Shift) {
    if let Some(original) = el.attr(attr)
        && let Ok(point) = worksheet::cell_ref(original)
    {
        let landed = shift.point(point).ok().flatten().unwrap_or_else(|| {
            let (offset, lane) = shift.orient(point);
            shift.orient((offset.min(shift.start), lane))
        });
        el.set_attr(attr, worksheet::reference(landed));
    }
}

fn shift_metadata_nodes(root: &mut El, shift: Shift) -> Result<(), Error> {
    let mut output = Vec::with_capacity(root.children.len());
    for mut child in std::mem::take(&mut root.children) {
        if let Node::El(el) = &mut child {
            let retain = match el.local() {
                "mergeCell" => shift_reference(el, "ref", shift)?,
                "hyperlink" => {
                    if let Some(reference) = el.attr("ref") {
                        let (first, last) = range_coords(reference)?;
                        for (first, last) in shift.rectangles(first, last)? {
                            let mut moved = el.clone();
                            moved.set_attr("ref", print_range(first, last));
                            output.push(Node::El(moved));
                        }
                        continue;
                    }
                    true
                }
                "conditionalFormatting" | "dataValidation" | "ignoredError" | "protectedRange" => {
                    shift_sqref_element(el, shift)?
                }
                "sortState" | "sortCondition" => shift_reference(el, "ref", shift)?,
                "cellWatch" => shift_reference(el, "r", shift)?,
                // All these nodes have distinct coordinate semantics and their own pass.
                "sheetData" | "autoFilter" | "sheetViews" | "cols" => {
                    output.push(child);
                    continue;
                }
                _ => true,
            };
            if !retain {
                continue;
            }
            if !el.children.is_empty() {
                shift_metadata_nodes(el, shift)?;
            }
            let counted = match el.local() {
                "mergeCells" => Some("mergeCell"),
                "dataValidations" => Some("dataValidation"),
                "hyperlinks" => Some("hyperlink"),
                _ => None,
            };
            if let Some(tag) = counted {
                let count = el.children(Local(tag)).count();
                if count == 0 {
                    continue;
                }
                if el.has_attr("count") {
                    el.set_attr("count", count);
                }
            }
        }
        output.push(child);
    }
    root.children = output;
    Ok(())
}

fn shift_sqref_element(el: &mut El, shift: Shift) -> Result<bool, Error> {
    if let Some(value) = el.attr("sqref") {
        let moved = sqref(value, shift)?;
        if moved.is_empty() {
            return Ok(false);
        }
        el.set_attr("sqref", moved);
    }
    if let Some(value) = el.child_mut(Local("sqref")) {
        let moved = sqref(&value.deep_text(), shift)?;
        if moved.is_empty() {
            return Ok(false);
        }
        put_text(value, moved);
    }
    Ok(true)
}

fn sqref(text: &str, shift: Shift) -> Result<String, Error> {
    let mut output = Vec::new();
    for item in text.split_ascii_whitespace() {
        let (first, last) = range_coords(item)?;
        for (first, last) in shift.rectangles_inner(first, last, true)? {
            output.push(print_range(first, last));
        }
    }
    Ok(output.join(" "))
}

fn shift_reference(el: &mut El, attr: &str, shift: Shift) -> Result<bool, Error> {
    let Some(value) = el.attr(attr) else {
        return Ok(true);
    };
    let (first, last) = range_coords(value)?;
    let next = shift.rectangles(first, last)?;
    match next.as_slice() {
        [] => Ok(false),
        [(first, last)] => {
            if first == last && el.is(Local("mergeCell")) {
                return Ok(false);
            }
            el.set_attr(attr, print_range(*first, *last));
            Ok(true)
        }
        _ => Err(Error::Edit(
            "The structural edit would split an existing worksheet range.",
        )),
    }
}

pub(super) fn shift_related(
    package: &mut LazyPackage<'_>,
    part: &str,
    shift: Option<Shift>,
    (host, edited): (&str, &str),
    edit: &Edit,
    replacements: &mut BTreeMap<String, Vec<u8>>,
    sheet: &mut El,
) -> Result<(), Error> {
    for relation in package.rels(part)?.list {
        if relation.external {
            continue;
        }
        let target = &relation.target;
        let replacements_key = opc::normalize(target);
        match relation.kind() {
            "table" => {
                let (mut table, _) = trees(package, target)?;
                if let Some(shift) = shift {
                    if tables::removed_table(&table, shift)? {
                        detach_table(package, part, &relation.id, replacements, sheet)?;
                        continue;
                    }
                    tables::shift_table(&mut table, sheet, shift)?;
                }
                if adjust_formula_elements(&mut table, host, edited, edit) || shift.is_some() {
                    replacements.insert(replacements_key, opc::encode_xml(&table));
                }
            }
            "comments" | "threadedComment" | "vmlDrawing" | "drawing" => {
                attachments::shift_attachment(package, &relation, sheet, shift, (host, edited, edit), replacements)?;
                if relation.kind() == "drawing" {
                    for chart in package
                        .rels(target)?
                        .list
                        .into_iter()
                        .filter(|rel| !rel.external && rel.kind() == "chart")
                    {
                        let (mut root, _) = trees(package, &chart.target)?;
                        if adjust_formula_elements(&mut root, host, edited, edit) {
                            replacements
                                .insert(opc::normalize(&chart.target), opc::encode_xml(&root));
                        }
                    }
                }
            }
            "pivotTable" if shift.is_some() => {
                let Some(shift) = shift else {
                    continue;
                };
                let (mut root, _) = trees(package, target)?;
                if let Some(location) = root.child_mut(Local("location"))
                    && let Some(reference) = location.attr("ref")
                {
                    let (first, last) = range_coords(reference)?;
                    match shift.rectangles(first, last)?.as_slice() {
                        [(new_first, new_last)]
                            if new_last.0 - new_first.0 == last.0 - first.0
                                && new_last.1 - new_first.1 == last.1 - first.1 =>
                        {
                            location.set_attr("ref", print_range(*new_first, *new_last));
                        }
                        _ => {
                            return Err(Error::Edit(
                                "Move or remove the PivotTable before changing part of its report.",
                            ));
                        }
                    }
                    replacements.insert(replacements_key, opc::encode_xml(&root));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn detach_table(
    package: &mut LazyPackage<'_>,
    worksheet: &str,
    id: &str,
    replacements: &mut BTreeMap<String, Vec<u8>>,
    sheet: &mut El,
) -> Result<(), Error> {
    let relationship_name = opc::rels_path(worksheet);
    let key = opc::normalize(&relationship_name);
    let original = match replacements.get(&key) {
        Some(bytes) => std::borrow::Cow::Borrowed(bytes.as_slice()),
        None => std::borrow::Cow::Owned(
            package
                .read(&relationship_name)?
                .ok_or(Error::Edit("The table relationship is missing."))?,
        ),
    };
    let mut relationships = xml_tree::parse(&original)
        .map_err(|_| Error::Edit("The table relationship is invalid."))?;
    relationships.children.retain(|node| !matches!(node, Node::El(rel) if rel.is(Local("Relationship")) && rel.attr("Id") == Some(id)));
    replacements.insert(key, opc::encode_xml(&relationships));
    for node in &mut sheet.children {
        if let Node::El(parts) = node
            && parts.is(Local("tableParts"))
        {
            parts.children.retain(|node| !matches!(node, Node::El(part) if part.is(Local("tablePart")) && part.attrs.iter().any(|(key, value)| key.ends_with(":id") && value == id)));
            let count = parts.children(Local("tablePart")).count();
            if count == 0 {
                *node = Node::Text(String::new());
            } else {
                parts.set_attr("count", count);
            }
        }
    }
    Ok(())
}

pub(super) fn shift_pivot_sources(
    package: &mut LazyPackage<'_>,
    workbook: &str,
    target: &str,
    shift: Shift,
    replacements: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), Error> {
    for relation in package
        .rels(workbook)?
        .list
        .into_iter()
        .filter(|rel| !rel.external && rel.kind() == "pivotCacheDefinition")
    {
        let (mut root, _) = trees(package, &relation.target)?;
        let Some(source) = root
            .child_mut(Local("cacheSource"))
            .and_then(|cache| cache.child_mut(Local("worksheetSource")))
        else {
            continue;
        };
        if !source
            .attr("sheet")
            .is_some_and(|name| gridcraft_engine::formula::same_name(name, target))
            || source.attrs.iter().any(|(key, _)| key.ends_with(":id"))
        {
            continue;
        }
        if !shift_reference(source, "ref", shift)? {
            return Err(Error::Edit(
                "The structural edit would remove the PivotTable source range.",
            ));
        }
        root.set_attr("refreshOnLoad", 1);
        replacements.insert(opc::normalize(&relation.target), opc::encode_xml(&root));
    }
    Ok(())
}
