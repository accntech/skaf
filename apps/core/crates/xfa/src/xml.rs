//! XFA's range-preserving XML tree. Nodes are in preorder; a subtree is one contiguous slice.
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

const XML: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS: &str = "http://www.w3.org/2000/xmlns/";
const NS_LIMIT: usize = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NodeId(pub usize);
pub(crate) struct ParsingOptions {
    pub allow_dtd: bool,
    pub nodes_limit: u32,
}

#[derive(Clone)]
struct Binding {
    prefix: Arc<str>,
    uri: Arc<str>,
}
struct Scope {
    bindings: Vec<Binding>,
    logical_bytes: usize,
}
impl Scope {
    fn resolve(&self, prefix: &str, attribute: bool) -> Result<Option<Arc<str>>, String> {
        if attribute && prefix.is_empty() {
            return Ok(None);
        }
        if prefix == "xml" {
            return Ok(Some(XML.into()));
        }
        if let Some(binding) = self.bindings.iter().find(|b| b.prefix.as_ref() == prefix) {
            return Ok(Some(binding.uri.clone()));
        }
        if prefix.is_empty() { Ok(None) } else { Err(format!("undeclared namespace prefix: {prefix}")) }
    }
}
struct Name {
    uri: Option<Arc<str>>,
    local: Box<str>,
}
struct Field {
    name: Name,
    value: String,
}
struct Element {
    name: Name,
    fields: Vec<Field>,
    scope: Arc<Scope>,
    span: Range<usize>,
}
enum Entry {
    Element(Element),
    Text(String),
}
struct Record {
    entry: Entry,
    after: usize,
    children: u32,
}
pub(crate) struct Document {
    records: Vec<Record>,
}
#[derive(Clone, Copy)]
pub(crate) struct Node<'a> {
    doc: &'a Document,
    slot: usize,
}
impl PartialEq for Node<'_> {
    fn eq(&self, rhs: &Self) -> bool {
        self.slot == rhs.slot && std::ptr::eq(self.doc, rhs.doc)
    }
}
impl Eq for Node<'_> {}

#[derive(Clone, Copy)]
pub(crate) struct ExpandedName<'a> {
    local: &'a str,
    uri: Option<&'a str>,
}
impl<'a> ExpandedName<'a> {
    pub(crate) fn name(self) -> &'a str {
        self.local
    }
    pub(crate) fn namespace(self) -> Option<&'a str> {
        self.uri
    }
}
pub(crate) struct Attribute<'a>(&'a Field);
impl<'a> Attribute<'a> {
    pub(crate) fn name(&self) -> &'a str {
        &self.0.name.local
    }
    pub(crate) fn namespace(&self) -> Option<&'a str> {
        self.0.name.uri.as_deref()
    }
    pub(crate) fn value(&self) -> &'a str {
        &self.0.value
    }
}
pub(crate) struct Namespace<'a>(&'a Binding);
impl<'a> Namespace<'a> {
    pub(crate) fn name(&self) -> Option<&'a str> {
        (!self.0.prefix.is_empty()).then_some(&self.0.prefix)
    }
    pub(crate) fn uri(&self) -> &'a str {
        &self.0.uri
    }
}
pub(crate) trait AttributeKey {
    fn key(&self) -> (Option<&str>, &str);
}
impl AttributeKey for &str {
    fn key(&self) -> (Option<&str>, &str) {
        (None, self)
    }
}
impl AttributeKey for (&str, &str) {
    fn key(&self) -> (Option<&str>, &str) {
        (Some(self.0), self.1)
    }
}

fn valid_char(ch: char) -> bool {
    matches!(ch,'\t'|'\r'|'\n'|' '..='\u{d7ff}'|'\u{e000}'..='\u{fffd}'|'\u{10000}'..='\u{10ffff}')
}
fn name_start(ch: char) -> bool {
    matches!(ch,'a'..='z'|'A'..='Z'|'_'|'\u{c0}'..='\u{d6}'|'\u{d8}'..='\u{f6}'|'\u{f8}'..='\u{2ff}'|'\u{370}'..='\u{37d}'|'\u{37f}'..='\u{1fff}'|'\u{200c}'..='\u{200d}'|'\u{2070}'..='\u{218f}'|'\u{2c00}'..='\u{2fef}'|'\u{3001}'..='\u{d7ff}'|'\u{f900}'..='\u{fdcf}'|'\u{fdf0}'..='\u{fffd}'|'\u{10000}'..='\u{effff}')
}
fn qname(name: &str) -> Result<(&str, &str), String> {
    let valid = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(name_start)
            && chars.all(|ch| name_start(ch) || matches!(ch,'-'|'.'|'0'..='9'|'\u{b7}'|'\u{300}'..='\u{36f}'|'\u{203f}'..='\u{2040}'))
    };
    let (prefix, local) = match name.split_once(':') {
        Some((prefix, local)) if valid(prefix) => (prefix, local),
        Some(_) => return Err("invalid XML namespace prefix".into()),
        None => ("", name),
    };
    if !valid(local) {
        return Err("invalid XML name".into());
    }
    Ok((prefix, local))
}

