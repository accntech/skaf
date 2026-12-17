//! Plan and render both on-page insertion and replacement against a private snapshot.
//! The UI commits the exact plan it previewed, including any following paragraphs it moved.
use crate::{
    AddedText, BlockStyle, DocId, Document, Edit, EditError, FontFamily, FramedText, ObjectKind, ObjectTarget, Session, TextBlock, TextFrame, guard,
};
use baya_pdf_render::{PageRenderer, RenderRequest, RenderedPage, RequestKind};
use std::sync::Arc;

type Rect = [f64; 4];

pub struct ParagraphRequest {
    pub page: usize,
    /// None inserts a new text block. Its box is in displayed, bottom-left coordinates.
    pub block: Option<usize>,
    pub box_rect: Rect,
    /// Optional fixed box in PDF user coordinates.
    pub frame: Option<TextFrame>,
    pub text: String,
    pub style: BlockStyle,
    pub reflow: bool,
    /// Replacement resource names and the font data the editor explicitly selected.
    pub imports: Vec<(String, Arc<Vec<u8>>)>,
}

/// Keep the original paragraph source while successive formatting choices
/// replace its rendering. A committed underline is a page stroke, so replaying
/// the complete style on the original also removes decorations that were toggled off.
pub struct ParagraphSource {
    doc: DocId,
    generation: u64,
    original: craft_pdf::cos::Document,
    current: craft_pdf::cos::ReadState,
}

pub struct PreparedParagraph {
    doc: DocId,
    generation: u64,
    expected: craft_pdf::cos::ReadState,
    edit: Edit,
    result: craft_pdf::cos::Document,
}

impl ParagraphSource {
    fn matches(&self, doc: &Document) -> bool {
        doc.id == self.doc && doc.edit_generation() == self.generation && doc.editor.as_ref().is_some_and(|editor| self.current.matches(&editor.cos))
    }

    fn advance(&mut self, doc: &Document) {
        if let Some(editor) = &doc.editor {
            self.generation = doc.edit_generation();
            self.current = editor.cos.read_state();
        }
    }
}

const FORMAT_TEXT: &str = "Format text";

impl Session {
    pub fn commit_paragraph(&mut self, source: &mut ParagraphSource, prepared: PreparedParagraph, formatting: bool) -> Result<(), EditError> {
        let doc = self.get(source.doc).ok_or(EditError::NoDocument)?;
        if !source.matches(doc)
            || prepared.doc != source.doc
            || prepared.generation != source.generation
            || !doc.editor.as_ref().is_some_and(|editor| prepared.expected.matches(&editor.cos))
        {
            return Err(EditError::Invalid("The page changed while formatting the paragraph.".into()));
        }
        let id = source.doc;
        let label = if formatting { FORMAT_TEXT } else { "Edit paragraph" };
        let edit = Edit::Batch { label: label.into(), edits: vec![prepared.edit] };
        let Some(mut begun) = self.begin_edit(id, edit)? else {
            return Err(EditError::Invalid("The text edit could not be prepared.".into()));
        };
        begun.next = prepared.result;
        self.finish_edit(id, begun, Ok(()))?;
        source.advance(self.get(id).ok_or(EditError::NoDocument)?);
        Ok(())
    }

    pub fn step_paragraph_history(&mut self, source: &mut ParagraphSource, undo: bool) -> Result<(), EditError> {
        let doc = self.get(source.doc).ok_or(EditError::NoDocument)?;
        let next = if undo { doc.can_undo() } else { doc.can_redo() };
        if !source.matches(doc) || next != Some(FORMAT_TEXT) {
            return Err(EditError::Invalid("The paragraph's formatting history changed.".into()));
        }
        let id = source.doc;
        if undo {
            self.undo(id)?;
        } else {
            self.redo(id)?;
        }
        source.advance(self.get(id).ok_or(EditError::NoDocument)?);
        Ok(())
    }
}

