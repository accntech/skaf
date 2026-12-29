//! Update catalog settings and embedded font objects on PDF bytes produced by the writer.

use crate::{FaceRef, PdfError};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{Read, Write},
    ops::Range,
};
use write_fonts::{
    FontBuilder,
    read::{FontRef, TableProvider},
    types::{NameId, Tag},
};

const XREF_ENTRY: usize = 20;
const LAST_CLASSIC_OFFSET: u64 = 9_999_999_999;

pub(crate) fn apply<'a>(
    mut bytes: Vec<u8>,
    display_title: bool,
    word_line_metrics: bool,
    faces: impl Iterator<Item = &'a FaceRef> + Clone,
) -> Result<Vec<u8>, PdfError> {
    let restricted = fonts_with_permissions(faces).ok_or_else(font_permissions_error)?;
    let update_font_objects = word_line_metrics || !restricted.is_empty();
    let font_update_error = || {
        if restricted.is_empty() {
            PdfError::Write("Could not read the font descriptors in the exported PDF".into())
        } else {
            font_permissions_error()
        }
    };
    let Some(document) = Catalog::read(&bytes) else {
        return if update_font_objects { Err(font_update_error()) } else { Ok(bytes) };
    };
    let proof = proof_property(&bytes, &document);
    let mut objects = BTreeMap::new();
    if display_title && document.properties.values[0].is_none() {
        let mut body = b"<<".to_vec();
        body.extend_from_slice(document.properties.body);
        body.extend_from_slice(b"\n/ViewerPreferences << /DisplayDocTitle true >>\n>>");
        objects.insert(document.root, body);
    }
    if update_font_objects {
        update_fonts(&bytes, &document, &restricted, word_line_metrics, &mut objects).ok_or_else(font_update_error)?;
    }
    let update = if objects.is_empty() {
        None
    } else {
        Some(revision(&bytes, &document, objects).ok_or(PdfError::Write("PDF exceeds the cross-reference offset limit"))?)
    };
    if let Some(proof) = proof {
        // An absent rendition class means the default rendition. Use XML
        // whitespace to keep the stream length and object offsets stable.
        bytes[proof].fill(b' ');
    }
    if let Some(update) = update {
        bytes.extend(update);
    }
    Ok(bytes)
}

fn revision(pdf: &[u8], document: &Catalog<'_>, objects: BTreeMap<ObjectRef, Vec<u8>>) -> Option<Vec<u8>> {
    let mut update = Vec::new();
    let mut locations = Vec::with_capacity(objects.len());
    for ((id, generation), body) in objects {
        let offset = pdf.len().checked_add(update.len())?.checked_add(1)?;
        locations.push((id, generation, offset));
        write!(update, "\n{id} {generation} obj\n").ok()?;
        update.extend_from_slice(&body);
        update.extend_from_slice(b"\nendobj\n");
    }
    let next = pdf.len().checked_add(update.len())?;
    if u64::try_from(next).ok()? > LAST_CLASSIC_OFFSET {
        return None;
    }
    update.extend_from_slice(b"xref\n");
    for (id, generation, offset) in locations {
        write!(update, "{id} 1\n{offset:010} {generation:05} n \n").ok()?;
    }
    update.extend_from_slice(b"trailer\n<<");
    update.extend_from_slice(document.trailer.body);
    let previous = document.previous;
    write!(update, "\n/Prev {previous}\n>>\nstartxref\n{next}\n%%EOF\n").ok()?;
    Some(update)
}

const OS2: Tag = Tag::new(b"OS/2");
const FONT_LIMIT: usize = 64 << 20;
const FONT_TOTAL: usize = 128 << 20;
// The largest standardized OS/2 table is 100 bytes. Allow additional
// vendor fields while capping a table's contribution to every subset.
const MAX_OS2_BYTES: usize = 4096;
const MAX_PS_BYTES: usize = 109;
const MAX_SUBSET_TABLES: usize = 128;

fn font_permissions_error() -> PdfError {
    PdfError::Write("Could not retain the embedding permissions of an exported TrueType font".into())
}

