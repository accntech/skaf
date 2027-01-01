//! The nesting guard: whether a script nests deeper than boa's parser can take.
//!
//! boa parses by recursive descent with no depth limit of its own, and a stack overflow aborts
//! the process (it is not a panic, so `catch_unwind` can't stop it). So every script is scanned
//! before boa sees it, and one that nests too deeply is refused.
//!
//! A scan has to know which brackets are code, and that depends on where strings, templates,
//! comments and regular expressions begin and end. Most of that follows from the bytes, but a
//! `/` that isn't a comment is a division or the start of a regular expression depending on
//! where the parser is, which a scan can't know. A scan that guesses can be put out of phase:
//! after `/'/`, the quote in the regular expression made the real nesting that followed look
//! like string text (#5079). So the scan doesn't guess. It follows every reading at once,
//! splitting at each such `/` into a division and a regular expression, and counts nesting on
//! each reading. boa's reading is always one of them, so the deepest is at least as deep as
//! boa's. A reading boa would reject is dropped at the byte where boa stops with a syntax error
//! (a string or regular expression running into a line break, a regular expression's groups not
//! matching), which keeps divisions from leaving stray readings behind.

/// Deepest nesting of `(`, `[`, `{` and template substitutions (`${`).
pub(crate) const MAX_BRACKET_DEPTH: usize = 64;

/// Longest run of prefix operators (`!`, `~`, `+`, `-`).
pub(crate) const MAX_PREFIX_RUN: usize = 64;

/// Most `?` (conditional expressions nest without brackets).
pub(crate) const MAX_CONDITIONALS: usize = 4096;

/// Most readings followed at once. Readings that differ only in their counts are merged first,
/// keeping the larger counts; past this, the script is refused.
const MAX_READINGS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum RegexPosition {
    Pattern,
    CharacterClass,
}

/// Where a reading is in the script.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Mode {
    Code,
    /// In a string that this quote closes.
    Str(u8),
    /// In a template's text: after its backtick, or after a substitution's closing `}`.
    Template,
    /// In a regular expression literal: in a class (`[...]`), and the groups open outside one.
    Regex {
        position: RegexPosition,
        groups: usize,
    },
    /// In a `//`, `<!--` or `-->` comment, to the end of the line.
    LineComment,
    /// In a `/* */` comment.
    BlockComment,
}

/// One way of reading the script, and what it has counted so far.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Reading {
    mode: Mode,
    /// Bytes to pass over: the rest of a two-byte token, or what a backslash escapes.
    skip: usize,
    /// For each open template substitution, the braces open inside it, so the `}` that closes
    /// the substitution is told from one that closes a block.
    substitutions: Vec<usize>,
    depth: usize,
    prefix: usize,
    conditionals: usize,
}

impl Reading {
    fn in_code() -> Self {
        Self { mode: Mode::Code, skip: 0, substitutions: Vec::new(), depth: 0, prefix: 0, conditionals: 0 }
    }

    fn over_limit(&self) -> bool {
        !(self.depth <= MAX_BRACKET_DEPTH && self.prefix <= MAX_PREFIX_RUN && self.conditionals <= MAX_CONDITIONALS)
    }

    fn include_counts(&mut self, other: &Self) {
        self.depth = self.depth.max(other.depth);
        self.prefix = self.prefix.max(other.prefix);
        self.conditionals = self.conditionals.max(other.conditionals);
    }

    fn advance(&mut self, bytes: &[u8], offset: usize, forks: &mut Vec<Self>) -> bool {
        if self.skip != 0 {
            self.skip -= 1;
            return true;
        }
        let input = &bytes[offset..];
        let c = input[0];
        let tail = &input[1..];
        match self.mode {
            Mode::Code => self.punctuation(input, forks),
            Mode::Str(delimiter) => {
                if c == delimiter {
                    self.mode = Mode::Code;
                    self.prefix = 0;
                } else if c == b'\\' {
                    self.skip = newline_bytes(tail).max(1);
                } else if matches!(c, b'\r' | b'\n') {
                    return false;
                }
            }
            Mode::Template => match input {
                [b'`', ..] => {
                    self.mode = Mode::Code;
                    self.prefix = 0;
                }
                [b'\\', ..] => self.skip = 1,
                [b'$', b'{', ..] => {
                    self.mode = Mode::Code;
                    self.substitutions.push(0);
                    self.depth += 1;
                    self.prefix = 0;
                    self.skip = 1;
                }
                _ => {}
            },
            Mode::LineComment => {
                let n = newline_bytes(input);
                if n != 0 {
                    self.mode = Mode::Code;
                    self.skip = n - 1;
                }
            }
            Mode::BlockComment if input.starts_with(b"*/") => {
                self.mode = Mode::Code;
                self.skip = 1;
            }
            Mode::BlockComment => {}
            Mode::Regex { mut position, mut groups } => {
                if newline_bytes(input) != 0 || c == b'\\' && newline_bytes(tail) != 0 {
                    return false;
                }
                if c == b'/' && position == RegexPosition::Pattern {
                    if groups != 0 {
                        return false;
                    }
                    self.mode = Mode::Code;
                    self.prefix = 0;
                } else {
                    match c {
                        b'\\' => self.skip = 1,
                        b'[' => position = RegexPosition::CharacterClass,
                        b']' => position = RegexPosition::Pattern,
                        b'(' if position == RegexPosition::Pattern => groups += 1,
                        b')' if position == RegexPosition::Pattern => {
                            let Some(open) = groups.checked_sub(1) else {
                                return false;
                            };
                            groups = open;
                        }
                        _ => {}
                    }
                    self.mode = Mode::Regex { position, groups };
                }
            }
        }
        true
    }

