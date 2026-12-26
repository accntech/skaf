//! DrawingML encodes hue in 60,000ths of a degree and other modifiers
//! in 1,000ths of a percent. Apply each in document order.
use skaf_docs_model::Rgb;
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub channels: [u8; 3],
    pub alpha: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { channels: [r, g, b], alpha: 255 }
    }
    pub const fn ink(self) -> Rgb {
        let [r, g, b] = self.channels;
        Rgb(r, g, b)
    }
    fn grayscale(&mut self) {
        let [r, g, b] = self.channels.map(f64::from);
        self.channels.fill((r * 0.299 + g * 0.587 + b * 0.114).round() as u8);
    }
}
#[derive(Debug, Copy, Clone)]
enum Effect {
    Mix { white: bool, amount: f64 },
    Hsl(usize, f64, f64),
    Channel(usize, f64, f64),
    Invert,
    Luma,
}
#[derive(Debug, Copy, Clone)]
pub struct ColorTransform(Effect);
impl ColorTransform {
    pub fn from_xml(tag: &str, value: Option<i32>) -> Option<Self> {
        let raw = f64::from(value.unwrap_or_default());
        let amount = raw / 100_000.;
        let change = match tag {
            "tint" | "shade" => Effect::Mix { white: tag == "tint", amount: amount.clamp(0., 1.) },
            "inv" => Effect::Invert,
            "gray" => Effect::Luma,
            "comp" => Effect::Hsl(0, 1., 0.5),
            _ => {
                let (name, factor, shift) = if let Some(n) = tag.strip_suffix("Mod") {
                    (n, amount, 0.)
                } else if let Some(n) = tag.strip_suffix("Off") {
                    (n, 1., amount)
                } else if tag == "alpha" {
                    (tag, 0., amount)
                } else {
                    return None;
                };
                match name {
                    "hue" => Effect::Hsl(0, factor, shift / 216.),
                    "sat" => Effect::Hsl(1, factor, shift),
                    "lum" => Effect::Hsl(2, factor, shift),
                    "alpha" => Effect::Channel(3, factor, shift),
                    "red" | "green" | "blue" if tag.ends_with("Mod") => Effect::Channel(
                        match name {
                            "red" => 0,
                            "green" => 1,
                            _ => 2,
                        },
                        factor,
                        shift,
                    ),
                    _ => return None,
                }
            }
        };
        Some(Self(change))
    }
}
fn mix(c: u8, white: bool, factor: f64) -> u8 {
    let s = f64::from(c) / 255.;
    let linear = if s > 0.04045 { ((s + 0.055) / 1.055).powf(2.4) } else { s / 12.92 };
    let mixed = if white { 1. - factor + factor * linear } else { factor * linear };
    let encoded = if mixed > 0.0031308 { 1.055 * mixed.powf(1. / 2.4) - 0.055 } else { 12.92 * mixed };
    (encoded * 255.).round() as u8
}
pub fn apply(mut color: Rgba, transforms: &[ColorTransform]) -> Rgba {
    for &ColorTransform(operation) in transforms {
        let [r, g, b] = color.channels;
        match operation {
            Effect::Mix { white, amount } => {
                color.channels = [r, g, b].map(|channel| mix(channel, white, amount));
            }
            Effect::Luma => color.grayscale(),
            Effect::Invert => color.channels = [!r, !g, !b],
            Effect::Channel(index, multiplier, offset) => {
                let channel = color.channels.get_mut(index).unwrap_or(&mut color.alpha);
                *channel = (f64::from(*channel) * multiplier + offset * 255.).round() as u8;
            }
            Effect::Hsl(index, multiplier, offset) => {
                let mut values = Rgb(r, g, b).hsl();
                values[index] = multiplier * values[index] + offset;
                let [hue, saturation, light] = values;
                let Rgb(red, green, blue) = Rgb::from_hsl(hue.rem_euclid(1.), saturation.clamp(0., 1.), light.clamp(0., 1.));
                color.channels = [red, green, blue];
            }
        }
    }
    color
}
/// Resolve CSS named colors and their abbreviated DrawingML spellings.
/// A fixed stack buffer avoids allocating a string per run.
pub fn preset(name: &str) -> Option<Rgba> {
    let mut bytes = [0u8; 32];
    let lower = bytes.get_mut(..name.len())?;
    lower.copy_from_slice(name.as_bytes());
    lower.make_ascii_lowercase();
    let key = std::str::from_utf8(lower).ok()?;
    let rgb: u32 = match key {
        "aliceblue" => 0xf0f8ff,
        "antiquewhite" => 0xfaebd7,
        "aqua" => 0x00ffff,
        "aquamarine" => 0x7fffd4,
        "azure" => 0xf0ffff,
        "beige" => 0xf5f5dc,
        "bisque" => 0xffe4c4,
        "black" => 0x000000,
        "blanchedalmond" => 0xffebcd,
        "blue" => 0x0000ff,
        "blueviolet" => 0x8a2be2,
        "brown" => 0xa52a2a,
        "burlywood" => 0xdeb887,
        "cadetblue" => 0x5f9ea0,
        "chartreuse" => 0x7fff00,
        "chocolate" => 0xd2691e,
        "coral" => 0xff7f50,
        "cornflowerblue" => 0x6495ed,
        "cornsilk" => 0xfff8dc,
        "crimson" => 0xdc143c,
        "cyan" => 0x00ffff,
        "darkblue" | "dkblue" => 0x00008b,
        "darkcyan" | "dkcyan" => 0x008b8b,
        "darkgoldenrod" | "dkgoldenrod" => 0xb8860b,
        "darkgray" | "dkgray" => 0xa9a9a9,
        "darkgreen" | "dkgreen" => 0x006400,
        "darkgrey" | "dkgrey" => 0xa9a9a9,
        "darkkhaki" | "dkkhaki" => 0xbdb76b,
        "darkmagenta" | "dkmagenta" => 0x8b008b,
        "darkolivegreen" | "dkolivegreen" => 0x556b2f,
        "darkorange" | "dkorange" => 0xff8c00,
        "darkorchid" | "dkorchid" => 0x9932cc,
        "darkred" | "dkred" => 0x8b0000,
        "darksalmon" | "dksalmon" => 0xe9967a,
        "darkseagreen" | "dkseagreen" => 0x8fbc8f,
        "darkslateblue" | "dkslateblue" => 0x483d8b,
        "darkslategray" | "dkslategray" => 0x2f4f4f,
        "darkslategrey" | "dkslategrey" => 0x2f4f4f,
        "darkturquoise" | "dkturquoise" => 0x00ced1,
        "darkviolet" | "dkviolet" => 0x9400d3,
        "deeppink" => 0xff1493,
        "deepskyblue" => 0x00bfff,
        "dimgray" => 0x696969,
        "dimgrey" => 0x696969,
        "dodgerblue" => 0x1e90ff,
        "firebrick" => 0xb22222,
        "floralwhite" => 0xfffaf0,
        "forestgreen" => 0x228b22,
        "fuchsia" => 0xff00ff,
        "gainsboro" => 0xdcdcdc,
        "ghostwhite" => 0xf8f8ff,
        "gold" => 0xffd700,
        "goldenrod" => 0xdaa520,
        "gray" => 0x808080,
        "green" => 0x008000,
        "greenyellow" => 0xadff2f,
        "grey" => 0x808080,
        "honeydew" => 0xf0fff0,
        "hotpink" => 0xff69b4,
        "indianred" => 0xcd5c5c,
        "indigo" => 0x4b0082,
        "ivory" => 0xfffff0,
        "khaki" => 0xf0e68c,
        "lavender" => 0xe6e6fa,
        "lavenderblush" => 0xfff0f5,
        "lawngreen" => 0x7cfc00,
        "lemonchiffon" => 0xfffacd,
        "lightblue" | "ltblue" => 0xadd8e6,
        "lightcoral" | "ltcoral" => 0xf08080,
        "lightcyan" | "ltcyan" => 0xe0ffff,
        "lightgoldenrodyellow" | "ltgoldenrodyellow" => 0xfafad2,
        "lightgray" | "ltgray" => 0xd3d3d3,
        "lightgreen" | "ltgreen" => 0x90ee90,
        "lightgrey" | "ltgrey" => 0xd3d3d3,
        "lightpink" | "ltpink" => 0xffb6c1,
        "lightsalmon" | "ltsalmon" => 0xffa07a,
        "lightseagreen" | "ltseagreen" => 0x20b2aa,
        "lightskyblue" | "ltskyblue" => 0x87cefa,
        "lightslategray" | "ltslategray" => 0x778899,
        "lightslategrey" | "ltslategrey" => 0x778899,
        "lightsteelblue" | "ltsteelblue" => 0xb0c4de,
        "lightyellow" | "ltyellow" => 0xffffe0,
        "lime" => 0x00ff00,
        "limegreen" => 0x32cd32,
        "linen" => 0xfaf0e6,
        "magenta" => 0xff00ff,
        "maroon" => 0x800000,
        "medaquamarine" | "mediumaquamarine" => 0x66cdaa,
        "medblue" | "mediumblue" => 0x0000cd,
        "mediumorchid" | "medorchid" => 0xba55d3,
        "mediumpurple" | "medpurple" => 0x9370db,
        "mediumseagreen" | "medseagreen" => 0x3cb371,
        "mediumslateblue" | "medslateblue" => 0x7b68ee,
        "mediumspringgreen" | "medspringgreen" => 0x00fa9a,
        "mediumturquoise" | "medturquoise" => 0x48d1cc,
        "mediumvioletred" | "medvioletred" => 0xc71585,
        "midnightblue" => 0x191970,
        "mintcream" => 0xf5fffa,
        "mistyrose" => 0xffe4e1,
        "moccasin" => 0xffe4b5,
        "navajowhite" => 0xffdead,
        "navy" => 0x000080,
        "oldlace" => 0xfdf5e6,
        "olive" => 0x808000,
        "olivedrab" => 0x6b8e23,
        "orange" => 0xffa500,
        "orangered" => 0xff4500,
        "orchid" => 0xda70d6,
        "palegoldenrod" => 0xeee8aa,
        "palegreen" => 0x98fb98,
        "paleturquoise" => 0xafeeee,
        "palevioletred" => 0xdb7093,
        "papayawhip" => 0xffefd5,
        "peachpuff" => 0xffdab9,
        "peru" => 0xcd853f,
        "pink" => 0xffc0cb,
        "plum" => 0xdda0dd,
        "powderblue" => 0xb0e0e6,
        "purple" => 0x800080,
        "red" => 0xff0000,
        "rosybrown" => 0xbc8f8f,
        "royalblue" => 0x4169e1,
        "saddlebrown" => 0x8b4513,
        "salmon" => 0xfa8072,
        "sandybrown" => 0xf4a460,
        "seagreen" => 0x2e8b57,
        "seashell" => 0xfff5ee,
        "sienna" => 0xa0522d,
        "silver" => 0xc0c0c0,
        "skyblue" => 0x87ceeb,
        "slateblue" => 0x6a5acd,
        "slategray" => 0x708090,
        "slategrey" => 0x708090,
        "snow" => 0xfffafa,
        "springgreen" => 0x00ff7f,
        "steelblue" => 0x4682b4,
        "tan" => 0xd2b48c,
        "teal" => 0x008080,
        "thistle" => 0xd8bfd8,
        "tomato" => 0xff6347,
        "turquoise" => 0x40e0d0,
        "violet" => 0xee82ee,
        "wheat" => 0xf5deb3,
        "white" => 0xffffff,
        "whitesmoke" => 0xf5f5f5,
        "yellow" => 0xffff00,
        "yellowgreen" => 0x9acd32,
        _ => return None,
    };
    let [_, r, g, b] = rgb.to_be_bytes();
    Some(Rgba::rgb(r, g, b))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_spaces() {
        let transform = |n, v| ColorTransform::from_xml(n, Some(v)).unwrap();
        let red = Rgba::rgb(255, 0, 0);
        assert_eq!(apply(red, &[transform("hueOff", 7200000)]), Rgba::rgb(0, 255, 0));
        assert_eq!(apply(red, &[transform("shade", 50000), transform("inv", 0)]), Rgba::rgb(67, 255, 255));
        assert_eq!(apply(red, &[transform("alpha", 50000), transform("alphaMod", 25000)]).alpha, 32);
        assert_eq!(apply(red, &[transform("tint", 0)]), Rgba::rgb(255, 255, 255));
        assert_eq!(apply(red, &[transform("shade", 0)]), Rgba::rgb(0, 0, 0));
        assert_eq!(preset("medVioletRed"), preset("mediumvioletred"));
        assert_eq!(preset("ltBlue"), Some(Rgba::rgb(173, 216, 230)));
        assert!(preset("😀").is_none());
    }
}
