//! Turn laid-out pages into PDF objects inside an open document: page dictionaries with content
//! streams (standard-14 fonts, WinAnsi), image XObjects and AcroForm widgets. Widget appearance
//! streams are left empty here; the forms layer regenerates them from the field dictionaries.

use std::collections::{HashMap, HashSet};

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString, Stream};
use fonts::{literal, win_ansi};

use crate::XfaError;
use crate::layout::{Action, BorderShape, Form, Item, Page, Rounded, Turned, Widget, WidgetKind};
use crate::model::Rect;
use crate::text::{Face, Family, Span};

mod common;
mod strip;
mod widgets;

pub use common::jpeg_size;
pub(crate) use common::rounded;
use common::{
    all_faces, content_hash, empty_form, hex32, jpeg_info, js_action, js_string, n, parse_hex32, rgb, rgb_array, standard_font, state_name,
};
pub(crate) use strip::USAGE_RIGHTS_REMOVED;
use strip::drop_usage_rights;
use strip::earlier_groups;
pub use strip::{Stripped, XfaShape, existing_layout, strip, xfa_shape};

/// Private key on generated fields: the template's SOM path, so data can be put back.
pub const SOM_KEY: &[u8] = b"PCSom";
/// Private key on the AcroForm: what laying the form out produced, so a reopened file is not
/// laid out again.
pub const LAYOUT_KEY: &[u8] = b"PCXfaLayout";
/// Private key on generated push buttons whose template has a click script: the button has no
/// PDF action (the script is XFA's, not Acrobat JavaScript); Skaf runs the script by the
/// field's SOM path.
pub const CLICK_KEY: &[u8] = b"PCXfaClick";
/// Private key on generated date fields: text the date pattern doesn't read is kept, and shown,
/// as typed, as an XFA form keeps it (the forms layer reads this key).
pub const DATE_KEY: &[u8] = b"PCXfaDate";
/// Private key on the fields generated to name a signature field by its SOM path, one for each
/// step of the path above it (`form1[0]`, then `page1[0]`): a new layout replaces them with the
/// fields they hold.
pub const NODE_KEY: &[u8] = b"PCXfaNode";

/// Private key on each page laying the form out writes: the name of the page area the page was
/// made from. The n-th page with a name is that area's `[n-1]` instance, which scripts address
/// even when no field on the page is left to show it (see `page_area_uses`).
pub const AREA_KEY: &[u8] = b"PCXfaArea";

pub struct Written {
    pub pages: usize,
    pub fields: usize,
    pub warnings: Vec<String>,
    /// Usage rights were taken off the catalog (laying the form out voided them).
    pub usage_rights: bool,
}

/// On a push button generated for an XFA image field: clicking it picks a picture (the forms
/// layer reads this key).
pub const IMAGE_FIELD_KEY: &[u8] = b"PCXfaImage";

/// On an optional content group Skaf made for what a form shows only on screen (`/Screen`)
/// or only in print (`/Print`): a later layout of the form finds and reuses it.
pub const RELEVANT_KEY: &[u8] = b"PCXfaRelevant";

/// The optional content groups of [`RELEVANT_KEY`], by index: what the key says, the group's
/// resource name on the pages, its `/Name`, and its view and print states.
const GROUPS: [(&str, &str, &str, &str, &str); 2] =
    [("Screen", "PCXfaScreen", "Form: screen only", "ON", "OFF"), ("Print", "PCXfaPrint", "Form: print only", "OFF", "ON")];

/// On a check box or radio button generated for a round XFA check button (`shape="round"`): its
/// background and border are drawn as a circle, not the widget's rectangle (the forms layer
/// reads this key).
pub const ROUND_KEY: &[u8] = b"PCXfaRound";

/// On an image XObject written for a picture: the SHA-256 (hex) of the picture's bytes. A
/// re-layout (after every script event) finds the XObjects on the pages it replaces by this,
/// and reuses them instead of decoding and embedding the same picture again. Nothing is kept
/// in the catalog, and a match is by the picture's own hash, never by a map read from the file.
const IMAGE_SHA_KEY: &[u8] = b"PCXfaSHA256";
/// Most pages searched for earlier pictures.
const MAX_PAGES_SEARCHED: usize = 10_000;
/// Most pictures remembered from earlier passes.
const MAX_REMEMBERED_IMAGES: usize = 1000;

#[derive(Clone, Copy)]
enum GroupState {
    Missing,
    Available(ObjRef),
    Drawn(ObjRef),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContentView {
    Always,
    Screen,
    Print,
}

impl ContentView {
    fn group(self) -> Option<usize> {
        match self {
            Self::Always => None,
            Self::Screen => Some(0),
            Self::Print => Some(1),
        }
    }

    fn close(&mut self, out: &mut Vec<u8>) {
        if std::mem::replace(self, Self::Always) != Self::Always {
            out.extend_from_slice(b"EMC\n");
        }
    }
}

#[derive(Clone, Copy)]
enum Orientation {
    Upright,
    Turned([f64; 6]),
}

enum RadioSelection {
    Unselected,
    Selected(String),
}

struct PendingRadioGroup {
    id: ObjRef,
    kids: Vec<ObjRef>,
    selection: RadioSelection,
}

impl PendingRadioGroup {
    fn observe(&mut self, selection: RadioSelection) {
        if matches!(selection, RadioSelection::Selected(_)) {
            self.selection = selection;
        }
    }
}

impl GroupState {
    fn earlier(id: Option<ObjRef>) -> Self {
        id.map_or(Self::Missing, Self::Available)
    }

    fn drawn(self) -> Option<ObjRef> {
        match self {
            Self::Drawn(id) => Some(id),
            Self::Missing | Self::Available(_) => None,
        }
    }
}

struct Emitter<'a> {
    doc: &'a mut Document,
    /// Image XObjects by content hash: those from earlier passes, then this one's.
    images: HashMap<[u8; 32], ObjRef>,
    fields: Vec<ObjRef>,
    radio_groups: HashMap<String, PendingRadioGroup>,
    field_count: usize,
    warnings: Vec<String>,
    /// The signatures the file holds, by the SOM path of the field signed.
    signed: HashMap<String, Signed>,
    /// The screen-only and print-only optional content groups ([`GROUPS`]): an earlier layout's,
    /// or made when first needed.
    groups: [GroupState; 2],
    /// The full names of the fields the file came with, which a generated name must not repeat.
    taken: HashSet<String>,
    /// The fields above the signature fields named by their SOM paths, by the path they name:
    /// each one's object and the fields it holds.
    nodes: HashMap<String, (ObjRef, Vec<ObjRef>)>,
}

/// A signature field of the file that has been signed.
struct Signed {
    /// Its `V`: the signature dictionary (a reference, as the file has it).
    value: Object,
    /// Its widget's `AP`: what the signer's application drew in the box.
    appearance: Option<Object>,
}

/// Most fields looked at for signatures, counted as they are queued.
const MAX_FIELDS_SEARCHED: usize = 20_000;
/// Deepest field nesting followed.
const MAX_FIELD_DEPTH: usize = 32;
/// Most `/Fields` and `/Kids` entries read while looking, repeats included.
const MAX_KIDS_READ: usize = 1 << 20;

/// The fields the document came with: the full name of each, and the signed signature fields by
/// SOM path. Signing applications name a dynamic form's fields by their SOM path
/// (`form1[0].page1[0].sign[0]`), which is how a laid-out signature box finds its signature. A
/// field an earlier layout pass generated gives no name, but a signature on it is kept, by its
/// `/PCSom`, so a new layout keeps the box signed.
fn existing_fields(doc: &Document, catalog: &Dict) -> (HashMap<String, Signed>, HashSet<String>) {
    use std::rc::Rc;
    fn text(doc: &Document, d: &Dict, key: &[u8]) -> Option<String> {
        d.get(key).and_then(|v| doc.resolve(v).as_string().map(|text| text.to_text()))
    }
    let acro = catalog.get(b"AcroForm").map(|v| doc.resolve(v));
    let fields = acro.as_deref().and_then(Object::as_dict).and_then(|d| d.get(b"Fields")).map(|v| doc.resolve(v));
    let mut walk = FieldQueue::default();
    let mut signed = HashMap::new();
    let mut used = HashSet::new();
    let root: Rc<str> = Rc::from("");
    if let Some(fields) = fields.as_deref().and_then(Object::as_array) {
        walk.queue(fields, &root, false, 0);
    }
    while let Some((id, path, inherited, level)) = walk.stack.pop() {
        let object = doc.get(id);
        let Some(dict) = object.as_dict() else { continue };
        let child_list = dict.get(b"Kids").map(|value| doc.resolve(value));
        let kids = child_list.as_deref().and_then(Object::as_array).map(Vec::as_slice).unwrap_or_default();
        let container = dict.contains(NODE_KEY);
        let generated = !container && dict.contains(SOM_KEY);
        let (name, signature) = if container {
            (Rc::clone(&root), false)
        } else if generated {
            (text(doc, dict, SOM_KEY).map_or_else(|| Rc::clone(&root), Rc::from), dict.name(b"FT") == Some(b"Sig"))
        } else {
            let full = match text(doc, dict, b"T") {
                None => path,
                Some(local) if path.is_empty() => Rc::from(local),
                Some(local) => Rc::from(format!("{path}.{local}")),
            };
            if !full.is_empty() {
                used.insert(full.to_string());
            }
            (full, dict.name(b"FT").map_or(inherited, |kind| kind == b"Sig"))
        };
        if signature
            && (!generated || text(doc, dict, SOM_KEY).is_some())
            && let Some(value) = dict.get(b"V").filter(|v| doc.resolve(v).as_dict().is_some())
        {
            let appearance = dict
                .get(b"AP")
                .cloned()
                .or_else(|| if generated { None } else { walk.find_map(kids, |kid| doc.resolve(kid).as_dict()?.get(b"AP").cloned()) });
            signed.entry(name.to_string()).or_insert_with(|| Signed { value: value.clone(), appearance });
        }
        if !generated && level < MAX_FIELD_DEPTH {
            walk.queue(kids, &name, signature, level + 1);
        }
    }
    (signed, used)
}

/// Required (`Ff` bit 2), which viewers outline when they highlight a form's fields, for widget
/// `w` when it must be filled in. A radio button's flags are its group's (the group takes it,
/// [`Emitter::radio_group`]), and a push button keeps no value (ISO 32000-2 §12.7.5.2.2), so
/// there is nothing it could be required to hold.
fn required_flag(w: &Widget) -> i64 {
    if w.required && !matches!(w.kind, WidgetKind::Radio { .. } | WidgetKind::Button { .. }) { 1 << 1 } else { 0 }
}

/// The fields [`existing_fields`] still has to look at: each with its parent's full name,
/// whether it inherits a signature type, and its depth.
#[derive(Default)]
struct FieldQueue {
    stack: Vec<(ObjRef, std::rc::Rc<str>, bool, usize)>,
    /// The shallowest depth each object number was queued at: [`Document::get`] finds a field
    /// by number alone, so `5 0 R` and `5 1 R` are the same field.
    seen: HashMap<u32, usize>,
    /// Entries pushed onto `stack`, a field queued again at a shallower depth included.
    pushed: usize,
    /// `/Fields` and `/Kids` entries read while queuing.
    read: usize,
    /// `/Kids` entries read while searching for a signed field's appearance.
    searched: usize,
}

impl FieldQueue {
    /// The first of `kids` for which `f` gives a value. At most [`MAX_KIDS_READ`] entries are
    /// looked at in all: signed fields sharing one long `/Kids` would otherwise each search all
    /// of it. The searches have a budget of their own, apart from the one for queuing, so a
    /// search can never leave a field's kids unqueued. Past the limit nothing more is looked at.
    fn find_map<T>(&mut self, kids: &[Object], mut f: impl FnMut(&Object) -> Option<T>) -> Option<T> {
        let remaining = MAX_KIDS_READ.saturating_sub(self.searched);
        kids.iter().take(remaining).find_map(|kid| {
            self.searched += 1;
            f(kid)
        })
    }

