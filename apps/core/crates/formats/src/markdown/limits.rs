//! Placeholders keep malformed delimiter floods out of the general Markdown parser.
//! Keeping the original line breaks lets the AST still locate subsequent blocks.
use std::{borrow::Cow, collections::HashSet};

pub(super) struct Source<'a> {
    pub text: Cow<'a, str>,
    original: Vec<&'a str>,
    marker: String,
}

impl<'a> Source<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut result = Self { text: Cow::Borrowed(text), original: Vec::new(), marker: String::new() };
        let mut safe = String::new();
        let mut remainder = text;
        enum Lines {
            Blank,
            Content,
            Underline,
            Fence { marker: u8, width: usize },
        }
        let mut history = Lines::Blank;
        let mut lines = text;
        while !lines.is_empty() {
            // Keep CRLF together. Bare CR is also a Markdown line ending.
            let end = lines.find(['\r', '\n']).unwrap_or(lines.len());
            let (content, tail) = lines.split_at(end);
            let eol = if tail.starts_with("\r\n") { 2 } else { usize::from(!tail.is_empty()) };
            let (line, rest) = lines.split_at(end + eol);
            lines = rest;
            let marker = fence_marker(content);
            if let Lines::Fence { marker: open, width } = history {
                if marker.is_some_and(|(ch, count, rest)| open == ch && count >= width && rest.trim().is_empty()) {
                    history = Lines::Blank;
                }
                continue;
            }
            if let Some((ch, width, rest)) = marker
                && (ch == b'~' || !rest.contains('`'))
            {
                history = Lines::Fence { marker: ch, width };
                continue;
            }
            // markdown 1.0 can lose its block stack when two Setext
            // underlines touch and another heading follows. Express the
            // second marker unambiguously without moving source lines.
            let body = content.trim_matches([' ', '\t']);
            let padding = content.len() - content.trim_start_matches([' ', '\t']).len();
            let underline = padding <= 3
                && !content[..padding].contains('\t')
                && matches!(body.as_bytes().first(), Some(b'=' | b'-'))
                && body.bytes().all(|ch| ch == body.as_bytes()[0]);
            if matches!(history, Lines::Underline) && underline && body != "-" {
                let offset = remainder.len() - lines.len() - line.len();
                safe.push_str(&remainder[..offset]);
                safe.push_str(&line[..padding]);
                if body.starts_with("---") {
                    safe.push_str("***");
                } else {
                    safe.push('\\');
                    safe.push_str(body);
                }
                safe.push_str(&line[padding + body.len()..]);
                remainder = lines;
                history = Lines::Content;
                continue;
            }
            history = if body.is_empty() {
                Lines::Blank
            } else if underline && matches!(history, Lines::Content | Lines::Underline) {
                Lines::Underline
            } else {
                Lines::Content
            };
            if !delimiter_flood(content) {
                continue;
            }
            if result.original.is_empty() {
                result.marker = choose_marker(text);
            }
            let offset = remainder.len() - lines.len() - line.len();
            safe.push_str(&remainder[..offset]);
            safe.push_str(&result.marker);
            use std::fmt::Write;
            let _ = write!(safe, "{}\u{e001}", result.original.len());
            safe.push_str(&line[content.len()..]);
            result.original.push(content);
            remainder = &remainder[offset + line.len()..];
        }
        if !safe.is_empty() {
            safe.push_str(remainder);
            result.text = Cow::Owned(safe);
        }
        result
    }

    pub fn restore<'b>(&self, text: &'b str) -> Cow<'b, str> {
        if self.original.is_empty() || !text.contains(&self.marker) {
            return Cow::Borrowed(text);
        }
        let mut out = String::new();
        let mut chunks = text.split(&self.marker);
        out.push_str(chunks.next().unwrap_or_default());
        for chunk in chunks {
            if let Some((id, rest)) = chunk.split_once('\u{e001}')
                && let Ok(index) = id.parse::<usize>()
                && let Some(original) = self.original.get(index)
            {
                out.push_str(original);
                out.push_str(rest);
            } else {
                out.push_str(&self.marker);
                out.push_str(chunk);
            }
        }
        Cow::Owned(out)
    }
}

fn choose_marker(text: &str) -> String {
    const START: &str = "\u{e000}md";
    const END: char = '\u{e002}';
    let in_use: HashSet<_> = text
        .match_indices(START)
        .filter_map(|(at, _)| {
            let suffix = &text[at + START.len()..];
            let count = suffix.bytes().take(20).take_while(u8::is_ascii_digit).count();
            suffix.get(count..)?.starts_with(END).then(|| suffix[..count].parse::<usize>().ok()).flatten()
        })
        .collect();
    let id = (0..=in_use.len()).find(|id| !in_use.contains(id)).unwrap_or(0);
    format!("{START}{id}{END}")
}

fn fence_marker(line: &str) -> Option<(u8, usize, &str)> {
    let stripped = line.trim_start_matches(' ');
    if line.len() - stripped.len() > 3 {
        return None;
    }
    let byte = *stripped.as_bytes().first()?;
    if !matches!(byte, b'`' | b'~') {
        return None;
    }
    let len = stripped.bytes().take_while(|&b| b == byte).count();
    (len >= 3).then(|| (byte, len, &stripped[len..]))
}

fn delimiter_flood(line: &str) -> bool {
    if line.len() < 4096 {
        return false;
    }
    if line.trim_start().starts_with('>') && line.bytes().filter(|&b| b == b'>').count() > 256 {
        return true;
    }
    let opens = line.bytes().filter(|&b| b == b'[').count();
    if opens > 128 && opens.saturating_sub(line.bytes().filter(|&b| b == b']').count()) > 128 {
        return true;
    }
    let targets = line.matches("](").count();
    if targets > 128 && targets.saturating_sub(line.bytes().filter(|&b| b == b')').count()) > 128 {
        return true;
    }
    if line.bytes().filter(|&b| b == b'<').take(512).count() == 512 && line.bytes().filter(|&b| b == b'>').take(16).count() < 16 {
        return true;
    }

    let mut ticks = line.as_bytes();
    let mut lengths = HashSet::new();
    while let Some(start) = ticks.iter().position(|&b| b == b'`') {
        let run = ticks[start..].iter().take_while(|&&b| b == b'`').count();
        lengths.insert(run);
        if lengths.len() > 64 {
            return true;
        }
        ticks = &ticks[start + run..];
    }
    false
}
