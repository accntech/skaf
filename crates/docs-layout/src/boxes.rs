//! Local flow for stories that are measured as a single box.
use skaf_docs_model::{
    PartKind, Table,
    props::{ParaProps, TextFrame},
};

use super::ctx::{Ctx, Joining, page_anchored};
use super::floats::{
    AnchoredFloat, AreaKind, ObjFrame, ObjectPlacement, WrapArea, align_in, drawing_wrap, drawn_size, float_rect, floating, left_out_objects,
    place_objects, rel_exclusions, wrap_area,
};
use super::flow::again;
use super::page::{PageFrame, margin_y};
use super::table_flow::below;
use super::{
    Anchor, Arc, Block, Blocks, Border, Document, Float, FloatAlign, HashMap, ParaLayout, Paragraph, Path, Placed, Rect, StoryRef, TableFloat,
    TextDirection, Wrap, WrapText, display, para, table,
};

#[derive(Clone, Copy)]
enum BoxContext<'a> {
    Story(Option<PageFrame<'a>>),
    Cell { text: Option<&'a para::CellText>, bounds: Option<(f32, f32)> },
}

#[derive(Clone, Copy)]
pub(crate) struct BoxInput<'a> {
    story: StoryRef,
    blocks: &'a Blocks,
    prefix: &'a [u32],
    width: f32,
    context: BoxContext<'a>,
    depth: usize,
}

impl<'a> BoxInput<'a> {
    pub(crate) fn other(story: StoryRef, blocks: &'a Blocks, width: f32, depth: usize, frame: Option<PageFrame<'a>>) -> Self {
        let context = BoxContext::Story(frame);
        Self { story, blocks, prefix: Default::default(), width, depth, context }
    }

    pub(crate) fn cell(story: StoryRef, blocks: &'a Blocks, prefix: &'a [u32], width: f32, text: Option<&'a para::CellText>, depth: usize) -> Self {
        Self { story, blocks, prefix, width, depth, context: BoxContext::Cell { text, bounds: None } }
    }

    /// The table's cell frame constrains how inline content and floats can extend.
    pub(crate) fn cell_edges(mut self, left: f32, right: f32) -> Self {
        if let BoxContext::Cell { bounds, .. } = &mut self.context {
            *bounds = Some((left, right));
        }
        self
    }

    /// A new probe width for a box without fixed table cell edges.
    pub(crate) fn probe_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub(crate) fn width(self) -> f32 {
        self.width
    }
}

#[derive(Default)]
pub(crate) struct BoxLayout {
    pub(crate) items: Vec<Placed>,
    pub(crate) table_areas: Vec<Rect>,
    page_tables: Vec<usize>,
    pub(crate) height: f32,
    pub(crate) floats_bottom: f32,
    pub(crate) last_top: f32,
    pub(crate) mark_top: Option<f32>,
}

impl BoxLayout {
    /// Only the final footer pass needs the page-relative exclusions.
    pub(crate) fn into_page_wraps(self, x: f32, y: f32) -> Vec<WrapArea> {
        self.page_tables
            .into_iter()
            .map(|index| {
                let mut rect = self.table_areas[index];
                rect.x += x;
                rect.y += y;
                (rect, false, None, WrapText::BothSides, AreaKind::Table)
            })
            .collect()
    }
}

pub(crate) fn layout_box(ctx: &mut Ctx, input: BoxInput<'_>) -> BoxLayout {
    let story = input.story;
    let hide = ctx.hide_deleted;
    let joined = ctx.joined;
    ctx.hide_deleted = ctx.opts.hides_deleted(story);

    let default_cell = para::CellText::default();
    let (cell, cell_edges, page) = match input.context {
        BoxContext::Story(frame) => (None, None, frame),
        BoxContext::Cell { text, bounds } => (Some(text.unwrap_or(&default_cell)), bounds, None),
    };
    let kind = match story {
        StoryRef(Some(id)) => ctx.doc.parts.get(&id).map(|part| part.kind),
        _ => None,
    };
    let compat = ctx.doc.settings.effective_compat_mode();
    let mut draw = BoxFlow {
        out: BoxLayout::default(),
        flow: FlowPosition::default(),
        wrapping: WrapState::default(),
        behind: Vec::new(),
        options: BoxOptions {
            story,
            width: input.width,
            depth: input.depth,
            blocks: input.blocks,
            page,
            cell,
            cell_edges,
            outer_joined: joined,
            frames: kind != Some(PartKind::TextBox),
            footer: kind == Some(PartKind::Footer),
            legacy_header: cell.is_none() && kind == Some(PartKind::Header) && compat < skaf_docs_model::COMPAT_MODE_CURRENT,
            compat,
        },
    };
    let mut path = input.prefix.to_vec();
    path.push(0);
    for (index, block) in input.blocks.iter().enumerate() {
        if let Some(component) = path.last_mut() {
            *component = index as u32;
        }
        draw.out.last_top = draw.flow.cursor.max(0.0);
        draw.out.mark_top = None;
        match block.as_ref() {
            Block::Text(p) => draw.paragraph(ctx, index, &path, p),
            Block::Grid(t) => draw.table(ctx, &path, t),
        }
    }

    let cursor = draw.flow.cursor;
    let overhead = draw.wrapping.header_reach.into_iter().filter(|r| r.0 < cursor).map(|r| r.1).fold(0.0, f32::max);
    draw.out.height = cursor.max(overhead);
    if !draw.behind.is_empty() {
        draw.behind.append(&mut draw.out.items);
        draw.out.items = draw.behind;
    }
    ctx.hide_deleted = hide;
    ctx.joined = joined;
    draw.out
}

