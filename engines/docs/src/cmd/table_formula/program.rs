use skaf_docs_model::table::{MAX_COLS, MAX_ROWS};

use super::{Cells, FormulaResult, failure, finite, syntax};

const MAX_NESTING: usize = 32;
type Id = usize;

#[derive(Clone, Copy)]
pub(super) struct Address {
    pub row: usize,
    pub column: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Rectangle {
    pub first: Address,
    pub last: Address,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    Above,
    Below,
    Left,
    Right,
}

#[derive(Clone, Copy)]
enum Binary {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
    Equal,
    Unequal,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

impl Binary {
    fn arithmetic_priority(self) -> u8 {
        match self {
            Self::Add | Self::Subtract => 1,
            Self::Multiply | Self::Divide => 2,
            Self::Power => 3,
            _ => 0,
        }
    }

    fn spelling(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Subtract => "-",
            Self::Multiply => "*",
            Self::Divide => "/",
            Self::Power => "^",
            Self::Equal => "=",
            Self::Unequal => "<>",
            Self::Less => "<",
            Self::LessEqual => "<=",
            Self::Greater => ">",
            Self::GreaterEqual => ">=",
        }
    }

    fn apply(self, left: f64, right: f64) -> FormulaResult<f64> {
        let number = match self {
            Self::Add => left + right,
            Self::Subtract => left - right,
            Self::Multiply => left * right,
            Self::Divide => {
                denominator(right)?;
                left / right
            }
            Self::Power => return finite(left.powf(right)),
            Self::Equal => truth(left == right),
            Self::Unequal => truth(left != right),
            Self::Less => truth(left < right),
            Self::LessEqual => truth(left <= right),
            Self::Greater => truth(left > right),
            Self::GreaterEqual => truth(left >= right),
        };
        Ok(number)
    }
}

#[derive(Clone, Copy)]
enum Token<'a> {
    Number(f64),
    Name(&'a str),
    Binary(Binary),
    Punctuation(char),
}

fn begins_name(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn continues_name(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

fn tokenize(mut remaining: &str) -> FormulaResult<Vec<Token<'_>>> {
    let mut tokens = Vec::with_capacity(remaining.len() / 2);
    loop {
        remaining = remaining.trim_start();
        let Some(first) = remaining.chars().next() else {
            break;
        };
        let token;
        if first.is_ascii_digit() || first == '.' {
            let end = remaining.bytes().take_while(|byte| byte.is_ascii_digit() || *byte == b'.').count();
            let literal = &remaining[..end];
            token = Token::Number(literal.parse().map_err(|_| syntax(format_args!("`{literal}` isn't a number")))?);
            remaining = &remaining[end..];
        } else if begins_name(first) {
            let end = remaining.find(|ch| !continues_name(ch)).unwrap_or(remaining.len());
            token = Token::Name(&remaining[..end]);
            remaining = &remaining[end..];
        } else {
            let operator = match first {
                '+' => Binary::Add,
                '-' => Binary::Subtract,
                '*' => Binary::Multiply,
                '/' => Binary::Divide,
                '^' => Binary::Power,
                '=' => Binary::Equal,
                '<' if remaining.starts_with("<=") => Binary::LessEqual,
                '<' if remaining.starts_with("<>") => Binary::Unequal,
                '<' => Binary::Less,
                '>' if remaining.starts_with(">=") => Binary::GreaterEqual,
                '>' => Binary::Greater,
                '(' | ')' | ',' | ':' => {
                    tokens.push(Token::Punctuation(first));
                    remaining = &remaining[1..];
                    continue;
                }
                _ => return Err(syntax(format_args!("`{first}` isn't part of a formula"))),
            };
            remaining = &remaining[operator.spelling().len()..];
            token = Token::Binary(operator);
        }
        tokens.push(token);
    }
    Ok(tokens)
}

enum Instruction<'a> {
    Constant(f64),
    Address(Address, &'a str),
    Bookmark(&'a str),
    Rectangle(Rectangle),
    Adjacent(Direction),
    Negative(Id),
    Binary(Binary, Id, Id),
    Branch { condition: Id, choices: [Id; 2] },
    Probe(Id),
    Call(Function, &'a str, std::ops::Range<usize>),
}

pub(super) struct Formula<'a> {
    forms: Vec<Instruction<'a>>,
    arguments: Vec<Id>,
    root: Id,
}

struct Compiler<'a> {
    input: std::vec::IntoIter<Token<'a>>,
    forms: Vec<Instruction<'a>>,
    arguments: Vec<Id>,
}

pub(super) fn compile(expression: &str) -> FormulaResult<Formula<'_>> {
    let tokens = tokenize(expression)?;
    let mut compiler = Compiler { forms: Vec::with_capacity(tokens.len()), arguments: Vec::new(), input: tokens.into_iter() };
    let root = compiler.comparison(0)?;
    if compiler.input.len() != 0 {
        return Err(syntax("extra characters follow the formula"));
    }
    Ok(Formula { forms: compiler.forms, arguments: compiler.arguments, root })
}

impl<'a> Compiler<'a> {
    fn emit(&mut self, node: Instruction<'a>) -> Id {
        let id = self.forms.len();
        self.forms.push(node);
        id
    }

