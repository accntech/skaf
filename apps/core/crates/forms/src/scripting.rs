//! Field scripts beyond the AF calls: the hook through which the engine runs JavaScript.
//!
//! `forms` does not depend on a JavaScript engine (architecture §3: `forms → js` is not an
//! allowed edge). It calls a [`Scripts`] implementation at the points Acrobat runs field
//! events — Keystroke (on commit) and Validate before a value is accepted, Calculate in the
//! calculation order, Format when the appearance is drawn — and applies what the script asks
//! for: the event's value, `rc`, and changes to other fields.

use std::collections::HashSet;

use craft_pdf::cos::{Document, ObjRef, Object, PdfString};

use crate::{Field, FieldKind, FieldValue, FormError, fields, flags};

/// The field events forms run scripts for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    Keystroke,
    Validate,
    Calculate,
    Format,
}

impl FieldEvent {
    /// `event.name`.
    pub fn name(self) -> &'static str {
        match self {
            FieldEvent::Keystroke => "Keystroke",
            FieldEvent::Validate => "Validate",
            FieldEvent::Calculate => "Calculate",
            FieldEvent::Format => "Format",
        }
    }
}

/// A change a script made to a field (`None`: unchanged).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldChange {
    pub name: String,
    /// Optional exact object target for malformed forms with duplicate field names.
    pub object: Option<ObjRef>,
    pub value: Option<Vec<String>>,
    /// This value came from a Calculate script or a `field.value` assignment; redraw it through
    /// the field's Format script.
    pub formatted: bool,
    pub read_only: Option<bool>,
    pub required: Option<bool>,
    /// `display.visible` 0, `hidden` 1, `noPrint` 2, `noView` 3.
    pub display: Option<i32>,
    /// Normal push-button caption, applied to every widget of the field.
    pub caption: Option<String>,
    pub text_color: Option<Vec<String>>,
    pub fill_color: Option<Vec<String>>,
    pub rect: Option<[f64; 4]>,
    pub stroke_color: Option<Vec<String>>,
    pub text_size: Option<f64>,
    pub line_width: Option<f64>,
    pub border_style: Option<String>,
    pub user_name: Option<String>,
    pub icon: Option<Option<u64>>,
    /// A combo box's or list box's new items (export value, text), from `setItems`.
    pub options: Option<Vec<(String, String)>>,
    /// JavaScript actions the script installed with `setAction`, by trigger name (`MouseUp`,
    /// `OnFocus`, `Keystroke`, …), each replacing what the field ran for that trigger.
    pub actions: Vec<(String, String)>,
}

/// What a script did.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptResult {
    /// `event.rc`.
    pub rc: bool,
    /// `event.value` afterwards.
    pub value: String,
    /// Whether the script assigned `event.value`, even the value it already had.
    pub value_set: bool,
    pub changes: Vec<FieldChange>,
    /// Why it rejected the value (its alert), for the error shown.
    pub message: Option<String>,
}

/// Runs field scripts (JavaScript).
pub trait Scripts {
    /// Whether the host stopped this edit's callbacks.
    fn stopped(&self) -> bool {
        false
    }

    /// Run `script` for `event` on `target`, whose value is `value`; `fields` is the whole form.
    fn run(&mut self, event: FieldEvent, script: &str, target: &Field, value: &str, fields: &[Field], doc: &Document) -> ScriptResult;

    /// [`Self::run`] again for an appearance, with dates written in English names (`util.printd`)
    /// because no font of the field can draw the date language's (#5303); what it logs was
    /// already logged by the first run. `None` when it can't: no English dates here, or the
    /// script failed. What it returns is what the script made, even when that is the value.
    fn rerun_with_english_dates(
        &mut self,
        _event: FieldEvent,
        _script: &str,
        _target: &Field,
        _value: &str,
        _fields: &[Field],
        _doc: &Document,
    ) -> Option<ScriptResult> {
        None
    }
}

/// No script engine (or JavaScript turned off): scripts change nothing.
pub struct NoScripts;

impl Scripts for NoScripts {
    /// Provide the no-JavaScript fallback: accept the current field value without additional script mutations.
    fn run(&mut self, _: FieldEvent, _: &str, _: &Field, value: &str, _: &[Field], _: &Document) -> ScriptResult {
        ScriptResult { rc: true, value: value.to_string(), value_set: false, changes: Vec::new(), message: None }
    }
}

#[derive(Clone, Copy)]
enum CommitCheck {
    Keystroke,
    Validate,
}

impl CommitCheck {
    fn event(self) -> FieldEvent {
        match self {
            Self::Keystroke => FieldEvent::Keystroke,
            Self::Validate => FieldEvent::Validate,
        }
    }

