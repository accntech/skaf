//! Worksheet commands exposed by the All tools inspector.

use std::ops::RangeInclusive;

use desktop_shell::controls::{property_section, section_list};
use gpui::{prelude::*, *};
use skaf_sheets_engine::{ChartKind, OutlineChange, WorkbookSession, WorksheetAxis};
use ui::{Colors, action_button, col, icon};

use super::document_properties::Category;
use super::drawing_tools::DrawingTool;
use super::formula_tools::{FormulaTraceDirection, FunctionCategory};
use super::{OfficeView, SheetTool};
use crate::document::{Edits, GRID_COLUMNS, GRID_ROWS, Target};

#[derive(Clone, Copy)]
enum Action {
    Tool(SheetTool),
    AddSheet,
    InsertTable,
    PivotTable,
    RecommendedPivotTables,
    InsertLink,
    InsertPicture,
    PasteScreenshot,
    Drawing(DrawingTool),
    InsertEquation,
    InsertSymbol,
    PivotChart,
    Sparklines,
    TableSlicer,
    TableTimeline,
    Chart(Option<ChartKind>),
    HeaderFooter,
    PageSetup,
    SetPrintArea,
    ClearPrintArea,
    PrintTitles,
    InsertPageBreak,
    RemovePageBreak,
    ResetPageBreaks,
    PrintPreview,
    PageBreakPreview,
    Ruler,
    CustomViews,
    Background,
    ClearBackground,
    RenameSheet,
    MoveOrCopySheet,
    DocumentProperties,
    CalculationOptions,
    ErrorChecking,
    CalculateNow,
    CalculateSheet,
    Functions(FunctionCategory),
    ShowFormulas,
    NameManager,
    DefineName,
    NamesFromSelection,
    UseInFormula,
    WatchWindow,
    TraceFormula(FormulaTraceDirection),
    ClearTrace,
    SortAscending,
    SortDescending,
    Sort,
    Filter,
    FilterColumn,
    AdvancedFilter,
    ClearAdvancedFilter,
    ClearFilter,
    ReapplyFilter,
    FlashFill,
    TextToColumns,
    RemoveDuplicates,
    DataValidation,
    Consolidate,
    WorkbookLinks,
    TextImport,
    TextQuery,
    QueriesAndConnections,
    QueryProperties,
    RefreshQueries,
    GoalSeek,
    ScenarioManager,
    Outline(OutlineChange),
    Subtotal,
    Note,
    NewComment,
    ShowComment,
    ShowAllComments,
    PreviousComment,
    NextComment,
    DeleteComment,
    ProtectSheet,
    ProtectWorkbook,
    ReadOnlyRecommended,
    FormulaBar,
    Headings,
    ResetZoom,
    ZoomToSelection,
    SwitchWorkbooks,
    ViewMacros,
    RecordMacro,
    RelativeMacroReferences,
    FreezePanes,
    FreezeTopRow,
    FreezeFirstColumn,
    UnfreezePanes,
}

use self::Action::*;

struct Group {
    id: &'static str,
    title: &'static str,
    symbol: &'static str,
    hue: u32,
    actions: &'static [Action],
    subgroups: &'static [Group],
}

