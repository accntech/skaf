use std::collections::HashSet;

use anyhow::{Result, ensure};
use gpui::{Context, Window};
use skaf_sheets_engine::WorkbookSession;

use super::{CellBatch, CellRange, MAX_CELLS, OfficeView};
use crate::document::{DraftValue, GRID_COLUMNS, GRID_ROWS, Target};

const SOURCE_COLUMNS: u32 = 3;
const MAX_EXAMPLES: usize = 8;
const MAX_EXAMPLE_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Extract {
    Whole,
    First,
    Last,
    Word(usize),
    FromEnd(usize),
    WordInitial(usize),
    Number(usize),
    Before(char),
    After(char),
    Prefix(usize),
    Suffix(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Unchanged,
    Lower,
    Upper,
    Title,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Field {
    column: usize,
    extract: Extract,
    case: Case,
}

impl Field {
    fn read(self, row: &[String]) -> Option<String> {
        let text = row.get(self.column)?.trim();
        let words = || {
            text.split(|c: char| !c.is_alphanumeric())
                .filter(|part| !part.is_empty())
        };
        let part = match self.extract {
            Extract::Whole => text,
            Extract::First => words().next()?,
            Extract::Last => words().last()?,
            Extract::Word(index) | Extract::WordInitial(index) => words().nth(index)?,
            Extract::FromEnd(index) => words().rev().nth(index)?,
            Extract::Number(index) => text
                .split(|c: char| !c.is_ascii_digit())
                .filter(|p| !p.is_empty())
                .nth(index)?,
            Extract::Before(c) => text.split_once(c)?.0.trim(),
            Extract::After(c) => text.split_once(c)?.1.trim(),
            Extract::Prefix(count) => text.get(..character_boundary(text, count, false)?)?,
            Extract::Suffix(count) => text.get(character_boundary(text, count, true)?..)?,
        };
        let part = if matches!(self.extract, Extract::WordInitial(_)) {
            part.get(..part.chars().next()?.len_utf8())?
        } else {
            part
        };
        if part.is_empty() {
            return None;
        }
        Some(match self.case {
            Case::Unchanged => part.to_owned(),
            Case::Lower => part.to_lowercase(),
            Case::Upper => part.to_uppercase(),
            Case::Title => {
                let mut boundary = true;
                part.chars()
                    .flat_map(|ch| {
                        let mapped = if boundary {
                            ch.to_uppercase().collect::<Vec<_>>()
                        } else {
                            ch.to_lowercase().collect()
                        };
                        boundary = !ch.is_alphanumeric();
                        mapped
                    })
                    .collect()
            }
        })
    }
}

fn character_boundary(text: &str, count: usize, reversed: bool) -> Option<usize> {
    if reversed {
        text.char_indices()
            .rev()
            .nth(count.checked_sub(1)?)
            .map(|(i, _)| i)
    } else {
        text.char_indices()
            .nth(count.checked_sub(1)?)
            .map(|(i, ch)| i + ch.len_utf8())
    }
}

#[derive(Debug)]
enum Part {
    Field(Field),
    Literal(char),
}

impl OfficeView {
    pub(in crate::render) fn flash_fill(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let (Some(Target::Cell(sheet, row, column)), Some(range), Some(book)) = (
            self.selection,
            self.selected_range(),
            self.workbook_session(),
        ) else {
            return;
        };
        match flash_fill_edits(book, sheet, row, column, range) {
            Ok(edits) => {
                let first = edits.first().map_or(row, |edit| edit.0);
                let last = edits.last().map_or(row, |edit| edit.0);
                self.apply_cell_batch(
                    edits,
                    Vec::new(),
                    CellRange::new((first, column), (last, column)),
                    Some(crate::render::SheetRepeat::FlashFill),
                    w,
                    cx,
                );
            }
            Err(error) => self.set_sheet_error(error, cx),
        }
    }
}

fn flash_fill_edits(
    book: &WorkbookSession,
    sheet: usize,
    anchor: u32,
    column: u32,
    range: CellRange,
) -> Result<CellBatch> {
    ensure!(
        range.first.1 == range.last.1,
        "Select a single column for Flash Fill."
    );
    let columns = (column.saturating_sub(SOURCE_COLUMNS)
        ..=(column + SOURCE_COLUMNS).min(GRID_COLUMNS - 1))
        .filter(|&col| col != column)
        .collect::<Vec<_>>();
    let source = |row| {
        columns
            .iter()
            .map(|&col| {
                Ok(book
                    .grid_cell(sheet, row, col)?
                    .map_or_else(String::new, |cell| cell.text))
            })
            .collect::<Result<Vec<_>>>()
    };
    let adjacent_data = |row| -> Result<bool> {
        let left = column
            .checked_sub(1)
            .map(|col| book.grid_cell(sheet, row, col))
            .transpose()?
            .flatten();
        let right = if column + 1 < GRID_COLUMNS {
            book.grid_cell(sheet, row, column + 1)?
        } else {
            None
        };
        Ok(left.is_some() || right.is_some())
    };
    let mut first = range.first.0;
    let mut last = range.last.0;
    while first > 0 && anchor - first < MAX_CELLS as u32 && adjacent_data(first - 1)? {
        first -= 1;
    }
    if range.first == range.last {
        while last + 1 < GRID_ROWS && (last - first) < MAX_CELLS as u32 && adjacent_data(last + 1)?
        {
            last += 1;
        }
    }
    ensure!(
        last - first < MAX_CELLS as u32,
        "Select a smaller range for Flash Fill."
    );
    let mut examples = Vec::new();
    for row in first..=last {
        if let Some(cell) = book.grid_cell(sheet, row, column)? {
            if cell.text.len() <= MAX_EXAMPLE_BYTES
                && !cell.text.is_empty()
                && examples.len() < MAX_EXAMPLES
            {
                examples.push((source(row)?, cell.text));
            }
        }
    }
    let pattern = infer(&examples).ok_or_else(|| {
        anyhow::anyhow!(
            "Flash Fill could not find a pattern. Enter an example beside the source data."
        )
    })?;
    let mut edits = Vec::new();
    for row in first..=last {
        if row < range.first.0 && range.first != range.last
            || book.grid_cell(sheet, row, column)?.is_some()
        {
            continue;
        }
        let source = source(row)?;
        if let Some(text) = render(&pattern, &source) {
            if !text.is_empty() {
                edits.push((row, column, DraftValue::Text(text)));
            }
        }
    }
    ensure!(
        !edits.is_empty(),
        "There are no empty cells matching the Flash Fill pattern."
    );
    Ok(edits)
}

fn infer(examples: &[(Vec<String>, String)]) -> Option<Vec<Part>> {
    let (input, first) = examples.first()?;
    let extracts = [
        Extract::Whole,
        Extract::First,
        Extract::Last,
        Extract::Word(1),
        Extract::Word(2),
        Extract::Word(3),
        Extract::WordInitial(0),
        Extract::WordInitial(1),
        Extract::WordInitial(2),
    ]
    .into_iter()
    .chain((1..8).map(Extract::FromEnd))
    .chain((4..8).map(Extract::Word))
    .chain((0..8).map(Extract::Number))
    .chain(
        ['@', '/', ':', ',', '-', '_', '.', '(', ')']
            .into_iter()
            .flat_map(|ch| [Extract::Before(ch), Extract::After(ch)]),
    )
    .chain((1..=12).flat_map(|n| [Extract::Prefix(n), Extract::Suffix(n)]));
    let mut candidates = Vec::new();
    for extract in extracts {
        for column in 0..input.len() {
            for case in [Case::Unchanged, Case::Lower, Case::Upper, Case::Title] {
                let field = Field {
                    column,
                    extract,
                    case,
                };
                let Some(values) = examples
                    .iter()
                    .map(|(input, _)| field.read(input))
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                candidates.push((field, values));
            }
        }
    }
    candidates.sort_by_key(|(_, values)| std::cmp::Reverse(values[0].len()));
    let mut parts = Vec::new();
    let outputs = examples
        .iter()
        .map(|(_, output)| output.as_str())
        .collect::<Vec<_>>();
    let mut search = PatternSearch {
        outputs: &outputs,
        candidates: &candidates,
        visited: HashSet::new(),
    };
    (!first.is_empty() && search.find(vec![0; outputs.len()], false, &mut parts)).then_some(parts)
}

struct PatternSearch<'a> {
    outputs: &'a [&'a str],
    candidates: &'a [(Field, Vec<String>)],
    visited: HashSet<(Vec<usize>, bool)>,
}

