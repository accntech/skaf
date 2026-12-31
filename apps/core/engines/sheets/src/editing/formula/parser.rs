use super::{ERRORS, MAX_CELLS, Op, Program, Scalar, grid};
use crate::editing::session::NamedRange;

impl Program {
    #[cfg(test)]
    pub fn compile(
        source: &str,
        sheet: usize,
        sheets: &[String],
        budget: &mut usize,
    ) -> Option<Self> {
        Self::compile_with_names(source, sheet, sheets, &[], budget)
    }

    pub fn compile_with_names(
        source: &str,
        sheet: usize,
        sheets: &[String],
        names: &[NamedRange],
        budget: &mut usize,
    ) -> Option<Self> {
        if source.len() > 8192 {
            return None;
        }
        let mut p = Parser {
            rest: source.trim().strip_prefix('=').unwrap_or(source.trim()),
            sheet,
            sheets,
            names,
            code: vec![],
            remaining: (*budget).min(MAX_CELLS),
        };
        let parsed = p.expression(0, 0);
        *budget -= (*budget).min(MAX_CELLS) - p.remaining;
        parsed?;
        if !p.rest.trim().is_empty() {
            return None;
        }
        let mut dependencies = vec![];
        let mut dynamic = false;
        for op in &p.code {
            match op {
                Op::Reference((s, r, c), h, w) => {
                    for i in 0..*h as u32 {
                        for j in 0..*w as u32 {
                            dependencies.push((*s, r + i, c + j));
                        }
                    }
                }
                Op::Function(name, _)
                    if matches!(name.as_str(), "INDIRECT" | "OFFSET" | "SUMIF") =>
                {
                    dynamic = true
                }
                _ => {}
            }
        }
        dependencies.sort_unstable();
        dependencies.dedup();
        Some(Self {
            subtotal: p
                .code
                .iter()
                .any(|op| matches!(op,Op::Function(name,_) if name=="SUBTOTAL")),
            code: p.code,
            dependencies,
            dynamic,
        })
    }
}

pub(super) fn indirect(source: &str, sheet: usize, sheets: &[String]) -> Option<super::Arg> {
    let (key, height, width) = direct_reference(source, sheet, sheets)?;
    Some(super::Arg::range(key, height, width))
}

pub(in crate::editing) fn direct_reference(
    source: &str,
    sheet: usize,
    sheets: &[String],
) -> Option<(super::Address, usize, usize)> {
    let mut p = Parser {
        rest: source,
        sheet,
        sheets,
        names: &[],
        code: vec![],
        remaining: MAX_CELLS,
    };
    let Op::Reference(key, h, w) = p.reference()? else {
        return None;
    };
    p.rest.trim().is_empty().then_some((key, h, w))
}
struct Parser<'a> {
    rest: &'a str,
    sheets: &'a [String],
    names: &'a [NamedRange],
    sheet: usize,
    code: Vec<Op>,
    remaining: usize,
}

