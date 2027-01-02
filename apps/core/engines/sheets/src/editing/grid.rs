use std::collections::{BTreeMap, btree_map::Range};

use xml_tree::{El, Local, Node};

use super::formula::Scalar;
use super::style::CellMerge;
use super::{CellEdits, Coord, SavedCell, StoredValue, qualified};
use crate::Error;

pub(super) const MAX_ROWS: u32 = 1_048_576;
pub(super) const MAX_COLUMNS: u32 = 16_384;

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

pub(super) fn row_number(row: &El, next: &mut u32) -> Result<u32, Error> {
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

pub(super) fn cell_column(cell: &El, row: u32, next: &mut u32) -> Result<u32, Error> {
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
    has_protection_credentials: bool,
    merges: Vec<(Coord, Coord)>,
}

impl TargetRules {
    pub fn read(sheet: &El) -> Result<Self, Error> {
        let protected = sheet.children("x:sheetProtection")
            .any(|p| !matches!(p.attr("sheet"), Some("0" | "false")));
        let has_protection_credentials = sheet.children("x:sheetProtection").any(|p| {
            ["password", "algorithmName", "hashValue", "saltValue", "spinCount"]
                .iter().any(|attribute| p.has_attr(*attribute))
        });
        let mut merges = Vec::new();
        if let Some(items) = sheet.child("x:mergeCells") {
            for item in items.children("x:mergeCell") {
                merges.push(merge_coordinates(item)?);
            }
        }
        Ok(Self { protected, has_protection_credentials, merges })
    }
    pub fn merges(&self) -> &[(Coord, Coord)] {
        &self.merges
    }
    pub fn check_protection(&self) -> Result<(), Error> {
        if self.protected {
            return Err(Error::Edit("The worksheet is protected."));
        }
        Ok(())
    }

    pub fn has_protection_credentials(&self) -> bool {
        self.has_protection_credentials
    }
}

fn merge_coordinates(item: &El) -> Result<(Coord, Coord), Error> {
    let (first, last) = item.attr("ref").and_then(|value| value.split_once(':'))
        .ok_or(Error::Edit("Invalid merged cell range."))?;
    Ok((cell_ref(first)?, cell_ref(last)?))
}

fn column_interval(col: &El) -> Option<(u32, u32)> {
    let first = col.attr("min")?.parse::<u32>().ok()?;
    let last = col.attr("max")?.parse::<u32>().ok()?;
    (first > 0 && first <= last && last <= MAX_COLUMNS).then_some((first, last))
}

pub(super) fn column_style_ids(sheet: &El) -> impl Iterator<Item = (u32, u32)> + '_ {
    let mut next = 1;
    sheet.children("x:cols").flat_map(|cols| cols.children("x:col"))
        .filter_map(move |col| {
            let (first, last) = column_interval(col)?;
            let id = col.attr("style")?.parse::<u32>().ok()?;
            let start = first.max(next);
            next = next.max(last + 1);
            Some((start..=last).map(move |column| (column - 1, id)))
        })
        .flatten()
}

pub(super) fn write_column_styles(sheet: &mut El, styles: &BTreeMap<u32, u32>) {
    write_column_properties(sheet, styles, |col, id| col.with_attr("style", id));
}

pub(super) fn write_column_widths(sheet: &mut El, widths: &BTreeMap<u32, u32>) {
    write_column_properties(sheet, widths, |mut col, units| {
        col.set_attr("width", f64::from(units) / 256.);
        col.set_attr("customWidth", 1);
        col.remove_attr("bestFit");
        if units == 0 {
            col.set_attr("hidden", 1);
        } else {
            col.remove_attr("hidden");
        }
        col
    });
}

