//! SpreadsheetML recipient data. The value cache is enough for mail merge; formulas,
//! styles, macros and links are never interpreted.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
};

use chrono::{Days, NaiveDate};
use quick_xml::{
    NsReader,
    events::{BytesRef, BytesStart, Event},
    name::ResolveResult,
};

mod binary;

use super::{Archive, MAX_CELL_CHARS, MAX_COLS, MAX_ROWS, Pick, SparseRows, number, resolve};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const STRICT_MAIN: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CONTENT_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const BINARY_BOOK: &str = "application/vnd.ms-excel.sheet.binary.macroEnabled.main";
const BINARY_SHEET: &str = "application/vnd.ms-excel.worksheet";
const BINARY_STRINGS: &str = "application/vnd.ms-excel.sharedStrings";
const DOC_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT_REL: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";

const MAX_XML_DEPTH: usize = 128;
const MAX_XML_EVENTS: usize = 24_000_000;
const MAX_META_FIELD: usize = 4096;
const MAX_TABS: usize = 16_384;
const MAX_RELS: usize = 65_536;
const MAX_SHARED_ITEMS: usize = 2_000_000;
const MAX_TEXT_BYTES: usize = 64 << 20;
const MAX_RAW_TEXT: usize = MAX_CELL_CHARS * 14 + 14; // two escaped UTF-16 units per scalar
const GRID_ROWS: u32 = 1_048_576;
const GRID_COLS: u32 = 16_384;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tag {
    Workbook,
    WorkbookPr,
    Sheets,
    Sheet,
    Relationships,
    Relationship,
    Types,
    DefaultType,
    OverrideType,
    Worksheet,
    Chartsheet,
    Dialogsheet,
    Macrosheet,
    SheetData,
    Row,
    Cell,
    Value,
    Inline,
    StringTable,
    StringItem,
    Run,
    Text,
    Other,
}

impl Tag {
    fn read(local: &str, ns: ResolveResult<'_>) -> Self {
        if matches!(ns, ResolveResult::Unbound) || matches!(ns, ResolveResult::Bound(uri) if uri.as_ref() == REL_NS) {
            match local {
                "Relationships" => return Self::Relationships,
                "Relationship" => return Self::Relationship,
                _ => {}
            }
        }
        if matches!(ns, ResolveResult::Unbound) || matches!(ns, ResolveResult::Bound(uri) if uri.as_ref() == CONTENT_NS) {
            match local {
                "Types" => return Self::Types,
                "Default" => return Self::DefaultType,
                "Override" => return Self::OverrideType,
                _ => {}
            }
        }
        if !matches!(ns, ResolveResult::Unbound) && !matches!(ns, ResolveResult::Bound(uri) if [MAIN, STRICT_MAIN].contains(&uri.as_ref())) {
            return Self::Other;
        }
        match local {
            "workbook" => Self::Workbook,
            "workbookPr" => Self::WorkbookPr,
            "sheets" => Self::Sheets,
            "sheet" => Self::Sheet,
            "worksheet" => Self::Worksheet,
            "chartsheet" => Self::Chartsheet,
            "dialogsheet" => Self::Dialogsheet,
            "macrosheet" => Self::Macrosheet,
            "sheetData" => Self::SheetData,
            "row" => Self::Row,
            "c" => Self::Cell,
            "v" => Self::Value,
            "is" => Self::Inline,
            "sst" => Self::StringTable,
            "si" => Self::StringItem,
            "r" => Self::Run,
            "t" => Self::Text,
            _ => Self::Other,
        }
    }
}

enum XmlError {
    Broken(String),
    Refused(String),
}

impl From<XmlError> for String {
    fn from(value: XmlError) -> Self {
        match value {
            XmlError::Broken(message) | XmlError::Refused(message) => message,
        }
    }
}

enum Node<'a> {
    Open(Tag, BytesStart<'a>),
    Close(Tag),
    Text(Cow<'a, str>),
    Character(char),
    End,
}

struct Xml<'a> {
    source: NsReader<&'a [u8]>,
    path: Vec<Tag>,
    root: bool,
    events: usize,
}

impl<'a> Xml<'a> {
    fn new(text: &'a str) -> Self {
        let mut source = NsReader::from_str(text);
        source.config_mut().expand_empty_elements = true;
        Self { source, path: Vec::new(), root: false, events: 0 }
    }

