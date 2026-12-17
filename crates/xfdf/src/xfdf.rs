use super::common::{
    MAX_DEPTH, arr, check_form_xml_depth, csv, el_text, esc, hex, n, nums_of, parse_form_xml, parse_hex, quad_has_area, rect_strict, text_of,
    walk_xfdf,
};
use super::*;
use craft_xfdf::grammar::{
    AnnotFormat, BorderStyle, CaretSymbol, SUBTYPES, format_flags, format_pairs, pairs, parse_flags, parse_format_attrs, rich_plain,
    rich_text_element, standalone, with_comment_nodes, write_format_attrs,
};

// ── export ──────────────────────────────────────────────────────────────────────────────────

/// A compact catalog of annotations in page order. Reply edges are intrusive linked lists
/// indexed by the parent reference, so even a 100,000-comment chain needs no recursion or
/// per-thread allocation.
struct Catalog {
    comments: Vec<Comment>,
    first_reply: HashMap<ObjRef, usize>,
    used_names: HashSet<String>,
}

struct Comment {
    position: (usize, usize),
    object: Option<ObjRef>,
    name: Option<String>,
    next_reply: Option<usize>,
}

impl Catalog {
    fn load(doc: &Document, pages: &[baya_pdf_model::Page], threads: bool) -> Self {
        let mut result = Self { comments: Vec::new(), first_reply: HashMap::new(), used_names: HashSet::new() };
        each_annot(doc, pages, |position, entry, dict| {
            let name = text_of(doc, dict, b"NM").filter(|value| !value.is_empty());
            if let Some(name) = &name {
                result.used_names.insert(name.clone());
            }
            let next_reply = dict.get(b"IRT").and_then(Object::as_ref).and_then(|parent| {
                if threads {
                    result.first_reply.insert(parent, result.comments.len())
                } else {
                    result.first_reply.insert(parent, usize::MAX);
                    None
                }
            });
            result.comments.push(Comment { position, object: entry.as_ref(), name, next_reply });
        });
        result
    }

    fn selection(&self, which: &[(usize, usize)]) -> HashSet<(usize, usize)> {
        let roots: HashSet<_> = which.iter().copied().collect();
        let mut selected = HashSet::with_capacity(roots.len());
        let mut queue = Vec::new();
        for comment in &self.comments {
            if roots.contains(&comment.position) {
                selected.insert(comment.position);
                queue.extend(comment.object);
            }
        }
        // Visit each parent once, including chains with cycles or repeated references.
        let mut expanded = HashSet::new();
        let mut cursor = 0;
        while let Some(parent) = queue.get(cursor).copied() {
            cursor += 1;
            if !expanded.insert(parent) {
                continue;
            }
            let mut child = self.first_reply.get(&parent).copied();
            while let Some(comment) = child.and_then(|index| self.comments.get(index)) {
                if selected.insert(comment.position) {
                    queue.extend(comment.object);
                }
                child = comment.next_reply;
            }
        }
        selected
    }

    fn names(mut self, selected: Option<&HashSet<(usize, usize)>>) -> HashMap<ObjRef, String> {
        let mut names = HashMap::new();
        for comment in self.comments {
            let Some(reference) = comment.object else { continue };
            if let Some(name) = comment.name {
                names.insert(reference, name);
            } else if self.first_reply.contains_key(&reference) || selected.is_some_and(|set| set.contains(&comment.position)) {
                let (page, index) = comment.position;
                let mut candidate = format!("baya-pdf-{page}-{index}");
                while self.used_names.contains(&candidate) {
                    candidate.push('x');
                }
                self.used_names.insert(candidate.clone());
                names.insert(reference, candidate);
            }
        }
        names
    }
}

fn each_annot(doc: &Document, pages: &[baya_pdf_model::Page], mut visit: impl FnMut((usize, usize), &Object, &Dict)) {
    fn annotations(doc: &Document, page: usize, items: &[Object], visit: &mut impl FnMut((usize, usize), &Object, &Dict)) {
        for (index, entry) in items.iter().enumerate() {
            if let Some(direct) = entry.as_dict() {
                visit((page, index), entry, direct);
            } else if matches!(entry, Object::Ref(_))
                && let Some(indirect) = doc.resolve(entry).as_dict()
            {
                visit((page, index), entry, indirect);
            }
        }
    }
    for (i, page) in pages.iter().enumerate() {
        let Some(entries) = page.dict.get(b"Annots") else { continue };
        if let Some(array) = entries.as_array() {
            annotations(doc, i, array, &mut visit);
        } else if let Some(array) = doc.resolve(entries).as_array() {
            annotations(doc, i, array, &mut visit);
        }
    }
}

#[cfg(test)]
fn annots_with_replies(doc: &Document, which: &[(usize, usize)]) -> HashSet<(usize, usize)> {
    Catalog::load(doc, &baya_pdf_model::pages(doc), true).selection(which)
}

/// The namespace of Baya PDF's own attributes in XFDF (`baya-pdf:keys`): other readers skip them.
pub(crate) const BAYA_PDF_NS: &str = "urn:baya-pdf:xfdf:1";
/// At most this much text in a `baya-pdf:keys` attribute is read.
const MAX_OWN_KEYS: usize = 64 * 1024;

/// Include only document-independent values. The same bound limits importing and exporting
/// clipboard metadata, even if a custom value contains a wide nested array.
fn portable(value: &Object, depth: usize) -> bool {
    if depth > 4 {
        return false;
    }
    match value {
        Object::Array(values) => depth < 4 && values.iter().all(|value| portable(value, depth + 1)),
        Object::Dict(values) => depth < 4 && values.iter().all(|(_, value)| portable(value, depth + 1)),
        Object::Ref(_) | Object::Stream(_) => false,
        _ => true,
    }
}

fn own_keys(dict: &Dict) -> Option<String> {
    fn weight(value: &Object, level: usize) -> usize {
        let mut bytes = 360usize;
        if level > 4 {
            return MAX_OWN_KEYS + 1;
        }
        match value {
            Object::Array(items) => {
                for item in items {
                    bytes = bytes.saturating_add(weight(item, level + 1));
                    if bytes > MAX_OWN_KEYS {
                        break;
                    }
                }
            }
            Object::Dict(entries) => {
                for (key, item) in entries.iter() {
                    bytes = bytes.saturating_add(key.len().saturating_mul(3)).saturating_add(weight(item, level + 1));
                    if bytes > MAX_OWN_KEYS {
                        break;
                    }
                }
            }
            Object::String(value) => bytes = bytes.saturating_add(value.bytes.len().saturating_mul(4)),
            Object::Name(value) => bytes = bytes.saturating_add(value.len().saturating_mul(3)),
            Object::Ref(_) | Object::Stream(_) => return MAX_OWN_KEYS + 1,
            _ => {}
        }
        bytes
    }
    let mut metadata = Dict::new();
    let mut remaining = MAX_OWN_KEYS - 8;
    for (key, value) in dict.iter().filter(|(key, _)| key.starts_with(b"PC")) {
        let amount = key.len().saturating_mul(3).saturating_add(weight(value, 0));
        if amount > remaining || !portable(value, 0) {
            continue;
        }
        let mut probe = Vec::new();
        craft_pdf::cos::serialize(value, &mut probe);
        if std::str::from_utf8(&probe).is_ok() {
            remaining -= amount;
            metadata.set(key.clone(), value.clone());
        }
    }
    if metadata.is_empty() {
        return None;
    }
    let mut wire = Vec::new();
    craft_pdf::cos::serialize(&Object::Dict(metadata), &mut wire);
    String::from_utf8(wire).ok()
}

