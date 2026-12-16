//! Pictures a template links instead of embedding (`<image href="…">`). Since XFA 2.6 a form
//! keeps them in its PDF: each image file is a stream holding the file's bytes, named in the
//! `XFAImages` name tree of the catalog's `Names` dictionary by the URI the template writes (XFA
//! 3.3 pp. 257–258, "Storing Images Inside PDF"). Only that tree is looked in: as the spec warns,
//! a form that isn't trusted must not have its links followed outside the file.

use std::collections::HashMap;

use craft_pdf::cos::{Document, ObjRef, Object};

use crate::model::{Field, Node, Subform, Template, Value};

/// Most nodes of the name tree visited, and most names kept from it.
const MAX_TREE_NODES: usize = 4096;
const MAX_NAMES: usize = 4096;
/// Most name-and-value pairs looked at, a name repeated counted each time (only a new name is
/// kept, so [`MAX_NAMES`] alone doesn't end a `Names` array that repeats one).
const MAX_PAIRS: usize = 4 * MAX_NAMES;
/// Longest name kept, in bytes: a template's link is a short path or URI, and a longer name
/// could only be matched by an equally long link.
const MAX_NAME_LEN: usize = 4096;
/// Deepest the name tree is followed.
const MAX_DEPTH: usize = 32;
/// Largest picture taken from the file, as for a picture written into the template. Small in
/// tests, so a test can pass it.
#[cfg(not(test))]
const MAX_IMAGE: usize = 32 << 20;
#[cfg(test)]
const MAX_IMAGE: usize = 512;
/// Most bytes of pictures taken from the file in all, each place a picture is used counted (a
/// picture is held once per place). Small in tests, so a test can reach it.
#[cfg(not(test))]
const MAX_TOTAL: usize = 128 << 20;
#[cfg(test)]
const MAX_TOTAL: usize = 1 << 10;
/// Deepest the template is walked.
const MAX_TEMPLATE_DEPTH: usize = 256;

/// `f` of `o`, a reference followed. A direct object is lent as it is, not copied: a tree's
/// arrays can be as long as the file allows.
fn with_resolved<R>(doc: &Document, o: &Object, f: impl FnOnce(&Object) -> R) -> R {
    match o {
        Object::Ref(_) => f(&doc.resolve(o)),
        other => f(other),
    }
}

fn terminal_ref(doc: &Document, o: &Object) -> Option<ObjRef> {
    let mut id = o.as_ref()?;
    let mut seen = [id; 33];
    for i in 0..seen.len() {
        if seen[..i].contains(&id) {
            return None;
        }
        seen[i] = id;
        match doc.get(id).as_ref() {
            Object::Ref(next) => id = *next,
            _ => return Some(id),
        }
    }
    None
}

/// The `XFAImages` name tree: each name, as text, and the object it names.
fn names(doc: &Document) -> HashMap<String, Object> {
    let Some(root) = doc.root() else { return HashMap::new() };
    let catalog = doc.resolve(&Object::Ref(root));
    let Some(dict) = catalog.as_dict().and_then(|d| d.get(b"Names")) else { return HashMap::new() };
    with_resolved(doc, dict, |names| {
        let Some(tree) = names.as_dict().and_then(|d| d.get(b"XFAImages")) else { return HashMap::new() };
        let mut lookup = Walk { doc, out: HashMap::new(), seen: HashMap::new(), visited: 0, pairs: 0 };
        lookup.node(tree, 0);
        lookup.out
    })
}

/// A walk of the name tree, borrowing each node from its resolved owner: nothing of the tree
/// is copied but the names kept, and only the branch being walked is held.
struct Walk<'a> {
    doc: &'a Document,
    out: HashMap<String, Object>,
    seen: HashMap<ObjRef, usize>,
    visited: usize,
    /// Pairs looked at so far, repeats included.
    pairs: usize,
}

