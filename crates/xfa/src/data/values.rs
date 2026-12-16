use super::dates::{data_date_pattern, data_to_iso, iso_to_data, iso_to_pattern, pattern_to_iso};
use super::path::{data_path, parse_datasets, som_to_path};
use super::times::{canonical_to_pattern, pattern_to_canonical, shows_data_time};
use super::{DataPath, Dict, Document, ObjRef, Object, Template};

/// What a field holds, for writing the datasets.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldData {
    Text(String),
    /// Checked or not.
    Check(bool),
    /// The selected button, if any: written from its on-state name (the data gets its item, see
    /// `radio_dataset_value`), read as the data's item, which is its export value.
    Radio(Option<String>),
    /// Nothing to write (buttons, signatures).
    None,
}

/// One field of the AcroForm, as the engine sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDatum {
    /// The terminal field dictionary (where `/PCSom` and `/PCItems` live).
    pub obj: ObjRef,
    /// The fully qualified field name (a static form's SOM path).
    pub name: String,
    pub data: FieldData,
}

pub(super) fn text_of(doc: &Document, d: &Dict, key: &[u8]) -> Option<String> {
    d.get(key).map(|o| doc.resolve(o)).and_then(|o| o.as_string().map(|s| s.to_text()))
}

/// The SOM path of a field: its `/PCSom` when Baya PDF generated it, else its name.
fn som_of(doc: &Document, f: &FieldDatum) -> String {
    doc.get(f.obj).as_dict().and_then(|d| text_of(doc, d, crate::pdf::SOM_KEY)).unwrap_or_else(|| f.name.clone())
}

/// Each button of a radio group, in `/Kids` order: its (`/PCOn` item, on-state name, `/Opt`
/// entry). A group without `/Kids` is its own one widget.
fn radio_widgets(doc: &Document, f: &FieldDatum) -> Vec<(Option<String>, Option<String>, Option<String>)> {
    let object = doc.get(f.obj);
    let Some(dict) = object.as_dict() else { return Vec::new() };
    let fallback = [Object::Ref(f.obj)];
    let kid_list = dict.get(b"Kids").map(|v| doc.resolve(v));
    let kids = kid_list.as_deref().and_then(Object::as_array).map(Vec::as_slice).unwrap_or(&fallback);
    let opt_list = dict.get(b"Opt").map(|v| doc.resolve(v));
    let opts = opt_list.as_deref().and_then(Object::as_array).filter(|opts| opts.len() == kids.len());
    kids.iter()
        .enumerate()
        .filter_map(|(at, entry)| {
            let widget = doc.resolve(entry);
            let d = widget.as_dict()?;
            let export = opts.and_then(|choices| {
                let slot = doc.resolve(&choices[at]);
                match slot.as_ref() {
                    Object::Array(pair) => doc.resolve(pair.first()?).as_string().map(|s| s.to_text()),
                    val => val.as_string().map(|s| s.to_text()),
                }
            });
            let normal = d.get(b"AP").and_then(|ap| doc.resolve(ap).as_dict()?.get(b"N").map(|n| doc.resolve(n)));
            let name = normal
                .as_deref()
                .and_then(Object::as_dict)
                .and_then(|n| n.iter().find(|(key, _)| key.as_slice() != b"Off").map(|(key, _)| name_text(key)));
            Some((text_of(doc, d, b"PCOn"), name, export))
        })
        .collect()
}

/// An on-state name's bytes in the spelling a radio group's AcroForm value has, so the two can
/// be compared: UTF-8 names read as themselves, other bytes (Shift-JIS states) and `#` are
/// written `#XX`, as in PDF name syntax. This is `baya_pdf_forms::name_text`, which this crate
/// can't depend on; the value saving gets is read through it, and the state opening returns is
/// written back through its inverse, `baya_pdf_forms::name_bytes`.
/// The engine checks that the two spell names alike (`xfa_and_forms_spell_names_alike`).
pub fn name_text(bytes: &[u8]) -> String {
    if let Ok(valid) = std::str::from_utf8(bytes) {
        return valid.replace('#', "#23");
    }
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut text = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_graphic() && byte != b'#' {
            text.push(byte as char)
        } else {
            text.push('#');
            text.push(DIGITS[(byte >> 4) as usize] as char);
            text.push(DIGITS[(byte & 15) as usize] as char);
        }
    }
    text
}

