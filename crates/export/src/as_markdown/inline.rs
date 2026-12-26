use std::ops::Range;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Style {
    bold: bool,
    italic: bool,
}

impl Style {
    pub(super) const fn new(bold: bool, italic: bool) -> Self {
        Self { bold, italic }
    }

    fn markers(self, html: bool) -> (&'static str, &'static str) {
        match (self.bold, self.italic, html) {
            (false, false, _) => ("", ""),
            (true, false, true) => ("<strong>", "</strong>"),
            (false, true, true) => ("<em>", "</em>"),
            (true, true, true) => ("<strong><em>", "</em></strong>"),
            (true, false, false) => ("**", "**"),
            (false, true, false) => ("*", "*"),
            (true, true, false) => ("***", "***"),
        }
    }
}

struct StyledRun {
    bytes: Range<usize>,
    style: Style,
}

/// The normalized text and its style boundaries share one buffer. Empty runs are
/// discarded before finding neighbors, and adjacent equal styles use one pair
/// of delimiters. The exporter reuses this storage across blocks and cells.
#[derive(Default)]
pub(super) struct Inline {
    text: String,
    runs: Vec<StyledRun>,
    previous_cr: bool,
}

impl Inline {
    pub(super) fn reset(&mut self) {
        self.text.clear();
        self.runs.clear();
        self.previous_cr = false;
    }

    pub(super) fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub(super) fn append(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        for ch in text.chars() {
            match ch {
                '\n' if self.previous_cr => {}
                '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}' => self.text.push(' '),
                ch if !ch.is_control() => self.text.push(ch),
                _ => {}
            }
            self.previous_cr = ch == '\r';
        }
        let end = self.text.len();
        if start == end {
            return;
        }
        if let Some(last) = self.runs.last_mut()
            && last.style == style
        {
            last.bytes.end = end;
        } else {
            self.runs.push(StyledRun { bytes: start..end, style });
        }
    }

    pub(super) fn write(&self, output: &mut String, table_cell: bool) {
        self.write_between(output, table_cell, None, None);
    }

    fn write_between(&self, output: &mut String, table_cell: bool, before: Option<char>, after: Option<char>) {
        let block_escape = (!table_cell).then(|| block_escape(&self.text)).flatten();
        let indent = !table_cell && self.text.starts_with("    ") && !self.is_blank();
        for (index, run) in self.runs.iter().enumerate() {
            let text = &self.text[run.bytes.clone()];
            let core = text.trim();
            if run.style == Style::default() || core.is_empty() {
                self.escape(output, run.bytes.clone(), block_escape, indent);
                continue;
            }
            let start = run.bytes.end - text.trim_start().len();
            let end = start + core.len();
            let left = self.text[..start].chars().next_back().or(before);
            let right = self.text[end..].chars().next().or(after);
            // Two different marker sequences cannot share a single delimiter run.
            let adjacent_style =
                self.runs.get(index + 1).is_some_and(|next| end == next.bytes.start && next.style != Style::default() && !whitespace(right));
            let fallback = adjacent_style || !opens(left, core.chars().next()) || !opens(right, core.chars().next_back());
            let (open, close) = run.style.markers(fallback);
            self.escape(output, run.bytes.start..start, block_escape, indent);
            output.push_str(open);
            self.escape(output, start..end, block_escape, indent);
            output.push_str(close);
            self.escape(output, end..run.bytes.end, block_escape, indent);
        }
    }

    fn escape(&self, output: &mut String, range: Range<usize>, block_escape: Option<usize>, indent: bool) {
        let start = range.start;
        for (i, ch) in self.text[range].char_indices() {
            let i = start + i;
            if indent && i == 0 {
                output.push_str("&#32;");
                continue;
            }
            let www = ch == '.' && self.text.as_bytes().get(i.saturating_sub(3)..i).is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"www"));
            let scheme = ch == ':' && self.text[i + 1..].starts_with("//");
            if Some(i) == block_escape || www || scheme || matches!(ch, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '&' | '|' | '#' | '~' | '@')
            {
                output.push('\\');
            }
            output.push(ch);
        }
    }
}

fn block_escape(text: &str) -> Option<usize> {
    let tail = text.trim_start_matches(' ');
    let start = text.len() - tail.len();
    let first = tail.as_bytes().first().copied()?;
    if matches!(first, b'-' | b'+' | b'=') {
        return Some(start);
    }
    let digits = tail.bytes().take_while(u8::is_ascii_digit).take(10).count();
    if (1..=9).contains(&digits)
        && matches!(tail.as_bytes().get(digits), Some(b'.' | b')'))
        && tail[digits + 1..].chars().next().is_none_or(char::is_whitespace)
    {
        return Some(start + digits);
    }
    None
}

fn whitespace(ch: Option<char>) -> bool {
    ch.is_none_or(char::is_whitespace)
}

/// Asterisks open when the following character is non-whitespace and the
/// punctuation can flank the delimiter. The mirror condition closes a run.
/// For a non-letter outside ASCII, use the HTML form at an ambiguous boundary.
fn opens(outside: Option<char>, inside: Option<char>) -> bool {
    let Some(inside) = inside.filter(|ch| !ch.is_whitespace()) else {
        return false;
    };
    let inside_word = inside.is_alphanumeric() || (inside.is_ascii() && !inside.is_ascii_punctuation());
    inside_word || whitespace(outside) || outside.is_some_and(|ch| ch.is_ascii_punctuation())
}

#[cfg(test)]
pub(crate) fn paragraph(runs: &[(&str, bool, bool)]) -> String {
    let mut inline = Inline::default();
    for &(text, bold, italic) in runs {
        inline.append(text, Style::new(bold, italic));
    }
    let mut output = String::new();
    inline.write(&mut output, false);
    output
}

#[cfg(test)]
pub(crate) fn emphasis(text: &str, bold: bool, italic: bool, after_word: bool, before_word: bool) -> String {
    let mut inline = Inline::default();
    inline.append(text, Style::new(bold, italic));
    let mut output = String::new();
    inline.write_between(&mut output, false, after_word.then_some('a'), before_word.then_some('a'));
    output
}
