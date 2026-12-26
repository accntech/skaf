//! Shape cells in reading order and resolve the row's content and border clearances.
use super::*;
use skaf_docs_model::Cell;

pub(super) struct MeasuredRow {
    pub(super) cells: Vec<MeasuredCell>,
    pub(super) height: f32,
    pub(super) below: f32,
    pub(super) closing: f32,
    pub(super) policy: StyleRow,
    pub(super) exact: bool,
}

pub(super) struct Geometry<'a> {
    pub(super) story: StoryRef,
    pub(super) path: &'a [u32],
    pub(super) table: &'a Table,
    pub(super) depth: usize,
    pub(super) frame: TableFrame,
    style: Option<TableStyleProps>,
    pub(super) text: HashMap<Region, CellText>,
    pub(super) looks: HashMap<Region, RegionLook>,
    pub(super) merge: merge::MergeGrid,
}

pub(super) fn build(ctx: &mut Ctx, story: StoryRef, table: &Table, path: &[u32], available: f32, depth: usize, scope: RowMeasure<'_>) -> TableLayout {
    let RowMeasure { rows: source, nested } = scope;
    let count = source.len();
    let style = table_style(ctx, table);
    let frame = table_frame(ctx, table, available, depth, nested, style.as_ref());
    let merge = merge::MergeGrid::new(table, count);
    let mut state = Geometry { story, path, table, depth, frame, style, text: HashMap::new(), looks: HashMap::new(), merge };
    let mut rows = Vec::<MeasuredRow>::with_capacity(count);
    let mut locator = path.to_vec();
    locator.extend([0, 0]);
    for (index, row) in source.iter().enumerate() {
        crate::work::steps(1);
        let previous = rows.last().map(|above| above.cells.as_slice()).unwrap_or_default();
        locator[path.len()] = index as u32;
        rows.push(state.shape_row(ctx, row, index, previous, available, &mut locator));
    }
    let mut heights: Vec<_> = rows.iter().map(|row| row.height).collect();
    state.merge.expand_rows(&rows, &mut heights);
    paint::render(ctx, state, rows, &heights)
}

