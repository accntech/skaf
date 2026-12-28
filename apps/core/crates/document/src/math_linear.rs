//! UnicodeMath parser for typed equations and Office/ODF interchange.
//!
//! Fractions combine nearby operand runs. Scripts, accents and limits decorate
//! one preceding atom or an explicitly grouped operand. Bracket fields and
//! grid cells remain separate argument lists, including empty editable fields.

use crate::math::{Arg, FracKind, MAX_DEPTH, MClass, MNode, MRun, ScriptKind, WRAP_DEPTH, any_too_deep, is_nary_char, math_class, too_deep};

#[path = "math_function_data.rs"]
mod function_data;
use function_data::{FUNCTIONS, MAX_NAME, PROBABILITY_INDEX};

/// Operator spellings recognized by the linear equation parser, in completion order.
pub const FUNCTION_NAMES: &[&str] = &{
    let mut names = [""; FUNCTIONS.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = FUNCTIONS[index].0;
        index += 1;
    }
    names
};

fn function_word(word: &str) -> Option<(&'static str, bool)> {
    // The public list is alphabetic. The mixed-case probability name is
    // recognized separately so each search can use byte order.
    if word == "Pr" {
        return Some(FUNCTIONS[PROBABILITY_INDEX]);
    }
    let range = if word < "pr" { &FUNCTIONS[..PROBABILITY_INDEX] } else { &FUNCTIONS[PROBABILITY_INDEX + 1..] };
    let index = range.binary_search_by_key(&word, |&(name, _)| name).ok()?;
    Some(range[index])
}

pub(crate) fn is_function(word: &str) -> bool {
    function_word(word).is_some()
}

/// Input marker for an editable math slot with no content.
pub const PLACEHOLDER: char = '⬚';

#[path = "math_forms.rs"]
mod forms;

/// Turn linear equation input or a Skaf form recipe into an expression tree.
/// Characters that cannot be incorporated into an expression remain literal text.
pub fn parse(s: &str) -> Arg {
    forms::parse(s).unwrap_or_else(|| parse_in(s, false))
}

/// File codecs treat decimal and digit separators as part of one number.
pub(crate) fn parse_in(s: &str, interchange: bool) -> Arg {
    let input = Input::new(s);
    let mut parser = Parser::new(&input, interchange);
    let mut result = Vec::new();
    while parser.peek().is_some() {
        result.extend(parser.expr(&[]));
        if let Some(literal) = parser.take() {
            result.push(MNode::plain_text_node(literal));
        }
    }
    let result = clean(result);
    if crate::math::has_number_mark(&result) { vec![MNode::EqArr { rows: vec![result] }] } else { result }
}

/// Length in characters of a numeric atom accepted by file formats.
pub(crate) fn decimal_width(chars: impl Iterator<Item = char>) -> usize {
    let mut input = chars.peekable();
    let Some(first) = input.next() else { return 0 };
    if !(first.is_ascii_digit() || first == '.' && input.peek().is_some_and(char::is_ascii_digit)) {
        return 0;
    }
    let mut width = 1;
    while let Some(ch) = input.next() {
        if ch.is_ascii_digit() || matches!(ch, '.' | ',') && input.peek().is_some_and(char::is_ascii_digit) {
            width += 1;
        } else {
            break;
        }
    }
    width
}

const FENCES: [(char, char); 9] = [('(', ')'), ('[', ']'), ('{', '}'), ('⟨', '⟩'), ('〈', '〉'), ('⌈', '⌉'), ('⌊', '⌋'), ('⟦', '⟧'), ('〖', '〗')];

pub fn closer(opening: char) -> Option<char> {
    FENCES.into_iter().find(|&(open, _)| open == opening).map(|(_, close)| close)
}

fn is_closer(ch: char) -> bool {
    ch == '┤' || FENCES.iter().any(|&(_, close)| close == ch)
}

fn is_prefix(ch: char) -> bool {
    is_nary_char(ch) || "√∛∜█■▭□¯▁⟡⏞⏟⏜⏝⎴⎵".contains(ch)
}

