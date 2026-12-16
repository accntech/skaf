//! Field Properties ▸ Actions: what a field does on each trigger (§12.6.3, Table 197: the
//! widget's `/A` for Mouse Up and its `/AA` D, E, X, Fo, Bl for the others).

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};

use crate::{FormError, fields};

/// The Actions tab's triggers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trigger {
    MouseUp,
    MouseDown,
    MouseEnter,
    MouseExit,
    OnFocus,
    OnBlur,
}

struct TriggerInfo {
    label: &'static str,
    id: &'static str,
    additional_key: Option<&'static [u8]>,
}

const TRIGGER_INFO: [TriggerInfo; 6] = [
    TriggerInfo { label: "Mouse Up", id: "mouse_up", additional_key: None },
    TriggerInfo { label: "Mouse Down", id: "mouse_down", additional_key: Some(b"D") },
    TriggerInfo { label: "Mouse Enter", id: "mouse_enter", additional_key: Some(b"E") },
    TriggerInfo { label: "Mouse Exit", id: "mouse_exit", additional_key: Some(b"X") },
    TriggerInfo { label: "On Focus", id: "on_focus", additional_key: Some(b"Fo") },
    TriggerInfo { label: "On Blur", id: "on_blur", additional_key: Some(b"Bl") },
];

impl Trigger {
    pub const ALL: [Trigger; 6] = [Trigger::MouseUp, Trigger::MouseDown, Trigger::MouseEnter, Trigger::MouseExit, Trigger::OnFocus, Trigger::OnBlur];

    pub fn label(self) -> &'static str {
        TRIGGER_INFO[self as usize].label
    }

    /// Snake-case id (agents).
    pub fn id(self) -> &'static str {
        TRIGGER_INFO[self as usize].id
    }

    pub fn from_id(id: &str) -> Option<Trigger> {
        let index = TRIGGER_INFO.iter().position(|trigger| trigger.id == id)?;
        Self::ALL.get(index).copied()
    }

    /// The `/AA` key (`None`: Mouse Up lives in `/A`).
    fn key(self) -> Option<&'static [u8]> {
        TRIGGER_INFO[self as usize].additional_key
    }
}

/// The Actions tab's "Select Action" choices.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldAction {
    /// Run a JavaScript.
    JavaScript(String),
    /// Open a web link.
    Uri(String),
    /// Reset a form: the listed fields, or every field when empty.
    Reset(Vec<String>),
    /// Execute a menu item (a named action: Print, NextPage, PrevPage, FirstPage, LastPage).
    Named(String),
    /// Go to a page view (0-based page).
    GoTo(usize),
    /// Show/hide a field.
    ShowHide { fields: Vec<String>, hide: bool },
    /// Submit a form.
    Submit(String),
    /// An action of another type, kept as it is.
    Other(String),
}

impl FieldAction {
    /// How the Actions tab lists it.
    pub fn describe(&self) -> String {
        let (label, detail) = match self {
            Self::JavaScript(_) => return "Run a JavaScript".to_owned(),
            Self::Uri(address) => ("Open a web link", address.as_str()),
            Self::Reset(fields) => return describe_fields("Reset a form", fields, false),
            Self::Named(item) => ("Execute a menu item", item.as_str()),
            Self::GoTo(page) => return format!("Go to a page view: page {}", page.saturating_add(1)),
            Self::ShowHide { fields, hide } => return describe_fields(if *hide { "Hide a field" } else { "Show a field" }, fields, true),
            Self::Submit(address) => ("Submit a form", address.as_str()),
            Self::Other(label) => return label.clone(),
        };
        format!("{label}: {detail}")
    }
}

fn describe_fields(label: &str, fields: &[String], show_empty: bool) -> String {
    let mut title = label.to_owned();
    if show_empty || !fields.is_empty() {
        title.push_str(": ");
    }
    for (index, field) in fields.iter().enumerate() {
        if index != 0 {
            title.push_str(", ");
        }
        title.push_str(field);
    }
    title
}