    fn punctuation(&mut self, expected: char) -> bool {
        match self.input.as_slice().first() {
            Some(Token::Punctuation(actual)) if *actual == expected => {
                self.input.next();
                true
            }
            _ => false,
        }
    }

    fn arithmetic(&mut self, minimum: u8, depth: usize) -> FormulaResult<Id> {
        let mut left = self.atom(depth)?;
        while let Some(Token::Binary(operator)) = self.input.as_slice().first().copied() {
            let priority = operator.arithmetic_priority();
            if priority < minimum {
                break;
            }
            self.input.next();
            let right =
                if matches!(operator, Binary::Power) { self.arithmetic(priority, nested(depth)?)? } else { self.arithmetic(priority + 1, depth)? };
            left = self.emit(Instruction::Binary(operator, left, right));
        }
        Ok(left)
    }

    fn comparison(&mut self, depth: usize) -> FormulaResult<Id> {
        let left = self.arithmetic(1, depth)?;
        match self.input.as_slice().first().copied() {
            Some(Token::Binary(comparison)) if comparison.arithmetic_priority() == 0 => {
                self.input.next();
                let right = self.arithmetic(1, depth)?;
                Ok(self.emit(Instruction::Binary(comparison, left, right)))
            }
            _ => Ok(left),
        }
    }

    fn atom(&mut self, depth: usize) -> FormulaResult<Id> {
        let token = self.input.next().ok_or_else(|| syntax("Expected another operand before the end of the formula."))?;
        match token {
            Token::Number(number) => Ok(self.emit(Instruction::Constant(number))),
            Token::Binary(Binary::Add) => self.atom(nested(depth)?),
            Token::Binary(Binary::Subtract) => {
                let argument = self.atom(nested(depth)?)?;
                Ok(self.emit(Instruction::Negative(argument)))
            }
            Token::Name(name) => self.name(name, depth),
            Token::Punctuation('(') => {
                let result = self.comparison(nested(depth)?)?;
                if !self.punctuation(')') {
                    return Err(syntax("Close the parenthesized expression with `)`."));
                }
                Ok(result)
            }
            Token::Punctuation(ch) => Err(syntax(format_args!("`{ch}` is in the wrong place"))),
            Token::Binary(operator) => Err(syntax(format_args!("`{}` is in the wrong place", operator.spelling()))),
        }
    }

