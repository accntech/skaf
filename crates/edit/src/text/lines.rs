use std::sync::Arc;

use super::fallback::{adopt_source_font, continues_font, same_paint};
use super::interp::{Carry, Clip, Origin, Pen, Shown, TextState, Ts, clip_shows, clip_within, direction, interpret, region, to_frame, union};
use super::{DecodeBudget, Dict, Document, EditError, HashMap, Matrix, Object, Op, Pieces, Stream, TextLine, parse, serialize_ops};

use craft_pdf::cos::content::num;
use std::collections::HashSet;
impl TextLine {
    fn axes(&self) -> Matrix {
        Matrix(self.origin.tm).then(&Matrix(self.origin.ctm))
    }
    pub fn origin_baseline(&self) -> f64 {
        self.origin.baseline
    }
    pub fn rise(&self) -> f64 {
        self.rise_scale() * self.origin.state.rise
    }
    pub(crate) fn rise_scale(&self) -> f64 {
        let m = self.axes();
        let (x, y) = direction(&m);
        x * m.0[3] - y * m.0[2]
    }
    pub fn first_paint_pos(&self) -> (usize, usize) {
        (self.stream, self.ops.iter().copied().min().unwrap_or_default())
    }
    pub fn drawn_within(&self, operators: &std::ops::Range<usize>) -> bool {
        match self.ops.as_slice() {
            [] => false,
            [first, .., last] if !self.actual_text => operators.contains(first) && operators.contains(last),
            all => all.iter().all(|i| operators.contains(i)),
        }
    }
    /// Text, word rectangles and any inferred separator for each run in drawing order.
    pub fn runs(&self) -> impl Iterator<Item = (&str, &[[f64; 4]], bool)> {
        self.runs.iter().scan(0, |offset, (body, end, space, _)| {
            let begin = std::mem::replace(offset, *end);
            Some((body.as_str(), self.ink.get(begin..*end).unwrap_or(&[]), *space))
        })
    }
    pub(crate) fn rotation(&self) -> f64 {
        let (x, y) = self.direction();
        y.atan2(x).to_degrees()
    }
    pub(super) fn direction(&self) -> (f64, f64) {
        direction(&self.axes())
    }
    pub(crate) fn upright(&self) -> bool {
        let (dx, dy) = self.direction();
        (1. - dx).abs().max(dy.abs()) < 0.001
    }
    pub(crate) fn frame_origin(&self) -> (f64, f64) {
        to_frame(self.direction(), (self.origin.x, self.origin_baseline()))
    }
    pub(crate) fn frame_rect(&self) -> [f64; 4] {
        self.frame
    }
}
/// One entry of a page's `/Contents`, and what it decoded to.
pub(crate) struct ContentStream {
    /// The entry as listed.
    pub(crate) entry: Object,
    /// Its decoded data, empty when it doesn't decode.
    pub(crate) data: Vec<u8>,
    /// How much of it decoded.
    pub(crate) read: Read,
}

/// How much of a content stream decoded ([`rewritten_contents`] says what each allows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Read {
    Whole,
    /// Damaged partway: the data is what decoded before the damage. What follows it is unknown,
    /// the graphics state and syntax the later streams start in too.
    Damaged,
    /// Not at all (a filter this reader lacks, say): the data is empty.
    Unread,
}

