//! Commands for page furniture and small pieces of inline content.
use super::{TextColor, delete_selection, sel_result, type_text, type_text_with_lang};
use crate::{CmdError, CmdResult, Selection, Session, p};
use document::{
    InlineObject, Paragraph, Pos,
    para::PAGE_BREAK,
    para_block,
    props::{Border, BorderStyle, Borders, CharProps, Rgb},
};
use serde_json::Value;

mod calendar;
mod caps;
mod page_number;

pub use calendar::{
    default_date_picture, default_time_picture, format_date, format_date_at, format_date_at_in, format_date_in, format_date_parts,
    format_date_parts_in,
};
pub use caps::{DropCapState, drop_cap_state};
pub(super) use caps::{drop_cap, drop_cap_off};
pub(super) use page_number::{page_number, remove_page_number};

const MAX_CONTENT_BYTES: usize = 1 << 20;

fn make_field(instruction: impl Into<String>, value: impl Into<String>) -> InlineObject {
    InlineObject::Field { instr: instruction.into(), result: value.into(), locked: false, dirty: false, code: false, form: String::new() }
}

fn add_field(session: &mut Session, field: InlineObject, style: &CharProps) -> Result<(), CmdError> {
    let origin = delete_selection(session)?;
    session.sel = Selection::caret(session.doc.insert_object(&origin, field, style)?);
    Ok(())
}

pub(super) fn date_time(session: &mut Session, args: &Value) -> CmdResult {
    let chosen = match p::str(args, "language") {
        lang @ (None | Some("en-US" | "pt-BR")) => lang,
        Some(_) => return Err(CmdError::Params("Choose en-US or pt-BR as the language.".into())),
    };
    let mut style = session.typing_props();
    if let Some(language) = chosen {
        style.lang = Some(language.to_owned());
    }
    let (start, _) = session.sel.ordered();
    let resolved = session.doc.para_at(&start).and_then(|p| session.doc.styles.resolve_char(p.props.style.as_deref(), &style).lang);
    let language = resolved.as_deref();
    let picture = p::str(args, "format").unwrap_or_else(|| default_date_picture(language));
    if !(1..=120).contains(&picture.len()) || picture.contains(['"', '\\']) {
        return Err(CmdError::Params("Supply a valid date format pattern.".into()));
    }
    let value = format_date_in(picture, language);
    if p::bool(args, "update") == Some(true) {
        let code = format!("DATE \\@ \"{picture}\"");
        add_field(session, make_field(code, value), &style)?;
    } else {
        type_text_with_lang(session, &value, chosen)?;
    }
    sel_result(session)
}

pub(super) fn field(session: &mut Session, args: &Value) -> CmdResult {
    let instruction = p::req_str(args, "instr")?.trim();
    if !(1..=4096).contains(&instruction.len()) {
        return Err(CmdError::Params("Supply a valid field code.".into()));
    }
    let value = p::str(args, "result").unwrap_or("");
    if value.len() > MAX_CONTENT_BYTES {
        return Err(CmdError::Params("field result exceeds the size limit".into()));
    }
    let style = session.typing_props();
    add_field(session, make_field(instruction, value), &style)?;
    let _ = crate::cmd::references::update_fields(session);
    sel_result(session)
}

pub(super) fn symbol(session: &mut Session, args: &Value) -> CmdResult {
    let text = p::req_str(args, "char")?;
    if text.is_empty() || text.chars().take(65).count() > 64 {
        return Err(CmdError::Params("Give 1 to 64 characters in `char`.".into()));
    }
    let Some(font) = p::str(args, "font").map(str::trim).filter(|v| !v.is_empty()) else {
        type_text(session, text)?;
        return sel_result(session);
    };
    if font.len() > 256 {
        return Err(CmdError::Params("Specify the family in `font`.".into()));
    }
    let inherited = session.typing_props();
    let mut encoded = inherited.clone();
    encoded.sym_font = Some(font.to_owned());
    let mut plain = inherited.clone();
    plain.font = Some(font.to_owned());
    let symbol_face = document::symbol_fonts::is_symbol_font(font);
    let uses_symbol = |ch: char| ch <= '\u{ffff}' && (symbol_face || ('\u{f020}'..='\u{f0ff}').contains(&ch));
    let can_batch = !session.doc.settings.track_changes;
    let ordinary = |ch: char| !ch.is_control() && ch != '\u{2029}' && !document::bidi::attaches_to_previous(ch);
    let mut units = text.char_indices().peekable();
    let result = (|| {
        while let Some((start, ch)) = units.next() {
            let symbol = uses_symbol(ch);
            // Controls keep the existing key-by-key behavior. Adjacent glyphs
            // with the same encoding share one text insertion and one style.
            if can_batch && ordinary(ch) {
                while let Some(&(_, next)) = units.peek() {
                    if !ordinary(next) || uses_symbol(next) != symbol {
                        break;
                    }
                    units.next();
                }
            }
            let end = units.peek().map_or(text.len(), |&(offset, _)| offset);
            session.set_pending_props(if symbol { encoded.clone() } else { plain.clone() });
            type_text(session, &text[start..end])?;
        }
        Ok::<_, CmdError>(())
    })();
    session.set_pending_props(inherited);
    result?;
    sel_result(session)
}

pub(super) fn cover_page(session: &mut Session, args: &Value) -> CmdResult {
    let title = p::str(args, "title").unwrap_or("Document Title");
    let subtitle = p::str(args, "subtitle").unwrap_or("Document subtitle");
    let author = p::str(args, "author").unwrap_or(&session.author);
    if [title, subtitle, author].into_iter().try_fold(MAX_CONTENT_BYTES, |remaining, line| remaining.checked_sub(line.len())).is_none() {
        return Err(CmdError::Params("cover page text exceeds the size limit".into()));
    }
    let accent = Rgb(21, 96, 130);
    let color = Some(TextColor::explicit(accent));
    let default = CharProps::default();
    let title_props = CharProps { size: Some(44.), color, ..Default::default() };
    let author_props = CharProps { bold: Some(true), color, ..Default::default() };
    let mut headline = Paragraph::with_text(title, title_props).styled("Title");
    let underline = Border { style: BorderStyle::Single, color: Some(accent), metrics: From::from((2., 6.)) };
    headline.props.borders = Some(Borders { outer: [None, None, Some(underline), None], ..Default::default() });
    let mut date = format_date("MMMM d, yyyy");
    date.push(PAGE_BREAK);
    let blank = Paragraph::new;
    let cover = std::iter::repeat_with(blank)
        .take(8)
        .chain([headline, Paragraph::with_text(subtitle, default.clone()).styled("Subtitle")])
        .chain(std::iter::repeat_with(blank).take(14))
        .chain([Paragraph::with_text(author, author_props), Paragraph::with_text(&date, default)])
        .map(para_block);
    // The cover comes before the first body block, even if that block is a table.
    session.doc.body.splice(..0, cover);
    session.sel = Selection::caret(Pos::body(0, 0));
    sel_result(session)
}

#[cfg(test)]
mod checks;