pub struct ParagraphPreview {
    pub edit: Edit,
    pub rendered: RenderedPage,
    pub bounds: Option<Rect>,
    pub overflow: bool,
    pub moved: Vec<usize>,
    /// Post-edit ordering and bounds, for immediate hit testing on the previewed page.
    pub blocks: Vec<TextBlock>,
    pub frames: Vec<Option<TextFrame>>,
    pub prepared: PreparedParagraph,
}

fn overlap(a: Rect, b: Rect) -> bool {
    a[0].max(b[0]) + 0.75 < a[2].min(b[2]) && a[1].max(b[1]) + 0.75 < a[3].min(b[3])
}

// Preserve the gaps between a sequence of paragraphs. Stop at a column boundary,
// untouched whitespace or a fixed obstacle. Never push content onto another page.
fn flow(blocks: &[TextBlock], index: usize, bounds: Rect, floor: f64, obstacles: &[Rect]) -> Option<(Vec<usize>, f64)> {
    let source = blocks.get(index)?;
    let before = source.rect;
    let down = before[1] - bounds[1];
    if down < 1. || !down.is_finite() || source.rotation.abs() > 0.1 || source.invisible || (before[0] - bounds[0]).abs() > 1. {
        return None;
    }
    let mut below = blocks
        .iter()
        .enumerate()
        .filter(|(i, b)| *i != index && b.rect[3] <= before[1] + 1. && b.rect[0] < bounds[2] && b.rect[2] > bounds[0])
        .collect::<Vec<_>>();
    below.sort_by(|a, b| b.1.rect[3].total_cmp(&a.1.rect[3]));
    let mut moved = Vec::new();
    let mut previous = bounds;
    for (i, b) in below {
        if b.rect[3] + 1. < previous[1] {
            break;
        }
        if b.rect[0].max(previous[0]) + 0.75 >= b.rect[2].min(previous[2]) {
            continue;
        }
        if b.rotation.abs() > 0.1
            || b.invisible
            || (b.rect[0] - before[0]).abs() > (source.size * 1.5).max(24.)
            || b.rect[1] - down < floor
            || moved.len() >= 250
        {
            return None;
        }
        let moved_rect = [b.rect[0], b.rect[1] - down, b.rect[2], b.rect[3] - down];
        if obstacles.iter().any(|r| overlap(*r, moved_rect) || overlap(*r, b.rect)) {
            return None;
        }
        previous = moved_rect;
        moved.push(i);
    }
    for &i in &moved {
        let [x, y, r, t] = blocks[i].rect;
        if blocks
            .iter()
            .enumerate()
            .any(|(j, b)| j != index && !moved.contains(&j) && overlap([x, y - down, r, t - down], b.rect) && !overlap(blocks[i].rect, b.rect))
        {
            return None;
        }
    }
    (!moved.is_empty()).then_some((moved, down))
}

impl Document {
    pub fn paragraph_source(&self) -> Option<ParagraphSource> {
        let editor = self.editor.as_ref()?;
        Some(ParagraphSource { doc: self.id, generation: self.edit_generation(), original: editor.cos.clone(), current: editor.cos.read_state() })
    }

