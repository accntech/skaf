use std::collections::HashMap;

use skaf_docs_model::{
    CharProps, Numbering, Rgb, TextColor,
    numbering::{AbstractNum, Level, Num},
    props::{Align, NumRef, Underline},
    section::NumFormat,
};

use super::{Faces, palette, text};
use crate::sections::Outline;

type Descriptor = ([u8; 84], Option<[u8; 4]>);
// The old lists use a reserved selector of 2047. Give their generated
// definitions a disjoint range from the normal list table.
const FIRST_ID: u32 = 32_768;
const MAX_DEFINITIONS: usize = 4096;

#[derive(Default)]
pub(super) struct LegacyLists {
    ids: HashMap<Descriptor, u32>,
    outlines: HashMap<Outline, u32>,
    definitions: Vec<AbstractNum>,
}

impl LegacyLists {
    pub(super) fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }

    pub(super) fn resolve(
        &mut self,
        descriptor: Option<[u8; 84]>,
        color: Option<[u8; 4]>,
        faces: &Faces,
        section: Option<&Outline>,
        depth: u8,
    ) -> Option<NumRef> {
        let index = usize::from(depth);
        if index >= 9 {
            return None;
        }
        if let Some(outline) = section.filter(|s| s.records.is_some()) {
            let bytes = outline.records.as_deref()?;
            let record = &bytes[index * 16..index * 16 + 16];
            // A document may contain stand-alone lists within an outlined
            // section. Join only the descriptors that belong to the outline.
            if descriptor
                .as_ref()
                .is_none_or(|raw| raw[16] == 0 && raw[17] == 0 && raw[..16] == *record && outline_matches(outline, raw, color, index))
            {
                if let Some(&num) = self.outlines.get(outline) {
                    return Some(NumRef::new(num, depth));
                }
                if self.definitions.len() >= MAX_DEFINITIONS {
                    return None;
                }
                let num = FIRST_ID + self.definitions.len() as u32;
                let list = outline_levels(outline, faces, num)?;
                self.definitions.push(list);
                self.outlines.insert(outline.clone(), num);
                return Some(NumRef::new(num, depth));
            }
        }
        self.register(descriptor?, color, faces)
    }

    pub(super) fn register(&mut self, raw: [u8; 84], color: Option<[u8; 4]>, faces: &Faces) -> Option<NumRef> {
        let key = (raw, color);
        if let Some(&num) = self.ids.get(&key) {
            return Some(NumRef::new(num, 0));
        }
        if self.definitions.len() >= MAX_DEFINITIONS {
            return None;
        }
        let level = level(&raw, color, faces)?;
        let num = FIRST_ID + self.definitions.len() as u32;
        self.definitions.push(AbstractNum {
            id: num,
            levels: vec![level],
            multi_level_type: Some("singleLevel".into()),
            restart_after_section_break: raw[18] != 0,
            ..Default::default()
        });
        self.ids.insert(key, num);
        Some(NumRef::new(num, 0))
    }

    /// A DOCX list always advances in document order. To retain a Word 97
    /// down-column list, give each column a counter starting after all labels
    /// to its left. Use independent abstract definitions so editing one
    /// column never interleaves the counters at row boundaries.
    pub(super) fn arrange_columns(&mut self, doc: &mut skaf_docs_model::Document) -> Option<()> {
        let down: std::collections::HashSet<u32> =
            self.ids.iter().filter_map(|((raw, _), &id)| (raw[16] == 1 && raw[17] == 0).then_some(id)).collect();
        if down.is_empty() {
            return Some(());
        }
        for blocks in std::iter::once(&mut doc.body).chain(doc.parts.values_mut().map(|part| &mut part.blocks)) {
            let mut used = HashMap::new();
            for block in blocks {
                if block.as_table().is_some() {
                    let skaf_docs_model::Block::Grid(table) = std::sync::Arc::make_mut(block) else { return None };
                    self.split_columns(table, &down, &mut used, 1)?;
                }
                if let Some(para) = block.as_para()
                    && para.section.is_some()
                {
                    used.retain(|id, _| !self.definitions[(*id - FIRST_ID) as usize].restart_after_section_break);
                }
            }
        }
        Some(())
    }

    fn split_columns(
        &mut self,
        table: &mut skaf_docs_model::Table,
        down: &std::collections::HashSet<u32>,
        used: &mut HashMap<u32, u32>,
        depth: usize,
    ) -> Option<()> {
        use skaf_docs_model::Block;
        use std::collections::BTreeMap;
        use std::sync::Arc;
        if depth > skaf_docs_model::table::MAX_TABLE_DEPTH {
            return None;
        }
        // Both walks visit the grid in row order. Sparse columns, merged
        // cells and omitted leading cells do not require a dense matrix.
        let mut columns = BTreeMap::<(u32, u32), u32>::new();
        for row in &table.rows {
            let mut col = row.props.grid_before;
            for cell in &row.cells {
                for block in &cell.blocks {
                    if let Some(list) = block.as_para().and_then(|para| para.props.numbering)
                        && down.contains(&list.num())
                    {
                        let count = columns.entry((list.num(), col)).or_default();
                        *count = count.checked_add(1)?;
                        if columns.len() > MAX_DEFINITIONS {
                            return None;
                        }
                    }
                }
                col = col.checked_add(cell.props.span.max(1))?;
            }
        }
        // Replace the counts in-place with the assigned list IDs.
        for (&(id, _), slot) in &mut columns {
            let preceding = used.entry(id).or_default();
            let count = *slot;
            *slot = if *preceding == 0 && depth == 1 {
                id
            } else {
                if self.definitions.len() >= MAX_DEFINITIONS {
                    return None;
                }
                let mut definition = self.definitions.get((id - FIRST_ID) as usize)?.clone();
                let first = definition.levels.first_mut()?;
                first.start = first.start.checked_add(*preceding)?;
                let next = FIRST_ID + self.definitions.len() as u32;
                definition.id = next;
                self.definitions.push(definition);
                next
            };
            *preceding = preceding.checked_add(count)?;
        }
        for row in &mut table.rows {
            let mut col = row.props.grid_before;
            for cell in &mut row.cells {
                for block in &mut cell.blocks {
                    match Arc::make_mut(block) {
                        Block::Text(para) => {
                            if let Some(list) = &mut para.props.numbering
                                && let Some(&id) = columns.get(&(list.num(), col))
                            {
                                list.set_definition(id)
                            }
                        }
                        Block::Grid(child) => self.split_columns(child, down, &mut HashMap::new(), depth + 1)?,
                    }
                }
                col = col.checked_add(cell.props.span.max(1))?;
            }
        }
        Some(())
    }

    pub(super) fn append_to(self, lists: &mut Numbering) {
        lists.nums.reserve(self.definitions.len());
        lists.abstracts.reserve(self.definitions.len());
        for definition in self.definitions {
            let id = definition.id;
            lists.nums.push(Num { id, abstract_id: id, ..Default::default() });
            lists.abstracts.push(definition);
        }
    }
}

