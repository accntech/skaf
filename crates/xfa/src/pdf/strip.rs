use super::{
    CLICK_KEY, DATE_KEY, Dict, Document, GROUPS, IMAGE_FIELD_KEY, LAYOUT_KEY, NODE_KEY, ObjRef, Object, PdfString, RELEVANT_KEY, SOM_KEY, XfaError,
    js_action,
};

/// What laying a form out says when it took the usage rights off (see [`drop_usage_rights`]).
pub(crate) const USAGE_RIGHTS_REMOVED: &str =
    "the form's usage rights were removed: laying it out voids them, and a form with void usage rights can open with every field locked";

/// The screen-only and print-only groups an earlier layout of the form made ([`RELEVANT_KEY`]),
/// found among the document's optional content groups.
pub(super) fn earlier_groups(doc: &Document, catalog: &Dict) -> [Option<ObjRef>; 2] {
    let mut found = [None; 2];
    let Some(props) = catalog.get(b"OCProperties").map(|p| doc.resolve(p)) else { return found };
    let Some(groups) = props.as_dict().and_then(|d| d.get(b"OCGs")).map(|o| doc.resolve(o)) else { return found };
    let refs = groups.as_array().into_iter().flatten().filter_map(Object::as_ref).take(MAX_GROUPS_SEARCHED);
    for id in refs {
        let group = doc.get(id);
        let Some(label) = group.as_dict().and_then(|d| d.name(RELEVANT_KEY)) else { continue };
        if let Some(i) = GROUPS.iter().position(|(name, ..)| name.as_bytes() == label) {
            found[i].get_or_insert(id);
            if found.iter().all(Option::is_some) {
                break;
            }
        }
    }
    found
}

/// Most optional content groups looked at for an earlier layout's.
const MAX_GROUPS_SEARCHED: usize = 10_000;

/// What [`strip`] took out, for the user to be told (the packets held more than the fields).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stripped {
    /// The packets removed, by name (`template`, `datasets`, `config`, `signature`, …).
    pub packets: Vec<String>,
    /// Data values in the datasets no field held (what the form's data had that its fields
    /// didn't show); `None` when the template could not be read to tell.
    pub unbound_data: Option<usize>,
    /// Buttons whose click ran an XFA script, and image fields: they do nothing from now on.
    pub script_buttons: usize,
    pub image_fields: usize,
    /// What the layout left out (pictures, rows past the cap), now for good.
    pub layout_warnings: Vec<String>,
    /// Reader usage rights (`/Perms /UR3`) were removed: changing the form voids them anyway.
    pub usage_rights: bool,
    /// Private keys removed from field dictionaries (`/PCSom`, `/PCXfaClick`, …).
    pub field_keys: usize,
    /// Date fields now holding and typed in the pattern they show ([`static_date`]).
    pub date_fields: usize,
    /// Time fields now holding and typed in the pattern they show ([`static_date`]).
    pub time_fields: usize,
}

impl Stripped {
    /// What was dropped, as lines for the user (empty when nothing worth saying).
    pub fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.packets.is_empty() {
            notes.push(format!("The XFA was taken out of the form: its {} packet(s) are gone from the saved file", self.packets.join(", ")));
        }
        match self.unbound_data {
            Some(0) => {}
            Some(n) => notes.push(format!("{n} value(s) the form's XFA data held that no field showed are gone with it")),
            None => notes.push("The template could not be read, so data the fields didn't show may be gone with the XFA".into()),
        }
        if self.script_buttons != 0 || self.image_fields != 0 {
            notes.push(format!("{} button(s) that ran XFA scripts and {} image field(s) do nothing now", self.script_buttons, self.image_fields));
        }
        notes.extend(self.layout_warnings.iter().map(|w| format!("Kept as laid out: {w}")));
        if self.usage_rights {
            notes.push("Adobe Reader extended features were removed (changing the form voids them)".into());
        }
        for (count, kind, article) in [(self.date_fields, "date", "a date"), (self.time_fields, "time", "a time")] {
            if count != 0 {
                notes.push(format!("{count} {kind} field(s) now hold and take their {kind}s as they show them: a static form can't keep {article} one way and show it another"));
            }
        }
        notes
    }
}

