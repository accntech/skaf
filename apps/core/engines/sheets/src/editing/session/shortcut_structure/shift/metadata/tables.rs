use std::collections::BTreeSet;

use xml_tree::{El, Local, Node};

use super::{Error, Shift, print_range, qualified, range_coords, shift_reference, worksheet};

pub(super) fn shift_table(table: &mut El, sheet: &mut El, shift: Shift) -> Result<(), Error> {
    let (first, last) = range_coords(
        table
            .attr("ref")
            .ok_or(Error::Edit("The table has no range."))?,
    )?;
    let next = shift.rectangles(first, last)?;
    let [(new_first, new_last)] = next.as_slice() else {
        return Err(Error::Edit(
            "Choose entire table rows or columns for an edit through a table.",
        ));
    };
    if (*new_first, *new_last) == (first, last) {
        return Ok(());
    }
    let header = table.attr("headerRowCount") != Some("0");
    let totals = table
        .attr("totalsRowCount")
        .is_some_and(|count| count != "0");
    if shift.vertical && !shift.insert {
        if (header && shift.point(first)?.is_none()) || (totals && shift.point(last)?.is_none()) {
            return Err(Error::Edit(
                "The table header or totals row must stay with its table.",
            ));
        }
        if new_last.0 - new_first.0 + 1 <= u32::from(header) + u32::from(totals) {
            return Err(Error::Edit("Keep at least one data row in the table."));
        }
    }
    let width = last.1 - first.1 + 1;
    let new_width = new_last.1 - new_first.1 + 1;
    if !shift.vertical && width != new_width {
        let Some(columns) = table.child_mut(Local("tableColumns")) else {
            return Err(Error::Edit("The table is missing its column schema."));
        };
        if columns.children(Local("tableColumn")).count() != width as usize {
            return Err(Error::Edit(
                "The table column schema does not match its range.",
            ));
        }
        if shift.insert {
            let index = shift.start - first.1;
            let mut used_names: BTreeSet<_> = columns
                .children(Local("tableColumn"))
                .filter_map(|el| el.attr("name"))
                .map(str::to_lowercase)
                .collect();
            let mut id = columns
                .children(Local("tableColumn"))
                .filter_map(|el| el.attr("id").and_then(|id| id.parse::<u32>().ok()))
                .max()
                .unwrap_or_default();
            let mut generated = 1;
            let mut additions = Vec::new();
            for col in shift.start..=shift.end {
                let name = loop {
                    let candidate = format!("Column{generated}");
                    generated += 1;
                    if used_names.insert(candidate.to_lowercase()) {
                        break candidate;
                    }
                };
                id = id
                    .checked_add(1)
                    .ok_or(Error::Edit("The table has too many column identifiers."))?;
                if header {
                    write_header(sheet, (new_first.0, col), &name)?;
                }
                additions.push(Node::El(
                    El::new(qualified(columns, "tableColumn"))
                        .with_attr("id", id)
                        .with_attr("name", name),
                ));
            }
            let at = columns
                .children
                .iter()
                .enumerate()
                .filter(|(_, n)| matches!(n, Node::El(el) if el.is(Local("tableColumn"))))
                .nth(index as usize)
                .map_or(columns.children.len(), |(i, _)| i);
            columns.children.splice(at..at, additions);
        } else {
            let mut col = first.1;
            columns.children.retain(|node| {
                if !matches!(node, Node::El(el) if el.is(Local("tableColumn"))) {
                    return true;
                }
                let retain = !(shift.start..=shift.end).contains(&col);
                col += 1;
                retain
            });
        }
        columns.set_attr("count", new_width);
    }
    if let Some(filter) = table.child_mut(Local("autoFilter")) {
        shift_filter(filter, shift)?;
    }
    rewrite_sort(table, shift)?;
    table.set_attr("ref", print_range(*new_first, *new_last));
    Ok(())
}

