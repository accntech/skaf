use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}, rc::Rc, sync::Arc, time::Duration};
use std::ops::RangeInclusive;

use desktop_shell::controls::{
    INSPECTOR_HEADER_HEIGHT, PAGE_TOOLBAR_HEIGHT, flyout, property_section, section_list,
};
use desktop_shell::motion;
use desktop_shell::sidebar::{Sidebar, Widths};
use gpui::{prelude::*, *};
use gpui_base::{ResizeHandleState, resize_handle};
use gpui_component::{
    ActiveTheme as _, Icon, Side, Sizable as _,
    command::{Command, CommandItem, CommandState},
    input::{Enter, Escape, IndentInline, Input, InputEvent, MoveDown, MoveUp, OutdentInline, Textarea},
    live_region::LiveRegion,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
    popover::Popover,
    slider::{Slider, SliderEvent, SliderState},
};
use skaf_sheets_engine::{CellState, HorizontalAlign, MergeMode, SheetVisibility, WorkbookSession};
use ui::{Button, Colors, InputState, action_button, col, icon, row, spacer};
use ui::surface::{SegmentEdge, SurfaceExt as _};

use super::grid::SheetGrid;
use super::ranges::{CellRange, CopyOutline, FillDirection};
use super::references::reference_text_color;
use super::sheet_format::{BorderInk, RecentFormatting, SheetFormatting, colors::ColorPickerState};
use super::{OfficeView, SHEET_BACKGROUND, SHEET_FOREGROUND, WorkspaceWidths, short_text};
use crate::document::{CellKind, Edits, Kind, Target, column_label};

mod navigator;
mod catalog;
pub(super) mod chart_tools;
pub(super) mod drawing_artwork;
pub(super) mod drawing_tools;
pub(super) mod equations;
mod consolidate;
pub(super) mod sparkline_tools;
mod goal_seek;
mod scenarios;
mod insert_link;
mod insert_table;
mod macros;
mod macro_recorder;
pub(super) mod insert_picture;
mod background;
mod page_setup;
mod print_content;
mod print_preview;
mod print_titles;
mod pivot_insert;
mod pivot_chart;
mod table_filter_controls;
mod custom_views;
pub(super) mod document_properties;
pub(super) mod formula_tools;
mod tab_drag;
mod tab_menu;
mod view_tools;
mod workbook_settings;
use navigator::NavigatorTarget;
use tab_drag::SheetTabDragState;
use tab_menu::SheetRename;
#[cfg(test)]
mod formula_bar_tests;
#[cfg(test)]
mod merge_menu_tests;
#[cfg(test)]
mod navigator_tests;
#[cfg(test)]
mod sidebar_tests;

const MIN_ZOOM: f32 = 10.;
const MAX_ZOOM: f32 = 400.;
const MATCH_LIMIT: usize = 100;
const FUNCTION_PAGE: usize = 40;
const COMPACT_DOCK_WIDTH: f32 = 626.;
const MIN_SHEET_CANVAS_WIDTH: f32 = 210.;
const MIN_WORKBOOK_WIDTH: f32 = 132.;
const MAX_WORKBOOK_WIDTH: f32 = 400.;
const MIN_SHEET_TOOLS_WIDTH: f32 = 208.;
const MAX_SHEET_TOOLS_WIDTH: f32 = 480.;
const SIDEBAR_TRANSITION_MS: u64 = 195;
const NAVIGATION_GUTTER: Pixels = px(10.);
const NAVIGATION_ROW_INSET: Pixels = px(9.);
const SHEET_COMMANDS_WIDTH: Pixels = px(1080.);
const FORMULA_BAR_MIN: Pixels = px(32.);
const FORMULA_BAR_DEFAULT_EXPANDED: Pixels = px(72.);
const FORMULA_BAR_STEP: Pixels = px(16.);
const FORMULA_BAR_PADDING: Pixels = px(4.);
const FORMULA_FIELD_RADIUS: Pixels = px(4.);
const NAME_BOX_MIN_WIDTH: Pixels = px(60.);
// Leave room for the formula controls and part of the text field.
const FORMULA_BAR_WIDTH_RESERVE: Pixels = px(150.);
const MIN_ACTIVE_TAB_WIDTH: Pixels = px(80.);
const MAX_SHEET_TAB_WIDTH: Pixels = px(230.);
const CELL_TYPES: [(CellKind, &str, &str); 3] = [
    (CellKind::Text, "Text", "office-text"),
    (CellKind::Number, "Number", "office-number"),
    (CellKind::Boolean, "Boolean", "office-boolean"),
];

type Position = (usize, u32, u32);
type SearchResults = Vec<(Position, String)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SheetSearchKind {
    Find,
    Audit,
}

enum SheetSearchRequest {
    Find(String),
    Audit,
}

impl SheetSearchRequest {
    fn kind(&self) -> SheetSearchKind {
        match self {
            Self::Find(_) => SheetSearchKind::Find,
            Self::Audit => SheetSearchKind::Audit,
        }
    }
}

enum SheetSearch {
    Idle,
    Debouncing(SearchTask),
    Running(SearchTask),
    Complete(SearchResults),
}

struct SearchTask {
    kind: SheetSearchKind,
    request: Rc<()>,
    _task: Task<()>,
}

impl SheetSearch {
    fn results(&self) -> &[(Position, String)] {
        match self {
            Self::Complete(results) => results,
            _ => &[],
        }
    }

    fn pending_kind(&self) -> Option<SheetSearchKind> {
        match self {
            Self::Debouncing(task) | Self::Running(task) => Some(task.kind),
            _ => None,
        }
    }

