//! Read the Apple property lists returned by CUPS ipptool.
//! https://openprinting.github.io/cups/doc/man-ipptool.html
//! https://developer.apple.com/library/archive/documentation/CoreFoundation/Conceptual/CFPropertyLists/Articles/XMLTags.html

use std::borrow::Cow;
use std::fmt;

use base64::{
    Engine as _,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use quick_xml::{Reader, escape::resolve_xml_entity, events::Event};

const MAX_INPUT: usize = 16 << 20;
const MAX_DEPTH: usize = 64;
const MAX_VALUES: usize = 100_000;
const MAX_EVENTS: usize = 800_008;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Array(Vec<Self>),
    /// Entries retain order and repeated keys for the caller's validation.
    Dict(Vec<(String, Self)>),
    Bool(bool),
    String(String),
    Integer(i128),
    Real(f64),
    Date(DateValue),
    Data(Vec<u8>),
    /// Used by the IPP caller for a collection member it does not interpret.
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DateValue {
    Text(String),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Self> {
        let Self::Dict(entries) = self else {
            return None;
        };
        let index = entries.iter().position(|(name, _)| name == key)?;
        Some(&entries[index].1)
    }

    pub fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        if let Self::String(text) = self {
            Some(text)
        } else {
            None
        }
    }

    pub fn as_int(&self) -> Option<i128> {
        if let Self::Integer(number) = self {
            Some(*number)
        } else {
            None
        }
    }
}

#[derive(Debug)]
pub struct FormatError(&'static str);

impl fmt::Display for FormatError {
    fn fmt(&self, context: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(context, "Invalid printer property list: {}", self.0)
    }
}

impl std::error::Error for FormatError {}

type Result<T> = std::result::Result<T, FormatError>;

pub fn parse_xml(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > MAX_INPUT {
        return Err(FormatError("input exceeds 16 MiB"));
    }
    let xml = xml_text(bytes)?;
    let mut reader = Reader::from_str(&xml);
    reader.config_mut().enable_all_checks(true);
    let mut parser = Plist {
        reader,
        values: 0,
        events: 0,
    };

    let mut doctype = false;
    let head = loop {
        match parser.element()? {
            Event::Decl(_) => {}
            Event::DocType(tag) if !doctype && !tag.contains('[') => doctype = true,
            event => break event,
        }
    };

    let value = match head {
        Event::Start(tag) if tag.name().as_ref() == "plist" => {
            let start = parser.element()?;
            let value = parser.read_value(start, 0)?;
            if !matches!(parser.element()?, Event::End(end) if end.name().as_ref() == "plist") {
                return Err(FormatError("expected the closing plist element"));
            }
            value
        }
        event => parser.read_value(event, 0)?,
    };
    if !matches!(parser.element()?, Event::Eof) {
        return Err(FormatError("unexpected content after the property list"));
    }
    Ok(value)
}

fn xml_text(bytes: &[u8]) -> Result<Cow<'_, str>> {
    let (order, payload) = match bytes {
        [0xff, 0xfe, payload @ ..] => (u16::from_le_bytes as fn(_) -> _, payload),
        [0xfe, 0xff, payload @ ..] => (u16::from_be_bytes as fn(_) -> _, payload),
        _ => {
            return str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
                .map(Cow::Borrowed)
                .map_err(|_| FormatError("invalid UTF-8"));
        }
    };
    let (units, extra) = payload.as_chunks::<2>();
    if !extra.is_empty() {
        return Err(FormatError("incomplete UTF-16 code unit"));
    }
    char::decode_utf16(units.iter().copied().map(order))
        .collect::<std::result::Result<String, _>>()
        .map(Cow::Owned)
        .map_err(|_| FormatError("invalid UTF-16"))
}

struct Plist<'a> {
    reader: Reader<&'a [u8]>,
    values: usize,
    events: usize,
}

