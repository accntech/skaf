use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::tab_order::rank_tabs;
use super::{DecodeBudget, Dict, Document, Field, FieldKind, ObjRef, Object, PdfString, Widget, af, appearance, flags, name_text, text_of};

/// At most this many `/State` entries of a set-layer-visibility action are read.
const MAX_LAYER_STATE: usize = 1024;

/// A push button's mouse-up action (`/A`, or `/AA /U`, on the field or its widget).
fn button_action(
    doc: &Document,
    d: &Dict,
    widgets: &[ObjRef],
    pages: &HashMap<ObjRef, usize>,
    scripts: &mut DecodeBudget,
) -> Option<af::ButtonAction> {
    use af::ButtonAction;
    if d.get(b"PCXfaImage").is_some_and(|entry| matches!(doc.resolve(entry).as_ref(), Object::Bool(true))) {
        return Some(ButtonAction::ImportIcon);
    }
    let action = mouse_up_action(doc, d).or_else(|| {
        widgets.iter().find_map(|&reference| {
            let widget = doc.get(reference);
            mouse_up_action(doc, widget.as_dict()?)
        })
    })?;
    let resolved = doc.resolve(&action);
    let dict = resolved.as_dict()?;
    let name = dict.name(b"S")?;
    let targets = |key| dict.get(key).map_or_else(Vec::new, |entry| action_fields(doc, entry));
    let enabled = |key| !dict.get(key).is_some_and(|entry| matches!(doc.resolve(entry).as_ref(), Object::Bool(false)));
    let result = match name {
        b"Named" => ButtonAction::Named(String::from_utf8_lossy(dict.name(b"N")?).into_owned()),
        b"URI" => ButtonAction::Uri(text_of(&doc.resolve(dict.get(b"URI")?))?),
        b"ResetForm" => {
            let exclude = dict.get(b"Flags").and_then(|entry| doc.resolve(entry).as_int()).unwrap_or_default() & 1 == 1;
            ButtonAction::Reset { fields: targets(b"Fields"), exclude }
        }
        b"Hide" => ButtonAction::ShowHide { fields: targets(b"T"), hide: enabled(b"H") },
        b"SubmitForm" => ButtonAction::Submit(dict.get(b"F").map_or_else(String::new, |target| {
            let file = doc.resolve(target);
            let filename = file.as_dict().and_then(|file| file.get(b"F")).map(|entry| doc.resolve(entry));
            filename.as_deref().and_then(text_of).or_else(|| text_of(&file)).unwrap_or_default()
        })),
        b"GoTo" => {
            let location = doc.resolve(dict.get(b"D")?);
            let page = location.as_array()?.first()?.as_ref()?;
            ButtonAction::GoTo(*pages.get(&page)?)
        }
        b"SetOCGState" => ButtonAction::SetLayers { changes: layer_changes(doc, dict), preserve_rb: enabled(b"PreserveRB") },
        b"JavaScript" => af::button_script(&script(doc, &action, scripts)?),
        _ => return None,
    };
    Some(result)
}

fn mouse_up_action(doc: &Document, widget: &Dict) -> Option<Object> {
    if let Some(action) = widget.get(b"A") {
        return Some(action.clone());
    }
    let actions = doc.resolve(widget.get(b"AA")?);
    actions.as_dict()?.get(b"U").cloned()
}

fn layer_changes(doc: &Document, action: &Dict) -> Vec<(af::LayerOp, (u32, u16))> {
    let Some(list) = action.get(b"State").map(|value| doc.resolve(value)) else { return Vec::new() };
    let Some(entries) = list.as_array() else { return Vec::new() };
    let mut current = None;
    entries
        .iter()
        .take(MAX_LAYER_STATE)
        .filter_map(|entry| {
            if let Object::Name(name) = entry {
                current = match name.as_slice() {
                    b"ON" => Some(af::LayerOp::On),
                    b"OFF" => Some(af::LayerOp::Off),
                    b"Toggle" => Some(af::LayerOp::Toggle),
                    _ => None,
                };
            }
            let target = entry.as_ref()?;
            current.map(|mode| (mode, (target.num, target.generation)))
        })
        .collect()
}

/// The field names targeted by a `ResetForm` (`/Fields`) or `Hide` (`/T`) action entry: a field
/// name string, an indirect field or widget dictionary reference, or an array of them.
pub(crate) fn action_fields(doc: &Document, action: &Object) -> Vec<String> {
    let resolved = action.as_ref().map(|_| doc.resolve(action));
    let targets = match resolved.as_deref().unwrap_or(action) {
        Object::Array(items) => items.as_slice(),
        _ => std::slice::from_ref(action),
    };
    targets
        .iter()
        .filter_map(|target| {
            if let Some(reference) = target.as_ref() {
                qualified_name(doc, reference).or_else(|| text_of(&doc.resolve(target)))
            } else {
                text_of(target)
            }
        })
        .collect()
}

