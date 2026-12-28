//! Skaf Docs support for Word documents.

/// Lowercase file extensions, including legacy and OpenDocument formats.
pub const EXTENSIONS: &[&str] = &[
    "doc", "docx", "docm", "dot", "dotx", "dotm", "odt", "ott", "rtf",
];

#[cfg(target_os = "macos")]
pub mod macos;

mod background;
mod charts;
pub mod drawing;
mod drop_cap;
mod equation;
mod font_color;
mod indent;
mod lists;
pub mod live;
pub mod mail;
pub mod outline;
mod pdf;
mod picture;
pub mod picture_appearance;
pub mod placement;
pub mod print;
mod replies;
mod storage;
mod strict;
mod table;
pub mod watermark;
pub use charts::preview_chart_data;
pub use equation::{
    can_position_equation, equation_end, insert_equation, movable_equation, selected_equation,
};
pub use font_store::math::glyph_bounds;
pub use skaf_docs_engine::{
    CellRange, CmdError, PAPER_SIZES, Password, Selection, Session,
    cmd::{
        insert::{
            DropCapState, MAX_TABLE_ROWS, base64_encode, drop_cap_state, selected_qr_text,
            selection_is_one_line,
        },
        objects::object_selection,
        page::{
            MARGIN_PRESETS, MAX_COLUMN_GAP, MAX_COLUMNS, MAX_PAGE_SIDE, MIN_COLUMN_WIDTH,
            MIN_PAGE_SIDE, columns_preset, margins_fit, margins_preset_at, page_setup_range,
            section_index_of_focus, selection_sectionable,
        },
        para::selection_para,
        paste,
        review::{
            ChangeSummary, change_summary, comment_anchor_ranges, comment_list,
            comment_range_at_caret, discussion_root, inline_change_at, local_display_date,
            proofing,
        },
        table::selected_cells,
        table_draw, table_mouse, table_resize,
        tools::plain_autocorrect,
    },
    custom_dict::load_custom_dictionary,
    doc, layout, paper_name, parse_measure, qr_code, render,
};
use skaf_docs_engine::{CommandSpec, Registry};
pub use storage::{
    InvalidSaveExtension, SaveAsRequired, SaveReplacement, Storage, WordOpen, WordRepair,
};
pub use table::{
    border_segment as table_border_segment, border_segment_on_axis as table_border_segment_on_axis,
    draw::preview as table_stroke,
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
    charts::install(&mut commands);
    background::install(&mut commands);
    table::draw::install(&mut commands);
    table::erase::install(&mut commands);
    commands.extend(table::commands());
    commands.push(picture::order_command());
    commands.push(picture::correction_command());
    commands.push(drop_cap::move_command());
    commands.push(equation::move_command());
    drawing::install(&mut commands);
    placement::install(&mut commands);
    watermark::install(&mut commands);
    outline::install(&mut commands);
    picture_appearance::install(&mut commands);
    session.registry = Registry::new(commands).into();
    session
}
