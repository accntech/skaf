use super::*;

impl TextDraft {
    pub(in crate::content) fn transform(&self) -> Option<Control> {
        match self.drag {
            Some(TextDrag::Transform { control, .. }) => Some(control),
            _ => None,
        }
    }

    pub(in crate::content) fn moving_bounds(&self) -> Option<[f64; 4]> {
        match self.drag {
            Some(TextDrag::Transform {
                control: Control::Move,
                start,
                ..
            }) if start != self.area => Some(self.area.bounds()),
            _ => None,
        }
    }

    fn begin_transform(&mut self, control: Control, from: Point2, start: BoxFrame) -> bool {
        if self.format == FormatIntent::ApplyAfterPreview && self.preview.checking() {
            return false;
        }
        self.drag = Some(TextDrag::Transform {
            control,
            from,
            start,
            frame: self.frame,
            width: self.style.width,
        });
        true
    }

    pub(super) fn remap(
        &mut self,
        value: &str,
        layer: Option<&PageText>,
        bounds: Rect,
        rendered_area: BoxFrame,
    ) {
        self.glyphs = layer
            .map(|l| cell_map(value, l, bounds, rendered_area))
            .unwrap_or_default();
        if self.transform().is_some() || self.glyphs.is_empty() {
            return;
        }
        if self.frame == FrameSource::Automatic && self.index.is_some() && self.area.angle.abs() < 1e-5 {
            let mut rect = bounds;
            if self.style.width.is_some() {
                let current = self.area.bounds();
                rect[0] = current[0];
                rect[2] = current[2];
            }
            let old = self.area;
            self.area = BoxFrame::from_rect(rect);
            for cell in &mut self.glyphs {
                cell.rect = bounds_of(corners(cell.rect).map(|p| self.area.local(old.world(p))));
            }
        } else {
            self.area = fit_rows(self.area, &self.glyphs);
        }
    }
}

impl Editor {
    pub(in crate::content) fn text_at(
        &self,
        at: Point2,
        info: &PageInfo,
    ) -> Option<(usize, &TextBlock)> {
        let tolerance = 5. / f64::from(self.scale.max(0.1));
        let items = self.inventory()?;
        let hits = items.blocks.iter().enumerate().rev().filter(|(i, b)| {
            if let Some(Some(frame)) = items.frames.get(*i) {
                let f = handles::from_pdf(*frame, info);
                let local = f.local(at);
                if contains(f.rect(), local, 0.6 * tolerance) {
                    return true;
                }
                // Only a wrapped row can extend the frame. Ignore the empty
                // corners of a tilted paragraph's axis-aligned bounds.
                let bounds = user_to_view(info, b.rect);
                local[1] > f.size[1]
                    && contains(bounds, at, 0.)
                    && self.preview.text(self.page()).is_some_and(|layer| {
                        let cells = cell_map(&b.editor_text, layer, bounds, f);
                        contains(fit_rows(f, &cells).rect(), local, 0.6 * tolerance)
                    })
            } else {
                contains(user_to_view(info, b.rect), at, 0.6 * tolerance)
            }
        });
        if self.tool == Tool::Move {
            return hits.max_by_key(|(_, block)| block.paint_order);
        }
        hits.min_by(|(_, a), (_, b)| {
            let area = |q: Rect| (q[2] - q[0]) * (q[3] - q[1]);
            area(a.rect).total_cmp(&area(b.rect))
        })
    }

    pub(in crate::content) fn text_down(
        &mut self,
        at: Point2,
        info: &PageInfo,
        ev: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.doc().is_some_and(|doc| doc.allows_modification()) {
            self.message("This document does not allow text editing.", cx);
            return;
        }
        let drag_mode = self.text_drag_mode();
        if drag_mode {
            w.focus(&self.focus, cx);
        }
        let tolerance = 5. / f64::from(self.scale.max(0.1));
        if self.content.continuation.command().is_some() {
            return;
        }
        if let Some(Draft::Text(d)) = self.content.draft.as_mut() {
            let page = [info.width.into(), info.height.into()];
            let area = d.visible_area();
            let inside = contains(area.rect(), area.local(at), tolerance);
            if let Some(control) = area
                .pick(at, tolerance / 5., page)
                .or((drag_mode && inside).then_some(Control::Move))
            {
                if !d.begin_transform(control, at, area) {
                    return;
                }
                d.hover = Some(control);
                if !drag_mode {
                    d.focus(w, cx);
                }
                cx.notify();
                return;
            }
            if !inside {
                if d.preview.checking() {
                    self.content.continuation = DraftContinuation::ApplyTextThenClick {
                        at,
                        event: ev.clone(),
                    };
                    return;
                }
                let target = (self.pdf_active(), self.page(), self.tool);
                self.apply_draft(w, cx, false);
                if self.content.draft.is_some()
                    || self.dialog.is_some()
                    || (self.pdf_active(), self.page(), self.tool) != target
                {
                    return;
                }
            }
        }
        if self.content.draft.is_none() {
            if self.inventory().is_none() {
                self.message("Loading editable text…", cx);
                return;
            }
            if let Some((i, source)) = self.text_at(at, info) {
                self.make_draft(Some(i), source.clone(), info, w, cx);
            } else if drag_mode {
                return;
            } else {
                let width = f64::from(info.width);
                let height = f64::from(info.height);
                let snap = self.prefs.alignment.snap([width, height], self.scale);
                let [x, y] = snap.point([at[0], at[1] - 7.]);
                let x = x.min((width - 24.).max(0.));
                let y = y.clamp(0., (height - 17.).max(0.));
                let rect = [x, y, (x + 220.).min(width), y + 16.8];
                self.make_draft(None, new_block(view_to_user(info, rect)), info, w, cx);
                if let Some(Draft::Text(d)) = self.content.draft.as_mut() {
                    d.drag = Some(TextDrag::Start(at));
                }
                return;
            }
        }
        if let Some(Draft::Text(d)) = self.content.draft.as_mut() {
            if drag_mode {
                d.begin_transform(Control::Move, at, d.area);
                cx.notify();
                return;
            }
            d.focus(w, cx);
            let offset = hit(&d.glyphs, d.visible_area().local(at));
            let value = d.input.read(cx).value();
            let range = if ev.click_count >= 3 {
                0..value.len()
            } else if ev.click_count == 2 {
                word(&value, offset)
            } else {
                offset..offset
            };
            let anchor = if ev.modifiers.shift {
                d.input.read(cx).selected_range().start
            } else {
                range.start
            };
            select(&d.input, anchor, range.end, cx);
            d.drag = (ev.click_count == 1).then_some(TextDrag::Select(anchor));
            cx.notify();
        }
    }

