//! Direct editing uses GPUI's native text services for IME, clipboard and edit history.
//! Glyph hit testing, the insertion point, selection and handles live in PDF page space.
use super::*;
use handles::{BoxFrame, Control, bounds_of, normalize, unit};
use baya_pdf_engine::{ParagraphRequest, ParagraphSource, PreparedParagraph, TextFrame};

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

#[derive(Clone, Debug)]
struct CellBox {
    bytes: Range<usize>,
    rect: Rect,
    rtl: bool,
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

fn cell_map(value: &str, layer: &PageText, bounds: Rect, frame: BoxFrame) -> Vec<CellBox> {
    // The renderer and editor differ on implicit word gaps and soft line breaks.
    // Keep PDF advances and map each Unicode glyph to UTF-8 bytes in the input.
    let mut bytes = value.char_indices().peekable();
    let mut result = Vec::new();
    let (s, c) = frame.angle.to_radians().sin_cos();
    for glyph in &layer.glyphs {
        let rect = glyph.rect.map(f64::from);
        if !contains(
            bounds,
            [(rect[0] + rect[2]) / 2., (rect[1] + rect[3]) / 2.],
            1.5,
        ) {
            continue;
        }
        let rect = bounds_of(glyph.quad.map(|p| frame.local(p.map(f64::from))));
        let rtl = f64::from(glyph.direction[0]) * c + f64::from(glyph.direction[1]) * s < 0.;
        let mut start = None;
        let mut end = 0;
        for ch in glyph.text.chars() {
            if ch.is_whitespace() {
                continue;
            }
            let mut scan = bytes.clone();
            if let Some((pos, c)) = scan
                .by_ref()
                .filter(|(_, c)| !c.is_whitespace())
                .take(3)
                .find(|(_, c)| *c == ch)
            {
                start.get_or_insert(pos);
                end = pos + c.len_utf8();
                bytes = scan;
            }
        }
        if let Some(start) = start {
            result.push(CellBox {
                bytes: start..end,
                rect,
                rtl,
            });
        }
        if bytes.peek().is_none() {
            break;
        }
    }
    result
}

// The saved height is a minimum. A narrower box can create more lines.
// Keep the upper left corner fixed so the glyphs stay in the same local coordinates.
fn fit_rows(frame: BoxFrame, cells: &[CellBox]) -> BoxFrame {
    let height = cells
        .iter()
        .fold(frame.size[1], |h, cell| h.max(cell.rect[3]));
    if height > frame.size[1] + 0.01 {
        frame.with_size([frame.size[0], height])
    } else {
        frame
    }
}

fn hit(cells: &[CellBox], at: Point2) -> usize {
    let distance = |c: &CellBox| {
        let [x, y, r, b] = c.rect;
        let dx = at[0] - at[0].clamp(x, r);
        let dy = at[1] - at[1].clamp(y, b);
        dx * dx + dy * dy * 6.
    };
    let Some(cell) = cells
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    else {
        return 0;
    };
    let [left, _, right, _] = cell.rect;
    if (at[0] < (left + right) * 0.5) ^ cell.rtl {
        cell.bytes.start
    } else {
        cell.bytes.end
    }
}

fn word(text: &str, at: usize) -> Range<usize> {
    let interior = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '\'' | '’' | '-');
    let at = text.floor_char_boundary(at.min(text.len()));
    let start = text[..at]
        .char_indices()
        .rev()
        .find(|(_, c)| !interior(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = text[at..]
        .char_indices()
        .find(|(_, c)| !interior(*c))
        .map_or(text.len(), |(i, _)| i + at);
    start..end
}
fn select(input: &Entity<TextareaState>, anchor: usize, head: usize, cx: &mut App) {
    input.update(cx, |s, cx| {
        s.set_selected_range_with_direction(anchor.min(head)..anchor.max(head), head < anchor, cx)
    });
}
fn caret(cells: &[CellBox], value: &str, offset: usize, box_rect: Rect, size: f64) -> Rect {
    let offset = value.floor_char_boundary(offset.min(value.len()));
    if let Some(c) = cells.iter().find(|c| c.bytes.start == offset) {
        let [l, t, r, b] = c.rect;
        let x = if c.rtl { r } else { l };
        return [x, t, x, b];
    }
    if let Some(c) = cells.iter().rev().find(|c| c.bytes.end <= offset) {
        let [l, t, r, b] = c.rect;
        let rest = value.get(c.bytes.end..offset).unwrap_or("");
        let lines = rest.matches('\n').count();
        if lines > 0 {
            let y = t + lines as f64 * size * 1.2;
            return [box_rect[0], y, box_rect[0], y + size];
        }
        let x = if c.rtl { l } else { r } + rest.chars().count() as f64 * size * 0.28;
        return [x, t, x, b];
    }
    [box_rect[0], box_rect[1], box_rect[0], box_rect[1] + size]
}

fn preview_scale(page: &PageInfo, zoom: f32, backing: f32) -> f32 {
    let cap =
        (3200. / page.width.max(page.height)).min((8_000_000. / (page.width * page.height)).sqrt());
    (zoom * backing).min(cap).max(0.001)
}

fn new_block(rect: Rect) -> TextBlock {
    TextBlock {
        text: String::new(),
        rect,
        base_font: "Helvetica".into(),
        size: 14.,
        bold: false,
        italic: false,
        color: [0.; 3],
        rotation: 0.,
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

    pub(super) fn transform(&self) -> Option<Control> {
        match self.drag {
            Some(TextDrag::Transform { control, .. }) => Some(control),
            _ => None,
        }
    }

    pub(super) fn moving_bounds(&self) -> Option<[f64; 4]> {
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
        if self.format_pending && self.preview.checking {
            return false;
        }
        self.drag = Some(TextDrag::Transform {
            control,
            from,
            start,
            framed: self.framed,
            width: self.style.width,
        });
        true
    }

    fn remap(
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
        if !self.framed && self.index.is_some() && self.area.angle.abs() < 1e-5 {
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

    /// Plan an erase and, when the background permits it, move the remaining glyph pixels.
    /// Use whole raster pixels and return page fractions to keep the two images aligned.
    fn deletion_preview(
        &self,
        page: &PageInfo,
        before: &RenderImage,
        backdrop: &RenderImage,
        cx: &App,
    ) -> Option<DeletionPreview> {
        let painted = self.painted_text.as_ref()?;
        let input = self.input.read(cx);
        let value = input.value();
        let start = input.cursor();
        let end = start + painted.value.len().checked_sub(value.len())?;
        if end == start
            || painted.area.angle.abs() > 1e-5
            || start > value.len()
            || !painted
                .value
                .bytes()
                .all(|b| b == b' ' || b.is_ascii_graphic())
            || painted.value.get(..start) != value.get(..start)
            || painted.value.get(end..) != value.get(start..)
        {
            return None;
        }
        let glyphs = &self.glyphs;
        let offsets = painted
            .value
            .bytes()
            .enumerate()
            .filter(|&(_, b)| b != b' ')
            .map(|(i, _)| i..i + 1);
        if !glyphs.iter().map(|g| g.bytes.clone()).eq(offsets) || glyphs.iter().any(|g| g.rtl) {
            return None;
        }
        let first = glyphs.partition_point(|g| g.bytes.start < start);
        let last = glyphs.partition_point(|g| g.bytes.start < end);
        if first == last {
            return None;
        }
        let row = glyphs.first()?.rect;
        let line_height = row[3] - row[1];
        if glyphs
            .windows(2)
            .any(|pair| pair[0].rect[0] > pair[1].rect[0])
            || glyphs
                .iter()
                .any(|g| (g.rect[1] + g.rect[3] - row[1] - row[3]).abs() > line_height)
        {
            return None;
        }

        let size = before.size(0);
        if size != backdrop.size(0) || size.width.0 <= 0 || size.height.0 <= 0 {
            return None;
        }
        let [width, height] = [size.width.0 as usize, size.height.0 as usize];
        let old = before.as_bytes(0)?;
        let clean = backdrop.as_bytes(0)?;
        let [x, y] = painted.area.world([0., 0.]);
        let column = |local: f64| {
            ((local + x) / f64::from(page.width) * width as f64).clamp(0., width as f64) as usize
        };
        let pixel_row = |local: f64| {
            ((local + y) / f64::from(page.height) * height as f64).clamp(0., height as f64) as usize
        };
        let [l, t, r, b] = bounds_of(glyphs.iter().flat_map(|g| corners(g.rect)));
        let pad = line_height * 0.35;
        let rows = pixel_row(t - pad)..pixel_row(b + pad);
        if rows.is_empty() {
            return None;
        }
        let unchanged = |row: usize, column: usize| {
            let at = (row * width + column) * 4;
            old[at..at + 4] == clean[at..at + 4]
        };
        let blank_column = |x| x == width || rows.clone().all(|y| unchanged(y, x));
        let separator = |left: &CellBox, right: &CellBox| {
            let midpoint = |g: &CellBox| column((g.rect[0] + g.rect[2]) / 2.);
            let expected = column((left.rect[2] + right.rect[0]) / 2.);
            let start = midpoint(left).max(expected.saturating_sub(8));
            let end = midpoint(right).min(expected + 9);
            // Advance boxes alone miss overhangs. Only cut between columns with no changed pixels.
            (start..end)
                .filter(|&x| blank_column(x))
                .min_by_key(|&x| x.abs_diff(expected))
        };
        let left = if first == 0 {
            column(l - pad)
        } else {
            separator(&glyphs[first - 1], &glyphs[first])?
        };
        let right = if last == glyphs.len() {
            column(r + pad)
        } else {
            separator(&glyphs[last - 1], &glyphs[last])?
        };
        let blank_edges = |columns: Range<usize>| {
            [rows.start, rows.end - 1]
                .into_iter()
                .all(|y| columns.clone().all(|x| unchanged(y, x)))
        };
        if left >= right || !blank_column(left) || !blank_column(right) || !blank_edges(left..right)
        {
            return None;
        }
        let horizontal = |x: usize| x as f32 / width as f32;
        let mut clear_right = right;
        let mut suffix = None;
        if last < glyphs.len() && !painted.value[start..end].contains(' ') {
            let suffix_end = column(r + pad);
            // Avoid scanning a large raster on the UI thread and leave other artwork in place.
            if suffix_end.saturating_sub(right).saturating_mul(rows.len()) <= 131_072
                && blank_column(suffix_end)
                && blank_edges(right..suffix_end)
                && let Some(suffix_left) = (right..suffix_end).find(|&x| !blank_column(x))
            {
                let advance = glyphs[last - 1].rect[2] - glyphs[first].rect[0];
                let shift = (advance / f64::from(page.width) * width as f64).round() as usize;
                let shift = shift.min(suffix_left - left);
                if shift > 0
                    && rows.clone().all(|y| {
                        let offset = (y * width + suffix_left) * 4;
                        let end = (y * width + suffix_end) * 4;
                        clean[offset..end] == clean[offset - shift * 4..end - shift * 4]
                    })
                {
                    clear_right = suffix_end;
                    suffix = Some(ShiftedSuffix {
                        left: horizontal(suffix_left),
                        offset: horizontal(shift),
                    });
                }
            }
        }
        Some(DeletionPreview {
            clear: [
                horizontal(left),
                rows.start as f32 / height as f32,
                horizontal(clear_right),
                rows.end as f32 / height as f32,
            ],
            suffix,
        })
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
                    typography::realign(&mut d.style.ranges, &d.previous, &value);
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

    pub(super) fn text_at(&self, at: Point2, info: &PageInfo) -> Option<(usize, &TextBlock)> {
        let tolerance = 5. / f64::from(self.scale.max(0.1));
        let items = self.inventory()?;
        items
            .blocks
            .iter()
            .enumerate()
            .rev()
            .filter(|(i, b)| {
                if let Some(Some(frame)) = items.frames.get(*i) {
                    let f = BoxFrame::from_pdf(*frame, info);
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
            })
            .min_by(|(_, a), (_, b)| {
                let area = |q: Rect| (q[2] - q[0]) * (q[3] - q[1]);
                area(a.rect).total_cmp(&area(b.rect))
            })
    }

    pub(super) fn text_down(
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
        if self.content.pending_command.is_some() {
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
                if d.preview.checking {
                    d.apply_when_ready = Some(TextApply::ClickPage(at, ev.clone()));
                    return;
                }
                let target = (self.active, self.page(), self.tool);
                self.apply_draft(w, cx, false);
                if self.content.draft.is_some()
                    || self.dialog.is_some()
                    || (self.active, self.page(), self.tool) != target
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

    pub(super) fn text_move(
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
                    d.framed = true;
                }
            }
            Some(TextDrag::Transform {
                control,
                from,
                start,
                framed,
                width,
            }) => {
                let at = snap.frame_pointer(start, control, from, at, shift);
                let next = start.drag(control, from, at, shift, page);
                if next == d.area {
                    return;
                }
                d.area = next;
                d.framed = framed || next != start;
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
                if !d.preview.checking {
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
    pub(super) fn text_up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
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
            d.format_pending = d.changed(cx);
            if d.format_pending {
                self.start_format_history();
            }
        }
        self.refresh_paragraph(w, cx);
    }
    pub(super) fn start_format_history(&mut self) {
        let Some(Draft::Text(draft)) = self.content.draft.as_ref() else {
            return;
        };
        if draft.format_history.is_some() {
            return;
        }
        let Some(source) = self.doc().and_then(Document::paragraph_source) else {
            return;
        };
        let original_blocks = self
            .inventory()
            .map(|items| items.blocks.clone())
            .unwrap_or_default();
        let glyphs = self
            .doc()
            .and_then(|doc| doc.info.pages.get(self.page()))
            .and_then(|info| {
                self.preview.text(self.page()).map(|layer| {
                    cell_map(
                        &draft.source.editor_text,
                        layer,
                        user_to_view(info, draft.source.rect),
                        draft.original,
                    )
                })
            })
            .unwrap_or_default();
        let applied = FormatState {
            text: draft.source.editor_text.clone(),
            style: BlockStyle::default(),
            area: draft.original,
            framed: draft.saved_frame,
            index: draft.index,
            bounds: draft.source.rect,
            glyphs,
        };
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return;
        };
        draft.format_history = Some(FormatHistory {
            source,
            applied,
            original_blocks,
            undo: Vec::new(),
            redo: Vec::new(),
        });
    }

    pub(crate) fn clean_text_format(&self, cx: &App) -> bool {
        matches!(self.content.draft.as_ref(), Some(Draft::Text(d)) if
            d.format_history.as_ref().is_some_and(|h| !h.undo.is_empty() || !h.redo.is_empty())
                && !d.changed(cx) && !d.preview.checking)
    }

    pub(crate) fn can_step_text_format(&self, undo: bool, cx: &App) -> bool {
        self.clean_text_format(cx)
            && matches!(self.content.draft.as_ref(), Some(Draft::Text(d)) if
            d.format_history.as_ref().is_some_and(|h|
                if undo { !h.undo.is_empty() } else { !h.redo.is_empty() }))
    }

    pub(crate) fn step_text_format(
        &mut self,
        undo: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return Ok(());
        };
        let Some(history) = draft.format_history.as_mut() else {
            return Ok(());
        };
        self.session
            .step_paragraph_history(&mut history.source, undo)?;
        let (from, to) = if undo {
            (&mut history.undo, &mut history.redo)
        } else {
            (&mut history.redo, &mut history.undo)
        };
        if let Some(next) = from.pop() {
            to.push(std::mem::replace(&mut history.applied, next));
        }
        draft.show_committed_format(w, cx);
        draft.backdrop = None;
        self.preview.invalidate();
        self.refresh_after_change(cx);
        cx.notify();
        Ok(())
    }

    pub(super) fn apply_text_format(
        &mut self,
        allow_overlap: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Draft::Text(draft)) = self.content.draft.as_ref() else {
            return false;
        };
        if !draft.preview.ready()
            || !draft.changed(cx)
            || (!allow_overlap && self.text_overlaps(draft))
        {
            return false;
        }
        let page = self.page();
        let active = self.active;
        let Some(Draft::Text(draft)) = self.content.draft.as_mut() else {
            return false;
        };
        let Some(history) = draft.format_history.as_mut() else {
            return false;
        };
        let Some(prepared) = draft.prepared.take() else {
            return false;
        };
        if let Err(error) =
            self.session
                .commit_paragraph(&mut history.source, prepared, draft.format_pending)
        {
            draft.preview.error = Some(error.to_string());
            return false;
        }
        let after = draft.after.take();
        let bounds = draft.preview.bounds.unwrap_or(history.applied.bounds);
        let value = draft.input.read(cx).value().to_string();
        let index = after.as_ref().and_then(|after| {
            let text = value.split_whitespace().collect::<String>();
            let mut candidates = after.blocks.iter().enumerate().filter(|(_, block)| {
                intersects(bounds, block.rect)
                    && block.editor_text.split_whitespace().collect::<String>() == text
            });
            let (index, _) = candidates.next()?;
            candidates.next().is_none().then_some(index)
        });
        let state = FormatState {
            text: value,
            style: draft.style.clone(),
            area: draft.area,
            framed: draft.framed,
            index,
            bounds,
            glyphs: draft.glyphs.clone(),
        };
        history
            .undo
            .push(std::mem::replace(&mut history.applied, state));
        if active
            .and_then(|id| self.session.get(id))
            .is_some_and(|doc| history.undo.len() > doc.undo_depth())
        {
            history.undo.remove(0);
        }
        history.redo.clear();
        let image = draft.preview.image.take();
        draft.show_committed_format(w, cx);
        draft.backdrop = None;
        self.preview.invalidate();
        self.install_text_preview(page, after, image, cx);
        self.refresh_after_change(cx);
        cx.notify();
        true
    }

    pub(super) fn refresh_paragraph(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let page = self.page();
        let Some(info) = self.doc().and_then(|d| d.info.pages.get(page)).cloned() else {
            return;
        };
        let Some(Draft::Text(d)) = self.content.draft.as_mut() else {
            return;
        };
        self.content.ticket.fetch_add(1, Ordering::Relaxed);
        d.edit = None;
        d.after = None;
        d.prepared = None;
        d.apply_when_ready = None;
        d.moved.clear();
        if !d.changed(cx) {
            if self.content.pending_command.is_some() {
                cx.defer_in(w, |editor, w, cx| {
                    if let Some(pending) = editor.content.pending_command.take() {
                        pending.resume(editor, w, cx);
                    }
                });
            }
            d.format_pending = false;
            if d.format_history
                .as_ref()
                .is_some_and(|h| !h.undo.is_empty() || !h.redo.is_empty())
            {
                d.show_committed_format(w, cx);
                cx.notify();
                return;
            }
            d.preview = DraftPreview::default();
            d.painted_reflowed = false;
            if d.index.is_some() {
                d.area = d.original;
            }
            d.painted_area = d.area;
            d.painted_text = d.index.map(|_| PaintedText {
                value: d.source.editor_text.clone(),
                area: d.area,
            });
            d.glyphs = self
                .preview
                .text(page)
                .map(|layer| {
                    cell_map(
                        &d.previous,
                        layer,
                        user_to_view(&info, d.source.rect),
                        d.area,
                    )
                })
                .unwrap_or_default();
            cx.notify();
            return;
        }
        if let Some(width) = d.style.width {
            d.area = d.area.with_size([width / unit(&info), d.area.size[1]]);
        }
        d.show_validation |= self.content.pending_command.is_some();
        d.preview.checking = true;
        d.preview.error = None;
        // Keep only the newest draft while the worker finishes its current render.
        if d.rendering.is_none() {
            self.render_paragraph(info, w, cx);
        }
        cx.notify();
    }

    fn render_paragraph(&mut self, info: PageInfo, w: &mut Window, cx: &mut Context<Self>) {
        let page = self.page();
        let version = self.content.ticket.clone();
        let ticket = version.load(Ordering::Relaxed);
        let Some(Draft::Text(d)) = self.content.draft.as_mut() else {
            return;
        };
        d.rendering = Some(ticket);
        let rendered_area = d.area;
        let mut style = d.style.clone();
        let mut frame = d.framed.then(|| d.area.pdf(&info));
        if d.index.is_some()
            && let Some(placement) = frame
        {
            // The writer first lays out along the source baseline. Turn that
            // layout about the new centre, so resizing pins the far edge.
            let unturned = BoxFrame {
                angle: d.original.angle,
                ..d.area
            };
            let origin = |f: BoxFrame| {
                let [x, y] = f.world([0., 0.]);
                info.view_to_user_f64(x, y)
            };
            let a = origin(unturned);
            let b = origin(d.original);
            let delta = [a[0] - b[0], a[1] - b[1]];
            style.offset = (delta[0].hypot(delta[1]) > 1e-5).then_some(delta);
            if d.saved_frame || (d.area.size[0] - d.original.size[0]).abs() > 1e-5 {
                style.width = Some(placement.size[0].max(4.));
            }
            // Scans need the existing paper/ink replacement path. Never turn
            // the cover rectangle that hides the original words on a scan.
            if d.source.invisible && (d.area.angle - d.original.angle).abs() < 1e-5 {
                frame = None;
            }
        }
        let area = BoxFrame {
            angle: 0.,
            ..d.area
        }
        .bounds();
        let request = ParagraphRequest {
            page,
            block: d.index,
            box_rect: view_to_added(&info, area),
            frame,
            text: d.input.read(cx).value().to_string(),
            style,
            reflow: d.reflow,
            imports: d.imports.clone(),
        };
        let scale = preview_scale(&info, self.scale, w.scale_factor());
        let rendered_text = request.text.clone();
        let Some(doc) = self.doc() else { return };
        let current = move || version.load(Ordering::Relaxed) == ticket;
        let (send, pixels) = async_channel::bounded(1);
        let source = match self.content.draft.as_ref() {
            Some(Draft::Text(draft)) => draft.format_history.as_ref().map(|h| &h.source),
            _ => None,
        };
        let job = doc.paragraph_job_from(
            source,
            request,
            scale,
            current.clone(),
            move |page, _, reflowed| {
                let image = raster(page.width, page.height, page.rgba.to_vec())
                    .map_err(|e| e.to_string())?;
                let _ = send.try_send((image, reflowed));
                Ok(())
            },
        );
        let work = cx.background_spawn(async move {
            let result = job.and_then(|job| job());
            if !current() {
                return None;
            }
            Some(result.map(|p| {
                let error = p.overflow.then(|| {
                    "Text extends beyond the page. Widen the box, shorten the text or reduce the size.".to_owned()
                });
                let preview = DraftPreview {
                    bounds: p.bounds,
                    error,
                    ..Default::default()
                };
                let after = PageAfterEdit {
                    blocks: p.blocks,
                    frames: p.frames,
                    layer: p.rendered.text,
                };
                (preview, p.edit, p.prepared, after, p.moved)
            }))
        });
        cx.spawn_in(w, async move |editor, cx| {
            if let Ok((image, reflowed)) = pixels.recv().await {
                let _ = editor.update(cx, |editor, cx| {
                    if editor.content.ticket.load(Ordering::Relaxed) == ticket
                        && let Some(Draft::Text(d)) = editor.content.draft.as_mut()
                        && d.rendering == Some(ticket)
                    {
                        d.preview.image = Some(image);
                        d.painted_area = rendered_area;
                        // The old glyph positions no longer describe the displayed raster.
                        d.painted_text = None;
                        d.painted_reflowed = reflowed;
                        cx.notify();
                    }
                });
            }
            let result = work.await;
            let _ = cx.update(|w, cx| {
                editor.update(cx, |editor, cx| {
                    let Some(Draft::Text(d)) = editor.content.draft.as_mut() else {
                        return;
                    };
                    if d.rendering != Some(ticket) {
                        return;
                    }
                    d.rendering = None;
                    let Some(result) =
                        result.filter(|_| editor.content.ticket.load(Ordering::Relaxed) == ticket)
                    else {
                        if d.preview.checking {
                            editor.render_paragraph(info, w, cx);
                        }
                        return;
                    };
                    match result {
                        Ok((mut preview, edit, prepared, after, moved)) => {
                            let bounds = preview
                                .bounds
                                .map(|r| user_to_view(&info, r))
                                .unwrap_or_else(|| rendered_area.bounds());
                            let mapping_is_current =
                                d.area == rendered_area && d.transform().is_none();
                            d.remap(
                                &rendered_text,
                                after.layer.as_deref(),
                                bounds,
                                rendered_area,
                            );
                            if mapping_is_current {
                                d.painted_area = d.area;
                            }
                            d.painted_text = mapping_is_current.then_some(PaintedText {
                                value: rendered_text,
                                area: d.area,
                            });
                            preview.image = d.preview.image.take();
                            d.preview = preview;
                            d.after = Some(after);
                            d.edit = Some(edit);
                            d.prepared = Some(prepared);
                            d.moved = moved;
                        }
                        Err(e) => {
                            d.preview.checking = false;
                            d.preview.error = Some(e);
                        }
                    }
                    if d.transform() == Some(Control::Rotate) && d.area != rendered_area {
                        if !d.changed(cx) {
                            editor.refresh_paragraph(w, cx);
                            return;
                        }
                        d.preview.checking = true;
                        d.preview.error = None;
                        editor.render_paragraph(info, w, cx);
                        cx.notify();
                        return;
                    }
                    let apply = d.apply_when_ready.take();
                    let pending = editor.content.pending_command.take();
                    if d.format_pending && d.transform().is_none() {
                        editor.apply_text_format(false, w, cx);
                    }
                    if editor.run_queued_text_format(w, cx) {
                        if let Some(Draft::Text(d)) = editor.content.draft.as_mut() {
                            d.apply_when_ready = apply;
                        }
                        editor.content.pending_command = pending;
                        return;
                    }
                    if let Some(pending) = pending {
                        pending.resume(editor, w, cx);
                        return;
                    }
                    match apply {
                        Some(TextApply::Apply(allow_overlap)) => {
                            editor.apply_draft(w, cx, allow_overlap);
                        }
                        Some(TextApply::ClickPage(at, ev)) => {
                            let target = (editor.active, editor.page(), editor.tool);
                            editor.apply_draft(w, cx, false);
                            if editor.content.draft.is_none()
                                && editor.dialog.is_none()
                                && target == (editor.active, editor.page(), editor.tool)
                            {
                                editor.text_down(at, &info, &ev, w, cx);
                                editor.text_up(w, cx);
                            }
                        }
                        None => (),
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    fn pending_deletion_overlay(
        &self,
        draft: &TextDraft,
        info: &PageInfo,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !draft.preview.checking || draft.transform().is_some() || draft.painted_reflowed {
            return None;
        }
        let page = self.page();
        let main = self
            .preview
            .main_ready(page)
            .then(|| self.preview.image(page, true))
            .flatten();
        let before = draft.preview.image.as_ref().or(main.as_ref())?;
        let backdrop = if draft.index.is_some() {
            draft.backdrop.as_ref()?
        } else {
            main.as_ref()?
        };
        let preview = draft.deletion_preview(info, before, backdrop, cx)?;
        let backdrop = backdrop.clone();
        let suffix = preview.suffix.map(|suffix| (suffix, before.clone()));
        Some(
            div()
                .debug_selector(|| "pending-text-deletion".into())
                .absolute()
                .inset_0()
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |paper, _, w, _| {
                            let [l, t, r, b] = preview.clear;
                            let clip = Bounds::new(
                                paper.origin + point(paper.size.width * l, paper.size.height * t),
                                size(paper.size.width * (r - l), paper.size.height * (b - t)),
                            );
                            let _ = w.paint_image(
                                clip,
                                paper,
                                Corners::default(),
                                backdrop.clone(),
                                0,
                                false,
                            );
                            if let Some((suffix, image)) = &suffix {
                                let offset = point(paper.size.width * suffix.offset, px(0.));
                                let shifted_page = Bounds::new(paper.origin - offset, paper.size);
                                let shifted_clip = Bounds::new(
                                    paper.origin
                                        + point(
                                            paper.size.width * suffix.left,
                                            paper.size.height * t,
                                        )
                                        - offset,
                                    size(
                                        paper.size.width * (r - suffix.left),
                                        paper.size.height * (b - t),
                                    ),
                                );
                                let _ = w.paint_image(
                                    shifted_clip,
                                    shifted_page,
                                    Corners::default(),
                                    image.clone(),
                                    0,
                                    false,
                                );
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
                .into_any_element(),
        )
    }

    pub(super) fn text_overlay(
        &self,
        d: &TextDraft,
        info: &PageInfo,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let mut result = Vec::new();
        let z = self.scale;
        let pt = 1. / f64::from(z.max(0.1));
        let area = d.visible_area();
        let rect = area.rect();
        let drag_mode = self.text_drag_mode();
        let accent = if (d.show_validation || d.format_pending || drag_mode)
            && (d.preview.error.is_some() || self.text_overlaps(d))
        {
            rgb(0xb93829)
        } else {
            rgb(0x116cca)
        };
        let deletion = (!drag_mode)
            .then(|| self.pending_deletion_overlay(d, info, cx))
            .flatten();
        if let Some(img) = d.preview.image.as_ref() {
            result.push(page_preview(img.clone()));
        }
        let draw_handles = |result: &mut Vec<AnyElement>| {
            area.draw(
                z,
                [info.width.into(), info.height.into()],
                accent,
                d.transform(),
                false,
                result,
            );
        };
        if drag_mode {
            draw_handles(&mut result);
            return result;
        }
        result.extend(deletion);
        let move_box = d.transform().is_some();
        let band_element = move |band: Rect, color: Rgba| {
            gpui::canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let pos = |p| {
                        let [x, y] = area.world(p);
                        b.origin + point(px(x as f32 * z), px(y as f32 * z))
                    };
                    let [a, b, c, d] = corners(band);
                    let mut path = PathBuilder::fill();
                    path.move_to(pos(a));
                    for p in [b, d, c] {
                        path.line_to(pos(p));
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        w.paint_path(path, color);
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element()
        };
        let input = d.input.read(cx);
        let selection = input.selected_range();
        let value = input.value();
        let size = d.style.size.unwrap_or(d.source.size).max(4.);
        let mut cursor = caret(&d.glyphs, &value, input.cursor(), rect, size);
        if !move_box && !selection.is_empty() {
            // Coalesce adjacent character boxes into one translucent band per visual row.
            let mut bands: Vec<Rect> = vec![];
            for cell in d
                .glyphs
                .iter()
                .filter(|cell| cell.bytes.start < selection.end && cell.bytes.end > selection.start)
            {
                let [x, y, right, bottom] = cell.rect;
                if let Some(row) = bands.last_mut()
                    && (row[1] + row[3] - y - bottom).abs() < size * 0.8
                    && x <= row[2] + size
                {
                    *row = [
                        row[0].min(x),
                        row[1].min(y),
                        row[2].max(right),
                        row[3].max(bottom),
                    ];
                } else {
                    bands.push(cell.rect);
                }
            }
            for band in bands {
                result.push(band_element(band, rgba(0x207ddd50)))
            }
        } else if !move_box {
            cursor[2] = cursor[0] + pt * 1.7;
            result.push(band_element(cursor, rgb(0x0669cc)));
        }
        draw_handles(&mut result);
        let cursor = area.world([cursor[0], cursor[1]]);
        // Place the native input target at the insertion point for text services.
        // Its keyboard events update the rendered PDF rather than painting a second box.
        result.push(
            div()
                .id("pdf-text-editor")
                .absolute()
                .left(px((cursor[0] as f32) * z))
                .top(px((cursor[1] as f32) * z))
                .w(px(1.))
                .h(px(1.))
                .opacity(0.)
                .overflow_hidden()
                .when(
                    !self.doc().is_some_and(|doc| doc.allows_copying()),
                    |node| {
                        node.capture_action(|_: &gpui_component::input::Copy, _, cx| {
                            cx.stop_propagation()
                        })
                        .capture_action(
                            |_: &gpui_component::input::Cut, _, cx| cx.stop_propagation(),
                        )
                    },
                )
                .capture_key_down(cx.listener(|editor, ev: &KeyDownEvent, w, cx| {
                    if ev.keystroke.key == "escape"
                        || (ev.keystroke.key == "enter" && ev.keystroke.modifiers.secondary(cx))
                    {
                        editor.content_key(ev, w, cx);
                        w.prevent_default();
                    }
                }))
                .child(
                    Textarea::new(&d.input)
                        .aria_label("Text on page")
                        .tab_index(0)
                        .w(px((area.size[0] as f32 * z).max(60.)))
                        .text_size(px((size as f32 * z).max(6.)))
                        .h(px(44.)),
                )
                .into_any_element(),
        );
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{CellBox, Draft, hit, word};
    use crate::{Command, Editor, Preferences, Root, Tool};
    use gpui::{
        AppContext as _, Keystroke, Modifiers, TestAppContext, VisualTestContext, point, px, size,
    };

    #[cfg(debug_assertions)]
    fn text_toolbar_view(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            w.activate_window();
            editor.update(cx, |e, cx| {
                let bytes = e.session.create_blank(500., 620., 2).unwrap();
                let id = e.session.open_new("Page.pdf", bytes).unwrap();
                e.switch(Some(id), cx);
                e.dispatch(Command::Mode(Tool::Text), w, cx);
                e.prepare_content_targets(cx);
            });
            w.draw(cx).clear(cx);
        });
        view.run_until_parked();
        (editor, view)
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn toolbar_switches_after_applying_text(cx: &mut TestAppContext) {
        let (editor, mut view) = text_toolbar_view(cx);
        let page_point = |view: &mut VisualTestContext, y| {
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                e.page_bounds.get().origin + point(px(80. * e.scale), px(y * e.scale))
            })
        };
        let first = page_point(&mut view, 110.);
        view.simulate_click(first, Modifiers::default());
        view.simulate_keystrokes("a b c");
        let text_tool = view
            .debug_bounds("Text · Add, edit or move  T")
            .unwrap()
            .center();
        view.simulate_click(text_tool, Modifiers::default());
        view.update(|w, cx| {
            let e = editor.read(cx);
            let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                panic!("Clicking the active Text tool closed the draft");
            };
            assert!(e.text_input_focused(w, cx));
            assert_eq!(draft.input.read(cx).value().as_str(), "abc");
            assert!(e.toast.is_none());
        });
        let pan_tool = view.debug_bounds("Pan  H").unwrap().center();
        view.simulate_click(pan_tool, Modifiers::default());
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.tool, Tool::Pan);
            assert!(!e.content.is_editing());
            assert_eq!(e.doc().unwrap().text_blocks(0)[0].text, "abc");
        });

        view.simulate_click(text_tool, Modifiers::default());
        let second = page_point(&mut view, 210.);
        view.simulate_click(second, Modifiers::default());
        view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("x").unwrap(), cx));
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let Some(Draft::Text(draft)) = e.content.draft.as_ref() else {
                    panic!("Missing second text draft");
                };
                assert!(draft.preview.checking);
                e.dispatch(Command::Mode(Tool::Highlight), w, cx);
                e.dispatch(Command::Mode(Tool::Select), w, cx);
                assert_eq!(e.tool, Tool::Text);
            });
        });
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert_eq!(e.tool, Tool::Select);
                assert!(!e.content.is_editing());
                let doc = e.doc().unwrap();
                assert!(doc.text_blocks(0).iter().any(|block| block.text == "x"));
                assert_eq!(doc.undo_depth(), 2);
                e.dispatch(Command::Undo, w, cx);
                assert_eq!(e.doc().unwrap().text_blocks(0)[0].text, "abc");
            });
        });
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn document_controls_apply_text_before_acting(cx: &mut TestAppContext) {
        use crate::{Form, Panel, document};
        use gpui::Focusable as _;

        let (editor, mut view) = text_toolbar_view(cx);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Controls.pdf");
        let id = view.update(|_, cx| {
            editor.update(cx, |e, _| {
                let id = e.active.unwrap();
                document::save(&mut e.session, id, &path).unwrap();
                id
            })
        });
        let click = |view: &mut VisualTestContext, control| {
            let position = view.debug_bounds(control).unwrap().center();
            view.simulate_click(position, Modifiers::default());
        };
        let start_draft = |view: &mut VisualTestContext, y| {
            click(view, "Text · Add, edit or move  T");
            let position = view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                e.page_bounds.get().origin + point(px(80. * e.scale), px(y * e.scale))
            });
            view.simulate_click(position, Modifiers::default());
        };
        let has_text = |view: &mut VisualTestContext, page, text| {
            assert!(view.update(|_, cx| {
                editor
                    .read(cx)
                    .doc()
                    .unwrap()
                    .text_blocks(page)
                    .iter()
                    .any(|b| b.text == text)
            }));
        };

