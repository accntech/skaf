//! Table sorting, conversion, and sample content.

use std::{cmp::Ordering, ops::Range, sync::Arc};

use serde_json::{Value, json};
use document::{
    Block, Cell, InlineObject, Paragraph, Path, Pos, Row, Table,
    collate::{SortKey, sort_key},
    para::OBJ,
    para_block,
    props::VMerge,
    table::{MAX_COLS, MAX_ROWS},
};

use crate::{
    CmdError, CmdResult, Selection, Session,
    cmd::{default_lang, delete_selection, page::sect, sel_result, table_formula},
    p,
};

use super::{
    cells::{cell, cell_lang, cell_text, selected_cells},
    layout::{autofit, touch_cells},
};

enum RowOrder {
    Number(f64),
    Text(SortKey),
}

impl RowOrder {
    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.total_cmp(right),
            (Self::Text(left), Self::Text(right)) => left.cmp(right),
            (Self::Number(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Number(_)) => Ordering::Greater,
        }
    }
}

pub(super) fn sort_table(session: &mut Session, request: &Value) -> CmdResult {
    let index = match request.get("column") {
        Some(value) => value.as_u64().ok_or_else(|| CmdError::Params("Specify `column` as a non-negative JSON integer.".into()))?,
        None => 0,
    };
    let (address, _, _) = cell(session)?;
    let story = session.sel.drag.end.story;
    let table = session.doc.table(story, &address).ok_or_else(missing_table)?;
    let column = usize::try_from(index)
        .ok()
        .filter(|&col| table.rows.iter().any(|row| col < row.cells.len()))
        .ok_or_else(|| CmdError::Params("Choose a `column` within this table.".into()))?;
    for cell in table.rows.iter().flat_map(|row| &row.cells) {
        if cell.props.vmerge != VMerge::None {
            return Err(CmdError::Failed("Split vertically merged cells before sorting this table.".into()));
        }
    }
    let is_header = p::bool(request, "header").unwrap_or_else(|| table.rows.first().is_some_and(|row| row.props.header));
    let first = usize::from(is_header).min(table.rows.len());
    let cells = || table.rows[first..].iter().map(|row| row.cells.get(column));
    let collation_language = cells().flatten().find_map(|cell| cell_lang(&session.doc, cell)).or_else(|| default_lang(session));
    let keys: Vec<_> = cells()
        .map(|cell| {
            let name = cell.map(cell_text).unwrap_or_default();
            let language = cell.and_then(|cell| cell_lang(&session.doc, cell));
            let trimmed = name.trim();
            match table_formula::parse_number(trimmed, language.as_deref().or(collation_language.as_deref())) {
                Some(number) if number.is_finite() => RowOrder::Number(number),
                _ => RowOrder::Text(sort_key(trimmed, collation_language.as_deref())),
            }
        })
        .collect();
    let reverse = p::bool(request, "descending") == Some(true);
    let table = session.doc.table_mut(story, &address)?;
    let mut decorated: Vec<_> = keys.into_iter().zip(table.rows.drain(first..)).collect();
    decorated.sort_by(|(a, _), (b, _)| if reverse { b.compare(a) } else { a.compare(b) });
    table.rows.extend(decorated.into_iter().map(|(_, row)| row));
    touch_cells(session, &address)?;
    sel_result(session)
}

fn missing_table() -> CmdError {
    CmdError::Failed("no table".into())
}

fn separator(request: &Value, to_text: bool) -> Result<Option<char>, CmdError> {
    match p::str(request, "separator").unwrap_or("tab") {
        "tab" => Ok(Some('\t')),
        "comma" => Ok(Some(',')),
        "paragraph" => Ok(None),
        "other" => {
            let value = p::str(request, "char").and_then(|value| value.chars().next());
            if let Some(ch) = value.filter(|&ch| ch != '\r' && ch != '\n' && (!to_text || ch != OBJ)) {
                return Ok(Some(ch));
            }
            let alternatives = if to_text { "CR, LF or U+FFFC (the object marker)" } else { "CR or LF" };
            Err(CmdError::Params(format!(
                "`char` with `other` must start with a character other than {alternatives}; only the first character is used"
            )))
        }
        unknown => Err(CmdError::Params(format!("unknown separator `{unknown}`"))),
    }
}

