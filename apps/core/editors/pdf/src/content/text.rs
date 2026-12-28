//! Direct editing uses GPUI's native text services for IME, clipboard and edit history.
//! Glyph hit testing, the insertion point, selection and handles live in PDF page space.
use super::*;
use handles::{BoxFrame, Control, bounds_of, normalize, unit};
use skaf_pdf_engine::{ParagraphSource, PreparedParagraph, TextFrame};

mod deletion;
mod history;
mod hit;
mod overlay;
mod redraw;
mod transform;
use hit::{CellBox, caret, cell_map, fit_rows, hit, word};

type Point2 = [f64; 2];

pub(super) struct TextDraft {
    pub(super) index: Option<usize>,
    pub(super) source: TextBlock,
    pub(super) input: Entity<TextareaState>,
    pub(super) style: BlockStyle,
    pub(super) preview: DraftPreview,
    pub(super) show_validation: bool,
    pub(super) edit: Option<Edit>,
    pub(super) reflow: bool,
    pub(super) moved: Vec<usize>,
    pub(super) imports: Vec<(String, Arc<Vec<u8>>)>,
    pub(super) inspector: typography::Inspector,
    pub(super) apply_when_ready: Option<TextApply>,
    pub(super) after: Option<PageAfterEdit>,
    prepared: Option<PreparedParagraph>,
    format_history: Option<FormatHistory>,
    pub(super) format_pending: bool,
    rendering: Option<u64>,
    backdrop: Option<Arc<RenderImage>>,
    painted_area: BoxFrame,
    painted_text: Option<PaintedText>,
    painted_reflowed: bool,
    pub(super) original: BoxFrame,
    pub(super) area: BoxFrame,
    framed: bool,
    saved_frame: bool,
    hover: Option<Control>,
    previous: String,
    glyphs: Vec<CellBox>,
    drag: Option<TextDrag>,
    _subscriptions: Vec<Subscription>,
}

pub(super) enum TextApply {
    Apply(bool),
    ClickPage(Point2, MouseDownEvent),
}

pub(super) struct PageAfterEdit {
    pub(super) blocks: Vec<TextBlock>,
    pub(super) frames: Vec<Option<TextFrame>>,
    pub(super) layer: Option<Arc<PageText>>,
}

struct FormatHistory {
    source: ParagraphSource,
    original_blocks: Vec<TextBlock>,
    applied: FormatState,
    undo: Vec<FormatState>,
    redo: Vec<FormatState>,
}

struct FormatState {
    text: String,
    style: BlockStyle,
    area: BoxFrame,
    framed: bool,
    index: Option<usize>,
    bounds: Rect,
    glyphs: Vec<CellBox>,
}

struct PaintedText {
    value: String,
    area: BoxFrame,
}

struct DeletionPreview {
    clear: [f32; 4],
    suffix: Option<ShiftedSuffix>,
}

struct ShiftedSuffix {
    left: f32,
    offset: f32,
}

#[derive(Clone, Copy)]
enum TextDrag {
    Select(usize),
    Transform {
        control: Control,
        from: Point2,
        start: BoxFrame,
        framed: bool,
        width: Option<f64>,
    },
    Start(Point2),
}

fn select(input: &Entity<TextareaState>, anchor: usize, head: usize, cx: &mut App) {
    input.update(cx, |s, cx| {
        s.set_selected_range_with_direction(anchor.min(head)..anchor.max(head), head < anchor, cx)
    });
}
fn preview_scale(page: &PageInfo, zoom: f32, backing: f32) -> f32 {
    plan::capped_scale(page, zoom * backing).max(0.001)
}

pub(super) fn new_block(rect: Rect) -> TextBlock {
    TextBlock {
        text: String::new(),
        rect,
        base_font: "Helvetica".into(),
        size: 14.,
        bold: false,
        italic: false,
        color: [0.; 3],
        rotation: 0.,
        paint_order: 0,
        lines: vec![],
        rows: vec![],
        editor_text: String::new(),
        reflow_text: String::new(),
        spans: vec![],
        invisible: false,
    }
}

impl TextDraft {
    pub(super) fn changed(&self, cx: &App) -> bool {
        if let Some(history) = &self.format_history {
            let state = &history.applied;
            if state.index.is_some() || !history.undo.is_empty() {
                return (self.framed && self.area != state.area)
                    || self.style != state.style
                    || self.input.read(cx).value().as_str() != state.text;
            }
        }
        if self.index.is_none() {
            return !self.input.read(cx).value().trim().is_empty();
        }
        (self.framed && self.area != self.original)
            || self.style != BlockStyle::default()
            || self.input.read(cx).value().as_str() != self.source.editor_text
    }
    pub(super) fn has_format_source(&self) -> bool {
        self.format_history.is_some()
    }

