use crate::{Error, UnknownEntity, is_name, is_xml_char};
use std::borrow::Cow;

pub fn to_utf8(raw: &[u8]) -> Cow<'_, [u8]> {
    let (little, data) = match raw {
        [255, 254, tail @ ..] => (true, tail),
        [254, 255, tail @ ..] => (false, tail),
        [0, 1..=255, 0, 1..=255, ..] => (false, raw),
        [1..=255, 0, 1..=255, 0, ..] => (true, raw),
        _ => return Cow::Borrowed(raw.strip_prefix(&[239, 187, 191]).unwrap_or(raw)),
    };
    let units = data.as_chunks::<2>().0.iter().copied().map(if little { u16::from_le_bytes } else { u16::from_be_bytes });
    let mut text = String::with_capacity(data.len() / 2);
    text.extend(char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
    Cow::Owned(text.into_bytes())
}

fn digits(token: &str) -> Option<(&str, u32)> {
    let n = token.strip_prefix('#')?;
    let (digits, base) = match n.strip_prefix(['x', 'X']) {
        Some(hex) => (hex, 16),
        None => (n, 10),
    };
    (!digits.is_empty() && digits.chars().all(|c| c.is_digit(base))).then_some((digits, base))
}
pub fn entity(token: &str) -> Option<char> {
    if let Some((raw, base)) = digits(token) {
        return char::from_u32(u32::from_str_radix(raw, base).ok()?).filter(|c| is_xml_char(*c));
    }
    quick_xml::escape::resolve_xml_entity(token)?.chars().next()
}
pub(crate) fn reference(out: &mut String, token: &str, policy: UnknownEntity, strict: bool, at: usize, attribute: bool) -> Result<(), Error> {
    let malformed = token.starts_with("#X") && strict || !(is_name(token) || digits(token).is_some());
    if malformed && strict {
        return Err(Error::Syntax { at, msg: "invalid entity reference".into() });
    }
    if let Some(ch) = entity(token) {
        out.push(ch);
    } else if malformed || (attribute && !token.is_ascii()) || policy == UnknownEntity::Literal {
        out.push('&');
        out.push_str(token);
        out.push(';');
    } else if policy == UnknownEntity::Error {
        return Err(Error::UnknownEntity { at, name: token.into() });
    }
    Ok(())
}
pub(crate) fn normalize(raw: &str, attribute: bool) -> Cow<'_, str> {
    if !raw.contains('\r') && !(attribute && raw.contains(['\n', '\t'])) {
        return Cow::Borrowed(raw);
    }
    let mut output = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(mut c) = chars.next() {
        if c == '\r' {
            chars.next_if_eq(&'\n');
            c = '\n';
        }
        output.push(if attribute && matches!(c, '\t' | '\n') { ' ' } else { c });
    }
    Cow::Owned(output)
}
// Each ampersand ends the previous candidate, so a run of ampersands is linear.
pub(crate) fn expand(text: &str, policy: UnknownEntity, strict: bool, start: usize) -> Result<String, Error> {
    let mut chunks = text.split('&');
    let mut result = String::with_capacity(text.len());
    result.push_str(chunks.next().unwrap_or_default());
    let mut pos = start + result.len();
    for chunk in chunks {
        if let Some((token, rest)) = chunk.split_once(';') {
            reference(&mut result, token, policy, strict, pos, true)?;
            result.push_str(rest);
        } else if strict {
            return Err(Error::Syntax { at: pos, msg: "unterminated reference".into() });
        } else {
            result.push('&');
            result.push_str(chunk);
        }
        pos += 1 + chunk.len();
    }
    Ok(result)
}
pub fn unescape(s: &str) -> String {
    expand(s, UnknownEntity::Literal, false, 0).unwrap_or_else(|_| s.to_owned())
}
