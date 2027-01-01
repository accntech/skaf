//! Translate the editor's search language into a bounded regex and parse
//! replacement templates separately. A cursor always points at a UTF-8 boundary.
use document::encoding::cp1252;
use std::str::Chars;

pub const MAX_PATTERN: usize = 1024;
pub const PARA_MARK: char = '\r';
pub const SECT_MARK: char = '\x1d';
const INLINE: &str = r"[^\r\x{1D}]";

#[derive(Default, Debug, Clone, Copy)]
pub struct Opts {
    pub regex: bool,
    pub wildcards: bool,
    pub literal: bool,
    pub match_case: bool,
    pub ignore_space: bool,
    pub ignore_punct: bool,
    pub whole_word: bool,
    pub prefix: bool,
    pub suffix: bool,
}

#[derive(Debug)]
pub struct Compiled {
    pub pattern: String,
    pub spans_paras: bool,
    pub case_insensitive: bool,
}

fn code(input: &mut Chars<'_>) -> Option<char> {
    let mut tail = input.clone();
    let key = tail.next()?;
    let c = match key {
        'p' => PARA_MARK,
        'l' => '\n',
        'm' => '\x0c',
        'n' => '\x0e',
        't' => '\t',
        '^' => '^',
        's' => '\u{a0}',
        '~' => '‑',
        '-' => '\u{ad}',
        '=' => '–',
        '+' => '—',
        'v' => '¶',
        '%' => '§',
        'u' | '0'..='9' => {
            let digits = if key == 'u' { tail.as_str() } else { input.as_str() };
            let limit = if key == 'u' { 5 } else { 4 };
            let n = digits.bytes().take(limit).take_while(u8::is_ascii_digit).count();
            let value = digits[..n].parse::<u32>().ok()?;
            tail = digits[n..].chars();
            match value {
                11 => '\n',
                12 => '\x0c',
                13 => PARA_MARK,
                14 => '\x0e',
                30 => '‑',
                31 => '\u{ad}',
                128..=159 if key == '0' => {
                    let symbol = cp1252(value as u8);
                    if symbol.is_control() || symbol == char::REPLACEMENT_CHARACTER {
                        return None;
                    }
                    symbol
                }
                _ => char::from_u32(value).filter(|v| *v == '\t' || !v.is_control())?,
            }
        }
        _ => return None,
    };
    *input = tail;
    Some(c)
}

fn literal(output: &mut String, c: char) {
    if c == PARA_MARK {
        output.push_str(r"\r");
        return;
    }
    if r"\.+*?()|[]{}^$#&-~".contains(c) {
        output.push('\\')
    }
    output.push(c);
}

fn repeat(out: &mut String, spec: &str) -> Result<(), String> {
    use std::fmt::Write;
    let invalid = || format!("{{{spec}}} is not a valid count");
    let number = |raw: &str| -> Result<u32, String> {
        let parsed = raw.trim().parse().map_err(|_| invalid())?;
        if parsed > 1000 {
            return Err("counts go up to 1000".into());
        }
        Ok(parsed)
    };
    if let Some((first, last)) = spec.split_once([',', ';']) {
        let low = if first.trim().is_empty() { 0 } else { number(first)? };
        let _ = write!(out, "{{{low},");
        if !last.trim().is_empty() {
            let high = number(last)?;
            if high < low {
                return Err(invalid());
            }
            let _ = write!(out, "{high}");
        }
    } else {
        let _ = write!(out, "{{{}", number(spec)?);
    }
    out.push('}');
    Ok(())
}

fn bracket(out: &mut String, spec: &str) -> Result<(), String> {
    let mut chars = if let Some(body) = spec.strip_prefix('!') {
        out.push_str(r"[^\r\x{1D}");
        body.chars()
    } else {
        out.push('[');
        spec.chars()
    };
    if chars.as_str().is_empty() {
        return Err("[ ] needs at least one character".into());
    }
    while let Some(mut left) = chars.next() {
        if left == '\\' {
            left = chars.next().unwrap_or('\\')
        }
        literal(out, left);
        let mut look = chars.clone();
        if let (Some('-'), Some(right)) = (look.next(), look.next()) {
            if right < left {
                return Err(format!("[{left}-{right}] is not in ascending order"));
            }
            out.push('-');
            literal(out, right);
            chars = look;
        }
    }
    out.push(']');
    Ok(())
}

