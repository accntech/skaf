//! Report visible characters whose shaped glyph is missing at export time.
use crate::{
    DocLayout,
    display::{DisplayOptions, Draw, page_display},
    para::draws_something,
};
use skaf_docs_fonts::{FaceRef, ShapedGlyph};
use skaf_docs_model::{Document, Watermark};
use std::{
    collections::{BTreeMap, HashMap},
    ops::{Range, RangeInclusive},
};
mod metafile;
pub use metafile::{MetafileTextLayout, MetafileTextRun, MetafileTextSpan, layout_metafile_text, metafile_text_run};

pub const MAX_MISSING_GLYPHS: usize = 256;

#[derive(Default, Debug, Clone, Eq, PartialEq)]
pub struct MissingGlyphs {
    /// First distinct characters observed, sorted by code point with occurrence counts.
    pub chars: Vec<(char, u64)>,
    /// Number of distinct missing characters, including those omitted from the preview.
    pub total: usize,
    pub truncated: bool,
    pub(crate) seen: Option<Box<CodePointSet>>,
}

/// Allocate only the planes in which unlisted characters occur. Keep the
/// full membership set after overflow so combining page ranges stays exact.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CodePointSet {
    pages: BTreeMap<u16, Box<[u64; 64]>>,
    count: usize,
}
impl CodePointSet {
    fn add(&mut self, ch: char) {
        let value = ch as usize;
        let page = self.pages.entry((value >> 12) as u16).or_insert_with(|| Box::new([0; 64]));
        let word = &mut page[(value >> 6) & 63];
        let mask = 1u64 << (value & 63);
        if *word & mask == 0 {
            self.count += 1;
            *word |= mask;
        }
    }
    fn absorb(&mut self, other: Self) {
        for (key, page) in other.pages {
            if let Some(existing) = self.pages.get_mut(&key) {
                for (to, from) in existing.iter_mut().zip(page.iter()) {
                    self.count += (*from & !*to).count_ones() as usize;
                    *to |= *from;
                }
            } else {
                self.count += page.iter().map(|bits| bits.count_ones() as usize).sum::<usize>();
                self.pages.insert(key, page);
            }
        }
    }
}

#[derive(Default)]
struct Counts {
    entries: BTreeMap<char, u64>,
    all: Option<Box<CodePointSet>>,
}
impl Counts {
    fn membership(&mut self) -> &mut CodePointSet {
        self.all.get_or_insert_with(|| {
            let mut result = Box::<CodePointSet>::default();
            for ch in self.entries.keys() {
                result.add(*ch);
            }
            result
        })
    }
    fn record(&mut self, ch: char, n: u64) {
        if let Some(slot) = self.entries.get_mut(&ch) {
            *slot = slot.saturating_add(n);
        } else if self.entries.len() >= MAX_MISSING_GLYPHS || self.all.is_some() {
            self.membership().add(ch);
        } else {
            self.entries.insert(ch, n);
        }
    }
    fn finish(self) -> MissingGlyphs {
        let total = self.all.as_ref().map_or(self.entries.len(), |index| index.count);
        MissingGlyphs { total, truncated: self.all.is_some(), seen: self.all, chars: self.entries.into_iter().collect() }
    }
}
impl MissingGlyphs {
    pub fn is_empty(&self) -> bool {
        !self.truncated && self.chars.is_empty()
    }
    pub fn from_listed(chars: Vec<(char, u64)>) -> Self {
        Self { total: chars.len(), chars, ..Self::default() }
    }
    pub fn merge(&mut self, other: Self) {
        let mut combined = Counts { entries: self.chars.drain(..).collect(), all: self.seen.take() };
        for (ch, n) in other.chars {
            combined.record(ch, n);
        }
        if let Some(extra) = other.seen {
            combined.membership().absorb(*extra);
        }
        let truncated = self.truncated || other.truncated;
        *self = combined.finish();
        self.truncated |= truncated;
    }
}

