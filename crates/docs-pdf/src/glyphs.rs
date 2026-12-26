//! Map shaped text back to its source and order the glyphs for PDF readers.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use super::paint::append_path_with_transform;
use super::{FaceRef, GlyphId, Path, PathBuilder};

type Glyph = (u32, f32, f32);
type TextSpan<'a> = (Range<usize>, &'a str);

pub(crate) fn glyph_id(id: u32) -> GlyphId {
    let valid = match id {
        0..=65535 => id,
        _ => 0,
    };
    GlyphId::new(valid)
}

pub(crate) fn glyph_outlines(face: &FaceRef, size: f32, glyphs: &[Glyph]) -> Option<Path> {
    let mut path = PathBuilder::new();
    let db = skaf_docs_fonts::FontDb::global();
    let scale = kurbo::Affine::scale(f64::from(size) / face.upem.max(1.0));
    for &(id, left, baseline) in glyphs {
        let outline = db.outline(face, id);
        let positioning = kurbo::Affine::translate((f64::from(left), f64::from(baseline))) * scale;
        append_path_with_transform(&mut path, &outline, positioning);
    }
    path.finish()
}

pub(crate) fn left_to_right(glyphs: &[Glyph]) -> bool {
    glyphs.iter().zip(glyphs.iter().skip(1)).all(|(previous, next)| previous.1 <= next.1)
}

const THAI_AM: char = '\u{0E33}';
const LAO_AM: char = '\u{0EB3}';
const THAI_NASAL: char = '\u{0E4D}';
const LAO_NASAL: char = '\u{0ECD}';
const THAI_AA: char = '\u{0E32}';
const LAO_AA: char = '\u{0EB2}';

fn combining_script(ch: char) -> bool {
    matches!(ch, '\u{0E00}'..='\u{0EFF}') || skaf_docs_fonts::is_rtl(ch)
}

#[cfg(test)]
pub(crate) fn split_clusters<'a>(
    text: &'a str,
    glyphs: &[Glyph],
    clusters: &[Range<usize>],
    cmap: &HashMap<u32, char>,
) -> (Cow<'a, str>, Vec<Range<usize>>) {
    let split = split_clusters_with_actual(text, glyphs, clusters, cmap, true);
    assert!(split.1.iter().all(|span| split.0.get(span.clone()).is_some()), "PDF cluster split returned an invalid byte range");
    (split.0, split.1)
}

/// PDF readers reconstruct combining marks and RTL words from separate glyphs.
/// Keep the logical range for other multi-glyph clusters. When tagged content
/// permits an ActualText replacement, give decomposed SARA AM pieces distinct
/// ranges without changing the text a reader extracts.
pub(crate) fn split_clusters_with_actual<'a>(
    text: &'a str,
    glyphs: &[Glyph],
    clusters: &[Range<usize>],
    cmap: &HashMap<u32, char>,
    actual_text_enabled: bool,
) -> (Cow<'a, str>, Vec<Range<usize>>, Vec<TextSpan<'a>>) {
    let mut ranges = clusters.to_vec();
    let mut actual = Vec::new();
    let mut rewritten =
        if actual_text_enabled && clusters.iter().any(|range| text.get(range.clone()).is_some_and(|slice| slice.contains([THAI_AM, LAO_AM]))) {
            Some(String::with_capacity(text.len()))
        } else {
            None
        };

    let mut copied = 0;
    let mut start = 0;
    for cluster in clusters.chunk_by(|a, b| a == b) {
        let end = start + cluster.len();
        let range = &cluster[0];
        let sub = text.get(range.clone()).unwrap_or_default();
        let positioned = glyphs.get(start..end).unwrap_or_default();
        let mapped = &mut ranges[start..end];
        if let Some(result) = rewritten.as_mut() {
            if let Some(gap) = text.get(copied..range.start) {
                result.push_str(gap);
            }
            let begins_with_vowel = sub.starts_with([THAI_AM, LAO_AM]);
            if mapped.len() > 1 && sub.contains([THAI_AM, LAO_AM]) && !begins_with_vowel {
                if let Some(span) = emit_am(sub, positioned, cmap, result, mapped) {
                    actual.push(span);
                }
            } else {
                let origin = result.len();
                result.push_str(sub);
                mapped.fill(origin..result.len());
                map_characters(sub, origin, positioned, cmap, mapped);
            }
            copied = copied.max(range.end);
        } else {
            map_characters(sub, range.start, positioned, cmap, mapped);
        }
        start = end;
    }
    let text = match rewritten {
        Some(mut result) => {
            if let Some(tail) = text.get(copied..) {
                result.push_str(tail);
            }
            Cow::Owned(result)
        }
        None => Cow::Borrowed(text),
    };
    (text, ranges, actual)
}

