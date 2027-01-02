use super::{ERRORS, MAX_CELLS, Op, Program, Scalar, grid, gridcraft};
use crate::editing::session::NamedRange;
use gridcraft_engine::formula::{Expr, RefKind, SheetSel};

impl Program {
    pub fn compile_array(
        source: &str,
        sheet: usize,
        names: &[gridcraft_engine::model::DefinedName],
        budget: &mut usize,
    ) -> Option<Self> {
        if source.len() > 8192 {
            return None;
        }
        let expr = gridcraft::parse(source)?;
        if !gridcraft::calls_available(&expr, names, sheet) {
            return None;
        }
        *budget = budget.checked_sub(source.len())?;
        Some(Self {
            dependencies: Vec::new(),
            dynamic: true,
            subtotal: expr.functions().contains(&"SUBTOTAL"),
            code: Vec::new(),
            extended: Some(expr),
        })
    }

    #[cfg(test)]
    pub fn compile(
        source: &str,
        sheet: usize,
        sheets: &[String],
        budget: &mut usize,
    ) -> Option<Self> {
        Self::compile_with_names(source, sheet, sheets, &[], budget)
    }

    #[cfg(test)]
    pub fn compile_with_names(
        source: &str,
        sheet: usize,
        sheets: &[String],
        names: &[NamedRange],
        budget: &mut usize,
    ) -> Option<Self> {
        Self::compile_with_metadata(source, sheet, sheets, names, &[], budget)
    }

    pub fn compile_with_metadata(
        source: &str,
        sheet: usize,
        sheets: &[String],
        names: &[NamedRange],
        formula_names: &[gridcraft_engine::model::DefinedName],
        budget: &mut usize,
    ) -> Option<Self> {
        if source.len() > 8192 {
            return None;
        }
        let mut native_budget = *budget;
        let native = Self::compile_native(source, sheet, sheets, names, &mut native_budget);
        if native.as_ref().is_some_and(|p| {
            let has_area = p.code.iter().any(|op| matches!(op, Op::Reference(_, rows, cols) if *rows > 1 || *cols > 1));
            let need_array = has_area && (p.code.len() == 1 || p.code.iter().any(|op| matches!(op, Op::Binary(_) | Op::Unary(_))));
            !need_array && p.code.iter().all(|op| match op {
                Op::Function(name, _) => native_function(name),
                _ => true,
            })
        }) {
            *budget = native_budget;
            return native;
        }
        if let Some(expr) = gridcraft::parse(source)
            && gridcraft::calls_available(&expr, formula_names, sheet)
        {
            let mut extended = area_operand(&expr);
            let mut subtotal = false;
            let mut nodes = 0;
            expr.walk(&mut |node| {
                nodes += 1;
                extended |= match node {
                    Expr::Name(name) => name.contains('!') || table_or_defined_name(name) || formula_names.iter().any(|entry| {
                        entry.name.eq_ignore_ascii_case(name)
                    }) || names.iter().any(|entry| entry.name.eq_ignore_ascii_case(name)),
                    Expr::Call(name, _) => !native_function(name),
                    Expr::Ref(reference) => {
                        matches!(reference.sheet, SheetSel::Span(..))
                            || matches!(&reference.sheet, SheetSel::Named(name) if crate::editing::external_links::is_external(name))
                            || matches!(reference.kind, RefKind::Rows(..) | RefKind::Cols(..))
                            || matches!(reference.kind, RefKind::Range(a, b) if (a.row == b.row || a.col == b.col) && reference.range().count() > MAX_CELLS as u64)
                    }
                    Expr::Struct(_) | Expr::Array(_) | Expr::Invoke(..) => true,
                    Expr::Unary(op, arg) => area_operand(arg) || matches!(op, gridcraft_engine::formula::UnOp::At | gridcraft_engine::formula::UnOp::Spill | gridcraft_engine::formula::UnOp::Trim(_)),
                    Expr::Binary(op, left, right) => area_operand(left) || area_operand(right) || matches!(op, gridcraft_engine::formula::BinOp::Union | gridcraft_engine::formula::BinOp::Intersect),
                    _ => false,
                };
                subtotal |= matches!(node, Expr::Call(name, _) if name == "SUBTOTAL");
            });
            if extended && nodes <= MAX_CELLS {
                *budget = budget.checked_sub(nodes)?;
                return Some(Self {
                    dependencies: native.map_or_else(Vec::new, |p| p.dependencies),
                    dynamic: true,
                    subtotal,
                    code: Vec::new(),
                    extended: Some(expr),
                });
            }
        }
        *budget = native_budget;
        native
    }

