//! The content interpreter that applies (or verifies) redaction on one content scope: a page's
//! streams or a form XObject's.
//!
//! It tracks just enough graphics state to place every glyph, image and path in user space:
//! the CTM stack, the text state (font, size, spacing, scaling, rise, leading) and the text
//! matrices. In apply mode it rewrites the operators:
//! - text: glyphs whose boxes overlap a region are cut out of `Tj`/`TJ`/`'`/`"`, replaced by a
//!   `TJ` displacement of the same width so the remaining text stays exactly where it was;
//! - images: fully covered → the `Do` is removed; partly covered → the covered pixels are
//!   cleared in a copy of the image (or the image is removed when its codec can't be re-encoded);
//!   inline images under a region are removed;
//! - vectors: fully covered paths are removed; partly covered ones are clipped so nothing shows
//!   inside the regions; shadings are clipped the same way;
//! - form XObjects under a region are rewritten recursively into new objects (copy-on-write, so
//!   other pages using the original are untouched).
//!
//! In verify mode nothing changes; glyphs and inline images that still overlap a region are
//! counted.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use craft_pdf::cos::content::{Matrix, Op, Pieces, contains, num, overlaps, serialize_ops, string};
use craft_pdf::cos::{CosError, DecodeBudget, Dict, Document, ImageBudget, MAX_PAGE_FORMS, ObjRef, Object, Stream};

use crate::{RedactError, Report, image, page_streams, tags};
use baya_pdf_fonts::pdf::Metrics;

mod layers;
mod prune;

use layers::strip_hidden_layers;
use prune::{clip_out, prune_form_resources};
pub(crate) use prune::{
    prune, prune_patterns, prune_properties, resource_holders, resource_ops, unlink_doomed, unlink_pruned_patterns, unlink_undrawn, walk_resources,
};

/// How deep this pass follows form XObjects. A form past it is removed rather than walked, which
/// is the fail-safe choice for a redaction -- marked content inside a form we cannot read would
/// otherwise survive -- but it also removes whatever else that form drew, marked or not. So the
/// limit has to reach as deep as anything the reader can see: the renderer follows forms to 50
/// (`MAX_NESTED_INTERPRETATION_DEPTH`) and so does Edit text's reader (`text::MAX_FORM_DEPTH`).
/// At 12, a page with a 13-deep chain lost the text of its innermost form even with nothing in it
/// marked (#3645); past 50 nothing is drawn by any of the three, so removing it costs nothing
/// visible.
pub(crate) const MAX_DEPTH: usize = 50;

// A form a reader still shows must be walkable here, or a redaction removes content that is
// visible; the build says so rather than a test, so the two limits cannot drift apart.
const _: () = assert!(MAX_DEPTH >= baya_pdf_edit::text::MAX_FORM_DEPTH);
/// Bounds on the removed text collected for the metadata check (#2448).
const MAX_RUNS: usize = 100_000;
const MAX_RUN_BYTES: usize = 64 * 1024;
/// The removed text kept for the whole document, in bytes. A glyph's `/ToUnicode` text has no
/// length limit, so a short content stream can make many runs of nearly [`MAX_RUN_BYTES`] each,
/// on every page; past this the rest is not kept and the metadata check fails closed, as for
/// any other text it couldn't keep (review on #2539).
pub(crate) const MAX_REMOVED_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Apply,
    Verify,
}

/// A run of glyphs cut out under a region, kept for the redaction proof
/// ([`Snapshot::capture`](crate::verify::Snapshot::capture)).
pub(crate) struct Removed {
    /// Index of the region (in `Scope::rects`) the run lay under.
    pub(crate) rect: usize,
    /// The character codes as they stood in the string.
    pub(crate) raw: Vec<u8>,
    /// What the font says they showed (codes without a known meaning are left out).
    pub(crate) text: String,
    /// How many character codes the run holds (a composite font's codes are several bytes).
    pub(crate) codes: usize,
    /// Which text operator showed it, counted from the start of the page.
    pub(crate) op: usize,
    /// Where in that operator it starts: the operand's place in a `TJ` array, and the byte in it.
    pub(crate) at: (usize, usize),
}

/// What a font resource name stands for: its metrics, whether it writes vertically, whether it is
/// a Type 3 font without resources, and its Type 3 glyph shift.
#[derive(Clone)]
struct FontEntry {
    metrics: Rc<Metrics>,
    vertical: bool,
    inherits: bool,
    shift: Option<Matrix>,
}

impl FontEntry {
    fn read(doc: &Document, value: Option<&Object>, fallback: &Rc<Metrics>) -> Self {
        let entry = value.and_then(|font| {
            crate::read_value(doc, font, |font| {
                let dictionary = font.as_dict()?;
                Some(Self {
                    metrics: Rc::new(Metrics::from_dict(doc, dictionary)),
                    vertical: is_vertical(doc, dictionary),
                    inherits: type3_without_resources(doc, dictionary),
                    shift: type3_glyph_shift(doc, dictionary),
                })
            })
        });
        entry.unwrap_or_else(|| Self { metrics: fallback.clone(), vertical: false, inherits: false, shift: None })
    }

    fn set(&self, graphics: &mut Gs) {
        graphics.font = self.metrics.clone();
        graphics.vertical = self.vertical;
        graphics.type3_inherits = self.inherits;
        graphics.glyph_shift = self.shift;
    }
}

#[derive(Clone)]
struct Gs {
    ctm: Matrix,
    font: Rc<Metrics>,
    /// The current font writes vertically (a Type0 font with an `-V` encoding or a CMap whose
    /// `/WMode` is 1). Glyph layout here is horizontal, so such text cannot be placed under a
    /// region; apply fails closed when it meets any (see `show`).
    vertical: bool,
    size: f64,
    char_spacing: f64,
    word_spacing: f64,
    render_mode: i64,
    scale: f64,
    leading: f64,
    rise: f64,
    /// A Type 3 font's `/FontMatrix` less its scale: the skew and translation, in text space per
    /// unit of font size, that the metrics' box leaves out.
    glyph_shift: Option<Matrix>,
    /// The stroke parameters that widen a painted path beyond its construction points.
    line_width: f64,
    miter_limit: f64,
    line_join: i64,
    /// `J` / ExtGState `/LC`: a projecting square cap (2) reaches past the endpoint's corner.
    line_cap: i64,
    /// The tiling or shading pattern selected as the fill colour (`/Name scn`), and as the stroke
    /// colour (`/Name SCN`). Part of the graphics state, so `q`/`Q` save and restore them with
    /// everything else. A pattern's cell is a content stream of its own and this pass does not
    /// enter it, so a pattern whose only painting was removed has to leave the page's resources
    /// or its drawing stays in the file (#3647).
    fill_pattern: Option<Vec<u8>>,
    stroke_pattern: Option<Vec<u8>>,
    /// The current font is a Type 3 font without `/Resources`: its glyph descriptions look their
    /// names up in this scope's resources (ISO 32000-2 §9.6.4), so a shown glyph may paint with
    /// any of this scope's patterns.
    type3_inherits: bool,
}

