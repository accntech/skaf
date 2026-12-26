use crate::value;
use std::borrow::Cow;

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Text(String),
    Comment(String),
    Pi { target: String, data: String },
    CData(String),
    El(El),
}
/// Ordered markup shared by XML and embedded dialects. The child type
/// determines which node kinds are valid and how text content is read.
#[derive(Debug, Clone, PartialEq)]
pub struct Element<Child> {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Child>,
}

pub type El = Element<Node>;

impl<C> Default for Element<C> {
    fn default() -> Self {
        Self { name: String::new(), attrs: Vec::new(), children: Vec::new() }
    }
}

pub trait Content: Sized {
    type Text<'a>
    where
        Self: 'a;
    fn as_element(&self) -> Option<&Element<Self>>;
    fn read_text(nodes: &[Self]) -> Self::Text<'_>;
}

impl<C: Content> Element<C> {
    pub fn elements(&self) -> impl Iterator<Item = &Self> {
        self.children.iter().filter_map(C::as_element)
    }

    pub fn text(&self) -> C::Text<'_> {
        C::read_text(&self.children)
    }
}

impl Content for Node {
    type Text<'a> = Cow<'a, str>;

    fn as_element(&self) -> Option<&El> {
        if let Self::El(child) = self { Some(child) } else { None }
    }

    fn read_text(nodes: &[Self]) -> Cow<'_, str> {
        let mut parts = nodes.iter().filter_map(|node| match node {
            Self::Text(data) | Self::CData(data) => Some(data.as_str()),
            _ => None,
        });
        let first = parts.next().unwrap_or_default();
        let Some(second) = parts.next() else { return Cow::Borrowed(first) };
        let mut out = String::with_capacity(first.len() + second.len());
        out.push_str(first);
        out.push_str(second);
        out.extend(parts);
        Cow::Owned(out)
    }
}

impl From<String> for Node {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}
impl From<El> for Node {
    fn from(value: El) -> Self {
        Self::El(value)
    }
}
impl From<&str> for Node {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

pub trait Pat: Copy {
    fn matches(self, name: &str) -> bool;
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Local<'a>(pub &'a str);
pub(crate) fn parts(name: &str) -> (&str, &str) {
    name.split_once(':').unwrap_or(("", name))
}
pub(crate) fn declaration(name: &str) -> Option<&str> {
    if name == "xmlns" { Some("") } else { name.strip_prefix("xmlns:") }
}
impl Pat for Local<'_> {
    fn matches(self, name: &str) -> bool {
        parts(name).1 == self.0
    }
}
/// A borrowed name always matches the qualified tag exactly. Namespace
/// stripping requires the explicit Local wrapper above.
impl<T: AsRef<str> + ?Sized> Pat for &T {
    fn matches(self, name: &str) -> bool {
        name == self.as_ref()
    }
}

#[derive(Clone, Debug)]
pub struct Descendants<'a>(Vec<std::slice::Iter<'a, Node>>);
impl<'a> Iterator for Descendants<'a> {
    type Item = &'a El;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.0.last_mut()?.next() {
                Some(Node::El(child)) => {
                    if !child.children.is_empty() {
                        self.0.push(child.children.iter());
                    }
                    return Some(child);
                }
                Some(_) => continue,
                None => {
                    self.0.pop();
                }
            }
        }
    }
}

macro_rules! scalar_attr {
    ($name:ident,$ty:ty,$parse:ident) => {
        pub fn $name(&self, key: &str) -> Option<$ty> {
            value::$parse(self.attr(key)?)
        }
    };
}
impl<C> Element<C> {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }
    pub fn with_attr(mut self, name: &str, value: impl ToString) -> Self {
        self.write_attribute(name, value.to_string());
        self
    }

    fn write_attribute(&mut self, name: &str, text: String) {
        if let Some((_, value)) = self.attrs.iter_mut().find(|(key, _)| key == name) {
            *value = text;
        } else {
            if self.attrs.capacity() == 0 {
                self.attrs.reserve_exact(1);
            }
            self.attrs.push((name.to_owned(), text));
        }
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|entry| entry.0 == key).map(|entry| entry.1.as_str())
    }

    pub fn push(&mut self, node: impl Into<C>) {
        let item = node.into();
        // Many markup leaves contain one node. Vec's usual first allocation
        // of four full element slots is expensive for those leaves.
        if self.children.capacity() == 0 {
            self.children.reserve_exact(1);
        }
        self.children.push(item);
    }
}