fn fonts_with_permissions<'a>(faces: impl Iterator<Item = &'a FaceRef> + Clone) -> Option<HashMap<Vec<u8>, Option<&'a [u8]>>> {
    let read = |face: &'a FaceRef| FontRef::from_index(face.data(), face.index()).ok().filter(|font| font.glyf().is_ok());
    let permissions = |font: &FontRef<'a>| {
        font.data_for_tag(OS2).map(|table| table.as_bytes()).filter(|bytes| bytes.get(8..10).is_some_and(|bytes| bytes != [0, 0]))
    };
    if !faces.clone().filter_map(read).any(|font| permissions(&font).is_some()) {
        return Some(HashMap::new());
    }
    let mut by_name = HashMap::new();
    for font in faces.filter_map(read) {
        let permission = permissions(&font);
        if permission.is_some_and(|bytes| bytes.len() > MAX_OS2_BYTES) {
            return None;
        }
        let name = font
            .name()
            .ok()
            .and_then(|names| {
                names.name_record().iter().find_map(|record| {
                    (record.name_id() == NameId::POSTSCRIPT_NAME)
                        .then(|| record.string(names.string_data()).ok().map(|s| bounded_font_name(s.chars())))
                        .flatten()
                })
            })
            .unwrap_or_else(|| b"unknown".to_vec());
        let state = by_name.entry(name).or_insert((permission, false));
        if state.0 != permission {
            state.1 = true;
            state.0 = state.0.or(permission);
        }
    }
    Some(by_name.into_iter().filter_map(|(name, (permission, conflict))| permission.map(|bytes| (name, (!conflict).then_some(bytes)))).collect())
}

fn bounded_font_name(chars: impl Iterator<Item = char>) -> Vec<u8> {
    // Use the writer's byte limit, accounting for the subset prefix and
    // encoding suffix of a PDF name. Work directly from the name record.
    let mut bytes = Vec::with_capacity(MAX_PS_BYTES);
    for ch in chars {
        let mut buffer = [0; 4];
        let encoded = ch.encode_utf8(&mut buffer).as_bytes();
        let room = MAX_PS_BYTES - bytes.len();
        bytes.extend_from_slice(&encoded[..encoded.len().min(room)]);
        if bytes.len() == MAX_PS_BYTES {
            break;
        }
    }
    bytes
}

struct FontUpdate<'a> {
    permissions: Option<&'a [u8]>,
    metrics: Option<(i32, i32)>,
}

fn update_fonts(
    pdf: &[u8],
    document: &Catalog<'_>,
    restricted: &HashMap<Vec<u8>, Option<&[u8]>>,
    word_line_metrics: bool,
    objects: &mut BTreeMap<ObjectRef, Vec<u8>>,
) -> Option<()> {
    let mut quota = FONT_TOTAL;
    let mut sections = document.sections;
    let mut assignments: HashMap<ObjectRef, FontUpdate<'_>> = HashMap::new();
    let mut matched = HashSet::new();
    while let Some((first, records)) = sections.xref_section()? {
        for (index, record) in records.as_chunks::<XREF_ENTRY>().0.iter().enumerate() {
            if record.get(16..18) != Some(b" n") {
                continue;
            }
            let offset = unsigned(&record[..10])?;
            let mut dictionary = Cursor::new(pdf.get(offset..document.previous)?);
            if dictionary.number()? != first + index || dictionary.number()? != unsigned(&record[11..16])? {
                return None;
            }
            dictionary.expect(b"obj")?;
            let mut prefix = dictionary;
            if prefix.expect(b"<<").is_none() || prefix.expect(b"/Type").is_none() {
                continue;
            }
            let kind = prefix.token()?;
            if kind == b"/Font" && !restricted.is_empty() {
                // Type 3 resources draw glyphs as graphics and do not
                // include an OpenType program to restore.
                if prefix.expect(b"/Subtype").is_none() || prefix.expect(b"/Type3").is_none() {
                    continue;
                }
                let font = Dictionary::read(&mut dictionary, &[b"Name"])?;
                if let Some(name) = font.values[0].and_then(|value| value.strip_prefix(b"/")).and_then(pdf_font_name)
                    && let Some((original, _)) = restricted.get_key_value(&name[..MAX_PS_BYTES.min(name.len())])
                {
                    matched.insert(original.as_slice());
                }
                continue;
            }
            if kind != b"/FontDescriptor" {
                continue;
            }
            let descriptor = Dictionary::read(&mut dictionary, &[b"FontName", b"FontFile2", b"Ascent", b"Descent"])?;
            let Some(stream_ref) = descriptor.values[1] else { continue };
            let stream = reference(stream_ref)?;
            let permissions = if restricted.is_empty() {
                None
            } else {
                let name = descriptor.values[0].and_then(subset_name)?;
                match restricted.get_key_value(&name) {
                    Some((original, Some(table))) => {
                        matched.insert(original.as_slice());
                        Some(*table)
                    }
                    Some((_, None)) => return None,
                    None => None,
                }
            };
            // A stream shared by descriptors must carry the same rights.
            // Check every reference before allowing its bytes to be reused.
            let metrics = if let Some(prior) = assignments.get(&stream) {
                if prior.permissions != permissions {
                    return None;
                }
                prior.metrics
            } else {
                let update = update_subset(pdf, document, stream, permissions, word_line_metrics, &mut quota, objects)?;
                let metrics = update.metrics;
                assignments.insert(stream, update);
                metrics
            };
            if let Some((ascent, descent)) = metrics
                && let Some(body) = descriptor_metrics(&descriptor, ascent, descent)
            {
                let generation = unsigned(&record[11..16])?;
                objects.insert((first + index, generation), body);
            }
        }
    }
    (matched.len() == restricted.len()).then_some(())
}

