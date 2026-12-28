use std::borrow::Cow;
use std::cmp::Ordering;

use super::recipients::cell;
use super::{CmdError, CmdResult, MergeState, Session, Value, json, p};

struct Operator {
    id: &'static str,
    label: &'static str,
    aliases: &'static [&'static str],
    takes_value: bool,
}

const fn longest(mut spellings: &[&str]) -> usize {
    let mut max = 0;
    while let [first, rest @ ..] = spellings {
        if first.len() > max {
            max = first.len();
        }
        spellings = rest;
    }
    max
}

// The row order defines both the public enum discriminants and the dialog order.
macro_rules! operators {
    ($( $variant:ident => ($id:literal, $label:literal, $takes_value:literal, [$($alias:literal),*]) ),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum FilterOp { $($variant),+ }

        impl FilterOp {
            /// Display order for the recipient filter dialog.
            pub const ALL: [Self; 10] = [$(Self::$variant),+];
            const SPECS: [Operator; Self::ALL.len()] = [$(
                Operator { id: $id, label: $label, takes_value: $takes_value, aliases: &[$($alias),*] }
            ),+];
            const MAX_SPELLING: usize = longest(&[$($id, $($alias,)*)+]);
        }
    };
}

operators! {
    Equal => ("equal", "Equal to", true, ["eq", "=", "==", "equals", "equalto"]),
    NotEqual => ("notEqual", "Not equal to", true, ["ne", "!=", "<>", "notequalto"]),
    Less => ("less", "Less than", true, ["lt", "<", "lessthan"]),
    Greater => ("greater", "Greater than", true, ["gt", ">", "greaterthan"]),
    LessOrEqual => ("lessOrEqual", "Less than or equal", true, ["le", "<=", "lessthanorequal"]),
    GreaterOrEqual => ("greaterOrEqual", "Greater than or equal", true, ["ge", ">=", "greaterthanorequal"]),
    Blank => ("blank", "Is blank", false, ["empty", "isblank"]),
    NotBlank => ("notBlank", "Is not blank", false, ["notempty", "isnotblank"]),
    Contains => ("contains", "Contains", true, []),
    NotContains => ("notContains", "Does not contain", true, ["doesnotcontain"]),
}

impl FilterOp {
    pub fn id(self) -> &'static str {
        Self::SPECS[self as usize].id
    }

    pub fn label(self) -> &'static str {
        Self::SPECS[self as usize].label
    }

    pub fn has_value(self) -> bool {
        Self::SPECS[self as usize].takes_value
    }

    /// Ignore ASCII spaces, underscores and hyphens within a spelling and
    /// whitespace around it. The maximum token length comes from the table.
    pub fn parse(input: &str) -> Option<Self> {
        let mut buffer = [0u8; Self::MAX_SPELLING];
        let mut len = 0;
        for byte in input.trim().bytes() {
            if matches!(byte, b' ' | b'_' | b'-') {
                continue;
            }
            *buffer.get_mut(len)? = byte;
            len += 1;
        }
        let token = &buffer[..len];
        Self::ALL.into_iter().find(|&op| {
            let spec = &Self::SPECS[op as usize];
            token.eq_ignore_ascii_case(spec.id.as_bytes()) || spec.aliases.iter().any(|alias| token.eq_ignore_ascii_case(alias.as_bytes()))
        })
    }
}

/// One predicate joined to its predecessor using `or` or, by default, AND.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterRule<Field = String, Operand = String> {
    pub field: Field,
    comparison: (FilterOp, Operand),
    join: Join,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Join {
    All,
    Either,
}

impl<Field, Operand> FilterRule<Field, Operand> {
    pub fn op(&self) -> FilterOp {
        self.comparison.0
    }

    pub fn value(&self) -> &Operand {
        &self.comparison.1
    }

