//! Parse the overstrike form of Word's EQ field and its enclosure convention.

/// Fraction of spare width before an overstruck fragment. The EQ field
/// syntax expresses offsets in halves of the remaining width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OAlign(u8);

impl OAlign {
    const TOKENS: [&'static str; 3] = ["al", "ac", "ar"];

    fn read(switch: &str) -> Option<Self> {
        Self::TOKENS.iter().zip(0u8..).find_map(|(token, steps)| switch.eq_ignore_ascii_case(token).then_some(Self(steps)))
    }

    fn switch(self) -> &'static str {
        Self::TOKENS[usize::from(self.0)]
    }

    pub fn offset(self, unused: f32) -> f32 {
        match self.0 {
            0 => 0.,
            1 => unused * 0.5,
            _ => unused,
        }
    }
}

impl Default for OAlign {
    fn default() -> Self {
        Self(1)
    }
}

/// An EQ overstrike with a fixed set of decoded UTF-8 fragments.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overstrike {
    placement: OAlign,
    fragments: Box<[String]>,
}

impl Overstrike {
    pub fn fragments(&self) -> &[String] {
        &self.fragments
    }

    pub const fn alignment(&self) -> OAlign {
        self.placement
    }
}

const MAX_ARGS: usize = 16;
const ENLARGE: &str = "\\* enlarge";

use std::borrow::Cow;

pub fn parse_overstrike(instruction: &str) -> Option<Overstrike> {
    let mut args = Vec::new();
    let align = visit_overstrike(instruction, |arg| {
        if args.len() < MAX_ARGS {
            args.push(display(arg).into_owned());
        }
        Some(())
    })?;
    Some(Overstrike { placement: align, fragments: args.into_boxed_slice() })
}

enum ArgumentScan {
    Text { depth: usize },
    Escaped { depth: usize },
}

fn visit_overstrike<'a>(instruction: &'a str, mut argument: impl FnMut(&'a str) -> Option<()>) -> Option<OAlign> {
    let (name, rest) = instruction.trim_start().split_at_checked(2)?;
    if !name.eq_ignore_ascii_case("eq") {
        return None;
    }
    let (command, mut suffix) = rest.trim_start().split_at_checked(2)?;
    if !command.eq_ignore_ascii_case("\\o") {
        return None;
    }
    let mut align = OAlign::default();
    let content = loop {
        suffix = suffix.trim_start();
        if let Some(body) = suffix.strip_prefix('(') {
            break body;
        }
        let (switch, rest) = suffix.strip_prefix('\\')?.split_at_checked(2)?;
        align = OAlign::read(switch)?;
        suffix = rest;
    };

    let mut scan = ArgumentScan::Text { depth: 0 };
    let mut first = 0;
    // The five delimiters are ASCII, so these indexes are UTF-8 boundaries.
    // Even after reaching the argument limit we must find the closing delimiter.
    for (index, byte) in content.bytes().enumerate() {
        scan = match (scan, byte) {
            (ArgumentScan::Escaped { depth }, _) => ArgumentScan::Text { depth },
            (ArgumentScan::Text { depth }, b'\\') => ArgumentScan::Escaped { depth },
            (ArgumentScan::Text { depth }, b'(') => ArgumentScan::Text { depth: depth + 1 },
            (ArgumentScan::Text { depth: 0 }, b')' | b',' | b';') => {
                argument(&content[first..index])?;
                if byte == b')' {
                    return Some(align);
                }
                first = index + 1;
                ArgumentScan::Text { depth: 0 }
            }
            (ArgumentScan::Text { depth }, b')') => ArgumentScan::Text { depth: depth - 1 },
            (state @ ArgumentScan::Text { .. }, _) => state,
        };
    }
    None
}

fn special(ch: char) -> bool {
    matches!(ch, ',' | ';' | '(' | ')' | '\\')
}

