//! Parse tabular material in one pass, keeping span state for only one row.
use super::{
    model::{Cell, FTable, MAX_TABLE_CELLS},
    read,
    source::Source,
};
use skaf_docs_reader_model::table::MAX_COLS;

pub(super) fn length_pt(raw: &str) -> Option<f32> {
    let raw = raw.trim();
    let (num, unit) = raw.split_at_checked(raw.len().checked_sub(2)?)?;
    let factor = match unit.to_ascii_lowercase().as_str() {
        "in" => 72.27,
        "cm" => 28.45,
        "mm" => 2.845,
        "pt" => 1.,
        "pc" => 12.,
        "bp" => 72.27 / 72.,
        "em" => 10.,
        "ex" => 4.3,
        _ => return None,
    };
    let width = num.trim_end().parse::<f32>().ok()? * factor;
    (width.is_finite() && width > 0.).then_some(width)
}

pub(super) fn spec_widths(spec: &str) -> (usize, Vec<f32>) {
    let mut widths = Vec::new();
    spec_into(spec, 0, &mut widths);
    let columns = widths.len();
    if widths.contains(&0.) {
        widths.clear();
    }
    (columns, widths)
}
fn spec_into(spec: &str, depth: usize, widths: &mut Vec<f32>) {
    if depth >= 32 {
        return;
    }
    let mut s = Source(spec);
    while widths.len() < MAX_COLS {
        match s.next() {
            None => break,
            Some('l' | 'c' | 'r' | 'X' | 'S') => widths.push(0.),
            Some('p' | 'm' | 'b') => widths.push(s.group().and_then(length_pt).map_or(0., |v| v + 12.)),
            Some('@' | '!' | '>' | '<') => {
                s.group();
            }
            Some('*') => {
                let n = s.group().and_then(|n| n.trim().parse::<usize>().ok()).unwrap_or(0).min(MAX_COLS);
                let pattern = s.group().unwrap_or("");
                if n > 0 {
                    let start = widths.len();
                    spec_into(pattern, depth + 1, widths);
                    let count = widths.len() - start;
                    if count > 0 {
                        for _ in 1..n {
                            if widths.len() == MAX_COLS {
                                break;
                            }
                            widths.extend_from_within(start..start + count.min(MAX_COLS - widths.len()));
                        }
                    }
                }
            }
            Some('\\') => {
                s.command();
            }
            _ => {}
        }
    }
}

pub(super) fn grid(body: &str, columns: &str, depth: usize, budget: &std::rc::Rc<read::Budget>) -> FTable {
    let mut input = Source(body);
    let mut table =
        FTable { widths: spec_widths(columns).1, borderless: !columns.contains('|'), rows: Vec::new(), extra: None, kept: None, wrap: None };
    let mut occupied = [0_u32; MAX_COLS];
    let mut row = Vec::new();
    let mut col = 0;
    let mut field = input.0;
    while budget.cells.get() < MAX_TABLE_CELLS && !budget.exhausted() {
        let before = input.0;
        let row_end = match input.next() {
            None => true,
            Some('&') => false,
            Some('{') => {
                input.0 = before;
                input.group();
                continue;
            }
            Some('%') => {
                input.until("\n");
                continue;
            }
            Some('\\') => match input.command() {
                "hline" | "toprule" | "midrule" | "bottomrule" | "cline" | "cmidrule"
                    if before.len() <= field.len() && field[..field.len() - before.len()].trim().is_empty() =>
                {
                    table.borderless = false;
                    input.options(1);
                    if before.starts_with("\\cl") || before.starts_with("\\cm") {
                        input.group();
                    }
                    field = input.0;
                    continue;
                }
                "\\" | "tabularnewline" | "cr" => {
                    input.eat("*");
                    input.options(1);
                    true
                }
                _ => continue,
            },
            _ => continue,
        };
        let raw = field[..field.len() - before.len()].trim();
        if row.len() < MAX_COLS && !(row_end && row.is_empty() && raw.is_empty()) {
            budget.cells.set(budget.cells.get() + 1);
            let mut cell = decode(raw, depth, budget);
            let end = (col + cell.colspan as usize).min(MAX_COLS);
            for left in &mut occupied[col..end] {
                cell.covered |= *left > 0;
                *left = (*left).max(cell.rowspan);
            }
            col = end;
            row.push(cell);
        }
        if row_end && !row.is_empty() {
            table.rows.push(std::mem::take(&mut row));
            col = 0;
            for value in &mut occupied {
                *value = value.saturating_sub(1);
            }
        }
        if before.is_empty() {
            break;
        }
        field = input.0;
    }
    table
}
fn decode(mut field: &str, depth: usize, budget: &std::rc::Rc<read::Budget>) -> Cell {
    let mut result = Cell { colspan: 1, rowspan: 1, ..Cell::default() };
    for _ in 0..32 {
        let mut s = Source(field);
        if !s.eat("\\") {
            break;
        }
        let cmd = s.command();
        if !matches!(cmd, "multirow" | "multicolumn") {
            break;
        }
        s.options(1);
        let count = s.group().and_then(|n| n.trim().parse::<u32>().ok()).unwrap_or(1).max(1);
        s.options(1);
        s.group();
        s.options(1);
        let Some(body) = s.group() else {
            break;
        };
        if !s.0.trim().is_empty() {
            break;
        }
        if cmd == "multirow" {
            result.rowspan = count.min(MAX_TABLE_CELLS as u32);
        } else {
            result.colspan = count.min(MAX_COLS as u32);
        }
        field = body.trim();
    }
    result.blocks = read::cell(field, depth, budget);
    result
}
