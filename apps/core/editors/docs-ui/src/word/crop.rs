//! A crop is a draft over the uncropped picture. Only Apply edits the document.
use super::*;
use serde_json::{Value, json};
use skaf_docs::doc::para::InlineObject;

pub(super) const RATIOS: [(&str, Option<f32>); 4] = [
    ("Freeform", None),
    ("1:1", Some(1.)),
    ("4:3", Some(4. / 3.)),
    ("16:9", Some(16. / 9.)),
];

#[derive(Default)]
pub(super) enum CropState {
    #[default]
    Idle,
    Draft(CropSession),
    Dragging {
        draft: CropSession,
        drag: picture::canvas::CropDrag,
    },
}

impl CropState {
    pub(super) fn draft(&self) -> Option<&CropSession> {
        match self {
            Self::Idle => None,
            Self::Draft(draft) | Self::Dragging { draft, .. } => Some(draft),
        }
    }

    pub(super) fn draft_mut(&mut self) -> Option<&mut CropSession> {
        match self {
            Self::Idle => None,
            Self::Draft(draft) | Self::Dragging { draft, .. } => Some(draft),
        }
    }

    pub(super) fn drag(&self) -> Option<&picture::canvas::CropDrag> {
        match self {
            Self::Dragging { drag, .. } => Some(drag),
            _ => None,
        }
    }
    pub(super) fn start_drag(&mut self, drag: picture::canvas::CropDrag) {
        if let Some(draft) = self.finish() {
            *self = Self::Dragging { draft, drag };
        }
    }
    pub(super) fn end_drag(&mut self) {
        if matches!(self, Self::Dragging { .. })
            && let Some(draft) = self.finish()
        {
            *self = Self::Draft(draft);
        }
    }
    pub(super) fn reveal_source(&mut self) -> bool {
        let Some(draft) = self.draft_mut() else {
            return false;
        };
        match std::mem::replace(&mut draft.canvas, SourceCanvas::Revealed) {
            SourceCanvas::Unrevealed => true,
            SourceCanvas::Revealed => false,
        }
    }
    fn finish(&mut self) -> Option<CropSession> {
        match std::mem::take(self) {
            Self::Idle => None,
            Self::Draft(draft) | Self::Dragging { draft, .. } => Some(draft),
        }
    }
}

enum SourceCanvas {
    Unrevealed,
    Revealed,
}

pub(super) struct CropSession {
    canvas: SourceCanvas,
    revision: u64,
    selection: skaf_docs::Selection,
    original: [f32; 4],
    full: [f32; 2],
    offsets: [f32; 4],
    pub(super) ratio: Option<f32>,
    source: Option<Rc<WordPreview>>,
    overflow: Option<(u32, Arc<RenderImage>)>,
}

impl CropSession {
    fn valid(&self, tab: &WordTab) -> bool {
        self.revision == tab.session.rev()
            && self.selection == tab.session.sel
            && tab.inspector
            && tab.panel == DocsPanel::Picture
            && tab.command_enabled("picture.crop")
    }

    fn params(&self, [left, top, right, bottom]: [f32; 4]) -> Value {
        json!({"left":left, "top":top, "right":right, "bottom":bottom,
            "width": self.full[0]*(1.-left-right), "height": self.full[1]*(1.-top-bottom)})
    }

    pub(super) fn reset(&mut self) {
        self.ratio = None;
        self.offsets = [0.; 4];
    }

    pub(super) fn supports(&self, ratio: Option<f32>) -> bool {
        ratio.is_none_or(|ratio| (0.05..=20.).contains(&(ratio * self.full[1] / self.full[0])))
    }

    pub(super) fn preset(&mut self, ratio: Option<f32>) {
        self.ratio = ratio;
        if let Some(ratio) = ratio {
            // Ratios are physical, but offsets are fractions of each source axis.
            let k = ratio * self.full[1] / self.full[0];
            let x = (1. - k).clamp(0., 0.95) / 2.;
            let y = (1. - k.recip()).clamp(0., 0.95) / 2.;
            self.offsets = [x, y, x, y];
        }
    }

    pub(super) fn set_edge(&mut self, edge: usize, value: f32) {
        self.offsets[edge] = value;
        self.ratio = None;
    }