fn read_own_keys(node: &craft_xml::El, inherited: &[(String, String)], dict: &mut Dict) {
    let value = node.attrs.iter().find_map(|(attribute, text)| {
        let (prefix, local) = attribute.split_once(':')?;
        if local != "keys" || text.len() > MAX_OWN_KEYS {
            return None;
        }
        let namespace = node
            .ns_decls()
            .find(|(name, _)| *name == prefix)
            .map(|(_, uri)| uri)
            .or_else(|| inherited.iter().rev().find_map(|(name, uri)| (name == prefix).then_some(uri.as_str())));
        (namespace == Some(BAYA_PDF_NS)).then_some(text)
    });
    if let Some(value) = value
        && let Ok(Object::Dict(meta)) = craft_pdf::cos::Lexer::new(value.as_bytes(), 0).object()
    {
        for (key, value) in meta.iter().filter(|(key, value)| key.starts_with(b"PC") && portable(value, 0)) {
            if !dict.contains(key) {
                dict.set(key.clone(), value.clone());
            }
        }
    }
}

fn format_attrs(doc: &Document, annot: &Dict, subtype: &[u8], output: &mut String) {
    let object = |dict: &Dict, key: &[u8]| dict.get(key).map(|value| doc.resolve(value));
    let number = |dict: &Dict, key: &[u8]| object(dict, key).and_then(|value| value.as_f64()).filter(|v| v.is_finite());
    let integer = |key: &[u8]| object(annot, key).and_then(|value| value.as_int());
    let flag = |key: &[u8]| match object(annot, key).as_deref() {
        Some(Object::Bool(value)) => Some(*value),
        _ => None,
    };
    let border = object(annot, b"BS");
    let legacy = object(annot, b"Border");
    let effect = object(annot, b"BE");
    let mut format = AnnotFormat {
        cloudy_intensity: effect
            .as_deref()
            .and_then(Object::as_dict)
            .filter(|effect| effect.name(b"S") == Some(b"C"))
            .map(|effect| number(effect, b"I")),
        rotation: integer(b"Rotate"),
        justification: integer(b"Q"),
        fringe: nums_of(doc, annot.get(b"RD")).try_into().ok(),
        leader_length: number(annot, b"LL"),
        leader_extend: number(annot, b"LLE"),
        leader_offset: number(annot, b"LLO"),
        caption: flag(b"Cap"),
        caption_style: object(annot, b"CP").and_then(|value| value.as_name().map(|name| String::from_utf8_lossy(name).into_owned())),
        caption_offset: nums_of(doc, annot.get(b"CO")).try_into().ok(),
        symbol: object(annot, b"Sy").and_then(|value| match value.as_name()? {
            b"P" => Some(CaretSymbol::Paragraph),
            b"None" => Some(CaretSymbol::None),
            _ => None,
        }),
        overlay_text: text_of(doc, annot, b"OverlayText"),
        overlay_text_repeat: flag(b"Repeat"),
        ..Default::default()
    };
    if let Some(border) = border.as_deref().and_then(Object::as_dict) {
        format.width = number(border, b"W");
        format.border_style = object(border, b"S").and_then(|value| match value.as_name()? {
            b"D" => Some(BorderStyle::Dash),
            b"B" => Some(BorderStyle::Bevelled),
            b"I" => Some(BorderStyle::Inset),
            b"U" => Some(BorderStyle::Underline),
            _ => None,
        });
        let dashes = nums_of(doc, border.get(b"D"));
        format.dashes = (!dashes.is_empty()).then_some(dashes);
    } else if let Some(values) = legacy.as_deref().and_then(Object::as_array) {
        format.width = values.get(2).and_then(|value| doc.resolve(value).as_f64());
        let dashes = nums_of(doc, values.get(3));
        if !dashes.is_empty() {
            format.border_style = Some(BorderStyle::Dash);
            format.dashes = Some(dashes);
        }
    }
    write_format_attrs(&format, subtype == b"FreeText", output);
}

fn read_format(node: &craft_xml::El, output: &mut Dict) {
    let format = parse_format_attrs(node);
    if format.width.is_some() || format.border_style.is_some() || format.dashes.is_some() {
        let mut properties: Dict = [
            (b"W".to_vec(), Object::Real(format.width.unwrap_or(1.0).max(0.0))),
            (b"S".to_vec(), Object::name(format.border_style.map_or("S", BorderStyle::as_pdf_name))),
        ]
        .into_iter()
        .collect();
        if let Some(pattern) = format.dashes {
            properties.set(b"D".to_vec(), arr(&pattern));
        }
        output.set(b"BS".to_vec(), Object::Dict(properties));
    }
    if let Some(intensity) = format.cloudy_intensity {
        let cloud =
            [(b"S".to_vec(), Object::name("C")), (b"I".to_vec(), Object::Real(intensity.unwrap_or(1.0).clamp(0.0, 2.0)))].into_iter().collect();
        output.set(b"BE".to_vec(), Object::Dict(cloud));
    }

    let properties: &[(&[u8], Option<Object>)] = &[
        (b"Rotate", format.rotation.map(Object::Int)),
        (b"Q", format.justification.map(Object::Int)),
        (b"RD", format.fringe.map(|bounds| arr(&bounds))),
        (b"LL", format.leader_length.map(Object::Real)),
        (b"LLE", format.leader_extend.map(Object::Real)),
        (b"LLO", format.leader_offset.map(Object::Real)),
        (b"Cap", format.caption.map(Object::Bool)),
        (b"CP", format.caption_style.as_deref().map(Object::name)),
        (b"CO", format.caption_offset.map(|position| arr(&position))),
        (b"Sy", format.symbol.map(|symbol| Object::name(symbol.as_pdf_name()))),
        (b"OverlayText", format.overlay_text.as_deref().map(|text| PdfString::text(text).into())),
        (b"Repeat", format.overlay_text_repeat.map(Object::Bool)),
    ];
    for &(name, ref entry) in properties {
        if let Some(value) = entry {
            output.set(name.to_vec(), value.clone());
        }
    }
}

