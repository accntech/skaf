//! Refuse pattern content that remains reachable after redaction (#3647).
//!
//! Pattern cells paint through a path, not `Do`, so clipping/removing the path does not remove
//! their bytes. Inspect the rewritten pages' resource graphs before committing the
//! working copy. This is deliberately conservative: an unused text/image-bearing pattern is
//! refused too. A plain vector pattern remains supported. The bounded read-only pass follows
//! the fail-closed approach proposed in PR #162.

use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::sync::Arc;

use craft_pdf::cos::{Dict, Document, ObjRef, Object, Stream};

use crate::RedactError;

/// How deep the walk may recurse. Every step down (a reference, an array, a dictionary, a stream,
/// a resources map) is one frame, and a nested form costs about four of them: the 50-deep chain
/// in `a_deeply_nested_form_keeps_the_text_nobody_marked` peaks at 200. The interpreter follows
/// forms as deep as the renderer and Edit text read (`interp::MAX_DEPTH`, #3645), so this must
/// reach at least that far, or the guard would refuse a document the redaction itself handles.
/// Total work is bounded separately by `MAX_OBJECTS`, and 512 frames stay far inside a thread's
/// stack.
const MAX_DEPTH: usize = 512;
const _: () = assert!(MAX_DEPTH >= 8 * crate::interp::MAX_DEPTH, "the guard must walk past the deepest form the interpreter follows");
const MAX_OBJECTS: usize = 16_384;
const MAX_STREAM_BYTES: usize = 1 << 20;
const MAX_TOTAL_BYTES: usize = 8 << 20;
const MAX_FILTERS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PatternProblem {
    #[error("a tiling pattern carries text or images that cannot be removed safely")]
    Content,
    #[error("pattern resources or content cannot be read completely")]
    Unreadable,
    #[error("pattern inspection exceeded its resource, depth or decoded-content budget")]
    Limit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Font,
    Pattern,
    XObject,
    Properties,
    GraphicsState,
}

enum ResourceOwner {
    Ordinary,
    Image { tiling: bool },
    Form,
    Type3,
    Cell,
}

impl ResourceOwner {
    fn read(doc: &Document, dictionary: &Dict) -> Result<Self, PatternProblem> {
        let subtype = read(doc, dictionary.get(b"Subtype"))?;
        let pattern = read(doc, dictionary.get(b"PatternType"))?;
        Ok(match (subtype.as_name(), pattern.as_int()) {
            (Some(b"Form"), _) => Self::Form,
            (Some(b"Image"), pattern) => Self::Image { tiling: pattern == Some(1) },
            (_, Some(1)) => Self::Cell,
            (Some(b"Type3"), _) => Self::Type3,
            _ => Self::Ordinary,
        })
    }

    fn owns_resources(self) -> bool {
        matches!(self, Self::Form | Self::Type3 | Self::Cell | Self::Image { tiling: true })
    }
}

#[derive(Clone, Copy)]
enum Visit {
    Active,
    Done,
}

struct Guard {
    left: usize,
    bytes_left: usize,
    visits: HashMap<(ObjRef, bool), Visit>,
}

impl Guard {
    fn new() -> Self {
        Self { left: MAX_OBJECTS, bytes_left: MAX_TOTAL_BYTES, visits: HashMap::new() }
    }

    fn charge(&mut self, depth: usize) -> Result<(), PatternProblem> {
        self.left = self.left.checked_sub(1).ok_or(PatternProblem::Limit)?;
        if depth > MAX_DEPTH {
            return Err(PatternProblem::Limit);
        }
        Ok(())
    }