struct Builder {
    records: Vec<Record>,
    stack: Vec<usize>,
    base: Arc<Scope>,
    namespace_left: usize,
    attributes_left: usize,
    text_parent: Option<usize>,
    limit: usize,
}
impl Builder {
    fn add(&mut self, entry: Entry) -> Result<usize, String> {
        let slot = self.records.len();
        if slot >= self.limit {
            return Err("nodes limit reached".into());
        }
        if let Some(&parent) = self.stack.last() {
            self.records[parent].children += 1;
        }
        self.records.push(Record { entry, after: slot + 1, children: 0 });
        Ok(slot)
    }
    fn start(&mut self, tag: &BytesStart<'_>, span: Range<usize>, empty: bool) -> Result<(), String> {
        if self.stack.len() >= crate::MAX_XML_DEPTH {
            return Err("XML depth limit exceeded".into());
        }
        if self.stack.is_empty() && !self.records.is_empty() {
            return Err("multiple XML roots".into());
        }
        let mut inherited = match self.stack.last().map(|&id| &self.records[id].entry) {
            Some(Entry::Element(parent)) => parent.scope.clone(),
            _ => self.base.clone(),
        };
        let mut declarations = Vec::new();
        let mut raw = Vec::new();
        for (index, attr) in tag.attributes().enumerate() {
            if index >= 1024 || self.attributes_left == 0 {
                return Err("XML attribute limit exceeded".into());
            }
            self.attributes_left -= 1;
            let attr = attr.map_err(|e| e.to_string())?;
            let (prefix, local) = qname(attr.key.0)?;
            if attr.value.contains('<') {
                return Err("invalid XML attribute".into());
            }
            let value = attr.normalized_value(XmlVersion::Implicit1_0).map_err(|e| e.to_string())?.into_owned();
            if !value.chars().all(valid_char) {
                return Err("invalid XML character".into());
            }
            if prefix == "xmlns" || (prefix.is_empty() && local == "xmlns") {
                let declared = if prefix.is_empty() { "" } else { local };
                if declared == "xmlns" || value == XMLNS || (declared == "xml") != (value == XML) || (!declared.is_empty() && value.is_empty()) {
                    return Err("invalid XML namespace declaration".into());
                }
                declarations.push(Binding { prefix: declared.into(), uri: value.into() });
            } else {
                raw.push((prefix, local, value));
            }
        }
        if !declarations.is_empty() {
            declarations.reverse();
            let declared: HashSet<_> = declarations.iter().map(|d| d.prefix.clone()).collect();
            declarations.extend(inherited.bindings.iter().filter(|b| !declared.contains(&b.prefix)).cloned());
            declarations.retain(|b| !b.uri.is_empty());
            let logical_bytes = declarations
                .iter()
                .fold(0usize, |n, b| n.saturating_add(2 * std::mem::size_of::<String>()).saturating_add(b.prefix.len()).saturating_add(b.uri.len()));
            inherited = Arc::new(Scope { bindings: declarations, logical_bytes });
        }
        let raw_name = tag.name();
        let (prefix, local) = qname(raw_name.0)?;
        if prefix == "xmlns" {
            return Err("reserved element prefix".into());
        }
        let name = Name { uri: inherited.resolve(prefix, false)?, local: local.into() };
        let mut bytes = inherited.logical_bytes.saturating_add(name.uri.as_deref().map_or(0, str::len));
        let mut fields = Vec::with_capacity(raw.len());
        let mut unique = HashSet::new();
        for (prefix, local, value) in raw {
            let uri = inherited.resolve(prefix, true)?;
            if !unique.insert((uri.clone(), local)) {
                return Err("duplicate expanded attribute".into());
            }
            bytes = bytes.saturating_add(uri.as_deref().map_or(0, str::len));
            fields.push(Field { name: Name { uri, local: local.into() }, value });
        }
        self.namespace_left = self.namespace_left.checked_sub(bytes).ok_or_else(|| "namespace retention budget exceeded".to_owned())?;
        self.text_parent = None;
        let id = self.add(Entry::Element(Element { name, fields, scope: inherited, span }))?;
        if !empty {
            self.stack.push(id)
        }
        Ok(())
    }
    fn text(&mut self, text: &str) -> Result<(), String> {
        let Some(&parent) = self.stack.last() else {
            return if text.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) { Ok(()) } else { Err("text outside XML root".into()) };
        };
        if !text.chars().all(valid_char) {
            return Err("invalid XML character".into());
        }
        if self.text_parent == Some(parent)
            && let Some(Record { entry: Entry::Text(prior), .. }) = self.records.last_mut()
        {
            prior.push_str(text);
            return Ok(());
        }
        self.text_parent = Some(parent);
        self.add(Entry::Text(text.to_owned()))?;
        Ok(())
    }
}

