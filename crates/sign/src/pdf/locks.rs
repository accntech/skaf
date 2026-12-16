//! Fields a signature locks: its field's `/Lock` (ISO 32000-2 §12.7.5.5, Table 236) and the
//! FieldMDP transform in its value's `/Reference` (§12.8.2.4). Signers write either or both. Once
//! the field is signed, a change to a field the lock names breaks the signature, whatever the
//! change would count as otherwise (#6757).
//!
//! The locks are read from the signed revision, and the locked fields are compared between that
//! revision and the document as it is now: each field's dictionary and the ones above it (an
//! inherited `/V` is its value too), and its widgets. A field that is gone, a second field under
//! its name, or a new field under a locked one is a change as well, and so is a change to the
//! form-wide appearance inputs a locked field is drawn from. A lock that is there but can't be
//! read, or a form too large to compare, is unchecked: never "no lock".

use std::collections::{BTreeMap, HashSet as NameSet};

use super::listing::{Field, MAX_ENTRIES, MAX_FIELD_NAME_BYTES, MAX_FIELDS, MAX_NAME_BYTES};
use super::{Dict, Document, HashSet, ObjRef, Object};

/// What a lock covers (`/Action`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    All,
    Include,
    Exclude,
}

/// One lock: its action and the fully qualified names it lists, exactly as written.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    action: Action,
    names: NameSet<String>,
}

fn locked_names<'a>(rules: &[Rule], form: &'a Form) -> HashSet<&'a str> {
    if rules.iter().any(|rule| rule.action == Action::All) {
        return form.nodes.iter().map(|node| node.name.as_str()).collect();
    }
    let include = rules.iter().enumerate().fold(0u16, |mask, (i, rule)| mask | (u16::from(rule.action == Action::Include) << i));
    let exclude = rules.iter().enumerate().fold(0u16, |mask, (i, rule)| mask | (u16::from(rule.action == Action::Exclude) << i));
    let mut matched_ancestors = Vec::with_capacity(form.nodes.len());
    let mut names = HashSet::new();
    for node in &form.nodes {
        let inherited = node.parent.and_then(|index| matched_ancestors.get(index).copied()).unwrap_or(0);
        let matching = rules.iter().enumerate().fold(inherited, |mask, (i, rule)| mask | (u16::from(rule.names.contains(&node.name)) << i));
        if matching & include != 0 || matching & exclude != exclude {
            names.insert(node.name.as_str());
        }
        matched_ancestors.push(matching);
    }
    names
}

/// Most names one lock lists; real locks name a handful.
const MAX_LOCK_NAMES: usize = MAX_FIELDS;
/// Most locks read for one signature: its `/Lock` and its FieldMDP references. Real signatures
/// carry one or two; each one costs a pass over the form's names.
const MAX_RULES: usize = 16;
/// Deepest field tree walked, and deepest nesting (references included) compared. Real forms nest
/// a few levels.
const MAX_FIELD_DEPTH: usize = 64;
/// Most objects one comparison visits, for all the locked fields of one signature together.
const MAX_COMPARED: usize = 1 << 18;

/// What comparing a signature's locked fields found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Locked {
    /// The signature locks no field, or none it locks changed.
    Kept,
    /// A field it locks changed.
    Changed,
    /// It locks fields, but a cap or a lock that can't be read kept them from being compared.
    Unchecked,
}

/// A field name or a name in a lock's `/Fields`, exactly as written: a text string decoded, or a
/// name's bytes. Nothing is trimmed, so `address ` and `address` stay two names, as the file has
/// them.
fn exact_name(o: &Object) -> Option<String> {
    match o {
        Object::String(s) => Some(s.to_text()),
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        _ => None,
    }
}

