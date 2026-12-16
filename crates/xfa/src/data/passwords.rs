use super::import::datasets_packet;
use super::merge::Op;
use super::path::{data_path, parse_datasets_packet};
use super::values::{Want, path_of, text_of, with_template};
use super::write::{datasets_stream_ref, rewrite};
use super::{DataNode, DataPath, Document, MAX_DEPTH, Node, ObjRef, Object, SomIndices, Template, Ui, XfaError};

/// How deep the AcroForm field tree is walked for password fields: as deep as the form's own
/// field walk (`baya_pdf_forms::fields`), which is what editing and dataset synchronization see.
const MAX_ACRO_DEPTH: usize = 64;

/// The SOM path and default value of every AcroForm text field with the Password flag (bit 14,
/// `1 << 13`) in `doc`, for static XFA forms whose password fields set the flag in the AcroForm
/// dictionary. `None` when the walk was cut short at [`MAX_ACRO_DEPTH`]: which branch is cut
/// depends on the order the tree is visited in, so a field the form's own walk reaches may have
/// been missed, and the caller can't tell that no password field is left.
fn acro_password_fields(doc: &Document) -> Option<Vec<(String, String)>> {
    use std::collections::{HashMap, hash_map::Entry};
    use std::sync::Arc;
    #[derive(Default, PartialEq, Eq)]
    struct Inherited {
        name: String,
        kind: Option<Vec<u8>>,
        flags: i64,
        default: Option<String>,
    }
    #[derive(Default)]
    struct Walk {
        visited: HashMap<ObjRef, Arc<Inherited>>,
        deferred: HashMap<ObjRef, Arc<Inherited>>,
        passwords: Vec<(String, String)>,
        work: usize,
    }
    impl Walk {
        fn visit(&mut self, doc: &Document, list: &[Object], context: &Arc<Inherited>, depth: usize) -> Option<()> {
            self.work = self.work.checked_add(list.len()).filter(|&n| n <= 1 << 20)?;
            for id in list.iter().filter_map(Object::as_ref) {
                if depth > MAX_ACRO_DEPTH {
                    if let Some(prior) = self.deferred.insert(id, Arc::clone(context))
                        && prior != *context
                    {
                        return None;
                    }
                    continue;
                }
                let Entry::Vacant(slot) = self.visited.entry(id) else { continue };
                slot.insert(Arc::clone(context));
                let object = doc.get(id);
                let Some(dict) = object.as_dict() else { continue };
                let segment = text_of(doc, dict, b"T");
                let name = match segment {
                    Some(segment) if !context.name.is_empty() => format!("{}.{segment}", context.name),
                    Some(segment) => segment,
                    None => context.name.clone(),
                };
                let next = Arc::new(Inherited {
                    name,
                    kind: dict.name(b"FT").map(<[u8]>::to_vec).or_else(|| context.kind.clone()),
                    flags: dict.int(b"Ff").unwrap_or(context.flags),
                    default: text_of(doc, dict, b"DV").or_else(|| context.default.clone()),
                });
                let kids = dict.get(b"Kids").map(|o| doc.resolve(o));
                let list = kids.as_deref().and_then(Object::as_array).map(Vec::as_slice).unwrap_or_default();
                if next.flags & (1 << 13) != 0
                    && next.kind.as_deref() == Some(b"Tx")
                    && !list.iter().filter_map(Object::as_ref).any(|id| doc.get(id).as_dict().is_some_and(|d| d.contains(b"T")))
                {
                    let som = text_of(doc, dict, crate::pdf::SOM_KEY).unwrap_or_else(|| next.name.clone());
                    if !som.is_empty() {
                        self.passwords.push((som, next.default.clone().unwrap_or_default()));
                    }
                }
                if !list.is_empty() {
                    self.visit(doc, list, &next, depth + 1)?;
                }
            }
            Some(())
        }
    }
    let form = doc.root().and_then(|root| doc.get(root).as_dict()?.get(b"AcroForm").map(|v| doc.resolve(v)));
    let fields = form.as_deref().and_then(Object::as_dict).and_then(|d| d.get(b"Fields")).map(|v| doc.resolve(v));
    let mut walk = Walk::default();
    if let Some(list) = fields.as_deref().and_then(Object::as_array) {
        walk.visit(doc, list, &Arc::default(), 0)?;
    }
    walk.deferred.into_iter().all(|(id, path)| walk.visited.get(&id) == Some(&path)).then_some(walk.passwords)
}

