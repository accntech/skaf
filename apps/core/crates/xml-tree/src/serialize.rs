//! Encode document trees and incremental output into one UTF-8 buffer.
use crate::{El, Node};
use std::{
    fmt::{self, Display, Write},
    num::NonZeroUsize,
};

pub const DECL_STANDALONE: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
pub const DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
pub fn is_xml_char(c: char) -> bool {
    matches!(c,'\t'|'\n'|'\r'|' '..='\u{fffd}'|'\u{10000}'..)
}
pub fn is_name(s: &str) -> bool {
    fn first(c: char) -> bool {
        matches!(c,':'|'_'|'A'..='Z'|'a'..='z'|'\u{c0}'..='\u{d6}'|'\u{d8}'..='\u{f6}'|'\u{f8}'..='\u{2ff}'|'\u{370}'..='\u{37d}'|'\u{37f}'..='\u{1fff}'|'\u{200c}'..='\u{200d}'|'\u{2070}'..='\u{218f}'|'\u{2c00}'..='\u{2fef}'|'\u{3001}'..='\u{d7ff}'|'\u{f900}'..='\u{fdcf}'|'\u{fdf0}'..='\u{fffd}'|'\u{10000}'..='\u{effff}')
    }
    let mut chars = s.chars();
    chars.next().is_some_and(first) && chars.all(|c| first(c) || matches!(c,'0'..='9'|'.'|'-'|'·'|'\u{300}'..='\u{36f}'|'\u{203f}'..='\u{2040}'))
}
fn encode(out: &mut String, s: &str, attr: bool) {
    let mut start = 0;
    for (i, c) in s.char_indices() {
        let escaped = match c {
            '"' if attr => "&quot;",
            '\t' if attr => "&#9;",
            '\n' if attr => "&#10;",
            '\r' => "&#13;",
            '<' => "&lt;",
            '>' => "&gt;",
            '&' => "&amp;",
            _ if is_xml_char(c) => continue,
            _ => "",
        };
        out.push_str(&s[start..i]);
        out.push_str(escaped);
        start = i + c.len_utf8();
    }
    out.push_str(&s[start..]);
}
pub fn push_esc(out: &mut String, s: &str) {
    encode(out, s, false);
}
pub fn push_esc_attr(out: &mut String, s: &str) {
    encode(out, s, true);
}
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    push_esc(&mut out, s);
    out
}
pub fn esc_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    push_esc_attr(&mut out, s);
    out
}
struct Quoted<'a>(&'a mut String);
impl Write for Quoted<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.reserve(s.len());
        encode(self.0, s, true);
        Ok(())
    }
}
fn attribute(out: &mut String, key: &str, value: impl Display) {
    if is_name(key) {
        let checkpoint = out.len();
        out.push(' ');
        out.push_str(key);
        out.push_str("=\"");
        if write!(Quoted(out), "{value}").is_err() {
            out.truncate(checkpoint);
            return;
        }
        out.push('"');
    }
}
fn pi(out: &mut String, target: &str, data: &str) {
    if is_name(target) && !target.eq_ignore_ascii_case("xml") && !data.contains("?>") && data.chars().all(is_xml_char) {
        let space = if data.is_empty() { "" } else { " " };
        let _ = write!(out, "<?{target}{space}{data}?>");
    }
}
fn cdata(out: &mut String, text: &str) {
    out.push_str("<![CDATA[");
    let mut tail = 0;
    for c in text.chars().filter(|c| is_xml_char(*c)) {
        if c == '>' && tail >= 2 {
            out.push_str("]]><![CDATA[");
        }
        if c == ']' {
            tail += 1;
        } else {
            tail = 0;
        }
        out.push(c);
    }
    out.push_str("]]>");
}
fn pad(out: &mut String, indent: Option<&str>, depth: usize) {
    if let Some(unit) = indent {
        for _ in 0..depth {
            out.push_str(unit);
        }
    }
}
enum Step<'a> {
    Begin(&'a El, Option<&'a str>, usize),
    Content(std::slice::Iter<'a, Node>, Option<&'a str>, usize),
    Finish(&'a str, Option<&'a str>, usize, usize, bool),
}
fn render(out: &mut String, root: &El, indent: Option<&str>, depth: usize) {
    let mut steps = Vec::with_capacity(8);
    steps.push(Step::Begin(root, indent, depth));
    while let Some(step) = steps.pop() {
        match step {
            Step::Begin(el, style, d) => {
                if !is_name(&el.name) {
                    continue;
                }
                pad(out, style, d);
                out.push('<');
                out.push_str(&el.name);
                for (k, v) in &el.attrs {
                    attribute(out, k, v);
                }
                let marker = out.len();
                out.push('>');
                let block = style.is_some() && el.children.iter().all(|n| matches!(n, Node::El(_)));
                if block {
                    out.push('\n');
                }
                steps.push(Step::Finish(&el.name, style, d, marker, block));
                steps.push(Step::Content(el.children.iter(), if block { style } else { None }, d + 1));
            }
            Step::Content(mut children, style, d) => {
                let Some(n) = children.next() else {
                    continue;
                };
                steps.push(Step::Content(children, style, d));
                match n {
                    Node::El(el) => steps.push(Step::Begin(el, style, d)),
                    Node::Text(s) => push_esc(out, s),
                    Node::CData(s) => cdata(out, s),
                    Node::Pi { target, data } => pi(out, target, data),
                    Node::Comment(s) => {
                        if !s.contains("--") && !s.ends_with('-') && s.chars().all(is_xml_char) {
                            let _ = write!(out, "<!--{s}-->");
                        }
                    }
                }
            }
            Step::Finish(name, style, d, marker, block) => {
                if out.len() == marker + 1 + usize::from(block) {
                    out.truncate(marker);
                    out.push_str("/>");
                } else {
                    if block {
                        pad(out, style, d);
                    }
                    let _ = write!(out, "</{name}>");
                }
                if style.is_some() {
                    out.push('\n');
                }
            }
        }
    }
}
impl El {
    pub fn write_xml_pretty(&self, out: &mut String, indent: &str) {
        render(out, self, Some(indent), 0);
    }
    pub fn write_xml(&self, out: &mut String) {
        render(out, self, None, 0);
    }
    fn serialized(&self, indent: Option<&str>) -> String {
        // Estimate only the opening tag. A large discarded subtree must not
        // force an allocation proportional to untrusted document contents.
        let header = self
            .attrs
            .iter()
            .take(16)
            .fold(self.name.len(), |size, (key, value)| size.saturating_add(key.len()).saturating_add(value.len()).saturating_add(4));
        let mut buf = String::with_capacity(header.min(4096) + 16);
        render(&mut buf, self, indent, 0);
        buf
    }