    fn rejection(self, field: &Field, message: Option<String>) -> FormError {
        match self {
            Self::Keystroke => {
                FormError::Invalid(message.unwrap_or_else(|| format!("The value entered does not match the format of the field [ {} ]", field.name)))
            }
            Self::Validate => {
                FormError::Rejected(message.unwrap_or_else(|| format!("The value entered is not valid for the field [ {} ]", field.name)))
            }
        }
    }
}

pub(crate) enum TargetSnapshot {
    BeforeScripts,
    Refresh,
}

pub(crate) struct AcceptedText {
    pub(crate) value: String,
    pub(crate) snapshot: TargetSnapshot,
}

/// Run the Keystroke (commit) and Validate scripts for a new text value. Returns the value to
/// store and the snapshot to use for formatting, or why the value was rejected.
pub(crate) fn accept(doc: &mut Document, field: &Field, value: &str, scripts: &mut dyn Scripts) -> Result<AcceptedText, FormError> {
    let events = &field.actions.scripts;
    let pending = [(CommitCheck::Keystroke, events.keystroke.as_deref()), (CommitCheck::Validate, events.validate.as_deref())];
    let mut current = std::borrow::Cow::Borrowed(value);
    let mut snapshot = TargetSnapshot::BeforeScripts;
    for (check, source) in pending.into_iter().filter_map(|(check, source)| Some((check, source?))) {
        let context = fields(doc);
        let change = scripts.run(check.event(), source, field, &current, &context, doc);
        if change.changes.iter().any(|effect| effect.name == field.name && effect.object.is_none_or(|target| target == field.obj)) {
            snapshot = TargetSnapshot::Refresh;
        }
        apply_changes(doc, &change.changes, &field.name, Some(field.obj), scripts)?;
        if !change.rc {
            return Err(check.rejection(field, change.message));
        }
        current = std::borrow::Cow::Owned(change.value);
    }
    Ok(AcceptedText { value: current.into_owned(), snapshot })
}

/// The text a custom Format script shows for `value`, if the field has one.
pub(crate) fn formatted(doc: &Document, f: &Field, value: &str, scripts: &mut dyn Scripts) -> Option<String> {
    let js = f.actions.scripts.format.as_ref()?;
    let r = scripts.run(FieldEvent::Format, js, f, value, &fields(doc), doc);
    Some(r.value)
}

/// Immediate and aliased MK references of one widget; cycles and depth are bounded.
fn widget_mk_refs(doc: &Document, widget: ObjRef) -> Vec<ObjRef> {
    let mut next = doc.get(widget).as_dict().and_then(|dict| dict.reference(b"MK"));
    let mut chain = Vec::new();
    while let Some(reference) = next.filter(|reference| chain.len() < 64 && !chain.contains(reference)) {
        chain.push(reference);
        next = doc.get(reference).as_ref().as_ref();
    }
    chain
}

/// Split each outside owner off before mutating a widget's indirect appearance settings.
fn protect_other_mk_owners(doc: &mut Document, field: &Field, owners: &std::collections::HashMap<ObjRef, Vec<ObjRef>>) -> Result<(), FormError> {
    let own: HashSet<_> = field.widgets.iter().map(|widget| widget.obj).collect();
    let targets: HashSet<_> = own.iter().filter_map(|&widget| doc.get(widget).as_dict()?.reference(b"MK")).collect();
    let mut affected = HashSet::new();
    for target in &targets {
        affected.extend(owners.get(target).into_iter().flatten().copied().filter(|widget| !own.contains(widget)));
    }
    for widget in affected {
        if widget_mk_refs(doc, widget).iter().any(|reference| targets.contains(reference)) {
            let source = doc.get(widget);
            let properties = source.as_dict().and_then(|dict| dict.get(b"MK")).map(|raw| doc.resolve(raw));
            let copy = properties.as_deref().and_then(Object::as_dict).cloned().unwrap_or_default();
            doc.update_dict(widget, |dict| dict.set(b"MK".to_vec(), Object::Dict(copy)))?;
        }
    }
    Ok(())
}

/// Most items a script may give a choice field ([`FieldChange::options`]).
const MAX_SCRIPT_OPTIONS: usize = 10_000;

/// Write a combo box's or list box's items (export value, text) as its `/Opt`: a plain text
/// where the two are the same, a pair where they differ (ISO 32000-2 Table 231). The selected
/// indices (`/I`) no longer apply and go; the value is written after, and the field redrawn.
fn write_options(doc: &mut Document, field: &Field, options: &[(String, String)]) -> Result<(), FormError> {
    match field.kind {
        FieldKind::Combo | FieldKind::List => {}
        _ => return Err(FormError::Invalid(format!("{} is not a combo box or list box: it has no items to set", field.name))),
    }
    if options.len() > MAX_SCRIPT_OPTIONS {
        return Err(FormError::Invalid(format!("a script may give a field at most {MAX_SCRIPT_OPTIONS} items")));
    }
    let entries = options.iter().map(|(export, display)| crate::choice_item(export, display)).collect();
    doc.update_dict(field.obj, |dict| {
        dict.set(b"Opt".to_vec(), Object::Array(entries));
        dict.remove(b"I");
    })?;
    crate::author::redraw_field_object(doc, &field.name, field.obj)
}

