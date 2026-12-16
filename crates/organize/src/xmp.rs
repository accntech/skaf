//! Keeping the catalog's XMP metadata (`/Root /Metadata`, ISO 32000-2 §14.3.2) in step with the
//! document information when Document Properties ▸ Description changes it.
//!
//! Files that carry XMP state the title and author twice, and viewers that read XMP first show
//! the packet's value, so changing only `/Info` leaves the file disagreeing with itself. Each
//! information key maps to the XMP property PDF/A pairs it with (ISO 19005-1 §6.7.3, the same
//! mapping `baya-pdf-preflight` writes): Title → `dc:title`, Author → `dc:creator`, Subject →
//! `dc:description`, Keywords → `pdf:Keywords`, Creator → `xmp:CreatorTool`, Producer →
//! `pdf:Producer`. A custom property (Document Properties ▸ Custom) is kept as `pdfx:<name>`, plain
//! text in the `http://ns.adobe.com/pdfx/1.3/` schema where Acrobat keeps them, so tools that read
//! XMP see it too; one whose name can't be an XML element name stays in `/Info` only, and a
//! PDF/A packet gets no new one (see [`sync_info`]).
//!
//! The packet is edited as text, touching only the property that changed: everything else in it
//! (other schemas, padding, unknown properties) stays byte for byte. A file without XMP gets
//! none, and a packet this can't edit safely (not UTF-8, no `rdf:RDF`, too large to decode) is
//! left as it was.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use craft_pdf::cos::{Document, ObjRef, Object, Stream};

use crate::OrganizeError;
use crate::pdfx::esc;

/// Decoding limit for an XMP packet (they are a few kB; padding rarely takes them past 100 kB).
const MAX_XMP: usize = 16 << 20;

const DC: &str = "http://purl.org/dc/elements/1.1/";
const PDF: &str = "http://ns.adobe.com/pdf/1.3/";
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
/// Adobe's PDF extension schema: custom document properties, each under its own name.
const PDFX: &str = "http://ns.adobe.com/pdfx/1.3/";

/// How an XMP property holds its value.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// A language alternative: `rdf:Alt` with an `x-default` item.
    LangAlt,
    /// An ordered array: `rdf:Seq` (the authors).
    Seq,
    /// Plain text.
    Text,
}

const MIRRORS: [(&str, &str, &str, Shape); 6] = [
    ("Title", "dc:title", DC, Shape::LangAlt),
    ("Author", "dc:creator", DC, Shape::Seq),
    ("Subject", "dc:description", DC, Shape::LangAlt),
    ("Keywords", "pdf:Keywords", PDF, Shape::Text),
    ("Creator", "xmp:CreatorTool", XMP, Shape::Text),
    ("Producer", "pdf:Producer", PDF, Shape::Text),
];

fn property(key: &str) -> Option<(&'static str, &'static str, Shape)> {
    MIRRORS.iter().find_map(|&(info, name, namespace, shape)| (info == key).then_some((name, namespace, shape)))
}

/// After the information entry `key` became `value` (empty: removed), make the catalog's XMP
/// packet say the same: the standard keys' properties, and `pdfx:<key>` for a custom property.
/// Does nothing for standard keys XMP doesn't mirror (the dates, Trapped), custom names that
/// aren't XML names, files without XMP, and packets that can't be edited safely.
///
/// A custom property is left alone where `pdfx:` would not mean Adobe's schema (a packet binding
/// the prefix to another namespace keeps its own property), and in a packet that declares PDF/A
/// one is changed or removed where it stands but never added: PDF/A-1 to -3 allow a schema only
/// when the packet describes it in an extension schema (ISO 19005-2 §6.6.2.3), so a new `pdfx:`
/// property would end the file's conformance. `/Info` keeps it either way.
pub(crate) fn sync_info(doc: &mut Document, key: &str, value: &str) -> Result<(), OrganizeError> {
    let mirrored = property(key);
    let candidate;
    let (name, namespace, shape) = if let Some(property) = mirrored {
        property
    } else {
        if crate::STANDARD_INFO_KEYS.contains(&key) || !is_xml_name(key) {
            return Ok(());
        }
        candidate = format!("pdfx:{key}");
        (candidate.as_str(), PDFX, Shape::Text)
    };
    let edit = |xmp: &str| {
        if mirrored.is_none() && (binds_prefix_elsewhere(xmp, "pdfx", PDFX) || (!has_property(xmp, name) && has_property(xmp, "pdfaid:part"))) {
            return None;
        }
        set_property(xmp, name, namespace, shape, value)
    };
    edit_packet(doc, edit)?;
    Ok(())
}

