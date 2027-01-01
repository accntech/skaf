use super::*;
use serde_json::Value;
use skaf_docs::doc::chart::{MAX_CELLS, MAX_POINTS, MAX_SERIES};

const ROWS: usize = 6;
const SERIES: usize = 3;

/// A draft keeps all data across page changes while the live inputs cover one viewport.
struct Grid {
    scatter: bool,
    categories: Vec<String>,
    series: Vec<SeriesDraft>,
}

struct SeriesDraft {
    name: String,
    values: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cell {
    Category(usize),
    Name(usize),
    Value(usize, usize),
}

impl Cell {
    fn debug_selector(self) -> String {
        match self {
            Self::Category(row) => format!("word-chart-grid-category-{row}"),
            Self::Name(series) => format!("word-chart-grid-name-{series}"),
            Self::Value(row, series) => format!("word-chart-grid-value-{row}-{series}"),
        }
    }

    fn label(self, scatter: bool) -> String {
        match self {
            Self::Category(row) if scatter => format!("X value in row {}", row + 1),
            Self::Category(row) => format!("Category {}", row + 1),
            Self::Name(series) => format!("Series {} name", series + 1),
            Self::Value(row, series) => format!("Row {}, series {}", row + 1, series + 1),
        }
    }
}

impl Grid {
    fn new(chart: &ChartSpec) -> Self {
        Self {
            scatter: chart.kind == ChartType::Scatter,
            categories: chart.categories.clone(),
            series: chart
                .series
                .iter()
                .map(|series| SeriesDraft {
                    name: series.name.clone(),
                    values: series
                        .values
                        .iter()
                        .map(|value| value.map(|v| v.to_string()).unwrap_or_default())
                        .collect(),
                })
                .collect(),
        }
    }

    fn cell(&mut self, cell: Cell) -> &mut String {
        match cell {
            Cell::Category(row) => &mut self.categories[row],
            Cell::Name(series) => &mut self.series[series].name,
            Cell::Value(row, series) => &mut self.series[series].values[row],
        }
    }

    fn can_add_row(&self) -> bool {
        self.categories.len() < MAX_POINTS
            && (self.categories.len() + 1) * self.series.len() <= MAX_CELLS
    }

    fn can_add_series(&self) -> bool {
        self.series.len() < MAX_SERIES
            && self.categories.len() * (self.series.len() + 1) <= MAX_CELLS
    }

    fn params(&self) -> Result<Value, Cell> {
        if self.scatter
            && let Some(row) = first_text_x(&self.categories)
        {
            return Err(Cell::Category(row));
        }
        let series = self
            .series
            .iter()
            .enumerate()
            .map(|(column, series)| {
                let values = series
                    .values
                    .iter()
                    .enumerate()
                    .map(|(row, text)| parse_number(text).ok_or(Cell::Value(row, column)))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(json!({"name": series.name, "values": values}))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({"data": {"categories": self.categories, "series": series}}))
    }
}

// The chart renderer uses row numbers on the X axis when the file stores X as text.
pub(super) fn first_text_x(categories: &[String]) -> Option<usize> {
    categories
        .iter()
        .position(|text| parse_number(text).is_none())
}

fn parse_number(text: &str) -> Option<Option<f64>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    text.parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
        .map(Some)
}

#[derive(Clone, Copy)]
enum EditGrid {
    RowPage(usize),
    SeriesPage(usize),
    AddRow,
    RemoveRow(usize),
    AddSeries,
    RemoveSeries(usize),
    UseRowNumbers,
}

enum PreviewState {
    Clean,
    NeedsRender,
    Ready {
        base: std::sync::Weak<skaf_docs::layout::DocLayout>,
        frame: Rc<WordPreview>,
    },
}

pub struct DataEditor {
    pub(super) target: ChartTarget,
    linked: bool,
    theme: Vec<skaf_docs::doc::Rgb>,
    grid: Grid,
    row: usize,
    series: usize,
    inputs: Vec<(Cell, Entity<InputState>)>,
    error: Option<Cell>,
    pub dialog: ::ui::dialog::Draggable,
    preview: PreviewState,
}

impl DataEditor {
    pub(super) fn new<Editor: crate::Host>(
        target: ChartTarget,
        linked: bool,
        theme: Vec<skaf_docs::doc::Rgb>,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let mut grid = Grid::new(&target.model);
        // An empty imported chart can still be filled in through the grid.
        if grid.categories.is_empty() {
            grid.categories.push(String::new());
            for series in &mut grid.series {
                series.values.push(String::new());
            }
        }
        if grid.series.is_empty() {
            grid.series.push(SeriesDraft {
                name: "Series 1".into(),
                values: vec![String::new(); grid.categories.len()],
            });
        }
        let mut data = Self {
            target,
            linked,
            theme,
            grid,
            row: 0,
            series: 0,
            inputs: Vec::new(),
            error: None,
            dialog: Default::default(),
            preview: PreviewState::Clean,
        };
        data.show_page(w, cx);
        if let Some((_, input)) = data
            .inputs
            .iter()
            .find(|(cell, _)| *cell == Cell::Value(0, 0))
        {
            input.update(cx, |input, cx| {
                input.focus(w, cx);
                input.select_all(w, cx);
            });
        }
        data
    }

