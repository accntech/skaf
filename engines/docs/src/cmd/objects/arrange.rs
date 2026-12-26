//! Resolve drag, copy and resize commands against the document's laid-out pages.
use super::availability::movable_story;
use super::select::{edit_float, edit_obj, min_size, obj_size, select_object, selected_or_text_box};
use super::{CmdError, CmdResult, Float, InlineObject, Pos, Selection, Session, StoryRef, Value, Wrap, json, p};
use skaf_docs_layout::{DocLayout, Placed, ViewMode};
use skaf_docs_model::{
    CharProps, Document, Path,
    para::{Anchor, OBJ},
};

pub(super) const MAX_OFFSET: f32 = 4000.0;
const MARKER_LEN: usize = OBJ.len_utf8();
const NO_OBJECT: &str = "Select a picture or a shape to arrange it.";
const NO_PLACEMENT: &str = "Wait for layout to place this object.";
const MOVE_STORY: &str = "Move objects in the main text, a header or a footer.";

fn disabled(message: &str) -> CmdError {
    CmdError::Disabled(message.into())
}

fn params(message: &str) -> CmdError {
    CmdError::Params(message.into())
}

fn failed(message: &str) -> CmdError {
    CmdError::Failed(message.into())
}

fn marker_end(mark: &Pos) -> Pos {
    Pos { off: mark.off.saturating_add(MARKER_LEN), ..mark.clone() }
}

fn object_at<'a>(doc: &'a Document, position: &Pos) -> Option<&'a InlineObject> {
    doc.para_at(position)?.object_at(position.off)
}

fn select_at(editor: &mut Session, position: Pos) -> CmdResult {
    select_object(editor, &position);
    Ok(json!({
        "object": object_at(&editor.doc, &position),
        "pos": crate::cmd::pos_json(&position)
    }))
}

fn read_text_target(args: &Value, item: &InlineObject) -> Result<Option<Pos>, CmdError> {
    let Some(value) = args.get("to").filter(|value| !value.is_null()) else { return Ok(None) };
    if item.is_floating() {
        return Err(params("Use `x` and `y` for floating objects. Only inline objects accept `to`."));
    }
    crate::cmd::parse_pos(value).map(Some).ok_or_else(|| params("bad `to`"))
}

fn top_level(editor: &Session, origin: &Pos) -> Result<(), CmdError> {
    if origin.path.depth() == 0 && movable_story(editor, origin.story) { Ok(()) } else { Err(disabled(MOVE_STORY)) }
}

fn text_landing(editor: &Session, origin: &Pos, target: &Pos) -> Result<Pos, CmdError> {
    top_level(editor, origin)?;
    if target.story == origin.story && editor.doc.para_at(target).is_some() {
        Ok(editor.doc.clamp(target))
    } else {
        Err(params("Choose a `to` position in the same text story."))
    }
}

/// Reinsert a marker after accounting for the byte span taken out at its source.
fn move_marker(doc: &mut Document, start: &Pos, mut target: Pos, keep_props: bool) -> Result<Pos, CmdError> {
    let paragraph = doc.para_at(start).ok_or_else(|| failed("object vanished"))?;
    let object = paragraph.object_at(start.off).ok_or_else(|| failed("object vanished"))?.clone();
    let format = if keep_props { paragraph.props_of_char(start.off).clone() } else { CharProps::default() };
    doc.delete_range(start, &marker_end(start))?;
    if target.story == start.story && target.path == start.path && target.off > start.off {
        target.off = target.off.saturating_sub(MARKER_LEN);
    }
    let target = doc.clamp(&target);
    doc.insert_object(&target, object, &format)?;
    Ok(target)
}

