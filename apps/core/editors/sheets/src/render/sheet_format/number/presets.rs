use skaf_sheets_engine::CellStyle;

pub(super) const MAX_DECIMALS: u8 = 30;
pub(super) const LONG_DATE: &str = "dddd, mmmm d, yyyy";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Category {
    General,
    Number,
    Currency,
    Accounting,
    Date,
    Time,
    Percentage,
    Fraction,
    Scientific,
    Text,
    Special,
    Custom,
}

use Category::*;

pub(super) const CATEGORIES: [Category; 12] = [
    General, Number, Currency, Accounting, Date, Time, Percentage, Fraction, Scientific, Text,
    Special, Custom,
];

pub(super) const RIBBON_OPTIONS: [(Category, &str, &str, &str); 11] = [
    (General, "General", "General", "1234.5"),
    (Number, "Number", "0.00", "1234.50"),
    (Currency, "Currency", "$#,##0.00;($#,##0.00)", "$1,234.50"),
    (
        Accounting,
        "Accounting",
        r#"_($* #,##0.00_);_($* (#,##0.00);_($* "-"??_);_(@_)"#,
        "$   1,234.50",
    ),
    (Date, "Short Date", "m/d/yyyy", "12/30/2026"),
    (Date, "Long Date", LONG_DATE, "Wednesday, December 30, 2026"),
    (Time, "Time", "h:mm:ss AM/PM", "12:30:00 PM"),
    (Percentage, "Percentage", "0.00%", "12.50%"),
    (Fraction, "Fraction", "# ?/?", "1 1/2"),
    (Scientific, "Scientific", "0.00E+00", "1.23E+03"),
    (Text, "Text", "@", "PO-0042"),
];

pub(super) const CURRENCIES: [(&str, &str); 8] = [
    ("None", ""),
    ("$ · US Dollar", "$"),
    ("₱ · Philippine Peso", "₱"),
    ("€ · Euro", "€"),
    ("£ · British Pound", "£"),
    ("¥ · Japanese Yen", "¥"),
    ("CA$ · Canadian Dollar", "CA$"),
    ("A$ · Australian Dollar", "A$"),
];

const DATES: [(&str, &str); 7] = [
    ("Month/day/year · 3/14/2012", "m/d/yyyy"),
    (
        "Full date with weekday · Wednesday, March 14, 2012",
        LONG_DATE,
    ),
    ("Day, month, short year · 14-Mar-12", "d-mmm-yy"),
    ("Day and month · 14-Mar", "d-mmm"),
    ("Month and short year · Mar-12", "mmm-yy"),
    ("Year-month-day · 2012-03-14", "yyyy-mm-dd"),
    ("Day/month/year · 14/03/2012", "dd/mm/yyyy"),
];

const TIMES: [(&str, &str); 7] = [
    ("12-hour with seconds · 1:30:55 PM", "h:mm:ss AM/PM"),
    ("12-hour without seconds · 1:30 PM", "h:mm AM/PM"),
    ("24-hour without seconds · 13:30", "h:mm"),
    ("24-hour with seconds · 13:30:55", "h:mm:ss"),
    ("Minutes and seconds · 30:55", "mm:ss"),
    ("Elapsed hours, minutes and seconds · 37:30:55", "[h]:mm:ss"),
    ("Date and 24-hour time · 3/14/2012 13:30", "m/d/yyyy h:mm"),
];

const FRACTIONS: [(&str, &str); 9] = [
    ("Up to one digit in the denominator", "# ?/?"),
    ("Up to two digits in the denominator", "# ??/??"),
    ("Up to three digits in the denominator", "# ???/???"),
    ("Halves (denominator 2)", "# ?/2"),
    ("Quarters (denominator 4)", "# ?/4"),
    ("Eighths (denominator 8)", "# ?/8"),
    ("Sixteenths (denominator 16)", "# ??/16"),
    ("Tenths (denominator 10)", "# ?/10"),
    ("Hundredths (denominator 100)", "# ??/100"),
];

const SPECIAL_TYPES: [(&str, &str); 4] = [
    ("ZIP Code", "00000"),
    ("ZIP Code + 4", "00000-0000"),
    ("Phone Number", "[<=9999999]###-####;(###) ###-####"),
    ("Social Security Number", "000-00-0000"),
];