/// A lock dictionary (`/Lock`) or FieldMDP transform parameters. `Err` when it is there but can't
/// be read: its action is not one of the three, an `Include` or `Exclude` has no readable
/// `/Fields` array, a name in it is not a string, or it lists more names than are read.
fn rule(doc: &Document, dict: &Dict) -> Result<Rule, ()> {
    let action = match dict.name(b"Action") {
        Some(b"All") => return Ok(Rule { action: Action::All, names: NameSet::new() }),
        Some(b"Include") => Action::Include,
        Some(b"Exclude") => Action::Exclude,
        _ => return Err(()),
    };
    let entry = dict.get(b"Fields").ok_or(())?;
    let held = entry.as_ref().map(|_| doc.resolve(entry));
    let fields = held.as_deref().unwrap_or(entry).as_array().filter(|fields| fields.len() <= MAX_LOCK_NAMES).ok_or(())?;
    let mut names = NameSet::new();
    for name in fields {
        let held = name.as_ref().map(|_| doc.resolve(name));
        names.insert(exact_name(held.as_deref().unwrap_or(name)).ok_or(())?);
    }
    Ok(Rule { action, names })
}

fn rules(old: &Document, field: &Field, value: &Dict) -> Result<Vec<Rule>, ()> {
    let mut rules = Vec::new();
    if let Some(lock) = field.dict.get(b"Lock") {
        let held = lock.as_ref().map(|_| old.resolve(lock));
        match held.as_deref().unwrap_or(lock) {
            Object::Dict(dict) => rules.push(rule(old, dict)?),
            Object::Null => {}
            _ => return Err(()),
        }
    }
    let Some(references) = value.get(b"Reference") else { return Ok(rules) };
    let held = references.as_ref().map(|_| old.resolve(references));
    let entries = match held.as_deref().unwrap_or(references) {
        Object::Array(entries) if entries.len() <= MAX_ENTRIES => entries,
        Object::Null => return Ok(rules),
        _ => return Err(()),
    };
    for entry in entries {
        let held = entry.as_ref().map(|_| old.resolve(entry));
        let transform = held.as_deref().unwrap_or(entry).as_dict().ok_or(())?;
        if transform.name(b"TransformMethod") != Some(b"FieldMDP") {
            continue;
        }
        if rules.len() == MAX_RULES {
            return Err(());
        }
        let parameters = transform.get(b"TransformParams").ok_or(())?;
        let held = parameters.as_ref().map(|_| old.resolve(parameters));
        rules.push(rule(old, held.as_deref().unwrap_or(parameters).as_dict().ok_or(())?)?);
    }
    Ok(rules)
}

/// Whether any field the signature in `field` (signed with `value`) locks in the signed revision
/// `old` is different in `doc`, the document as it is now. The signature's own field is one of
/// them when its lock covers it: its value is the signature, which is checked anyway, but its
/// widgets are what a reader sees of it.
pub(super) fn locked_fields(doc: &Document, old: &Document, field: &Field, value: &Dict) -> Locked {
    let Ok(rules) = rules(old, field, value) else { return Locked::Unchecked };
    if rules.is_empty() {
        return Locked::Kept;
    }
    let Some(before) = form_fields(old) else { return Locked::Unchecked };
    let locked_names = locked_names(&rules, &before);
    if locked_names.is_empty() {
        return Locked::Kept;
    }
    let Some(after) = form_fields(doc) else { return Locked::Unchecked };
    let mut comparator = Same { old, doc, left: MAX_COMPARED, assumed: HashSet::new(), same_ancestors: HashSet::new() };
    let mut needs_defaults = false;
    // Keep comparison order deterministic, including which comparison reaches the limits.
    for (name, originals) in before.fields.iter().filter(|(name, _)| locked_names.contains(name.as_str())) {
        let Some(current) = after.fields.get(name).filter(|row| row.len() == originals.len()) else { return Locked::Changed };
        for (original, current) in originals.iter().zip(current) {
            match comparator.field(&before, original, &after, current) {
                Some(true) => needs_defaults |= before.lacks_appearance(old, original),
                Some(false) => return Locked::Changed,
                None => return Locked::Unchecked,
            }
        }
    }

    // Parents precede children. Track the nearest signed ancestor once instead of
    // walking the path independently for each new field.
    let mut nearest_locked = Vec::with_capacity(after.nodes.len());
    for node in &after.nodes {
        let inherited = node.parent.and_then(|i| nearest_locked.get(i).copied()).unwrap_or(false);
        if before.fields.contains_key(&node.name) {
            nearest_locked.push(locked_names.contains(node.name.as_str()));
        } else {
            if inherited {
                return Locked::Changed;
            }
            nearest_locked.push(false);
        }
    }
    let watched: &[&[u8]] = if needs_defaults { &[b"NeedAppearances", b"DA", b"DR", b"Q"] } else { &[b"NeedAppearances"] };
    for &key in watched {
        let original = before.acroform.as_ref().and_then(|dict| dict.get(key));
        let current = after.acroform.as_ref().and_then(|dict| dict.get(key));
        match comparator.entry(original, current) {
            Some(true) => {}
            Some(false) => return Locked::Changed,
            None => return Locked::Unchecked,
        }
    }
    Locked::Kept
}

