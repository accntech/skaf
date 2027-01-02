//! A bounded, paginated preview of the current worksheet's printable cells.
use std::{cell::Cell, rc::Rc};

use anyhow::{Result, anyhow, ensure};
use gpui::{Context, Div, FontWeight, Window, div, prelude::*, px, rgb};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{
    CellMerge, HeaderFooterPage, HorizontalAlign, PageMargins, PageOrientation, PageScale,
    PageSetup, PrintHeaderFooter, SheetLayout, WorkbookSession,
};
use ui::{action_button, col, row};

use super::OfficeView;
use crate::document::{GRID_COLUMNS, GRID_ROWS, column_label};
use crate::render::ranges::MAX_CELLS;

mod output;
mod pdf;
mod ruler;

const PAGES_LIMIT: usize = 250;
const CELLS_LIMIT: u64 = 100_000;
const PAGE_CELLS_LIMIT: usize = 6_000;
const PIXELS_PER_INCH: f64 = 96.;
pub(super) const PICTURE_SIDE_LIMIT: f64 = 1536.;

#[derive(Clone, Copy)]
struct Slot {
    number: u32,
    start: f64,
    size: f64,
}

#[derive(Clone)]
struct Page {
    rows: Vec<Slot>,
    columns: Vec<Slot>,
    area: CellMerge,
}

#[derive(Clone)]
struct Preview {
    book: WorkbookSession,
    sheet: usize,
    setup: PageSetup,
    header_footer: PrintHeaderFooter,
    paper: (f64, f64),
    scale: f64,
    pages: Vec<Page>,
}

impl OfficeView {
    pub(super) fn open_sheet_print_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_worksheet_preview(false, false, w, cx);
    }

    pub(super) fn open_sheet_page_break_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_worksheet_preview(true, false, w, cx);
    }

    pub(super) fn open_sheet_ruler_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_worksheet_preview(false, true, w, cx);
    }

    fn open_worksheet_preview(
        &mut self,
        page_breaks: bool,
        show_ruler: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let Some(book) = self.workbook_session().cloned() else {
            return;
        };
        let sheet = self.index;
        self.run(
            w,
            cx,
            move || Preview::new(book, sheet),
            move |_, preview, w, cx| show_preview(preview, page_breaks, show_ruler, w, cx),
        );
    }
}

fn show_preview(
    preview: Preview,
    page_breaks: bool,
    show_ruler: bool,
    w: &mut Window,
    cx: &mut Context<OfficeView>,
) {
    let editor = cx.weak_entity();
    let preview = Rc::new(preview);
    let selected = Rc::new(Cell::new(0usize));
    let ruler = Rc::new(Cell::new(show_ruler));
    let title = if page_breaks {
        "Page Break Preview"
    } else {
        "Print Preview"
    };
    w.open_dialog(cx, move |dialog, w, app| {
        let current = selected.get();
        let pages = preview.pages.len();
        let page = &preview.pages[current];
        let area = format!(
            "{}{}:{}{}",
            column_label(page.area.first_col),
            page.area.first_row + 1,
            column_label(page.area.last_col),
            page.area.last_row + 1,
        );
        let previous = action_button("sheets-print-preview-previous", "Previous Page", {
            let selected = selected.clone();
            move |_, w, _| {
                selected.set(selected.get().saturating_sub(1));
                w.refresh();
            }
        })
        .outline()
        .enabled(current > 0)
        .labeled("chevron-left", "Previous");
        let label = if page_breaks {
            format!("Page {} of {pages} · {area}", current + 1)
        } else {
            format!("Page {} of {pages}", current + 1)
        };
        let save = action_button("sheets-preview-save-pdf", "Save PDF", {
            let preview = preview.clone();
            let editor = editor.clone();
            move |_, w, cx| {
                let _ = editor.update(cx, |view, cx| {
                    output::choose_pdf(view, preview.as_ref().clone(), w, cx)
                });
            }
        })
        .outline()
        .labeled("download", "Save PDF");
        let print = action_button("sheets-preview-print", "Print", {
            let preview = preview.clone();
            let editor = editor.clone();
            move |_, w, cx| {
                let _ = editor.update(cx, |view, cx| {
                    output::choose_printer(view, preview.as_ref().clone(), w, cx)
                });
            }
        })
        .outline()
        .labeled("printer", "Print…");
        let show_ruler = ruler.get();
        let ruler_toggle = action_button("sheets-preview-toggle-ruler", "Show Rulers", {
            let ruler = ruler.clone();
            move |_, w, _| {
                ruler.set(!ruler.get());
                w.refresh();
            }
        })
        .outline()
        .selected(show_ruler)
        .labeled("", "Rulers");
        let colors = ui::palette(app);
        let body = col()
            .gap_2()
            .child(row().gap_2().child(save).child(print).child(ruler_toggle))
            .child(row().justify_between().child(label).child(previous))
            .child(preview.render(current, page_breaks, show_ruler, colors, w));
        let next = action_button("sheets-print-preview-next", "Next Page", {
            let selected = selected.clone();
            move |_, w, _| {
                selected.set((selected.get() + 1).min(pages - 1));
                w.refresh();
            }
        })
        .primary()
        .enabled(current + 1 < pages)
        .labeled("", "Next Page");
        ui::dialog::form(
            dialog,
            "sheets-print-preview",
            title,
            body,
            next,
            ui::palette(app),
        )
        .width(px(540.))
    });
}

