//! Group drawings around their placed bounds. Ungrouping resolves each member
//! back to paper coordinates before updating the document.
use super::arrange::{MAX_OFFSET, move_object, unalign};
use super::availability::{FROZEN, INK_GROUP, holds_ink, movable_story};
use super::select::{min_size, object_ref, object_selection, picked_objects, select_object, selected, shown_members};
use super::{CmdError, CmdResult, Float, InlineObject, Pos, Session, Spin, StoryRef, Value, Wrap, json, sel_result};
use skaf_docs_geom::Rect;
use skaf_docs_model::{
    CharProps,
    para::{GroupChild, MAX_GROUP_CHILDREN, OBJ, RelSize},
};

const MARKER_LEN: usize = OBJ.len_utf8();

pub(super) fn add_object(editor: &mut Session, args: &Value) -> CmdResult {
    let items = args.get("objects").and_then(Value::as_array).into_iter().flatten().take(1000).chain(args.get("pos")).chain(args.get("index"));
    let mut items = items.peekable();
    if items.peek().is_none() {
        return Err(CmdError::Params("Identify the target with `pos`, `index` or `objects`.".into()));
    }
    for reference in items {
        let marker = object_ref(editor, reference)?;
        if let Some((first, _)) = object_selection(editor) {
            if first == marker {
                continue;
            }
            match editor.also_selected.iter().position(|old| *old == marker) {
                Some(index) => {
                    editor.also_selected.remove(index);
                }
                None => editor.also_selected.push(marker),
            }
        } else {
            editor.also_selected.clear();
            select_object(editor, &marker);
        }
    }
    let picked: Vec<_> = picked_objects(editor).iter().map(crate::cmd::pos_json).collect();
    Ok(json!({ "selected": picked }))
}

fn marker_end(position: &Pos) -> Pos {
    Pos { off: position.off.saturating_add(MARKER_LEN), ..position.clone() }
}

fn object_at<'a>(editor: &'a Session, marker: &Pos) -> Result<&'a InlineObject, CmdError> {
    editor
        .doc
        .para_at(marker)
        .and_then(|para| para.object_at(marker.off))
        .ok_or_else(|| CmdError::Failed("The requested object has been removed.".into()))
}

struct Member<'a> {
    rect: Rect,
    spin: Spin,
    object: &'a InlineObject,
}

