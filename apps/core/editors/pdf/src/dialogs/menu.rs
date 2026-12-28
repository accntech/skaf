use super::*;

pub(super) fn matching_tools(has_doc: bool, has_word: bool, query: &str) -> Vec<panels::Item> {
    let query = query.trim().to_lowercase();
    let mut commands = panels::commands(has_doc);
    if has_word {
        use word::DocsPanel;
        commands.retain(|(_, _, command)| !matches!(command, Command::Mode(Tool::QrCode)));
        if !has_doc {
            commands.push(("printer", "Print", Command::Ask(Form::Print)));
            commands.push(("focus", "Toggle focus mode", Command::ToggleFocusMode));
        }
        commands.extend([
            (
                "lock-keyhole",
                "Set password",
                Command::Word(word::Action::Protect),
            ),
            (
                "lock-open",
                "Remove password",
                Command::Word(word::Action::RemovePassword),
            ),
            (
                "grid-2x2",
                "Insert shapes",
                Command::Word(word::Action::Panel(DocsPanel::Shapes)),
            ),
            (
                "chart-column",
                "Insert chart",
                Command::Word(word::Action::Panel(DocsPanel::Chart)),
            ),
            (
                "text-cursor-input",
                "Insert text box",
                Command::Word(word::Action::Panel(DocsPanel::TextBox)),
            ),
            (
                "type",
                "Watermark",
                Command::Word(word::Action::Panel(DocsPanel::Watermark)),
            ),
            (
                "paint-bucket",
                "Page Color",
                Command::Word(word::Action::Panel(DocsPanel::PageColor)),
            ),
            (
                "square",
                "Page Borders",
                Command::Word(word::Action::Panel(DocsPanel::PageBorders)),
            ),
            (
                "equation",
                "Insert equation",
                Command::Word(word::Action::InsertEquation),
            ),
            (
                "equation",
                "Edit equation",
                Command::Word(word::Action::EditEquation),
            ),
            (
                "qr-code",
                "Insert QR code",
                Command::Word(word::Action::InsertQrCode),
            ),
            (
                "qr-code",
                "Edit QR code",
                Command::Word(word::Action::EditQrCode),
            ),
            (
                "square-check",
                "Insert check box",
                Command::Word(word::Action::InsertCheckBox),
            ),
            (
                "list",
                "Format answer choices",
                Command::Word(word::Action::FormatExamChoices),
            ),
            (
                "drop-cap",
                "Drop Cap",
                Command::Word(word::Action::Panel(DocsPanel::DropCap)),
            ),
        ]);
    }
    commands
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
                Command::Save(true) => "pdf",
                Command::Images => "convert export pdf png jpg jpeg tif tiff",
                Command::Text => "convert export pdf txt",
                Command::Compress => "reduce size optimize shrink",
                Command::TogglePanel(Panel::Studio) => "prepare form add edit detect fillable fields checkbox radio button signature comb",
                Command::Word(word::Action::InsertEquation) => "add math formula fraction",
                Command::Word(word::Action::EditEquation) => "change math formula",
                Command::Word(word::Action::InsertQrCode) => "qrcode generate add",
                Command::Word(word::Action::EditQrCode) => "qrcode change update",
                Command::Word(word::Action::InsertCheckBox) => "add checkbox checklist field",
                Command::Word(word::Action::FormatExamChoices) => "exam test quiz multiple choice options tab align layout",
                Command::Word(word::Action::Panel(word::DocsPanel::DropCap)) => {
                    "enlarge first letter dropped margin"
                }
                Command::TogglePanel(Panel::Properties) => "properties metadata author title",
                Command::Ask(Form::Protect) => "change protect pdf opening password encrypt security",
                Command::Word(word::Action::Protect) => {
                    "change protect opening password word docx encrypt security"
                }
                Command::Word(word::Action::RemovePassword) => {
                    "unprotect opening password word docx decrypt security"
                }
                Command::Unprotect => "remove protection unlock decrypt security",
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