impl PatternSearch<'_> {
    fn find(&mut self, positions: Vec<usize>, has_field: bool, parts: &mut Vec<Part>) -> bool {
        let remaining = self
            .outputs
            .iter()
            .zip(&positions)
            .map(|(out, &pos)| &out[pos..])
            .collect::<Vec<_>>();
        if remaining[0].is_empty() {
            return has_field && remaining.iter().all(|part| part.is_empty());
        }
        if parts.len() >= 128
            || self.visited.len() >= 4096
            || !self.visited.insert((positions.clone(), has_field))
        {
            return false;
        }
        for (field, values) in self.candidates {
            if remaining
                .iter()
                .zip(values)
                .all(|(text, value)| text.starts_with(value))
            {
                parts.push(Part::Field(*field));
                let next = positions
                    .iter()
                    .zip(values)
                    .map(|(pos, value)| pos + value.len())
                    .collect();
                if self.find(next, true, parts) {
                    return true;
                }
                parts.pop();
            }
        }
        let Some(literal) = remaining[0].chars().next() else {
            return false;
        };
        if remaining.iter().all(|text| text.starts_with(literal)) {
            parts.push(Part::Literal(literal));
            let next = positions
                .into_iter()
                .map(|pos| pos + literal.len_utf8())
                .collect();
            if self.find(next, has_field, parts) {
                return true;
            }
            parts.pop();
        }
        false
    }
}

