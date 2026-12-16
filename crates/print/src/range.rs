//! Select document pages by logical label or physical position.

use std::collections::HashMap;

use crate::PrintError;

pub const MAX_SELECTED: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Subset {
    #[default]
    All,
    Odd,
    Even,
}

impl Subset {
    fn includes(self, zero_based: usize) -> bool {
        match self {
            Self::All => true,
            Self::Odd => zero_based.is_multiple_of(2),
            Self::Even => !zero_based.is_multiple_of(2),
        }
    }
}

fn digits(input: &str) -> Option<usize> {
    if !input.as_bytes().iter().all(u8::is_ascii_digit) {
        return None;
    }
    input.parse().ok()
}

pub fn position(input: &str) -> Option<usize> {
    digits(input.trim().strip_prefix('(')?.strip_suffix(')')?.trim())
}

struct PageMap<'a> {
    count: usize,
    by_label: HashMap<&'a str, usize>,
    longest_label: usize,
}

impl PageMap<'_> {
    fn label(&self, word: &str) -> Option<usize> {
        if word.len() > self.longest_label {
            return None;
        }
        self.by_label.get(word).copied()
    }

    fn index(&self, word: &str) -> Result<usize, PrintError> {
        if let Some(page) = self.label(word) {
            return Ok(page);
        }
        let page = position(word).or_else(|| digits(word)).ok_or_else(|| PrintError::NotAPage(word.to_owned()))?;
        page.checked_sub(1).filter(|&page| page < self.count).ok_or(PrintError::OutOfRange(page, self.count))
    }

    fn endpoints(&self, start: &str, end: &str) -> Result<(usize, usize), PrintError> {
        let start = start.trim();
        let end = end.trim();
        let lo = if start.is_empty() { 0 } else { self.index(start)? };
        let hi = if end.is_empty() { self.count.checked_sub(1).ok_or(PrintError::NoPages)? } else { self.index(end)? };
        Ok((lo, hi))
    }

    fn parse_span(&self, text: &str) -> Result<(usize, usize), PrintError> {
        if let Some(index) = self.label(text) {
            return Ok((index, index));
        }
        let Some(simple) = text.split_once('-') else {
            return self.index(text).map(|p| (p, p));
        };

        // Only test splits that could contain a matching hyphenated label. Trim
        // at most the adjacent whitespace once per run, rather than each suffix.
        for (split, _) in text.match_indices('-') {
            let left = &text[..split];
            let right = &text[split + 1..];
            let has_left = left.trim_end().len() <= self.longest_label && self.label(left.trim_end()).is_some() && left.contains('-');
            let has_right = right.trim_start().len() <= self.longest_label && self.label(right.trim_start()).is_some() && right.contains('-');
            if (has_left || has_right)
                && let Ok(span) = self.endpoints(left, right)
            {
                return Ok(span);
            }
        }
        self.endpoints(simple.0, simple.1)
    }
}

pub fn select_pages(count: usize, range: Option<&str>, labels: &[String], subset: Subset, reverse: bool) -> Result<Vec<usize>, PrintError> {
    let range = range.map(str::trim).filter(|range| !range.is_empty());
    if count == 0 {
        return Err(PrintError::NoPages);
    }
    let Some(range) = range else {
        let (first, step) = match subset {
            Subset::All => (0, 1),
            Subset::Odd => (0, 2),
            Subset::Even => (1, 2),
        };
        return finish((first..count).step_by(step).collect(), reverse);
    };

    let mut pages = PageMap { count, by_label: HashMap::new(), longest_label: 0 };
    for (index, label) in labels.iter().take(count).enumerate() {
        pages.by_label.entry(label.as_str()).or_insert(index);
        pages.longest_label = pages.longest_label.max(label.len());
    }

    let max = count.max(MAX_SELECTED);
    let mut budget = max;
    let mut selected = Vec::new();
    for part in range.split([',', ';']).map(str::trim).filter(|word| !word.is_empty()) {
        let (start, end) = pages.parse_span(part)?;
        budget = budget.checked_sub(start.abs_diff(end).saturating_add(1)).ok_or(PrintError::TooManySelected(max))?;
        if start <= end {
            selected.extend((start..=end).filter(|&page| subset.includes(page)));
        } else {
            selected.extend((end..=start).rev().filter(|&page| subset.includes(page)));
        }
    }
    finish(selected, reverse)
}