    fn start(&mut self, request: &Rc<()>) -> bool {
        match self {
            Self::Debouncing(task) if Rc::ptr_eq(&task.request, request) => {
                if let Self::Debouncing(task) = std::mem::replace(self, Self::Idle) {
                    *self = Self::Running(task);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn cancel(&mut self) {
        if self.pending_kind().is_some() {
            *self = Self::Idle;
        }
    }

    fn complete(&mut self, request: &Rc<()>, results: SearchResults) -> bool {
        if matches!(self, Self::Running(task) if Rc::ptr_eq(&task.request, request)) {
            *self = Self::Complete(results);
            true
        } else {
            false
        }
    }
}

fn selected_sheet_tab_surface(color: Option<Rgba>, edge: Rgba) -> Canvas<()> {
    let paper = rgb(SHEET_BACKGROUND);
    let fill = color.map_or_else(
        || paper.into(),
        |color| {
            linear_gradient(
                180.,
                linear_color_stop(paper, 0.4),
                linear_color_stop(paper.blend(color.alpha(0.55)), 1.),
            )
        },
    );
    ui::surface::bottom_tab(px(6.), fill, edge)
}

fn sheet_tab_color_rule(color: Rgba) -> Div {
    div()
        .absolute()
        .left(px(6.))
        .right(px(6.))
        .bottom_0()
        .h(px(2.))
        .rounded(px(1.))
        .bg(color)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SheetPanel {
    #[default]
    Tools,
    Find,
    Audit,
    Functions,
    Cell,
    DocumentProperties,
    Comments,
    Watch,
    Trace,
}

impl SheetPanel {
    fn search_prompt(self) -> Option<&'static str> {
        match self {
            Self::Tools => Some("Search sheet tools"),
            Self::Find => Some("Find in workbook"),
            Self::Functions => Some("Find a function"),
            Self::Audit | Self::Cell | Self::DocumentProperties | Self::Comments | Self::Watch | Self::Trace => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SheetDock {
    Workbook,
    Tools,
}

#[derive(Default)]
struct CommandChecks {
    selection: Option<(u64, usize, CellRange)>,
    reasons: HashMap<SheetTool, Option<SharedString>>,
}

#[derive(Clone, Copy)]
struct FormulaResize {
    start_y: Pixels,
    height: Pixels,
    touch_origin: Option<Point<Pixels>>,
}

struct NameBoxDrag;

impl Render for NameBoxDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub(crate) struct SheetsChrome {
    navigation_query: Entity<InputState>,
    navigation_highlight: Option<NavigatorTarget>,
    navigation_scroll: ScrollHandle,
    tools_query: Entity<InputState>,
    query: Entity<InputState>,
    zoom_slider: Entity<SliderState>,
    zoom_input: Option<Entity<InputState>>,
    tabs: ScrollHandle,
    tabs_scroll_state: Rc<Cell<(bool, bool)>>,
    tab_drag: SheetTabDragState,
    rename: Option<SheetRename>,
    pub(crate) worksheet_group: Option<RangeInclusive<usize>>,
    tab_color_high_contrast: Rc<Cell<bool>>,
    picker: Entity<CommandState>,
    collapsed_groups: HashSet<&'static str>,
    document_properties: document_properties::DocumentPropertiesState,
    expanded_function: Option<usize>,
    function_category: Option<formula_tools::FunctionCategory>,
    recent_functions: Vec<String>,
    watch_window: formula_tools::WatchWindow,
    formula_trace: formula_tools::TraceState,
    visible_functions: usize,
    panel: SheetPanel,
    sidebar_widths: Widths,
    compact_dock: Option<SheetDock>,
    rendered_dock: Cell<Option<SheetDock>>,
    command_checks: RefCell<CommandChecks>,
    pub(super) format_selection: RefCell<Option<super::sheet_format::FormatSelection>>,
    pub(super) recent_formatting: RecentFormatting,
    pub(super) border_ink: BorderInk,
    pub(super) color_picker: ColorPickerState,
    pub(super) copy_outline: Option<CopyOutline>,
    pub(crate) show_formulas: bool,
    pub(super) repeat_sheet_action: Option<(u64, super::SheetRepeat)>,
    macro_recorder: macro_recorder::MacroRecorder,
    pub(crate) formula_suggestion: Option<(String, usize)>,
    search: SheetSearch,
    focus: bool,
    focus_inspector: bool,
    name_box_width: Option<Pixels>,
    name_box_drag_origin: Option<(Pixels, Pixels)>,
    formula_bar_visible: bool,
    formula_bar_height: Pixels,
    formula_expanded_height: Pixels,
    formula_resize_focus: FocusHandle,
    formula_resize_origin: Option<FormulaResize>,
    input_wrap: bool,
    pub(crate) gridlines: bool,
    pub(crate) headings: bool,
    pub(crate) zoom: f32,
    pub(crate) grid: SheetGrid,
}

impl SheetsChrome {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<OfficeView>,
        surface: Rc<Cell<crate::EditSurface>>,
    ) -> Self {
        let navigation_query =
            cx.new(|cx| InputState::new(window, cx).placeholder("Find sheets or ranges"));
        let tools_query = cx.new(|cx| InputState::new(window, cx).placeholder("Search sheet tools"));
        let query = cx.new(|cx| InputState::new(window, cx));
        let zoom_slider = cx.new(|_| {
            SliderState::new()
                .min(MIN_ZOOM)
                .max(MAX_ZOOM)
                .step(1.)
                .default_value(100.)
        });
        cx.subscribe(&navigation_query, |view, _, event, cx| match event {
            InputEvent::Change => {
                view.sheets.navigation_highlight = None;
                view.sheets.navigation_scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
            InputEvent::Blur if view.sheets.navigation_highlight.take().is_some() => {
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&tools_query, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&query, window, |view, _, event, window, cx| match event {
            InputEvent::Change if view.sheets.panel == SheetPanel::Find => {
                view.search_workbook(window, cx)
            }
            InputEvent::Change if view.sheets.panel == SheetPanel::Functions => {
                view.sheets.visible_functions = FUNCTION_PAGE;
                cx.notify();
            }
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } if view.sheets.panel == SheetPanel::Find => {
                if let Some(&(position, _)) = view.sheets.search.results().first() {
                    view.go_to_position(position, window, cx);
                }
            }
            _ => {}
        })
        .detach();
        cx.subscribe_in(&zoom_slider, window, |view, _, event, _, cx| {
            let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
            view.sheets.zoom = value.end();
            view.sheets.grid.set_scale(view.sheets.zoom);
            cx.notify();
        })
        .detach();
        Self {
            navigation_query,
            navigation_highlight: None,
            navigation_scroll: ScrollHandle::new(),
            tools_query,
            query,
            zoom_slider,
            zoom_input: None,
            tabs: ScrollHandle::new(),
            tabs_scroll_state: Rc::new(Cell::new((false, false))),
            tab_drag: SheetTabDragState::default(),
            rename: None,
            worksheet_group: None,
            tab_color_high_contrast: Rc::new(Cell::new(false)),
            picker: cx.new(|cx| CommandState::new(window, cx)),
            collapsed_groups: catalog::collapsed_catalog_groups().collect(),
            document_properties: document_properties::DocumentPropertiesState::default(),
            expanded_function: None,
            function_category: None,
            recent_functions: Vec::new(),
            watch_window: formula_tools::WatchWindow::default(),
            formula_trace: formula_tools::TraceState::default(),
            visible_functions: FUNCTION_PAGE,
            panel: SheetPanel::Tools,
            sidebar_widths: Widths::default(),
            compact_dock: None,
            rendered_dock: Cell::new(None),
            command_checks: RefCell::default(),
            format_selection: RefCell::default(),
            recent_formatting: RecentFormatting::default(),
            border_ink: BorderInk::default(),
            color_picker: ColorPickerState::default(),
            copy_outline: None,
            show_formulas: false,
            repeat_sheet_action: None,
            macro_recorder: macro_recorder::MacroRecorder::default(),
            formula_suggestion: None,
            search: SheetSearch::Idle,
            focus: false,
            focus_inspector: false,
            name_box_width: None,
            name_box_drag_origin: None,
            formula_bar_visible: true,
            formula_bar_height: FORMULA_BAR_MIN,
            formula_expanded_height: FORMULA_BAR_DEFAULT_EXPANDED,
            formula_resize_focus: cx.focus_handle().tab_stop(true),
            formula_resize_origin: None,
            input_wrap: true,
            gridlines: true,
            headings: true,
            zoom: 100.,
            grid: SheetGrid::new(cx, surface),
        }
    }

    pub(crate) fn focused_input(&self, window: &Window, cx: &App) -> bool {
        self.color_picker.focused_input(window, cx)
            || self.document_properties.focused_input(window, cx)
            || [&self.navigation_query, &self.tools_query, &self.query]
                .into_iter()
                .chain(self.zoom_input.as_ref())
                .chain(self.rename.as_ref().map(|rename| &rename.input))
                .any(|input| input.read(cx).focus_handle(cx).is_focused(window))
    }

}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SheetTool {
    Redo,
    Copy,
    Paste,
    FormatPainter,
    Clear,
    FillDown,
    FillRight,
    MergeCenter,
    MergeAcross,
    MergeCells,
    UnmergeCells,
    CenterAcrossSelection,
    AutoSum,
    Find,
    Workbook,
    Address,
    Cell,
    Audit,
    Functions,
    Focus,
    Gridlines,
    Zoom,
    Save,
}

impl SheetTool {
    const MERGE_OPTIONS: [Self; 5] = [
        Self::MergeCenter,
        Self::MergeAcross,
        Self::MergeCells,
        Self::UnmergeCells,
        Self::CenterAcrossSelection,
    ];

    pub const PALETTE: &'static [Self] = &[
        Self::AutoSum, Self::MergeCenter, Self::MergeAcross, Self::MergeCells, Self::UnmergeCells,
        Self::CenterAcrossSelection,
        Self::Copy, Self::Paste, Self::FormatPainter, Self::Clear,
        Self::FillDown, Self::FillRight, Self::Find, Self::Workbook, Self::Address,
        Self::Cell, Self::Audit, Self::Functions, Self::Gridlines, Self::Zoom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Redo => "Redo",
            Self::Copy => "Copy",
            Self::Paste => "Paste Values",
            Self::FormatPainter => "Format Painter",
            Self::Clear => "Clear Contents",
            Self::FillDown => "Fill Down",
            Self::FillRight => "Fill Right",
            Self::MergeCenter => "Merge & Center",
            Self::MergeAcross => "Merge Across",
            Self::MergeCells => "Merge Cells",
            Self::UnmergeCells => "Unmerge Cells",
            Self::CenterAcrossSelection => "Center Across Selection",
            Self::AutoSum => "AutoSum",
            Self::Find => "Find in workbook",
            Self::Workbook => "Sheets & ranges",
            Self::Address => "Go to cell",
            Self::Cell => "Cell properties",
            Self::Audit => "Formula Audit",
            Self::Functions => "Function Library",
            Self::Focus => "Focus mode",
            Self::Gridlines => "Show gridlines",
            Self::Zoom => "Reset zoom",
            Self::Save => "Save a Copy",
        }
    }

    fn merge_mode(self) -> Option<MergeMode> {
        match self {
            Self::MergeCenter => Some(MergeMode::Center),
            Self::MergeAcross => Some(MergeMode::Across),
            Self::MergeCells => Some(MergeMode::Cells),
            _ => None,
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Redo => "redo-2",
            Self::Copy => "copy",
            Self::Paste => "clipboard",
            Self::FormatPainter => "paint-brush",
            Self::Clear => "eraser",
            Self::FillDown => "arrow-down",
            Self::FillRight => "arrow-right",
            Self::MergeCenter => "sheet-merge-center",
            Self::MergeAcross => "sheet-merge-across",
            Self::MergeCells => "sheet-merge-cells",
            Self::UnmergeCells => "sheet-unmerge-cells",
            Self::CenterAcrossSelection => "sheet-center-across-selection",
            Self::AutoSum => "sum",
            Self::Find => "search",
            Self::Workbook => "panel-left",
            Self::Address => "text-cursor-input",
            Self::Cell => "type",
            Self::Audit => "list-checks",
            Self::Functions => "equation",
            Self::Focus => "fit-page",
            Self::Gridlines => "table",
            Self::Zoom => "rotate-ccw",
            Self::Save => "save",
        }
    }

    fn opens_panel(self) -> bool {
        matches!(
            self,
            Self::Find | Self::Workbook | Self::Cell | Self::Audit | Self::Functions
        )
    }

    pub fn enabled(self, view: &OfficeView, cx: &App) -> bool {
        let range = view.selected_range();
        let editable = !view.busy() && !view.draft_changed(cx);
        match self {
            Self::Redo => editable && view.history.can_step(true),
            Self::Copy => !view.busy() && range.is_some(),
            Self::Paste | Self::Clear => editable && range.is_some(),
            Self::FormatPainter => editable && !view.sheets.grid.inline_active()
                && !view.browsing_formula_sheet() && range.is_some_and(CellRange::can_drag),
            Self::FillDown => {
                editable && range.is_some_and(|range| FillDirection::Down.fits(range))
            }
            Self::FillRight => {
                editable && range.is_some_and(|range| FillDirection::Right.fits(range))
            }
            Self::MergeCenter | Self::MergeAcross | Self::MergeCells | Self::UnmergeCells
            | Self::CenterAcrossSelection | Self::AutoSum => {
                self.unavailable_reason(view, cx).is_none()
            }
            _ => true,
        }
    }

    pub fn unavailable_reason(self, view: &OfficeView, cx: &App) -> Option<SharedString> {
        if !Self::MERGE_OPTIONS.contains(&self) && self != Self::AutoSum {
            return None;
        }
        if view.busy() {
            return Some("Wait for the current change to finish.".into());
        }
        if view.draft_changed(cx) || view.sheets.grid.inline_active() || view.browsing_formula_sheet() {
            return Some("Finish editing the current cell first.".into());
        }
        let (Some(range), Some(book)) = (view.selected_range(), view.workbook_session()) else {
            return Some("Select a cell in a worksheet first.".into());
        };
        let key = (view.history.revision(), view.index, range);
        let mut checks = view.sheets.command_checks.borrow_mut();
        if checks.selection != Some(key) {
            checks.selection = Some(key);
            checks.reasons.clear();
        }
        checks.reasons.entry(self).or_insert_with(|| match self {
            Self::UnmergeCells => book.validate_unmerge_selection(view.index, range.merge())
                .err().map(|error| error.to_string().into()),
            Self::CenterAcrossSelection if range.first.1 == range.last.1 => {
                Some("Select at least two columns to center across.".into())
            }
            Self::CenterAcrossSelection => (!view.can_format_sheet_selection())
                .then(|| "The selection cannot be formatted.".into()),
            Self::AutoSum => view.validate_auto_sum(range).err().map(|error| error.to_string().into()),
            _ => self.merge_mode().and_then(|mode| book.validate_merge(view.index, range.merge(), mode).err())
                .map(|error| error.to_string().into()),
        }).clone()
    }

    pub fn invoke(self, view: &mut OfficeView, w: &mut Window, cx: &mut Context<OfficeView>) {
        if !self.enabled(view, cx) {
            if let Some(reason) = self.unavailable_reason(view, cx) {
                view.status = Some((true, reason.to_string()));
                cx.notify();
            }
            return;
        }
        if matches!(
            self,
            Self::Copy | Self::Paste | Self::Clear | Self::FillDown | Self::FillRight | Self::AutoSum
        ) {
            view.sheets.grid.focus(w, cx);
        }
        match self {
            Self::Redo => view.step_history(true, w, cx),
            Self::Copy => view.copy_cells(w, cx),
            Self::Paste => view.paste_cells(w, cx),
            Self::FormatPainter => view.toggle_format_painter(w, cx),
            Self::Clear => view.clear_cells(w, cx),
            Self::FillDown => view.fill_cells(FillDirection::Down, w, cx),
            Self::FillRight => view.fill_cells(FillDirection::Right, w, cx),
            Self::MergeCenter | Self::MergeAcross | Self::MergeCells | Self::UnmergeCells => {
                view.edit_cell_merges(self.merge_mode(), w, cx);
            }
            Self::CenterAcrossSelection => view.apply_sheet_style(
                Arc::new(|style| style.alignment.horizontal = HorizontalAlign::CenterContinuous),
                true,
                w,
                cx,
            ),
            Self::AutoSum => view.auto_sum(w, cx),
            Self::Find => view.open_sheet_panel(SheetPanel::Find, w, cx),
            Self::Workbook => {
                view.show_navigation = true;
                if w.viewport_size().width < px(COMPACT_DOCK_WIDTH) {
                    view.sheets.compact_dock = Some(SheetDock::Workbook);
                }
                w.focus(&view.sheets.navigation_query.read(cx).focus_handle(cx), cx);
                cx.notify();
            }
            Self::Address => w.focus(&view.go_to.read(cx).focus_handle(cx), cx),
            Self::Cell => view.open_sheet_panel(SheetPanel::Cell, w, cx),
            Self::Audit => view.open_sheet_panel(SheetPanel::Audit, w, cx),
            Self::Functions => view.open_sheet_panel(SheetPanel::Functions, w, cx),
            Self::Focus => view.toggle_sheet_focus(w, cx),
            Self::Gridlines => {
                view.sheets.gridlines = !view.sheets.gridlines;
                cx.notify();
            }
            Self::Zoom => view.set_sheet_zoom(100., w, cx),
            Self::Save => view.save(w, cx),
        }
    }
}

impl OfficeView {
    pub(crate) fn find_sheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_sheet_panel(SheetPanel::Find, w, cx);
    }
    pub(super) fn sheets_workspace(
        &self,
        names: &[String],
        document_tab: Div,
        viewport: Size<Pixels>,
        c: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let compact = viewport.width < px(COMPACT_DOCK_WIDTH);
        let focused = self.sheets.focus;
        let navigation = self.sheet_navigation_visible(viewport.width);
        let inspector = self.sheet_inspector_visible_at(viewport.width);
        let view_id = cx.entity_id().as_u64() as usize;
        let left_progress = motion::tween(
            (view_id, "sheets-navigation-rail"),
            if navigation { 1. } else { 0. },
            SIDEBAR_TRANSITION_MS,
            window,
            cx,
        );
        let right_progress = motion::tween(
            (view_id, "sheets-inspector-rail"),
            if inspector { 1. } else { 0. },
            SIDEBAR_TRANSITION_MS,
            window,
            cx,
        );
        let sidebar_space = f32::from(viewport.width) - MIN_SHEET_CANVAS_WIDTH;
        let widths = self.sheet_sidebar_widths(viewport.width, left_progress, right_progress);
        let left = widths.navigation * left_progress;
        let right = widths.inspector * right_progress;
        let dock_open = compact && (navigation || inspector);
        let dock_progress = motion::tween(
            (view_id, "sheets-bottom-dock"),
            if dock_open { 1. } else { 0. },
            SIDEBAR_TRANSITION_MS,
            window,
            cx,
        );
        // Keep the active dock's contents mounted while it slides closed.
        if dock_open {
            self.sheets.rendered_dock.set(self.sheets.compact_dock);
        }
        let canvas_width = if compact {
            viewport.width
        } else {
            viewport.width - left - right
        };
        let canvas = col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, w, cx| {
                if !view.busy() && view.input.read(cx).focus_handle(cx).is_focused(w) {
                    if view.cell_edit_shortcut(event, w, cx) {
                        w.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "escape" => {
                            view.revert_draft(w, cx);
                            view.sheets.grid.focus(w, cx);
                        }
                        "tab" => {
                            let delta = if event.keystroke.modifiers.shift { -1 } else { 1 };
                            view.commit_and_step(0, delta, w, cx);
                        }
                        _ => return,
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|view, action: &Enter, w, cx| {
                if view.input.read(cx).focus_handle(cx).is_focused(w) {
                    w.prevent_default();
                    cx.stop_propagation();
                    if action.secondary && action.shift {
                        view.commit_legacy_array(w, cx);
                    } else if action.secondary {
                        view.commit_entry_to_selection(w, cx);
                    } else {
                        view.commit_and_step(if action.shift { -1 } else { 1 }, 0, w, cx);
                    }
                }
            }))
            .capture_action(cx.listener(|view, _: &IndentInline, w, cx| {
                if view.input.read(cx).focus_handle(cx).is_focused(w) {
                    if !view.function_suggestion_key("tab", w, cx) {
                        view.commit_and_step(0, 1, w, cx);
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|view, _: &OutdentInline, w, cx| {
                if view.input.read(cx).focus_handle(cx).is_focused(w) {
                    view.commit_and_step(0, -1, w, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|view, _: &MoveUp, w, cx| {
                if view.function_suggestion_key("up", w, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|view, _: &MoveDown, w, cx| {
                if view.function_suggestion_key("down", w, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|view, _: &Escape, w, cx| {
                if view.input.read(cx).focus_handle(cx).is_focused(w) {
                    if view.cancel_formula_reference_drag() {
                        cx.notify();
                    } else {
                        view.revert_draft(w, cx);
                        view.sheets.grid.focus(w, cx);
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .when(!focused, |canvas| canvas.child(document_tab))
            .when(self.show_sheet_formula_bar(window, cx), |canvas| {
                canvas.child(self.sheet_formula_bar(canvas_width, c, window, cx))
            })
            .when_some(self.status.as_ref().filter(|(error, _)| *error), |canvas, (_, message)| {
                canvas.child(self.sheet_command_error(message, c, cx))
            })
            .child(self.workbook(c, window, cx))
            .child(self.sheet_tabs(names, c, window, cx))
            .children(self.render_formula_suggestions(c, window, cx));
        let workspace = if compact {
            let dock_height = (viewport.height * 0.36).clamp(px(100.), px(260.));
            col()
                .child(canvas)
                .when_some(
                    self.sheets
                        .rendered_dock
                        .get()
                        .filter(|_| dock_open || dock_progress > 0.),
                    |workspace, dock| {
                        let panel = match dock {
                            SheetDock::Workbook => {
                                self.sheet_navigator(viewport.width, c, cx)
                            }
                            SheetDock::Tools => self.sheet_inspector(viewport.width, c, window, cx),
                        };
                        workspace.child(
                            col()
                                .flex_none()
                                .h(dock_height * dock_progress)
                                .overflow_hidden()
                                .child(
                                    row()
                                        .items_stretch()
                                        .flex_none()
                                        .h(dock_height)
                                        .border_t_1()
                                        .border_color(c.line)
                                        .child(panel),
                                ),
                        )
                    },
                )
        } else {
            row()
                .relative()
                .items_stretch()
                .when(navigation || left > px(0.), |workspace| {
                    workspace.child(
                        row()
                            .items_stretch()
                            .flex_none()
                            .justify_end()
                            .overflow_hidden()
                            .w(left)
                            .child(self.sheet_navigator(widths.navigation, c, cx)),
                    )
                })
                .child(canvas)
                .when(inspector || right > px(0.), |workspace| {
                    workspace.child(
                        row()
                            .items_stretch()
                            .flex_none()
                            .overflow_hidden()
                            .w(right)
                        .child(self.sheet_inspector(widths.inspector, c, window, cx)),
                    )
                })
                .when(navigation && left_progress == 1., |workspace| {
                    workspace.child(Sidebar::Navigation.divider(
                        "sheets-navigation-divider",
                        left.into(),
                        MIN_WORKBOOK_WIDTH
                            ..=MAX_WORKBOOK_WIDTH.min(sidebar_space - f32::from(right)),
                        c,
                        cx,
                        |view, width, cx| view.resize_sheet_sidebar(Sidebar::Navigation, width, cx),
                    ))
                })
                .when(inspector && right_progress == 1., |workspace| {
                    workspace.child(Sidebar::Inspector.divider(
                        "sheets-inspector-divider",
                        right.into(),
                        MIN_SHEET_TOOLS_WIDTH
                            ..=MAX_SHEET_TOOLS_WIDTH.min(sidebar_space - f32::from(left)),
                        c,
                        cx,
                        |view, width, cx| view.resize_sheet_sidebar(Sidebar::Inspector, width, cx),
                    ))
                })
        };
        col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when(!focused, |layout| {
                layout.child(self.sheet_toolbar(viewport, c, window, cx))
            })
            .child(
                workspace
                    .debug_selector(|| "office-workspace".into())
                    .flex_1()
                    .min_h_0(),
            )
            .child(self.sheet_status_bar(viewport.width, c, cx))
    }

    pub(crate) fn sheet_document_width(&self, width: Pixels) -> Pixels {
        if width < px(COMPACT_DOCK_WIDTH) || self.opened.is_none() {
            return width;
        }
        let left = if self.sheet_navigation_visible(width) {
            1.
        } else {
            0.
        };
        let right = if self.sheet_inspector_visible_at(width) {
            1.
        } else {
            0.
        };
        let widths = self.sheet_sidebar_widths(width, left, right);
        width - widths.navigation * left - widths.inspector * right
    }

    fn sheet_sidebar_widths(&self, width: Pixels, left: f32, right: f32) -> WorkspaceWidths {
        let defaults = WorkspaceWidths::new(width, true, true);
        let preferred = self.sheets.sidebar_widths;
        let budget = f32::from(width) - MIN_SHEET_CANVAS_WIDTH;
        let navigation = preferred
            .navigation
            .unwrap_or_else(|| defaults.navigation.into())
            .min(budget - MIN_SHEET_TOOLS_WIDTH * right)
            .max(MIN_WORKBOOK_WIDTH);
        let inspector = preferred
            .inspector
            .unwrap_or_else(|| defaults.inspector.into())
            .min(budget - navigation * left)
            .max(MIN_SHEET_TOOLS_WIDTH);
        WorkspaceWidths {
            navigation: px(navigation),
            inspector: px(inspector),
        }
    }

    fn resize_sheet_sidebar(&mut self, side: Sidebar, width: Option<f32>, cx: &mut Context<Self>) {
        if self.sheets.sidebar_widths.set(side, width) {
            cx.notify();
        }
    }

    fn sheet_command_error(&self, message: &str, c: Colors, cx: &Context<Self>) -> Div {
        row()
            .debug_selector(|| "sheets-command-error".into())
            .items_start()
            .flex_none()
            .gap_2()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(c.line)
            .bg(c.soft)
            .child(icon("triangle-alert", 16.).mt(px(3.)).text_color(c.danger))
            .child(LiveRegion::new("sheets-command-error-text", message.to_owned())
                .assertive().flex_1().min_w_0().pt(px(3.)).text_xs().text_color(c.fg))
            .child(action_button("sheets-dismiss-error", "Dismiss error", cx.listener(|view, _, _, cx| {
                view.status = None;
                cx.notify();
            })).tool_icon("x", "Dismiss error").size(px(22.)).flex_none())
    }

    fn sheet_toolbar(&self, viewport: Size<Pixels>, c: Colors, w: &Window, cx: &Context<Self>) -> Div {
        use SheetTool::*;

        let width = viewport.width;
        let compact = width < px(860.);
        let direct_edit = width >= px(540.);
        let show_sheet_commands = width >= SHEET_COMMANDS_WIDTH;
        let wide = width >= px(860.);
        let labels = width >= px(1500.);
        let format = SheetFormatting::read(self, c, w, cx);
        let nav = action_button(
            "office-toggle-navigation",
            "Workbook",
            cx.listener(|view, _, w, cx| {
                if view.sheet_navigation_visible(w.viewport_size().width) {
                    view.close_sheet_navigation(w, cx);
                } else {
                    Workbook.invoke(view, w, cx);
                }
            }),
        )
        .tool_icon("panel-left", "Workbook")
        .panel_selected(self.sheet_navigation_visible(width));
        let find = action_button(
            "sheets-find",
            "Find in workbook",
            cx.listener(|view, _, w, cx| {
                view.toggle_sheet_panel(SheetPanel::Find, w, cx);
            }),
        )
        .panel_selected(self.sheet_inspector_visible_at(width) && self.sheets.panel == SheetPanel::Find);
        let find = if labels {
            find.labeled("search", "Find").tip("Find in workbook")
        } else {
            find.tool_icon("search", "Find in workbook")
        };
        let tools = action_button(
            "office-toggle-inspector",
            "All tools",
            cx.listener(|view, _, w, cx| {
                view.toggle_sheet_panel(SheetPanel::Tools, w, cx);
            }),
        )
        .tool_icon("wrench", "All tools · F6 from the grid")
        .panel_selected(self.sheet_inspector_visible_at(width) && self.sheets.panel == SheetPanel::Tools);
        let mut overflow: Vec<&[SheetTool]> = Vec::new();
        if !direct_edit {
            overflow.push(&[Redo]);
        }
        if !show_sheet_commands {
            overflow.push(&[AutoSum]);
        }
        if !labels {
            overflow.push(&[FormatPainter]);
        }
        overflow.push(&[FillDown, FillRight, Clear]);
        overflow.push(&[Cell, Audit]);
        if width < px(390.) {
            overflow.push(&[Workbook]);
        }
        if !self.embedded && !direct_edit {
            overflow.push(&[Save]);
        }
        // A popup built for a different width can expose a stale command list.
        let menu_width = f32::from(width) as u32;
        let more = self.sheet_toolbar_menu(
            Button::new(("sheets-more", menu_width), "More sheet commands")
                .debug_selector(|| "sheets-more".into())
                .tool_icon("ellipsis", "More sheet commands"),
            "More sheet commands",
            overflow,
            format.clone(),
            width,
            cx,
        );
        let merge = show_sheet_commands.then(|| self.sheet_merge_picker(cx));
        let editing = row().child(format.toolbar(viewport, merge)).when(show_sheet_commands, |bar| {
            bar.child(ui::rule(c))
                .child(self.sheet_toolbar_button("sheets-autosum", AutoSum, cx))
        }).when(labels, |bar| {
            bar.child(self.sheet_toolbar_button("sheets-format-painter", FormatPainter, cx)
                .selected(self.sheets.grid.format_painter_active()))
        }).child(div().relative().flex_none().child(more).children(format.color_overflow_popup()));
        let leading = row()
            .when(width >= px(390.), |bar| bar.child(nav).child(ui::rule(c)))
            .child(self.history_button(false, cx))
            .when(direct_edit, |bar| bar.child(self.history_button(true, cx)));
        ui::chrome::align_toolbar(
            ui::chrome::toolbar(compact, c).debug_selector(|| "sheets-toolbar".into()),
            ui::chrome::toolbar_alignment(cx),
            px(4.),
            leading,
            Some(editing),
            row()
                .when(!self.embedded && direct_edit, |bar| {
                    bar.child(self.save_copy(!labels, cx))
                })
                .child(find)
                .child(tools),
            wide.then(|| ui::rule(c)),
        )
    }

    fn sheet_toolbar_button(
        &self,
        id: &'static str,
        tool: SheetTool,
        cx: &Context<Self>,
    ) -> Button {
        let label = tool.label();
        let reason = tool.unavailable_reason(self, cx);
        let tip: SharedString = reason.as_ref().map_or_else(|| label.into(), |reason| format!("{label} · {reason}").into());
        action_button(
            id,
            label,
            cx.listener(move |view, _, w, cx| {
                tool.invoke(view, w, cx);
            }),
        )
        .enabled(tool.enabled(self, cx))
        .when_some(reason, |button, reason| button.description(reason))
        .tool_icon(tool.symbol(), tip)
    }

    fn sheet_merge_picker(&self, cx: &Context<Self>) -> AnyElement {
        let merged = self.selected_merge().is_some();
        let primary = if merged { SheetTool::UnmergeCells } else { SheetTool::MergeCenter };
        let reason = primary.unavailable_reason(self, cx);
        let enabled = reason.is_none();
        let editor = cx.weak_entity();
        let invoke = editor.clone();
        let tip = reason.as_ref().map_or_else(|| primary.label().to_owned(), |reason| {
            format!("{} · {reason}", primary.label())
        });
        flyout::Picker {
            id: "sheets-merge-center",
            trigger: flyout::Trigger::Tool {
                title: SheetTool::MergeCenter.label(),
                tip,
                action: Some(Box::new(move |w, cx| {
                    let _ = invoke.update(cx, |view, cx| primary.invoke(view, w, cx));
                })),
                style: Box::new(move |button| {
                    button.size(px(32.)).child(icon(primary.symbol(), ui::TOOL_ICON_SIZE))
                        .enabled(enabled)
                        .selected(merged)
                        .when_some(reason, |button, reason| button.description(reason))
                }),
            },
            menu: Box::new(move |menu, _, _, cx| Self::sheet_merge_menu(menu, &editor, cx)),
        }.into_any_element()
    }

    fn sheet_merge_menu(menu: PopupMenu, editor: &WeakEntity<Self>, cx: &App) -> PopupMenu {
        let Some(view) = editor.upgrade() else { return menu; };
        let view = view.read(cx);
        SheetTool::MERGE_OPTIONS.into_iter().fold(
            menu.accessibility_label("Merge options").min_w(px(210.)),
            |menu, tool| menu.item(view.sheet_tool_menu_item(tool, editor.clone(), cx)),
        )
    }

    fn sheet_toolbar_menu(
        &self,
        trigger: Button,
        name: &'static str,
        groups: Vec<&'static [SheetTool]>,
        format: SheetFormatting,
        width: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let editor = cx.weak_entity();
        trigger.dropdown_menu(move |mut menu, w, cx| {
            use ui::chrome::{TITLEBAR_HEIGHT, TOOLBAR_HEIGHT};
            let Some(view) = editor.upgrade() else {
                return menu;
            };
            let height = w.viewport_size().height - px(TITLEBAR_HEIGHT + TOOLBAR_HEIGHT + 8.);
            menu = menu
                .accessibility_label(name)
                .check_side(Side::Right)
                .max_h(height.max(px(32.)))
                .scrollable(true);
            menu = format.overflow(width, menu, w, cx);
            if width < SHEET_COMMANDS_WIDTH {
                let merge_editor = editor.clone();
                menu = menu.item(format.wrap_menu_item()).submenu_with_icon(
                    Some(icon(SheetTool::MergeCells.symbol(), 16.)), "Merge", w, cx,
                    move |menu, _, cx| Self::sheet_merge_menu(menu, &merge_editor, cx),
                ).separator();
            }
            let view = view.read(cx);
            for (index, group) in groups.iter().enumerate() {
                if index != 0 {
                    menu = menu.separator();
                }
                for &tool in *group {
                    menu = menu.item(view.sheet_tool_menu_item(tool, editor.clone(), cx));
                }
            }
            menu
        })
    }

    fn sheet_tool_menu_item(&self, tool: SheetTool, editor: WeakEntity<Self>, cx: &App) -> PopupMenuItem {
        let label = tool.label();
        let reason = tool.unavailable_reason(self, cx);
        let item = if SheetTool::MERGE_OPTIONS.contains(&tool) {
            PopupMenuItem::element(move |_, _| {
                div()
                    .flex_1()
                    .debug_selector(|| label.to_owned())
                    .child(label)
            })
            .accessibility_label(label)
            .when_some(reason, |item, reason| {
                item.unavailable_warning(
                    reason,
                    icon("triangle-alert", 14.).text_color(cx.theme().warning),
                )
            })
        } else {
            match reason {
                Some(reason) => {
                    let accessible = format!("{label}. {reason}");
                    PopupMenuItem::element(move |_, _| {
                        col().w(px(225.)).py_1().debug_selector(|| label.to_owned())
                            .child(label)
                            .child(div().text_xs().child(reason.clone()))
                    }).accessibility_label(accessible)
                }
                None => PopupMenuItem::new(label),
            }
        };
        item.icon(icon(tool.symbol(), 16.))
            .disabled(!tool.enabled(self, cx))
            .on_click(move |_, w, cx| {
                let _ = editor.update(cx, |view, cx| tool.invoke(view, w, cx));
            })
    }

    pub(super) fn sync_sheet_input_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.kind != Kind::Workbook {
            return;
        }
        let wrap = if self.sheets.grid.inline_active()
            && let Some(Target::Cell(sheet, row, column)) = self.selection
        {
            self.workbook_session()
                .and_then(|book| book.resolved_cell_style(sheet, row, column))
                .is_some_and(|style| style.alignment.wrap_text)
        } else {
            true
        };
        if self.sheets.input_wrap != wrap {
            self.sheets.input_wrap = wrap;
            self.input.update(cx, |input, cx| input.set_soft_wrap(wrap, window, cx));
        }
    }

    fn set_formula_bar_height(&mut self, height: Pixels, cx: &mut Context<Self>) {
        let height = height.max(FORMULA_BAR_MIN);
        if height != self.sheets.formula_bar_height {
            self.sheets.formula_bar_height = height;
            if height > FORMULA_BAR_MIN && self.sheets.formula_resize_origin.is_none() {
                self.sheets.formula_expanded_height = height;
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_formula_bar(&mut self, cx: &mut Context<Self>) {
        let height = if self.sheets.formula_bar_height > FORMULA_BAR_MIN {
            FORMULA_BAR_MIN
        } else {
            self.sheets.formula_expanded_height
        };
        self.set_formula_bar_height(height, cx);
    }

    fn finish_formula_bar_resize(&mut self, cx: &mut Context<Self>) {
        if self.sheets.formula_resize_origin.take().is_some() {
            let height = self.sheets.formula_bar_height;
            if height > FORMULA_BAR_MIN {
                self.sheets.formula_expanded_height = height;
            }
            cx.notify();
        }
    }

    fn begin_formula_bar_resize(
        &mut self,
        start: Point<Pixels>,
        touch: bool,
        cx: &mut Context<Self>,
    ) {
        self.sheets.formula_resize_origin = Some(FormulaResize {
            start_y: start.y,
            height: self.sheets.formula_bar_height,
            touch_origin: touch.then_some(start),
        });
        cx.notify();
    }

    fn formula_bar_divider(
        &self,
        border: Rgba,
        c: Colors,
        w: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let focus = &self.sheets.formula_resize_focus;
        let active = self.sheets.formula_resize_origin.is_some()
            || (focus.is_focused(w) && w.last_input_was_keyboard());
        let highlight = if ui::theme::contrast_ratio(c.ring, c.bg) >= 3. {
            c.ring
        } else {
            c.fg
        };
        let move_drag = cx.listener(|view, event: &MouseMoveEvent, _, cx| {
            if let Some(drag) = view
                .sheets
                .formula_resize_origin
                .filter(|drag| drag.touch_origin.is_none())
            {
                if event.pressed_button == Some(MouseButton::Left) {
                    view.set_formula_bar_height(drag.height + event.position.y - drag.start_y, cx);
                    cx.stop_propagation();
                } else {
                    view.finish_formula_bar_resize(cx);
                }
            }
        });
        let end_drag = cx.listener(|view, event: &MouseUpEvent, _, cx| {
            if let Some(drag) = view
                .sheets
                .formula_resize_origin
                .filter(|drag| drag.touch_origin.is_none())
                && event.button == MouseButton::Left
            {
                view.set_formula_bar_height(drag.height + event.position.y - drag.start_y, cx);
                view.finish_formula_bar_resize(cx);
                cx.stop_propagation();
            }
        });
        let exit =
            cx.listener(|view, _: &MouseExitEvent, _, cx| view.finish_formula_bar_resize(cx));
        let touch_drag = cx.listener(|view, event: &TouchDragEvent, w, cx| {
            if event.phase == TouchPhase::Started {
                view.begin_formula_bar_resize(event.start_position, true, cx);
                w.prevent_default();
            }
            if let Some(drag) = view
                .sheets
                .formula_resize_origin
                .filter(|drag| drag.touch_origin == Some(event.start_position))
            {
                let height = if event.phase == TouchPhase::Cancelled {
                    drag.height
                } else {
                    drag.height + event.position.y - drag.start_y
                };
                view.set_formula_bar_height(height, cx);
                if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    view.finish_formula_bar_resize(cx);
                }
                cx.stop_propagation();
            }
        });
        let tracker = canvas(
            |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, w, _| {
                // Track the pointer across the worksheet and side panels after a border press.
                w.on_mouse_event(move |event, phase, w, cx| {
                    if phase.capture() {
                        move_drag(event, w, cx);
                    }
                });
                w.on_mouse_event(move |event, phase, w, cx| {
                    if phase.capture() {
                        end_drag(event, w, cx);
                    }
                });
                w.on_mouse_event(move |event, phase, w, cx| {
                    if phase.capture() {
                        exit(event, w, cx);
                    }
                });
                w.on_mouse_event(move |event: &TouchDragEvent, phase, w, cx| {
                    if phase.bubble()
                        && (event.phase != TouchPhase::Started
                            || (!w.default_prevented()
                                && hitbox.is_hovered_at(event.start_position, w)))
                    {
                        touch_drag(event, w, cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let increase = cx.weak_entity();
        let decrease = increase.clone();

        div()
            .id("sheets-formula-resize")
            .debug_selector(|| "sheets-formula-resize".into())
            .role(Role::Splitter)
            .aria_label("Formula bar height")
            .aria_description("Drag the bottom border or use the Up and Down arrow keys.")
            .aria_orientation(Orientation::Horizontal)
            .aria_numeric_value(f64::from(f32::from(self.sheets.formula_bar_height)))
            .aria_min_numeric_value(f64::from(f32::from(FORMULA_BAR_MIN)))
            .aria_numeric_value_step(f64::from(f32::from(FORMULA_BAR_STEP)))
            .track_focus(focus)
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(FORMULA_BAR_PADDING)
            .block_mouse_except_scroll()
            .cursor(CursorStyle::ResizeUpDown)
            .group("formula-bar-border")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, w, cx| {
                    view.begin_formula_bar_resize(event.position, false, cx);
                    w.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, w, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let height = view.sheets.formula_bar_height;
                let next = match event.keystroke.key.as_str() {
                    "up" => height - FORMULA_BAR_STEP,
                    "down" => height + FORMULA_BAR_STEP,
                    "home" => FORMULA_BAR_MIN,
                    _ => return,
                };
                view.set_formula_bar_height(next, cx);
                w.prevent_default();
                cx.stop_propagation();
            }))
            .on_a11y_action(AccessibleAction::Increment, move |_, _, cx| {
                let _ = increase.update(cx, |view, cx| {
                    view.set_formula_bar_height(
                        view.sheets.formula_bar_height + FORMULA_BAR_STEP,
                        cx,
                    );
                });
            })
            .on_a11y_action(AccessibleAction::Decrement, move |_, _, cx| {
                let _ = decrease.update(cx, |view, cx| {
                    view.set_formula_bar_height(
                        view.sheets.formula_bar_height - FORMULA_BAR_STEP,
                        cx,
                    );
                });
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .debug_selector(|| "sheets-formula-resize-line".into())
                    .when(active, |line| line.h(px(3.)).bg(highlight))
                    .when(!active, |line| {
                        line.h(px(1.))
                            .bg(border)
                            .group_hover("formula-bar-border", |style| style.bg(c.muted))
                    }),
            )
            .child(tracker)
    }

    fn sheet_formula_bar(
        &self,
        width: Pixels,
        c: Colors,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let can_navigate = !self.busy() && self.tab_count() > 0;
        let editable = self.can_edit_cell_formula();
        let inline_active = self.sheets.grid.inline_active();
        let input = self.input.read(cx);
        let input_focused = input.focus_handle(cx).is_focused(window);
        let active_edit = editable && self.editing_cell(window, cx);
        let functions_open = self.sheet_inspector_visible_at(window.viewport_size().width)
            && self.sheets.panel == SheetPanel::Functions;
        let confirm_green = rgb(if c.dark { 0x4ade80 } else { 0x15803d });
        let bar_height = self.sheets.formula_bar_height;
        let expanded = bar_height > FORMULA_BAR_MIN;
        let field_height = bar_height - FORMULA_BAR_PADDING * 2.;
        let field_border = c.controls.border;
        let bar_bg = if c.dark { c.bg } else { rgb(0xffffff) };
        let border_color = if c.dark { c.line } else { rgb(0xd4d4d4) };
        let max_name_width = (width - FORMULA_BAR_WIDTH_RESERVE).max(NAME_BOX_MIN_WIDTH);
        let name_width = self
            .sheets
            .name_box_width
            .unwrap_or_else(|| {
                let address_width = if let Some(Target::Cell(_, row, column)) = self.selection {
                    let address_len = column_label(column).len() + (row + 1).ilog10() as usize + 1;
                    px(28. + address_len as f32 * 7.)
                } else {
                    NAME_BOX_MIN_WIDTH
                };
                (width - px(260.))
                    .clamp(NAME_BOX_MIN_WIDTH, px(96.))
                    .max(address_width)
            })
            .min(max_name_width);
        let name_focused = self.go_to.read(cx).focus_handle(cx).is_focused(window);

        let ranges_editor = cx.weak_entity();
        let name_dropdown = Button::new("sheets-name-box-menu", "Named ranges")
            .debug_selector(|| "sheets-name-box-menu".into())
            .segment(SegmentEdge::Right, FORMULA_FIELD_RADIUS)
            .w(px(18.))
            .h(px(22.))
            .child(icon("chevron-down", 12.))
            .tip("Named ranges")
            .flex_none()
            .enabled(can_navigate)
            .dropdown_menu(move |mut menu, _, cx| {
                menu = menu.accessibility_label("Named ranges");
                let Some(view) = ranges_editor.upgrade() else {
                    return menu;
                };
                let ranges = view
                    .read(cx)
                    .workbook_session()
                    .map_or_else(Vec::new, |book| book.named_ranges().to_vec());
                if ranges.is_empty() {
                    return menu.item(PopupMenuItem::new("No named ranges").disabled(true));
                }
                for range in ranges {
                    let editor = ranges_editor.clone();
                    let (first, last) = (range.first_cell, range.last_cell);
                    menu = menu.item(PopupMenuItem::new(range.name).on_click(move |_, w, cx| {
                        let _ = editor.update(cx, |view, cx| view.go_to_range(first, last, w, cx));
                    }));
                }
                menu
            });

        let resize_name_box = move |view: &mut Self, x: Pixels, cx: &mut Context<Self>| {
            if let Some((start_x, start_width)) = view.sheets.name_box_drag_origin {
                let width = (start_width + x - start_x).clamp(NAME_BOX_MIN_WIDTH, max_name_width);
                let current = view
                    .sheets
                    .name_box_width
                    .unwrap_or(name_width)
                    .min(max_name_width);
                if width != current {
                    view.sheets.name_box_width = Some(width);
                    cx.notify();
                }
            }
        };
        let editor = cx.weak_entity();
        // The shared handle's grab area extends into the gaps beside this line.
        let name_box_divider = div()
            .relative()
            .w(px(1.))
            .h(px(16.))
            .mt(px(4.))
            .flex_none()
            .child(
                resize_handle("sheets-name-box-resize", Axis::Horizontal)
                    .debug_selector(|| "sheets-name-box-resize".into())
                    .with_appearance(Rc::new(move |handle, _, _| {
                        let color = if handle.state() == ResizeHandleState::Idle {
                            border_color
                        } else {
                            c.ring
                        };
                        Some(div().size_full().bg(color).into_any_element())
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, event: &MouseDownEvent, _, _| {
                            view.sheets.name_box_drag_origin = Some((event.position.x, name_width));
                        }),
                    )
                    .on_drag(NameBoxDrag, move |_, _, w, cx| {
                        let _ = editor.update(cx, |view, cx| {
                            resize_name_box(view, w.mouse_position().x, cx);
                        });
                        cx.new(|_| NameBoxDrag)
                    })
                    .on_drag_move(cx.listener(
                        move |view, event: &DragMoveEvent<NameBoxDrag>, _, cx| {
                            resize_name_box(view, event.event.position.x, cx);
                            cx.stop_propagation();
                        },
                    )),
            );
        let toggle_label = if expanded {
            "Collapse formula bar"
        } else {
            "Expand formula bar"
        };
        let toggle = action_button(
            "sheets-formula-expand",
            toggle_label,
            cx.listener(|view, _, _, cx| view.toggle_formula_bar(cx)),
        )
        .debug_selector(|| "sheets-formula-expand".into())
        .expanded(expanded)
        .segment(SegmentEdge::Right, FORMULA_FIELD_RADIUS)
        .w(px(24.))
        .h(px(22.))
        .flex_none()
        .child(icon(
            if expanded {
                "sort-ascending"
            } else {
                "sort-descending"
            },
            14.,
        ))
        .tip(toggle_label);

        row()
            .relative()
            .debug_selector(|| "sheets-formula-bar".into())
            .h(bar_height)
            .px(px(4.))
            .py(FORMULA_BAR_PADDING)
            .gap(px(4.))
            .flex_none()
            .items_start()
            .bg(bar_bg)
            .child(
                row()
                    .relative()
                    .debug_selector(|| "sheets-formula-name".into())
                    .h(px(24.))
                    .w(name_width)
                    .flex_none()
                    .items_center()
                    .squircle_frame(
                        FORMULA_FIELD_RADIUS,
                        c.controls.background,
                        if name_focused { c.ring } else { field_border },
                    )
                    .child(
                        div().flex_1().min_w_0().child(ui::input_height(
                            Input::new(&self.go_to)
                                .appearance(false)
                                .xsmall()
                                .px(px(5.))
                                .aria_label("Cell address or named range")
                                .disabled(!can_navigate),
                            px(22.),
                        )),
                    )
                    .child(name_dropdown),
            )
            .child(name_box_divider)
            .child(
                row()
                    .h(px(24.))
                    .gap(px(1.))
                    .flex_none()
                    .items_center()
                    .child(
                        action_button(
                            "office-revert",
                            "Cancel",
                            cx.listener(|view, _, w, cx| {
                                view.revert_draft(w, cx);
                                view.sheets.grid.focus(w, cx);
                            }),
                        )
                        .tip("Cancel")
                        .plain()
                        .text_color(c.danger)
                        .size(px(22.))
                        .flex_none()
                        .child(
                            Icon::default()
                                .data(include_bytes!("../../assets/formula-cancel.svg"))
                                .size(px(16.))
                                .flex_none(),
                        )
                        .enabled(active_edit),
                    )
                    .child(
                        action_button(
                            "office-apply",
                            "Enter",
                            cx.listener(|view, _, w, cx| {
                                view.apply_input(w, cx);
                                view.sheets.grid.focus(w, cx);
                            }),
                        )
                        .tip("Enter")
                        .plain()
                        .text_color(confirm_green)
                        .size(px(22.))
                        .flex_none()
                        .child(
                            Icon::default()
                                .data(include_bytes!("../../assets/formula-apply.svg"))
                                .size(px(16.))
                                .flex_none(),
                        )
                        .enabled(active_edit),
                    )
                    .child(
                        action_button(
                            "sheets-insert-function",
                            SheetTool::Functions.label(),
                            cx.listener(|view, _, w, cx| {
                                view.toggle_sheet_panel(SheetPanel::Functions, w, cx);
                            }),
                        )
                        .tip(SheetTool::Functions.label())
                        .debug_selector(|| "sheets-insert-function".into())
                        .panel_selected(functions_open)
                        .plain()
                        .when(functions_open, |btn| {
                            btn.rounded(ui::surface::CONTROL).bg(c.fg.alpha(0.11))
                        })
                        .size(px(22.))
                        .flex_none()
                        .child(
                            Icon::default()
                                .data(include_bytes!("../../assets/formula-functions.svg"))
                                .w(px(18.))
                                .h(px(20.))
                                .flex_none(),
                        ),
                    ),
            )
            .child(
                row()
                    .relative()
                    .debug_selector(|| "sheets-formula-field".into())
                    .flex_1()
                    .min_w_0()
                    .h(field_height)
                    .items_start()
                    .squircle_frame(
                        FORMULA_FIELD_RADIUS,
                        c.controls.background,
                        if input_focused { c.ring } else { field_border },
                    )
                    .child(if inline_active {
                        let draft = StyledText::new(input.value().to_string()).with_highlights(
                            input.decorations().iter().enumerate().map(|(index, decoration)| {
                                let style = HighlightStyle {
                                    color: Some(reference_text_color(index, c.dark).into()),
                                    ..decoration.style
                                };
                                (decoration.range.clone(), style)
                            }),
                        );
                        action_button(
                            "sheets-focus-formula",
                            "Edit in formula bar",
                            cx.listener(|view, _, w, cx| {
                                if view.can_edit_cell_formula() {
                                    // Move the shared editor without replacing its draft or selection.
                                    view.sheets.grid.finish_edit();
                                    view.input.update(cx, |input, cx| input.focus(w, cx));
                                    cx.notify();
                                }
                            }),
                        )
                        .debug_selector(|| "sheets-focus-formula".into())
                        .plain()
                        .enabled(editable)
                        .flex_1()
                        .min_w_0()
                        .h(field_height - px(2.))
                        .items_start()
                        .justify_start()
                        .px(px(6.))
                        .py(px(3.))
                        .text_size(px(12.))
                        .child(div().min_w_0().truncate().child(draft))
                        .into_any_element()
                    } else {
                        div().flex_1().min_w_0().child(
                            Textarea::new(&self.input)
                                .appearance(false)
                                .aria_label("Formula or cell value")
                                .xsmall()
                                .text_size(px(12.))
                                .h(field_height - px(2.))
                                .disabled(!editable),
                        )
                        .into_any_element()
                    })
                    .child(
                        div()
                            .flex_none()
                            .border_l_1()
                            .border_color(field_border)
                            .when(expanded, |segment| segment.border_b_1())
                            .child(toggle),
                    ),
            )
            .child(self.formula_bar_divider(border_color, c, window, cx))
    }

    fn sheet_navigator(
        &self,
        width: Pixels,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let matches = self.navigator_matches(cx);
        let book = self.workbook_session();
        let displayed_sheet = self.displayed_sheet();
        let empty = matches.sheets.is_empty() && matches.ranges.is_empty();
        let panel = col()
            .debug_selector(|| "office-navigation-panel".into())
            .w(width)
            .flex_none()
            .min_h_0()
            .bg(c.bg)
            .border_r_1()
            .border_color(c.line)
            .child(self.sheet_heading("Workbook", true, c, cx))
            .when(book.is_some_and(|book| book.has_external_workbooks()), |panel| {
                panel.child(action_button("sheets-workbook-links", "Workbook links",
                    cx.listener(|view, _, w, cx| view.show_workbook_links(w, cx)))
                    .debug_selector(|| "sheets-workbook-links".into()).labeled("link", "Workbook links"))
            })
            .child(
                div()
                    .debug_selector(|| "sheets-navigator-input".into())
                    .px(NAVIGATION_GUTTER - px(ui::FIELD_GUTTER))
                    .child(ui::compact_field(&self.sheets.navigation_query, |input| {
                        Self::sheet_search_input(input, "Find sheets or named ranges", c)
                    })),
            );
        Self::navigator_key_handlers(panel, cx)
            .child(
                col()
                    .id("sheets-navigator-items")
                    .overflow_y_scroll()
                    .track_scroll(&self.sheets.navigation_scroll)
                    .min_h_0()
                    .flex_1()
                    .px(NAVIGATION_GUTTER)
                    .pb_2()
                    .when(empty, |items| {
                        items.child(
                            div()
                                .debug_selector(|| "sheets-navigator-empty".into())
                                .px_2()
                                .py_3()
                                .text_sm()
                                .text_color(c.muted)
                                .child("No matching sheets or named ranges."),
                        )
                    })
                    .when(!matches.sheets.is_empty(), |items| {
                        items.child(Self::navigator_caption("sheets-navigator-sheets", "Sheets", c))
                    })
                    .children(matches.sheets.into_iter().map(|(index, name)| {
                        let current = displayed_sheet == index;
                        let color = book.and_then(|book| book.sheet_tab_color(index)).map(rgb);
                        self.navigator_row(NavigatorTarget::Sheet(index), name, c, cx)
                            .h(px(29.))
                            .selected(current)
                            .tip(name.to_owned())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c.fg)
                                    .when(current, |label| label.font_weight(FontWeight::SEMIBOLD))
                                    .child(name.to_owned()),
                            )
                            .when(current, |button| {
                                button.child(
                                    div()
                                        .debug_selector(|| "sheets-navigator-current".into())
                                        .absolute()
                                        .left(px(2.))
                                        .top(px(6.))
                                        .bottom(px(6.))
                                        .w(px(2.))
                                        .rounded(px(1.))
                                        .bg(c.accent),
                                )
                            })
                            .when_some(color, |button, color| {
                                let surface = if current { c.tint } else { c.bg };
                                button.child(
                                    div()
                                        .debug_selector(move || format!("sheets-navigator-swatch-{index}"))
                                        .flex_none()
                                        .size(px(8.))
                                        .rounded(px(2.))
                                        .bg(color)
                                        .when(ui::theme::contrast_ratio(color, surface) < 3., |swatch| {
                                            swatch.border_1().border_color(c.muted)
                                        }),
                                )
                            })
                    }))
                    .when(!matches.ranges.is_empty(), |items| {
                        items.child(Self::navigator_caption(
                            "sheets-navigator-ranges",
                            "Named ranges",
                            c,
                        ))
                    })
                    .children(matches.ranges.into_iter().map(|range| {
                        let index = range.index;
                        self.navigator_row(NavigatorTarget::Range(index), range.name, c, cx)
                            .h(px(41.))
                            .description(range.destination.clone())
                            .tip(format!("{} · {}", range.name, range.destination))
                            .child(
                                col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(range.name.to_owned()))
                                    .child(
                                        div()
                                            .debug_selector(move || format!("sheets-navigator-range-destination-{index}"))
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(c.muted)
                                            .child(range.destination),
                                    ),
                            )
                    })),
            )
    }

    fn navigator_row(
        &self,
        target: NavigatorTarget,
        name: &str,
        c: Colors,
        cx: &Context<Self>,
    ) -> Button {
        let (id, kind, index) = match target {
            NavigatorTarget::Sheet(index) => ("sheets-navigator-tab", "sheet", index),
            NavigatorTarget::Range(index) => ("sheets-navigator-range", "range", index),
        };
        action_button(
            (id, index),
            name.to_owned(),
            cx.listener(move |view, _, w, cx| view.open_navigator_target(target, w, cx)),
        )
        .debug_selector(move || format!("{id}-{index}"))
        .relative()
        .px(NAVIGATION_ROW_INSET)
        .gap(px(6.))
        .justify_start()
        .text_size(px(13.))
        .text_color(c.fg)
        .enabled(!self.busy())
        .when(self.sheets.navigation_highlight == Some(target), |button| {
            button.child(
                div()
                    .absolute()
                    .inset_0()
                    .debug_selector(move || format!("sheets-navigator-highlight-{kind}-{index}"))
                    .child(ui::surface::outline(ui::surface::CONTROL, px(1.5), c.ring).inset_0()),
            )
        })
    }

    fn navigator_caption(id: &'static str, label: &'static str, c: Colors) -> Div {
        Self::group_caption(label, c)
            .debug_selector(move || id.into())
            .px(px(1.) + NAVIGATION_ROW_INSET)
            .pt(px(10.))
    }

    fn group_caption(label: &'static str, c: Colors) -> Div {
        div()
            .px_2()
            .pt_2()
            .pb_1()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c.muted)
            .child(label)
    }

    fn sheet_heading(
        &self,
        title: &'static str,
        navigation: bool,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let id = if navigation {
            "sheets-close-workbook"
        } else {
            "sheets-close-sidebar"
        };
        let root = matches!(self.sheets.panel, SheetPanel::Tools | SheetPanel::Cell);
        row()
            .h(px(if navigation { 40. } else { INSPECTOR_HEADER_HEIGHT }))
            .flex_none()
            .pl_3()
            .pr_2()
            .when(navigation, |header| {
                header.pl(NAVIGATION_GUTTER + NAVIGATION_ROW_INSET + px(1.))
                    .pr(NAVIGATION_GUTTER)
                    .text_size(px(14.))
            })
            .when(!navigation, |header| {
                header.pl(px(if root { 15. } else { 7. })).pr(px(10.)).gap(px(4.))
            })
            .when(!navigation && !root, |header| {
                header.child(
                    action_button(
                        "sheets-back-to-tools",
                        "Back to all tools",
                        cx.listener(|view, _, w, cx| {
                            if view.sheets.panel == SheetPanel::DocumentProperties {
                                view.back_from_sheet_document_properties(w, cx);
                            } else {
                                view.open_sheet_panel(SheetPanel::Tools, w, cx);
                            }
                        }),
                    )
                    .tool_icon("chevron-left", "Back to all tools"),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(!navigation, |title| title.text_size(px(15.)).line_height(relative(1.4)))
                    .child(title),
            )
            .when(!navigation && root, |header| {
                let (target, label, symbol) = if self.sheets.panel == SheetPanel::Tools {
                    (SheetPanel::Cell, "Properties", "sliders-horizontal")
                } else {
                    (SheetPanel::Tools, "All tools", "layout-grid")
                };
                header.child(
                    action_button(
                        "sheets-panel-catalog-switch",
                        label,
                        cx.listener(move |view, _, w, cx| view.open_sheet_panel(target, w, cx)),
                    )
                    .outline()
                    .text_size(px(12.))
                    .h(px(28.))
                    .px(px(6.))
                    .gap(px(5.))
                    .child(icon(symbol, 13.))
                    .child(label),
                )
            })
            .child(
                action_button(
                    id,
                    "Close sidebar",
                    cx.listener(move |view, _, w, cx| {
                        if navigation {
                            view.close_sheet_navigation(w, cx);
                        } else {
                            view.close_sheet_inspector(w, cx);
                        }
                    }),
                )
                .tool_icon("x", "Close sidebar")
                .size(px(24.))
                .text_color(c.muted),
            )
    }

    fn sheet_search_field(input: &Entity<InputState>, label: &'static str, c: Colors) -> Div {
        ui::field(input, false, |input| Self::sheet_search_input(input, label, c))
    }

    fn sheet_search_input(input: Input, label: &'static str, c: Colors) -> Input {
        ui::input_height(
            input
                .aria_label(label)
                .text_size(ui::SEARCH_TEXT_SIZE)
                .cleanable(true)
                .prefix(icon("search", 16.).text_color(c.muted)),
            px(32.),
        )
    }

    fn sheet_inspector(&self, width: Pixels, c: Colors, w: &Window, cx: &Context<Self>) -> Div {
        let title = match self.sheets.panel {
            SheetPanel::Tools => "All tools",
            SheetPanel::Find => "Find",
            SheetPanel::Audit => "Formula Audit",
            SheetPanel::Functions => self.sheets.function_category.map_or(
                "Function Library", formula_tools::FunctionCategory::label,
            ),
            SheetPanel::Cell => "Properties",
            SheetPanel::DocumentProperties => self.sheet_document_properties_title(),
            SheetPanel::Comments => "Comments",
            SheetPanel::Watch => "Watch Window",
            SheetPanel::Trace => "Formula Trace",
        };
        col()
            .debug_selector(|| "office-properties-panel".into())
            .w(width)
            .flex_none()
            .min_h_0()
            .bg(c.bg)
            .border_l_1()
            .border_color(c.line)
            .child(self.sheet_heading(title, false, c, cx))
            .when_some(self.sheets.panel.search_prompt(), |panel, prompt| {
                let query = if self.sheets.panel == SheetPanel::Tools {
                    &self.sheets.tools_query
                } else {
                    &self.sheets.query
                };
                panel.child(Self::sheet_search_field(query, prompt, c))
            })
            .child(
                col()
                    .id(("sheets-inspector-items", self.sheets.panel as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(9.))
                    .pb(px(16.))
                    .child(match self.sheets.panel {
                        SheetPanel::Tools => self.sheet_tools(c, w, cx),
                        SheetPanel::Find | SheetPanel::Audit => self.sheet_results(c, cx),
                        SheetPanel::Cell => self.sheet_properties(c, w, cx),
                        SheetPanel::Functions => self.sheet_functions(c, cx),
                        SheetPanel::DocumentProperties => self.sheet_document_properties(c, cx),
                        SheetPanel::Comments => self.sheet_review_comments(c, cx),
                        SheetPanel::Watch => self.sheet_watch_window(c, cx),
                        SheetPanel::Trace => self.sheet_formula_trace_results(c, cx),
                    }),
            )
    }

    fn sheet_functions(&self, c: Colors, cx: &Context<Self>) -> Div {
        let list = col().debug_selector(|| "sheets-functions".into());
        let Ok(catalog) = skaf_sheets_engine::function_library() else {
            return list.child(
                div()
                    .p_2()
                    .text_color(c.danger)
                    .child("The function library could not be loaded."),
            );
        };
        let query = self.sheets.query.read(cx).value().trim().to_lowercase();
        let mut matches = catalog
            .iter()
            .enumerate()
            .filter_map(|(i, function)| {
                let order = self.sheets.function_category.map_or(Some(0), |category| {
                    category.rank(function, &self.sheets.recent_functions)
                })?;
                let name = function.name.to_lowercase();
                let rank = if name.starts_with(&query) {
                    0
                } else if name.contains(&query) {
                    1
                } else if function.category.to_lowercase().contains(&query)
                    || function.description.to_lowercase().contains(&query)
                {
                    2
                } else {
                    return None;
                };
                Some((rank, order, i, function))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(rank, order, _, function)| (*rank, *order, function.name.as_str()));
        let total = matches.len();
        let showing = total.min(self.sheets.visible_functions);
        let caption = match total {
            0 if query.is_empty() && self.sheets.function_category == Some(formula_tools::FunctionCategory::Recent) => {
                "Functions you insert from the library appear here.".into()
            }
            0 => "No matching functions.".into(),
            1 => "1 function".into(),
            n if n > showing => format!("Showing {showing} of {n} functions"),
            n => format!("{n} functions"),
        };
        list.child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(c.muted)
                .child(caption),
        )
        .children(matches.into_iter().take(showing).map(|(_, _, i, function)| {
            let expanded = self.sheets.expanded_function == Some(i);
            let button = action_button(
                ("sheets-function", i),
                function.name.clone(),
                cx.listener(move |view, _, _, cx| {
                    view.sheets.expanded_function =
                        (view.sheets.expanded_function != Some(i)).then_some(i);
                    cx.notify();
                }),
            )
            .debug_selector(move || format!("sheets-function-{}", function.name))
            .expanded(expanded)
            .w_full()
            .h(px(32.))
            .gap(px(7.))
            .px_2()
            .justify_start()
            .child(
                icon(
                    if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                )
                .text_color(c.muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(function.name.clone()),
            )
            .child(
                div()
                    .max_w(relative(0.44))
                    .truncate()
                    .text_xs()
                    .text_color(c.muted)
                    .child(function.category.clone()),
            );
            col().child(button).when(expanded, |entry| {
                entry.child(
                    col()
                        .debug_selector(|| "sheets-function-details".into())
                        .gap_2()
                        .p_2()
                        .mb_1()
                        .rounded(px(5.))
                        .bg(c.soft)
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(function.signature.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(c.muted)
                                .child(function.description.clone()),
                        )
                        .child(
                            action_button(
                                ("sheets-insert-catalog-function", i),
                                "Insert Function",
                                cx.listener(move |view, _, w, cx| {
                                    view.insert_sheet_function(&function.name, w, cx);
                                }),
                            )
                            .debug_selector(|| "sheets-insert-catalog-function".into())
                            .labeled("plus", "Insert Function")
                            .justify_start()
                            .enabled(self.can_edit_selected_cell() && !self.draft_changed(cx)),
                        )
                        .child(
                            action_button(
                                ("sheets-copy-function", i),
                                "Copy syntax",
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        function.signature.clone(),
                                    ));
                                },
                            )
                            .labeled("copy", "Copy syntax")
                            .justify_start(),
                        ),
                )
            })
        }))
        .when(showing < total, |list| {
            list.child(
                action_button(
                    "sheets-show-more-functions",
                    "Show more functions",
                    cx.listener(|view, _, _, cx| {
                        view.sheets.visible_functions += FUNCTION_PAGE;
                        cx.notify();
                    }),
                )
                .labeled("chevron-down", "Show more functions")
                .justify_start(),
            )
        })
    }

    fn sheet_properties(&self, c: Colors, w: &Window, cx: &Context<Self>) -> Div {
        let format = SheetFormatting::read(self, c, w, cx);
        section_list()
            .child(self.sheet_cell_properties(c, cx))
            .children(format.property_groups().map(|(id, title, items)| {
                self.sheet_tool_section(id, title, "", items, cx)
            }))
    }

    fn sheet_tool_section(
        &self,
        id: &'static str,
        title: &'static str,
        query: &str,
        items: Div,
        cx: &Context<Self>,
    ) -> Div {
        let header = action_button(id, title, cx.listener(move |view, _, _, cx| {
            if !view.sheets.collapsed_groups.remove(id) {
                view.sheets.collapsed_groups.insert(id);
            }
            cx.notify();
        }));
        property_section(
            header,
            title,
            !query.is_empty() || !self.sheets.collapsed_groups.contains(id),
            div().child(items.id(format!("{id}-items"))),
        )
    }

    fn sheet_cell_properties(&self, c: Colors, cx: &Context<Self>) -> Div {
        if let Some(formula) = self.selection.and_then(|target| self.formula(target)) {
            return self.formula_bar(formula, c);
        }
        let active = matches!(self.selection, Some(Target::Cell(..))) && !self.busy();
        col()
            .child(Self::group_caption("Cell type", c))
            .children(CELL_TYPES.into_iter().map(|(kind, label, id)| {
                action_button(
                    id,
                    label,
                    cx.listener(move |view, _, _, cx| {
                        view.draft.kind = kind;
                        cx.notify();
                    }),
                )
                .labeled("", label)
                .justify_start()
                .panel_selected(self.draft.kind == kind)
                .enabled(active)
            }))
            .when(active && self.draft_changed(cx), |panel| {
                panel.child(
                    row()
                        .justify_end()
                        .gap_1()
                        .mt_2()
                        .child(
                            action_button(
                                "sheets-cell-revert",
                                "Revert",
                                cx.listener(|view, _, w, cx| view.revert_draft(w, cx)),
                            )
                            .labeled("", "Revert"),
                        )
                        .child(
                            action_button(
                                "sheets-cell-apply",
                                "Apply",
                                cx.listener(|view, _, w, cx| view.apply_input(w, cx)),
                            )
                            .labeled("check", "Apply"),
                        ),
                )
            })
    }

    fn sheet_results(&self, c: Colors, cx: &Context<Self>) -> Div {
        let audit = self.sheets.panel == SheetPanel::Audit;
        let query = self.sheets.query.read(cx).value();
        let results = self.sheets.search.results();
        let status = if let Some(kind) = self.sheets.search.pending_kind() {
            if kind == SheetSearchKind::Audit {
                "Checking formulas…".to_owned()
            } else {
                "Searching…".to_owned()
            }
        } else if !audit && query.trim().is_empty() {
            "Search values and formulas across all sheets.".to_owned()
        } else if results.is_empty() {
            if audit {
                "No formula issues found.".to_owned()
            } else {
                "No matches.".to_owned()
            }
        } else if results.len() > MATCH_LIMIT {
            format!("Showing the first {MATCH_LIMIT} results.")
        } else {
            format!("{} results", results.len())
        };
        col()
            .when(audit, |panel| {
                panel
                    .child(
                        action_button(
                            "sheets-refresh-audit",
                            "Refresh formula audit",
                            cx.listener(|view, _, w, cx| view.search_workbook(w, cx)),
                        )
                        .labeled("rotate-ccw", "Refresh")
                        .justify_start(),
                    )
                    .when_some(
                        self.selection.and_then(|target| self.formula(target)),
                        |panel, formula| panel.child(self.formula_bar(formula, c)),
                    )
            })
            .child(
                div()
                    .px_1()
                    .py_1()
                    .text_xs()
                    .text_color(c.muted)
                    .child(status),
            )
            .children(
                results
                    .iter()
                    .take(MATCH_LIMIT)
                    .enumerate()
                    .map(|(i, &(pos, ref snippet))| {
                        let name = self
                            .workbook_session()
                            .and_then(|book| book.sheet_names().get(pos.0))
                            .map_or("", String::as_str);
                        let label = format!("{name}!{}", cell_label(pos));
                        action_button(
                            ("sheets-search-result", i),
                            label.clone(),
                            cx.listener(move |view, _, w, cx| {
                                view.go_to_position(pos, w, cx);
                            }),
                        )
                        .w_full()
                        .h(px(36.))
                        .justify_start()
                        .enabled(!self.busy())
                        .child(
                            col().min_w_0().child(div().truncate().child(label)).child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(c.muted)
                                    .child(short_text(snippet, 100)),
                            ),
                        )
                    }),
            )
    }

    fn sheet_picker(&self, names: &[String], c: Colors, cx: &Context<Self>) -> impl IntoElement {
        let sheet_editor = cx.weak_entity();
        let selected_sheet = self.displayed_sheet();
        let sheet_names = self.visible_worksheet_indices()
            .filter_map(|index| names.get(index).map(|name| (index, name.clone())))
            .collect::<Vec<_>>();
        let picker = self.sheets.picker.clone();
        let trigger = Button::new("sheets-all-tabs", "All worksheets")
            .tool_icon("list", "All worksheets")
            .size(px(26.))
            .flex_none()
            .enabled(!self.busy() && !sheet_names.is_empty());
        Popover::new("sheets-picker-popover")
            .anchor(Anchor::BottomLeft)
            .trigger(trigger)
            .track_focus(&picker.focus_handle(cx))
            .p(px(4.))
            .on_open_change({
                let picker = picker.clone();
                move |open, w, cx| {
                    if *open {
                        picker.update(cx, |picker, cx| picker.set_query("", w, cx));
                    }
                }
            })
            .content(move |_, _, cx| {
                let popover = cx.weak_entity();
                let editor = sheet_editor.clone();
                div()
                    .debug_selector(|| "sheets-picker-menu".into())
                    .w(px(228.))
                    .child(
                        Command::new(&picker)
                            .placeholder("Search sheets")
                            .bordered(false)
                            .max_h(px(260.))
                            .items(sheet_names.iter().map(|(index, name)| {
                                CommandItem::new()
                                    .label(name.clone())
                                    .checked(*index == selected_sheet)
                            }))
                            .empty(move |_, _, _| {
                                div()
                                    .px_2()
                                    .py_2()
                                    .text_sm()
                                    .text_color(c.muted)
                                    .child("No matching sheets")
                            })
                            .on_confirm({ let sheet_names = sheet_names.clone(); move |index, w, cx| {
                                let _ = popover.update(cx, |popover, cx| popover.dismiss(w, cx));
                                if let Some(&(sheet, _)) = sheet_names.get(index.row) {
                                    let _ = editor.update(cx, |view, cx| view.select_sheet(sheet, w, cx));
                                }
                            }}),
                    )
            })
    }

    fn sheet_tabs(&self, names: &[String], c: Colors, window: &Window, cx: &Context<Self>) -> Div {
        const TAB_FADE_WIDTH: f32 = 24.;
        let active_bg = rgb(SHEET_BACKGROUND);
        let active_fg = if ui::theme::contrast_ratio(c.accent, active_bg) >= 4.5 {
            c.accent
        } else {
            rgb(SHEET_FOREGROUND)
        };
        let strip_bg = c.bg;
        let book = self.workbook_session();
        let (can_scroll_left, can_scroll_right) = self.sheets.tabs_scroll_state.get();
        let selected_sheet = self.displayed_sheet();
        let visible = self.visible_worksheet_indices().collect::<Vec<_>>();
        let can_drag = self.can_drag_sheet_tabs(cx);
        let settling = self.sheets.tab_drag.settle_progress(window, cx);
        let scroll = self.sheets.tabs.clone();
        let scroll_state = self.sheets.tabs_scroll_state.clone();
        let fade_editor = cx.weak_entity();
        let edge_fades = canvas(
            move |_, window, cx| {
                let limit = scroll.max_offset().x;
                let left = (-scroll.offset().x).max(px(0.));
                let can_left = left > px(0.5);
                let can_right = limit > px(0.5) && (limit - left) > px(0.5);
                if scroll_state.replace((can_left, can_right)) != (can_left, can_right) {
                    if let Some(editor) = fade_editor.upgrade() {
                        cx.notify(editor.entity_id());
                    }
                    window.request_animation_frame();
                }
                (scroll.bounds(), left, limit)
            },
            move |_, (bounds, left, limit), window, _| {
                if bounds.is_empty() || limit <= px(0.5) {
                    return;
                }
                let width = px(TAB_FADE_WIDTH).min(bounds.size.width * 0.5);
                let top = bounds.top() + px(1.);
                let height = (bounds.size.height - px(1.)).max(px(0.));
                for (distance, x, angle) in [
                    (left, bounds.left(), 90.),
                    (limit - left, bounds.right() - width, 270.),
                ] {
                    if distance > px(0.5) && width > px(0.) {
                        let strength = (distance / width).min(1.);
                        let fade = linear_gradient(
                            angle,
                            linear_color_stop(strip_bg.opacity(strength), 0.),
                            linear_color_stop(strip_bg.opacity(0.), 1.),
                        );
                        let area = Bounds::new(point(x, top), size(width, height));
                        window.paint_quad(gpui::fill(area, fade));
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        row()
            .debug_selector(|| "sheets-tab-strip".into())
            .h(px(30.))
            .flex_none()
            .items_stretch()
            .bg(strip_bg)
            .child(
                row()
                    .relative()
                    .h_full()
                    .flex_none()
                    .border_t_1()
                    .border_color(c.line)
                    .gap(px(2.))
                    .pl(px(4.))
                    .pr(px(2.))
                    .child(self.sheet_picker(names, c, cx))
                    .child(self.sheet_scroll_button(false, can_scroll_left, c, cx))
                    .child(self.sheet_scroll_button(true, can_scroll_right, c, cx)),
            )
            .child(
                div()
                    .relative()
                    .h_full()
                    .min_w_0()
                    .flex_shrink(1.)
                    .overflow_hidden()
                    .child(
                        row()
                            .id("sheets-tab-scroll")
                            .debug_selector(|| "sheets-tab-scroll".into())
                            .role(Role::TabList)
                            .aria_label("Worksheets")
                            .h_full()
                            .w_full()
                            .items_stretch()
                            .overflow_x_scroll()
                            .track_scroll(&self.sheets.tabs)
                            .on_drag_move(cx.listener(OfficeView::move_sheet_tab_drag))
                            .on_drop(cx.listener(OfficeView::drop_sheet_tab))
                            .children(visible.iter().enumerate().filter_map(|(slot, &index)| {
                                let name = names.get(index)?;
                                let active = index == selected_sheet;
                                let next_active = visible.get(slot + 1) == Some(&selected_sheet);
                                let grouped = self.worksheet_is_grouped(index);
                                let tab_color = book
                                    .and_then(|b| b.sheet_tab_color(index))
                                    .map(rgb);
                                let show_right_divider = !active && !next_active;
                                let dragging = self.sheets.tab_drag.is_dragging(index);
                                let tab_id = ElementId::NamedInteger("worksheet-tab".into(), index as u64);
                                let menu = self.sheet_tab_menu(index, c, cx);
                                Some(div()
                                    .id(tab_id.clone())
                                    .h_full()
                                    .flex_none()
                                    .flex()
                                    .items_stretch()
                                    .when(!active, |slot| {
                                        slot.border_t_1().border_color(c.line)
                                    })
                                    .when(active && tab_color.is_none(), |slot| slot.pb(px(3.)))
                                    .child(if let Some(rename) = self.sheets.rename.as_ref().filter(|rename| rename.sheet == index) {
                                        self.sheet_rename_field(rename, c, tab_color, cx).into_any_element()
                                    } else {
                                        action_button(
                                            tab_id,
                                            name.clone(),
                                            cx.listener(move |view, event: &ClickEvent, w, cx| {
                                                if event.modifiers().shift {
                                                    view.extend_worksheet_group(index, w, cx);
                                                } else if event.click_count() == 2 {
                                                    view.begin_sheet_rename(index, true, w, cx);
                                                } else {
                                                    view.select_sheet(index, w, cx);
                                                    if view.can_edit_sheet_tabs(cx) {
                                                        view.sheets.grid.focus(w, cx);
                                                    }
                                                }
                                            }),
                                        )
                                        .debug_selector(move || format!("worksheet-tab-{index}"))
                                        .relative()
                                        .when_some(settling, |tab, progress| {
                                            tab.left(self.sheets.tab_drag.offset(index, progress))
                                        })
                                        .when(dragging, |tab| tab.opacity(0.32))
                                        .h_full()
                                        .max_w(MAX_SHEET_TAB_WIDTH)
                                        .min_w(if active { MIN_ACTIVE_TAB_WIDTH } else { px(64.) })
                                        .flex_none()
                                        .border_0()
                                        .px(if active { px(20.) } else { px(16.) })
                                        .text_size(px(12.))
                                        .enabled(!self.busy())
                                        .focusable(false)
                                        .cursor_default()
                                        .panel_selected(active || grouped)
                                        .tab_role(active || grouped)
                                        .when(active, |tab| {
                                            let foreground = if tab_color.is_some() {
                                                rgb(SHEET_FOREGROUND)
                                            } else {
                                                active_fg
                                            };
                                            tab.plain()
                                                .text_color(foreground)
                                                .font_weight(FontWeight::BOLD)
                                                .child(selected_sheet_tab_surface(tab_color, c.line))
                                        })
                                        .when(!active, |tab| {
                                            tab.plain()
                                                .rounded_none()
                                                .text_color(c.fg)
                                                .font_weight(FontWeight::MEDIUM)
                                                .when(grouped, |tab| tab.bg(c.controls.hover).border_b_2().border_color(c.accent))
                                                .when_some(tab_color, |tab, color| tab.child(sheet_tab_color_rule(color)))
                                        })
                                        .when(show_right_divider, |tab| {
                                            tab.child(
                                                div()
                                                    .absolute()
                                                    .right_0()
                                                    .top_0()
                                                    .bottom(px(5.))
                                                    .w(px(1.))
                                                    .bg(c.line),
                                            )
                                        })
                                        .child(div().min_w_0().truncate().child(name.clone()))
                                        .when(can_drag, |tab| {
                                            self.draggable_sheet_tab(tab, index, name, c, cx)
                                        })
                                        .into_any_element()
                                    })
                                    .context_menu(menu))
                            })),
                    )
                    .child(edge_fades)
                    .children(self.sheet_tab_drop_marker(&visible, c)),
            )
            .child(
                row()
                    .h_full()
                    .flex_none()
                    .items_center()
                    .border_t_1()
                    .border_color(c.line)
                    .px(px(6.))
                    .child(
                        action_button(
                            "sheets-add-tab",
                            "New sheet",
                            cx.listener(|view, _, w, cx| view.add_sheet(w, cx)),
                        )
                        .debug_selector(|| "sheets-add-tab".into())
                        .plain()
                        .border_0()
                        .size(px(22.))
                        .rounded(px(4.))
                        .flex_none()
                        .hover(move |s| s.bg(c.controls.hover))
                        .child(icon("plus", 14.).text_color(c.fg))
                        .enabled(!self.busy()),
                    ),
            )
            .child(
                div()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .border_t_1()
                    .border_color(c.line),
            )
    }

    fn sheet_scroll_button(
        &self,
        right: bool,
        enabled: bool,
        c: Colors,
        cx: &Context<Self>,
    ) -> Button {
        let (id, label) = if right {
            ("sheets-tabs-right", "Scroll sheet tabs right")
        } else {
            ("sheets-tabs-left", "Scroll sheet tabs left")
        };
        let arrow_color = if enabled { c.fg } else { c.muted };
        action_button(
            id,
            label,
            cx.listener(move |view, _, _, cx| {
                let tabs = &view.sheets.tabs;
                let step = tabs.bounds().size.width * if right { -0.65 } else { 0.65 };
                let x = (tabs.offset().x + step).clamp(-tabs.max_offset().x, px(0.));
                tabs.set_offset(point(x, px(0.)));
                cx.notify();
            }),
        )
        .debug_selector(move || id.into())
        .plain()
        .border_0()
        .size(px(20.))
        .rounded(px(4.))
        .flex_none()
        .enabled(enabled)
        .when(enabled, |btn| btn.hover(move |s| s.bg(c.controls.hover)))
        .child(
            canvas(
                |_, _, _| (),
                move |b, _, window, _| {
                    let cx = b.center().x;
                    let cy = b.center().y;
                    let mut path = PathBuilder::fill();
                    if right {
                        path.move_to(point(cx - px(2.5), cy - px(4.5)));
                        path.line_to(point(cx + px(3.5), cy));
                        path.line_to(point(cx - px(2.5), cy + px(4.5)));
                    } else {
                        path.move_to(point(cx + px(2.5), cy - px(4.5)));
                        path.line_to(point(cx - px(3.5), cy));
                        path.line_to(point(cx + px(2.5), cy + px(4.5)));
                    }
                    path.close();
                    if let Ok(built) = path.build() {
                        window.paint_path(built, arrow_color);
                    }
                },
            )
            .size_full(),
        )
    }

    fn sheet_status_bar(&self, width: Pixels, c: Colors, cx: &Context<Self>) -> Div {
        let formula = self.selection.and_then(|target| self.formula(target));
        let (label, status_color) = if self.busy() {
            ("Working…".to_owned(), c.muted)
        } else if let Some((false, message)) = self.status.as_ref() {
            (message.clone(), c.muted)
        } else if self.browsing_formula_sheet()
            && let Some(Target::Cell(sheet, row, column)) = self.selection
            && let Some(name) = self.workbook_session().and_then(|book| book.sheet_names().get(sheet))
        {
            (format!("Editing {}!{}", name, cell_label((sheet, row, column))), c.muted)
        } else if let Some(range) = self
            .selected_range()
            .filter(|range| range.first != range.last)
        {
            let (rows, columns) = range.dimensions();
            (format!("{rows} × {columns} selected"), c.muted)
        } else {
            (
                formula
                    .as_ref()
                    .map_or("Ready", |info| formula_status(info.state))
                    .to_owned(),
                c.muted,
            )
        };
        let label = if self.sheets.worksheet_group.is_some() {
            format!("{label} · Worksheets grouped")
        } else {
            label
        };
        let (label, status_color) = if self.sheet_macro_recording() {
            (format!("Recording macro · {label}"), c.danger)
        } else {
            (label, status_color)
        };
        let focus_label = if self.sheets.focus {
            "Exit Focus mode"
        } else {
            "Focus mode"
        };
        let gridlines_label = if self.sheets.gridlines {
            "Hide gridlines"
        } else {
            "Show gridlines"
        };
        row()
            .debug_selector(|| "sheets-status-bar".into())
            .h(px(PAGE_TOOLBAR_HEIGHT))
            .flex_none()
            .border_t_1()
            .border_color(c.line)
            .bg(c.bg)
            .px(px(6.))
            .gap(px(2.))
            .text_xs()
            .child(
                LiveRegion::new("sheets-status-text", label)
                    .min_w_0()
                    .truncate()
                    .text_color(status_color),
            )
            .child(spacer())
            .child(
                action_button(
                    "sheets-gridlines",
                    gridlines_label,
                    cx.listener(|view, _, w, cx| {
                        SheetTool::Gridlines.invoke(view, w, cx);
                    }),
                )
                .tool_icon("table", gridlines_label)
                .size(px(24.))
                .flex_none()
                .panel_selected(self.sheets.gridlines),
            )
            .child(
                action_button(
                    "sheets-focus",
                    focus_label,
                    cx.listener(|view, _, w, cx| view.toggle_sheet_focus(w, cx)),
                )
                .tool_icon("fit-page", focus_label)
                .size(px(24.))
                .flex_none()
                .panel_selected(self.sheets.focus),
            )
            .child(self.zoom_step(-10., cx))
            .when(width >= px(626.), |bar| {
                bar.child(
                    div().w(px(104.)).mx(px(3.)).flex_none().child(
                        Slider::new(&self.sheets.zoom_slider)
                            .accessibility_label("Worksheet zoom percentage"),
                    ),
                )
            })
            .child(self.zoom_step(10., cx))
            .child(self.zoom_percent_button(cx))
    }

    fn zoom_percent_button(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let zoom = self.sheets.zoom;
        let trigger = action_button(
            "sheets-zoom-percent",
            format!("Set zoom, {zoom:.0} percent"),
            |_, _, cx| cx.stop_propagation(),
        )
        .tip("Set zoom")
        .h(px(24.))
        .min_w(px(44.))
        .flex_none()
        .child(format!("{zoom:.0}%"));
        let input = self.sheets.zoom_input.as_ref();
        let valid = self.entered_zoom(cx).is_some();
        Popover::new("sheets-zoom-popover")
            .anchor(Anchor::BottomRight)
            .offset(px(6.))
            .trigger(trigger)
            .open(input.is_some())
            .on_open_change(cx.listener(|view, open: &bool, w, cx| {
                if *open {
                    let value = format!("{:.0}", view.sheets.zoom);
                    let input = cx.new(|cx| {
                        InputState::new(w, cx)
                            .default_value(value)
                            .validate(|text, _| ui::digits_only(text))
                    });
                    cx.subscribe_in(&input, w, |view, _, event, w, cx| match event {
                        InputEvent::PressEnter { .. } => view.apply_entered_zoom(w, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    })
                    .detach();
                    input.update(cx, |input, cx| {
                        input.focus(w, cx);
                        input.select_all(w, cx);
                    });
                    view.sheets.zoom_input = Some(input);
                } else {
                    view.close_zoom_input(w, cx);
                }
                cx.notify();
            }))
            .when_some(input, |popup, input| {
                popup.track_focus(&input.focus_handle(cx)).child(
                    row()
                        .debug_selector(|| "sheets-zoom-input".into())
                        .gap(px(4.))
                        .child("Zoom")
                        .child(div().w(px(66.)).child(ui::compact_field(input, |field| {
                            ui::input_height(
                                field.aria_label("Zoom from 10 to 400 percent"),
                                px(28.),
                            )
                        })))
                        .child("%")
                        .child(
                            action_button(
                                "sheets-apply-zoom",
                                "Apply zoom",
                                cx.listener(|view, _, w, cx| view.apply_entered_zoom(w, cx)),
                            )
                            .labeled("", "Apply")
                            .enabled(valid)
                            .primary(),
                        )
                        .child(
                            action_button(
                                "sheets-reset-zoom",
                                "Reset zoom",
                                cx.listener(|view, _, w, cx| {
                                    view.close_zoom_input(w, cx);
                                    view.set_sheet_zoom(100., w, cx);
                                }),
                            )
                            .labeled("", "Reset"),
                        ),
                )
            })
    }

    fn entered_zoom(&self, cx: &App) -> Option<f32> {
        let zoom = self
            .sheets
            .zoom_input
            .as_ref()?
            .read(cx)
            .value()
            .parse::<f32>()
            .ok()?;
        (MIN_ZOOM..=MAX_ZOOM).contains(&zoom).then_some(zoom)
    }

    fn close_zoom_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self
            .sheets
            .zoom_input
            .take()
            .is_some_and(|input| input.focus_handle(cx).is_focused(w))
        {
            w.focus(&self.focus, cx);
        }
    }

    fn apply_entered_zoom(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(zoom) = self.entered_zoom(cx) {
            self.close_zoom_input(w, cx);
            self.set_sheet_zoom(zoom, w, cx);
        }
    }

    fn zoom_step(&self, delta: f32, cx: &Context<Self>) -> Button {
        let (id, label, icon) = if delta < 0. {
            ("sheets-zoom-out", "Zoom out", "minus")
        } else {
            ("sheets-zoom-in", "Zoom in", "plus")
        };
        action_button(
            id,
            label,
            cx.listener(move |view, _, w, cx| {
                view.set_sheet_zoom(view.sheets.zoom + delta, w, cx);
            }),
        )
        .tool_icon(icon, label)
        .size(px(24.))
        .flex_none()
        .enabled(if delta < 0. {
            self.sheets.zoom > MIN_ZOOM
        } else {
            self.sheets.zoom < MAX_ZOOM
        })
    }

    pub(crate) fn set_sheet_zoom(&mut self, value: f32, w: &mut Window, cx: &mut Context<Self>) {
        self.sheets.zoom = value.clamp(MIN_ZOOM, MAX_ZOOM);
        self.sheets.grid.set_scale(self.sheets.zoom);
        self.sheets
            .zoom_slider
            .update(cx, |slider, cx| slider.set_value(self.sheets.zoom, w, cx));
        cx.notify();
    }

    pub(crate) fn toggle_sheet_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.sheets.focus_inspector {
            self.close_sheet_inspector(w, cx);
        }
        self.sheets.focus = !self.sheets.focus;
        if self.sheets.focus && self.sheets.focused_input(w, cx) {
            w.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn sheet_inspector_visible(&self) -> bool {
        self.show_inspector && (!self.sheets.focus || self.sheets.focus_inspector)
    }

    fn sheet_navigation_visible(&self, width: Pixels) -> bool {
        !self.sheets.focus && self.show_navigation
            && (width >= px(COMPACT_DOCK_WIDTH) || self.sheets.compact_dock == Some(SheetDock::Workbook))
    }

    fn sheet_inspector_visible_at(&self, width: Pixels) -> bool {
        self.sheet_inspector_visible()
            && (width >= px(COMPACT_DOCK_WIDTH) || self.sheets.compact_dock == Some(SheetDock::Tools))
    }

    fn close_sheet_navigation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_navigation = false;
        if self.sheets.compact_dock == Some(SheetDock::Workbook) {
            self.sheets.compact_dock = None;
        }
        self.sheets.grid.focus(w, cx);
        cx.notify();
    }

    pub(super) fn sheet_focus_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.cancel_sheet_tab_drag(w, cx) {
            w.prevent_default();
            cx.stop_propagation();
            return;
        }
        if event.keystroke.key == "escape"
            && self.sheets.grid.border_draw_mode().is_none()
            && !self.focused_input(w, cx)
            && self.sheets.copy_outline.take().is_some()
        {
            w.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.source.kind != Kind::Workbook || event.keystroke.key != "f6" {
            return;
        }
        if self.sheets.grid.is_focused(w) {
            self.open_sheet_panel(SheetPanel::Tools, w, cx);
        } else {
            self.sheets.grid.focus(w, cx);
        }
        w.prevent_default();
        cx.stop_propagation();
    }

    fn toggle_sheet_panel(&mut self, panel: SheetPanel, w: &mut Window, cx: &mut Context<Self>) {
        if self.sheet_inspector_visible_at(w.viewport_size().width) && self.sheets.panel == panel {
            self.close_sheet_inspector(w, cx);
        } else {
            self.open_sheet_panel(panel, w, cx);
        }
    }

    fn close_sheet_inspector(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.viewport_size().width < px(COMPACT_DOCK_WIDTH) {
            if self.sheets.compact_dock == Some(SheetDock::Tools) {
                self.sheets.compact_dock = None;
            }
        } else {
            self.show_inspector = false;
        }
        self.sheets.focus_inspector = false;
        self.sheets.search.cancel();
        self.sheets.grid.focus(w, cx);
        cx.notify();
    }

    pub(in crate::render) fn open_sheet_comments_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_sheet_panel(SheetPanel::Comments, w, cx);
    }

    fn open_sheet_panel(&mut self, panel: SheetPanel, w: &mut Window, cx: &mut Context<Self>) {
        self.show_inspector = true;
        if w.viewport_size().width < px(COMPACT_DOCK_WIDTH) {
            self.sheets.compact_dock = Some(SheetDock::Tools);
        }
        self.sheets.focus_inspector = self.sheets.focus;
        self.sheets.panel = panel;
        self.sheets.search = SheetSearch::Idle;
        self.sheets.expanded_function = None;
        self.sheets.function_category = None;
        self.sheets.visible_functions = FUNCTION_PAGE;
        if panel == SheetPanel::Tools {
            w.focus(&self.sheets.tools_query.read(cx).focus_handle(cx), cx);
        } else if let Some(label) = panel.search_prompt() {
            self.sheets.query.update(cx, |input, cx| {
                input.set_placeholder(label, w, cx);
                input.set_value("", w, cx);
            });
            w.focus(&self.sheets.query.read(cx).focus_handle(cx), cx);
        } else {
            w.focus(&self.focus, cx);
        }
        if panel == SheetPanel::Audit {
            self.search_workbook(w, cx);
        }
        cx.notify();
    }

    fn insert_sheet_function(&mut self, name: &str, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit_selected_cell() || self.draft_changed(cx) {
            return;
        }
        self.sheets.recent_functions.retain(|recent| recent != name);
        self.sheets.recent_functions.insert(0, name.to_owned());
        self.sheets.recent_functions.truncate(20);
        self.close_sheet_inspector(w, cx);
        self.sheets.grid.finish_edit();
        self.sheets.grid.set_selection_end(None);
        self.input.update(cx, |input, cx| {
            input.set_value(format!("={name}()"), w, cx);
            input.set_cursor_position(
                gpui_component::input::Position::new(0, name.len() as u32 + 2),
                w,
                cx,
            );
        });
        cx.notify();
    }

    fn search_workbook(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.sheets.search = SheetSearch::Idle;
        cx.notify();
        let Some(book) = self.workbook_session().cloned() else {
            return;
        };
        let request = if self.sheets.panel == SheetPanel::Audit {
            SheetSearchRequest::Audit
        } else {
            let query = self.sheets.query.read(cx).value().trim().to_owned();
            if query.is_empty() {
                return;
            }
            SheetSearchRequest::Find(query)
        };
        let kind = request.kind();
        let audit = document_properties::audit_options(cx);
        let id = Rc::new(());
        let expected = id.clone();
        let task = cx.spawn_in(w, async move |weak, cx| {
            if kind == SheetSearchKind::Find {
                cx.background_executor()
                    .timer(Duration::from_millis(140))
                    .await;
                let started = cx.update(|_, cx| {
                    weak.update(cx, |view, _| view.sheets.search.start(&expected))
                });
                if !matches!(started, Ok(Ok(true))) {
                    return;
                }
            }
            let results = cx
                .background_spawn(async move {
                    match request {
                        SheetSearchRequest::Audit => book
                            .formula_positions()
                            .filter_map(|pos @ (sheet, row, column)| {
                                let info = book.cell(sheet, row, column).ok()?;
                                audit.includes(info.state)
                                    .then(|| (pos, formula_status(info.state).to_owned()))
                            })
                            .take(MATCH_LIMIT + 1)
                            .collect(),
                        SheetSearchRequest::Find(query) => book.find_cells(&query, MATCH_LIMIT + 1),
                    }
                })
                .await;
            let _ = cx.update(|_, cx| {
                weak.update(cx, |view, cx| {
                    if view.sheets.search.complete(&expected, results) {
                        cx.notify();
                    }
                })
            });
        });
        let task = SearchTask {
            kind,
            request: id,
            _task: task,
        };
        self.sheets.search = match kind {
            SheetSearchKind::Find => SheetSearch::Debouncing(task),
            SheetSearchKind::Audit => SheetSearch::Running(task),
        };
    }

    pub(crate) fn refresh_sheet_results(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.show_inspector && matches!(self.sheets.panel, SheetPanel::Find | SheetPanel::Audit)
        {
            self.search_workbook(w, cx);
        }
    }

    fn select_sheet(&mut self, sheet: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.worksheet_is_visible(sheet) {
            return;
        }
        if self.sheets.worksheet_group.is_some() && self.allow_navigation(cx) {
            self.set_worksheet_grouped(false);
            cx.notify();
        }
        if self.displayed_sheet() != sheet && !self.try_show_reference_sheet(sheet, w, cx) {
            self.select_tab(sheet, w, cx);
        }
    }

    fn go_to_position(&mut self, position: Position, w: &mut Window, cx: &mut Context<Self>) {
        self.go_to_range(position, position, w, cx);
    }

    pub(crate) fn go_to_range(
        &mut self,
        (sheet, first_row, first_col): Position,
        (_, last_row, last_col): Position,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_navigation(cx) {
            return;
        }
        if !self.worksheet_is_visible(sheet) {
            self.status = Some((true, "Unhide this worksheet before opening its cells.".into()));
            cx.notify();
            return;
        }
        if !self.workbook_session().is_some_and(|book| book.has_cell_grid(sheet))
        {
            return;
        }
        self.switch_sheet(sheet, w, cx);
        let ((row, column), end) = if (first_row, first_col) == (last_row, last_col) {
            (self.resolve_merge_anchor(first_row, first_col), None)
        } else {
            (
                (first_row.min(last_row), first_col.min(last_col)),
                Some((first_row.max(last_row), first_col.max(last_col))),
            )
        };
        self.select(Target::Cell(sheet, row, column), w, cx);
        self.sheets.grid.set_selection_end(end);
        self.sheets.grid.reveal(row, column);
        self.origin = self.sheets.grid.origin();
        self.sheets.grid.focus(w, cx);
        cx.notify();
    }

    pub(crate) fn workbook_session(&self) -> Option<&WorkbookSession> {
        match &self.opened.as_ref()?.edits {
            Edits::Workbook(book) => Some(book),
            Edits::Slides(_) => None,
        }
    }

    pub(crate) fn worksheet_is_visible(&self, sheet: usize) -> bool {
        self.workbook_session().and_then(|book| book.sheet_visibility(sheet)) == Some(SheetVisibility::Visible)
    }

    fn visible_worksheet_indices(&self) -> impl Iterator<Item = usize> + '_ {
        let count = self.workbook_session().map_or(0, |book| book.sheet_names().len());
        (0..count).filter(|&sheet| self.worksheet_is_visible(sheet))
    }

    pub(crate) fn nearest_visible_worksheet(&self, sheet: usize) -> Option<usize> {
        self.visible_worksheet_indices().find(|&index| index >= sheet)
            .or_else(|| self.visible_worksheet_indices().last())
    }

    pub(crate) fn reveal_worksheet_tab(&self, sheet: usize) {
        if let Some(slot) = self.visible_worksheet_indices().position(|index| index == sheet) {
            self.sheets.tabs.scroll_to_item(slot);
        }
    }

    pub(crate) fn grouped_worksheet_targets(&self) -> Vec<usize> {
        let mut targets = vec![self.index];
        if self.sheets.worksheet_group.is_some() {
            targets.extend(self.visible_worksheet_indices()
                .filter(|&sheet| sheet != self.index && self.worksheet_is_grouped(sheet)));
        }
        targets
    }

    fn worksheet_is_grouped(&self, sheet: usize) -> bool {
        self.sheets.worksheet_group.as_ref().is_some_and(|group| group.contains(&sheet))
            && self.workbook_session().is_some_and(|book| book.has_cell_grid(sheet))
    }

    pub(crate) fn set_worksheet_grouped(&mut self, grouped: bool) {
        let group = grouped.then(|| 0..=self.tab_count().saturating_sub(1));
        self.set_worksheet_group(group);
    }

    fn set_worksheet_group(&mut self, group: Option<RangeInclusive<usize>>) {
        let group = group.filter(|group| {
            self.workbook_session().is_some_and(|book| {
                book.has_cell_grid(self.index)
                    && self.visible_worksheet_indices()
                        .filter(|sheet| group.contains(sheet) && book.has_cell_grid(*sheet))
                        .nth(1)
                        .is_some()
            })
        });
        if self.sheets.worksheet_group != group {
            self.sheets.worksheet_group = group;
            self.sheets.grid.set_autofill_options(None);
            self.sheets.command_checks.get_mut().reasons.clear();
        }
    }

    pub(crate) fn named_range_target(&self, name: &str) -> Option<(Position, Position)> {
        self.workbook_session()?
            .named_ranges()
            .iter()
            .filter(|range| {
                range.name.eq_ignore_ascii_case(name)
                    && range.scope.is_none_or(|sheet| sheet == self.index)
            })
            .max_by_key(|range| range.scope.is_some())
            .map(|range| (range.first_cell, range.last_cell))
    }

    pub(crate) fn address_target(&self, address: &str) -> Option<(Position, Position)> {
        let (sheet, cells) = match address.trim().rsplit_once('!') {
            Some((name, cells)) => {
                let name = name.trim();
                let name = name
                    .strip_prefix('\'')
                    .and_then(|name| name.strip_suffix('\''))
                    .map_or_else(|| name.to_owned(), |name| name.replace("''", "'"));
                let sheet = self
                    .workbook_session()?
                    .sheet_names()
                    .iter()
                    .position(|candidate| candidate.eq_ignore_ascii_case(&name))?;
                (sheet, cells)
            }
            None => (self.index, address),
        };
        let (first, last) = cells.split_once(':').unwrap_or((cells, cells));
        let (first_row, first_col) = crate::document::address(first)?;
        let (last_row, last_col) = crate::document::address(last)?;
        Some(((sheet, first_row, first_col), (sheet, last_row, last_col)))
    }
}

#[cfg(test)]
mod search_state_tests {
    use super::{Rc, SearchTask, SheetSearch, SheetSearchKind, Task};

    #[test]
    fn sheet_search_rejects_an_older_find_after_restart() {
        let waiting = |request: &Rc<()>| {
            SheetSearch::Debouncing(SearchTask {
                kind: SheetSearchKind::Find,
                request: request.clone(),
                _task: Task::ready(()),
            })
        };
        let obsolete = Rc::new(());
        let current = Rc::new(());
        let mut search = waiting(&obsolete);
        assert!(search.start(&obsolete));
        search = waiting(&current);
        assert!(!search.start(&obsolete));
        assert!(!search.complete(&current, Vec::new()));
        assert!(search.start(&current));
        assert!(!search.complete(&obsolete, vec![((0, 0, 0), "obsolete".into())]));
        assert!(search.complete(&current, vec![((0, 1, 0), "current".into())]));
        search.cancel();
        assert_eq!(search.results(), &[((0, 1, 0), "current".into())]);
    }
}

fn cell_label((_, row, column): Position) -> String {
    format!("{}{}", column_label(column), row + 1)
}

fn formula_status(state: CellState) -> &'static str {
    match state {
        CellState::Calculated => "Calculated",
        CellState::Cached => "Last saved value",
        CellState::Stale => "Recalculation needed",
        CellState::Unavailable => "Result unavailable",
        CellState::Error => "Formula error",
        CellState::Blank | CellState::Literal => "Ready",
    }
}

#[cfg(test)]
mod function_tests {
    use super::{OfficeView, Target};
    use crate::Root;
    use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px, size};

    #[gpui::test]
    fn worksheet_tab_controls_scroll_and_switch_sheets(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(540.), px(680.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                for _ in 0..8 {
                    book.add_sheet(w, cx);
                }
            });
            assert_eq!(editor.read(cx).displayed_sheet(), 8);
            w.draw(cx).clear(cx);
        });

        let strip = view.debug_bounds("sheets-tab-strip").unwrap();
        let picker = view.debug_bounds("sheets-all-tabs").unwrap();
        let scroll_left = view.debug_bounds("sheets-tabs-left").unwrap();
        let scroll_right = view.debug_bounds("sheets-tabs-right").unwrap();
        let tabs = view.debug_bounds("sheets-tab-scroll").unwrap();
        assert_eq!(picker.size, size(px(26.), px(26.)));
        assert_eq!(picker.left(), strip.left() + px(4.));
        assert!((picker.center().y - strip.center().y).abs() <= px(1.));
        assert_eq!(scroll_left.size, size(px(20.), px(20.)));
        assert_eq!(scroll_right.size, scroll_left.size);
        assert_eq!(scroll_left.left(), picker.right() + px(2.));
        assert_eq!(scroll_left.right() + px(2.), scroll_right.left());
        assert_eq!(scroll_left.center().y, scroll_right.center().y);
        assert!((scroll_left.center().y - strip.center().y).abs() <= px(1.));
        assert_eq!(tabs.left(), scroll_right.right() + px(2.));

        view.simulate_click(
            gpui::point(strip.left() + px(2.), picker.center().y),
            Modifiers::default(),
        );
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("sheets-picker-menu").is_none());

        let original_offset = view.update(|_, cx| editor.read(cx).sheets.tabs.offset());
        let corner = picker.center();
        view.simulate_click(corner, Modifiers::default());
        let picker_focus = view.update(|w, cx| {
            assert_eq!(editor.read(cx).sheets.tabs.offset(), original_offset);
            w.draw(cx).clear(cx);
            w.focused(cx)
        });
        view.simulate_keystrokes("escape");
        view.update(|w, cx| {
            assert!(w.focused(cx).is_some());
            assert_ne!(w.focused(cx), picker_focus);
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("sheets-picker-menu").is_none());

        view.simulate_keystrokes("enter");
        view.update(|w, cx| w.draw(cx).clear(cx));
        let menu = view.debug_bounds("sheets-picker-menu").unwrap();
        assert!(menu.bottom() <= picker.top());
        view.simulate_keystrokes("z z enter");
        view.update(|_, cx| {
            let book = editor.read(cx);
            let search = book.sheets.picker.read(cx);
            assert_eq!(search.query(cx).as_ref(), "zz");
            assert_eq!(search.matched_count(), 0);
            assert_eq!(book.displayed_sheet(), 8);
        });
        view.simulate_keystrokes("escape 2 enter");
        view.update(|_, cx| assert_eq!(editor.read(cx).displayed_sheet(), 1));
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("sheets-picker-menu").is_none());

        view.simulate_click(corner, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.update(|_, cx| {
            let search = editor.read(cx).sheets.picker.read(cx);
            assert!(search.query(cx).is_empty());
            assert_eq!(search.matched_count(), 9);
        });
        view.simulate_keystrokes("1 enter");
        view.update(|_, cx| assert_eq!(editor.read(cx).displayed_sheet(), 0));
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.update(|w, cx| w.draw(cx).clear(cx));
        let start = view.update(|_, cx| editor.read(cx).sheets.tabs.offset().x);

        view.simulate_click(scroll_right.center(), Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.update(|_, cx| assert!(editor.read(cx).sheets.tabs.offset().x < start));

        view.simulate_click(scroll_left.center(), Modifiers::default());
        view.update(|_, cx| assert_eq!(editor.read(cx).sheets.tabs.offset().x, start));
    }

    #[gpui::test]
    fn sheet_toolbar_controls_fit_across_window_widths(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            Root::new(book, w, cx)
        });
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();

        for width in [
            1728., 1600., 1599., 1500., 1440., 1360., 1359., 1280., 1080., 980.,
            940., 939., 860., 740., 720., 660., 540., 430., 320.,
        ] {
            view.simulate_resize(size(px(width), px(680.)));
            view.update(|w, cx| w.draw(cx).clear(cx));
            let undo = view.debug_bounds("office-undo").unwrap();
            let font = view.debug_bounds("sheets-font").unwrap();
            let size = view.debug_bounds("sheets-font-size").unwrap();
            let more = view.debug_bounds("sheets-more").unwrap();
            let find = view.debug_bounds("sheets-find").unwrap();
            let tools = view.debug_bounds("office-toggle-inspector").unwrap();
            let expand = view.debug_bounds("sheets-formula-expand").unwrap();
            let field = view.debug_bounds("sheets-formula-field").unwrap();
            let name = view.debug_bounds("sheets-formula-name").unwrap();
            let divider = view.debug_bounds("sheets-formula-resize").unwrap();
            let bar = view.debug_bounds("sheets-formula-bar").unwrap();
            assert!(undo.right() <= font.left(), "{width}px");
            assert!(font.right() <= size.left() && size.right() <= more.left(), "{width}px");
            assert!(more.right() <= find.left(), "{width}px");
            assert!(tools.right() <= px(width), "{width}px");
            assert!(expand.right() <= px(width), "{width}px");
            assert!(field.contains(&expand.center()), "{width}px");
            assert!(name.right() < field.left(), "{width}px");
            assert!(field.bottom() <= divider.top(), "{width}px");
            assert_eq!(field.top() - bar.top(), bar.bottom() - field.bottom(), "{width}px");
            if width == 320. {
                assert_eq!(name.size.width, px(60.));
                assert!(field.size.width >= px(150.));
            }
            assert!(view.debug_bounds("sheets-cell-type").is_none(), "{width}px");
            if let Some(number) = view.debug_bounds("sheets-number-format") {
                assert_eq!(number.size.height, size.size.height, "{width}px");
                assert!((number.center().y - size.center().y).abs() <= px(1.), "{width}px");
                assert!(number.right() <= more.left(), "{width}px");
                if let Some(accounting) = view.debug_bounds("sheets-accounting") {
                    assert!(number.right() <= accounting.left(), "{width}px");
                }
            }
            assert!(view.debug_bounds("sheets-copy").is_none(), "{width}px");
            assert!(view.debug_bounds("sheets-paste").is_none(), "{width}px");
            let wrap = view.debug_bounds("sheets-wrap");
            let merge = view.debug_bounds("sheets-merge-center");
            if px(width) >= super::SHEET_COMMANDS_WIDTH {
                let (wrap, merge) = (wrap.unwrap(), merge.unwrap());
                let group = view.debug_bounds("sheets-wrap-merge-group").unwrap();
                let autosum = view.debug_bounds("sheets-autosum").unwrap();
                assert_eq!(group.left(), wrap.left(), "{width}px");
                assert_eq!(group.right(), merge.right(), "{width}px");
                assert_eq!(merge.left() - wrap.right(), px(4.), "{width}px");
                assert!(autosum.left() > group.right(), "{width}px");
                if let Some(number) = view.debug_bounds("sheets-number-format") {
                    assert!(number.left() > group.right(), "{width}px");
                }
            } else {
                assert!(wrap.is_none() && merge.is_none(), "{width}px");
            }
        }
    }

    #[gpui::test]
    fn sheet_formatting_applies_to_the_selection_and_supports_undo(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1440.), px(800.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.select(Target::Cell(0, 0, 0), w, cx);
                book.sheets.grid.set_selection_end(Some((0, 1)));
            });
            w.draw(cx).clear(cx);
        });
        let click = |view: &mut VisualTestContext, selector| {
            let button = view.debug_bounds(selector).unwrap_or_else(|| panic!("Missing {selector}"));
            view.simulate_click(button.center(), Modifiers::default());
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        click(&mut view, "sheets-bold");
        click(&mut view, "sheets-align-center");
        let assert_styles = |view: &mut VisualTestContext, alignment| {
            view.update(|_, cx| {
                let book = editor.read(cx).workbook_session().unwrap();
                for column in [0, 1] {
                    let style = book.cell_style(0, 0, column).unwrap();
                    assert!(style.font.bold);
                    assert_eq!(style.alignment.horizontal, alignment);
                }
                assert!(book.cell_style(0, 0, 2).is_none());
            });
        };
        use skaf_sheets_engine::HorizontalAlign;
        assert_styles(&mut view, HorizontalAlign::Center);
        click(&mut view, "office-undo");
        assert_styles(&mut view, HorizontalAlign::General);
        click(&mut view, "office-redo");
        assert_styles(&mut view, HorizontalAlign::Center);

        assert!(view.debug_bounds("sheets-font-sidebar").is_none());
        click(&mut view, "sheets-panel-catalog-switch");
        assert!(view.debug_bounds("sheets-font-sidebar").is_some());
        assert!(view.debug_bounds("sheets-wrap-sidebar").is_some());
        click(&mut view, "sheets-panel-catalog-switch");
        assert!(view.debug_bounds("sheets-font-sidebar").is_none());

        for (width, strike) in [(1440., true), (620., false)] {
            view.simulate_resize(size(px(width), px(800.)));
            view.update(|w, cx| w.draw(cx).clear(cx));
            assert!(view.debug_bounds("sheets-strike").is_none());
            click(&mut view, "sheets-more");
            view.simulate_accessibility_activation();
            let selected_strikethrough = (0..20).any(|_| {
                view.simulate_keystrokes("down");
                view.update(|w, cx| {
                    w.draw(cx).clear(cx);
                    w.last_a11y_tree_update().unwrap().nodes.iter().any(|(_, node)| {
                        node.label() == Some("Strikethrough") && node.is_selected() == Some(true)
                    })
                })
            });
            assert!(selected_strikethrough, "Strikethrough at {width}px");
            view.simulate_keystrokes("enter");
            view.run_until_parked();
            view.update(|_, cx| {
                let book = editor.read(cx).workbook_session().unwrap();
                for column in [0, 1] {
                    assert_eq!(book.cell_style(0, 0, column).unwrap().font.strike, strike);
                }
                assert!(book.cell_style(0, 0, 2).is_none());
            });
        }
    }

    #[gpui::test]
    fn sheet_orientation_and_indent_format_the_selected_cells(cx: &mut TestAppContext) {
        use gpui::MouseButton;
        use skaf_sheets_engine::{HorizontalAlign, TextOrientation};

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1680.), px(800.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        let draw = |view: &mut VisualTestContext| {
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        let click = |view: &mut VisualTestContext, selector| {
            let bounds = view.debug_bounds(selector).unwrap_or_else(|| panic!("Missing {selector}"));
            view.simulate_click(bounds.center(), Modifiers::default());
            draw(view);
        };
        draw(&mut view);

        click(&mut view, "sheet-cell-A1");
        click(&mut view, "sheets-increase-indent");
        click(&mut view, "sheet-cell-B1");
        click(&mut view, "sheets-align-right");
        click(&mut view, "sheet-cell-A1");
        view.simulate_keystrokes("shift-right");
        draw(&mut view);
        click(&mut view, "sheets-increase-indent");

        let assert_alignment = |view: &mut VisualTestContext, orientation, indents: [u8; 2]| {
            view.update(|_, cx| {
                let book = editor.read(cx).workbook_session().unwrap();
                for (column, horizontal) in [HorizontalAlign::Left, HorizontalAlign::Right].into_iter().enumerate() {
                    let alignment = book.resolved_cell_style(0, 0, column as u32).unwrap().alignment;
                    assert_eq!(alignment.orientation, orientation);
                    assert_eq!(alignment.horizontal, horizontal);
                    assert_eq!(alignment.indent, indents[column]);
                }
                assert!(book.cell_style(0, 0, 2).is_none());
            });
        };
        let mut trigger = "sheets-orientation";
        for (label, orientation) in [
            ("Angle Counterclockwise", TextOrientation::Degrees(45)),
            ("Angle Clockwise", TextOrientation::Degrees(-45)),
            ("Vertical Text", TextOrientation::Vertical),
            ("Rotate Text Up", TextOrientation::Degrees(90)),
            ("Rotate Text Down", TextOrientation::Degrees(-90)),
            ("Horizontal", TextOrientation::Degrees(0)),
        ] {
            click(&mut view, trigger);
            click(&mut view, label);
            assert_alignment(&mut view, orientation, [2, 1]);
            trigger = "sheets-orientation-corner";
        }
        click(&mut view, "sheets-decrease-indent");
        assert_alignment(&mut view, TextOrientation::Degrees(0), [1, 0]);

        click(&mut view, "sheets-orientation-corner");
        click(&mut view, "Format Cell Alignment");
        assert!(view.debug_bounds("format-cell-alignment").is_some());
        view.simulate_resize(size(px(350.), px(640.)));
        draw(&mut view);
        let horizontal = view.debug_bounds("Horizontal").unwrap();
        let vertical = view.debug_bounds("Vertical").unwrap();
        assert!(horizontal.bottom() < vertical.top());
        assert_eq!(horizontal.size.width, vertical.size.width);
        view.simulate_resize(size(px(1680.), px(800.)));
        draw(&mut view);
        click(&mut view, "sheets-alignment-horizontal");
        view.simulate_keystrokes("down escape");
        draw(&mut view);
        assert!(view.debug_bounds("format-cell-alignment").is_some());

        let assert_wrap = |view: &mut VisualTestContext, expected| {
            view.update(|_, cx| {
                let book = editor.read(cx).workbook_session().unwrap();
                for column in 0..=1 {
                    let alignment = book.resolved_cell_style(0, 0, column).unwrap().alignment;
                    assert_eq!(alignment.wrap_text, expected);
                }
            });
        };
        click(&mut view, "sheets-alignment-wrap");
        view.simulate_keystrokes("down enter");
        draw(&mut view);
        assert_wrap(&mut view, false);

        let angle = view.debug_bounds("Angle (degrees)").unwrap();
        view.simulate_click(gpui::point(angle.center().x, angle.bottom() - px(16.)), Modifiers::default());
        view.simulate_keystrokes("secondary-a");
        view.simulate_input("-30");
        draw(&mut view);
        click(&mut view, "sheets-alignment-apply");
        assert_alignment(&mut view, TextOrientation::Degrees(-30), [1, 0]);
        assert_wrap(&mut view, true);
        click(&mut view, "office-undo");
        assert_alignment(&mut view, TextOrientation::Degrees(0), [1, 0]);
        assert_wrap(&mut view, false);
        click(&mut view, "office-redo");
        assert_alignment(&mut view, TextOrientation::Degrees(-30), [1, 0]);

        let button = view.debug_bounds("sheets-orientation").unwrap().center();
        view.simulate_mouse_down(button, MouseButton::Right, Modifiers::default());
        view.simulate_mouse_up(button, MouseButton::Right, Modifiers::default());
        draw(&mut view);
        assert!(view.debug_bounds("Vertical Text").is_some());
        assert_alignment(&mut view, TextOrientation::Degrees(-30), [1, 0]);
        view.simulate_keystrokes("escape");
        draw(&mut view);

        view.simulate_mouse_down(button, MouseButton::Left, Modifiers::default());
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        draw(&mut view);
        let vertical = view.debug_bounds("Vertical Text").unwrap().center();
        assert_alignment(&mut view, TextOrientation::Degrees(-30), [1, 0]);
        view.simulate_mouse_move(vertical, MouseButton::Left, Modifiers::default());
        view.simulate_mouse_up(vertical, MouseButton::Left, Modifiers::default());
        draw(&mut view);
        assert_alignment(&mut view, TextOrientation::Vertical, [1, 0]);

        click(&mut view, "office-undo");
        assert_alignment(&mut view, TextOrientation::Degrees(-30), [1, 0]);
        click(&mut view, "sheets-orientation");
        assert!(view.debug_bounds("Vertical Text").is_none());
        assert_alignment(&mut view, TextOrientation::Vertical, [1, 0]);
    }

    #[gpui::test]
    fn sheet_format_triangles_offer_options_and_main_buttons_reapply_choices(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1440.), px(800.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        let click = |view: &mut VisualTestContext, selector| {
            let button = view.debug_bounds(selector).unwrap_or_else(|| panic!("Missing {selector}"));
            view.simulate_click(button.center(), Modifiers::default());
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };

        click(&mut view, "sheet-cell-A1");
        click(&mut view, "sheets-font-color-corner");
        assert!(view.debug_bounds("sheets-standard-color-5").is_some());
        view.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert!(book.cell_style(0, 0, 0).is_none());
        });
        click(&mut view, "sheets-standard-color-5");
        click(&mut view, "sheets-cell-fill-corner");
        click(&mut view, "sheets-standard-color-3");
        click(&mut view, "sheets-borders-corner");
        click(&mut view, "Top border");

        click(&mut view, "sheet-cell-B1");
        view.simulate_keystrokes("shift-right");
        view.update(|w, cx| w.draw(cx).clear(cx));
        click(&mut view, "sheets-font-color");
        click(&mut view, "sheets-cell-fill");
        click(&mut view, "sheets-borders");
        click(&mut view, "sheets-vertical-align");
        click(&mut view, "Align middle");
        view.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            for column in 0..=2 {
                let style = book.resolved_cell_style(0, 0, column).unwrap();
                assert_eq!(style.font.color, Some(0x00b050));
                assert_eq!(style.fill, Some(0xffff00));
                assert!(style.borders.top.is_some());
                assert!(style.borders.bottom.is_none());
                if column > 0 {
                    assert_eq!(style.alignment.vertical, skaf_sheets_engine::VerticalAlign::Center);
                }
            }
            assert!(book.cell_style(0, 0, 3).is_none());
        });
    }

    #[gpui::test]
    fn sheet_color_palette_filters_colors_and_applies_hex_from_the_compact_menu(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(660.), px(800.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        let click = |view: &mut VisualTestContext, selector| {
            let button = view.debug_bounds(selector).unwrap_or_else(|| panic!("Missing {selector}"));
            view.simulate_click(button.center(), Modifiers::default());
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        click(&mut view, "sheet-cell-A1");
        click(&mut view, "sheets-more");
        click(&mut view, "sheets-font-color-overflow");
        assert!(view.debug_bounds("sheets-theme-color-59").is_some());
        assert!(view.debug_bounds("sheets-standard-color-9").is_some());
        click(&mut view, "sheets-color-contrast");
        click(&mut view, "sheets-standard-color-3");
        view.update(|_, cx| {
            assert!(editor.read(cx).workbook_session().unwrap().cell_style(0, 0, 0).is_none());
        });
        click(&mut view, "sheets-color-more");
        view.simulate_keystrokes("1 7 5 a c 7 enter");
        view.run_until_parked();
        view.update(|w, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert_eq!(book.cell_style(0, 0, 0).unwrap().font.color, Some(0x175ac7));
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("sheets-color-palette").is_none());

        if view.debug_bounds("sheets-tools-navigate").is_none() {
            click(&mut view, "office-toggle-inspector");
        }
        view.update(|w, cx| {
            editor.update(cx, |book, cx| {
                book.sheets.tools_query.update(cx, |query, cx| query.set_value("Font color", w, cx));
            });
            w.draw(cx).clear(cx);
        });
        click(&mut view, "sheets-font-color-sidebar");
        assert!(view.debug_bounds("sheets-standard-color-9").is_some());
        click(&mut view, "sheets-color-clear");
        view.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert!(book.cell_style(0, 0, 0).and_then(|style| style.font.color).is_none());
        });
    }

    #[gpui::test]
    fn sheet_merge_and_autosum_toolbar_commands_support_undo_and_save(cx: &mut TestAppContext) {
        use crate::{SheetTool, document::Edits};
        use skaf_sheets_engine::{CellValue, HorizontalAlign, WorkbookSession};

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1440.), px(800.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        let select = |view: &mut VisualTestContext, row, column, end| {
            view.update(|w, cx| {
                editor.update(cx, |view, cx| {
                    view.select(Target::Cell(0, row, column), w, cx);
                    view.sheets.grid.set_selection_end(end);
                });
                w.draw(cx).clear(cx);
            });
        };
        let click = |view: &mut VisualTestContext, selector| {
            let button = view.debug_bounds(selector).unwrap();
            view.simulate_click(button.center(), Modifiers::default());
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        view.update(|w, cx| editor.update(cx, |view, cx| {
            let Some(Edits::Workbook(book)) = view.opened.as_mut().map(|opened| &mut opened.edits) else { panic!("Workbook is missing") };
            book.edit_cell(0, 0, 0, CellValue::Text("Sales")).unwrap();
            book.edit_cell(0, 1, 0, CellValue::Number(12.)).unwrap();
            book.edit_cell(0, 2, 0, CellValue::Number(5.)).unwrap();
            view.refresh_input(w, cx);
        }));
        select(&mut view, 1, 0, None);
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert!(!SheetTool::AutoSum.enabled(book, cx));
            assert!(SheetTool::AutoSum.unavailable_reason(book, cx).unwrap().contains("A2"));
        });
        select(&mut view, 0, 2, Some((0, 0)));
        click(&mut view, "sheets-merge-center");
        view.update(|_, cx| assert_eq!(editor.read(cx).selection, Some(Target::Cell(0, 0, 0))));
        view.simulate_keystrokes("right");
        view.update(|_, cx| assert_eq!(editor.read(cx).selection, Some(Target::Cell(0, 0, 3))));
        view.simulate_keystrokes("left");
        view.update(|w, cx| w.draw(cx).clear(cx));
        click(&mut view, "sheets-merge-center");
        view.update(|_, cx| assert!(editor.read(cx).workbook_session().unwrap().sheet_layout(0).unwrap().merges.is_empty()));
        select(&mut view, 0, 2, None);
        click(&mut view, "office-undo");
        view.update(|_, cx| assert_eq!(editor.read(cx).selection, Some(Target::Cell(0, 0, 0))));
        select(&mut view, 3, 0, None);
        click(&mut view, "sheets-autosum");
        click(&mut view, "office-undo");
        view.update(|_, cx| assert!(editor.read(cx).workbook_session().unwrap().cell(0, 3, 0).unwrap().value.is_none()));
        click(&mut view, "office-redo");
        view.update(|_, cx| {
            let bytes = editor.read(cx).workbook_session().unwrap().save_bytes().unwrap();
            let book = WorkbookSession::open(bytes.into()).unwrap();
            assert_eq!(book.sheet_layout(0).unwrap().merge_at(0, 2).unwrap().first_col, 0);
            assert_eq!(book.resolved_cell_style(0, 0, 0).unwrap().alignment.horizontal, HorizontalAlign::Center);
            let total = book.cell(0, 3, 0).unwrap();
            assert_eq!(total.formula.as_deref(), Some("SUM(A2:A3)"));
            assert_eq!(total.value.unwrap().text, "17");
        });
    }

    #[gpui::test]
    fn sheet_merge_dropdown_runs_each_mode_and_undoes_as_one_edit(cx: &mut TestAppContext) {
        use crate::document::Edits;
        use skaf_sheets_engine::{CellValue, HorizontalAlign};

        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1440.), px(800.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        let select = |view: &mut VisualTestContext, first: (u32, u32), last| {
            view.update(|w, cx| {
                editor.update(cx, |view, cx| {
                    view.select(Target::Cell(0, first.0, first.1), w, cx);
                    view.sheets.grid.set_selection_end(Some(last));
                });
                w.draw(cx).clear(cx);
            });
        };
        let click = |view: &mut VisualTestContext, selector| {
            let button = view.debug_bounds(selector).unwrap_or_else(|| panic!("Missing {selector}"));
            view.simulate_click(button.center(), Modifiers::default());
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        view.update(|w, cx| editor.update(cx, |view, cx| {
            let Some(Edits::Workbook(book)) = view.opened.as_mut().map(|opened| &mut opened.edits) else { panic!("Workbook is missing") };
            book.edit_cell(0, 0, 0, CellValue::Text("North")).unwrap();
            book.edit_cell(0, 1, 0, CellValue::Text("South")).unwrap();
            book.format_cells(0, (0, 2), (0, 2), |style| {
                style.alignment.horizontal = HorizontalAlign::Right;
            }).unwrap();
            view.refresh_input(w, cx);
        }));

        select(&mut view, (0, 0), (1, 1));
        view.update(|_, cx| {
            let view = editor.read(cx);
            assert!(super::SheetTool::MergeAcross.enabled(view, cx));
            assert!(super::SheetTool::MergeCells.unavailable_reason(view, cx).unwrap().contains("A2"));
        });
        click(&mut view, "sheets-merge-center-corner");
        for option in super::SheetTool::MERGE_OPTIONS {
            assert!(view.debug_bounds(option.label()).is_some());
        }
        click(&mut view, "Merge Across");
        view.update(|_, cx| {
            let view = editor.read(cx);
            let book = view.workbook_session().unwrap();
            let merges = &book.sheet_layout(0).unwrap().merges;
            assert_eq!(merges.len(), 2);
            assert!(merges.iter().all(|merge| merge.first_row == merge.last_row && merge.last_col == 1));
            assert_eq!(view.selected_range().unwrap().dimensions(), (2, 2));
        });
        click(&mut view, "sheets-merge-center-corner");
        click(&mut view, "Unmerge Cells");
        view.update(|_, cx| {
            assert!(editor.read(cx).workbook_session().unwrap().sheet_layout(0).unwrap().merges.is_empty());
        });
        click(&mut view, "office-undo");
        view.update(|_, cx| {
            assert_eq!(editor.read(cx).workbook_session().unwrap().sheet_layout(0).unwrap().merges.len(), 2);
        });

        select(&mut view, (0, 2), (1, 3));
        click(&mut view, "sheets-merge-center-corner");
        click(&mut view, "Merge Cells");
        view.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            let merge = book.sheet_layout(0).unwrap().merge_at(1, 3).unwrap();
            assert_eq!((merge.first_row, merge.first_col, merge.last_row, merge.last_col), (0, 2, 1, 3));
            assert_eq!(book.resolved_cell_style(0, 0, 2).unwrap().alignment.horizontal, HorizontalAlign::Right);
        });
    }

    #[gpui::test]
    fn function_library_lists_search_results_in_the_sheet_sidebar(cx: &mut TestAppContext) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.update(|w, cx| {
            editor.update(cx, |view, cx| {
                view.sheets.tools_query.update(cx, |query, cx| {
                    query.set_value("Function Library", w, cx);
                });
            });
            w.draw(cx).clear(cx);
        });
        let toggle = view.debug_bounds("sheets-panel-catalog-switch").unwrap().center();
        view.simulate_click(toggle, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        let toggle = view.debug_bounds("sheets-panel-catalog-switch").unwrap().center();
        view.simulate_click(toggle, Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("sheets-tools-format").is_none());

        let functions = view.debug_bounds("sheets-tools-formulas-equation").unwrap();
        view.simulate_click(functions.center(), Modifiers::default());
        view.update(|w, cx| {
            editor.update(cx, |view, cx| {
                assert!(view.sheets.query.read(cx).value().is_empty());
                view.sheets.query.update(cx, |query, cx| {
                    query.set_value("XLOOKUP", w, cx);
                })
            });
            w.draw(cx).clear(cx);
        });
        let lookup = view.debug_bounds("sheets-function-XLOOKUP").unwrap();
        view.simulate_click(lookup.center(), Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("sheets-function-details").is_some());
        view.update(|_, cx| assert_eq!(editor.read(cx).selection, Some(Target::Cell(0, 0, 0))));
        let back = view.debug_bounds("sheets-back-to-tools").unwrap();
        view.simulate_click(back.center(), Modifiers::default());
        view.update(|w, cx| {
            assert_eq!(editor.read(cx).sheets.tools_query.read(cx).value().as_str(), "Function Library");
            w.draw(cx).clear(cx);
        });
        assert!(view.debug_bounds("sheets-tools-formulas-equation").is_some());
        view.simulate_resize(size(px(430.), px(680.)));
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert!(view.debug_bounds("sheets-formula-expand").is_some());
        assert!(view.debug_bounds("office-undo").is_some());
        assert!(view.debug_bounds("sheets-more").is_some());
    }

    #[gpui::test]
    fn function_insertion_from_focus_mode_edits_the_cell_then_returns_to_the_grid(
        cx: &mut TestAppContext,
    ) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |view, cx| view.toggle_sheet_focus(w, cx));
            w.draw(cx).clear(cx);
        });
        let functions = view.debug_bounds("sheets-insert-function").unwrap();
        view.simulate_click(functions.center(), Modifiers::default());
        view.update(|w, cx| {
            editor.update(cx, |view, cx| {
                assert!(view.sheets.focus);
                assert!(view.sheet_inspector_visible());
                view.sheets.query.update(cx, |query, cx| query.set_value("SUM", w, cx));
            });
            w.draw(cx).clear(cx);
        });
        let sum = view.debug_bounds("sheets-function-SUM").unwrap();
        view.simulate_click(sum.center(), Modifiers::default());
        view.update(|w, cx| w.draw(cx).clear(cx));
        let insert = view.debug_bounds("sheets-insert-catalog-function").unwrap();
        view.simulate_click(insert.center(), Modifiers::default());
        view.update(|_, cx| {
            let book = editor.read(cx);
            assert!(book.sheets.focus);
            assert!(!book.sheet_inspector_visible());
            assert_eq!(book.input.read(cx).value().as_str(), "=SUM()");
        });
        view.simulate_keystrokes("3 enter");
        view.run_until_parked();
        view.update(|_, cx| {
            let book = editor.read(cx);
            let result = book.formula(Target::Cell(0, 0, 0)).unwrap();
            assert_eq!(result.formula.as_deref(), Some("SUM(3)"));
            assert_eq!(result.value.unwrap().text, "3");
            assert_eq!(book.selection, Some(Target::Cell(0, 1, 0)));
        });
    }

    #[gpui::test]
    fn name_box_selects_a_range_without_scrolling_and_restores_each_sheet_view(
        cx: &mut TestAppContext,
    ) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1080.), px(680.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            w.draw(cx).clear(cx);
            editor.update(cx, |book, cx| {
                book.set_sheet_zoom(141., w, cx);
                book.sheets.gridlines = false;
                let origin = book.sheets.grid.offset();
                book.go_to.update(cx, |input, cx| {
                    input.set_value("$B$2:$C$4", w, cx);
                });
                book.go_to(w, cx);
                assert_eq!(book.sheets.grid.offset(), origin);
                let selected = book.selected_range().unwrap();
                assert_eq!((selected.first, selected.last), ((1, 1), (3, 2)));

                book.add_sheet(w, cx);
                assert_eq!(book.sheets.zoom, 100.);
                assert!(book.sheets.gridlines);
                book.set_sheet_zoom(200., w, cx);
                book.select_sheet(0, w, cx);
                assert_eq!(book.sheets.zoom, 141.);
                assert!(!book.sheets.gridlines);
                assert_eq!(book.sheets.grid.offset(), origin);
                assert_eq!(book.selected_range().unwrap().last, (3, 2));
                book.select_sheet(1, w, cx);
                assert_eq!(book.sheets.zoom, 200.);
            });
        });
    }
}