    pub fn summary(&self) -> String {
        let rows = self.grid.categories.len();
        format!(
            "{rows} {} × {} series",
            if rows == 1 { "row" } else { "rows" },
            self.grid.series.len()
        )
    }

    pub(super) fn preview(&mut self, session: &mut WordSession) -> Option<Rc<WordPreview>> {
        if matches!(self.preview, PreviewState::Clean) {
            return None;
        }
        let base = Arc::downgrade(&session.layout());
        if let PreviewState::Ready {
            base: cached,
            frame,
        } = &self.preview
            && cached.ptr_eq(&base)
        {
            return Some(frame.clone());
        }
        let params = self.grid.params().ok()?;
        let (doc, selection, layout) = skaf_docs::preview_chart_data(session, &params)?;
        let preview = Rc::new(WordPreview {
            doc,
            selection,
            layout,
        });
        self.preview = PreviewState::Ready {
            base,
            frame: preview.clone(),
        };
        Some(preview)
    }

    fn row_end(&self) -> usize {
        (self.row + ROWS).min(self.grid.categories.len())
    }

    fn series_end(&self) -> usize {
        (self.series + SERIES).min(self.grid.series.len())
    }

    fn show_page<Editor: crate::Host>(&mut self, w: &mut Window, cx: &mut Context<Editor>) {
        let columns = self.series..self.series_end();
        let names = columns.clone().map(Cell::Name);
        let cells = (self.row..self.row_end()).flat_map(|row| {
            std::iter::once(Cell::Category(row))
                .chain(columns.clone().map(move |column| Cell::Value(row, column)))
        });
        self.inputs = names
            .chain(cells)
            .map(|cell| {
                let value = self.grid.cell(cell).clone();
                let input = cx.new(|cx| InputState::new(w, cx).default_value(value));
                cx.subscribe_in(&input, w, move |editor, input, event, w, cx| {
                    if !matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                        return;
                    }
                    let Some(dialog) = editor.dialog_mut() else {
                        return;
                    };
                    let Some(data) = dialog.body.chart_mut() else {
                        return;
                    };
                    if !data.inputs.iter().any(|(_, current)| current == input) {
                        return;
                    }
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        editor.dispatch(Command::Accept, w, cx);
                        return;
                    }
                    *dialog.error = None;
                    *data.grid.cell(cell) = input.read(cx).value().to_string();
                    data.preview = PreviewState::NeedsRender;
                    if data.error == Some(cell) {
                        data.error = None;
                    }
                    cx.notify();
                })
                .detach();
                (cell, input)
            })
            .collect();
    }

    fn collect_inputs(&mut self, cx: &App) {
        for (cell, input) in &self.inputs {
            let value = input.read(cx).value();
            let saved = self.grid.cell(*cell);
            if saved != value.as_str() {
                *saved = value.to_string();
            }
        }
    }

    fn navigate<Editor: crate::Host>(
        &mut self,
        action: EditGrid,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.collect_inputs(cx);
        if !matches!(action, EditGrid::RowPage(_) | EditGrid::SeriesPage(_)) {
            self.preview = PreviewState::NeedsRender;
        }
        let mut focus = None;
        match action {
            EditGrid::RowPage(start) => {
                if start < self.grid.categories.len() {
                    self.row = start;
                }
            }
            EditGrid::SeriesPage(start) => {
                if start < self.grid.series.len() {
                    self.series = start;
                }
            }
            EditGrid::AddRow if self.grid.can_add_row() => {
                let index = self.grid.categories.len();
                self.grid.categories.push(String::new());
                for series in &mut self.grid.series {
                    series.values.push(String::new());
                }
                self.row = page(index, ROWS);
                focus = Some(Cell::Category(index));
            }
            EditGrid::RemoveRow(index)
                if !self.linked
                    && self.grid.categories.len() > 1
                    && index < self.grid.categories.len() =>
            {
                self.grid.categories.remove(index);
                for series in &mut self.grid.series {
                    series.values.remove(index);
                }
                let last = self.grid.categories.len() - 1;
                self.row = page(last, ROWS).min(self.row);
                focus = Some(Cell::Category(index.min(self.row_end() - 1)));
                self.error = None;
            }
            EditGrid::AddSeries if self.grid.can_add_series() => {
                let index = self.grid.series.len();
                self.grid.series.push(SeriesDraft {
                    name: format!("Series {}", index + 1),
                    values: vec![String::new(); self.grid.categories.len()],
                });
                self.series = page(index, SERIES);
                focus = Some(Cell::Name(index));
            }
            EditGrid::RemoveSeries(index)
                if !self.linked && self.grid.series.len() > 1 && index < self.grid.series.len() =>
            {
                self.grid.series.remove(index);
                self.series = page(self.grid.series.len() - 1, SERIES).min(self.series);
                focus = Some(Cell::Name(index.min(self.series_end() - 1)));
                self.error = None;
            }
            EditGrid::UseRowNumbers if self.grid.scatter => {
                for (row, value) in self.grid.categories.iter_mut().enumerate() {
                    *value = (row + 1).to_string();
                }
                self.error = None;
            }
            _ => return,
        }
        self.show_page(w, cx);
        if let Some(cell) = focus {
            self.focus(cell, w, cx);
        }
    }

    fn focus<Editor: crate::Host>(&self, cell: Cell, w: &mut Window, cx: &mut Context<Editor>) {
        if let Some((_, input)) = self.inputs.iter().find(|(slot, _)| *slot == cell) {
            w.focus(&input.focus_handle(cx), cx);
        }
    }

    pub fn panel<Editor: crate::Host>(
        &self,
        width: Pixels,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let target = &self.target;
        let linked = self.linked;
        let theme = &self.theme;
        let total_rows = self.grid.categories.len();
        let total_series = self.grid.series.len();
        let columns = self.series_end() - self.series + 1;
        let action_width = px(if linked {
            0.
        } else if width < px(360.) {
            32.
        } else {
            40.
        });
        let width = width - action_width;
        let compact = width < px(110. * columns as f32);
        let series_actions = !linked && total_series > 1;
        // Reserve only the label width for Category so compact series names
        // and their remove buttons share the same line.
        let narrow = width < px(75. * columns as f32);
        let tight = series_actions && compact;
        let (heading_size, category_width, remove_width) = if tight && narrow {
            (10., 42., 24.)
        } else if tight {
            (11., 64., 26.)
        } else {
            (if compact { 12. } else { 13. }, 0., 32.)
        };
        let category_cell = || {
            let cell = div().min_w_0();
            if tight {
                cell.flex_none().w(px(category_width))
            } else {
                cell.flex_1()
            }
        };
        let digits = gpui::FontFeatures::new([(gpui::FontFeatureTag::expect_valid(*b"tnum"), 1)]);
        // The swatch and its gap share space with the trailing X and the series number.
        let swatches = width >= px(if series_actions { 121. } else { 88. } * columns as f32);
        let category_heading = if target.model.kind == ChartType::Scatter {
            "X value"
        } else if narrow {
            "Label"
        } else {
            "Category"
        };
        let delete = |axis: &'static str, index: usize, action| {
            let title = format!("Delete {axis} {}", index + 1);
            button(
                SharedString::from(format!("word-chart-delete-{axis}-{index}")),
                title.clone(),
                action,
                target,
                cx,
            )
            .reveal_on_focus(self.dialog.scroll_handle())
            .text_color(c.muted)
            .danger_on_hover()
            .size(px(32.))
            .p_0()
            .tip(title)
            .child(icon("x", 14.))
        };
        let cell = |slot: Cell| {
            let state = self
                .inputs
                .iter()
                .find(|(key, _)| *key == slot)
                .map(|(_, state)| state);
            let title = slot.label(self.grid.scatter);
            let name = matches!(slot, Cell::Name(_));
            let numeric = matches!(slot, Cell::Value(..))
                || (self.grid.scatter && matches!(slot, Cell::Category(_)));
            let field = div().min_w_0().children(state.map(|state| {
                let entry = ::ui::grid_field(state, self.error == Some(slot), |input| {
                    let mut input = input
                        .aria_label(title)
                        .text_size(px(13.))
                        .when(series_actions && name, |input| input.px(px(4.)).gap(px(4.)))
                        .when(compact, |input| {
                            input.text_size(px(12.)).px(px(5.)).gap(px(3.))
                        })
                        .when(tight && name, |input| {
                            input.text_size(px(heading_size)).px_0()
                        })
                        .when(numeric, |input| {
                            input.text_right().font_features(digits.clone())
                        });
                    // Pie and doughnut legends identify categories, other charts
                    // identify series. Beyond six accents the renderer mixes shades.
                    let accent = |index: usize| {
                        let slot = 4 + index % 6;
                        theme
                            .get(slot)
                            .copied()
                            .unwrap_or(skaf_docs::doc::THEME_COLORS[slot])
                    };
                    let color = match slot {
                        Cell::Category(row) if target.model.kind.is_round() && total_rows <= 6 => {
                            Some(
                                target
                                    .model
                                    .series
                                    .first()
                                    .and_then(|s| s.fill)
                                    .unwrap_or_else(|| accent(row)),
                            )
                        }
                        Cell::Name(column) if !target.model.kind.is_round() => target
                            .model
                            .series
                            .get(column)
                            .and_then(|s| s.fill)
                            .or_else(|| (total_series <= 6).then(|| accent(column))),
                        _ => None,
                    };
                    if swatches
                        && !linked
                        && let Some(color) = color
                    {
                        input = input.prefix(
                            div()
                                .size(px(if compact { 7. } else { 9. }))
                                .rounded(px(2.))
                                .bg(font_color::ink(color)),
                        );
                    }
                    input_height(input, px(28.))
                })
                .when(tight && name, |field| {
                    field.pl(px(if narrow { 1. } else { 5. })).pr_0()
                })
                .debug_selector(move || slot.debug_selector());
                self.dialog.reveal_on_focus(
                    entry,
                    ("worksheet-cell", state.entity_id()),
                    state.focus_handle(cx),
                )
            }));
            if matches!(slot, Cell::Category(_)) {
                return category_cell().child(field);
            }
            let container = div().flex_1().min_w_0().border_l_1().border_color(c.line);
            if let Cell::Name(index) = slot
                && series_actions
            {
                return container.flex().items_center().child(field.flex_1()).child(
                    delete("series", index, EditGrid::RemoveSeries(index)).w(px(remove_width)),
                );
            }
            container.child(field)
        };
        let action_cell = || {
            row()
                .flex_none()
                .w(action_width)
                .justify_center()
                .border_l_1()
                .border_color(c.line)
        };
        let mut grid = col()
            .border_1()
            .rounded(px(8.))
            .border_color(c.line)
            .overflow_hidden()
            .child(
                row()
                    .items_stretch()
                    .bg(c.footer)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        category_cell()
                            .flex()
                            .items_center()
                            .text_size(px(heading_size))
                            .child(
                                div()
                                    .pl(px(if tight && narrow {
                                        4.
                                    } else if compact {
                                        8.
                                    } else {
                                        16.
                                    }))
                                    .child(category_heading),
                            ),
                    )
                    .children(
                        (self.series..self.series_end()).map(|column| cell(Cell::Name(column))),
                    )
                    .when(!linked, |header| header.child(action_cell())),
            );
        for index in self.row..self.row_end() {
            grid = grid.child(
                row()
                    .items_stretch()
                    .border_t_1()
                    .border_color(c.line)
                    .child(cell(Cell::Category(index)))
                    .children(
                        (self.series..self.series_end())
                            .map(|column| cell(Cell::Value(index, column))),
                    )
                    .when(!linked, |row| {
                        row.child(
                            action_cell().child(
                                delete("row", index, EditGrid::RemoveRow(index))
                                    .enabled(total_rows > 1),
                            ),
                        )
                    }),
            );
        }
        let mut panel = col()
            .gap(px(8.))
            .text_size(px(13.))
            .child(
                label("Leave a value blank to skip that point.", c)
                    .text_size(px(14.))
                    .line_height(px(21.)),
            )
            .when(linked, |p| {
                p.child(label(
                    "Edits update the current Excel range when you save.",
                    c,
                ))
            })
            .when(target.model.kind.is_round() && total_series > 1, |panel| {
                panel.child(
                    label(
                        "This chart shows only the first series. Other series are saved.",
                        c,
                    )
                    .debug_selector(|| "word-chart-extra-series".into()),
                )
            })
            .when(
                self.grid.scatter && first_text_x(&self.grid.categories).is_some(),
                |panel| {
                    panel
                        .child(label(
                            "Enter numeric X values or replace them with row numbers.",
                            c,
                        ))
                        .child(
                            button(
                                "word-chart-x-row-numbers",
                                "Use row numbers for X",
                                EditGrid::UseRowNumbers,
                                target,
                                cx,
                            )
                            .outline()
                            .child("Use row numbers for X"),
                        )
                },
            );
        if total_rows > ROWS {
            panel = panel.child(pager(
                "Rows",
                self.row,
                self.row_end(),
                total_rows,
                ROWS,
                EditGrid::RowPage,
                target,
                c,
                cx,
            ));
        }
        if total_series > SERIES {
            panel = panel.child(pager(
                "Series",
                self.series,
                self.series_end(),
                total_series,
                SERIES,
                EditGrid::SeriesPage,
                target,
                c,
                cx,
            ));
        }
        panel
            .child(grid.flex_none())
            .when_some(self.error, |panel, cell| {
                panel.child(
                    div()
                        .debug_selector(|| "word-chart-grid-error".into())
                        .text_color(c.danger)
                        .child(format!(
                            "{} needs a finite number or a blank cell.",
                            cell.label(self.grid.scatter)
                        )),
                )
            })
    }

    pub fn tools<Editor: crate::Host>(&self, cx: &Context<Editor>) -> Option<Div> {
        if self.linked {
            return None;
        }
        let target = &self.target;
        let structure = row()
            .flex_wrap()
            .gap(px(6.))
            .mr_auto()
            .child(
                button(
                    "word-chart-add-row",
                    "Add row",
                    EditGrid::AddRow,
                    target,
                    cx,
                )
                .enabled(self.grid.can_add_row())
                .outline()
                .child(icon("plus", 15.))
                .child("Add row"),
            )
            .child(
                button(
                    "word-chart-add-series",
                    "Add series",
                    EditGrid::AddSeries,
                    target,
                    cx,
                )
                .enabled(self.grid.can_add_series())
                .outline()
                .child(icon("plus", 15.))
                .child("Add series"),
            );
        Some(structure)
    }
}