fn wildcard(output: &mut String, token: char, stream: &mut Chars<'_>) -> Result<(), String> {
    match token {
        '*' | '?' => {
            output.push_str(INLINE);
            if token == '*' {
                output.push_str("*?")
            }
        }
        '(' | ')' => output.push(token),
        '<' => output.push_str(r"\b{start}"),
        '>' => output.push_str(r"\b{end}"),
        '@' => output.push('+'),
        '\\' => {
            let next = stream.next().unwrap_or('\\');
            if next.is_ascii_digit() {
                return Err(r"back-references (\1) work in Replace with, not in Find what".into());
            }
            literal(output, next)
        }
        '{' | '[' => {
            let end = if token == '{' { '}' } else { ']' };
            let (body, rest) = stream.as_str().split_once(end).ok_or_else(|| format!("a {token} needs a closing {end}"))?;
            *stream = rest.chars();
            if token == '{' { repeat(output, body)? } else { bracket(output, body)? }
        }
        _ => literal(output, token),
    }
    Ok(())
}

fn word_pattern(query: &str, options: &Opts) -> Result<(String, bool), String> {
    let gap = match (options.wildcards, options.ignore_space, options.ignore_punct) {
        (false, true, true) => r"[\p{P} \t\x{A0}]*",
        (false, true, false) => r"[ \t\x{A0}]*",
        (false, false, true) => r"\p{P}*",
        _ => "",
    };
    let mut pattern = String::with_capacity(query.len());
    let mut span = false;
    let mut input = query.chars();
    while let Some(c) = input.next() {
        let mark = pattern.len();
        if mark != 0 {
            pattern.push_str(gap)
        }
        if c == '^' {
            let special = match input.as_str().as_bytes().first() {
                Some(b'?') => Some(INLINE),
                Some(b'#') => Some("[0-9]"),
                Some(b'$') => Some(r"\p{L}"),
                Some(b'g') => Some(r"\x{FFFC}"),
                Some(b'w') => Some(r"[ \t\x{A0}]+"),
                Some(b'b') => {
                    span = true;
                    Some(r"\x{1D}")
                }
                _ => None,
            };
            if let Some(s) = special {
                input.next();
                pattern.push_str(s);
                continue;
            }
            if let Some(ch) = code(&mut input) {
                span |= ch == PARA_MARK;
                literal(&mut pattern, ch);
                continue;
            }
        }
        if options.wildcards {
            wildcard(&mut pattern, c, &mut input)?;
            continue;
        }
        let omit = options.ignore_space && matches!(c, ' ' | '\t' | '\u{a0}')
            || options.ignore_punct && (c.is_ascii_punctuation() || matches!(c, '¡' | '¿' | '«' | '»' | '\u{2010}'..='\u{2027}'));
        if omit {
            pattern.truncate(mark);
            continue;
        }
        match c {
            '"' => pattern.push_str("[\"“”]"),
            '\'' => pattern.push_str("['‘’]"),
            _ => literal(&mut pattern, c),
        }
    }
    Ok((pattern, span))
}

pub fn compile(query: &str, o: &Opts) -> Result<Compiled, String> {
    if query.chars().nth(MAX_PATTERN).is_some() {
        return Err(format!("Limit the search text to {MAX_PATTERN} characters."));
    }
    let (mut pattern, spans_paras) = match (o.regex, o.literal) {
        (true, _) => (query.to_owned(), true),
        (_, true) => (regex::escape(query), false),
        _ => word_pattern(query, o)?,
    };
    let word_rules = o.regex || !o.wildcards;
    if word_rules && (o.prefix || o.suffix || o.whole_word) {
        let edge = |on: bool| if on || o.whole_word { r"\b" } else { "" };
        pattern = format!("{}(?:{pattern}){}", edge(o.prefix), edge(o.suffix));
    }
    Ok(Compiled { pattern, spans_paras, case_insensitive: word_rules && !o.match_case })
}

