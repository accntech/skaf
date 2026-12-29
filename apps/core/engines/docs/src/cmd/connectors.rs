//! Resolve connector attachments against the geometry of the page or parent group.

use std::collections::{HashMap, HashSet};

use document::{
    Document, Path, Pos, StoryRef,
    connector::{ConnEnd, Frame, ends, nearest_site, route, site_point},
    para::{Anchor, InlineObject, ShapeKind, Wrap},
};
use layout::{
    DocLayout, Placed,
    hit::{ObjectHit, ObjectIndex},
};
use serde_json::{Value, json};
use units::{Rect, Spin};

use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub const SNAP: f32 = 12.0;
const MAX_OFFSET: f32 = 4000.0;
const SELECT_LINE: &str = "Select the connector before using this command.";
const FLOATING_BODY: &str = "Use a floating connector in the main text to attach it.";
type XY = (f32, f32);

fn selection(editor: &Session) -> Result<(Pos, ShapeKind, (bool, bool)), &'static str> {
    let Some((position, InlineObject::Shape { kind, float, .. })) = super::objects::selected(editor) else { return Err(SELECT_LINE) };
    if !kind.is_open() {
        return Err(SELECT_LINE);
    }
    if position.story != StoryRef::Body || float.wrap == Wrap::Inline {
        return Err(FLOATING_BODY);
    }
    Ok((position, kind, (float.flip_h, float.flip_v)))
}

