use super::exporter::Exporter;
use super::metadata::metadata;
use super::options::{PdfError, PdfOptions};
use super::paint::{clamp_side, ok, rect_path};
use super::{
    DocLayout, Document, FillRule, HashMap, HashSet, KrillaError, LayoutCache, Page, PageSettings, Rect, Size, Surface, Transform,
    imposition::{Imposition, Plan, Sheet, Slot},
    layout,
};

const MAX_OUTLINED_FONTS: usize = 32;
const MAX_SHEET_SIDES: usize = 5000;

pub fn export(doc: &Document, opts: &PdfOptions) -> Result<Vec<u8>, PdfError> {
    let pages = paginate(doc, opts)?;
    export_layout(doc, &pages, opts)
}

pub fn export_and_layout(doc: &Document, opts: &PdfOptions) -> Result<(Vec<u8>, DocLayout), PdfError> {
    let pages = paginate(doc, opts)?;
    let pdf = export_layout(doc, &pages, opts)?;
    Ok((pdf, pages))
}
// Layout scratch buffers should never compete for memory with the PDF writer.
fn paginate(doc: &Document, opts: &PdfOptions) -> Result<DocLayout, PdfError> {
    isolate_export(|| Ok(layout(doc, &mut LayoutCache::new(), &opts.layout_options())))
}

pub fn export_layout(doc: &Document, layout: &DocLayout, opts: &PdfOptions) -> Result<Vec<u8>, PdfError> {
    isolate_export(|| {
        let selected = opts.selected_pages(layout.pages.len())?;
        let plan = Schedule::from_document(layout, opts, &selected)?;
        render_pdf(doc, layout, opts, &selected, &plan)
    })
}

// A backend unwind can discard the whole drawing session. Report it through the
// normal export error channel before handing any bytes to the caller.
fn isolate_export<T>(draw: impl FnOnce() -> Result<T, PdfError>) -> Result<T, PdfError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(draw)).map_err(panic_error)?
}

pub(crate) fn panic_error(panic: Box<dyn std::any::Any + Send>) -> PdfError {
    let detail = if let Some(message) = panic.downcast_ref::<String>() {
        message.as_str()
    } else if let Some(message) = panic.downcast_ref::<&str>() {
        *message
    } else {
        "unknown backend failure"
    };
    let shortened: String = detail.chars().take(1024).collect();
    PdfError::Write(format!("PDF export failed internally: {shortened}"))
}

fn render_pdf(doc: &Document, layout: &DocLayout, opts: &PdfOptions, pages: &[usize], plan: &Schedule<'_>) -> Result<Vec<u8>, PdfError> {
    let mut outlines = HashSet::new();
    loop {
        match serialize(doc, layout, opts, pages, plan, &outlines)? {
            SerialResult::Bytes(pdf) => return Ok(pdf),
            SerialResult::OutlineFace { id, reason } => {
                if outlines.len() == MAX_OUTLINED_FONTS || !outlines.insert(id) {
                    return Err(PdfError::Write(reason));
                }
                log::warn!("PDF: {reason}; its text is drawn as outlines");
            }
        }
    }
}

enum SerialResult {
    Bytes(Vec<u8>),
    OutlineFace { id: u32, reason: String },
}

struct Schedule<'a> {
    sheets: Plan<'a>,
    copies: usize,
    sides: usize,
    ordering: CopyOrder,
}

enum CopyOrder {
    Collated,
    IndividualSides,
    DuplexPairs,
}

impl<'a> Schedule<'a> {
    fn from_document(layout: &'a DocLayout, opts: &PdfOptions, pages: &'a [usize]) -> Result<Self, PdfError> {
        let sheets = opts.imposition.plan(layout, pages, opts.paper)?;
        let copies = opts.sheet_copies.clamp(1, 999) as usize;
        let too_many = || PdfError::Write("Print up to 5000 sheet sides per job".into());
        let sides = sheets.len().checked_mul(copies).ok_or_else(too_many)?;
        if sides > MAX_SHEET_SIDES && (opts.imposition != Imposition::Single || copies > 1) {
            return Err(too_many());
        }
        let ordering = match (opts.sheet_collate, opts.imposition) {
            (true, _) => CopyOrder::Collated,
            (false, Imposition::Booklet { .. }) => CopyOrder::DuplexPairs,
            _ => CopyOrder::IndividualSides,
        };
        Ok(Self { sheets, copies, sides, ordering })
    }

