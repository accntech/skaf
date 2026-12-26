//! File adapters and preparation for print, PDF and raster export.
use crate::{
    io::{self, ExportOptions},
    strict,
};
use skaf_docs_layout::{DocLayout, LayoutCache, LayoutOptions, StrictOutput};
use skaf_docs_model::{Document, Rgb, SectionProps, chart::ChartType, graphic::GraphicKind, para::InlineObject};
use skaf_docs_render::RenderOptions;
use std::{borrow::Cow, sync::Arc};

pub fn open(ext: &str, bytes: &[u8], page: &SectionProps) -> Option<Result<Document, String>> {
    let opened = match ext {
        "doc" | "dot" => skaf_docs_docbin::read(bytes).map_err(|err| err.to_string()),
        "xml" => skaf_docs_docx::read_xml(bytes).map_err(|err| err.to_string()),
        "docm" | "docx" | "dotm" | "dotx" => io::read_docx(bytes, None).map_err(|err| err.to_string()),
        _ => skaf_docs_formats::import_on(ext, bytes, page)?.map(|mut doc| {
            let fixed_sizes = matches!(ext, "odt" | "ott" | "fodt");
            if !fixed_sizes {
                io::fit_pictures(&mut doc);
            }
            draw_charts(&mut doc, fixed_sizes);
            doc
        }),
    };
    Some(opened)
}

const GROUP_LIMIT: usize = 16;

fn pending(item: &InlineObject, remaining: usize) -> bool {
    match item {
        InlineObject::Group { children, .. } if remaining > 0 => children.iter().any(|child| pending(&child.obj, remaining - 1)),
        InlineObject::Graphic { graphic, .. } => graphic.items.is_empty() && graphic.chart.is_some(),
        _ => false,
    }
}

fn populate(item: &mut InlineObject, theme: &[Rgb], odf: bool, remaining: usize) {
    match item {
        InlineObject::Group { children, .. } if remaining > 0 => {
            for child in children {
                populate(&mut child.obj, theme, odf, remaining - 1);
            }
        }
        InlineObject::Graphic { graphic, w, h, .. } if graphic.items.is_empty() => {
            let Some(mut spec) = graphic.chart.as_deref().cloned() else { return };
            // ODF scatter series rely on visible markers. Apply this to
            // the one owned chart that will be given to the renderer.
            if odf && spec.kind == ChartType::Scatter {
                for series in &mut spec.series {
                    series.no_line = true;
                    if series.markers == Some(false) {
                        series.markers = None;
                    }
                }
            }
            let mut drawing = crate::cmd::chart::chart_graphic(spec, theme, *w, *h);
            drawing.source = graphic.source.clone();
            *graphic = Arc::new(drawing);
        }
        _ => {}
    }
}

pub(crate) fn draw_charts(doc: &mut Document, odf: bool) {
    let theme = doc.settings.theme_colors.clone();
    doc.fill_objects(&|obj| pending(obj, GROUP_LIMIT), &mut |obj| populate(obj, &theme, odf, GROUP_LIMIT));
}

pub fn save(ext: &str, doc: &Document, opts: &ExportOptions) -> Option<Result<Vec<u8>, String>> {
    let result = match ext {
        "pdf" => export_pdf(doc, opts, |_| {}),
        "png" => render_png(doc, 0, 2., opts),
        "xml" => {
            let writer = if opts.word2003 { skaf_docs_docx::write_wordml2003 } else { skaf_docs_docx::write_flat };
            writer(doc).map_err(|err| err.to_string())
        }
        _ => {
            if let Some(kind) = skaf_docs_docx::Flavor::from_ext(ext) {
                let write = if opts.flatten_radio_controls { skaf_docs_docx::write_as_flattening_radios } else { skaf_docs_docx::write_as };
                write(doc, kind).map_err(|err| err.to_string())
            } else {
                let source = match ext {
                    "html" | "htm" | "rtf" | "xhtml" => chart_images(doc),
                    _ => Cow::Borrowed(doc),
                };
                let flags = skaf_docs_formats::ExportOptions { comments: opts.comments && opts.markup };
                return skaf_docs_formats::export_with(ext, &source, &flags);
            }
        }
    };
    Some(result)
}