impl Preview {
    fn new(book: WorkbookSession, sheet: usize) -> Result<Self> {
        let setup = book.page_setup(sheet)?;
        let paper = paper_size(setup)?;
        let layout = book
            .sheet_layout(sheet)
            .ok_or_else(|| anyhow!("This sheet has no printable cells."))?;
        let margins = setup.margins;
        let width = (paper.0 - margins.left - margins.right) * PIXELS_PER_INCH;
        let height = (paper.1 - margins.top - margins.bottom) * PIXELS_PER_INCH;
        ensure!(
            width > 0. && height > 0.,
            "The margins leave no room for worksheet cells."
        );
        let mut areas = book.print_areas(sheet)?;
        if areas.is_empty() {
            areas.push(occupied_area(&book, sheet, layout)?);
        }
        let area_cells = areas
            .iter()
            .map(|area| {
                u64::from(area.last_row - area.first_row + 1)
                    * u64::from(area.last_col - area.first_col + 1)
            })
            .sum::<u64>();
        ensure!(
            area_cells <= CELLS_LIMIT,
            "Choose a print area containing up to {CELLS_LIMIT} cells."
        );
        let breaks = book.manual_page_breaks(sheet)?;
        let titles = book.print_titles(sheet)?;
        for (range, label) in [(titles.rows(), "rows"), (titles.columns(), "columns")] {
            ensure!(
                range.is_none_or(|(first, last)| last - first < 150),
                "Reduce the number of repeating {label} in Print Titles."
            );
        }

        let row_size = |row| layout.row_height_px(row);
        let col_size = |column| layout.col_width_px(column);
        let heading = if setup.print_headings {
            (32., 18.)
        } else {
            (0., 0.)
        };
        let scale = match setup.scale {
            PageScale::Percent(percent) => f64::from(percent) / 100.,
            PageScale::Fit {
                width: across,
                height: down,
            } => {
                let fits = |scale| {
                    areas.iter().all(|area| {
                        let columns = across == 0
                            || page_bands(
                                area.first_col,
                                area.last_col,
                                &breaks.columns,
                                titles.columns(),
                                width / scale - heading.0,
                                col_size,
                            )
                            .is_ok_and(|bands| bands.len() <= across as usize);
                        let rows = down == 0
                            || page_bands(
                                area.first_row,
                                area.last_row,
                                &breaks.rows,
                                titles.rows(),
                                height / scale - heading.1,
                                row_size,
                            )
                            .is_ok_and(|bands| bands.len() <= down as usize);
                        rows && columns
                    })
                };
                let mut low = 0.1f64;
                let mut high = 1f64;
                for _ in 0..13 {
                    let mid = (low + high) * 0.5;
                    if fits(mid) {
                        low = mid;
                    } else {
                        high = mid;
                    }
                }
                low
            }
        };
        ensure!(
            scale > 0.,
            "Choose a positive scaling percentage in Page Setup."
        );
        let mut pages = Vec::new();
        for area in areas {
            let rows = page_bands(
                area.first_row,
                area.last_row,
                &breaks.rows,
                titles.rows(),
                height / scale - heading.1,
                row_size,
            )?;
            let columns = page_bands(
                area.first_col,
                area.last_col,
                &breaks.columns,
                titles.columns(),
                width / scale - heading.0,
                col_size,
            )?;
            ensure!(
                pages.len() + rows.len() * columns.len() <= PAGES_LIMIT,
                "The print area would create more than {PAGES_LIMIT} pages."
            );
            for (col_band, col_extent) in columns {
                for (row_band, row_extent) in &rows {
                    ensure!(
                        row_band.len() * col_band.len() <= PAGE_CELLS_LIMIT,
                        "Choose a print area or scale that fits up to {PAGE_CELLS_LIMIT} cells per page."
                    );
                    pages.push(Page {
                        rows: row_band.clone(),
                        columns: col_band.clone(),
                        area: CellMerge {
                            first_row: row_extent.0,
                            last_row: row_extent.1,
                            first_col: col_extent.0,
                            last_col: col_extent.1,
                        },
                    });
                }
            }
        }
        ensure!(
            !pages.is_empty(),
            "The print area contains only hidden rows or columns."
        );
        let header_footer = book.print_header_footer(sheet)?;
        Ok(Self {
            book,
            sheet,
            setup,
            header_footer,
            paper,
            scale,
            pages,
        })
    }

