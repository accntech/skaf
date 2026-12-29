use super::{Tools, bounded, index, truncate};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use skaf_sheets_engine::{CellEdit, CellInfo, CellKind, CellState, CellValue, WorkbookSession};
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Region<'a> {
    path: &'a str,
    sheet: usize,
    row: u32,
    column: u32,
    rows: Option<u32>,
    columns: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write<'a> {
    path: &'a str,
    output: &'a str,
    sheet: usize,
    row: u32,
    column: u32,
    values: Vec<Vec<Value>>,
}

fn position(row: u32, column: u32) -> Result<(u32, u32)> {
    ensure!(
        (1..=1_048_576).contains(&row) && (1..=16_384).contains(&column),
        "The address is outside the worksheet."
    );
    Ok((row - 1, column - 1))
}

fn describe(info: CellInfo, limit: usize) -> Value {
    let state = match info.state {
        CellState::Blank => "blank",
        CellState::Literal => "literal",
        CellState::Calculated => "calculated",
        CellState::Cached => "cached",
        CellState::Stale => "stale",
        CellState::Unavailable => "unavailable",
        CellState::Error => "error",
    };
    let kind = info.value.as_ref().map(|v| match v.kind {
        CellKind::Text => "text",
        CellKind::Boolean => "boolean",
        CellKind::Number => "number",
    });
    let value = info.value.as_ref().map(|v| v.text.as_str());
    let saved = info
        .formula
        .as_ref()
        .and_then(|_| info.saved.as_ref().map(|v| v.text.as_str()));
    let formula = info.formula.as_deref();
    let truncated = [value, saved, formula]
        .into_iter()
        .flatten()
        .any(|v| v.len() > truncate(v, limit).len());
    json!({"state":state,"kind":kind,"value":value.map(|v|truncate(v,limit)),"formula":formula.map(|v|truncate(v,limit)),"saved":saved.map(|v|truncate(v,limit)),"truncated":truncated})
}

impl Tools {
    pub(super) fn read_cells(&self, name: &str, args: &Value) -> Result<Value> {
        let region = Region::deserialize(args)?;
        let sheet = index(region.sheet)?;
        let (row, col) = position(region.row, region.column)?;
        let session = WorkbookSession::open(self.read.read(region.path)?.into())?;
        if name == "workbook_cell" {
            ensure!(
                args.get("rows").is_none() && args.get("columns").is_none(),
                "Use workbook_range for multiple cells."
            );
            return Ok(describe(session.cell(sheet, row, col)?, 24_000));
        }
        let rows = region.rows.context("Specify rows.")?;
        let columns = region.columns.context("Specify columns.")?;
        ensure!(
            (1..=64).contains(&rows) && (1..=64).contains(&columns),
            "Request 1 to 64 rows and columns."
        );
        position(row + rows, col + columns)?;
        let mut cells = Vec::new();
        let mut truncated = false;
        let limit = (256_000 / (rows * columns) as usize).clamp(64, 24_000);
        for r in row..row + rows {
            let mut line = Vec::new();
            for c in col..col + columns {
                let mut cell = describe(session.cell(sheet, r, c)?, limit);
                truncated |= cell["truncated"] == true;
                cell["row"] = json!(r + 1);
                cell["column"] = json!(c + 1);
                line.push(cell);
            }
            cells.push(line);
        }
        let extents = session.row_extents(sheet)?;
        let next_row = extents
            .last_key_value()
            .filter(|(r, _)| **r >= row + rows)
            .map(|_| row + rows + 1);
        let next_column = extents
            .values()
            .max()
            .filter(|c| **c >= col + columns)
            .map(|_| col + columns + 1);
        Ok(
            json!({"sheet":region.sheet,"row":region.row,"column":region.column,"cells":cells,"next_row":next_row,"next_column":next_column,"truncated":truncated}),
        )
    }