    pub(super) fn committed_target(&self) -> Option<(usize, BoxFrame)> {
        if let Some(history) = &self.format_history {
            return history
                .applied
                .index
                .map(|index| (index, history.applied.area));
        }
        self.index.map(|index| (index, self.original))
    }

    fn show_committed_format(&mut self, w: &mut Window, cx: &mut Context<Editor>) {
        if let Some(history) = &self.format_history {
            let state = &history.applied;
            self.area = state.area;
            self.framed = state.framed;
            self.style = state.style.clone();
            self.previous = state.text.clone();
            self.glyphs = state.glyphs.clone();
            self.painted_area = state.area;
            self.painted_text = state.index.map(|_| PaintedText {
                value: state.text.clone(),
                area: state.area,
            });
            self.painted_reflowed = false;
            self.preview = DraftPreview::default();
            self.show_validation = false;
            self.format_pending = false;
            if self.input.read(cx).value().as_str() != state.text {
                self.input
                    .update(cx, |input, cx| input.set_value(state.text.clone(), w, cx));
            }
            typography::sync_properties(self, w, cx);
        }
    }

    fn deletion_preview(
        &self,
        page: &PageInfo,
        before: &RenderImage,
        backdrop: &RenderImage,
        cx: &App,
    ) -> Option<DeletionPreview> {
        fn raster_view(image: &RenderImage) -> Option<deletion::Raster<'_>> {
            let size = image.size(0);
            Some(deletion::Raster {
                size: [
                    size.width.0.try_into().ok()?,
                    size.height.0.try_into().ok()?,
                ],
                bytes: image.as_bytes(0)?,
            })
        }
        let input = self.input.read(cx);
        deletion::plan(
            self.painted_text.as_ref()?,
            &input.value(),
            input.cursor(),
            &self.glyphs,
            [page.width.into(), page.height.into()],
            raster_view(before)?,
            raster_view(backdrop)?,
        )
    }

    fn visible_area(&self) -> BoxFrame {
        // While a rotation renders, keep the outline on the angle of the visible glyphs.
        if normalize(self.area.angle - self.painted_area.angle).abs() > 1e-5
            && (self.committed_target().is_some() || self.preview.image.is_some())
        {
            self.painted_area
        } else {
            self.area
        }
    }

    pub(super) fn angle(&self) -> f64 {
        self.visible_area().angle
    }
    fn focus(&self, w: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| s.focus(w, cx))
    }
}

impl Editor {
    pub(crate) fn text_drag_mode(&self) -> bool {
        matches!(self.tool, Tool::Text | Tool::EditText) && self.content.text_mode == TextMode::Drag
    }