/// What processing a scope produced.
#[derive(Default)]
pub(crate) struct Output {
    /// The rewritten streams (`None` = unchanged).
    pub streams: Vec<Option<Vec<u8>>>,
    /// New XObjects the rewritten content refers to: (resource name, object).
    pub xobjects: Vec<(Vec<u8>, ObjRef)>,
    /// Resource names whose `Do` this scope dropped or pointed at a cleaned copy, so the caller
    /// can unlink the original from the resource dictionary (a full save keeps whatever is still
    /// referenced, which would otherwise retain the removed image or form bytes).
    pub replaced: Vec<Vec<u8>>,
    /// The original objects behind `replaced`, nested scopes included. Other resource
    /// dictionaries may name them too (an inherited or shared /Resources, or the caller's when a
    /// form has none of its own): [`unlink_doomed`] removes those entries.
    pub doomed: Vec<ObjRef>,
    /// Pattern resource names a painting operator that survived the rewrite still uses. A name
    /// this scope saw selected but never painted with afterwards is pruned from the page's
    /// `/Resources /Pattern`, so a cell whose only drawing was redacted does not stay in the
    /// saved file (#3647).
    pub patterns_seen: Vec<Vec<u8>>,
    pub patterns_painted: Vec<Vec<u8>>,
    /// A Type 3 glyph without resources of its own was shown in this scope or a nested form,
    /// through a font set by `Tf` or an ExtGState: which of the page's patterns it paints with is
    /// not tracked, so the page keeps them all.
    pub keeps_all_patterns: bool,
    /// Original property values retired by this scope or a nested form. Other resource holders
    /// may still name them; unlink only entries no surviving content uses.
    pub retired_properties: Vec<Object>,
    /// Glyphs / inline images still overlapping a region (verify mode).
    pub residue: usize,
    /// Apply mode met vertical-writing text (which it cannot remove) while a redaction region was
    /// in force: the operation must fail closed rather than leave that text under the mark.
    pub vertical: bool,
    /// Apply mode met text in a font whose CMap dropped codespace ranges while a redaction region
    /// was in force: which text its strings hold is a guess, so the operation must fail closed.
    pub dropped_codes: bool,
    /// The content holds an inline image the renderer reads no image for
    /// ([`craft_pdf::cos::content::Parsed::ambiguous_images`]): what this scope placed after it may not
    /// be what the page shows, so a redaction must not trust it.
    pub ambiguous: bool,
    /// The content holds bytes the parser can't read ([`craft_pdf::cos::content::Parsed::skipped`]), in
    /// this scope or a nested form: the walk reads past them, so text they hide (a stray `)` in a
    /// `TJ` array, say), which other readers may still draw, is neither found nor removed, and a
    /// rewrite would drop the bytes but keep the strings. A redaction must not trust it.
    pub unparsed: bool,
    pub tag_changes: Vec<(ObjRef, ObjRef, HashSet<i64>, HashSet<i64>)>,
    pub error: Option<RedactError>,
}

pub(crate) struct Scope<'a> {
    pub rects: &'a [[f64; 4]],
    pub mode: Mode,
    pub report: &'a mut Report,
    /// What the images it clears may spend, shared by all the pages of a run.
    pub images: &'a mut ImageBudget,
    fallback_metrics: Rc<Metrics>,
    /// Sanitize: remove hidden text (invisible render modes, or wholly outside this page box).
    pub hidden_text: Option<[f64; 4]>,
    /// Sanitize: optional content groups that are off; content marked with them is removed.
    pub hidden_layers: HashSet<ObjRef>,
    /// Whether this pass is evaluating optional-content rules. An empty off set is meaningful:
    /// policies such as `/AllOff` can still hide content when every group is on.
    pub layers_enabled: bool,
    /// Off groups referenced by optional content that remains visible and therefore still needs
    /// its original default state after sanitization.
    pub retained_off_layers: HashSet<ObjRef>,
    /// Cache membership results so repeated blocks cannot repeatedly walk hostile expressions.
    ocmd_cache: HashMap<ObjRef, bool>,
    /// Direct `/OC` dictionaries on XObjects have no object reference of their own. Cache them
    /// by the containing XObject so repeated `Do` calls share the same bounded evaluation.
    xobject_oc_cache: HashMap<ObjRef, bool>,
    /// Content removed from hidden layers (blocks and XObjects).
    pub layer_blocks: usize,
    /// Per font resource name: its metrics, whether it writes vertically, and whether it is a
    /// Type 3 font without resources (reading a CMap program for that once, not at every `Tf`),
    /// and its Type 3 glyph shift.
    fonts: HashMap<Vec<u8>, FontEntry>,
    /// Per ExtGState name: the same for its `/Font` entry. A map of its own: a font resource name
    /// can hold any byte (`#00` is a null byte), so no key in `fonts` is free of a clash.
    gs_fonts: HashMap<Vec<u8>, Option<(FontEntry, f64)>>,
    /// Apply: the text of the glyphs removed under the regions, one entry per run of adjacent
    /// glyphs (#2448), so the document's metadata can be checked for it. Call [`Scope::flush`]
    /// after processing to close the last run.
    pub removed_text: Vec<String>,
    /// Some removed text was not kept (too many runs, or a run too long): the metadata check
    /// can't search for it and must fail closed.
    pub removed_cut: bool,
    /// Bytes of removed text this scope may still keep: what is left of the document's
    /// [`MAX_REMOVED_BYTES`] (see [`Scope::with_removed_room`]).
    pub removed_room: usize,
    /// The run being collected, and where its last glyph ended (device space) with its height.
    run: String,
    run_end: Option<((f64, f64), f64)>,
    /// Collects the glyph runs removed under a region in apply mode (`None` = not collected).
    /// The redaction proof's snapshot is what sets it: it must know what applying is about to
    /// remove, by the interpreter's own judgement, without trusting anything else to it.
    pub removed: Option<Vec<Removed>>,
    /// How many text operators have been shown, for [`Removed::op`].
    shown: usize,
    next_object_name: usize,
    depth: usize,
    /// Form entries and decoded bytes left for this page, its content streams already charged:
    /// shared forms drawn from other shared forms would otherwise multiply the work with every
    /// level.
    budget: DecodeBudget,
}

impl<'a> Scope<'a> {
    /// A scope whose form walk spends `budget`, what is left of the page's allowance after its
    /// content streams were decoded.
    pub fn new(rects: &'a [[f64; 4]], mode: Mode, report: &'a mut Report, budget: DecodeBudget, images: &'a mut ImageBudget) -> Self {
        Scope {
            rects,
            mode,
            report,
            images,
            fallback_metrics: Rc::new(Metrics::fallback()),
            hidden_text: None,
            hidden_layers: HashSet::new(),
            layers_enabled: false,
            retained_off_layers: HashSet::new(),
            ocmd_cache: HashMap::new(),
            xobject_oc_cache: HashMap::new(),
            layer_blocks: 0,
            removed_text: Vec::new(),
            removed_cut: false,
            removed_room: MAX_REMOVED_BYTES,
            run: String::new(),
            run_end: None,
            removed: None,
            shown: 0,
            fonts: HashMap::new(),
            gs_fonts: HashMap::new(),
            next_object_name: 1,
            depth: 0,
            budget,
        }
    }

    /// What is left of the page's allowance once the content is walked, for the cleanups after it
    /// that read the forms drawing through the page's resources ([`prune`]) to go on spending.
    pub(crate) fn into_budget(self) -> DecodeBudget {
        self.budget
    }

    /// Keep at most `room` bytes of removed text: what earlier pages left of the document's
    /// [`MAX_REMOVED_BYTES`].
    pub fn with_removed_room(mut self, room: usize) -> Self {
        self.removed_room = room;
        self
    }

    /// Close the run of removed text being collected.
    pub fn flush(&mut self) {
        self.run_end = None;
        if self.run.trim().is_empty() {
            // Whitespace-only runs can reuse their buffer on the next glyph.
            self.run.clear();
            return;
        }
        let size = self.run.len();
        match self.removed_room.checked_sub(size) {
            Some(remaining) if self.removed_text.len() < MAX_RUNS => {
                self.removed_room = remaining;
                self.removed_text.push(std::mem::take(&mut self.run));
            }
            _ => {
                self.removed_cut = true;
                self.run.clear();
            }
        }
    }

    /// Note a removed glyph's text: `origin` and `end` are where it starts and ends in device
    /// space, `height` its size there. A glyph that starts where the last one ended continues the
    /// run, one a little further along the line is a new word of it, and anything else starts a
    /// new run, so separate marks don't join their text.
    fn removed(&mut self, text: &str, origin: (f64, f64), end: (f64, f64), height: f64) {
        let mut separating_space = false;
        if let Some((previous, previous_height)) = self.run_end {
            let gap = (origin.0 - previous.0).hypot(origin.1 - previous.1);
            let scale = previous_height.max(height);
            if gap > 1.5 * scale || !gap.is_finite() || !scale.is_finite() {
                self.flush();
            } else {
                separating_space = gap > 0.15 * scale && !self.run.ends_with(char::is_whitespace);
            }
        }
        let required = text.len().saturating_add(usize::from(separating_space));
        if required <= MAX_RUN_BYTES.saturating_sub(self.run.len()) {
            if separating_space {
                self.run.push(' ');
            }
            self.run.push_str(text);
        } else {
            self.removed_cut = true;
        }
        self.run_end = Some((end, height));
    }

    /// Sanitizing visits every form XObject (not only those under a region).
    fn everywhere(&self) -> bool {
        self.hidden_text.is_some() || self.layers_enabled
    }