/// The fully qualified name of the field that `r` (a field or one of its widgets) belongs to,
/// from the partial names (`/T`) up its `/Parent` chain.
pub(crate) fn qualified_name(doc: &Document, root: ObjRef) -> Option<String> {
    let mut visited = [root; 65];
    let mut fragments = Vec::new();
    let mut reference = root;
    for depth in 0..visited.len() {
        if visited[..depth].contains(&reference) {
            break;
        }
        visited[depth] = reference;
        let object = doc.resolve(&Object::Ref(reference));
        let dictionary = object.as_dict()?;
        if let Some(text) = dictionary.get(b"T").and_then(|raw| text_of(&doc.resolve(raw))) {
            fragments.push(text);
        }
        let Some(parent) = parent_of(doc, dictionary) else { break };
        reference = parent;
    }
    let tail = fragments.pop()?;
    let mut full = tail;
    while let Some(partial) = fragments.pop() {
        full.push('.');
        full.push_str(&partial);
    }
    Some(full)
}

/// The field `d` names as its `/Parent`, when that is a dictionary. A reference to an object the
/// file doesn't hold reads as `null`, and a `null` entry is the same as an absent one (ISO
/// 32000-2 §7.3.9): the field is then a root, as if it named no parent.
fn parent_of(doc: &Document, d: &Dict) -> Option<ObjRef> {
    d.reference(b"Parent").filter(|p| doc.get(*p).as_dict().is_some())
}

/// The fields of the form's tree whose `/Kids` list one of `kids` and whose own fully qualified
/// name is `name`: a field listing kids that don't name it as their `/Parent`, and so share its
/// name rather than extend it. Each node is visited once, at most 64 levels down.
pub(crate) fn listing_fields_named(doc: &Document, name: &str, kids: &[ObjRef]) -> Vec<ObjRef> {
    let wanted: std::collections::HashSet<_> = kids.iter().copied().collect();
    let Some(roots) = acroform(doc).and_then(|form| form.get(b"Fields").map(|raw| doc.resolve(raw))) else { return Vec::new() };
    let Some(roots) = roots.as_array() else { return Vec::new() };
    let mut stack = roots.iter().filter_map(Object::as_ref).map(|reference| (reference, 0)).collect::<Vec<_>>();
    let mut visited = std::collections::HashSet::new();
    let mut matches = Vec::new();
    while let Some((reference, depth)) = stack.pop() {
        if depth > 64 || !visited.insert(reference) {
            continue;
        }
        let object = doc.get(reference);
        let Some(raw) = object.as_dict().and_then(|dict| dict.get(b"Kids")) else { continue };
        let resolved = raw.as_ref().map(|_| doc.resolve(raw));
        let Some(children) = resolved.as_deref().unwrap_or(raw).as_array() else { continue };
        let mut refers_to_member = false;
        for child in children.iter().filter_map(Object::as_ref) {
            refers_to_member |= wanted.contains(&child);
            if doc.get(child).as_dict().is_some_and(|dict| dict.contains(b"T")) {
                stack.push((child, depth + 1));
            }
        }
        if refers_to_member && qualified_name(doc, reference).as_deref() == Some(name) {
            matches.push(reference);
        }
    }
    matches
}

/// JavaScript streams one reading of the form (its fields, or its document scripts) may decode
/// in all, however many actions name the same stream.
pub(crate) const MAX_SCRIPT_BYTES: usize = 64 << 20;

/// A budget for the script streams of one reading of the form.
pub(crate) fn script_budget() -> DecodeBudget {
    DecodeBudget::new(MAX_SCRIPT_BYTES, 0)
}

/// The JavaScript of an action dictionary (`/JS` string or stream). A stream is decoded against
/// `budget`, and is `None` once it is spent.
pub(crate) fn script(doc: &Document, action: &Object, budget: &mut DecodeBudget) -> Option<String> {
    let action = doc.resolve(action);
    script_of_dict(doc, action.as_dict()?, budget)
}

pub(crate) fn script_of_dict(doc: &Document, dict: &Dict, budget: &mut DecodeBudget) -> Option<String> {
    let stored = dict.get(b"JS")?;
    let resolved;
    let source = if stored.as_ref().is_some() {
        resolved = doc.resolve(stored);
        resolved.as_ref()
    } else {
        stored
    };
    match source {
        Object::String(text) => Some(text.to_text()),
        Object::Stream(stream) => budget.decode(stream).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
        _ => None,
    }
}