    pub(super) fn write_cells(&self, name: &str, args: &Value) -> Result<Value> {
        let mut normalized;
        let input = if name == "workbook_set_cell" {
            ensure!(
                args.get("values").is_none(),
                "Use workbook_set_range for multiple cells."
            );
            normalized = args.clone();
            let value = normalized
                .as_object_mut()
                .and_then(|o| o.remove("value"))
                .context("Specify value.")?;
            normalized["values"] = json!([[value]]);
            &normalized
        } else {
            args
        };
        let edit = Write::deserialize(input)?;
        let (row, col) = position(edit.row, edit.column)?;
        let sheet = index(edit.sheet)?;
        let width = edit.values.first().map_or(0, Vec::len);
        ensure!(
            (1..=64).contains(&width)
                && edit.values.len() <= 64
                && edit.values.iter().all(|line| line.len() == width),
            "Supply a rectangular grid up to 64 by 64."
        );
        let suffix = if Path::new(edit.path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsm"))
        {
            "xlsm"
        } else {
            "xlsx"
        };
        self.create(edit.output, suffix, || {
            let mut session = WorkbookSession::open(self.read.read(edit.path)?.into())?;
            ensure!(
                session.extension() == suffix,
                "Use the workbook’s original file type."
            );
            let mut edits = Vec::new();
            for (r, line) in edit.values.iter().enumerate() {
                for (c, value) in line.iter().enumerate() {
                    let value = match value {
                        Value::Null => CellValue::Blank,
                        Value::Bool(b) => CellValue::Boolean(*b),
                        Value::String(s) => CellValue::Text(s),
                        Value::Number(n) => {
                            CellValue::Number(n.as_f64().context("Choose a finite number.")?)
                        }
                        _ => bail!("Choose text, a number, true, false, or null."),
                    };
                    edits.push(CellEdit {
                        sheet,
                        row: row + r as u32,
                        column: col + c as u32,
                        value,
                    });
                }
            }
            session.apply(&edits)?;
            Ok(session.save_bytes()?)
        })
    }
}

pub(super) fn preview(bytes: Vec<u8>, sheet: usize) -> Result<Value> {
    let book = WorkbookSession::open(bytes.into())?;
    let extents = book.row_extents(sheet)?;
    let mut truncated = extents.len() > 100;
    let mut rows = Vec::new();
    let mut row_numbers = Vec::new();
    for (&r, &last) in extents.iter().take(100) {
        let mut line = Vec::new();
        truncated |= last >= 30;
        for c in 0..=last.min(29) {
            let info = book.cell(sheet, r, c)?;
            let text = match info.state {
                CellState::Unavailable | CellState::Stale => "#RECALC!".to_owned(),
                _ => info.value.map_or_else(String::new, |v| v.text),
            };
            let display = truncate(&text, 80);
            truncated |= display.len() < text.len();
            line.push(display.to_owned());
        }
        rows.push(line);
        row_numbers.push(r + 1);
    }
    Ok(
        json!({"sheet":bounded(&book.sheet_names()[sheet]),"rows":rows,"row_numbers":row_numbers,"total":extents.len(),"truncated":truncated}),
    )
}

// Different math libraries and Excel's decimal serialization can round
// equivalent numeric results differently. Keep the tolerance relative so
// a tiny nonzero amount never compares equal to zero.
fn same_number(a: &str, b: &str) -> bool {
    let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) else {
        return false;
    };
    a.is_finite() && b.is_finite() && (a - b).abs() <= 128. * f64::EPSILON * a.abs().max(b.abs())
}

