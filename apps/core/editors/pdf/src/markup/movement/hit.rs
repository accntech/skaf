use super::*;

impl Markup {
    pub(crate) fn corner_draft(
        &self,
        doc: &Document,
        page: usize,
    ) -> Option<(usize, [f64; 4], Corners)> {
        let i = self.inspector.as_ref()?;
        let t = i.target()?;
        let (index, frame) = self.movement.selected?;
        let rect = frame.rectangle?;
        if index != t.index
            || t.page != page
            || !frame.current(doc, page)
            || t.doc != doc.id
            || t.generation != doc.edit_generation()
            || i.current.corners == t.original.corners
        {
            return None;
        }
        let mut corners = i.current.corners;
        corners.radius = corners.radius.min(rect.limit(frame.symbol?));
        Some((index, frame.bounds, corners))
    }

    pub(super) fn selection_frame(&self, doc: &Document, page: usize) -> Option<(usize, Frame)> {
        let (index, mut frame) = self.movement.selected?;
        if !frame.current(doc, page) {
            return None;
        }
        if let Some(rect) = &mut frame.rectangle
            && let Some((_, _, corners)) = self.corner_draft(doc, page)
        {
            rect.corners = corners;
        }
        Some((index, frame))
    }

    pub(crate) fn moving(&self) -> bool {
        self.movement.overlay.drag().is_some()
    }

    pub(crate) fn moving_bounds(&self) -> Option<Rect> {
        let drag = self.movement.overlay.drag()?;
        let moving = matches!(
            drag.operation.adjustment(),
            None | Some((_, BoxControl::Move))
        );
        (moving && drag.moved()).then_some(drag.bounds)
    }

    pub(crate) fn move_cursor(&self) -> CursorStyle {
        if let Some(d) = self.movement.overlay.drag() {
            match d.operation.adjustment() {
                Some((frame, grip @ BoxControl::Resize(_))) => {
                    grip.cursor(frame.symbol.map_or(0., |s| s.angle))
                }
                _ => CursorStyle::ClosedHand,
            }
        } else if let Some(grip) = self.movement.hover.handle() {
            grip.cursor(
                self.movement
                    .selected
                    .and_then(|(_, f)| f.symbol)
                    .map_or(0., |s| s.angle),
            )
        } else if self.movement.hover == MoveHover::Mark {
            CursorStyle::OpenHand
        } else {
            CursorStyle::Arrow
        }
    }
}

impl Editor {
    pub(super) fn grip_at(&self, at: [f64; 2]) -> Option<(usize, Frame, BoxControl)> {
        let (index, frame) = self.markup.selection_frame(self.doc()?, self.page())?;
        if self.tool != Tool::Select
            || self.grid()
            || self.dialog.is_some()
            || self.inline_field.is_some()
        {
            return None;
        }
        Some((index, frame, frame.pick(at, self.scale)?))
    }

    pub(super) fn mark_at(&self, at: [f64; 2], depth: usize) -> Option<Hit> {
        if !matches!(self.tool, Tool::Select | Tool::Move)
            || self.grid()
            || self.dialog.is_some()
            || self.inline_field.is_some()
        {
            return None;
        }
        let doc = self.doc()?;
        if !doc.allows_annotation() {
            return None;
        }
        let page = self.page();
        let info = doc.info.pages.get(page)?;
        let slop = 4. / f64::from(self.scale.max(0.1));
        let point = info.view_to_user_f64(at[0], at[1]);
        let hits = doc.info.annotations.iter().filter_map(|a| {
            if a.page != page
                || !a.is_comment()
                || !matches!(
                    mark_tool(a),
                    Some(Tool::Note | Tool::Pen | Tool::Sign | Tool::Box)
                )
            {
                return None;
            }
            let bounds =
                crate::geometry::user_to_view(info, a.shown(a.rect.map(f64::from), info.rotation));
            let [l, t, r, b] = bounds;
            if at[0] < l - slop || at[0] > r + slop || at[1] < t - slop || at[1] > b + slop {
                return None;
            }
            doc.annotation_drag_hit(page, a.index, point, slop)
                .then_some(Hit {
                    index: a.index,
                    bounds,
                    locked: a.locked,
                })
        });
        // The comments list is in reading order. Paint order is /Annots order.
        // Option/Alt looks one mark deeper with each click in a multi-click.
        if depth == 0 {
            return hits.max_by_key(|h| h.index);
        }
        let mut stack: Vec<_> = hits.collect();
        stack.sort_unstable_by_key(|h| std::cmp::Reverse(h.index));
        stack.get(depth).copied()
    }

    pub(crate) fn annotation_component_at(&self, at: [f64; 2]) -> Option<(usize, Rect, bool)> {
        let hit = self.mark_at(at, 0)?;
        Some((hit.index, hit.bounds, hit.locked))
    }

    pub(crate) fn annotation_component_grip(&self, at: [f64; 2]) -> bool {
        self.grip_at(at).is_some()
    }
}
