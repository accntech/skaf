//! The XDP packets inside a PDF (`/AcroForm /XFA`, ISO 32000-1 §12.7.8): either one stream
//! holding the whole XDP, or an array of (name, stream) pairs.

use craft_pdf::cos::{Document, Object};

use crate::XfaError;

/// Most decoded packet bytes read in total.
pub(crate) const MAX_XDP: usize = 64 << 20;
/// Most bytes all filter stages of all packets may decode together.
const MAX_DECODE_WORK: usize = 4 * MAX_XDP;

/// Most bytes of a template [`crate::parse`] takes, and of the text [`read_packets`] returns. A
/// UTF-16 packet within [`MAX_XDP`] grows by at most half going over to UTF-8 (a two-byte unit
/// becomes at most three bytes; a four-byte pair stays four), so it fits. Other text can grow
/// more: each byte of a packet that isn't valid UTF-8 may become a three-byte replacement
/// character, and the packets of an array are joined by newlines. `read_packets` holds what it
/// assembles to this limit too, so a template the reader returns always parses.
pub(crate) const MAX_TEMPLATE_TEXT: usize = MAX_XDP / 2 * 3;

/// `Err` once the XDP text assembled so far, `len` bytes, is past [`MAX_TEMPLATE_TEXT`].
fn check_text(len: usize) -> Result<(), XfaError> {
    if len > MAX_TEMPLATE_TEXT {
        return Err(XfaError::TooLarge(format!(
            "the XFA packets come to {len} bytes of text, past the {MAX_TEMPLATE_TEXT} bytes the reader accepts"
        )));
    }
    Ok(())
}

/// Most XML nodes read when the XDP is parsed for its configuration, as many as the template
/// parser allows.
const MAX_XDP_NODES: u32 = 2_000_000;

/// What was found in the XFA entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Packets {
    /// The XDP as one XML document (packets concatenated in order), or the template packet
    /// alone when there is no XDP envelope. Empty when the entry holds no template.
    pub xdp: String,
    /// `/NeedsRendering true`: the form expects to be laid out from the template.
    pub needs_rendering: bool,
    /// Whether the AcroForm has any fields of its own.
    pub has_fields: bool,
}

/// How a packet's bytes encode its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// UTF-8, with or without a byte order mark.
    Utf8 { bom: bool },
    /// UTF-16, little-endian, with or without a byte order mark.
    Utf16Le { bom: bool },
    /// UTF-16, big-endian, with or without a byte order mark.
    Utf16Be { bom: bool },
}

fn encoding(bytes: &[u8]) -> (Encoding, &[u8]) {
    match bytes {
        [0xff, 0xfe, body @ ..] => (Encoding::Utf16Le { bom: true }, body),
        [0xfe, 0xff, body @ ..] => (Encoding::Utf16Be { bom: true }, body),
        [0xef, 0xbb, 0xbf, body @ ..] => (Encoding::Utf8 { bom: true }, body),
        [b'<', 0, ..] => (Encoding::Utf16Le { bom: false }, bytes),
        [0, b'<', ..] => (Encoding::Utf16Be { bom: false }, bytes),
        _ => (Encoding::Utf8 { bom: false }, bytes),
    }
}

fn decode_text(bytes: &[u8], lossy: bool) -> Option<(String, Encoding)> {
    let (codec, data) = encoding(bytes);
    let text = match codec {
        Encoding::Utf8 { .. } if lossy => String::from_utf8_lossy(data).into_owned(),
        Encoding::Utf8 { .. } => std::str::from_utf8(data).ok()?.to_string(),
        _ => {
            let (pairs, tail) = data.as_chunks::<2>();
            if !lossy && !tail.is_empty() {
                return None;
            }
            let little = matches!(codec, Encoding::Utf16Le { .. });
            let units = pairs.iter().map(|&pair| if little { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) });
            let mut out = String::with_capacity(pairs.len());
            for letter in char::decode_utf16(units) {
                out.push(match letter {
                    Ok(ch) => ch,
                    Err(_) if lossy => char::REPLACEMENT_CHARACTER,
                    Err(_) => return None,
                });
            }
            out
        }
    };
    Some((text, codec))
}

/// Decode a packet only when every code unit is valid.
pub fn decode(bytes: &[u8]) -> Option<(String, Encoding)> {
    decode_text(bytes, false)
}

pub fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    let units = match encoding {
        Encoding::Utf8 { bom: false } => return text.as_bytes().to_vec(),
        Encoding::Utf8 { bom: true } => return [&[0xef, 0xbb, 0xbf], text.as_bytes()].concat(),
        Encoding::Utf16Le { bom } | Encoding::Utf16Be { bom } => bom.then_some(0xfeff).into_iter().chain(text.encode_utf16()),
    };
    let mut out = Vec::with_capacity(text.len());
    let little = matches!(encoding, Encoding::Utf16Le { .. });
    for unit in units {
        out.extend(if little { unit.to_le_bytes() } else { unit.to_be_bytes() });
    }
    out
}

fn to_text(bytes: &[u8]) -> String {
    decode_text(bytes, true).map(|(text, _)| text).unwrap_or_default()
}

