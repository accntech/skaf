//! Page labels (ISO 32000-2 §12.4.2): "i, ii, iii, 1, 2, A-1…", execution plan M4.4.
//!
//! Labels are a number tree of ranges: from page `start` on, use a numbering `style`, a
//! `prefix` and a first number. [`number_pages`] is Acrobat's "Number pages": relabel pages
//! `from..=to`, and keep every later page showing the label it had before. The tree is written
//! back as one flat `/Nums` array, with ranges that merely continue the previous one merged.

use std::collections::HashSet;

use craft_pdf::cos::page_labels::{
    MAX_LABEL_BYTES, MAX_LABEL_TREE_DEPTH, MAX_LABEL_TREE_WORK, MAX_PREFIX_BYTES, MAX_PREFIX_TOTAL_BYTES, alpha, roman,
};
use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};

use crate::{OrganizeError, page_count, pages_root};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelStyle {
    /// 1, 2, 3
    Decimal,
    /// I, II, III
    UpperRoman,
    /// i, ii, iii
    LowerRoman,
    /// A … Z, AA … ZZ
    UpperAlpha,
    /// a … z, aa … zz
    LowerAlpha,
    /// Prefix only (no number).
    None,
}

const STYLES: [(LabelStyle, &str); 5] = [
    (LabelStyle::Decimal, "D"),
    (LabelStyle::UpperRoman, "R"),
    (LabelStyle::LowerRoman, "r"),
    (LabelStyle::UpperAlpha, "A"),
    (LabelStyle::LowerAlpha, "a"),
];

impl LabelStyle {
    fn from_name(name: &[u8]) -> Self {
        STYLES.iter().find_map(|&(style, key)| (key.as_bytes() == name).then_some(style)).unwrap_or(Self::None)
    }

    fn name(self) -> Option<&'static str> {
        STYLES.get(self as usize).map(|(_, key)| *key)
    }

    /// Format `n` (≥ 1) in this style for previews. If the numeral exceeds 1024 bytes,
    /// use the decimal number. Document editing uses the checked formatter.
    pub fn format(self, n: u32) -> String {
        self.format_checked(n, MAX_LABEL_BYTES).unwrap_or_else(|_| n.to_string())
    }

    fn format_checked(self, n: u32, capacity: usize) -> Result<String, OrganizeError> {
        let too_long = || invalid_label("a label exceeds 1024 UTF-8 bytes");
        let (mut numeral, uppercase) = match self {
            Self::None => return Ok(String::new()),
            Self::Decimal => (n.to_string(), false),
            Self::UpperRoman => (roman(u64::from(n), capacity).ok_or_else(too_long)?, true),
            Self::LowerRoman => (roman(u64::from(n), capacity).ok_or_else(too_long)?, false),
            Self::UpperAlpha => (alpha(u64::from(n), capacity).ok_or_else(too_long)?, true),
            Self::LowerAlpha => (alpha(u64::from(n), capacity).ok_or_else(too_long)?, false),
        };
        if numeral.len() > capacity {
            return Err(too_long());
        }
        if uppercase {
            numeral.make_ascii_uppercase();
        }
        Ok(numeral)
    }
}

/// One labelling range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelRange {
    /// First page (0-based) of the range.
    pub start: usize,
    pub style: LabelStyle,
    pub prefix: String,
    /// The number of the range's first page (`/St`, at least 1).
    pub first: u32,
}

impl LabelRange {
    fn number(&self, page: usize) -> Result<u32, OrganizeError> {
        if self.style == LabelStyle::None {
            return Ok(self.first);
        }
        match page.checked_sub(self.start).and_then(|distance| u32::try_from(distance).ok()) {
            Some(distance) => self.first.checked_add(distance).ok_or_else(|| invalid_label("a page number overflows")),
            None => Err(invalid_label("a page number is too large")),
        }
    }

