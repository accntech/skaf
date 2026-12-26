//! Table formulas and the numeric formatting shared by fields and mail merge.

mod picture;
mod program;

use std::cell::OnceCell;
use std::collections::HashMap;
use std::ops::Range;

use skaf_docs_model::locale_number;
use skaf_docs_model::para::OBJ;
use skaf_docs_model::section::NumFormat;
use skaf_docs_model::{Cell, Document, InlineObject, Path, Pos, StoryRef, Table};

pub use self::picture::format_picture;
use self::program::{Address, Direction, Rectangle};
use crate::CmdError;

pub const MAX_FORMULA: usize = 512;
pub const MAX_CELL_VISITS: usize = 100_000;

type FormulaResult<T> = Result<T, CmdError>;

fn failure(message: impl Into<String>) -> CmdError {
    CmdError::Failed(message.into())
}

fn syntax(message: impl std::fmt::Display) -> CmdError {
    failure(format!("syntax error: {message}"))
}

fn finite(number: f64) -> FormulaResult<f64> {
    number.is_finite().then_some(number).ok_or_else(|| failure("This calculation has no finite numeric result."))
}

#[derive(Clone, Copy)]
struct FormulaSite<'a> {
    table: &'a Table,
    document: Option<&'a Document>,
    language: Option<&'a str>,
    active: (usize, usize),
}

impl<'a> FormulaSite<'a> {
    fn at(table: &'a Table, row: usize, column: usize) -> Self {
        Self { table, active: (row, column), document: None, language: None }
    }

    fn number(self, formula: &str, bookmarks: &FormulaBookmarks) -> FormulaResult<f64> {
        if formula.len() > MAX_FORMULA {
            return Err(syntax(format_args!("Skaf cannot evaluate a formula longer than {MAX_FORMULA} UTF-8 bytes.")));
        }
        let expression = formula.trim();
        let expression = expression.strip_prefix('=').unwrap_or(expression);
        let compiled = program::compile(expression)?;
        let (row, column) = self.active;
        let mut cells = Cells {
            table: self.table,
            document: self.document,
            language: self.language,
            row,
            column,
            grid_column: self.table.grid_col(row, column),
            grid_width: None,
            remaining: Some(MAX_CELL_VISITS),
            bookmarks,
            numbers: HashMap::new(),
        };
        compiled.evaluate(&mut cells)
    }

    fn field(self, instruction: &str, bookmarks: &FormulaBookmarks) -> FormulaResult<String> {
        let (formula, switches) = split_switch(instruction);
        let number = self.number(formula, bookmarks)?;
        let rendered = match switches.and_then(picture::table_picture) {
            Some(pattern) => format_picture(number, pattern),
            None => {
                let cell_language = self.detect_language();
                locale_number::format_number(number, cell_language.as_deref().or(self.language))
            }
        };
        Ok(match switches {
            Some(switches) => apply_switches(switches, number, rendered),
            None => rendered,
        })
    }

    fn detect_language(self) -> Option<String> {
        let document = self.document?;
        let (row, column) = self.active;
        if let Some(cell) = self.table.rows.get(row).and_then(|line| line.cells.get(column))
            && let Some(language) = cell_language(document, cell)
        {
            return Some(language);
        }
        self.table.rows.iter().flat_map(|row| &row.cells).take(100).find_map(|cell| cell_language(document, cell))
    }
}

pub fn evaluate(table: &Table, row: usize, column: usize, formula: &str) -> FormulaResult<f64> {
    let site = FormulaSite::at(table, row, column);
    site.number(formula, &FormulaBookmarks::default())
}

pub fn evaluate_with(
    table: &Table,
    document: Option<&Document>,
    language: Option<&str>,
    row: usize,
    column: usize,
    formula: &str,
) -> FormulaResult<f64> {
    let site = FormulaSite { table, document, language, active: (row, column) };
    site.number(formula, &FormulaBookmarks::default())
}

pub fn format_result(value: f64) -> String {
    locale_number::format_number(value, None)
}

pub fn evaluate_field(table: &Table, row: usize, column: usize, instruction: &str) -> FormulaResult<String> {
    let site = FormulaSite::at(table, row, column);
    site.field(instruction, &FormulaBookmarks::default())
}

