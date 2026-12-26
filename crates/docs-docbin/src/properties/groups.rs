//! MS-DOC PGPInfo and PGPOptions. A paragraph can belong to nested groups.
//! Convert each visual group to paragraph formatting at its actual boundaries.
use super::border;
use crate::stream::{long, short};
use skaf_docs_model::{ParaProps, props::Border};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default)]
pub(super) struct Groups(BTreeMap<usize, Node>);

struct Node {
    parent: usize,
    depth: usize,
    style: Option<Arc<Style>>,
}
#[derive(Default)]
struct Style {
    // File order is left, right, before, after.
    margins: [i32; 4],
    edges: [Option<Border>; 4],
}

impl Style {
    fn parse(flags: u16, mut raw: &[u8]) -> Option<Self> {
        let mut result = Self::default();
        for (side, distance) in result.margins.iter_mut().enumerate() {
            if flags & (1 << side) == 0 {
                continue;
            }
            let (bytes, rest) = raw.split_first_chunk::<4>()?;
            *distance = i32::from_le_bytes(*bytes);
            raw = rest;
        }
        for (side, edge) in result.edges.iter_mut().enumerate() {
            if flags & (16 << side) == 0 {
                continue;
            }
            let (bytes, rest) = raw.split_first_chunk::<8>()?;
            let mut record = [8; 9];
            record[1..].copy_from_slice(bytes);
            let parsed = border(&record, false)?;
            *edge = parsed.is_visible().then_some(parsed);
            raw = rest;
        }
        if flags & 256 != 0 {
            if short(raw, 0).ok()? > 2 {
                return None;
            }
            raw = &raw[2..];
        }
        raw.is_empty().then_some(result)
    }
    fn visible(&self) -> bool {
        self.margins != [0; 4] || self.edges.iter().any(Option::is_some)
    }
}

impl Groups {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let mut result = Self::default();
        if bytes.is_empty() {
            return Some(result);
        }
        let count = usize::from(short(bytes, 0).ok()?);
        let mut tail = &bytes[2..];
        if count > tail.len() / 14 {
            return None;
        }
        for _ in 0..count {
            let (header, rest) = tail.split_first_chunk::<14>()?;
            let id = long(header, 0).ok()?;
            let parent = long(header, 4).ok()?;
            let depth = long(header, 8).ok()?;
            let mask = short(header, 12).ok()?;
            if id == 0 || parent == id || mask & !0x1ff != 0 {
                return None;
            }
            tail = rest;
            let style = if mask == 0 {
                None
            } else {
                let size = usize::from(short(tail, 0).ok()?);
                let (payload, rest) = tail[2..].split_at_checked(size)?;
                tail = rest;
                let formatted = Style::parse(mask, payload)?;
                formatted.visible().then(|| Arc::new(formatted))
            };
            if result.0.insert(id, Node { parent, depth, style }).is_some() {
                return None;
            }
        }
        tail.is_empty().then_some(result)
    }

    pub fn resolve(&self, mut id: usize, depth: usize) -> Option<Membership> {
        let mut chain = Membership::default();
        // Bound traversal even for a small file with cyclic parent links.
        for _ in 0..32 {
            let node = self.0.get(&id)?;
            if depth != node.depth {
                return None;
            }
            if let Some(style) = &node.style {
                chain.0.push(style.clone());
            }
            if node.parent == 0 {
                return Some(chain);
            }
            id = node.parent;
        }
        None
    }
}

#[derive(Default)]
pub(crate) struct Membership(Vec<Arc<Style>>);
impl Membership {
    pub fn empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn combine(&mut self, other: Self) {
        for edge in other.0 {
            if !self.includes(&edge) {
                self.0.push(edge);
            }
        }
    }

    // Project a row group onto the perimeter of its cells. Defer the
    // bottom edge until we know which groups continue in the next row.
    pub fn decorate_row(&self, row: &mut skaf_docs_model::Row, defaults: [f32; 4], adjacent: &Self, opening: bool) -> Option<()> {
        if self.empty() {
            return Some(());
        }
        let mut change = ParaProps::default();
        self.apply(&mut change, adjacent, opening)?;
        let edges = change.borders.unwrap_or_default();
        let last = row.cells.len().checked_sub(1)?;
        for (index, cell) in row.cells.iter_mut().enumerate() {
            let props = &mut cell.props;
            let mut inset = |side: usize, extra: Option<f32>, edge: Option<Border>| -> Option<()> {
                if let Some(points) = extra {
                    let value = props.resolved_margins(defaults)[side] + points;
                    if !(0.0..=1584.0).contains(&value) {
                        return None;
                    }
                    if let Some(all) = &mut props.margins {
                        all[side] = value;
                    } else {
                        props.partial_margins.get_or_insert([None; 4])[side] = Some(value);
                    }
                }
                if let Some(stroke) = edge {
                    let frame = props.borders.get_or_insert_with(Default::default);
                    let destination = match side {
                        0 => &mut frame.outer[0],
                        1 => &mut frame.outer[3],
                        2 => &mut frame.outer[2],
                        _ => &mut frame.outer[1],
                    };
                    destination.get_or_insert(stroke);
                }
                Some(())
            };
            if opening {
                inset(0, change.space_before, edges.outer[0])?;
                if index == 0 {
                    inset(1, change.indent_left, edges.outer[3])?;
                }
                if index == last {
                    inset(3, change.indent_right, edges.outer[1])?;
                }
            } else {
                inset(2, change.space_after, edges.outer[2])?;
            }
        }
        Some(())
    }