    fn label(&self, page: usize) -> Result<String, OrganizeError> {
        let capacity = MAX_LABEL_BYTES.checked_sub(self.prefix.len()).ok_or_else(|| invalid_label("a prefix exceeds 1024 UTF-8 bytes"))?;
        let numeral = self.style.format_checked(self.number(page)?, capacity)?;
        let mut result = String::with_capacity(self.prefix.len() + numeral.len());
        result.push_str(&self.prefix);
        result.push_str(&numeral);
        Ok(result)
    }
}

fn invalid_label(reason: &str) -> OrganizeError {
    OrganizeError::Invalid(format!("Page labels could not be processed: {reason}"))
}

fn default_range() -> LabelRange {
    source_physical_range(0, 0)
}

/// The document's label ranges, sorted by start page (empty when it has no `/PageLabels`).
/// This compatibility query returns an empty list for a tree exceeding resource limits.
/// Label display and edits use the checked reader and return an error instead.
pub fn page_label_ranges(doc: &Document) -> Vec<LabelRange> {
    checked_ranges(doc).unwrap_or_default()
}

enum LabelValue<'a> {
    Direct(&'a Object),
    Indirect(std::sync::Arc<Object>),
}

impl LabelValue<'_> {
    fn object(&self) -> &Object {
        match self {
            Self::Direct(object) => object,
            Self::Indirect(object) => object,
        }
    }
}

struct LabelReader<'a> {
    doc: &'a Document,
    work: usize,
    prefix_bytes: usize,
    seen: HashSet<ObjRef>,
    ranges: std::collections::BTreeMap<usize, LabelRange>,
}

impl LabelReader<'_> {
    fn spend(&mut self, cost: usize) -> Result<(), OrganizeError> {
        self.work = self.work.checked_sub(cost).ok_or_else(|| invalid_label("the number tree has too many entries"))?;
        Ok(())
    }

    fn resolve<'a>(&mut self, raw: &'a Object) -> Result<LabelValue<'a>, OrganizeError> {
        let Object::Ref(mut reference) = *raw else { return Ok(LabelValue::Direct(raw)) };
        let mut visited = [reference; MAX_LABEL_TREE_DEPTH];
        for depth in 0..MAX_LABEL_TREE_DEPTH {
            if visited[..depth].contains(&reference) {
                break;
            }
            visited[depth] = reference;
            self.spend(1)?;
            let value = self.doc.get(reference);
            match value.as_ref() {
                Object::Ref(next) => reference = *next,
                _ => return Ok(LabelValue::Indirect(value)),
            }
        }
        Err(invalid_label("a number tree reference is cyclic or too deeply nested"))
    }

    fn entry(&mut self, position: usize, raw: &Object) -> Result<(), OrganizeError> {
        let value = self.resolve(raw)?;
        let Some(dict) = value.object().as_dict() else { return Ok(()) };
        let prefix = match dict.get(b"P") {
            Some(raw) => {
                let value = self.resolve(raw)?;
                if let Some(text) = value.object().as_string() {
                    if text.bytes.len() > MAX_PREFIX_BYTES {
                        return Err(invalid_label("a raw prefix exceeds 2050 bytes"));
                    }
                    text.to_text()
                } else {
                    String::new()
                }
            }
            None => String::new(),
        };
        if prefix.len() > MAX_LABEL_BYTES {
            return Err(invalid_label("a decoded prefix exceeds 1024 UTF-8 bytes"));
        }
        self.prefix_bytes = self.prefix_bytes.checked_sub(prefix.len()).ok_or_else(|| invalid_label("decoded prefixes exceed 4 MiB in total"))?;
        let style = if let Some(style) = dict.get(b"S") {
            self.resolve(style)?.object().as_name().map_or(LabelStyle::None, LabelStyle::from_name)
        } else {
            LabelStyle::None
        };
        let first = if let Some(value) = dict.get(b"St") { self.resolve(value)?.object().as_int().unwrap_or(1).max(1) } else { 1 };
        let first = if style == LabelStyle::None {
            first.min(i64::from(u32::MAX)) as u32
        } else {
            u32::try_from(first).map_err(|_| invalid_label("a first number exceeds the supported integer range"))?
        };
        self.ranges.insert(position, LabelRange { start: position, style, prefix, first });
        Ok(())
    }

    fn read(&mut self, raw: &Object, depth: usize) -> Result<(), OrganizeError> {
        self.spend(1)?;
        if depth > MAX_LABEL_TREE_DEPTH {
            return Err(invalid_label("the number tree is too deep"));
        }
        if raw.as_ref().is_some_and(|reference| !self.seen.insert(reference)) {
            return Err(invalid_label("the number tree repeats a node or contains a cycle"));
        }
        let value = self.resolve(raw)?;
        let Some(node) = value.object().as_dict() else { return Ok(()) };
        if let Some(nums) = node.get(b"Nums")
            && let Some(entries) = self.resolve(nums)?.object().as_array()
        {
            self.spend(entries.len().div_ceil(2))?;
            for [page, raw] in entries.as_chunks::<2>().0 {
                if let Some(position) = page.as_int().and_then(|number| usize::try_from(number).ok()) {
                    self.entry(position, raw)?;
                }
            }
        }
        if let Some(kids) = node.get(b"Kids")
            && let Some(children) = self.resolve(kids)?.object().as_array()
        {
            self.spend(children.len())?;
            if !children.is_empty() && depth == MAX_LABEL_TREE_DEPTH {
                return Err(invalid_label("the number tree is too deep"));
            }
            for child in children {
                self.read(child, depth + 1)?;
            }
        }
        Ok(())
    }
}

