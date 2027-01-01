use super::appearances::{declares_pdfa, need_appearances};
use super::read::{acroform, field_flags, fields, listed_indices, listing_fields_named, selected_options, walk_pages};
use super::{
    Dict, Document, Field, FieldEvent, FieldKind, FieldValue, FormError, NoScripts, ObjRef, Object, PdfString, Scripts, Widget, af, appearance,
    author, calc_order, flags, invalid, name_obj, scripting,
};

// ── writing ─────────────────────────────────────────────────────────────────────────────────

/// Fill the field `name`.
pub fn set_value(doc: &mut Document, name: &str, value: &FieldValue) -> Result<(), FormError> {
    set_value_with(doc, name, value, &mut NoScripts)
}

/// [`set_value`], running the fields' JavaScript through `scripts`.
pub fn set_value_with(doc: &mut Document, name: &str, value: &FieldValue, scripts: &mut dyn Scripts) -> Result<(), FormError> {
    let all = fields(doc);
    if all.is_empty() {
        return Err(FormError::NoForm);
    }
    fill(doc, &all, || all.iter().filter(|field| field.name == name), name, value, scripts)?;
    recalculate_with(doc, scripts).map(|_| ())
}

/// Fill several fields, as [`set_value`] fills each in turn, but reading the form once and
/// recalculating once, after the last value. Filling fields one by one reads the whole form twice
/// per field, which takes minutes on a form with thousands of fields.
///
/// Returns each value's result, in order. The outer `Err` is the recalculation failing, after
/// which, as with [`set_value`], no value counts as filled (though each was written).
pub fn set_values(doc: &mut Document, values: &[(String, FieldValue)]) -> Result<Vec<Result<(), FormError>>, FormError> {
    let mut affected = std::collections::HashMap::new();
    for (name, _) in values {
        affected.entry(name.as_str()).or_insert_with(Vec::new);
    }
    let mut form = BatchForm { fields: Vec::new(), affected, written: std::collections::HashSet::new() };
    form.refresh(doc);
    let mut engine = NoScripts;
    let mut results = Vec::with_capacity(values.len());
    for (name, value) in values {
        if form.fields.is_empty() {
            results.push(Err(FormError::NoForm));
            continue;
        }
        if form.affected[name.as_str()].iter().any(|&index| form.written.contains(&form.fields[index].obj)) {
            form.refresh(doc);
        }
        let group = &form.affected[name.as_str()];
        results.push(fill(doc, &form.fields, || group.iter().map(|&index| &form.fields[index]), name, value, &mut engine));
        // A failing edit may still have written an input or run an action before the error.
        form.written.extend(group.iter().map(|&index| form.fields[index].obj));
    }
    if results.iter().any(Result::is_ok) {
        recalculate_with(doc, &mut engine)?;
    }
    Ok(results)
}

struct BatchForm<'a> {
    fields: Vec<Field>,
    affected: std::collections::HashMap<&'a str, Vec<usize>>,
    written: std::collections::HashSet<ObjRef>,
}

impl BatchForm<'_> {
    fn refresh(&mut self, doc: &Document) {
        self.fields = fields(doc);
        self.written.clear();
        for entries in self.affected.values_mut() {
            entries.clear();
        }
        for (index, field) in self.fields.iter().enumerate() {
            if let Some(group) = self.affected.get_mut(field.name.as_str()) {
                group.push(index);
            }
        }
    }
}

/// Write a value through the matching field dictionaries in their original form order.
fn fill<'a, I>(
    doc: &mut Document,
    all: &[Field],
    group: impl Fn() -> I,
    name: &str,
    value: &FieldValue,
    scripts: &mut dyn Scripts,
) -> Result<(), FormError>
where
    I: Iterator<Item = &'a Field>,
{
    let first = group().next().ok_or_else(|| FormError::NoSuchField(name.into()))?;
    let mut writer = first;
    let mut locked = first.read_only();
    if first.kind == FieldKind::Radio {
        let mut requested = match value {
            FieldValue::Radio(Some(option)) | FieldValue::Text(option) => Some(option),
            _ => None,
        };
        for radio in group().filter(|f| f.kind == FieldKind::Radio) {
            locked |= radio.read_only();
            if requested.is_some_and(|option| radio.state_for(option).is_some()) {
                writer = radio;
                requested = None;
            }
        }
    }
    if locked {
        return Err(FormError::ReadOnly(name.into()));
    }

    write_value(doc, writer, value, scripts)?;
    author::form_fonts_as_objects(doc, all)?;
    let mut mirrors = group().filter(|f| f.obj != writer.obj && f.kind == writer.kind).peekable();
    if mirrors.peek().is_some() {
        let actual = fields(doc).into_iter().find(|field| field.obj == writer.obj).map_or_else(Vec::new, |field| field.value);
        for mirror in mirrors {
            share_value(doc, (writer.obj, &writer.options), mirror, &actual, scripts)?;
        }
    }
    if writer.kind == FieldKind::Radio
        && let Some(written) = doc.get(writer.obj).as_dict().and_then(|d| d.get(b"V")).cloned()
    {
        let members: Vec<_> = group().map(|f| f.obj).collect();
        for listing in listing_fields_named(doc, name, &members) {
            doc.update_dict(listing, |dict| dict.set(b"V".to_vec(), written.clone()))?;
        }
    }
    Ok(())
}

