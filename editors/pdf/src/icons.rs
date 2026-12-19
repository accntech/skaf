impl super::Tool {
    /// Symbol for the toolbar and panels, also used as the cursor key.
    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Select => "mouse-pointer-2",
            Self::Move => "move",
            Self::Pan => "hand",
            Self::Text => "type",
            Self::Pen => "pencil",
            Self::Highlight => "highlighter",
            Self::Underline => "underline",
            Self::Box => skaf_ui::RECTANGLE_TOOL,
            Self::Note => "sticky-note",
            Self::QrCode => "qr-code",
            Self::Sign => "signature",
            Self::EditText => "file-pen-line",
            Self::EditImage => "maximize-2",
        }
    }
}