fn raster_candidate(item: &InlineObject) -> bool {
    let InlineObject::Graphic { graphic, float, w, h, .. } = item else { return false };
    !float.hidden && graphic.kind == GraphicKind::Chart && !graphic.items.is_empty() && [*w, *h].iter().all(|side| side.is_finite() && *side > 0.)
}

fn chart_images(original: &Document) -> Cow<'_, Document> {
    if !original.has_inline_object(raster_candidate) {
        return Cow::Borrowed(original);
    }
    let mut copy = original.clone();
    let mut resources = Document::new();
    std::mem::swap(&mut copy.media, &mut resources.media);
    let options = RenderOptions::default();
    copy.objects_mut(&raster_candidate, &mut |obj| {
        let InlineObject::Graphic { w, h, alt, float, graphic } = obj else { return };
        let bounds = skaf_docs_geom::Rect::new(0., 0., *w, *h);
        let draw = skaf_docs_layout::display::graphic_draws(original, graphic, bounds, 1.);
        let density = (1024.0 / w.max(*h)).min(2.0);
        let bytes = skaf_docs_render::render_items(original, &draw, bounds, density, &options).into_png();
        if bytes.is_empty() {
            return;
        }
        *obj = InlineObject::Image {
            alt: std::mem::take(alt),
            float: std::mem::take(float),
            w: *w,
            h: *h,
            media: resources.add_media(bytes, "png"),
            ole: None,
            fx: Default::default(),
            crop: [0.; 4],
        };
    });
    copy.media = resources.media;
    Cow::Owned(copy)
}

fn prepare_pdf(mut source: Cow<'_, Document>) -> Cow<'_, Document> {
    if !skaf_docs_pdf::reads_as_date(&source.core.created) {
        source.to_mut().core.created = crate::cmd::saved_iso();
    }
    source
}

pub(crate) fn pdf_document(source: &Document) -> Cow<'_, Document> {
    prepare_pdf(Cow::Borrowed(source))
}

pub(crate) fn export_pdf(doc: &Document, opts: &ExportOptions, inspect: impl FnOnce(&DocLayout)) -> Result<Vec<u8>, String> {
    let source = crate::cmd::references::output_fields(doc).map_or(Cow::Borrowed(doc), Cow::Owned);
    strict::export_pdf(&prepare_pdf(source), opts, inspect)
}

/// Word displays the local wall time in a revision timestamp tagged with Z.
pub(crate) fn word_date(date: &str, zone: impl Fn(u64) -> i64) -> Option<String> {
    let instant = chrono::DateTime::parse_from_rfc3339(date.trim()).ok()?;
    let epoch: u64 = instant.timestamp().try_into().ok()?;
    epoch.checked_add_signed(zone(epoch)).map(crate::cmd::iso_from_unix_secs)
}

pub(crate) fn page_image_options(opts: &ExportOptions) -> RenderOptions {
    let mut display = strict::png_display();
    display.revisions.clone_from(&opts.revisions);
    RenderOptions { display, ..RenderOptions::default() }
}