    fn render(
        &self,
        current: usize,
        show_breaks: bool,
        show_ruler: bool,
        colors: ui::Colors,
        window: &Window,
    ) -> Div {
        let page = &self.pages[current];
        let available =
            (f64::from(f32::from(window.viewport_size().height)) - 195.).clamp(240., 610.);
        let rails = if show_ruler { 22. } else { 0. };
        let zoom = ((480. - rails) / (self.paper.0 * PIXELS_PER_INCH))
            .min((available - rails) / (self.paper.1 * PIXELS_PER_INCH));
        let (width, height) = (
            self.paper.0 * PIXELS_PER_INCH,
            self.paper.1 * PIXELS_PER_INCH,
        );
        let margin = self.setup.margins;
        let (left, top) = (margin.left * PIXELS_PER_INCH, margin.top * PIXELS_PER_INCH);
        let (print_width, print_height) = (
            width - (margin.left + margin.right) * PIXELS_PER_INCH,
            height - (margin.top + margin.bottom) * PIXELS_PER_INCH,
        );
        let scale = self.scale * zoom;
        let column_heading = if self.setup.print_headings { 32. } else { 0. };
        let row_heading = if self.setup.print_headings { 18. } else { 0. };
        let layout = self.book.sheet_layout(self.sheet);
        let mut grid = div()
            .absolute()
            .left(pixels(left * zoom))
            .top(pixels(top * zoom))
            .w(pixels(print_width * zoom))
            .h(pixels(print_height * zoom))
            .overflow_hidden();
        if show_breaks {
            grid = grid.border_1().border_color(rgb(0x346ecc));
        }
        if self.setup.print_headings {
            for slot in &page.columns {
                grid = grid.child(
                    box_at(
                        (column_heading + slot.start) * scale,
                        0.,
                        slot.size * scale,
                        row_heading * scale,
                    )
                    .text_size(pixels(9. * scale))
                    .text_color(rgb(0x555555))
                    .child(column_label(slot.number)),
                );
            }
            for slot in &page.rows {
                grid = grid.child(
                    box_at(
                        0.,
                        (row_heading + slot.start) * scale,
                        column_heading * scale,
                        slot.size * scale,
                    )
                    .text_size(pixels(9. * scale))
                    .text_color(rgb(0x555555))
                    .child((slot.number + 1).to_string()),
                );
            }
        }
        for row in &page.rows {
            for column in &page.columns {
                let merge = layout.and_then(|layout| layout.merge_at(row.number, column.number));
                if merge.is_some_and(|merge| {
                    (row.number, column.number) != (merge.first_row, merge.first_col)
                }) {
                    continue;
                }
                let (w, h) = merge.map_or((column.size, row.size), |merge| {
                    (
                        span(column, &page.columns, merge.last_col),
                        span(row, &page.rows, merge.last_row),
                    )
                });
                let mut cell = box_at(
                    (column_heading + column.start) * scale,
                    (row_heading + row.start) * scale,
                    w * scale,
                    h * scale,
                );
                if self.setup.print_gridlines || show_breaks {
                    cell = cell.border_r_1().border_b_1().border_color(rgb(0xe4e4e4));
                }
                if let Some(style) =
                    self.book
                        .resolved_cell_style(self.sheet, row.number, column.number)
                {
                    let font = &style.font;
                    cell = cell
                        .when_some(style.fill, |cell, fill| cell.bg(rgb(fill)))
                        .when_some(font.color, |cell, color| cell.text_color(rgb(color)))
                        .when(font.bold, |cell| cell.font_weight(FontWeight::BOLD))
                        .when(font.italic, |cell| cell.italic())
                        .when(
                            style.alignment.horizontal == HorizontalAlign::Right,
                            |cell| cell.justify_end(),
                        )
                        .when(
                            style.alignment.horizontal == HorizontalAlign::Center,
                            |cell| cell.justify_center(),
                        );
                }
                if let Ok(Some(value)) =
                    self.book
                        .formatted_cell(self.sheet, row.number, column.number)
                {
                    cell = cell.child(div().truncate().child(value.text));
                }
                grid = grid.child(
                    cell.text_size(pixels((12. * scale).max(4.)))
                        .px(pixels(scale)),
                );
            }
        }
        let header = header_variant(&self.header_footer, current);
        let name = self
            .book
            .sheet_names()
            .get(self.sheet)
            .map_or("", String::as_str);
        let header_scale = if self.header_footer.scale_with_document {
            self.scale
        } else {
            1.
        } * zoom;
        let header_left = if self.header_footer.align_with_margins {
            left
        } else {
            24.
        };
        let header_width = if self.header_footer.align_with_margins {
            print_width
        } else {
            width - 48.
        };
        let header_row = |text: &str, y: f64| {
            let sections = header_sections(text, name, current + 1, self.pages.len());
            row()
                .absolute()
                .left(pixels(header_left * zoom))
                .top(pixels(y * zoom))
                .w(pixels(header_width * zoom))
                .text_size(pixels((12. * header_scale).max(4.)))
                .child(div().flex_1().truncate().child(sections[0].clone()))
                .child(
                    div()
                        .flex_1()
                        .text_center()
                        .truncate()
                        .child(sections[1].clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .text_right()
                        .truncate()
                        .child(sections[2].clone()),
                )
        };
        let paper = div()
            .debug_selector(move || format!("sheets-print-page-{}", current + 1))
            .mx_auto()
            .relative()
            .overflow_hidden()
            .w(pixels(width * zoom))
            .h(pixels(height * zoom))
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgb(0xc8c8c8))
            .text_color(rgb(0x171717))
            .child(grid)
            .child(header_row(&header.header, margin.header * PIXELS_PER_INCH))
            .child(header_row(
                &header.footer,
                height - margin.footer * PIXELS_PER_INCH - 12.,
            ));
        if show_ruler {
            ruler::frame(self, paper, zoom, colors)
        } else {
            paper
        }
    }
}