fn update_subset<'a>(
    pdf: &[u8],
    document: &Catalog<'_>,
    stream: ObjectRef,
    permissions: Option<&'a [u8]>,
    word_line_metrics: bool,
    permission_quota: &mut usize,
    objects: &mut BTreeMap<ObjectRef, Vec<u8>>,
) -> Option<FontUpdate<'a>> {
    let mut update = FontUpdate { permissions, metrics: None };
    if !word_line_metrics && permissions.is_none() {
        return Some(update);
    }
    let limit = permissions.map_or(FONT_LIMIT, |_| FONT_LIMIT.min(*permission_quota));
    let Some(decoded) = document.object(pdf, stream).and_then(|input| decode_subset(input, limit)) else {
        return permissions.is_none().then_some(update);
    };
    let Ok(font) = FontRef::new(&decoded) else {
        return permissions.is_none().then_some(update);
    };
    if word_line_metrics {
        update.metrics = horizontal_metrics(&font);
    }
    if let Some(table) = permissions {
        *permission_quota = permission_quota.checked_sub(decoded.len())?;
        if let Some(existing) = font.data_for_tag(OS2) {
            return (existing.as_bytes() == table).then_some(update);
        }
        let rebuilt = subset_with_permissions(font, table, *permission_quota)?;
        *permission_quota = permission_quota.checked_sub(rebuilt.len())?;
        objects.insert(stream, encode_subset(&rebuilt)?);
    }
    Some(update)
}

fn decode_subset(mut input: Cursor<'_>, limit: usize) -> Option<Vec<u8>> {
    let header = Dictionary::read(&mut input, &[b"Length", b"Filter"])?;
    let length = unsigned(header.values[0]?)?;
    let packed = input.stream()?.get(..length)?;
    if packed.len() > limit {
        return None;
    }
    match header.values[1] {
        None => Some(packed.to_vec()),
        Some(b"/FlateDecode") => {
            let mut result = Vec::new();
            flate2::read::ZlibDecoder::new(packed).take(limit as u64 + 1).read_to_end(&mut result).ok()?;
            (result.len() <= limit).then_some(result)
        }
        _ => None,
    }
}

fn subset_with_permissions(font: FontRef<'_>, table: &[u8], quota: usize) -> Option<Vec<u8>> {
    let size = subset_size(&font, table.len())?;
    if size > FONT_LIMIT || size > quota {
        return None;
    }
    // FontBuilder copies each table, even when directory entries overlap.
    let rebuilt = FontBuilder::new().add_raw(OS2, table).copy_missing_tables(font).build();
    (rebuilt.len() <= size).then_some(rebuilt)
}

