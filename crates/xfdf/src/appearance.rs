//! Encode and decode the self-contained PDF object trees carried by XFDF appearances.

use std::{
    collections::HashSet,
    fmt::{self, Write},
};

use base64::Engine as _;
use craft_pdf::cos::Stream;

use super::common::{check_form_xml_depth, el_text, parse_form_xml};
use super::{Dict, Document, ObjRef, Object, PdfString};

pub(crate) const MAX_APPEARANCE_BYTES: usize = 16 << 20;
pub(crate) const MAX_IMPORT_APPEARANCE_BYTES: usize = 64 << 20;
const MAX_OBJECTS: usize = 100_000;
const MAX_LEVELS: usize = 64;

fn selected(doc: &Document, value: &Object, state: Option<&[u8]>) -> Option<std::sync::Arc<Object>> {
    let object = doc.resolve(value);
    match object.as_ref() {
        Object::Dict(choices) => Some(doc.resolve(choices.get(state?)?)),
        Object::Stream(_) => Some(object),
        _ => None,
    }
}

pub(crate) fn has_appearance(doc: &Document, annot: &Dict) -> bool {
    let Some(root) = annot.get(b"AP").map(|item| doc.resolve(item)) else { return false };
    let Some(value) = root.as_dict().and_then(|dict| dict.get(b"N")) else { return false };
    match doc.resolve(value).as_ref() {
        Object::Stream(_) => true,
        Object::Dict(choices) => !choices.is_empty() && choices.iter().all(|(_, value)| matches!(doc.resolve(value).as_ref(), Object::Stream(_))),
        _ => false,
    }
}

pub(crate) fn encode(doc: &Document, annot: &Dict, available: &mut usize) -> Option<String> {
    let root = doc.resolve(annot.get(b"AP")?);
    let root = root.as_dict()?;
    let state = annot.get(b"AS").map(|value| doc.resolve(value));
    let state = state.as_ref().and_then(|value| value.as_name());
    let normal = selected(doc, root.get(b"N")?, state)?;
    if !matches!(normal.as_ref(), Object::Stream(_)) {
        return None;
    }

    let mut writer = Encoder { doc, seen: HashSet::new(), visited: 1, text: LimitedText::new(MAX_APPEARANCE_BYTES.min(*available)) };
    writer.text.write_str("<DICT KEY=\"AP\">\n").ok()?;
    for (key, entry) in root.iter() {
        match key.as_slice() {
            b"N" | b"D" | b"R" => {
                let resolved = doc.resolve(entry);
                if let Object::Dict(states) = resolved.as_ref() {
                    if let Some(chosen) = state.and_then(|state| states.get(state)) {
                        writer.put(Some(key), chosen, 1).ok()?;
                    }
                } else {
                    writer.put(Some(key), entry, 1).ok()?;
                }
            }
            _ => writer.put(Some(key), entry, 1).ok()?,
        }
    }
    writer.text.write_str("</DICT>\n").ok()?;
    *available -= writer.text.buffer.len();

    // The surrounding XML can carry unwrapped base64. Decoders also accept
    // whitespace for compatibility with other XFDF writers.
    Some(base64::engine::general_purpose::STANDARD.encode(writer.text.buffer))
}

struct LimitedText {
    capacity: usize,
    buffer: String,
}

impl LimitedText {
    fn new(capacity: usize) -> Self {
        Self { capacity, buffer: String::new() }
    }

    fn xml(&mut self, text: &str, attribute: bool) -> fmt::Result {
        let mut previous = 0;
        for (at, ch) in text.char_indices() {
            let escape = match ch {
                '<' => "&lt;",
                '>' => "&gt;",
                '&' => "&amp;",
                '"' => "&quot;",
                '\n' if attribute => "&#10;",
                '\r' if attribute => "&#13;",
                '\t' if attribute => "&#9;",
                _ => continue,
            };
            self.write_str(&text[previous..at])?;
            self.write_str(escape)?;
            previous = at + ch.len_utf8();
        }
        self.write_str(&text[previous..])
    }

