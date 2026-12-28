use std::path::Path;

use lopdf::{Document, LoadOptions};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_REVISIONS: usize = 128;
const MAX_VALIDATION_BYTES: usize = 256 * 1024 * 1024;
const MAX_TOKEN: usize = 1024 * 1024;
const MAX_TRAILER_TOKENS: usize = 50_000;

pub(crate) fn tools() -> Vec<Value> {
    let integer = json!({"minimum":1,"type":"integer"});
    [
        ("doc_revisions", "List the saved revisions of an open PDF.", json!({"doc":integer}), json!(["doc"])),
        ("doc_open_revision", "Open a saved revision as a separate session document.", json!({"doc":integer,"revision":integer}), json!(["doc","revision"])),
    ].into_iter().map(|(name, description, properties, required)| json!({
        "name":name,"description":description,"read_only":false,"command":null,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}
    })).collect()
}

pub(crate) fn list(pdf: &Document, source: &[u8]) -> Result<Value, String> {
    let ends = revision_ends(pdf, source)?;
    let mut validation_bytes = 0_usize;
    for &end in ends.iter().take(ends.len().saturating_sub(1)) {
        validation_bytes = validation_bytes.saturating_add(end);
        if validation_bytes > MAX_VALIDATION_BYTES {
            return Err(String::from(
                "previous PDF revisions exceed the validation limit",
            ));
        }
        validate_unsigned(&parse_revision(&source[..end])?)?;
    }
    let mut prior = 0;
    let revisions: Vec<_> = ends
        .iter()
        .enumerate()
        .map(|(index, &end)| {
            let bytes = end - prior;
            prior = end;
            json!({"revision":index+1,"end":end,"bytes":bytes,"signed_by":[]})
        })
        .collect();
    Ok(json!({"revisions":revisions,"unsaved_changes":false}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenRevision {
    #[serde(rename = "doc")]
    _doc: usize,
    revision: usize,
}

pub(crate) fn open(
    pdf: &Document,
    source: &[u8],
    args: Value,
    name: &str,
) -> Result<(Document, Vec<u8>, String), String> {
    let params: OpenRevision = serde_json::from_value(args).map_err(|error| error.to_string())?;
    let ends = revision_ends(pdf, source)?;
    let end = params
        .revision
        .checked_sub(1)
        .and_then(|index| ends.get(index).copied())
        .ok_or_else(|| format!("revision must be from 1 to {}", ends.len()))?;
    let bytes = source[..end].to_vec();
    let opened = parse_revision(&bytes)?;
    let stem = Path::new(name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("document");
    Ok((
        opened,
        bytes,
        format!("{stem} (revision {}).pdf", params.revision),
    ))
}

fn revision_ends(pdf: &Document, source: &[u8]) -> Result<Vec<usize>, String> {
    if source.is_empty() {
        return Err(String::from("document has no saved revision source"));
    }
    if pdf.was_encrypted() || pdf.is_encrypted() {
        return Err(String::from(
            "encrypted revision inspection is not supported",
        ));
    }
    validate_unsigned(pdf)?;
    let mut xref = pdf.xref_start;
    let mut bound = source.len();
    let mut ends = Vec::new();
    loop {
        if ends.len() >= MAX_REVISIONS || xref >= bound {
            return Err(String::from(
                "invalid or excessive PDF cross-reference chain",
            ));
        }
        let (offset, previous) = section(&source[xref..bound], xref)
            .ok_or_else(|| format!("invalid PDF revision terminator at cross-reference {xref}"))?;
        ends.push(xref + offset);
        let Some(prev) = previous else {
            break;
        };
        bound = xref;
        xref = prev;
    }
    ends.reverse();
    Ok(ends)
}

fn parse_revision(bytes: &[u8]) -> Result<Document, String> {
    let opened = Document::load_mem_with_options(
        bytes,
        LoadOptions {
            strict: true,
            max_decompressed_size: Some(32 * 1024 * 1024),
            ..Default::default()
        },
    )
    .map_err(|error| format!("could not open saved revision: {error}"))?;
    if opened.was_encrypted() || opened.is_encrypted() {
        return Err(String::from(
            "opening an encrypted saved revision is not supported",
        ));
    }
    Ok(opened)
}

fn validate_unsigned(pdf: &Document) -> Result<(), String> {
    if pdf
        .objects
        .values()
        .any(|object| object.as_dict().is_ok_and(|dict| dict.has(b"ByteRange")))
    {
        return Err(String::from(
            "signature-to-revision mapping is not supported",
        ));
    }
    Ok(())
}

/// Read the trailer attached to a known cross-reference offset and validate its
/// own terminator. Offsets are inherited from that trailer, never from an EOF
/// marker found by scanning unrelated document objects or stream content.
fn section(bytes: &[u8], expected_offset: usize) -> Option<(usize, Option<usize>)> {
    let mut scan = Scan { bytes, pos: 0 };
    let first = scan.next()?;
    let stream = first != b"xref";
    if stream {
        unsigned(first)?;
        unsigned(scan.next()?)?;
        if scan.next()? != b"obj" {
            return None;
        }
    } else {
        // Validate each subsection's count and entries before the trailer.
        loop {
            let token = scan.next()?;
            if token == b"trailer" {
                break;
            }
            unsigned(token)?;
            let count = unsigned(scan.next()?)?;
            if count > scan.bytes.len().saturating_sub(scan.pos) / 6 {
                return None;
            }
            for _ in 0..count {
                unsigned(scan.next()?)?;
                unsigned(scan.next()?)?;
                if !matches!(scan.next()?, b"f" | b"n") {
                    return None;
                }
            }
        }
    }
    let trailer = scan.trailer()?;
    if stream {
        if !trailer.xref_type || scan.next()? != b"stream" {
            return None;
        }
        scan.line_break()?;
        scan.pos = scan.pos.checked_add(trailer.length?)?;
        if scan.pos > bytes.len() || scan.next()? != b"endstream" || scan.next()? != b"endobj" {
            return None;
        }
    }
    if scan.next()? != b"startxref" || unsigned(scan.next()?)? != expected_offset {
        return None;
    }
    while bytes.get(scan.pos).is_some_and(|byte| space(*byte)) {
        scan.pos += 1;
    }
    if !bytes.get(scan.pos..)?.starts_with(b"%%EOF") {
        return None;
    }
    scan.pos += 5;
    if bytes.get(scan.pos).is_some_and(|byte| !space(*byte)) {
        return None;
    }
    while matches!(bytes.get(scan.pos), Some(b'\r' | b'\n')) {
        scan.pos += 1;
    }
    Some((scan.pos, trailer.previous))
}

#[derive(Default)]
struct Trailer {
    previous: Option<usize>,
    length: Option<usize>,
    xref_type: bool,
}

struct Scan<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Scan<'a> {
    fn next(&mut self) -> Option<&'a [u8]> {
        loop {
            while self.bytes.get(self.pos).is_some_and(|byte| space(*byte)) {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) != Some(&b'%') {
                break;
            }
            while self
                .bytes
                .get(self.pos)
                .is_some_and(|byte| !matches!(byte, b'\r' | b'\n'))
            {
                self.pos += 1;
            }
        }
        let start = self.pos;
        self.pos += 1;
        match *self.bytes.get(start)? {
            b'<' if self.bytes.get(self.pos) == Some(&b'<') => self.pos += 1,
            b'>' if self.bytes.get(self.pos) == Some(&b'>') => self.pos += 1,
            b'<' => {
                while *self.bytes.get(self.pos)? != b'>' {
                    self.pos += 1;
                    if self.pos - start > MAX_TOKEN {
                        return None;
                    }
                }
                self.pos += 1;
            }
            b'(' => {
                let mut depth = 1;
                while depth != 0 {
                    match self.bytes.get(self.pos)? {
                        b'\\' => self.pos += 1,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    self.pos += 1;
                    if self.pos - start > MAX_TOKEN {
                        return None;
                    }
                }
            }
            b'[' | b']' => {}
            _ => {
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|byte| !space(*byte) && !b"()<>[]{}/%".contains(byte))
                {
                    self.pos += 1;
                    if self.pos - start > MAX_TOKEN {
                        return None;
                    }
                }
            }
        }
        self.bytes.get(start..self.pos)
    }

    fn trailer(&mut self) -> Option<Trailer> {
        if self.next()? != b"<<" {
            return None;
        }
        let mut result = Trailer::default();
        let mut budget = MAX_TRAILER_TOKENS;
        loop {
            let key = self.next()?;
            if key == b">>" {
                return Some(result);
            }
            if !key.starts_with(b"/") {
                return None;
            }
            let value = self.next()?;
            let indirect = self.indirect_tail(value);
            match key {
                b"/Prev" if !indirect => result.previous = Some(unsigned(value)?),
                b"/Prev" => return None,
                b"/Length" if !indirect => result.length = unsigned(value),
                b"/Type" => result.xref_type = value == b"/XRef",
                _ => {}
            }
            if !indirect {
                self.skip_composite(value, &mut budget)?;
            }
            budget = budget.checked_sub(1)?;
        }
    }

    fn indirect_tail(&mut self, first: &[u8]) -> bool {
        if unsigned(first).is_none() {
            return false;
        }
        let back = self.pos;
        if self.next().and_then(unsigned).is_some() && self.next() == Some(b"R") {
            return true;
        }
        self.pos = back;
        false
    }

    fn skip_composite(&mut self, head: &[u8], budget: &mut usize) -> Option<()> {
        let mut ends = match head {
            b"<<" => vec![b">>".as_slice()],
            b"[" => vec![b"]".as_slice()],
            _ => return Some(()),
        };
        while let Some(end) = ends.last() {
            *budget = budget.checked_sub(1)?;
            let token = self.next()?;
            if token == *end {
                ends.pop();
            } else if token == b"<<" {
                ends.push(b">>");
            } else if token == b"[" {
                ends.push(b"]");
            }
            if ends.len() > 64 {
                return None;
            }
        }
        Some(())
    }

    fn line_break(&mut self) -> Option<()> {
        if self.bytes.get(self.pos) == Some(&b'\r') {
            self.pos += 1;
            if self.bytes.get(self.pos) == Some(&b'\n') {
                self.pos += 1;
            }
        } else if self.bytes.get(self.pos) == Some(&b'\n') {
            self.pos += 1;
        } else {
            return None;
        }
        Some(())
    }
}

fn space(byte: u8) -> bool {
    matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn unsigned(token: &[u8]) -> Option<usize> {
    let token = token.strip_prefix(b"+").unwrap_or(token);
    if token.is_empty() || !token.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(token).ok()?.parse().ok()
}