pub(super) fn to_text(session: &mut Session, request: &Value) -> CmdResult {
    let (at, _, _) = cell(session)?;
    let joiner = separator(request, true)?;
    let story = session.sel.drag.end.story;
    let mut head = session.doc.table(story, &at).cloned().ok_or_else(missing_table)?;
    let selected = selected_cells(session);
    let last = head.rows.len().saturating_sub(1);
    let bounds = if selected.len() > 1 || session.cell_range().is_some() {
        selected.first().zip(selected.last()).map(|(low, high)| (low.0, high.0.min(last)))
    } else {
        None
    };
    let (start, finish) = bounds.unwrap_or((0, last));
    // Preserve the merge and control boundaries enclosing the retained rows.
    let mut after = head.split_off(finish + 1);
    let rows = head.split_off(start).rows;
    let closing = std::mem::take(&mut after.boundary.edit().end_markers).raw();
    let mut opening = std::mem::take(&mut head.boundary.edit().open);
    let mut replacement = Vec::new();
    if !head.rows.is_empty() {
        *head.boundary.edit() = Default::default();
        head.boundary.edit().open = std::mem::take(&mut opening);
        replacement.push(Block::Grid(head));
    }
    let begin = replacement.len();
    for row in rows {
        write_row(row, joiner, &mut replacement);
    }
    if replacement.len() == begin {
        replacement.push(Block::Text(Paragraph::new()));
    }
    let caret = if let Some(block) = replacement[begin..].iter().position(|block| block.as_para().is_some()) {
        at.with_last(at.last() + begin + block)
    } else {
        let mut path = at.with_last(at.last() + begin).0;
        path.extend([0, 0, 0]);
        Path(path)
    };
    let close_on_last = if after.rows.is_empty() {
        closing
    } else {
        after.boundary.edit().end_markers.set(closing);
        if begin > 0 {
            after.props.float = None;
        }
        replacement.push(Block::Grid(after));
        0
    };

    match &mut replacement[begin] {
        Block::Text(para) => {
            for mut control in opening.into_iter().rev() {
                control.block = true;
                para.insert_object(0, InlineObject::ControlStart { control: Box::new(control) }, &Default::default())?;
            }
        }
        Block::Grid(table) => {
            table.boundary.edit().open.splice(..0, opening);
        }
    }
    if let Some(last) = replacement.last_mut() {
        match last {
            Block::Text(para) => {
                for _ in 0..close_on_last.min(1024) {
                    para.insert_object(para.len(), InlineObject::ControlEnd, &Default::default())?;
                }
            }
            Block::Grid(table) => table.boundary.edit().end_markers.accumulate(close_on_last),
        }
    }

    session.doc.remove_block(story, &at)?;
    for (offset, block) in replacement.into_iter().enumerate() {
        session.doc.insert_block(story, &at.with_last(at.last() + offset), block)?;
    }
    session.sel = Selection::caret(session.doc.clamp(&Pos::new(story, caret, 0)));
    sel_result(session)
}

fn write_row(row: Row, joiner: Option<char>, blocks: &mut Vec<Block>) {
    let mut current = None::<Paragraph>;
    for (index, cell) in row.cells.into_iter().enumerate() {
        if let Some(sep) = joiner.filter(|_| index != 0) {
            let fragment = Paragraph::with_text(sep.encode_utf8(&mut [0; 4]), Default::default());
            current.get_or_insert_with(Paragraph::new).append(fragment);
        }
        for (first_in_cell, source) in cell.blocks.into_iter().enumerate() {
            match Arc::unwrap_or_clone(source) {
                Block::Text(mut para) => {
                    para.section = None;
                    if joiner.is_some()
                        && first_in_cell == 0
                        && let Some(line) = current.as_mut()
                    {
                        line.append(para);
                    } else {
                        para.touch();
                        blocks.extend(current.replace(para).map(Block::Text));
                    }
                }
                table => {
                    blocks.extend(current.take().map(Block::Text));
                    blocks.push(table);
                }
            }
        }
    }
    blocks.extend(current.map(Block::Text));
}