    /// Queue the fields `kids` lists, each the first time it is listed. Fields and kids are
    /// indirect references (ISO 32000-2 §12.7.3.1); anything else is skipped. A field listed
    /// again, by this list or another, under any generation, takes no room, unless it is now
    /// shallower than where it was queued: first reached at [`MAX_FIELD_DEPTH`], its kids would
    /// otherwise never be read. So a field is queued at most once per depth, and at most
    /// [`MAX_FIELDS_SEARCHED`] entries are ever queued: a field listing one kid many times, or
    /// fields sharing one long `/Kids`, would otherwise queue it all on every visit. Reading the
    /// repeats costs too, so at most [`MAX_KIDS_READ`] entries are read in all.
    fn queue(&mut self, kids: &[Object], prefix: &std::rc::Rc<str>, is_sig: bool, depth: usize) {
        for entry in kids.iter().take(MAX_KIDS_READ.saturating_sub(self.read)) {
            if self.pushed >= MAX_FIELDS_SEARCHED {
                break;
            }
            self.read += 1;
            let Some(id) = entry.as_ref() else { continue };
            let best = self.seen.entry(id.num).or_insert(usize::MAX);
            if depth < *best {
                *best = depth;
                self.pushed += 1;
                self.stack.push((id, prefix.clone(), is_sig, depth));
            }
        }
    }
}