/// A field's format/keystroke, validate and calculate scripts (field dictionary, or its only
/// widget's when the field has none).
fn actions_of(doc: &Document, d: &Dict, widgets: &[ObjRef], scripts: &mut DecodeBudget) -> af::Actions {
    let mut actions = af::Actions {
        xfa_date: matches!(d.get(b"PCXfaDate").map(|o| doc.resolve(o)).as_deref(), Some(Object::Bool(true))),
        ..af::Actions::default()
    };
    let direct = d.get(b"AA");
    let resolved = direct.filter(|value| value.as_ref().is_some()).map(|value| doc.resolve(value));
    let field_aa = resolved.as_deref().or(direct).and_then(Object::as_dict);
    let widget = match widgets {
        [widget] if field_aa.is_none() => Some(doc.get(*widget)),
        _ => None,
    };
    let raw = widget.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(b"AA"));
    let widget_aa = raw.filter(|value| value.as_ref().is_some()).map(|value| doc.resolve(value));
    let Some(entries) = field_aa.or_else(|| widget_aa.as_deref().or(raw).and_then(Object::as_dict)) else {
        return actions;
    };

    for key in [b"F", b"K", b"V", b"C"] {
        let Some(source) = entries.get(key).and_then(|action| script(doc, action, scripts)).filter(|js| !js.trim().is_empty()) else {
            continue;
        };
        match key[0] {
            b'F' => match af::parse_format(&source) {
                Some(format) => actions.format = format,
                None => {
                    actions.unsupported.push("format");
                    actions.scripts.format = Some(source);
                }
            },
            b'K' => match &actions.format {
                af::Format::Date(shown) if actions.xfa_date => {
                    actions.edit_date = af::parse_date_keystroke(&source).filter(|edit| edit != shown);
                }
                af::Format::Time(shown) if actions.xfa_date => {
                    actions.edit_time = af::parse_time_keystroke(&source).filter(|edit| edit != shown);
                }
                af::Format::None => match af::parse_format(&source) {
                    Some(format @ af::Format::Mask(_)) => actions.format = format,
                    Some(_) => {}
                    None => {
                        actions.unsupported.push("keystroke");
                        actions.scripts.keystroke = Some(source);
                    }
                },
                _ => {}
            },
            b'V' => match af::parse_validate(&source) {
                Some(validate) => actions.validate = validate,
                None => {
                    actions.unsupported.push("validate");
                    actions.scripts.validate = Some(source);
                }
            },
            _ => match af::parse_calculate(&source) {
                Some(calculate) => actions.calculate = calculate,
                None => {
                    actions.unsupported.push("calculate");
                    actions.scripts.calculate = Some(source);
                }
            },
        }
    }
    actions
}

/// Text streams of field values (`/V`, `/DV`) one reading of the form may decode in all, however
/// many fields name the same stream.
pub(crate) const MAX_VALUE_BYTES: usize = 64 << 20;

/// A field's value or default value (`/V`, `/DV`). A text stream is decoded against `budget`, and
/// reads as no value once it is spent, as one that won't decode does.
fn values_of(doc: &Document, value: Option<&Object>, budget: &mut DecodeBudget) -> Vec<String> {
    let Some(raw) = value else { return Vec::new() };
    let resolved = raw.as_ref().map(|_| doc.resolve(raw));
    let present = resolved.as_deref().unwrap_or(raw);
    match present {
        Object::Array(values) => values
            .iter()
            .filter_map(|value| {
                let resolved = value.as_ref().map(|_| doc.resolve(value));
                text_of(resolved.as_deref().unwrap_or(value))
            })
            .collect(),
        _ => {
            let one = match present {
                Object::Stream(stream) => budget.decode(stream).ok().map(|bytes| PdfString::literal(bytes).to_text()),
                value => text_of(value).filter(|text| !text.is_empty() && text != "Off"),
            };
            one.into_iter().collect()
        }
    }
}

/// A choice field's `/I` (ISO 32000-2 Table 234) as option positions, when it is usable: an array
/// of integers "sorted in ascending order", each naming one of `count` options. `None` when it is
/// absent or anything in it is not (a non-integer, a position out of range, out of order or
/// repeated), so the field falls back to `/V`.
pub(crate) fn listed_indices(doc: &Document, choices: &Dict, count: usize) -> Option<Vec<usize>> {
    let raw = choices.get(b"I")?;
    let resolved = raw.as_ref().map(|_| doc.resolve(raw));
    let indices = resolved.as_deref().unwrap_or(raw).as_array()?;
    if indices.len() > count {
        return None;
    }
    let mut next_allowed = 0;
    indices
        .iter()
        .map(|entry| {
            let resolved = entry.as_ref().map(|_| doc.resolve(entry));
            let index = usize::try_from(resolved.as_deref().unwrap_or(entry).as_int()?).ok()?;
            if index >= count || index < next_allowed {
                return None;
            }
            next_allowed = index + 1;
            Some(index)
        })
        .collect()
}

/// The options a choice field shows selected, as ascending positions in `options`, given its
/// values (`/V`) and its usable `/I` ([`listed_indices`]).
///
/// `/I` decides when it names the same export values as `/V`: it "shall be used when two or more
/// elements in the Opt array have different names but the same export value", and "if the items
/// identified by this entry differ from those in the V entry …, the V entry shall be used" (ISO
/// 32000-2 Table 234). Otherwise each value selects the first option with that export value, as
/// the writer numbers `/I` when it is given only an export value, so a pick keeps showing the same
/// option when `/I` is lost. A value no option exports selects nothing.
pub fn selected_options(options: &[(String, String)], values: &[String], listed: Option<&[usize]>) -> Vec<usize> {
    if values.is_empty() {
        return Vec::new();
    }
    let mut remaining = std::collections::HashMap::<&str, usize>::new();
    for value in values {
        *remaining.entry(value.as_str()).or_default() += 1;
    }
    if let Some(listed) = listed.filter(|listed| listed.len() == values.len()) {
        let mut balance = remaining.clone();
        if listed.iter().all(|&index| {
            options.get(index).and_then(|(export, _)| balance.get_mut(export.as_str())).is_some_and(|count| {
                if *count == 0 {
                    false
                } else {
                    *count -= 1;
                    true
                }
            })
        }) {
            return listed.to_vec();
        }
    }

    let mut selected = Vec::with_capacity(remaining.len().min(options.len()));
    for (index, (export, _)) in options.iter().enumerate() {
        if remaining.remove(export.as_str()).is_some() {
            selected.push(index);
            if remaining.is_empty() {
                break;
            }
        }
    }
    selected
}