pub fn is_combining(ch: char) -> bool {
    ('\u{300}'..='\u{36F}').contains(&ch) || ('\u{20D0}'..='\u{20FF}').contains(&ch)
}

pub(crate) fn is_boundary(ch: char) -> bool {
    if ch.is_ascii() && ch.is_ascii_alphanumeric() {
        return false;
    }
    matches!(ch, ' ' | '#' | '&' | '@' | '▒' | '│' | '\u{2061}')
        || fraction_kind(ch).is_some()
        || is_closer(ch)
        || matches!(math_class(ch), MClass::Bin | MClass::Rel | MClass::Punct)
}

#[derive(Clone, Copy)]
enum Sign {
    Upper,
    Lower,
}

impl Sign {
    fn read(ch: char) -> Option<Self> {
        match ch {
            '^' => Some(Self::Upper),
            '_' => Some(Self::Lower),
            _ => None,
        }
    }

    fn upper(self) -> bool {
        matches!(self, Self::Upper)
    }
}

#[derive(Clone, Copy)]
enum Decoration {
    Script(Sign),
    Limit(Sign),
    Accent(char),
}

impl Decoration {
    fn read(ch: char, allow_limit: bool) -> Option<Self> {
        match ch {
            '┴' if allow_limit => Some(Self::Limit(Sign::Upper)),
            '┬' if allow_limit => Some(Self::Limit(Sign::Lower)),
            _ if is_combining(ch) => Some(Self::Accent(ch)),
            _ => Sign::read(ch).map(Self::Script),
        }
    }
}

struct Input {
    chars: Vec<char>,
    fences: std::collections::HashMap<usize, usize>,
    bars: [Vec<usize>; 2],
}

impl Input {
    fn new(text: &str) -> Self {
        let mut opens = Vec::new();
        let mut result = Self { chars: Vec::new(), fences: Default::default(), bars: Default::default() };
        for (index, ch) in text.chars().take(20_000).enumerate() {
            result.chars.push(ch);
            match ch {
                '├' => opens.push(index),
                '┤' => {
                    if let Some(open) = opens.pop() {
                        result.fences.insert(open, index);
                    }
                }
                '|' => result.bars[0].push(index),
                '‖' => result.bars[1].push(index),
                _ => {}
            }
        }
        result
    }
}

struct Parser<'a> {
    input: &'a Input,
    c: &'a [char],
    i: usize,
    depth: usize,
    no_limits: usize,
    steps: usize,
    interchange: bool,
}

impl<'a> Parser<'a> {
    fn new(input: &'a Input, interchange: bool) -> Self {
        Self { input, interchange, c: &input.chars, i: 0, depth: 0, no_limits: 0, steps: 0 }
    }

    fn peek_at(&self, ahead: usize) -> Option<char> {
        let cursor = self.i.checked_add(ahead)?;
        self.c.get(cursor).copied()
    }

    fn peek(&self) -> Option<char> {
        self.peek_at(0)
    }

    fn take(&mut self) -> Option<char> {
        let result = self.peek();
        self.i += usize::from(result.is_some());
        result
    }

    fn has_closing_bar(&self, ch: char) -> bool {
        let bars = &self.input.bars[usize::from(ch == '‖')];
        bars.get(bars.partition_point(|&position| position <= self.i)).is_some_and(|&next| next < self.c.len())
    }

    fn tired(&mut self) -> bool {
        const STEP_BUDGET: usize = 400_000;
        if self.steps >= STEP_BUDGET {
            return true;
        }
        self.steps += 1;
        self.depth > MAX_DEPTH
    }

    fn rest(&mut self) -> Arg {
        let remaining = self.c.get(self.i..).unwrap_or_default();
        self.i = self.c.len();
        if remaining.is_empty() {
            return Vec::new();
        }
        vec![MNode::Run(MRun::new(remaining.iter().collect::<String>()))]
    }

    fn expr(&mut self, stops: &[char]) -> Arg {
        self.depth += 1;
        let values = self.sequence(stops);
        self.depth -= 1;
        values
    }