    fn name(&mut self, name: &'a str, depth: usize) -> FormulaResult<Id> {
        if self.punctuation('(') {
            return self.call(name, nested(depth)?);
        }
        let direction = [("ABOVE", Direction::Above), ("BELOW", Direction::Below), ("LEFT", Direction::Left), ("RIGHT", Direction::Right)]
            .into_iter()
            .find_map(|(word, direction)| name.eq_ignore_ascii_case(word).then_some(direction));
        if let Some(direction) = direction {
            return Ok(self.emit(Instruction::Adjacent(direction)));
        }
        let function = Function::named(name);
        if let Function::Boolean(value) = function {
            return Ok(self.emit(Instruction::Constant(truth(value))));
        }
        match parse_address(name) {
            AddressKind::Cell(first) if self.punctuation(':') => {
                let Some(Token::Name(end)) = self.input.next() else {
                    return Err(syntax("Supply the last cell of the range after the colon."));
                };
                let AddressKind::Cell(last) = parse_address(end) else {
                    return Err(syntax(format_args!("`{}` isn't a cell reference", end.to_ascii_uppercase())));
                };
                let region = Rectangle {
                    first: Address { row: first.row.min(last.row), column: first.column.min(last.column) },
                    last: Address { row: first.row.max(last.row), column: first.column.max(last.column) },
                };
                Ok(self.emit(Instruction::Rectangle(region)))
            }
            AddressKind::Cell(address) => Ok(self.emit(Instruction::Address(address, name))),
            AddressKind::InvalidRowColumn => Err(syntax(format_args!("`{}` isn't a cell reference or a function", name.to_ascii_uppercase()))),
            AddressKind::Other => {
                if matches!(self.input.as_slice().first(), Some(Token::Punctuation(':'))) || !super::super::insert::bookmark_name_ok(name) {
                    return Err(syntax(format_args!("`{}` isn't a cell reference or a bookmark", name.to_ascii_uppercase())));
                }
                Ok(self.emit(Instruction::Bookmark(name)))
            }
        }
    }

    fn call(&mut self, name: &'a str, depth: usize) -> FormulaResult<Id> {
        // Most functions use one to three arguments. Keep these on the stack,
        // including the two special forms whose arguments are evaluated lazily.
        let mut local = [0; 3];
        let mut used = 0;
        let mut extra = Vec::new();
        if !self.punctuation(')') {
            loop {
                let expr = self.comparison(depth)?;
                if let Some(slot) = local.get_mut(used) {
                    *slot = expr;
                    used += 1;
                } else {
                    extra.push(expr);
                }
                if self.punctuation(')') {
                    break;
                }
                if !self.punctuation(',') {
                    return Err(syntax(format_args!(
                        "Separate arguments to {} with commas and close the call with a parenthesis.",
                        name.to_ascii_uppercase()
                    )));
                }
            }
        }
        let operation = Function::named(name);
        let instruction = match (operation, &local[..used], extra.is_empty()) {
            (Function::Defined, &[id], true) => Instruction::Probe(id),
            (Function::If, &[condition, yes, no], true) => Instruction::Branch { condition, choices: [no, yes] },
            _ => {
                // Invalid arity is a runtime error. An unselected branch may
                // contain an invalid call without failing the whole expression.
                let base = self.arguments.len();
                self.arguments.extend_from_slice(&local[..used]);
                self.arguments.extend(extra);
                Instruction::Call(operation, name, base..self.arguments.len())
            }
        };
        Ok(self.emit(instruction))
    }
}

fn nested(depth: usize) -> FormulaResult<usize> {
    if depth >= MAX_NESTING { Err(syntax("This expression is nested too deeply. Split it into smaller calculations.")) } else { Ok(depth + 1) }
}

enum AddressKind {
    Cell(Address),
    InvalidRowColumn,
    Other,
}

fn position(row: usize, column: usize) -> Option<Address> {
    let row = row.checked_sub(1)?;
    let column = column.checked_sub(1)?;
    (row < MAX_ROWS && column < MAX_COLS).then_some(Address { row, column })
}

fn parse_address(name: &str) -> AddressKind {
    if let Some((row, column)) = name.strip_prefix(['r', 'R']).and_then(|rest| rest.split_once(['c', 'C']))
        && [row, column].iter().all(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
    {
        let address = row.parse().ok().zip(column.parse().ok()).and_then(|(r, c)| position(r, c));
        return address.map_or(AddressKind::InvalidRowColumn, AddressKind::Cell);
    }
    let prefix_len = name.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (letters, digits) = name.split_at(prefix_len);
    if letters.is_empty() || digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return AddressKind::Other;
    }
    let column =
        letters.bytes().try_fold(0usize, |total, letter| total.checked_mul(26)?.checked_add(1 + usize::from(letter.to_ascii_uppercase() - b'A')));
    digits.parse().ok().zip(column).and_then(|(r, c)| position(r, c)).map_or(AddressKind::Other, AddressKind::Cell)
}

enum Value {
    Number(f64),
    Sequence,
}

impl Value {
    fn scalar(self) -> FormulaResult<f64> {
        match self {
            Self::Number(number) => finite(number),
            Self::Sequence => Err(syntax("Pass the range to a function to obtain a single value.")),
        }
    }
}

impl Formula<'_> {
    pub(super) fn evaluate(&self, cells: &mut Cells<'_>) -> FormulaResult<f64> {
        match self.read(self.root, cells, &mut |_| {})? {
            Value::Number(number) => finite(number),
            Value::Sequence => Err(syntax("Use SUM or another function to reduce a range or direction to one number.")),
        }
    }

