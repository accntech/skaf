use std::collections::HashMap;

use craft_pdf::cos::content::ops;

use super::{
    Binding, BookletSubset, DecodeBudget, Dict, Document, Layout, Matrix, Object, Orientation, PAPERS, PageOrder, PrintError, Settings, SizeMode,
    imposition::decoded_contents,
};

pub const LABEL_MARGIN: f64 = 8.0;
pub const MARGIN: f64 = 18.0;
pub const MAX_CREEP: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub page: usize,
    pub matrix: Matrix,
    pub clip: [f64; 4],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub size: (f64, f64),
    pub placed: Vec<Placement>,
    pub borders: Vec<[f64; 4]>,
    pub lines: Vec<[f64; 4]>,
}

pub fn cups_orientation(sheets: &[Sheet]) -> Option<(String, String)> {
    let first = sheets.first()?;
    std::iter::once(first).chain(&sheets[1..]).all(|page| page.size.0 > page.size.1).then(|| ("orientation-requested".into(), "4".into()))
}

pub fn add_cups_orientation(options: &mut Vec<(String, String)>, sheets: &[Sheet]) {
    if !cfg!(windows)
        && let Some(option) = cups_orientation(sheets)
        && !options.iter().any(|(name, _)| name.eq_ignore_ascii_case(&option.0))
    {
        options.push(option);
    }
}

fn portrait((w, h): (f64, f64)) -> (f64, f64) {
    (w.min(h), w.max(h))
}

pub fn matching_paper((w, h): (f64, f64)) -> Option<usize> {
    if !(w.is_finite() && h.is_finite()) {
        return None;
    }
    let size = portrait((w, h));
    PAPERS.iter().position(|&(_, (width, height))| (width - size.0).abs() <= 0.5 && (height - size.1).abs() <= 0.5)
}

fn paper(settings: &Settings, auto_landscape: bool) -> (f64, f64) {
    let (w, h) = portrait(settings.paper);
    let turn = match settings.orientation {
        Orientation::Auto => auto_landscape,
        Orientation::Landscape => true,
        Orientation::Portrait => false,
    };
    if turn { (h, w) } else { (w, h) }
}

pub fn text_reads_up(doc: &Document, index: usize) -> bool {
    let pages = baya_pdf_model::pages(doc);
    pages.get(index).is_some_and(|page| page_reads_up(doc, page))
}

pub fn texts_read_up(doc: &Document, indices: &[usize]) -> Vec<bool> {
    let pages = baya_pdf_model::pages(doc);
    let mut known = HashMap::new();
    indices.iter().map(|&index| *known.entry(index).or_insert_with(|| pages.get(index).is_some_and(|page| page_reads_up(doc, page)))).collect()
}

fn page_reads_up(doc: &Document, page: &baya_pdf_model::Page) -> bool {
    let mut budget = DecodeBudget::page();
    let Some(content) = decoded_contents(doc, &page.dict, &mut budget) else { return false };
    let transform = Matrix(page.view_matrix(doc)).invert().unwrap_or_default();
    let inherited = page.dict.get(b"Resources").map(|entry| doc.resolve(entry));
    let empty = Dict::new();
    let resources = inherited.as_deref().and_then(Object::as_dict).unwrap_or(&empty);
    let mut weight = 0;
    text_direction(doc, &content, resources, transform, 0, &mut weight, &mut budget);
    weight > 0
}