    pub fn to_xml_pretty(&self, indent: &str) -> String {
        self.serialized(Some(indent))
    }

    pub fn to_xml(&self) -> String {
        self.serialized(None)
    }
}

#[derive(Default, Debug)]
pub struct Writer {
    buf: String,
    indent: Option<String>,
    stack: Vec<String>,
    scope: WriteScope,
}

#[derive(Default, Debug)]
enum WriteScope {
    #[default]
    Emitting,
    Suppressed(NonZeroUsize),
}

impl WriteScope {
    fn emitting(&self) -> bool {
        matches!(self, Self::Emitting)
    }

    fn suppress_child(&mut self) {
        *self = Self::Suppressed(match self {
            Self::Emitting => NonZeroUsize::MIN,
            Self::Suppressed(depth) => depth.checked_add(1).expect("XML nesting overflow"),
        });
    }

    fn close_suppressed(&mut self) -> bool {
        let Self::Suppressed(depth) = *self else {
            return false;
        };
        *self = NonZeroUsize::new(depth.get() - 1).map_or(Self::Emitting, Self::Suppressed);
        true
    }
}

enum OpeningTag<'w> {
    Pending(&'w str),
    Suppressed,
}

pub struct Tag<'w> {
    owner: &'w mut Writer,
    opening: OpeningTag<'w>,
}
impl Tag<'_> {
    pub fn attr(self, key: &str, value: impl Display) -> Self {
        if matches!(self.opening, OpeningTag::Pending(_)) {
            attribute(&mut self.owner.buf, key, value);
        }
        self
    }
    pub fn attrs(self, items: &[(&str, &str)]) -> Self {
        if matches!(self.opening, OpeningTag::Pending(_)) {
            for &(name, value) in items {
                if is_name(name) {
                    let output = &mut self.owner.buf;
                    output.push(' ');
                    output.push_str(name);
                    output.push_str("=\"");
                    push_esc_attr(output, value);
                    output.push('"');
                }
            }
        }
        self
    }
    pub fn attr_opt(self, key: &str, value: Option<impl Display>) -> Self {
        match value {
            Some(v) => self.attr(key, v),
            None => self,
        }
    }
    pub fn empty(self) {
        if matches!(self.opening, OpeningTag::Pending(_)) {
            self.owner.buf.push_str("/>");
            self.owner.newline();
        }
    }
    pub fn open(self) {
        match self.opening {
            OpeningTag::Pending(name) => {
                self.owner.buf.push('>');
                self.owner.newline();
                self.owner.stack.push(name.to_owned());
            }
            OpeningTag::Suppressed => self.owner.scope.suppress_child(),
        }
    }
    pub fn text(self, text: &str) {
        if let OpeningTag::Pending(name) = self.opening {
            self.owner.buf.push('>');
            self.owner.text(text);
            let _ = write!(self.owner.buf, "</{name}>");
            self.owner.newline();
        }
    }
}
impl Writer {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn pretty(indent: &str) -> Self {
        Self { indent: Some(indent.to_owned()), ..Self::new() }
    }
    pub fn document() -> Self {
        let mut w = Self::new();
        w.decl(true);
        w
    }
    pub fn decl(&mut self, standalone: bool) {
        self.buf.push_str(if standalone { DECL_STANDALONE } else { DECL });
    }
    fn newline(&mut self) {
        if self.indent.is_some() {
            self.buf.push('\n');
        }
    }
    pub fn doctype(&mut self, name: &str) {
        if is_name(name) && self.scope.emitting() {
            let _ = writeln!(self.buf, "<!DOCTYPE {name}>");
        }
    }
    pub fn pi(&mut self, target: &str, data: &str) {
        if !self.scope.emitting() {
            return;
        }
        let len = self.buf.len();
        pi(&mut self.buf, target, data);
        if self.stack.is_empty() && self.buf.len() != len {
            self.buf.push('\n');
        }
    }
    pub fn tag<'w>(&'w mut self, name: &'w str) -> Tag<'w> {
        let opening = if self.scope.emitting() && is_name(name) {
            pad(&mut self.buf, self.indent.as_deref(), self.stack.len());
            self.buf.push('<');
            self.buf.push_str(name);
            OpeningTag::Pending(name)
        } else {
            OpeningTag::Suppressed
        };
        Tag {
            owner: self,
            opening,
        }
    }
    fn start<'w>(&'w mut self, name: &'w str, attrs: &[(&str, &str)]) -> Tag<'w> {
        let tag = self.tag(name);
        if attrs.is_empty() { tag } else { tag.attrs(attrs) }
    }

