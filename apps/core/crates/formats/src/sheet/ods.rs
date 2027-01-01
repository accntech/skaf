//! Read cached ODS cell values for mail merge, without evaluating formulas.
use std::borrow::Cow;

use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::{Namespace, NamespaceResolver, ResolveResult};
use quick_xml::{NsReader, XmlVersion};

use super::{MAX_CELL_CHARS, MAX_COLS, MAX_ROWS, Pick, SparseRows, iso_datetime, iso_time, number, resolve};

const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const CALC: &str = "urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0";

const GRID_ROWS: u32 = 1_048_576;
const GRID_COLS: u32 = 16_384;
const MAX_SHEETS: usize = 1024;
const MAX_DEPTH: usize = 128;
const MAX_ATTRIBUTES: usize = 128;
const MAX_ATTRIBUTE_BYTES: usize = 1 << 20;
const MAX_POPULATED_CELLS: u64 = 1_000_000;
const MAX_ROW_TEXT_BYTES: usize = 64 << 20;

pub(super) fn read(xml: &[u8], pick: Option<Pick<'_>>) -> Result<super::Content, String> {
    let source = decode(xml)?;
    match pick {
        Some(request @ Pick::Index(index)) => {
            let book = scan(&source, Some(index))?;
            resolve(&book.names, request)?;
            Ok((book.names, book.output.data))
        }
        Some(request @ (Pick::Name(_) | Pick::Exact(_))) => {
            let names = scan(&source, None)?.names;
            let index = resolve(&names, request)?;
            let book = scan(&source, Some(index))?;
            Ok((names, book.output.data))
        }
        None => Ok((scan(&source, None)?.names, Default::default())),
    }
}

fn decode(xml: &[u8]) -> Result<Cow<'_, str>, String> {
    let utf16 = match xml {
        [0xff, 0xfe, rest @ ..] => Some((encoding_rs::UTF_16LE, rest)),
        [0xfe, 0xff, rest @ ..] => Some((encoding_rs::UTF_16BE, rest)),
        [b'<', 0, _, 0, ..] => Some((encoding_rs::UTF_16LE, xml)),
        [0, b'<', 0, _, ..] => Some((encoding_rs::UTF_16BE, xml)),
        _ => None,
    };
    let xml = if let Some((encoding, bytes)) = utf16 {
        encoding.decode_without_bom_handling_and_without_replacement(bytes).ok_or_else(|| "invalid UTF-16 in ODS content".to_owned())?
    } else {
        Cow::Borrowed(std::str::from_utf8(xml).map_err(|error| format!("invalid UTF-8 in ODS content: {error}"))?)
    };
    legal_xml(&xml)?;
    Ok(xml)
}

fn legal_xml(text: &str) -> Result<(), String> {
    if text.chars().any(|c| !matches!(c, '\t' | '\r' | '\n' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')) {
        return Err("invalid XML character in ODS content".into());
    }
    Ok(())
}

fn namespace(name: ResolveResult<'_>) -> Result<&str, String> {
    match name {
        ResolveResult::Bound(Namespace(uri)) => Ok(uri),
        ResolveResult::Unbound => Ok(""),
        ResolveResult::Unknown(prefix) => Err(format!("undeclared XML namespace `{prefix}` in ODS content")),
    }
}

fn xml_reference(reference: &BytesRef<'_>) -> Result<char, String> {
    let c = match reference.as_ref() {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "apos" => '\'',
        "quot" => '"',
        _ => reference.resolve_char_ref().map_err(|error| error.to_string())?.ok_or_else(|| "unknown XML entity in ODS content".to_owned())?,
    };
    legal_xml(c.encode_utf8(&mut [0; 4]))?;
    Ok(c)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Root,
    Body,
    Spreadsheet,
    Sheet,
    RowGroup,
    Row,
    Cell,
    Covered,
    Paragraph,
    Span,
    Spaces,
    Tab,
    LineBreak,
    Ignored,
}

impl Tag {
    fn classify(namespace: &str, name: &str, parent: Option<Self>) -> Self {
        match (namespace, name, parent) {
            (OFFICE, "document-content" | "document", None) => Self::Root,
            (OFFICE, "body", Some(Self::Root)) => Self::Body,
            (OFFICE, "spreadsheet", Some(Self::Body)) => Self::Spreadsheet,
            (TABLE, "table", Some(Self::Spreadsheet)) => Self::Sheet,
            (TABLE, "table-row-group" | "table-rows" | "table-header-rows", Some(Self::Sheet | Self::RowGroup)) => Self::RowGroup,
            (TABLE, "table-row", Some(Self::Sheet | Self::RowGroup)) => Self::Row,
            (TABLE, "table-cell", Some(Self::Row)) => Self::Cell,
            (TABLE, "covered-table-cell", Some(Self::Row)) => Self::Covered,
            (TEXT, "p" | "h", Some(Self::Cell)) => Self::Paragraph,
            (TEXT, "s", Some(Self::Paragraph | Self::Span)) => Self::Spaces,
            (TEXT, "tab", Some(Self::Paragraph | Self::Span)) => Self::Tab,
            (TEXT, "line-break", Some(Self::Paragraph | Self::Span)) => Self::LineBreak,
            (TEXT, _, Some(Self::Paragraph | Self::Span)) => Self::Span,
            _ => Self::Ignored,
        }
    }
}

#[derive(Default)]
struct Attrs<'a> {
    name: Option<Cow<'a, str>>,
    repeat: Option<Cow<'a, str>>,
    row_span: Option<Cow<'a, str>>,
    col_span: Option<Cow<'a, str>>,
    kind: Option<Cow<'a, str>>,
    value: Option<Cow<'a, str>>,
    string: Option<Cow<'a, str>>,
    date: Option<Cow<'a, str>>,
    time: Option<Cow<'a, str>>,
    boolean: Option<Cow<'a, str>>,
    calc_error: bool,
}

