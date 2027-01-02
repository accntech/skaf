use crate::{CellKind, CellStyle, editing::style::format_cell_value};

/// Convert unambiguous amounts only when the spreadsheet can display them as copied.
pub(super) fn read(text: &str, style: &mut CellStyle) -> Option<f64> {
    let (body, sign) = if let Some(body) = text.strip_prefix('(') {
        (body.strip_suffix(')')?, "()")
    } else if let Some(body) = text.strip_prefix(['-', '+']) {
        (body, &text[..1])
    } else {
        (text, "")
    };
    let numeric_char = |c: char| c.is_ascii_digit() || c == '.';
    let first = body.find(numeric_char)?;
    let end = body.rfind(numeric_char)? + 1;
    let (prefix, digits, suffix) = (&body[..first], &body[first..end], &body[end..]);
    let spaces = [' ', '\u{a0}', '\u{202f}'];
    let percent = suffix.trim_start_matches(spaces) == "%";
    if (!prefix.is_empty() && !currency(prefix.trim_end_matches(spaces)))
        || (!suffix.is_empty() && !percent && !currency(suffix.trim_start_matches(spaces)))
        || (!prefix.is_empty() && !suffix.is_empty())
    {
        return None;
    }

    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let grouped = whole.contains(',');
    let mut groups = whole.split(',');
    let leading = groups.next()?;
    if (leading.starts_with('0') && (leading.len() > 1 || grouped))
        || (grouped && (!(1..=3).contains(&leading.len()) || groups.any(|part| part.len() != 3)))
        || !digits
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b','))
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        || digits.bytes().filter(u8::is_ascii_digit).count() > 15
    {
        return None;
    }
    let mut value = digits.replace(',', "").parse::<f64>().ok()?;
    if sign == "-" || sign == "()" {
        value = -value;
    }
    if percent {
        value /= 100.;
    }

    let raw = value.to_string();
    if format_cell_value(&raw, CellKind::Number, None, false).text == text {
        return Some(value);
    }
    let mut code = String::new();
    push_literal(&mut code, prefix);
    code.push_str(if grouped {
        "#,##0"
    } else if whole.is_empty() {
        "#"
    } else {
        "0"
    });
    if !fraction.is_empty() {
        code.push('.');
        code.extend(std::iter::repeat_n('0', fraction.len()));
    }
    if percent {
        push_literal(&mut code, suffix.strip_suffix('%')?);
        code.push('%');
    } else {
        push_literal(&mut code, suffix);
    }
    let code = match sign {
        "()" => format!("{code};({code})"),
        "+" => format!("+{code};-{code};+{code}"),
        _ => code,
    };
    if crate::editing::style::format_code(&raw, CellKind::Number, &code, false).text != text {
        return None;
    }
    style.set_number_format(&code);
    Some(value)
}

fn currency(text: &str) -> bool {
    matches!(
        text,
        "$" | "₱" | "€" | "£" | "¥" | "₹" | "₩" | "₫" | "₽" | "₪" | "฿"
    )
}

fn push_literal(code: &mut String, text: &str) {
    if !text.is_empty() {
        code.push('"');
        code.push_str(text);
        code.push('"');
    }
}
