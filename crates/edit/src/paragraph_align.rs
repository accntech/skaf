//! Sparse alignment overrides indexed by hard line breaks.
use crate::added::Align;
use std::ops::{Range, RangeInclusive};

pub fn count(text: &str) -> usize {
    text.split('\n').count()
}

fn separators(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&x| x == b'\n').count()
}

/// Accept arbitrary byte offsets, even those inside a multibyte scalar.
pub fn selected(text: &str, range: Range<usize>) -> RangeInclusive<usize> {
    let bytes = text.as_bytes();
    let lo = range.start.min(bytes.len());
    let hi = range.end.saturating_sub(1).clamp(lo, bytes.len());
    let first = separators(&bytes[..lo]);
    first..=first + separators(&bytes[lo..hi])
}
pub fn align_of(overrides: &[Option<Align>], i: usize, base: Align) -> Align {
    match overrides.get(i) {
        Some(Some(a)) => *a,
        _ => base,
    }
}
fn compact(mut v: Vec<Option<Align>>) -> Vec<Option<Align>> {
    v.truncate(v.iter().rposition(Option::is_some).map_or(0, |i| i + 1));
    v
}
pub fn tidy(mut entries: Vec<Option<Align>>, base: Align) -> Vec<Option<Align>> {
    entries.iter_mut().filter(|v| **v == Some(base)).for_each(|v| *v = None);
    compact(entries)
}
pub fn set(entries: &[Option<Align>], count: usize, which: RangeInclusive<usize>, value: Align, base: Option<Align>) -> Vec<Option<Align>> {
    let mut result = entries[..count.min(entries.len())].to_vec();
    let start = *which.start();
    let stop = which.end().saturating_add(1).min(count);
    if start < stop && !which.is_empty() {
        if result.len() < stop {
            result.resize(stop, None)
        }
        result[start..stop].fill(Some(value))
    }
    match base {
        None => compact(result),
        Some(a) => tidy(result, a),
    }
}

