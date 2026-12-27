use super::super::{TabAlign, TabStop};
use super::make_field;
use crate::cmd::insert::header_footer::{focus_slot, remove_slot_hf, section_hf_slots, shown_or_create_hf_part};
use crate::{CmdError, CmdResult, Selection, Session, p};
use document::{
    Block, Document, InlineObject, Paragraph, PartKind, StoryRef, para_block,
    props::{Align, CharProps},
    table::{Cell, Row},
};
use serde_json::{Value, json};
use std::{collections::HashSet, slice, sync::Arc};

const MAX_TEMPLATE_BYTES: usize = 200;

#[derive(Clone, Copy)]
enum Template<'a> {
    Plain,
    Dashed,
    Page,
    NumberOfTotal,
    BoldPageOfTotal,
    Custom(&'a str),
}

const BUILTIN_TEMPLATES: [Template<'static>; 5] =
    [Template::Plain, Template::Dashed, Template::Page, Template::NumberOfTotal, Template::BoldPageOfTotal];

enum Segment<'a> {
    Text(&'a str),
    Page { bold: bool },
    Total { bold: bool },
}

fn parse_template(args: &Value) -> Result<Template<'_>, CmdError> {
    if let Some(raw) = args.get("template").filter(|v| !v.is_null()) {
        let Some(text) = raw.as_str() else {
            return Err(CmdError::Params("Supply a string in `template`.".into()));
        };
        if text.trim().is_empty() || text.len() > MAX_TEMPLATE_BYTES {
            return Err(CmdError::Params("Supply a template between 1 and 200 characters.".into()));
        }
        return Ok(Template::Custom(text));
    }
    Ok(match p::str(args, "format") {
        Some("dashed") => Template::Dashed,
        Some("page") => Template::Page,
        Some("1 of n" | "numberOfTotal") => Template::NumberOfTotal,
        Some(name) if name.contains("of") => Template::BoldPageOfTotal,
        _ => Template::Plain,
    })
}