const GROUPS: &[Group] = &[
    Group {
        id: "sheets-tools-navigate",
        title: "Navigate",
        symbol: "folder-open",
        hue: 0x8654de,
        actions: &[Tool(SheetTool::Find), Tool(SheetTool::Address)],
        subgroups: &[],
    },
    Group {
        id: "sheets-tools-edit",
        title: "Edit cells",
        symbol: "pencil",
        hue: 0x2a66dd,
        actions: &[
            Tool(SheetTool::Copy),
            Tool(SheetTool::Paste),
            Tool(SheetTool::Clear),
            Tool(SheetTool::FillDown),
            Tool(SheetTool::FillRight),
            Tool(SheetTool::FormatPainter),
        ],
        subgroups: &[MERGE],
    },
    Group {
        id: "sheets-tools-insert",
        title: "Insert",
        symbol: "plus",
        hue: 0x8654de,
        actions: &[
            InsertTable,
            PivotTable,
            RecommendedPivotTables,
            InsertLink,
            InsertPicture,
            TableSlicer,
            TableTimeline,
            AddSheet,
            NewComment,
            HeaderFooter,
        ],
        subgroups: &[CHARTS, DRAWINGS],
    },
    Group {
        id: "sheets-tools-page-layout",
        title: "Page Layout",
        symbol: "fit-page",
        hue: 0x078666,
        actions: &[
            PageSetup,
            SetPrintArea,
            ClearPrintArea,
            PrintTitles,
            PrintPreview,
            Background,
            ClearBackground,
        ],
        subgroups: &[PAGE_BREAKS],
    },
    Group {
        id: "sheets-tools-formulas",
        title: "Formulas",
        symbol: "equation",
        hue: 0x2a66dd,
        actions: &[
            Tool(SheetTool::AutoSum),
            Tool(SheetTool::Functions),
            Tool(SheetTool::Audit),
            NameManager,
            DefineName,
            NamesFromSelection,
            UseInFormula,
            ShowFormulas,
            WatchWindow,
            TraceFormula(FormulaTraceDirection::Precedents),
            TraceFormula(FormulaTraceDirection::Dependents),
            ClearTrace,
            CalculationOptions,
            ErrorChecking,
            CalculateNow,
            CalculateSheet,
        ],
        subgroups: &[FUNCTION_CATEGORIES],
    },
    Group {
        id: "sheets-tools-data",
        title: "Data",
        symbol: "database",
        hue: 0x078666,
        actions: &[
            TextImport,
            TextQuery,
            QueriesAndConnections,
            QueryProperties,
            RefreshQueries,
            WorkbookLinks,
            GoalSeek,
            ScenarioManager,
        ],
        subgroups: &[SORT_FILTER, DATA_TOOLS, OUTLINE],
    },
    Group {
        id: "sheets-tools-review",
        title: "Review",
        symbol: "message-square",
        hue: 0xa65c22,
        actions: &[
            Note,
            NewComment,
            ShowComment,
            ShowAllComments,
            PreviousComment,
            NextComment,
            DeleteComment,
        ],
        subgroups: &[],
    },
    Group {
        id: "sheets-tools-document",
        title: "Document",
        symbol: "file-text",
        hue: 0x546474,
        actions: &[
            Tool(SheetTool::Workbook),
            AddSheet,
            RenameSheet,
            MoveOrCopySheet,
            DocumentProperties,
        ],
        subgroups: &[WORKBOOK_VIEWS, SHEET_DISPLAY, ZOOM, PANES, MACROS],
    },
    Group {
        id: "sheets-tools-security",
        title: "Security",
        symbol: "lock",
        hue: 0x546474,
        actions: &[ProtectSheet, ProtectWorkbook, ReadOnlyRecommended],
        subgroups: &[],
    },
];

pub(super) fn collapsed_catalog_groups() -> impl Iterator<Item = &'static str> {
    GROUPS[1..].iter().map(|group| group.id)
}

const CHARTS: Group = Group {
    id: "sheets-tools-charts",
    title: "Charts",
    symbol: "chart-column",
    hue: 0x8654de,
    actions: &[
        Chart(None),
        Chart(Some(ChartKind::Column)),
        Chart(Some(ChartKind::Bar)),
        Chart(Some(ChartKind::Line)),
        Chart(Some(ChartKind::Area)),
        Chart(Some(ChartKind::Pie)),
        Chart(Some(ChartKind::Doughnut)),
        Chart(Some(ChartKind::Scatter)),
        PivotChart,
        Sparklines,
    ],
    subgroups: &[],
};

const DRAWINGS: Group = Group {
    id: "sheets-tools-drawings",
    title: "Drawings and text",
    symbol: "image",
    hue: 0x8654de,
    actions: &[
        Drawing(DrawingTool::Shapes),
        Drawing(DrawingTool::Icons),
        Drawing(DrawingTool::TextBox),
        Drawing(DrawingTool::WordArt),
        PasteScreenshot,
        InsertEquation,
        InsertSymbol,
    ],
    subgroups: &[],
};

const PAGE_BREAKS: Group = Group {
    id: "sheets-tools-page-breaks",
    title: "Page Breaks",
    symbol: "page-borders",
    hue: 0x078666,
    actions: &[InsertPageBreak, RemovePageBreak, ResetPageBreaks],
    subgroups: &[],
};

const WORKBOOK_VIEWS: Group = Group {
    id: "sheets-tools-workbook-views",
    title: "Workbook views",
    symbol: "eye",
    hue: 0x546474,
    actions: &[PageBreakPreview, CustomViews],
    subgroups: &[],
};

const SHEET_DISPLAY: Group = Group {
    id: "sheets-tools-sheet-display",
    title: "Sheet display",
    symbol: "table-minimalistic",
    hue: 0x546474,
    actions: &[Ruler, Tool(SheetTool::Gridlines), FormulaBar, Headings],
    subgroups: &[],
};

const ZOOM: Group = Group {
    id: "sheets-tools-zoom",
    title: "Zoom",
    symbol: "search",
    hue: 0x546474,
    actions: &[Tool(SheetTool::Zoom), ResetZoom, ZoomToSelection],
    subgroups: &[],
};

const PANES: Group = Group {
    id: "sheets-tools-panes",
    title: "Windows and panes",
    symbol: "layout-grid",
    hue: 0x546474,
    actions: &[
        SwitchWorkbooks,
        FreezePanes,
        FreezeTopRow,
        FreezeFirstColumn,
        UnfreezePanes,
    ],
    subgroups: &[],
};

const MACROS: Group = Group {
    id: "sheets-tools-macros",
    title: "Macros",
    symbol: "file-text",
    hue: 0x546474,
    actions: &[ViewMacros, RecordMacro, RelativeMacroReferences],
    subgroups: &[],
};

