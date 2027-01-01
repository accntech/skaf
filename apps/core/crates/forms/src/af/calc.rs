use super::format::{js_number, make_number};
use super::script::{MAX_NESTING, Parser, js_str};
use super::*;

// ── renaming fields in calculations ─────────────────────────────────────────────────────────

/// A JavaScript token, as far as finding the field names a calculation reads needs.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Js {
    Ident,
    /// A string literal, its escapes undone.
    Str(String),
    Punct(char),
    /// A number, a regular expression, a plain template literal, or the closing chunk of a template literal (a chunk ending in `${` is emitted as `Punct('{')`).
    Other,
}

/// A [`Js`] token with its byte range in the script.
pub(super) type Token = (Range<usize>, Js);

/// Words after which `/` starts a regular expression instead of dividing.
const BEFORE_REGEX: [&str; 12] = ["return", "typeof", "case", "do", "else", "in", "new", "delete", "void", "throw", "instanceof", "yield"];

/// Words whose condition, in parentheses, comes before a statement, so a `/` after it starts a
/// regular expression. The `while` that ends a `do` loop counts too: the loop ends at its `)`, so
/// a `/` after it starts the next statement, and can't divide.
const BEFORE_CONDITION: [&str; 4] = ["if", "while", "for", "with"];

/// Context of an open delimiter. Only the left side of a for header can introduce `of`.
#[derive(Clone, Copy)]
enum Delimiter {
    Group,
    Condition,
    For(ForHeader),
    Template,
}

#[derive(Clone, Copy)]
enum ForHeader {
    Binding,
    Expression,
}

#[derive(Clone, Copy)]
enum ExpressionPosition {
    Operand,
    AfterValue,
}

impl ExpressionPosition {
    fn expecting_operand(expected: bool) -> Self {
        if expected { Self::Operand } else { Self::AfterValue }
    }
}

enum RegexSearch {
    Ready,
    SuppressedUntil(usize),
}

impl RegexSearch {
    fn can_start(&self, offset: usize) -> bool {
        match *self {
            Self::Ready => true,
            Self::SuppressedUntil(end) => offset >= end,
        }
    }
}

/// Scans template-literal text from `start` (past the opening `` ` `` or substitution `}`) to its
/// closing `` ` `` (`false`) or the `${` of the next substitution (`true`).
fn scan_template(js: &str, start: usize) -> Option<(usize, bool)> {
    let mut chars = js.get(start..)?.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '\\' => {
                chars.next()?;
            }
            '`' => return Some((start + offset + 1, false)),
            '$' if chars.peek().is_some_and(|&(_, next)| next == '{') => return Some((start + offset + 2, true)),
            _ => {}
        }
    }
    None
}

/// JavaScript's tokens with their byte ranges, and apart from them the text of each comment
/// (inside its `//`, or its `/*` and `*/`): enough of the language to tell code from strings,
/// comments and regular expressions. The tokens stop where a string, comment or template literal
/// never ends; a comment that never ends runs to the end of the script.
pub(super) fn js_tokens(js: &str) -> (Vec<Token>, Vec<Range<usize>>) {
    JavascriptTokens {
        source: js,
        cursor: 0,
        regex: RegexSearch::Ready,
        delimiters: Vec::new(),
        tokens: Vec::new(),
        comments: Vec::new(),
        position: ExpressionPosition::Operand,
    }
    .collect()
}

struct JavascriptTokens<'a> {
    source: &'a str,
    cursor: usize,
    regex: RegexSearch,
    delimiters: Vec<(char, Delimiter)>,
    tokens: Vec<Token>,
    comments: Vec<Range<usize>>,
    position: ExpressionPosition,
}

