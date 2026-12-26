//! Plain-text document import and export. Input may be Unicode or a detected
//! legacy encoding. Export uses UTF-8, tabs between table cells, and CRLF
//! between records. Referenced notes follow the document body.

use std::borrow::Cow;

use skaf_docs_model::para::{COLUMN_BREAK, LINE_BREAK, PAGE_BREAK};
use skaf_docs_model::symbol_fonts::{is_symbol_font, map_text};
use skaf_docs_model::{Document, Paragraph, para_block};

pub use skaf_docs_model::encoding::cp1252;

use crate::model::{FBlock, FlowOpts, Inline, ListCounter, part_flow};

#[cfg(test)]
mod legacy_oracle_tests;

const UTF32_LE_BOM: &[u8] = &[0xff, 0xfe, 0, 0];
const UTF32_BE_BOM: &[u8] = &[0, 0, 0xfe, 0xff];

#[derive(Clone, Copy)]
enum Utf32 {
    Little,
    Big,
}

impl Utf32 {
    fn detect(bytes: &[u8]) -> Option<(Self, &[u8])> {
        if let Some(payload) = bytes.strip_prefix(UTF32_LE_BOM) {
            Some((Self::Little, payload))
        } else {
            bytes.strip_prefix(UTF32_BE_BOM).map(|payload| (Self::Big, payload))
        }
    }

    fn decode(self, bytes: &[u8]) -> String {
        let (units, trailing) = bytes.as_chunks::<4>();
        let mut decoded = String::with_capacity(units.len());
        for &unit in units {
            let scalar = match self {
                Self::Little => u32::from_le_bytes(unit),
                Self::Big => u32::from_be_bytes(unit),
            };
            decoded.push(char::from_u32(scalar).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        if !trailing.is_empty() {
            decoded.push(char::REPLACEMENT_CHARACTER);
        }
        decoded
    }
}

pub use skaf_text_codecs::legacy;

pub fn is_text(data: &[u8]) -> bool {
    Utf32::detect(data).is_some() || skaf_text_codecs::is_text(data)
}

fn text(data: &[u8]) -> Cow<'_, str> {
    match Utf32::detect(data) {
        Some((order, bytes)) => Cow::Owned(order.decode(bytes)),
        None => skaf_text_codecs::text(data),
    }
}

pub fn decode(data: &[u8]) -> String {
    text(data).into_owned()
}

/// Read a named WHATWG text encoding or UTF-32. Unmarked generic UTF-32 uses little-endian.
pub fn decode_as(bytes: &[u8], label: &str) -> Option<String> {
    let label = label.trim();
    let utf32 = if label.eq_ignore_ascii_case("utf-32") {
        let (order, payload) = Utf32::detect(bytes).unwrap_or((Utf32::Little, bytes));
        return Some(order.decode(payload));
    } else if label.eq_ignore_ascii_case("utf-32le") {
        (Utf32::Little, bytes.strip_prefix(UTF32_LE_BOM).unwrap_or(bytes))
    } else if label.eq_ignore_ascii_case("utf-32be") {
        (Utf32::Big, bytes.strip_prefix(UTF32_BE_BOM).unwrap_or(bytes))
    } else {
        return Some(encoding_rs::Encoding::for_label(label.as_bytes())?.decode(bytes).0.into_owned());
    };
    Some(utf32.0.decode(utf32.1))
}

/// Build a paragraph for every line, with vertical tabs as manual line breaks.
pub fn import(bytes: &[u8]) -> Document {
    from_text(&text(bytes))
}

pub(crate) fn from_text(source: &str) -> Document {
    let mut document = Document::new();
    let mut body = Vec::new();
    let mut after_carriage_return = false;
    for line in source.split_inclusive(['\r', '\n']) {
        if after_carriage_return && line == "\n" {
            after_carriage_return = false;
            continue;
        }
        after_carriage_return = line.ends_with('\r');
        let content = line.strip_suffix(['\r', '\n']).unwrap_or(line);
        let mut paragraph = Cow::Borrowed(content);
        if content.chars().any(|c| c == '\u{000b}' || skip_control(c)) {
            paragraph = Cow::Owned(
                content
                    .chars()
                    .filter_map(|c| match c {
                        '\u{000b}' => Some('\n'),
                        c if skip_control(c) => None,
                        c => Some(c),
                    })
                    .collect(),
            );
        }
        body.push(para_block(Paragraph::with_text(&paragraph, Default::default())));
    }
    if source.is_empty() || source.ends_with(['\r', '\n']) {
        body.push(para_block(Paragraph::new()));
    }
    document.body = body;
    document
}

fn skip_control(c: char) -> bool {
    c.is_control() && !matches!(c, '\t' | '\u{000c}' | '\u{000e}')
}

/// Build a plain text document using the supplied page setup.
pub fn import_on(bytes: &[u8], page: &skaf_docs_model::SectionProps) -> Document {
    crate::on_page(import(bytes), page)
}

const MAX_TABLE_DEPTH: usize = 8;
#[derive(Default)]
struct TextWriter {
    body: String,
    notes: Notes,
    has_line: bool,
    lists: ListCounter,
}

impl TextWriter {
    fn start_line(&mut self) {
        if self.has_line {
            self.body.push_str("\r\n");
        }
        self.has_line = true;
    }