fn resize(editor: &mut Session, marker: &Pos, item: &InlineObject, args: &Value) -> Result<(f32, f32), CmdError> {
    let (before_w, before_h) = obj_size(item);
    let width = p::f32(args, "width");
    let height = p::f32(args, "height");
    let floor = min_size(item);
    let wanted = (width.map_or(before_w, |value| value.clamp(floor, MAX_OFFSET)), height.map_or(before_h, |value| value.clamp(floor, MAX_OFFSET)));
    let shares = item
        .frame()
        .is_some_and(|(_, _, placement)| (width.is_some() && placement.rel_w.is_some()) || (height.is_some() && placement.rel_h.is_some()));
    if wanted != (before_w, before_h) || shares {
        edit_obj(editor, marker, |object| {
            object.set_size(wanted.0, wanted.1);
            if let Some(placement) = object.float_mut() {
                if width.is_some() {
                    placement.rel_w = None;
                }
                if height.is_some() {
                    placement.rel_h = None;
                }
            }
        })?;
    }
    Ok(wanted)
}

pub(super) fn bounds(editor: &mut Session, args: &Value) -> CmdResult {
    if let Some(result) = crate::cmd::canvas::member_bounds(editor, args) {
        return result;
    }
    let (source, object) = selected_or_text_box(editor).ok_or_else(|| disabled(NO_OBJECT))?;
    let coordinates = match (p::f32(args, "x"), p::f32(args, "y")) {
        (Some(x), Some(y)) => Some((x, y)),
        (None, None) => None,
        _ => return Err(params("`x` and `y` go together")),
    };
    let text = read_text_target(args, &object)?;
    if coordinates.is_some() && text.is_some() {
        return Err(params("Specify one destination using either `to` or the `x` and `y` pair."));
    }
    let size = resize(editor, &source, &object, args)?;
    let result = if let Some((x, y)) = coordinates {
        move_object(editor, source, p::u64(args, "page"), x, y, size)?
    } else if let Some(text) = text {
        let target = text_landing(editor, &source, &text)?;
        if target == source || target == marker_end(&source) { source } else { move_marker(&mut editor.doc, &source, target, true)? }
    } else {
        source
    };
    select_at(editor, result)
}

pub(super) fn copy_to(editor: &mut Session, args: &Value) -> CmdResult {
    let (mark, item) = selected_or_text_box(editor).ok_or_else(|| disabled(NO_OBJECT))?;
    let follow = marker_end(&mark);
    let coordinates = (p::f32(args, "x"), p::f32(args, "y"));
    let text = read_text_target(args, &item)?;
    let target = if let Some(ref text) = text {
        if coordinates.0.is_some() || coordinates.1.is_some() {
            return Err(params("Specify one destination using either `to` or the `x` and `y` pair."));
        }
        text_landing(editor, &mark, text)?
    } else {
        if coordinates.0.is_none() || coordinates.1.is_none() {
            return Err(params("Provide both coordinates, `x` and `y`."));
        }
        follow.clone()
    };
    let fragment = editor.doc.copy_range(&mark, &follow);
    editor.sel = Selection::caret(target.clone());
    crate::cmd::paste::insert(editor, fragment)?;
    if text.is_some() {
        let placed = editor.doc.clamp(&target);
        select_at(editor, placed)
    } else {
        // Copying does not update the clipboard. Invalidate geometry before
        // placing the fresh object because its anchor has just moved.
        editor.touch();
        select_object(editor, &target);
        bounds(editor, args)
    }
}