impl JavascriptTokens<'_> {
    fn collect(mut self) -> (Vec<Token>, Vec<Range<usize>>) {
        while self.cursor < self.source.len() {
            let line_break = self.trivia();
            let start = self.cursor;
            let Some(token) = self.token(line_break) else {
                break;
            };
            let entry = (start..self.cursor, token);
            self.position = expression_position(self.source, &entry, &self.tokens, &mut self.delimiters);
            self.tokens.push(entry);
        }
        (self.tokens, self.comments)
    }

    fn trivia(&mut self) -> bool {
        let source = self.source;
        let mut newline = false;
        loop {
            let start = self.cursor;
            let rest = &source[start..];
            if let Some(body) = rest.strip_prefix("//") {
                self.cursor += 2 + body.find(js_newline).unwrap_or(body.len());
                self.comments.push(start + 2..self.cursor);
                continue;
            }
            if let Some(body) = rest.strip_prefix("/*") {
                let end = body.find("*/").unwrap_or(body.len());
                newline |= body[..end].contains(js_newline);
                self.comments.push(start + 2..start + 2 + end);
                self.cursor = (start + 4 + end).min(source.len());
                continue;
            }
            let Some(c) = rest.chars().next().filter(|c| c.is_ascii_whitespace() || js_newline(*c)) else {
                return newline;
            };
            newline |= js_newline(c);
            self.cursor += c.len_utf8();
        }
    }

    fn token(&mut self, line_break: bool) -> Option<Js> {
        let source = self.source;
        let start = self.cursor;
        let rest = &source[start..];
        let first = rest.chars().next()?;
        match first {
            '"' | '\'' => {
                let mut decoder = Parser { s: source.as_bytes(), i: start, depth: 0 };
                let value = decoder.string()?;
                self.cursor = decoder.i;
                Some(Js::Str(value))
            }
            '`' => self.template_chunk(),
            '}' if matches!(self.delimiters.last(), Some(('}', Delimiter::Template))) => {
                self.delimiters.pop();
                self.template_chunk()
            }
            '/' if matches!(self.position, ExpressionPosition::Operand) && self.regex.can_start(start) => Some(match regex_body(rest) {
                Ok(end) => {
                    self.cursor = start + end;
                    self.word(false);
                    Js::Other
                }
                Err(stop) => {
                    self.regex = RegexSearch::SuppressedUntil(start + stop);
                    self.cursor += 1;
                    Js::Punct('/')
                }
            }),
            '+' | '-' if matches!(self.position, ExpressionPosition::AfterValue) && !line_break && rest.as_bytes().get(1) == Some(&(first as u8)) => {
                self.cursor += 2;
                Some(Js::Other)
            }
            c if js_word(c) => {
                let number = c.is_ascii_digit();
                self.word(number);
                Some(if number { Js::Other } else { Js::Ident })
            }
            c => {
                self.cursor += c.len_utf8();
                Some(Js::Punct(c))
            }
        }
    }

    fn word(&mut self, allow_dot: bool) {
        let rest = &self.source[self.cursor..];
        self.cursor += rest.find(|c| !(js_word(c) || allow_dot && c == '.')).unwrap_or(rest.len());
    }

    fn template_chunk(&mut self) -> Option<Js> {
        let (end, substitution) = scan_template(self.source, self.cursor + 1)?;
        self.cursor = end;
        Some(if substitution { Js::Punct('{') } else { Js::Other })
    }
}

fn js_newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn js_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '$') || (!c.is_ascii() && !js_newline(c))
}

enum RegexPart {
    Body,
    CharacterClass,
}

/// Read one regex and record where a failed search stopped so later slashes can reuse it.
fn regex_body(rest: &str) -> Result<usize, usize> {
    let mut chars = rest.char_indices().skip(1);
    let mut part = RegexPart::Body;
    while let Some((offset, c)) = chars.next() {
        match c {
            c if js_newline(c) => return Err(offset),
            '\\' => match chars.next() {
                Some((end, escaped)) if js_newline(escaped) => return Err(end),
                None => return Err(rest.len()),
                Some(_) => {}
            },
            '[' => part = RegexPart::CharacterClass,
            ']' => part = RegexPart::Body,
            '/' if matches!(part, RegexPart::Body) => return Ok(offset + 1),
            _ => {}
        }
    }
    Err(rest.len())
}