pub(super) fn removed_table(table: &El, shift: Shift) -> Result<bool, Error> {
    let (first, last) = range_coords(
        table
            .attr("ref")
            .ok_or(Error::Edit("The table has no range."))?,
    )?;
    Ok(shift.rectangles(first, last)?.is_empty())
}

pub(super) fn shift_filter(filter: &mut El, shift: Shift) -> Result<(), Error> {
    let Some(reference) = filter.attr("ref") else {
        return Ok(());
    };
    let (first, last) = range_coords(reference)?;
    let next = shift.rectangles(first, last)?;
    let [(new_first, new_last)] = next.as_slice() else {
        return Err(Error::Edit(
            "The edit would split or remove an AutoFilter range.",
        ));
    };
    if (*new_first, *new_last) == (first, last) {
        return Ok(());
    }
    if shift.vertical && shift.point(first)?.is_none() {
        return Err(Error::Edit(
            "Remove the AutoFilter before deleting its header.",
        ));
    }
    if !shift.vertical {
        let mut children = Vec::with_capacity(filter.children.len());
        for mut node in std::mem::take(&mut filter.children) {
            if let Node::El(column) = &mut node
                && column.is(Local("filterColumn"))
            {
                let index = column
                    .attr("colId")
                    .and_then(|v| v.parse::<u32>().ok())
                    .and_then(|v| first.1.checked_add(v))
                    .filter(|&v| v <= last.1)
                    .ok_or(Error::Edit("The AutoFilter column is outside its range."))?;
                let Some((_, column_index)) = shift.point((first.0, index))? else {
                    continue;
                };
                column.set_attr("colId", column_index - new_first.1);
            }
            children.push(node);
        }
        filter.children = children;
    }
    filter.set_attr("ref", print_range(*new_first, *new_last));
    rewrite_sort(filter, shift)
}

fn rewrite_sort(root: &mut El, shift: Shift) -> Result<(), Error> {
    for child in &mut root.children {
        if let Node::El(sort) = child
            && sort.is(Local("sortState"))
        {
            if !shift_reference(sort, "ref", shift)? {
                *child = Node::Text(String::new());
                continue;
            }
            for item in &mut sort.children {
                if let Node::El(condition) = item
                    && condition.is(Local("sortCondition"))
                    && !shift_reference(condition, "ref", shift)?
                {
                    *item = Node::Text(String::new());
                }
            }
        }
    }
    Ok(())
}

fn write_header(sheet: &mut El, position: (u32, u32), name: &str) -> Result<(), Error> {
    let Some(data) = sheet.child_mut(Local("sheetData")) else {
        return Err(Error::Edit("The table worksheet has no data."));
    };
    let row_tag = qualified(data, "row");
    let row_number = position.0 + 1;
    let at = data.children.iter().position(|node| matches!(node, Node::El(el) if el.is(Local("row")) && el.attr("r").and_then(|x| x.parse::<u32>().ok()).is_some_and(|r| r >= row_number)))
        .unwrap_or(data.children.len());
    if !matches!(data.children.get(at), Some(Node::El(el)) if el.attr("r").and_then(|x| x.parse::<u32>().ok()) == Some(row_number))
    {
        data.children
            .insert(at, Node::El(El::new(row_tag).with_attr("r", row_number)));
    }
    let Some(Node::El(row)) = data.children.get_mut(at) else {
        return Err(Error::Edit("The table header row is missing."));
    };
    let col_index = row.children.iter().position(|node| matches!(node, Node::El(el) if el.is(Local("c")) && el.attr("r").and_then(|r| worksheet::cell_ref(r).ok()).is_some_and(|(_,col)| col >= position.1)))
        .unwrap_or(row.children.len());
    let cell = El::new(qualified(row, "c"))
        .with_attr("r", worksheet::reference(position))
        .with_attr("t", "inlineStr")
        .with_child(
            El::new(qualified(row, "is"))
                .with_child(El::new(qualified(row, "t")).with_text(worksheet::encode_text(name))),
        );
    row.children.insert(col_index, Node::El(cell));
    Ok(())
}