    fn walk(&mut self, doc: &Document, object: &Object, inside: bool, depth: usize) -> Result<(), PatternProblem> {
        self.charge(depth)?;
        match object {
            Object::Ref(reference) => {
                let key = (*reference, inside);
                match self.visits.get(&key) {
                    Some(Visit::Active) if inside => return Err(PatternProblem::Unreadable),
                    Some(_) => return Ok(()),
                    None => {}
                }
                self.visits.insert(key, Visit::Active);
                let value = doc.try_get(reference.num).map_err(|_| PatternProblem::Unreadable)?;
                self.walk(doc, &value, inside, depth + 1)?;
                self.visits.insert(key, Visit::Done);
                Ok(())
            }
            Object::Array(values) => {
                for value in values {
                    self.walk(doc, value, inside, depth + 1)?;
                }
                Ok(())
            }
            Object::Dict(dict) => {
                let kind = ResourceOwner::read(doc, dict)?;
                self.members(doc, dict, inside, kind.owns_resources(), depth + 2)
            }
            Object::Stream(stream) => {
                let kind = ResourceOwner::read(doc, &stream.dict)?;
                if inside {
                    match kind {
                        ResourceOwner::Image { .. } => return Err(PatternProblem::Content),
                        ResourceOwner::Form => {
                            for key in [b"Subtype2".as_slice(), b"Ref"] {
                                if !matches!(*read(doc, stream.dict.get(key))?, Object::Null) {
                                    return Err(PatternProblem::Unreadable);
                                }
                            }
                            self.content(doc, stream)?;
                        }
                        ResourceOwner::Cell => self.content(doc, stream)?,
                        _ => {}
                    }
                }
                self.members(doc, &stream.dict, inside, true, depth + 2)
            }
            _ => Ok(()),
        }
    }

    fn members(&mut self, doc: &Document, dictionary: &Dict, inside: bool, owner: bool, depth: usize) -> Result<(), PatternProblem> {
        if owner && !inside {
            // Outside a cell, an appearance or form can lead to nested patterns only through
            // its resource map. Ordinary dictionaries can store such a form under any key.
            return match dictionary.get(b"Resources") {
                Some(resources) => self.resources(doc, resources, false, depth),
                None => Ok(()),
            };
        }
        for (name, object) in dictionary.iter() {
            if owner && name == b"Resources" {
                self.resources(doc, object, inside, depth)?;
            } else {
                self.walk(doc, object, inside, depth)?;
            }
        }
        Ok(())
    }

    fn resources(&mut self, doc: &Document, object: &Object, inside: bool, depth: usize) -> Result<(), PatternProblem> {
        self.charge(depth)?;
        let held = read(doc, Some(object))?;
        // Null resources on a Form fall back to the caller's resources. A cell's
        // dictionary, in contrast, is validated by `patterns` before it is walked.
        if matches!(*held, Object::Null) {
            return Ok(());
        }
        let resources = held.as_dict().ok_or(PatternProblem::Unreadable)?;
        for (name, value) in resources.iter() {
            let which = match name.as_slice() {
                b"Font" => Category::Font,
                b"Pattern" => Category::Pattern,
                b"XObject" => Category::XObject,
                b"Properties" => Category::Properties,
                b"ExtGState" => Category::GraphicsState,
                _ => continue,
            };
            let held = read(doc, Some(value))?;
            if matches!(*held, Object::Null) && which != Category::Font {
                continue;
            }
            if which == Category::Properties && !inside {
                continue;
            }
            let entries = held.as_dict().ok_or(PatternProblem::Unreadable)?;
            match which {
                Category::XObject => self.xobjects(doc, entries, inside, depth)?,
                Category::Pattern => self.patterns(doc, entries, depth)?,
                _ => self.other_resources(doc, entries, which, inside, depth)?,
            }
        }
        Ok(())
    }

    fn patterns(&mut self, doc: &Document, entries: &Dict, depth: usize) -> Result<(), PatternProblem> {
        for (_, source) in entries.iter() {
            self.charge(depth)?;
            let pattern = read(doc, Some(source))?;
            if matches!(*pattern, Object::Null) {
                continue;
            }
            let dict = pattern.as_dict().ok_or(PatternProblem::Unreadable)?;
            match (read(doc, dict.get(b"PatternType"))?.as_int(), &*pattern) {
                (Some(1), Object::Stream(_)) if read(doc, dict.get(b"Resources"))?.as_dict().is_some() => {}
                (Some(2), Object::Dict(_)) => {}
                _ => return Err(PatternProblem::Unreadable),
            }
            self.walk(doc, source, true, depth + 1)?;
        }
        Ok(())
    }

