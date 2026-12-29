use super::{Arg, Scalar, VALUE};
use std::cmp::Ordering;

#[derive(Clone, Copy)]
enum Operator {
    Equal,
    Unequal,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
}

impl Operator {
    fn test(self, ordering: Ordering) -> bool {
        match self {
            Self::Equal => ordering.is_eq(),
            Self::Unequal => ordering.is_ne(),
            Self::Less => ordering.is_lt(),
            Self::Greater => ordering.is_gt(),
            Self::LessEqual => ordering.is_le(),
            Self::GreaterEqual => ordering.is_ge(),
        }
    }
}

enum Token {
    Any,
    One,
    Char(char),
}

fn pattern(text: &str) -> Vec<Token> {
    let mut chars = text.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        tokens.push(match c {
            '*' => Token::Any,
            '?' => Token::One,
            '~' => Token::Char(
                chars
                    .next_if(|c| matches!(c, '*' | '?' | '~'))
                    .unwrap_or('~'),
            ),
            _ => Token::Char(c),
        });
    }
    tokens
}

fn matches_pattern(tokens: &[Token], text: &str) -> bool {
    let chars: Vec<_> = text.chars().collect();
    let (mut i, mut j) = (0, 0);
    let mut last_star = None;
    while i < chars.len() {
        match tokens.get(j) {
            Some(Token::Any) => {
                j += 1;
                last_star = Some((j, i));
            }
            Some(Token::One) => {
                j += 1;
                i += 1;
            }
            Some(Token::Char(c)) if *c == chars[i] => {
                j += 1;
                i += 1;
            }
            _ => {
                let Some((restart, consumed)) = last_star else {
                    return false;
                };
                i = consumed + 1;
                j = restart;
                last_star = Some((restart, i));
            }
        }
    }
    tokens[j..].iter().all(|token| matches!(token, Token::Any))
}

enum Operand {
    Number(f64),
    Bool(bool),
    Error(String),
    Text(String, Vec<Token>),
}

struct Criteria {
    operator: Operator,
    operand: Operand,
}

impl Criteria {
    fn parse(value: &Scalar) -> Result<Self, Scalar> {
        let mut operator = Operator::Equal;
        let operand = match value {
            Scalar::Number(number) => Operand::Number(*number),
            Scalar::Boolean(boolean) => Operand::Bool(*boolean),
            Scalar::Error(error) => Operand::Error(error.to_string()),
            Scalar::Blank => Operand::Number(0.),
            Scalar::Unknown => return Err(Scalar::Unknown),
            Scalar::Text(text) => {
                let mut rest = text.as_str();
                for (prefix, op) in [
                    ("<>", Operator::Unequal),
                    ("<=", Operator::LessEqual),
                    (">=", Operator::GreaterEqual),
                    ("<", Operator::Less),
                    (">", Operator::Greater),
                    ("=", Operator::Equal),
                ] {
                    if let Some(tail) = text.strip_prefix(prefix) {
                        operator = op;
                        rest = tail;
                        break;
                    }
                }
                if let Ok(number) = rest.parse::<f64>() {
                    Operand::Number(number)
                } else if rest.eq_ignore_ascii_case("TRUE") || rest.eq_ignore_ascii_case("FALSE") {
                    Operand::Bool(rest.eq_ignore_ascii_case("TRUE"))
                } else if matches!(
                    rest.to_ascii_uppercase().as_str(),
                    "#N/A" | "#VALUE!" | "#DIV/0!" | "#REF!" | "#NUM!" | "#NAME?" | "#NULL!"
                ) {
                    Operand::Error(rest.to_ascii_uppercase())
                } else {
                    let rest = rest.to_lowercase();
                    let tokens = pattern(&rest);
                    Operand::Text(rest, tokens)
                }
            }
        };
        Ok(Self { operator, operand })
    }

    fn accepts(&self, value: &Scalar) -> Result<bool, Scalar> {
        if *value == Scalar::Unknown {
            return Err(Scalar::Unknown);
        }
        let equality = matches!(self.operator, Operator::Equal | Operator::Unequal);
        let ordering = match (&self.operand, value) {
            (Operand::Number(n), Scalar::Number(v)) => v.partial_cmp(n),
            (Operand::Number(n), Scalar::Text(s)) if equality => {
                s.parse::<f64>().ok().and_then(|v| v.partial_cmp(n))
            }
            (Operand::Bool(b), Scalar::Boolean(v)) => Some(v.cmp(b)),
            (Operand::Error(e), Scalar::Error(v)) => Some((*v).cmp(e)),
            (Operand::Text(s, _), Scalar::Blank) if s.is_empty() => Some(Ordering::Equal),
            (Operand::Text(s, tokens), Scalar::Text(v)) => {
                let v = v.to_lowercase();
                if equality {
                    Some(if matches_pattern(tokens, &v) {
                        Ordering::Equal
                    } else {
                        Ordering::Less
                    })
                } else {
                    Some(v.cmp(s))
                }
            }
            _ => None,
        };
        Ok(match ordering {
            Some(ordering) => self.operator.test(ordering),
            None => matches!(self.operator, Operator::Unequal) && !matches!(value, Scalar::Blank),
        })
    }
}

pub(super) fn conditional(name: &str, args: &[Arg]) -> Scalar {
    let (range, condition, sum_range) = match args {
        [range, condition] => (range, condition, range),
        [range, condition, sum_range] if name == "SUMIF" => (range, condition, sum_range),
        _ => return VALUE,
    };
    if !range.is_ref() || !sum_range.is_ref() {
        return VALUE;
    }
    let condition = match Criteria::parse(condition.scalar()) {
        Ok(condition) => condition,
        Err(error) => return error,
    };
    let mut sum = 0.;
    for (index, value) in range.values.iter().enumerate() {
        match condition.accepts(value) {
            Ok(false) => continue,
            Err(error) => return error,
            Ok(true) => {}
        }
        if name == "COUNTIF" {
            sum += 1.;
        } else {
            match sum_range.values.get(index) {
                Some(Scalar::Number(x)) => sum += x,
                Some(error @ (Scalar::Error(_) | Scalar::Unknown)) => return error.clone(),
                None => return Scalar::Error("#REF!"),
                _ => {}
            }
        }
    }
    Scalar::finite(sum)
}
