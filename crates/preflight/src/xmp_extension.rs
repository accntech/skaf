//! PDF/A-2 6.6.2.3.3, the extension schema container schema: a packet describes each schema it
//! extends XMP with in `pdfaExtension:schemas`, a bag of schema descriptions, and each description
//! is complete.
//!
//! The schemas, their entries and their prefixes are those of PDF Association TechNote 0009, "XMP
//! Extension Schemas in PDF/A-1" (2008), section 4, for PDF/A-2 6.6.2.3.3:
//! - a schema (`pdfaSchema`, 4.3) has `schema`, `namespaceURI` and `prefix`; its `property` and
//!   `valueType` lists are optional. TechNote 0009, written for PDF/A-1, calls `schema` an
//!   optional description; PDF/A-2 requires it, as its conformance tests show;
//! - a property (`pdfaProperty`, 4.4) has `name`, `valueType`, `category` and `description`;
//! - a value type (`pdfaType`, 4.5) has `type`, `namespaceURI`, `prefix`, `description` and
//!   `field`. TechNote 0009 calls `field` optional; PDF/A-2 requires it, as its conformance tests
//!   show;
//! - a field (`pdfaField`, 4.6) has `name`, `valueType` and `description`;
//! - each of the five namespaces is written with its own prefix (`pdfaExtension`, `pdfaSchema`,
//!   `pdfaProperty`, `pdfaType`, `pdfaField`): "Unlike predefined XMP schemas, the namespace
//!   prefixes are not only preferred, but required" (4.1).
//!
//! An entry counts as present written as an element or as an attribute of the description. An
//! entry that names something is empty when it holds no value: a namespace URI or prefix, a
//! property, value type or field name, a value type reference, a property category. TechNote 0009
//! asks for names that are valid XML names (4.4, 4.6) and a category that is internal or external
//! (4.4), and an empty prefix or namespace binds nothing. The human-readable descriptions
//! (`pdfaSchema:schema` and the `description` entries) are Text and may be empty.

use crate::xmp::NsScope;
use craft_pdf::cos::ObjRef;
use craft_xml::El;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const EXTENSION: &str = "http://www.aiim.org/pdfa/ns/extension/";
const SCHEMA: &str = "http://www.aiim.org/pdfa/ns/schema#";
const PROPERTY: &str = "http://www.aiim.org/pdfa/ns/property#";
const TYPE: &str = "http://www.aiim.org/pdfa/ns/type#";
const FIELD: &str = "http://www.aiim.org/pdfa/ns/field#";

/// Each container namespace with its required prefix (TechNote 0009, 4.1).
const PREFIXES: [(&str, &str); 5] =
    [(EXTENSION, "pdfaExtension"), (SCHEMA, "pdfaSchema"), (PROPERTY, "pdfaProperty"), (TYPE, "pdfaType"), (FIELD, "pdfaField")];

/// How many findings a document's packets are read for. A document past this many has plainly
/// failed the clause, and listing every one of a hostile packet's descriptions helps nobody.
const MAX_FINDINGS: usize = 1000;
/// How much of a name the packet gives (a namespace URI, a property) a finding repeats.
const MAX_SHOWN_CHARS: usize = 200;

/// What the extension schema descriptions of a document break of 6.6.2.3.3, in the order the
/// metadata streams and their descriptions come.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Findings {
    /// Entries descriptions lack.
    pub(crate) missing: Vec<Missing>,
    /// Description namespaces written with another prefix, each once per stream and prefix.
    pub(crate) prefixes: Vec<Prefix>,
    /// `pdfaExtension:schemas` containers that aren't one `rdf:Bag` (TechNote 0009, 4.2: "bag
    /// Schema").
    pub(crate) not_bag: Vec<NotBag>,
}

/// A description without an entry it needs, or with the entry empty.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Missing {
    /// The metadata stream.
    pub(crate) object: ObjRef,
    /// The schema the description is in: its `pdfaSchema:namespaceURI`, or `#n` for the n-th
    /// schema of its container when it has none.
    pub(crate) schema: String,
    /// The property, value type or field description, when it is one of those and not the schema
    /// description itself: its `pdfaProperty:name` or `pdfaType:type`, a field as `type/name`, or
    /// `#n` for the n-th of its list when it has no name.
    pub(crate) item: Option<String>,
    /// The entry it lacks or holds empty, as `prefix:name`.
    pub(crate) entry: String,
    /// Whether the entry is there but empty, rather than absent.
    pub(crate) empty: bool,
}