fn read<'a>(doc: &Document, o: &Object, pages: &mut impl FnMut() -> &'a [ObjRef], scripts: &mut craft_pdf::cos::DecodeBudget) -> Option<FieldAction> {
    let a = doc.resolve(o);
    let d = a.as_dict()?;
    Some(match d.name(b"S")? {
        b"JavaScript" => FieldAction::JavaScript(crate::script(doc, o, scripts).unwrap_or_default()),
        b"URI" => FieldAction::Uri(d.get(b"URI").and_then(|u| doc.resolve(u).as_string().map(|s| s.to_text())).unwrap_or_default()),
        b"ResetForm" => FieldAction::Reset(d.get(b"Fields").map(|f| crate::read::action_fields(doc, f)).unwrap_or_default()),
        b"Named" => FieldAction::Named(d.name(b"N").map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default()),
        b"GoTo" => {
            let dest = d.get(b"D").map(|x| doc.resolve(x))?;
            let target = dest.as_array()?.first()?.as_ref()?;
            FieldAction::GoTo(pages().iter().position(|p| *p == target)?)
        }
        b"Hide" => FieldAction::ShowHide {
            fields: d.get(b"T").map(|t| crate::read::action_fields(doc, t)).unwrap_or_default(),
            hide: !d.get(b"H").is_some_and(|h| matches!(&*doc.resolve(h), Object::Bool(false))),
        },
        b"SubmitForm" => FieldAction::Submit(
            d.get(b"F")
                .map(|f| doc.resolve(f))
                .and_then(|f| {
                    f.as_string()
                        .map(|s| s.to_text())
                        .or_else(|| f.as_dict().and_then(|fd| fd.get(b"F")).and_then(|x| doc.resolve(x).as_string().map(|s| s.to_text())))
                })
                .unwrap_or_default(),
        ),
        other => FieldAction::Other(String::from_utf8_lossy(other).into_owned()),
    })
}

/// The JavaScript widget annotation `widget` runs for `trigger` (ISO 32000-2 Table 197: `/A`
/// or `/AA /U` for Mouse Up, the other `/AA` entries for the rest): that action's, when it is a
/// JavaScript action, then those of the actions chained after it with `/Next`, in the order
/// they run (bounded as [`crate::document_action_scripts`] is). Reads only the widget's own
/// dictionary, so a pointer moving over a large form costs nothing per field.
pub fn widget_scripts(doc: &Document, widget: craft_pdf::cos::ObjRef, trigger: Trigger) -> Vec<String> {
    let object = doc.get(widget);
    let Some(dict) = object.as_dict() else { return Vec::new() };
    let extra = extra_actions(doc, dict);
    crate::scripting::chained_scripts(doc, trigger_action(dict, extra.as_deref(), trigger).cloned())
}

fn extra_actions(doc: &Document, widget: &Dict) -> Option<std::sync::Arc<Object>> {
    widget.get(b"AA").map(|value| doc.resolve(value))
}

fn trigger_action<'a>(widget: &'a Dict, extra: Option<&'a Object>, trigger: Trigger) -> Option<&'a Object> {
    let key = trigger.key().unwrap_or(b"U");
    let extra = || extra.and_then(Object::as_dict).and_then(|dict| dict.get(key));
    if trigger == Trigger::MouseUp { widget.get(b"A").or_else(extra) } else { extra() }
}

fn first_widget(doc: &Document, name: &str) -> Result<Option<ObjRef>, FormError> {
    let field = fields(doc).into_iter().find(|field| field.name == name).ok_or_else(|| FormError::NoSuchField(name.to_owned()))?;
    Ok(field.widgets.first().map(|widget| widget.obj))
}

/// The actions of field `name` (its first widget), by trigger, in the tab's order.
pub fn field_actions(doc: &Document, name: &str) -> Result<Vec<(Trigger, FieldAction)>, FormError> {
    let Some(widget) = first_widget(doc, name)? else { return Ok(Vec::new()) };
    let object = doc.get(widget);
    let Some(dict) = object.as_dict() else { return Ok(Vec::new()) };
    let extra = extra_actions(doc, dict);
    let pages = std::cell::OnceCell::new();
    let mut budget = crate::script_budget();
    let mut out = Vec::with_capacity(Trigger::ALL.len());
    for trigger in Trigger::ALL {
        if let Some(action) = trigger_action(dict, extra.as_deref(), trigger)
            && let Some(value) = read(doc, action, &mut || pages.get_or_init(|| crate::page_refs(doc)).as_slice(), &mut budget)
        {
            out.push((trigger, value));
        }
    }
    Ok(out)
}