    fn hex(&mut self, bytes: &[u8], wrap: bool) -> fmt::Result {
        const DIGITS: &[u8] = b"0123456789ABCDEF";
        // Convert one line at a time, keeping the stack and working memory small.
        for (n, line) in bytes.chunks(40).enumerate() {
            if wrap && n != 0 {
                self.write_char('\n')?;
            }
            let mut encoded = [0; 80];
            for (&byte, pair) in line.iter().zip(encoded.as_chunks_mut::<2>().0) {
                pair[0] = DIGITS[usize::from(byte >> 4)];
                pair[1] = DIGITS[usize::from(byte & 15)];
            }
            self.write_str(std::str::from_utf8(&encoded[..line.len() * 2]).map_err(|_| fmt::Error)?)?;
        }
        Ok(())
    }
}

impl Write for LimitedText {
    fn write_str(&mut self, chunk: &str) -> fmt::Result {
        if chunk.len() > self.capacity - self.buffer.len() {
            return Err(fmt::Error);
        }
        self.buffer.push_str(chunk);
        Ok(())
    }
}

struct Encoder<'a> {
    doc: &'a Document,
    text: LimitedText,
    seen: HashSet<ObjRef>,
    visited: usize,
}

impl Encoder<'_> {
    fn begin(&mut self, tag: &str, key: Option<&[u8]>) -> fmt::Result {
        write!(self.text, "<{tag}")?;
        if let Some(key) = key {
            self.text.write_str(" KEY=\"")?;
            self.text.xml(&baya_pdf_forms::name_text(key), true)?;
            self.text.write_char('"')?;
        }
        Ok(())
    }

    fn statistic(&mut self, tag: &str, key: Option<&[u8]>, value: impl fmt::Display) -> fmt::Result {
        self.begin(tag, key)?;
        writeln!(self.text, " VAL=\"{value}\"/>")
    }

    fn put(&mut self, key: Option<&[u8]>, object: &Object, level: usize) -> fmt::Result {
        self.visited += 1;
        if level > MAX_LEVELS || self.visited > MAX_OBJECTS {
            return Err(fmt::Error);
        }
        match object {
            Object::Ref(id) if self.seen.insert(*id) => {
                let value = self.doc.get(*id);
                let result = self.put(key, &value, level + 1);
                self.seen.remove(id);
                result
            }
            Object::Null | Object::Ref(_) => {
                self.begin("NULL", key)?;
                self.text.write_str("/>\n")
            }
            Object::Bool(value) => self.statistic("BOOL", key, value),
            Object::Int(value) => self.statistic("INT", key, value),
            Object::Real(value) => self.statistic("FIXED", key, if value.is_finite() { *value } else { 0.0 }),
            Object::Name(bytes) => {
                self.begin("NAME", key)?;
                self.text.write_str(" VAL=\"")?;
                self.text.xml(&baya_pdf_forms::name_text(bytes), true)?;
                self.text.write_str("\"/>\n")
            }
            Object::String(string) => {
                self.begin("STRING", key)?;
                if let Ok(text) = std::str::from_utf8(&string.bytes)
                    && text.chars().all(|c| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'))
                {
                    self.text.write_str(" VAL=\"")?;
                    self.text.xml(text, true)?;
                } else {
                    self.text.write_str(" ENCODING=\"HEX\" VAL=\"")?;
                    self.text.hex(&string.bytes, false)?;
                }
                self.text.write_str("\"/>\n")
            }
            Object::Array(values) => {
                self.begin("ARRAY", key)?;
                self.text.write_str(">\n")?;
                for value in values {
                    self.put(None, value, level + 1)?;
                }
                self.text.write_str("</ARRAY>\n")
            }
            Object::Dict(dict) => {
                if dict.get(b"Type").is_some_and(|kind| matches!(self.doc.resolve(kind).as_name(), Some(b"Page" | b"Pages"))) {
                    return self.put(key, &Object::Null, level);
                }
                self.begin("DICT", key)?;
                self.text.write_str(">\n")?;
                for (key, value) in dict.iter() {
                    self.put(Some(key), value, level + 1)?;
                }
                self.text.write_str("</DICT>\n")
            }
            Object::Stream(stream) => {
                self.begin("STREAM", key)?;
                self.text.write_str(">\n")?;
                for (key, value) in stream.dict.iter() {
                    if key != b"Length" {
                        self.put(Some(key), value, level + 1)?;
                    }
                }
                if stream.raw.len() < 4096 && !stream.dict.contains(b"Filter") && stream.raw.iter().all(|&b| matches!(b, b'\n' | 33..=126)) {
                    self.text.write_str("<DATA MODE=\"FILTERED\" ENCODING=\"ASCII\">")?;
                    self.text.xml(std::str::from_utf8(&stream.raw).map_err(|_| fmt::Error)?, false)?;
                } else {
                    self.text.write_str("<DATA MODE=\"RAW\" ENCODING=\"HEX\">")?;
                    self.text.hex(&stream.raw, true)?;
                }
                self.text.write_str("</DATA>\n</STREAM>\n")
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Node {
    Leaf(Object),
    List(Vec<Node>),
    Entries(Vec<(Vec<u8>, Node)>),
    Stream(Vec<(Vec<u8>, Node)>, Vec<u8>),
}

pub(crate) fn decode(encoded: &str, available: &mut usize) -> Result<Node, String> {
    let limit = MAX_APPEARANCE_BYTES.min(*available);
    let max_encoded = limit.div_ceil(3) * 4;
    let oversize = || format!("the appearance is larger than {} MiB", limit >> 20);
    let mut encoded_bytes = Vec::new();
    let compact = if encoded.bytes().any(|b| b.is_ascii_whitespace()) {
        encoded_bytes.extend(encoded.bytes().filter(|b| !b.is_ascii_whitespace()).take(max_encoded + 1));
        &encoded_bytes
    } else {
        encoded.as_bytes()
    };
    if compact.len() > max_encoded {
        return Err(oversize());
    }
    let config = base64::engine::GeneralPurposeConfig::new().with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent);
    let decoder = base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, config);
    let bytes = decoder.decode(compact).map_err(|err| format!("the appearance is not base 64: {err}"))?;
    if bytes.len() > limit {
        return Err(oversize());
    }
    *available -= bytes.len();
    let text = std::str::from_utf8(&bytes).map_err(|_| "the appearance is not UTF-8 text")?.trim_start_matches('\u{feff}');
    check_form_xml_depth(text).map_err(|error| error.to_string())?;
    let root = parse_form_xml(text).map_err(|error| format!("the appearance is not XML: {error}"))?;
    if !root.local().eq_ignore_ascii_case("DICT") {
        return Err("the appearance is not a dictionary".into());
    }
    let result = parse_object(&root, 0, &mut MAX_OBJECTS.clone())?;
    if let Node::Entries(items) = &result
        && items.iter().rev().find(|(name, _)| name == b"N").is_some_and(|(_, value)| matches!(value, Node::Stream(..)))
    {
        Ok(result)
    } else {
        Err("the appearance has no normal appearance stream".into())
    }
}

fn attribute<'a>(node: &'a craft_xml::El, name: &str) -> Option<&'a str> {
    node.attrs.iter().find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value.as_str()))
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let mut digits = text.bytes().filter(|b| !b.is_ascii_whitespace());
    let mut result = Vec::new();
    while let Some(high) = digits.next() {
        let low = digits.next()?;
        let n = char::from(high).to_digit(16)? * 16 + char::from(low).to_digit(16)?;
        result.push(n as u8);
    }
    Some(result)
}

