//! Code pages for text and glyph runs in legacy Word documents.
//! Upper halves are packed as little-endian BMP values. ASCII needs no lookup.

mod keyboard;
pub use keyboard::{alt_code_char, windows_code_pages};

// Match the row assignments used by `cargo xtask generate code-pages`.
// Identifiers follow Microsoft's Code Page Identifiers reference.
// https://learn.microsoft.com/windows/win32/intl/code-page-identifiers
const WINDOWS_ROWS: usize = 10;
const FIRST_DOS: usize = WINDOWS_ROWS + 1;
const FIRST_WINDOWS: u16 = 1250;
const THAI: u16 = 874;
pub const SINGLE_BYTE_CODE_PAGES: [u16; WINDOWS_ROWS] = {
    let mut ids = [THAI; WINDOWS_ROWS];
    let mut page = FIRST_WINDOWS;
    while page <= 1258 {
        ids[(page - FIRST_WINDOWS + 1) as usize] = page;
        page += 1;
    }
    ids
};
/// The first six DOS rows are also available in the Word text decoder.
/// Keep the extended keyboard table separate from the text import policy.
pub const OEM_CODE_PAGES: [u16; 6] = dos::text_pages();

pub const MAC_ROMAN_CODE_PAGE: u16 = 10000;
pub const MULTIBYTE_CODE_PAGES: [u16; 4] = [932, 936, 949, 950];

const fn decode(row: usize, byte: u8) -> char {
    const DATA: &[u8; (FIRST_DOS + dos::DOS_CODE_PAGES.len()) * 256] = include_bytes!("encoding.bin");
    if byte.is_ascii() {
        return byte as char;
    }
    let start = 256 * row + 2 * (byte & 127) as usize;
    let point = u16::from_le_bytes([DATA[start], DATA[start + 1]]);
    match char::from_u32(point as u32) {
        Some(ch) => ch,
        None => char::REPLACEMENT_CHARACTER,
    }
}

pub fn cp1252(byte: u8) -> char {
    decode(3, byte)
}

pub fn windows_byte(page: u16, byte: u8) -> char {
    if byte.is_ascii() {
        return byte as char;
    }
    let row = match page {
        FIRST_WINDOWS..=1258 => usize::from(page - FIRST_WINDOWS) + 1,
        THAI => 0,
        MAC_ROMAN_CODE_PAGE => WINDOWS_ROWS,
        _ => 3,
    };
    decode(row, byte)
}

pub fn oem_byte(page: u16, byte: u8) -> char {
    const SYMBOLS: &str = "\0☺☻♥♦♣♠•◘○◙♂♀♪♫☼►◄↕‼¶§▬↨↑↓→←∟↔▲▼";
    match byte {
        1..=31 => SYMBOLS.chars().nth(byte.into()).unwrap_or(char::REPLACEMENT_CHARACTER),
        127 => '⌂',
        _ => decode(dos::text_row(page).unwrap_or(FIRST_DOS), byte),
    }
}

pub fn code_page_byte(page: u16, byte: u8) -> char {
    if byte.is_ascii() {
        return byte as char;
    }
    if let Some(row) = dos::text_row(page) {
        return decode(row, byte);
    }
    windows_byte(page, byte)
}

pub fn is_byte_code_page(page: u16) -> bool {
    matches!(page, THAI | FIRST_WINDOWS..=1258 | MAC_ROMAN_CODE_PAGE) || dos::text_row(page).is_some()
}

pub fn multibyte_encoding_name(page: u16) -> Option<&'static str> {
    let index = MULTIBYTE_CODE_PAGES.iter().position(|&id| id == page)?;
    Some(["shift_jis", "gbk", "euc-kr", "big5"][index])
}

pub fn is_multibyte_code_page(page: u16) -> bool {
    MULTIBYTE_CODE_PAGES.contains(&page)
}

pub fn is_text_code_page(page: u16) -> bool {
    is_multibyte_code_page(page) || is_byte_code_page(page)
}

/// Map a font charset to a fixed decoder. ANSI and DEFAULT need the document
/// locale. Symbol fonts are handled by the glyph mapper, outside this API.
///
/// IDs: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-wmf/0d0b32ac-a836-4bd2-a112-b6000a1b4fc9
/// Pages: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-ucoderef/28fefe92-d66c-4b03-90a9-97b473223d43
pub fn charset_code_page(charset: i32) -> Option<u16> {
    let page = match u8::try_from(charset).ok()? {
        // Windows text encodings in code-page order.
        0xee => 1250, // Central European
        0xcc => 1251, // Cyrillic
        0xa1 => 1253, // Greek
        0xa2 => 1254, // Turkish
        0xb1 => 1255, // Hebrew
        0xb2 => 1256, // Arabic
        0xba => 1257, // Baltic
        0xa3 => 1258, // Vietnamese
        0xde => 874,  // Thai
        0x80 => 932,  // Japanese
        0x86 => 936,  // Simplified Chinese
        0x81 => 949,  // Korean
        0x88 => 950,  // Traditional Chinese
        0x4d => MAC_ROMAN_CODE_PAGE,
        // Legacy templates use both identifiers for the default DOS font.
        0xfe | 0xff => 437,
        _ => return None,
    };
    Some(page)
}

