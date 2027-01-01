//! Recover clipboard line breaks by matching HTML text runs against the plain clipboard text.

use std::borrow::Cow;
use std::ops::Range;

use super::{
    entities::reference,
    lex::{Lexer, Token},
};

const IGNORED: &[&str] = &["head", "script", "style", "title"];
const INLINE: &[&str] = &[
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "cite", "code", "data", "del", "dfn", "em", "font", "i", "ins", "kbd", "label", "mark", "q",
    "s", "samp", "small", "span", "strike", "strong", "sub", "sup", "time", "tt", "u", "var",
];
const FAILED_SEARCH_BUDGET: usize = 256 << 20;
const PIECE_COST: usize = 32;

fn next_word(text: &str) -> Option<(&str, usize, &str)> {
    let first = text.find(|ch: char| !ch.is_whitespace())?;
    let leading = text[..first].bytes().filter(|&byte| byte == b'\n').count();
    let rest = &text[first..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    Some((&rest[..end], leading, &rest[end..]))
}

#[derive(Clone, Default)]
enum Gap {
    #[default]
    Empty,
    Whitespace {
        source_feeds: usize,
        range: Range<usize>,
    },
    Tagged {
        whitespace: bool,
        range: Range<usize>,
    },
}

impl Gap {
    fn add_whitespace(&mut self, ch: char, span: Range<usize>) {
        let feeds = usize::from(ch == '\n');
        match self {
            Self::Empty => *self = Self::Whitespace { source_feeds: feeds, range: span },
            Self::Whitespace { source_feeds, range } => {
                *source_feeds += feeds;
                if range.end == span.start {
                    range.end = span.end;
                } else {
                    *range = span;
                }
            }
            Self::Tagged { whitespace, range } => {
                *whitespace = true;
                if range.end == span.start {
                    range.end = span.end;
                }
            }
        }
    }

    fn at_tag(&mut self, at: usize, open: bool) {
        let (whitespace, range) = match std::mem::take(self) {
            Self::Empty => (false, at..at),
            Self::Whitespace { range, .. } => (true, if open { range } else { at..at }),
            Self::Tagged { whitespace, range } => (whitespace, if open { range } else { at..at }),
        };
        *self = Self::Tagged { whitespace, range };
    }

    fn has_whitespace(&self) -> bool {
        matches!(self, Self::Whitespace { .. } | Self::Tagged { whitespace: true, .. })
    }

    fn break_edit(&self, lines: usize) -> Option<Edit> {
        let (range, breaks) = match self {
            Self::Whitespace { source_feeds, range } => (range, lines.min(*source_feeds)),
            Self::Tagged { range, .. } => (range, lines),
            Self::Empty => return None,
        };
        (breaks > 0).then(|| Edit { range: range.clone(), breaks })
    }
}

struct Piece {
    text: Range<usize>,
    before: Gap,
}

#[derive(Default)]
struct Run {
    text: String,
    pieces: Vec<Piece>,
    start: usize,
    pending: Gap,
    before: Gap,
}

impl Run {
    fn piece(&mut self) {
        if self.start < self.text.len() {
            self.pieces.push(Piece { text: self.start..self.text.len(), before: std::mem::take(&mut self.before) });
            self.start = self.text.len();
        }
    }

    fn character(&mut self, ch: char, span: Range<usize>) {
        if ch.is_whitespace() {
            self.piece();
            self.pending.add_whitespace(ch, span);
        } else {
            if self.start == self.text.len() {
                self.before = std::mem::take(&mut self.pending);
            }
            self.text.push(ch);
        }
    }

    fn inline_boundary(&mut self, at: usize, open: bool) {
        self.piece();
        self.pending.at_tag(at, open);
    }

    fn write(&mut self, html: &str, text: &str) {
        let mut offset = text.as_ptr().addr() - html.as_ptr().addr();
        let mut rest = text;
        while let Some(ch) = rest.chars().next() {
            let (ch, width) =
                if ch == '&' { reference(&rest[1..], false).map_or((ch, 1), |(decoded, len)| (decoded, len + 1)) } else { (ch, ch.len_utf8()) };
            self.character(ch, offset..offset + width);
            offset += width;
            rest = &rest[width..];
        }
    }
}

struct Edit {
    range: Range<usize>,
    breaks: usize,
}

fn match_at<'a>(mut word: &'a str, mut rest: &'a str, run: &Run, edits: &mut Vec<Edit>, work: &mut usize) -> Option<&'a str> {
    for (i, piece) in run.pieces.iter().enumerate() {
        let needle = &run.text[piece.text.clone()];
        *work = work.saturating_add(needle.len() + PIECE_COST);
        if i != 0 && word.is_empty() {
            let Some((next, before_lines, after)) = next_word(rest) else {
                *work = work.saturating_add(rest.len());
                return None;
            };
            *work = work.saturating_add(rest.len() - after.len());
            word = next;
            rest = after;
            edits.extend(piece.before.break_edit(before_lines));
        } else if i != 0 && piece.before.has_whitespace() {
            return None;
        }
        word = word.strip_prefix(needle)?;
    }
    word.is_empty().then_some(rest)
}

fn locate<'a>(mut rest: &'a str, run: &Run, work: &mut usize, limit: usize, edits: &mut Vec<Edit>) -> Option<&'a str> {
    while *work < limit {
        let Some((candidate, _, after)) = next_word(rest) else {
            *work = work.saturating_add(rest.len());
            return None;
        };
        let mut attempt = rest.len() - after.len();
        if let Some(next) = match_at(candidate, after, run, edits, &mut attempt) {
            return Some(next);
        }
        rest = after;
        edits.clear();
        *work = work.saturating_add(attempt);
    }
    None
}