    fn xobjects(&mut self, doc: &Document, entries: &Dict, inside: bool, depth: usize) -> Result<(), PatternProblem> {
        if inside {
            for (_, value) in entries.iter() {
                self.charge(depth)?;
                match &*read(doc, Some(value))? {
                    Object::Null => {}
                    Object::Stream(stream) => {
                        if read(doc, stream.dict.get(b"Subtype"))?.as_name() == Some(b"Image") {
                            return Err(PatternProblem::Content);
                        }
                        readable_form(doc, stream)?;
                    }
                    _ => return Err(PatternProblem::Unreadable),
                }
            }
        }
        for (_, value) in entries.iter() {
            self.charge(depth)?;
            if let Object::Stream(stream) = &*read(doc, Some(value))?
                && read(doc, stream.dict.get(b"Subtype"))?.as_name() == Some(b"Form")
            {
                self.walk(doc, value, inside, depth + 1)?;
            }
        }
        Ok(())
    }

    fn other_resources(&mut self, doc: &Document, entries: &Dict, category: Category, inside: bool, depth: usize) -> Result<(), PatternProblem> {
        for (_, entry) in entries.iter() {
            self.charge(depth)?;
            let held = read(doc, Some(entry))?;
            if matches!(*held, Object::Null) && category != Category::Font {
                continue;
            }
            let d = held.as_dict().ok_or(PatternProblem::Unreadable)?;
            match category {
                Category::Font => {
                    if read(doc, d.get(b"Subtype"))?.as_name() == Some(b"Type3")
                        && let Some(resources) = d.get(b"Resources")
                    {
                        self.resources(doc, resources, inside, depth + 1)?;
                    }
                }
                Category::Properties => replacement_text(doc, d)?,
                Category::GraphicsState => {
                    let mask = read(doc, d.get(b"SMask"))?;
                    let group = match &*mask {
                        Object::Null => continue,
                        Object::Name(name) if name == b"None" => continue,
                        Object::Dict(mask) => mask.get(b"G").ok_or(PatternProblem::Unreadable)?,
                        _ => return Err(PatternProblem::Unreadable),
                    };
                    let held = read(doc, Some(group))?;
                    let Object::Stream(form) = &*held else { return Err(PatternProblem::Unreadable) };
                    readable_form(doc, form)?;
                    self.walk(doc, group, inside, depth + 1)?;
                }
                _ => return Err(PatternProblem::Unreadable),
            }
        }
        Ok(())
    }

    fn content(&mut self, doc: &Document, stream: &Stream) -> Result<(), PatternProblem> {
        let normalized = normalized_stream(doc, stream)?;
        let chain = normalized.filters();
        let cap = MAX_STREAM_BYTES.min(self.bytes_left);
        if chain.is_empty() && normalized.raw.len() > cap {
            return Err(PatternProblem::Limit);
        }
        let data = craft_pdf::filters::decode(&chain, &normalized.raw, cap).map_err(|error| match error {
            craft_pdf::filters::FilterError::LimitExceeded(_) => PatternProblem::Limit,
            _ => PatternProblem::Unreadable,
        })?;
        self.bytes_left = self.bytes_left.checked_sub(data.len()).ok_or(PatternProblem::Limit)?;
        let mut reader = craft_pdf::cos::content::ops(&data);
        let mut problem = None;
        for op in reader.by_ref() {
            if problem.is_none() {
                problem = self.check_operator(doc, &op).err();
            }
        }
        if reader.skipped() != 0 { Err(PatternProblem::Unreadable) } else { problem.map_or(Ok(()), Err) }
    }

