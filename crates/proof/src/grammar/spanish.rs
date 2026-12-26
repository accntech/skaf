use super::lex::chunks;
use super::sentences::ends_in_abbreviation;
use super::{Language, Report};

/// A run of closing marks closes a single phrase, including mixed marks.
pub(super) fn paired_marks(report: &mut Report<'_>) {
    let text = report.text;
    let mut opened = false;
    let mut phrase_start = 0;
    for chunk in chunks(text) {
        if chunk.opaque || super::punctuation::is_face(chunk.raw) {
            continue;
        }
        let mut chars = chunk.raw.char_indices().peekable();
        while let Some((offset, ch)) = chars.next() {
            let at = chunk.start + offset;
            match ch {
                '¿' | '¡' => {
                    opened = true;
                    let after = at + ch.len_utf8();
                    let tail = &text[after..];
                    let following = tail.trim_start_matches([' ', '\u{a0}', '\u{202f}']);
                    let skipped = tail.len() - following.len();
                    if skipped != 0 {
                        report.replace(at..after + skipped, "Espacio después de un signo de apertura", ch.to_string());
                    }
                }
                '?' | '!' => {
                    let mut end = at + 1;
                    while let Some(&(next, '?' | '!')) = chars.peek() {
                        end = chunk.start + next + 1;
                        chars.next();
                    }
                    if !opened {
                        let whole = &text[phrase_start..end];
                        if whole.len() <= 4096 {
                            let sentence = whole.trim_start_matches(|c: char| {
                                c.is_whitespace() || c.is_control() || matches!(c, '"' | '«' | '“' | '—' | '–' | '(' | '[')
                            });
                            if sentence.chars().any(char::is_alphabetic) {
                                let (sign, message) = if ch == '?' {
                                    ('¿', "Falta el signo de interrogación de apertura")
                                } else {
                                    ('¡', "Falta el signo de exclamación de apertura")
                                };
                                report.replace(end - sentence.len()..end, message, format!("{sign}{sentence}"));
                            }
                        }
                    }
                    opened = false;
                    phrase_start = end;
                }
                '.' if !opened => {
                    let before = &text[..at];
                    let word = before.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
                    if !ends_in_abbreviation(word, Language::Spanish) {
                        phrase_start = at + 1;
                    }
                }
                ':' | ';' | '«' | '“' | '"' if !opened => phrase_start = at + ch.len_utf8(),
                _ => {}
            }
        }
    }
}
