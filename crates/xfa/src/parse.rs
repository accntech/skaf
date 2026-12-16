//! Template XML → [`model`](crate::model). Only what the layout engine uses is read; everything
//! else in the template is ignored, never rejected.

use crate::xml::Node as XmlNode;
use base64::Engine;

use crate::XfaError;
use crate::model::{
    Access, Anchor, Area, Border, BreakMode, Caption, ChoiceList, Color, Common, Corner, Draw, Edge, ExclGroup, Field, FontSpec, HAlign, Layout,
    Margin, Node, Occur, PageArea, PageRole, PageSet, ParaSpec, Paragraph, Placement, Presence, Prop, Props, Rect, RichText, Run, Script, Stroke,
    Subform, Template, Traversal, Ui, VAlign, Value,
};

/// Deepest element nesting followed (templates are shallow; hostile ones are not).
const MAX_DEPTH: usize = 64;
/// Most XML nodes a template may have.
const MAX_NODES: u32 = 2_000_000;
/// Largest decoded inline image.
const MAX_IMAGE: usize = 32 << 20;
/// Most items a choice list keeps.
const MAX_ITEMS: usize = 1000;
/// Longest text run kept.
const MAX_TEXT: usize = 1 << 20;
/// Most content areas kept on one page area. A master page has a handful (the most in the
/// 500-form corpus is nine); laying a splittable subform out across tens of thousands of them,
/// which `next_area` walks before starting a new page, costs time quadratic in the paragraphs.
const MAX_CONTENT_AREAS: usize = 128;

/// Parse a measurement `s` such as `12.7mm`, `72pt`, `1in`, `2.54cm` into points, scaling a
/// bare number (no unit) by `bare_scale`. `None` for anything else (including `em` and `%`).
fn parse_measure(s: &str, bare_scale: f64) -> Option<f64> {
    let input = s.trim();
    let offset = input.as_bytes().iter().position(|unit| unit.is_ascii_alphabetic() || *unit == b'%').unwrap_or(input.len());
    let factor = match &input[offset..] {
        "" => bare_scale,
        "in" => 72.0,
        "pt" => 1.0,
        "px" => 0.75,
        "pc" => 12.0,
        "mm" => 72.0 / 25.4,
        "cm" => 72.0 / 2.54,
        _ => return None,
    };
    let amount = input[..offset].trim_end().parse::<f64>().ok()?;
    amount.is_finite().then(|| (amount * factor).clamp(-100_000., 100_000.))
}

/// Parse an XFA template measurement such as `12.7mm`, `72pt`, `1in`, `2.54cm` into points.
/// Per XFA 3.3 §Measurements (p. 36–38), a bare number with no unit means inches (`72pt`).
/// `None` for anything else (including `em` and `%`).
pub fn measure(s: &str) -> Option<f64> {
    parse_measure(s, 72.0)
}

/// Parse a rich-text XHTML/CSS measurement (such as `font-size`) into points. Unlike XFA
/// template attributes, a bare number with no unit is treated as points (`1pt`). `None` for
/// anything else (including `em` and `%`).
pub(crate) fn measure_css(s: &str) -> Option<f64> {
    parse_measure(s, 1.0)
}

/// The attribute `name` of `n` read as a measurement in points (see [`measure`]); `None`
/// when it is missing or unreadable.
fn attr_measure(n: XmlNode, name: &str) -> Option<f64> {
    n.attribute(name).and_then(measure)
}

/// A horizontal scale such as `90%` (a bare number is a percentage too), as a fraction, within
/// 1% and 1000%; `None` when it isn't a positive number.
fn scale(v: &str) -> Option<f64> {
    let v: f64 = v.trim().trim_end_matches('%').trim().parse().ok()?;
    (v.is_finite() && v > 0.0).then(|| (v / 100.0).clamp(0.01, 10.0))
}

/// The first child element of `n` named `name` (by local name, in any namespace).
fn child<'a>(n: XmlNode<'a>, name: &str) -> Option<XmlNode<'a>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn children<'a>(n: XmlNode<'a>, name: &'a str) -> impl Iterator<Item = XmlNode<'a>> + 'a {
    n.children().filter(move |c| c.is_element() && c.tag_name().name() == name)
}

/// The text of an image element: base64 is read whole up to the image cap (`text_of` stops at
/// 1 MiB, which would cut a photo short).
fn image_text_of(n: XmlNode) -> Option<Vec<u8>> {
    let limit = MAX_IMAGE / 3 * 4 + 4;
    let bytes =
        n.descendants().filter(|node| node.is_text()).filter_map(|node| node.text()).flat_map(str::bytes).filter(|b| !b.is_ascii_whitespace());
    let encoded = bytes.take(limit + 1).collect::<Vec<_>>();
    (encoded.len() <= limit).then_some(encoded)
}

fn text_of(n: XmlNode) -> String {
    let mut out = String::new();
    for piece in n.descendants().filter(|node| node.is_text()).filter_map(|node| node.text()) {
        let remaining = MAX_TEXT.saturating_sub(out.len());
        if piece.len() > remaining {
            out.push_str(&piece[..piece.ceil_char_boundary(remaining)]);
            break;
        }
        out.push_str(piece);
    }
    out
}

fn parse_margin(n: Option<XmlNode>) -> Margin {
    let mut inset = Margin::default();
    for attr in n.into_iter().flat_map(|n| n.attributes()).filter(|a| a.namespace().is_none()) {
        let side = match attr.name() {
            "topInset" => &mut inset.top,
            "rightInset" => &mut inset.right,
            "bottomInset" => &mut inset.bottom,
            "leftInset" => &mut inset.left,
            _ => continue,
        };
        *side = measure(attr.value()).unwrap_or_default();
    }
    inset
}

fn parse_color(n: Option<XmlNode>) -> Option<Color> {
    n.and_then(|c| c.attribute("value")).and_then(Color::parse)
}

fn parse_edge(n: XmlNode) -> Edge {
    let mut edge = Edge { color: parse_color(child(n, "color")).unwrap_or(Color::BLACK), ..Default::default() };
    for attr in n.attributes().filter(|a| a.namespace().is_none()) {
        match attr.name() {
            "presence" => edge.presence = Presence::parse(Some(attr.value())),
            "thickness" => edge.thickness = measure(attr.value()).unwrap_or(0.5).max(0.),
            "stroke" => {
                edge.stroke = match attr.value() {
                    "dashed" | "dashDot" | "dashDotDot" => Stroke::Dashed,
                    "dotted" => Stroke::Dotted,
                    "raised" | "lowered" | "etched" | "embossed" => Stroke::Relief,
                    _ => Stroke::Solid,
                }
            }
            _ => {}
        }
    }
    edge
}

/// `<fill>`: a colour, or white when the element is present without one.
fn parse_fill(n: Option<XmlNode>) -> Option<Color> {
    let visible = n.filter(|node| Presence::parse(node.attribute("presence")) == Presence::Visible)?;
    Some(child(visible, "color").and_then(|v| parse_color(Some(v))).unwrap_or(Color::WHITE))
}

/// `<border>`: edges top, right, bottom, left (XFA 3.3 p. 38), the sides not listed drawn as
/// readers draw them ([`four_sides`]), not as p. 38's text says.
fn parse_border(n: Option<XmlNode>) -> Option<Border> {
    let node = n?;
    let edges = four_sides(children(node, "edge").map(parse_edge));
    Some(Border { edges, corners: parse_corners(node), presence: Presence::parse(node.attribute("presence")), fill: parse_fill(child(node, "fill")) })
}

