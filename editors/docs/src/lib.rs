//! Skaf Docs support for Word documents.

/// Lowercase file extensions, including legacy and OpenDocument formats.
pub const EXTENSIONS: &[&str] = &[
    "doc", "docx", "docm", "dot", "dotx", "dotm", "odt", "ott", "rtf",
];

#[cfg(target_os = "macos")]
pub mod macos;

mod font_color;
mod indent;
mod lists;
pub mod live;
pub mod mail;
mod pdf;
mod picture;
mod replies;
mod storage;
mod strict;
mod table;
pub use storage::Storage;
pub use table::{
    border_segment as table_border_segment, border_segment_on_axis as table_border_segment_on_axis,
    draw::preview as table_stroke,
};
use wordcraft_engine::{CommandSpec, Registry};
pub use wordcraft_engine::{
    Selection, Session,
    cmd::{
        insert::{MAX_TABLE_ROWS, selection_is_one_line},
        objects::object_selection,
        para::selection_para,
        table::selected_cells,
        table_draw, table_mouse, table_resize,
    },
    doc, layout, render,
};

pub fn editor_session(document: doc::Document) -> Session {
    let mut session = Session::new(document);
    let mut commands = session.registry.all().to_vec();
    commands.push(CommandSpec::new(
        "format.fontColor",
        "Font Color",
        "Home › Font",
        font_color::font_color,
    ));
    commands.push(CommandSpec::new(
        "para.specialIndent",
        "Special indent",
        "Home › Paragraph",
        indent::special_indent,
    ));
    commands.push(CommandSpec::new(
        "list.use",
        "Continue Document List",
        "Home › Paragraph",
        lists::use_list,
    ));
    commands.push(CommandSpec::new(
        "list.defineStyle",
        "Define New List Style",
        "Home › Paragraph",
        lists::define_style,
    ));
    table::draw::install(&mut commands);
    table::erase::install(&mut commands);
    commands.extend(table::commands());
    commands.push(picture::order_command());
    commands.push(picture::correction_command());
    session.registry = Registry::new(commands).into();
    session
}
