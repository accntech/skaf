//! MathML presentation markup for document import and export.

use skaf_docs_model::math::{Arg, MAX_DEPTH, MNode, parse_interchange_linear as parse_linear, to_interchange_linear as to_linear};

mod presentation;
mod write;

#[cfg(test)]
mod tests;

pub const NS: &str = "http://www.w3.org/1998/Math/MathML";
pub const UNICODEMATH: &str = "application/x-unicodemath";
pub const MAX_NODES: usize = 20_000;

// Store at most this much decoded markup, including attributes and text.
const MAX_BYTES: usize = 4 * 1024 * 1024;

pub type El = skaf_docs_xml::Element<Item>;

#[derive(Clone, Debug, PartialEq)]
pub enum Item<Text = String> {
    El(skaf_docs_xml::Element<Self>),
    Text(Text),
    /// Literal character data has no entity references to decode.
    Literal(Text),
}

impl<T: AsRef<str>> skaf_docs_xml::Content for Item<T> {
    type Text<'a>
        = String
    where
        T: 'a;
    fn as_element(&self) -> Option<&skaf_docs_xml::Element<Self>> {
        if let Self::El(branch) = self { Some(branch) } else { None }
    }

    fn read_text(nodes: &[Self]) -> String {
        let mut remaining = MAX_BYTES;
        let mut output = String::new();
        collect_text(nodes, &mut remaining, &mut output);
        output
    }
}

#[test]
fn a_borrowed_equation_never_splits_a_code_point_at_the_budget() {
    let mut content = String::from("prefix:");
    let leaf = skaf_docs_xml::Element { children: vec![Item::Text("xα")], ..Default::default() };
    let nodes = [Item::El(leaf), Item::Text("β")];
    let mut remaining = 2;
    collect_text(&nodes, &mut remaining, &mut content);
    assert_eq!(content, "prefix:x");
}

trait MathTag {
    fn tag(&self) -> &str;
}

impl MathTag for El {
    fn tag(&self) -> &str {
        local(&self.name)
    }
}

fn collect_text<T: AsRef<str>>(mut pending: &[Item<T>], bytes: &mut usize, output: &mut String) {
    let mut resume = Vec::new();
    let mut available = MAX_NODES * 4;
    while *bytes > 0 && available > 0 {
        let Some((item, rest)) = pending.split_first() else {
            let Some(siblings) = resume.pop() else { break };
            pending = siblings;
            continue;
        };
        available -= 1;
        pending = rest;
        match item {
            Item::Text(part) | Item::Literal(part) => output.push_str(take_prefix(part.as_ref(), bytes)),
            Item::El(child) if resume.len() < MAX_DEPTH && !child.children.is_empty() => {
                resume.push(rest);
                pending = &child.children;
            }
            Item::El(_) => {}
        }
    }
}

fn take_prefix<'a>(source: &'a str, bytes: &mut usize) -> &'a str {
    let size = source.floor_char_boundary((*bytes).min(source.len()));
    *bytes -= size;
    &source[..size]
}

pub fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, suffix)| suffix)
}

/// Extract the first equation from XML or an HTML clipboard fragment.
/// Build only the equation, so unrelated HTML does not need a DOM.
pub fn parse(xml: &str) -> Option<El> {
    use skaf_docs_xml::{Doctype, Event, Limits, Names, Options};
    let options = Options {
        limits: Limits { max_depth: MAX_DEPTH * 2, max_attrs: 128, ..Limits::DEFAULT },
        names: Names::Local,
        ns_decls: false,
        cdata: true,
        doctype: Doctype::RejectInternalSubset,
        ..Options::default()
    };

    let mut events = options.events(xml.as_bytes());
    let mut stack: Vec<El> = Vec::new();
    let mut skip = 0usize;
    let mut cap = MAX_NODES + 1;
    let mut bytes = MAX_BYTES;
    for _ in 0..MAX_NODES * 8 {
        let event = match events.next() {
            Ok(Some(event)) => event,
            Ok(None) | Err(_) => break,
        };
        let literal = matches!(event, Event::CData(_));
        match event {
            Event::Start { mut name, attrs } => {
                if stack.is_empty() && !name.eq_ignore_ascii_case("math") {
                    continue;
                }
                if skip != 0 || stack.len() > MAX_DEPTH || cap == 0 || bytes == 0 {
                    skip += 1;
                    continue;
                }
                let cost = name
                    .len()
                    .saturating_add(attrs.iter().fold(0usize, |total, (key, value)| total.saturating_add(key.len()).saturating_add(value.len())));
                if cost > bytes {
                    skip += 1;
                    continue;
                }
                bytes -= cost;
                cap -= 1;
                name.make_ascii_lowercase();
                stack.push(El { name, attrs, children: Vec::new() });
            }
            Event::Text(mut data) | Event::CData(mut data) if skip == 0 && bytes != 0 => {
                if let Some(el) = stack.last_mut() {
                    let size = take_prefix(&data, &mut bytes).len();
                    if size != 0 {
                        data.truncate(size);
                        el.push(if literal { Item::Literal(data) } else { Item::Text(data) });
                    }
                }
            }
            Event::End { .. } if skip != 0 => skip -= 1,
            Event::End { .. } => {
                if let Some(child) = stack.pop() {
                    if let Some(parent) = stack.last_mut() {
                        parent.push(Item::El(child));
                    } else {
                        return Some(child);
                    }
                }
            }
            _ => {}
        }
    }
    // Clipboard fragments can end inside an equation.
    let mut result = stack.pop()?;
    while let Some(mut parent) = stack.pop() {
        parent.push(Item::El(result));
        result = parent;
    }
    Some(result)
}

