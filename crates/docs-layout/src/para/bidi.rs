//! Bidirectional text levels and the placement of visual clusters on a line.

use unicode_bidi::{BidiClass, BidiClass::*, Level, ParagraphBidiInfo, bidi_class};

use super::{
    ParaLayout,
    model::{ClKind, Line, VisCl},
};

#[derive(Clone, Copy)]
pub(super) enum Dir<'a> {
    Para,
    Own(&'a [u8]),
    Guess,
}

pub(super) use skaf_docs_fonts::strong_rtl;

pub fn bidi_levels(text: &str, rtl: bool) -> Vec<u8> {
    let base = if rtl {
        Level::rtl()
    } else {
        // ASCII has no directional characters that require Unicode bidi.
        if text.is_ascii() || !text.chars().any(skaf_docs_fonts::is_rtl) {
            return Vec::new();
        }
        Level::ltr()
    };
    let info = ParagraphBidiInfo::new(text, Some(base));
    let mut levels: Vec<_> = info.levels.into_iter().map(|level| level.number()).collect();
    preserve_latin(text, base.number(), &mut levels);
    levels
}

fn is_break(class: BidiClass) -> bool {
    matches!(class, R | AL | B | S | LRE | RLE | LRO | RLO | PDF | LRI | RLI | FSI | PDI)
}

fn preserve_latin(text: &str, base: u8, levels: &mut [u8]) {
    let mut start = 0;
    let mut controls = 0u32;
    let mut after_rtl = false;
    for (offset, ch) in text.char_indices() {
        let class = bidi_class(ch);
        if is_break(class) {
            normalize_segment(&text[start..offset], &mut levels[start..offset], base, controls > 0, after_rtl);
            start = offset + ch.len_utf8();
            after_rtl = matches!(class, R | AL);
            controls = match class {
                LRE | RLE | LRO | RLO | LRI | RLI | FSI => controls.saturating_add(1),
                PDF | PDI => controls.saturating_sub(1),
                B => 0,
                _ => controls,
            };
        }
    }
    normalize_segment(&text[start..], &mut levels[start..], base, controls > 0, after_rtl);
}

fn is_sentence_stop(ch: char) -> bool {
    matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | '…' | '،' | '؛' | '؟')
}

fn is_prefix_separator(ch: char) -> bool {
    matches!(ch, '-' | '/' | '\u{2010}'..='\u{2014}' | '\u{2212}')
}

/// Keep the interior of an ordinary Latin phrase together across neutral
/// punctuation and numerals. Explicit direction controls still take priority.
fn normalize_segment(text: &str, levels: &mut [u8], base: u8, embedded: bool, after_rtl: bool) {
    let mut first_latin = None;
    let mut previous_space = 0;
    let mut last_core_end = 0;
    let mut following_space = None;
    for (offset, ch) in text.char_indices() {
        let end = offset + ch.len_utf8();
        match bidi_class(ch) {
            L => {
                first_latin.get_or_insert(offset);
                last_core_end = end;
                following_space = None;
            }
            EN | AN => {
                last_core_end = end;
                following_space = None;
            }
            WS => {
                if first_latin.is_none() {
                    previous_space = end;
                }
                following_space.get_or_insert(offset);
            }
            _ => {}
        }
    }
    let Some(first_latin) = first_latin else { return };
    let adjacent = after_rtl && previous_space == 0;
    let start = previous_space
        + text[previous_space..first_latin]
            .char_indices()
            .find(|&(_, ch)| !(is_sentence_stop(ch) || adjacent && (matches!(bidi_class(ch), NSM | BN) || is_prefix_separator(ch))))
            .map_or(first_latin - previous_space, |(offset, _)| offset);
    let end = text[..following_space.unwrap_or(text.len())].trim_end_matches(is_sentence_stop).len().max(last_core_end);
    let body = &text[start..end];

    let same_level = levels[first_latin];
    let mut has_numeral = false;
    for (offset, ch) in body.char_indices() {
        match bidi_class(ch) {
            L if levels[start + offset] != same_level => return,
            EN | AN => has_numeral = true,
            _ => {}
        }
    }
    if base == 1 && !has_numeral {
        return;
    }
    let left_marks = body.char_indices().find(|&(_, ch)| bidi_class(ch) != NSM).map_or(body.len(), |(offset, _)| offset);
    levels[start + left_marks..end].fill(same_level);
    if embedded || same_level > base + 1 {
        return;
    }

    let paragraph_neutral = |ch| matches!(bidi_class(ch), WS | ON | CS | ES | ET | BN);
    let left = &text[..start];
    let attached = if after_rtl { left.char_indices().find(|&(_, ch)| bidi_class(ch) != NSM).map_or(left.len(), |(offset, _)| offset) } else { 0 };
    let remaining = &left[attached..];
    let left_keep = remaining.trim_end_matches(|ch| paragraph_neutral(ch) || previous_space == 0 && bidi_class(ch) == NSM).len();
    levels[attached + left_keep..start].fill(base);
    let tail = &text[end..];
    let right_run = tail.len() - tail.trim_start_matches(paragraph_neutral).len();
    levels[end..end + right_run].fill(base);
}