    pub fn is_alternative(&self) -> bool {
        self.join == Join::Either
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SortKey<Field = String> {
    pub field: Field,
    direction: Direction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Direction {
    Forward,
    Reverse,
}

impl<Field> SortKey<Field> {
    pub fn new(field: Field, descending: bool) -> Self {
        let direction = if descending { Direction::Reverse } else { Direction::Forward };
        Self { field, direction }
    }

    pub fn descending(&self) -> bool {
        self.direction == Direction::Reverse
    }
}

const MAX_RULES: usize = 64;
const MAX_SORT_KEYS: usize = 8;

fn number(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

/// Convert a cell once before comparing it with several other rows.
enum CellKey<'a> {
    Number(f64),
    Text(Cow<'a, str>),
}

impl<'a> CellKey<'a> {
    fn read(input: &'a str) -> Self {
        let trimmed = input.trim();
        if let Some(value) = number(trimmed) {
            Self::Number(value)
        } else if trimmed.is_ascii() {
            Self::Text(Cow::Borrowed(trimmed))
        } else {
            Self::Text(Cow::Owned(trimmed.to_lowercase()))
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
            (Self::Number(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Number(_)) => Ordering::Greater,
            (Self::Text(a), Self::Text(b)) => a.bytes().map(|byte| byte.to_ascii_lowercase()).cmp(b.bytes().map(|byte| byte.to_ascii_lowercase())),
        }
    }
}

#[cfg(test)]
pub(super) fn compare_cells(left: &str, right: &str) -> Ordering {
    CellKey::read(left).compare(&CellKey::read(right))
}

fn folded(text: &str) -> Cow<'_, str> {
    if text.is_ascii() && !text.bytes().any(|b| b.is_ascii_uppercase()) { Cow::Borrowed(text) } else { Cow::Owned(text.to_lowercase()) }
}

enum Condition<'a> {
    Empty { expected: bool },
    Contains { needle: Cow<'a, str>, expected: bool },
    Compare { reference: CellKey<'a>, accepted: &'static [Ordering] },
}

struct Predicate<'a> {
    column: usize,
    condition: Condition<'a>,
}

impl<'a> Predicate<'a> {
    fn compile(rule: FilterRule<usize, &'a str>) -> Self {
        let column = rule.field;
        use FilterOp::*;
        let compare = |accepted: &'static [Ordering]| Condition::Compare { reference: CellKey::read(rule.value()), accepted };
        let condition = match rule.op() {
            Blank | NotBlank => Condition::Empty { expected: rule.op() == Blank },
            Contains | NotContains => Condition::Contains { needle: folded(rule.value().trim()), expected: rule.op() == Contains },
            Equal => compare(&[Ordering::Equal]),
            NotEqual => compare(&[Ordering::Less, Ordering::Greater]),
            Less => compare(&[Ordering::Less]),
            Greater => compare(&[Ordering::Greater]),
            LessOrEqual => compare(&[Ordering::Less, Ordering::Equal]),
            GreaterOrEqual => compare(&[Ordering::Equal, Ordering::Greater]),
        };
        Self { column, condition }
    }

    fn matches(&self, row: &[String]) -> bool {
        let value = at(row, self.column);
        match &self.condition {
            Condition::Empty { expected } => value.trim().is_empty() == *expected,
            Condition::Contains { needle, expected } => folded(value).contains(needle.as_ref()) == *expected,
            Condition::Compare { reference, accepted } => accepted.contains(&CellKey::read(value).compare(reference)),
        }
    }
}

fn column(headers: &[String], requested: &str) -> Option<usize> {
    let requested = requested.trim();
    headers.iter().position(|header| header.eq_ignore_ascii_case(requested))
}

fn at(row: &[String], column: usize) -> &str {
    row.get(column).map_or("", String::as_str)
}

/// Select source indices in stable sort order. Rules and sort keys with unknown fields are skipped.
pub fn select_records(headers: &[String], rows: &[Vec<String>], filter: &[FilterRule], sort: &[SortKey]) -> Vec<usize> {
    let mut groups: Vec<Vec<Predicate<'_>>> = Vec::new();
    for rule in filter {
        let Some(column) = column(headers, &rule.field) else { continue };
        if groups.is_empty() || rule.is_alternative() {
            groups.push(Vec::new());
        }
        if let Some(group) = groups.last_mut() {
            group.push(Predicate::compile(FilterRule { field: column, comparison: (rule.op(), rule.value().as_str()), join: rule.join }));
        }
    }
    let mut indices: Vec<usize> = if groups.is_empty() {
        (0..rows.len()).collect()
    } else {
        rows.iter().enumerate().filter_map(|(index, row)| groups.iter().any(|group| group.iter().all(|p| p.matches(row))).then_some(index)).collect()
    };
    // Refine only groups that tie on all previous columns. Cache one key
    // per row in the group, preserving source order for equal records.
    let mut tied = Vec::new();
    if indices.len() >= 2 && !sort.is_empty() {
        tied.push(0..indices.len());
    }
    let mut keys = sort.iter().filter_map(|key| column(headers, &key.field).map(|field| SortKey { field, direction: key.direction })).peekable();
    let mut scratch = Vec::new();
    let mut next_groups = Vec::new();
    while let Some(key) = keys.next() {
        let column = key.field;
        let descending = key.descending();
        if tied.is_empty() {
            break;
        }
        let more = keys.peek().is_some();
        for range in tied.drain(..) {
            let group = &mut indices[range.clone()];
            scratch.extend(group.iter().map(|&id| (id, CellKey::read(at(&rows[id], column)))));
            // Source indices break ties within each group without additional
            // sort workspace. They always follow the original recipient order.
            scratch.sort_unstable_by(|(i, a), (j, b)| {
                let order = if descending { b.compare(a) } else { a.compare(b) };
                order.then_with(|| i.cmp(j))
            });
            for (id, value) in group.iter_mut().zip(&scratch) {
                *id = value.0;
            }
            if more {
                let mut start = 0;
                while start < scratch.len() {
                    let first = &scratch[start].1;
                    let equal = scratch[start + 1..].iter().take_while(|(_, value)| first.compare(value).is_eq()).count();
                    if equal != 0 {
                        next_groups.push((range.start + start)..(range.start + start + equal + 1));
                    }
                    start += equal + 1;
                }
            }
            scratch.clear();
        }
        std::mem::swap(&mut tied, &mut next_groups);
    }
    indices
}

pub(super) fn apply_filter(s: &mut Session) {
    let merge = &mut s.merge;
    merge.filter.retain(|rule| column(&merge.headers, &rule.field).is_some());
    merge.sort.retain(|key| column(&merge.headers, &key.field).is_some());
    merge.rows =
        select_records(&merge.headers, &merge.source, &merge.filter, &merge.sort).into_iter().map(|index| merge.source[index].clone()).collect();
    merge.record = 0;
    merge.preview &= !merge.rows.is_empty();
    super::merge::update_after_recipient_change(s);
}

fn canonical(headers: &[String], requested: &str) -> Result<String, CmdError> {
    column(headers, requested)
        .map(|index| headers[index].clone())
        .ok_or_else(|| CmdError::Params(format!("no field named `{requested}` in the recipient list")))
}

fn decode_rule(record: &Value, headers: &[String]) -> Result<FilterRule, CmdError> {
    let Some(field) = p::str(record, "field") else {
        return Err(CmdError::Params("Name a recipient column using `field` in each rule.".into()));
    };
    let operation = match p::str(record, "op").or_else(|| p::str(record, "comparison")) {
        Some(spelling) => match FilterOp::parse(spelling) {
            Some(operation) => operation,
            None => {
                let choices = FilterOp::ALL.map(FilterOp::id).join(", ");
                return Err(CmdError::Params(format!("Unsupported filter operation {spelling:?}. Use one of {choices}.")));
            }
        },
        None => FilterOp::Equal,
    };
    let join = match p::str(record, "join").map(str::trim) {
        None => Join::All,
        Some(word) if word.eq_ignore_ascii_case("and") => Join::All,
        Some(word) if word.eq_ignore_ascii_case("or") => Join::Either,
        Some(_) => return Err(CmdError::Params("Use `and` or `or` in the `join` field.".into())),
    };
    Ok(FilterRule { field: canonical(headers, field)?, comparison: (operation, record.get("value").map(cell).unwrap_or_default()), join })
}

pub(super) fn parse_rules(headers: &[String], value: Option<&Value>) -> Result<Vec<FilterRule>, CmdError> {
    let Some(payload) = value.filter(|payload| !payload.is_null()) else {
        return Ok(Vec::new());
    };
    let Some(records) = payload.as_array() else {
        return Err(CmdError::Params("Supply `rules` as an array of objects with field, op, value and join entries.".into()));
    };
    if records.len() > MAX_RULES {
        return Err(CmdError::Params(format!("The recipient filter accepts up to {MAX_RULES} rules.")));
    }
    let mut decoded = Vec::with_capacity(records.len());
    for record in records {
        decoded.push(decode_rule(record, headers)?);
    }
    Ok(decoded)
}

pub(super) fn parse_sort(headers: &[String], value: Option<&Value>) -> Result<Vec<SortKey>, CmdError> {
    let keys = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(keys)) => keys.as_slice(),
        Some(key @ (Value::Object(_) | Value::String(_))) => std::slice::from_ref(key),
        _ => return Err(CmdError::Params("Set `sort` to a column name, an object with field and descending, an array of these, or null.".into())),
    };
    if keys.len() > MAX_SORT_KEYS {
        return Err(CmdError::Params(format!("Use no more than {MAX_SORT_KEYS} sort keys.")));
    }
    keys.iter()
        .map(|key| {
            let field = key
                .as_str()
                .or_else(|| p::str(key, "field"))
                .ok_or_else(|| CmdError::Params("Name the column in each sort key's `field` entry.".into()))?;
            Ok(SortKey::new(canonical(headers, field)?, p::bool(key, "descending").unwrap_or(false)))
        })
        .collect()
}

impl From<&FilterRule> for Value {
    fn from(rule: &FilterRule) -> Self {
        let join = match rule.join {
            Join::All => "and",
            Join::Either => "or",
        };
        json!({"field":rule.field,"op":rule.op().id(),"value":rule.value(),"join":join})
    }
}
pub(super) fn rules_json(merge: &MergeState) -> Value {
    merge.filter.iter().map(Value::from).collect()
}

impl From<&SortKey> for Value {
    fn from(key: &SortKey) -> Self {
        json!({"field":key.field,"descending":key.descending()})
    }
}
pub(super) fn sort_json(merge: &MergeState) -> Value {
    merge.sort.iter().map(Value::from).collect()
}

pub(super) fn filter_result(s: &Session) -> CmdResult {
    let merge = &s.merge;
    Ok(json!({"records": merge.rows.len(), "of": merge.source.len(), "rules": rules_json(merge), "sort": sort_json(merge)}))
}

#[cfg(test)]
mod operator_tests {
    use super::{FilterOp, SortKey, select_records};