/// Synchronize the stored state and appearance of another dictionary for the same field name.
fn share_value(
    doc: &mut Document,
    (source, source_options): (ObjRef, &[(String, String)]),
    twin: &Field,
    value: &[String],
    scripts: &mut dyn Scripts,
) -> Result<(), FormError> {
    let selected = value.first().map(String::as_str);
    let states = || twin.widgets.iter().filter_map(|w| w.on_state.as_deref());
    match twin.kind {
        FieldKind::CheckBox => {
            return set_states(doc, twin, selected.map(|_| states().next().unwrap_or("Yes")), None);
        }
        FieldKind::Radio => {
            let drawn = selected.filter(|s| states().any(|state| state == *s));
            set_states(doc, twin, drawn, None)?;
            if let Some(state) = selected.filter(|_| drawn.is_none()) {
                doc.update_dict(twin.obj, |dict| dict.set(b"V".to_vec(), name_obj(state)))?;
            }
            return Ok(());
        }
        FieldKind::PushButton | FieldKind::Signature => return Ok(()),
        _ => {}
    }

    let choice = matches!(twin.kind, FieldKind::Combo | FieldKind::List);
    let source_object = doc.get(source);
    let source_dict = source_object.as_dict();
    let stored = source_dict.and_then(|dict| dict.get(b"V")).cloned();
    let positions = choice
        .then(|| listed_indices(doc, source_dict?, source_options.len()).and_then(|picked| twin_positions(&picked, source_options, &twin.options)))
        .flatten();
    let indices = positions
        .as_ref()
        .map(|positions| Object::Array(positions.iter().map(|&index| Object::Int(i64::try_from(index).unwrap_or(i64::MAX))).collect()));
    doc.update_dict(twin.obj, |dict| {
        for (key, entry) in [(b"V".as_slice(), stored), (b"I".as_slice(), indices)] {
            if let Some(entry) = entry {
                dict.set(key.to_vec(), entry);
            } else {
                dict.remove(key);
            }
        }
        dict.remove(b"RV");
    })?;

    let mut drawn = twin.clone();
    drawn.value = value.to_vec();
    if choice {
        drawn.selected = selected_options(&drawn.options, value, positions.as_deref());
    }
    redraw(doc, &drawn, value, scripts)
}

/// Run every field's Calculate script in the form's calculation order (`/CO`, then the other
/// calculated fields), as Acrobat does after any value changes. Returns how many changed.
pub fn recalculate(doc: &mut Document) -> Result<usize, FormError> {
    recalculate_with(doc, &mut NoScripts)
}

/// [`recalculate`], running custom Calculate (and Format) scripts through `scripts`.
pub fn recalculate_with(doc: &mut Document, scripts: &mut dyn Scripts) -> Result<usize, FormError> {
    recalculate_values(doc, scripts, None)
}

/// The index of the current field snapshots. A formula can read an individual name or
/// every descendant of a qualified name, in the form's original field order.
struct Calculating {
    fields: Vec<Field>,
    objects: std::collections::HashMap<ObjRef, usize>,
    names: Vec<usize>,
}

impl Calculating {
    fn new(fields: Vec<Field>) -> Self {
        let mut objects = std::collections::HashMap::with_capacity(fields.len());
        for (index, field) in fields.iter().enumerate() {
            objects.entry(field.obj).or_insert(index);
        }
        let mut names: Vec<_> = (0..fields.len()).collect();
        names.sort_unstable_by(|&left, &right| fields[left].name.cmp(&fields[right].name).then(left.cmp(&right)));
        Self { fields, objects, names }
    }

    fn value(&self, name: &str) -> Vec<String> {
        let prefix = format!("{name}.");
        let lower = |needle| self.names.partition_point(|&index| self.fields[index].name.as_str() < needle);
        let fields = |index| self.names[index..].iter().copied();
        let exact = fields(lower(name)).take_while(|&index| self.fields[index].name == name);
        let descendants = fields(lower(prefix.as_str())).take_while(|&index| self.fields[index].name.starts_with(&prefix));
        let mut matches: Vec<_> = exact.chain(descendants).collect();
        matches.sort_unstable();
        matches.into_iter().filter_map(|index| self.fields[index].value.first().cloned()).collect()
    }
}

/// Evaluate fields in calculation order. When a redraw set is supplied, record changed fields
/// for formatting after the pass.
fn recalculate_values(
    doc: &mut Document,
    scripts: &mut dyn Scripts,
    mut deferred: Option<&mut std::collections::HashSet<ObjRef>>,
) -> Result<usize, FormError> {
    let fields = fields(doc);
    if !fields.iter().any(calc_order::is_calculated) {
        return Ok(0);
    }
    let order: Vec<_> = calc_order::run_order(doc, &fields).0.into_iter().map(|(index, _)| fields[index].obj).collect();
    let mut state = Calculating::new(fields);
    let mut changed = 0;
    for object in order {
        if scripts.stopped() {
            break;
        }
        let Some(field) = state.objects.get(&object).map(|&index| state.fields[index].clone()) else { continue };
        let current = field.value.first().cloned().unwrap_or_default();
        let value = if let Some(source) = field.actions.scripts.calculate.as_deref() {
            let result = scripts.run(FieldEvent::Calculate, source, &field, &current, &state.fields, doc);
            let own = result
                .changes
                .iter()
                .find(|change| change.name == field.name && change.object.is_none_or(|target| target == object))
                .and_then(|change| change.value.as_ref())
                .map(|value| value.first().cloned().unwrap_or_default());
            scripting::apply_changes(doc, &result.changes, &field.name, Some(object), scripts)?;
            if !result.changes.is_empty() {
                state = Calculating::new(crate::fields(doc));
            }
            if !result.rc {
                continue;
            }
            if result.value_set { result.value } else { own.unwrap_or(result.value) }
        } else {
            let Some(value) = af::calculate(&field.actions.calculate, &|name| state.value(name)) else { continue };
            value
        };
        let combo = field.kind == FieldKind::Combo;
        let matched = combo.then(|| option_named(&field, &value)).flatten();
        let value = matched.map(|index| field.options[index].0.clone()).unwrap_or(value);
        if current == value || !matches!(field.kind, FieldKind::Text | FieldKind::Combo) {
            continue;
        }
        let picked = matched.and_then(|index| i64::try_from(index).ok());
        doc.update_dict(object, |dict| {
            dict.set(b"V".to_vec(), PdfString::text(&value));
            if combo {
                if let Some(index) = picked {
                    dict.set(b"I".to_vec(), Object::Array(vec![Object::Int(index)]));
                } else {
                    dict.remove(b"I");
                }
            }
        })?;
        let index = state.objects.get(&object).copied();
        if let Some(pending) = deferred.as_deref_mut() {
            pending.insert(object);
        } else {
            let current = index.map_or(&field, |index| &state.fields[index]);
            redraw(doc, current, std::slice::from_ref(&value), scripts)?;
        }
        if let Some(index) = index {
            state.fields[index].value = vec![value];
        }
        changed += 1;
    }
    Ok(changed)
}

