use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_pdf::cos::Stream;

use super::read::fields;
use super::values::merged_appearance;
use super::{Dict, Document, FieldKind, ObjRef, Object, Widget, appearance, name_bytes};

/// Whether the form asks viewers to draw its fields' appearances themselves (`/NeedAppearances`).
pub fn need_appearances(doc: &Document) -> bool {
    let Some(form) = crate::read::acroform_object(doc) else { return false };
    let Some(raw) = form.as_dict().and_then(|dict| dict.get(b"NeedAppearances")) else { return false };
    let resolved = raw.as_ref().map(|_| doc.resolve(raw));
    matches!(resolved.as_deref().unwrap_or(raw), Object::Bool(true))
}

/// A copy of `doc` in which form fields are drawn the way the file leaves to the viewer, for
/// displaying the document (`None` when no widget needs it). Text and choice fields are drawn from
/// their values: every one when the form sets `/NeedAppearances` (ISO 32000-2 Table 224: the
/// writer left the appearances to the viewer), and otherwise each widget whose normal appearance
/// (`/AP /N`) gives no stream to draw, as typing the value would draw it (#3470). Check boxes and
/// radio buttons with no normal appearance stream for their state (`/AS`; an Off state may have
/// none) are drawn from their `/MK` background, border and caption, and with `/NeedAppearances`
/// every one that has an `/MK` is, over its own appearance; push buttons with none are drawn from
/// their `/MK` and `/BS` (Table 192). `doc` is not changed: saving writes the file as it was.
pub fn with_field_appearances(doc: &Document) -> Option<Document> {
    with_field_appearances_cached(doc, &mut FieldAppearanceCache::default())
}

/// [`with_field_appearances`], reusing the appearances `cache` drew for widgets whose inputs are
/// the same objects as then (see [`FieldAppearanceCache`]).
pub fn with_field_appearances_cached(doc: &Document, cache: &mut FieldAppearanceCache) -> Option<Document> {
    let draw_all = need_appearances(doc);
    enum Appearance<'a> {
        Toggle(&'a str),
        PushButton,
        Value,
    }

    enum Regeneration {
        Unchanged,
        Draft(Document),
    }

    impl Regeneration {
        fn draft(&mut self, source: &Document) -> &mut Document {
            if matches!(self, Self::Unchanged) {
                *self = Self::Draft(source.clone());
            }
            let Self::Draft(document) = self else { unreachable!() };
            document
        }
    }

    let mut output = Regeneration::Unchanged;
    for field in fields(doc) {
        for widget in &field.widgets {
            let object = doc.get(widget.obj);
            let Some(dict) = object.as_dict() else { continue };
            let normal = dict
                .get(b"AP")
                .map(|value| doc.resolve(value))
                .and_then(|value| value.as_dict().and_then(|ap| ap.get(b"N")).map(|value| doc.resolve(value)));
            let normal = normal.as_deref();
            let appearance = match field.kind {
                FieldKind::CheckBox | FieldKind::Radio => {
                    let active = field.value.first().map(String::as_str).filter(|value| !value.is_empty() && *value != "Off");
                    let ours = active.filter(|value| widget.on_state.as_deref().map_or(field.kind == FieldKind::CheckBox, |state| state == *value));
                    let state = widget.state.as_deref().or(ours).unwrap_or("Off");
                    let described = draw_all && dict.get(b"MK").is_some_and(|value| doc.resolve(value).as_dict().is_some());
                    let empty_off_state = state == "Off" && matches!(normal, Some(Object::Dict(_)));
                    if !described && (empty_off_state || shows_stream(doc, normal, Some(state))) {
                        continue;
                    }
                    Appearance::Toggle(state)
                }
                FieldKind::PushButton if !shows_stream(doc, normal, widget.state.as_deref()) => Appearance::PushButton,
                FieldKind::Text | FieldKind::Combo | FieldKind::List if draw_all || !shows_stream(doc, normal, widget.state.as_deref()) => {
                    Appearance::Value
                }
                _ => continue,
            };

            if matches!(output, Regeneration::Unchanged) {
                cache.check_form(form_inputs(doc));
            }
            let inputs = widget_inputs(doc, widget);
            let mut stream = if let Some(cached) = cache.get(widget.obj, &inputs) {
                cached
            } else {
                let stream = match appearance {
                    Appearance::Toggle(state) => appearance::button_state_shown(doc, &field, widget, state != "Off"),
                    Appearance::PushButton => appearance::push_button_shown(doc, &field, widget),
                    Appearance::Value => appearance::field_appearance_drawn(doc, &field, widget, &field.value, true).0,
                };
                cache.insert(widget.obj, inputs, &stream);
                stream
            };
            let draft = output.draft(doc);
            fonts::shaped_text::store_streams(draft, &mut stream.dict);
            let stream = Object::Ref(draft.add(Object::Stream(stream)));
            let mut normal = Dict::new();
            let replacement = if let Appearance::Toggle(state) = appearance {
                normal.set(name_bytes(state), stream);
                Object::Dict(normal)
            } else {
                stream
            };
            let mut fresh = Dict::new();
            fresh.set(b"N".to_vec(), replacement);
            let merged = merged_appearance(draft, widget.obj, &fresh);
            let _ = draft.update_dict(widget.obj, |object| {
                object.set(b"AP".to_vec(), Object::Dict(merged));
                if let Appearance::Toggle(state) = appearance {
                    object.set(b"AS".to_vec(), Object::Name(name_bytes(state)));
                }
            });
        }
    }
    match output {
        Regeneration::Unchanged => None,
        Regeneration::Draft(document) => Some(document),
    }
}

