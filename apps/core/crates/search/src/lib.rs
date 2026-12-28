use std::ops::Range;

/// A word or phrase with at most one typo across all its words.
pub struct FuzzyQuery {
    words: Vec<Vec<char>>,
    match_case: bool,
}

impl FuzzyQuery {
    /// Short queries and punctuation use the caller's ordinary literal search.
    pub fn new(query: &str, match_case: bool) -> Option<Self> {
        let words: Vec<Vec<char>> = query.split_whitespace().map(|word| word.chars().collect()).collect();
        (words.iter().map(Vec::len).sum::<usize>() >= 4 && words.iter().flatten().all(|ch| ch.is_alphanumeric()))
            .then_some(Self { words, match_case })
    }

    pub fn find(&self, chars: &[char], limit: usize) -> Vec<Range<usize>> {
        let mut words = Vec::new();
        let mut start = 0;
        for (end, ch) in chars.iter().enumerate() {
            if !ch.is_alphanumeric() {
                if start < end {
                    words.push(start..end);
                }
                start = end + 1;
            }
        }
        if start < chars.len() {
            words.push(start..chars.len());
        }
        words
            .windows(self.words.len())
            .filter_map(|window| {
                let mut used_typo = false;
                for (range, query) in window.iter().zip(&self.words) {
                    let candidate = &chars[range.clone()];
                    if self.equal(candidate, query) {
                        continue;
                    }
                    if used_typo || !self.one_edit(candidate, query) {
                        return None;
                    }
                    used_typo = true;
                }
                Some(window.first()?.start..window.last()?.end)
            })
            .take(limit)
            .collect()
    }

    fn equal_char(&self, a: char, b: char) -> bool {
        a == b || (!self.match_case && a.to_lowercase().eq(b.to_lowercase()))
    }

    fn equal(&self, a: &[char], b: &[char]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(&a, &b)| self.equal_char(a, b))
    }

    fn one_edit(&self, a: &[char], b: &[char]) -> bool {
        let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
        if long.len() - short.len() > 1 {
            return false;
        }
        let first = short.iter().zip(long).take_while(|&(&a, &b)| self.equal_char(a, b)).count();
        if long.len() != short.len() {
            return self.equal(&short[first..], &long[first + 1..]);
        }
        let changes_letter = !short[first].to_lowercase().eq(long[first].to_lowercase());
        (changes_letter && self.equal(&short[first + 1..], &long[first + 1..]))
            || (first + 1 < short.len()
                && self.equal_char(short[first], long[first + 1])
                && self.equal_char(short[first + 1], long[first])
                && self.equal(&short[first + 2..], &long[first + 2..]))
    }
}

#[test]
fn finds_one_typo_per_phrase_and_preserves_case_when_requested() {
    let matches = |query, text: &str, match_case| {
        let chars: Vec<_> = text.chars().collect();
        FuzzyQuery::new(query, match_case).unwrap().find(&chars, 100)
    };
    assert_eq!(matches("café noir", "un cfaé noir", false), vec![3..12]);
    assert_eq!(matches("orchard", "Orchrd orchxard orcharx", false), vec![0..6, 7..15, 16..23]);
    assert!(matches("café noir", "cfaé nior", false).is_empty());
    assert!(matches("orchard", "Orchard", true).is_empty());
}