fn parse_object(node: &craft_xml::El, level: usize, remaining: &mut usize) -> Result<Node, String> {
    if level > MAX_LEVELS {
        return Err(format!("the appearance nests objects more than {MAX_LEVELS} deep"));
    }
    *remaining = remaining.checked_sub(1).ok_or_else(|| format!("the appearance holds more than {MAX_OBJECTS} values"))?;
    let tag = node.local().to_ascii_uppercase();
    match tag.as_str() {
        "ARRAY" => return node.elements().map(|child| parse_object(child, level + 1, remaining)).collect::<Result<_, _>>().map(Node::List),
        "DICT" | "STREAM" => {
            let mut content = Vec::new();
            let mut stream_data = None;
            for item in node.elements() {
                if item.local().eq_ignore_ascii_case("DATA") {
                    if stream_data.replace(item).is_some() {
                        return Err("multiple DATA elements in an appearance".into());
                    }
                } else {
                    let name = attribute(item, "KEY").ok_or("appearance dictionary entry lacks KEY")?;
                    content.push((baya_pdf_forms::name_bytes(name), parse_object(item, level + 1, remaining)?));
                }
            }
            if tag == "DICT" {
                return Ok(Node::Entries(content));
            }
            let data = stream_data.ok_or("a stream has no DATA")?;
            let text = el_text(data);
            let bytes = match attribute(data, "ENCODING") {
                None => text.into_bytes(),
                Some(mode) if mode.eq_ignore_ascii_case("ASCII") => text.into_bytes(),
                Some(mode) if mode.eq_ignore_ascii_case("HEX") => from_hex(&text).ok_or("stream data is not hexadecimal")?,
                Some(other) => return Err(format!("unknown stream encoding {other}")),
            };
            let filtered = attribute(data, "MODE").is_some_and(|m| m.eq_ignore_ascii_case("filtered"));
            content.retain(|(key, _)| {
                !matches!(key.as_slice(), b"Length")
                    && !(filtered && matches!(key.as_slice(), b"Filter" | b"DecodeParms" | b"FFilter" | b"FDecodeParms"))
            });
            return Ok(Node::Stream(content, bytes));
        }
        _ => {}
    }
    let value = || attribute(node, "VAL").ok_or_else(|| format!("{tag} has no VAL"));
    let leaf = match tag.as_str() {
        "NULL" => Object::Null,
        "NAME" => Object::Name(baya_pdf_forms::name_bytes(value()?)),
        "INT" => Object::Int(value()?.trim().parse().map_err(|_| "INT is not an integer")?),
        "FIXED" => Object::Real(value()?.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or("FIXED is not a number")?),
        "BOOL" => Object::Bool(value()?.trim().parse().map_err(|_| "BOOL is neither true nor false")?),
        "STRING" => {
            let raw = value()?;
            let bytes = if attribute(node, "ENCODING").is_some_and(|x| x.eq_ignore_ascii_case("hex")) {
                from_hex(raw).ok_or("STRING is not hexadecimal")?
            } else {
                raw.as_bytes().to_vec()
            };
            Object::String(PdfString::literal(bytes))
        }
        _ => return Err(format!("unknown appearance element {tag}")),
    };
    Ok(Node::Leaf(leaf))
}

pub(crate) fn materialize(doc: &mut Document, root: Node) -> Object {
    fn attach(doc: &mut Document, items: Vec<(Vec<u8>, Node)>) -> Dict {
        let mut dictionary = Dict::new();
        for (key, node) in items {
            match materialize(doc, node) {
                Object::Null => {
                    dictionary.remove(&key);
                }
                value => dictionary.set(key, value),
            }
        }
        dictionary
    }
    match root {
        Node::Entries(items) => Object::Dict(attach(doc, items)),
        Node::Stream(items, data) => {
            let stream = Stream::from_raw(attach(doc, items), data);
            Object::Ref(doc.add(stream))
        }
        Node::List(items) => Object::Array(items.into_iter().map(|node| materialize(doc, node)).collect()),
        Node::Leaf(value) => value,
    }
}
