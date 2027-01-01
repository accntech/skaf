//! Fix hairlines (Acrobat's Print production ▸ Fix Hairlines; Fix hairlines): strokes thinner
//! than a printer holds - zero-width lines, and lines whose width on the page, after every
//! transformation, is below a threshold - are given a chosen width. Page content and the Form
//! XObjects it draws are rewritten; Type 3 glyphs and tiling patterns on request.
//!
//! A form is rewritten for the scale and line width it is drawn under. One drawn under several
//! (or drawn by a page that is not being fixed) is rewritten as a copy for each use that needs
//! one, and the resources of what draws it point at the copy, so no other use changes.
//!
//! Type 3 glyphs and tiling patterns are each a content stream of their own, reached from the
//! resources of the page and of the forms it draws. They are rewritten in place, so a page
//! outside the run that uses one changes too; [`Fixed::elsewhere`] counts those.

use craft_pdf::cos::content::{Op, parse, serialize_ops};
use craft_pdf::cos::{Dict, Document, Name, ObjRef, Object, Stream};
use std::collections::{HashMap, HashSet};

use crate::page_streams::PageStreams;
use crate::{EditError, check, page_list};

/// The stream `r` holds, if it is one.
fn stream_of(doc: &Document, r: ObjRef) -> Option<Stream> {
    match &*doc.get(r) {
        Object::Stream(s) => Some(s.clone()),
        _ => None,
    }
}

/// What counts as a hairline and what it becomes, in points on the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Hairlines {
    /// Lines narrower than this (points, after the page's transformations) are replaced;
    /// zero-width lines always are. Acrobat's default is 0.003 in.
    pub narrower_than: f64,
    /// The width they are given (points on the page). Acrobat's default is 0.01 in.
    pub width: f64,
    /// Also the strokes inside Type 3 font glyphs.
    pub type3: bool,
    /// Also the strokes inside tiling patterns.
    pub patterns: bool,
}

impl Default for Hairlines {
    fn default() -> Self {
        Self { narrower_than: 0.003 * 72.0, width: 0.01 * 72.0, type3: false, patterns: false }
    }
}

impl Hairlines {
    /// The widest either width may be, in points: past this it is no hairline.
    pub const MAX_POINTS: f64 = 10.0;

    /// Whether both widths are numbers a run accepts: a width above 0, a threshold of 0 or
    /// more, neither past [`Self::MAX_POINTS`].
    pub fn in_range(&self) -> bool {
        (0.0..=Self::MAX_POINTS).contains(&self.narrower_than) && self.width > 0.0 && self.width <= Self::MAX_POINTS
    }
}

/// What a run changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fixed {
    /// Strokes given a new width.
    pub lines: usize,
    /// Pages on which something changed.
    pub pages: usize,
    /// Type 3 glyphs and tiling patterns changed that a page outside the run, or an
    /// annotation's appearance, also uses: what those draw changed too.
    pub elsewhere: usize,
}