/// Assign character bytes atomically. Each glyph gets the earliest unused
/// occurrence of its Unicode scalar. A single unmapped glyph can take the sole
/// remaining character. Multiple missing matches keep the original cluster.
fn map_characters(sub: &str, offset: usize, glyphs: &[Glyph], cmap: &HashMap<u32, char>, output: &mut [Range<usize>]) {
    if glyphs.len() < 2 || glyphs.len() != output.len() || !sub.chars().any(combining_script) || sub.chars().count() != glyphs.len() {
        return;
    }
    if glyphs.len() <= 8 {
        map_short_cluster(sub, offset, glyphs, cmap, output);
        return;
    }
    let mut available: HashMap<char, VecDeque<usize>> = HashMap::new();
    for (start, ch) in sub.char_indices() {
        available.entry(ch).or_default().push_back(start + offset);
    }
    let mut proposal = Vec::with_capacity(glyphs.len());
    let mut unassigned = None;
    for (index, glyph) in glyphs.iter().enumerate() {
        let span = cmap.get(&glyph.0).and_then(|ch| available.get_mut(ch)?.pop_front().map(|start| start..start + ch.len_utf8()));
        if span.is_none() && unassigned.replace(index).is_some() {
            return;
        }
        proposal.push(span.unwrap_or_default());
    }
    if let Some(slot) = unassigned {
        let remainder = available.into_iter().find_map(|(ch, pending)| pending.front().map(|&start| start..start + ch.len_utf8()));
        let Some(remainder) = remainder else { return };
        proposal[slot] = remainder;
    }
    output.clone_from_slice(&proposal);
}

fn map_short_cluster(sub: &str, offset: usize, glyphs: &[Glyph], cmap: &HashMap<u32, char>, output: &mut [Range<usize>]) {
    let mut entries = [(0, '\0'); 8];
    for (entry, source) in entries.iter_mut().zip(sub.char_indices()) {
        *entry = source;
    }
    let live = &entries[..glyphs.len()];
    let mut used = 0u8;
    let mut unmatched = None;
    let mut assigned: [Range<usize>; 8] = std::array::from_fn(|_| 0..0);
    let bytes_at = |index: usize| {
        let (start, ch) = live[index];
        offset + start..offset + start + ch.len_utf8()
    };
    for (i, glyph) in glyphs.iter().enumerate() {
        let found = cmap
            .get(&glyph.0)
            .and_then(|ch| live.iter().enumerate().find_map(|(at, &(_, source))| (source == *ch && used & (1 << at) == 0).then_some(at)));
        match found {
            Some(at) => {
                used |= 1 << at;
                assigned[i] = bytes_at(at);
            }
            None if unmatched.is_none() => unmatched = Some(i),
            None => return,
        }
    }
    if let Some(slot) = unmatched {
        let Some(at) = (0..live.len()).find(|&at| used & (1 << at) == 0) else { return };
        assigned[slot] = bytes_at(at);
    }
    output.clone_from_slice(&assigned[..live.len()]);
}

fn emit_am<'a>(source: &'a str, glyphs: &[Glyph], cmap: &HashMap<u32, char>, text: &mut String, ranges: &mut [Range<usize>]) -> Option<TextSpan<'a>> {
    let origin = text.len();
    let first = source.chars().next().map_or(0, char::len_utf8);
    let glyph_char = |index| glyphs.get(index).and_then(|glyph: &Glyph| cmap.get(&glyph.0).copied());
    if let Some((vowel_at, vowel)) = source.char_indices().next_back().filter(|&(_, ch)| matches!(ch, THAI_AM | LAO_AM)) {
        let last_is_open_vowel = matches!(glyph_char(glyphs.len().saturating_sub(1)), Some(THAI_AA | LAO_AA));
        let before_vowel = &source[..vowel_at];
        let separate_marks = before_vowel.chars().count() + 2 == glyphs.len() && matches!(glyph_char(1), Some(THAI_NASAL | LAO_NASAL));
        if last_is_open_vowel && glyphs.len() == ranges.len() && glyphs.len() >= 3 && (separate_marks || vowel == LAO_AM) {
            let (nasal, open_vowel) = if vowel == LAO_AM { (LAO_NASAL, LAO_AA) } else { (THAI_NASAL, THAI_AA) };
            text.push_str(before_vowel);
            let nasal_at = text.len();
            text.push(nasal);
            let open_at = text.len();
            text.push(open_vowel);
            let open_range = open_at..text.len();
            if let [first_glyph, others @ .., last_glyph] = ranges {
                *first_glyph = origin..origin + first;
                *last_glyph = open_range;
                if separate_marks {
                    if let Some((nasal_glyph, marks)) = others.split_first_mut() {
                        *nasal_glyph = nasal_at..open_at;
                        for (slot, (i, ch)) in marks.iter_mut().zip(before_vowel.char_indices().skip(1)) {
                            *slot = origin + i..origin + i + ch.len_utf8();
                        }
                    }
                    return Some((nasal_at..text.len(), &source[vowel_at..]));
                }
                others.fill(origin + first..open_at);
                return Some((origin + first..text.len(), &source[first..]));
            }
        }
    }
    text.push_str(source);
    if let Some((head, rest)) = ranges.split_first_mut() {
        *head = origin..origin + first;
        rest.fill(origin + first..text.len());
    }
    None
}

