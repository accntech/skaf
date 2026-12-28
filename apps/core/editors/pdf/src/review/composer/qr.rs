use super::*;
use content::handles::BoxFrame;

impl QrDraft {
    pub(super) fn area(&self, anchor: [f64; 4]) -> BoxFrame {
        BoxFrame {
            angle: self.angle,
            ..BoxFrame::from_rect(anchor)
        }
    }
}

impl Editor {
    pub(crate) fn start_qr(&mut self, at: [f32; 2], w: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc() else { return };
        if !doc.allows_modification() {
            self.message("This document is read-only.", cx);
            return;
        }
        if let Some((index, area, text)) = self.qr_at(at.map(f64::from)) {
            self.begin_qr_edit(index, area.bounds(), cx);
            let mut qr = QrDraft {
                index: Some(index),
                angle: area.angle,
                ..Default::default()
            };
            let error = qr_code::update(&mut qr.preview, &text, cx);
            self.compose_comment(
                Pending::QrCode(Box::new(qr)),
                area.unrotated_bounds(),
                text,
                w,
                cx,
            );
            if let Some(draft) = &mut self.comment {
                draft.error = error;
            }
            return;
        }
        let info = &doc.info.pages[self.page()];
        let page = [f64::from(info.width), f64::from(info.height)];
        let side = 108_f64.min(0.4 * page[0].min(page[1]));
        let snap = self.prefs.alignment.snap(page, self.scale);
        let anchor = snap.place([side, side], at.map(f64::from));
        self.compose_comment(
            Pending::QrCode(Default::default()),
            anchor,
            String::new(),
            w,
            cx,
        );
    }

    pub(crate) fn editing_qr_index(&self) -> Option<usize> {
        match &self.comment.as_ref()?.pending {
            Pending::QrCode(qr) => qr.index,
            _ => None,
        }
    }

    pub(crate) fn qr_overlay(&self) -> Vec<AnyElement> {
        let Some(CommentDraft {
            pending: Pending::QrCode(qr),
            anchor,
            ..
        }) = &self.comment
        else {
            return Vec::new();
        };
        let Some(page) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
            return Vec::new();
        };
        let mut overlay = Vec::new();
        let area = qr.area(*anchor);
        let tile = match &qr.preview {
            Some(preview) => content::picture_tile(preview.image.clone(), area, self.scale),
            None => content::frame(*anchor, self.scale)
                .bg(white())
                .flex()
                .items_center()
                .justify_center()
                .child(icon("qr-code", 28.).text_color(rgb(0x737373)))
                .into_any_element(),
        };
        overlay.push(tile);
        overlay.extend(content::picture_controls(
            area,
            self.scale,
            [page.width.into(), page.height.into()],
            rgb(0x1d73bc),
            qr.drag,
            true,
        ));
        overlay
    }

    pub(super) fn begin_qr_drag(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.page_bounds.get().contains(&position) {
            return false;
        }
        let at = self.position(position).map(f64::from);
        let Some(info) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
            return false;
        };
        let size = [info.width.into(), info.height.into()];
        let Some(CommentDraft {
            pending: Pending::QrCode(qr),
            anchor,
            ..
        }) = &mut self.comment
        else {
            return false;
        };
        qr.drag = content::Drag::pick(qr.area(*anchor), at, self.scale, size, true);
        if qr.drag.is_some() {
            cx.notify();
            return true;
        }
        false
    }

    pub(crate) fn update_qr_drag(
        &mut self,
        position: Point<Pixels>,
        shift: bool,
        release: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tool != Tool::QrCode {
            return false;
        }
        let Some(page) = self.doc().and_then(|doc| doc.info.pages.get(self.page())) else {
            return false;
        };
        let size = [page.width.into(), page.height.into()];
        let at = self.position(position).map(f64::from);
        let Some(CommentDraft {
            pending: Pending::QrCode(qr),
            anchor,
            input,
            ..
        }) = &mut self.comment
        else {
            return false;
        };
        let Some(drag) = qr.drag else { return false };
        let area = drag.update(
            at,
            size,
            self.prefs.alignment.snap(size, self.scale),
            shift,
            true,
        );
        *anchor = area.unrotated_bounds();
        qr.angle = area.angle;
        if release {
            qr.drag = None;
            w.focus(&input.focus_handle(cx), cx);
        }
        cx.notify();
        true
    }

    pub(super) fn save_inline_qr(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.comment else {
            return;
        };
        let Pending::QrCode(qr) = &draft.pending else {
            return;
        };
        let Some(preview) = &qr.preview else { return };
        match preview.png() {
            Ok(bytes) => {
                self.dispatch(Command::Dismiss, w, cx);
                self.export("QR code.png".into(), bytes, w, cx);
            }
            Err(error) => {
                draft.error = Some(error.to_string());
                cx.notify();
            }
        }
    }

    pub(crate) fn moving_qr_bounds(&self) -> Option<[f64; 4]> {
        let draft = self.comment.as_ref()?;
        let Pending::QrCode(qr) = &draft.pending else {
            return None;
        };
        qr.drag?.moving().then_some(qr.area(draft.anchor).bounds())
    }
}