    fn scalar(&self, id: Id, cells: &mut Cells<'_>) -> FormulaResult<f64> {
        self.read(id, cells, &mut |_| {})?.scalar()
    }

    fn read(&self, id: Id, cells: &mut Cells<'_>, emit: &mut dyn FnMut(f64)) -> FormulaResult<Value> {
        let number = match &self.forms[id] {
            Instruction::Constant(number) => *number,
            Instruction::Address(address, name) => {
                cells.at(*address)?.ok_or_else(|| failure(format!("{} doesn't hold a number", name.to_ascii_uppercase())))?
            }
            Instruction::Bookmark(name) => {
                cells.bookmark(name)?.ok_or_else(|| failure(format!("Bookmark `{}` doesn't hold a number", name.to_ascii_uppercase())))?
            }
            Instruction::Rectangle(rectangle) => {
                cells.rectangle(*rectangle, emit)?;
                return Ok(Value::Sequence);
            }
            Instruction::Adjacent(direction) => {
                cells.adjacent(*direction, emit)?;
                return Ok(Value::Sequence);
            }
            Instruction::Negative(id) => -self.scalar(*id, cells)?,
            Instruction::Binary(operator, left, right) => operator.apply(self.scalar(*left, cells)?, self.scalar(*right, cells)?)?,
            Instruction::Branch { condition, choices } => {
                let take = usize::from(self.scalar(*condition, cells)? != 0.);
                self.scalar(choices[take], cells)?
            }
            Instruction::Probe(id) => truth(self.read(*id, cells, &mut |_| {}).is_ok_and(|value| match value {
                Value::Number(number) => number.is_finite(),
                Value::Sequence => true,
            })),
            Instruction::Call(function, name, range) => self.function(*function, name, &self.arguments[range.clone()], cells)?,
        };
        Ok(Value::Number(number))
    }

    fn function(&self, function: Function, name: &str, args: &[Id], cells: &mut Cells<'_>) -> FormulaResult<f64> {
        if args.is_empty() {
            return match function {
                Function::Boolean(value) => Ok(truth(value)),
                Function::Unknown => Err(failure(format!("unknown formula function `{}`", name.to_ascii_uppercase()))),
                _ => Err(syntax(format_args!("{}() needs an argument", name.to_ascii_uppercase()))),
            };
        }
        let unary = |cells: &mut Cells<'_>| {
            if let [id] = args { self.scalar(*id, cells) } else { Err(failure(format!("{} takes one argument", name.to_ascii_uppercase()))) }
        };
        match function {
            Function::Boolean(_) => Err(failure(format!("{} takes no arguments", name.to_ascii_uppercase()))),
            Function::Not => Ok(truth(unary(cells)? == 0.)),
            Function::Abs => Ok(unary(cells)?.abs()),
            Function::Floor => Ok(unary(cells)?.floor()),
            Function::Sign => {
                let value = unary(cells)?;
                Ok(if value == 0. { 0. } else { value.signum() })
            }
            Function::Aggregate(kind) => self.aggregate(kind, name, args, cells),
            Function::If => Err(failure("Use IF(condition, true result, false result).")),
            Function::Defined => Err(failure("Supply one expression to DEFINED.")),
            Function::Round | Function::Modulo => {
                let [left, right] = *args else {
                    return Err(failure(format!("{} takes two arguments", name.to_ascii_uppercase())));
                };
                let first = self.scalar(left, cells)?;
                let second = self.scalar(right, cells)?;
                if matches!(function, Function::Round) { round(first, second) } else { modulo(first, second) }
            }
            Function::Unknown => Err(failure(format!("unknown formula function `{}`", name.to_ascii_uppercase()))),
        }
    }

    fn aggregate(&self, kind: Aggregate, name: &str, arguments: &[Id], cells: &mut Cells<'_>) -> FormulaResult<f64> {
        let mut total = kind.identity();
        let mut count = 0;
        let mut account = |number: f64| {
            count += 1;
            total = kind.update(total, number);
        };
        for &arg in arguments {
            if let Value::Number(number) = self.read(arg, cells, &mut account)? {
                account(finite(number)?);
            }
        }
        match (kind, count) {
            (Aggregate::And | Aggregate::Or, 0) => Err(failure(format!("{} has no numbers to test", name.to_ascii_uppercase()))),
            (Aggregate::Minimum | Aggregate::Maximum | Aggregate::Mean, 0) => Ok(0.),
            (Aggregate::Count, _) => Ok(f64::from(count)),
            (Aggregate::Mean, _) => Ok(total / f64::from(count)),
            _ => Ok(total),
        }
    }
}

