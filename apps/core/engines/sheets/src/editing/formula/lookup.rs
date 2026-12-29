//! Reference operators keep their coordinates so callers can use the resulting
//! area in aggregates, further lookups, and implicit intersections.
use super::{Address, Arg, NA, REF, Scalar, VALUE, compare, grid, parser, text};

pub(super) fn range(key: Address, h: usize, w: usize) -> Result<Arg, Scalar> {
    let last = |pos: u32, n: usize| u32::try_from(n).ok()?.checked_sub(1)?.checked_add(pos);
    grid::coordinate(last(key.1, h).ok_or(REF)?, last(key.2, w).ok_or(REF)?).map_err(|_| REF)?;
    Ok(Arg::range(key, h, w))
}
pub(super) fn metadata(
    name: &str,
    args: &[Arg],
    origin: Address,
) -> Option<Result<Scalar, Scalar>> {
    let n = match (name, args) {
        ("ISREF", [arg]) => {
            return Some(if arg.scalar() == &Scalar::Unknown {
                Err(Scalar::Unknown)
            } else {
                Ok(Scalar::Boolean(arg.is_ref()))
            });
        }
        ("ROW", []) => origin.1 as usize + 1,
        ("COLUMN", []) => origin.2 as usize + 1,
        ("ROW" | "COLUMN" | "ROWS" | "COLUMNS", [arg]) => {
            let Some((_, r, c)) = arg.reference else {
                return Some(Err(match arg.scalar() {
                    e @ (Scalar::Unknown | Scalar::Error(_)) => e.clone(),
                    _ => VALUE,
                }));
            };
            match name {
                "ROW" => r as usize + 1,
                "COLUMN" => c as usize + 1,
                "ROWS" => arg.rows,
                _ => arg.columns,
            }
        }
        _ => return None,
    };
    Some(Ok(Scalar::Number(n as f64)))
}

fn optional(args: &[Arg], idx: usize, default: f64) -> Result<f64, Scalar> {
    args.get(idx)
        .filter(|v| !v.is_missing())
        .map_or(Ok(default), Arg::numeric)
}
fn flag(args: &[Arg], idx: usize) -> Result<bool, Scalar> {
    args.get(idx)
        .filter(|v| !v.is_missing())
        .map_or(Ok(true), |v| v.scalar().logical())
}