/// Whether `xmp` has the property `name`, as an element or an attribute, whatever its value.
fn has_property(xmp: &str, name: &str) -> bool {
    element_span(xmp, name).is_some() || attribute_span(xmp, name).is_some()
}

/// Whether `xmp` declares `prefix` for a namespace other than `ns` anywhere (`xmlns:pdfx="…"` on
/// any element), so a property written with that prefix may belong to another schema. A
/// declaration whose value never ends counts as another namespace.
fn binds_prefix_elsewhere(xmp: &str, prefix: &str, ns: &str) -> bool {
    let attribute = format!("xmlns:{prefix}");
    if tags(xmp)
        .filter(|tag| !tag.closing)
        .flat_map(|tag| tag.attributes(xmp))
        .any(|(key, _, start, end, _)| key == attribute && xmp.get(start..end).is_none_or(|value| value != ns))
    {
        return true;
    }
    // An unfinished quote has no complete start tag. Retain the conservative check for it.
    xmp.match_indices(&attribute).any(|(at, name)| {
        let Some(after) = xmp.get(at + name.len()..).and_then(|tail| tail.trim_start().strip_prefix('=')).map(str::trim_start) else {
            return false;
        };
        let Some(quote) = after.chars().next().filter(|quote| matches!(quote, '"' | '\'')) else { return false };
        !after[1..].contains(quote)
    })
}

