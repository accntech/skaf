use baya_pdf_engine::RangeStyle;
use std::ops::Range;

fn plain_range(range: Range<usize>) -> RangeStyle {
    RangeStyle {
        range,
        family: None,
        resource: None,
        size: None,
        color: None,
        underline: None,
        char_spacing: None,
        scale: None,
    }
}

fn segment(style: &RangeStyle, range: Range<usize>) -> RangeStyle {
    RangeStyle {
        range,
        ..style.clone()
    }
}

fn same_properties(a: &RangeStyle, b: &RangeStyle) -> bool {
    *a == segment(b, a.range.clone())
}

pub(super) fn compact(ranges: &mut Vec<RangeStyle>) {
    ranges.retain(|style| !style.range.is_empty() && *style != plain_range(style.range.clone()));
    ranges.sort_by_key(|style| style.range.start);
    let compacted = std::mem::take(ranges);
    for style in compacted {
        if let Some(last) = ranges.last_mut()
            && last.range.end == style.range.start
            && same_properties(last, &style)
        {
            last.range.end = style.range.end;
        } else {
            ranges.push(style);
        }
    }
}

/// Apply one property inside the selection, preserving other properties on both sides and in the selection.
pub(super) fn update_ranges(
    ranges: &mut Vec<RangeStyle>,
    selection: Range<usize>,
    mut change: impl FnMut(&mut RangeStyle),
) {
    if selection.is_empty() {
        return;
    }
    let mut position = selection.start;
    let previous = std::mem::take(ranges);
    for style in previous {
        let start = style.range.start.max(selection.start);
        let end = style.range.end.min(selection.end);
        if start >= end {
            ranges.push(style);
            continue;
        }
        if style.range.start < start {
            ranges.push(segment(&style, style.range.start..start));
        }
        if position < start {
            let mut gap = plain_range(position..start);
            change(&mut gap);
            ranges.push(gap);
        }
        let mut middle = segment(&style, start..end);
        change(&mut middle);
        ranges.push(middle);
        if style.range.end > end {
            ranges.push(segment(&style, end..style.range.end));
        }
        position = end;
    }
    if position < selection.end {
        let mut gap = plain_range(position..selection.end);
        change(&mut gap);
        ranges.push(gap);
    }
    compact(ranges);
}

/// Rebase UTF-8 ranges after one insertion, deletion, or replacement.
pub(super) fn realign(ranges: &mut Vec<RangeStyle>, before: &str, after: &str) {
    if ranges.is_empty() || before == after {
        return;
    }
    let prefix: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let suffix: usize = before[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let old_end = before.len() - suffix;
    let new_end = after.len() - suffix;
    align_edit(ranges, prefix..old_end, new_end - prefix);
}

fn align_edit(ranges: &mut Vec<RangeStyle>, replaced: Range<usize>, insertion_len: usize) {
    let start = replaced.start;
    let old_end = replaced.end;
    let new_end = start + insertion_len;
    let previous = std::mem::take(ranges);
    // Replaced characters inherit the style of the first character they replace.
    // An insertion at a boundary keeps the style preceding the caret.
    let inherited = if !replaced.is_empty() || start == 0 {
        previous.iter().find(|style| style.range.contains(&start))
    } else {
        previous
            .iter()
            .find(|style| style.range.contains(&(start - 1)))
    };
    if let Some(style) = inherited {
        ranges.push(segment(style, start..new_end));
    }
    for style in previous {
        if style.range.start < start {
            ranges.push(segment(
                &style,
                style.range.start..style.range.end.min(start),
            ));
        }
        if style.range.end > old_end {
            let a = style.range.start.max(old_end) - old_end + new_end;
            let b = style.range.end - old_end + new_end;
            ranges.push(segment(&style, a..b));
        }
    }
    compact(ranges);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats_only_the_selection_and_keeps_disjoint_properties() {
        let mut spans = vec![RangeStyle {
            size: Some(18.),
            ..plain_range(0..4)
        }];
        update_ranges(&mut spans, 2..7, |style| style.underline = Some(true));
        assert_eq!(
            spans
                .iter()
                .map(|style| (style.range.clone(), style.size, style.underline))
                .collect::<Vec<_>>(),
            vec![
                (0..2, Some(18.), None),
                (2..4, Some(18.), Some(true)),
                (4..7, None, Some(true))
            ]
        );
        update_ranges(&mut spans, 2..7, |style| style.underline = None);
        assert_eq!(
            spans,
            vec![RangeStyle {
                size: Some(18.),
                ..plain_range(0..4)
            }]
        );
    }

    #[test]
    fn edits_rebase_multibyte_styles_and_leave_untouched_words_intact() {
        let mut spans = vec![RangeStyle {
            size: Some(18.),
            ..plain_range(2..7)
        }];
        let first = "a café tail";
        let second = "a Xcafé tail";
        realign(&mut spans, first, second);
        assert_eq!(spans[0].range, 3..8);
        realign(&mut spans, second, "a X猫é tail");
        assert_eq!(spans[0].range, 3..8);
        let mut spans = vec![RangeStyle {
            underline: Some(true),
            ..plain_range(1..5)
        }];
        realign(&mut spans, "a猫b", "a猫!b");
        assert_eq!(spans[0].range, 1..6);
    }
}
