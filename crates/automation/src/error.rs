/// Why a tool call failed.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolError {
    /// No tool has this name.
    UnknownTool(String),
    /// The arguments don't match the tool's schema.
    InvalidArgs(String),
    /// The tool ran and failed (the message is for the agent to read).
    Failed(String),
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Failed(s) | Self::InvalidArgs(s) => s,
            Self::UnknownTool(name) => return write!(f, "unknown tool {name:?}"),
        };
        f.write_str(text)
    }
}
impl std::error::Error for ToolError {}
pub(crate) type Result<T> = std::result::Result<T, ToolError>;
pub(crate) fn failed(message: impl std::fmt::Display) -> ToolError {
    ToolError::Failed(format!("{message}"))
}
impl From<baya_pdf_engine::EditError> for ToolError {
    fn from(reason: baya_pdf_engine::EditError) -> Self {
        Self::Failed(reason.to_string())
    }
}