struct Cluster {
    glyphs: Range<usize>,
    left: f32,
    source_order: i64,
    reverse: bool,
    southeast_asian: bool,
}

/// Build one descriptor per cluster so sorting uses cached direction and
/// position data, even when a long run contains many equal-x glyphs.
pub(crate) fn visual_order(text: &str, glyphs: &[Glyph], ranges: &[Range<usize>], parts: &[Range<usize>]) -> Vec<usize> {
    let mut groups = Vec::new();
    let mut first = 0;
    while let Some(&(_, x, _)) = glyphs.get(first) {
        let range = ranges.get(first);
        let mut end = first + 1;
        let mut left = x;
        while end < glyphs.len() && range.is_some() && ranges.get(end) == range {
            left = left.min(glyphs[end].1);
            end += 1;
        }
        let source = range.and_then(|r| text.get(r.clone())).unwrap_or_default();
        let reverse = source.chars().any(skaf_docs_fonts::is_rtl);
        let southeast_asian = !reverse && source.chars().any(|c| matches!(c, '\u{0E00}'..='\u{0EFF}'));
        let source_order = range.map_or(0, |r| i64::try_from(r.start).unwrap_or(i64::MAX));
        groups.push(Cluster { glyphs: first..end, left, reverse, southeast_asian, source_order: if reverse { -source_order } else { source_order } });
        first = end;
    }
    groups.sort_by(|a, b| a.left.total_cmp(&b.left).then_with(|| a.source_order.cmp(&b.source_order)));
    let mut order = Vec::with_capacity(glyphs.len());
    for group in groups {
        let beginning = order.len();
        order.extend(group.glyphs);
        let added = &mut order[beginning..];
        if group.reverse {
            added.sort_by_key(|&i| Reverse(parts.get(i).map_or(0, |span| span.start)));
        } else if group.southeast_asian {
            added.sort_by_key(|&i| parts.get(i).map_or(usize::MAX, |span| span.start));
        }
    }
    order
}

pub(crate) fn baseline(glyphs: &[Glyph]) -> Option<f32> {
    let first = glyphs.first()?.2;
    let bits = first.to_bits();
    let prefix = glyphs.iter().position(|glyph| glyph.2.to_bits() != bits);
    let Some(prefix) = prefix else { return Some(first) };
    let mut frequencies = HashMap::from([(bits, prefix)]);
    for &(_, _, y) in &glyphs[prefix..] {
        *frequencies.entry(y.to_bits()).or_default() += 1;
    }
    frequencies.into_iter().max_by_key(|&(bits, count)| (count, Reverse(bits))).map(|(bits, _)| f32::from_bits(bits))
}

/// Each glyph uses the first later byte offset greater than its own. Follow
/// already calculated successor indices to skip ranges that cannot qualify.
pub(crate) fn cluster_ends(clusters: &[usize], text_len: usize) -> Vec<usize> {
    let end = clusters.len();
    let mut successors = vec![end; end];
    for start in (0..end).rev() {
        let offset = clusters[start];
        let mut later = start + 1;
        while clusters.get(later).is_some_and(|&candidate| candidate <= offset) {
            later = successors[later];
        }
        successors[start] = later;
    }
    for index in &mut successors {
        *index = clusters.get(*index).copied().unwrap_or(text_len);
    }
    successors
}
