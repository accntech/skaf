//! Assemble binary table rows and attach nested tables to the enclosing cell.

mod row_formats;
use crate::{
    properties::{groups::Membership, palette},
    stream::short,
};
use document::{
    Block, Blocks, Cell, Paragraph, Rgb, Row, Table,
    para::{Anchor, FloatAlign},
    para_block,
    props::{Align, Border, BorderStyle, Borders, CellProps, HeightRule, RowProps, TableFloat, VAlign, VMerge},
};
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Mark {
    pub group: Membership,
    pub row_group: Membership,
    pub inside: bool,
    pub single_label: bool,
    depth: Option<i32>,
    inner_cell: bool,
    inner_row: bool,
    pub row_end: bool,
    pub style: Option<usize>,
    pub style_name: Option<String>,
    look: Option<document::props::TableLook>,
    grid: Vec<f32>,
    pub row: RowProps,
    align: Option<Align>,
    borders: Option<Borders>,
    origin: Option<f32>,
    gap: f32,
    preferred_width: Option<f32>,
    preferred_pct: Option<f32>,
    preferred_indent: Option<f32>,
    fixed: Option<bool>,
    bidi: Option<bool>,
    row_padding: [Option<f32>; 4],
    placement: Option<TableFloat>,
    cell_overrides: Vec<CellProps>,
    colors: Vec<row_formats::Colors>,
    continuations: u64,
}

impl Mark {
    pub fn settle_depth(&mut self) -> Option<()> {
        if let Some(depth) = self.depth {
            self.inside = depth > 0;
        }
        let depth = self.level();
        if depth > document::table::MAX_TABLE_DEPTH || ((self.inner_cell || self.inner_row) && depth < 2) {
            return None;
        }
        Some(())
    }

    pub(crate) fn level(&self) -> usize {
        self.depth.and_then(|n| usize::try_from(n).ok()).unwrap_or(usize::from(self.inside))
    }

    fn float(&mut self) -> &mut TableFloat {
        self.placement.get_or_insert(TableFloat { h_rel: Anchor::Column, v_rel: Anchor::Margin, overlap: true, ..TableFloat::default() })
    }

    fn cells(&mut self, start: u8, end: u8) -> Option<&mut [CellProps]> {
        let range = usize::from(start)..usize::from(end);
        if range.is_empty() || range.end > 63 {
            return None;
        }
        if self.cell_overrides.len() < range.end {
            self.cell_overrides.resize_with(range.end, CellProps::default);
        }
        self.cell_overrides.get_mut(range)
    }

