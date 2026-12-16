//! Dependency-free PDF writers for synthetic test fixtures.
//!
//! ```
//! use baya_pdf_testkit::Pdf;
//! let bytes = Pdf::new()
//!     .obj("<< /Type /Catalog /Pages 2 0 R >>")
//!     .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
//!     .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Contents 4 0 R >>")
//!     .stream("", b"BT /F1 12 Tf (hi) Tj ET")
//!     .build();
//! assert!(bytes.starts_with(b"%PDF-1.7\n"));
//! assert!(bytes.ends_with(b"%%EOF\n"));
//! ```

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::io::Write;

const END_OBJECT: &[u8] = b"\nendobj\n";
const END_STREAM: &[u8] = b"\nendstream";
const FREE_HEAD: &[u8] = b"0000000000 65535 f \n";

/// A fixture with sequential generation-zero objects and a classic cross-reference table.
#[derive(Clone, Debug)]
pub struct Pdf {
    version: String,
    body: Vec<u8>,
    starts: Vec<usize>,
    trailer_entries: String,
}

impl Default for Pdf {
    fn default() -> Self {
        Self { version: String::from("1.7"), body: Vec::new(), starts: Vec::new(), trailer_entries: String::new() }
    }
}

impl Pdf {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn version(mut self, version: &str) -> Self {
        self.version.clear();
        self.version.push_str(version);
        self
    }

    fn append(&mut self, body: impl FnOnce(&mut Vec<u8>)) {
        let id = self.next_obj();
        self.starts.push(self.body.len());
        append_object(&mut self.body, id, body);
    }

    #[must_use]
    pub fn obj(mut self, body: impl AsRef<[u8]>) -> Self {
        self.append(|out| out.extend_from_slice(body.as_ref()));
        self
    }

    #[must_use]
    pub fn objs<I: IntoIterator<Item = T>, T: AsRef<[u8]>>(mut self, bodies: I) -> Self {
        for body in bodies {
            self.append(|out| out.extend_from_slice(body.as_ref()));
        }
        self
    }

    #[must_use]
    pub fn stream(mut self, dict: &str, data: impl AsRef<[u8]>) -> Self {
        self.append(|out| append_stream(out, dict, data.as_ref()));
        self
    }

    #[must_use]
    pub fn trailer_entry(mut self, entry: &str) -> Self {
        self.trailer_entries.push(' ');
        self.trailer_entries.push_str(entry);
        self
    }

    /// Number assigned to the next object. Useful when constructing a forward reference.
    ///
    /// ```
    /// use baya_pdf_testkit::Pdf;
    /// let pdf = Pdf::new().obj("<< /Type /Catalog /Pages 2 0 R >>");
    /// assert_eq!(pdf.next_obj(), 2);
    /// ```
    pub fn next_obj(&self) -> usize {
        self.starts.len() + 1
    }

    pub fn build(&self) -> Vec<u8> {
        let capacity = self.version.len() + self.body.len() + self.trailer_entries.len() + self.next_obj() * 20 + 100;
        let mut file = Vec::with_capacity(capacity);
        write_pdf(&mut file, format_args!("%PDF-{}\n", self.version));
        let header = file.len();
        file.extend_from_slice(&self.body);
        let xref = file.len();
        let size = self.next_obj();
        write_pdf(&mut file, format_args!("xref\n0 {size}\n"));
        file.extend_from_slice(FREE_HEAD);
        for &start in &self.starts {
            table_entry(&mut file, start + header);
        }
        write_pdf(&mut file, format_args!("trailer\n<< /Size {size} /Root 1 0 R{} >>\n", self.trailer_entries));
        footer(&mut file, xref);
        file
    }
}

fn write_pdf(out: &mut Vec<u8>, args: std::fmt::Arguments<'_>) {
    // Vec's Write implementation buffers bytes in memory and has no I/O failure.
    let _ = out.write_fmt(args);
}