    fn punctuation(&mut self, input: &[u8], forks: &mut Vec<Self>) {
        let c = input[0];
        let branch = if input.starts_with(b"<!--") || input.starts_with(b"-->") {
            Some(Mode::LineComment)
        } else if c == b'/' && !input.starts_with(b"//") && !input.starts_with(b"/*") {
            Some(Mode::Regex { position: RegexPosition::Pattern, groups: 0 })
        } else {
            None
        };
        if let Some(mode) = branch {
            forks.push(Self { mode, ..self.clone() });
        }
        match input {
            [b'/', b'/', ..] => {
                self.mode = Mode::LineComment;
                return;
            }
            [b'/', b'*', ..] => {
                self.mode = Mode::BlockComment;
                self.skip = 1;
                return;
            }
            _ => {}
        }
        match c {
            b'!' | b'~' | b'+' | b'-' => {
                self.prefix += 1;
                return;
            }
            whitespace if whitespace.is_ascii_whitespace() || !whitespace.is_ascii() => return,
            b'\'' | b'"' => self.mode = Mode::Str(c),
            b'`' => self.mode = Mode::Template,
            b'(' | b'[' | b'{' => {
                self.depth += 1;
                if c == b'{'
                    && let Some(braces) = self.substitutions.last_mut()
                {
                    *braces += 1;
                }
            }
            b')' | b']' | b'}' => {
                self.depth = self.depth.saturating_sub(1);
                if c == b'}'
                    && let Some(braces) = self.substitutions.last_mut()
                {
                    if *braces == 0 {
                        self.substitutions.pop();
                        self.mode = Mode::Template;
                    } else {
                        *braces -= 1;
                    }
                }
            }
            b'?' => self.conditionals += 1,
            _ => {}
        }
        self.prefix = 0;
    }
}

fn newline_bytes(input: &[u8]) -> usize {
    match input {
        [b'\r', b'\n', ..] => 2,
        [b'\r' | b'\n', ..] => 1,
        [0xe2, 0x80, 0xa8 | 0xa9, ..] => 3,
        _ => 0,
    }
}

/// Whether any reading of `source` nests brackets deeper than [`MAX_BRACKET_DEPTH`], runs more
/// than [`MAX_PREFIX_RUN`] prefix operators together, or has more than [`MAX_CONDITIONALS`]
/// conditionals; or the script has more ambiguous readings than the scan follows.
pub(crate) fn too_deep(source: &str) -> bool {
    let b = source.as_bytes();
    // A leading `#!` is a hashbang comment: boa parses scripts and eval code from a goal that
    // allows one. Read as code it could only be a syntax error (`#` must start a private name).
    let first = if b.starts_with(b"#!") { Mode::LineComment } else { Mode::Code };
    let mut current = vec![Reading { mode: first, ..Reading::in_code() }];
    let mut work = Vec::new();
    let mut i = 0;
    while i < b.len() {
        // An uninterrupted identifier or decimal run cannot enter a literal or
        // modify delimiter depth. Batch it on the unambiguous code path.
        if let [state] = current.as_mut_slice()
            && state.mode == Mode::Code
            && state.skip == 0
            && b[i].is_ascii_alphanumeric()
        {
            state.prefix = 0;
            i += 1;
            while i < b.len() && b[i].is_ascii_alphanumeric() {
                i += 1;
            }
            continue;
        }
        let mut terminal: Option<Reading> = None;
        for mut state in current.drain(..) {
            if state.advance(b, i, &mut work) {
                work.push(state);
            } else {
                terminal = Some(match terminal {
                    Some(mut prior) => {
                        prior.include_counts(&state);
                        prior
                    }
                    None => state,
                });
            }
        }
        if work.is_empty() {
            let mut reset = terminal.unwrap_or_else(Reading::in_code);
            reset.mode = Mode::Code;
            reset.skip = 0;
            work.push(reset);
        }
        if work.iter().any(Reading::over_limit) || (work.len() > 1 && !settle(&mut work)) {
            return true;
        }
        std::mem::swap(&mut current, &mut work);
        i += 1;
    }
    false
}

/// Collapse equal readings first, and only coalesce counters if the exact set is too large.
fn settle(readings: &mut Vec<Reading>) -> bool {
    readings.sort_unstable();
    readings.dedup();
    if readings.len() <= MAX_READINGS {
        return true;
    }
    let mut kept = 0;
    for next in 1..readings.len() {
        let (head, tail) = readings.split_at_mut(next);
        let (prior, candidate) = (&mut head[kept], &mut tail[0]);
        if prior.mode == candidate.mode && prior.skip == candidate.skip && prior.substitutions == candidate.substitutions {
            prior.include_counts(candidate);
        } else {
            kept += 1;
            if kept >= MAX_READINGS {
                return false;
            }
            readings.swap(kept, next);
        }
    }
    readings.truncate(kept + 1);
    true
}