/// Each export value in `options` with the position of the first option exporting it, so
/// matching values against options takes one pass over each rather than one over the options per
/// value (a file can hold many of both).
pub(crate) fn first_by_export(options: &[(String, String)]) -> std::collections::HashMap<&str, usize> {
    options.iter().enumerate().rev().map(|(index, (export, _))| (export.as_str(), index)).collect()
}

fn rectangle(doc: &Document, raw: Option<&Object>) -> Option<[f64; 4]> {
    let array = doc.resolve(raw?);
    let [x0, y0, x1, y1] = array.as_array()?.as_slice() else { return None };
    let [Some(x0), Some(y0), Some(x1), Some(y1)] = [x0, y0, x1, y1].map(|value| doc.resolve(value).as_f64()) else { return None };
    Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
}

/// Visit pages on demand so a script, copy or tab edit can stop at its target.
pub(crate) fn walk_pages(doc: &Document) -> impl Iterator<Item = ObjRef> + '_ {
    let top = doc.root().and_then(|root| doc.get(root).as_dict()?.reference(b"Pages"));
    top.into_iter().flat_map(|reference| PageWalk::new(doc, reference))
}

/// Snapshot references for callers that need random access or mutate the page tree.
pub(crate) fn page_refs(doc: &Document) -> Vec<ObjRef> {
    walk_pages(doc).collect()
}

/// Depth-first walk over the leaf pages under `top`. It keeps one cursor per open `/Kids` array,
/// never one entry per child, so a child listed many times or shared between nodes is skipped by
/// the seen check without being queued first (`baya_pdf_model::pages` walks the same way).
/// Cycles end at the seen check and at most a million nodes are visited.
pub(crate) struct PageWalk<'a> {
    doc: &'a Document,
    seen: std::collections::HashSet<ObjRef>,
    pub(crate) pending: Vec<(Arc<Object>, usize)>,
    first: Option<ObjRef>,
}

impl<'a> PageWalk<'a> {
    pub(crate) fn new(doc: &'a Document, top: ObjRef) -> Self {
        Self { doc, seen: HashSet::new(), pending: Vec::new(), first: Some(top) }
    }
}

impl Iterator for PageWalk<'_> {
    type Item = ObjRef;

    fn next(&mut self) -> Option<ObjRef> {
        while self.seen.len() < 1_000_000 {
            let reference = if let Some(root) = self.first.take() {
                root
            } else {
                let (children, index) = self.pending.last_mut()?;
                let Some(child) = children.as_array().and_then(|kids| kids.get(*index)) else {
                    self.pending.pop();
                    continue;
                };
                *index += 1;
                let Some(reference) = child.as_ref() else { continue };
                reference
            };
            if !self.seen.insert(reference) {
                continue;
            }
            let object = self.doc.get(reference);
            let Some(dict) = object.as_dict() else { continue };
            if dict.name(b"Type") != Some(b"Page")
                && let Some(children) = dict.get(b"Kids")
            {
                self.pending.push((self.doc.resolve(children), 0));
            } else {
                return Some(reference);
            }
        }
        None
    }
}

/// The AcroForm dictionary.
pub fn acroform(doc: &Document) -> Option<Dict> {
    acroform_object(doc)?.as_dict().cloned()
}

pub(crate) fn acroform_object(doc: &Document) -> Option<std::sync::Arc<Object>> {
    let catalog = doc.get(doc.root()?);
    let entry = catalog.as_dict()?.get(b"AcroForm")?;
    Some(doc.resolve(entry))
}

#[derive(Clone, Default)]
struct Inherited<'a> {
    name: String,
    ft: Option<&'a [u8]>,
    ff: Option<u32>,
    v: Option<&'a Object>,
    dv: Option<&'a Object>,
    da: Option<std::rc::Rc<str>>,
    q: Option<i64>,
    max_len: Option<usize>,
}

/// Every terminal field: the `/Fields` tree in order, then the fields reachable only through the
/// page annotations (see [`adopt_page_fields`]).
pub fn fields(doc: &Document) -> Vec<Field> {
    fields_with_adopted(doc).items
}

/// How many of [`fields`] were reachable only through the page annotations: the form's `/Fields`
/// list names none or only some of them, so the leniency that adopts them is worth recording.
pub fn adopted_page_fields(doc: &Document) -> usize {
    fields_with_adopted(doc).adopted_page_fields
}