/// Whether `name` can follow `pdfx:` in an element name: an XML name without a colon (XML 1.0
/// §2.3 `NameStartChar` then `NameChar`s; Namespaces in XML `NCName`). Custom property names may
/// hold characters XML names can't (`1st`, `Q&A`, `a:b`); those are not mirrored rather than
/// written under an escaped name of our own.
fn is_xml_name(name: &str) -> bool {
    // XML 1.0 NameStartChar ranges other than ASCII letters and underscore. The qualified
    // name's suffix uses NCName rules, so a colon is omitted.
    const STARTS: [(u32, u32); 12] = [
        (0xc0, 0xd6),
        (0xd8, 0xf6),
        (0xf8, 0x2ff),
        (0x370, 0x37d),
        (0x37f, 0x1fff),
        (0x200c, 0x200d),
        (0x2070, 0x218f),
        (0x2c00, 0x2fef),
        (0x3001, 0xd7ff),
        (0xf900, 0xfdcf),
        (0xfdf0, 0xfffd),
        (0x10000, 0xeffff),
    ];
    let start = |character: char| {
        character.is_ascii_alphabetic() || character == '_' || STARTS.iter().any(|&(lower, upper)| (lower..=upper).contains(&u32::from(character)))
    };
    let mut name = name.chars();
    name.next().is_some_and(start)
        && name.all(|character| {
            start(character) || matches!(character, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
        })
}

/// Remove a declaration and its Adobe mirrors with one metadata stream update.
pub(crate) fn remove_identification(
    doc: &mut Document,
    declarations: &[&str],
    mirrored: &[&str],
    declared_in_info: bool,
) -> Result<bool, OrganizeError> {
    let mirrors: Vec<_> = mirrored.iter().map(|name| format!("pdfx:{name}")).collect();
    edit_packet(doc, |xmp| {
        let mut edits = remove_all(xmp, declarations);
        if (!mirrors.is_empty() && (declared_in_info || edits.is_some())) && !binds_prefix_elsewhere(xmp, "pdfx", PDFX) {
            let packet = edits.as_deref().unwrap_or(xmp);
            if let Some(updated) = remove_all(packet, &mirrors) {
                edits = Some(updated);
            }
        }
        edits
    })
}

/// `xmp` without any occurrence of the properties `names`; `None` when none was there.
fn remove_all(xmp: &str, names: &[impl AsRef<str>]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let matches = |name: &str| names.iter().any(|candidate| candidate.as_ref() == name);
    let mut ranges = Vec::new();
    let mut open = Vec::new();
    for tag in tags(xmp) {
        if matches(tag.name) {
            if tag.closing {
                if open.last().is_some_and(|(name, _)| *name == tag.name)
                    && let Some((_, start)) = open.pop()
                {
                    ranges.push((start, tag.end));
                }
            } else if tag.empty {
                ranges.push((tag.start, tag.end));
            } else {
                open.push((tag.name, tag.start));
            }
        }
        if !tag.closing {
            ranges.extend(tag.attributes(xmp).filter_map(|(name, start, _, end, _)| matches(name).then_some((start, end + 1))));
        }
    }
    if ranges.is_empty() {
        return None;
    }
    ranges.sort_unstable();
    let mut out = String::with_capacity(xmp.len());
    let mut from = 0;
    for (start, end) in ranges {
        if start >= from {
            out.push_str(&xmp[from..start]);
        }
        from = from.max(end);
    }
    out.push_str(&xmp[from..]);
    Some(out)
}

/// Rewrite the catalog's XMP packet with `edit` (`None`: unchanged); whether it changed. Files
/// without XMP and packets that can't be edited safely are left alone.
fn edit_packet(doc: &mut Document, edit: impl FnOnce(&str) -> Option<String>) -> Result<bool, OrganizeError> {
    let Some((r, obj)) = catalog_metadata(doc) else { return Ok(false) };
    let Object::Stream(stream) = &*obj else { return Ok(false) };
    let Some(xmp) = decoded_packet(&obj) else { return Ok(false) };
    let Some(updated) = edit(&xmp) else { return Ok(false) };
    // Written unfiltered, as PDF/A asks of metadata streams, so other tools can read it.
    let mut dict = stream.dict.clone();
    for k in [&b"Filter"[..], b"DecodeParms", b"DL", b"Length"] {
        dict.remove(k);
    }
    doc.set(r, Object::Stream(Stream::from_raw(dict, updated.into_bytes())));
    Ok(true)
}

/// The value the catalog's XMP packet gives the document information key `key`, for files that
/// state their title, author and so on only there (`/Info` is deprecated in PDF 2.0, and some
/// writers leave it out). A language alternative gives its `x-default` item (else the first),
/// several authors are joined with "; ". `None` for keys XMP doesn't mirror, files without XMP,
/// packets that can't be read safely, and empty values.
pub(crate) fn info_value(doc: &Document, key: &str) -> Option<String> {
    let (name, _, shape) = property(key)?;
    let (_, packet) = catalog_metadata(doc)?;
    get_property(decoded_packet(&packet)?.as_ref(), name, shape)
}

pub(crate) fn catalog_metadata(doc: &Document) -> Option<(ObjRef, Arc<Object>)> {
    let root = doc.get(doc.root()?);
    let reference = root.as_dict()?.reference(b"Metadata")?;
    let object = doc.get(reference);
    matches!(object.as_ref(), Object::Stream(_)).then_some((reference, object))
}

/// A decoded packet (`None`: unreadable) and the stream object it came from.
type Held = (Weak<Object>, Option<Arc<str>>);

thread_local! {
    /// The packet [`decoded_packet`] last decoded (`None`: unreadable), with the stream object it
    /// came from. The tab title can come from XMP and is read every frame; a packet decodes to
    /// up to [`MAX_XMP`] bytes.
    static PACKET: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// The text of the XMP stream `obj`, `None` when it isn't a stream or isn't UTF-8 within
/// [`MAX_XMP`]. Decoded once while the document keeps handing out the same object: an edit or
/// another document gives another one. The [`Weak`] keeps its address from being reused.
fn decoded_packet(obj: &Arc<Object>) -> Option<Arc<str>> {
    let cached = PACKET.try_with(|slot| {
        let held = slot.borrow();
        let (source, packet) = held.as_ref()?;
        (source.as_ptr() == Arc::as_ptr(obj)).then(|| packet.clone())
    });
    if let Ok(Some(packet)) = cached {
        return packet;
    }
    let Object::Stream(stream) = obj.as_ref() else { return None };
    #[cfg(test)]
    XMP_DECODES.with(|count| count.set(count.get() + 1));
    let packet = stream.decoded_within(MAX_XMP).ok().and_then(|bytes| String::from_utf8(bytes).ok()).map(Arc::from);
    let _ = PACKET.try_with(|slot| slot.replace(Some((Arc::downgrade(obj), packet.clone()))));
    packet
}

#[cfg(test)]
thread_local! {
    /// Packets [`decoded_packet`] decoded on this thread.
    pub(crate) static XMP_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The text of the property `name` in `xmp`, element or attribute form (see [`info_value`]).
fn get_property(xmp: &str, name: &str, shape: Shape) -> Option<String> {
    let value = if let Some((start, close, _)) = element(xmp, name) {
        if start.empty {
            return None;
        }
        let body = xmp.get(start.end..close)?;
        let mut items = list_items(body).peekable();
        if items.peek().is_none() {
            text_value(body)?
        } else if shape == Shape::LangAlt {
            let first = items.next()?;
            let selected = if first.0 { first } else { items.find(|item| item.0).unwrap_or(first) };
            text_value(selected.1)?
        } else {
            let mut joined = String::new();
            for (_, value) in items {
                if let Some(text) = text_value(value).filter(|text| !text.is_empty()) {
                    if !joined.is_empty() {
                        joined.push_str("; ");
                    }
                    joined.push_str(&text);
                }
            }
            joined
        }
    } else {
        let (_, value_start, value_end, _) = attribute_span(xmp, name)?;
        unescape(xmp.get(value_start..value_end)?.trim())
    };
    (!value.trim().is_empty()).then_some(value)
}

/// Character data `text` as a value, unescaped; `None` when it still holds markup (a `<`, which
/// a value escapes as `&lt;`), so a structure the reader doesn't take apart never shows as text.
fn text_value(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.contains('<')).then(|| unescape(text))
}

/// Whether each RDF item is the default language, and its original character data.
fn list_items(inner: &str) -> impl Iterator<Item = (bool, &str)> {
    let mut tags = tags(inner).filter(|tag| tag.name == "rdf:li");
    std::iter::from_fn(move || {
        let open = tags.find(|tag| !tag.closing)?;
        let default = open.attributes(inner).any(|(name, _, start, end, _)| name == "xml:lang" && inner.get(start..end) == Some("x-default"));
        if open.empty {
            return Some((default, ""));
        }
        let close = tags.find(|tag| tag.closing)?;
        Some((default, inner.get(open.end..close.start)?))
    })
}

fn entity_value(entity: &str) -> Option<char> {
    let number = match entity {
        "amp" => return Some('&'),
        "lt" => return Some('<'),
        "gt" => return Some('>'),
        "quot" => return Some('"'),
        "apos" => return Some('\''),
        numeric => numeric.strip_prefix('#')?,
    };
    let (digits, radix) = if let Some(hex) = number.strip_prefix(['x', 'X']) { (hex, 16) } else { (number, 10) };
    if digits.is_empty() {
        return None;
    }
    let mut value = 0u32;
    for digit in digits.chars() {
        value = value.checked_mul(radix)?.checked_add(digit.to_digit(radix)?)?;
    }
    char::from_u32(value)
}

/// XML references have a fixed lookahead. A long sequence of ampersands without
/// terminators is processed once instead of re-searching its tail for every ampersand.
fn unescape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        result.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        let limit = after.len().min(12);
        let entity = after.as_bytes()[..limit].iter().position(|byte| *byte == b';').and_then(|end| Some((entity_value(after.get(..end)?)?, end)));
        if let Some((value, end)) = entity {
            result.push(value);
            rest = &after[end + 1..];
        } else {
            result.push('&');
            rest = after;
        }
    }
    result.push_str(rest);
    result
}

