//! Finish the word to the left of a separator. Byte positions always refer
//! to the current paragraph, including the separator when it was typed.
use super::autocorrect::{AutoCap, AutoCorrectPrefs, lookup};
use crate::{CmdError, Selection, Session};
use document::{
    Document, Pos,
    para::OBJ,
    props::{CharProps, VertAlign},
};
use proof::ProofLang;
use std::ops::Range;

/// Skaf uses an initialism rule. There are no built-in exception terms.
/// The constant remains available to Rust hosts that used the prior API.
pub const INITIAL_CAPS_EXCEPTIONS: &[&str] = &[];

/// Two ASCII capital initials followed by a plural s form an initialism,
/// such as QRs. Preserve it without requiring a language or a term list.
fn initialism_plural(word: &str) -> bool {
    matches!(word.as_bytes(), [first, second, b's'] if first.is_ascii_uppercase() && second.is_ascii_uppercase())
}
pub(super) const NOT_SENTENCE_END: &[&str] = &[
    "a.m.", "approx.", "ca.", "cf.", "co.", "dr.", "e.g.", "etc.", "fig.", "i.e.", "inc.", "jr.", "ltd.", "mr.", "mrs.", "ms.", "no.", "p.", "p.m.",
    "pp.", "sr.", "st.", "vol.", "vs.",
];

pub(crate) fn is_turkic(tag: Option<&str>) -> bool {
    let primary = tag.unwrap_or_default().trim().split(['_', '-']).next().unwrap_or_default();
    matches!(ProofLang::from_tag(tag), ProofLang::Tr) || ["crh", "az", "aze"].iter().any(|name| name.eq_ignore_ascii_case(primary))
}

pub(crate) fn upper_char(ch: char, turkic: bool) -> String {
    match (ch, turkic) {
        ('i', true) => String::from("İ"),
        _ => ch.to_uppercase().collect(),
    }
}
pub(crate) fn lower_char(ch: char, turkic: bool) -> String {
    match (ch, turkic) {
        ('İ', _) => String::from("i"),
        ('I', true) => String::from("ı"),
        _ => ch.to_lowercase().collect(),
    }
}

fn finished(prefix: &str, enter: bool) -> Option<(&str, char)> {
    if enter {
        return Some((prefix, '\n'));
    }
    let (end, ch) = prefix.char_indices().next_back()?;
    " .,;:!?".contains(ch).then_some((&prefix[..end], ch))
}

struct Emphasis {
    start: usize,
    end: usize,
    strong: bool,
}
fn emphasis(s: &Session, enter: bool) -> Option<Emphasis> {
    let cursor = &s.sel.drag.end;
    let paragraph = s.doc.para_at(cursor)?;
    emphasis_from_prefix(s, paragraph, paragraph.text.get(..cursor.off)?, enter)
}

fn emphasis_from_prefix(s: &Session, paragraph: &document::Paragraph, input: &str, enter: bool) -> Option<Emphasis> {
    let options = &s.prefs.autocorrect;
    if !options.enabled || !options.bold_italic || (s.doc.settings.protect_formatting && crate::cmd::protect::enforced(&s.doc)) {
        return None;
    }
    let (prefix, _) = finished(input, enter)?;
    let (end, marker @ ('*' | '_')) = prefix.char_indices().next_back()? else { return None };
    let start = prefix[..end].rfind(marker)?;
    let inner = &prefix[start + 1..end];
    if inner.trim().len() != inner.len() || inner.contains(OBJ) || !inner.chars().any(char::is_alphanumeric) {
        return None;
    }
    if prefix[..start].ends_with(|c: char| !c.is_whitespace() && !"([{\"'“‘".contains(c)) {
        return None;
    }
    if s.doc.settings.track_changes {
        for (range, style) in paragraph.run_ranges() {
            if range.start > end {
                break;
            }
            if range.end <= start {
                continue;
            }
            let revision = s.doc.revisions.get(style.ins? as usize)?;
            if style.del.is_some() || revision.author != s.author {
                return None;
            }
        }
    }
    Some(Emphasis { start, end, strong: marker == '*' })
}

