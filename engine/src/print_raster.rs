//! Print as image (Acrobat's Advanced Print Setup ▸ Print As Image): every page
//! sent to the printer as a picture at a chosen resolution, for printers that skip text,
//! shading or transparency. The pages are rendered the way the viewer shows them (reading
//! colours off, the print's own colours) with only what the print's content choice keeps, made
//! into an image-only document, and that document is imposed on the paper like any other. The
//! print is no longer searchable text. With app-managed colour the pictures are converted into
//! the printer's ICC profile ([`baya_pdf_print::colour`]).

use std::collections::{HashMap, hash_map::RandomState};
use std::hash::BuildHasher;
use std::sync::Arc;

use baya_pdf_print::{Content, Raster};
use baya_pdf_render::{PRINT_TAG, PageRenderer, RenderRequest};
use craft_pdf::cos::{Dict, Document as Pdf, ObjRef, Object, SaveOptions, Stream, serialize, write_full, write_incremental};

use crate::{Document, guard, print_layer_states};

/// Bound the retained image streams for one print job.
const MAX_RASTER_BYTES: usize = 256 << 20;

/// Render the selected pages as an image-only PDF. Page sizes are the source's
/// displayed dimensions in points, even when a page needs a lower DPI to stay
/// within renderer limits.
pub fn rasterize(doc: &Document, pages: &[usize], raster: &Raster, content: Content) -> Result<Vec<u8>, String> {
    let pdf = raster_document(doc, pages, raster, content)?;
    write_full(&pdf, &SaveOptions::default()).map_err(|error| error.to_string())
}

pub(crate) fn raster_document(doc: &Document, pages: &[usize], raster: &Raster, content: Content) -> Result<Pdf, String> {
    if pages.is_empty() {
        return Err("no pages to print".into());
    }
    let dpi = raster.dpi.clamp(72.0, 600.0);
    let src = doc.export_source();
    let mut config = src.config.clone();
    // Printing has its own layer visibility and comment filter.
    config.hide_comments = false;
    config.for_print = true;
    let (printed, layers) = guard(|| -> Result<(Vec<u8>, Option<Vec<baya_pdf_render::Layer>>), String> {
        let mut cos = Pdf::open_with_password(src.bytes.clone(), config.password.as_deref()).map_err(|e| e.to_string())?;
        baya_pdf_print::keep_printed(&mut cos, content);
        let layers = print_layer_states(&cos, &doc.info.layers);
        Ok((write_incremental(&cos, &SaveOptions::default()).map_err(|e| e.to_string())?, layers))
    })??;
    if let Some(layers) = layers {
        config.layers = Arc::new(layers.iter().map(|l| (l.id.0 as i32, l.id.1 as i32, l.visible)).collect());
    }
    let mut renderer = PageRenderer::new(Arc::new(printed), config);
    let mut pdf = RasterPdf::new()?;
    for &page in pages {
        let number = page.saturating_add(1);
        let (width, height) = src.sizes.get(page).copied().ok_or_else(|| format!("page {number} does not exist"))?;
        let scale = baya_pdf_render::effective_scale(width, height, (dpi / 72.0) as f32);
        let rendered = renderer.render(RenderRequest { page, scale, tag: PRINT_TAG, ..Default::default() });
        if let Some(error) = rendered.error {
            return Err(format!("page {number}: {error}"));
        }
        let image = raster_image(rendered.width, rendered.height, &rendered.rgba, raster).map_err(|error| format!("page {number}: {error}"))?;
        let image = pdf.add_image(rendered.width, rendered.height, image).map_err(|error| format!("page {number}: {error}"))?;
        pdf.add_page(width, height, image);
    }
    pdf.finish()
}