fn has_connector(editor: &Session) -> Option<&'static str> {
    selection(editor).err()
}
pub fn specs() -> Vec<CommandSpec> {
    let command=CommandSpec::new("shape.connect","Connect Shapes","Shape Format › Insert Shapes",connect)
        .when(has_connector)
        .params(r#"{"start"?: end, "end"?: end} Supply {"path": [..], "off": n, "site"?: n} to attach an endpoint to a body shape. Omitting site picks its nearest connector site. Supply {"x": pt, "y": pt, "page"?: n} to move it and snap within 12 pt. Use null to detach. Straight lines accept positions only."#);
    vec![command]
}

pub fn reroutes_after(id: &str) -> bool {
    id == "insert.shape" || id.split_once('.').is_some_and(|(category, _)| matches!(category, "arrange" | "shape" | "picture" | "draw"))
}

struct Link {
    position: Pos,
    attach: [Option<ConnEnd>; 2],
}

struct Catalog {
    links: Vec<Link>,
    groups: Vec<Pos>,
    shapes: HashMap<u32, (Pos, ShapeKind)>,
}

fn drawings(doc: &Document, paths: &[Path], mut visit: impl FnMut(&Path, usize, &InlineObject)) {
    for path in paths {
        if let Some(paragraph) = doc.para(StoryRef::Body, path) {
            for (off, object) in paragraph.objects_with_offsets() {
                visit(path, off, object);
            }
        }
    }
}

fn is_glued(item: &InlineObject) -> bool {
    matches!(item, InlineObject::Shape { kind, extra, .. } if kind.is_connector() && (extra.start.is_some() || extra.end.is_some()))
}

fn catalog(doc: &Document) -> Catalog {
    let paths = doc.para_paths(StoryRef::Body);
    let mut links = Vec::new();
    let mut groups = Vec::new();
    let mut needed = HashSet::new();
    drawings(doc, &paths, |path, off, object| match object {
        InlineObject::Shape { extra, float, .. } if float.wrap != Wrap::Inline && is_glued(object) => {
            let attach = [extra.start, extra.end];
            needed.extend(attach.iter().flatten().map(|end| end.shape_id).filter(|id| *id != 0));
            links.push(Link { position: Pos::new(StoryRef::Body, path.clone(), off), attach });
        }
        InlineObject::Group { children, .. } if children.iter().any(|child| is_glued(&child.obj)) => {
            groups.push(Pos::new(StoryRef::Body, path.clone(), off));
        }
        _ => {}
    });
    let mut shapes = HashMap::new();
    if !needed.is_empty() {
        drawings(doc, &paths, |path, off, object| {
            if let InlineObject::Shape { kind, extra, .. } = object
                && needed.remove(&extra.id)
            {
                shapes.insert(extra.id, (Pos::new(StoryRef::Body, path.clone(), off), *kind));
            }
        });
    }
    Catalog { links, groups, shapes }
}

fn rect_array(rect: Rect) -> [f32; 4] {
    [rect.x, rect.y, rect.w, rect.h]
}

fn site(objects: &ObjectIndex, shapes: &HashMap<u32, (Pos, ShapeKind)>, attachment: ConnEnd, page: usize) -> Option<XY> {
    let (target, kind) = shapes.get(&attachment.shape_id)?;
    let geometry = objects.object(target, page).filter(|hit| hit.page == page)?;
    site_point(*kind, rect_array(geometry.rect), geometry.spin, attachment.site())
}

fn reroute_groups(doc: &mut Document, groups: Vec<Pos>) -> bool {
    let mut changed = false;
    for anchor in groups {
        let Ok(paragraph) = doc.para_mut(anchor.story, &anchor.path) else { continue };
        let Some(group) = paragraph.object_at_mut(anchor.off) else { continue };
        if document::connector::reroute_group(group) {
            paragraph.touch();
            changed = true;
        }
    }
    changed
}

pub fn reroute(editor: &mut Session) -> bool {
    let Catalog { links, groups, shapes } = catalog(&editor.doc);
    let groups_changed = reroute_groups(&mut editor.doc, groups);
    if groups_changed {
        editor.touch();
    }
    if links.is_empty() || shapes.is_empty() {
        return groups_changed;
    }

    let layout = editor.layout();
    let locations = layout.object_index();
    let mut changed = false;
    for link in links {
        let Some(hit) = locations.object(&link.position, editor.page_hint) else { continue };
        let target = link.attach.map(|attached| site(&locations, &shapes, attached?, hit.page));
        if target == [None, None] {
            continue;
        }
        let (start, finish) = page_ends(hit.rect, hit.spin.flip_h(), hit.spin.flip_v(), hit.spin.deg);
        let frame = route(target[0].unwrap_or(start), target[1].unwrap_or(finish));
        changed |= write_frame(&mut editor.doc, &link.position, hit, frame);
    }
    if changed {
        editor.touch();
    }
    groups_changed || changed
}

fn limit(value: f32, low: f32) -> f32 {
    if value.is_nan() { 0.0 } else { value.clamp(low, MAX_OFFSET) }
}

fn absolute_offset(current: f32, previous: f32, new: f32, origin: f32, aligned: bool) -> f32 {
    let base = if aligned { -origin } else { current - previous };
    limit(base + new, -MAX_OFFSET)
}

fn write_frame(doc: &mut Document, anchor: &Pos, hit: &ObjectHit, frame: Frame) -> bool {
    let Some(InlineObject::Shape { w, h, float, .. }) = doc.para_at(anchor).and_then(|p| p.object_at(anchor.off)) else { return false };
    let [x, y, width, height] = frame.rect();
    let [flip_h, flip_v] = frame.reflections();
    let width = limit(width, 0.0);
    let height = limit(height, 0.0);
    let close = |a: f32, b: f32| (a - b).abs() < 0.01;
    if close(x, hit.rect.x)
        && close(y, hit.rect.y)
        && close(width, *w)
        && close(height, *h)
        && (flip_h, flip_v, 0.0) == (float.flip_h, float.flip_v, float.rot)
    {
        return false;
    }
    let Ok(paragraph) = doc.para_mut(anchor.story, &anchor.path) else { return false };
    let Some(InlineObject::Shape { w, h, float, .. }) = paragraph.object_at_mut(anchor.off) else { return false };
    // Keep exact dimensions here while the placement switches away from alignment.
    (*w, *h) = (width, height);
    let horizontal = float.h_align.take().is_some();
    let vertical = float.v_align.take().is_some();
    float.x = absolute_offset(float.x, hit.rect.x, x, hit.origin.x, horizontal);
    float.y = absolute_offset(float.y, hit.rect.y, y, hit.origin.y, vertical);
    if horizontal {
        float.h_rel = Anchor::Column;
    }
    if vertical {
        float.v_rel = Anchor::Paragraph;
    }
    (float.flip_h, float.flip_v, float.rot) = (flip_h, flip_v, 0.0);
    paragraph.touch();
    true
}

fn target_position(args: &Value) -> Option<Pos> {
    let path = args.get("path")?.as_array()?;
    if path.is_empty() || path.len() > 64 {
        return None;
    }
    let steps = path.iter().map(|step| u32::try_from(step.as_u64()?).ok()).collect::<Option<Vec<_>>>()?;
    let offset = usize::try_from(p::u64(args, "off")?).ok()?;
    Some(Pos::new(StoryRef::Body, Path(steps), offset))
}

fn kind_at(doc: &Document, pos: &Pos) -> Option<ShapeKind> {
    let InlineObject::Shape { kind, .. } = doc.para_at(pos)?.object_at(pos.off)? else { return None };
    (!kind.is_connector()).then_some(*kind)
}

fn reserve_id(doc: &mut Document, position: &Pos) -> Result<u32, CmdError> {
    let invalid = || CmdError::Params("Attach the connector to a shape or a text box.".into());
    let Some(InlineObject::Shape { kind, extra, .. }) = doc.para_at(position).and_then(|p| p.object_at(position.off)) else {
        return Err(invalid());
    };
    if kind.is_connector() {
        return Err(invalid());
    }
    if extra.id != 0 {
        return Ok(extra.id);
    }
    let id = doc.next_shape_id();
    if id == 0 {
        return Err(CmdError::Failed("the document has no available drawing ID".into()));
    }
    let paragraph = doc.para_mut(position.story, &position.path)?;
    let Some(InlineObject::Shape { extra, .. }) = paragraph.object_at_mut(position.off) else { return Err(invalid()) };
    extra.id = id;
    paragraph.touch();
    Ok(id)
}

pub fn page_ends(rect: Rect, flip_h: bool, flip_v: bool, degrees: f32) -> (XY, XY) {
    let (a, b) = ends(rect.x, rect.y, rect.w, rect.h, flip_h, flip_v);
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    let spin = Spin::new(degrees, false, false);
    (spin.apply(cx, cy, a.0, a.1), spin.apply(cx, cy, b.0, b.1))
}

enum PendingEnd {
    Keep,
    Detach,
    Move(XY),
    Attach(Pos, u32),
}

fn explicit_target(doc: &Document, layout: &DocLayout, connector: &ObjectHit, key: &str, args: &Value, from: XY) -> Result<PendingEnd, CmdError> {
    let err = |reason| CmdError::Params(format!("`{key}`: {reason}"));
    let position = target_position(args).ok_or_else(|| err("no shape there"))?;
    let hit =
        layout.object(&position, connector.page).filter(|target| target.page == connector.page).ok_or_else(|| err("no shape there on this page"))?;
    let kind = kind_at(doc, &position).ok_or_else(|| err("Attach connectors to shapes or text boxes."))?;
    let rect = rect_array(hit.rect);
    let index = if let Some(site) = p::u64(args, "site") {
        u32::try_from(site).ok().filter(|&index| site_point(kind, rect, hit.spin, index).is_some()).ok_or_else(|| err("no such connection site"))?
    } else {
        nearest_site(kind, rect, hit.spin, from).map_or(0, |(index, _, _)| index)
    };
    Ok(PendingEnd::Attach(position, index))
}

fn snapped(doc: &Document, page: &[Placed], connector: &Pos, drag: XY) -> Option<PendingEnd> {
    let mut closest = None::<(Pos, u32, f32)>;
    for item in page {
        let Placed::Object { rect, spin, story: StoryRef::Body, path, off, .. } = item else { continue };
        if path == &connector.path && *off == connector.off {
            continue;
        }
        let candidate = Pos::new(StoryRef::Body, path.clone(), *off);
        let Some(kind) = kind_at(doc, &candidate) else { continue };
        if let Some((index, _, distance)) = nearest_site(kind, rect_array(*rect), *spin, drag)
            && distance <= SNAP
            && closest.as_ref().is_none_or(|(_, _, best)| distance < *best)
        {
            closest = Some((candidate, index, distance));
        }
    }
    closest.map(|(position, index, _)| PendingEnd::Attach(position, index))
}

fn requested_end(
    doc: &Document,
    layout: &DocLayout,
    connector: &ObjectHit,
    snap_anchor: Option<&Pos>,
    key: &str,
    arg: Option<&Value>,
    from: XY,
) -> Result<PendingEnd, CmdError> {
    let Some(arg) = arg else { return Ok(PendingEnd::Keep) };
    if arg.is_null() {
        return Ok(PendingEnd::Detach);
    }
    if arg.get("path").is_some() {
        return if snap_anchor.is_none() {
            Err(CmdError::Params(format!("Use a point for `{key}`. A line endpoint cannot attach to a shape.")))
        } else {
            explicit_target(doc, layout, connector, key, arg, from)
        };
    }
    let x = p::f32(arg, "x").ok_or_else(|| CmdError::Params(format!("Supply a shape or a point for `{key}`.")))?;
    let drop = (x, p::f32(arg, "y").unwrap_or(from.1));
    if p::u64(arg, "page").is_some_and(|page| usize::try_from(page).ok() != Some(connector.page)) {
        return Err(CmdError::Params("Keep both ends of the connector on the current page.".into()));
    }
    if let Some(pos) = snap_anchor
        && let Some(page) = layout.pages.get(connector.page)
        && let Some(target) = snapped(doc, &page.items, pos, drop)
    {
        return Ok(target);
    }
    Ok(PendingEnd::Move(drop))
}

fn connect(editor: &mut Session, args: &Value) -> CmdResult {
    let (anchor, kind, (flip_h, flip_v)) = selection(editor).map_err(|message| CmdError::Disabled(message.into()))?;
    let layout = editor.layout();
    let hit =
        layout.object(&anchor, editor.page_hint).ok_or_else(|| CmdError::Failed("The connector has no position in the current layout.".into()))?;
    let (start, finish) = page_ends(hit.rect, flip_h, flip_v, hit.spin.deg);
    let snap_anchor = kind.is_connector().then_some(&anchor);
    let starts = [start, finish];
    let parse = |key, from| requested_end(&editor.doc, &layout, &hit, snap_anchor, key, args.get(key), from);
    let plans = [parse("start", start)?, parse("end", finish)?];
    let mut points = starts;
    let mut links = [None, None];
    for (index, plan) in plans.into_iter().enumerate() {
        links[index] = match plan {
            PendingEnd::Keep => None,
            PendingEnd::Detach => Some(None),
            PendingEnd::Move(point) => {
                points[index] = point;
                Some(None)
            }
            PendingEnd::Attach(target, site) => Some(Some(ConnEnd::new(reserve_id(&mut editor.doc, &target)?, site))),
        };
    }
    let paragraph = editor.doc.para_mut(anchor.story, &anchor.path)?;
    if let Some(InlineObject::Shape { extra, .. }) = paragraph.object_at_mut(anchor.off) {
        extra.start = links[0].unwrap_or(extra.start);
        extra.end = links[1].unwrap_or(extra.end);
        paragraph.touch();
    }
    write_frame(&mut editor.doc, &anchor, &hit, route(points[0], points[1]));
    editor.touch();
    reroute(editor);
    Ok(json!({"object":editor.doc.para_at(&anchor).and_then(|p| p.object_at(anchor.off))}))
}
#[cfg(test)]
mod tests {
    use super::*;
    use document::{
        Paragraph,
        connector::ShapeExtra,
        para::{Float, GroupChild, OBJ},
        para_block,
    };

    fn drawing(kind: ShapeKind, float: Float, links: ShapeExtra) -> InlineObject {
        crate::cmd::tests::fixture_shape(kind, [40.0, 20.0], float, None, links)
    }

    fn binding(id: u32, site: u32) -> Option<ConnEnd> {
        Some(ConnEnd::new(id, site))
    }

    fn floating(x: f32, y: f32) -> Float {
        Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Page, v_rel: Anchor::Page, x, y, ..Float::default() }
    }

    fn paged_graph(pages: u32) -> Session {
        let mut doc = Document::new();
        doc.body = (0..pages)
            .map(|page| {
                let mut block = Paragraph::new();
                block.props.page_break_before = Some(page != 0);
                let left_id = page * 2 + 1;
                let right_id = left_id + 1;
                let shapes = [
                    drawing(ShapeKind::Rectangle, floating(100.0, 200.0), ShapeExtra { id: left_id, ..Default::default() }),
                    drawing(ShapeKind::Ellipse, floating(300.0, 200.0), ShapeExtra { id: right_id, ..Default::default() }),
                    drawing(
                        ShapeKind::ElbowConnector,
                        floating(0.0, 200.0),
                        ShapeExtra { start: binding(left_id, 3), end: binding(right_id, 2), ..Default::default() },
                    ),
                ];
                for shape in shapes {
                    block.insert_object(block.len(), shape, &Default::default()).unwrap();
                }
                para_block(block)
            })
            .collect();
        let mut edit = Session::new(doc);
        edit.view.proofing = false;
        assert_eq!(edit.layout().pages.len(), pages as usize);
        edit
    }

    #[test]
    fn growing_page_count_keeps_reroute_work_proportional() {
        let mut short = paged_graph(32);
        let mut long = paged_graph(256);
        let before = long.layout();
        let work = |session: &mut Session| document::work::count(|| assert!(reroute(session)));
        let lower = work(&mut short);
        let upper = work(&mut long);
        assert!(lower > 0 && upper > lower);
        assert!(upper <= lower * 12, "{lower} to {upper}");
        let offset = OBJ.len_utf8() * 2;
        let unindexed = document::work::count(|| {
            for page in (0..before.pages.len()).rev() {
                let marker = Pos::body(page, offset);
                assert_eq!(before.object(&marker, 0).unwrap().page, page);
            }
        });
        assert!(unindexed > lower * 12);
        for page in 0..256 {
            let position = Pos::body(page, offset);
            let InlineObject::Shape { w, h, float, .. } = long.doc.para_at(&position).unwrap().object_at(position.off).unwrap() else {
                panic!("connector")
            };
            assert_eq!((*w, *h, float.x, float.y), (160.0, 0.0, 140.0, 210.0));
        }
        assert!(!reroute(&mut long));
    }

    fn in_group(width: f32, height: f32, connector: InlineObject) -> InlineObject {
        InlineObject::Group {
            w: width,
            h: height,
            ch_w: 200.0,
            ch_h: 300.0,
            float: Float { rot: 25.0, flip_h: true, ..Default::default() },
            canvas: None,
            children: vec![
                GroupChild {
                    link: None,
                    x: 100.0,
                    y: 200.0,
                    obj: drawing(ShapeKind::Rectangle, Float::default(), ShapeExtra { id: 7, ..Default::default() }),
                },
                GroupChild { link: None, x: 10.0, y: 30.0, obj: connector },
            ],
        }
    }

    fn visible_endpoint(group: &InlineObject, index: usize) -> XY {
        let (width, height, parent) = group.frame().unwrap();
        let at = group.group_rects(0.0, 0.0, width, height);
        let ([x, y, w, h], object) = at[1];
        let (_, _, child) = object.frame().unwrap();
        let (a, b) = page_ends(Rect::new(x, y, w, h), child.flip_h, child.flip_v, child.rot);
        let selected = [a, b][index];
        parent.spin().apply(width * 0.5, height * 0.5, selected.0, selected.1)
    }

    fn check_group_endpoints([width, height]: [f32; 2], kind: ShapeKind, transform: &Float) {
        for unresolved in [None, binding(404, 0), binding(7, 99)] {
            for index in 0..2 {
                let mut attachments = [binding(7, 3); 2];
                attachments[index] = unresolved;
                let links = ShapeExtra { start: attachments[0], end: attachments[1], ..Default::default() };
                let group = in_group(width, height, drawing(kind, transform.clone(), links));
                let before = visible_endpoint(&group, index);
                let mut editor = Session::new(Document::new());
                let anchor = editor.doc.start_of(StoryRef::Body);
                editor.doc.insert_object(&anchor, group, &Default::default()).unwrap();
                assert!(reroute(&mut editor));
                let actual = editor.doc.para_at(&anchor).unwrap().object_at(anchor.off).unwrap();
                let after = visible_endpoint(actual, index);
                assert!(
                    (after.0 - before.0).abs() < 0.001 && (after.1 - before.1).abs() < 0.001,
                    "{width}×{height}, {kind:?}, {transform:?}, {index}: {before:?} -> {after:?}"
                );
                let InlineObject::Group { children, .. } = actual else { panic!("group") };
                let shape = &children[1];
                let (w, h, f) = shape.obj.frame().unwrap();
                let (start, finish) = ends(shape.x, shape.y, w, h, f.flip_h, f.flip_v);
                assert_eq!([start, finish][1 - index], (140.0, 210.0));
                assert_eq!(f.rot, 0.0);
                assert!(!reroute(&mut editor));
            }
        }
    }

    #[test]
    fn scaled_groups_keep_unbound_ends_in_their_rendered_position() {
        for size in [[200.0, 300.0], [400.0, 600.0], [400.0, 150.0]] {
            for kind in [ShapeKind::StraightConnector, ShapeKind::ElbowConnector, ShapeKind::CurvedConnector] {
                for rotation in [30.0, 90.0] {
                    for (flip_h, flip_v) in [(false, false), (true, false), (false, true), (true, true)] {
                        check_group_endpoints(size, kind, &Float { rot: rotation, flip_h, flip_v, ..Default::default() });
                    }
                }
            }
        }
    }

    #[test]
    fn invalid_second_request_does_not_allocate_the_first_drawing_id() {
        let mut editor = Session::new(Document::new());
        let props = Default::default();
        let shape = editor.doc.start_of(StoryRef::Body);
        let connector =
            editor.doc.insert_object(&shape, drawing(ShapeKind::Rectangle, floating(110.0, 130.0), ShapeExtra::default()), &props).unwrap();
        let end =
            editor.doc.insert_object(&connector, drawing(ShapeKind::StraightConnector, floating(10.0, 30.0), ShapeExtra::default()), &props).unwrap();
        editor.sel = crate::Selection::new(connector, end);
        let snapshot = editor.doc.clone();
        let requested = json!({
            "start": {"path": shape.path.0, "off":shape.off,"site":0},
            "end":{"x":10,"y":20,"page":9}
        });
        assert!(matches!(connect(&mut editor, &requested), Err(CmdError::Params(_))));
        assert_eq!(editor.doc, snapshot);
    }
}
