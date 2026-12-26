//! Measure optional line breaks and adjust the positions after the last tab.
use super::{
    ParaLayout, SOFT_HYPHEN,
    model::ClKind,
    proof::{ProofRun, lang_at},
};
use skaf_docs_proof::{hyphen, vi};

pub(super) const HYPHENATION_ZONE: f32 = skaf_docs_model::DEFAULT_HYPHENATION_ZONE;
const COMPRESSION_LIMIT: f32 = 0.25;

pub(super) fn space_room(width: f32, count: u32, advance: f32) -> f32 {
    // Compatibility mode 15 allows more overhang on short lines.
    let allowance = 0.3337 + 0.215 / (count.max(1) as f32);
    (advance.max(0.0) * allowance).min(width * COMPRESSION_LIMIT)
}

/// Measure the original advances and then apply a running offset. No scratch
/// space proportional to the number of gaps is needed.
pub(super) fn shrink_line_spaces(
    layout: &ParaLayout,
    positions: &mut [f32],
    (base, after_tab): (usize, usize),
    end: usize,
    ink_end: f32,
    slack: f32,
) {
    if !slack.is_finite() || slack >= 0.0 {
        return;
    }
    let begin = base.max(after_tab);
    let Some(line) = layout.clusters.get(begin..end.min(layout.clusters.len())) else { return };
    let Some(coords) = positions.get_mut(begin - base..) else { return };
    let cutoff = ink_end - 0.01;
    let total = line.iter().zip(coords.iter()).filter(|(c, x)| c.kind == ClKind::Space && **x < cutoff).map(|(c, _)| c.adv).sum::<f32>();
    if !total.is_finite() || total <= 0.0 {
        return;
    }
    let factor = (-slack / total).min(COMPRESSION_LIMIT);
    let mut shift = 0.0;
    for (offset, x) in coords.iter_mut().take(end - begin).enumerate() {
        let original = *x;
        *x -= shift;
        if original < cutoff
            && let Some(gap) = line.get(offset).filter(|c| c.kind == ClKind::Space)
        {
            shift += factor * gap.adv
        }
    }
    if let Some(cursor) = coords.last_mut() {
        *cursor -= shift
    }
}

type Hyphen = (u32, u32, f32);

pub(super) fn hyphen_glyph(layout: &ParaLayout, id: u32, known: &mut Vec<Hyphen>) -> Hyphen {
    if let Some(&entry) = known.iter().find(|(key, ..)| *key == id) {
        return entry;
    }
    let mut result = (id, 0, 0.0);
    if let Some(font) = layout.styles.get(id as usize)
        && let Some(glyph) = skaf_docs_fonts::shape(&font.face, "-", &[], std::convert::identity).first()
    {
        let units = font.size / font.face.upem.max(1.0) as f32;
        result = (id, glyph.gid, glyph.x_advance as f32 * (units * font.rc.scale / 100.0));
    }
    known.push(result);
    result
}

pub(super) fn hyphenation_points(
    text: &str,
    map: impl Fn(usize) -> Option<usize>,
    layout: &ParaLayout,
    auto: bool,
    caps: bool,
    runs: &[ProofRun],
) -> Vec<u32> {
    let mut ends: Vec<_> = text.match_indices(SOFT_HYPHEN).filter_map(|(at, ch)| map(at + ch.len())).collect();
    if auto && !vi::looks_vietnamese(text) {
        let limits = hyphen::Limits::default();
        let mut cursor = 0;
        for token in text.split_inclusive(|c: char| !c.is_alphabetic() && !matches!(c, '\'' | '’')) {
            let start = cursor;
            cursor += token.len();
            let word = token.trim_end_matches(|c: char| !c.is_alphabetic() && !matches!(c, '\'' | '’'));
            let Some(initial) = word.chars().next() else { continue };
            if word.chars().nth(limits.min_word.saturating_sub(1)).is_none()
                || (!caps && !word.chars().any(|c| c.is_alphabetic() && !c.is_uppercase()))
                || word.chars().any(skaf_docs_fonts::is_rtl)
                || vi::is_vietnamese_word(word)
            {
                continue;
            }
            let size = initial.len_utf8();
            let language = map(start + size).map(|end| lang_at(runs, end.saturating_sub(size))).unwrap_or_default();
            // The proofing library gives increasing character counts. Walk
            // UTF-8 once, without building a byte-offset table per word.
            let mut offsets = word.char_indices().enumerate();
            for point in hyphen::hyphen_points_in(word, &limits, language) {
                if let Some((_, (pos, _))) = offsets.find(|(i, _)| *i == point)
                    && let Some(mapped) = map(start + pos)
                {
                    ends.push(mapped)
                }
            }
        }
    }
    if ends.is_empty() {
        return vec![];
    }
    ends.sort_unstable();
    ends.dedup();
    layout
        .clusters
        .iter()
        .enumerate()
        .filter_map(|(index, c)| (matches!(c.kind, ClKind::Text | ClKind::Marker) && ends.binary_search(&c.end).is_ok()).then_some(index as u32))
        .collect()
}