/// What a document's XFA entry says, from its dictionaries alone (no packet decoded).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XfaShape {
    /// `/NeedsRendering true`: the form expects to be laid out from the template.
    pub needs_rendering: bool,
    /// The AcroForm has fields of its own.
    pub has_fields: bool,
    /// Baya PDF laid the form out (the layout mark is there).
    pub laid_out: bool,
}

impl XfaShape {
    /// Whether taking the XFA out leaves a form every viewer shows: the pages Baya PDF laid out
    /// (with their fields), or a static form's own pages and fields. A dynamic form that was
    /// never laid out has only placeholder pages: stripping it would leave nothing.
    pub fn strippable(self) -> bool {
        self.laid_out || (!self.needs_rendering && self.has_fields)
    }
}

/// The document's XFA entry, if any, without decoding a packet.
pub fn xfa_shape(doc: &Document) -> Option<XfaShape> {
    let object = doc.get(doc.root()?);
    let catalog = object.as_dict()?;
    let acro = doc.resolve(catalog.get(b"AcroForm")?);
    let dict = acro.as_dict()?.get(b"XFA").and_then(|_| acro.as_dict())?;
    let needs_rendering =
        [catalog, dict].into_iter().filter_map(|d| d.get(b"NeedsRendering")).any(|flag| matches!(doc.resolve(flag).as_ref(), Object::Bool(true)));
    let fields = dict.get(b"Fields").map(|v| doc.resolve(v));
    Some(XfaShape {
        needs_rendering,
        has_fields: fields.as_deref().and_then(Object::as_array).is_some_and(|a| !a.is_empty()),
        laid_out: dict.contains(LAYOUT_KEY),
    })
}

/// A field's values to write: the key (`/V` or `/DV`) and its new text.
type NewValues = Vec<(&'static [u8], String)>;

/// A date or time field Baya PDF laid out, made one a static form keeps working in other viewers. The
/// layout keeps its value as an ISO date (or as typed), types it in its edit pattern (`/AA /K`)
/// and shows it in its display pattern (`/AA /F`). A static form can do neither: another viewer
/// checks typing against the keystroke pattern but reads the value again in the format's, so
/// only dates that read both ways pass, and those show misread. So its keystroke takes the
/// format's pattern, and its value and default value, when they read as dates in the edit
/// pattern or as ISO dates, are written in it. A time field's the same, its value read in the
/// edit pattern or canonically (`HH:MM:SS`). The new `/AA` and values, or `None` when nothing
/// changes, and whether it is a time field.
fn action_pattern(doc: &Document, actions: &Dict, key: &[u8], function: &str) -> Option<String> {
    let action = doc.resolve(actions.get(key)?);
    let js = doc.resolve(action.as_dict()?.get(b"JS")?).as_string()?.to_text();
    let source = js.trim().strip_prefix(function)?.trim_start().strip_prefix("(\"")?;
    let mut chars = source.chars();
    let mut pattern = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                let tail = chars.as_str().trim_start().strip_prefix(')')?.trim();
                return (tail.is_empty() || tail == ";").then_some(pattern);
            }
            '\\' => match chars.next()? {
                q @ ('"' | '\\') => pattern.push(q),
                'u' => {
                    let mut scalar = 0;
                    for _ in 0..4 {
                        scalar = scalar * 16 + chars.next()?.to_digit(16)?;
                    }
                    pattern.push(char::from_u32(scalar)?);
                }
                _ => return None,
            },
            '\r' | '\n' => return None,
            other => pattern.push(other),
        }
    }
    None
}