impl Emitter<'_> {
    fn da(face: &Face) -> Vec<u8> {
        format!("/{} {} Tf {} rg", face.resource_name(), n(face.size), rgb(face.color)).into_bytes()
    }

    /// The field of radio group `group`, which button `w` is a kid of: the one an earlier button
    /// made (required too when `w` must be chosen), or a new field of the form, with `w`'s text
    /// look and the group's SOM path (the button's without its last step).
    fn radio_group(&mut self, w: &Widget, group: &str, selection: RadioSelection) -> Result<ObjRef, XfaError> {
        if let Some(group) = self.radio_groups.get_mut(group) {
            let id = group.id;
            if w.required {
                self.doc.update_dict(id, |dict| dict.set(b"Ff".to_vec(), Object::Int(dict.int(b"Ff").unwrap_or_default() | 2)))?;
            }
            group.observe(selection);
            return Ok(id);
        }
        let som = w.som.rsplit_once('.').map_or(w.som.as_str(), |(prefix, _)| prefix);
        let mut dict = Dict::new();
        for (key, value) in [
            (b"FT".as_slice(), Object::name("Btn")),
            (b"V", Object::name("Off")),
            (b"T", Object::String(PdfString::text(group))),
            (b"Ff", Object::Int(0xc000 | (i64::from(w.required) << 1))),
            (b"DA", Object::String(PdfString::literal(Self::da(&w.face)))),
            (b"Kids", Object::Array(Vec::new())),
            (SOM_KEY, Object::String(PdfString::text(som))),
        ] {
            dict.set(key.to_vec(), value);
        }
        let id = self.doc.add(Object::Dict(dict));
        self.radio_groups.insert(group.into(), PendingRadioGroup { id, kids: Vec::new(), selection });
        self.fields.push(id);
        self.field_count += 1;
        Ok(id)
    }

    /// Fill in widget `w`'s field by its kind (field type, flags, value, appearance states, items,
    /// action) in `d` and `mk`. Returns its field flags, whether it is a top-level field (not a kid
    /// of its radio group's field, nor a signature field under the fields generated for its SOM
    /// path), and for such a signature field the SOM path of the generated field above it.
    fn populate_widget_kind(&mut self, w: &Widget, d: &mut Dict, mk: &mut Dict) -> Result<(i64, bool, Option<String>), XfaError> {
        let pdf_text = |s: &str| Object::String(PdfString::text(s));
        let mut flags = i64::from(w.read_only) | required_flag(w);
        let mut top = true;
        let mut owner = None;
        let kind = match &w.kind {
            WidgetKind::Text | WidgetKind::Password | WidgetKind::Date(_) | WidgetKind::Time(_) => {
                flags |= (i64::from(w.multiline) << 12) | (i64::from(w.kind == WidgetKind::Password) << 13) | (i64::from(w.no_scroll) << 23);
                if let Some(limit) = w.max_chars {
                    d.set(b"MaxLen".to_vec(), Object::Int(limit.min(100_000) as i64));
                }
                for (key, value) in [(b"V".as_slice(), &w.value), (b"DV", &w.default)] {
                    if let Some(text) = value {
                        d.set(key.to_vec(), pdf_text(text));
                    }
                }
                let format = match &w.kind {
                    WidgetKind::Date(p) => Some(("Date", p)),
                    WidgetKind::Time(p) => Some(("Time", p)),
                    _ => None,
                };
                if let Some((family, pattern)) = format {
                    let mut actions = Dict::new();
                    for (key, verb, source) in [(b'F', "Format", w.display_date.as_ref().unwrap_or(pattern)), (b'K', "Keystroke", pattern)] {
                        let literal = js_string(source);
                        actions.set(vec![key], js_action(&format!("AF{family}_{verb}Ex({literal});")));
                    }
                    d.set(DATE_KEY.to_vec(), Object::Bool(true));
                    d.set(b"AA".to_vec(), Object::Dict(actions));
                }
                Some("Tx")
            }
            WidgetKind::Choice { options, list_box, multi, editable } => {
                flags |= (i64::from(!list_box) << 17) | (i64::from(!list_box && *editable) << 18) | (i64::from(*multi) << 21);
                let pairs = options
                    .iter()
                    .map(|(export, label)| if export == label { pdf_text(label) } else { Object::Array(vec![pdf_text(export), pdf_text(label)]) })
                    .collect();
                d.set(b"Opt".to_vec(), Object::Array(pairs));
                for (key, value) in [(b"V".as_slice(), &w.value), (b"DV", &w.default)] {
                    let Some(text) = value.as_deref() else { continue };
                    let selected = if *multi { text.lines().filter(|s| !s.is_empty()).collect::<Vec<_>>() } else { vec![text] };
                    if key == b"V" {
                        let mut wanted = selected.iter().copied().collect::<HashSet<_>>();
                        let indices = options
                            .iter()
                            .enumerate()
                            .filter_map(|(i, (val, _))| wanted.remove(val.as_str()).then_some(Object::Int(i as i64)))
                            .collect::<Vec<_>>();
                        if !indices.is_empty() {
                            d.set(b"I".to_vec(), Object::Array(indices));
                        }
                    }
                    let obj = match selected.as_slice() {
                        [one] => pdf_text(one),
                        _ => Object::Array(selected.into_iter().map(pdf_text).collect()),
                    };
                    d.set(key.to_vec(), obj);
                }
                Some("Ch")
            }
            WidgetKind::Signature => {
                if let Some(signature) = self.signed.get(&w.som) {
                    flags |= 1;
                    d.set(b"V".to_vec(), signature.value.clone());
                    if let Some(ap) = &signature.appearance {
                        d.set(b"AP".to_vec(), ap.clone());
                    }
                }
                if let Some((parts, name)) = self.som_steps(&w.som)
                    && let Some(parent) = self.node(&parts)
                {
                    d.set(b"Parent".to_vec(), Object::Ref(parent));
                    d.set(b"T".to_vec(), pdf_text(&name));
                    owner = Some(parts.join("."));
                    top = false;
                }
                Some("Sig")
            }
            WidgetKind::Image | WidgetKind::Button { .. } => {
                flags |= 1 << 16;
                if let WidgetKind::Button { caption } = &w.kind {
                    mk.set(b"CA".to_vec(), pdf_text(caption));
                    write_button_action(w.action.as_ref(), d);
                } else {
                    d.set(IMAGE_FIELD_KEY.to_vec(), Object::Bool(true));
                }
                Some("Btn")
            }
            WidgetKind::CheckBox { on, .. } | WidgetKind::Radio { on, .. } => {
                let state = state_name(on);
                let active = Object::name(if w.value.is_some() { state.as_str() } else { "Off" });
                d.set(b"AS".to_vec(), active.clone());
                let mut normal = Dict::new();
                for name in [state.as_bytes(), b"Off"] {
                    normal.set(name.to_vec(), empty_form(self.doc, w.rect.w, w.rect.h));
                }
                let mut appearance = Dict::new();
                appearance.set(b"N".to_vec(), Object::Dict(normal));
                d.set(b"AP".to_vec(), Object::Dict(appearance));
                if let WidgetKind::Radio { group, .. } = &w.kind {
                    let selection = if w.value.is_some() { RadioSelection::Selected(state) } else { RadioSelection::Unselected };
                    let parent = self.radio_group(w, group, selection)?;
                    top = false;
                    d.set(b"Parent".to_vec(), Object::Ref(parent));
                    d.set(b"PCOn".to_vec(), pdf_text(on));
                    d.remove(b"DA");
                    None
                } else {
                    d.set(b"V".to_vec(), active);
                    if w.default.as_deref().is_some_and(|v| crate::data::is_on(v, &state)) {
                        d.set(b"DV".to_vec(), Object::name(&state));
                    }
                    d.set(b"PCItems".to_vec(), Object::Array(w.items.iter().map(|s| pdf_text(s)).collect()));
                    Some("Btn")
                }
            }
        };
        if let Some(kind) = kind {
            d.set(b"FT".to_vec(), Object::name(kind));
            if matches!(kind, "Tx" | "Ch") {
                let alignment = match w.h_align {
                    crate::model::HAlign::Center => 1,
                    crate::model::HAlign::Right => 2,
                    _ => 0,
                };
                if alignment != 0 {
                    d.set(b"Q".to_vec(), Object::Int(alignment));
                }
            }
        }
        Ok((flags, top, owner))
    }

    /// Write laid-out widget `w` on `page` as an AcroForm widget annotation (and its field), with
    /// its border, background and kind, its flags saying whether it shows on screen and in print,
    /// and return the annotation's object.
    fn widget(&mut self, w: &Widget, page: &Page, page_ref: ObjRef) -> Result<Option<ObjRef>, XfaError> {
        let area = w.rect;
        let coords = [area.x, page.height - area.bottom(), area.right(), page.height - area.y];
        let flags = if w.views.screen {
            i64::from(w.views.print) * 4
        } else if w.views.print {
            36
        } else {
            2
        };
        let mut widget = Dict::new();
        for (key, value) in [
            (b"Type".as_slice(), Object::name("Annot")),
            (b"Subtype", Object::name("Widget")),
            (b"P", Object::Ref(page_ref)),
            (b"F", Object::Int(flags)),
            (b"Rect", Object::Array(coords.into_iter().map(Object::Real).collect())),
            (b"DA", Object::String(PdfString::literal(Self::da(&w.face)))),
            (SOM_KEY, Object::String(PdfString::text(&w.som))),
        ] {
            widget.set(key.to_vec(), value);
        }
        if let Some(text) = w.tooltip.as_deref() {
            widget.set(b"TU".to_vec(), Object::String(PdfString::text(text)));
        }
        let (width, style) = match w.border.shape {
            BorderShape::None => (0., "S"),
            BorderShape::Underline => (w.border.width.clamp(0.1, 12.), "U"),
            _ => (w.border.width.clamp(0.1, 12.), "S"),
        };
        let mut border = Dict::new();
        border.set(b"S".to_vec(), Object::name(style));
        border.set(b"W".to_vec(), Object::Real(width));
        widget.set(b"BS".to_vec(), Object::Dict(border));
        let mut appearance = Dict::new();
        for (key, color) in [(b"BG", w.border.fill), (b"BC", w.border.color.filter(|_| w.border.shape != BorderShape::None))] {
            if let Some(c) = color {
                appearance.set(key.to_vec(), rgb_array(c));
            }
        }
        if matches!(&w.kind, WidgetKind::Radio { round: true, .. } | WidgetKind::CheckBox { round: true, .. }) {
            widget.set(ROUND_KEY.to_vec(), Object::Bool(true));
        }
        let (flags, root, parent) = self.populate_widget_kind(w, &mut widget, &mut appearance)?;
        if !appearance.is_empty() {
            widget.set(b"MK".to_vec(), Object::Dict(appearance));
        }
        if flags != 0 {
            widget.set(b"Ff".to_vec(), Object::Int(flags));
        }
        if root {
            widget.set(b"T".to_vec(), Object::String(PdfString::text(&w.name)));
        }
        let id = self.doc.add(Object::Dict(widget));
        match (root, parent) {
            (true, _) => {
                self.fields.push(id);
                self.field_count += 1;
            }
            (false, Some(path)) => {
                if let Some((_, kids)) = self.nodes.get_mut(&path) {
                    kids.push(id);
                }
                self.taken.insert(w.som.clone());
                self.field_count += 1;
            }
            _ => {
                if let WidgetKind::Radio { group, .. } = &w.kind
                    && let Some(group) = self.radio_groups.get_mut(group)
                {
                    group.kids.push(id);
                }
            }
        }
        Ok(Some(id))
    }

    /// The steps of SOM path `som` above the last, and the last, when a field can be named by the
    /// path: two to [`MAX_FIELD_DEPTH`] steps, none empty, and no field of the file or of this
    /// pass already named by the path or by a part of it. `None` keeps the field's own name.
    fn som_steps(&self, som: &str) -> Option<(Vec<String>, String)> {
        let mut components = Vec::new();
        let mut start = 0;
        for part in som.split('.') {
            if part.is_empty() || components.len() == MAX_FIELD_DEPTH {
                return None;
            }
            let prefix = &som[..start + part.len()];
            if self.taken.contains(prefix) && (prefix.len() == som.len() || !self.nodes.contains_key(prefix)) {
                return None;
            }
            start += part.len() + 1;
            components.push(part.to_owned());
        }
        if components.len() < 2 {
            return None;
        }
        let last = components.pop()?;
        Some((components, last))
    }

    /// The generated field named by the SOM path of `steps`, made (with those above it) when this
    /// pass has none yet; the topmost goes into the AcroForm's fields. `None` for no steps.
    fn node(&mut self, steps: &[String]) -> Option<ObjRef> {
        let mut path = String::new();
        let mut parent = None;
        for part in steps {
            let old = path.len();
            if old != 0 {
                path.push('.');
            }
            path.push_str(part);
            if let Some(&(id, _)) = self.nodes.get(&path) {
                parent = Some(id);
                continue;
            }
            let mut dict = Dict::new();
            dict.set(b"T".to_vec(), Object::String(PdfString::text(part)));
            dict.set(b"Kids".to_vec(), Object::Array(Vec::new()));
            dict.set(NODE_KEY.to_vec(), Object::Bool(true));
            if let Some(id) = parent {
                dict.set(b"Parent".to_vec(), Object::Ref(id));
            }
            let id = self.doc.add(Object::Dict(dict));
            if let Some((_, kids)) = self.nodes.get_mut(&path[..old]) {
                kids.push(id);
            } else {
                self.fields.push(id);
            }
            self.nodes.insert(path.clone(), (id, Vec::new()));
            self.taken.insert(path.clone());
            parent = Some(id);
        }
        parent
    }

    /// An image XObject for a picture: JPEGs as they are (`DCTDecode`), PNGs, GIFs, BMPs and TIFFs
    /// decoded to samples (`FlateDecode`, with a soft mask for transparency). `None`, with a warning,
    /// for anything else.
    fn image_xobject(&mut self, data: &[u8], content_type: &str) -> Option<ObjRef> {
        let key = content_hash(data);
        let existing =
            self.images.get(&key).copied().filter(|&id| matches!(&*self.doc.get(id),Object::Stream(s) if s.dict.name(b"Subtype")==Some(b"Image")));
        existing.or_else(|| {
            let id = self.new_image_xobject(data, content_type, &key)?;
            self.images.insert(key, id);
            Some(id)
        })
    }

    /// Write a new image XObject for a picture, tagged with its `hash`: a JPEG as it is, a PNG
    /// or GIF decoded to samples with a soft mask for any transparency. `None`, with a warning,
    /// when the picture can't be read or is another kind.
    fn new_image_xobject(&mut self, data: &[u8], content_type: &str, hash: &[u8; 32]) -> Option<ObjRef> {
        fn image_dict(w: i64, h: i64, space: &str) -> Dict {
            let mut d = Dict::new();
            for (key, value) in [
                (b"Type".as_slice(), Object::name("XObject")),
                (b"Subtype", Object::name("Image")),
                (b"Width", Object::Int(w)),
                (b"Height", Object::Int(h)),
                (b"ColorSpace", Object::name(space)),
                (b"BitsPerComponent", Object::Int(8)),
            ] {
                d.set(key.to_vec(), value);
            }
            d
        }
        let label = if content_type.is_empty() { "picture" } else { content_type };
        let fingerprint = Object::String(PdfString::literal(hex32(hash)));
        let stream = match crate::image::kind(data) {
            None => {
                self.warnings.push(format!("a {label} image is not a JPEG, PNG, GIF, BMP or TIFF and is left out"));
                return None;
            }
            Some(crate::image::Kind::Jpeg) => {
                let Some((w, h, channels, inverted)) = jpeg_info(data) else {
                    self.warnings.push(format!("a {label} image is not a readable JPEG and is left out"));
                    return None;
                };
                let colors = match channels {
                    4 => "DeviceCMYK",
                    1 => "DeviceGray",
                    _ => "DeviceRGB",
                };
                let mut dict = image_dict(w.into(), h.into(), colors);
                if channels == 4 && inverted {
                    dict.set(b"Decode".to_vec(), Object::Array([1, 0].into_iter().cycle().take(8).map(Object::Int).collect()));
                }
                dict.set(IMAGE_SHA_KEY.to_vec(), fingerprint);
                dict.set(b"Filter".to_vec(), Object::name("DCTDecode"));
                Stream::from_raw(dict, data.to_vec())
            }
            Some(_) => {
                let picture = crate::image::decode(data).map_err(|why| self.warnings.push(why)).ok()?;
                let (w, h) = (picture.width.into(), picture.height.into());
                let mut dict = image_dict(w, h, picture.color_space);
                if let Some(mask) = picture.alpha {
                    let image = Stream::flate(image_dict(w, h, "DeviceGray"), &mask);
                    dict.set(b"SMask".to_vec(), Object::Ref(self.doc.add(Object::Stream(image))));
                }
                dict.set(IMAGE_SHA_KEY.to_vec(), fingerprint);
                Stream::flate(dict, &picture.samples)
            }
        };
        Some(self.doc.add(Object::Stream(stream)))
    }

    /// Optional content group `g` of [`GROUPS`] (0 screen only, 1 print only), marked as drawn in:
    /// an earlier layout's, or a new one whose `/Usage` says where it shows.
    fn group(&mut self, g: usize) -> ObjRef {
        match self.groups[g] {
            GroupState::Available(id) => {
                self.groups[g] = GroupState::Drawn(id);
                return id;
            }
            GroupState::Drawn(id) => return id,
            GroupState::Missing => {}
        }
        let (key, _, name, view, print) = GROUPS[g];
        let mut usage = Dict::new();
        for (event, state, label) in [(b"View".as_slice(), b"ViewState".as_slice(), view), (b"Print", b"PrintState", print)] {
            let mut dict = Dict::new();
            dict.set(state.to_vec(), Object::name(label));
            usage.set(event.to_vec(), Object::Dict(dict));
        }
        let mut dict = Dict::new();
        for (field, value) in [
            (b"Type".as_slice(), Object::name("OCG")),
            (b"Name", Object::String(PdfString::text(name))),
            (b"Usage", Object::Dict(usage)),
            (RELEVANT_KEY, Object::name(key)),
        ] {
            dict.set(field.to_vec(), value);
        }
        let id = self.doc.add(Object::Dict(dict));
        self.groups[g] = GroupState::Drawn(id);
        id
    }

    /// Write one laid-out page under `pages_ref`: its fills, lines, text and pictures in a
    /// content stream, the fonts and images it uses as resources, and its widgets and the links
    /// in its text as annotations. Returns the page object.
    fn page(&mut self, page: &Page, pages_ref: ObjRef) -> Result<ObjRef, XfaError> {
        use std::io::Write;
        let id = self.doc.add(Object::Dict(Dict::new()));
        let mut bytes = Vec::<u8>::new();
        let mut fonts = Dict::new();
        let mut images = Dict::new();
        let mut properties = Dict::new();
        let mut annotations = Vec::new();
        let mut open = ContentView::Always;
        let mut orientation = Orientation::Upright;
        let mut link = LinkRun::Separate;
        let h = page.height;
        let mut program = steps(&page.items).enumerate().peekable();
        let mut warned = self.warnings.iter().any(|s| s.starts_with("some of the form's text has characters the standard fonts can't draw"));
        while let Some((index, step)) = program.next() {
            let raw = match step {
                Step::Turn(t) => {
                    open.close(&mut bytes);
                    link = LinkRun::Separate;
                    let transform = turn_matrix(t, h);
                    let _ = writeln!(bytes, "q {} cm", transform.map(n).join(" "));
                    orientation = Orientation::Turned(transform);
                    continue;
                }
                Step::EndTurn => {
                    open.close(&mut bytes);
                    link = LinkRun::Separate;
                    orientation = Orientation::Upright;
                    bytes.extend_from_slice(b"Q\n");
                    continue;
                }
                Step::Item(item) => item,
            };
            let (view, item) = match raw {
                Item::Only { views, item } if views.screen => (ContentView::Screen, item.as_ref()),
                Item::Only { item, .. } => (ContentView::Print, item.as_ref()),
                item => (ContentView::Always, item),
            };
            if let Item::Widget(widget) = item {
                annotations.extend(self.widget(widget, page, id)?.map(Object::Ref));
                link = LinkRun::Separate;
                continue;
            }
            if view != open {
                open.close(&mut bytes);
                if let Some(g) = view.group() {
                    let resource = GROUPS[g].1;
                    properties.set(resource.as_bytes().to_vec(), Object::Ref(self.group(g)));
                    let _ = writeln!(bytes, "/OC /{resource} BDC");
                }
                open = view;
                link = LinkRun::Separate;
            }
            match item {
                Item::Fill { rect, color } => {
                    link = LinkRun::Separate;
                    let _ = writeln!(bytes, "{} rg {} {} {} {} re f", rgb(*color), n(rect.x), n(h - rect.bottom()), n(rect.w), n(rect.h));
                }
                Item::Rounded(r) => {
                    link = LinkRun::Separate;
                    bytes.extend_from_slice(rounded(r, h).as_bytes());
                }
                Item::Line { from, to, width, color, dashed } => {
                    let underline = matches!(program.peek().and_then(|(_,s)|s.item()).map(bare),Some(Item::Text(s))
                        if (from.1-to.1).abs()<0.01 && (from.0-s.x).abs()<0.01 && (from.1-s.baseline-s.face.size*crate::layout::UNDERLINE_DROP).abs()<0.01);
                    if !underline {
                        link = LinkRun::Separate;
                    }
                    let dash = if *dashed { "[2 2] 0 d " } else { "" };
                    let _ = writeln!(
                        bytes,
                        "q {} RG {} w {dash}{} {} m {} {} l S Q",
                        rgb(*color),
                        n(*width),
                        n(from.0),
                        n(h - from.1),
                        n(to.0),
                        n(h - to.1)
                    );
                }
                Item::Image { rect, data, content_type } => {
                    link = LinkRun::Separate;
                    let Some(image) = self.image_xobject(data, content_type) else { continue };
                    let key = format!("Im{index}");
                    let _ = writeln!(bytes, "q {} 0 0 {} {} {} cm /{key} Do Q", n(rect.w), n(rect.h), n(rect.x), n(h - rect.bottom()));
                    images.set(key.into_bytes(), Object::Ref(image));
                }
                Item::Text(span) => {
                    if !warned && let Some(ch) = fonts::first_undrawable(&span.text) {
                        self.warnings.push(format!("some of the form's text has characters the standard fonts can't draw (the first is \"{}\" (U+{:04X})); they are shown as ? until Skaf can embed fonts for them",ch.escape_debug(),u32::from(ch)));
                        warned = true;
                    }
                    let font = span.face.resource_name();
                    if !fonts.contains(font.as_bytes()) {
                        fonts.set(font.as_bytes().to_vec(), standard_font(span.face.family.base_font(span.face.bold, span.face.italic)));
                    }
                    let scaled = (span.face.h_scale - 1.0).abs() > 1e-6;
                    if scaled {
                        bytes.extend_from_slice(b"q ");
                    }
                    let _ = write!(bytes, "BT /{font} {} Tf {} rg", n(span.face.size), rgb(span.face.color));
                    if scaled {
                        let _ = write!(bytes, " {} Tz", n(span.face.h_scale * 100.0));
                    }
                    let _ = write!(bytes, " 1 0 0 1 {} {} Tm ", n(span.x), n(h - span.baseline));
                    bytes.extend(literal(&win_ansi(&span.text)));
                    bytes.extend_from_slice(if scaled { b" Tj ET Q\n" } else { b" Tj ET\n" });
                    if let Some(r) = self.text_link(span, h, id, &mut link, orientation)? {
                        if let Some(g) = view.group() {
                            self.doc.update_dict(r, |d| d.set(b"F".to_vec(), Object::Int(if g == 0 { 0 } else { 36 })))?;
                        }
                        annotations.push(Object::Ref(r));
                    }
                }
                _ => {
                    link = LinkRun::Separate;
                }
            }
        }
        open.close(&mut bytes);
        let contents = self.doc.add(Object::Stream(Stream::flate(Dict::new(), &bytes)));
        let mut resources = Dict::new();
        resources.set(b"Font".to_vec(), Object::Dict(fonts));
        for (key, table) in [(b"Properties".as_slice(), properties), (b"XObject", images)] {
            if !table.is_empty() {
                resources.set(key.to_vec(), Object::Dict(table));
            }
        }
        let mut dictionary = Dict::new();
        dictionary.set(b"Type".to_vec(), Object::name("Page"));
        dictionary.set(b"Parent".to_vec(), Object::Ref(pages_ref));
        dictionary.set(b"Contents".to_vec(), Object::Ref(contents));
        dictionary.set(b"MediaBox".to_vec(), Object::Array([0.0, 0.0, page.width, h].map(Object::Real).into()));
        dictionary.set(b"Resources".to_vec(), Object::Dict(resources));
        if let Some(area) = &page.area {
            dictionary.set(AREA_KEY.to_vec(), Object::String(PdfString::text(area)));
        }
        if !annotations.is_empty() {
            dictionary.set(b"Annots".to_vec(), Object::Array(annotations));
        }
        self.doc.set(id, Object::Dict(dictionary));
        Ok(id)
    }

    /// A link annotation over span `s` (on a page `page_height` tall), when its text links
    /// somewhere: over the text it draws, without the spaces around it, and opening its address.
    /// A span that goes on the link `last` ended in, on the same line, widens that annotation
    /// instead (a link whose text changes style partway is one link). An address Skaf
    /// wouldn't open from a document leaves the text as plain text, with one warning for the form.
    fn text_link(
        &mut self,
        span: &Span,
        height: f64,
        page: ObjRef,
        last: &mut LinkRun,
        orientation: Orientation,
    ) -> Result<Option<ObjRef>, XfaError> {
        let previous = std::mem::replace(last, LinkRun::Separate);
        let Some((uri, mut bounds)) = self.link_piece(span, height) else { return Ok(None) };
        let coords = |bounds: [f64; 4]| Object::Array(bounds.into_iter().map(Object::Real).collect());
        if let Orientation::Turned(transform) = orientation {
            bounds = turned_rect(bounds, transform);
        } else if let LinkRun::Continuing(mut piece) = previous
            && piece.uri == uri
            && (piece.baseline - span.baseline).abs() < 0.01
            && (-0.01..=span.face.size).contains(&(bounds[0] - piece.rect[2]))
        {
            for (i, edge) in piece.rect.iter_mut().enumerate() {
                *edge = if i < 2 { edge.min(bounds[i]) } else { edge.max(bounds[i]) };
            }
            self.doc.update_dict(piece.annot, |d| d.set(b"Rect".to_vec(), coords(piece.rect)))?;
            *last = LinkRun::Continuing(piece);
            return Ok(None);
        }
        let mut action = Dict::new();
        action.set(b"S".to_vec(), Object::name("URI"));
        action.set(b"URI".to_vec(), Object::String(PdfString::literal(uri.as_bytes().to_vec())));
        let mut dict = Dict::new();
        for (key, val) in [
            (b"Type".as_slice(), Object::name("Annot")),
            (b"Subtype", Object::name("Link")),
            (b"Rect", coords(bounds)),
            (b"F", Object::Int(4)),
            (b"P", Object::Ref(page)),
            (b"Border", Object::Array(vec![Object::Int(0); 3])),
            (b"A", Object::Dict(action)),
        ] {
            dict.set(key.to_vec(), val);
        }
        let id = self.doc.add(Object::Dict(dict));
        *last = LinkRun::Continuing(LinkPiece { annot: id, uri, baseline: span.baseline, rect: bounds });
        Ok(Some(id))
    }

    /// Where span `s` links to and the rectangle (PDF user space, on a page `page_height` tall)
    /// over the text it draws, without the spaces around it. `None` for text that links nowhere,
    /// draws nothing, or links to an address Skaf wouldn't open from a document, which is
    /// warned about once for the form.
    fn link_piece(&mut self, s: &Span, page_height: f64) -> Option<(String, [f64; 4])> {
        let href = s.link.as_deref()?;
        let visible = s.text.trim();
        if visible.is_empty() {
            return None;
        }
        let target = link_target(href).or_else(|| {
            if self.warnings.iter().all(|w| !w.starts_with(LINK_LEFT_OUT)) {
                self.warnings.push(format!("{LINK_LEFT_OUT}: Skaf makes links only of web (http, https) and email (mailto) addresses"));
            }
            None
        })?;
        let before = &s.text[..s.text.len() - s.text.trim_start().len()];
        let width = s.face.width(visible);
        let bounds = pdf_rect(Rect::new(s.x + s.face.width(before), s.baseline - 0.8 * s.face.size, width, s.face.size), page_height);
        if width <= 0. || bounds.iter().any(|v| !v.is_finite()) {
            return None;
        }
        Some((target.to_owned(), bounds))
    }
}

