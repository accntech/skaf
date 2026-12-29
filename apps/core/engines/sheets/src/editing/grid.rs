use std::collections::btree_map::Range;

use xml_tree::{El, Node};

use super::formula::Scalar;
use super::{CellEdits, Coord, StoredValue, qualified};
use crate::Error;

const MAX_ROWS: u32 = 1_048_576;
const MAX_COLUMNS: u32 = 16_384;

pub(super) fn coordinate(row: u32, column: u32) -> Result<Coord, Error> {
    if row >= MAX_ROWS || column >= MAX_COLUMNS {
        return Err(Error::Edit("The cell is outside the Excel worksheet grid."));
    }
    Ok((row, column))
}

pub(super) fn cell_ref(value: &str) -> Result<Coord, Error> {
    let invalid = || Error::Edit("Invalid worksheet cell reference.");
    let value = value.strip_prefix('$').unwrap_or(value);
    let index = value
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .ok_or_else(invalid)?;
    let (letters, row) = value.split_at(index);
    if letters.is_empty() || letters.len() > 3 {
        return Err(invalid());
    }
    let column = letters.bytes().fold(0u32, |n, c| {
        n * 26 + u32::from(c.to_ascii_uppercase() - b'A' + 1)
    });
    let row: u32 = row
        .strip_prefix('$')
        .unwrap_or(row)
        .parse()
        .map_err(|_| invalid())?;
    coordinate(row.checked_sub(1).ok_or_else(invalid)?, column - 1)
}

fn row_number(row: &El, next: &mut u32) -> Result<u32, Error> {
    let index = match row.attr("r") {
        Some(number) => number
            .parse::<u32>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .ok_or(Error::Edit("Invalid worksheet row number."))?,
        None => *next,
    };
    coordinate(index, 0)?;
    if index < *next {
        return Err(Error::Edit(
            "Worksheet rows are duplicated or out of order.",
        ));
    }
    *next = index + 1;
    Ok(index)
}

fn cell_column(cell: &El, row: u32, next: &mut u32) -> Result<u32, Error> {
    let position = match cell.attr("r") {
        Some(reference) => cell_ref(reference)?,
        None => coordinate(row, *next)?,
    };
    if position.0 != row || position.1 < *next {
        return Err(Error::Edit(
            "Worksheet cell references are duplicated or out of order.",
        ));
    }
    *next = position.1 + 1;
    Ok(position.1)
}

fn sheet_data(sheet: &El) -> Result<&El, Error> {
    if !sheet.is("x:worksheet") || sheet.children("x:sheetData").count() != 1 {
        return Err(Error::Edit("Missing or ambiguous sheet data."));
    }
    sheet
        .child("x:sheetData")
        .ok_or(Error::Edit("Missing sheet data."))
}