/// Which of the `listed` edges (or corners) of a border is drawn on side `index`: edges go
/// top, right, bottom, left and corners top-left, top-right, bottom-right, bottom-left (XFA 3.3
/// p. 38). For a border that lists fewer than four, p. 38 says the last one listed is reused
/// for the rest; readers draw a side not listed from the edge or corner on the same side
/// instead, and so does this: one serves every side, two alternate (0, 1, 0, 1), three reuse
/// the second for the fourth (0, 1, 2, 1). Edges already followed the readers; corners now do
/// too. The scripting host's reads mirror the same pattern so a script reads what is drawn.
pub(crate) fn drawn_side(listed: usize, index: usize) -> Option<usize> {
    if listed == 0 {
        return None;
    }
    Some(if index < listed {
        index
    } else if listed == 1 {
        0
    } else if listed == 2 {
        index % 2
    } else {
        1
    })
}

fn four_sides<T: Copy + Default>(sides: impl Iterator<Item = T>) -> [T; 4] {
    let mut output = [T::default(); 4];
    let mut count = 0;
    for (slot, side) in output.iter_mut().zip(sides) {
        *slot = side;
        count += 1;
    }
    for i in count..4 {
        if let Some(source) = drawn_side(count, i) {
            output[i] = output[source];
        }
    }
    output
}

/// The `<corner>` children of a border or rectangle, top-left, top-right, bottom-right then
/// bottom-left, the ones not listed drawn as [`four_sides`] picks, as edges are. Without any,
/// the corners are square.
fn parse_corners(n: XmlNode) -> [Corner; 4] {
    four_sides(children(n, "corner").map(|element| Corner {
        presence: Presence::parse(element.attribute("presence")),
        radius: attr_measure(element, "radius").unwrap_or_default().max(0.),
        inverted: element.attribute("inverted") == Some("1"),
    }))
}

/// `<font>`: typeface, size, weight, posture, underline, fill color and horizontal scale.
/// What the element doesn't set, or a missing element, is left `None` to inherit.
fn parse_font(n: Option<XmlNode>) -> FontSpec {
    let mut font = FontSpec::default();
    if let Some(node) = n {
        for attr in node.attributes().filter(|a| a.namespace().is_none()) {
            let val = attr.value();
            match attr.name() {
                "typeface" if !val.trim().is_empty() => font.typeface = Some(val.trim().into()),
                "size" => font.size = measure(val).filter(|p| *p > 0.),
                "weight" => font.bold = Some(val == "bold"),
                "posture" => font.italic = Some(val == "italic"),
                "underline" => font.underline = Some(val != "0"),
                "fontHorizontalScale" => font.h_scale = scale(val),
                _ => {}
            }
        }
        font.color = parse_color(child(node, "fill").and_then(|f| child(f, "color")));
    }
    font
}

fn parse_para(n: Option<XmlNode>) -> ParaSpec {
    let mut paragraph = ParaSpec::default();
    for attr in n.into_iter().flat_map(|node| node.attributes()).filter(|a| a.namespace().is_none()) {
        let value = attr.value();
        match attr.name() {
            "hAlign" => paragraph.h_align = HAlign::parse(Some(value)),
            "vAlign" => paragraph.v_align = VAlign::parse(Some(value)),
            "lineHeight" => paragraph.line_height = measure(value).filter(|h| *h > 0.),
            "marginLeft" => paragraph.margin_left = measure(value),
            "marginRight" => paragraph.margin_right = measure(value),
            "spaceAbove" => paragraph.space_above = measure(value),
            "spaceBelow" => paragraph.space_below = measure(value),
            "textIndent" => paragraph.text_indent = measure(value),
            _ => {}
        }
    }
    paragraph
}

/// `relevant`: a space-separated list of views, each `+name` (or `name`) or `-name`. What it says
/// about printing (`Some(true)` for `+print`, `Some(false)` for `-print`; the last one counts), and
/// the first token about any other view, which is left aside.
fn parse_relevant(s: Option<&str>) -> (Option<bool>, Option<String>) {
    let words = s.into_iter().flat_map(str::split_whitespace).take(64);
    words.fold((None, None), |(print, other), word| match word {
        "print" | "+print" => (Some(true), other),
        "-print" => (Some(false), other),
        _ => (print, other.or_else(|| Some(word.chars().take(64).collect()))),
    })
}

/// `rotate` as quarter turns (XFA 3.3: degrees counter-clockwise, a multiple of 90, `deg` optional):
/// anything else leaves the object as it stands.
fn quarter_turns(rotate: Option<&str>) -> u8 {
    let Some(value) = rotate.map(str::trim) else { return 0 };
    let Ok(angle) = value.strip_suffix("deg").unwrap_or(value).trim_end().parse::<f64>() else { return 0 };
    match angle.rem_euclid(360.0) {
        90.0 => 1,
        180.0 => 2,
        270.0 => 3,
        _ => 0,
    }
}

/// What element `n` shares with every container and leaf ([`Common`]).
fn parse_common(n: XmlNode, warnings: &mut Vec<String>) -> Common {
    let mut style = [None; 5];
    for node in n.children().filter(|node| node.is_element()) {
        let slot = match node.tag_name().name() {
            "margin" => 0,
            "font" => 1,
            "para" => 2,
            "border" => 3,
            "traversal" => 4,
            _ => continue,
        };
        style[slot].get_or_insert(node);
    }
    let [x, y, w, h, min_w, max_w, min_h, max_h] = ["x", "y", "w", "h", "minW", "maxW", "minH", "maxH"].map(|key| attr_measure(n, key));
    let (relevant, relevant_other) = parse_relevant(n.attribute("relevant"));
    Common {
        name: n.attribute("name").filter(|s| !s.is_empty()).map(String::from),
        id: n.attribute("id").map(String::from),
        x,
        y,
        w,
        h,
        min_w,
        max_w,
        min_h,
        max_h,
        relevant,
        relevant_other,
        anchor: Anchor::parse(n.attribute("anchorType")),
        rotate: quarter_turns(n.attribute("rotate")),
        presence: Presence::parse(n.attribute("presence")),
        col_span: n.attribute("colSpan").and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 64),
        margin: parse_margin(style[0]),
        font: parse_font(style[1]),
        para: parse_para(style[2]),
        border: parse_border(style[3]),
        traversal: parse_traversal(style[4]),
        props: std::sync::Arc::new(parse_props(n, warnings)),
    }
}

/// Longest traversal reference kept (a SOM path); longer ones are ignored.
const MAX_TRAVERSE_REF: usize = 1024;

/// `<traversal><traverse operation="first|next" ref="…"/>`: the first of each kept. A
/// `<traverse>` that computes its target with a script, or names none, is ignored.
fn parse_traversal(n: Option<XmlNode>) -> Traversal {
    let mut traversal = Traversal::default();
    if let Some(parent) = n {
        for step in children(parent, "traverse") {
            let target = match step.attribute("operation").unwrap_or("next").trim() {
                "next" if traversal.next.is_none() => &mut traversal.next,
                "first" if traversal.first.is_none() => &mut traversal.first,
                _ => continue,
            };
            if let Some(value) = step.attribute("ref").map(str::trim).filter(|v| !v.is_empty() && v.len() <= MAX_TRAVERSE_REF) {
                *target = Some(value.into());
                if traversal.first.is_some() && traversal.next.is_some() {
                    break;
                }
            }
        }
    }
    traversal
}