fn xfdf_annot_children(doc: &Document, xml: &mut String, annot: &Dict, page: usize, budget: Option<&mut usize>) {
    let rich = text_of(doc, annot, b"RC");
    let markup = rich.as_deref().and_then(rich_text_element);
    match text_of(doc, annot, b"Contents") {
        Some(plain) => write_element(xml, "contents", &esc(&plain)),
        None if rich.is_some() && markup.is_none() => write_element(xml, "contents", ""),
        None => {}
    }
    if let Some(rich) = rich {
        let content = markup.unwrap_or_else(|| esc(&rich));
        write_element(xml, "contents-richtext", &content);
    }
    for (key, tag) in [(b"DA", "defaultappearance"), (b"DS", "defaultstyle")] {
        if let Some(value) = text_of(doc, annot, key) {
            write_element(xml, tag, &esc(&value));
        }
    }
    if let Some(value) = budget.and_then(|budget| super::appearance::encode(doc, annot, budget)) {
        write_element(xml, "appearance", &value);
    }
    if let Some(list) = annot.get(b"InkList").map(|value| doc.resolve(value))
        && let Some(list) = list.as_array().filter(|items| !items.is_empty())
    {
        xml.push_str("<inklist>");
        for stroke in list {
            let values = nums_of(doc, Some(stroke));
            write_element(xml, "gesture", &format_pairs(values.as_chunks().0));
        }
        xml.push_str("</inklist>");
    }
    let vertices = nums_of(doc, annot.get(b"Vertices"));
    let points = vertices.as_chunks().0;
    if !points.is_empty() {
        write_element(xml, "vertices", &format_pairs(points));
    }
    if let Some(value) = annot.get(b"Popup").map(|value| doc.resolve(value))
        && let Some(pop) = value.as_dict()
        && let [left, bottom, right, top] = nums_of(doc, pop.get(b"Rect")).as_slice()
    {
        let state = if matches!(pop.get(b"Open"), Some(Object::Bool(true))) { "yes" } else { "no" };
        let _ = write!(xml, "<popup page=\"{page}\" rect=\"{},{},{},{}\" open=\"{state}\"/>", n(*left), n(*bottom), n(*right), n(*top));
    }
}

fn write_element(xml: &mut String, tag: &str, escaped_value: &str) {
    let _ = write!(xml, "<{tag}>{escaped_value}</{tag}>");
}

/// `own`: write each comment's Baya PDF keys too (see [`own_keys`]), for a copy and paste.
fn xfdf_annots(doc: &Document, out: &mut String, which: Option<&[(usize, usize)]>) {
    if which.is_some_and(<[_]>::is_empty) {
        return;
    }
    let pages = baya_pdf_model::pages(doc);
    let own = which.is_some();
    let catalog = Catalog::load(doc, &pages, own);
    let selected = which.map(|which| catalog.selection(which));
    let names = catalog.names(selected.as_ref());
    let mut appearance_budget = super::appearance::MAX_IMPORT_APPEARANCE_BYTES;
    each_annot(doc, &pages, |(page, index), item, dict| {
        if selected.as_ref().is_some_and(|set| !set.contains(&(page, index))) {
            return;
        }
        let Some(kind) = dict.name(b"Subtype") else { return };
        let Some((_, tag)) = SUBTYPES.iter().find(|(type_name, _)| type_name.as_bytes() == kind) else { return };
        let _ = write!(out, "<{tag} page=\"{page}\"");
        let rect = rect_strict(doc, dict.get(b"Rect")).map(normalized);
        if let Some(rect) = rect {
            numeric_attr(out, "rect", &rect);
        }
        if let Some(name) = item.as_ref().and_then(|id| names.get(&id)) {
            attr(out, "name", name);
        } else if let Some(name) = text_of(doc, dict, b"NM") {
            attr(out, "name", &name);
        }
        const METADATA: &[(&[u8], &str)] = &[
            (b"T", "title"),
            (b"Subj", "subject"),
            (b"M", "date"),
            (b"CreationDate", "creationdate"),
            (b"RT", "replyType"),
            (b"State", "state"),
            (b"StateModel", "statemodel"),
            (b"Name", "icon"),
        ];
        for &(key, key_xml) in METADATA {
            if let Some(value) = text_of(doc, dict, key) {
                attr(out, key_xml, &value);
            }
        }
        let field_flags = dict.get(b"F").and_then(|value| doc.resolve(value).as_int()).unwrap_or(0);
        attr(out, "flags", &format_flags(field_flags));
        for (key, label) in [(b"C".as_slice(), "color"), (b"IC", "interior-color")] {
            if let Some(value) = hex(&nums_of(doc, dict.get(key))) {
                attr(out, label, &value);
            }
        }
        if let Some(alpha) = dict.get(b"CA").and_then(|value| doc.resolve(value).as_f64()).filter(|value| value.is_finite()) {
            attr(out, "opacity", &n(alpha));
        }
        format_attrs(doc, dict, kind, out);
        numeric_attr(out, "coords", &nums_of(doc, dict.get(b"QuadPoints")));
        if let [sx, sy, ex, ey] = nums_of(doc, dict.get(b"L")).as_slice() {
            numeric_attr(out, "start", &[*sx, *sy]);
            numeric_attr(out, "end", &[*ex, *ey]);
        }
        let line_end = dict.get(b"LE").map(|value| doc.resolve(value));
        if let Some([head, tail]) = line_end.as_ref().and_then(|value| value.as_array()).map(Vec::as_slice) {
            for (name, value) in [("head", head), ("tail", tail)] {
                attr(out, name, &String::from_utf8_lossy(value.as_name().unwrap_or(b"None")));
            }
        }
        let callout = nums_of(doc, dict.get(b"CL"));
        if matches!(callout.len(), 4 | 6) {
            numeric_attr(out, "callout", &callout);
            if let Some(name) = line_end.as_ref().and_then(|value| value.as_name()) {
                attr(out, "head", &String::from_utf8_lossy(name));
            }
        }
        if let Some(intent) = dict.get(b"IT").map(|value| doc.resolve(value))
            && let Some(intent) = intent.as_name()
        {
            let text = String::from_utf8_lossy(intent);
            attr(out, "intent", &text);
            attr(out, "IT", &text);
        }
        if let Some(parent) = dict.reference(b"IRT").and_then(|id| names.get(&id)) {
            attr(out, "inreplyto", parent);
        }
        if own && let Some(meta) = own_keys(dict) {
            attr(out, "baya-pdf:keys", &meta);
        }
        out.push('>');
        let appearance = rect.is_some_and(|[l, b, r, t]| l != r && b != t) && kind != b"Redact" && (own || kind == b"Stamp");
        xfdf_annot_children(doc, out, dict, page, appearance.then_some(&mut appearance_budget));
        let _ = writeln!(out, "</{tag}>");
    });
}