/// The terminal fields and page-only fields adopted while reading a form.
#[derive(Clone, Debug, PartialEq)]
pub struct Fields {
    /// Terminal fields in tree order, followed by adopted page-only fields.
    pub items: Vec<Field>,
    /// How many fields were reachable only through page annotations.
    pub adopted_page_fields: usize,
}

/// Read all terminal fields and the page-only adoption count in one enumeration.
///
/// The last reading on this thread is kept with the state of the document it read
/// ([`craft_pdf::cos::ReadState`], which every change to the document replaces), and a document
/// that still reads as that state gets a copy of it instead of a new walk. One form edit reads
/// the fields in several steps (filling, recalculating, the XFA data, the view), most of them
/// with nothing changed since the step before: on a form with a thousand fields each walk takes
/// tens of milliseconds.
pub fn fields_with_adopted(doc: &Document) -> Fields {
    let read = || {
        let (items, adopted_page_fields) = enumerate(doc);
        Fields { items, adopted_page_fields }
    };
    LAST_READING
        .try_with(|slot| {
            if let Some(cached) = slot.try_borrow().ok().and_then(|saved| {
                let (state, fields) = saved.as_ref()?;
                state.matches(doc).then(|| fields.clone())
            }) {
                return cached;
            }

            let current = read();
            if let Ok(mut slot) = slot.try_borrow_mut() {
                slot.replace((doc.read_state(), current.clone()));
            }
            current
        })
        .unwrap_or_else(|_| read())
}