fn checked_ranges(doc: &Document) -> Result<Vec<LabelRange>, OrganizeError> {
    let Some(root) = doc.root() else { return Ok(Vec::new()) };
    let catalog = doc.get(root);
    let Some(tree) = catalog.as_dict().and_then(|c| c.get(b"PageLabels")) else { return Ok(Vec::new()) };
    let mut reader = LabelReader {
        doc,
        work: MAX_LABEL_TREE_WORK,
        prefix_bytes: MAX_PREFIX_TOTAL_BYTES,
        seen: HashSet::new(),
        ranges: std::collections::BTreeMap::new(),
    };
    reader.read(tree, 0)?;
    Ok(reader.ranges.into_values().collect())
}

/// A view of every page's label: the sorted ranges and the page count, with no string kept per
/// page. [`PageLabels::label`] builds one label; [`PageLabels::iter`] builds them one at a time, so
/// memory follows the ranges, not the pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageLabels {
    ranges: Vec<LabelRange>,
    pages: usize,
}

impl PageLabels {
    /// Reads the document's `/PageLabels` and page count. A tree that is cyclic, too deep or too
    /// large is an error.
    pub fn new(doc: &Document) -> Result<Self, OrganizeError> {
        Ok(Self { ranges: checked_ranges(doc)?, pages: page_count(doc)? })
    }

    /// The number of pages the labels cover.
    pub fn pages(&self) -> usize {
        self.pages
    }

    /// The label of page `page` (0-based), as a viewer shows it: a page with no range, or with an
    /// empty range label, shows its physical number. Errors when the range's label cannot be
    /// formatted (over 1,024 UTF-8 bytes, or a number past 32 bits).
    pub fn label(&self, page: usize) -> Result<String, OrganizeError> {
        if page >= self.pages {
            return Err(OrganizeError::NoSuchPage(page));
        }
        let end = self.ranges.partition_point(|range| range.start <= page);
        let covering = self.ranges[..end].last();
        Self::page_label(covering, page)
    }

    fn page_label(covering: Option<&LabelRange>, page: usize) -> Result<String, OrganizeError> {
        let label = covering.map(|range| range.label(page)).transpose()?;
        Ok(label.filter(|value| !value.is_empty()).unwrap_or_else(|| (page + 1).to_string()))
    }

    /// Every page's label, in page order, one at a time. Reading is lenient: a label that cannot
    /// be formatted shows its physical page number, and the other ranges keep their labels.
    pub fn iter(&self) -> impl Iterator<Item = String> + '_ {
        let mut remaining = self.ranges.iter().peekable();
        let mut range = None;
        (0..self.pages).map(move |page| {
            while remaining.peek().is_some_and(|r| r.start <= page) {
                range = remaining.next();
            }
            Self::page_label(range, page).unwrap_or_else(|_| (page + 1).to_string())
        })
    }
}