    fn sequence(&mut self, stops: &[char]) -> Arg {
        let mut nodes = Vec::new();
        if self.tired() {
            return self.rest();
        }
        while let Some(ch) = self.peek().filter(|&ch| !stops.contains(&ch) && (stops.is_empty() || !is_closer(ch))) {
            if self.tired() {
                nodes.extend(self.rest());
                break;
            }
            if let Some(kind) = fraction_kind(ch) {
                self.consume_fraction(ch, kind, &mut nodes, stops);
            } else if let Some(decoration) = Decoration::read(ch, true) {
                if Sign::read(ch).is_some() && nodes.last().is_none_or(stops_script) {
                    nodes.push(self.prescript(stops));
                } else {
                    self.decorate(ch, decoration, &mut nodes, stops, None);
                }
            } else if matches!(ch, '▒' | '\u{2061}') {
                self.i += 1;
            } else {
                nodes.push(self.atom(ch, stops));
            }
        }
        nodes
    }

    fn consume_fraction(&mut self, marker: char, kind: FracKind, nodes: &mut Arg, stops: &[char]) {
        self.i += 1;
        let numerator_index =
            nodes.iter().rposition(|node| matches!(node, MNode::Run(run) if run.text.chars().all(is_boundary))).map_or(0, |idx| idx + 1);
        if any_too_deep(&nodes[numerator_index..]) {
            nodes.push(MNode::plain_text_node(marker));
            return;
        }
        let numerator = strip_parens(nodes.split_off(numerator_index));
        let denominator = self.operand(stops);
        nodes.push(MNode::Frac { kind, num: numerator, den: denominator });
    }

    fn atom(&mut self, ch: char, stops: &[char]) -> MNode {
        match ch {
            '├' => {
                self.i += 1;
                self.explicit_group().unwrap_or_else(|| self.group(None, &[')', ']', '}', '⟩', '⌉', '⌋', '|', '‖']))
            }
            '|' | '‖' if self.has_closing_bar(ch) => {
                self.i += 1;
                self.group(Some(ch), &[ch])
            }
            c if closer(c).is_some() => {
                self.i += 1;
                self.group(Some(c), &[closer(c).unwrap_or(c)])
            }
            c if is_prefix(c) => {
                self.i += 1;
                self.prefix(c, stops)
            }
            c if c.is_ascii_alphabetic() => self.word(c, stops),
            c => {
                let width = if self.interchange { decimal_width(self.c[self.i..].iter().copied()) } else { 0 };
                if width > 0 {
                    let first = self.i;
                    self.i += width;
                    MNode::Run(MRun::new(self.c[first..self.i].iter().collect::<String>()))
                } else {
                    self.i += 1;
                    MNode::plain_text_node(c)
                }
            }
        }
    }

    fn group(&mut self, open: Option<char>, closers: &[char]) -> MNode {
        // A fence switches fields at a middle bar. Ordinary mismatched close
        // brackets remain available to enclosing fences.
        let mut end = None;
        let mut fields = Vec::new();
        let mut terminators = ['\0'; 10];
        terminators[..2].copy_from_slice(&['│', '┤']);
        terminators[2..2 + closers.len()].copy_from_slice(closers);
        let stops = &terminators[..2 + closers.len()];
        loop {
            fields.push(self.expr(stops));
            let Some(next) = self.peek() else { break };
            if next == '│' {
                self.i += 1;
                if !self.tired() {
                    continue;
                }
            } else if next == '┤' {
                self.i += 1;
            } else if closers.contains(&next) {
                self.i += 1;
                end = (next != '〗').then_some(next);
            }
            break;
        }
        Self::field_fence([open.filter(|&ch| ch != '〖'), end], fields)
    }

    fn field_fence(edges: [Option<char>; 2], fields: Vec<Arg>) -> MNode {
        // A middle bar creates a visible separator only between distinct fields.
        let separator = (fields.len() > 1).then_some('|');
        MNode::fence(edges, fields, separator)
    }