thread_local! {
    /// The last [`fields_with_adopted`] on this thread, with the state of the document it read.
    /// One entry: one form's fields, and the objects that document had changed when it was read.
    static LAST_READING: std::cell::RefCell<Option<(craft_pdf::cos::ReadState, Fields)>> = const { std::cell::RefCell::new(None) };
    /// Whole-form walks ([`enumerate`]) on this thread.
    static FORM_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times this thread has walked a whole form: [`fields`] and the readings like it, but
/// not one answered from the last reading. Per thread, so tests running in parallel don't count
/// each other's; for tests that check how often an edit reads the form.
#[doc(hidden)]
pub fn form_reads_on_this_thread() -> usize {
    FORM_READS.try_with(std::cell::Cell::get).unwrap_or(0)
}

pub(crate) fn enumerate(doc: &Document) -> (Vec<Field>, usize) {
    let _ = FORM_READS.try_with(|n| n.set(n.get().saturating_add(1)));
    let af = acroform(doc);
    let mut page_of = std::collections::HashMap::new();
    let mut annot_index = std::collections::HashMap::new();
    let mut by_parent: HashMap<ObjRef, Vec<ObjRef>> = HashMap::new();
    let mut adoption_candidates = Vec::new();
    let pages = page_refs(doc);
    for (page, &reference) in pages.iter().enumerate() {
        let object = doc.get(reference);
        let Some(annots) = object.as_dict().and_then(|dict| dict.get(b"Annots")).map(|value| doc.resolve(value)) else { continue };
        for (position, stored) in annots.as_array().into_iter().flatten().enumerate() {
            let Some(reference) = stored.as_ref() else { continue };
            let std::collections::hash_map::Entry::Vacant(slot) = page_of.entry(reference) else { continue };
            slot.insert(page);
            annot_index.insert(reference, position);
            let annotation = doc.get(reference);
            if let Some(dict) = annotation.as_dict().filter(|dict| dict.name(b"Subtype") == Some(b"Widget")) {
                let named = dict.contains(b"T");
                if !named && let Some(parent) = dict.reference(b"Parent") {
                    by_parent.entry(parent).or_default().push(reference);
                }
                if named || dict.contains(b"FT") || dict.contains(b"Parent") {
                    adoption_candidates.push(reference);
                }
            }
        }
    }
    let base = match &af {
        Some(af) => Inherited {
            da: af.get(b"DA").and_then(|o| text_of(&doc.resolve(o))).map(std::rc::Rc::from),
            q: af.get(b"Q").and_then(|o| doc.resolve(o).as_int()),
            ..Default::default()
        },
        None => Inherited::default(),
    };
    let mut out = Vec::new();
    let listed_roots: Vec<ObjRef> = af
        .as_ref()
        .and_then(|af| af.get(b"Fields").map(|o| doc.resolve(o)).and_then(|o| o.as_array().cloned()))
        .unwrap_or_default()
        .iter()
        .filter_map(Object::as_ref)
        .collect();
    let mut seen = Seen {
        fields: std::collections::HashSet::new(),
        widgets: std::collections::HashSet::new(),
        roots: listed_roots.iter().copied().collect(),
        path: Vec::new(),
        by_parent,
        page_positions: pages.iter().enumerate().map(|(index, &reference)| (reference, index)).collect(),
        scripts: script_budget(),
        values: DecodeBudget::new(MAX_VALUE_BYTES, 0),
    };
    for r in listed_roots {
        // A `/Fields` entry that is a nameless kid of a field `/Fields` doesn't list is read
        // through that field, which names it (ISO 32000-2 §12.7.4.2). A kid a field already read
        // has claimed as its widget is not read again as a nameless field; one its parent's
        // `/Kids` omits is still read on its own, as before.
        let nameless_kid = doc.get(r).as_dict().is_some_and(|d| !d.contains(b"T") && d.contains(b"Parent"));
        if nameless_kid {
            if let Some(root) = unlisted_root(doc, r, &seen.fields) {
                walk(doc, root, &base, &page_of, &mut seen, &mut out, 0);
            }
            if seen.widgets.contains(&r) {
                continue;
            }
        }
        walk(doc, r, &base, &page_of, &mut seen, &mut out, 0);
    }
    let listed = out.len();
    adopt_page_fields(doc, adoption_candidates, &base, &page_of, &mut seen, &mut out);
    let adopted = out.len() - listed;
    rank_tabs(doc, &pages, &annot_index, &mut out);
    (out, adopted)
}

/// Widget annotations no `/Fields` entry reaches are adopted as fields, as Acrobat and the
/// browsers do: some writers list only some of the fields, or none at all. Each widget is adopted
/// through its topmost unlisted `/Parent`, so a field split across several widgets stays one
/// field. Tree-listed fields keep their order first; the rest follow in page-annotation order.
fn adopt_page_fields(
    doc: &Document,
    candidates: Vec<ObjRef>,
    base: &Inherited<'_>,
    page_of: &HashMap<ObjRef, usize>,
    seen: &mut Seen,
    out: &mut Vec<Field>,
) {
    for reference in candidates {
        if seen.fields.contains(&reference) || seen.widgets.contains(&reference) {
            continue;
        }
        if let Some(root) = unlisted_root(doc, reference, &seen.fields) {
            walk(doc, root, base, page_of, seen, out, 0);
        }
    }
}

/// The topmost field above `r` (itself without a `/Parent`), or `None` when `r` or an ancestor is
/// already reachable from the `/Fields` tree, or a `/Parent` loop hides the top.
fn unlisted_root(doc: &Document, mut root: ObjRef, listed: &std::collections::HashSet<ObjRef>) -> Option<ObjRef> {
    let mut chain = [root; 64];
    for depth in 0..chain.len() {
        if listed.contains(&root) || chain[..depth].contains(&root) {
            return None;
        }
        chain[depth] = root;
        let object = doc.get(root);
        match object.as_dict().and_then(|dict| parent_of(doc, dict)) {
            Some(parent) => root = parent,
            None => return Some(root),
        }
    }
    None
}

/// What one reading of the form's fields has used: the field and widget dictionaries read, the
/// script budget their actions share, and the budget their value streams share.
struct Seen {
    fields: std::collections::HashSet<ObjRef>,
    /// A widget belongs to the first field that lists it, however often it is listed.
    widgets: std::collections::HashSet<ObjRef>,
    /// The fields `/Fields` lists: root fields, with no ancestors (ISO 32000-2 §12.7.3, Table 224).
    roots: std::collections::HashSet<ObjRef>,
    /// The fields being walked, outermost first, whose `/Kids` are being read.
    path: Vec<ObjRef>,
    /// The page widgets (no `/T`) that name each field as their `/Parent`, in page-annotation order.
    by_parent: std::collections::HashMap<ObjRef, Vec<ObjRef>>,
    page_positions: HashMap<ObjRef, usize>,
    scripts: DecodeBudget,
    values: DecodeBudget,
}

/// Whether `k`, listed in the `/Kids` of field `r`, is not a child of `r` after all: `r` itself or
/// a field `r` descends from (a loop), or a root field (one `/Fields` lists) that doesn't name `r`
/// as its `/Parent`. Root fields have no ancestors (ISO 32000-2 §12.7.3, Table 224), and a
/// child names its parent (§12.7.4.1, Table 226): only the `/Kids` entry says otherwise, so the
/// field is read as the root it is, and `r` keeps its other kids.
fn not_a_child(doc: &Document, seen: &Seen, parent: ObjRef, child: ObjRef) -> bool {
    if child == parent || seen.path.contains(&child) {
        return true;
    }
    if !seen.roots.contains(&child) {
        return false;
    }
    let object = doc.get(child);
    !object.as_dict().is_some_and(|dict| dict.reference(b"Parent") == Some(parent))
}

/// Read the field at `r` and the fields under it into `out`, with what they inherit from
/// `parent`: kids with a name are fields of their own, kids without are this field's widgets.
fn walk(
    doc: &Document,
    r: ObjRef,
    parent: &Inherited<'_>,
    page_of: &std::collections::HashMap<ObjRef, usize>,
    seen: &mut Seen,
    out: &mut Vec<Field>,
    depth: usize,
) {
    if depth > 64 || !seen.fields.insert(r) {
        return;
    }
    let obj = doc.get(r);
    let Some(d) = obj.as_dict() else { return };
    let mut inh = parent.clone();
    if let Some(t) = d.get(b"T").and_then(|o| text_of(&doc.resolve(o))) {
        inh.name = if inh.name.is_empty() { t } else { format!("{}.{t}", inh.name) };
    }
    if let Some(ft) = d.name(b"FT") {
        inh.ft = Some(ft);
    }
    if let Some(ff) = field_flags(doc, d) {
        inh.ff = Some(ff);
    }
    for (k, slot) in [(&b"V"[..], &mut inh.v), (b"DV", &mut inh.dv)] {
        if let Some(v) = d.get(k) {
            *slot = Some(v);
        }
    }
    if let Some(da) = d.get(b"DA").and_then(|o| text_of(&doc.resolve(o))) {
        inh.da = Some(std::rc::Rc::from(da));
    }
    if let Some(q) = d.get(b"Q").and_then(|o| doc.resolve(o).as_int()) {
        inh.q = Some(q);
    }
    if let Some(m) = d.get(b"MaxLen").and_then(|o| doc.resolve(o).as_int()) {
        // Compatibility: some writers emit zero for an unlimited text field. Keep /MaxLen
        // untouched in the object graph, but expose only positive limits to both UI and API.
        // An explicit zero also clears an inherited limit rather than inheriting it again.
        inh.max_len = usize::try_from(m).ok().filter(|limit| *limit > 0);
    }
    let children = d.get(b"Kids").map(|value| doc.resolve(value));
    let refs = children.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref);
    let (field_kids, mut kids): (Vec<_>, Vec<_>) = refs.partition(|&child| doc.get(child).as_dict().is_some_and(|dict| dict.contains(b"T")));
    let field_kids: Vec<ObjRef> = field_kids.into_iter().filter(|k| !not_a_child(doc, seen, r, *k)).collect();
    if !field_kids.is_empty() {
        seen.path.push(r);
        for k in field_kids {
            // A fully qualified name is built up the field's own `/Parent` chain (ISO 32000-2
            // §12.7.4.2). A kid that doesn't name this field as its `/Parent` is named from its
            // own chain, as other readers name it; it still inherits this field's attributes.
            // The `/Parent` as written: `qualified_name` follows an object that only refers on,
            // and names a missing one as no parent.
            let parent = doc.get(k).as_dict().and_then(|kd| kd.reference(b"Parent"));
            if parent == Some(r) {
                walk(doc, k, &inh, page_of, seen, out, depth + 1);
            } else {
                let mut own = inh.clone();
                own.name = parent.and_then(|p| qualified_name(doc, p)).unwrap_or_default();
                walk(doc, k, &own, page_of, seen, out, depth + 1);
            }
        }
        seen.path.pop();
        // "A field's children in the hierarchy may also include widget annotations" (ISO 32000-2
        // §12.7.4): widget annotations listed beside named kids are still this field's widgets,
        // read as a field of this name next to the named kids.
        kids.retain(|k| doc.get(*k).as_dict().is_some_and(|kd| kd.name(b"Subtype") == Some(b"Widget")));
        if kids.is_empty() {
            return;
        }
    }
    // A field of no kind this reads is skipped before it claims widgets or scripts, which a later
    // field listing them then reads.
    let ff = inh.ff.unwrap_or(0);
    let kind = match inh.ft {
        Some(b"Tx") => FieldKind::Text,
        Some(b"Btn") if ff & flags::PUSH_BUTTON != 0 => FieldKind::PushButton,
        Some(b"Btn") if ff & flags::RADIO != 0 => FieldKind::Radio,
        Some(b"Btn") => FieldKind::CheckBox,
        Some(b"Ch") if ff & flags::COMBO != 0 => FieldKind::Combo,
        Some(b"Ch") => FieldKind::List,
        Some(b"Sig") => FieldKind::Signature,
        _ => return,
    };
    // A child names its parent (ISO 32000-2 §12.7.4.1, Table 226): a page widget naming this field
    // is one of its widgets even when its `/Kids` leave it out, as MuPDF and PDFium read it.
    // A field's widgets are its widget kids. The field dictionary is its own widget only when it
    // has none (no kid whose `/Subtype` is `/Widget`): field and widget are merged "when a field has only a single associated widget
    // annotation" (ISO 32000-2 §12.7.4), so a merged dictionary that also lists widget kids is a
    // field whose buttons are those kids, not one more (often zero-area) button.
    let attached_widgets = seen.by_parent.get(&r).into_iter().flatten().copied();
    let standalone =
        d.contains(b"Rect") && !kids.iter().any(|&kid| doc.get(kid).as_dict().is_some_and(|dict| dict.name(b"Subtype") == Some(b"Widget")));
    let mut widget_refs = Vec::new();
    if standalone {
        if seen.widgets.insert(r) {
            widget_refs.push(r);
        }
    } else {
        widget_refs.extend(kids.into_iter().chain(attached_widgets).filter(|&widget| seen.widgets.insert(widget)));
    }
    let actions = actions_of(doc, d, &widget_refs, &mut seen.scripts);
    let button = if kind == FieldKind::PushButton { button_action(doc, d, &widget_refs, &seen.page_positions, &mut seen.scripts) } else { None };
    let look = ReadWidget { field: r, kind, field_flags: ff, field_dict: d, appearance: inh.da.as_deref().unwrap_or("/Helv 0 Tf 0 g") };
    let widgets = widget_refs
        .into_iter()
        .filter_map(|reference| {
            let mut widget = look.load(doc, reference, &mut seen.scripts)?;
            widget.page = page_of.get(&reference).copied();
            Some(widget)
        })
        .collect();
    let stored_options = d.get(b"Opt").map(|value| doc.resolve(value));
    let options = stored_options
        .as_deref()
        .and_then(Object::as_array)
        .into_iter()
        .flatten()
        .filter_map(|o| match &*doc.resolve(o) {
            Object::Array(pair) if pair.len() >= 2 => Some((text_of(&doc.resolve(&pair[0]))?, text_of(&doc.resolve(&pair[1]))?)),
            other => text_of(other).map(|t| (t.clone(), t)),
        })
        .collect::<Vec<(String, String)>>();
    let mut value = values_of(doc, inh.v, &mut seen.values);
    // A list box without MultiSelect selects one option: "if clear, at most one item shall be
    // selected" (ISO 32000-2 Table 233). Given an array /V or /DV anyway, it holds the first
    // value only, and shows and resets to it; the file keeps its entries until the field is filled.
    let mut default = values_of(doc, inh.dv, &mut seen.values);
    let single = kind == FieldKind::List && ff & flags::MULTI_SELECT == 0;
    let single_value_is_array = single && inh.v.is_some_and(|v| doc.resolve(v).as_array().is_some());
    if single {
        value.truncate(1);
        default.truncate(1);
    }
    let mut selected = match kind {
        FieldKind::Combo | FieldKind::List => selected_options(&options, &value, listed_indices(doc, d, options.len()).as_deref()),
        _ => Vec::new(),
    };
    if single {
        selected.truncate(1);
    }
    out.push(Field {
        name: inh.name.clone(),
        obj: r,
        kind,
        value,
        default,
        flags: ff,
        max_len: inh.max_len,
        options,
        selected,
        single_value_is_array,
        da: inh.da.as_deref().unwrap_or("/Helv 0 Tf 0 g").to_owned(),
        quadding: inh.q.unwrap_or(0),
        tooltip: d.get(b"TU").and_then(|o| text_of(&doc.resolve(o))),
        widgets,
        actions,
        button,
    });
}