pub(super) fn sheet_range_picture_pdf(
    book: WorkbookSession,
    sheet: usize,
    area: CellMerge,
) -> Result<Vec<u8>> {
    ensure!(
        area.first_row <= area.last_row
            && area.last_row < GRID_ROWS
            && area.first_col <= area.last_col
            && area.last_col < GRID_COLUMNS
            && u64::from(area.last_row - area.first_row + 1)
                * u64::from(area.last_col - area.first_col + 1)
                <= MAX_CELLS as u64,
        "Select up to {MAX_CELLS} cells to paste as a picture."
    );
    let layout = book
        .sheet_layout(sheet)
        .ok_or_else(|| anyhow!("The picture source sheet is unavailable."))?;
    let (rows, height) = picture_axis(area.first_row..=area.last_row, |row| {
        layout.row_height_px(row)
    });
    let (columns, width) = picture_axis(area.first_col..=area.last_col, |column| {
        layout.col_width_px(column)
    });
    ensure!(
        width > 0. && height > 0.,
        "Select visible cells to paste as a picture."
    );
    let scale = (PICTURE_SIDE_LIMIT / width.max(height)).min(1.);
    let setup = PageSetup {
        margins: PageMargins {
            left: 0.,
            right: 0.,
            top: 0.,
            bottom: 0.,
            header: 0.,
            footer: 0.,
        },
        print_gridlines: layout.show_gridlines,
        ..PageSetup::default()
    };
    Preview {
        book,
        sheet,
        setup,
        header_footer: PrintHeaderFooter::default(),
        paper: (
            width * scale / PIXELS_PER_INCH,
            height * scale / PIXELS_PER_INCH,
        ),
        scale,
        pages: vec![Page {
            rows,
            columns,
            area,
        }],
    }
    .pdf_bytes()
}

