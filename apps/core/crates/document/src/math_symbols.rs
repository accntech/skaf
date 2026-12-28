//! Equation command names and preferred export spellings.
#[path = "math_keyword_data.rs"]
mod commands;

pub use commands::SYMBOLS;

pub fn symbol(name: &str) -> Option<char> {
    let sorted = commands::SORTED_NAME;
    if let Ok(position) = sorted.binary_search_by(|&index| SYMBOLS[usize::from(index)].0.cmp(name)) {
        return Some(SYMBOLS[usize::from(sorted[position])].1);
    }

    let (&tail, head) = name.as_bytes().split_last()?;
    if !tail.is_ascii_alphanumeric() {
        return None;
    }
    let family = match head {
        b"double" => crate::math::MScr::DoubleStruck,
        b"script" => crate::math::MScr::Script,
        b"fraktur" => crate::math::MScr::Fraktur,
        _ => return None,
    };
    let plain = char::from(tail);
    let decorated = crate::math::math_alnum(plain, false, false, family);
    (plain != decorated).then_some(decorated)
}

pub fn name_of(c: char) -> Option<&'static str> {
    let sorted = commands::SORTED_SCALAR;
    let index = sorted.binary_search_by_key(&c, |(scalar, _)| *scalar).ok()?;
    Some(sorted[index].1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn public_spellings_and_aliases_match_bidirectional_lookup() {
        let mut export = BTreeMap::new();
        for &(name, glyph) in SYMBOLS {
            assert_eq!(symbol(name), Some(glyph));
            export.entry(glyph).or_insert(name);
        }
        for (glyph, first_name) in export {
            assert_eq!(name_of(glyph), Some(first_name));
        }
        assert_eq!(SYMBOLS.len(), 325);
        assert_eq!(symbol("alpha"), Some('α'));
        assert_eq!(name_of('≤'), Some("le"));
        assert_eq!(symbol("doubleR"), Some('ℝ'));
        assert_eq!(symbol("scriptL"), Some('ℒ'));
        assert_eq!(symbol("nonesuch"), None);
    }
}
