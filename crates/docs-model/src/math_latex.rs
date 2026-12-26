//! Read and write the editor's LaTeX equation format.
use crate::math::{
    Arg, ColJc, FracKind, LimLoc, MAX_DEPTH, MClass, MNode, MRun, MScr, MSty, ScriptKind, WRAP_DEPTH, any_too_deep, is_integral, is_nary_char,
    math_class, merge_runs, too_deep,
};
use crate::math_linear::{is_function, map_args};
use crate::math_symbols::{name_of, symbol};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item<'a> {
    Glyph(char),
    Control(&'a str),
    Brace(bool),
    Script(bool),
    Cell,
    Row,
}

#[derive(Clone)]
struct Reader<'a> {
    source: &'a str,
    input: std::iter::Peekable<std::iter::Take<std::str::CharIndices<'a>>>,
    // Zero is math mode. Other values count groups since the text command.
    text: usize,
    start_text: bool,
    spaced: bool,
}

impl<'a> Reader<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, input: source.char_indices().take(20_000).peekable(), text: 0, start_text: false, spaced: false }
    }
}

impl<'a> Iterator for Reader<'a> {
    type Item = Item<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (index, c) = self.input.next()?;
            if matches!(c, ' ' | '\t' | '\r' | '\n') {
                if self.text > 0 && !std::mem::replace(&mut self.spaced, true) {
                    return Some(Item::Glyph(' '));
                }
                continue;
            }
            let begins_text = std::mem::take(&mut self.start_text);
            let token = match c {
                '{' | '}' => {
                    if c == '{' && (begins_text || self.text > 0) {
                        self.text += 1;
                    } else if c == '}' {
                        self.text = self.text.saturating_sub(1);
                    }
                    Item::Brace(c == '{')
                }
                '\\' => {
                    let (start, first) = self.input.next()?;
                    if first == '\\' {
                        Item::Row
                    } else {
                        let mut end = start + first.len_utf8();
                        if first.is_ascii_alphabetic() {
                            for (at, _) in std::iter::from_fn(|| self.input.next_if(|p| p.1.is_ascii_alphabetic())) {
                                end = at + 1;
                            }
                        }
                        let name = &self.source[index + 1..end];
                        self.start_text = self.text == 0 && text_style(name).is_some();
                        Item::Control(name)
                    }
                }
                '^' | '_' => Item::Script(c == '^'),
                '&' => Item::Cell,
                '~' => Item::Glyph('\u{a0}'),
                c => Item::Glyph(c),
            };
            self.spaced = token == Item::Glyph(' ');
            return Some(token);
        }
    }
}

fn text_style(name: &str) -> Option<MSty> {
    match name {
        "text" | "textrm" | "mbox" | "textnormal" => Some(MSty::Plain),
        "textbf" => Some(MSty::Bold),
        "textit" => Some(MSty::Italic),
        _ => None,
    }
}

fn alphabet(name: &str) -> Option<(Option<MSty>, MScr)> {
    Some(match name {
        "mathrm" | "rm" => (Some(MSty::Plain), MScr::Roman),
        "mathbf" | "bf" => (Some(MSty::Bold), MScr::Roman),
        "mathit" => (Some(MSty::Italic), MScr::Roman),
        "boldsymbol" | "bm" => (Some(MSty::BoldItalic), MScr::Roman),
        "mathbb" => (None, MScr::DoubleStruck),
        "mathcal" | "mathscr" => (None, MScr::Script),
        "mathfrak" => (None, MScr::Fraktur),
        "mathsf" => (None, MScr::SansSerif),
        "mathtt" => (None, MScr::Monospace),
        _ => return None,
    })
}

fn spacing(name: &str) -> Option<&'static str> {
    match name {
        "," | "thinspace" => Some("\u{2009}"),
        ":" | ">" | "medspace" => Some("\u{205f}"),
        ";" | "thickspace" => Some("\u{2005}"),
        "!" | "negthinspace" => Some(""),
        " " => Some(" "),
        "qquad" => Some("\u{2003}\u{2003}"),
        "|" => Some("‖"),
        _ => None,
    }
}

const BARS: [(&str, char, bool); 6] = [
    ("overbrace", '⏞', true),
    ("underbrace", '⏟', false),
    ("overparen", '⏜', true),
    ("underparen", '⏝', false),
    ("overbracket", '⎴', true),
    ("underbracket", '⎵', false),
];

const ACCENTS: [(&str, char); 15] = [
    ("hat", '\u{302}'),
    ("tilde", '\u{303}'),
    ("dot", '\u{307}'),
    ("ddot", '\u{308}'),
    ("dddot", '\u{20db}'),
    ("check", '\u{30c}'),
    ("breve", '\u{306}'),
    ("acute", '\u{301}'),
    ("grave", '\u{300}'),
    ("vec", '\u{20d7}'),
    ("bar", '\u{305}'),
    ("overleftarrow", '\u{20d6}'),
    ("overleftrightarrow", '\u{20e1}'),
    ("mathring", '\u{30a}'),
    ("overrightarrow", '\u{20d7}'),
];