fn write_button_action(action: Option<&Action>, d: &mut Dict) {
    let mut dict = Dict::new();
    let kind = match action {
        None => return,
        Some(Action::Script(_)) => {
            d.set(CLICK_KEY.to_vec(), Object::Bool(true));
            return;
        }
        Some(Action::Reset) => "ResetForm",
        Some(Action::Print | Action::SaveAs) => {
            dict.set(b"N".to_vec(), Object::name(if matches!(action, Some(Action::Print)) { "Print" } else { "SaveAs" }));
            "Named"
        }
        Some(Action::Url(uri)) => {
            dict.set(b"URI".to_vec(), Object::String(PdfString::literal(uri.as_bytes().to_vec())));
            "URI"
        }
    };
    dict.set(b"S".to_vec(), Object::name(kind));
    d.set(b"A".to_vec(), Object::Dict(dict));
}

/// `item`, or what it holds when it is shown only on screen or only in print ([`Item::Only`]).
fn bare(item: &Item) -> &Item {
    match item {
        Item::Only { item, .. } => item,
        other => other,
    }
}

/// What a page's content is written from: its items, with a turned draw opened out.
enum Step<'a> {
    Item(&'a Item),
    Turn(&'a Turned),
    EndTurn,
}

impl<'a> Step<'a> {
    /// The item, when the step is one.
    fn item(&self) -> Option<&'a Item> {
        match self {
            Step::Item(item) => Some(item),
            _ => None,
        }
    }
}

fn steps(items: &[Item]) -> impl Iterator<Item = Step<'_>> {
    items.iter().flat_map(|item| {
        let (first, children, last) = match item {
            Item::Turned(turn) => (Step::Turn(turn), turn.items.as_slice(), Some(Step::EndTurn)),
            _ => (Step::Item(item), &[][..], None),
        };
        std::iter::once(first).chain(children.iter().map(Step::Item)).chain(last)
    })
}

/// The matrix that turns `t` about its point, on a page `page_height` tall.
fn turn_matrix(t: &Turned, page_height: f64) -> [f64; 6] {
    let x = t.about.0;
    let y = page_height - t.about.1;
    match t.quarters {
        1 => [0., 1., -1., 0., x + y, y - x],
        2 => [-1., 0., 0., -1., 2. * x, 2. * y],
        _ => [0., -1., 1., 0., x - y, x + y],
    }
}

/// Rectangle `r`, `[left, bottom, right, top]`, under quarter-turn matrix `m`.
fn turned_rect(r: [f64; 4], m: [f64; 6]) -> [f64; 4] {
    let [a, b, c, d, e, f] = m;
    let x = [a * r[0] + c * r[1] + e, a * r[2] + c * r[3] + e];
    let y = [b * r[0] + d * r[1] + f, b * r[2] + d * r[3] + f];
    [x[0].min(x[1]), y[0].min(y[1]), x[0].max(x[1]), y[0].max(y[1])]
}

/// The link annotation a page's text last ended in: the next piece of the same link on the same
/// line widens it.
struct LinkPiece {
    annot: ObjRef,
    uri: String,
    baseline: f64,
    rect: [f64; 4],
}

enum LinkRun {
    Separate,
    Continuing(LinkPiece),
}

/// How the layout warning about a link left out starts.
const LINK_LEFT_OUT: &str = "a link in the form's text was left as plain text";

/// The longest link address kept, in characters: as long as Skaf opens from a document.
const MAX_LINK: usize = 2048;

/// `href` as the address of a link Skaf makes from a form's text: a web (http, https) or
/// email (mailto) address, trimmed, of at most [`MAX_LINK`] characters and without control
/// characters. `None` for anything else (scripts, files, data, relative paths). Opening it still
/// goes through the app's own checks and prompt.
fn link_target(href: &str) -> Option<&str> {
    let link = href.trim();
    let (scheme, body) = link.split_once(':')?;
    if scheme.eq_ignore_ascii_case("mailto") {
        if body.is_empty() {
            return None;
        }
    } else if !["http", "https"].iter().any(|s| scheme.eq_ignore_ascii_case(s)) || !has_host(body.strip_prefix("//")?) {
        return None;
    }
    for (offset, ch) in link.chars().enumerate() {
        if offset == MAX_LINK || ch.is_control() {
            return None;
        }
    }
    Some(link)
}