fn encode_subset(decoded: &[u8]) -> Option<Vec<u8>> {
    let mut output = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    output.write_all(decoded).ok()?;
    let packed = output.finish().ok()?;
    let mut body = format!("<< /Length {} /Length1 {} /Filter /FlateDecode >>\nstream\n", packed.len(), decoded.len()).into_bytes();
    body.extend_from_slice(&packed);
    body.extend_from_slice(b"\nendstream");
    Some(body)
}

fn horizontal_metrics(font: &FontRef<'_>) -> Option<(i32, i32)> {
    // Use the emitted subset, including any instance metrics frozen by the subsetter.
    let units = font.head().ok()?.units_per_em();
    if !(16..=16384).contains(&units) {
        return None;
    }
    let hhea = font.hhea().ok()?;
    let scale = |value: i16| (f64::from(value) * 1000.0 / f64::from(units)).round() as i32;
    let ascent = scale(hhea.ascender().to_i16());
    let descent = scale(hhea.descender().to_i16());
    (ascent > 0 && descent <= 0).then_some((ascent, descent))
}

fn descriptor_metrics(descriptor: &Dictionary<'_, 4>, ascent: i32, descent: i32) -> Option<Vec<u8>> {
    let mut replacements =
        [(descriptor.body.subslice_range(descriptor.values[2]?)?, ascent), (descriptor.body.subslice_range(descriptor.values[3]?)?, descent)];
    replacements.sort_unstable_by_key(|(range, _)| range.start);
    let mut body = b"<<".to_vec();
    let mut start = 0;
    for (range, value) in replacements {
        body.extend_from_slice(descriptor.body.get(start..range.start)?);
        write!(body, "{value}").ok()?;
        start = range.end;
    }
    body.extend_from_slice(descriptor.body.get(start..)?);
    body.extend_from_slice(b"\n>>");
    Some(body)
}

fn subset_size(font: &FontRef<'_>, os2_bytes: usize) -> Option<usize> {
    if os2_bytes > MAX_OS2_BYTES {
        return None;
    }
    let records = font.table_directory().table_records();
    if records.len() > MAX_SUBSET_TABLES {
        return None;
    }
    let mut size = 12 + 16 * (records.len() + 1) + os2_bytes.next_multiple_of(4);
    for record in records.iter().filter(|record| record.tag() != OS2) {
        let data = font.data_for_tag(record.tag())?;
        size = size.checked_add(data.as_bytes().len().checked_next_multiple_of(4)?)?;
    }
    Some(size)
}

fn subset_name(name: &[u8]) -> Option<Vec<u8>> {
    let prefix = name.strip_prefix(b"/")?;
    let (subset, encoded) = prefix.split_at_checked(7)?;
    if subset[6] != b'+' || !subset[..6].iter().all(u8::is_ascii_uppercase) {
        return None;
    }
    let name = pdf_font_name(encoded)?;
    (name.len() <= MAX_PS_BYTES).then_some(name)
}

fn pdf_font_name(encoded: &[u8]) -> Option<Vec<u8>> {
    const MAX_PDF_NAME_BYTES: usize = 127;
    if encoded.len() > MAX_PDF_NAME_BYTES * 3 {
        return None;
    }
    let mut out = Vec::with_capacity(encoded.len().min(MAX_PDF_NAME_BYTES));
    let mut input = encoded.iter().copied();
    while let Some(byte) = input.next() {
        if out.len() == MAX_PDF_NAME_BYTES {
            return None;
        }
        if byte == b'#' {
            let first = char::from(input.next()?).to_digit(16)?;
            let last = char::from(input.next()?).to_digit(16)?;
            out.push(((first << 4) + last) as u8);
        } else {
            out.push(byte);
        }
    }
    Some(out)
}

