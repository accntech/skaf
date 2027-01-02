//! Inspect worksheets and edit literal cell values in Excel XML workbooks.

use formats::sheet::{self, Pick};

mod new;
pub use new::new_workbook;

mod editing;
mod gridcraft;
pub use editing::comments::{CellComment, CommentMessage};
pub use editing::session::{AutoFilterColumn, AutofillMode, AutofillValue, ClipboardComment, ExternalWorkbookLink, ValidationRule};
pub use editing::session::{AutoFilterRule, FilterComparison, FilterCondition, FilterDateGroup, FilterPeriod};
pub use editing::session::SheetVisibility;
pub use editing::session::ClipboardTable;
pub use editing::session::{TextQuerySource, WorksheetScenario};
pub use editing::session::MAX_RECORDED_MACRO_BYTES;
pub use editing::session::{DimensionChange, OutlineChange, WorksheetAxis};
pub use editing::session::{ChartData, ChartKind, ChartMarker, ChartSeries, WorksheetChart};
pub use editing::session::{DrawingMarker, DrawingObject};
pub use editing::session::PivotChartSource;
pub use editing::session::{CalculationMode, CalculationOptions};
pub use editing::session::CustomWorksheetView;
pub use editing::session::{PageMargins, PageOrientation, PageScale, PageSetup, PrintTitles};
pub use editing::session::{MAX_WORKSHEET_PICTURE_BYTES, PictureFormat, PictureLink, WorksheetBackground, WorksheetPicture};
pub use editing::session::{ShapePreset, WorksheetShape};
pub use editing::session::{EquationFace, EquationItem, EquationPathCommand, WorksheetEquation};
pub use editing::session::{SparklineKind, WorksheetSparkline};
pub use editing::session::{HeaderFooterPage, ManualPageBreaks, PageBreakChange, PrintHeaderFooter};
pub use editing::session::{CellEdit, CellHyperlink, CellInfo, CellState, HyperlinkDestination, MergeMode, NamedRange, SheetTable, WorkbookSession};
pub use editing::style::{
    BorderEdge, BorderStyle, CellAlignment, CellBorders, CellMerge, CellStyle,
    DEFAULT_COL_WIDTH_PX, DEFAULT_ROW_HEIGHT_PX, FontStyle, FormattedCell, HorizontalAlign,
    SheetLayout, TextOrientation, VerticalAlign,
};
pub use editing::{
    CellKind, CellValue, FormulaReference, FormulaReferenceKind, FormulaReferenceSyntax, GridCell,
    WorkbookEditor, formula_reference_spans, translate_formula,
};
pub use gridcraft::{FunctionHelp, function_library};
pub use editing::session::WorksheetNameLabels;
pub use editing::session::FormulaTraceDirection;
pub use editing::session::MacroSource;

const MAX_WORKBOOK_BYTES: usize = 256 << 20;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The workbook exceeds 256 MiB.")]
    TooLarge,
    #[error("Cannot read the workbook. {0}")]
    Read(String),
    #[error("No worksheet at index {0}.")]
    SheetIndex(usize),
    #[error("This format does not support native workbook editing.")]
    UnsupportedEdit,
    #[error("Cannot edit the workbook. {0}")]
    Edit(&'static str),
    #[error("{0} contains data or a comment. Move or clear it before merging.")]
    MergeBlocked(String),
    #[error(transparent)]
    Package(#[from] opc::Error),
}

#[derive(Debug)]
pub struct Workbook<'a> {
    bytes: &'a [u8],
    names: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Worksheet {
    pub name: String,
    /// Populated rows in source order. Interior column gaps are empty
    /// strings. Entirely blank rows are omitted.
    pub rows: Vec<Vec<String>>,
    /// Absolute zero-based position of each populated row.
    pub row_indices: Vec<u32>,
}

impl<'a> Workbook<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_WORKBOOK_BYTES {
            return Err(Error::TooLarge);
        }
        let names = sheet::sheet_names(bytes).map_err(Error::Read)?;
        Ok(Self { bytes, names })
    }

    pub fn sheet_names(&self) -> &[String] {
        &self.names
    }

    /// Load one worksheet by zero-based index, using cached formula values.
    pub fn read_sheet(&self, index: usize) -> Result<Worksheet, Error> {
        let name = self.names.get(index).ok_or(Error::SheetIndex(index))?;
        let (_, rows) =
            sheet::read_numbered_rows(self.bytes, Pick::Index(index)).map_err(Error::Read)?;
        let (row_indices, rows) = rows.into_iter().unzip();
        Ok(Worksheet {
            row_indices,
            name: name.clone(),
            rows,
        })
    }
}

#[cfg(test)]
mod tests;
