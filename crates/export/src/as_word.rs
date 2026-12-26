//! Map extracted page content to editable Word objects. A section always
//! represents one source page, including when its only content is artwork.
mod pictures;
use crate::{
    Image, MediaQuota, Page, Table,
    as_docx::rgb8,
    as_html::{allowed, language_tag},
    layout::{Item, body_size, items, reading_order},
};
use skaf_docs_reader_model::{
    self as wm, CharProps, Document, InlineObject, ParaProps, Paragraph, PartKind, Rgb, SectionProps, Style, StyleSheet, TextColor,
};
use std::sync::Arc;
use wm::para::{Anchor, Float, ShapeKind, Wrap};
use wm::props::{Border, BorderStyle, Borders, CellProps, LineSpacing, TableProps};

pub(crate) struct Meta<'a> {
    pub title: &'a str,
    pub language: Option<&'a str>,
    pub font: &'a str,
}

fn text(p: &mut Paragraph, s: &str, size: f64, bold: bool, italic: bool, color: [f64; 3]) {
    let pts = if size.is_finite() { (size * 2.).round().clamp(2., 1638.) as f32 / 2. } else { 12. };
    let [r, g, b] = rgb8(color);
    let props = CharProps {
        size: Some(pts),
        bold: Some(bold),
        italic: Some(italic),
        color: (r | g | b != 0).then_some(TextColor::explicit(Rgb(r, g, b))),
        ..Default::default()
    };
    if s.chars().all(|c| c != '\r' && allowed(c)) {
        p.push_text(s, &props);
        return;
    }
    let mut result = String::with_capacity(s.len());
    let mut was_cr = false;
    for ch in s.chars() {
        if ch == '\r' {
            result.push('\n');
        } else if !(was_cr && ch == '\n') && allowed(ch) {
            result.push(ch);
        }
        was_cr = ch == '\r';
    }
    p.push_text(&result, &props);
}
fn theme(meta: &Meta) -> StyleSheet {
    let mut base = CharProps { font: Some(meta.font.into()), ..Default::default() };
    if let Some(lang) = language_tag(meta.language) {
        let lower = lang.to_ascii_lowercase();
        let mut segments = lower.split('-');
        let first = segments.next().unwrap_or("");
        let script = segments.find(|part| part.len() != 3).filter(|s| s.len() == 4).unwrap_or(first);
        let field = match script {
            "ar" | "he" | "fa" | "ur" | "arab" | "hebr" | "thaa" | "syrc" => &mut base.lang_bidi,
            "zh" | "ja" | "ko" | "hani" | "hant" | "hans" | "jpan" | "kore" | "hang" | "hira" | "kana" => &mut base.lang_ea,
            _ => &mut base.lang,
        };
        *field = Some(lang.to_owned());
    }
    let mut normal = Style { id: "Normal".into(), name: "Normal".into(), default: true, builtin: true, ..Default::default() };
    normal.para.space_after = Some(6.);
    let mut styles = vec![normal];
    for n in 1..=2 {
        let mut style = Style {
            id: format!("Heading{n}"),
            name: format!("heading {n}"),
            next: Some("Normal".into()),
            based_on: Some("Normal".into()),
            builtin: true,
            ..Default::default()
        };
        style.chr.bold = Some(true);
        style.para.keep_next = Some(true);
        style.para.outline_level = Some(n - 1);
        style.para.space_before = Some(if n == 1 { 12. } else { 10. });
        styles.push(style);
    }
    StyleSheet {
        styles,
        default_chr: base,
        default_para_present: true,
        default_para: ParaProps { line_spacing: Some(LineSpacing::Multiple(1.16)), ..Default::default() },
        ..Default::default()
    }
}

pub(crate) fn table(t: &Table) -> wm::Table {
    let grid: Vec<_> = t
        .cols
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let end = t.cols.get(i + 1).copied().unwrap_or(t.rect[2]);
            ((end - x).clamp(20., 1584.) * 20.).round() as f32 / 20.
        })
        .collect();
    let line = |enabled| {
        Some(if enabled { Border { style: BorderStyle::Single, metrics: From::from((0.5, 0.)), ..Default::default() } } else { Border::default() })
    };
    let [top, left, bottom, right] = t.ruled.unwrap_or_default().map(line);
    let borders = Borders { outer: [top, right, bottom, left], seams: [line(t.ruled.is_some()), line(t.ruled.is_some())] };
    let props = TableProps { borders: Some(borders), ..Default::default() };
    let mut rows = Vec::with_capacity(t.rows.len());
    for src in &t.rows {
        let mut cells = Vec::with_capacity(src.len());
        let mut col = 0;
        let mut values = src.iter();
        while col < grid.len() {
            let field = values.next();
            let span = field.map_or(1, |c| c.span.clamp(1, grid.len() - col));
            let mut p = Paragraph::new();
            if let Some(c) = field {
                text(&mut p, &c.text, c.size, c.bold, c.italic, c.color)
            }
            let props = CellProps { width: Some(grid[col..col + span].iter().sum()), span: span as u32, ..Default::default() };
            cells.push(wm::Cell { props, blocks: vec![wm::para_block(p)], ..Default::default() });
            col += span;
        }
        rows.push(wm::Row { cells, ..Default::default() });
    }
    wm::Table { rows, grid, props, ..Default::default() }
}