const FUNCTION_CATEGORIES: Group = Group {
    id: "sheets-tools-function-categories",
    title: "Function categories",
    symbol: "equation",
    hue: 0x2a66dd,
    actions: &[
        Functions(FunctionCategory::Recent),
        Functions(FunctionCategory::Financial),
        Functions(FunctionCategory::Logical),
        Functions(FunctionCategory::Text),
        Functions(FunctionCategory::DateTime),
        Functions(FunctionCategory::LookupReference),
        Functions(FunctionCategory::MathTrig),
        Functions(FunctionCategory::More),
    ],
    subgroups: &[],
};

const MERGE: Group = Group {
    id: "sheets-tools-merge",
    title: "Merge cells",
    symbol: "sheet-merge-cells",
    hue: 0x2a66dd,
    actions: &[
        Tool(SheetTool::MergeCenter),
        Tool(SheetTool::MergeAcross),
        Tool(SheetTool::MergeCells),
        Tool(SheetTool::UnmergeCells),
        Tool(SheetTool::CenterAcrossSelection),
    ],
    subgroups: &[],
};

const SORT_FILTER: Group = Group {
    id: "sheets-tools-sort-filter",
    title: "Sort and filter",
    symbol: "funnel",
    hue: 0x078666,
    actions: &[
        SortAscending,
        SortDescending,
        Sort,
        Filter,
        FilterColumn,
        ClearFilter,
        ReapplyFilter,
        AdvancedFilter,
        ClearAdvancedFilter,
    ],
    subgroups: &[],
};

const DATA_TOOLS: Group = Group {
    id: "sheets-tools-data-operations",
    title: "Data tools",
    symbol: "database",
    hue: 0x078666,
    actions: &[
        TextToColumns,
        FlashFill,
        RemoveDuplicates,
        DataValidation,
        Consolidate,
    ],
    subgroups: &[],
};

const OUTLINE: Group = Group {
    id: "sheets-tools-outline",
    title: "Outline",
    symbol: "outline-group",
    hue: 0x078666,
    actions: &[
        Outline(OutlineChange::Group),
        Outline(OutlineChange::Ungroup),
        Subtotal,
        Outline(OutlineChange::ShowDetail),
        Outline(OutlineChange::HideDetail),
    ],
    subgroups: &[],
};

const OTHER: Group = Group {
    id: "sheets-tools-other",
    title: "Other tools",
    symbol: "layout-grid",
    hue: 0x546474,
    actions: &[Tool(SheetTool::Focus), Tool(SheetTool::Save)],
    subgroups: &[],
};