/// The index of the choice option `v` names: the option whose export value it is, else the first
/// whose display text it is, so a display text never shadows a later option's export value.
fn option_named(field: &Field, value: &str) -> Option<usize> {
    let mut text_match = None;
    for (index, (export, text)) in field.options.iter().enumerate() {
        if export == value {
            return Some(index);
        }
        if text == value {
            text_match.get_or_insert(index);
        }
    }
    text_match
}

/// The fields whose calculation differs between two readings of a form, matched by field object
/// and named as in `after`: the formulas an edit rewrote, such as a rename's.
pub fn calculations_changed(before: &[Field], after: &[Field]) -> Vec<String> {
    let rules: std::collections::HashMap<_, _> =
        before.iter().map(|field| (field.obj, (&field.actions.calculate, &field.actions.scripts.calculate))).collect();
    after
        .iter()
        .filter_map(|field| {
            let &previous = rules.get(&field.obj)?;
            let current = (&field.actions.calculate, &field.actions.scripts.calculate);
            (previous != current).then(|| field.name.clone())
        })
        .collect()
}

pub(crate) fn write_value(doc: &mut Document, f: &Field, value: &FieldValue, scripts: &mut dyn Scripts) -> Result<(), FormError> {
    write_value_impl(doc, f, value, scripts, WriteIntent::Commit)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteIntent {
    Commit,
    Reset,
}

enum TextAppearance {
    Draw(scripting::TargetSnapshot),
    Deferred,
}

/// Persist a value according to the field kind. A reset bypasses custom input validation and
/// defers text and choice appearances.
fn write_value_impl(doc: &mut Document, f: &Field, value: &FieldValue, scripts: &mut dyn Scripts, intent: WriteIntent) -> Result<(), FormError> {
    match f.kind {
        FieldKind::Text => {
            let FieldValue::Text(text) = value else { return wrong_value(f, value) };
            write_text(doc, f, text, scripts, intent)
        }
        FieldKind::CheckBox | FieldKind::Radio => {
            let (state, widget) = button_selection(f, value)?;
            if f.kind == FieldKind::Radio && radio_change_blocked(f, state, widget) {
                return Err(FormError::ReadOnly(f.name.clone()));
            }
            set_states(doc, f, state, widget)
        }
        FieldKind::Combo | FieldKind::List => {
            let plan = Selection::read(f, value)?;
            plan.write(doc, f, scripts, intent)
        }
        FieldKind::PushButton => invalid(format!("{:?} is a button; it has no value", f.name)),
        FieldKind::Signature => invalid(format!("{:?} is a signature field; sign it with Fill & Sign or a digital ID", f.name)),
    }
}

fn wrong_value(field: &Field, value: &FieldValue) -> Result<(), FormError> {
    invalid(format!("{:?} is a {:?} field and can't take {value:?}", field.name, field.kind))
}

fn write_text(doc: &mut Document, field: &Field, value: &str, scripts: &mut dyn Scripts, intent: WriteIntent) -> Result<(), FormError> {
    if let Some(max) = field.max_len
        && value.chars().nth(max).is_some()
    {
        return invalid(format!("{:?} takes at most {max} characters", field.name));
    }
    if let Some(reason) = appearance::thai_refusal(doc, field, value) {
        return invalid(format!("{:?} can't take this text: {reason}", field.name));
    }
    let checked = field.actions.keystroke(&field.name, value).map_err(FormError::Format)?;
    af::validate(&field.actions.validate, &checked).map_err(FormError::Rejected)?;
    let (text, appearance) = match intent {
        WriteIntent::Reset => (checked, TextAppearance::Deferred),
        WriteIntent::Commit => {
            let accepted = scripting::accept(doc, field, &checked, scripts)?;
            (accepted.value, TextAppearance::Draw(accepted.snapshot))
        }
    };
    let empty = text.is_empty() && !crate::author::ancestor_sets(doc, field.obj, b"V");
    doc.update_dict(field.obj, |dict| {
        if empty {
            dict.remove(b"V");
        } else {
            dict.set(b"V".to_vec(), PdfString::text(&text));
        }
        dict.remove(b"RV");
    })?;
    match appearance {
        TextAppearance::Deferred => Ok(()),
        TextAppearance::Draw(snapshot) => {
            let current = match snapshot {
                scripting::TargetSnapshot::Refresh => fields(doc).into_iter().find(|current| current.obj == field.obj),
                scripting::TargetSnapshot::BeforeScripts => None,
            };
            redraw(doc, current.as_ref().unwrap_or(field), std::slice::from_ref(&text), scripts)
        }
    }
}

fn button_selection<'a>(field: &'a Field, requested: &'a FieldValue) -> Result<(Option<&'a str>, Option<usize>), FormError> {
    if let FieldValue::Widget(index) = requested {
        if field.widgets.get(*index).is_some_and(|widget| widget.read_only) {
            return Err(FormError::ReadOnly(field.name.clone()));
        }
        let state = field
            .widgets
            .get(*index)
            .and_then(|widget| widget.on_state.as_deref())
            .ok_or_else(|| FormError::Invalid(format!("{:?} has no button {} with an on state", field.name, index.saturating_add(1))))?;
        return Ok((Some(state), Some(*index)));
    }
    if field.kind == FieldKind::Radio {
        let choice = match requested {
            FieldValue::Radio(value) => value.as_deref(),
            FieldValue::Text(text) => (!text.is_empty()).then_some(text.as_str()),
            FieldValue::Check(false) => None,
            _ => return invalid(format!("{:?} is a radio group: choose one of its options", field.name)),
        };
        if let Some(choice) = choice {
            if let Some(state) = field.state_for(choice) {
                return Ok((Some(state), None));
            }
            let options = (0..field.widgets.len()).filter_map(|index| field.export_of(index)).collect::<Vec<_>>();
            return invalid(format!("{:?} has no option {choice:?} (options: {})", field.name, options.join(", ")));
        }
        if field.has(flags::NO_TOGGLE_TO_OFF) && !field.value.is_empty() {
            return invalid(format!("{:?} must keep one option selected", field.name));
        }
        return Ok((None, None));
    }

    let first = field.widgets.iter().find_map(|widget| widget.on_state.as_deref()).unwrap_or("Yes");
    let current = || {
        field
            .widgets
            .iter()
            .enumerate()
            .find(|(index, _)| field.widget_on(*index))
            .and_then(|(_, widget)| widget.on_state.as_deref())
            .unwrap_or(first)
    };
    let state = match requested {
        FieldValue::Check(on) => on.then(current),
        FieldValue::Radio(None) => None,
        FieldValue::Text(text) | FieldValue::Radio(Some(text)) => {
            let text = text.trim();
            if let Some(state) = field.state_for(text) {
                Some(state)
            } else {
                match text.to_lowercase().as_str() {
                    "yes" | "true" | "on" | "1" | "x" | "checked" => Some(current()),
                    "" | "no" | "false" | "off" | "0" | "unchecked" if text != first => None,
                    _ if text == first => Some(current()),
                    _ => return invalid(format!("{:?} is a check box: use true or false", field.name)),
                }
            }
        }
        _ => return invalid(format!("{:?} is a check box: use true or false", field.name)),
    };
    Ok((state, None))
}

