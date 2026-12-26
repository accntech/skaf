//! Geometry and wrapping for anchored drawings.
use std::borrow::Cow;

use skaf_docs_model::para::SizeFrom;

use super::ctx::Ctx;
use super::page::{PageBuilder, PageFrame, margin_y};
use super::table_flow::footer_table_wraps;
use super::{
    Anchor, Arc, CharProps, Document, Float, FloatAlign, HashMap, HideDeleted, InlineObject, Paragraph, Rect, Wrap, WrapText, contour, para,
};

mod anchors;
mod paint;

pub(crate) use anchors::{AnchoredFloat, FloatAnchor, LateFloats, anchor_floats, fitting, late_floats, place_late};
pub use paint::shape_figure_alt;
pub(crate) use paint::{ObjFrame, ObjectPlacement, PaintSlice, carried, place_objects};

pub(crate) fn left_out_objects(
    doc: &Document,
    paragraph: &Paragraph,
    table: Option<&CharProps>,
    show_hidden: bool,
    deletions: HideDeleted,
) -> impl Fn(usize) -> bool {
    // Object offsets and text runs are ordered, so each run's style is resolved at most once.
    let covered = if !paragraph.objects.is_empty() && (!show_hidden || deletions.any()) {
        let excluded = |props| {
            let style = doc.styles.resolve_char_in(paragraph.props.style.as_deref(), table, props);
            para::left_out(doc, &style, show_hidden, deletions)
        };
        let mut pending = paragraph.run_ranges();
        let mut active = pending.next();
        let mut decision = None;
        paragraph
            .object_offsets()
            .into_iter()
            .map(|offset| {
                while active.as_ref().is_some_and(|(range, _)| range.end <= offset) {
                    active = pending.next();
                    decision = None;
                }
                *decision.get_or_insert_with(|| excluded(active.as_ref().map_or(&paragraph.mark, |(_, props)| *props)))
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    move |index| {
        covered.get(index) == Some(&true)
            || paragraph.objects.get(index).and_then(InlineObject::frame).is_some_and(|(_, _, placement)| placement.hidden)
    }
}

pub(crate) fn floating(object: &InlineObject) -> Option<(f32, f32, &Float)> {
    let (width, height, placement) = object.frame()?;
    (placement.wrap != Wrap::Inline).then_some((width, height, placement))
}

pub fn is_floating(object: &InlineObject) -> bool {
    object.is_floating()
}

pub(crate) const MAX_SHARE: f32 = skaf_docs_model::para::MAX_SHARE_LEN;

pub(crate) fn float_rect(page: Option<PageFrame>, column: (f32, f32), top: f32, width: f32, height: f32, placement: &Float) -> Rect {
    let length = |value| skaf_docs_geom::finite(value).clamp(0.0, MAX_SHARE);
    let (width, height) = (length(width), length(height));
    let mut x_area = column;
    let mut y_area = (top, 0.0);
    if let Some(page) = page.as_ref() {
        let (left, right, mirror) = page.sides();
        let section = page.sect;
        let right_margin = (section.page_w - right, right);
        let left_margin = (0.0, left);
        let across = match placement.h_rel {
            Anchor::Page => Some((0.0, section.page_w)),
            Anchor::Margin => Some((left, section.text_width())),
            Anchor::RightMargin => Some(right_margin),
            Anchor::LeftMargin => Some(left_margin),
            Anchor::InsideMargin => Some(if page.even() { right_margin } else { left_margin }),
            Anchor::OutsideMargin => Some(if page.even() { left_margin } else { right_margin }),
            _ => None,
        };
        if let Some((start, extent)) = across {
            x_area = (start - mirror - page.origin.0, extent);
        }
        let down = match placement.v_rel {
            Anchor::Page => Some((0.0, section.page_h)),
            Anchor::Margin => Some(margin_y(page)),
            Anchor::TopMargin | Anchor::InsideMargin => Some((0.0, section.margin_top.abs())),
            Anchor::BottomMargin | Anchor::OutsideMargin => {
                let bottom = section.margin_bottom.abs();
                Some((section.page_h - bottom, bottom))
            }
            _ => None,
        };
        if let Some((start, extent)) = down {
            y_area = (start - page.origin.1, extent);
        }
    }
    let x = align_in(x_area, placement.x, width, PageFrame::h_align(page.as_ref(), placement.h_align));
    let y = align_in(y_area, placement.y, height, page.and(placement.v_align));
    Rect::new(x, y, width, height)
}

pub(crate) fn share_base(page: &PageFrame, from: SizeFrom, across: bool) -> f32 {
    let section = page.sect;
    if across {
        let (left, right, _) = page.sides();
        let (inside, outside) = if page.even() { (left, right) } else { (right, left) };
        return match from {
            SizeFrom::Margin => section.text_width(),
            SizeFrom::LeftMargin => left,
            SizeFrom::RightMargin => right,
            SizeFrom::InsideMargin => inside,
            SizeFrom::OutsideMargin => outside,
            _ => section.page_w,
        };
    }
    let top = section.margin_top.abs();
    let bottom = section.margin_bottom.abs();
    match from {
        SizeFrom::Margin => section.page_h - top - bottom,
        SizeFrom::TopMargin => top,
        SizeFrom::BottomMargin => bottom,
        SizeFrom::InsideMargin | SizeFrom::OutsideMargin => {
            if page.even() {
                bottom
            } else {
                top
            }
        }
        _ => section.page_h,
    }
}

pub(crate) fn relative_size(page: &PageFrame, placement: &Float, width: f32, height: f32) -> (f32, f32) {
    let measurements = [(placement.rel_w, width), (placement.rel_h, height)];
    let [w, h] = std::array::from_fn(|axis| {
        let (share, fallback) = measurements[axis];
        let Some(share) = share else { return fallback };
        let extent = share_base(page, share.from, axis == 0);
        share.of(extent).map_or(fallback, |length| skaf_docs_geom::finite(length).clamp(0.0, MAX_SHARE))
    });
    (w, h)
}

pub(crate) fn drawn_size(ctx: &mut Ctx, page: Option<&PageFrame>, object: &InlineObject, w: f32, h: f32, placement: &Float) -> (f32, f32) {
    let serviceable = |size| skaf_docs_geom::finite(size).clamp(0.0, 4000.0);
    let own = (serviceable(w), serviceable(h));
    let (width, height) = page.map_or(own, |page| relative_size(page, placement, own.0, own.1));
    let with_text = ctx.float_height(object, width, height);
    let height = if with_text == height { height } else { serviceable(with_text) };
    (width, height)
}

pub(crate) fn align_in((start, extent): (f32, f32), offset: f32, size: f32, align: Option<FloatAlign>) -> f32 {
    match align {
        Some(FloatAlign::Start | FloatAlign::Inside) => start,
        Some(FloatAlign::End | FloatAlign::Outside) => start + extent - size,
        Some(FloatAlign::Center) => start + (extent - size) / 2.0,
        None => start + skaf_docs_geom::finite(offset).clamp(-31_680.0, 31_680.0),
    }
}

pub(crate) type WrapArea = (Rect, bool, Option<Arc<contour::Contour>>, WrapText, AreaKind);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AreaKind {
    Object,
    Tight,
    Table,
    Joint,
}

#[derive(Default)]
pub(crate) struct EarlyFloats {
    pub(crate) areas: HashMap<usize, Vec<(usize, usize, WrapArea)>>,
    pub(crate) anchor_pages: HashMap<usize, usize>,
}

impl EarlyFloats {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn get(&self, page: &usize) -> Option<&Vec<(usize, usize, WrapArea)>> {
        self.areas.get(page)
    }
}

pub(crate) const MAX_REWRAP_PASSES: usize = 3;

fn contains_wrap((outer, full, outline, side, kind): &WrapArea, (inner, inner_full, inner_outline, inner_side, inner_kind): &WrapArea) -> bool {
    if kind != inner_kind || !full && (*inner_full || side != inner_side) {
        return false;
    }
    let near = |a: f32, b: f32| (a - b).abs() < 0.5;
    if outline.is_some()
        && !(outline == inner_outline && near(outer.x, inner.x) && near(outer.y, inner.y) && near(outer.w, inner.w) && near(outer.h, inner.h))
    {
        return false;
    }
    inner.x >= outer.x - 0.5 && inner.y >= outer.y - 0.5 && inner.right() <= outer.right() + 0.5 && inner.bottom() <= outer.bottom() + 0.5
}

pub(crate) fn early_covered(found: &EarlyFloats, saved: &EarlyFloats) -> bool {
    for (page, anchors) in &found.areas {
        if anchors.is_empty() {
            continue;
        }
        let Some(available) = saved.get(page) else { return false };
        let index: HashMap<_, _> = available.iter().map(|(block, object, area)| ((*block, *object), area)).collect();
        if anchors.iter().any(|(block, object, area)| !index.get(&(*block, *object)).is_some_and(|earlier| contains_wrap(earlier, area))) {
            return false;
        }
    }
    true
}

pub(crate) fn merge_early(saved: &mut EarlyFloats, found: EarlyFloats) {
    saved.anchor_pages.extend(found.anchor_pages);
    saved.areas.retain(|page, anchors| {
        anchors.retain(|(block, _, _)| saved.anchor_pages.get(block).is_none_or(|earliest| page >= earliest));
        !anchors.is_empty()
    });
    for (page, discovered) in found.areas {
        let anchors = saved.areas.entry(page).or_default();
        let mut index: HashMap<_, _> = anchors.iter().enumerate().map(|(i, (block, object, _))| ((*block, *object), i)).collect();
        for (block, object, area) in discovered {
            match index.entry((block, object)) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(anchors.len());
                    anchors.push((block, object, area));
                }
                std::collections::hash_map::Entry::Occupied(slot) => {
                    if let Some((_, _, earlier)) = anchors.get_mut(*slot.get()).filter(|(_, _, earlier)| !contains_wrap(earlier, &area)) {
                        let full = earlier.1 || area.1 || earlier.3 != area.3;
                        *earlier = (earlier.0.union(&area.0), full, None, area.3, area.4);
                    }
                }
            }
        }
    }
}

pub(crate) fn wrap_area(rect: Rect, placement: &Float, outline: Option<&[(f32, f32)]>) -> Option<WrapArea> {
    let (full, kind) = match placement.wrap {
        Wrap::Inline | Wrap::BehindText | Wrap::InFrontOfText => return None,
        Wrap::TopAndBottom => (true, AreaKind::Object),
        Wrap::Square => (false, AreaKind::Object),
        Wrap::Tight | Wrap::Through => (false, AreaKind::Tight),
    };
    if kind == AreaKind::Tight
        && let Some((bounds, shape)) = outline.and_then(|points| contour::contour_area(rect, placement, points))
    {
        return Some((bounds, full, Some(Arc::new(shape)), placement.wrap_text, kind));
    }
    let distance = |value| skaf_docs_geom::finite(value).clamp(0.0, 1584.0);
    let dx = distance(placement.dist);
    let top = distance(placement.dist_top);
    let bottom = distance(placement.dist_bottom);
    let bounds = placement.spin().bounds(rect);
    let margin_box = Rect::new(bounds.x - dx, bounds.y - top, bounds.w + 2.0 * dx, bounds.h + top + bottom);
    Some((margin_box, full, None, placement.wrap_text, kind))
}

pub(crate) fn drawing_wrap<'a>(doc: &Document, placement: &'a Float) -> Cow<'a, Float> {
    let current = doc.settings.effective_compat_mode() >= skaf_docs_model::COMPAT_MODE_CURRENT;
    if current || !matches!(placement.wrap, Wrap::Tight | Wrap::Through) {
        return Cow::Borrowed(placement);
    }
    let mut altered = placement.clone();
    altered.dist_top = 0.0;
    altered.dist_bottom = 0.0;
    Cow::Owned(altered)
}