    pub fn property(&mut self, opcode: u16, value: &[u8], old: bool) -> Option<bool> {
        let flag = value.first().is_some_and(|&value| value != 0);
        match opcode {
            0x2416 => self.inside = flag,
            0x2417 => self.row_end = flag,
            0x244b => self.inner_cell = flag,
            0x244c => self.inner_row = flag,
            0x6649 | 0x664a => {
                let value = i32::from_le_bytes(*value.first_chunk()?);
                let depth = if opcode == 0x664a { self.depth.unwrap_or(i32::from(self.inside)).checked_add(value)? } else { value };
                if !(0..=63).contains(&depth) {
                    return None;
                }
                self.depth = Some(depth);
            }
            0x3404 => self.row.header = flag,
            0x3403 | 0x3466 => self.row.cant_split = flag,
            0x9407 => {
                let twips = short(value, 0).ok()? as i16;
                self.row.height = Some((f32::from(twips).abs() / 20.).min(1584.));
                self.row.height_rule = if twips < 0 { HeightRule::Exact } else { HeightRule::AtLeast };
            }
            0x5400 | 0x548a => {
                self.align = Some(match short(value, 0).ok()? {
                    1 => Align::Center,
                    2 => Align::Right,
                    _ => Align::Left,
                })
            }
            0x9601 => self.origin = Some(f32::from(short(value, 0).ok()? as i16) / 20.),
            0x9602 => self.gap = f32::from(short(value, 0).ok()? as i16) / 20.,
            0xf614 => {
                (self.preferred_width, self.preferred_pct) = preferred_width(value)?;
            }
            0xf617 | 0xf618 => {
                let (width, percent) = preferred_width(value)?;
                if percent.is_some() {
                    return None;
                }
                if opcode == 0xf617 {
                    self.row.w_before = width;
                } else {
                    self.row.w_after = width;
                }
            }
            // Indentation can be negative, unlike a column width.
            0xf661 if value.first() == Some(&3) => {
                let offset = short(value, 1).ok()? as i16;
                if offset.unsigned_abs() > 31680 {
                    return None;
                }
                self.preferred_indent = Some(f32::from(offset) / 20.);
            }
            0xf661 => {
                let (width, percent) = preferred_width(value)?;
                if percent.is_some() {
                    return None;
                }
                self.preferred_indent = width;
            }
            0x3615 if val_is_bool(value) => self.fixed = Some(!flag),
            0x360d => {
                let positioning = *value.first()?;
                let (horizontal, vertical) = (positioning >> 6, (positioning >> 4) & 3);
                if horizontal == 3 || vertical == 3 {
                    self.placement = None;
                } else {
                    let float = self.float();
                    float.h_rel = [Anchor::Column, Anchor::Margin, Anchor::Page][usize::from(horizontal)];
                    float.v_rel = [Anchor::Margin, Anchor::Page, Anchor::Paragraph][usize::from(vertical)];
                }
            }
            0x940e | 0x940f => {
                let amount = short(value, 0).ok()? as i16;
                let float = self.float();
                if opcode == 0x940e {
                    float.h_align = match amount {
                        0 => Some(FloatAlign::Start),
                        -4 => Some(FloatAlign::Center),
                        -8 => Some(FloatAlign::End),
                        -12 => Some(FloatAlign::Inside),
                        -16 => Some(FloatAlign::Outside),
                        _ => None,
                    };
                    float.x = if float.h_align.is_none() { f32::from(amount) / 20. } else { 0. };
                } else {
                    float.v_align = match amount {
                        -4 => Some(FloatAlign::Start),
                        -8 => Some(FloatAlign::Center),
                        -12 => Some(FloatAlign::End),
                        -16 => Some(FloatAlign::Inside),
                        -20 => Some(FloatAlign::Outside),
                        _ => None,
                    };
                    float.y = if float.v_align.is_none() { f32::from(amount) / 20. } else { 0. };
                }
            }
            0x9410 | 0x9411 | 0x941e | 0x941f => {
                let index = match opcode {
                    0x9410 => 0,
                    0x9411 => 1,
                    0x941e => 2,
                    _ => 3,
                };
                self.float().dist[index] = f32::from(short(value, 0).ok()?.min(31_680)) / 20.;
            }
            0x3465 if val_is_bool(value) => self.float().overlap = !flag,
            0xd633 => {
                let &[6, 0, 1, 15, mode, lo, hi] = value else { return None };
                if !matches!(mode, 0 | 3 | 19) || [lo, hi] != [0, 0] {
                    // The document model does not have a separate intercell gap.
                    return None;
                }
            }
            0xd632 | 0xd634 => {
                let &[6, first, last, sides, mode, lo, hi] = value else { return None };
                let width = match (mode, u16::from_le_bytes([lo, hi])) {
                    (0, _) => None,
                    (3, n @ 0..=31680) => Some(n as f32 / 20.),
                    _ => return None,
                };
                if sides == 0 || sides & !15 != 0 {
                    return None;
                }
                let apply = |padding: &mut [Option<f32>; 4]| {
                    for (index, slot) in padding.iter_mut().enumerate() {
                        if sides & (1 << index) != 0 {
                            *slot = width;
                        }
                    }
                };
                if opcode == 0xd632 && first == last && last <= 63 {
                    return Some(true);
                }
                if opcode == 0xd634 {
                    if (first, last) != (0, 1) {
                        return None;
                    }
                    apply(&mut self.row_padding);
                } else {
                    for cell in self.cells(first, last)? {
                        let values = cell.partial_margins.get_or_insert([None; 4]);
                        apply(values);
                    }
                }
            }
            0xd639 => {
                let &[3, first, last, enabled @ 0..=1] = value else {
                    return None;
                };
                for cell in self.cells(first, last)? {
                    cell.no_wrap = enabled == 1;
                    cell.no_wrap_set = enabled == 0;
                }
            }
            0x740a => {
                let flags = short(value, 2).ok()?;
                self.look = Some(document::props::TableLook::from_word_mask(flags));
            }
            0xd635 => {
                let &[5, first, last, mode, lo, hi] = value else { return None };
                let (width, percent) = preferred_width(&[mode, lo, hi])?;
                for cell in self.cells(first, last)? {
                    cell.width = width;
                    cell.width_pct = percent;
                }
            }
            0x563a => self.style = Some(usize::from(short(value, 0).ok()?)),
            0xd609 | 0xd612 | 0xd616 | 0xd60c | 0xd670..=0xd672 => {
                let start = match opcode {
                    0xd616 | 0xd671 => 22,
                    0xd60c | 0xd672 => 44,
                    _ => 0,
                };
                let records = value.get(1..)?;
                let size = if opcode == 0xd609 { 2 } else { 10 };
                if !records.len().is_multiple_of(size) || records.len() / size > 63 - start {
                    return None;
                }
                for (index, record) in records.chunks_exact(size).enumerate() {
                    use crate::properties::shading;
                    let fill = if opcode == 0xd609 { shading::indexed(record)? } else { shading::direct(record)? };
                    let at = u8::try_from(start + index).ok()?;
                    let cell = &mut self.cells(at, at + 1)?[0];
                    cell.shading = fill.preview();
                    cell.shading_record = Some(fill);
                }
            }
            0xd61a..=0xd61d => self.edge_colors(usize::from(opcode - 0xd61a), value)?,
            0x7479 => (), // Revision session identifier. The table model does not store this.
            0xd62f => {
                let &[11, first, last, sides, r, g, b, tag, weight, kind, pad, reserved] = value else {
                    return None;
                };
                if sides & 0xc0 != 0 {
                    return None;
                }
                let mut border = crate::properties::border(&[8, r, g, b, tag, weight, kind, pad, reserved], false)?;
                border.color = rgb([r, g, b, tag])?;
                for cell in self.cells(first, last)? {
                    if sides & 15 != 0 {
                        let edges = cell.borders.get_or_insert_with(Default::default);
                        for (i, edge) in crate::properties::word_border_order(edges).into_iter().enumerate() {
                            if sides & (1 << i) != 0 {
                                *edge = Some(border);
                            }
                        }
                    }
                    if sides & 48 != 0 {
                        let diagonals = cell.diagonal_borders.get_or_insert_with(Default::default);
                        if sides & 16 != 0 {
                            diagonals.top_left_to_bottom_right = Some(border);
                        }
                        if sides & 32 != 0 {
                            diagonals.top_right_to_bottom_left = Some(border);
                        }
                    }
                }
            }
            0xd62b => {
                let &[2, index, flags] = value else { return None };
                let next = index.checked_add(1)?;
                self.cells(index, next)?[0].vmerge = vertical_merge(flags)?;
            }
            0xd62c | 0xd642 => {
                let &[3, first, last, setting] = value else { return None };
                for cell in self.cells(first, last)? {
                    if opcode == 0xd642 {
                        if setting > 1 {
                            return None;
                        }
                        cell.hide_mark = setting != 0;
                    } else {
                        cell.valign = Some(match setting {
                            0 => VAlign::Top,
                            1 => VAlign::Center,
                            2 => VAlign::Bottom,
                            _ => return None,
                        });
                    }
                }
            }
            0x560b if matches!(value, [0 | 1, 0]) => self.bidi = Some(flag),
            0x7621 => {
                let &[before, amount, lo, hi] = value else { return None };
                let before = usize::from(before);
                let count = usize::from(amount);
                let width = preferred_width(&[3, lo, hi])?.0?;
                if before > self.grid.len() || count == 0 || self.grid.len() + count > 63 {
                    return None;
                }
                if before < self.colors.len() {
                    if self.colors.len() + count > 63 {
                        return None;
                    }
                    self.colors.splice(before..before, std::iter::repeat_n([None; 4], count));
                }
                let low = (1u64 << before) - 1;
                if self.continuations >> (64 - count) != 0 {
                    return None;
                }
                self.continuations = (self.continuations & low) | ((self.continuations & !low) << count);
                self.grid.splice(before..before, std::iter::repeat_n(width, count));
                if before < self.cell_overrides.len() {
                    if self.cell_overrides.len() + count > 63 {
                        return None;
                    }
                    self.cell_overrides.splice(before..before, std::iter::repeat_with(CellProps::default).take(count));
                }
            }
            0x7623 => {
                let &[first, last, lo, hi] = value else { return None };
                let width = preferred_width(&[3, lo, hi])?.0?;
                let range = usize::from(first)..usize::from(last);
                if range.is_empty() {
                    return None;
                }
                self.grid.get_mut(range)?.fill(width);
            }
            0xd608 => {
                let cells = usize::from(*value.get(2)?);
                if !(1..=63).contains(&cells) {
                    return None;
                }
                let point = |pos| short(value, pos).ok().map(|twips| f32::from(twips as i16) / 20.);
                let mut previous = point(3)?;
                self.grid.clear();
                for i in 1..=cells {
                    let edge = point(3 + i * 2)?;
                    self.grid.push((edge - previous).max(0.));
                    previous = edge;
                }
                let definitions = &value[3 + 2 * (cells + 1)..];
                let size = if old { 10 } else { 20 };
                if !definitions.len().is_multiple_of(size) || definitions.len() / size > cells {
                    return None;
                }
                self.continuations = 0;
                let mut merging = false;
                for (i, record) in definitions.chunks_exact(size).enumerate() {
                    let flags = short(record, 0).ok()?;
                    match flags & 3 {
                        0 => merging = false,
                        1 | 3 => merging = true,
                        2 if merging => self.continuations |= 1 << i,
                        _ => return None,
                    }
                    let cell = &mut self.cells(i as u8, i as u8 + 1)?[0];
                    if old {
                        let mut borders = Borders::default();
                        for (edge, raw) in crate::properties::word_border_order(&mut borders).into_iter().zip(record[2..].as_chunks::<2>().0) {
                            let packed = short(raw, 0).ok()?;
                            if packed == 0 || packed == u16::MAX {
                                continue;
                            }
                            let stroke = [((packed & 7) * 6) as u8, ((packed >> 3) & 3) as u8, ((packed >> 6) & 31) as u8, (packed >> 11) as u8];
                            *edge = Some(crate::properties::border(&stroke, true)?);
                        }
                        if borders.any_visible() {
                            cell.borders = Some(borders);
                        }
                        continue;
                    }
                    if flags & 96 != 0 {
                        cell.vmerge = vertical_merge(((flags >> 5) & 3) as u8)?;
                    }
                    match (flags >> 7) & 3 {
                        1 => cell.valign = Some(VAlign::Center),
                        2 => cell.valign = Some(VAlign::Bottom),
                        _ => {}
                    }
                    if flags & 0x2000 != 0 {
                        cell.no_wrap = true;
                    }
                    if flags & 0x4000 != 0 {
                        cell.hide_mark = true;
                    }
                    let mode = ((flags >> 9) & 7) as u8;
                    if matches!(mode, 2 | 3)
                        && let Some((width, pct)) = preferred_width(&[mode, record[2], record[3]])
                    {
                        cell.width = width;
                        cell.width_pct = pct;
                    }
                    let mut borders = Borders::default();
                    for (edge, raw) in crate::properties::word_border_order(&mut borders).into_iter().zip(record[4..].as_chunks::<4>().0) {
                        if *raw == [0; 4] || *raw == [255; 4] {
                            continue;
                        }
                        *edge = Some(crate::properties::border(raw, true)?);
                    }
                    if borders != Borders::default() {
                        cell.borders = Some(borders);
                    }
                }
            }
            0xd613 => {
                let size = 8;
                let parts = value.get(1..)?;
                if parts.len() != 6 * size {
                    return None;
                }
                let mut sides = [None; 6];
                for (slot, bytes) in sides.iter_mut().zip(parts.chunks_exact(size)) {
                    let mut operand = [0; 9];
                    operand[0] = 8;
                    operand[1..].copy_from_slice(bytes);
                    let mut line = crate::properties::border(&operand, false)?;
                    line.color = rgb(bytes.get(..4)?.try_into().ok()?)?;
                    if !line.is_visible() && line.metrics.space == 0. {
                        continue;
                    }
                    *slot = Some(line);
                }
                let [top, left, bottom, right, between, inside_v] = sides;
                self.borders = Some(Borders { outer: [top, right, bottom, left], seams: [between, inside_v] });
            }
            0xd605 => {
                let border = |index: usize| -> Option<Border> {
                    let at = 1 + 4 * index;
                    let [width, kind, color, gap]: [u8; 4] = value.get(at..at + 4)?.try_into().ok()?;
                    if [width, kind, color, gap] == [255; 4] {
                        return Some(Border::default());
                    }
                    let style = if kind == 2 { BorderStyle::Thick } else { crate::properties::line_border_style(kind)? };
                    Some(Border {
                        style,
                        color: palette(color),
                        metrics: From::from((if kind == 0 { 0. } else { f32::from(width.clamp(2, 96)) / 8. }, f32::from(gap & 31))),
                    })
                };
                let [top, left, bottom, right, between, inside_v] = [0, 1, 2, 3, 4, 5].map(border);
                if [top, left, bottom, right, between, inside_v].iter().any(Option::is_none) {
                    return None;
                }
                self.borders = Some(Borders { outer: [top, right, bottom, left], seams: [between, inside_v] });
            }
            _ => return Some(false),
        }
        Some(true)
    }
}