fn attr(output: &mut String, name: &str, value: &str) {
    let _ = write!(output, " {name}=\"{}\"", esc(value));
}

fn numeric_attr(output: &mut String, name: &str, values: &[f64]) {
    if let Some((&first, rest)) = values.split_first() {
        let _ = write!(output, " {name}=\"{}", n(first));
        for &value in rest {
            output.push(',');
            output.push_str(&n(value));
        }
        output.push('"');
    }
}

fn xfdf_fields(doc: &Document, output: &mut String) {
    #[derive(Default)]
    struct Field<'a> {
        name: &'a str,
        values: Vec<String>,
        children: Vec<usize>,
    }
    let entries: Vec<_> = field_data(doc).collect();
    let mut lookup = HashMap::new();
    let mut arena = vec![Field::default()];
    for (name, values) in &entries {
        let mut parent = 0;
        for part in name.splitn(MAX_DEPTH, '.') {
            parent = *lookup.entry((parent, part)).or_insert_with(|| {
                let index = arena.len();
                arena[parent].children.push(index);
                arena.push(Field { name: part, ..Default::default() });
                index
            });
        }
        arena[parent].values.clone_from(values);
    }

    let mut stack = vec![arena[0].children.iter()];
    while let Some(children) = stack.last_mut() {
        if let Some(&index) = children.next() {
            let field = &arena[index];
            let _ = write!(output, "<field name=\"{}\">", esc(field.name));
            for value in &field.values {
                let _ = write!(output, "<value>{}</value>", esc(value));
            }
            stack.push(field.children.iter());
        } else {
            stack.pop();
            if !stack.is_empty() {
                output.push_str("</field>\n");
            }
        }
    }
}

/// Export selected comments and their complete reply threads in page order.
pub fn export_xfdf_comments(doc: &Document, which: &[(usize, usize)], file: &str) -> String {
    exchange_xml(doc, file, Some(Some(which)), false)
}

/// What a comment of an XFDF text looks like, for drawing a bundle of copied comments before
/// it is placed: its geometry in user space and its colour (RGB 0–1).
#[derive(Clone, Debug, PartialEq)]
pub enum Outline {
    /// A box: notes, squares, text boxes, stamps, attachments, carets (`round` for a circle).
    Rect { rect: [f64; 4], round: bool, color: Option<[f64; 3]> },
    /// A line or arrow, and a callout's leader.
    Line { points: Vec<[f64; 2]>, color: Option<[f64; 3]> },
    /// A polygon (closed) or connected lines.
    Poly { points: Vec<[f64; 2]>, closed: bool, color: Option<[f64; 3]> },
    /// Freehand strokes.
    Ink { strokes: Vec<Vec<[f64; 2]>>, color: Option<[f64; 3]> },
    /// Text markup: each quad is x1,y1 (upper left), x2,y2 (upper right), x3,y3 (lower left), x4,y4.
    Quads { quads: Vec<[f64; 8]>, color: Option<[f64; 3]> },
    /// A text box's text, from the top-left of its box (`rect`, which it wraps in), at its font
    /// `size` in points and in its text colour.
    Text { rect: [f64; 4], text: String, size: f64, color: Option<[f64; 3]> },
}

/// Shapes that follow the pointer when pasting copied comments.
pub fn comment_outlines(text: &str) -> Vec<Outline> {
    let mut shapes = Vec::new();
    top_level_comments(text, |node| {
        let kind = node.local().to_ascii_lowercase();
        let color = node.attr("color").and_then(parse_hex);
        let rect = numbers(node.attr("rect")).map(normalized);
        let body = |child| node.child(craft_xml::Local(child)).map(el_text);
        match kind.as_str() {
            "line" => {
                if let (Some(from), Some(to)) = (numbers(node.attr("start")), numbers(node.attr("end"))) {
                    shapes.push(Outline::Line { points: vec![from, to], color });
                }
                return;
            }
            "polygon" | "polyline" => {
                let points = body("vertices").map_or_else(Vec::new, |text| pairs(&text));
                if points.len() > 1 {
                    shapes.push(Outline::Poly { points, closed: kind == "polygon", color });
                }
                return;
            }
            "ink" => {
                if let Some(ink) = node.child(craft_xml::Local("inklist")) {
                    let strokes: Vec<_> =
                        ink.children(craft_xml::Local("gesture")).map(|node| pairs(&el_text(node))).filter(|points| !points.is_empty()).collect();
                    if !strokes.is_empty() {
                        shapes.push(Outline::Ink { strokes, color });
                    }
                }
                return;
            }
            "highlight" | "underline" | "strikeout" | "squiggly" | "redact" => {
                let geometry = node.attr("coords").map(csv).unwrap_or_default();
                let quads = geometry.as_chunks::<8>().0;
                if !quads.is_empty() {
                    shapes.push(Outline::Quads { quads: quads.to_vec(), color });
                    return;
                }
            }
            "stamp" => {
                if let Some(rect) = rect
                    && let Some(mark) = node.attr("icon").and_then(|icon| baya_pdf_annot::FillMark::from_name(icon.as_bytes()))
                {
                    if mark == baya_pdf_annot::FillMark::Dot {
                        let [l, b, r, t] = rect;
                        let radius = (r - l).min(t - b) * 0.3;
                        let (x, y) = (l.midpoint(r), b.midpoint(t));
                        shapes.push(Outline::Rect { rect: [x - radius, y - radius, x + radius, y + radius], round: true, color });
                    }
                    shapes.extend(mark.strokes(rect).into_iter().map(|points| Outline::Line { points, color }));
                    return;
                }
            }
            _ => {}
        }
        if let Some(rect) = rect {
            shapes.push(Outline::Rect { rect, round: kind == "circle", color });
        }
        if kind == "freetext" {
            let callout = node.attr("callout").map(csv).filter(|c| matches!(c.len(), 4 | 6));
            if let Some(leader) = &callout {
                shapes.push(Outline::Line { points: leader.as_chunks::<2>().0.to_vec(), color });
            }
            if let Some(mut rect) = rect
                && let Some(content) = body("contents").filter(|text| !text.trim().is_empty())
            {
                if callout.is_some()
                    && let Some([l, b, r, t]) = numbers(node.attr("fringe"))
                {
                    rect = [rect[0] + l, rect[1] + b, rect[2] - r, rect[3] - t];
                }
                let mut settings = Dict::new();
                if let Some(appearance) = body("defaultappearance").filter(|value| !value.is_empty()) {
                    settings.set(b"DA".to_vec(), PdfString::literal(appearance.into_bytes()));
                }
                let (rgb, size) = baya_pdf_annot::appearance::parse_da(&settings);
                let text = content.replace("\r\n", "\n").replace('\r', "\n");
                shapes.push(Outline::Text { rect, text, size, color: Some(rgb) });
            }
        }
    });
    shapes
}