    fn next(&mut self) -> Result<Node<'a>, XmlError> {
        loop {
            self.events += 1;
            if self.events > MAX_XML_EVENTS {
                return Err(XmlError::Refused("spreadsheet XML exceeds the event limit".into()));
            }
            let event = self.source.read_event().map_err(|e| XmlError::Broken(format!("invalid spreadsheet XML: {e}")))?;
            match event {
                Event::Start(element) => {
                    if self.path.len() == MAX_XML_DEPTH {
                        return Err(XmlError::Refused("spreadsheet XML is nested too deeply".into()));
                    }
                    if self.path.is_empty() && std::mem::replace(&mut self.root, true) {
                        return Err(XmlError::Refused("multiple roots in spreadsheet XML".into()));
                    }
                    let (ns, local) = self.source.resolver().resolve_element(element.name());
                    let tag = Tag::read(local.as_ref(), ns);
                    self.path.push(tag);
                    return Ok(Node::Open(tag, element));
                }
                Event::End(_) => {
                    let tag = self.path.pop().ok_or_else(|| XmlError::Broken("unexpected closing spreadsheet tag".into()))?;
                    return Ok(Node::Close(tag));
                }
                Event::Text(value) => {
                    let value = value.xml10_content();
                    if self.path.is_empty() && !value.trim().is_empty() {
                        return Err(XmlError::Refused("text outside the spreadsheet root element".into()));
                    }
                    return Ok(Node::Text(value));
                }
                Event::CData(value) if !self.path.is_empty() => {
                    return Ok(Node::Text(value.xml10_content()));
                }
                Event::GeneralRef(value) if !self.path.is_empty() => {
                    return reference(&value).map(Node::Character);
                }
                Event::DocType(_) | Event::CData(_) | Event::GeneralRef(_) => {
                    return Err(XmlError::Refused("unsupported declaration or misplaced text in spreadsheet XML".into()));
                }
                Event::Eof if self.path.is_empty() && self.root => return Ok(Node::End),
                Event::Eof => return Err(XmlError::Broken("incomplete spreadsheet XML".into())),
                _ => {}
            }
        }
    }

    fn root(&mut self, expected: &[Tag]) -> Result<Tag, String> {
        loop {
            match self.next()? {
                Node::Open(tag, _) if expected.contains(&tag) => return Ok(tag),
                Node::Open(..) | Node::Close(_) | Node::End => {
                    return Err("unexpected spreadsheet XML part".into());
                }
                _ => {}
            }
        }
    }

    fn relationship_id<'b>(&self, node: &'b BytesStart<'_>) -> Result<Option<Cow<'b, str>>, String> {
        let mut plain = None;
        for attribute in node.attributes() {
            let attribute = attribute.map_err(|e| format!("invalid sheet attribute: {e}"))?;
            let (ns, local) = self.source.resolver().resolve_attribute(attribute.key);
            if local.as_ref() != "id" {
                continue;
            }
            let namespaced = matches!(ns, ResolveResult::Bound(uri) if uri.as_ref() == DOC_REL || uri.as_ref() == STRICT_REL)
                || attribute.key.as_ref() == "r:id" && matches!(ns, ResolveResult::Unknown(_));
            if namespaced {
                return attr_value(&attribute).map(|value| Some(Cow::Owned(value.into_owned())));
            }
            if matches!(ns, ResolveResult::Unbound) {
                plain = Some(attr_value(&attribute)?.into_owned());
            }
        }
        Ok(plain.map(Cow::Owned))
    }
}

fn reference(input: &BytesRef<'_>) -> Result<char, XmlError> {
    let character = match input.as_ref() {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => input.resolve_char_ref().ok().flatten(),
    };
    character.filter(|&ch| xml_char(ch)).ok_or_else(|| XmlError::Refused("invalid entity in spreadsheet XML".into()))
}

fn xml_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}')
}

fn attr_value<'a>(attribute: &'a quick_xml::events::attributes::Attribute<'_>) -> Result<Cow<'a, str>, String> {
    if attribute.value.len() > MAX_META_FIELD {
        return Err("spreadsheet attribute exceeds the size limit".into());
    }
    let value = attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(|e| format!("invalid spreadsheet attribute: {e}"))?;
    if !value.chars().all(xml_char) {
        return Err("invalid character in spreadsheet attribute".into());
    }
    Ok(value)
}

fn attr(node: &BytesStart<'_>, key: &str) -> Result<Option<String>, String> {
    node.try_get_attribute(key).map_err(|e| format!("invalid spreadsheet attribute: {e}"))?.map(|a| attr_value(&a).map(Cow::into_owned)).transpose()
}

fn part_xml(book: &mut Archive<'_>, path: &str) -> Result<String, String> {
    let bytes = book.part(path)?;
    let (wide, big) = if bytes.starts_with(b"\xff\xfe") {
        (Some(&bytes[2..]), false)
    } else if bytes.starts_with(b"\xfe\xff") {
        (Some(&bytes[2..]), true)
    } else if bytes.starts_with(b"<\x00") {
        (Some(bytes.as_slice()), false)
    } else if bytes.starts_with(b"\x00<") {
        (Some(bytes.as_slice()), true)
    } else {
        (None, false)
    };
    let Some(wide) = wide else {
        return String::from_utf8(bytes).map_err(|_| format!("invalid UTF-8 in spreadsheet part {path}"));
    };
    let (pairs, tail) = wide.as_chunks::<2>();
    if !tail.is_empty() {
        return Err(format!("invalid UTF-16 in spreadsheet part {path}"));
    }
    let mut output = String::new();
    for decoded in char::decode_utf16(pairs.iter().copied().map(|pair| if big { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) })) {
        let ch = decoded.map_err(|_| format!("invalid UTF-16 in spreadsheet part {path}"))?;
        if output.len() + ch.len_utf8() > (128 << 20) {
            return Err("spreadsheet XML exceeds the decoded size limit".into());
        }
        output.push(ch);
    }
    Ok(output)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RelationKind {
    Office,
    Sheet,
    Chart,
    Dialog,
    Macro,
    Strings,
    Other,
}

fn relationship_kind(value: &str) -> RelationKind {
    let suffix = value.rsplit_once('/').and_then(|(prefix, name)| {
        (prefix == DOC_REL || prefix == STRICT_REL || prefix == "http://schemas.microsoft.com/office/2006/relationships").then_some(name)
    });
    match suffix {
        Some("officeDocument") => RelationKind::Office,
        Some("worksheet") => RelationKind::Sheet,
        Some("chartsheet") => RelationKind::Chart,
        Some("dialogsheet") => RelationKind::Dialog,
        Some("xlMacrosheet" | "xlIntlMacrosheet") => RelationKind::Macro,
        Some("sharedStrings") => RelationKind::Strings,
        _ => RelationKind::Other,
    }
}

struct Relationship {
    kind: RelationKind,
    target: Option<PartName>,
}

#[derive(Default)]
struct Relationships {
    by_id: HashMap<String, Relationship>,
    ordered: Vec<String>,
}