fn space(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

impl<'a> Plist<'a> {
    fn next(&mut self) -> Result<Event<'a>> {
        self.events += 1;
        if self.events > MAX_EVENTS {
            return Err(FormatError("too many XML events"));
        }
        self.reader
            .read_event()
            .map_err(|_| FormatError("malformed XML"))
    }

    fn element(&mut self) -> Result<Event<'a>> {
        loop {
            match self.next()? {
                Event::Text(text) if space(&text) => {}
                Event::CData(text) if space(&text) => {}
                Event::Comment(_) | Event::PI(_) => {}
                event => return Ok(event),
            }
        }
    }

    fn text_body(&mut self) -> Result<String> {
        let mut body = String::new();
        loop {
            match self.next()? {
                Event::End(_) => return Ok(body),
                Event::Text(text) => body.push_str(&text.xml10_content()),
                Event::CData(text) => body.push_str(&text.xml10_content()),
                Event::Comment(_) | Event::PI(_) => {}
                Event::GeneralRef(reference) => {
                    if let Some(ch) = reference
                        .resolve_char_ref()
                        .map_err(|_| FormatError("invalid character reference"))?
                    {
                        body.push(ch);
                    } else {
                        let name = reference.as_ref();
                        if let Some(text) = resolve_xml_entity(name) {
                            body.push_str(text);
                        } else {
                            // Preserve undeclared entities as literal device output. No DTD
                            // is fetched or interpreted, so expansion is bounded by input.
                            body.push('&');
                            body.push_str(name);
                            body.push(';');
                        }
                    }
                }
                _ => return Err(FormatError("unexpected content in a plist scalar")),
            }
        }
    }

    fn read_value(&mut self, start: Event<'a>, depth: usize) -> Result<Value> {
        self.values += 1;
        if depth > MAX_DEPTH || self.values > MAX_VALUES {
            return Err(FormatError("too many nested values"));
        }
        let (tag, empty) = match start {
            Event::Start(tag) => (tag, false),
            Event::Empty(tag) => (tag, true),
            _ => return Err(FormatError("expected a property list value")),
        };
        match tag.name().as_ref() {
            "dict" => self.dictionary(depth, empty),
            "array" => {
                let mut items = Vec::new();
                if !empty {
                    loop {
                        let event = self.element()?;
                        if matches!(event, Event::End(_)) {
                            break;
                        }
                        items.push(self.read_value(event, depth + 1)?);
                    }
                }
                Ok(Value::Array(items))
            }
            kind => {
                let body = if empty {
                    String::new()
                } else {
                    self.text_body()?
                };
                match kind {
                    "string" => Ok(Value::String(body)),
                    "true" | "false" if body.is_empty() => Ok(Value::Bool(kind == "true")),
                    "integer" => integer(body.trim())
                        .map(Value::Integer)
                        .ok_or(FormatError("invalid integer")),
                    "real" => body
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                        .map(Value::Real)
                        .ok_or(FormatError("invalid real number")),
                    "date" if !empty => Ok(Value::Date(DateValue::Text(body.trim().to_owned()))),
                    "data" => decoded_data(body),
                    _ => Err(FormatError("unsupported or malformed property list value")),
                }
            }
        }
    }

    fn dictionary(&mut self, depth: usize, empty: bool) -> Result<Value> {
        let mut entries = Vec::new();
        if !empty {
            loop {
                let name = match self.element()? {
                    Event::End(_) => break,
                    Event::Start(key) if key.name().as_ref() == "key" => self.text_body()?,
                    Event::Empty(key) if key.name().as_ref() == "key" => String::new(),
                    _ => return Err(FormatError("expected a dictionary key")),
                };
                let next = self.element()?;
                entries.push((name, self.read_value(next, depth + 1)?));
            }
        }
        Ok(Value::Dict(entries))
    }
}

fn integer(text: &str) -> Option<i128> {
    if let Some(digits) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        if digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return i128::from_str_radix(digits, 16).ok();
        }
        return None;
    }
    text.parse().ok()
}

fn decoded_data(mut text: String) -> Result<Value> {
    const PADDED: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    const UNPADDED: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::RequireNone)
            .with_decode_allow_trailing_bits(true),
    );
    text.retain(|ch| !ch.is_ascii_whitespace());
    let codec = if text.ends_with('=') {
        &PADDED
    } else {
        &UNPADDED
    };
    codec
        .decode(text)
        .map(Value::Data)
        .map_err(|_| FormatError("invalid property list data"))
}

#[cfg(test)]
mod tests;