pub fn watermark_run(mark: &Watermark, max_chars: usize) -> Option<(FaceRef, String, Vec<ShapedGlyph>)> {
    if mark.typography.text.trim().is_empty() {
        return None;
    }
    let face = skaf_docs_fonts::word::resolve(&mark.typography.font, false, false).face;
    let end = mark.typography.text.char_indices().nth(max_chars).map_or(mark.typography.text.len(), |(byte, _)| byte);
    let shown = mark.typography.text[..end].to_owned();
    let shapes = skaf_docs_fonts::shape(&face, &shown, &[], std::convert::identity);
    Some((face, shown, shapes))
}

pub fn missing_watermark_glyphs(mark: &Watermark, max_chars: usize) -> MissingGlyphs {
    let Some((face, text, glyphs)) = watermark_run(mark, max_chars) else { return MissingGlyphs::default() };
    let mut freqs = Counts::default();
    examine(&face, glyphs.iter().map(|g| g.gid), &text, &cluster_ranges(&text, &glyphs), |ch| freqs.record(ch, 1));
    freqs.finish()
}

fn examine(face: &FaceRef, ids: impl ExactSizeIterator<Item = u32>, text: &str, ranges: &[Range<usize>], mut add: impl FnMut(char)) {
    if ranges.is_empty() {
        if text.chars().count() == ids.len() {
            for (id, ch) in ids.zip(text.chars()) {
                if id == 0 && draws_something(ch) {
                    add(ch);
                }
            }
        }
        return;
    }
    for (id, range) in ids.zip(ranges) {
        if id != 0 {
            continue;
        }
        let Some(fragment) = text.get(range.clone()) else { continue };
        let printable = fragment.chars().filter(|&ch| draws_something(ch));
        let mut failed = false;
        for ch in printable.clone().filter(|&ch| !face.covers(ch)) {
            failed = true;
            add(ch);
        }
        // Even if the face covers each scalar, shaping can fail for the combination.
        if !failed {
            printable.for_each(&mut add);
        }
    }
}

#[derive(Default)]
struct Scan {
    missing: Counts,
    // Repeating a diagram should not retain decoded drawings, fonts or strings.
    graphics: HashMap<String, Box<[char]>>,
    retained: usize,
}
impl Scan {
    fn image(&mut self, doc: &Document, name: &str) {
        if let Some(found) = self.graphics.get(name) {
            for &ch in found.iter() {
                self.missing.record(ch, 1);
            }
            return;
        }
        let Some(data) = doc.media.get(name) else { return };
        if !skaf_docs_metafile::is_metafile(data) {
            return;
        }
        let Ok(picture) = skaf_docs_metafile::parse(data) else { return };
        if !picture.has_size() {
            return;
        }
        const BUDGET: usize = 1024 * 1024;
        let mut remaining = BUDGET.saturating_sub(self.retained).checked_sub(name.len());
        let mut found = Vec::new();
        for item in &picture.items {
            let skaf_docs_metafile::Item::Text(text) = item else { continue };
            let run = metafile_text_run(text);
            if !run.spans.iter().any(|span| span.glyphs.iter().any(|g| g.gid == 0)) || run.layout(text).is_none() {
                continue;
            }
            let offsets = run.spans.iter().flat_map(|span| span.glyphs.iter().map(|g| g.cluster));
            let ranges = source_ranges(&text.text, offsets);
            let mut rest = ranges.as_slice();
            for part in run.spans {
                let (slice, tail) = rest.split_at(part.glyphs.len());
                rest = tail;
                examine(&part.face, part.glyphs.iter().map(|g| g.gid), &text.text, slice, |ch| {
                    self.missing.record(ch, 1);
                    remaining = remaining.and_then(|n| n.checked_sub(size_of::<char>()));
                    if remaining.is_some() {
                        found.push(ch);
                    }
                });
            }
        }
        if let Some(left) = remaining
            && self.graphics.len() < 4096
        {
            self.retained = BUDGET - left;
            self.graphics.insert(name.to_owned(), found.into_boxed_slice());
        }
    }