struct Selection {
    exports: Vec<String>,
    positions: Vec<usize>,
}

impl Selection {
    fn read(field: &Field, value: &FieldValue) -> Result<Self, FormError> {
        let count = match value {
            FieldValue::Choice(values) => values.len(),
            FieldValue::ChoiceIndices(indices) => indices.len(),
            FieldValue::Text(_) => 1,
            _ => return invalid(format!("{:?} is a {:?} field and can't take {value:?}", field.name, field.kind)),
        };
        if count > 1 && (field.kind != FieldKind::List || !field.has(flags::MULTI_SELECT)) {
            return invalid(format!("{:?} takes a single value", field.name));
        }
        let mut seen = vec![false; field.options.len()];
        let mut chosen = Self { exports: Vec::with_capacity(count), positions: Vec::with_capacity(count) };
        let mut choose = |position: usize| -> Result<(), FormError> {
            let Some((export, _)) = field.options.get(position) else {
                return invalid(format!("{:?} has no option {} (it has {})", field.name, position.saturating_add(1), field.options.len()));
            };
            if first_pick(&mut seen, position) {
                chosen.exports.push(export.clone());
                chosen.positions.push(position);
            }
            Ok(())
        };
        if let FieldValue::ChoiceIndices(indices) = value {
            for &index in indices {
                choose(index)?;
            }
        } else {
            let values = match value {
                FieldValue::Choice(values) => values.as_slice(),
                FieldValue::Text(text) if !text.is_empty() => std::slice::from_ref(text),
                _ => &[],
            };
            let mut by_text = std::collections::HashMap::<&str, usize>::new();
            if values.len() > 1 {
                for (index, (export, _)) in field.options.iter().enumerate() {
                    by_text.entry(export).or_insert(index);
                }
                for (index, (_, display)) in field.options.iter().enumerate() {
                    by_text.entry(display).or_insert(index);
                }
            }
            let allow_free = (field.kind == FieldKind::Combo && field.has(flags::EDIT)) || field.options.is_empty();
            // Choice indices are unique, even when several choices use the same export.
            for text in values {
                let index = if values.len() > 1 { by_text.get(text.as_str()).copied() } else { option_named(field, text) };
                if let Some(index) = index {
                    if first_pick(&mut seen, index) {
                        chosen.exports.push(field.options[index].0.clone());
                        chosen.positions.push(index);
                    }
                } else if allow_free {
                    chosen.exports.push(text.clone());
                } else {
                    let options = field.options.iter().map(|(_, display)| display.as_str()).collect::<Vec<_>>();
                    return invalid(format!("{:?} has no option {text:?} (options: {})", field.name, options.join(", ")));
                }
            }
        }
        chosen.positions.sort_unstable();
        Ok(chosen)
    }

    fn write(self, doc: &mut Document, field: &Field, scripts: &mut dyn Scripts, intent: WriteIntent) -> Result<(), FormError> {
        let top = list_scroll(field, &self.positions, field.options.len());
        let value = match self.exports.as_slice() {
            [] if crate::author::ancestor_sets(doc, field.obj, b"V") => Some(Object::String(PdfString::text(""))),
            [] => None,
            [one] => Some(Object::String(PdfString::text(one))),
            many => Some(Object::Array(many.iter().map(|value| Object::String(PdfString::text(value))).collect())),
        };
        let indices = (!self.positions.is_empty())
            .then(|| Object::Array(self.positions.iter().map(|&index| Object::Int(i64::try_from(index).unwrap_or(i64::MAX))).collect()));
        doc.update_dict(field.obj, |dict| {
            for (key, value) in [(b"V".as_slice(), value), (b"I", indices)] {
                if let Some(value) = value {
                    dict.set(key.to_vec(), value);
                } else {
                    dict.remove(key);
                }
            }
            if let Some((_, new)) = top.filter(|(old, new)| old != new) {
                dict.set(b"TI".to_vec(), Object::Int(i64::try_from(new).unwrap_or(0)));
            }
        })?;
        scroll_widgets(doc, field, &self.positions, field.options.len())?;
        if intent == WriteIntent::Commit {
            let mut shown = field.clone();
            shown.value = self.exports;
            shown.selected = self.positions;
            redraw(doc, &shown, &shown.value, scripts)?;
        }
        Ok(())
    }
}

/// Redraw a script-set value through its Format script without running input validation or
/// calculation again. Only text and combo boxes have a Format script to show; a check box's or
/// radio button's on and off appearances stay as the value's write left them.
pub(crate) fn redraw_calculated_value(doc: &mut Document, f: &Field, values: &[String], scripts: &mut dyn Scripts) -> Result<(), FormError> {
    if !matches!(f.kind, FieldKind::Text | FieldKind::Combo) {
        return Ok(());
    }
    redraw(doc, f, values, scripts)
}

/// A list box's first visible row (`/TI`) before and after scrolling so the `picked` positions of
/// its `count` options are among the rows it draws, as in other viewers: a pick below the last
/// visible row would otherwise not show (#1524). `None` for any other field.
pub(crate) fn list_scroll(f: &Field, picked: &[usize], count: usize) -> Option<(usize, usize)> {
    f.widgets.first().filter(|_| f.kind == FieldKind::List).and_then(|w| widget_scroll(w, picked, count))
}

