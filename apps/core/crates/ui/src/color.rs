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
use gpui::{Div, FontWeight, ParentElement as _, Styled as _, div, px};

use crate::Colors;

pub const STANDARD_COLORS: [(&str, u32); 10] = [
    ("Dark red", 0xc00000),
    ("Red", 0xff0000),
    ("Orange", 0xffc000),
    ("Yellow", 0xffff00),
    ("Light green", 0x92d050),
    ("Green", 0x00b050),
    ("Light blue", 0x00b0f0),
    ("Blue", 0x0070c0),
    ("Dark blue", 0x002060),
    ("Purple", 0x7030a0),
];

pub fn palette_heading(label: &'static str, c: Colors) -> Div {
    div()
        .px(px(4.))
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(13.))
        .text_color(c.muted)
        .child(label)
}

pub fn theme_name(index: usize) -> String {
    match index {
        0 => "Background 1".into(),
        1 => "Text 1".into(),
        2 => "Background 2".into(),
        3 => "Text 2".into(),
        _ => format!("Accent {}", index - 3),
    }
}

/// The lightness of a theme swatch. Row zero displays the base color.
pub fn theme_lightness(l: f64, row: usize) -> f64 {
    if row == 0 {
        return l;
    }
    let steps = if l >= 0.98 {
        [-5., -15., -25., -35., -50.]
    } else if l <= 0.02 {
        [50., 35., 25., 15., 5.]
    } else if l > 0.8 {
        [-10., -25., -50., -75., -90.]
    } else if l < 0.2 {
        [90., 75., 50., 25., 10.]
    } else {
        [80., 60., 40., -25., -50.]
    };
    let amount = steps[row - 1] / 100.;
    l + amount * if amount > 0. { 1. - l } else { l }
}