impl Walk<'_> {
    fn full(&self) -> bool {
        self.visited >= MAX_TREE_NODES || self.out.len() >= MAX_NAMES || self.pairs >= MAX_PAIRS
    }

    fn node(&mut self, node: &Object, depth: usize) {
        if depth > MAX_DEPTH || self.full() {
            return;
        }
        self.visited += 1;
        if node.as_ref().is_some() {
            let Some(id) = terminal_ref(self.doc, node) else { return };
            let shallowest = self.seen.entry(id).or_insert(usize::MAX);
            if *shallowest <= depth {
                return;
            }
            *shallowest = depth;
        }
        let doc = self.doc;
        with_resolved(doc, node, |node| {
            let Some(dict) = node.as_dict() else { return };
            for key in [b"Names".as_slice(), b"Kids"] {
                let Some(list) = dict.get(key) else { continue };
                with_resolved(doc, list, |resolved| {
                    if key == b"Names" {
                        self.pairs(resolved);
                    } else if let Some(children) = resolved.as_array() {
                        for child in children {
                            if self.full() {
                                break;
                            }
                            self.node(child, depth + 1);
                        }
                    }
                });
            }
        });
    }

    fn pairs(&mut self, pairs: &Object) {
        let Some(array) = pairs.as_array() else { return };
        for chunk in array.chunks(2).take(MAX_PAIRS.saturating_sub(self.pairs)) {
            if self.out.len() == MAX_NAMES {
                break;
            }
            self.pairs += 1;
            let [name, value] = chunk else { break };
            let key = with_resolved(self.doc, name, |key| key.as_string().filter(|raw| raw.bytes.len() <= MAX_NAME_LEN).map(|raw| raw.to_text()));
            if let Some(key) = key {
                self.out.entry(key).or_insert_with(|| value.clone());
            }
        }
    }
}

/// Pictures found so far by their link, read from the file once each.
struct Found<'a> {
    doc: &'a Document,
    names: HashMap<String, Object>,
    read: HashMap<String, Option<Vec<u8>>>,
    /// Bytes of the pictures in `read`, and of the copies put in places: each at most
    /// [`MAX_TOTAL`], however many names the tree holds.
    kept: usize,
    total: usize,
    warned_total: bool,
    warnings: Vec<String>,
}

impl Found<'_> {
    /// A copy of the picture linked as `href` for one more place, when the file holds it and the
    /// pictures kept and the copies so far leave room for it under [`MAX_TOTAL`].
    fn get(&mut self, href: &str) -> Option<Vec<u8>> {
        if !self.read.contains_key(href) {
            let max = MAX_TOTAL.saturating_sub(self.kept);
            let data = if max == 0 {
                if self.names.contains_key(href) {
                    self.over_total();
                }
                None
            } else {
                self.load(href).and_then(|bytes| {
                    if bytes.len() > max {
                        self.over_total();
                        None
                    } else {
                        self.kept += bytes.len();
                        Some(bytes)
                    }
                })
            };
            self.read.insert(href.into(), data);
        }
        let bytes = self.read.get(href)?.as_ref()?;
        if bytes.len() > MAX_TOTAL.saturating_sub(self.total) {
            self.over_total();
            return None;
        }
        self.total += bytes.len();
        Some(bytes.clone())
    }

    fn over_total(&mut self) {
        if !std::mem::replace(&mut self.warned_total, true) {
            self.warnings.push("the pictures the form keeps in the file take too much memory in all; the rest are left out".into());
        }
    }

    /// Bytes of the pictures read so far and kept for reuse.
    #[cfg(test)]
    fn kept(&self) -> usize {
        self.read.values().flatten().map(Vec::len).sum()
    }

    fn load(&mut self, href: &str) -> Option<Vec<u8>> {
        let source = self.doc.resolve(self.names.get(href)?);
        let Object::Stream(stream) = source.as_ref() else { return None };
        stream
            .decoded_within(MAX_IMAGE)
            .inspect_err(|_| self.warnings.push(format!("a picture the form keeps in the file ({href}) could not be read; it is left out")))
            .ok()
    }

    fn value(&mut self, v: &mut Value) {
        if let Value::Image { data, href: Some(href), .. } = v
            && data.is_empty()
            && let Some(found) = self.get(href)
        {
            *data = found;
        }
    }

    fn field(&mut self, f: &mut Field) {
        self.value(&mut f.value);
        if let Some(c) = f.caption.as_mut() {
            self.value(&mut c.value);
        }
    }

    fn subform(&mut self, root: &mut Subform, depth: usize) {
        enum Work<'a> {
            Form(&'a mut Subform, usize),
            Nodes(&'a mut [Node], usize),
        }
        let mut work = vec![Work::Form(root, depth)];
        while let Some(task) = work.pop() {
            match task {
                Work::Form(form, level) => {
                    work.push(Work::Nodes(&mut form.children, level));
                    if let Some(set) = &mut form.page_set {
                        work.extend(set.areas.iter_mut().rev().map(|a| Work::Nodes(&mut a.items, level + 1)));
                    }
                }
                Work::Nodes(nodes, level) if level <= MAX_TEMPLATE_DEPTH => {
                    let Some((first, tail)) = nodes.split_first_mut() else { continue };
                    if !tail.is_empty() {
                        work.push(Work::Nodes(tail, level));
                    }
                    match first {
                        Node::Area(area) => work.push(Work::Nodes(&mut area.children, level + 1)),
                        Node::Subform(form) => work.push(Work::Form(form, level + 1)),
                        Node::Draw(draw) => self.value(&mut draw.value),
                        Node::Field(field) => self.field(field),
                        Node::ExclGroup(group) => group.fields.iter_mut().for_each(|field| self.field(field)),
                    }
                }
                _ => {}
            }
        }
    }
}