fn page(index: usize, length: usize) -> usize {
    index / length * length
}

fn button<Editor: crate::Host>(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    action: EditGrid,
    target: &ChartTarget,
    cx: &Context<Editor>,
) -> Button {
    let target = target.clone();
    action_button(
        id,
        title,
        cx.listener(move |editor, _, w, cx| editor.edit_chart_grid(&target, action, w, cx)),
    )
    .h(px(32.))
    .gap(px(4.))
    .px(px(9.))
    .text_size(px(12.))
}

#[expect(
    clippy::too_many_arguments,
    reason = "one pager for both axes of the chart's data grid"
)]
fn pager<Editor: crate::Host>(
    label: &'static str,
    start: usize,
    end: usize,
    count: usize,
    size: usize,
    action: fn(usize) -> EditGrid,
    target: &ChartTarget,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    row()
        .gap(px(4.))
        .child(
            div()
                .flex_1()
                .text_color(c.muted)
                .child(format!("{label} {}–{end} of {count}", start + 1)),
        )
        .child(
            button(
                SharedString::from(format!("word-chart-{label}-previous")),
                format!("Previous {}", label.to_lowercase()),
                action(start.saturating_sub(size)),
                target,
                cx,
            )
            .enabled(start > 0)
            .child(icon("chevron-left", 13.)),
        )
        .child(
            button(
                SharedString::from(format!("word-chart-{label}-next")),
                format!("Next {}", label.to_lowercase()),
                action(end),
                target,
                cx,
            )
            .enabled(end < count)
            .child(icon("chevron-right", 13.)),
        )
}