impl Action {
    fn label_and_icon(self, view: &OfficeView) -> (&'static str, &'static str) {
        match self {
            Tool(tool) => (tool.label(), tool.symbol()),
            AddSheet => ("Insert Sheet", "file-plus"),
            InsertTable => ("Table…", "table"),
            PivotTable => ("PivotTable…", "table-minimalistic"),
            RecommendedPivotTables => ("Recommended PivotTables…", "star"),
            InsertLink => ("Link…", "link-2"),
            InsertPicture => ("Pictures…", "image"),
            PasteScreenshot => ("Screenshot from Clipboard", "image"),
            Drawing(tool) => (tool.title(), tool.symbol()),
            InsertEquation => ("Equation…", "equation"),
            InsertSymbol => ("Symbol…", "asterisk"),
            PivotChart => ("PivotChart…", "chart-column"),
            Sparklines => ("Sparklines…", "chart-column"),
            TableSlicer => ("Table Slicer…", "funnel"),
            TableTimeline => ("Table Timeline…", "calendar"),
            Chart(None) => ("Recommended Charts…", "chart-column"),
            Chart(Some(kind)) => (kind.label(), "chart-column"),
            HeaderFooter => ("Header & Footer…", "file-text"),
            PageSetup => ("Page Setup…", "settings-2"),
            SetPrintArea => ("Set Print Area", "page-borders"),
            ClearPrintArea => ("Clear Print Area", "eraser"),
            PrintTitles => ("Print Titles…", "printer"),
            InsertPageBreak => ("Insert Page Break", "plus"),
            RemovePageBreak => ("Remove Page Break", "minus"),
            ResetPageBreaks => ("Reset All Page Breaks", "rotate-ccw"),
            PrintPreview => ("Print Preview…", "eye"),
            PageBreakPreview => ("Page Break Preview…", "page-borders"),
            Ruler => ("Ruler…", "columns-3"),
            CustomViews => ("Custom Views…", "layout-grid"),
            Background => ("Background…", "image"),
            ClearBackground => ("Clear Background", "eraser"),
            RenameSheet => ("Rename Sheet", "file-pen-line"),
            MoveOrCopySheet => ("Move or Copy Sheet…", "files"),
            DocumentProperties => ("Document Properties", "info"),
            CalculationOptions => ("Calculation Options", "settings-2"),
            ErrorChecking => ("Error Checking", "list-checks"),
            CalculateNow => ("Calculate Now", "sum"),
            CalculateSheet => ("Calculate Sheet", "sheet"),
            Functions(category) => (category.label(), category.symbol()),
            ShowFormulas => ("Show Formulas", "equation"),
            NameManager => ("Name Manager", "list"),
            DefineName => ("Define Name…", "bookmark-plus"),
            NamesFromSelection => ("Create from Selection…", "list-checks"),
            UseInFormula => ("Use in Formula…", "bookmark"),
            WatchWindow => ("Watch Window…", "eye"),
            TraceFormula(FormulaTraceDirection::Precedents) => ("Trace Precedents", "arrow-up"),
            TraceFormula(FormulaTraceDirection::Dependents) => ("Trace Dependents", "arrow-down"),
            ClearTrace => ("Remove Arrows", "eraser"),
            SortAscending => ("Sort A to Z", "sort-ascending"),
            SortDescending => ("Sort Z to A", "sort-descending"),
            Sort => ("Sort…", "list-ordered"),
            Filter => ("Filter", "funnel"),
            FilterColumn => ("Filter Column…", "list-filter"),
            AdvancedFilter => ("Advanced Filter…", "funnel-advanced"),
            ClearAdvancedFilter => ("Clear Advanced Filter", "funnel-clear"),
            ClearFilter => ("Clear Filter", "funnel-clear"),
            ReapplyFilter => ("Reapply Filter", "funnel-reapply"),
            FlashFill => ("Flash Fill", "lightning"),
            TextToColumns => ("Text to Columns", "columns-3"),
            RemoveDuplicates => ("Remove Duplicates", "trash"),
            Consolidate => ("Consolidate…", "database"),
            DataValidation => ("Data Validation…", "list-checks"),
            WorkbookLinks => ("Workbook Links", "link-2"),
            TextImport => ("Get Data from Text or CSV…", "file-text"),
            TextQuery => ("Connect to Text or CSV…", "link-2"),
            QueriesAndConnections => ("Queries & Connections…", "database"),
            QueryProperties => ("Query Properties…", "settings-2"),
            RefreshQueries => ("Refresh All Queries…", "rotate-ccw"),
            GoalSeek => ("Goal Seek…", "settings-2"),
            ScenarioManager => ("Scenario Manager…", "list"),
            Outline(OutlineChange::Group) => ("Group", "outline-group"),
            Outline(OutlineChange::Ungroup) => ("Ungroup", "outline-ungroup"),
            Subtotal => ("Subtotal…", "outline-subtotal"),
            Outline(OutlineChange::ShowDetail) => ("Show Detail", "outline-show-detail"),
            Outline(OutlineChange::HideDetail) => ("Hide Detail", "outline-hide-detail"),
            Note => ("New or Edit Note", "bookmark"),
            NewComment => ("New Comment", "message-square"),
            ShowComment if view.selected_comment_is_open() => ("Hide Comment", "eye-off"),
            ShowComment => ("Show Comment", "eye"),
            ShowAllComments => ("Show All Comments", "list"),
            PreviousComment => ("Previous Comment", "arrow-left"),
            NextComment => ("Next Comment", "arrow-right"),
            DeleteComment => ("Delete Comment", "trash"),
            ProtectSheet if view.sheet_is_protected() => ("Unprotect Sheet", "lock-open"),
            ProtectSheet => ("Protect Sheet…", "lock"),
            ProtectWorkbook
                if view
                    .workbook_session()
                    .is_some_and(WorkbookSession::workbook_structure_locked) =>
            {
                ("Unprotect Workbook", "lock-open")
            }
            ProtectWorkbook => ("Protect Workbook", "lock-keyhole"),
            ReadOnlyRecommended
                if view
                    .workbook_session()
                    .is_some_and(WorkbookSession::read_only_recommended) =>
            {
                ("Turn Off Read-Only Recommendation", "eye")
            }
            ReadOnlyRecommended => ("Recommend Read-Only", "eye"),
            FormulaBar if view.sheets.formula_bar_visible => ("Hide Formula Bar", "panel-bottom"),
            FormulaBar => ("Show Formula Bar", "panel-bottom-open"),
            Headings if view.sheets.headings => ("Hide Headings", "table-minimalistic"),
            Headings => ("Show Headings", "table-minimalistic"),
            ResetZoom => ("Zoom to 100%", "search"),
            ZoomToSelection => ("Zoom to Selection", "fit-page"),
            SwitchWorkbooks => ("Switch Workbooks…", "files"),
            ViewMacros => ("View Macros…", "file-text"),
            RecordMacro if view.sheet_macro_recording() => ("Stop Recording", "square"),
            RecordMacro => ("Record Macro", "circle"),
            RelativeMacroReferences if view.sheet_macro_relative_references() => {
                ("Use Absolute References", "focus")
            }
            RelativeMacroReferences => ("Use Relative References", "focus"),
            FreezePanes => ("Freeze Panes", "layout-grid"),
            FreezeTopRow => ("Freeze Top Row", "panel-bottom"),
            FreezeFirstColumn => ("Freeze First Column", "panel-left"),
            UnfreezePanes => ("Unfreeze Panes", "rotate-ccw"),
        }
    }