#[derive(Default)]
pub(crate) struct Tables {
    levels: Vec<Level>,
    lookahead: Lookahead,
    styles: Option<Arc<document::StyleSheet>>,
}

#[derive(Default)]
enum Lookahead {
    #[default]
    Empty,
    Paragraph(Box<PendingParagraph>),
}

struct PendingParagraph {
    paragraph: Paragraph,
    mark: Mark,
    cell_end: bool,
}

#[derive(Default)]
struct Level {
    previous_row: Membership,
    current: Option<Table>,
    pending: PendingRow,
    colors: row_formats::Overrides,
    grids: Vec<(usize, Vec<f32>)>,
}

#[derive(Default)]
enum PendingRow {
    #[default]
    BetweenRows,
    Reading(RowDraft),
}

#[derive(Default)]
struct RowDraft {
    cells: Vec<Cell>,
    content: Blocks,
    cell_numbered: bool,
}

impl PendingRow {
    fn read(&mut self) -> &mut RowDraft {
        if matches!(self, Self::BetweenRows) {
            *self = Self::Reading(RowDraft::default());
        }
        let Self::Reading(row) = self else { unreachable!() };
        row
    }

    fn can_end_inner_row(&self) -> bool {
        matches!(self, Self::Reading(row) if !row.cells.is_empty() && row.content.is_empty())
    }
}

