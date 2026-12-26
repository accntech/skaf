//! Word binary numbering definitions and list instances.

use crate::{
    properties::Formatting,
    stream::{Source, long, short, window},
};
use skaf_docs_model::{
    Numbering,
    numbering::{AbstractNum, Level, LevelSuffix, Num},
    props::Align,
    section::NumFormat,
};
use std::collections::HashMap;

const MAX_DEFINITIONS: usize = 1024;

pub(crate) fn read(source: &Source, formatting: &Formatting<'_>) -> Option<Numbering> {
    let defs = source.record(73).ok()?;
    let refs = source.record(74).ok()?;
    let mut lists = Numbering::default();
    if defs.is_empty() && refs.is_empty() {
        return Some(lists);
    }
    let count = usize::from(short(defs, 0).ok()?);
    let fixed = 2 + 28 * count;
    if count > MAX_DEFINITIONS || defs.len() < fixed {
        return None;
    }
    // Some writers include the levels in PlfLst's declared length.
    // Other writers end that record after the definitions.
    let combined = defs.len() > fixed;
    let mut levels = if combined { defs.get(fixed..)? } else { source.table_suffix(73).ok()?.get(fixed..)? };
    let mut index = HashMap::with_capacity(count);
    for definition in defs[2..fixed].as_chunks::<28>().0 {
        let identity = long(definition, 0).ok()?;
        let simple = definition[26] & 1 != 0;
        let id = lists.abstracts.len() as u32;
        if index.insert(identity, id).is_some() {
            return None;
        }
        let level_count = if simple { 1 } else { 9 };
        let mut parsed = Vec::with_capacity(level_count);
        for depth in 0..level_count {
            let (entry, remaining) = level(levels, depth, formatting)?;
            parsed.push(entry);
            levels = remaining;
        }
        lists.abstracts.push(AbstractNum { id, levels: parsed, ..Default::default() });
    }
    if combined && !levels.is_empty() {
        return None;
    }
    if refs.is_empty() {
        return Some(lists);
    }
    let count = long(refs, 0).ok()?;
    if count > MAX_DEFINITIONS {
        return None;
    }
    let slots = window(refs, 4, 16 * count).ok()?;
    let mut overrides = source.table_suffix(74).ok()?.get(4 + slots.len()..)?;
    for (position, slot) in slots.as_chunks::<16>().0.iter().enumerate() {
        let base = *index.get(&long(slot, 0).ok()?)?;
        let override_count = usize::from(slot[12]);
        if override_count > 9 {
            return None;
        }
        // Each data record starts with a CP, which is irrelevant to an
        // independently opened document's list instance.
        overrides = overrides.get(4..)?;
        let mut changes = Vec::new();
        let mut starts = Vec::new();
        for _ in 0..override_count {
            let (header, next) = overrides.split_at_checked(8)?;
            overrides = next;
            let key = *header.get(4)? & 15;
            if key > 8 {
                return None;
            }
            if header[4] & 0x10 != 0 {
                starts.push((key, long(header, 0).ok()?.min(0x7fff) as u32));
            }
            if header[4] & 0x20 != 0 {
                let (value, next) = level(overrides, usize::from(key), formatting)?;
                overrides = next;
                changes.push((usize::from(key), value));
            }
        }
        let abstract_id = if changes.is_empty() {
            base
        } else {
            let mut fields = lists.abstracts.get(base as usize)?.levels.clone();
            for (depth, value) in changes {
                if let Some(slot) = fields.get_mut(depth) {
                    *slot = value;
                }
            }
            let id = lists.abstracts.len() as u32;
            lists.abstracts.push(AbstractNum { id, levels: fields, ..Default::default() });
            id
        };
        lists.nums.push(Num { id: position as u32 + 1, abstract_id, start_overrides: starts, ..Default::default() });
    }
    Some(lists)
}

pub(crate) fn format(code: u8) -> NumFormat {
    match code {
        0xff => NumFormat::None,
        0..=0x27 => NumFormat::ALL[usize::from(code)],
        _ => NumFormat::Decimal,
    }
}

fn level<'a>(data: &'a [u8], index: usize, formatting: &Formatting<'_>) -> Option<(Level, &'a [u8])> {
    let (header, operands) = data.split_at_checked(28)?;
    let (para, after_para) = operands.split_at_checked(usize::from(header[25]))?;
    let (chr, label) = after_para.split_at_checked(usize::from(header[24]))?;
    let count = usize::from(short(label, 0).ok()?);
    if count > 64 {
        return None;
    }
    let (text, remainder) = label.get(2..)?.split_at_checked(2 * count)?;
    let mut value = String::new();
    for (position, unit) in text.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).enumerate() {
        if unit <= 8 && header[6..15].contains(&((position + 1) as u8)) {
            value.extend(['%', char::from(b'1' + unit as u8)]);
        } else {
            let ch = match unit {
                0xf0b7 => '\u{2022}',
                0xf0a7 => '\u{25aa}',
                0xf06f => '\u{25cb}',
                0xf077 | 0xf078 => '\u{25cf}',
                0xf000..=0xf0ff => char::from(unit as u8),
                _ => char::from_u32(u32::from(unit)).unwrap_or('\u{2022}'),
            };
            value.push(ch);
        }
    }
    if value.is_empty() {
        value.push('\u{2022}');
    }
    let (para, chr) = formatting.level_paragraph(para).zip(formatting.run_props(chr)).or_else(|| {
        // Older exports can put their character block before the paragraph block.
        // Both blocks still have to decode as their respective property types.
        let (chr, tail) = operands.split_at_checked(usize::from(header[24]))?;
        let para = tail.get(..usize::from(header[25]))?;
        formatting.level_paragraph(para).zip(formatting.run_props(chr))
    })?;
    let flags = header[5];
    let level = Level {
        start: long(header, 0).ok()?.clamp(1, 0x7fff) as u32,
        format: format(header[4]),
        text: value,
        align: match flags & 3 {
            1 => Align::Center,
            2 => Align::Right,
            _ => Align::Left,
        },
        indent: para.indent_left.unwrap_or(18. * (index + 1) as f32).clamp(0., 1000.),
        hanging: para.indent_first.map_or(18., |indent| -indent).clamp(0., 1000.),
        suffix: match header[15] {
            1 => LevelSuffix::Space,
            2 => LevelSuffix::Nothing,
            _ => LevelSuffix::Tab,
        },
        chr,
        restart: flags & 8 == 0,
        legal: flags & 4 != 0,
        ..Default::default()
    };
    Some((level, remainder))
}