fn section(p: &Page) -> SectionProps {
    let dim = |v: f64, fallback| if v.is_finite() { v.clamp(3., 1584.) as f32 } else { fallback };
    let (w, h) = (dim(p.width, 612.), dim(p.height, 792.));
    let (mx, my) = ((w / 8.).min(72.), (h / 8.).min(72.));
    SectionProps {
        page_w: w,
        page_h: h,
        margin_top: my,
        margin_left: mx,
        margin_bottom: my,
        margin_right: mx,
        header: my / 2.,
        footer: my / 2.,
        ..Default::default()
    }
}

fn image(media: String, w: f32, h: f32, float: Float) -> InlineObject {
    InlineObject::Image { media, w, h, float, alt: String::new(), fx: Default::default(), crop: [0.; 4], ole: None }
}
fn positive_dimension(n: f64) -> f32 {
    if n.is_finite() { n.clamp(1., 78740.) as f32 } else { 1. }
}
fn picture(media: String, im: &Image, sec: &SectionProps) -> Paragraph {
    let w = (im.rect[2] - im.rect[0]).clamp(1., 1e8);
    let h = (im.rect[3] - im.rect[1]).clamp(1., 1e8);
    let fit = (f64::from((sec.page_w - sec.margin_left - sec.margin_right).max(1.)) / w)
        .min(f64::from((sec.page_h - sec.margin_top - sec.margin_bottom).max(1.)) / h)
        .min(1.);
    let mut p = Paragraph::new();
    p.push_object(image(media, (w * fit) as f32, (h * fit) as f32, Float::default()), &CharProps::default());
    p
}