/// One field dictionary in a walk of the form: its fully qualified name, and the one above it.
struct Node {
    name: String,
    dict: Dict,
    parent: Option<usize>,
}

/// One field under its fully qualified name: its node, and its widgets apart from it.
struct Entry {
    node: usize,
    widgets: Vec<Dict>,
}

/// Every field of a form by fully qualified name, terminal or not, in walk order (a parent before
/// its kids), and the form dictionary itself.
struct Form {
    acroform: Option<Dict>,
    nodes: Vec<Node>,
    fields: BTreeMap<String, Vec<Entry>>,
}

impl Form {
    /// Whether field `e` has a widget with no appearance of its own, which a reader draws from the
    /// form's defaults: a separate widget without `/AP`, or a field that is its own widget.
    fn lacks_appearance(&self, doc: &Document, field: &Entry) -> bool {
        let missing = |widget: &Dict| match widget.get(b"AP") {
            None | Some(Object::Null) => true,
            Some(reference @ Object::Ref(_)) => matches!(doc.resolve(reference).as_ref(), Object::Null),
            _ => false,
        };
        if field.widgets.is_empty() {
            self.nodes.get(field.node).is_some_and(|node| !node.dict.contains(b"Kids") && missing(&node.dict))
        } else {
            field.widgets.iter().any(missing)
        }
    }
}