trait WordChartsDataLocal: crate::Host {
    fn edit_chart_grid(
        &mut self,
        target: &ChartTarget,
        action: EditGrid,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !target.is_current(self) || !self.word_command_enabled("chart.editData") {
            return;
        }
        if let Some(dialog) = self.dialog_mut()
            && let Some(data) = dialog.body.chart_mut()
        {
            *dialog.error = None;
            data.navigate(action, w, cx);
            cx.notify();
        }
    }
}
impl<T: crate::Host> WordChartsDataLocal for T {}

pub trait WordChartsDataExt: crate::Host {
    fn accept_chart_worksheet(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let Some(data) = self.dialog_mut().and_then(|d| d.body.chart_mut()) else {
            return Ok(());
        };
        data.collect_inputs(cx);
        let params = match data.grid.params() {
            Ok(params) => params,
            Err(cell) => {
                data.error = Some(cell);
                match cell {
                    Cell::Value(row, column) => {
                        data.row = page(row, ROWS);
                        data.series = page(column, SERIES);
                    }
                    Cell::Category(row) => data.row = page(row, ROWS),
                    Cell::Name(_) => {}
                }
                data.show_page(w, cx);
                data.focus(cell, w, cx);
                cx.notify();
                return Ok(());
            }
        };
        let target = data.target.clone();
        anyhow::ensure!(
            target.is_current(self) && self.word_command_enabled("chart.editData"),
            "The selected chart changed. Cancel and reopen the worksheet."
        );
        let original = &target.model;
        let unchanged = params["data"]["categories"] == json!(original.categories)
            && params["data"]["series"]
                == json!(
                    original
                        .series
                        .iter()
                        .map(|series| json!({
                            "name": series.name, "values": series.values
                        }))
                        .collect::<Vec<_>>()
                );
        if !unchanged {
            let revision = self.word().map(|tab| tab.session.rev());
            self.apply_word("chart.editData", params, false, w, cx);
            if revision == self.word().map(|tab| tab.session.rev()) {
                return Ok(());
            }
        }
        self.dispatch(Command::Dismiss, w, cx);
        Ok(())
    }
}
impl<T: crate::Host> WordChartsDataExt for T {}

