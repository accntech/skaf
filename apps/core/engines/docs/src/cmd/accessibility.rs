//! Evaluate visible document content and return actionable accessibility findings.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

use document::{
    Block, Document, PARA_WALK_DEPTH, Paragraph, PartKind, Path, Pos, StoryRef,
    fill::Fill,
    para::{COLUMN_BREAK, InlineObject, OBJ, PAGE_BREAK, ShapeKind},
    props::{Rgb, TextColor, VMerge},
    table::{Cell, Table},
};
use serde_json::{Value, json};

const MAX_ISSUES: usize = 500;
const EMPTY_PARAGRAPHS: usize = 3;
const HEADING_LENGTH: usize = 80;

#[derive(Clone, Copy)]
enum Severity {
    Error,
    Warning,
    Tip,
}

impl Severity {
    fn name(self) -> &'static str {
        ["error", "warning", "tip"][self as usize]
    }
}

#[derive(Default)]
struct Report {
    entries: [Vec<Value>; 3],
    length: usize,
}

impl Report {
    fn write(&mut self, severity: Severity, rule: &str, finding: impl FnOnce() -> Value) {
        let rank = severity as usize;
        if self.length == MAX_ISSUES {
            let Some(bucket) = self.entries.iter_mut().skip(rank + 1).rev().find(|bucket| !bucket.is_empty()) else {
                return;
            };
            bucket.pop();
        } else {
            self.length += 1;
        }
        let mut entry = finding();
        entry["kind"] = severity.name().into();
        entry["rule"] = rule.into();
        self.entries[rank].push(entry);
    }

    fn finish(self) -> Vec<Value> {
        self.entries.into_iter().flatten().collect()
    }
}

impl Report {
    fn annotation(&mut self, severity: Severity, rule: &str, location: Location<'_>, issue: impl std::fmt::Display, fix: &str) {
        self.write(severity, rule, || {
            json!({
                "where": location.route, "pos": location.at(0), "issue": issue.to_string(), "fix": fix
            })
        });
    }
}

#[derive(Clone, Copy)]
struct Location<'a> {
    story: StoryRef,
    route: &'a [u32],
}

impl Location<'_> {
    fn at(self, byte: usize) -> Pos {
        Pos::new(self.story, Path(self.route.to_vec()), byte)
    }
}

fn has_text(para: &Paragraph) -> bool {
    para.text.chars().any(|ch| !ch.is_whitespace() && ch != OBJ) || para.objects.iter().any(|object| !object.plain_text().trim().is_empty())
}

pub fn check(doc: &Document) -> Vec<Value> {
    let mut report = Report::default();
    let (_, font) = doc.styles.para_style_props("Normal");
    let defaults = [font.lang, font.lang_ea, font.lang_bidi];
    if defaults.iter().all(|lang| lang.as_deref().is_none_or(|tag| tag.trim().is_empty())) {
        report.write(Severity::Warning, "documentLanguage", || {
            json!({
                "issue": "Proofing has no default language for this document.",
                "fix": "Open Review › Language to set the proofing language.",
            })
        });
    }
    let mut boxes = HashMap::new();
    let stories = doc.shown_stories_with_text_boxes(|entry| find_boxes(entry, &mut boxes));
    let paper = doc.settings.page_color.unwrap_or(Rgb::WHITE);
    for story in stories {
        let background = match story {
            StoryRef(Some(id)) if doc.parts.get(&id).is_some_and(|part| part.kind == PartKind::TextBox && part.body.next.is_none()) => {
                boxes.get(&id).copied().flatten().unwrap_or(paper)
            }
            _ => paper,
        };
        let Some(blocks) = doc.story(story) else { continue };
        inspect_story(doc, &mut report, story, background, blocks);
    }
    if doc.core.title.trim().is_empty() {
        report.write(Severity::Tip, "docTitle", || json!({"issue": "Document has no title", "fix": "file.properties {title}"}));
    }
    visual_sequence(doc, &mut report);
    report.finish()
}

fn find_boxes(root: &InlineObject, fills: &mut HashMap<u32, Option<Rgb>>) -> Vec<u32> {
    let mut pending = Vec::<std::slice::Iter<'_, document::para::GroupChild>>::new();
    let mut active = Some(root);
    let mut stories = Vec::new();
    loop {
        let item = if let Some(next) = active.take() {
            next
        } else {
            let Some(level) = pending.last_mut() else { break };
            if let Some(child) = level.next() {
                &child.obj
            } else {
                pending.pop();
                continue;
            }
        };
        if item.frame().is_some_and(|(_, _, placement)| placement.hidden) {
            continue;
        }
        match item {
            InlineObject::Group { children, .. } => pending.push(children.iter()),
            InlineObject::Shape { story: Some(id), kind, fill, effects, freeform, .. } => {
                let solid = match fill {
                    Some(Fill::Flat(document::wordart::ColorOpacity { color, transparency: 0.0 }))
                        if effects.soft_edge.is_none() && freeform.is_none() && matches!(kind, ShapeKind::TextBox | ShapeKind::Rectangle) =>
                    {
                        Some(*color)
                    }
                    _ => None,
                };
                let background = fills.entry(*id).or_insert(solid);
                if *background != solid {
                    *background = None;
                }
                stories.push(*id);
            }
            _ => {}
        }
    }
    stories
}

#[derive(Default)]
struct BodySequence {
    heading: HeadingSequence,
    blanks: Option<(u32, usize)>,
}

#[derive(Default)]
enum HeadingSequence {
    #[default]
    BeforeFirst,
    Previous {
        depth: u8,
    },
}

impl HeadingSequence {
    fn next(&mut self, depth: u8) -> Option<u8> {
        match std::mem::replace(self, Self::Previous { depth }) {
            Self::Previous { depth: prior } if u16::from(depth) > u16::from(prior) + 1 => Some(prior),
            Self::BeforeFirst | Self::Previous { .. } => None,
        }
    }
}

impl BodySequence {
    fn gather(&mut self, report: &mut Report, route: &[u32], para: &Paragraph, outline: Option<u8>) {
        let empty = matches!(route, [_]) && para.section.is_none() && para.text.trim().is_empty();
        let next = route.last().copied().unwrap_or_default();
        if let Some((first, count)) = self.blanks
            && (!empty || (first as usize).saturating_add(count) != next as usize)
        {
            self.flush(report);
        }
        if empty {
            self.blanks.get_or_insert((next, 0)).1 += 1;
        }
        if let Some(depth) = outline.filter(|_| has_text(para))
            && let Some(prior) = self.heading.next(depth)
        {
            report.annotation(
                Severity::Warning,
                "headingOrder",
                Location { story: StoryRef::Body, route },
                format_args!("Heading {} skips a level after Heading {}.", u16::from(depth) + 1, u16::from(prior) + 1),
                "Set this heading one level deeper than the previous heading.",
            );
        }
    }