pub fn read(math: &El) -> Option<(String, bool)> {
    let display = [("display", "block"), ("mode", "display")]
        .into_iter()
        .any(|(key, mode)| math.attr(key).is_some_and(|value| value.eq_ignore_ascii_case(mode)));
    let mut unicode = None;
    let mut latex = None;
    if let Some(semantics) = math.elements().take(MAX_NODES).find(|child| child.tag() == "semantics") {
        for annotation in semantics.elements().take(MAX_NODES).filter(|child| child.tag() == "annotation") {
            if let Some(encoding) = annotation.attr("encoding") {
                if unicode.is_none() && encoding.eq_ignore_ascii_case(UNICODEMATH) {
                    unicode = Some(annotation);
                }
                if latex.is_none() && encoding.as_bytes().windows(3).any(|chars| chars.eq_ignore_ascii_case(b"tex")) {
                    latex = Some(annotation);
                }
            }
            if unicode.is_some() && latex.is_some() {
                break;
            }
        }
    }
    let mut source = unicode.map(El::text).filter(|value| !value.trim().is_empty()).unwrap_or_else(|| {
        let presentation = to_tree(math);
        if presentation.is_empty() {
            latex
                .map(|annotation| {
                    let text = annotation.text();
                    to_linear(&skaf_docs_model::math_latex::parse_latex(&text))
                })
                .unwrap_or_default()
        } else {
            to_linear(&presentation)
        }
    });
    source.retain(|ch| !ch.is_control());
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() == source.len() { Some((source, display)) } else { Some((trimmed.to_owned(), display)) }
}

pub fn to_tree(math: &El) -> Arg {
    presentation::decode(math)
}

pub fn to_mathml(nodes: &[MNode], display: bool, linear: &str) -> String {
    write::encode(nodes, display, linear)
}

pub fn linear_to_mathml(linear: &str, display: bool) -> String {
    to_mathml(&parse_linear(linear), display, linear)
}

// Unicode combining marks and their display equivalents in MathML operators.
const ACCENT_MARKS: &[(char, char)] = &[
    ('\u{0300}', '`'),
    ('\u{0301}', '´'),
    ('\u{0302}', '^'),
    ('\u{0303}', '~'),
    ('\u{0304}', '¯'),
    ('\u{0305}', '‾'),
    ('\u{0306}', '˘'),
    ('\u{0307}', '˙'),
    ('\u{0308}', '¨'),
    ('\u{030A}', '˚'),
    ('\u{030C}', 'ˇ'),
    ('\u{20D0}', '↼'),
    ('\u{20D1}', '⇀'),
    ('\u{20D6}', '←'),
    ('\u{20D7}', '→'),
    ('\u{20E1}', '↔'),
];

#[test]
fn literal_math_text_remains_distinct_from_decoded_entities() {
    let doc = parse("<math><mi><![CDATA[a&b]]>&amp;c</mi></math>").unwrap();
    let ident = doc.elements().next().unwrap();
    assert_eq!(ident.text(), "a&b&c");
    assert!(matches!(ident.children.first(), Some(Item::Literal(_))));
}