/// Install `script` as field `f`'s JavaScript for `trigger` (a `setAction` trigger name),
/// replacing the action it had there: the field's `/AA` for Keystroke, Validate, Calculate and
/// Format, each widget's `/A` (Mouse Up) or `/AA` for the rest.
fn set_action(doc: &mut Document, field: &Field, trigger: &str, script: &str) -> Result<(), FormError> {
    let key = match trigger {
        "Keystroke" => return write_field_script(doc, field.obj, b"K", Some(script)),
        "Validate" => return write_field_script(doc, field.obj, b"V", Some(script)),
        "Calculate" => return write_field_script(doc, field.obj, b"C", Some(script)),
        "Format" => return write_field_script(doc, field.obj, b"F", Some(script)),
        "MouseUp" => return set_mouse_script(doc, field, Some(script)),
        "MouseDown" => b"D".as_slice(),
        "MouseEnter" => b"E",
        "MouseExit" => b"X",
        "OnFocus" => b"Fo",
        "OnBlur" => b"Bl",
        other => return Err(FormError::Invalid(format!("unknown action trigger {other:?}"))),
    };
    let shared = javascript_action(doc, script);
    for widget in &field.widgets {
        assign_additional_action(doc, widget.obj, key, Some(shared.clone()))?;
    }
    Ok(())
}

/// [`formatted`] with dates in English names, for widgets whose fonts can't draw the date
/// language's; `None` when the field has no Format script or the English run didn't happen.
pub(crate) fn formatted_in_english(doc: &Document, f: &Field, value: &str, scripts: &mut dyn Scripts) -> Option<String> {
    let js = f.actions.scripts.format.as_ref()?;
    scripts.rerun_with_english_dates(FieldEvent::Format, js, f, value, &fields(doc), doc).map(|r| r.value)
}

/// Apply script effects in the order reported by the runner. Each change targets the first
/// matching field from the original snapshot or an explicitly addressed object.
pub(crate) fn apply_changes(
    doc: &mut Document,
    changes: &[FieldChange],
    except: &str,
    except_object: Option<ObjRef>,
    scripts: &mut dyn Scripts,
) -> Result<(), FormError> {
    if changes.is_empty() {
        return Ok(());
    }
    let colors = changes.iter().map(ChangeColors::read).collect::<Result<Vec<_>, _>>()?;
    let all = fields(doc);
    let mut by_name = std::collections::HashMap::with_capacity(all.len());
    let mut by_object = std::collections::HashMap::with_capacity(all.len());
    for field in &all {
        by_name.entry(field.name.as_str()).or_insert(field);
        by_object.entry((field.obj, field.name.as_str())).or_insert(field);
    }
    let mut owners = std::collections::HashMap::<ObjRef, Vec<ObjRef>>::new();
    if changes.iter().any(|change| change.fill_color.is_some() || change.stroke_color.is_some()) {
        for widget in all.iter().flat_map(|field| &field.widgets) {
            for reference in widget_mk_refs(doc, widget.obj) {
                owners.entry(reference).or_default().push(widget.obj);
            }
        }
    }
    for (change, colors) in changes.iter().zip(colors) {
        let name = change.name.as_str();
        let field = if let Some(object) = change.object { by_object.get(&(object, name)) } else { by_name.get(name) }.copied();
        let Some(field) = field else { continue };
        let refreshed;
        let field = if let Some(options) = &change.options {
            write_options(doc, field, options)?;
            refreshed = fields(doc).into_iter().find(|current| current.obj == field.obj);
            refreshed.as_ref().unwrap_or(field)
        } else {
            field
        };
        for (trigger, source) in &change.actions {
            set_action(doc, field, trigger, source)?;
        }
        let is_event_field = except_object.map_or(name == except, |object| field.obj == object);
        if !is_event_field && let Some(values) = change.value.as_deref().filter(|values| *values != field.value) {
            apply_change_value(doc, field, values, change.formatted, scripts)?;
        }
        apply_change_flags(doc, field, change)?;
        if change.fill_color.is_some() || change.stroke_color.is_some() {
            protect_other_mk_owners(doc, field, &owners)?;
        }
        colors.update(doc, field, change)?;
        apply_change_geometry(doc, field, change)?;
    }
    Ok(())
}

struct ChangeColors {
    text: Option<[f64; 3]>,
    fill: Option<Option<[f64; 3]>>,
    border: Option<Option<[f64; 3]>>,
}

impl ChangeColors {
    fn read(change: &FieldChange) -> Result<Self, FormError> {
        let get = |value: Option<&[String]>| value.map(js_color).transpose();
        Ok(Self {
            text: get(change.text_color.as_deref())?.flatten(),
            fill: get(change.fill_color.as_deref())?,
            border: get(change.stroke_color.as_deref())?,
        })
    }

