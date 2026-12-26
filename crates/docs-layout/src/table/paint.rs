//! Turn measured cells into paint and hit-test items after row heights are final.
use super::*;
use skaf_docs_model::props::{CellPicture, PictureRepeat};

struct MergePaint<'a> {
    color: Option<Rgb>,
    picture: Option<&'a CellPicture>,
    slash: CellDiagonalBorders,
    height: f32,
    advanced: f32,
}

impl MergePaint<'_> {
    fn diagonal(&mut self, out: &mut Vec<Placed>, width: (f32, f32), band: (f32, f32)) {
        if self.height <= 0. || band.0 >= band.1 || width.0 >= width.1 {
            return;
        }
        let before = self.advanced;
        self.advanced = (before + band.1 - band.0).min(self.height);
        let start = (before / self.height).clamp(0., 1.);
        let end = (self.advanced / self.height).clamp(start, 1.);
        if start >= end {
            return;
        }
        for (edge, x0, x1) in [(self.slash.top_left_to_bottom_right, width.0, width.1), (self.slash.top_right_to_bottom_left, width.1, width.0)] {
            if let Some(border) = edge.filter(|border| border.is_visible() && border.metrics.width.is_finite()) {
                out.push(Placed::Rule { x0: x0 + (x1 - x0) * start, x1: x0 + (x1 - x0) * end, y0: band.0, y1: band.1, border });
            }
        }
    }
}

pub(super) fn render(ctx: &mut Ctx, state: Geometry<'_>, measured: Vec<MeasuredRow>, heights: &[f32]) -> TableLayout {
    let save_merges = state.story == StoryRef::Body && state.depth == 1;
    let mut continuation = HashMap::new();
    let mut rows = Vec::with_capacity(measured.len());
    let mut merges = Vec::new();
    let mut bounds = (0_f32, state.frame.total);
    let mut prefix = Vec::with_capacity(heights.len() + 1);
    prefix.push(0.);
    prefix.extend(heights.iter().scan(0_f64, |acc, &height| {
        *acc += f64::from(height);
        Some(*acc)
    }));
    let mut locator = state.path.to_vec();
    locator.extend([0, 0]);
    let mut remember_styles = false;
    for (ri, measured) in measured.into_iter().enumerate() {
        let height = heights[ri];
        let mut row = RowLayout {
            height,
            cant_split: measured.policy.cant_split.unwrap_or(false),
            header: measured.policy.header.unwrap_or(false),
            items: Vec::new(),
            bottom: measured.below,
            edge: measured.closing,
            cells: Vec::with_capacity(measured.cells.len()),
            merge: MergeEdges::default(),
        };
        let mut restarts = Vec::new();
        let mut has_restart = false;
        locator[state.path.len()] = ri as u32;
        for (ci, mut cell) in measured.cells.into_iter().enumerate() {
            let before = row.items.len();
            let source = &state.table.rows[ri].cells[ci];
            locator[state.path.len() + 1] = ci as u32;
            let last = if cell.merge == VMerge::None { ri } else { state.merge.last(ri, cell.track.columns.start) };
            let across_rows = |last: usize| (prefix[last.saturating_add(1).min(heights.len())] - prefix[ri]) as f32;
            let span_height = if cell.merge == VMerge::Restart { across_rows(last) } else { height };
            let continues = last > ri;
            let top = cell.row_padding.min(height / 2.);
            let bottom = height - top;
            let area = Rect::new(cell.track.left, top, cell.track.width, (span_height - 2. * top).max(0.));
            let covered = cell.merge == VMerge::Continue;
            let next_ink = |ink: &mut MergePaint<'_>, items: &mut Vec<Placed>| ink.diagonal(items, (area.x, area.right()), (top, bottom));
            if covered {
                if let Some(saved) = continuation.get_mut(&cell.track.columns.start) {
                    next_ink(saved, &mut row.items);
                }
            } else {
                let mut slash = state.looks.get(&cell.region).map_or(CellDiagonalBorders::default(), |look| look.diagonals);
                if let Some(override_) = source.props.diagonal_borders.as_deref() {
                    slash.overlay(*override_);
                }
                let picture = source.props.picture.as_deref();
                draw_background(&mut row.items, cell.shading, picture, area, state.story, state.path);
                let mut paint = MergePaint { color: cell.shading, picture, slash, height: area.h, advanced: 0. };
                next_ink(&mut paint, &mut row.items);
                if cell.merge == VMerge::Restart {
                    has_restart |= continues;
                    continuation.insert(cell.track.columns.start, paint);
                } else {
                    continuation.remove(&cell.track.columns.start);
                }
            }
            let align_height = alignment_height(cell.content.height, &cell.content.placements);
            let mut offset = valign_offset(cell.alignment, span_height, align_height);
            let content_end = (!covered && cell.content.rotation.is_none()).then_some(cell.content.end + offset);
            let mut turn_state = None;
            if let Some(turn) = cell.content.rotation.take() {
                offset = 0.;
                turn_state = turn_items(ctx, &state, (source, &locator), &mut cell, span_height, turn, save_merges);
            }
            let content_start = row.items.len();
            if offset != 0. {
                for item in &mut cell.content.placements {
                    item.translate(0., offset);
                }
            }
            row.items.append(&mut cell.content.placements);
            let content = content_start..row.items.len();
            if save_merges && cell.merge == VMerge::Restart && (turn_state.is_some() || offset > 0.) {
                if let Some(state) = &mut turn_state {
                    state.content = content.clone();
                }
                restarts.push(MergeRestart { ci, span_h: span_height, turned: turn_state });
            }
            let alignment = (offset > 0.).then_some(CellAlign { valign: cell.alignment, dy: offset, height: align_height });
            let border = BorderFrame::new(cell.edges, (area.x, area.right()), top, bottom, &mut bounds);
            if !covered {
                row.items.extend(border.top());
            }
            if continues {
                row.merge.coverage[0].push((area.x, area.w));
                row.merge.decoration[1].extend(border.bottom());
            } else {
                row.items.extend(border.bottom());
                if covered {
                    row.merge.coverage[1].push((area.x, area.w));
                }
            }
            if covered {
                let cover = Rect::new(area.x, 0., area.w, across_rows(last));
                if let Some(stored) = continuation.get(&cell.track.columns.start) {
                    draw_background(&mut row.merge.decoration[0], stored.color, stored.picture, cover, state.story, state.path);
                }
                row.merge.decoration[0].extend(border.top());
                if !continues {
                    continuation.remove(&cell.track.columns.start);
                }
            }
            row.items.extend(border.sides());
            row.items.push(Placed::Cell {
                rect: area,
                covered,
                table: skaf_docs_model::Path(state.path.to_vec()),
                row: ri,
                cell: ci,
                story: state.story,
                clip: measured.exact && cell.content.height > span_height + 0.01
                    || state.table.props.fixed && area.w - cell.margins[1] - cell.margins[3] < 4.,
            });
            let top = cell.margins[0] + border.edges.outer[0].map_or(0., |edge| edge.metrics.width.clamp(0., 12.));
            row.cells.push(CellPart { top, items: before..row.items.len(), content, end: content_end, align: alignment });
        }
        if has_restart && !restarts.is_empty() {
            remember_styles |= restarts.iter().any(|restart| restart.turned.is_some());
            merges.push((ri, restarts));
        }
        rows.push(row);
    }
    TableLayout {
        x: state.frame.x,
        width: state.frame.total,
        border_bounds: bounds,
        rows,
        merges,
        cell_text: if remember_styles { state.text } else { HashMap::new() },
    }
}

