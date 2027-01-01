//! Resolve the visible color of a CSS background. Image references describe
//! layers and positions only. The reader does not open their URLs.
use super::Quote;
use crate::model::parse_color;
use document_reader::Rgb;

#[derive(Clone, Copy)]
pub(super) enum Paint {
    Clear,
    Parent,
    Color(Rgb),
}

fn color(word: &str) -> Option<Paint> {
    if word.eq_ignore_ascii_case("transparent") {
        return Some(Paint::Clear);
    }
    let hex = word.strip_prefix('#');
    let hex_clear = hex.is_some_and(|v| match v.len() {
        4 => v.ends_with('0'),
        8 => v.ends_with("00"),
        _ => false,
    });
    // RGB's "none" component is a missing channel, equivalent to zero.
    let expanded = word.contains("none").then(|| word.replace("none", "0"));
    let rgb = parse_color(expanded.as_deref().unwrap_or(word))?;
    let alpha = word
        .split_once('(')
        .and_then(|(_, args)| args.strip_suffix(')'))
        .and_then(|args| {
            if let Some((_, a)) = args.rsplit_once('/') {
                Some(a)
            } else if args.bytes().filter(|c| *c == b',').count() == 3 {
                args.rsplit(',').next()
            } else {
                None
            }
        })
        .map(str::trim);
    let clear = alpha.is_some_and(|a| a.eq_ignore_ascii_case("none") || a.trim_end_matches('%').parse::<f32>().is_ok_and(|n| n <= 0.));
    Some(if clear || hex_clear { Paint::Clear } else { Paint::Color(rgb) })
}

enum TokenScan {
    Text(Quote),
    Escape(Quote),
}

/// Split words and layer punctuation only at the top level. Keep functions
/// intact so punctuation inside a URL, gradient or calc has no side effects.
fn tokens(input: &str) -> Option<Vec<&str>> {
    let mut words = Vec::new();
    let mut start = 0;
    let mut parens = 0usize;
    let mut scan = TokenScan::Text(Quote::Unquoted);
    for (i, b) in input.bytes().enumerate() {
        scan = match (scan, b) {
            (TokenScan::Escape(quote), _) => TokenScan::Text(quote),
            (TokenScan::Text(quote), b'\\') => TokenScan::Escape(quote),
            (TokenScan::Text(quote @ Quote::Quoted(_)), _) => TokenScan::Text(quote.after(b)),
            (TokenScan::Text(Quote::Unquoted), b'\'' | b'"') => TokenScan::Text(Quote::Unquoted.after(b)),
            (TokenScan::Text(Quote::Unquoted), _) => {
                match b {
                    b'(' => parens += 1,
                    b')' => parens = parens.checked_sub(1)?,
                    _ if parens == 0 && (b.is_ascii_whitespace() || matches!(b, b'/' | b',')) => {
                        if start < i {
                            words.push(&input[start..i]);
                        }
                        if matches!(b, b'/' | b',') {
                            words.push(&input[i..i + 1]);
                        }
                        if words.len() > 64 {
                            return None;
                        }
                        start = i + 1;
                    }
                    _ => {}
                }
                TokenScan::Text(Quote::Unquoted)
            }
        };
    }
    if parens != 0 || !matches!(scan, TokenScan::Text(Quote::Unquoted)) {
        return None;
    }
    if start < input.len() {
        words.push(&input[start..]);
    }
    (words.len() <= 64).then_some(words)
}

enum Layer {
    Empty,
    Items,
    Positioned,
    AwaitingSize,
    Sized,
}

impl Layer {
    fn complete(&self) -> bool {
        matches!(self, Self::Items | Self::Positioned | Self::Sized)
    }

    fn sizing(&self) -> bool {
        matches!(self, Self::AwaitingSize | Self::Sized)
    }
}

pub(super) fn parse(value: &str, shorthand: bool) -> Option<Paint> {
    let lower = value.to_ascii_lowercase();
    let input = lower.trim_matches(|c: char| c.is_ascii_whitespace());
    match input {
        "inherit" => return Some(Paint::Parent),
        "initial" | "unset" | "revert" => return Some(Paint::Clear),
        _ => {}
    }
    if !shorthand {
        return color(input);
    }
    let tokens = tokens(input)?;
    let mut paint = None;
    let mut layer = Layer::Empty;
    for token in tokens {
        match token {
            "," => {
                if !layer.complete() || paint.is_some() {
                    return None;
                }
                layer = Layer::Empty;
                continue;
            }
            "/" => {
                if !matches!(layer, Layer::Positioned) {
                    return None;
                }
                layer = Layer::AwaitingSize;
                continue;
            }
            "cover" | "contain" | "auto" => {
                if !layer.sizing() {
                    return None;
                }
                layer = Layer::Sized;
            }
            "center" | "left" | "right" | "bottom" | "top" => {
                if layer.sizing() {
                    return None;
                }
                layer = Layer::Positioned;
            }
            "none" | "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "round" | "space" | "fixed" | "scroll" | "local" | "border-box"
            | "content-box" | "padding-box" => {}
            _ => {
                if let Some(c) = color(token) {
                    if paint.is_some() {
                        return None;
                    }
                    paint = Some(c);
                } else if token.split_once('(').is_some_and(|(f, _)| {
                    matches!(
                        f,
                        "url"
                            | "image"
                            | "image-set"
                            | "cross-fade"
                            | "linear-gradient"
                            | "radial-gradient"
                            | "conic-gradient"
                            | "repeating-linear-gradient"
                            | "repeating-radial-gradient"
                            | "repeating-conic-gradient"
                    )
                }) {
                    if !token.ends_with(')') {
                        return None;
                    }
                } else if token.starts_with("calc(")
                    || super::css_len_pt(token).is_some_and(|_| token.parse::<f32>().is_err() || token.parse::<f32>() == Ok(0.))
                {
                    layer = if layer.sizing() { Layer::Sized } else { Layer::Positioned };
                } else {
                    return None;
                }
            }
        }
        if matches!(layer, Layer::Empty) {
            layer = Layer::Items;
        }
    }
    layer.complete().then_some(paint.unwrap_or(Paint::Clear))
}