    fn update(self, doc: &mut Document, field: &Field, change: &FieldChange) -> Result<(), FormError> {
        let style = match change.border_style.as_deref() {
            None => None,
            Some("solid") => Some(crate::BorderStyle::Solid),
            Some("dashed") => Some(crate::BorderStyle::Dashed),
            Some("beveled") => Some(crate::BorderStyle::Beveled),
            Some("inset") => Some(crate::BorderStyle::Inset),
            Some("underline") => Some(crate::BorderStyle::Underline),
            Some(_) => return Err(FormError::Invalid("unsupported borderStyle".into())),
        };
        let patch = crate::LookPatch { text: self.text, fill: self.fill, border: self.border, width: change.line_width, style, ..Default::default() };
        let appearance = (patch != crate::LookPatch::default()).then_some(patch);
        if appearance.is_some() || change.text_size.is_some() || change.user_name.is_some() {
            let settings = crate::FieldProps { appearance, font_size: change.text_size, tooltip: change.user_name.clone(), ..Default::default() };
            crate::author::set_props_object(doc, &change.name, field.obj, &settings)?;
        }
        Ok(())
    }
}

fn apply_change_value(doc: &mut Document, field: &Field, values: &[String], formatted: bool, scripts: &mut dyn Scripts) -> Result<(), FormError> {
    let value = match field.kind {
        FieldKind::Text => FieldValue::Text(values.first().cloned().unwrap_or_default()),
        FieldKind::CheckBox => field.check_box_value(values.first().map(String::as_str)),
        FieldKind::Radio => FieldValue::Radio(values.first().cloned()),
        FieldKind::Combo | FieldKind::List => FieldValue::Choice(values.to_vec()),
        FieldKind::PushButton | FieldKind::Signature => return Ok(()),
    };
    let mut write = field.clone();
    write.flags &= !flags::NO_TOGGLE_TO_OFF;
    write.actions = Default::default();
    crate::write_value(doc, &write, &value, &mut NoScripts)?;
    if formatted {
        crate::redraw_calculated_value(doc, field, values, scripts)?;
    }
    Ok(())
}

fn apply_change_flags(doc: &mut Document, field: &Field, change: &FieldChange) -> Result<(), FormError> {
    let mut updated = field.flags;
    for (value, bit) in [(change.read_only, flags::READ_ONLY), (change.required, flags::REQUIRED)] {
        if let Some(value) = value {
            updated = (updated & !bit) | if value { bit } else { 0 };
        }
    }
    if updated != field.flags {
        doc.update_dict(field.obj, |dict| dict.set(b"Ff".to_vec(), Object::Int(i64::from(updated))))?;
    }
    if let Some(display) = change.display {
        let display_flags = match display {
            1 => 2 | 4,
            2 => 0,
            3 => 4 | 32,
            _ => 4,
        };
        for widget in &field.widgets {
            let old = doc.get(widget.obj).as_dict().and_then(|dict| dict.int(b"F")).unwrap_or(0);
            let new = (old & !(2 | 4 | 32)) | display_flags;
            if new != old {
                doc.update_dict(widget.obj, |dict| dict.set(b"F".to_vec(), Object::Int(new)))?;
            }
        }
    }
    Ok(())
}

fn apply_change_geometry(doc: &mut Document, field: &Field, change: &FieldChange) -> Result<(), FormError> {
    if let Some(rect) = change.rect {
        let [left, bottom, right, top] = rect;
        if rect.into_iter().any(|coordinate| !coordinate.is_finite() || coordinate.abs() > 1e7) || right < left || top < bottom {
            return Err(FormError::Invalid("invalid script rectangle".into()));
        }
        let widget = field.widgets.first().ok_or_else(|| FormError::Invalid("field has no widget rectangle".into()))?;
        doc.update_dict(widget.obj, |dict| dict.set(b"Rect".to_vec(), Object::Array(rect.into_iter().map(Object::Real).collect())))?;
        crate::author::redraw_field_object(doc, &change.name, field.obj)?;
    }
    if let Some(icon) = change.icon {
        apply_button_icon(doc, field, icon)?;
        crate::author::redraw_field_object(doc, &change.name, field.obj)?;
    }
    if let Some(caption) = &change.caption {
        if field.kind != FieldKind::PushButton {
            return Err(FormError::Invalid(format!("{} is not a push button", field.name)));
        }
        let props = crate::FieldProps { caption_all: Some(caption.clone()), ..Default::default() };
        crate::author::set_props_object(doc, &field.name, field.obj, &props)?;
    }
    Ok(())
}