/// Every page's label, as a viewer shows it. This builds one string per page; for large
/// documents, read single labels or stream them through [`PageLabels`].
pub fn page_labels(doc: &Document) -> Result<Vec<String>, OrganizeError> {
    Ok(PageLabels::new(doc)?.iter().collect())
}

/// Strict check for an edit: every label that the sorted, unique `ranges` produce over `pages`
/// pages must fit. A range is checked from its largest number, so the work follows the ranges
/// (and at most a thousand numbers at each end of a Roman range), not the pages.
fn check_spans<'a>(ranges: impl IntoIterator<Item = &'a LabelRange>, pages: usize) -> Result<(), OrganizeError> {
    let Some(last_page) = pages.checked_sub(1) else { return Ok(()) };
    let mut ranges = ranges.into_iter().peekable();
    while let Some(r) = ranges.next() {
        if r.start > last_page {
            break;
        }
        if r.style == LabelStyle::None {
            continue;
        }
        let end = ranges.peek().map_or(last_page, |next| next.start.saturating_sub(1).min(last_page));
        let lo = u64::from(r.first);
        let hi = lo.saturating_add(u64::try_from(end.saturating_sub(r.start)).unwrap_or(u64::MAX));
        let prefix = u64::try_from(r.prefix.len()).unwrap_or(u64::MAX);
        let remaining = (MAX_LABEL_BYTES as u64).checked_sub(prefix).ok_or_else(|| invalid_label("a prefix exceeds 1024 UTF-8 bytes"))?;
        // Numbers past u32::MAX are never formatted, so a label that is too long comes first.
        if longest_numeral(r.style, lo, hi.min(u64::from(u32::MAX))) > remaining {
            return Err(invalid_label("a label exceeds 1024 UTF-8 bytes"));
        }
        if hi > u64::from(u32::MAX) {
            return Err(invalid_label("a page number overflows"));
        }
    }
    Ok(())
}

/// The longest numeral `style` writes for the numbers `lo..=hi` (`1 <= lo <= hi`), in bytes.
fn longest_numeral(style: LabelStyle, lo: u64, hi: u64) -> u64 {
    // Decimal and alphabetic numerals grow monotonically. Roman numerals can become
    // shorter at a subtractive pair, so their bound needs the entire interval.
    if matches!(style, LabelStyle::UpperRoman | LabelStyle::LowerRoman) {
        return longest_roman(lo, hi);
    }
    match style {
        LabelStyle::Decimal => u64::from(hi.max(1).ilog10() + 1),
        LabelStyle::UpperAlpha | LabelStyle::LowerAlpha => (hi.max(1) - 1) / 26 + 1,
        _ => 0,
    }
}

#[cfg(test)]
fn roman_len(n: u64) -> u64 {
    const UNITS: [u64; 10] = [0, 1, 2, 3, 2, 1, 2, 3, 4, 2];
    let digit = |place: u64| UNITS[(place % 10) as usize];
    n / 1000 + digit(n / 100) + digit(n / 10) + digit(n)
}

/// The maximum length of a Roman numeral in a range. The thousands are additive;
/// the remaining three digits each contribute the length of their subtractive form.
fn longest_roman(lo: u64, hi: u64) -> u64 {
    fn below_thousand(lo: u64, hi: u64) -> u64 {
        const LENGTH: [u64; 10] = [0, 1, 2, 3, 2, 1, 2, 3, 4, 2];
        let mut best = [None; 4];
        best[3] = Some(0u64);
        for place in [100, 10, 1] {
            let lower = (lo / place % 10) as usize;
            let upper = (hi / place % 10) as usize;
            let mut next = [None; 4];
            for (state, score) in best.into_iter().enumerate() {
                let Some(score) = score else { continue };
                let start = if state & 2 == 0 { 0 } else { lower };
                let end = if state & 1 == 0 { 9 } else { upper };
                for (digit, &length) in LENGTH.iter().enumerate().take(end + 1).skip(start) {
                    let tight = ((usize::from(digit == lower) << 1) | usize::from(digit == upper)) & state;
                    next[tight] = Some(next[tight].unwrap_or(0).max(score + length));
                }
            }
            best = next;
        }
        best.into_iter().flatten().max().unwrap_or(0)
    }

    let (first, last) = (lo / 1000, hi / 1000);
    if first == last {
        return first + below_thousand(lo % 1000, hi % 1000);
    }
    let head = first + below_thousand(lo % 1000, 999);
    let tail = last + below_thousand(0, hi % 1000);
    let middle = if last - first >= 2 { last - 1 + 12 } else { 0 };
    head.max(tail).max(middle)
}