struct BoxOptions<'a> {
    story: StoryRef,
    width: f32,
    depth: usize,
    blocks: &'a Blocks,
    page: Option<PageFrame<'a>>,
    cell: Option<&'a para::CellText>,
    cell_edges: Option<(f32, f32)>,
    outer_joined: Option<Joining>,
    frames: bool,
    footer: bool,
    legacy_header: bool,
    compat: u32,
}

impl BoxOptions<'_> {
    fn has_frame(&self, frame: &TextFrame) -> bool {
        self.frames && (self.cell.is_none() || frame.vertical.anchor == "text")
    }

    fn separate_spacing(&self, doc: &Document) -> bool {
        self.cell.is_some() && doc.settings.allow_space_of_same_style_in_table && matches!(self.compat, 11 | 12 | 14)
    }
}

#[derive(Default)]
struct FlowPosition {
    cursor: f32,
    line_end: f32,
    after: f32,
    automatic: bool,
    listed: bool,
    style: Option<(String, bool)>,
    joint: Option<Joint>,
}

struct Spacing {
    contextual: bool,
    applied: f32,
}

impl FlowPosition {
    fn before(&mut self, index: usize, paragraph: &ParaLayout, listed: bool, separate: bool, sum: bool) -> Spacing {
        let p = &paragraph.rp;
        let contextual = p.contextual_spacing && !separate;
        let mut applied = p.space_before;
        if let Some((_, trim_after)) = self.style.as_ref().filter(|(style, _)| style == &p.style && !separate) {
            if *trim_after {
                applied = (applied - self.remove_after()).max(0.0);
            }
            if contextual {
                applied = 0.0;
            }
        }
        if index > 0 && self.listed && listed {
            if self.automatic {
                self.remove_after();
            }
            if p.before_auto {
                applied = 0.0;
            }
        }
        if index == 0 {
            if p.before_auto {
                applied = 0.0;
            }
        } else {
            if self.after > 0.0 && !sum {
                applied -= self.after;
            }
            applied = applied.max(0.0);
        }
        Spacing { contextual, applied }
    }

    fn remove_after(&mut self) -> f32 {
        let amount = std::mem::take(&mut self.after);
        self.cursor -= amount;
        amount
    }
}

#[derive(Default)]
struct WrapState {
    areas: Vec<WrapArea>,
    table_obstacles: Vec<Rect>,
    header_reach: Vec<(f32, f32)>,
}

struct BoxFlow<'a> {
    options: BoxOptions<'a>,
    out: BoxLayout,
    behind: Vec<Placed>,
    flow: FlowPosition,
    wrapping: WrapState,
}

#[derive(Default)]
struct FloatPositions {
    local: HashMap<usize, AnchoredFloat>,
    pinned: HashMap<usize, Rect>,
}

struct TextStart {
    anchor_y: f32,
    applied_space: f32,
}