    fn explicit_group(&mut self) -> Option<MNode> {
        let outer = *self.input.fences.get(&(self.i - 1)).filter(|&&edge| edge < self.c.len())?;
        let body = &self.c[self.i..outer];
        let opening = body.first().copied().filter(|&ch| explicit_delimiter(ch));
        let start = self.i + usize::from(opening.is_some());
        let inner = &self.c[start..outer];
        let closing = inner.split_last().and_then(|(&last, middle)| (explicit_delimiter(last) && !unclosed_inner_pair(last, middle)).then_some(last));
        self.i = outer + 1;
        let mut scoped = Self { c: &self.c[..outer - usize::from(closing.is_some())], i: start, depth: self.depth + 1, no_limits: 0, ..*self };
        let mut fields = Vec::new();
        let mut field = Vec::new();
        while scoped.peek().is_some() {
            field.extend(scoped.expr(&['│']));
            match scoped.take() {
                Some('│') => fields.push(std::mem::take(&mut field)),
                Some(literal) => field.push(MNode::plain_text_node(literal)),
                None => {}
            }
            if scoped.tired() {
                break;
            }
        }
        fields.push(field);
        self.steps = scoped.steps;
        Some(Self::field_fence([opening, closing], fields))
    }

    fn prefix(&mut self, op: char, stops: &[char]) -> MNode {
        match op {
            '√' | '∛' | '∜' => self.radical(op, stops),
            '█' | '■' => {
                if self.peek() != Some('(') {
                    return MNode::plain_text_node(op);
                }
                self.i += 1;
                let elements = self.expr(&[')']);
                if self.peek() == Some(')') {
                    self.i += 1;
                }
                grid(op == '■', elements)
            }
            '⏞' | '⏜' | '⎴' | '⏟' | '⏝' | '⎵' => {
                // A following upper or lower limit belongs to the brace.
                self.no_limits += 1;
                let enclosed = self.operand(stops);
                self.no_limits -= 1;
                MNode::GroupChr { chr: op, top: matches!(op, '⏞' | '⏜' | '⎴'), e: enclosed }
            }
            '▭' | '□' | '¯' | '▁' | '⟡' => {
                let body = self.operand(stops);
                match op {
                    '▭' => MNode::BorderBox { e: body, hide: [false; 4], strike: [false; 4] },
                    '□' => MNode::Boxed { e: body },
                    '⟡' => MNode::Phant { e: body, show: false, zero_wid: false, zero_asc: false, zero_desc: false },
                    _ => MNode::Bar { e: body, top: op == '¯' },
                }
            }
            _ => self.nary(op, stops),
        }
    }

    fn radical(&mut self, symbol: char, stops: &[char]) -> MNode {
        let mut root = self.operand(stops);
        let degree = if let Some(sep) = root.iter().position(|node| separator(node, "&")) {
            let radicand = root.split_off(sep + 1);
            root.truncate(sep);
            std::mem::replace(&mut root, radicand)
        } else {
            let index = match symbol {
                '∛' => Some('3'),
                '∜' => Some('4'),
                _ => None,
            };
            index.into_iter().map(MNode::plain_text_node).collect()
        };
        MNode::Rad { deg_hide: degree.is_empty(), e: root, deg: degree }
    }

    fn nary(&mut self, chr: char, stops: &[char]) -> MNode {
        // None is a hidden limit. A marker immediately followed by the other
        // marker or the body separator opens an editable, empty slot.
        let mut lower = None;
        let mut upper = None;
        while let Some(marker @ ('^' | '_')) = self.peek() {
            self.i += 1;
            let slot = if marker == '_' { &mut lower } else { &mut upper };
            *slot = Some(match self.peek() {
                Some('^' | '_' | '▒') | None => Arg::new(),
                _ => self.script_operand(stops),
            });
        }
        if self.peek() == Some('▒') {
            self.i += 1;
        }
        let body = if self.peek() == Some(' ') { Arg::new() } else { self.operand(stops) };
        MNode::Nary {
            chr,
            lim_loc: None,
            grow: false,
            sub_hide: lower.is_none(),
            sup_hide: upper.is_none(),
            sub: lower.unwrap_or_default(),
            sup: upper.unwrap_or_default(),
            e: body,
        }
    }