/// Whether a tree of `ranges` entries, as [`set_page_label_ranges`] writes it, reads back within
/// the shared budget: the reader charges the node, its reference, one per entry and one per
/// entry's indirect label dictionary.
fn written_tree_fits(ranges: usize) -> bool {
    const ROOT_COST: usize = 2;
    const ENTRY_COST: usize = 2;
    ranges <= MAX_LABEL_TREE_WORK.saturating_sub(ROOT_COST) / ENTRY_COST
}

/// Replace all label ranges (an empty list removes `/PageLabels`).
pub fn set_page_label_ranges(doc: &mut Document, ranges: &[LabelRange]) -> Result<(), OrganizeError> {
    pages_root(doc)?;
    let root = doc.root().ok_or(OrganizeError::NoPageTree)?;
    if ranges.is_empty() {
        doc.update_dict(root, |c| {
            c.remove(b"PageLabels");
        })?;
        return Ok(());
    }
    if !written_tree_fits(ranges.len()) {
        return Err(invalid_label("the number tree has too many entries"));
    }
    // Validate every range and all effective labels before changing any document object.
    let mut budget = MAX_PREFIX_TOTAL_BYTES;
    let mut ordered = Vec::with_capacity(ranges.len());
    for range in ranges {
        if range.first == 0 || i64::try_from(range.start).is_err() {
            return Err(invalid_label("range starts and first numbers must be valid positive PDF integers"));
        }
        range.label(range.start)?;
        budget = budget.checked_sub(range.prefix.len()).ok_or_else(|| invalid_label("decoded prefixes exceed 4 MiB in total"))?;
        ordered.push(range);
    }
    ordered.sort_unstable_by_key(|range| range.start);
    if ordered.as_slice().windows(2).any(|adjacent| adjacent[0].start == adjacent[1].start) {
        return Err(invalid_label("range start pages must be unique"));
    }
    check_spans(ordered.iter().copied(), page_count(doc)?)?;
    let mut nums = Vec::with_capacity(2 * ordered.len());
    for range in ordered {
        let mut spec = Dict::new();
        let style = range.style.name().map(Object::name);
        let prefix = (!range.prefix.is_empty()).then(|| Object::String(PdfString::text(&range.prefix)));
        let number = (range.first != 1).then_some(Object::Int(i64::from(range.first)));
        for (key, value) in [(b"S".as_slice(), style), (b"P", prefix), (b"St", number)] {
            if let Some(value) = value {
                spec.set(key.to_vec(), value);
            }
        }
        nums.extend([Object::Int(range.start as i64), Object::Ref(doc.add(spec))]);
    }
    let mut tree = Dict::new();
    tree.set(b"Nums".to_vec(), Object::Array(nums));
    let tree = doc.add(Object::Dict(tree));
    doc.update_dict(root, |c| c.set(b"PageLabels".to_vec(), Object::Ref(tree)))?;
    Ok(())
}

