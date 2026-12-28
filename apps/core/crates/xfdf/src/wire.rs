//! Annotation XML vocabulary for ISO 19444-1 and Skaf's supported extensions.
use std::fmt::Write as _;

use craft_xml::{El, Local, Node};

use super::common::{attr, check_form_xml_depth, csv, n, parse_form_xml, xml_nesting_depth};

const NAMESPACE: &str = "http://ns.adobe.com/xfdf/";

pub(super) const SUBTYPES: &[(&str, &str)] = &[
    ("Caret", "caret"),
    ("Circle", "circle"),
    ("FileAttachment", "fileattachment"),
    ("FreeText", "freetext"),
    ("Highlight", "highlight"),
    ("Ink", "ink"),
    ("Line", "line"),
    ("Polygon", "polygon"),
    ("PolyLine", "polyline"),
    ("Redact", "redact"),
    ("Sound", "sound"),
    ("Square", "square"),
    ("Squiggly", "squiggly"),
    ("Stamp", "stamp"),
    ("StrikeOut", "strikeout"),
    ("Text", "text"),
    ("Underline", "underline"),
];

// Position corresponds to the bit number in the PDF annotation flags.
const FLAG_NAMES: &[&str] = &["invisible", "hidden", "print", "nozoom", "norotate", "noview", "readonly", "locked", "togglenoview"];

pub(super) fn format_flags(bits: i64) -> String {
    let mut text = String::new();
    for (bit, name) in FLAG_NAMES.iter().enumerate() {
        if bits & (1 << bit) != 0 {
            if !text.is_empty() {
                text.push(',');
            }
            text.push_str(name);
        }
    }
    text
}

pub(super) fn parse_flags(text: Option<&str>) -> i64 {
    let Some(text) = text else { return 4 };
    let mut bits = 0;
    for token in text.split(',') {
        if let Some(bit) = FLAG_NAMES.iter().position(|name| name.eq_ignore_ascii_case(token.trim())) {
            bits |= 1 << bit;
        }
    }
    bits
}

pub(super) fn pairs(text: &str) -> Vec<[f64; 2]> {
    text.split(';').filter_map(|segment| csv(segment).try_into().ok()).collect()
}

pub(super) fn format_pairs(points: &[[f64; 2]]) -> String {
    let mut text = String::new();
    for [x, y] in points {
        if !text.is_empty() {
            text.push(';');
        }
        let _ = write!(text, "{},{}", n(*x), n(*y));
    }
    text
}

#[derive(Clone, Copy)]
pub(super) enum BorderStyle {
    Solid,
    Dash,
    Bevelled,
    Inset,
    Underline,
}

impl BorderStyle {
    const WIRE: [(Self, &str, &str); 5] = [
        (Self::Solid, "S", "solid"),
        (Self::Dash, "D", "dash"),
        (Self::Bevelled, "B", "bevelled"),
        (Self::Inset, "I", "inset"),
        (Self::Underline, "U", "underline"),
    ];

    pub(super) fn as_pdf_name(self) -> &'static str {
        Self::WIRE[self as usize].1
    }

    fn read(value: &str) -> Option<Self> {
        let value = if value == "beveled" { "bevelled" } else { value };
        Self::WIRE.iter().find_map(|&(style, _, name)| (name == value).then_some(style))
    }

    fn write(self) -> Option<&'static str> {
        (!matches!(self, Self::Solid)).then(|| Self::WIRE[self as usize].2)
    }
}

#[derive(Clone, Copy)]
pub(super) enum CaretSymbol {
    Paragraph,
    None,
}

impl CaretSymbol {
    pub(super) fn as_pdf_name(self) -> &'static str {
        match self {
            Self::Paragraph => "P",
            Self::None => "None",
        }
    }
}

#[derive(Default)]
pub(super) struct AnnotFormat {
    pub width: Option<f64>,
    pub border_style: Option<BorderStyle>,
    pub dashes: Option<Vec<f64>>,
    pub cloudy_intensity: Option<Option<f64>>,
    pub rotation: Option<i64>,
    pub justification: Option<i64>,
    pub fringe: Option<[f64; 4]>,
    pub leader_length: Option<f64>,
    pub leader_extend: Option<f64>,
    pub leader_offset: Option<f64>,
    pub caption: Option<bool>,
    pub caption_style: Option<String>,
    pub caption_offset: Option<[f64; 2]>,
    pub symbol: Option<CaretSymbol>,
    pub overlay_text: Option<String>,
    pub overlay_text_repeat: Option<bool>,
}