pub fn evaluate_field_with(
    table: &Table,
    document: Option<&Document>,
    language: Option<&str>,
    row: usize,
    column: usize,
    instruction: &str,
) -> FormulaResult<String> {
    let site = FormulaSite { table, document, language, active: (row, column) };
    site.field(instruction, &FormulaBookmarks::default())
}

pub(crate) fn evaluate_field_with_bookmarks(
    table: &Table,
    document: Option<&Document>,
    language: Option<&str>,
    row: usize,
    column: usize,
    instruction: &str,
    bookmarks: &FormulaBookmarks,
) -> FormulaResult<String> {
    let site = FormulaSite { table, document, language, active: (row, column) };
    site.field(instruction, bookmarks)
}

fn apply_switches(switches: &str, number: f64, rendered: String) -> String {
    use skaf_docs_layout::fields;
    let mut unquoted = String::new();
    for unquoted_span in switches.split('"').step_by(2) {
        if !unquoted.is_empty() {
            unquoted.push(' ');
        }
        unquoted.push_str(unquoted_span);
    }
    match fields::format_switch(&unquoted) {
        Some(NumFormat::DollarText) => fields::apply_case_switch(switches, fields::dollar_text(number).unwrap_or(rendered)),
        Some(format) if format != NumFormat::Decimal && number_format_covers(format, number) => fields::field_number(switches, format, number as u32),
        _ => fields::apply_case_switch(switches, rendered),
    }
}

pub(crate) fn number_format_covers(kind: NumFormat, value: f64) -> bool {
    if value.fract() != 0. {
        return false;
    }
    match kind {
        NumFormat::CardinalText | NumFormat::OrdinalText => (0. ..=999_999.).contains(&value),
        NumFormat::LowerRoman | NumFormat::UpperRoman => (1. ..=50_000.).contains(&value),
        NumFormat::LowerLetter | NumFormat::UpperLetter => (1. ..=780.).contains(&value),
        _ => (0. ..=f64::from(u32::MAX)).contains(&value),
    }
}

pub fn split_switch(instruction: &str) -> (&str, Option<&str>) {
    let offset = instruction.as_bytes().windows(2).position(|bytes| matches!(bytes, b"\\#" | b"\\*"));
    offset.map_or((instruction, None), |offset| (instruction[..offset].trim_end(), Some(&instruction[offset..])))
}

pub(super) fn merge_field_picture(instruction: &str) -> Option<(String, Option<Range<usize>>)> {
    picture::merge_picture(instruction)
}

pub fn parse_number(text: &str, language: Option<&str>) -> Option<f64> {
    let text = text.trim();
    let inner = text.strip_prefix('(').and_then(|body| body.strip_suffix(')'));
    let amount = inner.map_or(text, str::trim);
    let parsed = locale_number::parse_number(amount, language).or_else(|| read_legacy_amount(amount))?;
    let value = if inner.is_some() { -parsed.abs() } else { parsed };
    value.is_finite().then_some(value)
}

fn ignored_amount_char(character: char) -> bool {
    matches!(character, '$' | '€' | '£' | '¥' | '৳' | '%') || character.is_whitespace()
}

fn read_legacy_amount(amount: &str) -> Option<f64> {
    if amount.contains(',') {
        let (mantissa, exponent) = amount.split_once(['e', 'E']).unwrap_or((amount, ""));
        let unsigned = mantissa.trim().strip_prefix(['-', '+']).unwrap_or(mantissa.trim());
        let digits = unsigned.trim_matches(|character: char| character == '৳' || character.is_whitespace());
        if exponent.contains(',') || (locale_number::parse_number(digits, None).is_none() && !south_asian_groups(digits)) {
            return None;
        }
    }
    let mut ascii = String::new();
    for character in amount.chars() {
        match character {
            '0'..='9' | 'e' | 'E' | '.' | '+' | '-' => ascii.push(character),
            ',' => {}
            other if ignored_amount_char(other) => {}
            _ => return None,
        }
    }
    ascii.parse().ok()
}