/// Whether `after` (a web address past its `//`) names a host: what comes before the path (which a
/// backslash starts too, as web addresses read it), query or fragment, past any user name and
/// before any port, isn't empty.
fn has_host(after: &str) -> bool {
    let authority = after.split(['/', '\\', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    !host.is_empty() && !host.starts_with(':')
}

/// Replace the document's pages with the laid-out form and add its fields to the AcroForm. The
/// XFA packets and everything else in the catalog stay.
/// The image XObjects earlier passes wrote for pictures, by the SHA-256 each records: those on
/// the pages under `pages` (the flat page list [`write_form`] writes).
fn earlier_images(doc: &Document, pages: ObjRef) -> HashMap<[u8; 32], ObjRef> {
    let root = doc.get(pages);
    let list = root.as_dict().and_then(|d| d.get(b"Kids")).map(|v| doc.resolve(v));
    let pages = list.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref).take(MAX_PAGES_SEARCHED);
    let mut found = HashMap::new();
    let mut seen = HashSet::new();
    let mut scans = 0usize;
    for id in pages {
        let page = doc.get(id);
        let objects =
            page.as_dict().and_then(|p| p.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict()?.get(b"XObject").map(|v| doc.resolve(v)));
        let Some(dict) = objects.as_deref().and_then(Object::as_dict) else { continue };
        for (_, entry) in dict.iter() {
            if scans >= MAX_KIDS_READ || found.len() >= MAX_REMEMBERED_IMAGES {
                return found;
            }
            scans += 1;
            let Some(image) = entry.as_ref().filter(|id| seen.insert(*id)) else { continue };
            let object = doc.get(image);
            if let Object::Stream(stream) = object.as_ref()
                && stream.dict.name(b"Subtype") == Some(b"Image")
                && let Some(digest) = stream.dict.get(IMAGE_SHA_KEY).and_then(Object::as_string).and_then(|value| parse_hex32(&value.bytes))
            {
                found.insert(digest, image);
            }
        }
    }
    found
}

/// The pages under `pages`, in reading order: a `/Pages` node's kids, nested ones descended,
/// up to the bound the other page searches here use. A tree that lists a node twice (a cycle)
/// or holds more than [`MAX_PAGES_SEARCHED`] pages is an error: the list would be short, and a
/// destination naming a page it omits would keep a stale reference.
fn page_list(doc: &Document, pages: ObjRef) -> Result<Vec<ObjRef>, XfaError> {
    let mut order = Vec::new();
    let mut queued = HashSet::from([pages]);
    let mut stack = vec![pages];
    while let Some(id) = stack.pop() {
        let object = doc.get(id);
        let Some(dict) = object.as_dict() else { continue };
        if let Some(children) = dict.get(b"Kids") {
            let resolved = doc.resolve(children);
            if let Some(items) = resolved.as_array() {
                for child in items.iter().rev().filter_map(Object::as_ref) {
                    if !queued.insert(child) {
                        return Err(XfaError::Malformed("the document's page tree lists a node twice".into()));
                    }
                    if queued.len() > MAX_KIDS_READ {
                        return Err(XfaError::TooLarge("the document's page tree holds too many nodes".into()));
                    }
                    stack.push(child);
                }
            }
        } else if dict.name(b"Type") != Some(b"Pages") {
            if order.len() == MAX_PAGES_SEARCHED {
                return Err(XfaError::TooLarge(format!(
                    "the document's page tree holds more than {MAX_PAGES_SEARCHED} pages; its bookmarks and named destinations would not be remapped"
                )));
            }
            order.push(id);
        }
    }
    Ok(order)
}

fn form_dictionary(doc: &Document, parent: &Dict, key: &[u8]) -> Dict {
    parent.get(key).and_then(|value| doc.resolve(value).as_dict().cloned()).unwrap_or_default()
}

fn install_form_fonts(doc: &mut Document, form: &mut Dict) {
    let mut resources = form_dictionary(doc, form, b"DR");
    let mut fonts = form_dictionary(doc, &resources, b"Font");
    for (label, base) in all_faces() {
        if !fonts.contains(label.as_bytes()) {
            let font = doc.add(standard_font(base));
            fonts.set(label.as_bytes().to_vec(), Object::Ref(font));
        }
    }
    if !fonts.contains(b"ZaDb") {
        let mut dingbats = Dict::new();
        for (key, name) in [(b"Type".as_slice(), "Font"), (b"Subtype", "Type1"), (b"BaseFont", "ZapfDingbats")] {
            dingbats.set(key.to_vec(), Object::name(name));
        }
        fonts.set(b"ZaDb".to_vec(), Object::Ref(doc.add(Object::Dict(dingbats))));
    }
    let inline = fonts.iter().filter(|(_, v)| v.as_dict().is_some()).map(|(key, _)| key.clone()).collect::<Vec<_>>();
    for key in inline {
        if let Some(font) = fonts.get(&key) {
            let id = doc.add(font.clone());
            fonts.set(key, Object::Ref(id));
        }
    }
    resources.set(b"Font".to_vec(), Object::Dict(fonts));
    form.set(b"DR".to_vec(), Object::Dict(resources));
    if !form.contains(b"DA") {
        form.set(b"DA".to_vec(), Object::String(PdfString::literal(b"/Helv 0 Tf 0 g".to_vec())));
    }
}

pub fn write_form(doc: &mut Document, form: &Form) -> Result<Written, XfaError> {
    let root = doc.root().ok_or_else(|| XfaError::Malformed("the document has no catalog".into()))?;
    let catalog_object = doc.get(root);
    let mut catalog = catalog_object.as_dict().cloned().ok_or_else(|| XfaError::Malformed("the catalog is not a dictionary".into()))?;
    let mut dirty = false;
    let pages = catalog.get(b"Pages").and_then(Object::as_ref).filter(|&r| doc.get(r).as_dict().is_some()).unwrap_or_else(|| {
        let mut dictionary = Dict::new();
        dictionary.set(b"Type".to_vec(), Object::name("Pages"));
        let id = doc.add(Object::Dict(dictionary));
        catalog.set(b"Pages".to_vec(), Object::Ref(id));
        dirty = true;
        id
    });
    let preserved = widgets::capture(doc, &catalog, pages);
    let old_pages = page_list(doc, pages);
    let (signed, mut taken) = existing_fields(doc, &catalog);
    for item in form.pages.iter().flat_map(|p| &p.items) {
        if let Item::Widget(w) = item {
            taken.insert(
                match &w.kind {
                    WidgetKind::Radio { group, .. } => group,
                    _ => &w.name,
                }
                .clone(),
            );
        }
    }
    let mut emitter = Emitter {
        images: earlier_images(doc, pages),
        groups: earlier_groups(doc, &catalog).map(GroupState::earlier),
        doc,
        fields: vec![],
        radio_groups: HashMap::new(),
        field_count: 0,
        warnings: Vec::new(),
        signed,
        taken,
        nodes: HashMap::new(),
    };
    let page_ids = form.pages.iter().map(|page| emitter.page(page, pages)).collect::<Result<Vec<_>, _>>()?;
    let Emitter { doc, fields, field_count, mut warnings, groups, radio_groups, nodes, .. } = emitter;
    for PendingRadioGroup { id, kids, selection } in radio_groups.into_values() {
        doc.update_dict(id, |d| {
            d.set(b"Kids".to_vec(), Object::Array(kids.into_iter().map(Object::Ref).collect()));
            if let RadioSelection::Selected(selected) = selection {
                d.set(b"V".to_vec(), Object::name(&selected));
            }
        })?;
    }
    for (id, children) in nodes.into_values() {
        doc.update_dict(id, |d| d.set(b"Kids".to_vec(), Object::Array(children.into_iter().map(Object::Ref).collect())))?;
    }
    let kids = page_ids.iter().copied().map(Object::Ref).collect::<Vec<_>>();
    preserved.restore(doc, &kids, &mut warnings)?;
    let active = groups.map(GroupState::drawn);
    if active.iter().any(Option::is_some) {
        dirty |= register_groups(doc, &mut catalog, active)?;
    }
    doc.update_dict(pages, |d| {
        d.remove(b"Parent");
        d.set(b"Type".to_vec(), Object::name("Pages"));
        d.set(b"Count".to_vec(), Object::Int(page_ids.len() as i64));
        d.set(b"Kids".to_vec(), Object::Array(kids));
    })?;
    match old_pages.and_then(|old| remap_destinations(doc, &mut catalog, &old, &page_ids)) {
        Ok(change) => dirty |= change,
        Err(why) => warnings.push(format!("bookmarks and named destinations were not all pointed at the new pages: {why}")),
    }
    let mut acro = form_dictionary(doc, &catalog, b"AcroForm");
    let mut roots = acro.get(b"Fields").and_then(|v| doc.resolve(v).as_array().cloned()).unwrap_or_default();
    roots.extend(fields.into_iter().map(Object::Ref));
    acro.set(b"Fields".to_vec(), Object::Array(roots));
    install_form_fonts(doc, &mut acro);
    let mut mark = Dict::new();
    mark.set(b"Pages".to_vec(), Object::Int(page_ids.len() as i64));
    mark.set(b"Fields".to_vec(), Object::Int(field_count as i64));
    mark.set(b"Warnings".to_vec(), Object::Array(warnings.iter().map(|w| Object::String(PdfString::text(w))).collect()));
    acro.set(LAYOUT_KEY.to_vec(), Object::Dict(mark));
    if let Some(id) = catalog.get(b"AcroForm").and_then(Object::as_ref) {
        doc.set(id, Object::Dict(acro));
    } else {
        catalog.set(b"AcroForm".to_vec(), Object::Dict(acro));
        dirty = true;
    }
    let usage_rights = drop_usage_rights(doc, &mut catalog);
    if dirty || usage_rights {
        doc.set(root, Object::Dict(catalog));
    }
    Ok(Written { pages: page_ids.len(), fields: field_count, warnings, usage_rights })
}

/// Point bookmarks and named destinations at the pages a layout wrote: `old` (what the
/// document had) maps to `new` by page position, and a destination that named a page the
/// layout dropped is pointed at the last page written (the form shrank). A destination that
/// named a page the layout left alone, or a target that is not a page, is left alone.
/// A bookmark list or name tree past [`MAX_PAGES_SEARCHED`], or a destination or name tree
/// that refers to itself, is an error. The bookmark walk is checked before anything is written,
/// but a name or destination walk can fail after earlier ones were written, so the document may
/// be partly remapped: `write_form` reports that as a warning and keeps the layout.
/// Returns whether `catalog` itself changed (a direct `/Dests` or `/Names`).
fn remap_destinations(doc: &mut Document, catalog: &mut Dict, old: &[ObjRef], new: &[ObjRef]) -> Result<bool, XfaError> {
    let Some(&last) = new.last().filter(|_| !old.is_empty()) else { return Ok(false) };
    let pages = old.iter().copied().zip(new.iter().copied().chain(std::iter::repeat(last))).collect();
    let mut changed = false;
    for key in [b"Dests".as_slice(), b"Outlines", b"Names"] {
        let Some(object) = catalog.get(key) else { continue };
        let resolved = doc.resolve(object);
        let Some(entries) = resolved.as_dict() else { continue };
        if key == b"Outlines" {
            if let Some(first) = entries.get(b"First").and_then(Object::as_ref) {
                remap_bookmarks(doc, first, &pages)?;
            }
            continue;
        }
        let mut updated = None;
        for (name, value) in entries.iter() {
            let mut visited = HashSet::new();
            let replacement = if key == b"Dests" {
                remap_dest(doc, value, &pages, &mut visited)?
            } else if matches!(name.as_slice(), b"Dests" | b"Pages") {
                remap_name_tree(doc, value, &pages, &mut visited, name == b"Pages")?
            } else {
                None
            };
            if let Some(replacement) = replacement {
                updated.get_or_insert_with(|| entries.clone()).set(name.clone(), replacement);
            }
        }
        if let Some(dict) = updated {
            let target = object.as_ref();
            if let Some(r) = target {
                doc.set(r, Object::Dict(dict));
            } else {
                catalog.set(key.to_vec(), Object::Dict(dict));
                changed = true;
            }
        }
    }
    Ok(changed)
}

fn remap_bookmarks(doc: &mut Document, first: ObjRef, pages: &HashMap<ObjRef, ObjRef>) -> Result<(), XfaError> {
    // Finish checking the size before mutating the outline. Count references as they
    // enter the queue so duplicate /Kids cannot multiply its memory footprint.
    let mut nodes = vec![first];
    let mut seen = HashSet::from([first]);
    let mut cursor = 0;
    while cursor < nodes.len() {
        let item = doc.get(nodes[cursor]);
        cursor += 1;
        let Some(dict) = item.as_dict() else { continue };
        let children = dict.get(b"Kids").map(|value| doc.resolve(value));
        let linked = [b"Next".as_slice(), b"First"].into_iter().filter_map(|key| dict.get(key).and_then(Object::as_ref));
        for target in linked.chain(children.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref)) {
            if seen.insert(target) {
                if nodes.len() >= MAX_PAGES_SEARCHED {
                    return Err(XfaError::TooLarge(format!(
                        "the document's bookmarks hold more than {MAX_PAGES_SEARCHED} items; they would not all be remapped"
                    )));
                }
                nodes.push(target);
            }
        }
    }
    for r in nodes {
        let object = doc.get(r);
        let Some(dict) = object.as_dict() else { continue };
        let mut changed = None;
        for key in [b"Dest".as_slice(), b"A"] {
            let Some(value) = dict.get(key) else { continue };
            let mut path = HashSet::new();
            let update = if key == b"A" { remap_action(doc, value, pages, &mut path)? } else { remap_dest(doc, value, pages, &mut path)? };
            if let Some(new) = update {
                changed.get_or_insert_with(|| dict.clone()).set(key.to_vec(), new);
            }
        }
        if let Some(new) = changed {
            doc.set(r, Object::Dict(new));
        }
    }
    Ok(())
}