/// The property elements of an object that scripts read through the object model (XFA 3.3
/// ch. 17: border p. 629, font p. 741, para p. 800, margin p. 776, ui p. 877, validate p. 880,
/// occur p. 786, break p. 632, breakBefore p. 637, breakAfter p. 635, assist p. 609, format
/// p. 745, value p. 882, bind p. 623, desc p. 674, extras p. 724, keep p. 762, caption p. 643,
/// items p. 758, calculate p. 641).
const PROP_TAGS: &[&str] = &[
    "border",
    "font",
    "para",
    "margin",
    "ui",
    "validate",
    "occur",
    "break",
    "breakBefore",
    "breakAfter",
    "assist",
    "format",
    "value",
    "bind",
    "desc",
    "extras",
    "keep",
    "caption",
    "items",
    "calculate",
];
/// Most property elements kept for one object, all levels together. A field written by a form
/// designer holds about 40 (four edges and corners with their colours, a fill, a font, a widget
/// with its own border); past this the rest are left out and a warning says so.
pub const MAX_OBJECT_PROPS: usize = 256;
/// Most bytes of tags, attribute names, values and text kept for one object's properties: a
/// designer's field holds well under 2 KiB.
pub const MAX_OBJECT_PROP_BYTES: usize = 16 << 10;
/// Deepest property element kept below an object (`ui > textEdit > border > edge > color` is 5).
const MAX_PROP_DEPTH: usize = 8;
/// Most attributes kept on one element.
const MAX_PROP_ATTRS: usize = 64;
/// Longest validation or calculation script kept for scripts to read, in bytes: the script
/// engine's own limit on a script (`baya_pdf_js`'s `MAX_SCRIPT_BYTES`), past which it would not run anyway.
const MAX_VALIDATE_SCRIPT_BYTES: usize = 256 * 1024;
/// The warning when an object's properties passed a limit.
pub const PROPS_CUT_WARNING: &str = "an object has more property elements, attributes or text than scripts are given; the rest are left out";

/// What is left of one object's property budget.
struct PropBudget {
    elements: usize,
    bytes: usize,
    cut: bool,
}

impl PropBudget {
    fn header(&mut self, node: XmlNode) -> Option<Prop> {
        self.elements = self.elements.checked_sub(1).or_else(|| {
            self.cut = true;
            None
        })?;
        let tag = self.text(node.tag_name().name())?;
        Some(Prop { tag, attrs: self.attrs(node), text: None, children: Vec::new() })
    }

    /// `s` when the bytes are left for it (charged), else `None` and the cut noted.
    fn text(&mut self, s: &str) -> Option<String> {
        if s.len() > self.bytes {
            self.cut = true;
            return None;
        }
        self.bytes -= s.len();
        Some(s.to_owned())
    }

    /// The attributes of `n`, to [`MAX_PROP_ATTRS`] and while the bytes last.
    fn attrs(&mut self, n: XmlNode) -> Vec<(String, String)> {
        let attrs = n.attributes();
        self.cut |= attrs.len() > MAX_PROP_ATTRS;
        let mut out = Vec::with_capacity(attrs.len().min(MAX_PROP_ATTRS));
        for a in attrs.take(MAX_PROP_ATTRS) {
            let size = a.name().len().saturating_add(a.value().len());
            let Some(left) = self.bytes.checked_sub(size) else {
                // Charge any name that would have fit on its own.
                self.bytes = self.bytes.checked_sub(a.name().len()).unwrap_or(self.bytes);
                self.cut = true;
                break;
            };
            self.bytes = left;
            out.push((a.name().into(), a.value().into()));
        }
        out
    }
}

/// Most `<items>` of one object kept as lists ([`items_prop`]): a field has two at most, the
/// shown list and the saved values (XFA 3.3 p. 726, `<items/> [0..2]`), the two the field's own
/// lists are read from. Forms do carry more (one public form has a third, empty, saved list);
/// any further one is kept as an ordinary property, every entry charged to the object's budget.
const MAX_ITEM_LISTS: usize = 2;

/// An `<items>` element (XFA 3.3 p. 758) as scripts read it: its attributes and its entries,
/// each with its tag and text, as the choice list or check button shows them ([`parse_items`]:
/// the same [`MAX_ITEMS`] and the same text), so a script reads what the list holds. The
/// element and its attributes are charged to the object's budget like any property; its
/// entries are not (a list of a few hundred countries would otherwise crowd out every other
/// property), so they are bounded by the list's own limits instead: [`MAX_ITEMS`] entries of
/// at most [`MAX_TEXT`] each, in at most [`MAX_ITEM_LISTS`] lists, no more than the field's
/// own lists hold. An entry's attributes are not kept: scripts read an entry's value.
fn items_prop(n: XmlNode, b: &mut PropBudget) -> Option<Prop> {
    let mut property = b.header(n)?;
    let children = n
        .children()
        .filter(|c| c.is_element())
        .take(MAX_ITEMS)
        .map(|c| Prop { tag: c.tag_name().name().to_string(), attrs: Vec::new(), text: Some(std::sync::Arc::from(text_of(c))), children: Vec::new() })
        .collect();
    property.children = children;
    Some(property)
}

/// The property elements of `n` scripts read: its own attributes and the [`PROP_TAGS`]
/// elements with what they hold, within [`MAX_OBJECT_PROPS`] elements,
/// [`MAX_OBJECT_PROP_BYTES`] of text, [`MAX_PROP_DEPTH`] levels and [`MAX_PROP_ATTRS`]
/// attributes an element; past them the rest is left out and [`PROPS_CUT_WARNING`] is added
/// once. Only elements in the object's namespace are properties (XFA 3.3 p. 598); a `script` is
/// read only in a `validate` or a `calculate`, and only its first (forms read its text, which
/// is not charged to the budget but kept within [`MAX_VALIDATE_SCRIPT_BYTES`]), the first
/// [`MAX_ITEM_LISTS`] `items` as lists (see [`items_prop`]), `extras` only as the object's own, the XHTML
/// of `exData` not at all, and of `value` only its content element's tag and attributes (the
/// data is the object's value, read elsewhere).
fn parse_props(n: XmlNode, warnings: &mut Vec<String>) -> Props {
    fn allowed(parent: XmlNode, child: XmlNode, scope: &str) -> bool {
        child.is_element()
            && child.tag_name().namespace() == parent.tag_name().namespace()
            && match child.tag_name().name() {
                "extras" => matches!(scope, "" | "extras"),
                "script" => matches!(scope, "validate" | "calculate"),
                _ => true,
            }
    }
    fn read(node: XmlNode, budget: &mut PropBudget, level: usize, bare: bool) -> Option<Prop> {
        if level > MAX_PROP_DEPTH {
            budget.cut = true;
            return None;
        }
        let mut value = budget.header(node)?;
        if bare {
            return Some(value);
        }
        let scope = node.tag_name().name();
        if matches!(scope, "exData" | "script") {
            let content = text_of(node);
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                if scope == "exData" {
                    value.text = budget.text(trimmed).map(Into::into);
                } else if trimmed.len() <= MAX_VALIDATE_SCRIPT_BYTES {
                    value.text = Some(trimmed.into());
                } else {
                    budget.cut = true;
                }
            }
            return Some(value);
        }
        let mut content = node.children().filter(|c| allowed(node, *c, scope)).peekable();
        if content.peek().is_some() {
            let metadata = level == 1 && scope == "value";
            let mut has_script = false;
            for c in content {
                if c.tag_name().name() == "script" && std::mem::replace(&mut has_script, true) {
                    continue;
                }
                let Some(entry) = read(c, budget, level + 1, metadata) else { break };
                value.children.push(entry);
            }
        } else {
            let text = node.children().filter(|c| c.is_text()).filter_map(|c| c.text()).try_fold(String::new(), |mut buffer, part| {
                if part.len() > budget.bytes - buffer.len() {
                    return None;
                }
                buffer.push_str(part);
                Some(buffer)
            });
            match text {
                Some(buffer) if !buffer.trim().is_empty() => value.text = budget.text(buffer.trim()).map(Into::into),
                None => budget.cut = true,
                _ => {}
            }
        }
        Some(value)
    }
    let mut budget = PropBudget { elements: MAX_OBJECT_PROPS, bytes: MAX_OBJECT_PROP_BYTES, cut: false };
    let mut properties = Props { attrs: budget.attrs(n), elements: Vec::new() };
    let mut list_count = 0;
    'passes: for bulky in [false, true] {
        for element in n.children().filter(|c| allowed(n, *c, "")) {
            let name = element.tag_name().name();
            if matches!(name, "desc" | "extras") != bulky || !bulky && !PROP_TAGS.contains(&name) {
                continue;
            }
            let entry = if name == "items" && list_count < MAX_ITEM_LISTS {
                list_count += 1;
                items_prop(element, &mut budget)
            } else {
                read(element, &mut budget, 1, false)
            };
            let Some(entry) = entry else { break 'passes };
            properties.elements.push(entry);
        }
    }
    if budget.cut && warnings.iter().all(|w| w != PROPS_CUT_WARNING) {
        warnings.push(PROPS_CUT_WARNING.into());
    }
    properties
}