fn accented(name: &str) -> Option<char> {
    let key = match name {
        "widehat" => "hat",
        "widetilde" => "tilde",
        other => other,
    };
    ACCENTS.iter().find_map(|&(word, value)| (word == key).then_some(value))
}

/// Parse LaTeX math into nodes. Unknown commands survive as literal text.
pub fn parse_latex(source: &str) -> Arg {
    let mut parser = Parser::new(Reader::new(source));
    let mut nodes = Arg::new();
    while parser.peek().is_some() {
        nodes.append(&mut parser.sequence(0));
        if parser.next() == Some(Item::Cell) {
            nodes.push(MNode::plain_text_node("&"));
        }
    }
    let nodes = merge_runs(nodes);
    if nodes.iter().any(|node| matches!(node, MNode::Run(r) if !r.nor && r.text.contains('#'))) {
        vec![MNode::EqArr { rows: vec![nodes] }]
    } else {
        nodes
    }
}

// Every parser owns its lexer position. An optional argument may parse a
// temporary bounded view without materializing the token stream.
struct Parser<'a> {
    input: std::iter::Peekable<Reader<'a>>,
    remaining: Option<usize>,
}

impl<'a> Parser<'a> {
    fn new(reader: Reader<'a>) -> Self {
        Self { input: reader.peekable(), remaining: None }
    }