    fn write_blocks(&mut self, blocks: &[FBlock]) {
        for (i, block) in blocks.iter().enumerate() {
            match block {
                FBlock::Paragraph(p) => {
                    if i == 0 || !p.page_break || !self.has_line {
                        self.start_line();
                    }
                    if p.page_break {
                        self.body.push(PAGE_BREAK);
                    }
                    if let Some(list) = p.list {
                        self.body.push_str(&self.lists.label(list));
                        self.body.push('\t');
                    } else if !p.page_break {
                        self.lists.reset();
                    }
                    for inline in &p.inlines {
                        if let Some(mark) = self.notes.mark(inline) {
                            self.body.push_str(&mark);
                        } else if let Some(text) = inline_text(inline) {
                            self.body.extend(text.chars().map(|c| if c == LINE_BREAK { '\u{000b}' } else { c }));
                        }
                    }
                }
                FBlock::Grid(table) => {
                    self.lists.reset();
                    let columns = table.rows.iter().map(|row| row.iter().map(|cell| cell.colspan.max(1) as usize).sum::<usize>()).max().unwrap_or(0);
                    for row in &table.rows {
                        self.start_line();
                        let mut column = 0;
                        for cell in row {
                            if column > 0 {
                                self.body.push('\t');
                            }
                            if !cell.covered {
                                flatten(&cell.blocks, 1, &mut self.body, Some(&mut self.notes));
                            }
                            let span = cell.colspan.max(1) as usize;
                            self.body.extend(std::iter::repeat_n('\t', span - 1));
                            column += span;
                        }
                        self.body.extend(std::iter::repeat_n('\t', columns.saturating_sub(column.max(1))));
                    }
                }
            }
        }
    }
}

#[derive(Default)]
struct Notes {
    count: usize,
    output: String,
}

impl Notes {
    fn mark(&mut self, inline: &Inline) -> Option<String> {
        let Inline::Note { custom, blocks, .. } = inline else { return None };
        if blocks.is_empty() {
            return None;
        }
        self.count += 1;
        let mark = if custom.is_empty() { format!("[{}]", self.count) } else { format!("[{custom}]") };
        self.output.push_str("\r\n");
        self.output.push_str(&mark);
        self.output.push(' ');
        let mut text = String::new();
        flatten(blocks, 0, &mut text, None);
        let mut words = text.split_whitespace();
        if let Some(first) = words.next() {
            self.output.push_str(first);
            for word in words {
                self.output.push(' ');
                self.output.push_str(word);
            }
        }
        Some(mark)
    }
}

fn inline_text(inline: &Inline) -> Option<Cow<'_, str>> {
    let (text, format) = match inline {
        Inline::Text(text, fmt)
        | Inline::Ruby { base: text, fmt, .. }
        | Inline::Field { result: text, fmt, .. }
        | Inline::Control { text, fmt, .. } => (text, fmt),
        Inline::Equation { linear, .. } => return Some(Cow::Borrowed(linear)),
        _ => return None,
    };
    match format.font.as_deref().filter(|font| is_symbol_font(font)) {
        Some(font) => Some(Cow::Owned(map_text(font, text))),
        None => Some(Cow::Borrowed(text)),
    }
}