impl Document {
    #[cfg(test)]
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        Self::parse_with_options(text, ParsingOptions { allow_dtd: false, nodes_limit: u32::MAX })
    }
    pub(crate) fn parse_with_options(text: &str, options: ParsingOptions) -> Result<Self, String> {
        if text.len() > 256 << 20 {
            return Err("XML input limit exceeded".into());
        }
        let source = text.strip_prefix('\u{feff}').unwrap_or(text);
        if source.starts_with('\u{feff}') {
            return Err("multiple leading XML byte-order marks".into());
        }
        if !source.chars().all(valid_char) {
            return Err("invalid XML character".into());
        }
        let offset = text.len() - source.len();
        let mut reader = Reader::from_str(source);
        reader.config_mut().enable_all_checks(true);
        let mut builder = Builder {
            records: Vec::new(),
            stack: Vec::new(),
            base: Arc::new(Scope { bindings: Vec::new(), logical_bytes: 0 }),
            namespace_left: NS_LIMIT,
            attributes_left: 4_000_000,
            text_parent: None,
            limit: options.nodes_limit as usize,
        };
        let mut doctype = false;
        loop {
            let at = reader.buffer_position() as usize;
            let event = reader.read_event().map_err(|e| e.to_string())?;
            let end = reader.buffer_position() as usize;
            let span = at + offset..end + offset;
            match event {
                Event::Start(tag) => builder.start(&tag, span, false)?,
                Event::Empty(tag) => builder.start(&tag, span, true)?,
                Event::End(_) => {
                    let id = builder.stack.pop().ok_or_else(|| "unexpected XML end tag".to_owned())?;
                    let after = builder.records.len();
                    let record = &mut builder.records[id];
                    record.after = after;
                    if let Entry::Element(element) = &mut record.entry {
                        element.span.end = span.end;
                    }
                    builder.text_parent = None;
                }
                Event::Text(data) => {
                    let text = data.xml10_content();
                    if text.contains("]]>") {
                        return Err("invalid XML text".into());
                    }
                    builder.text(&text)?;
                }
                Event::CData(data) => {
                    if builder.stack.is_empty() {
                        return Err("CDATA outside XML element".into());
                    }
                    builder.text(&data.xml10_content())?;
                }
                Event::GeneralRef(reference) => {
                    if builder.stack.is_empty() {
                        return Err("reference outside XML element".into());
                    }
                    let ch = if let Some(ch) = reference.resolve_char_ref().map_err(|e| e.to_string())? {
                        ch
                    } else {
                        match reference.as_ref() {
                            "lt" => '<',
                            "gt" => '>',
                            "amp" => '&',
                            "quot" => '"',
                            "apos" => '\'',
                            _ => return Err("unknown XML entity".into()),
                        }
                    };
                    builder.text(ch.encode_utf8(&mut [0; 4]))?;
                }
                Event::DocType(_) if options.allow_dtd && !doctype && builder.records.is_empty() => doctype = true,
                Event::DocType(_) => return Err("DOCTYPE is not allowed".into()),
                Event::Decl(decl) => {
                    if at != 0 || !matches!(decl.version().map_err(|e| e.to_string())?.as_ref(), "1.0" | "1.1") {
                        return Err("invalid XML declaration".into());
                    }
                }
                Event::Comment(_) => {}
                Event::PI(pi) => {
                    let target = pi.target();
                    if target.eq_ignore_ascii_case("xml") {
                        return Err("invalid XML processing instruction".into());
                    }
                    qname(target)?;
                }
                Event::Eof => break,
            }
        }
        if builder.records.is_empty() || !builder.stack.is_empty() {
            return Err("missing or unclosed XML element".into());
        }
        Ok(Self { records: builder.records })
    }
    pub(crate) fn node_count(&self) -> usize {
        self.records.len()
    }
    pub(crate) fn get_node(&self, id: NodeId) -> Option<Node<'_>> {
        self.records.get(id.0).map(|_| Node { doc: self, slot: id.0 })
    }
    pub(crate) fn root_element(&self) -> Node<'_> {
        Node { doc: self, slot: 0 }
    }
    pub(crate) fn descendants(&self) -> impl Iterator<Item = Node<'_>> {
        self.root_element().descendants()
    }
}
impl<'a> Node<'a> {
    fn element(self) -> Option<&'a Element> {
        if let Entry::Element(e) = &self.doc.records[self.slot].entry { Some(e) } else { None }
    }
    pub(crate) fn id(self) -> NodeId {
        NodeId(self.slot)
    }
    pub(crate) fn document(self) -> &'a Document {
        self.doc
    }
    pub(crate) fn is_element(&self) -> bool {
        self.element().is_some()
    }
    pub(crate) fn is_text(self) -> bool {
        !self.is_element()
    }
    pub(crate) fn tag_name(self) -> ExpandedName<'a> {
        self.element().map_or(ExpandedName { local: "", uri: None }, |e| ExpandedName { local: &e.name.local, uri: e.name.uri.as_deref() })
    }
    pub(crate) fn attribute(self, key: impl AttributeKey) -> Option<&'a str> {
        let query = key.key();
        self.attributes().find(|attr| (attr.namespace(), attr.name()) == query).map(|attr| attr.value())
    }
    pub(crate) fn attributes(self) -> impl ExactSizeIterator<Item = Attribute<'a>> {
        self.element().map_or(&[][..], |e| e.fields.as_slice()).iter().map(Attribute)
    }
    pub(crate) fn namespaces(self) -> impl ExactSizeIterator<Item = Namespace<'a>> {
        self.element().map_or(&[][..], |e| e.scope.bindings.as_slice()).iter().map(Namespace)
    }
    pub(crate) fn lookup_prefix(self, uri: &str) -> Option<&'a str> {
        if uri == XML {
            return Some("xml");
        }
        self.namespaces().find(|ns| ns.uri() == uri).map(|ns| ns.name().unwrap_or(""))
    }
    pub(crate) fn lookup_namespace_uri(self, prefix: Option<&str>) -> Option<&'a str> {
        match prefix {
            Some("xml") => Some(XML),
            Some("xmlns") => Some(XMLNS),
            _ => self.namespaces().find(|ns| ns.name().unwrap_or("") == prefix.unwrap_or("")).map(|ns| ns.uri()),
        }
    }
    pub(crate) fn child_count(self) -> usize {
        self.doc.records[self.slot].children as usize
    }
    pub(crate) fn children(self) -> impl Iterator<Item = Self> {
        let stop = self.doc.records[self.slot].after;
        std::iter::successors((self.slot + 1 < stop).then_some(self.slot + 1), move |&id| {
            let next = self.doc.records[id].after;
            (next < stop).then_some(next)
        })
        .map(move |slot| Self { slot, ..self })
    }
    pub(crate) fn descendants(self) -> impl Iterator<Item = Self> {
        (self.slot..self.doc.records[self.slot].after).map(move |slot| Self { slot, ..self })
    }
    pub(crate) fn text(self) -> Option<&'a str> {
        let slot = if self.is_text() { self.slot } else { self.children().next()?.slot };
        match &self.doc.records[slot].entry {
            Entry::Text(s) => Some(s),
            _ => None,
        }
    }
    pub(crate) fn range(self) -> Range<usize> {
        self.element().map_or(0..0, |e| e.span.clone())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_dom_keeps_depth_policy_and_rejects_duplicate_attributes() {
        let nested = |depth| "<n>".repeat(depth) + &"</n>".repeat(depth);
        assert!(Document::parse(&nested(crate::MAX_XML_DEPTH)).is_ok());
        assert!(Document::parse(&nested(crate::MAX_XML_DEPTH + 1)).is_err());
        assert!(Document::parse("<r a='1' a='2'/>").is_err());
        assert!(Document::parse("<r xmlns:a='u' xmlns:b='u' a:x='1' b:x='2'/>").is_err());
        let doc = Document::parse("<r xmlns='u'><field>value</field></r>").unwrap();
        let field = doc.root_element().children().next().unwrap();
        assert_eq!(field.tag_name().namespace(), Some("u"));
        assert_eq!(field.text(), Some("value"));
    }
}