/// Whether a widget's normal appearance `normal` (`/AP /N`, resolved) gives a stream to draw: the
/// entry itself when it is a stream, or the stream it names for the appearance state `state`
/// (`/AS`) when it is a subdictionary of states (ISO 32000-2 12.5.5, Table 170), as the renderer
/// picks it. Anything else (no entry, null, a subdictionary without `/AS` or without a stream for
/// that state, a dictionary that only looks like a form XObject) draws nothing.
fn shows_stream(doc: &Document, normal: Option<&Object>, state: Option<&str>) -> bool {
    let appearance = match normal {
        Some(Object::Stream(_)) => return true,
        Some(Object::Dict(states)) => state.and_then(|state| states.get(&name_bytes(state))),
        _ => None,
    };
    appearance.is_some_and(|value| {
        let object = value.as_ref().map(|_| doc.resolve(value));
        matches!(object.as_deref().unwrap_or(value), Object::Stream(_))
    })
}

/// Collect indirect appearance inputs, omitting graph links and the appearance itself.
fn referenced_inputs(doc: &Document, dict: &Dict, out: &mut Vec<Arc<Object>>) {
    for (key, value) in dict.iter() {
        if !matches!(key.as_slice(), b"Kids" | b"Fields" | b"P" | b"Parent" | b"AP")
            && let Some(reference) = value.as_ref()
        {
            out.push(doc.get(reference));
        }
    }
}

fn widget_inputs(doc: &Document, widget: &Widget) -> Vec<Arc<Object>> {
    let mut inputs = Vec::new();
    let mut seen = HashSet::new();
    let mut node = Some(widget.obj);
    for _ in 0..64 {
        let Some(reference) = node.filter(|reference| seen.insert(*reference)) else { break };
        let object = doc.get(reference);
        node = object.as_dict().and_then(|dict| dict.reference(b"Parent"));
        if let Some(dict) = object.as_dict() {
            referenced_inputs(doc, dict, &mut inputs);
        }
        inputs.push(object);
    }
    inputs
}

/// Form defaults and resource fonts are shared inputs. Read them once per display refresh.
fn form_inputs(doc: &Document) -> Vec<Arc<Object>> {
    let mut inputs = Vec::new();
    let Some(root) = doc.root() else { return inputs };
    let catalog = doc.get(root);
    let form = catalog.as_dict().and_then(|dict| dict.get(b"AcroForm"));
    let indirect = form.and_then(Object::as_ref).map(|reference| doc.get(reference));
    let dict = indirect.as_deref().and_then(Object::as_dict).or_else(|| form.and_then(Object::as_dict)).or_else(|| catalog.as_dict());
    if let Some(dict) = dict {
        referenced_inputs(doc, dict, &mut inputs);
        if let Some(resources) = dict.get(b"DR").map(|value| doc.resolve(value))
            && let Some(resources) = resources.as_dict()
        {
            referenced_inputs(doc, resources, &mut inputs);
            if let Some(fonts) = resources.get(b"Font").map(|value| doc.resolve(value))
                && let Some(fonts) = fonts.as_dict()
            {
                referenced_inputs(doc, fonts, &mut inputs);
            }
        }
    }
    inputs.push(indirect.unwrap_or(catalog));
    inputs
}