/// Rich text: XHTML `body > p > span…`. `br` starts a new paragraph; `xfa:embed` spans become
/// embedded fields; the text of an `<a href>` keeps where it links to.
fn parse_rich(body: XmlNode) -> RichText {
    #[derive(Default)]
    struct Writer {
        done: Vec<Paragraph>,
        current: Paragraph,
        keep_empty: bool,
        has_content: bool,
        last_content: usize,
    }
    impl Writer {
        fn boundary(&mut self, align: Option<HAlign>, explicit: bool) {
            let previous = std::mem::replace(&mut self.current, Paragraph { h_align: align, runs: Vec::new() });
            if self.has_content || self.keep_empty {
                self.done.push(previous);
            }
            if self.has_content {
                self.last_content = self.done.len();
            }
            self.keep_empty = explicit;
            self.has_content = false;
        }
        fn append(&mut self, run: Run) {
            self.has_content |= run.embed.is_some() || !run.text.trim().is_empty();
            self.current.runs.push(run);
        }
        fn visit(&mut self, parent: XmlNode, base: &Run, depth: usize) {
            if depth > MAX_DEPTH {
                return;
            }
            for child in parent.children() {
                if child.is_text() {
                    if let Some(text) = child.text().filter(|text| !text.is_empty()) {
                        self.append(Run { text: text.to_owned(), ..base.clone() });
                    }
                    continue;
                }
                if !child.is_element() {
                    continue;
                }
                let tag = child.tag_name().name();
                if tag == "br" {
                    self.boundary(None, true);
                    continue;
                }
                if !matches!(tag, "p" | "span" | "b" | "i" | "u" | "a" | "div" | "font") {
                    self.visit(child, base, depth + 1);
                    continue;
                }
                let mut face = base.clone();
                let mut alignment = None;
                for (key, val) in child.attribute("style").into_iter().flat_map(|css| css.split(';')).filter_map(|entry| entry.split_once(':')) {
                    let val = val.trim();
                    match key.trim() {
                        "text-align" if alignment.is_none() => alignment = HAlign::parse(Some(val)),
                        "font-style" => face.italic = Some(matches!(val, "italic" | "oblique")),
                        "font-size" => face.size = measure_css(val).filter(|&size| size > 0.),
                        "font-weight" => face.bold = Some(val == "bold" || val.parse::<u32>().is_ok_and(|weight| weight >= 600)),
                        "xfa-font-horizontal-scale" => face.h_scale = scale(val),
                        "text-decoration" => face.underline = Some(val.contains("underline")),
                        _ => {}
                    }
                }
                match tag {
                    "p" => self.boundary(alignment, false),
                    "u" => face.underline = Some(true),
                    "b" => face.bold = Some(true),
                    "i" => face.italic = Some(true),
                    "a" => {
                        if let Some(link) = child.attribute("href").map(str::trim).filter(|href| !href.is_empty()) {
                            face.link = Some(link.into());
                        }
                    }
                    _ => {}
                }
                if tag != "p"
                    && let Some(value) = child.attributes().find(|a| a.name() == "embed")
                {
                    self.append(Run { embed: Some(value.value().trim_start_matches('#').to_owned()), ..face.clone() });
                }
                self.visit(child, &face, depth + 1);
                if tag == "p" {
                    self.boundary(None, false);
                }
            }
        }
    }
    let mut writer = Writer::default();
    writer.visit(body, &Run::default(), 0);
    writer.boundary(None, false);
    writer.done.truncate(writer.last_content);
    RichText { paragraphs: writer.done }
}

/// `<value>`: text, rich text, an image, a line or a rectangle.
fn parse_value(n: Option<XmlNode>, warnings: &mut Vec<String>) -> Value {
    fn image(node: XmlNode) -> Result<Value, &'static str> {
        const TOO_BIG: &str = "an image is larger than 32 MB; it is left out";
        let raw = image_text_of(node).ok_or(TOO_BIG)?;
        let bytes = match node.attribute("transferEncoding") {
            None | Some("base64") => {
                base64::engine::general_purpose::STANDARD.decode(raw).map_err(|_| "an image's base64 data could not be decoded; it is left out")?
            }
            _ => raw,
        };
        if bytes.len() > MAX_IMAGE {
            return Err(TOO_BIG);
        }
        Ok(Value::Image {
            data: bytes,
            content_type: node.attribute("contentType").unwrap_or_default().to_owned(),
            href: node.attribute("href").map(str::trim).filter(|s| !s.is_empty()).map(String::from),
        })
    }
    n.into_iter()
        .flat_map(XmlNode::children)
        .filter(|c| c.is_element())
        .find_map(|element| {
            Some(match element.tag_name().name() {
                "image" => image(element).unwrap_or_else(|msg| {
                    warnings.push(msg.to_string());
                    Value::Empty
                }),
                "line" => Value::Line {
                    slope_up: element.attribute("slope") == Some("/"),
                    edge: child(element, "edge").map(parse_edge).unwrap_or_default(),
                },
                "rectangle" => {
                    let mut border = parse_border(Some(element)).unwrap_or_default();
                    border.fill = parse_fill(child(element, "fill"));
                    Value::Rectangle(Box::new(border))
                }
                "exData" => {
                    let body = child(element, "body");
                    if body.is_some() || element.attribute("contentType").is_some_and(|mime| mime.contains("html")) {
                        Value::Rich(parse_rich(body.unwrap_or(element)))
                    } else {
                        Value::Text(text_of(element))
                    }
                }
                "text" | "date" | "time" | "dateTime" | "integer" | "decimal" | "float" | "boolean" => Value::Text(text_of(element)),
                _ => return None,
            })
        })
        .unwrap_or(Value::Empty)
}

fn parse_caption(n: Option<XmlNode>, warnings: &mut Vec<String>) -> Option<Caption> {
    let node = n?;
    let mut parts = [None; 3];
    for element in node.children().filter(|c| c.is_element()) {
        let slot = match element.tag_name().name() {
            "value" => 0,
            "font" => 1,
            "para" => 2,
            _ => continue,
        };
        parts[slot].get_or_insert(element);
    }
    let placement = match node.attribute("placement").unwrap_or("left") {
        "right" => Placement::Right,
        "bottom" => Placement::Bottom,
        "inline" => Placement::Inline,
        "top" => Placement::Top,
        _ => Placement::Left,
    };
    let [value, font, paragraph] = parts;
    Some(Caption {
        placement,
        presence: Presence::parse(node.attribute("presence")),
        reserve: attr_measure(node, "reserve").filter(|r| *r > 0.),
        value: parse_value(value, warnings),
        font: parse_caption_font(font),
        para: parse_para(paragraph),
    })
}

/// A caption's `<font>`. A caption without one is drawn in its field's font, colour included
/// (see `draw_field`). A `<font>` of its own that names no colour draws the caption's text
/// black, not in the field's colour: "In the absence of a fill element the object is drawn
/// without any fill, except for text which is drawn with a solid black fill" (XFA 3.3, the fill
/// element). A `<fill>` with no `<color value>` (`<fill><linear/></fill>`, `<fill><color/></fill>`)
/// names none either. What else that font leaves out (typeface, size, weight, …) is still the
/// field's.
fn parse_caption_font(n: Option<XmlNode>) -> FontSpec {
    let mut spec = parse_font(n);
    if n.is_some() && spec.color.is_none() {
        spec.color = Some(Color::BLACK);
    }
    spec
}