/// After `deleted` pages (0-based, as they were numbered before the delete) are gone, move the label
/// ranges with the pages they label: a range starts as many pages earlier as were deleted before
/// it, and keeps its first number, so numbering continues over the gap as in Acrobat. A range whose
/// first page went starts on the next page left; one left with no pages gives way to the next.
/// A tree that can't be read is left as it is: the delete still goes ahead.
pub(crate) fn drop_deleted_pages(doc: &mut Document, deleted: &[usize]) -> Result<(), OrganizeError> {
    let Ok(old) = checked_ranges(doc) else { return Ok(()) };
    let mut deleted = deleted.to_vec();
    deleted.sort_unstable();
    deleted.dedup();
    let mut ranges: Vec<LabelRange> = Vec::with_capacity(old.len());
    let mut passed = deleted.into_iter().peekable();
    let mut offset = 0usize;
    for r in &old {
        while passed.next_if(|page| *page < r.start).is_some() {
            offset += 1;
        }
        let start = r.start.saturating_sub(offset);
        if ranges.last().is_some_and(|previous| previous.start == start) {
            ranges.pop();
        }
        ranges.push(LabelRange { start, ..r.clone() });
    }
    if ranges == old {
        return Ok(());
    }
    set_page_label_ranges(doc, &ranges)
}

/// Acrobat's "Number pages": label pages `from..=to` (0-based) with `style`, `prefix` and
/// starting number `first`; pages after `to` keep the labels they had.
pub fn number_pages(doc: &mut Document, from: usize, to: usize, style: LabelStyle, prefix: &str, first: u32) -> Result<(), OrganizeError> {
    if prefix.len() > MAX_LABEL_BYTES {
        return Err(invalid_label("a prefix exceeds 1024 UTF-8 bytes"));
    }
    let n = page_count(doc)?;
    if to >= n {
        return Err(OrganizeError::NoSuchPage(to));
    }
    if from > to {
        return Err(OrganizeError::NoSuchPage(from));
    }
    let mut old = checked_ranges(doc)?;
    if old.first().is_none_or(|r| r.start > 0) {
        old.insert(0, default_range());
    }
    let mut merged = Vec::new();
    let mut budget = MAX_PREFIX_TOTAL_BYTES;
    let before = old.partition_point(|range| range.start < from);
    let after = old.partition_point(|range| range.start <= to + 1);
    for range in old[..before].iter().cloned() {
        push_merged_range(&mut merged, &mut budget, range)?;
    }
    push_merged_range(&mut merged, &mut budget, LabelRange { start: from, style, prefix: prefix.to_owned(), first: first.max(1) })?;
    if to + 1 < n {
        let start = to + 1;
        let covering = old.get(after.saturating_sub(1)).cloned().unwrap_or_else(default_range);
        let resumed = LabelRange { start, first: covering.number(start)?, ..covering };
        push_merged_range(&mut merged, &mut budget, resumed)?;
        for range in old[after..].iter().cloned() {
            push_merged_range(&mut merged, &mut budget, range)?;
        }
    }
    // Plain 1, 2, 3 everywhere is what a document without labels shows: remove them.
    if merged.len() == 1 && merged[0] == default_range() {
        merged.clear();
    }
    set_page_label_ranges(doc, &merged)
}

fn push_merged_range(merged: &mut Vec<LabelRange>, prefix_left: &mut usize, r: LabelRange) -> Result<(), OrganizeError> {
    if let Some(previous) = merged.last()
        && previous.style == r.style
        && previous.prefix == r.prefix
        && previous.number(r.start).ok() == Some(r.first)
    {
        return Ok(());
    }
    let fits = written_tree_fits(merged.len() + 1);
    if !fits {
        return Err(invalid_label("the number tree has too many entries"));
    }
    *prefix_left = prefix_left.checked_sub(r.prefix.len()).ok_or_else(|| invalid_label("decoded prefixes exceed 4 MiB in total"))?;
    merged.push(r);
    Ok(())
}

/// Decimal numbering that shows the source page's physical number (`src_page` is 0-based).
fn source_physical_range(dst_start: usize, src_page: usize) -> LabelRange {
    let first_physical = u32::try_from(src_page).ok().and_then(|number| number.checked_add(1)).unwrap_or(1);
    LabelRange { start: dst_start, style: LabelStyle::Decimal, prefix: String::new(), first: first_physical }
}

/// Whether `set_page_label_ranges` can store `r` while it covers `r.start..end` (`end` exclusive).
/// Entry-count and aggregate-prefix limits stay hard errors in [`push_merged_range`].
fn range_writable(r: &LabelRange, end: usize) -> bool {
    r.label(r.start).is_ok() && check_spans(std::slice::from_ref(r), end).is_ok()
}