    fn word(&mut self, first: char, stops: &[char]) -> MNode {
        let mut spelling = [0; MAX_NAME];
        let mut count = 0;
        for &letter in self.c[self.i..].iter().take_while(|ch| ch.is_ascii_alphabetic()) {
            let Some(slot) = spelling.get_mut(count) else {
                self.i += 1;
                return MNode::plain_text_node(first);
            };
            *slot = letter as u8;
            count += 1;
        }
        let Some((word, beneath)) = std::str::from_utf8(&spelling[..count]).ok().and_then(function_word) else {
            self.i += 1;
            return MNode::plain_text_node(first);
        };
        self.i += count;
        let mut name = MNode::Run(MRun::plain(word));
        if let Some(op) = self.peek() {
            let style = Decoration::read(op, true);
            let lower_limit = op == '_' && beneath;
            match style {
                _ if lower_limit || matches!(style, Some(Decoration::Limit(_))) => {
                    self.i += 1;
                    let argument = self.script_operand(stops);
                    name = MNode::Lim { upper: op == '┴', e: vec![name], lim: argument };
                }
                Some(Decoration::Script(kind)) => {
                    self.i += 1;
                    let first = self.script_chain(op, stops, 0);
                    name = attach_script(Some(name), kind.upper(), first, false);
                    if let Some(second) = self.peek().filter(|&marker| marker != op)
                        && let Some(kind) = Sign::read(second)
                    {
                        self.i += 1;
                        let next = self.script_chain(second, stops, 0);
                        name = attach_script(Some(name), kind.upper(), next, false);
                    }
                }
                _ => {}
            }
        }
        if matches!(self.peek(), Some(' ' | '\u{2061}' | '▒')) {
            self.i += 1;
        }
        let takes_arg =
            |ch| !stops.contains(&ch) && !is_closer(ch) && Sign::read(ch).is_none() && (!is_boundary(ch) || matches!(ch, '(' | '−' | '-' | '+'));
        if self.peek().is_some_and(takes_arg) {
            let e = self.operand(stops);
            if !e.is_empty() {
                return MNode::Func { name: vec![name], e };
            }
        }
        name
    }

    fn prescript(&mut self, stops: &[char]) -> MNode {
        let (mut sub, mut sup) = (Arg::new(), Arg::new());
        while let Some(kind) = self.peek().and_then(Sign::read) {
            self.i += 1;
            let target = if kind.upper() { &mut sup } else { &mut sub };
            *target = self.script_operand(stops);
        }
        if self.peek() == Some('▒') {
            self.i += 1;
        }
        MNode::Script { kind: ScriptKind::Pre, base: self.operand(stops), sub, sup }
    }

    fn operand(&mut self, stops: &[char]) -> Arg {
        if self.tired() {
            return self.rest();
        }
        self.depth += 1;
        let values = self.operand_values(stops);
        self.depth -= 1;
        values
    }

    fn operand_values(&mut self, stops: &[char]) -> Arg {
        if let Some(group) = self.bare_group() {
            let mut nodes = group;
            self.postfix(&mut nodes, stops, true);
            return nodes;
        }

        let mut nodes = Vec::new();
        if let Some(sign) = self.signed_start() {
            self.i += 1;
            nodes.push(MNode::plain_text_node(sign));
        }
        while let Some(ch) = self.peek().filter(|&ch| !stops.contains(&ch) && !is_boundary(ch)) {
            if self.tired() {
                break;
            }
            nodes.push(self.atom(ch, stops));
            self.postfix(&mut nodes, stops, false);
        }
        if nodes.is_empty()
            && let Some(ch) = self.peek().filter(|&ch| {
                !stops.contains(&ch) && !is_closer(ch) && fraction_kind(ch).is_none() && !matches!(ch, ' ' | '&' | '@' | '#' | '│' | '▒')
            })
        {
            self.i += 1;
            nodes.push(MNode::plain_text_node(ch));
        }
        nodes
    }

