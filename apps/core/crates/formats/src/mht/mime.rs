//! Index the leaves of a MIME archive in one forward pass, borrowing each wire body.

use super::transfer::Encoding;

const INPUT_LIMIT: usize = 1 << 30;
const PART_LIMIT: usize = 1000;
const DEPTH_LIMIT: usize = 20;
const HEADER_LIMIT: usize = 4 * 1024 * 1024;
const FIELD_LIMIT: usize = 256 * 1024;
const BOUNDARY_LIMIT: usize = 1024;

#[derive(Default)]
pub(super) struct Headers {
    pub(super) media_type: String,
    pub(super) charset: Option<String>,
    pub(super) id: Option<String>,
    pub(super) location: Option<String>,
    pub(super) base: Option<String>,
    pub(super) start: Option<String>,
    pub(super) encoding: Encoding,
    boundary: Option<Vec<u8>>,
}

impl Headers {
    fn media_type(&mut self, value: &str) {
        if !self.media_type.is_empty() {
            return;
        }
        let mut params = Params::new(value);
        self.media_type = params.media.trim().to_ascii_lowercase();
        for (key, value) in &mut params {
            match key {
                key if key.eq_ignore_ascii_case("charset") && self.charset.is_none() => self.charset = Some(value),
                key if key.eq_ignore_ascii_case("start") && self.start.is_none() => self.start = Some(value),
                key if key.eq_ignore_ascii_case("boundary")
                    && self.boundary.is_none()
                    && !value.is_empty()
                    && value.len() <= BOUNDARY_LIMIT
                    && value.is_ascii() =>
                {
                    self.boundary = Some(value.into_bytes());
                }
                _ => {}
            }
        }
    }

    fn field(&mut self, field: Field, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let value = text.trim();
        match field {
            Field::Type => self.media_type(value),
            Field::Id if self.id.is_none() => self.id = Some(content_id(value).to_owned()),
            Field::Location if self.location.is_none() => self.location = Some(value.to_owned()),
            Field::Base if self.base.is_none() => self.base = Some(value.to_owned()),
            Field::Encoding if self.encoding == Encoding::Identity => self.encoding = Encoding::from_header(value),
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
enum Field {
    Type,
    Id,
    Location,
    Base,
    Encoding,
}

impl Field {
    fn named(name: &[u8]) -> Option<Self> {
        const FIELDS: &[(&[u8], Field)] = &[
            (b"Content-Type", Field::Type),
            (b"Content-ID", Field::Id),
            (b"Content-Location", Field::Location),
            (b"Content-Base", Field::Base),
            (b"Content-Transfer-Encoding", Field::Encoding),
        ];
        FIELDS.iter().find_map(|&(key, field)| name.eq_ignore_ascii_case(key).then_some(field))
    }
}

/// Parse media type parameters with quoted-pair escaping and semicolons inside quotes.
struct Params<'a> {
    media: &'a str,
    rest: &'a str,
}

impl<'a> Params<'a> {
    fn new(input: &'a str) -> Self {
        let (media, rest) = input.split_once(';').unwrap_or((input, ""));
        Self { media, rest }
    }
}

#[derive(Clone, Copy)]
enum QuotedText {
    Ordinary,
    Escaped,
}

impl<'a> Iterator for Params<'a> {
    type Item = (&'a str, String);

    fn next(&mut self) -> Option<Self::Item> {
        while !self.rest.is_empty() {
            let input = self.rest.trim_start();
            let separator = input.find(['=', ';'])?;
            let (name, tail) = input.split_at(separator);
            self.rest = &tail[1..];
            if tail.starts_with(';') {
                continue;
            }
            let value = self.rest.trim_start();
            if let Some(quoted) = value.strip_prefix('"') {
                let mut decoded = String::new();
                let mut mode = QuotedText::Ordinary;
                let mut end = quoted.len();
                for (at, ch) in quoted.char_indices() {
                    match (mode, ch) {
                        (QuotedText::Escaped, ch) => {
                            decoded.push(ch);
                            mode = QuotedText::Ordinary;
                        }
                        (QuotedText::Ordinary, '\\') => mode = QuotedText::Escaped,
                        (QuotedText::Ordinary, '"') => {
                            end = at + 1;
                            break;
                        }
                        (QuotedText::Ordinary, ch) => decoded.push(ch),
                    }
                }
                self.rest = quoted[end..].split_once(';').map_or("", |(_, tail)| tail);
                return Some((name.trim(), decoded));
            }
            let (value, rest) = value.split_once(';').unwrap_or((value, ""));
            self.rest = rest;
            return Some((name.trim(), value.trim().to_owned()));
        }
        None
    }
}

pub(super) fn content_id(s: &str) -> &str {
    s.trim().trim_matches(['<', '>']).trim()
}

pub(super) struct Part<'a> {
    pub(super) headers: Headers,
    pub(super) wire: &'a [u8],
}

pub(super) struct Archive<'a> {
    pub(super) leaves: Vec<Part<'a>>,
    pub(super) start: Option<String>,
    pub(super) location: Option<String>,
    pub(super) base: Option<String>,
}

impl<'a> Archive<'a> {
    pub(super) fn parse(input: &'a [u8]) -> Self {
        let input = &input[..input.len().min(INPUT_LIMIT)];
        let input = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input);
        let mut scanner = Scanner { input, at: 0, boundaries: Vec::new(), parts: 0, leaves: Vec::new() };
        if let Some(first) = scanner.line().filter(|line| line.text.starts_with(b"From ")) {
            scanner.at = first.next;
        }
        let root = scanner.headers();
        let start = root.start.clone();
        let container = root.media_type.starts_with("multipart/");
        let location = root.location.as_ref().filter(|_| container).cloned();
        let base = root.base.as_ref().filter(|_| container).cloned();
        scanner.entity(root);
        Self { leaves: scanner.leaves, start, location, base }
    }

