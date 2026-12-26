//! Word 6 and Word 95 section modifiers and sparse header stories.
use std::{collections::BTreeMap, ops::Range};

use skaf_docs_model::SectionProps;

use crate::{
    properties::Modifiers,
    sections::{Sections, page_setup},
    stream::{Pieces, Source, long, short, window},
};

const SECTION_LIMIT: usize = 1024;
type HeaderSlots = [Option<Range<usize>>; 6];

pub(super) struct LegacyHeaders {
    pub slots: Vec<HeaderSlots>,
    pub even_odd: bool,
}

pub(super) fn load(source: &Source, pieces: &Pieces<'_>) -> Option<(Sections, LegacyHeaders)> {
    let directory = source.record(6).ok()?;
    let offsets = source.record(11).ok()?;
    let dop = source.record(31).ok()?;
    let body = source.lengths[0];
    let units = source.lengths[2];
    let total = body.checked_add(units)?;
    let size = directory.len().checked_sub(4)?;
    let (count, tail) = (size / 16, size % 16);
    if tail != 0 || !(1..=SECTION_LIMIT).contains(&count) || long(directory, 0).ok()? != 0 {
        return None;
    }
    let flags = short(dop, 0).ok()?;
    let mut headers = LegacyHeaders { slots: Vec::with_capacity(count), even_odd: flags & 1 != 0 };
    let mut sections = Sections { outlines: BTreeMap::new(), closes: BTreeMap::new(), last: SectionProps::default() };
    if !offsets.len().is_multiple_of(4) || long(offsets, 0).ok()? != 0 {
        return None;
    }
    // Custom note separator stories precede the section stories.
    // Their content needs its own model before it can be imported.
    if flags >> 8 != 0 {
        return None;
    }
    let mut offset = 0;
    let mut prior = 0;
    for i in 0..count {
        let end = long(directory, 4 * (i + 1)).ok()?;
        let limit = i + 1 == count;
        if end <= prior || (limit && !(body..=total + 1).contains(&end)) || (!limit && end >= body) {
            return None;
        }
        prior = end;
        let address = long(directory, 4 * (count + 1) + 2 + 12 * i).ok()?;
        let inline = pieces.overlay_at(end.checked_sub(1)?)?;
        let base = if address == u32::MAX as usize {
            &[][..]
        } else {
            let length = usize::from(short(source.word(), address).ok()?);
            window(source.word(), address.checked_add(2)?, length).ok()?
        };
        let (section, mask) = convert(base, inline.bytes())?;
        let mut slots = HeaderSlots::default();
        for (bit, slot) in slots.iter_mut().enumerate() {
            if mask & (1 << bit) == 0 {
                continue;
            }
            let start = long(offsets, offset).ok()?;
            offset += 4;
            let end = long(offsets, offset).ok()?;
            if start > end || end > units {
                return None;
            }
            *slot = Some(body + start..body + end);
        }
        headers.slots.push(slots);
        if limit {
            sections.last = section;
        } else {
            sections.closes.insert(end, section);
        }
    }
    // A single trailing guard story can run two units beyond the real text.
    let guard = long(offsets, offset).ok()?;
    let terminal = long(offsets, offset + 4).ok()?;
    if offsets.len() != offset + 8 || !(guard..=units + 2).contains(&terminal) || terminal < units {
        return None;
    }
    Some((sections, headers))
}

pub(super) fn modifier(opcode: u16) -> Option<(u16, usize)> {
    let code = match opcode {
        0x8c => 0x5007u16,
        0x8d => 0x5008,
        0x8e => 0x3009,
        0x8f => 0x300a,
        0x90 => 0x500b,
        0x91 => 0x900c,
        0x93 => 0x300e,
        0x96 => 0x3011,
        0x97 => 0x3012,
        0x99 => 0x3014,
        0x9a => 0x5015,
        0x9c => 0xb017,
        0x9d => 0xb018,
        0x9e => 0x3019,
        0x9f => 0x301a,
        0xa1 => 0x501c,
        0xa2 => 0x301d,
        0xa4 => 0xb01f,
        0xa5 => 0xb020,
        0xa6 => 0xb021,
        0xa7 => 0xb022,
        0xa8 => 0x9023,
        0xa9 => 0x9024,
        0xaa => 0xb025,
        0xab => 0x5026,
        _ => return None,
    };
    Some((code, if code >> 13 < 2 { 1 } else { 2 }))
}

fn convert(base: &[u8], overlay: &[u8]) -> Option<(SectionProps, u8)> {
    if base.len() > 4096 {
        return None;
    }
    let mut normalized = Vec::with_capacity(base.len());
    let mut mask = 0;
    for (index, input) in [base, overlay].into_iter().enumerate() {
        let mut modifiers = Modifiers::new(input, true);
        while let Some((code, operand)) = modifiers.entry()? {
            if (code >> 10) & 7 != 4 {
                if index == 0 {
                    return None;
                }
                continue;
            }
            if code == 0x3014 {
                mask = *operand.first()?;
                if mask > 63 {
                    return None;
                }
            } else if (code, operand) != (0x5015, &[0, 0]) && (code, operand) != (0x301a, &[0]) {
                normalized.extend_from_slice(&code.to_le_bytes());
                normalized.extend_from_slice(operand);
            }
        }
    }
    Some((page_setup(&normalized)?, mask))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_saved_section_properties_override_the_base_record() {
        let base = [0x99, 2, 0xa4, 0xd0, 0x2f];
        let overlay = [0x10, 0, 0, 0x99, 10, 0xa4, 0x83, 0x2e, 0x8f, 1];
        let (section, mask) = convert(&base, &overlay).unwrap();
        assert_eq!(mask, 10);
        assert_eq!(section.page_w, 11907. / 20.);
        assert!(section.title_page);
    }

    #[test]
    fn rejects_truncated_records_and_out_of_range_header_flags() {
        assert!(convert(&[0xa4, 0x30], &[]).is_none());
        assert!(convert(&[0x99, 64], &[]).is_none());
        assert!(convert(&[0x10, 0, 0], &[]).is_none());
    }
}