    fn opens_panel(self) -> bool {
        match self {
            Tool(tool) => tool.opens_panel(),
            DocumentProperties
            | CalculationOptions
            | ErrorChecking
            | Background
            | MoveOrCopySheet
            | FilterColumn
            | AdvancedFilter
            | TextToColumns
            | Consolidate
            | RemoveDuplicates
            | DataValidation
            | WorkbookLinks
            | ProtectSheet
            | NameManager
            | DefineName
            | InsertTable
            | InsertLink
            | PageSetup
            | PrintTitles
            | Subtotal
            | ShowAllComments
            | DeleteComment
            | Chart(_)
            | HeaderFooter
            | Functions(_)
            | NamesFromSelection
            | UseInFormula
            | PrintPreview
            | PageBreakPreview
            | CustomViews
            | SwitchWorkbooks
            | Ruler
            | PasteScreenshot
            | WatchWindow
            | Sort
            | PivotTable
            | RecommendedPivotTables
            | GoalSeek
            | ScenarioManager
            | TextImport
            | TextQuery
            | QueriesAndConnections
            | QueryProperties
            | RefreshQueries
            | InsertPicture
            | ViewMacros
            | Drawing(_)
            | InsertEquation
            | InsertSymbol
            | PivotChart
            | Sparklines
            | TableSlicer
            | TableTimeline => true,
            _ => false,
        }
    }

    fn unavailable_reason(self, view: &OfficeView, cx: &App) -> Option<SharedString> {
        if let Tool(tool) = self {
            return tool.unavailable_reason(view, cx);
        }
        let selected = view.catalog_cell();
        match self {
            FreezePanes if selected.is_none_or(|position| position == (0, 0)) => {
                Some("Select a cell below or to the right of the panes to freeze.".into())
            }
            Outline(_) if view.outline_selection().is_none() => {
                Some("Select worksheet rows or columns by their headers.".into())
            }
            FilterColumn | ClearFilter if view.catalog_filter().is_none() => {
                Some("Select a cell in a filtered column.".into())
            }
            ClearFilter if view.catalog_filter() != Some(true) => {
                Some("The selected column has no filter criteria.".into())
            }
            ReapplyFilter
                if !view.has_sheet_advanced_filter() && view.catalog_filter() != Some(true) =>
            {
                Some("Select a cell in a column with active filter criteria.".into())
            }
            ClearAdvancedFilter if !view.has_sheet_advanced_filter() => {
                Some("This worksheet has no advanced filter.".into())
            }
            ShowComment
                if !selected.is_some_and(|(row, col)| {
                    view.workbook_session().is_some_and(|book| {
                        book.cell_comment_thread(view.index, row, col).is_some()
                    })
                }) =>
            {
                Some("Select a cell with a comment or note.".into())
            }
            NewComment
                if !selected.is_some_and(|(row, col)| {
                    view.workbook_session().is_some_and(|book| {
                        book.can_format_cell(view.index, row, col)
                            && book.cell_comment_thread(view.index, row, col).is_none()
                    })
                }) =>
            {
                Some("Select an editable cell without a comment or note.".into())
            }
            Filter | FlashFill | TextToColumns | RemoveDuplicates | Note if selected.is_none() => {
                Some("Select a worksheet cell first.".into())
            }
            _ => None,
        }
    }

    fn enabled(self, view: &OfficeView, cx: &App, reason: Option<&SharedString>) -> bool {
        if let Tool(tool) = self {
            return tool.enabled(view, cx);
        }
        if reason.is_some() {
            return false;
        }
        match self {
            AddSheet | RenameSheet | MoveOrCopySheet => {
                view.can_edit_sheet_tabs(cx)
                    && view
                        .workbook_session()
                        .is_some_and(|book| book.can_edit_sheet_structure())
            }
            ProtectSheet => {
                view.can_edit_sheet_tabs(cx)
                    && view.workbook_session().is_some_and(|book| {
                        book.has_cell_grid(view.index)
                            && (!book.sheet_protected(view.index)
                                || book.can_unprotect_sheet(view.index))
                    })
            }
            DefineName | NamesFromSelection => {
                view.can_edit_sheet_tabs(cx)
                    && view.selected_range().is_some()
                    && view
                        .workbook_session()
                        .is_some_and(WorkbookSession::can_edit_sheet_structure)
            }
            ZoomToSelection => view.selected_range().is_some(),
            UseInFormula => view.can_use_sheet_name_in_formula(cx),
            ClearTrace => view.has_sheet_formula_trace(),
            UnfreezePanes => {
                !view.busy()
                    && view
                        .workbook_session()
                        .and_then(|book| book.sheet_layout(view.index))
                        .is_some_and(|layout| layout.frozen_rows != 0 || layout.frozen_cols != 0)
            }
            ResetZoom => view.sheets.zoom != 100.,
            DocumentProperties | CalculationOptions | ShowFormulas | FormulaBar | Headings
            | NameManager | ShowAllComments => true,
            DeleteComment => view.can_delete_selected_comment(),
            ClearBackground => view.can_edit_sheet_tabs(cx) && !view.sheet_is_protected(),
            InsertTable
            | Subtotal
            | AdvancedFilter
            | DataValidation
            | SetPrintArea
            | ClearPrintArea
            | Chart(_)
            | InsertPageBreak
            | RemovePageBreak
            | PivotTable
            | RecommendedPivotTables => {
                view.can_edit_sheet_tabs(cx)
                    && view.selected_range().is_some()
                    && !view.sheet_is_protected()
            }
            InsertLink | InsertPicture | Drawing(_) | InsertEquation | InsertSymbol
            | PasteScreenshot => view.can_edit_selected_cell() && !view.draft_changed(cx),
            RecordMacro if view.sheet_macro_recording() => !view.busy(),
            TextImport | TextQuery => {
                view.can_edit_sheet_tabs(cx)
                    && view
                        .workbook_session()
                        .is_some_and(WorkbookSession::can_edit_sheet_structure)
            }
            _ => !view.busy() && !view.draft_changed(cx),
        }
    }