    fn check_operator(&mut self, doc: &Document, op: &craft_pdf::cos::content::Op) -> Result<(), PatternProblem> {
        self.charge(0)?;
        match op.op.as_slice() {
            b"Tj" | b"TJ" | b"'" | b"\"" | b"BI" => Err(PatternProblem::Content),
            b"BDC" | b"DP" => {
                for operand in &op.operands {
                    if let Some(properties) = read(doc, Some(operand))?.as_dict() {
                        replacement_text(doc, properties)?;
                    }
                }
                Ok(())
            }
            b"q" | b"Q" | b"cm" | b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" | b"gs" | b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re"
            | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" | b"W" | b"W*" | b"BT" | b"ET" | b"Tc" | b"Tw" | b"Tz"
            | b"TL" | b"Tf" | b"Tr" | b"Ts" | b"Td" | b"TD" | b"Tm" | b"T*" | b"d0" | b"d1" | b"CS" | b"cs" | b"SC" | b"SCN" | b"sc" | b"scn"
            | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" | b"sh" | b"Do" | b"MP" | b"BMC" | b"EMC" | b"BX" | b"EX" => Ok(()),
            _ => Err(PatternProblem::Unreadable),
        }
    }
}

fn readable_form(doc: &Document, stream: &Stream) -> Result<(), PatternProblem> {
    // PS, Form/Subtype2 PS, reference XObjects and unknown/missing subtypes cannot be
    // proven free of recoverable pattern content by the PDF content parser.
    if read(doc, stream.dict.get(b"Subtype"))?.as_name() != Some(b"Form")
        || !matches!(*read(doc, stream.dict.get(b"Subtype2"))?, Object::Null)
        || !matches!(*read(doc, stream.dict.get(b"Ref"))?, Object::Null)
    {
        return Err(PatternProblem::Unreadable);
    }
    Ok(())
}

fn replacement_text(doc: &Document, properties: &Dict) -> Result<(), PatternProblem> {
    for key in [b"ActualText".as_slice(), b"Alt", b"E"] {
        if !matches!(*read(doc, properties.get(key))?, Object::Null) {
            return Err(PatternProblem::Content);
        }
    }
    Ok(())
}

enum Held<'a> {
    Inline(&'a Object),
    Stored(Arc<Object>),
}

impl Deref for Held<'_> {
    type Target = Object;

    fn deref(&self) -> &Object {
        match self {
            Self::Inline(value) => value,
            Self::Stored(value) => value,
        }
    }
}

fn read<'a>(doc: &Document, value: Option<&'a Object>) -> Result<Held<'a>, PatternProblem> {
    let mut current = Held::Inline(value.unwrap_or(&Object::Null));
    for _ in 0..MAX_DEPTH {
        let Object::Ref(reference) = *current else { return Ok(current) };
        current = Held::Stored(doc.try_get(reference.num).map_err(|_| PatternProblem::Unreadable)?);
    }
    Err(PatternProblem::Limit)
}

