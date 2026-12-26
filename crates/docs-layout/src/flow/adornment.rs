//! Floating frames, line numbers and footnotes attached to body text.
use std::ops::Range;

use super::*;
use skaf_docs_model::props::TextFrame;

const FRAME_PASSES: usize = 4;

pub(super) fn place_frame(ctx: &mut Ctx, page: &mut PageBuilder, p: &Paragraph, block: BlockPlace) -> bool {
    if page.web || ctx.opts.view == ViewMode::Read {
        return false;
    }
    let Some(frame) = ctx.doc.styles.resolve_para_in(&p.props, None).frame else { return false };
    if (frame.horizontal.anchor.as_str(), frame.vertical.anchor.as_str()) != ("page", "page") {
        return false;
    }
    let float = frame_float(&frame);
    if frame.vertical.offset.abs() < 0.01 && float.v_align.is_none() {
        let w = frame.extent.w.map(frame_width);
        let x =
            if frame.horizontal.offset.abs() >= 0.01 || float.h_align.is_some() {
                let column = (page.col_x(), page.col_w());
                Some([1, 2].map(|number| {
                    float_rect(Some(PageFrame::new(page.sect, number, ctx.mirror)), column, page.y, w.unwrap_or(column.1), 0.0, &float).x
                }))
            } else {
                None
            };
        page.frame_column = Some(match (x, w) {
            (Some(origins), width) => FrameColumn::Positioned { origins, width },
            (None, Some(width)) => FrameColumn::FixedWidth(width),
            (None, None) => return false,
        });
        place_ordinary(ctx, page, p, block);
        page.frame_column = None;
    } else {
        let positioned = measure_frame(ctx, page, p, &frame, &float);
        paint_frame(ctx, page, p, block.index, &positioned);
        if let Some(area) = wrap_area(positioned.rect, &float, None) {
            page.framed.push(area.0);
            page.excl.push(area);
        }
        page.framed.extend(positioned.wrap.iter().map(|area| area.0));
        page.excl.extend(positioned.wrap);
    }
    true
}

fn frame_width(w: f32) -> f32 {
    w.clamp(1.0, 1584.0)
}

struct FramedText<'a> {
    page: PageFrame<'a>,
    rect: Rect,
    text: Arc<ParaLayout>,
    lead: f32,
    wrap: Vec<WrapArea>,
}

fn measure_frame<'a>(
    ctx: &mut Ctx,
    page: &PageBuilder<'a>,
    p: &Paragraph,
    frame: &TextFrame,
    float: &skaf_docs_model::para::Float,
) -> FramedText<'a> {
    let label = ctx.next_label(p);
    let equations = ctx.eq_count;
    let bounds = page_frame(ctx, page);
    let column = (page.col_x(), page.col_w());
    let initial = frame_width(frame.extent.w.unwrap_or(column.1));
    let height = |height: f32| frame.extent.h.map_or(height, |chosen| if frame.extent.h_exact { chosen } else { chosen.max(height) });
    let mut text = ctx.para_labelled(p, initial, None, &[], 0.0, label.clone());
    let width = if frame.extent.w.is_some() { initial } else { frame_width(natural_width(&text)) };
    if (width - initial).abs() > 0.01 {
        text = again(ctx, equations, |ctx| ctx.para_labelled(p, width, None, &[], 0.0, label.clone()));
    }
    let top = text.lines.first().map_or(0.0, |line| line.top);
    let position = |height_of_text| float_rect(Some(bounds), column, page.y, width, height(height_of_text), float);
    let mut rect = position(text.height);
    let hidden = left_out_objects(ctx.doc, p, None, ctx.opts.show_hidden, ctx.hide_deleted);
    let mut wrap = Vec::new();
    let mut settled = false;
    for pass in 0..=FRAME_PASSES {
        wrap.clear();
        for (index, object) in p.objects.iter().enumerate() {
            let Some((w, h, float)) = floating(object).filter(|_| !hidden(index)) else { continue };
            let (w, h) = drawn_size(ctx, Some(&bounds), object, w, h, float);
            let area = float_rect(Some(bounds), (rect.x, width), rect.y, w, h, float);
            let outline = ctx.wrap_outline(object, (area.w, area.h));
            let float = drawing_wrap(ctx.doc, float);
            wrap.extend(wrap_area(area, &float, outline.as_deref().map(Vec::as_slice)));
        }
        if pass == 0 && wrap.is_empty() {
            settled = true;
        }
        if settled || pass == FRAME_PASSES {
            break;
        }
        let rel = rel_exclusions(&wrap, rect.x, rect.y, 0.0);
        text = again(ctx, equations, |ctx| ctx.para_labelled(p, width, None, &rel, 0.0, label.clone()));
        let next = position(text.height);
        settled = (rect.x - next.x).abs() < 0.01 && (rect.y - next.y).abs() < 0.01;
        rect = next;
    }
    if !settled {
        let rel = rel_exclusions(&wrap, rect.x, rect.y, 0.0);
        text = again(ctx, equations, |ctx| ctx.para_labelled(p, width, None, &rel, 0.0, label));
        rect.h = height(text.height);
    }
    let lead = text.lines.first().map_or(0.0, |line| (line.top - top).max(0.0));
    FramedText { page: bounds, rect, text, lead, wrap }
}