fn raster_image(width: u32, height: u32, rgba: &[u8], raster: &Raster) -> Result<Stream, String> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) != (rgba.len() / 4) as u64 || !rgba.len().is_multiple_of(4) {
        return Err("the renderer returned an incomplete image".into());
    }
    // Device RGB preserves the existing printer profile handling. Discard the
    // alpha channel in place when the colour transform needed a writable copy.
    let rgb = if let Some(colour) = &raster.colour {
        let mut pixels = rgba.to_vec();
        on_paper(&mut pixels, raster);
        colour.convert(&mut pixels)?;
        let count = pixels.len() / 4;
        for index in 0..count {
            pixels.copy_within(index * 4..index * 4 + 3, index * 3);
        }
        pixels.truncate(count * 3);
        pixels
    } else {
        rgba.as_chunks::<4>().0.iter().flat_map(|px| paper_rgb(*px, raster.grayscale, raster.black_only)).collect()
    };
    let mut dict = Dict::new();
    dict.set("Type", Object::name("XObject"));
    dict.set("Subtype", Object::name("Image"));
    dict.set("Width", Object::Int(i64::from(width)));
    dict.set("Height", Object::Int(i64::from(height)));
    dict.set("ColorSpace", Object::name("DeviceRGB"));
    dict.set("BitsPerComponent", Object::Int(8));
    Ok(Stream::flate(dict, &rgb))
}

struct RasterPdf {
    doc: Pdf,
    parent: ObjRef,
    kids: Vec<Object>,
    hashes: RandomState,
    images: HashMap<(u32, u32, u64), Vec<ObjRef>>,
    remaining: usize,
}

impl RasterPdf {
    fn new() -> Result<Self, String> {
        let doc = Pdf::new_empty();
        let parent = doc.root().and_then(|root| doc.get(root).as_dict()?.reference(b"Pages")).ok_or("missing page tree")?;
        Ok(Self { doc, parent, kids: Vec::new(), hashes: RandomState::new(), images: HashMap::new(), remaining: MAX_RASTER_BYTES })
    }

    fn add_image(&mut self, width: u32, height: u32, image: Stream) -> Result<ObjRef, String> {
        let key = (width, height, self.hashes.hash_one(&image.raw[..]));
        let candidates = self.images.entry(key).or_default();
        if let Some(existing) =
            candidates.iter().find(|&&reference| matches!(&*self.doc.get(reference), Object::Stream(stream) if stream.raw == image.raw))
        {
            return Ok(*existing);
        }
        self.remaining = self.remaining.checked_sub(image.raw.len()).ok_or_else(|| {
            format!("the print job exceeds {} MiB of compressed images. Select fewer pages or lower the resolution", MAX_RASTER_BYTES >> 20)
        })?;
        let reference = self.doc.add(image);
        candidates.push(reference);
        Ok(reference)
    }

    fn add_page(&mut self, width: f32, height: f32, image: ObjRef) {
        let width = Object::Real(f64::from(width));
        let height = Object::Real(f64::from(height));
        let mut content = b"q ".to_vec();
        serialize(&width, &mut content);
        content.extend_from_slice(b" 0 0 ");
        serialize(&height, &mut content);
        content.extend_from_slice(b" 0 0 cm /Im0 Do Q\n");
        let contents = self.doc.add(Stream::flate(Dict::new(), &content));

        let mut xobjects = Dict::new();
        xobjects.set("Im0", Object::Ref(image));
        let mut resources = Dict::new();
        resources.set("XObject", Object::Dict(xobjects));
        let mut page = Dict::new();
        page.set("Type", Object::name("Page"));
        page.set("Parent", Object::Ref(self.parent));
        page.set("MediaBox", Object::Array(vec![Object::Int(0), Object::Int(0), width, height]));
        page.set("Resources", Object::Dict(resources));
        page.set("Contents", Object::Ref(contents));
        self.kids.push(Object::Ref(self.doc.add(page)));
    }

    fn finish(mut self) -> Result<Pdf, String> {
        let count = i64::try_from(self.kids.len()).map_err(|_| "too many print pages")?;
        self.doc
            .update_dict(self.parent, |node| {
                node.set("Count", Object::Int(count));
                node.set("Kids", Object::Array(self.kids));
            })
            .map_err(|error| error.to_string())?;
        Ok(self.doc)
    }
}

