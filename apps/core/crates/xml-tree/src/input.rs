//! XML tokenization is delegated to quick-xml. Scope, name translation and
//! construction of complete or partial document trees are handled here.
use crate::{
    El, Error, Node, Pat, declaration,
    decode::{expand, normalize, reference},
    parts, to_utf8,
};
use quick_xml::{
    Reader,
    events::{BytesStart, Event as Token},
};
use std::{collections::HashSet, ops::Range};

pub const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Limits {
    pub max_depth: usize,
    pub max_input: usize,
    pub max_attrs: usize,
    pub max_attrs_total: usize,
    pub max_elements: usize,
    pub max_nodes: usize,
}
impl Limits {
    pub const DEFAULT: Self =
        Self { max_depth: 256, max_input: 256 << 20, max_attrs: 1024, max_attrs_total: 4_000_000, max_elements: usize::MAX, max_nodes: 2_000_000 };
}
impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}
#[derive(Copy, Clone, Default)]
pub enum Names<'a> {
    #[default]
    AsWritten,
    Canonical(&'a Canonical<'a>),
    Local,
}
#[derive(Copy, Clone, Debug)]
pub struct NsName<'s> {
    pub local: &'s str,
    pub parent: Option<&'s str>,
    pub uri: &'s str,
    pub prefix: &'s str,
}
pub type ElementHook<'a> = dyn Fn(&NsName<'_>) -> Option<&'static str> + 'a;
pub type AttrValueHook<'a> = dyn Fn(&str, &str, &str, &Scope<'_>) -> Option<String> + 'a;
#[derive(Copy, Clone)]
pub struct Canonical<'a> {
    pub element: Option<&'a ElementHook<'a>>,
    pub attr_value: Option<&'a AttrValueHook<'a>>,
    pub unknown: &'a str,
    pub namespaces: &'a [(&'a str, &'a str)],
}
impl<'a> Canonical<'a> {
    pub const fn new(namespaces: &'a [(&'a str, &'a str)]) -> Self {
        Self { element: None, attr_value: None, unknown: "?", namespaces }
    }
    pub fn prefix(&self, uri: &str) -> &'a str {
        self.namespaces.iter().find_map(|&(p, u)| (u == uri).then_some(p)).unwrap_or(if uri == XML_NS { "xml" } else { self.unknown })
    }
}
pub struct Scope<'s>(&'s [(String, String)]);
impl<'s> Scope<'s> {
    pub fn uri(&self, prefix: &str) -> Option<&'s str> {
        if prefix == "xml" {
            return Some(XML_NS);
        }
        let entry = self.0.iter().rfind(|entry| entry.0 == prefix)?;
        (!entry.1.is_empty()).then_some(entry.1.as_str())
    }
    fn name(&self, mode: Names<'_>, raw: &str, attr: bool, parent: Option<&str>) -> String {
        let (p, local) = parts(raw);
        let canon = match mode {
            Names::Local => return local.into(),
            Names::AsWritten => return raw.into(),
            Names::Canonical(c) => c,
        };
        if attr && p.is_empty() {
            return local.into();
        }
        let Some(uri) = self.uri(p) else {
            return local.into();
        };
        let mut prefix = canon.prefix(uri);
        if !attr && let Some(hook) = canon.element {
            prefix = hook(&NsName { uri, local, parent, prefix }).unwrap_or(prefix);
        }
        if prefix.is_empty() { local.into() } else { format!("{prefix}:{local}") }
    }
}
#[derive(Clone, Copy, Default, Eq, PartialEq, Debug)]
pub enum Doctype {
    #[default]
    Ignore,
    Reject,
    RejectInternalSubset,
}
#[derive(Clone, Copy, Default, Eq, PartialEq, Debug)]
pub enum UnknownEntity {
    Literal,
    Error,
    #[default]
    Drop,
}
#[derive(Clone, Copy)]
pub struct Options<'a> {
    pub names: Names<'a>,
    pub limits: Limits,
    pub split_depth: usize,
    pub doctype: Doctype,
    pub unknown_entity: UnknownEntity,
    pub ns_decls: bool,
    pub drop_blank_text: bool,
    pub comments: bool,
    pub pis: bool,
    pub cdata: bool,
    pub strict_end_tags: bool,
    pub strict: bool,
}
impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            names: Names::default(),
            limits: Limits::DEFAULT,
            split_depth: 2,
            doctype: Doctype::Ignore,
            unknown_entity: UnknownEntity::Drop,
            ns_decls: true,
            drop_blank_text: false,
            comments: false,
            pis: false,
            cdata: false,
            strict_end_tags: false,
            strict: false,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Event {
    Start { name: String, attrs: Vec<(String, String)> },
    End { name: String },
    Text(String),
    CData(String),
    Comment(String),
    Pi { target: String, data: String },
}
struct Level {
    label: String,
    checkpoint: usize,
}