/// Append the label ranges that `pages` (0-based indices in `src`) carry when placed at
/// `dst_start` in an output document. Sets `has_labels` when `src` has `/PageLabels`.
pub(crate) fn collect_page_labels(
    src: &Document,
    pages: &[usize],
    dst_start: usize,
    out: &mut Vec<LabelRange>,
    has_labels: &mut bool,
) -> Result<(), OrganizeError> {
    if pages.is_empty() {
        return Ok(());
    }
    SourceLabels::read(src).collect(pages, dst_start, out, has_labels)
}

/// Normalized label ranges can outlive the source document when assembling interleaved pages.
pub(crate) struct SourceLabels {
    ranges: Vec<LabelRange>,
    explicit: bool,
}

impl SourceLabels {
    pub(crate) fn read(src: &Document) -> Self {
        let mut ranges = checked_ranges(src).unwrap_or_default();
        let explicit = !ranges.is_empty();
        for label in &mut ranges {
            if label.style == LabelStyle::None && label.prefix.is_empty() {
                *label = source_physical_range(label.start, label.start);
            }
        }
        if ranges.first().is_none_or(|first| first.start != 0) {
            ranges.insert(0, default_range());
        }

        Self { ranges, explicit }
    }

    pub(crate) fn collect(&self, pages: &[usize], dst_start: usize, out: &mut Vec<LabelRange>, has_labels: &mut bool) -> Result<(), OrganizeError> {
        if pages.is_empty() {
            return Ok(());
        }
        *has_labels |= self.explicit;
        let ranges = &self.ranges;
        let mut budget = MAX_PREFIX_TOTAL_BYTES.saturating_sub(out.iter().map(|label| label.prefix.len()).sum());
        let mut destination = dst_start;
        for run in pages.chunk_by(|from, to| from.checked_add(1) == Some(*to)) {
            let Some(&first) = run.first() else { continue };
            let end = first.saturating_add(run.len());
            let mut index = ranges.partition_point(|label| label.start <= first).saturating_sub(1);
            let mut source = first;
            while let Some(label) = ranges.get(index) {
                let segment_end = ranges.get(index + 1).map_or(end, |next| end.min(next.start));
                let length = segment_end.saturating_sub(source);
                let mapped = match label.number(source) {
                    Ok(first) => LabelRange { start: destination, style: label.style, prefix: label.prefix.clone(), first },
                    Err(_) => source_physical_range(destination, source),
                };
                let range =
                    if range_writable(&mapped, destination.saturating_add(length)) { mapped } else { source_physical_range(destination, source) };
                push_merged_range(out, &mut budget, range)?;
                destination = destination.saturating_add(length);
                if segment_end == end {
                    break;
                }
                source = segment_end;
                index += 1;
            }
            // Saturated physical indices may represent fewer pages than the input run.
            destination = destination.saturating_add(run.len().saturating_sub(end.saturating_sub(first)));
        }
        Ok(())
    }
}

