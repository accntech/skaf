//! Map bookmark names and paired character offsets to inline boundaries.
use crate::stream::{Source, long, short, window};
use skaf_docs_model::encoding::{cp1252, windows_byte};

pub(crate) const MAX_BOOKMARKS: usize = 50_000;
pub(crate) struct Boundary {
    pub cp: usize,
    pub opening: bool,
    pub name: String,
}

pub(crate) fn load(source: &Source, last: usize) -> Option<Vec<Boundary>> {
    let names = source.record(21).ok()?;
    let starts = source.record(22).ok()?;
    let ends = source.record(23).ok()?;
    if names.is_empty() && starts.is_empty() && ends.is_empty() {
        return Some(vec![]);
    }
    let (unicode, count, extra, prefix, page) = if source.legacy() {
        let length = starts.len().checked_sub(4)?;
        if !length.is_multiple_of(8) || usize::from(short(names, 0).ok()?) != names.len() {
            return None;
        }
        (false, length / 8, 0, 2, source.legacy_string_page()?)
    } else {
        let unicode = short(names, 0).ok()? == 0xffff;
        let prefix = if unicode { 2 } else { 0 };
        (unicode, usize::from(short(names, prefix).ok()?), usize::from(short(names, prefix + 2).ok()?), prefix + 4, 1252)
    };
    if count > MAX_BOOKMARKS || starts.len() != 8 * count + 4 || ends.len() != 4 * count + 4 {
        return None;
    }
    let mut events = Vec::with_capacity(count * 2);
    let mut rest = names.get(prefix..)?;
    let mut open = 0;
    // Several starts may point at the same end index when there are
    // coincident ends. Limit their use to the recorded multiplicity.
    let mut available = std::collections::HashMap::with_capacity(count);
    for i in 0..count {
        let cp = long(ends, i * 4).ok()?;
        *available.entry(cp).or_insert(0usize) += 1;
    }
    for index in 0..count {
        let width = if unicode { 2 } else { 1 };
        let length = if unicode { usize::from(short(rest, 0).ok()?) } else { usize::from(*rest.first()?) };
        let text = window(rest, width, length * width).ok()?;
        rest = rest.get(width + length * width + extra..)?;
        let name = if unicode {
            let units = text.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes);
            char::decode_utf16(units).take(40).map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER)).collect::<String>()
        } else if page == 1252 {
            text.iter().take(40).copied().map(cp1252).collect()
        } else {
            text.iter().take(40).map(|&byte| windows_byte(page, byte)).collect()
        };
        let start = long(starts, index * 4).ok()?;
        if start < open {
            return None;
        }
        open = start;
        let hand = usize::from(short(starts, 4 * (count + 1) + 4 * index).ok()?);
        if hand >= count {
            return None;
        }
        let end = long(ends, hand * 4).ok()?;
        let remaining = available.get_mut(&end)?;
        *remaining = remaining.checked_sub(1)?;
        if start > end || end > last || name.is_empty() {
            return None;
        }
        events.push(Boundary { cp: start, opening: true, name: name.clone() });
        events.push(Boundary { cp: end, opening: false, name });
    }
    if source.legacy() && !rest.is_empty() {
        return None;
    }
    events.sort_by_key(|event| (event.cp, !event.opening));
    Some(events)
}