fn proof_property<'a>(pdf: &'a [u8], document: &Catalog<'a>) -> Option<Range<usize>> {
    const PROOF: &[u8] = b"<xmpMM:RenditionClass>proof</xmpMM:RenditionClass>";
    let (id, generation) = reference(document.properties.values[1]?)?;
    let mut cursor = document.object(pdf, (id, generation))?;
    let dict = Dictionary::read(&mut cursor, &[b"Type", b"Subtype", b"Length", b"Filter"])?;
    if dict.values[0] != Some(b"/Metadata") || dict.values[1] != Some(b"/XML") || dict.values[3].is_some() {
        return None;
    }
    let length = unsigned(dict.values[2]?)?;
    let body = cursor.stream()?;
    let packet = body.get(..length)?;
    if !packet.starts_with(b"<?xpacket ") {
        return None;
    }
    let start = document.previous.checked_sub(body.len())? + packet.windows(PROOF.len()).position(|p| p == PROOF)?;
    Some(start..start + PROOF.len())
}

type ObjectRef = (usize, usize);

struct Catalog<'a> {
    root: ObjectRef,
    previous: usize,
    sections: Cursor<'a>,
    trailer: Dictionary<'a, 4>,
    properties: Dictionary<'a, 2>,
}

impl<'a> Catalog<'a> {
    fn read(pdf: &'a [u8]) -> Option<Self> {
        if !pdf.starts_with(b"%PDF-") {
            return None;
        }
        let eof = pdf.trim_ascii_end().strip_suffix(b"%%EOF")?;
        let tail_start = eof.len().saturating_sub(1024);
        let tail = &eof[tail_start..];
        let marker = tail.windows(9).rposition(|window| window == b"startxref")?;
        let marker_at = tail_start + marker;
        let mut footer = Cursor::new(eof.get(marker_at + 9..)?);
        let previous = footer.number()?;
        if !footer.remaining().trim_ascii().is_empty() || previous >= marker_at {
            return None;
        }

        let mut table = Cursor::new(pdf.get(previous..marker_at)?);
        table.expect(b"xref")?;
        let sections = table;
        table.read_xref(None)?;

        let trailer = Dictionary::read(&mut table, &[b"Root", b"Prev", b"XRefStm", b"Encrypt"])?;
        if !table.remaining().trim_ascii().is_empty() || trailer.values[1..].iter().any(Option::is_some) {
            return None;
        }
        let root = reference(trailer.values[0]?)?;
        let mut object = read_object(pdf, sections, previous, root)?;
        let properties = Dictionary::read(&mut object, &[b"ViewerPreferences", b"Metadata"])?;
        object.expect(b"endobj")?;
        Some(Self { root, previous, sections, trailer, properties })
    }