pub(super) const NEGATIVES: [(&str, Negative); 4] = [
    ("Minus sign", Negative::Minus),
    ("Red", Negative::Red),
    ("Parentheses", Negative::Parentheses),
    ("Red parentheses", Negative::RedParentheses),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Negative {
    #[default]
    Minus,
    Red,
    Parentheses,
    RedParentheses,
}

impl Category {
    pub(super) fn label(self) -> &'static str {
        match self {
            General => "General",
            Number => "Number",
            Currency => "Currency",
            Accounting => "Accounting",
            Date => "Date",
            Time => "Time",
            Percentage => "Percentage",
            Fraction => "Fraction",
            Scientific => "Scientific",
            Text => "Text",
            Special => "Special",
            Custom => "Custom",
        }
    }

    pub(super) fn uses_decimals(self) -> bool {
        matches!(
            self,
            Number | Currency | Accounting | Percentage | Scientific
        )
    }

    pub(super) fn types(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Date => &DATES,
            Time => &TIMES,
            Fraction => &FRACTIONS,
            Special => &SPECIAL_TYPES,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub category: Category,
    pub decimals: u8,
    pub grouped: bool,
    pub currency: &'static str,
    pub negative: Negative,
    pub format_type: &'static str,
}

impl Settings {
    pub(super) fn new(category: Category) -> Self {
        Self {
            category,
            decimals: 2,
            grouped: false,
            currency: "$",
            negative: if category == Currency {
                Negative::Parentheses
            } else {
                Negative::Minus
            },
            format_type: category.types().first().map_or("", |&(_, code)| code),
        }
    }

    pub(super) fn read(style: &CellStyle) -> Self {
        let code = style.number_format_code();
        if code.eq_ignore_ascii_case("general") {
            return Self::new(General);
        }
        if code == "@" {
            return Self::new(Text);
        }
        for category in [Date, Time, Fraction, Special] {
            if let Some(&(_, format_type)) = category
                .types()
                .iter()
                .find(|&&(_, candidate)| candidate.eq_ignore_ascii_case(code))
            {
                return Self {
                    format_type,
                    ..Self::new(category)
                };
            }
        }

        let decimals = precision(code).unwrap_or(0);
        if decimals <= MAX_DECIMALS {
            let mut options = Self {
                decimals,
                ..Self::new(Number)
            };
            for category in [Number, Currency, Accounting, Percentage, Scientific] {
                options.category = category;
                match category {
                    Number => {
                        for grouped in [false, true] {
                            options.grouped = grouped;
                            for (_, negative) in NEGATIVES {
                                options.negative = negative;
                                if options.code() == code {
                                    return options;
                                }
                            }
                        }
                    }
                    Currency => {
                        for (_, currency) in CURRENCIES {
                            options.currency = currency;
                            for (_, negative) in NEGATIVES {
                                options.negative = negative;
                                if options.code() == code {
                                    return options;
                                }
                            }
                        }
                    }
                    Accounting => {
                        for (_, currency) in CURRENCIES {
                            options.currency = currency;
                            if options.code() == code {
                                return options;
                            }
                        }
                    }
                    _ if options.code() == code => return options,
                    _ => {}
                }
            }
        }

        match style.num_fmt_id {
            37..=40 => Self {
                decimals,
                grouped: true,
                negative: if matches!(style.num_fmt_id, 38 | 40) {
                    Negative::RedParentheses
                } else {
                    Negative::Parentheses
                },
                ..Self::new(Number)
            },
            48 => Self {
                decimals,
                ..Self::new(Scientific)
            },
            _ => Self::new(Custom),
        }
    }

    pub(super) fn code(self) -> String {
        let zeros = "0".repeat(self.decimals.into());
        let decimal = if zeros.is_empty() {
            String::new()
        } else {
            format!(".{zeros}")
        };
        let currency = match self.currency {
            "" | "$" => self.currency.to_owned(),
            symbol => format!("[${symbol}]"),
        };
        let numeric = |base| format!("{base}{decimal}");
        match self.category {
            General => "General".into(),
            Text => "@".into(),
            Date | Time | Fraction | Special => self.format_type.into(),
            Number => with_negative(
                numeric(if self.grouped { "#,##0" } else { "0" }),
                self.negative,
            ),
            Currency => with_negative(format!("{currency}{}", numeric("#,##0")), self.negative),
            Accounting => {
                let amount = numeric("#,##0");
                let padding = "?".repeat(self.decimals.into());
                format!(
                    r#"_({currency}* {amount}_);_({currency}* ({amount});_({currency}* "-"{padding}_);_(@_)"#
                )
            }
            Percentage => format!("0{decimal}%"),
            Scientific => format!("0{decimal}E+00"),
            Custom => String::new(),
        }
    }

    pub(super) fn ribbon_label(self) -> &'static str {
        match self.category {
            Date if self.format_type.eq_ignore_ascii_case(LONG_DATE) => "Long Date",
            Date => "Short Date",
            Special => "Custom",
            other => other.label(),
        }
    }
}

