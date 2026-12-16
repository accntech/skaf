use super::items::{Action, BorderShape, Item, Widget, WidgetBorder};
use super::{DataNode, DataPath, HashMap, HashSet, Layout, MAX_DEPTH, Node, Rect, Script, Template, Ui, data_path, date_letters, iso_to_pattern};
use crate::data::{data_date_letters, data_to_iso, fields_with_ids};

/// The value of each field with an `id`, for the rich text that embeds it (floating fields,
/// XFA 3.3 pp. 221–222, p. 1222), with its data path and its template default: the data's value
/// as the field shows it (a multi-select list's picks on separate lines), else the default.
pub(super) fn collect_values(tpl: &Template, data: Option<&DataNode>) -> HashMap<String, EmbedSource> {
    fields_with_ids(tpl)
        .into_iter()
        .map(|(id, path, field)| {
            let path = data_path(tpl, &path);
            let date = match field.ui {
                Ui::DateTimeEdit => {
                    field.display_picture.as_ref().or(field.picture.as_ref()).and_then(|p| date_letters(p)).map(|p| (p, data_date_letters(field)))
                }
                _ => None,
            };
            let mut source = EmbedSource { path, date, value: String::new(), default: field.value.plain().unwrap_or_default() };
            source.value = source.shown(data_value(data, &source.path));
            (id.to_owned(), source)
        })
        .collect()
}

/// What an embedded field shows: see [`collect_values`].
pub(super) struct EmbedSource {
    pub(super) path: DataPath,
    pub(super) default: String,
    /// The value of its first instance, as shown.
    pub(super) value: String,
    /// A date field's display pattern and data pattern.
    date: Option<(String, Option<String>)>,
}

impl EmbedSource {
    /// What the field shows for the data's value `data` (the default without one).
    pub(super) fn shown(&self, data: Option<String>) -> String {
        let Some(value) = data else {
            return self.default.clone();
        };
        if let Some((display, stored)) = &self.date {
            return iso_to_pattern(&data_to_iso(&value, stored.as_deref()), display);
        }
        value
    }
}

/// The names the template's fields, exclusion groups and the groups' member fields take as
/// written ([`clean_name`]): a name the layout makes up for a repeated field (`Cell4` →
/// `Cell4_2`) must not be one of these, or two fields would share it. (A group's radio buttons
/// are the group's PDF field; a member that isn't one is a PDF field with its own name.)
pub(super) fn collect_names(nodes: &[Node], out: &mut HashSet<String>, depth: usize) {
    let mut pending = vec![(nodes, depth)];
    while let Some((level, at)) = pending.pop() {
        if at > MAX_DEPTH {
            continue;
        }
        for node in level {
            match node {
                Node::Field(f) => out.extend(f.common.name.as_deref().map(clean_name)),
                Node::ExclGroup(group) => {
                    out.extend(group.common.name.as_deref().map(clean_name));
                    out.extend(group.fields.iter().filter_map(|f| f.common.name.as_deref()).map(clean_name));
                }
                Node::Subform(sf) => {
                    pending.push((&sf.children, at + 1));
                    if let Some(set) = &sf.page_set {
                        pending.extend(set.areas.iter().map(|a| (a.items.as_slice(), at + 1)));
                    }
                }
                Node::Area(area) => pending.push((&area.children, at + 1)),
                Node::Draw(_) => {}
            }
        }
    }
}

/// `path` with the instance numbers `scope` gives the same names, segment by segment from the
/// root, up to where the two part: the instance of a repeating subform the text is laid out in.
pub(super) fn instance_path(path: &DataPath, scope: &DataPath) -> DataPath {
    let common = scope.iter().zip(path).take_while(|((scope, _), (segment, _))| scope == segment).count();
    scope[..common].iter().chain(&path[common..]).cloned().collect()
}