pub fn remap(old: &str, new: &str, entries: &[Option<Align>]) -> Vec<Option<Align>> {
    remap_at(old, new, entries, None)
}
/// Match whole rows from both ends without materializing two lists of borrowed lines.
/// Repeated identical rows can match either end. The caret disambiguates them.
pub fn remap_at(old: &str, new: &str, entries: &[Option<Align>], caret: Option<usize>) -> Vec<Option<Align>> {
    if old == new || entries.is_empty() {
        return entries.to_vec();
    }
    let before = count(old);
    let after = count(new);
    let shared = before.min(after);
    let mut head = old.split('\n').zip(new.split('\n')).take_while(|(a, b)| a == b).count();
    let common_tail = old.rsplit('\n').zip(new.rsplit('\n')).take_while(|(a, b)| a == b).count();
    if let Some(pos) = caret.filter(|_| head + common_tail >= shared) {
        let prefix = &new.as_bytes()[..pos.min(new.len())];
        let cursor = separators(prefix) + usize::from(pos != 0 && (pos > new.len() || prefix.last() != Some(&b'\n')));
        head = cursor.saturating_sub(after - shared).clamp(shared - common_tail, head);
    }
    let tail = common_tail.min(shared - head);
    let inherit = if before == head + tail { head.saturating_sub(1) } else { head };
    let value = entries.get(inherit).copied().flatten();
    let mut result = entries[..head.min(entries.len())].to_vec();
    let suffix = entries.get(before - tail..before.min(entries.len())).unwrap_or_default();
    if value.is_some() || !suffix.is_empty() {
        result.resize(head, None);
        result.resize(after - tail, value);
        result.extend_from_slice(suffix)
    }
    compact(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Align::*;

    #[test]
    fn extreme_offsets_and_partial_utf8_selections_stay_in_range() {
        let text = "é\n文";
        assert_eq!(selected(text, 1..usize::MAX), 0..=1);
        assert_eq!(selected(text, usize::MAX..usize::MAX), 1..=1);
        assert_eq!(set(&[], 2, 1..=usize::MAX, Right, None), [None, Some(Right)]);
    }

    #[test]
    fn a_selection_names_the_paragraphs_it_touches() {
        let text = "One\nTwo\nThree";
        assert_eq!(count(text), 3);
        assert_eq!(count(""), 1);
        assert_eq!(selected(text, 0..0), 0..=0, "the caret's paragraph");
        assert_eq!(selected(text, 5..6), 1..=1);
        assert_eq!(selected(text, 2..9), 0..=2);
        assert_eq!(selected(text, 4..8), 1..=1, "a whole line with its break stays on that line");
        assert_eq!(selected(text, 0..999), 0..=2, "past the end is clamped");
        // Not a character boundary: still counted by bytes, never a panic.
        assert_eq!(selected("é\nb", 1..1), 0..=0);
    }

    #[test]
    fn setting_one_paragraph_keeps_the_others_and_tidies() {
        let one = set(&[], 3, 1..=1, Center, Some(Left));
        assert_eq!(one, [None, Some(Center)]);
        assert_eq!(align_of(&one, 0, Left), Left);
        assert_eq!(align_of(&one, 1, Left), Center);
        assert_eq!(align_of(&one, 9, Right), Right);
        assert_eq!(set(&one, 3, 1..=1, Left, Some(Left)), [], "back to the box's alignment is no entry at all");
        assert_eq!(set(&one, 3, 2..=7, Right, Some(Left)), [None, Some(Center), Some(Right)], "paragraphs past the end are ignored");
        assert_eq!(set(&[Some(Right); 9], 2, 0..=0, Center, Some(Left)), [Some(Center), Some(Right)], "entries past the text are dropped");
        assert_eq!(set(&[], 3, 0..=0, Left, None), [Some(Left)], "without a base, an explicit entry stays");
    }

    #[test]
    fn alignments_follow_their_paragraphs_through_an_edit() {
        let aligns = [Some(Center), None, Some(Right)];
        assert_eq!(remap("A\nB\nC", "A\nB\nC", &aligns), aligns);
        // A line inserted before the last keeps the last right-aligned.
        assert_eq!(remap("A\nB\nC", "A\nB\nnew\nC", &aligns), [Some(Center), None, None, Some(Right)]);
        // Enter inside the centred first paragraph: both halves are centred.
        assert_eq!(remap("Ab\nB\nC", "A\nb\nB\nC", &aligns), [Some(Center), Some(Center), None, Some(Right)]);
        // The middle paragraph deleted.
        assert_eq!(remap("A\nB\nC", "A\nC", &aligns), [Some(Center), Some(Right)]);
        // Everything replaced takes the first changed paragraph's alignment.
        assert_eq!(remap("A\nB", "x", &[None, Some(Right)]), []);
        assert_eq!(remap("A\nA", "A", &[Some(Center), Some(Right)]), [Some(Center)]);
        assert_eq!(remap("A", "A\nA", &[Some(Center)]), [Some(Center), Some(Center)]);
    }

    /// Repeated rows make the edit's place ambiguous: "A\nA" to "A" deletes either row. The caret,
    /// where the edit ended, settles which (CodeRabbit on 648dd428).
    #[test]
    fn the_caret_says_which_of_two_same_rows_an_edit_took() {
        let aligns = [Some(Center), Some(Right)];
        assert_eq!(remap_at("A\nA", "A", &aligns, Some(0)), [Some(Right)], "the first row and its break deleted");
        assert_eq!(remap_at("A\nA", "A", &aligns, Some(1)), [Some(Center)], "the break and the second row deleted");
        assert_eq!(remap_at("A\nA", "A", &aligns, None), [Some(Center)], "no caret: as before");
        // Enter at the start of the first of two same rows: the new row is before it.
        assert_eq!(remap_at("A\nA", "\nA\nA", &aligns, Some(1)), [Some(Center), Some(Center), Some(Right)]);
        // Enter at the end of the second: the new row follows it.
        assert_eq!(remap_at("A\nA", "A\nA\n", &aligns, Some(4)), [Some(Center), Some(Right), Some(Right)]);
        // A caret away from the edit never makes it an edit of other rows.
        assert_eq!(remap_at("A\nB\nC", "A\nB\nCx", &[Some(Center), Some(Right), None], Some(0)), [Some(Center), Some(Right)]);
        // A caret past the end, or not on a character boundary, is no panic.
        assert_eq!(remap_at("A\nA", "A", &aligns, Some(99)), [Some(Center)]);
        assert_eq!(remap_at("é\né", "é", &aligns, Some(1)), [Some(Center)]);
    }
}
