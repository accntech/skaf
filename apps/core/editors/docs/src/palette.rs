//! Search labels and commands for the Word editor's command palette.
use crate::actions::{Action, DocsPanel};

use crate::Command;

#[derive(Clone, Copy)]
pub enum CopyFormat {
    Markdown,
    Html,
    RichText,
    OpenDocumentText,
}

impl CopyFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Html => "html",
            Self::RichText => "rtf",
            Self::OpenDocumentText => "odt",
        }
    }
}

pub struct Entry {
    pub icon: &'static str,
    pub label: &'static str,
    pub aliases: &'static str,
    pub command: Command,
}

const fn entry(
    icon: &'static str,
    label: &'static str,
    aliases: &'static str,
    command: Command,
) -> Entry {
    Entry {
        icon,
        label,
        aliases,
        command,
    }
}

pub const ENTRIES: &[Entry] = &[
    entry(
        "bold",
        "Bold",
        "format text weight emphasis",
        Command::Word(Action::Run("format.bold")),
    ),
    entry(
        "search",
        "Find and replace",
        "replace all search text",
        Command::Word(Action::FindReplace),
    ),
    entry(
        "lock-keyhole",
        "Set password",
        "change protect opening password word docx encrypt security",
        Command::Word(Action::Protect),
    ),
    entry(
        "lock-open",
        "Remove password",
        "unprotect opening password word docx decrypt security",
        Command::Word(Action::RemovePassword),
    ),
    entry(
        "grid-2x2",
        "Insert shapes",
        "",
        Command::Word(Action::Panel(DocsPanel::Shapes)),
    ),
    entry(
        "table",
        "Insert table",
        "add table rows columns grid",
        Command::Word(Action::Panel(DocsPanel::Table)),
    ),
    entry(
        "chart-column",
        "Insert chart",
        "",
        Command::Word(Action::Panel(DocsPanel::Chart)),
    ),
    entry(
        "text-cursor-input",
        "Insert text box",
        "",
        Command::Word(Action::Panel(DocsPanel::TextBox)),
    ),
    entry(
        "type",
        "Watermark",
        "",
        Command::Word(Action::Panel(DocsPanel::Watermark)),
    ),
    entry(
        "paint-bucket",
        "Page Color",
        "",
        Command::Word(Action::Panel(DocsPanel::PageColor)),
    ),
    entry(
        "square",
        "Page Borders",
        "",
        Command::Word(Action::Panel(DocsPanel::PageBorders)),
    ),
    entry(
        "equation",
        "Insert equation",
        "add math formula fraction",
        Command::Word(Action::InsertEquation),
    ),
    entry(
        "equation",
        "Edit equation",
        "change math formula",
        Command::Word(Action::EditEquation),
    ),
    entry(
        "qr-code",
        "Insert QR code",
        "qrcode generate add",
        Command::Word(Action::InsertQrCode),
    ),
    entry(
        "qr-code",
        "Edit QR code",
        "qrcode change update",
        Command::Word(Action::EditQrCode),
    ),
    entry(
        "square-check",
        "Insert check box",
        "add checkbox checklist field",
        Command::Word(Action::InsertCheckBox),
    ),
    entry(
        "list",
        "Format answer choices",
        "exam test quiz multiple choice options tab align layout",
        Command::Word(Action::FormatExamChoices),
    ),
    entry(
        "drop-cap",
        "Drop Cap",
        "enlarge first letter dropped margin",
        Command::Word(Action::Panel(DocsPanel::DropCap)),
    ),
    entry(
        "combine",
        "Compare with Word document",
        "",
        Command::Compare { combine: false },
    ),
    entry(
        "combine",
        "Combine Word revisions",
        "",
        Command::Compare { combine: true },
    ),
    entry(
        "file-text",
        "Save Markdown copy",
        "",
        Command::Export(CopyFormat::Markdown),
    ),
    entry(
        "file-text",
        "Save HTML copy",
        "",
        Command::Export(CopyFormat::Html),
    ),
    entry(
        "file-text",
        "Save Rich Text copy",
        "",
        Command::Export(CopyFormat::RichText),
    ),
    entry(
        "file-text",
        "Save OpenDocument Text copy",
        "",
        Command::Export(CopyFormat::OpenDocumentText),
    ),
];
