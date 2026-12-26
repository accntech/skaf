//! Text-mode equation exchange. Keep spaces and source spelling when passing
//! math through an editor. Only recognized math commands can enter TeX output.
use skaf_docs_model::math_symbols;
use std::{collections::HashMap, sync::LazyLock};

const MAX_GROUPS: usize = 32;
struct Vocabulary {
    glyph: HashMap<&'static str, char>,
    spelling: HashMap<char, &'static str>,
}
static TEX: LazyLock<Vocabulary> = LazyLock::new(|| {
    let mut glyph = HashMap::new();
    let mut spelling = HashMap::new();
    // The editor recognizes additional UnicodeMath input. Restrict executable TeX
    // names to ordinary math symbols supported by the text exchange format.
    for name in concat!(
        "alpha beta chi delta epsilon eta gamma iota kappa lambda mu nu omega phi pi psi rho sigma tau theta upsilon xi zeta ",
        "varepsilon varphi varpi varrho varsigma vartheta Delta Gamma Lambda Omega Phi Pi Psi Sigma Theta Upsilon Xi ",
        "angle approx ast bigcap bigcup bullet cap cdots circ cong coprod cup ddots div ell emptyset equiv exists forall geq gg ",
        "iiint iint Im in infty int lceil ldots leq lfloor ll mapsto mp nabla neg neq ni notin oint oplus otimes parallel ",
        "partial perp pm prime prod propto rceil Re rfloor setminus sim simeq subset subseteq sum supset supseteq times top ",
        "vee vdots wedge aleph downarrow Leftarrow leftarrow Leftrightarrow leftrightarrow Rightarrow uparrow langle rangle cdot hbar to"
    )
    .split_ascii_whitespace()
    {
        let value = match name {
            "hbar" => 'ℏ',
            "cdot" => '⋅',
            "to" => '→',
            "bullet" => '•',
            "perp" => '⊥',
            "top" => '⊤',
            "phi" => 'ϕ',
            "varphi" => 'φ',
            "epsilon" => 'ϵ',
            "varepsilon" => 'ε',
            _ => match math_symbols::symbol(name) {
                Some(ch) => ch,
                None => continue,
            },
        };
        glyph.insert(name, value);
        spelling.insert(value, name);
    }
    for (alias, canonical) in [
        ("le", "leq"),
        ("ge", "geq"),
        ("ne", "neq"),
        ("rightarrow", "to"),
        ("gets", "leftarrow"),
        ("land", "wedge"),
        ("lor", "vee"),
        ("lnot", "neg"),
        ("dots", "ldots"),
        ("dotsc", "ldots"),
        ("dotsb", "cdots"),
        ("varnothing", "emptyset"),
        ("implies", "Rightarrow"),
        ("iff", "Leftrightarrow"),
        ("bot", "perp"),
        ("hslash", "hbar"),
    ] {
        if let Some(&ch) = glyph.get(canonical) {
            glyph.insert(alias, ch);
        }
    }
    for (name, value) in [
        ("degree", '°'),
        ("colon", ':'),
        ("lbrace", '{'),
        ("rbrace", '}'),
        ("vert", '|'),
        ("mid", '|'),
        ("lvert", '|'),
        ("rvert", '|'),
        ("Vert", '‖'),
    ] {
        glyph.insert(name, value);
    }
    spelling.insert('°', "circ");
    spelling.insert('·', "cdot");
    Vocabulary { glyph, spelling }
});

fn function(name: &str) -> bool {
    matches!(
        name,
        "arg"
            | "cos"
            | "sin"
            | "tan"
            | "sec"
            | "csc"
            | "cot"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "cosh"
            | "sinh"
            | "tanh"
            | "coth"
            | "log"
            | "ln"
            | "lg"
            | "exp"
            | "sup"
            | "inf"
            | "lim"
            | "liminf"
            | "limsup"
            | "min"
            | "max"
            | "dim"
            | "deg"
            | "det"
            | "gcd"
            | "Pr"
            | "hom"
            | "ker"
    )
}

fn allowed(name: &str) -> bool {
    function(name)
        || TEX.glyph.contains_key(name)
        || matches!(
            name,
            "mathbf"
                | "boldsymbol"
                | "mathrm"
                | "mathit"
                | "mathtt"
                | "mathsf"
                | "mathcal"
                | "mathbb"
                | "mathfrak"
                | "left"
                | "right"
                | "quad"
                | "qquad"
                | "displaystyle"
                | "textstyle"
                | "limits"
                | "nolimits"
                | "not"
        )
}

/// Index matching delimiters by the opening character's index.
pub fn closers(input: &[char], open: char, close: char) -> Vec<Option<usize>> {
    let mut result = vec![None; input.len()];
    let mut pending = Vec::new();
    for (at, &ch) in input.iter().enumerate() {
        if ch == open {
            pending.push(at);
        } else if ch == close
            && let Some(start) = pending.pop()
        {
            result[start] = Some(at);
        }
    }
    result
}