    fn bare_group(&mut self) -> Option<Arg> {
        let open = self.peek().filter(|&ch| matches!(ch, '(' | '〖'))?;
        let close = if open == '(' { ')' } else { '〗' };
        self.i += 1;
        let group = self.group(Some(open), &[close]);
        match group {
            MNode::Delim { end, elems, .. } if (open == '〖' || end == Some(close)) && elems.len() == 1 => elems.into_iter().next(),
            node => Some(vec![node]),
        }
    }

    fn signed_start(&self) -> Option<char> {
        self.peek().filter(|&ch| matches!(ch, '−' | '-' | '+' | '±' | '∓') && self.peek_at(1).is_some_and(|ch| !is_boundary(ch)))
    }

    fn postfix(&mut self, nodes: &mut Arg, stops: &[char], grouped_base: bool) {
        while let Some(ch) = self.peek() {
            if self.tired() {
                break;
            }
            let Some(decoration) = Decoration::read(ch, self.no_limits == 0) else { break };
            self.decorate(ch, decoration, nodes, stops, Some(grouped_base));
        }
    }

    // In a sequence, a trailing limit strips parentheses and a script keeps
    // its same-kind chain. Within an operand, an over-deep base consumes only
    // one script argument so the remaining input is still editable.
    fn decorate(&mut self, ch: char, decoration: Decoration, nodes: &mut Arg, stops: &[char], operand: Option<bool>) {
        let invisible = self.i.checked_sub(1).and_then(|index| self.c.get(index)) == Some(&'〗');
        let group = operand == Some(true);
        let deep = if group { any_too_deep(nodes) } else { nodes.last().is_some_and(too_deep) };
        self.i += 1;
        let argument = match decoration {
            Decoration::Script(_) if !deep || operand.is_none() => self.script_chain(ch, stops, 0),
            Decoration::Script(_) | Decoration::Limit(_) => self.script_operand(stops),
            Decoration::Accent(_) => Vec::new(),
        };
        if deep {
            nodes.push(MNode::plain_text_node(ch));
            nodes.extend(argument);
            return;
        }
        let base = if group && nodes.len() > 1 { Some(MNode::fence([None, None], vec![std::mem::take(nodes)], None)) } else { nodes.pop() };
        let node = match decoration {
            Decoration::Script(sign) => attach_script(base, sign.upper(), argument, invisible),
            Decoration::Limit(sign) => {
                let mut expression = base.into_iter().collect();
                if operand.is_none() {
                    expression = strip_parens(expression);
                }
                MNode::Lim { upper: sign.upper(), e: expression, lim: argument }
            }
            Decoration::Accent(chr) => MNode::Acc { chr, e: strip_parens(base.into_iter().collect()) },
        };
        nodes.push(node);
    }

    // Each repeated marker binds the remaining arguments to its right. Reduce
    // from the last argument without recursive calls for a flat script chain.
    fn script_chain(&mut self, op: char, stops: &[char], level: usize) -> Arg {
        let Some(kind) = Sign::read(op) else { return self.script_operand(stops) };
        let depth = self.depth;
        let mut chain = Vec::new();
        let mut value = loop {
            let operand = self.script_operand(stops);
            let next_link =
                self.peek() == Some(op) && !operand.is_empty() && level + chain.len() + 1 < WRAP_DEPTH && !self.tired() && !any_too_deep(&operand);
            if !next_link {
                break operand;
            }
            chain.push(operand);
            self.i += 1;
            self.depth += 1;
        };
        self.depth = depth;

        for base in chain.into_iter().rev() {
            let nested = script(kind, base, value);
            value = if too_deep(&nested) {
                match nested {
                    MNode::Script { mut base, sub, sup, .. } => {
                        base.push(MNode::plain_text_node(op));
                        base.extend(sub);
                        base.extend(sup);
                        base
                    }
                    _ => Vec::new(),
                }
            } else {
                vec![nested]
            };
        }
        value
    }

    fn script_operand(&mut self, stops: &[char]) -> Arg {
        if self.tired() {
            return self.rest();
        }
        self.depth += 1;
        let parsed = self.script_values(stops);
        self.depth -= 1;
        parsed
    }

