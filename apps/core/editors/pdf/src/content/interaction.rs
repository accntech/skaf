use super::*;

impl Editor {
    pub fn content_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialog.is_some() || !self.content.is_editing() {
            return false;
        }
        let key = ev.keystroke.key.as_str();
        let canvas_focused = self.focus.is_focused(w);
        let mut consumed = true;
        if key == "escape" {
            self.content.cancel_pending_command();
            if let Some(Draft::Image(draft)) = self.content.draft.as_mut()
                && !draft.clean()
                && let Some(placement) = draft.committed()
            {
                self.content.ticket.fetch_add(1, Ordering::Relaxed);
                self.content.picture_nudges.clear();
                self.content.draft = Some(placement.draft());
                cx.notify();
            } else {
                self.cancel_draft(w, cx);
            }
        } else if matches!(key, "backspace" | "delete")
            && canvas_focused
            && !ev.keystroke.modifiers.secondary(cx)
            && self.delete_selected_content(w, cx)
        {
            w.prevent_default();
        } else if key == "enter"
            && (ev.keystroke.modifiers.secondary(cx)
                || (self.text_drag_mode() && canvas_focused)
                || matches!(self.content.draft, Some(Draft::Image(_))))
        {
            self.apply_draft(w, cx, false);
        } else {
            let step = if ev.keystroke.modifiers.shift {
                10.
            } else {
                1.
            };
            let delta = match key {
                "left" => Some([-step, 0.]),
                "right" => Some([step, 0.]),
                "up" => Some([0., -step]),
                "down" => Some([0., step]),
                _ => None,
            };
            consumed = delta.is_some_and(|movement| self.nudge_image(movement, w, cx));
        }
        if consumed {
            cx.stop_propagation();
            return true;
        }
        self.text_input_focused(w, cx)
    }

    pub(crate) fn text_input_focused(&self, w: &Window, cx: &App) -> bool {
        matches!(self.content.draft.as_ref(), Some(Draft::Text(draft)) if draft.input.read(cx).focus_handle(cx).is_focused(w))
    }

    pub fn content_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode
        ) {
            return false;
        }
        w.prevent_default();
        self.selected_text = None;
        self.gesture = None;
        let at = self.position(ev.position).map(f64::from);
        let Some(info) = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()).cloned())
        else {
            return true;
        };
        let size = [f64::from(info.width), f64::from(info.height)];
        let snap = self.prefs.alignment.snap(size, self.scale);
        if self.content.loading {
            return true;
        }
        if self.content.locked.take().is_some() {
            cx.notify();
        }
        if matches!(self.tool, Tool::Text | Tool::EditText) {
            self.text_down(at, &info, ev, w, cx);
            return true;
        }
        w.focus(&self.focus, cx);
        if let Some(Draft::Image(draft)) = self.content.draft.as_ref() {
            if draft.preview.checking {
                return true;
            }
            if draft.clean()
                && (self.tool == Tool::QrCode || self.inventory().is_some())
                && draft.pick(at, self.scale, size).is_none()
            {
                self.content.draft = None;
            }
        }
        if self.tool == Tool::QrCode && self.content.draft.is_none() {
            // Let the canvas open the anchored QR editor instead of picking artwork.
            return false;
        }
        if self.content.draft.is_none()
            && let Some((index, original, vector)) = self
                .inventory()
                .and_then(|items| items.picture_at(at, &info, self.scale))
        {
            self.select_picture(index, original, vector, w, cx);
        }
        if let Some(Draft::Image(draft)) = self.content.draft.as_mut() {
            let drag = match draft.area {
                None => {
                    let ImageSource::New { shape, .. } = &draft.source else {
                        return true;
                    };
                    let initial = BoxFrame::from_rect(image_box(snap.point(at), *shape, size));
                    draft.preview = DraftPreview::default();
                    draft.validated = None;
                    draft.area = Some(initial);
                    Some(Drag {
                        kind: DragKind::Place,
                        from: at,
                        initial,
                    })
                }
                Some(_) => draft.pick(at, self.scale, size),
            };
            draft.drag = drag;
        }
        self.prepare_selected_picture(cx);
        cx.notify();
        true
    }

    pub fn content_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode
        ) {
            return false;
        }
        let at = self.position(ev.position).map(f64::from);
        if matches!(self.tool, Tool::Text | Tool::EditText) {
            self.text_move(at, ev.modifiers.shift, w, cx);
            return true;
        }
        self.update_picture_drag(at, ev.modifiers.shift, cx);
        true
    }

    fn update_picture_drag(&mut self, at: [f64; 2], freeform: bool, cx: &mut Context<Self>) {
        let size = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()))
            .map(|page| [f64::from(page.width), f64::from(page.height)]);
        if let Some(Draft::Image(draft)) = self.content.draft.as_mut()
            && let Some(drag) = draft.drag
            && let Some(size) = size
        {
            let snap = self.prefs.alignment.snap(size, self.scale);
            let area = drag.update(at, size, snap, freeform, draft.qr_code);
            if draft.area != Some(area) {
                draft.area = Some(area);
                draft.validated = None;
                cx.notify();
            }
        }
    }

    pub(crate) fn moving_content_bounds(&self) -> Option<Rect> {
        match self.content.draft.as_ref()? {
            Draft::Image(draft) => {
                let drag = draft
                    .drag
                    .filter(|drag| matches!(drag.kind, DragKind::Move))?;
                draft
                    .area
                    .filter(|&area| area != drag.initial)
                    .map(BoxFrame::bounds)
            }
            Draft::Text(draft) => draft.moving_bounds(),
        }
    }

    pub fn content_mouse_up(
        &mut self,
        ev: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            self.tool,
            Tool::Text | Tool::EditText | Tool::EditImage | Tool::QrCode
        ) {
            return false;
        }
        if matches!(self.tool, Tool::Text | Tool::EditText) {
            self.text_move(
                self.position(ev.position).map(f64::from),
                ev.modifiers.shift,
                w,
                cx,
            );
            self.text_up(w, cx);
            return true;
        }
        self.update_picture_drag(
            self.position(ev.position).map(f64::from),
            ev.modifiers.shift,
            cx,
        );
        if let Some(Draft::Image(draft)) = self.content.draft.as_mut()
            && let Some(drag) = draft.drag.take()
        {
            if draft
                .area
                .is_some_and(|r| r.size.into_iter().any(|length| length < 2.))
            {
                draft.area = Some(drag.initial);
            }
            // A click can land on a corner grip, especially at low zoom.
            if draft.qr_code
                && !matches!(drag.kind, DragKind::Rotate)
                && draft.clean()
                && contains(drag.initial.rect(), drag.initial.local(drag.from), 0.)
            {
                self.start_qr(drag.from.map(|x| x as f32), w, cx);
            } else {
                self.refresh_draft(w, cx);
            }
        }
        true
    }
}