/// `xmp` with the property `name` (namespace `ns`) set to `value`, or removed when `value` is
/// empty; `None` when nothing changes or the packet has no `rdf:RDF` to add the property to.
fn set_property(xmp: &str, name: &str, ns: &str, shape: Shape, value: &str) -> Option<String> {
    let escaped = (!value.is_empty()).then(|| esc(value));
    let render = |value: &str| {
        let (prefix, suffix) = match shape {
            Shape::LangAlt => ("<rdf:Alt><rdf:li xml:lang=\"x-default\">", "</rdf:li></rdf:Alt>"),
            Shape::Seq => ("<rdf:Seq><rdf:li>", "</rdf:li></rdf:Seq>"),
            Shape::Text => ("", ""),
        };
        format!("<{name}>{prefix}{value}{suffix}</{name}>")
    };
    if let Some((start, end)) = element_span(xmp, name) {
        let replacement = escaped.as_deref().map_or_else(String::new, render);
        return apply_edits(xmp, [(start, end, replacement.as_str())]);
    }
    let attribute = attribute_span(xmp, name);
    if let Some((start, value_start, value_end, quote)) = attribute {
        if let Some(text) = escaped.as_deref() {
            if shape == Shape::Text {
                let value = if quote == '\'' { std::borrow::Cow::Owned(text.replace('\'', "&apos;")) } else { std::borrow::Cow::Borrowed(text) };
                return apply_edits(xmp, [(value_start, value_end, value.as_ref())]);
            }
        } else {
            return apply_edits(xmp, [(start, value_end + 1, "")]);
        }
    }

    let value = render(escaped.as_deref()?);
    let prefix = name.split(':').next()?;
    let closing = tags(xmp).filter(|tag| tag.closing && tag.name == "rdf:RDF").last()?.start;
    let about = attribute_span(xmp, "rdf:about").and_then(|(_, start, end, _)| xmp.get(start..end)).unwrap_or_default().replace('"', "&quot;");
    let description = format!("<rdf:Description rdf:about=\"{about}\" xmlns:{prefix}=\"{ns}\">{value}</rdf:Description>\n");
    if let Some((start, _, end, _)) = attribute {
        apply_edits(xmp, [(start, end + 1, ""), (closing, closing, &description)])
    } else {
        apply_edits(xmp, [(closing, closing, &description)])
    }
}

