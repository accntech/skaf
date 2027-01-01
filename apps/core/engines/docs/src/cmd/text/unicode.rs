//! Insert literal symbols and convert selections between hexadecimal and Unicode.
use super::{CmdError, CmdResult, Pos, Selection, Session, Value, autoformat, p, sel_result, type_page_break, type_text};
use document::{
    encoding::{OEM_CODE_PAGES, SINGLE_BYTE_CODE_PAGES, alt_code_char, windows_code_pages},
    para::OBJ,
};

fn printable(symbol: char) -> bool {
    symbol != OBJ && !symbol.is_control()
}

fn from_hex(input: &str) -> Option<char> {
    if !(1..=6).contains(&input.len()) || !input.bytes().all(|d| d.is_ascii_hexdigit()) {
        return None;
    }
    char::from_u32(u32::from_str_radix(input, 16).ok()?).filter(|&c| printable(c))
}

fn toggle_range(text: &str, begin: usize, end: usize) -> Result<(usize, String), CmdError> {
    let invalid = || CmdError::Failed("Move the caret to a character boundary.".into());
    let selection = text.get(begin..end).ok_or_else(invalid)?;
    if !selection.is_empty() {
        let digits = selection.strip_prefix("u+").or_else(|| selection.strip_prefix("U+")).unwrap_or(selection);
        if let Some(symbol) = from_hex(digits) {
            return Ok((begin, symbol.into()));
        }
        if let Some(symbol) = selection.chars().next()
            && symbol.len_utf8() == selection.len()
            && printable(symbol)
        {
            return Ok((begin, format!("{:04X}", symbol as u32)));
        }
        return Err(CmdError::Failed("Select one character or its code, such as 00E9.".into()));
    }
    let left = text.get(..end).ok_or_else(invalid)?;
    // Try the longest valid suffix first. Only ASCII digits are included, so
    // subtracting their count always produces a character boundary.
    let width = left.bytes().rev().take(6).take_while(u8::is_ascii_hexdigit).count();
    for n in (1..=width).rev() {
        let (prefix, code) = left.split_at(end - n);
        if let Some(symbol) = from_hex(code) {
            let start = prefix.len() - if prefix.ends_with("U+") || prefix.ends_with("u+") { 2 } else { 0 };
            return Ok((start, symbol.into()));
        }
    }
    let (at, ch) = left
        .char_indices()
        .next_back()
        .filter(|&(_, c)| printable(c))
        .ok_or_else(|| CmdError::Failed("Place the caret after a character or a character code.".into()))?;
    Ok((at, format!("{:04X}", ch as u32)))
}

pub(super) fn toggle_unicode(session: &mut Session, _: &Value) -> CmdResult {
    let (start, end) = session.sel.ordered();
    if start.story != end.story || start.path != end.path {
        return Err(CmdError::Failed("Keep the character-code selection inside one paragraph.".into()));
    }
    let paragraph = session.doc.para_at(&end).ok_or_else(|| CmdError::Failed("Place the caret in a paragraph.".into()))?;
    let (off, insert) = toggle_range(&paragraph.text, start.off, end.off)?;
    session.sel = Selection::new(Pos { off, ..start }, end);
    session.clear_pending_formatting();
    type_text(session, &insert)?;
    sel_result(session)
}

pub(super) fn insert_code(session: &mut Session, args: &Value) -> CmdResult {
    let input = p::req_str(args, "code")?;
    let page = |field: &str, choices: &[u16], fallback: u16| -> Result<u16, CmdError> {
        let Some(value) = p::u64(args, field) else { return Ok(fallback) };
        choices.iter().copied().find(|&n| u64::from(n) == value).ok_or_else(|| CmdError::Params(format!("{field} must be one of {choices:?}")))
    };
    let symbol = alt_code_char(input, page("ansi", &SINGLE_BYTE_CODE_PAGES, 1252)?, page("oem", &OEM_CODE_PAGES, system_oem_code_page())?)
        .ok_or_else(|| CmdError::Failed(format!("{input:?} isn't a character code")))?;
    let mut result = autoformat::insert(session, &serde_json::json!({"text":symbol}))?;
    if let Some(map) = result.as_object_mut() {
        map.insert("char".into(), Value::String(symbol.into()));
    }
    Ok(result)
}

pub fn system_code_pages() -> (u16, u16) {
    const WESTERN: (u16, u16) = (1252, 437);
    match crate::session::system_locale() {
        Some(locale) => windows_code_pages(Some(locale)),
        None => WESTERN,
    }
}
pub fn system_oem_code_page() -> u16 {
    let (_, configured) = system_code_pages();
    alt_oem_page(configured)
}
pub fn oem_code_page(locale: Option<&str>) -> u16 {
    alt_oem_page(windows_code_pages(locale).1)
}

fn alt_oem_page(configured: u16) -> u16 {
    match configured {
        850 => 850,
        _ => 437,
    }
}

fn put(session: &mut Session, ch: char) -> Result<(), CmdError> {
    type_text(session, ch.encode_utf8(&mut [0; 4]))
}

pub(super) fn ins_char(session: &mut Session, ch: char) -> CmdResult {
    put(session, ch)?;
    sel_result(session)
}
pub(super) fn insert_break(session: &mut Session, ch: char) -> CmdResult {
    preserve_selection(session, |s| put(s, ch))
}
pub(in crate::cmd) fn page_break(session: &mut Session) -> CmdResult {
    preserve_selection(session, type_page_break)
}

fn preserve_selection(s: &mut Session, action: impl FnOnce(&mut Session) -> Result<(), CmdError>) -> CmdResult {
    let prior = crate::cmd::objects::object_selection(s).map(|(pos, item)| (pos, item.clone()));
    if let Some((position, _)) = &prior {
        s.sel = Selection::caret(position.clone());
    }
    action(s)?;
    if let Some((_, item)) = prior {
        let mut pos = s.sel.drag.end.clone();
        let after = s
            .doc
            .para_at(&pos)
            .and_then(|para| para.objects_with_offsets().find_map(|(off, candidate)| (off >= pos.off && *candidate == item).then_some(off)));
        if let Some(off) = after {
            pos.off = off;
            crate::cmd::objects::select_object(s, &pos);
        }
    }
    sel_result(s)
}

#[test]
fn unicode_suffix_respects_byte_boundaries() {
    let input = "ąU+1F680";
    assert_eq!(toggle_range(input, input.len(), input.len()).ok(), Some((2, "🚀".into())));
    assert!(toggle_range(input, 1, 2).is_err());
    assert_eq!(toggle_range("中", 0, 3).ok(), Some((0, "4E2D".into())));
    assert!(toggle_range("FFFC", 0, 4).is_err());
}