fn with_negative(positive: String, negative: Negative) -> String {
    match negative {
        Negative::Minus => positive,
        Negative::Red => format!("{positive};[Red]{positive}"),
        Negative::Parentheses => format!("{positive};({positive})"),
        Negative::RedParentheses => format!("{positive};[Red]({positive})"),
    }
}

// Locate a decimal point and its digit placeholders in a numeric section. Keep
// quoted/escaped text, exponent widths, scaling commas and bracket codes intact.
fn decimal_run(section: &str) -> Option<(usize, usize, usize)> {
    let mut chars = section.char_indices();
    let mut digits_end = None;
    let mut decimal = None;
    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' => {
                for (_, ch) in chars.by_ref() {
                    if ch == '"' {
                        break;
                    }
                }
            }
            '[' => {
                for (_, ch) in chars.by_ref() {
                    if ch == ']' {
                        break;
                    }
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            '0' | '#' | '?' if decimal.is_none_or(|(_, end)| end == index) => {
                digits_end = Some(index + 1);
                if let Some((_, end)) = &mut decimal {
                    *end = index + 1;
                }
            }
            '.' if decimal.is_none() => decimal = Some((index, index + 1)),
            'e' | 'E'
                if chars
                    .clone()
                    .next()
                    .is_some_and(|(_, ch)| matches!(ch, '+' | '-')) =>
            {
                break;
            }
            'd' | 'D' | 'm' | 'M' | 'y' | 'Y' | 'h' | 'H' | 's' | 'S' | '/' | '@' => return None,
            _ => {}
        }
    }
    let digits_end = digits_end?;
    let (start, end) = decimal.unwrap_or((digits_end, digits_end));
    Some((start, end, end.saturating_sub(start + 1)))
}

fn sections(code: &str) -> impl Iterator<Item = &str> {
    let mut remaining = Some(code);
    std::iter::from_fn(move || {
        let text = remaining.take()?;
        let mut quoted = false;
        let mut chars = text.char_indices();
        while let Some((index, ch)) = chars.next() {
            match ch {
                '"' => quoted = !quoted,
                '\\' | '_' | '*' if !quoted => {
                    chars.next();
                }
                ';' if !quoted => {
                    remaining = Some(&text[index + 1..]);
                    return Some(&text[..index]);
                }
                _ => {}
            }
        }
        Some(text)
    })
}

fn precision(code: &str) -> Option<u8> {
    let (_, _, places) = decimal_run(sections(code).next()?)?;
    u8::try_from(places).ok()
}

pub(super) fn general_precision(sample: &str) -> u8 {
    let mantissa = sample.split(['e', 'E']).next().unwrap_or("");
    mantissa.split_once('.').map_or(0, |(_, fraction)| {
        fraction.len().min(usize::from(MAX_DECIMALS)) as u8
    })
}

pub(super) fn adjust(style: &mut CellStyle, increase: bool, general_places: u8) {
    let settings = Settings::read(style);
    let code = style.number_format_code();
    let next = |places: u8| {
        if increase {
            places.saturating_add(1).min(MAX_DECIMALS)
        } else {
            places.saturating_sub(1)
        }
    };
    if settings.category == General {
        let decimals = next(general_places);
        if decimals != general_places {
            style.set_number_format(
                &Settings {
                    decimals,
                    ..Settings::new(Number)
                }
                .code(),
            );
        }
        return;
    }
    if settings.category == Accounting {
        let decimals = next(settings.decimals);
        if decimals != settings.decimals {
            style.set_number_format(
                &Settings {
                    decimals,
                    ..settings
                }
                .code(),
            );
        }
        return;
    }
    if !settings.category.uses_decimals() && settings.category != Custom {
        return;
    }
    if precision(code).is_none() {
        return;
    }

    let updated = sections(code)
        .enumerate()
        .map(|(index, section)| {
            if index >= 3 {
                return section.to_owned();
            }
            let Some((start, end, places)) = decimal_run(section) else {
                return section.to_owned();
            };
            let Ok(places) = u8::try_from(places) else {
                return section.to_owned();
            };
            let count = next(places);
            if count == places {
                return section.to_owned();
            }
            let mut output = section[..start].to_owned();
            if count > 0 {
                output.push('.');
                if places > 0 {
                    let kept = count.min(places) as usize;
                    output.push_str(&section[start + 1..start + 1 + kept]);
                }
                if increase {
                    output.push('0');
                }
            }
            output.push_str(&section[end..]);
            output
        })
        .collect::<Vec<_>>()
        .join(";");
    style.set_number_format(&updated);
}