fn static_date(doc: &Document, d: &Dict) -> Option<(Dict, NewValues, bool)> {
    let resolved = doc.resolve(d.get(b"AA")?);
    let actions = resolved.as_dict()?;
    let (key_call, shown, typed, time) = [("AFTime_FormatEx", "AFTime_KeystrokeEx", true), ("AFDate_FormatEx", "AFDate_KeystrokeEx", false)]
        .into_iter()
        .find_map(|(format, key, time)| Some((key, action_pattern(doc, actions, b"F", format)?, action_pattern(doc, actions, b"K", key)?, time)))?;
    let mut values = Vec::new();
    for key in [b"V".as_slice(), b"DV"] {
        let Some(value) = d.get(key).and_then(|v| doc.resolve(v).as_string().map(|s| s.to_text())) else { continue };
        let replacement = if time {
            if crate::data::time_pattern_is_ambiguous(&value, &typed) {
                return None;
            }
            let iso = crate::data::pattern_to_canonical(&value, &typed);
            crate::data::canonical_to_pattern(iso.as_deref().unwrap_or(&value), &shown)
        } else {
            let Some(iso) = [typed.as_str(), "yyyy-mm-dd", "yyyymmdd"].into_iter().find_map(|p| crate::data::pattern_to_iso(&value, p)) else {
                continue;
            };
            crate::data::iso_to_pattern(&iso, &shown)
        };
        if replacement != value {
            values.push((key, replacement));
        }
    }
    if values.is_empty() && typed == shown {
        return None;
    }
    let mut updated = actions.clone();
    if typed != shown {
        updated.set(b"K".to_vec(), js_action(&format!("{key_call}({});", super::js_string(&shown))));
    }
    Some((updated, values, time))
}

/// Most field dictionaries walked for their private keys.
const MAX_STRIP_FIELDS: usize = 1_000_000;

fn form_to_strip(doc: &Document) -> Option<(ObjRef, Dict, Object, Dict, Object)> {
    let root = doc.root()?;
    let catalog = doc.get(root);
    let catalog = catalog.as_dict()?;
    let form = catalog.get(b"AcroForm")?;
    let resolved = doc.resolve(form);
    let contents = resolved.as_dict()?;
    if !contents.contains(b"XFA") {
        return None;
    }
    let mut acro = contents.clone();
    let xfa = acro.remove(b"XFA")?;
    Some((root, catalog.clone(), form.clone(), acro, xfa))
}

fn envelope_names(bytes: &[u8]) -> Option<Vec<String>> {
    let (xml, _) = crate::packets::decode(bytes)?;
    if crate::xml_nesting_depth(&xml) > crate::MAX_XML_DEPTH {
        return None;
    }
    let policy = crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: 1_000_000 };
    let parsed = crate::xml::Document::parse_with_options(&xml, policy).ok()?;
    let top = parsed.root_element();
    let tag = top.tag_name().name();
    if tag != "xdp" {
        return Some(vec![tag.into()]);
    }
    let names: Vec<_> = top.children().filter(|child| child.is_element()).take(32).map(|child| child.tag_name().name().to_owned()).collect();
    (!names.is_empty()).then_some(names)
}

/// A form can contain either a single XDP envelope or a sequence of
/// label/stream pairs. Preserve unlabeled entries in the removal list.
fn removed_packets(doc: &Document, xfa: &Object, names: &mut Vec<String>) -> Vec<ObjRef> {
    let packet = doc.resolve(xfa);
    if let Object::Stream(data) = packet.as_ref() {
        *names = data.decoded_within(64 << 20).ok().and_then(|bytes| envelope_names(&bytes)).unwrap_or_else(|| vec![String::from("xdp")]);
        return xfa.as_ref().into_iter().collect();
    }
    let mut streams = Vec::new();
    let Some(array) = packet.as_array() else {
        return streams;
    };
    let mut items = array.iter();
    while let Some(item) = items.next() {
        let entry = match item.as_string() {
            None => item,
            Some(label) => {
                names.push(label.to_text());
                let Some(stream) = items.next() else {
                    break;
                };
                stream
            }
        };
        streams.extend(entry.as_ref());
    }
    streams
}