impl Relationships {
    fn first(&self, kind: RelationKind) -> Option<&PartName> {
        self.ordered.iter().filter_map(|id| self.by_id.get(id)).find_map(|entry| (entry.kind == kind).then_some(entry.target.as_ref()).flatten())
    }
}

fn rels_path(part: &str) -> String {
    if let Some((directory, file)) = part.rsplit_once('/') { format!("{directory}/_rels/{file}.rels") } else { format!("_rels/{part}.rels") }
}

struct PartName {
    encoded: String,
    decoded: Option<String>,
}

impl PartName {
    fn lookup<'a>(&'a self, book: &Archive<'_>) -> &'a str {
        if !book.has(&self.encoded)
            && let Some(decoded) = &self.decoded
        {
            return decoded;
        }
        &self.encoded
    }
}

fn target_path(source: &str, target: &str) -> Option<PartName> {
    if target.starts_with("//") || target.ends_with('/') || target.is_empty() {
        return None;
    }
    let mut normalized: Vec<(String, String)> = if target.starts_with('/') {
        Vec::new()
    } else {
        source.rsplit_once('/').map(|(folder, _)| folder.split('/').map(|item| (item.to_owned(), item.to_owned())).collect()).unwrap_or_default()
    };
    for segment in target.trim_start_matches('/').split('/') {
        let mut bytes = Vec::with_capacity(segment.len());
        let mut rest = segment.as_bytes();
        while let Some((&first, tail)) = rest.split_first() {
            if first == b'%' {
                let [hi, lo, remaining @ ..] = tail else {
                    return None;
                };
                let high = (*hi as char).to_digit(16)?;
                let low = (*lo as char).to_digit(16)?;
                let byte = (high * 16 + low) as u8;
                if matches!(byte, b'/' | b'\\' | b'%' | b'?' | b'#') {
                    return None;
                }
                bytes.push(byte);
                rest = remaining;
            } else {
                bytes.push(first);
                rest = tail;
            }
        }
        let decoded = String::from_utf8(bytes).ok()?;
        if decoded.bytes().any(|b| b.is_ascii_control() || matches!(b, b'\\' | b':' | b'?' | b'#')) {
            return None;
        }
        match decoded.as_str() {
            "." => {}
            ".." => {
                normalized.pop()?;
            }
            "" => return None,
            _ => normalized.push((segment.to_owned(), decoded)),
        }
    }
    if normalized.is_empty() {
        return None;
    }
    let (encoded, decoded): (Vec<_>, Vec<_>) = normalized.into_iter().unzip();
    let encoded = encoded.join("/");
    let decoded = decoded.join("/");
    let decoded = (decoded != encoded).then_some(decoded);
    Some(PartName { encoded, decoded })
}

fn relationships(book: &mut Archive<'_>, part: &str, source: &str) -> Result<Relationships, String> {
    let mut result = Relationships::default();
    if !book.has(part) {
        return Ok(result);
    }
    let input = part_xml(book, part)?;
    let mut xml = Xml::new(&input);
    xml.root(&[Tag::Relationships])?;
    loop {
        match xml.next()? {
            Node::Open(Tag::Relationship, element) if xml.path == [Tag::Relationships, Tag::Relationship] => {
                if result.ordered.len() == MAX_RELS {
                    return Err("spreadsheet relationship count exceeds the limit".into());
                }
                let Some(id) = attr(&element, "Id")?.filter(|id| !id.is_empty()) else {
                    continue;
                };
                if result.by_id.contains_key(&id) {
                    return Err("duplicate spreadsheet relationship id".into());
                }
                let kind = attr(&element, "Type")?.map_or(RelationKind::Other, |value| relationship_kind(&value));
                let external = attr(&element, "TargetMode")?.is_some_and(|mode| mode.eq_ignore_ascii_case("External"));
                let target = if external { None } else { attr(&element, "Target")?.and_then(|target| target_path(source, &target)) };
                result.ordered.push(id.clone());
                result.by_id.insert(id, Relationship { kind, target });
            }
            Node::End => return Ok(result),
            _ => {}
        }
    }
}

struct Tab {
    name: String,
    id: Option<String>,
}

fn workbook(input: &str) -> Result<(bool, Vec<Tab>), String> {
    let mut tabs = Vec::new();
    let mut date_1904 = false;
    let mut xml = Xml::new(input);
    xml.root(&[Tag::Workbook])?;
    loop {
        match xml.next()? {
            Node::Open(Tag::WorkbookPr, element) if xml.path == [Tag::Workbook, Tag::WorkbookPr] => {
                date_1904 = attr(&element, "date1904")?.is_some_and(|value| truth(&value));
            }
            Node::Open(Tag::Sheet, element) if xml.path == [Tag::Workbook, Tag::Sheets, Tag::Sheet] => {
                if tabs.len() == MAX_TABS {
                    return Err("spreadsheet worksheet count exceeds the limit".into());
                }
                tabs.push(Tab { name: attr(&element, "name")?.unwrap_or_default(), id: xml.relationship_id(&element)?.map(Cow::into_owned) });
            }
            Node::End => return Ok((date_1904, tabs)),
            _ => {}
        }
    }
}

#[derive(Default)]
struct TextBuffer {
    data: String,
    clipped: bool,
}

impl TextBuffer {
    fn push(&mut self, value: &str) {
        if self.clipped {
            return;
        }
        let available = MAX_RAW_TEXT.saturating_sub(self.data.len());
        if value.len() > available {
            self.clipped = true;
            self.data.push_str(&value[..value.floor_char_boundary(available)]);
        } else {
            self.data.push_str(value);
        }
    }

    fn character(&mut self, ch: char) {
        self.push(ch.encode_utf8(&mut [0; 4]));
    }

    fn raw(&self) -> Option<&str> {
        (!self.clipped).then_some(self.data.trim())
    }