pub(super) fn call(
    name: &str,
    a: &[Arg],
    origin: Address,
    sheets: &[String],
) -> Option<Result<Arg, Scalar>> {
    Some(match (name, a.len()) {
        ("OFFSET", 3..=5) => offset(a),
        ("INDEX", 2..=3) => index(a),
        ("INDIRECT", 1..=2) => indirect(a, origin, sheets),
        ("ADDRESS", 2..=5) => address(a).map(Arg::new),
        ("HLOOKUP" | "VLOOKUP", 3..=4) | ("LOOKUP" | "MATCH", 2..=3) => {
            search(name, a).map(Arg::new)
        }
        _ => return None,
    })
}
fn base(arg: &Arg) -> Result<Address, Scalar> {
    arg.reference.ok_or_else(|| match arg.scalar() {
        e @ (Scalar::Error(_) | Scalar::Unknown) => e.clone(),
        _ => VALUE,
    })
}
fn offset(a: &[Arg]) -> Result<Arg, Scalar> {
    let (s, r, c) = base(&a[0])?;
    let shift = |p: u32, n: f64| p.checked_add_signed(n as i32).ok_or(REF);
    let r = shift(r, a[1].numeric()?)?;
    let c = shift(c, a[2].numeric()?)?;
    let h = optional(a, 3, a[0].rows as f64)? as usize;
    let w = optional(a, 4, a[0].columns as f64)? as usize;
    range((s, r, c), h, w)
}
fn index(a: &[Arg]) -> Result<Arg, Scalar> {
    let (s, r, c) = base(&a[0])?;
    let (h, w) = (a[0].rows, a[0].columns);
    let mut i = a[1].numeric()?.trunc();
    let mut j = optional(a, 2, if w == 1 { 1. } else { 0. })?.trunc();
    if h == 1 && a.len() == 2 {
        j = i;
        i = 1.
    }
    if i < 0. || j < 0. {
        return Err(VALUE);
    }
    if i > h as f64 || j > w as f64 {
        return Err(REF);
    }
    let key = (
        s,
        r + (i as u32).saturating_sub(1),
        c + (j as u32).saturating_sub(1),
    );
    range(
        key,
        if i == 0. { h } else { 1 },
        if j == 0. { w } else { 1 },
    )
}
fn indirect(a: &[Arg], origin: Address, sheets: &[String]) -> Result<Arg, Scalar> {
    if !flag(a, 1)? {
        return Err(Scalar::Unknown);
    }
    parser::indirect(&text::display(a[0].scalar())?, origin.0, sheets).ok_or(REF)
}
fn address(a: &[Arg]) -> Result<Scalar, Scalar> {
    let r = a[0].numeric()? as u32;
    let c = a[1].numeric()? as u32;
    if r == 0 || c == 0 || grid::coordinate(r - 1, c - 1).is_err() {
        return Err(VALUE);
    }
    let mode = optional(a, 2, 1.)? as usize;
    if !(1..=4).contains(&mode) {
        return Err(VALUE);
    }
    let (abs_r, abs_c) = (mode <= 2, mode % 2 == 1);
    let mut out = String::new();
    if let Some(sheet) = a.get(4) {
        let sheet = text::display(sheet.scalar())?;
        if sheet.contains(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '.' | '[' | ']')) {
            out = format!("'{}'!", sheet.replace('\'', "''"));
        } else {
            out = format!("{sheet}!")
        }
    }
    if flag(a, 3)? {
        let label = grid::reference((0, c - 1));
        if abs_c {
            out.push('$')
        }
        out.push_str(&label[..label.len() - 1]);
        if abs_r {
            out.push('$')
        }
        out.push_str(&r.to_string());
    } else {
        let part = |abs, n: u32| if abs { n.to_string() } else { format!("[{n}]") };
        out.push_str(&format!("R{}C{}", part(abs_r, r), part(abs_c, c)));
    }
    Ok(Scalar::Text(out))
}

fn search(name: &str, a: &[Arg]) -> Result<Scalar, Scalar> {
    let needle = a[0].scalar();
    if matches!(needle, Scalar::Error(_) | Scalar::Unknown) {
        return Err(needle.clone());
    }
    let table = &a[1];
    if !table.is_ref() {
        return Err(NA);
    }
    let horizontal = match name {
        "HLOOKUP" => true,
        "VLOOKUP" => false,
        "MATCH" if table.rows > 1 && table.columns > 1 => return Err(NA),
        _ => table.columns > table.rows,
    };
    let (length, depth) = if horizontal {
        (table.columns, table.rows)
    } else {
        (table.rows, table.columns)
    };
    let mode = match name {
        "MATCH" => optional(a, 2, 1.)?,
        "LOOKUP" => 1.,
        _ => f64::from(flag(a, 3)?),
    };
    let at = |i, j| {
        if horizontal {
            j * table.columns + i
        } else {
            i * table.columns + j
        }
    };
    let mut found = None;
    let mut exact = false;
    for i in 0..length {
        let v = &table.values[at(i, 0)];
        if v == &Scalar::Unknown {
            return Err(Scalar::Unknown);
        }
        if std::mem::discriminant(needle) != std::mem::discriminant(v) {
            continue;
        }
        let ord = compare(v, needle)?;
        if exact && !ord.is_eq() {
            break;
        }
        if mode == 0. {
            if ord.is_eq() {
                found = Some(i);
                break;
            }
        } else if (mode > 0. && ord.is_le()) || (mode < 0. && ord.is_ge()) {
            found = Some(i);
            exact = ord.is_eq();
        } else {
            break;
        }
    }
    let i = found.ok_or(NA)?;
    if name == "MATCH" {
        return Ok(Scalar::Number((i + 1) as f64));
    }
    if name == "LOOKUP"
        && let Some(results) = a.get(2)
    {
        return results.values.get(i).cloned().ok_or(NA);
    }
    let j = if name == "LOOKUP" {
        depth
    } else {
        a[2].numeric()? as usize
    };
    if j == 0 {
        return Err(VALUE);
    }
    if j > depth {
        return Err(REF);
    }
    Ok(table.values[at(i, j - 1)].clone())
}