/// Take the XFA out of a document, leaving what every viewer shows: the pages as laid out
/// and, when the fields were kept, an ordinary AcroForm. The packets (template, data and
/// all), `/NeedsRendering`, the layout mark, the overrides and Reader usage rights go, and
/// the fields lose the private keys Baya PDF gave them. A flattened form (no fields left)
/// becomes a plain PDF; one with its fields becomes a static form that Adobe's viewers no
/// longer lay out again. What the packets held beyond the fields is counted in the report,
/// so the user can be told; the caller decides whether the form is one to strip
/// ([`XfaShape::strippable`]). A document without XFA is left as it is.
pub fn strip(doc: &mut Document) -> Result<Stripped, XfaError> {
    let Some((root, mut catalog, acro_obj, mut acro, xfa)) = form_to_strip(doc) else {
        return Ok(Stripped::default());
    };
    let mut out = Stripped {
        unbound_data: unbound_data(doc),
        layout_warnings: existing_layout(doc).map_or_else(Vec::new, |layout| layout.warnings),
        ..Stripped::default()
    };
    let streams = removed_packets(doc, &xfa, &mut out.packets);
    for key in [b"NeedsRendering".as_slice(), LAYOUT_KEY, crate::script::OVERRIDES_KEY] {
        acro.remove(key);
    }
    // The private keys on every field and widget, down the tree (each dictionary once).
    let mut seen = std::collections::HashSet::new();
    let mut waiting = Vec::new();
    let mut lists = std::collections::HashSet::new();
    let mut queue = |items: &Object, pending: &mut Vec<ObjRef>| {
        for id in items.as_array().into_iter().flatten().filter_map(Object::as_ref) {
            if seen.len() >= MAX_STRIP_FIELDS {
                return;
            }
            if seen.insert(id) {
                pending.push(id);
            }
        }
    };
    if let Some(fields) = acro.get(b"Fields") {
        queue(&doc.resolve(fields), &mut waiting);
    }
    while let Some(id) = waiting.pop() {
        let field = doc.get(id);
        let Some(dictionary) = field.as_dict() else { continue };
        if let Some(kids) = dictionary.get(b"Kids").filter(|o| o.as_ref().is_none_or(|r| lists.insert(r))) {
            queue(&doc.resolve(kids), &mut waiting);
        }
        out.script_buttons += usize::from(dictionary.contains(CLICK_KEY));
        out.image_fields += usize::from(dictionary.contains(IMAGE_FIELD_KEY));
        let date = dictionary.contains(DATE_KEY).then(|| static_date(doc, dictionary)).flatten();
        let private = [SOM_KEY, CLICK_KEY, IMAGE_FIELD_KEY, DATE_KEY, NODE_KEY, b"PCItems".as_slice()];
        if date.is_none() && !private.iter().any(|k| dictionary.contains(k)) {
            continue;
        }
        let mut revised = dictionary.clone();
        if let Some((actions, values, time)) = date {
            if time {
                out.time_fields += 1;
            } else {
                out.date_fields += 1;
            }
            revised.set(b"AA".to_vec(), Object::Dict(actions));
            for (key, value) in values {
                revised.set(key.to_vec(), Object::String(PdfString::text(&value)));
            }
        }
        for key in private {
            out.field_keys += usize::from(revised.remove(key).is_some());
        }
        doc.set(id, Object::Dict(revised));
    }
    match acro_obj.as_ref() {
        Some(r) => doc.set(r, Object::Dict(acro)),
        None => catalog.set(b"AcroForm".to_vec(), Object::Dict(acro)),
    }
    catalog.remove(b"NeedsRendering");
    // The screen-only and print-only layers stay, as the pages use them; only their key goes.
    for r in earlier_groups(doc, &catalog).into_iter().flatten() {
        doc.update_dict(r, |d| {
            d.remove(RELEVANT_KEY);
        })?;
    }
    out.usage_rights = drop_usage_rights(doc, &mut catalog);
    doc.set(root, Object::Dict(catalog));
    // The packet streams are referenced from nowhere else: freed, so an incremental save
    // doesn't carry an unreachable copy of the data.
    for r in streams {
        doc.free(r);
    }
    doc.require_full_save();
    Ok(out)
}