impl BoxFlow<'_> {
    fn paragraph(&mut self, ctx: &mut Ctx, index: usize, path: &[u32], source: &Paragraph) {
        let options = &self.options;
        let character = options.cell.and_then(para::CellText::character);
        let mark_hidden = ctx.mark_hidden(source, character);
        let invisible = mark_hidden && ctx.text_hidden(source, character);
        let joint = self.flow.joint.take().filter(|joint| joint.next == index);
        if invisible {
            self.flow.joint = joint.map(|joint| Joint { next: index + 1, ..joint });
        }
        let continuation = joint.filter(|_| !invisible).and_then(|joint| ContinuedLine::for_paragraph(ctx, options, source, joint));
        let p = continuation.as_ref().map_or(source, |next| &next.paragraph);
        let label = ctx.next_label(p);
        let listed = label.is_some();
        let mut layout = ctx.para_labelled(p, options.width, options.cell, &[], 0.0, label.clone());
        if let Some(frame) = layout.rp.frame.clone().filter(|frame| options.has_frame(frame)) {
            let width = frame.extent.w.unwrap_or_else(|| natural_width(&layout)).clamp(1.0, 1584.0);
            if (width - options.width).abs() > 0.01 {
                layout = ctx.para_labelled(p, width, options.cell, &[], 0.0, label);
            }
            self.frame(path, &frame, &layout, width);
            return;
        }

        let spacing = self.flow.before(index, &layout, listed, options.separate_spacing(ctx.doc), ctx.doc.settings.sum_paragraph_spacing);
        let anchor_y = continuation.as_ref().map_or(self.flow.cursor, |next| next.joint.top);
        self.flow.cursor += spacing.applied;
        if let Some(next) = &continuation {
            self.flow.cursor = next.joint.top + next.gap;
        }

        let at = TextStart { anchor_y, applied_space: spacing.applied };
        let before = self.wrapping.areas.len();
        if let Some(next) = &continuation {
            self.wrapping.areas.extend(next.areas.iter().cloned());
        }
        let after = self.wrapping.areas.len();
        let objects = self.floats(ctx, p, &at);
        let areas = &mut self.wrapping.areas;
        let relative = rel_exclusions(areas, 0.0, self.flow.cursor, at.applied_space);
        if !relative.is_empty() {
            layout = ctx.para_labelled(p, self.options.width, self.options.cell, &relative, at.applied_space, label);
        }
        if after != before {
            areas.drain(before..after);
        }

        let edges = self.emit_paragraph(ctx.doc, index, path, &layout);
        let top = self.flow.cursor + gap_above(&layout, edges);
        if mark_hidden && !invisible {
            self.flow.joint = Joint::after(&layout, (0, layout.lines.len()), index, (0.0, top), edges.bottom);
        }
        self.emit_objects(ctx, (path, p), &layout, (at.anchor_y, top), &objects);
        self.finish_paragraph(ctx, index, &layout, spacing, (listed, edges), continuation.as_ref());
    }

    fn emit_paragraph(&mut self, doc: &Document, index: usize, path: &[u32], layout: &Arc<ParaLayout>) -> Edges {
        let options = &self.options;
        let cell = options.cell.and_then(para::CellText::paragraph);
        let above = joined(doc, options.blocks, index, index.checked_sub(1), cell);
        let below = joined(doc, options.blocks, index, index.checked_add(1), cell);
        let range = (0, layout.lines.len());
        let mut edges = Edges::own(layout, range.0, range.1).sharing(layout);
        edges.below = below;
        if above {
            edges.top = 0.0;
        }
        if below {
            edges.bottom = 0.0;
        }
        let top = self.flow.cursor + gap_above(layout, edges);
        edges.bridge = above.then(|| (top - self.flow.line_end).max(0.0));
        let items = &mut self.out.items;
        let start = items.len();
        self.flow.line_end = push_para(items, (options.story, path), layout, range, (0.0, top), options.width, edges);
        self.out.mark_top = mark_top(layout, top);
        shade_to_cell_edges(&mut items[start..], layout, options.width, options.cell_edges);
        edges
    }

    fn finish_paragraph(
        &mut self,
        ctx: &mut Ctx,
        index: usize,
        layout: &ParaLayout,
        spacing: Spacing,
        (listed, edges): (bool, Edges),
        continuation: Option<&ContinuedLine>,
    ) {
        let p = &layout.rp;
        let normal_in_cell = || self.options.cell.is_some() && spacing.contextual && (p.style == "Normal" || ctx.doc.styles.get(&p.style).is_none());
        let terminal = index + 1 == self.options.blocks.len();
        let after = if terminal && (p.after_auto || normal_in_cell()) { 0.0 } else { p.space_after };
        self.flow.cursor += edges.top + layout.height + edges.bottom;
        if let Some(next) = continuation {
            self.flow.cursor = self.flow.cursor.max(next.joint.bottom());
            ctx.joined = self.options.outer_joined;
        }
        self.flow.cursor += after;
        self.flow.after = after;
        self.flow.automatic = p.after_auto;
        self.flow.listed = listed;
        self.flow.style = Some((p.style.clone(), spacing.contextual));
    }

    fn frame(&mut self, path: &[u32], frame: &TextFrame, layout: &Arc<ParaLayout>, width: f32) {
        let height = frame.extent.h.map_or(layout.height, |h| if frame.extent.h_exact { h } else { h.max(layout.height) });
        let float = frame_float(frame);
        let rect = float_rect(self.options.page, (0.0, self.options.width), self.flow.cursor, width, height, &float);
        let count = layout.lines.len();
        push_para(&mut self.out.items, (self.options.story, path), layout, (0, count), (rect.x, rect.y), width, Edges::own(layout, 0, count));
        self.wrapping.areas.extend(wrap_area(rect, &float, None));
        self.wrapping.table_obstacles.push(rect);
        self.out.floats_bottom = self.out.floats_bottom.max(rect.bottom());
    }

    fn floats(&mut self, ctx: &mut Ctx, p: &Paragraph, at: &TextStart) -> FloatPositions {
        let mut positions = FloatPositions::default();
        if p.objects.is_empty() {
            return positions;
        }
        let options = &self.options;
        let col = (0.0, options.width);
        let suppressed = left_out_objects(ctx.doc, p, options.cell.and_then(para::CellText::character), ctx.opts.show_hidden, ctx.hide_deleted);
        for (index, object) in p.objects.iter().enumerate() {
            let Some((width, height, float)) = floating(object).filter(|_| !suppressed(index)) else { continue };
            let pinned = options.cell.is_some() && float.outside_cell && page_anchored(float);
            if let Some(pin) = ctx.pin.as_ref().filter(|pin| pinned && pin.story == options.story) {
                let sect = pin.sect.clone();
                let page = PageFrame::new(&sect, pin.number, pin.mirror).with_margins(pin.margin_area);
                let (w, h) = drawn_size(ctx, Some(&page), object, width, height, float);
                positions.pinned.insert(index, float_rect(Some(page), col, at.anchor_y, w, h, float));
                continue;
            }

            let (w, h) = drawn_size(ctx, options.page.as_ref(), object, width, height, float);
            let y = if float.v_rel == Anchor::Paragraph { at.anchor_y } else { self.flow.cursor };
            let mut rect = float_rect(options.page, col, y, w, h, float);
            if !float.outside_cell
                && float.h_align.is_none()
                && float.wrap != Wrap::InFrontOfText
                && let Some((left, right)) = options.cell_edges
            {
                rect.x = keep_in_cell(rect.x, rect.w, left, right);
            }
            if options.legacy_header && legacy_wrap(float.wrap, options.compat) {
                if float.wrap == Wrap::TopAndBottom {
                    let projected = float.spin().bounds(rect);
                    let margin = if float.dist_bottom.is_finite() { float.dist_bottom.clamp(0.0, 1584.0) } else { 0.0 };
                    self.wrapping.header_reach.push((projected.y, projected.bottom() + margin));
                }
            } else {
                let outline = ctx.wrap_outline(object, (rect.w, rect.h));
                let adjusted = drawing_wrap(ctx.doc, float);
                self.wrapping.areas.extend(wrap_area(rect, &adjusted, outline.as_deref().map(Vec::as_slice)));
            }
            positions.local.insert(index, AnchoredFloat::new(rect));
        }
        positions
    }

    fn emit_objects(
        &mut self,
        ctx: &mut Ctx,
        (path, p): (&[u32], &Paragraph),
        layout: &ParaLayout,
        (anchor_y, top): (f32, f32),
        floats: &FloatPositions,
    ) {
        if p.objects.is_empty() {
            return;
        }
        let options = &self.options;
        let at = ObjFrame::new(options.page, (0.0, options.width), anchor_y).in_box(options.cell.and_then(para::CellText::character), &floats.pinned);
        let (back, front) = place_objects(
            ctx,
            &ObjectPlacement {
                story: options.story,
                path,
                p,
                fragment: crate::floats::PaintSlice::new(layout, (0, layout.lines.len()), (0.0, top)),
                at: &at,
                floats: &floats.local,
                depth: options.depth,
            },
        );
        let bottom = back
            .iter()
            .chain(&front)
            .filter_map(|item| {
                if let Placed::Object { rect, spin, wrap, .. } = item
                    && !matches!(*wrap, Wrap::Inline | Wrap::BehindText | Wrap::InFrontOfText)
                {
                    Some(spin.bounds(*rect).bottom())
                } else {
                    None
                }
            })
            .fold(self.out.floats_bottom, f32::max);
        self.out.floats_bottom = bottom;
        self.behind.extend(back);
        self.out.items.extend(front);
    }

    fn table(&mut self, ctx: &mut Ctx, path: &[u32], source: &Table) {
        let options = &self.options;
        let float = source.props.float.as_ref();
        let intrinsic_footer = options.footer && options.cell.is_none() && options.page.is_none();
        if options.depth > 8 || (intrinsic_footer && float.is_some_and(|float| float.v_rel == Anchor::Page)) {
            return;
        }
        let layout = table::layout_table(ctx, options.story, source, path, options.width, options.depth + 1, options.cell.is_some());
        let (x, mut y) = match float {
            None => (layout.x, below(&self.wrapping.areas, self.flow.cursor, layout.x, layout.x + layout.width)),
            Some(float) => {
                let shift = table::float_offset_shift(ctx, source);
                let rect = table_rect(options, &layout, float, self.flow.cursor, shift, &self.wrapping.table_obstacles);
                let area = table_wrap(rect, float);
                self.wrapping.areas.push((area, false, None, WrapText::BothSides, AreaKind::Table));
                self.wrapping.table_obstacles.push(area);
                if float.v_rel == Anchor::Page {
                    self.out.page_tables.push(self.out.table_areas.len());
                }
                self.out.table_areas.push(area);
                self.out.floats_bottom = self.out.floats_bottom.max(area.bottom());
                (rect.x, rect.y)
            }
        };
        for row in layout.rows {
            self.out.items.extend(row.items.into_iter().map(|mut item| {
                item.translate(x, y);
                item
            }));
            y += row.height;
        }
        if float.is_none() {
            self.flow.cursor = y;
            self.flow.after = 0.0;
            self.flow.style = None;
        }
    }
}