pub(super) fn formula(session: &mut Session, request: &Value) -> CmdResult {
    let expression = p::str(request, "formula").unwrap_or("=SUM(ABOVE)");
    let (instr, result) = evaluate_at_caret(session, expression)?;
    let reply = json!({"result":result,"formula":instr});
    let field = InlineObject::Field { instr, result, locked: false, dirty: false, code: false, form: String::new() };
    let props = session.typing_props();
    let cursor = session.doc.insert_object(&session.sel.drag.end, field, &props)?;
    session.sel = Selection::caret(cursor);
    Ok(reply)
}

fn evaluate_at_caret(session: &Session, expression: &str) -> Result<(String, String), CmdError> {
    let (path, r, c) = cell(session)?;
    let Some(grid) = session.doc.table(session.sel.drag.end.story, &path) else { return Err(missing_table()) };
    let lang = default_lang(session);
    let code = complete_formula(grid, r, c, expression, lang.as_deref());
    let display = table_formula::evaluate_field_with(grid, Some(&session.doc), lang.as_deref(), r, c, &code)?;
    Ok((code, display))
}

pub(crate) fn formula_instr(raw: &str) -> String {
    let expr = raw.trim();
    let (operation, switches) = table_formula::split_switch(expr.strip_prefix('=').unwrap_or(expr));
    let mut stored = "=".to_owned();
    stored.push_str(&operation.trim().to_ascii_uppercase());
    if let Some(switches) = switches {
        stored.push(' ');
        stored.push_str(switches);
    }
    stored
}

fn complete_formula(table: &Table, row: usize, column: usize, raw: &str, lang: Option<&str>) -> String {
    let mut formula = formula_instr(raw);
    let uses_direction = matches!(formula.as_str(), "=SUM" | "=AVERAGE" | "=COUNT" | "=MAX" | "=MIN" | "=PRODUCT");
    if uses_direction {
        let grid = table.grid_col(row, column);
        let has_number_above = (0..row).any(|r| {
            table
                .cell_at_grid(r, grid)
                .and_then(|cell| table.rows.get(r)?.cells.get(cell))
                .and_then(|cell| table_formula::cell_number_in(cell, lang))
                .is_some()
        });
        formula.push_str(if has_number_above { "(ABOVE)" } else { "(LEFT)" });
    }
    formula
}

fn text_selection(session: &Session) -> Result<(Pos, Pos), CmdError> {
    let (start, end) = session.sel.ordered();
    if start.story != end.story || start.path.parent() != end.path.parent() {
        return Err(CmdError::Failed("Choose paragraphs before converting them.".into()));
    }
    Ok((start, end))
}

fn selected_paragraphs<'a>(session: &'a Session, start: &Pos, end: &Pos) -> impl Iterator<Item = Result<&'a Paragraph, CmdError>> {
    (start.path.last()..=end.path.last()).map(|index| {
        session
            .doc
            .para(start.story, &start.path.with_last(index))
            .ok_or_else(|| CmdError::Failed("Keep the conversion selection limited to paragraphs.".into()))
    })
}

pub fn text_table_lines(session: &Session) -> Result<Vec<String>, CmdError> {
    let (start, end) = text_selection(session)?;
    selected_paragraphs(session, &start, &end).map(|para| para.map(Paragraph::plain_text)).collect()
}