    fn object(&self, pdf: &'a [u8], reference: ObjectRef) -> Option<Cursor<'a>> {
        read_object(pdf, self.sections, self.previous, reference)
    }
}

fn reference(bytes: &[u8]) -> Option<ObjectRef> {
    let mut tokens = Cursor::new(bytes);
    let object = tokens.number()?;
    let generation = tokens.number()?;
    tokens.expect(b"R")?;
    (generation <= u16::MAX.into() && object != 0).then_some((object, generation))
}

fn read_object<'a>(pdf: &'a [u8], mut sections: Cursor<'a>, previous: usize, (object, generation): ObjectRef) -> Option<Cursor<'a>> {
    let record = sections.read_xref(Some(object))??;
    if record.get(10) != Some(&b' ') || record.get(16..18) != Some(b" n") {
        return None;
    }
    let offset = unsigned(&record[..10])?;
    if offset >= previous || unsigned(&record[11..16])? != generation {
        return None;
    }
    let mut tokens = Cursor::new(pdf.get(offset..previous)?);
    if tokens.number()? != object || tokens.number()? != generation {
        return None;
    }
    tokens.expect(b"obj")?;
    Some(tokens)
}

struct Dictionary<'a, const N: usize> {
    body: &'a [u8],
    values: [Option<&'a [u8]>; N],
}

impl<'a, const N: usize> Dictionary<'a, N> {
    fn read(cursor: &mut Cursor<'a>, names: &[&[u8]; N]) -> Option<Self> {
        cursor.expect(b"<<")?;
        let dictionary = cursor.remaining();
        let mut values = [None; N];
        loop {
            cursor.skip_ignored();
            let end_of_body = *cursor;
            let token = cursor.token()?;
            if token == b">>" {
                return Some(Self { body: end_of_body.consumed_from(dictionary)?, values });
            }
            let key = token.strip_prefix(b"/")?;
            let value = cursor.value()?;
            if let Some(index) = names.iter().position(|name| pdf_name_matches(key, name))
                && values[index].replace(value).is_some()
            {
                return None;
            }
        }
    }
}

#[derive(Copy, Clone)]
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    fn remaining(self) -> &'a [u8] {
        self.0
    }

    fn take(&mut self, width: usize) -> Option<&'a [u8]> {
        let (prefix, suffix) = self.0.split_at_checked(width)?;
        self.0 = suffix;
        Some(prefix)
    }

    // Each checkpoint is a suffix of the original input retained before parsing.
    fn consumed_from(self, checkpoint: &'a [u8]) -> Option<&'a [u8]> {
        let width = checkpoint.len().checked_sub(self.0.len())?;
        checkpoint.get(..width)
    }

    /// Read section headers and skip records in place. The first pass finds the trailer.
    /// Once its root reference is known, the second pass locates just that record.
    fn read_xref(&mut self, object: Option<usize>) -> Option<Option<&'a [u8]>> {
        let mut found = None;
        while let Some((first, records)) = self.xref_section()? {
            let last = first.checked_add(records.len() / XREF_ENTRY)?;
            if let Some(id) = object.filter(|id| (first..last).contains(id)) {
                let start = (id - first) * XREF_ENTRY;
                if found.replace(records.get(start..start + XREF_ENTRY)?).is_some() {
                    return None;
                }
            }
        }
        Some(found)
    }

    fn xref_section(&mut self) -> Option<Option<(usize, &'a [u8])>> {
        let token = self.token()?;
        if token == b"trailer" {
            return Some(None);
        }
        let start = unsigned(token)?;
        let count = self.number()?;
        start.checked_add(count)?;
        self.skip_ignored();
        let records = self.take(count.checked_mul(XREF_ENTRY)?)?;
        Some(Some((start, records)))
    }

    fn stream(&mut self) -> Option<&'a [u8]> {
        self.expect(b"stream")?;
        self.remaining().strip_prefix(b"\r\n").or_else(|| self.remaining().strip_prefix(b"\n"))
    }

    fn skip_ignored(&mut self) {
        loop {
            while let [b' ' | b'\n' | b'\r' | b'\t' | 0x0c | 0, tail @ ..] = self.0 {
                self.0 = tail;
            }
            if self.0.first() != Some(&b'%') {
                return;
            }
            match self.0.iter().position(|b| matches!(b, b'\r' | b'\n')) {
                Some(newline) => self.0 = &self.0[newline..],
                None => {
                    self.0 = &[];
                    return;
                }
            }
        }
    }

    fn expect(&mut self, expected: &[u8]) -> Option<()> {
        (self.token()? == expected).then_some(())
    }

    fn number(&mut self) -> Option<usize> {
        unsigned(self.token()?)
    }

    fn token(&mut self) -> Option<&'a [u8]> {
        self.skip_ignored();
        let rest = self.remaining();
        let delimit =
            |&b: &u8| matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%' | 0 | 0x0c | b'\t' | b'\r' | b'\n' | b' ');
        let len = match rest {
            [b'<', b'<', ..] | [b'>', b'>', ..] => 2,
            [b'<', content @ ..] => 2 + content.iter().position(|&b| b == b'>')?,
            [b'(', content @ ..] => {
                let mut depth = 1usize;
                let mut chars = content.iter().enumerate();
                loop {
                    let (i, byte) = chars.next()?;
                    match byte {
                        b'\\' => {
                            chars.next()?;
                        }
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                break i + 2;
                            }
                        }
                        _ => {}
                    }
                }
            }
            [b'/', content @ ..] => 1 + content.iter().position(delimit).unwrap_or(content.len()),
            [first, ..] if delimit(first) => 1,
            [_, ..] => rest.iter().position(delimit).unwrap_or(rest.len()),
            [] => return None,
        };
        self.take(len)
    }

    fn value(&mut self) -> Option<&'a [u8]> {
        self.skip_ignored();
        let checkpoint = self.remaining();
        let first = self.token()?;
        match first {
            b"<<" | b"[" => {
                // Bound container nesting and use an iterative scan. A token can include a whole
                // string, so delimiters inside strings never affect this stack.
                let mut containers = [false; 64];
                containers[0] = first == b"<<";
                let mut depth = 1;
                while depth != 0 {
                    let token = self.token()?;
                    match token {
                        b"<<" | b"[" => {
                            *containers.get_mut(depth)? = token == b"<<";
                            depth += 1;
                        }
                        b">>" | b"]" => {
                            depth -= 1;
                            if containers[depth] != (token == b">>") {
                                return None;
                            }
                        }
                        _ => {}
                    }
                }
            }
            b">>" | b"]" => return None,
            _ if unsigned(first).is_some() => {
                let mut lookahead = *self;
                if lookahead.number().is_some() && lookahead.expect(b"R").is_some() {
                    *self = lookahead;
                }
            }
            _ => {}
        }
        self.consumed_from(checkpoint)
    }
}

