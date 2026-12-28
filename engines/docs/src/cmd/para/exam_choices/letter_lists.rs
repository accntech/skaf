use std::{collections::HashMap, ops::Range};

use document::{
    Document, StoryRef,
    numbering::{Counters, NumberingIndex},
    props::NumRef,
};

use super::{Marker, label, letter_format, numbering};

struct Entry {
    reference: NumRef,
    section: usize,
    marker: String,
}

pub(super) struct LetterLists<'a> {
    numbers: NumberingIndex<'a>,
    lists: HashMap<u32, Vec<Entry>>,
    positions: HashMap<usize, (u32, usize)>,
}

impl<'a> LetterLists<'a> {
    pub(super) fn build(doc: &'a Document) -> Self {
        let mut index = Self { numbers: NumberingIndex::new(&doc.numbering), lists: HashMap::new(), positions: HashMap::new() };
        let mut counters = Counters::default();
        let mut section = 0;
        doc.visit_paragraphs(StoryRef::Body, |path, p| {
            if let Some(reference) = numbering(doc, p)
                && let Some(template) = index.numbers.abstract_of(reference.num())
                && let Some((marker, level)) = counters.next_label_indexed(&index.numbers, reference.num(), reference.level())
            {
                let entries = index.lists.entry(template.id).or_default();
                if let [block] = path
                    && letter_format(level.format)
                {
                    index.positions.insert(*block as usize, (template.id, entries.len()));
                }
                entries.push(Entry { reference, section, marker });
            }
            if p.section.is_some() {
                counters.section_break(&doc.numbering);
                section += 1;
            }
        });
        index
    }

    pub(super) fn choices(&self, reference: NumRef, source: Range<usize>) -> Option<(Vec<&str>, bool)> {
        let (id, first) = *self.positions.get(&source.start)?;
        let entries = self.lists.get(&id)?;
        let end = first + source.len();
        let mut punctuation = None;
        let mut markers = Vec::with_capacity(source.len());
        for (ordinal, entry) in entries.get(first..end)?.iter().enumerate() {
            let marker = entry.marker.trim();
            if marker.len() != 2 {
                return None;
            }
            let (Marker::Letter(index, mark), _) = label(marker)? else { return None };
            if entry.reference != reference || usize::from(index) != ordinal || *punctuation.get_or_insert(mark) != mark {
                return None;
            }
            markers.push(marker);
        }

        let compact = entries.get(end).is_none_or(|next| {
            let Some(list) = self.numbers.num(reference.num()) else { return false };
            if next.section != entries[first].section
                && self.numbers.abstract_of(reference.num()).is_some_and(|template| template.restart_after_section_break)
            {
                // A section break resets the counters, but preserves which
                // start overrides the removed choices already consumed.
                return !list.start_overrides.iter().any(|&(depth, _)| depth <= reference.level());
            }
            let Some(parent) = reference.level().checked_sub(1) else { return false };
            // The preceding parent initialized the ancestor counters. The
            // following parent must clear every level the choices can affect.
            next.reference.level() == parent
                && !list.start_overrides.iter().any(|&(depth, _)| depth == reference.level())
                && first
                    .checked_sub(1)
                    .and_then(|i| entries.get(i))
                    .is_some_and(|previous| previous.section == entries[first].section && previous.reference.level() == parent)
                && (reference.level()..9)
                    .filter_map(|depth| self.numbers.level(next.reference.num(), depth))
                    .all(|child| child.restart && child.restart_after.is_none_or(|depth| depth > parent))
        });
        Some((markers, compact))
    }
}