    fn peek(&mut self) -> Option<Item<'a>> {
        (self.remaining != Some(0)).then(|| self.input.peek().copied()).flatten()
    }

    fn next(&mut self) -> Option<Item<'a>> {
        if let Some(left) = &mut self.remaining {
            *left = left.checked_sub(1)?;
        }
        self.input.next()
    }

    fn accept(&mut self, token: Item<'a>) -> bool {
        self.peek() == Some(token) && self.next().is_some()
    }

    fn sequence(&mut self, depth: usize) -> Arg {
        let mut nodes = Arg::new();
        if depth >= MAX_DEPTH {
            self.remaining = Some(0);
            return nodes;
        }
        while let Some(token) = self.peek() {
            match token {
                Item::Brace(false) | Item::Cell | Item::Row | Item::Control("right" | "middle" | "end") => break,
                Item::Script(upper) => {
                    self.next();
                    let script = self.argument(depth + 1);
                    if nodes.last().is_some_and(too_deep) {
                        nodes.extend(script);
                    } else {
                        let base = nodes.pop();
                        nodes.push(with_script(base, upper, script));
                    }
                }
                Item::Control(modifier @ ("limits" | "nolimits" | "displaystyle" | "textstyle")) => {
                    self.next();
                    if let Some(MNode::Nary { lim_loc, .. }) = nodes.last_mut() {
                        match modifier {
                            "limits" => *lim_loc = Some(LimLoc::UndOvr),
                            "nolimits" => *lim_loc = Some(LimLoc::SubSup),
                            _ => {}
                        }
                    }
                }
                _ => nodes.extend(self.primary(depth + 1)),
            }
        }
        take_operands(nodes, depth)
    }

    fn group(&mut self, depth: usize) -> Arg {
        let items = self.sequence(depth);
        self.accept(Item::Brace(false));
        items
    }

    fn argument(&mut self, depth: usize) -> Arg {
        if self.accept(Item::Brace(true)) { self.group(depth) } else { self.primary(depth) }
    }

    fn optional(&mut self, depth: usize) -> Option<Arg> {
        if !self.accept(Item::Glyph('[')) {
            return None;
        }
        let position = self.input.clone();
        let mut nesting = 0;
        let mut length = 0;
        while let Some(token) = self.next() {
            match token {
                Item::Glyph(']') if nesting == 0 => break,
                Item::Brace(left) => nesting += if left { 1 } else { -1 },
                _ => {}
            }
            length += 1;
        }
        let mut view = Self { input: position, remaining: Some(length) };
        Some(view.sequence(depth))
    }

    fn raw(&mut self) -> String {
        let mut text = String::new();
        if !self.accept(Item::Brace(true)) {
            if let Some(Item::Glyph(c)) = self.peek() {
                self.next();
                text.push(c);
            }
            return text;
        }
        let mut nesting = 1usize;
        let mut word = false;
        while let Some(token) = self.next() {
            let previous_word = std::mem::replace(&mut word, matches!(token, Item::Control(s) if s.bytes().all(|b| b.is_ascii_alphabetic())));
            match token {
                Item::Brace(true) if previous_word && self.accept(Item::Brace(false)) => {}
                Item::Brace(true) => {
                    nesting += 1;
                    text.push('{');
                }
                Item::Brace(false) => {
                    nesting -= 1;
                    if nesting == 0 {
                        break;
                    }
                    text.push('}');
                }
                Item::Control(s) => {
                    if let Some(c) = word.then(|| symbol(s)).flatten() {
                        text.push(c);
                    } else {
                        text.push_str(s);
                    }
                    if s == " " {
                        text.push(' ');
                    }
                }
                Item::Glyph(c) => text.push(c),
                Item::Cell => text.push('&'),
                Item::Row => text.push('\n'),
                Item::Script(upper) => text.push(if upper { '^' } else { '_' }),
            }
        }
        text
    }

    fn delimiter(&mut self) -> Option<char> {
        match self.next()? {
            Item::Glyph(c) if c != '.' => Some(c),
            Item::Control("{") => Some('{'),
            Item::Control("}") => Some('}'),
            Item::Control("|") => Some('‖'),
            Item::Control(name) => symbol(name),
            _ => None,
        }
    }

    fn primary(&mut self, depth: usize) -> Arg {
        if depth > MAX_DEPTH {
            self.remaining = Some(0);
            return Vec::new();
        }
        match self.next() {
            Some(Item::Brace(true)) => self.group(depth + 1),
            Some(Item::Control(name)) => self.command(name, depth + 1),
            Some(Item::Glyph(c)) => vec![MNode::plain_text_node(c.to_string())],
            _ => Vec::new(),
        }
    }

    fn command(&mut self, name: &str, depth: usize) -> Arg {
        if let Some(sty) = text_style(name) {
            return vec![MNode::Run(MRun { text: self.raw(), sty: Some(sty), nor: true, ..MRun::default() })];
        }
        if let Some((style, script)) = alphabet(name) {
            return apply_style(self.argument(depth), style, script);
        }
        if let Some(space) = spacing(name) {
            return if space.is_empty() { Vec::new() } else { vec![MNode::plain_text_node(space)] };
        }
        if let Some(chr) = accented(name) {
            return vec![MNode::Acc { chr, e: self.argument(depth) }];
        }
        if let Some((_, chr, top)) = BARS.iter().find(|spec| spec.0 == name).copied() {
            let bar = MNode::GroupChr { chr, top, e: self.argument(depth) };
            return if self.accept(Item::Script(top)) { vec![MNode::Lim { upper: top, e: vec![bar], lim: self.argument(depth) }] } else { vec![bar] };
        }
        if is_function(name) {
            let label = MNode::Run(MRun::plain(name));
            let function = match self.peek() {
                Some(Item::Script(upper)) => {
                    self.next();
                    let script = self.argument(depth);
                    let limits = matches!(name, "lim" | "liminf" | "limsup" | "max" | "min" | "sup" | "inf" | "det" | "gcd" | "Pr");
                    if limits && !upper { MNode::Lim { upper: false, e: vec![label], lim: script } } else { with_script(Some(label), upper, script) }
                }
                _ => label,
            };
            return self.application(function, depth);
        }
        let node = match name {
            "frac" | "dfrac" | "tfrac" | "cfrac" => self.fraction(FracKind::Bar, depth),
            "binom" | "dbinom" | "tbinom" => MNode::fence([Some('('), Some(')')], vec![vec![self.fraction(FracKind::NoBar, depth)]], None),
            "genfrac" => {
                let left = fence_glyph(&self.argument(depth));
                let right = fence_glyph(&self.argument(depth));
                let flat = zero_dimension(&self.argument(depth));
                self.argument(depth); // Display style is represented by the surrounding equation.
                let frac = self.fraction(if flat { FracKind::NoBar } else { FracKind::Bar }, depth);
                if left.is_none() && right.is_none() { frac } else { MNode::fence([left, right], vec![vec![frac]], None) }
            }
            "sqrt" => {
                let deg = self.optional(depth).unwrap_or_default();
                MNode::Rad { deg_hide: deg.is_empty(), deg, e: self.argument(depth) }
            }
            "left" => self.fenced(depth),
            "bigl" | "Bigl" | "biggl" | "Biggl" | "bigr" | "Bigr" | "biggr" | "Biggr" | "big" | "Big" | "bigg" | "Bigg" => {
                return self.delimiter().into_iter().map(|c| MNode::plain_text_node(c.to_string())).collect();
            }
            "begin" => return vec![self.grid(depth)],
            "operatorname" => {
                let star = self.accept(Item::Glyph('*'));
                let label = MNode::Run(MRun::plain(self.raw()));
                if star && self.accept(Item::Script(false)) {
                    MNode::Lim { upper: false, e: vec![label], lim: self.argument(depth) }
                } else {
                    return self.application(label, depth);
                }
            }
            "tag" => {
                let star = self.accept(Item::Glyph('*'));
                let text = self.raw();
                MNode::plain_text_node(if star { format!("#{text}") } else { format!("# ({text})") })
            }
            "overline" | "underline" => MNode::Bar { top: name == "overline", e: self.argument(depth) },
            "boxed" | "fbox" => MNode::BorderBox { hide: [false; 4], strike: [false; 4], e: self.argument(depth) },
            "phantom" => MNode::Phant { show: false, zero_wid: false, zero_asc: false, zero_desc: false, e: self.argument(depth) },
            "stackrel" | "overset" | "underset" => {
                let lim = self.argument(depth);
                MNode::Lim { upper: name != "underset", lim, e: self.argument(depth) }
            }
            "{" | "}" | "%" | "$" | "#" | "&" | "_" => MNode::Run(MRun { lit: name == "#", ..MRun::new(name) }),
            _ => match symbol(name) {
                Some(chr) if is_nary_char(chr) => {
                    MNode::Nary { chr, lim_loc: None, grow: false, sub_hide: true, sup_hide: true, sub: Vec::new(), sup: Vec::new(), e: Vec::new() }
                }
                Some(chr) => MNode::plain_text_node(chr.to_string()),
                None => MNode::plain_text_node(format!("\\{name}")),
            },
        };
        vec![node]
    }

    fn fraction(&mut self, kind: FracKind, depth: usize) -> MNode {
        let num = self.argument(depth);
        MNode::Frac { kind, num, den: self.argument(depth) }
    }

    fn fenced(&mut self, depth: usize) -> MNode {
        let beg = self.delimiter();
        let mut parts = Vec::new();
        let mut sep = None;
        let mut end = None;
        loop {
            parts.push(self.sequence(depth));
            match self.peek() {
                Some(Item::Control("middle")) => {
                    self.next();
                    sep = Some(self.delimiter().unwrap_or('|'));
                }
                Some(Item::Control(k)) => {
                    self.next();
                    if k == "right" {
                        end = self.delimiter();
                    }
                    break;
                }
                _ => break,
            }
        }
        MNode::fence([beg, end], parts, sep)
    }

    fn application(&mut self, label: MNode, depth: usize) -> Arg {
        let mut argument = self.primary(depth);
        while let Some(Item::Script(upper)) = self.peek() {
            self.next();
            let script = self.argument(depth);
            if any_too_deep(&argument) {
                argument.extend(script);
            } else {
                let base =
                    if argument.len() == 1 { argument.pop() } else { Some(MNode::fence([None, None], vec![std::mem::take(&mut argument)], None)) };
                argument.push(with_script(base, upper, script));
            }
        }
        let name = vec![label];
        if argument.is_empty() { name } else { vec![MNode::Func { name, e: argument }] }
    }

    fn grid(&mut self, depth: usize) -> MNode {
        let raw = self.raw();
        let env = raw.trim().trim_end_matches('*');
        let alignment = match env {
            "array" | "tabular" => {
                self.optional(depth);
                self.raw()
                    .bytes()
                    .filter_map(|c| match c.to_ascii_lowercase() {
                        b'l' => Some(ColJc::Left),
                        b'c' => Some(ColJc::Center),
                        b'r' => Some(ColJc::Right),
                        _ => None,
                    })
                    .collect()
            }
            "aligned" => {
                self.optional(depth);
                Vec::new()
            }
            _ => Vec::new(),
        };
        let mut rows = Vec::new();
        let mut row = Vec::new();
        loop {
            row.push(self.sequence(depth));
            match self.next() {
                Some(Item::Cell) => {}
                Some(Item::Row) => rows.push(std::mem::take(&mut row)),
                Some(Item::Control("end")) => {
                    self.raw();
                    break;
                }
                None => break,
                _ => {}
            }
        }
        if rows.is_empty() || row.iter().any(|cell| !cell.is_empty()) {
            rows.push(row);
        }
        let pair = match env {
            "pmatrix" => Some(('(', ')')),
            "bmatrix" => Some(('[', ']')),
            "Bmatrix" => Some(('{', '}')),
            "vmatrix" => Some(('|', '|')),
            "Vmatrix" => Some(('‖', '‖')),
            _ => None,
        };
        if pair.is_some() || matches!(env, "matrix" | "smallmatrix" | "array" | "tabular") {
            let matrix = MNode::Matrix { rows, col_jc: alignment };
            return match pair {
                Some((left, right)) => MNode::fence([Some(left), Some(right)], vec![vec![matrix]], None),
                None => matrix,
            };
        }
        let rows = rows
            .into_iter()
            .map(|cells| {
                merge_runs({
                    let mut aligned = Vec::new();
                    for (index, mut cell) in cells.into_iter().enumerate() {
                        if index > 0 {
                            aligned.push(MNode::plain_text_node("&"));
                        }
                        aligned.append(&mut cell);
                    }
                    aligned
                })
            })
            .collect();
        let array = MNode::EqArr { rows };
        match env {
            "cases" | "dcases" => MNode::fence([Some('{'), None], vec![vec![array]], None),
            "rcases" => MNode::fence([None, Some('}')], vec![vec![array]], None),
            _ => array,
        }
    }
}