/// Update open delimiters and decide whether the following slash can start a regular expression.
fn expression_position(source: &str, entry: &Token, prior: &[Token], delimiters: &mut Vec<(char, Delimiter)>) -> ExpressionPosition {
    let follows_dot = matches!(prior.last(), Some((_, Js::Punct('.'))));
    match entry.1 {
        Js::Ident => {
            let word = source.get(entry.0.clone()).unwrap_or_default();
            let mut opens_expression = !follows_dot && BEFORE_REGEX.contains(&word);
            if let Some((_, Delimiter::For(phase))) = delimiters.last_mut() {
                if !follows_dot && word == "in" {
                    *phase = ForHeader::Expression;
                } else if matches!(phase, ForHeader::Binding) && word == "of" && for_target_ends(source, prior) {
                    *phase = ForHeader::Expression;
                    opens_expression = true;
                }
            }
            ExpressionPosition::expecting_operand(opens_expression)
        }
        Js::Punct(punctuation) => {
            let opening = match punctuation {
                '(' => Some((')', opens_condition(source, prior))),
                '[' => Some((']', Delimiter::Group)),
                '{' => {
                    let template = source.get(entry.0.clone()).is_some_and(|token| token.ends_with("${"));
                    Some(('}', if template { Delimiter::Template } else { Delimiter::Group }))
                }
                _ => None,
            };
            if let Some(opening) = opening {
                delimiters.push(opening);
                return ExpressionPosition::Operand;
            }
            match punctuation {
                ';' | '=' => {
                    if let Some((_, Delimiter::For(phase))) = delimiters.last_mut() {
                        *phase = ForHeader::Expression;
                    }
                    ExpressionPosition::Operand
                }
                ')' | ']' | '}' => {
                    let context = delimiters.last().is_some_and(|(closing, _)| *closing == punctuation).then(|| delimiters.pop()).flatten();
                    ExpressionPosition::expecting_operand(
                        punctuation == ')' && matches!(context, Some((_, Delimiter::Condition | Delimiter::For(_)))),
                    )
                }
                _ => ExpressionPosition::Operand,
            }
        }
        Js::Other | Js::Str(_) => ExpressionPosition::AfterValue,
    }
}

/// Whether a `(` after `tokens` opens the condition of `if`, `while`, `for` (including
/// `for await`) or `with`, and not
/// the arguments of a method that has one of those names (`o.if(x)`).
fn opens_condition(source: &str, tokens: &[Token]) -> Delimiter {
    let keyword_at = |index: usize| match tokens.get(index) {
        Some((span, Js::Ident)) => source.get(span.clone()),
        _ => None,
    };
    let Some(last) = tokens.len().checked_sub(1) else { return Delimiter::Group };
    let head = if keyword_at(last) == Some("await") {
        let Some(head) = last.checked_sub(1).filter(|&head| keyword_at(head) == Some("for")) else { return Delimiter::Group };
        head
    } else {
        last
    };
    let dot = head.checked_sub(1).and_then(|before| tokens.get(before)).is_some_and(|(_, kind)| *kind == Js::Punct('.'));
    match keyword_at(head).filter(|_| !dot) {
        Some("for") => Delimiter::For(ForHeader::Binding),
        Some(word) if BEFORE_CONDITION.contains(&word) => Delimiter::Condition,
        _ => Delimiter::Group,
    }
}

/// A binding/assignment target before the for-of separator, not a declaration keyword,
/// expression-opening operator, or the start of the header itself.
fn for_target_ends(js: &str, tokens: &[Token]) -> bool {
    let Some((span, token)) = tokens.last() else { return false };
    match token {
        Js::Ident => js.get(span.clone()).is_none_or(|word| ["var", "let", "const"].iter().all(|keyword| word != *keyword)),
        Js::Punct(c) => [']', '}', ')'].contains(c),
        _ => false,
    }
}

/// Where a Calculate script keeps its simplified field notation: between `BVCALC` and the
/// `EVCALC` after it, in the first of `comments` that holds both, as Acrobat writes it
/// (`/** BVCALC a + b EVCALC **/`). A string or code that spells the markers is not the notation.
pub(super) fn notation_range(js: &str, comments: &[Range<usize>]) -> Option<Range<usize>> {
    for range in comments {
        let Some(text) = js.get(range.clone()) else { continue };
        if let Some((_, remainder)) = text.split_once("BVCALC")
            && let Some((equation, _)) = remainder.split_once("EVCALC")
        {
            let start = range.end - remainder.len();
            return Some(start..start + equation.len());
        }
    }
    None
}

