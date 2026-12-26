//! Decimal keypad input uses the Windows ANSI or OEM layout for the active locale.
use super::{oem_byte, windows_byte};

/// An initial zero selects ANSI for one-byte values. Larger numbers denote Unicode.
pub fn alt_code_char(digits: &str, ansi: u16, oem: u16) -> Option<char> {
    let number = digits.bytes().try_fold(0u32, |value, byte| {
        let digit = byte.checked_sub(b'0').filter(|n| *n < 10)?;
        let next = value * 10 + u32::from(digit);
        (next <= 0x10ffff).then_some(next)
    })?;
    let symbol = match u8::try_from(number) {
        Ok(0) => return None,
        Ok(n) if digits.starts_with('0') => windows_byte(ansi, n),
        Ok(n) => oem_byte(oem, n),
        Err(_) => char::from_u32(number)?,
    };
    (!symbol.is_control() && !matches!(symbol, '\u{fffc}' | char::REPLACEMENT_CHARACTER)).then_some(symbol)
}

/// Select only pages available to the document decoder. Do not allocate or use
/// platform locale APIs here. The same tag must work on every editor platform.
pub fn windows_code_pages(locale: Option<&str>) -> (u16, u16) {
    const US: (u16, u16) = (1252, 437);
    const WESTERN: (u16, u16) = (1252, 850);
    let base = locale.unwrap_or_default().split(['.', '@']).next().unwrap_or_default();
    let mut subtags = base.split(['-', '_']);
    let Some([a, b]) = subtags.next().map(str::as_bytes) else {
        return US;
    };
    let language = [a.to_ascii_lowercase(), b.to_ascii_lowercase()];
    let script = |name: &str| subtags.clone().any(|s| s.eq_ignore_ascii_case(name));
    match &language {
        b"en" => match subtags.find(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic())) {
            Some(country) if !country.eq_ignore_ascii_case("us") => WESTERN,
            _ => US,
        },
        b"sr" if script("latn") => (1250, 852),
        b"az" if script("cyrl") => (1251, 866),
        b"ar" | b"fa" | b"ur" => (1256, 437),
        b"az" | b"tr" => (1254, 857),
        b"be" | b"bg" | b"ru" | b"uk" => (1251, 866),
        b"bs" | b"cs" | b"hr" | b"hu" | b"pl" | b"ro" | b"sk" | b"sl" | b"sq" => (1250, 852),
        b"el" => (1253, 737),
        b"et" | b"lv" | b"lt" => (1257, 437),
        b"he" => (1255, 437),
        b"mk" | b"sr" => (1251, 437),
        b"th" => (874, 437),
        b"vi" => (1258, 437),
        b"ca" | b"da" | b"de" | b"es" | b"eu" | b"fi" | b"fo" | b"fr" | b"ga" | b"gl" | b"is" | b"it" | b"nb" | b"nl" | b"nn" | b"no" | b"pt"
        | b"sv" => WESTERN,
        _ => US,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_and_script_control_the_input_layout() {
        for (tag, pair) in [
            ("en-Latn-US", (1252, 437)),
            ("en_GB.UTF-8", (1252, 850)),
            ("az-Cyrl-AZ", (1251, 866)),
            ("sr-LATN", (1250, 852)),
            ("sr", (1251, 437)),
            ("el-GR", (1253, 737)),
            ("ru_RU@foo", (1251, 866)),
            ("zh-Hant", (1252, 437)),
        ] {
            assert_eq!(windows_code_pages(Some(tag)), pair, "{tag}");
        }
    }
    #[test]
    fn keypad_modes_and_invalid_input() {
        for (ansi, oem, decimal, padded, expected) in
            [(1250, 852, "165", "0185", 'ą'), (1253, 737, "128", "0193", 'Α'), (1251, 866, "143", "0207", 'П'), (1254, 857, "141", "0253", 'ı')]
        {
            for code in [decimal, padded] {
                assert_eq!(alt_code_char(code, ansi, oem), Some(expected));
            }
        }
        for input in ["", "000", "0129", "+65", " 65", "65532", "65533", "55296", "1114112", "99999999999999999999999"] {
            assert_eq!(alt_code_char(input, 1252, 437), None, "{input}");
        }
        assert_eq!(alt_code_char("1", 1252, 437), Some('☺'));
        assert_eq!(alt_code_char("213", 1254, 857), None);
        assert_eq!(alt_code_char("000128512", 1252, 437), Some('😀'));
    }
}
