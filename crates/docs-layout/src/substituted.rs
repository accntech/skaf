//! Associate drawn text with the fonts requested by its paragraph.

use std::collections::{HashMap, HashSet};

use skaf_docs_fonts::{FaceRef, word::CORE_METRIC_FONTS};

use crate::{DocLayout, Page, ParaLayout, Placed, para::Line};

/// Maximum number of distinct requested-family and drawn-face pairs reported for a layout.
pub const MAX_SUBSTITUTED: usize = 1024;

const CORE_COUNT: usize = CORE_METRIC_FONTS.len();

#[derive(Clone, Debug, Default)]
pub(crate) struct FontNotices {
    faces: [Option<FaceRef>; CORE_COUNT],
    pub(crate) substituted_mask: u64,
}

impl FontNotices {
    pub(crate) fn add_metric(&mut self, notice: Option<&(&str, FaceRef)>) {
        if let Some((family, face)) = notice
            && let Some(slot) = CORE_METRIC_FONTS.iter().position(|name| name == family)
        {
            self.faces[slot].get_or_insert_with(|| face.clone());
        }
    }

    /// Keep the first drawn face per family. Only acquire a reference when
    /// that family actually contributes a new face to the result.
    fn take_missing(&mut self, other: &Self) -> usize {
        let mut acquired = 0;
        for (dest, source) in self.faces.iter_mut().zip(&other.faces) {
            if dest.is_none()
                && let Some(face) = source
            {
                *dest = Some(face.clone());
                acquired += 1;
            }
        }
        acquired
    }

    pub(crate) fn include(&mut self, sets: &[FontNotices], stamp: u32) {
        if stamp < INDEX_TAG {
            self.substituted_mask |= u64::from(stamp);
        } else if let Some(source) = indirect(sets, stamp) {
            self.substituted_mask |= source.substituted_mask;
            self.take_missing(source);
        }
    }
}

// A cluster stores either the low 31 bits of a raw substitution mask or
// an index into a paragraph's shared set table. The high bit distinguishes them.
const INDEX_TAG: u32 = 0x8000_0000;

#[derive(Eq, Hash, PartialEq)]
struct NoticeKey {
    families: [Option<u32>; CORE_COUNT],
    mask: u64,
}

#[derive(Default)]
pub(crate) struct FontNoticeIndex {
    pub(crate) sets: Vec<FontNotices>,
    lookup: HashMap<NoticeKey, u32>,
}

impl FontNoticeIndex {
    pub(crate) fn insert(&mut self, notices: FontNotices) -> u32 {
        let mask = notices.substituted_mask;
        if mask < u64::from(INDEX_TAG) && notices.faces.iter().all(Option::is_none) {
            return mask as u32;
        }
        let families = notices.faces.each_ref().map(|face| face.as_ref().map(|face| face.id()));
        let key = NoticeKey { families, mask };
        match self.lookup.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let Ok(offset) = u32::try_from(self.sets.len()) else { return 0 };
                if offset >= INDEX_TAG {
                    return 0;
                }
                let stamp = offset | INDEX_TAG;
                self.sets.push(notices);
                entry.insert(stamp);
                stamp
            }
        }
    }
}

fn indirect(sets: &[FontNotices], stamp: u32) -> Option<&FontNotices> {
    sets.get(stamp.checked_sub(INDEX_TAG)? as usize)
}

fn mask_at(sets: &[FontNotices], stamp: u32) -> u64 {
    if stamp >= INDEX_TAG { indirect(sets, stamp).map_or(0, |notice| notice.substituted_mask) } else { stamp.into() }
}

struct ParagraphPiece<'a> {
    para: &'a ParaLayout,
    lines: &'a [Line],
    label: Option<(usize, u32)>,
}

impl ParagraphPiece<'_> {
    fn stamps(&self, i: usize, line: &Line) -> impl Iterator<Item = u32> {
        let label = self.label.filter(|(row, _)| *row == i).map(|(_, stamp)| stamp);
        let clusters = self.para.clusters.get(line.c0..line.c1).unwrap_or_default();
        label.into_iter().chain(clusters.iter().map(|cluster| cluster.font_notice))
    }
}