pub(super) fn family_name(value: &str) -> String {
    let mut input = value.trim().chars().peekable();
    let quote = input.next_if(|ch| matches!(ch, '\'' | '"'));
    let mut out = String::new();
    while let Some(ch) = input.next() {
        if quote == Some(ch) || (quote.is_none() && ch == ',') {
            break;
        }
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let mut number = 0u32;
        let mut count = 0;
        while count < 6 {
            let Some(digit) = input.peek().and_then(|c| c.to_digit(16)) else { break };
            number = number * 16 + digit;
            count += 1;
            input.next();
        }
        if count > 0 {
            if input.next_if(|ch| ch.is_ascii_whitespace()) == Some('\r') {
                input.next_if_eq(&'\n');
            }
            out.push(char::from_u32(number).filter(|c| *c != '\0').unwrap_or('\u{fffd}'));
        } else {
            match input.next() {
                Some('\r') => {
                    input.next_if_eq(&'\n');
                }
                Some('\n' | '\x0c') | None => {}
                Some(c) => out.push(c),
            }
        }
    }
    if quote.is_none() {
        out.truncate(out.trim_end().len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{Sheet, Style};
    use super::*;

    #[test]
    fn color_layers_validate_separators_and_balanced_functions() {
        for value in [
            "url('/asset/one') center / cover, linear-gradient(#def, #abc) bottom/contain #abcdef",
            "image-set(url('a\\'b') 2x) #abcdef",
            "#abcdef calc(50% - 1px)",
            "#abcdef 0 +0.000",
        ] {
            assert!(matches!(parse(value, true), Some(Paint::Color(Rgb(171, 205, 239)))), "{value}");
        }
        for value in ["red,,url(x)", "red, url(x)", ",red", "cover", "center//cover", "left/", "none\u{a0}repeat", "url('bad) blue", "blue unknown"] {
            assert!(parse(value, true).is_none(), "{value}");
        }
    }

    #[test]
    fn a_missing_background_channel_can_be_transparent() {
        for value in ["#f000", "rgba(100, 20, 10, 0%)", "rgb(none none none / 0)", "hsl(60 50% 20% / 0)"] {
            assert!(matches!(parse(value, false), Some(Paint::Clear)), "{value}");
        }
        assert!(parse("rgba(no-color / 0)", false).is_none());
    }

    #[test]
    fn css_strings_and_comments_respect_quotes() {
        let sheet = Sheet::default();
        let style = sheet.compute(
            &Style::root(false),
            "span",
            |name| (name == "style").then_some(r#"font-family:'R\2c  D\5c en\27 s'; background:url("/*;*/") center/cover #fff /* white */"#),
            false,
        );
        assert_eq!(style.fmt.font.as_deref(), Some("R, D\\en's"));
        assert_eq!(style.fmt.background, Some(Rgb(255, 255, 255)));
    }

    #[test]
    fn page_and_cell_paint_stops_at_the_correct_boundaries() {
        let sheet = Sheet::default();
        for page in [true, false] {
            let root = sheet.compute(&Style::root(page), "html", |k| (k == "style").then_some("background:#101010"), page);
            let body = sheet.compute(&root, "body", |k| (k == "style").then_some("color:white"), page);
            assert_eq!(body.fmt.color, page.then_some(Rgb(255, 255, 255)));
            assert_eq!(body.paragraph_shading(), page.then_some(Rgb(16, 16, 16)));
        }
        let root = Style::root(false);
        let div = sheet.compute(&root, "div", |k| (k == "style").then_some("background:blue"), false);
        let table = sheet.compute(&div, "table", |_| None, false);
        let tr = sheet.compute(&table, "tr", |k| (k == "style").then_some("background-color:transparent"), false);
        let cell = sheet.compute(&tr, "td", |_| None, false);
        let inline = sheet.compute(&cell, "span", |k| (k == "style").then_some("background:inherit"), false);
        assert_eq!(cell.cell_shading(), Some(Rgb(0, 0, 255)));
        assert!(inline.fmt.background.is_none());
        assert!(sheet.compute(&cell, "table", |_| None, false).cell_shading().is_none());
    }
}
