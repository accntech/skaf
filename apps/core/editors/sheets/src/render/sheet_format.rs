use std::sync::Arc;

use desktop_shell::controls::flyout;
use gpui::{prelude::*, *};
use gpui_component::{
    Side,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use skaf_sheets_engine::{CellStyle, HorizontalAlign, TextOrientation, VerticalAlign, WorkbookSession};
use ui::surface::SurfaceExt as _;
use ui::{Button, Colors, action_button, chrome::toolbar_dropdown, col, icon, row, rule};

use super::{OfficeView, grid::BorderDrawMode, ranges::CellRange};
use crate::document::{Edits, Target};

mod alignment;
mod border_menu;
mod borders;
pub(super) mod colors;
mod font_controls;
mod number;
pub(super) use borders::BorderInk;
use alignment::AlignmentFields;
use borders::{BorderChoice, BorderEdges};
use font_controls::{FontFamilyControl, FontSizeControl};

const FONT_SIZES: [f32; 24] = [
    8., 9., 10., 11., 12., 14., 16., 18., 20., 22., 24., 26., 28., 32., 36., 40., 44., 48., 54.,
    60., 66., 72., 96., 144.,
];
const NUMBER_TOOLBAR_WIDTH: f32 = 940.;
const NUMBER_ACTIONS_WIDTH: f32 = 1360.;
const COMMA_FORMAT_ID: u32 = 43;
const NUMBER_BUTTON_SIZE: Pixels = px(26.);
const EXTRA_ALIGNMENT_TOOLBAR_WIDTH: f32 = 1600.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Font,
    Size,
    Grow,
    Shrink,
    Bold,
    Italic,
    Underline,
    Strike,
    FontColor,
    Fill,
    Left,
    Center,
    Right,
    Horizontal,
    Vertical,
    Orientation,
    DecreaseIndent,
    IncreaseIndent,
    Wrap,
    Borders,
    NumberFormat,
    Accounting,
    Percent,
    Comma,
    IncreaseDecimal,
    DecreaseDecimal,
}

use Tool::*;

const EMPHASIS: [Tool; 4] = [Bold, Italic, Underline, Strike];
const ALIGNMENT: [Tool; 3] = [Left, Center, Right];
const NUMBER_ACTIONS: [Tool; 3] = [Percent, DecreaseDecimal, IncreaseDecimal];
const SIDEBAR_GROUPS: [(&str, &str, &[Tool]); 3] = [
    (
        "sheets-properties-font",
        "Font",
        &[Font, Size, Grow, Shrink, Bold, Italic, Underline, Strike, FontColor],
    ),
    (
        "sheets-properties-alignment",
        "Alignment and appearance",
        &[Horizontal, Vertical, Orientation, DecreaseIndent, IncreaseIndent, Wrap, Fill, Borders],
    ),
    (
        "sheets-properties-number",
        "Number format",
        &[NumberFormat, Accounting, Percent, Comma, IncreaseDecimal, DecreaseDecimal],
    ),
];