/// How many comments (replies not counted) an XFDF text holds.
pub fn comment_count(text: &str) -> usize {
    let mut count = 0;
    top_level_comments(text, |_| count += 1);
    count
}

pub fn comment_pages(text: &str) -> Vec<usize> {
    let mut seen = HashSet::new();
    let mut pages = Vec::new();
    top_level_comments(text, |item| {
        if let Some(page) = item.attr("page").and_then(|raw| raw.parse::<usize>().ok())
            && seen.insert(page)
        {
            pages.push(page);
        }
    });
    pages
}

pub fn comments_bounds(text: &str) -> Option<[f64; 4]> {
    let mut bounds: Option<[f64; 4]> = None;
    top_level_comments(text, |node| {
        let Some(raw) = node.attr("rect") else { return };
        let [x0, y0, x1, y1] = *csv(raw).as_slice() else { return };
        let low = [x0.min(x1), y0.min(y1)];
        let high = [x0.max(x1), y0.max(y1)];
        let bounds = bounds.get_or_insert([low[0], low[1], high[0], high[1]]);
        for axis in 0..2 {
            bounds[axis] = bounds[axis].min(low[axis]);
            bounds[axis + 2] = bounds[axis + 2].max(high[axis]);
        }
    });
    bounds
}

fn top_level_comments(text: &str, mut f: impl FnMut(&craft_xml::El)) {
    with_comment_nodes(text, |node| {
        if node.attr("inreplyto").is_none() {
            f(node);
        }
    });
}

fn translate(dict: &mut Dict, delta: [f64; 2]) {
    fn translated(value: &Object, delta: [f64; 2]) -> Option<Object> {
        let coordinates = value.as_array()?;
        let shifted = coordinates
            .iter()
            .zip(delta.into_iter().cycle())
            .map(|(coordinate, offset)| {
                let sum = coordinate.as_f64()? + offset;
                sum.is_finite().then_some(Object::Real(sum))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Object::Array(shifted))
    }
    for key in [b"Rect".as_slice(), b"QuadPoints", b"Vertices", b"L", b"CL"] {
        if let Some(value) = dict.get(key).and_then(|value| translated(value, delta)) {
            dict.set(key.to_vec(), value);
        }
    }
    if let Some(strokes) = dict.get_mut(b"InkList").and_then(|value| if let Object::Array(values) = value { Some(values) } else { None }) {
        for path in strokes {
            if let Some(shifted) = translated(path, delta) {
                *path = shifted;
            }
        }
    }
}

pub fn export_xfdf(doc: &Document, comments: bool, fields: bool, file: &str) -> String {
    exchange_xml(doc, file, comments.then_some(None), fields)
}

fn exchange_xml(doc: &Document, file: &str, comments: Option<Option<&[(usize, usize)]>>, fields: bool) -> String {
    let mut output = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\"");
    if comments.flatten().is_some() {
        attr(&mut output, "xmlns:baya-pdf", BAYA_PDF_NS);
    }
    output.push_str(" xml:space=\"preserve\">\n");
    if let Some(selection) = comments {
        output.push_str("<annots>\n");
        xfdf_annots(doc, &mut output, selection);
        output.push_str("</annots>\n");
    }
    if fields {
        output.push_str("<fields>\n");
        xfdf_fields(doc, &mut output);
        output.push_str("</fields>\n");
    }
    output.push_str("<f");
    attr(&mut output, "href", file);
    output.push_str("/>\n</xfdf>\n");
    output
}

pub(crate) fn apply_values(doc: &mut Document, input: &[(String, Vec<String>)], report: &mut Report) {
    let fields = baya_pdf_forms::fields(doc);
    let mut index = HashMap::new();
    for field in &fields {
        index.entry(field.name.as_str()).or_insert(field);
    }
    let mut updated = Vec::new();
    let mut restore = HashMap::new();
    for (name, cells) in input {
        let Some(field) = index.get(name.as_str()).copied() else { continue };
        let scalar = cells.first().map_or("", String::as_str);
        let value = match field.kind {
            FieldKind::Text => FieldValue::Text(scalar.to_owned()),
            FieldKind::CheckBox => field.check_box_value(Some(scalar)),
            FieldKind::Radio => FieldValue::Radio((!matches!(scalar, "" | "Off")).then(|| scalar.to_owned())),
            FieldKind::List | FieldKind::Combo => {
                let combined = field.kind == FieldKind::List
                    && field.has(baya_pdf_forms::flags::MULTI_SELECT)
                    && cells.len() == 1
                    && !field.options.iter().any(|(option, _)| option == scalar);
                let selections = if combined {
                    scalar.split(", ").filter(|value| !value.is_empty()).map(str::to_owned).collect()
                } else {
                    cells.iter().filter(|value| !value.is_empty()).cloned().collect()
                };
                FieldValue::Choice(selections)
            }
            FieldKind::PushButton | FieldKind::Signature => continue,
        };
        if let std::collections::hash_map::Entry::Vacant(slot) = restore.entry(field.obj)
            && field.read_only()
        {
            let original = doc.get(field.obj).as_dict().and_then(|dict| dict.get(b"Ff")).cloned();
            let flags = field.flags & !baya_pdf_forms::flags::READ_ONLY;
            let _ = doc.update_dict(field.obj, |dict| dict.set(b"Ff".to_vec(), Object::Int(i64::from(flags))));
            slot.insert(original);
        }
        updated.push((name.clone(), value));
    }

    match baya_pdf_forms::set_values(doc, &updated) {
        Ok(outcomes) => {
            for ((name, _), outcome) in updated.into_iter().zip(outcomes) {
                if outcome.is_ok() {
                    report.fields += 1;
                } else {
                    report.rejected.push(name);
                }
            }
        }
        Err(_) => report.rejected.extend(updated.into_iter().map(|(name, _)| name)),
    }
    for (id, original) in restore {
        let _ = doc.update_dict(id, |dict| match original {
            Some(value) => dict.set(b"Ff".to_vec(), value),
            None => {
                dict.remove(b"Ff");
            }
        });
    }
}

const TEXT_PROPERTIES: &[(&[u8], &str)] = &[
    (b"NM", "name"),
    (b"T", "title"),
    (b"Subj", "subject"),
    (b"M", "date"),
    (b"CreationDate", "creationdate"),
    (b"State", "state"),
    (b"StateModel", "statemodel"),
];

fn numbers<const N: usize>(value: Option<&str>) -> Option<[f64; N]> {
    csv(value?).try_into().ok()
}