/// A place where a Calculate script names a field.
#[derive(Clone, Debug, PartialEq)]
enum Site {
    /// A string literal holding one name: `getField("a")`, or an item of an
    /// `AFSimple_Calculate` list.
    Literal(String),
    /// An `AFSimple_Calculate` list written as one string of comma-separated names.
    Commas(String),
    /// A name in the simplified field notation of a `BVCALC` comment.
    Notation(String),
    /// A field read by a name built at run time: a `getField` whose argument is more than one
    /// string literal (`getField("row" + i)`), or an `AFSimple_Calculate` list that isn't
    /// written out. Which field it is isn't known.
    Built,
}

impl Site {
    fn names(&self) -> impl Iterator<Item = &str> {
        let (direct, list) = match self {
            Site::Literal(name) | Site::Notation(name) => (Some(name.as_str()), None),
            Site::Commas(list) => (None, Some(list.as_str())),
            Site::Built => (None, None),
        };
        direct.into_iter().chain(list.into_iter().flat_map(|list| list.split(',').map(str::trim).filter(|name| !name.is_empty())))
    }

    fn renamed(&self, old: &str, new: &str) -> Option<String> {
        match self {
            Site::Literal(name) if name == old => Some(js_str(new)),
            Site::Notation(name) if name == old => Some(notation_name(new)),
            Site::Commas(list) => {
                let mut changed = false;
                let mut output = String::with_capacity(list.len());
                for (position, member) in list.split(',').enumerate() {
                    if position != 0 {
                        output.push(',');
                    }
                    if member.trim() == old
                        && let Some((left, right)) = member.split_once(old)
                    {
                        output.push_str(left);
                        output.push_str(new);
                        output.push_str(right);
                        changed = true;
                    } else {
                        output.push_str(member);
                    }
                }
                changed.then(|| js_str(&output))
            }
            _ => None,
        }
    }
}

/// Where a Calculate script names fields, in order: the simplified field notation in its comment
/// (see [`notation_range`]; [`parse_calculate`] reads it there too), the field list of
/// `AFSimple_Calculate`, and every `getField` whose whole argument is one string literal. A name
/// built at run time (`getField("row" + i)`) is a [`Site::Built`], at its `getField` or
/// `AFSimple_Calculate`.
fn calculation_sites(js: &str) -> Vec<(Range<usize>, Site)> {
    let (tokens, comments) = js_tokens(js);
    let mut sites = Vec::new();
    if let Some(notation) = notation_range(js, &comments)
        && let Some(expression) = js.get(notation.clone())
    {
        sites.extend(notation_entries(expression).filter_map(|(span, token)| {
            let Notation::Name(name) = token else { return None };
            let offset = notation.start;
            Some((offset + span.start..offset + span.end, Site::Notation(name)))
        }));
    }

    struct Arguments<'a> {
        tokens: &'a [Token],
        source: &'a str,
    }
    impl Arguments<'_> {
        fn symbol(&self, index: usize, punct: char) -> bool {
            matches!(self.tokens.get(index), Some((_, Js::Punct(actual))) if *actual == punct)
        }
        fn name(&self, index: usize) -> Option<&str> {
            match self.tokens.get(index)? {
                (span, Js::Ident) => self.source.get(span.clone()),
                _ => None,
            }
        }
        fn literal(&self, index: usize) -> Option<(&Range<usize>, &str)> {
            match self.tokens.get(index)? {
                (span, Js::Str(text)) => Some((span, text)),
                _ => None,
            }
        }

        /// Read arguments that are literal names. A false result says the call also uses
        /// something other than the names that could be read.
        fn simple_list(&self, mut index: usize, out: &mut Vec<(Range<usize>, Site)>) -> bool {
            if let Some((span, list)) = self.literal(index) {
                let closed = self.symbol(index + 1, ')');
                if closed || self.symbol(index + 1, ',') {
                    out.push((span.clone(), Site::Commas(list.to_owned())));
                }
                return closed;
            }
            let closing = if self.symbol(index, '[') {
                index += 1;
                ']'
            } else if self.name(index) == Some("new") && self.name(index + 1) == Some("Array") && self.symbol(index + 2, '(') {
                index += 3;
                ')'
            } else {
                return false;
            };
            while let Some((span, token)) = self.tokens.get(index) {
                match token {
                    Js::Punct(token) if *token == closing => return self.symbol(index + 1, ')'),
                    Js::Punct(',') => {}
                    Js::Str(name) if self.tokens.get(index + 1).is_none() || self.symbol(index + 1, ',') || self.symbol(index + 1, closing) => {
                        out.push((span.clone(), Site::Literal(name.clone())));
                    }
                    _ => return false,
                }
                index += 1;
            }
            false
        }
    }

    let arguments = Arguments { tokens: &tokens, source: js };
    for (index, (span, _)) in tokens.iter().enumerate() {
        if !arguments.symbol(index + 1, '(') {
            continue;
        }
        let all_literal = match arguments.name(index) {
            Some("getField") => {
                if let Some((span, name)) = arguments.literal(index + 2).filter(|_| arguments.symbol(index + 3, ')')) {
                    sites.push((span.clone(), Site::Literal(name.to_owned())));
                    true
                } else {
                    false
                }
            }
            Some("AFSimple_Calculate") => {
                arguments.literal(index + 2).is_some() && arguments.symbol(index + 3, ',') && arguments.simple_list(index + 4, &mut sites)
            }
            _ => continue,
        };
        if !all_literal {
            sites.push((span.clone(), Site::Built));
        }
    }
    sites.sort_by_key(|(range, _)| range.start);
    sites
}