/// Unicode L2 operates on contiguous runs at each level above the lowest
/// odd level. Reversing deeper runs cannot move an item across a shallower
/// boundary, so these intervals can be found directly in the input levels.
pub fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<_> = (0..levels.len()).collect();
    let mut present = [false; 256];
    let mut odd = None;
    for &level in levels {
        present[usize::from(level)] = true;
        if level & 1 == 1 {
            odd = Some(odd.map_or(level, |lowest: u8| lowest.min(level)));
        }
    }
    let Some(odd) = odd else { return order };
    let lowest = usize::from(odd);
    let mut levels_used = (lowest..present.len()).rev().filter(|&index| present[index]).peekable();
    while let Some(level) = levels_used.next() {
        let next = levels_used.peek().copied().unwrap_or(lowest - 1);
        if (level - next).is_multiple_of(2) {
            continue;
        }
        let threshold = level as u8;
        let mut offset = 0;
        for run in levels.split(|&value| value < threshold) {
            order[offset..offset + run.len()].reverse();
            offset += run.len() + 1;
        }
    }
    order
}

pub(super) fn even_row(row: &mut [Line]) -> f32 {
    let height = row.iter().fold(0.0_f32, |max, line| max.max(line.height));
    for line in row {
        let shift = height - line.height;
        line.height = height;
        line.baseline += shift;
    }
    height
}

pub(super) fn reorder_line(paragraph: &ParaLayout, line: &mut Line, width: f32) {
    if line.rtl {
        (line.left, line.right) = (width - line.right, width - line.left);
    }
    let count = line.c1.saturating_sub(line.c0);
    if count == 0 {
        if line.rtl {
            for x in &mut line.xs {
                *x = width - *x;
            }
        }
        return;
    }

    let base = u8::from(line.rtl);
    let mut trailing = true;
    let mut levels = vec![base; count];
    for (index, level) in levels.iter_mut().enumerate().rev() {
        let cluster = paragraph.clusters.get(line.c0 + index);
        let kind = cluster.map(|item| item.kind);
        match kind {
            Some(ClKind::Tab | ClKind::LineBreak) => trailing = true,
            Some(ClKind::Space | ClKind::PageBreak | ClKind::ColumnBreak | ClKind::Marker) if trailing => {}
            _ => {
                trailing = false;
                *level = cluster.and_then(|item| paragraph.bidi_levels.get(item.start)).copied().unwrap_or(base);
            }
        }
    }
    if !line.rtl && levels.iter().all(|level| *level == 0) {
        return;
    }

    let mut widths: Vec<_> = line.xs.windows(2).take(count).map(|pair| pair[1] - pair[0]).collect();
    widths.resize(count, 0.);
    widths[count - 1] -= line.hyphen.map_or(0., |(_, _, advance)| advance);
    let logical_start = line.xs.first().copied().unwrap_or_default();
    let mut pen = if line.rtl { width - logical_start - widths.iter().sum::<f32>() } else { logical_start };
    line.vis.resize(count, VisCl::at(0., 0., base));
    for index in visual_order(&levels) {
        let w = widths[index];
        line.vis[index] = VisCl::at(pen, w, levels[index]);
        pen += w;
    }
    let stop = line.end_x();
    line.xs.clear();
    line.xs.extend(line.vis.iter().map(|cluster| cluster.x));
    line.xs.push(stop);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_level_bands_can_be_collapsed_without_changing_visual_order() {
        assert_eq!(visual_order(&[0, 7, 7, 0]), [0, 2, 1, 3]);
        assert_eq!(visual_order(&[0, 7, 9, 9, 7, 0]), [0, 4, 3, 2, 1, 5]);
        assert_eq!(visual_order(&[0, 6, 6, 0]), [0, 1, 2, 3]);
    }
}
