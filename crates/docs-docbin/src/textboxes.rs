//! Bounds and shape identities for the two Word textbox subdocuments.
use crate::stream::{Source, long, short};
use skaf_docs_model::MAX_LINKED_BOXES;
use std::{collections::BTreeMap, ops::Range};

const MAX_TEXT_BOXES: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TextboxRef {
    pub header: bool,
    pub index: usize,
    pub ordinal: usize,
    pub shape_id: usize,
    pub next_shape: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
struct Span {
    shape_id: usize,
    count: usize,
    units: Range<usize>,
}

type StorySpans = Vec<Option<Span>>;

#[derive(Default)]
pub(super) struct Textboxes {
    stories: [StorySpans; 2],
}

pub(super) struct Chain {
    pub units: Range<usize>,
    pub positions: Vec<usize>,
}

impl Textboxes {
    pub fn load(source: &Source) -> Option<Self> {
        let mut result = Self::default();
        if source.legacy() {
            return Some(result);
        }
        for (slot, text, breaks) in [(0, 56, 75), (1, 58, 76)] {
            let data = source.record(text).ok()?;
            if data.is_empty() {
                continue;
            }
            let story = slot + 5;
            let base = source.lengths[..story].iter().sum::<usize>();
            let spans = parse(data, base, source.lengths[story])?;
            if spans.iter().flatten().any(|span| span.count > 1) {
                check_breaks(source.record(breaks).ok()?, &spans, base)?;
            }
            result.stories[slot] = spans;
        }
        Some(result)
    }

    pub fn chains(self, anchors: &[(usize, TextboxRef)]) -> Option<Vec<Chain>> {
        // Index each shape once. Walking a rejected chain must not revisit its
        // shapes or repeatedly scan the surrounding drawing.
        let mut available = BTreeMap::new();
        if anchors.len() > MAX_TEXT_BOXES {
            return None;
        }
        for &(position, reference) in anchors {
            if available.insert(reference.shape_id, (position, reference)).is_some() {
                return None;
            }
        }
        let mut output = Vec::new();
        for (slot, spans) in self.stories.into_iter().enumerate() {
            for (index, span) in spans.into_iter().enumerate() {
                let Some(span) = span else { continue };
                let mut positions = Vec::with_capacity(span.count);
                let mut next = Some(span.shape_id);
                while let Some(shape_id) = next {
                    let ordinal = positions.len();
                    if ordinal == MAX_LINKED_BOXES {
                        return None;
                    }
                    let (position, shape) = available.remove(&shape_id)?;
                    if shape.header != (slot == 1) || shape.index != index || shape.ordinal != ordinal {
                        return None;
                    }
                    positions.push(position);
                    // A standalone box can have a stale link to its own
                    // shape. There is no follower, so never put that link in
                    // the editor. Cycles involving any other box still fail.
                    if span.count == 1 && ordinal == 0 && shape.next_shape == Some(shape_id) {
                        break;
                    }
                    next = shape.next_shape;
                }
                // LibreOffice writes cTxbx = 1 with a single Tbkd that
                // spans the whole story, even when OfficeArt has a chain.
                if positions.is_empty() || span.count != 1 && positions.len() != span.count {
                    return None;
                }
                output.push(Chain { units: span.units, positions });
            }
        }
        available.is_empty().then_some(output)
    }

    pub fn standalone_refs(&self) -> impl Iterator<Item = TextboxRef> + '_ {
        self.stories.iter().enumerate().flat_map(|(slot, spans)| {
            spans.iter().enumerate().filter_map(move |(index, span)| {
                let span = span.as_ref()?;
                (span.count == 1).then_some(TextboxRef { header: slot == 1, index, ordinal: 0, shape_id: span.shape_id, next_shape: None })
            })
        })
    }

    pub fn complete(&self) -> bool {
        self.stories.iter().flatten().all(Option::is_none)
    }
}

