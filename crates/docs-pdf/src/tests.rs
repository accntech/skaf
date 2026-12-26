use std::sync::Arc;

use skaf_docs_layout::display::{DeleteMark, MarkupOptions};
use skaf_docs_model::para::InlineObject;
use skaf_docs_model::picfx::PicFx;
use skaf_docs_model::props::NumRef;
use skaf_docs_model::{Block, CharProps, Document, ListKind, Paragraph, Table, Watermark, para_block};

use crate::*;
use skaf_docs_layout::LayoutOptions;
use skaf_docs_layout::display::DisplayOptions;

#[test]
fn pdf_run_shading_uses_a_repeating_brush() {
    use skaf_docs_model::{
        Pos,
        props::{RunShading, Shading, ShadingPattern},
    };
    let mut brochure = Document::from_text("Tint the full run");
    let brush = Shading { foreground: Some(Rgb(9, 33, 98)), background: Some(Rgb::WHITE), pattern: ShadingPattern::Percent20 };
    let style = Arc::new(RunShading { mask: brush, foreground_theme: None, background_theme: None });
    brochure
        .format_range(&Pos::body(0, 0), &Pos::body(0, 17), &|properties| {
            properties.shading = brush.preview();
            properties.shading_detail = Some(Arc::clone(&style));
        })
        .unwrap();
    let pdf = export(&brochure, &PdfOptions { compress: false, ..Default::default() }).unwrap();
    let ops = String::from_utf8_lossy(&pdf);
    for expectation in ["/PatternType 1", "/XStep 4", "/YStep 4"] {
        assert!(ops.contains(expectation));
    }
    assert!(!decoded_book(&pdf).pages().is_empty());
}

#[test]
fn pdf_preset_lines_and_connector_paths_use_the_requested_cap() {
    use skaf_docs_model::connector::{LineCap, ShapeExtra};
    for kind in [ShapeKind::Line, ShapeKind::StraightConnector] {
        for (cap, number) in [(LineCap::Flat, None), (LineCap::Round, Some("1")), (LineCap::Square, Some("2"))] {
            let line = InlineObject::Shape {
                kind,
                w: 40.,
                h: 0.,
                fill: None,
                stroke: Some(Rgb::BLACK),
                stroke_width: 10.,
                float: float_at(100., 100.),
                story: None,
                freeform: None,
                effects: Default::default(),
                extra: ShapeExtra { cap, ..Default::default() },
            };
            let raw = operators(&one_object(line, ""), PdfOptions::default());
            let mut previous = "";
            let mut overrides = Vec::new();
            for token in raw.split_ascii_whitespace() {
                if token == "J" && matches!(previous, "1" | "2") {
                    overrides.push(previous);
                }
                previous = token;
            }
            match number {
                Some(expected) => assert!(overrides.contains(&expected), "{kind:?} {cap:?}"),
                None => assert!(overrides.is_empty(), "butt caps require no override"),
            }
        }
    }
}

fn png() -> Vec<u8> {
    let swatch = image::RgbaImage::from_fn(16, 8, |column, row| [column as u8 * 13, row as u8 * 21, 188, 255].into());
    skaf_docs_geom::picture::encode_png(&swatch.into()).unwrap()
}

fn image_item(media: String, (w, h): (f32, f32), alt: &str) -> InlineObject {
    InlineObject::Image { media, w, h, alt: alt.into(), float: Default::default(), crop: [0.; 4], fx: PicFx::default(), ole: None }
}

fn append(paragraph: &mut Paragraph, value: &str, props: CharProps) {
    paragraph.insert_text(paragraph.len(), value, &props).unwrap();
}

fn paragraph(value: &str) -> Arc<Block> {
    para_block(Paragraph::with_text(value, CharProps::default()))
}