        start_draft(&mut view, 90.);
        view.simulate_keystrokes("a");
        click(&mut view, "save");
        view.update(|_, cx| assert!(!editor.read(cx).doc().unwrap().dirty));
        let mut saved = document::session();
        let bytes = std::sync::Arc::new(std::fs::read(&path).unwrap());
        let saved_id = saved.open("Controls.pdf", None, bytes, None).unwrap();
        assert_eq!(saved.get(saved_id).unwrap().text_blocks(0)[0].text, "a");

        start_draft(&mut view, 150.);
        let find = if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        };
        view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse("b").unwrap(), cx));
        view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse(find).unwrap(), cx));
        view.run_until_parked();
        has_text(&mut view, 0, "b");
        view.update(|w, cx| {
            let e = editor.read(cx);
            assert_eq!(e.panel, Some(Panel::Search));
            assert!(e.search.read(cx).focus_handle(cx).is_focused(w));
        });

        start_draft(&mut view, 210.);
        view.simulate_keystrokes("c");
        click(&mut view, "comments");
        has_text(&mut view, 0, "c");
        view.update(|_, cx| assert_eq!(editor.read(cx).panel, Some(Panel::Comments)));

        start_draft(&mut view, 270.);
        view.simulate_keystrokes("d");
        click(&mut view, "next");
        has_text(&mut view, 0, "d");
        view.update(|_, cx| assert_eq!(editor.read(cx).page(), 1));

        start_draft(&mut view, 90.);
        view.simulate_keystrokes("e");
        click(&mut view, "new-tab");
        has_text(&mut view, 1, "e");
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert!(matches!(
                    e.dialog.as_ref().map(|d| &d.form),
                    Some(Form::New(_))
                ));
                e.dispatch(Command::Dismiss, w, cx);
            });
        });

        start_draft(&mut view, 150.);
        view.simulate_keystrokes("f");
        view.update(|w, cx| editor.update(cx, |e, cx| e.dispatch(Command::Close(id), w, cx)));
        has_text(&mut view, 1, "f");
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.active, Some(id));
            assert!(matches!(
                e.dialog.as_ref().map(|d| &d.form),
                Some(Form::Close(false))
            ));
        });
    }

    #[gpui::test]
    fn click_into_another_paragraph_keeps_the_next_keystrokes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            w.activate_window();
            editor.update(cx, |e, cx| {
                let bytes = e.session.create_blank(500., 620., 1).unwrap();
                let id = e.session.open_new("Page.pdf", bytes).unwrap();
                e.session
                    .set_reading_colors(id, baya_pdf_engine::render::ReadingColors::WHITE_ON_BLACK);
                e.switch(Some(id), cx);
                e.dispatch(Command::Mode(Tool::Text), w, cx);
                e.prepare_content_targets(cx);
            });
            w.draw(cx).clear(cx);
        });
        view.run_until_parked();
        let pos = |view: &mut VisualTestContext, y| {
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                e.page_bounds.get().origin + point(px(80. * e.scale), px(y * e.scale))
            })
        };
        let first = pos(&mut view, 110.);
        let second = pos(&mut view, 210.);
        view.simulate_click(first, Modifiers::default());
        let type_key = |view: &mut VisualTestContext, key| {
            view.update(|w, cx| w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx));
        };
        let rendering = |view: &mut VisualTestContext| {
            view.update(|_, cx| {
                let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                    panic!("Missing first text draft")
                };
                d.rendering.expect("The preview is still pending")
            })
        };
        type_key(&mut view, "a");
        let first_render = rendering(&mut view);
        type_key(&mut view, "b");
        type_key(&mut view, "c");
        type_key(&mut view, "d");
        type_key(&mut view, "e");
        type_key(&mut view, "left");
        type_key(&mut view, "delete");
        type_key(&mut view, "backspace");
        assert_eq!(rendering(&mut view), first_render);
        // Click away while that earlier preview is pending. The latest text must be applied.
        view.simulate_click(second, Modifiers::default());
        view.simulate_keystrokes("x y z");
        view.run_until_parked();
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(e.dialog.is_none());
            let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                panic!("Second click lost text focus")
            };
            assert_eq!(d.input.read(cx).value().as_str(), "xyz");
            assert!(
                e.doc()
                    .unwrap()
                    .text_blocks(0)
                    .iter()
                    .any(|b| b.text == "abc")
            );
        });
        view.simulate_keystrokes("escape");
        view.update(|_, cx| {
            let e = editor.read(cx);
            assert!(!e.content.is_editing());
            assert!(
                !e.doc()
                    .unwrap()
                    .text_blocks(0)
                    .iter()
                    .any(|b| b.text == "xyz")
            );
        });

        // Delete from existing page text and draw before the background executor runs.
        let existing = view.update(|_, cx| {
            let e = editor.read(cx);
            let doc = e.doc().unwrap();
            let [l, b, r, t] = doc
                .text_blocks(0)
                .into_iter()
                .find(|block| block.text == "abc")
                .unwrap()
                .rect;
            let [x, y] = doc.info.pages[0].user_to_view_f64((l + r) * 0.5, (b + t) * 0.5);
            e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
        });
        view.simulate_click(existing, Modifiers::default());
        view.run_until_parked();
        view.update(|_, cx| {
            let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Missing existing text draft")
            };
            assert!(d.index.is_some());
            let pixels = d.backdrop.as_ref().unwrap().as_bytes(0).unwrap();
            assert_eq!(&pixels[..4], &[0, 0, 0, 255]);
            let input = d.input.clone();
            assert_eq!(input.read(cx).value().as_str(), "abc");
            super::select(&input, 1, 1, cx);
        });
        type_key(&mut view, "delete");
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let e = editor.read(cx);
            let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                panic!("Missing deletion draft")
            };
            assert_eq!(d.input.read(cx).value().as_str(), "ac");
            assert!(d.preview.checking && d.preview.image.is_none());
            assert_eq!(d.painted_text.as_ref().unwrap().value, "abc");
            let before = e.preview.image(0, true).unwrap();
            let info = &e.doc().unwrap().info.pages[0];
            let preview = d
                .deletion_preview(info, &before, d.backdrop.as_ref().unwrap(), cx)
                .unwrap();
            let suffix = preview
                .suffix
                .expect("The trailing letter should move before the PDF redraw");
            let deleted_advance = (d.glyphs[1].rect[2] - d.glyphs[1].rect[0]) as f32 / info.width;
            assert!((suffix.offset - deleted_advance).abs() < 1.5 / before.size(0).width.0 as f32);

            // Artwork present in both original rasters must stay put when its backdrop differs.
            let raster_size = before.size(0);
            let [width, height] = [raster_size.width.0 as u32, raster_size.height.0 as u32];
            let x = (suffix.left * width as f32).round() as usize;
            let y = (preview.clear[1] * height as f32).round() as usize;
            let at = (y * width as usize + x) * 4;
            let add_mark = |image: &gpui::RenderImage| {
                let mut pixels = image.as_bytes(0).unwrap().to_vec();
                pixels[at..at + 4].copy_from_slice(&[255; 4]);
                super::raster(width, height, pixels).unwrap()
            };
            let marked_page = add_mark(&before);
            let marked_backdrop = add_mark(d.backdrop.as_ref().unwrap());
            let marked = d
                .deletion_preview(info, &marked_page, &marked_backdrop, cx)
                .unwrap();
            assert!(marked.suffix.is_none());
        });
        #[cfg(debug_assertions)]
        assert!(view.debug_bounds("pending-text-deletion").is_some());
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Missing completed deletion draft")
            };
            assert!(!d.preview.checking && d.preview.image.is_some());
            assert_eq!(d.painted_text.as_ref().unwrap().value, "ac");
        });
        #[cfg(debug_assertions)]
        assert!(view.debug_bounds("pending-text-deletion").is_none());

        let undo = if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        };
        type_key(&mut view, undo);
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Missing text draft after undo")
            };
            assert_eq!(d.input.read(cx).value().as_str(), "abc");
        });
        #[cfg(debug_assertions)]
        assert!(view.debug_bounds("pending-text-deletion").is_none());
        view.run_until_parked();

        #[cfg(debug_assertions)]
        {
            assert!(view.debug_bounds("apply-content-draft").is_none());
            view.update(|w, cx| {
                let e = editor.read(cx);
                let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                    panic!("Missing text draft after undo")
                };
                assert!(!d.show_validation);
                w.focus(&e.focus.clone(), cx);
                w.draw(cx).clear(cx);
            });
            view.update(|w, cx| {
                let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                    panic!("Blurring text must keep the draft open")
                };
                assert!(d.show_validation);
                let input = d.input.clone();
                input.update(cx, |state, cx| state.focus(w, cx));
                super::select(&input, 1, 1, cx);
                w.draw(cx).clear(cx);
            });
            type_key(&mut view, "delete");
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                    panic!("Missing draft during background rendering")
                };
                assert!(d.preview.checking && !d.show_validation);
            });
            view.simulate_click(second, Modifiers::default());
            view.run_until_parked();
            view.update(|_, cx| {
                let e = editor.read(cx);
                assert!(
                    e.doc()
                        .unwrap()
                        .text_blocks(0)
                        .iter()
                        .any(|b| b.text == "ac")
                );
            });
        }
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn text_drag_mode_moves_and_deletes_blocks_without_typing(cx: &mut TestAppContext) {
        use crate::Edit;
        use gpui::{Focusable as _, MouseButton};
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::menus::install(cx, Default::default());
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let bytes = e.session.create_blank(500., 620., 1).unwrap();
                let id = e.session.open_new("Text.pdf", bytes).unwrap();
                e.switch(Some(id), cx);
                for (text, y) in [("Text to move", 460.), ("Neighbor", 240.)] {
                    e.edit(
                        Edit::AddText {
                            page: 0,
                            text: baya_pdf_engine::AddedText {
                                rect: [60., y, 260., y + 30.],
                                text: text.into(),
                                size: 20.,
                                ..Default::default()
                            },
                        },
                        cx,
                    )
                    .unwrap();
                }
                e.dispatch(Command::Mode(Tool::Text), w, cx);
                e.prepare_content_targets(cx);
            });
        });
        let pos = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                let doc = e.doc().unwrap();
                let block = doc
                    .text_blocks(0)
                    .into_iter()
                    .find(|b| b.text == "Text to move")
                    .unwrap();
                let [l, b, r, t] = block.rect;
                let [x, y] = doc.info.pages[0].user_to_view_f64((l + r) / 2., (b + t) / 2.);
                e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
            })
        };

        let mods = Modifiers::default();
        let origin = pos(&mut view);
        view.simulate_click(origin, mods);
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Expected a text edit draft");
            };
            let input = d.input.clone();
            assert!(input.read(cx).focus_handle(cx).is_focused(w));
            super::select(&input, 1, 1, cx);
        });
        view.simulate_keystrokes("backspace");
        view.update(|_, cx| {
            let e = editor.read(cx);
            let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                panic!("Expected a text edit draft");
            };
            assert_eq!(d.input.read(cx).value().as_str(), "ext to move");
            assert_eq!(e.doc().unwrap().text_blocks(0).len(), 2);
        });

        let click_mode = |view: &mut VisualTestContext, id| {
            let button = view.debug_bounds(id).unwrap().center();
            view.simulate_click(button, mods);
        };
        click_mode(&mut view, "text-mode-drag");
        view.update(|w, cx| {
            let e = editor.read(cx);
            assert!(e.text_drag_mode() && e.focus.is_focused(w));
        });
        click_mode(&mut view, "text-mode-edit");
        view.update(|w, cx| {
            let e = editor.read(cx);
            let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                panic!("Expected the same text edit draft");
            };
            assert!(d.input.read(cx).focus_handle(cx).is_focused(w));
            assert_eq!(d.input.read(cx).value().as_str(), "ext to move");
        });
        click_mode(&mut view, "text-mode-drag");
        let undo = if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        };
        let delete_and_undo = |view: &mut VisualTestContext, key| {
            view.simulate_keystrokes(key);
            view.update(|_, cx| {
                let e = editor.read(cx);
                let blocks = e.doc().unwrap().text_blocks(0);
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks[0].text, "Neighbor");
                assert!(e.dialog.is_none() && e.content.draft.is_none());
                assert!(matches!(e.notice_action, Some(Command::Undo)));
            });
            view.simulate_keystrokes(undo);
        };
        delete_and_undo(&mut view, "backspace");

        let origin = pos(&mut view);
        let offset = point(px(58.), px(42.));
        let destination = origin + offset;
        view.simulate_mouse_down(origin, MouseButton::Left, mods);
        view.simulate_mouse_move(destination, MouseButton::Left, mods);
        view.simulate_mouse_up(destination, MouseButton::Left, mods);
        let moved = pos(&mut view);
        assert!((moved.x - origin.x - offset.x).abs() < px(2.));
        assert!((moved.y - origin.y - offset.y).abs() < px(2.));

        view.simulate_click(moved, mods);
        delete_and_undo(&mut view, "delete");
        assert!((pos(&mut view).x - moved.x).abs() < px(2.));
    }

    #[gpui::test]
    fn drag_text_handles_commit_each_adjustment_and_keep_selection(cx: &mut TestAppContext) {
        use gpui::MouseButton;
        cx.update(|cx| {
            gpui_component::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut entity = None;
        let window = cx.open_window(size(px(1100.), px(770.)), |w, cx| {
            let editor = cx.new(|cx| Editor::new(vec![], Preferences::default(), w, cx));
            entity = Some(editor.clone());
            Root::new(editor, w, cx)
        });
        let editor = entity.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                let bytes = e.session.create_blank(500., 620., 1).unwrap();
                let id = e.session.open_new("Handles.pdf", bytes).unwrap();
                e.switch(Some(id), cx);
                e.dispatch(Command::Mode(Tool::Text), w, cx);
                e.prepare_content_targets(cx);
            });
            w.draw(cx).clear(cx);
        });
        view.run_until_parked();
        let pos = |view: &mut VisualTestContext, [x, y]: [f64; 2]| {
            view.update(|w, cx| {
                w.draw(cx).clear(cx);
                let e = editor.read(cx);
                e.page_bounds.get().origin + point(px(x as f32 * e.scale), px(y as f32 * e.scale))
            })
        };
        let area = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|_, cx| {
                let e = editor.read(cx);
                let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                    panic!("Missing text selection")
                };
                assert!(d.preview.error.is_none(), "{:?}", d.preview.error);
                (d.area, 1. / f64::from(e.scale))
            })
        };
        let drag = |view: &mut VisualTestContext, from, to| {
            let from = pos(view, from);
            let to = pos(view, to);
            let mods = Modifiers::default();
            view.simulate_mouse_down(from, MouseButton::Left, mods);
            view.simulate_mouse_move(to, MouseButton::Left, mods);
            view.simulate_mouse_up(to, MouseButton::Left, mods);
            view.run_until_parked();
        };
        let click = pos(&mut view, [90., 205.]);
        view.simulate_click(click, Modifiers::default());
        view.simulate_keystrokes("a b c");
        let (before, pt) = area(&mut view);
        let depth = view.update(|_, cx| editor.read(cx).doc().unwrap().undo_depth());
        let bottom = before.outline(pt).grip([0, 1]);
        drag(&mut view, bottom, [bottom[0], bottom[1] + 38.]);
        let (taller, pt) = area(&mut view);
        assert!((taller.size[1] - before.size[1] - 38.).abs() < 0.1);
        let border = taller.outline(pt);
        let at = border.world([border.size[0] * 0.25, 0.]);
        drag(&mut view, at, [at[0] + 13., at[1] + 25.]);
        let (moved, pt) = area(&mut view);
        assert!((moved.center[0] - taller.center[0] - 13.).abs() < 0.1);
        assert!((moved.center[1] - taller.center[1] - 25.).abs() < 0.1);
        let rotate = moved.outline(pt).rotation_handle(pt, [500., 620.]).1;
        let handle = pos(&mut view, rotate);
        let halfway = [moved.center[0] + 18., moved.center[1] - 36.];
        let destination = [moved.center[0] + 36., moved.center[1] - 36.];
        let end = pos(&mut view, destination);
        let mods = Modifiers::default();
        view.simulate_mouse_down(handle, MouseButton::Left, mods);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                // Both moves arrive before the renderer gets to finish the first one.
                e.text_move(halfway, false, w, cx);
                e.text_move(destination, false, w, cx);
                let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                    panic!("Missing text during rotation");
                };
                assert_eq!(e.doc().unwrap().undo_depth(), depth + 2);
                assert!(d.preview.checking);
                assert!((d.area.angle - 45.).abs() < 0.01);
                assert_eq!(d.visible_area(), moved);
            });
        });
        view.run_until_parked();
        view.update(|_, cx| {
            let Some(Draft::Text(d)) = editor.read(cx).content.draft.as_ref() else {
                panic!("Missing text after rotation preview");
            };
            assert_eq!(d.visible_area(), d.area);
            assert!((d.angle() - 45.).abs() < 0.01);
            let block = &d.after.as_ref().unwrap().blocks[0];
            assert!((d.angle() + block.rotation).abs() < 0.01);
        });
        view.simulate_mouse_up(end, MouseButton::Left, mods);
        let (turned, pt) = area(&mut view);
        assert!((turned.angle - 45.).abs() < 0.01);
        let right = turned.outline(pt).grip([1, 0]);
        drag(&mut view, right, right);
        view.update(|_, cx| assert_eq!(editor.read(cx).doc().unwrap().undo_depth(), depth + 3));
        drag(&mut view, right, [right[0] + 14., right[1] + 14.]);
        let (wider, _) = area(&mut view);
        assert!((wider.size[0] - turned.size[0] - 14. * 2_f64.sqrt()).abs() < 0.01);
        view.update(|w, cx| {
            editor.update(cx, |e, cx| {
                assert_eq!(e.doc().unwrap().undo_depth(), depth + 4);
                let block = &e.doc().unwrap().text_blocks(0)[0];
                assert_eq!(block.text, "abc");
                assert!((block.rotation + 45.).abs() < 0.01);
                e.dispatch(Command::Undo, w, cx);
                let Some(Draft::Text(d)) = e.content.draft.as_ref() else {
                    panic!("Undo closed the text inspector");
                };
                assert_eq!(d.area, turned);
                assert!((e.doc().unwrap().text_blocks(0)[0].rotation + 45.).abs() < 0.01);
                e.dispatch(Command::Undo, w, cx);
                assert!(e.doc().unwrap().text_blocks(0)[0].rotation.abs() < 0.01);
                e.dispatch(Command::Undo, w, cx);
                e.dispatch(Command::Undo, w, cx);
                assert!(e.doc().unwrap().text_blocks(0).is_empty());
            })
        });
    }
    #[test]
    fn unicode_word_and_hit_use_byte_offsets() {
        let s = "Café before";
        assert_eq!(word(s, 3), 0..5);
        assert_eq!(word(s, 6), 6..12);
        let c = CellBox {
            bytes: 3..5,
            rect: [10., 0., 20., 12.],
            rtl: false,
        };
        assert_eq!(hit(std::slice::from_ref(&c), [12., 4.]), 3);
        assert_eq!(hit(&[c], [19., 4.]), 5);
    }
}