fn apply_edits<const N: usize>(xmp: &str, mut edits: [(usize, usize, &str); N]) -> Option<String> {
    edits.sort_unstable_by_key(|&(start, _, _)| start);
    let mut result = String::with_capacity(xmp.len());
    let mut cursor = 0;
    for (start, end, value) in edits {
        result.push_str(xmp.get(cursor..start)?);
        result.push_str(value);
        cursor = end;
    }
    result.push_str(xmp.get(cursor..)?);
    Some(result)
}

/// A simple schema property stored as an attribute or element. Print identification has
/// historically preferred the attribute when a producer supplied both.
pub(crate) fn print_property(xmp: &str, name: &str) -> Option<String> {
    if let Some((_, start, end, _)) = attribute_span(xmp, name) {
        return Some(unescape(xmp.get(start..end)?)).filter(|value| !value.is_empty());
    }
    let (start, end, _) = element(xmp, name)?;
    if start.empty {
        return None;
    }
    Some(unescape(xmp.get(start.end..end)?.trim())).filter(|value| !value.is_empty())
}

/// Lexical XML tags and their byte spans. Comments, CDATA and processing instructions carry
/// no properties, and a quoted attribute can contain a literal angle bracket.
#[derive(Clone, Copy)]
struct Tag<'a> {
    name: &'a str,
    attrs: &'a str,
    start: usize,
    end: usize,
    closing: bool,
    empty: bool,
}

fn tags(xmp: &str) -> impl Iterator<Item = Tag<'_>> {
    let mut rest = xmp;
    std::iter::from_fn(move || {
        loop {
            let lead = rest.find('<')?;
            rest = &rest[lead..];
            let start = xmp.len() - rest.len();
            if let Some((prefix, delimiter)) =
                [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")].into_iter().find(|(prefix, _)| rest.starts_with(prefix))
            {
                let skip = rest[prefix.len()..].find(delimiter)? + prefix.len() + delimiter.len();
                rest = &rest[skip..];
                continue;
            }
            let mut quote = None;
            let tail = rest.as_bytes().iter().enumerate().skip(1).find_map(|(i, &byte)| {
                #[cfg(test)]
                crate::work(1);
                match quote {
                    Some(q) if q == byte => quote = None,
                    None if byte == b'\'' || byte == b'"' => quote = Some(byte),
                    None if byte == b'>' => return Some(i),
                    _ => {}
                }
                None
            })?;
            let mut header = &rest[1..tail];
            rest = &rest[tail + 1..];
            if header.starts_with('!') {
                continue;
            }
            let closing = header.starts_with('/');
            if closing {
                header = &header[1..];
            }
            let empty = header.ends_with('/');
            if empty {
                header = &header[..header.len() - 1];
            }
            let name_end = header.find(char::is_whitespace).unwrap_or(header.len());
            let (name, attrs) = header.split_at(name_end);
            if !name.is_empty() {
                return Some(Tag { name, attrs, start, end: start + tail + 1, closing, empty });
            }
        }
    })
}

