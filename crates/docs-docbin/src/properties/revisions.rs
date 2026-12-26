use std::{cell::OnceCell, collections::HashMap};

use skaf_docs_model::{
    CharProps, Document, Revision, RevisionKind,
    props::{NumChange, PropChange},
};

use crate::stream::short;

use super::apply_toggle;

const MAX_AUTHORS: usize = 4096;
const MAX_REVISIONS: usize = 65_536;

#[derive(Clone, Copy, Default)]
pub(super) struct RevisionMarks {
    insert: Mark,
    delete: Mark,
}

#[derive(Default)]
pub(super) struct PropertyHistory<T> {
    mark: Option<(u16, u32)>,
    old: Option<T>,
}

impl<T: Clone> PropertyHistory<T> {
    pub(super) fn mark(&mut self, operand: &[u8]) -> Option<()> {
        let [7, flag, author_lo, author_hi, a, b, c, d] = *operand else { return None };
        self.mark = match flag {
            0 => None,
            1 => Some((u16::from_le_bytes([author_lo, author_hi]), u32::from_le_bytes([a, b, c, d]))),
            _ => return None,
        };
        Some(())
    }

    pub(super) fn wall(&mut self, enabled: bool, current: &T) {
        self.old = enabled.then(|| current.clone());
    }

    pub(super) fn finish(
        self,
        raw_authors: Option<&[u8]>,
        revisions: &mut Revisions,
        current: &T,
        doc: &mut Document,
    ) -> Option<Option<Box<PropChange<T>>>> {
        let Some((author, time)) = self.mark else { return Some(None) };
        let rev = revisions.register(raw_authors, RevisionKind::Format, author, time, doc)?;
        Some(PropChange::boxed(rev, self.old.unwrap_or_else(|| current.clone())))
    }
}

#[derive(Clone, Copy, Default)]
struct Mark {
    active: Option<bool>,
    author: u16,
    date: u32,
}

impl RevisionMarks {
    pub(super) fn property(&mut self, code: u16, value: &[u8]) -> Option<bool> {
        match code {
            0x0800 => apply_toggle(&mut self.delete.active, *value.first()?, None)?,
            0x0801 => apply_toggle(&mut self.insert.active, *value.first()?, None)?,
            0x4804 => self.insert.author = u16::from_le_bytes(value.try_into().ok()?),
            0x4863 => self.delete.author = u16::from_le_bytes(value.try_into().ok()?),
            0x6805 => self.insert.date = u32::from_le_bytes(value.try_into().ok()?),
            0x6864 => self.delete.date = u32::from_le_bytes(value.try_into().ok()?),
            0x4807 | 0x4867 => {} // The edit reason does not describe the original content.
            _ => return Some(false),
        }
        Some(true)
    }
}

#[derive(Default)]
pub(super) struct Revisions {
    authors: OnceCell<Option<Vec<String>>>,
    assigned: HashMap<(RevisionKind, u16, u32), u32>,
}

impl Revisions {
    fn register(&mut self, raw_authors: Option<&[u8]>, kind: RevisionKind, author_index: u16, timestamp: u32, doc: &mut Document) -> Option<u32> {
        let key = (kind, author_index, timestamp);
        if let Some(&prior) = self.assigned.get(&key) {
            return Some(prior);
        }
        let authors = self.authors.get_or_init(|| authors(raw_authors?)).as_ref()?;
        let author = if authors.is_empty() && author_index == 0 { "Unknown" } else { authors.get(usize::from(author_index))?.as_str() };
        if doc.revisions.len() >= MAX_REVISIONS {
            return None;
        }
        let id = doc.revisions.len() as u32;
        doc.revisions.push(Revision::new(kind, author, date(timestamp)?));
        self.assigned.insert(key, id);
        Some(id)
    }

    pub(super) fn apply(&mut self, raw_authors: Option<&[u8]>, marks: RevisionMarks, props: &mut CharProps, doc: &mut Document) -> Option<()> {
        for (mark, kind, slot) in [(marks.insert, RevisionKind::Insert, &mut props.ins), (marks.delete, RevisionKind::Delete, &mut props.del)] {
            if mark.active != Some(true) {
                continue;
            }
            *slot = Some(self.register(raw_authors, kind, mark.author, mark.date, doc)?);
        }
        Some(())
    }