fn with_script(base: Option<MNode>, upper: bool, value: Arg) -> MNode {
    let requested = if upper { ScriptKind::Sup } else { ScriptKind::Sub };
    let mut argument = base.into_iter().collect::<Arg>();
    if let Some(node) = argument.first_mut() {
        match node {
            MNode::Nary { sub, sup, sub_hide, sup_hide, e, .. } if e.is_empty() => {
                let (visible, script) = if upper { (sup_hide, sup) } else { (sub_hide, sub) };
                *visible = false;
                *script = value;
                return argument.remove(0);
            }
            MNode::Script { kind, sub, sup, .. } if (upper && *kind == ScriptKind::Sub) || (!upper && *kind == ScriptKind::Sup) => {
                *kind = ScriptKind::SubSup;
                *(if upper { sup } else { sub }) = value;
                return argument.remove(0);
            }
            _ => {}
        }
    }
    let (sub, sup) = if upper { (Vec::new(), value) } else { (value, Vec::new()) };
    MNode::Script { kind: requested, base: argument, sub, sup }
}

fn empty_operator(node: &MNode) -> bool {
    matches!(node, MNode::Nary { e, .. } if e.is_empty())
}

fn end_operand(node: &MNode) -> bool {
    matches!(node, MNode::Run(r) if r.text.starts_with(|c| c == '&' || matches!(math_class(c), MClass::Rel | MClass::Bin | MClass::Punct)))
}