/// Most chained actions walked per trigger.
const MAX_CHAIN: usize = 1000;

/// Count actions after the main action, once per indirect object.
fn chained(doc: &Document, action: &Object) -> usize {
    let root = doc.resolve(action);
    let Some(next) = root.as_dict().and_then(|dict| dict.get(b"Next")) else { return 0 };
    let mut cursor = crate::scripting::ActionCursor::new(doc, Some(next.clone()), MAX_CHAIN * 64, true);
    if let Some(reference) = action.as_ref() {
        cursor.exclude(reference);
    }
    cursor.take(MAX_CHAIN).count()
}

/// For each trigger of field `name` (its first widget) whose action has others chained after it,
/// how many there are.
pub fn field_action_chains(doc: &Document, name: &str) -> Result<Vec<(Trigger, usize)>, FormError> {
    let Some(widget) = first_widget(doc, name)? else { return Ok(Vec::new()) };
    let object = doc.get(widget);
    let Some(dict) = object.as_dict() else { return Ok(Vec::new()) };
    let extra = extra_actions(doc, dict);
    Ok(Trigger::ALL
        .into_iter()
        .filter_map(|trigger| {
            let value = trigger_action(dict, extra.as_deref(), trigger)?;
            let count = chained(doc, value);
            (count != 0).then_some((trigger, count))
        })
        .collect())
}

fn write(doc: &mut Document, action: &FieldAction, pages: &[craft_pdf::cos::ObjRef]) -> Result<Option<Object>, FormError> {
    let field_names = |fields: &[String]| Object::Array(fields.iter().map(|field| Object::String(PdfString::text(field))).collect());
    let literal = |url: &str| PdfString::literal(url.as_bytes().to_vec());
    let (kind, first, second) = match action {
        FieldAction::JavaScript(js) => ("JavaScript", Some((b"JS".as_slice(), Object::String(PdfString::text(js)))), None),
        FieldAction::Uri(url) => ("URI", Some((b"URI".as_slice(), Object::String(literal(url)))), None),
        FieldAction::Reset(fields) => ("ResetForm", (!fields.is_empty()).then(|| (b"Fields".as_slice(), field_names(fields))), None),
        FieldAction::Named(name) => ("Named", Some((b"N".as_slice(), Object::name(name))), None),
        FieldAction::GoTo(index) => {
            let page = pages.get(*index).ok_or_else(|| FormError::Invalid(format!("the document has no page {}", index.saturating_add(1))))?;
            let dest = Object::Array(vec![Object::Ref(*page), Object::name("Fit")]);
            ("GoTo", Some((b"D".as_slice(), dest)), None)
        }
        FieldAction::ShowHide { fields, hide } => {
            ("Hide", Some((b"T".as_slice(), field_names(fields))), Some((b"H".as_slice(), Object::Bool(*hide))))
        }
        FieldAction::Submit(url) => {
            let mut file = Dict::new();
            file.set(b"FS".to_vec(), Object::name("URL"));
            file.set(b"F".to_vec(), literal(url));
            // ExportFormat (bit 3) selects HTML form data.
            ("SubmitForm", Some((b"F".as_slice(), Object::Dict(file))), Some((b"Flags".as_slice(), Object::Int(4))))
        }
        FieldAction::Other(_) => return Ok(None),
    };
    let mut action = Dict::new();
    action.set(b"Type".to_vec(), Object::name("Action"));
    action.set(b"S".to_vec(), Object::name(kind));
    for (key, value) in [first, second].into_iter().flatten() {
        action.set(key.to_vec(), value);
    }
    Ok(Some(Object::Ref(doc.add(Object::Dict(action)))))
}

/// Rewrite one trigger of a widget to `new` (`None` clears it), given the `old` value read from
/// the widget. `aa` and `a_entry` are the widget's `/AA` dict and `/A` entry, updated in place.
struct TriggerUpdate<'a> {
    trigger: Trigger,
    replacement: Option<&'a FieldAction>,
    previous: Option<Object>,
}