    fn flush(&mut self, report: &mut Report) {
        if let Some((block, count)) = self.blanks.take().filter(|(_, count)| *count >= EMPTY_PARAGRAPHS) {
            report.annotation(
                Severity::Tip,
                "blankParagraphs",
                Location { story: StoryRef::Body, route: &[block] },
                format_args!("{count} empty paragraphs in a row"),
                "Remove the empty paragraphs and add paragraph spacing in Layout › Paragraph, or insert a page break.",
            );
        }
    }
}

#[derive(Clone, Copy)]
struct EnclosingTable<'a> {
    table: &'a Table,
    cell: &'a Cell,
    slot: usize,
    route_len: usize,
}

struct StoryAudit<'a, 'r> {
    doc: &'a Document,
    report: &'r mut Report,
    story: StoryRef,
    background: Rgb,
    body: BodySequence,
    route: Vec<u32>,
    table_order: Vec<(&'a Table, Path)>,
    seen_tables: Vec<bool>,
}

fn inspect_story(doc: &Document, report: &mut Report, story: StoryRef, paper: Rgb, blocks: &[Arc<Block>]) {
    let mut audit = StoryAudit {
        doc,
        report,
        story,
        background: paper,
        body: BodySequence::default(),
        route: Vec::new(),
        table_order: Vec::new(),
        seen_tables: Vec::new(),
    };
    audit.walk(blocks, None, 0);
    audit.body.flush(audit.report);
    for (table, route) in audit.table_order {
        table_findings(audit.report, Location { story, route: &route.0 }, table);
    }
}

impl<'a> StoryAudit<'a, '_> {
    fn walk(&mut self, blocks: &'a [Arc<Block>], owner: Option<EnclosingTable<'a>>, depth: usize) {
        for (index, block) in blocks.iter().enumerate() {
            let Ok(index) = u32::try_from(index) else { break };
            self.route.push(index);
            match block.as_ref() {
                Block::Text(para) => self.paragraph(para, owner),
                Block::Grid(table) if depth < PARA_WALK_DEPTH => {
                    let slot = self.seen_tables.len();
                    self.seen_tables.push(false);
                    let route_len = self.route.len();
                    for (row, record) in table.rows.iter().enumerate() {
                        let Ok(row) = u32::try_from(row) else { break };
                        self.route.push(row);
                        for (col, cell) in record.cells.iter().enumerate() {
                            let Ok(col) = u32::try_from(col) else { break };
                            self.route.push(col);
                            self.walk(&cell.blocks, Some(EnclosingTable { table, cell, slot, route_len }), depth + 1);
                            self.route.pop();
                        }
                        self.route.pop();
                    }
                    self.seen_tables.pop();
                }
                _ => {}
            }
            self.route.pop();
        }
    }

    fn paragraph(&mut self, para: &Paragraph, owner: Option<EnclosingTable<'a>>) {
        let location = Location { story: self.story, route: &self.route };
        let format = self.doc.styles.resolve_para(&para.props);
        let mut background = self.background;
        if let Some(owner) = owner {
            if !self.seen_tables[owner.slot] {
                self.seen_tables[owner.slot] = true;
                self.table_order.push((owner.table, Path(self.route[..owner.route_len].to_vec())));
            }
            background = owner.cell.props.shading.or(owner.table.props.shading).unwrap_or(background);
        }
        drawing_findings(self.doc, self.report, location, para);
        if self.story == StoryRef::Body {
            self.body.gather(self.report, &self.route, para, format.outline_level);
        }
        link_findings(self.doc, self.report, location, para);
        contrast_findings(self.doc, self.report, location, para, format.shading.unwrap_or(background));
    }
}

fn display_kind(object: &InlineObject) -> &'static str {
    match object {
        InlineObject::Image { ole: None, .. } => "picture",
        InlineObject::Graphic { .. } => "chart",
        InlineObject::Shape { story: Some(_), .. } => "textBox",
        InlineObject::Shape { .. } => "shape",
        InlineObject::Group { .. } => "group",
        _ => "object",
    }
}