// Operators bind to the following term, but never to the next relation.
// Collect unfinished operators in a bounded stack and bind from right to left.
fn take_operands(nodes: Arg, depth: usize) -> Arg {
    let allowance = WRAP_DEPTH.saturating_sub(depth);
    if allowance == 0 || !nodes.iter().any(empty_operator) {
        return nodes;
    }
    let mut result = Vec::new();
    let mut stack = Vec::new();
    let mut pending = Vec::new();
    fn finish(result: &mut Arg, stack: &mut Vec<(Arg, MNode)>, mut term: Arg) {
        while let Some((mut prefix, mut op)) = stack.pop() {
            term = merge_runs(term);
            if any_too_deep(&term) {
                prefix.push(op);
                prefix.append(&mut term);
            } else {
                if let MNode::Nary { e, .. } = &mut op {
                    *e = term;
                }
                prefix.push(op);
            }
            term = prefix;
        }
        result.extend(term);
    }
    for node in nodes {
        if end_operand(&node) {
            finish(&mut result, &mut stack, std::mem::take(&mut pending));
            result.push(node);
        } else if empty_operator(&node) && stack.len() < allowance {
            stack.push((std::mem::take(&mut pending), node));
        } else if stack.is_empty() {
            result.push(node);
        } else {
            pending.push(node);
        }
    }
    finish(&mut result, &mut stack, pending);
    result
}

fn apply_style(nodes: Arg, sty: Option<MSty>, scr: MScr) -> Arg {
    nodes
        .into_iter()
        .map(|node| {
            if let MNode::Run(mut r) = node {
                if let Some(style) = sty {
                    r.sty = Some(style);
                }
                if scr != MScr::Roman {
                    r.scr = scr;
                }
                MNode::Run(r)
            } else {
                map_args(node, &|a| apply_style(a, sty, scr))
            }
        })
        .collect()
}

fn fence_glyph(nodes: &[MNode]) -> Option<char> {
    let [MNode::Run(run)] = nodes else { return None };
    let mut text = run.text.chars();
    let glyph = text.next().filter(|c| *c != '.')?;
    text.next().is_none().then_some(glyph)
}

fn zero_dimension(nodes: &[MNode]) -> bool {
    let mut dimension = String::new();
    for node in nodes {
        let MNode::Run(run) = node else { return false };
        dimension.extend(run.text.chars().filter(|c| !c.is_whitespace()));
    }
    let digits = dimension.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let units = &dimension[digits.len()..];
    matches!(units, "pt" | "em" | "ex" | "mm" | "cm" | "in" | "bp" | "pc" | "sp" | "mu") && digits.parse::<f64>() == Ok(0.0)
}

/// The equation as LaTeX.
pub fn to_latex(nodes: &[MNode]) -> String {
    let mut writer = Writer { text: String::new(), depth: 0 };
    writer.sequence(nodes);
    writer.text.truncate(writer.text.trim_end().len());
    let leading = writer.text.len() - writer.text.trim_start().len();
    writer.text.drain(..leading);
    writer.text
}

struct Writer {
    text: String,
    depth: usize,
}

impl Writer {
    fn sequence(&mut self, nodes: &[MNode]) {
        if self.depth > MAX_DEPTH {
            return;
        }
        self.depth += 1;
        for item in nodes {
            self.item(item);
        }
        self.depth -= 1;
    }

    fn command(&mut self, name: &str) {
        self.text.push('\\');
        self.text.push_str(name);
    }

    fn group(&mut self, open: char, expression: &[MNode], close: char) {
        self.text.push(open);
        self.sequence(expression);
        self.text.push(close);
    }

