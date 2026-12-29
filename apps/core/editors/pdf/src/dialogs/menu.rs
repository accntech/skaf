use super::*;

pub(super) fn matching_tools(has_doc: bool, has_word: bool, query: &str) -> Vec<panels::Item> {
    let query = query.trim().to_lowercase();
    let mut commands = panels::commands(has_doc);
    if has_word {
        commands.retain(|(_, _, command)| !matches!(command, Command::Mode(Tool::QrCode)));
        if !has_doc {
            commands.push(("printer", "Print", Command::Ask(Form::Print)));
            commands.push(("focus", "Toggle focus mode", Command::ToggleFocusMode));
        }
    }
    let matches = |label: &str, aliases: &str| {
        let terms = format!("{} {aliases}", label.to_lowercase());
        query.split_whitespace().all(|word| terms.contains(word))
    };
    commands.retain(|(_, name, command)| {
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
            Command::Save(true) => "pdf",
            Command::Images => "convert export pdf png jpg jpeg tif tiff",
            Command::Text => "convert export pdf txt",
            Command::Compress => "reduce size optimize shrink",
            Command::RecognizePage => "ocr scanned image searchable text",
            Command::ChooseSigningIdentity => {
                "certification certificate digital identity pkcs12 pfx"
            }
            Command::TogglePanel(Panel::Studio) => {
                "prepare form add edit detect fillable fields checkbox radio button signature comb"
            }
            Command::TogglePanel(Panel::Properties) => "properties metadata author title",
            Command::Ask(Form::Protect) => "change protect pdf opening password encrypt security",
            Command::Unprotect => "remove protection unlock decrypt security",
            Command::Ask(Form::Settings(SettingsSection::Appearance)) => {
                "theme customize colors dark light accent contrast"
            }
            Command::Search => "search in document",
            _ => "",
        };
        matches(name, aliases)
    });
    if has_word {
        use skaf_docs_ui::palette::ENTRIES;
        commands.extend(
            ENTRIES
                .iter()
                .filter(|entry| matches(entry.label, entry.aliases))
                .map(|entry| (entry.icon, entry.label, entry.command.clone().into())),
        );
    }
    commands
}

pub(super) fn menu_items(
    form: &Form,
    has_doc: bool,
    has_word: bool,
    query: &str,
) -> Vec<panels::Item> {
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
            ("wrench", "All tools", TogglePanel(Panel::Tools)),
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
        _ => matching_tools(has_doc, has_word, query),
    }
}