/// The field's item lists: what is shown (the first `<items>` that is not the saved values,
/// also a check button's on and off values) and, for choice lists, the values saved to the
/// data (`<items save="1">`, usually hidden), empty when the shown text is the value.
fn parse_items(n: XmlNode, warnings: &mut Vec<String>) -> (Vec<String>, Vec<String>) {
    let mut normal = None;
    let mut hidden = [None, None];
    for element in children(n, "items") {
        if element.attribute("save") == Some("1") || element.attribute("presence") == Some("hidden") {
            if let Some(slot) = hidden.iter_mut().find(|slot| slot.is_none()) {
                *slot = Some(element);
            }
        } else {
            normal.get_or_insert(element);
        }
        if normal.is_some() && hidden[0].is_some() {
            break;
        }
    }
    let (shown, saved) = normal.map_or((hidden[0], hidden[1]), |shown| (Some(shown), hidden[0]));
    let mut overflow = false;
    let mut read = |list: Option<XmlNode>| {
        let mut items = list.into_iter().flat_map(XmlNode::children).filter(|c| c.is_element());
        let values = items.by_ref().take(MAX_ITEMS).map(text_of).collect::<Vec<_>>();
        overflow |= items.next().is_some();
        values
    };
    let labels = read(shown);
    let mut values = read(saved);
    if overflow && warnings.len() < 100 {
        let label = n.attribute("name").map_or_else(|| "a choice list".into(), |name| format!("the choice list {name}"));
        warnings.push(format!("{label} has more than {MAX_ITEMS} items; the rest are left out"));
    }
    if !values.is_empty() && values.len() < labels.len() {
        values.extend_from_slice(&labels[values.len()..]);
    }
    (labels, values)
}

/// A `<field>` element as the model's [`Field`]: its widget kind, caption, value, items,
/// pictures (edit and data), scripts and access.
fn text_property(element: Option<XmlNode>) -> Option<String> {
    let raw = text_of(element?);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else if trimmed.len() == raw.len() {
        Some(raw)
    } else {
        Some(trimmed.to_owned())
    }
}

fn parse_field(n: XmlNode, warnings: &mut Vec<String>) -> Field {
    let mut ui = None;
    let mut value = None;
    let mut validate = None;
    let mut bind = None;
    let mut assist = None;
    let mut caption = None;
    let mut calculate = None;
    let mut format = None;
    let mut keep = None;
    for element in n.children().filter(XmlNode::is_element) {
        let slot = match element.tag_name().name() {
            "ui" => &mut ui,
            "value" => &mut value,
            "validate" => &mut validate,
            "bind" => &mut bind,
            "assist" => &mut assist,
            "caption" => &mut caption,
            "calculate" => &mut calculate,
            "format" => &mut format,
            "keep" => &mut keep,
            _ => continue,
        };
        slot.get_or_insert(element);
    }
    let editor = ui.and_then(|ui| ui.children().filter(XmlNode::is_element).find(|c| !matches!(c.tag_name().name(), "extras" | "picture")));
    let widget = match editor.map(|e| e.tag_name().name()).unwrap_or("textEdit") {
        "textEdit" => Ui::TextEdit,
        "numericEdit" => Ui::NumericEdit,
        "dateTimeEdit" => Ui::DateTimeEdit,
        "checkButton" => Ui::CheckButton,
        "choiceList" => Ui::ChoiceList,
        "button" => Ui::Button,
        "signature" => Ui::Signature,
        "imageEdit" => Ui::ImageEdit,
        "barcode" => Ui::Barcode,
        "passwordEdit" => Ui::PasswordEdit,
        _ => Ui::Unknown,
    };
    let attribute = |key| editor.and_then(|e| e.attribute(key));
    let multiline = matches!(attribute("multiLine"), Some("1" | "true"));
    let open = attribute("open");
    let choice = if widget == Ui::ChoiceList {
        ChoiceList {
            list_box: matches!(open, Some("always" | "multiSelect")),
            multi: open == Some("multiSelect"),
            editable: matches!(attribute("textEntry"), Some("1" | "true")),
        }
    } else {
        ChoiceList::default()
    };
    let mut text_limit = None;
    let mut rich_limit = None;
    let mut numeric = widget == Ui::NumericEdit;
    let mut time = false;
    if let Some(element) = value {
        let mut text_seen = false;
        let mut rich_seen = false;
        for c in element.children().filter(XmlNode::is_element) {
            let limit = |key| c.attribute(key).and_then(|s| s.trim().parse::<usize>().ok());
            match c.tag_name().name() {
                "text" if !text_seen => {
                    text_seen = true;
                    text_limit = limit("maxChars");
                }
                "exData" if !rich_seen => {
                    rich_seen = true;
                    rich_limit = limit("maxLength");
                }
                "integer" | "decimal" | "float" => numeric = true,
                "time" => time = true,
                _ => {}
            }
        }
    }
    let (items, item_values) = parse_items(n, warnings);
    let picture = |element: Option<XmlNode>| text_property(child(element?, "picture"));
    let validate_message = validate.and_then(|v| child(v, "message")).and_then(|msg| {
        let mut texts = children(msg, "text");
        let first = texts.next()?;
        if first.attribute("name") == Some("scriptTest") {
            return Some(first);
        }
        texts.find(|t| t.attribute("name") == Some("scriptTest")).or(Some(first))
    });
    Field {
        common: parse_common(n, warnings),
        ui: widget,
        choice,
        items,
        item_values,
        numeric,
        time,
        multiline,
        ui_border: parse_border(editor.and_then(|e| child(e, "border"))),
        ui_margin: parse_margin(editor.and_then(|e| child(e, "margin"))),
        check_size: attribute("size").and_then(measure).filter(|&s| s > 0.0),
        check_round: attribute("shape") == Some("round"),
        no_scroll: attribute(if multiline { "vScrollPolicy" } else { "hScrollPolicy" }) == Some("off"),
        caption: parse_caption(caption, warnings),
        value: parse_value(value, warnings),
        max_chars: text_limit.or(rich_limit).filter(|&n| n > 0),
        tooltip: text_property(assist.and_then(|a| child(a, "toolTip"))),
        access: parse_access(n.attribute("access")).unwrap_or(Access::Open),
        picture: picture(ui),
        data_picture: picture(bind),
        display_picture: picture(format),
        data_shared: bind
            .is_some_and(|b| b.attribute("match").map(str::trim) == Some("global") || b.attribute("ref").is_some_and(|r| !r.trim().is_empty())),
        scripts: parse_events(n),
        calculate: calculate.and_then(|c| child(c, "script")).map(|s| parse_script(s, "calculate")),
        validate: validate.and_then(|v| child(v, "script")).map(|s| parse_script(s, "validate")),
        validate_message: text_property(validate_message),
        required: must_be_filled(validate),
        keep_intact: matches!(keep.and_then(|e| e.attribute("intact")), Some("contentArea" | "pageArea")),
    }
}

/// Whether a `<validate>` element makes its object one that must be filled in: `nullTest="error"`
/// (`warning` only recommends it, and `disabled`, the default, leaves it optional).
fn must_be_filled(validate: Option<XmlNode>) -> bool {
    validate.is_some_and(|v| v.attribute("nullTest").is_some_and(|t| t.trim() == "error"))
}

fn parse_script(s: XmlNode, activity: &str) -> Script {
    let source = text_of(s);
    let lang = s.attribute("contentType").unwrap_or_default().as_bytes();
    let formcalc = !lang.windows(10).any(|word| word.eq_ignore_ascii_case(b"javascript"));
    Script { activity: activity.into(), text: source.trim().into(), formcalc }
}