fn apply_button_icon(doc: &mut Document, field: &Field, icon: Option<u64>) -> Result<(), FormError> {
    if field.kind != FieldKind::PushButton {
        return Err(FormError::Invalid("icons require a push button".into()));
    }
    let reference = match icon {
        Some(raw) if raw >> 48 != 0 => return Err(FormError::Invalid("invalid button icon handle".into())),
        Some(raw) => {
            let reference = ObjRef::new((raw >> 16) as u32, raw as u16);
            if !matches!(doc.get(reference).as_ref(), Object::Stream(stream) if stream.dict.name(b"Subtype") == Some(b"Form")) {
                return Err(FormError::Invalid("button icon is not a form in this document".into()));
            }
            Some(reference)
        }
        None => None,
    };
    for widget in &field.widgets {
        let current = doc.get(widget.obj);
        let mut look = current.as_dict().and_then(|dict| dict.get(b"MK")).and_then(|value| doc.resolve(value).as_dict().cloned()).unwrap_or_default();
        if let Some(reference) = reference {
            look.set(b"I".to_vec(), Object::Ref(reference));
        } else {
            look.remove(b"I");
        }
        doc.update_dict(widget.obj, |dict| dict.set(b"MK".to_vec(), Object::Dict(look)))?;
    }
    Ok(())
}

/// An Acrobat colour array as the RGB the look model stores, `None` for transparent (`["T"]`).
/// Gray and CMYK convert as Acrobat's `color.convert` does. Anything else (an unknown colour
/// space, the wrong number of components, or a component that is not a finite number between
/// 0 and 1) is refused, and with it the script's changes.
fn js_color(values: &[String]) -> Result<Option<[f64; 3]>, FormError> {
    let invalid = || FormError::Invalid("JavaScript field colours must be T, G, RGB or CMYK arrays with finite components between 0 and 1".into());
    let component = |part: &str| part.trim().parse::<f64>().ok().filter(|value| (0.0..=1.0).contains(value)).ok_or_else(invalid);
    let (space, channels) = values.split_first().ok_or_else(invalid)?;
    let color = match (space.as_str(), channels) {
        ("T", []) => None,
        ("G", [gray]) => Some([component(gray)?; 3]),
        ("RGB", [r, g, b]) => Some([component(r)?, component(g)?, component(b)?]),
        ("CMYK", [c, m, y, k]) => {
            let black = component(k)?;
            Some([component(c)?, component(m)?, component(y)?].map(|value| 1.0 - (value + black).min(1.0)))
        }
        _ => return Err(invalid()),
    };
    Ok(color)
}

/// Apply what a button or console script changed (values, read-only, required, visibility),
/// then recalculate.
pub fn apply_script_changes(doc: &mut Document, changes: &[FieldChange], scripts: &mut dyn Scripts) -> Result<(), FormError> {
    let refresh = changes.iter().any(|change| change.value.is_some());
    apply_changes(doc, changes, "", None, scripts)?;
    if refresh { crate::recalculate_with(doc, scripts).map(|_| ()) } else { Ok(()) }
}

/// Document-level JavaScripts (the catalog's `/Names /JavaScript` tree), in name order: they
/// define the functions field scripts call.
pub fn document_scripts(doc: &Document) -> Vec<String> {
    document_scripts_named(doc).into_iter().map(|(_, js)| js).collect()
}

/// Most `/Kids` entries the document JavaScript name tree walk reads in all.
const MAX_QUEUED_KIDS: usize = 1 << 20;

/// [`document_scripts`] with their names.
pub fn document_scripts_named(doc: &Document) -> Vec<(String, String)> {
    let mut collect = ScriptNameTree {
        doc,
        output: Vec::new(),
        scripts: crate::script_budget(),
        seen_nodes: HashSet::new(),
        named_arrays: HashSet::new(),
        pending: Vec::new(),
        remaining: MAX_QUEUED_KIDS,
    };
    let root = doc.root().map(|reference| doc.get(reference));
    let names = root.as_deref().and_then(Object::as_dict).and_then(|catalog| catalog.get(b"Names")).map(|entry| doc.resolve(entry));
    let Some(start) = names.as_deref().and_then(Object::as_dict).and_then(|dict| dict.get(b"JavaScript")) else { return Vec::new() };

    let inherited = start.as_ref().map(|reference| {
        collect.seen_nodes.insert(reference.num);
        doc.resolve(start)
    });
    collect.visit(inherited.as_deref().unwrap_or(start));
    for _ in 1..10_000 {
        let Some(reference) = collect.pending.pop() else { break };
        collect.visit(&doc.resolve(&Object::Ref(reference)));
    }
    collect.output.sort();
    collect.output
}

struct ScriptNameTree<'a> {
    doc: &'a Document,
    output: Vec<(String, String)>,
    scripts: craft_pdf::cos::DecodeBudget,
    seen_nodes: HashSet<u32>,
    named_arrays: HashSet<u32>,
    pending: Vec<ObjRef>,
    remaining: usize,
}

