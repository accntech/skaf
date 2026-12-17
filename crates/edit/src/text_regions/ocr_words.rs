//! Plan changed OCR ranges against the original scan. A successful trial keeps every
//! untouched word in place. Otherwise the caller falls back to a paragraph edit.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use super::grouping::row_rect;
use super::styled::rewrite_styled_block;
use super::{BlockStyle, Document, EditError, LineEdit, TextBlock, TextLine, kept_words, word_lines};

/// How many times a replacement may be refitted to the room it has before the whole phrase is
/// redrawn instead. Each try rewrites a copy of the document.
const MAX_TRIES: usize = 16;

/// The narrowest a replacement is squeezed to stay in its word's place. Most replacements are
/// only a little wider than the word they replace, and taking over the next word pushes that one
/// along too, and so on down the line. Past this it would be hard to read, so it takes the word over.
const MIN_SQUEEZE: f64 = 0.75;

/// A stretch of the phrase's word runs that changes, the text that replaces it (empty when it is
/// deleted), and how much that text is squeezed across to fit.
#[derive(Debug, PartialEq)]
struct Change {
    runs: Range<usize>,
    /// Which of the draft's words replace them.
    words: Range<usize>,
    text: String,
    squeeze: Option<f64>,
}

fn changes(runs: &[usize], kept: &[Option<usize>], new: &[&str], redraw: &mut BTreeSet<usize>) -> Vec<Change> {
    let mut plan = vec![];
    let mut offset = 0;
    let (mut source, mut target) = (0, 0);
    let mut record = |runs: Range<usize>, words: Range<usize>| {
        if !runs.is_empty() {
            plan.push(Change { runs, text: new[words.clone()].join(" "), words, squeeze: None })
        }
    };
    for (i, &count) in runs.iter().enumerate() {
        let end = offset + count;
        let mapped = &kept[offset..end];
        offset = end;
        let Some(Some(at)) = mapped.first().copied() else { continue };
        if redraw.contains(&i) || !mapped.iter().copied().eq((at..at + count).map(Some)) {
            continue;
        }
        // Insertions without a box borrow the box on the right, or the last box at the end.
        if (i == source && at > target) || (i + 1 == runs.len() && at + count < new.len()) {
            redraw.insert(i);
            continue;
        }
        record(source..i, target..at);
        source = i + 1;
        target = at + count;
    }
    record(source..runs.len(), target..new.len());
    plan
}
fn word_ranges(text: &str) -> Vec<Range<usize>> {
    text.split_whitespace()
        .map(|token| {
            let start = token.as_ptr() as usize - text.as_ptr() as usize;
            start..start + token.len()
        })
        .collect()
}
fn spacing_fits(draft: &str, words: &[Range<usize>], plan: &[Change]) -> bool {
    let mut boundaries = plan.iter().flat_map(|c| [c.words.start, c.words.end]).peekable();
    for i in 1..words.len() {
        let gap = &draft[words[i - 1].end..words[i].start];
        if gap == " " {
            continue;
        }
        while boundaries.peek().is_some_and(|&b| b < i) {
            boundaries.next();
        }
        if boundaries.peek() != Some(&i) || gap.bytes().any(|b| b != b' ') {
            return false;
        }
    }
    true
}
fn absent() -> EditError {
    EditError::Invalid("the phrase has no such words".into())
}
fn fragment(size: f64, lines: &[TextLine], ids: &[usize]) -> Result<TextBlock, EditError> {
    let bounds = row_rect(ids, lines).ok_or_else(absent)?;
    let reference = lines.get(ids[0]).ok_or_else(absent)?;
    let mut spans = vec![];
    let mut full = String::new();
    for &id in ids {
        let text = &lines.get(id).ok_or_else(absent)?.text;
        if !full.is_empty() && !full.ends_with(char::is_whitespace) && !text.starts_with(char::is_whitespace) {
            full.push(' ')
        }
        let start = full.len();
        full.push_str(text);
        spans.push((start..full.len(), id))
    }
    Ok(TextBlock {
        size,
        rect: bounds,
        spans,
        invisible: true,
        paint_order: ids.iter().flat_map(|&i| &lines[i].ops).copied().max().unwrap_or_default(),
        rows: vec![ids.to_vec()],
        lines: ids.to_vec(),
        text: full.clone(),
        editor_text: full.clone(),
        reflow_text: full,
        rotation: reference.rotation(),
        color: reference.color,
        bold: reference.bold,
        italic: reference.italic,
        base_font: reference.base_font.clone(),
    })
}
fn identity(l: &TextLine) -> (&str, [i64; 4]) {
    (&l.text, l.rect.map(|v| (100. * v).round() as i64))
}
fn right_edge(before: &[TextLine], replaced: &[usize], after: &[TextLine]) -> Result<Option<f64>, EditError> {
    let mut balance = HashMap::with_capacity(before.len());
    for source in before {
        *balance.entry(identity(source)).or_insert(0usize) += 1
    }
    let mut fresh = vec![];
    for row in after {
        if let Some(left) = balance.get_mut(&identity(row))
            && *left != 0
        {
            *left -= 1
        } else {
            fresh.push(row)
        }
    }
    for (i, line) in before.iter().enumerate() {
        if balance[&identity(line)] == 0 || replaced.binary_search(&i).is_ok() {
            continue;
        }
        let contains = |r: &&TextLine| {
            let inner = line.rect;
            (0..2).all(|k| r.rect[k] <= inner[k] + 0.01 && r.rect[k + 2] >= inner[k + 2] - 0.01) && r.text.contains(line.text.trim())
        };
        if !fresh.iter().any(contains) {
            return Err(EditError::Invalid("rewriting these words alone would move the text around them".into()));
        }
    }
    Ok(fresh.into_iter().map(|l| l.rect[2]).reduce(f64::max))
}
struct Trial<'a> {
    page: usize,
    size: f64,
    members: Vec<usize>,
    original: &'a [TextLine],
    max_glyphs: usize,
}
impl Trial<'_> {
    fn run(&self, doc: &mut Document, style: &BlockStyle, steps: &[Change]) -> Result<(Vec<Option<f64>>, Option<String>), EditError> {
        let mut updated = None;
        let mut options = BlockStyle { changed_words_only: false, align: Some(crate::added::Align::Left), ..style.clone() };
        let mut substitution = None;
        let mut edges = vec![];
        for step in steps.iter().rev() {
            let before = updated.as_deref().unwrap_or(self.original);
            let indices = self.members.get(step.runs.clone()).ok_or_else(absent)?;
            if updated.is_some()
                && self.members.iter().take(step.runs.end + 1).any(|&i| before.get(i).map(identity) != self.original.get(i).map(identity))
            {
                return Err(EditError::Invalid("rewriting these words alone would lose track of the words before them".into()));
            }
            let section = fragment(self.size, before, indices)?;
            options.scale = step.squeeze.map(|s| s * before[indices[0]].origin.state.scale * 100.);
            let edge = |j: usize| self.members.get(j).and_then(|&i| before.get(i));
            let min = step.runs.start.checked_sub(1).and_then(edge).map_or(f64::NEG_INFINITY, |r| r.rect[2]);
            let max = edge(step.runs.end).map_or(f64::INFINITY, |r| r.rect[0]);
            options.cover_between = Some([min, max]);
            let result = rewrite_styled_block(doc, self.page, &section, before, Some(&step.text), &options, self.max_glyphs)?;
            if substitution.is_none() {
                substitution = result.substituted
            }
            let now = word_lines(doc, self.page)?;
            let right = right_edge(before, indices, &now)?;
            if right.is_none() && !step.text.is_empty() {
                return Err(EditError::Invalid("the new words were not drawn".into()));
            }
            edges.push(right);
            updated = Some(now)
        }
        edges.reverse();
        Ok((edges, substitution))
    }
}
fn make_room(change: &Change, right: f64, boxes: &[[f64; 4]], squeezes: &mut BTreeMap<usize, f64>, redrawn: &mut BTreeSet<usize>) -> bool {
    let Some(next) = boxes.get(change.runs.end) else { return false };
    let Some(part) = boxes.get(change.runs.clone()).filter(|s| !s.is_empty()) else { return false };
    let left = part[0][0];
    let limit = part[part.len() - 1][2].midpoint(next[0]);
    if right <= limit + 0.25 {
        return false;
    }
    let scale = (limit - left) / (right - left) * change.squeeze.unwrap_or(1.);
    if scale < MIN_SQUEEZE || !scale.is_finite() {
        redrawn.insert(change.runs.end);
        squeezes.remove(&change.runs.start);
    } else {
        squeezes.insert(change.runs.start, scale);
    }
    true
}
pub(crate) fn rewrite_changed_words(
    doc: &mut Document,
    page: usize,
    phrase: &TextBlock,
    joined: &[TextLine],
    draft: &str,
    style: &BlockStyle,
    max_glyphs: usize,
) -> Option<LineEdit> {
    if !(style.changed_words_only && phrase.invisible && phrase.rows.len() == 1)
        || draft.contains(['\n', '\r'])
        || draft.chars().chain(phrase.text.chars()).any(crate::bidi::is_rtl)
    {
        return None;
    }
    let ops = phrase.lines.iter().filter_map(|&n| joined.get(n)).flat_map(|row| &row.ops).collect::<std::collections::HashSet<_>>();
    let lines = word_lines(doc, page).ok()?;
    let mut trial = Trial { original: &lines, page, size: phrase.size, members: vec![], max_glyphs };
    let mut counts = vec![];
    let mut boxes = vec![];
    let mut old = vec![];
    for (i, row) in lines.iter().enumerate() {
        if !row.ops.first().is_some_and(|op| ops.contains(op)) {
            continue;
        }
        if row.visual_order || !row.upright() {
            return None;
        }
        trial.members.push(i);
        boxes.push(row.rect);
        let start = old.len();
        old.extend(row.text.split_whitespace());
        counts.push(old.len() - start)
    }
    if !old.iter().copied().eq(phrase.editor_text.split_whitespace()) {
        return None;
    }
    let ranges = word_ranges(draft);
    let words = ranges.iter().map(|r| &draft[r.clone()]).collect::<Vec<_>>();
    if old.len() < 2 && old != words {
        return None;
    }
    let kept = kept_words(&old, &words)?;
    let (mut redraw, mut scales) = (BTreeSet::new(), BTreeMap::new());
    for _ in 0..MAX_TRIES {
        let mut plan = changes(&counts, &kept, &words, &mut redraw);
        if !spacing_fits(draft, &ranges, &plan) {
            break;
        }
        for part in &mut plan {
            part.squeeze = scales.get(&part.runs.start).copied()
        }
        let mut candidate = doc.clone();
        let (edges, substituted) = trial.run(&mut candidate, style, &plan).ok()?;
        let mut retry = false;
        for (part, edge) in plan.iter().zip(edges) {
            if let Some(x) = edge {
                retry |= make_room(part, x, &boxes, &mut scales, &mut redraw)
            }
        }
        if !retry {
            *doc = candidate;
            return Some(LineEdit { substituted });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(old: &[&[&str]], new: &str) -> Vec<(Range<usize>, String)> {
        let flat: Vec<&str> = old.iter().flat_map(|run| run.iter().copied()).collect();
        let new: Vec<&str> = new.split_whitespace().collect();
        let counts: Vec<usize> = old.iter().map(|run| run.len()).collect();
        changes(&counts, &kept_words(&flat, &new).unwrap(), &new, &mut BTreeSet::new()).into_iter().map(|c| (c.runs, c.text)).collect()
    }

    #[test]
    fn only_the_runs_a_draft_changes_are_planned() {
        let abc: &[&[&str]] = &[&["a"], &["b"], &["c"]];
        assert_eq!(plan(abc, "a b c"), []);
        assert_eq!(plan(abc, "a c"), [(1..2, String::new())], "a deletion");
        assert_eq!(plan(abc, "a x c"), [(1..2, "x".to_owned())], "a replacement");
        assert_eq!(plan(abc, "x b y"), [(0..1, "x".to_owned()), (2..3, "y".to_owned())], "two apart");
        assert_eq!(plan(abc, "x y c"), [(0..2, "x y".to_owned())], "two together");
        assert_eq!(plan(abc, ""), [(0..3, String::new())], "everything");
    }

    #[test]
    fn new_words_with_no_run_to_replace_take_a_neighbour() {
        let abc: &[&[&str]] = &[&["a"], &["b"], &["c"]];
        assert_eq!(plan(abc, "x a b c"), [(0..1, "x a".to_owned())], "at the start");
        assert_eq!(plan(abc, "a x b c"), [(1..2, "x b".to_owned())], "in the middle");
        assert_eq!(plan(abc, "a b c x"), [(2..3, "c x".to_owned())], "at the end");
    }

    #[test]
    fn a_run_of_several_words_is_kept_only_whole() {
        let runs: &[&[&str]] = &[&["a", "b"], &["c"]];
        assert_eq!(plan(runs, "a b x"), [(1..2, "x".to_owned())]);
        assert_eq!(plan(runs, "a x c"), [(0..1, "a x".to_owned())], "one of its words changed");
        assert_eq!(plan(runs, "a x b c"), [(0..1, "a x b".to_owned())], "a word went in between its words");
    }

    #[test]
    fn a_drafts_words_are_found_by_their_bytes() {
        assert!(word_ranges("").is_empty() && word_ranges("  ").is_empty());
        assert_eq!(word_ranges("ab  é c "), [0..2, 4..6, 7..8]);
    }

    /// The plan for `draft` against the words a, b and c, and whether it stands for its spacing.
    fn fits(draft: &str) -> bool {
        let (old, new): (Vec<&str>, Vec<&str>) = (vec!["a", "b", "c"], draft.split_whitespace().collect());
        let plan = changes(&[1, 1, 1], &kept_words(&old, &new).unwrap(), &new, &mut BTreeSet::new());
        spacing_fits(draft, &word_ranges(draft), &plan)
    }

    #[test]
    fn spaces_beside_a_change_are_nothing_to_draw() {
        assert!(fits("a b c"));
        assert!(fits("a b c "), "after the words");
        assert!(fits("  a b c"), "before them");
        assert!(fits("a  c"), "either side of a deleted word");
        assert!(fits("  b c"), "where a first word went");
        assert!(fits("a   x  c"), "either side of a replacement");
    }

    #[test]
    fn spacing_that_has_to_be_drawn_doesnt_fit() {
        assert!(!fits("a  b c"), "between words nothing else changed");
        assert!(!fits("x  y c"), "inside the new words");
        assert!(!fits("a\u{3000}x c"), "another kind of space, even beside a change");
        assert!(!fits("a\u{a0}x c"));
    }

    /// Word boxes 10 wide, with a gap of 4 between them.
    const BOXES: [[f64; 4]; 3] = [[0.0, 0.0, 10.0, 10.0], [14.0, 0.0, 24.0, 10.0], [28.0, 0.0, 38.0, 10.0]];

    fn room_for(right: f64) -> (bool, BTreeMap<usize, f64>, BTreeSet<usize>) {
        let (mut squeezes, mut redrawn) = (BTreeMap::new(), BTreeSet::new());
        let change = Change { runs: 0..1, words: 0..1, text: "x".to_owned(), squeeze: None };
        (make_room(&change, right, &BOXES, &mut squeezes, &mut redrawn), squeezes, redrawn)
    }

    #[test]
    fn a_word_that_fits_is_left_alone() {
        assert_eq!(room_for(12.0), (false, BTreeMap::new(), BTreeSet::new()), "it ends in the gap's first half");
        let last = Change { runs: 2..3, words: 2..3, text: "x".to_owned(), squeeze: None };
        assert!(!make_room(&last, 900.0, &BOXES, &mut BTreeMap::new(), &mut BTreeSet::new()), "the last word has the page to grow into");
    }

    #[test]
    fn a_word_a_little_too_wide_is_squeezed_to_the_middle_of_the_gap() {
        let (again, squeezes, redrawn) = room_for(15.0);
        assert!(again && redrawn.is_empty());
        assert_eq!(squeezes.get(&0).copied(), Some(12.0 / 15.0));
    }

    #[test]
    fn a_word_far_too_wide_takes_over_the_next_one() {
        let (again, squeezes, redrawn) = room_for(30.0);
        assert!(again && squeezes.is_empty());
        assert_eq!(redrawn, BTreeSet::from([1]));
    }

    #[test]
    fn a_redrawn_run_joins_the_change_beside_it() {
        let (counts, old, new) = ([1, 1, 1], ["a", "b", "c"], ["x", "b", "c"]);
        let mut redrawn = BTreeSet::from([1]);
        let planned = changes(&counts, &kept_words(&old, &new).unwrap(), &new, &mut redrawn);
        assert_eq!(planned, [Change { runs: 0..2, words: 0..2, text: "x b".to_owned(), squeeze: None }]);
    }
}
