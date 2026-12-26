//! sRGB channels, text paint and DrawingML transforms.
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use std::fmt;

#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash, Serialize)]
pub struct Rgb(pub u8, pub u8, pub u8);
/// Inherited ink has no explicit sRGB triplet. Store the value in the
/// form used by the renderer, including an explicitly chosen black.
#[derive(Default, Debug, Copy, Clone, Hash, PartialEq, Eq)]
pub struct TextColor(pub Option<Rgb>);

#[derive(Deserialize)]
enum PaintKey {
    Auto,
    Rgb,
}

impl Serialize for TextColor {
    fn serialize<S: serde::Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        if let Some(rgb) = self.0 {
            output.serialize_newtype_variant("TextColor", 1, "Rgb", &rgb)
        } else {
            output.serialize_unit_variant("TextColor", 0, "Auto")
        }
    }
}

// The visitor accepts native triplets or the hexadecimal form used by commands.
// Reject signed numbers even if they would fit in three bytes.
impl Rgb {
    pub const WHITE: Self = Self(255, 255, 255);
    pub const BLACK: Self = Self(0, 0, 0);
    fn channels(self) -> [u8; 3] {
        [self.0, self.1, self.2]
    }
    fn from_channels([red, green, blue]: [u8; 3]) -> Self {
        Self(red, green, blue)
    }
    pub fn hex(self) -> String {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut out = String::with_capacity(6);
        for c in self.channels() {
            out.push(HEX[usize::from(c >> 4)] as char);
            out.push(HEX[usize::from(c & 15)] as char);
        }
        out
    }
    pub fn parse(value: &str) -> Option<Self> {
        let raw = value.trim();
        let digits = raw.strip_prefix('#').unwrap_or(raw);
        if digits.len() != 6 || digits.starts_with('+') {
            return None;
        }
        let channel = |pair: &[u8]| {
            let nibble = |byte| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                b'A'..=b'F' => Some(byte - b'A' + 10),
                _ => None,
            };
            Some(nibble(pair[0])? << 4 | nibble(pair[1])?)
        };
        let digits = digits.as_bytes();
        Some(Self(channel(&digits[..2])?, channel(&digits[2..4])?, channel(&digits[4..])?))
    }
    pub fn luma(self) -> f32 {
        let [r, g, b] = self.channels().map(f32::from);
        r * 0.299 + g * 0.587 + b * 0.114
    }

    pub fn modified(self, name: &str, v: f64) -> Self {
        match name {
            "tint" | "shade" => {
                let offset = if name == "tint" { 255. * (1. - v) } else { 0. };
                Self::from_channels(self.channels().map(|c| (f64::from(c) * v + offset).round() as u8))
            }
            "satMod" => {
                let [h, s, l] = self.hsl();
                Self::from_hsl(h, (s * v).clamp(0., 1.), l)
            }
            "lumOff" => self.with_lum(|x| x + v),
            "lumMod" => self.with_lum(|x| x * v),
            _ => self,
        }
    }
    pub fn with_lum(self, transform: impl Fn(f64) -> f64) -> Self {
        let [h, s, l] = self.hsl();
        Self::from_hsl(h, s, transform(l).clamp(0., 1.))
    }
    /// Hue in turns, saturation and lightness in the unit interval.
    pub fn hsl(self) -> [f64; 3] {
        let channels = self.channels().map(|v| f64::from(v) / 255.);
        let max = channels[0].max(channels[1]).max(channels[2]);
        let min = channels[0].min(channels[1]).min(channels[2]);
        let light = (min + max) / 2.;
        if min == max {
            return [0., 0., light];
        }
        let width = max - min;
        let i = if channels[0] == max {
            0
        } else if channels[1] == max {
            1
        } else {
            2
        };
        let delta = channels[(i + 1) % 3] - channels[(i + 2) % 3];
        let base = if i == 0 && delta < 0. { 6. } else { (2 * i) as f64 };
        let saturation = width / if light > 0.5 { 2. - max - min } else { max + min };
        [(base + delta / width) / 6., saturation, light]
    }
    pub fn from_hsl(h: f64, s: f64, l: f64) -> Self {
        let top = if l >= 0.5 { l + s - l * s } else { l * (s + 1.) };
        let bottom = 2. * l - top;
        let ramp = top - bottom;
        let bytes = [h + 1. / 3., h, h - 1. / 3.].map(|turn| {
            let t = turn.rem_euclid(1.);
            let channel = if s == 0. {
                l
            } else if t >= 2. / 3. {
                bottom
            } else if t >= 0.5 {
                bottom + ramp * (2. / 3. - t) * 6.
            } else if t >= 1. / 6. {
                top
            } else if t.is_nan() {
                bottom
            } else {
                bottom + 6. * ramp * t
            };
            (255. * channel).round() as u8
        });
        Self::from_channels(bytes)
    }
}
#[allow(non_upper_case_globals)]
impl TextColor {
    pub const Auto: Self = Self(None);
    pub const fn explicit(ink: Rgb) -> Self {
        Self(Some(ink))
    }
    pub const fn rgb(self) -> Option<Rgb> {
        self.0
    }