fn normalized(rect: [f64; 4]) -> [f64; 4] {
    let [left, bottom, right, top] = rect;
    [left.min(right), bottom.min(top), left.max(right), bottom.max(top)]
}

fn annot_from_xml(node: &craft_xml::El, inherited: &[(String, String)], subtype: &str, page: ObjRef) -> Option<Dict> {
    let rect = numbers::<4>(node.attr("rect"))?;
    let mut dict: Dict = [
        (b"Type".to_vec(), Object::name("Annot")),
        (b"Subtype".to_vec(), Object::name(subtype)),
        (b"P".to_vec(), Object::Ref(page)),
        (b"Rect".to_vec(), arr(&rect)),
        (b"F".to_vec(), Object::Int(parse_flags(node.attr("flags")))),
    ]
    .into_iter()
    .collect();
    for &(key, attribute) in TEXT_PROPERTIES {
        if let Some(text) = node.attr(attribute) {
            dict.set(key.to_vec(), PdfString::text(text));
        }
    }
    for (key, attribute) in [(b"C".as_slice(), "color"), (b"IC", "interior-color")] {
        if let Some(color) = node.attr(attribute).and_then(parse_hex) {
            dict.set(key.to_vec(), arr(&color));
        }
    }
    if let Some(value) = node.attr("opacity").and_then(|value| value.parse::<f64>().ok()).filter(|value| value.is_finite()) {
        dict.set(b"CA".to_vec(), Object::Real(value.clamp(0.0, 1.0)));
    }
    if let Some(reply) = node.attr("replyType") {
        dict.set(b"RT".to_vec(), Object::name(if reply.eq_ignore_ascii_case("group") { "Group" } else { "R" }));
    }
    if let Some(icon) = node.attr("icon") {
        dict.set(b"Name".to_vec(), Object::name(icon));
    }
    read_format(node, &mut dict);

    if let Some(coords) = node.attr("coords") {
        dict.set(b"QuadPoints".to_vec(), arr(&csv(coords)));
    }
    if let (Some([ax, ay]), Some([bx, by])) = (numbers(node.attr("start")), numbers(node.attr("end"))) {
        dict.set(b"L".to_vec(), arr(&[ax, ay, bx, by]));
    }
    let intent = ["intent", "IT"].iter().find_map(|key| node.attr(key).filter(|value| !value.is_empty()));
    let callout = node.attr("callout").map(csv).filter(|points| matches!(points.len(), 4 | 6));
    let (head, tail) = (node.attr("head"), node.attr("tail"));
    if let Some(callout) = callout {
        dict.set(b"CL".to_vec(), arr(&callout));
        dict.set(b"IT".to_vec(), Object::name(intent.unwrap_or("FreeTextCallout")));
        if let Some(head) = head {
            dict.set(b"LE".to_vec(), Object::name(head));
        }
    } else {
        if let Some(intent) = intent {
            dict.set(b"IT".to_vec(), Object::name(intent));
        }
        if head.is_some() || tail.is_some() {
            dict.set(b"LE".to_vec(), Object::Array([head, tail].map(|end| Object::name(end.unwrap_or("None"))).into()));
        }
    }

    for child in node.elements() {
        let (key, value): (&[u8], Object) = match child.local() {
            "contents" => (b"Contents", PdfString::text(&pdf_lines(&el_text(child))).into()),
            "defaultappearance" => (b"DA", PdfString::literal(el_text(child).into_bytes()).into()),
            "defaultstyle" => (b"DS", PdfString::text(&el_text(child)).into()),
            "inklist" => {
                let strokes = child
                    .children(craft_xml::Local("gesture"))
                    .map(|stroke| {
                        let text = el_text(stroke);
                        let coordinates: Vec<_> = text.split(';').flat_map(csv).collect();
                        arr(&coordinates)
                    })
                    .collect();
                (b"InkList", Object::Array(strokes))
            }
            "vertices" => {
                let points = csv(&el_text(child));
                let end = points.len() / 2 * 2;
                if end == 0 {
                    continue;
                }
                (b"Vertices", arr(&points[..end]))
            }
            _ => continue,
        };
        dict.set(key.to_vec(), value);
    }
    if let Some(rich) = node.child(craft_xml::Local("contents-richtext")) {
        merge_rich_text(&mut dict, node, rich, inherited);
    }
    read_own_keys(node, inherited, &mut dict);
    Some(dict)
}

fn pdf_lines(text: &str) -> String {
    text.replace("\r\n", "\r").replace('\n', "\r")
}

fn merge_rich_text(dict: &mut Dict, node: &craft_xml::El, rich: &craft_xml::El, inherited: &[(String, String)]) {
    let plain = dict.contains(b"Contents");
    let mut children = rich.elements();
    let Some(first) = children.next() else {
        let text = el_text(rich);
        if plain {
            dict.set(b"RC".to_vec(), PdfString::text(&text));
        } else {
            dict.set(b"Contents".to_vec(), PdfString::text(&pdf_lines(&text)));
        }
        return;
    };
    let mut output = String::from("<?xml version=\"1.0\"?>");
    if let Some(second) = children.next() {
        for child in [first, second].into_iter().chain(children) {
            output.push_str(&child.to_xml());
        }
    } else {
        let mut scope = inherited.to_vec();
        scope.extend(node.ns_decls().chain(rich.ns_decls()).map(|(prefix, uri)| (prefix.to_owned(), uri.to_owned())));
        output.push_str(&standalone(first, &scope));
    }
    dict.set(b"RC".to_vec(), PdfString::text(&output));
    if !plain {
        dict.set(b"Contents".to_vec(), PdfString::text(&rich_plain(rich)));
    }
}

pub(crate) const LOCKED: i64 = 128;
const REDACT_UNSEEN: i64 = 1 | 2 | 32;

fn import_protected(doc: &Document, annot: &Dict) -> bool {
    let flag = annot.get(b"F").and_then(|value| doc.resolve(value).as_int()).unwrap_or(0);
    let kind = annot.get(b"Subtype").map(|value| doc.resolve(value));
    flag & LOCKED != 0
        || kind.as_ref().and_then(|value| value.as_name()).is_some_and(|name| matches!(name, b"Redact" | b"Widget"))
        || is_field(doc, annot)
}

pub(crate) fn is_field(doc: &Document, annot: &Dict) -> bool {
    if annot.contains(b"FT") {
        return true;
    }
    let mut path = HashSet::new();
    let mut parent = annot.reference(b"Parent");
    for _ in 0..64 {
        let Some(id) = parent.filter(|id| path.insert(*id)) else { break };
        let entry = doc.get(id);
        let Some(dict) = entry.as_dict() else { break };
        if dict.contains(b"FT") {
            return true;
        }
        parent = dict.reference(b"Parent");
    }
    false
}