    fn plain(self) -> String {
        let Some((end, _)) = self.data.char_indices().nth(MAX_CELL_CHARS) else {
            return self.data;
        };
        let mut data = self.data;
        data.truncate(end);
        data.shrink_to_fit();
        data
    }

    fn decoded(self) -> String {
        if !self.data.contains("_x") {
            return self.plain();
        }
        let mut text = self.data.as_str();
        let mut output = String::new();
        for _ in 0..MAX_CELL_CHARS {
            if text.is_empty() {
                break;
            }
            match escape_unit(text) {
                Some((unit, remaining)) => {
                    if let Some(ch) = char::from_u32(u32::from(unit)) {
                        output.push(ch);
                        text = remaining;
                    } else if (0xd800..=0xdbff).contains(&unit)
                        && let Some((low, tail)) = escape_unit(remaining)
                        && (0xdc00..=0xdfff).contains(&low)
                    {
                        let combined = 0x10000 + ((u32::from(unit) - 0xd800) << 10) + (u32::from(low) - 0xdc00);
                        output.push(char::from_u32(combined).unwrap_or(char::REPLACEMENT_CHARACTER));
                        text = tail;
                    } else {
                        output.push('_');
                        text = &text[1..];
                    }
                }
                None => {
                    let Some(ch) = text.chars().next() else { break };
                    output.push(ch);
                    text = &text[ch.len_utf8()..];
                }
            }
        }
        output
    }
}

fn escape_unit(text: &str) -> Option<(u16, &str)> {
    let unit = text.as_bytes().get(..7)?;
    if &unit[..2] != b"_x" || unit[6] != b'_' || !unit[2..6].iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    Some((u16::from_str_radix(&text[2..6], 16).ok()?, &text[7..]))
}

fn shared_strings(input: &str) -> Result<Vec<Box<str>>, String> {
    let mut xml = Xml::new(input);
    xml.root(&[Tag::StringTable])?;
    let mut all = Vec::new();
    let mut entry = None;
    let mut bytes = 0;
    loop {
        match xml.next()? {
            Node::Open(Tag::StringItem, _) if xml.path == [Tag::StringTable, Tag::StringItem] => {
                if all.len() == MAX_SHARED_ITEMS {
                    return Err("spreadsheet shared-string count exceeds the limit".into());
                }
                entry = Some(TextBuffer::default());
            }
            Node::Close(Tag::StringItem) if xml.path == [Tag::StringTable] => {
                let value = entry.take().unwrap_or_default().decoded();
                bytes += value.len();
                if bytes > MAX_TEXT_BYTES {
                    return Err("spreadsheet shared strings exceed the text limit".into());
                }
                all.push(value.into_boxed_str());
            }
            Node::Text(value) if item_text(&xml.path) => {
                if let Some(text) = &mut entry {
                    text.push(&value);
                }
            }
            Node::Character(ch) if item_text(&xml.path) => {
                if let Some(text) = &mut entry {
                    text.character(ch);
                }
            }
            Node::End => return Ok(all),
            _ => {}
        }
    }
}

fn item_text(path: &[Tag]) -> bool {
    matches!(path, [Tag::StringTable, Tag::StringItem, Tag::Text] | [Tag::StringTable, Tag::StringItem, Tag::Run, Tag::Text])
}

fn truth(value: &str) -> bool {
    value == "1" || value.eq_ignore_ascii_case("true")
}

fn excel_error(raw: &str) -> &'static str {
    const ERRORS: &[&str] = &[
        "#NULL!",
        "#DIV/0!",
        "#VALUE!",
        "#REF!",
        "#NAME?",
        "#NUM!",
        "#N/A",
        "#GETTING_DATA",
        "#SPILL!",
        "#CALC!",
        "#BLOCKED!",
        "#PYTHON!",
        "#BUSY!",
        "#TIMEOUT!",
    ];
    ERRORS.iter().copied().find(|code| code.eq_ignore_ascii_case(raw)).unwrap_or("#VALUE!")
}

fn read_clock(input: &str) -> Option<f64> {
    let mut fields = input.split_once('+').map_or(input, |(clock, _)| clock).split(':');
    let hour: u32 = fields.next()?.parse().ok()?;
    let minute: u32 = fields.next()?.parse().ok()?;
    let second: f64 = fields.next().unwrap_or("0").parse().ok()?;
    if fields.next().is_some() || hour >= 24 || minute >= 60 || !(0.0..61.0).contains(&second) {
        return None;
    }
    Some((f64::from(hour * 3600 + minute * 60) + second) / 86_400.0)
}

fn date_serial(raw: &str, date_1904: bool) -> Option<f64> {
    // The reader historically treats Z and positive UTC offsets as annotations;
    // the saved wall-clock time supplies the fraction of the serial day.
    let raw = raw.strip_suffix('Z').unwrap_or(raw);
    let (date, fraction) = if let Some((date, clock)) = raw.split_once('T') {
        (date, read_clock(clock)?)
    } else if raw.contains(':') {
        return read_clock(raw);
    } else {
        (raw, 0.0)
    };
    let mut parts = date.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=9999).contains(&year) || !(1..=31).contains(&day) {
        return None;
    }
    let origin = if date_1904 { NaiveDate::from_ymd_opt(1904, 1, 1)? } else { NaiveDate::from_ymd_opt(1899, 12, 31)? };
    let gregorian = NaiveDate::from_ymd_opt(year, month, 1)?.checked_add_days(Days::new(u64::from(day - 1)))?;
    let days = gregorian.signed_duration_since(origin).num_days();
    if days < 0 || !date_1904 && days == 0 {
        return None;
    }
    let leap_padding = i64::from(!date_1904 && (year, month) >= (1900, 3));
    Some((days + leap_padding) as f64 + fraction)
}