/// `<event activity="…"><script>…</script></event>` children.
fn parse_events(n: XmlNode) -> Vec<Script> {
    children(n, "event")
        .take(64)
        .filter_map(|event| {
            let script = child(event, "script")?;
            let name = event.attribute("activity").unwrap_or("click");
            let layout = name == "ready" && event.attribute("ref").map(str::trim) == Some("$layout");
            Some(parse_script(script, if layout { "layoutReady" } else { name }))
        })
        .collect()
}

fn parse_occur(n: Option<XmlNode>) -> Occur {
    let mut counts = [None; 3];
    for attribute in n.into_iter().flat_map(|n| n.attributes()).filter(|a| a.namespace().is_none()) {
        let slot = match attribute.name() {
            "min" => 0,
            "max" => 1,
            "initial" => 2,
            _ => continue,
        };
        counts[slot] = attribute.value().trim().parse::<i64>().ok();
    }
    let [minimum, maximum, initial] = counts;
    let min = minimum.unwrap_or(1).clamp(0, 1000) as usize;
    let max = maximum.or(Some(1)).filter(|&v| v >= 0).map(|v| (v.min(1000) as usize).max(min));
    let initial = initial.unwrap_or(min as i64).clamp(min as i64, max.unwrap_or(1000) as i64) as usize;
    Occur { min, max, initial }
}

fn parse_page_set(n: XmlNode, warnings: &mut Vec<String>, depth: usize) -> PageSet {
    fn visit(set: XmlNode, areas: &mut Vec<PageArea>, warnings: &mut Vec<String>, depth: usize) {
        for master in children(set, "pageArea") {
            let medium = child(master, "medium");
            let length = |key, fallback| medium.and_then(|m| attr_measure(m, key)).unwrap_or(fallback).clamp(1., 14400.);
            let (mut width, mut height) = (length("short", 612.), length("long", 792.));
            if medium.and_then(|m| m.attribute("orientation")) == Some("landscape") {
                std::mem::swap(&mut width, &mut height);
            }
            let mut item = PageArea {
                name: master.attribute("name").map(String::from),
                id: master.attribute("id").map(String::from),
                width,
                height,
                content: Vec::new(),
                content_names: Vec::new(),
                items: Vec::new(),
                occur_min: 0,
                occur_max: None,
            };
            let mut content = children(master, "contentArea");
            for area in content.by_ref().take(MAX_CONTENT_AREAS) {
                let dimension = |key, limit| attr_measure(area, key).unwrap_or(limit).clamp(1., limit);
                item.content.push(Rect::new(
                    attr_measure(area, "x").unwrap_or_default(),
                    attr_measure(area, "y").unwrap_or_default(),
                    dimension("w", width),
                    dimension("h", height),
                ));
                item.content_names.push((area.attribute("name").map(String::from), area.attribute("id").map(String::from)));
            }
            if content.next().is_some() {
                let note = format!("a page area has more than {MAX_CONTENT_AREAS} content areas; the rest are left out");
                if warnings.first() != Some(&note) {
                    warnings.insert(0, note);
                }
            }
            if item.content.is_empty() {
                item.content.push(Rect::new(0., 0., width, height));
            }
            if let Some(rule) = child(master, "occur") {
                let occur = parse_occur(Some(rule));
                (item.occur_min, item.occur_max) = (occur.min, occur.max);
            }
            item.items = master
                .children()
                .filter(|node| node.is_element())
                .filter_map(|node| parse_node(node, warnings, depth + 1, Layout::Positioned))
                .collect();
            areas.push(item);
        }
        if depth < MAX_DEPTH {
            for child in children(set, "pageSet") {
                visit(child, areas, warnings, depth + 1);
            }
        }
    }
    let mut areas = Vec::new();
    visit(n, &mut areas, warnings, depth);
    PageSet { areas }
}

/// A `subform` element: its own attributes, its page set if it has one, and the nodes it holds,
/// `depth` levels down (for the nesting limit). `set_layout` is the layout a `subformSet` takes
/// on from its container, in place of its own.
fn parse_subform(n: XmlNode, warnings: &mut Vec<String>, depth: usize, set_layout: Option<Layout>) -> Subform {
    #[derive(Default)]
    struct Directive<'a> {
        first: Option<XmlNode<'a>>,
        page: bool,
    }
    impl<'a> Directive<'a> {
        fn observe(&mut self, element: XmlNode<'a>) {
            let kind = element.attribute("targetType");
            let area = matches!(kind, Some("pageArea" | "contentArea"));
            self.page |= area;
            if area || kind.is_none() && text_attr(element, "target").is_some() {
                self.first.get_or_insert(element);
            }
        }
        fn resolve(self, legacy: Option<XmlNode>, kind: &str, target: &str) -> (bool, Option<String>, BreakMode) {
            let fallback = legacy.and_then(|node| node.attribute(kind));
            let old_page = matches!(fallback, Some("pageArea" | "contentArea"));
            let (name, mode) = match self.first {
                Some(node) => (text_attr(node, "target"), mode(node, "targetType")),
                None => (
                    legacy.filter(|_| fallback.is_none() || old_page).and_then(|node| text_attr(node, target)),
                    legacy.map_or_else(BreakMode::default, |node| mode(node, kind)),
                ),
            };
            (self.page || old_page || name.is_some(), name.map(String::from), mode)
        }
    }
    fn text_attr<'a>(n: XmlNode<'a>, key: &str) -> Option<&'a str> {
        n.attribute(key).map(str::trim).filter(|val| !val.is_empty())
    }
    fn mode(n: XmlNode, key: &str) -> BreakMode {
        BreakMode { content_area: n.attribute(key) == Some("contentArea"), start_new: text_attr(n, "startNew") == Some("1") }
    }
    let layout = set_layout.unwrap_or_else(|| Layout::parse(n.attribute("layout")));
    let mut sf = Subform { common: parse_common(n, warnings), layout, ..Subform::default() };
    let (mut before, mut after) = (Directive::default(), Directive::default());
    let (mut legacy, mut overflow, mut occur) = (None, None, None);
    for element in n.children().filter(|node| node.is_element()) {
        match element.tag_name().name() {
            "pageSet" => sf.page_set = Some(parse_page_set(element, warnings, depth + 1)),
            "breakBefore" => before.observe(element),
            "breakAfter" => after.observe(element),
            "break" => {
                legacy.get_or_insert(element);
            }
            "overflow" => {
                overflow.get_or_insert(element);
            }
            "occur" => {
                occur.get_or_insert(element);
            }
            _ => sf.children.extend(parse_node(element, warnings, depth + 1, layout)),
        }
    }
    (sf.break_before_page, sf.break_before_target, sf.break_before_mode) = before.resolve(legacy, "before", "beforeTarget");
    (sf.break_after_page, sf.break_after_target, sf.break_after_mode) = after.resolve(legacy, "after", "afterTarget");
    sf.overflow_target =
        overflow.and_then(|node| text_attr(node, "target")).or_else(|| legacy.and_then(|node| text_attr(node, "overflowTarget"))).map(String::from);
    sf.overflow_leader = overflow.and_then(|node| node.attribute("leader")).filter(|val| !val.is_empty()).map(String::from);
    sf.occur = parse_occur(occur);
    sf.scripts = parse_events(n);
    sf.column_widths =
        n.attribute("columnWidths").into_iter().flat_map(str::split_whitespace).filter_map(measure).take(256).map(|w| w.max(0.)).collect();
    sf
}