/// Write collected page label ranges to `dst` when at least one source carried `/PageLabels`.
pub(crate) fn finish_page_labels(dst: &mut Document, ranges: &[LabelRange], has_labels: bool) -> Result<(), OrganizeError> {
    if has_labels && !ranges.is_empty() {
        set_page_label_ranges(dst, ranges)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No limit on the whole sequence: 4,097 labels of 1,024 bytes (over 4 MiB in total) are all
    /// readable, one at a time or by page.
    #[test]
    fn label_view_has_no_aggregate_limit() {
        let range = LabelRange { start: 0, style: LabelStyle::None, prefix: "x".repeat(MAX_LABEL_BYTES), first: u32::MAX };
        let view = PageLabels { ranges: vec![range], pages: 4_097 };
        assert_eq!(view.iter().map(|label| label.len()).sum::<usize>(), 4_097 * MAX_LABEL_BYTES);
        assert_eq!(view.label(4_096).unwrap(), "x".repeat(MAX_LABEL_BYTES));
    }

    /// The view keeps the ranges, not one label per page: a billion-page document costs no more to
    /// view than a short one, and a late label is built without the labels before it.
    #[test]
    fn label_view_does_not_grow_with_the_page_count() {
        let prefix = "x".repeat(1000);
        let range = LabelRange { start: 0, style: LabelStyle::Decimal, prefix: prefix.clone(), first: 1 };
        let view = PageLabels { ranges: vec![range], pages: 1_000_000_000 };
        assert_eq!(view.label(999_999_999).unwrap(), format!("{prefix}1000000000"));
        assert_eq!(view.iter().take(2).collect::<Vec<_>>(), [format!("{prefix}1"), format!("{prefix}2")]);
        assert_eq!(view.label(1_000_000_000), Err(OrganizeError::NoSuchPage(1_000_000_000)));
    }

    /// The numeral length formula and the bounded Roman search agree with the formatter.
    #[test]
    fn numeral_bounds_match_the_formatters() {
        for n in (1..=3_000u64).chain([9_999, 10_000, 999_999, 1_000_000, 1_012_888, 1_013_888, u64::from(u32::MAX)]) {
            match roman(n, MAX_LABEL_BYTES) {
                Some(numeral) => assert_eq!(roman_len(n), numeral.len() as u64, "{n}"),
                None => assert!(roman_len(n) > MAX_LABEL_BYTES as u64, "{n}"),
            }
        }
        assert_eq!(longest_numeral(LabelStyle::UpperRoman, 888, 888), 12);
        assert_eq!(longest_numeral(LabelStyle::Decimal, 1, 1_000), 4);
        assert_eq!(longest_numeral(LabelStyle::LowerAlpha, 1, 27), 2);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..400 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let lo = 1 + (seed >> 33) % 3_000_000;
            let hi = lo + (seed >> 40) % 2_500;
            assert_eq!(longest_roman(lo, hi), (lo..=hi).map(roman_len).max().unwrap_or_default(), "{lo}..={hi}");
        }
    }

    /// The edit check accepts exactly the ranges whose every label the per-page check accepts,
    /// including spans that cross a thousand, numbers past 32 bits and long prefixes.
    #[test]
    fn span_check_agrees_with_per_label_checks() {
        let styles = [LabelStyle::None, LabelStyle::Decimal, LabelStyle::UpperRoman, LabelStyle::LowerAlpha];
        let firsts = [1, 3, 990, 999, 1_012_880, 1_013_990, 1_014_000, u32::MAX - 30, u32::MAX];
        let prefixes = [0, 500, 1000, 1010, 1020, 1024];
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |bound: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            usize::try_from((seed >> 33) % bound as u64).unwrap_or_default()
        };
        for _ in 0..3_000 {
            let pages = next(60);
            let count = 1 + next(3);
            let mut starts: Vec<usize> = (0..count).map(|_| next(pages + 3)).collect();
            starts.sort_unstable();
            starts.dedup();
            let mut ranges = Vec::new();
            for start in starts {
                let style = styles[next(styles.len())];
                let prefix = "p".repeat(prefixes[next(prefixes.len())]);
                let first = firsts[next(firsts.len())];
                ranges.push(LabelRange { start, style, prefix, first });
            }
            let per_label = (0..pages).all(|p| ranges.iter().rev().find(|r| r.start <= p).is_none_or(|r| r.label(p).is_ok()));
            assert_eq!(check_spans(&ranges, pages).is_ok(), per_label, "{ranges:?} over {pages} pages");
        }
    }

    #[test]
    fn styles_format_like_the_spec() {
        assert_eq!(LabelStyle::LowerRoman.format(14), "xiv");
        assert_eq!(LabelStyle::UpperRoman.format(1994), "MCMXCIV");
        assert_eq!(LabelStyle::UpperAlpha.format(1), "A");
        assert_eq!(LabelStyle::UpperAlpha.format(27), "AA");
        assert_eq!(LabelStyle::LowerAlpha.format(53), "aaa");
        assert_eq!(LabelStyle::None.format(5), "");
    }
}
