//! Convert visible document content to a bounded queue while retaining source positions.
use super::{Document, Pos, Utterance, speech_language};
use skaf_docs_model::{
    InlineObject,
    para::{COLUMN_BREAK, LINE_BREAK, OBJ, PAGE_BREAK},
};
use std::cmp::Ordering;

pub(super) const MAX_SENTENCE: usize = 600;
pub(super) const MAX_UTTERANCE: usize = 1200;
const MAX_SENTENCES: usize = 20_000;

pub fn is_citation_code(input: &str) -> bool {
    let mut words = input.split_whitespace();
    let Some(kind) = words.next() else {
        return false;
    };
    if kind.eq_ignore_ascii_case("ADDIN") {
        let Some(plugin) = words.next() else {
            return false;
        };
        return ["CSL_BIBLIOGRAPHY", "CSL_CITATION", "EN.CITE", "EN.REFLIST", "MENDELEY", "ZOTERO_BIBL", "ZOTERO_ITEM"]
            .iter()
            .any(|p| plugin.get(..p.len()).is_some_and(|s| s.eq_ignore_ascii_case(p)));
    }
    kind.eq_ignore_ascii_case("CITATION") || kind.eq_ignore_ascii_case("BIBLIOGRAPHY")
}

pub(super) struct Spans(Vec<(Pos, Pos)>);
impl Spans {
    pub(super) fn new(mut fields: Vec<(Pos, Pos)>) -> Self {
        fields.retain(|(a, b)| b >= a);
        fields.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        fields.dedup_by(|next, prior| {
            if prior.1 < next.0 {
                return false;
            }
            if prior.1 < next.1 {
                std::mem::swap(&mut next.1, &mut prior.1);
            }
            true
        });
        Self(fields)
    }

    pub(super) fn contains(&self, pos: &Pos) -> bool {
        self.0
            .binary_search_by(|(a, b)| {
                if pos < a {
                    Ordering::Greater
                } else if pos > b {
                    Ordering::Less
                } else {
                    Ordering::Equal
                }
            })
            .is_ok()
    }
}

#[derive(Copy, Clone)]
struct Unit {
    value: char,
    start: usize,
    end: usize,
}

fn abbreviation(segment: &[Unit]) -> bool {
    let suffix = segment.iter().rev().take_while(|c| c.value.is_alphanumeric() || c.value == '.');
    let mut word = [0u8; 6];
    let mut len = 0;
    let mut letters = 0;
    let mut alphabetic = false;
    for unit in suffix {
        let ch = unit.value;
        if ch != '.' {
            letters += 1;
            alphabetic = ch.is_alphabetic();
        }
        if len < word.len() {
            word[word.len() - len - 1] = if ch.is_ascii() { ch.to_ascii_lowercase() as u8 } else { 0 };
        }
        len += 1;
        if len > word.len() && letters > 1 {
            return false;
        }
    }
    if letters == 1 && alphabetic {
        return true;
    }
    if len > word.len() {
        return false;
    }
    matches!(
        &word[word.len() - len..],
        b"al"
            | b"approx"
            | b"ca"
            | b"cf"
            | b"ch"
            | b"chap"
            | b"co"
            | b"dept"
            | b"dr"
            | b"e.g"
            | b"ed"
            | b"eds"
            | b"eg"
            | b"eq"
            | b"eqs"
            | b"est"
            | b"etc"
            | b"fig"
            | b"figs"
            | b"i.e"
            | b"ibid"
            | b"ie"
            | b"inc"
            | b"jr"
            | b"ltd"
            | b"max"
            | b"min"
            | b"mr"
            | b"mrs"
            | b"ms"
            | b"no"
            | b"nos"
            | b"p"
            | b"pp"
            | b"prof"
            | b"ref"
            | b"refs"
            | b"resp"
            | b"sec"
            | b"sr"
            | b"st"
            | b"suppl"
            | b"tab"
            | b"viz"
            | b"vol"
            | b"vols"
            | b"vs"
    )
}

/// The callback can terminate scanning as soon as the document queue fills.
/// Only the current utterance and the next character are retained.
fn scan(source: impl Iterator<Item = Unit>, buffer: &mut Vec<Unit>, mut emit: impl FnMut(&[Unit]) -> bool) -> bool {
    let mut source = source.peekable();
    buffer.clear();
    let mut logical_len = 0;
    let mut punctuation = None;
    while let Some(unit) = source.next() {
        let ch = unit.value;
        logical_len += 1;
        if punctuation.is_none() && matches!(ch, '.' | '!' | '?' | '…' | '。' | '！' | '？') {
            punctuation = Some(ch != '.' || !abbreviation(buffer));
        }
        if !buffer.is_empty() || !ch.is_whitespace() {
            buffer.push(unit);
        }
        let next = source.peek().map(|u| u.value);
        let closing = punctuation.is_some() && matches!(next, Some('"' | '\'' | '”' | '’' | ')' | ']' | '»' | '.' | '!' | '?'));
        let boundary =
            next.is_none() || (!closing && next.is_some_and(char::is_whitespace) && (logical_len >= MAX_SENTENCE || punctuation == Some(true)));
        if !closing {
            punctuation = None;
        }
        if boundary || buffer.len() >= MAX_UTTERANCE {
            if boundary {
                while buffer.last().is_some_and(|u| u.value.is_whitespace()) {
                    buffer.pop();
                }
                logical_len = 0;
            }
            if !buffer.is_empty() && !emit(buffer) {
                return false;
            }
            buffer.clear();
        }
    }
    true
}