impl ScriptNameTree<'_> {
    fn visit(&mut self, object: &Object) {
        let Some(dict) = object.as_dict() else { return };
        if let Some(kids) = dict.get(b"Kids") {
            in_array(self.doc, kids, |children| {
                let admitted = children.len().min(self.remaining);
                self.remaining -= admitted;
                let from = self.pending.len();
                for reference in children[..admitted].iter().filter_map(Object::as_ref) {
                    if self.seen_nodes.insert(reference.num) {
                        self.pending.push(reference);
                    }
                }
                self.pending[from..].reverse();
            });
        }
        let Some(entries) = dict.get(b"Names").filter(|entry| entry.as_ref().is_none_or(|r| self.named_arrays.insert(r.num))) else { return };
        in_array(self.doc, entries, |pairs| {
            for [name, dictionary] in pairs.as_chunks::<2>().0 {
                let value = self.doc.resolve(name);
                if let Some(name) = value.as_string()
                    && let Some(code) = crate::script(self.doc, dictionary, &mut self.scripts)
                {
                    self.output.push((name.to_text(), code));
                }
            }
        });
    }
}

/// A document-level action trigger whose JavaScript the viewer runs (ISO 32000-2 §12.6.3,
/// Table 199): the catalog's `/OpenAction`, or its `/AA` entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentTrigger {
    /// The catalog `/OpenAction`, once the document has opened.
    Open,
    /// `/AA /WS`, before the document is saved.
    WillSave,
    /// `/AA /WP`, before the document is printed.
    WillPrint,
}

/// Most actions read for one document trigger, along its `/Next` chain. A chain can be cyclic
/// or arbitrarily long; the rest are ignored.
const MAX_CHAINED_ACTIONS: usize = 256;

/// The JavaScript of the catalog actions for `trigger`, in the order a viewer runs them: the
/// action, then its `/Next` actions depth first (§12.6.2). Actions of other types (a `/GoTo`
/// open action, say) are skipped; their `/Next` chains are still followed. Bounded: each object
/// is read once and at most [`MAX_CHAINED_ACTIONS`] actions are visited.
pub fn document_action_scripts(doc: &Document, trigger: DocumentTrigger) -> Vec<String> {
    let first = (|| {
        let catalog = doc.get(doc.root()?);
        let dict = catalog.as_dict()?;
        let key = match trigger {
            DocumentTrigger::Open => return dict.get(b"OpenAction").cloned(),
            DocumentTrigger::WillSave => b"WS",
            DocumentTrigger::WillPrint => b"WP",
        };
        let raw = dict.get(b"AA")?;
        let resolved = raw.as_ref().map(|_| doc.resolve(raw));
        resolved.as_deref().unwrap_or(raw).as_dict()?.get(key).cloned()
    })();
    chained_scripts(doc, first)
}

/// The JavaScript of action `first` and of the actions chained after it, in the order they run:
/// the action, then its `/Next` actions depth first (ISO 32000-2 §12.6.2). Actions of other
/// types are skipped; their `/Next` chains are still followed. Bounded: each object is read
/// once and at most [`MAX_CHAINED_ACTIONS`] actions are visited.
pub(crate) fn chained_scripts(doc: &Document, first: Option<Object>) -> Vec<String> {
    let mut budget = crate::script_budget();
    ActionCursor::new(doc, first, MAX_CHAINED_ACTIONS, false)
        .filter_map(|action| {
            let dict = action.as_dict().filter(|dict| dict.name(b"S") == Some(b"JavaScript"))?;
            crate::read::script_of_dict(doc, dict, &mut budget)
        })
        .collect()
}

/// One cursor per open action array. An array in a document can have far more entries than
/// the traversal budget; none of its later actions need to be cloned or queued up front.
pub(crate) struct ActionCursor<'a> {
    doc: &'a Document,
    next: Option<Object>,
    arrays: Vec<(std::sync::Arc<Object>, usize)>,
    seen: HashSet<ObjRef>,
    limit: usize,
    distinguish_generation: bool,
}

impl<'a> ActionCursor<'a> {
    pub(crate) fn new(doc: &'a Document, first: Option<Object>, limit: usize, distinguish_generation: bool) -> Self {
        Self { doc, next: first, arrays: Vec::new(), seen: HashSet::new(), limit, distinguish_generation }
    }

    fn identity(&self, reference: ObjRef) -> ObjRef {
        if self.distinguish_generation { reference } else { ObjRef::new(reference.num, 0) }
    }

    pub(crate) fn exclude(&mut self, reference: ObjRef) {
        self.seen.insert(self.identity(reference));
    }
}