    fn includes(&self, group: &Arc<Style>) -> bool {
        self.0.iter().any(|other| Arc::ptr_eq(group, other))
    }
    fn apply(&self, props: &mut ParaProps, neighbor: &Self, opening: bool) -> Option<()> {
        // Local edges win when nested boxes compete for the same side. An
        // outer group still contributes its inset and the other three edges.
        let mut total = [0i64; 4];
        for style in &self.0 {
            for (side, distance) in total.iter_mut().enumerate() {
                if side < 2 {
                    if !opening {
                        continue;
                    }
                } else if (side == 2) != opening || neighbor.includes(style) {
                    continue;
                }
                *distance += i64::from(style.margins[side]);
                if let Some(edge) = style.edges[side] {
                    let frame = props.borders.get_or_insert_with(Default::default);
                    let slot = match side {
                        0 => &mut frame.outer[3],
                        1 => &mut frame.outer[1],
                        2 => &mut frame.outer[0],
                        _ => &mut frame.outer[2],
                    };
                    slot.get_or_insert(edge);
                }
            }
        }
        let destinations = [&mut props.indent_left, &mut props.indent_right, &mut props.space_before, &mut props.space_after];
        for (delta, slot) in total.into_iter().zip(destinations) {
            if delta == 0 {
                continue;
            }
            let value = slot.unwrap_or_default() + i32::try_from(delta).ok()? as f32 / 20.;
            // Reject extreme group offsets before they reach the layout engine.
            if !value.is_finite() || value.abs() > 31680. {
                return None;
            }
            *slot = Some(value);
        }
        Some(())
    }
    pub fn begin(&self, props: &mut ParaProps, prev: &Self) -> Option<()> {
        self.apply(props, prev, true)
    }
    pub fn end(&self, props: &mut ParaProps, next: &Self) -> Option<()> {
        self.apply(props, next, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tables::{Mark, Tables};
    use skaf_docs_model::{Blocks, Paragraph, Rgb};
    fn record(id: u32, parent: u32, depth: u32, flags: u16, payload: &[u8]) -> Vec<u8> {
        let mut bytes: Vec<_> = [id, parent, depth].into_iter().flat_map(u32::to_le_bytes).collect();
        bytes.extend(flags.to_le_bytes());
        if flags != 0 {
            bytes.extend((payload.len() as u16).to_le_bytes());
            bytes.extend(payload);
        }
        bytes
    }
    fn group_file(rows: &[Vec<u8>]) -> Vec<u8> {
        let mut out = (rows.len() as u16).to_le_bytes().to_vec();
        for row in rows {
            out.extend(row);
        }
        out
    }
    #[test]
    fn validation_covers_ancestry_and_optional_fields() {
        let sample = group_file(&[record(9, 0, 0, 256, &[2, 0])]);
        for end in 1..sample.len() {
            assert!(Groups::read(&sample[..end]).is_none());
        }
        let groups = Groups::read(&sample).unwrap();
        assert!(groups.resolve(9, 0).unwrap().empty());
        assert!(groups.resolve(9, 1).is_none());
        let orphan = record(2, 1, 0, 0, &[]);
        let cycle = record(1, 2, 0, 0, &[]);
        assert!(Groups::read(&group_file(std::slice::from_ref(&orphan))).unwrap().resolve(2, 0).is_none());
        assert!(Groups::read(&group_file(&[orphan, cycle])).unwrap().resolve(1, 0).is_none());
        for invalid in [record(2, 0, 0, 257, &[2, 0]), record(2, 0, 0, 256, &[3, 0]), record(2, 0, 0, 64, &[0; 7]), record(3, 3, 0, 0, &[])] {
            assert!(Groups::read(&group_file(&[invalid])).is_none());
        }
    }

    #[test]
    fn cell_breaks_restart_the_same_visual_group_even_for_empty_cells() {
        let spacing = [120i32.to_le_bytes(), 180i32.to_le_bytes()].concat();
        let groups = Groups::read(&group_file(&[record(7, 0, 1, 12, &spacing)])).unwrap();
        let mut tables = Tables::default();
        let mut blocks = Blocks::default();
        for row_end in [false, true] {
            let mut mark = Mark::default();
            mark.inside = true;
            mark.row_end = row_end;
            mark.group = groups.resolve(7, 1).unwrap();
            tables.paragraph(Paragraph::new(), mark, true, &mut blocks).unwrap();
        }
        tables.end(&mut blocks).unwrap();
        let cells = &blocks[0].as_table().unwrap().rows[0].cells;
        assert_eq!(cells.len(), 2);
        for cell in cells {
            assert_eq!(cell.blocks.len(), 1);
            let props = &cell.blocks[0].as_para().unwrap().props;
            assert_eq!((props.space_before, props.space_after), (Some(6.), Some(9.)));
        }
    }

    #[test]
    fn row_group_only_frames_outer_edges_after_round_trip() {
        let mut options = [20i32, 40, 60, 80].into_iter().flat_map(i32::to_le_bytes).collect::<Vec<_>>();
        options.extend([170, 21, 67, 0, 8, 1, 0, 0].repeat(4));
        let groups = Groups::read(&group_file(&[record(3, 0, 0, 255, &options)])).unwrap();
        let mut tables = Tables::default();
        let mut doc = skaf_docs_model::Document::default();
        doc.body.clear();
        for _ in 0..2 {
            for row_end in [false, true] {
                let mut mark = Mark::default();
                mark.inside = true;
                mark.row_end = row_end;
                if row_end {
                    mark.row_group = groups.resolve(3, 0).unwrap();
                    mark.property(0xd634, &[6, 0, 1, 15, 3, 20, 0], false).unwrap();
                }
                tables.paragraph(Paragraph::new(), mark, true, &mut doc.body).unwrap();
            }
        }
        tables.end(&mut doc.body).unwrap();
        let bytes = skaf_docs_docx::write(&doc).unwrap();
        let doc = skaf_docs_docx::read(&bytes).unwrap();
        let table = doc.body[0].as_table().unwrap();
        assert_eq!(table.rows.len(), 2);
        for (r, row) in table.rows.iter().enumerate() {
            assert_eq!(row.cells.len(), 2);
            for (c, cell) in row.cells.iter().enumerate() {
                let edge = cell.props.borders.unwrap();
                assert_eq!(
                    [edge.outer[0].is_some(), edge.outer[3].is_some(), edge.outer[2].is_some(), edge.outer[1].is_some()],
                    [r == 0, c == 0, r == 1, c == 1]
                );
                assert_eq!(
                    cell.props.resolved_margins([1.; 4]),
                    [if r == 0 { 4. } else { 1. }, if c == 0 { 2. } else { 1. }, if r == 1 { 5. } else { 1. }, if c == 1 { 3. } else { 1. },]
                );
            }
        }
    }

    #[test]
    fn nested_group_edges_and_margins_survive_docx() {
        let mut outer: Vec<_> = [240i32, 160, 120, 180].into_iter().flat_map(i32::to_le_bytes).collect();
        outer.extend([17, 34, 51, 0, 8, 1, 4, 0].repeat(4));
        let group = Groups::read(&group_file(&[record(1, 0, 0, 255, &outer), record(2, 1, 0, 1, &60i32.to_le_bytes())])).unwrap();
        let mut tables = Tables::default();
        let mut blocks = Blocks::default();
        for id in [1, 2, 1] {
            let mut paragraph = Paragraph::default();
            paragraph.props.indent_left = Some(1.);
            let mut mark = Mark::default();
            mark.group = group.resolve(id, 0).unwrap();
            tables.paragraph(paragraph, mark, false, &mut blocks).unwrap();
        }
        tables.end(&mut blocks).unwrap();
        let mut doc = skaf_docs_model::Document::default();
        doc.body = blocks;
        let bytes = skaf_docs_docx::write(&doc).unwrap();
        let reopened = skaf_docs_docx::read(&bytes).unwrap();
        assert_eq!(reopened.body.len(), 3);
        for (i, block) in reopened.body.iter().enumerate() {
            let props = &block.as_para().unwrap().props;
            assert_eq!(props.indent_left, Some(if i == 1 { 16. } else { 13. }));
            assert_eq!(props.indent_right, Some(8.));
            assert_eq!(props.space_before, (i == 0).then_some(6.));
            assert_eq!(props.space_after, (i == 2).then_some(9.));
            let frame = props.borders.unwrap();
            assert_eq!(frame.outer[3].unwrap().color, Some(Rgb(17, 34, 51)));
            assert_eq!(frame.outer[1].unwrap().metrics.space, 4.);
            assert_eq!(frame.outer[0].is_some(), i == 0);
            assert_eq!(frame.outer[2].is_some(), i == 2);
        }
    }
}
