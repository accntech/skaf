//! Unicode blocks that use the interface's East Asian font stack.

/// Includes ideographs and compatibility forms as well as kana, Hangul and bopomofo.
pub fn is_cjk(c: char) -> bool {
    let scalar = u32::from(c);
    if scalar < 0x10000 {
        (0x2e80..=0x2fdf).contains(&scalar)
            || (0x3000..=0x4dbf).contains(&scalar)
            || (0x4e00..=0x9fff).contains(&scalar)
            || (0xac00..=0xd7af).contains(&scalar)
            || (0xf900..=0xfaff).contains(&scalar)
            || (0xfe30..=0xfe4f).contains(&scalar)
            || (0xff00..=0xffef).contains(&scalar)
    } else {
        (0x20000..0x40000).contains(&scalar)
    }
}

/// Outline table tags that the font backend can render.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const OUTLINE_TABLES: [&[u8; 4]; 4] = [b"glyf", b"CFF ", b"CFF2", b"VARC"];