impl Iterator for ActionCursor<'_> {
    type Item = std::sync::Arc<Object>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.limit != 0 {
            let resolved = if let Some(next) = self.next.take() {
                self.limit -= 1;
                if next.as_ref().is_some_and(|reference| !self.seen.insert(self.identity(reference))) {
                    continue;
                }
                match next {
                    Object::Ref(_) => self.doc.resolve(&next),
                    direct => std::sync::Arc::new(direct),
                }
            } else {
                let (array, index) = self.arrays.last_mut()?;
                if let Some(item) = array.as_array().and_then(|array| array.get(*index)) {
                    *index += 1;
                    self.next = Some(item.clone());
                } else {
                    self.arrays.pop();
                }
                continue;
            };
            if resolved.as_array().is_some() {
                self.arrays.push((resolved, 0));
            } else if let Some(dict) = resolved.as_dict() {
                self.next = dict.get(b"Next").cloned();
                return Some(resolved);
            }
        }
        None
    }
}

/// Call `f` on the array `o` is, or refers to, read in place: resolving a direct array would
/// copy it.
fn in_array(doc: &Document, o: &Object, f: impl FnOnce(&[Object])) {
    match o {
        Object::Ref(r) => {
            if let Some(a) = doc.get(*r).as_array() {
                f(a);
            }
        }
        Object::Array(a) => f(a),
        _ => {}
    }
}

/// When a page's actions run: as it becomes the page being read, or stops being it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageEvent {
    Open,
    Close,
}

/// A script a page runs as it opens or closes, with the field whose widget carries it (`None`:
/// the page's own action, or an annotation that isn't a field's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageScript {
    pub field: Option<String>,
    pub script: String,
}

/// Most annotations of one page whose actions are read.
const MAX_PAGE_ANNOTATIONS: usize = 10_000;

/// The JavaScript page `page` (0-based) runs for `event`, in the order it runs: the page's own
/// action (`/AA /O` or `/C`), then each annotation's, in the page's `/Annots` order (`/AA /PO`
/// then `/PV` as the page opens, `/PC` then `/PI` as it closes). Other kinds of action, and
/// actions chained with `/Next`, are left out.
pub fn page_scripts(doc: &Document, page: usize, event: PageEvent) -> Vec<PageScript> {
    let Some(page) = crate::read::walk_pages(doc).nth(page).map(|page| doc.get(page)) else { return Vec::new() };
    let Some(page) = page.as_dict() else { return Vec::new() };
    let (page_key, annot_keys): (&[u8], [&[u8]; 2]) = match event {
        PageEvent::Open => (b"O", [b"PO", b"PV"]),
        PageEvent::Close => (b"C", [b"PC", b"PI"]),
    };
    let mut out = Vec::new();
    let mut budget = crate::script_budget();
    let mut read_events = |owner: &craft_pdf::cos::Dict, keys: &[&[u8]], field: &mut dyn FnMut() -> Option<String>| {
        let Some(raw) = owner.get(b"AA") else { return };
        let resolved = raw.as_ref().map(|_| doc.resolve(raw));
        let Some(actions) = resolved.as_deref().unwrap_or(raw).as_dict() else { return };
        for &key in keys {
            if let Some(script) = actions.get(key).and_then(|action| javascript(doc, action, &mut budget)) {
                out.push(PageScript { field: field(), script });
            }
        }
    };
    read_events(page, &[page_key], &mut || None);

    if let Some(annots) = page.get(b"Annots") {
        in_array(doc, annots, |annots| {
            for entry in annots.iter().take(MAX_PAGE_ANNOTATIONS) {
                let resolved = entry.as_ref().map(|_| doc.resolve(entry));
                let Some(annot) = resolved.as_deref().unwrap_or(entry).as_dict() else { continue };
                let name = std::cell::OnceCell::new();
                read_events(annot, &annot_keys, &mut || {
                    name.get_or_init(|| {
                        let reference = entry.as_ref()?;
                        (annot.name(b"Subtype") == Some(b"Widget")).then(|| crate::qualified_name(doc, reference)).flatten()
                    })
                    .clone()
                });
            }
        });
    }
    out
}

/// The script of a JavaScript action (`/S /JavaScript`); `None` for any other action.
fn javascript(doc: &Document, action: &Object, budget: &mut craft_pdf::cos::DecodeBudget) -> Option<String> {
    let resolved = action.as_ref().map(|_| doc.resolve(action));
    let dict = resolved.as_deref().unwrap_or(action).as_dict()?;
    (dict.name(b"S") == Some(b"JavaScript")).then(|| crate::read::script_of_dict(doc, dict, budget)).flatten()
}