pub(super) fn visit_region(
    sheet: &El,
    rows: std::ops::Range<u32>,
    columns: std::ops::Range<u32>,
    mut visit: impl FnMut(u32, u32, &El, bool) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut next_row = 0;
    for row in sheet_data(sheet)?.children("x:row") {
        let index = row_number(row, &mut next_row)?;
        if index >= rows.end {
            break;
        }
        if index < rows.start {
            continue;
        }
        let mut next_column = 0;
        for cell in row.children("x:c") {
            let column = cell_column(cell, index, &mut next_column)?;
            if column >= columns.end {
                break;
            }
            if column >= columns.start {
                visit(
                    index,
                    column,
                    cell,
                    matches!(row.attr("hidden"), Some("true" | "1")),
                )?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Default)]
pub(super) struct TargetRules {
    protected: bool,
    merges: Vec<(Coord, Coord)>,
}

impl TargetRules {
    pub fn read(sheet: &El) -> Result<Self, Error> {
        let protected = sheet
            .child("x:sheetProtection")
            .is_some_and(|p| !matches!(p.attr("sheet"), Some("0" | "false")));
        let mut merges = Vec::new();
        if let Some(items) = sheet.child("x:mergeCells") {
            for item in items.children("x:mergeCell") {
                let (first, last) = item
                    .attr("ref")
                    .and_then(|value| value.split_once(':'))
                    .ok_or(Error::Edit("Invalid merged cell range."))?;
                merges.push((cell_ref(first)?, cell_ref(last)?));
            }
        }
        Ok(Self { protected, merges })
    }
    pub fn check(&self, position: Coord) -> Result<(), Error> {
        if self.protected {
            return Err(Error::Edit("The worksheet is protected."));
        }
        for &(first, last) in &self.merges {
            if first != position
                && (first.0..=last.0).contains(&position.0)
                && (first.1..=last.1).contains(&position.1)
            {
                return Err(Error::Edit("Use the first cell in the merged range."));
            }
        }
        Ok(())
    }
}

pub(super) fn check_cell(cell: &El) -> Result<(), Error> {
    if cell.child("x:f").is_some() || cell.has_attr("cm") || cell.has_attr("vm") {
        return Err(Error::Edit(
            "Formula results and cells with value metadata are read-only.",
        ));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) changed: bool,
    pub(super) formulas: bool,
    pub(super) removed_shared_reference: bool,
    added_cell: bool,
}

pub(super) fn rewrite(
    original: &mut El,
    canonical: &El,
    edits: &CellEdits,
    result: impl Fn(Coord) -> Option<Scalar>,
) -> Result<Outcome, Error> {
    sheet_data(canonical)?;
    let data_index = canonical
        .children
        .iter()
        .position(|node| matches!(node, Node::El(node) if node.is("x:sheetData")))
        .ok_or(Error::Edit("Missing sheet data."))?;
    let Some(Node::El(data)) = original.children.get_mut(data_index) else {
        return Err(Error::Edit("Missing sheet data."));
    };
    let Some(Node::El(canonical_data)) = canonical.children.get(data_index) else {
        return Err(Error::Edit("Missing sheet data."));
    };
    let mut next = 0;
    let row_name = qualified(data, "row");
    let mut pending = edits.iter().peekable();
    let mut state = Outcome::default();
    let mut children = std::mem::take(&mut data.children).into_iter();
    let mut output = Vec::new();
    for (node, canonical) in children.by_ref().zip(&canonical_data.children) {
        match (node, canonical) {
            (Node::El(mut row), Node::El(canonical)) if canonical.is("x:row") => {
                let index = row_number(canonical, &mut next)?;
                while pending
                    .peek()
                    .is_some_and(|(position, _)| position.0 < index)
                {
                    let (position, _) = pending.peek().ok_or(Error::Edit("Missing staged row."))?;
                    let row = position.0;
                    append_row(
                        &mut output,
                        &row_name,
                        row,
                        edits_for_row(edits, row),
                        &mut state,
                    );
                    while pending.next_if(|(position, _)| position.0 == row).is_some() {}
                }
                rewrite_row(
                    &mut row,
                    canonical,
                    index,
                    edits_for_row(edits, index),
                    &mut state,
                    &result,
                )?;
                while pending
                    .next_if(|(position, _)| position.0 == index)
                    .is_some()
                {}
                output.push(row.into());
            }
            (node, _) => output.push(node),
        }
    }
    output.extend(children);
    while let Some((position, _)) = pending.peek() {
        let row = position.0;
        append_row(
            &mut output,
            &row_name,
            row,
            edits_for_row(edits, row),
            &mut state,
        );
        while pending.next_if(|(position, _)| position.0 == row).is_some() {}
    }
    data.children = output;
    if state.added_cell
        && let Some(index) = canonical
            .children
            .iter()
            .position(|node| matches!(node, Node::El(node) if node.is("x:dimension")))
    {
        // The optional dimension is a cached used range. Applications can
        // regenerate it from the original rows plus any inserted cells.
        original.children.remove(index);
    }
    Ok(state)
}

fn edits_for_row(edits: &CellEdits, row: u32) -> Range<'_, Coord, StoredValue> {
    edits.range((row, 0)..=(row, MAX_COLUMNS - 1))
}

fn append_row(
    output: &mut Vec<Node>,
    row_name: &str,
    index: u32,
    edits: Range<'_, Coord, StoredValue>,
    state: &mut Outcome,
) {
    let mut row = El::new(row_name).with_attr("r", index + 1);
    let cell_name = qualified(&row, "c");
    for (&position, value) in edits {
        insert_cell(&mut row.children, &cell_name, position, value, state);
    }
    if !row.children.is_empty() {
        output.push(row.into());
    }
}

fn rewrite_row(
    row: &mut El,
    canonical: &El,
    index: u32,
    edits: Range<'_, Coord, StoredValue>,
    state: &mut Outcome,
    result: &impl Fn(Coord) -> Option<Scalar>,
) -> Result<(), Error> {
    let mut pending = edits.peekable();
    let cell_name = qualified(row, "c");
    let mut next = 0;
    let mut output = Vec::with_capacity(row.children.len());
    let mut inserted = false;
    for (node, source) in std::mem::take(&mut row.children)
        .into_iter()
        .zip(&canonical.children)
    {
        let (mut cell, source) = match (node, source) {
            (Node::El(cell), Node::El(source)) if source.is("x:c") => (cell, source),
            (node, source) => {
                if matches!(source, Node::El(el) if el.is("x:extLst")) {
                    for (&position, value) in pending.by_ref() {
                        inserted |= insert_cell(&mut output, &cell_name, position, value, state);
                    }
                }
                output.push(node);
                continue;
            }
        };
        let column = cell_column(source, index, &mut next)?;
        while let Some((&position, value)) = pending.next_if(|(position, _)| position.1 < column) {
            inserted |= insert_cell(&mut output, &cell_name, position, value, state);
        }
        if let Some((_, value)) = pending.next_if(|(position, _)| position.1 == column) {
            check_cell(source)?;
            state.changed = true;
            state.removed_shared_reference |= source.attr("t") == Some("s");
            clear_value(&mut cell, source);
            write_cell(&mut cell, value);
        } else if let Some(formula) = source.child("x:f") {
            if !matches!(formula.attr("t"), None | Some("normal" | "shared")) {
                return Err(Error::Edit(
                    "Array formulas and data tables require a spreadsheet application.",
                ));
            }
            state.formulas = true;
            let computed = result((index, column));
            if computed.is_some() || source.child("x:v").is_some() || source.child("x:is").is_some()
            {
                state.changed = true;
                state.removed_shared_reference |= source.attr("t") == Some("s");
                clear_value(&mut cell, source);
                let cached = match computed {
                    Some(Scalar::Number(n)) => Some(n.to_string()),
                    Some(Scalar::Boolean(b)) => {
                        cell.set_attr("t", "b");
                        Some(u8::from(b).to_string())
                    }
                    Some(Scalar::Text(text)) => {
                        cell.set_attr("t", "str");
                        Some(encode_text(&text))
                    }
                    Some(Scalar::Error(message)) => {
                        cell.set_attr("t", "e");
                        Some(message.to_owned())
                    }
                    _ => None,
                };
                if let Some(text) = cached {
                    let pos = source
                        .children
                        .iter()
                        .take_while(|n| !matches!(n,Node::El(e) if e.is("x:f")))
                        .count();
                    let value = El::new(qualified(&cell, "v")).with_text(text);
                    cell.children
                        .insert((pos + 1).min(cell.children.len()), value.into());
                }
            }
        }
        output.push(cell.into());
    }
    for (&position, value) in pending {
        inserted |= insert_cell(&mut output, &cell_name, position, value, state);
    }
    if inserted {
        row.remove_attr("spans");
    }
    row.children = output;
    Ok(())
}

fn clear_value(cell: &mut El, source: &El) {
    cell.remove_attr("t");
    let mut index = 0;
    cell.children.retain(|_| {
        let keep = !matches!(
            source.children.get(index),
            Some(Node::El(node)) if node.is("x:v") || node.is("x:is")
        );
        index += 1;
        keep
    });
}

fn insert_cell(
    output: &mut Vec<Node>,
    name: &str,
    position: Coord,
    value: &StoredValue,
    state: &mut Outcome,
) -> bool {
    if matches!(value, StoredValue::Blank) {
        return false;
    }
    let mut cell = El::new(name).with_attr("r", reference(position));
    write_cell(&mut cell, value);
    output.push(cell.into());
    state.changed = true;
    state.added_cell = true;
    true
}

pub(super) fn reference((row, column): Coord) -> String {
    let mut letters = [b' '; 3];
    let mut n = column + 1;
    let mut index = letters.len();
    while n != 0 {
        n -= 1;
        index -= 1;
        letters[index] = b'A' + (n % 26) as u8;
        n /= 26;
    }
    let mut label: String = letters[index..].iter().copied().map(char::from).collect();
    label.push_str(&(row + 1).to_string());
    label
}

fn write_cell(cell: &mut El, value: &StoredValue) {
    let value = match value {
        StoredValue::Text(text) => {
            cell.set_attr("t", "inlineStr");
            El::new(qualified(cell, "is")).with_child(
                El::new(qualified(cell, "t"))
                    .with_attr("xml:space", "preserve")
                    .with_text(encode_text(text)),
            )
        }
        StoredValue::Number(n) => El::new(qualified(cell, "v")).with_text(n.to_string()),
        StoredValue::Boolean(b) => {
            cell.set_attr("t", "b");
            El::new(qualified(cell, "v")).with_text(if *b { "1" } else { "0" })
        }
        StoredValue::Blank => return,
    };
    // A cell's extension list follows its value.
    cell.children.insert(0, value.into());
}

fn escape_unit(value: &str) -> Option<u16> {
    let unit = value.get(..7)?;
    let hex = unit.strip_prefix("_x")?.strip_suffix('_')?;
    hex.bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| u16::from_str_radix(hex, 16).ok())
        .flatten()
}

fn encode_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for (offset, ch) in text.char_indices() {
        if ch == '_' && escape_unit(&text[offset..]).is_some() {
            output.push_str("_x005F_");
        } else {
            output.push(ch);
        }
    }
    output
}

pub(super) fn decode_text(mut text: &str) -> String {
    let mut utf16 = Vec::new();
    while let Some(index) = text.find('_') {
        utf16.extend(text[..index].encode_utf16());
        text = &text[index..];
        if let Some(unit) = escape_unit(text) {
            utf16.push(unit);
            text = &text[7..];
        } else {
            utf16.push(u16::from(b'_'));
            text = &text[1..];
        }
    }
    utf16.extend(text.encode_utf16());
    String::from_utf16_lossy(&utf16)
}

pub(super) fn rich_string(container: &El) -> String {
    let mut output = String::new();
    for item in container.elements() {
        if item.is("x:t") {
            output.push_str(&decode_text(&item.text()));
        } else if item.is("x:r")
            && let Some(text) = item.child("x:t")
        {
            output.push_str(&decode_text(&text.text()));
        }
    }
    output
}
