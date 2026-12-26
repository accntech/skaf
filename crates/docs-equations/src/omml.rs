//! Read and write the Office Math markup used in Word and DrawingML documents.
use skaf_docs_model::{
    Rgb,
    math::{MNode, Math, MathJc},
};
use skaf_docs_xml::{Canonical, El, Limits, Options};

mod decode;
mod encode;
pub use decode::{lift_color, para_jc, read_math_pr, read_omath};
pub use encode::{W, math_pr, resolve_numbers, write_equation};

pub const MATH_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
pub const MATH_NS_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/math";
pub const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const W_NS_STRICT: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
pub const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const DRAW: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const DRAW_STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/main";
pub const NAMESPACES: &[(&str, &str)] =
    &[("m", MATH_NS), ("m", MATH_NS_STRICT), ("w", W_NS), ("w", W_NS_STRICT), ("a", DRAW), ("a", DRAW_STRICT), ("mc", MC_NS)];

pub const MAX_ELEMENTS: usize = 250_000;
const INPUT_LIMITS: Limits = Limits { max_nodes: 2 * MAX_ELEMENTS, max_elements: MAX_ELEMENTS, ..Limits::DEFAULT };

fn bracket_fragment(source: &str) -> Option<String> {
    // Declare just the namespaces guaranteed in the output host. An unknown
    // prefix or a declaration inside the fragment is parsed under XML 1.0.
    const HEAD: &str = concat!(
        r#"<equation xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" "#,
        r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
        r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
        r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">"#
    );
    let end = "</equation>";
    if source.len() > INPUT_LIMITS.max_input.saturating_sub(HEAD.len() + end.len()) {
        return None;
    }
    let mut buffer = String::with_capacity(HEAD.len() + source.len() + end.len());
    buffer.push_str(HEAD);
    buffer.push_str(source);
    buffer.push_str(end);
    Some(buffer)
}

fn canonicalize(xml: &str) -> Option<El> {
    fn select(root: El) -> Option<El> {
        if matches!(root.name.as_str(), "m:oMathPara" | "m:oMath") {
            return Some(root);
        }
        root.find("m:oMathPara").or_else(|| root.find("m:oMath")).cloned()
    }
    let namespaces = Canonical::new(NAMESPACES);
    let reader = Options::canonical(&namespaces).strict().with_limits(INPUT_LIMITS);
    if let Some(eq) = reader.parse(xml.as_bytes()).ok().and_then(select) {
        return Some(eq);
    }

    // Text exported by write_str inherits declarations from the host part.
    // Supply those declarations only for fragments with a canonical prefix.
    if !xml.as_bytes().windows(3).any(|window| window == b"<m:") {
        return None;
    }
    let wrapped = bracket_fragment(xml)?;
    let mut wrapper = reader.parse(wrapped.as_bytes()).ok()?;
    // The wrapper can supply declarations, but it must not turn multiple
    // root elements or trailing text into an accepted equation fragment.
    wrapper.children.retain(|child| match child {
        skaf_docs_xml::Node::Text(text) => !text.trim().is_empty(),
        _ => true,
    });
    if wrapper.children.len() != 1 {
        return None;
    }
    let skaf_docs_xml::Node::El(root) = wrapper.children.pop()? else { return None };
    select(root)
}

/// Extract an equation or display paragraph and normalize its namespace prefixes.
pub fn parse(xml: &str) -> Option<El> {
    canonicalize(xml)
}

/// Extract the first equation within a display paragraph, preserving its justification.
pub fn read_str(xml: &str) -> Option<Math> {
    let equation = parse(xml)?;
    if equation.name == "m:oMathPara" {
        let child = equation.find("m:oMath")?;
        Some(read_omath(child, para_jc(&equation)))
    } else {
        Some(read_omath(&equation, MathJc::default()))
    }
}

/// Write a fragment that uses the canonical math and Word namespace prefixes.
pub fn write_str(linear: &str, display: bool, math: &Math, color: Option<Rgb>) -> String {
    let mut output = W::default();
    write_equation(&mut output, linear, display, math, color);
    output.s
}

/// Write a standalone equation element with DrawingML run properties.
pub fn write_omath_drawingml(nodes: &[MNode], size_pt: f32) -> String {
    encode::drawing(nodes, size_pt)
}

fn safe_retained(source: &str) -> Option<El> {
    let rest = source.strip_prefix("<m:oMath")?;
    if !rest.starts_with(['>', ' ', '\t', '\r', '\n']) {
        return None;
    }
    let wrapped = bracket_fragment(source)?;
    // Use the tree reader first to reject hostile depth and total attributes
    // before the conforming validator allocates its node table.
    let options = Options { ns_decls: true, ..Options::default() }.strict().with_limits(INPUT_LIMITS);
    let mut wrapper = options.parse(wrapped.as_bytes()).ok()?;
    let [skaf_docs_xml::Node::El(_)] = wrapper.children.as_slice() else { return None };
    let policy = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: (2 * MAX_ELEMENTS + 2) as u32, ..roxmltree::ParsingOptions::default() };
    let checked = roxmltree::Document::parse_with_options(&wrapped, policy).ok()?;
    let mut children = checked.root_element().children();
    let eq = children.next()?;
    if children.next().is_some() || eq.tag_name().namespace() != Some(MATH_NS) || eq.tag_name().name() != "oMath" {
        return None;
    }
    match wrapper.children.pop()? {
        skaf_docs_xml::Node::El(eq) => Some(eq),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