fn append_object(out: &mut Vec<u8>, id: usize, body: impl FnOnce(&mut Vec<u8>)) -> usize {
    let offset = out.len();
    write_pdf(out, format_args!("{id} 0 obj\n"));
    body(out);
    out.extend_from_slice(END_OBJECT);
    offset
}

fn append_stream(out: &mut Vec<u8>, dict: &str, data: &[u8]) {
    out.extend_from_slice(b"<<");
    let fields = dict.trim().as_bytes();
    if !fields.is_empty() {
        out.push(b' ');
        out.extend_from_slice(fields);
    }
    write_pdf(out, format_args!(" /Length {} >>\nstream\n", data.len()));
    out.extend_from_slice(data);
    out.extend_from_slice(END_STREAM);
}

pub fn stream_obj(dict: &str, data: impl AsRef<[u8]>) -> Vec<u8> {
    let data = data.as_ref();
    let mut out = Vec::with_capacity(dict.len() + data.len() + 64);
    append_stream(&mut out, dict, data);
    out
}

fn table_entry(out: &mut Vec<u8>, offset: usize) {
    write_pdf(out, format_args!("{offset:010} 00000 n \n"));
}

fn footer(out: &mut Vec<u8>, xref: usize) {
    write_pdf(out, format_args!("startxref\n{xref}\n%%EOF\n"));
}

#[derive(Clone, Copy)]
enum Entry {
    Free(u16),
    Offset(usize),
    Compressed { stream: u32, ordinal: u16 },
}

impl Entry {
    fn record(self) -> [u8; 7] {
        let (kind, field, generation) = match self {
            Self::Free(generation) => (0, 0, generation),
            Self::Offset(offset) => (1, u32::try_from(offset).unwrap_or(u32::MAX), 0),
            Self::Compressed { stream, ordinal } => (2, stream, ordinal),
        };
        let [a, b, c, d] = field.to_be_bytes();
        let [e, f] = generation.to_be_bytes();
        [kind, a, b, c, d, e, f]
    }
}

fn write_xref_stream(out: &mut Vec<u8>, id: usize, entries: &[Entry], extra: &str) -> usize {
    let fields = format!("/Type /XRef /Size 11{extra} /W [1 4 2]");
    let data: Vec<_> = entries.iter().flat_map(|entry| entry.record()).collect();
    append_object(out, id, |out| append_stream(out, &fields, &data))
}

fn object_stream(out: &mut Vec<u8>, id: usize, members: &[(usize, &[u8])]) -> usize {
    let mut index = Vec::new();
    let mut offset = 0;
    for &(number, content) in members {
        write_pdf(&mut index, format_args!("{number} {offset} "));
        offset += content.len() + 1;
    }
    let fields = format!("/Type /ObjStm /N {} /First {}", members.len(), index.len());
    index.reserve(offset);
    for &(_, content) in members {
        index.extend_from_slice(content);
        index.push(b' ');
    }
    append_object(out, id, |out| append_stream(out, &fields, &index))
}

/// PDF 1.7 file with an incremental xref stream. The earlier page tree resides in object stream
/// 5. Leaving out `/Prev` makes the second and third pages inaccessible through the primary
/// xref chain, so callers can exercise recovery.
pub fn update_without_prev(linked: bool) -> Vec<u8> {
    revision_fixture(linked, false)
}

/// The same revision shape as [`update_without_prev`], with a classic trailer and a supplemental
/// `/XRefStm` in the second revision.
pub fn hybrid_update_without_prev(linked: bool) -> Vec<u8> {
    revision_fixture(linked, true)
}