    fn hits(&self, b: [f64; 4]) -> bool {
        self.rects.iter().any(|r| overlaps(*r, b, 0.0))
    }

    fn covered(&self, b: [f64; 4]) -> bool {
        self.rects.iter().any(|r| contains(*r, b, 0.01))
    }
}

fn res_dict(doc: &Document, res: &Dict, key: &[u8]) -> Dict {
    res.get(key).map(|o| doc.resolve(o)).and_then(|o| o.as_dict().cloned()).unwrap_or_default()
}

/// Does this font write vertically? Only a Type0 (composite) font can: its `/Encoding` is a
/// predefined CMap name ending in `-V` (Identity-V and the like), or an embedded CMap stream
/// that is vertical (ISO 32000-2 §9.7.5).
fn is_vertical(doc: &Document, font: &Dict) -> bool {
    let Some(encoding) = font.get(b"Encoding") else { return false };
    let composite = font.get(b"Subtype").is_some_and(|value| crate::read_value(doc, value, |value| value.as_name() == Some(b"Type0")));
    composite
        && crate::read_value(doc, encoding, |encoding| match encoding {
            Object::Name(name) => name.ends_with(b"-V"),
            Object::Stream(program) => cmap_vertical(doc, program, 0),
            _ => false,
        })
}

/// What a Type 3 font's `/FontMatrix` does to a glyph beyond what the metrics already hold: its
/// horizontal translation `e` and its `c` skew, as a matrix on a box in text space per unit of
/// font size. The metrics' vertical extent already carries `b`, `d` and `f`, so they are left
/// out here: applying them again would reach past the glyph. The renderer applies the whole matrix, so a box from the scale alone can lie beside the glyph a
/// mark covers. The glyph's own extent stays the metrics' box, not the font's `/FontBBox`, which
/// can span far more than a glyph (or lie on the other side of the baseline).
fn type3_glyph_shift(doc: &Document, font: &Dict) -> Option<Matrix> {
    if font.name(b"Subtype") != Some(b"Type3".as_slice()) {
        return None;
    }
    let value = font.get(b"FontMatrix")?;
    crate::read_value(doc, value, |matrix| {
        let mut numbers = matrix.as_array()?.iter().filter_map(|entry| crate::read_value(doc, entry, Object::as_f64));
        let horizontal = numbers.next()?;
        numbers.next()?;
        let skew = numbers.next()?;
        let vertical = numbers.next()?;
        let offset = numbers.next()?;
        numbers.next()?;
        (horizontal != 0.0 && vertical != 0.0 && numbers.next().is_none()).then(|| Matrix([1.0, 0.0, skew / vertical, 1.0, offset, 0.0]))
    })
}

/// Largest embedded CMap program read for its writing mode; a larger one counts as vertical.
const MAX_CMAP_PROGRAM: usize = 4 << 20;

/// Whether an embedded CMap writes vertically: its dictionary's `/WMode`, its program's
/// `/WMode … def`, or a vertical CMap it uses (`/UseCMap`, or `usecmap` in the program). The
/// renderer reads the program, not only the dictionary. Anything that can't be read fully counts
/// as vertical, so redaction refuses rather than place the text horizontally.
fn cmap_vertical(doc: &Document, s: &Stream, depth: usize) -> bool {
    let declared = s.dict.get(b"WMode").and_then(|mode| crate::read_value(doc, mode, Object::as_int));
    if declared.is_some_and(|mode| mode != 0) {
        return true;
    }
    let Ok(data) = DecodeBudget::new(MAX_CMAP_PROGRAM, usize::MAX).decode_strict(doc, s) else { return true };
    let mut read = craft_pdf::cos::content::ops(&data);
    for op in read.by_ref() {
        let uses_vertical = match op.op.as_slice() {
            b"def" if op.name(0) == Some(b"WMode") => op.num(1).is_none_or(|mode| mode != 0.0),
            b"usecmap" => op.name(0).is_some_and(|name| name.ends_with(b"-V")),
            _ => false,
        };
        if uses_vertical {
            return true;
        }
    }
    if read.skipped() != 0 {
        return true;
    }
    s.dict.get(b"UseCMap").is_some_and(|parent| {
        crate::read_value(doc, parent, |parent| match parent {
            Object::Name(name) => name.ends_with(b"-V"),
            Object::Stream(stream) => depth >= 8 || cmap_vertical(doc, stream, depth + 1),
            _ => false,
        })
    })
}

fn fresh_name(scope: &mut Scope<'_>, xobjects: &Dict) -> Vec<u8> {
    loop {
        let name = format!("PCRedacted{}", scope.next_object_name).into_bytes();
        scope.next_object_name += 1;
        if !xobjects.contains(&name) {
            return name;
        }
    }
}

struct GlyphBox {
    bounds: [f64; 4],
    overlap: Option<[f64; 2]>,
}

impl GlyphBox {
    fn new(bounds: [f64; 4]) -> Self {
        let width = bounds[2] - bounds[0];
        let height = bounds[3] - bounds[1];
        let overlap = (!(width < 0.01 || height < 0.01)).then(|| [(width * 0.2).min(1.0), (height * 0.2).min(1.0)]);
        Self { bounds, overlap }
    }

    fn reaches(&self, area: &[f64; 4], origin: (f64, f64)) -> bool {
        let [left, bottom, right, top] = *area;
        match self.overlap {
            Some([x, y]) => self.bounds[2].min(right) - self.bounds[0].max(left) > x && self.bounds[3].min(top) - self.bounds[1].max(bottom) > y,
            None => origin.0 >= left && origin.0 <= right && origin.1 >= bottom && origin.1 <= top,
        }
    }
}

struct RemovedRun {
    start: usize,
    end: usize,
    codes: usize,
}

/// Record the patterns an operator paints with, so [`prune_patterns`] keeps them. Only path
/// painting knows exactly what it draws and whether the paint survived; text, images and forms
/// are recorded as they are met, which can keep a pattern whose paint was in fact all redacted,
/// and with it the pattern's cell. A cell that carries text or images is then refused by
/// `pattern_guard`; a vector-only cell stays in the file though nothing shows it
/// (`a_pattern_painted_only_by_redacted_text_keeps_its_vector_cell`). Dropping a pattern something
/// still draws with would lose paint from the page instead.
fn uses_patterns(out: &mut Output, gs: &Gs, fills: bool, strokes: bool) {
    if fills && let Some(n) = &gs.fill_pattern {
        out.patterns_painted.push(n.clone());
    }
    if strokes && let Some(n) = &gs.stroke_pattern {
        out.patterns_painted.push(n.clone());
    }
}

/// Process a scope's content streams (state flows from one stream to the next).
pub(crate) fn process(doc: &mut Document, scope: &mut Scope<'_>, streams: &[Vec<u8>], resources: &Dict, ctm: Matrix) -> Output {
    let graphics = Gs::at(ctm, scope.fallback_metrics.clone());
    process_from(doc, scope, streams, resources, graphics)
}

impl Gs {
    fn at(ctm: Matrix, font: Rc<Metrics>) -> Self {
        Self {
            ctm,
            font,
            size: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            render_mode: 0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            line_width: 1.0,
            miter_limit: 10.0,
            line_join: 0,
            line_cap: 0,
            fill_pattern: None,
            stroke_pattern: None,
            vertical: false,
            glyph_shift: None,
            type3_inherits: false,
        }
    }
}