/// Remap the page a destination value names through `map`: an array whose first element
/// names a page, a dictionary with `/D`, or an indirect reference to either. An indirect one
/// is updated where it is, so nothing comes back for the caller to put back. A string is a
/// name in the document's `/Dests` (remapped there first), so it is left alone. `seen`
/// holds the references this value's `/D` chain has followed: a repeat is a cycle, an error.
fn remap_dest(doc: &mut Document, v: &Object, map: &HashMap<ObjRef, ObjRef>, seen: &mut HashSet<ObjRef>) -> Result<Option<Object>, XfaError> {
    fn update(
        doc: &mut Document,
        v: &Object,
        map: &HashMap<ObjRef, ObjRef>,
        seen: &mut HashSet<ObjRef>,
        depth: usize,
    ) -> Result<Option<Object>, XfaError> {
        if depth > 256 {
            return Err(XfaError::TooLarge("a destination's /D chain nests too deeply".into()));
        }
        if v.as_ref().is_some_and(|r| !seen.insert(r)) {
            return Err(XfaError::Malformed("a destination's /D chain is cyclic".into()));
        }
        let resolved = doc.resolve(v);
        let replacement = match resolved.as_ref() {
            Object::Array(values) => {
                let Some(first) = values.first().and_then(|page| remap_page_ref(page, map)) else { return Ok(None) };
                let mut list = values.clone();
                list[0] = first;
                Object::Array(list)
            }
            Object::Dict(d) => {
                let Some(nested) = d.get(b"D") else { return Ok(None) };
                let Some(value) = update(doc, nested, map, seen, depth + 1)? else { return Ok(None) };
                let mut dict = d.clone();
                dict.set(b"D".to_vec(), value);
                Object::Dict(dict)
            }
            _ => return Ok(None),
        };
        Ok(store_remapped(doc, v, replacement))
    }
    update(doc, v, map, seen, 0)
}

/// Remap the page a `/Pages` name tree value names through `map`: it is a page reference,
/// remapped where it is.
fn remap_page_ref(v: &Object, map: &HashMap<ObjRef, ObjRef>) -> Option<Object> {
    v.as_ref().and_then(|r| map.get(&r)).map(|t| Object::Ref(*t))
}

/// Remap the `/D` of a `GoTo` action through `map`; an indirect action is updated where it
/// is, so nothing comes back for the caller to put back.
fn remap_action(doc: &mut Document, a: &Object, map: &HashMap<ObjRef, ObjRef>, seen: &mut HashSet<ObjRef>) -> Result<Option<Object>, XfaError> {
    let resolved = doc.resolve(a);
    let Some(d) = resolved.as_dict() else {
        return Ok(None);
    };
    if d.name(b"S") != Some(b"GoTo") {
        return Ok(None);
    }
    let Some(dest) = d.get(b"D") else {
        return Ok(None);
    };
    let Some(new) = remap_dest(doc, dest, map, seen)? else {
        return Ok(None);
    };
    let mut updated = d.clone();
    updated.set(b"D".to_vec(), new);
    Ok(store_remapped(doc, a, Object::Dict(updated)))
}

/// Remap the values in a name tree node through `map` (destinations, or page references
/// where `pages`); an indirect node is updated where it is, so nothing comes back for the
/// caller to put back. A direct one comes back for the caller (the `/Names` dictionary) to
/// put back. `seen` holds the nodes this walk has reached: a repeat is a `/Kids` cycle, an
/// error.
fn remap_name_tree(
    doc: &mut Document,
    node: &Object,
    map: &HashMap<ObjRef, ObjRef>,
    seen: &mut HashSet<ObjRef>,
    pages: bool,
) -> Result<Option<Object>, XfaError> {
    fn visit(
        doc: &mut Document,
        node: &Object,
        map: &HashMap<ObjRef, ObjRef>,
        seen: &mut HashSet<ObjRef>,
        pages: bool,
        depth: usize,
    ) -> Result<Option<Object>, XfaError> {
        if depth > 256 {
            return Err(XfaError::TooLarge("a destination name tree nests too deeply".into()));
        }
        if node.as_ref().is_some_and(|r| !seen.insert(r)) {
            return Err(XfaError::Malformed("a name tree's /Kids chain is cyclic".into()));
        }
        let object = doc.resolve(node);
        let Some(dict) = object.as_dict() else { return Ok(None) };
        let mut revised = None;
        for (key, start, stride) in [(b"Names".as_slice(), 1, 2), (b"Kids", 0, 1)] {
            let Some(entry) = dict.get(key) else { continue };
            let array = doc.resolve(entry);
            let Some(values) = array.as_array() else { continue };
            let mut updates = None;
            for i in (start..values.len()).step_by(stride) {
                let value = &values[i];
                let next = if key == b"Kids" {
                    visit(doc, value, map, seen, pages, depth + 1)?
                } else if pages {
                    remap_page_ref(value, map)
                } else {
                    remap_dest(doc, value, map, &mut HashSet::new())?
                };
                if let Some(next) = next {
                    updates.get_or_insert_with(|| values.clone())[i] = next;
                }
            }
            if let Some(updates) = updates {
                let d = revised.get_or_insert_with(|| dict.clone());
                if let Some(id) = entry.as_ref() {
                    doc.set(id, Object::Array(updates));
                } else {
                    d.set(key.to_vec(), Object::Array(updates));
                }
            }
        }
        Ok(revised.and_then(|d| store_remapped(doc, node, Object::Dict(d))))
    }
    visit(doc, node, map, seen, pages, 0)
}

fn store_remapped(doc: &mut Document, original: &Object, replacement: Object) -> Option<Object> {
    if let Some(id) = original.as_ref() {
        doc.set(id, replacement);
        None
    } else {
        Some(replacement)
    }
}

/// Add the screen-only and print-only `groups` this layout drew in (`used`) to the document's
/// optional content properties, keeping its own layers as they are: each goes in `/OCGs`; in the
/// default configuration the print-only one starts off (the screen-only one starts on when the
/// base state is off); and both join `/AS` usage applications for the View and Print events (an
/// existing one for that event and category, or a new one), so a viewer shows each where it
/// belongs. Nothing already there is added again. Returns whether `catalog` itself changed (a
/// direct `/OCProperties`); an indirect one is updated where it is.
fn register_groups(doc: &mut Document, catalog: &mut Dict, active: [Option<ObjRef>; 2]) -> Result<bool, XfaError> {
    fn dic(doc: &Document, parent: &Dict, key: &[u8]) -> Dict {
        parent.get(key).and_then(|value| doc.resolve(value).as_dict().cloned()).unwrap_or_default()
    }
    fn array(doc: &Document, parent: &Dict, key: &[u8]) -> Vec<Object> {
        parent.get(key).and_then(|value| doc.resolve(value).as_array().cloned()).unwrap_or_default()
    }
    fn replace(doc: &mut Document, parent: &mut Dict, key: &[u8], value: Object) -> bool {
        if let Some(id) = parent.get(key).and_then(Object::as_ref) {
            doc.set(id, value);
            false
        } else {
            parent.set(key.to_vec(), value);
            true
        }
    }
    fn include(doc: &mut Document, parent: &mut Dict, key: &[u8], ids: impl Iterator<Item = ObjRef>) {
        let mut entries = array(doc, parent, key);
        for id in ids {
            if !entries.iter().any(|entry| entry.as_ref() == Some(id)) {
                entries.push(Object::Ref(id));
            }
        }
        replace(doc, parent, key, Object::Array(entries));
    }
    let mut properties = dic(doc, catalog, b"OCProperties");
    include(doc, &mut properties, b"OCGs", active.into_iter().flatten());
    let mut config = dic(doc, &properties, b"D");
    let (index, key) = if config.name(b"BaseState") == Some(b"OFF") { (0, b"ON".as_slice()) } else { (1, b"OFF".as_slice()) };
    if let Some(id) = active[index] {
        include(doc, &mut config, key, std::iter::once(id));
    }
    let mut apps = array(doc, &config, b"AS");
    for event in ["View", "Print"] {
        let slot = apps.iter().position(|item| {
            let value = doc.resolve(item);
            let Some(rule) = value.as_dict() else { return false };
            if rule.name(b"Event") != Some(event.as_bytes()) {
                return false;
            }
            rule.get(b"Category")
                .map(|cat| doc.resolve(cat))
                .is_some_and(|cat| matches!(cat.as_array().map(Vec::as_slice),Some([name]) if name.as_name()==Some(event.as_bytes())))
        });
        let mut rule = slot.and_then(|i| doc.resolve(&apps[i]).as_dict().cloned()).unwrap_or_else(|| {
            let mut rule = Dict::new();
            rule.set(b"Event".to_vec(), Object::name(event));
            rule.set(b"Category".to_vec(), Object::Array(vec![Object::name(event)]));
            rule
        });
        include(doc, &mut rule, b"OCGs", active.into_iter().flatten());
        match slot {
            Some(i) => match apps[i].as_ref() {
                Some(id) => doc.set(id, Object::Dict(rule)),
                None => apps[i] = Object::Dict(rule),
            },
            None => apps.push(Object::Dict(rule)),
        }
    }
    replace(doc, &mut config, b"AS", Object::Array(apps));
    replace(doc, &mut properties, b"D", Object::Dict(config));
    Ok(replace(doc, catalog, b"OCProperties", Object::Dict(properties)))
}