fn alignment_height(height: f32, items: &[Placed]) -> f32 {
    use skaf_docs_model::para::Wrap;
    items.iter().fold(height, |before, item| match item {
        Placed::Object { rect, wrap: Wrap::BehindText | Wrap::InFrontOfText, .. } => before.max(rect.bottom()),
        _ => before,
    })
}

fn turn_items(
    ctx: &mut Ctx,
    geometry: &Geometry<'_>,
    (source, locator): (&skaf_docs_model::Cell, &[u32]),
    cell: &mut MeasuredCell,
    height: f32,
    turn: Turned,
    save: bool,
) -> Option<MergedTurned> {
    let insets = cell.content.height - turn.len;
    let line = (height - insets).clamp(4., TURNED_LIMIT);
    let mut across = turn.across;
    let retain_snapshot = save && cell.merge == VMerge::Restart;
    let snapshot = if (line - turn.len).abs() > 0.01 {
        let copy = retain_snapshot.then(|| turn.snap.clone());
        let numbers = std::mem::replace(&mut ctx.counters, turn.snap.0);
        let equations = std::mem::replace(&mut ctx.eq_count, turn.snap.1);
        let shaped = layout_box(ctx, BoxInput::cell(geometry.story, &source.blocks, locator, line, geometry.text.get(&turn.region), geometry.depth));
        (ctx.counters, ctx.eq_count) = (numbers, equations);
        across = turned_across(source, &shaped);
        cell.content.placements = shaped.items;
        copy
    } else {
        retain_snapshot.then_some(turn.snap)
    };
    let frame = TurnedFrame {
        turn: turn.turn,
        valign: cell.alignment,
        x: cell.track.left,
        left_margin: cell.margins[1],
        cw: (cell.track.width - cell.margins[1] - cell.margins[3]).max(0.),
        top: turn.top,
    };
    place_turned(&mut cell.content.placements, frame, line, across);
    snapshot.map(|snap| MergedTurned { content: 0..0, len: line, insets, frame, region: turn.region, snap })
}

struct BorderFrame {
    edges: Borders,
    axes: (f32, f32),
    horizontal: (f32, f32),
    y: (f32, f32),
}