impl Tables {
    pub fn with_styles(sheet: Arc<document::StyleSheet>) -> Self {
        Self { styles: Some(sheet), ..Self::default() }
    }

    // Only visual groups need one paragraph of lookahead. A cell boundary
    // ends a visual group even when the next cell reuses its identifier.
    pub fn paragraph(&mut self, mut paragraph: Paragraph, mark: Mark, cell_end: bool, output: &mut Blocks) -> Option<()> {
        let empty = Membership::default();
        if let Lookahead::Paragraph(mut previous) = std::mem::take(&mut self.lookahead) {
            let adjacent = !previous.cell_end && !previous.mark.inner_cell && !previous.mark.inner_row && previous.mark.level() == mark.level();
            let prior = &previous.mark.group;
            prior.end(&mut previous.paragraph.props, if adjacent { &mark.group } else { &empty })?;
            mark.group.begin(&mut paragraph.props, if adjacent { prior } else { &empty })?;
            self.emit(previous.paragraph, previous.mark, previous.cell_end, output)?;
        } else if !mark.group.empty() {
            mark.group.begin(&mut paragraph.props, &empty)?;
        }
        if mark.group.empty() {
            return self.emit(paragraph, mark, cell_end, output);
        }
        self.lookahead = Lookahead::Paragraph(Box::new(PendingParagraph { paragraph, mark, cell_end }));
        Some(())
    }