pub fn balanced(chars: &[char], indices: &[Option<usize>], start: usize) -> Option<(String, usize)> {
    let stop = *indices.get(start)?.as_ref()?;
    let inner = chars.get(start.checked_add(1)?..stop)?;
    Some((inner.iter().collect(), stop.checked_add(1)?))
}

struct Linear {
    chars: Vec<char>,
    close: Vec<usize>,
}
#[derive(Default)]
struct Output {
    buf: String,
    // True if appending a letter would extend a TeX control word.
    word: bool,
}
impl Output {
    fn text(&mut self, s: &str) {
        self.buf.push_str(s);
        self.word = false;
    }
    fn control(&mut self, s: &str) {
        self.buf.push('\\');
        self.buf.push_str(s);
        self.word = true;
    }
    fn literal(&mut self, ch: char) {
        if ch.is_ascii_alphabetic() && self.word {
            self.buf.push(' ');
        }
        if ch == '^' && self.buf.ends_with('^') {
            self.buf.push_str("{}");
        }
        self.buf.push(ch);
        self.word = false;
    }
}

impl Linear {
    fn new(s: &str) -> Self {
        let chars: Vec<_> = s.chars().collect();
        let mut close = vec![usize::MAX; chars.len()];
        let (mut round, mut invisible) = (Vec::new(), Vec::new());
        for (at, &ch) in chars.iter().enumerate() {
            let start = match ch {
                '(' => {
                    round.push(at);
                    None
                }
                '〖' => {
                    invisible.push(at);
                    None
                }
                ')' => round.pop(),
                '〗' => invisible.pop(),
                _ => None,
            };
            if let Some(start) = start {
                close[start] = at;
            }
        }
        Self { chars, close }
    }
    fn closing(&self, at: usize, end: usize, marker: char) -> Option<usize> {
        (at < end && self.chars[at] == marker && self.close[at] < end).then(|| self.close[at])
    }

    fn write(&self, mut at: usize, end: usize, depth: usize, out: &mut Output) {
        let mark = out.buf.len();
        if depth > MAX_GROUPS {
            for &ch in &self.chars[at..end] {
                if !ch.is_control() && !matches!(ch, '{' | '}' | '\\' | '$' | '%' | '#' | '&' | '〖' | '〗') && !(ch == '^' && out.buf.ends_with('^'))
                {
                    out.literal(ch);
                }
            }
            return;
        }
        while at < end {
            let ch = self.chars[at];
            if let Some(numer) = self.closing(at, end, '(')
                && self.chars.get(numer + 1) == Some(&'/')
                && let Some(denom) = self.closing(numer + 2, end, '(')
            {
                out.text("\\frac{");
                self.write(at + 1, numer, depth + 1, out);
                out.text("}{");
                self.write(numer + 3, denom, depth + 1, out);
                out.text("}");
                at = denom + 1;
                continue;
            }
            at += 1;
            match ch {
                '√' => {
                    if let Some(stop) = self.closing(at, end, '(') {
                        if let Some(relative) = self.chars[at + 1..stop].iter().position(|&x| x == '&') {
                            let separator = at + 1 + relative;
                            out.text("\\sqrt[");
                            self.write(at + 1, separator, depth + 1, out);
                            out.text("]{");
                            self.write(separator + 1, stop, depth + 1, out);
                        } else {
                            out.text("\\sqrt{");
                            self.write(at + 1, stop, depth + 1, out);
                        }
                        out.text("}");
                        at = stop + 1;
                    } else {
                        out.text("\\surd ");
                    }
                }
                '^' | '_' => {
                    out.literal(ch);
                    if let Some(stop) = self.closing(at, end, '(') {
                        out.text("{");
                        self.write(at + 1, stop, depth + 1, out);
                        out.text("}");
                        at = stop + 1;
                    }
                }
                '〖' => {
                    if let Some(stop) = self.closing(at - 1, end, '〖') {
                        out.text("{");
                        self.write(at, stop, depth + 1, out);
                        out.text("}");
                        at = stop + 1;
                    }
                }
                '〗' => {}
                '\\' => {
                    let start = at;
                    while at < end && self.chars[at].is_ascii_alphabetic() {
                        at += 1;
                    }
                    let name: String = self.chars[start..at].iter().collect();
                    if allowed(&name) {
                        out.control(&name);
                    } else {
                        out.text("\\backslash ");
                        out.text(&name);
                    }
                }
                '#' | '$' | '%' | '&' | '{' | '}' => {
                    out.literal('\\');
                    out.literal(ch);
                }
                '~' => out.text("\\sim "),
                _ if ch.is_control() => {}
                _ if let Some(name) = TEX.spelling.get(&ch) => out.control(name),
                _ => out.literal(ch),
            }
        }
        // A nested group may start or finish with ignored delimiters or controls.
        // Trim the generated group before writing the following TeX delimiter.
        let chunk = &out.buf[mark..];
        let leading = chunk.len() - chunk.trim_start().len();
        let trailing_end = chunk.trim_end().len();
        if trailing_end == 0 {
            out.buf.truncate(mark);
        } else {
            out.buf.truncate(mark + trailing_end);
            out.buf.drain(mark..mark + leading);
        }
    }
}