/// A Calculate script with field `old` named `new` everywhere it reads it (see
/// [`calculation_sites`]), the rest kept as written; `None` when it doesn't read `old`. Also
/// `None` when the new name would read as more than a name there (one holding `EVCALC` would end
/// the notation early), so a script is never left meaning something else.
pub fn rename_in_calculation(js: &str, old: &str, new: &str) -> Option<String> {
    let prior = calculation_sites(js);
    let mut edits = prior.iter().filter_map(|(span, site)| site.renamed(old, new).map(|text| (span.clone(), text))).peekable();
    edits.peek()?;
    let rendered = splice(js, edits);
    let after = calculation_sites(&rendered);
    let expected = prior.iter().flat_map(|(_, site)| site.names()).map(|name| if name == old { new } else { name });
    after.iter().flat_map(|(_, site)| site.names()).eq(expected).then_some(rendered)
}

/// The fields a Calculate script reads by name (see [`calculation_sites`]), each once, in the
/// order it first names them.
pub fn calculation_reads(js: &str) -> Vec<String> {
    script_dependencies(js).0
}

/// Whether a Calculate script uses names that are only known when the script runs.
pub fn reads_built_names(js: &str) -> bool {
    script_dependencies(js).1
}

pub(crate) fn script_dependencies(js: &str) -> (Vec<String>, bool) {
    let sites = calculation_sites(js);
    let mut built = false;
    let mut known = std::collections::HashSet::new();
    let mut names = Vec::new();
    for (_, site) in &sites {
        if *site == Site::Built {
            built = true;
        }
        for name in site.names() {
            if known.insert(name) {
                names.push(name.to_owned());
            }
        }
    }
    (names, built)
}

impl Calculate {
    /// The fields it reads, each once, in the order it first names them. A name also stands for
    /// the fields under it (`row` for `row.0` and `row.1`), as [`calculate`] reads them.
    pub fn reads(&self) -> Vec<String> {
        match self {
            Calculate::None => Vec::new(),
            Calculate::Custom(script) => script_dependencies(script).0,
            Calculate::Simple { fields, .. } => {
                let mut seen = std::collections::HashSet::new();
                fields.iter().filter(|name| seen.insert(name.as_str())).cloned().collect()
            }
            Calculate::Notation(expr) => {
                unique(notation_entries(expr).filter_map(|(_, token)| if let Notation::Name(name) = token { Some(name) } else { None }))
            }
        }
    }
}