pub fn has_emphasis(s: &Session, on_enter: bool) -> bool {
    let selection = &s.sel.drag.end;
    let Some(paragraph) = s.doc.para_at(selection) else { return false };
    let Some(prefix) = paragraph.text.get(..selection.off) else { return false };
    emphasis_from_prefix(s, paragraph, prefix, on_enter).is_some()
}

pub fn emphasis_autoformat(s: &mut Session, on_enter: bool) -> Result<Option<CharProps>, CmdError> {
    let Some(span) = emphasis(s, on_enter) else { return Ok(None) };
    let mut cursor = s.sel.drag.end.clone();
    let paragraph = s.doc.para_mut(cursor.story, &cursor.path)?;
    let normal = paragraph.props_of_char(span.end).clone();
    for marker in [span.end, span.start] {
        paragraph.delete(marker, marker + 1)?;
    }
    paragraph.format(span.start, span.end - 1, &|style| {
        let pair = if span.strong { (&mut style.bold, &mut style.bold_cs) } else { (&mut style.italic, &mut style.italic_cs) };
        *pair.0 = Some(true);
        *pair.1 = Some(true);
    })?;
    cursor.off -= 2;
    s.sel = Selection::caret(cursor);
    Ok(Some(normal))
}

fn replace(doc: &mut Document, caret: &mut Pos, range: Range<usize>, new: &str) -> Result<(), CmdError> {
    let p = doc.para_mut(caret.story, &caret.path)?;
    let style = p.props_of_char(range.start).clone().without_symbol();
    p.delete(range.start, range.end)?;
    p.insert_text(range.start, new, &style)?;
    caret.off = caret.off - range.len() + new.len();
    Ok(())
}

fn history(at: &Pos, start: usize, prev: String, two_caps: Option<String>) -> AutoCap {
    AutoCap { depth: u64::MAX, path: at.path.clone(), story: at.story, start, prev, two_caps, backspaced: false, pronoun: None }
}

const OPEN: &str = "\"'“‘([";
const CLOSE: &str = "\"'”’)]";

enum CaseEdit {
    SecondInitial { bytes: Range<usize>, letter: char, original: String },
    InvertedWord { begin: usize, original: String },
}

fn case_edit(prefs: &AutoCorrectPrefs, start: usize, token: &str) -> Option<CaseEdit> {
    if !prefs.caps_lock && !prefs.two_initial_caps {
        return None;
    }
    let core = token.trim_start_matches(|c| OPEN.contains(c));
    let begin = start + token.len() - core.len();
    let letters = core.trim_end_matches(|c| CLOSE.contains(c));
    let mut rest = letters.chars();
    let first = rest.next()?;
    let second = rest.next()?;
    if rest.as_str().is_empty() || !first.is_alphabetic() || !second.is_alphabetic() || !second.is_uppercase() {
        return None;
    }
    if prefs.two_initial_caps
        && first.is_uppercase()
        && rest.clone().all(|letter| letter.is_alphabetic() && letter.is_lowercase())
        && !initialism_plural(letters)
        && !prefs.initial_caps_exceptions.iter().any(|word| word == letters)
    {
        let at = begin + first.len_utf8();
        return Some(CaseEdit::SecondInitial { bytes: at..at + second.len_utf8(), letter: second, original: letters.to_owned() });
    }
    if prefs.caps_lock
        && first.is_lowercase()
        && rest.all(|letter| letter.is_alphabetic() && letter.is_uppercase())
        && !matches!(letters, "eSIM" | "cDNA" | "vCPU" | "iOS" | "iSCSI" | "eSATA" | "mRNA" | "tRNA" | "rRNA")
    {
        return Some(CaseEdit::InvertedWord { begin, original: letters.to_owned() });
    }
    None
}