struct DropPoint {
    page: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl DropPoint {
    fn place(&self, editor: &mut Session, position: &Pos) -> Result<Pos, CmdError> {
        top_level(editor, position)?;
        let layout = editor.layout();
        let page = layout.pages.get(self.page).ok_or_else(|| params(&format!("no page {}", self.page)))?;
        // Keep at least one corner on the page.
        let x = self.x.max(12.0 - self.w).min(page.w - 12.0);
        let y = self.y.max(12.0 - self.h).min(page.h.min(MAX_OFFSET) - 12.0);
        let story = position.story;
        let (anchor, fixed) = if let Some(path) = anchor_paragraph(&editor.doc, &layout, self.page, (x + self.w * 0.5, y), story) {
            (Pos::new(story, path, 0), false)
        } else {
            (nearest_line(&layout, self.page, y, story).ok_or_else(|| params("Choose a page that has text to anchor this object."))?, true)
        };
        let same_paragraph = position.path == anchor.path && position.story == anchor.story;
        let keep_marker = same_paragraph && !fixed && layout.object(position, self.page).is_some_and(|hit| hit.page == self.page);
        let result = if keep_marker { position.clone() } else { move_marker(&mut editor.doc, position, anchor, false)? };
        edit_float(editor, &result, |placement| {
            if placement.wrap == Wrap::Inline {
                placement.wrap = Wrap::Square;
            }
            if placement.page > 0 {
                placement.page = u32::try_from(self.page).map_or(placement.page, |index| index.saturating_add(1));
            }
            placement.h_rel = Anchor::Page;
            placement.v_rel = Anchor::Page;
            placement.h_align = None;
            placement.v_align = None;
            placement.x = x.clamp(-MAX_OFFSET, MAX_OFFSET);
            placement.y = y.clamp(-MAX_OFFSET, MAX_OFFSET);
        })?;
        if fixed || story != StoryRef::Body {
            return Ok(result);
        }
        // Reflow with the object already on the page before resolving its
        // paragraph's coordinate system. This accounts for wrap exclusions.
        editor.touch();
        let origin = editor.layout().object(&result, self.page).ok_or_else(|| failed(NO_PLACEMENT))?.origin;
        edit_float(editor, &result, |placement| {
            placement.page = 0;
            placement.h_rel = Anchor::Column;
            placement.v_rel = Anchor::Paragraph;
            placement.x = (x - origin.x).clamp(-MAX_OFFSET, MAX_OFFSET);
            placement.y = (y - origin.y).clamp(-MAX_OFFSET, MAX_OFFSET);
        })?;
        if let Some(offset) = shifted_float_offset(editor, &result, self.page, y, origin.y) {
            edit_float(editor, &result, |placement| placement.y = offset.clamp(-MAX_OFFSET, MAX_OFFSET))?;
        }
        Ok(result)
    }
}

pub(super) fn move_object(editor: &mut Session, mut pos: Pos, page: Option<u64>, x: f32, y: f32, (w, h): (f32, f32)) -> Result<Pos, CmdError> {
    let current = editor.layout().object(&pos, editor.page_hint).ok_or_else(|| failed(NO_PLACEMENT))?.page;
    let page = page.map_or(current, |page| usize::try_from(page).unwrap_or(usize::MAX));
    let drop = DropPoint { page, x, y, w, h };
    // Reanchoring can move the previous page's body back onto that page.
    // A cross-page drop gets two retries with the new line geometry.
    for _ in 0..if page == current { 1 } else { 3 } {
        pos = drop.place(editor, &pos)?;
        editor.touch();
        if editor.layout().object(&pos, page).is_some_and(|hit| hit.page == page) {
            break;
        }
    }
    Ok(pos)
}

pub(crate) fn shifted_float_offset(editor: &mut Session, pos: &Pos, page: usize, target_y: f32, origin_y: f32) -> Option<f32> {
    let delta = target_y - origin_y;
    let flowing = editor.view.read_mode || matches!(editor.view.mode, ViewMode::Print | ViewMode::Read);
    if delta >= 0.0 || pos.story != StoryRef::Body || pos.path.depth() != 0 || !flowing {
        return None;
    }
    editor.touch();
    let hit = editor.layout().object(pos, page)?;
    let pushed = hit.origin.y > origin_y + 0.01;
    let preserved = (hit.rect.y - hit.origin.y - delta).abs() < 0.01;
    (hit.page == page && pushed && preserved).then_some(target_y - hit.origin.y)
}

pub(super) fn unalign(editor: &mut Session) -> Result<(), CmdError> {
    let (pos, item) = selected_or_text_box(editor).ok_or_else(|| disabled(NO_OBJECT))?;
    let Some((_, _, placement)) = item.frame() else { return Ok(()) };
    let axes = (placement.h_align.is_some(), placement.v_align.is_some());
    if axes == (false, false) {
        return Ok(());
    }
    let hit = editor.layout().object(&pos, editor.page_hint).ok_or_else(|| failed(NO_PLACEMENT))?;
    edit_float(editor, &pos, |float| {
        if axes.0 {
            let origin = if float.h_rel == Anchor::Page {
                0.0
            } else {
                float.h_rel = Anchor::Column;
                hit.origin.x
            };
            float.x = (hit.rect.x - origin).clamp(-MAX_OFFSET, MAX_OFFSET);
            float.h_align = None;
        }
        if axes.1 {
            let origin = if float.v_rel == Anchor::Page {
                0.0
            } else {
                float.v_rel = Anchor::Paragraph;
                hit.origin.y
            };
            float.y = (hit.rect.y - origin).clamp(-MAX_OFFSET, MAX_OFFSET);
            float.v_align = None;
        }
    })?;
    if axes.1
        && placement.v_rel != Anchor::Page
        && let Some(delta) = shifted_float_offset(editor, &pos, hit.page, hit.rect.y, hit.origin.y)
    {
        edit_float(editor, &pos, |float| float.y = delta.clamp(-MAX_OFFSET, MAX_OFFSET))?;
    }
    Ok(())
}

pub fn moves_with_text(placement: &Float) -> bool {
    const PAGE_ANCHORS: [Anchor; 6] =
        [Anchor::Page, Anchor::Margin, Anchor::TopMargin, Anchor::BottomMargin, Anchor::InsideMargin, Anchor::OutsideMargin];
    !PAGE_ANCHORS.contains(&placement.v_rel)
}

pub(super) fn move_with_text(editor: &mut Session, follow: bool) -> CmdResult {
    let (pos, item) = selected_or_text_box(editor).ok_or_else(|| disabled(NO_OBJECT))?;
    match item.frame() {
        None => return Err(disabled("Select a floating picture or shape before arranging it.")),
        Some((_, _, placement)) if moves_with_text(placement) == follow => return Ok(json!({"object":item})),
        _ => {}
    }
    let hit = editor.layout().object(&pos, editor.page_hint).ok_or_else(|| failed(NO_PLACEMENT))?;
    let top = hit.rect.y;
    let origin = hit.origin.y;
    let page = hit.page;
    let (anchor, y) = match follow {
        true => (Anchor::Paragraph, top - origin),
        false => (Anchor::Page, top),
    };
    let placed = edit_float(editor, &pos, |f| {
        f.v_align = None;
        f.v_rel = anchor;
        f.y = y.clamp(-MAX_OFFSET, MAX_OFFSET);
    })?;
    let correction = follow.then(|| shifted_float_offset(editor, &pos, page, top, origin)).flatten();
    let object = match correction {
        None => placed,
        Some(offset) => edit_float(editor, &pos, |f| f.y = offset.clamp(-MAX_OFFSET, MAX_OFFSET))?,
    };
    Ok(json!({"object":object}))
}

#[derive(Default)]
struct AnchorChoice<'a> {
    first: Option<&'a Path>,
    above: Option<&'a Path>,
}