/// `names` without repeats, in order.
pub(super) fn unique(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names.into_iter().filter(|n| seen.insert(n.clone())).collect()
}

/// A token of simplified field notation.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Notation {
    /// A number, as written.
    Number,
    /// `+ - * / ( )`.
    Op(char),
    /// A field name, its `\` escapes undone.
    Name(String),
}

/// Simplified field notation's tokens, each with its byte range in `src`. Whitespace separates
/// them, and `\` escapes a space or an operator inside a name, as Acrobat writes them.
pub(super) fn notation_tokens(src: &str) -> Vec<(Range<usize>, Notation)> {
    notation_entries(src).collect()
}

pub(super) fn notation_entries(src: &str) -> impl Iterator<Item = (Range<usize>, Notation)> {
    let mut cursor = 0;
    std::iter::from_fn(move || {
        let pending = &src[cursor..];
        let tail = pending.trim_start();
        cursor += pending.len() - tail.len();
        let first = tail.chars().next()?;
        let (length, token) = if notation_operator(first) {
            (1, Notation::Op(first))
        } else if first.is_ascii_digit() || first == '.' {
            let length = tail.bytes().position(|byte| !(byte.is_ascii_digit() || byte == b'.')).unwrap_or(tail.len());
            (length, Notation::Number)
        } else {
            let mut name = String::new();
            let mut chars = tail.char_indices();
            let mut length = tail.len();
            while let Some((offset, ch)) = chars.next() {
                if ch.is_whitespace() || notation_operator(ch) {
                    length = offset;
                    break;
                }
                if ch == '\\' {
                    name.push(chars.next().map_or(ch, |(_, escaped)| escaped));
                } else {
                    name.push(ch);
                }
            }
            (length, Notation::Name(name))
        };
        let start = cursor;
        cursor += length;
        Some((start..cursor, token))
    })
}

fn notation_operator(ch: char) -> bool {
    matches!(ch, '+' | '-' | '*' | '/' | '(' | ')')
}