fn display(argument: &str) -> Cow<'_, str> {
    if !argument.contains(['(', ')', '\\']) {
        return Cow::Borrowed(argument);
    }
    let mut visible = String::with_capacity(argument.len());
    let mut input = argument;
    loop {
        let Some(position) = input.find(['(', ')', '\\']) else {
            visible.push_str(input);
            return Cow::Owned(visible);
        };
        visible.push_str(&input[..position]);
        let (delimiter, rest) = input[position..].split_at(1);
        input = rest;
        if delimiter != "\\" {
            continue;
        }
        if let Some(ch) = rest.chars().next()
            && special(ch)
        {
            visible.push(ch);
            input = &rest[1..];
        } else {
            // Nested switches leave only their displayed argument text.
            input = rest.trim_start_matches(|ch: char| ch.is_ascii_alphabetic());
            input = input.trim_start_matches(' ');
            input = input.trim_start_matches(|ch: char| ch.is_ascii_digit() || matches!(ch, '-' | '.'));
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EncloseShape {
    Circle,
    Square,
    Triangle,
    Diamond,
}

impl EncloseShape {
    pub const ALL: [Self; 4] = [Self::Circle, Self::Square, Self::Triangle, Self::Diamond];

    fn appearance(self) -> (&'static str, char, &'static str) {
        match self {
            Self::Circle => ("circle", '○', "◯⭘◦〇"),
            Self::Square => ("square", '□', "◻⬜▢◽"),
            Self::Triangle => ("triangle", '△', "▵⊿"),
            Self::Diamond => ("diamond", '◇', "◊⬦⋄"),
        }
    }

    pub fn symbol(self) -> char {
        self.appearance().1
    }
    pub fn name(self) -> &'static str {
        self.appearance().0
    }

    pub fn from_symbol(symbol: &str) -> Option<Self> {
        let mut chars = symbol.trim().chars();
        let one = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        Self::ALL.into_iter().find(|shape| {
            let (_, standard, aliases) = shape.appearance();
            standard == one || aliases.contains(one)
        })
    }

    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL.into_iter().find(|shape| shape.name().eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum EncloseStyle {
    #[default]
    Shrink,
    Enlarge,
}

impl EncloseStyle {
    const COMMAND_NAMES: [&str; 2] = ["shrink", "enlarge"];

    pub fn name(self) -> &'static str {
        Self::COMMAND_NAMES[self as usize]
    }

    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        [Self::Shrink, Self::Enlarge]
            .into_iter()
            .zip(Self::COMMAND_NAMES)
            .find_map(|(style, command)| name.eq_ignore_ascii_case(command).then_some(style))
    }
}

pub type Enclosure = EnclosureText<String>;

#[derive(Clone, Debug, PartialEq)]
pub struct EnclosureText<GlyphText> {
    decoration: EnclosureFrame,
    pub text: GlyphText,
}

/// Appearance chosen for the border around enclosed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EnclosureFrame {
    outline: EncloseShape,
    fit: EncloseStyle,
}

impl Enclosure {
    pub fn new(shape: EncloseShape, style: EncloseStyle, text: String) -> Self {
        Self { decoration: EnclosureFrame { outline: shape, fit: style }, text }
    }

    pub fn parse(instruction: &str) -> Option<Self> {
        let enclosure = Self::from_field(instruction)?;
        let EnclosureText { decoration, text } = enclosure;
        Some(Self { decoration, text: text.into_owned() })
    }

    fn from_field(instruction: &str) -> Option<EnclosureText<Cow<'_, str>>> {
        let mut args = [None, None];
        let mut slot = args.iter_mut();
        visit_overstrike(instruction, |arg| {
            *slot.next()? = Some(arg);
            Some(())
        })?;
        let [Some(first), Some(second)] = args else { return None };
        let (first, second) = (display(first), display(second));
        let (shape, text) =
            if let Some(shape) = EncloseShape::from_symbol(&first) { (shape, second) } else { (EncloseShape::from_symbol(&second)?, first) };
        if text.trim().is_empty() {
            return None;
        }
        let (_, suffix) = instruction.rsplit_once(')')?;
        let style = if suffix.trim().eq_ignore_ascii_case(ENLARGE) { EncloseStyle::Enlarge } else { EncloseStyle::Shrink };
        Some(EnclosureText { decoration: EnclosureFrame { outline: shape, fit: style }, text })
    }
}

impl<GlyphText: AsRef<str>> EnclosureText<GlyphText> {
    pub const fn shape(&self) -> EncloseShape {
        self.decoration.outline
    }

    pub const fn style(&self) -> EncloseStyle {
        self.decoration.fit
    }

    pub fn set_style(&mut self, style: EncloseStyle) {
        self.decoration.fit = style;
    }