fn same_objects(a: &[Arc<Object>], b: &[Arc<Object>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
}

/// Field appearances drawn for the display copy ([`with_field_appearances_cached`]), so a refresh
/// redraws only the widgets whose inputs changed: a form that leaves every appearance to the
/// viewer otherwise redrew all of its fields on each keystroke in any one of them (#3470). An
/// entry holds the input objects it was drawn from and is used only while each is still the same
/// object (`Arc::ptr_eq`); the document replaces an object it edits, so a changed input is a
/// miss, never a stale hit.
#[derive(Clone, Debug, Default)]
pub struct FieldAppearanceCache {
    entries: HashMap<ObjRef, (Vec<Arc<Object>>, Stream)>,
    form_inputs: Vec<Arc<Object>>,
    bytes: usize,
    hits: u64,
    builds: u64,
}

impl FieldAppearanceCache {
    /// Cached appearance data restarts past this instead of growing without bound.
    const MAX_BYTES: usize = 64 << 20;

    /// Forget every entry.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn check_form(&mut self, form_inputs: Vec<Arc<Object>>) {
        if !same_objects(&self.form_inputs, &form_inputs) {
            self.form_inputs = form_inputs;
            self.entries.clear();
            self.bytes = 0;
        }
    }

    fn get(&mut self, widget: ObjRef, inputs: &[Arc<Object>]) -> Option<Stream> {
        let (old, stream) = self.entries.get(&widget)?;
        if same_objects(old, inputs) {
            self.hits = self.hits.saturating_add(1);
            Some(stream.clone())
        } else {
            None
        }
    }

    fn insert(&mut self, widget: ObjRef, inputs: Vec<Arc<Object>>, stream: &Stream) {
        self.builds = self.builds.saturating_add(1);
        if let Some((_, old)) = self.entries.remove(&widget) {
            self.bytes -= old.raw.len();
        }
        if stream.raw.len() > Self::MAX_BYTES {
            return;
        }
        if self.bytes + stream.raw.len() > Self::MAX_BYTES {
            self.entries.clear();
            self.bytes = 0;
        }
        self.bytes += stream.raw.len();
        self.entries.insert(widget, (inputs, stream.clone()));
    }

    /// Cache hits so far (reused appearances); for tests.
    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// Appearances drawn so far; for tests.
    pub fn builds(&self) -> u64 {
        self.builds
    }
}

/// The most each filter stage of the XMP metadata stream may decode for its PDF/A declaration to
/// be read, the cap preflight's Standards panel reads it with: past it, metadata declares nothing
/// there either.
pub(crate) const MAX_XMP_BYTES: usize = 8 << 20;

/// Whether the document's XMP metadata declares PDF/A conformance (the bytes `pdfaid:part`).
/// Metadata a filter stage of which decodes past [`MAX_XMP_BYTES`] doesn't.
pub fn declares_pdfa(doc: &Document) -> bool {
    const PROPERTY: &[u8] = b"pdfaid:part";
    let Some(root) = doc.root() else { return false };
    let catalog = doc.get(root);
    let Some(pointer) = catalog.as_dict().and_then(|dict| dict.get(b"Metadata")) else { return false };
    let metadata = doc.resolve(pointer);
    let Object::Stream(stream) = metadata.as_ref() else { return false };
    // Match preflight's per-filter-stage limit.
    stream.decoded_within(MAX_XMP_BYTES).is_ok_and(|bytes| {
        let count = bytes.len().saturating_sub(PROPERTY.len() - 1);
        bytes.iter().take(count).enumerate().any(|(i, byte)| *byte == b'p' && bytes[i..].starts_with(PROPERTY))
    })
}

/// Every field with a widget whose appearance Skaf drew with `?` for a character its font
/// can't hold (`fonts::UNDRAWN_MARK`): the field's name and that character, once per
/// field.
pub fn undrawn_fields(doc: &Document) -> Vec<(String, char)> {
    let mut undrawn = Vec::new();
    for field in fields(doc) {
        for widget in field.widgets {
            let object = doc.get(widget.obj);
            if let Some(character) = object.as_dict().and_then(fonts::undrawn_mark) {
                undrawn.push((field.name, character));
                break;
            }
        }
    }
    undrawn
}