fn render(pattern: &[Part], inputs: &[String]) -> Option<String> {
    let mut text = String::new();
    for part in pattern {
        match part {
            Part::Field(field) => text.push_str(&field.read(inputs)?),
            Part::Literal(literal) => text.push(*literal),
        }
    }
    Some(text)
}

#[test]
fn flash_fill_learns_name_and_initial_patterns() {
    let row = |name: &str, team: &str| vec![name.into(), team.into()];
    let pattern = infer(&[
        (row("Mina Lee", "Dev"), "M. Lee / DEV".into()),
        (row("Alex Santos", "Ops"), "A. Santos / OPS".into()),
    ])
    .unwrap();
    assert_eq!(
        render(&pattern, &row("Cam Tan", "QA")).as_deref(),
        Some("C. Tan / QA")
    );
}

#[test]
fn flash_fill_splits_addresses_and_reformats_phone_numbers() {
    let emails = [
        (
            vec!["Ada Lovelace <ada@engine.example>".into()],
            "engine".into(),
        ),
        (
            vec!["Grace Hopper <grace@navy.example>".into()],
            "navy".into(),
        ),
    ];
    let pattern = infer(&emails).unwrap();
    assert_eq!(
        render(&pattern, &["Katherine Johnson <kj@orbit.example>".into()]).as_deref(),
        Some("orbit")
    );
    let phones = [
        (vec!["(212) 555-0114".into()], "0114 / 212".into()),
        (vec!["(415) 723-0420".into()], "0420 / 415".into()),
    ];
    let pattern = infer(&phones).unwrap();
    assert_eq!(
        render(&pattern, &["(603) 555-0992".into()]).as_deref(),
        Some("0992 / 603")
    );
}