    // A nested row ends with a paragraph mark. Only the outer table uses
    // the cell control character. Keep one accumulator per active depth.
    fn emit(&mut self, paragraph: Paragraph, mut mark: Mark, cell_end: bool, output: &mut Blocks) -> Option<()> {
        let level = mark.level().max(usize::from(cell_end || mark.row_end));
        if level > document::table::MAX_TABLE_DEPTH {
            return None;
        }
        self.close_to(level, output)?;
        if level == 0 {
            output.push(para_block(paragraph));
            return Some(());
        }
        self.levels.resize_with(level, Level::default);
        let row = self.levels.last_mut()?;
        let ends_cell = if level > 1 {
            if cell_end || mark.row_end {
                return None;
            }
            if mark.inner_row && (!paragraph.is_empty() || !row.pending.can_end_inner_row()) {
                return None;
            }
            mark.row_end = mark.inner_row;
            mark.inner_cell || mark.inner_row
        } else {
            cell_end
        };
        // Word stores these two table-wide settings on individual row marks.
        // A different anchor or writing direction starts another editable
        // table. The cells already read for this row belong to the new one.
        if mark.row_end
            && let Some(prior) = row.current.as_ref()
            && !prior.rows.is_empty()
            && (mark.placement != prior.props.float || mark.bidi.is_some_and(|value| value != prior.props.bidi_visual))
        {
            // A continuing vertical merge cannot cross a table boundary.
            if mark.cell_overrides.iter().any(|cell| cell.vmerge == VMerge::Continue) {
                return None;
            }
            mark.bidi.get_or_insert(prior.props.bidi_visual);
            if mark.style_name.is_none() {
                mark.style_name.clone_from(&prior.props.style);
            }
            mark.look.get_or_insert(prior.props.look);
            if mark.grid.is_empty() {
                mark.grid.clone_from(row.grids.last().map_or(&prior.grid, |(_, widths)| widths));
            }
            let next = Level { pending: std::mem::take(&mut row.pending), ..Level::default() };
            self.close_to(level - 1, output)?;
            self.levels.push(next);
        }
        self.levels.last_mut()?.append(paragraph, mark, ends_cell)
    }

    fn close_to(&mut self, depth: usize, output: &mut Blocks) -> Option<()> {
        while self.levels.len() > depth {
            let closed = self.levels.pop()?;
            let mut table = closed.current?;
            let trailing = match closed.pending {
                PendingRow::BetweenRows if !table.rows.is_empty() => Vec::new(),
                // Some old producers mark complete cells but omit the row descriptors.
                // Keep those cells as a table and reattach the trailing body paragraphs.
                PendingRow::Reading(row)
                    if self.levels.is_empty()
                        && table.rows.is_empty()
                        && table.grid.is_empty()
                        && row.cells.len() >= 2
                        && !row.content.is_empty()
                        && row.content.iter().all(|block| block.as_para().is_some()) =>
                {
                    table.rows.push(Row { cells: row.cells, ..Default::default() });
                    row.content
                }
                _ => return None,
            };
            if !closed.previous_row.empty() {
                let defaults = table.props.cell_margins.unwrap_or([0., 5.4, 0., 5.4]);
                closed.previous_row.decorate_row(table.rows.last_mut()?, defaults, &Membership::default(), false)?;
            }
            if !closed.grids.is_empty() {
                align_columns(&mut table, &closed.grids)?;
            }
            row_formats::finish(&mut table, closed.colors, self.styles.as_deref())?;
            let block = Arc::new(Block::Grid(table));
            if let Some(parent) = self.levels.last_mut() {
                parent.pending.read().content.push(block);
            } else {
                output.push(block);
                output.extend(trailing);
            }
        }
        Some(())
    }

    pub fn end(&mut self, output: &mut Blocks) -> Option<()> {
        if let Lookahead::Paragraph(mut last) = std::mem::take(&mut self.lookahead) {
            last.mark.group.end(&mut last.paragraph.props, &Membership::default())?;
            self.emit(last.paragraph, last.mark, last.cell_end, output)?;
        }
        self.close_to(0, output)
    }
}