/// [`process`] from graphics state `gs`: a form XObject starts with its caller's, text state
/// included (ISO 32000-2 §8.10.1), so text it shows without setting a font of its own is placed
/// with the caller's font, size and spacing, as the renderer places it.
fn process_from(doc: &mut Document, scope: &mut Scope<'_>, streams: &[Vec<u8>], resources: &Dict, gs: Gs) -> Output {
    let mut walk = Walk::new(doc, resources, gs, scope.fallback_metrics.clone());
    // The streams are one content stream in pieces, which may be split between any two tokens
    // (ISO 32000-2 §7.8.2): an operator's operands can end one piece and the operator start the
    // next. Parse them joined, then give each operator back to the piece its keyword is in.
    let joined = Pieces::join(streams);
    let mut parsed = joined.parse();
    walk.out.ambiguous = parsed.ambiguous_images > 0;
    walk.out.unparsed = parsed.skipped > 0;
    // A rewritten piece loses its comments, so keep where they began and ended: a comment that
    // ran on into the next piece still hides that piece's first line.
    let comment_edges = joined.comment_edges(&parsed);
    // Layer removal also changes enclosing replacement spans, so remember the operators before
    // any cleanup, not just the survivors of the layer pass.
    let original = if scope.mode == Mode::Apply { replacement_source(&parsed.ops) } else { Vec::new() };
    let changed = if scope.layers_enabled {
        let props = res_dict(doc, resources, b"Properties");
        let (kept, removed) = strip_hidden_layers(doc, scope, parsed.ops, &props);
        parsed.ops = kept;
        scope.layer_blocks += removed;
        removed != 0
    } else {
        false
    };
    let mut pieces = split_into_pieces(&joined, parsed.ops, streams.len(), changed);
    for piece in &mut pieces {
        let pending = std::mem::take(&mut piece.ops);
        piece.ops.reserve(pending.len());
        for op in pending {
            walk.step(doc, scope, resources, op, piece);
        }
        if !walk.path.is_empty() {
            piece.ops.append(&mut walk.path);
            piece.ops.append(&mut walk.pending);
        }
    }
    clean_replacements(doc, resources, &original, &walk.clipped, &mut pieces, scope.report);
    walk.out.streams = pieces.into_iter().zip(comment_edges).map(|(piece, edges)| piece.changed.then(|| piece_bytes(&piece.ops, edges))).collect();
    walk.out
}

/// Gives each operator to the piece its keyword is in. An operator split across pieces is written
/// whole into its keyword's piece, so every piece it spans is rewritten.
fn split_into_pieces(joined: &Pieces, ops: Vec<Op>, count: usize, forced_change: bool) -> Vec<Piece> {
    let mut pieces: Vec<_> = (0..count).map(|_| Piece { ops: Vec::new(), changed: forced_change }).collect();
    for op in ops {
        let (first, last) = joined.pieces_of(&op);
        if first < last
            && let Some(affected) = pieces.get_mut(first..=last)
        {
            for piece in affected {
                piece.changed = true;
            }
        }
        if let Some(piece) = pieces.get_mut(last) {
            piece.ops.push(op);
        }
    }
    pieces
}

/// A rewritten piece's bytes. `(comment_in, comment_out)` say whether the piece before ended
/// inside a comment, and whether this one did.
fn piece_bytes(ops: &[Op], (comment_in, comment_out): (bool, bool)) -> Vec<u8> {
    // The piece before still ends inside a comment: end it before the first operator.
    let mut bytes = if comment_in { b"\n".to_vec() } else { Vec::new() };
    bytes.extend(serialize_ops(ops));
    // The piece ended inside a comment that hid the start of the next one: keep it open.
    if comment_out {
        bytes.push(b'%');
    }
    bytes
}

/// The operators written for one piece of a scope's content, and whether they differ from the source.
struct Piece {
    ops: Vec<Op>,
    changed: bool,
}

impl Piece {
    fn replace(&mut self, replacement: impl IntoIterator<Item = Op>) -> Option<Op> {
        self.changed = true;
        self.ops.extend(replacement);
        None
    }
}

/// The interpreter state carried across the operators of a scope.
struct Walk {
    gs: Gs,
    /// With each saved state, the text and text line matrices: inside a text object `q`/`Q`
    /// save and restore them too (ISO 32000-2 §9.4.1 as corrected by the PDF Association's
    /// errata, issue 368), as the renderer does.
    stack: Vec<(Gs, Matrix, Matrix)>,
    tm: Matrix,
    tlm: Matrix,
    fonts_res: Dict,
    ext_gstates: Dict,
    xobjects: Dict,
    /// This scope's pattern names, which a Type 3 glyph without resources may paint with.
    patterns: Vec<Vec<u8>>,
    fallback: Rc<Metrics>,
    /// The current path: its operators, its bounding box in user space, and whether it clips.
    path: Vec<Op>,
    path_box: Option<[f64; 4]>,
    clip: bool,
    /// Line-state operators (`w`, `M`, `j`, `J`, `d`, `gs`) met while a path is open: they apply to
    /// the stroke that ends it, so the path stays whole for the hit test, and they are written
    /// after it, kept even when the path goes.
    pending: Vec<Op>,
    /// Painting operators written again under a clip that cuts the regions out: unchanged as
    /// operators, but what they paint is no longer all there.
    clipped: HashSet<usize>,
    out: Output,
}

enum Operator {
    Path,
    FinishPath,
    Line,
    LineDash,
    Graphics,
    TextAdjust,
    ShowText,
    InlineImage,
    Shade,
    XObject,
    Color { stroke: bool, value: Color },
    Copy,
}

enum Color {
    Select,
    Space,
    Solid,
}

impl Operator {
    fn of(op: &Op) -> Self {
        match op.op.as_slice() {
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*" => Self::Path,
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => Self::FinishPath,
            b"w" | b"M" | b"j" | b"J" | b"gs" => Self::Line,
            b"d" => Self::LineDash,
            b"q" | b"Q" | b"cm" | b"Tf" => Self::Graphics,
            b"BT" | b"Tc" | b"Tw" | b"Tz" | b"TL" | b"Ts" | b"Tr" | b"Td" | b"TD" | b"Tm" | b"T*" => Self::TextAdjust,
            b"Tj" | b"TJ" | b"'" | b"\"" => Self::ShowText,
            b"BI" => Self::InlineImage,
            b"sh" => Self::Shade,
            b"Do" => Self::XObject,
            b"scn" => Self::Color { stroke: false, value: Color::Select },
            b"SCN" => Self::Color { stroke: true, value: Color::Select },
            b"cs" => Self::Color { stroke: false, value: Color::Space },
            b"CS" => Self::Color { stroke: true, value: Color::Space },
            b"g" | b"rg" | b"k" => Self::Color { stroke: false, value: Color::Solid },
            b"G" | b"RG" | b"K" => Self::Color { stroke: true, value: Color::Solid },
            _ => Self::Copy,
        }
    }
}

impl Walk {
    fn new(doc: &Document, resources: &Dict, gs: Gs, fallback: Rc<Metrics>) -> Self {
        let [fonts_res, ext_gstates, xobjects, pattern] =
            [b"Font".as_slice(), b"ExtGState", b"XObject", b"Pattern"].map(|key| res_dict(doc, resources, key));
        let patterns = pattern.iter().map(|(name, _)| name.clone()).collect();
        Self {
            gs,
            fallback,
            patterns,
            fonts_res,
            ext_gstates,
            xobjects,
            stack: Vec::new(),
            tm: Matrix::IDENTITY,
            tlm: Matrix::IDENTITY,
            path: Vec::new(),
            path_box: None,
            clip: false,
            pending: Vec::new(),
            clipped: HashSet::new(),
            out: Output::default(),
        }
    }

    fn step(&mut self, doc: &mut Document, scope: &mut Scope<'_>, resources: &Dict, op: Op, piece: &mut Piece) {
        let class = Operator::of(&op);
        match class {
            Operator::Path => {
                self.construct_path(op);
                return;
            }
            Operator::FinishPath => {
                self.paint_path(scope, op, piece);
                return;
            }
            Operator::Line | Operator::LineDash if !self.path.is_empty() => {
                self.graphics_state(doc, scope, &op);
                self.pending.push(op);
                return;
            }
            _ => self.flush_path(piece),
        }
        let retained = match class {
            Operator::Line | Operator::Graphics => {
                self.graphics_state(doc, scope, &op);
                Some(op)
            }
            Operator::TextAdjust => {
                self.text_state(&op);
                Some(op)
            }
            Operator::ShowText => self.show_text(scope, op, piece),
            Operator::InlineImage => Self::inline_image(&self.gs, scope, &mut self.out, op, piece),
            Operator::Shade if scope.mode == Mode::Apply => Self::shading(&self.gs, scope, &mut self.clipped, op, piece),
            Operator::XObject => self.draw_xobject(doc, scope, resources, op, piece),
            Operator::Color { stroke, value } => {
                self.choose_color(&op, stroke, value);
                Some(op)
            }
            _ => Some(op),
        };
        piece.ops.extend(retained);
    }

    fn flush_path(&mut self, piece: &mut Piece) {
        if !self.path.is_empty() {
            piece.ops.append(&mut self.path);
            piece.ops.append(&mut self.pending);
            self.path_box = None;
            self.clip = false;
        }
    }