/// DOS byte values 128–255 for readers that expose whole character tables.
pub mod dos {
    const fn expand(row: usize) -> [char; 128] {
        let mut result = ['\0'; 128];
        let mut index = 0;
        while index < result.len() {
            result[index] = super::decode(row, 128 + index as u8);
            index += 1;
        }
        result
    }
    macro_rules! pages {
        ($($page:literal => $table:ident ($row:literal)),+ $(,)?)=>{
            $(pub const $table:[char;128]=expand($row);)+
            pub const DOS_CODE_PAGES:[u16;15]=[$($page),+];
            pub(super) const fn text_pages() -> [u16; 6] {
                let mut pages = [0; 6];
                let rows = [$(($row, $page)),+];
                let mut i = 0;
                while i < rows.len() {
                    let (row, page) = rows[i];
                    let slot = row - super::FIRST_DOS;
                    if slot < pages.len() {
                        pages[slot] = page;
                    }
                    i += 1;
                }
                pages
            }

            pub(super) fn text_row(id: u16) -> Option<usize> {
                let row = match id { $($page => $row,)+ _ => return None };
                (row < super::FIRST_DOS + super::OEM_CODE_PAGES.len()).then_some(row)
            }

            pub fn dos_upper(id:u16)->Option<&'static [char;128]>{
                match id { $($page=>Some(&$table),)+_=>None }
            }
        };
    }
    pages! {
        437=>DOS437(11), 720=>DOS720(17), 737=>DOS737(12), 775=>DOS775(18),
        850=>DOS850(13), 852=>DOS852(14), 855=>DOS855(19), 857=>DOS857(15),
        860=>DOS860(20), 861=>DOS861(21), 863=>DOS863(22), 864=>DOS864(23),
        865=>DOS865(24), 866=>DOS866(16), 869=>DOS869(25),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_dos_pages() {
        for page in dos::DOS_CODE_PAGES {
            let upper = dos::dos_upper(page).unwrap();
            assert_eq!(upper.len(), 128);
            if OEM_CODE_PAGES.contains(&page) {
                for byte in 128u8..=255 {
                    assert_eq!(upper[(byte - 128) as usize], oem_byte(page, byte));
                }
            }
        }
        assert_eq!(dos::DOS720[0], char::REPLACEMENT_CHARACTER);
        assert_eq!(dos::DOS720[2], 'é');
        assert_eq!(dos::dos_upper(1252), None);
    }

    #[test]
    fn all_supported_pages_and_ascii_controls() {
        for page in 0..=u16::MAX {
            let single = SINGLE_BYTE_CODE_PAGES.contains(&page) || OEM_CODE_PAGES.contains(&page) || page == MAC_ROMAN_CODE_PAGE;
            assert_eq!(single, is_byte_code_page(page));
            assert_eq!(is_text_code_page(page), single || multibyte_encoding_name(page).is_some());
            if single {
                for byte in 0..=255 {
                    let value = code_page_byte(page, byte);
                    if byte.is_ascii() {
                        assert_eq!(value, char::from(byte));
                    } else if OEM_CODE_PAGES.contains(&page) {
                        assert_eq!(value, oem_byte(page, byte));
                    } else {
                        assert_eq!(value, windows_byte(page, byte));
                    }
                }
            }
        }
    }

    #[test]
    fn eastern_and_western_script_samples() {
        for (page, text, expected) in [
            (1251, &[0xCC, 0xE8, 0xF0][..], "Мир"),
            (1250, &[0xa3, 0xf3, 0x64, 0x9f], "Łódź"),
            (1253, &[0xe1, 0xe2], "αβ"),
            (1255, &[0xca], "\u{5ba}"),
            (10000, &[0x80, 0xdb], "Ä€"),
            (1252, &[0x80, 0x81, 0x8d, 0x8f, 0x90, 0x9d], "€\u{81}\u{8d}\u{8f}\u{90}\u{9d}"),
            (7777, &[0x80], "€"),
            (437, &[130, 160], "éá"),
            (737, &[128, 153], "Αβ"),
            (850, &[157, 233], "ØÚ"),
            (852, &[165, 136], "ął"),
            (857, &[141, 152, 213], "ıİ�"),
            (866, &[128, 129], "АБ"),
        ] {
            let result: String = text.iter().map(|&b| code_page_byte(page, b)).collect();
            assert_eq!(result, expected, "page {page}");
        }
    }

    #[test]
    fn glyphs_and_control_codes_have_distinct_meanings() {
        assert_eq!(oem_byte(0, 1), '☺');
        assert_eq!(oem_byte(0, 127), '⌂');
        assert_eq!(oem_byte(0, 233), 'Θ');
        assert_eq!(code_page_byte(437, 1), '\u{1}');
        assert_eq!(cp1252(0x80), '€');
    }

    #[test]
    fn charset_routes_are_language_specific() {
        for (tag, expected) in [(128, "shift_jis"), (129, "euc-kr"), (134, "gbk"), (136, "big5")] {
            assert_eq!(charset_code_page(tag).and_then(multibyte_encoding_name), Some(expected));
        }
        for (tag, page) in [(77, 10000), (254, 437), (255, 437), (204, 1251)] {
            assert_eq!(charset_code_page(tag), Some(page));
        }
        for (index, tag) in [238, 204, 0, 161, 162, 177, 178, 186, 163].into_iter().enumerate() {
            if tag != 0 {
                assert_eq!(charset_code_page(tag), Some(1250 + index as u16));
            }
        }
        assert_eq!(charset_code_page(222), Some(874));
        assert_eq!((0..=255).filter(|&byte| charset_code_page(byte).is_some()).count(), 16);
        for id in [i32::MIN, -1, 0, 1, 2, 256, 384, i32::MAX] {
            assert_eq!(charset_code_page(id), None);
        }
    }
}