/// A list box widget's first row before and after scrolling so `picked` shows.
fn widget_scroll(widget: &Widget, picked: &[usize], count: usize) -> Option<(usize, usize)> {
    let rows = widget.list?;
    let [x0, y0, x1, y1] = widget.rect;
    let size = appearance::placement(widget.rotation, x1 - x0, y1 - y0);
    let visible = rows.visible(size.layout_h);
    let updated = appearance::ListRows::top_showing(rows.top, picked, visible, count);
    Some((rows.top, updated))
}

/// Scroll every widget of `f` with its own `/TI` (read before the field's) by its own rows and
/// size, so `picked` shows in each.
pub(crate) fn scroll_widgets(doc: &mut Document, field: &Field, picked: &[usize], count: usize) -> Result<(), FormError> {
    for widget in &field.widgets {
        if widget.obj == field.obj || !doc.get(widget.obj).as_dict().is_some_and(|dict| dict.contains(b"TI")) {
            continue;
        }
        write_scroll(doc, widget.obj, widget_scroll(widget, picked, count))?;
    }
    Ok(())
}

pub(crate) fn write_scroll(doc: &mut Document, field: ObjRef, change: Option<(usize, usize)>) -> Result<(), FormError> {
    if let Some((_, next)) = change.filter(|(previous, next)| previous != next) {
        let offset = Object::Int(i64::try_from(next).unwrap_or_default());
        doc.update_dict(field, |dict| dict.set(b"TI".to_vec(), offset))?;
    }
    Ok(())
}

/// The one widget of an exclusive radio group that turns on when `on` is chosen (`pick` when it has
/// that state, else the one already on, else the first); `None` when `on` is `None` or the group
/// turns every widget with that state on together.
fn chosen_widget(field: &Field, choice: Option<&str>, requested: Option<usize>) -> Option<usize> {
    let name = choice.filter(|_| field.kind == FieldKind::Radio && !field.has(flags::RADIOS_IN_UNISON))?;
    if let Some(index) = requested.filter(|&index| field.widgets.get(index).is_some_and(|widget| widget.on_state.as_deref() == Some(name))) {
        return Some(index);
    }
    let follows_value = field.value.first().is_some_and(|value| value == name);
    let mut first = None;
    let mut no_state = None;
    for (index, widget) in field.widgets.iter().enumerate().filter(|(_, widget)| widget.on_state.as_deref() == Some(name)) {
        first.get_or_insert(index);
        match widget.state.as_deref() {
            Some(state) if state == name => return Some(index),
            None if follows_value => {
                no_state.get_or_insert(index);
            }
            _ => {}
        }
    }
    no_state.or(first)
}

/// Determine whether an edit would change the selection of a read-only widget.
fn radio_change_blocked(field: &Field, choice: Option<&str>, requested: Option<usize>) -> bool {
    let selected = chosen_widget(field, choice, requested);
    let previous = field.value.first().map(String::as_str);
    let exclusive = field.kind == FieldKind::Radio && !field.has(flags::RADIOS_IN_UNISON);
    let (mut first, mut unstated, mut active) = (None, None, false);
    if let Some(previous) = previous {
        for (index, widget) in field.widgets.iter().enumerate().filter(|(_, widget)| widget.on_state.as_deref() == Some(previous)) {
            first.get_or_insert(index);
            match widget.state.as_deref() {
                Some(state) if state == previous => active = true,
                None => {
                    unstated.get_or_insert(index);
                }
                _ => {}
            }
        }
    }
    field.widgets.iter().enumerate().filter(|(_, widget)| widget.read_only).any(|(index, widget)| {
        let Some(state) = widget.on_state.as_deref() else { return false };
        let showing = widget.state.as_deref() == Some(state);
        let inherited = previous == Some(state)
            && ((!active && first == Some(index)) || (widget.state.is_none() && (!exclusive || (!active && unstated == Some(index)))));
        let going_on = choice == Some(state) && selected.is_none_or(|selected| selected == index);
        (showing || inherited) != going_on
    })
}

/// Update the common field value and the individual button appearances.
fn set_states(doc: &mut Document, field: &Field, choice: Option<&str>, requested: Option<usize>) -> Result<(), FormError> {
    let selected = chosen_widget(field, choice, requested);
    doc.update_dict(field.obj, |dict| dict.set(b"V".to_vec(), name_obj(choice.unwrap_or("Off"))))?;
    for (index, widget) in field.widgets.iter().enumerate() {
        let on = widget.on_state.as_deref();
        let drawn = on.filter(|_| on == choice && selected.is_none_or(|selected| selected == index));
        let had_appearances = doc.get(widget.obj).as_dict().is_some_and(|dict| dict.contains(b"AP"));
        let generated = (!had_appearances).then(|| {
            let name = on.or(choice).unwrap_or("Yes");
            Object::Dict(appearance::check_box_states(doc, widget, field.kind, name, &field.da))
        });
        doc.update_dict(widget.obj, |dict| {
            if let Some(generated) = generated {
                dict.set(b"AP".to_vec(), generated);
            }
            dict.set(b"AS".to_vec(), name_obj(drawn.unwrap_or("Off")));
        })?;
    }
    Ok(())
}

/// Copy an existing appearance dictionary before replacing its normal appearance.
fn appearance_dict(doc: &Document, widget: ObjRef) -> Dict {
    let object = doc.get(widget);
    let Some(entry) = object.as_dict().and_then(|widget| widget.get(b"AP")) else { return Dict::new() };
    let resolved = entry.as_ref().map(|_| doc.resolve(entry));
    resolved.as_deref().unwrap_or(entry).as_dict().cloned().unwrap_or_default()
}

/// `widget`'s appearance dictionary (a copy, so a shared one is left alone) with the freshly
/// drawn entries of `fresh` (its `/N`). Other entries are kept, but the old down and rollover
/// appearances (`/D`, `/R`) would show the old value, caption or colour on press or hover, so
/// they go — except, for check boxes and radio buttons (whose `/N` is a dictionary of states),
/// the states the new `/N` still draws under the same names.
pub(crate) fn merged_appearance(doc: &Document, widget: ObjRef, fresh: &Dict) -> Dict {
    let mut merged = appearance_dict(doc, widget);
    let normal = fresh.get(b"N").map(|value| doc.resolve(value));
    let names = match normal.as_deref() {
        Some(Object::Dict(states)) => Some(states),
        _ => None,
    };
    for key in [b"D".as_slice(), b"R"] {
        if fresh.contains(key) {
            continue;
        }
        let mut surviving = Dict::new();
        if let Some(names) = names
            && let Some(old) = merged.get(key).map(|value| doc.resolve(value))
            && let Object::Dict(states) = old.as_ref()
        {
            for (name, entry) in states.iter().filter(|(name, _)| names.contains(name)) {
                surviving.set(name.clone(), entry.clone());
            }
        }
        if surviving.is_empty() {
            merged.remove(key);
        } else {
            merged.set(key.to_vec(), Object::Dict(surviving));
        }
    }
    for (key, value) in fresh.iter() {
        merged.set(key.clone(), value.clone());
    }
    merged
}