fn paint_frame(ctx: &mut Ctx, page: &mut PageBuilder, paragraph: &Paragraph, index: usize, positioned: &FramedText) {
    let text = &positioned.text;
    let rect = positioned.rect;
    let origin = (rect.x, rect.y + positioned.lead);
    let references = Notes::of(ctx.doc, paragraph, text);
    let mut footnotes = Vec::new();
    for line in &text.lines {
        footnotes.extend(references.for_line(ctx, page, line, &footnotes));
    }
    references.attach(page, footnotes, text.lines.last().map_or(0, |line| line.c1));
    let path = [index as u32];
    let at = ObjFrame::new(Some(positioned.page), (rect.x, rect.w), rect.y);
    let count = text.lines.len();
    let (behind, front) = place_objects(
        ctx,
        &ObjectPlacement {
            story: StoryRef::Body,
            path: &path,
            p: paragraph,
            fragment: crate::floats::PaintSlice::new(text, (0, count), origin),
            at: &at,
            floats: &HashMap::new(),
            depth: 0,
        },
    );
    let mut items = Vec::new();
    push_para(&mut items, (StoryRef::Body, &path), text, (0, count), origin, rect.w, Edges::own(text, 0, count));
    let raised = items.len()..items.len() + front.len();
    items.extend(front);
    page.add_drawings(behind, items, raised);
}

#[derive(Default)]
pub(super) struct Notes {
    anchors: Vec<(usize, u32)>,
    direct: usize,
}

impl Notes {
    pub(super) fn of(doc: &Document, paragraph: &Paragraph, layout: &ParaLayout) -> Self {
        Self { anchors: para_notes(doc, paragraph, layout), direct: layout.notes.len() }
    }

    pub(super) fn for_line(&self, ctx: &mut Ctx, page: &PageBuilder, line: &para::Line, prepared: &[NoteBox]) -> Vec<NoteBox> {
        if page.web || self.anchors.is_empty() {
            return Vec::new();
        }
        // Each source is ordered by cluster. Direct references keep priority over
        // notes in text boxes, including when both occur on the same line.
        let (direct, indirect) = self.anchors.split_at(self.direct);
        let from = line.c0;
        let until = line.c1;
        let in_line = |entries: &[(usize, u32)]| {
            let start = entries.partition_point(|(position, _)| *position < from);
            let end = entries.partition_point(|(position, _)| *position < until);
            start..end
        };
        let anchors = direct.get(in_line(direct)).unwrap_or_default().iter().chain(indirect.get(in_line(indirect)).unwrap_or_default());
        let doc = ctx.doc;
        let mut notes = Vec::new();
        for &(_, id) in anchors {
            if page.notes.iter().chain(prepared).any(|note| note.id == id) {
                continue;
            }
            if let Some(part) = doc.parts.get(&id).filter(|part| part.kind == PartKind::Footnote) {
                let layout = layout_box(ctx, BoxInput::other(StoryRef::part(id), &part.blocks, page.sect.text_width(), 0, None));
                notes.push(NoteBox::new(id, layout.items, layout.height));
            }
        }
        notes
    }