pub(super) fn write_column_properties<T: Copy + PartialEq>(
    sheet: &mut El,
    settings: &BTreeMap<u32, T>,
    apply: impl Fn(El, T) -> El,
) {
    if settings.is_empty() {
        return;
    }
    let mut cols = El::new(qualified(sheet, "cols"));
    let mut found = false;
    sheet.children.retain_mut(|node| {
        let Node::El(element) = node else { return true };
        if !element.is(Local("cols")) {
            return true;
        }
        if found {
            cols.children.append(&mut element.children);
            return false;
        }
        found = true;
        std::mem::swap(&mut cols, element);
        true
    });
    let mut pending = settings.clone();
    let mut output = Vec::new();
    for node in std::mem::take(&mut cols.children) {
        let Node::El(col) = &node else { output.push(node); continue };
        let Some((first, last)) = column_interval(col).filter(|_| col.is(Local("col"))) else {
            output.push(node);
            continue;
        };
        let mut start = first;
        for (&column, &value) in settings.range((first - 1)..last) {
            pending.remove(&column);
            let column = column + 1;
            if start < column {
                output.push(column_segment(col, start, column - 1).into());
            }
            output.push(apply(column_segment(col, column, column), value).into());
            start = column + 1;
        }
        if start == first {
            output.push(node);
        } else if start <= last {
            output.push(column_segment(col, start, last).into());
        }
    }
    let col = El::new(qualified(&cols, "col"));
    let mut gaps = pending.into_iter().peekable();
    while let Some((first, value)) = gaps.next() {
        let mut last = first;
        while last - first < 1023
            && gaps.next_if(|&(column, next)| column == last + 1 && next == value).is_some()
        {
            last += 1;
        }
        output.push(apply(column_segment(&col, first + 1, last + 1), value).into());
    }
    output.sort_by_key(|node| match node {
        Node::El(col) => column_interval(col).map_or(u32::MAX, |(first, _)| first),
        _ => u32::MAX,
    });
    cols.children = output;
    if let Some(existing) = sheet.child_mut(Local("cols")) {
        *existing = cols;
    } else if let Some(index) = sheet.children.iter()
        .position(|node| matches!(node, Node::El(el) if el.is(Local("sheetData"))))
    {
        sheet.children.insert(index, cols.into());
    }
}

fn column_segment(col: &El, first: u32, last: u32) -> El {
    col.clone().with_attr("min", first).with_attr("max", last)
}

pub(super) fn write_tab_color(sheet: &mut El, color: Option<u32>) {
    if let Some(properties) = sheet.child_mut(Local("sheetPr")) {
        properties
            .children
            .retain(|node| !matches!(node, Node::El(el) if el.is(Local("tabColor"))));
        if let Some(rgb) = color {
            let tab_color = tab_color_element(properties, rgb);
            properties.children.insert(0, tab_color.into());
        }
    } else if let Some(rgb) = color {
        let properties = El::new(qualified(sheet, "sheetPr"));
        let tab_color = tab_color_element(&properties, rgb);
        sheet
            .children
            .insert(0, properties.with_child(tab_color).into());
    }
}

fn tab_color_element(properties: &El, rgb: u32) -> El {
    El::new(qualified(properties, "tabColor")).with_attr("rgb", format!("FF{rgb:06X}"))
}

pub(super) fn write_merges(sheet: &mut El, merges: &[CellMerge]) {
    let mut expected: std::collections::BTreeSet<_> = merges.iter().map(|merge| {
        ((merge.first_row, merge.first_col), (merge.last_row, merge.last_col))
    }).collect();
    let index = sheet.children.iter().position(|node| matches!(node, Node::El(el) if el.is(Local("mergeCells"))));
    let index = index.unwrap_or_else(|| {
        // SpreadsheetML places mergeCells before these optional worksheet sections.
        let index = sheet.children.iter().position(|node| matches!(node, Node::El(el) if matches!(el.local(),
            "phoneticPr" | "conditionalFormatting" | "dataValidations" | "hyperlinks" | "printOptions"
            | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks" | "customProperties"
            | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing" | "legacyDrawing" | "legacyDrawingHF"
            | "drawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst"
        ))).unwrap_or(sheet.children.len());
        sheet.children.insert(index, El::new(qualified(sheet, "mergeCells")).into());
        index
    });
    let Node::El(list) = &mut sheet.children[index] else { return };
    list.children.retain(|node| {
        let Node::El(merge) = node else { return true };
        if !merge.is(Local("mergeCell")) {
            return true;
        }
        merge_coordinates(merge).is_ok_and(|((r1, c1), (r2, c2))| {
            expected.remove(&((r1.min(r2), c1.min(c2)), (r1.max(r2), c1.max(c2))))
        })
    });
    let name = qualified(list, "mergeCell");
    for (first, last) in expected {
        list.children.push(El::new(&name).with_attr("ref", format!("{}:{}", reference(first), reference(last))).into());
    }
    if merges.is_empty() {
        sheet.children.remove(index);
    } else {
        list.set_attr("count", merges.len());
    }
}

pub(super) fn check_cell(cell: &El) -> Result<(), Error> {
    let special_formula = cell
        .child("x:f")
        .is_some_and(|f| !matches!(f.attr("t"), None | Some("normal")) || f.has_attr("ref"));
    if special_formula || cell.has_attr("cm") || cell.has_attr("vm") {
        return Err(Error::Edit(
            "Shared or array formulas and cells with value metadata are read-only.",
        ));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) changed: bool,
    pub(super) formulas: bool,
    pub(super) removed_shared_reference: bool,
    pub(super) formula_changed: bool,
    added_cell: bool,
}