/// Convert linear math to safe TeX math, retaining ordinary interior whitespace.
pub fn linear_to_latex(s: &str) -> String {
    // Ordinary ASCII equations need no delimiter index or symbol lookups.
    if s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'(' | b')' | b'+' | b'-' | b'.' | b'=' | b'<' | b'>')) {
        return s.trim().to_owned();
    }
    let linear = Linear::new(s);
    let mut out = Output { buf: String::with_capacity(s.len()), word: false };
    linear.write(0, linear.chars.len(), 0, &mut out);
    out.buf.truncate(out.buf.trim_end().len());
    out.buf
}

#[derive(Clone, Copy)]
enum Token<'a> {
    Character(char),
    Command(&'a str),
}

#[derive(Clone, Copy)]
struct Input<'a>(&'a str);
impl<'a> Input<'a> {
    fn pop(&mut self) -> Option<Token<'a>> {
        loop {
            let ch = self.0.chars().next()?;
            self.0 = &self.0[ch.len_utf8()..];
            match ch {
                '%' => {
                    self.0 = self.0.find('\n').map_or("", |i| &self.0[i..]);
                }
                '\\' => {
                    let first = self.0.chars().next()?;
                    let len = if first.is_ascii_alphabetic() { self.0.bytes().take_while(u8::is_ascii_alphabetic).count() } else { first.len_utf8() };
                    let (name, tail) = self.0.split_at(len);
                    self.0 = tail;
                    return Some(Token::Command(name));
                }
                _ => return Some(Token::Character(if ch.is_whitespace() { ' ' } else { ch })),
            }
        }
    }

    fn consume(&mut self, expected: char) -> bool {
        let mut candidate = *self;
        if matches!(candidate.pop(),Some(Token::Character(ch)) if expected==ch) {
            *self = candidate;
            true
        } else {
            false
        }
    }
    fn arg(&mut self, depth: usize) -> String {
        while self.consume(' ') {}
        if self.consume('{') {
            return self.group(depth + 1, false);
        }
        let mut next = *self;
        let mut result = String::new();
        if let Some(token) = next.pop()
            && !matches!(token, Token::Character('}'))
        {
            Self("").emit(token, depth + 1, &mut result);
            *self = next;
        }
        result
    }

    fn group(&mut self, depth: usize, optional: bool) -> String {
        let mut out = String::new();
        loop {
            let mut next = *self;
            let Some(tok) = next.pop() else { break };
            // An unmatched brace ends an optional argument too, but belongs
            // to the enclosing brace group.
            if optional && matches!(tok, Token::Character('}')) {
                break;
            }
            *self = next;
            match tok {
                Token::Character(']') if optional => break,
                Token::Character('}') => break,
                _ => self.emit(tok, depth, &mut out),
            }
        }
        out
    }
    fn emit(&mut self, tok: Token<'a>, depth: usize, out: &mut String) {
        match tok {
            Token::Command(name) if depth < MAX_GROUPS => self.command(name, depth, out),
            Token::Command(_) => {}
            Token::Character('{') if depth < MAX_GROUPS => out.push_str(&self.group(depth + 1, false)),
            Token::Character('{') => {}
            Token::Character(ch @ ('^' | '_')) => {
                out.push(ch);
                let expr = if depth < MAX_GROUPS { self.arg(depth) } else { String::new() };
                part(out, &expr);
            }
            Token::Character('~' | '&') => out.push(' '),
            Token::Character(ch) => out.push(ch),
        }
    }
    fn command(&mut self, name: &str, depth: usize, out: &mut String) {
        match name {
            "frac" | "dfrac" | "cfrac" | "tfrac" => {
                part(out, &self.arg(depth));
                out.push('/');
                part(out, &self.arg(depth));
            }
            "binom" | "dbinom" | "tbinom" => {
                out.push('(');
                out.push_str(&self.arg(depth));
                out.push('¦');
                out.push_str(&self.arg(depth));
                out.push(')');
            }
            "sqrt" => {
                out.push_str("√(");
                if self.consume('[') {
                    out.push_str(&self.group(depth + 1, true));
                    out.push('&');
                }
                out.push_str(&self.arg(depth));
                out.push(')');
            }
            "left" | "right" | "middle" => {
                self.consume('.');
            }
            n if delimiter_size(n) => {
                self.consume('.');
            }
            "mathbf" | "text" | "mathrm" | "operatorname" | "textit" | "textbf" | "textrm" | "mathit" | "mathsf" | "mathtt" | "mathcal"
            | "mathbb" | "mathfrak" | "boldsymbol" | "bm" | "pmb" | "mbox" | "hbox" => out.push_str(&self.arg(depth)),
            "displaystyle" | "textstyle" | "scriptstyle" => {
                if self.consume('{') {
                    out.push_str(&self.group(depth + 1, false));
                }
            }
            "overline" | "bar" => {
                part(out, &self.arg(depth));
                out.push('¯');
            }
            n if accent(n).is_some() => {
                out.push_str(&self.arg(depth));
                if let Some(ch) = accent(n) {
                    out.push(ch);
                }
            }
            "bmod" => out.push_str(" mod "),
            "pmod" => {
                out.push_str(" (mod ");
                out.push_str(&self.arg(depth));
                out.push(')');
            }
            "end" | "begin" | "label" | "tag" => {
                self.arg(depth);
                if name == "begin" && self.consume('[') {
                    self.group(depth + 1, true);
                }
            }
            "," | ";" | ":" | "quad" | "qquad" | " " | "thinspace" | "enspace" | "\\" | "cr" => out.push(' '),
            "!" | "nolimits" | "limits" | "nonumber" | "notag" => {}
            "{" | "}" | "%" | "#" | "&" | "$" | "_" => out.push_str(name),
            n if function(n) => {
                out.push_str(n);
                out.push(' ');
            }
            n if let Some(ch) = TEX.glyph.get(n) => out.push(*ch),
            _ => {
                out.push('\\');
                out.push_str(name);
                out.push(' ');
            }
        }
    }
}