/// A rendered page composed over white paper as `raster` prints it. Black only reads the colours
/// themselves, so it takes the place of grey rather than following it.
pub(crate) fn on_paper(rgba: &mut [u8], raster: &Raster) {
    over_white(rgba, raster.grayscale && !raster.black_only);
    if raster.black_only {
        black_only(rgba);
    }
}

/// A channel at or above this counts as white paper for [`black_only`], so faint noise around
/// white doesn't print as specks.
const WHITE_AT: u8 = 250;

/// Opaque RGBA (after [`over_white`]) made pure black and white: a pixel with any channel
/// below [`WHITE_AT`] becomes black, every other one white.
pub(crate) fn black_only(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let [r, g, b, _] = *px;
        px[..3].fill(black_sample([r, g, b]));
    }
}

fn black_sample([r, g, b]: [u8; 3]) -> u8 {
    if r >= WHITE_AT && g >= WHITE_AT && b >= WHITE_AT { 255 } else { 0 }
}

fn paper_rgb([r, g, b, a]: [u8; 4], grayscale: bool, black: bool) -> [u8; 3] {
    let gap = 255 - a;
    let rgb = [r.saturating_add(gap), g.saturating_add(gap), b.saturating_add(gap)];
    if black {
        [black_sample(rgb); 3]
    } else if grayscale {
        let [r, g, b] = rgb.map(u32::from);
        [((299 * r + 587 * g + 114 * b) / 1000) as u8; 3]
    } else {
        rgb
    }
}