pub fn text_table_cells(lines: &[String], separator: Option<char>, columns: Option<usize>) -> (Vec<Vec<&str>>, usize) {
    if let Some(sep) = separator {
        let width = columns.unwrap_or_else(|| lines.iter().map(|line| line.split(sep).count()).max().unwrap_or(1)).max(1);
        let size = width.min(MAX_COLS);
        let mut rows = Vec::<Vec<&str>>::new();
        for line in lines {
            let mut fields = line.split(sep).peekable();
            while fields.peek().is_some() {
                rows.push(fields.by_ref().take(size).collect());
            }
        }
        (rows, width)
    } else {
        let width = columns.unwrap_or(1).clamp(1, MAX_COLS);
        (lines.chunks(width).map(|row| row.iter().map(String::as_str).collect()).collect(), width)
    }
}

fn field_count(text: &str, separator: Option<char>) -> usize {
    separator.filter(|&sep| sep != OBJ).map_or(1, |sep| text.split(sep).count())
}

fn dimensions(paras: &[&Paragraph], separator: Option<char>, requested_columns: Option<usize>) -> Result<(usize, usize), CmdError> {
    let columns = requested_columns.unwrap_or_else(|| paras.iter().map(|para| field_count(&para.text, separator)).max().unwrap_or(1));
    if columns > MAX_COLS {
        return Err(CmdError::Failed("Limit the table to 63 columns.".into()));
    }
    let rows = if separator.is_some() {
        paras.iter().try_fold(0usize, |rows, para| {
            let next = rows.saturating_add(field_count(&para.text, separator).div_ceil(columns));
            (next <= MAX_ROWS).then_some(next)
        })
    } else {
        let count = paras.len().div_ceil(columns);
        (count <= MAX_ROWS).then_some(count)
    };
    let rows = rows.ok_or_else(|| CmdError::Failed(format!("a table can have at most {MAX_ROWS} rows")))?;
    Ok((rows.max(1), columns))
}

fn field_ranges(whole: &str, separator: Option<char>) -> Vec<Range<usize>> {
    let mut start = 0;
    let mut fields = Vec::new();
    if let Some(separator) = separator.filter(|&sep| sep != OBJ) {
        for (offset, _) in whole.match_indices(separator) {
            fields.push(start..offset);
            start = offset + separator.len_utf8();
        }
    }
    fields.push(start..whole.len());
    fields
}

fn replace_cell(cell: &mut Cell, para: Paragraph) {
    cell.blocks = vec![para_block(para)];
}

fn place_fields(table: &mut Table, paras: &[&Paragraph], columns: usize, separator: Option<char>) -> Result<(), CmdError> {
    let mut next = 0;
    let mut fragments = Vec::new();
    for source in paras {
        let ranges = field_ranges(&source.text, separator);
        let mut remaining = (*source).clone();
        remaining.section = None;
        // Split from the end so the original byte positions remain valid.
        for range in ranges.into_iter().rev() {
            let field = &remaining.text[range.clone()];
            let begin = range.start + field.len() - field.trim_start().len();
            let end = begin.max(range.start + field.trim_end().len());
            let mut fragment = remaining.split_off(begin)?;
            fragment.split_off(end - begin)?;
            fragments.push(fragment);
        }
        for fragment in fragments.drain(..).rev() {
            replace_cell(&mut table.rows[next / columns].cells[next % columns], fragment);
            next += 1;
        }
        if separator.is_some() {
            next = next.next_multiple_of(columns);
        }
    }
    Ok(())
}

const MAX_INITIAL_WIDTH: f64 = 1584.;