fn redaction_geometry(doc: &Document, annot: &mut Dict) {
    let flag = annot.int(b"F").unwrap_or(0);
    if flag & REDACT_UNSEEN != 0 {
        annot.set(b"F".to_vec(), Object::Int(flag & !REDACT_UNSEEN));
    }
    for key in [b"CA", b"ca", b"AP", b"BE"] {
        annot.remove(key);
    }

    let rect = rect_strict(doc, annot.get(b"Rect")).map(normalized);
    let bounds = annot.get(b"QuadPoints").and_then(Object::as_array).and_then(|coords| {
        let (chunks, rest) = coords.as_chunks::<8>();
        if chunks.is_empty() || !rest.is_empty() {
            return None;
        }
        let mut limits = rect.unwrap_or([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY]);
        for item in chunks {
            let mut quad = [0.0; 8];
            for (position, value) in quad.iter_mut().zip(item) {
                *position = value.as_f64().filter(|number| number.is_finite())?;
            }
            if !quad_has_area(&quad) {
                return None;
            }
            for &[x, y] in quad.as_chunks::<2>().0 {
                limits[0] = limits[0].min(x);
                limits[1] = limits[1].min(y);
                limits[2] = limits[2].max(x);
                limits[3] = limits[3].max(y);
            }
        }
        Some(limits)
    });
    if let Some(bounds) = bounds {
        annot.set(b"Rect".to_vec(), arr(&bounds));
    } else if let Some([l, b, r, t]) = rect {
        annot.set(b"Rect".to_vec(), arr(&[l, b, r, t]));
        annot.set(b"QuadPoints".to_vec(), arr(&[l, t, r, t, l, b, r, b]));
    } else {
        annot.remove(b"QuadPoints");
    }
}

pub(crate) fn place(doc: &mut Document, page: ObjRef, mut annot: Dict) -> Result<ObjRef, DataError> {
    let redact = annot.name(b"Subtype") == Some(b"Redact");
    if redact {
        redaction_geometry(doc, &mut annot);
    }
    let redraw = redact || !super::appearance::has_appearance(doc, &annot);
    let must_draw = redact && annot.contains(b"QuadPoints");
    let name = annot.get(b"NM").and_then(Object::as_string).map(PdfString::to_text);
    let current = doc.get(page);
    let annots = current.as_dict().and_then(|dict| dict.get(b"Annots")).map(|value| doc.resolve(value));
    let prior = annots.as_ref().and_then(|array| array.as_array()).map_or(&[][..], Vec::as_slice);
    let mut kept = Vec::with_capacity(prior.len() + 1);
    let mut replaced = HashSet::new();
    let mut identity = None;
    let mut popups = Vec::new();
    for entry in prior {
        let Some(old) = entry.as_ref().map(|id| (id, doc.get(id))) else {
            kept.push(entry.clone());
            continue;
        };
        let (reference, content) = old;
        let Some(dict) = content.as_dict() else {
            kept.push(entry.clone());
            continue;
        };
        if dict.name(b"Subtype") == Some(b"Popup")
            && let Some(parent) = dict.reference(b"Parent")
        {
            popups.push((kept.len(), parent));
        }
        if let Some(name) = name.as_deref()
            && dict.get(b"NM").and_then(|value| doc.resolve(value).as_string().map(PdfString::to_text)).as_deref() == Some(name)
        {
            if import_protected(doc, dict) {
                annot.remove(b"NM");
            } else {
                identity.get_or_insert(reference);
                replaced.insert(reference);
                if popups.last().is_some_and(|(index, _)| *index == kept.len()) {
                    popups.pop();
                }
                continue;
            }
        }
        kept.push(entry.clone());
    }

    for (index, parent) in popups.into_iter().rev() {
        if replaced.contains(&parent) {
            kept[index] = Object::Null;
        }
    }
    if !replaced.is_empty() {
        kept.retain(|entry| !matches!(entry, Object::Null));
    }
    let id = if let Some(id) = identity {
        doc.set(id, Object::Dict(annot));
        id
    } else {
        doc.add(annot)
    };
    if redraw
        && let Err(error) = baya_pdf_annot::set_appearance(doc, id)
        && must_draw
    {
        return Err(DataError::Malformed(format!("a redaction mark could not be drawn, so what it removes would not show ({error})")));
    }
    kept.push(Object::Ref(id));
    doc.update_dict(page, |dict| dict.set(b"Annots".to_vec(), Object::Array(kept)))?;
    Ok(id)
}

pub(crate) fn add_popup(doc: &mut Document, page: ObjRef, parent: ObjRef, rect: &[f64], open: bool) -> Result<(), DataError> {
    let popup: Dict = [
        (b"Type".to_vec(), Object::name("Annot")),
        (b"Subtype".to_vec(), Object::name("Popup")),
        (b"Rect".to_vec(), arr(rect)),
        (b"Parent".to_vec(), Object::Ref(parent)),
        (b"Open".to_vec(), Object::Bool(open)),
    ]
    .into_iter()
    .collect();
    let id = doc.add(popup);
    doc.update_dict(parent, |dict| dict.set(b"Popup".to_vec(), Object::Ref(id)))?;
    doc.update_dict(page, |dict| {
        if let Some(Object::Array(annotations)) = dict.get_mut(b"Annots") {
            annotations.push(Object::Ref(id));
        }
    })?;
    Ok(())
}

/// Import comments transactionally without touching form values.
pub fn import_comments(
    doc: &mut Document,
    text: &str,
    page: Option<usize>,
    fresh: Option<&str>,
    offset: Option<[f64; 2]>,
) -> Result<Report, DataError> {
    let mut transaction = doc.clone();
    let offset = offset.filter(|values| values.iter().all(|number| number.is_finite()));
    let result = import_xfdf_with(&mut transaction, text, page, fresh, offset, super::appearance::MAX_IMPORT_APPEARANCE_BYTES, true)?;
    *doc = transaction;
    Ok(result)
}

pub(crate) fn import_xfdf(doc: &mut Document, text: &str) -> Result<Report, DataError> {
    import_xfdf_with(doc, text, None, None, None, super::appearance::MAX_IMPORT_APPEARANCE_BYTES, false)
}