/// Values in the datasets that no field of the laid-out form holds (leaf text nodes whose
/// data path no field binds to). `None` when the template can't be read.
fn unbound_data(doc: &Document) -> Option<usize> {
    use crate::data::{DataNode, DataPath};
    let data = crate::script::data_of(doc)?;
    let template = crate::script::template_of(doc).ok()?;
    let bound = crate::script::fields_by_som(doc).keys().map(|key| crate::data::data_path(&template, key)).collect();
    fn leaves(parent: &DataNode, path: &mut DataPath, known: &std::collections::HashSet<DataPath>) -> usize {
        if path.len() > 64 {
            return 0;
        }
        let mut ordinals = std::collections::HashMap::<&str, usize>::new();
        let mut missing = 0;
        for child in &parent.children {
            let next = ordinals.entry(&child.name).or_default();
            path.push((child.name.clone(), *next));
            *next += 1;
            if child.children.is_empty() {
                missing += usize::from(!child.text.trim().is_empty() && !known.contains(path));
            } else {
                missing += leaves(child, path, known);
            }
            path.pop();
        }
        missing
    }
    Some(leaves(&data, &mut Vec::new(), &bound))
}

/// Take the usage rights (`/Perms /UR3`, or the older `/UR`) off a catalog, keeping the rest of
/// `/Perms` (a certification's `/DocMDP`). They are signed over the form as it was: once its
/// pages or fields change they are void, and a viewer may lock every field of a form whose
/// usage rights are void, so they go, and the caller says so. Whether there were any.
pub(super) fn drop_usage_rights(doc: &mut Document, catalog: &mut Dict) -> bool {
    let Some(original) = catalog.get(b"Perms") else { return false };
    let obj = doc.resolve(original);
    let Some(dict) = obj.as_dict().filter(|d| [b"UR".as_slice(), b"UR3"].iter().any(|key| d.contains(key))) else { return false };
    let mut kept = dict.clone();
    for key in [b"UR".as_slice(), b"UR3"] {
        kept.remove(key);
    }
    if kept.is_empty() {
        catalog.remove(b"Perms");
    } else if let Some(id) = original.as_ref() {
        doc.set(id, Object::Dict(kept));
    } else {
        catalog.set(b"Perms".to_vec(), Object::Dict(kept));
    }
    true
}