    pub(super) fn attach(&self, page: &mut PageBuilder, mut new: Vec<NoteBox>, cluster_end: usize) {
        if !new.is_empty() {
            let visible =
                self.anchors.iter().filter_map(|&(cluster, id)| (cluster < cluster_end).then_some(id)).collect::<std::collections::HashSet<_>>();
            new.retain(|note| visible.contains(&note.id));
        }
        let before = page.notes_h();
        page.notes.append(&mut new);
        if page.balance.is_some() {
            page.cap_columns();
        } else {
            page.bottom -= page.notes_h() - before;
        }
    }
}

pub(super) fn line_room(page: &PageBuilder, line: &para::Line, style: &ResolvedPara, no_notes: bool) -> f32 {
    use skaf_docs_model::props::LineSpacing;
    if no_notes && page.at_margin() && matches!(style.line_spacing, LineSpacing::Multiple(scale) if scale > 1.0) {
        (line.height - line.leading).clamp(0.0, line.height)
    } else {
        line.height
    }
}

pub(super) fn can_split_notes(page: &PageBuilder, new: &[NoteBox], attached: &[NoteBox], line_bottom: f32) -> bool {
    let Some((last, earlier)) = attached.split_last() else { return false };
    let below = page.body_floor().max(line_bottom);
    let separator = page.seps.sep_h(page.notes.first().is_some_and(|note| note.cont));
    let reserved: f32 = page.notes.iter().chain(new).chain(earlier).map(|note| note.h).sum();
    below + separator + reserved + last.first_piece() + page.seps.notice_h() <= page.orig_bottom + 0.01
}

pub(super) fn line_numbers(
    ctx: &mut Ctx,
    page: &mut PageBuilder,
    layout: &ParaLayout,
    range: Range<usize>,
    y: f32,
    skip: Option<usize>,
) -> impl Iterator<Item = Placed> {
    let mut output = Vec::new();
    let config = page.sect.line_numbers.clone().filter(|_| !page.web && layout.rp.style != "Header" && !layout.rp.suppress_line_numbers);
    if let (Some(config), Some(first)) = (config, layout.lines.get(range.start)) {
        for index in range {
            let Some(line) = layout.lines.get(index).filter(|line| !line.beside && skip != Some(index)) else { continue };
            if index == 0 && layout.shares_line() {
                continue;
            }
            page.line_no = page.line_no.saturating_add(1);
            let label = page.line_no.saturating_add(config.start.saturating_sub(1));
            if config.count_by > 1 && !label.is_multiple_of(config.count_by) {
                continue;
            }
            let number = ctx.number_para(label);
            let first_number = number.lines.first();
            let width = first_number.and_then(|line| line.xs.last().copied()).unwrap_or(10.0);
            let baseline = first_number.map_or(10.0, |line| line.baseline);
            let distance = if config.distance > 0.0 { config.distance } else { 18.0 };
            let y = y + (line.top - first.top) + (line.baseline - line.top) - baseline;
            output.push(Placed::Lines {
                story: DECOR_STORY,
                path: Path(Vec::new()),
                para: number,
                l0: 0,
                l1: 1,
                x: page.column_x() - distance - width,
                y,
                turn: TextDirection::Horizontal,
            });
        }
    }
    output.into_iter()
}