pub fn select_listed(count: usize, pages: &[usize], subset: Subset, reverse: bool) -> Result<Vec<usize>, PrintError> {
    let mut selected = Vec::new();
    for &page in pages {
        if page >= count {
            return Err(PrintError::OutOfRange(page.saturating_add(1), count));
        }
        if subset.includes(page) {
            selected.push(page);
        }
    }
    finish(selected, reverse)
}

fn finish(mut pages: Vec<usize>, reverse: bool) -> Result<Vec<usize>, PrintError> {
    if pages.is_empty() {
        return Err(PrintError::NoPages);
    }
    if reverse {
        pages.reverse();
    }
    Ok(pages)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsets_of_all_pages_use_page_numbers_in_print_order() {
        assert_eq!(select_pages(5, None, &[], Subset::Odd, true).unwrap(), [4, 2, 0]);
        assert_eq!(select_pages(5, Some(" "), &[], Subset::Even, false).unwrap(), [1, 3]);
        assert!(matches!(select_pages(1, None, &[], Subset::Even, true), Err(PrintError::NoPages)));
    }

    #[test]
    fn open_ended_range_of_empty_document_is_an_error() {
        assert!(select_pages(0, Some("-"), &[], Subset::All, false).is_err());
    }

    #[test]
    fn plus_sign_is_not_a_page() {
        for r in ["+3", "+2-4", "2-+4"] {
            assert!(matches!(select_pages(5, Some(r), &[], Subset::All, false), Err(PrintError::NotAPage(_))), "accepted {r}");
        }
    }

    #[test]
    fn open_ended_range_covers_all_pages() {
        assert_eq!(select_pages(5, Some("-"), &[], Subset::All, false).unwrap(), vec![0, 1, 2, 3, 4]);
    }

    /// Repeating a range is allowed up to the limit, and refused past it before the pages are
    /// listed: 1,000 pages selected 100 times is the limit, once more is not.
    #[test]
    fn a_range_selects_at_most_the_limit() {
        let whole = vec!["1-"; MAX_SELECTED / 1000].join(",");
        assert_eq!(select_pages(1000, Some(&whole), &[], Subset::All, false).unwrap().len(), MAX_SELECTED);
        let e = select_pages(1000, Some(&format!("{whole},1")), &[], Subset::All, false).unwrap_err();
        assert!(e.to_string().contains("more than 100000 pages"), "{e}");
        // A document longer than the limit can still be printed whole, once.
        assert_eq!(select_pages(MAX_SELECTED + 1, Some("1-"), &[], Subset::All, false).unwrap().len(), MAX_SELECTED + 1);
    }

    /// Labels resolve through one index: the first page with a label wins, and a hyphenated
    /// label works as an endpoint, among many labels and many dashes.
    #[test]
    fn labels_resolve_through_the_index() {
        let labels: Vec<String> = (0..50_000).map(|i| format!("A-{i}")).collect();
        assert_eq!(select_pages(labels.len(), Some("A-3-A-5"), &labels, Subset::All, false).unwrap(), vec![3, 4, 5]);
        let dashes = "-".repeat(10_000);
        assert!(select_pages(labels.len(), Some(&dashes), &labels, Subset::All, false).is_err());
        // a token with no label as long as any of its halves costs no hashing of them
        let long_token = format!("{}A-3", "-".repeat(200_000));
        assert!(select_pages(labels.len(), Some(&long_token), &labels, Subset::All, false).is_err());
        let twice = vec!["x".to_string(), "x".to_string()];
        assert_eq!(select_pages(2, Some("x"), &twice, Subset::All, false).unwrap(), vec![0]);
    }
}