impl El {
    pub fn with_node(mut self, node: impl Into<Node>) -> Self {
        self.push(node);
        self
    }
    pub fn with_child(self, child: El) -> Self {
        self.with_node(child)
    }
    pub fn with_text(self, text: impl Into<String>) -> Self {
        self.with_node(Node::Text(text.into()))
    }
    pub fn prefix(&self) -> &str {
        parts(&self.name).0
    }
    pub fn local(&self) -> &str {
        parts(&self.name).1
    }
    pub fn is(&self, p: impl Pat) -> bool {
        p.matches(&self.name)
    }
    pub fn ns_decls(&self) -> impl Iterator<Item = (&str, &str)> {
        self.attrs.iter().filter_map(|(k, v)| Some((declaration(k)?, v.as_str())))
    }
    fn index(&self, key: &str) -> Option<usize> {
        self.attrs.iter().position(|entry| entry.0 == key)
    }
    pub fn set_attr(&mut self, name: &str, value: impl ToString) {
        self.write_attribute(name, value.to_string());
    }
    pub fn remove_attr(&mut self, name: &str) -> Option<String> {
        let pos = self.index(name)?;
        Some(self.attrs.remove(pos).1)
    }
    pub fn attr_or_plain(&self, key: &str) -> Option<&str> {
        self.attr(key).or_else(|| self.attr(key.split_once(':')?.1))
    }
    pub fn attr_local(&self, key: &str) -> Option<&str> {
        self.attr(key).or_else(|| {
            let local = parts(key).1;
            self.attrs.iter().find_map(|(k, v)| {
                let (p, n) = k.split_once(':')?;
                (p != "xmlns" && n == local).then_some(v.as_str())
            })
        })
    }
    pub fn has_attr(&self, name: &str) -> bool {
        self.index(name).is_some()
    }
    scalar_attr!(attr_bool, bool, to_bool);
    scalar_attr!(attr_f64, f64, to_f64);
    scalar_attr!(attr_i64, i64, to_i64);
    scalar_attr!(attr_u32, u32, to_u32);
    scalar_attr!(attr_i32, i32, to_i32);
    pub fn flag(&self, key: &str, default: bool) -> bool {
        self.attr_bool(key).unwrap_or(default)
    }
    pub fn elements_mut(&mut self) -> impl Iterator<Item = &mut El> {
        self.children.iter_mut().filter_map(|n| if let Node::El(el) = n { Some(el) } else { None })
    }
    pub fn children<'a, P: Pat + 'a>(&'a self, p: P) -> impl Iterator<Item = &'a El> + 'a {
        self.elements().filter(move |e| e.is(p))
    }
    pub fn child_mut(&mut self, p: impl Pat) -> Option<&mut El> {
        self.elements_mut().find(|e| e.is(p))
    }
    pub fn child(&self, p: impl Pat) -> Option<&El> {
        self.elements().find(|e| e.is(p))
    }
    pub fn child_attr(&self, p: impl Pat, attr: &str) -> Option<&str> {
        self.child(p)?.attr(attr)
    }
    pub fn child_text(&self, p: impl Pat) -> Option<Cow<'_, str>> {
        Some(self.child(p)?.text())
    }
    pub fn path<P: Pat>(&self, keys: &[P]) -> Option<&El> {
        keys.iter().try_fold(self, |node, key| node.child(*key))
    }
    pub fn descendants(&self) -> Descendants<'_> {
        Descendants(vec![self.children.iter()])
    }
    pub fn find_all<'a, P: Pat + 'a>(&'a self, p: P) -> impl Iterator<Item = &'a El> + 'a {
        self.descendants().filter(move |e| e.is(p))
    }
    pub fn find(&self, p: impl Pat) -> Option<&El> {
        self.descendants().find(|e| e.is(p))
    }
    pub fn node_count(&self) -> usize {
        1 + self.children.len() + self.descendants().map(|el| el.children.len()).sum::<usize>()
    }
    pub fn deep_text(&self) -> String {
        let mut result = String::new();
        let mut stack = vec![self.children.iter()];
        while let Some(level) = stack.last_mut() {
            match level.next() {
                Some(Node::El(e)) => stack.push(e.children.iter()),
                Some(Node::Text(t) | Node::CData(t)) => result.push_str(t),
                None => {
                    stack.pop();
                }
                _ => {}
            }
        }
        result
    }
}