const ALIGNMENT: [&str; 3] = ["left", "centered", "right"];

fn yes_or_no(value: &str) -> Option<bool> {
    match value {
        "true" | "yes" => Some(true),
        "false" | "no" => Some(false),
        _ => None,
    }
}

pub(super) fn parse_format_attrs(xml: &El) -> AnnotFormat {
    let token = |key| xml.attr(key).map(str::trim);
    let decimal = |key| token(key)?.parse::<f64>().ok().filter(|value| value.is_finite());
    let style = token("style");
    let x = decimal("caption-offset-h");
    let y = decimal("caption-offset-v");
    let dashes = token("dashes").map(csv).filter(|pattern| pattern.iter().all(|value| *value >= 0.0) && pattern.iter().any(|value| *value > 0.0));
    let justification = match token("justification") {
        Some("0" | "left") => Some(0),
        Some("1" | "center" | "centered") => Some(1),
        Some("2" | "right") => Some(2),
        _ => None,
    };
    let symbol = match token("symbol") {
        Some("P" | "paragraph") => Some(CaretSymbol::Paragraph),
        Some("None" | "none") => Some(CaretSymbol::None),
        _ => None,
    };
    AnnotFormat {
        width: decimal("width"),
        border_style: style.and_then(BorderStyle::read),
        dashes,
        cloudy_intensity: (style == Some("cloudy")).then(|| Some(decimal("intensity").unwrap_or(1.0).clamp(0.0, 2.0))),
        rotation: token("rotation").and_then(|value| value.parse::<i32>().ok()).map(i64::from),
        justification,
        fringe: token("fringe").and_then(|values| csv(values).try_into().ok()),
        leader_length: decimal("leaderLength"),
        leader_extend: decimal("leaderExtend").filter(|value| *value >= 0.0),
        leader_offset: decimal("leader-offset").filter(|value| *value >= 0.0),
        caption: token("caption").and_then(yes_or_no),
        caption_style: token("caption-style").filter(|value| ["Inline", "Top"].contains(value)).map(str::to_owned),
        caption_offset: (x.is_some() || y.is_some()).then(|| [x.unwrap_or_default(), y.unwrap_or_default()]),
        symbol,
        overlay_text: xml.attr("overlay-text").map(str::to_owned),
        overlay_text_repeat: token("overlay-text-repeat").and_then(yes_or_no),
    }
}

fn decimal_attr(output: &mut String, key: &str, value: Option<f64>) {
    if let Some(value) = value.filter(|value| value.is_finite()) {
        attr(output, key, &n(value));
    }
}

fn list_attr(output: &mut String, key: &str, values: &[f64]) {
    if values.is_empty() || values.iter().any(|value| !value.is_finite()) {
        return;
    }
    let _ = write!(output, " {key}=\"");
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            output.push(',');
        }
        output.push_str(&n(*value));
    }
    output.push('"');
}

pub(super) fn write_format_attrs(format: &AnnotFormat, free_text: bool, output: &mut String) {
    decimal_attr(output, "width", format.width);
    match format.cloudy_intensity {
        Some(intensity) => {
            attr(output, "style", "cloudy");
            decimal_attr(output, "intensity", intensity);
        }
        None => {
            if let Some(style) = format.border_style.and_then(BorderStyle::write) {
                attr(output, "style", style);
            }
        }
    }
    if let Some(dashes) = &format.dashes {
        list_attr(output, "dashes", dashes);
    }
    if let Some(rotation) = format.rotation {
        attr(output, "rotation", &rotation.to_string());
    }
    if let Some(justification) = format.justification {
        if free_text {
            if let Some(name) = usize::try_from(justification).ok().and_then(|index| ALIGNMENT.get(index)) {
                attr(output, "justification", name);
            }
        } else {
            attr(output, "justification", &justification.to_string());
        }
    }
    if let Some(fringe) = &format.fringe {
        list_attr(output, "fringe", fringe);
    }
    for (key, value) in [("leaderLength", format.leader_length), ("leaderExtend", format.leader_extend), ("leader-offset", format.leader_offset)] {
        decimal_attr(output, key, value);
    }
    if let Some(shown) = format.caption {
        attr(output, "caption", if shown { "yes" } else { "no" });
    }
    if let Some(style) = &format.caption_style {
        attr(output, "caption-style", style);
    }
    if let Some([x, y]) = format.caption_offset
        && x.is_finite()
        && y.is_finite()
    {
        decimal_attr(output, "caption-offset-h", Some(x));
        decimal_attr(output, "caption-offset-v", Some(y));
    }
    if let Some(symbol) = format.symbol {
        attr(output, "symbol", if matches!(symbol, CaretSymbol::Paragraph) { "paragraph" } else { "none" });
    }
    if let Some(text) = &format.overlay_text {
        attr(output, "overlay-text", text);
    }
    if let Some(repeat) = format.overlay_text_repeat {
        attr(output, "overlay-text-repeat", if repeat { "true" } else { "false" });
    }
}