fn legacy_wrap(wrap: Wrap, mode: u32) -> bool {
    match wrap {
        Wrap::Square | Wrap::TopAndBottom => true,
        Wrap::Tight | Wrap::Through => mode == 14,
        _ => false,
    }
}

fn gap_above(layout: &ParaLayout, edges: Edges) -> f32 {
    edges.top + layout.lines.first().map_or(0.0, |first| first.top.max(0.0))
}

fn mark_top(layout: &ParaLayout, y: f32) -> Option<f32> {
    let index = layout.lines.len().checked_sub(1)?;
    let first = layout.lines.first()?;
    let last = layout.lines.get(index)?;
    mark_alone(layout, index).then_some(y + (last.top - first.top))
}

pub(crate) fn mark_alone(layout: &ParaLayout, index: usize) -> bool {
    let [.., previous, last] = &layout.lines[..] else { return false };
    if index != layout.lines.len() - 1 || previous.end != para::LineEnd::LineBreak {
        return false;
    }
    layout.clusters.get(last.c0..last.c1).is_some_and(|clusters| clusters.iter().all(|item| item.kind == para::ClKind::Marker))
}

pub(crate) fn natural_width(layout: &ParaLayout) -> f32 {
    let mut widest = 0.0_f32;
    for (index, line) in layout.lines.iter().enumerate() {
        let extent = if line.vis.is_empty() {
            match (layout.x_of(index, line.start), layout.x_of(index, line.stop)) {
                (Some(a), Some(b)) => (b - a).abs(),
                _ => 0.0,
            }
        } else {
            let mut bounds = (f32::INFINITY, f32::NEG_INFINITY);
            let mut include = |start: f32, end: f32| {
                bounds.0 = bounds.0.min(start.min(end));
                bounds.1 = bounds.1.max(start.max(end));
            };
            for span in &line.vis {
                include(span.x, span.x + span.w);
            }
            if let Some((_, _, width)) = line.hyphen {
                let x = line.hyphen_x(width);
                include(x, x + width);
            }
            bounds.1 - bounds.0
        };
        let first_indent = if index == 0 { layout.rp.indent_first.max(0.0) } else { 0.0 };
        widest = widest.max(extent + first_indent);
    }
    widest + layout.rp.indent_left.max(0.0) + layout.rp.indent_right.max(0.0)
}