fn segments(template: Template<'_>) -> Vec<Segment<'_>> {
    match template {
        Template::Plain => vec![Segment::Page { bold: false }],
        Template::Dashed => vec![Segment::Text("- "), Segment::Page { bold: false }, Segment::Text(" -")],
        Template::Page => vec![Segment::Text("Page "), Segment::Page { bold: false }],
        Template::NumberOfTotal => vec![Segment::Page { bold: false }, Segment::Text(" of "), Segment::Total { bold: false }],
        Template::BoldPageOfTotal => vec![Segment::Text("Page "), Segment::Page { bold: true }, Segment::Text(" of "), Segment::Total { bold: true }],
        Template::Custom(raw) => {
            let mut out = Vec::new();
            let mut rest = raw;
            let mut lit_start = 0usize;
            while lit_start < rest.len() {
                let Some(offset) = rest[lit_start..].find('{') else {
                    break;
                };
                let brace = lit_start + offset;
                let tail = &rest[brace..];
                let token = if tail.len() >= 6 && tail[..6].eq_ignore_ascii_case("{page}") {
                    Some((6, Segment::Page { bold: false }))
                } else if tail.len() >= 7 && tail[..7].eq_ignore_ascii_case("{total}") {
                    Some((7, Segment::Total { bold: false }))
                } else {
                    None
                };
                if let Some((len, seg)) = token {
                    if brace > 0 {
                        out.push(Segment::Text(&rest[..brace]));
                    }
                    out.push(seg);
                    rest = &rest[brace + len..];
                    lit_start = 0;
                } else {
                    lit_start = brace + 1;
                }
            }
            if !rest.is_empty() {
                out.push(Segment::Text(rest));
            }
            out
        }
    }
}

fn field_opcode(object: &InlineObject) -> Option<&str> {
    match object {
        InlineObject::Field { instr, .. } | InlineObject::FieldStart { instr, .. } => instr.split_whitespace().next(),
        _ => None,
    }
}

fn is_page_field(object: &InlineObject) -> bool {
    field_opcode(object).is_some_and(|code| code.eq_ignore_ascii_case("PAGE"))
}

fn is_total_field(object: &InlineObject) -> bool {
    field_opcode(object).is_some_and(|code| code.eq_ignore_ascii_case("NUMPAGES") || code.eq_ignore_ascii_case("SECTIONPAGES"))
}

enum Placement {
    New,
    Change(usize),
    Preserve,
}

/// Maintain one iterator per enclosing block, row or cell. A wide table
/// therefore does not add thousands of pending sibling tasks.
enum Cursor<'a> {
    Blocks(slice::Iter<'a, Arc<Block>>, Option<usize>),
    Rows(slice::Iter<'a, Row>),
    Cells(slice::Iter<'a, Cell>),
}

fn inspect(doc: &Document, root: StoryRef) -> Placement {
    let Some(story) = doc.story(root) else { return Placement::New };
    let mut cursors = vec![Cursor::Blocks(story.iter(), Some(0))];
    let mut discovered = HashSet::new();
    if let StoryRef(Some(id)) = root {
        discovered.insert(id);
    }
    let mut boxes = Vec::new();
    let mut page = None;
    loop {
        let Some(cursor) = cursors.last_mut() else {
            let Some(story) = boxes.pop() else { break };
            cursors.push(Cursor::Blocks(story, None));
            continue;
        };
        match cursor {
            Cursor::Blocks(blocks, number) => {
                let Some(block) = blocks.next() else {
                    cursors.pop();
                    continue;
                };
                let index = *number;
                if let Some(value) = number {
                    *value += 1;
                }
                match block.as_ref() {
                    Block::Grid(table) => cursors.push(Cursor::Rows(table.rows.iter())),
                    Block::Text(para) => {
                        for object in &para.objects {
                            if is_page_field(object) {
                                if index.is_none() || page.is_some() {
                                    return Placement::Preserve;
                                }
                                page = index;
                            } else {
                                for id in object.text_boxes() {
                                    if let Some(part) = doc.parts.get(&id).filter(|part| part.kind == PartKind::TextBox)
                                        && discovered.insert(id)
                                    {
                                        boxes.push(part.blocks.iter());
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Cursor::Rows(rows) => match rows.next() {
                Some(row) => cursors.push(Cursor::Cells(row.cells.iter())),
                None => {
                    cursors.pop();
                }
            },
            Cursor::Cells(cells) => match cells.next() {
                Some(cell) => cursors.push(Cursor::Blocks(cell.blocks.iter(), None)),
                None => {
                    cursors.pop();
                }
            },
        }
    }
    page.map_or(Placement::New, Placement::Change)
}

fn design(style: &str, align: Align, template: Template<'_>) -> Paragraph {
    let mut result = Paragraph::new().styled(style);
    result.props.align = Some(align);
    result.props.tabs = Some(vec![TabStop::new(0., TabAlign::Clear, Default::default())]);
    let normal = CharProps::default();
    for seg in segments(template) {
        match seg {
            Segment::Text(text) => {
                result.push_text(text, &normal);
            }
            Segment::Page { bold } => {
                let props = CharProps { bold: bold.then_some(true), ..Default::default() };
                result.push_object(make_field("PAGE", "1"), &props);
            }
            Segment::Total { bold } => {
                let props = CharProps { bold: bold.then_some(true), ..Default::default() };
                result.push_object(make_field("NUMPAGES", "1"), &props);
            }
        }
    }
    result
}

fn adopt_cache(paragraph: &mut Paragraph, current: &Paragraph) {
    paragraph.mark.clone_from(&current.mark);
    for new in &mut paragraph.objects {
        let InlineObject::Field { instr, result, .. } = new else { continue };
        for old in &current.objects {
            if let InlineObject::Field { instr: kind, result: cache, .. } = old
                && instr == kind
            {
                result.clone_from(cache);
                break;
            }
        }
    }
}

fn matches_design(current: &Paragraph, style: &str, align: Align, template: Template<'_>) -> bool {
    let mut reference = design(style, align, template);
    adopt_cache(&mut reference, current);
    reference == *current
}

fn is_gallery(current: &Paragraph, style: &str, incoming: Template<'_>) -> bool {
    let Some(align @ (Align::Left | Align::Center | Align::Right)) = current.props.align else { return false };
    BUILTIN_TEMPLATES.into_iter().any(|tpl| matches_design(current, style, align, tpl))
        || (matches!(incoming, Template::Custom(_)) && matches_design(current, style, align, incoming))
}

fn is_page_number_label(text: &str) -> bool {
    text.split_whitespace().all(|token| {
        let trimmed = token.trim_matches(|ch: char| matches!(ch, '-' | '–' | '—' | '/' | '|' | '.' | ':' | '(' | ')' | '[' | ']'));
        trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("page")
            || trimmed.eq_ignore_ascii_case("pg")
            || trimmed.eq_ignore_ascii_case("p")
            || trimmed.eq_ignore_ascii_case("of")
    })
}

fn is_standalone_page(paragraph: &Paragraph) -> bool {
    let mut chunks = paragraph.text.split('\u{fffc}');
    let Some(first) = chunks.next() else { return false };
    if !is_page_number_label(first) {
        return false;
    }
    let mut in_field = false;
    let mut has_page = false;
    for object in &paragraph.objects {
        if in_field {
            if !matches!(object, InlineObject::FieldEnd) {
                return false;
            }
            in_field = false;
        } else {
            match object {
                InlineObject::Field { locked: false, form, .. } if form.is_empty() && (is_page_field(object) || is_total_field(object)) => {
                    has_page |= is_page_field(object);
                }
                InlineObject::FieldStart { locked: false, .. } if is_page_field(object) || is_total_field(object) => {
                    has_page |= is_page_field(object);
                    in_field = true;
                }
                _ => return false,
            }
        }
        let Some(next) = chunks.next() else { return false };
        if in_field {
            if !next.trim().chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | ' ')) {
                return false;
            }
        } else if !is_page_number_label(next) {
            return false;
        }
    }
    has_page && !in_field && chunks.next().is_none()
}

pub(in crate::cmd::insert) fn page_number(s: &mut Session, args: &Value) -> CmdResult {
    let template = parse_template(args)?;
    let position = p::str(args, "position");
    if position == Some("current") {
        let base = s.typing_props();
        let mut pos = super::super::delete_selection(s)?;
        for seg in segments(template) {
            pos = match seg {
                Segment::Text(text) => s.doc.insert_text(&pos, text, &base)?,
                Segment::Page { bold } => {
                    let mut props = base.clone();
                    if bold {
                        props.bold = Some(true);
                    }
                    s.doc.insert_object(&pos, make_field("PAGE", "1"), &props)?
                }
                Segment::Total { bold } => {
                    let mut props = base.clone();
                    if bold {
                        props.bold = Some(true);
                    }
                    s.doc.insert_object(&pos, make_field("NUMPAGES", "1"), &props)?
                }
            };
        }
        s.sel = Selection::caret(pos);
        return crate::cmd::sel_result(s);
    }
    let alignment = match p::str(args, "align") {
        Some("left") => Align::Left,
        Some("right") => Align::Right,
        _ => Align::Center,
    };
    let header = position == Some("top");
    let style = if header { "Header" } else { "Footer" };
    let move_from = (args["move"].as_bool() == Some(true)).then(|| focus_slot(s));
    let slot = shown_or_create_hf_part(s, header);
    let story = StoryRef::part(slot);
    let placement = inspect(&s.doc, story);
    let mut applied = false;
    if !matches!(placement, Placement::Preserve) {
        let mut paragraph = design(style, alignment, template);
        let content = s.doc.story_mut(story)?;
        match placement {
            Placement::Change(i) => {
                if let Some(block) = content.get_mut(i)
                    && let Some(old) =
                        block.as_para().filter(|old| is_gallery(old, style, template) || (move_from.is_some() && is_standalone_page(old)))
                {
                    applied = true;
                    adopt_cache(&mut paragraph, old);
                    if paragraph != *old {
                        *block = para_block(paragraph);
                    }
                }
            }
            Placement::New => {
                if let [only] = content.as_slice()
                    && let Some(old) = only.as_para()
                {
                    let mut blank = Paragraph::new().styled(style);
                    blank.mark.clone_from(&old.mark);
                    if blank == *old {
                        paragraph.mark = blank.mark;
                        content.clear();
                    }
                }
                content.push(para_block(paragraph));
                applied = true;
            }
            Placement::Preserve => {}
        }
    }
    if !applied && move_from.is_some() {
        return Err(CmdError::Params("This page number is part of a complex header or footer. Edit the field in the document.".into()));
    }
    if applied && let Some(source_variant) = move_from {
        let opposite_style = if header { "Footer" } else { "Header" };
        let (section, slots) = section_hf_slots(s, args, !header)?;
        for (_, id) in slots.into_iter().filter(|(variant, _)| *variant == source_variant) {
            let story = StoryRef::part(id);
            let Some(content) = s.doc.story(story) else { continue };
            let is_generated = |block: &Arc<Block>| block.as_para().is_some_and(|p| is_gallery(p, opposite_style, template) || is_standalone_page(p));
            if !content.iter().any(is_generated) {
                continue;
            }
            if content.iter().all(is_generated) {
                remove_slot_hf(s, section, !header, source_variant, id)?;
            } else {
                s.doc.story_mut(story)?.retain(|block| !is_generated(block));
                if s.story() == story {
                    s.sel = Selection::caret(s.doc.end_of(story));
                }
            }
        }
    }
    Ok(json!({"story":slot}))
}

pub(in crate::cmd::insert) fn remove_page_number(s: &mut Session, args: &Value) -> CmdResult {
    for header in [true, false] {
        let (section, slots) = section_hf_slots(s, args, header)?;
        for (slot, id) in slots {
            let story = StoryRef::part(id);
            let Some(blocks) = s.doc.story(story) else { continue };
            let to_remove: Vec<usize> = blocks
                .iter()
                .enumerate()
                .filter_map(|(i, block)| block.as_para().filter(|p| p.objects.iter().any(is_page_field)).map(|_| i))
                .collect();
            if to_remove.is_empty() {
                continue;
            }
            if to_remove.len() == blocks.len() {
                remove_slot_hf(s, section, header, slot, id)?;
            } else {
                let content = s.doc.story_mut(story)?;
                for index in to_remove.into_iter().rev() {
                    content.remove(index);
                }
                if s.story() == story {
                    s.sel = Selection::caret(s.doc.end_of(story));
                }
            }
        }
    }
    crate::cmd::sel_result(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{para::ShapeKind, table::Table};

    #[test]
    fn page_scan_protects_fields_below_the_header_paragraph() {
        let mut doc = Document::new();
        let mut page = Paragraph::new();
        page.push_object(make_field("PaGe \\* MERGEFORMAT", "7"), &CharProps::default());
        let mut tree = para_block(page);
        for _ in 0..24 {
            let mut table = Table::new(1, 1, 100.);
            table.rows[0].cells[0].blocks = vec![tree];
            tree = Arc::new(Block::Grid(table));
        }
        let box_id = doc.add_part(PartKind::TextBox, vec![tree]);
        let mut anchor = Paragraph::new();
        anchor.push_object(
            InlineObject::Shape {
                kind: ShapeKind::TextBox,
                w: 50.,
                h: 50.,
                fill: None,
                stroke: None,
                stroke_width: 0.,
                float: Default::default(),
                story: Some(box_id),
                effects: Default::default(),
                freeform: None,
                extra: Default::default(),
            },
            &CharProps::default(),
        );
        let header = doc.add_part(PartKind::Header, vec![para_block(anchor)]);
        assert!(matches!(inspect(&doc, StoryRef::part(header)), Placement::Preserve));
    }
}
