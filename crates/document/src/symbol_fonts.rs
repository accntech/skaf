//! Map the legacy symbol encodings to Unicode for layout and text export.
//! The original code stays in the document for a faithful saved copy.
#[path = "symbol_data.rs"]
mod source;

fn family_table(preference: &str) -> Option<&'static [char; 224]> {
    for family in preference.split(';').map(str::trim) {
        let found = match family.len() {
            6 if family.eq_ignore_ascii_case("Symbol") => &source::ADOBE,
            8 if family.eq_ignore_ascii_case("Webdings") => &source::WEB,
            9 if family.eq_ignore_ascii_case("Wingdings") => &source::WING_1,
            11 if family.eq_ignore_ascii_case("Wingdings 2") => &source::WING_2,
            11 if family.eq_ignore_ascii_case("Wingdings 3") => &source::WING_3,
            13 if family.eq_ignore_ascii_case("Symbol (PCL6)") => &source::ADOBE,
            _ => continue,
        };
        return Some(found);
    }
    None
}

fn offset(c: char) -> Option<usize> {
    match c {
        // A literal soft hyphen denotes a discretionary break.
        '\u{ad}' => None,
        ' '..='\u{ff}' => Some(c as usize - 0x20),
        '\u{f020}'..='\u{f0ff}' => Some(c as usize - 0xf020),
        _ => None,
    }
}

fn decode(table: &[char; 224], c: char) -> Option<char> {
    let decoded = table[offset(c)?];
    (decoded != '\0').then_some(decoded)
}

pub fn is_symbol_font(family: &str) -> bool {
    family_table(family).is_some()
}

pub fn symbol_char(family: &str, c: char) -> Option<char> {
    decode(family_table(family)?, c)
}

pub fn map_text(family: &str, text: &str) -> String {
    let Some(table) = family_table(family) else { return text.to_owned() };
    let mut output = String::with_capacity(text.len());
    output.extend(text.chars().map(|c| decode(table, c).unwrap_or(c)));
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_code_and_private_code_are_equivalent_for_each_family() {
        let variants = ["Symbol", " symbol (pcl6) ", "Wingdings", "Wingdings 2", "Wingdings 3", "Webdings"];
        for name in variants {
            assert!(is_symbol_font(name), "{name}");
            for byte in 0x20..=0xff {
                let plain = char::from_u32(byte).unwrap();
                let vendor = char::from_u32(0xf000 + byte).unwrap();
                let expected = if byte == 0xad { None } else { symbol_char(name, vendor) };
                assert_eq!(symbol_char(name, plain), expected, "{name} byte {byte:#x}");
                if name.contains("pcl6") {
                    assert_eq!(symbol_char(name, vendor), symbol_char("Symbol", vendor));
                }
            }
        }
    }

    #[test]
    fn representative_symbol_codes() {
        let examples: &[(&str, &[(u8, char)])] = &[
            ("Symbol", &[(0x41, 'Α'), (0x57, 'Ω'), (0x61, 'α'), (0x6d, 'μ'), (0xa5, '∞'), (0xb7, '•'), (0xd6, '√')]),
            ("  symbol (PCL6) ", &[(0xb3, '≥')]),
            ("Wingdings", &[(0x28, '🕿'), (0x4a, '☺'), (0x4c, '☹'), (0x6e, '◼'), (0x76, '❖'), (0xa7, '▪'), (0xd8, '⮚'), (0xfc, '✓'), (0xfe, '🗹')]),
            ("Wingdings 2", &[(0x4f, '🗴'), (0x50, '🗸')]),
            ("Wingdings 3", &[(0x21, '⭠')]),
            ("Webdings", &[(0x59, '🎔'), (0x61, '✔'), (0xff, '🕊')]),
        ];
        for &(family, mappings) in examples {
            for &(byte, output) in mappings {
                let c = char::from_u32(0xf000 + u32::from(byte)).unwrap();
                assert_eq!(symbol_char(family, c), Some(output), "{family} at {byte:#x}");
            }
        }
        for (name, byte) in [("Symbol", 0x60), ("Wingdings", 0xff), ("Wingdings 2", 0xfa), ("Wingdings 3", 0xf1)] {
            assert_eq!(symbol_char(name, char::from_u32(0xf000 + byte).unwrap()), None, "{name} at {byte:#x}");
        }
    }

    #[test]
    fn fallback_respects_font_priority_and_leaves_unmapped_scalars_intact() {
        assert_eq!(map_text("Arial; Wingdings; Symbol", "J\u{f04c}é"), "☺☹\u{1f879}");
        assert_eq!(map_text("Arial", "J\u{f04c}"), "J\u{f04c}");
        for unknown in ["Arial", "Calibri", "Symbol (unknown)"] {
            assert!(!is_symbol_font(unknown));
            assert_eq!(symbol_char(unknown, '\u{f04a}'), None);
            assert_eq!(symbol_char(unknown, '\u{a7}'), None);
        }
        for value in ['\u{1f}', '\u{100}', '\u{10ffff}', '😀'] {
            assert_eq!(symbol_char("Wingdings", value), None);
            assert_eq!(symbol_char("Symbol", value), None);
        }
    }
}
