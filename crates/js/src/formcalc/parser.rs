use super::ast::{Expr, Idx, Stmt};
use super::lexer::{Tok, Token, lex};
use super::{Func, MAX_CHAIN, MAX_PARSE_DEPTH, Rc};

struct Parser {
    toks: Vec<Token>,
    at: usize,
    depth: usize,
    /// Operators and accessors chained so far in the expression being parsed.
    chain: usize,
}

fn kw(t: &Tok, word: &str) -> bool {
    matches!(t, Tok::Ident(s) if s.eq_ignore_ascii_case(word))
}

impl Parser {
    fn peek(&self) -> &Tok {
        self.toks.get(self.at).map_or(&Tok::Eof, |t| &t.tok)
    }

    fn line(&self) -> usize {
        self.toks.get(self.at).map_or(0, |t| t.line)
    }

    fn next(&mut self) -> Tok {
        let Some(token) = self.toks.get_mut(self.at) else { return Tok::Eof };
        let t = std::mem::replace(&mut token.tok, Tok::Eof);
        self.at += 1;
        t
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Tok::Op(o) if *o == op)
    }

    fn eat_op(&mut self, op: &str) -> bool {
        if self.is_op(op) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect_op(&mut self, op: &str) -> Result<(), String> {
        let consumed = self.eat_op(op);
        self.expected(consumed, op)
    }

    fn expected(&self, ok: bool, word: &str) -> Result<(), String> {
        ok.then_some(()).ok_or_else(|| format!("line {}: expected {word}", self.line()))
    }

    fn eat_kw(&mut self, word: &str) -> bool {
        if kw(self.peek(), word) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect_kw(&mut self, word: &str) -> Result<(), String> {
        let consumed = self.eat_kw(word);
        self.expected(consumed, word)
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Tok::Newline) {
            self.at += 1;
        }
    }

    fn enter(&mut self) -> Result<(), String> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Err("the script is nested too deeply".into());
        }
        self.depth += 1;
        Ok(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// One more link in an operator or accessor chain.
    fn link(&mut self) -> Result<(), String> {
        if self.chain >= MAX_CHAIN {
            return Err(format!("line {}: an expression is too long", self.line()));
        }
        self.chain += 1;
        Ok(())
    }

    /// Statements up to one of `enders` (not consumed).
    fn block(&mut self, enders: &[&str]) -> Result<Vec<Stmt>, String> {
        self.enter()?;
        let mut body = Vec::new();
        let parsed = loop {
            self.skip_newlines();
            if matches!(self.peek(), Tok::Eof) || matches!(self.peek(),Tok::Ident(word) if enders.iter().any(|term|word.eq_ignore_ascii_case(term))) {
                break Ok(body);
            }
            match self.statement() {
                Ok(statement) => body.push(statement),
                Err(error) => break Err(error),
            }
        };
        self.leave();
        parsed
    }

    fn statement(&mut self) -> Result<Stmt, String> {
        const HEADS: [&str; 12] = ["var", "if", "while", "for", "foreach", "func", "return", "break", "continue", "exit", "throw", "do"];
        let line = self.line();
        let head = match self.peek() {
            Tok::Ident(name) => HEADS.iter().copied().find(|k| name.eq_ignore_ascii_case(k)),
            _ => None,
        };
        let Some(head) = head else {
            let first = self.top_expr()?;
            return if self.eat_op("=") { Ok(Stmt::Assign(first, self.top_expr()?)) } else { Ok(Stmt::Expr(first)) };
        };
        self.at += 1;
        let identifier = |parser: &mut Self, description: &str| match parser.next() {
            Tok::Ident(n) => Ok(n),
            _ => Err(format!("line {line}: expected {description}")),
        };
        Ok(match head {
            "var" => {
                let name = identifier(self, "a name after var")?;
                let init = self.eat_op("=").then(|| self.top_expr()).transpose()?;
                Stmt::Var(name, init)
            }
            "if" => {
                let mut arms = Vec::new();
                loop {
                    let condition = self.top_expr()?;
                    self.expect_kw("then")?;
                    arms.push((condition, self.block(&["elseif", "else", "endif"])?));
                    if !self.eat_kw("elseif") {
                        break;
                    }
                }
                let otherwise = self.eat_kw("else").then(|| self.block(&["endif"])).transpose()?;
                self.expect_kw("endif")?;
                Stmt::If(arms, otherwise)
            }
            "while" => {
                let condition = self.top_expr()?;
                Stmt::While(condition, self.do_body("endwhile")?)
            }
            "for" => {
                let var = identifier(self, "a variable after for")?;
                self.expect_op("=")?;
                let from = self.top_expr()?;
                let up = self.eat_kw("upto");
                if !up && !self.eat_kw("downto") {
                    return Err(format!("line {line}: expected upto or downto"));
                }
                let to = self.top_expr()?;
                let step = self.eat_kw("step").then(|| self.top_expr()).transpose()?;
                Stmt::For { var, from, to, up, step, body: self.do_body("endfor")? }
            }
            "foreach" => {
                let var = identifier(self, "a variable after foreach")?;
                self.expect_kw("in")?;
                let list = self.parameters(Self::top_expr)?;
                Stmt::Foreach { var, list, body: self.do_body("endfor")? }
            }
            "func" => {
                let name = identifier(self, "a name after func")?;
                let params = self.parameters(|p| identifier(p, "a parameter name"))?;
                let body = self.do_body("endfunc")?;
                Stmt::Func { name, f: Rc::new(Func { params, body }) }
            }
            "return" => Stmt::Return((!matches!(self.peek(), Tok::Newline | Tok::Eof)).then(|| self.top_expr()).transpose()?),
            "break" => Stmt::Break,
            "continue" => Stmt::Continue,
            "exit" => Stmt::Exit,
            "throw" => Stmt::Throw(self.top_expr()?),
            _ => {
                let body = self.block(&["end"])?;
                self.expect_kw("end")?;
                Stmt::If(vec![(Expr::Num(1.0), body)], None)
            }
        })
    }

    fn do_body(&mut self, end: &str) -> Result<Vec<Stmt>, String> {
        self.expect_kw("do")?;
        let body = self.block(&[end])?;
        self.expect_kw(end)?;
        Ok(body)
    }

    fn parameters<T>(&mut self, mut read: impl FnMut(&mut Self) -> Result<T, String>) -> Result<Vec<T>, String> {
        self.expect_op("(")?;
        let mut values = Vec::new();
        if !self.eat_op(")") {
            loop {
                values.push(read(self)?);
                if !self.eat_op(",") {
                    break;
                }
            }
            self.expect_op(")")?;
        }
        Ok(values)
    }

    /// An expression that starts a tree of its own (a condition, a bound, a statement's
    /// expression): its operator chain is counted from zero, whatever came before it.
    fn top_expr(&mut self) -> Result<Expr, String> {
        self.chain = 0;
        self.expr()
    }

    fn expr(&mut self) -> Result<Expr, String> {
        self.enter()?;
        let e = self.binary(1);
        self.leave();
        e
    }

    /// Precedence climbing recurses only for the five distinct precedence levels.
    fn binary(&mut self, minimum: u8) -> Result<Expr, String> {
        let mut left = self.unary()?;
        while let Some((operator, priority)) = infix(self.peek()) {
            if priority < minimum {
                break;
            }
            self.at += 1;
            self.link()?;
            let right = self.binary(priority + 1)?;
            left = Expr::Bin(operator, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        let outer = self.depth;
        let mut prefixes = Vec::new();
        loop {
            self.enter()?;
            if self.eat_op("-") {
                prefixes.push(false);
            } else if self.eat_kw("not") || self.eat_kw("!") {
                prefixes.push(true);
            } else if !self.eat_op("+") {
                break;
            }
        }
        let mut value = self.postfix()?;
        self.depth = outer;
        for negate_boolean in prefixes.into_iter().rev() {
            let child = Box::new(value);
            value = if negate_boolean { Expr::Not(child) } else { Expr::Neg(child) };
        }
        Ok(value)
    }

    fn postfix(&mut self) -> Result<Expr, String> {
        let mut value = self.primary()?;
        while let Tok::Op(marker @ ("." | ".." | "[" | "(")) = *self.peek() {
            self.link()?;
            self.at += 1;
            let receiver = Box::new(value);
            value = match marker {
                "." | ".." => {
                    let Tok::Ident(name) = self.next() else {
                        return Err(format!("line {}: expected a name after {marker}", self.line()));
                    };
                    if marker == "." { Expr::Member(receiver, name) } else { Expr::Descend(receiver, name) }
                }
                "[" => Expr::Index(receiver, self.subscript()?),
                _ => {
                    let mut arguments = Vec::new();
                    self.skip_newlines();
                    if !self.eat_op(")") {
                        loop {
                            arguments.push(self.expr()?);
                            self.skip_newlines();
                            if self.eat_op(")") {
                                break;
                            }
                            self.expect_op(",").map_err(|_| format!("line {}: expected )", self.line()))?;
                            self.skip_newlines();
                        }
                    }
                    Expr::Call(receiver, arguments)
                }
            };
        }
        Ok(value)
    }

    fn subscript(&mut self) -> Result<Idx, String> {
        let relative = match &self.toks[self.at..] {
            [Token { tok: Tok::Op(sign @ ("+" | "-")), .. }, Token { tok: Tok::Num(n), .. }, Token { tok: Tok::Op("]"), .. }, ..]
                if (0.0..1e6).contains(n) =>
            {
                Some(if *sign == "-" { -(*n as i64) } else { *n as i64 })
            }
            _ => None,
        };
        let index = if let Some(offset) = relative {
            self.at += 2;
            Idx::Rel(offset)
        } else if self.eat_op("*") {
            Idx::All
        } else {
            Idx::Abs(Box::new(self.expr()?))
        };
        self.expect_op("]")?;
        Ok(index)
    }

    fn primary(&mut self) -> Result<Expr, String> {
        const CONSTANTS: [(&str, f64); 4] = [("nan", f64::NAN), ("infinity", f64::INFINITY), ("true", 1.0), ("false", 0.0)];
        let line = self.line();
        Ok(match self.next() {
            Tok::Num(number) => Expr::Num(number),
            Tok::Str(literal) => Expr::Str(literal),
            Tok::Ident(name) => {
                if name.eq_ignore_ascii_case("null") {
                    Expr::Null
                } else if let Some((_, number)) = CONSTANTS.iter().find(|(word, _)| name.eq_ignore_ascii_case(word)) {
                    Expr::Num(*number)
                } else {
                    Expr::Ident(name)
                }
            }
            Tok::Op("(") => {
                self.skip_newlines();
                let nested = self.expr()?;
                self.skip_newlines();
                self.expect_op(")")?;
                nested
            }
            unexpected => return Err(format!("line {line}: unexpected {unexpected}")),
        })
    }
}

fn infix(token: &Tok) -> Option<(&'static str, u8)> {
    const KEYWORDS: [(&str, &str); 8] = [("or", "|"), ("and", "&"), ("eq", "=="), ("ne", "<>"), ("lt", "<"), ("gt", ">"), ("le", "<="), ("ge", ">=")];
    let symbol = match token {
        Tok::Op(op) => *op,
        Tok::Ident(word) => KEYWORDS.iter().find(|(key, _)| word.eq_ignore_ascii_case(key))?.1,
        _ => return None,
    };
    let priority = match symbol {
        "|" => 1,
        "&" => 2,
        "==" | "<>" | "<=" | ">=" | "<" | ">" => 3,
        "+" | "-" => 4,
        "*" | "/" => 5,
        _ => return None,
    };
    Some((symbol, priority))
}

impl std::fmt::Display for Tok {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Num(v) => write!(out, "number {v}"),
            Self::Ident(v) => out.write_str(v),
            Self::Str(v) => write!(out, "string {v:?}"),
            Self::Op(v) => write!(out, "{v:?}"),
            Self::Newline => out.write_str("end of line"),
            Self::Eof => out.write_str("end of script"),
        }
    }
}