fn sample() -> Document {
    let mut doc = Document::new();
    let meta = &mut doc.core;
    meta.title = "PDF Sample".into();
    meta.creator = "Ada Writer".into();
    meta.subject = "Testing".into();
    meta.keywords = "pdf, export".into();
    meta.created = "2024-05-06T07:08:09Z".into();

    let regular = CharProps::default();
    let pieces = [
        ("Hello Skaf Docs, ", regular.clone()),
        ("bold words", CharProps { bold: Some(true), ..Default::default() }),
        (" and a website", CharProps { link: Some("https://example.com/".into()), ..Default::default() }),
        (" back to top", CharProps { italic: Some(true), link: Some("#intro".into()), ..Default::default() }),
    ];
    let mut greeting = Paragraph::new();
    for (content, style) in pieces {
        append(&mut greeting, content, style);
    }
    let mut intro = Paragraph::with_text("Introduction", regular.clone()).styled("Heading1");
    intro.insert_object(intro.len(), InlineObject::BookmarkStart { name: "intro".into() }, &regular).unwrap();
    let details = Paragraph::with_text("Details", regular.clone()).styled("Heading2");
    doc.body = vec![para_block(intro), para_block(greeting), para_block(details)];

    let number = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
    doc.body.extend(["alpha item", "beta item"].map(|value| {
        let mut item = Paragraph::with_text(value, regular.clone()).styled("ListParagraph");
        item.props.numbering = Some(NumRef::new(number, 0));
        para_block(item)
    }));
    let mut table = Table::new(2, 2, 400.);
    for (row, cells) in table.rows.iter_mut().enumerate() {
        for (col, cell) in cells.cells.iter_mut().enumerate() {
            cell.blocks = vec![paragraph(&format!("Cell{row}{col}"))];
        }
    }

    let media = doc.add_media(png(), "png");
    let mut image = image_item(media, (80., 40.), "gradient");
    if let InlineObject::Image { crop, .. } = &mut image {
        crop[0] = 0.1;
    }
    let mut pictured = Paragraph::with_text("Figure: ", regular.clone());
    pictured.insert_object(pictured.len(), image, &regular).unwrap();
    let mut page_two = Paragraph::with_text("Second page", regular.clone()).styled("Heading1");
    page_two.props.page_break_before = Some(true);
    let styled = Paragraph::with_text("Dotted and wavy", CharProps { underline: Some(skaf_docs_model::props::Underline::Wave), ..regular });
    doc.body.extend([Arc::new(Block::Grid(table)), para_block(pictured), para_block(page_two), para_block(styled)]);
    doc.settings.watermark = Some(Watermark::default());
    doc.settings.page_color = Some(Rgb(255, 254, 240));
    doc
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextExtractionMode {
    Full,
    RawToUnicode,
    Artifacts,
    Tagged,
}

enum Capture<'a> {
    Text(TextExtractionMode, &'a mut String),
    Colors(&'a mut Vec<(String, [u8; 3])>),
    Glyphs(&'a mut Vec<StreamGlyph>),
    Outlines(&'a mut Vec<[i64; 4]>),
    Images(&'a mut Vec<(u32, u32, kurbo::Rect)>),
    Paint(&'a mut PaintLog),
    Ink(&'a mut Vec<ObservedInk>),
    Frames(&'a mut Vec<GlyphFrame>),
}

struct MarkedContent {
    alternate: Option<String>,
    artifact: bool,
    has_id: bool,
}

struct PdfTextReader<'a> {
    output: Capture<'a>,
    marked: Vec<MarkedContent>,
    properties: std::vec::IntoIter<Option<String>>,
}

mod text_reader {
    use super::{Capture, GlyphFrame, InkKind, MarkedContent, ObservedInk, PdfTextReader, StreamGlyph, TextExtractionMode};
    use hayro_interpret::font::Glyph;
    use hayro_interpret::{BlendMode, ClipPath, Device, GlyphDrawMode, Image, Paint, PathDrawMode, SoftMask};
    use kurbo::{Affine, BezPath, Point, Rect, Shape};

    impl Device<'_> for PdfTextReader<'_> {
        fn begin_marked_content(&mut self, role: &[u8], mcid: Option<i32>) {
            if matches!(self.output, Capture::Text(_, _) | Capture::Glyphs(_)) {
                self.marked.push(MarkedContent {
                    alternate: self.properties.next().flatten(),
                    artifact: role == b"Artifact",
                    has_id: mcid.is_some(),
                });
            }
        }

        fn end_marked_content(&mut self) {
            self.marked.pop();
        }

        fn draw_glyph(&mut self, glyph: &Glyph<'_>, page: Affine, placement: Affine, ink: &Paint<'_>, drawing: &GlyphDrawMode) {
            if let Capture::Paint(log) = &mut self.output {
                log.text += 1;
                return;
            }
            if let Capture::Frames(output) = &mut self.output {
                let [a, b, c, d, origin, _] = (page * placement).as_coeffs();
                output.push(GlyphFrame { origin, scales: [a.hypot(b), d.hypot(c)] });
                return;
            }
            if let Capture::Ink(output) = &mut self.output {
                note_ink(output, InkKind::Text, ink);
                return;
            }
            if matches!(drawing, GlyphDrawMode::Stroke(_)) {
                return;
            }
            match &mut self.output {
                Capture::Text(mode, result) => {
                    let artifact = self.marked.iter().any(|entry| entry.artifact);
                    let accepted = match mode {
                        TextExtractionMode::Artifacts => artifact,
                        TextExtractionMode::Tagged => !artifact && self.marked.iter().any(|entry| entry.has_id),
                        _ => true,
                    };
                    if !accepted {
                        return;
                    }
                    if let Some(substitute) = self.marked.iter_mut().find_map(|entry| entry.alternate.as_mut()) {
                        result.push_str(substitute);
                        substitute.clear();
                    } else {
                        append_glyph(result, glyph, *mode != TextExtractionMode::RawToUnicode);
                    }
                }
                Capture::Colors(runs) => {
                    let Paint::Color(ink) = ink else { return };
                    let [r, g, b, _] = ink.to_rgba().to_rgba8();
                    let swatch = [r, g, b];
                    if runs.last().is_none_or(|(_, color)| *color != swatch) {
                        runs.push((String::new(), swatch));
                    }
                    if let Some((text, _)) = runs.last_mut() {
                        append_glyph(text, glyph, true);
                    }
                }
                Capture::Glyphs(samples) => {
                    let text = if let Some(alternate) = self.marked.iter_mut().find_map(|entry| entry.alternate.as_mut()) {
                        (!alternate.is_empty()).then(|| std::mem::take(alternate))
                    } else {
                        glyph.as_unicode().map(|mapping| match mapping {
                            hayro_cmap::BfString::Char(ch) => ch.to_string(),
                            hayro_cmap::BfString::String(text) => text,
                        })
                    };
                    let transform = page * placement;
                    let baseline = (transform * Point::ZERO).y;
                    let edges = outline_bounds(glyph, transform).map(|bounds| (bounds.x0, bounds.x1));
                    samples.push(StreamGlyph { text, baseline, x_extent: edges });
                }
                Capture::Outlines(outlines) => {
                    if let Some(bounds) = outline_bounds(glyph, page * placement) {
                        outlines.push([bounds.x0, bounds.y0, bounds.x1, bounds.y1].map(|value| (10.0 * value).round() as i64));
                    }
                }
                Capture::Images(_) | Capture::Paint(_) | Capture::Ink(_) | Capture::Frames(_) => {}
            }
        }

        fn draw_path(&mut self, outline: &BezPath, transform: Affine, ink: &Paint<'_>, mode: &PathDrawMode) {
            use kurbo::PathEl;
            if let Capture::Ink(output) = &mut self.output {
                let kind = match mode {
                    PathDrawMode::Fill(_) => InkKind::Fill,
                    PathDrawMode::Stroke(_) => InkKind::Stroke(outline.elements().len()),
                };
                note_ink(output, kind, ink);
                return;
            }
            let Capture::Paint(record) = &mut self.output else { return };
            record.paths += 1;
            match mode {
                PathDrawMode::Fill(_) => record.fill.push(transform * outline.clone()),
                PathDrawMode::Stroke(style) => {
                    if let [PathEl::MoveTo(start), PathEl::LineTo(end)] = outline.elements() {
                        let width = f64::from(style.line_width) * transform.determinant().abs().sqrt();
                        record.stroke.push((transform * *start, transform * *end, width));
                    }
                }
            }
        }
        fn draw_image(&mut self, image: Image<'_, '_>, placement: Affine) {
            if let Capture::Images(images) = &mut self.output {
                let size = (image.width(), image.height());
                let pixels = Rect::from_origin_size((0.0, 0.0), (f64::from(size.0), f64::from(size.1)));
                images.push((size.0, size.1, placement.transform_rect_bbox(pixels)));
            }
        }
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn set_soft_mask(&mut self, _: Option<SoftMask<'_>>) {}
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn pop_clip_path(&mut self) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode) {}
        fn pop_transparency_group(&mut self) {}
    }

    fn note_ink(output: &mut Vec<ObservedInk>, kind: InkKind, ink: &Paint<'_>) {
        if let Paint::Color(color) = ink {
            output.push(ObservedInk { kind, rgba: color.to_rgba().to_rgba8() });
        }
    }

    fn outline_bounds(glyph: &Glyph<'_>, transform: Affine) -> Option<Rect> {
        let Glyph::Outline(outline) = glyph else { return None };
        let path = outline.outline();
        (!path.elements().is_empty()).then(|| (transform * path).bounding_box())
    }

    fn append_glyph(target: &mut String, glyph: &Glyph<'_>, replace_invalid: bool) {
        match glyph.as_unicode() {
            Some(hayro_cmap::BfString::Char(ch)) => target.push(ch),
            Some(hayro_cmap::BfString::String(text)) => target.push_str(&text),
            None if replace_invalid => target.push(char::REPLACEMENT_CHARACTER),
            _ => {}
        }
    }
}

fn read_page_text<'pdf>(
    page: &hayro_syntax::page::Page<'pdf>,
    pdf: &'pdf hayro_syntax::Pdf,
    cache: &hayro_interpret::InterpreterCache<'pdf>,
    capture: Capture<'_>,
) {
    use hayro_interpret::{Context, InterpreterSettings, interpret_page};

    let has_properties =
        matches!(capture, Capture::Glyphs(_)) || matches!(capture, Capture::Text(mode, _) if mode != TextExtractionMode::RawToUnicode);
    let properties = if has_properties { actual_texts(page) } else { Vec::new() };
    let mut observer = PdfTextReader { output: capture, marked: Vec::new(), properties: properties.into_iter() };
    let area = kurbo::Rect::from_origin_size((0.0, 0.0), (1.0, 1.0));
    let settings = InterpreterSettings::default();
    let mut context = Context::new(kurbo::Affine::IDENTITY, area, cache, pdf.xref(), settings);
    interpret_page(page, &mut context, &mut observer);
}

fn extract_text(bytes: &[u8]) -> Vec<String> {
    extract_text_mode(bytes, TextExtractionMode::Full)
}

fn extract_raw_tounicode_text(bytes: &[u8]) -> Vec<String> {
    extract_text_mode(bytes, TextExtractionMode::RawToUnicode)
}

fn extract_text_mode(bytes: &[u8], mode: TextExtractionMode) -> Vec<String> {
    let doc = hayro_syntax::Pdf::new(bytes.to_vec()).expect("exported PDF is readable");
    let cache = hayro_interpret::InterpreterCache::new();
    doc.pages()
        .iter()
        .map(|page| {
            let mut text = String::new();
            read_page_text(page, &doc, &cache, Capture::Text(mode, &mut text));
            text
        })
        .collect()
}

fn extract_colored_text(bytes: &[u8]) -> Vec<(String, [u8; 3])> {
    let mut runs = Vec::new();
    capture_pages(bytes, Capture::Colors(&mut runs));
    runs
}

fn capture_pages(bytes: &[u8], mut capture: Capture<'_>) {
    let doc = hayro_syntax::Pdf::new(bytes.to_vec()).expect("exported PDF is readable");
    let cache = hayro_interpret::InterpreterCache::new();
    for page in doc.pages().iter() {
        let output = match &mut capture {
            Capture::Text(mode, text) => Capture::Text(*mode, text),
            Capture::Colors(runs) => Capture::Colors(runs),
            Capture::Glyphs(samples) => Capture::Glyphs(samples),
            Capture::Outlines(outlines) => Capture::Outlines(outlines),
            Capture::Images(images) => Capture::Images(images),
            Capture::Paint(record) => Capture::Paint(record),
            Capture::Ink(record) => Capture::Ink(record),
            Capture::Frames(record) => Capture::Frames(record),
        };
        read_page_text(page, &doc, &cache, output);
    }
}

fn squash(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for token in text.split_whitespace() {
        if !result.is_empty() {
            result.push(' ');
        }
        result.push_str(token);
    }
    result
}

fn decoded_book(bytes: &[u8]) -> hayro_syntax::Pdf {
    hayro_syntax::Pdf::new(bytes.to_vec()).expect("valid exported PDF")
}

fn export_text(doc: &Document, options: &PdfOptions) -> String {
    squash(&extract_text(&export(doc, options).expect("PDF text")).join(" "))
}

fn operators(doc: &Document, options: PdfOptions) -> String {
    let bytes = export(doc, &PdfOptions { compress: false, ..options }).expect("uncompressed PDF");
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn pdf_export_reproduces_the_laid_out_pages_and_document_metadata() {
    let draft = sample();
    let original = layout(&draft, &mut LayoutCache::default(), &LayoutOptions::default());
    let payload = export(&draft, &PdfOptions::default()).unwrap();
    assert!(payload.starts_with(b"%PDF-"));
    assert!(original.pages.len() >= 2);
    assert_eq!(decoded_book(&payload).pages().len(), original.pages.len());

    let pages = extract_text(&payload);
    let extraction = squash(&pages.join(" "));
    let sequences = ["Introduction", "Details", "alpha item", "beta item", "Cell00", "Cell11", "Second page", "DRAFT"];
    for marker in sequences {
        assert!(extraction.contains(marker), "missing text {marker}");
    }
    assert!(squash(&pages[0]).contains("Hello Skaf Docs, bold words and a website back to top"));

    let program = operators(&draft, PdfOptions::default());
    assert!(["/FontFile2", "/FontFile3"].iter().any(|entry| program.contains(entry)));
    assert!(program.contains("/URI (https://example.com/)") || program.contains("/URI(https://example.com/)"));
    assert!(program.contains("/Subtype /Link") || program.contains("/Subtype/Link"));
    for token in ["/ToUnicode", "/Outlines", "/StructTreeRoot", "/Image", "Introduction", "PDF Sample", "Ada Writer", "D:20240506070809"] {
        assert!(program.contains(token), "missing PDF object or value {token}");
    }
}

#[test]
fn pdf_page_selection_outputs_only_requested_pages_and_reports_invalid_indexes() {
    let doc = sample();
    let select = |pages| export(&doc, &PdfOptions { pages: Some(pages), tagged: false, ..Default::default() });
    let second = select(vec![1]).expect("second page");
    assert_eq!(decoded_book(&second).pages().len(), 1);
    assert!(squash(&extract_text(&second).join(" ")).contains("Second page"));
    for (pages, error) in [(vec![], PdfError::NoPages), (vec![99], PdfError::BadPage(100))] {
        assert_eq!(select(pages), Err(error));
    }
}

#[test]
fn malformed_page_media_and_font_data_leave_a_valid_export_boundary() {
    let mut doc = Document::from_text("Sample\nmedia\nFallback 😀 עברית");
    doc.last_section.page_w = f32::NAN;
    doc.last_section.page_h = 1.0e9;
    doc.media.insert("bad.png".into(), Arc::new(b"not a raster".to_vec()));
    let mut page = Paragraph::with_text("media", CharProps::default());
    for (key, width, height, crop) in [("bad.png", f32::INFINITY, -3., [f32::NAN; 4]), ("absent", 10., 10., [0.; 4])] {
        let item = InlineObject::Image {
            media: key.into(),
            w: width,
            h: height,
            crop,
            fx: Default::default(),
            ole: None,
            alt: String::new(),
            float: Default::default(),
        };
        page.insert_object(0, item, &CharProps::default()).unwrap();
    }
    doc.body[1] = para_block(page);
    doc.body[2] = para_block(
        Paragraph::with_text("Fallback 😀 עברית", CharProps { font: Some("Missing font".into()), size: Some(2000.), ..Default::default() })
            .styled("Heading9"),
    );
    for (tagged, label) in [(true, "   ".to_owned()), (false, "😀".repeat(500))] {
        doc.settings.watermark = Some({
            let mut mark = Watermark::default();
            mark.typography.text = label;
            mark.placement.diagonal = tagged;
            mark.typography.font = "Unavailable".into();
            mark
        });
        if let Ok(bytes) = export(&doc, &PdfOptions { tagged, ..Default::default() }) {
            assert!(!decoded_book(&bytes).pages().is_empty());
        }
    }
    let blank = export(&Document::new(), &PdfOptions::default()).expect("exportable blank page");
    assert!(blank.starts_with(b"%PDF"));
}

fn new_revision(kind: skaf_docs_model::RevisionKind) -> skaf_docs_model::Revision {
    skaf_docs_model::Revision { kind, author: "Morgan".into(), move_name: None, timing: From::from((String::new(), None)) }
}

fn revision_pair() -> Document {
    use skaf_docs_model::RevisionKind::*;
    let mut doc = Document::new();
    doc.revisions.extend([new_revision(Delete), new_revision(Insert)]);
    let mut paragraph = Paragraph::new();
    for (value, paint) in [
        ("Keep ", CharProps::default()),
        ("Kansas ", CharProps { del: Some(0), ..Default::default() }),
        ("Missouri", CharProps { ins: Some(1), ..Default::default() }),
    ] {
        paragraph.insert_text(paragraph.len(), value, &paint).unwrap();
    }
    doc.body = vec![para_block(paragraph)];
    doc
}

#[test]
fn pdf_revision_visibility_depends_on_markup_and_deletion_style() {
    let doc = revision_pair();
    for (markup, delete_mark, expected) in [
        (false, DeleteMark::Strikethrough, "Keep Missouri"),
        (true, DeleteMark::Strikethrough, "Keep Kansas Missouri"),
        (true, DeleteMark::Hidden, "Keep Missouri"),
    ] {
        let opts = PdfOptions {
            include_markup: markup,
            revisions: {
                let mut revisions = MarkupOptions::default();
                revisions.deletion.mark = delete_mark;
                revisions
            },
            ..Default::default()
        };
        assert_eq!(export_text(&doc, &opts), expected);
    }
}

#[test]
fn revision_colors_respect_author_defaults_and_explicit_ink() {
    use skaf_docs_model::props::Rgb;
    let doc = revision_pair();
    for explicit in [false, true] {
        let mut markup = MarkupOptions::default();
        markup.addition.color = explicit.then_some(Rgb(0, 0, 255));
        markup.deletion.color = explicit.then_some(Rgb(255, 0, 0));
        let pdf = export(&doc, &PdfOptions { compress: false, include_markup: true, revisions: markup, ..Default::default() }).unwrap();
        let colors = extract_colored_text(&pdf);
        let by_run = |text: &str| colors.iter().find_map(|(run, rgb)| run.contains(text).then_some(*rgb)).expect("revision text");
        let (old, new) = (by_run("Kansas"), by_run("Missouri"));
        if explicit {
            assert_eq!((old, new), ([255, 0, 0], [0, 0, 255]));
            let raw = String::from_utf8_lossy(&pdf);
            for operator in ["1 0 0 rg", "0 0 1 rg"] {
                let wanted: Vec<_> = operator.split_whitespace().collect();
                assert!(raw.split_ascii_whitespace().collect::<Vec<_>>().windows(4).any(|window| window == wanted));
            }
        } else {
            assert_eq!(old, new);
            assert_ne!(old, [255, 0, 0]);
            assert_ne!(new, [0, 0, 255]);
        }
    }
}

fn heading(runs: &[(&str, CharProps)]) -> Arc<Block> {
    let mut line = Paragraph::new().styled("Heading1");
    for (value, change) in runs {
        line.insert_text(line.len(), value, change).unwrap();
    }
    para_block(line)
}

fn check_heading_modes(doc: &Document, present: &str, absent: &[&str], modes: &[(bool, bool)]) {
    for &(tagged, include_markup) in modes {
        let raw = operators(doc, PdfOptions { tagged, include_markup, ..Default::default() });
        assert!(raw.contains("/Outlines") && raw.contains(present), "{present} absent from outlines ({tagged}, {include_markup})");
        for hidden in absent {
            assert!(!raw.contains(hidden), "unexpected {hidden} in PDF ({tagged}, {include_markup})");
        }
    }
}

#[test]
fn selective_removal_preserves_the_visible_heading_and_its_bookmark() {
    let mut doc = Document::from_text("Body copy");
    doc.revisions.push(new_revision(skaf_docs_model::RevisionKind::Delete));
    let deleted = CharProps { del: Some(0), ..Default::default() };
    let before = ("Introduction ", CharProps::default());
    let after = ("Part Two", CharProps::default());
    let removed = ("REMOVED ", deleted.clone());
    doc.body.insert(0, heading(&[before, removed, after]));
    doc.body.push(heading(&[("RETIRED", deleted)]));
    check_heading_modes(&doc, "Introduction Part Two", &["REMOVED", "RETIRED"], &[(false, false), (true, false)]);
    let markup = operators(&doc, PdfOptions { include_markup: true, ..Default::default() });
    assert!(markup.contains("Introduction REMOVED Part Two"));
    assert!(markup.contains("RETIRED"));
}

#[test]
fn hidden_heading_fragments_never_appear_in_navigation() {
    let mut doc = Document::from_text("Related text\nFinal text");
    let hidden = CharProps { hidden: Some(true), ..Default::default() };
    Arc::make_mut(&mut doc.styles).upsert(skaf_docs_model::Style {
        id: "Invisible".into(),
        name: "Invisible".into(),
        kind: skaf_docs_model::StyleKind::Character,
        chr: hidden.clone(),
        ..Default::default()
    });
    doc.body.insert(0, heading(&[("Navigation ", CharProps::default()), ("OMITTED ", hidden.clone()), ("Anchor", CharProps::default())]));
    doc.body.insert(2, heading(&[("DISABLED", hidden)]));
    doc.body.insert(3, heading(&[("DERIVED", CharProps { style: Some("Invisible".into()), ..Default::default() })]));
    check_heading_modes(&doc, "Navigation Anchor", &["OMITTED", "DISABLED", "DERIVED"], &[(false, false), (true, false), (true, true)]);
}

fn thread_clock() -> Option<u64> {
    let stats = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    stats.split_ascii_whitespace().next()?.parse().ok()
}

fn timed(work: impl FnOnce()) -> f64 {
    let start = std::time::Instant::now();
    let cpu = thread_clock();
    work();
    cpu.zip(thread_clock()).map_or_else(|| start.elapsed().as_secs_f64(), |(start, end)| end.saturating_sub(start) as f64 / 1.0e9)
}

fn cost_ratio(scale: usize, mut small: impl FnMut(), mut big: impl FnMut()) -> (f64, f64, f64) {
    small();
    big();
    let mut best = [f64::INFINITY; 2];
    for repeat in 0..5 {
        let mut baseline = || timed(|| (0..scale).for_each(|_| small())) / scale as f64;
        let mut workload = || timed(&mut big);
        let sizes = if repeat % 2 == 0 {
            [baseline(), workload()]
        } else {
            let large = workload();
            [baseline(), large]
        };
        best.iter_mut().zip(sizes).for_each(|(best, size)| *best = best.min(size));
    }
    let [baseline, sample] = best;
    (baseline, sample, sample / baseline.max(1.0e-9))
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn long_fragmented_hidden_headings_export_in_linear_time() {
    let fragmented = |n: usize| {
        let mut doc = Document::from_text("After");
        for pattern in [true, false] {
            let text = "abcdefg ".repeat(n / 8);
            let mut heading = Paragraph::with_text(&text, CharProps::default()).styled("Heading1");
            heading.runs = text
                .bytes()
                .enumerate()
                .map(|(i, _)| {
                    let hidden = pattern || i.is_multiple_of(2);
                    let bold = i & 2 == 0;
                    skaf_docs_model::Run::new(1, CharProps { hidden: Some(hidden), bold: Some(bold), ..Default::default() })
                })
                .collect();
            doc.body.insert(usize::from(!pattern), para_block(heading));
        }
        doc
    };

    let count = 12_500;
    let (small, big) = (fragmented(count), fragmented(count * 8));
    let options = PdfOptions { compress: false, ..Default::default() };
    let job = |doc| {
        let payload = export(doc, &options).unwrap();
        std::hint::black_box(payload);
    };
    let (small_time, full_time, relative) = cost_ratio(8, || job(&small), || job(&big));
    assert!(relative < 24., "{small_time:.3}s to {full_time:.3}s for 8× the input ({relative:.2}×)");
    let raw = operators(&big, options);
    assert!(raw.contains("bdf bdf"));
    assert!(!raw.contains("abcd"));
}

#[test]
fn table_header_styles_can_hide_heading_fragments_and_entire_bookmarks() {
    use skaf_docs_model::{Style, StyleKind, styles::TableStyleParts};
    let mut doc = Document::from_text("Preceding copy");
    let name = "PrivateHeader";
    let styles = Arc::make_mut(&mut doc.styles);
    styles.upsert(Style {
        id: name.into(),
        name: name.into(),
        kind: StyleKind::Table,
        table: Some(TableStyleParts { header_chr: CharProps { hidden: Some(true), ..Default::default() }, ..Default::default() }),
        ..Default::default()
    });
    let mut table = Table::new(2, 2, 400.);
    table.props.style = Some(name.to_owned());
    let default = CharProps::default();
    table.rows[0].cells[0].blocks = vec![heading(&[("INTERNALHEADING", default.clone())])];
    table.rows[0].cells[1].blocks =
        vec![heading(&[("Contents ", CharProps { hidden: Some(false), ..Default::default() }), ("HIDDENCELL", default.clone())])];
    table.rows[1].cells[0].blocks = vec![para_block(Paragraph::with_text("Cell details", default))];
    doc.body.push(Arc::new(Block::Grid(table)));
    check_heading_modes(&doc, "Contents", &["INTERNALHEADING", "HIDDENCELL"], &[(false, false), (true, false), (true, true)]);
}

#[test]
fn exported_text_recovers_ligature_letters() {
    let doc = Document::from_text("office affine");
    let pages = layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default());
    let payload = export_layout(&doc, &pages, &PdfOptions::default()).unwrap();
    assert!(squash(&extract_text(&payload)[0]).contains("office affine"));
}

#[test]
fn shape_pdf_paths_validate_closed_and_open_dimensions() {
    use ShapeKind::*;
    let regular = Rect::new(0., 0., 10., 10.);
    for preset in [Rectangle, RoundedRectangle, Ellipse, FlowchartOr, Star, Heart, Arrow, ArrowLeft, ArrowUp, ArrowDown, Line, Diamond, Triangle] {
        assert!(shape_path(preset, &regular, None).is_some(), "{preset:?}");
    }
    for (w, h, allowed) in [
        (10., 0., true),
        (0., 10., true),
        (0., 0., false),
        (f32::NAN, 0., false),
        (f32::INFINITY, 0., false),
        (10., f32::NEG_INFINITY, false),
        (-10., 0., false),
        (0., -10., false),
        (10., -1., false),
    ] {
        for kind in [Line, StraightConnector] {
            assert_eq!(shape_path(kind, &Rect { x: 0., y: 0., w, h }, None).is_some(), allowed);
        }
    }
    for (shape, dim) in [(Rectangle, (10., 0.)), (Ellipse, (f32::NAN, 1.))] {
        assert!(shape_path(shape, &Rect::new(0., 0., dim.0, dim.1), None).is_none());
    }
}

#[test]
fn metadata_date_supports_the_full_timestamp_range() {
    assert_eq!(parse_iso("2024-02-03T04:05:06Z"), Some((2024, 2, 3, 4, 5, 6)));
    assert!(parse_iso("garbage").is_none());
    for (seconds, stamp) in [
        (0, (1970, 1, 1, 0, 0, 0)),
        (253_402_300_800, (10000, 1, 1, 0, 0, 0)),
        (-10_000_000_000_000, (-314918, 8, 13, 6, 13, 20)),
        (10_000_000_000_000, (318857, 5, 20, 17, 46, 40)),
    ] {
        assert_eq!(civil(seconds), stamp);
    }
}

fn field(instruction: &str, cached: &str) -> InlineObject {
    InlineObject::Field { instr: instruction.into(), result: cached.into(), locked: false, dirty: false, code: false, form: String::new() }
}

fn document_with_blocks(body: Vec<Arc<Block>>) -> Document {
    let mut doc = Document::new();
    doc.body = body;
    doc
}

#[test]
fn pdf_fields_use_per_page_results_in_both_running_heads_and_feet() {
    use skaf_docs_model::PartKind;
    let document = |headline: bool| {
        let mut doc = Document::new();
        let normal = CharProps::default();
        let running = if headline {
            let mut start = Paragraph::new();
            start.insert_object(0, field(r#"STYLEREF "Heading 1""#, "Stale"), &normal).unwrap();
            doc.last_section.headers.default = Some(doc.add_part(PartKind::Header, vec![para_block(start)]));
            "Heading1"
        } else {
            let mut bottom = Paragraph::with_text("Page  of ", normal.clone());
            bottom.insert_object(5, field("PAGE", ""), &normal).unwrap();
            bottom.insert_object(bottom.len(), field("NUMPAGES", ""), &normal).unwrap();
            doc.last_section.footers.default = Some(doc.add_part(PartKind::Footer, vec![para_block(bottom)]));
            "Normal"
        };
        doc.body = ["ChapterAlpha", "ChapterBeta"]
            .into_iter()
            .enumerate()
            .map(|(index, text)| {
                let mut paragraph = Paragraph::with_text(text, normal.clone()).styled(running);
                paragraph.props.page_break_before = (index > 0).then_some(true);
                para_block(paragraph)
            })
            .collect();
        doc
    };
    for header in [false, true] {
        let pdf = export(&document(header), &PdfOptions::default()).unwrap();
        let text = extract_text(&pdf);
        assert_eq!(text.len(), 2);
        for (index, content) in text.iter().enumerate() {
            assert!(!content.contains('\u{fffc}') && !content.contains("Stale"));
            if header {
                let chapter = ["ChapterAlpha", "ChapterBeta"][index];
                assert_eq!(content.matches(chapter).count(), 2);
            } else {
                assert!(squash(content).contains(&format!("Page {} of 2", index + 1)));
            }
        }
    }
}

fn unsubsettable_font(family: &str, gid: u16) -> Vec<u8> {
    let mut source = skaf_docs_fonts::bundled()[0].to_vec();
    let title = "Source Sans 3";
    assert_eq!(title.len(), family.len());
    let utf16 = |string: &str| string.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    for (from, to) in [(title.as_bytes().to_vec(), family.as_bytes().to_vec()), (utf16(title), utf16(family))] {
        let locations: Vec<_> = source.windows(from.len()).enumerate().filter_map(|(offset, value)| (from == value).then_some(offset)).collect();
        for offset in locations {
            source[offset..offset + to.len()].copy_from_slice(&to);
        }
    }
    let short = |data: &[u8], at| u16::from_be_bytes(data[at..at + 2].try_into().unwrap());
    let long = |data: &[u8], at| u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
    let tables = usize::from(short(&source, 4));
    let offset = |tag: &[u8; 4]| {
        let table = source[12..12 + tables * 16].as_chunks::<16>().0.iter().find(|table| &table[..4] == tag).unwrap();
        long(table, 8) as usize
    };
    let (head, glyf, loca) = (offset(b"head"), offset(b"glyf"), offset(b"loca"));
    let (stride, unit) = if short(&source, head + 50) == 0 { (2, 2) } else { (4, 1) };
    let cursor = loca + usize::from(gid) * stride;
    let end_at = cursor + stride;
    let original = if stride == 2 { u32::from(short(&source, cursor)) } else { long(&source, cursor) };
    let boundary = original + 10 / unit;
    let next = boundary.to_be_bytes();
    source[end_at..end_at + stride].copy_from_slice(&next[4 - stride..]);
    let outline = glyf + (original * unit) as usize;
    source[outline..outline + 2].copy_from_slice(&(-1i16).to_be_bytes());
    source
}

type SegmentRecord = (kurbo::Point, kurbo::Point, f64);

#[derive(Default)]
struct PaintLog {
    text: usize,
    paths: usize,
    fill: Vec<kurbo::BezPath>,
    stroke: Vec<SegmentRecord>,
}

fn pdf_paint(bytes: &[u8]) -> PaintLog {
    let mut observed = PaintLog::default();
    capture_pages(bytes, Capture::Paint(&mut observed));
    observed
}

fn count_glyphs_and_paths(bytes: &[u8]) -> (usize, usize) {
    let paint = pdf_paint(bytes);
    (paint.text, paint.paths)
}

fn filled_paths(bytes: &[u8]) -> Vec<kurbo::BezPath> {
    pdf_paint(bytes).fill
}

fn float_at(x: f32, y: f32) -> skaf_docs_model::para::Float {
    use skaf_docs_model::para::{Anchor, Float, Wrap};
    Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Page, v_rel: Anchor::Page, x, y, ..Default::default() }
}

fn one_object(object: InlineObject, source: &str) -> Document {
    let mut anchor = Paragraph::with_text(source, CharProps::default());
    anchor.insert_object(0, object, &CharProps::default()).unwrap();
    document_with_blocks(vec![para_block(anchor)])
}

fn untagged(doc: &Document) -> Vec<u8> {
    export(doc, &PdfOptions { tagged: false, ..Default::default() }).unwrap()
}

#[test]
fn rounded_rectangle_corner_radii_reach_the_painted_pdf_paths() {
    use kurbo::Shape;
    let covers = |corner, inset| {
        let object = InlineObject::Shape {
            kind: ShapeKind::RoundedRectangle,
            w: 200.,
            h: 100.,
            fill: Some(skaf_docs_model::fill::Fill::solid(Rgb(217, 217, 217))),
            stroke: None,
            stroke_width: 0.,
            float: float_at(72., 200.),
            story: None,
            freeform: None,
            effects: Default::default(),
            extra: skaf_docs_model::connector::ShapeExtra { corner, ..Default::default() },
        };
        filled_paths(&untagged(&one_object(object, "Anchor"))).into_iter().any(|path| {
            let bounds = path.bounding_box();
            (bounds.width() - 200.).abs() < 0.5 && path.contains((bounds.x0 + inset, bounds.y0 + inset).into())
        })
    };
    for (corner, inset, covered) in [(Some(0), 1., true), (Some(3565), 1., false), (Some(3565), 4., true), (None, 4., false)] {
        assert_eq!(covers(corner, inset), covered);
    }
}

#[test]
fn pdf_recovers_unsubsettable_fonts_as_outlines_and_truncates_wide_glyph_ids_safely() {
    let fonts = skaf_docs_fonts::FontDb::global();
    let regular = "Source Sans 3";
    let alternative = "Offset Sans 3";
    let gid = fonts.face(regular, "Regular").glyph_for('o');
    // One component is absent in the font fixture. The surrounding glyphs
    // still render, and the output contains their vector outlines.
    fonts.add_font(unsubsettable_font(alternative, gid.try_into().unwrap()));
    assert!(fonts.has_family(alternative));
    let face = fonts.face(alternative, "Regular");
    let phrase: String = "Fallback font, good result".chars().filter(|&c| face.glyph_for(c) != gid + 1).collect();
    let text = |family: &str| {
        document_with_blocks(vec![para_block(Paragraph::with_text(&phrase, CharProps { font: Some(family.into()), ..Default::default() }))])
    };
    let normal = text(regular);
    assert!(count_glyphs_and_paths(&untagged(&normal)).0 > 0);
    let log = pdf_paint(&untagged(&text(alternative)));
    assert_eq!(log.text, 0);
    assert!(log.paths > 0);

    let mut plan = layout(&normal, &mut LayoutCache::default(), &LayoutOptions::default());
    let options = PdfOptions { tagged: false, ..Default::default() };
    let before = count_glyphs_and_paths(&export_layout(&normal, &plan, &options).unwrap()).0;
    let mut changed = 0;
    for node in plan.pages.iter_mut().flat_map(|p| &mut p.items) {
        if let Placed::Lines { para, .. } = node
            && let Some(glyph) = Arc::make_mut(para).glyphs.first_mut()
        {
            glyph.gid = 70_000;
            changed += 1;
        }
    }
    assert_eq!(changed, 1);
    assert_eq!(count_glyphs_and_paths(&export_layout(&normal, &plan, &options).unwrap()).0, before);
}

#[test]
fn flat_group_axes_export_stroked_paths_and_lengthless_lines_are_omitted() {
    use skaf_docs_model::para::GroupChild;
    let build = |children| {
        let group = InlineObject::Group { w: 300., h: 100., float: float_at(72., 200.), ch_w: 300., ch_h: 100., children, canvas: None };
        count_glyphs_and_paths(&untagged(&one_object(group, "Anchor"))).1
    };
    let child = |x, y, w, h| GroupChild {
        x,
        y,
        obj: InlineObject::Shape {
            kind: ShapeKind::Line,
            w,
            h,
            fill: None,
            stroke: Some(Rgb(192, 0, 0)),
            stroke_width: 1.5,
            float: Default::default(),
            story: None,
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        },
    };
    let empty = build(Vec::new());
    let strokes = build(vec![child(10., 50., 280., 0.), child(150., 0., 0., 100.), child(20., 20., 0., 0.)]);
    assert_eq!(strokes - empty, 2);
}

#[test]
fn triple_paragraph_borders_have_three_equidistant_matching_strokes() {
    use skaf_docs_model::props::{Border, BorderStyle, Borders};
    let draw = |style| {
        let mut paragraph = Paragraph::with_text("Three rules", CharProps::default());
        paragraph.props.borders =
            Some(Borders { outer: [None, None, Some(Border { style, color: None, metrics: From::from((0.75, 1.)) }), None], ..Default::default() });
        pdf_paint(&untagged(&document_with_blocks(vec![para_block(paragraph)])))
    };
    let [single, double, triple] = [BorderStyle::Single, BorderStyle::Double, BorderStyle::Triple].map(draw);
    assert_eq!(double.paths, single.paths + 1);
    assert_eq!(triple.paths, single.paths + 2);
    let horizontal = |log: PaintLog| {
        let mut edges: Vec<_> = log.stroke.into_iter().filter(|(a, b, _)| (a.y - b.y).abs() < 0.001 && (a.x - b.x).abs() > 1.).collect();
        edges.sort_by(|left, right| left.0.y.total_cmp(&right.0.y));
        edges
    };
    let [(center, _, _)] = horizontal(single).try_into().unwrap();
    let [lower, middle, upper] = horizontal(triple).try_into().unwrap();
    assert!((middle.0.y - center.y).abs() < 0.01);
    for a in [lower, middle, upper] {
        assert!((a.0.x - middle.0.x).abs() < 0.001 && (a.1.x - middle.1.x).abs() < 0.001);
        assert!(a.2 > 0. && (a.2 - middle.2).abs() < 0.001);
    }
    for gap in [middle.0.y - lower.0.y, upper.0.y - middle.0.y] {
        assert!((gap - (middle.2 * 3.)).abs() < 0.01);
    }
}

#[test]
fn reference_field_ligatures_and_synthetic_bold_survive_text_extraction() {
    let regular = CharProps { font: Some("Source Sans 3".into()), ..Default::default() };
    let face = skaf_docs_fonts::FontDb::global().face("Source Sans 3", "Regular");
    let joined = "the first office";
    assert!(skaf_docs_fonts::shape(&face, joined, &[], |ch| ch).len() < joined.chars().count());
    for result in ["Section 3.01", joined] {
        let mut sentence = Paragraph::with_text("See  for details.", regular.clone());
        sentence.insert_object(4, field(r" REF _RefTarget \h ", result), &regular).unwrap();
        let document = document_with_blocks(vec![para_block(sentence)]);
        let text = export_text(&document, &PdfOptions::default());
        assert!(text.contains(&format!("See {result} for details.")));
        assert!(!text.contains('\u{fffc}'));
    }
    let bold = CharProps { font: Some("JetBrains Mono".into()), bold: Some(true), ..Default::default() };
    let label = document_with_blocks(vec![para_block(Paragraph::with_text("Mono bold", bold))]);
    assert_eq!(export_text(&label, &PdfOptions::default()), "Mono bold");
}

#[test]
fn both_turned_cell_orientations_retain_text_and_the_following_paragraph() {
    for direction in [skaf_docs_model::props::TextDirection::Down, skaf_docs_model::props::TextDirection::Up] {
        let mut table = Table::new(1, 2, 300.);
        let first = &mut table.rows[0].cells[0];
        first.props.text_direction = direction;
        first.blocks = vec![para_block(Paragraph::with_text("Vertical", CharProps::default()))];
        let doc = document_with_blocks(vec![Arc::new(Block::Grid(table)), para_block(Paragraph::with_text("Below", CharProps::default()))]);
        let extracted = export_text(&doc, &PdfOptions::default());
        assert!(extracted.contains("Vertical") && extracted.contains("Below"), "{direction:?}");
    }
}

struct PdfLink<'a> {
    object: hayro_syntax::object::Dict<'a>,
    target: String,
    rect: [f32; 4],
}

fn page_links<'a>(page: &hayro_syntax::page::Page<'a>) -> Vec<PdfLink<'a>> {
    use hayro_syntax::object::{Array, Dict, Name, String as Literal};
    page.raw()
        .get::<Array>(b"Annots")
        .into_iter()
        .flat_map(|array| {
            array
                .iter::<Dict>()
                .filter_map(|object| {
                    if object.get::<Name>(b"Subtype")?.as_ref() != b"Link" {
                        return None;
                    }
                    let target = object.get::<Literal>(b"Contents").map_or_else(String::new, |literal| pdf_text_string(literal.as_ref()));
                    let rect = object.get::<Array>(b"Rect")?.iter::<f32>().collect::<Vec<_>>().try_into().ok()?;
                    Some(PdfLink { object, target, rect })
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

impl<'a> PdfLink<'a> {
    fn uri(&self) -> Option<String> {
        use hayro_syntax::object::{Dict, String as Literal};
        let action = self.object.get::<Dict>(b"A")?;
        action.get::<Literal>(b"URI").map(|uri| pdf_text_string(uri.as_ref()))
    }

    fn tag(&self, root: &hayro_syntax::object::Dict<'a>) -> Option<hayro_syntax::object::Dict<'a>> {
        use hayro_syntax::object::{Array, Dict, Object};
        let key = i64::from(self.object.get::<i32>(b"StructParent")?);
        let tree = root.get::<Dict>(b"ParentTree")?.get::<Array>(b"Nums")?;
        let numbers: Vec<_> = tree.iter::<Object>().collect();
        numbers.as_chunks::<2>().0.iter().find_map(|entry| match entry {
            [Object::Number(index), Object::Dict(parent)] if index.as_i64() == key => Some(parent.clone()),
            _ => None,
        })
    }

    fn correct_children(&self, element: &hayro_syntax::object::Dict<'a>) {
        use hayro_syntax::object::{Array, Dict, Name, Object};
        assert_eq!(element.get::<Name>(b"S").unwrap().as_ref(), b"Link");
        let children = element.get::<Array>(b"K").unwrap();
        assert!(children.iter::<Object>().any(|entry| matches!(entry, Object::Number(_))));
        assert!(
            children.iter::<Dict>().any(|child| {
                child.get::<Name>(b"Type").is_some_and(|role| role.as_ref() == b"OBJR")
                    && child.get::<Dict>(b"Obj").and_then(|d| d.obj_id()) == self.object.obj_id()
            }),
            "the link owns its annotation object"
        );
    }
}

fn linked_block(label: &str, destination: &str) -> Arc<Block> {
    para_block(Paragraph::with_text(label, CharProps { link: Some(destination.into()), ..Default::default() }))
}

#[test]
fn turned_pdf_table_annotations_preserve_targets_orientations_and_tag_parents() {
    use hayro_syntax::object::{Array, Dict, Name};
    use skaf_docs_geom::Point;
    use skaf_docs_model::props::{HeightRule, TextDirection};
    let directions = [TextDirection::Horizontal, TextDirection::Up, TextDirection::Down];
    let mut table = Table::new(1, 3, 348.);
    table.rows[0].props.height = Some(128.);
    table.rows[0].props.height_rule = HeightRule::Exact;
    let root_uri = "https://example.invalid/main";
    let mut targets = vec![(root_uri.to_owned(), None, TextDirection::Horizontal)];
    let mut bookmark = Paragraph::with_text("Bookmarked passage", CharProps::default());
    for (column, direction) in directions.into_iter().enumerate() {
        let local = format!("Passage{column}");
        let hash = format!("#{local}");
        let uri = format!("https://example.invalid/cell{column}");
        bookmark.insert_object(0, InlineObject::BookmarkStart { name: local }, &CharProps::default()).unwrap();
        let cell = &mut table.rows[0].cells[column];
        cell.props.text_direction = direction;
        cell.blocks = vec![linked_block("Open the site", &uri), linked_block("Bookmark", &hash)];
        if direction == TextDirection::Down {
            cell.blocks.extend([linked_block("Missing", "#Missing"), linked_block("Local path", "file:///excluded")]);
        }
        targets.extend([(uri, Some(column), direction), (hash, Some(column), direction)]);
    }
    let doc = document_with_blocks(vec![linked_block("Navigation link", root_uri), Arc::new(Block::Grid(table)), para_block(bookmark)]);
    let options = PdfOptions::default();
    let measured = layout(&doc, &mut LayoutCache::default(), &options.layout_options());
    let [page] = measured.pages.as_slice() else { panic!("fixture should fit on one page") };
    for tagged in [false, true] {
        let payload = export_layout(&doc, &measured, &PdfOptions { tagged, ..options.clone() }).unwrap();
        let file = decoded_book(&payload);
        let xref = file.xref();
        let tree = xref.get::<Dict>(xref.root_id()).unwrap().get::<Dict>(b"StructTreeRoot");
        let actual = page_links(&file.pages()[0]);
        assert_eq!(tree.is_some(), tagged);
        assert_eq!(actual.len(), targets.len());
        for (target, column, direction) in &targets {
            let link = actual.iter().find(|record| record.target == *target).unwrap_or_else(|| panic!("missing {target}"));
            if target.starts_with('#') {
                let dest = link.object.get::<Array>(b"Dest").unwrap();
                let first = dest.raw_iter().next().unwrap().as_obj_ref().map(Into::into);
                assert_eq!(first, file.pages()[0].raw().obj_id());
            } else {
                assert_eq!(link.uri().as_deref(), Some(target.as_str()));
            }
            let [left, bottom, right, top] = link.rect;
            assert!(left >= 0. && bottom >= 0. && right <= page.w && top <= page.h);
            assert!(left < right && bottom < top);
            assert_eq!(top - bottom > right - left, direction.is_turned());
            if let Some(index) = column {
                let box_in_page = page
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Placed::Cell { rect, row: 0, cell, .. } if cell == index => Some(rect.expand(0.5)),
                        _ => None,
                    })
                    .unwrap();
                for point in [Point::new(left, page.h - top), Point::new(right, page.h - bottom)] {
                    assert!(box_in_page.contains(point), "{target} outside its own cell");
                }
            }
            if let Some(tree) = &tree {
                let tag = link.tag(tree).unwrap();
                link.correct_children(&tag);
                if column.is_some() {
                    let owner = tag.get::<Dict>(b"P").unwrap().get::<Dict>(b"P").unwrap();
                    assert_eq!(owner.get::<Name>(b"S").unwrap().as_ref(), b"TD");
                }
            } else {
                assert!(link.object.get::<i32>(b"StructParent").is_none());
            }
        }
    }
    let output = export_layout(&doc, &measured, &PdfOptions { links: false, ..options }).unwrap();
    assert!(page_links(&decoded_book(&output).pages()[0]).is_empty());
}

mod turned_cell_link_bounds {
    use super::*;
    use skaf_docs_layout::display::ItemDisplay;
    use skaf_docs_model::para::{Float, ShapeKind};
    use skaf_docs_model::props::{Borders, HeightRule, TextDirection};

    const NORTH: &str = "https://manual.example.invalid/north";
    const SOUTH: &str = "https://manual.example.invalid/south";

    fn linked_style(target: &str, scale: f32) -> CharProps {
        CharProps { link: Some(target.into()), scale: Some(scale), size: Some(12.), font: Some("Arial".into()), ..Default::default() }
    }

    fn trial_cell(text: Paragraph, direction: TextDirection, height: f32) -> Table {
        let mut table = Table::new(1, 1, 148.);
        table.props.cell_margins = Some([0.; 4]);
        table.props.borders = Some(Borders::default());
        let row = &mut table.rows[0];
        row.props.height = Some(height);
        row.props.height_rule = HeightRule::Exact;
        let cell = &mut row.cells[0];
        cell.props.text_direction = direction;
        cell.blocks = vec![para_block(text)];
        table
    }

    fn angled_document(text: Paragraph, diagonal: f32, mirror: bool) -> Document {
        let mut document = Document::new();
        let table = trial_cell(text, TextDirection::Up, 139.);
        let story = document.add_part(skaf_docs_model::PartKind::TextBox, vec![Arc::new(Block::Grid(table))]);
        let float = Float { rot: diagonal, flip_h: mirror, ..float_at(145., 208.) };
        let item = InlineObject::Shape {
            kind: ShapeKind::TextBox,
            w: 182.,
            h: 189.,
            fill: None,
            stroke: None,
            stroke_width: 0.,
            float,
            story: Some(story),
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        };
        document.body = vec![append_item(Paragraph::with_text("Box anchor", CharProps::default()), item)];
        document
    }

    fn simple_document(text: &str, direction: TextDirection, height: f32, scale: f32, rtl: bool) -> Document {
        let mut para = Paragraph::with_text(text, linked_style(NORTH, scale));
        para.props.bidi = Some(rtl);
        let table = trial_cell(para, direction, height);
        document_with_blocks(vec![Arc::new(Block::Grid(table))])
    }

    fn sole_link<'a>(pdf: &'a hayro_syntax::Pdf) -> PdfLink<'a> {
        let [annotation]: [PdfLink<'a>; 1] = page_links(&pdf.pages()[0]).try_into().unwrap_or_else(|_| panic!("one link annotation expected"));
        assert_eq!(annotation.uri().as_deref(), Some(NORTH));
        annotation
    }

    #[test]
    fn upright_cjk_run_reuses_one_link_annotation_across_all_characters() {
        let document = simple_document("東京駅", TextDirection::Down, 132., 100., false);
        for tagged in [false, true] {
            let pdf = decoded_book(&export(&document, &PdfOptions { tagged, ..Default::default() }).unwrap());
            let [x0, y0, x1, y1] = sole_link(&pdf).rect;
            assert!(y1 - y0 > 2. * (x1 - x0), "tagged={tagged}: {:?}", [x0, y0, x1, y1]);
        }
    }

    #[test]
    fn a_vertical_annotation_doubles_its_length_for_a_double_width_glyph() {
        let heights = [100., 200.].map(|scale| {
            let doc = simple_document("M", TextDirection::Up, 132., scale, false);
            let pdf = decoded_book(&untagged(&doc));
            let [_, bottom, _, top] = sole_link(&pdf).rect;
            top - bottom
        });
        assert!((2. * heights[0] - heights[1]).abs() < 0.05, "{heights:?}");
    }

    fn glyphs_in_container(draws: &[Draw], inspect: impl Fn(&Draw) -> bool) -> Option<&Draw> {
        let mut todo: Vec<_> = draws.iter().rev().collect();
        while let Some(draw) = todo.pop() {
            if inspect(draw) {
                return Some(draw);
            }
            match draw {
                Draw::Turned { items, .. } | Draw::Clip { items, .. } => todo.extend(items.iter().rev()),
                _ => {}
            }
        }
        None
    }

    #[test]
    fn vertical_rtl_links_include_the_wider_glyph_at_the_visual_end() {
        let book = simple_document("שיי", TextDirection::Up, 132., 100., true);
        let options = PdfOptions::default();
        let ready = layout(&book, &mut LayoutCache::new(), &options.layout_options());
        let page = &ready.pages[0];
        let display = ItemDisplay::new(&book, page);
        let painting: Vec<_> = page.items.iter().flat_map(|item| display.draws(item, &options.display_options())).collect();
        let Some(Draw::Glyphs { face, size, glyphs, .. }) = glyphs_in_container(&painting, |draw| matches!(draw, Draw::Glyphs { link: Some(_), .. }))
        else {
            panic!("expected a glyph run containing the table cell link");
        };
        let advance = |glyph| face.advance(glyph) as f32 * size / face.upem as f32;
        let &(first, furthest, _) = glyphs.first().unwrap();
        let &(last, closest, _) = glyphs.last().unwrap();
        assert!(furthest > closest && advance(first) > advance(last), "{glyphs:?}");
        let required = furthest - closest + advance(first);
        let pdf = decoded_book(&export_layout(&book, &ready, &options).unwrap());
        let [_, low, _, high] = sole_link(&pdf).rect;
        assert!((high - low - required).abs() < 0.05, "{} vs {required}", high - low);
    }

    #[test]
    fn precise_row_height_clips_vertical_links_to_the_visible_text() {
        let doc = simple_document("M", TextDirection::Up, 1.3, 100., false);
        let default = PdfOptions::default();
        let ready = layout(&doc, &mut LayoutCache::new(), &default.layout_options());
        let first = &ready.pages[0];
        let clip = first
            .items
            .iter()
            .find_map(|item| if let Placed::Cell { rect, clip: true, .. } = item { Some(rect.expand(0.05)) } else { None })
            .unwrap();
        for tagged in [true, false] {
            let options = PdfOptions { tagged, ..default.clone() };
            let pdf = decoded_book(&export_layout(&doc, &ready, &options).unwrap());
            let [left, low, right, high] = sole_link(&pdf).rect;
            assert!(left < right && low < high);
            for (x, y) in [(left, high), (right, low)] {
                assert!(clip.contains(skaf_docs_geom::Point::new(x, first.h - y)), "link outside clipping: tagged={tagged}");
            }
        }
    }

    #[test]
    fn rotated_table_link_is_nested_under_its_cell_paragraph_and_box_section() {
        let row = Paragraph::with_text("Read north", linked_style(NORTH, 100.));
        let document = angled_document(row, 34., false);
        let options = PdfOptions { tagged: true, ..Default::default() };
        let ready = layout(&document, &mut LayoutCache::new(), &options.layout_options());
        let page = &ready.pages[0];
        let display = ItemDisplay::new(&document, page);
        let works = page.items.iter().flat_map(|item| display.draws(item, &options.display_options())).any(
            |draw| matches!(draw, Draw::Rotated { items, .. } if glyphs_in_container(&items, |draw| matches!(draw, Draw::Turned { .. })).is_some()),
        );
        assert!(works);
        let pdf = decoded_book(&export_layout(&document, &ready, &options).unwrap());
        let annotation = sole_link(&pdf);
        let root = PdfTag::root(&pdf).unwrap().0;
        let element = annotation.tag(&root).unwrap();
        annotation.correct_children(&element);
        let mut node = PdfTag(element);
        for expected in ["P", "TD", "TR", "Table", "Sect"] {
            node = PdfTag(node.0.get::<PdfDict>(b"P").unwrap());
            assert_eq!(node.role(), expected);
        }
    }

    fn annotation_hit_test(link: &PdfLink<'_>, target: [f32; 2]) -> Option<bool> {
        let quad = link.object.get::<hayro_syntax::object::Array>(b"QuadPoints")?;
        let vertices: [f32; 8] = quad.iter::<f32>().collect::<Vec<_>>().try_into().expect("one hit quadrilateral");
        let vertices = vertices.as_chunks::<2>().0;
        let inside = vertices
            .iter()
            .zip(vertices.iter().cycle().skip(1))
            .all(|(a, b)| (b[0] - a[0]) * (target[1] - a[1]) - (b[1] - a[1]) * (target[0] - a[0]) > 0.);
        Some(inside)
    }

    #[test]
    fn neighboring_links_have_distinct_hit_quads_even_with_mirrored_diagonal_text() {
        let mut row = Paragraph::with_text("N", linked_style(NORTH, 100.));
        append(&mut row, "S", linked_style(SOUTH, 100.));
        let contains = |rect: [f32; 4], [x, y]: [f32; 2]| (rect[0]..rect[2]).contains(&x) && (rect[1]..rect[3]).contains(&y);
        for (angle, mirror) in [(0., false), (90., false), (45., false), (45., true)] {
            let document = angled_document(row.clone(), angle, mirror);
            for tagged in [false, true] {
                let pdf = decoded_book(&export(&document, &PdfOptions { tagged, ..Default::default() }).unwrap());
                let links = page_links(&pdf.pages()[0]);
                assert_eq!(links.len(), 2);
                let north = links.iter().find(|link| link.uri().as_deref() == Some(NORTH)).unwrap();
                let south = links.iter().find(|link| link.uri().as_deref() == Some(SOUTH)).unwrap();
                for (own, neighbor) in [(north, south), (south, north)] {
                    let [left, lower, right, upper] = own.rect;
                    let middle = [(left + right) / 2., (lower + upper) / 2.];
                    assert_eq!(contains(neighbor.rect, middle), angle == 45.);
                    if angle == 45. {
                        assert_eq!(annotation_hit_test(own, middle), Some(true));
                        assert_eq!(annotation_hit_test(neighbor, middle), Some(false));
                    } else {
                        assert_eq!(annotation_hit_test(own, middle), None);
                    }
                }
            }
        }
    }
}

use hayro_syntax::object::{Dict as PdfDict, Name as PdfName, Object as PdfObject, String as PdfString};

struct PdfTag<'a>(PdfDict<'a>);

impl<'a> PdfTag<'a> {
    fn catalog(pdf: &'a hayro_syntax::Pdf) -> Self {
        Self(pdf.xref().get::<PdfDict>(pdf.xref().root_id()).unwrap())
    }

    fn root(pdf: &'a hayro_syntax::Pdf) -> Option<Self> {
        Self::catalog(pdf).0.get::<PdfDict>(b"StructTreeRoot").map(Self)
    }

    fn role(&self) -> String {
        self.0.get::<PdfName>(b"S").map(|name| name.as_str().into()).unwrap_or_default()
    }

    fn alt(&self) -> Option<String> {
        self.0.get::<PdfString>(b"Alt").map(|string| pdf_text_string(string.as_ref()))
    }

    fn child_dicts(&self) -> Vec<PdfDict<'a>> {
        match self.0.get::<PdfObject>(b"K") {
            Some(PdfObject::Dict(child)) => vec![child],
            Some(PdfObject::Array(children)) => {
                children.iter::<PdfObject>().filter_map(|entry| if let PdfObject::Dict(child) = entry { Some(child) } else { None }).collect()
            }
            _ => Vec::new(),
        }
    }

    fn children(&self) -> Vec<Self> {
        self.child_dicts().into_iter().filter(|child| child.get::<PdfName>(b"S").is_some()).map(Self).collect()
    }

    fn every_node(self) -> Vec<Self> {
        let mut pending = vec![self];
        let mut visited = Vec::new();
        while let Some(node) = pending.pop() {
            pending.extend(node.children().into_iter().rev());
            visited.push(node);
        }
        visited
    }

    fn ids(&self) -> Vec<i64> {
        let mut todo: Vec<_> = self.0.get::<PdfObject>(b"K").into_iter().collect();
        let mut ids = Vec::new();
        while let Some(item) = todo.pop() {
            match item {
                PdfObject::Number(id) => ids.push(id.as_i64()),
                PdfObject::Array(children) => todo.extend(children.iter::<PdfObject>()),
                PdfObject::Dict(dict) => todo.extend(dict.get::<PdfObject>(b"MCID").or_else(|| dict.get::<PdfObject>(b"K"))),
                _ => {}
            }
        }
        ids
    }
}

fn tagged_bytes(document: &Document) -> Vec<u8> {
    export(document, &PdfOptions { compress: false, tagged: true, ..Default::default() }).unwrap()
}

fn figure_captions(pdf: &hayro_syntax::Pdf) -> Vec<String> {
    PdfTag::root(pdf).into_iter().flat_map(PdfTag::every_node).filter(|tag| tag.role() == "Figure").filter_map(|tag| tag.alt()).collect()
}

fn chart_case(alt: &str, item: skaf_docs_model::graphic::GraphicItem) -> Document {
    use skaf_docs_model::graphic::{Graphic, GraphicKind};
    let graphic = Graphic { kind: GraphicKind::Chart, items: vec![item], ..Default::default() };
    one_object(InlineObject::Graphic { w: 155., h: 92., alt: alt.into(), float: Default::default(), graphic: Arc::new(graphic) }, "Monthly data")
}

#[test]
fn only_tagged_charts_create_a_figure_in_the_structure_tree() {
    use skaf_docs_model::graphic::{GraphicItem, TextAlign};
    let chart = chart_case(
        "Shipments",
        GraphicItem::Text {
            rect: [0., 0., 140., 30.],
            text: "May".into(),
            size: 11.,
            color: skaf_docs_model::Rgb::BLACK,
            bold: false,
            align: TextAlign::Center,
            font: None,
            angle: 0.,
        },
    );
    let tags = tagged_bytes(&chart);
    assert_eq!(figure_captions(&decoded_book(&tags)), ["Shipments"]);
    assert!(extract_text_mode(&tags, TextExtractionMode::Tagged).concat().contains("May"));
    assert!(PdfTag::root(&decoded_book(&untagged(&chart))).is_none());
}

#[test]
fn chart_uses_a_chart_specific_alternate_description_when_empty() {
    use skaf_docs_model::graphic::{GraphicItem, PathSeg};
    let chart = chart_case(
        "",
        GraphicItem::Path {
            segs: vec![PathSeg::Move(7., 9.), PathSeg::Line(33., 60.)],
            fill: None,
            stroke: Some(skaf_docs_model::Rgb::BLACK),
            stroke_width: 2.,
        },
    );
    assert_eq!(figure_captions(&decoded_book(&tagged_bytes(&chart))), ["chart"]);
}

struct EmfFixture {
    drawing_units: i32,
    frame: i32,
    data: Vec<u8>,
    records: u32,
}

impl EmfFixture {
    const RED: i32 = 0xff;
    const NO_BRUSH: i32 = 0x8000_0005u32 as i32;
    const NO_PEN: i32 = 0x8000_0008u32 as i32;

    fn new() -> Self {
        Self { drawing_units: 160, frame: 4000, data: vec![0; 88], records: 1 }
    }

    fn words(fields: &[i32]) -> Vec<u8> {
        fields.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    fn binary_record(&mut self, kind: u32, payload: &[u8]) {
        self.records += 1;
        self.data.extend(kind.to_le_bytes());
        self.data.extend(u32::try_from(8 + payload.len()).unwrap().to_le_bytes());
        self.data.extend(payload);
    }

    fn record(&mut self, kind: u32, fields: &[i32]) -> &mut Self {
        self.binary_record(kind, &Self::words(fields));
        self
    }

    fn select(&mut self, handle: i32) -> &mut Self {
        self.record(37, &[handle])
    }

    fn brush(&mut self, style: i32) -> &mut Self {
        self.record(39, &[2, style, Self::RED, 1]).select(2)
    }

    fn pen(&mut self, style: i32, width: i32) -> &mut Self {
        self.record(38, &[3, style, width, 0, 0]).select(3)
    }

    fn rectangle(&mut self, bounds: [i32; 4]) -> &mut Self {
        self.record(43, &bounds)
    }

    fn horizontal_line(&mut self) -> &mut Self {
        let x = self.drawing_units;
        let y = x / 2;
        self.record(27, &[0, y]).record(54, &[x, y])
    }

    fn text(&mut self, value: &str) -> &mut Self {
        let mut font = Self::words(&[4, -23, 0, 0, 0, 400, 0, 0]);
        font.extend("Arial".encode_utf16().flat_map(u16::to_le_bytes));
        font.resize(96, 0);
        self.binary_record(82, &font);
        self.select(4).record(24, &[0]);

        let text: Vec<u16> = value.encode_utf16().collect();
        let mut payload =
            Self::words(&[0, 0, self.drawing_units, self.drawing_units, 1, 0, 0, 9, 55, i32::try_from(text.len()).unwrap(), 76, 0, 0, 0, 0, 0, 0]);
        payload.extend(text.into_iter().flat_map(u16::to_le_bytes));
        payload.resize(payload.len().next_multiple_of(4), 0);
        self.binary_record(84, &payload);
        self
    }

    fn finish(&mut self) -> Vec<u8> {
        self.record(14, &[0, 0, 20]);
        let length = i32::try_from(self.data.len()).unwrap();
        let device = self.drawing_units * 25_000 / self.frame;
        let header = Self::words(&[
            1,
            88,
            0,
            0,
            self.drawing_units,
            self.drawing_units,
            0,
            0,
            self.frame,
            self.frame,
            0x464d_4520,
            0x0001_0000,
            length,
            i32::try_from(self.records).unwrap(),
            5,
            0,
            0,
            0,
            device,
            device,
            250,
            250,
        ]);
        self.data[..header.len()].copy_from_slice(&header);
        std::mem::take(&mut self.data)
    }

    fn output(&mut self) -> Vec<u8> {
        uncompressed_picture(&picture_document(self.finish(), "emf", [0.; 4], "Diagram "))
    }

    fn operators(&mut self) -> String {
        String::from_utf8_lossy(&self.output()).into_owned()
    }
}

fn picture_document(data: Vec<u8>, extension: &str, crop: [f32; 4], prefix: &str) -> Document {
    let mut document = Document::new();
    let media = document.add_media(data, extension);
    let mut picture = image_item(media, (70., 70.), "Diagram");
    if let InlineObject::Image { crop: source_crop, .. } = &mut picture {
        *source_crop = crop;
    }
    let mut line = Paragraph::with_text(prefix, CharProps::default());
    line.insert_object(line.len(), picture, &CharProps::default()).unwrap();
    document.body = vec![para_block(line)];
    document
}

fn uncompressed_picture(document: &Document) -> Vec<u8> {
    export(document, &PdfOptions { compress: false, tagged: false, ..Default::default() }).unwrap()
}

fn right_side_emf() -> Vec<u8> {
    let mut drawing = EmfFixture::new();
    drawing.brush(0).select(EmfFixture::NO_PEN).rectangle([80, 0, 160, 160]).finish()
}

#[test]
fn metafile_rectangle_uses_vector_ink_and_no_image_placeholder() {
    let document = picture_document(right_side_emf(), "emf", [0.; 4], "");
    let bytes = uncompressed_picture(&document);
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("1 0 0 rg"));
    assert!(!raw.contains("0.8156"));
    assert_eq!(filled_paths(&bytes).len(), 1);
    assert!(pdf_drawn_images(&bytes).is_empty());
}

#[test]
fn bitmap_and_metafile_crop_scale_source_by_more_than_twenty() {
    use kurbo::Shape;

    let ratios = [("png", png as fn() -> Vec<u8>, false), ("emf", right_side_emf as fn() -> Vec<u8>, true)];
    for (extension, make_source, vector) in ratios {
        let size = |crop| {
            let bytes = untagged(&picture_document(make_source(), extension, crop, ""));
            if vector {
                filled_paths(&bytes).iter().map(|path| path.bounding_box().width()).fold(0.0, f64::max)
            } else {
                pdf_drawn_images(&bytes).iter().map(|(_, _, rect)| rect.width()).fold(0.0, f64::max)
            }
        };
        let full = size([0.; 4]);
        let narrow = size([0.41, 0., 0.56, 0.]);
        assert!(full > 0. && (narrow / full - 100. / 3.).abs() < 0.5, "{extension}: {full} to {narrow}");
    }
}

fn jpeg_fixture(width: u32, height: u32) -> Vec<u8> {
    skaf_docs_geom::picture::encode_format(&image::DynamicImage::ImageRgb8(image::RgbImage::new(width, height)), image::ImageFormat::Jpeg).unwrap()
}

fn progressive_jpeg_fixture(side: u16) -> Vec<u8> {
    let mut bytes = jpeg_fixture(8, 8);
    let scan = |marker| bytes.windows(2).position(|pair| pair == [0xff, marker]).unwrap();
    let frame = scan(0xc0);
    let first_scan = scan(0xda);
    bytes[frame + 1] = 0xc2;
    for dimension in [frame + 5, frame + 7] {
        bytes[dimension..dimension + 2].copy_from_slice(&side.to_be_bytes());
    }
    let components = usize::from(bytes[frame + 9]);
    for component in bytes[frame + 10..frame + 10 + components * 3].as_chunks_mut::<3>().0 {
        component[1] = 0x11;
    }
    let selectors = usize::from(bytes[first_scan + 4]);
    bytes[first_scan + 6 + 2 * selectors] = 0;
    bytes
}

#[test]
fn progressive_jpeg_requires_room_for_coefficients_and_pixels() {
    const SIDE: u16 = 7800;
    let side = u32::from(SIDE);
    assert!(skaf_docs_geom::decode_fits(side, side, skaf_docs_geom::MAX_DECODED_BYTES));
    let can_load = |bytes| load_image(&Arc::new(bytes), PicFx::default()).is_some();
    assert!(!can_load(progressive_jpeg_fixture(SIDE)));
    assert!(can_load(jpeg_fixture(64, 64)));
}

fn emf_picture(document: &mut Document, caption: &str, placement: skaf_docs_model::para::Float) -> InlineObject {
    let mut picture = image_item(document.add_media(right_side_emf(), "emf"), (62., 48.), caption);
    if let InlineObject::Image { float, .. } = &mut picture {
        *float = placement;
    }
    picture
}

fn append_item(mut paragraph: Paragraph, item: InlineObject) -> Arc<Block> {
    paragraph.insert_object(paragraph.len(), item, &CharProps::default()).unwrap();
    para_block(paragraph)
}

fn placed_picture(caption: &str, float: skaf_docs_model::para::Float) -> Vec<u8> {
    let mut document = Document::new();
    let picture = emf_picture(&mut document, caption, float);
    document.body = vec![append_item(Paragraph::with_text("Sample diagram", CharProps::default()), picture)];
    tagged_bytes(&document)
}

#[test]
fn inline_figure_uses_authored_alt_text_or_the_picture_fallback() {
    for (label, caption) in [("Cutaway of the valve", "Cutaway of the valve"), ("", "picture")] {
        assert_eq!(figure_captions(&decoded_book(&placed_picture(label, Default::default()))), [caption]);
    }
}

#[test]
fn decorative_pictures_draw_without_figure_tags_in_all_placements() {
    use skaf_docs_model::para::{AltText, Float};
    let floating = float_at(90., 186.);
    let placements = [
        ("inline", Float::default()),
        ("inline rotation", Float { rot: 26., ..Default::default() }),
        ("clipped rotation", Float { rot: 48., bare_turn: true, ..Default::default() }),
        ("floating", floating.clone()),
        ("rotated floating", Float { rot: 36., ..floating }),
    ];
    for (name, float) in placements {
        let caption = "Section of the fan";
        let described = placed_picture(caption, float.clone());
        assert_eq!(figure_captions(&decoded_book(&described)), [caption], "{name}");
        let bytes = placed_picture(caption, Float { alt: AltText { decorative: true, ..Default::default() }, ..float });
        let pdf = decoded_book(&bytes);
        assert!(PdfTag::root(&pdf).unwrap().every_node().iter().all(|tag| tag.role() != "Figure" && tag.alt().is_none()), "{name}");
        assert!(String::from_utf8_lossy(&bytes).contains("1 0 0 rg"), "{name}: decorative ink remains visible");
    }
}

#[test]
fn line_numbers_stay_in_marginal_artifact_text() {
    let lines = ["Seal the package.", "Place it on the cart."];
    let mut doc = Document::from_text(&lines.join("\n"));
    doc.last_section.line_numbers = Some(skaf_docs_model::section::LineNumbering { start: 38, ..Default::default() });
    let bytes = tagged_bytes(&doc);
    let decorative = extract_text_mode(&bytes, TextExtractionMode::Artifacts).concat();
    let story = extract_text_mode(&bytes, TextExtractionMode::Tagged).concat();
    for label in ["38", "39"] {
        assert!(decorative.contains(label), "{decorative:?}");
        assert!(!story.contains(label), "{story:?}");
    }
    for line in lines {
        assert!(story.contains(line), "{story:?}");
    }
    assert_eq!(PdfTag::root(&decoded_book(&bytes)).unwrap().every_node().into_iter().filter(|tag| tag.role() == "P").count(), lines.len());
}

#[test]
fn a_footnote_spanning_pages_keeps_the_continuation_notice_accessible() {
    use skaf_docs_model::para::NoteKind;
    use skaf_docs_model::{PartKind, Pos};
    const NOTICE: &str = "Notes continue overleaf";
    let mut document = Document::from_text(&"Main story\n".repeat(18));
    let note = "A separate entry records the date and source of each measurement. ".repeat(100);
    let id = document.add_part(PartKind::Footnote, vec![paragraph(&note)]);
    document
        .insert_object(&Pos::body(5, 9), InlineObject::NoteRef { kind: NoteKind::Footnote, id, custom: String::new() }, &CharProps::default())
        .unwrap();
    document.footnote_separators.continuation_notice = Some(vec![paragraph(NOTICE)]);
    let bytes = tagged_bytes(&document);
    let pages = extract_text_mode(&bytes, TextExtractionMode::Tagged);
    assert!(pages.len() > 1 && pages.iter().any(|page| page.contains(NOTICE)), "{pages:?}");
}

fn overlapping_object_fixture(boxed: bool) -> Document {
    use skaf_docs_model::para::{Anchor, Float, ShapeKind, Wrap};
    let shade = |title| {
        let mut text = Paragraph::with_text(title, CharProps::default());
        text.props.shading = Some(skaf_docs_model::Rgb(226, 230, 234));
        text
    };
    let anchored = Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 84., y: 5., ..Default::default() };
    let mut document = Document::new();
    let object = if boxed {
        let swatch = image_item(document.add_media(png(), "png"), (9., 6.), "Example color");
        let body = vec![append_item(Paragraph::with_text("Caption", CharProps::default()), swatch), paragraph("Measurements in centimeters")];
        let part = document.add_part(skaf_docs_model::PartKind::TextBox, body);
        InlineObject::Shape {
            kind: ShapeKind::TextBox,
            w: 134.,
            h: 66.,
            fill: None,
            stroke: None,
            stroke_width: 0.,
            float: anchored,
            story: Some(part),
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        }
    } else {
        emf_picture(&mut document, "Drawing of the item", anchored)
    };
    document.body = vec![append_item(shade("The reference."), object), para_block(shade("The next step."))];
    document
}

#[test]
fn floating_object_reads_after_its_anchor_even_when_its_ink_is_painted_later() {
    for (boxed, role) in [(false, "Div"), (true, "Sect")] {
        let pdf = decoded_book(&tagged_bytes(&overlapping_object_fixture(boxed)));
        let mut top = PdfTag::root(&pdf).unwrap().children();
        while let [outer] = top.as_slice()
            && outer.role() == "Document"
        {
            top = outer.children();
        }
        assert_eq!(top.iter().map(PdfTag::role).collect::<Vec<_>>(), ["P", role, "P"]);
        if boxed {
            assert_eq!(top[1].children().iter().map(PdfTag::role).collect::<Vec<_>>(), ["P", "Div", "P"]);
        }
        let first_object_mark = top[1].ids().into_iter().min().expect("floating object has marked content");
        let last_body_mark = top[2].ids().into_iter().max().expect("following paragraph has marked content");
        assert!(first_object_mark > last_body_mark, "{role}: object drawn over following paragraph");
    }
}

#[test]
fn clipped_table_cell_has_the_same_tags_and_figure_caption_as_a_fitting_cell() {
    fn render(clipped: bool) -> Vec<u8> {
        let mut document = Document::new();
        let image = emf_picture(&mut document, "A valve in cross section", Default::default());
        let mut table = Table::new(1, 1, 265.);
        let row = &mut table.rows[0];
        row.cells[0].blocks = vec![append_item(Paragraph::with_text("Valve assembly", CharProps::default()), image)];
        if clipped {
            row.props.height = Some(22.);
            row.props.height_rule = skaf_docs_model::props::HeightRule::Exact;
        }
        document.body = vec![Arc::new(Block::Grid(table)), paragraph("Table notes")];
        tagged_bytes(&document)
    }
    let [fitting, clipped] = [false, true].map(render);
    let [fit_tree, clip_tree] = [&fitting, &clipped].map(|data| decoded_book(data));
    assert_eq!(figure_captions(&clip_tree), ["A valve in cross section"]);
    let measures = |book: &hayro_syntax::Pdf| {
        let root = PdfTag::root(book).unwrap();
        let markers = root.ids().len();
        let paragraphs = root.every_node().into_iter().filter(|tag| tag.role() == "P").count();
        (markers, paragraphs)
    };
    assert_eq!(measures(&fit_tree), measures(&clip_tree));
    assert!(measures(&clip_tree).0 > 0);
}

#[test]
fn rotated_group_describes_only_the_child_figure_with_meaning() {
    use skaf_docs_model::para::{AltText, Float, GroupChild};
    let mut document = Document::new();
    let decoration = Float { alt: AltText { decorative: true, ..Default::default() }, ..Default::default() };
    let children = [(3., "Separator glyph", decoration), (86., "Choice of bearings", Float::default())]
        .into_iter()
        .map(|(x, alt, float)| GroupChild { x, y: 7., obj: emf_picture(&mut document, alt, float) })
        .collect();
    let group =
        InlineObject::Group { w: 170., h: 68., ch_w: 170., ch_h: 68., float: Float { rot: 31., ..Default::default() }, children, canvas: None };
    document.body = vec![append_item(Paragraph::with_text("Composite diagram", CharProps::default()), group)];
    let pdf = decoded_book(&tagged_bytes(&document));
    let alt: Vec<_> = PdfTag::root(&pdf).unwrap().every_node().into_iter().filter_map(|tag| tag.alt()).collect();
    assert_eq!(alt, ["Choice of bearings"]);
    assert_eq!(figure_captions(&pdf), alt);
}

fn same_box(observed: kurbo::Rect, expected: kurbo::Rect) -> bool {
    use kurbo::Rect;
    let coordinates = |rect: Rect| [rect.x0, rect.y0, rect.x1, rect.y1];
    coordinates(observed).into_iter().zip(coordinates(expected)).all(|(actual, expected)| (actual - expected).abs() < 0.5)
}

struct PlusBitmap {
    label: &'static str,
    size: [i32; 2],
    stride: i32,
    format: i32,
    compressed: bool,
    data: Vec<u8>,
}

impl PlusBitmap {
    fn encode(&self) -> Vec<u8> {
        fn write(data: &mut Vec<u8>, kind: u16, flags: u16, body: &[u8]) {
            data.extend(kind.to_le_bytes());
            data.extend(flags.to_le_bytes());
            data.extend(u32::try_from(12 + body.len().next_multiple_of(4)).unwrap().to_le_bytes());
            data.extend(u32::try_from(body.len()).unwrap().to_le_bytes());
            data.extend(body);
            data.resize(data.len().next_multiple_of(4), 0);
        }
        const VERSION: i32 = 0xdbc0_1002u32 as i32;
        let mut comment = b"EMF+".to_vec();
        write(&mut comment, 0x4001, 0, &EmfFixture::words(&[VERSION, 1, 96, 96]));
        let [width, height] = self.size;
        let mut bitmap = EmfFixture::words(&[VERSION, 1, width, height, self.stride, self.format, i32::from(self.compressed)]);
        bitmap.extend(&self.data);
        write(&mut comment, 0x4008, 0x0506, &bitmap);
        let mut draw = EmfFixture::words(&[-1, 2]);
        draw.extend([0., 0., width as f32, height as f32, 80., 0., 80., 160.].into_iter().flat_map(f32::to_le_bytes));
        write(&mut comment, 0x401a, 6, &draw);
        write(&mut comment, 0x4002, 0, &[]);
        let mut record = u32::try_from(comment.len()).unwrap().to_le_bytes().to_vec();
        record.extend(comment);
        let mut drawing = EmfFixture::new();
        drawing.binary_record(70, &record);
        drawing.finish()
    }

    fn assert_embedded(&self) {
        let document = picture_document(self.encode(), "emf", [0.; 4], "");
        let layout = layout(&document, &mut LayoutCache::new(), &LayoutOptions::default());
        let page = &layout.pages[0];
        let position = skaf_docs_layout::display::page_display(&document, page, &DisplayOptions::default())
            .into_iter()
            .find_map(|draw| match draw {
                Draw::Image { rect, .. } => Some(rect),
                _ => None,
            })
            .expect("fixture image on the page");
        let x_end = position.x + position.w;
        let y_end = page.h - position.y;
        let bounds = [position.x + position.w / 2., y_end - position.h, x_end, y_end].map(f64::from);
        let bytes = uncompressed_picture(&document);
        let dimensions = self.size.map(|n| u32::try_from(n).unwrap());
        assert!(pdf_images(&bytes).iter().any(|image| image.size == dimensions), "{}", self.label);
        let drawn = pdf_drawn_images(&bytes);
        assert!(
            drawn.iter().any(|(w, h, rect)| {
                [*w, *h] == dimensions
                    && [rect.x0, rect.y0, rect.x1, rect.y1].into_iter().zip(bounds).all(|(actual, expected)| (actual - expected).abs() < 0.5)
            }),
            "{}: drawn images {drawn:?}, expected bounds {bounds:?}",
            self.label
        );
        assert!(!String::from_utf8_lossy(&bytes).contains("0.8156"), "{}", self.label);
    }

    fn pixel_rows(label: &'static str, format: i32, pixels: &[u8], padding: bool) -> Self {
        let mut row = pixels.repeat(2);
        if padding {
            row.resize(8, 0);
        }
        Self { label, size: [2, 3], stride: 8, format, compressed: false, data: row.repeat(3) }
    }
}

#[test]
fn emf_plus_premultiplied_bgra_bitmap_has_vector_placement() {
    PlusBitmap::pixel_rows("premultiplied BGRA", 0x000e_200b, &[24, 48, 96, 128], false).assert_embedded();
}

#[test]
fn emf_plus_raw_rgb_and_encoded_bitmaps_keep_their_embedded_dimensions() {
    let raster = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(7, 4, image::Rgb([37, 110, 200])));
    let encoded = |format| skaf_docs_geom::picture::encode_format(&raster, format).unwrap();
    for bitmap in [
        PlusBitmap::pixel_rows("BGRA", 0x0026_200a, &[35, 89, 203, 167], false),
        PlusBitmap::pixel_rows("BGR with row padding", 0x0002_1808, &[35, 89, 203], true),
        PlusBitmap::pixel_rows("BGRX", 0x0002_2009, &[35, 89, 203, 0], false),
        PlusBitmap { label: "PNG", size: [7, 4], stride: 0, format: 0, compressed: true, data: encoded(image::ImageFormat::Png) },
        PlusBitmap { label: "JPEG", size: [7, 4], stride: 0, format: 0, compressed: true, data: encoded(image::ImageFormat::Jpeg) },
    ] {
        bitmap.assert_embedded();
    }
}

#[test]
fn zero_width_dotted_pen_uses_equal_quarter_point_dashes_and_gaps() {
    let pdf = EmfFixture::new().pen(2, 0).horizontal_line().operators();
    assert!(pdf.contains("[0.25 0.25]0 d"));
}

#[test]
fn emf_user_style_above_resolution_limit_discards_subpixel_dashes() {
    let mut drawing = EmfFixture { drawing_units: 1600, ..EmfFixture::new() };
    drawing.record(95, &[3, 0, 0, 0, 0, 0x0001_0207, 90, 0, 0, 0, 2, 1, 1]).select(3).horizontal_line();
    let pdf = drawing.operators();
    assert!(pdf.contains(" w "));
    assert!(!pdf.contains("]0 d"));
}

#[test]
fn emf_intersect_clip_rect_adds_one_clip_operation() {
    let count_clips = |use_clip| {
        let mut drawing = EmfFixture::new();
        drawing.brush(0);
        if use_clip {
            drawing.record(30, &[23, 13, 84, 125]);
        }
        let pdf = drawing.rectangle([0, 0, 160, 160]).operators();
        pdf.match_indices("\nW\nn").count() + pdf.match_indices("\nW*\nn").count()
    };
    let without_clip = count_clips(false);
    assert!(without_clip > 0);
    assert_eq!(count_clips(true), without_clip + 1);
}

#[test]
fn emf_hatching_emits_a_pdf_tiling_pattern() {
    let pdf = EmfFixture::new().brush(2).rectangle([12, 24, 149, 156]).operators();
    assert!(pdf.contains("/PatternType 1"));
}

fn outline_rectangle(drawing: &mut EmfFixture) -> &mut EmfFixture {
    drawing.pen(0, 5).select(EmfFixture::NO_BRUSH).rectangle([9, 12, 58, 83])
}

#[test]
fn emf_outline_preserves_round_line_caps_and_joins() {
    let pdf = outline_rectangle(&mut EmfFixture::new()).operators();
    for token in ["1 J", "1 j"] {
        assert!(pdf.contains(token), "missing {token}");
    }
}

#[test]
fn metafile_fills_after_outlined_shapes_clear_stroke_state() {
    let pdf = outline_rectangle(&mut EmfFixture::new()).brush(0).select(EmfFixture::NO_PEN).rectangle([81, 12, 147, 83]).operators();
    let (earlier, fill) = pdf.split_once("1 0 0 rg").expect("red rectangle fill");
    let remaining_operators = fill.split_once("endstream").expect("content stream terminator").0;
    assert!(earlier.contains("0 0 0 RG"));
    for unexpected in [" RG", "\nS\n"] {
        assert!(!remaining_operators.contains(unexpected), "{remaining_operators}");
    }
}

#[test]
fn default_cosmetic_emf_pen_width_is_a_quarter_point() {
    let pdf = EmfFixture::new().horizontal_line().operators();
    assert!(pdf.contains("0.25 w"));
}

#[test]
fn opaque_emf_text_uses_its_background_ink() {
    let pdf = EmfFixture::new().record(25, &[EmfFixture::RED]).text("Tile").operators();
    assert!(pdf.contains("1 0 0 rg"));
}

#[test]
fn emf_text_output_remains_searchable_in_pdf() {
    let bytes = EmfFixture::new().text("Cabinet25").output();
    let read_back = extract_text(&bytes).concat();
    assert!(read_back.contains("Cabinet25"), "{read_back:?}");
}

fn place_mark(line: &mut Paragraph, offset: usize, mark: &str) {
    line.insert_object(offset, InlineObject::BookmarkStart { name: mark.into() }, &CharProps::default()).unwrap();
}

#[test]
fn bookmark_index_uses_layout_location_exact_case_and_first_folded_name() {
    let first = "Packing instructions";
    let mut line = Paragraph::with_text(&format!("{first}\u{c}Receiving instructions"), CharProps::default());
    let after_break = first.len() + 1;
    for (name, position) in [("Receiving", after_break), ("Station", after_break), ("station", 0)] {
        place_mark(&mut line, position, name);
    }
    let document = document_with_blocks(vec![para_block(line)]);
    let ready = layout(&document, &mut LayoutCache::new(), &LayoutOptions::default());
    assert_eq!(ready.pages.len(), 2);
    let mapping = ready.pages.iter().enumerate().map(|(index, page)| (index, (index, Fit::of(page, None)))).collect();
    let options = PdfOptions::default();
    let omit = HashSet::new();
    let exporter = Exporter::new(&document, &ready, &options, &omit, mapping);
    let (page, left, top) = exporter.bookmark("Receiving").unwrap();
    assert_eq!(page, 1);
    assert!((left - 72.).abs() < 1. && top < 150., "destination at ({left}, {top})");
    assert_eq!(exporter.bookmark("receiving"), Some((page, left, top)));
    for (name, expected) in [("Station", Some(1)), ("station", Some(0)), ("STATION", Some(0)), ("missing", None)] {
        assert_eq!(exporter.bookmark(name).map(|bookmark| bookmark.0), expected, "{name}");
    }
    assert_eq!(exporter.bookmarks.get().unwrap().index_sizes(), (3, 2));
    assert!(parse_iso(" \n2031-02-03T04:05:06Z  ").is_some());
}

#[test]
fn invalid_uri_schemes_leave_the_printed_labels_without_link_actions() {
    let accepted = [("website", "https://reports.example.invalid/monthly"), ("email", "mailto:team@example.invalid")];
    let rejected = [
        ("script", "javascript:void(0)"),
        ("disk", "file:///private/report.pdf"),
        ("inline data", "data:text/html,Test"),
        ("server", r"\\sample-server\reports"),
    ];
    let mut paragraph = Paragraph::with_text("Contact options", CharProps::default());
    for (label, uri) in accepted.into_iter().chain(rejected) {
        append(&mut paragraph, &format!(" {label}"), CharProps { link: Some(uri.into()), ..Default::default() });
    }
    let document = document_with_blocks(vec![para_block(paragraph)]);
    let bytes = tagged_bytes(&document);
    let book = decoded_book(&bytes);
    let links = page_links(&book.pages()[0]);
    assert_eq!(links.len(), accepted.len());
    assert_eq!(links.iter().filter_map(PdfLink::uri).collect::<Vec<_>>(), accepted.map(|(_, address)| address));
    let printed = squash(&extract_text(&bytes).concat());
    assert_eq!(printed, "Contact options website email script disk inline data server");
    let raw = String::from_utf8_lossy(&bytes);
    for (_, unsafe_address) in rejected {
        assert!(!raw.contains(unsafe_address));
    }
}

fn page_destination(pdf: &hayro_syntax::Pdf, annotation_or_outline: &PdfDict<'_>) -> Option<usize> {
    let destination = annotation_or_outline.get::<hayro_syntax::object::Array>(b"Dest")?;
    let page_ref = destination.raw_iter().next()?.as_obj_ref().map(Into::into)?;
    pdf.pages().iter().position(|page| page.raw().obj_id() == Some(page_ref))
}

#[test]
fn ref_link_parsing_covers_switches_codes_unknown_targets_and_outer_links() {
    let cases = [
        (r"REF invoice \w \h \* MERGEFORMAT", None, false, Some(1)),
        (r#"ref "invoice"\H"#, None, false, Some(1)),
        (r"REF invoice", None, false, None),
        (r"REF invoice \hello", None, false, None),
        (r#"REF invoice \d "\h""#, None, false, None),
        (r"REF missing \h", None, false, None),
        (r"REF invoice \h", None, true, None),
        (r"REF invoice \h", Some("#manual"), false, Some(2)),
    ];
    for (instruction, enclosing, show_code, expected) in cases {
        let mut item = field(instruction, "Printed reference");
        if let InlineObject::Field { locked, code, .. } = &mut item {
            *locked = true;
            *code = show_code;
        }
        let mut anchor = Paragraph::new();
        anchor.insert_object(0, item, &CharProps { link: enclosing.map(String::from), ..Default::default() }).unwrap();
        let mut story = vec![para_block(anchor)];
        for name in ["invoice", "manual"] {
            let mut target = Paragraph::with_text(&format!("Open {name}"), CharProps::default());
            target.props.page_break_before = Some(true);
            place_mark(&mut target, 0, name);
            story.push(para_block(target));
        }
        let document = document_with_blocks(story.clone());
        let bytes = tagged_bytes(&document);
        assert_eq!(document.body, story);
        if !show_code {
            assert_eq!(squash(&extract_text(&bytes)[0]), "Printed reference");
        }
        let pdf = decoded_book(&bytes);
        let links = page_links(&pdf.pages()[0]);
        assert_eq!(
            links.iter().map(|link| page_destination(&pdf, &link.object)).collect::<Vec<_>>(),
            expected.map(Some).into_iter().collect::<Vec<_>>(),
            "{instruction:?}"
        );
    }
}

fn outline(pdf: &hayro_syntax::Pdf) -> Option<PdfDict<'_>> {
    PdfTag::catalog(pdf).0.get::<PdfDict>(b"Outlines")
}

fn outline_children<'a>(parent: &PdfDict<'a>) -> Vec<PdfDict<'a>> {
    std::iter::successors(parent.get::<PdfDict>(b"First"), |node| node.get::<PdfDict>(b"Next")).collect()
}

fn heading_one_tags(pdf: &hayro_syntax::Pdf) -> usize {
    PdfTag::root(pdf).into_iter().flat_map(PdfTag::every_node).filter(|tag| tag.role() == "H1").count()
}

fn pdf_heading(title: &str, style: &str) -> Paragraph {
    Paragraph::with_text(title, CharProps::default()).styled(style)
}

#[test]
fn heading_outline_uses_inherited_and_direct_numbering_without_empty_or_bullet_labels() {
    use skaf_docs_model::numbering::Level;
    let mut document = Document::new();
    let lists = Arc::make_mut(&mut document.numbering);
    let numbered =
        lists.try_add_levels(None, ["%1", "%1.%2"].map(|template| Level { text: template.into(), ..Default::default() }).to_vec()).unwrap();
    let unordered = lists.add_list(ListKind::Bullet);
    Arc::make_mut(&mut document.styles).get_mut("Heading2").unwrap().para.numbering = Some(NumRef::new(numbered, 1));
    let mut top = pdf_heading("Assembly", "Heading1");
    top.props.numbering = Some(NumRef::new(numbered, 0));
    let mut notes = pdf_heading("References", "Heading1");
    notes.props.numbering = Some(NumRef::new(unordered, 0));
    document.body =
        [top, pdf_heading("Tools", "Heading2"), pdf_heading("", "Heading2"), pdf_heading("Glossary", "Heading1"), notes].map(para_block).to_vec();
    let pdf = decoded_book(&tagged_bytes(&document));
    let label = |item: &PdfDict<'_>| pdf_text_string(item.get::<PdfString>(b"Title").unwrap().as_ref());
    let root = outline(&pdf).unwrap();
    let sections = outline_children(&root);
    assert_eq!(sections.iter().map(label).collect::<Vec<_>>(), ["1 Assembly", "Glossary", "References"]);
    assert_eq!(outline_children(&sections[0]).iter().map(label).collect::<Vec<_>>(), ["1.1 Tools"]);
}

#[test]
fn leading_page_break_markers_do_not_take_a_visible_heading_off_its_page() {
    const LABEL: &str = "Parts inventory";
    for (break_count, prefix) in
        [(1, None), (2, None), (1, Some(InlineObject::BookmarkStart { name: "prelude".into() })), (2, Some(InlineObject::CommentStart { id: 0 }))]
    {
        let breaks = "\u{c}".repeat(break_count);
        let mut target = pdf_heading(&format!("{breaks}{LABEL}"), "Heading1");
        place_mark(&mut target, breaks.len(), "parts");
        if let Some(object) = prefix {
            target.insert_object(0, object, &CharProps::default()).unwrap();
        }
        let doc = document_with_blocks(vec![paragraph("Front matter"), para_block(target)]);
        let location = extract_text(&tagged_bytes(&doc)).iter().position(|page| page.contains(LABEL)).unwrap();
        assert!(location > 0);
        for (pages, destination) in
            [(None, Some(location)), (Some(vec![location]), Some(0)), (Some(vec![location, 0]), Some(0)), (Some(vec![0]), None)]
        {
            let pdf = decoded_book(&export(&doc, &PdfOptions { pages, tagged: true, ..Default::default() }).unwrap());
            let parent = outline(&pdf);
            assert_eq!(heading_one_tags(&pdf), usize::from(destination.is_some()));
            if let Some(page_number) = destination {
                let tree = parent.unwrap();
                let [entry]: [PdfDict<'_>; 1] = outline_children(&tree).try_into().unwrap();
                assert_eq!(page_destination(&pdf, &entry), Some(page_number));
            } else {
                assert!(parent.is_none());
            }
        }
    }
}

#[test]
fn numbered_heading_after_a_column_break_has_one_structure_heading() {
    let mut document = Document::new();
    document.last_section.columns.count = 2;
    document.last_section.columns.space = 39.;
    let list = Arc::make_mut(&mut document.numbering).add_list(ListKind::Numbered);
    let mut heading = pdf_heading("\u{e}Right side", "Heading1");
    heading.props.numbering = Some(NumRef::new(list, 0));
    document.body = vec![paragraph("Left side"), para_block(heading)];
    assert_eq!(heading_one_tags(&decoded_book(&tagged_bytes(&document))), 1);
}

#[test]
fn visible_picture_or_field_before_a_page_break_keeps_the_heading_destination() {
    let mut seed = Document::from_text("Packing list");
    let picture = image_item(seed.add_media(png(), "png"), (19., 10.), "");
    let mut quoted = field("QUOTE Manifest", "Manifest");
    if let InlineObject::Field { locked, .. } = &mut quoted {
        *locked = true;
    }
    for visible in [picture, quoted] {
        let mut document = seed.clone();
        let mut heading = pdf_heading("\u{c}Item index", "Heading1");
        heading.insert_object(0, visible, &CharProps::default()).unwrap();
        place_mark(&mut heading, 0, "index");
        document.body.push(para_block(heading));
        let bytes = tagged_bytes(&document);
        assert!(extract_text(&bytes)[1].contains("Item index"));
        let book = decoded_book(&bytes);
        let outline = outline(&book).unwrap();
        assert_eq!(page_destination(&book, &outline_children(&outline)[0]), Some(0));
    }
}

fn comment_entry(doc: &mut Document, id: u32, author: &str, message: &str, parent: Option<u32>) {
    let part = doc.add_part(skaf_docs_model::PartKind::Comment, vec![paragraph(message)]);
    doc.comments.insert(id, skaf_docs_model::Comment { author: author.into(), part, parent, ..Default::default() });
}

fn rounded_page_sizes(data: &[u8]) -> Vec<(f64, f64)> {
    decoded_book(data)
        .pages()
        .iter()
        .map(|page| {
            let bounds = page.media_box();
            (bounds.width().round(), bounds.height().round())
        })
        .collect()
}

#[test]
fn print_comments_and_replies_next_to_the_story_on_the_same_paper_size() {
    use skaf_docs_model::Pos;
    let mut document = Document::from_text("Cover line.\nOpening the warehouse.\nSignature line.");
    comment_entry(&mut document, 0, "Jan Smith", "Check the schedule", None);
    comment_entry(&mut document, 1, "Ari Jones", "Schedule confirmed", Some(0));
    document.insert_object(&Pos::body(1, 13), InlineObject::CommentEnd { id: 0 }, &CharProps::default()).unwrap();
    document.insert_object(&Pos::body(1, 5), InlineObject::CommentStart { id: 0 }, &CharProps::default()).unwrap();
    let baseline = export(&document, &PdfOptions::default()).unwrap();
    let balloons = export(&document, &PdfOptions { include_markup: true, comments: true, ..Default::default() }).unwrap();
    let [clean_text, markup_text] = [&baseline, &balloons].map(|data| squash(&extract_text(data).concat()));
    assert!(clean_text.contains("Opening the warehouse"));
    assert!(markup_text.contains("Opening the warehouse"));
    for added in ["Jan Smith", "Check the schedule", "Ari Jones", "Schedule confirmed"] {
        assert!(!clean_text.contains(added));
        assert!(markup_text.contains(added));
    }
    assert_eq!(rounded_page_sizes(&balloons), rounded_page_sizes(&baseline));
    assert_eq!(rounded_page_sizes(&balloons), [(612., 792.)]);

    let mut linked_headings = sample();
    comment_entry(&mut linked_headings, 0, "Editor", "Applies to this heading", None);
    linked_headings.insert_object(&Pos::body(1, 3), InlineObject::CommentStart { id: 0 }, &CharProps::default()).unwrap();
    for tagged in [true, false] {
        let options = PdfOptions { tagged, comments: true, ..Default::default() };
        assert!(export_text(&linked_headings, &options).contains("Applies to this heading"));
    }
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn increasing_link_density_does_not_trigger_a_bookmark_rescan_per_link() {
    let make_book = |length| {
        let blocks = (0..length)
            .map(|row| {
                let mut line = Paragraph::new();
                place_mark(&mut line, 0, &format!("node-{row}"));
                for offset in 0..8 {
                    let target = (row * 13 + offset * 7) % length;
                    append(&mut line, &format!(" Entry {offset}"), CharProps { link: Some(format!("#node-{target}")), ..Default::default() });
                }
                para_block(line)
            })
            .collect();
        document_with_blocks(blocks)
    };
    let [small, large] = [90, 360].map(make_book);
    let save = |book| assert!(!untagged(book).is_empty());
    let (small_time, large_time, ratio) = cost_ratio(2, || save(&small), || save(&large));
    assert!(ratio < 9., "4x entries took {ratio:.1}x ({small_time:.3}s vs. {large_time:.3}s)");
}

fn caps_style_id(document: &mut Document) -> &'static str {
    const ID: &str = "CapitalizedParagraph";
    Arc::make_mut(&mut document.styles).upsert(skaf_docs_model::Style {
        id: ID.into(),
        name: "Capitalized paragraph".into(),
        kind: skaf_docs_model::StyleKind::Paragraph,
        chr: CharProps { caps: Some(true), ..Default::default() },
        ..Default::default()
    });
    ID
}

#[test]
fn capital_glyphs_extract_with_displayed_case_without_altering_later_mixed_case() {
    let mut document = Document::new();
    let caps_style = caps_style_id(&mut document);
    let normal = CharProps::default();
    let caps = CharProps { caps: Some(true), ..Default::default() };
    let small_caps = CharProps { small_caps: Some(true), ..Default::default() };
    let paragraphs = [
        pdf_heading("Collection covers June.", caps_style),
        Paragraph::with_text("Direct capital treatment.", caps.clone()),
        Paragraph::with_text("Collection covers June.", normal.clone()),
        Paragraph::with_text("Small caps annotation.", small_caps),
        Paragraph::with_text("Fußweg", caps),
        Paragraph::with_text("Mixed again: Fußweg, June.", normal),
    ];
    document.body = paragraphs.into_iter().map(para_block).collect();
    let read = export_text(&document, &PdfOptions::default());
    for expected in [
        "COLLECTION COVERS JUNE.",
        "DIRECT CAPITAL TREATMENT.",
        "Collection covers June.",
        "SMALL CAPS ANNOTATION.",
        "FUSSWEG",
        "Mixed again: Fußweg, June.",
    ] {
        assert!(read.contains(expected), "missing {expected:?}: {read}");
    }
}

#[test]
fn a_capitalized_numbered_list_extracts_its_letter_label_as_drawn() {
    let mut document = Document::new();
    let style = caps_style_id(&mut document);
    let mut item = pdf_heading("Kit", style);
    let list = Arc::make_mut(&mut document.numbering).add_list(ListKind::Numbered);
    item.props.numbering = Some(NumRef::new(list, 1));
    document.body = vec![para_block(item), paragraph("Plain Alphabet.")];
    let text = export_text(&document, &PdfOptions::default());
    assert!(text.contains("A."));
    assert!(!text.contains("a."));
    assert!(text.contains("Plain Alphabet."));
}

const RTL_CASES: [(&str, bool); 5] =
    [("בוקר טוב", true), ("صباح الخير", true), ("חשבונית 204 – Final Invoice", true), ("Check register", false), ("السلام مَرْحَبًا שָׁלוֹם", true)];

fn directional_paragraph(content: &str, is_right_to_left: bool) -> Paragraph {
    let mut paragraph = Paragraph::with_text(content, CharProps::default());
    paragraph.props.bidi = Some(is_right_to_left);
    paragraph
}

fn rtl_sample() -> Document {
    let story = RTL_CASES.into_iter().map(|(text, direction)| para_block(directional_paragraph(text, direction))).collect();
    let book = document_with_blocks(story);
    assert!(book.body.iter().zip(RTL_CASES).all(|(block, (_, dir))| { matches!(block.as_ref(), Block::Text(para) if para.props.bidi == Some(dir)) }));
    book
}

/// Match the property stream to the interpreter's marked-content callbacks in drawing order.
fn actual_texts(page: &hayro_syntax::page::Page<'_>) -> Vec<Option<String>> {
    use hayro_syntax::content::ops::TypedInstruction as Op;
    let mut properties = Vec::new();
    let mut stream = page.typed_operations();
    while let Some(instruction) = stream.next() {
        let attributes = match instruction {
            Op::BeginMarkedContent(_) => None,
            Op::BeginMarkedContentWithProperties(record) => match record.1 {
                PdfObject::Dict(dict) => Some(dict),
                _ => None,
            },
            _ => continue,
        };
        properties.push(attributes.and_then(|dict| dict.get::<PdfString>(b"ActualText")).map(|text| pdf_text_string(text.as_ref())));
    }
    properties
}

fn pdf_text_string(bytes: &[u8]) -> String {
    match bytes {
        [0xfe, 0xff, utf16 @ ..] => char::decode_utf16(utf16.as_chunks::<2>().0.iter().copied().map(u16::from_be_bytes))
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
        [0xef, 0xbb, 0xbf, utf8 @ ..] => String::from_utf8_lossy(utf8).into_owned(),
        legacy => legacy.iter().copied().map(char::from).collect(),
    }
}

struct StreamGlyph {
    text: Option<String>,
    baseline: f64,
    x_extent: Option<(f64, f64)>,
}

fn stream_glyphs(bytes: &[u8]) -> Vec<StreamGlyph> {
    let mut glyphs = Vec::new();
    capture_pages(bytes, Capture::Glyphs(&mut glyphs));
    glyphs
}

#[test]
fn pdf_reader_uses_actual_text_when_distinct_characters_share_a_glyph() {
    let source = "‹›";
    let chars = source.char_indices();
    let reused = chars
        .map(|(start, codepoint)| KrillaGlyph::new(GlyphId::new(32), 0.68, 0., 0., 0., start..start + codepoint.len_utf8(), None))
        .collect::<Vec<_>>();
    let mut document = krilla::Document::new();
    {
        let settings = PageSettings::new(Size::from_wh(170., 125.).unwrap());
        let mut page = document.start_page_with(settings);
        let mut surface = page.surface();
        let face = Font::new(skaf_docs_fonts::bundled()[0].to_vec().into(), 0).unwrap();
        surface.draw_glyphs(Point::from_xy(14., 52.), &reused, face, source, 15., false);
        surface.finish();
        page.finish();
    }
    let bytes = document.finish().unwrap();
    let book = decoded_book(&bytes);
    assert!(actual_texts(&book.pages()[0]).iter().any(|value| value.as_deref() == Some("›")));
    let seen: Vec<_> = stream_glyphs(&bytes).into_iter().map(|glyph| glyph.text).collect();
    assert_eq!(seen, [Some("‹".into()), Some("›".into())]);
}

#[derive(Default)]
struct VisualWord {
    emitted: Vec<String>,
    pending: Vec<String>,
    baseline: Option<f64>,
    left_edge: Option<f64>,
}

impl VisualWord {
    fn finish(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let rtl = self.pending.iter().flat_map(|part| part.chars()).any(skaf_docs_fonts::is_rtl);
        let text = if rtl { self.pending.drain(..).rev().collect() } else { self.pending.drain(..).collect() };
        self.emitted.push(text);
    }

    fn add(&mut self, glyph: StreamGlyph) {
        let is_mark = glyph
            .text
            .as_deref()
            .is_some_and(|text| text.chars().all(|c| matches!(c, '\u{0591}'..='\u{05c7}' | '\u{064b}'..='\u{065f}' | '\u{0670}')));
        let new_line = self.baseline.is_some_and(|previous| (glyph.baseline - previous).abs() > 6.);
        if new_line {
            self.finish();
        }
        if !is_mark {
            self.baseline = Some(glyph.baseline);
            if let Some((left, right)) = glyph.x_extent {
                if self.left_edge.is_some_and(|previous_left| right < previous_left) {
                    self.finish();
                }
                self.left_edge = Some(left);
            }
        }
        if let Some(text) = glyph.text {
            if text.chars().all(char::is_whitespace) {
                self.finish();
            } else {
                self.pending.push(text);
            }
        }
    }
}

fn viewer_words(bytes: &[u8]) -> Vec<String> {
    let mut output = VisualWord::default();
    for glyph in stream_glyphs(bytes) {
        output.add(glyph);
    }
    output.finish();
    output.emitted
}

#[test]
fn text_geometry_in_pdf_keeps_words_in_their_original_script_order() {
    let sample = rtl_sample();
    let obtained = viewer_words(&untagged(&sample));
    for word in ["בוקר", "טוב", "صباح", "الخير", "חשבונית", "204", "Final", "Invoice", "Check", "register", "السلام", "مَرْحَبًا", "שָׁלוֹם"]
    {
        assert!(obtained.iter().any(|actual| actual == word), "expected {word:?} in {obtained:?}");
    }
}

#[test]
fn bidi_glyphs_keep_their_screen_outline_geometry_on_the_pdf_page() {
    use kurbo::{Affine, Shape};
    let document = rtl_sample();
    // The font inventory can change between layouts. Compare the screen
    // display list of this export with its independently decoded PDF.
    let (pdf, ready) = export_and_layout(&document, &PdfOptions { tagged: false, ..Default::default() }).unwrap();
    let mut rendered = Vec::new();
    capture_pages(&pdf, Capture::Outlines(&mut rendered));
    rendered.sort_unstable();

    let page = &ready.pages[0];
    let model_to_pdf = Affine::translate((0., f64::from(page.h))) * Affine::FLIP_Y;
    let mut expected = Vec::new();
    for drawing in skaf_docs_layout::display::page_display(&document, page, &DisplayOptions::default()) {
        if let Draw::Glyphs { face, size, glyphs, .. } = drawing {
            let resize = Affine::scale(f64::from(size) / face.upem.max(1.));
            for (id, x, y) in glyphs {
                let outline = skaf_docs_fonts::FontDb::global().outline(&face, id);
                if !outline.elements().is_empty() {
                    let transform = model_to_pdf * Affine::translate((f64::from(x), f64::from(y))) * resize;
                    let bounds = transform.transform_rect_bbox(outline.bounding_box());
                    expected.push([bounds.x0, bounds.y0, bounds.x1, bounds.y1].map(|coord| (coord * 10.).round() as i64));
                }
            }
        }
    }
    expected.sort_unstable();
    assert!(!expected.is_empty());
    assert_eq!(rendered.len(), expected.len());
    for (actual, reference) in rendered.into_iter().zip(expected) {
        assert!(actual.into_iter().zip(reference).all(|(a, b)| a.abs_diff(b) <= 2), "{actual:?} vs. {reference:?}");
    }
}

#[test]
fn separately_styled_latin_run_keeps_its_glyph_order_inside_hebrew() {
    let mut paragraph = directional_paragraph("בוקר ", true);
    append(&mut paragraph, "Blue sky", CharProps { bold: Some(true), ..Default::default() });
    append(&mut paragraph, " טוב", CharProps::default());
    let document = document_with_blocks(vec![para_block(paragraph)]);
    let words = viewer_words(&untagged(&document));
    for expected in ["בוקר", "Blue", "sky", "טוב"] {
        assert!(words.iter().any(|actual| actual == expected), "{words:?}");
    }
}

#[test]
fn coincident_x_positions_are_monotone_unless_a_later_glyph_tracks_back() {
    let sample = glyph_positions(&[2., 6., 6., 12., 10.]);
    for range in [0..0, 0..4] {
        assert!(left_to_right(&sample[range]));
    }
    assert!(!left_to_right(&sample));
}

fn glyph_positions(x: &[f32]) -> Vec<(u32, f32, f32)> {
    x.iter().enumerate().map(|(i, &x)| (i as u32 + 1, x, 14.0)).collect()
}

#[test]
fn coincident_clusters_reverse_only_in_right_to_left_text() {
    for (source, centers, expected) in [("نور", &[21.0, 9.0, 9.0][..], &[2usize, 1, 0][..]), ("AF", &[5.0, 5.0][..], &[0usize, 1][..])] {
        let by_char = source.char_indices().map(|(offset, scalar)| offset..offset + scalar.len_utf8()).collect::<Vec<_>>();
        assert_eq!(visual_order(source, &glyph_positions(centers), &by_char, &by_char), expected);
    }
}

#[test]
fn an_unmapped_ligature_stays_together_while_hebrew_marks_can_split() {
    let source = "תַلالאמ";
    let positions = glyph_positions(&[30.5, 32.5, 22.0, 18.0, 9.0, 2.0]);
    let original = [0..4, 0..4, 4..8, 4..8, 8..12, 12..14];
    let codepoints = HashMap::from([(1, 'ַ'), (2, 'ת'), (6, 'מ')]);
    assert!(!left_to_right(&positions));
    let (_, resolved) = split_clusters(source, &positions, &original, &codepoints);
    assert_eq!(resolved, [2..4, 0..2, 4..8, 4..8, 8..12, 12..14]);
    let in_pdf = visual_order(source, &positions, &original, &resolved);
    assert_eq!(in_pdf, [5, 4, 2, 3, 0, 1]);
}

#[test]
fn a_thai_vowel_does_not_split_the_preceding_devanagari_cluster() {
    let source = "पि ก้ำ";
    let glyphs = glyph_positions(&[6.0, 1.0, 17.0, 18.0, 18.0, 21.0]);
    let codepoints = HashMap::from([(1, 'ि'), (2, 'प'), (3, 'ก'), (4, 'ํ'), (5, '้'), (6, 'า')]);
    let covers = [0..6, 0..6, 7..16, 7..16, 7..16, 7..16];
    let (text, ranges) = split_clusters(source, &glyphs, &covers, &codepoints);
    let substrings = ranges.into_iter().map(|span| &text[span]).collect::<Vec<_>>();
    assert_eq!(substrings, ["पि", "पि", "ก", "ํ", "้", "า"]);
    assert_eq!(text.as_ref(), "पि ก้ํา");
}

#[test]
fn precomposed_vowels_keep_their_own_scalar_in_the_pdf() {
    let input = "ดำ";
    let glyphs = glyph_positions(&[1.0, 10.0]);
    let map = HashMap::from([(1, 'ด'), (2, 'ำ')]);
    let (text, ranges, substitutions) = split_clusters_with_actual(input, &glyphs, &[0..6, 0..6], &map, true);
    assert_eq!(text.as_ref(), input);
    assert!(substitutions.is_empty());
    assert_eq!(ranges, [0..3, 3..6]);
}

#[test]
fn thai_and_lao_separate_nasal_marks_preserve_original_text() {
    for (source, output, expected, bytes, actual) in [("กำ", "กํา", &['ก', 'ํ', 'า'][..], 3..9, "ำ"), ("ກ້ຳ", "ກ້ໍາ", &['ກ', 'ໍ', '້', 'າ'][..], 6..12, "ຳ")]
    {
        let positions = glyph_positions(&[2.0, 5.0, 5.0, 10.0][..expected.len()]);
        let ranges = vec![0..source.len(); expected.len()];
        let map = expected.iter().copied().enumerate().map(|(i, ch)| (i as u32 + 1, ch)).collect::<HashMap<_, _>>();
        let (text, resolved, replacement) = split_clusters_with_actual(source, &positions, &ranges, &map, true);
        let mapped = resolved.into_iter().map(|span| text[span].chars().next().unwrap()).collect::<Vec<_>>();
        assert_eq!(text.as_ref(), output);
        assert_eq!(mapped, expected);
        assert_eq!(replacement, [(bytes, actual)]);
    }
}

#[test]
fn a_thai_font_with_a_different_mark_order_keeps_the_unsplit_mark_range() {
    let input = "ก้ำ";
    let glyphs = glyph_positions(&[0.0, 7.0, 8.0, 9.0]);
    let cmap = HashMap::from([(1, 'ก'), (2, '้'), (3, 'ํ'), (4, 'า')]);
    let (text, resolved) = split_clusters(input, &glyphs, &[0..9, 0..9, 0..9, 0..9], &cmap);
    assert_eq!(text.as_ref(), input);
    assert_eq!(resolved, [0..3, 3..9, 3..9, 3..9]);
}

#[derive(Debug)]
struct PdfRaster {
    size: [u32; 2],
    filters: Vec<String>,
    rgb: Vec<u8>,
}

impl PdfRaster {
    fn pixels(&self) -> impl Iterator<Item = &[u8; 3]> {
        let [width, height] = self.size;
        let (pixels, spare) = self.rgb.as_chunks::<3>();
        assert!(spare.is_empty());
        assert_eq!(pixels.len(), width as usize * height as usize);
        pixels.iter()
    }
}

fn pdf_images(bytes: &[u8]) -> Vec<PdfRaster> {
    let book = decoded_book(bytes);
    book.objects()
        .into_iter()
        .filter_map(|entry| {
            let PdfObject::Stream(stream) = entry else { return None };
            let dict = stream.dict();
            if dict.get::<PdfName>(b"Subtype")?.as_ref() != b"Image" || dict.contains_key(b"SMaskInData") {
                return None;
            }
            let to_string = |name: PdfName<'_>| name.as_str().into();
            let filters = dict
                .get::<PdfName>(b"Filter")
                .map(|name| vec![to_string(name)])
                .or_else(|| dict.get::<hayro_syntax::object::Array>(b"Filter").map(|names| names.iter::<PdfName>().map(to_string).collect()))
                .unwrap_or_default();
            Some(PdfRaster {
                size: [b"Width", b"Height".as_slice()].map(|key| dict.get::<f32>(key).unwrap_or_default() as u32),
                filters,
                rgb: stream.decoded().map(|data| data.to_vec()).unwrap_or_default(),
            })
        })
        .collect()
}

fn pdf_drawn_images(bytes: &[u8]) -> Vec<(u32, u32, kurbo::Rect)> {
    let mut observations = Vec::new();
    capture_pages(bytes, Capture::Images(&mut observations));
    observations
}

fn raster_pictures(data: &[u8], extension: &str, effects: &[PicFx]) -> Vec<u8> {
    let mut document = Document::new();
    let source = document.add_media(data.to_vec(), extension);
    let mut line = Paragraph::new();
    for fx in effects {
        let mut item = image_item(source.clone(), (39., 42.), "Raster patch");
        if let InlineObject::Image { fx: filter, .. } = &mut item {
            *filter = *fx;
        }
        line.insert_object(line.len(), item, &CharProps::default()).unwrap();
    }
    document.body = vec![para_block(line)];
    export(&document, &PdfOptions::default()).unwrap()
}

#[test]
fn corrected_pdf_raster_pixels_match_the_word_luminance_adjustment() {
    let source = image::RgbImage::from_fn(19, 13, |x, _| image::Rgb([100, if x < 10 { 0 } else { 100 }, 255]));
    let png = skaf_docs_geom::picture::encode_png(&image::DynamicImage::ImageRgb8(source)).unwrap();
    let adjustment = PicFx::new(80_000, -80_000, 0);
    let reused = raster_pictures(&png, "png", &[adjustment, adjustment]);
    let [raster]: [PdfRaster; 1] = pdf_images(&reused).try_into().unwrap();
    assert_eq!(raster.size, [19, 13]);
    assert_eq!(raster.filters, ["FlateDecode"]);
    for (index, pixel) in raster.pixels().enumerate() {
        let green = if index % 19 < 10 { 224 } else { 244 };
        let expected = [244, green, 255];
        assert!(pixel.iter().zip(expected).all(|(actual, want)| actual.abs_diff(want) <= 1), "sample {index}: {pixel:?}");
    }
    let unique = raster_pictures(&png, "png", &[adjustment, PicFx::default()]);
    assert_eq!(pdf_images(&unique).len(), 2);
}

#[test]
fn jpeg_uses_dct_for_unmodified_pixels_and_flate_for_color_corrections() {
    let image = image::RgbImage::from_pixel(17, 12, image::Rgb([100; 3]));
    let jpeg = skaf_docs_geom::picture::encode_format(&image::DynamicImage::ImageRgb8(image), image::ImageFormat::Jpeg).unwrap();
    let single = |effect| raster_pictures(&jpeg, "jpeg", &[effect]);
    let original = single(PicFx::default());
    let translucent = single(PicFx::new(0, 0, 60_000));
    for pdf in [&original, &translucent] {
        let [raster]: [PdfRaster; 1] = pdf_images(pdf).try_into().unwrap();
        assert_eq!(raster.filters, ["DCTDecode"]);
    }
    let alphas = |bytes: &[u8]| {
        decoded_book(bytes)
            .objects()
            .into_iter()
            .filter_map(|entry| match entry {
                PdfObject::Dict(state) => state.get::<f32>(b"ca"),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(alphas(&original).iter().all(|&alpha| alpha >= 0.99));
    assert!(alphas(&translucent).iter().any(|&alpha| (alpha - 0.4).abs() < 0.01));

    let [corrected]: [PdfRaster; 1] = pdf_images(&single(PicFx::new(80_000, -80_000, 0))).try_into().unwrap();
    assert_eq!(corrected.filters, ["FlateDecode"]);
    assert!(corrected.pixels().flatten().all(|channel| channel.abs_diff(244) <= 3));
    let unusual = PicFx { bright: i32::MAX, contrast: i32::MIN, transparency: -7 };
    assert_eq!(pdf_images(&single(unusual)).len(), 1);
}

fn ihdr_only_png(width: u32, height: u32) -> Vec<u8> {
    let mut data = png();
    assert_eq!(&data[12..16], b"IHDR");
    data[16..20].copy_from_slice(&width.to_be_bytes());
    data[20..24].copy_from_slice(&height.to_be_bytes());
    let mut crc = flate2::Crc::new();
    crc.update(&data[12..29]);
    data[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    data
}

#[test]
fn oversized_png_is_excluded_before_decoding_with_or_without_a_color_adjustment() {
    let size = (18_950, 21_011);
    let bytes = ihdr_only_png(size.0, size.1);
    let info = skaf_docs_geom::picture::probe(&bytes).unwrap();
    assert_eq!(skaf_docs_geom::picture::dimensions(&bytes).unwrap(), size);
    assert!(!info.fits(skaf_docs_geom::MAX_DECODED_BYTES));
    let data = Arc::new(bytes);
    for effect in [PicFx::default(), PicFx::new(80_000, -80_000, 0)] {
        assert!(load_image(&data, effect).is_none());
        let exported = raster_pictures(&data, "png", &[effect]);
        assert!(pdf_images(&exported).is_empty());
        assert_eq!(decoded_book(&exported).pages().len(), 1);
    }
}

#[test]
fn both_export_paths_reject_out_of_bounds_pages_before_indexing() {
    let source = Document::from_text("Page selection limits");
    let pages = layout(&source, &mut LayoutCache::new(), &LayoutOptions::default());
    for index in [pages.pages.len(), usize::MAX - 1, usize::MAX] {
        let selection = PdfOptions { pages: Some(vec![index]), ..PdfOptions::default() };
        for result in [export_layout(&source, &pages, &selection), export(&source, &selection)] {
            assert_eq!(result.unwrap_err(), PdfError::BadPage(index.saturating_add(1)));
        }
    }
}

#[test]
fn metadata_uses_export_overrides_and_only_valid_language_in_both_locations() {
    let mut document = Document::from_text("The upper gallery");
    document.core.created = "2031-02-03T04:05:06Z".into();
    document.core.title = "Internal title".into();
    document.core.creator = "Internal author".into();
    document.core.description = "Gallery labels".into();
    document.core.keywords = "green; amber, red;;".into();
    let options =
        PdfOptions { title: Some("Gallery inventory".into()), author: Some("S. Singh".into()), compress: false, tagged: false, ..Default::default() };
    for (source, expected) in [(Some("pt-BR"), Some("pt-BR")), (Some("fi"), Some("fi")), (Some(""), None), (Some("中文"), None), (None, None)] {
        Arc::make_mut(&mut document.styles).default_chr.lang = source.map(String::from);
        let bytes = export(&document, &options).unwrap();
        let book = decoded_book(&bytes);
        let catalog = PdfTag::catalog(&book);
        let stored = catalog.0.get::<PdfString>(b"Lang").map(|value| pdf_text_string(value.as_ref()));
        assert_eq!(stored.as_deref(), expected);
        let raw = String::from_utf8_lossy(&bytes);
        for token in ["Gallery inventory", "S. Singh", "Gallery labels", "green, amber, red", "D:20310203040506"] {
            assert!(raw.contains(token), "{source:?}: missing {token}");
        }
        assert!(!raw.contains("<xmpMM:RenditionClass>proof"));
        match expected {
            Some(lang) => assert!(raw.contains(&format!("<dc:language><rdf:Bag><rdf:li>{lang}</rdf:li>"))),
            None => assert!(!raw.contains("<dc:language>")),
        }
    }
}

#[test]
fn embedded_source_sans_draws_non_ascii_text_with_its_own_glyphs() {
    const LABEL: &str = "piñata, café, Äpfel, Ελληνικά, Москва, Tiếng Việt";
    let without_system = skaf_docs_fonts::FontDb::with_font_dirs(Vec::new());
    let bundled = without_system.face("Source Sans 3", "Regular");
    assert_eq!((&*bundled.family, &*bundled.style), ("Source Sans 3", "Regular"));
    assert!(LABEL.chars().all(|ch| bundled.covers(ch)));
    let style = CharProps { font: Some("Source Sans 3".into()), size: Some(14.), ..Default::default() };
    let document = document_with_blocks(vec![para_block(Paragraph::with_text(LABEL, style))]);
    let laid_out = layout(&document, &mut LayoutCache::new(), &LayoutOptions::default());
    let mut extracted = String::new();
    for page in &laid_out.pages {
        let drawings = skaf_docs_layout::display::page_display(&document, page, &DisplayOptions::default());
        for draw in drawings {
            if let Draw::Glyphs { face, glyphs, text, .. } = draw {
                assert_eq!(face.data(), bundled.data());
                for (id, _, _) in glyphs {
                    assert_ne!(id, 0, ".notdef on {text}");
                }
                extracted.push_str(&text);
            }
        }
    }
    assert_eq!(squash(&extracted), LABEL);
    let pdf = export_layout(&document, &laid_out, &PdfOptions::default()).unwrap();
    assert!(String::from_utf8_lossy(&pdf).contains("/ToUnicode"));
    assert_eq!(squash(&extract_text(&pdf).concat()), LABEL);
}

#[test]
fn outlined_shadowed_embossed_and_engraved_text_each_extract_once() {
    let sample = [
        ("Outline pass", CharProps { outline: Some(true), ..Default::default() }),
        ("Shadow pass", CharProps { shadow: Some(true), ..Default::default() }),
        ("Embossed pass", CharProps { emboss: Some(true), ..Default::default() }),
        ("Engraved pass", CharProps { engrave: Some(true), ..Default::default() }),
    ];
    let document = document_with_blocks(sample.iter().map(|(line, style)| para_block(Paragraph::with_text(line, style.clone()))).collect());
    let text = export_text(&document, &PdfOptions::default());
    assert_eq!(text.matches("pass").count(), sample.len(), "{text}");
    for (line, _) in sample {
        assert_eq!(text.matches(line).count(), 1, "{text}");
    }
}

#[derive(Debug, PartialEq, Eq)]
enum InkKind {
    Text,
    Fill,
    Stroke(usize),
}

#[derive(Debug)]
struct ObservedInk {
    kind: InkKind,
    rgba: [u8; 4],
}

fn observed_ink(pdf: &[u8]) -> Vec<ObservedInk> {
    let mut ink = Vec::new();
    capture_pages(pdf, Capture::Ink(&mut ink));
    ink
}

#[test]
fn tracked_outline_wordart_retains_searchable_hollow_letters_and_omits_its_fill_in_markup() {
    use skaf_docs_model::wordart::{TextEffects, TextFill};
    use skaf_docs_model::{RevisionKind, Rgb};
    let ink = [35, 180, 147, 255];
    let style = CharProps {
        outline: Some(true),
        text_effects: Some(Box::new(TextEffects {
            fill: Some(TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color: Rgb(ink[0], ink[1], ink[2]), transparency: 0. })),
            ..Default::default()
        })),
        ins: Some(0),
        ..Default::default()
    };
    let mut document = document_with_blocks(vec![para_block(Paragraph::with_text("Gallery", style))]);
    document.revisions.push(new_revision(RevisionKind::Insert));
    let bytes = |include_markup| export(&document, &PdfOptions { include_markup, ..Default::default() }).unwrap();
    let clean = observed_ink(&bytes(false));
    assert!(clean.iter().any(|event| event.kind == InkKind::Fill && event.rgba == ink), "{clean:?}");
    let markup = bytes(true);
    let drawn = observed_ink(&markup);
    assert!(drawn.iter().all(|event| event.rgba != ink), "{drawn:?}");
    assert!(drawn.iter().all(|event| event.kind != InkKind::Text || event.rgba[3] == 0), "{drawn:?}");
    assert!(drawn.iter().any(|event| matches!(event.kind, InkKind::Stroke(size) if size > 20)), "{drawn:?}");
    assert_eq!(squash(&extract_text(&markup).concat()), "Gallery");
}

fn dashed_shape(kind: skaf_docs_model::para::ShapeKind, dash: skaf_docs_model::line_dash::LineDash, stroke_width: f32) -> Document {
    use skaf_docs_model::{
        Rgb,
        connector::ShapeExtra,
        freeform::{FreePath, Freeform},
        para::ShapeKind,
    };
    let [w, h] = [83., 41.];
    let freeform = (kind == ShapeKind::Freeform)
        .then(|| Arc::new(Freeform { w, h, paths: vec![FreePath { pts: vec![[0., 0.], [w, 15.], [w, h]], closed: true }], ..Default::default() }));
    let shape = InlineObject::Shape {
        kind,
        w,
        h,
        fill: None,
        stroke: Some(Rgb(149, 62, 33)),
        stroke_width,
        float: float_at(90., 111.),
        story: None,
        freeform,
        effects: Default::default(),
        extra: ShapeExtra { dash, ..Default::default() },
    };
    one_object(shape, "")
}

#[test]
fn dashed_shapes_emit_builtin_and_custom_patterns_scaled_by_stroke_width() {
    use skaf_docs_model::{line_dash::LineDash, para::ShapeKind};
    for kind in [ShapeKind::Rectangle, ShapeKind::Ellipse, ShapeKind::StraightConnector] {
        for (pattern, expected) in
            [(LineDash::Dash, Some("[8 6]0 d")), (LineDash::Custom(vec![(500_000, 200_000)]), Some("[10 4]0 d")), (LineDash::Solid, None)]
        {
            let bytes = uncompressed_picture(&dashed_shape(kind, pattern, 2.));
            let operators = String::from_utf8_lossy(&bytes);
            match expected {
                Some(pattern) => assert!(operators.contains(pattern), "{kind:?}: {pattern}"),
                None => assert!(!operators.contains("]0 d"), "{kind:?}"),
            }
        }
    }
}

#[test]
fn zero_width_connector_and_freeform_shapes_use_a_visible_dashed_stroke() {
    use skaf_docs_model::{line_dash::LineDash, para::ShapeKind};
    for kind in [ShapeKind::StraightConnector, ShapeKind::ElbowConnector, ShapeKind::CurvedConnector, ShapeKind::Freeform] {
        let bytes = uncompressed_picture(&dashed_shape(kind, LineDash::Dash, 0.));
        let operators = String::from_utf8_lossy(&bytes);
        assert!(operators.contains("0.75 w"), "{kind:?}");
        assert!(operators.contains("[3 2.25]0 d"), "{kind:?}");
    }
}

#[test]
fn png_budget_charges_input_and_converted_pixel_buffers_at_peak() {
    let sample = Arc::new(png());
    let allows = |data, budget| load_image_within(data, PicFx::default(), budget).is_some();
    let tiny_size = 16 * 8;
    assert!(allows(&sample, tiny_size * 8));
    assert!(!allows(&sample, tiny_size * 8 - 1));

    let width = 13;
    let height = 7;
    let pixels = image::ImageBuffer::from_fn(width, height, |x, y| image::Rgba([x as u16 * 582, y as u16 * 401, 67, u16::MAX]));
    let png16 = Arc::new(skaf_docs_geom::picture::encode_png(&image::DynamicImage::ImageRgba16(pixels)).unwrap());
    assert!(!allows(&png16, u64::from(width * height) * 8));
    assert!(allows(&png16, u64::from(width * height) * 12));

    let oversized = ihdr_only_png(24_130, 29_001);
    assert_eq!(skaf_docs_geom::picture::dimensions(&oversized).unwrap(), (24_130, 29_001));
    assert!(load_image(&Arc::new(oversized), PicFx::default()).is_none());
}

#[test]
fn paper_selection_scales_pdf_links_content_and_markup_without_repagination() {
    let document = sample();
    let a4 = (595.28, 841.89);
    let save =
        |model: &Document, paper, comments| export(model, &PdfOptions { paper, comments, include_markup: comments, ..Default::default() }).unwrap();
    let original = save(&document, None, false);
    let scaled = save(&document, Some(a4), false);
    let pages = rounded_page_sizes(&original);
    assert!(!pages.is_empty());
    assert_eq!(pages, vec![(612., 792.); pages.len()]);
    assert_eq!(rounded_page_sizes(&scaled), vec![(595., 842.); pages.len()]);
    assert_eq!(squash(&extract_text(&scaled).concat()), squash(&extract_text(&original).concat()));
    let book = decoded_book(&scaled);
    let mut hyperlink_count = 0;
    for page in book.pages().iter() {
        for location in page_links(page).iter().map(link_geometry) {
            let page_box = page.media_box();
            assert!(location.x0 >= 0. && location.y0 >= 0. && location.x1 <= page_box.width() && location.y1 <= page_box.height(), "{location:?}");
            hyperlink_count += 1;
        }
    }
    assert!(hyperlink_count > 0);

    let mut poster = Document::from_text("Landscape drawing");
    poster.last_section.page_w = 792.;
    poster.last_section.page_h = 612.;
    assert_eq!(rounded_page_sizes(&save(&poster, Some(a4), false)), [(842., 595.)]);
    let legal = (612., 1008.);
    assert_eq!(rounded_page_sizes(&save(&Document::from_text("Legal-sized letter"), Some(legal), false)), [(612., 1008.)]);

    let mut reviewed = Document::from_text("The inventory was approved.");
    comment_entry(&mut reviewed, 0, "A. Lee", "Match the warehouse log", None);
    reviewed.insert_object(&skaf_docs_model::Pos::body(0, 5), InlineObject::CommentStart { id: 0 }, &CharProps::default()).unwrap();
    let marked = save(&reviewed, Some(a4), true);
    assert_eq!(rounded_page_sizes(&marked), [(595., 842.)]);
    assert!(squash(&extract_text(&marked).concat()).contains("Match the warehouse log"));
    for invalid_paper in [(f32::NAN, 7.), (0., 0.), (-2., f32::INFINITY)] {
        assert_eq!(rounded_page_sizes(&save(&document, Some(invalid_paper), false)), pages);
    }
}

fn paint_test_shape(
    kind: ShapeKind,
    dimensions: (f32, f32),
    fill: skaf_docs_model::fill::Fill,
    placement: skaf_docs_model::para::Float,
    story: Option<u32>,
) -> InlineObject {
    InlineObject::Shape {
        kind,
        w: dimensions.0,
        h: dimensions.1,
        fill: Some(fill),
        stroke: None,
        stroke_width: 0.,
        float: placement,
        story,
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    }
}

#[test]
fn two_shape_gradient_kinds_and_fill_opacity_are_serialized_as_pdf_resources() {
    use skaf_docs_model::fill::{Fill, Gradient, GradientFlip, GradientKind, PathShape};
    use skaf_docs_model::wordart::GradStop;
    let stops = [GradStop { pos: 0., ink: From::from((Rgb(20, 112, 204), 0.)) }, GradStop { pos: 100., ink: From::from((Rgb(247, 210, 13), 0.)) }];
    let fill_gradient =
        |kind| Fill::Gradient(Arc::new(Gradient { stops: stops.to_vec(), kind, tile: None, rot_with_shape: true, flip: GradientFlip::None }));
    let page_shapes = [
        fill_gradient(GradientKind::Linear { angle: 25., scaled: false }),
        fill_gradient(GradientKind::Path { shape: PathShape::Circle, focus: [44.; 4] }),
        Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: Rgb(237, 231, 224), transparency: 45. }),
    ];
    let mut line = Paragraph::new();
    for fill in page_shapes {
        let next = paint_test_shape(ShapeKind::Rectangle, (53., 42.), fill, Default::default(), None);
        line.insert_object(line.len(), next, &CharProps::default()).unwrap();
    }
    let document = document_with_blocks(vec![para_block(line)]);
    let pdf = decoded_book(&tagged_bytes(&document));
    let resources: Vec<_> = pdf
        .objects()
        .into_iter()
        .filter_map(|object| match object {
            PdfObject::Dict(dict) => Some(dict),
            PdfObject::Stream(stream) => Some(stream.dict().clone()),
            _ => None,
        })
        .collect();
    for kind in [2, 3] {
        assert!(resources.iter().any(|dict| dict.get::<i32>(b"ShadingType") == Some(kind)), "shading {kind}");
    }
    assert!(resources.iter().filter_map(|dict| dict.get::<f32>(b"ca")).any(|alpha| (alpha - 0.55).abs() < 0.0001));
}

fn shape_with_alt(float: skaf_docs_model::para::Float, textbox: bool) -> Vec<u8> {
    let mut doc = Document::new();
    let story = textbox.then(|| doc.add_part(skaf_docs_model::PartKind::TextBox, vec![paragraph("The frame contains text.")]));
    let shape = paint_test_shape(
        if textbox { ShapeKind::TextBox } else { ShapeKind::Rectangle },
        (103., 49.),
        skaf_docs_model::fill::Fill::solid(Rgb(0, 0, 255)),
        float,
        story,
    );
    doc.body = vec![append_item(Paragraph::with_text("A labeled diagram.", CharProps::default()), shape)];
    tagged_bytes(&doc)
}

#[test]
fn shape_descriptions_and_text_box_structure_follow_content_regardless_of_placement() {
    use skaf_docs_model::para::{AltText, Float};
    let inline = Float::default();
    let floating = float_at(91., 176.);
    let caption = "Switch enclosure";
    for float in [inline.clone(), Float { rot: 24., ..inline }, floating.clone(), Float { rot: 44., ..floating }] {
        let described = AltText { text: caption.into(), ..Default::default() };
        let content = shape_with_alt(Float { alt: described.clone(), ..float.clone() }, false);
        let pdf = decoded_book(&content);
        let tags = PdfTag::root(&pdf).unwrap().every_node();
        assert_eq!(tags.iter().filter_map(PdfTag::alt).collect::<Vec<_>>(), [caption]);
        assert_eq!(figure_captions(&pdf), [caption]);
        assert!(String::from_utf8_lossy(&content).contains("0 0 1 rg"));
        let decorative = AltText { decorative: true, ..described.clone() };
        for no_label in [float.clone(), Float { alt: decorative, ..float.clone() }] {
            let art_pdf = decoded_book(&shape_with_alt(no_label, false));
            assert!(PdfTag::root(&art_pdf).unwrap().every_node().iter().all(|tag| tag.alt().is_none() && tag.role() != "Figure"));
        }
        let textbox = shape_with_alt(Float { alt: described, ..float }, true);
        let textbox_pdf = decoded_book(&textbox);
        let tags = PdfTag::root(&textbox_pdf).unwrap().every_node();
        assert!(tags.iter().all(|tag| tag.alt().is_none()));
        assert_eq!(tags.iter().filter(|tag| tag.role() == "Sect").count(), 1);
        assert_eq!(tags.iter().filter(|tag| tag.role() == "P").count(), 2);
    }
}

#[derive(Clone, Copy, Debug)]
struct GlyphFrame {
    origin: f64,
    scales: [f64; 2],
}

fn glyph_frames(bytes: &[u8]) -> Vec<GlyphFrame> {
    let mut frames = Vec::new();
    capture_pages(bytes, Capture::Frames(&mut frames));
    frames
}

#[test]
fn watermark_fit_shape_uses_the_model_box_height_width_and_center() {
    let mut document = Document::from_text("Sign and date");
    let [width, height] = [322., 63.];
    document.settings.watermark = Some({
        let mut mark = Watermark::default();
        mark.typography.text = "SAMPLE".into();
        mark.placement.diagonal = false;
        mark.placement.size = Some([width, height]);
        mark
    });
    let frames = glyph_frames(&untagged(&document));
    let letters: Vec<_> = frames.iter().filter(|glyph| (glyph.scales[1] * 1000. - f64::from(height)).abs() < 0.01).collect();
    assert_eq!(letters.len(), "SAMPLE".len(), "{frames:?}");
    let first = letters[0];
    let section = &document.last_section;
    let left = f64::from((section.page_w + section.margin_left - section.margin_right - width) / 2.);
    assert!((first.origin - left).abs() < 0.05, "{letters:?}");
    for glyph in letters {
        assert!(glyph.scales[0] > 1.01 * glyph.scales[1]);
        assert!((glyph.scales[0] - first.scales[0]).abs() < 1e-6);
    }
}

#[test]
fn character_width_adjusts_the_glyph_transform_and_advance_but_preserves_height() {
    let frame_set = |scale| {
        let styled = Paragraph::with_text("MMMM", CharProps { scale, ..Default::default() });
        glyph_frames(&untagged(&document_with_blocks(vec![para_block(styled)])))
    };
    let [normal, expanded] = [None, Some(200.)].map(frame_set);
    assert_eq!((normal.len(), expanded.len()), (4, 4));
    let origins = [normal[0].origin, expanded[0].origin];
    for (base, wide) in normal.into_iter().zip(expanded) {
        let [x, y] = base.scales;
        let [scaled_x, scaled_y] = wide.scales;
        assert!((x / y - 1.).abs() < 1e-3);
        assert!((scaled_x / scaled_y - 2.).abs() < 1e-3);
        assert!((y - scaled_y).abs() < 1e-3);
        assert!((wide.origin - origins[1] - 2. * (base.origin - origins[0])).abs() < 0.01);
    }
}

#[test]
fn dotted_dashed_and_dash_dot_borders_use_stroke_relative_patterns() {
    use skaf_docs_model::props::{Border, BorderStyle, Borders};
    for (style, label, width, expected) in [
        (BorderStyle::Dotted, "Dotted", 2., "[2 2]"),
        (BorderStyle::Dashed, "Dashed", 3., "[9 3]"),
        (BorderStyle::DotDash, "Dot-dash", 2., "[6 2 2 2]"),
    ] {
        let mut rule = Paragraph::with_text(label, CharProps::default());
        rule.props.borders = Some(Borders {
            outer: [None, None, Some(Border { style, metrics: From::from((width, 0.)), ..Default::default() }), None],
            ..Default::default()
        });
        let document = document_with_blocks(vec![para_block(rule)]);
        let bytes = uncompressed_picture(&document);
        let operators = String::from_utf8_lossy(&bytes);
        let dashed = operators.split_once(expected).map(|(_, tail)| tail.trim_start());
        assert!(dashed.is_some_and(|tail| tail.starts_with("0 d")), "{label}: missing {expected}");
    }
}

fn five_signatures() -> Document {
    Document::from_text("Colophon\u{c}Preface\u{c}Contents\u{c}Plates\u{c}Index")
}

#[test]
fn sheet_plan_text_groups_are_preserved_for_collated_and_uncollated_copies() {
    use crate::imposition::Imposition;
    let document = five_signatures();
    let scenarios: [(Imposition, &[&str], usize); 4] = [
        (Imposition::NUp(2), &["ColophonPreface", "ContentsPlates", "Index"], 1),
        (Imposition::NUp(4), &["ColophonPrefaceContentsPlates", "Index"], 1),
        (Imposition::Booklet { reverse: false }, &["Colophon", "Preface", "Contents", "PlatesIndex"], 2),
        (Imposition::Booklet { reverse: true }, &["Colophon", "Preface", "Contents", "IndexPlates"], 2),
    ];
    for (imposition, sheets, faces) in scenarios {
        for collated in [true, false] {
            let batch = if collated { sheets.len() } else { faces };
            let expected = sheets.chunks(batch).flat_map(|pair| [pair, pair]).flatten().copied().collect::<Vec<_>>();
            let bytes = export(
                &document,
                &PdfOptions { imposition, sheet_copies: 2, sheet_collate: collated, tagged: false, paper: Some((612., 792.)), ..Default::default() },
            )
            .unwrap();
            let text = extract_text(&bytes).into_iter().map(|page| page.split_whitespace().collect::<String>()).collect::<Vec<_>>();
            assert_eq!(text, expected, "{imposition:?}, collate={collated}");
            assert_eq!(decoded_book(&bytes).pages().len(), expected.len());
        }
    }
}

#[test]
fn standard_n_up_grids_keep_sheet_slots_inside_paper_in_requested_order() {
    use crate::imposition::Imposition;
    let ready = layout(&five_signatures(), &mut LayoutCache::new(), &LayoutOptions::default());
    let order = [3, 0, 4, 1, 2];
    let paper = Some((595., 842.));
    for n in [2, 4, 6, 9, 16] {
        let plan = Imposition::NUp(n).sheets(&ready, &order, paper).unwrap();
        assert_eq!(plan.len(), order.len().div_ceil(usize::from(n)));
        let mut actual = Vec::new();
        for sheet in plan {
            let bounds = kurbo::Rect::new(0., 0., f64::from(sheet.width) + 0.01, f64::from(sheet.height) + 0.01);
            for patch in sheet.slots {
                let [left, bottom, right, top] = [patch.x, patch.y, patch.x + patch.width, patch.y + patch.height].map(f64::from);
                assert!(left >= bounds.x0 && bottom >= bounds.y0 && right <= bounds.x1 && top <= bounds.y1, "{n}: {:?}", [left, bottom, right, top]);
                actual.push(patch.page);
            }
        }
        assert_eq!(actual, order);
    }
    for invalid_n in [0, 1, 3, 255] {
        assert!(Imposition::NUp(invalid_n).sheets(&ready, &[2], paper).is_err(), "{invalid_n}");
    }
    let per_face = Imposition::NUp(2);
    assert!(per_face.sheets(&ready, &[usize::MAX], None).is_err());
    for invalid_paper in [(f32::NAN, 4.), (0., 5.), (2., f32::INFINITY), (21_000., 3.)] {
        assert!(per_face.sheets(&ready, &[2], Some(invalid_paper)).is_err(), "{invalid_paper:?}");
    }
}

#[test]
fn booklet_keeps_its_blank_back_and_tagged_multi_up_retains_accessible_text() {
    use crate::imposition::Imposition;
    let booklet = Imposition::Booklet { reverse: false };
    let chapter = Document::from_text("Opening statement");
    let bytes = export(&chapter, &PdfOptions { imposition: booklet, ..Default::default() }).unwrap();
    assert_eq!(decoded_book(&bytes).pages().len(), 2);
    assert_eq!(extract_text(&bytes), ["Opening statement", ""]);
    let document = sample();
    for mode in [Imposition::NUp(2), Imposition::NUp(16), booklet] {
        let bytes = export(&document, &PdfOptions { imposition: mode, tagged: true, ..Default::default() }).unwrap();
        assert!(PdfTag::root(&decoded_book(&bytes)).is_some());
        assert!(extract_text(&bytes).concat().contains("Second page"), "{mode:?}");
    }
}

#[test]
fn physical_sheet_holds_the_destinations_of_all_imposed_links_and_outline_entries() {
    use crate::imposition::Imposition;
    let bytes = export(&sample(), &PdfOptions { imposition: Imposition::NUp(2), ..Default::default() }).unwrap();
    let pdf = decoded_book(&bytes);
    assert_eq!(pdf.pages().len(), 1);
    let links = page_links(&pdf.pages()[0]);
    let internal = links.iter().filter(|annotation| annotation.object.contains_key(b"Dest")).collect::<Vec<_>>();
    assert!(!internal.is_empty());
    for destination in &internal {
        assert_eq!(page_destination(&pdf, &destination.object), Some(0));
    }
    let root = outline(&pdf).unwrap();
    let entries = outline_children(&root);
    assert!(entries.len() >= 2);
    assert!(entries.iter().all(|entry| page_destination(&pdf, entry) == Some(0)));
}

fn linked_picture(line: &mut Paragraph, media: &str, size: (f32, f32), caption: &str, target: Option<&str>, placement: skaf_docs_model::para::Float) {
    let mut item = image_item(media.into(), size, caption);
    if let InlineObject::Image { float, .. } = &mut item {
        *float = placement;
    }
    let style = CharProps { link: target.map(String::from), ..Default::default() };
    line.insert_object(line.len(), item, &style).unwrap();
}

fn link_geometry(link: &PdfLink<'_>) -> kurbo::Rect {
    let [x0, y0, x1, y1] = link.rect.map(f64::from);
    kurbo::Rect::new(x0, y0, x1, y1)
}

#[test]
fn inline_picture_links_align_to_image_ink_and_can_be_disabled_separately() {
    let wrapped = "https://manual.example.invalid/diagram";
    let drawing = "https://manual.example.invalid/drawing";
    let text = "https://manual.example.invalid/notes";
    let mut document = Document::new();
    let media = document.add_media(png(), "png");
    let make_picture = |target, size, label| {
        let mut line = Paragraph::new();
        linked_picture(&mut line, &media, size, label, target, Default::default());
        para_block(line)
    };
    document.body = vec![
        make_picture(Some(wrapped), (87., 42.), "First diagram"),
        make_picture(Some(drawing), (101., 63.), "Second diagram"),
        linked_block("See the measurement notes", text),
        make_picture(None, (47., 19.), "Plain diagram"),
        make_picture(Some("file:///local-only.svg"), (17., 12.), "Offline diagram"),
    ];
    let bytes = tagged_bytes(&document);
    let drawn = pdf_drawn_images(&bytes);
    assert_eq!(drawn.len(), 4);
    let book = decoded_book(&bytes);
    let links = page_links(&book.pages()[0]);
    assert_eq!(links.iter().filter_map(PdfLink::uri).collect::<Vec<_>>(), [wrapped, drawing, text]);
    for (annotation, (_, _, image_box)) in links.iter().zip(drawn.iter()).take(2) {
        assert!(same_box(link_geometry(annotation), *image_box), "{:?} vs {image_box:?}", annotation.rect);
    }
    let disabled = export(&document, &PdfOptions { links: false, ..Default::default() }).unwrap();
    assert_eq!(pdf_drawn_images(&disabled), drawn);
    assert!(page_links(&decoded_book(&disabled).pages()[0]).is_empty());
}

fn link_annotations<'a>(tag: &PdfTag<'a>) -> Vec<PdfDict<'a>> {
    tag.child_dicts()
        .into_iter()
        .filter_map(|entry| if entry.get::<PdfName>(b"Type")?.as_ref() == b"OBJR" { entry.get::<PdfDict>(b"Obj") } else { None })
        .collect()
}

#[test]
fn a_linked_inline_figure_and_its_annotation_share_one_link_structure_node() {
    let mut doc = Document::new();
    let source = doc.add_media(png(), "png");
    let mut line = Paragraph::with_text("Use the diagram ", CharProps::default());
    linked_picture(&mut line, &source, (84., 47.), "Part sequence", Some("https://manual.example.invalid/sequence"), Default::default());
    doc.body = vec![para_block(line)];
    let pdf = decoded_book(&tagged_bytes(&doc));
    let [annotation]: [PdfLink<'_>; 1] = page_links(&pdf.pages()[0]).try_into().unwrap_or_else(|_| panic!("one inline figure annotation"));
    let root = PdfTag::root(&pdf).unwrap();
    let mut owners = 0;
    for node in root.every_node().into_iter().filter(|tag| tag.role() == "Link") {
        let contains_annotation = link_annotations(&node).iter().any(|object| object.obj_id() == annotation.object.obj_id());
        assert!(node.every_node().iter().any(|item| item.role() == "Figure"));
        owners += usize::from(contains_annotation);
    }
    assert_eq!(owners, 1);
}

#[test]
fn link_on_floating_picture_covers_its_drawn_rectangle() {
    let mut document = Document::new();
    let artwork = document.add_media(png(), "png");
    let target = "https://manual.example.invalid/floating";
    let mut anchor = Paragraph::with_text("An anchor", CharProps::default());
    linked_picture(&mut anchor, &artwork, (103., 49.), "Testing position", Some(target), float_at(214., 321.));
    document.body = vec![para_block(anchor)];
    let bytes = tagged_bytes(&document);
    let [(_, _, ink)]: [_; 1] = pdf_drawn_images(&bytes).try_into().unwrap();
    let pdf = decoded_book(&bytes);
    let [annotation]: [PdfLink<'_>; 1] = page_links(&pdf.pages()[0]).try_into().unwrap_or_else(|_| panic!("one floating figure annotation"));
    assert_eq!(annotation.uri().as_deref(), Some(target));
    assert!(same_box(link_geometry(&annotation), ink));
}

#[test]
fn disallowed_uri_schemes_are_filtered_even_when_they_fill_entire_paragraphs() {
    let incoming = [
        "https://sample.invalid/",
        "mailto:help@sample.invalid",
        "javascript:void(0)",
        "file:///local/index.txt",
        "data:text/html,index",
        r"\\example\reports\contents.docx",
    ];
    let document = document_with_blocks(incoming.into_iter().map(|uri| linked_block("Open the entry", uri)).collect());
    let bytes = tagged_bytes(&document);
    assert_eq!(squash(&extract_text(&bytes)[0]).matches("Open the entry").count(), incoming.len());
    let pdf = decoded_book(&bytes);
    let uris = page_links(&pdf.pages()[0]).iter().filter_map(PdfLink::uri).collect::<Vec<_>>();
    assert_eq!(uris, incoming[..2]);
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn cluster_boundaries_find_the_next_later_offset_even_after_backtracking() {
    for stream in [&[][..], &[0][..], &[0, 0, 3, 3, 5], &[5, 3, 3, 0], &[2, 0, 4, 1, 1, 6, 3], &[0, 7, 2, 2, 9, 1]] {
        let expected = stream
            .iter()
            .enumerate()
            .map(|(position, &current)| stream[position + 1..].iter().find(|&&later| later > current).copied().unwrap_or(10))
            .collect::<Vec<_>>();
        assert_eq!(cluster_ends(stream, 10), expected);
    }

    let repeats = 1_000_001;
    let mut long = vec![4; repeats];
    long.push(2_600_000);
    let start = std::time::Instant::now();
    let result = cluster_ends(&long, 2_600_004);
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    let (&last, others) = result.split_last().unwrap();
    assert_eq!(last, 2_600_004);
    assert!(others.iter().copied().eq(std::iter::repeat_n(2_600_000, repeats)));
}

#[test]
fn baseline_prefers_the_most_populous_y_and_breaks_ties_by_float_bits() {
    for (samples, expected) in [
        (&[][..], None),
        (&[7.25][..], Some(7.25_f32)),
        (&[7.25, 7.25, 7.25][..], Some(7.25)),
        (&[7.25, 3.5, 7.25][..], Some(7.25)),
        (&[11.0, 6.0][..], Some(6.0)),
        (&[-0.0, 0.0][..], Some(0.0)),
    ] {
        let run = samples.iter().enumerate().map(|(i, &y)| (i as u32, i as f32, y)).collect::<Vec<_>>();
        assert_eq!(baseline(&run).map(f32::to_bits), expected.map(f32::to_bits));
    }
}

fn declared_picture(media: &str, alt: &str, decorative: bool) -> InlineObject {
    use skaf_docs_model::para::AltText;
    let mut image = image_item(media.into(), (7., 9.), alt);
    if let InlineObject::Image { float, .. } = &mut image {
        float.alt = AltText { decorative, ..Default::default() };
    }
    image
}

fn painted_picture(media: &str, story: StoryRef, path: DocPath, offset: usize, left: f32) -> Placed {
    Placed::Image {
        rect: skaf_docs_geom::Rect::new(left, 83., 7., 9.),
        media: media.into(),
        crop: [0.; 4],
        fx: PicFx::default(),
        story,
        path,
        off: offset,
        spin: Default::default(),
    }
}

#[test]
fn pdf_figure_position_lookup_scales_with_dense_marker_and_image_lists() {
    use skaf_docs_model::para::{OBJ, Run};
    let build = |count| {
        let mut document = Document::new();
        let media = document.add_media(png(), "png");
        let marker_count = count * 17;
        let mut line = Paragraph::new();
        line.objects = (0..marker_count).map(|_| InlineObject::BookmarkEnd { name: "edge".into() }).collect();
        line.text = std::iter::repeat_n(OBJ, marker_count).collect();
        let mut ready = layout(&document, &mut LayoutCache::new(), &LayoutOptions::default());
        ready.pages[0].items = (0..count)
            .map(|index| {
                let offset = line.text.len();
                line.text.push(OBJ);
                line.objects.push(declared_picture(&media, &format!("Panel {}", index + 1), index % 2 == 0));
                painted_picture(&media, StoryRef::Body, DocPath::top(0), offset, 64.)
            })
            .collect();
        line.runs = vec![Run::new(line.text.len(), CharProps::default())];
        document.body = vec![para_block(line)];
        (document, ready)
    };
    let n = 900;
    let [small, large] = [n, n * 8].map(build);
    let options = PdfOptions { compress: false, tagged: true, ..Default::default() };
    let (base, extended, ratio) = cost_ratio(
        8,
        || {
            std::hint::black_box(export_layout(&small.0, &small.1, &options).unwrap());
        },
        || {
            std::hint::black_box(export_layout(&large.0, &large.1, &options).unwrap());
        },
    );
    assert!(ratio < 24., "8x figures took {ratio:.2}x ({base:.4}s vs {extended:.4}s)");
    let pdf = decoded_book(&export_layout(&small.0, &small.1, &options).unwrap());
    let tags = PdfTag::root(&pdf).unwrap().every_node();
    let alt: Vec<_> = tags.iter().filter_map(PdfTag::alt).collect();
    assert_eq!(alt.len(), n / 2);
    assert!(alt.iter().any(|name| name == "Panel 2"));
    assert!(alt.iter().all(|name| name != "Panel 1"));
}

fn image_roles(page: &hayro_syntax::page::Page<'_>) -> Vec<bool> {
    use hayro_syntax::content::ops::TypedInstruction as Op;
    let mut stack = Vec::new();
    let mut under_artifact = 0;
    let mut seen = Vec::new();
    let mut operations = page.typed_operations();
    while let Some(next) = operations.next() {
        let tag = match next {
            Op::BeginMarkedContent(bmc) => bmc.0,
            Op::BeginMarkedContentWithProperties(bdc) => bdc.0,
            Op::EndMarkedContent(_) => {
                under_artifact -= usize::from(stack.pop().unwrap_or(false));
                continue;
            }
            Op::XObject(_) => {
                seen.push(under_artifact != 0);
                continue;
            }
            _ => continue,
        };
        let artifact = tag.as_ref() == b"Artifact";
        stack.push(artifact);
        under_artifact += usize::from(artifact);
    }
    seen
}

#[test]
fn cached_figure_metadata_uses_story_and_table_cell_paths_on_reordered_pages() {
    use skaf_docs_model::PartKind;
    use skaf_docs_model::graphic::{Graphic, GraphicKind};
    let title = "Résumé";
    let offset = title.len();
    let line = || Paragraph::with_text(title, CharProps::default());
    let mut document = Document::new();
    let media = document.add_media(png(), "png");
    let mut ready = layout(&document, &mut LayoutCache::new(), &LayoutOptions::default());
    let part_key = document.add_part(PartKind::Endnote, vec![append_item(line(), declared_picture(&media, "Notes key", false))]);
    let diagram = Arc::new(Graphic { kind: GraphicKind::Diagram, ..Default::default() });
    let mut grid = Table::new(1, 1, 230.);
    grid.rows[0].cells[0].blocks = vec![append_item(
        line(),
        InlineObject::Graphic { w: 7., h: 9., alt: "Cell map".into(), float: Default::default(), graphic: diagram.clone() },
    )];
    let mut first = line();
    first.insert_object(offset, declared_picture(&media, "Body marker", false), &CharProps::default()).unwrap();
    let decorative = first.len();
    document.body = vec![append_item(first, declared_picture(&media, "Decoration", true)), Arc::new(Block::Grid(grid))];
    let body_picture = || painted_picture(&media, StoryRef::Body, DocPath::top(0), offset, 117.);
    ready.pages[0].items = vec![
        painted_picture(&media, StoryRef::Body, DocPath::top(0), decorative, 78.),
        Placed::Graphic {
            rect: skaf_docs_geom::Rect::new(99., 83., 7., 9.),
            graphic: diagram,
            story: StoryRef::Body,
            path: DocPath(vec![1, 0, 0, 0]),
            off: offset,
            spin: Default::default(),
        },
        body_picture(),
    ];
    let mut extra = ready.pages[0].clone();
    extra.items = vec![painted_picture(&media, StoryRef::part(part_key), DocPath::top(0), offset, 81.), body_picture()];
    ready.pages.push(extra);

    for tagged in [true, false] {
        let options = PdfOptions { tagged, compress: false, pages: Some(vec![1, 0, 1]), ..Default::default() };
        let pdf = decoded_book(&export_layout(&document, &ready, &options).unwrap());
        assert_eq!(pdf.pages().len(), 3);
        let root = PdfTag::root(&pdf);
        assert_eq!(root.is_some(), tagged);
        let figures: Vec<_> = root.into_iter().flat_map(PdfTag::every_node).filter(|tag| tag.alt().is_some()).collect();
        let captions: Vec<_> = figures.iter().filter_map(PdfTag::alt).collect();
        for (caption, expected) in [("Body marker", 3), ("Notes key", 2), ("Cell map", 1), ("Decoration", 0)] {
            assert_eq!(captions.iter().filter(|text| *text == caption).count(), if tagged { expected } else { 0 });
        }
        let order = [["Notes key", "Body marker"], ["Cell map", "Body marker"], ["Notes key", "Body marker"]];
        for (page_no, page) in pdf.pages().iter().enumerate() {
            let read: Vec<_> = figures
                .iter()
                .filter(|tag| tag.0.get::<PdfDict>(b"Pg").as_ref() == Some(page.raw()))
                .map(|tag| {
                    assert_eq!(tag.role(), "Figure");
                    tag.alt().unwrap()
                })
                .collect();
            let page_captions: &[&str] = if tagged { &order[page_no] } else { &[] };
            assert_eq!(read, page_captions, "page {page_no}");
            assert_eq!(image_roles(page), [tagged && page_no == 1, false]);
        }
    }
}

#[test]
fn page_fields_resolve_existing_bookmarks_while_bad_ones_print_the_word_error() {
    let entries =
        [("Details on page ", r"PAGEREF Details \h"), ("Without link ", "PAGEREF Details"), ("Broken cross-reference ", r"PAGEREF Removed \h")];
    let mut blocks: Vec<_> = entries
        .into_iter()
        .map(|(label, instruction)| append_item(Paragraph::with_text(label, CharProps::default()), field(instruction, "29")))
        .collect();
    let mut destination = Paragraph::with_text("Extra details", CharProps::default());
    destination.props.page_break_before = Some(true);
    place_mark(&mut destination, 0, "Details");
    blocks.push(para_block(destination));
    let document = document_with_blocks(blocks);
    let bytes = tagged_bytes(&document);
    let first = squash(&extract_text(&bytes)[0]);
    for expected in ["Details on page 2", "Without link 2", "Broken cross-reference Error! Bookmark not defined."] {
        assert!(first.contains(expected), "{first}");
    }
    let pdf = decoded_book(&bytes);
    let links = page_links(&pdf.pages()[0]);
    assert_eq!(links.len(), 1);
    assert_eq!(page_destination(&pdf, &links[0].object), Some(1));
}

#[test]
fn author_metadata_respects_the_remove_personal_information_setting() {
    const AUTHOR: &str = "Jules Flores";
    let mut document = Document::from_text("Internal invoice");
    document.core.creator = AUTHOR.into();
    let [with_author, without_author] = [false, true].map(|privacy| {
        document.settings.remove_personal_info = privacy;
        uncompressed_picture(&document)
    });
    assert!(String::from_utf8_lossy(&with_author).contains(AUTHOR));
    assert!(!String::from_utf8_lossy(&without_author).contains(AUTHOR));
    assert_eq!(extract_text(&with_author), extract_text(&without_author));
}

#[test]
fn malformed_bitmap_and_metafile_data_draw_three_gray_placeholders() {
    use kurbo::Shape;
    let mut short_png = png();
    short_png.truncate(short_png.len() - 24);
    let mut document = Document::new();
    document.core.created = "2026-03-19T04:25:09Z".into();
    let mut line = Paragraph::with_text("Arrival sequence", CharProps::default());
    let malformed = [("bin", b"Unrecognized image data".to_vec()), ("png", short_png), ("emf", [1u32.to_le_bytes(), 88u32.to_le_bytes()].concat())];
    for (extension, bytes) in malformed {
        let source = document.add_media(bytes, extension);
        let object = image_item(source, (53., 31.), "");
        line.insert_object(line.len(), object, &CharProps::default()).unwrap();
    }
    document.body = vec![para_block(line)];
    let bytes = tagged_bytes(&document);
    assert_eq!(bytes, tagged_bytes(&document));
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("0.8157 0.8157 0.8157") || raw.contains(".81"));
    assert!(raw.contains("Skaf Docs"));
    let placeholders = filled_paths(&bytes)
        .iter()
        .map(Shape::bounding_box)
        .filter(|box_| (box_.width() - 53.).abs() < 0.01 && (box_.height() - 31.).abs() < 0.01)
        .count();
    assert_eq!(placeholders, 3);
    assert!(pdf_drawn_images(&bytes).is_empty());
    assert!(squash(&extract_text(&bytes).concat()).contains("Arrival sequence"));
}

fn cmap_destinations(source: &str) -> impl Iterator<Item = String> {
    source.split("beginbfchar").skip(1).flat_map(|block| {
        block.split_once("endbfchar").into_iter().flat_map(|(pairs, _)| {
            pairs.lines().filter_map(|line| {
                let dest = line.trim().rsplit_once('<')?.1.strip_suffix('>')?;
                let bytes: Option<Vec<_>> =
                    dest.as_bytes().as_chunks::<2>().0.iter().map(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()).collect();
                let units = bytes?;
                Some(
                    char::decode_utf16(units.as_chunks::<2>().0.iter().copied().map(u16::from_be_bytes))
                        .map(|scalar| scalar.unwrap_or(char::REPLACEMENT_CHARACTER))
                        .collect(),
                )
            })
        })
    })
}

#[test]
fn deterministic_chart_and_equation_export_preserves_all_glyph_unicode_mappings() {
    use skaf_docs_model::graphic::{GraphicItem, TextAlign};
    let chart_label = "Crates 2037";
    let mut document = chart_case(
        "",
        GraphicItem::Text {
            rect: [4., 49., 127., 22.],
            text: chart_label.into(),
            size: 13.,
            color: Rgb::BLACK,
            bold: false,
            align: TextAlign::Center,
            font: None,
            angle: 0.,
        },
    );
    let body_label = "Packed boxes";
    document.body.push(paragraph(body_label));
    document.core.created = "2026-04-19T23:16:02Z".into();
    let linear = "x^3+2/7";
    let math = skaf_docs_model::math::Math { nodes: skaf_docs_model::math::parse_linear(linear), ..Default::default() };
    let formula = InlineObject::Equation { linear: linear.into(), display: false, math };
    document.body.push(append_item(Paragraph::new(), formula));
    let pdf = tagged_bytes(&document);
    assert_eq!(pdf, tagged_bytes(&document));
    let raw = String::from_utf8_lossy(&pdf);
    let recorded: std::collections::BTreeSet<_> = cmap_destinations(&raw).collect();
    let fallback_face = skaf_docs_fonts::math::resolve_math("Cambria Math").0;
    let variable = if fallback_face.covers('\u{1d465}') { '\u{1d465}' } else { 'x' };
    let expected: std::collections::BTreeSet<String> = chart_label
        .chars()
        .chain("Monthly data".chars())
        .chain(body_label.chars())
        .chain("3+27".chars())
        .chain([variable])
        .map(|letter| letter.to_string())
        .collect();
    assert_eq!(recorded, expected, "{}", fallback_face.family);
}

mod accessible_pdf {
    use super::*;
    use skaf_docs_model::props::{Align, HeightRule, RowProps, TableProps, VMerge};
    use skaf_docs_model::{Cell, PartKind, Row};

    const HEAD_URI: &str = "https://specimen.invalid/running-head";
    const FOOT_URI: &str = "https://specimen.invalid/running-foot";
    const BODY_URI: &str = "https://specimen.invalid/article";

    fn body_roots<'a>(tree: &PdfTag<'a>) -> Vec<PdfTag<'a>> {
        let mut branches = tree.children();
        loop {
            match branches.as_slice() {
                [wrapper] if wrapper.role() == "Document" => branches = wrapper.children(),
                _ => return branches,
            }
        }
    }

    fn roles(tags: &[PdfTag<'_>]) -> Vec<String> {
        tags.iter().map(PdfTag::role).collect()
    }

    fn running_links(document: &mut Document) {
        let head = document.add_part(PartKind::Header, vec![linked_block("Revision log", HEAD_URI)]);
        let foot = document.add_part(PartKind::Footer, vec![linked_block("Contact the authors", FOOT_URI)]);
        document.last_section.headers.default = Some(head);
        document.last_section.footers.default = Some(foot);
    }

    fn grid_book(grid: Vec<f32>, rows: Vec<Row>, linked_margins: bool) -> Document {
        let mut result = document_with_blocks(vec![Arc::new(Block::Grid(Table { grid, rows, ..Default::default() }))]);
        if linked_margins {
            running_links(&mut result);
        }
        result
    }

    fn row_of<const N: usize>(titles: [&str; N], is_header: bool) -> Row {
        Row { cells: titles.map(Cell::with_text).to_vec(), props: RowProps { header: is_header, ..Default::default() }, ..Default::default() }
    }

    fn row(cells: Vec<Cell>) -> Row {
        Row { cells, ..Default::default() }
    }

    fn sheet_tables(book: &hayro_syntax::Pdf) -> Vec<PdfTag<'_>> {
        body_roots(&PdfTag::root(book).unwrap()).into_iter().filter(|branch| branch.role() == "Table").collect()
    }

    fn attribute_dicts<'a>(tag: &PdfTag<'a>) -> Vec<PdfDict<'a>> {
        match tag.0.get::<PdfObject>(b"A") {
            Some(PdfObject::Dict(single)) => vec![single],
            Some(PdfObject::Array(list)) => list.iter().collect(),
            _ => Vec::new(),
        }
    }

    fn span_attr(tag: &PdfTag<'_>, name: &[u8]) -> Option<i32> {
        attribute_dicts(tag).iter().find_map(|entry| entry.get(name))
    }

    fn carries_content(tag: &PdfTag<'_>) -> bool {
        match tag.0.get::<PdfObject>(b"K") {
            Some(PdfObject::Array(kids)) => kids.iter::<PdfObject>().next().is_some(),
            Some(_) => true,
            None => false,
        }
    }

    #[test]
    fn first_table_row_has_column_header_scope_and_body_cells_are_td() {
        let rows = vec![row_of(["Size", "Stock"], true), row_of(["Large", "29"], false)];
        let pdf = decoded_book(&tagged_bytes(&grid_book(vec![93., 129.], rows, false)));
        let [table]: [_; 1] = sheet_tables(&pdf).try_into().unwrap_or_else(|_| panic!("one structured table"));
        let table_rows = table.children();
        assert_eq!(roles(&table_rows), ["TR", "TR"]);
        let head = table_rows[0].children();
        assert_eq!(roles(&head), ["TH", "TH"]);
        assert_eq!(roles(&table_rows[1].children()), ["TD", "TD"]);
        for cell in head {
            assert!(attribute_dicts(&cell).iter().any(|attr| attr.get::<PdfName>(b"Scope").is_some_and(|scope| scope.as_ref() == b"Column")));
        }
    }

    #[test]
    fn a_late_header_flag_does_not_change_the_table_cell_role() {
        let rows = vec![row_of(["Size", "Stock"], true), row_of(["Large", "29"], false), row_of(["Medium", "14"], true)];
        let pdf = decoded_book(&tagged_bytes(&grid_book(vec![93., 129.], rows, false)));
        let table = sheet_tables(&pdf).pop().unwrap();
        let extracted: Vec<_> = table.children().iter().map(|row| roles(&row.children())).collect();
        assert_eq!(extracted, [["TH", "TH"], ["TD", "TD"], ["TD", "TD"]]);
    }

    #[test]
    fn blank_first_cells_keep_positions_and_roles_in_header_and_body_rows() {
        let rows = vec![row_of(["", "Stock"], true), row_of(["", "29"], false)];
        let pdf = decoded_book(&tagged_bytes(&grid_book(vec![93., 129.], rows, false)));
        let table = sheet_tables(&pdf).pop().unwrap();
        let rows = table.children();
        assert_eq!(roles(&rows[0].children()), ["TH", "TH"]);
        assert_eq!(roles(&rows[1].children()), ["TD", "TD"]);
    }

    #[test]
    fn a_totally_blank_row_keeps_a_tr_and_td_for_each_cell() {
        let rows = vec![row_of(["", ""], false), row_of(["Small", "10"], false)];
        let pdf = decoded_book(&tagged_bytes(&grid_book(vec![93., 129.], rows, false)));
        let table = sheet_tables(&pdf).pop().unwrap();
        let rows = table.children();
        assert_eq!(roles(&rows), ["TR", "TR"]);
        assert!(rows.iter().all(|row| roles(&row.children()) == ["TD", "TD"]));
    }

    fn link_nodes(node: PdfTag<'_>) -> Vec<PdfTag<'_>> {
        node.every_node().into_iter().filter(|tag| tag.role() == "Link").collect()
    }

    #[test]
    fn tagged_text_link_owns_marked_content_and_the_matching_annotation() {
        let mut line = Paragraph::with_text("Request ", CharProps::default());
        append(&mut line, "the specifications", CharProps { link: Some(BODY_URI.into()), ..Default::default() });
        append(&mut line, " by Friday.", CharProps::default());
        let document = document_with_blocks(vec![para_block(line)]);
        let pdf = decoded_book(&tagged_bytes(&document));
        let root = PdfTag::root(&pdf).unwrap();
        let links = page_links(&pdf.pages()[0]);
        let annotation = &links[0];
        assert!(annotation.object.get::<i32>(b"StructParent").is_some());
        let reference = annotation.object.obj_id().expect("indirect annotation");
        let nodes = link_nodes(root);
        assert!(nodes.iter().any(|tag| !tag.ids().is_empty() && link_annotations(tag).iter().any(|item| item.obj_id() == Some(reference))));
    }

    #[test]
    fn disconnected_runs_to_the_same_target_create_two_link_structure_nodes() {
        let linked = CharProps { link: Some(BODY_URI.into()), ..Default::default() };
        let mut line = Paragraph::with_text("East", linked.clone());
        append(&mut line, " and ", CharProps::default());
        append(&mut line, "West", linked);
        let pdf = decoded_book(&tagged_bytes(&document_with_blocks(vec![para_block(line)])));
        let link_tags = link_nodes(PdfTag::root(&pdf).unwrap());
        assert_eq!(link_tags.len(), 2);
        assert!(link_tags.iter().all(|tag| !tag.ids().is_empty()));
    }

    #[test]
    fn running_links_have_a_parent_tree_entry_and_read_around_each_pages_body() {
        let mut continuation = Paragraph::with_text("Findings", CharProps::default());
        continuation.props.page_break_before = Some(true);
        let mut book = document_with_blocks(vec![linked_block("Accompanying notes", BODY_URI), para_block(continuation)]);
        running_links(&mut book);
        let pdf = decoded_book(&tagged_bytes(&book));
        let root = PdfTag::root(&pdf).unwrap();
        assert_eq!(pdf.pages().len(), 2);
        assert_eq!(roles(&body_roots(&root)), ["Div", "P", "Div", "Div", "P", "Div"]);
        let tags = link_nodes(PdfTag(root.0.clone()));
        assert_eq!(tags.len(), 5);
        let mut counts = [0, 0];
        for (page_index, page) in pdf.pages().iter().enumerate() {
            let annotations = page_links(page);
            assert_eq!(annotations.len(), [3, 2][page_index]);
            for annotation in annotations {
                let reference = annotation.object.obj_id().expect("indirect annotation");
                let owners: Vec<_> = tags.iter().filter(|tag| link_annotations(tag).iter().any(|item| item.obj_id() == Some(reference))).collect();
                assert_eq!(owners.len(), 1);
                let parent = PdfTag(annotation.tag(&root.0).expect("missing StructParent in ParentTree"));
                assert_eq!(parent.0.obj_id(), owners[0].0.obj_id());
                assert_eq!(parent.role(), "Link");
                let content = !owners[0].ids().is_empty();
                assert_eq!(content, annotation.uri().as_deref() == Some(BODY_URI));
                counts[usize::from(content)] += 1;
            }
        }
        assert_eq!(counts, [4, 1]);
    }

    fn tall_first_row(before: Vec<Cell>, after: Vec<Cell>, framed: bool) -> Document {
        let grid = vec![181.; before.len()];
        let first = Row { props: RowProps { height: Some(640.), height_rule: HeightRule::Exact, ..Default::default() }, ..row(before) };
        grid_book(grid, vec![first, row(after)], framed)
    }

    #[test]
    fn split_table_reads_after_preceding_footer_and_following_header() {
        let book = tall_first_row(vec![Cell::with_text("Evening shift")], vec![Cell::with_text("Night shift")], true);
        let pdf = decoded_book(&tagged_bytes(&book));
        assert_eq!(pdf.pages().len(), 2);
        let tree = PdfTag::root(&pdf).unwrap();
        assert_eq!(roles(&body_roots(&tree)), ["Div", "Table", "Div", "Div", "Table", "Div"]);
    }

    fn merged(text: &str, state: VMerge) -> Cell {
        let mut cell = Cell::with_text(text);
        cell.props.vmerge = state;
        cell
    }

    fn continuation() -> Cell {
        merged("", VMerge::Continue)
    }

    fn stock_merge() -> [Vec<Cell>; 2] {
        [vec![merged("Batch", VMerge::Restart), Cell::with_text("Red")], vec![continuation(), Cell::with_text("Green")]]
    }

    fn row_spans(pdf: &hayro_syntax::Pdf) -> Vec<i32> {
        PdfTag::root(pdf).unwrap().every_node().iter().filter_map(|tag| span_attr(tag, b"RowSpan")).collect()
    }

    fn long_cell(lines: usize) -> Cell {
        let mut cell = Cell::with_text("");
        cell.blocks = (1..=lines).map(|n| paragraph(&format!("Sample number {n}"))).collect();
        cell
    }

    fn repeated_header(left: Cell, rows: [Vec<Cell>; 2]) -> hayro_syntax::Pdf {
        let [a, b] = rows;
        let lead = Row { props: RowProps { header: true, ..Default::default() }, ..row(vec![left, Cell::with_text("Stock")]) };
        let late =
            Row { props: RowProps { height: Some(600.), height_rule: HeightRule::Exact, ..Default::default() }, ..row_of(["Day two", "22"], false) };
        let pdf = decoded_book(&tagged_bytes(&grid_book(vec![181.; 2], vec![lead, row(a), row(b), late], true)));
        assert_eq!(pdf.pages().len(), 2);
        pdf
    }

    #[test]
    fn table_rowspans_end_at_tagged_table_segment_boundaries() {
        for framed in [true, false] {
            let [a, b] = stock_merge();
            let pdf = decoded_book(&tagged_bytes(&tall_first_row(a, b, framed)));
            assert_eq!(row_spans(&pdf).is_empty(), framed);
        }
        let all = tall_first_row(
            vec![merged("Section A", VMerge::Restart), merged("Section B", VMerge::Restart)],
            vec![continuation(), continuation()],
            false,
        );
        assert!(!row_spans(&decoded_book(&tagged_bytes(&all))).is_empty());

        let header = repeated_header(Cell::with_text("Supplies"), stock_merge());
        assert!(!row_spans(&header).is_empty());
        let nested = Table { grid: vec![76.; 2], rows: stock_merge().map(row).to_vec(), ..Default::default() };
        let mut containing_cell = Cell::with_text("");
        containing_cell.blocks.insert(0, Arc::new(Block::Grid(nested)));
        let copies = repeated_header(
            containing_cell,
            [vec![Cell::with_text("Rack A"), Cell::with_text("7")], vec![Cell::with_text("Rack B"), Cell::with_text("8")]],
        );
        assert!(row_spans(&copies).len() > 1);

        let spanning = grid_book(
            vec![181.; 2],
            vec![
                row(vec![merged("Enumeration", VMerge::Restart), Cell::with_text("Before")]),
                row(vec![continuation(), long_cell(127)]),
                row(vec![continuation(), Cell::with_text("After")]),
            ],
            true,
        );
        let pdf = decoded_book(&tagged_bytes(&spanning));
        assert!(pdf.pages().len() >= 3);
        assert_eq!(row_spans(&pdf), [2]);
    }

    fn split_row_fixture(column_width: f32, lines: Vec<Row>) -> hayro_syntax::Pdf {
        let pdf = decoded_book(&tagged_bytes(&grid_book(vec![column_width; 3], lines, true)));
        assert_eq!(pdf.pages().len(), 2);
        assert_eq!(sheet_tables(&pdf).len(), 2);
        pdf
    }

    #[test]
    fn continuation_rows_keep_placeholders_for_completed_and_spanning_cells() {
        let repeated = split_row_fixture(
            138.,
            vec![row_of(["Catalog", "Location", "Notes"], true), row(vec![Cell::with_text("007"), Cell::with_text("Hall"), long_cell(50)])],
        );
        let table_parts = sheet_tables(&repeated);
        let continued = table_parts[1].children();
        assert_eq!(continued.len(), 2);
        assert_eq!(roles(&continued[0].children()), ["TH", "TH", "TH"]);
        let cells = continued[1].children();
        assert_eq!(roles(&cells), ["TD", "TD", "TD"]);
        assert_eq!(cells.iter().map(carries_content).collect::<Vec<_>>(), [false, false, true]);

        let vertical = split_row_fixture(
            134.,
            vec![
                row(vec![merged("Hall", VMerge::Restart), Cell::with_text("North"), Cell::with_text("West")]),
                row(vec![continuation(), Cell::with_text("East"), long_cell(50)]),
            ],
        );
        let table_parts = sheet_tables(&vertical);
        let first_sheet = table_parts[0].children();
        assert_eq!(first_sheet.len(), 2);
        assert_eq!(span_attr(&first_sheet[0].children()[0], b"RowSpan"), Some(2));
        assert_eq!(first_sheet[1].children().len(), 2);
        let second_sheet = table_parts[1].children();
        assert_eq!(second_sheet.len(), 1);
        assert_eq!(second_sheet[0].children().iter().map(carries_content).collect::<Vec<_>>(), [false, false, true]);

        let mut wide = Cell::with_text("Wide description");
        wide.props.span = 2;
        let horizontal = split_row_fixture(128., vec![row(vec![wide, long_cell(50)])]);
        let table_parts = sheet_tables(&horizontal);
        let continued = table_parts[1].children();
        let [wide, active]: [_; 2] = continued[0].children().try_into().unwrap_or_else(|_| panic!("merged column and continuing column"));
        assert_eq!(span_attr(&wide, b"ColSpan"), Some(2));
        assert!(!carries_content(&wide));
        assert!(carries_content(&active));
    }

    #[test]
    fn adjacent_cells_with_equal_uris_keep_separate_struct_parents_and_mcids() {
        let cell = |text, alignment| {
            let mut linked = Paragraph::with_text(text, CharProps { link: Some(BODY_URI.into()), ..Default::default() });
            linked.props.align = alignment;
            Cell { blocks: vec![para_block(linked)], ..Cell::empty() }
        };
        for (visual_rtl, left_align) in [(true, None), (false, Some(Align::Right))] {
            let table = Table {
                props: TableProps { bidi_visual: visual_rtl, cell_margins: Some([0., 5.4, 0., 5.4]), ..Default::default() },
                grid: vec![118., 125.],
                rows: vec![row(vec![cell("North", left_align), cell("South", None)])],
                ..Default::default()
            };
            let book = document_with_blocks(vec![Arc::new(Block::Grid(table))]);
            let pdf = decoded_book(&tagged_bytes(&book));
            let links = page_links(&pdf.pages()[0]);
            assert_eq!(links.len(), 2, "RTL={visual_rtl}");
            let ids: Vec<_> = links.iter().map(|link| link.object.obj_id().unwrap()).collect();
            let table = sheet_tables(&pdf).pop().unwrap();
            let rows = table.children();
            let cells = rows[0].children();
            assert_eq!(roles(&cells), ["TD", "TD"]);
            let parents: Vec<_> = cells
                .into_iter()
                .map(|cell| {
                    let [link]: [_; 1] = link_nodes(cell).try_into().unwrap_or_else(|_| panic!("one link structure in each cell"));
                    assert!(!link.ids().is_empty());
                    let references = link_annotations(&link);
                    references[0].obj_id().unwrap()
                })
                .collect();
            assert_ne!(parents[0], parents[1]);
            assert!(parents.iter().all(|id| ids.contains(id)));
        }
    }

    #[test]
    fn split_heading_preserves_one_h1_and_reads_links_in_page_order() {
        let mut headline = Paragraph::with_text("Contents\u{c}Figures", CharProps { link: Some(BODY_URI.into()), ..Default::default() });
        headline.props.outline_level = Some(0);
        let mut document = document_with_blocks(vec![para_block(headline)]);
        running_links(&mut document);
        let pdf = decoded_book(&tagged_bytes(&document));
        assert_eq!(pdf.pages().len(), 2);
        assert_eq!(heading_one_tags(&pdf), 1);
        let mut expected = Vec::new();
        for sheet in pdf.pages().iter() {
            let annotations = page_links(sheet);
            assert_eq!(annotations.len(), 3);
            assert_eq!(annotations.iter().filter_map(PdfLink::uri).collect::<Vec<_>>(), [HEAD_URI, FOOT_URI, BODY_URI]);
            for reader_order in [0, 2, 1] {
                expected.push(annotations[reader_order].object.obj_id().unwrap());
            }
        }
        let actual: Vec<_> =
            link_nodes(PdfTag::root(&pdf).unwrap()).iter().flat_map(link_annotations).map(|annotation| annotation.obj_id().unwrap()).collect();
        assert_eq!(actual, expected);
    }
}

fn lao_document(text: &str) -> Document {
    let mut document = Document::from_text(text);
    Arc::make_mut(&mut document.styles).default_chr.font = Some("Noto Sans Lao".into());
    document
}

fn canonical_pages(pages: Vec<String>) -> String {
    let text = pages.join("");
    for ch in text.chars() {
        assert!(ch >= ' ' && ch != '\u{fffd}', "invalid code point {ch:?} in {text:?}");
    }
    text.trim().to_owned()
}

#[test]
fn thai_and_lao_pdf_text_recovers_composite_vowels_without_duplication() {
    let _registration = skaf_docs_fonts::FontDb::global()
        .register_embedded_fonts(vec![(include_bytes!("../tests/fixtures/NotoSansLao.ttf").to_vec(), "Noto Sans Lao".into())]);
    // Check both the accessibility text and individual glyph mappings.
    let cases: [(fn(&str) -> Document, &str, Option<&str>); 5] = [
        (Document::from_text, "ห้อง ก๋วยเตี๋ยว น้ำ ที่นี่", Some("ห้อง ก๋วยเตี๋ยว น\u{0e49}\u{0e4d}\u{0e32} ที่นี่")),
        (Document::from_text, "นำ น้ำ", Some("น\u{0e4d}\u{0e32} น\u{0e49}\u{0e4d}\u{0e32}")),
        (Document::from_text, "ทำงาน น้ำตา", Some("ท\u{0e4d}างาน น\u{0e49}\u{0e4d}\u{0e32}ตา")),
        (lao_document, "ສະບາຍດີ ນ້ຳດື່ມ", Some("ສະບາຍດີ ນ\u{0ec9}\u{0ecd}\u{0eb2}ດື່ມ")),
        (lao_document, "ນຳ ນ້ຳ", None),
    ];
    for (document, original, expected) in cases {
        let data = export(&document(original), &PdfOptions::default()).unwrap();
        let actual = canonical_pages(extract_text(&data));
        let cmap = canonical_pages(extract_raw_tounicode_text(&data));
        assert_eq!(actual, original);
        if let Some(expected) = expected {
            // A face can use one SARA AM glyph or separate nasal and vowel
            // glyphs. Only compare these two equivalent ToUnicode spellings.
            let vowels = cmap.replace('\u{0e33}', "\u{0e4d}\u{0e32}").replace('\u{0eb3}', "\u{0ecd}\u{0eb2}");
            assert_eq!(vowels, expected);
        } else {
            assert!(cmap.contains("ນ\u{0ec9}\u{0ecd}\u{0eb2}"));
            for word in cmap.split_whitespace() {
                assert!(word.matches('\u{0ecd}').count() <= 1);
            }
        }
    }
}

#[test]
fn actual_text_covers_thai_footers_and_untagged_pages() {
    let (body, footer) = ("บริษัท จำกัด", "น้ำดื่ม");
    let mut doc = Document::from_text(body);
    let paragraph = Paragraph::with_text(footer, CharProps::default());
    doc.last_section.footers.default = Some(doc.add_part(skaf_docs_model::PartKind::Footer, vec![para_block(paragraph)]));
    for tagged in [true, false] {
        let pdf = export(&doc, &PdfOptions { tagged, ..Default::default() }).unwrap();
        let read = extract_text(&pdf).join("");
        assert!(read.contains(body) && read.contains(footer), "{read:?}");
    }
}

#[test]
fn mixed_direction_runs_keep_word_order_and_devanagari_keeps_logical_clusters() {
    let pieces = ["Hello ", "עברית", " World ", "שלום", " 123"];
    let mut bidi = Paragraph::new();
    bidi.props.bidi = Some(true);
    for piece in pieces {
        bidi.insert_text(bidi.len(), piece, &CharProps::default()).unwrap();
    }
    let mut document = Document::new();
    document.body = vec![para_block(bidi)];
    let bytes = export(&document, &PdfOptions::default()).unwrap();
    assert_eq!(viewer_words(&bytes), ["123", "שלום", "World", "עברית", "Hello"]);

    let from = "किताब दिन हिंदी नमस्ते";
    let doc = Document::from_text(from);
    let bytes = export(&doc, &PdfOptions::default()).unwrap();
    assert_eq!(canonical_pages(extract_text(&bytes)), from);
}

fn catalog_title(pdf: &hayro_syntax::Pdf) -> (Option<bool>, Option<&[u8]>) {
    use hayro_syntax::object::Dict;
    let xref = pdf.xref();
    let catalog = xref.get::<Dict<'_>>(xref.root_id()).unwrap();
    let preferences = catalog.get::<Dict<'_>>(b"ViewerPreferences");
    let show_title = preferences.and_then(|dict| dict.get::<bool>(b"DisplayDocTitle"));
    (show_title, pdf.metadata().title.as_deref())
}

fn previous_cross_refs(bytes: &[u8]) -> Vec<usize> {
    let mut lines = bytes.split(|&byte| byte == b'\n');
    let mut offsets = Vec::new();
    while let Some(line) = lines.next() {
        if line == b"startxref"
            && let Some(number) = lines.next()
        {
            offsets.push(std::str::from_utf8(number).unwrap().trim().parse::<usize>().unwrap());
        }
    }
    offsets
}

#[test]
fn viewer_title_preferences_are_an_incremental_update_for_nonempty_titles_only() {
    let cases = [
        ("Meeting Minutes", None, true),
        ("", Some("Notes from the Chair"), true),
        ("Draft", Some("Final"), true),
        ("", None, false),
        (" \t", None, false),
        ("Previous Draft", Some("  "), false),
        ("Previous Draft", Some(""), false),
    ];
    for compress in [false, true] {
        for (existing, override_title, present) in cases {
            let mut draft = Document::from_text("Content");
            draft.core.title = existing.to_owned();
            let options = PdfOptions { compress, title: override_title.map(str::to_owned), ..Default::default() };
            let payload = export(&draft, &options).unwrap();
            let pdf = decoded_book(&payload);
            let (display_title, info) = catalog_title(&pdf);
            assert_eq!(pdf.pages().len(), 1);
            let refs = previous_cross_refs(&payload);
            let raw = String::from_utf8_lossy(&payload);
            if present {
                assert!(info.is_some_and(|title| !title.is_empty()));
                assert_eq!(display_title, Some(true));
                assert_eq!(refs.len(), 2);
                for &offset in &refs {
                    assert!(payload[offset..].starts_with(b"xref"));
                }
                assert!(String::from_utf8_lossy(&payload[refs[1]..]).contains(&format!("/Prev {}", refs[0])));
                assert!(raw.contains("/DisplayDocTitle true"));
            } else {
                assert_eq!(info, None);
                assert_eq!(display_title, None);
                assert_eq!(refs.len(), 1);
                assert!(!raw.contains("DisplayDocTitle"));
            }
        }
    }
}

#[test]
fn viewer_title_update_is_idempotent_and_ignores_incomplete_streams() {
    let mut doc = Document::from_text("Document body");
    doc.core.title = "A pencil inventory".into();
    let pdf = export(&doc, &PdfOptions::default()).unwrap();
    let apply = |bytes: &[u8]| crate::viewer_prefs::apply(bytes.to_vec(), true, std::iter::empty()).unwrap();
    assert_eq!(apply(&pdf), pdf);
    for invalid in [b"".as_slice(), b"startxref", b"%PDF-1.7\nstartxref\n90000\n%%EOF", &pdf[..10], &pdf[..pdf.len() / 2], &pdf[..pdf.len() - 3]] {
        assert_eq!(apply(invalid), invalid);
    }
}