fn exclusions_from<'a>(areas: impl Iterator<Item = &'a WrapArea>, x: f32, y: f32, before: f32) -> impl Iterator<Item = para::Exclusion> {
    let before = if before > 0.0 { before } else { 0.0 };
    areas.filter_map(move |(bounds, full, outline, side, kind)| {
        let bottom = bounds.bottom() - y;
        if !(bottom > 0.0 || *full && bottom > -before) {
            return None;
        }
        Some(para::Exclusion {
            top: bounds.y - y,
            bottom,
            left: bounds.x - x,
            right: bounds.right() - x,
            top_bottom: *full,
            contour: outline.clone(),
            side: *side,
            table: *kind == AreaKind::Table,
            tight: *kind == AreaKind::Tight,
            joint: *kind == AreaKind::Joint,
        })
    })
}

pub(crate) fn body_wraps(ctx: &mut Ctx, page: &PageBuilder) -> Vec<WrapArea> {
    let mut areas = footer_table_wraps(ctx, page);
    areas.extend(page.excl.iter().cloned());
    areas
}

pub(crate) fn rel_exclusions(areas: &[WrapArea], x: f32, y: f32, before: f32) -> Vec<para::Exclusion> {
    exclusions_from(areas.iter(), x, y, before).collect()
}

pub(crate) fn continued_exclusions(previous: &[para::Exclusion], areas: &[WrapArea], x: f32, y: f32, split: f32, width: f32) -> Vec<para::Exclusion> {
    let mut result: Vec<_> = previous.iter().filter(|area| area.top < split).cloned().collect();
    for area in &mut result {
        area.bottom = area.bottom.min(split);
    }
    result.extend(exclusions_from(areas.iter(), x, y - split, 0.0).filter_map(|mut area| {
        if !(area.bottom > split && area.right > -width && area.left < 2.0 * width) {
            return None;
        }
        if area.contour.is_none() && area.top < split {
            area.top = split;
        }
        Some(area)
    }));
    result
}
