//! Word operations used by the shared window.
pub use crate::word::WordEditorExt;
pub use crate::word::charts::data::WordChartsDataExt;
pub use crate::word::charts::worksheet::WordChartsWorksheetExt;
pub use crate::word::document_tools::WordDocumentToolsExt;
pub use crate::word::equation::WordEquationExt;
pub use crate::word::exam_choices::WordExamChoicesExt;
pub use crate::word::input::WordInputExt;
#[cfg(feature = "test-support")]
pub use crate::word::input::WordInputTestExt;
pub use crate::word::menu::WordMenuExt;
pub use crate::word::page::WordPageExt;
pub use crate::word::printing::WordPrintingExt;
pub use crate::word::prompts::WordPromptsExt;
pub use crate::word::proofing::WordProofingExt;
pub use crate::word::style_dialog::WordStyleDialogExt;
pub use crate::word::table::WordTableExt;