#[derive(Debug, PartialEq, Clone)]
pub enum Piece {
    Found,
    Clip,
    Quote(char),
    Named(String),
    Group(usize),
    Lit(String),
}

#[derive(Clone, Copy, Debug)]
pub enum Quotes {
    Smart { before: Option<char> },
    Straight,
}

#[derive(Default)]
struct Template {
    tokens: Vec<Piece>,
    text: String,
    braces: BraceScan,
}

#[derive(Default)]
enum BraceScan {
    #[default]
    Allowed,
    Exhausted,
}

impl BraceScan {
    fn name<'a>(&mut self, tail: &'a str) -> Option<(&'a str, &'a str)> {
        if matches!(self, Self::Allowed)
            && let Some(braced) = tail.strip_prefix('{')
        {
            let parts = braced.split_once('}');
            if parts.is_none() {
                *self = Self::Exhausted;
            }
            return parts;
        }
        let width = tail.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count();
        Some(tail.split_at(width))
    }
}
impl Template {
    fn finish_text(&mut self) {
        if !self.text.is_empty() {
            self.tokens.push(Piece::Lit(std::mem::take(&mut self.text)));
        }
    }
    fn emit(&mut self, piece: Piece) {
        self.finish_text();
        self.tokens.push(piece);
    }
    fn dollar(&mut self, stream: &mut Chars<'_>) {
        let tail = stream.as_str();
        if let Some(rest) = tail.strip_prefix('$') {
            *stream = rest.chars();
            self.text.push('$');
            return;
        }
        let Some((name, rest)) = self.braces.name(tail) else {
            self.text.push('$');
            return;
        };
        if name.is_empty() {
            self.text.push('$');
            return;
        }
        *stream = rest.chars();
        if name.as_bytes().iter().all(u8::is_ascii_digit) {
            self.finish_text();
            if let Ok(number) = name.parse() {
                self.tokens.push(Piece::Group(number))
            }
        } else {
            self.emit(Piece::Named(name.to_owned()))
        }
    }
    fn escape(&mut self, stream: &mut Chars<'_>, regex: bool) {
        let Some(value) = stream.clone().next() else {
            self.text.push('\\');
            return;
        };
        match value {
            '1'..='9' => self.emit(Piece::Group(value as usize - '0' as usize)),
            'n' if regex => self.text.push(PARA_MARK),
            't' if regex => self.text.push('\t'),
            '\\' | '$' | '^' => self.text.push(value),
            _ if regex => {
                self.text.push('\\');
                return;
            }
            _ => self.text.push(value),
        }
        stream.next();
    }
}

pub fn parse_replace(with: &str, opts: &Opts) -> Vec<Piece> {
    if opts.literal && !opts.regex {
        return vec![Piece::Lit(with.to_owned())];
    }
    let mut t = Template::default();
    let mut stream = with.chars();
    while let Some(c) = stream.next() {
        match c {
            '$' if opts.regex => t.dollar(&mut stream),
            '\\' if opts.regex || opts.wildcards => t.escape(&mut stream, opts.regex),
            '^' if !opts.literal => match stream.as_str().as_bytes().first() {
                Some(b'&' | b'c') => t.emit(if stream.next() == Some('&') { Piece::Found } else { Piece::Clip }),
                _ => t.text.push(code(&mut stream).unwrap_or('^')),
            },
            '\'' | '"' if !opts.regex => t.emit(Piece::Quote(c)),
            _ => t.text.push(c),
        }
    }
    t.finish_text();
    t.tokens
}