fn replace_trigger(
    doc: &mut Document,
    pages: &[craft_pdf::cos::ObjRef],
    scripts: &mut craft_pdf::cos::DecodeBudget,
    update: TriggerUpdate<'_>,
    aa: &mut Dict,
    a_entry: &mut Option<Object>,
) -> Result<(), FormError> {
    let TriggerUpdate { trigger: t, replacement: new, previous: old } = update;
    let old_action = old.as_ref().and_then(|o| read(doc, o, &mut || pages, scripts));
    if new.is_some() && new == old_action.as_ref() {
        return Ok(());
    }
    // The list shows a trigger's first action: replacing it keeps the ones chained after it.
    let next = new.and(old).and_then(|o| doc.resolve(&o).as_dict().and_then(|d| d.get(b"Next").cloned()));
    let obj = match new {
        Some(a) => write(doc, a, pages)?,
        None => None,
    };
    if let (Some(Object::Ref(r)), Some(next)) = (&obj, next) {
        doc.update_dict(*r, |d| d.set(b"Next".to_vec(), next))?;
    }
    match t.key() {
        None => {
            *a_entry = obj;
            aa.remove(b"U");
        }
        Some(k) => match obj {
            Some(o) => aa.set(k.to_vec(), o),
            None => {
                aa.remove(k);
            }
        },
    }
    Ok(())
}