/// The `Want` entries needed to restore password fields in `doc`'s datasets packet to their
/// defaults (or empty when they have no default).
///
/// The packet is read as the datasets writer reads it ([`parse_datasets_packet`]): a packet the
/// writer can't read holds no value it wrote, so there is nothing typed in it to clear. An error
/// when the password fields can't all be found (a field tree deeper than the field walk reaches):
/// the save is refused rather than written with a typed password left in the data.
fn password_dataset_wants(doc: &Document) -> Result<Vec<Want>, XfaError> {
    if datasets_stream_ref(doc).is_none() {
        return Ok(Vec::new());
    }
    let acro = acro_password_fields(doc).ok_or_else(|| {
        XfaError::Malformed(
            "the form's fields nest too deeply to find every password field, so typed passwords could not be removed from its XFA data".into(),
        )
    })?;
    let Ok(Some(packet)) = datasets_packet(doc) else { return Ok(Vec::new()) };
    let Some(data) = parse_datasets_packet(&packet) else { return Ok(Vec::new()) };
    struct Scan<'a> {
        data: &'a DataNode,
        seen: std::collections::HashSet<DataPath>,
        wants: Vec<Want>,
        remaining: usize,
    }
    impl Scan<'_> {
        fn spend(&mut self) -> Result<(), XfaError> {
            self.remaining = self
                .remaining
                .checked_sub(1)
                .ok_or_else(|| XfaError::TooLarge("the form has too many instances to check every password field".into()))?;
            Ok(())
        }
        fn collect(&mut self, tpl: Option<&Template>, som: String, default: impl FnOnce() -> String) {
            let path = path_of(tpl, &som);
            if path.is_empty() || self.seen.contains(&path) {
                return;
            }
            let current = self.data.value_at(&path);
            self.seen.insert(path.clone());
            if let Some(text) = current.filter(|value| !value.is_empty()) {
                let replacement = default();
                if text != replacement {
                    self.wants.push(Want { som, path, text: replacement, ensure: false });
                }
            }
        }
        fn subform(&mut self, tpl: &Template, sf: &crate::model::Subform, parent: &str, index: usize, depth: usize) -> Result<(), XfaError> {
            let name = sf.common.name.as_deref();
            let count = name.filter(|_| sf.occur.max != Some(1)).map_or(0, |name| self.data.count(&data_path(tpl, parent), name));
            for i in 0..count.max(crate::layout::instance_count(&sf.occur, count)) {
                if i > 0 {
                    self.spend()?;
                }
                let som = crate::script::child_som(parent, name, index + i);
                self.nodes(tpl, &sf.children, &som, depth + 1)?;
            }
            Ok(())
        }
        fn nodes(&mut self, tpl: &Template, children: &[Node], parent: &str, depth: usize) -> Result<(), XfaError> {
            if depth > MAX_DEPTH && !children.is_empty() {
                return Err(XfaError::TooLarge("the template nests too deeply to check every password field".into()));
            }
            let siblings = SomIndices::of(children);
            for (at, node) in children.iter().enumerate() {
                self.spend()?;
                let index = siblings.at(at);
                match node {
                    Node::Area(area) => {
                        self.nodes(tpl, &area.children, &crate::script::child_som(parent, area.common.name.as_deref(), index), depth + 1)?
                    }
                    Node::Subform(sf) => self.subform(tpl, sf, parent, index, depth)?,
                    Node::Field(field) if field.ui == Ui::PasswordEdit => {
                        let som = crate::script::child_som(parent, field.common.name.as_deref().or(Some("field")), index);
                        self.collect(Some(tpl), som, || field.value.plain().map(|v| field.saved_value(v.trim())).unwrap_or_default());
                    }
                    _ => {}
                }
            }
            Ok(())
        }
    }
    with_template(doc, None, |tpl| {
        let mut scan = Scan { data: &data, seen: Default::default(), wants: Vec::new(), remaining: crate::script::MAX_FORM_NODES };
        if let Some(tpl) = tpl {
            scan.spend()?;
            scan.subform(tpl, &tpl.root, "", 0, 0)?;
            if let Some(set) = &tpl.root.page_set {
                for (i, area) in set.areas.iter().enumerate() {
                    let prefix = area.name.as_deref().map_or_else(|| format!("#pageArea[{i}]"), |name| format!("{name}[0]"));
                    scan.nodes(tpl, &area.items, &prefix, 1)?;
                }
            }
        }
        for (som, default) in acro {
            scan.collect(tpl, som, || default);
        }
        Ok(scan.wants)
    })
}

/// Whether any XFA password field (`<passwordEdit/>` or an AcroForm text field with the Password
/// flag) holds a value in `doc`'s datasets packet beyond its default (#3944). A form whose
/// password fields can't all be found counts as holding some, so that clearing them
/// ([`clear_password_values`]) reports why the document can't be written without them.
pub fn has_password_values(doc: &Document) -> bool {
    !password_dataset_wants(doc).is_ok_and(|w| w.is_empty())
}

/// Clear typed password values from `doc`'s XFA datasets packet (restoring a template default
/// where the field has one, else emptying the element), replacing the datasets stream in place
/// (#3944). Returns how many password fields were cleared in the datasets.
pub fn clear_password_values(doc: &mut Document) -> Result<usize, XfaError> {
    let reset = password_dataset_wants(doc)?;
    let count = reset.len();
    if count != 0 {
        let stream = datasets_stream_ref(doc);
        let saved = rewrite(doc, &[Op::Values(&reset)], stream)?;
        if !(saved.written && password_dataset_wants(doc)?.is_empty()) {
            let reason = saved.warnings.into_iter().next().unwrap_or_else(|| "the XFA datasets password values could not be cleared".into());
            return Err(XfaError::Malformed(reason));
        }
    }
    Ok(count)
}