fn normalized_stream(doc: &Document, stream: &Stream) -> Result<Stream, PatternProblem> {
    if stream.dict.contains(b"F") || stream.dict.contains(b"FFilter") || stream.dict.contains(b"FDecodeParms") || stream.dict.contains(b"DP") {
        return Err(PatternProblem::Unreadable);
    }
    let mut normalized = Stream { dict: Dict::new(), raw: stream.raw.clone() };
    let filter = (*read(doc, stream.dict.get(b"Filter"))?).clone();
    let names = match &filter {
        Object::Null => Vec::new(),
        Object::Name(_) => vec![filter],
        Object::Array(values) if values.len() <= MAX_FILTERS => {
            values.iter().map(|v| read(doc, Some(v)).map(|v| (*v).clone())).collect::<Result<Vec<_>, _>>()?
        }
        _ => return Err(PatternProblem::Unreadable),
    };
    if names.iter().any(|name| name.as_name().is_none()) {
        return Err(PatternProblem::Unreadable);
    }
    let parms = (*read(doc, stream.dict.get(b"DecodeParms"))?).clone();
    let parms = match parms {
        Object::Null => vec![Object::Null; names.len()],
        Object::Dict(_) if names.len() == 1 => vec![parms],
        Object::Array(values) if values.len() == names.len() => values,
        _ => return Err(PatternProblem::Unreadable),
    };
    let parms = parms
        .iter()
        .map(|value| {
            let value = (*read(doc, Some(value))?).clone();
            let Object::Dict(mut dict) = value else {
                return if value == Object::Null { Ok(value) } else { Err(PatternProblem::Unreadable) };
            };
            for key in [b"Predictor".as_slice(), b"Colors", b"BitsPerComponent", b"Columns", b"EarlyChange"] {
                if let Some(value) = dict.get(key) {
                    let value = (*read(doc, Some(value))?).clone();
                    if value.as_int().is_none() {
                        return Err(PatternProblem::Unreadable);
                    }
                    dict.set(key.to_vec(), value);
                }
            }
            if !matches!(dict.int(b"Predictor").unwrap_or(1), 1 | 2 | 10..=15)
                || dict.int(b"Colors").unwrap_or(1) <= 0
                || dict.int(b"Columns").unwrap_or(1) <= 0
                || !matches!(dict.int(b"BitsPerComponent").unwrap_or(8), 1 | 2 | 4 | 8 | 16)
                || !matches!(dict.int(b"EarlyChange").unwrap_or(1), 0 | 1)
            {
                return Err(PatternProblem::Unreadable);
            }
            Ok(Object::Dict(dict))
        })
        .collect::<Result<Vec<_>, _>>()?;
    normalized.dict.set(b"Filter".to_vec(), Object::Array(names));
    normalized.dict.set(b"DecodeParms".to_vec(), Object::Array(parms));
    Ok(normalized)
}

/// Page-tree nodes a walk of the tree may visit, pages included, before it refuses: the page tree
/// is walked whole elsewhere too (`baya_pdf_model::pages`, `unlink_doomed`), so a long document
/// must not refuse here.
const MAX_TREE_NODES: usize = 1_000_000;

/// Every node a full save reaches through the page tree -- down `/Kids` and up the `/Parent` of
/// every node visited, page or `/Pages`, so a node reached only through a `/Parent` link counts
/// too -- that has `/Resources` of its own and is not one of the document's pages: those are
/// walked with their effective resources. Cycles are cut by the seen-set. Holders are bounded by
/// `MAX_OBJECTS`, pages are not.
fn tree_holders(doc: &Document, pages: &[baya_pdf_model::Page]) -> Result<Vec<Object>, PatternProblem> {
    let Some(top) = doc.root().and_then(|root| doc.get(root).as_dict()?.reference(b"Pages")) else { return Ok(Vec::new()) };
    let leaves = pages.iter().map(|page| page.obj).collect();
    let mut traversal = Holders { leaves, queued: HashSet::new(), refs: Vec::new(), inline: Vec::new(), resources: Vec::new(), left: MAX_TREE_NODES };
    traversal.follow(top)?;
    loop {
        if let Some(reference) = traversal.refs.pop() {
            let value = doc.try_get(reference.num).map_err(|_| PatternProblem::Unreadable)?;
            if let Some(node) = value.as_dict() {
                traversal.visit(doc, node, traversal.leaves.contains(&reference))?;
            }
        } else if let Some(dict) = traversal.inline.pop() {
            traversal.visit(doc, &dict, false)?;
        } else {
            return Ok(traversal.resources);
        }
    }
}

struct Holders {
    leaves: HashSet<ObjRef>,
    queued: HashSet<ObjRef>,
    refs: Vec<ObjRef>,
    inline: Vec<Dict>,
    resources: Vec<Object>,
    left: usize,
}

impl Holders {
    fn follow(&mut self, reference: ObjRef) -> Result<(), PatternProblem> {
        if self.queued.insert(reference) {
            self.left = self.left.checked_sub(1).ok_or(PatternProblem::Limit)?;
            self.refs.push(reference);
        }
        Ok(())
    }