fn attributes<'a>(xmp: &'a str, mut attrs: &'a str, mut offset: usize) -> impl Iterator<Item = (&'a str, usize, usize, usize, char)> {
    std::iter::from_fn(move || {
        let start = offset;
        let trimmed = attrs.trim_start();
        let end_name = trimmed.find(|c: char| c.is_whitespace() || c == '=')?;
        let (key, rhs) = trimmed.split_at(end_name);
        let rhs = rhs.trim_start().strip_prefix('=')?.trim_start();
        let quote = rhs.chars().next().filter(|q| matches!(q, '\'' | '"'))?;
        let value = &rhs[1..];
        let length = value.find(quote)?;
        let value_start = offset + attrs.len() - value.len();
        let value_end = value_start + length;
        offset = value_end + 1;
        attrs = xmp.get(offset..offset + value.len() - length - 1)?;
        Some((key, start, value_start, value_end, quote))
    })
}

impl<'a> Tag<'a> {
    fn attributes(self, xmp: &'a str) -> impl Iterator<Item = (&'a str, usize, usize, usize, char)> {
        attributes(xmp, self.attrs, self.start + 1 + usize::from(self.closing) + self.name.len())
    }
}

/// A property's start tag, and the offset of its closing tag when it has one.
fn element<'a>(xmp: &'a str, name: &str) -> Option<(Tag<'a>, usize, usize)> {
    let mut scan = tags(xmp);
    let start = scan.find(|tag| !tag.closing && tag.name == name)?;
    if start.empty {
        let end = start.end;
        return Some((start, end, end));
    }
    let mut depth = 1usize;
    for tag in scan.filter(|tag| tag.name == name && !tag.empty) {
        if tag.closing {
            depth -= 1;
            if depth == 0 {
                return Some((start, tag.start, tag.end));
            }
        } else {
            depth += 1;
        }
    }
    None
}

/// Where the element `name` is in the packet, from its opening angle bracket to its end.
fn element_span(xmp: &str, name: &str) -> Option<(usize, usize)> {
    let (start, _, end) = element(xmp, name)?;
    Some((start.start, end))
}