    fn invoke(self, view: &mut OfficeView, w: &mut Window, cx: &mut Context<OfficeView>) {
        match self {
            Tool(tool) => tool.invoke(view, w, cx),
            AddSheet => view.add_sheet(w, cx),
            InsertTable => view.open_insert_table(w, cx),
            PivotTable => view.open_sheet_pivot_table(w, cx),
            RecommendedPivotTables => view.open_sheet_recommended_pivots(w, cx),
            InsertLink => view.open_sheet_insert_link(w, cx),
            InsertPicture => view.choose_sheet_picture(w, cx),
            PasteScreenshot => view.paste_sheet_screenshot(w, cx),
            Drawing(tool) => view.open_sheet_drawing(tool, w, cx),
            InsertEquation => view.open_sheet_equation(w, cx),
            InsertSymbol => view.open_sheet_symbols(w, cx),
            PivotChart => view.open_sheet_pivot_chart(w, cx),
            Sparklines => view.open_sheet_sparklines(w, cx),
            TableSlicer => view.open_sheet_slicer(w, cx),
            TableTimeline => view.open_sheet_timeline(w, cx),
            Chart(kind) => view.open_sheet_chart(kind, w, cx),
            HeaderFooter => view.open_sheet_header_footer(w, cx),
            PageSetup => view.open_sheet_page_setup(w, cx),
            SetPrintArea => view.set_sheet_print_area(false, w, cx),
            ClearPrintArea => view.set_sheet_print_area(true, w, cx),
            PrintTitles => view.open_sheet_print_titles(w, cx),
            InsertPageBreak => view.insert_sheet_page_break(w, cx),
            RemovePageBreak => view.remove_sheet_page_break(w, cx),
            ResetPageBreaks => view.reset_sheet_page_breaks(w, cx),
            PrintPreview => view.open_sheet_print_preview(w, cx),
            PageBreakPreview => view.open_sheet_page_break_preview(w, cx),
            Ruler => view.open_sheet_ruler_preview(w, cx),
            CustomViews => view.open_sheet_custom_views(w, cx),
            Background => view.choose_sheet_background(w, cx),
            ClearBackground => view.clear_sheet_background(w, cx),
            RenameSheet => view.begin_sheet_rename(view.index, false, w, cx),
            MoveOrCopySheet => view.open_move_or_copy(view.index, w, cx),
            DocumentProperties => view.open_sheet_document_properties(w, cx),
            CalculationOptions => view.open_sheet_preference(Category::Calculation, w, cx),
            ErrorChecking => view.open_sheet_preference(Category::ErrorChecking, w, cx),
            CalculateNow => view.recalculate_workbook(w, cx),
            CalculateSheet => view.recalculate_current_sheet(w, cx),
            Functions(category) => view.open_sheet_function_category(category, w, cx),
            ShowFormulas => {
                view.sheets.show_formulas = !view.sheets.show_formulas;
                cx.notify();
            }
            NameManager => view.open_name_manager(w, cx),
            DefineName => view.open_define_name(w, cx),
            NamesFromSelection => view.open_create_names_from_selection(w, cx),
            UseInFormula => view.use_sheet_name_in_formula(w, cx),
            WatchWindow => view.open_sheet_watch_window(w, cx),
            TraceFormula(direction) => view.trace_sheet_formula(direction, w, cx),
            ClearTrace => view.clear_sheet_formula_trace(cx),
            SortAscending | SortDescending => {
                view.sort_sheet_selection(matches!(self, SortAscending), w, cx);
            }
            Sort => view.open_sheet_sort(w, cx),
            Filter => {
                if let Some(position) = view.catalog_cell() {
                    view.toggle_sheet_filter(position, w, cx);
                }
            }
            FilterColumn => {
                if let Some(position) = view.catalog_filter_header() {
                    view.open_sheet_filter(position, w, cx);
                }
            }
            ClearFilter => {
                if let Some(position) = view.catalog_filter_header() {
                    view.clear_sheet_column_filter(position, w, cx);
                }
            }
            ReapplyFilter if view.has_sheet_advanced_filter() => {
                view.reapply_sheet_advanced_filter(w, cx)
            }
            ReapplyFilter => {
                if let Some(position) = view.catalog_filter_header() {
                    view.reapply_sheet_column_filter(position, w, cx);
                }
            }
            AdvancedFilter => view.open_sheet_advanced_filter(w, cx),
            ClearAdvancedFilter => view.clear_sheet_advanced_filter(w, cx),
            FlashFill => view.flash_fill(w, cx),
            TextToColumns => view.open_text_to_columns(w, cx),
            RemoveDuplicates => view.open_remove_duplicates(w, cx),
            Consolidate => view.open_sheet_consolidation(w, cx),
            DataValidation => view.open_sheet_data_validation(w, cx),
            WorkbookLinks => view.show_workbook_links(w, cx),
            TextImport => view.choose_sheet_text_import(w, cx),
            TextQuery => view.choose_sheet_text_query(w, cx),
            QueriesAndConnections => view.open_sheet_queries(w, cx),
            QueryProperties => view.open_sheet_query_properties(w, cx),
            RefreshQueries => view.refresh_sheet_queries(w, cx),
            GoalSeek => view.open_sheet_goal_seek(w, cx),
            ScenarioManager => view.open_sheet_scenarios(w, cx),
            Outline(change) => view.change_sheet_outline(change, w, cx),
            Subtotal => view.open_sheet_subtotal(w, cx),
            Note => {
                if let Some((row, col)) = view.catalog_cell() {
                    view.open_sheet_comment_from_keyboard(
                        Target::Cell(view.index, row, col),
                        false,
                        w,
                        cx,
                    );
                }
            }
            NewComment => {
                if let Some((row, col)) = view.catalog_cell() {
                    view.new_sheet_thread(Target::Cell(view.index, row, col), w, cx);
                }
            }
            ShowComment if view.selected_comment_is_open() => {
                view.dismiss_sheet_comment(w, cx);
            }
            ShowComment => {
                if let Some((row, col)) = view.catalog_cell() {
                    view.show_cell_comment(Target::Cell(view.index, row, col), w, cx);
                }
            }
            ShowAllComments => view.open_sheet_comment_list(w, cx),
            PreviousComment => view.navigate_sheet_comment(false, w, cx),
            NextComment => view.navigate_sheet_comment(true, w, cx),
            DeleteComment => view.confirm_delete_selected_comment(w, cx),
            ProtectSheet => {
                view.change_worksheet_protection(view.index, !view.sheet_is_protected(), w, cx)
            }
            ProtectWorkbook => view.toggle_workbook_protection(w, cx),
            ReadOnlyRecommended => view.toggle_workbook_read_only_recommendation(w, cx),
            FormulaBar => view.toggle_sheet_formula_bar_visibility(w, cx),
            Headings => {
                view.sheets.headings = !view.sheets.headings;
                cx.notify();
            }
            ResetZoom => view.set_sheet_zoom(100., w, cx),
            ZoomToSelection => view.zoom_to_sheet_selection(w, cx),
            SwitchWorkbooks => view.open_workbook_switcher(w, cx),
            ViewMacros => view.open_recorded_sheet_macros(w, cx),
            RecordMacro => view.toggle_sheet_macro_recording(w, cx),
            RelativeMacroReferences => view.toggle_sheet_macro_relative_references(cx),
            FreezePanes => view.freeze_sheet_at_selection(w, cx),
            FreezeTopRow => view.freeze_sheet_panes(1, 0, w, cx),
            FreezeFirstColumn => view.freeze_sheet_panes(0, 1, w, cx),
            UnfreezePanes => view.freeze_sheet_panes(0, 0, w, cx),
        }
    }
}