fn filename_text(description: &str) -> bool {
    const EXTENSIONS: [&str; 15] = ["avif", "bmp", "emf", "gif", "heic", "heif", "ico", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp", "wmf"];
    let Some((base, extension)) = description.rsplit_once('.') else { return false };
    EXTENSIONS.iter().any(|suffix| suffix.eq_ignore_ascii_case(extension))
        && base.trim_start_matches('_').chars().next().is_some_and(char::is_alphanumeric)
        && base.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

fn readable_frame(doc: &Document, object: &InlineObject) -> bool {
    let Some(part) = object.text_box().and_then(|id| doc.parts.get(&id)) else { return false };
    part.blocks.iter().any(|block| block.as_para().is_none_or(has_text))
}

fn drawing_findings(doc: &Document, report: &mut Report, location: Location<'_>, para: &Paragraph) {
    for (offset, object) in para.objects_with_offsets() {
        let frame = object.frame().map(|(_, _, props)| props);
        if !object.is_drawing() || object.ink().is_some() || object.is_decorative() || frame.is_some_and(|props| props.hidden) {
            continue;
        }
        let descriptive_title = frame.is_some_and(|props| !props.alt.title.trim().is_empty());
        let alt = object.alt_text().trim();
        let where_at = || location.at(offset);
        let selected = || json!({"anchor": where_at(), "focus": location.at(offset + OBJ.len_utf8())});
        let kind = display_kind(object);
        let issue = if kind == "picture" && filename_text(alt) {
            Some("The alternative text contains only a file name.")
        } else if alt.is_empty() && !descriptive_title && !readable_frame(doc, object) {
            Some(if kind == "chart" { "Add alternative text to explain this graphic." } else { "This object needs alternative text." })
        } else {
            None
        };
        if let Some(issue) = issue {
            report.write(Severity::Error, "altText", || {
                json!({
                    "issue": issue, "what": kind, "where": location.route, "pos": where_at(), "select": selected(),
                    "fix": "Use Alt Text (object.altText) to describe the object or mark it decorative.",
                    "action": {"label": "Mark as decorative", "command": "object.altText", "params": {"decorative": true}},
                })
            });
        }
        if object.is_floating() {
            report.write(Severity::Tip, "floating", || {
                let mut finding = json!({
                    "issue": "Assistive technology may read this floating object out of order.", "what": kind,
                    "where": location.route, "pos": where_at(), "select": selected(), "fix": "In Layout › Wrap Text, choose In Line with Text.",
                });
                if kind != "chart" {
                    finding["action"] = json!({"label": "In Line with Text", "command": "arrange.wrap", "params": {"wrap": "inline"}});
                }
                finding
            });
        }
    }
}

fn link_findings(doc: &Document, report: &mut Report, location: Location<'_>, para: &Paragraph) {
    let spans = para.runs.chunk_by(|left, right| left.props.link == right.props.link);
    let mut stop = 0;
    for group in spans {
        let start = stop;
        stop = group.iter().fold(start, |at: usize, run| at.saturating_add(run.len));
        if group.first().is_some_and(|first| first.props.link.is_some())
            && para.text.get(start..stop).is_some_and(|text| text.trim().eq_ignore_ascii_case("click here"))
            && !group.iter().any(|run| run.props.del.is_some() || doc.styles.resolve_char(para.props.style.as_deref(), &run.props).hidden)
        {
            report.write(Severity::Tip, "linkText", || {
                let pos = location.at(start);
                json!({
                    "issue": "The link label \"click here\" gives no information about its destination.", "where": location.route,
                    "select": {"anchor": pos, "focus": location.at(stop)}, "pos": pos
                })
            });
        }
    }
}

static LINEAR_SRGB: LazyLock<[f64; 256]> = LazyLock::new(|| {
    std::array::from_fn(|sample| {
        let channel = sample as f64 / 255.0;
        if channel <= 0.04045 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
    })
});

pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let perceived = |Rgb(r, g, b): Rgb| {
        let [r, g, b] = [r, g, b].map(|byte| LINEAR_SRGB[usize::from(byte)]);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (first, second) = (perceived(a), perceived(b));
    (first.max(second) + 0.05) / (first.min(second) + 0.05)
}

fn contrast_findings(doc: &Document, report: &mut Report, location: Location<'_>, para: &Paragraph, backdrop: Rgb) {
    for (range, props) in para.run_ranges() {
        if props.hidden == Some(true) || para.text.get(range).is_none_or(|text| text.trim().is_empty()) {
            continue;
        }
        let visible = doc.styles.resolve_char(para.props.style.as_deref(), props);
        let TextColor(Some(ink)) = visible.color else { continue };
        let background = visible.highlight.or(visible.shading).unwrap_or(backdrop);
        let ratio = contrast_ratio(ink, background);
        let required = if visible.size >= 18.0 || (visible.bold && visible.size >= 14.0) { 3.0 } else { 4.5 };
        if ratio < required {
            let rank = if ratio < 3.0 { Severity::Warning } else { Severity::Tip };
            report.annotation(
                rank,
                "contrast",
                location,
                format_args!("Text is hard to read: contrast {ratio:.1}:1, {required}:1 needed"),
                "Increase contrast by changing the text colour or background shade.",
            );
            break;
        }
    }
}

fn table_findings(report: &mut Report, location: Location<'_>, table: &Table) {
    let cell = |row: usize, column: usize| {
        let mut route = location.route.to_vec();
        route.extend([row as u32, column as u32, 0]);
        Pos::new(location.story, Path(route), 0)
    };
    let title_or_summary =
        [&table.props.caption, &table.props.description].iter().any(|field| field.as_deref().is_some_and(|value| !value.trim().is_empty()));
    if !title_or_summary {
        report.write(Severity::Warning, "tableAltText", || json!({
            "issue": "The table needs alternative text.", "where": location.route, "pos": cell(0,0), "fix": "Add a title or description using table.altText."
        }));
    }
    let multi_row = table.rows.len() >= 2;
    if multi_row && table.rows.first().is_some_and(|row| !row.props.header) {
        report.write(Severity::Warning, "tableHeader", || {
            json!({
                "issue": "Table has no header row", "where": location.route, "pos": cell(0,0),
                "fix": "Use table.repeatHeader to designate the first row as the header.",
                "action": {"label": "Repeat Header Rows", "command": "table.repeatHeader", "params": {"value": true}},
            })
        });
    }
    let cell_is_filled = |entry: &Cell| entry.blocks.iter().any(|block| block.as_para().is_none_or(|para| !para.text.trim().is_empty()));
    let mut blanks = Vec::new();
    let mut occupied = [false; 63];
    let mut widest = 0;
    let mut any_text = false;
    let mut any_merge = false;
    for (r, row) in table.rows.iter().enumerate() {
        let mut row_text = false;
        for (c, entry) in row.cells.iter().enumerate() {
            let content = cell_is_filled(entry);
            if let Some(flag) = occupied.get_mut(c) {
                *flag |= content;
            }
            row_text |= content;
            any_merge |= entry.span() > 1 || entry.props.vmerge != VMerge::None;
        }
        any_text |= row_text;
        widest = widest.max(row.cells.len());
        if !row_text && !row.cells.is_empty() && blanks.len() < MAX_ISSUES {
            blanks.push(r);
        }
    }
    if multi_row && any_text {
        for index in blanks {
            report.write(Severity::Warning, "blankRow", || {
                json!({
                    "issue": format!("Empty table row {} may have been added for spacing.", index + 1),
                    "where": location.route, "pos": cell(index, 0), "fix": "Remove this row and adjust cell margins or table spacing."
                })
            });
        }
        if widest >= 2 {
            for (index, _) in occupied.into_iter().take(widest).enumerate().filter(|(_, content)| !content) {
                report.write(Severity::Warning, "blankColumn", || {
                    json!({
                        "issue": format!("Empty table column {} may have been added for spacing.", index + 1),
                        "where": location.route, "pos": cell(0, index), "fix": "Remove this column and adjust the cell margins."
                    })
                });
            }
        }
    }
    if any_merge {
        report.write(Severity::Tip, "mergedCells", || {
            json!({
                "issue": "Merged cells can make the table harder to follow with a screen reader.",
                "where": location.route, "pos": cell(0,0), "fix": "Use Split Cells in Table Layout › Merge."
            })
        });
    }
}

const SENTENCE_END: [char; 10] = ['.', '!', '?', '。', '！', '？', '．', '؟', '۔', '।'];
const CLAUSE_END: [char; 4] = [':', ';', '：', '；'];

#[derive(Debug)]
enum Evidence {
    Label(f32),
    Sentence,
    Paragraph(f32),
    Interrupt,
}

fn evidence(doc: &Document, para: &Paragraph) -> Evidence {
    let format = doc.styles.resolve_para(&para.props);
    let has_outline = format.outline_level.is_some();
    let title = |name: &str| ["Title", "Subtitle"].iter().any(|tag| name.trim().eq_ignore_ascii_case(tag));
    let is_title = para.props.style.as_deref().is_some_and(|id| {
        matches!(id, "Title" | "Subtitle")
            || doc.styles.chain(id).iter().any(|style| matches!(style.id.as_str(), "Title" | "Subtitle") || title(&style.name))
    });
    if has_outline || is_title {
        return Evidence::Interrupt;
    }
    let can_be_label = format.numbering.is_none_or(|list| list.num() == 0)
        && para.props.list_item.is_none()
        && para.objects.iter().all(|object| object.is_marker() || matches!(object, InlineObject::NoteRef { .. }));

    let mut preview = String::new();
    let mut count = 0;
    let mut substantial = false;
    let mut tokens = false;
    let mut small = f32::INFINITY;
    let mut large = 0.0_f32;
    let mut heavy = true;
    for (range, props) in para.run_ranges() {
        if props.del.is_some() {
            continue;
        }
        let resolved = doc.styles.resolve_char(para.props.style.as_deref(), props);
        if resolved.hidden {
            continue;
        }
        let Some(text) = para.text.get(range) else { return Evidence::Interrupt };
        let complex = resolved.complex();
        for symbol in text.chars().filter(|&symbol| symbol != OBJ) {
            let whitespace = symbol.is_whitespace();
            if whitespace && count == 0 {
                continue;
            }
            if count <= HEADING_LENGTH {
                preview.push(symbol);
                count += 1;
            }
            if !whitespace {
                substantial |= count > HEADING_LENGTH;
                tokens = true;
                let drawn = if resolved.uses_complex(symbol) { &complex } else { &resolved };
                small = small.min(drawn.draw_size());
                large = large.max(drawn.draw_size());
                heavy &= drawn.bold;
            }
        }
    }
    if !tokens || large == 0.0 {
        return Evidence::Interrupt;
    }
    if substantial {
        return Evidence::Paragraph(large);
    }
    let visible = preview.trim();
    let sentence = visible.ends_with(SENTENCE_END);
    if sentence && visible.split_whitespace().nth(1).is_some() {
        return Evidence::Sentence;
    }
    let starts_label =
        visible.chars().next().is_some_and(|first| first.is_alphabetic() || (first.is_numeric() && visible.chars().any(char::is_alphabetic)));
    if can_be_label
        && heavy
        && small.is_finite()
        && starts_label
        && !sentence
        && !visible.ends_with(CLAUSE_END)
        && !visible.contains(['\r', '\n', '\t', PAGE_BREAK, COLUMN_BREAK])
    {
        Evidence::Label(small)
    } else {
        Evidence::Interrupt
    }
}

struct VisualLabel {
    index: usize,
    font: f32,
}

enum ConfirmedLabel {
    Unreported(VisualLabel),
    Reported(VisualLabel),
}

impl ConfirmedLabel {
    fn font(&self) -> f32 {
        match self {
            Self::Unreported(label) | Self::Reported(label) => label.font,
        }
    }
}

enum VisualSequence {
    BetweenLabels(Option<ConfirmedLabel>),
    WaitingForProse { label: VisualLabel, preceding: Option<ConfirmedLabel> },
}

impl VisualSequence {
    fn next(self, index: usize, evidence: Evidence, emit: &mut impl FnMut(usize)) -> Self {
        match (self, evidence) {
            (Self::BetweenLabels(preceding), Evidence::Label(font)) => Self::WaitingForProse { label: VisualLabel { index, font }, preceding },
            (Self::WaitingForProse { .. }, Evidence::Label(font)) => Self::WaitingForProse { label: VisualLabel { index, font }, preceding: None },
            (Self::WaitingForProse { label, preceding }, Evidence::Paragraph(size)) => {
                if label.font < 1.25 * size {
                    return Self::BetweenLabels(None);
                }
                let label = match preceding.filter(|prior| (prior.font() - label.font).abs() < 0.1) {
                    Some(prior) => {
                        if let ConfirmedLabel::Unreported(prior) = prior {
                            emit(prior.index);
                        }
                        emit(label.index);
                        ConfirmedLabel::Reported(label)
                    }
                    None => ConfirmedLabel::Unreported(label),
                };
                Self::BetweenLabels(Some(label))
            }
            (_, Evidence::Interrupt) => Self::BetweenLabels(None),
            (state, Evidence::Sentence) | (state @ Self::BetweenLabels(_), Evidence::Paragraph(_)) => state,
        }
    }
}

fn visual_sequence(doc: &Document, report: &mut Report) {
    let mut state = VisualSequence::BetweenLabels(None);
    let mut emit = |index| {
        report.annotation(
            Severity::Warning,
            "visualHeading",
            Location { story: StoryRef::Body, route: &[index as u32] },
            "This apparent heading has no outline level.",
            "Apply the heading style that matches this level in Home › Styles.",
        );
    };
    for (index, block) in doc.body.iter().enumerate() {
        let evidence = block.as_para().map_or(Evidence::Interrupt, |para| evidence(doc, para));
        state = state.next(index, evidence, &mut emit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use document::{
        CharProps, Revision, RevisionKind,
        numbering::ListKind,
        para::{AltText, Float, NoteKind},
        para_block,
        props::{NumRef, VertAlign},
        styles::Style,
    };

    const PROSE: &str = "Bring a printed copy of the lesson to the second meeting and write down questions about the reading before you arrive.";

    fn command(editor: &mut Session, id: &str, arguments: Value) -> Value {
        editor.run(id, &arguments).unwrap()
    }

    fn findings(editor: &mut Session) -> Vec<Value> {
        command(editor, "file.accessibility", json!({}))["issues"].as_array().unwrap().clone()
    }

    fn on_rule(doc: &Document, rule: &str) -> Vec<Value> {
        check(doc).into_iter().filter(|finding| finding["rule"] == rule).collect()
    }

    fn paragraph(doc: &mut Document, index: usize) -> &mut Paragraph {
        doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap()
    }

    fn lines(text: &[&str]) -> Document {
        let mut doc = Document::from_text(&text.join("\n"));
        doc.core.title = "Course notes".into();
        doc
    }

    fn adjust(para: &mut Paragraph, patch: impl Fn(&mut CharProps)) {
        para.format(0, para.len(), &patch).unwrap();
    }

    fn emphasize(doc: &mut Document, candidates: &[usize], font: f32) {
        for &index in candidates {
            adjust(paragraph(doc, index), |props| {
                props.size = Some(font);
                props.bold = Some(true);
            });
        }
    }

    fn pair(labels: &[&str]) -> Document {
        let rows: Vec<_> = labels.iter().flat_map(|&caption| [caption, PROSE]).collect();
        let mut doc = lines(&rows);
        let captions: Vec<_> = (0..rows.len()).step_by(2).collect();
        emphasize(&mut doc, &captions, 20.0);
        doc
    }

    fn heading_paths(doc: &Document) -> Vec<Value> {
        on_rule(doc, "visualHeading").into_iter().map(|entry| entry["where"].clone()).collect()
    }

    fn picture(alt: &str, placement: Float) -> InlineObject {
        InlineObject::Image {
            media: "diagram.png".into(),
            alt: alt.into(),
            w: 30.0,
            h: 20.0,
            float: placement,
            crop: [0.; 4],
            fx: Default::default(),
            ole: None,
        }
    }

    fn insert(para: &mut Paragraph, byte: usize, drawing: InlineObject, character: &CharProps) {
        para.insert_object(byte, drawing, character).unwrap();
    }

    #[test]
    fn alt_text_checks_file_names_independently_of_descriptive_text() {
        let cases = [
            ("", "", false, false, 1),
            ("IMG_2240.png", "", false, false, 2),
            ("  scan-v2.JPEG ", "", false, false, 2),
            ("Sketch of the garden", "", false, false, 0),
            ("Garden map from IMG_2240.png", "", false, false, 0),
            ("X", "", false, false, 0),
            ("picture", "", false, false, 0),
            ("v3.1", "", false, false, 0),
            ("", "Inlet", false, false, 0),
            ("DECORATIVE.png", "", true, false, 0),
            ("HIDDEN.png", "", false, true, 0),
            ("_DSC55.JPG", "", false, false, 2),
            ("__--.JPG", "", false, false, 0),
        ];
        let mut doc = lines(&["Atlas"; 13]);
        let expected: Vec<_> = cases
            .iter()
            .enumerate()
            .filter_map(|(i, case)| match case.4 {
                1 => Some((json!([i]), json!("This object needs alternative text."))),
                2 => Some((json!([i]), json!("The alternative text contains only a file name."))),
                _ => None,
            })
            .collect();
        for (index, (caption, title, decorative, hidden, _)) in cases.into_iter().enumerate() {
            let float = Float { alt: AltText { title: title.into(), decorative, ..Default::default() }, hidden, ..Default::default() };
            insert(paragraph(&mut doc, index), 0, picture(caption, float), &CharProps::default());
        }
        let actual: Vec<_> = findings(&mut Session::new(doc))
            .into_iter()
            .filter(|entry| entry["rule"] == "altText")
            .map(|entry| {
                assert_eq!(entry["kind"], "error");
                (entry["where"].clone(), entry["issue"].clone())
            })
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn luminance_uses_wcag_reference_ratios() {
        for (a, b, expected) in [(Rgb::BLACK, Rgb::WHITE, 21.0), (Rgb(119, 119, 119), Rgb::WHITE, 4.48), (Rgb::WHITE, Rgb::WHITE, 1.0)] {
            assert!((contrast_ratio(a, b) - expected).abs() < 0.01);
            assert_eq!(contrast_ratio(a, b), contrast_ratio(b, a));
        }
    }

    #[test]
    fn repeated_heading_candidates_produce_positions_without_editing_selection() {
        let doc = pair(&["Meeting notes", "Reading list", "Assignment"]);
        let mut editor = Session::new(doc);
        let original = editor.sel.clone();
        let issues = findings(&mut editor);
        let positions: Vec<_> = issues
            .iter()
            .filter(|entry| entry["rule"] == "visualHeading")
            .map(|entry| {
                assert_eq!(entry["kind"], "warning");
                assert!(entry["action"].is_null());
                entry["pos"].clone()
            })
            .collect();
        assert_eq!(positions, [0, 2, 4].map(|i| json!(Pos::body(i, 0))));
        assert_eq!(editor.sel, original);
        assert_eq!(heading_paths(&pair(&["1. Meeting notes", "2. Reading list", "3 Assignment"])), [json!([0]), json!([2]), json!([4])]);
        assert!(heading_paths(&pair(&["123", "456"])).is_empty());
    }

    #[test]
    fn title_prose_outline_and_mixed_runs_do_not_mimic_fake_headings() {
        let base = pair(&["Planning", "Available readings"]);
        let mut outline = base.clone();
        paragraph(&mut outline, 0).props.outline_level = Some(0);
        paragraph(&mut outline, 2).props.outline_level = Some(2);
        let issues = check(&outline);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0]["rule"], "headingOrder");

        for name in ["Title", "Subtitle"] {
            let mut titled = base.clone();
            paragraph(&mut titled, 0).props.style = Some(name.into());
            assert!(heading_paths(&titled).is_empty(), "{name}");
        }
        let mut quiet = base.clone();
        emphasize(&mut quiet, &[0, 2], 11.0);
        let mut mixed = base;
        for index in [0, 2] {
            paragraph(&mut mixed, index).format(0, 1, &|props| props.bold = Some(false)).unwrap();
        }
        for doc in [quiet, mixed, lines(&["Dear Ana,", "Thanks for reading.", "Liz"]), lines(&[PROSE; 60])] {
            assert!(heading_paths(&doc).is_empty());
        }
    }

    #[test]
    fn bookmarks_and_note_references_do_not_contribute_font_size_or_text() {
        let base = pair(&["Planning", "Available readings"]);
        let expected = [json!([0]), json!([2])];
        for index in 0..4 {
            let mut decorated = base.clone();
            let para = paragraph(&mut decorated, index);
            let mark = CharProps { size: Some(72.), bold: Some(false), ..Default::default() };
            insert(para, para.len(), InlineObject::BookmarkEnd { name: "Chapter".into() }, &mark);
            insert(para, 0, InlineObject::BookmarkStart { name: "Chapter".into() }, &mark);
            assert_eq!(heading_paths(&decorated), expected);
            if index == 0 {
                let mut formula = decorated.clone();
                insert(
                    paragraph(&mut formula, 0),
                    OBJ.len_utf8(),
                    InlineObject::Equation { linear: "3+x".into(), display: false, math: Default::default() },
                    &mark,
                );
                assert!(heading_paths(&formula).is_empty());
                let mut title = decorated.clone();
                paragraph(&mut title, 0).props.style = Some("Title".into());
                assert!(heading_paths(&title).is_empty());
                let mut continuation = decorated.clone();
                paragraph(&mut continuation, 0).props.list_item = Some(0);
                assert!(heading_paths(&continuation).is_empty());
                let list = Arc::make_mut(&mut decorated.numbering).add_list(ListKind::Numbered);
                paragraph(&mut decorated, 0).props.numbering = Some(NumRef::new(list, 0));
                assert!(heading_paths(&decorated).is_empty());
            }
        }
        let mut sectioned = base.clone();
        paragraph(&mut sectioned, 1).section = Some(Default::default());
        assert_eq!(heading_paths(&sectioned), expected);
        let mut noted = base;
        let para = paragraph(&mut noted, 1);
        insert(para, para.len(), InlineObject::NoteRef { kind: NoteKind::Footnote, id: 1, custom: String::new() }, &CharProps::default());
        assert_eq!(heading_paths(&noted), expected);
    }

    #[test]
    fn errors_and_warnings_displace_spare_tips_at_the_report_limit() {
        let mut doc = lines(&["click here"; 1100]);
        for i in 0..doc.body.len() {
            adjust(paragraph(&mut doc, i), |props| props.link = Some("https://example.org".into()));
        }
        let first_label = doc.body.len();
        doc.body.extend(pair(&["Planning", "Reading"]).body);
        let report = check(&doc);
        assert_eq!(report.len(), MAX_ISSUES);
        assert_eq!(report[..2].iter().map(|finding| finding["where"].clone()).collect::<Vec<_>>(), [json!([first_label]), json!([first_label + 2])]);
        assert!(report[..2].iter().all(|finding| finding["rule"] == "visualHeading"));
        assert!(report[2..].iter().all(|finding| finding["rule"] == "linkText"));
    }

    #[test]
    fn drawing_sizes_follow_vertical_alignment_and_complex_script_font_settings() {
        let mut doc = pair(&["Planning", "Reading"]);
        for i in [0, 2] {
            adjust(paragraph(&mut doc, i), |props| props.vert_align = Some(VertAlign::Superscript));
        }
        assert!(heading_paths(&doc).is_empty());

        for labels in [
            ["Plan\u{000C}Details", "Reading\u{000C}Details"],
            ["Plan\u{000E}Details", "Reading\u{000E}Details"],
            ["今日は晴れです。", "明日も晴れです。"],
        ] {
            assert!(heading_paths(&pair(&labels)).is_empty(), "{labels:?}");
        }

        for (size, bold, expected) in [(20., true, true), (11., false, false)] {
            let mut doc = pair(&["שלום עולם", "פרק ראשון"]);
            for i in [0, 2] {
                adjust(paragraph(&mut doc, i), |props| {
                    props.rtl = Some(true);
                    props.bold = Some(!bold);
                    props.size = Some(if bold { 11. } else { 20. });
                    props.bold_cs = Some(bold);
                    props.size_cs = Some(size);
                });
            }
            assert_eq!(heading_paths(&doc).len(), if expected { 2 } else { 0 });
        }
    }

    #[test]
    fn ordinary_style_chains_do_not_hide_visual_headings() {
        let mut base = pair(&["Planning", "Reading"]);
        let styles = Arc::make_mut(&mut base.styles);
        for (id, name, parent) in [
            ("Localized", "Title", "Normal"),
            ("OwnTitle", "Own title", "Title"),
            ("Intermediate", "Intermediate", "Subtitle"),
            ("OwnSubtitle", "Own subtitle", "Intermediate"),
            ("Custom", "Custom", "Normal"),
            ("Outline", "Outline", "Heading1"),
            ("MissingParent", "Missing base", "Absent"),
            ("LoopA", "Loop A", "LoopB"),
            ("LoopB", "Loop B", "LoopA"),
        ] {
            styles.upsert(Style { id: id.into(), name: name.into(), based_on: Some(parent.into()), ..Default::default() });
        }
        let mut typography = Style { id: "MyBodyText".into(), name: "My body text".into(), based_on: Some("Normal".into()), ..Default::default() };
        typography.chr.size = Some(20.0);
        typography.chr.bold = Some(true);
        styles.upsert(typography);
        for (id, found) in [
            ("Localized", 0),
            ("OwnTitle", 0),
            ("OwnSubtitle", 0),
            ("Custom", 2),
            ("Outline", 0),
            ("MissingParent", 2),
            ("LoopA", 2),
            ("MyBodyText", 2),
        ] {
            let mut doc = base.clone();
            for i in [0, 2] {
                let para = paragraph(&mut doc, i);
                para.props.style = Some(id.into());
                if id == "MyBodyText" {
                    adjust(para, |props| {
                        props.bold = None;
                        props.size = None;
                    });
                }
            }
            assert_eq!(heading_paths(&doc).len(), found, "{id}");
        }
    }

    #[test]
    fn heading_heuristic_reads_only_visible_runs() {
        let mut doc = lines(&[".Planning!", PROSE, ".Reading!", PROSE]);
        emphasize(&mut doc, &[0, 2], 20.0);
        doc.revisions.push(Revision::new(RevisionKind::Delete, "Ruth", ""));
        for i in [0, 2] {
            let para = paragraph(&mut doc, i);
            para.format(0, 1, &|p| {
                p.hidden = Some(true);
                p.bold = Some(false);
            })
            .unwrap();
            para.format(para.len() - 1, para.len(), &|p| {
                p.del = Some(0);
                p.bold = Some(false);
            })
            .unwrap();
        }
        for i in [1, 3] {
            let para = paragraph(&mut doc, i);
            para.format(0, 2, &|p| {
                p.del = Some(0);
                p.size = Some(72.);
            })
            .unwrap();
            para.format(3, 6, &|p| {
                p.hidden = Some(true);
                p.size = Some(72.);
            })
            .unwrap();
        }
        assert_eq!(heading_paths(&doc), [json!([0]), json!([2])]);
        let mut hidden = doc.clone();
        adjust(paragraph(&mut hidden, 3), |p| p.hidden = Some(true));
        assert!(heading_paths(&hidden).is_empty());
        paragraph(&mut doc, 2).format(1, 4, &|p| p.bold = Some(false)).unwrap();
        assert!(heading_paths(&doc).is_empty());
    }

    #[test]
    fn headings_can_precede_multiple_or_short_prose_paragraphs() {
        let mut doc = lines(&["Planning", PROSE, "We will explain the project.", "Reading", PROSE, PROSE, "Assignment", PROSE]);
        emphasize(&mut doc, &[0, 3, 6], 20.0);
        assert_eq!(heading_paths(&doc), [json!([0]), json!([3]), json!([6])]);
        let mut interrupted = lines(&["Planning", PROSE, "", "Reading", PROSE]);
        emphasize(&mut interrupted, &[0, 3], 20.0);
        assert!(heading_paths(&interrupted).is_empty());
        let mut short_first = lines(&["Planning", "Please take a seat.", PROSE, "Reading", "Start on page ten.", PROSE]);
        emphasize(&mut short_first, &[0, 3], 20.0);
        assert_eq!(heading_paths(&short_first), [json!([0]), json!([3])]);
    }

    #[test]
    fn illustrated_and_numbered_prose_can_substantiate_a_heading() {
        let mut base = pair(&["Planning", "Reading"]);
        let mut illustrated = base.clone();
        for i in [1, 3] {
            insert(paragraph(&mut illustrated, i), 0, picture("Schedule", Float::default()), &CharProps::default());
        }
        let list = Arc::make_mut(&mut base.numbering).add_list(ListKind::Numbered);
        for i in [1, 3] {
            paragraph(&mut base, i).props.numbering = Some(NumRef::new(list, 0));
        }
        for doc in [illustrated, base] {
            assert_eq!(heading_paths(&doc), [json!([0]), json!([2])]);
        }
    }

    #[test]
    fn click_here_rule_locates_whole_links_across_unicode_and_format_changes() {
        type Piece = (&'static str, &'static str, bool, bool);
        let examples: &[&[Piece]] = &[
            &[("Readers can click here to see the ", "", false, false), ("Course material", "a", false, false)],
            &[("Café — ", "", false, false), ("click here", "a", false, false), (".", "", false, false)],
            &[("Ø ", "", false, false), ("click here", "a", false, false), (" and ", "", false, false), ("click here", "b", false, false)],
            &[("Café ", "", false, false), ("Click", "c", true, false), (" HERE", "c", false, false), (".", "", false, false)],
            &[("Reference URL: https://example.org/p", "", false, false)],
            &[("https://example.org/p", "b", false, false)],
            &[("here", "b", false, false), ("; ", "", false, false), ("Article summary", "b", false, false)],
            &[("Click here to read the material", "c", false, false)],
            &[("click", "b", false, false), (" here", "c", false, false)],
            &[("The printed notice said click here for the map.", "", false, false)],
            &[("Visible text ", "", false, false), ("click here", "a", false, true)],
        ];
        let mut doc = lines(&[""; 11]);
        for (index, row) in examples.iter().enumerate() {
            let para = paragraph(&mut doc, index);
            for &(text, id, bold, hidden) in *row {
                let props = CharProps {
                    link: (!id.is_empty()).then(|| format!("https://example.org/{id}")),
                    bold: bold.then_some(true),
                    hidden: hidden.then_some(true),
                    ..Default::default()
                };
                para.insert_text(para.len(), text, &props).unwrap();
            }
        }
        let mut editor = Session::new(doc);
        let actual: Vec<_> = findings(&mut editor).into_iter().filter(|entry| entry["rule"] == "linkText").collect();
        let expected = [
            (1, "Café — ".len(), "click here"),
            (2, "Ø ".len(), "click here"),
            (2, "Ø click here and ".len(), "click here"),
            (3, "Café ".len(), "Click HERE"),
        ];
        assert_eq!(actual.len(), expected.len());
        for (entry, (index, offset, text)) in actual.into_iter().zip(expected) {
            assert_eq!(entry["pos"], json!(Pos::body(index, offset)));
            assert_eq!(entry["select"]["anchor"], entry["pos"]);
            assert_eq!(entry["select"]["focus"], json!(Pos::body(index, offset + text.len())));
            command(&mut editor, "select.range", entry["select"].clone());
            assert_eq!(editor.selected_text(), text);
        }
    }

    #[test]
    fn document_language_looks_at_all_three_default_language_slots() {
        let cases = [
            ([None, None, None], None, true),
            ([Some("pt-BR"), None, None], None, false),
            ([None, None, None], Some("fr-FR"), false),
            ([None, Some("ar-SA"), None], None, false),
            ([None, None, Some("ja-JP")], None, false),
        ];
        for (tags, normal, warn) in cases {
            let mut doc = lines(&["Lisboa e Porto"]);
            let sheet = Arc::make_mut(&mut doc.styles);
            [sheet.default_chr.lang, sheet.default_chr.lang_bidi, sheet.default_chr.lang_ea] = tags.map(|tag| tag.map(str::to_owned));
            sheet.get_mut("Normal").unwrap().chr.lang = normal.map(str::to_owned);
            paragraph(&mut doc, 0).format(0, 6, &|props| props.lang = Some("pt-PT".into())).unwrap();
            let data = docx::write(&doc).unwrap();
            let mut session = Session::new(docx::read(&data).unwrap());
            let before = (Arc::clone(&session.doc.styles), Arc::clone(&session.doc.body[0]));
            let report = findings(&mut session);
            let language = report.iter().find(|entry| entry["rule"] == "documentLanguage");
            assert_eq!(language.is_some(), warn, "{tags:?} {normal:?}");
            if let Some(language) = language {
                assert_eq!(language["kind"], "warning");
                assert!(language["action"].is_null());
            }
            assert_eq!(session.doc.body[0].as_para().unwrap().props_at(2).lang.as_deref(), Some("pt-PT"));
            assert!(Arc::ptr_eq(&before.0, &session.doc.styles));
            assert!(Arc::ptr_eq(&before.1, &session.doc.body[0]));
        }
    }

    fn caret_last(editor: &mut Session, story: StoryRef) {
        let target = editor.doc.end_of(story);
        command(editor, "caret.set", json!({"pos":target}));
    }

    fn add_shape(editor: &mut Session, story: StoryRef) {
        caret_last(editor, story);
        command(editor, "insert.shape", json!({"kind":"ellipse"}));
    }

    fn textbox(editor: &mut Session, story: StoryRef) -> u32 {
        caret_last(editor, story);
        command(editor, "insert.textBox", json!({"text":"Explanation"}))["story"].as_u64().unwrap() as u32
    }

    fn suggested_fix(editor: &mut Session, finding: &Value) {
        let (command_id, inputs) = (&finding["action"]["command"], &finding["action"]["params"]);
        command(editor, command_id.as_str().unwrap(), inputs.clone());
    }

    #[test]
    fn mark_decorative_action_clears_the_selected_drawing_error() {
        let mut editor = Session::new(lines(&["Example"]));
        add_shape(&mut editor, StoryRef::Body);
        let found = on_rule(&editor.doc, "altText");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["kind"], "error");
        command(&mut editor, "select.range", found[0]["select"].clone());
        suggested_fix(&mut editor, &found[0]);
        assert!(on_rule(&editor.doc, "altText").is_empty());
    }

    #[test]
    fn shared_running_parts_and_anchored_stories_are_audited_once() {
        let mut editor = Session::new(lines(&["Course", "Assignments"]));
        let prefix = "Running title é ";
        let header = editor.doc.add_part(PartKind::Header, vec![para_block(Paragraph::with_text(prefix, CharProps::default()))]);
        let footer = editor.doc.add_part(PartKind::Footer, Vec::new());
        let dormant = editor.doc.add_part(PartKind::Header, Vec::new());
        let section = &mut editor.doc.last_section;
        section.headers.default = Some(header);
        section.headers.even = Some(dormant);
        section.footers.default = Some(footer);
        let first = Box::new(section.clone());
        paragraph(&mut editor.doc, 0).section = Some(first);
        add_shape(&mut editor, StoryRef::part(dormant));
        add_shape(&mut editor, StoryRef::Body);

        let mut reachable = vec![StoryRef::part(header), StoryRef::part(footer)];
        for (cmd, label) in [("references.footnote", "Citation"), ("references.endnote", "Source")] {
            caret_last(&mut editor, StoryRef::Body);
            let note = command(&mut editor, cmd, json!({"text": label}))["id"].as_u64().unwrap();
            reachable.push(StoryRef::part(note as u32));
        }
        let box_id = textbox(&mut editor, StoryRef::Body);
        reachable.push(StoryRef::part(box_id));
        for &story in &reachable {
            add_shape(&mut editor, story);
        }
        let running = StoryRef::part(header);
        for props in [json!({"text": "Circle"}), json!({"decorative": true})] {
            add_shape(&mut editor, running);
            command(&mut editor, "object.altText", props);
        }
        add_shape(&mut editor, running);
        let last = editor.doc.para_mut(running, &Path::top(0)).unwrap().objects.last_mut().unwrap();
        last.float_mut().unwrap().hidden = true;

        let results = on_rule(&editor.doc, "altText");
        assert_eq!(results.len(), reachable.len() + 1);
        for story in reachable.iter().copied().chain([StoryRef::Body]) {
            assert_eq!(results.iter().filter(|finding| finding["pos"]["story"] == json!(story)).count(), 1);
        }
        let problem = results.iter().find(|entry| entry["pos"]["story"] == json!(running)).unwrap();
        assert_eq!(problem["pos"]["off"], prefix.len());
        let selection = command(&mut editor, "select.range", problem["select"].clone());
        assert_eq!(selection["anchor"], problem["select"]["anchor"]);
        assert_eq!(selection["focus"], problem["select"]["focus"]);
        suggested_fix(&mut editor, problem);
        let after = on_rule(&editor.doc, "altText");
        assert_eq!(after.len(), reachable.len());
        assert!(after.iter().all(|problem| problem["pos"]["story"] != json!(running)));
    }

    #[test]
    fn visibility_and_aliasing_determine_nested_text_box_reachability() {
        let mut editor = Session::new(lines(&["Overview"]));
        let outer = StoryRef::part(textbox(&mut editor, StoryRef::Body));
        let nested_id = editor.doc.add_part(PartKind::TextBox, vec![para_block(Paragraph::with_text("Details", Default::default()))]);
        let nested = StoryRef::part(nested_id);
        let owner = paragraph(&mut editor.doc, 0).objects.last_mut().unwrap();
        let mut inner_shape = owner.clone();
        let visible_owner = owner.clone();
        owner.float_mut().unwrap().hidden = true;
        let InlineObject::Shape { story, .. } = &mut inner_shape else { panic!("expected a text box") };
        *story = Some(nested_id);
        let at = editor.doc.end_of(outer);
        editor.doc.insert_object(&at, inner_shape, &CharProps::default()).unwrap();
        add_shape(&mut editor, nested);

        let nested_errors = |doc: &Document| on_rule(doc, "altText").into_iter().filter(|entry| entry["pos"]["story"] == json!(nested)).count();
        assert_eq!(nested_errors(&editor.doc), 0);
        for _ in 0..2 {
            let at = editor.doc.end_of(StoryRef::Body);
            editor.doc.insert_object(&at, visible_owner.clone(), &CharProps::default()).unwrap();
        }
        assert_eq!(nested_errors(&editor.doc), 1);
    }

    #[test]
    fn solid_box_fill_yields_to_closer_text_backgrounds() {
        let mut editor = Session::new(lines(&["Overview"]));
        let inside = StoryRef::part(textbox(&mut editor, StoryRef::Body));
        let owner = paragraph(&mut editor.doc, 0).objects.last_mut().unwrap();
        let InlineObject::Shape { fill, .. } = owner else { panic!("expected a text box") };
        *fill = Some(Fill::solid(Rgb::BLACK));
        let has_warning = |doc: &Document| on_rule(doc, "contrast").iter().any(|entry| entry["pos"]["story"] == json!(inside));
        let first = Path::top(0);
        editor.doc.para_mut(inside, &first).unwrap().runs[0].props.color = Some(TextColor::explicit(Rgb::WHITE));
        assert!(!has_warning(&editor.doc));
        editor.doc.para_mut(inside, &first).unwrap().props.shading = Some(Rgb::WHITE);
        assert!(has_warning(&editor.doc));
        editor.doc.para_mut(inside, &first).unwrap().runs[0].props.shading = Some(Rgb::BLACK);
        assert!(!has_warning(&editor.doc));
    }

    #[test]
    fn running_header_findings_point_to_header_positions() {
        let mut doc = lines(&["Announcements", "Homework"]);
        for (index, level) in [0, 2].into_iter().enumerate() {
            paragraph(&mut doc, index).props.outline_level = Some(level);
        }

        let mut title = Paragraph::with_text("Course title", CharProps::default());
        title.props.outline_level = Some(0);
        let mut link = Paragraph::with_text(
            "Click here",
            CharProps { link: Some("https://example.org/course".into()), color: Some(TextColor::explicit(Rgb(187, 187, 187))), ..Default::default() },
        );
        link.props.outline_level = Some(2);
        let mut part = vec![para_block(title), para_block(link)];
        part.extend(std::iter::repeat_with(|| para_block(Paragraph::new())).take(4));
        part.push(Arc::new(Block::Grid(Table::new(2, 1, 90.0))));
        let part_id = doc.add_part(PartKind::Header, part);
        doc.last_section.headers.default = Some(part_id);

        for rule in ["linkText", "contrast", "tableAltText", "tableHeader"] {
            let issue = on_rule(&doc, rule);
            assert_eq!(issue.len(), 1, "{rule}");
            assert_eq!(issue[0]["pos"]["story"], json!(StoryRef::part(part_id)));
        }
        let skipped_levels = on_rule(&doc, "headingOrder");
        assert_eq!(skipped_levels.len(), 1);
        assert_eq!(skipped_levels[0]["pos"]["story"], "body");
        assert!(on_rule(&doc, "blankParagraphs").is_empty());
    }

    #[test]
    fn accessibility_reports_blank_spacing_and_can_fix_table_headers() {
        let mut editor = Session::new(lines(&["Agenda"]));
        adjust(paragraph(&mut editor.doc, 0), |props| props.color = Some(TextColor::explicit(Rgb(187, 187, 187))));
        caret_last(&mut editor, StoryRef::Body);
        for _ in 0..4 {
            command(&mut editor, "text.newParagraph", json!({}));
        }
        command(&mut editor, "insert.table", json!({"rows": 3, "cols": 2}));
        command(&mut editor, "text.insert", json!({"text": "Assignment"}));

        for (rule, kind) in
            [("contrast", "warning"), ("blankParagraphs", "tip"), ("tableHeader", "warning"), ("tableAltText", "warning"), ("blankRow", "warning")]
        {
            assert!(on_rule(&editor.doc, rule).iter().any(|entry| entry["kind"] == kind), "{rule}");
        }

        let header = on_rule(&editor.doc, "tableHeader").remove(0);
        command(&mut editor, "caret.set", json!({"pos": header["pos"]}));
        suggested_fix(&mut editor, &header);
        assert!(on_rule(&editor.doc, "tableHeader").is_empty());
    }
}