#[derive(Clone, Copy)]
enum CellType {
    Numeric,
    Shared,
    Text,
    Inline,
    Bool,
    Error,
    Date,
}

impl CellType {
    fn read(value: &str) -> Self {
        match value {
            "s" => Self::Shared,
            "str" => Self::Text,
            "inlineStr" => Self::Inline,
            "b" => Self::Bool,
            "e" => Self::Error,
            "d" => Self::Date,
            _ => Self::Numeric,
        }
    }
}

#[derive(Default)]
enum CellContent {
    #[default]
    Absent,
    Capturing(TextBuffer),
    Saved(TextBuffer),
}

impl CellContent {
    fn open(&mut self) {
        *self = match std::mem::take(self) {
            Self::Absent => Self::Capturing(TextBuffer::default()),
            Self::Capturing(text) | Self::Saved(text) => Self::Saved(text),
        };
    }

    fn close(&mut self) {
        if let Self::Capturing(text) = self {
            *self = Self::Saved(std::mem::take(text));
        }
    }

    fn text(&mut self) -> Option<&mut TextBuffer> {
        match self {
            Self::Capturing(text) => Some(text),
            Self::Absent | Self::Saved(_) => None,
        }
    }

    fn buffer(self) -> Option<TextBuffer> {
        match self {
            Self::Capturing(text) | Self::Saved(text) => Some(text),
            Self::Absent => None,
        }
    }
}

struct Cell {
    column: u32,
    kind: CellType,
    value: CellContent,
    inline: CellContent,
}

impl Cell {
    fn new(column: u32, kind: CellType) -> Self {
        Self { column, kind, value: CellContent::Absent, inline: CellContent::Absent }
    }

    fn display(self, strings: &[Box<str>], date_1904: bool) -> String {
        if matches!(self.kind, CellType::Inline)
            && let Some(inline) = self.inline.buffer()
        {
            return inline.decoded();
        }
        let Some(value) = self.value.buffer() else { return String::new() };
        let raw = value.raw();
        match self.kind {
            CellType::Text | CellType::Inline => value.decoded(),
            CellType::Shared => raw
                .and_then(|value| value.parse::<usize>().ok())
                .and_then(|index| strings.get(index))
                .map_or_else(String::new, |value| value.as_ref().to_owned()),
            CellType::Numeric => {
                raw.and_then(|value| value.parse::<f64>().ok()).map_or_else(String::new, |value| number(if value == 0.0 { 0.0 } else { value }))
            }
            CellType::Date => raw.and_then(|value| date_serial(value, date_1904)).map_or_else(String::new, number),
            CellType::Bool => if raw.is_some_and(truth) { "TRUE" } else { "FALSE" }.into(),
            CellType::Error => raw.map_or_else(String::new, |value| excel_error(value).into()),
        }
    }

    fn text(&mut self, path: &[Tag]) -> Option<&mut TextBuffer> {
        const VALUE: &[Tag] = &[Tag::Worksheet, Tag::SheetData, Tag::Row, Tag::Cell, Tag::Value];
        const INLINE: &[Tag] = &[Tag::Worksheet, Tag::SheetData, Tag::Row, Tag::Cell, Tag::Inline];
        if path == VALUE {
            self.value.text()
        } else if matches!(path.strip_prefix(INLINE), Some([Tag::Text] | [Tag::Run, Tag::Text])) {
            self.inline.text()
        } else {
            None
        }
    }
}

fn coordinate(reference: &str) -> Option<u32> {
    let address = reference.strip_prefix('$').unwrap_or(reference);
    let split = address.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=3).contains(&split) {
        return None;
    }
    let (letters, row) = address.split_at(split);
    let row = row.strip_prefix('$').unwrap_or(row);
    if row.is_empty() || !row.bytes().all(|c| c.is_ascii_digit()) || !(1..=GRID_ROWS).contains(&row.parse::<u32>().ok()?) {
        return None;
    }
    let col = letters.bytes().fold(0u32, |number, letter| 26 * number + u32::from(letter.to_ascii_uppercase() - b'A' + 1));
    (col <= GRID_COLS).then_some(col - 1)
}

struct Row {
    index: u32,
    next_col: u32,
    values: BTreeMap<u32, String>,
    bytes: usize,
}

impl Row {
    fn new(index: u32) -> Self {
        Self { index, next_col: 0, values: BTreeMap::new(), bytes: 0 }
    }

    fn column(&mut self, reference: Option<&str>) -> Option<u32> {
        let index = if let Some(address) = reference { coordinate(address)? } else { self.next_col };
        self.next_col = index.saturating_add(1);
        (self.index < MAX_ROWS as u32 && index < MAX_COLS as u32).then_some(index)
    }

    fn save(&mut self, column: u32, text: String) -> Result<(), String> {
        if !text.is_empty() {
            let old_len = self.values.get(&column).map_or(0, String::len);
            self.bytes = self.bytes - old_len + text.len();
            if self.bytes > MAX_TEXT_BYTES {
                return Err("spreadsheet row exceeds the text limit".into());
            }
            self.values.insert(column, text);
        }
        Ok(())
    }

    fn flush(self, output: &mut SparseRows) -> Result<(), String> {
        for (column, text) in self.values {
            output.push(self.index, column, || text)?;
        }
        Ok(())
    }
}