pub(crate) fn frame_float(frame: &TextFrame) -> Float {
    let mut result = Float {
        x: frame.horizontal.offset,
        y: frame.vertical.offset,
        dist: frame.horizontal.padding,
        dist_top: frame.vertical.padding,
        dist_bottom: frame.vertical.padding,
        h_rel: frame_anchor(&frame.horizontal.anchor, Anchor::Column),
        v_rel: frame_anchor(&frame.vertical.anchor, Anchor::Paragraph),
        h_align: frame.horizontal.alignment.as_deref().and_then(frame_alignment),
        v_align: frame.vertical.alignment.as_deref().and_then(frame_alignment),
        ..Float::default()
    };
    result.wrap = match frame.wrap.as_str() {
        "none" => Wrap::InFrontOfText,
        "through" => Wrap::Through,
        "tight" => Wrap::Tight,
        "notBeside" => Wrap::TopAndBottom,
        _ => Wrap::Square,
    };
    result
}

fn frame_anchor(value: &str, default: Anchor) -> Anchor {
    match value {
        "page" => Anchor::Page,
        "margin" => Anchor::Margin,
        _ => default,
    }
}

fn frame_alignment(value: &str) -> Option<FloatAlign> {
    Some(match value {
        "top" | "left" => FloatAlign::Start,
        "bottom" | "right" => FloatAlign::End,
        "inside" => FloatAlign::Inside,
        "outside" => FloatAlign::Outside,
        "center" => FloatAlign::Center,
        _ => return None,
    })
}

fn table_rect(options: &BoxOptions, table: &table::TableLayout, float: &TableFloat, y: f32, shift: f32, obstacles: &[Rect]) -> Rect {
    let w = table.width.clamp(1.0, 100_000.0);
    let h = table.rows.iter().map(|row| row.height).sum::<f32>().clamp(0.0, 100_000.0);
    let page_relative_y = matches!(float.v_rel, Anchor::Page | Anchor::Margin);
    let mut horizontal = (0.0, options.width);
    let mut vertical = (y, 0.0);
    if let Some(page) = options.page {
        let (left, _, mirror) = page.sides();
        horizontal = match float.h_rel {
            Anchor::Page => (-mirror - page.origin.0, page.sect.page_w),
            Anchor::Margin => (left - mirror - page.origin.0, page.sect.text_width()),
            _ => horizontal,
        };
        vertical = match float.v_rel {
            Anchor::Page => (-page.origin.1, page.sect.page_h),
            Anchor::Margin => {
                let (top, height) = margin_y(&page);
                (top - page.origin.1, height)
            }
            _ => vertical,
        };
    }
    let no_vertical_frame = options.page.is_none() && page_relative_y;
    let offset = if no_vertical_frame { 0.0 } else { float.y };
    let alignment = float.v_align.filter(|_| !no_vertical_frame);
    let x = align_in(horizontal, float.x, w, PageFrame::h_align(options.page.as_ref(), float.h_align))
        - if float.h_align.is_none() { shift } else { 0.0 };
    let y = align_in(vertical, offset, h, alignment);
    clear_of_float_tables(Rect::new(x, y, w, h), float, options.compat >= 15, horizontal.0 - shift, obstacles)
}

fn table_wrap(rect: Rect, float: &TableFloat) -> Rect {
    let [left, top, right, bottom] = float.dist_from_text();
    rect.inset(-left, -top, -right, -bottom)
}

pub(crate) fn clear_of_float_tables(mut rect: Rect, float: &TableFloat, modern: bool, text_left: f32, occupied: &[Rect]) -> Rect {
    if float.overlap {
        return rect;
    }
    let [left, top, _, _] = float.dist_from_text();
    let preserve_offset = modern && float.h_align.is_none() && float.x >= 0.0 && matches!(float.h_rel, Anchor::Margin | Anchor::Column);
    // Limit the number of chains of intersecting tables a document can force for one placement.
    for _ in 0..64 {
        let area = table_wrap(rect, float);
        let mut next = None;
        for obstacle in occupied {
            if obstacle.intersects(&area) {
                let bottom = obstacle.bottom() + top;
                next = Some(next.map_or(bottom, |old: f32| old.max(bottom)));
            }
        }
        let Some(y) = next else { break };
        let x = if preserve_offset { rect.x.max(text_left + left) } else { rect.x };
        if (x, y) == (rect.x, rect.y) {
            break;
        }
        rect.x = x;
        rect.y = y;
    }
    rect
}