/// The fields of `doc`'s form, or `None` when a cap stopped the walk (a field it did not read may
/// be one a lock names). The caps are the signature listing's.
fn form_fields(doc: &Document) -> Option<Form> {
    let mut form = Form { acroform: None, nodes: Vec::new(), fields: BTreeMap::new() };
    let Some(root) = doc.root() else { return Some(form) };
    let catalog = doc.get(root);
    let Some(acroform) = catalog.as_dict().and_then(|catalog| catalog.get(b"AcroForm")) else { return Some(form) };
    let acroform = doc.resolve(acroform);
    let dict = match acroform.as_ref() {
        Object::Dict(dict) => dict,
        Object::Null => return Some(form),
        _ => return None,
    };
    form.acroform = Some(dict.clone());
    let Some(fields) = dict.get(b"Fields") else { return Some(form) };
    let fields = doc.resolve(fields);
    let count = match fields.as_ref() {
        Object::Array(array) => array.len(),
        Object::Null => return Some(form),
        _ => return None,
    };
    let mut budget = (MAX_FIELDS, MAX_ENTRIES.checked_sub(count)?, MAX_NAME_BYTES);
    let mut seen = HashSet::new();
    let mut pending: Vec<_> = (0..count).rev().map(|i| (fields.clone(), i, None::<usize>, 0)).collect();
    while let Some((source, slot, parent, depth)) = pending.pop() {
        if depth > MAX_FIELD_DEPTH {
            return None;
        }
        let entry = source.as_array()?.get(slot)?;
        let reference = entry.as_ref();
        if reference.is_some_and(|r| !seen.insert(r)) {
            continue;
        }
        let held = reference.map(|_| doc.resolve(entry));
        let Some(dict) = held.as_deref().unwrap_or(entry).as_dict() else { continue };
        budget.0 = budget.0.checked_sub(1)?;
        let prefix = parent.and_then(|i| form.nodes.get(i)).map_or("", |node| node.name.as_str());
        let mut name = prefix.to_owned();
        if let Some(part) = dict.get(b"T").and_then(|t| exact_name(&doc.resolve(t))) {
            if !name.is_empty() {
                name.push('.');
            }
            name.push_str(&part);
        }
        if name.len() > MAX_FIELD_NAME_BYTES {
            return None;
        }
        budget.2 = budget.2.checked_sub(name.len() * 2)?;
        let index = form.nodes.len();
        let mut widgets = Vec::new();
        if let Some(kids) = dict.get(b"Kids").map(|kids| doc.resolve(kids))
            && let Some(entries) = kids.as_array()
        {
            budget.1 = budget.1.checked_sub(entries.len())?;
            let first = pending.len();
            for (slot, entry) in entries.iter().enumerate() {
                let held = entry.as_ref().map(|_| doc.resolve(entry));
                let Some(kid) = held.as_deref().unwrap_or(entry).as_dict() else { continue };
                if kid.contains(b"T") || kid.contains(b"Kids") {
                    pending.push((kids.clone(), slot, Some(index), depth + 1));
                } else {
                    widgets.push(kid.clone());
                }
            }
            pending[first..].reverse();
        }
        form.nodes.push(Node { name: name.clone(), dict: dict.clone(), parent });
        form.fields.entry(name).or_default().push(Entry { node: index, widgets });
    }
    Some(form)
}

/// Entries a field's own dictionary is compared without: the tree's links, which change when a
/// field is added beside it or a widget's page gains an annotation, and say nothing of the field.
const FIELD_LINKS: &[&[u8]] = &[b"Kids", b"Parent", b"P"];

/// Compares objects of the signed revision with those of the document now, resolving references
/// in each, within [`MAX_COMPARED`] objects.
struct Same<'a> {
    old: &'a Document,
    doc: &'a Document,
    left: usize,
    /// Pairs of references being compared or found the same, so a cycle ends.
    assumed: HashSet<(ObjRef, ObjRef)>,
    same_ancestors: HashSet<(usize, usize)>,
}