    fn compile_native(
        source: &str,
        sheet: usize,
        sheets: &[String],
        names: &[NamedRange],
        budget: &mut usize,
    ) -> Option<Self> {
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
            extended: None,
        })
    }
}

fn area_operand(mut expr: &Expr) -> bool {
    while let Expr::Paren(inner) = expr {
        expr = inner;
    }
    matches!(expr, Expr::Ref(reference) if !matches!(reference.kind, RefKind::Cell(_)))
}

fn table_or_defined_name(name: &str) -> bool {
    let without_column = name.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    !name.contains('$') && (without_column.is_empty() || !without_column.bytes().all(|b| b.is_ascii_digit()) || name.len() - without_column.len() > 3)
}

// Keep the spreadsheet's existing coercions, implicit intersection, and cache semantics
// for formulas the original evaluator already handles. INDIRECT uses Gridcraft for its
// R1C1 and whole-column forms.
fn native_function(name: &str) -> bool {
    matches!(name,
        "ABS" | "ACOS" | "ACOSH" | "ADDRESS" | "AND" | "ASIN" | "ASINH" | "ATAN" | "ATAN2"
        | "ATANH" | "AVEDEV" | "AVERAGE" | "AVERAGEA" | "CEILING" | "CHAR" | "CLEAN" | "COLUMN"
        | "COLUMNS" | "COMBIN" | "CONCATENATE" | "COS" | "COSH" | "COUNT" | "COUNTA"
        | "COUNTBLANK" | "COUNTIF" | "DATE" | "DAY" | "DAYS360" | "DEGREES" | "DEVSQ" | "DOLLAR"
        | "ERROR.TYPE" | "EVEN" | "EXACT" | "EXP" | "FACT" | "FALSE" | "FIND" | "FLOOR" | "FV"
        | "HLOOKUP" | "HOUR" | "HYPERLINK" | "INDEX" | "INT" | "IRR" | "ISBLANK" | "ISERR"
        | "ISERROR" | "ISLOGICAL" | "ISNA" | "ISNONTEXT" | "ISNUMBER" | "ISREF" | "ISTEXT"
        | "LARGE" | "LEFT" | "LEN" | "LN" | "LOG" | "LOG10" | "LOOKUP" | "LOWER" | "MATCH"
        | "MAX" | "MAXA" | "MEDIAN" | "MID" | "MIN" | "MINA" | "MINUTE" | "MOD" | "MODE"
        | "MODE.SNGL" | "MONTH" | "NA" | "NOT" | "NPER" | "NPV" | "ODD" | "OFFSET" | "OR"
        | "PI" | "PMT" | "POISSON" | "POISSON.DIST" | "POWER" | "PRODUCT" | "PV" | "RADIANS"
        | "RATE" | "REPLACE" | "RIGHT" | "ROUND" | "ROUNDDOWN" | "ROUNDUP" | "ROW" | "ROWS"
        | "SEARCH" | "SECOND" | "SIGN" | "SIN" | "SINH" | "SMALL" | "SQRT" | "STDEV" | "STDEV.P"
        | "STDEV.S" | "STDEVA" | "STDEVP" | "STDEVPA" | "SUBSTITUTE" | "SUBTOTAL" | "SUM"
        | "SUMIF" | "SUMPRODUCT" | "SUMSQ" | "SUMX2MY2" | "SUMX2PY2" | "SUMXMY2" | "T" | "TAN"
        | "TANH" | "TEXT" | "TIME" | "TRIM" | "TRUE" | "TRUNC" | "UPPER" | "VALUE" | "VAR"
        | "VAR.P" | "VAR.S" | "VARA" | "VARP" | "VARPA" | "VLOOKUP" | "YEAR" | "CHOOSE" | "IF"
    )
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