impl Level {
    fn append(&mut self, mut paragraph: Paragraph, mut mark: Mark, cell_end: bool) -> Option<()> {
        if paragraph.section.is_some() || (!mark.row_end && !mark.row_group.empty()) {
            return None;
        }
        let table = self.current.get_or_insert_with(Table::default);
        let draft = self.pending.read();
        if table.grid.is_empty() {
            table.grid.clone_from(&mark.grid);
        }
        if table.props.style.is_none() {
            table.props.style = mark.style_name.take();
        }
        if table.rows.is_empty()
            && let Some(look) = mark.look
        {
            table.props.look = look;
        }
        if table.rows.is_empty() {
            table.props.align = table.props.align.or(mark.align);
            table.props.borders = table.props.borders.or(mark.borders);
        }
        if mark.row_end {
            let indent = mark.preferred_indent.or_else(|| mark.origin.map(|origin| (origin - mark.gap).clamp(-1584., 1584.)));
            let padding = if mark.row_padding.iter().all(Option::is_some) { Some(mark.row_padding.map(Option::unwrap_or_default)) } else { None };
            let inherit_padding = padding.is_some() && (table.rows.is_empty() || table.props.cell_margins == padding);
            if !inherit_padding && mark.row_padding.iter().any(Option::is_some) {
                let count = mark.grid.len().max(draft.cells.len());
                if count > 63 {
                    return None;
                }
                if mark.cell_overrides.len() < count {
                    mark.cell_overrides.resize_with(count, CellProps::default);
                }
                for cell in &mut mark.cell_overrides {
                    let sides = cell.partial_margins.get_or_insert([None; 4]);
                    for (side, fallback) in sides.iter_mut().zip(mark.row_padding) {
                        *side = side.or(fallback);
                    }
                }
            }
            if table.rows.is_empty() {
                table.props.width = mark.preferred_width;
                table.props.width_pct = mark.preferred_pct;
                table.props.cell_margins = padding;
                table.props.float = mark.placement;
                table.props.indent = table.props.indent.or(indent);
                if let Some(fixed) = mark.fixed {
                    table.props.fixed = fixed;
                }
                if let Some(bidi) = mark.bidi {
                    table.props.bidi_visual = bidi;
                }
            } else {
                mark.row_settings(&table.props, indent)?;
            }
        } else {
            table.props.indent = table.props.indent.or_else(|| mark.origin.map(|origin| (origin - mark.gap).clamp(-1584., 1584.)));
        }
        // ANLD80 fNumber1 applies to the whole cell, including multiple
        // paragraph runs. Each nested table has its own Level.
        if let Some(number) = paragraph.props.numbering.as_mut()
            && number.num() != 0
        {
            if mark.single_label && draft.cell_numbered {
                // Explicitly cancel numbering that may also come from a style.
                number.set_definition(0);
                number.set_level(0);
            }
            draft.cell_numbered = true;
        }
        if !cell_end {
            draft.content.push(para_block(paragraph));
            return Some(());
        }
        draft.cell_numbered = false;
        let bare_terminator = mark.row_end
            && paragraph.is_empty()
            && draft.content.is_empty()
            && !draft.cells.is_empty()
            && (mark.inner_row || (!mark.grid.is_empty() && draft.cells.len() >= mark.grid.len()));
        if !bare_terminator {
            // Even an empty cell can have borders and spacing on its paragraph mark.
            if draft.content.is_empty() || !paragraph.is_empty() || draft.content.last().is_some_and(|b| b.as_table().is_some()) {
                draft.content.push(para_block(paragraph));
            }
            if draft.cells.len() >= 63 {
                return None;
            }
            draft.cells.push(Cell {
                props: CellProps { span: 1, ..Default::default() },
                blocks: std::mem::take(&mut draft.content),
                ..Default::default()
            });
        }
        if mark.row_end {
            if !mark.grid.is_empty() && self.grids.last().map_or(&table.grid, |pair| &pair.1) != &mark.grid {
                self.grids.push((table.rows.len(), mark.grid.clone()));
            }
            if !mark.grid.is_empty() && draft.cells.len() != mark.grid.len() {
                return None;
            }
            if table.rows.len() >= document::table::MAX_ROWS {
                return None;
            }
            if mark.cell_overrides.len() > draft.cells.len() {
                return None;
            }
            for (cell, mut formatting) in draft.cells.iter_mut().zip(mark.cell_overrides) {
                formatting.span = 1;
                if let Some(values) = formatting.partial_margins {
                    if values.iter().all(Option::is_some) {
                        formatting.margins = Some(values.map(Option::unwrap_or_default));
                        formatting.partial_margins = None;
                    } else if values.iter().all(Option::is_none) {
                        formatting.partial_margins = None;
                    }
                }
                cell.props = formatting;
            }
            if mark.continuations != 0 {
                if draft.cells.len() > 63 {
                    return None;
                }
                let mut merged = Vec::<Cell>::with_capacity(draft.cells.len());
                if !mark.colors.is_empty() {
                    mark.colors.resize(draft.cells.len(), [None; 4]);
                }
                for (i, mut cell) in draft.cells.drain(..).enumerate() {
                    if mark.continuations & (1 << i) == 0 {
                        if !mark.colors.is_empty() {
                            mark.colors[merged.len()] = mark.colors[i];
                        }
                        merged.push(cell);
                    } else {
                        if !mark.colors.is_empty() {
                            let head = merged.len().checked_sub(1)?;
                            mark.colors[head][3] = mark.colors[i][3];
                        }
                        let head = merged.last_mut()?;
                        head.props.span += 1;
                        if let (Some(width), Some(extra)) = (&mut head.props.width, cell.props.width) {
                            *width += extra;
                        }
                        if !cell.blocks.iter().all(|block| block.as_para().is_some_and(|para| para.is_empty())) {
                            head.blocks.append(&mut cell.blocks);
                        }
                        if let Some(right) = cell.props.borders.and_then(|b| b.outer[1]) {
                            head.props.borders.get_or_insert_with(Default::default).outer[1] = Some(right);
                        }
                    }
                }
                mark.colors.truncate(merged.len());
                draft.cells = merged;
            }
            if mark.colors.iter().flatten().any(Option::is_some) {
                self.colors.push((table.rows.len(), mark.colors));
            }
            let mut next = Row { props: mark.row, cells: std::mem::take(&mut draft.cells), ..Default::default() };
            if !self.previous_row.empty() || !mark.row_group.empty() {
                let defaults = table.props.cell_margins.unwrap_or([0., 5.4, 0., 5.4]);
                if !self.previous_row.empty() {
                    self.previous_row.decorate_row(table.rows.last_mut()?, defaults, &mark.row_group, false)?;
                }
                mark.row_group.decorate_row(&mut next, defaults, &self.previous_row, true)?;
                self.previous_row = mark.row_group;
            }
            table.rows.push(next);
            self.pending = PendingRow::BetweenRows;
        }
        Some(())
    }
}