pub(super) fn parse(src: &str) -> Result<Vec<Stmt>, String> {
    let mut parser = Parser { toks: lex(src)?, depth: 0, chain: 0, at: 0 };
    let statements = parser.block(&[])?;
    if !matches!(parser.peek(), Tok::Eof) {
        return Err(format!("line {}: unexpected {}", parser.line(), parser.peek()));
    }
    Ok(statements)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unary_not_does_not_swallow_following_bang() {
        assert_eq!(parse("not !1"), Ok(vec![Stmt::Expr(Expr::Not(Box::new(Expr::Not(Box::new(Expr::Num(1.0))))))]));
        assert_eq!(parse("not !flag"), Ok(vec![Stmt::Expr(Expr::Not(Box::new(Expr::Not(Box::new(Expr::Ident("flag".into()))))))]));
        assert_eq!(parse("!!1"), Ok(vec![Stmt::Expr(Expr::Not(Box::new(Expr::Not(Box::new(Expr::Num(1.0))))))]));
    }

    #[test]
    fn string_literals_decode_xfa_unicode_escapes_and_keep_other_backslashes() {
        assert_eq!(parse(r#""\u0041\u20ac\U00000042\U0001F600""#), Ok(vec![Stmt::Expr(Expr::Str("A\u{20ac}B\u{1F600}".into()))]));
        assert_eq!(parse(r#""\uD83D\uDE00""#), Ok(vec![Stmt::Expr(Expr::Str("\u{1F600}".into()))]));
        assert_eq!(parse(r#""C:\temp\new\u12""#), Ok(vec![Stmt::Expr(Expr::Str(r"C:\temp\new\u12".into()))]));
    }

    #[test]
    fn number_literals_stop_before_second_dot_for_member_access() {
        assert_eq!(parse("1.5.rawValue"), Ok(vec![Stmt::Expr(Expr::Member(Box::new(Expr::Num(1.5)), "rawValue".into()))]));
        assert_eq!(parse("1.rawValue"), Ok(vec![Stmt::Expr(Expr::Member(Box::new(Expr::Num(1.0)), "rawValue".into()))]));
        assert_eq!(parse("1.e2foo"), Ok(vec![Stmt::Expr(Expr::Member(Box::new(Expr::Num(1.0)), "e2foo".into()))]));
        assert_eq!(parse("1.e2"), Ok(vec![Stmt::Expr(Expr::Num(100.0))]));
        assert!(parse("1.2.3").is_err(), "a second decimal point followed by digits is a bad number");
    }
}