    #[test]
    fn unicode_groups_and_numeric_ties_refine_only_on_following_columns() {
        let headers = ["Name".into(), "Score".into(), "Note".into()];
        let rows = [["ΣΑΡΑ", "-0", "z"], ["σαρα", "+0", "b"], ["Sara", "2", "a"], ["σαρα", "10", "d"], ["σαρα", "-0.0", "B"], ["ΣΑΡΑ", "7", "a"]]
            .map(|row| row.map(str::to_owned).to_vec());
        let sort = [
            SortKey::new("NAME".into(), false),
            SortKey::new("Score".into(), true),
            SortKey::new("Missing".into(), false),
            SortKey::new("Note".into(), false),
        ];
        assert_eq!(select_records(&headers, &rows, &[], &sort), [2, 3, 5, 1, 4, 0]);
    }

    #[test]
    fn dialog_ids_labels_and_argument_requirements_round_trip_in_order() {
        let expected = [
            ("equal", "Equal to", true),
            ("notEqual", "Not equal to", true),
            ("less", "Less than", true),
            ("greater", "Greater than", true),
            ("lessOrEqual", "Less than or equal", true),
            ("greaterOrEqual", "Greater than or equal", true),
            ("blank", "Is blank", false),
            ("notBlank", "Is not blank", false),
            ("contains", "Contains", true),
            ("notContains", "Does not contain", true),
        ];
        for (op, (id, label, needs_argument)) in FilterOp::ALL.into_iter().zip(expected) {
            assert_eq!((op.id(), op.label(), op.has_value()), (id, label, needs_argument));
            for spelling in [id, label] {
                assert_eq!(FilterOp::parse(spelling), Some(op));
            }
        }
    }