/// A description namespace written with another prefix than its own.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Prefix {
    pub(crate) object: ObjRef,
    pub(crate) namespace: &'static str,
    /// The prefix it needs.
    pub(crate) own: &'static str,
    /// The prefix it is written with, empty when it is written as the default namespace.
    pub(crate) written: String,
}

/// A `pdfaExtension:schemas` container that isn't one `rdf:Bag`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NotBag {
    pub(crate) object: ObjRef,
    /// The elements it holds instead, by their names as the packet writes them, comma-separated;
    /// empty when it holds none.
    pub(crate) found: String,
}

#[derive(Clone)]
struct Element<'a> {
    el: &'a El,
    ns: NsScope<'a>,
}

impl<'a> Element<'a> {
    fn children(&self) -> impl Iterator<Item = Self> + use<'a> {
        let parent = self.ns.clone();
        self.el.elements().map(move |el| Self { el, ns: parent.child(el) })
    }

    fn children_named<'b>(&self, uri: &'b str, local: &'b str) -> impl Iterator<Item = Self> + use<'a, 'b> {
        self.children().filter(move |node| node.ns.is(node.el, uri, local))
    }

    fn members(&self) -> impl Iterator<Item = Self> + use<'a> {
        let container = self.children().find(|child| child.ns.el_ns(child.el) == Some(RDF) && matches!(child.el.local(), "Bag" | "Seq" | "Alt"));
        container
            .into_iter()
            .flat_map(|list| list.children_named(RDF, "li"))
            .map(|item| item.children_named(RDF, "Description").next().unwrap_or(item))
    }

    fn value(&self, uri: &str, field: &str) -> Option<String> {
        if let Some(node) = self.children_named(uri, field).next() {
            label(&node.el.text())
        } else {
            self.ns.attr(self.el, uri, field).and_then(label)
        }
    }

    fn missing_or_empty(&self, uri: &str, field: &str) -> Option<bool> {
        let name = matches!(field, "namespaceURI" | "prefix" | "name" | "type" | "valueType" | "category");
        if let Some(node) = self.children_named(uri, field).next() {
            let text = node.el.children.iter().all(|child| match child {
                craft_xml::Node::El(_) => false,
                craft_xml::Node::Text(text) | craft_xml::Node::CData(text) => text.trim().is_empty(),
                _ => true,
            });
            let attribute = |local| node.ns.attr(node.el, RDF, local).is_none_or(|a| a.trim().is_empty());
            (name && text && attribute("resource") && attribute("value")).then_some(true)
        } else {
            match self.ns.attr(self.el, uri, field) {
                None => Some(false),
                Some(value) if name && value.trim().is_empty() => Some(true),
                _ => None,
            }
        }
    }
}

fn label(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| shown(name))
}

fn shown(name: &str) -> String {
    match name.char_indices().nth(MAX_SHOWN_CHARS) {
        Some((limit, _)) => format!("{}…", &name[..limit]),
        None => name.to_string(),
    }
}

fn number(index: usize) -> String {
    format!("#{}", index + 1)
}

fn preorder<'a>(start: Element<'a>, mut visit: impl FnMut(&Element<'a>) -> bool) {
    let mut next = vec![start];
    while let Some(element) = next.pop() {
        if !visit(&element) {
            break;
        }
        let insertion = next.len();
        next.extend(element.children());
        next[insertion..].reverse();
    }
}

struct Required {
    uri: &'static str,
    prefix: &'static str,
    fields: &'static [&'static str],
}

const SCHEMA_REQUIRED: Required = Required { uri: SCHEMA, prefix: "pdfaSchema", fields: &["schema", "namespaceURI", "prefix"] };
const PROPERTY_REQUIRED: Required = Required { uri: PROPERTY, prefix: "pdfaProperty", fields: &["name", "valueType", "category", "description"] };
const TYPE_REQUIRED: Required = Required { uri: TYPE, prefix: "pdfaType", fields: &["type", "namespaceURI", "prefix", "description", "field"] };
const FIELD_REQUIRED: Required = Required { uri: FIELD, prefix: "pdfaField", fields: &["name", "valueType", "description"] };