impl<'a> AnchorChoice<'a> {
    fn observe(&mut self, path: &'a Path, above: bool) {
        self.first.get_or_insert(path);
        if above {
            self.above = Some(path);
        }
    }

    fn pick(self) -> Option<&'a Path> {
        self.above.or(self.first)
    }
}

/// Find the paragraph beginning under the drop point. Continued lines
/// don't establish an anchor in the current column.
pub(crate) fn anchor_paragraph(doc: &Document, layout: &DocLayout, page: usize, (x, y): (f32, f32), story: StoryRef) -> Option<Path> {
    let page = layout.pages.get(page)?;
    let mut columns = if story == StoryRef::Body {
        doc.sections().get(page.section).map(|(_, section)| section.column_boxes()).unwrap_or_default()
    } else {
        Vec::new()
    };
    columns.retain(|&(left, width)| (page.body.x + left).is_finite() && (page.body.x + left + width).is_finite());
    columns.sort_by(|a, b| a.0.total_cmp(&b.0));
    let column_of = |position: f32| columns.partition_point(|&(left, _)| page.body.x + left <= position + 0.5).saturating_sub(1);
    let wanted = column_of(x);
    let mut broad = AnchorChoice::default();
    let mut within = AnchorChoice::default();
    let slabs: &[&[Placed]] = match story {
        StoryRef::Body => &[&page.items],
        StoryRef(Some(_)) => &[&page.header, &page.footer],
    };
    for item in slabs.iter().flat_map(|slice| slice.iter()) {
        if let Placed::Lines { story: owner, path, l0: 0, x, y: top, .. } = item
            && *owner == story
            && path.depth() == 0
        {
            let above = *top <= y + 0.5;
            broad.observe(path, above);
            if column_of(*x) == wanted {
                within.observe(path, above);
            }
        }
    }
    within.pick().or_else(|| broad.pick()).cloned()
}