fn south_asian_groups(amount: &str) -> bool {
    let amount = amount.trim_matches(ignored_amount_char);
    let (integral, fraction) = amount.split_once('.').unwrap_or((amount, ""));
    let ascii_digits = |digits: &str| digits.bytes().all(|byte| byte.is_ascii_digit());
    let mut groups = integral.rsplit(',').peekable();
    if !groups.next().is_some_and(|tail| tail.len() == 3 && ascii_digits(tail)) || groups.peek().is_none() || !ascii_digits(fraction) {
        return false;
    }
    while let Some(group) = groups.next() {
        if !ascii_digits(group) {
            return false;
        }
        if groups.peek().is_none() {
            return (1..=2).contains(&group.len()) && !group.starts_with('0');
        }
        if group.len() != 2 {
            return false;
        }
    }
    false
}

fn cell_language(document: &Document, cell: &Cell) -> Option<String> {
    let first = cell.blocks.iter().filter_map(|block| block.as_para()).find(|paragraph| {
        if paragraph.objects.is_empty() && !paragraph.text.contains(OBJ) {
            !paragraph.text.trim().is_empty()
        } else {
            !paragraph.plain_text().trim().is_empty()
        }
    })?;
    super::para_lang(document, first)
}

pub(crate) fn cell_number_in(cell: &Cell, language: Option<&str>) -> Option<f64> {
    let mut paragraphs = cell.blocks.iter().filter_map(|block| block.as_para());
    let first = paragraphs.next()?;
    if first.objects.is_empty() && !first.text.contains(OBJ) && paragraphs.next().is_none() {
        parse_number(&first.text, language)
    } else {
        parse_number(&super::table::cell_text(cell), language)
    }
}

#[derive(Default)]
pub(crate) struct FormulaBookmarks {
    names: OnceCell<HashMap<String, (String, Path)>>,
}

impl FormulaBookmarks {
    fn lookup(&self, document: &Document, name: &str) -> Option<&(String, Path)> {
        self.names
            .get_or_init(|| {
                let mut index = HashMap::new();
                for (stored, position) in document.bookmarks() {
                    index.entry(stored.to_ascii_uppercase()).or_insert((stored, position.paragraph.path));
                }
                index
            })
            .get(&name.to_ascii_uppercase())
    }
}

struct Cells<'a> {
    table: &'a Table,
    document: Option<&'a Document>,
    language: Option<&'a str>,
    row: usize,
    column: usize,
    grid_column: usize,
    grid_width: Option<usize>,
    remaining: Option<usize>,
    bookmarks: &'a FormulaBookmarks,
    numbers: HashMap<(usize, usize), Option<f64>>,
}