    pub fn empty(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.start(name, attrs).empty();
    }
    pub fn leaf(&mut self, name: &str, attrs: &[(&str, &str)], text: &str) {
        self.start(name, attrs).text(text);
    }
    pub fn open(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.start(name, attrs).open();
    }
    pub fn close(&mut self) {
        if self.scope.close_suppressed() {
            return;
        }
        if let Some(key) = self.stack.pop() {
            pad(&mut self.buf, self.indent.as_deref(), self.stack.len());
            let _ = write!(self.buf, "</{key}>");
            self.newline();
        }
    }
    pub fn text(&mut self, text: &str) {
        if self.scope.emitting() {
            push_esc(&mut self.buf, text);
        }
    }
    pub fn cdata(&mut self, text: &str) {
        if self.scope.emitting() {
            cdata(&mut self.buf, text);
        }
    }
    /// Append trusted XML only. Use text() for user input.
    pub fn raw(&mut self, xml: &str) {
        if self.scope.emitting() {
            self.buf.push_str(xml);
        }
    }
    pub fn tree(&mut self, tree: &El) {
        if self.scope.emitting() {
            render(&mut self.buf, tree, self.indent.as_deref(), self.stack.len());
        }
    }
    pub fn as_str(&self) -> &str {
        &self.buf
    }
    pub fn finish(mut self) -> String {
        self.scope = WriteScope::Emitting;
        while !self.stack.is_empty() {
            self.close();
        }
        self.buf
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.finish().into_bytes()
    }
}
