//! Rank heading styles without allocating text or font objects.
use super::autotag_roles::HEADING_SIZE_RATIO;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct TextBlock {
    pub size: f64,
    pub bold: bool,
    pub lines: usize,
    pub chars: usize,
    pub letters: bool,
}
pub(super) const MAX_CHARS: usize = 200;
impl TextBlock {
    fn style(self) -> (i64, bool) {
        ((self.size * 2.).round() as i64, self.bold)
    }
}
pub(super) fn dominant(blocks: impl Iterator<Item = TextBlock>) -> Option<(f64, bool)> {
    let mut weights = BTreeMap::<i64, [usize; 2]>::new();
    for b in blocks {
        let (size, bold) = b.style();
        if size <= 0 || b.chars == 0 {
            continue;
        }
        let totals = weights.entry(size).or_default();
        totals[0] = totals[0].saturating_add(b.chars);
        if bold {
            totals[1] = totals[1].saturating_add(b.chars);
        }
    }
    let (size, [all, bold]) = weights.into_iter().max_by_key(|(_, w)| w[0])?;
    Some((size as f64 * 0.5, bold > all / 2))
}
pub(super) fn levels(blocks: impl Iterator<Item = TextBlock> + Clone) -> Vec<Option<u8>> {
    let Some((body, heavy)) = dominant(blocks.clone()) else { return vec![None; blocks.count()] };
    let heading = |b: TextBlock| {
        let strong = b.bold && !heavy && b.size >= body * 0.9 && b.lines <= 2;
        (b.letters && b.chars <= MAX_CHARS && (1..=3).contains(&b.lines) && (strong || b.size >= body * HEADING_SIZE_RATIO)).then_some(b.style())
    };
    // Only five boundaries are needed to distinguish all six PDF levels.
    let mut top = BTreeSet::new();
    for style in blocks.clone().filter_map(heading) {
        top.insert(style);
        if top.len() > 5 {
            top.pop_first();
        }
    }
    let mut current = 0;
    blocks
        .map(|b| {
            let key = heading(b)?;
            let rank = 1 + top.iter().filter(|&&s| s > key).count() as u8;
            current = rank.min(current + 1);
            Some(current)
        })
        .collect()
}
pub fn heading_levels(blocks: &[TextBlock]) -> Vec<Option<u8>> {
    levels(blocks.iter().copied())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn block(size: f64, bold: bool, lines: usize, chars: usize) -> TextBlock {
        TextBlock { size, bold, lines, chars, letters: true }
    }

    #[test]
    fn blocks_take_the_levels_auto_tag_gives_text_objects() {
        let blocks = [
            block(18.0, true, 1, 12),
            block(11.0, false, 8, 600),
            block(14.0, true, 2, 30),
            block(11.0, false, 6, 500),
            block(18.0, true, 1, 9),
            block(11.0, true, 1, 20),
            TextBlock { letters: false, ..block(30.0, false, 1, 2) },
        ];
        assert_eq!(heading_levels(&blocks), [Some(1), None, Some(2), None, Some(1), Some(2), None]);
    }

    #[test]
    fn no_text_has_no_headings() {
        assert!(heading_levels(&[]).is_empty());
        assert_eq!(heading_levels(&[TextBlock::default()]), [None]);
    }
}