pub(crate) fn text_direction(doc: &Document, data: &[u8], resources: &Dict, base: Matrix, level: usize, score: &mut i64, budget: &mut DecodeBudget) {
    let mut saved = Vec::new();
    let mut skipped_saves = 0usize;
    let mut page_matrix = base;
    let mut text_matrix = Matrix::IDENTITY;
    let objects = resources.get(b"XObject").map(|value| doc.resolve(value));
    let objects = objects.as_deref().and_then(Object::as_dict);
    for operator in ops(data) {
        match operator.op.as_slice() {
            b"q" if saved.len() < 256 => saved.push(page_matrix),
            b"q" => skipped_saves = skipped_saves.saturating_add(1),
            b"Q" if skipped_saves != 0 => skipped_saves -= 1,
            b"Q" => page_matrix = saved.pop().unwrap_or(base),
            b"cm" => {
                if let Some(matrix) = Matrix::from_operands(&operator.operands) {
                    page_matrix = matrix.then(&page_matrix);
                }
            }
            b"BT" => text_matrix = Matrix::IDENTITY,
            b"Tm" => text_matrix = Matrix::from_operands(&operator.operands).unwrap_or_default(),
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                let [x, y, ..] = text_matrix.then(&page_matrix).0;
                if y.abs() > x.abs() {
                    *score = score.saturating_add(if y.is_sign_negative() { -1 } else { 1 });
                }
            }
            b"Do" if level < 4 => {
                let Some(entry) = operator.name(0).and_then(|name| objects.and_then(|dict| dict.get(name))) else { continue };
                let stream = doc.resolve(entry);
                let Object::Stream(form) = stream.as_ref() else { continue };
                if !form.dict.get(b"Subtype").is_some_and(|value| doc.resolve(value).as_name() == Some(b"Form")) || !budget.enter_form() {
                    continue;
                }
                let Ok(decoded) = budget.decode(form) else { continue };
                let local = form.dict.get(b"Resources").map(|value| doc.resolve(value));
                let child_resources = local.as_deref().and_then(Object::as_dict).unwrap_or(resources);
                let matrix = form
                    .dict
                    .get(b"Matrix")
                    .and_then(|value| doc.resolve(value).as_array().and_then(|parts| Matrix::from_operands(parts)))
                    .unwrap_or_default()
                    .then(&page_matrix);
                text_direction(doc, &decoded, child_resources, matrix, level + 1, score, budget);
            }
            _ => {}
        }
    }
}

type Rect = [f64; 4];

fn dimensions([x0, y0, x1, y1]: Rect) -> (f64, f64) {
    (x1 - x0, y1 - y0)
}

fn page_box((w, h): (f64, f64), margin: f64) -> Rect {
    [margin, margin, w - margin, h - margin]
}

fn turned((w, h): (f64, f64), quarter: u8) -> (f64, f64) {
    if quarter.is_multiple_of(2) { (w, h) } else { (h, w) }
}

fn fit((w, h): (f64, f64), (available_w, available_h): (f64, f64)) -> f64 {
    (available_w / w).min(available_h / h)
}

fn centered(page: usize, clip: Rect, cell: Rect, scale: f64, quarter: u8) -> Placement {
    let rotate = match quarter % 4 {
        1 => Matrix([0.0, scale, -scale, 0.0, 0.0, 0.0]),
        2 => Matrix([-scale, 0.0, 0.0, -scale, 0.0, 0.0]),
        3 => Matrix([0.0, -scale, scale, 0.0, 0.0, 0.0]),
        _ => Matrix([scale, 0.0, 0.0, scale, 0.0, 0.0]),
    };
    let [left, bottom, right, top] = rotate.bbox(clip);
    let mut matrix = rotate;
    matrix.0[4] = cell[0].midpoint(cell[2]) - left.midpoint(right);
    matrix.0[5] = cell[1].midpoint(cell[3]) - bottom.midpoint(top);
    Placement { page, matrix, clip }
}

fn one(size: (f64, f64), placement: Placement) -> Sheet {
    Sheet { size, placed: vec![placement], ..Sheet::default() }
}

fn area_for(settings: &Settings, pages: &[usize], sizes: &[(f64, f64)]) -> Result<Option<Rect>, PrintError> {
    let Some([a, b, c, d]) = settings.area else { return Ok(None) };
    if !matches!(settings.layout, Layout::Size(_)) {
        return Err(PrintError::Invalid("an area prints with Fit, Actual size, Shrink or a custom scale".into()));
    }
    let invalid = || PrintError::Invalid("the selected area is empty or not on one page".into());
    let [page] = pages else { return Err(invalid()) };
    if [a, b, c, d].iter().any(|value| !value.is_finite()) {
        return Err(invalid());
    }
    let (w, h) = sizes[*page];
    let cropped = [a.min(c).max(0.0), b.min(d).max(0.0), a.max(c).min(w), b.max(d).min(h)];
    let (w, h) = dimensions(cropped);
    (w >= 1.0 && h >= 1.0).then_some(Some(cropped)).ok_or_else(invalid)
}

