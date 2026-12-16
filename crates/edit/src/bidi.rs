//! Recover typing order from visually encoded PDF rows, and lay out edited rows with UAX 9.
//! Each glyph borrows its combining marks from the source. No per-glyph String is needed.
use unicode_bidi::{BidiInfo, Level};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Right,
    Left,
    Digit,
    Other,
}
use Direction::*;

fn digit(c: char) -> bool {
    matches!(c as u32,48..=57|0x660..=0x669|0x6f0..=0x6f9)
}
pub(crate) fn is_hebrew(c: char) -> bool {
    matches!(c as u32,0xfb1d..=0xfb4f|0x590..=0x5ff)
}
pub(crate) fn is_hebrew_mark(c: char) -> bool {
    matches!(c as u32,0xfb1e|0x5c7|0x5c4..=0x5c5|0x5c1..=0x5c2|0x5bf|0x591..=0x5bd)
}
pub(crate) fn is_rtl(c: char) -> bool {
    matches!(c as u32,0x590..=0x8ff|0xfb1d..=0xfdff|0xfe70..=0xfefc|0x10800..=0x10fff|0x1e800..=0x1efff) && !digit(c)
}
fn combining(c: char) -> bool {
    matches!(c as u32,0x300..=0x36f|0x610..=0x61a|0x64b..=0x65f|0x670|0x6d6..=0x6dc|0x6df..=0x6e4|0x6e7|0x6e8|0x6ea..=0x6ed|0xfe20..=0xfe2f)
        || is_hebrew_mark(c)
}
fn direction(c: char) -> Direction {
    match c {
        c if digit(c) => Digit,
        c if is_rtl(c) => Right,
        c if c.is_alphabetic() => Left,
        _ => Other,
    }
}
pub(crate) fn rtl_base(text: &str) -> bool {
    text.chars()
        .filter(|&c| !combining(c))
        .map(|c| match direction(c) {
            Right => 1isize,
            Left => -1,
            _ => 0,
        })
        .sum::<isize>()
        > 0
}
fn mirror(ch: char) -> char {
    for (l, r) in [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>'), ('«', '»')] {
        if ch == l {
            return r;
        }
        if ch == r {
            return l;
        }
    }
    ch
}
fn balanced(s: &str) -> bool {
    let mut expected = vec![];
    for c in s.chars() {
        if "([{".contains(c) {
            expected.push(mirror(c))
        } else if ")]}".contains(c) && expected.pop() != Some(c) {
            return false;
        }
    }
    expected.is_empty()
}
#[derive(Clone, Copy)]
struct Unit<'a> {
    head: char,
    tail: &'a str,
    dir: Direction,
}
fn units(mut s: &str) -> impl Iterator<Item = Unit<'_>> {
    std::iter::from_fn(move || {
        let head = s.chars().next()?;
        let rest = &s[head.len_utf8()..];
        let n = rest.find(|c| !combining(c)).unwrap_or(rest.len());
        let (tail, next) = rest.split_at(n);
        s = next;
        Some(Unit { head, tail, dir: direction(head) })
    })
}
fn flip(run: &mut [Unit]) {
    run.reverse();
    for u in run {
        u.head = mirror(u.head)
    }
}
fn numbers(run: &mut [Unit]) {
    let mut i = 0;
    while i < run.len() {
        if run[i].dir != Digit {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < run.len() {
            if run[i].dir == Digit {
                i += 1
            } else if run[i].tail.is_empty() && ".,:/-+".contains(run[i].head) && run.get(i + 1).is_some_and(|v| v.dir == Digit) {
                i += 2
            } else {
                break;
            }
        }
        flip(&mut run[start..i])
    }
}
// Only inspect each neutral gap once. Repeated scans to find a neighbour would cost
// quadratic time on long whitespace or punctuation runs.
fn reorder(data: &mut [Unit], rtl: bool, wide: bool) {
    if rtl {
        flip(data)
    }
    let inside = |dir| if rtl { matches!(dir, Left | Digit) } else { dir == Right };
    let mut i = 0;
    while i < data.len() {
        if !inside(data[i].dir) {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        let mut end = i;
        while i < data.len() {
            let dir = data[i].dir;
            if inside(dir) {
                if rtl && !wide && i != end && dir != data[end - 1].dir {
                    break;
                }
                end = i + 1
            } else if !(dir == Other || !rtl && wide && dir == Digit) {
                break;
            }
            i += 1;
        }
        let run = &mut data[start..end];
        flip(run);
        if !rtl && wide {
            numbers(run)
        }
    }
}
pub fn to_logical(visual: &str) -> String {
    if !visual.chars().any(is_rtl) {
        return visual.into();
    }
    let rtl = rtl_base(visual);
    let candidate = |wide| {
        let mut glyphs: Vec<_> = units(visual).collect();
        reorder(&mut glyphs, rtl, wide);
        let mut s = String::with_capacity(visual.len());
        for unit in glyphs {
            s.push(unit.head);
            s.push_str(unit.tail)
        }
        s
    };
    let first = candidate(true);
    let exact = to_visual(&first) == visual;
    if exact && balanced(&first) {
        return first;
    }
    let second = candidate(false);
    let chosen = if first != second && to_visual(&second) == visual && (!exact || balanced(&second)) { second } else { first };
    if !balanced(&chosen) {
        let alt = chosen.chars().map(mirror).collect::<String>();
        if balanced(&alt) {
            return alt;
        }
    }
    chosen
}
pub fn to_visual(logical: &str) -> String {
    if logical.is_ascii() {
        return logical.into();
    }
    let filtered: String = logical.chars().filter(|&c| !matches!(c as u32,0x61c|0x200e|0x200f|0x202a..=0x202e|0x2066..=0x2069)).collect();
    if !filtered.chars().any(is_rtl) {
        return filtered;
    }
    let bidi = BidiInfo::new(&filtered, Some(if rtl_base(&filtered) { Level::rtl() } else { Level::ltr() }));
    let mut output = String::with_capacity(filtered.len());
    let mut stack = vec![];
    for paragraph in &bidi.paragraphs {
        let (levels, ordered) = bidi.visual_runs(paragraph, paragraph.range.clone());
        for span in ordered {
            let piece = &filtered[span.clone()];
            if levels.get(span.start).is_none_or(Level::is_ltr) {
                output.push_str(piece);
                continue;
            }
            stack.extend(units(piece));
            while let Some(u) = stack.pop() {
                output.push(mirror(u.head));
                output.push_str(u.tail)
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a producer writes into the content stream for `logical`.
    fn drawn(logical: &str) -> String {
        to_visual(logical)
    }

    #[test]
    fn the_reported_word_reads_back_in_typing_order() {
        // The report: Edit text showed "בדיוק" (exactly) reversed.
        assert_eq!(drawn("בדיוק"), "קוידב");
        assert_eq!(to_logical("קוידב"), "בדיוק");
    }

    #[test]
    fn hebrew_sentences_numbers_latin_and_brackets_round_trip() {
        for logical in [
            "שלום עולם",
            "עמוד 12 מתוך 40",
            "מחיר: 1,250.50 ₪",
            "השעה 12:30",
            "קובץ PDF חדש",
            "שלום (עולם)",
            "ראו [1] ו-[2]",
            "גרסה 2.0 של Baya PDF נוסחה",
            "hello שלום עולם world",
            "abc שלום def",
            "שלום abc def עולם",
            "Report: דוח שנתי 2026",
            "שלום עולם, עמוד 12 (PDF)",
            "פרק 3 (מבוא)",
            "שָׁלוֹם עוֹלָם",
            "مرحبا بالعالم",
        ] {
            let visual = drawn(logical);
            assert_ne!(visual, logical, "{logical:?} should be reordered");
            assert_eq!(to_visual(&to_logical(&visual)), visual, "{logical:?} drawn as {visual:?}");
            assert_eq!(to_logical(&visual), logical, "{logical:?} drawn as {visual:?}");
        }
    }

    #[test]
    fn ambiguous_lines_still_draw_back_the_same() {
        // "abc 12 םולש" is both "abc שלום 12" and "abc 12 שלום"; either must draw the same.
        for logical in ["abc שלום 12", "שלום 12 abc", "a (ב) c", "דוח Report 2026", "(1) שלום"] {
            let visual = drawn(logical);
            assert_eq!(to_visual(&to_logical(&visual)), visual, "{logical:?}");
        }
    }

    #[test]
    fn brackets_mapped_to_their_logical_character_pair_up() {
        // LibreOffice draws "(טיוטה)" with ToUnicode giving the logical brackets: `)הטויט(`.
        assert_eq!(to_logical(")הטויט("), "(טיוטה)");
        // Brackets mapped to the shape drawn read the same.
        assert_eq!(to_logical("(הטויט)"), "(טיוטה)");
    }

    #[test]
    fn left_to_right_text_is_untouched() {
        for s in ["", "Hello, world (1)", "日本語のテキスト", "Ünïcödé 12:30"] {
            assert_eq!(to_logical(s), s);
            assert_eq!(to_visual(s), s);
        }
    }

    #[test]
    fn points_stay_on_their_letter() {
        // Each point follows its letter in both orders.
        let visual = drawn("שָׁלוֹם");
        let first = visual.chars().next();
        assert_eq!(first, Some('ם'));
        assert!(visual.contains("לוֹ") || visual.contains("וֹל"), "{visual:?}");
        assert_eq!(to_logical(&visual), "שָׁלוֹם");
    }

    #[test]
    fn controls_are_not_drawn_and_hostile_input_does_not_panic() {
        assert_eq!(to_visual("\u{200F}שלום\u{202B}"), "םולש");
        for s in ["\u{05B8}", "\u{05B8}\u{05B8}א", "(((", "א\u{0300}", "1-", "-1א", "א\n\tב", "\u{202E}abc"] {
            let _ = to_visual(&to_logical(s));
        }
        let long = "שלום 12 abc (x) ".repeat(2_000);
        assert_eq!(to_visual(&to_logical(&to_visual(&long))), to_visual(&long));
    }
}