/// Regenerate the normal appearance of every widget of a text or choice field.
fn redraw(doc: &mut Document, field: &Field, values: &[String], scripts: &mut dyn Scripts) -> Result<(), FormError> {
    let formatted = match values {
        [value] if matches!(field.kind, FieldKind::Text | FieldKind::Combo) => {
            scripting::formatted(doc, field, value, scripts).map(|text| (value, text))
        }
        _ => None,
    };
    let english = std::cell::OnceCell::new();
    let mut missing_any = false;
    for widget in &field.widgets {
        let mut drawing = match &formatted {
            Some((_, text)) => appearance::field_appearance_drawn(doc, field, widget, std::slice::from_ref(text), false),
            None => appearance::field_appearance_drawn(doc, field, widget, values, true),
        };
        if drawing.1.is_some()
            && let Some((source, _)) = &formatted
            && let Some(text) = english.get_or_init(|| scripting::formatted_in_english(doc, field, source, scripts))
        {
            let fallback = appearance::field_appearance_drawn(doc, field, widget, std::slice::from_ref(text), false);
            if fallback.1.is_none() {
                drawing = fallback;
            }
        }

        let (mut stream, missing) = drawing;
        missing_any |= missing.is_some();
        fonts::shaped_text::store_streams(doc, &mut stream.dict);
        let appearance = if field.kind == FieldKind::Text && field.has(flags::PASSWORD) {
            replace_edited_appearance(doc, widget.obj, Object::Stream(stream))
        } else {
            doc.add(Object::Stream(stream))
        };
        let mut fresh = Dict::new();
        fresh.set(b"N".to_vec(), Object::Ref(appearance));
        let merged = merged_appearance(doc, widget.obj, &fresh);
        doc.update_dict(widget.obj, |dict| {
            dict.set(b"AP".to_vec(), Object::Dict(merged));
            dict.remove(b"AS");
            fonts::set_undrawn_mark(dict, missing);
        })?;
    }
    if missing_any {
        ask_viewers_to_redraw(doc)?;
    }
    Ok(())
}

fn replace_edited_appearance(doc: &mut Document, widget: ObjRef, stream: Object) -> ObjRef {
    let object = doc.get(widget);
    let appearance = object.as_dict().and_then(|dict| dict.get(b"AP")).map(|raw| doc.resolve(raw));
    let normal = appearance.as_deref().and_then(Object::as_dict).and_then(|dict| dict.reference(b"N"));
    if let Some(normal) = normal.filter(|reference| doc.is_edited(reference.num) && matches!(doc.get(*reference).as_ref(), Object::Stream(_))) {
        doc.set(normal, stream);
        normal
    } else {
        doc.add(stream)
    }
}

/// A value its widget's font can't show is stored as typed and drawn with `?` (as Acrobat keeps
/// such a value): `/NeedAppearances` then asks other viewers to draw the fields from their values
/// with fonts that have those characters (the interactive form dictionary, §12.7.3). Not in a
/// document that declares PDF/A, which forbids it: there the widget's mark
/// (`fonts::UNDRAWN_MARK`) is all, and the edit's report says the `?` shows everywhere.
pub(crate) fn ask_viewers_to_redraw(doc: &mut Document) -> Result<(), FormError> {
    if need_appearances(doc) || declares_pdfa(doc) {
        return Ok(());
    }
    let Some(root) = doc.root() else { return Ok(()) };
    let catalog = doc.get(root);
    let Some(entry) = catalog.as_dict().and_then(|catalog| catalog.get(b"AcroForm")) else { return Ok(()) };
    let set_flag = |dict: &mut Dict| dict.set(b"NeedAppearances".to_vec(), Object::Bool(true));
    if let Some(form) = entry.as_ref() {
        doc.update_dict(form, set_flag)?;
    } else if let Object::Dict(form) = entry {
        let mut form = form.clone();
        set_flag(&mut form);
        doc.update_dict(root, |catalog| catalog.set(b"AcroForm".to_vec(), Object::Dict(form)))?;
    }
    Ok(())
}

/// Text fields with the Password flag (inherited or their own) whose value (`/V`, inherited or
/// their own) is not empty and not their default value (`/DV`, which the form's author wrote and
/// a save restores), or one of whose separate widgets carries a `/V`.
fn password_fields(doc: &Document) -> Vec<Field> {
    if !has_password_flag(doc) {
        return Vec::new();
    }
    fields(doc)
        .into_iter()
        .filter(|field| {
            if field.kind != FieldKind::Text || !field.has(flags::PASSWORD) {
                return false;
            }
            let has_typed = field.value.first() != field.default.first() && field.value.iter().any(|value| !value.is_empty());
            has_typed
                || field
                    .widgets
                    .iter()
                    .filter(|widget| widget.obj != field.obj)
                    .any(|widget| doc.get(widget.obj).as_dict().is_some_and(|dict| dict.contains(b"V")))
        })
        .collect()
}