pub(super) fn rich_text_element(text: &str) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}');
    // Leave room for the XFDF document and annotation wrappers.
    if xml_nesting_depth(text) > 512 {
        return None;
    }
    parse_form_xml(text).ok().map(|root| root.to_xml())
}

pub(super) fn rich_plain(root: &El) -> String {
    let mut plain = String::new();
    let mut levels = vec![root.children.iter()];
    while let Some(children) = levels.last_mut() {
        match children.next() {
            None => {
                levels.pop();
            }
            Some(Node::El(element)) => {
                let name = element.local();
                let new_paragraph = matches!(name, "p" | "div" | "li") && !plain.is_empty() && !plain.ends_with('\r');
                if name == "br" || new_paragraph {
                    plain.push('\r');
                }
                levels.push(element.children.iter());
            }
            Some(Node::Text(text)) if !text.contains('\n') || !text.trim().is_empty() => {
                let mut parts = text.split('\n').peekable();
                while let Some(part) = parts.next() {
                    if parts.peek().is_some() {
                        plain.push_str(part.strip_suffix('\r').unwrap_or(part));
                        plain.push('\r');
                    } else {
                        plain.push_str(part);
                    }
                }
            }
            _ => {}
        }
    }
    plain.truncate(plain.trim_end_matches('\r').len());
    plain
}

pub(super) fn standalone(element: &El, scope: &[(String, String)]) -> String {
    let markup = element.to_xml();
    if scope.is_empty() {
        return markup;
    }
    let mut declarations = String::new();
    if let Some((_, uri)) = scope.iter().rfind(|(prefix, _)| prefix.is_empty())
        && !uri.is_empty()
        && uri != NAMESPACE
        && !element.has_attr("xmlns")
    {
        attr(&mut declarations, "xmlns", uri);
    }
    let mut declared = std::collections::HashSet::new();
    for (prefix, uri) in scope {
        if prefix.is_empty() || prefix == "xml" || !declared.insert(prefix) {
            continue;
        }
        let key = format!("xmlns:{prefix}");
        if !element.has_attr(&key) && markup.contains(&format!("{prefix}:")) {
            attr(&mut declarations, &key, uri);
        }
    }
    if declarations.is_empty() {
        return markup;
    }

    // Append to the root attributes without cloning and reserializing the tree.
    // A quoted value may itself contain a closing angle bracket.
    let mut inside_value = false;
    let Some(close) = markup.bytes().position(|byte| {
        if byte == b'"' {
            inside_value = !inside_value;
        }
        byte == b'>' && !inside_value
    }) else {
        return markup;
    };
    let offset = close - usize::from(markup[..close].ends_with('/'));
    let (before, after) = markup.split_at(offset);
    let mut output = String::with_capacity(markup.len() + declarations.len());
    output.push_str(before);
    output.push_str(&declarations);
    output.push_str(after);
    output
}

/// Recognize the copied-comment envelope used by Skaf before opening the XML.
pub fn is_xfdf_comments(text: &str) -> bool {
    let end = text.char_indices().nth(400).map_or(text.len(), |(index, _)| index);
    text[..end].contains("<xfdf") && text.contains("<annots")
}

pub(super) fn with_comment_nodes(text: &str, mut visit: impl FnMut(&El)) {
    if check_form_xml_depth(text).is_err() {
        return;
    }
    let Ok(root) = parse_form_xml(text) else { return };
    if root.local() == "xfdf"
        && let Some(collection) = root.child(Local("annots"))
    {
        for element in collection.elements() {
            let name = element.local();
            if SUBTYPES.iter().any(|(_, tag)| name.eq_ignore_ascii_case(tag)) {
                visit(element);
            }
        }
    }
}