// A DOC row has its own cell edges. Build one shared grid on close so
// later rows cannot cause repeated rewrites of all preceding rows.
fn align_columns(table: &mut Table, changes: &[(usize, Vec<f32>)]) -> Option<()> {
    let mut boundaries = std::collections::BTreeSet::new();
    let edges = |widths: &[f32]| {
        widths
            .iter()
            .map(|width| (width * 20.).round() as i32)
            .scan(0i32, |sum, width| {
                *sum += width;
                Some(*sum)
            })
            .collect::<Vec<_>>()
    };
    for grid in std::iter::once(&table.grid).chain(changes.iter().map(|pair| &pair.1)) {
        boundaries.extend(edges(grid));
        if boundaries.len() > document::table::MAX_COLS {
            return None;
        }
    }
    let points: Vec<_> = boundaries.into_iter().collect();
    let mut changes = changes.iter().peekable();
    let mut ends = edges(&table.grid);
    for (i, row) in table.rows.iter_mut().enumerate() {
        if changes.peek().is_some_and(|(first, _)| *first == i) {
            ends = edges(&changes.next()?.1);
        }
        let mut source = 0;
        let mut column = 0;
        for cell in &mut row.cells {
            source += cell.props.span.max(1) as usize;
            let next = points.binary_search(ends.get(source - 1)?).ok()? + 1;
            cell.props.span = next.checked_sub(column)?.try_into().ok()?;
            column = next;
        }
        row.props.grid_after = (points.len() - column) as u32;
    }
    table.grid = points
        .into_iter()
        .scan(0, |prev, end| {
            let width = end - *prev;
            *prev = end;
            Some(width as f32 / 20.)
        })
        .collect();
    Some(())
}

fn vertical_merge(flag: u8) -> Option<VMerge> {
    Some(match flag {
        0 => VMerge::None,
        1 => VMerge::Continue,
        3 => VMerge::Restart,
        _ => return None,
    })
}

fn rgb([red, green, blue, tag]: [u8; 4]) -> Option<Option<Rgb>> {
    match tag {
        0 => Some(Some(Rgb(red, green, blue))),
        0xff => Some(None),
        _ => None,
    }
}

fn preferred_width(value: &[u8]) -> Option<(Option<f32>, Option<f32>)> {
    let &[mode, lo, hi] = value else { return None };
    let amount = u16::from_le_bytes([lo, hi]);
    match mode {
        0 | 1 if amount == 0 => Some((None, None)),
        2 if amount <= 30000 => Some((None, Some(amount as f32 / 50.))),
        3 if amount <= 31680 => Some((Some(amount as f32 / 20.), None)),
        _ => None,
    }
}

fn val_is_bool(value: &[u8]) -> bool {
    matches!(value, [0] | [1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_widths_and_padding_reach_the_cell_and_table_model() {
        let mut mark = Mark { inside: true, row_end: true, grid: vec![200.], ..Default::default() };
        assert_eq!(mark.property(0xf614, &[2, 196, 9], false), Some(true));
        assert_eq!(mark.property(0xd634, &[6, 0, 1, 15, 3, 20, 0], false), Some(true));
        assert_eq!(mark.property(0xd632, &[6, 0, 1, 2, 3, 100, 0], false), Some(true));
        assert_eq!(mark.property(0xd635, &[5, 0, 1, 3, 32, 3], false), Some(true));
        assert_eq!(mark.property(0xd62c, &[3, 0, 1, 1], false), Some(true));
        assert_eq!(mark.property(0xd642, &[3, 0, 1, 1], false), Some(true));
        let mut tables = Tables::default();
        let mut blocks = Vec::new();
        tables.paragraph(Paragraph::new(), mark, true, &mut blocks).unwrap();
        tables.end(&mut blocks).unwrap();
        let Block::Grid(table) = blocks[0].as_ref() else { panic!("expected a table") };
        assert_eq!(table.props.width_pct, Some(50.));
        assert_eq!(table.props.cell_margins, Some([1.; 4]));
        let cell = &table.rows[0].cells[0].props;
        assert_eq!(cell.width, Some(40.));
        assert_eq!(cell.resolved_margins([1.; 4]), [1., 5., 1., 1.]);
        assert_eq!(cell.valign, Some(VAlign::Center));
        assert!(cell.hide_mark);
    }

    fn at_level(depth: i32, opcode: u16) -> Mark {
        let mut mark = Mark::default();
        assert_eq!(mark.property(0x6649, &depth.to_le_bytes(), false), Some(true));
        assert_eq!(mark.property(opcode, &[1], false), Some(true));
        mark.settle_depth().unwrap();
        mark
    }

    #[test]
    fn inner_paragraph_marks_form_an_editable_table_with_two_cells() {
        let mut tables = Tables::default();
        let mut blocks = Vec::new();
        for label in ["first", "second"] {
            tables.paragraph(Paragraph::with_text(label, Default::default()), at_level(2, 0x244b), false, &mut blocks).unwrap();
        }
        tables.paragraph(Paragraph::new(), at_level(2, 0x244c), false, &mut blocks).unwrap();
        let mut end = at_level(1, 0x2417);
        end.grid = vec![80.];
        tables.paragraph(Paragraph::new(), end, true, &mut blocks).unwrap();
        tables.end(&mut blocks).unwrap();
        let mut doc = document::Document::new();
        doc.body = blocks;
        for _ in 0..2 {
            let outer = &doc.body[0].as_table().unwrap().rows[0].cells[0].blocks;
            assert!(outer[1].as_para().is_some());
            let inner = &outer[0].as_table().unwrap().rows[0].cells;
            assert_eq!(inner.len(), 2);
            for (cell, label) in inner.iter().zip(["first", "second"]) {
                assert_eq!(cell.blocks[0].as_para().unwrap().text, label);
            }
            let bytes = docx::write(&doc).unwrap();
            doc = docx::read(&bytes).unwrap();
        }
    }

    #[test]
    fn legacy_row_without_a_descriptor_preserves_trailing_paragraphs() {
        let mut tables = Tables::default();
        let mut blocks = Vec::new();
        for label in ["left", "right"] {
            let mark = Mark { inside: true, ..Mark::default() };
            tables.paragraph(Paragraph::with_text(label, Default::default()), mark, true, &mut blocks).unwrap();
        }
        let trailing = Mark { inside: true, ..Mark::default() };
        tables.paragraph(Paragraph::with_text("trailing", Default::default()), trailing, false, &mut blocks).unwrap();
        tables.end(&mut blocks).unwrap();

        assert_eq!(blocks.len(), 2);
        let table = blocks[0].as_table().unwrap();
        assert_eq!(table.rows.len(), 1);
        let cells = &table.rows[0].cells;
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0].blocks[0].as_para().unwrap().text, "left");
        assert_eq!(cells[1].blocks[0].as_para().unwrap().text, "right");
        assert_eq!(blocks[1].as_para().unwrap().text, "trailing");
    }

    #[test]
    fn incomplete_or_excessive_nesting_refuses_the_partial_story() {
        let mut tables = Tables::default();
        let mut output = Vec::new();
        tables.paragraph(Paragraph::new(), at_level(2, 0x244b), false, &mut output).unwrap();
        assert!(tables.end(&mut output).is_none());
        assert!(output.is_empty());
        for depth in [1, 63] {
            let mut mark = Mark { depth: Some(depth), inner_row: true, ..Default::default() };
            assert!(mark.settle_depth().is_none());
        }
    }

    #[test]
    fn row_width_ranges_are_checked() {
        let mut mark = Mark::default();
        assert_eq!(mark.property(0x7621, &[0, 2, 200, 0], false), Some(true));
        assert_eq!(mark.property(0x7623, &[1, 2, 144, 1], false), Some(true));
        assert_eq!(mark.grid, [10., 20.]);
        assert_eq!(mark.property(0x7623, &[1, 3, 0, 0], false), None);
        assert_eq!(mark.property(0xd635, &[5, 0, 255, 3, 1, 0], false), None);
        assert_eq!(mark.property(0xd634, &[6, 0, 1, 16, 3, 1, 0], false), None);
    }
}