    fn drag(&self, start: [f32; 4], grip: [i8; 2], delta: [f32; 2]) -> [f32; 4] {
        if delta == [0.; 2] {
            return start;
        }
        let mut next = start;
        if grip == [0, 0] {
            for i in 0..2 {
                let shift = delta[i].clamp(-start[i], start[i + 2]);
                next[i] += shift;
                next[i + 2] -= shift;
            }
            return next;
        }
        // Anchor the opposite corner. For a side handle, expand the other axis
        // symmetrically about its center. Keep at least 5% on both axes.
        let size = [1. - start[0] - start[2], 1. - start[1] - start[3]];
        let mut span = size;
        for i in 0..2 {
            span[i] += f32::from(grip[i]) * delta[i];
        }
        if self.ratio.is_some() {
            let limit = |i: usize| match grip[i] {
                -1 => 1. - start[i + 2],
                1 => 1. - start[i],
                _ => size[i] + 2. * start[i].min(start[i + 2]),
            };
            let axis = if grip[0] == 0
                || (grip[1] != 0 && delta[1].abs() / size[1] > delta[0].abs() / size[0])
            {
                1
            } else {
                0
            };
            let min = 0.05 / size[0].min(size[1]);
            let max = (limit(0) / size[0]).min(limit(1) / size[1]);
            let scale = (span[axis] / size[axis]).clamp(min.min(max), max);
            span = size.map(|n| n * scale);
        }
        for i in 0..2 {
            match grip[i] {
                -1 => {
                    next[i] = (1. - start[i + 2] - span[i]).clamp(0., (0.95 - start[i + 2]).max(0.))
                }
                1 => next[i + 2] = (1. - start[i] - span[i]).clamp(0., (0.95 - start[i]).max(0.)),
                _ => {
                    let inset = (size[i] - span[i]) / 2.;
                    next[i] = (start[i] + inset).max(0.);
                    next[i + 2] = (start[i + 2] + inset).max(0.);
                }
            }
        }
        next
    }
}

impl WordTab {
    pub(super) fn crop_active(&self) -> bool {
        self.picture.crop.draft().is_some()
    }

    pub(super) fn crop_offsets(&self) -> Option<[f32; 4]> {
        self.picture.crop.draft().map(|draft| draft.offsets)
    }

    pub(super) fn update_crop_drag(
        &mut self,
        start: [f32; 4],
        grip: [i8; 2],
        delta: [f32; 2],
    ) -> bool {
        let Some(draft) = self.picture.crop.draft_mut() else {
            return false;
        };
        let next = draft.drag(start, grip, delta);
        let changed = next != draft.offsets;
        draft.offsets = next;
        changed
    }

    pub(super) fn crop_source_preview(&self) -> Option<Rc<WordPreview>> {
        self.picture.crop.draft()?.source.clone()
    }

    // A page raster ends at the paper edge. Rasterize just the selected source
    // once per display density, keeping the same effects, rotation and flips.
    pub(super) fn crop_overflow(
        &mut self,
        hit: &skaf_docs::layout::hit::ObjectHit,
        layout: &skaf_docs::layout::DocLayout,
        backing: f32,
    ) -> Option<Arc<RenderImage>> {
        let draft = self.picture.crop.draft_mut()?;
        let page = layout.pages.get(hit.page)?;
        let area = hit.bounds();
        if area.x >= 0. && area.y >= 0. && area.right() <= page.w && area.bottom() <= page.h {
            return None;
        }
        let density = (self.viewport.stack.scale * backing).min(3600. / area.w.max(area.h));
        if let Some((key, image)) = &draft.overflow
            && *key == density.to_bits()
        {
            return Some(image.clone());
        }
        let doc = draft
            .source
            .as_ref()
            .map_or(&self.session.doc, |source| &source.doc);
        let pos = hit.pos();
        let object = doc.para_at(&pos)?.object_at(pos.off)?;
        let opts = skaf_docs::render::RenderOptions::default();
        let items = skaf_docs::layout::display::object_display(
            doc,
            page,
            object,
            hit.rect,
            hit.text_box,
            &opts.display,
        );
        let pixels = skaf_docs::render::render_items(doc, &items, area, density, &opts);
        let image = ::ui::raster(pixels.width(), pixels.height(), pixels.to_straight()).ok()?;
        draft.overflow = Some((density.to_bits(), image.clone()));
        Some(image)
    }

    pub(super) fn cancel_crop(&mut self) -> bool {
        self.picture.crop.finish().is_some()
    }

    pub(super) fn check_crop(&mut self) {
        if self
            .picture
            .crop
            .draft()
            .is_some_and(|draft| !draft.valid(self))
        {
            self.cancel_crop();
        }
    }