/// The uniform scale a matrix applies to lengths (the geometric mean of its two axes).
fn scale_of(m: [f64; 6]) -> f64 {
    (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
}

fn mul(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    let linear = |x: f64, y: f64| [x * b[0] + y * b[2], x * b[1] + y * b[3]];
    let [xx, xy] = linear(a[0], a[1]);
    let [yx, yy] = linear(a[2], a[3]);
    let [tx, ty] = linear(a[4], a[5]);
    [xx, xy, yx, yy, tx + b[4], ty + b[5]]
}

const IDENTITY: [f64; 6] = [1., 0., 0., 1., 0., 0.];
fn matrix_at(doc: &Document, dict: &Dict, key: &[u8]) -> Option<[f64; 6]> {
    let source = doc.resolve(dict.get(key)?);
    let mut numbers = source.as_array()?.iter().filter_map(|v| doc.resolve(v).as_f64());
    let mut output = [0.; 6];
    for number in &mut output {
        *number = numbers.next()?;
    }
    numbers.next().is_none().then_some(output)
}
fn with_data(mut dict: Dict, data: &[u8]) -> Stream {
    for key in [b"Length".as_slice(), b"Filter", b"DecodeParms"] {
        dict.remove(key);
    }
    Stream::flate(dict, data)
}
/// The graphics state a stream leaves for the next one on the same page: CTM and line width,
/// with the q/Q stack, and whether a path is still being built.
#[derive(Clone, Debug)]
struct State {
    ctm: [f64; 6],
    width: f64,
    stack: std::collections::VecDeque<([f64; 6], f64)>,
    path: PathContinuation,
}

impl State {
    /// A stream drawn under `base` with line width `width` in effect.
    fn new(base: [f64; 6], width: f64) -> Self {
        Self { ctm: base, width, stack: Default::default(), path: PathContinuation::Closed }
    }
}

#[derive(Clone, Copy, Debug)]
enum PathContinuation {
    Closed,
    Open,
}

enum StrokePath {
    Closed,
    FromEarlierStream,
    StartedHere(usize),
}

impl StrokePath {
    fn finish(&mut self, paint_at: usize) -> Option<usize> {
        match std::mem::replace(self, Self::Closed) {
            Self::Closed => Some(paint_at),
            Self::StartedHere(start) => Some(start),
            Self::FromEarlierStream => None,
        }
    }
}

/// All a form's rewrite depends on: the scale it is drawn under and the line width in effect
/// at its `Do` (as bits, so it can be a map key).
type Key = (u64, u64);

fn key_of(ctm: [f64; 6], width: f64) -> Key {
    (scale_of(ctm).to_bits(), width.to_bits())
}

/// A Form XObject a stream draws: the resource name it is drawn by, the object, and the CTM
/// and line width at its `Do`.
struct Drawn {
    name: Name,
    r: ObjRef,
    ctm: [f64; 6],
    width: f64,
}

/// The names a stream's `Do`s are given instead, by the name they had and the key they are
/// drawn under.
type Renames = HashMap<(Name, Key), Name>;

/// How deep forms drawing forms are followed, and how many form rewrites one run makes; past
/// either, a form is drawn as it is.
const MAX_DEPTH: usize = 32;
const MAX_FORMS: usize = 4096;

/// The width `/name gs` sets, when its ExtGState has an `/LW`.
fn line_width_of(doc: &Document, gstates: Option<&Dict>, name: &[u8]) -> Option<f64> {
    let gs = doc.resolve(gstates?.get(name)?);
    let lw = gs.as_dict()?.get(b"LW")?;
    doc.resolve(lw).as_f64().filter(|w| w.is_finite())
}

/// Rewrite one content stream drawn under `state` (the CTM when it starts, scale only
/// matters), leaving in it the state at the stream's end. A thin stroke gets a `w` of its own
/// before its path begins (graphics-state operators are not allowed inside a path) and the
/// old width back after it is painted, so nothing else drawn changes width.
/// `forms` collects the Form XObjects it draws, with the CTM and width each is drawn under,
/// for the caller to rewrite in turn; a `Do` listed in `renames` draws the name given there.
/// Returns the new bytes when anything changed, and the count.
fn rewrite(
    data: &[u8],
    state: &mut State,
    h: &Hairlines,
    resources: Option<&Dict>,
    doc: &Document,
    forms: &mut Vec<Drawn>,
    renames: &Renames,
) -> (Option<Vec<u8>>, usize) {
    let mut ops = parse(data).ops;
    let group = |key: &[u8]| resources.and_then(|d| d.get(key)).map(|v| doc.resolve(v));
    let groups = group(b"ExtGState");
    let objects = group(b"XObject");
    let mut strokes = Vec::new();
    let mut renamed = false;
    let mut path = match state.path {
        PathContinuation::Closed => StrokePath::Closed,
        PathContinuation::Open => StrokePath::FromEarlierStream,
    };
    for (index, op) in ops.iter_mut().enumerate() {
        let code = op.op.as_slice();
        match code {
            b"q" => {
                if state.stack.len() == 512 {
                    state.stack.pop_front();
                }
                state.stack.push_back((state.ctm, state.width));
            }
            b"Q" => {
                if let Some(saved) = state.stack.pop_back() {
                    (state.ctm, state.width) = saved;
                }
            }
            b"cm" => {
                if let Some(m) = op.nums::<6>() {
                    state.ctm = mul(m, state.ctm);
                }
            }
            b"w" | b"gs" => {
                let width = if code == b"w" {
                    op.nums::<1>().map(|[w]| w)
                } else {
                    op.operands
                        .first()
                        .and_then(Object::as_name)
                        .and_then(|name| line_width_of(doc, groups.as_deref().and_then(Object::as_dict), name))
                };
                if let Some(value) = width {
                    state.width = value;
                }
            }
            b"m" | b"re" if matches!(path, StrokePath::Closed) => {
                path = StrokePath::StartedHere(index);
            }
            b"Do" => {
                let Some(Object::Name(name)) = op.operands.first_mut() else { continue };
                let Some(r) = objects.as_deref().and_then(Object::as_dict).and_then(|d| d.get(name)).and_then(Object::as_ref) else { continue };
                if !matches!(&*doc.get(r),Object::Stream(s) if s.dict.name(b"Subtype")==Some(b"Form")) {
                    continue;
                }
                forms.push(Drawn { name: name.clone(), r, ctm: state.ctm, width: state.width });
                if !renames.is_empty()
                    && let Some(new) = renames.get(&(name.clone(), key_of(state.ctm, state.width)))
                {
                    name.clone_from(new);
                    renamed = true;
                }
            }
            b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*" | b"f" | b"F" | b"f*" | b"n" => {
                let start = path.finish(index);
                if matches!(code, b"f" | b"F" | b"f*" | b"n") {
                    continue;
                }
                let scale = scale_of(state.ctm);
                if let Some(begin) = start
                    && scale > 0.
                    && (state.width <= 0. || scale * state.width < h.narrower_than)
                {
                    strokes.push((begin, index, h.width / scale, state.width));
                }
            }
            _ => {}
        }
    }
    state.path = match path {
        StrokePath::Closed => PathContinuation::Closed,
        StrokePath::FromEarlierStream | StrokePath::StartedHere(_) => PathContinuation::Open,
    };
    let fixed = strokes.len();
    if fixed == 0 {
        return (renamed.then(|| serialize_ops(&ops)), 0);
    }
    let mut result = Vec::with_capacity(ops.len() + 2 * fixed);
    let mut before = strokes.iter().peekable();
    let mut after = strokes.iter().peekable();
    let width_op = |w| Op::new("w", vec![Object::Real(w)]);
    for (index, op) in ops.into_iter().enumerate() {
        if let Some((_, _, w, _)) = before.next_if(|(start, ..)| *start == index) {
            result.push(width_op(*w));
        }
        result.push(op);
        if let Some((_, _, _, w)) = after.next_if(|(_, end, ..)| *end == index) {
            result.push(width_op(*w));
        }
    }
    (Some(serialize_ops(&result)), fixed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_stream_paths_keep_their_width_and_the_next_local_path_is_fixed() {
        let doc = Document::new_empty();
        let mut state = State::new(IDENTITY, 1.0);
        let mut forms = Vec::new();
        let renames = Renames::new();
        let mut stream = |bytes: &[u8]| rewrite(bytes, &mut state, &Hairlines::default(), None, &doc, &mut forms, &renames);

        assert_eq!(stream(b"q 0 w 0 0 m"), (None, 0));
        let (rewritten, fixed) = stream(b"10 10 l S 20 20 m 30 30 l S Q");
        assert_eq!(fixed, 1);
        let ops = parse(&rewritten.unwrap()).ops;
        let sequence: Vec<_> = ops.iter().map(|op| op.op.as_slice()).collect();
        assert_eq!(sequence, [b"l", b"S", b"w", b"m", b"l", b"S", b"w", b"Q"]);
        assert_eq!(ops[2].nums::<1>(), Some([0.72]));
        assert_eq!(ops[6].nums::<1>(), Some([0.0]));
        assert_eq!(stream(b"0 0 m 10 10 l S"), (None, 0));
    }
}

/// What a run keeps across pages.
struct Run {
    /// Each form already rewritten under a key, and the object drawn for it there.
    done: HashMap<(ObjRef, Key), ObjRef>,
    /// The forms drawn where this run does not rewrite: they are never changed in place.
    shared: HashSet<ObjRef>,
    /// The forms already drawn as themselves: `true` when rewritten in place, `false` when
    /// left as they were. Any other use that needs something else gets a copy.
    used: HashMap<ObjRef, bool>,
    /// Each form's stream as it was before the run.
    original: HashMap<ObjRef, Stream>,
    /// Form rewrites left.
    budget: usize,
}

/// The XObjects (forms and images, and those the forms draw), tiling patterns and Type 3
/// glyphs that the pages not in `pages` use, and those any page's annotation appearances use
/// (this run does not rewrite them): rewriting one of those in place would change what they
/// show.
fn drawn_elsewhere(doc: &Document, pages: &[usize]) -> HashSet<ObjRef> {
    crate::page_streams::shared_drawings(doc, pages, true)
}

/// A name for another copy drawn by `name` that `xobjects` does not hold yet.
fn fresh_name(xobjects: &Dict, name: &[u8], next: &mut usize) -> Name {
    use std::io::Write;
    let mut candidate = name.to_vec();
    candidate.extend(b"_hl");
    let prefix = candidate.len();
    loop {
        let number = *next;
        *next = next.saturating_add(1);
        candidate.truncate(prefix);
        let _ = write!(candidate, "{number}");
        if !xobjects.contains(&candidate) {
            return candidate;
        }
    }
}

/// Rewrite one drawing context - a page's streams, or a form's - that starts in `start`, and
/// the forms it draws. Returns each stream's new bytes (`None` where it did not change), the
/// strokes fixed (in the forms too), and the `/XObject` dictionary for the context's resources
/// when its names must now point at other objects.
fn fix_context(
    doc: &mut Document,
    run: &mut Run,
    h: &Hairlines,
    data: &[Vec<u8>],
    start: &State,
    resources: Option<&Dict>,
    depth: usize,
) -> (Vec<Option<Vec<u8>>>, usize, Option<Dict>) {
    let pass = |doc: &Document, renames: &Renames, drawn: &mut Vec<Drawn>| {
        let mut state = start.clone();
        let mut fixed = 0;
        let streams = data
            .iter()
            .map(|bytes| {
                let (update, n) = rewrite(bytes, &mut state, h, resources, doc, drawn, renames);
                fixed += n;
                update
            })
            .collect::<Vec<_>>();
        (streams, fixed)
    };
    let mut drawn = Vec::new();
    let (mut updates, mut fixed) = pass(doc, &Renames::new(), &mut drawn);
    if drawn.is_empty() {
        return (updates, fixed, None);
    }
    let Some(mut objects) = resources.and_then(|d| d.get(b"XObject")).map(|v| doc.resolve(v)).and_then(|v| v.as_dict().cloned()) else {
        return (updates, fixed, None);
    };
    let mut visited = HashSet::new();
    let mut groups: Vec<(Name, Vec<(Key, ObjRef)>)> = Vec::new();
    let mut indices = HashMap::new();
    for draw in drawn {
        let key = key_of(draw.ctm, draw.width);
        if !visited.insert((draw.name.clone(), key)) {
            continue;
        }
        let (id, n) = fix_form(doc, run, h, draw.r, draw.ctm, draw.width, depth + 1);
        fixed += n;
        let index = *indices.entry(draw.name.clone()).or_insert_with(|| {
            let i = groups.len();
            groups.push((draw.name, Vec::new()));
            i
        });
        groups[index].1.push((key, id));
    }
    let mut renames = Renames::new();
    let mut repointed = false;
    for (original, uses) in groups {
        let mut suffix = 1;
        let mut names = HashMap::new();
        for (key, id) in uses {
            let first = names.is_empty();
            let name = names.entry(id).or_insert_with(|| {
                let name = if first { original.clone() } else { fresh_name(&objects, &original, &mut suffix) };
                if objects.get(&name).and_then(Object::as_ref) != Some(id) {
                    objects.set(name.clone(), Object::Ref(id));
                    repointed = true;
                }
                name
            });
            if *name != original {
                renames.insert((original.clone(), key), name.clone());
            }
        }
    }
    if !renames.is_empty() {
        updates = pass(doc, &renames, &mut Vec::new()).0;
    }
    (updates, fixed, repointed.then_some(objects))
}

/// The object `r` is drawn as under `ctm` with line width `width` in effect, rewritten for
/// them, and the strokes that rewrite fixed. It is `r` itself, rewritten in place, unless
/// something else draws `r` differently; then it is a copy.
fn fix_form(doc: &mut Document, run: &mut Run, h: &Hairlines, r: ObjRef, ctm: [f64; 6], width: f64, depth: usize) -> (ObjRef, usize) {
    let usage = (r, key_of(ctm, width));
    if let Some(target) = run.done.get(&usage) {
        return (*target, 0);
    }
    if run.budget == 0 || depth > MAX_DEPTH {
        return (r, 0);
    }
    run.budget -= 1;
    run.done.insert(usage, r);
    let stream = match run.original.entry(r) {
        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::hash_map::Entry::Vacant(entry) => {
            let Some(s) = stream_of(doc, r) else {
                return (r, 0);
            };
            entry.insert(s)
        }
    }
    .clone();
    let Ok(bytes) = stream.decoded() else {
        return (r, 0);
    };
    let own = stream.dict.get(b"Resources").map(|v| doc.resolve(v));
    let own = own.as_deref().and_then(Object::as_dict);
    let base = matrix_at(doc, &stream.dict, b"Matrix").map_or(ctm, |m| mul(m, ctm));
    let (mut changed, fixed, xo) = fix_context(doc, run, h, &[bytes], &State::new(base, width), own, depth);
    let content = changed.pop().flatten();
    let rewritten = content.is_some() || xo.is_some();
    let mut form = stream;
    if let Some(resources) = xo {
        let mut d = own.cloned().unwrap_or_default();
        d.set(b"XObject".to_vec(), Object::Dict(resources));
        form.dict.set(b"Resources".to_vec(), Object::Dict(d));
    }
    if let Some(data) = content {
        form = with_data(form.dict, &data);
    }
    let copy = if rewritten { run.shared.contains(&r) || run.used.contains_key(&r) } else { run.used.get(&r) == Some(&true) };
    let id = if copy {
        doc.add(Object::Stream(form))
    } else {
        run.used.insert(r, rewritten);
        if rewritten {
            doc.set(r, Object::Stream(form));
        }
        r
    };
    run.done.insert(usage, id);
    (id, fixed)
}

/// Fix the hairlines on `pages` (0-based). Each page's content, and each Form XObject it draws
/// (for the scale and line width it is drawn under), is rewritten where a stroke is thinner
/// than `h.narrower_than` points on the page. A form drawn under more than one, or drawn by a
/// page not in `pages` or by an annotation's appearance, is rewritten as a copy for the uses
/// that need one, and the page's (or drawing form's) resources point at the copy; a resource
/// dictionary other pages share is not changed. Type 3 glyphs and tiling patterns are rewritten
/// in place, once, at a nominal scale (see `fix_in_resources`), and those other uses of them are
/// counted in [`Fixed::elsewhere`].
pub fn fix_hairlines(doc: &mut Document, pages: &[usize], h: &Hairlines) -> Result<Fixed, EditError> {
    let tree = page_list(doc);
    check(pages, tree.len())?;
    if !h.in_range() {
        return Err(EditError::Invalid(format!("the hairline widths must be numbers of points, above 0 and at most {}", Hairlines::MAX_POINTS)));
    }
    let mut run =
        Run { done: HashMap::new(), shared: drawn_elsewhere(doc, pages), used: HashMap::new(), original: HashMap::new(), budget: MAX_FORMS };
    let mut visited = HashSet::new();
    let mut procedures = HashSet::new();
    let mut total = Fixed::default();
    for &index in pages {
        let original = &tree[index];
        let refreshed = (!visited.insert(original.obj)).then(|| page_list(doc).get(index).cloned()).flatten();
        let page = refreshed.as_ref().unwrap_or(original);
        let local = page.dict.get(b"Resources").map(|v| doc.resolve(v));
        let resources = local.as_deref().and_then(Object::as_dict);
        let previous = total.lines;
        if let Some(streams) = PageStreams::read(doc, &page.dict) {
            let (updates, n, objects) = fix_context(doc, &mut run, h, &streams.data, &State::new(IDENTITY, 1.), resources, 0);
            streams.write(doc, page.obj, updates)?;
            if let Some(objects) = objects {
                let mut own = resources.cloned().unwrap_or_default();
                own.set(b"XObject".to_vec(), Object::Dict(objects));
                doc.update_dict(page.obj, |d| d.set(b"Resources".to_vec(), Object::Dict(own)))?;
            }
            total.lines += n;
        }
        if h.type3 || h.patterns {
            for scope in resources_below(doc, resources) {
                total.lines += fix_in_resources(doc, Some(&scope), h, &mut procedures, &run.shared, &mut total.elsewhere)?;
            }
        }
        total.pages += usize::from(total.lines > previous);
    }
    Ok(total)
}

/// `resources` and the resources of every form they reach (a form that names none uses its
/// parent's), each once.
fn resources_below(doc: &Document, resources: Option<&Dict>) -> Vec<Dict> {
    let mut queue = std::collections::VecDeque::from_iter(resources.cloned());
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    while let Some(res) = queue.pop_front() {
        let xobjects = res.get(b"XObject").map(|v| doc.resolve(v));
        for id in xobjects.as_deref().and_then(Object::as_dict).into_iter().flat_map(Dict::iter).filter_map(|(_, o)| o.as_ref()) {
            if !seen.insert(id) {
                continue;
            }
            let stream = doc.get(id);
            if let Object::Stream(s) = &*stream
                && s.dict.name(b"Subtype") == Some(b"Form")
                && let Some(inner) = s.dict.get(b"Resources").map(|v| doc.resolve(v))
                && let Some(d) = inner.as_dict()
            {
                queue.push_back(d.clone());
            }
        }
        result.push(res);
    }
    result
}

/// Strokes inside Type 3 glyph procedures and tiling patterns of `resources`, on request. Their
/// drawing scale is the font matrix or the pattern matrix (the text size and placement are
/// not known here, so the glyph's own scale stands in). They are rewritten in place, once per
/// run: a pattern's space is set by its matrix whatever CTM it is painted under, and a glyph
/// is measured at a nominal size, so there is no per-use scale to make a copy for. The forms
/// they draw are not followed. Each one changed that is in `shared` is added to `elsewhere`.
fn fix_in_resources(
    doc: &mut Document,
    resources: Option<&Dict>,
    h: &Hairlines,
    done: &mut HashSet<ObjRef>,
    shared: &HashSet<ObjRef>,
    elsewhere: &mut usize,
) -> Result<usize, EditError> {
    let Some(res) = resources else {
        return Ok(0);
    };
    let mut targets = Vec::new();
    for category in [b"Font".as_slice(), b"Pattern"] {
        if (category == b"Font" && !h.type3) || (category == b"Pattern" && !h.patterns) {
            continue;
        }
        let entries = res.get(category).map(|v| doc.resolve(v));
        for (_, entry) in entries.as_deref().and_then(Object::as_dict).into_iter().flat_map(Dict::iter) {
            let value = doc.resolve(entry);
            let Some(d) = value.as_dict() else {
                continue;
            };
            if category == b"Font" && d.name(b"Subtype") == Some(b"Type3") {
                let base = matrix_at(doc, d, b"FontMatrix").map_or([0.01, 0., 0., 0.01, 0., 0.], |m| mul(m, [10., 0., 0., 10., 0., 0.]));
                let glyphs = d.get(b"CharProcs").map(|v| doc.resolve(v));
                targets.extend(
                    glyphs.as_deref().and_then(Object::as_dict).into_iter().flat_map(Dict::iter).filter_map(|(_, v)| Some((v.as_ref()?, base))),
                );
            } else if category == b"Pattern"
                && matches!(&*value, Object::Stream(_))
                && d.int(b"PatternType") == Some(1)
                && let Some(id) = entry.as_ref()
            {
                targets.push((id, matrix_at(doc, d, b"Matrix").unwrap_or(IDENTITY)));
            }
        }
    }
    let mut total = 0;
    for (id, base) in targets {
        if !done.insert(id) {
            continue;
        }
        let value = doc.get(id);
        let Object::Stream(s) = &*value else {
            continue;
        };
        let Ok(data) = s.decoded() else {
            continue;
        };
        let local = s.dict.get(b"Resources").map(|v| doc.resolve(v));
        let (update, n) =
            rewrite(&data, &mut State::new(base, 1.), h, local.as_deref().and_then(Object::as_dict), doc, &mut Vec::new(), &Renames::new());
        if let Some(bytes) = update {
            doc.set(id, Object::Stream(with_data(s.dict.clone(), &bytes)));
            total += n;
            *elsewhere += usize::from(n != 0 && shared.contains(&id));
        }
    }
    Ok(total)
}