/// The leading whitespace, start and end of the value, and quote of the first matching attribute.
fn attribute_span(xmp: &str, name: &str) -> Option<(usize, usize, usize, char)> {
    tags(xmp)
        .filter(|tag| !tag.closing)
        .flat_map(|tag| tag.attributes(xmp))
        .find_map(|(key, start, value_start, value_end, quote)| (key == name).then_some((start, value_start, value_end, quote)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of a LibreOffice export: one description per schema, element forms.
    const PACKET: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
  <rdf:Description rdf:about=\"\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">\n   <pdf:Producer>Writer 1.0</pdf:Producer>\n  </rdf:Description>\n\
  <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
   <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Untitled 1</rdf:li></rdf:Alt></dc:title>\n\
   <dc:creator><rdf:Seq><rdf:li>Old Author</rdf:li></rdf:Seq></dc:creator>\n\
   <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">Old subject</rdf:li></rdf:Alt></dc:description>\n\
  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>";

    #[test]
    fn unescape_rejects_signs_in_numeric_references() {
        assert_eq!(unescape("a&#x+41;b&#+66;"), "a&#x+41;b&#+66;");
        assert_eq!(unescape("&#x;&#;"), "&#x;&#;");
        assert_eq!(unescape("&#x41;&#65;"), "AA");
    }

    #[test]
    fn values_are_read_back_unescaped() {
        assert_eq!(unescape("a &amp; b &lt;c&gt; &#65;&#x42; &bogus; &#xD800; & end"), "a & b <c> AB &bogus; &#xD800; & end");
        assert_eq!(get_property(PACKET, "dc:title", Shape::LangAlt).as_deref(), Some("Untitled 1"));
        assert_eq!(get_property(PACKET, "dc:creator", Shape::Seq).as_deref(), Some("Old Author"));
        assert_eq!(get_property(PACKET, "pdf:Producer", Shape::Text).as_deref(), Some("Writer 1.0"));
        assert_eq!(get_property(PACKET, "pdf:Keywords", Shape::Text), None);
        // No x-default: the first language; empty and self-closed items are skipped.
        let alt = "<dc:title><rdf:Alt><rdf:li xml:lang='fr'>Rapport</rdf:li><rdf:li xml:lang='en'>Report</rdf:li></rdf:Alt></dc:title>";
        assert_eq!(get_property(alt, "dc:title", Shape::LangAlt).as_deref(), Some("Rapport"));
        let seq = "<dc:creator><rdf:Seq><rdf:li/><rdf:li> </rdf:li><rdf:li>Ada</rdf:li></rdf:Seq></dc:creator>";
        assert_eq!(get_property(seq, "dc:creator", Shape::Seq).as_deref(), Some("Ada"));
        // Unfinished markup reads as nothing rather than as a wrong value.
        assert_eq!(get_property("<dc:title><rdf:Alt><rdf:li>Cut", "dc:title", Shape::LangAlt), None);
        // An empty alternative or list, or an item holding markup, has no value: never the markup.
        assert_eq!(get_property("<dc:title><rdf:Alt/></dc:title>", "dc:title", Shape::LangAlt), None);
        assert_eq!(get_property("<dc:title><rdf:Alt></rdf:Alt></dc:title>", "dc:title", Shape::LangAlt), None);
        assert_eq!(get_property("<dc:creator><rdf:Seq/></dc:creator>", "dc:creator", Shape::Seq), None);
        let nested = "<dc:creator><rdf:Seq><rdf:li><rdf:Description/></rdf:li><rdf:li>Ada</rdf:li></rdf:Seq></dc:creator>";
        assert_eq!(get_property(nested, "dc:creator", Shape::Seq).as_deref(), Some("Ada"));
    }

    #[test]
    fn element_values_are_replaced_in_place() {
        let out = set_property(PACKET, "dc:title", DC, Shape::LangAlt, "Guide & <draft>").unwrap();
        assert!(out.contains("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Guide &amp; &lt;draft&gt;</rdf:li></rdf:Alt></dc:title>\n"), "{out}");
        assert!(!out.contains("Untitled 1"));
        // Everything else is untouched.
        assert_eq!(out.replace("Guide &amp; &lt;draft&gt;", "Untitled 1"), PACKET);
        let out = set_property(PACKET, "dc:creator", DC, Shape::Seq, "Demo Consulting").unwrap();
        assert!(out.contains("<dc:creator><rdf:Seq><rdf:li>Demo Consulting</rdf:li></rdf:Seq></dc:creator>"), "{out}");
    }

    #[test]
    fn an_empty_value_removes_the_property() {
        let out = set_property(PACKET, "dc:description", DC, Shape::LangAlt, "").unwrap();
        assert!(!out.contains("dc:description"), "{out}");
        assert!(out.contains("Untitled 1") && out.contains("Old Author"));
        // Nothing to remove: no change.
        assert_eq!(set_property(PACKET, "pdf:Keywords", PDF, Shape::Text, ""), None);
    }

    #[test]
    fn a_missing_property_gets_a_description_of_its_own() {
        let out = set_property(PACKET, "pdf:Keywords", PDF, Shape::Text, "alpha, beta").unwrap();
        let added =
            "<rdf:Description rdf:about=\"\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"><pdf:Keywords>alpha, beta</pdf:Keywords></rdf:Description>\n";
        assert!(out.find(added).is_some_and(|at| at > out.find("<dc:creator>").unwrap() && at < out.find("</rdf:RDF>").unwrap()), "{out}");
        assert_eq!(out.replacen(added, "", 1), PACKET);
        // A packet with no rdf:RDF to add to is left alone.
        assert_eq!(set_property("<x:xmpmeta/>", "pdf:Keywords", PDF, Shape::Text, "alpha"), None);
    }

    #[test]
    fn attribute_values_are_rewritten_where_they_stand() {
        let packet = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"r\"><rdf:Description rdf:about='uuid:1' \
                      xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmp:CreatorTool='Old \"tool\"' dc:title=\"Odd\"/></rdf:RDF></x:xmpmeta>";
        let out = set_property(packet, "xmp:CreatorTool", XMP, Shape::Text, "Writer's tool").unwrap();
        assert!(out.contains("xmp:CreatorTool='Writer&apos;s tool'"), "{out}");
        // A title can't be an attribute: it moves to an element, in a description for the same resource.
        let out = set_property(packet, "dc:title", DC, Shape::LangAlt, "Guide").unwrap();
        assert!(!out.contains("dc:title=\"Odd\""), "{out}");
        assert!(out.contains("<rdf:Description rdf:about=\"uuid:1\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title><rdf:Alt>"), "{out}");
        let out = set_property(packet, "xmp:CreatorTool", XMP, Shape::Text, "").unwrap();
        assert!(out.contains("xmlns:dc=\"http://purl.org/dc/elements/1.1/\" dc:title=\"Odd\"/>"), "{out}");
    }

    #[test]
    fn lookalike_names_and_text_are_not_matched() {
        let packet = "<rdf:RDF xmlns:rdf=\"r\"><rdf:Description rdf:about=\"\"><dc:titles>keep</dc:titles>\
                      <dc:subject>say dc:title=\"no\"</dc:subject><dc:title/></rdf:Description></rdf:RDF>";
        let out = set_property(packet, "dc:title", DC, Shape::LangAlt, "New").unwrap();
        assert!(out.contains("<dc:titles>keep</dc:titles>") && out.contains("say dc:title=\"no\""), "{out}");
        assert!(out.contains("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">New</rdf:li></rdf:Alt></dc:title></rdf:Description>"), "{out}");
    }

    #[test]
    fn only_names_an_element_can_have_are_mirrored() {
        for name in ["Project", "_draft", "Größe", "a.b-c_1", "日本語", "x·y", "Ω"] {
            assert!(is_xml_name(name), "{name}");
        }
        for name in ["", "1st", "-x", ".x", "·x", "a:b", "Q&A", "it's", "a\"b", "×x", "a b", "a=b", "x\u{FFFE}"] {
            assert!(!is_xml_name(name), "{name}");
        }
    }

    #[test]
    fn a_prefix_bound_to_another_namespace_is_found() {
        for (xmp, other) in [
            ("<d xmlns:pdfx=\"http://ns.adobe.com/pdfx/1.3/\"/>", false),
            ("<d xmlns:pdfx = 'http://ns.adobe.com/pdfx/1.3/'/><e xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\"/>", false),
            ("<d xmlns:pdfx=\"http://ns.adobe.com/pdfx/1.3/\"/><e xmlns:pdfx=\"http://www.npes.org/pdfx/ns/id/\"/>", true),
            ("<d xmlns:pdfx='http://ns.adobe.com/pdfx/1.3", true),
            ("<d xmlns:pdfx>", false),
            ("", false),
        ] {
            assert_eq!(binds_prefix_elsewhere(xmp, "pdfx", PDFX), other, "{xmp}");
        }
    }

    #[test]
    fn attribute_like_text_inside_another_quoted_attribute_is_not_a_property() {
        let packet = "<rdf:Description note='someone wrote dc:title=\"forged\" here'/>";
        assert_eq!(attribute_span(packet, "dc:title"), None);
    }

    #[test]
    fn apostrophe_in_text_does_not_hide_a_later_attribute() {
        let packet = "<rdf:Description>don't</rdf:Description><rdf:Description dc:title='real'/>";
        let found = attribute_span(packet, "dc:title").and_then(|(_, start, end, quote)| packet.get(start..end).map(|value| (value, quote)));
        assert_eq!(found, Some(("real", '\'')));
    }

    #[test]
    fn batch_removal_keeps_comment_cdata_and_quoted_markup() {
        let preserved = "<!-- <pdfaid:part>comment</pdfaid:part> --><![CDATA[<pdfaid:part>text</pdfaid:part>]]><desc other='> <pdfaid:part>'/>";
        let packet = format!("{preserved}<d pdfaid:part=\"1\"><pdfaid:part>2</pdfaid:part><pdfaid:part/></d>");
        assert_eq!(remove_all(&packet, &["pdfaid:part"]), Some(format!("{preserved}<d></d>")));
    }

    #[test]
    fn hostile_packets_do_not_panic() {
        for packet in ["", "<", "<dc:title", "<dc:title>", "<dc:title x='", " dc:title=", "<a dc:title=\"", "</rdf:RDF>", "é<dc:title é>"] {
            for value in ["", "v"] {
                let _ = set_property(packet, "dc:title", DC, Shape::LangAlt, value);
                let _ = set_property(packet, "pdf:Keywords", PDF, Shape::Text, value);
            }
        }
    }

    #[test]
    fn attribute_search_scans_the_packet_once() {
        // Thousands of attribute-like words in one text node: none is inside a tag.
        let packet = format!("<x:xmpmeta><rdf:RDF><rdf:Description>{}</rdf:Description></rdf:RDF></x:xmpmeta>", " rdf:about".repeat(5_000));
        crate::take_work();
        assert_eq!(attribute_span(&packet, "rdf:about"), None);
        let work = crate::take_work();
        assert!(work <= 2 * packet.len(), "{work} bytes scanned in a {}-byte packet", packet.len());
        // A real attribute after them is still found.
        let packet = packet.replace("</rdf:Description>", "</rdf:Description><rdf:Description rdf:about='u'/>");
        let (_, s, e, q) = attribute_span(&packet, "rdf:about").unwrap();
        assert_eq!((packet.get(s..e), q), (Some("u"), '\''));
    }
}
