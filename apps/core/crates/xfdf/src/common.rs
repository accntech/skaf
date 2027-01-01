use std::fmt::Write as _;

use super::{DataError, Dict, Document, Object};

pub(crate) const MAX_DEPTH: usize = 64;
pub(crate) const MAX_XFDF_TEXT: usize = 64 << 20;
pub(crate) const MAX_XML_DEPTH: usize = 1_024;

#[derive(Clone, Copy)]
enum TagText {
    Markup,
    Quoted(u8),
}

pub(crate) fn xml_nesting_depth(mut text: &str) -> usize {
    let mut open = 0usize;
    let mut peak = 0;
    while let Some((_, rest)) = text.split_once('<') {
        let special = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>"), ("!", ">")];
        if let Some((tag, end)) = special.into_iter().find(|(start, _)| rest.starts_with(start)) {
            text = rest[tag.len()..].split_once(end).map_or("", |(_, tail)| tail);
            continue;
        }
        if rest.starts_with('/') {
            open = open.saturating_sub(1);
            text = rest.split_once('>').map_or("", |(_, tail)| tail);
            continue;
        }
        peak = peak.max(open + 1);
        let mut tag = TagText::Markup;
        let end = rest.bytes().position(|byte| {
            match (tag, byte) {
                (TagText::Quoted(c), value) if c == value => tag = TagText::Markup,
                (TagText::Markup, b'\'' | b'"') => tag = TagText::Quoted(byte),
                (TagText::Markup, b'>') => return true,
                _ => {}
            }
            false
        });
        let Some(end) = end else { break };
        if !rest[..end].trim_end().ends_with('/') {
            open += 1;
        }
        text = &rest[end + 1..];
    }
    peak
}

pub(crate) fn check_form_xml_depth(text: &str) -> Result<(), DataError> {
    let depth = xml_nesting_depth(text);
    if depth > MAX_XML_DEPTH { Err(DataError::Malformed(format!("XML nesting is {depth} levels deep; limit {MAX_XML_DEPTH}"))) } else { Ok(()) }
}

pub(crate) fn parse_form_xml(text: &str) -> Result<craft_xml::El, craft_xml::Error> {
    let mut config = craft_xml::Options { strict: true, doctype: craft_xml::Doctype::Reject, ..Default::default() };
    config.limits.max_depth = MAX_XML_DEPTH;
    config.limits.max_nodes = 2_000_000;
    config.parse(text.as_bytes())
}

fn fragments(el: &craft_xml::El) -> impl Iterator<Item = &str> {
    el.children.iter().filter_map(|child| match child {
        craft_xml::Node::Text(value) => Some(value.as_str()),
        _ => None,
    })
}

pub(crate) fn el_text(el: &craft_xml::El) -> String {
    fragments(el).collect()
}

pub(crate) use craft_xml::esc_attr as esc;

pub(super) fn attr(output: &mut String, name: &str, value: &str) {
    let _ = write!(output, " {name}=\"{}\"", esc(value));
}

pub(crate) fn n(value: f64) -> String {
    let mut digits = format!("{value:.4}");
    let keep = digits.trim_end_matches('0').trim_end_matches('.').len();
    digits.truncate(keep);
    if digits == "-0" {
        digits.remove(0);
    }
    digits
}

pub(crate) fn hex(color: &[f64]) -> Option<String> {
    let mut result = String::from("#");
    let components = match *color {
        [gray] => [gray; 3],
        [red, green, blue] => [red, green, blue],
        [cyan, magenta, yellow, black] => [cyan, magenta, yellow].map(|ink| (1.0 - black) * (1.0 - ink)),
        _ => return None,
    };
    for channel in components {
        write!(&mut result, "{:02X}", (255.0 * channel.clamp(0.0, 1.0)).round() as u8).ok()?;
    }
    Some(result)
}

pub(crate) fn parse_hex(value: &str) -> Option<[f64; 3]> {
    let digits = value.trim().trim_start_matches('#').as_bytes();
    let [r0, r1, g0, g1, b0, b1] = *digits else { return None };
    let channel = |high: u8, low: u8| Some(f64::from(16 * char::from(high).to_digit(16)? + char::from(low).to_digit(16)?) / 255.0);
    Some([channel(r0, r1)?, channel(g0, g1)?, channel(b0, b1)?])
}

pub(crate) fn nums_of(doc: &Document, object: Option<&Object>) -> Vec<f64> {
    let Some(array) = object.map(|entry| doc.resolve(entry)) else { return Vec::new() };
    array.as_array().into_iter().flatten().filter_map(|entry| doc.resolve(entry).as_f64()).collect()
}

pub(crate) fn rect_strict(doc: &Document, object: Option<&Object>) -> Option<[f64; 4]> {
    let array = doc.resolve(object?);
    let [a, b, c, d] = array.as_array()?.as_slice() else { return None };
    let finite = |object| doc.resolve(object).as_f64().filter(|x| x.is_finite());
    Some([finite(a)?, finite(b)?, finite(c)?, finite(d)?])
}

