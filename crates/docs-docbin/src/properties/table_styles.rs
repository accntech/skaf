use std::collections::BTreeMap;

use skaf_docs_model::{
    Rgb,
    props::{Border, Borders, VAlign},
    styles::{PartFormat, StyleRow, TablePart, TableStyleParts},
};

use crate::stream::short;

use super::{Modifiers, bool_operand, border, shading};

pub(super) fn groups(bytes: &[u8], control: u16) -> Option<BTreeMap<TablePart, Vec<u8>>> {
    let mut result = BTreeMap::<_, Vec<u8>>::new();
    let mut entries = Modifiers::new(bytes, false);
    loop {
        let start = entries.tail;
        let Some((opcode, operand)) = entries.next_record()? else { return Some(result) };
        if opcode != control {
            result.entry(TablePart::WholeTable).or_default().extend_from_slice(start.get(..start.len() - entries.tail.len())?);
            continue;
        }
        let condition = short(operand, 1).ok()?;
        if condition.count_ones() != 1 {
            return None;
        }
        let part = [
            TablePart::FirstRow,
            TablePart::LastRow,
            TablePart::FirstCol,
            TablePart::LastCol,
            TablePart::Band1Vert,
            TablePart::Band2Vert,
            TablePart::Band1Horz,
            TablePart::Band2Horz,
            TablePart::NeCell,
            TablePart::NwCell,
            TablePart::SeCell,
            TablePart::SwCell,
        ]
        .get(condition.trailing_zeros() as usize)?;
        result.entry(*part).or_default().extend_from_slice(operand.get(3..)?);
    }
}

pub(super) fn table(bytes: &[u8]) -> Option<TableStyleParts> {
    let mut style = TableStyleParts::default();
    let mut margins = [0., 5.4, 0., 5.4];
    for (part, group) in groups(bytes, 0xd66a)? {
        let mut format = PartFormat::default();
        let mut entries = Modifiers::new(&group, false);
        while let Some((opcode, operand)) = entries.next_record()? {
            match opcode {
                0xd605 | 0xd613 => format.borders = Some(edges(operand, opcode == 0xd605)?),
                0xd47f | 0xd680..=0xd684 => {
                    let edges = format.borders.get_or_insert_with(Borders::default);
                    let side = match opcode {
                        0xd47f => &mut edges.outer[0],
                        0xd680 => &mut edges.outer[2],
                        0xd681 => &mut edges.outer[3],
                        0xd682 => &mut edges.outer[1],
                        0xd683 => &mut edges.seams[0],
                        _ => &mut edges.seams[1],
                    };
                    *side = Some(direct_border(operand)?);
                }
                0xd660 | 0xd687 => {
                    let [10, data @ ..] = operand else { return None };
                    let shading = shading::direct(data)?;
                    format.fill = shading.preview();
                    format.shading_record = Some(shading);
                }
                0xd685 | 0xd686 => {
                    let diagonal = format.diagonal_borders.get_or_insert_with(Default::default);
                    let line = Some(direct_border(operand)?);
                    if opcode == 0xd685 {
                        diagonal.top_left_to_bottom_right = line;
                    } else {
                        diagonal.top_right_to_bottom_left = line;
                    }
                }
                0x347d => format.no_wrap = Some(bool_operand(*operand.first()?)?),
                0x347c => {
                    format.v_align = Some(match *operand.first()? {
                        0 => VAlign::Top,
                        1 => VAlign::Center,
                        2 => VAlign::Bottom,
                        _ => return None,
                    });
                }
                0x3403 | 0x3466 => {
                    format.row.get_or_insert_with(StyleRow::default).cant_split = Some(bool_operand(*operand.first()?)?);
                }
                0x3404 => {
                    format.row.get_or_insert_with(StyleRow::default).header = Some(bool_operand(*operand.first()?)?);
                }
                0x3488 if part == TablePart::WholeTable => style.band_size = Some(u32::from(*operand.first()?)),
                0x3489 if part == TablePart::WholeTable => style.col_band_size = Some(u32::from(*operand.first()?)),
                0xd633 => {
                    let [6, 0, 1, 15, kind, lo, hi] = *operand else { return None };
                    let amount = u16::from_le_bytes([lo, hi]);
                    if amount > 15840 || !matches!(kind, 0 | 3 | 19) {
                        return None;
                    }
                    let spacing = (kind != 0).then_some(f32::from(amount) / 20.);
                    if part == TablePart::WholeTable {
                        style.cell_spacing = spacing;
                    } else {
                        format.row.get_or_insert_with(StyleRow::default).cell_spacing = spacing;
                    }
                }
                0xd634 | 0xd63e if part == TablePart::WholeTable => {
                    let [6, 0, 1, sides, kind, lo, hi] = *operand else { return None };
                    let amount = u16::from_le_bytes([lo, hi]);
                    if amount > 31680 || sides == 0 || sides & !15 != 0 || !matches!(kind, 0 | 3) {
                        return None;
                    }
                    for (side, width) in margins.iter_mut().enumerate() {
                        if sides & (1 << side) != 0 && kind == 3 {
                            *width = f32::from(amount) / 20.;
                        }
                    }
                    style.cell_margins = Some(margins);
                }
                0xf661 if part == TablePart::WholeTable => {
                    let &[kind, lo, hi] = operand else { return None };
                    style.indent = match kind {
                        0 => None,
                        3 => Some(f32::from(i16::from_le_bytes([lo, hi])) / 20.),
                        _ => return None,
                    };
                }
                // Style identity and row-grid placeholders are serialized by
                // Word in style records but do not describe table formatting.
                0x563a | 0xf617 if part == TablePart::WholeTable => {}
                _ => return None,
            }
        }
        style.set_part(part, format);
    }
    Some(style)
}