pub fn layout(sizes: &[(f64, f64)], settings: &Settings) -> Result<Vec<Sheet>, PrintError> {
    let pages: Vec<_> = settings.pages.iter().copied().filter(|&page| page < sizes.len()).collect();
    if pages.is_empty() {
        return Err(PrintError::NoPages);
    }
    let (w, h) = settings.paper;
    if w < 72.0 || h < 72.0 || !w.is_finite() || !h.is_finite() {
        return Err(PrintError::Invalid("invalid paper size".into()));
    }
    if pages.iter().any(|&page| {
        let (w, h) = sizes[page];
        !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0)
    }) {
        return Err(PrintError::Invalid("invalid page size".into()));
    }
    let area = area_for(settings, &pages, sizes)?;
    let result = match settings.layout {
        Layout::Size(mode) => {
            let mut sheets = Vec::with_capacity(pages.len());
            for page in pages {
                let clip = area.unwrap_or_else(|| page_box(sizes[page], 0.0));
                let dimensions = dimensions(clip);
                let size = paper(settings, dimensions.0 > dimensions.1);
                let fitted = fit(dimensions, self::dimensions(page_box(size, MARGIN)));
                let scale = match mode {
                    SizeMode::Actual => 1.0,
                    SizeMode::Fit => fitted,
                    SizeMode::Shrink => fitted.min(1.0),
                    SizeMode::Custom(percent) if percent.is_finite() && percent > 0.0 => percent / 100.0,
                    SizeMode::Custom(_) => return Err(PrintError::Invalid("the scale must be more than 0%".into())),
                };
                sheets.push(one(size, centered(page, clip, page_box(size, 0.0), scale, 0)));
            }
            sheets
        }
        Layout::Label { flip } => {
            let size = paper(settings, false);
            let zone = page_box(size, LABEL_MARGIN);
            pages
                .into_iter()
                .map(|page| {
                    let (w, h) = sizes[page];
                    let crop = settings.crops.get(page).copied().flatten();
                    let clip = crop
                        .and_then(|crop| {
                            let [a, b, c, d] = crop.rect;
                            let clipped = [a.max(0.0), b.max(0.0), c.min(w), d.min(h)];
                            (crop.rect.iter().all(|value| value.is_finite()) && c.min(w) - a.max(0.0) > 1.0 && d.min(h) - b.max(0.0) > 1.0)
                                .then_some(clipped)
                        })
                        .unwrap_or([0.0, 0.0, w, h]);
                    let ((w, h), (cw, ch)) = (dimensions(clip), dimensions(zone));
                    let mut rot = if (w > h) == (cw > ch) {
                        0
                    } else if crop.is_some_and(|crop| crop.text_up) {
                        3
                    } else {
                        1
                    };
                    rot += u8::from(flip) * 2;
                    one(size, centered(page, clip, zone, fit(turned((w, h), rot), (cw, ch)), rot))
                })
                .collect()
        }
        Layout::Multiple { cols, rows, per_sheet, order, border, auto_rotate, custom } => {
            let plan = Grid { cols, rows, per_sheet, order, border, auto_rotate, custom };
            plan.sheets(sizes, &pages, settings)?
        }
        Layout::Booklet { subset, binding, creep } => booklet(sizes, &pages, settings.paper, subset, binding, creep)?,
        Layout::Poster { scale, overlap, cut_marks } => poster(sizes, &pages, settings, scale, overlap, cut_marks)?,
    };
    if result.iter().flat_map(|sheet| &sheet.placed).any(|item| item.matrix.0.iter().chain(&item.clip).any(|value| !value.is_finite())) {
        return Err(PrintError::Invalid("page placement exceeds finite dimensions".into()));
    }
    Ok(result)
}

struct Grid {
    cols: usize,
    rows: usize,
    per_sheet: usize,
    order: PageOrder,
    border: bool,
    auto_rotate: bool,
    custom: bool,
}