/// Add (or replace) a document-level JavaScript named `name`.
pub fn set_document_script(doc: &mut Document, name: &str, js: Option<&str>) -> Result<(), FormError> {
    let root = doc.root().ok_or(FormError::NoForm)?;
    let catalog = doc.get(root);
    let raw_names = catalog.as_dict().and_then(|dict| dict.get(b"Names")).map(|value| doc.resolve(value));
    let mut names = raw_names.as_deref().and_then(Object::as_dict).cloned().unwrap_or_default();
    let tree = names.get(b"JavaScript").map(|value| doc.resolve(value));
    let old_tree = tree.as_deref().and_then(Object::as_dict);
    if old_tree.is_some_and(|tree| tree.contains(b"Kids")) {
        return Err(FormError::Invalid("the document's JavaScript name tree has kids; edit it with a full editor".into()));
    }
    let stored = old_tree.and_then(|tree| tree.get(b"Names")).map(|value| doc.resolve(value));
    let old = stored.as_deref().and_then(Object::as_array).map_or(&[][..], Vec::as_slice);
    let mut entries = Vec::with_capacity(old.len() / 2 + usize::from(js.is_some()));
    for [key, action] in old.as_chunks::<2>().0 {
        let sort_name = match key {
            Object::String(text) => {
                let decoded = text.to_text();
                if decoded == name {
                    continue;
                }
                decoded
            }
            Object::Ref(_) if matches!(doc.resolve(key).as_ref(), Object::String(text) if text.to_text() == name) => continue,
            _ => String::new(),
        };
        entries.push((sort_name, key.clone(), action.clone()));
    }
    if let Some(js) = js {
        let reference = doc.add(crate::javascript_dictionary(PdfString::text(js)));
        entries.push((name.to_owned(), Object::String(PdfString::text(name)), Object::Ref(reference)));
    }
    entries.sort_by(|(first, ..), (second, ..)| first.cmp(second));
    let pairs = entries.into_iter().flat_map(|(_, key, action)| [key, action]).collect();
    let mut replacement = craft_pdf::cos::Dict::new();
    replacement.set(b"Names".to_vec(), Object::Array(pairs));
    names.set(b"JavaScript".to_vec(), Object::Dict(replacement));
    doc.update_dict(root, |catalog| catalog.set(b"Names".to_vec(), Object::Dict(names)))?;
    Ok(())
}

/// Field Properties ▸ Format / Validate / Calculate ▸ custom script, or Actions ▸ Mouse Up ▸
/// Run a JavaScript: set (or remove, with `None`) field `name`'s script for `event` — one of
/// `keystroke`, `format`, `validate`, `calculate` (the field's `/AA` K, F, V, C) or `mouse_up`
/// (its widgets' `/A`). Calculated fields join the calculation order (`/CO`).
pub fn set_field_script(doc: &mut Document, name: &str, event: &str, js: Option<&str>) -> Result<(), FormError> {
    let all = fields(doc);
    let f = all.iter().find(|f| f.name == name).ok_or_else(|| FormError::NoSuchField(name.into()))?;
    set_script_of(doc, f, event, js)
}

/// [`set_field_script`] for the field `f` itself, which may share its name with another.
fn set_script_of(doc: &mut Document, field: &Field, event: &str, js: Option<&str>) -> Result<(), FormError> {
    let key = match event {
        "keystroke" => b"K",
        "format" => b"F",
        "validate" => b"V",
        "calculate" => b"C",
        "mouse_up" => return set_mouse_script(doc, field, js),
        other => return Err(FormError::Invalid(format!("unknown field event {other:?} (keystroke, format, validate, calculate, mouse_up)"))),
    };
    write_field_script(doc, field.obj, key, js)
}

fn write_field_script(doc: &mut Document, field: ObjRef, key: &[u8], source: Option<&str>) -> Result<(), FormError> {
    let replacement = source.map(|source| javascript_action(doc, source));
    assign_additional_action(doc, field, key, replacement)?;
    if key == b"C" {
        crate::calc_order::keep_listed(doc, field, source.is_some())?;
    }
    Ok(())
}

fn javascript_action(doc: &mut Document, source: &str) -> Object {
    Object::Ref(doc.add(crate::javascript_dictionary(PdfString::text(source))))
}

fn set_mouse_script(doc: &mut Document, field: &Field, source: Option<&str>) -> Result<(), FormError> {
    for widget in &field.widgets {
        let replacement = source.map(|source| javascript_action(doc, source));
        doc.update_dict(widget.obj, |dict| set_action_entry(dict, b"A", replacement))?;
    }
    Ok(())
}

fn assign_additional_action(doc: &mut Document, owner: ObjRef, key: &[u8], replacement: Option<Object>) -> Result<(), FormError> {
    let owner_dict = doc.get(owner);
    let original = owner_dict.as_dict().and_then(|dict| dict.get(b"AA")).map(|raw| doc.resolve(raw));
    let mut entries = original.as_deref().and_then(Object::as_dict).cloned().unwrap_or_default();
    set_action_entry(&mut entries, key, replacement);
    let replacement = (!entries.is_empty()).then_some(Object::Dict(entries));
    doc.update_dict(owner, |dict| set_action_entry(dict, b"AA", replacement))?;
    Ok(())
}

fn set_action_entry(dict: &mut craft_pdf::cos::Dict, key: &[u8], value: Option<Object>) {
    if let Some(value) = value {
        dict.set(key.to_vec(), value);
    } else {
        dict.remove(key);
    }
}