/// The page's content streams as listed, each with its decoded data, within one page's
/// [`DecodeBudget`]. An error when the content runs past it: reading or rewriting a page from
/// part of its content would lose the rest.
pub(crate) fn content_streams(doc: &Document, page: &Dict) -> Result<Vec<ContentStream>, EditError> {
    let mut budget = DecodeBudget::page();
    content_streams_within(doc, page, &mut budget)
}
pub(crate) fn content_streams_within(doc: &Document, page: &Dict, budget: &mut DecodeBudget) -> Result<Vec<ContentStream>, EditError> {
    let Some(entry) = page.get(b"Contents") else { return Ok(vec![]) };
    let resolved = doc.resolve(entry);
    let mut decode = |value: &Object, obj: &Object| {
        let (data, read) = if let Object::Stream(stream) = obj {
            match budget.decode_with_damage(doc, stream, usize::MAX) {
                Ok((decoded, false)) => (decoded, Read::Whole),
                Ok((partial, true)) => (partial, Read::Damaged),
                Err(err) => {
                    if budget.remaining() == 0 {
                        return Err(EditError::Invalid(format!("the page content is too large to read: {err}")));
                    }
                    (vec![], Read::Unread)
                }
            }
        } else {
            (vec![], Read::Whole)
        };
        Ok(ContentStream { entry: value.clone(), read, data })
    };
    match &*resolved {
        Object::Array(members) => members.iter().map(|part| decode(part, &doc.resolve(part))).collect(),
        stream => Ok(vec![decode(entry, stream)?]),
    }
}
pub(crate) fn show_side_effects(op: &Op) -> Vec<Op> {
    if !matches!(op.op.as_slice(), b"'" | b"\"") {
        return vec![];
    }
    let mut commands = Vec::with_capacity(3);
    if op.is("\"") {
        for (i, key) in ["Tw", "Tc"].into_iter().enumerate() {
            if let Some(value) = op.operands.get(i).filter(|entry| entry.as_f64().is_some()) {
                commands.push(Op::new(key, vec![value.clone()]))
            }
        }
    }
    commands.push(Op::new("T*", vec![]));
    commands
}
pub(crate) fn dropped_side_effects(ops: &[Op], i: usize, keep: bool, split_at: Option<usize>) -> Vec<Op> {
    match ops.get(i) {
        Some(op) if !keep && split_at != Some(i) => show_side_effects(op),
        _ => vec![],
    }
}
fn displacement(advance: f64, em: f64) -> Option<Op> {
    let value = advance * -1000. / em;
    (value.is_finite() && advance != 0.).then(|| Op::new("TJ", vec![Object::Array(vec![num(value)])]))
}
pub(crate) fn reopen_text_object(tlm: [f64; 6], tm: [f64; 6], size: Option<f64>, scale: f64) -> Vec<Op> {
    let mut prefix = vec![Op::new("BT", vec![]), Op::new("Tm", tlm.into_iter().map(num).collect())];
    let [a, b, c, d, e, f] = tlm;
    let (x, y) = (tm[4] - e, tm[5] - f);
    let det = a * d - b * c;
    if det != 0.
        && let Some(size) = size
    {
        let along = (d * x - c * y) / det;
        if ((a * y - b * x) / det).abs() <= 1e-9 && along.abs() > 1e-9 {
            prefix.extend(displacement(along, size * scale))
        }
    }
    prefix
}
pub(crate) fn dropped_advances(doc: &Document, ops: &[Op], resources: &Dict, removed: &HashSet<usize>) -> HashMap<usize, Op> {
    dropped_advances_within(doc, ops, resources, removed, None)
}
// Only replay an advance if a retained show will use the resulting pen.
// A matched save forks that dependency and its restore discards the inner pen.
fn needed_moves(ops: &[Op], removed: &HashSet<usize>) -> HashSet<usize> {
    let mut depth = 0usize;
    let mut stray = HashSet::new();
    for (i, op) in ops.iter().enumerate() {
        match op.op.as_slice() {
            b"q" => depth += 1,
            b"Q" if depth == 0 => {
                stray.insert(i);
            }
            b"Q" => depth -= 1,
            _ => {}
        }
    }
    let mut keep = HashSet::new();
    let mut future = vec![];
    let mut live = false;
    for (i, op) in ops.iter().enumerate().rev() {
        match op.op.as_slice() {
            b"Q" if !stray.contains(&i) => future.push(std::mem::take(&mut live)),
            b"q" => live |= future.pop().unwrap_or_default(),
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                if removed.contains(&i) {
                    if live {
                        keep.insert(i);
                    }
                } else {
                    live = true
                }
                if op.is("'") || op.is("\"") {
                    live = false
                }
            }
            b"BT" | b"ET" | b"T*" | b"Tm" | b"Td" | b"TD" => live = false,
            _ => {}
        }
    }
    keep
}
pub(crate) fn dropped_advances_within(
    doc: &Document,
    ops: &[Op],
    res: &Dict,
    removed: &HashSet<usize>,
    text_left: Option<usize>,
) -> HashMap<usize, Op> {
    if removed.is_empty() {
        return HashMap::new();
    }
    let needed = needed_moves(ops, removed);
    if needed.is_empty() {
        return HashMap::new();
    }
    let mut ctx = Carry::new();
    ctx.text_left = text_left.unwrap_or(ctx.text_left);
    let Ok(runs) = interpret(doc, ops, res, &mut HashMap::new(), &mut ctx, None, None) else { return HashMap::new() };
    runs.into_iter()
        .filter(|run| needed.contains(&run.op))
        .filter_map(|run| Some((run.op, displacement(run.advance, run.state.size * run.state.scale)?)))
        .collect()
}
pub(crate) fn joined(streams: &[ContentStream]) -> Pieces {
    let parts: Vec<_> = streams.iter().map(|stream| stream.data.as_slice()).collect();
    Pieces::join(&parts)
}
pub(crate) fn splice(pieces: &Pieces, ops: &[Op], mut edit: impl FnMut(usize) -> (Vec<Op>, bool)) -> Vec<Vec<u8>> {
    let updates = ops.iter().enumerate().filter_map(|(idx, original)| {
        let (write, retain) = edit(idx);
        if retain && write.is_empty() {
            return None;
        }
        let mut range = original.span.clone();
        if retain {
            range.end = range.start
        }
        let mut data = vec![];
        if !write.is_empty() {
            let separator = pieces.data().get(..range.start).and_then(|p| p.last()).is_some_and(|b| !b.is_ascii_whitespace());
            if separator {
                data.push(b'\n')
            }
            data.extend(serialize_ops(&write))
        }
        Some((range, data))
    });
    pieces.splice(updates)
}
fn first_damaged(streams: &[ContentStream]) -> usize {
    streams.iter().take_while(|part| part.read == Read::Whole).count()
}
pub(crate) fn drawn_before_damage(streams: &[ContentStream], at: usize) -> Result<(), EditError> {
    if at <= first_damaged(streams) {
        Ok(())
    } else {
        Err(EditError::Invalid("this change comes after a content stream that is damaged or can't be decoded, and what wasn't read can change how the rest of the page reads".into()))
    }
}
pub(crate) fn first_op_after_damage(streams: &[ContentStream], pieces: &Pieces, ops: &[Op]) -> usize {
    let limit = first_damaged(streams);
    if limit == streams.len() { ops.len() } else { ops.iter().take_while(|op| pieces.pieces_of(op).1 <= limit).count() }
}
fn check_edits(streams: &[ContentStream], new: &[Vec<u8>]) -> Result<(), EditError> {
    if streams.len() != new.len() {
        return Err(EditError::Invalid("content stream count changed during the edit".into()));
    }
    let bad = first_damaged(streams);
    let Some(last) = streams.iter().zip(new).rposition(|(old, data)| old.data != *data) else { return Ok(()) };
    drawn_before_damage(streams, last)?;
    if let Some(prefix) = streams.get(..=bad) {
        let source = joined(prefix);
        let ending = source.parse().ops.into_iter().rev().find(|op| op.is("BT") || op.is("ET"));
        if let Some(open) = ending.filter(|op| op.is("BT")) {
            let slices: Vec<_> = new.iter().take(prefix.len()).map(Vec::as_slice).collect();
            if !source.data().get(open.span.start..).is_some_and(|tail| Pieces::join(&slices).data().ends_with(tail)) {
                return Err(EditError::Invalid("this change is in a text object that goes on in a content stream that is damaged or can't be decoded, whose text starts where this text ends".into()));
            }
        }
    }
    if last == bad
        && let Some(part) = streams.get(last)
    {
        let why = match part.read {
            Read::Unread => "this change is in a content stream that can't be decoded, and rewriting it would lose it",
            Read::Damaged => "this change is in a content stream that is damaged partway, and rewriting it would lose what follows the damage",
            Read::Whole => return Ok(()),
        };
        return Err(EditError::Invalid(why.into()));
    }
    Ok(())
}
pub(crate) fn rewritten_contents(doc: &mut Document, streams: &[ContentStream], new: Vec<Vec<u8>>) -> Result<Object, EditError> {
    check_edits(streams, &new)?;
    let mut refs: Vec<_> = streams
        .iter()
        .zip(new)
        .map(|(old, bytes)| {
            if bytes == old.data {
                return old.entry.clone();
            }
            let mut meta = match doc.resolve(&old.entry).as_ref() {
                Object::Stream(stream) => stream.dict.clone(),
                _ => Dict::new(),
            };
            meta.remove(b"Length");
            Object::Ref(doc.add(Object::Stream(Stream::flate(meta, &bytes))))
        })
        .collect();
    if refs.len() == 1
        && let Some(only) = refs.pop()
    {
        return Ok(only);
    }
    Ok(Object::Array(refs))
}
pub(crate) fn page_dict(doc: &Document, page: usize) -> Result<baya_pdf_model::Page, EditError> {
    baya_pdf_model::page_at(doc, page).ok_or(EditError::NoSuchPage(page))
}
fn fill_color(fill: &[Op]) -> [f64; 3] {
    for op in fill.iter().rev() {
        let n = match op.op.as_slice() {
            b"k" => 4,
            b"rg" => 3,
            b"g" => 1,
            b"sc" | b"scn" => op.operands.len(),
            _ => continue,
        };
        let value = |i| op.num(i).unwrap_or_default();
        return match n {
            1 => [value(0).clamp(0., 1.); 3],
            3 => [0, 1, 2].map(|i| value(i).clamp(0., 1.)),
            4 => [0, 1, 2].map(|i| (1. - value(i)) * (1. - value(3))),
            _ => [0.; 3],
        };
    }
    [0.; 3]
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Edit,
    Word,
    Glyph,
    Read,
}
impl Mode {
    fn properties(self) -> bool {
        self != Self::Glyph
    }
    fn gap(self, line: &TextLine, pen: Pen, run: &Shown) -> Option<f64> {
        let local = pen.bt == run.bt;
        let (near, distance) = pen.continues(run, if local { 3. } else { 1.5 });
        if !near || line.scope != run.scope || line.paint != run.paint || line.containers != run.containers || line.logical_order != run.logical_order
        {
            return None;
        }
        if run.state.render_mode == 3 && self != Self::Read && (self == Self::Word || distance >= pen.size * 0.6) {
            return None;
        }
        if !local && !same_basis(line, run) {
            return None;
        }
        if run.text.trim().is_empty() {
            return Some(distance);
        }
        (line.bold == run.bold
            && line.italic == run.italic
            && (line.size - run.size).abs() < 0.01
            && continues_font(line, run)
            && same_paint(line, &run.state)
            && line.color == fill_color(&run.state.fill))
        .then_some(distance)
    }
    fn finish(self, lines: &mut Vec<TextLine>) {
        lines.retain_mut(|line| {
            if line.text.trim().is_empty() {
                return false;
            }
            if (self != Mode::Read && line.logical_order) || line.text.is_ascii() {
                return true;
            }
            let indic = (line.visual_order && !line.actual_text).then(|| crate::indic::to_logical(&line.text));
            let logical = if self == Mode::Read { indic } else { Some(crate::bidi::to_logical(indic.as_ref().unwrap_or(&line.text))) };
            if let Some(text) = logical
                && text != line.text
            {
                line.text = text;
                line.runs.clear()
            }
            true
        })
    }
}
fn same_basis(line: &TextLine, run: &Shown) -> bool {
    let a = &line.origin.state;
    let b = &run.state;
    let same = |x: f64, y: f64| (x - y).abs() < 1e-6;
    let em = (b.size.abs() * 0.001).max(1e-6);
    same(a.rise, b.rise)
        && same(a.scale, b.scale)
        && (a.char_spacing - b.char_spacing).abs() < em
        && (a.word_spacing - b.word_spacing).abs() < em
        && line.origin.tm.iter().zip(run.tm.0).take(4).all(|(&x, y)| same(x, y))
        && line.origin.ctm.iter().zip(b.ctm.0).all(|(&x, y)| same(x, y))
        && a.fill.len() == b.fill.len()
        && a.fill.iter().zip(&b.fill).all(|(x, y)| x.operands == y.operands && x.op == y.op)
}
impl TextLine {
    fn from_show(run: Shown, stream: usize) -> Self {
        let axes = run.tm.then(&run.state.ctm);
        let origin = Origin {
            k: axes.0[2].hypot(axes.0[3]),
            tm: run.tm.0,
            tlm: run.tlm.0,
            ctm: run.state.ctm.0,
            x: run.start_x,
            baseline: run.baseline,
            bt_op: run.bt_op,
            state: TextState::of(&run.state),
            bt_state: TextState::of(&run.bt_state),
        };
        let font = String::from_utf8_lossy(&run.font).into_owned();
        let runs = vec![(run.text.clone(), run.ink.len(), false, font.clone())];
        let mut ops = Vec::with_capacity(1 + run.extra_ops.len());
        ops.push(run.op);
        ops.extend(run.extra_ops);
        Self {
            origin,
            stream,
            ops,
            font,
            runs,
            base_font: run.base_font,
            face: run.face,
            text: run.text,
            rect: run.rect,
            ink: run.ink,
            frame: run.frame,
            size: run.size,
            paint: run.paint,
            edited: run.edited,
            scope: run.scope,
            containers: run.containers,
            color: fill_color(&run.state.fill),
            bold: run.bold,
            italic: run.italic,
            slanted: run.slanted,
            decodable: run.decodable,
            clips: run.state.render_mode >= 4,
            unreadable_mode: run.state.unreadable.as_deref().map(String::from),
            soft_gap: run.soft_gap,
            soft_break: run.soft_break,
            hard_break: run.hard_break,
            actual_text: run.actual_text,
            logical_order: run.logical_order,
            visual_order: run.visual_order,
        }
    }
    fn join(&mut self, run: Shown, distance: f64) {
        adopt_source_font(self, &run);
        let space = distance - run.tracking > self.size * run.state.scale.abs() * 0.2 && !run.text.starts_with(' ') && !self.text.ends_with(' ');
        if space {
            self.text.push(' ')
        }
        self.text += &run.text;
        self.ink.extend(run.ink);
        self.runs.push((run.text, self.ink.len(), space, String::from_utf8_lossy(&run.font).into_owned()));
        self.frame = union(run.frame, self.frame);
        self.rect = union(run.rect, self.rect);
        self.ops.push(run.op);
        self.ops.extend(run.extra_ops);
        self.clips |= run.state.render_mode >= 4;
        self.decodable &= run.decodable;
        self.actual_text |= run.actual_text;
        self.visual_order |= run.visual_order;
        if let Some(problem) = run.state.unreadable
            && self.unreadable_mode.is_none()
        {
            self.unreadable_mode = Some(problem.to_string())
        }
    }
}
fn accept(mode: Mode, lines: &mut Vec<TextLine>, pen: &mut Option<Pen>, mut run: Shown, stream: usize) {
    if mode != Mode::Read && run.logical_order && run.glyph_count == 1 && run.text.chars().all(crate::bidi::is_rtl) {
        run.text = crate::bidi::to_visual(&run.text);
        run.logical_order = false
    }
    let prev = pen.replace(Pen::after(&run));
    if let Some(line) = lines.last_mut()
        && line.stream == stream
        && let Some(dist) = prev.and_then(|p| mode.gap(line, p, &run))
    {
        line.join(run, dist)
    } else {
        lines.push(TextLine::from_show(run, stream))
    }
}
pub fn text_lines(doc: &Document, page: usize) -> Result<Vec<TextLine>, EditError> {
    extract(doc, &page_dict(doc, page)?, Mode::Edit, None)
}
pub(crate) fn word_lines(doc: &Document, page: usize) -> Result<Vec<TextLine>, EditError> {
    extract(doc, &page_dict(doc, page)?, Mode::Word, None)
}
/// Return the glyph text even when the author supplied alternative reading text.
pub fn glyph_text_lines(doc: &Document, page: &baya_pdf_model::Page) -> Result<Vec<TextLine>, EditError> {
    extract(doc, page, Mode::Glyph, None)
}
pub fn glyph_text_lines_with_blank_clips(
    doc: &Document,
    page: &baya_pdf_model::Page,
    blank_clips: &mut HashSet<usize>,
) -> Result<Vec<TextLine>, EditError> {
    extract(doc, page, Mode::Glyph, Some(blank_clips))
}
fn extract(doc: &Document, page: &baya_pdf_model::Page, mode: Mode, mut blanks: Option<&mut HashSet<usize>>) -> Result<Vec<TextLine>, EditError> {
    let mut owner = None;
    let mut meta = None;
    let empty = Dict::new();
    let resources = resource_dict(doc, &page.dict, b"Resources", &mut owner).unwrap_or(&empty);
    let properties = if mode.properties() { Some(resource_dict(doc, resources, b"Properties", &mut meta).unwrap_or(&empty)) } else { None };
    let data = joined(&content_streams(doc, &page.dict)?);
    let ops = data.parse().ops;
    let mut carry = Carry::new();
    carry.containers = super::containers::Containers::collect(doc, &ops, resources).into();
    let mut lines = vec![];
    let mut pen = None;
    for run in interpret(doc, &ops, resources, &mut HashMap::new(), &mut carry, None, properties)? {
        if !run.may_draw_outline
            && matches!(run.state.render_mode, 4..=7)
            && let Some(ids) = blanks.as_deref_mut()
        {
            ids.insert(run.op);
        }
        let stream = ops.get(run.op).map_or(0, |op| data.pieces_of(op).0);
        accept(mode, &mut lines, &mut pen, run, stream);
    }
    mode.finish(&mut lines);
    Ok(lines)
}
/// How deep form XObjects nest before reading stops (they may also refer to themselves). The
/// renderer stops at the same depth, so export reads the text the page shows (#3120).
pub const MAX_FORM_DEPTH: usize = 50;

