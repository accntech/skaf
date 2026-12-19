pub fn hex_value(color: [f64; 3]) -> String {
    format!("#{:06X}", color_number(color))
}

pub fn hex_color(value: &str) -> Option<[f64; 3]> {
    parse_hex(value).map(color_channels)
}

/// Parse a three- or six-digit RGB value with an optional leading '#'.
pub fn parse_hex(value: &str) -> Option<u32> {
    let value = value.trim();
    let value = value.strip_prefix('#').unwrap_or(value);
    if !value.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let rgb = match value.len() {
        3 => u32::from_str_radix(value, 16).ok().map(|short| {
            let r = ((short >> 8) & 0xf) * 17;
            let g = ((short >> 4) & 0xf) * 17;
            let b = (short & 0xf) * 17;
            (r << 16) | (g << 8) | b
        })?,
        6 => u32::from_str_radix(value, 16).ok()?,
        _ => return None,
    };
    Some(rgb)
}

pub fn color_channels(rgb: u32) -> [f64; 3] {
    [16, 8, 0].map(|shift| f64::from((rgb >> shift) & 0xff) / 255.)
}

pub fn color_number(value: [f64; 3]) -> u32 {
    value.into_iter().fold(0, |rgb, component| {
        (rgb << 8) | (component.clamp(0., 1.) * 255.).round() as u32
    })
}
