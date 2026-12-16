//! The interactive viewer has a shorter lifetime than the document. Opening,
//! inspecting, editing and exporting do not need a pool of background workers.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use craft_pdf::cos::{Document as CosDocument, ObjRef, Object, SaveOptions, write_incremental};

use crate::render::{PageRenderer, RenderPool, RenderRequest, RenderStats, RenderedPage};
use crate::{DocId, Document, EditError, Session, live_scripts};

// Hayro draws widgets in a second pass. On the screen-only copy, give a
// covered field the first-pass paint semantics of a link. Both use /Rect,
// /AP and /AS, ignore NoRotate, and accept live overrides by object ID.
// Keep the original mark dictionaries and their relative order, including
// upright notes on rotated pages. Editing, hit testing, printing and saving
// always use the real widgets, never this private renderer input.
pub(super) fn paint_fields_first(cos: &mut CosDocument, page: ObjRef, covered: &HashSet<ObjRef>) -> Option<()> {
    let obj = cos.get(page);
    let entries = cos.resolve(obj.as_dict()?.get(b"Annots")?);
    let mut fields = Vec::new();
    let mut rest = Vec::new();
    for entry in entries.as_array()? {
        if let Some(r) = entry.as_ref()
            && covered.contains(&r)
        {
            cos.update_dict(r, |d| d.set(b"Subtype".to_vec(), Object::name("Link"))).ok()?;
            fields.push(entry.clone());
        } else {
            rest.push(entry.clone());
        }
    }
    fields.extend(rest);
    baya_pdf_annot::set_annots(cos, page, fields).ok()
}

impl Document {
    pub(super) fn covered_fields(&self) -> BTreeMap<usize, HashSet<ObjRef>> {
        let mut covered = BTreeMap::<usize, HashSet<ObjRef>>::new();
        if self.config.hide_comments || self.form.is_empty() {
            return covered;
        }
        let mut fields = BTreeMap::<usize, Vec<_>>::new();
        for widget in self.form.iter().flat_map(|f| &f.widgets) {
            if !widget.hidden
                && let Some(p) = widget.page
            {
                fields.entry(p).or_default().push(widget);
            }
        }
        for a in &self.info.annotations {
            if !a.is_comment() || !matches!(a.subtype.as_str(), "Ink" | "Text" | "Square") {
                continue;
            }
            let (Some(widgets), Some(info)) = (fields.get(&a.page), self.info.pages.get(a.page)) else { continue };
            let [l, b, r, t] = a.shown(a.rect.map(f64::from), info.rotation);
            for widget in widgets {
                let [x, y, u, v] = widget.rect;
                if l < u && r > x && b < v && t > y {
                    covered.entry(a.page).or_default().insert(widget.obj);
                }
            }
        }
        covered
    }

    fn screen_bytes(&self) -> Arc<Vec<u8>> {
        let affected = self.covered_fields();
        let tiled = self.tiled_notes(None);
        if affected.is_empty() && tiled.is_empty() {
            return self.display.clone();
        }
        crate::guard(|| {
            let base = &self.editor.as_ref()?.cos;
            let mut copy =
                if Arc::ptr_eq(&self.display, &self.bytes) { base.clone() } else { base.open_with_same_credentials(self.display.clone()).ok()? };
            for reference in tiled {
                crate::note_icons::appearance(&mut copy, reference).ok()?;
            }
            let pages = baya_pdf_annot::page_refs(&copy).ok()?;
            for (p, fields) in affected {
                paint_fields_first(&mut copy, *pages.get(p)?, &fields)?;
            }
            write_incremental(&copy, &SaveOptions::default()).ok().map(Arc::new)
        })
        .ok()
        .flatten()
        .unwrap_or_else(|| self.display.clone())
    }

    /// Submit the current viewport. Polling or cancelling a cold document is free.
    /// An empty queue cancels work but retains the parser for the next frame.
    pub fn set_render_queue(&self, requests: Vec<RenderRequest>) {
        if requests.is_empty() && self.renderer.get().is_none() {
            return;
        }
        let pool = self.renderer.get_or_init(|| {
            let workers = std::thread::available_parallelism().map_or(2, usize::from).saturating_sub(1).clamp(1, 4);
            RenderPool::new(self.screen_bytes(), workers, live_scripts::screen_config(self))
        });
        pool.set_queue(requests);
    }

    pub fn try_rendered_page(&self) -> Option<RenderedPage> {
        self.renderer.get()?.try_recv()
    }

