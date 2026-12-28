//! Word edits and visual differences between rendered PDF pages.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::collections::HashMap;
use std::fmt::Write as _;

mod regions;
mod similarity;

pub use regions::visual_regions;
pub use similarity::structural_similarity;

/// A word of one document.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// 0-based page.
    pub page: usize,
    /// [x0, y0, x1, y1] in the page's user space.
    pub rect: [f64; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Inserted,
    Deleted,
    Replaced,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Inserted => "Inserted",
            Kind::Deleted => "Deleted",
            Kind::Replaced => "Replaced",
        }
    }
}

/// One side of a change: its words' text, page and rectangles (merged per line).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    pub text: String,
    /// The page the change is on (for a pure insertion or deletion, where the other side's
    /// words would have been).
    pub page: usize,
    /// The page its last word is on: words changed across a page break are one change.
    pub last_page: usize,
    pub rects: Vec<[f64; 4]>,
    /// For an empty side (the other side's words were inserted or deleted): the box of the
    /// word next to where they would be.
    pub near: Option<[f64; 4]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub kind: Kind,
    pub old: Side,
    pub new: Side,
}

/// What the comparison found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    pub changes: Vec<Change>,
    /// Words in each document.
    pub old_words: usize,
    pub new_words: usize,
}

impl Comparison {
    pub fn count(&self, kind: Kind) -> usize {
        self.changes.iter().filter(|c| c.kind == kind).count()
    }

    /// Whether the documents' text is the same.
    pub fn identical(&self) -> bool {
        self.changes.is_empty()
    }
}

const PAIR_LIMIT: usize = 1_000_000;
const DENSE_CELLS: usize = 262_144;
const LOOKAHEAD: usize = 32;

/// Aligns text without using its geometry to decide whether words match.
pub fn compare(old: &[Word], new: &[Word]) -> Comparison {
    let equal = |(a, b): (&Word, &Word)| a.text == b.text;
    let prefix = old.iter().zip(new).take_while(|&p| equal(p)).count();
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev()).take_while(|&p| equal(p)).count();
    let end = (old.len() - suffix, new.len() - suffix);
    let mut changes = Vec::new();
    let mut cursor = (prefix, prefix);
    let a = &old[prefix..end.0];
    let b = &new[prefix..end.1];
    let mut emit = |i, j| {
        let next = (prefix + i, prefix + j);
        if next != cursor {
            let left = &old[cursor.0..next.0];
            let right = &new[cursor.1..next.1];
            let kind = if left.is_empty() {
                Kind::Inserted
            } else if right.is_empty() {
                Kind::Deleted
            } else {
                Kind::Replaced
            };
            changes.push(Change { kind, old: side(old, left, next.0), new: side(new, right, next.1) });
        }
        cursor = (next.0 + 1, next.1 + 1);
    };
    if !a.is_empty() && !b.is_empty() {
        align(a, b, &mut emit);
    }
    emit(a.len(), b.len());
    Comparison { changes, old_words: old.len(), new_words: new.len() }
}

/// Longest common subsequence for modest dense inputs or large sparse inputs.
/// Large inputs with too many repeated terms use bounded local alignment
/// between rare-word matches, so work cannot grow quadratically in file size.
fn align(a: &[Word], b: &[Word], emit: &mut impl FnMut(usize, usize)) {
    if a.len().saturating_add(1).saturating_mul(b.len().saturating_add(1)) <= DENSE_CELLS {
        return dense(a, b, emit);
    }
    if aligned_replacements(a, b) {
        for (position, (x, y)) in a.iter().zip(b).enumerate() {
            if x.text == y.text {
                emit(position, position);
            }
        }
        return;
    }
    let mut index = HashMap::<&str, Vec<usize>>::new();
    let mut pairs = 0usize;
    for (j, word) in b.iter().enumerate() {
        index.entry(&word.text).or_default().push(j);
    }
    for word in a {
        pairs = pairs.saturating_add(index.get(word.text.as_str()).map_or(0, Vec::len));
    }
    let repeat_limit = if pairs <= PAIR_LIMIT { usize::MAX } else { (PAIR_LIMIT / a.len()).min(16) };
    let mut chains: Vec<Link> = Vec::new();
    let mut tails: Vec<usize> = Vec::new();
    // Hunt–Szymanski. Reverse occurrence order prevents choosing the same
    // old word twice, even when the new document repeats the word.
    for (i, word) in a.iter().enumerate() {
        let Some(occurrences) = index.get(word.text.as_str()).filter(|v| v.len() <= repeat_limit) else { continue };
        for &j in occurrences.iter().rev() {
            let rank = tails.partition_point(|&id| chains[id].new < j);
            if tails.get(rank).is_some_and(|&id| chains[id].new == j) {
                continue;
            }
            let prev = rank.checked_sub(1).map(|r| tails[r]);
            let id = chains.len();
            chains.push(Link { old: i, new: j, prev });
            if let Some(at) = tails.get_mut(rank) {
                *at = id;
            } else {
                tails.push(id);
            }
        }
    }
    let mut order = Vec::with_capacity(tails.len());
    let mut link = tails.last().copied();
    while let Some(id) = link {
        let tip = &chains[id];
        order.push((tip.old, tip.new));
        link = tip.prev;
    }
    let mut start = (0, 0);
    for (i, j) in order.into_iter().rev().chain(std::iter::once((a.len(), b.len()))) {
        if pairs > PAIR_LIMIT {
            local(&a[start.0..i], &b[start.1..j], |x, y| emit(start.0 + x, start.1 + y));
        }
        if i < a.len() {
            emit(i, j);
            start = (i + 1, j + 1);
        }
    }
}