fn apply_case_edit(s: &mut Session, at: &mut Pos, start: usize, edit: CaseEdit, turkic: bool) -> Result<(), CmdError> {
    let two_caps = match edit {
        CaseEdit::SecondInitial { bytes, letter, original } => {
            replace(&mut s.doc, at, bytes, &lower_char(letter, turkic))?;
            Some(original)
        }
        CaseEdit::InvertedWord { begin, original } => {
            let Some(paragraph) = s.doc.para_at(at) else { return Ok(()) };
            let end = begin + original.len();
            let ranges = paragraph
                .run_ranges()
                .take_while(|(range, _)| range.start < end)
                .filter_map(|(range, _)| {
                    let changed = range.start.max(begin)..range.end.min(end);
                    (!changed.is_empty()).then_some(changed)
                })
                .collect::<Vec<_>>();
            // Validate every run before changing a byte of the original.
            for range in &ranges {
                for offset in [range.start, range.end] {
                    if !original.is_char_boundary(offset - begin) {
                        return Err(document::DocError::BadOffset(offset).into());
                    }
                }
            }
            let mut output = String::new();
            for range in ranges.into_iter().rev() {
                output.clear();
                let slice = &original[range.start - begin..range.end - begin];
                for (index, c) in slice.char_indices() {
                    match (range.start + index == begin, c) {
                        (true, 'i') if turkic => output.push('İ'),
                        (true, _) => output.extend(c.to_uppercase()),
                        (false, 'I') if turkic => output.push('ı'),
                        (false, 'İ') => output.push('i'),
                        (false, _) => output.extend(c.to_lowercase()),
                    }
                }
                replace(&mut s.doc, at, range, &output)?;
            }
            None
        }
    };
    s.autocap = Some(history(at, start, String::new(), two_caps));
    s.sel = Selection::caret(at.clone());
    Ok(())
}

fn substitution(prefs: &AutoCorrectPrefs, word: &str, english: bool, keep: bool) -> Option<(usize, String)> {
    if !prefs.replace_text {
        return None;
    }
    if !keep && let Some(replacement) = prefs.replacement_in(word, english) {
        return Some((0, replacement));
    }
    if word.len() > 3 && word.ends_with("...") {
        return Some((word.len() - 3, "…".into()));
    }
    // The colon separates a face from the text preceding it. These
    // spellings use parentheses or a vertical bar, sometimes with a nose.
    let window = word.len().saturating_sub(3);
    let start = window + word.as_bytes()[window..].iter().rposition(|&byte| byte == b':')?;
    if start == 0 {
        return None;
    }
    let tail = &word[start..];
    match &tail.as_bytes()[1..] {
        [b'(' | b')' | b'|'] | [b'-', b'(' | b')'] => lookup(tail).map(|face| (start, face.to_owned())),
        _ => None,
    }
}

fn phrase_substitution(prefs: &AutoCorrectPrefs, prefix: &str, word_start: usize) -> Option<(usize, String)> {
    // The English defaults contain phrases of up to three words. Try the
    // longest match first, without walking the entire paragraph.
    let before_word = prefix[..word_start].strip_suffix(' ')?;
    let mut prior = before_word.rsplitn(3, char::is_whitespace);
    let first = prior.next().filter(|word| !word.is_empty())?;
    let two_words = before_word.len() - first.len();
    if let Some(second) = prior.next().filter(|word| !word.is_empty()) {
        let separator = prefix[..two_words].chars().next_back()?;
        let three_words = two_words - separator.len_utf8() - second.len();
        if let Some(replacement) = prefs.replacement(&prefix[three_words..]) {
            return Some((three_words, replacement));
        }
    }
    prefs.replacement(&prefix[two_words..]).map(|replacement| (two_words, replacement))
}

/// Find a built-in English replacement immediately before a separator in a plain-text field.
pub fn plain_autocorrect(prefix: &str) -> Option<(usize, String)> {
    let word = prefix.rsplit(char::is_whitespace).next()?;
    if word.is_empty() {
        return None;
    }
    let start = prefix.len() - word.len();
    let prefs = AutoCorrectPrefs::default();
    phrase_substitution(&prefs, prefix, start)
        .or_else(|| substitution(&prefs, word, true, false).map(|(offset, value)| (start + offset, value)))
}