    fn script_values(&mut self, stops: &[char]) -> Arg {
        if let Some(inner) = self.bare_group() {
            return inner;
        }
        if let Some(sign) = self.signed_start() {
            self.i += 1;
            let mut signed = vec![MNode::plain_text_node(sign)];
            signed.extend(self.script_operand(stops));
            return signed;
        }
        let Some(ch) = self.peek() else { return Vec::new() };
        if is_prefix(ch) || closer(ch).is_some() {
            return vec![self.atom(ch, stops)];
        }
        if ch.is_ascii_digit() || ch.is_alphabetic() {
            let from = self.i;
            let numeric = ch.is_ascii_digit();
            while self.peek().is_some_and(|next| {
                next.is_alphanumeric()
                    || numeric && (next == '.' || (next == ',' && self.interchange && self.peek_at(1).is_some_and(|n| n.is_ascii_digit())))
            }) {
                self.i += 1;
            }
            let word: String = self.c[from..self.i].iter().collect();
            let run = if !numeric && function_word(&word).is_some() { MRun::plain(word) } else { MRun::new(word) };
            return vec![MNode::Run(run)];
        }
        if ch == ' ' || is_closer(ch) || stops.contains(&ch) {
            return Vec::new();
        }
        self.i += 1;
        vec![MNode::plain_text_node(ch)]
    }
}

fn explicit_delimiter(ch: char) -> bool {
    matches!(ch, '(' | ')' | '[' | ']' | '{' | '}' | '⟨' | '⟩' | '⌈' | '⌉' | '⌊' | '⌋' | '|' | '‖' | '⟦' | '⟧')
}

fn unclosed_inner_pair(closing: char, body: &[char]) -> bool {
    let Some((opening, _)) = FENCES.into_iter().find(|&(start, end)| end == closing && explicit_delimiter(start)) else { return false };
    // These counts are bounded by the length of the input slice.
    let (mut opens, mut closes) = (0usize, 0usize);
    for &c in body {
        opens += usize::from(c == opening);
        closes += usize::from(c == closing);
    }
    opens > closes
}

fn stops_script(node: &MNode) -> bool {
    matches!(node, MNode::Run(run) if run.text.chars().all(|ch| ch != '#' && is_boundary(ch)))
}

fn fraction_kind(ch: char) -> Option<FracKind> {
    match ch {
        '/' => Some(FracKind::Bar),
        '⁄' => Some(FracKind::Skewed),
        '∕' => Some(FracKind::Linear),
        '¦' => Some(FracKind::NoBar),
        _ => None,
    }
}

/// Extract the sole cell of a parenthesized or invisible group.
/// Keep explicit alternative delimiters and groups containing several cells.
pub fn strip_parens(mut value: Arg) -> Arg {
    if let [MNode::Delim { beg, end, elems, .. }] = value.as_mut_slice()
        && matches!((*beg, *end), (Some('('), Some(')')) | (None, None))
        && let [inside] = elems.as_mut_slice()
    {
        return std::mem::take(inside);
    }
    value
}

fn script(kind: Sign, base: Arg, operand: Arg) -> MNode {
    match kind {
        Sign::Upper => MNode::Script { kind: ScriptKind::Sup, base, sub: Vec::new(), sup: operand },
        Sign::Lower => MNode::Script { kind: ScriptKind::Sub, base, sub: operand, sup: Vec::new() },
    }
}

fn attach_script(base: Option<MNode>, upper: bool, operand: Arg, grouped: bool) -> MNode {
    let kind = if upper { Sign::Upper } else { Sign::Lower };
    let nucleus = match base {
        Some(MNode::Script { kind: ScriptKind::Sub, base, sub, .. }) if upper => {
            return MNode::Script { kind: ScriptKind::SubSup, base, sub, sup: operand };
        }
        Some(MNode::Script { kind: ScriptKind::Sup, base, sup, .. }) if !upper => {
            return MNode::Script { kind: ScriptKind::SubSup, base, sub: operand, sup };
        }
        Some(MNode::Delim { beg: None, end: None, mut elems, .. }) if grouped && elems.len() == 1 => elems.pop().unwrap_or_default(),
        value => value.into_iter().collect(),
    };
    script(kind, nucleus, operand)
}