    pub(super) fn main(&self) -> Option<usize> {
        if let Some(start) = self.start.as_deref().map(content_id).filter(|id| !id.is_empty())
            && let Some(index) = self.leaves.iter().position(|part| part.headers.id.as_deref() == Some(start))
        {
            return Some(index);
        }
        self.leaves
            .iter()
            .position(|part| matches!(part.headers.media_type.as_str(), "text/html" | "application/xhtml+xml"))
            .or_else(|| self.leaves.iter().position(|part| part.headers.media_type == "text/plain"))
    }
}

enum HeaderRead {
    BeforeFirstField,
    IgnoringField,
    Folding { field: Field, bytes: Vec<u8> },
}

impl HeaderRead {
    fn finish(&mut self, headers: &mut Headers) {
        if let Self::Folding { field, bytes } = std::mem::replace(self, Self::IgnoringField) {
            headers.field(field, &bytes);
        }
    }
}

enum BoundaryKind {
    Part,
    Closing,
}

struct BoundaryMatch {
    depth: usize,
    next: usize,
    kind: BoundaryKind,
}

struct Scanner<'a> {
    input: &'a [u8],
    at: usize,
    boundaries: Vec<Vec<u8>>,
    parts: usize,
    leaves: Vec<Part<'a>>,
}

struct Line<'a> {
    text: &'a [u8],
    next: usize,
}