fn attributes<'a>(element: &'a BytesStart<'_>, resolver: &NamespaceResolver, version: XmlVersion) -> Result<Attrs<'a>, String> {
    let mut result = Attrs::default();
    for (index, attr) in element.attributes().enumerate() {
        let attr = attr.map_err(|error| format!("invalid ODS XML attribute: {error}"))?;
        if index >= MAX_ATTRIBUTES || attr.value.len() > MAX_ATTRIBUTE_BYTES {
            return Err("ODS XML attributes exceed the size limit".into());
        }
        if attr.value.contains('<') {
            return Err("unescaped markup in ODS XML attribute".into());
        }
        let value = attr.normalized_value(version).map_err(|error| error.to_string())?;
        legal_xml(&value)?;
        let (uri, local) = resolver.resolve_attribute(attr.key);
        let dest = match (namespace(uri)?, local.as_ref()) {
            (TABLE, "name") => &mut result.name,
            (TABLE, "number-rows-repeated" | "number-columns-repeated") | (TEXT, "c") => &mut result.repeat,
            (TABLE, "number-rows-spanned") => &mut result.row_span,
            (TABLE, "number-columns-spanned") => &mut result.col_span,
            (OFFICE, "value-type") => &mut result.kind,
            (OFFICE, "value") => &mut result.value,
            (OFFICE, "string-value") => &mut result.string,
            (OFFICE, "date-value") => &mut result.date,
            (OFFICE, "time-value") => &mut result.time,
            (OFFICE, "boolean-value") => &mut result.boolean,
            (CALC, "value-type") => {
                result.calc_error = value == "error";
                continue;
            }
            _ => continue,
        };
        *dest = Some(value);
    }
    Ok(result)
}

fn count(raw: Option<&str>) -> Result<u32, String> {
    raw.map_or(Ok(1), |s| s.parse().map_err(|_| "invalid ODS repeat or span".into()))
}

fn positive_count(raw: Option<&str>) -> Result<u32, String> {
    let count = count(raw)?;
    if count == 0 {
        return Err("a row or cell repeat or span must be positive".into());
    }
    Ok(count)
}

fn bounded_string(text: &str) -> String {
    let end = text.char_indices().nth(MAX_CELL_CHARS).map_or(text.len(), |(index, _)| index);
    text[..end].to_owned()
}

fn numeric(raw: Option<&str>) -> Option<String> {
    raw?.parse::<f64>().ok().filter(|value| value.is_finite()).map(number)
}

#[derive(Default)]
enum CellSpacing {
    #[default]
    Leading,
    AfterContent,
    PendingSpace,
}

#[derive(Default)]
struct CellText {
    value: String,
    chars: usize,
    paragraphs: u32,
    spacing: CellSpacing,
}

