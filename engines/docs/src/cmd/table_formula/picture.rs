use std::ops::Range;

use super::format_result;

const FIELD_LIMIT: usize = 64;

fn with_field_limit(text: &str) -> Option<&str> {
    let max = text.char_indices().nth(FIELD_LIMIT).map_or(text.len(), |(offset, _)| offset);
    (max != 0).then_some(&text[..max])
}

pub(super) fn table_picture(switch: &str) -> Option<&str> {
    let argument = switch.split_once(r"\#")?.1.trim_start();
    let raw = argument
        .strip_prefix('"')
        .map_or_else(|| argument.split_whitespace().next().unwrap_or_default(), |quoted| quoted.split('"').next().unwrap_or_default());
    with_field_limit(raw)
}

fn unescaped_switch(text: &str, opcode: char, skip_literals: bool) -> Option<usize> {
    let mut escaped = false;
    let mut quoting = false;
    let mut previous = 0;
    for (index, character) in text.char_indices() {
        if escaped {
            if character == opcode && !quoting {
                return Some(previous);
            }
            if character == '\\' || !skip_literals {
                escaped = false;
                continue;
            }
        }
        if skip_literals && character == '\'' {
            quoting = !quoting;
        }
        escaped = character == '\\';
        previous = index;
    }
    None
}

pub(super) fn merge_picture(instruction: &str) -> Option<(String, Option<Range<usize>>)> {
    if !instruction.contains(r"\#") {
        return None;
    }
    let mut tokens = super::super::references::field_words_with_offsets(instruction);
    let (switch, position) = tokens.find_map(|token| {
        let offset = (!token.quoted).then(|| unescaped_switch(&token.text, '#', false)).flatten()?;
        Some((token, offset + 2))
    })?;
    let next;
    let (argument, quoted, offset) = if position < switch.text.len() {
        (&switch.text[position..], false, switch.start + position)
    } else {
        next = tokens.next()?;
        if !next.quoted && next.text.starts_with('\\') {
            return None;
        }
        (next.text.as_str(), next.quoted, next.start)
    };
    let argument = if quoted { argument } else { &argument[..unescaped_switch(argument, '*', true).unwrap_or(argument.len())] };
    let span = (!quoted).then_some(offset..offset + argument.len());
    Some((with_field_limit(argument)?.to_owned(), span))
}

#[derive(Clone, Copy)]
struct Symbol {
    character: char,
    literal: bool,
}

impl Symbol {
    fn slot(self) -> bool {
        !self.literal && matches!(self.character, '#' | '0' | 'x' | ',' | '.')
    }
}

fn select_section(picture: &str, number: f64) -> (&str, bool) {
    let mut literal = false;
    let mut sections = picture.split(|character| {
        if character == '\'' {
            literal = !literal;
        }
        character == ';' && !literal
    });
    let first = sections.next().unwrap_or_default();
    let next = if number < 0. {
        sections.next()
    } else if number == 0. {
        sections.nth(1)
    } else {
        None
    };
    next.map_or((first, true), |selected| (selected, false))
}

fn symbols(text: &str) -> Vec<Symbol> {
    let mut literal = false;
    let mut result = Vec::new();
    for character in text.chars() {
        if character == '\'' {
            literal = !literal;
        } else {
            result.push(Symbol { character, literal });
        }
    }
    result
}

fn numeric_start(items: &[Symbol], index: usize) -> bool {
    let at = |index| items.get(index).copied();
    let placeholder = |index: usize| {
        let Some(Symbol { character, literal: false }) = at(index) else {
            return false;
        };
        match character {
            '0' | '#' => true,
            'x' => {
                let neighbors = [index.checked_sub(1).and_then(at), at(index + 1)];
                neighbors.iter().flatten().any(|neighbor| neighbor.slot())
                    || !neighbors.iter().flatten().any(|neighbor| !neighbor.literal && neighbor.character.is_alphabetic())
            }
            _ => false,
        }
    };
    placeholder(index)
        || (matches!(at(index), Some(Symbol { character: '.', literal: false }))
            && !index.checked_sub(1).and_then(at).is_some_and(|previous| previous.character.is_alphabetic())
            && placeholder(index + 1))
}