impl<'a> Member<'a> {
    fn from_shown(([x, y, w, h], spin, object): ([f32; 4], Spin, &'a InlineObject)) -> Self {
        Self { rect: Rect::new(x, y, w, h), spin, object }
    }

    fn as_child(&self, x: f32, y: f32) -> GroupChild {
        let mut object = self.object.clone();
        object.set_size(self.rect.w, self.rect.h);
        if let Some(placement) = object.float_mut() {
            let alt = std::mem::take(&mut placement.alt);
            *placement = Float { alt, ..Float::default() };
            placement.set_spin(self.spin);
        }
        GroupChild { x: self.rect.x - x, y: self.rect.y - y, obj: object }
    }
}

fn max_group_size() -> CmdError {
    CmdError::Disabled(format!("too many objects to group (at most {MAX_GROUP_CHILDREN})"))
}

pub(super) fn group(editor: &mut Session, _: &Value) -> CmdResult {
    let mut picked = picked_objects(editor);
    if picked.len() < 2 {
        return Err(CmdError::Disabled("Select at least two pictures or shapes.".into()));
    }
    picked.sort_unstable();
    let first = &picked[0];
    let story = first.story;
    if picked.iter().any(|marker| marker.story != story) {
        return Err(CmdError::Disabled("Select objects that share the same body, header or footer.".into()));
    }
    if !movable_story(editor, story) || picked.iter().any(|marker| marker.path.depth() > 0) {
        return Err(CmdError::Disabled("Select items outside tables in the document body, a header or a footer.".into()));
    }
    let layout = editor.layout();
    let mut members = Vec::new();
    let mut page = None;
    for marker in &picked {
        let item = object_at(editor, marker)?;
        if matches!(item, InlineObject::Graphic { .. }) {
            return Err(CmdError::Disabled(FROZEN.into()));
        }
        if item.is_canvas() {
            return Err(CmdError::Disabled("Group the shapes outside the drawing canvas.".into()));
        }
        if !item.is_floating() {
            return Err(CmdError::Disabled("Set floating text wrapping before grouping inline objects.".into()));
        }
        let hit =
            layout.object(marker, editor.page_hint).ok_or_else(|| CmdError::Failed("The object has no position in the current layout.".into()))?;
        if page.replace(hit.page).is_some_and(|previous| previous != hit.page) {
            return Err(CmdError::Disabled("Group objects on the same page.".into()));
        }
        if let InlineObject::Group { children, .. } = item {
            if children.len() > MAX_GROUP_CHILDREN.saturating_sub(members.len()) {
                return Err(max_group_size());
            }
            let Rect { x, y, w, h } = hit.rect;
            members.extend(shown_members(item, [x, y, w, h]).into_iter().map(Member::from_shown));
        } else if members.len() < MAX_GROUP_CHILDREN {
            members.push(Member { rect: hit.rect, spin: hit.spin, object: item });
        } else {
            return Err(max_group_size());
        }
    }
    let mut boxes = members.iter().map(|member| member.spin.bounds(member.rect));
    let first_box = boxes.next().ok_or_else(|| CmdError::Failed("Select items you can group.".into()))?;
    let (left, top, right, bottom) = boxes.fold((first_box.x, first_box.y, first_box.right(), first_box.bottom()), |(l, t, r, b), rect| {
        (l.min(rect.x), t.min(rect.y), r.max(rect.right()), b.max(rect.bottom()))
    });
    let width = (right - left).clamp(1.0, MAX_OFFSET);
    let height = (bottom - top).clamp(1.0, MAX_OFFSET);
    let children = members.iter().map(|member| member.as_child(left, top)).collect();
    let mut float = object_at(editor, first)?.frame().map(|(_, _, float)| float.clone()).unwrap_or_default();
    float.alt = Default::default();
    float.rel_w = None;
    float.rel_h = None;
    float.set_spin(Spin::default());
    let object = InlineObject::Group { w: width, h: height, float, ch_w: width, ch_h: height, children, canvas: None };
    for marker in picked.iter().rev() {
        editor.doc.delete_range(marker, &marker_end(marker))?;
    }
    let marker = editor.doc.clamp(first);
    editor.doc.insert_object(&marker, object, &CharProps::default())?;
    editor.touch();
    let final_marker = move_object(editor, marker, page.map(|page| page as u64), left, top, (width, height))?;
    editor.also_selected.clear();
    select_object(editor, &final_marker);
    Ok(json!({
        "object": editor.doc.para_at(&final_marker).and_then(|para| para.object_at(final_marker.off)),
        "pos": crate::cmd::pos_json(&final_marker)
    }))
}

struct GroupSizing {
    width: f32,
    height: f32,
    horizontal: Option<(RelSize, f32)>,
    vertical: Option<(RelSize, f32)>,
}

impl GroupSizing {
    fn calculate(editor: &mut Session, marker: &Pos, inline: bool, (width, height): (f32, f32), placement: &Float) -> Self {
        let natural = Self { width, height, horizontal: None, vertical: None };
        if inline || (placement.rel_w.is_none() && placement.rel_h.is_none()) {
            return natural;
        }
        let layout = editor.layout();
        let Some(hit) = layout.object(marker, editor.page_hint) else { return natural };
        let Some(page) = layout.pages.get(hit.page) else { return natural };
        let section = if let (StoryRef::Body, Some(block)) = (marker.story, marker.path.0.first()) {
            editor.doc.sections().iter().position(|(end, _)| *block as usize <= *end)
        } else {
            None
        };
        let options = editor.view_layout_options();
        let scale = |share: RelSize, width| {
            let base = skaf_docs_layout::share_base_on(&editor.doc, page, section, &options, share.from, width);
            (share, base)
        };
        Self {
            width: hit.rect.w,
            height: hit.rect.h,
            horizontal: placement.rel_w.map(|share| scale(share, true)),
            vertical: placement.rel_h.map(|share| scale(share, false)),
        }
    }