fn split_plc(bytes: &[u8], size: usize) -> Option<(&[u8], &[u8])> {
    let data = bytes.len().checked_sub(4)?;
    let stride = 4 + size;
    if !data.is_multiple_of(stride) {
        return None;
    }
    let count = data / stride;
    if count == 0 || count > MAX_TEXT_BOXES {
        return None;
    }
    Some(bytes.split_at((count + 1) * 4))
}

fn parse(data: &[u8], base: usize, units: usize) -> Option<StorySpans> {
    let (positions, entries) = split_plc(data, 22)?;
    let mut cursor = long(positions, 0).ok()?;
    if cursor != 0 {
        return None;
    }
    let entries = entries.as_chunks::<22>().0;
    let mut result = Vec::with_capacity(entries.len());
    let mut shapes = 0usize;
    for (index, entry) in entries.iter().enumerate() {
        let end = long(positions, (index + 1) * 4).ok()?;
        if end < cursor {
            return None;
        }
        let reusable = short(entry, 8).ok()? != 0;
        if !reusable && index + 1 < entries.len() {
            let count = long(entry, 0).ok()?;
            shapes = shapes.checked_add(count)?;
            if shapes > MAX_TEXT_BOXES || !(1..=MAX_LINKED_BOXES).contains(&count) || end <= cursor || end > units {
                return None;
            }
            let shape_id = long(entry, 14).ok()?;
            result.push(Some(Span { shape_id, count, units: base.checked_add(cursor)?..base.checked_add(end)? }));
        } else {
            result.push(None);
        }
        cursor = end;
    }
    Some(result)
}

fn check_breaks(data: &[u8], spans: &[Option<Span>], base: usize) -> Option<()> {
    let (positions, entries) = split_plc(data, 6)?;
    let mut seen = vec![(0usize, 0usize); spans.len()];
    let entries = entries.as_chunks::<6>().0;
    for (index, entry) in entries.iter().enumerate() {
        if index + 1 == entries.len() {
            break; // The trailing guard does not identify a textbox.
        }
        let at = usize::from(short(entry, 0).ok()?);
        let start = base.checked_add(long(positions, index * 4).ok()?)?;
        let end = base.checked_add(long(positions, (index + 1) * 4).ok()?)?;
        let span = spans.get(at)?;
        if start >= end {
            return None;
        }
        let Some(span) = span else {
            // Spare FTXBXS records can occupy a range in the break table.
            continue;
        };
        let (count, previous) = &mut seen[at];
        if *count >= span.count || start != if *count == 0 { span.units.start } else { *previous } || end > span.units.end {
            return None;
        }
        *count += 1;
        *previous = end;
    }
    for (span, (count, end)) in spans.iter().zip(seen).filter_map(|(span, seen)| span.as_ref().map(|span| (span, seen))) {
        if span.count > 1 && (count != span.count || end != span.units.end) {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_self_reference_does_not_create_an_editor_cycle() {
        let shape = TextboxRef { header: true, index: 0, ordinal: 0, shape_id: 27, next_shape: Some(27) };
        let build = |count| Textboxes { stories: [vec![], vec![Some(Span { shape_id: 27, count, units: 51..68 })]] };
        let result = build(1).chains(&[(90, shape)]).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].units, 51..68);
        assert_eq!(result[0].positions, [90]);
        assert!(build(2).chains(&[(90, shape)]).is_none());
        assert!(build(1).chains(&[(90, TextboxRef { next_shape: Some(56), ..shape })]).is_none());
    }

    #[test]
    fn textbox_directory_applies_story_base_and_bounds_each_live_range() {
        let mut input: Vec<u8> = [0u32, 7, 24].into_iter().flat_map(u32::to_le_bytes).collect();
        let mut textbox = [0u8; 22];
        textbox[0] = 1;
        textbox[14..18].copy_from_slice(&1026u32.to_le_bytes());
        input.extend(textbox);
        input.extend([0; 22]);
        assert_eq!(parse(&input, 123, 8), Some(vec![Some(Span { shape_id: 1026, count: 1, units: 123..130 }), None]));
        assert_eq!(parse(&input, 0, 6), None);
        input[12..16].copy_from_slice(&257u32.to_le_bytes());
        assert_eq!(parse(&input, 0, 8), None);
    }
}