/// The template object element `c` stands for (a subform, area, field, draw or exclusion group,
/// with what it holds), or `None` for anything else and past [`MAX_DEPTH`] levels. What can't be
/// read faithfully is noted in `warnings`. `parent`: the layout of the container `c` is in, which
/// a `subformSet` takes on.
fn parse_node(c: XmlNode, warnings: &mut Vec<String>, depth: usize, parent: Layout) -> Option<Node> {
    if depth > MAX_DEPTH {
        return None;
    }
    let kind = c.tag_name().name();
    let node = match kind {
        "field" => Node::Field(Box::new(parse_field(c, warnings))),
        "subform" | "subformSet" => {
            let set = kind == "subformSet";
            let inherit = set.then_some(match parent {
                Layout::Table | Layout::Row => Layout::Tb,
                other => other,
            });
            let mut sf = parse_subform(c, warnings, depth, inherit);
            sf.set = set;
            Node::Subform(Box::new(sf))
        }
        "area" => {
            let common = parse_common(c, warnings);
            let children =
                c.children().filter(|n| n.is_element()).filter_map(|node| parse_node(node, warnings, depth + 1, Layout::Positioned)).collect();
            Node::Area(Box::new(Area { common, children }))
        }
        "draw" => {
            let common = parse_common(c, warnings);
            let value = parse_value(child(c, "value"), warnings);
            Node::Draw(Box::new(Draw { common, value }))
        }
        "exclGroup" => {
            let common = parse_common(c, warnings);
            let mut fields = Vec::new();
            let mut assist = None;
            let mut validate = None;
            for element in c.children().filter(|n| n.is_element()) {
                match element.tag_name().name() {
                    "field" => fields.push(parse_field(element, warnings)),
                    "assist" => {
                        assist.get_or_insert(element);
                    }
                    "validate" => {
                        validate.get_or_insert(element);
                    }
                    _ => {}
                }
            }
            let tooltip =
                assist.and_then(|a| child(a, "toolTip")).map(text_of).and_then(|text| (!text.trim().is_empty()).then(|| text.trim().into()));
            Node::ExclGroup(Box::new(ExclGroup {
                common,
                fields,
                tooltip,
                layout: Layout::parse(c.attribute("layout")),
                scripts: parse_events(c),
                required: must_be_filled(validate),
            }))
        }
        _ => return None,
    };
    Some(node)
}

/// Whether a `layout:ready` script numbers its own field: assigns it (`this.rawValue = …`, and in
/// FormCalc `$ = …` or `$.rawValue = …`) an expression that calls `xfa.layout.page(…)`,
/// `absPage(…)` or `pageCount()`. Such a field is one the layout numbers itself, page by page.
/// Its code is read (JavaScript, or FormCalc when `formcalc`), not its comments and strings, and
/// the calls are matched as whole names, with or without spaces before the parenthesis.
pub fn numbers_pages(script: &str, formcalc: bool) -> bool {
    own_page_role(script, formcalc).is_some()
}

/// The page-number role a `layout:ready` script gives its own field ([`numbers_pages`]): the page
/// count when what it assigns calls `pageCount()`, else the page number.
fn own_page_role(script: &str, formcalc: bool) -> Option<PageRole> {
    let code = code_of(script, formcalc);
    let (count, sheets, page) = if formcalc { ("pagecount", "sheetcount", "abspage") } else { ("pageCount", "sheetCount", "absPage") };
    let mut number = false;
    for original in own_assignments(&code, formcalc) {
        let lower;
        let rhs = if formcalc {
            lower = original.to_ascii_lowercase();
            &lower
        } else {
            original
        };
        if calls_layout(rhs, count) || calls_layout(rhs, sheets) {
            return Some(PageRole::Count);
        }
        if !number && (calls_layout(rhs, "page") || calls_layout(rhs, page)) {
            number = true;
        }
        if !number && rhs.contains("sheet") {
            let compact = rhs.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            number = compact.contains("layout.sheet(this)+1") || compact.contains("layout.sheet($)+1");
        }
    }
    number.then_some(PageRole::Number)
}

/// Most places a name is looked at as an assignment to the script's own field ([`own_assignments`]).
const MAX_ASSIGNMENTS: usize = 256;
/// Most bytes of an assignment's expression read ([`expression`]); a page-number expression is short.
const MAX_EXPRESSION: usize = 4096;

/// What the statements of `code` assign to the script's own field: the expression after `=` of
/// each `this.rawValue = …` (in FormCalc also `$.rawValue = …` and `$ = …`) that starts a
/// statement. The expression runs to a `;` (JavaScript) or to the end of a line that completes it:
/// brackets closed and not ending in an operator, so `this.rawValue =` with its value on the next
/// line, or a sum broken over lines, is read whole.
fn own_assignments(code: &str, formcalc: bool) -> Vec<&str> {
    let names = if formcalc { &["this.rawValue", "$.rawValue", "$"][..] } else { &["this.rawValue"][..] };
    let mut assignments = Vec::new();
    for &name in names {
        assignments.extend(code.match_indices(name).take(MAX_ASSIGNMENTS).filter_map(|(pos, matched)| {
            let head = code[..pos].trim_end_matches([' ', '\t']);
            if !head.is_empty() && !head.ends_with(['\r', '\n', ';', '{', '}']) {
                return None;
            }
            let rest = &code[pos + matched.len()..];
            let rhs = rest.trim_start().strip_prefix('=')?;
            (!rhs.starts_with('=')).then(|| expression(rhs, formcalc))
        }));
    }
    assignments
}

/// The expression at the start of `rhs` (what follows an `=`): to a `;` outside brackets in
/// JavaScript, or to a line break once something is written, the brackets are closed and the
/// line doesn't end in an operator that continues it.
fn expression(rhs: &str, formcalc: bool) -> &str {
    let text = &rhs[..rhs.floor_char_boundary(MAX_EXPRESSION.min(rhs.len()))];
    let mut open = 0i32;
    let mut complete = false;
    let cut = text
        .char_indices()
        .find_map(|(i, c)| {
            if open <= 0 && ((!formcalc && c == ';') || (c == '\n' && complete)) {
                return Some(i);
            }
            match c {
                '(' | '[' | '{' => open += 1,
                ')' | ']' | '}' => open -= 1,
                _ => {}
            }
            if !c.is_whitespace() {
                complete = !"+-*/%=,(&|?:.<>!".contains(c);
            }
            None
        })
        .unwrap_or(text.len());
    &text[..cut]
}