// OLST80 (Word 97 binary format, section properties). Text for all nine
// levels shares one pool. Lengths count UTF-16 code units, including pairs.
fn affixes(bytes: &[u8; 212], index: usize) -> Option<&[u8]> {
    let mut next = 148usize;
    for (slot, desc) in bytes[..144].as_chunks::<16>().0.iter().enumerate() {
        let end = next + 2 * (usize::from(desc[1]) + usize::from(desc[2]));
        if slot == index {
            return bytes.get(next..end);
        }
        next = end;
    }
    None
}

fn outline_matches(outline: &Outline, raw: &[u8; 84], color: Option<[u8; 4]>, index: usize) -> bool {
    let Some(pool) = outline.records.as_deref() else { return false };
    affixes(pool, index).is_some_and(|label| raw[20..].starts_with(label))
        && color.is_none_or(|c| outline.colors.is_some_and(|colors| colors[index] == c))
}

fn outline_levels(outline: &Outline, faces: &Faces, id: u32) -> Option<AbstractNum> {
    let bytes = outline.records.as_deref()?;
    if bytes[144] > 1 {
        return None;
    }
    let mut levels: Vec<Level> = Vec::with_capacity(9);
    for (slot, desc) in bytes[..144].as_chunks::<16>().0.iter().enumerate() {
        let mut raw = [0; 84];
        raw[..16].copy_from_slice(desc);
        let chars = affixes(bytes, slot)?;
        raw[20..20 + chars.len()].copy_from_slice(chars);
        let previous = desc[3] & 4 != 0;
        raw[3] &= !4;
        let prefix = if previous { levels.last().map_or("", |parent| &parent.text) } else { "" };
        levels.push(decode_level(&raw, outline.colors.map(|colors| colors[slot]), faces, slot, prefix)?);
    }
    Some(AbstractNum { id, levels, multi_level_type: Some("multilevel".into()), restart_after_section_break: bytes[144] != 0, ..Default::default() })
}

