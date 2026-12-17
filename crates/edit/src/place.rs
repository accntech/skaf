use super::marks::{MarkKind, matrix_number};
use super::{Dict, Document, EditError, ObjRef, Object, Stream};

pub(crate) fn page_list(doc: &Document) -> Vec<baya_pdf_model::Page> {
    baya_pdf_model::pages(doc)
}

pub(crate) fn check(pages: &[usize], count: usize) -> Result<(), EditError> {
    match pages.iter().find(|p| **p >= count) {
        Some(p) => Err(EditError::NoSuchPage(*p)),
        None => Ok(()),
    }
}

/// The page's `/Contents` as a list of stream references (inline content is promoted).
pub(crate) fn contents(doc: &mut Document, page: &baya_pdf_model::Page) -> Result<Vec<Object>, EditError> {
    let current = doc.get(page.obj);
    let Some(item) = current.as_dict().and_then(|dict| dict.get(b"Contents")) else {
        return Ok(Vec::new());
    };
    match item {
        Object::Array(items) => Ok(items.clone()),
        Object::Ref(reference) => {
            let referenced = doc.get(*reference);
            Ok(referenced.as_array().cloned().unwrap_or_else(|| vec![Object::Ref(*reference)]))
        }
        other => Ok(vec![Object::Ref(doc.add(other.clone()))]),
    }
}

/// Add Baya PDF's standard resources requested by the mark body.
pub(crate) fn add_resources(doc: &mut Document, page: &baya_pdf_model::Page, opacity: Option<f64>, content: Option<&[u8]>) -> Result<(), EditError> {
    let mut faces = vec![(b"PCHelv".to_vec(), "Helvetica")];
    if let Some(content) = content {
        for (resource, base) in [(b"PCTimes".as_slice(), "Times-Roman"), (b"PCCour", "Courier")] {
            if content.windows(resource.len() + 1).any(|window| window.strip_prefix(b"/") == Some(resource)) {
                faces.push((resource.to_vec(), base));
            }
        }
    }
    add_page_resources(doc, page, opacity, &faces)
}

/// The effective font dictionary, which can be inherited.
pub(crate) fn page_fonts(doc: &Document, page: &baya_pdf_model::Page) -> Dict {
    let resources = page.dict.get(b"Resources").map(|raw| doc.resolve(raw));
    resources.as_deref().and_then(Object::as_dict).map_or_else(Dict::new, |resources| copied_dict(doc, resources, b"Font"))
}

/// Choose a free name or one already occupied by exactly the required standard font.
pub(crate) fn free_font_name(doc: &Document, fonts: &Dict, preferred: &str, base: &str) -> String {
    let template = standard_font(base);
    let mut candidates = std::iter::once(preferred.to_owned()).chain((1..=fonts.len().saturating_add(1)).map(|n| format!("{preferred}_{n}")));
    candidates
        .find(|name| {
            fonts.get(name.as_bytes()).is_none_or(|raw| doc.resolve(raw).as_dict().is_some_and(|actual| same_standard_font(actual, &template)))
        })
        .unwrap_or_else(|| preferred.to_owned())
}

fn same_standard_font(actual: &Dict, template: &Dict) -> bool {
    actual.len() == template.len() && template.iter().all(|(key, expected)| actual.get(key) == Some(expected))
}

pub(crate) fn standard_font(base: &str) -> Dict {
    [(b"Type".as_slice(), "Font"), (b"Subtype", "Type1"), (b"BaseFont", base), (b"Encoding", "WinAnsiEncoding")]
        .into_iter()
        .map(|(key, value)| (key.to_vec(), Object::name(value)))
        .collect()
}

pub(crate) fn copied_dict(doc: &Document, parent: &Dict, key: &[u8]) -> Dict {
    let Some(raw) = parent.get(key) else { return Dict::new() };
    let resolved = raw.as_ref().map(|_| doc.resolve(raw));
    resolved.as_deref().unwrap_or(raw).as_dict().cloned().unwrap_or_default()
}

pub(crate) fn edit_resources(doc: &mut Document, page: &baya_pdf_model::Page, edit: impl FnOnce(&Document, &mut Dict)) -> Result<(), EditError> {
    let mut resources = copied_dict(doc, &page.dict, b"Resources");
    edit(doc, &mut resources);
    doc.update_dict(page.obj, |dict| dict.set(b"Resources".to_vec(), Object::Dict(resources)))?;
    Ok(())
}