fn direct_border(operand: &[u8]) -> Option<Border> {
    let [8, red, green, blue, automatic, _, _, _, _] = *operand else { return None };
    let mut line = border(operand, false)?;
    line.color = match automatic {
        0 => Some(Rgb(red, green, blue)),
        255 => None,
        _ => return None,
    };
    Some(line)
}

fn edges(operand: &[u8], indexed: bool) -> Option<Borders> {
    let bytes = operand.get(1..)?;
    let size = if indexed { 4 } else { 8 };
    if bytes.len() != 6 * size {
        return None;
    }
    let mut edges = [None; 6];
    for (edge, record) in edges.iter_mut().zip(bytes.chunks_exact(size)) {
        *edge = Some(if indexed {
            border(record, true)?
        } else {
            let mut prefixed = [8; 9];
            prefixed[1..].copy_from_slice(record);
            direct_border(&prefixed)?
        });
    }
    let [top, left, bottom, right, between, inside_v] = edges;
    Some(Borders { outer: [top, right, bottom, left], seams: [between, inside_v] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_style_retains_diagonals_and_overrides_wrapping() {
        let mut tap = vec![0x7d, 0x34, 1, 0x6a, 0xd6, 27, 1, 0, 0x7d, 0x34, 0];
        for (opcode, red) in [(0x85, 20), (0x86, 40)] {
            tap.extend([opcode, 0xd6, 8, red, 15, 10, 0, 8, 1, 0, 0]);
        }
        let parts = table(&tap).unwrap();
        assert_eq!(parts.part(TablePart::WholeTable).no_wrap, Some(true));
        let head = parts.part(TablePart::FirstRow);
        assert_eq!(head.no_wrap, Some(false));
        let lines = head.diagonal_borders.unwrap();
        assert_eq!(lines.top_left_to_bottom_right.unwrap().color, Some(Rgb(20, 15, 10)));
        assert_eq!(lines.top_right_to_bottom_left.unwrap().color, Some(Rgb(40, 15, 10)));
        assert!(table(&tap[..tap.len() - 1]).is_none());
        assert!(table(&[0x7d, 0x34, 2]).is_none());
    }
}