fn paragraphs(pages: &[Page]) -> impl Iterator<Item = ParagraphPiece<'_>> {
    // Keep only pending siblings when entering a clip. A single-child chain
    // requires no saved stack frame even when it is thousands of levels deep.
    let mut groups = pages.iter().flat_map(|p| [&p.items[..], &p.header[..], &p.footer[..]]);
    let mut rest: &[Placed] = &[];
    let mut siblings = Vec::new();
    std::iter::from_fn(move || {
        loop {
            let Some((item, next)) = rest.split_first() else {
                rest = siblings.pop().or_else(|| groups.next())?;
                continue;
            };
            rest = next;
            match item {
                Placed::Clip { items, .. } if !items.is_empty() => {
                    if !rest.is_empty() {
                        siblings.push(rest);
                    }
                    rest = items;
                }
                Placed::Lines { para, l0, l1, .. } => {
                    let Some(lines) = para.lines.get(*l0..*l1).filter(|lines| !lines.is_empty()) else { continue };
                    let label = para.label.as_ref().and_then(|label| {
                        let offset = para.label_line().checked_sub(*l0)?;
                        (offset < lines.len()).then_some((offset, label.font_notice))
                    });
                    return Some(ParagraphPiece { para, lines, label });
                }
                _ => {}
            }
        }
    })
}

impl DocLayout {
    /// Find the first drawn substitute for each core family, sorted by family name.
    pub fn metric_font_notices_on(pages: &[Page]) -> Vec<(&'static str, FaceRef)> {
        let mut selected = FontNotices::default();
        let mut missing = CORE_COUNT;
        'pages: for piece in paragraphs(pages).filter(|piece| !piece.para.font_notices.is_empty()) {
            let table = &piece.para.font_notices;
            for (i, line) in piece.lines.iter().enumerate() {
                for entry in piece.stamps(i, line).filter_map(|stamp| indirect(table, stamp)) {
                    missing -= selected.take_missing(entry);
                    if missing == 0 {
                        break 'pages;
                    }
                }
            }
        }
        let mut found: Vec<_> =
            CORE_METRIC_FONTS.into_iter().zip(selected.faces).filter_map(|(family, face)| face.map(|face| (family, face))).collect();
        found.sort_unstable_by_key(|(family, _)| *family);
        found
    }

    /// Report each substituted font and drawing face once in the order first seen.
    ///
    /// The layout contributes its body, headers, footers and nested paragraph
    /// pieces. Labels drawn directly in a chart or diagram do not report fonts.
    pub fn substituted_fonts(&self) -> Vec<(String, FaceRef)> {
        let mut out = Vec::new();
        self.visit_substitutions(|name, face| out.push((name.to_owned(), face.clone())));
        out
    }

    /// Report borrowed names and drawing faces to callers that only need
    /// to aggregate the substitutions. No temporary owned list is created.
    pub fn visit_substitutions(&self, visit: impl FnMut(&str, &FaceRef)) {
        Self::visit_on(&self.pages, visit);
    }

    /// Report font substitutions from the selected output pages.
    pub fn substituted_fonts_on(pages: &[Page]) -> Vec<(String, FaceRef)> {
        let mut out = Vec::new();
        Self::visit_on(pages, |name, face| out.push((name.to_owned(), face.clone())));
        out
    }

    fn visit_on(pages: &[Page], mut visit: impl FnMut(&str, &FaceRef)) {
        let mut seen = HashSet::new();
        for piece in paragraphs(pages) {
            let substitutions = &piece.para.substituted;
            if substitutions.is_empty() {
                continue;
            }
            // Once a pair is processed, any later use in this piece names
            // the same face. Exclude its bit from subsequent line scans.
            let mut remaining = u64::MAX >> (64 - substitutions.len().min(64));
            let table = &piece.para.font_notices;
            for (i, line) in piece.lines.iter().enumerate() {
                let mut mask = 0;
                for stamp in piece.stamps(i, line) {
                    mask |= mask_at(table, stamp) & remaining;
                    if mask == remaining {
                        break;
                    }
                }
                remaining &= !mask;
                while mask != 0 {
                    let bit = mask.trailing_zeros() as usize;
                    mask &= mask - 1;
                    let (requested, drawn) = &substitutions[bit];
                    if seen.insert((requested.as_str(), drawn.id())) {
                        visit(requested, drawn);
                        if seen.len() == MAX_SUBSTITUTED {
                            return;
                        }
                    }
                }
                if remaining == 0 {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