/// The value a field shows from `data` at `path`: unless it is blank, the data's wins.
pub(super) fn data_value(data: Option<&DataNode>, path: &DataPath) -> Option<String> {
    let value = data?.value_at(path)?;
    let text = value.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

pub(super) fn clamp_opt(v: f64, min: Option<f64>, max: Option<f64>) -> f64 {
    let mut v = v;
    if let Some(m) = min {
        v = v.max(m);
    }
    if let Some(m) = max
        && m > 0.0
    {
        v = v.min(m);
    }
    v.max(0.0)
}

/// Does `node` flow through [`Layouter::flow_subform`] (either because it may be split across
/// pages or because it carries a page break or page-area target of its own)?
pub(super) fn flows_as_subform(node: &Node) -> bool {
    let Node::Subform(sf) = node else { return false };
    let implicit_flow = sf.common.h.is_none() && matches!(sf.layout, Layout::Tb | Layout::Table);
    implicit_flow
        || sf.break_before_page
        || sf.break_after_page
        || [&sf.break_before_target, &sf.break_after_target, &sf.overflow_target].into_iter().any(Option::is_some)
}

/// Top and bottom of an item a page break must not cut (text, a picture, a field); `None`
/// for fills and lines, which are cut at the break.
pub(super) fn solid_extent(item: &Item) -> Option<(f64, f64)> {
    let mut inner = item;
    while let Item::Only { item, .. } = inner {
        inner = item;
    }
    let box_ = match inner {
        Item::Text(span) => return Some((span.baseline - span.face.size * 0.8, span.baseline + span.face.size * 0.2)),
        Item::Turned(turn) => return Some(turn.extent),
        Item::Image { rect, .. } => rect,
        Item::Widget(widget) => &widget.rect,
        _ => return None,
    };
    Some((box_.y, box_.bottom()))
}

/// `item` as the part above `cut` and the part below: solid items go whole to the side their
/// top is on, fills and lines crossing the cut are cut in two.
pub(super) fn divide(item: Item, cut: f64) -> (Option<Item>, Option<Item>) {
    fn side(item: Item, above: bool) -> (Option<Item>, Option<Item>) {
        if above { (Some(item), None) } else { (None, Some(item)) }
    }
    if let Item::Only { views, item } = item {
        let (first, last) = divide(*item, cut);
        let wrap = |i| Item::Only { views, item: Box::new(i) };
        return (first.map(wrap), last.map(wrap));
    }
    let rect = match &item {
        Item::Fill { rect, .. } => *rect,
        Item::Rounded(box_) => box_.rect,
        Item::Line { from, to, width, color, dashed } => {
            let (lo, hi) = if from.1 <= to.1 { (*from, *to) } else { (*to, *from) };
            if lo.1 >= cut || hi.1 <= cut {
                return side(item, lo.1 < cut);
            }
            let blend = (cut - lo.1) / (hi.1 - lo.1);
            let mid = (lo.0 + blend * (hi.0 - lo.0), cut);
            let line = |from, to| Some(Item::Line { from, to, width: *width, color: *color, dashed: *dashed });
            return (line(lo, mid), line(mid, hi));
        }
        _ => {
            let above = solid_extent(&item).is_none_or(|(y, _)| y < cut - 0.01);
            return side(item, above);
        }
    };
    if rect.bottom() <= cut + 0.01 {
        return side(item, true);
    }
    if rect.y >= cut - 0.01 {
        return side(item, false);
    }
    let upper = Rect { h: cut - rect.y, ..rect };
    let lower = Rect { y: cut, h: rect.bottom() - cut, ..rect };
    match item {
        Item::Fill { color, .. } => (Some(Item::Fill { rect: upper, color }), Some(Item::Fill { rect: lower, color })),
        Item::Rounded(mut box_) => {
            let mut top = box_.clone();
            top.rect = upper;
            top.open_bottom = true;
            box_.rect = lower;
            box_.open_top = true;
            for (i, (a, b)) in top.radii.iter_mut().zip(&mut box_.radii).enumerate() {
                if i < 2 {
                    *a = a.min(upper.h.max(0.0));
                    *b = 0.0;
                } else {
                    *a = 0.0;
                    *b = b.min(lower.h.max(0.0));
                }
            }
            (Some(Item::Rounded(top)), Some(Item::Rounded(box_)))
        }
        other => side(other, true),
    }
}

/// How much of a widget a page break must leave above it for the field to split there: a line of
/// its text.
pub(super) fn split_line(w: &Widget) -> f64 {
    (w.face.size * 1.2).max(1.0)
}

/// The rest of an empty field's widget below a page break: its box and the look of its border.
pub(super) type WidgetRest = (Rect, WidgetBorder);

/// An empty field's widget cut at `cut`: the widget down to the cut, and the rest of its box below
/// it to go on in the following content areas ([`widget_box`] draws each piece of it). A widget the
/// cut doesn't cross stays whole on its side, as does one with no room above the cut for a line of
/// its text: the second item is the widget when it all goes below.
pub(super) fn split_widget(item: Item, cut: f64) -> (Option<Item>, Option<Item>, Option<WidgetRest>) {
    let Item::Widget(mut widget) = item else { return (Some(item), None, None) };
    let bounds = widget.rect;
    if bounds.bottom() > cut + 0.01 {
        if bounds.y + split_line(&widget) > cut {
            return (None, Some(Item::Widget(widget)), None);
        }
        let tail = (Rect::new(bounds.x, cut, bounds.w, bounds.bottom() - cut), widget.border.clone());
        widget.rect.h = cut - bounds.y;
        return (Some(Item::Widget(widget)), None, Some(tail));
    }
    (Some(Item::Widget(widget)), None, None)
}

/// One piece of a split widget's box at `rect`: its fill, and its border closed on every side (a
/// border's default `break="close"`, XFA 3.3 pp. 629–630).
pub(super) fn widget_box(rect: Rect, border: &WidgetBorder) -> Vec<Item> {
    let mut parts = Vec::with_capacity(5);
    parts.extend(border.fill.map(|color| Item::Fill { rect, color }));
    let Some(color) = border.color else { return parts };
    let w = border.width.max(0.);
    let inset = w / 2.;
    let [left, right, top, bottom] = [rect.x + inset, rect.right() - inset, rect.y + inset, rect.bottom() - inset];
    let line = |from, to| Item::Line { from, to, width: w, color, dashed: false };
    match border.shape {
        BorderShape::None => {}
        BorderShape::Underline => parts.push(line((left, bottom), (right, bottom))),
        BorderShape::Full => {
            let points = [(left, top), (right, top), (right, bottom), (left, bottom)];
            parts.extend((0..4).map(|i| line(points[i], points[(i + 1) % 4])));
        }
    }
    parts
}

/// `item` moved by (`dx`, `dy`).
pub(super) fn moved(mut item: Item, dx: f64, dy: f64) -> Item {
    fn translate(part: &mut Item, dx: f64, dy: f64) {
        let shift = |rect: &mut Rect| {
            rect.x += dx;
            rect.y += dy;
        };

        match part {
            Item::Fill { rect, .. } | Item::Image { rect, .. } => shift(rect),
            Item::Widget(w) => shift(&mut w.rect),
            Item::Rounded(r) => shift(&mut r.rect),
            Item::Only { item, .. } => translate(item, dx, dy),
            Item::Turned(t) => {
                t.about.0 += dx;
                t.about.1 += dy;
                t.extent.0 += dy;
                t.extent.1 += dy;
                for nested in &mut t.items {
                    translate(nested, dx, dy);
                }
            }
            Item::Text(s) => {
                s.x += dx;
                s.baseline += dy;
            }
            Item::Line { from, to, .. } => {
                for p in [from, to] {
                    p.0 += dx;
                    p.1 += dy;
                }
            }
        }
    }
    translate(&mut item, dx, dy);
    item
}

/// The Acrobat date pattern for an XFA picture clause such as `date{YYYY-MM-DD}`.
pub(crate) fn date_pattern(picture: Option<&str>) -> String {
    picture.and_then(date_letters).unwrap_or_else(|| "yyyy-mm-dd".into())
}

/// What scripts read as a field's `formattedValue` when its display picture is `picture`: the
/// ISO date `raw` shown in a date picture (`date{YYYYMMDD}` turns `2026-10-20` into
/// `20261020`; of several alternatives, the first). `None` for other kinds of picture, for a
/// clause this can't read or show (month and weekday names) and for a value that isn't an ISO
/// date: the raw value stands then.
pub fn formatted_value(picture: &str, raw: &str) -> Option<String> {
    let clause = picture.split('|').next()?.trim();
    if !clause.strip_prefix("date")?.starts_with(['{', '(']) {
        return None;
    }
    let [y @ .., b'-', m1, m2, b'-', d1, d2] = raw.as_bytes() else { return None };
    if y.len() != 4 || !y.iter().chain([m1, m2, d1, d2]).all(u8::is_ascii_digit) {
        return None;
    }
    let pattern = date_pattern(Some(clause));
    for token in crate::data::date_tokens(&pattern) {
        if token.bytes().all(|b| b.is_ascii_alphabetic()) && !matches!(token.as_str(), "yyyy" | "yy" | "mm" | "m" | "dd" | "d") {
            return None;
        }
    }
    let output = iso_to_pattern(raw, &pattern);
    (output != raw).then_some(output)
}

/// The native PDF action a button's click script amounts to (a reset, print, save or link),
/// else the script itself to run; `None` without a click script.
pub(super) fn button_action(scripts: &[Script]) -> Option<Action> {
    let source = &scripts.iter().find(|s| s.activity == "click")?.text;
    let statement = source.trim();
    if statement.is_empty() {
        return None;
    }
    if statement.trim_end_matches(';').contains([';', '\n']) {
        return Some(Action::Script(source.clone()));
    }
    for (pattern, action) in [
        ("resetData", Action::Reset),
        ("host.print", Action::Print),
        ("execMenuItem(\"Print\")", Action::Print),
        ("SaveAs", Action::SaveAs),
        ("execMenuItem(\"Save\")", Action::SaveAs),
    ] {
        if statement.contains(pattern) {
            return Some(action);
        }
    }
    if let Some((_, args)) = statement.split_once("launchURL(") {
        let start = args.find(['\'', '"'])?;
        let quote = args.as_bytes()[start] as char;
        return Some(Action::Url(args[start + 1..].split_once(quote)?.0.into()));
    }
    Some(Action::Script(source.clone()))
}

/// A PDF field name: no periods (they separate hierarchy levels), no control characters.
pub(super) fn clean_name(name: &str) -> String {
    let mut cleaned = String::with_capacity(name.len());
    for c in name.chars().filter(|ch| !ch.is_control()) {
        if c.is_whitespace() && cleaned.is_empty() {
            continue;
        }
        cleaned.push(if c == '.' { '_' } else { c });
    }
    cleaned.truncate(cleaned.trim_end().len());
    if cleaned.is_empty() {
        cleaned.push_str("field");
    }
    cleaned
}