enum RootPhase {
    BeforeRoot,
    InsideRoot,
    AfterRoot,
}

enum InputCheck {
    Ready,
    Report(Error),
}

pub struct Events<'o, 'i> {
    options: Options<'o>,
    reader: Reader<&'i [u8]>,
    range: Range<usize>,
    scope: Vec<(String, String)>,
    levels: Vec<Level>,
    root: RootPhase,
    initial_check: InputCheck,
    input: &'i [u8],
    raw_attrs: usize,
}
fn syntax(at: usize, msg: impl ToString) -> Error {
    Error::Syntax { at, msg: msg.to_string() }
}
fn blank(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
}
impl Events<'_, '_> {
    pub fn span(&self) -> Range<usize> {
        self.range.clone()
    }
    fn start(&mut self, token: BytesStart<'_>) -> Result<Event, Error> {
        let at = self.range.start;
        let cfg = self.options;
        let caps = cfg.limits;
        if self.levels.len() >= caps.max_depth {
            return Err(Error::TooDeep(caps.max_depth));
        }
        if matches!(self.root, RootPhase::AfterRoot) && cfg.strict {
            return Err(syntax(at, "more than one root element"));
        }
        if matches!(self.root, RootPhase::BeforeRoot) {
            // Even an invalid first opening tag has occupied the root position.
            self.root = RootPhase::AfterRoot;
        }
        let checkpoint = self.scope.len();
        let mut attrs = Vec::new();
        self.raw_attrs = 0;
        for item in token.attributes().with_checks(false) {
            self.raw_attrs += 1;
            if self.raw_attrs > caps.max_attrs {
                return Err(Error::TooManyAttrs(caps.max_attrs));
            }
            let a = match item {
                Ok(a) => a,
                Err(e) if cfg.strict => return Err(syntax(at, e)),
                Err(_) => continue,
            };
            let key = a.key.as_ref();
            let normalized = normalize(&a.value, true);
            let value = if normalized.contains('&') { expand(&normalized, cfg.unknown_entity, cfg.strict, at)? } else { normalized.into_owned() };
            if let Some(prefix) = declaration(key) {
                if cfg.strict || matches!(cfg.names, Names::Canonical(_)) {
                    if self.scope.len() >= caps.max_attrs {
                        return Err(Error::TooManyAttrs(caps.max_attrs));
                    }
                    if cfg.strict && self.scope[checkpoint..].iter().any(|(p, _)| p == prefix) {
                        return Err(syntax(at, "duplicate namespace"));
                    }
                    self.scope.push((prefix.into(), value.clone()));
                }
                if !cfg.ns_decls {
                    continue;
                }
            }
            attrs.push((key.to_owned(), value));
        }
        let scope = Scope(&self.scope);
        if cfg.strict && attrs.len() > 1 {
            let mut unique = HashSet::with_capacity(attrs.len());
            for (key, _) in &attrs {
                let (prefix, local) = parts(key);
                let uri = if prefix.is_empty() { None } else { scope.uri(prefix) };
                if !unique.insert((uri, if uri.is_some() { local } else { key.as_str() })) {
                    return Err(syntax(at, "duplicate attribute"));
                }
            }
        }
        let parent = self.levels.last().map(|f| f.label.as_str());
        let name = scope.name(cfg.names, token.name().as_ref(), false, parent);
        if !matches!(cfg.names, Names::AsWritten) {
            for (k, v) in &mut attrs {
                if declaration(k).is_some() {
                    continue;
                }
                *k = scope.name(cfg.names, k, true, None);
                if let Names::Canonical(c) = cfg.names
                    && let Some(hook) = c.attr_value
                    && let Some(new) = hook(&name, k, v, &scope)
                {
                    *v = new;
                }
            }
        }
        self.levels.push(Level { label: name.clone(), checkpoint });
        self.root = RootPhase::InsideRoot;
        Ok(Event::Start { name, attrs })
    }