/// The rectangle of a widget in PDF user space (for tests).
pub fn pdf_rect(r: Rect, page_height: f64) -> [f64; 4] {
    [r.x, page_height - r.bottom(), r.right(), page_height - r.y]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fields `existing_fields` finds under an AcroForm listing `fields`.
    fn names_found(doc: &Document, fields: Vec<Object>) -> Vec<String> {
        let (signed, names) = existing(doc, fields);
        assert!(signed.is_empty());
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort();
        names
    }

    fn field(name: &str, kids: Object) -> Object {
        let mut d = Dict::new();
        d.set(b"T".to_vec(), Object::String(PdfString::literal(name)));
        d.set(b"Kids".to_vec(), kids);
        Object::Dict(d)
    }

    #[test]
    fn fields_listed_many_times_queue_a_bounded_number_of_kids() {
        // A field lists itself 5,000 times: queuing every kid on each of 20,000 visits would
        // hold a hundred million entries. It is read once.
        let mut doc = Document::new_empty();
        let r = doc.add(Object::Null);
        doc.set(r, field("a", Object::Array(vec![Object::Ref(r); 5_000])));
        assert_eq!(names_found(&doc, vec![Object::Ref(r)]), ["a"]);

        // 5,000 fields share one /Kids array listing each of them 200 times. Read once each,
        // the fields down one branch still queue the whole array at every level: 32 million
        // entries, unless the queue itself is bounded.
        let mut doc = Document::new_empty();
        let kids = doc.add(Object::Null);
        let fields: Vec<Object> = (0..5_000).map(|i| Object::Ref(doc.add(field(&format!("f{i}"), Object::Ref(kids))))).collect();
        doc.set(kids, Object::Array(fields.iter().cycle().take(1_000_000).cloned().collect()));
        let names = names_found(&doc, fields[..1].to_vec());
        assert!(names.contains(&"f0".to_string()) && names.len() <= MAX_FIELDS_SEARCHED, "{} names", names.len());
    }

    #[test]
    fn a_field_listed_many_times_leaves_room_for_the_fields_under_it() {
        // The AcroForm lists one field 19,999 times. The copies take no room, so its kids are
        // still queued, and the signed one among them is found.
        let mut doc = Document::new_empty();
        let parent = signed_parent(&mut doc);
        let (signed, names) = existing(&doc, vec![Object::Ref(parent); MAX_FIELDS_SEARCHED - 1]);
        assert!(signed.contains_key("c.sig"), "{:?}", signed.keys().collect::<Vec<_>>());
        assert!(names.contains("c.plain"));
    }

    #[test]
    fn a_field_listed_under_many_generations_is_queued_once() {
        // `Document::get` finds a field by object number alone, so `5 0 R` and `5 1 R` are one
        // field. Listed 19,999 times, each under another generation, it is still queued once,
        // and the signed field under it is found.
        let mut doc = Document::new_empty();
        let parent = signed_parent(&mut doc);
        let fields = (0..MAX_FIELDS_SEARCHED - 1).map(|g| Object::Ref(ObjRef::new(parent.num, u16::try_from(g).unwrap()))).collect();
        let (signed, names) = existing(&doc, fields);
        assert!(signed.contains_key("c.sig"), "{:?}", signed.keys().collect::<Vec<_>>());
        assert!(names.contains("c.plain"));
    }

    #[test]
    fn signed_fields_sharing_one_long_kids_array_search_it_within_the_read_limit() {
        // 1,000 signed fields share one `/Kids` array of 100,000 nulls and a widget with an
        // appearance at its end. Each searched the whole array for that appearance: with a
        // million nulls, a billion lookups (39 s). The search counts against `MAX_KIDS_READ`, so
        // the fields read once it is spent keep their value but get no appearance.
        let mut doc = Document::new_empty();
        let mut widget = Dict::new();
        widget.set(b"AP".to_vec(), Object::Dict(Dict::new()));
        let mut shared = vec![Object::Null; 100_000];
        shared.push(Object::Ref(doc.add(Object::Dict(widget))));
        let kids = doc.add(Object::Array(shared));
        let fields = (0..1_000)
            .map(|i| {
                let mut d = Dict::new();
                d.set(b"T".to_vec(), Object::String(PdfString::literal(format!("s{i}").as_str())));
                d.set(b"FT".to_vec(), Object::Name(b"Sig".to_vec()));
                d.set(b"V".to_vec(), Object::Dict(Dict::new()));
                d.set(b"Kids".to_vec(), Object::Ref(kids));
                Object::Ref(doc.add(Object::Dict(d)))
            })
            .collect();
        let (signed, _) = existing(&doc, fields);
        assert_eq!(signed.len(), 1_000);
        let with_appearance = signed.values().filter(|s| s.appearance.is_some()).count();
        assert!((1..=10).contains(&with_appearance), "{with_appearance} appearances found");
    }

    #[test]
    fn an_appearance_search_leaves_the_kids_of_a_signed_field_queued() {
        // A signed field with no appearance of its own lists a signed kid and then
        // `MAX_KIDS_READ` nulls. Searching them all for an appearance must not spend what
        // queuing its kids has to read, or the signed kid is never found.
        let mut doc = Document::new_empty();
        let mut kid = Dict::new();
        kid.set(b"T".to_vec(), Object::String(PdfString::literal("c")));
        kid.set(b"V".to_vec(), Object::Dict(Dict::new()));
        let mut kids = vec![Object::Ref(doc.add(Object::Dict(kid)))];
        kids.extend(std::iter::repeat_n(Object::Null, MAX_KIDS_READ));
        let mut parent = Dict::new();
        parent.set(b"T".to_vec(), Object::String(PdfString::literal("p")));
        parent.set(b"FT".to_vec(), Object::Name(b"Sig".to_vec()));
        parent.set(b"V".to_vec(), Object::Dict(Dict::new()));
        parent.set(b"Kids".to_vec(), Object::Array(kids));
        let parent = doc.add(Object::Dict(parent));
        let (signed, _) = existing(&doc, vec![Object::Ref(parent)]);
        assert!(signed.contains_key("p.c"), "{:?}", signed.keys().collect::<Vec<_>>());
    }

    #[test]
    fn a_field_reached_first_at_the_depth_limit_is_read_again_when_reached_shallower() {
        // Field `s` is listed at the bottom of a chain `MAX_FIELD_DEPTH` deep, which is walked
        // first, and again under `b`. Reached first where its kids are not read, it is read
        // again under `b`, and the signed field under it is found.
        let mut doc = Document::new_empty();
        let mut sig = Dict::new();
        sig.set(b"T".to_vec(), Object::String(PdfString::literal("sig")));
        sig.set(b"FT".to_vec(), Object::Name(b"Sig".to_vec()));
        sig.set(b"V".to_vec(), Object::Dict(Dict::new()));
        let sig = doc.add(Object::Dict(sig));
        let shared = doc.add(field("s", Object::Array(vec![Object::Ref(sig)])));
        let mut deep = shared;
        for i in (0..MAX_FIELD_DEPTH).rev() {
            deep = doc.add(field(&format!("d{i}"), Object::Array(vec![Object::Ref(deep)])));
        }
        let b = doc.add(field("b", Object::Array(vec![Object::Ref(shared)])));
        let (signed, names) = existing(&doc, vec![Object::Ref(b), Object::Ref(deep)]);
        assert!(signed.contains_key("b.s.sig"), "{:?}", signed.keys().collect::<Vec<_>>());
        assert!(names.contains("b.s"));
    }

    /// Field `c` with two kids: `plain`, and `sig`, a signed signature field.
    fn signed_parent(doc: &mut Document) -> ObjRef {
        let plain = doc.add(field("plain", Object::Array(Vec::new())));
        let mut sig = Dict::new();
        sig.set(b"T".to_vec(), Object::String(PdfString::literal("sig")));
        sig.set(b"FT".to_vec(), Object::Name(b"Sig".to_vec()));
        sig.set(b"V".to_vec(), Object::Dict(Dict::new()));
        let sig = doc.add(Object::Dict(sig));
        doc.add(field("c", Object::Array(vec![Object::Ref(plain), Object::Ref(sig)])))
    }

    /// What `existing_fields` finds under an AcroForm listing `fields`.
    fn existing(doc: &Document, fields: Vec<Object>) -> (HashMap<String, Signed>, HashSet<String>) {
        let mut acro = Dict::new();
        acro.set(b"Fields".to_vec(), Object::Array(fields));
        let mut catalog = Dict::new();
        catalog.set(b"AcroForm".to_vec(), Object::Dict(acro));
        existing_fields(doc, &catalog)
    }

    #[test]
    fn parse_hex32_rejects_non_hex_digits() {
        for prefix in ["+f", "-f", " f"] {
            let mut s = prefix.as_bytes().to_vec();
            s.resize(64, b'0');
            assert!(parse_hex32(&s).is_none(), "{prefix:?}");
        }
        let mut ok = b"Ff".to_vec();
        ok.resize(64, b'0');
        assert_eq!(parse_hex32(&ok).map(|h| h[0]), Some(0xff));
    }

    #[test]
    fn a_picture_past_the_earlier_pass_cap_is_still_embedded_once() {
        let mut doc = Document::new_empty();
        let mut em = Emitter {
            doc: &mut doc,
            images: HashMap::new(),
            fields: Vec::new(),
            radio_groups: HashMap::new(),
            field_count: 0,
            warnings: Vec::new(),
            signed: Default::default(),
            groups: [GroupState::Missing; 2],
            taken: Default::default(),
            nodes: HashMap::new(),
        };
        let png = crate::fixtures::tiny_png();
        let picture = |i: u32| [png.clone(), i.to_be_bytes().to_vec()].concat();
        let last = MAX_REMEMBERED_IMAGES as u32 + 10;
        for i in 0..=last {
            em.image_xobject(&picture(i), "image/png").expect("decodes");
        }
        let before = em.doc.object_numbers().len();
        let again = em.image_xobject(&picture(last), "image/png").expect("decodes");
        assert_eq!(em.doc.object_numbers().len(), before, "no new object for a repeated picture");
        assert_eq!(em.image_xobject(&picture(last), "image/png"), Some(again));
    }

    /// A document with `pages` page objects (empty dictionaries) under one `/Pages` node,
    /// which also lists itself when `cyclic`.
    fn page_tree(doc: &mut Document, pages: usize, cyclic: bool) -> ObjRef {
        let mut kids = (0..pages).map(|_| Object::Ref(doc.add(Object::Dict(Dict::new())))).collect::<Vec<_>>();
        let node = doc.add(Object::Null);
        if cyclic {
            kids.push(Object::Ref(node));
        }
        let mut d = Dict::new();
        d.set(b"Type".to_vec(), Object::name("Pages"));
        d.set(b"Kids".to_vec(), Object::Array(kids));
        doc.set(node, Object::Dict(d));
        node
    }

    #[test]
    fn a_cyclic_page_tree_terminates_with_an_error() {
        // #9027: a `/Pages` node that lists itself walked forever; the search now stops with
        // an error, before any destination is remapped.
        let mut doc = Document::new_empty();
        let pages = page_tree(&mut doc, 1, true);
        let err = page_list(&doc, pages).unwrap_err();
        assert!(matches!(err, XfaError::Malformed(_)), "{err:?}");
    }

    #[test]
    fn a_page_tree_past_the_search_limit_errors_before_replacement() {
        // A destination naming a page the search omits would keep a stale reference; the
        // search errors instead, and exactly the bound is still walked.
        let mut doc = Document::new_empty();
        let pages = page_tree(&mut doc, MAX_PAGES_SEARCHED + 1, false);
        let err = page_list(&doc, pages).unwrap_err();
        assert!(matches!(err, XfaError::TooLarge(_)), "{err:?}");
        let mut doc = Document::new_empty();
        let pages = page_tree(&mut doc, MAX_PAGES_SEARCHED, false);
        assert_eq!(page_list(&doc, pages).unwrap().len(), MAX_PAGES_SEARCHED);
    }

    /// A document whose catalog's `/Dests` entry `cyc` is a dictionary whose `/D` is itself.
    fn cyclic_dests(doc: &mut Document) -> Dict {
        let dest = doc.add(Object::Null);
        let mut d = Dict::new();
        d.set(b"D".to_vec(), Object::Ref(dest));
        doc.set(dest, Object::Dict(d));
        let mut dests = Dict::new();
        dests.set(b"cyc".to_vec(), Object::Ref(dest));
        let mut catalog = Dict::new();
        catalog.set(b"Dests".to_vec(), Object::Dict(dests));
        catalog
    }

    #[test]
    fn a_cyclic_destination_terminates_with_an_error() {
        // #9027: a destination whose `/D` chain is a cycle walked forever; the remap now
        // stops with an error, before any destination is replaced.
        let mut doc = Document::new_empty();
        let old = doc.add(Object::Dict(Dict::new()));
        let new = doc.add(Object::Dict(Dict::new()));
        let mut catalog = cyclic_dests(&mut doc);
        let err = remap_destinations(&mut doc, &mut catalog, &[old], &[new]).unwrap_err();
        assert!(matches!(err, XfaError::Malformed(_)), "{err:?}");
    }

    /// A document whose catalog's `/Names` `Dests` tree is a node whose `/Kids` is itself.
    fn cyclic_name_tree(doc: &mut Document, value: Object) -> Dict {
        let node = doc.add(Object::Null);
        let mut d = Dict::new();
        d.set(b"Names".to_vec(), Object::Array(vec![Object::String(PdfString::literal("end")), value]));
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(node)]));
        doc.set(node, Object::Dict(d));
        let mut names = Dict::new();
        names.set(b"Dests".to_vec(), Object::Ref(node));
        let mut catalog = Dict::new();
        catalog.set(b"Names".to_vec(), Object::Dict(names));
        catalog
    }

    #[test]
    fn a_cyclic_name_tree_terminates_with_an_error() {
        // #9027: a name tree whose `/Kids` is a cycle walked forever; the remap now stops
        // with an error, before any destination is replaced.
        let mut doc = Document::new_empty();
        let old = doc.add(Object::Dict(Dict::new()));
        let new = doc.add(Object::Dict(Dict::new()));
        let mut catalog = cyclic_name_tree(&mut doc, Object::Ref(old));
        let err = remap_destinations(&mut doc, &mut catalog, &[old], &[new]).unwrap_err();
        assert!(matches!(err, XfaError::Malformed(_)), "{err:?}");
    }

    /// A document whose catalog's `/Outlines` is a `/Next` chain of `count` items.
    fn bookmark_chain(doc: &mut Document, count: usize) -> Dict {
        let items: Vec<ObjRef> = (0..count).map(|_| doc.add(Object::Dict(Dict::new()))).collect();
        for (a, b) in items.iter().zip(items.iter().skip(1)) {
            let mut d = doc.get(*a).as_dict().cloned().unwrap();
            d.set(b"Next".to_vec(), Object::Ref(*b));
            doc.set(*a, Object::Dict(d));
        }
        let mut outlines = Dict::new();
        outlines.set(b"First".to_vec(), Object::Ref(items[0]));
        let mut catalog = Dict::new();
        catalog.set(b"Outlines".to_vec(), Object::Dict(outlines));
        catalog
    }

    #[test]
    fn a_bookmark_list_past_the_search_limit_errors_before_replacement() {
        // A bookmark the search omits would not be remapped; the search errors instead, and
        // exactly the bound is still walked.
        let mut doc = Document::new_empty();
        let old = doc.add(Object::Dict(Dict::new()));
        let new = doc.add(Object::Dict(Dict::new()));
        let mut catalog = bookmark_chain(&mut doc, MAX_PAGES_SEARCHED + 1);
        let err = remap_destinations(&mut doc, &mut catalog, &[old], &[new]).unwrap_err();
        assert!(matches!(err, XfaError::TooLarge(_)), "{err:?}");
        let mut doc = Document::new_empty();
        let old = doc.add(Object::Dict(Dict::new()));
        let new = doc.add(Object::Dict(Dict::new()));
        let mut catalog = bookmark_chain(&mut doc, MAX_PAGES_SEARCHED);
        assert!(!remap_destinations(&mut doc, &mut catalog, &[old], &[new]).unwrap());
    }

    #[test]
    fn an_outline_item_reaches_its_first_child() {
        // #9027: a child is the parent's /First (the spec's way); the walk follows it, so
        // the child's destination is remapped too.
        let mut doc = Document::new_empty();
        let old = doc.add(Object::Dict(Dict::new()));
        let new = doc.add(Object::Dict(Dict::new()));
        let child = doc.add({
            let mut d = Dict::new();
            d.set(b"Dest".to_vec(), Object::Array(vec![Object::Ref(old), Object::name("Fit")]));
            d
        });
        let parent = doc.add({
            let mut d = Dict::new();
            d.set(b"First".to_vec(), Object::Ref(child));
            d
        });
        let mut catalog = Dict::new();
        let mut outlines = Dict::new();
        outlines.set(b"First".to_vec(), Object::Ref(parent));
        catalog.set(b"Outlines".to_vec(), Object::Dict(outlines));
        remap_destinations(&mut doc, &mut catalog, &[old], &[new]).unwrap();
        let obj = doc.get(child);
        let dest = obj.as_dict().unwrap().get(b"Dest").unwrap();
        assert_eq!(dest.as_array().unwrap().first().and_then(Object::as_ref), Some(new), "the child's destination follows the page");
    }

    #[test]
    fn a_pages_name_tree_entry_points_at_the_replacement() {
        // #9027: a `/Pages` name tree value is a page reference, not a destination; it is
        // remapped through the map directly.
        let mut doc = Document::new_empty();
        let old = doc.add(Object::Dict(Dict::new()));
        let new = doc.add(Object::Dict(Dict::new()));
        let names = doc.add(Object::Array(vec![Object::String(PdfString::literal("end")), Object::Ref(old)]));
        let node = doc.add({
            let mut d = Dict::new();
            d.set(b"Names".to_vec(), Object::Ref(names));
            d
        });
        let mut catalog = Dict::new();
        let mut names_cat = Dict::new();
        names_cat.set(b"Pages".to_vec(), Object::Ref(node));
        catalog.set(b"Names".to_vec(), Object::Dict(names_cat));
        remap_destinations(&mut doc, &mut catalog, &[old], &[new]).unwrap();
        let obj = doc.get(names);
        let arr = obj.as_array().unwrap();
        assert_eq!(arr.get(1).and_then(Object::as_ref), Some(new), "the /Pages entry follows the page");
    }

    /// `old_n` old pages mapped onto `new_n` new ones, each old page named by a bookmark, a
    /// `/Dests` entry and a `/Names` `Dests` entry; returns the page each of the three ended up on.
    fn remap_every_kind(old_n: usize, new_n: usize) -> (Vec<ObjRef>, Vec<[Option<ObjRef>; 3]>) {
        let mut doc = Document::new_empty();
        let old: Vec<ObjRef> = (0..old_n).map(|_| doc.add(Object::Dict(Dict::new()))).collect();
        let new: Vec<ObjRef> = (0..new_n).map(|_| doc.add(Object::Dict(Dict::new()))).collect();
        let dest = |page: ObjRef| Object::Array(vec![Object::Ref(page), Object::name("Fit")]);
        let items: Vec<ObjRef> = old
            .iter()
            .map(|o| {
                let mut d = Dict::new();
                d.set(b"Dest".to_vec(), dest(*o));
                doc.add(Object::Dict(d))
            })
            .collect();
        for (a, b) in items.iter().zip(items.iter().skip(1)) {
            let mut d = doc.get(*a).as_dict().cloned().unwrap();
            d.set(b"Next".to_vec(), Object::Ref(*b));
            doc.set(*a, Object::Dict(d));
        }
        let mut outlines = Dict::new();
        outlines.set(b"First".to_vec(), Object::Ref(items[0]));
        let mut dests = Dict::new();
        let mut names = Vec::new();
        for (i, o) in old.iter().enumerate() {
            dests.set(format!("d{i}").into_bytes(), dest(*o));
            names.push(Object::String(PdfString::literal(format!("n{i}"))));
            names.push(dest(*o));
        }
        let mut tree = Dict::new();
        tree.set(b"Names".to_vec(), Object::Array(names));
        let mut names_cat = Dict::new();
        names_cat.set(b"Dests".to_vec(), Object::Dict(tree));
        let mut catalog = Dict::new();
        catalog.set(b"Outlines".to_vec(), Object::Dict(outlines));
        catalog.set(b"Dests".to_vec(), Object::Dict(dests));
        catalog.set(b"Names".to_vec(), Object::Dict(names_cat));
        remap_destinations(&mut doc, &mut catalog, &old, &new).unwrap();
        let first = |o: &Object| o.as_array().and_then(|a| a.first()).and_then(Object::as_ref);
        let got = (0..old_n)
            .map(|i| {
                let bookmark = doc.get(items[i]).as_dict().and_then(|d| d.get(b"Dest")).and_then(first);
                let named = catalog.get(b"Dests").and_then(Object::as_dict).and_then(|d| d.get(format!("d{i}").as_bytes())).and_then(first);
                let tree = catalog.get(b"Names").and_then(Object::as_dict).and_then(|d| d.get(b"Dests")).and_then(Object::as_dict);
                let in_tree = tree.and_then(|t| t.get(b"Names")).and_then(Object::as_array).and_then(|a| a.get(i * 2 + 1)).and_then(first);
                [bookmark, named, in_tree]
            })
            .collect();
        (new, got)
    }

    #[test]
    fn a_shrinking_layout_sends_the_dropped_pages_destinations_to_the_last_page() {
        // #9027: 3 old pages, 2 new: page 0 and 1 follow by position, and page 2 (dropped)
        // lands on the last new page, for a bookmark, a /Dests entry and a /Names entry alike.
        let (new, got) = remap_every_kind(3, 2);
        assert_eq!(got[0], [Some(new[0]); 3]);
        assert_eq!(got[1], [Some(new[1]); 3]);
        assert_eq!(got[2], [Some(new[1]); 3]);
    }

    #[test]
    fn a_growing_layout_keeps_each_destination_on_its_own_position() {
        // #9027: 2 old pages, 3 new: each follows its position; the extra new page is unnamed.
        let (new, got) = remap_every_kind(2, 3);
        assert_eq!(got[0], [Some(new[0]); 3]);
        assert_eq!(got[1], [Some(new[1]); 3]);
    }

    #[test]
    fn a_page_tree_of_exactly_the_bound_then_an_empty_node_is_still_walked() {
        // The bound counts pages accepted, not nodes popped: an empty /Pages node after a
        // full tree is not a page.
        let mut doc = Document::new_empty();
        let full = page_tree(&mut doc, MAX_PAGES_SEARCHED, false);
        let empty = page_tree(&mut doc, 0, false);
        let mut root = Dict::new();
        root.set(b"Type".to_vec(), Object::name("Pages"));
        root.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(full), Object::Ref(empty)]));
        let root = doc.add(Object::Dict(root));
        assert_eq!(page_list(&doc, root).unwrap().len(), MAX_PAGES_SEARCHED);
    }

    #[test]
    fn a_bookmark_listed_twice_at_the_bound_is_not_a_new_item() {
        // The item bound is for distinct items: with exactly the bound of them, the first
        // named again by the last item's /Kids is a repeat and does not make the list too large.
        let mut doc = Document::new_empty();
        let old = doc.add(Object::Dict(Dict::new()));
        let new = doc.add(Object::Dict(Dict::new()));
        let mut catalog = bookmark_chain(&mut doc, MAX_PAGES_SEARCHED);
        let first = catalog.get(b"Outlines").and_then(Object::as_dict).and_then(|o| o.get(b"First")).and_then(Object::as_ref).unwrap();
        let mut last = first;
        while let Some(next) = doc.get(last).as_dict().and_then(|d| d.get(b"Next")).and_then(Object::as_ref) {
            last = next;
        }
        let mut d = doc.get(last).as_dict().cloned().unwrap();
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(first)]));
        doc.set(last, Object::Dict(d));
        assert!(remap_destinations(&mut doc, &mut catalog, &[old], &[new]).is_ok());
    }
}