impl Geometry<'_> {
    fn shape_row(&mut self, ctx: &mut Ctx, row: &Row, index: usize, above: &[MeasuredCell], available: f32, locator: &mut [u32]) -> MeasuredRow {
        let frame = &self.frame;
        let style = self.style.as_ref();
        let policy = effective_style_row(self.table, style, index);
        let spacing = row_cell_spacing(self.table, style, row, policy) * 0.5;
        let merged = row.cells.iter().any(|cell| cell.props.vmerge != VMerge::None);
        let lift = if merged { 0. } else { spacing };
        let align = row_alignment_shift(self.table, row, &frame.colx, available, frame.x, frame.rtl);
        let margins = row.cells.iter().map(|cell| cell.props.resolved_margins(frame.margins_def)).collect::<Vec<_>>();
        let top = margins.iter().map(|insets| insets[0]).fold(0., f32::max);
        let bottom = margins.iter().map(|insets| insets[2]).fold(0., f32::max);
        let pos = |column| frame.colx.get(column).copied().unwrap_or(frame.acc);
        let mut layout = MeasuredRow { cells: Vec::with_capacity(row.cells.len()), height: 0., below: 0., closing: 0., policy, exact: false };
        let mut grid = row.first_grid();
        let mut min_height = 0f32;
        let mut keep_mark = false;
        let final_row = index + 1 == self.table.rows.len();
        let requested = row.props.height.filter(|&h| h.is_finite() && h > 0.);
        let mut above_start = 0;
        for (ci, (cell, sides)) in row.cells.iter().zip(margins).enumerate() {
            let span = cell.span();
            let next = grid.saturating_add(span);
            let mut extent = (pos(grid), pos(next.min(frame.ncols)));
            if frame.rtl {
                extent = ((frame.acc - extent.1).max(0.), (frame.acc - extent.0).max(0.));
            }
            let gap = spacing.min(((extent.1 - extent.0) * 0.5).max(0.));
            let left = extent.0 + align + gap;
            let right = extent.1 + align - gap;
            let width = right - left;
            let margins = [top + lift, sides[1], bottom + lift, sides[3]];
            let text_width = (width - margins[1] - margins[3]).max(4.);
            let region = region_of(self.table, style, index, (grid, span, frame.ncols), cell.props.table_regions);
            if let Some(theme) = style {
                self.text.entry(region).or_insert_with(|| region_text(theme, region));
                self.looks.entry(region).or_insert_with(|| region_look(theme, region));
            }
            let appearance = self.looks.get(&region);
            let mut borders =
                resolved_cell_borders(self.table, index, ci, (grid, span, frame.ncols), appearance.map(|r| r.borders.as_slice()), frame.tborders);
            if frame.rtl {
                (borders.outer[3], borders.outer[1]) = (borders.outer[1], borders.outer[3]);
            }
            let vmerge = cell.props.vmerge;
            let mut overhead = stroke(borders.outer[0]);
            if overhead == 0. && lift == 0. && vmerge != VMerge::Continue {
                while above.get(above_start).is_some_and(|other| other.track.columns.end <= grid) {
                    above_start += 1;
                }
                for previous in above[above_start..].iter().take_while(|other| other.track.columns.start < next) {
                    if previous.merge == VMerge::None || !self.merge.contains(index, previous.track.columns.start) {
                        overhead = overhead.max(stroke(previous.edges.outer[2]));
                    }
                }
            }
            let tail_band = if final_row || lift > 0. { stroke(borders.outer[2]) } else { 0. };
            let cell_top = margins[0] + overhead;
            let cell_bottom = margins[2] + tail_band;
            // Sum the margins and border widths in table order to preserve wrap boundaries.
            let insets = margins[0] + margins[2] + overhead + tail_band;
            if let Some(slot) = locator.last_mut() {
                *slot = ci as u32;
            }
            let mut turned = None;
            let (items, text_height) = if vmerge == VMerge::Continue {
                (Vec::new(), 0.)
            } else if cell.props.text_direction.is_turned() {
                keep_mark = true;
                let merged_height = merge::minimum_height(self.table, index, grid);
                let input = TurnInput {
                    shape: BoxInput::cell(self.story, &cell.blocks, locator, text_width, self.text.get(&region), self.depth),
                    source: cell,
                    requested,
                    rule: row.props.height_rule,
                    merged_height,
                    insets,
                    row_bottom: bottom,
                    top: cell_top,
                    region,
                };
                let (pieces, turn) = shape_turned(ctx, input);
                let axis = turn.len;
                turned = Some(turn);
                (pieces, axis)
            } else {
                let spec = BoxInput::cell(self.story, &cell.blocks, locator, text_width, self.text.get(&region), self.depth)
                    .cell_edges(-margins[1], width - margins[1]);
                let mut shaped = layout_box(ctx, spec);
                let has_empty_mark = cell.props.hide_mark && cell.blocks.last().and_then(|b| b.as_para()).is_some_and(|p| p.text.is_empty());
                let height = if has_empty_mark {
                    shaped.last_top
                } else {
                    keep_mark = true;
                    if let Some(y) = shaped.mark_top.filter(|_| cell.props.hide_mark) {
                        y
                    } else if pin_floating_end_mark(cell, locator.len(), &mut shaped) {
                        shaped.last_top
                    } else {
                        shaped.height
                    }
                };
                for item in &mut shaped.items {
                    item.translate(left + margins[1], cell_top);
                }
                (shaped.items, height.max(shaped.floats_bottom))
            };
            let full = text_height + insets;
            if vmerge != VMerge::Restart {
                layout.height = layout.height.max(full);
            }
            min_height = min_height.max(insets);
            layout.below = layout.below.max(cell_bottom);
            if !final_row {
                layout.closing = layout.closing.max(stroke(borders.outer[2]));
            }
            let shading = cell.props.shading.or_else(|| if cell.props.shading_record.is_some() { None } else { appearance.and_then(|a| a.fill) });
            layout.cells.push(MeasuredCell {
                track: CellTrack { columns: grid..next, left, width },
                content: CellFlow { height: full, end: full - margins[2] - tail_band, rotation: turned, placements: items },
                region,
                alignment: cell.props.valign.or_else(|| appearance.and_then(|a| a.v_align)).unwrap_or_default(),
                shading,
                edges: borders,
                merge: vmerge,
                margins,
                row_padding: lift,
            });
            grid = next;
        }
        layout.exact = requested.is_some() && row.props.height_rule == HeightRule::Exact;
        if let Some(height) = requested {
            layout.height = if layout.exact { height + bottom + 2. * lift } else { layout.height.max(height + min_height) };
        }
        let floor = if layout.exact || !keep_mark && !row.cells.is_empty() { 0. } else { 4. };
        layout.height = layout.height.max(floor);
        layout
    }
}