struct MatchState<'a> {
    remaining: &'a str,
    missed: usize,
    edits: Vec<Edit>,
    staged: Vec<Edit>,
}

impl MatchState<'_> {
    fn finish_run(&mut self, run: &mut Run, editable: bool) {
        run.piece();
        if !run.pieces.is_empty()
            && let Some(next) = locate(self.remaining, run, &mut self.missed, FAILED_SEARCH_BUDGET, &mut self.staged)
        {
            self.remaining = next;
            if editable {
                self.edits.append(&mut self.staged);
            }
            self.staged.clear();
        }
        run.text.clear();
        run.pieces.clear();
        run.start = 0;
        run.pending = Gap::default();
        run.before = Gap::default();
    }
}

/// Restore line feeds supported by both clipboard representations. Preserve all other markup.
pub fn keep_text_breaks<'a>(html: &'a str, text: &str) -> Cow<'a, str> {
    if !text.contains('\n') {
        return Cow::Borrowed(html);
    }
    let mut state = MatchState { remaining: text, missed: 0, edits: Vec::new(), staged: Vec::new() };
    let mut lexer = Lexer::new(html).ignoring(IGNORED);
    let mut run = Run::default();
    let mut preformatted = 0_usize;
    while state.missed < FAILED_SEARCH_BUDGET {
        let before = lexer.pos();
        let Some(token) = lexer.next() else { break };
        match token {
            Token::Text(text) => run.write(html, text),
            Token::Start(tag) if INLINE.contains(&tag.name.as_ref()) => {
                run.inline_boundary(before, true);
            }
            Token::End(name) if INLINE.contains(&name.as_ref()) => run.inline_boundary(lexer.pos(), false),
            Token::Start(tag) => {
                state.finish_run(&mut run, preformatted == 0);
                if tag.name == "pre" && !tag.self_close {
                    preformatted += 1;
                }
            }
            Token::End(name) => {
                state.finish_run(&mut run, preformatted == 0);
                if name == "pre" {
                    preformatted = preformatted.saturating_sub(1);
                }
            }
        }
    }
    state.finish_run(&mut run, preformatted == 0);
    if state.edits.is_empty() {
        return Cow::Borrowed(html);
    }
    let mut result = String::with_capacity(html.len());
    let mut written = 0;
    for edit in state.edits {
        if edit.range.start < written {
            continue;
        }
        result.push_str(&html[written..edit.range.start]);
        for _ in 0..edit.breaks {
            result.push_str("<br>");
        }
        written = edit.range.end;
    }
    result.push_str(&html[written..]);
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_references_match_plain_text_without_losing_line_feeds() -> Result<(), String> {
        let html = "<p class=\"t\">A <b>long</b> title\n<i>over two</i> &amp; more\n\nlines</p>";
        let text = "A long title\nover two & more\n\nlines";
        let repaired = keep_text_breaks(html, text);
        let imported = crate::html::import(&repaired)?;
        assert_eq!(imported.plain_text(Default::default()), text);
        Ok(())
    }

    #[test]
    fn work_on_many_glued_pieces_that_never_match_is_bounded_by_the_limit() {
        let n = 4000;
        let mut run = Run::default();
        for i in 0..n {
            run.character('a', i..i + 1);
            run.inline_boundary(i + 1, true);
        }
        run.character('b', n..n + 1);
        run.piece();
        let plain = format!("{}\nz", " a".repeat(n));
        assert_eq!(run.pieces.iter().filter(|p| matches!(p.before, Gap::Tagged { .. })).count(), n);
        let limit = 1 << 20;
        let mut work = 0;
        assert!(locate(&plain, &run, &mut work, limit, &mut Vec::new()).is_none());
        assert!(work >= limit && work < limit + plain.len() + run.text.len() + (n + 1) * PIECE_COST, "{work}");
    }
}
