//! Insert command registration and operations that bridge several editor features.

mod header_footer;
mod items;
mod links;
mod objects;
mod qr;

use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use document::{
    Block, Document, Paragraph, PartKind, Path, Pos, StoryRef, Table,
    para::{Float, InlineObject, PAGE_BREAK, ShapeKind, Wrap},
    para_block,
    props::{Align, Border, Borders, CharProps, Rgb, TabAlign, TabStop, TextColor},
};
use serde_json::{Value, json};

pub(crate) use self::{
    header_footer::saved_copy,
    links::bookmark_end_in_paragraph,
    objects::{image_ext, picture},
};
use self::{
    header_footer::{create_hf, edit_hf, header_footer, new_empty_headers, remove_page_hf, strip_headers},
    items::{cover_page, date_time, drop_cap, drop_cap_off, field, page_number, remove_page_number, symbol},
    links::{bookmark, delete_bookmark, link, link_targets},
    objects::{icon, shape, table, text_box},
};
use super::{canvas::check_member_replacement, delete_selection, sel_result, text::page_break, type_text, type_text_with_lang};
pub use items::{
    DropCapState, default_date_picture, default_time_picture, drop_cap_state, format_date, format_date_at, format_date_at_in, format_date_in,
    format_date_parts, format_date_parts_in,
};
pub use links::{bookmark_name_ok, bookmark_range, bookmark_span, selection_is_one_line};
pub use objects::{MAX_TABLE_ROWS, base64_decode, base64_encode};
pub use qr::selected_qr_text;

const PAGES: &str = "Insert › Pages";
const TABLES: &str = "Insert › Tables";
const ILLUSTRATIONS: &str = "Insert › Illustrations";
const LINKS: &str = "Insert › Links";
const TEXT: &str = "Insert › Text";
const QUICK_PARTS: &str = "Insert › Text › Quick Parts";
const PAGE_BANDS: &str = "Insert › Header & Footer";
const HEADER: &str = "Insert › Header & Footer › Header";
const FOOTER: &str = "Insert › Header & Footer › Footer";
const BAND_TOOLS: &str = "Header & Footer";
const BOOKMARK_PARAMS: &str = r#"{"name": string}"#;

/// The order here also controls the order of commands in the Insert catalog.
pub fn specs() -> Vec<CommandSpec> {
    pages_and_objects().into_iter().chain(links_and_bookmarks()).chain(page_bands()).chain(text_and_fields()).collect()
}