fn ordinal(word: &str) -> bool {
    let Some((digits, suffix)) = word.split_at_checked(word.len().saturating_sub(2)) else { return false };
    if !(1..=9).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let last = digits.as_bytes()[digits.len() - 1];
    let expected = if digits.len() >= 2 && digits.as_bytes()[digits.len() - 2] == b'1' {
        "th"
    } else {
        match last {
            b'1' => "st",
            b'2' => "nd",
            b'3' => "rd",
            _ => "th",
        }
    };
    suffix == expected
}

fn sentence_boundary(text: &str, prefs: &AutoCorrectPrefs) -> Option<String> {
    let head = text.trim_end();
    if head.is_empty() {
        return Some(String::new());
    }
    if head.len() == text.len() {
        return None;
    }
    let prior = head.trim_end_matches(|ch| CLOSE.contains(ch));
    if prior.ends_with("..") || !prior.ends_with(['.', '?', '!']) {
        return None;
    }
    let last = prior.rsplit(char::is_whitespace).next()?.trim_start_matches(|ch| OPEN.contains(ch));
    if last.chars().next().is_some_and(char::is_uppercase) && last.chars().count() == 2 {
        return None;
    }
    let key = last.to_lowercase();
    let excluded = NOT_SENTENCE_END.contains(&key.as_str()) && !prefs.exceptions_removed.iter().any(|item| item.eq_ignore_ascii_case(&key));
    if excluded || prefs.exceptions.iter().any(|item| item.to_lowercase() == key) {
        return None;
    }
    Some(if prior.ends_with('.') { key } else { String::new() })
}

fn capitalizable(first: &str, following: char) -> bool {
    if matches!(first, "e.g." | "i.e.") {
        return true;
    }
    let stem = first.trim_end_matches('.');
    if (following == '.' || stem.len() != first.len()) && stem.chars().nth(1).is_none() {
        return false;
    }
    stem.starts_with(char::is_lowercase) && stem.chars().all(|c| !c.is_uppercase() && (c.is_alphabetic() || "'’-".contains(c)))
}

fn hyperlink(text: &str) -> Option<(usize, String)> {
    if text.len() <= 8 {
        return None;
    }
    let matches = |prefix: &str| text.get(..prefix.len()).is_some_and(|s| s.eq_ignore_ascii_case(prefix));
    let short = matches("www.");
    if !short && !matches("http://") && !matches("https://") {
        return None;
    }
    let trimmed = text.trim_end_matches(|ch| ".,;:!?)]\"'”’".contains(ch));
    Some((trimmed.len(), if short { format!("http://{trimmed}") } else { trimmed.to_owned() }))
}

pub fn autocorrect(s: &mut Session) -> Result<(), CmdError> {
    autocorrect_word(s, false)
}