fn compact(chars: impl Iterator<Item = char>) -> String {
    let mut result = String::new();
    let mut gap = false;
    for ch in chars {
        if ch.is_whitespace() {
            gap = true;
            continue;
        }
        if (ch == ')' && result.ends_with('(')) || (ch == ']' && result.ends_with('[')) {
            result.pop();
            gap = result.ends_with(' ');
            if gap {
                result.pop();
            }
            continue;
        }
        if gap && !result.is_empty() && !matches!(ch, ',' | '.' | ':' | ';') {
            result.push(' ');
        }
        gap = false;
        result.push(ch);
    }
    result
}

#[cfg(test)]
pub(super) fn tidy(text: &str) -> String {
    compact(text.chars())
}
#[cfg(test)]
pub(super) fn split_sentences(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let chars = text.chars().enumerate().map(|(i, value)| Unit { value, start: i, end: i + 1 });
    scan(chars, &mut Vec::new(), |part| {
        ranges.push((part[0].start, part[part.len() - 1].end));
        true
    });
    ranges
}

pub fn sentences(doc: &Document, from: &Pos, to: Option<&Pos>, skip_citations: bool) -> Vec<Utterance> {
    let mut result = Vec::new();
    let mut buffer = Vec::new();
    let story = from.story;
    let excluded = if skip_citations {
        Spans::new(
            doc.borrowed_field_ranges(story)
                .into_iter()
                .filter_map(|field| is_citation_code(field.instr).then_some((field.markers.start, field.markers.end)))
                .collect(),
        )
    } else {
        Spans(Vec::new())
    };
    for path in doc.para_paths(story) {
        if path < from.path {
            continue;
        }
        if to.is_some_and(|last| path > last.path) {
            break;
        }
        let Some(para) = doc.para(story, &path) else {
            continue;
        };
        let mut objects = para.objects.iter();
        let mut position = Pos::new(story, path.clone(), 0);
        let lo = if from.path == path { from.off } else { 0 };
        let hi = to.filter(|end| end.path == path).map_or(para.text.len(), |e| e.off);
        let chars = para.text.char_indices().take_while(|(i, _)| *i < hi).flat_map(|(start, ch)| {
            let end = start + ch.len_utf8();
            let object = if ch == OBJ { objects.next() } else { None };
            position.off = start;
            let mut scalar = None;
            let mut expansion = "";
            if start >= lo && !excluded.contains(&position) {
                match object {
                    Some(InlineObject::Field { instr, .. }) if skip_citations && is_citation_code(instr) => {}
                    Some(inline) => expansion = inline.plain_text(),
                    None if ch == OBJ => {}
                    None => {
                        scalar = Some(match ch {
                            COLUMN_BREAK | LINE_BREAK | PAGE_BREAK | '\t' => ' ',
                            other => other,
                        })
                    }
                }
            }
            scalar.into_iter().chain(expansion.chars()).map(move |value| Unit { start, end, value })
        });
        let finished = scan(chars, &mut buffer, |part| {
            if result.len() == MAX_SENTENCES {
                return false;
            }
            let text = compact(part.iter().map(|unit| unit.value));
            if text.chars().any(char::is_alphanumeric) {
                let start = Pos::new(story, path.clone(), part[0].start);
                let end = Pos::new(story, path.clone(), part[part.len() - 1].end);
                let run = para.props_of_char(start.off);
                let lang = doc.styles.resolve_char(para.props.style.as_deref(), run).lang;
                let lang = speech_language(&text, lang.as_deref(), run.lang_bidi.as_deref());
                result.push(Utterance { text, range: start..end, lang });
            }
            true
        });
        if !finished {
            log::warn!("Read Aloud stopped at the {MAX_SENTENCES} sentence limit. Resume from the last position to continue.");
            break;
        }
    }
    result
}

#[test]
fn a_bounded_prefix_does_not_force_the_rest_of_an_unbroken_run() {
    let mut consumed = 0;
    let mut memory = Vec::new();
    let source = (0..10_000_000).map(|start| {
        consumed += 1;
        Unit { value: 'x', start, end: start + 1 }
    });
    assert!(!scan(source, &mut memory, |part| {
        assert_eq!(part.len(), MAX_UTTERANCE);
        false
    }));
    assert_eq!(consumed, MAX_UTTERANCE + 1);
}