pub(crate) fn keep_in_cell(x: f32, width: f32, left: f32, right: f32) -> f32 {
    let start = skaf_docs_geom::finite(left);
    let limit = right - width;
    match limit.partial_cmp(&start) {
        Some(std::cmp::Ordering::Greater) if limit.is_finite() => {
            if x.is_nan() {
                start
            } else {
                x.clamp(start, limit)
            }
        }
        _ => start,
    }
}

#[cfg(test)]
pub(crate) const BOX_INSET_X: f32 = 7.2;
#[cfg(test)]
pub(crate) const BOX_INSET_Y: f32 = 3.6;

pub(crate) fn fit_box(mut items: Vec<Placed>, height: f32) -> Vec<Placed> {
    let cutoff = height + 0.5;
    let mut has_line = false;
    items.retain_mut(|item| {
        if let Some(bounds) = item.turned_bounds() {
            return bounds.y < cutoff;
        }
        match item {
            Placed::Lines { para, l0, l1, y, .. } => {
                let Some(first) = para.lines.get(*l0) else { return false };
                let mut end = *l0;
                for line in para.lines.iter().take(*l1).skip(*l0) {
                    if has_line && *y + (line.top - first.top) + line.height > cutoff {
                        break;
                    }
                    end += 1;
                    has_line = true;
                }
                *l1 = end;
                *l0 < end
            }
            Placed::Fill { rect, .. } => {
                if rect.y < cutoff {
                    rect.h = rect.h.min(cutoff - rect.y);
                    true
                } else {
                    false
                }
            }
            Placed::Rule { x0, y0, x1, y1, .. } | Placed::PageRule { x0, y0, x1, y1, .. } => {
                if y0.min(*y1).partial_cmp(&cutoff) != Some(std::cmp::Ordering::Less) {
                    return false;
                }
                if *y0 > cutoff || *y1 > cutoff {
                    let clip = table::border_x_at(*x0, *y0, *x1, *y1, cutoff);
                    if *y0 > cutoff {
                        *x0 = clip;
                        *y0 = cutoff;
                    }
                    if *y1 > cutoff {
                        *x1 = clip;
                        *y1 = cutoff;
                    }
                }
                true
            }
            Placed::Image { rect, .. }
            | Placed::Shape { rect, .. }
            | Placed::PageArt { rect, .. }
            | Placed::Graphic { rect, .. }
            | Placed::Clip { rect, .. }
            | Placed::Cell { rect, .. }
            | Placed::Object { rect, .. } => rect.y < cutoff,
        }
    });
    items
}

pub(crate) fn joined(doc: &Document, blocks: &Blocks, current: usize, neighbor: Option<usize>, cell: Option<&ParaProps>) -> bool {
    let properties = |index| match blocks.get(index).map(Arc::as_ref) {
        Some(Block::Text(p)) if p.section.is_none() || !p.text.is_empty() => Some(&p.props),
        _ => None,
    };
    let Some(this) = properties(current) else { return false };
    let resolved = doc.styles.resolve_para_in(this, cell);
    let Some(borders) = resolved.borders else { return false };
    let Some(other) = neighbor.and_then(properties) else { return false };
    let resolved_other = doc.styles.resolve_para_in(other, cell);
    resolved_other.borders == Some(borders)
        && (resolved.indent_left, resolved.indent_right) == (resolved_other.indent_left, resolved_other.indent_right)
}