/// Whether `code` calls `layout.<method>(…)`: the method's whole name after `layout.` (spaces
/// allowed around the dot), then `(` after any spaces.
fn calls_layout(code: &str, method: &str) -> bool {
    code.match_indices(method).any(|(at, name)| {
        if !code[at + name.len()..].trim_start().starts_with('(') {
            return false;
        }
        let prefix = code[..at].trim_end().strip_suffix('.').and_then(|part| part.trim_end().strip_suffix("layout"));
        prefix.is_some_and(|s| !s.ends_with(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$')))
    })
}

/// `script` with its comments blanked out and each string literal left as a bare `"`: `//` and
/// `/* */` comments and `'…'`, `"…"` and `` `…` `` strings (with `\` escapes) in JavaScript; `;`
/// and `//` comments and `"…"` strings (a doubled `""` inside) in FormCalc. Line breaks stay. An
/// unclosed comment or string runs to the end.
fn code_of(script: &str, formcalc: bool) -> String {
    let bytes = script.as_bytes();
    let (mut start, mut at) = (0, 0);
    let mut clean = String::with_capacity(script.len());
    while at < bytes.len() {
        let byte = bytes[at];
        let next = bytes.get(at + 1).copied();
        if (byte == b'/' && next == Some(b'/')) || (formcalc && byte == b';') {
            clean.push_str(&script[start..at]);
            at = script[at..].find('\n').map_or(bytes.len(), |delta| at + delta);
        } else if !formcalc && byte == b'/' && next == Some(b'*') {
            clean.push_str(&script[start..at]);
            clean.push(' ');
            at = script[at + 2..].find("*/").map_or(bytes.len(), |delta| at + 4 + delta);
        } else if byte == b'"' || !formcalc && matches!(byte, b'\'' | b'\x60') {
            clean.push_str(&script[start..at]);
            clean.push('"');
            at += 1;
            while at < bytes.len() {
                let c = bytes[at];
                at += 1;
                if !formcalc && c == b'\\' {
                    at = (at + 1).min(bytes.len());
                } else if c == byte {
                    if formcalc && bytes.get(at) == Some(&byte) {
                        at += 1;
                    } else {
                        break;
                    }
                }
            }
        } else {
            at += 1;
            continue;
        }
        start = at;
    }
    clean.push_str(&script[start..]);
    clean
}

/// Which page-number role a field with a layout:ready script plays, if any.
fn page_role(f: &Field) -> Option<PageRole> {
    // Any of its layout:ready scripts, past a form:ready one.
    f.scripts.iter().filter(|s| s.activity == "layoutReady").find_map(|s| own_page_role(&s.text, s.formcalc))
}

#[derive(Default)]
struct TemplateIndex {
    embeds: std::collections::BTreeSet<String>,
    roles: Vec<(String, PageRole)>,
}

impl TemplateIndex {
    fn value(&mut self, value: &Value) {
        if let Value::Rich(text) = value {
            for id in text.paragraphs.iter().flat_map(|p| &p.runs).filter_map(|run| run.embed.as_ref()) {
                if !self.embeds.contains(id) {
                    self.embeds.insert(id.clone());
                }
            }
        }
    }
    fn field(&mut self, field: &Field) {
        self.value(&field.value);
        if let Some(caption) = &field.caption {
            self.value(&caption.value);
        }
    }
    fn nodes(&mut self, nodes: &[Node], depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for node in nodes {
            match node {
                Node::Field(field) => {
                    self.field(field);
                    if let Some(id) = &field.common.id
                        && let Some(role) = page_role(field)
                    {
                        self.roles.push((id.clone(), role));
                    }
                }
                Node::Draw(draw) => self.value(&draw.value),
                Node::ExclGroup(group) => group.fields.iter().for_each(|field| self.field(field)),
                Node::Area(area) => self.nodes(&area.children, depth + 1),
                Node::Subform(sf) => self.subform(sf, depth),
            }
        }
    }
    fn subform(&mut self, sf: &Subform, depth: usize) {
        self.nodes(&sf.children, depth + 1);
        if let Some(set) = &sf.page_set {
            for area in &set.areas {
                self.nodes(&area.items, depth + 1);
            }
        }
    }
}

/// Parse a template packet. Returns the template and the warnings met on the way.
pub fn parse(xml: &str) -> Result<(Template, Vec<String>), XfaError> {
    template_from_xml(&open_packet(xml)?)
}

pub(crate) fn open_packet(xml: &str) -> Result<crate::xml::Document, XfaError> {
    let limit = crate::packets::MAX_TEMPLATE_TEXT;
    if xml.len() > limit {
        return Err(XfaError::TooLarge(format!("the template is {} bytes, past the {limit} bytes the reader accepts", xml.len())));
    }
    let depth = crate::xml_nesting_depth(xml);
    if depth > crate::MAX_XML_DEPTH {
        return Err(XfaError::Malformed(format!(
            "the template nests XML elements {depth} deep, past the {} the reader accepts",
            crate::MAX_XML_DEPTH
        )));
    }
    crate::xml::Document::parse_with_options(xml, XML_OPTIONS).map_err(|err| XfaError::Malformed(format!("template XML: {err}")))
}

const XML_OPTIONS: crate::xml::ParsingOptions = crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES };

pub(crate) fn template_from_xml(source: &crate::xml::Document) -> Result<(Template, Vec<String>), XfaError> {
    use crate::xml::Document;
    let root = source.root_element();
    let packet = std::iter::once(root)
        .chain(root.children())
        .find(|node| {
            node.is_element()
                && node.tag_name().name() == "template"
                && (node.tag_name().namespace().is_some_and(|uri| uri.contains("xfa-template")) || child(*node, "subform").is_some())
        })
        .ok_or_else(|| XfaError::Malformed("no <template> element".into()))?;
    let (expanded, mut warnings) = crate::proto::expand(packet);
    let resolved = expanded.as_deref().and_then(|text| match Document::parse_with_options(text, XML_OPTIONS) {
        Ok(doc) => Some(doc),
        Err(err) => {
            warnings.push(format!("the template with its prototypes resolved could not be read again ({err}); it is read without them"));
            None
        }
    });
    let packet = resolved.as_ref().map_or(packet, Document::root_element);
    let element = child(packet, "subform").ok_or_else(|| XfaError::Malformed("the template has no root subform".into()))?;
    let mut subform = parse_subform(element, &mut warnings, 0, None);
    if subform.page_set.is_none() {
        subform.page_set = child(packet, "pageSet").map(|node| parse_page_set(node, &mut warnings, 0));
    }
    let form = children(root, "form").find(|node| node.tag_name().namespace().is_some_and(|uri| uri.contains("xfa-form")));
    if let Some(saved) = form.and_then(|node| child(node, "subform")) {
        if let Some(state) = saved.attribute("presence") {
            subform.common.presence = Presence::parse(Some(state));
        }
        apply_saved_state(&mut subform.children, saved, 0);
    }
    let mut index = TemplateIndex::default();
    index.subform(&subform, 0);
    let mut template =
        Template { root: subform, page_roles: index.roles, embedded: index.embeds, embedded_paths: Default::default(), cache: Default::default() };
    if !template.embedded.is_empty() {
        template.embedded_paths = crate::data::fields_with_ids(&template)
            .into_iter()
            .filter(|(id, ..)| template.embedded.contains(*id))
            .map(|(_, som, _)| crate::data::data_path(&template, &som).into_iter().map(|(name, _)| name).collect())
            .collect();
    }
    Ok((template, warnings))
}

pub(crate) fn parse_access(a: Option<&str>) -> Option<Access> {
    Some(match a? {
        "readOnly" => Access::ReadOnly,
        "protected" => Access::Protected,
        "nonInteractive" => Access::NonInteractive,
        "open" => Access::Open,
        _ => return None,
    })
}

/// Apply the saved state of a form packet (`saved`: the element matching the container whose
/// children `nodes` are) to the template: the `presence` and `access` a script gave an object
/// before the form was saved, which is restored on opening. Objects are matched by
/// name and position among the same-named; of the instances of a repeating subform only the
/// first is read, as the template has it once.
fn apply_saved_state(nodes: &mut [Node], saved: XmlNode, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let mut states = std::collections::HashMap::<&str, std::collections::VecDeque<XmlNode>>::new();
    for entry in saved
        .children()
        .filter(|c| c.is_element() && matches!(c.tag_name().name(), "subform" | "subformSet" | "area" | "field" | "draw" | "exclGroup"))
    {
        if let Some(name) = entry.attribute("name").filter(|s| !s.is_empty()) {
            states.entry(name).or_default().push_back(entry);
        }
    }
    for node in nodes {
        let Some(entry) = node.common().name.as_deref().and_then(|name| states.get_mut(name)?.pop_front()) else { continue };
        let common = match node {
            Node::Subform(sf) => {
                apply_saved_state(&mut sf.children, entry, depth + 1);
                &mut sf.common
            }
            Node::Area(area) => {
                apply_saved_state(&mut area.children, entry, depth + 1);
                &mut area.common
            }
            Node::Field(field) => {
                if let Some(access) = parse_access(entry.attribute("access")) {
                    field.access = access;
                }
                if let Some(caption) = &mut field.caption
                    && let Some(label) = ["caption", "value", "text"].into_iter().try_fold(entry, child).and_then(|element| element.text())
                {
                    caption.value = Value::Text(label.to_owned());
                }
                &mut field.common
            }
            Node::Draw(draw) => &mut draw.common,
            Node::ExclGroup(group) => &mut group.common,
        };
        if let Some(presence) = entry.attribute("presence") {
            common.presence = Presence::parse(Some(presence));
        }
    }
}

#[cfg(test)]
#[path = "props_tests.rs"]
mod props_tests;