    fn inspect(&mut self, doc: &Document, items: &[Draw]) {
        let mut rest = Vec::new();
        let mut current = items.iter();
        loop {
            match current.next() {
                Some(Draw::Image { media, .. }) => self.image(doc, media),
                Some(Draw::Glyphs { glyphs, text, ranges, face, .. }) => {
                    examine(face, glyphs.iter().map(|g| g.0), text, ranges, |ch| self.missing.record(ch, 1));
                }
                Some(Draw::Clip { items, .. } | Draw::Figure { draws: items, .. } | Draw::Rotated { items, .. } | Draw::Turned { items, .. }) => {
                    if current.len() != 0 {
                        rest.push(current);
                    }
                    current = items.iter();
                }
                Some(_) => (),
                None => match rest.pop() {
                    Some(next) => current = next,
                    None => break,
                },
            }
        }
    }
}

impl DocLayout {
    pub fn missing_glyphs(&self, doc: &Document, opts: &DisplayOptions, pages: Option<RangeInclusive<usize>>) -> MissingGlyphs {
        let mut scan = Scan::default();
        let (start, stop) = pages.map_or((0, self.pages.len()), |bounds| (*bounds.start(), bounds.end().saturating_add(1).min(self.pages.len())));
        for page in self.pages.get(start..stop).unwrap_or_default() {
            scan.inspect(doc, &page_display(doc, page, opts));
            if let Some(background) = &doc.settings.page_picture {
                scan.image(doc, &background.image.media);
            }
        }
        scan.missing.finish()
    }
}

/// Find each glyph's source bytes. Ordered clusters, including repeated
/// cluster IDs for combining marks, need only a reverse pass over the run.
pub(crate) fn cluster_ranges(text: &str, glyphs: &[ShapedGlyph]) -> Vec<Range<usize>> {
    source_ranges(text, glyphs.iter().map(|g| g.cluster))
}

fn source_ranges(text: &str, offsets: impl DoubleEndedIterator<Item = usize> + Clone) -> Vec<Range<usize>> {
    let end = text.len();
    let mut result = Vec::with_capacity(offsets.size_hint().0);
    let mut next = end;
    let mut past = end;
    for byte in offsets.clone().rev() {
        let start = byte.min(end);
        if start > next || !text.is_char_boundary(start) {
            // Nonmonotone or malformed input still needs an interval for
            // every glyph. Use only valid source offsets as break points.
            result.clear();
            let mut ordered: Vec<_> = offsets.clone().map(|byte| byte.min(end)).filter(|&i| text.is_char_boundary(i)).collect();
            ordered.sort_unstable();
            ordered.dedup();
            for byte in offsets {
                let from = text.floor_char_boundary(byte.min(end));
                let to = ordered.binary_search(&from).ok().and_then(|i| ordered.get(i + 1)).copied().unwrap_or(end);
                result.push(from..to);
            }
            return result;
        }
        if start != next {
            past = next;
            next = start;
        }
        result.push(start..past);
    }
    result.reverse();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cluster_intervals_cover_merged_reverse_and_split_scalars() {
        let glyph = |cluster| ShapedGlyph { gid: 1, cluster, x_advance: 1, offset: [0; 2] };
        for (keys, expected) in
            [([0, 0, 2, 3], [0..2, 0..2, 2..3, 3..7]), ([3, 2, 2, 0], [3..7, 2..3, 2..3, 0..2]), ([1, 3, 9, 0], [0..3, 3..7, 7..7, 0..3])]
        {
            assert_eq!(cluster_ranges("é1🙂", &keys.map(glyph)), expected);
        }
    }
    #[test]
    fn merging_truncated_reports_counts_overlaps_once() {
        let summary = |start| {
            let mut counts = Counts::default();
            for ch in (start..start + 512).filter_map(char::from_u32) {
                counts.record(ch, 1);
            }
            counts.finish()
        };
        let mut combined = summary(64u32);
        combined.merge(summary(192));
        assert_eq!(combined.total, 640);
        assert_eq!(combined.chars.len(), MAX_MISSING_GLYPHS);
        assert_eq!(combined.chars[128].1, 2);
    }
}