pub fn resolve_names(mut pieces: Vec<Piece>, index: &dyn Fn(&str) -> Option<usize>) -> Vec<Piece> {
    pieces.retain_mut(|token| {
        if let Piece::Named(key) = token {
            let Some(id) = index(key) else { return false };
            *token = Piece::Group(id);
        }
        true
    });
    pieces
}

pub fn has_typed_quote(pieces: &[Piece]) -> bool {
    for piece in pieces {
        if let Piece::Quote(_) = piece {
            return true;
        }
    }
    false
}

pub fn already_curled(found: &str, rep: &str) -> bool {
    fn fold(c: char) -> char {
        match c {
            '’' => '‘',
            '”' => '“',
            _ => c,
        }
    }
    found.chars().map(fold).eq(rep.chars().map(fold))
}

/// Shared across all stories while Replace All is still in its preflight phase.
pub(super) struct ExpansionBudget {
    bytes: usize,
    steps: usize,
}

impl Default for ExpansionBudget {
    fn default() -> Self {
        Self { bytes: 128 * 1024 * 1024, steps: 8 * 1024 * 1024 }
    }
}

const TOO_LARGE: &str = "replacement exceeds the document expansion limit";

impl ExpansionBudget {
    #[cfg(test)]
    pub(super) fn for_test(bytes: usize) -> Self {
        Self { bytes, ..Self::default() }
    }
    fn debit(&mut self, size: usize) -> Result<(), &'static str> {
        self.bytes = self.bytes.checked_sub(size).ok_or(TOO_LARGE)?;
        Ok(())
    }

    fn insert(&mut self, dst: &mut String, value: &str, separator: char) -> Result<(), &'static str> {
        // A CRLF pair collapses to one byte. Debit only what will be inserted.
        let mut segments = value.split(separator);
        let first = segments.next().unwrap_or_default();
        self.debit(first.len())?;
        dst.push_str(first);
        let mut cr = first.ends_with('\r');
        for segment in segments {
            let needs_break = separator != '\n' || !cr;
            self.debit(segment.len() + usize::from(needs_break))?;
            if needs_break {
                dst.push(PARA_MARK)
            }
            dst.push_str(segment);
            cr = segment.ends_with('\r');
        }
        Ok(())
    }

    pub(super) fn expand<T: AsRef<str>>(
        &mut self,
        pieces: &[Piece],
        found: &str,
        group: &dyn Fn(usize) -> Option<T>,
        clip: &str,
        quotes: Quotes,
    ) -> Result<String, &'static str> {
        self.steps = self.steps.checked_sub(pieces.len().max(1)).ok_or(TOO_LARGE)?;
        let mut result = String::new();
        for part in pieces {
            match part {
                Piece::Lit(s) => {
                    self.debit(s.len())?;
                    result.push_str(s)
                }
                Piece::Quote(typed) => {
                    let mark = match quotes {
                        Quotes::Straight => *typed,
                        Quotes::Smart { before } => {
                            super::text::smart_quote(result.chars().next_back().or(before), *typed).and_then(|s| s.chars().next()).unwrap_or(*typed)
                        }
                    };
                    self.debit(mark.len_utf8())?;
                    result.push(mark);
                }
                Piece::Clip => self.insert(&mut result, clip, '\n')?,
                Piece::Found => self.insert(&mut result, found, SECT_MARK)?,
                Piece::Group(n) => {
                    if let Some(value) = group(*n) {
                        self.insert(&mut result, value.as_ref(), SECT_MARK)?;
                    }
                }
                Piece::Named(_) => continue,
            }
        }
        Ok(result)
    }
}