/// Whether any field dictionary sets the Password flag (#3943 review). A field that inherits the
/// flag has an ancestor that sets it, so that ancestor is found instead; a kid clearing the flag
/// again only makes the answer cautious. It reads only `/Ff`, `/Kids` and `/Parent`, so a save
/// or recovery snapshot of a form without such a field doesn't build every [`Field`]. Like
/// [`fields`], it looks at the form's field tree and at the widgets on the pages, which may be
/// missing from `/Fields`, together with the whole tree above and below them that [`fields`]
/// adopts. Each dictionary is visited once.
///
/// It must never answer `false` for a form whose [`fields`] include a password field, or a typed
/// password would be saved. So where it can't look as far as [`fields`] may (a branch deeper than
/// the field walk's limit, which depends on the order the tree is visited in, or a `/Parent`
/// chain too long to follow), it answers `true` and the caller reads every field.
pub(crate) fn has_password_flag(doc: &Document) -> bool {
    let mut fields = PasswordFieldWalk { doc, seen: std::collections::HashSet::new(), pending: Vec::new() };
    if let Some(top) = acroform(doc).and_then(|form| form.get(b"Fields").map(|value| doc.resolve(value)))
        && let Some(roots) = top.as_array()
    {
        if fields.subtree(roots.iter().filter_map(Object::as_ref)) {
            return true;
        }
        for root in roots.iter().filter_map(Object::as_ref) {
            if fields.family(root) {
                return true;
            }
        }
    }
    for page in walk_pages(doc) {
        let page = doc.get(page);
        let Some(widget_list) = page.as_dict().and_then(|dict| dict.get(b"Annots")).map(|value| doc.resolve(value)) else { continue };
        if let Some(widgets) = widget_list.as_array() {
            for widget in widgets.iter().filter_map(Object::as_ref) {
                if fields.family(widget) {
                    return true;
                }
            }
        }
    }
    false
}

const MAX_PASSWORD_DEPTH: usize = 64;

struct PasswordFieldWalk<'a> {
    doc: &'a Document,
    seen: std::collections::HashSet<ObjRef>,
    pending: Vec<(ObjRef, usize)>,
}

impl PasswordFieldWalk<'_> {
    fn subtree(&mut self, roots: impl Iterator<Item = ObjRef>) -> bool {
        self.pending.extend(roots.map(|root| (root, 0)));
        while let Some((reference, depth)) = self.pending.pop() {
            if !self.seen.insert(reference) {
                continue;
            }
            if depth > MAX_PASSWORD_DEPTH {
                return true;
            }
            let object = self.doc.get(reference);
            let Some(dict) = object.as_dict() else { continue };
            if password_set(self.doc, dict) {
                return true;
            }
            if let Some(kids) = dict.get(b"Kids").map(|raw| self.doc.resolve(raw))
                && let Some(kids) = kids.as_array()
            {
                self.pending.extend(kids.iter().filter_map(Object::as_ref).map(|kid| (kid, depth + 1)));
            }
        }
        false
    }

    fn family(&mut self, start: ObjRef) -> bool {
        let mut ancestors = [start; MAX_PASSWORD_DEPTH];
        let mut current = start;
        let mut root = start;
        for depth in 1..MAX_PASSWORD_DEPTH {
            let node = self.doc.get(current);
            let Some(dict) = node.as_dict() else { return self.subtree(std::iter::once(root)) };
            root = current;
            if password_set(self.doc, dict) {
                return true;
            }
            let Some(parent) = dict.reference(b"Parent").filter(|parent| !ancestors[..depth].contains(parent)) else {
                return self.subtree(std::iter::once(root));
            };
            ancestors[depth] = parent;
            current = parent;
        }
        // An unexamined ancestor may supply the inherited flag.
        true
    }
}

fn password_set(doc: &Document, dict: &Dict) -> bool {
    field_flags(doc, dict).is_some_and(|bits| bits & flags::PASSWORD != 0)
}

/// Whether any text field with the Password flag holds a value in `doc`.
pub fn has_password_values(doc: &Document) -> bool {
    !password_fields(doc).is_empty()
}

/// The typed values of the text fields with the Password flag, as (name, text) pairs, for
/// [`restore_password_values`] after the document was rebased on a file written without them.
pub fn password_values(doc: &Document) -> Vec<(String, String)> {
    password_fields(doc)
        .into_iter()
        .filter_map(|field| {
            let value = field.value.into_iter().next()?;
            Some((field.name, value))
        })
        .collect()
}

/// Put values from [`password_values`] back into the open document, in memory only. A field
/// that is gone or read-only keeps what it has.
pub fn restore_password_values(doc: &mut Document, values: &[(String, String)]) -> Result<(), FormError> {
    values.iter().try_for_each(|(name, text)| {
        let result = set_value(doc, name, &FieldValue::Text(text.clone()));
        if matches!(result, Err(FormError::NoSuchField(_) | FormError::ReadOnly(_))) { Ok(()) } else { result }
    })
}

/// `r` and its field ancestors (`/Parent`), nearest first, at most 64 deep and without repeats.
fn field_chain(doc: &Document, root: ObjRef) -> Vec<ObjRef> {
    let mut ordered = Vec::new();
    for (reference, _) in ancestors(doc, root) {
        if ordered.contains(&reference) {
            break;
        }
        ordered.push(reference);
    }
    ordered
}

fn ancestors(doc: &Document, root: ObjRef) -> impl Iterator<Item = (ObjRef, std::sync::Arc<Object>)> + '_ {
    std::iter::successors(Some((root, doc.get(root))), move |(_, object)| {
        let parent = object.as_dict()?.reference(b"Parent")?;
        Some((parent, doc.get(parent)))
    })
    .take(MAX_PASSWORD_DEPTH)
}

