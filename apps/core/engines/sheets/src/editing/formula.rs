//! Compile workbook formulas into bounded stack programs. References stay lazy
//! until an operator asks for a scalar or a function requests a rectangle.
use super::grid;
use std::cmp::Ordering;

pub(super) mod gridcraft;
mod lookup;
mod math;
mod parser;
pub(super) use parser::direct_reference;
pub(super) mod shared;
mod stats;
mod text;

pub(super) type Address = (usize, u32, u32);
const VALUE: Scalar = Scalar::Error("#VALUE!");
const REF: Scalar = Scalar::Error("#REF!");
const NA: Scalar = Scalar::Error("#N/A");
const ERRORS: [&str; 8] = [
    "#NULL!",
    "#DIV/0!",
    "#VALUE!",
    "#REF!",
    "#NAME?",
    "#NUM!",
    "#N/A",
    "#GETTING_DATA",
];
pub(super) const MAX_CELLS: usize = 65_536;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Scalar {
    Number(f64),
    Boolean(bool),
    Blank,
    Text(String),
    Error(&'static str),
    Unknown,
}
impl Scalar {
    pub(super) fn error(text: &str) -> Self {
        ERRORS
            .iter()
            .find(|s| s.eq_ignore_ascii_case(text))
            .map_or_else(|| {
                gridcraft_engine::core::CellError::parse(text)
                    .map_or(Self::Unknown, |error| Self::Error(error.as_str()))
            }, |s| Self::Error(s))
    }
    fn numeric(&self) -> Result<f64, Self> {
        match self {
            Self::Number(n) => Ok(*n),
            Self::Boolean(b) => Ok(f64::from(*b)),
            Self::Blank => Ok(0.),
            Self::Text(s) => text::parse_number(s),
            other => Err(other.clone()),
        }
    }
    fn finite(n: f64) -> Self {
        if n.is_finite() {
            Self::Number(n)
        } else {
            Self::Error("#NUM!")
        }
    }
    fn logical(&self) -> Result<bool, Self> {
        match self {
            Self::Text(s) if s.eq_ignore_ascii_case("true") => Ok(true),
            Self::Text(s) if s.eq_ignore_ascii_case("false") => Ok(false),
            Self::Text(_) => Err(VALUE),
            _ => Ok(self.numeric()? != 0.),
        }
    }
    pub(super) fn text_len(&self) -> usize {
        if let Self::Text(s) = self { s.len() } else { 0 }
    }
}
#[derive(Debug, Clone)]
struct Arg {
    values: Vec<Scalar>,
    reference: Option<Address>,
    rows: usize,
    columns: usize,
}
impl Arg {
    fn new(value: Scalar) -> Self {
        Self {
            values: vec![value],
            reference: None,
            rows: 1,
            columns: 1,
        }
    }
    fn range(key: Address, rows: usize, columns: usize) -> Self {
        Self {
            values: vec![],
            reference: Some(key),
            rows,
            columns,
        }
    }
    fn scalar(&self) -> &Scalar {
        self.values.first().unwrap_or(&Scalar::Blank)
    }
    fn numeric(&self) -> Result<f64, Scalar> {
        self.scalar().numeric()
    }
    fn is_ref(&self) -> bool {
        self.reference.is_some()
    }
    fn is_missing(&self) -> bool {
        !self.is_ref() && self.values.is_empty()
    }
    fn addresses(&self) -> impl Iterator<Item = Address> {
        let (sheet, r, c) = self.reference.unwrap_or_default();
        let width = self.columns as u32;
        (0..self.rows as u32).flat_map(move |i| (0..width).map(move |j| (sheet, r + i, c + j)))
    }
    fn intersect(&mut self, (_, row, col): Address) {
        let Some((s, r, c)) = self.reference else {
            return;
        };
        if self.rows == 1 && self.columns == 1 {
            return;
        }
        *self = if self.rows == 1 && (c..c + self.columns as u32).contains(&col) {
            Self::range((s, r, col), 1, 1)
        } else if self.columns == 1 && (r..r + self.rows as u32).contains(&row) {
            Self::range((s, row, c), 1, 1)
        } else {
            Self::new(VALUE)
        }
    }
}
#[derive(Debug)]
enum Op {
    Constant(Scalar),
    Reference(Address, usize, usize),
    Missing,
    Unary(&'static str),
    Binary(&'static str),
    Function(String, usize),
    Select {
        logical: bool,
        starts: Vec<usize>,
        end: usize,
    },
    Jump(usize),
}
#[derive(Debug)]
pub(super) struct Program {
    pub dependencies: Vec<Address>,
    pub dynamic: bool,
    pub subtotal: bool,
    code: Vec<Op>,
    pub extended: Option<gridcraft_engine::formula::Expr>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ReadMode {
    Normal,
    Subtotal,
    VisibleSubtotal,
}

struct Evaluation<'a> {
    origin: Address,
    sheets: &'a [String],
    date_1904: bool,
    read: &'a mut dyn FnMut(Address, ReadMode) -> Scalar,
    remaining: usize,
    bytes: usize,
}

impl Program {
    pub fn evaluate(
        &self,
        origin: Address,
        sheets: &[String],
        date_1904: bool,
        mut read: impl FnMut(Address, ReadMode) -> Scalar,
    ) -> Scalar {
        let mut eval = Evaluation {
            origin,
            sheets,
            date_1904,
            read: &mut read,
            remaining: MAX_CELLS,
            bytes: 8 << 20,
        };
        eval.run(&self.code).unwrap_or_else(|e| e)
    }
}

impl Evaluation<'_> {
    fn load(&mut self, arg: &mut Arg, range: bool, mode: ReadMode) -> Result<(), Scalar> {
        if !range {
            arg.intersect(self.origin);
        }
        if arg.is_ref() && arg.values.is_empty() {
            self.remaining = self
                .remaining
                .checked_sub(arg.rows.checked_mul(arg.columns).ok_or(Scalar::Unknown)?)
                .ok_or(Scalar::Unknown)?;
            let mut values = Vec::with_capacity(arg.rows * arg.columns);
            for address in arg.addresses() {
                let v = (self.read)(address, mode);
                self.bytes = self
                    .bytes
                    .checked_sub(v.text_len())
                    .ok_or(Scalar::Unknown)?;
                values.push(v);
            }
            arg.values = values;
        }
        Ok(())
    }
    fn scalar(&mut self, mut arg: Arg) -> Result<Scalar, Scalar> {
        self.load(&mut arg, false, ReadMode::Normal)?;
        Ok(arg.values.pop().unwrap_or(Scalar::Blank))
    }
    fn run(&mut self, code: &[Op]) -> Result<Scalar, Scalar> {
        let mut stack = Vec::new();
        let mut pc = 0;
        while let Some(op) = code.get(pc) {
            pc += 1;
            let arg = match op {
                Op::Jump(end) => {
                    pc = *end;
                    continue;
                }
                Op::Select {
                    logical,
                    starts,
                    end,
                } => {
                    let selector = self.scalar(stack.pop().ok_or(Scalar::Unknown)?)?;
                    let choice = if *logical {
                        selector.logical().map(|b| usize::from(!b))
                    } else {
                        selector
                            .numeric()
                            .and_then(|v| (v as usize).checked_sub(1).ok_or(VALUE))
                    };
                    match choice {
                        Ok(i) if i < starts.len() => {
                            pc = starts[i];
                            continue;
                        }
                        Ok(_) if *logical => {
                            pc = *end;
                            Arg::new(Scalar::Boolean(false))
                        }
                        other => {
                            pc = *end;
                            Arg::new(other.err().unwrap_or(VALUE))
                        }
                    }
                }
                Op::Constant(v) => Arg::new(v.clone()),
                Op::Reference(key, h, w) => Arg::range(*key, *h, *w),
                Op::Missing => Arg {
                    values: vec![],
                    reference: None,
                    rows: 0,
                    columns: 0,
                },
                Op::Unary(op) => {
                    let a = self.scalar(stack.pop().ok_or(Scalar::Unknown)?)?;
                    Arg::new(match *op {
                        "+" => a,
                        _ => a
                            .numeric()
                            .map(|n| Scalar::finite(if *op == "-" { -n } else { n / 100. }))
                            .unwrap_or_else(|e| e),
                    })
                }
                Op::Binary(op) => {
                    let b = self.scalar(stack.pop().ok_or(Scalar::Unknown)?)?;
                    let a = self.scalar(stack.pop().ok_or(Scalar::Unknown)?)?;
                    Arg::new(binary(op, &a, &b).unwrap_or_else(|e| e))
                }
                Op::Function(name, count) => {
                    let mut args = stack.split_off(stack.len() - count);
                    self.function(name, &mut args).unwrap_or_else(Arg::new)
                }
            };
            if arg.scalar().text_len() > 32767 * 4
                || matches!(arg.scalar(),Scalar::Text(s) if s.encode_utf16().count()>32767)
            {
                stack.push(Arg::new(VALUE));
            } else {
                stack.push(arg);
            }
        }
        let result = self.scalar(stack.pop().ok_or(Scalar::Unknown)?)?;
        Ok(if result == Scalar::Blank {
            Scalar::Number(0.)
        } else {
            result
        })
    }
    fn function(&mut self, name: &str, args: &mut [Arg]) -> Result<Arg, Scalar> {
        if let Some(result) = lookup::metadata(name, args, self.origin) {
            return result.map(Arg::new);
        }
        if name == "SUMIF"
            && args.len() == 3
            && let Some(key) = args[2].reference
        {
            args[2] = lookup::range(key, args[0].rows, args[0].columns)?;
        }
        let mut mode = ReadMode::Normal;
        for (i, arg) in args.iter_mut().enumerate() {
            if matches!(name, "OFFSET" | "INDEX") && i == 0 {
                continue;
            }
            let range = match name {
                "AND" | "OR" | "T" | "AVEDEV" | "AVERAGE" | "AVERAGEA" | "COUNT" | "COUNTA"
                | "COUNTBLANK" | "DEVSQ" | "MAX" | "MAXA" | "MEDIAN" | "MIN" | "MINA" | "MODE"
                | "MODE.SNGL" | "PRODUCT" | "STDEV" | "STDEV.S" | "STDEVP" | "STDEV.P"
                | "STDEVA" | "STDEVPA" | "SUM" | "SUMPRODUCT" | "SUMSQ" | "SUMX2MY2"
                | "SUMX2PY2" | "SUMXMY2" | "VAR" | "VAR.S" | "VARP" | "VAR.P" | "VARA"
                | "VARPA" => true,
                "COUNTIF" | "SUMIF" | "SMALL" | "LARGE" => i != 1,
                "SUBTOTAL" | "NPV" | "LOOKUP" => i > 0,
                "IRR" => i == 0,
                "MATCH" | "VLOOKUP" | "HLOOKUP" => i == 1,
                _ => false,
            };
            self.load(arg, range, mode)?;
            if name == "SUBTOTAL" && i == 0 {
                mode = if arg.numeric()? >= 100. {
                    ReadMode::VisibleSubtotal
                } else {
                    ReadMode::Subtotal
                };
            }
        }
        if let Some(result) = lookup::call(name, args, self.origin, self.sheets) {
            return result;
        }
        let mut result = logical(name, args)?;
        if result == Scalar::Unknown {
            result = math::call(name, args);
        }
        if result == Scalar::Unknown {
            result = stats::call(name, args);
        }
        if result == Scalar::Unknown {
            result = text::call(name, args, self.date_1904);
        }
        Ok(Arg::new(result))
    }
}

fn logical(name: &str, args: &[Arg]) -> Result<Scalar, Scalar> {
    if args.is_empty() {
        return Ok(match name {
            "TRUE" => Scalar::Boolean(true),
            "FALSE" => Scalar::Boolean(false),
            "NA" => NA,
            _ => Scalar::Unknown,
        });
    }
    if matches!(name, "AND" | "OR") {
        let mut result = None;
        for arg in args {
            for v in &arg.values {
                if arg.is_ref() && matches!(v, Scalar::Text(_) | Scalar::Blank) {
                    continue;
                }
                let b = v.logical()?;
                result = Some(if name == "AND" {
                    result.unwrap_or(true) && b
                } else {
                    result.unwrap_or(false) || b
                });
            }
        }
        return result.map(Scalar::Boolean).ok_or(VALUE);
    }
    if args.len() != 1 {
        return Ok(Scalar::Unknown);
    }
    let v = args[0].scalar();
    if v == &Scalar::Unknown {
        return Err(Scalar::Unknown);
    }
    Ok(Scalar::Boolean(match name {
        "NOT" => !v.logical()?,
        "ISBLANK" => v == &Scalar::Blank,
        "ISERROR" => matches!(v, Scalar::Error(_)),
        "ISERR" => matches!(v, Scalar::Error(_)) && v != &NA,
        "ISLOGICAL" => matches!(v, Scalar::Boolean(_)),
        "ISNA" => v == &NA,
        "ISNONTEXT" => !matches!(v, Scalar::Text(_)),
        "ISNUMBER" => matches!(v, Scalar::Number(_)),
        "ISTEXT" => matches!(v, Scalar::Text(_)),
        "ERROR.TYPE" => {
            return Ok(ERRORS
                .iter()
                .position(|e| v == &Scalar::Error(e))
                .map_or(NA, |i| Scalar::Number((i + 1) as f64)));
        }
        _ => return Ok(Scalar::Unknown),
    }))
}

fn compare(a: &Scalar, b: &Scalar) -> Result<Ordering, Scalar> {
    use Scalar::*;
    Ok(match (a, b) {
        (Error(_) | Unknown, _) => return Err(a.clone()),
        (_, Error(_) | Unknown) => return Err(b.clone()),
        (Blank, Blank) => Ordering::Equal,
        (Blank, Number(n)) => 0f64.partial_cmp(n).ok_or(VALUE)?,
        (Blank, Boolean(b)) => false.cmp(b),
        (Blank, Text(s)) => "".cmp(s),
        (_, Blank) => compare(b, a)?.reverse(),
        (Boolean(x), Boolean(y)) => x.cmp(y),
        (Text(x), Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Number(x), Number(y)) => x.partial_cmp(y).ok_or(VALUE)?,
        (Number(_), _) | (_, Boolean(_)) => Ordering::Less,
        _ => Ordering::Greater,
    })
}

fn binary(op: &str, a: &Scalar, b: &Scalar) -> Result<Scalar, Scalar> {
    if op == "&" {
        return Ok(Scalar::Text(text::display(a)? + &text::display(b)?));
    }
    if matches!(op, "=" | "<>" | "<" | ">" | "<=" | ">=") {
        let ord = compare(a, b)?;
        return Ok(Scalar::Boolean(match op {
            "=" => ord.is_eq(),
            "<>" => ord.is_ne(),
            "<" => ord.is_lt(),
            ">" => ord.is_gt(),
            "<=" => ord.is_le(),
            _ => ord.is_ge(),
        }));
    }
    let (x, y) = (a.numeric()?, b.numeric()?);
    Ok(Scalar::finite(match op {
        "+" => x + y,
        "-" => x - y,
        "*" => x * y,
        "/" if y == 0. => return Err(Scalar::Error("#DIV/0!")),
        "/" => x / y,
        "^" if x == 0. && y == 0. => return Err(Scalar::Error("#NUM!")),
        "^" if x == 0. && y < 0. => return Err(Scalar::Error("#DIV/0!")),
        "^" => x.powf(y),
        _ => return Err(Scalar::Unknown),
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser_respects_precedence_and_quoted_names() {
        let names = ["Other".into(), "O'Brien".into(), "TRUE".into()];
        for (text, expected) in [
            ("'O''Brien'!$A$1*2+3", 11.),
            ("TRUE!A1+1", 2.),
            ("SUM('O''Brien'!A1:A2,TRUE,A1)", 9.),
            ("IF(3+4*2>=11,(2^3+2)*50%,1/0)", 5.),
            ("COUNT(A1,TRUE,1,2)", 3.),
            ("-2^2", 4.),
        ] {
            let mut budget = 1000;
            let program = Program::compile(text, 0, &names, &mut budget).unwrap();
            let result = program.evaluate((0, 0, 0), &names, false, |(s, _, _), _| {
                if s == 1 {
                    Scalar::Number(4.)
                } else {
                    Scalar::Boolean(true)
                }
            });
            assert_eq!(result, Scalar::Number(expected), "{text}");
        }
    }

    #[test]
    fn oversized_unknown_and_malformed_expressions_do_not_produce_caches() {
        let mut budget = 200;
        for text in [
            "IF(1,2",
            "SUM(A1:)",
            "A1+3 garbage",
            "1/",
            "XFE1",
            "$A$0",
            "INDIRECT(A1",
            &"(".repeat(512),
        ] {
            assert!(
                Program::compile(text, 0, &[], &mut budget).is_none(),
                "{text}"
            );
        }
        assert!(Program::compile("SUM(A1:XFD1048576)", 0, &[], &mut budget).is_none());
        assert_eq!(budget, 0);
        assert!(Program::compile("A1+1", 0, &[], &mut budget).is_none());
    }
}