pub fn render_png(doc: &Document, page: usize, scale: f32, opts: &ExportOptions) -> Result<Vec<u8>, String> {
    let fields = crate::cmd::references::output_fields(doc);
    let source = fields.as_ref().unwrap_or(doc);
    let page_options = LayoutOptions {
        numeral: opts.numeral,
        output_page_refs: true,
        bookmark_error: crate::locale::bookmark_error(),
        comment_balloons: opts.comments && opts.markup,
        hide_marked: opts.revisions.hidden_deletions(),
        ..LayoutOptions::default()
    };
    let pages = skaf_docs_layout::layout(source, &mut LayoutCache::new(), &page_options);
    let Some(selected) = pages.pages.get(page) else { return Err(format!("no page {}", page.saturating_add(1))) };
    let render = page_image_options(opts);
    if opts.strict {
        let issues = strict::strict_report(source, &pages, &render.display, Some(page..=page), StrictOutput::Png);
        if !issues.passed() {
            return Err(issues.refusal());
        }
    }
    Ok(skaf_docs_render::render_page(source, selected, scale, &render).into_png())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use skaf_docs_model::{Paragraph, PartKind, para_block};

    pub(crate) fn new_york(instant: u64) -> i64 {
        match instant {
            1772953200..=1793512799 => -14400,
            _ => -18000,
        }
    }

    #[test]
    fn changes_use_the_offset_at_the_revision_instant() {
        let plus_eight = |_| 28800;
        for s in ["2026-12-18T10:04:01Z", "2026-12-18T18:04:01+08:00"] {
            assert_eq!(word_date(s, plus_eight).as_deref(), Some("2026-12-18T18:04:01Z"));
        }
        for (source, local) in [
            ("2026-01-01T00:12:00Z", "2025-12-31T19:12:00Z"),
            ("2026-03-08T06:59:59Z", "2026-03-08T01:59:59Z"),
            ("2026-03-08T07:00:00Z", "2026-03-08T03:00:00Z"),
            ("2026-11-01T04:38:00Z", "2026-11-01T00:38:00Z"),
            ("2026-11-01T05:38:00Z", "2026-11-01T01:38:00Z"),
            ("2026-11-01T06:38:00Z", "2026-11-01T01:38:00Z"),
            ("2026-11-01T07:38:00Z", "2026-11-01T02:38:00Z"),
        ] {
            assert_eq!(word_date(source, new_york).as_deref(), Some(local));
        }
        for s in ["yesterday", "", "1960-01-01T12:00:00Z", "2024-02-30T00:00:00Z", "2026-02-01", "2026-12-18T10:04:01"] {
            assert!(word_date(s, plus_eight).is_none());
        }
        for offset in [i64::MIN, i64::MAX] {
            let _ = word_date("2001-01-01T00:00:00Z", |_| offset);
        }
        assert!(word_date("9999-12-31T23:59:59Z", plus_eight).is_some());
    }

    #[test]
    fn ordinary_exports_borrow_the_document() {
        let file = Document::from_text("Quarterly report");
        assert!(matches!(chart_images(&file), Cow::Borrowed(_)));
        assert!(render_png(&file, usize::MAX, 1., &ExportOptions::default()).is_err());
    }

    #[test]
    fn printed_header_matches_undimmed_renderer() -> Result<(), String> {
        let mut file = Document::from_text("Body text");
        let mut header = Paragraph::new();
        let bitmap = image::RgbaImage::from_pixel(8, 6, image::Rgba([67, 51, 206, 255]));
        let data = skaf_docs_geom::picture::encode_format(&bitmap.into(), image::ImageFormat::Png).expect("PNG fixture");
        let logo = InlineObject::Image {
            alt: "Logo".into(),
            float: Default::default(),
            media: file.add_media(data, "png"),
            crop: [0.; 4],
            fx: Default::default(),
            ole: None,
            w: 36.,
            h: 27.,
        };
        header.insert_object(0, logo, &Default::default()).map_err(|e| e.to_string())?;
        file.last_section.headers.default = Some(file.add_part(PartKind::Header, vec![para_block(header)]));
        let settings = ExportOptions::default();
        let options = page_image_options(&settings);
        assert!(!options.display.dim_header);
        assert_eq!(settings.revisions, options.display.revisions);
        let expected = render_png(&file, 0, 1., &settings)?;
        let layout = skaf_docs_layout::layout(&file, &mut LayoutCache::new(), &LayoutOptions::default());
        let draw = |opts: &RenderOptions| skaf_docs_render::render_page(&file, &layout.pages[0], 1., opts).to_png();
        assert_eq!(draw(&options), expected);
        assert_ne!(draw(&RenderOptions::default()), expected);
        Ok(())
    }
}
