//! Unified streaming search over glyph and UTF-8 sources. Only the latest
//! query-length window needs source positions. Whole words wait one character
//! for a right boundary, including a zero-width break.
use super::{PageText, TextGlyph};
use std::collections::VecDeque;
use std::ops::Range;

fn hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}')
}
fn selector(c: char) -> bool {
    matches!(c,'\u{fe00}'..='\u{fe0f}'|'\u{e0100}'..='\u{e01ef}')
}
fn word(c: char) -> bool {
    c.is_numeric() || c.is_alphabetic() && !unspaced_script(c)
}
fn expand(c: char, sensitive: bool, mut emit: impl FnMut(char)) {
    if ('\u{fb00}'..='\u{fb06}').contains(&c) {
        for letter in ["ff", "fi", "fl", "ffi", "ffl", "st", "st"][c as usize - 0xfb00].chars() {
            emit(letter);
        }
    } else if sensitive {
        emit(c);
    } else {
        match c {
            'İ' | 'ı' => emit('i'),
            'ς' => emit('σ'),
            _ => c.to_lowercase().for_each(emit),
        }
    }
}
struct Pattern {
    query: Vec<char>,
    fallback: Vec<usize>,
    whole: bool,
    max: usize,
    sensitive: bool,
}
impl Pattern {
    fn build(s: &str, sensitive: bool, whole: bool, max: usize) -> Option<Self> {
        if max == 0 {
            return None;
        }
        let mut query = Vec::new();
        let mut space = false;
        for c in s.chars().filter(|c| !hidden(*c)) {
            if c.is_whitespace() {
                space = !query.is_empty();
                continue;
            }
            if space {
                query.push(' ');
                space = false;
            }
            expand(c, sensitive, |x| query.push(x));
        }
        if query.is_empty() {
            return None;
        }
        let mut p = Self { fallback: vec![0; query.len()], query, whole, max, sensitive };
        for i in 1..p.query.len() {
            p.fallback[i] = p.step(p.fallback[i - 1], p.query[i]);
        }
        Some(p)
    }
    fn step(&self, mut pos: usize, c: char) -> usize {
        loop {
            if self.query[pos] == c {
                return pos + 1;
            }
            if pos == 0 {
                return 0;
            }
            pos = self.fallback[pos - 1];
        }
    }
}
enum MatchState {
    Scanning { prefix: usize },
    ConfirmingBoundary { hit: Range<usize>, fallback: usize },
}

impl Default for MatchState {
    fn default() -> Self {
        Self::Scanning { prefix: 0 }
    }
}

