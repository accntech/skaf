//! Copy an OOXML shared formula from its master to another cell.
use super::grid;

pub(in crate::editing) fn translate(
    source: &str,
    row_delta: i64,
    column_delta: i64,
) -> Option<String> {
    let mut result = String::with_capacity(source.len());
    let mut rest = source;
    let (mut before_previous, mut previous) = ("", "");
    while !rest.is_empty() {
        let (token, tail) = next_token(rest)?;
        let next = tail.trim_start();
        let is_qualifier = next.starts_with('!')
            || next.strip_prefix(':').is_some_and(|after| {
                next_token(after.trim_start())
                    .is_some_and(|(_, end)| end.trim_start().starts_with('!'))
            });
        if !is_qualifier && !next.starts_with(['(', '[']) {
            if let Ok((r, c)) = grid::cell_ref(token) {
                result.push_str(&shift_cell(token, r, c, row_delta, column_delta));
            } else if let Some(axis) = axis(token) {
                // An isolated row number is a constant. An isolated column
                // label can be a defined name. Shift only paired endpoints.
                let right = next
                    .strip_prefix(':')
                    .and_then(|after| next_token(after.trim_start()));
                let paired_right = right.is_some_and(|(other, _)| self::axis(other) == Some(axis));
                let paired_left = previous == ":" && self::axis(before_previous) == Some(axis);
                if paired_right || paired_left {
                    result.push_str(&shift_axis(token, axis, row_delta, column_delta));
                } else {
                    result.push_str(token);
                }
            } else {
                result.push_str(token);
            }
        } else {
            result.push_str(token);
        }
        if !token.trim().is_empty() {
            before_previous = previous;
            previous = token;
        }
        rest = tail;
    }
    Some(result)
}

fn next_token(source: &str) -> Option<(&str, &str)> {
    let first = source.chars().next()?;
    let mut chars = source.char_indices().peekable();
    chars.next();
    let end = match first {
        '"' | '\'' => loop {
            let (index, c) = chars.next()?;
            if c == first && chars.next_if(|(_, c)| *c == first).is_none() {
                break index + 1;
            }
        },
        '[' => {
            let mut depth = 1;
            loop {
                let (index, c) = chars.next()?;
                match c {
                    '\'' => {
                        chars.next_if(|(_, c)| matches!(c, '[' | ']' | '#' | '\'' | '@'));
                    }
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            break index + 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        c if identifier(c) => source
            .find(|c: char| !identifier(c))
            .unwrap_or(source.len()),
        c if c.is_whitespace() => source
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(source.len()),
        _ => first.len_utf8(),
    };
    Some(source.split_at(end))
}

fn identifier(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '_' | '.' | '$' | '\\')
        || (!c.is_ascii() && !c.is_whitespace())
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Row,
    Column,
}

fn axis(token: &str) -> Option<Axis> {
    let name = token.strip_prefix('$').unwrap_or(token);
    if name.is_empty() {
        return None;
    }
    if name.bytes().all(|c| c.is_ascii_digit()) {
        let row = name.parse::<u32>().ok()?.checked_sub(1)?;
        grid::coordinate(row, 0).ok()?;
        Some(Axis::Row)
    } else if name.len() <= 3 && name.bytes().all(|c| c.is_ascii_alphabetic()) {
        grid::cell_ref(&format!("{name}1")).ok()?;
        Some(Axis::Column)
    } else {
        None
    }
}

fn shifted(index: u32, delta: i64) -> Option<u32> {
    u32::try_from(i64::from(index).checked_add(delta)?).ok()
}

fn shift_cell(token: &str, row: u32, column: u32, dr: i64, dc: i64) -> String {
    let letters = token
        .trim_start_matches('$')
        .bytes()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    let split = usize::from(token.starts_with('$')) + letters;
    let (column_token, row_token) = token.split_at(split);
    let dc = if column_token.starts_with('$') { 0 } else { dc };
    let dr = if row_token.starts_with('$') { 0 } else { dr };
    if dc == 0 && dr == 0 {
        return token.to_owned();
    }
    let Some(coord) = shifted(row, dr)
        .zip(shifted(column, dc))
        .and_then(|(r, c)| grid::coordinate(r, c).ok())
    else {
        return "#REF!".into();
    };
    let label = grid::reference(coord);
    let (column, row) = label.split_at(
        label
            .bytes()
            .take_while(|c| c.is_ascii_alphabetic())
            .count(),
    );
    let mut result = if dc == 0 {
        column_token.to_owned()
    } else if column_token.bytes().all(|c| c.is_ascii_lowercase()) {
        column.to_ascii_lowercase()
    } else {
        column.to_owned()
    };
    if dr == 0 {
        result.push_str(row_token);
    } else {
        result.push_str(row);
    }
    result
}

fn shift_axis(token: &str, axis: Axis, dr: i64, dc: i64) -> String {
    if token.starts_with('$') {
        return token.to_owned();
    }
    match axis {
        Axis::Row if dr != 0 => token
            .parse::<u32>()
            .ok()
            .and_then(|r| r.checked_sub(1))
            .and_then(|r| shifted(r, dr))
            .and_then(|r| grid::coordinate(r, 0).ok())
            .map_or_else(|| "#REF!".into(), |(row, _)| (row + 1).to_string()),
        Axis::Column if dc != 0 => {
            let cell = format!("{token}1");
            let Ok((_, c)) = grid::cell_ref(&cell) else {
                return token.to_owned();
            };
            let result = shift_cell(&cell, 0, c, 0, dc);
            result.strip_suffix('1').unwrap_or(&result).to_owned()
        }
        _ => token.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::translate;

    #[test]
    fn copies_relative_components_and_preserves_qualifiers() {
        assert_eq!(
            translate(
                "SUM('Q1 O''Brien'!A$2:B3,$C4,$D$5,Jan1:Feb2!C7,[Book.xlsx]A1!b2)",
                2,
                1
            )
            .as_deref(),
            Some("SUM('Q1 O''Brien'!B$2:C5,$C6,$D$5,Jan1:Feb2!D9,[Book.xlsx]A1!c4)")
        );
    }

    #[test]
    fn leaves_literals_functions_and_names_intact() {
        assert_eq!(
            translate(r#"LOG10(A1)+N("A1 ""B2""") + A1_rate + ΣB2 + Table1[[#Data],[A1]] + [Book.xlsx]!named.B2"#,0,2).as_deref(),
            Some(r#"LOG10(C1)+N("A1 ""B2""") + A1_rate + ΣB2 + Table1[[#Data],[A1]] + [Book.xlsx]!named.B2"#)
        );
    }

    #[test]
    fn translates_whole_rows_and_columns_and_checks_both_grid_edges() {
        assert_eq!(
            translate("SUM(A:$C,$2:10,1,A,XFD1,A1048576)", 1, 1).as_deref(),
            Some("SUM(B:$C,$2:11,1,A,#REF!,#REF!)")
        );
        assert_eq!(
            translate("IFERROR(A1,$A$1)", i64::MIN, i64::MAX).as_deref(),
            Some("IFERROR(#REF!,$A$1)")
        );
        assert_eq!(translate("A1+'unfinished", 1, 1), None);
    }
}