    fn start_crop(&mut self) -> bool {
        if !self.command_enabled("picture.crop") || self.crop_active() {
            return false;
        }
        let Some((pos, InlineObject::Image { w, h, crop, .. })) =
            skaf_docs::object_selection(&self.session)
        else {
            return false;
        };
        let stored = skaf_docs::picture_appearance::crop_geometry(&self.session);
        let (original, fraction) = stored.unwrap_or_else(|| {
            (
                *crop,
                [
                    (1. - crop[0] - crop[2]).max(0.05),
                    (1. - crop[1] - crop[3]).max(0.05),
                ],
            )
        });
        let fallback = (*w, *h);
        let (width, height) = self
            .session
            .layout()
            .object(&pos, self.session.page_hint)
            .map_or(fallback, |hit| (hit.rect.w, hit.rect.h));
        let mut draft = CropSession {
            canvas: SourceCanvas::Unrevealed,
            revision: self.session.rev(),
            selection: self.session.sel.clone(),
            original,
            offsets: original,
            full: [width / fraction[0], height / fraction[1]],
            ratio: None,
            source: None,
            overflow: None,
        };
        if stored.is_some() || original != [0.; 4] {
            let preview = if stored.is_some() {
                skaf_docs::picture_appearance::preview_crop_source(&mut self.session)
            } else {
                self.session
                    .preview_layout("picture.crop", &draft.params([0.; 4]))
            };
            let Some((doc, selection, layout)) = preview else {
                return false;
            };
            draft.source = Some(Rc::new(WordPreview {
                doc,
                selection,
                layout,
            }));
        }
        self.picture.drag = picture::DragCapture::Idle;
        self.picture.crop = CropState::Draft(draft);
        self.inspector_scroll.set_offset(point(px(0.), px(0.)));
        true
    }
}

pub(in crate::word) trait WordCropExt: crate::Host {
    fn begin_crop(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.word_mut()
            && tab
                .picture
                .look
                .pending()
                .is_some_and(|pending| pending.current(tab))
            && let Some(pending) = tab.picture.look.pending_mut()
        {
            pending.defer_crop();
            return;
        }
        if self.word_mut().is_some_and(WordTab::start_crop) {
            w.focus(self.focus(), cx);
            cx.notify();
        }
    }

    fn finish_crop(&mut self, apply: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let Some(draft) = tab.picture.crop.finish() else {
            return;
        };
        if apply && draft.valid(tab) && draft.original != draft.offsets {
            self.run_word("picture.crop", draft.params(draft.offsets), w, cx);
        } else {
            w.focus(self.focus(), cx);
        }
        cx.notify();
    }
}
impl<T: crate::Host> WordCropExt for T {}

#[cfg(feature = "test-support")]
impl WordTab {
    #[expect(clippy::unwrap_used, reason = "The crop test requires an active crop")]
    pub fn preview_crop(&mut self) {
        assert!(self.start_crop());
        self.picture
            .crop
            .draft_mut()
            .unwrap()
            .preset(Some(16. / 9.));
    }
}

#[cfg(test)]
mod tests {
    use super::{CropSession, Pos, SourceCanvas};
    use skaf_docs::Selection;

    #[test]
    fn crop_ratio_resize_and_move_keep_the_frame_on_the_source() {
        let mut draft = CropSession {
            canvas: SourceCanvas::Unrevealed,
            revision: 0,
            selection: Selection::caret(Pos::body(0, 0)),
            original: [0.; 4],
            full: [250., 150.],
            offsets: [0.; 4],
            ratio: None,
            source: None,
            overflow: None,
        };
        for ratio in [1., 4. / 3., 16. / 9.] {
            draft.preset(Some(ratio));
            for grip in [[-1, 0], [0, 1], [1, 1], [-1, -1], [0, 0]] {
                for delta in [[-1., -1.], [0.32, 0.46], [2., 2.]] {
                    let [l, t, r, b] = draft.drag(draft.offsets, grip, delta);
                    assert!([l, t, r, b].iter().all(|n| *n >= 0.));
                    assert!(l + r <= 0.95001 && t + b <= 0.95001);
                    let aspect = 250. * (1. - l - r) / (150. * (1. - t - b));
                    assert!((aspect - ratio).abs() < 0.0001);
                }
            }
        }
        draft.reset();
        assert_eq!(draft.drag([0.; 4], [1, 0], [-2., 0.]), [0., 0., 0.95, 0.]);
    }
}