fn read_sheet(input: &str, strings: &[Box<str>], date_1904: bool) -> Result<super::NumberedRows, String> {
    let mut xml = Xml::new(input);
    let root = xml.root(&[Tag::Worksheet, Tag::Chartsheet, Tag::Dialogsheet, Tag::Macrosheet])?;
    let mut output = SparseRows::default();
    let mut next_row = 0;
    let mut completed_rows = 0u32;
    let mut row = None;
    let mut cell = None;

    const ROW: &[Tag] = &[Tag::Worksheet, Tag::SheetData, Tag::Row];
    const CELL: &[Tag] = &[Tag::Worksheet, Tag::SheetData, Tag::Row, Tag::Cell];
    loop {
        let event = match xml.next() {
            Ok(event) => event,
            Err(XmlError::Broken(_)) if root == Tag::Worksheet && completed_rows != 0 => break,
            Err(error) => return Err(error.into()),
        };
        match event {
            Node::Open(Tag::Row, element) if xml.path == ROW => {
                let saved = attr(&element, "r")?;
                let number = match saved {
                    None => Some(next_row),
                    Some(ref text) if text.bytes().all(|b| b.is_ascii_digit()) && !text.is_empty() => {
                        text.parse::<u32>().ok().filter(|n| (1..=GRID_ROWS).contains(n)).map(|n| n - 1)
                    }
                    _ => Some(next_row),
                };
                row = number.filter(|&index| index < GRID_ROWS).map(|index| {
                    next_row = index + 1;
                    Row::new(index)
                });
            }
            Node::Open(Tag::Cell, element) if xml.path == CELL => {
                if let Some(row) = row.as_mut() {
                    let position = attr(&element, "r")?;
                    if let Some(column) = row.column(position.as_deref()) {
                        let kind = attr(&element, "t")?.map_or(CellType::Numeric, |name| CellType::read(&name));
                        cell = Some(Cell::new(column, kind));
                    }
                }
            }
            Node::Open(Tag::Value, _) if xml.path.strip_suffix(&[Tag::Value]) == Some(CELL) => {
                if let Some(cell) = cell.as_mut() {
                    cell.value.open();
                }
            }
            Node::Open(Tag::Inline, _) if xml.path.strip_suffix(&[Tag::Inline]) == Some(CELL) => {
                if let Some(cell) = cell.as_mut() {
                    cell.inline.open();
                }
            }
            Node::Close(Tag::Value) if xml.path == CELL => {
                if let Some(cell) = cell.as_mut() {
                    cell.value.close();
                }
            }
            Node::Close(Tag::Inline) if xml.path == CELL => {
                if let Some(cell) = cell.as_mut() {
                    cell.inline.close();
                }
            }
            Node::Text(text) => {
                if let Some(buffer) = cell.as_mut().and_then(|cell| cell.text(&xml.path)) {
                    buffer.push(&text);
                }
            }
            Node::Character(ch) => {
                if let Some(buffer) = cell.as_mut().and_then(|cell| cell.text(&xml.path)) {
                    buffer.character(ch);
                }
            }
            Node::Close(Tag::Cell) if xml.path == ROW => {
                if let Some((cell, row)) = cell.take().zip(row.as_mut()) {
                    row.save(cell.column, cell.display(strings, date_1904))?;
                }
            }
            Node::Close(Tag::Row) if xml.path == [Tag::Worksheet, Tag::SheetData] => {
                if let Some(row) = row.take() {
                    row.flush(&mut output)?;
                    completed_rows += 1;
                }
            }
            Node::End => break,
            _ => {}
        }
    }
    Ok(output.data)
}

#[derive(Default)]
struct BinaryTypes {
    parts: HashMap<String, String>,
    extensions: HashMap<String, String>,
}

impl BinaryTypes {
    fn read(book: &mut Archive<'_>) -> Result<Self, String> {
        let input = part_xml(book, "[Content_Types].xml")?;
        let mut xml = Xml::new(&input);
        xml.root(&[Tag::Types])?;
        let mut types = Self::default();
        loop {
            let (element, key, map) = match xml.next()? {
                Node::Open(Tag::OverrideType, element) if xml.path == [Tag::Types, Tag::OverrideType] => (element, "PartName", &mut types.parts),
                Node::Open(Tag::DefaultType, element) if xml.path == [Tag::Types, Tag::DefaultType] => (element, "Extension", &mut types.extensions),
                Node::End => return Ok(types),
                _ => continue,
            };
            if map.len() == MAX_RELS {
                return Err("spreadsheet content types exceed the count limit".into());
            }
            let (Some(raw), Some(kind)) = (attr(&element, key)?, attr(&element, "ContentType")?) else {
                continue;
            };
            let name = if key == "PartName" {
                let Some(canonical) = Self::part_key(&raw) else {
                    continue;
                };
                canonical
            } else {
                raw.to_ascii_lowercase()
            };
            map.entry(name).or_insert(kind);
        }
    }

    fn part_key(path: &str) -> Option<String> {
        let path = target_path("", path)?;
        Some(path.decoded.unwrap_or(path.encoded).to_ascii_lowercase())
    }

    fn check(&self, path: &str, expected: &str) -> Result<(), String> {
        let found = Self::part_key(path)
            .and_then(|key| self.parts.get(&key))
            .or_else(|| path.rsplit_once('.').and_then(|(_, ext)| self.extensions.get(&ext.to_ascii_lowercase())));
        if found.is_some_and(|mime| mime.eq_ignore_ascii_case(expected)) {
            Ok(())
        } else {
            Err(format!("unexpected workbook content type for {path}"))
        }
    }
}

fn binary_part(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("bin"))
}

