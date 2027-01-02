use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use gridcraft_engine::core::{
    DateSystem,
    date::{datetime_from_serial, serial_from_ymd},
};
use time::{Date, Duration};
use xml_tree::{El, Local};

use super::{Error, Scalar};
use crate::editing::qualified;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterComparison {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

impl FilterComparison {
    fn parse(value: Option<&str>) -> Option<Self> {
        Some(match value.unwrap_or("equal") {
            "equal" => Self::Equal,
            "notEqual" => Self::NotEqual,
            "greaterThan" => Self::Greater,
            "greaterThanOrEqual" => Self::GreaterOrEqual,
            "lessThan" => Self::Less,
            "lessThanOrEqual" => Self::LessOrEqual,
            _ => return None,
        })
    }

    fn xml(self) -> &'static str {
        match self {
            Self::Equal => "equal",
            Self::NotEqual => "notEqual",
            Self::Greater => "greaterThan",
            Self::GreaterOrEqual => "greaterThanOrEqual",
            Self::Less => "lessThan",
            Self::LessOrEqual => "lessThanOrEqual",
        }
    }

    fn accepts(self, cmp: Ordering) -> bool {
        match self {
            Self::Equal => cmp.is_eq(),
            Self::NotEqual => cmp.is_ne(),
            Self::Greater => cmp.is_gt(),
            Self::GreaterOrEqual => cmp.is_ge(),
            Self::Less => cmp.is_lt(),
            Self::LessOrEqual => cmp.is_le(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterCondition {
    pub comparison: FilterComparison,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterPeriod {
    Today,
    Yesterday,
    Tomorrow,
    ThisWeek,
    LastWeek,
    NextWeek,
    ThisMonth,
    LastMonth,
    NextMonth,
    ThisQuarter,
    LastQuarter,
    NextQuarter,
    ThisYear,
    LastYear,
    NextYear,
    YearToDate,
    Month(u8),
    Quarter(u8),
    AboveAverage,
    BelowAverage,
}

impl FilterPeriod {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "today" => Self::Today,
            "yesterday" => Self::Yesterday,
            "tomorrow" => Self::Tomorrow,
            "thisWeek" => Self::ThisWeek,
            "lastWeek" => Self::LastWeek,
            "nextWeek" => Self::NextWeek,
            "thisMonth" => Self::ThisMonth,
            "lastMonth" => Self::LastMonth,
            "nextMonth" => Self::NextMonth,
            "thisQuarter" => Self::ThisQuarter,
            "lastQuarter" => Self::LastQuarter,
            "nextQuarter" => Self::NextQuarter,
            "thisYear" => Self::ThisYear,
            "lastYear" => Self::LastYear,
            "nextYear" => Self::NextYear,
            "yearToDate" => Self::YearToDate,
            "aboveAverage" => Self::AboveAverage,
            "belowAverage" => Self::BelowAverage,
            name if name.starts_with('M') => Self::Month(
                name[1..]
                    .parse()
                    .ok()
                    .filter(|month| (1..=12).contains(month))?,
            ),
            name if name.starts_with('Q') => Self::Quarter(
                name[1..]
                    .parse()
                    .ok()
                    .filter(|quarter| (1..=4).contains(quarter))?,
            ),
            _ => return None,
        })
    }

    fn xml(self) -> String {
        match self {
            Self::Today => "today",
            Self::Yesterday => "yesterday",
            Self::Tomorrow => "tomorrow",
            Self::ThisWeek => "thisWeek",
            Self::LastWeek => "lastWeek",
            Self::NextWeek => "nextWeek",
            Self::ThisMonth => "thisMonth",
            Self::LastMonth => "lastMonth",
            Self::NextMonth => "nextMonth",
            Self::ThisQuarter => "thisQuarter",
            Self::LastQuarter => "lastQuarter",
            Self::NextQuarter => "nextQuarter",
            Self::ThisYear => "thisYear",
            Self::LastYear => "lastYear",
            Self::NextYear => "nextYear",
            Self::YearToDate => "yearToDate",
            Self::AboveAverage => "aboveAverage",
            Self::BelowAverage => "belowAverage",
            Self::Month(month) => return format!("M{month}"),
            Self::Quarter(quarter) => return format!("Q{quarter}"),
        }
        .to_owned()
    }
}

/// Calendar fields for an Excel date group. Missing trailing fields match the whole period.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterDateGroup {
    pub year: u16,
    pub month: Option<u8>,
    pub day: Option<u8>,
    pub hour: Option<u8>,
    pub minute: Option<u8>,
    pub second: Option<u8>,
}

impl FilterDateGroup {
    const NAMES: [&'static str; 6] = ["year", "month", "day", "hour", "minute", "second"];

    fn parse(node: &El) -> Option<Self> {
        let depth = Self::NAMES
            .iter()
            .position(|&name| Some(name) == node.attr("dateTimeGrouping"))?;
        let optional = |index| {
            (depth < index)
                .then_some(None)
                .or_else(|| node.attr(Self::NAMES[index])?.parse().ok().map(Some))
        };
        let result = Self {
            year: node.attr("year")?.parse().ok()?,
            month: optional(1)?,
            day: optional(2)?,
            hour: optional(3)?,
            minute: optional(4)?,
            second: optional(5)?,
        };
        result.valid().then_some(result)
    }

    fn valid(&self) -> bool {
        (1900..=9999).contains(&self.year)
            && self.month.is_none_or(|v| (1..=12).contains(&v))
            && self
                .day
                .is_none_or(|v| self.month.is_some() && (1..=31).contains(&v))
            && self.hour.is_none_or(|v| self.day.is_some() && v < 24)
            && self.minute.is_none_or(|v| self.hour.is_some() && v < 60)
            && self.second.is_none_or(|v| self.minute.is_some() && v < 60)
    }

    fn xml(&self, parent: &El) -> El {
        let mut group = El::new(qualified(parent, "dateGroupItem"));
        let mut grouping = "year";
        for (key, value) in Self::NAMES.into_iter().zip([
            Some(self.year),
            self.month.map(u16::from),
            self.day.map(u16::from),
            self.hour.map(u16::from),
            self.minute.map(u16::from),
            self.second.map(u16::from),
        ]) {
            if let Some(value) = value {
                group.set_attr(key, value);
                grouping = key;
            }
        }
        group.with_attr("dateTimeGrouping", grouping)
    }

    fn matches(&self, sys: DateSystem, serial: f64) -> bool {
        let Some(date) = datetime_from_serial(sys, serial) else {
            return false;
        };
        i32::from(self.year) == date.year
            && self.month.is_none_or(|v| u32::from(v) == date.month)
            && self.day.is_none_or(|v| u32::from(v) == date.day)
            && self.hour.is_none_or(|v| u32::from(v) == date.hour)
            && self.minute.is_none_or(|v| u32::from(v) == date.minute)
            && self.second.is_none_or(|v| u32::from(v) == date.second)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoFilterRule {
    Values {
        values: BTreeSet<String>,
        blanks: bool,
        dates: Vec<FilterDateGroup>,
    },
    Compare {
        first: FilterCondition,
        second: Option<FilterCondition>,
        and: bool,
    },
    Ranked {
        count: u16,
        bottom: bool,
        percent: bool,
    },
    Dynamic(FilterPeriod),
    Color {
        fill: bool,
        rgb: u32,
    },
    Icon {
        set: String,
        index: Option<u8>,
    },
}

impl AutoFilterRule {
    pub(super) fn parse(column: &El, colors: &[(Option<u32>, Option<u32>)]) -> Option<Self> {
        if let Some(choices) = column.child(Local("filters")) {
            if choices
                .elements()
                .any(|node| !matches!(node.local(), "filter" | "dateGroupItem"))
            {
                return None;
            }
            return Some(Self::Values {
                values: choices
                    .children(Local("filter"))
                    .map(|node| node.attr("val").map(str::to_owned))
                    .collect::<Option<_>>()?,
                blanks: on(choices, "blank", false),
                dates: choices
                    .children(Local("dateGroupItem"))
                    .map(FilterDateGroup::parse)
                    .collect::<Option<_>>()?,
            });
        }
        if let Some(compare) = column.child(Local("customFilters")) {
            let mut values = compare.children(Local("customFilter")).map(|node| {
                Some(FilterCondition {
                    comparison: FilterComparison::parse(node.attr("operator"))?,
                    value: node.attr("val")?.to_owned(),
                })
            });
            let first = values.next()??;
            let second = match values.next() {
                Some(value) => Some(value?),
                None => None,
            };
            return values.next().is_none().then_some(Self::Compare {
                first,
                second,
                and: on(compare, "and", false),
            });
        }
        if let Some(rank) = column.child(Local("top10")) {
            let count = rank.attr("val")?.parse::<f64>().ok()?.round() as u16;
            return Some(Self::Ranked {
                count,
                bottom: !on(rank, "top", true),
                percent: on(rank, "percent", false),
            });
        }
        if let Some(color) = column.child(Local("colorFilter")) {
            let index: usize = color.attr("dxfId")?.parse().ok()?;
            let fill = on(color, "cellColor", true);
            let pair = colors.get(index)?;
            return Some(Self::Color {
                fill,
                rgb: if fill { pair.0? } else { pair.1? },
            });
        }
        if let Some(icon) = column.child(Local("iconFilter")) {
            return Some(Self::Icon {
                set: icon.attr("iconSet")?.to_owned(),
                index: icon.attr("iconId").and_then(|index| index.parse().ok()),
            });
        }
        Some(Self::Dynamic(FilterPeriod::parse(
            column.child(Local("dynamicFilter"))?.attr("type")?,
        )?))
    }

    pub(super) fn validate(&self) -> Result<(), Error> {
        let text_valid = |text: &str| {
            text.encode_utf16().count() <= 32767 && text.chars().all(xml_tree::is_xml_char)
        };
        let valid = match self {
            Self::Values { values, dates, .. } => {
                values.len() <= 100_000
                    && values.iter().all(|s| text_valid(s))
                    && dates.iter().all(FilterDateGroup::valid)
            }
            Self::Compare { first, second, .. } => {
                text_valid(&first.value) && second.as_ref().is_none_or(|op| text_valid(&op.value))
            }
            Self::Ranked { count, percent, .. } => {
                *count > 0 && *count <= if *percent { 100 } else { 500 }
            }
            Self::Dynamic(FilterPeriod::Month(month)) => (1..=12).contains(month),
            Self::Dynamic(FilterPeriod::Quarter(quarter)) => (1..=4).contains(quarter),
            Self::Dynamic(_) => true,
            Self::Color { rgb, .. } => *rgb <= 0xFF_FF_FF,
            Self::Icon { set, index } => {
                !set.is_empty()
                    && set.len() <= 40
                    && set.bytes().all(|ch| ch.is_ascii_alphanumeric())
                    && index.is_none_or(|index| index < 5)
            }
        };
        valid
            .then_some(())
            .ok_or(Error::Edit("The filter criteria are invalid."))
    }

    pub(super) fn xml(&self, parent: &El, color_ids: &BTreeMap<(bool, u32), u32>) -> Option<El> {
        Some(match self {
            Self::Values {
                values,
                blanks,
                dates,
            } => {
                let mut criteria = El::new(qualified(parent, "filters"));
                if *blanks {
                    criteria.set_attr("blank", 1);
                }
                for value in values {
                    criteria.push(El::new(qualified(parent, "filter")).with_attr("val", value));
                }
                for date in dates {
                    criteria.push(date.xml(parent));
                }
                criteria
            }
            Self::Compare { first, second, and } => {
                let mut criteria = El::new(qualified(parent, "customFilters"));
                if *and {
                    criteria.set_attr("and", 1);
                }
                for op in std::iter::once(first).chain(second.iter()) {
                    criteria.push(
                        El::new(qualified(parent, "customFilter"))
                            .with_attr("operator", op.comparison.xml())
                            .with_attr("val", &op.value),
                    );
                }
                criteria
            }
            Self::Ranked {
                count,
                bottom,
                percent,
            } => El::new(qualified(parent, "top10"))
                .with_attr("val", *count)
                .with_attr("top", u8::from(!*bottom))
                .with_attr("percent", u8::from(*percent)),
            Self::Dynamic(period) => {
                El::new(qualified(parent, "dynamicFilter")).with_attr("type", period.xml())
            }
            Self::Color { fill, rgb } => El::new(qualified(parent, "colorFilter"))
                .with_attr("dxfId", *color_ids.get(&(*fill, *rgb))?)
                .with_attr("cellColor", u8::from(*fill)),
            Self::Icon { set, index } => {
                let mut el = El::new(qualified(parent, "iconFilter")).with_attr("iconSet", set);
                if let Some(index) = index {
                    el.set_attr("iconId", *index);
                }
                el
            }
        })
    }
}

pub(super) fn on(node: &El, attr: &str, default: bool) -> bool {
    node.attr(attr)
        .map_or(default, |value| matches!(value, "1" | "true"))
}

pub(super) fn display(value: &Scalar) -> Option<String> {
    match value {
        Scalar::Number(value) => Some(value.to_string()),
        Scalar::Boolean(value) => Some(if *value { "TRUE" } else { "FALSE" }.into()),
        Scalar::Text(text) if !text.is_empty() => Some(text.clone()),
        Scalar::Error(error) => Some((*error).to_owned()),
        _ => None,
    }
}

pub(super) struct Matcher<'a> {
    pub rule: &'a AutoFilterRule,
    values: BTreeSet<String>,
    cutoff: Option<f64>,
    when: Option<(f64, f64)>,
    system: DateSystem,
}

pub(super) fn compile_rules<'a>(
    rules: Vec<(u32, &'a AutoFilterRule)>,
    now: f64,
    system: DateSystem,
    numbers: impl Fn(u32, &[(u32, Matcher<'a>)]) -> Vec<f64>,
) -> Vec<(u32, Matcher<'a>)> {
    let (summary, simple): (Vec<_>, Vec<_>) = rules.into_iter().partition(|(_, rule)| {
        matches!(
            rule,
            AutoFilterRule::Ranked { .. }
                | AutoFilterRule::Dynamic(FilterPeriod::AboveAverage | FilterPeriod::BelowAverage)
        )
    });
    let mut available = simple
        .into_iter()
        .map(|(col, rule)| (col, Matcher::new(rule, now, system, Vec::new)))
        .collect::<Vec<_>>();
    let simple_count = available.len();
    for (col, rule) in summary {
        let matched = Matcher::new(rule, now, system, || {
            numbers(col, &available[..simple_count])
        });
        available.push((col, matched));
    }
    available
}

impl<'a> Matcher<'a> {
    pub fn new(
        rule: &'a AutoFilterRule,
        now: f64,
        system: DateSystem,
        numbers: impl FnOnce() -> Vec<f64>,
    ) -> Self {
        let mut out = Self {
            rule,
            values: BTreeSet::new(),
            cutoff: None,
            when: None,
            system,
        };
        match rule {
            AutoFilterRule::Values { values, .. } => {
                out.values = values.iter().map(|v| v.to_lowercase()).collect()
            }
            AutoFilterRule::Ranked {
                count,
                bottom,
                percent,
            } => {
                let mut items = numbers();
                items.sort_unstable_by(f64::total_cmp);
                let requested = if *percent {
                    (items.len() * usize::from(*count)).div_ceil(100)
                } else {
                    usize::from(*count)
                };
                let count = requested.min(items.len());
                if count > 0 {
                    out.cutoff = items
                        .get(if *bottom {
                            count - 1
                        } else {
                            items.len() - count
                        })
                        .copied();
                }
            }
            AutoFilterRule::Dynamic(FilterPeriod::AboveAverage | FilterPeriod::BelowAverage) => {
                let items = numbers();
                if !items.is_empty() {
                    out.cutoff = Some(items.iter().map(|n| n / items.len() as f64).sum());
                }
            }
            AutoFilterRule::Dynamic(period) => out.when = period_range(*period, now, system),
            _ => {}
        }
        out
    }

    pub fn matches<'icon>(
        &self,
        value: &Scalar,
        color: impl FnOnce(bool) -> Option<u32>,
        icon: impl FnOnce() -> Option<(&'icon str, u8)>,
    ) -> bool {
        match self.rule {
            AutoFilterRule::Values { blanks, dates, .. } => {
                display(value).map_or(*blanks, |value| self.values.contains(&value.to_lowercase()))
                    || matches!(value, Scalar::Number(serial) if dates.iter().any(|date| date.matches(self.system, *serial)))
            }
            AutoFilterRule::Compare { first, second, and } => {
                let a = compare(value, first);
                second.as_ref().map_or(a, |second| {
                    if *and {
                        a && compare(value, second)
                    } else {
                        a || compare(value, second)
                    }
                })
            }
            AutoFilterRule::Ranked { bottom, .. } => {
                matches!((value, self.cutoff), (Scalar::Number(value), Some(limit)) if if *bottom { *value <= limit } else { *value >= limit })
            }
            AutoFilterRule::Dynamic(FilterPeriod::AboveAverage) => {
                matches!((value, self.cutoff), (Scalar::Number(value), Some(limit)) if *value > limit)
            }
            AutoFilterRule::Dynamic(FilterPeriod::BelowAverage) => {
                matches!((value, self.cutoff), (Scalar::Number(value), Some(limit)) if *value < limit)
            }
            AutoFilterRule::Dynamic(FilterPeriod::Month(month)) => {
                matches!(value, Scalar::Number(serial) if datetime_from_serial(self.system, *serial).is_some_and(|date| date.month == u32::from(*month)))
            }
            AutoFilterRule::Dynamic(FilterPeriod::Quarter(quarter)) => {
                matches!(value, Scalar::Number(serial) if datetime_from_serial(self.system, *serial).is_some_and(|date| date.month.saturating_sub(1) / 3 + 1 == u32::from(*quarter)))
            }
            AutoFilterRule::Dynamic(_) => {
                matches!((value, self.when), (Scalar::Number(value), Some((start, end))) if (start..end).contains(value))
            }
            AutoFilterRule::Color { fill, rgb } => color(*fill) == Some(*rgb),
            AutoFilterRule::Icon { set, index } => match index {
                Some(index) => icon() == Some((set, *index)),
                None => icon().is_none(),
            },
        }
    }
}

pub(super) fn compare(value: &Scalar, rule: &FilterCondition) -> bool {
    if let Scalar::Number(value) = value
        && let Ok(limit) = rule.value.trim().parse::<f64>()
        && limit.is_finite()
    {
        return value
            .partial_cmp(&limit)
            .is_some_and(|cmp| rule.comparison.accepts(cmp));
    }
    let value = display(value).unwrap_or_default().to_lowercase();
    let expected = rule.value.to_lowercase();
    match rule.comparison {
        FilterComparison::Equal => wildcard(&value, &expected),
        FilterComparison::NotEqual => !wildcard(&value, &expected),
        comparison => comparison.accepts(value.cmp(&expected)),
    }
}

fn wildcard(text: &str, pattern: &str) -> bool {
    #[derive(PartialEq)]
    enum Token {
        Any,
        One,
        Literal(char),
    }
    let mut chars = pattern.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(ch) = chars.next() {
        tokens.push(match ch {
            '*' => Token::Any,
            '?' => Token::One,
            '~' if matches!(chars.peek(), Some('*' | '?' | '~')) => {
                Token::Literal(chars.next().unwrap_or('~'))
            }
            ch => Token::Literal(ch),
        });
    }
    let text: Vec<_> = text.chars().collect();
    let (mut i, mut j, mut retry) = (0, 0, None);
    while let Some(&ch) = text.get(i) {
        match tokens.get(j) {
            Some(Token::One) => {
                i += 1;
                j += 1;
            }
            Some(Token::Literal(next)) if ch == *next => {
                i += 1;
                j += 1;
            }
            Some(Token::Any) => {
                j += 1;
                retry = Some((i, j));
            }
            _ => {
                let Some((next, after)) = retry else {
                    return false;
                };
                i = next + 1;
                j = after;
                retry = Some((i, j));
            }
        }
    }
    tokens[j..].iter().all(|token| *token == Token::Any)
}

fn period_range(period: FilterPeriod, now: f64, system: DateSystem) -> Option<(f64, f64)> {
    let today = datetime_from_serial(system, now)?;
    let current = Date::from_calendar_date(
        today.year,
        time::Month::try_from(u8::try_from(today.month).ok()?).ok()?,
        today.day.try_into().ok()?,
    )
    .ok()?;
    let serial = |day: Date| {
        serial_from_ymd(
            system,
            i64::from(day.year()),
            i64::from(u8::from(day.month())),
            i64::from(day.day()),
        )
    };
    let by_day = |offset| Some((now.floor() + offset, now.floor() + offset + 1.));
    let by_week = |offset: i64| {
        let start = current
            - Duration::days(i64::from(current.weekday().number_days_from_sunday()) - offset * 7);
        Some((serial(start)?, serial(start + Duration::days(7))?))
    };
    let by_month = |size, offset| {
        let start =
            i64::from(today.year) * 12 + (i64::from(today.month) - 1) / size * size + offset * size;
        let end = start + size;
        Some((
            serial_from_ymd(system, start / 12, start % 12 + 1, 1)?,
            serial_from_ymd(system, end / 12, end % 12 + 1, 1)?,
        ))
    };
    use FilterPeriod::*;
    match period {
        Today => by_day(0.),
        Yesterday => by_day(-1.),
        Tomorrow => by_day(1.),
        ThisWeek => by_week(0),
        LastWeek => by_week(-1),
        NextWeek => by_week(1),
        ThisMonth => by_month(1, 0),
        LastMonth => by_month(1, -1),
        NextMonth => by_month(1, 1),
        ThisQuarter => by_month(3, 0),
        LastQuarter => by_month(3, -1),
        NextQuarter => by_month(3, 1),
        ThisYear => by_month(12, 0),
        LastYear => by_month(12, -1),
        NextYear => by_month(12, 1),
        YearToDate => Some((
            serial_from_ymd(system, i64::from(today.year), 1, 1)?,
            now.floor() + 1.,
        )),
        _ => None,
    }
}