    #[test]
    fn symbols_and_alternate_names_keep_their_meaning() {
        use FilterOp::*;
        for (op, names) in [
            (Equal, &["=", "==", "eq", "equals", "equalto"][..]),
            (NotEqual, &["!=", "<>", "NE", "not-equal-to"]),
            (Less, &["<", "Lt", "LessThan"]),
            (Greater, &[">", "gT", "greater_than"]),
            (LessOrEqual, &["<=", "le", "LESS_than_OR_equal"]),
            (GreaterOrEqual, &[">=", "ge", "greater-than-or-equal"]),
            (Blank, &["empty", "is_blank"]),
            (NotBlank, &["not_empty", "is-not-blank"]),
            (NotContains, &["doesNotContain", "not_contains"]),
        ] {
            for name in names {
                assert_eq!(FilterOp::parse(name), Some(op), "{name}");
            }
        }
    }

    #[test]
    fn normalization_preserves_internal_control_characters_and_handles_long_input() {
        let separated = format!(" greater{}than_or_equal\u{2003}", "-".repeat(100_000));
        assert_eq!(FilterOp::parse(&separated), Some(FilterOp::GreaterOrEqual));
        for invalid in ["", "- _-", "not\tblank", "not\u{00a0}blank", "cøntains", "greaterthanorequalx", "=>"] {
            assert_eq!(FilterOp::parse(invalid), None, "{invalid:?}");
        }
    }
}