fn pdf_name_matches(mut encoded: &[u8], decoded: &[u8]) -> bool {
    for &want in decoded {
        match encoded {
            [b'#', high, low, rest @ ..] => {
                let hex = |b: u8| char::from(b).to_digit(16);
                if !hex(*high).zip(hex(*low)).is_some_and(|(hi, lo)| hi * 16 + lo == u32::from(want)) {
                    return false;
                }
                encoded = rest;
            }
            [byte, rest @ ..] if *byte == want => encoded = rest,
            _ => return false,
        }
    }
    encoded.is_empty()
}

fn unsigned(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() || bytes.len() > 10 {
        return None;
    }
    bytes.iter().try_fold(0usize, |n, &b| {
        if !b.is_ascii_digit() {
            return None;
        }
        n.checked_mul(10)?.checked_add(usize::from(b - b'0'))
    })
}

#[cfg(test)]
mod font_tests {
    use super::*;
    use hayro_syntax::object::{Array, Dict, Stream};
    use krilla::{
        geom::{Point, Size},
        page::PageSettings,
        text::{Font, GlyphId, KrillaGlyph},
    };

    #[test]
    fn preview_print_permission_survives_in_the_embedded_font_subset() {
        let db = font_store::FontDb::with_font_dirs(Vec::new());
        let font = db.face("Source Sans 3", "Regular");
        let source = FontRef::from_index(font.data(), font.index()).unwrap();
        let mut rules = source.data_for_tag(OS2).unwrap().as_bytes().to_vec();
        rules[8..10].copy_from_slice(&4_u16.to_be_bytes());
        // Make the OS/2 metrics deliberately different from the horizontal header.
        rules[68..70].copy_from_slice(&420_i16.to_be_bytes());
        rules[70..72].copy_from_slice(&(-120_i16).to_be_bytes());

        // Rename the fixture so the catalog selects this face rather than its
        // unchanged counterpart. The source fixture remains unmodified.
        let mut names = source.data_for_tag(Tag::new(b"name")).unwrap().as_bytes().to_vec();
        let original = "Source Sans 3".encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
        let unique_name = "Permit Sans 3".encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
        let mut start = 0;
        while let Some(found) = names[start..].windows(original.len()).position(|run| run == original) {
            let at = start + found;
            names[at..at + original.len()].copy_from_slice(&unique_name);
            start = at + original.len();
        }
        let font_bytes = FontBuilder::new().add_raw(OS2, rules.as_slice()).add_raw(Tag::new(b"name"), names).copy_missing_tables(source).build();
        assert!(db.add_font(font_bytes.clone()) > 0);
        let face = FaceRef::of(&db.face("Permit Sans 3", "Regular"));
        assert_eq!(face.family, "Permit Sans 3");
        let gid = GlyphId::new(face.glyph_for('A'));
        let backend = Font::new(font_bytes.into(), 0).unwrap();

        // Krilla emits a Flate-compressed FontFile2 independently of the
        // content stream's compression setting.
        let mut pdf = krilla::Document::new();
        let mut page = pdf.start_page_with(PageSettings::new(Size::from_wh(100.0, 100.0).unwrap()));
        let mut surface = page.surface();
        let glyph = KrillaGlyph::new(gid, 0.5, 0.0, 0.0, 0.0, 0..1, None);
        surface.draw_glyphs(Point::from_xy(10.0, 20.0), &[glyph], backend, "A", 10.0, false);
        surface.finish();
        page.finish();
        let pdf_bytes = pdf.finish().unwrap();
        assert_eq!(fonts_with_permissions(std::iter::once(&face)).unwrap().len(), 1);

        // Both source faces have the same PostScript name. The PDF carries
        // that name and its subset prefix, with no source face identifier.
        // Keep the permission-bearing file from being published under
        // the wrong license in this ambiguous case.
        let unrestricted = FaceRef::of(&font);
        assert!(matches!(
            apply(pdf_bytes.clone(), true, false, [&face, &unrestricted].into_iter()),
            Err(PdfError::Write(reason)) if reason.contains("embedding permissions")
        ));

        let mut unmatched = pdf_bytes.clone();
        let marker = b"/FontName/";
        let start = unmatched.windows(marker.len()).position(|bytes| bytes == marker).unwrap() + marker.len();
        let prefix = &mut unmatched[start..start + 8];
        assert_eq!(prefix[6], b'+');
        prefix[7] = b'~';
        assert!(matches!(
            apply(unmatched, true, false, std::iter::once(&face)),
            Err(PdfError::Write(reason)) if reason.contains("embedding permissions")
        ));

        for word_line_metrics in [false, true] {
            let pdf_bytes = apply(pdf_bytes.clone(), true, word_line_metrics, std::iter::once(&face)).unwrap();
            let parsed = hayro_syntax::Pdf::new(pdf_bytes).unwrap();
            let fonts = &parsed.pages()[0].resources().fonts;
            let key = fonts.entries().next().unwrap().0;
            let font = fonts.get::<Dict>(key.as_ref()).unwrap();
            let descendants = font.get::<Array>(b"DescendantFonts").unwrap();
            let descriptor = descendants.iter::<Dict>().next().unwrap().get::<Dict>(b"FontDescriptor").unwrap();
            let program = descriptor.get::<Stream>(b"FontFile2").unwrap().decoded().unwrap();
            let subset = FontRef::new(&program).unwrap();
            assert_eq!(subset.data_for_tag(OS2).unwrap().as_bytes(), rules);
            let horizontal = horizontal_metrics(&subset).unwrap();
            let unit = 1000.0 / f32::from(subset.head().unwrap().units_per_em());
            let typographic = (420.0 * unit, -120.0 * unit);
            let (ascent, descent) = if word_line_metrics { (horizontal.0 as f32, horizontal.1 as f32) } else { typographic };
            assert_ne!((horizontal.0 as f32, horizontal.1 as f32), typographic);
            assert_eq!(descriptor.get::<f32>(b"Ascent"), Some(ascent));
            assert_eq!(descriptor.get::<f32>(b"Descent"), Some(descent));
        }
    }

    #[test]
    fn subset_preflight_charges_overlapping_tables_and_rejects_large_source_tables() {
        let mut tables =
            FontBuilder::new().add_raw(Tag::new(b"test"), b"table123".as_slice()).add_raw(Tag::new(b"more"), b"table456".as_slice()).build();
        // Give the second table the same data offset as the first one.
        // The builder will write a separate copy for each directory entry.
        let offset = tables[20..24].to_vec();
        tables[36..40].copy_from_slice(&offset);
        let font = FontRef::new(&tables).unwrap();
        assert_eq!(subset_size(&font, 100), Some(176));
        assert_eq!(subset_size(&font, MAX_OS2_BYTES + 1), None);
    }

    #[test]
    fn font_name_decoders_enforce_both_source_and_pdf_byte_limits() {
        let short = "A".repeat(MAX_PS_BYTES);
        assert_eq!(bounded_font_name(short.chars().chain(std::iter::repeat('A'))), short.as_bytes());
        assert_eq!(subset_name(b"/ABCDEF+N#23ame"), Some(b"N#ame".to_vec()));
        assert_eq!(subset_name(format!("/ABCDEF+{short}x").as_bytes()), None);
    }
}
