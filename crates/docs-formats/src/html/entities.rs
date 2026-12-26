//! Byte decoding precedes tokenization. Character references are expanded
//! separately inside attributes and text, never in executable or raw markup.
use encoding_rs::Encoding;
use markup5ever::data::{C1_REPLACEMENTS, NAMED_ENTITIES};
use std::borrow::Cow;

pub fn esc(s: &str) -> String {
    let mut html = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            _ => html.push(ch),
        }
    }
    html
}

fn scalar(n: u32) -> char {
    match n {
        0 => char::REPLACEMENT_CHARACTER,
        128..=159 => C1_REPLACEMENTS[(n - 128) as usize].or_else(|| char::from_u32(n)).unwrap_or_default(),
        _ => char::from_u32(n).unwrap_or(char::REPLACEMENT_CHARACTER),
    }
}

fn number(s: &str) -> Option<(char, usize)> {
    let raw = s.strip_prefix('#')?;
    let (digits, base) = raw.strip_prefix(['x', 'X']).map_or((raw, 10), |tail| (tail, 16));
    let mut value = 0_u32;
    let mut count = 0;
    for b in digits.bytes() {
        let Some(d) = char::from(b).to_digit(base) else { break };
        count += 1;
        value = value.saturating_mul(base).saturating_add(d);
    }
    (count > 0).then(|| (scalar(value), s.len() - digits.len() + count))
}

fn named(name: &str) -> Option<(char, Option<char>)> {
    if name == "EURO;" {
        return Some(('€', None));
    }
    let &(a, b) = NAMED_ENTITIES.get(name)?;
    if a == 0 {
        return None;
    }
    Some((char::from_u32(a)?, if b == 0 { None } else { char::from_u32(b) }))
}
fn resolve(s: &str, attribute: bool) -> Option<(char, Option<char>, usize)> {
    if s.starts_with('#') {
        let (ch, n) = number(s)?;
        return Some((ch, None, n + usize::from(s.as_bytes().get(n) == Some(&b';'))));
    }
    let size = s.bytes().take(33).take_while(u8::is_ascii_alphanumeric).count();
    if size == 0 {
        return None;
    }
    if s.as_bytes().get(size) == Some(&b';')
        && let Some((a, b)) = named(&s[..=size])
    {
        return Some((a, b, size + 1));
    }
    for len in (1..=size.min(6)).rev() {
        if let Some((a, b)) = named(&s[..len]) {
            if attribute && s.as_bytes().get(len).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'=') {
                return None;
            }
            return Some((a, b, len));
        }
    }
    None
}

pub(super) fn reference(s: &str, attribute: bool) -> Option<(char, usize)> {
    resolve(s, attribute).map(|(ch, _, length)| (ch, length))
}
pub fn decode_entity(name: &str) -> Option<String> {
    if name.starts_with('#') {
        let (ch, n) = number(name)?;
        return (n == name.len()).then(|| ch.to_string());
    }
    if name.len() > 32 || name.ends_with(';') {
        return None;
    }
    let (a, b) = named(&format!("{name};"))?;
    let mut value = a.to_string();
    value.extend(b);
    Some(value)
}
pub(super) fn expand(s: &str, attr: bool) -> Cow<'_, str> {
    let Some(start) = s.find('&') else { return Cow::Borrowed(s) };
    let mut rest = &s[start..];
    let mut output = String::with_capacity(s.len());
    output.push_str(&s[..start]);
    while let Some((first, tail)) = rest.split_once('&') {
        output.push_str(first);
        if let Some((a, b, len)) = resolve(tail, attr) {
            output.push(a);
            output.extend(b);
            rest = &tail[len..];
        } else {
            output.push('&');
            rest = tail;
        }
    }
    output.push_str(rest);
    Cow::Owned(output)
}
pub fn unescape(s: &str) -> String {
    expand(s, false).into_owned()
}

fn declared(bytes: &[u8]) -> Option<&'static Encoding> {
    let sample = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
    for token in super::lex::Lexer::new(&sample) {
        let super::lex::Token::Start(tag) = token else {
            continue;
        };
        match tag.name.as_ref() {
            "meta" => {
                let from_content = || {
                    let (_, tail) = tag.get("content")?.split_once("charset")?;
                    tail.trim_start().strip_prefix('=')?.trim_start().trim_matches(['"', '\'']).split([';', ' ', '"', '\'']).next()
                };
                if let Some(enc) = tag.get("charset").or_else(from_content).and_then(|s| Encoding::for_label(s.as_bytes())) {
                    return Some(enc);
                }
            }
            "body" | "p" => break,
            _ => {}
        }
    }
    if let Some(xml) = sample.trim_start().strip_prefix("<?xml") {
        let head = xml.split_once("?>")?.0;
        let (_, value) = head.split_once("encoding")?;
        let name = value.trim_start().strip_prefix('=')?.trim_start().trim_start_matches(['"', '\'']).split(['"', '\'']).next()?;
        return Encoding::for_label(name.as_bytes());
    }
    None
}
pub fn decode_as(bytes: &[u8], charset: Option<&str>) -> String {
    if let Some((encoding, skip)) = Encoding::for_bom(bytes) {
        return encoding.decode_without_bom_handling(&bytes[skip..]).0.into_owned();
    }
    let selected = charset.and_then(|name| Encoding::for_label(name.as_bytes())).or_else(|| declared(bytes));
    if let Some(enc) = selected
        && enc != encoding_rs::UTF_16LE
        && enc != encoding_rs::UTF_16BE
    {
        return enc.decode_without_bom_handling(bytes).0.into_owned();
    }
    skaf_text_codecs::text(bytes).into_owned()
}
pub fn decode(bytes: &[u8]) -> String {
    decode_as(bytes, None)
}
