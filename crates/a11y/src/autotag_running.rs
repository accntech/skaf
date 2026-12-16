//! Detect recurring text at the physical top and bottom of rotated pages.
use crate::autotag_roles::{Evidence, HEADING_SIZE_RATIO, MAX_KEPT_CHARS};
use std::collections::HashMap;
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Edge {
    Top,
    Bottom,
}
impl Edge {
    pub(crate) fn subtype(self) -> &'static str {
        if self == Self::Top { "Header" } else { "Footer" }
    }
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub rotation: i64,
    pub crop: [f64; 4],
}
pub(crate) struct PageText<'a> {
    pub frame: Frame,
    pub objects: &'a [Evidence],
}
impl Frame {
    fn span(&self, rect: [f64; 4]) -> [f64; 2] {
        let angle = self.rotation.rem_euclid(360);
        let axis = usize::from(!matches!(angle, 90 | 270));
        let sign = if matches!(angle, 90 | 180) { -1. } else { 1. };
        let (a, b) = (rect[axis] * sign, rect[axis + 2] * sign);
        [a.min(b), a.max(b)]
    }
    fn edge(&self, item: &Evidence) -> Option<(Edge, f64)> {
        let [low, high] = self.span(self.crop);
        let [y0, y1] = self.span(item.extent?);
        if item.chars == 0 || y0 < low || y1 > high || item.text.chars().nth(MAX_KEPT_CHARS - 1).is_some() {
            return None;
        }
        let band = 0.15 * (high - low);
        if y0 >= high - band {
            Some((Edge::Top, high - y1))
        } else if y1 <= low + band {
            Some((Edge::Bottom, y0 - low))
        } else {
            None
        }
    }
}
fn is_roman(mut text: &str) -> bool {
    if text.is_empty() || text.len() > 15 {
        return false;
    }
    for digit in [
        ["mmm", "mm", "m", "", "", "", "", "", ""],
        ["cm", "dccc", "dcc", "dc", "d", "cd", "ccc", "cc", "c"],
        ["xc", "lxxx", "lxx", "lx", "l", "xl", "xxx", "xx", "x"],
        ["ix", "viii", "vii", "vi", "v", "iv", "iii", "ii", "i"],
    ] {
        if let Some(rest) = digit.into_iter().find_map(|prefix| text.strip_prefix(prefix)) {
            text = rest;
        }
    }
    text.is_empty()
}
fn folded(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}
fn normalise(input: &str) -> String {
    let text = folded(input);
    if let Some(n) = text.strip_prefix("page ")
        && is_roman(n)
    {
        return "page #".into();
    }
    if is_roman(&text) {
        return "#".into();
    }
    let mut out = String::with_capacity(text.len());
    let mut digits = false;
    for c in text.chars() {
        if !c.is_ascii_digit() {
            out.push(c);
            digits = false;
        } else if !digits {
            out.push('#');
            digits = true;
        }
    }
    out
}
fn is_page_number(key: &str) -> bool {
    matches!(key.trim_matches(&[' ', '(', ')', '[', ']', '—', '–', '-'][..]), "#" | "page #" | "p. #" | "# of #" | "page # of #" | "#/#" | "# / #")
}
struct Position {
    page: usize,
    slot: usize,
    margin: f64,
}
/// Merge overlapping four-point windows. Each page has a single vote,
/// regardless of the number of matching text objects on that page.
fn windows(list: &[Position], min_pages: usize) -> Vec<std::ops::Range<usize>> {
    let mut windows: Vec<std::ops::Range<usize>> = Vec::new();
    let mut counts = HashMap::<usize, usize>::new();
    let mut start = 0;
    for (end, item) in list.iter().enumerate() {
        *counts.entry(item.page).or_default() += 1;
        while item.margin - list[start].margin > 4. {
            let page = list[start].page;
            if let Some(n) = counts.get_mut(&page) {
                *n -= 1;
                if *n == 0 {
                    counts.remove(&page);
                }
            }
            start += 1;
        }
        if counts.len() < min_pages {
            continue;
        }
        if let Some(prev) = windows.last_mut()
            && start < prev.end
        {
            prev.end = end + 1;
        } else if windows.len() == 8 {
            break;
        } else {
            windows.push(start..end + 1);
        }
    }
    windows
}
pub(crate) fn find(pages: &[PageText<'_>], body: Option<f64>) -> Vec<Vec<Option<Edge>>> {
    let mut result: Vec<_> = pages.iter().map(|p| vec![None; p.objects.len()]).collect();
    if pages.len() < 2 {
        return result;
    }
    let mut buckets = HashMap::<(Edge, String), Vec<Position>>::new();
    for (page, p) in pages.iter().enumerate() {
        for (slot, ev) in p.objects.iter().enumerate() {
            if let Some((edge, margin)) = p.frame.edge(ev)
                && margin.is_finite()
            {
                let key = normalise(&ev.text);
                if !key.is_empty() {
                    buckets.entry((edge, key)).or_default().push(Position { page, slot, margin });
                }
            }
        }
    }
    let threshold = (pages.len() * 2).div_ceil(5).max(2);
    let get = |p: &Position| &pages[p.page].objects[p.slot];
    for ((edge, key), mut group) in buckets {
        if group.len() < threshold {
            continue;
        }
        group.sort_unstable_by(|x, y| x.margin.total_cmp(&y.margin));
        for range in windows(&group, threshold) {
            let matched = &group[range];
            if let Some(base) = body
                && !is_page_number(&key)
                && matched.iter().map(get).all(|e| e.letters && e.size >= base * HEADING_SIZE_RATIO)
            {
                let first = folded(&get(&matched[0]).text);
                if matched.iter().skip(1).map(get).any(|ev| folded(&ev.text) != first) {
                    continue;
                }
            }
            for hit in matched {
                result[hit.page][hit.slot] = Some(edge);
            }
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: Frame = Frame { rotation: 0, crop: [0.0, 0.0, 612.0, 792.0] };

    /// One line of 10-unit text at baseline `y`.
    fn line(text: &str, y: f64) -> Evidence {
        Evidence {
            size: 10.0,
            lines: 1,
            chars: text.chars().filter(|c| !c.is_whitespace()).count(),
            letters: true,
            text: text.into(),
            extent: Some([72.0, y, 72.0, y + 10.0]),
            ..Evidence::default()
        }
    }

    fn run(pages: &[Vec<Evidence>], body: Option<f64>) -> Vec<Vec<Option<Edge>>> {
        let text: Vec<PageText<'_>> = pages.iter().map(|objects| PageText { frame: LETTER, objects }).collect();
        find(&text, body)
    }

    #[test]
    fn digits_and_roman_numerals_match_any_number() {
        assert_eq!(normalise("Page 12  of 30"), "page # of #");
        assert_eq!(normalise("Annual Report 2026"), "annual report #");
        assert_eq!(normalise("xiv"), "#");
        assert_eq!(normalise("Page IX"), "page #");
        assert_eq!(normalise("mid"), "mid", "not a canonical numeral");
        assert_eq!(normalise("Chapter iv"), "chapter iv", "a numeral after another word is a word");
        assert!(is_page_number("#") && is_page_number("page # of #") && is_page_number("- # -") && is_page_number("[p. #]"));
        assert!(!is_page_number("chapter #") && !is_page_number("page") && !is_page_number("annual report #"));
        assert!(is_roman("mmmcmxcix") && !is_roman("iiii") && !is_roman("ic") && !is_roman(""));
    }

    #[test]
    fn a_header_and_a_numbered_footer_repeat_but_a_body_line_does_not() {
        let page = |n: usize| vec![line("Annual report", 760.0), line("Repeated body line", 400.0), line(&format!("Page {n}"), 30.0)];
        let found = run(&[page(1), page(2), page(3)], Some(10.0));
        for page in found {
            assert_eq!(page, [Some(Edge::Top), None, Some(Edge::Bottom)]);
        }
    }

    #[test]
    fn a_single_page_has_no_running_text() {
        let found = run(&[vec![line("Annual report", 760.0), line("1", 30.0)]], Some(10.0));
        assert_eq!(found, [[None, None]]);
    }

    #[test]
    fn text_on_too_few_pages_or_at_another_height_is_not_running() {
        // Five pages: the footer on one of them, the header 20 units lower on each.
        let pages: Vec<Vec<Evidence>> = (0..5u32)
            .map(|i| {
                let mut page = vec![line("Header", 760.0 - f64::from(i) * 20.0)];
                if i < 1 {
                    page.push(line("Draft", 30.0));
                }
                page
            })
            .collect();
        assert!(run(&pages, None).iter().flatten().all(Option::is_none));
        // Within the tolerance, alternate headers on two of five pages qualify.
        let pages: Vec<Vec<Evidence>> = (0..5u32).map(|i| vec![line(if i % 2 == 0 { "Left" } else { "Right" }, 760.0 + f64::from(i))]).collect();
        let found = run(&pages, None);
        assert!(found.iter().flatten().all(|e| *e == Some(Edge::Top)), "{found:?}");
    }

    #[test]
    fn distinct_pages_are_counted_not_objects() {
        // Six pages need three. Copies at 30 and 32 on the first page and one at 31 on the second
        // are three objects in a row by height, but only two pages.
        let note = |y: f64| line("Note", y);
        let mut pages = vec![vec![note(30.0), note(32.0)], vec![note(31.0)], Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        assert!(run(&pages, None).iter().flatten().all(Option::is_none));
        pages[2].push(note(31.0));
        assert!(run(&pages, None).iter().flatten().any(Option::is_some), "on three pages it runs");
    }

    #[test]
    fn each_qualifying_cluster_of_heights_counts() {
        // Six pages need three: "Note" 20 units below the top on three pages and 40 below on the
        // other three, plus a second copy on the first page just inside the first cluster.
        let at = |distance: f64| line("Note", 792.0 - 10.0 - distance);
        let pages = vec![vec![at(20.0), at(21.0)], vec![at(20.0)], vec![at(20.0)], vec![at(40.0)], vec![at(40.0)], vec![at(40.0)]];
        let found = run(&pages, None);
        assert!(found.iter().flatten().all(|e| *e == Some(Edge::Top)), "{found:?}");
        // On two pages, a copy every 10 units from 20 down puts 9 clusters in the band, past the cap.
        let column: Vec<Evidence> = (0..12u32).map(|i| at(20.0 + f64::from(i) * 10.0)).collect();
        let found = run(&[column.clone(), column], None);
        let marked = found.iter().flatten().filter(|e| e.is_some()).count();
        assert_eq!(marked, 16, "8 clusters on 2 pages: {found:?}");
    }

    #[test]
    fn overlapping_qualifying_spans_of_heights_both_count() {
        // Six pages need three: "Note" 20 units below the top on two pages, 24 on one and 28 on
        // two. 20..24 and 24..28 each cover three pages and share the copy at 24.
        let at = |distance: f64| line("Note", 792.0 - 10.0 - distance);
        let pages = vec![vec![at(20.0)], vec![at(20.0)], vec![at(24.0)], vec![at(28.0)], vec![at(28.0)], Vec::new()];
        let found = run(&pages, None);
        assert_eq!(found.iter().flatten().filter(|e| **e == Some(Edge::Top)).count(), 5, "{found:?}");
    }

    #[test]
    fn heading_sized_text_that_changes_is_a_heading_not_a_header() {
        let big = |text: &str| Evidence { size: 20.0, ..line(text, 750.0) };
        let found = run(&[vec![big("Chapter 1")], vec![big("Chapter 2")]], Some(10.0));
        assert_eq!(found, [[None], [None]]);
        let found = run(&[vec![big("Annual report")], vec![big("Annual report")]], Some(10.0));
        assert_eq!(found, [[Some(Edge::Top)], [Some(Edge::Top)]], "the same large text on every page is still a header");
        let number = |text: &str| Evidence { letters: false, ..big(text) };
        let found = run(&[vec![number("12")], vec![number("13")]], Some(10.0));
        assert_eq!(found, [[Some(Edge::Top)], [Some(Edge::Top)]], "a large page number is still a page number");
        let found = run(&[vec![big("xii")], vec![big("xiii")]], Some(10.0));
        assert_eq!(found, [[Some(Edge::Top)], [Some(Edge::Top)]], "so is a large roman one");
        let found = run(&[vec![big("Page 1")], vec![big("Page 2")], vec![big("- 3 of 9 -")], vec![big("- 4 of 9 -")]], Some(10.0));
        assert!(found.iter().flatten().all(|e| *e == Some(Edge::Top)), "a labelled page number is too: {found:?}");
    }

    #[test]
    fn a_heading_differing_only_in_case_or_spacing_does_not_change() {
        let big = |text: &str| Evidence { size: 18.0, ..line(text, 750.0) };
        let found = run(&[vec![big("ANNUAL REPORT")], vec![big("Annual  report")]], Some(12.0));
        assert_eq!(found, [[Some(Edge::Top)], [Some(Edge::Top)]]);
    }

    #[test]
    fn the_bands_follow_the_displayed_page() {
        // Turned 90° clockwise, the displayed top is the user-space left edge (x = 0).
        let turned = Frame { rotation: 90, crop: [0.0, 0.0, 612.0, 792.0] };
        let side = Evidence { extent: Some([20.0, 300.0, 30.0, 300.0]), ..line("Side title", 0.0) };
        let objects = vec![side];
        let pages = [PageText { frame: turned, objects: &objects }, PageText { frame: turned, objects: &objects }];
        assert_eq!(find(&pages, None), [[Some(Edge::Top)], [Some(Edge::Top)]]);
        assert_eq!(run(&[objects.clone(), objects], None), [[None], [None]], "upright, it sits mid-page");
        // Upside down the displayed top is the user-space bottom; turned 270° it is the right edge.
        let upside = Frame { rotation: 180, ..turned };
        let low = vec![line("Upside down", 30.0)];
        assert_eq!(
            find(&[PageText { frame: upside, objects: &low }, PageText { frame: upside, objects: &low }], None),
            [[Some(Edge::Top)], [Some(Edge::Top)]]
        );
        let left = Frame { rotation: 270, ..turned };
        let right = vec![Evidence { extent: Some([590.0, 300.0, 600.0, 300.0]), ..line("Turned left", 0.0) }];
        assert_eq!(
            find(&[PageText { frame: left, objects: &right }, PageText { frame: left, objects: &right }], None),
            [[Some(Edge::Top)], [Some(Edge::Top)]]
        );
    }

    #[test]
    fn the_bands_follow_the_crop_box() {
        // Cropped to y 100..892, text at 860 is in the top band and text at 760 is not.
        let cropped = Frame { rotation: 0, crop: [0.0, 100.0, 612.0, 892.0] };
        let objects = vec![line("Inside", 860.0), line("Below the band", 760.0)];
        let pages = [PageText { frame: cropped, objects: &objects }, PageText { frame: cropped, objects: &objects }];
        assert_eq!(find(&pages, None), [[Some(Edge::Top), None], [Some(Edge::Top), None]]);
        assert_eq!(run(&[objects.clone(), objects], None)[0], [None, Some(Edge::Top)], "against the media box it is the other way");
    }
}