fn delimiter_size(name: &str) -> bool {
    let stem = name.strip_suffix(['l', 'r', 'm']).unwrap_or(name);
    matches!(stem, "big" | "Big" | "bigg" | "Bigg")
}

fn accent(name: &str) -> Option<char> {
    Some(match name {
        "hat" | "widehat" => '\u{302}',
        "tilde" | "widetilde" => '\u{303}',
        "vec" => '\u{20d7}',
        "dot" => '\u{307}',
        "ddot" => '\u{308}',
        "acute" => '\u{301}',
        "grave" => '\u{300}',
        "breve" => '\u{306}',
        "check" => '\u{30c}',
        _ => return None,
    })
}

fn part(out: &mut String, value: &str) {
    let value = value.trim();
    let simple = value.chars().count() == 1 || (!value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()));
    if !simple {
        out.push('(');
    }
    out.push_str(value);
    if !simple {
        out.push(')');
    }
}

/// Convert TeX math to linear text, treating TeX spacing and comments as input syntax.
pub fn latex_to_linear(source: &str) -> String {
    let parsed = Input(source).group(0, false);
    let mut output = String::with_capacity(parsed.len());
    for word in parsed.split_whitespace() {
        if !output.is_empty() {
            output.push(' ');
        }
        output.push_str(word);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retains_delimiters_spacing_and_nested_operands() {
        for (src, want) in [
            (" α  +  β ", r"\alpha  +  \beta"),
            ("((a)/(b))/(√(3&n))", r"\frac{\frac{a}{b}}{\sqrt[3]{n}}"),
            ("x_(i+1)", r"x_{i+1}"),
            ("∈〗put", r"\in put"),
            ("〖q+r〗", "{q+r}"),
        ] {
            assert_eq!(linear_to_latex(src), want);
        }
        for (src, want) in [
            (r"\tfrac{x+y}{\sqrt{k}}", "(x+y)/(√(k))"),
            (r"\biggl[  x \, y \biggr]", "[ x y ]"),
            (r"\binom{4}{k}\enspace\widehat{u}", "(4¦k) û"),
            ("z% ignored\n^3", "z ^3"),
        ] {
            assert_eq!(latex_to_linear(src), want);
        }
    }
    #[test]
    fn supplied_text_cannot_extend_a_tex_command() {
        for attack in [r"\in〗put", r"\in〗〗put", "∈\0put", r"\input"] {
            assert!(!linear_to_latex(attack).contains(r"\input"));
        }
        assert!(!linear_to_latex("^(^^^^ab)").contains("^^"));
        assert_eq!(linear_to_latex(&"(".repeat(100_000)).len(), 100_000);
    }
    #[test]
    fn lookup_uses_scalar_offsets_and_rejects_invalid_indices() {
        let chars: Vec<_> = "δ((α)β)".chars().collect();
        let index = closers(&chars, '(', ')');
        assert_eq!(balanced(&chars, &index, 1), Some(("(α)β".into(), 7)));
        assert_eq!(balanced(&chars, &index, usize::MAX), None);
    }
}