/// A field name as simplified field notation writes it: `\` before a space, an operator or a
/// `\`, and before a first character that would start a number.
pub(super) fn notation_name(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for (offset, ch) in name.char_indices() {
        let number_start = offset == 0 && (ch.is_ascii_digit() || ch == '.');
        if number_start || ch.is_whitespace() || ch == '\\' || notation_operator(ch) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// `src` with each range replaced. The ranges come in order and don't overlap; one that does
/// is left out rather than written over another.
fn splice(src: &str, edits: impl IntoIterator<Item = (Range<usize>, String)>) -> String {
    let mut builder = String::with_capacity(src.len());
    let mut consumed = 0;
    for (range, replacing) in edits {
        if range.start >= consumed
            && let Some(before) = src.get(..range.end).and_then(|prefix| prefix.get(consumed..range.start))
        {
            builder.push_str(before);
            builder.push_str(&replacing);
            consumed = range.end;
        }
    }
    builder.push_str(&src[consumed..]);
    builder
}

/// Simplified field notation as the JavaScript Acrobat writes after its `BVCALC` comment:
/// Each field name becomes `AFMakeNumber(this.getField("name").value)`; adjacent signs
/// are separated so binary plus/minus followed by a unary sign cannot become an update.
pub fn notation_js(expression: &str) -> String {
    let mut js = String::with_capacity(expression.len());
    let mut emitted = 0;
    for (span, token) in notation_entries(expression) {
        match token {
            Notation::Name(name) => {
                js.push_str(&expression[emitted..span.start]);
                js.push_str("AFMakeNumber(this.getField(");
                js.push_str(&js_str(&name));
                js.push_str(").value)");
                emitted = span.end;
            }
            Notation::Op(sign @ ('+' | '-')) if expression[span.end..].starts_with(sign) => {
                js.push_str(&expression[emitted..span.end]);
                js.push(' ');
                emitted = span.end;
            }
            _ => {}
        }
    }
    js.push_str(&expression[emitted..]);
    js
}

/// Evaluate simplified field notation: + - * / and parentheses over numbers and field names.
pub(super) fn eval_notation(src: &str, value_of: &dyn Fn(&str) -> f64) -> Option<f64> {
    #[derive(Clone, Copy)]
    enum Operation {
        Open,
        Unary { negative: bool },
        Binary(char, u8),
    }

    fn reduce(numbers: &mut Vec<f64>, operation: Operation) -> Option<()> {
        let right = numbers.pop()?;
        let value = match operation {
            Operation::Open => return None,
            Operation::Unary { negative } => {
                if negative {
                    -right
                } else {
                    right
                }
            }
            Operation::Binary(op, _) => {
                let left = numbers.pop()?;
                match op {
                    '+' => left + right,
                    '-' => left - right,
                    '*' => left * right,
                    '/' => left / right,
                    _ => return None,
                }
            }
        };
        numbers.push(value);
        Some(())
    }

    enum Input {
        Operand(f64),
        Symbol(char),
    }
    let tokens = notation_entries(src)
        .map(|(span, token)| match token {
            Notation::Number => src.get(span)?.parse().ok().map(Input::Operand),
            Notation::Name(name) => Some(Input::Operand(value_of(&name))),
            Notation::Op(symbol) => Some(Input::Symbol(symbol)),
        })
        .collect::<Option<Vec<_>>>()?;

    let mut numbers = Vec::new();
    let mut operators = Vec::new();
    let mut nesting = 0usize;
    let mut need_operand = true;
    for token in tokens {
        match token {
            Input::Operand(value) if need_operand => {
                numbers.push(value);
                need_operand = false;
            }
            Input::Symbol(symbol @ ('+' | '-' | '(')) if need_operand => {
                if nesting == MAX_NESTING {
                    return None;
                }
                nesting += 1;
                operators.push(if symbol == '(' { Operation::Open } else { Operation::Unary { negative: symbol == '-' } });
            }
            Input::Symbol(')') if !need_operand => loop {
                let operation = operators.pop()?;
                if matches!(operation, Operation::Open) {
                    nesting -= 1;
                    break;
                }
                reduce(&mut numbers, operation)?;
            },
            Input::Symbol(symbol @ ('+' | '-' | '*' | '/')) if !need_operand => {
                let priority = u8::from(matches!(symbol, '*' | '/'));
                while let Some(&Operation::Binary(_, precedence)) = operators.last() {
                    if precedence < priority {
                        break;
                    }
                    reduce(&mut numbers, operators.pop()?)?;
                }
                operators.push(Operation::Binary(symbol, priority));
                need_operand = true;
            }
            _ => return None,
        }
        if !need_operand {
            while let Some(&Operation::Unary { .. }) = operators.last() {
                reduce(&mut numbers, operators.pop()?)?;
                nesting -= 1;
            }
        }
    }
    if need_operand || nesting != 0 {
        return None;
    }
    while let Some(operation) = operators.pop() {
        reduce(&mut numbers, operation)?;
    }
    let [value] = numbers.as_slice() else { return None };
    value.is_finite().then_some(*value)
}

/// Most field values one `AFSimple_Calculate` list may expand to (a form has some thousands).
const MAX_EXPANDED_VALUES: usize = 1 << 20;

/// The Calculate event: the new value, given the current values of the other fields
/// (`values(name)` returns every field named `name` or below it, for groups).
pub fn calculate(c: &Calculate, values: &dyn Fn(&str) -> Vec<String>) -> Option<String> {
    let numeric = |value: &String| make_number(value).unwrap_or(0.0);
    let calculated = match c {
        Calculate::None | Calculate::Custom(_) => return None,
        Calculate::Notation(expression) => eval_notation(expression, &|name| values(name).first().map(numeric).unwrap_or(0.0))?,
        Calculate::Simple { op, fields } => {
            let mut result = match op {
                CalcOp::Sum | CalcOp::Average => 0.0,
                CalcOp::Product => 1.0,
                CalcOp::Minimum => f64::INFINITY,
                CalcOp::Maximum => f64::NEG_INFINITY,
            };
            let mut count = 0;
            for value in fields.iter().flat_map(|name| values(name)) {
                if count == MAX_EXPANDED_VALUES {
                    return None;
                }
                count += 1;
                let value = numeric(&value);
                result = match op {
                    CalcOp::Sum | CalcOp::Average => result + value,
                    CalcOp::Product => result * value,
                    CalcOp::Minimum => result.min(value),
                    CalcOp::Maximum => result.max(value),
                };
            }
            if count == 0 || !result.is_finite() {
                0.0
            } else if *op == CalcOp::Average {
                result / count as f64
            } else {
                result
            }
        }
    };
    Some(js_number(calculated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regex_scan_does_not_cross_line_break_after_backslash_or_split_utf8() {
        let js = "x = /a\\\nthis.getField(\"price\").value / 2;";
        assert_eq!(calculation_reads(js), vec!["price".to_owned()]);

        let js_utf8 = "var r = /\\é/; event.value = this.getField(\"tax\").value;";
        assert_eq!(calculation_reads(js_utf8), vec!["tax".to_owned()]);

        let trailing_backslash = "event.value = this.getField(\"subtotal\").value + /unterminated\\";
        assert_eq!(calculation_reads(trailing_backslash), vec!["subtotal".to_owned()]);
        let template_trailing = "event.value = this.getField(\"shipping\").value + `unterminated\\";
        assert_eq!(calculation_reads(template_trailing), vec!["shipping".to_owned()]);
    }

    #[test]
    fn eval_notation_supports_unary_plus() {
        let c = Calculate::Notation("+a + (+b)".to_owned());
        let out = calculate(&c, &|name| match name {
            "a" => vec!["3".to_owned()],
            "b" => vec!["4".to_owned()],
            _ => Vec::new(),
        });
        assert_eq!(out.as_deref(), Some("7"));
    }

    #[test]
    fn template_substitutions_read_and_rename_fields_without_breaking_outer_lexing() {
        let js = r#"var skip = `getField("price") \${getField("price")}`; event.value = `${this.getField("price").value} + ${{ v: getField('tax').value }.v} + ${`nested ${getField("fee").value}`}`;"#;
        assert_eq!(calculation_reads(js), vec!["price".to_owned(), "tax".to_owned(), "fee".to_owned()]);
        assert!(!reads_built_names(js));
        let renamed = rename_in_calculation(js, "price", "unit_price").unwrap();
        assert!(renamed.contains(r#"`getField("price") \${getField("price")}`"#), "{renamed}");
        assert!(renamed.contains(r#"${this.getField("unit_price").value}"#), "{renamed}");

        let built = r#"event.value = `${getField("row" + i).value}`;"#;
        assert!(reads_built_names(built));

        // Nested quotes/backticks and regex vs division around `${...}` keep later calls intact.
        let fmt_after_nested = "const q = `${\"`\"}`; AFPercent_Format(2, 1);";
        assert_eq!(parse_format(fmt_after_nested), Some(Format::Percent { decimals: 2, sep: 1 }));
        let regex_in_subst =
            "const r = `${/AFPercent_Format(0, 0)/.test(x)}-${/AFPercent_Format(0, 0)/.test(y)}` / 2; AFPercent_Format(2, 1); var z = 1 / 2;";
        assert_eq!(parse_format(regex_in_subst), Some(Format::Percent { decimals: 2, sep: 1 }));
        let for_of_subst = "for (const [x = `${of / 2}`] of /AFPercent_Format(0, 0)/g) {} AFPercent_Format(2, 1);";
        assert_eq!(parse_format(for_of_subst), Some(Format::Percent { decimals: 2, sep: 1 }));
        let for_of_iterable = "for (const x of `${of / 2}`) /AFPercent_Format(0, 0)/.test(x); AFPercent_Format(2, 1);";
        assert_eq!(parse_format(for_of_iterable), Some(Format::Percent { decimals: 2, sep: 1 }));
        let unterminated_tail = "event.value = `${this.getField(\"a\").value} unterminated + this.getField(\"b\").value";
        assert_eq!(calculation_reads(unterminated_tail), vec!["a".to_owned()]);
    }
}