/// Premultiplied RGBA composed over white paper (opaque), in grey when asked (Rec. 601 luma).
pub(crate) fn over_white(rgba: &mut [u8], grayscale: bool) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let rgb = paper_rgb(*px, grayscale, false);
        px[..3].copy_from_slice(&rgb);
        px[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use baya_pdf_print::{Content, Layout, Orientation, Raster, Settings, SizeMode};
    use baya_pdf_render::{PageRenderer, RenderRequest};
    use craft_pdf::cos::{Dict, Document, Object, SaveOptions, write_full};

    use super::{RasterPdf, WHITE_AT, black_only, on_paper, raster_image, rasterize};
    use crate::{DocId, Session};

    fn open_source(source: &Document) -> (Session, DocId) {
        let bytes = write_full(source, &SaveOptions::default()).unwrap();
        let mut session = Session::new();
        let id = session.open("source.pdf", None, Arc::new(bytes), None).unwrap();
        (session, id)
    }

    fn mixed_size_source() -> (Session, DocId) {
        let mut source = baya_pdf_create::from_contents(&[
            (300.0, 400.0, Dict::new(), b"1 0 0 rg 0 0 300 400 re f".to_vec()),
            (100.0, 10_000.0, Dict::new(), b"0 0 1 rg 0 0 100 10000 re f".to_vec()),
        ])
        .unwrap();
        let rotated = baya_pdf_model::pages(&source)[1].obj;
        source.update_dict(rotated, |page| page.set("Rotate", Object::Int(90))).unwrap();
        open_source(&source)
    }

    #[test]
    fn preserves_physical_page_sizes_when_only_one_page_hits_the_raster_cap() {
        let (session, id) = mixed_size_source();
        let doc = session.get(id).unwrap();
        let raster = Raster { dpi: 72.0, ..Default::default() };
        let expected = [(300.0, 400.0), (10_000.0, 100.0)];
        for order in [[0, 1], [1, 0]] {
            let pdf = rasterize(doc, &order, &raster, Content::Document).unwrap();
            let document = Document::open(Arc::new(pdf)).unwrap();
            let sizes: Vec<_> = baya_pdf_model::pages(&document).iter().map(|page| page.display_size(&document)).collect();
            assert_eq!(sizes, order.map(|index| expected[index]));
        }
    }

    #[test]
    fn actual_size_print_preserves_mixed_page_order_and_extent() {
        let (session, id) = mixed_size_source();
        let settings = Settings {
            pages: vec![1, 0, 1, 0],
            paper: (1000.0, 1000.0),
            orientation: Orientation::Portrait,
            layout: Layout::Size(SizeMode::Actual),
            raster: Some(Raster { dpi: 72.0, ..Default::default() }),
            ..Default::default()
        };
        let sheets = session.print_pdf(id, &settings).unwrap();
        let mut renderer = PageRenderer::new(Arc::new(sheets), Default::default());
        assert_eq!(renderer.page_count(), 4);
        for page in 0..4 {
            let sheet = renderer.render(RenderRequest { page, scale: 0.25, ..Default::default() });
            assert!(sheet.error.is_none(), "{:?}", sheet.error);
            let pixels = sheet.rgba.as_chunks::<4>().0;
            let red = pixels.iter().filter(|&&[r, g, b, _]| r > 200 && g < 50 && b < 50).count();
            let blue = pixels.iter().filter(|&&[r, g, b, _]| b > 200 && r < 50 && g < 50).count();
            if page % 2 == 0 {
                assert!(blue > 5000 && red == 0, "sheet {page} has {blue} blue pixels and {red} red pixels");
            } else {
                assert!(red.abs_diff(7500) < 200 && blue == 0, "sheet {page} has {red} red pixels and {blue} blue pixels");
            }
        }
    }

    #[test]
    fn identical_raster_pages_share_one_image_stream() {
        let artwork = b"0 0 1 rg 0 0 40 40 re f".to_vec();
        let source = baya_pdf_create::from_contents(&[(100.0, 100.0, Dict::new(), artwork.clone()), (100.0, 100.0, Dict::new(), artwork)]).unwrap();
        let (session, id) = open_source(&source);
        let raster = Raster { dpi: 72.0, ..Default::default() };
        let pdf = rasterize(session.get(id).unwrap(), &[0, 1], &raster, Content::Document).unwrap();
        let doc = Document::open(Arc::new(pdf)).unwrap();
        let pages = baya_pdf_model::pages(&doc);
        assert_eq!(pages.len(), 2);
        assert_eq!(
            doc.scan_objects()
                .filter(|(_, obj)| matches!(&**obj, craft_pdf::cos::Object::Stream(stream) if stream.dict.name(b"Subtype") == Some(b"Image")))
                .count(),
            1
        );
    }

    #[test]
    fn raster_budget_counts_only_distinct_streams() {
        let black = raster_image(1, 1, &[0, 0, 0, 255], &Raster::default()).unwrap();
        let white = raster_image(1, 1, &[255; 4], &Raster::default()).unwrap();
        let mut pdf = RasterPdf::new().unwrap();
        pdf.remaining = black.raw.len();
        let image = pdf.add_image(1, 1, black.clone()).unwrap();
        assert_eq!(pdf.add_image(1, 1, black).unwrap(), image);
        assert!(pdf.add_image(1, 1, white).unwrap_err().contains("compressed images"));
    }

    #[test]
    fn black_only_keeps_white_paper_and_blackens_the_rest() {
        let mut px = [255, 255, 255, 255, WHITE_AT, WHITE_AT, 255, 255, 255, WHITE_AT - 1, 255, 255, 30, 200, 90, 255];
        black_only(&mut px);
        assert_eq!(px, [255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn black_only_reads_the_colour_even_when_grey_is_also_asked() {
        // Pale yellow: blue is under the white threshold, though its grey is above it.
        let pale = [255, 255, WHITE_AT - 30, 255];
        let mut both = pale;
        on_paper(&mut both, &Raster { grayscale: true, black_only: true, ..Raster::default() });
        let mut black = pale;
        on_paper(&mut black, &Raster { black_only: true, ..Raster::default() });
        assert_eq!(both, black);
        assert!(both[..3].iter().all(|&c| c == 0), "{both:?}");
    }
}
