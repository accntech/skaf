//! Sequence alignment uses a rolling score row and one direction bit per
//! mismatched pair. Matching positions always advance both inputs. A tie
//! consumes the original first so revision order stays deterministic.
use std::iter::repeat_n;

pub(super) const MAX_COMPARE_CELLS: u64 = 50_000_000;
const WIDTH: usize = 4_000;
const LOOKAHEAD: usize = 16;
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(in crate::cmd::tools) enum Op {
    Del,
    Ins,
    Same,
}

fn equal_ends<T: PartialEq>(old: &[T], new: &[T]) -> (usize, usize) {
    let mut left = 0;
    let limit = old.len().min(new.len());
    while left < limit && old[left] == new[left] {
        left += 1
    }
    let mut right = 0;
    while right < limit - left && old[old.len() - 1 - right] == new[new.len() - 1 - right] {
        right += 1
    }
    (left, right)
}

fn reserve_area(height: usize, width: usize, remaining: &mut u64) -> bool {
    let Some(work) = (height as u64).checked_mul(width as u64) else { return false };
    let Some(after) = remaining.checked_sub(work) else { return false };
    *remaining = after;
    true
}

fn approximate<'a, T: PartialEq + 'a>(left: impl Iterator<Item = &'a T>, mut right: impl Iterator<Item = &'a T> + Clone) -> usize {
    let mut count = 0;
    for value in left {
        if let Some(distance) = right.clone().take(LOOKAHEAD).position(|other| value == other) {
            right.nth(distance);
            count += 1;
        }
    }
    count
}

/// Similarity scoring needs no edit history. Store just the shorter axis.
pub(in crate::cmd::tools) fn lcs_len<T: PartialEq>(a: &[T], b: &[T], remaining: &mut u64) -> usize {
    let (begin, end) = equal_ends(a, b);
    let known = begin + end;
    let x = &a[begin..a.len() - end];
    let y = &b[begin..b.len() - end];
    if x.is_empty() || y.is_empty() {
        return known;
    }
    if !reserve_area(x.len(), y.len(), remaining) {
        let first = approximate(x.iter(), y.iter());
        let last = approximate(x.iter().rev(), y.iter().rev());
        return known + first.max(last);
    }
    let (rows, cols) = if x.len() < y.len() { (y, x) } else { (x, y) };
    let mut scores = vec![0usize; cols.len() + 1];
    for item in rows {
        let mut before = 0;
        for (at, col) in cols.iter().enumerate() {
            let next = if item == col { before + 1 } else { scores[at].max(scores[at + 1]) };
            before = std::mem::replace(&mut scores[at + 1], next);
        }
    }
    known + scores[cols.len()]
}

/// At the largest window the path occupies 2,000,000 bytes. No input
/// controls the stride beyond WIDTH, and 4,000 fits a sixteen-bit score.
fn window<T: PartialEq>(old: &[T], new: &[T], script: &mut Vec<Op>) -> (usize, usize) {
    let width = new.len();
    let mut row = vec![0u16; width + 1];
    let mut across = vec![0u8; (old.len() * width).div_ceil(8)];
    for (i, before) in old.iter().enumerate().rev() {
        let mut diagonal = 0;
        for (j, after) in new.iter().enumerate().rev() {
            let down = row[j];
            if before == after {
                row[j] = diagonal + 1;
            } else if row[j + 1] > down {
                row[j] = row[j + 1];
                let cell = i * width + j;
                across[cell / 8] |= 1 << (cell % 8);
            }
            diagonal = down;
        }
    }
    let (mut src, mut dst) = (0, 0);
    while src < old.len() && dst < width {
        let bit = src * width + dst;
        let step = if old[src] == new[dst] {
            Op::Same
        } else if across[bit / 8] & (1 << (bit % 8)) != 0 {
            Op::Ins
        } else {
            Op::Del
        };
        src += usize::from(step != Op::Ins);
        dst += usize::from(step != Op::Del);
        script.push(step);
    }
    (src, dst)
}

pub(in crate::cmd::tools) fn lcs_ops<T: PartialEq>(original: &[T], revision: &[T], remaining: &mut u64) -> Vec<Op> {
    let (start, tail) = equal_ends(original, revision);
    let (mut x, mut y) = (start, start);
    let before = &original[..original.len() - tail];
    let after = &revision[..revision.len() - tail];
    let mut result = Vec::with_capacity(original.len().max(revision.len()));
    result.resize(start, Op::Same);
    while x < before.len() && y < after.len() {
        if before[x] == after[y] {
            result.push(Op::Same);
            x += 1;
            y += 1;
            continue;
        }
        let height = (before.len() - x).min(WIDTH);
        let width = (after.len() - y).min(WIDTH);
        if !reserve_area(height, width, remaining) {
            break;
        }
        let (used, taken) = window(&before[x..x + height], &after[y..y + width], &mut result);
        x += used;
        y += taken;
    }
    result.extend(repeat_n(Op::Del, before.len() - x));
    result.extend(repeat_n(Op::Ins, after.len() - y));
    result.extend(repeat_n(Op::Same, tail));
    result
}

/// Isolated equal tokens surrounded by edits form one replacement. Preserve
/// pure edits verbatim when the region contains no isolated equal token.
pub(in crate::cmd::tools) fn collapse_noise_matches(steps: &[Op]) -> Vec<Op> {
    let mut result = Vec::with_capacity(steps.len());
    let mut start = 0;
    let mut folded = false;
    let mut removed = 0;
    let mut added = 0;
    for (index, &item) in steps.iter().enumerate().chain(std::iter::once((steps.len(), &Op::Same))) {
        let fence = item == Op::Same && (index == 0 || index + 1 >= steps.len() || steps[index - 1] == Op::Same || steps[index + 1] == Op::Same);
        if fence {
            if folded {
                result.extend(repeat_n(Op::Del, removed));
                result.extend(repeat_n(Op::Ins, added));
            } else {
                result.extend_from_slice(&steps[start..index]);
            }
            if index == steps.len() {
                break;
            }
            result.push(Op::Same);
            start = index + 1;
            folded = false;
            removed = 0;
            added = 0;
        } else {
            folded |= item == Op::Same;
            removed += usize::from(item != Op::Ins);
            added += usize::from(item != Op::Del);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_short_binary_inputs_produce_an_optimal_script() {
        let inputs: Vec<Vec<_>> = (1..128u32).map(|n| (0..n.ilog2()).map(|shift| (n >> shift) & 1).collect()).collect();
        for a in &inputs {
            for b in &inputs {
                let mut cells = 10_000;
                let mut scores = cells;
                let ops = lcs_ops(a, b, &mut cells);
                let best = lcs_len(a, b, &mut scores);
                assert_eq!(cells, scores);
                let (mut x, mut y, mut same) = (0, 0, 0);
                for op in ops {
                    if op == Op::Same {
                        assert_eq!(a[x], b[y]);
                        same += 1;
                    }
                    x += usize::from(op != Op::Ins);
                    y += usize::from(op != Op::Del);
                }
                assert_eq!((x, y, same), (a.len(), b.len(), best));
            }
        }
    }
}
