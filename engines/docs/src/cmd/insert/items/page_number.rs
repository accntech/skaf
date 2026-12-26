use super::super::{TabAlign, TabStop};
use super::{add_field, make_field};
use crate::cmd::insert::header_footer::shown_or_create_hf_part;
use crate::{CmdResult, Session, p};
use serde_json::{Value, json};
use skaf_docs_model::{
    Block, Document, InlineObject, Paragraph, PartKind, StoryRef, para_block,
    props::{Align, CharProps},
    table::{Cell, Row},
};
use std::{collections::HashSet, slice, sync::Arc};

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
                            let field = match object {
                                InlineObject::Field { instr, .. } | InlineObject::FieldStart { instr, .. } => {
                                    instr.split_whitespace().next().is_some_and(|code| code.eq_ignore_ascii_case("PAGE"))
                                }
                                _ => false,
                            };
                            if field {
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

fn design(style: &str, align: Align, total: bool) -> Paragraph {
    let mut result = Paragraph::new().styled(style);
    result.props.align = Some(align);
    result.props.tabs = Some(vec![TabStop::new(0., TabAlign::Clear, Default::default())]);
    let normal = CharProps::default();
    let number = CharProps { bold: total.then_some(true), ..Default::default() };
    if total {
        result.push_text("Page ", &normal);
    }
    result.push_object(make_field("PAGE", "1"), &number);
    if total {
        result.push_text(" of ", &normal);
        result.push_object(make_field("NUMPAGES", "1"), &number);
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

fn is_gallery(current: &Paragraph, style: &str) -> bool {
    let Some(align @ (Align::Left | Align::Center | Align::Right)) = current.props.align else { return false };
    if !(1..=2).contains(&current.objects.len()) {
        return false;
    }
    let mut reference = design(style, align, current.objects.len() == 2);
    adopt_cache(&mut reference, current);
    reference == *current
}

pub(in crate::cmd::insert) fn page_number(s: &mut Session, args: &Value) -> CmdResult {
    let position = p::str(args, "position");
    if position == Some("current") {
        let props = s.typing_props();
        add_field(s, make_field("PAGE", "1"), &props)?;
        return crate::cmd::sel_result(s);
    }
    let alignment = match p::str(args, "align") {
        Some("left") => Align::Left,
        Some("right") => Align::Right,
        _ => Align::Center,
    };
    let header = position == Some("top");
    let style = if header { "Header" } else { "Footer" };
    let slot = shown_or_create_hf_part(s, header);
    let story = StoryRef::part(slot);
    let placement = inspect(&s.doc, story);
    if !matches!(placement, Placement::Preserve) {
        let mut paragraph = design(style, alignment, p::str(args, "format").is_some_and(|name| name.contains("of")));
        let content = s.doc.story_mut(story)?;
        match placement {
            Placement::Change(i) => {
                if let Some(block) = content.get_mut(i)
                    && let Some(old) = block.as_para().filter(|old| is_gallery(old, style))
                {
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
            }
            Placement::Preserve => {}
        }
    }
    Ok(json!({"story":slot}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{para::ShapeKind, table::Table};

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
