use skaf_docs_reader_model::Rgb;

fn named(name: &str) -> Option<Rgb> {
    let value: u32 = match name {
        "black" => 0x000000,
        "white" => 0xffffff,
        "gray" | "grey" => 0x808080,
        "silver" => 0xc0c0c0,
        "red" => 0xff0000,
        "maroon" => 0x800000,
        "yellow" => 0xffff00,
        "olive" => 0x808000,
        "lime" => 0x00ff00,
        "green" => 0x008000,
        "aqua" | "cyan" => 0x00ffff,
        "teal" => 0x008080,
        "blue" => 0x0000ff,
        "navy" => 0x000080,
        "fuchsia" | "magenta" => 0xff00ff,
        "purple" => 0x800080,
        "orange" => 0xffa500,
        _ => return None,
    };
    let [_, r, g, b] = value.to_be_bytes();
    Some(Rgb(r, g, b))
}
fn composite(rgb: Rgb, alpha: f32) -> Rgb {
    let channel = |value: u8| (f32::from(value) * alpha + 255.0 * (1.0 - alpha)).round() as u8;
    Rgb(channel(rgb.0), channel(rgb.1), channel(rgb.2))
}
fn hex(digits: &str) -> Option<Rgb> {
    if !matches!(digits.len(), 3 | 4 | 6 | 8) || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(digits, 16).ok()?;
    let components = match digits.len() {
        3 | 4 => {
            let packed = if digits.len() == 3 { (n << 4) | 15 } else { n };
            [12, 8, 4, 0].map(|shift| (((packed >> shift) & 15) * 17) as u8)
        }
        6 => ((n << 8) | 255).to_be_bytes(),
        8 => n.to_be_bytes(),
        _ => return None,
    };
    let [r, g, b, a] = components;
    Some(composite(Rgb(r, g, b), f32::from(a) / 255.0))
}
fn opacity(value: Option<&str>) -> f32 {
    let Some(value) = value.map(str::trim) else { return 1.0 };
    if value.eq_ignore_ascii_case("none") {
        return 0.0;
    }
    let (text, scale) = value.strip_suffix('%').map_or((value, 1.0), |text| (text, 100.0));
    text.parse::<f32>().ok().filter(|v| v.is_finite()).map_or(1.0, |v| (v / scale).clamp(0.0, 1.0))
}
fn channel(value: &str) -> Option<u8> {
    let n = if let Some(percent) = value.strip_suffix('%') { percent.parse::<f32>().ok()? * 255.0 / 100.0 } else { value.parse::<f32>().ok()? };
    Some(n.round() as u8)
}
fn hsl(h: &str, s: &str, l: &str) -> Option<Rgb> {
    let before_unit = |suffix: &str| {
        let (value, unit) = h.split_at_checked(h.len().checked_sub(suffix.len())?)?;
        unit.eq_ignore_ascii_case(suffix).then_some(value)
    };
    let (amount, unit) = if let Some(n) = before_unit("turn") {
        (n, 1.0)
    } else if let Some(n) = before_unit("rad") {
        (n, std::f64::consts::TAU)
    } else {
        (before_unit("deg").unwrap_or(h), 360.0)
    };
    let percentage = |text: &str| text.strip_suffix('%').unwrap_or(text).parse::<f64>().ok().map(|n| (n / 100.0).clamp(0.0, 1.0));
    let rgb = skaf_docs_reader_model::Rgb::from_hsl(amount.parse::<f64>().ok()? / unit, percentage(s)?, percentage(l)?);
    Some(Rgb(rgb.0, rgb.1, rgb.2))
}
/// Convert CSS colors to the opaque color shown on a white document page.
pub fn parse_color(input: &str) -> Option<Rgb> {
    let color = input.trim();
    if let Some(value) = color.strip_prefix('#') {
        return hex(value);
    }
    let Some((function, args)) = color.split_once('(') else { return (color.len() <= 7).then(|| named(&color.to_ascii_lowercase())).flatten() };
    if function.len() > 4 {
        return None;
    }
    let args = args.trim_end_matches(')');
    let (channels, alpha) = args.split_once('/').map_or((args, None), |(c, a)| (c, Some(a)));
    let mut values = [None; 4];
    if channels.contains(',') {
        for (slot, value) in values.iter_mut().zip(channels.split(',')) {
            *slot = Some(value.trim());
        }
    } else {
        for (slot, value) in values.iter_mut().zip(channels.split_whitespace()) {
            *slot = Some(value);
        }
    }
    let [Some(a), Some(b), Some(c), fourth] = values else { return None };
    let opaque = match function.to_ascii_lowercase().as_str() {
        "rgb" | "rgba" => Rgb(channel(a)?, channel(b)?, channel(c)?),
        "hsl" | "hsla" => hsl(a, b, c)?,
        _ => return None,
    };
    Some(composite(opaque, opacity(alpha.or(fourth))))
}