#[derive(Default)]
struct Digits {
    trim_to: Option<usize>,
    group: bool,
    min_whole: usize,
    min_decimal: usize,
    max_decimal: usize,
}

impl Digits {
    fn parse(core: &[Symbol]) -> Self {
        let mut result = Self::default();
        let mut fractional = false;
        for item in core {
            match (fractional, item.character) {
                (false, '.') => fractional = true,
                (false, ',') => result.group = true,
                (false, 'x') if result.trim_to.is_none() => {
                    result.trim_to = Some(1);
                    result.min_whole = 0;
                }
                (false, 'x' | '0' | '#') => {
                    if let Some(width) = &mut result.trim_to {
                        *width += 1;
                    }
                    if item.character == '0' {
                        result.min_whole = FIELD_LIMIT.min(result.min_whole + 1);
                    }
                }
                (true, '0' | '#' | 'x') => {
                    result.max_decimal = 15.min(result.max_decimal + 1);
                    result.min_decimal += usize::from(item.character == '0');
                    if item.character == 'x' {
                        break;
                    }
                }
                _ => {}
            }
        }
        result.min_decimal = result.max_decimal.min(result.min_decimal);
        result
    }

    fn write(&self, output: &mut String, rounded: f64) {
        let rendered = format!("{:.*}", self.max_decimal, rounded);
        let (whole, fraction) = rendered.split_once('.').unwrap_or((&rendered, ""));
        let kept = self.trim_to.map_or(whole, |width| &whole[whole.len().saturating_sub(width)..]);
        let kept = kept.trim_start_matches('0');
        let padding = self.min_whole.saturating_sub(kept.len());
        let whole_width = padding + kept.len();
        let digits = std::iter::repeat_n('0', padding).chain(kept.chars());
        for (index, digit) in digits.enumerate() {
            if self.group && index != 0 && (whole_width - index).is_multiple_of(3) {
                output.push(',');
            }
            output.push(digit);
        }
        let decimal_length = fraction.trim_end_matches('0').len().max(self.min_decimal);
        if decimal_length > 0 {
            output.push('.');
            output.push_str(&fraction[..decimal_length]);
        }
    }
}

pub fn format_picture(value: f64, picture: &str) -> String {
    let (section, first) = select_section(picture, value);
    let items = symbols(section);
    let Some(start) = (0..items.len()).find(|&index| numeric_start(&items, index)) else {
        return items.into_iter().map(|item| item.character).collect();
    };
    let end = start + items[start..].iter().take_while(|item| item.slot()).count();
    let digits = Digits::parse(&items[start..end]);
    let percent = items.iter().any(|item| !item.literal && item.character == '%');
    let scaled = if percent { value.abs() * 100. } else { value.abs() };
    let precision = 10f64.powi(digits.max_decimal as i32);
    let rounded = (scaled * precision).round() / precision;
    if !rounded.is_finite() {
        return format_result(value);
    }
    let show_minus = first && value < 0. && rounded != 0.;
    let show_plus = first && !show_minus && rounded != 0.;
    let (prefix, suffix) = (&items[..start], &items[end..]);
    let mut output = String::new();
    if show_minus && !prefix.iter().any(|item| !item.literal && matches!(item.character, '+' | '-')) {
        output.push('-');
    }
    for item in prefix {
        let character = if first && !item.literal && matches!(item.character, '-' | '+') {
            if show_minus {
                '-'
            } else if show_plus && item.character == '+' {
                '+'
            } else {
                ' '
            }
        } else {
            item.character
        };
        output.push(character);
    }
    digits.write(&mut output, rounded);
    output.extend(suffix.iter().map(|item| item.character));
    output
}
