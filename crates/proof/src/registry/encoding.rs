//! Decode the text and flag fields of an externally supplied Hunspell dictionary.

fn directive<'a>(bytes: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let bytes = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    bytes.split(|&byte| byte == b'\n').find_map(|line| {
        let mut words = line.split(|byte| byte.is_ascii_whitespace()).filter(|word| !word.is_empty());
        words.next().filter(|word| word.eq_ignore_ascii_case(name))?;
        words.next()
    })
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn text(bytes: &[u8]) -> Result<&str, String> {
    let bytes = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    std::str::from_utf8(bytes).map_err(|_| "invalid UTF-8 in the dictionary".into())
}

/// Convert a dictionary pair to UTF-8 using the `SET` in its affix file. Default Hunspell flags
/// are bytes even when the words around them are UTF-8.
pub fn decode(affix: &[u8], dictionary: &[u8]) -> Result<(String, String), String> {
    let label = directive(affix, b"SET").unwrap_or(b"UTF-8");
    let label = std::str::from_utf8(label).map_err(|_| "invalid dictionary encoding name".to_string())?;
    let value = label.to_ascii_lowercase();
    if matches!(value.as_str(), "utf8" | "utf-8") {
        if directive(affix, b"FLAG").is_none_or(|flag| flag.eq_ignore_ascii_case(b"default")) {
            return Ok((decode_utf8(affix, true)?, decode_utf8(dictionary, false)?));
        }
        return Ok((text(affix)?.into(), text(dictionary)?.into()));
    }
    if matches!(value.as_str(), "iso8859-1" | "iso-8859-1" | "latin1" | "latin-1") {
        return Ok((latin1(affix), latin1(dictionary)));
    }
    let normalized;
    let label = if let Some(number) = value.strip_prefix("iso8859-") {
        normalized = format!("iso-8859-{number}");
        normalized.as_str()
    } else if value == "microsoft-cp1251" {
        "windows-1251"
    } else if value == "koi8r" {
        "koi8-r"
    } else {
        value.as_str()
    };
    let encoding =
        encoding_rs::Encoding::for_label_no_replacement(label.as_bytes()).ok_or_else(|| format!("unsupported dictionary encoding {label}"))?;
    let decode_file = |bytes| {
        encoding
            .decode_without_bom_handling_and_without_replacement(bytes)
            .map(|value| value.into_owned())
            .ok_or_else(|| format!("the dictionary has invalid bytes for {label}"))
    };
    Ok((decode_file(affix)?, decode_file(dictionary)?))
}

fn push_entry(out: &mut String, token: &[u8]) -> Result<(), String> {
    let mut position = 0;
    while let Some(&byte) = token.get(position) {
        if byte == b'/' {
            out.push_str(text(&token[..position])?);
            out.extend(token[position..].iter().copied().map(char::from));
            return Ok(());
        }
        position += if byte == b'\\' && token.get(position + 1) == Some(&b'/') { 2 } else { 1 };
    }
    out.push_str(text(token)?);
    Ok(())
}

fn decode_utf8(bytes: &[u8], affix: bool) -> Result<String, String> {
    let bytes = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    let mut out = String::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        if line.is_ascii() {
            out.push_str(text(line)?);
            continue;
        }
        let mut tokens = line.chunk_by(|a, b| a.is_ascii_whitespace() == b.is_ascii_whitespace());
        let mut directive = b"".as_slice();
        let mut index: usize = 0;
        let mut comment = false;
        for token in &mut tokens {
            if token.first().is_some_and(|byte| byte.is_ascii_whitespace()) {
                out.push_str(text(token)?);
                continue;
            }
            if affix && index == 0 {
                directive = token;
            }
            let affix_rule = matches!(directive, b"PFX" | b"SFX");
            let metadata = matches!(directive, b"NAME" | b"HOME" | b"VERSION" | b"LANG" | b"AM");
            comment |= affix && token.starts_with(b"#") && (!affix_rule || index > 4);
            if comment || metadata {
                out.push_str(&String::from_utf8_lossy(token));
            } else if (!affix && index == 0) || (affix_rule && index == 3) {
                push_entry(&mut out, token)?;
            } else if affix && index == 1 && (affix_rule || flag_argument(directive)) {
                out.extend(token.iter().copied().map(char::from));
            } else {
                out.push_str(text(token)?);
            }
            index += 1;
        }
    }
    Ok(out)
}

fn flag_argument(directive: &[u8]) -> bool {
    matches!(
        directive,
        b"AF"
            | b"CIRCUMFIX"
            | b"COMPOUNDBEGIN"
            | b"COMPOUNDEND"
            | b"COMPOUNDFLAG"
            | b"COMPOUNDFORBIDFLAG"
            | b"COMPOUNDLAST"
            | b"COMPOUNDFIRST"
            | b"COMPOUNDMIDDLE"
            | b"COMPOUNDPERMITFLAG"
            | b"COMPOUNDROOT"
            | b"COMPOUNDRULE"
            | b"FORBIDDENWORD"
            | b"FORCEUCASE"
            | b"GENERATE"
            | b"HU_KOTOHANGZO"
            | b"KEEPCASE"
            | b"LEMMA_PRESENT"
            | b"NEEDAFFIX"
            | b"NOSUGGEST"
            | b"ONLYINCOMPOUND"
            | b"ONLYROOT"
            | b"PSEUDOROOT"
            | b"SUBSTANDARD"
            | b"WARN"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_dictionary_encoding_and_utf8_byte_flags() {
        let (_, latin) = decode(b"SET ISO8859-1\n", b"1\nfianc\xe9\n").unwrap();
        assert_eq!(latin, "1\nfiancé\n");
        let (affix, words) = decode(b"SET UTF-8\nSFX \xc4 Y 1\n", b"1\nabc/\xc4\n").unwrap();
        assert!(affix.contains("SFX Ä"));
        assert_eq!(words, "1\nabc/Ä\n");
        assert!(decode(b"SET unknown\n", b"0\n").is_err());
    }
}