impl Tool {
    fn presentation(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Font => ("sheets-font", "Font family", "type"),
            Size => ("sheets-font-size", "Font size", "font-size"),
            Grow => ("sheets-grow-font", "Increase font size", "font-increase"),
            Shrink => ("sheets-shrink-font", "Decrease font size", "font-decrease"),
            Bold => ("sheets-bold", "Bold", "bold"),
            Italic => ("sheets-italic", "Italic", "italic"),
            Underline => ("sheets-underline", "Underline", "underline"),
            Strike => ("sheets-strike", "Strikethrough", "strikethrough"),
            FontColor => ("sheets-font-color", "Font color", "font-color"),
            Fill => ("sheets-cell-fill", "Cell fill", "paragraph-shading"),
            Left => ("sheets-align-left", "Align left", "text-align-start"),
            Center => ("sheets-align-center", "Align center", "text-align-center"),
            Right => ("sheets-align-right", "Align right", "text-align-end"),
            Horizontal => (
                "sheets-horizontal-align",
                "Horizontal alignment",
                "text-align-start",
            ),
            Vertical => (
                "sheets-vertical-align",
                "Vertical alignment",
                "line-spacing",
            ),
            Orientation => ("sheets-orientation", "Text orientation", "text-orientation"),
            DecreaseIndent => (
                "sheets-decrease-indent",
                "Decrease indent",
                "sheet-indent-decrease",
            ),
            IncreaseIndent => (
                "sheets-increase-indent",
                "Increase indent",
                "sheet-indent-increase",
            ),
            Wrap => ("sheets-wrap", "Wrap text", "sheet-wrap-text"),
            Borders => ("sheets-borders", "Cell borders", "sheet-border-outside"),
            NumberFormat => ("sheets-number-format", "Number format", "office-number"),
            Accounting => ("sheets-accounting", "Accounting Number Format", "office-number"),
            Percent => ("sheets-percent", "Percent style", "percent"),
            Comma => ("sheets-comma", "Comma Style", "office-number"),
            IncreaseDecimal => ("sheets-increase-decimal", "Increase Decimal", "office-number"),
            DecreaseDecimal => ("sheets-decrease-decimal", "Decrease Decimal", "office-number"),
        }
    }

    fn picker(self) -> bool {
        matches!(
            self,
            Font | Size | FontColor | Fill | Horizontal | Vertical | Orientation | Borders | NumberFormat
        )
    }

    fn selected(self, style: &CellStyle) -> bool {
        match self {
            Bold => style.font.bold,
            Italic => style.font.italic,
            Underline => style.font.underline,
            Strike => style.font.strike,
            Left => style.alignment.horizontal == HorizontalAlign::Left,
            Center => style.alignment.horizontal == HorizontalAlign::Center,
            Right => style.alignment.horizontal == HorizontalAlign::Right,
            Wrap => style.alignment.wrap_text,
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
enum FormatChoice {
    FontColor(Option<u32>),
    Fill(Option<u32>),
    Vertical(VerticalAlign),
    Orientation(TextOrientation),
}

impl FormatChoice {
    fn apply(self, style: &mut CellStyle) {
        match self {
            Self::FontColor(color) => style.font.color = color,
            Self::Fill(color) => style.fill = color,
            Self::Vertical(alignment) => style.alignment.vertical = alignment,
            Self::Orientation(orientation) => style.alignment.orientation = orientation,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct RecentFormatting {
    font_color: Option<u32>,
    fill: Option<u32>,
    borders: BorderChoice,
    orientation: Option<TextOrientation>,
}

impl Default for RecentFormatting {
    fn default() -> Self {
        // Match the initial font color, shading, and border choices in Docs.
        Self {
            font_color: Some(0xff0000),
            fill: Some(0xd9d9d9),
            borders: BorderChoice::Bottom,
            orientation: None,
        }
    }
}

impl RecentFormatting {
    fn remember(&mut self, choice: FormatChoice) {
        match choice {
            FormatChoice::FontColor(color) => self.font_color = color,
            FormatChoice::Fill(color) => self.fill = color,
            FormatChoice::Vertical(_) => {}
            FormatChoice::Orientation(orientation) => self.orientation = Some(orientation),
        }
    }
}

#[derive(Clone)]
struct StyleTarget {
    editor: WeakEntity<OfficeView>,
    cell: Option<Target>,
    range: Option<CellRange>,
}

pub(crate) type Change = Arc<dyn Fn(&mut CellStyle) + Send + Sync>;

impl StyleTarget {
    fn matches(&self, view: &OfficeView) -> bool {
        view.selection == self.cell && view.selected_range() == self.range
    }

    fn apply(&self, change: Change, w: &mut Window, cx: &mut App) {
        self.apply_with_focus(change, true, w, cx);
    }

    fn apply_with_focus(&self, change: Change, refocus: bool, w: &mut Window, cx: &mut App) {
        let _ = self.editor.update(cx, |view, cx| {
            if self.matches(view) {
                view.apply_sheet_style(change, refocus, w, cx);
            }
        });
    }

    fn apply_choice(&self, choice: FormatChoice, w: &mut Window, cx: &mut App) {
        let _ = self.editor.update(cx, |view, cx| {
            if self.matches(view) && view.can_format_sheet(w, cx) {
                view.apply_format_choice(choice, w, cx);
            }
        });
    }

    fn restore_focus(&self, w: &mut Window, cx: &mut App) {
        let _ = self.editor.update(cx, |view, cx| {
            if self.matches(view) {
                view.restore_sheet_format_focus(w, cx);
            }
        });
    }
}

#[derive(Clone, Copy, Default)]
struct MixedStyles {
    font: bool,
    size: bool,
    number: bool,
    emphasis: [bool; 4],
    alignment: AlignmentFields,
}

pub(super) struct FormatSelection {
    key: (u64, Target, CellRange),
    mixed: MixedStyles,
}

impl FormatSelection {
    fn mixed_styles(
        view: &OfficeView,
        target: Target,
        range: CellRange,
        active: &CellStyle,
    ) -> MixedStyles {
        let Target::Cell(sheet, ..) = target else {
            return MixedStyles::default();
        };
        let mut mixed = MixedStyles {
            alignment: active.alignment.into(),
            ..MixedStyles::default()
        };
        if range.first == range.last {
            return mixed;
        }
        let key = (view.history.revision(), target, range);
        let mut cached = view.sheets.format_selection.borrow_mut();
        if let Some(state) = cached.as_ref().filter(|state| state.key == key) {
            return state.mixed;
        }
        let default = view.workbook_session().and_then(WorkbookSession::default_style).cloned().unwrap_or_default();
        if let Some(book) = view.workbook_session()
            && let Ok(styles) = book.range_cell_styles(sheet, range.first, range.last)
        {
            for style in styles {
                let style = style.unwrap_or(&default);
                mixed.font |= !font_family(active).eq_ignore_ascii_case(font_family(style));
                mixed.size |= font_size(active) != font_size(style);
                mixed.number |= active.number_format_code() != style.number_format_code();
                for (different, tool) in mixed.emphasis.iter_mut().zip(EMPHASIS) {
                    *different |= tool.selected(active) != tool.selected(style);
                }
                mixed.alignment.retain_common(style.alignment);
                if mixed.font && mixed.size && mixed.number && mixed.emphasis.into_iter().all(|different| different)
                    && mixed.alignment == AlignmentFields::default()
                {
                    break;
                }
            }
        }
        *cached = Some(Self { key, mixed });
        mixed
    }
}

#[derive(Clone)]
pub(super) struct SheetFormatting {
    target: StyleTarget,
    style: CellStyle,
    mixed: MixedStyles,
    recent: RecentFormatting,
    border_ink: BorderInk,
    border_theme: [u32; 12],
    border_draw_mode: Option<BorderDrawMode>,
    palette: Option<colors::PaletteSnapshot>,
    enabled: bool,
    editing: bool,
    c: Colors,
}

impl SheetFormatting {
    pub(super) fn read(view: &OfficeView, c: Colors, w: &Window, cx: &Context<OfficeView>) -> Self {
        let range = view.selected_range();
        let style = match view.selection {
            Some(Target::Cell(sheet, row, column)) => view
                .workbook_session()
                .and_then(|book| book.resolved_cell_style(sheet, row, column))
                .cloned()
                .unwrap_or_default(),
            _ => CellStyle::default(),
        };
        let mixed = match (view.selection, range) {
            (Some(target), Some(range)) => {
                FormatSelection::mixed_styles(view, target, range, &style)
            }
            _ => MixedStyles::default(),
        };
        Self {
            target: StyleTarget {
                editor: cx.weak_entity(),
                cell: view.selection,
                range,
            },
            style,
            mixed,
            recent: view.sheets.recent_formatting,
            border_ink: view.sheets.border_ink,
            border_theme: view.workbook_session().map(|book| *book.theme_colors()).unwrap_or_default(),
            border_draw_mode: view.sheets.grid.border_draw_mode(),
            palette: colors::PaletteSnapshot::read(view),
            enabled: view.can_format_sheet(w, cx),
            editing: view.editing_cell(w, cx),
            c,
        }
    }

    fn selected(&self, tool: Tool) -> bool {
        let mixed = EMPHASIS
            .iter()
            .position(|&candidate| candidate == tool)
            .is_some_and(|index| self.mixed.emphasis[index]);
        !mixed && tool.selected(&self.style)
    }

    pub(super) fn toolbar(&self, viewport: gpui::Size<Pixels>, merge: Option<AnyElement>) -> Div {
        let width = viewport.width;
        let font_width = match f32::from(width) {
            w if w >= 1420. => (w * 0.14).clamp(174., 226.),
            w if w >= 980. => 150.,
            w if w >= 720. => 142.,
            w if w >= 620. => 115.,
            _ => 88.,
        };
        row()
            .gap(px(4.))
            .child(self.control(Font, Some(px(font_width)), false))
            .child(self.control(Size, Some(px(58.)), false))
            .when(width >= px(860.), |bar| {
                bar.child(self.control(Grow, None, false))
                    .child(self.control(Shrink, None, false))
            })
            .when(width >= px(660.), |bar| {
                bar.child(rule(self.c))
                    .children([Bold, Italic, Underline].map(|tool| self.control(tool, None, false)))
            })
            .when(width >= px(740.), |bar| {
                bar.child(self.toolbar_picker(FontColor))
                    .child(self.toolbar_picker(Fill))
            })
            .when(width >= px(1280.), |bar| {
                bar.child(rule(self.c))
                    .children(ALIGNMENT.map(|tool| self.control(tool, None, false)))
                    .child(self.toolbar_picker(Vertical))
                    .child(self.toolbar_picker(Borders))
            })
            .when_some(merge, |bar, merge| {
                bar.child(rule(self.c)).child(
                    row().gap(px(4.)).flex_none()
                        .debug_selector(|| "sheets-wrap-merge-group".into())
                        .child(self.control(Wrap, None, false))
                        .child(merge),
                )
            })
            .when(width >= px(EXTRA_ALIGNMENT_TOOLBAR_WIDTH), |bar| {
                bar.child(self.toolbar_picker(Orientation))
                    .child(self.control(DecreaseIndent, None, false))
                    .child(self.control(IncreaseIndent, None, false))
            })
            .when(width >= px(NUMBER_TOOLBAR_WIDTH), |bar| {
                bar.child(rule(self.c)).child(
                    row()
                        .gap(px(2.))
                        .flex_none()
                        .debug_selector(|| "sheets-number-tools".into())
                        .child(self.control(NumberFormat, None, false))
                        .when(width >= px(NUMBER_ACTIONS_WIDTH), |group| {
                            group
                                .child(self.control(Accounting, None, false))
                                .children(NUMBER_ACTIONS.map(|tool| self.control(tool, None, false)))
                        }),
                )
            })
    }

    pub(super) fn sidebar(&self, query: &str) -> Option<Div> {
        let matches_section = "format".contains(query);
        let mut tools: Vec<_> = SIDEBAR_GROUPS
            .into_iter()
            .flat_map(|(_, _, tools)| tools.iter().copied())
            .filter(|tool| matches_section || tool.presentation().1.to_lowercase().contains(query))
            .map(|tool| self.control(tool, None, true))
            .collect();
        if matches_section || "format cells".contains(query) {
            tools.push(self.sidebar_format_cells());
        }
        (!tools.is_empty()).then(|| col().children(tools))
    }

    pub(super) fn property_groups(&self) -> impl Iterator<Item = (&'static str, &'static str, Div)> + '_ {
        SIDEBAR_GROUPS.into_iter().map(|(id, title, tools)| {
            let items = col()
                .children(tools.iter().map(|&tool| self.control(tool, None, true)))
                .when(tools.contains(&NumberFormat), |items| {
                    items.child(self.sidebar_format_cells())
                });
            (id, title, items)
        })
    }

    fn sidebar_format_cells(&self) -> AnyElement {
        let format = self.clone();
        action_button("sheets-format-cells-sidebar", "Format Cells", move |_, w, cx| {
            format.open_number_dialog(w, cx);
        })
        .enabled(self.enabled)
        .labeled("office-number", "Format Cells…")
        .w_full()
        .justify_start()
        .into_any_element()
    }

    pub(super) fn overflow(
        &self,
        width: Pixels,
        mut menu: PopupMenu,
        w: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        if width < px(860.) {
            menu = menu
                .item(self.action_item(Grow))
                .item(self.action_item(Shrink));
        }
        if width < px(660.) {
            menu = menu.separator();
            for tool in EMPHASIS {
                menu = menu.item(self.action_item(tool));
            }
        } else {
            menu = menu.item(self.action_item(Strike));
        }
        if width < px(740.) {
            menu = menu
                .separator()
                .item(self.overflow_color(FontColor))
                .item(self.overflow_color(Fill));
        }
        if width < px(1280.) {
            menu = self.submenu(Horizontal, menu.separator(), w, cx);
            menu = self.submenu(Vertical, menu, w, cx);
            menu = self.submenu(Borders, menu, w, cx);
        } else {
            menu = self.submenu(Horizontal, menu, w, cx);
        }
        if width < px(EXTRA_ALIGNMENT_TOOLBAR_WIDTH) {
            menu = self.submenu(Orientation, menu, w, cx);
            menu = menu.item(self.action_item(DecreaseIndent)).item(self.action_item(IncreaseIndent));
        }
        if width < px(NUMBER_TOOLBAR_WIDTH) {
            menu = self.submenu(NumberFormat, menu.separator(), w, cx);
        }
        let format = self.clone();
        menu = menu.submenu_with_icon(
            Some(icon("office-number", 16.)),
            "Accounting symbols",
            w,
            cx,
            move |menu, _, _| format.accounting_options(menu),
        );
        if width < px(NUMBER_ACTIONS_WIDTH) {
            for tool in NUMBER_ACTIONS {
                menu = menu.item(self.action_item(tool));
            }
        }
        menu.separator().item(self.format_cells_item("Format Cells…")).separator()
    }

    pub(super) fn wrap_menu_item(&self) -> PopupMenuItem {
        self.action_item(Wrap)
    }

    fn submenu(
        &self,
        tool: Tool,
        menu: PopupMenu,
        w: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let (_, label, symbol) = tool.presentation();
        if !self.enabled {
            return menu.item(
                PopupMenuItem::new(label)
                    .icon(icon(symbol, 16.))
                    .disabled(true),
            );
        }
        let format = self.clone();
        menu.submenu_with_icon(Some(icon(symbol, 16.)), label, w, cx, move |menu, w, cx| {
            format.options(tool, menu, w, cx, None)
        })
    }

    fn toolbar_picker(&self, tool: Tool) -> AnyElement {
        let (id, label, symbol) = tool.presentation();
        let orientation = self.recent.orientation.and_then(|value| {
            alignment::orientation_presentation(value).map(|(name, symbol)| (value, name, symbol))
        });
        let (symbol, choice, swatch) = match tool {
            FontColor => (
                symbol,
                Some(FormatChoice::FontColor(self.recent.font_color)),
                Some(self.recent.font_color.map_or(self.c.fg, rgb)),
            ),
            Fill => (
                symbol,
                Some(FormatChoice::Fill(self.recent.fill)),
                Some(self.recent.fill.map_or(rgba(0), rgb)),
            ),
            Borders => (
                match self.border_draw_mode {
                    Some(BorderDrawMode::Outline) => "sheet-border-draw",
                    Some(BorderDrawMode::Grid) => "sheet-border-draw-grid",
                    Some(BorderDrawMode::Erase) => "eraser",
                    None => self.recent.borders.presentation().1,
                },
                None,
                None,
            ),
            Vertical => (symbol, None, None),
            Orientation => (orientation.map_or(symbol, |(_, _, symbol)| symbol), None, None),
            _ => unreachable!(),
        };
        let drawing = tool == Borders && self.border_draw_mode.is_some();
        let style = move |button: Button| {
            let button = button.size(px(32.)).selected(drawing);
            if let Some(swatch) = swatch {
                let glyph = if tool == FontColor {
                    icon("font-color-glyph", 15.)
                } else {
                    icon(symbol, 15.).mt(px(2.)).top(px(1.5))
                };
                button.child(
                    col()
                        .items_center()
                        .child(glyph)
                        .child(div().my(px(1.)).w(px(14.)).h(px(3.)).squircle_frame(
                            px(1.),
                            swatch,
                            rgba(0x80808055),
                        )),
                )
            } else {
                button.child(ui::formatting_icon(symbol))
            }
        };
        if let Some(choice @ (FormatChoice::FontColor(_) | FormatChoice::Fill(_))) = choice {
            return self.toolbar_color(tool, id, label, choice, style);
        }
        if !self.enabled {
            return style(Button::new(id, label).tip(label).enabled(false)).into_any_element();
        }
        let target = self.target.clone();
        let recent = self.recent.borders;
        let action: Option<flyout::Action> = match tool {
            Borders => Some(Box::new(move |w, cx| {
                if drawing {
                    target.clear_border_draw_mode(w, cx);
                } else {
                    target.apply_border(recent, w, cx);
                }
            })),
            Orientation => orientation.map(|(value, _, _)| {
                Box::new(move |w: &mut Window, cx: &mut App| {
                    target.apply_choice(FormatChoice::Orientation(value), w, cx);
                }) as flyout::Action
            }),
            _ => None,
        };
        let format = self.clone();
        flyout::Picker {
            id,
            trigger: flyout::Trigger::Tool {
                title: label,
                tip: if drawing {
                    "Exit border drawing (Esc)".into()
                } else if action.is_some() {
                    let name = if tool == Orientation {
                        orientation.map_or(label, |(_, name, _)| name)
                    } else {
                        label
                    };
                    format!("Apply {name} · Hold or right-click for options")
                } else {
                    label.into()
                },
                action,
                style: Box::new(style),
            },
            menu: Box::new(move |menu, state, w, cx| {
                format.options(tool, menu, w, cx, Some(state))
            }),
        }
        .into_any_element()
    }

    fn control(&self, tool: Tool, width: Option<Pixels>, sidebar: bool) -> AnyElement {
        let (id, label, symbol) = tool.presentation();
        let id = if sidebar {
            SharedString::from(format!("{id}-sidebar"))
        } else {
            SharedString::from(id)
        };
        match tool {
            Font => {
                return FontFamilyControl {
                    id,
                    current: (!self.mixed.font).then(|| font_family(&self.style).to_owned()),
                    width: (!sidebar).then(|| width.unwrap_or(px(142.))),
                    enabled: self.enabled,
                    target: self.target.clone(),
                }
                .into_any_element();
            }
            Size => {
                return FontSizeControl {
                    id,
                    current: (!self.mixed.size).then(|| font_size(&self.style)),
                    width: (!sidebar).then(|| width.unwrap_or(px(58.))),
                    enabled: self.enabled,
                    target: self.target.clone(),
                }
                .into_any_element();
            }
            _ => {}
        }
        let selected = self.selected(tool);
        let button = if tool == NumberFormat && sidebar {
            let value = self.number_label();
            toolbar_dropdown(
                "sheets-number-format-sidebar",
                label,
                value,
                width.unwrap_or(px(142.)),
                self.enabled,
            )
            .w_full()
        } else if tool == NumberFormat {
            let current = self.number_label();
            Button::new(id.clone(), format!("{label}, {current}"))
                .description("Choose a number format")
                .tip(format!("{label} · {current}"))
                .outline()
                .enabled(self.enabled)
                .h(px(32.))
                .pl(ui::choice::TRIGGER_PADDING)
                .pr(px(4.))
                .gap(px(10.))
                .child(
                    div()
                        .debug_selector(move || format!("sheets-number-title-{current}"))
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(px(13.))
                        .child(current),
                )
                .child(
                    icon("chevron-down", 13.)
                        .text_color(self.c.fg.alpha(0.75))
                        .flex_none(),
                )
        } else {
            let button = if sidebar && matches!(tool, FontColor | Fill) {
                self.sidebar_color_button(tool, id.clone(), label)
            } else if tool.picker() {
                Button::new(id.clone(), label)
            } else {
                let target = self.target.clone();
                let format = self.clone();
                action_button(id.clone(), label, move |_, w, cx| {
                    match tool {
                        IncreaseDecimal | DecreaseDecimal => format.change_decimals(tool == IncreaseDecimal, w, cx),
                        _ => target.apply(format.change(tool), w, cx),
                    }
                })
            }
            .enabled(self.tool_enabled(tool))
            .selected(selected);
            if sidebar {
                button
                    .h(px(32.))
                    .px(px(4.))
                    .gap(px(5.))
                    .w_full()
                    .justify_start()
                    .tip(label)
                    .child(icon(symbol, 16.).flex_none())
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(tool.picker(), |b| {
                        b.child(icon("chevron-down", 12.).flex_none())
                    })
            } else if matches!(tool, Accounting | Percent | IncreaseDecimal | DecreaseDecimal) {
                button
                    .size(NUMBER_BUTTON_SIZE)
                    .p_0()
                    .tip(label)
                    .child(number_symbol(tool))
            } else {
                button
                    .size(px(32.))
                    .tip(label)
                    .child(ui::formatting_icon(symbol))
            }
        }
        .debug_selector(move || id.to_string());

        if sidebar && matches!(tool, FontColor | Fill) {
            return self.sidebar_color(tool, button);
        }
        if tool.picker() && self.enabled {
            let format = self.clone();
            let options = move |menu, w: &mut Window, cx: &mut Context<PopupMenu>| {
                format.options(tool, menu, w, cx, None)
            };
            if tool == NumberFormat {
                button.choice_menu(options).anchor(Anchor::TopLeft).into_any_element()
            } else {
                button.dropdown_menu(options).into_any_element()
            }
        } else {
            button.into_any_element()
        }
    }

    fn item(
        &self,
        label: impl Into<SharedString>,
        selected: bool,
        change: Change,
    ) -> PopupMenuItem {
        self.configure_item(PopupMenuItem::new(label), selected, change)
    }

    fn configure_item(&self, item: PopupMenuItem, selected: bool, change: Change) -> PopupMenuItem {
        let target = self.target.clone();
        item.checked(selected)
            .disabled(!self.enabled)
            .on_click(move |_, w, cx| {
                target.apply(change.clone(), w, cx);
            })
    }

    fn action_item(&self, tool: Tool) -> PopupMenuItem {
        let (_, label, symbol) = tool.presentation();
        if matches!(tool, IncreaseDecimal | DecreaseDecimal) {
            let format = self.clone();
            return PopupMenuItem::new(label)
                .disabled(!self.tool_enabled(tool))
                .on_click(move |_, w, cx| format.change_decimals(tool == IncreaseDecimal, w, cx));
        }
        self.item(label, self.selected(tool), self.change(tool))
            .disabled(!self.tool_enabled(tool))
            .icon(icon(symbol, 16.))
    }

    fn tool_enabled(&self, tool: Tool) -> bool {
        self.enabled && match tool {
            DecreaseIndent => self.mixed.alignment.indent != Some(0),
            IncreaseIndent => self.mixed.alignment.indent != Some(u8::MAX),
            _ => true,
        }
    }

    fn choice_item(
        &self,
        flyout: Option<&Entity<flyout::Flyout>>,
        label: &'static str,
        choice: FormatChoice,
        content: impl Fn() -> Div + 'static,
    ) -> PopupMenuItem {
        let target = self.target.clone();
        let choose = move |w: &mut Window, cx: &mut App| target.apply_choice(choice, w, cx);
        let item = if let Some(flyout) = flyout {
            flyout::item(flyout, label, content, choose)
        } else {
            PopupMenuItem::element(move |_, _| content())
                .accessibility_label(label)
                .on_click(move |_, w, cx| choose(w, cx))
        };
        item.disabled(!self.enabled)
    }

    fn change(&self, tool: Tool) -> Change {
        let toggle = !self.selected(tool);
        Arc::new(move |style| match tool {
            Grow | Shrink => {
                let size = font_size(style);
                let next = stepped_size(size, tool == Grow);
                if next != size {
                    style.font.size_pt = Some(next);
                }
            }
            Bold => style.font.bold = toggle,
            Italic => style.font.italic = toggle,
            Underline => style.font.underline = toggle,
            Strike => style.font.strike = toggle,
            Left => style.alignment.horizontal = HorizontalAlign::Left,
            Center => style.alignment.horizontal = HorizontalAlign::Center,
            Right => style.alignment.horizontal = HorizontalAlign::Right,
            DecreaseIndent => style.alignment.indent = style.alignment.indent.saturating_sub(1),
            IncreaseIndent if style.alignment.indent < u8::MAX => {
                style.alignment.set_indent(style.alignment.indent + 1);
            }
            Wrap => style.alignment.wrap_text = toggle,
            Accounting => style.set_builtin_number_format(44),
            Percent => style.set_builtin_number_format(9),
            Comma => style.set_builtin_number_format(COMMA_FORMAT_ID),
            _ => {}
        })
    }

    fn options(
        &self,
        tool: Tool,
        menu: PopupMenu,
        w: &mut Window,
        cx: &mut Context<PopupMenu>,
        flyout: Option<&Entity<flyout::Flyout>>,
    ) -> PopupMenu {
        if tool == Borders {
            return self.border_options(menu, w, cx, flyout);
        }
        let (_, label, _) = tool.presentation();
        let viewport_height = w.viewport_size().height;
        let mut menu = menu
            .accessibility_label(label)
            .check_side(Side::Right)
            .max_h((viewport_height - px(112.)).clamp(px(70.), px(370.)))
            .scrollable(true);
        match tool {
            Orientation => menu = self.orientation_options(menu, flyout),
            NumberFormat => return self.number_options(
                menu.max_h((viewport_height - px(112.)).clamp(px(70.), px(510.))),
                w.viewport_size().width,
                cx,
            ),
            Horizontal => {
                menu = menu.item(self.item(
                    "General",
                    self.style.alignment.horizontal == HorizontalAlign::General,
                    Arc::new(|style| style.alignment.horizontal = HorizontalAlign::General),
                ));
                for tool in [Left, Center, Right] {
                    menu = menu.item(self.action_item(tool));
                }
            }
            Vertical => {
                for (label, alignment, symbol) in [
                    ("Align top", VerticalAlign::Top, "align-top"),
                    (
                        "Align middle",
                        VerticalAlign::Center,
                        "align-vertical-center",
                    ),
                    ("Align bottom", VerticalAlign::Bottom, "align-bottom"),
                ] {
                    menu = menu.item(
                        self.choice_item(flyout, label, FormatChoice::Vertical(alignment), move || {
                            row().gap_2().child(icon(symbol, 16.)).child(label)
                        }),
                    );
                }
            }
            _ => {}
        }
        menu
    }
}

fn number_symbol(tool: Tool) -> Div {
    match tool {
        Accounting => div().text_size(px(15.)).child("$"),
        Percent => div().child(ui::formatting_icon("percent")),
        IncreaseDecimal | DecreaseDecimal => {
            let (value, arrow) = if tool == IncreaseDecimal {
                (".00", "arrow-right")
            } else {
                (".0", "arrow-left")
            };
            col()
                .items_center()
                .justify_center()
                .child(div().text_size(px(9.)).line_height(px(9.)).child(value))
                .child(icon(arrow, 10.).mt(px(-1.)))
        }
        _ => unreachable!("number toolbar action"),
    }
}

fn font_family(style: &CellStyle) -> &str {
    style.font.family.as_deref().unwrap_or("Calibri")
}

fn font_size(style: &CellStyle) -> f32 {
    style.font.size_pt.unwrap_or(11.)
}

fn stepped_size(size: f32, grow: bool) -> f32 {
    if grow {
        FONT_SIZES
            .into_iter()
            .find(|step| *step > size)
            .unwrap_or_else(|| (size + 10.).min(409.))
    } else {
        FONT_SIZES
            .into_iter()
            .rev()
            .find(|step| *step < size)
            .unwrap_or_else(|| (size - 1.).max(1.))
    }
}

pub(super) enum SheetFormatShortcut {
    Bold,
    Italic,
    Underline,
    Strike,
    Number(u32),
    OutsideBorder,
    ClearBorders,
}

impl OfficeView {
    pub(super) fn format_sheet_shortcut(
        &mut self,
        format: SheetFormatShortcut,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let formatting = SheetFormatting::read(self, ui::palette(cx), w, cx);
        let change = match format {
            SheetFormatShortcut::Bold => formatting.change(Bold),
            SheetFormatShortcut::Italic => formatting.change(Italic),
            SheetFormatShortcut::Underline => formatting.change(Underline),
            SheetFormatShortcut::Strike => formatting.change(Strike),
            SheetFormatShortcut::Number(id) => Arc::new(move |style: &mut CellStyle| {
                style.set_builtin_number_format(id);
            }),
            SheetFormatShortcut::OutsideBorder => {
                formatting.target.apply_border(BorderChoice::Outside, w, cx);
                return;
            }
            SheetFormatShortcut::ClearBorders => {
                formatting.target.apply_border(BorderChoice::None, w, cx);
                return;
            }
        };
        self.apply_sheet_style(change, true, w, cx);
    }

    pub(super) fn show_format_cells(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let format = SheetFormatting::read(self, ui::palette(cx), w, cx);
        w.defer(cx, move |w, cx| format.open_number_dialog(w, cx));
    }

    fn restore_sheet_format_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.editing_cell(w, cx) {
            self.input.update(cx, |input, cx| input.focus(w, cx));
        } else {
            self.sheets.grid.focus(w, cx);
        }
    }

    fn apply_format_choice(
        &mut self,
        choice: FormatChoice,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sheets.recent_formatting.remember(choice);
        self.apply_sheet_style(Arc::new(move |style| choice.apply(style)), true, w, cx);
    }

    fn can_format_sheet(&self, w: &Window, cx: &App) -> bool {
        !self.busy()
            && !self.browsing_formula_sheet()
            && !self.editing_formula(w, cx)
            && self.can_format_sheet_selection()
    }

    pub(super) fn can_format_sheet_selection(&self) -> bool {
        matches!(self.selection, Some(Target::Cell(sheet, row, column))
            if self.workbook_session().is_some_and(|book| {
                if let Some(range) = self.selected_range().filter(|range| range.whole_columns()) {
                    book.can_format_columns(sheet, range.first.1, range.last.1)
                } else {
                    book.can_format_cell(sheet, row, column)
                }
            }))
    }

    pub(super) fn apply_sheet_style(
        &mut self,
        change: Change,
        refocus: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_format_sheet(w, cx) {
            return;
        }
        let Some(range) = self.selected_range() else {
            return;
        };
        if refocus {
            self.restore_sheet_format_focus(w, cx);
        }
        self.commit_grouped_sheet_format(w, cx, Some(change.clone()), move |book, sheet| {
            book.format_cells(sheet, range.first, range.last, |style| change(style))
        });
    }

    fn commit_grouped_sheet_format(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        repeated: Option<Change>,
        mut apply: impl FnMut(&mut WorkbookSession, usize) -> Result<bool, skaf_sheets_engine::Error>
            + Send
            + 'static,
    ) {
        let sheets = self.grouped_worksheet_targets();
        self.run_sheet_format(w, cx, repeated, move |book| {
            let mut changed = false;
            for sheet in sheets {
                changed |= apply(book, sheet)?;
            }
            Ok(changed)
        });
    }

    pub(super) fn commit_sheet_format(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut WorkbookSession, usize) -> Result<bool, skaf_sheets_engine::Error>
            + Send
            + 'static,
    ) {
        let sheet = self.index;
        self.run_sheet_format(w, cx, None, move |book| apply(book, sheet));
    }

    fn run_sheet_format(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        repeated: Option<Change>,
        apply: impl FnOnce(&mut WorkbookSession) -> Result<bool, skaf_sheets_engine::Error>
            + Send
            + 'static,
    ) {
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                let changed = apply(&mut book)?;
                Ok(changed.then_some(book))
            },
            move |view, result, _, _| {
                if let (Some(opened), Some(book)) = (&mut view.opened, result) {
                    let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
                    let weight = previous.snapshot_weight();
                    view.history.apply(previous, weight);
                    if let Some(change) = repeated {
                        view.record_sheet_repeat(super::SheetRepeat::Format(change));
                    }
                }
            },
        );
    }
}