/// Replace field `name`'s actions (on every widget) with `actions`; triggers not listed lose
/// theirs. `Other` actions, and actions that read the same as before, are left as they are (with
/// their chain and the keys this module doesn't read); a replaced action keeps its chain.
pub fn set_field_actions(doc: &mut Document, name: &str, actions: &[(Trigger, FieldAction)]) -> Result<(), FormError> {
    let field = fields(doc).into_iter().find(|field| field.name == name).ok_or_else(|| FormError::NoSuchField(name.into()))?;
    let plan = Trigger::ALL.map(|trigger| {
        let action = actions.iter().find_map(|(entry, action)| (*entry == trigger).then_some(action));
        (trigger, action)
    });
    let pages = crate::page_refs(doc);
    let mut budget = crate::script_budget();
    for widget in field.widgets {
        let object = doc.get(widget.obj);
        let original = object.as_dict();
        let extra = original.and_then(|dict| extra_actions(doc, dict));
        let mut actions = extra.as_deref().and_then(Object::as_dict).cloned().unwrap_or_default();
        let mut primary = original.and_then(|dict| dict.get(b"A")).cloned();
        for (trigger, replacement) in plan {
            if matches!(replacement, Some(FieldAction::Other(_))) {
                continue;
            }
            let previous = original.and_then(|dict| trigger_action(dict, extra.as_deref(), trigger)).cloned();
            let update = TriggerUpdate { trigger, replacement, previous };
            replace_trigger(doc, &pages, &mut budget, update, &mut actions, &mut primary)?;
        }
        let extra = (!actions.is_empty()).then_some(Object::Dict(actions));
        doc.update_dict(widget.obj, |dict| {
            for (key, replacement) in [(b"A".as_slice(), primary), (b"AA".as_slice(), extra)] {
                if let Some(replacement) = replacement {
                    dict.set(key.to_vec(), replacement);
                } else {
                    dict.remove(key);
                }
            }
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_and_hide_actions_resolve_hierarchical_widget_and_indirect_field_targets() {
        let mut doc = Document::new_empty();
        let rect = || Object::Array(vec![0.into(), 0.into(), 50.into(), 20.into()]);

        // 1. Hierarchical child field `address.city` (merged field + widget).
        let address = doc.add(Object::Null);
        let mut city = Dict::new();
        city.set(b"Parent".to_vec(), Object::Ref(address));
        city.set(b"FT".to_vec(), Object::name("Tx"));
        city.set(b"T".to_vec(), PdfString::text("city"));
        city.set(b"Subtype".to_vec(), Object::name("Widget"));
        city.set(b"Rect".to_vec(), rect());
        let city = doc.add(Object::Dict(city));
        let mut addr_dict = Dict::new();
        addr_dict.set(b"T".to_vec(), PdfString::text("address"));
        addr_dict.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(city)]));
        doc.set(address, Object::Dict(addr_dict));

        // 2. Separated field `phone` whose widget dictionary has `/Parent` instead of `/T`.
        let phone = doc.add(Object::Null);
        let mut phone_widget = Dict::new();
        phone_widget.set(b"Subtype".to_vec(), Object::name("Widget"));
        phone_widget.set(b"Parent".to_vec(), Object::Ref(phone));
        phone_widget.set(b"Rect".to_vec(), rect());
        let phone_widget = doc.add(Object::Dict(phone_widget));
        let mut phone_dict = Dict::new();
        phone_dict.set(b"FT".to_vec(), Object::name("Tx"));
        phone_dict.set(b"T".to_vec(), PdfString::text("phone"));
        phone_dict.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(phone_widget)]));
        doc.set(phone, Object::Dict(phone_dict));

        // 3. Indirect string target `"email"`.
        let email_str = doc.add(Object::String(PdfString::text("email")));
        let targets = Object::Array(vec![Object::Ref(city), Object::Ref(phone_widget), Object::Ref(email_str)]);

        let mut reset_action = Dict::new();
        reset_action.set(b"S".to_vec(), Object::name("ResetForm"));
        reset_action.set(b"Fields".to_vec(), targets.clone());
        let reset_action = doc.add(Object::Dict(reset_action));

        let indirect_false = doc.add(Object::Bool(false));
        let mut hide_action = Dict::new();
        hide_action.set(b"S".to_vec(), Object::name("Hide"));
        hide_action.set(b"T".to_vec(), targets);
        hide_action.set(b"H".to_vec(), Object::Ref(indirect_false));
        let hide_action = doc.add(Object::Dict(hide_action));

        let mut aa = Dict::new();
        aa.set(b"D".to_vec(), Object::Ref(hide_action));
        let mut btn = Dict::new();
        btn.set(b"FT".to_vec(), Object::name("Btn"));
        btn.set(b"Ff".to_vec(), Object::Int(1 << 16));
        btn.set(b"T".to_vec(), PdfString::text("btn"));
        btn.set(b"Subtype".to_vec(), Object::name("Widget"));
        btn.set(b"Rect".to_vec(), rect());
        btn.set(b"A".to_vec(), Object::Ref(reset_action));
        btn.set(b"AA".to_vec(), Object::Dict(aa));
        let btn = doc.add(Object::Dict(btn));

        let root = doc.root().unwrap();
        let pages_ref = doc.get(root).as_dict().and_then(|d| d.reference(b"Pages")).unwrap();
        let mut page_dict = Dict::new();
        page_dict.set(b"Type".to_vec(), Object::name("Page"));
        page_dict.set(b"Parent".to_vec(), Object::Ref(pages_ref));
        page_dict.set(b"MediaBox".to_vec(), Object::Array(vec![0.into(), 0.into(), 600.into(), 800.into()]));
        page_dict.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(city), Object::Ref(phone_widget), Object::Ref(btn)]));
        let page = doc.add(Object::Dict(page_dict));
        doc.update_dict(pages_ref, |p| {
            p.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
            p.set(b"Count".to_vec(), Object::Int(1));
        })
        .unwrap();
        let mut form = Dict::new();
        form.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(address), Object::Ref(phone), Object::Ref(btn)]));
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(form))).unwrap();

        let expected = vec!["address.city".to_string(), "phone".to_string(), "email".to_string()];
        let btn_field = fields(&doc).into_iter().find(|f| f.name == "btn").unwrap();
        assert_eq!(btn_field.button, Some(crate::af::ButtonAction::Reset { fields: expected.clone(), exclude: false }));

        let acts = field_actions(&doc, "btn").unwrap();
        assert_eq!(
            acts,
            vec![
                (Trigger::MouseUp, FieldAction::Reset(expected.clone())),
                (Trigger::MouseDown, FieldAction::ShowHide { fields: expected, hide: false }),
            ]
        );
    }
}