impl Cells<'_> {
    fn charge(&mut self, reads: usize) -> FormulaResult<()> {
        self.remaining = self.remaining.and_then(|remaining| remaining.checked_sub(reads));
        self.remaining.map(|_| ()).ok_or_else(|| failure("Formula too complex"))
    }

    fn physical_cell(&mut self, row: usize, column: usize) -> Option<f64> {
        let key = (row, column);
        if let Some(number) = self.numbers.get(&key) {
            return *number;
        }
        let cell = self.table.rows.get(row)?.cells.get(column)?;
        let local = self.document.and_then(|document| cell_language(document, cell));
        let number = cell_number_in(cell, local.as_deref().or(self.language));
        // Keep inexpensive reuse for repeated rectangles without retaining a large sparse grid.
        if self.numbers.len() < 1024 {
            self.numbers.insert(key, number);
        }
        number
    }

    fn at(&mut self, address: Address) -> FormulaResult<Option<f64>> {
        self.charge(1)?;
        let Some(column) = self.table.cell_at_grid(address.row, address.column) else {
            return Ok(None);
        };
        Ok(self.physical_cell(address.row, column))
    }

    fn rectangle(&mut self, region: Rectangle, emit: &mut dyn FnMut(f64)) -> FormulaResult<()> {
        let width = *self.grid_width.get_or_insert_with(|| self.table.cols());
        let right = width.min(region.last.column.saturating_add(1));
        let left = region.first.column;
        if left >= right {
            return Ok(());
        }
        let table = self.table;
        for (row, line) in table.rows.iter().enumerate().take(region.last.row.saturating_add(1)).skip(region.first.row) {
            let mut offset = line.first_grid();
            let leading_gap = right.min(offset).saturating_sub(left);
            if leading_gap > 0 {
                self.charge(leading_gap)?;
            }
            for (column, cell) in line.cells.iter().enumerate() {
                if offset >= right {
                    break;
                }
                let cell_left = offset;
                offset = offset.saturating_add(cell.span());
                if cell_left < right && offset > left {
                    self.charge(1)?;
                    if let Some(number) = self.physical_cell(row, column) {
                        emit(number);
                    }
                }
            }
            let trailing_gap = right.saturating_sub(offset.max(left));
            if trailing_gap > 0 {
                self.charge(trailing_gap)?;
            }
        }
        Ok(())
    }

    fn adjacent(&mut self, direction: Direction, emit: &mut dyn FnMut(f64)) -> FormulaResult<()> {
        let mut in_run = false;
        let mut take = |number: Option<f64>| {
            if let Some(number) = number {
                emit(number);
                in_run = true;
                true
            } else {
                !in_run
            }
        };
        match direction {
            Direction::Above | Direction::Below => {
                let row_count = self.table.rows.len();
                let rows: Box<dyn Iterator<Item = usize>> = if direction == Direction::Above {
                    if self.row > row_count {
                        self.charge(self.row - row_count)?;
                    }
                    Box::new((0..self.row.min(row_count)).rev())
                } else {
                    Box::new(self.row.saturating_add(1)..row_count)
                };
                for row in rows {
                    if !take(self.at(Address { row, column: self.grid_column })?) {
                        break;
                    }
                }
            }
            Direction::Left | Direction::Right => {
                let Some(length) = self.table.rows.get(self.row).map(|line| line.cells.len()) else {
                    return Ok(());
                };
                // Horizontal references charge the whole row, even after the first gap.
                self.charge(length)?;
                let columns: Box<dyn Iterator<Item = usize>> = if direction == Direction::Left {
                    Box::new((0..self.column.min(length)).rev())
                } else {
                    Box::new(self.column.saturating_add(1)..length)
                };
                for column in columns {
                    if !take(self.physical_cell(self.row, column)) {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    fn bookmark(&mut self, requested: &str) -> FormulaResult<Option<f64>> {
        self.charge(1)?;
        Ok(self.marked_number(requested))
    }

    fn marked_number(&self, requested: &str) -> Option<f64> {
        let document = self.document?;
        let (name, path) = self.bookmarks.lookup(document, requested)?;
        let (table_path, row, column) = path.cell()?;
        let owner = document.table(StoryRef::Body, &table_path)?;
        if (row, column) == (self.row, self.column) && std::ptr::eq(owner, self.table) {
            return None;
        }
        let paragraph = document.para(StoryRef::Body, path)?;
        let mark = paragraph.objects_with_offsets().find_map(|(offset, item)| match item {
            InlineObject::BookmarkStart { name: existing } if existing == name => Some(offset),
            _ => None,
        })?;
        let end = super::insert::bookmark_end_in_paragraph(paragraph, name, Some(mark))?;
        let start = mark + OBJ.len_utf8();
        let raw = paragraph.text.get(start..end)?;
        let mut inline = paragraph.objects_with_offsets().skip_while(|(offset, _)| *offset < start);
        let first_meaningful = raw.char_indices().find_map(|(delta, character)| {
            let contributes = if character == OBJ {
                inline.next().is_some_and(|(_, object)| !object.plain_text().trim().is_empty())
            } else {
                !character.is_whitespace()
            };
            contributes.then_some(start + delta)
        });
        let locale =
            first_meaningful.and_then(|offset| document.styles.resolve_char(paragraph.props.style.as_deref(), paragraph.props_of_char(offset)).lang);
        let locale = locale.as_deref().or(self.language);
        if !raw.contains(OBJ) {
            return parse_number(raw, locale);
        }
        let rendered = paragraph.plain_text_in(start..end)?;
        if rendered.chars().any(|character| character != OBJ && !character.is_whitespace()) {
            return parse_number(&rendered, locale);
        }

        // A range containing only a text-box anchor can read the text box's visible content.
        let from = Pos::new(StoryRef::Body, path.clone(), start);
        let to = Pos::new(StoryRef::Body, path.clone(), end);
        parse_number(&document.copy_range(&from, &to).plain_text(), locale)
    }
}

#[cfg(test)]
mod tests;