struct ReadWidget<'a> {
    field: ObjRef,
    kind: FieldKind,
    field_flags: u32,
    field_dict: &'a Dict,
    appearance: &'a str,
}

impl ReadWidget<'_> {
    fn load(&self, doc: &Document, reference: ObjRef, scripts: &mut DecodeBudget) -> Option<Widget> {
        let source = doc.get(reference);
        let widget = source.as_dict()?;
        let annot = widget.get(b"F").and_then(|entry| doc.resolve(entry).as_int()).unwrap_or_default();
        let flag_bits = self.field_flags | if reference == self.field { 0 } else { field_flags(doc, widget).unwrap_or_default() };
        let actions = widget.get(b"AA").map(|entry| doc.resolve(entry));
        let actions = actions.as_deref().and_then(Object::as_dict);
        let text_action = if self.kind == FieldKind::Text {
            let primary = actions.and_then(|actions| actions.get(b"U")).or_else(|| widget.get(b"A"));
            primary
                .filter(|entry| doc.resolve(entry).as_dict().is_some_and(|dict| dict.name(b"S") == Some(b"JavaScript")))
                .and_then(|entry| script(doc, entry, scripts))
        } else {
            None
        };
        let (state, caption, list) = match self.kind {
            FieldKind::CheckBox | FieldKind::Radio => (widget_on_state(doc, widget), None, None),
            FieldKind::PushButton => {
                let caption = widget.get(b"MK").and_then(|entry| {
                    let look = doc.resolve(entry);
                    let label = doc.resolve(look.as_dict()?.get(b"CA")?);
                    Some(label.as_string()?.to_text())
                });
                (None, caption, None)
            }
            FieldKind::List => (None, None, Some(appearance::list_rows_of(doc, self.appearance, Some(self.field_dict), widget))),
            _ => (None, None, None),
        };
        Some(Widget {
            obj: reference,
            page: None,
            rect: rectangle(doc, widget.get(b"Rect")).unwrap_or([0.0; 4]),
            on_state: state,
            state: widget.name(b"AS").map(name_text),
            tab: usize::MAX,
            locked: annot & 128 != 0,
            hidden: annot & 34 != 0,
            read_only: flag_bits & flags::READ_ONLY != 0,
            rotation: appearance::mk_rotation(doc, widget),
            caption,
            mouse_up_script: text_action,
            mouse_down: actions.is_some_and(|actions| actions.contains(b"D")),
            list,
            round: self.kind == FieldKind::Radio || self.kind == FieldKind::CheckBox && appearance::is_round(doc, widget),
        })
    }
}

fn widget_on_state(doc: &Document, widget: &Dict) -> Option<String> {
    let appearances = doc.resolve(widget.get(b"AP")?);
    let states = doc.resolve(appearances.as_dict()?.get(b"N")?);
    states.as_dict()?.iter().find_map(|(name, _)| (name != b"Off").then(|| name_text(name)))
}

pub(crate) fn field_flags(doc: &Document, dict: &Dict) -> Option<u32> {
    dict.get(b"Ff").and_then(|value| doc.resolve(value).as_int()).and_then(|value| u32::try_from(value).ok())
}