    pub fn parse(value: &str) -> Option<Self> {
        let aliases = ["auto", "automatic"];
        if aliases.iter().any(|name| value.eq_ignore_ascii_case(name)) {
            return Some(Self::Auto);
        }
        let rgb = Rgb::parse(value)?;
        Some(Self::explicit(rgb))
    }
}

struct Channels;
impl<'de> Visitor<'de> for Channels {
    type Value = Rgb;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("three RGB bytes or six hexadecimal digits")
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Rgb, E> {
        Rgb::parse(value).ok_or_else(|| E::invalid_value(de::Unexpected::Str(value), &self))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Rgb, A::Error> {
        use de::Error;
        let mut next = |n| seq.next_element::<u8>()?.ok_or_else(|| A::Error::invalid_length(n, &self));
        let result = Rgb(next(0)?, next(1)?, next(2)?);
        if seq.next_element::<de::IgnoredAny>()?.is_some() {
            return Err(A::Error::invalid_length(4, &self));
        }
        Ok(result)
    }
}
impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_any(Channels)
    }
}

struct Paint;
impl<'de> Visitor<'de> for Paint {
    type Value = TextColor;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a text colour, automatic, or a tagged RGB value")
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<TextColor, E> {
        TextColor::parse(value).ok_or_else(|| E::invalid_value(de::Unexpected::Str(value), &self))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<TextColor, A::Error> {
        use de::Error;
        let paint = match entries.next_key::<PaintKey>()? {
            Some(PaintKey::Auto) => {
                entries.next_value::<()>()?;
                TextColor::Auto
            }
            Some(PaintKey::Rgb) => TextColor::explicit(entries.next_value()?),
            None => return Err(A::Error::invalid_length(0, &self)),
        };
        if entries.next_key::<de::IgnoredAny>()?.is_some() {
            return Err(A::Error::invalid_length(2, &self));
        }
        Ok(paint)
    }
}
impl<'de> Deserialize<'de> for TextColor {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_any(Paint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colors_round_trip_in_both_wire_formats() {
        for input in [r##""#02abF0""##, r#"{"Rgb":[2,171,240]}"#, r#"{"Rgb":"02ABF0"}"#] {
            let parsed = serde_json::from_str::<TextColor>(input).unwrap();
            assert_eq!(parsed, TextColor::explicit(Rgb(2, 171, 240)));
            assert_eq!(serde_json::to_string(&parsed).unwrap(), r#"{"Rgb":[2,171,240]}"#);
        }
        for invalid in [r#""+12345""#, r###""##123456""###, r#"{"Rgb":[0,1]}"#, r#"{"Rgb":[0,1,2,3]}"#, r#"{"Rgb":[0,1,256]}"#] {
            assert!(serde_json::from_str::<TextColor>(invalid).is_err());
        }
    }
    #[test]
    fn modifiers_preserve_endpoints_and_identity() {
        for channel in 0..=255 {
            let c = Rgb(channel, 255 - channel, channel / 2);
            assert_eq!(Rgb::parse(&c.hex()), Some(c));
            assert_eq!(c.modified("shade", 0.), Rgb::BLACK);
            assert_eq!(c.modified("tint", 0.), Rgb::WHITE);
            assert_eq!(c.with_lum(|v| v), c);
        }
    }
}