    fn visit(&mut self, doc: &Document, dict: &Dict, leaf: bool) -> Result<(), PatternProblem> {
        if let Some(parent) = dict.get(b"Parent") {
            match parent {
                Object::Ref(reference) => self.follow(*reference)?,
                Object::Dict(parent) => {
                    self.left = self.left.checked_sub(1).ok_or(PatternProblem::Limit)?;
                    if self.inline.len() == MAX_DEPTH {
                        return Err(PatternProblem::Limit);
                    }
                    self.inline.push(parent.clone());
                }
                _ => {}
            }
        }
        if !leaf && let Some(resources) = dict.get(b"Resources") {
            if self.resources.len() >= MAX_OBJECTS {
                return Err(PatternProblem::Limit);
            }
            self.resources.push(resources.clone());
        }
        if let Some(kids) = dict.get(b"Kids").filter(|_| dict.name(b"Type") != Some(b"Page")) {
            // A Kids value is read according to the page-tree walk: one hop if indirect.
            let stored = kids.as_ref().map(|reference| doc.try_get(reference.num).map_err(|_| PatternProblem::Unreadable)).transpose()?;
            for child in stored.as_deref().unwrap_or(kids).as_array().into_iter().flatten().filter_map(Object::as_ref) {
                self.follow(child)?;
            }
        }
        Ok(())
    }
}

/// Validate the requested pages before `apply` commits its working copy. With `tree`, the
/// `/Resources` of every page-tree node above the pages is inspected as well: a node no page
/// inherits from, or one a page with a broken `/Parent` link still reaches, can keep a pruned
/// cell in the saved file.
pub(crate) fn check(doc: &Document, selected: &[usize], tree: bool) -> Result<(), RedactError> {
    if selected.is_empty() {
        return Ok(());
    }
    let pages = baya_pdf_model::pages(doc);
    if tree {
        let page = selected[0].saturating_add(1);
        let holders = tree_holders(doc, &pages).map_err(|reason| RedactError::Pattern { page, reason })?;
        for resource_map in holders {
            Guard::new().resources(doc, &resource_map, false, 0).map_err(|reason| RedactError::Pattern { page, reason })?;
        }
    }
    selected.iter().try_for_each(|&index| {
        let number = index.saturating_add(1);
        let page = pages.get(index).ok_or(RedactError::Unreadable(number))?;
        check_page_patterns(doc, &page.dict).map_err(|reason| RedactError::Pattern { page: number, reason })
    })
}

fn check_page_patterns(doc: &Document, page: &Dict) -> Result<(), PatternProblem> {
    let mut guard = Guard::new();
    if let Some(resources) = page.get(b"Resources") {
        guard.resources(doc, resources, false, 0)?;
    }
    for annotation in crate::annots_of(doc, page) {
        let held = read(doc, Some(&annotation))?;
        if let Some(appearance) = held.as_dict().and_then(|dictionary| dictionary.get(b"AP")) {
            guard.walk(doc, appearance, false, 0)?;
        }
    }
    Ok(())
}

/// The backstop after every other check: a full save writes whatever the trailer reaches, by any
/// reference at all -- a stray resource category, a key on a page, a direct /Parent, `/AcroForm
/// /DR`, `/PieceInfo` -- and the walks above follow only the references they know. A pattern
/// pruned from a page that a full save would still write must therefore be proven safe like any
/// retained cell (vector-only), or the redaction is refused. Costs one walk of the reachable
/// objects, and only when a pattern was pruned.
pub(crate) fn check_pruned_unreachable(doc: &Document, pruned: &[ObjRef], page: usize) -> Result<(), RedactError> {
    if pruned.is_empty() {
        return Ok(());
    }
    let mut live = craft_pdf::cos::reachable_objects(doc)?;
    let mut guard = Guard::new();
    for &reference in pruned {
        // Removing a number accounts for all generation aliases and avoids a second index.
        if live.remove(&reference.num) {
            guard.walk(doc, &Object::Ref(reference), true, 0).map_err(|reason| RedactError::Pattern { page, reason })?;
        }
    }
    Ok(())
}