pub fn autocorrect_word(s: &mut Session, on_enter: bool) -> Result<(), CmdError> {
    if !s.prefs.autocorrect.enabled {
        return Ok(());
    }
    let outside = emphasis_autoformat(s, on_enter)?;
    let mut at = s.sel.drag.end.clone();
    let Some(para) = s.doc.para_at(&at) else { return Ok(()) };
    let Some((prefix, separator)) = para.text.get(..at.off).and_then(|prefix| finished(prefix, on_enter)) else { return Ok(()) };
    let trigger = at.off - prefix.len();
    let token = prefix.rsplit(char::is_whitespace).next().unwrap_or_default();
    if token.is_empty() {
        return Ok(());
    }
    let mut boundary = prefix.len() - token.len();
    let unpaired =
        s.prefs.autocorrect.bold_italic && token.len() > 1 && token.starts_with(['_', '*']) && !token.as_bytes()[1..].contains(&token.as_bytes()[0]);
    let mut start = boundary + usize::from(unpaired);
    let language = s.doc.styles.resolve_char(para.props.style.as_deref(), para.props_of_char(start)).lang;
    let tag = language.as_deref().or(s.editing_lang.as_deref());
    let turkic = is_turkic(tag);
    let english = ProofLang::from_tag(tag).is_english();

    if let Some(edit) = case_edit(&s.prefs.autocorrect, start, &prefix[start..]) {
        apply_case_edit(s, &mut at, start, edit, turkic)?;
    }
    let prefs = &s.prefs.autocorrect;
    let Some(para) = s.doc.para_at(&at) else { return Ok(()) };
    let Some(prefix) = para.text.get(..at.off - trigger) else { return Ok(()) };
    let token = &prefix[start..];
    let skip = AutoCap::take_backspaced_pronoun(&mut s.autocap, english, token, &at, start);
    let phrase = if english && prefs.replace_text && !skip && !unpaired {
        phrase_substitution(prefs, prefix, start).filter(|(begin, _)| {
            let style = para.props_of_char(*begin);
            !prefix[*begin..].contains(OBJ)
                && para
                    .run_ranges()
                    .take_while(|(range, _)| range.start < prefix.len())
                    .all(|(range, props)| range.end <= *begin || props == style)
        })
    } else {
        None
    };
    let replace_with = if let Some((begin, replacement)) = phrase {
        boundary = begin;
        start = begin;
        Some((0, replacement))
    } else {
        substitution(prefs, token, english, skip)
    };
    let replaced = replace_with.is_some();
    if let Some((index, value)) = replace_with {
        let pronoun = english && &prefix[start..] == "i" && value == "I";
        let range = start + index..prefix.len();
        replace(&mut s.doc, &mut at, range, &value)?;
        s.sel = Selection::caret(at.clone());
        if pronoun {
            AutoCap::record_pronoun(&mut s.autocap, at.story, at.path.clone(), start, at.off)
        }
    }
    let end = at.off - trigger;
    let Some(para) = s.doc.para_at(&at) else { return Ok(()) };
    let Some(word) = para.text.get(start..end) else { return Ok(()) };
    let pos = |off| Pos { off, ..at.clone() };
    if prefs.ordinals && ordinal(word) {
        s.doc.format_range(&pos(end - 2), &pos(end), &|style| style.vert_align = Some(VertAlign::Superscript))?;
        return Ok(());
    }
    if prefs.links
        && let Some((size, uri)) = hyperlink(word)
    {
        let mut next = outside.unwrap_or_else(|| para.props_of_char(start).clone());
        next.style = None;
        next.link = None;
        s.doc.format_range(&pos(start), &pos(start + size), &|style| {
            style.style = Some("Hyperlink".into());
            style.link = Some(uri.clone());
        })?;
        s.pending = Some(next);
        return Ok(());
    }
    let previous = &para.text[..boundary];
    let enabled = if previous.trim().is_empty() && at.path.cell().is_some() { prefs.cap_cells } else { prefs.cap_sentences };
    let first = word.split_whitespace().next().unwrap_or_default();
    let following = if first.len() == word.len() { separator } else { ' ' };
    let day = prefs.cap_days && matches!(first, "monday" | "tuesday" | "wednesday" | "thursday" | "friday" | "saturday" | "sunday");
    let mut reason = if !skip && enabled && capitalizable(first, following) { sentence_boundary(previous, prefs) } else { None };
    if let Some(prior) = reason.as_ref().filter(|prev| !prev.is_empty())
        && s.autocap
            .take_if(|item| item.backspaced && item.story == at.story && item.path == at.path && item.start == start && item.prev == *prior)
            .is_some()
        && prefs.auto_add_first_letter
    {
        s.prefs.autocorrect.add_exception(prior.clone());
        reason = None;
    }
    if (day || reason.is_some())
        && let Some(ch) = word.chars().next()
    {
        replace(&mut s.doc, &mut at, start..start + ch.len_utf8(), &upper_char(ch, turkic))?;
        s.sel = Selection::caret(at.clone());
        if let Some(previous) = reason.filter(|prev| !prev.is_empty() && !replaced) {
            if let Some(item) = s.autocap.as_mut().filter(|item| item.depth == u64::MAX) {
                item.prev = previous
            } else {
                s.autocap = Some(history(&at, start, previous, None))
            }
        }
    }
    Ok(())
}