/// Add `fonts` to a copy of the page's resources.
pub(crate) fn add_page_fonts(doc: &mut Document, page: &baya_pdf_model::Page, fonts: &Dict) -> Result<(), EditError> {
    edit_resources(doc, page, |doc, resources| {
        let mut entries = copied_dict(doc, resources, b"Font");
        for (name, font) in fonts.iter() {
            entries.set(name.clone(), font.clone());
        }
        resources.set(b"Font".to_vec(), Object::Dict(entries));
    })
}

/// Add known faces and an optional opacity state.
pub(crate) fn add_page_resources(
    doc: &mut Document,
    page: &baya_pdf_model::Page,
    opacity: Option<f64>,
    faces: &[(Vec<u8>, &str)],
) -> Result<(), EditError> {
    edit_resources(doc, page, |doc, resources| {
        let mut fonts = copied_dict(doc, resources, b"Font");
        for (name, base) in faces {
            fonts.set(name.clone(), Object::Dict(standard_font(base)));
        }
        resources.set(b"Font".to_vec(), Object::Dict(fonts));
        if let Some(alpha) = opacity {
            let mut states = copied_dict(doc, resources, b"ExtGState");
            let entry = [(b"Type".as_slice(), Object::name("ExtGState")), (b"CA", Object::Real(alpha)), (b"ca", Object::Real(alpha))]
                .into_iter()
                .map(|(key, value)| (key.to_vec(), value))
                .collect::<Dict>();
            let name = format!("PCGS{}", (alpha * 100.0).round() as i64);
            states.set(name.into_bytes(), Object::Dict(entry));
            resources.set(b"ExtGState".to_vec(), Object::Dict(states));
        }
    })
}

pub(crate) const WRAP_OPEN: &[u8] = b"q %PDFox\n";

/// Starts with an end of line, so a comment left open at the end of the content before it
/// can't swallow the `Q`. Older files have the close without it.
pub(crate) const WRAP_CLOSE: &[u8] = b"\nQ %PDFox\n";

pub(crate) const OLD_WRAP_CLOSE: &[u8] = b"Q %PDFox\n";

/// Whether `bytes` are a wrapper's close: canonical `EMC` closures, then the existing
/// graphics closures. Legacy closes without the leading newline remain valid on their own.
pub(crate) fn is_wrap_close(bytes: &[u8]) -> bool {
    let check = |sequence: &[u8]| {
        let (pairs, tail) = sequence.as_chunks::<2>();
        tail.is_empty() && pairs.iter().all(|chunk| chunk == b"\nQ")
    };
    if let Some(mut sequence) = bytes.strip_suffix(WRAP_CLOSE) {
        while let Some(tail) = sequence.strip_prefix(b"\nEMC") {
            sequence = tail;
        }
        check(sequence)
    } else {
        bytes.strip_suffix(OLD_WRAP_CLOSE).is_some_and(check)
    }
}