impl<'a> Scanner<'a> {
    fn line(&self) -> Option<Line<'a>> {
        let tail = self.input.get(self.at..)?;
        if tail.is_empty() {
            return None;
        }
        let end = tail.iter().position(|&byte| byte == b'\n').unwrap_or(tail.len());
        let next = self.at + (end + 1).min(tail.len());
        let line = &tail[..end];
        Some(Line { text: line.strip_suffix(b"\r").unwrap_or(line), next })
    }

    fn headers(&mut self) -> Headers {
        let beginning = self.at;
        let mut headers = Headers::default();
        let mut field_read = HeaderRead::BeforeFirstField;
        while let Some(line) = self.line() {
            if self.marker(&line).is_some() {
                break;
            }
            if line.text.trim_ascii().is_empty() {
                self.at = line.next;
                break;
            }
            if matches!(line.text.first(), Some(b' ' | b'\t')) && !matches!(field_read, HeaderRead::BeforeFirstField) {
                if let HeaderRead::Folding { bytes: value, .. } = &mut field_read {
                    let rest = line.text.trim_ascii();
                    if value.len() + 1 + rest.len() <= FIELD_LIMIT && line.next - beginning <= HEADER_LIMIT {
                        value.push(b' ');
                        value.extend_from_slice(rest);
                    }
                }
            } else {
                field_read.finish(&mut headers);
                let Some(colon) = line.text.iter().position(|&b| b == b':') else { break };
                let key = line.text[..colon].trim_ascii();
                if key.is_empty() || !key.iter().all(|&b| b.is_ascii_graphic() && b != b':') {
                    break;
                }
                if line.next - beginning <= HEADER_LIMIT
                    && let Some(field) = Field::named(key)
                {
                    let value = line.text[colon + 1..].trim_ascii();
                    if value.len() <= FIELD_LIMIT {
                        field_read = HeaderRead::Folding { field, bytes: value.to_vec() };
                    }
                }
            }
            self.at = line.next;
        }
        field_read.finish(&mut headers);
        if headers.media_type.is_empty() {
            headers.media_type = "text/plain".to_owned();
        }
        headers
    }

    fn marker(&self, line: &Line<'_>) -> Option<BoundaryMatch> {
        let suffix = line.text.strip_prefix(b"--")?.trim_ascii_end();
        self.boundaries.iter().enumerate().rev().find_map(|(depth, boundary)| {
            let kind = if suffix == boundary.as_slice() {
                BoundaryKind::Part
            } else if suffix.strip_suffix(b"--") == Some(boundary.as_slice()) {
                BoundaryKind::Closing
            } else {
                return None;
            };
            Some(BoundaryMatch { depth, next: line.next, kind })
        })
    }

    /// Stop before a boundary in any open ancestor. This also recovers at the
    /// enclosing separator when a nested multipart was never closed.
    fn boundary(&mut self) -> Option<BoundaryMatch> {
        if self.boundaries.is_empty() {
            self.at = self.input.len();
            return None;
        }
        while let Some(line) = self.line() {
            if let Some(marker) = self.marker(&line) {
                return Some(marker);
            }
            self.at = line.next;
        }
        None
    }

    fn entity(&mut self, mut headers: Headers) {
        self.parts += 1;
        if headers.media_type.starts_with("multipart/") {
            if self.boundaries.len() >= DEPTH_LIMIT {
                self.boundary();
                return;
            }
            let Some(boundary) = headers.boundary.take() else {
                self.boundary();
                return;
            };
            let own = self.boundaries.len();
            self.boundaries.push(boundary);
            while self.parts < PART_LIMIT {
                let Some(BoundaryMatch { depth, next, kind }) = self.boundary() else { break };
                if depth < own {
                    break;
                }
                self.at = next;
                if matches!(kind, BoundaryKind::Closing) {
                    break;
                }
                let part = self.headers();
                if self.at != next || self.line().is_some_and(|line| self.marker(&line).is_none()) {
                    self.entity(part);
                }
            }
            self.boundaries.pop();
        } else {
            let start = self.at;
            let delimiter = self.boundary().is_some();
            let body = &self.input[start..self.at];
            let wire = if delimiter { body.strip_suffix(b"\r\n").or_else(|| body.strip_suffix(b"\n")).unwrap_or(body) } else { body };
            self.leaves.push(Part { headers, wire });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_multipart_recovers_at_the_outer_boundary_and_honors_the_folded_start_parameter() {
        let archive = Archive::parse(b"Content-Type: multipart/related;\r\n boundary=\"outer\"; start=\"<selected>\"\r\n\r\nPreamble\r\n--outer\r\nContent-Type: multipart/alternative; boundary=inner\r\n\r\n--inner\r\nContent-Type: text/html\r\n\r\n<p>ignored</p>\r\n--inner\r\nContent-ID: <selected>\r\nContent-Type: text/html; charset=windows-1252\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p>caf=E9</p>\r\n--outer\r\nContent-Type: image/png\r\nContent-ID: <pic>\r\n\r\nabc\r\n--outer--\r\nEpilogue");
        assert_eq!(archive.main(), Some(1));
        assert_eq!(archive.leaves.len(), 3);
        let main = &archive.leaves[1];
        let data = main.headers.encoding.decode(main.wire, 1024).unwrap();
        assert_eq!(data.as_ref(), b"<p>caf\xe9</p>");
        assert_eq!(main.headers.charset.as_deref(), Some("windows-1252"));
        assert_eq!(archive.leaves[2].wire, b"abc");
    }

    #[test]
    fn counts_multipart_nodes_toward_the_bound_and_keeps_the_first_useful_leaves() {
        let mut input = b"Content-Type: multipart/related; boundary=b\n\n".to_vec();
        for _ in 0..PART_LIMIT + 10 {
            input.extend_from_slice(b"--b\nContent-Type: text/plain\n\nmessage\n");
        }
        let archive = Archive::parse(&input);
        assert_eq!(archive.leaves.len(), PART_LIMIT - 1);
        assert_eq!(archive.main(), Some(0));
        assert!(archive.leaves.iter().all(|part| part.wire == b"message"));
    }
}