pub(super) fn rewrite(
    original: &mut El,
    canonical: &El,
    edits: &CellEdits,
    refresh_formulas: bool,
    column_style: impl Fn(Coord) -> Option<u32>,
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
                        &result,
                    );
                    while pending.next_if(|(position, _)| position.0 == row).is_some() {}
                }
                rewrite_row(
                    &mut row,
                    canonical,
                    index,
                    edits_for_row(edits, index),
                    &mut state,
                    refresh_formulas,
                    &column_style,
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
            &result,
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

fn edits_for_row(edits: &CellEdits, row: u32) -> Range<'_, Coord, SavedCell> {
    edits.range((row, 0)..=(row, MAX_COLUMNS - 1))
}

fn append_row(
    output: &mut Vec<Node>,
    row_name: &str,
    index: u32,
    edits: Range<'_, Coord, SavedCell>,
    state: &mut Outcome,
    result: &impl Fn(Coord) -> Option<Scalar>,
) {
    let mut row = El::new(row_name).with_attr("r", index + 1);
    let cell_name = qualified(&row, "c");
    for (&position, value) in edits {
        insert_cell(
            &mut row.children,
            &cell_name,
            position,
            value,
            state,
            result,
        );
    }
    if !row.children.is_empty() {
        output.push(row.into());
    }
}

enum CellContentEdit<'a> {
    Keep,
    Replace(&'a StoredValue),
    SpillCache(&'a Scalar),
    RefreshCache(&'a El),
}

impl<'a> CellContentEdit<'a> {
    fn select(source: &'a El, staged: Option<&'a SavedCell>, refresh_formulas: bool) -> Self {
        if let Some(cache) = staged.filter(|edit| matches!(edit.value, Some(StoredValue::Blank)))
            .and_then(|edit| edit.spill_cache.as_ref()) {
            Self::SpillCache(cache)
        } else if let Some(value) = staged.and_then(|edit| edit.value.as_ref()) {
            Self::Replace(value)
        } else if let Some(cache) = staged.and_then(|edit| edit.spill_cache.as_ref()) {
            Self::SpillCache(cache)
        } else if refresh_formulas && let Some(formula) = source.child("x:f") {
            Self::RefreshCache(formula)
        } else {
            Self::Keep
        }
    }
}

fn rewrite_row(
    row: &mut El,
    canonical: &El,
    index: u32,
    edits: Range<'_, Coord, SavedCell>,
    state: &mut Outcome,
    refresh_formulas: bool,
    column_style: &impl Fn(Coord) -> Option<u32>,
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
                        inserted |=
                            insert_cell(&mut output, &cell_name, position, value, state, result);
                    }
                }
                output.push(node);
                continue;
            }
        };
        let column = cell_column(source, index, &mut next)?;
        while let Some((&position, value)) = pending.next_if(|(position, _)| position.1 < column) {
            inserted |= insert_cell(&mut output, &cell_name, position, value, state, result);
        }
        let edit = pending.next_if(|(position, _)| position.1 == column).map(|(_, edit)| edit);
        let style = edit.and_then(|edit| edit.style).or_else(|| {
            if source.has_attr("s") { None } else { column_style((index, column)) }
        });
        if let Some(style) = style {
            cell.set_attr("s", style);
            state.changed = true;
        }
        match CellContentEdit::select(source, edit, refresh_formulas) {
            CellContentEdit::Keep => {}
            CellContentEdit::Replace(value) => {
                if edit.is_some_and(|edit| edit.replace_dynamic) && !source.has_attr("vm")
                    && source.child("x:f").and_then(|formula| formula.attr("t")) == Some("array")
                {
                    cell.remove_attr("cm");
                } else {
                    check_cell(source)?;
                }
                state.changed = true;
                state.removed_shared_reference |= source.attr("t") == Some("s");
                clear_value(&mut cell, source, true);
                let formula_changed =
                    source.child("x:f").is_some() || matches!(value, StoredValue::Formula(_));
                state.formulas |= formula_changed;
                state.formula_changed |= formula_changed;
                write_cell(&mut cell, value, || result((index, column)));
            }
            CellContentEdit::SpillCache(cache) => {
                check_cell(source)?;
                state.changed = true;
                state.removed_shared_reference |= source.attr("t") == Some("s");
                let removed_formula = source.child("x:f").is_some();
                clear_value(&mut cell, source, true);
                state.formula_changed |= removed_formula;
                state.formulas |= removed_formula;
                write_formula_cache(&mut cell, 0, cache.clone());
            }
            CellContentEdit::RefreshCache(formula) => {
                if !matches!(formula.attr("t"), None | Some("normal" | "shared" | "array")) {
                    return Err(Error::Edit(
                        "Data table formulas require a spreadsheet application.",
                    ));
                }
                state.formulas = true;
                if let Some(computed) = result((index, column)) {
                    state.changed = true;
                    state.removed_shared_reference |= source.attr("t") == Some("s");
                    let pos = source
                        .children
                        .iter()
                        .take_while(|n| !matches!(n, Node::El(e) if e.is("x:f")))
                        .count();
                    clear_value(&mut cell, source, false);
                    write_formula_cache(&mut cell, (pos + 1).min(source.children.len()), computed);
                }
            }
        }
        output.push(cell.into());
    }
    for (&position, value) in pending {
        inserted |= insert_cell(&mut output, &cell_name, position, value, state, result);
    }
    if inserted {
        row.remove_attr("spans");
    }
    row.children = output;
    Ok(())
}