    fn choose_color(&mut self, op: &Op, stroke: bool, value: Color) {
        let current = if stroke { &mut self.gs.stroke_pattern } else { &mut self.gs.fill_pattern };
        match value {
            Color::Select => {
                *current = op.last_name().map(<[u8]>::to_vec);
                self.out.patterns_seen.extend(current.iter().cloned());
            }
            // Only an explicit `/Pattern` keeps the last pattern on a space change. A name
            // looked up via /ColorSpace is treated as a reset by other readers.
            Color::Space if op.last_name() == Some(b"Pattern") => {}
            Color::Space | Color::Solid => *current = None,
        }
    }

    /// Grow the device-space bounds while retaining the original path operators.
    fn construct_path(&mut self, op: Op) {
        match op.op.as_slice() {
            b"m" | b"l" => {
                if let Some(point) = op.nums::<2>() {
                    self.add_path_bounds([point]);
                }
            }
            b"c" => {
                if let Some([x0, y0, x1, y1, x2, y2]) = op.nums::<6>() {
                    self.add_path_bounds([[x0, y0], [x1, y1], [x2, y2]]);
                }
            }
            b"v" | b"y" => {
                if let Some([x0, y0, x1, y1]) = op.nums::<4>() {
                    self.add_path_bounds([[x0, y0], [x1, y1]]);
                }
            }
            b"re" => {
                if let Some([x, y, w, h]) = op.nums::<4>() {
                    self.add_path_bounds([[x, y], [x + w, y], [x + w, y + h], [x, y + h]]);
                }
            }
            b"W" | b"W*" => self.clip = true,
            _ => {}
        }
        self.path.push(op);
    }