/// The layout a document already carries from an earlier pass, if any.
pub fn existing_layout(doc: &Document) -> Option<crate::Report> {
    let root = doc.get(doc.root()?);
    let acro = doc.resolve(root.as_dict()?.get(b"AcroForm")?);
    let info = doc.resolve(acro.as_dict()?.get(LAYOUT_KEY)?);
    let dict = info.as_dict()?;
    let list = dict.get(b"Warnings").map(|v| doc.resolve(v));
    let warnings =
        list.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_string).take(100).map(|text| text.to_text()).collect();
    let count = |key: &[u8], max| dict.int(key).unwrap_or_default().clamp(0, max) as usize;
    Some(crate::Report { pages: count(b"Pages", 100_000), fields: count(b"Fields", 1_000_000), template_bytes: 0, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_sharing_a_kids_array_still_lose_their_private_keys_once() {
        let mut doc = Document::new_empty();
        let mut kid = Dict::new();
        kid.set(CLICK_KEY.to_vec(), Object::Int(1));
        let kid = doc.add(Object::Dict(kid));
        let kids = doc.add(Object::Array(vec![Object::Ref(kid)]));
        let parents: Vec<Object> = (0..3)
            .map(|_| {
                let mut p = Dict::new();
                p.set(b"Kids".to_vec(), Object::Ref(kids));
                Object::Ref(doc.add(Object::Dict(p)))
            })
            .collect();
        let mut acro = Dict::new();
        acro.set(b"XFA".to_vec(), Object::Array(Vec::new()));
        acro.set(b"Fields".to_vec(), Object::Array(parents));
        let root = doc.root().unwrap();
        let mut catalog = doc.get(root).as_dict().cloned().unwrap();
        catalog.set(b"AcroForm".to_vec(), Object::Dict(acro));
        doc.set(root, Object::Dict(catalog));
        let out = strip(&mut doc).unwrap();
        assert_eq!(out.script_buttons, 1);
        assert!(!doc.get(kid).as_dict().unwrap().contains(CLICK_KEY));
    }

    #[test]
    fn static_time_conversion_preserves_ambiguous_value_and_actions() {
        let doc = Document::new_empty();
        for (value, default) in [("111", "0111"), ("0111", "111")] {
            let mut aa = Dict::new();
            aa.set(b"F".to_vec(), js_action("AFTime_FormatEx(\"h:MM tt\");"));
            aa.set(b"K".to_vec(), js_action("AFTime_KeystrokeEx(\"HM\");"));
            let mut d = Dict::new();
            d.set(b"AA".to_vec(), Object::Dict(aa));
            d.set(b"V".to_vec(), Object::String(PdfString::text(value)));
            d.set(b"DV".to_vec(), Object::String(PdfString::text(default)));
            assert!(static_date(&doc, &d).is_none(), "ambiguous value or default must preserve the entire field");
        }
    }

    #[test]
    fn static_time_conversion_keeps_adjacent_edit_components_unambiguous() {
        let doc = Document::new_empty();
        let mut aa = Dict::new();
        aa.set(b"F".to_vec(), js_action("AFTime_FormatEx(\"h:MM tt\");"));
        aa.set(b"K".to_vec(), js_action("AFTime_KeystrokeEx(\"HM\");"));
        let mut d = Dict::new();
        d.set(b"AA".to_vec(), Object::Dict(aa));
        let edit_value = crate::data::canonical_to_pattern("01:11:00", "HM");
        assert_eq!(edit_value, "0111");
        d.set(b"V".to_vec(), Object::String(PdfString::text(&edit_value)));
        let (_, values, _) = static_date(&doc, &d).expect("changes");
        assert_eq!(values, vec![(b"V".as_slice(), "1:11 AM".to_string())]);
    }

    /// #8411: a time field typed in one pattern and shown in another is made one a static form
    /// keeps: typed as it shows, its value written that way.
    #[test]
    fn a_time_field_takes_and_holds_its_time_as_it_shows_it() {
        let doc = Document::new_empty();
        let mut aa = Dict::new();
        aa.set(b"F".to_vec(), js_action("AFTime_FormatEx(\"h:MM tt\");"));
        aa.set(b"K".to_vec(), js_action("AFTime_KeystrokeEx(\"HH:MM\");"));
        let mut d = Dict::new();
        d.set(DATE_KEY.to_vec(), Object::Bool(true));
        d.set(b"AA".to_vec(), Object::Dict(aa));
        d.set(b"V".to_vec(), Object::String(PdfString::text("14:30")));
        d.set(b"DV".to_vec(), Object::String(PdfString::text("not yet")));
        let (aa, values, time) = static_date(&doc, &d).expect("changes");
        assert!(time);
        let k = aa.get(b"K").and_then(|k| k.as_dict()).and_then(|k| k.get(b"JS")).and_then(|j| j.as_string()).map(|j| j.to_text());
        assert_eq!(k.as_deref(), Some("AFTime_KeystrokeEx(\"h:MM tt\");"));
        assert_eq!(values, vec![(b"V".as_slice(), "2:30 PM".to_string())], "a time is written as shown; other text stays");
    }
}