pub(super) fn verify(bytes: Vec<u8>) -> Result<Value> {
    let book = WorkbookSession::open(bytes.into())?;
    let (mut matched, mut different, mut missing, mut unevaluated) =
        (0usize, 0usize, 0usize, 0usize);
    let mut examples = Vec::new();
    for (sheet, row, column) in book.formula_positions() {
        let info = book.cell(sheet, row, column)?;
        if !matches!(info.state, CellState::Calculated | CellState::Error) {
            unevaluated += 1;
            continue;
        }
        let Some(saved) = &info.saved else {
            missing += 1;
            continue;
        };
        let Some(value) = &info.value else {
            unevaluated += 1;
            continue;
        };
        let equal = saved.kind == value.kind
            && (saved.text == value.text
                || (value.kind == CellKind::Number && same_number(&saved.text, &value.text)));
        if equal {
            matched += 1;
        } else {
            different += 1;
            if examples.len() < 100 {
                examples.push(json!({"sheet":sheet+1,"row":row+1,"column":column+1,"saved":truncate(&saved.text,256),"calculated":truncate(&value.text,256)}));
            }
        }
    }
    Ok(
        json!({"matched":matched,"different":different,"missing_cache":missing,"unevaluated":unevaluated,"mismatches":examples,"truncated":different>examples.len()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Folder;
    use std::fs;
    #[test]
    fn verification_tolerates_roundoff_without_masking_zero_or_scale_changes() {
        assert!(same_number("0.3", "0.30000000000000004"));
        assert!(!same_number("0", "1e-30"));
        assert!(!same_number("333891.23010253906", "333891.22998046875"));
        assert!(!same_number("9", "9.000000001"));
        assert!(!same_number("inf", "1"));
    }

    #[test]
    fn sparse_range_paging_and_atomic_writes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let source = skaf_sheets_engine::new_workbook()?;
        fs::write(root.join("in.xlsx"), &source)?;
        let mut tools = Tools {
            read: Folder::open(root)?,
            write: None,
            desktop: None,
        };
        let mut write = json!({"path":"in.xlsx","output":"new.xlsx","sheet":1,"row":10,"column":3,"values":[[3,true],[null,"hello"]]});
        assert!(tools.call("workbook_set_range", &write).is_err());
        tools.write = Some(Folder::open(root)?);
        for bad in [
            json!([]),
            json!([[1], [2, 3]]),
            json!([[1, {}]]),
            json!([[]]),
        ] {
            let mut invalid = write.clone();
            invalid["values"] = bad;
            assert!(tools.call("workbook_set_range", &invalid).is_err());
            assert!(!root.join("new.xlsx").exists());
        }
        write["column"] = json!(16384);
        assert!(tools.call("workbook_set_range", &write).is_err());
        assert!(!root.join("new.xlsx").exists());
        write["column"] = json!(3);
        tools.call("workbook_set_range", &write)?;
        assert!(tools.call("workbook_set_range", &write).is_err());
        let mut read = json!({"path":"new.xlsx","sheet":1,"row":1,"column":1,"rows":9,"columns":2});
        let first = tools.call("workbook_range", &read)?;
        assert_eq!(first["next_row"], 10);
        assert_eq!(first["next_column"], 3);
        assert_eq!(first["cells"][8][1]["state"], "blank");
        read["row"] = first["next_row"].clone();
        read["column"] = first["next_column"].clone();
        let page = tools.call("workbook_range", &read)?;
        assert_eq!(page["cells"][0][0]["row"], 10);
        assert_eq!(page["cells"][0][0]["value"], "3");
        assert_eq!(page["cells"][0][1]["kind"], "boolean");
        assert_eq!(page["cells"][1][1]["value"], "hello");
        assert_eq!(page["next_row"], Value::Null);
        let preview = tools.call("workbook_rows", &json!({"path":"new.xlsx","sheet":1}))?;
        assert_eq!(preview["row_numbers"], json!([10, 11]));
        assert_eq!(preview["rows"][0], json!(["", "", "3", "TRUE"]));
        for n in [0, 65, u32::MAX] {
            read["rows"] = json!(n);
            assert!(tools.call("workbook_range", &read).is_err());
        }
        assert_eq!(fs::read(root.join("in.xlsx"))?, source);
        Ok(())
    }
}