    fn sheets(&self) -> impl Iterator<Item = Sheet<impl Iterator<Item = Slot> + '_>> {
        (0..self.sides).map(|output| {
            let index = match self.ordering {
                CopyOrder::Collated => output % self.sheets.len(),
                CopyOrder::IndividualSides => output / self.copies,
                CopyOrder::DuplexPairs => output / (self.copies * 2) * 2 + output % 2,
            };
            self.sheets.side(index)
        })
    }

    fn destinations(&self, layout: &DocLayout) -> HashMap<usize, (usize, Fit)> {
        let mut out = HashMap::new();
        // A destination belongs to the first physical occurrence of its page.
        // Computing that sheet directly avoids visiting extra print copies here.
        for logical_side in 0..self.sheets.len() {
            let first = match self.ordering {
                CopyOrder::Collated => logical_side,
                CopyOrder::IndividualSides => logical_side * self.copies,
                CopyOrder::DuplexPairs => logical_side / 2 * self.copies * 2 + logical_side % 2,
            };
            for slot in self.sheets.side(logical_side).slots {
                out.entry(slot.page).or_insert_with(|| (first, Fit::in_slot(&layout.pages[slot.page], slot)));
            }
        }
        out
    }
}

fn serialize(
    doc: &Document,
    layout: &DocLayout,
    opts: &PdfOptions,
    pages: &[usize],
    plan: &Schedule<'_>,
    outlines: &HashSet<u32>,
) -> Result<SerialResult, PdfError> {
    let tagged = opts.tagged_output();
    let settings = krilla::SerializeSettings { enable_tagging: tagged, compress_content_streams: opts.compress, ..Default::default() };
    let (properties, titled) = metadata(doc, opts);
    let mut pdf = krilla::Document::new_with(settings);
    pdf.set_metadata(properties);
    let mut exporter = Exporter::new(doc, layout, opts, outlines, plan.destinations(layout));

    if let Some(outline) = exporter.outline(pages) {
        pdf.set_outline(outline);
    }
    let mut pending = Vec::new();
    for sheet in plan.sheets() {
        let (width, height) = (clamp_side(sheet.width), clamp_side(sheet.height));
        let physical_size = Size::from_wh(width, height).ok_or(PdfError::<String>::NoPages)?;
        let mut pdf_page = pdf.start_page_with(PageSettings::new(physical_size));
        crate::surface::paint_surface(pdf_page.surface(), |canvas| {
            for slot in sheet.slots {
                let logical = &layout.pages[slot.page];
                let fit = Fit::in_slot(logical, slot);
                let Slot { x, y, width, height, .. } = slot;
                draw_slot(&mut exporter, canvas, Slot { page: logical, x, y, width, height }, fit);
                if opts.links {
                    pending.extend(exporter.annotations(fit));
                }
            }
        })?;

        for (annotation, tag_position) in pending.drain(..) {
            if tagged {
                let id = pdf_page.add_tagged_annotation(annotation);
                exporter.attach_link_annotation(tag_position, id);
            } else {
                pdf_page.add_annotation(annotation);
            }
        }
        pdf_page.finish();
        if let Some(error) = exporter.font_error.take() {
            return Err(error);
        }
    }
    if tagged {
        pdf.set_tag_tree(exporter.tag_tree());
    }

    match pdf.finish() {
        Ok(bytes) => {
            let bytes = crate::viewer_prefs::apply(bytes, titled, opts.word_line_metrics, exporter.embedded_faces())?;
            Ok(SerialResult::Bytes(bytes))
        }
        Err(KrillaError::Font(failed_font, detail)) => {
            if let Some((id, face)) = exporter.source_for_font(&failed_font) {
                let reason = format!("font {} {} could not be embedded ({detail})", face.family, face.style);
                Ok(SerialResult::OutlineFace { id, reason })
            } else {
                Err(PdfError::Write(format!("a font could not be embedded ({detail})")))
            }
        }
        Err(error) => Err(PdfError::Write(format!("{error:?}"))),
    }
}