// ANLD80 in the Word 97–2007 binary format specification (pp. 92–95).
fn level(raw: &[u8; 84], color: Option<[u8; 4]>, faces: &Faces) -> Option<Level> {
    decode_level(raw, color, faces, 0, "")
}

fn decode_level(raw: &[u8; 84], color: Option<[u8; 4]>, faces: &Faces, slot: usize, parent: &str) -> Option<Level> {
    let count_before = 2 * usize::from(raw[1]);
    let count_after = 2 * usize::from(raw[2]);
    let (prefix, suffix) = raw[20..].get(..count_before + count_after)?.split_at(count_before);
    let prefix = text(prefix, true);
    let suffix = text(suffix, true);
    // Section lists supply the parent prefix. Column order is resolved
    // after table assembly, when the full cell grid is known.
    let controls = raw[3];
    if controls & 4 != 0 || raw[16] > 1 || raw[17] > 1 || raw[18] > 1 {
        return None;
    }
    let flags = raw[4];
    let toggled = |property, state| (controls & property != 0).then_some(flags & state != 0);
    let index = usize::from(u16::from_le_bytes([raw[6], raw[7]]));
    let half_points = u16::from_le_bytes([raw[8], raw[9]]);
    let color = match color {
        Some([r, g, b, 0]) => Some(TextColor::explicit(Rgb(r, g, b))),
        Some([_, _, _, 255]) => Some(TextColor::Auto),
        Some(_) => return None,
        None => palette(raw[5] >> 3).map(TextColor::explicit),
    };
    let chr = CharProps {
        font: faces.names.get(index).cloned(),
        size: (1..=3276).contains(&half_points).then_some(f32::from(half_points) / 2.),
        bold: toggled(16, 8),
        italic: toggled(32, 16),
        small_caps: toggled(64, 32),
        caps: toggled(128, 64),
        strike: (flags & 1 != 0).then_some(flags & 128 != 0),
        underline: if flags & 2 != 0 {
            Some(match raw[5] & 7 {
                0 => Underline::None,
                1 => Underline::Single,
                2 => Underline::Words,
                3 => Underline::Double,
                4 => Underline::Dotted,
                6 => Underline::Thick,
                7 => Underline::Dash,
                _ => return None,
            })
        } else {
            None
        },
        color,
        ..Default::default()
    };
    let format = crate::lists::format(raw[0]);
    let marker =
        if matches!(format, NumFormat::None | NumFormat::Bullet) { "" } else { *["%1", "%2", "%3", "%4", "%5", "%6", "%7", "%8", "%9"].get(slot)? };
    let mut label = String::with_capacity(parent.len() + prefix.len() + marker.len() + suffix.len() + 1);
    label.push_str(parent);
    if flags & 4 != 0 {
        label.push(' ');
    }
    label.push_str(&prefix);
    label.push_str(marker);
    label.push_str(&suffix);
    let indent = f32::from(i16::from_le_bytes([raw[12], raw[13]])) / 20.;
    let spacing = f32::from(u16::from_le_bytes([raw[14], raw[15]])) / 20.;
    Some(Level {
        format: if format == NumFormat::None && !label.is_empty() { NumFormat::Bullet } else { format },
        text: label,
        start: u32::from(u16::from_le_bytes([raw[10], raw[11]])).max(1),
        align: [Align::Left, Align::Center, Align::Right, Align::Justify][usize::from(controls & 3)],
        indent,
        hanging: if controls & 8 == 0 { 0. } else { indent.max(0.) },
        chr,
        legacy: Some(skaf_docs_model::numbering::LegacyLevel {
            active: true,
            space: Some(u32::from(u16::from_le_bytes([raw[14], raw[15]]))),
            indent: Some(i32::from(i16::from_le_bytes([raw[12], raw[13]]))),
        }),
        tab: (spacing > 0.).then_some(indent + spacing),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_a_reusable_ordered_list_with_prefix_suffix_and_start() {
        let faces = Faces { names: vec![], charsets: vec![] };
        let mut raw = [0; 84];
        raw[1..4].copy_from_slice(&[1, 1, 8]);
        raw[10..16].copy_from_slice(&[3, 0, 160, 0, 40, 0]);
        raw[20..24].copy_from_slice(&[b'(', 0, b')', 0]);
        let mut registry = LegacyLists::default();
        let item = registry.register(raw, Some([3, 4, 5, 0]), &faces).unwrap();
        assert_eq!(registry.register(raw, Some([3, 4, 5, 0]), &faces).unwrap(), item);
        let mut lists = Numbering::default();
        registry.append_to(&mut lists);
        let level = &lists.abstracts[0].levels[0];
        assert_eq!(level.start, 3);
        assert_eq!(level.text, "(%1)");
        assert_eq!(level.chr.color, Some(TextColor::explicit(Rgb(3, 4, 5))));
        raw[2] = 255;
        assert!(super::level(&raw, None, &faces).is_none());
    }

    #[test]
    fn column_conversion_is_sparse_and_nested_tables_have_their_own_counters() {
        use skaf_docs_model::{Block, Cell, Document, Paragraph, Row, Table, para_block};
        use std::sync::Arc;
        let mut raw = [0; 84];
        raw[10] = 3;
        raw[16] = 1;
        let mut lists = LegacyLists::default();
        let item = lists.register(raw, None, &Faces { names: vec![], charsets: vec![] }).unwrap();
        let make = || {
            let mut para = Paragraph::new();
            para.props.numbering = Some(item);
            Cell { blocks: vec![para_block(para)], ..Default::default() }
        };
        let nested = Table { rows: vec![Row { cells: vec![make()], ..Default::default() }], ..Default::default() };
        let mut merged = make();
        merged.props.span = 2;
        merged.blocks.push(Arc::new(Block::Grid(nested)));
        let mut last = Row { cells: vec![make()], ..Default::default() };
        last.props.grid_before = 2;
        let grid = Table { rows: vec![Row { cells: vec![merged, make()], ..Default::default() }, last], ..Default::default() };
        let mut doc = Document::new();
        doc.body = vec![Arc::new(Block::Grid(grid))];
        lists.arrange_columns(&mut doc).unwrap();
        let rows = &doc.body[0].as_table().unwrap().rows;
        let id = |cell: &Cell| cell.blocks[0].as_para().unwrap().props.numbering.unwrap().num();
        let outer = &rows[0].cells[0];
        let inside = &outer.blocks[1].as_table().unwrap().rows[0].cells[0];
        assert_ne!(id(inside), id(outer));
        let right = id(&rows[0].cells[1]);
        assert_ne!(id(outer), right);
        assert_eq!(right, id(&rows[1].cells[0]));
        assert_eq!(lists.definitions[(right - FIRST_ID) as usize].levels[0].start, 4);
        assert_eq!(lists.definitions[(id(inside) - FIRST_ID) as usize].levels[0].start, 3);
    }
}