    fn add_path_bounds<const N: usize>(&mut self, points: [[f64; 2]; N]) {
        for [x, y] in points {
            let (x, y) = self.gs.ctm.apply(x, y);
            self.path_box = Some(match self.path_box {
                Some(b) => [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)],
                None => [x, y, x, y],
            });
        }
    }

    /// The box a stroke of the current path can paint, grown from its construction box `b` by
    /// what the pen adds: half the line width (a width of 0 is one device pixel, taken as one
    /// unit) scaled by the CTM's largest stretch, and never less than half a unit of page space
    /// (a renderer paints a hairline, or a line a CTM shrinks, about a device pixel wide); times
    /// the miter limit when the path has joins and they are mitred (a rectangle has four), or
    /// √2 for a projecting square cap (its outer corner). Caps and joins never reach further, so
    /// a hit test on it is conservative, and a horizontal or vertical line no longer has a
    /// zero-area box.
    fn stroke_box(&self, b: [f64; 4]) -> [f64; 4] {
        let m = self.gs.ctm.0;
        let scale = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2] + m[3] * m[3]).sqrt();
        let mut segments = 0;
        let joins = self.path.iter().any(|op| match op.op.as_slice() {
            b"re" => true,
            b"l" | b"c" | b"v" | b"y" | b"h" => {
                segments += 1;
                segments == 2
            }
            _ => false,
        });
        let miter = if joins && self.gs.line_join == 0 { self.gs.miter_limit.max(1.0) } else { 1.0 };
        let reach = if self.gs.line_cap == 2 { miter.max(std::f64::consts::SQRT_2) } else { miter };
        let pad = (self.gs.line_width.max(1.0) / 2.0 * scale).max(0.5) * reach;
        [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad]
    }

    /// A painting operator ends the path; one under a region is removed (or kept as a clip).
    fn paint_path(&mut self, scope: &mut Scope<'_>, op: Op, piece: &mut Piece) {
        let mode = op.op.as_slice();
        let strokes = matches!(mode, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*");
        let fills = matches!(mode, b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*");
        let construction = self.path_box.take();
        let erased = (scope.mode == Mode::Apply && (strokes || fills))
            && construction.is_some_and(|bbox| scope.hits(if strokes { self.stroke_box(bbox) } else { bbox }));
        let clipped = std::mem::take(&mut self.clip);
        if erased {
            self.path.clear();
        } else {
            uses_patterns(&mut self.out, &self.gs, fills, strokes);
            piece.ops.append(&mut self.path);
        }
        piece.ops.append(&mut self.pending);
        if !erased {
            piece.ops.push(op);
            return;
        }
        piece.changed = true;
        scope.report.paths_removed += 1;
        if clipped && construction.is_some_and(|bounds| scope.covered(bounds)) {
            // Keep the empty clipping effect without saving the confidential outline.
            piece.ops.extend([Op::new("re", vec![num(0.0); 4]), Op::new("W", vec![]), Op::new("n", vec![])]);
        }
    }

    fn graphics_state(&mut self, doc: &Document, scope: &mut Scope<'_>, op: &Op) {
        match op.op.as_slice() {
            b"q" => self.stack.push((self.gs.clone(), self.tm, self.tlm)),
            b"Q" => {
                if let Some((graphics, text, line)) = self.stack.pop() {
                    (self.gs, self.tm, self.tlm) = (graphics, text, line);
                }
            }
            b"cm" => {
                if let Some(matrix) = op.nums::<6>() {
                    self.gs.ctm = Matrix(matrix).then(&self.gs.ctm);
                }
            }
            b"Tf" => self.select_font(doc, scope, op),
            b"gs" => self.use_graphics_resource(doc, scope, op),
            b"w" | b"M" | b"j" | b"J" => {
                if let Some(operand) = op.num_back(0) {
                    match op.op.as_slice() {
                        b"w" => self.gs.line_width = operand,
                        b"M" => self.gs.miter_limit = operand,
                        b"j" => self.gs.line_join = operand as i64,
                        _ => self.gs.line_cap = operand as i64,
                    }
                }
            }
            // Malformed line dash operations could provide a graphics-state name, and the
            // stroke-state reader historically uses the first operand for that lookup.
            _ => self.use_graphics_resource(doc, scope, op),
        }
    }

    fn use_graphics_resource(&mut self, doc: &Document, scope: &mut Scope<'_>, op: &Op) {
        if let Some(name) = op.last_name() {
            if !scope.gs_fonts.contains_key(name) {
                let entry = self.ext_gstates.get(name).and_then(|value| {
                    crate::read_value(doc, value, |value| {
                        let font = value.as_dict()?.get(b"Font")?;
                        crate::read_value(doc, font, |value| {
                            let [font, size] = value.as_array()?.as_slice() else { return None };
                            let size = crate::read_value(doc, size, Object::as_f64)?;
                            Some((FontEntry::read(doc, Some(font), &self.fallback), size))
                        })
                    })
                });
                scope.gs_fonts.insert(name.to_vec(), entry);
            }
            if let Some(Some((font, size))) = scope.gs_fonts.get(name) {
                font.set(&mut self.gs);
                self.gs.size = *size;
            }
        }
        let Some(entry) = op.name(0).and_then(|name| self.ext_gstates.get(name)) else { return };
        crate::read_value(doc, entry, |value| {
            let Some(dict) = value.as_dict() else { return };
            let number = |key: &[u8]| dict.get(key).and_then(|value| crate::read_value(doc, value, Object::as_f64));
            if let Some(width) = number(b"LW") {
                self.gs.line_width = width;
            }
            if let Some(miter) = number(b"ML") {
                self.gs.miter_limit = miter;
            }
            if let Some(join) = number(b"LJ") {
                self.gs.line_join = join as i64;
            }
            if let Some(cap) = number(b"LC") {
                self.gs.line_cap = cap as i64;
            }
        });
    }

    fn select_font(&mut self, doc: &Document, scope: &mut Scope<'_>, op: &Op) {
        if let Some(size) = op.num_back(0) {
            self.gs.size = size;
        }
        let Some(name) = op.name_back(1) else { return };
        if !scope.fonts.contains_key(name) {
            let entry = FontEntry::read(doc, self.fonts_res.get(name), &self.fallback);
            scope.fonts.insert(name.to_vec(), entry);
        }
        if let Some(font) = scope.fonts.get(name) {
            font.set(&mut self.gs);
        }
    }

    /// Text state and text-positioning operators.
    fn text_state(&mut self, op: &Op) {
        let operand = op.num_back(0);
        match op.op.as_slice() {
            b"BT" => self.set_text_line(Matrix::IDENTITY),
            b"Tm" => {
                if let Some(transform) = op.nums::<6>() {
                    self.set_text_line(Matrix(transform));
                }
            }
            b"Td" | b"TD" => {
                if let Some([x, y]) = op.nums::<2>() {
                    if op.is("TD") {
                        self.gs.leading = -y;
                    }
                    self.set_text_line(Matrix::translate(x, y).then(&self.tlm));
                }
            }
            b"Tc" => self.gs.char_spacing = operand.unwrap_or(0.0),
            b"Tw" => self.gs.word_spacing = operand.unwrap_or(0.0),
            b"Tz" => self.gs.scale = operand.unwrap_or(100.0) / 100.0,
            b"TL" => self.gs.leading = operand.unwrap_or(0.0),
            b"Ts" => self.gs.rise = operand.unwrap_or(0.0),
            b"Tr" => self.gs.render_mode = operand.unwrap_or(0.0) as i64,
            _ => self.advance_text_line(),
        }
    }

    fn set_text_line(&mut self, transform: Matrix) {
        self.tm = transform;
        self.tlm = transform;
    }

    fn advance_text_line(&mut self) {
        self.set_text_line(Matrix::translate(0.0, -self.gs.leading).then(&self.tlm));
    }

    /// `Tj`, `TJ`, `'` and `"`: glyphs under a region are cut out (or counted, when verifying).
    fn show_text(&mut self, scope: &mut Scope<'_>, op: Op, piece: &mut Piece) -> Option<Op> {
        // Text paints with the fill pattern, and with the stroke pattern in the stroking render
        // modes. Mode 3 paints nothing and mode 7 only clips.
        let mode = self.gs.render_mode;
        uses_patterns(&mut self.out, &self.gs, matches!(mode, 0 | 2 | 4 | 6), matches!(mode, 1 | 2 | 5 | 6));
        // A Type 3 glyph without resources of its own paints through this scope's: keep every
        // pattern it could select, as with a form that has no /Resources.
        if self.gs.type3_inherits {
            self.out.patterns_painted.extend(self.patterns.iter().cloned());
            self.out.keeps_all_patterns = true;
        }
        let moves_line = matches!(op.op.as_slice(), b"'" | b"\"");
        let sets_spacing = op.is("\"");
        if sets_spacing {
            self.gs.word_spacing = op.num_back(2).unwrap_or(self.gs.word_spacing);
            self.gs.char_spacing = op.num_back(1).unwrap_or(self.gs.char_spacing);
        }
        if moves_line {
            self.advance_text_line();
        }
        let items = if op.is("TJ") {
            op.back(0).and_then(Object::as_array).map(Vec::as_slice).unwrap_or_default()
        } else {
            op.back(0).map(std::slice::from_ref).unwrap_or_default()
        };
        if items.iter().filter_map(Object::as_string).any(|string| !string.bytes.is_empty()) {
            let targeted = scope.mode == Mode::Apply && !scope.rects.is_empty();
            self.out.vertical |= self.gs.vertical && (scope.hidden_text.is_some() || targeted);
            self.out.dropped_codes |= self.gs.font.codespaces_dropped && targeted && scope.hidden_text.is_none();
        }
        let (new_items, removed) = show(scope, &self.gs, &mut self.tm, items);
        if removed == 0 {
            return Some(op);
        }
        if scope.mode == Mode::Verify {
            self.out.residue += removed;
            return Some(op);
        }
        piece.changed = true;
        scope.report.glyphs += removed;
        if sets_spacing {
            piece.ops.push(Op::new("Tw", vec![num(self.gs.word_spacing)]));
            piece.ops.push(Op::new("Tc", vec![num(self.gs.char_spacing)]));
        }
        if moves_line {
            piece.ops.push(Op::new("T*", vec![]));
        }
        piece.ops.push(Op::new("TJ", vec![Object::Array(new_items)]));
        None
    }

    /// An inline image under a region is removed (or counted, when verifying).
    fn inline_image(gs: &Gs, scope: &mut Scope<'_>, out: &mut Output, op: Op, piece: &mut Piece) -> Option<Op> {
        // An image mask can use the fill pattern.
        uses_patterns(out, gs, true, false);
        if scope.rects.is_empty() || !scope.hits(gs.ctm.bbox([0.0, 0.0, 1.0, 1.0])) {
            return Some(op);
        }
        match scope.mode {
            Mode::Verify => {
                out.residue += 1;
                Some(op)
            }
            Mode::Apply => {
                scope.report.images_removed += 1;
                piece.replace(std::iter::empty())
            }
        }
    }

    /// A shading fills the current clip: the regions are clipped out. Removing hidden content has
    /// no regions, so the shading and its name stay as they are.
    fn shading(gs: &Gs, scope: &Scope<'_>, clipped: &mut HashSet<usize>, op: Op, piece: &mut Piece) -> Option<Op> {
        if scope.rects.is_empty() {
            return Some(op);
        }
        let Some(clip) = clip_out(scope.rects, &gs.ctm, [-1e6, -1e6, 1e6, 1e6]).filter(|clip| !clip.is_empty()) else {
            return Some(op);
        };
        clipped.insert(op.span.start);
        piece.replace(std::iter::once(Op::new("q", vec![])).chain(clip).chain([op, Op::new("Q", vec![])]))
    }

    fn draw_xobject(&mut self, doc: &mut Document, scope: &mut Scope<'_>, resources: &Dict, op: Op, piece: &mut Piece) -> Option<Op> {
        // An image mask paints with the fill colour, and a form's content is interpreted with a
        // graphics state of its own, so a pattern it inherits from here is never recorded inside it.
        uses_patterns(&mut self.out, &self.gs, true, true);
        match xobject(doc, scope, &op, &self.gs, resources, &mut self.xobjects, &mut self.out) {
            Some(replacement) => piece.replace(replacement),
            None => Some(op),
        }
    }
}

/// Keep the source operations that can affect a replacement-text span. Document content
/// outside those spans does not need a second copy of its parsed operations.
fn replacement_source(ops: &[Op]) -> Vec<Op> {
    if !ops.iter().any(|op| op.is("BDC")) {
        return Vec::new();
    }
    let mut source = Vec::new();
    let mut open = 0usize;
    for op in ops {
        if matches!(op.op.as_slice(), b"BDC" | b"BMC") {
            open += 1;
        }
        if open != 0 {
            source.push(op.clone());
        }
        if op.is("EMC") {
            open = open.saturating_sub(1);
        }
    }
    source
}

/// Strip `/ActualText` and descriptions from marked content that enclosed removed paint.
fn clean_replacements(doc: &Document, resources: &Dict, source: &[Op], clipped: &HashSet<usize>, pieces: &mut [Piece], report: &mut Report) {
    if source.is_empty() {
        return;
    }
    let originals: HashMap<_, _> = source.iter().map(|op| (op.span.start, op)).collect();
    let mut retained = HashSet::new();
    for op in pieces.iter().flat_map(|piece| &piece.ops) {
        if originals.get(&op.span.start) == Some(&op) {
            retained.insert(op.span.start);
        }
    }
    let mut open = Vec::new();
    let mut affected = HashSet::new();
    let mut affected_prefix = 0;
    for op in source {
        match op.op.as_slice() {
            b"BDC" => open.push(Some(op.span.start)),
            b"BMC" => open.push(None),
            b"EMC" => {
                open.pop();
                affected_prefix = affected_prefix.min(open.len());
            }
            _ if !retained.contains(&op.span.start) || clipped.contains(&op.span.start) => {
                affected.extend(open[affected_prefix..].iter().flatten().copied());
                affected_prefix = open.len();
            }
            _ => {}
        }
    }
    if affected.is_empty() {
        return;
    }
    let properties = res_dict(doc, resources, b"Properties");
    let mut named: HashMap<Vec<u8>, Option<Dict>> = HashMap::new();
    for piece in pieces {
        for op in &mut piece.ops {
            if !op.is("BDC") || !affected.contains(&op.span.start) {
                continue;
            }
            let Some(property) = op.operands.last_mut() else { continue };
            let replacement = match &*property {
                Object::Name(name) => {
                    if let Some(previous) = named.get(name) {
                        previous.clone()
                    } else {
                        let replacement = properties.get(name).and_then(|value| stripped_property(doc, value));
                        named.insert(name.clone(), replacement.clone());
                        replacement
                    }
                }
                value => stripped_property(doc, value),
            };
            if let Some(replacement) = replacement {
                *property = Object::Dict(replacement);
                piece.changed = true;
                report.replacement_text += 1;
            }
        }
    }
}

fn stripped_property(doc: &Document, value: &Object) -> Option<Dict> {
    const KEYS: &[&[u8]] = &[b"ActualText", b"Alt", b"E", b"T"];
    crate::read_value(doc, value, |value| {
        let properties = value.as_dict()?;
        if !KEYS.iter().any(|key| properties.contains(key)) {
            return None;
        }
        let mut replacement = properties.clone();
        for key in KEYS {
            replacement.remove(key);
        }
        Some(replacement)
    })
}

/// Lay out a shown string (or `TJ` array) glyph by glyph, advancing `tm`. Returns the `TJ`
/// items with the glyphs under a region replaced by displacements, and how many were removed.
/// In apply mode the runs removed under each region are also handed to `scope.removed`.
fn show(scope: &mut Scope<'_>, gs: &Gs, tm: &mut Matrix, items: &[Object]) -> (Vec<Object>, usize) {
    let font = &gs.font;
    let mut output = Vec::new();
    let mut removed = 0;
    scope.shown += 1;
    let op = scope.shown;
    let collect = scope.mode == Mode::Apply && scope.removed.is_some();

    for (place, item) in items.iter().enumerate() {
        let Object::String(value) = item else {
            if let Some(value) = item.as_f64() {
                *tm = Matrix::translate(-value / 1000.0 * gs.size * gs.scale, 0.0).then(tm);
                text_shift(&mut output, value);
            }
            continue;
        };
        let bytes = &value.bytes;
        let mut spans = BTreeMap::<usize, Vec<RemovedRun>>::new();
        let mut offset = 0;
        let mut kept = 0;
        for (code, length) in font.codes(bytes) {
            let end = offset + length;
            let width = font.width(code);
            let spacing = gs.char_spacing + if font.is_space(code, length) { gs.word_spacing } else { 0.0 };
            let advance = width * gs.size + spacing;
            let painted = Matrix([gs.size * gs.scale, 0.0, 0.0, gs.size, 0.0, gs.rise]).then(tm).then(&gs.ctm);
            let box_in_font = [0.0, font.descent, width, font.ascent];
            let metrics = painted.bbox(box_in_font);
            let moved = gs.glyph_shift.map(|matrix| matrix.then(&painted).bbox(box_in_font));
            let extent = moved.map_or(metrics, |bounds| {
                [metrics[0].min(bounds[0]), metrics[1].min(bounds[1]), metrics[2].max(bounds[2]), metrics[3].max(bounds[3])]
            });
            let origin = painted.apply(0.0, 0.0);
            let hit = if let Some(page) = scope.hidden_text {
                matches!(gs.render_mode, 3 | 7) || (!overlaps(page, extent, 0.0) && !(extent[2] - extent[0] < 0.01 && extent[3] - extent[1] < 0.01))
            } else {
                let bounds = GlyphBox::new(extent);
                let shifted = moved.map(GlyphBox::new);
                let unshifted = moved.map(|_| GlyphBox::new(metrics));
                let reach = |area: &[f64; 4]| {
                    bounds.reaches(area, origin)
                        || shifted.as_ref().is_some_and(|shift| shift.reaches(area, origin))
                        || unshifted.as_ref().is_some_and(|own| own.reaches(area, origin))
                };
                if collect {
                    let mut any = false;
                    for (i, _) in scope.rects.iter().enumerate().filter(|(_, area)| reach(area)) {
                        any = true;
                        let runs = spans.entry(i).or_default();
                        if let Some(run) = runs.last_mut().filter(|run| run.end == offset) {
                            run.end = end;
                            run.codes += 1;
                        } else {
                            runs.push(RemovedRun { start: offset, end, codes: 1 });
                        }
                    }
                    any
                } else {
                    scope.rects.iter().any(reach)
                }
            };

            if scope.mode == Mode::Apply && scope.hidden_text.is_none() {
                if hit {
                    let spaced_width = if gs.size != 0.0 { width + spacing / gs.size } else { width };
                    let glyph_end = painted.apply(spaced_width, 0.0);
                    let top = painted.apply(0.0, 1.0);
                    let height = (top.0 - origin.0).hypot(top.1 - origin.1);
                    let text = font.text_of(code);
                    if text.is_none() || font.text_is_guess(code) {
                        scope.removed_cut = true;
                    }
                    scope.removed(text.as_deref().unwrap_or(""), origin, glyph_end, height);
                } else {
                    scope.flush();
                }
            }
            if hit {
                removed += 1;
                if kept < offset {
                    output.push(string(bytes[kept..offset].to_vec()));
                }
                if gs.size != 0.0 {
                    text_shift(&mut output, -advance * 1000.0 / gs.size);
                }
                kept = end;
            }
            *tm = Matrix::translate(advance * gs.scale, 0.0).then(tm);
            offset = end;
        }
        if kept < offset {
            output.push(string(bytes[kept..offset].to_vec()));
        }
        if let Some(sink) = scope.removed.as_mut() {
            for (rect, runs) in spans {
                sink.extend(runs.into_iter().map(|run| {
                    let raw = bytes[run.start..run.end].to_vec();
                    Removed { rect, text: font.decode(&raw), raw, codes: run.codes, op, at: (place, run.start) }
                }));
            }
        }
    }
    (output, removed)
}

fn text_shift(output: &mut Vec<Object>, value: f64) {
    if value == 0.0 {
        return;
    }
    if let Some(operand) = output.last_mut()
        && let Some(previous) = operand.as_f64()
    {
        *operand = num(previous + value);
    } else {
        output.push(num(value));
    }
}

enum FormReadError {
    Budget(RedactError),
    Decode,
}

fn read_form(doc: &Document, scope: &mut Scope<'_>, stream: &Stream) -> Result<Vec<u8>, FormReadError> {
    let refusals = scope.budget.refused();
    if !scope.budget.enter_form() {
        let reason = CosError::Filter(format!("the page draws more than {MAX_PAGE_FORMS} form XObjects"));
        return Err(FormReadError::Budget(RedactError::past_allowance(reason)));
    }
    scope.budget.decode_strict(doc, stream).map_err(|error| {
        if !scope.budget.exhausted() {
            FormReadError::Decode
        } else if scope.budget.refused() > refusals {
            FormReadError::Budget(RedactError::past_allowance(error))
        } else {
            FormReadError::Budget(error.into())
        }
    })
}

/// A placement is evaluated before its resources are rewritten. Replacements only enter the
/// document when their content and resource checks have completed.
enum Placement {
    Keep,
    Drop,
    Image(Stream),
    Form(Stream, HashSet<i64>, HashSet<i64>),
}

/// `Do`: `None` leaves the operator, `Some(None)` drops it, and a new operator replaces it.
fn xobject(
    doc: &mut Document,
    scope: &mut Scope<'_>,
    op: &Op,
    gs: &Gs,
    resources: &Dict,
    xobjects: &mut Dict,
    out: &mut Output,
) -> Option<Option<Op>> {
    let name = op.last_name()?;
    let reference = xobjects.reference(name)?;
    let value = doc.get(reference);
    let Object::Stream(stream) = value.as_ref() else { return None };
    let placement = if stream.dict.get(b"OC").is_some_and(|oc| scope.xobject_layer_hidden(doc, reference, oc)) {
        scope.layer_blocks += 1;
        if scope.mode == Mode::Apply { Placement::Drop } else { Placement::Keep }
    } else {
        let subtype = stream.dict.get(b"Subtype");
        let held = subtype.filter(|value| value.as_ref().is_some()).map(|value| doc.resolve(value));
        match held.as_deref().or(subtype).and_then(Object::as_name) {
            Some(b"Image") => clear_image(doc, scope, stream, &gs.ctm),
            Some(b"Form") => rewrite_form(doc, scope, stream, gs, resources, out),
            _ => opaque_placement(doc, scope, stream, &gs.ctm, out),
        }
    };
    let (stream, tags) = match placement {
        Placement::Keep => return None,
        Placement::Drop => {
            out.replaced.push(name.to_vec());
            out.doomed.push(reference);
            return Some(None);
        }
        Placement::Image(stream) => (stream, None),
        Placement::Form(stream, changed, empty) => (stream, Some((changed, empty))),
    };
    let new_reference = doc.add(Object::Stream(stream));
    if let Some((changed, empty)) = tags {
        out.tag_changes.push((reference, new_reference, changed, empty));
    }
    let new_name = fresh_name(scope, xobjects);
    xobjects.set(new_name.clone(), Object::Ref(new_reference));
    out.xobjects.push((new_name.clone(), new_reference));
    out.replaced.push(name.to_vec());
    out.doomed.push(reference);
    Some(Some(Op::new("Do", vec![Object::Name(new_name)])))
}

fn clear_image(doc: &Document, scope: &mut Scope<'_>, image: &Stream, ctm: &Matrix) -> Placement {
    let area = ctm.bbox([0.0, 0.0, 1.0, 1.0]);
    if scope.mode == Mode::Verify || !scope.hits(area) {
        return Placement::Keep;
    }
    if scope.covered(area) {
        scope.report.images_removed += 1;
        return Placement::Drop;
    }
    match image::clear(doc, image, ctm, scope.rects, &mut *scope.images) {
        Ok(None) => Placement::Keep,
        Ok(Some(cleared)) => {
            scope.report.images_cleared += 1;
            Placement::Image(cleared)
        }
        Err(()) => {
            scope.report.images_removed += 1;
            Placement::Drop
        }
    }
}

fn opaque_placement(doc: &Document, scope: &mut Scope<'_>, stream: &Stream, ctm: &Matrix, out: &mut Output) -> Placement {
    let unit = ctm.bbox([0.0, 0.0, 1.0, 1.0]);
    let frame_may_overlap = match (crate::verify::matrix_of(doc, &stream.dict), crate::verify::bbox_of(doc, &stream.dict)) {
        (Ok(matrix), Ok(box_in_form)) => box_in_form.is_some_and(|bounds| scope.hits(matrix.then(ctm).bbox(bounds))),
        _ => true,
    };
    if !scope.hits(unit) && !frame_may_overlap {
        return Placement::Keep;
    }
    match scope.mode {
        Mode::Verify => {
            out.residue += 1;
            Placement::Keep
        }
        Mode::Apply => drop_unknown_form(scope),
    }
}

fn drop_unknown_form(scope: &mut Scope<'_>) -> Placement {
    scope.report.forms_removed += 1;
    scope.removed_cut = true;
    Placement::Drop
}

fn record_unread_form(scope: &mut Scope<'_>, output: &mut Output, error: RedactError) {
    if scope.mode == Mode::Apply {
        output.error = Some(error);
    } else if scope.everywhere() {
        scope.layer_blocks += 1;
    } else {
        output.residue += 1;
    }
}

fn rewrite_form(doc: &mut Document, scope: &mut Scope<'_>, form: &Stream, gs: &Gs, resources: &Dict, out: &mut Output) -> Placement {
    let matrix = match crate::verify::matrix_of(doc, &form.dict) {
        Ok(matrix) => matrix,
        Err(()) if scope.everywhere() && scope.hidden_text.is_none() => Matrix::IDENTITY,
        Err(()) => {
            record_unread_form(
                scope,
                out,
                RedactError::Refused(
                    "a form XObject's /Matrix isn't six numbers given directly or through one reference, so where it draws can't be told".into(),
                ),
            );
            return Placement::Keep;
        }
    };
    let ctm = matrix.then(&gs.ctm);
    let bounds = form.dict.get(b"BBox").and_then(|value| {
        crate::read_value(doc, value, |value| {
            let mut numbers = value.as_array()?.iter().filter_map(Object::as_f64);
            let [x0, y0, x1, y1] = [numbers.next()?, numbers.next()?, numbers.next()?, numbers.next()?];
            numbers.next().is_none().then_some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
        })
    });
    if !scope.everywhere() && bounds.is_some_and(|bounds| !scope.hits(ctm.bbox(bounds))) {
        return Placement::Keep;
    }
    if scope.depth >= MAX_DEPTH {
        return if scope.mode == Mode::Apply {
            drop_unknown_form(scope)
        } else {
            scope.layer_blocks += usize::from(scope.everywhere());
            Placement::Keep
        };
    }
    let data = match read_form(doc, scope, form) {
        Ok(data) => data,
        Err(FormReadError::Budget(error)) => {
            record_unread_form(scope, out, error);
            return Placement::Keep;
        }
        Err(FormReadError::Decode) if scope.mode == Mode::Apply => return drop_unknown_form(scope),
        Err(FormReadError::Decode) => {
            scope.layer_blocks += usize::from(scope.everywhere());
            return Placement::Keep;
        }
    };

    let raw = form.dict.get(b"Resources");
    let held = raw.filter(|value| value.as_ref().is_some()).map(|value| doc.resolve(value));
    let own = held.as_deref().or(raw).and_then(Object::as_dict);
    let resources = own.unwrap_or(resources);
    let inner = enter_form(doc, scope, std::slice::from_ref(&data), resources, Gs { ctm, ..gs.clone() });
    let Output {
        residue,
        vertical,
        dropped_codes,
        ambiguous,
        unparsed,
        doomed,
        retired_properties,
        keeps_all_patterns,
        tag_changes,
        error,
        patterns_painted,
        streams,
        xobjects,
        replaced,
        ..
    } = inner;
    out.residue += residue;
    out.vertical |= vertical;
    out.dropped_codes |= dropped_codes;
    out.ambiguous |= ambiguous;
    out.unparsed |= unparsed;
    out.doomed.extend(doomed);
    out.retired_properties.extend(retired_properties);
    out.keeps_all_patterns |= keeps_all_patterns;
    out.tag_changes.extend(tag_changes);
    out.error = error.or(out.error.take());
    if own.is_none() {
        out.patterns_painted.extend(patterns_painted);
    }
    if scope.mode == Mode::Verify {
        return Placement::Keep;
    }
    let replacement = streams.into_iter().next().flatten();
    if replacement.is_none() && xobjects.is_empty() && replaced.is_empty() {
        return Placement::Keep;
    }
    let mut dict = form.dict.clone();
    dict.remove(b"Length");
    if replacement.is_some() {
        dict.remove(b"PCAdded");
    }
    let mut updated = resources.clone();
    if !xobjects.is_empty() {
        let mut objects = res_dict(doc, &updated, b"XObject");
        for (name, reference) in xobjects {
            objects.set(name, Object::Ref(reference));
        }
        updated.set(b"XObject".to_vec(), Object::Dict(objects));
    }
    if let Some(data) = &replacement {
        let result = clean_form_resources(doc, &mut scope.budget, &mut updated, std::slice::from_ref(data));
        match result {
            Ok(retired) => out.retired_properties.extend(retired),
            Err(error) => {
                out.error = Some(error);
                return Placement::Keep;
            }
        }
    }
    if updated != *resources {
        dict.set(b"Resources".to_vec(), Object::Dict(updated));
    }
    let (changed, empty) = tags::touched(doc, resources, &data, replacement.as_deref().unwrap_or(&data));
    let stream = match replacement {
        Some(data) => Stream::flate(dict, &data),
        None => Stream { dict, raw: form.raw.clone() },
    };
    scope.report.forms_rewritten += 1;
    Placement::Form(stream, changed, empty)
}

fn enter_form(doc: &mut Document, scope: &mut Scope<'_>, data: &[Vec<u8>], resources: &Dict, gs: Gs) -> Output {
    let fonts = std::mem::take(&mut scope.fonts);
    let graphics_fonts = std::mem::take(&mut scope.gs_fonts);
    scope.depth += 1;
    let interpreted = process_from(doc, scope, data, resources, gs);
    scope.depth -= 1;
    scope.fonts = fonts;
    scope.gs_fonts = graphics_fonts;
    interpreted
}

fn clean_form_resources(doc: &Document, budget: &mut DecodeBudget, resources: &mut Dict, content: &[Vec<u8>]) -> Result<Vec<Object>, RedactError> {
    let removed = prune_properties(doc, budget, resources, content)?;
    prune_form_resources(doc, budget, resources, content)?;
    crate::type3::prune_type3_from_resources(doc, budget, resources, content, None)?;
    Ok(removed)
}

/// A Type 3 font whose glyph descriptions use the resources of whatever shows them: no
/// `/Resources`, or `/Resources null`, which is the same thing.
fn type3_without_resources(doc: &Document, font: &Dict) -> bool {
    font.name(b"Subtype") == Some(b"Type3") && font.get(b"Resources").is_none_or(|r| matches!(&*doc.resolve(r), Object::Null))
}