impl BorderFrame {
    fn new(mut edges: Borders, (left, right): (f32, f32), top: f32, bottom: f32, bounds: &mut (f32, f32)) -> Self {
        edges.outer[0] = edges.outer[0].filter(Border::is_visible);
        edges.outer[2] = edges.outer[2].filter(Border::is_visible);
        edges.outer[3] = edges.outer[3].filter(Border::is_visible);
        edges.outer[1] = edges.outer[1].filter(Border::is_visible);
        let half = |edge: Option<Border>| edge.map_or(0., |edge| crate::display::rule_width(&edge) / 2.);
        let horizontal = (left - half(edges.outer[3]), right + half(edges.outer[1]));
        let cap = edges.outer[0].iter().chain(edges.outer[2].iter()).copied().map(border_cap).fold(0., f32::max);
        bounds.0 = bounds.0.min(left - border_outset(edges.outer[3])).min(horizontal.0 - cap);
        bounds.1 = bounds.1.max(right + border_outset(edges.outer[1])).max(horizontal.1 + cap);
        Self { edges, axes: (left, right), horizontal, y: (top, bottom) }
    }

    fn top(&self) -> Option<Placed> {
        self.horizontal(self.y.0, self.edges.outer[0])
    }

    fn bottom(&self) -> Option<Placed> {
        self.horizontal(self.y.1, self.edges.outer[2])
    }

    fn horizontal(&self, y: f32, edge: Option<Border>) -> Option<Placed> {
        edge.map(|border| Placed::Rule { x0: self.horizontal.0, x1: self.horizontal.1, y0: y, y1: y, border })
    }

    fn sides(&self) -> impl Iterator<Item = Placed> {
        [(self.axes.0, self.edges.outer[3]), (self.axes.1, self.edges.outer[1])]
            .into_iter()
            .filter_map(|(x, edge)| edge.map(|border| Placed::Rule { x0: x, x1: x, y0: self.y.0, y1: self.y.1, border }))
    }
}

pub(crate) fn border_x_at(x0: f32, y0: f32, x1: f32, y1: f32, y: f32) -> f32 {
    let range = y1 - y0;
    let factor = if range == 0. { 0. } else { ((y - y0) / range).clamp(0., 1.) };
    x0 + (x1 - x0) * factor
}

pub(crate) fn border_outset(border: Option<Border>) -> f32 {
    border.filter(Border::is_visible).map_or(0., |edge| border_axis_outset(&edge, 1.))
}

pub(crate) fn border_axis_outset(edge: &Border, projection: f32) -> f32 {
    let weight = crate::display::rule_width(edge);
    let reach = match edge.style {
        BorderStyle::Double => weight * 1.2,
        BorderStyle::Triple => weight * 2.1,
        BorderStyle::Wave => (weight * 1.2).max(0.8) / 2.,
        _ => weight / 2.,
    };
    reach * projection + border_cap(*edge)
}

fn border_cap(edge: Border) -> f32 {
    if edge.style == BorderStyle::Wave { crate::display::rule_width(&edge) * 0.4 } else { 0. }
}

fn draw_background(out: &mut Vec<Placed>, color: Option<Rgb>, picture: Option<&CellPicture>, area: Rect, story: StoryRef, path: &[u32]) {
    out.extend(color.map(|color| Placed::Fill { rect: area, color }));
    if let Some(picture) = picture {
        let images = image_background(picture, area, story, path);
        if !images.is_empty() {
            out.push(Placed::Clip { rect: area, spin: Default::default(), items: images });
        }
    }
}

fn image_background(pic: &CellPicture, area: Rect, story: StoryRef, path: &[u32]) -> Vec<Placed> {
    let [width, height] = pic.size;
    let place = |rect| Placed::Image {
        rect,
        media: pic.media.clone(),
        crop: [0.; 4],
        story,
        path: skaf_docs_model::Path(path.to_vec()),
        off: usize::MAX,
        spin: Default::default(),
        fx: Default::default(),
    };
    if pic.repeat == PictureRepeat::Stretch {
        return vec![place(area)];
    }
    if !(width.is_finite() && height.is_finite() && width > 0.1 && height > 0.1) {
        return Vec::new();
    }
    if pic.repeat == PictureRepeat::Tile {
        let columns = (area.w / width).ceil().max(1.);
        let rows = (area.h / height).ceil().max(1.);
        let tiles = columns * rows;
        if !tiles.is_finite() || tiles > 400. {
            return vec![place(area)];
        }
        let cols = columns as usize;
        return (0..tiles as usize)
            .map(|index| place(Rect::new(area.x + (index % cols) as f32 * width, area.y + (index / cols) as f32 * height, width, height)))
            .collect();
    }
    let position = pic.align.map(|a| if a.is_finite() { a.clamp(0., 1.) } else { 0. });
    vec![place(Rect::new(area.x + (area.w - width) * position[0], area.y + (area.h - height) * position[1], width, height))]
}