fn clear_value(cell: &mut El, source: &El, clear_formula: bool) {
    cell.remove_attr("t");
    let mut index = 0;
    cell.children.retain(|_| {
        let keep = !matches!(
            source.children.get(index),
            Some(Node::El(node)) if node.is("x:v") || node.is("x:is")
                || (clear_formula && node.is("x:f"))
        );
        index += 1;
        keep
    });
}

fn insert_cell(
    output: &mut Vec<Node>,
    name: &str,
    position: Coord,
    edit: &SavedCell,
    state: &mut Outcome,
    result: &impl Fn(Coord) -> Option<Scalar>,
) -> bool {
    if edit.style.is_none() && matches!(edit.value, None | Some(StoredValue::Blank))
        && matches!(edit.spill_cache, None | Some(Scalar::Blank | Scalar::Unknown))
    {
        return false;
    }
    let mut cell = El::new(name).with_attr("r", reference(position));
    if let Some(style) = edit.style {
        cell.set_attr("s", style);
    }
    if matches!(edit.value, Some(StoredValue::Blank)) && let Some(cache) = &edit.spill_cache {
        write_formula_cache(&mut cell, 0, cache.clone());
    } else if let Some(value) = &edit.value {
        write_cell(&mut cell, value, || result(position));
    } else if let Some(cache) = &edit.spill_cache {
        write_formula_cache(&mut cell, 0, cache.clone());
    }
    output.push(cell.into());
    state.changed = true;
    state.added_cell = true;
    state.formulas |= matches!(edit.value, Some(StoredValue::Formula(_)));
    state.formula_changed |= matches!(edit.value, Some(StoredValue::Formula(_)));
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

fn write_cell(cell: &mut El, value: &StoredValue, result: impl FnOnce() -> Option<Scalar>) {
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
        StoredValue::Formula(source) => {
            let formula = El::new(qualified(cell, "f")).with_text(super::formula_file::to_file(source));
            cell.children.insert(0, formula.into());
            if let Some(computed) = result() {
                write_formula_cache(cell, 1, computed);
            }
            return;
        }
    };
    // A cell's extension list follows its value.
    cell.children.insert(0, value.into());
}

pub(super) fn write_formula_cache(cell: &mut El, position: usize, computed: Scalar) {
    let (kind, text) = match computed {
        Scalar::Number(n) => (None, n.to_string()),
        Scalar::Boolean(b) => (Some("b"), u8::from(b).to_string()),
        Scalar::Text(text) => (Some("str"), encode_text(&text)),
        Scalar::Error(message) => (Some("e"), message.to_owned()),
        Scalar::Blank | Scalar::Unknown => return,
    };
    if let Some(kind) = kind {
        cell.set_attr("t", kind);
    }
    let value = El::new(qualified(cell, "v")).with_text(text);
    cell.children
        .insert(position.min(cell.children.len()), value.into());
}

fn escape_unit(value: &str) -> Option<u16> {
    let unit = value.get(..7)?;
    let hex = unit.strip_prefix("_x")?.strip_suffix('_')?;
    hex.bytes()
        .all(|b| b.is_ascii_hexdigit())
        .then(|| u16::from_str_radix(hex, 16).ok())
        .flatten()
}

pub(super) fn encode_text(text: &str) -> String {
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