impl OfficeView {
    pub(super) fn sheet_tools(&self, c: Colors, w: &Window, cx: &Context<Self>) -> Div {
        let query = self
            .sheets
            .tools_query
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let format = if query.is_empty() {
            None
        } else {
            super::SheetFormatting::read(self, c, w, cx).sidebar(&query)
        };
        let mut empty = format.is_none();
        let mut list = section_list().children(format.map(|items| {
            self.sheet_tool_section("sheets-tools-format", "Format", &query, items, cx)
        }));
        for group in GROUPS.iter().chain((!query.is_empty()).then_some(&OTHER)) {
            if let Some(section) = self.render_catalog_group(group, "", &query, c, cx) {
                empty = false;
                list = list.child(section);
            }
        }
        list.when(empty, |list| {
            list.child(div().p_2().text_color(c.muted).child("No tools found."))
        })
    }

    fn render_catalog_group(
        &self,
        group: &Group,
        parent: &str,
        query: &str,
        c: Colors,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let title = format!("{parent} {}", group.title.to_lowercase());
        let actions = group
            .actions
            .iter()
            .copied()
            .filter(|action| {
                let (label, _) = action.label_and_icon(self);
                let label = label.to_lowercase();
                let aliases = match action {
                    PageSetup => {
                        "margins orientation paper size width height print gridlines headings scale"
                    }
                    InsertTable => "insert table",
                    InsertLink => "insert hyperlink",
                    Chart(_) => "insert chart chart types",
                    HeaderFooter => "header and footer",
                    PrintPreview => "page layout preview",
                    GoalSeek | ScenarioManager => "what if analysis what-if analysis",
                    SwitchWorkbooks => "switch windows workbook tabs",
                    ReadOnlyRecommended => "always open read only",
                    _ => "",
                };
                query.split_whitespace().all(|word| {
                    label.contains(word) || title.contains(word) || aliases.contains(word)
                })
            })
            .collect::<Vec<_>>();
        let subgroups = group
            .subgroups
            .iter()
            .filter_map(|subgroup| self.render_catalog_group(subgroup, &title, query, c, cx))
            .collect::<Vec<_>>();
        if actions.is_empty() && subgroups.is_empty() {
            return None;
        }
        let items = self.catalog_rows(group, actions, c, cx).children(subgroups);
        Some(self.catalog_section(group, query, items, c, cx))
    }