fn border_room(border: Option<Border>) -> f32 {
    match border.filter(Border::is_visible) {
        Some(border) => skaf_docs_geom::finite(border.metrics.width + border.metrics.space).max(0.0),
        None => 0.0,
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Edges {
    pub(crate) top: f32,
    pub(crate) bottom: f32,
    /// Distance to bridge to the preceding border, including a zero-length join.
    pub(crate) bridge: Option<f32>,
    pub(crate) below: bool,
}

impl Edges {
    pub(crate) fn own(layout: &ParaLayout, first: usize, end: usize) -> Self {
        let borders = layout.rp.borders.unwrap_or_default();
        let top = borders.outer[0].filter(|_| first == 0);
        let bottom = borders.outer[2].filter(|_| end >= layout.lines.len());
        Self { top: border_room(top), bottom: border_room(bottom), ..Self::default() }
    }

    pub(crate) fn sharing(mut self, layout: &ParaLayout) -> Self {
        if !layout.shares_line() {
            return self;
        }
        self.top = 0.;
        if layout.lines.get(1).is_none() {
            self.bottom = 0.;
        }
        self
    }
}

/// Cursor and geometry for a paragraph whose last line can be shared.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Joint {
    pub(crate) next: usize,
    pub(crate) top: f32,
    pub(crate) height: f32,
    baseline: f32,
    left: f32,
    end: f32,
    bottom: f32,
}

impl Joint {
    pub(crate) fn after(layout: &ParaLayout, (first, end): (usize, usize), block: usize, (x, y): (f32, f32), room: f32) -> Option<Self> {
        let last_index = end.checked_sub(1)?;
        let first = layout.lines.get(first)?;
        let last = layout.lines.get(last_index)?;
        if layout.rp.bidi || !last.vis.is_empty() {
            return None;
        }
        let top = y + last.top - first.top;
        Some(Self {
            next: block.checked_add(1)?,
            top,
            height: last.height,
            baseline: last.baseline - last.top,
            left: x,
            end: x + layout.x_of(last_index, layout.text_len)?,
            bottom: top + last.height + room,
        })
    }
    pub(crate) fn bottom(&self) -> f32 {
        self.bottom
    }

    pub(crate) fn fit(&self, ctx: &mut Ctx, paragraph: &Paragraph, width: f32, cell: Option<&para::CellText>) -> (f32, Vec<WrapArea>) {
        let measurement = again(ctx, ctx.eq_count, |ctx| ctx.para_labelled(paragraph, width, cell, &[], 0.0, None));
        let (gap, height) = match measurement.lines.first() {
            Some(line) => ((self.baseline - (line.baseline - line.top)).max(0.0), line.height),
            None => (0.0, self.height),
        };

        // Only the first row can flow next to the original text. Later rows wait for the full height.
        let shared = Rect::new(self.left, self.top, (self.end - self.left).max(0.0), (gap + height - 0.01).max(0.01));
        let bottom = self.bottom();
        let following = self.top + gap + measurement.row_est + 0.01;
        let needs_gap = bottom > following;
        let mut obstacles = Vec::with_capacity(1 + usize::from(needs_gap));
        obstacles.push((shared, false, None, WrapText::Right, AreaKind::Joint));
        if needs_gap {
            let below = Rect::new(self.left, following, width.max(0.01), bottom - following);
            obstacles.push((below, true, None, WrapText::BothSides, AreaKind::Joint));
        }
        (gap, obstacles)
    }

    pub(crate) fn unfit(areas: &[WrapArea], exclusions: &mut Vec<WrapArea>) {
        for (rect, full, _, wrap, _) in areas {
            if let Some(index) = exclusions.iter().position(|(other, blocks_row, contour, side, kind)| {
                kind == &AreaKind::Joint && side == wrap && blocks_row == full && contour.is_none() && other == rect
            }) {
                exclusions.remove(index);
            }
        }
    }
}

struct ContinuedLine {
    joint: Joint,
    paragraph: Paragraph,
    gap: f32,
    areas: Vec<WrapArea>,
}

impl ContinuedLine {
    fn for_paragraph(ctx: &mut Ctx, options: &BoxOptions, source: &Paragraph, joint: Joint) -> Option<Self> {
        let properties = ctx.doc.styles.resolve_para_in(&source.props, options.cell.and_then(para::CellText::paragraph));
        if properties.bidi || properties.page_break_before || properties.frame.as_ref().is_some_and(|frame| options.has_frame(frame)) {
            return None;
        }
        let mut paragraph = source.clone();
        ctx.joined = Some(Joining::prepare(&mut paragraph, 0.));
        let (gap, areas) = joint.fit(ctx, &paragraph, options.width, options.cell);
        Some(Self { joint, paragraph, gap, areas })
    }
}

fn shade_to_cell_edges(items: &mut [Placed], layout: &ParaLayout, width: f32, cell: Option<(f32, f32)>) {
    let (Some((left, right)), Some(shading)) = (cell, layout.rp.shading) else { return };
    let border = layout.rp.borders.unwrap_or_default();
    let expand_left = border.outer[3].is_none_or(|line| !line.is_visible());
    let expand_right = border.outer[1].is_none_or(|line| !line.is_visible());
    for item in items {
        if let Placed::Fill { rect, color } = item
            && *color == shading
        {
            let mut end = rect.right();
            if expand_right && end >= width - 0.01 {
                end = end.max(right);
            }
            if expand_left && rect.x <= 0.01 {
                rect.x = rect.x.min(left);
            }
            rect.w = end - rect.x;
        }
    }
}

pub(crate) fn push_para(
    items: &mut Vec<Placed>,
    (story, path): (StoryRef, &[u32]),
    layout: &Arc<ParaLayout>,
    (l0, l1): (usize, usize),
    (x, y): (f32, f32),
    width: f32,
    edges: Edges,
) -> f32 {
    let Some(first) = layout.lines.get(l0) else { return y };
    let Some(last) = l1.checked_sub(1).and_then(|index| layout.lines.get(index)) else { return y };
    let bottom = y + (last.top + last.height - first.top);
    let shared = l0 == 0 && layout.shares_line();
    let decoration = if !shared {
        Some(Decoration::new(layout, (x, width), (y, bottom), edges, false))
    } else if l1 > 1 {
        layout
            .lines
            .get(1)
            .map(|own| Decoration::new(layout, (x, width), (y + own.top - first.top, bottom), Edges { top: 0.0, bridge: None, ..edges }, true))
    } else {
        None
    };

    if let Some(decoration) = &decoration {
        decoration.shade(items, layout);
    }
    items.push(Placed::Lines { story, path: Path(path.to_vec()), para: Arc::clone(layout), l0, l1, x, y, turn: TextDirection::Horizontal });
    if let Some(decoration) = decoration {
        decoration.rules(items, layout);
    }
    bottom
}

struct Decoration {
    text_left: f32,
    text_right: f32,
    text_top: f32,
    text_bottom: f32,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    edges: Edges,
    shared: bool,
}

impl Decoration {
    fn new(layout: &ParaLayout, (x, width): (f32, f32), (top, bottom): (f32, f32), edges: Edges, shared: bool) -> Self {
        let rp = &layout.rp;
        let indent = rp.indent_left.min(rp.indent_left + rp.indent_first);
        let (left, right) = if rp.bidi { (rp.indent_right, indent) } else { (indent, rp.indent_right) };
        let (text_left, text_right) = (x + left, x + width - right);
        let border = rp.borders.unwrap_or_default();
        Self {
            text_left,
            text_right,
            text_top: top,
            text_bottom: bottom,
            left: text_left - border_room(border.outer[3]),
            right: text_right + border_room(border.outer[1]),
            top: top - edges.top - edges.bridge.unwrap_or_default(),
            bottom: bottom + edges.bottom,
            edges,
            shared,
        }
    }

    fn shade(&self, items: &mut Vec<Placed>, layout: &ParaLayout) {
        let Some(color) = layout.rp.shading else { return };
        let pad = layout.rp.borders.map_or(0.0, |border| border.outer[3].map_or(4.0, |left| left.metrics.space));
        let left = self.left.min(self.text_left - pad);
        let right = self.right.max(self.text_right + pad);
        items.push(Placed::Fill { rect: Rect::new(left, self.top, right - left, self.bottom - self.top), color });
    }

    fn rules(&self, items: &mut Vec<Placed>, layout: &ParaLayout) {
        let Some(border) = layout.rp.borders else { return };
        let top_edge = (self.edges.top > 0.0).then_some(border.outer[0]).flatten().filter(Border::is_visible);
        let bottom_edge = (self.edges.bottom > 0.0).then_some(border.outer[2]).flatten().filter(Border::is_visible);
        let top = top_edge.map_or(self.top, |side| self.text_top - side.metrics.space - side.metrics.width / 2.0);
        let bottom = bottom_edge.map_or(self.bottom, |side| self.text_bottom + side.metrics.space + side.metrics.width / 2.0);
        let half_width = |side: Option<Border>| side.filter(Border::is_visible).map_or(0.0, |side| side.metrics.width / 2.0);
        let left = self.left + half_width(border.outer[3]);
        let right = self.right - half_width(border.outer[1]);
        let continued = [self.shared || self.edges.bridge.is_some(), self.edges.below];
        box_rules(items, (left, top, right, bottom), [top_edge, bottom_edge, border.outer[3], border.outer[1]], continued);
    }
}

pub(crate) fn box_rules(items: &mut Vec<Placed>, (left, top, right, bottom): (f32, f32, f32, f32), sides: [Option<Border>; 4], joined: [bool; 2]) {
    let sides = sides.map(|edge| edge.filter(Border::is_visible));
    let cap = |across: Option<Border>, own: Border| display::rule_width(&across.unwrap_or(own)) / 2.0;
    for (edge, y) in sides[..2].iter().zip([top, bottom]) {
        if let Some(border) = *edge {
            items.push(Placed::Rule { x0: left - cap(sides[2], border), y0: y, x1: right + cap(sides[3], border), y1: y, border });
        }
    }
    for (edge, x) in sides[2..].iter().zip([left, right]) {
        if let Some(border) = *edge {
            let y0 = if joined[0] { top } else { top - cap(sides[0], border) };
            let y1 = if joined[1] { bottom } else { bottom + cap(sides[1], border) };
            items.push(Placed::Rule { x0: x, y0, x1: x, y1, border });
        }
    }
}

pub(crate) fn join_shading(items: &mut Vec<Placed>, reading: &mut Vec<usize>) {
    let adjacent = |a: f32, b: f32| (a - b).abs() < 0.01;
    let mut shade_index = None;
    // Most pages have no mergeable bands. Allocate bookkeeping only for removals.
    let mut removed = Vec::new();
    for index in 0..items.len() {
        if let (Some(Placed::Fill { rect, color }), Some(Placed::Lines { para, .. })) = (items.get(index), items.get(index + 1))
            && para.rp.shading == Some(*color)
        {
            let (rect, color) = (*rect, *color);
            if let Some(a) = shade_index
                && let Some(Placed::Fill { rect: upper, color: previous }) = items.get_mut(a)
                && *previous == color
                && adjacent(upper.bottom(), rect.y)
                && adjacent(upper.x, rect.x)
                && adjacent(upper.w, rect.w)
            {
                upper.h = rect.bottom() - upper.y;
                removed.push(index);
                continue;
            }
            shade_index = Some(index);
            continue;
        }
        match items.get_mut(index) {
            Some(Placed::Lines { .. } | Placed::Rule { .. }) => {}
            Some(Placed::Clip { items, .. }) => {
                join_shading(items, &mut Vec::new());
                shade_index = None;
            }
            _ => shade_index = None,
        }
    }
    if removed.is_empty() {
        return;
    }

    if !reading.is_empty() {
        let mut removed_reading: Vec<_> = removed.iter().filter_map(|&index| reading.get(index).copied()).collect();
        removed_reading.sort_unstable();
        retain_bands(reading, &removed);
        for position in reading {
            *position = position.saturating_sub(removed_reading.partition_point(|&r| r < *position));
        }
    }
    retain_bands(items, &removed);
}

fn retain_bands<T>(items: &mut Vec<T>, removed: &[usize]) {
    let mut index = 0;
    let mut next = removed.iter().copied().peekable();
    items.retain(|_| {
        let keep = next.peek() != Some(&index);
        index += 1;
        if !keep {
            next.next();
        }
        keep
    });
}