/// The datasets text for a radio group. The AcroForm value is an appearance-state name
/// (`New York` is stored as `New_York`); `/PCOn` on the selected widget is the original item.
/// Without it, a group with one `/Opt` entry per widget exports that entry: its state names may
/// be positions (`/0`, `/1`; ISO 32000-2 Table 230), and the data holds the item (`1`, `2`).
/// `sel` is the selected on-state name; with none selected the text is empty.
/// [`radio_state_for_item`] reads it back.
pub fn radio_dataset_value(doc: &Document, f: &FieldDatum, sel: &Option<String>) -> String {
    let Some(selected) = sel.as_deref().filter(|s| !matches!(*s, "" | "Off")) else { return String::new() };
    let mut by_item = None;
    for (original, state, export) in radio_widgets(doc, f) {
        if state.as_deref() == Some(selected) {
            return original.or(export).unwrap_or_else(|| selected.to_owned());
        }
        if original.as_deref() == Some(selected) && by_item.is_none() {
            by_item = original;
        }
    }
    by_item.unwrap_or_else(|| selected.to_owned())
}

/// The on-state name of the radio button whose item is `item` in the datasets, as
/// [`radio_dataset_value`] writes it: the first button whose `/PCOn`, else its `/Opt` entry,
/// else its on-state name, equals `item`. So a saved selection reopens on the same button even
/// when one button's `/PCOn` equals another's `/Opt` entry. `None` when no button writes `item`
/// (data from elsewhere); the caller then reads it as an export value or state name.
pub fn radio_state_for_item(doc: &Document, f: &FieldDatum, item: &str) -> Option<String> {
    for (raw, state, export) in radio_widgets(doc, f) {
        if let Some(label) = state
            && raw.as_deref().or(export.as_deref()).unwrap_or(&label) == item
        {
            return Some(label);
        }
    }
    None
}

/// The on and off item values of a check box (`/PCItems`), or the widget's on state.
fn items_of(doc: &Document, f: &FieldDatum) -> (String, String) {
    let object = doc.get(f.obj);
    let entries = object.as_dict().and_then(|dict| dict.get(b"PCItems")).map(|key| doc.resolve(key));
    let mut items = entries.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_string);
    let on = items.next().map_or_else(|| "1".into(), |value| value.to_text());
    let off = items.next().map(|value| value.to_text()).unwrap_or_default();
    (on, off)
}

fn action_argument(doc: &Document, actions: &Dict, key: &[u8], call: &str) -> Option<String> {
    let obj = doc.resolve(actions.get(key)?);
    let source = text_of(doc, obj.as_dict()?, b"JS")?;
    let (_, args) = source.split_once(call)?;
    let (_, quoted) = args.split_once('"')?;
    Some(quoted.split_once('"')?.0.to_owned())
}

/// The Acrobat date pattern a field's value is kept in: what its keystroke action names
/// (`AFDate_KeystrokeEx("yyyy-mm-dd")`, the edit picture's), else its format action (a field laid
/// out before the format action took the display picture names the same pattern in both).
fn date_pattern_of(doc: &Document, f: &FieldDatum) -> Option<String> {
    let field = doc.get(f.obj);
    let actions = doc.resolve(field.as_dict()?.get(b"AA")?);
    let actions = actions.as_dict()?;
    [(b"K".as_slice(), "AFDate_KeystrokeEx("), (b"F", "AFDate_FormatEx(")]
        .into_iter()
        .find_map(|(key, call)| action_argument(doc, actions, key, call))
}

/// The time patterns of a time field Baya PDF laid out (#8411): its `AFTime_KeystrokeEx`, which
/// it holds the time in, then its `AFTime_FormatEx`, which a time may also be typed in.
fn time_patterns_of(doc: &Document, f: &FieldDatum) -> Option<Vec<String>> {
    let object = doc.get(f.obj);
    let field = object.as_dict()?;
    if !field.contains(crate::DATE_KEY) {
        return None;
    }
    let aa = doc.resolve(field.get(b"AA")?);
    let actions = aa.as_dict()?;
    let patterns: Vec<_> = [(b"K".as_slice(), "AFTime_KeystrokeEx("), (b"F", "AFTime_FormatEx(")]
        .into_iter()
        .filter_map(|(key, call)| action_argument(doc, actions, key, call))
        .collect();
    (!patterns.is_empty()).then_some(patterns)
}

/// A value to write: where (the field's SOM path, and the data path it binds to) and what.
pub(super) struct Want {
    pub(super) som: String,
    pub(super) path: DataPath,
    pub(super) text: String,
    /// Create the node even for an empty value (an instance of a repeating subform).
    pub(super) ensure: bool,
}

/// `tpl`, or the document's own template when none is given (parsed once).
pub(super) fn with_template<T>(doc: &Document, tpl: Option<&Template>, f: impl FnOnce(Option<&Template>) -> T) -> T {
    let owned;
    let selected = if let Some(template) = tpl {
        Some(template)
    } else {
        owned = crate::script::template_of(doc).ok();
        owned.as_ref()
    };
    f(selected)
}