fn picture_axis(
    indices: std::ops::RangeInclusive<u32>,
    size_of: impl Fn(u32) -> f64,
) -> (Vec<Slot>, f64) {
    let mut extent = 0.;
    let slots = indices
        .filter_map(|number| {
            let size = size_of(number);
            if size <= 0. {
                return None;
            }
            let start = extent;
            extent += size;
            Some(Slot {
                number,
                start,
                size,
            })
        })
        .collect();
    (slots, extent)
}

fn box_at(x: f64, y: f64, width: f64, height: f64) -> Div {
    row()
        .absolute()
        .left(pixels(x))
        .top(pixels(y))
        .w(pixels(width))
        .h(pixels(height))
        .overflow_hidden()
}

fn pixels(value: f64) -> gpui::Pixels {
    px(value as f32)
}

fn span(first: &Slot, axis: &[Slot], last: u32) -> f64 {
    axis.iter()
        .skip_while(|slot| slot.number != first.number)
        .take_while(|slot| slot.number <= last)
        .last()
        .map_or(first.size, |slot| slot.start + slot.size - first.start)
}

fn occupied_area(book: &WorkbookSession, sheet: usize, layout: &SheetLayout) -> Result<CellMerge> {
    let rows = book.row_extents(sheet)?;
    let Some((&first_row, _)) = rows.first_key_value() else {
        return Ok(CellMerge {
            first_row: 0,
            first_col: 0,
            last_row: 0,
            last_col: 0,
        });
    };
    let mut area = CellMerge {
        first_row,
        first_col: u32::MAX,
        last_row: *rows.last_key_value().unwrap().0,
        last_col: *rows.values().max().unwrap(),
    };
    for row in rows.keys() {
        if let Some(first) = book.row_cell_columns(sheet, *row)?.next() {
            area.first_col = area.first_col.min(first);
        }
        if area.first_col == 0 {
            break;
        }
    }
    area.first_col = area.first_col.min(area.last_col);
    for merge in &layout.merges {
        if merge.first_row <= area.last_row
            && merge.last_row >= area.first_row
            && merge.first_col <= area.last_col
            && merge.last_col >= area.first_col
        {
            area.first_row = area.first_row.min(merge.first_row);
            area.first_col = area.first_col.min(merge.first_col);
            area.last_row = area.last_row.max(merge.last_row);
            area.last_col = area.last_col.max(merge.last_col);
        }
    }
    Ok(area)
}

fn paper_size(setup: PageSetup) -> Result<(f64, f64)> {
    let (width, height) = match setup.paper_size {
        None | Some(1 | 2) => (8.5, 11.),
        Some(3 | 4) => (11., 17.),
        Some(5) => (8.5, 14.),
        Some(7) => (7.25, 10.5),
        Some(8) => (297. / 25.4, 420. / 25.4),
        Some(9 | 10) => (210. / 25.4, 297. / 25.4),
        Some(11) => (148. / 25.4, 210. / 25.4),
        _ => {
            return Err(anyhow!(
                "Choose a paper size in Page Setup to preview this worksheet."
            ));
        }
    };
    Ok(if setup.orientation == PageOrientation::Landscape {
        (height, width)
    } else {
        (width, height)
    })
}

type Band = (Vec<Slot>, (u32, u32));