#[cfg(test)]
mod imported_grid {
    use super::*;
    #[test]
    fn distinct_rows_share_a_grid_with_exact_spans() {
        let row = |n| Row { cells: vec![Cell::default(); n], ..Default::default() };
        let mut table = Table { grid: vec![10., 20.], rows: vec![row(2), row(2)], ..Default::default() };
        align_columns(&mut table, &[(1, vec![20., 10.])]).unwrap();
        assert_eq!(table.grid, [10., 10., 10.]);
        assert_eq!(table.rows[0].cells[1].props.span, 2);
        assert_eq!(table.rows[1].cells[0].props.span, 2);
    }

    #[test]
    fn a_row_can_start_a_differently_anchored_or_directed_table() {
        let mut input = Tables::default();
        let mut body = Blocks::new();
        for (index, (rtl, floating)) in [(false, false), (true, false), (true, false), (true, true), (true, false)].into_iter().enumerate() {
            let label = format!("row {index}");
            input.paragraph(Paragraph::with_text(&label, Default::default()), Mark { inside: true, ..Mark::default() }, true, &mut body).unwrap();
            let mut mark = Mark { inside: true, row_end: true, grid: vec![54., 96.], ..Mark::default() };
            mark.property(0x560b, &[u8::from(rtl), 0], false).unwrap();
            if floating {
                mark.float();
            }
            input.paragraph(Paragraph::with_text("end", Default::default()), mark, true, &mut body).unwrap();
        }
        input.end(&mut body).unwrap();
        let mut doc = document::Document::new();
        doc.body = body;
        for _ in 0..2 {
            let tables = doc.body.iter().filter_map(|b| b.as_table()).collect::<Vec<_>>();
            let settings = tables.iter().map(|t| (t.rows.len(), t.props.bidi_visual, t.props.float.is_some())).collect::<Vec<_>>();
            assert_eq!(settings, [(1, false, false), (2, true, false), (1, true, true), (1, true, false)]);
            for (i, row) in tables.iter().flat_map(|t| &t.rows).enumerate() {
                assert_eq!(row.cells.len(), 2);
                assert_eq!(row.cells[0].blocks[0].as_para().unwrap().text, format!("row {i}"));
                assert_eq!(row.cells[1].blocks[0].as_para().unwrap().text, "end");
            }
            doc = docx::read(&docx::write(&doc).unwrap()).unwrap();
        }
    }

    #[test]
    fn diagonals_apply_only_to_the_specified_cells() {
        let mut mark = Mark::default();
        mark.property(0xd62f, &[11, 1, 2, 48, 1, 2, 3, 0, 8, 1, 0, 0], false).unwrap();
        assert!(mark.cell_overrides[0].diagonal_borders.is_none());
        let diagonals = mark.cell_overrides[1].diagonal_borders.as_ref().unwrap();
        assert_eq!(diagonals.top_left_to_bottom_right.unwrap().color, Some(Rgb(1, 2, 3)));
        assert_eq!(diagonals.top_left_to_bottom_right, diagonals.top_right_to_bottom_left);
        assert!(mark.property(0xd62f, &[11, 0, 64, 48, 1, 2, 3, 0, 8, 1, 0, 0], false).is_none());
    }
}