pub(super) fn read(book: &mut Archive<'_>, pick: Option<Pick<'_>>) -> Result<super::Content, String> {
    let root = relationships(book, "_rels/.rels", "")?;
    let conventional = if !book.has("xl/workbook.xml") && book.has("xl/workbook.bin") { "xl/workbook.bin" } else { "xl/workbook.xml" };
    let path = root.first(RelationKind::Office).map(|target| target.lookup(book)).filter(|target| book.has(target)).unwrap_or(conventional);
    let binary_types = if binary_part(path) {
        let entries = BinaryTypes::read(book)?;
        entries.check(path, BINARY_BOOK)?;
        Some(entries)
    } else {
        None
    };
    let (date_1904, tabs) = if binary_types.is_some() { binary::workbook(&book.part(path)?)? } else { workbook(&part_xml(book, path)?)? };
    let names: Vec<String> = tabs.iter().map(|item| item.name.clone()).collect();
    let Some(pick) = pick else {
        return Ok((names, Default::default()));
    };
    let tab = &tabs[resolve(&names, pick)?];

    let links = relationships(book, &rels_path(path), path)?;
    let sheet_path = tab
        .id
        .as_deref()
        .and_then(|id| links.by_id.get(id))
        .and_then(|relationship| relationship.target.as_ref())
        .map(|target| target.lookup(book))
        .ok_or_else(|| format!("worksheet {:?} has no internal package part", tab.name))?;
    let default_strings = if binary_types.is_some() { "sharedStrings.bin" } else { "sharedStrings.xml" };
    let conventional_strings = path.rsplit_once('/').map_or_else(|| default_strings.to_owned(), |(base, _)| format!("{base}/{default_strings}"));
    let strings_path = links.first(RelationKind::Strings).map(|target| target.lookup(book)).unwrap_or(&conventional_strings);
    let rows = if let Some(types) = binary_types {
        types.check(sheet_path, BINARY_SHEET)?;
        let strings = if book.has(strings_path) {
            types.check(strings_path, BINARY_STRINGS)?;
            binary::shared_strings(&book.part(strings_path)?)?
        } else {
            Vec::new()
        };
        binary::read_sheet(&book.part(sheet_path)?, &strings)?
    } else {
        let strings = if book.has(strings_path) { shared_strings(&part_xml(book, strings_path)?)? } else { Vec::new() };
        read_sheet(&part_xml(book, sheet_path)?, &strings, date_1904)?
    };
    Ok((names, rows))
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::*;

    fn fixture(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &(name, bytes) in parts {
            archive.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    #[test]
    fn names_and_selected_rows_follow_strict_package_relationships() {
        let package = fixture(&[
            ("_rels/.rels", format!(
                "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"book\" Type=\"{STRICT_REL}/officeDocument\" Target=\"package/tabs.xml\"/></Relationships>"
            ).as_bytes()),
            ("package/tabs.xml", format!(
                "<s:workbook xmlns:s=\"http://purl.oclc.org/ooxml/spreadsheetml/main\" xmlns:link=\"{STRICT_REL}\"><s:workbookPr date1904=\"1\"/><s:sheets><s:sheet name=\"Dispatch &amp; Orders\" link:id=\"orders\"/><s:sheet state=\"veryHidden\" name=\"Graph\" link:id=\"chart\"/><s:sheet name=\"Remote\" link:id=\"remote\"/><s:sheet name=\"Lost\" link:id=\"missing\"/></s:sheets></s:workbook>"
            ).as_bytes()),
            ("package/_rels/tabs.xml.rels", format!(
                "<Relationships><Relationship Id=\"orders\" Type=\"{STRICT_REL}/worksheet\" Target=\"../Data/First%20Tray.xml\"/><Relationship Id=\"chart\" Type=\"{STRICT_REL}/chartsheet\" Target=\"/Data/chart.xml\"/><Relationship Id=\"strings\" Type=\"{STRICT_REL}/sharedStrings\" Target=\"/Data/phrases.xml\"/><Relationship Id=\"remote\" Type=\"{STRICT_REL}/worksheet\" Target=\"https://invalid.example/remote.xml\" TargetMode=\"External\"/></Relationships>"
            ).as_bytes()),
            ("Data/First%20Tray.xml", br#"<x:worksheet xmlns:x="http://purl.oclc.org/ooxml/spreadsheetml/main"><x:sheetData><x:row><x:c t="s"><x:v>0</x:v></x:c><x:c t="d"><x:v>1904-01-02T12:00:00</x:v></x:c></x:row></x:sheetData></x:worksheet>"#),
            ("Data/chart.xml", br#"<chartsheet/>"#),
            ("Data/phrases.xml", br#"<sst><si><r><t>Kit</t></r><r><t> 42</t></r><rPh><t>phonetic hint</t></rPh></si></sst>"#),
            ("xl/vbaProject.bin", b"uninterpreted macro storage"),
        ]);
        let names = ["Dispatch & Orders", "Graph", "Remote", "Lost"];
        let mut book = Archive::open(&package).unwrap();
        assert_eq!(read(&mut book, None).unwrap(), (names.map(str::to_owned).to_vec(), Default::default()));
        let mut book = Archive::open(&package).unwrap();
        assert_eq!(read(&mut book, Some(Pick::Name("dispatch & orders"))).unwrap().1.into_values().collect::<Vec<_>>(), [["Kit 42", "1.5"]]);
        let mut book = Archive::open(&package).unwrap();
        assert!(read(&mut book, Some(Pick::Index(1))).unwrap().1.is_empty());
        for index in [2, 3] {
            let mut book = Archive::open(&package).unwrap();
            assert!(read(&mut book, Some(Pick::Index(index))).unwrap_err().contains("no internal"));
        }
    }

    #[test]
    fn recipients_keep_sheet_coordinates_and_read_only_cached_values() {
        let strings =
            shared_strings(r#"<sst count="1"><si><t>   hello &lt;world&gt;</t></si><si><r><t>_xD83D_</t></r><r><t>_xDE03_</t></r></si></sst>"#)
                .unwrap();
        let contents = r#"<worksheet><sheetData>
            <row r="4">
                <c r="D7" s="4"><f>external.xlsx!A1</f><v>45351.5</v></c>
                <c r="B4" t="s"><v>0</v></c>
                <c t="s"><v>1</v></c>
                <c r="E4" t="inlineStr"><v>ignore me</v><is><t>do<![CDATA[ & ]]>not</t><rPh><t>say this</t></rPh></is></c>
                <c r="F4" t="str"><f>WRITE()</f><v>_x005F_x0020_ &#x1f30d;</v></c>
                <c r="G4" t="b"><v>TRUE</v></c>
                <c r="H4" t="e"><v>#ref!</v></c>
                <c r="I4" t="d"><v>1900-02-29T06:00:00</v></c>
                <c r="J4" t="e"><v>#NOT_EXCEL!</v></c>
                <c r="Z4"><v>NaN</v></c>
                <c r="J4" t="s"><v>1234567</v></c>
                <c r="XFE4"><v>1</v></c>
            </row>
            <row r="8"><c r="$B$8" t="str"><v>south</v></c></row>
            <row r="100001"><c><v>2</v></c></row>
        </sheetData></worksheet>"#;
        let rows = read_sheet(contents, &strings, false).unwrap();
        assert!(rows.contains_key(&7));
        let rows = rows.into_values().collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], ["", "   hello <world>", "😃", "45351.5", "do & not", "_x0020_ 🌍", "TRUE", "#REF!", "60.25", "#VALUE!"]);
        assert_eq!(rows[1], ["", "south"]);
    }

    #[test]
    fn styles_never_replace_the_numeric_cache_and_shared_strings_have_a_conventional_path() {
        let standard = fixture(&[
            ("xl/workbook.xml", br#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Roster" r:id="tab"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", br#"<Relationships><Relationship Id="tab" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
            ("xl/worksheets/sheet1.xml", br#"<worksheet><sheetData><row><c t="s"><v>0</v></c><c s="1"><v>45292</v></c><c t="d"><v>2024-01-01</v></c></row></sheetData></worksheet>"#),
            ("xl/sharedStrings.xml", br#"<sst><si><t>Date</t></si></sst>"#),
            ("xl/styles.xml", br#"<styleSheet><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#),
        ]);
        let mut book = Archive::open(&standard).unwrap();
        assert_eq!(read(&mut book, Some(Pick::Index(0))).unwrap().1.into_values().collect::<Vec<_>>(), [["Date", "45292", "45292"]]);
    }

    #[test]
    fn malformed_rows_are_never_partially_committed_and_entities_are_refused() {
        let broken = "<worksheet><sheetData><row><c><v>7</v></c></row><row><c><v>99</v></c><c><v>unclosed";
        assert_eq!(read_sheet(broken, &[], false).unwrap().into_values().collect::<Vec<_>>(), [["7"]]);
        let expansion = r#"<!DOCTYPE worksheet [<!ENTITY item SYSTEM "file:///guess.xml">]><worksheet><sheetData/></worksheet>"#;
        assert!(read_sheet(expansion, &[], false).is_err());
        assert!(read_sheet("<worksheet><sheetData><row><c t=\"str\"><v>&unknown;</v></c></row></sheetData></worksheet>", &[], false).is_err());
        assert!(read_sheet("<worksheet xmlns=\"urn:not-spreadsheetml\"/>", &[], false).is_err());
    }

    #[test]
    fn long_values_and_deep_xml_obey_bounds_without_losing_character_boundaries() {
        let value = "🧪".repeat(MAX_CELL_CHARS + 5);
        let styles = format!("<sst><si><t>{value}</t></si></sst>");
        assert_eq!(shared_strings(&styles).unwrap()[0].chars().count(), MAX_CELL_CHARS);
        let escapes = "_xD83D__xDCE5_".repeat(MAX_CELL_CHARS + 50);
        let worksheet = format!("<worksheet><sheetData><row><c t=\"str\"><v>{escapes}</v></c></row></sheetData></worksheet>");
        assert_eq!(read_sheet(&worksheet, &[], false).unwrap()[&0][0], "📥".repeat(MAX_CELL_CHARS));

        let nested = format!("<worksheet>{}{}</worksheet>", "<a>".repeat(MAX_XML_DEPTH), "</a>".repeat(MAX_XML_DEPTH));
        assert!(read_sheet(&nested, &[], false).unwrap_err().contains("nested too deeply"));
        assert!(target_path("xl/book.xml", "../../escape.xml").is_none());
        assert!(target_path("xl/book.xml", "%2E%2E/%2e%2e/escape.xml").is_none());
        assert!(target_path("xl/book.xml", "/a%2Fescape.xml").is_none());
        assert!(target_path("xl/book.xml", "//remote.example/sheet.xml").is_none());
        assert_eq!(target_path("xl/book.xml", "tables/../tables/sheet.xml").unwrap().encoded, "xl/tables/sheet.xml");
    }

    #[test]
    fn serial_conversion_preserves_both_epochs_and_excel_day_sixty() {
        for (raw, epoch, expected) in [
            ("1900-01-01", false, Some(1.0)),
            ("1900-02-28", false, Some(59.0)),
            ("1900-02-29", false, Some(60.0)),
            ("1900-03-01", false, Some(61.0)),
            ("1904-01-01", true, Some(0.0)),
            ("1903-12-31", true, None),
            ("2024-02-29T12:00:00+0530", false, Some(45351.5)),
            ("2024-02-29T12:00:00Z", false, Some(45351.5)),
            ("2024-02-29T12:00:00-05:00", false, None),
            ("2024-02-29Zgarbage", false, None),
            ("06:00", false, Some(0.25)),
        ] {
            assert_eq!(date_serial(raw, epoch), expected, "{raw}");
        }
    }
}