impl CellText {
    fn paragraph(&mut self) {
        if self.paragraphs != 0 {
            self.push('\n');
        }
        self.paragraphs = self.paragraphs.saturating_add(1);
        self.spacing = CellSpacing::Leading;
    }

    fn push(&mut self, ch: char) {
        if self.chars < MAX_CELL_CHARS {
            self.value.push(ch);
            self.chars += 1;
        }
    }

    fn explicit(&mut self, ch: char, repeat: u32) {
        if repeat == 0 {
            return;
        }
        self.flush_space();
        let clipped = (repeat as usize).min(MAX_CELL_CHARS - self.chars);
        self.value.extend(std::iter::repeat_n(ch, clipped));
        self.chars += clipped;
        self.spacing = CellSpacing::AfterContent;
    }

    fn flush_space(&mut self) {
        if matches!(self.spacing, CellSpacing::PendingSpace) {
            self.push(' ');
            self.spacing = CellSpacing::AfterContent;
        }
    }

    fn ordinary(&mut self, text: &str) {
        for ch in text.chars() {
            if self.chars == MAX_CELL_CHARS {
                return;
            }
            if matches!(ch, ' ' | '\t' | '\r' | '\n') {
                if !matches!(self.spacing, CellSpacing::Leading) {
                    self.spacing = CellSpacing::PendingSpace;
                }
            } else {
                self.flush_space();
                self.push(ch);
                self.spacing = CellSpacing::AfterContent;
            }
        }
    }
}

struct Cell {
    repeat: u32,
    row_span: u32,
    col_span: u32,
    preferred: Option<String>,
    alternative: Option<String>,
    text: CellText,
}

impl Cell {
    fn new(attrs: Attrs<'_>, covered: bool) -> Result<Self, String> {
        let repeat = positive_count(attrs.repeat.as_deref())?;
        let row_span = positive_count(attrs.row_span.as_deref())?;
        let col_span = positive_count(attrs.col_span.as_deref())?;
        if repeat > 1 && (row_span > 1 || col_span > 1) {
            return Err("ODS cell repeats overlap a merged cell".into());
        }

        let (preferred, alternative) = if covered || attrs.calc_error {
            (None, None)
        } else {
            match attrs.kind.as_deref() {
                Some("float") => (numeric(attrs.value.as_deref()), None),
                Some("boolean") => {
                    let value = match attrs.boolean.as_deref() {
                        Some("true" | "1") => Some("TRUE".into()),
                        Some("false" | "0") => Some("FALSE".into()),
                        _ => None,
                    };
                    (value, None)
                }
                Some("date") => (attrs.date.as_deref().and_then(iso_datetime), None),
                Some("time") => (attrs.time.as_deref().and_then(iso_time), None),
                Some("currency" | "percentage") => (None, numeric(attrs.value.as_deref())),
                Some("string") => (None, attrs.string.as_deref().map(bounded_string)),
                _ => (None, None),
            }
        };
        Ok(Self { repeat, row_span, col_span, preferred: preferred.as_deref().map(bounded_string), alternative, text: CellText::default() })
    }

    fn display(self) -> String {
        self.preferred.unwrap_or_else(|| if self.text.value.is_empty() { self.alternative.unwrap_or_default() } else { self.text.value })
    }
}

struct RowValue {
    columns: std::ops::Range<u32>,
    text: String,
}

struct Row {
    repeat: u32,
    column: u32,
    native_cells: u64,
    text_bytes: usize,
    values: Vec<RowValue>,
}

impl Row {
    fn new(repeat: u32) -> Self {
        Self { repeat, column: 0, native_cells: 0, text_bytes: 0, values: Vec::new() }
    }

    fn add(&mut self, cell: Cell, index: u32) -> Result<(), String> {
        let first = self.column;
        let end = first.saturating_add(cell.repeat);
        let col_span = cell.col_span;
        let row_span = cell.row_span;
        let display = cell.display();
        self.column = end.min(GRID_COLS);
        if display.is_empty() && col_span == 1 && row_span == 1 {
            return Ok(());
        }
        if end > GRID_COLS || first.saturating_add(col_span) > GRID_COLS || index.saturating_add(self.repeat.max(row_span)) > GRID_ROWS {
            return Err("ODS data extends past the spreadsheet grid".into());
        }
        if display.is_empty() {
            return Ok(());
        }
        self.native_cells += u64::from(end - first);
        if first < MAX_COLS as u32 && index < MAX_ROWS as u32 {
            self.text_bytes += display.len();
            if self.text_bytes > MAX_ROW_TEXT_BYTES {
                return Err("ODS row exceeds the text limit".into());
            }
            self.values.push(RowValue { columns: first..end.min(MAX_COLS as u32), text: display });
        }
        Ok(())
    }
}