    pub(crate) fn text_cursor(&self) -> Option<CursorStyle> {
        let Some(Draft::Text(d)) = self.content.draft.as_ref() else {
            return None;
        };
        if let Some(control) = d.transform() {
            return Some(match control {
                Control::Rotate | Control::Move => CursorStyle::ClosedHand,
                _ => control.cursor(d.area.angle),
            });
        }
        d.hover.map(|control| control.cursor(d.angle()))
    }

    pub(in crate::content) fn text_move(
        &mut self,
        at: Point2,
        shift: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drag_mode = self.text_drag_mode();
        let Some(info) = self
            .doc()
            .and_then(|d| d.info.pages.get(self.page()))
            .cloned()
        else {
            return;
        };
        let Some(Draft::Text(d)) = self.content.draft.as_mut() else {
            return;
        };
        let page = [f64::from(info.width), f64::from(info.height)];
        let snap = self.prefs.alignment.snap(page, self.scale);
        match d.drag {
            Some(TextDrag::Select(start)) => select(
                &d.input,
                start,
                hit(&d.glyphs, d.visible_area().local(at)),
                cx,
            ),
            Some(TextDrag::Start(from)) => {
                if (at[0] - from[0]).abs() > 8. {
                    let mut rect = d.area.bounds();
                    let snapped_from = snap.point(from);
                    let snapped_at = snap.point(at);
                    if snapped_from[0] != snapped_at[0] {
                        rect[0] = snapped_from[0].min(snapped_at[0]);
                        rect[2] = snapped_from[0].max(snapped_at[0]);
                    }
                    if (at[1] - from[1]).abs() > 8. && snapped_from[1] != snapped_at[1] {
                        rect[1] = snapped_from[1].min(snapped_at[1]);
                        rect[3] = snapped_from[1].max(snapped_at[1]);
                    }
                    d.area = BoxFrame::from_rect(rect);
                    d.frame = d.frame.transformed(true);
                }
            }
            Some(TextDrag::Transform {
                control,
                from,
                start,
                frame,
                width,
            }) => {
                let at = snap.frame_pointer(start, control, from, at, shift);
                let next = start.drag(control, from, at, shift, page);
                if next == d.area {
                    return;
                }
                d.area = next;
                d.frame = frame.transformed(next != start);
                if let Control::Resize([x, _]) = control
                    && x != 0
                {
                    d.style.width = if next.size[0] == start.size[0] {
                        width
                    } else {
                        None
                    };
                }
                // Mouse-up schedules the final geometry even if a preview is pending.
                if !d.preview.checking() {
                    self.refresh_paragraph(w, cx);
                }
            }
            None => {
                let area = d.visible_area();
                let hover = area.pick(at, 1. / f64::from(self.scale), page).or_else(|| {
                    (drag_mode && contains(area.rect(), area.local(at), 0.))
                        .then_some(Control::Move)
                });
                if hover == d.hover {
                    return;
                }
                d.hover = hover;
            }
        }
        cx.notify();
    }
    pub(in crate::content) fn text_up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(Draft::Text(d)) = self.content.draft.as_mut() else {
            return;
        };
        let Some(drag) = d.drag.take() else { return };
        if matches!(drag, TextDrag::Select(_)) {
            return;
        }
        if let TextDrag::Transform { control, start, .. } = drag {
            d.hover = None;
            cx.notify();
            if start == d.area {
                return;
            }
            if matches!(control, Control::Resize([1 | -1, _]))
                && start.size[0] != d.area.size[0]
                && d.index.is_some()
                && d.previous == d.source.editor_text
                && d.source.reflow_text != d.previous
                && d.style.ranges.is_empty()
            {
                let value = d.source.reflow_text.clone();
                d.input.update(cx, |s, cx| s.set_value(value, w, cx));
            }
            // Commit a finished box adjustment through the same history as text formatting.
            d.format = if d.changed(cx) {
                FormatIntent::ApplyAfterPreview
            } else {
                FormatIntent::KeepDraft
            };
            if d.format == FormatIntent::ApplyAfterPreview {
                self.start_format_history();
            }
        }
        self.refresh_paragraph(w, cx);
    }
}
