//! One slide per PDF page. Reuse the document's layout analysis so captions,
//! styled paragraphs and grid cells appear in the same order as in Word.
use crate::{
    Image, MediaQuota, Page, Table,
    as_docx::{image_mime, rgb8},
    layout::{Item, Run, items},
};
use craft_pptx::{
    ColorBase, ColorRef, Fill, Geom, Line, MediaId, MediaItem, Plain, Presentation, Rgba, Shape, ShapeId, ShapeKind, Size, Slide, SlideId, Xfrm,
    style::PictureFill,
    table::{self, Cell},
    text::{self, Paragraph, RunKind, RunProps, TextBody},
};
use std::{collections::HashMap, sync::Arc};

fn solid([r, g, b]: [u8; 3]) -> Fill {
    let base = ColorBase::Rgb { rgb: Rgba::rgb(r, g, b) };
    Fill::Solid { color: ColorRef { base, mods: vec![] } }
}
fn rich(s: String, pts: f64, bold: bool, italic: bool, rgb: [f64; 3]) -> text::Run {
    let col = rgb8(rgb);
    let props = RunProps {
        fill: (col != [0; 3]).then(|| solid(col)),
        bold: bold.then_some(true),
        italic: italic.then_some(true),
        size: Some(if pts.is_finite() { pts.clamp(1., 4000.) } else { 12. }),
        ..Default::default()
    };
    text::Run { text: s, kind: RunKind::Text, props }
}
fn text_box(line: Vec<Run>) -> (Shape, f64) {
    let mut height = 12.0_f64;
    let runs = line
        .into_iter()
        .map(|r| {
            let b = r.block;
            height = height.max(b.size);
            rich(r.text, b.size, b.bold, b.italic, b.color)
        })
        .collect();
    let text = TextBody { paragraphs: vec![Paragraph { runs, ..Default::default() }], ..Default::default() };
    (
        Shape {
            text_box: true,
            kind: ShapeKind::Shape,
            fill: Some(Fill::None),
            text: Some(text),
            geom: Geom::Preset { name: "rect".into(), adj: vec![] },
            ..Default::default()
        },
        (height * 1.5).min(78740.),
    )
}
fn grid(t: Table, width: f64) -> (Shape, f64) {
    let line = Line { width: Some(1.), fill: Some(solid([153; 3])), ..Default::default() };
    let make_cell = || Cell { borders: std::array::from_fn(|_| Some(line.clone())), ..Default::default() };
    let mut edges = t.cols;
    edges.push(t.rect[2]);
    let mut cols: Vec<_> = edges.windows(2).map(|x| (x[1] - x[0]).clamp(1., 78740.)).collect();
    let scale = (width / cols.iter().sum::<f64>()).min(1.);
    for n in &mut cols {
        *n *= scale;
    }
    let mut rows = Vec::with_capacity(t.rows.len());
    let mut total = 0.;
    for row in t.rows {
        let mut cells = Vec::with_capacity(cols.len());
        let mut height = 20.0_f64;
        for info in row {
            height = height.max((info.size * 1.6).min(78740.));
            let mut cell = make_cell();
            cell.grid_span = info.span as u32;
            cell.row_span = 1;
            let run = rich(info.text, info.size, info.bold, info.italic, info.color);
            cell.text = TextBody { paragraphs: vec![Paragraph { runs: vec![run], ..Default::default() }], ..Default::default() };
            cells.push(cell);
            cells.extend((1..info.span).map(|_| Cell { h_merge: true, ..make_cell() }));
        }
        total += height;
        rows.push(table::Row { height, cells });
    }
    let table = table::Table { rows, cols, style: "none".into(), band_row: false, first_row: false, ..Default::default() };
    (Shape { kind: ShapeKind::Table(table), ..Default::default() }, total)
}
#[derive(Default)]
struct Gallery {
    ids: HashMap<*const u8, u32>,
    files: Vec<MediaItem>,
    quota: MediaQuota,
}
impl Gallery {
    fn put(&mut self, im: &Image) -> Option<MediaId> {
        let identity = im.bytes.as_ptr();
        if let Some(id) = self.ids.get(&identity) {
            return Some(MediaId(*id));
        }
        let content_type = image_mime(im.ext);
        if content_type == "application/octet-stream" || !self.quota.accept(im) {
            return None;
        }
        let id = self.files.len() as u32 + 1;
        let name = format!("image{id}.{}", im.ext.to_ascii_lowercase());
        self.files.push(MediaItem { id: MediaId(id), data: Arc::new(im.bytes.to_vec()), name, content_type: content_type.into(), link: None });
        self.ids.insert(identity, id);
        Some(MediaId(id))
    }
}
fn slide(index: u32, page: &Page, size: [f64; 2], gallery: &mut Gallery) -> Slide {
    let [w, h] = size;
    let inset = (w * 0.06).min(72.);
    let width = w - inset * 2.;
    let mut y = h / 16.;
    let mut shapes = Vec::new();
    let mut parts: Vec<_> = items(std::slice::from_ref(page)).collect();
    let mut maximum = 0.;
    let mut title = None;
    for (pos, item) in parts.iter().enumerate() {
        if let Item::Para(runs, _) = item {
            let font = runs.iter().filter(|r| !r.text.trim().is_empty()).map(|r| r.block.size).fold(0., f64::max);
            if font > maximum {
                maximum = font;
                title = Some(pos);
            }
        }
    }
    if let Some(pos) = title {
        parts[..=pos].rotate_right(1);
    }
    for (pos, item) in parts.into_iter().enumerate() {
        let mut x = inset;
        let mut span = width;
        let (mut shape, height, kind) = match item {
            Item::PageBreak => continue,
            Item::Para(line, _) => {
                let (shape, height) = text_box(line);
                if pos == 0 && title.is_some() { (shape, height.max(36.), "Title") } else { (shape, height, "TextBox") }
            }
            Item::Table(t) => {
                let (shape, height) = grid(t, width);
                (shape, height, "Table")
            }
            Item::Img(im) => {
                let Some(media) = gallery.put(im) else { continue };
                let [l, b, r, t] = im.rect;
                let iw = (r - l).max(1.);
                let ih = (t - b).max(1.);
                let fit = (width / iw).min(h / ih).min(1.);
                span = (iw * fit).max(1.);
                x += (width - span) * 0.5;
                let fill = PictureFill { media, ..Default::default() };
                let shape = Shape { kind: ShapeKind::Picture { fill }, ..Default::default() };
                (shape, (ih * fit).max(1.), "Picture")
            }
        };
        let id = shapes.len() as u32 + 2;
        shape.name = format!("{kind} {id}");
        shape.id = ShapeId(id);
        shape.xfrm = Some(Xfrm { x, y, w: span, h: height.min(78740.), ..Default::default() });
        shapes.push(shape);
        y = (y + height + 10.).min(78740.);
    }
    Slide { id: SlideId(index + 256), shapes, ..Default::default() }
}
pub fn pptx(pages: &[Page], title: &str) -> Vec<u8> {
    let blank = Page { width: 720., height: 540., ..Default::default() };
    let pages = if pages.is_empty() { std::slice::from_ref(&blank) } else { pages };
    let fit = |n: f64, fallback| if n.is_finite() && n > 0. { n.clamp(72., 4032.) } else { fallback };
    let size = [fit(pages[0].width, 720.), fit(pages[0].height, 540.)];
    let mut gallery = Gallery::default();
    let slides = pages.iter().enumerate().map(|(i, p)| Arc::new(slide(i as u32, p, size, &mut gallery))).collect();
    let mut deck = Presentation { slides, slide_size: Size::new(size[0], size[1]), media: gallery.files, ..Default::default() };
    deck.props.title = title.to_owned();
    craft_pptx::export(&deck, &Plain).unwrap_or_default()
}
#[cfg(test)]
mod tests;