pub(crate) fn quad_has_area(quad: &[f64; 8]) -> bool {
    let ([anchor, p, q, r], _) = quad.as_chunks::<2>() else { return false };
    let vectors = [p, q, r].map(|coord| [coord[0] - anchor[0], coord[1] - anchor[1]]);
    for (i, [x, y]) in vectors.into_iter().enumerate() {
        for [u, v] in &vectors[i + 1..] {
            let determinant = x * v - y * u;
            if determinant != 0.0 && determinant.is_finite() {
                return true;
            }
        }
    }
    false
}

pub(crate) fn text_of(doc: &Document, dict: &Dict, key: &[u8]) -> Option<String> {
    match doc.resolve(dict.get(key)?).as_ref() {
        Object::Name(name) => Some(forms::name_text(name)),
        Object::String(value) => Some(value.to_text()),
        _ => None,
    }
}

pub(crate) fn csv(text: &str) -> Vec<f64> {
    text.split([',', ';', ' '])
        .filter_map(|token| token.trim().parse::<f64>().ok())
        .map(|value| value.is_finite().then_some(value))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

pub(crate) fn arr(values: &[f64]) -> Object {
    Object::Array(values.iter().copied().map(Object::Real).collect())
}

fn name_start(c: char) -> bool {
    // XML 1.0 NameStartChar, omitting ":" for an unprefixed name.
    const RANGES: &[(u32, u32)] = &[
        (0x41, 0x5a),
        (0x5f, 0x5f),
        (0x61, 0x7a),
        (0xc0, 0xd6),
        (0xd8, 0xf6),
        (0xf8, 0x2ff),
        (0x370, 0x37d),
        (0x37f, 0x1fff),
        (0x200c, 0x200d),
        (0x2070, 0x218f),
        (0x2c00, 0x2fef),
        (0x3001, 0xd7ff),
        (0xf900, 0xfdcf),
        (0xfdf0, 0xfffd),
        (0x10000, 0xeffff),
    ];
    let code = u32::from(c);
    RANGES.get(RANGES.partition_point(|&(_, end)| end < code)).is_some_and(|&(start, _)| start <= code)
}

fn ncname_letter(c: char) -> bool {
    c.is_alphabetic() && name_start(c)
}

fn ncname_alphanumeric(c: char) -> bool {
    c.is_alphanumeric() && (name_start(c) || matches!(c, '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}'))
}

pub(crate) fn xml_name(name: &str) -> String {
    let mut tag = String::with_capacity(name.len() + 1);
    if name.is_empty() || name.starts_with(['-', '.']) || name.starts_with(ncname_alphanumeric) && !name.starts_with(ncname_letter) {
        tag.push('_');
    }
    tag.extend(name.chars().map(|c| match c {
        '_' | '-' | '.' => c,
        c if ncname_alphanumeric(c) => c,
        _ => '_',
    }));
    tag
}

pub(crate) fn walk_xfdf(
    node: &craft_xml::El,
    prefix: &str,
    values: &mut Vec<(String, Vec<String>)>,
    depth: usize,
    spent: &mut usize,
) -> Result<(), DataError> {
    type Fields<'a> = std::iter::FilterMap<std::slice::Iter<'a, craft_xml::Node>, fn(&'a craft_xml::Node) -> Option<&'a craft_xml::El>>;
    fn next_fields(root: &craft_xml::El) -> Fields<'_> {
        root.children.iter().filter_map(|node| match node {
            craft_xml::Node::El(element) if element.local() == "field" => Some(element),
            _ => None,
        })
    }
    let mut path = prefix.to_owned();
    let mut stack = vec![(next_fields(node), path.len(), depth)];
    while let Some((mut children, truncate, level)) = stack.pop() {
        if level > MAX_DEPTH {
            return Err(DataError::Malformed(format!("XFDF fields nest more than {MAX_DEPTH} deep")));
        }
        path.truncate(truncate);
        let Some(field) = children.next() else { continue };
        stack.push((children, truncate, level));
        let Some(name) = field.attr("name") else { continue };
        let requested = truncate.saturating_add(usize::from(truncate != 0)).saturating_add(name.len());
        charge(spent, requested)?;
        if truncate != 0 {
            path.push('.');
        }
        path.push_str(name);
        let mut content = Vec::new();
        let mut container = false;
        for child in field.elements() {
            match child.local() {
                "field" | "value-richtext" => container = true,
                "value" => {
                    charge(spent, fragments(child).map(str::len).fold(0, usize::saturating_add))?;
                    content.push(el_text(child));
                }
                _ => {}
            }
        }
        if !content.is_empty() || !container {
            charge(spent, requested)?;
            values.push((path.clone(), content));
        }
        stack.push((next_fields(field), requested, level + 1));
    }
    Ok(())
}

fn charge(spent: &mut usize, amount: usize) -> Result<(), DataError> {
    let total = spent.saturating_add(amount);
    if total > MAX_XFDF_TEXT {
        Err(DataError::Malformed(format!("the file expands to more than {} MiB of field names and values", MAX_XFDF_TEXT >> 20)))
    } else {
        *spent = total;
        Ok(())
    }
}