    pub(super) fn number(
        &mut self,
        raw_authors: Option<&[u8]>,
        inserted: bool,
        previous: Option<&[u8]>,
        doc: &mut Document,
    ) -> Option<Option<NumChange>> {
        if !inserted && previous.is_none() {
            return Some(None);
        }
        let (author, timestamp, original) = if let Some(previous) = previous { number_history(previous)? } else { (0, 0, String::new()) };
        let rev = self.register(raw_authors, RevisionKind::Format, author, timestamp, doc)?;
        Some(Some(NumChange { edit: From::from((rev, original)) }))
    }
}

fn number_history(record: &[u8]) -> Option<(u16, u32, String)> {
    let bytes = record.strip_prefix(&[128])?;
    if bytes.len() != 128 || bytes[0] > 1 {
        return None;
    }
    let author = u16::from_le_bytes(bytes[2..4].try_into().ok()?);
    let timestamp = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let mut label = String::new();
    if bytes[0] == 1 {
        let count = usize::from(short(bytes, 64).ok()?);
        let content = bytes.get(66..66 + 2 * count)?.as_chunks::<2>().0;
        let places = &bytes[8..17];
        let mut consumed = 0;
        for (index, unit) in content.iter().enumerate() {
            if index < consumed {
                continue;
            }
            if let Some(level) = places.iter().position(|&place| usize::from(place) == index + 1) {
                let value_position = 28 + 4 * level;
                let value = u32::from_le_bytes(bytes[value_position..value_position + 4].try_into().ok()?);
                label.push_str(&crate::lists::format(bytes[17 + level]).format(value));
            } else {
                let first = u16::from_le_bytes(*unit);
                let next = content.get(index + 1).map(|unit| u16::from_le_bytes(*unit));
                let units = [first, next.unwrap_or(0)];
                let take = if (0xd800..=0xdbff).contains(&first) && next.is_some_and(|value| (0xdc00..=0xdfff).contains(&value)) { 2 } else { 1 };
                label.push(char::decode_utf16(units.into_iter().take(take)).next()?.ok()?);
                consumed = index + take;
            }
        }
    }
    Some((author, timestamp, label))
}

fn authors(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let count = usize::from(short(bytes, 2).ok()?);
    if short(bytes, 0).ok()? != u16::MAX || short(bytes, 4).ok()? != 0 || count > MAX_AUTHORS {
        return None;
    }
    let mut tail = bytes.get(6..)?;
    let mut names = Vec::with_capacity(count);
    for _ in 0..count {
        let size = usize::from(short(tail, 0).ok()?);
        if size > 1024 {
            return None;
        }
        let (units, remaining) = tail.get(2..)?.split_at_checked(2 * size)?;
        names.push(super::text(units, true));
        tail = remaining;
    }
    if !tail.is_empty() {
        return None;
    }
    Some(names)
}

fn date(value: u32) -> Option<String> {
    let minutes = value & 63;
    let hours = (value >> 6) & 31;
    let day = (value >> 11) & 31;
    let month = (value >> 16) & 15;
    let year = 1900 + ((value >> 20) & 511);
    if day == 0 {
        return Some(String::new());
    }
    if minutes > 59 || hours > 23 || !(1..=12).contains(&month) {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:00"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn author_and_date_follow_only_the_marked_revision() {
        let data = [255, 255, 2, 0, 0, 0, 1, 0, b'A', 0, 1, 0, b'B', 0];
        let mut revisions = Revisions::default();
        let mut marks = RevisionMarks::default();
        marks.property(0x0800, &[0x81]).unwrap();
        marks.property(0x4863, &[1, 0]).unwrap();
        let timestamp = (126u32 << 20) | (12 << 16) | (25 << 11) | (13 << 6) | 4;
        marks.property(0x6864, &timestamp.to_le_bytes()).unwrap();
        let mut doc = Document::new();
        let mut props = CharProps::default();
        revisions.apply(Some(&data), marks, &mut props, &mut doc).unwrap();
        revisions.apply(Some(&data), marks, &mut props, &mut doc).unwrap();
        assert_eq!((props.del, props.ins), (Some(0), None));
        assert_eq!(doc.revisions.as_slice(), &[Revision::new(RevisionKind::Delete, "B", "2026-12-25T13:04:00")]);
        assert!(authors(&data[..data.len() - 1]).is_none());
    }
}