fn separator(node: &MNode, glyph: &str) -> bool {
    matches!(node, MNode::Run(run) if run.text == glyph)
}

fn split_elements(input: impl IntoIterator<Item = MNode>, delimiter: &str) -> Vec<Arg> {
    let mut elements = Vec::new();
    let mut pending = Arg::new();
    for value in input {
        if separator(&value, delimiter) {
            elements.push(std::mem::take(&mut pending));
        } else {
            pending.push(value);
        }
    }
    elements.push(pending);
    elements
}

fn grid(matrix: bool, inner: Arg) -> MNode {
    let rows = split_elements(inner, "@");
    if matrix {
        MNode::Matrix { rows: rows.into_iter().map(|row| split_elements(row, "&")).collect(), col_jc: Vec::new() }
    } else {
        MNode::EqArr { rows }
    }
}

fn clean(nodes: Arg) -> Arg {
    let mut normalized = Arg::new();
    for node in nodes {
        if let MNode::Run(run) = node {
            if run.text != " " && run.text.chars().any(|ch| ch != PLACEHOLDER) {
                crate::math::append_run(&mut normalized, run);
            }
        } else {
            normalized.push(map_args(node, &clean));
        }
    }
    normalized
}

/// Apply a transformation to every direct argument, in reading order.
pub fn map_args(mut node: MNode, transform: &dyn Fn(Arg) -> Arg) -> MNode {
    let update = |arg: &mut Arg| *arg = transform(std::mem::take(arg));
    match &mut node {
        MNode::Run(_) => {}
        MNode::Frac { num, den, .. } => [num, den].into_iter().for_each(update),
        MNode::Script { base, sub, sup, .. } => [base, sub, sup].into_iter().for_each(update),
        MNode::Rad { deg, e, .. } => [deg, e].into_iter().for_each(update),
        MNode::Nary { sub, sup, e, .. } => [sub, sup, e].into_iter().for_each(update),
        MNode::Delim { elems, .. } | MNode::EqArr { rows: elems } => elems.iter_mut().for_each(update),
        MNode::Matrix { rows, .. } => rows.iter_mut().flatten().for_each(update),
        MNode::Func { name, e } => [name, e].into_iter().for_each(update),
        MNode::Lim { e, lim, .. } => [e, lim].into_iter().for_each(update),
        MNode::Acc { e, .. }
        | MNode::Bar { e, .. }
        | MNode::BorderBox { e, .. }
        | MNode::Boxed { e }
        | MNode::GroupChr { e, .. }
        | MNode::Phant { e, .. } => update(e),
    }
    node
}

#[cfg(test)]
mod tests {
    use super::{FUNCTION_NAMES, FUNCTIONS, MNode, function_word, parse};

    #[test]
    fn unmatched_explicit_open_uses_implicit_fence_recovery() {
        let nodes = parse("├x‖y");
        assert!(matches!(&nodes[..], [MNode::Delim { beg: None, end: Some('‖'), elems, .. }, MNode::Run(_)] if elems.len() == 1));
    }

    #[test]
    fn generated_functions_match_public_names_and_script_policy() {
        for &(name, beneath) in FUNCTIONS {
            assert_eq!(function_word(name), Some((name, beneath)));
            let nodes = parse(&format!("{name}_(k)"));
            if beneath {
                assert!(matches!(nodes.as_slice(), [MNode::Lim { upper: false, .. }]), "{name}: {nodes:?}");
            } else {
                assert!(matches!(nodes.as_slice(), [MNode::Script { .. }]), "{name}: {nodes:?}");
            }
        }
        assert!(FUNCTION_NAMES.is_sorted_by_key(|name| name.to_ascii_lowercase()));
        for unsupported in ["pr", "Sin", "limits", "erf", "arcctg"] {
            assert_eq!(function_word(unsupported), None);
        }
    }
}
