use super::*;

pub(super) fn matching_tools(has_doc: bool, query: &str) -> Vec<panels::Item> {
    let query = query.trim().to_lowercase();
    panels::commands(has_doc)
        .into_iter()
        .filter(|(_, name, command)| {
            let aliases = match command {
                Command::New(FileFormat::Docs) => "docs word docx",
                Command::New(FileFormat::Sheets) => "sheets excel spreadsheet workbook xlsx",
                Command::New(FileFormat::Slides) => "slides powerpoint presentation pptx",
                Command::Pick(Pick::Combine) => "merge join append",
                Command::Grid => "reorder rearrange move sort pages thumbnails",
                Command::ToggleLeft => "thumbnails bookmarks sidebar",
                Command::Mode(Tool::Highlight) => "marker highlighter",
                Command::Mode(Tool::Pen) => "pen pencil ink freehand",
                Command::Mode(Tool::Text) => "type insert new add text",
                Command::Mode(Tool::EditText) => "change existing text font formatting",
                Command::Mode(Tool::EditImage) => {
                    "move or resize image edit existing images reposition picture photo vector"
                }
                Command::Mode(Tool::QrCode) => {
                    "qrcode generate add edit update place insert link url png"
                }
                Command::Pick(Pick::Image) => "place insert picture photo",
                Command::Save(true) => "pdf image png jpg jpeg tif tiff",
                Command::Images => "png jpg jpeg tif tiff",
                Command::Text => "txt",
                Command::Compress => "reduce size optimize shrink",
                Command::TogglePanel(Panel::Studio) => "prepare form add edit detect fillable fields checkbox radio button signature comb",
                Command::TogglePanel(Panel::Properties) => "properties metadata author title",
                Command::Ask(Form::Protect) => "password encrypt security",
                Command::Unprotect => "remove password unlock decrypt security",
                Command::Ask(Form::Settings(SettingsSection::Appearance)) => {
                    "theme customize colors dark light accent contrast"
                }
                Command::Search => "search in document",
                _ => "",
            };
            let terms = format!("{} {aliases}", name.to_lowercase());
            query.split_whitespace().all(|word| terms.contains(word))
        })
        .collect()
}

pub(super) fn menu_items(form: &Form, has_doc: bool, query: &str) -> Vec<panels::Item> {
    use Command::*;
    use panels::tool_item;
    match form {
        Form::NewFile => panels::new_files().into(),
        Form::CompactTools => vec![
            tool_item(Tool::Select, "Select"),
            tool_item(Tool::Pan, "Pan"),
            ("printer", "Print", Ask(Form::Print)),
            tool_item(Tool::Move, "Move components  G"),
            tool_item(Tool::Text, "Add text"),
            tool_item(Tool::Highlight, "Highlight"),
            tool_item(Tool::Underline, "Underline"),
            tool_item(Tool::Pen, "Draw"),
            tool_item(Tool::Box, review::RECTANGLE_TOOLTIP),
            tool_item(Tool::Note, "Add note"),
            tool_item(Tool::Sign, "Draw signature"),
            tool_item(Tool::EditText, "Edit existing text"),
            panels::add_image_tool(),
            panels::qr_tool(),
            panels::artwork_tool(),
            panels::studio_tool(),
            ("layout-grid", "Organize pages", Grid),
            ("undo-2", "Undo", Undo),
            ("redo-2", "Redo", Redo),
            ("message-square", "Comments", TogglePanel(Panel::Comments)),
            ("panel-right", "All tools", TogglePanel(Panel::Tools)),
        ],
        Form::PageView => vec![
            ("scan", "Fit page", Fit),
            ("move-horizontal", "Fit width", Width),
            ("minus", "Zoom out", Zoom(1. / 1.2)),
            ("plus", "Zoom in", Zoom(1.2)),
            ("zoom-in", "Actual size", Actual),
            ("percent", "Set zoom…", Ask(Form::Zoom)),
            ("list-ordered", "Continuous scrolling", ToggleContinuous),
            ("focus", "Focus mode", ToggleFocusMode),
        ],
        Form::More => vec![
            tool_item(Tool::Underline, "Underline    U"),
            tool_item(Tool::Box, review::RECTANGLE_TOOLTIP),
            tool_item(Tool::Sign, "Draw signature    S"),
            tool_item(Tool::EditText, "Edit existing text"),
            panels::add_image_tool(),
            panels::qr_tool(),
            panels::artwork_tool(),
            panels::studio_tool(),
            ("layout-grid", "Organize pages", Grid),
            ("printer", "Print", Ask(Form::Print)),
        ],
        _ => matching_tools(has_doc, query),
    }
}