    fn close_level(&mut self) -> Option<Event> {
        let level = self.levels.pop()?;
        self.scope.truncate(level.checkpoint);
        if self.levels.is_empty() {
            self.root = RootPhase::AfterRoot;
        }
        Some(Event::End { name: level.label })
    }

    fn forget_ancestors(&mut self) {
        if matches!(self.root, RootPhase::InsideRoot) {
            self.levels.clear();
            self.root = RootPhase::AfterRoot;
        }
    }

    fn outside(&self) -> Error {
        syntax(self.range.start, "text outside the root element")
    }
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Event>, Error> {
        if let InputCheck::Report(error) =
            std::mem::replace(&mut self.initial_check, InputCheck::Ready)
        {
            return Err(error);
        }
        let cfg = self.options;
        loop {
            let at = self.reader.buffer_position() as usize;
            let token = self.reader.read_event().map_err(|e| syntax(at, e))?;
            let end = self.reader.buffer_position() as usize;
            if end != at {
                self.range = at..end;
            }
            let inside = matches!(self.root, RootPhase::InsideRoot);
            let outside = cfg.strict && !inside;
            let event = match token {
                Token::Eof => {
                    if inside && (cfg.strict || cfg.strict_end_tags) {
                        return Err(syntax(at, "missing closing tag"));
                    }
                    return Ok(None);
                }
                Token::Start(t) | Token::Empty(t) => self.start(t)?,
                Token::End(_) => {
                    let Some(event) = self.close_level() else {
                        continue;
                    };
                    event
                }
                Token::DocType(d) => {
                    let mut reject = cfg.doctype == Doctype::Reject;
                    if cfg.doctype == Doctype::RejectInternalSubset {
                        // An external identifier can contain a quoted closing angle bracket.
                        reject = d.contains('[');
                        if !reject && d.as_bytes().iter().filter(|&&b| b == b'\'' || b == b'"').count() % 2 == 1 {
                            reject = self.input[end..].split(|&b| b == b'<').next().is_some_and(|tail| tail.contains(&b'['));
                        }
                    }
                    if reject {
                        return Err(Error::Doctype);
                    }
                    continue;
                }
                Token::GeneralRef(r) => {
                    if outside {
                        return Err(self.outside());
                    }
                    let mut text = String::new();
                    reference(&mut text, &r, cfg.unknown_entity, cfg.strict, at, false)?;
                    if text.is_empty() {
                        continue;
                    }
                    Event::Text(text)
                }
                Token::Text(t) => {
                    let text = t.as_ref();
                    if outside && !blank(text) {
                        return Err(self.outside());
                    }
                    Event::Text(normalize(text, false).into_owned())
                }
                Token::CData(t) => {
                    if outside {
                        return Err(self.outside());
                    }
                    let text = normalize(&t, false).into_owned();
                    if cfg.cdata { Event::CData(text) } else { Event::Text(text) }
                }
                Token::PI(t) if cfg.pis => Event::Pi { target: t.target().to_owned(), data: t.content().trim_start().into() },
                Token::Comment(t) if cfg.comments => Event::Comment(t.to_string()),
                _ => continue,
            };
            return Ok(Some(event));
        }
    }
}
pub fn parse(data: &[u8]) -> Result<El, Error> {
    Options::default().parse(data)
}
impl<'a> Options<'a> {
    pub fn local() -> Options<'static> {
        Options { ns_decls: false, names: Names::Local, ..Options::default() }
    }
    pub fn canonical(c: &'a Canonical<'a>) -> Self {
        Self { ns_decls: false, names: Names::Canonical(c), ..Self::default() }
    }
    #[must_use]
    pub fn strict(mut self) -> Self {
        self.strict = true;
        self.unknown_entity = UnknownEntity::Error;
        self
    }
    #[must_use]
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
    pub fn events<'i>(&self, data: &'i [u8]) -> Events<'a, 'i> {
        let mut reader = Reader::from_reader(data);
        let config = reader.config_mut();
        config.check_end_names = self.strict || self.strict_end_tags;
        config.allow_unmatched_ends = !config.check_end_names;
        config.expand_empty_elements = true;
        config.allow_dangling_amp = !self.strict;
        let initial_check = if data.len() > self.limits.max_input {
            InputCheck::Report(Error::TooLarge(self.limits.max_input))
        } else if self.strict {
            match std::str::from_utf8(data) {
                Ok(_) => InputCheck::Ready,
                Err(error) => InputCheck::Report(Error::Encoding(error.valid_up_to())),
            }
        } else {
            InputCheck::Ready
        };
        Events {
            reader,
            options: *self,
            range: 0..0,
            scope: Vec::new(),
            levels: Vec::new(),
            root: RootPhase::BeforeRoot,
            initial_check,
            input: data,
            raw_attrs: 0,
        }
    }
    pub fn first_start(&self, data: &[u8], pat: impl Pat) -> Option<El> {
        if data.len() > self.limits.max_input {
            return None;
        }
        let buf = to_utf8(data);
        let mut stream = self.events(&buf);
        // In loose HTML-like input, void elements often have no end tag.
        // A flat scan needs neither ancestors nor an unbounded stack of them.
        let flat = !self.strict && !self.strict_end_tags && !matches!(self.names, Names::Canonical(_));
        while let Some(event) = stream.next().ok()? {
            if flat {
                stream.forget_ancestors();
            }
            if let Event::Start { name, attrs } = event
                && pat.matches(&name)
            {
                return Some(El { name, attrs, children: vec![] });
            }
        }
        None
    }
    pub fn parse(&self, data: &[u8]) -> Result<El, Error> {
        self.parse_streaming(data, &[], |_| Ok(()))
    }
    pub fn parse_streaming<E: From<Error>>(&self, data: &[u8], split: &[&str], each: impl FnMut(El) -> Result<(), E>) -> Result<El, E> {
        match self.parse_streaming_partial(data, split, each) {
            (_, Some(err)) => Err(err),
            (Some(root), None) => Ok(root),
            _ => Err(Error::NoRoot.into()),
        }
    }
    pub fn parse_streaming_partial<E: From<Error>>(
        &self,
        data: &[u8],
        split: &[&str],
        each: impl FnMut(El) -> Result<(), E>,
    ) -> (Option<El>, Option<E>) {
        self.stream_selected(data, |depth, _, name| depth <= self.split_depth && split.contains(&name), each)
    }

    /// Stream direct children of a particular container at the given depth.
    /// A matching name under a different parent remains in the returned tree.
    pub fn parse_children<E: From<Error>>(
        &self,
        data: &[u8],
        depth: usize,
        parent: &str,
        child: &str,
        each: impl FnMut(El) -> Result<(), E>,
    ) -> Result<El, E> {
        self.parse_matching_children(data, depth, parent, |name| name == child, each)
    }

    /// Visit selected elements in document order, including mixed block types.
    pub fn parse_matching_children<E: From<Error>>(
        &self,
        data: &[u8],
        depth: usize,
        parent: &str,
        include: impl Fn(&str) -> bool,
        each: impl FnMut(El) -> Result<(), E>,
    ) -> Result<El, E> {
        match self.stream_selected(data, |level, owner, name| level == depth && owner == parent && include(name), each) {
            (_, Some(error)) => Err(error),
            (Some(root), None) => Ok(root),
            _ => Err(Error::NoRoot.into()),
        }
    }

    fn stream_selected<E: From<Error>>(
        &self,
        data: &[u8],
        select: impl Fn(usize, &str, &str) -> bool,
        mut each: impl FnMut(El) -> Result<(), E>,
    ) -> (Option<El>, Option<E>) {
        if data.len() > self.limits.max_input {
            return (None, Some(Error::TooLarge(self.limits.max_input).into()));
        }
        let buffer = to_utf8(data);
        let mut events = self.events(&buffer);
        let mut tree = Tree::default();
        let result = (|| -> Result<(), E> {
            while let Some(event) = events.next()? {
                match event {
                    Event::Start { name, attrs } => tree.begin(El { name, attrs, children: vec![] }, events.raw_attrs, self.limits)?,
                    Event::End { .. } => {
                        let depth = tree.frames.len().saturating_sub(1);
                        let (el, before) = tree.take(self.drop_blank_text).ok_or_else(|| syntax(0, "element end has no matching start"))?;
                        if let Some((parent, _)) = tree.frames.last()
                            && select(depth, &parent.name, &el.name)
                        {
                            tree.live = before;
                            each(el)?;
                        } else {
                            tree.attach(el);
                        }
                        if depth == 0 && !self.strict {
                            break;
                        }
                    }
                    value => tree.add(value, self.limits)?,
                }
            }
            if tree.frames.is_empty() && tree.root.is_none() {
                return Err(Error::NoRoot.into());
            }
            Ok(())
        })();
        while let Some((el, _)) = tree.take(self.drop_blank_text) {
            tree.attach(el);
        }
        (tree.root, result.err())
    }
}
#[derive(Default, Clone, Copy)]
struct Usage {
    elements: usize,
    attrs: usize,
    nodes: usize,
}
#[derive(Default)]
struct Tree {
    frames: Vec<(El, Usage)>,
    root: Option<El>,
    live: Usage,
}
impl Tree {
    fn charge(&mut self, cap: usize) -> Result<(), Error> {
        if self.live.nodes >= cap {
            return Err(Error::TooManyNodes(cap));
        }
        self.live.nodes += 1;
        Ok(())
    }
    fn begin(&mut self, el: El, attrs: usize, cap: Limits) -> Result<(), Error> {
        if self.live.elements >= cap.max_elements {
            return Err(Error::TooManyElements(cap.max_elements));
        }
        if attrs > cap.max_attrs_total - self.live.attrs {
            return Err(Error::TooManyAttrsTotal(cap.max_attrs_total));
        }
        let before = self.live;
        self.charge(cap.max_nodes)?;
        self.live.elements += 1;
        self.live.attrs += attrs;
        self.frames.push((el, before));
        Ok(())
    }
    fn take(&mut self, trim: bool) -> Option<(El, Usage)> {
        let (mut el, before) = self.frames.pop()?;
        if trim && el.elements().next().is_some() && !el.children.iter().any(|n| matches!(n,Node::Text(s)|Node::CData(s) if !blank(s))) {
            let old = el.children.len();
            el.children.retain(|n| !matches!(n, Node::Text(_)));
            self.live.nodes -= old - el.children.len();
        }
        Some((el, before))
    }
    fn attach(&mut self, el: El) {
        match self.frames.last_mut() {
            Some((parent, _)) => parent.push(el),
            None => self.root = Some(el),
        }
    }
    fn add(&mut self, event: Event, limits: Limits) -> Result<(), Error> {
        let Some((el, _)) = self.frames.last_mut() else {
            return Ok(());
        };
        let node = match event {
            Event::Text(t) => {
                if let Some(Node::Text(prev)) = el.children.last_mut() {
                    prev.push_str(&t);
                    return Ok(());
                }
                Node::Text(t)
            }
            Event::Pi { target, data } => Node::Pi { target, data },
            Event::CData(t) => Node::CData(t),
            Event::Comment(t) => Node::Comment(t),
            _ => return Ok(()),
        };
        if self.live.nodes >= limits.max_nodes {
            return Err(Error::TooManyNodes(limits.max_nodes));
        }
        self.live.nodes += 1;
        el.push(node);
        Ok(())
    }
}
