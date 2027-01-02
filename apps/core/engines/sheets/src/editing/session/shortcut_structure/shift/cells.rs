use std::collections::BTreeMap;

use gridcraft_engine::formula::{
    adjust::{Edit, adjust_if_changed},
    parse, print,
};
use xml_tree::{El, Local, Node};

use super::{Coord, Error, Shift, print_range, put_text, range_coords, worksheet};
use crate::editing::{external_links, formula_file, qualified, translate_formula};

pub(super) fn adjusted_formula(
    source: &str,
    host: &str,
    target: &str,
    edit: &Edit,
) -> Option<String> {
    let leading_equals = source.starts_with('=');
    let input = formula_file::from_file(source.strip_prefix('=').unwrap_or(source));
    let parsed = parse(&external_links::normalize_source(&input)).ok()?;
    let changed = adjust_if_changed(&parsed, host, target, edit)?;
    let mut result = formula_file::to_file(&print(&changed)).into_owned();
    if leading_equals {
        result.insert(0, '=');
    }
    Some(result)
}

fn shared_formulas(data: &El) -> Result<BTreeMap<u32, (Coord, String)>, Error> {
    let mut shared = BTreeMap::new();
    let mut next_row = 0;
    for row in data.children(Local("row")) {
        let row_number = worksheet::row_number(row, &mut next_row)?;
        let mut next_column = 0;
        for cell in row.children(Local("c")) {
            let column = worksheet::cell_column(cell, row_number, &mut next_column)?;
            let Some(formula) = cell.child(Local("f")) else {
                continue;
            };
            if formula.attr("t") != Some("shared") {
                continue;
            }
            let source = formula.deep_text();
            if source.is_empty() {
                continue;
            }
            let id = shared_id(formula)?;
            if shared.insert(id, ((row_number, column), source)).is_some() {
                return Err(Error::Edit("A shared formula has more than one base cell."));
            }
        }
    }
    Ok(shared)
}

fn shared_id(formula: &El) -> Result<u32, Error> {
    formula
        .attr("si")
        .and_then(|index| index.parse().ok())
        .ok_or(Error::Edit("A shared formula has no valid index."))
}