/// Give the pictures `tpl` links to (and doesn't embed) the data `doc` keeps for them. A link
/// the file holds nothing for stays empty. What couldn't be read is returned as warnings.
pub fn resolve(tpl: &mut Template, doc: &Document) -> Vec<String> {
    resolve_found(tpl, doc).map(|f| f.warnings).unwrap_or_default()
}

fn resolve_found<'a>(tpl: &mut Template, doc: &'a Document) -> Option<Found<'a>> {
    let mut output = Found { doc, names: names(doc), read: HashMap::new(), kept: 0, total: 0, warned_total: false, warnings: Vec::new() };
    if output.names.is_empty() {
        return None;
    }
    output.subform(&mut tpl.root, 0);
    let mut seen = std::collections::HashSet::new();
    output.warnings.retain(|warning| seen.insert(warning.clone()));
    Some(output)
}

/// [`resolve`], and the bytes of pictures it held for reuse at the end.
#[cfg(test)]
pub(crate) fn resolve_keeping(tpl: &mut Template, doc: &Document) -> (Vec<String>, usize) {
    resolve_found(tpl, doc).map_or((Vec::new(), 0), |f| (f.warnings.clone(), f.kept()))
}

#[cfg(test)]
mod tests {
    use craft_pdf::cos::{Dict, Document, Object, PdfString, Stream};

    use super::resolve;
    use crate::model::{Common, Draw, Node, Subform, Template, Value};