fn append_flat(out: &mut String, fragment: &str, previous_cr: &mut bool) {
    for ch in fragment.chars() {
        if ch != '\n' || !*previous_cr {
            out.push(match ch {
                '\t' | '\r' | '\n' | '\u{000b}' | PAGE_BREAK | COLUMN_BREAK | '\u{0085}' | '\u{2028}' | '\u{2029}' => ' ',
                _ => ch,
            });
        }
        *previous_cr = ch == '\r';
    }
}

/// Join nonempty paragraph and cell contents while retaining their own spaces.
fn flatten(blocks: &[FBlock], depth: usize, out: &mut String, mut notes: Option<&mut Notes>) {
    if depth > MAX_TABLE_DEPTH {
        return;
    }
    let initial = out.len();
    for block in blocks {
        match block {
            FBlock::Paragraph(p) => {
                let before = out.len();
                if before > initial {
                    out.push(' ');
                }
                let start = out.len();
                let mut previous_cr = false;
                for inline in &p.inlines {
                    if let Some(mark) = notes.as_deref_mut().and_then(|notes| notes.mark(inline)) {
                        append_flat(out, &mark, &mut previous_cr);
                    } else if let Some(text) = inline_text(inline) {
                        append_flat(out, &text, &mut previous_cr);
                    }
                }
                if out.len() == start {
                    out.truncate(before);
                }
            }
            FBlock::Grid(table) => {
                for cell in table.rows.iter().flatten().filter(|c| !c.covered) {
                    let before = out.len();
                    if before > initial {
                        out.push(' ');
                    }
                    let start = out.len();
                    flatten(&cell.blocks, depth + 1, out, notes.as_deref_mut());
                    if out.len() == start {
                        out.truncate(before);
                    }
                }
            }
        }
    }
}