/// [`data_path`] when the template is known, else [`som_to_path`].
pub(super) fn path_of(tpl: Option<&Template>, som: &str) -> DataPath {
    match tpl {
        Some(t) => data_path(t, som),
        None => som_to_path(som),
    }
}

/// The values the datasets should hold for `fields`, by data path: dates in each field's data
/// picture (or ISO), check and radio states, choice values as saved.
pub(super) fn wanted(doc: &Document, fields: &[FieldDatum], tpl: Option<&Template>) -> Vec<Want> {
    let mut old_data = None;
    fields
        .iter()
        .filter(|f| !matches!(f.data, FieldData::None))
        .filter_map(|field| {
            let som = som_of(doc, field);
            let path = path_of(tpl, &som);
            if path.is_empty() {
                return None;
            }
            let text = match &field.data {
                FieldData::Check(checked) => {
                    let (on, off) = items_of(doc, field);
                    if *checked { on } else { off }
                }
                FieldData::Radio(selected) => radio_dataset_value(doc, field, selected),
                FieldData::Text(raw) => {
                    if let Some(patterns) = time_patterns_of(doc, field) {
                        let source = old_data.get_or_insert_with(|| crate::read_packets(doc).ok().flatten().and_then(|p| parse_datasets(&p.xdp)));
                        source
                            .as_ref()
                            .and_then(|d| d.value_at(&path))
                            .filter(|old| patterns.first().is_some_and(|p| shows_data_time(old, raw, p)))
                            .or_else(|| patterns.iter().find_map(|p| pattern_to_canonical(raw, p)))
                            .unwrap_or_else(|| raw.clone())
                    } else {
                        date_pattern_of(doc, field)
                            .and_then(|p| pattern_to_iso(raw, &p))
                            .map(|iso| iso_to_data(iso, data_date_pattern(tpl, &som).as_deref()))
                            .unwrap_or_else(|| raw.clone())
                    }
                }
                FieldData::None => return None,
            };
            Some(Want { som, path, text, ensure: false })
        })
        .collect()
}

/// The values the datasets hold for `fields`: `(field name, what it should hold)`, only for
/// fields the data mentions.
pub fn read_values(doc: &Document, fields: &[FieldDatum]) -> Vec<(String, FieldData)> {
    read_values_with(doc, None, fields)
}

/// [`read_values`] with the form's parsed template when the caller has it; `None` parses the
/// document's.
pub fn read_values_with(doc: &Document, tpl: Option<&Template>, fields: &[FieldDatum]) -> Vec<(String, FieldData)> {
    with_template(doc, tpl, |t| values_at(doc, t, fields))
}

/// The values the document's datasets hold for `fields`, read in each field's data picture and
/// shown in its own pattern; only fields the data mentions.
fn values_at(doc: &Document, tpl: Option<&Template>, fields: &[FieldDatum]) -> Vec<(String, FieldData)> {
    let dataset = crate::read_packets(doc).ok().flatten().and_then(|packet| parse_datasets(&packet.xdp));
    let Some(dataset) = dataset else { return Vec::new() };
    fields
        .iter()
        .filter_map(|field| {
            if matches!(field.data, FieldData::None) {
                return None;
            }
            let som = som_of(doc, field);
            let text = dataset.value_at(&path_of(tpl, &som))?;
            let value = match &field.data {
                FieldData::Check(_) => FieldData::Check(is_on(&text, &items_of(doc, field).0)),
                FieldData::Radio(_) => FieldData::Radio((!text.trim().is_empty()).then(|| text.trim().to_owned())),
                FieldData::Text(_) => {
                    let shown = if let Some(pattern) = time_patterns_of(doc, field).and_then(|v| v.into_iter().next()) {
                        canonical_to_pattern(&text, &pattern)
                    } else if let Some(date) = date_pattern_of(doc, field) {
                        iso_to_pattern(&data_to_iso(&text, data_date_pattern(tpl, &som).as_deref()), &date)
                    } else {
                        text
                    };
                    FieldData::Text(shown)
                }
                FieldData::None => return None,
            };
            Some((field.name.clone(), value))
        })
        .collect()
}

/// Does a data value mean "checked" for a button whose on value is `on`?
pub fn is_on(text: &str, on: &str) -> bool {
    let value = text.trim();
    value == on || on.trim().is_empty() && !["", "0", "off", "false", "no"].iter().any(|off| value.eq_ignore_ascii_case(off))
}