#[cfg(test)]
mod tests {
    use super::{
        Cell, ChartSpec, ChartType, Grid, MAX_CELLS, MAX_POINTS, SeriesDraft, first_text_x,
    };

    #[test]
    fn chart_grid_keeps_decimal_numbers_and_blank_gaps() {
        let mut grid = Grid::new(&ChartSpec::sample(ChartType::Column));
        *grid.cell(Cell::Category(0)) = "North".into();
        *grid.cell(Cell::Name(1)) = "Revenue".into();
        *grid.cell(Cell::Value(0, 1)) = " -0.25 ".into();
        grid.cell(Cell::Value(1, 1)).clear();
        let data = grid.params().unwrap();
        assert_eq!(data["data"]["categories"][0], "North");
        assert_eq!(data["data"]["series"][1]["name"], "Revenue");
        assert_eq!(data["data"]["series"][1]["values"][0], -0.25);
        assert!(data["data"]["series"][1]["values"][1].is_null());
    }

    #[test]
    fn chart_grid_rejects_invalid_values_with_their_coordinates() {
        let mut grid = Grid::new(&ChartSpec::sample(ChartType::Column));
        let slot = Cell::Value(2, 1);
        for invalid in ["12 widgets", "NaN", "inf", "1e999"] {
            *grid.cell(slot) = invalid.into();
            assert_eq!(grid.params().unwrap_err(), slot);
        }
    }