struct OpenRow {
    values: Row,
    cell: Option<Cell>,
}

enum SheetState {
    Between,
    Ignored,
    Selected { current_row: u32, row: Option<OpenRow> },
}

struct Workbook {
    names: Vec<String>,
    chosen_index: Option<usize>,
    sheet: SheetState,
    populated_cells: u64,
    output: SparseRows,
}

impl Workbook {
    fn new(chosen_index: Option<usize>) -> Self {
        Self { names: Vec::new(), chosen_index, sheet: SheetState::Between, populated_cells: 0, output: SparseRows::default() }
    }

    fn cell(&mut self) -> Option<&mut Cell> {
        match &mut self.sheet {
            SheetState::Selected { row: Some(row), .. } => row.cell.as_mut(),
            _ => None,
        }
    }

    fn start(&mut self, tag: Tag, attrs: Attrs<'_>) -> Result<(), String> {
        match tag {
            Tag::Sheet => {
                if self.names.len() >= MAX_SHEETS {
                    return Err("ODS worksheet count exceeds the limit".into());
                }
                self.sheet = if self.chosen_index == Some(self.names.len()) {
                    SheetState::Selected { current_row: 0, row: None }
                } else {
                    SheetState::Ignored
                };
                self.names.push(bounded_string(attrs.name.as_deref().unwrap_or_default()));
            }
            Tag::Row => {
                if let SheetState::Selected { row, .. } = &mut self.sheet {
                    *row = Some(OpenRow { values: Row::new(positive_count(attrs.repeat.as_deref())?), cell: None });
                }
            }
            Tag::Cell | Tag::Covered => {
                if let SheetState::Selected { row: Some(row), .. } = &mut self.sheet {
                    row.cell = Some(Cell::new(attrs, tag == Tag::Covered)?);
                }
            }
            Tag::Paragraph => {
                if let Some(cell) = self.cell() {
                    cell.text.paragraph();
                }
            }
            Tag::Spaces | Tag::Tab | Tag::LineBreak => {
                if let Some(cell) = self.cell() {
                    match tag {
                        Tag::Spaces => {
                            let count = count(attrs.repeat.as_deref())?;
                            if count as usize > MAX_ATTRIBUTE_BYTES {
                                return Err("ODS cell space repeat exceeds the limit".into());
                            }
                            cell.text.explicit(' ', count);
                        }
                        Tag::Tab => cell.text.explicit('\t', 1),
                        Tag::LineBreak => cell.text.explicit('\n', 1),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn end(&mut self, tag: Tag) -> Result<(), String> {
        match tag {
            Tag::Sheet => self.sheet = SheetState::Between,
            Tag::Cell | Tag::Covered => {
                if let SheetState::Selected { current_row, row: Some(row) } = &mut self.sheet
                    && let Some(cell) = row.cell.take()
                {
                    row.values.add(cell, *current_row)?;
                }
            }
            Tag::Row => {
                if let SheetState::Selected { current_row, row } = &mut self.sheet
                    && let Some(OpenRow { values: row, .. }) = row.take()
                {
                    let end = current_row.saturating_add(row.repeat);
                    self.populated_cells += u64::from(row.repeat) * row.native_cells;
                    if self.populated_cells > MAX_POPULATED_CELLS {
                        return Err("ODS populated cells exceed the limit".into());
                    }
                    if !row.values.is_empty() {
                        for at in *current_row..end.min(MAX_ROWS as u32) {
                            for entry in &row.values {
                                for col in entry.columns.clone() {
                                    self.output.push(at, col, || entry.text.clone())?;
                                }
                            }
                        }
                    }
                    *current_row = end.min(GRID_ROWS);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn text(&mut self, current: Option<Tag>, text: &str) -> Result<(), String> {
        match current {
            None if !text.trim_matches([' ', '\t', '\r', '\n']).is_empty() => return Err("text outside the root of ODS content".into()),
            Some(Tag::Paragraph | Tag::Span) => {
                if let Some(cell) = self.cell() {
                    cell.text.ordinary(text);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn scan(xml: &str, selected: Option<usize>) -> Result<Workbook, String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().enable_all_checks(true);
    reader.resolver_mut().set_max_namespace_bindings(256);
    let mut result = Workbook::new(selected);
    let mut stack = Vec::new();
    #[derive(Clone, Copy)]
    enum Envelope {
        Prologue(Option<XmlVersion>),
        Body(XmlVersion),
        Closed(XmlVersion),
    }

    impl Envelope {
        fn version(self) -> XmlVersion {
            match self {
                Self::Prologue(None) => XmlVersion::Implicit1_0,
                Self::Prologue(Some(version)) | Self::Body(version) | Self::Closed(version) => version,
            }
        }
    }

    let mut envelope = Envelope::Prologue(None);
    loop {
        match reader.read_event().map_err(|error| format!("invalid ODS content: {error}"))? {
            event @ (Event::Start(_) | Event::Empty(_)) => {
                let (element, empty) = match event {
                    Event::Start(element) => (element, false),
                    Event::Empty(element) => (element, true),
                    _ => return Err("invalid ODS XML element".into()),
                };
                if stack.len() >= MAX_DEPTH {
                    return Err("ODS XML nesting exceeds the limit".into());
                }
                let (uri, name) = reader.resolver().resolve_element(element.name());
                let tag = Tag::classify(namespace(uri)?, name.as_ref(), stack.last().copied());
                if stack.is_empty() {
                    if !matches!(envelope, Envelope::Prologue(_)) || tag != Tag::Root {
                        return Err("expected one OpenDocument content element".into());
                    }
                    envelope = Envelope::Body(envelope.version());
                }
                result.start(tag, attributes(&element, reader.resolver(), envelope.version())?)?;
                if empty {
                    result.end(tag)?;
                    if stack.is_empty() {
                        envelope = Envelope::Closed(envelope.version());
                    }
                } else {
                    stack.push(tag);
                }
            }
            Event::End(_) => {
                result.end(stack.pop().ok_or_else(|| "unexpected closing tag in ODS content".to_owned())?)?;
                if stack.is_empty() {
                    envelope = Envelope::Closed(envelope.version());
                }
            }
            Event::Text(text) => {
                if text.as_ref().contains("]]>") {
                    return Err("unexpected CDATA terminator in ODS content".into());
                }
                result.text(stack.last().copied(), &text.xml_content(envelope.version()))?;
            }
            Event::CData(text) if !stack.is_empty() => result.text(stack.last().copied(), &text.xml_content(envelope.version()))?,
            Event::GeneralRef(reference) if !stack.is_empty() => {
                result.text(stack.last().copied(), xml_reference(&reference)?.encode_utf8(&mut [0; 4]))?
            }
            Event::Decl(header) if matches!(envelope, Envelope::Prologue(None)) => {
                envelope = Envelope::Prologue(Some(header.xml_version().map_err(|error| error.to_string())?));
            }
            Event::DocType(_) | Event::Decl(_) | Event::GeneralRef(_) | Event::CData(_) => {
                return Err("unexpected declaration or reference in ODS XML".into());
            }
            Event::Eof => break,
            Event::PI(_) | Event::Comment(_) => {}
        }
    }
    if !matches!(envelope, Envelope::Closed(_)) || result.names.is_empty() {
        return Err("ODS content does not contain a complete spreadsheet".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workbook(tables: &str) -> String {
        format!(
            r#"<n:document-content xmlns:n="{OFFICE}" xmlns:s="{TABLE}" xmlns:p="{TEXT}" xmlns:e="{CALC}"><n:body><n:spreadsheet>{tables}</n:spreadsheet></n:body></n:document-content>"#
        )
    }

    #[test]
    fn identical_casefolded_names_resolve_by_exact_spelling_first() -> Result<(), String> {
        let xml = workbook(
            r#"
            <s:table s:name="Rain &amp; Shine"><s:table-row><s:table-cell><p:p>first</p:p></s:table-cell></s:table-row></s:table>
            <s:table s:name="rain &amp; shine"><s:table-row><s:table-cell n:value-type="string" n:string-value="second"/></s:table-row></s:table>"#,
        );
        let (names, values) = read(xml.as_bytes(), None)?;
        assert_eq!(names, ["Rain & Shine", "rain & shine"]);
        assert!(values.is_empty());
        let read_first = read(xml.as_bytes(), Some(Pick::Name("RAIN & SHINE")))?;
        let read_second = read(xml.as_bytes(), Some(Pick::Name("rain & shine")))?;
        assert_eq!(read_first.1.into_values().collect::<Vec<_>>(), [["first"]]);
        assert_eq!(read_second.1.values().cloned().collect::<Vec<_>>(), [["second"]]);
        assert_eq!(read_second, read(xml.as_bytes(), Some(Pick::Index(1)))?);
        Ok(())
    }

    #[test]
    fn repeated_rows_keep_column_holes_and_only_visible_cell_content() -> Result<(), String> {
        let xml = workbook(
            r#"
            <s:table s:name="Expenses"><s:table-header-rows><s:table-row s:number-rows-repeated="2">
                <s:table-cell s:number-columns-spanned="2"><p:p>  Tea <p:span> &amp; cocoa </p:span><p:s p:c="2"/>cake<p:tab/>A<p:line-break/>B</p:p><p:p><![CDATA[x<y]]></p:p><n:annotation><p:p>discard</p:p></n:annotation></s:table-cell>
                <s:covered-table-cell n:value-type="float" n:value="99"><p:p>discard</p:p></s:covered-table-cell>
                <s:table-cell n:value-type="float" n:value="4.50"><p:p>4,50</p:p></s:table-cell>
                <s:table-cell n:value-type="percentage" n:value="0.25"><p:p>25%</p:p></s:table-cell>
                <s:table-cell n:value-type="boolean" n:boolean-value="0"/>
                <s:table-cell e:value-type="error" n:value-type="float" n:value="0"><p:p>#DIV/0!</p:p></s:table-cell>
            </s:table-row></s:table-header-rows>
            <s:table-row s:number-rows-repeated="4294967295"><s:table-cell s:number-columns-repeated="4294967295"/></s:table-row></s:table>"#,
        );
        let (_, data) = read(xml.as_bytes(), Some(Pick::Index(0)))?;
        let expected = ["Tea & cocoa   cake\tA\nB\nx<y", "", "4.5", "25%", "FALSE", "#DIV/0!"];
        assert_eq!(data.into_values().collect::<Vec<_>>(), [expected, expected]);
        Ok(())
    }

    #[test]
    fn malformed_and_expanding_xml_is_rejected() {
        let title = r#"<s:table s:name="Valid"/>"#;
        let valid = workbook(title);
        for source in [
            format!("<!DOCTYPE x [<!ENTITY n 'external'>]>{valid}"),
            workbook(r#"<s:table s:name="&undefined;"/>"#),
            workbook(r#"<s:table s:name="Bad"><s:table-row><s:table-cell><p:p>&#1;</p:p></s:table-cell></s:table-row></s:table>"#),
            workbook(r#"<s:table s:name="Mismatched"></wrong>"#),
            workbook(r#"<s:table s:name="Endless">"#),
            format!("{valid}{valid}"),
            valid.replace(TABLE, "urn:other:table"),
        ] {
            assert!(read(source.as_bytes(), None).is_err(), "{source}");
        }
        let expanded = workbook(
            r#"<s:table s:name="Limit"><s:table-row s:number-rows-repeated="1048576"><s:table-cell n:value-type="float" n:value="1"/></s:table-row></s:table>"#,
        );
        assert!(read(expanded.as_bytes(), Some(Pick::Index(0))).is_err());
    }

    #[test]
    fn explicit_space_padding_and_multibyte_text_fit_the_cell_budget() -> Result<(), String> {
        let xml = workbook(&format!(
            r#"<s:table s:name="Padding"><s:table-row><s:table-cell><p:p>é<p:s p:c="{}"/>omitted</p:p></s:table-cell></s:table-row></s:table>"#,
            MAX_CELL_CHARS
        ));
        let (_, rows) = read(xml.as_bytes(), Some(Pick::Index(0)))?;
        assert_eq!(rows[&0][0].chars().count(), MAX_CELL_CHARS);
        assert!(rows[&0][0].starts_with('é') && rows[&0][0].ends_with(' '));
        Ok(())
    }
}