fn page_bands(
    first: u32,
    last: u32,
    manual: &[u32],
    repeat: Option<(u32, u32)>,
    capacity: f64,
    size_of: impl Fn(u32) -> f64,
) -> Result<Vec<Band>> {
    ensure!(
        capacity > 0.,
        "The printable area is too small at this scale."
    );
    let mut bands = Vec::new();
    let mut next = first;
    while next <= last {
        let mut slots = Vec::new();
        let mut extent = 0.;
        if let Some((repeat_first, repeat_last)) = repeat {
            for number in
                (repeat_first..=repeat_last).filter(|&number| number < next || number > last)
            {
                let size = size_of(number);
                if size > 0. {
                    slots.push(Slot {
                        number,
                        start: extent,
                        size,
                    });
                    extent += size;
                }
            }
        }
        ensure!(
            extent < capacity,
            "The repeated titles fill a page. Reduce their size or change the scale."
        );
        let start = next;
        let mut data_count = 0;
        while next <= last {
            let size = size_of(next);
            if data_count > 0 && (manual.binary_search(&next).is_ok() || extent + size > capacity) {
                break;
            }
            if size > 0. {
                slots.push(Slot {
                    number: next,
                    start: extent,
                    size,
                });
                extent += size;
                data_count += 1;
            }
            next += 1;
        }
        if data_count > 0 {
            bands.push((slots, (start, next - 1)));
        }
        ensure!(
            bands.len() <= PAGES_LIMIT,
            "The print area would create more than {PAGES_LIMIT} pages."
        );
    }
    Ok(bands)
}

fn header_variant(settings: &PrintHeaderFooter, page: usize) -> &HeaderFooterPage {
    if page == 0 && settings.different_first_page {
        &settings.first
    } else if page % 2 == 1 && settings.different_even_pages {
        &settings.even
    } else {
        &settings.standard
    }
}