impl Grid {
    fn sheets(mut self, sizes: &[(f64, f64)], pages: &[usize], settings: &Settings) -> Result<Vec<Sheet>, PrintError> {
        let bad = || PrintError::Invalid("invalid number of pages per sheet".into());
        let cells = self.cols.checked_mul(self.rows).filter(|&n| n > 0).ok_or_else(bad)?;
        let valid = if self.custom { self.cols <= super::MAX_GRID && self.rows <= super::MAX_GRID } else { cells <= 256 };
        self.per_sheet = self.per_sheet.min(cells);
        if self.per_sheet == 0 || !valid {
            return Err(bad());
        }
        let mut sideways = false;
        if !self.custom {
            if self.cols == self.rows {
                let (w, h) = sizes[pages[0]];
                sideways = w > h;
            } else if settings.orientation == Orientation::Landscape || settings.orientation == Orientation::Auto && self.cols < self.rows {
                std::mem::swap(&mut self.cols, &mut self.rows);
                sideways = true;
            }
        }
        let size = paper(settings, sideways);
        let [left, bottom, right, top] = page_box(size, MARGIN);
        let gap = 6.0;
        let cw = (right - left - gap * (self.cols - 1) as f64) / self.cols as f64;
        let ch = (top - bottom - gap * (self.rows - 1) as f64) / self.rows as f64;
        if cw <= 0.0 || ch <= 0.0 {
            return Err(PrintError::Invalid("the page grid does not fit on the paper".into()));
        }

        let count = pages.len().div_ceil(self.per_sheet);
        let cut = self.order == PageOrder::CutStack;
        let mut cuts = Vec::new();
        if cut {
            for col in 1..self.cols {
                let x = left + col as f64 * (cw + gap) - gap / 2.0;
                cuts.extend([[x, bottom, x, bottom + 8.0], [x, top - 8.0, x, top]]);
            }
            for row in 1..self.rows {
                let y = top - row as f64 * (ch + gap) + gap / 2.0;
                cuts.extend([[left, y, left + 8.0, y], [right - 8.0, y, right, y]]);
            }
        }

        let mut sheets: Vec<_> = (0..count).map(|_| Sheet { size, lines: cuts.clone(), ..Sheet::default() }).collect();
        for (i, &page) in pages.iter().enumerate() {
            let (sheet, cell) = if cut { (i % count, i / count) } else { (i / self.per_sheet, i % self.per_sheet) };
            let vertical = matches!(self.order, PageOrder::Vertical | PageOrder::VerticalReversed);
            let (mut col, row) = if vertical { (cell / self.rows, cell % self.rows) } else { (cell % self.cols, cell / self.cols) };
            if matches!(self.order, PageOrder::VerticalReversed | PageOrder::HorizontalReversed) {
                col = self.cols - 1 - col;
            }
            let (x, y) = (left + col as f64 * (cw + gap), top - row as f64 * (ch + gap));
            let (w, h) = sizes[page];
            let rotation = u8::from(self.auto_rotate && (w > h) != (cw > ch) && (w - h).abs() > 1.0);
            let scale = fit(turned((w, h), rotation), (cw, ch));
            if !scale.is_finite() || scale <= 0.0 {
                return Err(PrintError::Invalid("page size cannot be scaled to the grid".into()));
            }
            let placed = centered(page, page_box((w, h), 0.0), [x, y - ch, x + cw, y], scale, rotation);
            if self.border {
                sheets[sheet].borders.push(placed.matrix.bbox(placed.clip));
            }
            sheets[sheet].placed.push(placed);
        }
        Ok(sheets)
    }
}