/// Export UTF-8 with CRLF paragraph and row endings, then any referenced notes.
pub fn export(doc: &Document) -> Vec<u8> {
    let Ok(shared) = skaf_docs_docx::to_shared_model(doc) else {
        return Vec::new();
    };
    // Emit each source block before converting the next one. All flow paragraphs from one source
    // paragraph share a line, even when the flow separates them at page breaks.
    let mut writer = TextWriter::default();
    let mut blocks = Vec::with_capacity(1);
    for block in &shared.body {
        blocks.push(block.clone());
        writer.write_blocks(&part_flow(&shared, &blocks, FlowOpts { notes: true, ..FlowOpts::default() }));
        blocks.clear();
    }
    if !writer.notes.output.is_empty() {
        writer.body.push_str("\r\n");
        writer.body.push_str(&writer.notes.output);
    }
    writer.body.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Cell, FTable, Fmt, Para};
    use skaf_docs_model::{Block, SectionProps, Table};

    #[test]
    fn wide_text_labels_and_truncated_scalars() {
        for (label, bom, encode) in [("Utf-32Le", UTF32_LE_BOM, u32::to_le_bytes as fn(u32) -> [u8; 4]), ("Utf-32Be", UTF32_BE_BOM, u32::to_be_bytes)]
        {
            let phrase = "設計 α 📦";
            let payload: Vec<_> = phrase.chars().flat_map(|ch| encode(ch as u32)).collect();
            let marked = [bom, &payload].concat();
            assert!(is_text(&marked));
            assert_eq!(decode(&marked), phrase);
            for name in [label, "utf-32"] {
                assert_eq!(decode_as(&marked, name).as_deref(), Some(phrase));
            }
            assert_eq!(decode_as(&payload, label).as_deref(), Some(phrase));
            if bom == UTF32_LE_BOM {
                assert_eq!(decode_as(&payload, "utf-32").as_deref(), Some(phrase));
            }
            for incomplete in [1, 2, 3] {
                let mut bytes = marked.clone();
                bytes.extend_from_slice(&[7; 3][..incomplete]);
                let expected = format!("{phrase}�");
                assert_eq!(decode(&bytes), expected);
                assert_eq!(decode_as(&bytes[4..], label), Some(expected));
            }
        }
    }

    fn paragraphs(doc: &Document) -> Vec<&str> {
        doc.body.iter().filter_map(|block| block.as_para()).map(|p| p.text.as_str()).collect()
    }

    #[test]
    fn control_breaks_survive_text_and_docx_round_trips() -> Result<(), skaf_docs_docx::DocxError> {
        let page = SectionProps { page_w: 500.0, ..Default::default() };
        let document = import_on(b"One\x0bTwo\r\nBefore\x0cAfter\x0eNext\n\x0cFinal", &page);
        let expected = [format!("One{LINE_BREAK}Two"), format!("Before{PAGE_BREAK}After{COLUMN_BREAK}Next"), format!("{PAGE_BREAK}Final")];
        assert_eq!(document.last_section, page);
        assert_eq!(paragraphs(&document), expected);
        assert_eq!(paragraphs(&import(&export(&document))), expected);
        let simple = import(b"top\x0bbottom\nnext");
        let reopened = skaf_docs_docx::read(&skaf_docs_docx::write(&simple)?)?;
        assert_eq!(paragraphs(&reopened), [format!("top{LINE_BREAK}bottom"), "next".into()]);
        Ok(())
    }

    #[test]
    fn nested_table_paragraphs_preserve_spaces_and_flatten_separators() {
        let lines = |words: &[&str]| words.iter().map(|s| para_block(Paragraph::with_text(s, Default::default()))).collect::<Vec<_>>();
        let mut inner = Table::new(1, 2, 80.0);
        inner.rows[0].cells[0].blocks = lines(&["north"]);
        inner.rows[0].cells[1].blocks = lines(&["south"]);
        let mut grid = Table::new(2, 3, 240.0);
        grid.rows[0].cells[0].blocks = lines(&["  sun\u{a0}dial  ", "", "beam\u{2009}end", ""]);
        grid.rows[0].cells[1].blocks = lines(&["compass"]);
        grid.rows[0].cells[1].blocks.push(Block::Grid(inner).into());
        grid.rows[0].cells[2].blocks = lines(&["a\u{85}b\u{2028}c\u{2029}d\te\nf\u{e}g"]);
        grid.rows[1].cells[1].blocks = lines(&["x", "  ", "y"]);
        grid.rows[1].cells[2].blocks = lines(&["finish"]);
        let mut doc = Document::new();
        doc.body = vec![Block::Grid(grid).into()];
        assert_eq!(export(&doc), "  sun\u{a0}dial   beam\u{2009}end\tcompass north south\ta b c d e f g\r\n\tx    y\tfinish".as_bytes());
    }

    #[test]
    fn merged_and_covered_columns_occupy_tab_stops() {
        fn cell(value: &str, span: u32) -> Cell {
            let mut paragraph = Para::default();
            paragraph.push_text(value, &Fmt::default());
            Cell { colspan: span, blocks: vec![FBlock::paragraph(paragraph)], ..Cell::default() }
        }
        let grid = FTable {
            rows: vec![
                vec![cell("a\r\nb\tc\rd\x0be", 2), cell("right", 1)],
                vec![Cell { covered: true, ..cell("hidden", 1) }, cell("middle", 1), cell("edge", 1)],
            ],
            ..FTable::default()
        };
        let mut output = TextWriter::default();
        output.write_blocks(&[FBlock::table(grid)]);
        assert_eq!(output.body, "a b c d e\t\tright\r\n\tmiddle\tedge");
    }
}