    fn catalog_rows(
        &self,
        group: &Group,
        actions: Vec<Action>,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let id = group.id;
        let tint = group_tint(group.hue, c);
        col().children(actions.into_iter().map(|action| {
            let (label, symbol) = action.label_and_icon(self);
            let reason = action.unavailable_reason(self, cx);
            action_button(
                SharedString::from(format!("{id}-{label}")),
                label,
                cx.listener(move |view, _, w, cx| action.invoke(view, w, cx)),
            )
            .debug_selector(move || format!("{id}-{symbol}"))
            .w_full()
            .enabled(action.enabled(self, cx, reason.as_ref()))
            .tip(reason.clone().unwrap_or_else(|| label.into()))
            .when_some(reason, |button, reason| button.description(reason))
            .h(px(32.))
            .px(px(4.))
            .gap(px(5.))
            .justify_start()
            .child(icon(symbol, 16.).text_color(tint))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when(action.opens_panel(), |row| {
                row.child(icon("chevron-right", 13.).text_color(c.muted))
            })
        }))
    }

    fn catalog_section(
        &self,
        group: &Group,
        query: &str,
        items: Div,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let id = group.id;
        let header = action_button(
            id,
            group.title,
            cx.listener(move |view, _, _, cx| {
                if !view.sheets.collapsed_groups.remove(id) {
                    view.sheets.collapsed_groups.insert(id);
                }
                cx.notify();
            }),
        )
        .debug_selector(move || id.into())
        .child(icon(group.symbol, 14.).text_color(group_tint(group.hue, c)));
        property_section(
            header,
            group.title,
            !query.is_empty() || !self.sheets.collapsed_groups.contains(id),
            items,
        )
    }

    fn catalog_cell(&self) -> Option<(u32, u32)> {
        match self.selection {
            Some(Target::Cell(sheet, row, col)) if sheet == self.index => Some((row, col)),
            _ => None,
        }
    }

    fn selected_comment_is_open(&self) -> bool {
        self.sheet_comment.as_ref().is_some_and(|comment| {
            !comment.is_preview() && self.selection == Some(comment.target())
        })
    }

    fn catalog_filter(&self) -> Option<bool> {
        let (row, col) = self.catalog_filter_header()?;
        self.workbook_session()?
            .auto_filter_rule_active(self.index, row, col)
    }

    fn catalog_filter_header(&self) -> Option<(u32, u32)> {
        let (row, col) = self.catalog_cell()?;
        let row = self
            .workbook_session()?
            .auto_filter_header_row(self.index, row, col)?;
        Some((row, col))
    }

    fn sheet_is_protected(&self) -> bool {
        self.workbook_session()
            .is_some_and(|book| book.sheet_protected(self.index))
    }

    fn outline_selection(&self) -> Option<(WorksheetAxis, RangeInclusive<u32>)> {
        let range = self.selected_range()?;
        let (rows, cols) = range.dimensions();
        match (rows == GRID_ROWS, cols == GRID_COLUMNS) {
            (false, true) => Some((WorksheetAxis::Row, range.first.0..=range.last.0)),
            (true, false) => Some((WorksheetAxis::Column, range.first.1..=range.last.1)),
            _ => None,
        }
    }

    fn change_sheet_outline(
        &mut self,
        change: OutlineChange,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        let (Some((axis, indices)), Some(mut book)) =
            (self.outline_selection(), self.workbook_session().cloned())
        else {
            return;
        };
        let sheets = self.grouped_worksheet_targets();
        self.run(
            w,
            cx,
            move || {
                Ok(book
                    .change_outline(&sheets, axis, indices, change)?
                    .then_some(book))
            },
            |view, result, w, cx| {
                if let (Some(book), Some(opened)) = (result, &mut view.opened) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    view.refresh_input(w, cx);
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }
}

fn group_tint(hue: u32, c: Colors) -> Rgba {
    if c.dark {
        rgb(hue).blend(rgba(0xffffff55))
    } else {
        rgb(hue)
    }
}