pub(super) fn from_text(session: &mut Session, request: &Value) -> CmdResult {
    let separator = separator(request, false)?;
    let fit = match p::str(request, "autofit").unwrap_or("initial") {
        "initial" => None,
        mode @ ("fixed" | "contents" | "window") => Some(mode),
        other => return Err(CmdError::Params(format!("unknown AutoFit behavior `{other}`"))),
    };
    let fixed_width = if matches!(fit, Some("contents" | "window")) {
        0.
    } else {
        match request.get("width") {
            None | Some(Value::Null) => 0.,
            Some(width) => width
                .as_f64()
                .filter(|width| (0. ..=MAX_INITIAL_WIDTH).contains(width))
                .ok_or_else(|| CmdError::Params("Give a `width` from 0 to 1584 points (22 inches).".into()))? as f32,
        }
    };
    let requested_columns = p::u64(request, "columns").map(|value| value.clamp(1, MAX_COLS as u64) as usize);
    let (start, end) = text_selection(session)?;
    let paras = selected_paragraphs(session, &start, &end).collect::<Result<Vec<_>, _>>()?;
    let (rows, columns) = dimensions(&paras, separator, requested_columns)?;
    let mut table = Table::new(rows, columns, sect(session).text_width());
    if fixed_width > 0. {
        table.grid.fill(fixed_width);
        for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
            cell.props.width = Some(fixed_width);
        }
    }
    place_fields(&mut table, &paras, columns, separator)?;
    table.props.fixed = fit == Some("fixed");
    if fit == Some("window") {
        table.props.width_pct = Some(100.);
    }
    for index in (start.path.last()..=end.path.last()).rev() {
        session.doc.remove_block(start.story, &start.path.with_last(index))?;
    }
    install_table(session, &start, table)?;
    if fit == Some("contents") { autofit(session, &json!({"mode": "contents"})) } else { sel_result(session) }
}

fn install_table(session: &mut Session, at: &Pos, table: Table) -> Result<(), CmdError> {
    session.doc.insert_block(at.story, &at.path, Block::Grid(table))?;
    let mut inside = at.path.0.clone();
    inside.extend([0, 0, 0]);
    session.sel = Selection::caret(Pos::new(at.story, Path(inside), 0));
    Ok(())
}

pub(super) fn quick_table(session: &mut Session, request: &Value) -> CmdResult {
    let width = sect(session).text_width();
    let (mut table, style) = match p::str(request, "kind") {
        Some("calendar") => {
            let mut table = Table::new(7, 7, width);
            for (cell, day) in table.rows[0].cells.iter_mut().zip(["M", "T", "W", "T", "F", "S", "S"]) {
                replace_cell(cell, Paragraph::with_text(day, Default::default()));
            }
            for (index, cell) in table.rows.iter_mut().skip(1).flat_map(|row| &mut row.cells).enumerate() {
                if (2..33).contains(&index) {
                    replace_cell(cell, Paragraph::with_text(&(index - 1).to_string(), Default::default()));
                }
            }
            (table, "GridTable1Light")
        }
        Some("matrix") => (
            preset([["", "Column A", "Column B", "Column C"], ["Row 1", "1", "2", "3"], ["Row 2", "4", "5", "6"], ["Row 3", "7", "8", "9"]], width),
            "GridTable4AccentBlue",
        ),
        _ => (
            preset(
                [["Item", "Needed"], ["Books", "1"], ["Magazines", "3"], ["Notebooks", "1"], ["Paper pads", "1"], ["Pens", "3"], ["Pencils", "2"]],
                width,
            ),
            "GridTable4AccentBlue",
        ),
    };
    table.props.style = Some(style.into());
    table.rows[0].props.header = true;
    let at = delete_selection(session)?;
    let insertion = session.doc.split_paragraph(&at)?;
    install_table(session, &insertion, table)?;
    sel_result(session)
}

fn preset<const ROWS: usize, const COLS: usize>(content: [[&str; COLS]; ROWS], width: f32) -> Table {
    let mut table = Table::new(ROWS, COLS, width);
    for (row, values) in table.rows.iter_mut().zip(content) {
        for (cell, text) in row.cells.iter_mut().zip(values) {
            replace_cell(cell, Paragraph::with_text(text, Default::default()));
        }
    }
    table
}