pub(crate) fn import_xfdf_with(
    doc: &mut Document,
    text: &str,
    target: Option<usize>,
    fresh: Option<&str>,
    offset: Option<[f64; 2]>,
    mut available: usize,
    comments_only: bool,
) -> Result<Report, DataError> {
    check_form_xml_depth(text)?;
    let root = parse_form_xml(text).map_err(|error| DataError::Malformed(error.to_string()))?;
    if root.local() != "xfdf" {
        return Err(DataError::UnknownFormat);
    }
    let pages = baya_pdf_model::pages(doc);
    if let Some(index) = target
        && index >= pages.len()
    {
        return Err(DataError::Malformed(format!("page {} is not in the document", index.saturating_add(1))));
    }
    let mut report = Report::default();
    if let Some(part) = root.child(craft_xml::Local("annots")) {
        let scope: Vec<_> = root.ns_decls().chain(part.ns_decls()).map(|(prefix, uri)| (prefix.to_owned(), uri.to_owned())).collect();
        let mut placed = HashMap::new();
        let mut unresolved = HashMap::new();

        for (index, node) in part.elements().enumerate() {
            let Some((kind, _)) = SUBTYPES.iter().find(|(_, tag)| tag.eq_ignore_ascii_case(node.local())) else { continue };
            let page_no = target.or_else(|| node.attr("page").and_then(|number| number.parse::<usize>().ok()));
            let Some(page) = page_no.and_then(|number| pages.get(number)).map(|page| page.obj) else { continue };
            let Some(mut annotation) = annot_from_xml(node, &scope, kind, page) else { continue };
            let source_name = node.attr("name");
            if let Some(prefix) = fresh {
                annotation.set(b"NM".to_vec(), PdfString::text(&format!("{prefix}-{}", index + 1)));
            }
            if let Some(delta) = offset {
                translate(&mut annotation, delta);
            }
            if *kind != "Redact"
                && let Some(appearance) = node.child(craft_xml::Local("appearance"))
            {
                match super::appearance::decode(&el_text(appearance), &mut available) {
                    Ok(tree) => annotation.set(b"AP".to_vec(), super::appearance::materialize(doc, tree)),
                    Err(error) => report.skipped.push(format!("{}: {error}", source_name.unwrap_or(node.local()))),
                }
            }
            let id = place(doc, page, annotation)?;
            if let Some(name) = source_name {
                if fresh.is_some() {
                    placed.entry(name).or_insert(id);
                } else {
                    placed.insert(name, id);
                }
            }
            if let Some(parent) = node.attr("inreplyto") {
                unresolved.insert(id, parent);
            } else {
                unresolved.remove(&id);
            }
            if let Some(popup) = node.child(craft_xml::Local("popup"))
                && let Some(mut rect) = numbers::<4>(popup.attr("rect"))
            {
                if let Some(delta) = offset {
                    for (position, change) in rect.iter_mut().zip(delta.into_iter().cycle()) {
                        *position += change;
                    }
                }
                if rect.iter().all(|position| position.is_finite()) {
                    add_popup(doc, page, id, &rect, popup.attr("open") == Some("yes"))?;
                }
            }
            report.comments += 1;
        }

        if fresh.is_none() {
            let missing: HashSet<_> = unresolved.values().copied().filter(|name| !placed.contains_key(name)).collect();
            if !missing.is_empty() {
                each_annot(doc, &baya_pdf_model::pages(doc), |_, entry, dict| {
                    if let Some(id) = entry.as_ref()
                        && let Some(name) = text_of(doc, dict, b"NM")
                        && let Some(name) = missing.get(name.as_str())
                    {
                        placed.entry(name).or_insert(id);
                    }
                });
            }
        }
        for (child, parent_name) in unresolved {
            if let Some(&parent) = placed.get(parent_name) {
                doc.update_dict(child, |dict| dict.set(b"IRT".to_vec(), Object::Ref(parent)))?;
            }
        }
    }
    if !comments_only && let Some(fields) = root.child(craft_xml::Local("fields")) {
        let mut input = Vec::new();
        walk_xfdf(fields, "", &mut input, 0, &mut 0)?;
        apply_values(doc, &input, &mut report);
    }
    Ok(report)
}

pub(crate) fn find_by_name(doc: &Document, name: &str) -> Option<ObjRef> {
    let mut first = None;
    each_annot(doc, &baya_pdf_model::pages(doc), |_, item, dict| {
        if first.is_none() && item.as_ref().is_some() && text_of(doc, dict, b"NM").as_deref() == Some(name) {
            first = item.as_ref();
        }
    });
    first
}

#[test]
fn copy_follows_a_cyclic_reply_chain_once_and_ignores_unrelated_notes() {
    let mut doc = Document::new_empty();
    let pages = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
    let mut page = Dict::new();
    page.set(b"Type".to_vec(), Object::name("Page"));
    page.set(b"Parent".to_vec(), Object::Ref(pages));
    let notes = [(); 4].map(|_| doc.add(Dict::new()));
    for (child, parent) in [(0, 2), (1, 0), (2, 1)] {
        doc.update_dict(notes[child], |d| d.set(b"IRT".to_vec(), Object::Ref(notes[parent]))).unwrap();
    }
    page.set(b"Annots".to_vec(), Object::Array(notes.into_iter().map(Object::Ref).collect()));
    let page = doc.add(page);
    doc.update_dict(pages, |d| {
        d.set(b"Count".to_vec(), Object::Int(1));
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
    })
    .unwrap();
    let selected = annots_with_replies(&doc, &[(0, 0), (0, 0), (0, 99)]);
    assert_eq!(selected, HashSet::from([(0, 0), (0, 1), (0, 2)]));
}

#[test]
fn a_long_thread_exports_in_page_order_without_the_unrelated_note() {
    let mut doc = Document::new_empty();
    let pages = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
    let mut page = Dict::new();
    page.set(b"Type".to_vec(), Object::name("Page"));
    page.set(b"Parent".to_vec(), Object::Ref(pages));
    let mut annotations = Vec::new();
    let mut parent = None;
    for index in 0..10_000 {
        let mut note = Dict::new();
        note.set(b"Subtype".to_vec(), Object::name("Text"));
        note.set(b"Rect".to_vec(), arr(&[0.0, 0.0, 20.0, 20.0]));
        note.set(b"NM".to_vec(), PdfString::text(&format!("note-{index}")));
        if let Some(parent) = parent.filter(|_| index != 0 && index != 9_999) {
            note.set(b"IRT".to_vec(), Object::Ref(parent));
        }
        let id = doc.add(note);
        parent = Some(id);
        annotations.push(Object::Ref(id));
    }
    page.set(b"Annots".to_vec(), Object::Array(annotations));
    let page = doc.add(page);
    doc.update_dict(pages, |dict| {
        dict.set(b"Count".to_vec(), Object::Int(1));
        dict.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
    })
    .unwrap();
    let copied = export_xfdf_comments(&doc, &[(0, 0)], "thread.pdf");
    assert_eq!(copied.matches("<text ").count(), 9_999);
    assert_eq!(copied.matches(" inreplyto=").count(), 9_998);
    assert!(!copied.contains("note-9999"));
    assert!(copied.find("name=\"note-1000\"") < copied.find("name=\"note-9998\""));
}