    fn braced(&mut self, expression: &[MNode]) {
        self.group('{', expression, '}');
    }

    fn macro_args<'a>(&mut self, name: &str, arguments: impl IntoIterator<Item = &'a [MNode]>) {
        self.command(name);
        for arg in arguments {
            self.braced(arg);
        }
    }

    fn token(&mut self, c: char, text_mode: bool) {
        if c == '\\' {
            self.text.push_str(if text_mode { "\\backslash{}" } else { "\\backslash " });
        } else if matches!(c, '{' | '}' | '%' | '$' | '#' | '&' | '_') || (text_mode && c == '~') {
            self.text.extend(['\\', c]);
        } else if text_mode || c.is_ascii() {
            self.text.push(c);
        } else if c == '−' {
            self.text.push('-');
        } else if let Some(name) = name_of(c).filter(|name| !matches!(*name, "sqrt" | "matrix" | "of" | "above" | "below" | "box" | "rect")) {
            self.command(name);
            self.text.push(' ');
        } else {
            self.text.push(c);
        }
    }

    fn literal(&mut self, text: &str, run: &MRun) {
        let style = match (run.nor, run.scr, run.sty) {
            (true, _, _) => Some("text"),
            (_, MScr::DoubleStruck, _) => Some("mathbb"),
            (_, MScr::Script, _) => Some("mathcal"),
            (_, MScr::Fraktur, _) => Some("mathfrak"),
            (_, MScr::SansSerif, _) => Some("mathsf"),
            (_, MScr::Monospace, _) => Some("mathtt"),
            (_, _, Some(MSty::Bold)) => Some("mathbf"),
            (_, _, Some(MSty::BoldItalic)) => Some("boldsymbol"),
            (_, _, Some(MSty::Plain)) if text.chars().any(char::is_alphabetic) => {
                if is_function(text) {
                    self.command(text);
                    self.text.push(' ');
                    return;
                }
                Some("mathrm")
            }
            _ => None,
        };
        if let Some(macro_name) = style {
            self.command(macro_name);
            self.text.push('{');
        }
        for c in text.chars() {
            self.token(c, run.nor);
        }
        if style.is_some() {
            self.text.push('}');
        }
    }

    fn delimiter(&mut self, glyph: char) {
        match glyph {
            '{' | '}' => self.text.extend(['\\', glyph]),
            '‖' => self.text.push_str("\\|"),
            c if c.is_ascii() => self.text.push(c),
            c => match name_of(c) {
                Some(name) => {
                    self.command(name);
                    self.text.push(' ');
                }
                None => self.text.push(c),
            },
        }
    }

    fn script(&mut self, upper: bool, expr: &[MNode]) {
        self.text.push(if upper { '^' } else { '_' });
        self.braced(expr);
    }

    fn annotation(&mut self, chr: char, top: bool, expr: &[MNode]) {
        let fallback = if top { "overbrace" } else { "underbrace" };
        let name = if matches!(chr, '⏞' | '⏟') { fallback } else { BARS.iter().find(|entry| entry.1 == chr).map_or(fallback, |entry| entry.0) };
        self.macro_args(name, [expr]);
    }

    fn item(&mut self, node: &MNode) {
        match node {
            MNode::Run(run) => self.literal(&run.text, run),
            MNode::Frac { kind, num, den } => {
                if matches!(kind, FracKind::Skewed | FracKind::Linear) {
                    self.braced(num);
                    self.text.push('/');
                    self.braced(den);
                } else {
                    let name = if *kind == FracKind::NoBar { "genfrac{}{}{0pt}{}" } else { "frac" };
                    self.macro_args(name, [num.as_slice(), den.as_slice()]);
                }
            }
            MNode::Script { kind, base, sub, sup } => {
                if *kind == ScriptKind::Pre {
                    self.text.push_str("{}");
                } else {
                    self.braced(base);
                }
                if *kind != ScriptKind::Sup {
                    self.script(false, sub);
                }
                if *kind != ScriptKind::Sub {
                    self.script(true, sup);
                }
                if *kind == ScriptKind::Pre {
                    self.braced(base);
                }
            }
            MNode::Rad { deg, deg_hide, e } => {
                self.command("sqrt");
                if !deg_hide && !deg.is_empty() {
                    self.group('[', deg, ']');
                }
                self.braced(e);
            }
            MNode::Nary { chr, lim_loc, sub_hide, sup_hide, sub, sup, e, .. } => {
                if let Some(name) = name_of(*chr) {
                    self.command(name);
                } else {
                    self.text.push(*chr);
                }
                if *lim_loc == Some(LimLoc::UndOvr) {
                    self.command("limits");
                }
                if *lim_loc == Some(LimLoc::SubSup) && !is_integral(*chr) {
                    self.command("nolimits");
                }
                if !sub_hide && !sub.is_empty() {
                    self.script(false, sub);
                }
                if !sup_hide && !sup.is_empty() {
                    self.script(true, sup);
                }
                self.text.push(' ');
                self.braced(e);
            }
            MNode::Delim { beg, end, sep, elems, .. } => {
                self.command("left");
                self.delimiter(beg.unwrap_or('.'));
                for (index, part) in elems.iter().enumerate() {
                    if index != 0 {
                        self.command("middle");
                        self.delimiter(sep.unwrap_or('|'));
                    }
                    self.sequence(part);
                }
                self.command("right");
                self.delimiter(end.unwrap_or('.'));
            }
            MNode::Func { name, e } => {
                self.sequence(name);
                self.braced(e);
            }
            MNode::Lim { upper, e, lim } => match e.as_slice() {
                [MNode::Run(run)] if !upper && run.sty == Some(MSty::Plain) && is_function(&run.text) => {
                    self.sequence(e);
                    self.script(false, lim);
                }
                [MNode::GroupChr { chr, top, e }] => {
                    self.annotation(*chr, *top, e);
                    self.script(*upper, lim);
                }
                _ => self.macro_args(if *upper { "overset" } else { "underset" }, [lim.as_slice(), e.as_slice()]),
            },
            MNode::Acc { chr, e } => {
                let chr = if *chr == '\u{af}' { '\u{305}' } else { *chr };
                let name = if chr == '\u{30a}' { "vec" } else { ACCENTS.iter().find(|entry| entry.1 == chr).map_or("vec", |entry| entry.0) };
                self.macro_args(name, [e.as_slice()]);
            }
            MNode::Bar { top, e } => self.macro_args(if *top { "overline" } else { "underline" }, [e.as_slice()]),
            MNode::BorderBox { e, .. } => self.macro_args("boxed", [e.as_slice()]),
            MNode::Boxed { e } => self.braced(e),
            MNode::GroupChr { chr, top, e } => self.annotation(*chr, *top, e),
            MNode::EqArr { rows } => {
                if let [row] = rows.as_slice()
                    && crate::math::has_number_mark(row)
                {
                    self.sequence(row);
                } else {
                    self.environment("aligned", rows, |out, row| out.aligned_row(row));
                }
            }
            MNode::Matrix { rows, .. } => self.environment("matrix", rows, |out, row| {
                for (index, part) in row.iter().enumerate() {
                    if index > 0 {
                        out.text.push('&');
                    }
                    out.sequence(part);
                }
            }),
            MNode::Phant { e, .. } => self.macro_args("phantom", [e.as_slice()]),
        }
    }

    fn aligned_row(&mut self, row: &[MNode]) {
        // Aligned rows increment depth directly because alignment markers are
        // emitted separately from regular LaTeX text escaping.
        if self.depth > MAX_DEPTH {
            return;
        }
        self.depth += 1;
        for node in row {
            if let MNode::Run(run) = node
                && !run.lit
                && run.text.contains('&')
            {
                for (index, part) in run.text.split('&').enumerate() {
                    if index > 0 {
                        self.text.push('&');
                    }
                    self.literal(part, run);
                }
            } else {
                self.item(node);
            }
        }
        self.depth -= 1;
    }

    fn environment<R>(&mut self, name: &str, rows: &[R], write_row: impl Fn(&mut Self, &R)) {
        self.text.push_str("\\begin{");
        self.text.push_str(name);
        self.text.push('}');
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                self.text.push_str("\\\\");
            }
            write_row(self, row);
        }
        self.text.push_str("\\end{");
        self.text.push_str(name);
        self.text.push('}');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{parse_linear, to_linear};

    #[test]
    fn latex_structures() {
        let roots = r"x=\frac{-b\pm\sqrt{b^2-4ac}}{2a}";
        assert_eq!(to_linear(&parse_latex(roots)), "x=(-b±√(b^2-4ac))/2a");
        let sum = parse_latex(r"\sum_{j=2}^{m} j^3=\frac{m^2(m+1)^2}{4}-1");
        assert!(matches!(sum.first(), Some(MNode::Nary { chr:'∑', sub, sup, e, .. })
            if sub.len() == 1 && sup.len() == 1 && matches!(e.first(), Some(MNode::Script{..}))));
        let matrix = parse_latex(r"\begin{pmatrix}2&7\\-1&5\end{pmatrix}");
        assert!(matches!(matrix.first(), Some(MNode::Delim { beg: Some('('), elems, .. })
            if matches!(elems.first().map(Vec::as_slice), Some([MNode::Matrix { rows, .. }]) if rows.len() == 2)));
        let cases = parse_latex(r"q(t)=\begin{cases}7 & t\ge 4\\ 2 & t<4\end{cases}");
        assert!(cases.iter().any(|row| matches!(row, MNode::Delim { beg: Some('{'), end: None, .. })));
        assert!(matches!(parse_latex(r"\lim_{n\to\infty}\left(1+\frac{1}{n}\right)^n").first(), Some(MNode::Func { .. })));
        assert!(matches!(parse_latex(r"\mathbb{Q}\hat{u}\text{ for }\overbrace{h+k}^{r}").first(),
            Some(MNode::Run(r)) if r.scr == MScr::DoubleStruck));
    }

    #[test]
    fn latex_binom_round_trip() {
        let binomial = parse_latex(r"\binom{n}{k}");
        for (left, right) in [('(', ')'), ('[', ']')] {
            let source = format!(r"\genfrac{left}{right}{{0pt}}{{}}{{n}}{{k}}");
            let tree = parse_latex(&source);
            assert!(matches!(tree.as_slice(), [MNode::Delim{ beg, end, .. }] if *beg == Some(left) && *end == Some(right)));
            assert_eq!(parse_latex(&to_latex(&tree)), tree);
            if left == '(' {
                assert_eq!(tree, binomial);
            }
        }
        for (thickness, wanted) in [
            ("0pt", FracKind::NoBar),
            ("0 pt", FracKind::NoBar),
            ("0.0pt", FracKind::NoBar),
            (r"0\,pt", FracKind::NoBar),
            ("0em", FracKind::NoBar),
            ("1pt", FracKind::Bar),
            ("0.4pt", FracKind::Bar),
            ("", FracKind::Bar),
        ] {
            let source = format!(r"\genfrac{{}}{{}}{{{thickness}}}{{}}{{n}}{{k}}");
            let tree = parse_latex(&source);
            assert_eq!(tree, vec![MNode::Frac { kind: wanted, num: parse_latex("n"), den: parse_latex("k") }], "{source}");
            assert_eq!(parse_latex(&to_latex(&tree)), tree);
        }
    }

    #[test]
    fn latex_round_trip() {
        let inputs = ["x=(-b±√(b^2-4ac))/2a", "∑_(i=1)^n▒i^2", "√(3&x)", "a⃗+x̂", "■(a&b@c&d)", "sin⁡x+cos⁡y", "e^(-x^2)"];
        for input in inputs {
            let source = parse_linear(input);
            let exported = to_latex(&source);
            assert_eq!(to_linear(&parse_latex(&exported)), to_linear(&source), "{input} → {exported}");
        }
    }

    #[test]
    fn group_character_latex_roundtrip() {
        for (head, body) in [("overparen", "a+b"), ("underparen", "a+b"), ("overbracket", "x"), ("underbracket", "x")] {
            let input = format!("\\{head}{{{body}}}");
            assert_eq!(to_latex(&parse_latex(&input)), input);
        }
    }

    #[test]
    fn hostile_latex_never_panics() {
        let broken =
            ["", "\\", "{", "}", "^", "_", "\\frac", "\\sqrt[", "\\left(", "\\right)", "\\begin{matrix", "&&\\\\", "{{{{", "\\end{x}", "a^^b__c"];
        let nested = ["{".repeat(5000), "\\frac{".repeat(3000), "\\sqrt".repeat(5000), "\\hat".repeat(5000) + "x"];
        for input in broken.into_iter().chain(nested.iter().map(String::as_str)) {
            to_latex(&parse_latex(input));
        }
    }

    #[test]
    fn array_column_specs_and_aligned_optional_args() {
        let table = parse_latex(r"\begin{array}{lcr}u&v&w\\7&2&9\end{array}");
        let [MNode::Matrix { rows, col_jc }] = table.as_slice() else { panic!("{table:?}") };
        assert_eq!((rows.len(), col_jc.as_slice()), (2, [ColJc::Left, ColJc::Center, ColJc::Right].as_slice()));
        let headings = rows.first().expect("first matrix row").iter().map(|column| to_linear(column)).collect::<Vec<_>>();
        assert_eq!(headings, ["u", "v", "w"]);
        let alignment = parse_latex(r"\begin{aligned}[t] p &= 21 \\ q &= -4 \end{aligned}");
        assert!(matches!(alignment.as_slice(), [MNode::EqArr{rows}] if rows.len() == 2));
    }

    #[test]
    fn operatorname_starred_and_tag() {
        let named = parse_latex(r"\operatorname*{argmax}_{z} g(z)");
        assert!(matches!(named.first(), Some(MNode::Lim { upper: false, .. })));
        for suffix in [r"\tag{1}", r"\tag*{(A)}"] {
            let tree = parse_latex(&format!("E=mc^2 {suffix}"));
            assert!(matches!(tree.as_slice(), [MNode::EqArr{rows}] if rows.iter().any(|row| crate::math::has_number_mark(row))));
        }
    }

    #[test]
    fn delim_preserves_custom_separator() {
        let output =
            to_latex(&[MNode::fence([Some('{'), Some('}')], vec![vec![MNode::plain_text_node("x")], vec![MNode::plain_text_node("y")]], Some('‖'))]);
        assert_eq!(output, r"\left\{x\middle\|y\right\}");
    }
}