/// A new word absent from the old document must be unmatched in every
/// alignment. If these words account for all differences, matching the
/// remaining positions in order is optimal, even for highly repetitive text.
/// Fall back to the general alignment if the proof would require a large set.
fn aligned_replacements(a: &[Word], b: &[Word]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut changed = std::collections::HashSet::new();
    for (old, new) in a.iter().zip(b) {
        if old.text != new.text {
            changed.insert(new.text.as_str());
            if changed.len() > 4096 {
                return false;
            }
        }
    }
    !a.iter().any(|word| changed.contains(word.text.as_str()))
}

struct Link {
    old: usize,
    new: usize,
    prev: Option<usize>,
}

fn dense(a: &[Word], b: &[Word], emit: &mut impl FnMut(usize, usize)) {
    let width = b.len() + 1;
    let mut lengths = vec![0u16; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            let k = i * width + j;
            lengths[k] = if a[i].text == b[j].text { lengths[k + width + 1] + 1 } else { lengths[k + width].max(lengths[k + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let k = i * width + j;
        if a[i].text == b[j].text {
            emit(i, j);
            i += 1;
            j += 1;
        } else if lengths[k + width] >= lengths[k + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
}

fn local(a: &[Word], b: &[Word], mut emit: impl FnMut(usize, usize)) {
    let (mut i, mut j) = (0, 0);
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        if x.text == y.text {
            emit(i, j);
            i += 1;
            j += 1;
            continue;
        }
        let del = a[i + 1..].iter().take(LOOKAHEAD).position(|w| w.text == y.text);
        let ins = b[j + 1..].iter().take(LOOKAHEAD).position(|w| w.text == x.text);
        match (del, ins) {
            (Some(d), Some(n)) if n < d => j += n + 1,
            (Some(d), _) => i += d + 1,
            (None, Some(n)) => j += n + 1,
            (None, None) => {
                i += 1;
                j += 1;
            }
        }
    }
}

fn side(full: &[Word], words: &[Word], next: usize) -> Side {
    let neighbour = full.get(next).or_else(|| full.last());
    let Some(first) = words.first() else {
        let page = neighbour.map_or(0, |w| w.page);
        return Side { page, last_page: page, near: neighbour.map(|w| w.rect), ..Side::default() };
    };
    let mut side = Side { page: first.page, last_page: first.page, ..Side::default() };
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            side.text.push(' ');
        }
        side.text.push_str(&word.text);
        let [x0, y0, x1, y1] = word.rect;
        let height = (y1 - y0).max(1.0);
        let previous = side.rects.last_mut().filter(|_| side.last_page == word.page);
        if let Some(line) = previous.filter(|l| (y0 - l[1]).abs() < 0.5 * height && x0 >= l[0] - 1.0 && x0 - l[2] < 2.0 * height.max(4.0)) {
            *line = [x0.min(line[0]), y0.min(line[1]), x1.max(line[2]), y1.max(line[3])];
        } else {
            side.rects.push(word.rect);
        }
        side.last_page = word.page;
    }
    side
}

/// Formats the comparison for a plain-text report.
pub fn report(c: &Comparison, old_name: &str, new_name: &str) -> String {
    let mut summary = [0; 3];
    for change in &c.changes {
        summary[change.kind as usize] += 1;
    }
    let [inserted, deleted, replaced] = summary;
    let mut out = format!(
        "Compare Report\n\nOld file: {old_name}\nNew file: {new_name}\n\n{} changes: {replaced} replaced, {inserted} inserted, {deleted} deleted.\n",
        c.changes.len()
    );
    if c.identical() {
        out.push_str("\nThe documents' text is identical.\n");
    }
    for (index, change) in c.changes.iter().enumerate() {
        let _ = writeln!(
            out,
            "\n{}. {} (old page {}, new page {})",
            index + 1,
            change.kind.label(),
            change.old.page.saturating_add(1),
            change.new.page.saturating_add(1)
        );
        for (label, side) in [("Old", &change.old), ("New", &change.new)] {
            if !side.text.is_empty() {
                let _ = writeln!(out, "   {label}: {}", side.text);
            }
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str, page: usize) -> Vec<Word> {
        text.split_whitespace()
            .enumerate()
            .map(|(i, t)| Word { text: t.into(), page, rect: [10.0 + 40.0 * i as f64, 700.0, 45.0 + 40.0 * i as f64, 710.0] })
            .collect()
    }

    #[test]
    fn isolated_replacements_do_not_shift_repeated_paragraphs() {
        let original = words(&"north east south west ".repeat(1200), 0);
        let mut edited = original.clone();
        let locations: Vec<_> = (3..original.len()).step_by(41).collect();
        for &i in &locations {
            edited[i].text = format!("correction-{i}");
        }
        let diff = compare(&original, &edited);
        assert_eq!(diff.changes.len(), locations.len());
        for (change, index) in diff.changes.iter().zip(locations) {
            assert_eq!(change.kind, Kind::Replaced);
            assert_eq!(change.old.rects, [original[index].rect]);
            assert_eq!(change.new.text, edited[index].text);
        }
        // A shift with existing vocabulary cannot be proven this way.
        edited.clone_from(&original);
        edited.rotate_left(1);
        assert!(!aligned_replacements(&original, &edited));
    }

    #[test]
    fn identical_text_has_no_changes() {
        let c = compare(&words("the same words here", 0), &words("the same words here", 0));
        assert!(c.identical());
    }

    #[test]
    fn equal_text_ignores_page_and_geometry_but_keeps_word_counts() {
        let old = words("same text", 0);
        let mut new = words("same text", 10);
        new[0].rect = [0.0; 4];
        assert_eq!(compare(&old, &new), Comparison { changes: Vec::new(), old_words: 2, new_words: 2 });
    }

    #[test]
    fn insertions_deletions_and_replacements() {
        let old = words("The quick brown fox jumps over the lazy dog", 0);
        let new = words("The quick red fox leaps over the very lazy dog today", 0);
        let c = compare(&old, &new);
        let got: Vec<(Kind, &str, &str)> = c.changes.iter().map(|x| (x.kind, x.old.text.as_str(), x.new.text.as_str())).collect();
        assert_eq!(
            got,
            [(Kind::Replaced, "brown", "red"), (Kind::Replaced, "jumps", "leaps"), (Kind::Inserted, "", "very"), (Kind::Inserted, "", "today"),]
        );
        assert_eq!(c.changes[0].new.rects, [[90.0, 700.0, 125.0, 710.0]]);
        assert_eq!(c.count(Kind::Inserted), 2);
    }

    #[test]
    fn a_change_across_a_page_break_knows_both_pages() {
        let mut old = words("alpha beta", 0);
        old.extend(words("gamma delta", 1));
        let mut new = words("alpha one", 0);
        new.extend(words("two delta", 1));
        let c = compare(&old, &new);
        assert_eq!(c.changes.len(), 1);
        assert_eq!((c.changes[0].new.page, c.changes[0].new.last_page), (0, 1));
    }

    #[test]
    fn deletions_across_pages_keep_their_pages() {
        let mut old = words("alpha beta gamma", 0);
        old.extend(words("delta epsilon", 1));
        let mut new = words("alpha gamma", 0);
        new.extend(words("delta", 1));
        let c = compare(&old, &new);
        let got: Vec<(Kind, usize, &str)> = c.changes.iter().map(|x| (x.kind, x.old.page, x.old.text.as_str())).collect();
        assert_eq!(got, [(Kind::Deleted, 0, "beta"), (Kind::Deleted, 1, "epsilon")]);
        // The deletion's place in the new document: the page of the words around it.
        assert_eq!(c.changes[1].new.page, 1);
        let r = report(&c, "v1.pdf", "v2.pdf");
        assert!(r.contains("2 changes: 0 replaced, 0 inserted, 2 deleted.") && r.contains("Old: epsilon"), "{r}");
    }

    #[test]
    fn adjacent_words_merge_into_one_rectangle_per_line() {
        let old = words("a b c", 0);
        let new = words("x y z", 0);
        let c = compare(&old, &new);
        assert_eq!(c.changes.len(), 1);
        assert_eq!(c.changes[0].new.rects.len(), 1);
    }

    #[test]
    fn long_documents_with_scattered_edits() {
        let text: Vec<String> = (0..20_000).map(|i| format!("w{i}")).collect();
        let old: Vec<Word> = text.iter().map(|t| Word { text: t.clone(), page: 0, rect: [0.0; 4] }).collect();
        let mut new = old.clone();
        for k in [100usize, 5000, 12_000, 19_000] {
            new[k].text = format!("changed{k}");
        }
        new.remove(8000);
        let c = compare(&old, &new);
        assert_eq!(c.changes.len(), 5, "{:?}", c.changes.iter().map(|x| (x.kind, &x.old.text, &x.new.text)).collect::<Vec<_>>());
        assert_eq!(c.count(Kind::Replaced), 4);
    }

    #[test]
    fn very_different_documents_finish() {
        let old: Vec<Word> = (0..30_000).map(|i| Word { text: format!("a{i}"), page: 0, rect: [0.0; 4] }).collect();
        let new: Vec<Word> = (0..30_000).map(|i| Word { text: format!("b{i}"), page: 0, rect: [0.0; 4] }).collect();
        let c = compare(&old, &new);
        assert_eq!(c.changes.len(), 1);
        assert_eq!(c.changes[0].kind, Kind::Replaced);
    }

    #[test]
    fn repeated_words_still_resynchronize_after_local_insertions() {
        let mut old = words("a divider", 0);
        let repetitions = "a ".repeat(1500);
        old.extend(words(&repetitions, 0));
        old.extend(words("marker", 0));
        old.extend(words(&repetitions, 0));
        old.extend(words("divider a", 0));
        let mut new = old.clone();
        new.splice(10..10, words("first", 0));
        new.splice(1503..1503, words("second", 0));
        new.splice(2500..2500, words("third", 0));
        let result = compare(&old, &new);
        assert_eq!(result.changes.iter().map(|c| c.new.text.as_str()).collect::<Vec<_>>(), ["first", "second", "third"]);
        assert_eq!(result.count(Kind::Inserted), 3);
    }

    #[test]
    fn coincident_word_boxes_on_distinct_pages_stay_distinct() {
        let old = [words("a", 0), words("b", 1)].concat();
        let result = compare(&old, &[]);
        assert_eq!(result.changes[0].old.rects.len(), 2);
    }
}

#[cfg(test)]
use regions::rgba_index;

#[cfg(test)]
mod visual_tests {
    use super::*;

    fn image(w: u32, h: u32, boxes: &[[u32; 4]]) -> Vec<u8> {
        let mut px = vec![255u8; (w * h * 4) as usize];
        for b in boxes {
            for y in b[1]..b[3] {
                for x in b[0]..b[2] {
                    let i = ((y * w + x) * 4) as usize;
                    px[i..i + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
        }
        px
    }

    #[test]
    fn finds_changed_regions() {
        let a = image(200, 200, &[[10, 10, 50, 20]]);
        let b = image(200, 200, &[[10, 10, 50, 20], [120, 150, 160, 170]]);
        assert!(visual_regions((&a, 200, 200), (&a, 200, 200), 16).is_empty());
        let r = visual_regions((&a, 200, 200), (&b, 200, 200), 16);
        assert_eq!(r, [[120, 144, 160, 176]]);
        // Two nearby marks join; distant ones don't.
        let c = image(200, 200, &[[10, 10, 50, 20], [100, 100, 104, 104], [110, 100, 114, 104], [10, 180, 14, 184]]);
        assert_eq!(visual_regions((&a, 200, 200), (&c, 200, 200), 16).len(), 2);
    }

    #[test]
    fn resized_samples_and_partial_cells_cover_the_last_pixel() {
        let a = image(17, 9, &[]);
        let b = image(34, 18, &[[32, 16, 33, 17]]);
        assert_eq!(visual_regions((&a, 17, 9), (&b, 34, 18), 16), [[16, 8, 17, 9]]);
        let mut alpha_only = a.clone();
        alpha_only.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 0);
        assert!(visual_regions((&a, 17, 9), (&alpha_only, 17, 9), 0).is_empty());
    }
}

#[cfg(test)]
mod visual_hostile_tests {
    use super::*;

    #[test]
    fn absurd_dimensions_with_short_buffers_return_quickly() {
        let px = [0u8; 16];
        let r = visual_regions((&px, u32::MAX, u32::MAX), (&px, 2, 2), 0);
        assert!(r.is_empty());
    }

    #[test]
    fn pixel_offsets_past_four_gib_do_not_wrap() {
        // A 32768 x 32769 RGBA image is 4,295,098,368 bytes, so a buffer that large passes the size check;
        // its last pixel sits past u32::MAX and must not wrap back onto an early pixel.
        let (w, h) = (32768u32, 32769u32);
        let last = rgba_index(w - 1, h - 1, w);
        assert_eq!(last as u64, (u64::from(h - 1) * u64::from(w) + u64::from(w - 1)) * 4);
        assert!(last as u64 > u64::from(u32::MAX));
        assert_eq!(rgba_index(0, 0, w), 0);
        // Out of range for any buffer: saturates instead of overflowing.
        assert_eq!(rgba_index(u32::MAX, u32::MAX, u32::MAX), usize::MAX);
    }
}