/// Expand one template in isolation. Document commands use a single cumulative budget.
pub fn expand(pieces: &[Piece], found: &str, group: &dyn Fn(usize) -> Option<String>, clip: &str, quotes: Quotes) -> String {
    ExpansionBudget { bytes: usize::MAX, steps: usize::MAX }.expand(pieces, found, group, clip, quotes).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn render(source: &str, flags: Opts, quotes: Quotes) -> String {
        expand(&parse_replace(source, &flags), "", &|_| None, "", quotes)
    }

    #[test]
    fn punctuation_uses_left_context_only_for_typed_marks() {
        let normal = Opts::default();
        for (prior, input, want) in [
            (None, "\"", "“"),
            (Some(' '), "\"", "“"),
            (Some('d'), "\"", "”"),
            (Some('n'), "'", "’"),
            (Some(' '), "\"quoted\"", "“quoted”"),
            (Some('x'), " 'a'", " ‘a’"),
            (Some('x'), "^p\"", "\r“"),
            (Some('x'), "^034^039^u34^0039", "\"'\"'"),
        ] {
            assert_eq!(render(input, normal, Quotes::Smart { before: prior }), want);
        }
        assert_eq!(render("\"a'", normal, Quotes::Straight), "\"a'");
        let start = Quotes::Smart { before: None };
        assert_eq!(render("\"", Opts { regex: true, ..normal }, start), "\"");
        assert_eq!(render("\\\"\"", Opts { wildcards: true, ..normal }, start), "\"”");
        assert_eq!(render("\"", Opts { wildcards: true, ..normal }, start), "“");
    }
    #[test]
    fn curly_pairs_are_interchangeable_only_within_the_same_family() {
        for (a, b, same) in
            [("’", "‘", true), ("don’t", "don’t", true), ("“", "”", true), ("'", "’", false), ("’", "”", false), ("dont", "don’t", false)]
        {
            assert_eq!(already_curled(a, b), same);
        }
    }
    #[test]
    fn leading_zero_selects_windows_codes_in_both_search_languages() {
        let matches = |query: &str, hay: &str, wildcards| {
            let flags = Opts { wildcards, ..Default::default() };
            regex::Regex::new(&compile(query, &flags).unwrap().pattern).unwrap().is_match(hay)
        };
        for (input, decoded) in [("^0151", "—"), ("^0150", "–"), ("^0128", "€"), ("^0145", "‘"), ("^13", "\r"), ("^0065", "A")] {
            for wild in [true, false] {
                assert!(matches(input, &format!("α{decoded}ß"), wild), "{input}");
                assert!(!matches(input, input, wild));
            }
            assert_eq!(render(&format!("x{input}y"), Opts::default(), Quotes::Straight), format!("x{decoded}y"));
        }
        for code in ["^0129", "^0141", "^0143", "^0144", "^0157"] {
            assert_eq!(render(code, Opts::default(), Quotes::Straight), code);
        }
        assert!(!matches("^151", "—", false));
        assert!(!matches("^150", "–", false));
    }
    #[test]
    fn references_preserve_unicode_and_normalize_only_document_breaks() {
        let pieces = parse_replace("$name$2$$", &Opts { regex: true, ..Default::default() });
        let refs = resolve_names(pieces, &|key| (key == "name").then_some(1));
        let output = expand(
            &refs,
            "",
            &|n| match n {
                1 => Some("水\x1d🙂".into()),
                2 => Some("ä".into()),
                _ => None,
            },
            "",
            Quotes::Straight,
        );
        assert_eq!(output, "水\r🙂ä$");
        let parts = parse_replace("^&^c", &Opts::default());
        assert_eq!(expand(&parts, "x\x1d", &|_| None, "y\r\n\nz\r", Quotes::Straight), "x\ry\r\rz\r");
    }
    #[test]
    fn limits_charge_across_successive_matches_including_empty_groups() {
        let mut quota = ExpansionBudget { bytes: 3, steps: 3 };
        let mut fill = |part| quota.expand(&[part], "é", &|_| None::<String>, "\r\n", Quotes::Straight);
        assert_eq!(fill(Piece::Found).as_deref(), Ok("é"));
        assert_eq!(fill(Piece::Clip).as_deref(), Ok("\r"));
        assert_eq!(fill(Piece::Quote('\'')).unwrap_err(), TOO_LARGE);
        assert_eq!(fill(Piece::Group(3)).unwrap_err(), TOO_LARGE);
    }
}