pub(crate) fn nearest_line(layout: &DocLayout, page: usize, y: f32, story: StoryRef) -> Option<Pos> {
    let items = skaf_docs_layout::hit::page_lines(layout.pages.get(page)?, story);
    let distance = |line: &skaf_docs_layout::hit::LineHit| {
        if y < line.top { line.top - y } else { (y - line.bottom).max(0.0) }
    };
    let picked = items.iter().filter(|hit| hit.source.path.depth() == 0).min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    Some(Pos::new(story, picked.source.path.clone(), picked.source.para.lines.get(picked.source.li)?.start))
}

/// Frame and text area in the object's anchor section.
fn object_and_text_dimensions(editor: &Session) -> ((f32, f32), (f32, f32)) {
    if let Some((marker, object)) = selected_or_text_box(editor) {
        let breaks =
            editor.doc.body.iter().enumerate().filter_map(|(index, block)| block.as_para()?.section.as_deref().map(|section| (index, section)));
        let last = &editor.doc.last_section;
        let section = match marker.story {
            StoryRef::Body => {
                let block = marker.path.0.first().copied().unwrap_or(0) as usize;
                if block >= editor.doc.body.len() {
                    breaks.map(|(_, section)| section).next().or(Some(last))
                } else {
                    breaks.filter(|(end, _)| *end >= block).map(|(_, section)| section).next().or(Some(last))
                }
            }
            StoryRef(Some(part)) => {
                let index = crate::cmd::page::section_of_part(editor, part);
                breaks.map(|(_, section)| section).chain(std::iter::once(last)).nth(index)
            }
        };
        if let Some(section) = section {
            return (obj_size(&object), (section.text_width(), section.text_height()));
        }
        let section = crate::cmd::page::sect(editor);
        return (obj_size(&object), (section.text_width(), section.text_height()));
    }
    let section = crate::cmd::page::sect(editor);
    ((72., 72.), (section.text_width(), section.text_height()))
}

pub(super) fn position_on_page(editor: &mut Session, args: &Value) -> CmdResult {
    let preset = p::str(args, "preset").unwrap_or("middleCenter");
    let ((width, height), (available_width, available_height)) = object_and_text_dimensions(editor);
    let horizontal_space = available_width - width;
    let vertical_space = available_height - height;
    let (x, y) = (
        p::f32(args, "x").unwrap_or_else(|| {
            if preset.ends_with("Left") {
                0.
            } else if preset.ends_with("Right") {
                horizontal_space
            } else {
                horizontal_space / 2.
            }
        }),
        p::f32(args, "y").unwrap_or_else(|| {
            if preset.starts_with("top") {
                0.
            } else if preset.starts_with("bottom") {
                vertical_space
            } else {
                vertical_space / 2.
            }
        }),
    );
    super::select::with_float(editor, |position| {
        if position.wrap == Wrap::Inline {
            position.wrap = Wrap::Square;
        }
        (position.x, position.y) = (x, y);
        (position.h_rel, position.v_rel) = (Anchor::Margin, Anchor::Margin);
        (position.h_align, position.v_align) = (None, None);
    })
}

pub(super) fn align_on_page(editor: &mut Session, args: &Value) -> CmdResult {
    let ((width, _), (available_width, _)) = object_and_text_dimensions(editor);
    let x = match p::str(args, "value").unwrap_or("center") {
        "left" => 0.,
        "right" => available_width - width,
        _ => (available_width - width) / 2.,
    };
    super::select::with_float(editor, |position| {
        if position.wrap == Wrap::Inline {
            position.wrap = Wrap::Square;
        }
        position.h_rel = Anchor::Margin;
        position.h_align = None;
        position.x = x;
    })
}