impl<'a> Parser<'a> {
    fn emit(&mut self, op: Op) -> Option<()> {
        let cost = if let Op::Reference(_, h, w) = &op {
            h.saturating_mul(*w)
        } else {
            1
        };
        if cost > self.remaining {
            self.remaining = 0;
            return None;
        }
        self.remaining -= cost;
        self.code.push(op);
        Some(())
    }
    fn eat(&mut self, s: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(tail) = self.rest.strip_prefix(s) {
            self.rest = tail;
            true
        } else {
            false
        }
    }
    fn token(&mut self) -> Option<&'a str> {
        self.rest = self.rest.trim_start();
        let len = self
            .rest
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'.'))
            .count();
        if len == 0 {
            return None;
        }
        let (word, tail) = self.rest.split_at(len);
        self.rest = tail;
        Some(word)
    }

    fn reference_endpoint(&mut self) -> Option<&'a str> {
        self.rest = self.rest.trim_start();
        if let Some(token) = self
            .rest
            .get(..5)
            .filter(|token| token.eq_ignore_ascii_case("#REF!"))
        {
            self.rest = &self.rest[token.len()..];
            Some(token)
        } else {
            self.token()
        }
    }

    fn reference(&mut self) -> Option<Op> {
        let (sheet, qualified) = if self.eat("'") {
            let mut name = String::new();
            loop {
                let (part, tail) = self.rest.split_once('\'')?;
                name.push_str(part);
                self.rest = tail;
                if !self.eat_quote() {
                    break;
                }
                name.push('\'');
            }
            if !self.eat("!") {
                return None;
            }
            (
                self.sheets
                    .iter()
                    .position(|s| s.eq_ignore_ascii_case(&name))?,
                true,
            )
        } else {
            let start = self.rest;
            if let Some(name) = self.token()
                && self.eat("!")
            {
                (
                    self.sheets
                        .iter()
                        .position(|s| s.eq_ignore_ascii_case(name))?,
                    true,
                )
            } else {
                self.rest = start;
                (self.sheet, false)
            }
        };
        let first = self.reference_endpoint()?;
        let paired = self.eat(":");
        let last = if paired {
            self.reference_endpoint()?
        } else {
            first
        };
        // A copied range can have one or two endpoints outside the grid. The
        // error is a value inside the expression and can propagate normally.
        if [first, last]
            .iter()
            .any(|endpoint| endpoint.eq_ignore_ascii_case("#REF!"))
        {
            return Some(Op::Constant(super::REF));
        }
        if !paired && grid::cell_ref(first).is_err() {
            let matches = |name: &&NamedRange| name.name.eq_ignore_ascii_case(first);
            let range = self
                .names
                .iter()
                .filter(matches)
                .find(|r| r.scope == Some(sheet))
                .or_else(|| {
                    (!qualified)
                        .then(|| {
                            self.names
                                .iter()
                                .filter(matches)
                                .find(|r| r.scope.is_none())
                        })
                        .flatten()
                })?;
            let (_, row, column) = range.first_cell;
            let (_, end, right) = range.last_cell;
            return Some(Op::Reference(
                range.first_cell,
                (end - row + 1) as usize,
                (right - column + 1) as usize,
            ));
        }
        let ((r, c), (end, right)) = if paired
            && first
                .trim_start_matches('$')
                .bytes()
                .all(|c| c.is_ascii_digit())
        {
            let row = |s: &str| {
                grid::coordinate(
                    s.strip_prefix('$')
                        .unwrap_or(s)
                        .parse::<u32>()
                        .ok()?
                        .checked_sub(1)?,
                    0,
                )
                .ok()
            };
            (row(first)?, (row(last)?.0, 16383))
        } else {
            (grid::cell_ref(first).ok()?, grid::cell_ref(last).ok()?)
        };
        Some(Op::Reference(
            (sheet, r.min(end), c.min(right)),
            (end.abs_diff(r) + 1) as usize,
            (right.abs_diff(c) + 1) as usize,
        ))
    }
    fn eat_quote(&mut self) -> bool {
        if let Some(rest) = self.rest.strip_prefix('\'') {
            self.rest = rest;
            true
        } else {
            false
        }
    }
    fn expression(&mut self, min: u8, depth: usize) -> Option<()> {
        if depth > 48 {
            return None;
        }
        if self.eat("(") {
            self.expression(0, depth + 1)?;
            if !self.eat(")") {
                return None;
            }
        } else if self.eat("-") {
            self.expression(7, depth + 1)?;
            self.emit(Op::Unary("-"))?;
        } else if self.eat("+") {
            self.expression(7, depth + 1)?;
            self.emit(Op::Unary("+"))?;
        } else if self.eat("\"") {
            let mut text = String::new();
            loop {
                let (part, tail) = self.rest.split_once('"')?;
                text.push_str(part);
                self.rest = tail;
                if let Some(rest) = tail.strip_prefix('"') {
                    text.push('"');
                    self.rest = rest
                } else {
                    break;
                }
            }
            self.emit(Op::Constant(Scalar::Text(text)))?;
        } else if self.rest.starts_with('#') {
            let start = self.rest;
            let e = ERRORS.into_iter().find(|e| {
                self.rest
                    .get(..e.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(e))
            })?;
            self.rest = &self.rest[e.len()..];
            if e == "#REF!" && self.rest.trim_start().starts_with(':') {
                self.rest = start;
                let reference = self.reference()?;
                self.emit(reference)?;
            } else {
                self.emit(Op::Constant(Scalar::Error(e)))?;
            }
        } else if self.rest.starts_with('\'') {
            let key = self.reference()?;
            self.emit(key)?;
        } else {
            let start = self.rest;
            let word = self.token()?;
            if self.eat("(") {
                self.function(&word.to_ascii_uppercase(), depth + 1)?;
            } else if self.rest.starts_with([':', '!']) {
                self.rest = start;
                let key = self.reference()?;
                self.emit(key)?;
            } else if word.eq_ignore_ascii_case("TRUE") || word.eq_ignore_ascii_case("FALSE") {
                self.emit(Op::Constant(Scalar::Boolean(
                    word.eq_ignore_ascii_case("TRUE"),
                )))?;
            } else if word.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
                let mut number = word;
                if word.ends_with(['e', 'E']) && self.rest.starts_with(['+', '-']) {
                    self.rest = &self.rest[1..];
                    self.token()?;
                    number = &start[..start.len() - self.rest.len()];
                }
                let n = number.parse::<f64>().ok()?;
                if !n.is_finite() {
                    return None;
                }
                self.emit(Op::Constant(Scalar::Number(n)))?;
            } else {
                self.rest = start;
                let key = self.reference()?;
                self.emit(key)?;
            }
        }
        loop {
            self.rest = self.rest.trim_start();
            if min <= 6 && self.eat("%") {
                self.emit(Op::Unary("%"))?;
                continue;
            }
            let Some((op, level)) = [
                ("<>", 1),
                ("<=", 1),
                (">=", 1),
                ("=", 1),
                ("<", 1),
                (">", 1),
                ("&", 2),
                ("+", 3),
                ("-", 3),
                ("*", 4),
                ("/", 4),
                ("^", 5),
            ]
            .into_iter()
            .find(|(op, level)| *level >= min && self.rest.starts_with(op)) else {
                break;
            };
            self.rest = &self.rest[op.len()..];
            self.expression(level + 1, depth + 1)?;
            self.emit(Op::Binary(op))?;
        }
        Some(())
    }
    fn function(&mut self, name: &str, depth: usize) -> Option<()> {
        let name = name.strip_prefix("_XLFN.").unwrap_or(name);
        if matches!(name, "IF" | "CHOOSE") {
            return self.selection(name == "IF", depth);
        }
        let mut n = 0;
        if !self.eat(")") {
            loop {
                if self.rest.trim_start().starts_with([',', ')']) {
                    self.emit(Op::Missing)?;
                } else {
                    self.expression(0, depth)?;
                }
                n += 1;
                if n > 255 {
                    return None;
                }
                if self.eat(")") {
                    break;
                }
                if !self.eat(",") {
                    return None;
                }
            }
        }
        self.emit(Op::Function(name.to_owned(), n))
    }

    // Use forward jumps so unselected expressions cannot create dependencies,
    // cause false cycles, or consume the range budget.
    fn selection(&mut self, logical: bool, depth: usize) -> Option<()> {
        self.expression(0, depth)?;
        let selector = self.code.len();
        self.emit(Op::Missing)?;
        let mut starts = Vec::new();
        while self.eat(",") {
            if starts.len() >= if logical { 2 } else { 254 } {
                return None;
            }
            starts.push(self.code.len());
            if self.rest.trim_start().starts_with([',', ')']) {
                self.emit(Op::Constant(Scalar::Number(0.)))?;
            } else {
                self.expression(0, depth)?;
            }
            self.emit(Op::Jump(0))?;
        }
        if starts.is_empty() || !self.eat(")") {
            return None;
        }
        let end = self.code.len();
        for after in starts.iter().skip(1).copied().chain([end]) {
            self.code[after - 1] = Op::Jump(end);
        }
        self.code[selector] = Op::Select {
            logical,
            starts,
            end,
        };
        Some(())
    }
}
