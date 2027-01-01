//! Check right-associative expressions before passing a document script to Boa.
use super::{MAX_ARROW_FUNCTIONS, MAX_BRACKET_DEPTH, MAX_CONDITIONALS, MAX_PREFIX_RUN, MAX_RIGHT_ASSOCIATIVE_OPERATORS, MAX_SCRIPT_BYTES};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Expression,
    Block,
    ControlHead,
    TemplateInterpolation,
}

#[derive(Clone, Copy, Default)]
struct Frame {
    inherited: [usize; 4],
    scope: Scope,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMode {
    Code,
    TemplateText,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expectation {
    Expression,
    Block,
    ControlHead,
}

#[derive(Clone, Copy, PartialEq)]
enum Position {
    Operand,
    Value,
    Member,
}

struct Scanner<'a> {
    input: &'a [u8],
    stack: [Frame; MAX_BRACKET_DEPTH + 1],
    level: usize,
    chains: [usize; 4],
    prefix: usize,
    position: Position,
    mode: InputMode,
    newline: bool,
    expect: Expectation,
}

impl Scanner<'_> {
    fn take(&mut self) -> Option<u8> {
        let (&head, tail) = self.input.split_first()?;
        self.input = tail;
        Some(head)
    }
    fn consume(&mut self, prefix: &[u8]) -> bool {
        if let Some(tail) = self.input.strip_prefix(prefix) {
            self.input = tail;
            true
        } else {
            false
        }
    }
    fn position(&mut self, p: Position) {
        self.position = p;
        self.prefix = 0;
        self.expect = Expectation::Expression;
    }
    fn charge(&mut self, kind: usize) -> bool {
        const LIMITS: [usize; 4] = [MAX_RIGHT_ASSOCIATIVE_OPERATORS, MAX_RIGHT_ASSOCIATIVE_OPERATORS, MAX_ARROW_FUNCTIONS, MAX_CONDITIONALS];
        self.chains[kind] += 1;
        self.chains[kind] <= LIMITS[kind]
    }
    fn enter(&mut self, c: u8, interpolation: bool) -> bool {
        if self.level == MAX_BRACKET_DEPTH {
            return false;
        }
        self.level += 1;
        let scope = if interpolation {
            Scope::TemplateInterpolation
        } else {
            match c {
                b'{' if self.expect == Expectation::Block || self.position != Position::Operand => Scope::Block,
                b'(' if self.expect == Expectation::ControlHead => Scope::ControlHead,
                _ => Scope::Expression,
            }
        };
        self.stack[self.level] = Frame { inherited: self.chains, scope };
        self.position(Position::Operand);
        if scope == Scope::Block {
            self.expect = Expectation::Block;
        }
        true
    }
    fn leave(&mut self, c: u8) {
        let frame = self.stack[self.level];
        self.level = self.level.saturating_sub(1);
        self.chains = frame.inherited;
        self.mode = if c == b'}' && frame.scope == Scope::TemplateInterpolation { InputMode::TemplateText } else { InputMode::Code };
        if c == b')' && frame.scope == Scope::ControlHead {
            self.position(Position::Operand);
            self.expect = Expectation::Block;
        } else {
            self.position(Position::Value);
        }
    }
    fn separator(&mut self) {
        self.chains = self.stack[self.level].inherited;
        self.position(Position::Operand);
        self.expect = Expectation::Block;
    }
    fn word(&mut self, start: &[u8]) -> bool {
        let extra = self.input.iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$')).count();
        self.input = &self.input[extra..];
        let word = &start[..1 + extra];
        let binary = matches!(word, b"in" | b"instanceof");
        if self.newline && self.position == Position::Value && (self.level == 0 || self.stack[self.level].scope == Scope::Block) && !binary {
            self.separator();
        }
        self.newline = false;
        let member = self.position == Position::Member;
        let prefix = !member && matches!(word, b"void" | b"typeof" | b"delete" | b"new");
        let old = self.prefix;
        self.position(
            if !member
                && (binary || prefix || matches!(word, b"return" | b"throw" | b"case" | b"yield" | b"await" | b"else" | b"do" | b"try" | b"finally"))
            {
                Position::Operand
            } else {
                Position::Value
            },
        );
        if !member {
            self.expect = match word {
                b"else" | b"do" | b"try" | b"finally" => Expectation::Block,
                b"if" | b"while" | b"for" | b"with" | b"switch" | b"catch" => Expectation::ControlHead,
                _ => Expectation::Expression,
            };
        }
        if prefix {
            self.prefix = old + 1;
        }
        self.prefix <= MAX_PREFIX_RUN
    }
    fn literal(&mut self, delimiter: u8) {
        let regex = delimiter == b'/';
        let mut class = false;
        while let Some(c) = self.take() {
            if c == b'\\' {
                self.take();
                continue;
            }
            if c == b'\n' || (regex && c == b'\r') || (c == delimiter && !class) {
                break;
            }
            if regex {
                match c {
                    b'[' => class = true,
                    b']' => class = false,
                    _ => {}
                }
            }
        }
        if regex {
            let flags = self.input.iter().take_while(|b| b.is_ascii_alphabetic()).count();
            self.input = &self.input[flags..];
        }
        self.position(Position::Value);
    }
    fn operator(&mut self, c: u8) -> bool {
        self.position(Position::Operand);
        match c {
            b'=' if self.consume(b">") => {
                self.expect = Expectation::Block;
                self.charge(2)
            }
            b'=' if self.consume(b"=") => {
                self.consume(b"=");
                true
            }
            b'=' => self.charge(0),
            b'!' => {
                self.consume(b"=");
                self.consume(b"=");
                true
            }
            b'<' | b'>' => {
                let shift = self.consume(&[c]);
                if shift && c == b'>' {
                    self.consume(b">");
                }
                let assignment = self.consume(b"=");
                !shift || !assignment || self.charge(0)
            }
            b'*' if self.consume(b"*") => {
                let kind = usize::from(!self.consume(b"="));
                self.charge(kind)
            }
            b'?' if self.consume(b"?") => !self.consume(b"=") || self.charge(0),
            b'?' if self.consume(b".") => {
                self.position(Position::Member);
                true
            }
            b'?' => self.charge(3),
            _ => true,
        }
    }
    fn run(&mut self) -> bool {
        while let Some((&c, tail)) = self.input.split_first() {
            let start = self.input;
            self.input = tail;
            if self.mode == InputMode::TemplateText {
                match c {
                    b'\\' => {
                        self.take();
                    }
                    b'`' => {
                        self.mode = InputMode::Code;
                        self.position(Position::Value);
                    }
                    b'$' if self.consume(b"{") => {
                        self.mode = InputMode::Code;
                        if !self.enter(b'{', true) {
                            return false;
                        }
                    }
                    _ => {}
                }
                continue;
            }
            if c.is_ascii_whitespace() {
                self.newline |= matches!(c, b'\r' | b'\n');
                continue;
            }
            if c == b'/' && self.consume(b"/") {
                let end = self.input.iter().position(|&b| b == b'\n' || b == b'\r').unwrap_or(self.input.len());
                self.input = &self.input[end..];
                continue;
            }
            if c == b'/' && self.consume(b"*") {
                let end = self.input.windows(2).position(|s| s == b"*/").unwrap_or(self.input.len());
                self.newline |= self.input[..end].iter().any(|c| matches!(c, b'\r' | b'\n'));
                self.input = self.input.get(end + 2..).unwrap_or_default();
                continue;
            }
            if c.is_ascii_alphabetic() || matches!(c, b'_' | b'$') {
                if !self.word(start) {
                    return false;
                }
                continue;
            }
            self.newline = false;
            match c {
                b'`' => {
                    self.mode = InputMode::TemplateText;
                    self.prefix = 0;
                    if self.position == Position::Member {
                        self.position = Position::Value;
                    }
                }
                b'"' | b'\'' => self.literal(c),
                b'/' if self.position == Position::Operand => self.literal(c),
                b'(' | b'[' | b'{' => {
                    if !self.enter(c, false) {
                        return false;
                    }
                }
                b')' | b']' | b'}' => self.leave(c),
                b';' | b',' => self.separator(),
                b'!' if self.input.starts_with(b"=") => {
                    self.operator(c);
                }
                b'+' | b'-' if self.position != Position::Operand && self.consume(&[c]) => self.position(Position::Value),
                b'!' | b'~' | b'+' | b'-' => {
                    self.position = Position::Operand;
                    self.prefix += 1;
                    if self.prefix > MAX_PREFIX_RUN {
                        return false;
                    }
                }
                b'=' | b'<' | b'>' | b'*' | b'?' => {
                    if !self.operator(c) {
                        return false;
                    }
                }
                b'.' => self.position(Position::Member),
                b'/' | b'%' | b'&' | b'|' | b'^' | b':' => self.position(Position::Operand),
                _ => self.position(Position::Value),
            }
        }
        true
    }
}

pub(super) fn refuse(source: &str) -> Option<String> {
    if source.len() > MAX_SCRIPT_BYTES {
        return Some(format!("the script is too long ({} KiB; the limit is {} KiB)", source.len() / 1024, MAX_SCRIPT_BYTES / 1024));
    }
    let mut scanner = Scanner {
        input: source.as_bytes(),
        stack: [Frame::default(); MAX_BRACKET_DEPTH + 1],
        level: 0,
        chains: [0; 4],
        prefix: 0,
        position: Position::Operand,
        mode: InputMode::Code,
        newline: false,
        expect: Expectation::Block,
    };
    (!scanner.run()).then(|| "the script is nested too deeply to run safely".to_string())
}
