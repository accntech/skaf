//! The editor represents a complete styled TOC following its heading as a
//! heading field with cached entry paragraphs. Other fields retain their ranges.
use skaf_docs_model::{Block, ContentControl, ControlKind, Document, InlineObject, Paragraph, StoryRef, para::OBJ};
use std::sync::Arc;

/// Metadata the writer supplies when the heading field owns the TOC.
pub(crate) fn gallery() -> ContentControl {
    ContentControl {
        kind: ControlKind::Gallery { list: false, gallery: "Table of Contents".into(), category: String::new(), unique: true },
        block: true,
        ..Default::default()
    }
}

fn synthesized_span(blocks: &[Arc<Block>]) -> bool {
    let [heading, first, ..] = blocks else { return false };
    let Some(heading) = heading.as_para() else { return false };
    let Some(first) = first.as_para() else { return false };
    let Some(last) = blocks.last().and_then(|block| block.as_para()) else { return false };
    heading.props.style.as_deref() == Some("TOCHeading")
        && heading.section.is_none()
        && !heading.objects.iter().any(|o| matches!(o, InlineObject::ControlStart { .. } | InlineObject::ControlEnd))
        && matches!(first.object_at(0), Some(InlineObject::FieldStart { instr, .. }) if instr.split_ascii_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case("TOC")))
        && last.text.ends_with(OBJ)
        && matches!(last.objects.last(), Some(InlineObject::FieldEnd))
        && blocks[1..].iter().all(|block| block.as_para().is_some_and(|p| entry_style(p) && p.section.is_none()))
        && blocks[1..]
            .iter()
            .filter_map(|block| block.as_para())
            .flat_map(|p| p.objects.iter())
            .filter(|object| {
                matches!(
                    object,
                    InlineObject::FieldStart { .. } | InlineObject::FieldEnd | InlineObject::ControlStart { .. } | InlineObject::ControlEnd
                )
            })
            .count()
            == 2
}

pub(super) fn absorbs_control(control: &ContentControl, blocks: &[Arc<Block>], has_section: bool, section_heading: bool) -> bool {
    if !matches!(&control.kind, ControlKind::Gallery { list: false, gallery, category, unique: true }
        if gallery.eq_ignore_ascii_case("Table of Contents") && category.is_empty())
        || !control.title.is_empty()
        || !control.tag.is_empty()
        || control.lock != skaf_docs_model::ControlLock::Unlocked
        || !control.placeholder.is_empty()
        || control.showing_placeholder
        || control.temporary
        || control.run_props.is_some()
        || !control.end_pr_xml.is_empty()
        || !control.extra.is_empty()
    {
        return false;
    }
    if !has_section {
        return synthesized_span(blocks);
    }
    // Word can place the section break immediately above the TOC in
    // the gallery. Keep that paragraph and let Update Table own the range.
    let [heading, first, .., last] = blocks else { return false };
    section_heading
        && heading.as_para().is_some_and(|p| p.text.is_empty() && p.objects.is_empty())
        && first.as_para().is_some_and(|p| entry_style(p) && is_toc_start(p))
        && last.as_para().is_some_and(|p| matches!(p.objects.last(), Some(InlineObject::FieldEnd)))
        && blocks[1..blocks.len() - 1].iter().all(|block| block.as_para().is_some_and(entry_style))
}

fn is_toc_start(paragraph: &Paragraph) -> bool {
    matches!(paragraph.object_at(0), Some(InlineObject::FieldStart { instr, .. }) if instr.split_ascii_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case("TOC")))
}

pub(crate) fn entry_style(p: &Paragraph) -> bool {
    matches!(p.props.style.as_deref(), Some("TOC1" | "TOC2" | "TOC3" | "TOC4" | "TOC5" | "TOC6" | "TOC7" | "TOC8" | "TOC9"))
}

pub(super) fn use_title_markers(doc: &mut Document) {
    let fields = doc.field_ranges(StoryRef::Body);
    for field in fields.into_iter().rev() {
        let mut code = field.instr.split_ascii_whitespace();
        if field.depth != 0
            || field.start.path.depth() != 0
            || field.end.path.depth() != 0
            || field.start.off != 0
            || code.next().is_none_or(|word| !word.eq_ignore_ascii_case("TOC"))
            || code.any(|word| word.eq_ignore_ascii_case("\\c"))
        {
            continue;
        }
        let first = field.start.path.last();
        let last = field.end.path.last();
        let Some(title) = first.checked_sub(1) else { continue };
        let Some(head) = doc.body.get(title).and_then(|block| block.as_para()) else { continue };
        if head.props.style.as_deref() != Some("TOCHeading")
            || head.section.is_some()
            || head.objects.iter().any(|object| {
                matches!(
                    object,
                    InlineObject::Field { .. } | InlineObject::FieldStart { .. } | InlineObject::ControlStart { .. } | InlineObject::ControlEnd
                )
            })
        {
            continue;
        }
        let Some(entries) = doc.body.get(first..=last) else { continue };
        if entries.iter().any(|block| block.as_para().is_none_or(|p| p.section.is_some() || !entry_style(p)))
            || doc.body.get(last + 1).and_then(|b| b.as_para()).is_some_and(entry_style)
        {
            continue;
        }
        let Some(tail) = doc.body[last].as_para() else { continue };
        if field.end.off.checked_add(OBJ.len_utf8()) != Some(tail.text.len()) {
            continue;
        }
        let Some(start) = doc.body[first].as_para() else { continue };
        let Some(InlineObject::FieldStart { dirty, .. }) = start.object_at(0) else { continue };
        let title_field =
            InlineObject::Field { instr: field.instr, result: String::new(), locked: field.locked, dirty: *dirty, code: false, form: String::new() };
        let props = start.props_of_char(0).clone();
        if let Block::Text(p) = Arc::make_mut(&mut doc.body[last]) {
            let _ = p.delete(field.markers.end.off, field.markers.end.off + OBJ.len_utf8());
        }
        if let Block::Text(p) = Arc::make_mut(&mut doc.body[first]) {
            let _ = p.delete(0, OBJ.len_utf8());
        }
        if let Block::Text(p) = Arc::make_mut(&mut doc.body[title]) {
            p.push_object(title_field, &props);
        }
    }
}