fn pages_and_objects() -> [CommandSpec; 10] {
    [
        CommandSpec::new("insert.pageBreak", "Start next page", PAGES, insert_page_break),
        CommandSpec::new("insert.blankPage", "Add blank page", PAGES, blank_page),
        CommandSpec::new("insert.coverPage", "Add cover page", PAGES, cover_page)
            .params(r#"Set any of the cover fields "title", "subtitle" and "author" with text."#),
        CommandSpec::new("insert.table", "Table", TABLES, table).params(r#"Give the row count in "rows" and column count in "cols". Optionally name the table "style"."#),
        CommandSpec::new("insert.picture", "Add image", ILLUSTRATIONS, picture)
            .params(r#"Use an image "path" or base64 "data". Optional "width" is in points and "alt" supplies the image description."#),
        CommandSpec::new("insert.qrCode", "Insert QR code", ILLUSTRATIONS, qr::insert)
            .params(r#"Supply the QR payload as "text". Optional "width" is in points."#),
        CommandSpec::new("qrCode.edit", "Edit QR code", "Picture Format", qr::edit)
            .params(r#"Supply the new QR payload as "text"."#)
            .when(qr::edit_disabled),
        CommandSpec::new("insert.icon", "Add icon", ILLUSTRATIONS, icon)
            .params(r#"{"id"?: string (leave blank to browse available items), "color"?: "RRGGBB", "size"?: pt, "query"?: string, "category"?: string}"#),
        CommandSpec::new("insert.shape", "Draw a shape", ILLUSTRATIONS, shape)
            .params(r#"{"kind": "rectangle|roundedRectangle|ellipse|triangle|diamond|line|arrow|star|heart|straightConnector|elbowConnector|curvedConnector", "width"?: pt, "height"?: pt, "fill"?: "RRGGBB", "stroke"?: "RRGGBB", "arrow"?: "none"|"start"|"end"|"both" (use on a line or connector. Run shape.connect to attach endpoints)}"#),
        CommandSpec::new("insert.textBox", "Add text box", TEXT, text_box)
            .params(r#"Optionally provide the box "text" and its "width" and "height" in points."#)
            .when(text_box_disabled),
    ]
}

fn links_and_bookmarks() -> [CommandSpec; 5] {
    [
        CommandSpec::new("insert.link", "Add hyperlink", LINKS, link).key("Mod+K").params(
            r#"{"url": string} | {"bookmark": name} | {"heading": block (look up a destination with link.targets)} | {"top": true}, "text"?: string (jump to a heading, bookmark or the start of this document); Look for "warning" if the selection overrides the supplied link text."#,
        ),
        CommandSpec::new("link.targets", "Link", LINKS, link_targets).pure(),
        CommandSpec::new("insert.removeLink", "Remove Hyperlink", LINKS, remove_link),
        CommandSpec::new("insert.bookmark", "Mark a location", LINKS, bookmark).params(BOOKMARK_PARAMS).key("Mod+Shift+F5"),
        CommandSpec::new("insert.deleteBookmark", "Delete Bookmark", LINKS, delete_bookmark).params(BOOKMARK_PARAMS),
    ]
}

fn page_bands() -> [CommandSpec; 12] {
    [
        CommandSpec::new("insert.header", "Insert header", PAGE_BANDS, insert_band::<true>)
            .params(r#"Supply header "text" or select a "preset" of blank, blankThree or title. Both fields are optional."#),
        CommandSpec::new("insert.footer", "Insert footer", PAGE_BANDS, insert_band::<false>)
            .params(r#"Supply footer "text" or select a "preset" of blank, blankThree or pageNumber. Both fields are optional."#),
        CommandSpec::new("insert.pageNumber", "Insert page number", PAGE_BANDS, page_number)
            .params(r#"Optional "position" accepts top, bottom or current. For "align" choose left, center or right. Choose a "format" of plain, dashed, page, 1 of n or x of y, or supply a "template" containing {page} and {total}."#),
        CommandSpec::new("insert.removePageNumber", "Remove page numbers", PAGE_BANDS, remove_page_number)
            .params(r#"{"page"?: number (0-based: remove page numbers from this section and page variant)}"#),
        // Opening an existing story is navigation. Creating one must go
        // through a mutating command so protection and undo still apply.
        CommandSpec::new("insert.editHeader", "Open header", HEADER, open_band::<true>)
            .params(r#"{"page"?: number (number pages from 0. Open the visible header or add one if missing)}"#)
            .pure(),
        CommandSpec::new("insert.editFooter", "Open footer", FOOTER, open_band::<false>)
            .params(r#"{"page"?: number (number pages from 0. Open the visible footer or add one if missing)}"#)
            .pure(),
        CommandSpec::new("insert.createHeader", "Header", PAGE_BANDS, ensure_band::<true>).params(
            r#"{"page"?: number (count sections from 0. Omit this to target the insertion point)} — start editing this page’s header and create it if needed"#,
        ),
        CommandSpec::new("insert.createFooter", "Footer", PAGE_BANDS, ensure_band::<false>).params(
            r#"{"page"?: number (count sections from 0. Omit this to target the insertion point)} — start editing this page’s footer and create it if needed"#,
        ),
        CommandSpec::new("insert.closeHeader", "Return to document body", BAND_TOOLS, close_bands).pure(),
        CommandSpec::new("insert.removeEmptyHeaders", "Close Header and Footer", BAND_TOOLS, prune_bands),
        CommandSpec::new("insert.removeHeader", "Clear header", HEADER, remove_header)
            .params(r#"{"page"?: number (0-based: remove only this section and page variant)}"#),
        CommandSpec::new("insert.removeFooter", "Clear footer", FOOTER, remove_footer)
            .params(r#"{"page"?: number (0-based: remove only this section and page variant)}"#),
    ]
}

fn text_and_fields() -> [CommandSpec; 9] {
    [
        CommandSpec::new("insert.dateTime", "Insert date or time", TEXT, date_time)
            .params(r#"Optional date settings include a "format" such as M/d/yyyy, an "update" flag and a "language" of en-US or pt-BR."#),
        CommandSpec::new("insert.symbol", "Insert a symbol", "Insert › Symbols", symbol)
            .params(r#"{"char": string, "font"?: family (choose the typeface used to draw the symbol)}"#),
        CommandSpec::new("insert.field", "Add dynamic field", QUICK_PARTS, field).key("Mod+F9").params(r#"Put the field instruction in "instr". Supply a string in "result" for the initial display."#),
        CommandSpec::new("insert.dateField", "Insert Date Field", QUICK_PARTS, |session, _| field(session, &json!({"instr": "DATE"})))
            .key(super::mac_or("Ctrl+Shift+D", "Alt+Shift+D")),
        CommandSpec::new("insert.timeField", "Insert Time Field", QUICK_PARTS, |session, _| field(session, &json!({"instr": "TIME"})))
            .key(super::mac_or("Ctrl+Shift+T", "Alt+Shift+T")),
        CommandSpec::new("insert.pageField", "Insert Page Field", QUICK_PARTS, |session, _| field(session, &json!({"instr": "PAGE"})))
            .key(super::mac_or("Ctrl+Shift+P", "Alt+Shift+P")),
        CommandSpec::new("insert.dropCap", "Enlarge first letter", TEXT, drop_cap)
            .params(r#"{"position"?: "none"|"dropped"|"margin" (uses dropped unless specified), "lines"?: 1..10 (use 3 lines by default or 0 to remove), "distance"?: pt from the text (accepts 0 through 1584. Starts at zero), "font"?: family (inherit the typeface of the surrounding text when absent), "keep"?: bool (preserve existing drop cap settings for each paragraph except for the font, distance or line count specified here)}"#)
            .when(drop_cap_off),
        CommandSpec::new("insert.horizontalLine", "Add horizontal rule", "Home › Paragraph › Borders", horizontal_line),
        CommandSpec::new("insert.textFromFile", "Import text from file", "Insert › Text › Object", text_from_file).params(r#"{"path": string}"#),
    ]
}

fn insert_page_break(session: &mut Session, _: &Value) -> CmdResult {
    check_member_replacement(session)?;
    page_break(session)
}

fn blank_page(session: &mut Session, _: &Value) -> CmdResult {
    check_member_replacement(session)?;
    let (start, end) = session.sel.ordered_refs();
    // Breaks go before a selected drawing without replacing it.
    let end = if super::objects::selected_marker(session).is_some() { start } else { end };
    let doc = &session.doc;
    let left = doc.para_at(start).and_then(|p| p.text.get(..start.off)).filter(|text| !text.is_empty()).or_else(|| {
        let path = doc.prev_para(start.story, &start.path)?;
        Some(doc.para(start.story, &path)?.text.as_str())
    });
    let right = doc.para_at(end).and_then(|p| p.text.get(end.off..)).filter(|text| !text.is_empty()).or_else(|| {
        let path = doc.next_para(end.story, &end.path)?;
        Some(doc.para(end.story, &path)?.text.as_str())
    });
    // A document edge or an existing page break already bounds one side of the blank page.
    if left.is_some_and(|text| !text.ends_with(PAGE_BREAK)) && right.is_some_and(|text| !text.starts_with(PAGE_BREAK)) {
        page_break(session)?;
    }
    page_break(session)
}

fn text_box_disabled(session: &Session) -> Option<&'static str> {
    let StoryRef(Some(id)) = session.sel.drag.end.story else { return None };
    let part = session.doc.parts.get(&id)?;
    (part.kind == PartKind::TextBox).then_some("Insert the new text box outside the current one.")
}

fn remove_link(session: &mut Session, _: &Value) -> CmdResult {
    super::format::apply(session, &|props| {
        props.link = None;
        links::clear_link_details(props);
        if props.style.as_deref() == Some("Hyperlink") {
            props.style = None;
        }
    })
}

fn insert_band<const IS_HEADER: bool>(session: &mut Session, args: &Value) -> CmdResult {
    header_footer(session, args, IS_HEADER)
}

fn open_band<const IS_HEADER: bool>(session: &mut Session, args: &Value) -> CmdResult {
    edit_hf(session, args, IS_HEADER)
}

fn ensure_band<const IS_HEADER: bool>(session: &mut Session, args: &Value) -> CmdResult {
    create_hf(session, args, IS_HEADER)
}

enum BodyReturn {
    Saved(Selection),
    Start,
}

impl BodyReturn {
    fn take(session: &mut Session) -> Self {
        session.header_footer.position.take_return().map_or(Self::Start, Self::Saved)
    }

    fn selection(self, doc: &Document) -> Selection {
        match self {
            Self::Saved(selection) => selection,
            Self::Start => Selection::caret(doc.start_of(StoryRef::Body)),
        }
    }
}

fn close_bands(session: &mut Session, _: &Value) -> CmdResult {
    let saved = BodyReturn::take(session);
    let target = if session.in_header_footer() { saved } else { BodyReturn::Start };
    session.header_footer.position.set_section(None);
    if !new_empty_headers(session).is_empty() {
        // Discarding a provisional story has its own undo step. Protected
        // documents still let the user leave the story if removal fails.
        let _ = session.run("insert.removeEmptyHeaders", &json!({}));
    }
    session.sel = target.selection(&session.doc);
    sel_result(session)
}

fn prune_bands(session: &mut Session, _: &Value) -> CmdResult {
    let empty = new_empty_headers(session);
    if strip_headers(&mut session.doc, &empty) {
        session.touch();
    }
    sel_result(session)
}

fn remove_header(session: &mut Session, args: &Value) -> CmdResult {
    if !remove_page_hf(session, args, true)? {
        let doc = &mut session.doc;
        doc.last_section.headers = Default::default();
        let body = StoryRef::Body;
        for path in doc.para_paths(body) {
            let has_section = doc.para(body, &path).is_some_and(|para| para.section.is_some());
            if !has_section {
                continue;
            }
            if let Some(section) = doc.para_mut(body, &path).ok().and_then(|para| para.section.as_mut()) {
                section.headers = Default::default();
            }
        }
    }
    sel_result(session)
}

fn remove_footer(session: &mut Session, args: &Value) -> CmdResult {
    if !remove_page_hf(session, args, false)? {
        session.doc.last_section.footers = Default::default();
    }
    sel_result(session)
}

fn horizontal_line(session: &mut Session, _: &Value) -> CmdResult {
    super::para::fmt(session, &|props| {
        let bottom = Border::single(1.5);
        props.borders = Some(Borders { outer: [None, None, Some(bottom), None], ..Default::default() });
    })
}

fn text_from_file(session: &mut Session, args: &Value) -> CmdResult {
    let name = p::req_str(args, "path")?;
    let source = crate::io::open_path(std::path::Path::new(name)).map_err(CmdError::Failed)?;
    // Adopt resource IDs, including list definitions and styles. The
    // temporary origin distinguishes any radio forms from open documents.
    let mut content = session.doc.adopt(source);
    content.record_radio_origin(0);
    session.remap_pasted_radio_forms(&mut content)?;
    super::paste::unlink_sections(&mut content.blocks);
    let start = delete_selection(session)?;
    let finish = session.doc.insert_fragment(&start, &content)?;
    session.sel = Selection::caret(finish);
    sel_result(session)
}

#[cfg(test)]
mod tests;