/// Remove the values of the text fields with the Password flag, for a copy of the document about
/// to be written to a file (#3926). ISO 32000-2 §12.7.5.3, Table 231, Password flag, note: "it is
/// imperative that PDF processors never store the value of the text field in the PDF file if
/// this flag is set". As Acrobat saves such a field (#3943 review, black-box test): a field with
/// a default value (`/DV`, which the form's author wrote) gets it back as its value, one without
/// is left empty, and its appearance is drawn again from that value, so the masking characters
/// no longer show how long the typed password was. `/DV` and the field's scripts stay.
///
/// A value can sit on the field, on one of its widgets, or on an ancestor it inherits from
/// (`/V` is inheritable). Each is removed; an ancestor's only when every field inheriting from it
/// is such a password field. Where an ancestor's value is shared with other fields and stays, the
/// password field gets an empty value of its own so it no longer inherits it. Returns how many
/// fields were cleared.
pub fn clear_password_values(doc: &mut Document) -> Result<usize, FormError> {
    let targets = password_fields(doc);
    if targets.is_empty() {
        return Ok(0);
    }
    // An ancestor still in use by an ordinary field can keep its value. Index those
    // ancestors once, including fields that currently hold their own value.
    let retained: std::collections::HashSet<_> = fields(doc)
        .into_iter()
        .filter(|field| field.kind != FieldKind::Text || !field.has(flags::PASSWORD))
        .flat_map(|field| field_chain(doc, field.obj))
        .collect();

    for field in &targets {
        if !field.widgets.is_empty() {
            for widget in field.widgets.iter().filter(|widget| widget.obj != field.obj) {
                doc.update_dict(widget.obj, |dict| {
                    dict.remove(b"V");
                })?;
            }
        }
        doc.update_dict(field.obj, |dict| {
            dict.remove(b"V");
        })?;
        let mut shadows_inherited_value = false;
        for ancestor in field_chain(doc, field.obj).into_iter().skip(1) {
            let object = doc.get(ancestor);
            if object.as_dict().is_some_and(|dict| dict.contains(b"V")) {
                if retained.contains(&ancestor) {
                    shadows_inherited_value = true;
                } else {
                    doc.update_dict(ancestor, |dict| {
                        dict.remove(b"V");
                    })?;
                }
            }
        }
        let default = field.default.first();
        let value = default.map(String::as_str).or_else(|| shadows_inherited_value.then_some(""));
        if let Some(value) = value {
            doc.update_dict(field.obj, |dict| dict.set(b"V".to_vec(), PdfString::text(value)))?;
        }
        redraw(doc, field, default.map_or(&[], std::slice::from_ref), &mut NoScripts)?;
    }
    Ok(targets.len())
}

/// Whether `field`'s `key` (`/V` or `/DV`, its own or inherited) is a stream with data, which
/// [`fields`] reads as empty once its value budget is spent.
fn unread_stream(doc: &Document, field: ObjRef, key: &[u8]) -> bool {
    ancestors(doc, field)
        .find_map(|(_, object)| object.as_dict()?.get(key).map(|raw| doc.resolve(raw)))
        .is_some_and(|object| matches!(object.as_ref(), Object::Stream(stream) if !stream.raw.is_empty()))
}

/// Whether this snapshot contains a known default, including a genuinely absent /DV.
/// An unread nonempty default stream is unknown, not an instruction to clear the field.
/// Reuse this policy when exposing reset defaults to other execution layers.
pub fn default_value_known(doc: &Document, field: &Field) -> bool {
    !field.default.is_empty() || !unread_stream(doc, field.obj, b"DV")
}

/// Acrobat's Clear form: every field (or the named ones) back to its default value.
pub fn reset(doc: &mut Document, names: Option<&[String]>) -> Result<usize, FormError> {
    reset_with_counts(doc, names).map(|(reset, _)| reset)
}

/// Restore defaults and report direct resets and dependent calculation writes separately.
pub fn reset_with_counts(doc: &mut Document, names: Option<&[String]>) -> Result<(usize, usize), FormError> {
    reset_with_scripts(doc, names, &mut NoScripts)
}

/// Restore defaults and then run the active calculation callbacks once.
pub fn reset_with_scripts(doc: &mut Document, names: Option<&[String]>, scripts: &mut dyn Scripts) -> Result<(usize, usize), FormError> {
    reset_with_formatting(doc, names, scripts, true)
}

/// Restore defaults with their script formatting, optionally deferring custom calculations.
pub fn reset_with_formatting(
    doc: &mut Document,
    names: Option<&[String]>,
    scripts: &mut dyn Scripts,
    calculate_with_scripts: bool,
) -> Result<(usize, usize), FormError> {
    let mut all = fields(doc);
    if all.is_empty() {
        return Err(FormError::NoForm);
    }
    if let Some(names) = names {
        let mut remaining = names.iter().map(|s| (s.as_str(), false)).collect::<std::collections::HashMap<_, _>>();
        all.retain(|field| {
            remaining.get_mut(field.name.as_str()).is_some_and(|seen| {
                *seen = true;
                true
            })
        });
        if let Some(missing) = names.iter().find(|name| !remaining[name.as_str()]) {
            return Err(FormError::NoSuchField(missing.clone()));
        }
    }

    let mut reset = 0;
    let mut pending = std::collections::HashSet::new();
    for mut field in all {
        let matches_default = field.value == field.default && !(field.value.is_empty() && unread_stream(doc, field.obj, b"V"));
        if !default_value_known(doc, &field) || matches_default {
            continue;
        }
        let first = field.default.first();
        let value = match field.kind {
            FieldKind::Text => FieldValue::Text(first.cloned().unwrap_or_default()),
            FieldKind::CheckBox => field.check_box_value(first.map(String::as_str)),
            FieldKind::Radio => FieldValue::Radio(first.cloned()),
            FieldKind::Combo | FieldKind::List => FieldValue::Choice(field.default.clone()),
            FieldKind::PushButton | FieldKind::Signature => continue,
        };
        field.flags &= !flags::NO_TOGGLE_TO_OFF;
        match write_value_impl(doc, &field, &value, scripts, WriteIntent::Reset) {
            Err(FormError::ReadOnly(_)) => continue,
            result => result?,
        }
        reset += 1;
        if matches!(field.kind, FieldKind::Text | FieldKind::Combo | FieldKind::List) {
            pending.insert(field.obj);
        }
    }

    let mut inactive = NoScripts;
    let count = recalculate_values(doc, if calculate_with_scripts { &mut *scripts } else { &mut inactive }, Some(&mut pending))?;
    if !pending.is_empty() {
        for field in fields(doc) {
            if pending.contains(&field.obj) {
                let host: &mut dyn Scripts = if scripts.stopped() { &mut inactive } else { scripts };
                redraw(doc, &field, &field.value, host)?;
            }
        }
    }
    Ok((reset, count))
}

/// Marks option `i` picked; false when it already was, or there is no such option.
fn first_pick(seen: &mut [bool], i: usize) -> bool {
    match seen.get_mut(i) {
        Some(taken) if !*taken => {
            *taken = true;
            true
        }
        _ => false,
    }
}

/// The twin's positions for the source's picked positions `picked`, as
/// [`crate::option_positions_in`] maps them, in ascending order, as `/I` lists them.
fn twin_positions(picked: &[usize], source: &[(String, String)], twin: &[(String, String)]) -> Option<Vec<usize>> {
    let mut out = crate::option_positions_in(picked, source, twin)?;
    out.sort_unstable();
    Some(out)
}