    pub fn instr(&self) -> String {
        self.write(self.style() == EncloseStyle::Enlarge)
    }

    /// Office derives enclosure size from run formatting. The native file
    /// keeps its size choice as a trailing switch.
    pub fn word_instr(&self) -> String {
        self.write(false)
    }

    fn write(&self, include_style: bool) -> String {
        let text = self.text.as_ref();
        let mut output = String::with_capacity(text.len().saturating_add(24));
        output.push_str("eq \\o\\");
        output.push_str(OAlign::default().switch());
        output.push('(');
        output.push(self.shape().symbol());
        output.push(',');
        for ch in text.chars() {
            if special(ch) {
                output.push('\\');
            }
            output.push(ch);
        }
        output.push(')');
        if include_style {
            output.push(' ');
            output.push_str(ENLARGE);
        }
        output
    }
}

/// Whether Word treats a scalar as taking a full enclosure character slot.
pub fn is_full_width(c: char) -> bool {
    // Keep the Word EQ slot rules separate from the Unicode width property.
    const FULL_SLOTS: [(u32, u32); 12] = [
        (0x1100, 0x115F),
        (0x2E80, 0x303E),
        (0x3041, 0x33FF),
        (0x3400, 0x4DBF),
        (0x4E00, 0x9FFF),
        (0xA000, 0xA4CF),
        (0xAC00, 0xD7A3),
        (0xF900, 0xFAFF),
        (0xFE30, 0xFE4F),
        (0xFF00, 0xFF60),
        (0xFFE0, 0xFFE6),
        (0x20000, 0x3FFFD),
    ];
    let point = u32::from(c);
    let candidate = FULL_SLOTS.partition_point(|&(_, end)| end < point);
    FULL_SLOTS.get(candidate).is_some_and(|&(start, _)| point >= start)
}

pub fn fits_enclosure(text: &str) -> bool {
    let valid = |ch: char| !ch.is_control() && ch != crate::para::OBJ;
    let mut chars = text.chars();
    let Some(first) = chars.next().filter(|&ch| valid(ch)) else { return false };
    let Some(second) = chars.next() else { return true };
    valid(second) && !is_full_width(first) && !is_full_width(second) && chars.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_nested_args_and_native_style() {
        let word = Enclosure::parse(r" eq \o\ac(○,字)").unwrap();
        assert_eq!((word.shape(), word.style(), word.text.as_str()), (EncloseShape::Circle, EncloseStyle::Shrink, "字"));
        let nested = Enclosure::parse(r"EQ \o\ac(□;\s\up 1(12))").unwrap();
        assert_eq!((nested.shape(), nested.text.as_str()), (EncloseShape::Square, "12"));
        let larger = Enclosure::new(EncloseShape::Diamond, EncloseStyle::Enlarge, "a,".into());
        assert_eq!(larger.word_instr(), r"eq \o\ac(◇,a\,)");
        assert_eq!(Enclosure::parse(&larger.instr()), Some(larger));
        assert_eq!(Enclosure::parse(r"EQ \o(1,⬜)").unwrap().shape(), EncloseShape::Square);
        assert!(Enclosure::parse(r"EQ \o(a,b)").is_none());
    }

    #[test]
    fn validates_switches_and_caps_the_argument_list() {
        let result = parse_overstrike(r"eq \o\ar \al(=,/)").unwrap();
        assert_eq!(result.alignment().offset(16.), 0.);
        assert_eq!(result.fragments(), ["=", "/"]);
        for bad in [r"eq \f(1,2)", "PAGE", r"eq \o(unclosed", r"eq \o\anything(1,2)"] {
            assert!(parse_overstrike(bad).is_none());
        }
        let extra = "unused".repeat(40_000);
        let mut field = format!("eq \\o({}{extra}", "x,".repeat(MAX_ARGS));
        assert!(parse_overstrike(&field).is_none());
        field.push(')');
        assert_eq!(parse_overstrike(&field).unwrap().fragments(), vec!["x"; MAX_ARGS]);
    }

    #[test]
    fn width_limit_counts_unicode_scalars_and_ignores_invalid_contents() {
        for text in ["字", "12", "1", "△"] {
            assert!(fits_enclosure(text));
        }
        for text in ["字字", "123", "", "\t", "\u{fffc}"] {
            assert!(!fits_enclosure(text));
        }
    }
}