fn header_sections(source: &str, name: &str, page: usize, pages: usize) -> [String; 3] {
    let mut sections = std::array::from_fn(|_| String::new());
    let mut part = 1;
    let mut characters = source.chars().peekable();
    while let Some(char) = characters.next() {
        if char != '&' {
            sections[part].push(char);
            continue;
        }
        match characters.next() {
            Some('L') => part = 0,
            Some('C') => part = 1,
            Some('R') => part = 2,
            Some('P') => sections[part].push_str(&page.to_string()),
            Some('N') => sections[part].push_str(&pages.to_string()),
            Some('A') => sections[part].push_str(name),
            Some('&') | None => sections[part].push('&'),
            Some('"') => {
                for char in characters.by_ref() {
                    if char == '"' {
                        break;
                    }
                }
            }
            Some('0'..='9') => while characters.next_if(char::is_ascii_digit).is_some() {},
            Some('K') => {
                let _ = characters.by_ref().take(6).count();
            }
            Some('B' | 'I' | 'U' | 'E' | 'S' | 'X' | 'Y' | 'O' | 'H') => {}
            Some(other) => {
                sections[part].push('&');
                sections[part].push(other);
            }
        }
    }
    sections
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size,
    };
    use skaf_sheets_engine::{
        CellValue, DimensionChange, PageBreakChange, PrintTitles, WorksheetAxis, new_workbook,
    };

    use super::*;
    use crate::{PreparedOffice, Root};

    fn preview_book() -> Result<WorkbookSession> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.set_print_area(
            0,
            Some(CellMerge {
                first_row: 0,
                first_col: 0,
                last_row: 7,
                last_col: 2,
            }),
        )?;
        book.set_print_titles(0, PrintTitles::from_ranges("1", "")?)?;
        book.change_page_breaks(
            0,
            PageBreakChange::Insert {
                row: Some(4),
                column: None,
            },
        )?;
        for number in 0..8 {
            book.set_cell(0, number, 0, CellValue::Number(f64::from(number * 50)))?;
            book.set_cell(0, number, 1, CellValue::Text("Quarterly totals"))?;
        }
        book.set_cell(0, 0, 0, CellValue::Text("Amount"))?;
        book.set_cell(0, 0, 1, CellValue::Text("Description"))?;
        Ok(book)
    }

    #[test]
    fn preview_uses_print_area_manual_breaks_repeating_titles_and_staged_cells() -> Result<()> {
        let mut book = preview_book()?;
        book.change_dimensions(&[0], WorksheetAxis::Row, 2..=2, DimensionChange::Hide)?;
        book.change_dimensions(&[0], WorksheetAxis::Column, 2..=2, DimensionChange::Hide)?;
        book.set_cell(0, 25, 25, CellValue::Text("Outside print area"))?;
        let preview = Preview::new(book, 0)?;
        assert_eq!(preview.pages.len(), 2);
        assert_eq!(
            (
                preview.pages[0].area.first_row,
                preview.pages[0].area.last_row
            ),
            (0, 3)
        );
        assert_eq!(
            (
                preview.pages[1].area.first_row,
                preview.pages[1].area.last_row
            ),
            (4, 7)
        );
        assert!(preview.pages[0].rows.iter().all(|row| row.number != 2));
        assert!(
            preview.pages[0]
                .columns
                .iter()
                .all(|column| column.number != 2)
        );
        assert_eq!(
            preview.pages[1]
                .rows
                .iter()
                .map(|row| row.number)
                .collect::<Vec<_>>(),
            [0, 4, 5, 6, 7]
        );
        assert_eq!(
            preview.book.formatted_cell(0, 0, 0)?.unwrap().text,
            "Amount"
        );
        assert_eq!(
            header_sections("&L&A&CPage &P of &N&R&&", "Sheet1", 2, 3),
            ["Sheet1", "Page 2 of 3", "&"]
        );
        Ok(())
    }

    #[test]
    fn worksheet_pdf_uses_the_same_page_bands_as_preview() -> Result<()> {
        let mut book = preview_book()?;
        book.set_cell(0, 25, 25, CellValue::Text("Outside print area"))?;
        let preview = Preview::new(book, 0)?;
        assert_eq!(preview.pages.len(), 2);
        let bytes = preview.pdf_bytes()?;
        assert!(bytes.starts_with(b"%PDF-"));
        if let Some(path) = std::env::var_os("SKAF_SHEET_OUTPUT_PDF") {
            std::fs::write(path, bytes)?;
        }
        Ok(())
    }

    #[test]
    fn page_break_preview_shows_current_sheet_and_advances_to_second_page() -> Result<()> {
        let output = std::env::var_os("SKAF_PRINT_CONTENT_CAPTURE").map(PathBuf::from);
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("Page preview.xlsx");
        std::fs::write(&path, preview_book()?.save_bytes()?)?;
        let prepared = PreparedOffice::open(path)?;
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if output.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1040.), px(800.)), |w, cx| {
                ui::theme::set_theme(
                    ui::Colors::new(true),
                    ui::theme::DEFAULT_FONT_FAMILY.into(),
                    w,
                    cx,
                );
                let view = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(view.clone());
                cx.new(|cx| Root::new(view, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let draw = |cx: &mut HeadlessAppContext| {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))
        };
        draw(&mut cx)?;
        cx.update_window(window, |_, w, cx| {
            editor.update(cx, |view, cx| view.open_sheet_page_break_preview(w, cx));
        })?;
        draw(&mut cx)?;
        let mut app = TestAppContext::single();
        app.app = cx.app.clone();
        let mut visual = VisualTestContext::from_window(window, &app);
        assert!(visual.debug_bounds("sheets-print-preview").is_some());
        assert!(visual.debug_bounds("sheets-preview-save-pdf").is_some());
        assert!(visual.debug_bounds("sheets-preview-print").is_some());
        let next = visual.debug_bounds("sheets-print-preview-next").unwrap();
        visual.simulate_click(next.center(), Modifiers::default());
        draw(&mut cx)?;
        assert!(visual.debug_bounds("sheets-print-page-2").is_some());
        if let Some(output) = &output {
            std::fs::create_dir_all(output)?;
            cx.capture_screenshot(window)?
                .save(output.join("page-break-preview.png"))?;
        }
        assert!(visual.debug_bounds("sheets-print-rulers").is_none());
        let ruler = visual.debug_bounds("sheets-preview-toggle-ruler").unwrap();
        visual.simulate_click(ruler.center(), Modifiers::default());
        draw(&mut cx)?;
        assert!(visual.debug_bounds("sheets-print-rulers").is_some());
        if let Some(output) = output {
            cx.capture_screenshot(window)?
                .save(output.join("print-rulers.png"))?;
        }
        Ok(())
    }
}