impl Same<'_> {
    /// Whether field `was` of the signed revision's form `before` is unchanged as `is` in `now`:
    /// its dictionary and each above it, and its widgets. `None` when the comparison ran past its cap.
    fn field(&mut self, before: &Form, was: &Entry, now: &Form, is: &Entry) -> Option<bool> {
        if was.widgets.len() != is.widgets.len() {
            return Some(false);
        }
        let mut ancestors = (Some(was.node), Some(is.node));
        while let (Some(a), Some(b)) = ancestors {
            if !self.same_ancestors.insert((a, b)) {
                ancestors = (None, None);
                break;
            }
            let signed = before.nodes.get(a)?;
            let updated = now.nodes.get(b)?;
            if !self.dicts(&signed.dict, &updated.dict, FIELD_LINKS, 0)? {
                return Some(false);
            }
            ancestors = (signed.parent, updated.parent);
        }
        if ancestors != (None, None) {
            return Some(false);
        }
        for (signed, updated) in was.widgets.iter().zip(&is.widgets) {
            if !self.dicts(signed, updated, FIELD_LINKS, 0)? {
                return Some(false);
            }
        }
        Some(true)
    }

    /// [`Same::objects`] for an entry that may be absent: both absent, or both present and the
    /// same.
    fn entry(&mut self, a: Option<&Object>, b: Option<&Object>) -> Option<bool> {
        match (a, b) {
            (None, None) => Some(true),
            (Some(a), Some(b)) => self.objects(a, b, 0),
            _ => Some(false),
        }
    }

    fn dicts(&mut self, a: &Dict, b: &Dict, skip: &[&[u8]], depth: usize) -> Option<bool> {
        let retained = |dict: &Dict| dict.len() - skip.iter().filter(|k| dict.contains(k)).count();
        if retained(a) != retained(b) {
            return Some(false);
        }
        if a.iter().any(|(key, _)| !skip.contains(&key.as_slice()) && !b.contains(key)) {
            return Some(false);
        }
        for (key, value) in a.iter().filter(|(key, _)| !skip.contains(&key.as_slice())) {
            if !self.objects(value, b.get(key)?, depth + 1)? {
                return Some(false);
            }
        }
        Some(true)
    }

    /// Compare two objects after independently following each side's references. Holding one
    /// resolved object per side avoids keeping a stack frame for each link in a reference chain.
    fn objects(&mut self, a: &Object, b: &Object, mut depth: usize) -> Option<bool> {
        let mut old = None;
        let mut new = None;
        loop {
            self.left = self.left.checked_sub(1)?;
            if depth > MAX_FIELD_DEPTH {
                return None;
            }
            let (current_a, current_b) = (old.as_deref().unwrap_or(a), new.as_deref().unwrap_or(b));
            match (current_a.as_ref(), current_b.as_ref()) {
                (None, None) => return self.direct_objects(current_a, current_b, depth),
                (Some(x), Some(y)) if !self.assumed.insert((x, y)) => return Some(true),
                (Some(x), Some(y)) => {
                    let signed = self.old.get(x);
                    if x == y && self.page_tree_reference(x, &signed) {
                        return Some(true);
                    }
                    old = Some(signed);
                    new = Some(self.doc.get(y));
                }
                (Some(x), None) => old = Some(self.old.get(x)),
                (None, Some(y)) => new = Some(self.doc.get(y)),
            }
            depth += 1;
        }
    }

    /// Shared page and catalog nodes are structural links. Their own changes are classified
    /// independently of FieldMDP, which compares a field's contents and appearances.
    fn page_tree_reference(&self, reference: ObjRef, value: &Object) -> bool {
        self.old.root() == Some(reference) || value.as_dict().is_some_and(|dict| matches!(dict.name(b"Type"), Some(b"Page" | b"Pages" | b"Catalog")))
    }

    fn direct_objects(&mut self, a: &Object, b: &Object, depth: usize) -> Option<bool> {
        match (a, b) {
            (Object::Dict(a), Object::Dict(b)) => self.dicts(a, b, &[], depth),
            (Object::Stream(a), Object::Stream(b)) if a.raw == b.raw => self.dicts(&a.dict, &b.dict, &[], depth),
            (Object::Stream(_), Object::Stream(_)) => Some(false),
            (Object::Array(a), Object::Array(b)) => {
                if a.len() != b.len() {
                    return Some(false);
                }
                for (a, b) in a.iter().zip(b) {
                    if !self.objects(a, b, depth + 1)? {
                        return Some(false);
                    }
                }
                Some(true)
            }
            (Object::String(a), Object::String(b)) => Some(a.bytes == b.bytes),
            (Object::Int(i), Object::Real(r)) | (Object::Real(r), Object::Int(i)) => Some(r.fract() == 0.0 && *r as i128 == i128::from(*i)),
            _ => Some(a == b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_pdf::cos::PdfString;

    fn dict(entries: Vec<(&str, Object)>) -> Dict {
        let mut d = Dict::new();
        for (k, v) in entries {
            d.set(k.as_bytes().to_vec(), v);
        }
        d
    }

    fn names(n: &[&str]) -> Object {
        Object::Array(n.iter().map(|s| Object::String(PdfString::text(s))).collect())
    }

    /// A form of fields named `names`, each below the one named by its name up to the last dot.
    fn form_of(names: &[&str]) -> Form {
        let mut form = Form { acroform: None, nodes: Vec::new(), fields: BTreeMap::new() };
        for n in names {
            let parent = n.rsplit_once('.').and_then(|(up, _)| names.iter().position(|x| *x == up));
            form.nodes.push(Node { name: (*n).to_owned(), dict: Dict::new(), parent });
        }
        form
    }

    /// The names `rules` lock among `names`.
    fn locked_names<'a>(rules: &[Rule], names: &[&'a str]) -> Vec<&'a str> {
        let form = form_of(names);
        let by_rule = super::locked_names(rules, &form);
        names.iter().copied().filter(|name| by_rule.contains(name)).collect()
    }

    fn sig_field(lock: Option<Object>) -> Field {
        let mut d = dict(vec![("FT", Object::name("Sig")), ("T", Object::String(PdfString::text("Approval")))]);
        if let Some(l) = lock {
            d.set(b"Lock".to_vec(), l);
        }
        Field { name: "Approval".into(), r: None, dict: d, widgets: Vec::new(), read_only: false }
    }

    fn field_mdp(action: &str, fields: &[&str]) -> Dict {
        let params = dict(vec![("Type", Object::name("TransformParams")), ("Action", Object::name(action)), ("Fields", names(fields))]);
        let reference =
            dict(vec![("Type", Object::name("SigRef")), ("TransformMethod", Object::name("FieldMDP")), ("TransformParams", Object::Dict(params))]);
        dict(vec![("Type", Object::name("Sig")), ("Reference", Object::Array(vec![Object::Dict(reference)]))])
    }

    fn lock(entries: Vec<(&str, Object)>) -> Option<Object> {
        Some(Object::Dict(dict(entries)))
    }

    fn rules_of(doc: &Document, lock: Option<Object>, value: &Dict) -> Vec<Rule> {
        rules(doc, &sig_field(lock), value).unwrap()
    }

    const ALL_NAMES: &[&str] = &["amount", "note", "address", "address.city", "addressee"];

    /// A FieldMDP reference in the signature value locks as a `/Lock` on its field does: the
    /// signers that write only one of them are read either way.
    #[test]
    fn a_fieldmdp_reference_in_the_value_locks_fields() {
        let doc = Document::new_empty();
        let rules = rules(&doc, &sig_field(None), &field_mdp("Include", &["amount"])).unwrap();
        assert_eq!(locked_names(&rules, ALL_NAMES), ["amount"]);
        let rules = rules_of(&doc, None, &field_mdp("Exclude", &["note", "address"]));
        assert_eq!(locked_names(&rules, ALL_NAMES), ["amount", "addressee"]);
        let rules = rules_of(&doc, None, &field_mdp("All", &[]));
        assert_eq!(locked_names(&rules, ALL_NAMES), ALL_NAMES);
    }

    /// A lock's names cover the fields below them, never a field that merely starts the same.
    #[test]
    fn a_listed_name_covers_its_kids_only() {
        let doc = Document::new_empty();
        let l = lock(vec![("Type", Object::name("SigFieldLock")), ("Action", Object::name("Include")), ("Fields", names(&["address"]))]);
        let rules = rules_of(&doc, l, &dict(vec![]));
        assert_eq!(locked_names(&rules, ALL_NAMES), ["address", "address.city"]);
    }

    /// Names are matched exactly as written: a lock on `address ` (with its space) covers the field
    /// of that name and its kids, and not `address`.
    #[test]
    fn names_match_as_written() {
        let doc = Document::new_empty();
        let l = lock(vec![("Action", Object::name("Include")), ("Fields", names(&["address "]))]);
        let rules = rules_of(&doc, l, &dict(vec![]));
        assert_eq!(locked_names(&rules, &["address", "address.city", "address ", "address .city"]), ["address ", "address .city"]);
    }

    /// A lock that is there but can't be read leaves the signature's locks unknown, never "none".
    #[test]
    fn an_unreadable_lock_is_not_no_lock() {
        let doc = Document::new_empty();
        let err = |lock: Option<Object>, value: Dict| rules(&doc, &sig_field(lock), &value).is_err();
        assert!(err(lock(vec![("Action", Object::name("Some"))]), dict(vec![])));
        assert!(err(Some(Object::Int(1)), dict(vec![])));
        // An Include or Exclude whose names can't be read: missing, not an array, or not strings.
        for action in ["Include", "Exclude"] {
            assert!(err(lock(vec![("Action", Object::name(action))]), dict(vec![])), "{action} without /Fields");
            let one = dict(vec![("amount", Object::Int(1))]);
            assert!(err(lock(vec![("Action", Object::name(action)), ("Fields", Object::Dict(one))]), dict(vec![])), "{action} /Fields not an array");
            let mixed = Object::Array(vec![Object::String(PdfString::text("amount")), Object::Int(7)]);
            assert!(err(lock(vec![("Action", Object::name(action)), ("Fields", mixed)]), dict(vec![])), "{action} with a name that is not one");
        }
        // A FieldMDP reference without parameters, a reference that is not a dictionary, and a
        // single reference dictionary where the array belongs.
        let bare = dict(vec![("TransformMethod", Object::name("FieldMDP"))]);
        assert!(err(None, dict(vec![("Reference", Object::Array(vec![Object::Dict(bare)]))])));
        assert!(err(None, dict(vec![("Reference", Object::Array(vec![Object::Int(3)]))])));
        let one = field_mdp("All", &[]).get(b"Reference").and_then(Object::as_array).cloned().unwrap();
        assert!(err(None, dict(vec![("Reference", one[0].clone())])));
        assert_eq!(locked_fields(&doc, &doc, &sig_field(Some(Object::Int(1))), &dict(vec![])), Locked::Unchecked);
        // No lock at all, an All lock without /Fields, and a DocMDP reference read fine.
        assert!(!err(lock(vec![("Action", Object::name("All"))]), dict(vec![])));
        let docmdp = dict(vec![("TransformMethod", Object::name("DocMDP"))]);
        assert_eq!(rules(&doc, &sig_field(None), &dict(vec![("Reference", Object::Array(vec![Object::Dict(docmdp)]))])), Ok(Vec::new()));
    }

    /// A classic-xref PDF of `objs`, numbered from 1, with object 1 as the catalog.
    fn write_pdf(objs: &[&str]) -> Vec<u8> {
        let mut out = b"%PDF-1.7
"
        .to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(
                format!(
                    "{} 0 obj
{o}
endobj
",
                    i + 1
                )
                .as_bytes(),
            );
        }
        let xref = out.len();
        out.extend_from_slice(
            format!(
                "xref
0 {}
0000000000 65535 f 
",
                objs.len() + 1
            )
            .as_bytes(),
        );
        for o in offsets {
            out.extend_from_slice(
                format!(
                    "{o:010} 00000 n 
"
                )
                .as_bytes(),
            );
        }
        out.extend_from_slice(
            format!(
                "trailer
<< /Size {} /Root 1 0 R >>
startxref
{xref}
%%EOF
",
                objs.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    fn open(bytes: Vec<u8>) -> Document {
        Document::open(std::sync::Arc::new(bytes)).unwrap()
    }

    /// `doc` with `edit` saved as one more revision, read back.
    fn revised(doc: &Document, edit: impl FnOnce(&mut Document)) -> Document {
        let mut doc = doc.clone();
        edit(&mut doc);
        let options = craft_pdf::cos::SaveOptions { object_streams: false, ..craft_pdf::cos::SaveOptions::default() };
        open(craft_pdf::cos::write_incremental(&doc, &options).unwrap())
    }

    fn at(num: u32) -> ObjRef {
        ObjRef { num, generation: 0 }
    }

    /// From review on #6763: a FieldMDP reference's `/Data` points at the catalog (ISO 32000-2
    /// Table 256). A lock that covers the signature's own field compares its value, reference and
    /// all, and the catalog holds the form: adding a signature in a new field afterwards rewrites
    /// the form, which is not a change to the locked field. The catalog is compared by reference,
    /// as pages are. Its own field's appearance is still compared.
    #[test]
    fn a_reference_to_the_catalog_is_not_followed_into_the_form() {
        let lock = "/Action /Include /Fields [(Signature2)]";
        let old = open(write_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm 7 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Annots [4 0 R] >>",
            &format!(
                "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Signature2) /Rect [0 0 100 50] /P 3 0 R /F 4 /V 5 0 R /AP << /N 6 0 R >> /Lock << /Type /SigFieldLock {lock} >> >>"
            ),
            &format!(
                "<< /Type /Sig /SubFilter /adbe.pkcs7.detached /ByteRange [0 10 20 10] /Contents <00> /Reference [<< /Type /SigRef /TransformMethod /FieldMDP /TransformParams << /Type /TransformParams {lock} /V /1.2 >> /Data 1 0 R >>] >>"
            ),
            "<< /Type /XObject /Subtype /Form /BBox [0 0 100 50] /Length 0 >>
stream

endstream",
            "<< /Fields [4 0 R] /SigFlags 3 >>",
        ]));
        let field = super::super::listing::sig_fields(&old).into_iter().find(|f| f.name == "Signature2").unwrap();
        let value = field.signature(&old).unwrap();
        // A second signature in a new top-level field, and the form's resources rewritten.
        let signed_again = revised(&old, |doc| {
            let mut v = Dict::new();
            v.set(b"Type".to_vec(), Object::name("Sig"));
            v.set(b"Contents".to_vec(), Object::String(PdfString::literal(vec![0])));
            let v = doc.add(Object::Dict(v));
            let mut w = Dict::new();
            w.set(b"Type".to_vec(), Object::name("Annot"));
            w.set(b"Subtype".to_vec(), Object::name("Widget"));
            w.set(b"FT".to_vec(), Object::name("Sig"));
            w.set(b"T".to_vec(), Object::String(PdfString::text("Signature1")));
            w.set(b"Rect".to_vec(), Object::Array(vec![Object::Int(0); 4]));
            w.set(b"P".to_vec(), Object::Ref(at(3)));
            w.set(b"V".to_vec(), Object::Ref(v));
            let w = doc.add(Object::Dict(w));
            doc.update_dict(at(7), |form| {
                form.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(at(4)), Object::Ref(w)]));
                form.set(b"DR".to_vec(), Object::Dict(dict(vec![("Font", Object::Dict(Dict::new()))])));
            })
            .unwrap();
            doc.update_dict(at(3), |page| page.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(at(4)), Object::Ref(w)]))).unwrap();
        });
        assert_eq!(locked_fields(&signed_again, &old, &field, &value), Locked::Kept);
        // The locked field's own widget repainted is still a change.
        let repainted = revised(&old, |doc| {
            doc.update_dict(at(4), |w| w.set(b"AP".to_vec(), Object::Dict(dict(vec![("N", Object::Null)])))).unwrap();
        });
        assert_eq!(locked_fields(&repainted, &old, &field, &value), Locked::Changed);
    }

    /// More locks than are read is a lock that can't be read.
    #[test]
    fn too_many_locks_are_unchecked() {
        let doc = Document::new_empty();
        let one = field_mdp("All", &[]).get(b"Reference").and_then(Object::as_array).cloned().unwrap();
        let many = vec![one[0].clone(); MAX_RULES + 1];
        assert!(rules(&doc, &sig_field(None), &dict(vec![("Reference", Object::Array(many))])).is_err());
    }
}
