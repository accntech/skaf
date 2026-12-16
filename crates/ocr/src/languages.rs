//! Parse explicit OCR language selections with a bounded number of tokens.
pub const SEPARATOR: char = '+';
pub const MAX_LANGUAGES: usize = 8;
pub fn is_set(language: &str) -> bool {
    language.contains(SEPARATOR)
}
pub fn parse_set(language: &str) -> Result<Vec<String>, String> {
    let mut selected: Vec<String> = Vec::new();
    for item in language.split(SEPARATOR).map(str::trim) {
        if !(1..=16).contains(&item.len()) || item.bytes().any(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'_' | b'-')) {
            return Err("invalid OCR language code".into());
        }
        if selected.iter().any(|s| s.eq_ignore_ascii_case(item)) {
            continue;
        }
        if selected.len() >= MAX_LANGUAGES {
            return Err(format!("select at most {MAX_LANGUAGES} languages"));
        }
        selected.push(item.to_ascii_lowercase());
    }
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_splits_trims_lowercases_and_keeps_each_code_once() {
        assert_eq!(parse_set("en").unwrap(), ["en"]);
        assert_eq!(parse_set(" EN + fr+en+chi_sim ").unwrap(), ["en", "fr", "chi_sim"]);
        assert!(is_set("en+fr") && !is_set("en"));
    }

    #[test]
    fn a_malformed_or_oversized_set_is_refused() {
        for bad in ["", "en+", "+fr", "en++fr", "en+f r", "en;fr", "en+../x", "aaaaaaaaaaaaaaaaa"] {
            assert!(parse_set(bad).is_err(), "{bad:?}");
        }
        let nine = ["a", "b", "c", "d", "e", "f", "g", "h", "i"].join("+");
        assert!(parse_set(&nine).unwrap_err().contains("at most 8"));
        assert_eq!(parse_set(&(nine.replace("+i", "+a"))).unwrap().len(), 8, "a repeat does not count twice");
    }
}