    #[test]
    fn resolve_follows_chained_indirect_references_in_xfa_images_name_tree() {
        let mut doc = Document::new_empty();
        let img_stream = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"PNGDATA".to_vec())));
        let img_alias = doc.add(Object::Ref(img_stream));

        let key_obj = doc.add(Object::String(PdfString::literal(b"logo.png".to_vec())));
        let key_alias = doc.add(Object::Ref(key_obj));

        let pairs_arr = doc.add(Object::Array(vec![Object::Ref(key_alias), Object::Ref(img_alias)]));
        let pairs_alias = doc.add(Object::Ref(pairs_arr));

        let mut leaf_dict = Dict::new();
        leaf_dict.set(b"Names".to_vec(), Object::Ref(pairs_alias));
        let leaf_obj = doc.add(Object::Dict(leaf_dict));
        let leaf_alias = doc.add(Object::Ref(leaf_obj));

        let cycle_a = doc.add(Object::Null);
        let cycle_b = doc.add(Object::Ref(cycle_a));
        doc.set(cycle_a, Object::Ref(cycle_b));

        let tree_obj = doc.add(Object::Null);
        let tree_alias = doc.add(Object::Ref(tree_obj));
        let kids_arr = doc.add(Object::Array(vec![Object::Ref(tree_alias), Object::Ref(cycle_a), Object::Ref(leaf_alias)]));
        let kids_alias = doc.add(Object::Ref(kids_arr));

        let mut tree_dict = Dict::new();
        tree_dict.set(b"Kids".to_vec(), Object::Ref(kids_alias));
        doc.set(tree_obj, Object::Dict(tree_dict));

        let mut names_dict = Dict::new();
        names_dict.set(b"XFAImages".to_vec(), Object::Ref(tree_alias));
        let names_obj = doc.add(Object::Dict(names_dict));
        let names_alias = doc.add(Object::Ref(names_obj));

        let root_ref = doc.root().expect("empty document has a root");
        let mut catalog = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        catalog.set(b"Names".to_vec(), Object::Ref(names_alias));
        let real_catalog = doc.add(Object::Dict(catalog));
        doc.set(root_ref, Object::Ref(real_catalog));

        let mut tpl = Template {
            root: Subform {
                children: vec![Node::Draw(Box::new(Draw {
                    common: Common::default(),
                    value: Value::Image { content_type: "image/png".into(), data: Vec::new(), href: Some("logo.png".into()) },
                }))],
                ..Subform::default()
            },
            ..Template::default()
        };

        let warnings = resolve(&mut tpl, &doc);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            tpl.root.children.first(),
            Some(&Node::Draw(Box::new(Draw {
                common: Common::default(),
                value: Value::Image { content_type: "image/png".into(), data: b"PNGDATA".to_vec(), href: Some("logo.png".into()) },
            })))
        );
    }

    #[test]
    fn shallower_branch_walks_kids_of_node_first_seen_at_max_depth() {
        let mut doc = Document::new_empty();
        let img_stream = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"PNGDATA".to_vec())));
        let mut leaf_dict = Dict::new();
        leaf_dict.set(b"Names".to_vec(), Object::Array(vec![Object::String(PdfString::literal(b"deep.png".to_vec())), Object::Ref(img_stream)]));
        let leaf_ref = doc.add(Object::Dict(leaf_dict));

        let mut shared_dict = Dict::new();
        shared_dict.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(leaf_ref)]));
        let shared_ref = doc.add(Object::Dict(shared_dict));

        // Build a 31-node chain under Kids[0] so `shared_ref` is first visited at depth 32
        // (where `leaf_ref` at depth 33 is skipped), then referenced directly at depth 1.
        let mut chain = shared_ref;
        for _ in 0..31 {
            let mut d = Dict::new();
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(chain)]));
            chain = doc.add(Object::Dict(d));
        }

        let mut root_tree = Dict::new();
        root_tree.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(chain), Object::Ref(shared_ref)]));
        let root_tree_ref = doc.add(Object::Dict(root_tree));

        let mut names_dict = Dict::new();
        names_dict.set(b"XFAImages".to_vec(), Object::Ref(root_tree_ref));
        let names_ref = doc.add(Object::Dict(names_dict));

        let root_ref = doc.root().expect("empty document has a root");
        let mut catalog = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        catalog.set(b"Names".to_vec(), Object::Ref(names_ref));
        doc.set(root_ref, Object::Dict(catalog));

        let mut tpl = Template {
            root: Subform {
                children: vec![Node::Draw(Box::new(Draw {
                    common: Common::default(),
                    value: Value::Image { content_type: "image/png".into(), data: Vec::new(), href: Some("deep.png".into()) },
                }))],
                ..Subform::default()
            },
            ..Template::default()
        };

        let warnings = resolve(&mut tpl, &doc);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            tpl.root.children.first(),
            Some(&Node::Draw(Box::new(Draw {
                common: Common::default(),
                value: Value::Image { content_type: "image/png".into(), data: b"PNGDATA".to_vec(), href: Some("deep.png".into()) },
            })))
        );
    }
}