fn positioned(page: &Page, normal: f64) -> bool {
    if page.blocks.iter().any(|b| b.rotation.abs() > 0.1) {
        return true;
    }
    let artwork = page
        .images
        .iter()
        .map(|i| (i.rect, None))
        .chain(page.blocks.iter().enumerate().filter(|(_, b)| b.size >= normal * 2.).map(|(i, b)| (b.rect, Some(i))));
    let mut remaining = 2_000_000usize;
    for ([l, b, r, t], own) in artwork {
        // Fall back to editable positioned objects if an unusually dense
        // page would require too many pairwise overlap checks.
        if page.blocks.len() > remaining {
            return true;
        }
        remaining -= page.blocks.len();
        if page.blocks.iter().enumerate().any(|(i, word)| {
            let [x, y, u, v] = word.rect;
            own != Some(i) && x < r && y < t && u > l && v > b
        }) {
            return true;
        }
    }
    false
}
struct Output {
    file: Document,
    quota: MediaQuota,
    rtf: Option<pictures::Budget>,
    missing: Vec<usize>,
    index: usize,
}
fn minimal() -> Paragraph {
    let mut p = Paragraph::new();
    p.props.line_spacing = Some(LineSpacing::fixed(1.));
    p.props.space_before = Some(0.);
    p.props.space_after = Some(0.);
    p
}
impl Output {
    fn store(&mut self, im: &Image) -> Option<String> {
        let bytes = if self.quota.accept(im) && im.rect.iter().all(|v| v.is_finite()) {
            match self.rtf.as_mut() {
                Some(limits) => limits.prepare(im),
                None if matches!(im.ext, "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff") => Some((im.bytes.to_vec(), im.ext)),
                _ => None,
            }
        } else {
            None
        };
        if let Some((bytes, ext)) = bytes {
            return Some(self.file.add_media(bytes, ext));
        }
        if self.missing.last() != Some(&self.index) {
            self.missing.push(self.index)
        }
        None
    }
    fn place(&mut self, page: &Page, sec: &SectionProps, normal: f64) {
        let mut objects = minimal();
        let layer = |i: usize| u32::try_from(i).unwrap_or(u32::MAX).min(999_999);
        let location = |rect: [f64; 4], angle: f64, z: u32, w: f32, h: f32| {
            // Never put a non-finite pen offset into a DrawingML frame.
            let [l, b, r, t] = rect.map(|v| if v.is_finite() { v.clamp(-78740., 78740.) } else { 0. });
            let x = ((l + r) * 0.5 - f64::from(w) * 0.5).clamp(-78740., 78740.) as f32;
            let y = (f64::from(sec.page_h) - (b + t) * 0.5 - f64::from(h) * 0.5).clamp(-78740., 78740.) as f32;
            let rot = if angle.is_finite() { (-angle).rem_euclid(360.) as f32 } else { 0. };
            Float {
                x,
                y,
                z,
                rot,
                h_rel: Anchor::Page,
                v_rel: Anchor::Page,
                wrap: if z >= 2_000_001 { Wrap::InFrontOfText } else { Wrap::BehindText },
                ..Default::default()
            }
        };
        let sorted = reading_order(page, page.blocks.iter().map(|b| (b.rect, b.size, b)).collect());
        for (i, b) in sorted.into_iter().enumerate() {
            let mut p = Paragraph::new();
            p.props.space_after = Some(0.);
            p.props.space_before = Some(0.);
            text(&mut p, &b.text, b.size, b.bold, b.italic, b.color);
            let key = self.file.add_part(PartKind::TextBox, vec![wm::para_block(p)]);
            if let Some(part) = self.file.parts.get_mut(&key) {
                part.body.inset = Some([0; 4]);
                part.body.auto_fit = true;
            }
            let [l, bottom, r, top] = b.rect;
            let mut w = positive_dimension(r - l);
            let mut h = positive_dimension(top - bottom);
            if b.rotation.to_radians().sin().abs() > 0.707 {
                std::mem::swap(&mut w, &mut h)
            }
            let z = if b.size >= 2. * normal { 1 } else { 2_000_001 };
            let float = location(b.rect, b.rotation, z + layer(i), w, h);
            objects.push_object(
                InlineObject::Shape {
                    kind: ShapeKind::TextBox,
                    w,
                    h,
                    float,
                    story: Some(key),
                    fill: None,
                    stroke: None,
                    stroke_width: 0.,
                    freeform: None,
                    effects: Default::default(),
                    extra: Default::default(),
                },
                &CharProps::default(),
            );
        }
        for (i, im) in page.images.iter().enumerate() {
            if let Some(media) = self.store(im) {
                let [w, h] = im.size.map(positive_dimension);
                let float = location(im.rect, im.rotation, 1_000_001 + layer(i), w, h);
                objects.push_object(image(media, w, h, float), &CharProps::default());
            }
        }
        self.file.body.push(wm::para_block(objects));
    }
    fn flow(&mut self, page: &Page, sec: &SectionProps) {
        for entry in items(std::slice::from_ref(page)) {
            let p = match entry {
                Item::PageBreak => continue,
                Item::Table(t) => {
                    if matches!(self.file.body.last().map(Arc::as_ref), Some(wm::Block::Grid(_))) {
                        self.file.body.push(wm::para_block(Paragraph::new()));
                    }
                    self.file.body.push(Arc::new(wm::Block::Grid(table(&t))));
                    continue;
                }
                Item::Para(runs, n) => {
                    let mut p = Paragraph::new();
                    if n != 0 {
                        p.props.style = Some(format!("Heading{n}"));
                    }
                    for r in runs {
                        let b = r.block;
                        text(&mut p, &r.text, b.size, b.bold, b.italic, b.color);
                    }
                    p
                }
                Item::Img(im) => {
                    let Some(key) = self.store(im) else { continue };
                    picture(key, im, sec)
                }
            };
            self.file.body.push(wm::para_block(p));
        }
    }
}
fn assemble(pages: &[Page], meta: &Meta, rtf: Option<pictures::Budget>) -> (Document, Vec<usize>) {
    let mut file = Document::new();
    file.body.clear();
    file.core.title = meta.title.to_owned();
    file.styles = Arc::new(theme(meta));
    if let Some(bg) = pages.first().and_then(|p| p.background)
        && rgb8(bg) != [255; 3]
        && pages.iter().all(|p| p.background == Some(bg))
    {
        let [r, g, b] = rgb8(bg);
        file.settings.page_color = Some(Rgb(r, g, b));
    }
    let mut output = Output { file, quota: MediaQuota::default(), rtf, missing: vec![], index: 0 };
    for (i, page) in pages.iter().enumerate() {
        output.index = i;
        let sec = section(page);
        let normal = body_size(std::slice::from_ref(page));
        if output.rtf.is_none() && positioned(page, normal) {
            output.place(page, &sec, normal);
        } else {
            output.flow(page, &sec);
        }
        if i + 1 == pages.len() {
            output.file.last_section = sec;
        } else {
            let mut end = minimal();
            end.section = Some(Box::new(sec));
            output.file.body.push(wm::para_block(end));
        }
    }
    output.file.ensure_nonempty();
    (output.file, output.missing)
}
pub(crate) fn word_doc(pages: &[Page], meta: &Meta) -> Document {
    assemble(pages, meta, None).0
}
pub(crate) fn flow_doc(pages: &[Page], meta: &Meta) -> (Document, Vec<usize>) {
    flow_doc_with_budget(pages, meta, Default::default())
}
fn flow_doc_with_budget(pages: &[Page], meta: &Meta, limits: pictures::Budget) -> (Document, Vec<usize>) {
    assemble(pages, meta, Some(limits))
}