fn stroke(edge: Option<Border>) -> f32 {
    edge.filter(Border::is_visible).map_or(0., |edge| edge.metrics.width.clamp(0., 12.))
}

struct TurnInput<'a> {
    shape: BoxInput<'a>,
    source: &'a Cell,
    requested: Option<f32>,
    merged_height: Option<f32>,
    rule: HeightRule,
    insets: f32,
    row_bottom: f32,
    top: f32,
    region: Region,
}

fn shape_turned(ctx: &mut Ctx, input: TurnInput<'_>) -> (Vec<Placed>, Turned) {
    let TurnInput { shape, source, requested, merged_height, rule, insets, row_bottom, top, region } = input;
    let before = (ctx.counters.clone(), ctx.eq_count);
    let preferred = merged_height.or(requested).map(|height| height.clamp(4., TURNED_LIMIT));
    let wrap_requested = !ctx.boxes.inside() && (merged_height.is_some() || rule == HeightRule::AtLeast);
    let fits = if let Some(len) = preferred.filter(|_| wrap_requested) {
        let probe = layout_box(ctx, shape.probe_width(len));
        (ctx.counters, ctx.eq_count) = before.clone();
        (turned_across(source, &probe) <= shape.width() + 0.01).then_some(len)
    } else {
        None
    };
    let line = match (requested, rule, fits) {
        (Some(points), HeightRule::Exact, _) => (points + row_bottom - insets).clamp(4., TURNED_LIMIT),
        (_, _, Some(fits)) => fits,
        _ => {
            let probe = layout_box(ctx, shape.probe_width(TURNED_MAX));
            (ctx.counters, ctx.eq_count) = before.clone();
            natural_length(&probe.items).clamp(4., TURNED_MAX)
        }
    };
    let old_log = ctx.num_log.replace(Vec::new());
    let content = layout_box(ctx, shape.probe_width(line));
    let list_ids = ctx.num_log.take().unwrap_or_default();
    ctx.num_log = old_log.map(|mut existing| {
        for &id in &list_ids {
            if !existing.contains(&id) {
                existing.push(id);
            }
        }
        existing
    });
    let across = turned_across(source, &content);
    let snap = (before.0.subset(&ctx.numbering, &list_ids), before.1);
    (content.items, Turned { turn: source.props.text_direction, len: line, across, snap, region, top })
}

fn pin_floating_end_mark(cell: &Cell, depth: usize, layout: &mut BoxLayout) -> bool {
    let blocks = &cell.blocks;
    let Some((last, previous)) = blocks.split_last() else { return false };
    let Some(mark) = last.as_para() else { return false };
    let Some(anchor) = previous.last().and_then(|p| p.as_table()).and_then(|t| t.props.float) else { return false };
    let Some(area) = layout.table_areas.last() else { return false };
    if !crate::flow::only_markers(mark, 0..mark.text.len()) || (area.y + anchor.dist_from_text()[1]).max(0.) < layout.last_top - 0.01 {
        return false;
    }
    let index = u32::try_from(previous.len()).unwrap_or(u32::MAX);
    for item in &mut layout.items {
        if let Placed::Lines { path, para, y, .. } = item
            && path.0.len() == depth + 1
            && path.0.last() == Some(&index)
            && para.lines.first().is_some_and(|line| line.top > 0.01)
            && para.label.is_none()
            && para.rp.shading.is_none()
            && !para.rp.borders.is_some_and(|border| border.any_visible())
        {
            *y = layout.last_top;
            return true;
        }
    }
    false
}