fn revision_fixture(linked: bool, hybrid: bool) -> Vec<u8> {
    use Entry::{Compressed, Free, Offset};

    const CATALOG: &[u8] = b"<< /Type /Catalog /Pages 2 0 R >>";
    const PAGE_1: &[u8] = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>";
    const MEMBERS: &[(usize, &[u8])] = &[
        (2, b"<< /Type /Pages /Kids [3 0 R 6 0 R 7 0 R] /Count 3 >>"),
        (3, PAGE_1),
        (6, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Annots [10 0 R] >>"),
        (7, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents 4 0 R >>"),
        (10, b"<< /Type /Annot /Subtype /Link /Rect [10 10 60 60] /A << /S /URI /URI (https://example.com/) >> >>"),
    ];

    let mut file = b"%PDF-1.7\n".to_vec();
    let root = append_object(&mut file, 1, |out| out.extend_from_slice(CATALOG));
    let contents = append_object(&mut file, 4, |out| append_stream(out, "", b"0 0 50 50 re f"));
    let objects = object_stream(&mut file, 5, MEMBERS);
    let original = file.len();
    let member = |ordinal| Compressed { stream: 5, ordinal };
    write_xref_stream(
        &mut file,
        8,
        &[
            Free(65535),
            Offset(root),
            member(0),
            member(1),
            Offset(contents),
            Offset(objects),
            member(2),
            member(3),
            Offset(original),
            Free(0),
            member(4),
        ],
        " /Root 1 0 R",
    );
    footer(&mut file, original);

    let catalog = append_object(&mut file, 1, |out| out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R /Lang (en) >>"));
    let page = append_object(&mut file, 3, |out| {
        out.extend_from_slice(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Annots [] >>")
    });
    let prev = if linked { format!(" /Prev {original}") } else { String::new() };
    let stream = file.len();
    if hybrid {
        write_xref_stream(&mut file, 9, &[Offset(stream)], " /Index [9 1]");
        let table = file.len();
        file.extend_from_slice(b"xref\n1 1\n");
        table_entry(&mut file, catalog);
        file.extend_from_slice(b"3 1\n");
        table_entry(&mut file, page);
        write_pdf(&mut file, format_args!("trailer\n<< /Size 11 /Root 1 0 R /XRefStm {stream}{prev} >>\n"));
        footer(&mut file, table);
    } else {
        write_xref_stream(&mut file, 9, &[Offset(catalog), Offset(page), Offset(stream)], &format!(" /Root 1 0 R /Index [1 1 3 1 9 1]{prev}"));
        footer(&mut file, stream);
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The serialiser the workspace had 111 copies of, kept here verbatim as the thing [`Pdf`] has
    /// to agree with. Migrating a crate to the builder must not change a single byte of its
    /// fixtures, or the test that fixture feeds silently starts testing something else.
    fn hand_rolled(version: &str, objs: &[Vec<u8>], trailer_extra: &str) -> Vec<u8> {
        let mut out = format!("%PDF-{version}\n").into_bytes();
        let mut offs = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offs.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let x = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offs {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R{trailer_extra} >>\nstartxref\n{x}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    fn sample_objects() -> Vec<Vec<u8>> {
        vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            stream_obj("", b"BT /F1 24 Tf 20 150 Td (Page 1) Tj ET"),
        ]
    }

    #[test]
    fn the_builder_is_byte_identical_to_the_serialiser_it_replaces() {
        let objs = sample_objects();
        for version in ["1.4", "1.7", "2.0"] {
            let built = Pdf::new().version(version).objs(objs.clone()).build();
            assert_eq!(built, hand_rolled(version, &objs, ""), "version {version}");
        }
        // ...including the trailer entries the copies varied on.
        let built = Pdf::new().objs(objs.clone()).trailer_entry("/Info 5 0 R").build();
        assert_eq!(built, hand_rolled("1.7", &objs, " /Info 5 0 R"));
    }

    /// Offsets must point at the `N 0 obj` that starts each object, counted from the file's first
    /// byte. A fixture whose table is wrong tests the repair path, not the path it meant to.
    #[test]
    fn every_offset_in_the_table_points_at_its_object() {
        let bytes = Pdf::new().objs(sample_objects()).build();
        let text = String::from_utf8_lossy(&bytes);
        let table = text.split("xref\n0 ").nth(1).expect("an xref table");
        let rows: Vec<&str> = table.lines().skip(1).take_while(|l| l.ends_with(" n ") || l.ends_with(" f ")).collect();
        assert_eq!(rows.len(), 5, "free entry plus four objects: {rows:?}");
        for (i, row) in rows.iter().enumerate().skip(1) {
            let offset: usize = row.split_whitespace().next().and_then(|n| n.parse().ok()).expect("an offset");
            let expected = format!("{i} 0 obj\n");
            assert!(bytes.get(offset..).is_some_and(|rest| rest.starts_with(expected.as_bytes())), "object {i} at {offset}");
        }
    }

    /// `/Size` is one more than the object count (object 0 is the free head), and `startxref`
    /// points at the table.
    #[test]
    fn the_trailer_agrees_with_the_body() {
        let bytes = Pdf::new().objs(sample_objects()).build();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Size 5"), "{text}");
        let startxref: usize = text.rsplit("startxref\n").next().and_then(|t| t.lines().next()).and_then(|n| n.parse().ok()).expect("startxref");
        assert!(bytes.get(startxref..).is_some_and(|rest| rest.starts_with(b"xref\n")), "startxref {startxref}");
    }

    #[test]
    fn stream_length_counts_the_data_not_the_keywords() {
        let obj = stream_obj("/Filter /FlateDecode", b"abc");
        assert_eq!(obj, b"<< /Filter /FlateDecode /Length 3 >>\nstream\nabc\nendstream".to_vec());
        // Binary data, including NUL and bytes that are not UTF-8, survives untouched.
        let data = [0u8, 0xFF, b'\n', 0x80];
        let obj = stream_obj("", data);
        assert!(obj.ends_with(b"stream\n\0\xff\n\x80\nendstream"), "{obj:?}");
        // An empty dict gives one space, not two.
        assert!(obj.starts_with(b"<< /Length 4 >>"), "{obj:?}");
        assert_eq!(stream_obj("  /Type /XObject  ", b""), stream_obj("/Type /XObject", b""));
    }

    /// An empty file is still a parseable shape rather than something that panics or truncates.
    #[test]
    fn a_file_with_no_objects_is_still_well_formed() {
        let bytes = Pdf::new().build();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.7\n"), "{text}");
        assert!(text.contains("xref\n0 1\n0000000000 65535 f \n"), "{text}");
        assert!(text.contains("/Size 1 /Root 1 0 R"), "{text}");
        assert!(text.ends_with("%%EOF\n"), "{text}");
    }

    #[test]
    fn next_obj_tracks_what_has_been_added() {
        let p = Pdf::new();
        assert_eq!(p.next_obj(), 1);
        let p = p.obj("<< >>").obj("<< >>");
        assert_eq!(p.next_obj(), 3);
        // Forward references are the reason this exists: the page can name a stream not yet added.
        let n = p.next_obj();
        let bytes = p.obj(format!("<< /Contents {n} 0 R >>")).build();
        assert!(String::from_utf8_lossy(&bytes).contains("/Contents 3 0 R"));
    }

    /// Hostile and awkward object bodies must not panic or corrupt the offsets.
    #[test]
    fn odd_object_bodies_keep_the_table_honest() {
        let bodies: Vec<Vec<u8>> = vec![Vec::new(), b"\n".to_vec(), vec![0u8; 1024], "<< /T (\u{1F4A5}) >>".as_bytes().to_vec(), b"endobj".to_vec()];
        let bytes = Pdf::new().objs(bodies.clone()).build();
        assert_eq!(bytes, hand_rolled("1.7", &bodies, ""));
        // The offsets still land on their objects even when a body contains `endobj` itself.
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Size 6"), "{text}");
    }
}