fn check_fixed_ranges(data: &El, shift: Shift) -> Result<(), Error> {
    for formula in data
        .children(Local("row"))
        .flat_map(|row| row.children(Local("c")))
        .filter_map(|cell| cell.child(Local("f")))
        .filter(|formula| matches!(formula.attr("t"), Some("array" | "dataTable")))
    {
        let Some(reference) = formula.attr("ref") else {
            continue;
        };
        let (first, last) = range_coords(reference)?;
        match shift.rectangles(first, last)?.as_slice() {
            [] => {}
            [(new_first, new_last)]
                if new_last.0 - new_first.0 == last.0 - first.0
                    && new_last.1 - new_first.1 == last.1 - first.1 => {}
            _ => {
                return Err(Error::Edit(
                    "The structural edit would change only part of an array formula or data table.",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn adjust(
    sheet: &mut El,
    host: &str,
    target: &str,
    edit: &Edit,
    shift: Option<Shift>,
) -> Result<bool, Error> {
    let Some(data) = sheet.child_mut(Local("sheetData")) else {
        return Ok(false);
    };
    let shared = shared_formulas(data)?;
    let Some(shift) = shift else {
        let mut changed = false;
        let mut next_row = 0;
        for child in &mut data.children {
            let Node::El(row) = child else {
                continue;
            };
            if !row.is(Local("row")) {
                continue;
            }
            let row_number = worksheet::row_number(row, &mut next_row)?;
            let mut next_column = 0;
            for child in &mut row.children {
                let Node::El(cell) = child else {
                    continue;
                };
                if !cell.is(Local("c")) {
                    continue;
                }
                let col = worksheet::cell_column(cell, row_number, &mut next_column)?;
                changed |= adjust_cell(cell, &shared, (row_number, col), host, target, edit, None)?;
            }
        }
        return Ok(changed);
    };
    check_fixed_ranges(data, shift)?;
    let tag = qualified(data, "row");
    let mut rows = BTreeMap::<u32, (El, BTreeMap<u32, El>)>::new();
    let mut tail = Vec::new();
    let mut next_row = 0;
    let whole_rows = shift.vertical && shift.whole_lines();
    for child in std::mem::take(&mut data.children) {
        let mut row = match child {
            Node::El(row) if row.is(Local("row")) => row,
            Node::Text(text) if text.trim().is_empty() => continue,
            other => {
                tail.push(other);
                continue;
            }
        };
        let row_number = worksheet::row_number(&row, &mut next_row)?;
        let target_row = if whole_rows {
            shift.point((row_number, 0))?.map(|p| p.0)
        } else {
            Some(row_number)
        };
        let Some(target_row) = target_row else {
            continue;
        };
        let mut next_column = 0;
        let mut row_tail = Vec::new();
        for child in std::mem::take(&mut row.children) {
            let mut cell = match child {
                Node::El(cell) if cell.is(Local("c")) => cell,
                Node::Text(text) if text.trim().is_empty() => continue,
                other => {
                    row_tail.push(other);
                    continue;
                }
            };
            let col = worksheet::cell_column(&cell, row_number, &mut next_column)?;
            let from = (row_number, col);
            let Some(to) = shift.point(from)? else {
                continue;
            };
            adjust_cell(&mut cell, &shared, from, host, target, edit, Some(shift))?;
            cell.set_attr("r", worksheet::reference(to));
            let (_, cells) = rows
                .entry(to.0)
                .or_insert_with(|| (El::new(&tag), BTreeMap::new()));
            if cells.insert(to.1, cell).is_some() {
                return Err(Error::Edit(
                    "The structural edit would overlap worksheet cells.",
                ));
            }
        }
        row.set_attr("r", target_row + 1);
        row.remove_attr("spans");
        row.children = row_tail;
        rows.entry(target_row)
            .or_insert_with(|| (El::new(&tag), BTreeMap::new()))
            .0 = row;
    }
    data.children
        .extend(rows.into_iter().filter_map(|(number, (mut row, cells))| {
            let has_metadata =
                row.attrs.iter().any(|(key, _)| key != "r") || !row.children.is_empty();
            if cells.is_empty() && !has_metadata {
                return None;
            }
            row.set_attr("r", number + 1);
            row.children.splice(..0, cells.into_values().map(Node::El));
            Some(Node::El(row))
        }));
    data.children.extend(tail);
    Ok(true)
}

fn adjust_cell(
    cell: &mut El,
    shared: &BTreeMap<u32, (Coord, String)>,
    from: Coord,
    host: &str,
    target: &str,
    edit: &Edit,
    shift: Option<Shift>,
) -> Result<bool, Error> {
    let Some(formula) = cell.child_mut(Local("f")) else {
        return Ok(false);
    };
    let mut source = formula.deep_text();
    let shared_formula = formula.attr("t") == Some("shared");
    if shared_formula && source.is_empty() {
        let (anchor, original) = shared
            .get(&shared_id(formula)?)
            .ok_or(Error::Edit("A shared formula has no base cell."))?;
        let translated = translate_formula(&formula_file::from_file(original), *anchor, from)?;
        source = formula_file::to_file(&translated).into_owned();
    }
    let changed = adjusted_formula(&source, host, target, edit);
    let mut data_inputs_changed = false;
    if formula.attr("t") == Some("dataTable") {
        for (reference, deleted) in [("r1", "del1"), ("r2", "del2")] {
            let Some(updated) = formula
                .attr(reference)
                .and_then(|source| adjusted_formula(source, host, target, edit))
            else {
                continue;
            };
            if updated == "#REF!" {
                formula.remove_attr(reference);
                formula.set_attr(deleted, 1);
            } else {
                formula.set_attr(reference, updated);
            }
            data_inputs_changed = true;
        }
    }
    // Flatten shared groups before moving any member. Otherwise a moved or deleted
    // master can leave followers pointing to a different relative origin.
    if shared_formula {
        formula.remove_attr("t");
        formula.remove_attr("si");
        formula.remove_attr("ref");
    }
    let mut range_changed = false;
    if let Some(shift) = shift
        && let Some(reference) = formula.attr("ref")
    {
        let (first, last) = range_coords(reference)?;
        let next = shift.rectangles(first, last)?;
        if let [(new_first, new_last)] = next.as_slice() {
            let reference = print_range(*new_first, *new_last);
            range_changed = formula.attr("ref") != Some(reference.as_str());
            if range_changed {
                formula.set_attr("ref", reference);
            }
        } else {
            return Err(Error::Edit(
                "This edit would split an array formula or data table.",
            ));
        }
    }
    let formula_changed = changed.is_some();
    if shared_formula || formula_changed {
        put_text(formula, changed.unwrap_or(source));
    }
    Ok(shared_formula || formula_changed || range_changed || data_inputs_changed)
}
