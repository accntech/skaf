use super::{Style, cascade::Properties};
use crate::model::{Spacing, parse_color};
use document_reader::props::{Border, BorderStyle, Borders, LineSpacing};

/// HTML pixel lengths use 96 pixels to an inch. Relative CSS units here use
/// the reader's 12-point reference font, including in pasted fragments.
pub fn css_len_pt(input: &str) -> Option<f32> {
    let s = input.trim();
    if s.len() > 128 {
        return None;
    }
    let suffix = s.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
    let unit = &s[suffix.len()..];
    let factor = match unit.to_ascii_lowercase().as_str() {
        "" | "px" => 0.75,
        "pt" => 1.,
        "in" => 72.,
        "cm" => 72. / 2.54,
        "mm" => 72. / 25.4,
        "em" | "rem" => 12.,
        "%" => 0.12,
        _ => return None,
    };
    let points = suffix.trim_end().parse::<f32>().ok()? * factor;
    points.is_finite().then_some(points)
}

pub(super) fn html_font_size(value: &str) -> Option<f32> {
    let trimmed = value.trim();
    let scale = if let Some(s) = trimmed.strip_prefix('+') {
        3i32.saturating_add(s.parse::<i32>().ok()?)
    } else if let Some(s) = trimmed.strip_prefix('-') {
        3i32.saturating_sub(s.parse::<i32>().ok()?)
    } else {
        trimmed.parse::<i32>().ok()?
    };
    Some([7.5, 10., 12., 13.5, 18., 24., 36.][(scale.clamp(1, 7) - 1) as usize])
}

pub(super) fn font_size(s: &str) -> Option<f32> {
    let n = match s.to_ascii_lowercase().as_str() {
        "xx-small" => 7.,
        "x-small" => 7.5,
        "small" | "smaller" => 10.,
        "medium" => 12.,
        "large" | "larger" => 13.5,
        "x-large" => 18.,
        "xx-large" => 24.,
        "xxx-large" => 36.,
        _ => css_len_pt(s)?,
    };
    (1.0..=1638.0).contains(&n).then_some(n)
}

fn margin(s: &str) -> Option<f32> {
    if s.ends_with('%') {
        return None;
    }
    if let Ok(raw) = s.parse::<f32>() {
        return (raw == 0.).then_some(0.);
    }
    css_len_pt(s)
}

fn edges(s: &str) -> Option<[&str; 4]> {
    let mut pieces = s.split_ascii_whitespace();
    let a = pieces.next()?;
    let b = pieces.next().unwrap_or(a);
    let c = pieces.next().unwrap_or(a);
    let d = pieces.next().unwrap_or(b);
    pieces.next().is_none().then_some([a, b, c, d])
}

pub(super) fn paragraph(spacing: &mut Spacing, props: &Properties, tag: &str) {
    if matches!(tag, "body" | "html") {
        return;
    }
    let all = props.get("margin").and_then(|d| Some((d.rank, edges(&d.value)?)));
    for (i, key) in ["margin-top", "margin-right", "margin-bottom", "margin-left"].into_iter().enumerate() {
        let val = props
            .get(key)
            .map(|d| (d.rank, d.value.as_ref()))
            .into_iter()
            .chain(all.map(|(rank, values)| (rank, values[i])))
            .max_by_key(|(rank, _)| *rank)
            .and_then(|(_, s)| margin(s));
        if let Some(val) = val {
            match i {
                0 => {
                    spacing.before = Some(val);
                    spacing.before_auto = false;
                }
                1 => spacing.right = Some(val),
                2 => {
                    spacing.after = Some(val);
                    spacing.after_auto = false;
                }
                _ => spacing.left = Some(val),
            }
        }
    }
    if let Some(n) = props.get("text-indent").and_then(|d| margin(&d.value)) {
        spacing.first = Some(n);
    }
    if let Some(d) = props.get("line-height") {
        let v = d.value.as_ref();
        let line = if v.eq_ignore_ascii_case("normal") {
            Some(LineSpacing::Multiple(1.))
        } else if let Some(p) = v.strip_suffix('%') {
            p.parse::<f32>().ok().filter(|n| n.is_finite() && *n > 0.).map(|n| LineSpacing::Multiple(n * 0.01))
        } else if let Ok(n) = v.parse::<f32>() {
            (n.is_finite() && n > 0.).then_some(LineSpacing::Multiple(n))
        } else {
            css_len_pt(v).filter(|n| *n > 0.).map(LineSpacing::fixed)
        };
        if let Some(line) = line {
            spacing.line = Some(line);
        }
    }
}

fn border(s: &str) -> Option<Border> {
    let mut out = Border { style: BorderStyle::None, color: None, metrics: From::from((2.25, 0.)) };

    for token in s.split_ascii_whitespace() {
        let word = token.to_ascii_lowercase();
        match word.as_str() {
            "thin" => out.metrics.width = 0.75,
            "medium" => out.metrics.width = 2.25,
            "thick" => out.metrics.width = 3.75,
            "solid" => out.style = BorderStyle::Single,
            "double" => out.style = BorderStyle::Double,
            "dotted" => out.style = BorderStyle::Dotted,
            "dashed" => out.style = BorderStyle::Dashed,
            "none" | "hidden" => out.style = BorderStyle::None,
            "windowtext" | "currentcolor" => out.color = None,
            _ => {
                if let Some(n) = css_len_pt(token) {
                    if n >= 0. {
                        out.metrics.width = n.min(12.);
                    }
                } else if let Some(rgb) = parse_color(token) {
                    out.color = Some(rgb);
                } else {
                    continue;
                }
            }
        }
    }
    if out.metrics.width == 0. {
        out.style = BorderStyle::None;
    } else if out.style == BorderStyle::Double {
        // CSS specifies the full band. A document double border draws two
        // 0.6-width rails with a 1.2-width gap between them.
        out.metrics.width /= 2.4;
    }
    Some(out)
}

pub(super) fn borders(style: &Style) -> Option<Borders> {
    let mut any = false;
    let mut side = |name: &str| {
        let value = [style.own.get("border"), style.own.get(name)].into_iter().flatten().max_by_key(|d| d.rank).and_then(|d| border(&d.value));
        any |= value.is_some();
        value
    };
    let out = Borders { outer: [side("border-top"), side("border-right"), side("border-bottom"), side("border-left")], ..Default::default() };
    any.then_some(out)
}
