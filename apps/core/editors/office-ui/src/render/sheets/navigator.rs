use gpui::{App, Context, Div, Focusable as _, InteractiveElement as _, Window, point, px};
use gpui_component::input::{Enter, Escape, MoveDown, MoveUp};

use super::{OfficeView, Position, cell_label};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NavigatorTarget {
    Sheet(usize),
    Range(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavigatorKey {
    Previous,
    Next,
    Open,
    Clear,
}

pub(super) struct NavigatorRange<'a> {
    pub(super) index: usize,
    pub(super) name: &'a str,
    pub(super) destination: String,
}

#[derive(Default)]
pub(super) struct NavigatorMatches<'a> {
    pub(super) sheets: Vec<(usize, &'a str)>,
    pub(super) ranges: Vec<NavigatorRange<'a>>,
}

impl NavigatorMatches<'_> {
    // Each nonempty section contributes a caption to the scrollable list.
    fn targets(&self) -> impl Iterator<Item = (NavigatorTarget, usize)> + '_ {
        let ranges_caption = self.sheets.len() + usize::from(!self.sheets.is_empty());
        self.sheets
            .iter()
            .enumerate()
            .map(|(row, &(index, _))| (NavigatorTarget::Sheet(index), row + 1))
            .chain(self.ranges.iter().enumerate().map(move |(row, range)| {
                (
                    NavigatorTarget::Range(range.index),
                    ranges_caption + 1 + row,
                )
            }))
    }
}

impl OfficeView {
    pub(super) fn navigator_matches(&self, cx: &App) -> NavigatorMatches<'_> {
        let Some(book) = self.workbook_session() else {
            return NavigatorMatches::default();
        };
        let query = self
            .sheets
            .navigation_query
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let names = book.sheet_names();
        let sheets = names
            .iter()
            .enumerate()
            .filter(|(index, name)| {
                self.worksheet_is_visible(*index)
                    && (query.is_empty() || name.to_lowercase().contains(&query))
            })
            .map(|(index, name)| (index, name.as_str()))
            .collect();
        let ranges = book
            .named_ranges()
            .iter()
            .enumerate()
            .filter_map(|(index, range)| {
                let first = range.first_cell;
                let last = range.last_cell;
                let sheet = names.get(first.0)?;
                let destination = range_destination(sheet, first, last);
                (query.is_empty()
                    || range.name.to_lowercase().contains(&query)
                    || destination.to_lowercase().contains(&query))
                .then_some(NavigatorRange {
                    index,
                    name: range.name.as_str(),
                    destination,
                })
            })
            .collect();
        NavigatorMatches { sheets, ranges }
    }

    pub(super) fn navigator_key_handlers(panel: Div, cx: &Context<Self>) -> Div {
        panel
            .capture_action(cx.listener(|view, _: &MoveUp, w, cx| {
                view.handle_navigator_key(NavigatorKey::Previous, w, cx);
            }))
            .capture_action(cx.listener(|view, _: &MoveDown, w, cx| {
                view.handle_navigator_key(NavigatorKey::Next, w, cx);
            }))
            .capture_action(cx.listener(|view, enter: &Enter, w, cx| {
                if !enter.shift && !enter.secondary {
                    view.handle_navigator_key(NavigatorKey::Open, w, cx);
                }
            }))
            .capture_action(cx.listener(|view, _: &Escape, w, cx| {
                view.handle_navigator_key(NavigatorKey::Clear, w, cx);
            }))
    }

    fn handle_navigator_key(&mut self, key: NavigatorKey, w: &mut Window, cx: &mut Context<Self>) {
        let input = self.sheets.navigation_query.read(cx);
        if !input.focus_handle(cx).is_focused(w) || input.is_composing() {
            return;
        }

        if key == NavigatorKey::Clear {
            if input.value().is_empty() && self.sheets.navigation_highlight.is_none() {
                return;
            }
            self.sheets.navigation_query.update(cx, |input, cx| {
                input.set_value("", w, cx);
            });
            self.sheets.navigation_highlight = None;
            self.sheets
                .navigation_scroll
                .set_offset(point(px(0.), px(0.)));
            cx.notify();
        } else if !self.busy() {
            let targets: Vec<_> = self.navigator_matches(cx).targets().collect();
            if targets.is_empty() {
                return;
            }
            let current = self.sheets.navigation_highlight.and_then(|target| {
                targets
                    .iter()
                    .position(|&(candidate, _)| candidate == target)
            });
            match key {
                NavigatorKey::Open => {
                    self.open_navigator_target(targets[current.unwrap_or(0)].0, w, cx)
                }
                _ => {
                    let next = if key == NavigatorKey::Previous {
                        current.map_or(targets.len() - 1, |index| index.saturating_sub(1))
                    } else {
                        current.map_or(0, |index| (index + 1).min(targets.len() - 1))
                    };
                    let (target, row) = targets[next];
                    self.sheets.navigation_highlight = Some(target);
                    self.sheets.navigation_scroll.scroll_to_item(row);
                    cx.notify();
                }
            }
        } else {
            return;
        }

        w.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn open_navigator_target(
        &mut self,
        target: NavigatorTarget,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        self.sheets.navigation_highlight = None;
        match target {
            NavigatorTarget::Sheet(index) => {
                self.select_sheet(index, w, cx);
                if self.displayed_sheet() == index
                    && self
                        .sheets
                        .navigation_query
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(w)
                {
                    self.sheets.grid.focus(w, cx);
                }
            }
            NavigatorTarget::Range(index) => {
                let Some(range) = self
                    .workbook_session()
                    .and_then(|book| book.named_ranges().get(index))
                else {
                    return;
                };
                self.go_to_range(range.first_cell, range.last_cell, w, cx);
            }
        }
        cx.notify();
    }
}

fn range_destination(sheet: &str, first: Position, last: Position) -> String {
    let start = cell_label(first);
    if first == last {
        format!("{sheet} · {start}")
    } else {
        let end = cell_label(last);
        format!("{sheet} · {start}:{end}")
    }
}
