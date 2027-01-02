use skaf_sheets_engine::{BorderEdge, BorderStyle, CellBorders, CellMerge};

use super::{App, CellRange, Context, OfficeView, StyleTarget, Window};
use crate::{
    document::{GRID_COLUMNS, GRID_ROWS},
    render::grid::{BorderDrawMode, BorderSide},
};

#[derive(Clone, Copy)]
pub(in crate::render) struct BorderInk {
    pub(super) style: Option<BorderStyle>,
    pub(super) color: Option<u32>,
}

impl Default for BorderInk {
    fn default() -> Self {
        Self {
            style: Some(BorderStyle::Thin),
            color: None,
        }
    }
}

impl BorderInk {
    fn edge(self) -> Option<BorderEdge> {
        self.style.map(|style| BorderEdge {
            style,
            color: self.color,
        })
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct BorderEdges {
    pub(super) top: bool,
    pub(super) bottom: bool,
    pub(super) left: bool,
    pub(super) right: bool,
    pub(super) inside_horizontal: bool,
    pub(super) inside_vertical: bool,
}

impl BorderEdges {
    const NONE: Self = Self {
        top: false,
        bottom: false,
        left: false,
        right: false,
        inside_horizontal: false,
        inside_vertical: false,
    };
    const OUTSIDE: Self = Self {
        top: true,
        bottom: true,
        left: true,
        right: true,
        ..Self::NONE
    };
    const ALL: Self = Self {
        inside_horizontal: true,
        inside_vertical: true,
        ..Self::OUTSIDE
    };
}

#[derive(Clone, Copy)]
pub(super) enum BorderChoice {
    Bottom,
    Top,
    Left,
    Right,
    None,
    All,
    Outside,
    ThickBox,
    BottomDouble,
    ThickBottom,
    TopBottom,
    TopThickBottom,
    TopDoubleBottom,
}

impl BorderChoice {
    pub(super) fn presentation(self) -> (&'static str, &'static str) {
        match self {
            Self::Bottom => ("Bottom border", "sheet-border-bottom"),
            Self::Top => ("Top border", "sheet-border-top"),
            Self::Left => ("Left border", "sheet-border-left"),
            Self::Right => ("Right border", "sheet-border-right"),
            Self::None => ("No borders", "sheet-border-none"),
            Self::All => ("All borders", "sheet-border-all"),
            Self::Outside => ("Outside borders", "sheet-border-outside"),
            Self::ThickBox => ("Thick box border", "sheet-border-thick-box"),
            Self::BottomDouble => ("Bottom double border", "sheet-border-bottom-double"),
            Self::ThickBottom => ("Thick bottom border", "sheet-border-bottom-thick"),
            Self::TopBottom => ("Top and bottom border", "sheet-border-top-bottom"),
            Self::TopThickBottom => (
                "Top and thick bottom border",
                "sheet-border-top-thick-bottom",
            ),
            Self::TopDoubleBottom => (
                "Top and double bottom border",
                "sheet-border-top-double-bottom",
            ),
        }
    }

    fn placement(self, mut ink: BorderInk) -> BorderPlacement {
        use BorderChoice::*;
        if matches!(self, None) {
            return BorderPlacement::Clear;
        }
        if matches!(self, ThickBox) {
            ink.style = Some(BorderStyle::Thick);
        }
        let edges = match self {
            All => BorderEdges::ALL,
            Outside | ThickBox => BorderEdges::OUTSIDE,
            Top => BorderEdges {
                top: true,
                ..BorderEdges::NONE
            },
            Left => BorderEdges {
                left: true,
                ..BorderEdges::NONE
            },
            Right => BorderEdges {
                right: true,
                ..BorderEdges::NONE
            },
            TopBottom | TopThickBottom | TopDoubleBottom => BorderEdges {
                top: true,
                bottom: true,
                ..BorderEdges::NONE
            },
            Bottom | BottomDouble | ThickBottom => BorderEdges {
                bottom: true,
                ..BorderEdges::NONE
            },
            None => unreachable!(),
        };
        let bottom = match self {
            ThickBottom | TopThickBottom => Some(BorderStyle::Thick),
            BottomDouble | TopDoubleBottom => Some(BorderStyle::Double),
            _ => ink.style,
        };
        BorderPlacement::Apply { edges, ink, bottom }
    }
}

#[derive(Clone, Copy)]
enum BorderPlacement {
    Clear,
    Apply {
        edges: BorderEdges,
        ink: BorderInk,
        bottom: Option<BorderStyle>,
    },
    Single {
        side: BorderSide,
        edge: Option<BorderEdge>,
        neighbor: Option<(u32, u32)>,
    },
}

impl BorderPlacement {
    fn custom(edges: BorderEdges, ink: BorderInk) -> Self {
        Self::Apply {
            edges,
            ink,
            bottom: ink.style,
        }
    }

    fn update(self, range: CellRange, cell: CellMerge, borders: &mut CellBorders) {
        match self {
            Self::Clear => *borders = CellBorders::default(),
            Self::Single {
                side,
                edge,
                neighbor,
            } => {
                let anchor = (cell.first_row, cell.first_col);
                if anchor == range.first {
                    *side.slot(borders) = edge;
                } else if Some(anchor) == neighbor {
                    *side.opposite().slot(borders) = None;
                }
            }
            Self::Apply { edges, ink, bottom } => {
                let edge = ink.edge();
                let top_boundary = cell.first_row <= range.first.0;
                let bottom_boundary = cell.last_row >= range.last.0;
                let left_boundary = cell.first_col <= range.first.1;
                let right_boundary = cell.last_col >= range.last.1;
                if top_boundary && edges.top {
                    borders.top = edge;
                } else if !top_boundary && edges.inside_horizontal {
                    // The cell above owns the shared edge. Painting both doubles its weight.
                    borders.top = None;
                }
                if bottom_boundary && edges.bottom {
                    borders.bottom = BorderInk {
                        style: bottom,
                        ..ink
                    }
                    .edge();
                } else if !bottom_boundary && edges.inside_horizontal {
                    borders.bottom = edge;
                }
                if left_boundary && edges.left {
                    borders.left = edge;
                } else if !left_boundary && edges.inside_vertical {
                    borders.left = None;
                }
                if right_boundary && edges.right || !right_boundary && edges.inside_vertical {
                    borders.right = edge;
                }
            }
        }
    }
}

impl BorderSide {
    fn slot(self, borders: &mut CellBorders) -> &mut Option<BorderEdge> {
        match self {
            Self::Top => &mut borders.top,
            Self::Bottom => &mut borders.bottom,
            Self::Left => &mut borders.left,
            Self::Right => &mut borders.right,
        }
    }

    fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    fn neighbor(self, (row, col): (u32, u32)) -> Option<(u32, u32)> {
        match self {
            Self::Top => row.checked_sub(1).map(|row| (row, col)),
            Self::Bottom => (row + 1 < GRID_ROWS).then_some((row + 1, col)),
            Self::Left => col.checked_sub(1).map(|col| (row, col)),
            Self::Right => (col + 1 < GRID_COLUMNS).then_some((row, col + 1)),
        }
    }
}

impl StyleTarget {
    fn update_borders(
        &self,
        w: &mut Window,
        cx: &mut App,
        update: impl FnOnce(&mut OfficeView, &mut Window, &mut Context<OfficeView>),
    ) {
        let _ = self.editor.update(cx, |view, cx| {
            if self.matches(view) && view.can_format_sheet(w, cx) {
                update(view, w, cx);
                view.restore_sheet_format_focus(w, cx);
                cx.notify();
            }
        });
    }

    pub(super) fn apply_border(&self, choice: BorderChoice, w: &mut Window, cx: &mut App) {
        let Some(range) = self.range else { return };
        self.update_borders(w, cx, |view, w, cx| {
            view.sheets.grid.clear_border_draw_mode();
            view.sheets.recent_formatting.borders = choice;
            view.apply_sheet_borders(
                range,
                range,
                choice.placement(view.sheets.border_ink),
                w,
                cx,
            );
        });
    }

    pub(super) fn set_border_style(
        &self,
        style: Option<BorderStyle>,
        w: &mut Window,
        cx: &mut App,
    ) {
        self.update_borders(w, cx, |view, _, _| view.sheets.border_ink.style = style);
    }

    pub(super) fn set_border_color(&self, color: Option<u32>, w: &mut Window, cx: &mut App) {
        self.update_borders(w, cx, |view, _, _| view.sheets.border_ink.color = color);
    }

    pub(super) fn set_border_draw_mode(&self, mode: BorderDrawMode, w: &mut Window, cx: &mut App) {
        self.update_borders(w, cx, |view, w, cx| {
            if view.editing_cell(w, cx) {
                return;
            }
            if view.sheets.grid.border_draw_mode() == Some(mode) {
                view.sheets.grid.clear_border_draw_mode();
            } else {
                view.sheets.grid.set_border_draw_mode(mode);
            }
        });
    }

    pub(super) fn clear_border_draw_mode(&self, w: &mut Window, cx: &mut App) {
        self.update_borders(w, cx, |view, _, _| {
            view.sheets.grid.clear_border_draw_mode()
        });
    }

    pub(super) fn apply_custom_borders(
        &self,
        edges: BorderEdges,
        ink: BorderInk,
        w: &mut Window,
        cx: &mut App,
    ) {
        let Some(range) = self.range else { return };
        self.update_borders(w, cx, |view, w, cx| {
            view.sheets.grid.clear_border_draw_mode();
            view.sheets.border_ink = ink;
            view.apply_sheet_borders(range, range, BorderPlacement::custom(edges, ink), w, cx);
        });
    }
}

impl OfficeView {
    pub(in crate::render) fn apply_drawn_sheet_border(
        &mut self,
        range: CellRange,
        mode: BorderDrawMode,
        side: Option<BorderSide>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_format_sheet(w, cx) || self.editing_cell(w, cx) {
            return;
        }
        let mut targets = range;
        let ink = self.sheets.border_ink;
        let placement = if let Some(side) = side {
            let neighbor = self.workbook_session().and_then(|book| {
                let layout = book.sheet_layout(self.index)?;
                let (row, col) = range.first;
                let (other_row, other_col) = side.neighbor(range.first)?;
                (range.first == range.last
                    && layout.merge_at(row, col).is_none()
                    && layout.merge_at(other_row, other_col).is_none()
                    && book.can_format_cell(self.index, other_row, other_col))
                .then_some((other_row, other_col))
            });
            if let Some(neighbor) = neighbor {
                targets = CellRange::new(range.first, neighbor);
            }
            BorderPlacement::Single {
                side,
                edge: if mode == BorderDrawMode::Erase {
                    None
                } else {
                    ink.edge()
                },
                neighbor,
            }
        } else {
            match mode {
                BorderDrawMode::Outline => BorderPlacement::custom(BorderEdges::OUTSIDE, ink),
                BorderDrawMode::Grid => BorderPlacement::custom(BorderEdges::ALL, ink),
                BorderDrawMode::Erase => BorderPlacement::Clear,
            }
        };
        self.apply_sheet_borders(targets, range, placement, w, cx);
    }

    fn apply_sheet_borders(
        &mut self,
        targets: CellRange,
        range: CellRange,
        placement: BorderPlacement,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_grouped_sheet_format(w, cx, None, move |book, sheet| {
            let update = |cell, style: &mut skaf_sheets_engine::CellStyle| {
                placement.update(range, cell, &mut style.borders);
            };
            if targets.whole_columns() {
                book.format_columns_with_row_edges(sheet, targets.first.1, targets.last.1, update)
            } else {
                book.format_cells_with_bounds(sheet, targets.first, targets.last, update)
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        AppContext as _, Modifiers, MouseButton, MouseMoveEvent, TestAppContext, VisualTestContext,
        px, size,
    };

    use super::*;
    use crate::{Root, document::Target};

    #[gpui::test]
    fn sheet_border_presets_and_drawing_are_undoable(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1440.), px(900.)), |w, cx| {
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut test = VisualTestContext::from_window(window.into(), cx);
        let draw = |test: &mut VisualTestContext| {
            test.run_until_parked();
            test.update(|w, cx| w.draw(cx).clear(cx));
        };
        let click = |test: &mut VisualTestContext, selector| {
            let bounds = test
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("Missing {selector}"));
            test.simulate_click(bounds.center(), Modifiers::default());
            draw(test);
        };
        let borders_at = |test: &mut VisualTestContext, row, column| {
            test.update(|_, cx| {
                editor
                    .read(cx)
                    .workbook_session()
                    .unwrap()
                    .resolved_cell_style(0, row, column)
                    .map(|style| style.borders)
                    .unwrap_or_default()
            })
        };
        draw(&mut test);
        click(&mut test, "sheet-cell-A1");
        test.simulate_keystrokes("shift-right shift-down");
        draw(&mut test);
        click(&mut test, "sheets-borders-corner");
        click(&mut test, "Thick box border");
        let top_left = borders_at(&mut test, 0, 0);
        assert_eq!(top_left.top.unwrap().style, BorderStyle::Thick);
        assert_eq!(top_left.left.unwrap().style, BorderStyle::Thick);
        assert_eq!((top_left.bottom, top_left.right), (None, None));
        assert_eq!(
            borders_at(&mut test, 1, 1).bottom.unwrap().style,
            BorderStyle::Thick
        );
        click(&mut test, "office-undo");
        assert!(borders_at(&mut test, 0, 0).is_empty());

        click(&mut test, "sheets-borders-corner");
        click(&mut test, "Draw border grid");
        let from = test.debug_bounds("sheet-cell-C3").unwrap().center();
        let to = test.debug_bounds("sheet-cell-D4").unwrap().center();
        test.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        test.simulate_event(MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
        test.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        draw(&mut test);
        assert_eq!(
            borders_at(&mut test, 2, 2).right.unwrap().style,
            BorderStyle::Thin
        );
        assert!(borders_at(&mut test, 3, 3).left.is_none());
        test.update(|_, cx| {
            let view = editor.read(cx);
            assert_eq!(view.selection, Some(Target::Cell(0, 0, 0)));
            assert_eq!(
                view.sheets.grid.border_draw_mode(),
                Some(BorderDrawMode::Grid)
            );
        });
        test.simulate_keystrokes("escape");
        draw(&mut test);
        test.update(|_, cx| assert!(editor.read(cx).sheets.grid.border_draw_mode().is_none()));

        click(&mut test, "sheets-borders-corner");
        click(&mut test, "Erase border");
        let cell = test.debug_bounds("sheet-cell-C3").unwrap();
        test.simulate_click(
            gpui::point(cell.center().x, cell.top() + px(1.)),
            Modifiers::default(),
        );
        draw(&mut test);
        assert!(borders_at(&mut test, 2, 2).top.is_none());
        assert!(borders_at(&mut test, 2, 2).right.is_some());
        test.simulate_keystrokes("escape");
        draw(&mut test);
        click(&mut test, "office-undo");
        assert!(borders_at(&mut test, 2, 2).top.is_some());
        click(&mut test, "office-undo");
        assert!(borders_at(&mut test, 2, 2).is_empty());
        assert!(borders_at(&mut test, 3, 3).is_empty());

        click(&mut test, "sheets-borders-corner");
        click(&mut test, "submenu-Line color");
        test.simulate_keystrokes("up enter");
        draw(&mut test);
        assert!(test.debug_bounds("more-line-colors").is_some());
        click(&mut test, "custom-color-swatch-0");
        assert!(test.debug_bounds("more-line-colors").is_some());
        click(&mut test, "more-line-colors-cancel");
        assert!(test.debug_bounds("more-line-colors").is_none());
        test.update(|_, cx| assert_eq!(editor.read(cx).sheets.border_ink.color, None));

        click(&mut test, "sheets-borders-corner");
        click(&mut test, "submenu-Line color");
        test.simulate_keystrokes("up enter");
        draw(&mut test);
        click(&mut test, "custom-color-swatch-20");
        test.update(|_, cx| assert_eq!(editor.read(cx).sheets.border_ink.color, None));
        click(&mut test, "border-color-apply");
        assert!(test.debug_bounds("more-line-colors").is_none());
        test.update(|_, cx| assert_eq!(editor.read(cx).sheets.border_ink.color, Some(0xe81717)));
        assert!(borders_at(&mut test, 0, 0).is_empty());

        click(&mut test, "sheets-borders-corner");
        click(&mut test, "More borders…");
        assert!(test.debug_bounds("more-borders").is_some());
        test.update(|w, cx| {
            w.dispatch_action(
                Box::new(gpui_component::dialog::Confirm { secondary: false }),
                cx,
            )
        });
        draw(&mut test);
        assert!(test.debug_bounds("more-borders-apply").is_some());
        click(&mut test, "sheet-border-edge-Top");
        click(&mut test, "more-borders-cancel");
        assert!(test.debug_bounds("more-borders-apply").is_none());
        assert!(borders_at(&mut test, 0, 0).is_empty());

        click(&mut test, "sheets-borders-corner");
        click(&mut test, "More borders…");
        test.simulate_keystrokes("escape");
        draw(&mut test);
        assert!(test.debug_bounds("more-borders-apply").is_none());

        click(&mut test, "sheets-borders-corner");
        click(&mut test, "More borders…");
        click(&mut test, "sheet-border-edge-Top");
        click(&mut test, "more-borders-apply");
        assert_eq!(borders_at(&mut test, 0, 0).top.unwrap().color, Some(0xe81717));
        assert!(borders_at(&mut test, 0, 1).top.is_some());
        assert!(borders_at(&mut test, 1, 0).top.is_none());
    }
}