/// The most form XObjects one page's walk enters, at any depth. The depth cap alone still lets
/// a form that draws another form many times fan out exponentially (100 `Do`s on each of 50
/// levels), which would hang export on a hostile PDF. The renderer paints as many forms nested
/// in forms; this budget also counts the forms the page draws itself, so a page that draws one
/// a million times stays bounded too. A label or table cell drawn as a form a few thousand
/// times is read in full (#3120).
pub const MAX_FORM_VISITS: usize = 50_000;

/// One page's walk through the form XObjects it draws: how many it entered (the page's
/// [`MAX_FORM_VISITS`]), the bytes the page's content and forms may still decode to, and whether
/// a limit left a form unread.
pub(crate) struct FormBudget {
    visits: usize,
    decode: DecodeBudget,
    /// A form was left unread because it nests deeper than [`MAX_FORM_DEPTH`], comes past
    /// [`MAX_FORM_VISITS`] or past the decode budget: what it draws is missing from the walk.
    pub(crate) truncated: bool,
}

impl FormBudget {
    pub(crate) fn new(decode: DecodeBudget) -> Self {
        Self { decode, truncated: false, visits: 0 }
    }
    fn exhausted(&self, level: usize) -> bool {
        level >= MAX_FORM_DEPTH || self.visits >= MAX_FORM_VISITS || self.decode.remaining() == 0
    }
}
/// A form XObject a page draws: its object, content, resources, its matrix composed with the
/// CTM at the `Do`, and the clip its `/BBox` makes (page space, under that same matrix, so a
/// turned form keeps its turned box; a box of no area hides everything) if it has a valid one.
pub(crate) struct FormCall {
    pub(crate) obj: Option<craft_pdf::cos::ObjRef>,
    pub(crate) data: Vec<u8>,
    /// The form, and its `/Resources` when they are an object of their own, which is what
    /// [`FormCall::resources`] reads.
    form: Arc<Object>,
    own: Option<Arc<Object>>,
    pub(crate) ctm: Matrix,
    bbox: Option<Clip>,
}