    pub(super) fn set_text_mode(&mut self, mode: TextMode, w: &mut Window, cx: &mut Context<Self>) {
        self.content.text_mode = mode;
        if mode == TextMode::Edit
            && let Some(Draft::Text(draft)) = self.content.draft.as_ref()
        {
            draft.focus(w, cx);
        } else {
            w.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(super) fn text_overlaps(&self, draft: &TextDraft) -> bool {
        let Some(bounds) = draft.preview.bounds.filter(|_| draft.preview.ready()) else {
            return false;
        };
        let previous = draft
            .format_history
            .as_ref()
            .filter(|history| !history.undo.is_empty())
            .map(|history| history.applied.bounds)
            .or_else(|| draft.index.map(|_| draft.source.rect));
        let hits = |rect| match previous {
            Some(previous) => grows_into(previous, bounds, rect),
            None => intersects(bounds, rect),
        };
        let blocks = draft
            .format_history
            .as_ref()
            .map(|h| h.original_blocks.as_slice())
            .or_else(|| self.inventory().map(|items| items.blocks.as_slice()));
        blocks.is_some_and(|blocks| {
            blocks.iter().enumerate().any(|(i, block)| {
                Some(i) != draft.index && !draft.moved.contains(&i) && hits(block.rect)
            })
        }) || self.doc().is_some_and(|doc| {
            doc.form
                .iter()
                .flat_map(|f| &f.widgets)
                .any(|w| !w.hidden && w.page == Some(self.page()) && hits(w.rect))
        })
    }

    pub(super) fn make_draft(
        &mut self,
        index: Option<usize>,
        source: TextBlock,
        info: &PageInfo,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_notice();
        let bounds = user_to_view(info, source.rect);
        let saved = index.and_then(|i| self.inventory()?.frames.get(i).copied().flatten());
        let mut original = BoxFrame::from_rect(bounds);
        if let Some(frame) = saved {
            original = BoxFrame::from_pdf(frame, info);
        } else if index.is_some() {
            original.angle = normalize(f64::from(info.rotation) - source.rotation);
            if original.angle.abs() > 1e-5 {
                // A transformed text block's axis-aligned bounds include empty triangles.
                // Project the actual glyph quads onto the baseline before placing grips.
                if let Some(layer) = self.preview.text(self.page()) {
                    let cells = cell_map(&source.editor_text, layer, bounds, original);
                    if !cells.is_empty() {
                        let ink = bounds_of(cells.iter().flat_map(|cell| corners(cell.rect)));
                        original.center =
                            original.world([(ink[0] + ink[2]) / 2., (ink[1] + ink[3]) / 2.]);
                        original.size = dimensions(ink).map(|v| v.max(0.1));
                    }
                }
            }
        }
        if let Some(index) = index
            && self.select_if_locked(ContentTarget::Text(index), original, w, cx)
        {
            return;
        }
        let previous = source.editor_text.clone();
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .rows(3)
                .default_value(previous.clone())
        });
        crate::autocorrect::attach(&input, w, cx);
        let observer = cx.subscribe_in(&input, w, |editor, field, ev: &InputEvent, w, cx| {
            let Some(Draft::Text(d)) = editor.content.draft.as_mut() else {
                return;
            };
            if &d.input != field {
                return;
            }
            match ev {
                InputEvent::Change => {
                    let input = d.input.read(cx);
                    if input.focus_handle(cx).is_focused(w) {
                        d.show_validation = false;
                    }
                    let value = input.value().to_string();
                    super::ranges::realign(&mut d.style.ranges, &d.previous, &value);
                    d.previous = value;
                    editor.refresh_paragraph(w, cx);
                }
                InputEvent::Focus | InputEvent::Blur => {
                    d.show_validation = matches!(ev, InputEvent::Blur);
                    cx.notify();
                }
                _ => {}
            }
        });
        let selection = cx.observe(&input, |_, _, cx| cx.notify());
        let glyphs = self
            .preview
            .text(self.page())
            .map(|layer| cell_map(&previous, layer, bounds, original))
            .unwrap_or_default();
        if saved.is_some() {
            original = fit_rows(original, &glyphs);
        }
        let painted_text = index.map(|_| PaintedText {
            value: previous.clone(),
            area: original,
        });
        let inspector = typography::inspector(&input, &source, w, cx);
        let draft = TextDraft {
            index,
            source,
            input,
            style: BlockStyle::default(),
            preview: DraftPreview::default(),
            show_validation: false,
            original,
            area: original,
            framed: saved.is_some(),
            saved_frame: saved.is_some(),
            hover: None,
            reflow: true,
            moved: vec![],
            edit: None,
            imports: vec![],
            glyphs,
            drag: None,
            previous,
            apply_when_ready: None,
            after: None,
            prepared: None,
            format_history: None,
            format_pending: false,
            rendering: None,
            backdrop: None,
            painted_area: original,
            painted_text,
            painted_reflowed: false,
            inspector,
            _subscriptions: vec![observer, selection],
        };
        if self.text_drag_mode() {
            w.focus(&self.focus, cx);
        } else {
            draft.focus(w, cx);
        }
        self.content.draft = Some(Draft::Text(Box::new(draft)));
        self.prepare_text_backdrop(info, w, cx);
        cx.notify();
    }

    fn prepare_text_backdrop(&self, info: &PageInfo, w: &Window, cx: &mut Context<Self>) {
        let Some(Draft::Text(draft)) = self.content.draft.as_ref() else {
            return;
        };
        let Some(index) = draft.index else { return };
        if draft.source.invisible || draft.area.angle.abs() > 1e-5 {
            return;
        }
        let Some(doc) = self.doc() else { return };
        let Some(job) = doc.text_edit_preview_job(self.page(), index) else {
            return;
        };
        let document = (doc.id, doc.edit_generation());
        let input = draft.input.entity_id();
        let scale = preview_scale(info, self.scale, w.scale_factor());
        let work = cx.background_spawn(async move {
            let page = job().ok()?.render_background(scale).ok()?;
            raster(page.width, page.height, page.rgba.to_vec()).ok()
        });
        cx.spawn(async move |editor, cx| {
            let Some(backdrop) = work.await else { return };
            let _ = editor.update(cx, |editor, cx| {
                if editor.doc().map(|doc| (doc.id, doc.edit_generation())) == Some(document)
                    && let Some(Draft::Text(draft)) = editor.content.draft.as_mut()
                    && draft.input.entity_id() == input
                {
                    draft.backdrop = Some(backdrop);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