    pub fn render_stats(&self) -> RenderStats {
        self.renderer.get().map(RenderPool::stats).unwrap_or_default()
    }

    /// Authorize export before creating a renderer. Use this revision's view and
    /// recovered user password, including when the caller supplied an owner password.
    pub fn export_renderer(&self) -> Result<PageRenderer, EditError> {
        self.check_copying()?;
        let mut config = live_scripts::with_live_view(self, self.config.clone());
        config.reject_oversize = true;
        Ok(PageRenderer::new(self.display.clone(), config))
    }
}

impl Session {
    /// Release background workers and cached rasters when a tab leaves the screen.
    /// Reopening the viewport will reconstruct them from the current revision.
    pub fn suspend_view(&mut self, id: DocId) {
        if let Ok(doc) = self.doc_mut(id) {
            doc.renderer.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Edit, NewAnnotation, NewField, Shape, Style};

    #[test]
    fn old_baya_pdf_tiles_are_refreshed_on_screen_and_persisted_on_edit() {
        let mut session = Session::new();
        let blank = session.create_blank(200., 200., 1).unwrap();
        let mut doc = CosDocument::open(blank).unwrap();
        let shape = Shape::Note { at: [60., 110.], icon: crate::NoteIcon::Star };
        let style = Style { color: [0.; 3], fill: Some([0., 1., 0.]), ..Style::default_for(&shape) };
        crate::comments::add_annotation(
            &mut doc,
            &NewAnnotation { page: 0, shape, style, contents: "Check".into(), author: "".into() },
            &Default::default(),
            false,
        )
        .unwrap();
        let page = doc.get(baya_pdf_annot::page_refs(&doc).unwrap()[0]);
        let annots = doc.resolve(page.as_dict().unwrap().get(b"Annots").unwrap());
        let reference = annots.as_array().unwrap()[0].as_ref().unwrap();
        let obj = doc.get(reference);
        let ap = obj.as_dict().unwrap().get(b"AP").unwrap().as_dict().unwrap().reference(b"N").unwrap();
        let normal = doc.get(ap);
        let Object::Stream(stream) = normal.as_ref() else { panic!("missing icon") };
        let old = b"q 0 1 0 rg 4 0 m 24 0 l 24 24 l 0 24 l 0 4 l 0 1.79 1.79 0 4 0 c h f\n0.8 0 0 0.8 2.4 2.4 cm\nQ";
        doc.set(ap, Object::Stream(craft_pdf::cos::Stream::flate(stream.dict.clone(), old)));
        doc.update_dict(reference, |d| {
            d.remove(b"POXNoteAngle");
        })
        .unwrap();
        let bytes = Arc::new(write_incremental(&doc, &SaveOptions::default()).unwrap());
        let id = session.open("old.pdf", None, bytes.clone(), None).unwrap();
        let source = session.get(id).unwrap();
        assert_eq!(source.tiled_notes(None), vec![reference]);
        let screen = source.screen_bytes();
        assert_ne!(screen, bytes);
        assert_eq!(source.bytes, bytes);
        let (_, mark) = source.annotation_drag_job(0, 0, 4.).unwrap()().unwrap();
        assert_eq!(mark.rgba[(4 * 93 * mark.width as usize + 4 * 63) * 4 + 3], 0);
        session.apply(id, Edit::MoveAnnotation { page: 0, index: 0, dx: 10., dy: 0. }).unwrap();
        assert!(session.get(id).unwrap().tiled_notes(None).is_empty());
        session.undo(id).unwrap();
        assert_eq!(session.get(id).unwrap().tiled_notes(None), vec![reference]);
    }

    #[test]
    fn rotated_note_over_field_paints_at_the_same_pixels_as_its_drag_layer() {
        let mut session = Session::new();
        let blank = session.create_blank(200., 300., 1).unwrap();
        let id = session.open_new("upright.pdf", blank).unwrap();
        let shape = Shape::Note { at: [90., 150.], icon: crate::NoteIcon::Star };
        session
            .apply(
                id,
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    style: Style::default_for(&shape),
                    shape,
                    contents: "Review".into(),
                    author: String::new(),
                }),
            )
            .unwrap();
        session
            .apply(
                id,
                Edit::AddField { page: 0, rect: [50., 105., 150., 195.], kind: NewField::Text { multiline: false }, name: Some("Visitor".into()) },
            )
            .unwrap();
        for _ in 0..4 {
            session.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
            let doc = session.get(id).unwrap();
            let screen = doc.screen_bytes();
            assert!(!Arc::ptr_eq(&screen, &doc.display));
            let view = PageRenderer::new(screen, live_scripts::screen_config(doc)).render(RenderRequest { page: 0, scale: 2., ..Default::default() });
            let (_, mark) = doc.annotation_drag_job(0, 0, 2.).unwrap()().unwrap();
            assert_eq!((view.width, view.height), (mark.width, mark.height));
            let mut opaque = 0;
            for (display, drag) in view.rgba.as_chunks::<4>().0.iter().zip(mark.rgba.as_chunks::<4>().0) {
                if drag[3] == 255 {
                    assert_eq!(display, drag, "rotation {}", doc.info.pages[0].rotation);
                    opaque += 1;
                }
            }
            assert!(opaque > 30);
        }
    }

    #[test]
    fn overlapping_marks_stay_above_widgets_during_drag_and_after_drop() {
        let mut session = Session::new();
        let blank = session.create_blank(200., 300., 1).unwrap();
        let id = session.open_new("overlap.pdf", blank).unwrap();
        let rect = [20., 210., 180., 232.];
        // Even when the form widget comes later in /Annots it must not obscure the mark.
        session
            .apply(
                id,
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    shape: Shape::Rectangle { rect: [60., 70., 120., 110.] },
                    style: Style { color: [1., 0., 0.], fill: Some([1., 0., 0.]), opacity: 1., ..Style::default() },
                    author: String::new(),
                    contents: String::new(),
                }),
            )
            .unwrap();
        session.apply(id, Edit::AddField { page: 0, rect, kind: NewField::Text { multiline: false }, name: Some("Visitor".into()) }).unwrap();
        let doc = session.get(id).unwrap();
        assert!(Arc::ptr_eq(&doc.screen_bytes(), &doc.display));
        session.apply(id, Edit::MoveAnnotation { page: 0, index: 0, dx: 0., dy: 130. }).unwrap();
        let doc = session.get(id).unwrap();
        let request = RenderRequest { page: 0, scale: 1., ..Default::default() };
        let pixel = |r: &RenderedPage| {
            assert!(r.error.is_none(), "{:?}", r.error);
            let pos = ((300 - 220) * r.width as usize + 80) * 4;
            r.rgba[pos..pos + 4].to_vec()
        };
        let view = PageRenderer::new(doc.screen_bytes(), live_scripts::screen_config(doc)).render(request);
        assert_eq!(pixel(&view), [255, 0, 0, 255]);
        let (background, mark) = doc.annotation_drag_job(0, 0, 1.).unwrap()().unwrap();
        assert_ne!(pixel(&background), pixel(&view));
        assert_eq!(pixel(&mark), pixel(&view));
        let mut reopened = Session::new();
        let saved = reopened.open("saved.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let doc = reopened.get(saved).unwrap();
        assert_eq!(doc.form.len(), 1);
        assert_eq!(doc.form[0].widgets[0].rect, rect);
        assert!(doc.info.annotations.iter().any(|a| a.index == 0 && a.subtype == "Square"));
        assert_eq!(pixel(&PageRenderer::new(doc.screen_bytes(), live_scripts::screen_config(doc)).render(request)), pixel(&view));
    }

    #[test]
    fn only_an_active_view_runs_workers() {
        let mut session = Session::new();
        let blank = session.create_blank(100., 200., 1).unwrap();
        let id = session.open_new("test.pdf", blank).unwrap();
        let doc = session.get(id).unwrap();
        doc.set_render_queue(vec![]);
        assert!(doc.try_rendered_page().is_none());
        assert_eq!(doc.export_renderer().unwrap().page_count(), 1);
        assert!(doc.renderer.get().is_none());
        doc.set_render_queue(vec![RenderRequest::default()]);
        assert!(doc.renderer.get().is_some());
        session.suspend_view(id);
        let doc = session.get(id).unwrap();
        assert!(doc.renderer.get().is_none());
        doc.set_render_queue(vec![RenderRequest::default()]);
        session.apply(id, Edit::RotatePages { pages: vec![0], degrees: 90 }).unwrap();
        let doc = session.get(id).unwrap();
        assert!(doc.renderer.get().is_none());
        assert!(doc.try_rendered_page().is_none());
        assert_eq!(doc.info.pages[0].width, 200.);
    }
}