/// Rebuild the OOXML field around its cached entry paragraphs. Work on a
/// temporary array of references so untouched paragraphs remain shared.
pub(crate) fn use_entry_ranges(body: &skaf_docs_model::Blocks) -> Option<skaf_docs_model::Blocks> {
    let mut output = None;
    let mut ranges = None;
    let mut pos = 0;
    while pos + 1 < body.len() {
        let start = pos;
        pos += 1;
        let Some(head) = body[start].as_para() else { continue };
        let heading = head.props.style.as_deref() == Some("TOCHeading");
        let Some((at, InlineObject::Field { instr, result, locked, dirty, code, form })) = head.objects_with_offsets().find(|(_, object)| {
            matches!(
                object, InlineObject::Field { instr, .. }
                    if instr.split_ascii_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case("TOC"))
            )
        }) else {
            continue;
        };
        if *code || !result.is_empty() || !form.is_empty() {
            continue;
        }
        // Only object markers can follow the heading field. The field can
        // still own the entry paragraphs if a text box follows it.
        if !head.text.get(at + OBJ.len_utf8()..).is_some_and(|tail| tail.chars().all(|ch| ch == OBJ)) {
            continue;
        }
        let mut words = instr.split_ascii_whitespace();
        if words.next().is_none_or(|word| !word.eq_ignore_ascii_case("TOC")) || words.any(|word| word.eq_ignore_ascii_case("\\c")) {
            continue;
        }
        while let Some(p) = body.get(pos).and_then(|block| block.as_para()).filter(|p| entry_style(p) && p.section.is_none()) {
            if p.objects.iter().any(|object| {
                matches!(
                    object,
                    InlineObject::FieldStart { .. } | InlineObject::FieldEnd | InlineObject::ControlStart { .. } | InlineObject::ControlEnd
                )
            }) {
                break;
            }
            pos += 1;
        }
        if pos == start + 1 || body.get(pos).and_then(|block| block.as_para()).is_some_and(entry_style) {
            continue;
        }
        let props = head.props_of_char(at);
        let existing = head.objects_with_offsets().find_map(|(offset, object)| match object {
            InlineObject::ControlStart { control } if is_gallery(control) => Some(offset),
            _ => None,
        });
        let prior_end = existing.and_then(|offset| ranges.get_or_insert_with(|| gallery_ranges(body)).get(&(start, offset)).copied());
        let new_gallery = existing.is_none()
            && heading
            && head.section.is_none()
            && !head.objects.iter().any(|o| matches!(o, InlineObject::ControlStart { .. } | InlineObject::ControlEnd));
        let repair_existing = existing.is_some() && prior_end.is_none_or(|(block, _)| block < pos - 1);
        let open = InlineObject::FieldStart { instr: instr.clone(), locked: *locked, dirty: *dirty };
        let draft = output.get_or_insert_with(|| body.clone());
        let mut field_offset = at;
        if repair_existing
            && let Some((block, offset)) = prior_end
            && let Block::Text(p) = Arc::make_mut(&mut draft[block])
        {
            let _ = p.delete(offset, offset + OBJ.len_utf8());
            if block == start && offset < field_offset {
                field_offset -= OBJ.len_utf8();
            }
        }
        if let Block::Text(head) = Arc::make_mut(&mut draft[start]) {
            let _ = head.delete(field_offset, field_offset + OBJ.len_utf8());
            if new_gallery {
                let _ = head.insert_object(0, InlineObject::ControlStart { control: Box::new(gallery()) }, &Default::default());
            }
        }
        if let Block::Text(first) = Arc::make_mut(&mut draft[start + 1]) {
            let _ = first.insert_object(0, open, props);
        }
        if let Block::Text(last) = Arc::make_mut(&mut draft[pos - 1]) {
            last.push_object(InlineObject::FieldEnd, &Default::default());
            if new_gallery || repair_existing {
                last.push_object(InlineObject::ControlEnd, &Default::default());
            }
        }
    }
    output
}

fn is_gallery(control: &ContentControl) -> bool {
    control.block && matches!(&control.kind, ControlKind::Gallery { gallery, .. } if gallery.eq_ignore_ascii_case("Table of Contents"))
}

type Offset = (usize, usize);

fn gallery_ranges(body: &skaf_docs_model::Blocks) -> std::collections::HashMap<Offset, Offset> {
    use skaf_docs_model::control::{control_events, pair_events};
    let markers = control_events(body);
    pair_events(&markers)
        .0
        .into_iter()
        .filter_map(|(open, end, _)| {
            let (opening, closing) = (markers[open], markers[end]);
            let control = opening.control()?;
            let from = opening.text_address()?;
            let to = closing.text_address()?;
            is_gallery(control).then_some((from, to))
        })
        .collect()
}