impl FormCall {
    pub(crate) fn resources<'a>(&'a self, inherited: &'a Dict) -> &'a Dict {
        if let Some(resources) = self.own.as_deref().and_then(Object::as_dict) {
            return resources;
        }
        if let Object::Stream(raw) = self.form.as_ref()
            && let Some(Object::Dict(local)) = raw.dict.get(b"Resources")
        {
            return local;
        }
        inherited
    }
}
pub(crate) fn dict_in_place<'a>(doc: &Document, value: &'a Object, owner: &'a mut Option<Arc<Object>>) -> Option<&'a Dict> {
    if let Object::Ref(_) = value {
        return owner.insert(doc.resolve(value)).as_dict();
    }
    if let Object::Dict(dict) = value {
        return Some(dict);
    }
    None
}
pub(crate) fn resource_dict<'a>(doc: &Document, res: &'a Dict, key: &[u8], owner: &'a mut Option<Arc<Object>>) -> Option<&'a Dict> {
    let item = res.get(key)?;
    dict_in_place(doc, item, owner)
}
fn vector<const N: usize>(doc: &Document, dict: &Dict, key: &[u8]) -> Option<[f64; N]> {
    let entry = doc.resolve(dict.get(key)?);
    let values = entry.as_array()?;
    if values.len() != N {
        return None;
    }
    let mut numbers = [0.; N];
    for (slot, item) in numbers.iter_mut().zip(values) {
        *slot = doc.resolve(item).as_f64().filter(|n| n.is_finite())?
    }
    Some(numbers)
}
/// The form XObject `name` in `resources`, drawn with `ctm`. `None` for images, missing names
/// and forms already being read (`path`), and for forms nested too deep or past the page's
/// budget, which `budget` records as truncated; each form entered counts one visit.
pub(crate) fn form_call(
    doc: &Document,
    resources: &Dict,
    name: &[u8],
    ctm: Matrix,
    path: &[craft_pdf::cos::ObjRef],
    budget: &mut FormBudget,
) -> Option<FormCall> {
    if budget.truncated && budget.exhausted(path.len()) {
        return None;
    }
    let mut parent = None;
    let table = resource_dict(doc, resources, b"XObject", &mut parent)?;
    let id = table.get(name)?.as_ref()?;
    if path.contains(&id) {
        return None;
    }
    let form = doc.get(id);
    let Object::Stream(content) = &*form else { return None };
    let dict = &content.dict;
    if dict.name(b"Subtype") != Some(b"Form") {
        return None;
    }
    if budget.exhausted(path.len()) {
        budget.truncated = true;
        return None;
    }
    budget.visits += 1;
    let bytes = match budget.decode.decode(content) {
        Ok(bytes) => bytes,
        Err(_) if budget.decode.remaining() > 0 => vec![],
        Err(_) => {
            budget.truncated = true;
            return None;
        }
    };
    let transform = vector(doc, dict, b"Matrix").map_or(ctm, |values| Matrix(values).then(&ctm));
    let bbox = vector(doc, dict, b"BBox").and_then(|box_| region(&transform, box_)).map(|poly| if poly.is_empty() { vec![] } else { vec![poly] });
    let own = dict.get(b"Resources").and_then(Object::as_ref).map(|id| doc.get(id));
    Some(FormCall { form, data: bytes, obj: Some(id), own, bbox, ctm: transform })
}
struct Reader<'a> {
    doc: &'a Document,
    budget: FormBudget,
    output: Vec<TextLine>,
    ancestors: Vec<craft_pdf::cos::ObjRef>,
    serial: usize,
}
impl Reader<'_> {
    fn invoke(&mut self, call: (usize, Vec<u8>, Ts), outer: &Dict, parent: &mut Carry) -> Result<(), EditError> {
        let (op, name, mut state) = call;
        let Some(form) = form_call(self.doc, outer, &name, state.ctm, &self.ancestors, &mut self.budget) else { return Ok(()) };
        let Some(id) = form.obj else { return Ok(()) };
        state.ctm = form.ctm;
        if let Some(inside) = &form.bbox {
            state.clip = Some(if let Some(clip) = state.clip { clip_within(&clip, inside) } else { inside.clone() })
        }
        let seq = self.serial;
        self.serial += 1;
        let mut nested =
            Carry { ts: state, containers: parent.containers.clone(), at: parent.at.clone(), text_left: parent.text_left, ..Carry::new() };
        nested.at.push(op);
        self.ancestors.push(id);
        let commands = parse(&form.data).ops;
        let status = self.visit(&commands, form.resources(outer), &mut nested, &|_| seq);
        self.ancestors.pop();
        parent.text_left = nested.text_left;
        status
    }
    fn visit(&mut self, ops: &[Op], res: &Dict, carry: &mut Carry, stream: &dyn Fn(usize) -> usize) -> Result<(), EditError> {
        let mut calls = vec![];
        let mut owner = None;
        let empty = Dict::new();
        let attributes = resource_dict(self.doc, res, b"Properties", &mut owner).unwrap_or(&empty);
        let rows = interpret(self.doc, ops, res, &mut HashMap::new(), carry, Some(&mut calls), Some(attributes))?;
        let mut nested = calls.into_iter().peekable();
        let mut pen = None;
        for run in rows {
            while let Some(call) = nested.next_if(|(op, _, _)| *op < run.op) {
                self.invoke(call, res, carry)?;
                pen = None
            }
            if let Some(clip) = &run.state.clip
                && !clip_shows(run.rect, clip)
            {
                pen = None;
                continue;
            }
            let source = stream(run.op);
            accept(Mode::Read, &mut self.output, &mut pen, run, source)
        }
        for call in nested {
            self.invoke(call, res, carry)?
        }
        Ok(())
    }
}
pub(super) fn reading_lines(doc: &Document, page: usize) -> Result<(Vec<TextLine>, bool), EditError> {
    let page = page_dict(doc, page)?;
    let mut budget = DecodeBudget::page();
    let content = content_streams_within(doc, &page.dict, &mut budget)?;
    let mut reader = Reader { doc, serial: content.len(), budget: FormBudget::new(budget), output: vec![], ancestors: vec![] };
    let mut owner = None;
    let fallback = Dict::new();
    let res = resource_dict(doc, &page.dict, b"Resources", &mut owner).unwrap_or(&fallback);
    let joined = joined(&content);
    let ops = joined.parse().ops;
    let mut ctx = Carry::new();
    ctx.containers = super::containers::Containers::collect(doc, &ops, res).into();
    reader.visit(&ops, res, &mut ctx, &|i| ops.get(i).map_or(0, |cmd| joined.pieces_of(cmd).0))?;
    Mode::Read.finish(&mut reader.output);
    Ok((reader.output, reader.budget.truncated))
}