#[derive(Default)]
struct Scan {
    recent: VecDeque<(usize, bool)>,
    last: Option<char>,
    base: Option<char>,
    boundary: bool,
    state: MatchState,
    hits: Vec<Range<usize>>,
}
impl Scan {
    fn feed(&mut self, p: &Pattern, c: char, from: usize, to: usize) {
        if self.hits.len() == p.max {
            return;
        }
        if hidden(c) {
            self.boundary |= c == '\u{200b}';
            return;
        }
        let c = if c.is_whitespace() { ' ' } else { c };
        if c == ' ' && self.last == Some(' ') {
            return;
        }
        let prefix = match std::mem::take(&mut self.state) {
            MatchState::Scanning { prefix } => prefix,
            MatchState::ConfirmingBoundary { hit, .. } if self.boundary || !word(c) => {
                self.hits.push(hit);
                if self.hits.len() == p.max {
                    return;
                }
                0
            }
            MatchState::ConfirmingBoundary { fallback, .. } => fallback,
        };
        let left = self.boundary || !self.last.is_some_and(word);
        self.boundary = false;
        self.last = Some(c);
        if !selector(c) {
            self.base = Some(c);
        }
        if self.recent.len() == p.query.len() {
            self.recent.pop_front();
        }
        self.recent.push_back((from, left));
        let prefix = p.step(prefix, c);
        if prefix < p.query.len() {
            self.state = MatchState::Scanning { prefix };
            return;
        }
        let (start, bounded) = self.recent[0];
        self.state = if p.whole {
            let fallback = p.fallback[prefix - 1];
            if bounded { MatchState::ConfirmingBoundary { hit: start..to, fallback } } else { MatchState::Scanning { prefix: fallback } }
        } else {
            self.hits.push(start..to);
            MatchState::default()
        };
    }
    fn finish(mut self) -> Vec<Range<usize>> {
        if let MatchState::ConfirmingBoundary { hit, .. } = self.state {
            self.hits.push(hit);
        }
        self.hits
    }
}
pub(super) fn find_in_text(text: &str, query: &str, sensitive: bool, whole_words: bool, limit: usize) -> Vec<Range<usize>> {
    let Some(p) = Pattern::build(query, sensitive, whole_words, limit) else { return vec![] };
    let mut scan = Scan::default();
    for (start, c) in text.char_indices() {
        expand(c, sensitive, |ch| scan.feed(&p, ch, start, start + c.len_utf8()));
        if scan.hits.len() == limit {
            break;
        }
    }
    scan.finish()
}
fn new_line(page: &PageText, i: usize) -> bool {
    i > 0 && page.line_of.get(i).is_some_and(|x| Some(x) != page.line_of.get(i - 1))
}
fn hyphen(page: &PageText, i: usize) -> Option<usize> {
    if !new_line(page, i + 1) {
        return None;
    }
    let mut back = page.glyphs.get(i)?.text.char_indices().rev().filter(|(_, c)| !hidden(*c));
    let (at, '-' | '‐') = back.next()? else { return None };
    let last = back.next().map(|(_, c)| c).or_else(|| {
        if new_line(page, i) || page.space_before.get(i) == Some(&true) {
            return None;
        }
        page.glyphs.get(i.checked_sub(1)?)?.text.chars().rev().find(|c| !hidden(*c))
    })?;
    let right = page.glyphs.get(i + 1)?.text.chars().find(|c| !hidden(*c))?;
    (last.is_alphabetic() && right.is_alphabetic()).then_some(at)
}
fn wraps(page: &PageText, i: usize) -> bool {
    let visible = |g: &&TextGlyph| g.text.chars().any(|c| !hidden(c) && !selector(c));
    let from = page.line_of.get(i - 1);
    let to = page.line_of.get(i);
    let a = (0..i).rev().take_while(|&n| page.line_of.get(n) == from).map(|n| &page.glyphs[n]).find(visible).unwrap_or(&page.glyphs[i - 1]);
    let b = (i..page.glyphs.len()).take_while(|&n| page.line_of.get(n) == to).map(|n| &page.glyphs[n]).find(visible).unwrap_or(&page.glyphs[i]);
    let [u, v] = a.direction;
    let delta = |axis: usize| a.quad.iter().zip(b.quad).map(|(l, r)| r[axis] - l[axis]).sum::<f32>() * 0.25;
    let (x, y) = (delta(0), delta(1));
    let height = (a.quad[3][0] - a.quad[0][0]).hypot(a.quad[3][1] - a.quad[0][1]);
    let across = u * y - v * x;
    u * b.direction[0] + v * b.direction[1] > 0.99 && across > height * 0.5 && across <= height * 3. && u * x + v * y < height * 0.5
}
#[derive(Clone, Copy)]
enum WrapSearch {
    Literal,
    Rejoin,
    KeepHyphen,
}

enum LastCharacter {
    Ordinary,
    SoftHyphen,
}