fn draw_slot(exporter: &mut Exporter<'_>, canvas: &mut Surface<'_>, slot: Slot<&Page>, fit: Fit) {
    let logical_page = slot.page;
    let boundary = rect_path(&Rect::new(slot.x, slot.y, slot.width, slot.height));
    let mut levels = 1;
    if let Some(path) = boundary {
        canvas.push_clip_path(&path, &FillRule::NonZero);
        levels += 1;
    }
    exporter.links.clear();
    canvas.push_transform(&fit.transform());
    exporter.page(canvas, logical_page, clamp_side(fit.body_width), clamp_side(logical_page.h));
    for _ in 0..levels {
        canvas.pop();
    }
}

/// Transform a layout page, including its markup area, into physical PDF coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fit {
    sheet: [f32; 2],
    body_width: f32,
    scale: f32,
    origin: [f32; 2],
}

impl Fit {
    pub(crate) fn paper_size(self) -> (f32, f32) {
        let [width, height] = self.sheet;
        (width, height)
    }

    fn in_slot(page: &Page, slot: Slot) -> Self {
        let content = [page.w, page.h].map(|extent| if extent.is_finite() { extent.max(1.0) } else { 1.0 });
        let sheet = [slot.width, slot.height];
        let [x, y] = content;
        let scale = (sheet[0] / x).min(sheet[1] / y);
        let fitted = content.map(|side| side * scale);
        let origin = std::array::from_fn(|axis| [slot.x, slot.y][axis] + (sheet[axis] - fitted[axis]) * 0.5);
        Self { sheet, body_width: markup_width(page).unwrap_or(x), scale, origin }
    }

    pub(crate) fn of(page: &Page, paper: Option<(f32, f32)>) -> Self {
        let body = markup_width(page);
        // Match the physical page limit before creating a slot. A nonfinite
        // slot would otherwise produce an invalid transform even when the
        // physical PDF page itself had a valid size.
        let natural_width = clamp_side(body.unwrap_or(page.w));
        let natural_height = clamp_side(page.h);
        let (scale, margin) = match body {
            Some(width) => {
                let scale = width / page.w;
                (scale, natural_height * (1.0 - scale) / 2.0)
            }
            None => (1.0, 0.0),
        };
        match paper.filter(|(w, h)| [*w, *h].into_iter().all(|side| side.is_finite() && side >= 1.0)) {
            Some((width, height)) => {
                let adjusted = units::fit_to_paper(natural_width, natural_height, clamp_side(width), clamp_side(height));
                Self {
                    sheet: adjusted.sheet,
                    body_width: natural_width,
                    scale: scale * adjusted.k,
                    origin: [adjusted.origin.x, margin * adjusted.k + adjusted.origin.y],
                }
            }
            None => Self { sheet: [natural_width, natural_height], body_width: natural_width, scale, origin: [0.0, margin] },
        }
    }

    fn transform(self) -> Transform {
        Transform::from_row(self.scale, 0.0, 0.0, self.scale, self.origin[0], self.origin[1])
    }

    pub(crate) fn point(self, x: f32, y: f32) -> (f32, f32) {
        (self.origin[0] + self.scale * x, self.origin[1] + self.scale * y)
    }
}

fn markup_width(page: &Page) -> Option<f32> {
    let width = page.w - page.markup;
    (page.markup > 0.0 && ok(page.markup) && ok(page.w) && width > 1.0).then_some(width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_center_is_the_center_of_the_entire_annotated_sheet() {
        let logical = Page { w: 732., h: 792., markup: 120., ..Page::default() };
        for (x, y, width, height, ratio) in [(17., 23., 1000., 396., 0.5), (17., 23., 183., 1000., 0.25), (0., 0., 732., 792., 1.)] {
            let transformed = Fit::in_slot(&logical, Slot { page: 0, width, height, x, y });
            assert_eq!(transformed.body_width, logical.w - logical.markup);
            assert_eq!(transformed.paper_size(), (width, height));
            let center = |offset: f32, extent: f32| offset + extent * 0.5;
            let (mapped_x, mapped_y) = transformed.point(logical.w * 0.5, logical.h * 0.5);
            for (expected, actual) in [(ratio, transformed.scale), (center(x, width), mapped_x), (center(y, height), mapped_y)] {
                assert!((expected - actual).abs() < 1e-5, "expected {expected}, found {actual}");
            }
        }
    }
}