/// A `Wrap`-tagged stream's role from its exact bytes: `Some(true)` for an open, `Some(false)`
/// for a close.
pub(crate) fn wrapper_role(doc: &Document, object: &Object) -> Option<bool> {
    let resolved = object.as_ref().map(|_| doc.resolve(object));
    let Object::Stream(stream) = resolved.as_deref().unwrap_or(object) else { return None };
    if stream.dict.name(b"PCMark") != Some(b"Wrap") {
        return None;
    }
    let data = stream.decoded_within(64 * 1024).ok()?;
    match data.as_slice() {
        WRAP_OPEN => Some(true),
        tail if is_wrap_close(tail) => Some(false),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn stream_bytes(doc: &Document, o: &Object) -> Option<Vec<u8>> {
    match &*doc.resolve(o) {
        Object::Stream(s) => s.decoded().ok(),
        _ => None,
    }
}

/// The `/PCMark` tag in a content stream's dictionary: a mark kind, or `Wrap` for the q/Q
/// wrapper. Read from the dictionary, so finding marks never decompresses page content.
pub(crate) fn stream_tag(doc: &Document, entry: &Object) -> Option<String> {
    tag_with(doc, entry, |tag| tag.map(|name| String::from_utf8_lossy(name).into_owned()))
}

fn has_stream_tag(doc: &Document, entry: &Object, wanted: &[u8]) -> bool {
    tag_with(doc, entry, |tag| tag == Some(wanted))
}

fn tag_with<T>(doc: &Document, entry: &Object, inspect: impl FnOnce(Option<&[u8]>) -> T) -> T {
    let resolved = entry.as_ref().map(|_| doc.resolve(entry));
    let tag = resolved.as_deref().unwrap_or(entry).as_dict().and_then(|dict| dict.name(b"PCMark"));
    inspect(tag)
}

pub(crate) fn tagged(tag: &str) -> Dict {
    let mut d = Dict::new();
    d.set(b"PCMark".to_vec(), Object::name(tag));
    d
}

/// What placing a mark on top needs, from the page's actual operators (not the `/PCMark` tags,
/// which another writer may keep, copy or forge).
pub(crate) enum Isolation {
    /// The content parses cleanly with balanced `q`/`Q` and closed text objects and paths.
    /// `suffix`: the stream from which the content leaves graphics state set (or a comment open)
    /// that a mark on top must not inherit, so it needs a wrapper from there to the end.
    /// `wrappers`: Baya PDF wrapper pairs (open, close) as stream indexes.
    /// `marked`: unfinished marked-content sequences to close before a new mark.
    Clean { suffix: Option<usize>, wrappers: Vec<(usize, usize)>, marked: usize },
    /// The content could not be read that precisely (it doesn't decode, is too large, or has
    /// stray bytes, unbalanced `q`/`Q` or an unfinished text object or path). `unclosed` is
    /// the count of `q` left open at the end, when known. `marked` counts known unfinished
    /// marked-content sequences independently of graphics malformation, or zero when unknown.
    Unknown { unclosed: usize, marked: usize },
    /// Marked content nests past [`ISOLATION_MAX_DEPTH`]: how many sequences a mark on top would
    /// have to close (some may be hidden optional content) is unknown.
    TooDeep,
    /// The content is too large to read in full (too many streams, bytes or operators), so
    /// whether it leaves a marked-content sequence open is unknown.
    TooLarge,
}

pub(crate) const ISOLATION_MAX_STREAMS: usize = 100_000;

pub(crate) const ISOLATION_MAX_BYTES: usize = 128 * 1024 * 1024;

const ISOLATION_MAX_OPS: usize = 1_000_000;

pub(crate) const ISOLATION_MAX_DEPTH: usize = 10_000;

pub(crate) fn isolation(doc: &Document, list: &[Object]) -> Isolation {
    let unknown = Isolation::Unknown { unclosed: 0, marked: 0 };
    if list.len() > ISOLATION_MAX_STREAMS {
        return Isolation::TooLarge;
    }

    let mut content = Vec::with_capacity(list.len());
    let mut bytes_left = ISOLATION_MAX_BYTES;
    for entry in list {
        let owned = entry.as_ref().map(|_| doc.resolve(entry));
        let Object::Stream(stream) = owned.as_deref().unwrap_or(entry) else { return unknown };
        let segment = match stream.decoded_within(bytes_left) {
            Ok(segment) => segment,
            Err(error) if error.to_string().contains("exceeds the limit") => return Isolation::TooLarge,
            Err(_) => return unknown,
        };
        let Some(remaining) = bytes_left.checked_sub(segment.len()) else { return Isolation::TooLarge };
        bytes_left = remaining;
        content.push(segment);
    }

    let joined = craft_pdf::cos::content::Pieces::join(&content);
    let parsed = joined.parse();
    if parsed.ops.len() > ISOLATION_MAX_OPS {
        return Isolation::TooLarge;
    }
    if parsed.skipped > 0 {
        return unknown;
    }
    let comments = joined.comment_edges(&parsed);
    let mut scan = IsolationScan::default();
    for operator in &parsed.ops {
        let (first, last) = joined.pieces_of(operator);
        let joins_comment = comments.get(first).is_some_and(|edge| edge.0);
        scan.consider_boundary(first, last, joins_comment);
        if !scan.marked_content(operator) {
            return Isolation::TooDeep;
        }
        scan.graphics(doc, list, &content, first, operator);
    }
    scan.result(comments.last().is_some_and(|edge| edge.1))
}

#[derive(Default)]
struct IsolationScan {
    text: bool,
    path: bool,
    dirty: bool,
    malformed: bool,
    saves: Vec<usize>,
    marked: usize,
    start: usize,
    previous: Option<usize>,
    wrappers: Vec<(usize, usize)>,
}

impl IsolationScan {
    fn consider_boundary(&mut self, first: usize, last: usize, joins_comment: bool) {
        if !(joins_comment || self.text || self.path || self.dirty)
            && self.marked == 0
            && self.saves.is_empty()
            && self.previous.is_none_or(|end| end < first)
        {
            self.start = first;
        }
        self.previous = Some(last);
    }

    fn marked_content(&mut self, operator: &craft_pdf::cos::content::Op) -> bool {
        let open = match operator.op.as_slice() {
            b"BMC" => operator.operands.last().is_some_and(|operand| operand.as_name().is_some()),
            b"BDC" => operator.operands.iter().rev().nth(1).is_some_and(|operand| operand.as_name().is_some()),
            b"EMC" => {
                self.marked = self.marked.saturating_sub(1);
                false
            }
            _ => false,
        };
        self.marked += usize::from(open);
        self.marked <= ISOLATION_MAX_DEPTH
    }

    fn graphics(&mut self, doc: &Document, list: &[Object], decoded: &[Vec<u8>], first: usize, operator: &craft_pdf::cos::content::Op) {
        match operator.op.as_slice() {
            b"q" | b"Q" if !operator.operands.is_empty() => self.malformed = true,
            b"q" => {
                if self.saves.len() == ISOLATION_MAX_DEPTH {
                    self.malformed = true;
                } else {
                    self.saves.push(first);
                }
            }
            b"Q" => {
                if let Some(open) = self.saves.pop() {
                    let tagged = |i| list.get(i).is_some_and(|entry| has_stream_tag(doc, entry, b"Wrap"));
                    if decoded.get(open).is_some_and(|bytes| bytes == WRAP_OPEN)
                        && decoded.get(first).is_some_and(|bytes| is_wrap_close(bytes))
                        && tagged(open)
                        && tagged(first)
                    {
                        self.wrappers.push((open, first));
                    }
                } else {
                    self.malformed = true;
                }
            }
            name => {
                if self.saves.is_empty() {
                    self.dirty = true;
                }
                match name {
                    b"BT" if !self.text => self.text = true,
                    b"ET" if self.text => self.text = false,
                    b"BT" | b"ET" => self.malformed = true,
                    b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*" => self.path = true,
                    b"n" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => self.path = false,
                    _ => {}
                }
            }
        }
    }

    fn result(self, trailing_comment: bool) -> Isolation {
        if self.malformed || self.text || self.path || !self.saves.is_empty() {
            let unclosed = if self.malformed { 0 } else { self.saves.len() };
            return Isolation::Unknown { unclosed, marked: self.marked };
        }
        Isolation::Clean {
            suffix: (self.dirty || trailing_comment || self.marked != 0).then_some(self.start),
            wrappers: self.wrappers,
            marked: self.marked,
        }
    }
}

/// Put a mark's content on a page: behind (with the behind-marks at the start) or on top
/// (appended, after wrapping the original content in q/Q).
pub(crate) fn place(doc: &mut Document, page: &baya_pdf_model::Page, kind: MarkKind, content: Vec<u8>, behind: bool) -> Result<ObjRef, EditError> {
    let mark = place_tagged(doc, page, kind.tag(), content, behind)?;
    #[cfg(test)]
    fail_after_mark_placement(kind)?;
    Ok(mark)
}

/// Put a mark's content on a page in the place of the stream at `at` in its `/Contents`: an
/// earlier mark of the same kind, which drew there in the state the content before it leaves, so
/// the new one needs no wrapper and keeps the old one's place among the page's other marks.
pub(crate) fn place_at(doc: &mut Document, page: &baya_pdf_model::Page, index: usize, kind: MarkKind, content: Vec<u8>) -> Result<ObjRef, EditError> {
    put_mark(doc, page, index, kind, &content, true)
}

/// Put a mark's content on a page at `at` in its `/Contents`, before the stream there (at the end
/// when `at` is the list's length): a second stream of a mark [`place_at`] put in an earlier one's
/// place, so the two keep that place together.
pub(crate) fn insert_at(
    doc: &mut Document,
    page: &baya_pdf_model::Page,
    index: usize,
    kind: MarkKind,
    content: Vec<u8>,
) -> Result<ObjRef, EditError> {
    put_mark(doc, page, index, kind, &content, false)
}

fn put_mark(
    doc: &mut Document,
    page: &baya_pdf_model::Page,
    index: usize,
    kind: MarkKind,
    content: &[u8],
    replace: bool,
) -> Result<ObjRef, EditError> {
    let count = read_contents(doc, page, <[Object]>::len);
    if index > count || (replace && index == count) {
        return Err(EditError::Invalid("the mark to replace is no longer on the page".into()));
    }
    let mut entries = contents(doc, page)?;
    let object = doc.add(Object::Stream(Stream::flate(tagged(kind.tag()), content)));
    if replace {
        entries[index] = Object::Ref(object);
    } else {
        entries.insert(index, Object::Ref(object));
    }
    doc.update_dict(page.obj, |dict| dict.set(b"Contents".to_vec(), Object::Array(entries)))?;
    #[cfg(test)]
    fail_after_mark_placement(kind)?;
    Ok(object)
}

#[cfg(test)]
thread_local! {
    /// Force an error after N completed placements of one kind, on this test thread only.
    pub(crate) static MARK_PLACEMENT_FAILURE: std::cell::Cell<Option<(MarkKind, usize, usize)>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn fail_after_mark_placement(kind: MarkKind) -> Result<(), EditError> {
    MARK_PLACEMENT_FAILURE.with(|failure| {
        if let Some((target, after, completed)) = failure.get()
            && target == kind
        {
            let completed = completed.saturating_add(1);
            failure.set(Some((target, after, completed)));
            if completed == after {
                return Err(EditError::Invalid("injected mark placement failure".into()));
            }
        }
        Ok(())
    })
}

/// Put content on a page, tagged `tag` (see [`place`]). On top, whatever graphics state the
/// content before leaves set (a `cm`, a clip, text state…) must not reach the mark, including
/// content appended after an earlier Baya PDF wrapper by another tool (#3084): the stretch of
/// content that leaves state set is wrapped in q/Q, once. Any known unfinished marked-content
/// sequences are closed at the end too, so hidden optional content cannot hide the new mark; when
/// their number is unknown, nothing is placed on top. Returns the new content stream.
pub(crate) fn place_tagged(doc: &mut Document, page: &baya_pdf_model::Page, tag: &str, content: Vec<u8>, behind: bool) -> Result<ObjRef, EditError> {
    place_tagged_sized(doc, page, tag, content, behind, false)
}

/// [`place_tagged`]; with `wrap_large`, content too large to read in full is wrapped whole, as
/// content that cannot be read precisely is, instead of refusing the mark.
fn place_tagged_sized(
    doc: &mut Document,
    page: &baya_pdf_model::Page,
    tag: &str,
    content: Vec<u8>,
    behind: bool,
    wrap_large: bool,
) -> Result<ObjRef, EditError> {
    let layout = read_contents(doc, page, |entries| Layer::of(doc, entries, behind, wrap_large))?;
    write_layer(doc, page, Stream::flate(tagged(tag), &content), layout)
}

pub(crate) fn place_stream_on_top(doc: &mut Document, page: &baya_pdf_model::Page, stream: Stream) -> Result<ObjRef, EditError> {
    let layout = read_contents(doc, page, |entries| Layer::of(doc, entries, false, false))?;
    write_layer(doc, page, stream, layout)
}

enum Layer {
    Behind(usize),
    Above(Option<WrapTail>),
}

struct WrapTail {
    before: usize,
    saves: usize,
    marked: usize,
}

impl Layer {
    fn of(doc: &Document, list: &[Object], behind: bool, wrap_large: bool) -> Result<Self, EditError> {
        let marks = || {
            let mut boundary = 0;
            let mut background = 0;
            for entry in list {
                match tag_with(doc, entry, |tag| match tag {
                    Some(b"Background") => Some(true),
                    Some(b"Watermark") => Some(false),
                    _ => None,
                }) {
                    Some(is_background) => {
                        boundary += 1;
                        if is_background {
                            background = boundary;
                        }
                    }
                    None => break,
                }
            }
            (background, boundary)
        };

        if behind {
            return Ok(Self::Behind(marks().0));
        }
        let tail = match isolation(doc, list) {
            Isolation::Clean { suffix, marked, .. } => return Ok(Self::Above(suffix.map(|before| WrapTail { before, saves: 0, marked }))),
            Isolation::Unknown { unclosed, marked } => WrapTail { before: marks().1, saves: unclosed, marked },
            Isolation::TooDeep => return Err(too_deep_on_top()),
            Isolation::TooLarge if wrap_large => WrapTail { before: marks().1, saves: 0, marked: 0 },
            Isolation::TooLarge => return Err(too_large_on_top()),
        };
        Ok(Self::Above((tail.before < list.len()).then_some(tail)))
    }
}

fn write_layer(doc: &mut Document, page: &baya_pdf_model::Page, stream: Stream, layout: Layer) -> Result<ObjRef, EditError> {
    let mut list = contents(doc, page)?;
    let reference = doc.add(Object::Stream(stream));
    let entry = Object::Ref(reference);
    match layout {
        Layer::Behind(index) => list.insert(index, entry),
        Layer::Above(tail) => {
            if let Some(WrapTail { before, saves, marked }) = tail {
                let mut end = Vec::with_capacity(4 * marked + 2 * saves + WRAP_CLOSE.len());
                for _ in 0..marked {
                    end.extend_from_slice(b"\nEMC");
                }
                for _ in 0..saves {
                    end.extend_from_slice(b"\nQ");
                }
                end.extend_from_slice(WRAP_CLOSE);
                let open = doc.add(Object::Stream(Stream::from_raw(tagged("Wrap"), WRAP_OPEN.to_vec())));
                let close = doc.add(Object::Stream(Stream::from_raw(tagged("Wrap"), end)));
                list.insert(before.min(list.len()), Object::Ref(open));
                list.push(Object::Ref(close));
            }
            list.push(entry);
        }
    }
    doc.update_dict(page.obj, |dict| dict.set(b"Contents".to_vec(), Object::Array(list)))?;
    Ok(reference)
}

/// Draw `ops`, written for the space whose CTM is `ctm`, on top of everything on `page`, tagged
/// `Edited`. A rewritten invisible paragraph goes here when [`revealed_under_paint`]: an OCR
/// layer written before the scan image it lies under would keep the revealed text hidden (#3973).
pub(crate) fn draw_on_top(
    doc: &mut Document,
    page: &baya_pdf_model::Page,
    ctm: [f64; 6],
    ops: &[craft_pdf::cos::content::Op],
) -> Result<(), EditError> {
    if ops.is_empty() {
        return Ok(());
    }
    use craft_pdf::cos::content::Op;
    use craft_pdf::cos::content::{num, serialize_ops};
    let mut stream = serialize_ops(&[Op::new("q", Vec::new()), Op::new("cm", ctm.into_iter().map(num).collect())]);
    stream.extend(serialize_ops(ops));
    stream.extend_from_slice(b"Q\n");
    place_tagged(doc, page, "Edited", stream, false).map(drop)
}

/// Where a rewritten paragraph can be drawn, in user space ([`revealed_under_paint`]).
pub(crate) struct Reach {
    /// The paragraph's old box, where its cover goes.
    pub rect: [f64; 4],
    /// The move asked for (`BlockStyle::offset`).
    pub offset: [f64; 2],
    /// The widest line the rewrite may draw, how many lines it has, and how far apart they are.
    pub width: f64,
    pub rows: usize,
    pub pitch: f64,
    pub upright: bool,
}

impl Reach {
    /// The old box and the moved one, grown to `width` either way (alignment may grow a line left
    /// or right), down to `rows` lines and up one `pitch` above its top (a larger size on the first line, however many lines the old box had); turned text grows by the lines' diagonal every way.
    /// Unbounded when a number is not finite.
    pub(crate) fn bounds(&self) -> [f64; 4] {
        const UNBOUNDED: [f64; 4] = [f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY];
        let [left, bottom, right, top] = self.rect;
        let [x, y] = self.offset;
        let width = self.width.abs();
        let line = self.pitch.abs();
        if [left, bottom, right, top, x, y, width, line].iter().any(|value| !value.is_finite()) {
            return UNBOUNDED;
        }
        let total = line * f64::from(u32::try_from(self.rows).unwrap_or(u32::MAX));
        let grown = if self.upright {
            [(left + x).min(right + x - width), (bottom + y).min(top + y - total), (right + x).max(left + x + width), top + y + line]
        } else {
            let radius = width.hypot(total);
            [left + x - radius, bottom + y - radius, right + x + radius, top + y + radius]
        };
        let envelope = [left.min(grown[0]), bottom.min(grown[1]), right.max(grown[2]), top.max(grown[3])];
        if envelope.iter().all(|value| value.is_finite()) { envelope } else { UNBOUNDED }
    }
}

/// Whether a rewritten paragraph that was `invisible` goes on top of page `page`: something after
/// operator `at` of the page's joined `ops` paints over `reach` (user space, [`Reach::bounds`]), as the scan image
/// does over an OCR layer written before it (#3973). XObjects count where they are drawn; an inline
/// image or a shading after it counts anywhere, and so does any XObject when the page's images
/// cannot be listed.
pub(crate) fn revealed_under_paint(
    doc: &Document,
    page: usize,
    invisible: bool,
    reach: [f64; 4],
    ops: &[craft_pdf::cos::content::Op],
    at: usize,
) -> bool {
    if !invisible {
        return false;
    }
    let mut xobject = false;
    for operator in ops.iter().skip(at) {
        match operator.op.as_slice() {
            b"BI" | b"sh" => return true,
            b"Do" => xobject = true,
            _ => {}
        }
    }
    xobject && crate::images::painted_over(doc, page, reach, at).unwrap_or(true)
}

/// The operators to draw on top of the page ([`draw_on_top`]): all of `paragraph` when `over`,
/// none otherwise. The page was checked to take them ([`check_on_top`]) before the edit began.
pub(crate) fn lift_on_top(over: bool, paragraph: &mut Vec<craft_pdf::cos::content::Op>) -> Vec<craft_pdf::cos::content::Op> {
    if over { std::mem::take(paragraph) } else { Vec::new() }
}

fn too_large_on_top() -> EditError {
    EditError::Invalid("the page's content is too large to check for open marked content before adding anything on top of it".into())
}

fn too_deep_on_top() -> EditError {
    EditError::Invalid("the page's marked content is nested too deeply to add anything on top of it".into())
}

/// The refusal [`place_tagged`] gives for a mark on top of `page`, checked before an edit changes
/// anything (removing old marks, adding resources) so a refused edit leaves the document as it was.
pub(crate) fn check_on_top(doc: &Document, page: &baya_pdf_model::Page) -> Result<(), EditError> {
    match read_contents(doc, page, |entries| isolation(doc, entries)) {
        Isolation::TooDeep => Err(too_deep_on_top()),
        Isolation::TooLarge => Err(too_large_on_top()),
        _ => Ok(()),
    }
}

/// The streams of a page's /Contents, read without changing the document.
pub(crate) fn content_list(doc: &Document, page: &baya_pdf_model::Page) -> Vec<Object> {
    read_contents(doc, page, <[Object]>::to_vec)
}

fn read_contents<T>(doc: &Document, page: &baya_pdf_model::Page, read: impl FnOnce(&[Object]) -> T) -> T {
    let source = doc.get(page.obj);
    let Some(contents) = source.as_dict().and_then(|dict| dict.get(b"Contents")) else { return read(&[]) };
    let indirect = contents.as_ref().map(|reference| doc.get(reference));
    let contents_object = indirect.as_deref().unwrap_or(contents);
    read(contents_object.as_array().map_or(std::slice::from_ref(contents), Vec::as_slice))
}

/// Put content tagged `tag` first inside the q/Q wrapper, so it applies to the page's original
/// content and nothing else (a header's shrink). A page without a wrapper has no original content
/// on it and is left alone. Returns the new content stream, if one was placed.
pub(crate) fn place_inside_wrapper(
    doc: &mut Document,
    page: &baya_pdf_model::Page,
    tag: &str,
    content: Vec<u8>,
) -> Result<Option<ObjRef>, EditError> {
    let Some(open) = read_contents(doc, page, |entries| first_wrapper(doc, entries)) else { return Ok(None) };
    let mut entries = contents(doc, page)?;
    let stream = Stream::flate(tagged(tag), &content);
    let reference = doc.add(Object::Stream(stream));
    entries.insert(open + 1, Object::Ref(reference));
    doc.update_dict(page.obj, |page| page.set(b"Contents".to_vec(), Object::Array(entries)))?;
    Ok(Some(reference))
}

/// The first `Wrap`-tagged stream in `list`, which [`place_inside_wrapper`] puts content after.
pub(crate) fn first_wrapper(doc: &Document, list: &[Object]) -> Option<usize> {
    list.iter().position(|entry| has_stream_tag(doc, entry, b"Wrap"))
}

/// Draw `content` on top of a page (0-based) as permanent page content, with standard Helvetica
/// available as `/PCHelv`. The stream is tagged `tag` (not a mark kind, so Remove never takes
/// it away); the original content is wrapped in q/Q first. Used for applied redaction boxes.
/// Returns the new content stream.
pub fn stamp(doc: &mut Document, page: usize, tag: &str, content: Vec<u8>) -> Result<ObjRef, EditError> {
    stamp_with_fonts(doc, page, tag, &mut baya_pdf_fonts::TextPlan::default(), |_| content)
}

/// Draw the content `make` builds on top of a page, with standard Helvetica as `/PCHelv` and
/// the plan's Type3 fonts added to the page's resources first (so the content can reference
/// them by the names the plan carries). The original content is wrapped in q/Q first; the
/// stream is tagged `tag` (not a mark kind, so Remove never takes it away). This is how the
/// OCR text layers get their Unicode faces (see [`add_type3_fonts`]). Returns the new content
/// stream.
pub fn stamp_with_fonts(
    doc: &mut Document,
    page: usize,
    tag: &str,
    plan: &mut baya_pdf_fonts::TextPlan,
    make: impl FnOnce(&baya_pdf_fonts::TextPlan) -> Vec<u8>,
) -> Result<ObjRef, EditError> {
    stamp_sized(doc, page, tag, plan, make, false)
}

/// [`stamp`] for the boxes of an applied redaction. The content under the marks is already gone,
/// so a page too large to check for open marked content (see [`stamp`]) still takes the box, with
/// the original content wrapped whole, rather than failing the whole redaction.
pub fn stamp_redaction(doc: &mut Document, page: usize, tag: &str, content: Vec<u8>) -> Result<ObjRef, EditError> {
    stamp_sized(doc, page, tag, &mut baya_pdf_fonts::TextPlan::default(), |_| content, true)
}

fn stamp_sized(
    doc: &mut Document,
    page: usize,
    tag: &str,
    plan: &mut baya_pdf_fonts::TextPlan,
    make: impl FnOnce(&baya_pdf_fonts::TextPlan) -> Vec<u8>,
    wrap_large: bool,
) -> Result<ObjRef, EditError> {
    let mut page = page_list(doc).into_iter().nth(page).ok_or(EditError::NoSuchPage(page))?;
    let layout = Layer::of(doc, &content_list(doc, &page), false, wrap_large)?;
    let installed = !plan.fonts.is_empty();
    if installed {
        register_type3(doc, &page, plan)?;
        let object = doc.get(page.obj);
        if let Some(resources) = object.as_dict().and_then(|dict| dict.get(b"Resources")) {
            page.dict.set(b"Resources".to_vec(), resources.clone());
        }
    }
    let content = make(plan);
    add_resources(doc, &page, None, Some(&content))?;
    write_layer(doc, &page, Stream::flate(tagged(tag), &content), layout)
}

/// Add the plan's fonts, sharing already built Type3 objects on later pages.
pub fn add_type3_fonts(doc: &mut Document, page: usize, plan: &mut baya_pdf_fonts::TextPlan) -> Result<(), EditError> {
    if plan.fonts.is_empty() {
        return Ok(());
    }
    let page = page_list(doc).into_iter().nth(page).ok_or(EditError::NoSuchPage(page))?;
    register_type3(doc, &page, plan)
}

fn register_type3(doc: &mut Document, page: &baya_pdf_model::Page, plan: &mut baya_pdf_fonts::TextPlan) -> Result<(), EditError> {
    let mut resources = copied_dict(doc, &page.dict, b"Resources");
    let mut fonts = copied_dict(doc, &resources, b"Font");
    for planned in &mut plan.fonts {
        let reference = if let Some(reference) = planned.object {
            if fonts.get(planned.name.as_bytes()).is_some_and(|raw| raw.as_ref() != Some(reference)) {
                planned.name = super::text::unique_font_name(&fonts, "PCOcr");
            }
            reference
        } else {
            let paths = planned.glyphs.iter().map(|(character, glyph)| (*character, super::text::glyph_path(glyph), glyph.width)).collect::<Vec<_>>();
            let stream = super::text::type3_font_dict(doc, &paths)?;
            let reference = doc.add(Object::Dict(stream));
            planned.object = Some(reference);
            planned.name = super::text::unique_font_name(&fonts, "PCOcr");
            reference
        };
        fonts.set(planned.name.as_bytes().to_vec(), Object::Ref(reference));
    }
    resources.set(b"Font".to_vec(), Object::Dict(fonts));
    doc.update_dict(page.obj, |dict| dict.set(b"Resources".to_vec(), Object::Dict(resources)))?;
    Ok(())
}

pub(crate) fn begin(kind: MarkKind, subtype: &str, matrix: [f64; 6]) -> String {
    let [a, b, c, d, e, f] = matrix.map(matrix_number);
    let tag = kind.tag();
    format!("q\n/Artifact <</Type /Pagination /Subtype /{subtype} /PCMark /{tag}>> BDC\n{a} {b} {c} {d} {e} {f} cm\n")
}

pub(crate) const END: &str = "EMC\nQ\n";

/// The refusal for page text with `c`, which nothing here can draw.
pub(crate) fn undrawable(c: char) -> EditError {
    EditError::Invalid(undrawable_message(c))
}

/// The wording of the refusal for text with `c`, which the standard fonts can't draw.
pub fn undrawable_message(c: char) -> String {
    format!("the standard fonts can't draw \"{c}\" (U+{:04X}); only Western European characters can be added as text for now", u32::from(c))
}