/// Whether the XDP's configuration packet asks for dynamic rendering: `required` at
/// `config/acrobat/acrobat7/dynamicRender` (Designer writes it for a dynamic form). The packet is
/// the `config` child of the `xdp` root (a whole-XDP stream, or an array's packets read in order
/// between its preamble and postamble), or the document itself when it is a bare `config` packet.
/// An element of that name anywhere else (a data node, inside the template) is not it. XML that
/// doesn't parse, or has a DTD, asks for nothing.
pub(crate) fn requires_dynamic_render(xdp: &str) -> bool {
    let opts = crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_XDP_NODES };
    let Ok(doc) = crate::xml::Document::parse_with_options(xdp, opts) else { return false };
    let root = doc.root_element();
    let path: &[&str] = match root.tag_name().name() {
        "config" => &["acrobat", "acrobat7", "dynamicRender"],
        "xdp" => &["config", "acrobat", "acrobat7", "dynamicRender"],
        _ => return false,
    };
    path.iter()
        .try_fold(root, |parent, &name| parent.children().find(|child| child.tag_name().name() == name))
        .and_then(|setting| setting.text())
        .is_some_and(|text| text.trim() == "required")
}

/// Whether the AcroForm holds a signed signature field (`/FT /Sig` with a value), looked for at
/// most 32 levels deep and among at most 10 000 fields. A form whose fields go past either limit
/// counts as signed: what wasn't looked at may be, and laying a signed form out would change
/// what was signed.
pub(crate) fn has_signature(doc: &Document) -> bool {
    let Some(form) = acro_form(doc) else { return false };
    let Some(fields) = form.as_dict().and_then(|d| d.get(b"Fields")) else { return false };
    // Each frame retains only the array handle and our position in it.
    let mut stack = vec![(doc.resolve(fields), 0, false)];
    let mut visited = std::collections::HashSet::new();
    let mut remaining = 10_000usize;
    while let Some((array, index, inherited)) = stack.last_mut() {
        let Some(field) = array.as_array().and_then(|a| a.get(*index)) else {
            stack.pop();
            continue;
        };
        *index += 1;
        if remaining == 0 {
            return true;
        }
        remaining -= 1;
        if field.as_ref().is_some_and(|id| !visited.insert(id)) {
            continue;
        }
        let object = doc.resolve(field);
        let Some(dict) = object.as_dict() else { continue };
        let signed_type = dict.name(b"FT").map_or(*inherited, |kind| kind == b"Sig");
        if signed_type && dict.get(b"V").is_some_and(|value| !matches!(doc.resolve(value).as_ref(), Object::Null)) {
            return true;
        }
        if let Some(children) = dict.get(b"Kids").map(|kids| doc.resolve(kids))
            && children.as_array().is_some_and(|kids| !kids.is_empty())
        {
            if stack.len() >= 33 {
                return true;
            }
            stack.push((children, 0, signed_type));
        }
    }
    false
}

fn acro_form(doc: &Document) -> Option<std::sync::Arc<Object>> {
    let catalog = doc.get(doc.root()?);
    Some(doc.resolve(catalog.as_dict()?.get(b"AcroForm")?))
}

/// Read the XFA packets, if the document has any.
pub fn read_packets(doc: &Document) -> Result<Option<Packets>, XfaError> {
    let Some(form) = acro_form(doc) else { return Ok(None) };
    let Some(dict) = form.as_dict() else { return Ok(None) };
    let Some(entry) = dict.get(b"XFA") else { return Ok(None) };
    let xfa = doc.resolve(entry);
    let mut streams = std::collections::HashSet::new();
    let mut decode = craft_pdf::cos::DecodeBudget::new(MAX_DECODE_WORK, 0);
    let mut remaining = MAX_XDP;
    let mut xdp = String::new();
    let mut append = |packet: &Object, newline: bool| -> Result<(), XfaError> {
        if packet.as_ref().is_some_and(|id| !streams.insert(id)) {
            return Ok(());
        }
        let object = doc.resolve(packet);
        let Object::Stream(stream) = &*object else { return Ok(()) };
        let bytes = decode.decode_within(stream, MAX_XDP)?;
        remaining = remaining.checked_sub(bytes.len()).ok_or_else(|| XfaError::TooLarge("the XFA packets are larger than 64 MB".into()))?;
        let text = to_text(&bytes);
        check_text(xdp.len().saturating_add(text.len()).saturating_add(usize::from(newline)))?;
        xdp.push_str(&text);
        if newline {
            xdp.push('\n');
        }
        Ok(())
    };
    match &*xfa {
        Object::Array(items) => {
            let mut iter = items.iter();
            while let Some(item) = iter.next() {
                let stream = if item.as_string().is_some() { iter.next() } else { Some(item) };
                if let Some(stream) = stream {
                    append(stream, true)?;
                }
            }
        }
        Object::Stream(_) => append(entry, false)?,
        _ => {}
    }
    if !xdp.contains("<template") {
        xdp.clear();
    }
    let catalog = doc.root().map(|id| doc.get(id));
    let needs_rendering = [catalog.as_deref().and_then(Object::as_dict), Some(dict)]
        .into_iter()
        .flatten()
        .find_map(|dict| match doc.resolve(dict.get(b"NeedsRendering")?).as_ref() {
            Object::Bool(value) => Some(*value),
            _ => None,
        })
        .unwrap_or(false);
    let has_fields = dict.get(b"Fields").is_some_and(|fields| doc.resolve(fields).as_array().is_some_and(|a| !a.is_empty()));
    Ok(Some(Packets { xdp, needs_rendering, has_fields }))
}