fn truth(active: bool) -> f64 {
    f64::from(u32::from(active))
}

fn denominator(number: f64) -> FormulaResult<()> {
    if number == 0. { Err(failure("division by zero")) } else { Ok(()) }
}

fn round(number: f64, digits: f64) -> FormulaResult<f64> {
    let factor = 10f64.powi(digits.clamp(-15., 15.) as i32);
    let scaled = number * factor;
    if scaled.is_finite() { finite(scaled.round() / factor) } else { Ok(number) }
}

fn modulo(dividend: f64, divisor: f64) -> FormulaResult<f64> {
    denominator(divisor)?;
    let remainder = dividend % divisor;
    if remainder == 0. {
        Ok(0.)
    } else if remainder.is_sign_negative() == divisor.is_sign_negative() {
        Ok(remainder)
    } else {
        Ok(remainder + divisor)
    }
}

#[derive(Clone, Copy)]
enum Aggregate {
    Sum,
    Count,
    Mean,
    Minimum,
    Maximum,
    Product,
    And,
    Or,
}

impl Aggregate {
    fn identity(self) -> f64 {
        match self {
            Self::Sum | Self::Mean => -0.0,
            Self::Minimum => f64::INFINITY,
            Self::Maximum => f64::NEG_INFINITY,
            Self::Product | Self::And => 1.,
            Self::Or | Self::Count => 0.,
        }
    }

    fn update(self, total: f64, amount: f64) -> f64 {
        match self {
            Self::Sum | Self::Mean => total + amount,
            Self::Minimum => total.min(amount),
            Self::Maximum => total.max(amount),
            Self::Product => total * amount,
            Self::And => truth(total != 0. && amount != 0.),
            Self::Or => truth(total != 0. || amount != 0.),
            Self::Count => total,
        }
    }
}

#[derive(Clone, Copy)]
enum Function {
    Aggregate(Aggregate),
    Boolean(bool),
    Not,
    Abs,
    Floor,
    Sign,
    If,
    Defined,
    Round,
    Modulo,
    Unknown,
}

impl Function {
    fn named(input: &str) -> Self {
        const BUILTINS: &[(&str, Function)] = &[
            ("ABS", Function::Abs),
            ("AND", Function::Aggregate(Aggregate::And)),
            ("AVERAGE", Function::Aggregate(Aggregate::Mean)),
            ("COUNT", Function::Aggregate(Aggregate::Count)),
            ("DEFINED", Function::Defined),
            ("FALSE", Function::Boolean(false)),
            ("IF", Function::If),
            ("INT", Function::Floor),
            ("MAX", Function::Aggregate(Aggregate::Maximum)),
            ("MIN", Function::Aggregate(Aggregate::Minimum)),
            ("MOD", Function::Modulo),
            ("NOT", Function::Not),
            ("OR", Function::Aggregate(Aggregate::Or)),
            ("PRODUCT", Function::Aggregate(Aggregate::Product)),
            ("ROUND", Function::Round),
            ("SIGN", Function::Sign),
            ("SUM", Function::Aggregate(Aggregate::Sum)),
            ("TRUE", Function::Boolean(true)),
        ];
        BUILTINS.iter().find_map(|(name, function)| name.eq_ignore_ascii_case(input).then_some(*function)).unwrap_or(Self::Unknown)
    }
}