    fn share(length: f32, base: Option<(RelSize, f32)>) -> Option<RelSize> {
        let (source, base) = base?;
        (length > MAX_OFFSET && base > 0.0)
            .then(|| RelSize::new((source).from, (f64::from(length) / f64::from(base) * 100_000.0).round().clamp(1.0, f64::from(u32::MAX)) as u32))
    }
}

pub(super) fn ungroup(editor: &mut Session, _: &Value) -> CmdResult {
    let (position, object) = selected(editor).ok_or_else(|| CmdError::Disabled("Select a grouped object first.".into()))?;
    let InlineObject::Group { w, h, float, .. } = &object else { return Err(CmdError::Disabled("Select a grouped object first.".into())) };
    if holds_ink(&object) {
        return Err(CmdError::Disabled(INK_GROUP.into()));
    }
    let inline = float.wrap == Wrap::Inline;
    let marker = if inline {
        if position.path.depth() > 0 || !movable_story(editor, position.story) {
            return Err(CmdError::Disabled("Ungroup inline objects in the document body, a header or a footer.".into()));
        }
        let hit = editor
            .layout()
            .object(&position, editor.page_hint)
            .ok_or_else(|| CmdError::Failed("The object has no position in the current layout.".into()))?;
        move_object(editor, position, Some(hit.page as u64), hit.rect.x, hit.rect.y, (*w, *h))?
    } else {
        unalign(editor)?;
        position
    };
    let (width, height, float) =
        object_at(editor, &marker)?.frame().ok_or_else(|| CmdError::Failed("The requested object has been removed.".into()))?;
    let placement = float.clone();
    let sizing = GroupSizing::calculate(editor, &marker, inline, (width, height), &placement);
    let members = shown_members(object_at(editor, &marker)?, [0.0, 0.0, sizing.width, sizing.height]);
    if members.is_empty() {
        return Err(CmdError::Failed("The selected group contains no objects.".into()));
    }
    let objects: Vec<_> = members
        .into_iter()
        .map(|([x, y, width, height], spin, child)| {
            let mut child = child.clone();
            let minimum = min_size(&child);
            let (w, h) = (width.max(minimum), height.max(minimum));
            child.set_size(w, h);
            if let Some(float) = child.float_mut() {
                *float = Float {
                    x: (placement.x + x - (w - width) * 0.5).clamp(-MAX_OFFSET, MAX_OFFSET),
                    y: (placement.y + y - (h - height) * 0.5).clamp(-MAX_OFFSET, MAX_OFFSET),
                    rel_w: GroupSizing::share(w, sizing.horizontal),
                    rel_h: GroupSizing::share(h, sizing.vertical),
                    alt: std::mem::take(&mut float.alt),
                    ..placement.clone()
                };
                float.set_spin(spin);
            }
            child
        })
        .collect();
    editor.doc.delete_range(&marker, &marker_end(&marker))?;
    let first = editor.doc.clamp(&marker);
    let mut next = first.clone();
    let mut remaining = Vec::with_capacity(objects.len().saturating_sub(1));
    for (index, child) in objects.into_iter().enumerate() {
        if index > 0 {
            remaining.push(next.clone());
        }
        next = editor.doc.insert_object(&next, child, &CharProps::default())?;
    }
    select_object(editor, &first);
    editor.also_selected = remaining;
    sel_result(editor)
}