fn scan_page(page: &PageText, p: &Pattern, mode: WrapSearch) -> (Vec<Range<usize>>, bool) {
    let mut scan = Scan::default();
    let mut previous_divider = None;
    let mut any_divider = false;
    let mut last = LastCharacter::Ordinary;
    for (i, g) in page.glyphs.iter().enumerate() {
        let split = hyphen(page, i);
        let mut gap = page.space_before.get(i) == Some(&true);
        if new_line(page, i) {
            let joins = matches!(last, LastCharacter::SoftHyphen) || previous_divider.is_some() && !matches!(mode, WrapSearch::Literal);
            if !joins && !gap {
                let right = page.glyphs[i..]
                    .iter()
                    .zip(&page.line_of[i..])
                    .take_while(|(_, line)| **line == page.line_of[i])
                    .flat_map(|(g, _)| g.text.chars())
                    .find(|c| !hidden(*c));
                gap = !(scan.base.is_some_and(unspaced) && right.is_some_and(unspaced) && wraps(page, i));
            }
            last = LastCharacter::Ordinary;
        }
        if gap && scan.last.is_some() {
            scan.feed(p, ' ', i, i + 1);
        }
        previous_divider = split;
        any_divider |= split.is_some();
        for (offset, c) in g.text.char_indices() {
            if c == '\u{ad}' || !hidden(c) {
                last = if c == '\u{ad}' { LastCharacter::SoftHyphen } else { LastCharacter::Ordinary };
            }
            if matches!(mode, WrapSearch::Rejoin) && Some(offset) == split {
                continue;
            }
            expand(c, p.sensitive, |ch| scan.feed(p, ch, i, i + 1));
        }
        if scan.hits.len() == p.max {
            break;
        }
    }
    (scan.finish(), any_divider)
}
pub(super) fn find(page: &PageText, query: &str, sensitive: bool, whole_words: bool, limit: usize) -> Vec<Range<usize>> {
    let Some(p) = Pattern::build(query, sensitive, whole_words, limit) else { return vec![] };
    let (plain, divided) = scan_page(page, &p, WrapSearch::Literal);
    if !divided {
        return plain;
    }
    let mut streams =
        [plain, scan_page(page, &p, WrapSearch::Rejoin).0, scan_page(page, &p, WrapSearch::KeepHyphen).0].map(|v| v.into_iter().peekable());
    let mut out = Vec::new();
    let mut previous = [0; 3];
    while out.len() < limit {
        let Some((_, _, idx)) = streams.iter_mut().enumerate().filter_map(|(i, it)| it.peek().map(|r| (r.start, std::cmp::Reverse(r.end), i))).min()
        else {
            break;
        };
        let Some(hit) = streams[idx].next() else { break };
        if (0..3).all(|j| j == idx || previous[j] <= hit.start) {
            previous[idx] = hit.end;
            out.push(hit);
        }
    }
    out
}

// The same ideographs and kana take part in both CSS line joining and word boundaries.
fn ideograph_or_kana(cp: u32) -> bool {
    matches!(cp,0x2e80..=0x2fdf|0x3041..=0x30ff|0x3105..=0x312f|0x31a0..=0x31bf|0x31f0..=0x31ff|0x3400..=0x4dbf|0x4e00..=0x9fff|0xf900..=0xfaff|0xff66..=0xff9f|0x1aff0..=0x1b16f|0x20000..=0x3fffd)
}
/// Keep fullwidth Latin, digits and Hangul out of CSS line joining.
fn unspaced(c: char) -> bool {
    let cp = u32::from(c);
    ideograph_or_kana(cp)
        || matches!(cp,0x2fe0..=0x2fff|0x3001..=0x303e|0x3190..=0x319f|0x31c0..=0x31ef|0x321f..=0x325f|0x327f..=0x33ff|0xfe10..=0xfe19|0xfe30..=0xfe6f|0xff01..=0xff0f|0xff1a..=0xff20|0xff3b..=0xff40|0xff5b..=0xff65|0xffe0..=0xffe6|0x16fe0..=0x16fff|0x1b170..=0x1b2ff)
}
fn unspaced_script(c: char) -> bool {
    let cp = u32::from(c);
    ideograph_or_kana(cp)
        || matches!(cp,0xe00..=0x109f|0x1780..=0x17ff|0x3005..=0x3007|0x3031..=0x3035|0x303b..=0x303c|0x3040|0x3100..=0x3104|0xa9e0..=0xa9ff|0xaa60..=0xaa7f|0x3fffe..=0x3ffff)
}