fn booklet(
    sizes: &[(f64, f64)],
    pages: &[usize],
    paper: (f64, f64),
    subset: BookletSubset,
    binding: Binding,
    creep: f64,
) -> Result<Vec<Sheet>, PrintError> {
    let (h, w) = portrait(paper);
    let size = (w, h);
    let fold = w / 2.0;
    let cells = [[MARGIN, MARGIN, fold, h - MARGIN], [fold, MARGIN, w - MARGIN, h - MARGIN]];
    let count = pages.len().div_ceil(4);
    let pages_in_book = count * 4;
    if !(0.0..=MAX_CREEP).contains(&creep) || creep * (count - 1) as f64 >= (fold - MARGIN) / 2.0 {
        return Err(PrintError::Invalid("invalid booklet creep".into()));
    }
    let mut sheets = Vec::with_capacity(count * if subset == BookletSubset::BothSides { 2 } else { 1 });
    for nesting in 0..count {
        let inside = nesting * 2;
        let outside = pages_in_book - inside - 1;
        for (front, mut order) in [(true, [outside, inside]), (false, [inside + 1, outside - 1])] {
            if front && subset == BookletSubset::BackOnly || !front && subset == BookletSubset::FrontOnly {
                continue;
            }
            if binding == Binding::Right {
                order.reverse();
            }
            let mut placed = Vec::new();
            for (column, (index, cell)) in order.into_iter().zip(cells).enumerate() {
                let Some(&page) = pages.get(index) else { continue };
                let size = sizes[page];
                let scale = fit(size, dimensions(cell));
                let mut item = centered(page, page_box(size, 0.0), cell, scale, 0);
                let shift = nesting as f64 * creep;
                if shift > 0.0 {
                    item.matrix.0[4] += if column == 0 { shift } else { -shift };
                    let at_fold = (fold - item.matrix.0[4]) / scale;
                    if column == 0 {
                        item.clip[2] = item.clip[2].min(at_fold);
                    } else {
                        item.clip[0] = item.clip[0].max(at_fold);
                    }
                }
                placed.push(item);
            }
            sheets.push(Sheet { size, placed, ..Sheet::default() });
        }
    }
    Ok(sheets)
}

fn poster(sizes: &[(f64, f64)], pages: &[usize], settings: &Settings, percent: f64, overlap: f64, cuts: bool) -> Result<Vec<Sheet>, PrintError> {
    if !percent.is_finite() || percent <= 0.0 || !overlap.is_finite() || overlap < 0.0 {
        return Err(PrintError::Invalid("invalid tile scale or overlap".into()));
    }
    let scale = percent / 100.0;
    let mut output = Vec::new();
    for &page in pages {
        let (w, h) = sizes[page];
        let size = paper(settings, w > h);
        let [l, b, r, t] = page_box(size, MARGIN);
        let (tw, th) = (r - l, t - b);
        if overlap >= tw.min(th) / 2.0 {
            return Err(PrintError::Invalid("the overlap is larger than the tile".into()));
        }
        let dx = tw - overlap;
        let dy = th - overlap;
        let cols = (((w * scale - overlap) / dx).ceil() as usize).max(1);
        let rows = (((h * scale - overlap) / dy).ceil() as usize).max(1);
        let tile_count = cols.saturating_mul(rows);
        if tile_count > 1024 {
            return Err(PrintError::Invalid("the poster would need more than 1024 sheets".into()));
        }
        if output.len().saturating_add(tile_count) > pages.len().max(super::range::MAX_SELECTED) {
            return Err(PrintError::TooManySelected(super::range::MAX_SELECTED));
        }
        let mut lines = Vec::new();
        if cuts {
            for (x, hx) in [(l, -1.0), (r, 1.0)] {
                for (y, hy) in [(b, -1.0), (t, 1.0)] {
                    lines.extend([[x + 2.0 * hx, y, x + (MARGIN - 2.0) * hx, y], [x, y + 2.0 * hy, x, y + (MARGIN - 2.0) * hy]]);
                }
            }
        }
        for row in 0..rows {
            let y = h * scale - row as f64 * dy;
            for col in 0..cols {
                let x = col as f64 * dx;
                let matrix = Matrix([scale, 0.0, 0.0, scale, l - x, t - y]);
                let clip = [x / scale, (y - th) / scale, (x + tw) / scale, y / scale];
                let mut sheet = one(size, Placement { page, matrix, clip });
                sheet.lines.clone_from(&lines);
                output.push(sheet);
            }
        }
    }
    Ok(output)
}
