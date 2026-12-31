use super::*;
use skaf_office_ui::{OfficeView, SheetTool};

fn query_matches(query: &str, label: &str, aliases: &str) -> bool {
    let terms = format!("{} {aliases}", label.to_lowercase());
    query.split_whitespace().all(|word| terms.contains(word))
}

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
        query_matches(&query, name, aliases)
    });
    if has_word {
        use skaf_docs_ui::palette::ENTRIES;
        commands.extend(
            ENTRIES
                .iter()
                .filter(|entry| query_matches(&query, entry.label, entry.aliases))
                .map(|entry| (entry.icon, entry.label, entry.command.clone().into())),
        );
    }
    commands
}

impl Editor {
    pub(super) fn active_sheet<'a>(&self, cx: &'a App) -> Option<&'a OfficeView> {
        let tab = self.office_tabs.get(&self.active_office()?)?;
        (tab.format == FileFormat::Sheets).then(|| tab.view.read(cx))
    }

    pub(super) fn editor_menu_items(&self, form: &Form, query: &str, cx: &App) -> Vec<panels::Item> {
        let mut items = menu_items(
            form,
            self.pdf_active().is_some(),
            self.word().is_some(),
            query,
        );
        if !matches!(form, Form::Commands) {
            return items;
        }
        if self.active_sheet(cx).is_none() {
            return items;
        }
        items.retain(|(_, _, command)| !matches!(command, Command::Mode(Tool::QrCode)));
        let query = query.trim().to_lowercase();
        if query_matches(&query, "Save a Copy", "save as workbook xlsx") {
            items.push(("save", "Save a Copy", Command::Save(true)));
        }
        let worksheet_items = SheetTool::PALETTE.iter().copied().filter_map(|tool| {
            let aliases = match tool {
                SheetTool::AutoSum => "auto sum formula add numbers totals",
                SheetTool::MergeCenter => "merge and center combine",
                SheetTool::Workbook => "workbook worksheets worksheet tabs named ranges navigator",
                _ => "",
            };
            let label = tool.label();
            query_matches(&query, label, aliases)
                .then(|| (tool.symbol(), label, Command::Sheet(tool)))
        });
        if query.is_empty() {
            items.extend(worksheet_items);
            items
        } else {
            worksheet_items.chain(items).collect()
        }
    }

    pub(super) fn menu_item_enabled(&self, command: &Command, cx: &App) -> bool {
        self.menu_item_unavailable_reason(command, cx).is_none()
    }

    pub(super) fn menu_item_unavailable_reason(
        &self,
        command: &Command,
        cx: &App,
    ) -> Option<SharedString> {
        let Command::Sheet(tool) = command else {
            return None;
        };
        let Some(sheet) = self.active_sheet(cx) else {
            return Some("Open a workbook to use this command.".into());
        };
        tool.unavailable_reason(sheet, cx).or_else(|| {
            (!tool.enabled(sheet, cx)).then(|| "Unavailable for the current selection.".into())
        })
    }

    pub(super) fn first_command_result(&self, query: &str, cx: &App) -> usize {
        self.editor_menu_items(&Form::Commands, query, cx)
            .iter()
            .position(|(_, _, command)| self.menu_item_enabled(command, cx))
            .unwrap_or(0)
    }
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