    pub fn paragraph_job(
        &self,
        request: ParagraphRequest,
        scale: f32,
    ) -> Result<impl FnOnce() -> Result<ParagraphPreview, String> + Send + 'static, String> {
        self.paragraph_job_while(request, scale, || true)
    }

    /// Prepare a preview on a snapshot. Stop between expensive stages once the draft is obsolete.
    pub fn paragraph_job_while(
        &self,
        request: ParagraphRequest,
        scale: f32,
        current: impl Fn() -> bool + Send + 'static,
    ) -> Result<impl FnOnce() -> Result<ParagraphPreview, String> + Send + 'static, String> {
        self.paragraph_job_with_raster(request, scale, current, |_, _, _| Ok(()))
    }

    /// Deliver the preview pixels, painted PDF bounds and whether other paragraphs moved before extracting the text layer.
    pub fn paragraph_job_with_raster(
        &self,
        request: ParagraphRequest,
        scale: f32,
        current: impl Fn() -> bool + Send + 'static,
        raster_ready: impl FnOnce(&RenderedPage, Option<Rect>, bool) -> Result<(), String> + Send + 'static,
    ) -> Result<impl FnOnce() -> Result<ParagraphPreview, String> + Send + 'static, String> {
        self.paragraph_job_from(None, request, scale, current, raster_ready)
    }

    pub fn paragraph_job_from(
        &self,
        source: Option<&ParagraphSource>,
        request: ParagraphRequest,
        scale: f32,
        current: impl Fn() -> bool + Send + 'static,
        raster_ready: impl FnOnce(&RenderedPage, Option<Rect>, bool) -> Result<(), String> + Send + 'static,
    ) -> Result<impl FnOnce() -> Result<ParagraphPreview, String> + Send + 'static, String> {
        let editor = self.editor.as_ref().ok_or("This document cannot be edited.")?;
        let mut cos = match source {
            Some(source) if source.matches(self) => source.original.clone(),
            Some(_) => return Err("The page changed while formatting the paragraph.".into()),
            None => editor.cos.clone(),
        };
        let doc = self.id;
        let generation = self.edit_generation();
        let expected = editor.cos.read_state();
        let info = self.info.pages.get(request.page).ok_or("The page is unavailable.")?.clone();
        let config = self.config.clone();
        let mut obstacles: Vec<_> =
            self.form.iter().flat_map(|f| &f.widgets).filter(|w| !w.hidden && w.page == Some(request.page)).map(|w| w.rect).collect();
        obstacles.extend(self.info.links.iter().filter(|l| l.page == request.page).map(|l| l.rect.map(f64::from)));
        // Moving just the glyphs would leave links and markup attached to empty space.
        obstacles.extend(self.info.annotations.iter().filter(|a| a.page == request.page).map(|a| a.rect.map(f64::from)));
        Ok(move || {
            guard(|| {
                let check_current = || current().then_some(()).ok_or("The text preview was superseded.");
                check_current()?;
                let ParagraphRequest { page, block, box_rect, frame, text, mut style, reflow, imports } = request;
                let mut edits = vec![];
                let mut moved = vec![];
                let mut edited_blocks = None;
                let crop = info.crop.map(f64::from);
                let run = |cos: &mut craft_pdf::cos::Document, edit: &Edit| -> Result<(), String> {
                    if let Some(p) = cos.permissions() {
                        crate::edit::check_permission(edit, &p).map_err(|e| e.to_string())?;
                    }
                    crate::session::run_checked_edit(cos, edit, &mut crate::edit::EditCtx::new(None, 0)).map_err(|e| e.to_string())
                };
                for (placeholder, bytes) in imports {
                    if !style.ranges.iter().any(|s| s.resource.as_ref() == Some(&placeholder)) && style.resource.as_ref() != Some(&placeholder) {
                        continue;
                    }
                    let mut trial = cos.clone();
                    let resource = baya_pdf_edit::text::register_text_font(&mut trial, page, &bytes).map_err(|e| e.to_string())?;
                    let edit = Edit::RegisterTextFont { page, bytes };
                    run(&mut cos, &edit)?;
                    edits.push(edit);
                    for r in std::iter::once(&mut style.resource).chain(style.ranges.iter_mut().map(|r| &mut r.resource)) {
                        if r.as_ref() == Some(&placeholder) {
                            *r = Some(resource.clone());
                        }
                    }
                }
                let mut bounds = None;
                let mut target = block;
                let frame = frame.filter(|_| !text.trim().is_empty());
                let framed = |edit, original_rotation| match frame {
                    Some(frame) => Edit::FramedText(FramedText { edit: Box::new(edit), frame, original_rotation }),
                    None => edit,
                };
                if target.is_none() {
                    if text.trim().is_empty() {
                        return Err("Type some text on the page first.".into());
                    }
                    let (family, bold, italic) = style.family.unwrap_or((FontFamily::Helvetica, style.bold.unwrap_or(false), false));
                    let rich = !style.ranges.is_empty() || style.underline == Some(true);
                    let add = AddedText {
                        rect: box_rect,
                        text: text.clone(),
                        family,
                        bold,
                        italic,
                        size: style.size.unwrap_or(14.),
                        color: style.color.unwrap_or([0.; 3]),
                        // The rich-text pass aligns within the full box from the inserted text's
                        // origin. Keep that origin at the left edge until the final glyph run.
                        align: if rich { crate::TextAlign::Left } else { style.align.unwrap_or(crate::TextAlign::Left) },
                        font_resource: style.resource.clone(),
                        ..Default::default()
                    };
                    let [x, y, right, top] = crate::added_text_rect(&add);
                    let a = info.view_to_user_f64(x, f64::from(info.height) - top);
                    let b = info.view_to_user_f64(right, f64::from(info.height) - y);
                    let rect = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
                    bounds = Some(rect);
                    let old = if rich { baya_pdf_edit::text_blocks(&cos, page).map_err(|e| e.to_string())? } else { vec![] };
                    let add = Edit::AddText { page, text: add };
                    let edit = if rich { add } else { framed(add, f64::from(info.rotation)) };
                    run(&mut cos, &edit)?;
                    edits.push(edit);
                    if rich {
                        let blocks = baya_pdf_edit::text_blocks(&cos, page).map_err(|e| e.to_string())?;
                        let normal = |s: &str| s.split_whitespace().collect::<String>();
                        let expected = normal(&text);
                        target = blocks
                            .iter()
                            .enumerate()
                            .rev()
                            .find(|(_, b)| {
                                overlap(rect, b.rect)
                                    && normal(&b.editor_text) == expected
                                    && !old.iter().any(|o| o.rect == b.rect && o.editor_text == b.editor_text)
                            })
                            .map(|(i, _)| i);
                        if target.is_none() {
                            return Err("Cannot isolate the new text here. Move the box clear of nearby text or widen it.".into());
                        }
                        style.offset = None;
                        style.width = Some(right - x);
                    }
                }
                if let Some(mut index) = target {
                    let source_session = baya_pdf_edit::text::TextSession::open(&cos, page, index).map_err(|e| e.to_string())?;
                    let blocks = source_session.blocks();
                    let source = source_session.source();
                    if frame.is_some() && source.invisible {
                        return Err("Text on a scanned image cannot be transformed independently of the scan.".into());
                    }
                    if source.invisible
                        && style.cover.is_none()
                        && let Some((paper, ink)) = crate::scan_colours::sample(&cos, &info, page, source)
                    {
                        style.changed_words_only = style == BlockStyle::default();
                        style.cover = Some(paper);
                        style.color = style.color.or(Some(ink));
                    }
                    let can_reflow = reflow
                        && block.is_some()
                        && style.offset.is_none()
                        && frame.is_none_or(|f| f.rotation.abs() < 0.001)
                        && !source.invisible
                        && info.rotation == 0;
                    let trial = if frame.is_none() && (text != source.editor_text || style != BlockStyle::default()) {
                        // Measure the actual checked rewrite. Keep it if reflow leaves the other blocks in place.
                        let mut trial = cos.clone();
                        let edit = Edit::EditTextBlock { page, block: index, text: text.clone(), style: style.clone() };
                        run(&mut trial, &edit)?;
                        check_current()?;
                        let (layout, blocks) = source_session.layout_and_blocks_after_rewrite(&trial).map_err(|e| e.to_string())?;
                        bounds = layout.draft_rect;
                        Some((trial, edit, blocks))
                    } else if frame.is_none() || (can_reflow && source.rotation.abs() <= 0.001) {
                        bounds = source_session.layout(&text, &style).map_err(|e| e.to_string())?.draft_rect;
                        None
                    } else {
                        // Without reflow, the final frame bounds come from the written page.
                        bounds = None;
                        None
                    };
                    check_current()?;
                    if can_reflow
                        && let Some(box_after) = bounds
                        && box_after[1] < source.rect[1] - 1.
                    {
                        obstacles.extend(baya_pdf_edit::page_images(&cos, page).unwrap_or_default().iter().filter_map(|im| im.visible_rect));
                        if let Some((following, down)) = flow(blocks, index, box_after, crop[1], &obstacles) {
                            let locked = crate::content_lock::text_lock_test(&cos, page);
                            if following.iter().any(|&i| locked(blocks[i].rect)) {
                                return Err("Unlock the paragraph below or expand this box in another direction.".into());
                            }
                            let inventory = baya_pdf_edit::editable_objects(&cos, page).unwrap_or_default();
                            let objects = following
                                .iter()
                                .map(|&i| {
                                    let block = &blocks[i];
                                    inventory
                                        .iter()
                                        .find(|o| match o.target.kind {
                                            ObjectKind::Text => o.target.index == i && o.rect == block.rect,
                                            ObjectKind::Added => {
                                                o.text.as_ref().is_some_and(|s| s == &block.editor_text) && overlap(o.rect, block.rect)
                                            }
                                            ObjectKind::Image => false,
                                        })
                                        .map(|o| o.target)
                                })
                                .collect::<Option<Vec<ObjectTarget>>>();
                            let mut trial = cos.clone();
                            if let Some(objects) = objects
                                && baya_pdf_edit::move_objects(&mut trial, page, &objects, [0., -down]).is_ok()
                                && let Some(new_index) = baya_pdf_edit::text_blocks(&trial, page)
                                    .ok()
                                    .and_then(|v| v.iter().position(|b| b.rect == source.rect && b.editor_text == source.editor_text))
                            {
                                let edit = Edit::MoveObjects { page, objects, offset: [0., -down] };
                                run(&mut cos, &edit)?;
                                edits.push(edit);
                                index = new_index;
                                moved = following;
                            }
                        }
                    }
                    if moved.is_empty()
                        && let Some((trial, edit, blocks)) = trial
                    {
                        cos = trial;
                        edits.push(edit);
                        edited_blocks = Some(blocks);
                    } else {
                        // Write the entire paragraph in one scope, even when all its text stayed the same.
                        if frame.is_some() {
                            style.offset.get_or_insert([0.; 2]);
                        }
                        let edit = framed(Edit::EditTextBlock { page, block: index, text, style }, source.rotation);
                        run(&mut cos, &edit)?;
                        edits.push(edit);
                    }
                }
                check_current()?;
                let edit = if edits.len() == 1 { edits.remove(0) } else { Edit::Batch { label: "Edit paragraph".to_string(), edits } };
                let blocks = match edited_blocks {
                    Some(blocks) => blocks,
                    None => baya_pdf_edit::text_blocks(&cos, page).map_err(|e| e.to_string())?,
                };
                let frames = crate::text_frame::frames(&cos, page, &blocks);
                if let Some(frame) = frame {
                    // Measure the painted text after the rotation, including wrapped rows.
                    let same_frame = |saved: &TextFrame| {
                        saved.center.iter().zip(frame.center).all(|(x, y)| (x - y).abs() < 0.001)
                            && saved.size.iter().zip(frame.size).all(|(x, y)| (x - y).abs() < 0.001)
                            && (saved.rotation - frame.rotation).abs() < 0.001
                    };
                    bounds = blocks
                        .iter()
                        .zip(&frames)
                        .filter(|(_, f)| f.as_ref().is_some_and(same_frame))
                        .map(|(b, _)| b.rect)
                        .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
                    if bounds.is_none() {
                        return Err("Could not verify the text box after the transformation.".into());
                    }
                }
                let overflow = bounds.is_some_and(|r| r[0] < crop[0] - 0.5 || r[1] < crop[1] - 0.5 || r[2] > crop[2] + 0.5 || r[3] > crop[3] + 0.5);
                check_current()?;
                let bytes = Arc::new(craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).map_err(|e| e.to_string())?);
                check_current()?;
                let mut renderer = PageRenderer::new(bytes, config);
                let mut rendered = renderer.render(RenderRequest { page, scale, ..Default::default() });
                if let Some(error) = rendered.error.take() {
                    return Err(error);
                }
                check_current()?;
                raster_ready(&rendered, bounds, !moved.is_empty())?;
                check_current()?;
                rendered.text = renderer.render(RenderRequest { page, kind: RequestKind::Text, ..Default::default() }).text;
                let prepared = PreparedParagraph { doc, generation, expected, edit: edit.clone(), result: cos };
                Ok(ParagraphPreview { edit, rendered, bounds, overflow, moved, blocks, frames, prepared })
            })?
        })
    }
}