    #[test]
    fn scatter_grid_requires_finite_x_values_or_blank_cells() {
        let mut grid = Grid::new(&ChartSpec::sample(ChartType::Scatter));
        grid.categories[0] = " -12.5 ".into();
        grid.categories[1].clear();
        assert!(grid.params().is_ok());
        for invalid in ["Q3", "NaN", "1e999"] {
            grid.categories[2] = invalid.into();
            assert_eq!(grid.params().unwrap_err(), Cell::Category(2));
        }
    }

    #[test]
    fn scatter_grid_detects_category_labels_left_from_a_chart_type_change() {
        let mut chart = ChartSpec::sample(ChartType::Column);
        chart.kind = ChartType::Scatter;
        assert_eq!(first_text_x(&chart.categories), Some(0));
        let mut grid = Grid::new(&chart);
        assert_eq!(grid.params().unwrap_err(), Cell::Category(0));
        for (index, value) in grid.categories.iter_mut().enumerate() {
            *value = (index + 1).to_string();
        }
        assert!(grid.params().is_ok());
        assert_eq!(chart.categories[0], "Q1");
    }

    #[test]
    fn chart_grid_respects_the_total_cell_limit() {
        let mut grid = Grid::new(&ChartSpec::sample(ChartType::Column));
        grid.categories.resize(MAX_POINTS, String::new());
        grid.series
            .resize_with(MAX_CELLS / MAX_POINTS, || SeriesDraft {
                name: String::new(),
                values: Vec::new(),
            });
        assert!(!grid.can_add_row());
        assert!(!grid.can_add_series());
    }
}
