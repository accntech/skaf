use super::{Language, Report, lex::chunks};

pub(super) fn check(report: &mut Report<'_>) {
    let text = report.text;
    let mut last = 0;
    for chunk in chunks(text) {
        let before = last;
        last = chunk.end;
        if report.profile == Language::French {
            continue;
        }
        extra_space(report, before, chunk.start);
        if chunk.opaque {
            continue;
        }

        let first = chunk.raw.chars().next();
        if before > 0
            && before < chunk.start
            && let Some(mark @ (',' | '.' | ';' | ':' | '?' | '!')) = first
            && text[before..chunk.start].chars().all(plain_space)
            && !punctuation_in_expression(text, before, chunk.start, mark, chunk.raw)
        {
            report.replace(before..chunk.start + mark.len_utf8(), report.messages.punctuation, mark.to_string());
        }

        if !report.messages.doubled.is_empty() && !is_face(chunk.raw) {
            doubled_marks(report, chunk.raw, chunk.start);
        }
    }
    if report.profile != Language::French {
        extra_space(report, last, text.len());
    }
}

fn plain_space(ch: char) -> bool {
    matches!(ch, ' ' | '\u{a0}' | '\u{202f}')
}

#[derive(Clone, Copy)]
enum SpaceRun {
    Outside,
    From(usize),
}

impl SpaceRun {
    fn finish(self, report: &mut Report<'_>, end: usize) {
        if let Self::From(start) = self
            && end - start > 1
        {
            report.replace(start..end, report.messages.spaces, " ");
        }
    }
}

fn extra_space(report: &mut Report<'_>, start: usize, end: usize) {
    if start == 0 || end <= start + 1 {
        return;
    }
    let mut run = SpaceRun::Outside;
    for (offset, byte) in report.text.as_bytes()[start..end].iter().enumerate() {
        let at = start + offset;
        run = match (run, *byte) {
            (SpaceRun::Outside, b' ') => SpaceRun::From(at),
            (SpaceRun::From(_), b' ') => run,
            (_, _) => {
                run.finish(report, at);
                SpaceRun::Outside
            }
        };
    }
    run.finish(report, end);
}

fn punctuation_in_expression(text: &str, before_gap: usize, at: usize, mark: char, chunk: &str) -> bool {
    if is_face(chunk) || (mark == '.' && chunk.starts_with("...")) {
        return true;
    }
    let left = text[..before_gap].chars().next_back();
    let right = text[at + mark.len_utf8()..].trim_start_matches(plain_space).chars().next();
    if mark == '.' && chunk.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
        return true;
    }
    mark == ':' && left.is_some_and(char::is_numeric) && right.is_some_and(char::is_numeric)
}

pub(super) fn is_face(token: &str) -> bool {
    let token = token.trim_end_matches([',', '.']);
    let Some(rest) = token.strip_prefix([':', ';', '=']) else { return false };
    let rest = rest.strip_prefix(['-', '\'', '^']).unwrap_or(rest);
    matches!(rest, ")" | "(" | "D" | "d" | "P" | "p" | "O" | "o" | "/" | "\\" | "|" | "*" | "]" | "[")
}

#[derive(Clone, Copy)]
enum MarkRun {
    Outside,
    Repeating { start: usize, mark: char, count: usize },
}

fn doubled_marks(report: &mut Report<'_>, chunk: &str, origin: usize) {
    let mut run = MarkRun::Outside;
    for (at, ch) in chunk.char_indices().chain(std::iter::once((chunk.len(), '\0'))) {
        if let MarkRun::Repeating { start, mark, count } = run {
            if mark == ch {
                run = MarkRun::Repeating { start, mark, count: count + 1 };
                continue;
            }
            if count >= 2 && (mark != '.' || count == 2) {
                report.replace(origin + start..origin + at, report.messages.doubled, mark.to_string());
            }
        }
        run = match ch {
            '.' | ',' | ';' | ':' => MarkRun::Repeating { start: at, mark: ch, count: 1 },
            _ => MarkRun::Outside,
        };
    }
}