impl Document {
    /// Resolve embedded choices on a worker. Font programs stay out of the UI inventory.
    pub fn text_editor_font_choices_job(&self, page: usize) -> Option<impl FnOnce() -> Vec<(String, String)> + Send + 'static> {
        let cos = self.editor.as_ref()?.cos.clone();
        Some(move || {
            guard(|| {
                baya_pdf_edit::text::text_editor_fonts(&cos, page).unwrap_or_default().into_iter().map(|font| (font.resource, font.face)).collect()
            })
            .unwrap_or_default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RangeStyle, Session};
    fn request(block: Option<usize>, text: &str) -> ParagraphRequest {
        ParagraphRequest {
            page: 0,
            block,
            text: text.to_owned(),
            box_rect: [32., 220., 270., 243.],
            frame: None,
            style: BlockStyle::default(),
            reflow: true,
            imports: vec![],
        }
    }
    fn word_style() -> RangeStyle {
        RangeStyle {
            range: 0..4,
            family: Some((FontFamily::Times, true, true)),
            size: Some(17.),
            color: Some([0.3, 0.1, 0.7]),
            underline: Some(true),
            resource: None,
            char_spacing: None,
            scale: None,
        }
    }
    #[test]
    fn formatting_a_new_box_keeps_the_chosen_alignment() {
        let mut session = Session::new();
        let blank = session.create_blank(300., 400., 1).unwrap();
        let id = session.open("aligned.pdf", None, blank, None).unwrap();
        let doc = session.get(id).unwrap();
        for (align, fraction) in [(crate::TextAlign::Left, 0.), (crate::TextAlign::Center, 0.5), (crate::TextAlign::Right, 1.)] {
            let mut req = request(None, "Site visit");
            req.style.align = Some(align);
            req.style.underline = Some(true);
            let p = doc.paragraph_job(req, 1.).unwrap()().unwrap();
            let [left, _, right, _] = p.blocks.iter().find(|block| block.text == "Site visit").unwrap().rect;
            let delta = left - (32. + fraction * (270. - 32. - (right - left)));
            assert!(delta.abs() < 1., "{align:?} underlined text shifted by {delta} pt");
        }
    }

    #[test]
    fn insert_rich_text_then_reopen_and_replace() {
        let mut session = Session::new();
        let blank = session.create_blank(300., 400., 1).unwrap();
        let id = session.open("new.pdf", None, blank, None).unwrap();
        let mut req = request(None, "Trip report");
        req.style.ranges = vec![word_style()];
        let p = session.get(id).unwrap().paragraph_job(req, 1.).unwrap()().unwrap();
        assert!(!p.overflow);
        session.apply(id, p.edit).unwrap();
        let saved = session.open("saved.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let d = session.get(saved).unwrap();
        let lines = d.text_lines(0);
        assert!(lines.iter().any(|s| s.text.contains("Trip") && s.bold && s.italic && s.color[2] > 0.6), "{lines:?}");
        assert!(lines.iter().any(|s| s.text.contains("report") && !s.bold));
        let index = d.text_blocks(0).iter().position(|s| s.text.contains("report")).unwrap();
        let mut req = request(Some(index), "Trip revised");
        req.style.offset = Some([15., -30.]);
        let p = d.paragraph_job(req, 1.).unwrap()().unwrap();
        session.apply(saved, p.edit).unwrap();
        assert!(session.get(saved).unwrap().text_lines(0).iter().any(|s| s.text.contains("revised")));
        session.undo(saved).unwrap();
        assert!(session.get(saved).unwrap().text_blocks(0).iter().any(|s| s.text.contains("report")));
    }

    #[test]
    fn character_deletion_previews_the_checked_rewrite() {
        let mut session = Session::new();
        let blank = session.create_blank(300., 400., 1).unwrap();
        let id = session.open("delete-character.pdf", None, blank, None).unwrap();
        for (value, y) in [("ABCD", 350.), ("Neighbor", 300.)] {
            let text = AddedText { rect: [30., y - 22., 270., y], text: value.into(), ..Default::default() };
            session.apply(id, Edit::AddText { page: 0, text }).unwrap();
        }
        let doc = session.get(id).unwrap();
        let index = doc.text_blocks(0).iter().position(|block| block.text == "ABCD").unwrap();
        let bounds = doc.text_edit_layout(0, index, "ACD", &BlockStyle::default()).unwrap().draft_rect;
        let raster_delivered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let delivered = raster_delivered.clone();
        let preview = doc
            .paragraph_job_with_raster(
                request(Some(index), "ACD"),
                1.,
                || true,
                move |page, painted, reflowed| {
                    assert!(!page.rgba.is_empty() && page.text.is_none());
                    assert_eq!(painted, bounds);
                    assert!(!reflowed);
                    delivered.store(true, std::sync::atomic::Ordering::Relaxed);
                    Ok(())
                },
            )
            .unwrap()()
        .unwrap();
        assert!(raster_delivered.load(std::sync::atomic::Ordering::Relaxed));
        assert_eq!(preview.bounds, bounds);
        assert!(preview.moved.is_empty());
        assert!(preview.rendered.text.as_ref().unwrap().plain_text().contains("ACD"));
        assert_eq!(doc.text_blocks(0)[index].text, "ABCD");
        session.apply(id, preview.edit).unwrap();
        assert_eq!(session.get(id).unwrap().text_blocks(0), preview.blocks);
    }

    #[test]
    fn paragraph_growth_moves_following_text_in_one_undo_step() {
        let mut s = Session::new();
        let blank = s.create_blank(300., 400., 1).unwrap();
        let id = s.open("flow.pdf", None, blank, None).unwrap();
        for (word, y) in [("Title", 360.), ("Next", 313.), ("Further", 271.)] {
            s.apply(
                id,
                Edit::AddText { page: 0, text: AddedText { rect: [30., y - 24., 270., y], text: word.into(), size: 14., ..Default::default() } },
            )
            .unwrap();
        }
        let d = s.get(id).unwrap();
        let blocks = d.text_blocks(0);
        let first = blocks.iter().position(|b| b.text == "Title").unwrap();
        let second = blocks.iter().position(|b| b.text == "Next").unwrap();
        let mut req = request(Some(first), "One\nTwo\nThree\nFour");
        req.style.width = Some(175.);
        let p = d.paragraph_job(req, 1.).unwrap()().unwrap();
        let anchored = blocks[second].rect;
        assert_eq!(flow(&blocks, first, p.bounds.unwrap(), 0., &[anchored]), None, "a link or markup pins its original paragraph");
        assert!(p.blocks.iter().any(|b| b.text == "Next" && b.rect[3] < anchored[3]));
        assert!(p.moved.contains(&second), "before={blocks:?}, after={:?}, moved={:?}", p.bounds, p.moved);
        s.apply(id, p.edit).unwrap();
        let saved = s.open("copy.pdf", None, s.save_bytes(id).unwrap(), None).unwrap();
        let lines = s.get(saved).unwrap().text_lines(0);
        let next = lines.iter().find(|s| s.text == "Next").unwrap();
        assert!(next.rect[3] < p.bounds.unwrap()[1]);
        s.undo(id).unwrap();
        assert_eq!(s.get(id).unwrap().text_blocks(0), blocks);
    }
}