impl Findings {
    pub(crate) fn add(&mut self, object: ObjRef, doc: &El) {
        let root = Element { el: doc, ns: NsScope::root().child(doc) };
        let mut prefixes = std::collections::HashSet::new();
        prefixes.extend(self.prefixes.iter().filter(|record| record.object == object).map(|record| (record.namespace, record.written.clone())));
        preorder(root, |node| {
            if !self.room() {
                return false;
            }
            if node.ns.is(node.el, EXTENSION, "schemas") {
                self.container(object, node, &mut prefixes);
            }
            self.room()
        });
    }

    fn container(&mut self, object: ObjRef, container: &Element<'_>, seen: &mut std::collections::HashSet<(&'static str, String)>) {
        preorder(container.clone(), |element| {
            let tag = std::iter::once((element.ns.el_ns(element.el), element.el.name.as_str()));
            let attributes = element.el.attrs.iter().map(|(name, _)| (element.ns.attr_ns(name), name.as_str()));
            for (uri, name) in tag.chain(attributes) {
                if !self.room() {
                    return false;
                }
                let Some(&(namespace, preferred)) = PREFIXES.iter().find(|(known, _)| Some(*known) == uri) else { continue };
                let actual = name.split_once(':').map_or("", |(prefix, _)| prefix);
                if actual != preferred {
                    let written = shown(actual);
                    if seen.insert((namespace, written.clone())) {
                        self.prefixes.push(Prefix { object, namespace, own: preferred, written });
                    }
                }
            }
            self.room()
        });
        let mut children = container.children();
        let correct = children.next().is_some_and(|first| first.ns.is(first.el, RDF, "Bag")) && children.next().is_none();
        if !correct && self.room() {
            let mut description = String::new();
            for (number, item) in container.children().enumerate() {
                if number > 0 {
                    description.push_str(", ");
                }
                description.push_str(&shown(&item.el.name));
                if description.chars().take(MAX_SHOWN_CHARS + 1).count() > MAX_SHOWN_CHARS {
                    break;
                }
            }
            self.not_bag.push(NotBag { object, found: shown(&description) });
        }
        for (index, schema) in container.members().enumerate() {
            if !self.room() {
                break;
            }
            let id = schema.value(SCHEMA, "namespaceURI").unwrap_or_else(|| number(index));
            self.missing_fields(object, &id, None, &schema, &SCHEMA_REQUIRED);
            for (index, property) in schema.children_named(SCHEMA, "property").flat_map(|node| node.members()).enumerate() {
                if !self.room() {
                    break;
                }
                let name = property.value(PROPERTY, "name").unwrap_or_else(|| number(index));
                self.missing_fields(object, &id, Some(&name), &property, &PROPERTY_REQUIRED);
            }
            for (index, typ) in schema.children_named(SCHEMA, "valueType").flat_map(|node| node.members()).enumerate() {
                if !self.room() {
                    break;
                }
                let kind = typ.value(TYPE, "type").unwrap_or_else(|| number(index));
                self.missing_fields(object, &id, Some(&kind), &typ, &TYPE_REQUIRED);
                for (index, member) in typ.children_named(TYPE, "field").flat_map(|node| node.members()).enumerate() {
                    if !self.room() {
                        break;
                    }
                    let name = member.value(FIELD, "name").unwrap_or_else(|| number(index));
                    self.missing_fields(object, &id, Some(&format!("{kind}/{name}")), &member, &FIELD_REQUIRED);
                }
            }
        }
    }

    fn room(&self) -> bool {
        self.missing.len() + self.prefixes.len() + self.not_bag.len() < MAX_FINDINGS
    }

    fn missing_fields(&mut self, object: ObjRef, schema: &str, item: Option<&str>, description: &Element<'_>, rule: &Required) {
        for field in rule.fields {
            if !self.room() {
                break;
            }
            if let Some(empty) = description.missing_or_empty(rule.uri, field) {
                self.missing.push(Missing {
                    object,
                    schema: schema.to_string(),
                    item: item.map(str::to_string),
                    entry: format!("{}:{field}", rule.prefix),
                    empty,
                });
            }
        }
    }
}
