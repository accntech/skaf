//! Regression checks for shared image caching, sampled pixels, and stroked paths.

use std::sync::{Arc, Barrier};

use image::DynamicImage;
use skaf_docs_geom::Rect;
use skaf_docs_layout::display::{Draw, Stroke};
use skaf_docs_layout::{DocLayout, LayoutCache, LayoutOptions, layout};
use skaf_docs_model::para::InlineObject;
use skaf_docs_model::picfx::PicFx;
use skaf_docs_model::props::Rgb;
use skaf_docs_model::{Document, Paragraph, PartKind, para_block};

use super::{CACHE_BYTES, MediaCache, RenderOptions, decode_pixmap, premul_pixmap, render_area, render_items, render_page, wave_path};
use crate::media::{DecodeTrace, pixmap_for, premul_image};

#[test]
fn decoded_images_follow_source_allocation_lifetime() {
    let mut cache = MediaCache::default();
    let data = Arc::new(vec![77, 31, 165]);
    let same_bytes = Arc::new((*data).clone());
    cache.insert("diagram", &data, Some(59), 32);
    cache.insert("bad-image", &data, None, 0);
    assert_eq!(cache.get("diagram", &data), Some(Some(59)));
    assert_eq!(cache.get("bad-image", &data), Some(None));
    assert_eq!(cache.get("diagram", &same_bytes), None);
    assert_eq!(Arc::strong_count(&data), 1);
    assert_eq!(cache.bytes, 32);
    drop(data);
    assert_eq!(cache.get("diagram", &same_bytes), None);
}

#[test]
fn byte_budget_prunes_dead_and_then_least_recently_used_entries() {
    assert_eq!(CACHE_BYTES, 128 * 1024 * 1024);
    let mut cache = MediaCache::default();
    let live = Arc::new(vec![111]);
    let dead = Arc::new(vec![222]);
    let unit = CACHE_BYTES / 5;
    cache.insert("retained", &live, 'r', unit * 2);
    cache.insert("expired", &dead, 'x', unit * 2);
    cache.insert("least-used", &live, 'l', unit);
    drop(dead);
    assert_eq!(cache.get("retained", &live), Some('r'));
    cache.insert("recent", &live, 'n', unit * 2);
    assert_eq!(cache.get("least-used", &live), Some('l'));
    assert_eq!(cache.get("retained", &live), Some('r'));
    cache.insert("current", &live, 'c', unit * 2);
    assert_eq!(cache.get("recent", &live), None);
    assert_eq!(cache.get("retained", &live), Some('r'));
    assert_eq!(cache.get("current", &live), Some('c'));
    cache.insert("too-large", &live, 'b', CACHE_BYTES + 1);
    assert_eq!(cache.get("too-large", &live), None);
    assert!(cache.bytes <= CACHE_BYTES);
}

#[test]
fn failure_cache_accounts_for_decoded_size_even_when_source_is_large() {
    let large = Arc::new(vec![0_u8; CACHE_BYTES + 1]);
    let mut cache = MediaCache::<Option<u8>>::default();
    cache.insert("damaged", &large, None, 0);
    assert_eq!(cache.get("damaged", &large), Some(None));
    assert_eq!(cache.bytes, 0);
}

#[test]
fn waves_produce_curves_at_ordinary_coordinates_and_end_at_hostile_lengths() {
    let segments = |a, b: (f64, f64), c: (f64, f64)| wave_path(b.0, b.1, c.0, c.1, a).elements().len();
    for target in [(80.0, 0.0), (0.0, 80.0)] {
        assert!(segments(0.8, (0.0, 0.0), target) > 10);
    }
    assert!(segments(1.0, (1e20, 10.0), (3e20, 10.0)) < 3);
    assert!(segments(1.0, (0.0, 0.0), (2e20, 0.0)) <= 20_100);
}

#[test]
fn double_and_triple_lines_have_separate_stroke_runs() {
    let range = Rect::new(0.0, 0.0, 24.0, 24.0);
    for (stroke, expected_runs) in [(Stroke::Triple, 3), (Stroke::Double, 2)] {
        for vertical in [false, true] {
            let ((x0, y0), (x1, y1)) = if vertical { ((12.0, 3.0), (12.0, 21.0)) } else { ((3.0, 12.0), (21.0, 12.0)) };
            let line = Draw::Line { x0, y0, x1, y1, width: 1.2, alpha: 1.0, stroke, color: Rgb::BLACK, text_bg: None };
            let image = render_items(&Document::new(), &[line], range, 6.0, &RenderOptions::default());
            let covered = |j| if vertical { image.pixel(j, 72)[3] > 128 } else { image.pixel(72, j)[3] > 128 };
            let transitions = (1..image.width()).filter(|&j| covered(j) && !covered(j - 1)).count();
            assert_eq!(transitions, expected_runs);
        }
    }
}

fn place(doc: &mut Document, name: String, bytes: Vec<u8>) -> Arc<Vec<u8>> {
    let allocation = Arc::new(bytes);
    doc.media.insert(name, Arc::clone(&allocation));
    allocation
}

fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for y in 0..height {
        for x in 0..width {
            pixels.extend([(x / 9 + y / 13) as u8, (y / 17) as u8, ((x / 16) ^ (y / 11)) as u8]);
        }
    }
    skaf_docs_geom::picture::encode_jpeg(&pixels, width, height, 83).expect("fixture JPEG")
}

fn labelled_jpeg(jpeg: &[u8], label: u8) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(jpeg.len() + 6);
    bytes.extend_from_slice(&jpeg[..2]);
    bytes.extend_from_slice(&[255, 254, 0, 4, b'V', label]);
    bytes.extend_from_slice(&jpeg[2..]);
    bytes
}

fn picture(key: String, size: [f32; 2], crop: [f32; 4]) -> InlineObject {
    let [w, h] = size;
    InlineObject::Image { media: key, w, h, alt: String::new(), float: Default::default(), crop, fx: PicFx::default(), ole: None }
}

fn picture_paragraph(objects: impl IntoIterator<Item = InlineObject>) -> Arc<skaf_docs_model::Block> {
    let props = Default::default();
    let mut paragraph = Paragraph::new();
    objects.into_iter().for_each(|item| paragraph.push_object(item, &props));
    para_block(paragraph)
}

fn layout_doc(doc: &Document) -> DocLayout {
    let mut isolated = LayoutCache::default();
    layout(doc, &mut isolated, &LayoutOptions::default())
}

#[test]
fn zooming_out_and_back_reuses_photos_while_full_decodes_exceed_the_cache() {
    let (wide, odd) = (jpeg(4096, 2656), jpeg(4103, 2657));
    let mut doc = Document::new();
    let mut images = Vec::new();
    for slot in 0..7 {
        let key = format!("cache-zoom-{slot}.jpg");
        let bytes = labelled_jpeg(if slot == 0 { &odd } else { &wide }, slot);
        images.push(place(&mut doc, key.clone(), bytes));
        doc.body.push(picture_paragraph([picture(key, [454.0, 479.0], [0.0; 4])]));
    }
    let result = layout_doc(&doc);
    assert!(result.pages.len() >= images.len());
    let traces: Vec<_> = images.iter().map(DecodeTrace::watch).collect();
    let options = RenderOptions::default();
    for scale in [1.0, 0.5, 1.0, 0.5] {
        for page in &result.pages {
            let _ = render_page(&doc, page, scale, &options);
        }
        for trace in &traces {
            assert_eq!(trace.total(), 1, "scale {scale}");
        }
    }
}

#[test]
fn concurrent_page_and_region_renders_share_the_header_decode() {
    let mut doc = Document::from_text(&"shared header example\n".repeat(330));
    let name = "header-shared-cache.jpg".to_owned();
    let bytes = place(&mut doc, name.clone(), jpeg(3221, 1901));
    let objects = picture_paragraph([picture(name, [214.0, 145.0], [0.0; 4])]);
    let header = doc.add_part(PartKind::Header, vec![objects]);
    doc.last_section.headers.default = Some(header);
    let rendered = layout_doc(&doc);
    let gate = Barrier::new(5);
    let trace = DecodeTrace::watch(&bytes);
    let options = RenderOptions::default();
    std::thread::scope(|threads| {
        for page in &rendered.pages[..4] {
            threads.spawn(|| {
                gate.wait();
                render_page(&doc, page, 1.0, &options)
            });
        }
        threads.spawn(|| {
            gate.wait();
            render_area(&doc, &rendered.pages[0], Rect::new(0.0, 0.0, 415.0, 260.0), 1.0, &options)
        });
    });
    assert_eq!(trace.total(), 1);
}

#[test]
fn preloads_match_the_crop_and_scale_used_at_draw_time() {
    let mut doc = Document::new();
    let jpeg = jpeg(1753, 1204);
    let mut pictures = Vec::new();
    let mut checks = Vec::new();
    for (i, crop) in [[0.0; 4], [0.18, 0.0, 0.22, 0.0], [0.0, 0.21, 0.0, 0.24], [0.15; 4]].into_iter().enumerate() {
        let key = format!("prefetch-{i}.jpg");
        let source = place(&mut doc, key.clone(), labelled_jpeg(&jpeg, i as u8));
        checks.push(source);
        pictures.push(picture(key, [99.0, 62.0], crop));
    }
    let traces: Vec<_> = checks.iter().map(DecodeTrace::watch).collect();
    doc.body = vec![picture_paragraph(pictures)];
    render_page(&doc, &layout_doc(&doc).pages[0], 1.625, &RenderOptions::default());
    let uses_workers = std::thread::available_parallelism().is_ok_and(|n| n.get() > 1);
    for trace in traces {
        assert_eq!(trace.total(), 1);
        if uses_workers {
            assert_eq!(trace.here(), 0);
        }
    }
}

#[test]
fn raster_cache_keeps_source_resolution_until_both_needed_sides_shrink() {
    let fixture = image::RgbaImage::from_fn(80, 52, |x, y| image::Rgba([x as u8, (x ^ y) as u8, (x + y) as u8, (x * 11) as u8]));
    let png = skaf_docs_geom::picture::encode_png(&fixture.into()).expect("fixture PNG");
    let source = decode_pixmap(&png).expect("source pixmap");
    let mut doc = Document::new();
    let key = "resolution.png";
    place(&mut doc, key.into(), png);
    for need in [(80.0, 52.0), (40.0, 52.0), (80.0, 17.0), (160.0, 104.0)] {
        let result = pixmap_for(&doc, key, PicFx::default(), need).expect("cached pixmap");
        assert_eq!((result.width(), result.height()), (80, 52));
        assert_eq!(result.data_as_u8_slice(), source.data_as_u8_slice());
    }
    for need in [(37.0, 26.0), (19.0, 12.0)] {
        let scaled = pixmap_for(&doc, key, PicFx::default(), need).expect("scaled pixmap");
        let (w, h) = (f64::from(scaled.width()), f64::from(scaled.height()));
        assert!(w >= need.0 && h >= need.1 && w < 80.0 && w < 2.0 * need.0 + 1.0);
    }
}

#[test]
fn reduction_integrates_all_pixels_in_each_four_by_four_block() {
    let source = image::RgbImage::from_fn(400, 112, |x, y| if (x + y) % 4 == 0 { image::Rgb([255; 3]) } else { image::Rgb([0; 3]) });
    let png = skaf_docs_geom::picture::encode_png(&source.into()).expect("fixture PNG");
    let mut doc = Document::new();
    let key = "subsample-average".to_owned();
    place(&mut doc, key.clone(), png);
    let rect = Rect::new(0.0, 0.0, 100.0, 28.0);
    let picture =
        Draw::Image { rect, media: key, link: None, crop: [0.0; 4], alpha: 1.0, alt: String::new(), fx: PicFx::default(), decorative: false };
    let raster = render_items(&doc, &[picture], rect, 1.0, &RenderOptions::default());
    for (y, scan) in raster.pixels.as_chunks::<400>().0.iter().enumerate().skip(1).take(26) {
        for (x, pixel) in scan.as_chunks::<4>().0.iter().enumerate().skip(1).take(98) {
            assert!(pixel[0].abs_diff(64) <= 1, "({x},{y}) = {pixel:?}");
        }
    }
}

#[test]
fn premultiply_uses_identical_rounding_for_every_decoded_pixel_layout() {
    const SIZE: (u32, u32) = (23, 5);
    let (w, h) = SIZE;
    let pixel = |x, y| [233 + x * 7, x * 31 + y * 9, 7 + y * 81, x * 17 + y * 45].map(|v| v as u8);
    let cases = [
        DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
            let [r, g, b, _] = pixel(x, y);
            image::Rgb([r, g, b])
        })),
        DynamicImage::ImageRgba8(image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(pixel(x, y)))),
        DynamicImage::ImageLuma8(image::GrayImage::from_fn(w, h, |x, y| image::Luma([pixel(x, y)[0]]))),
        DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_fn(w, h, |x, y| {
            let [r, _, _, a] = pixel(x, y);
            image::LumaA([r, a])
        })),
        DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(w, h, |x, y| image::Rgba(pixel(x, y).map(|v| u16::from(v) * 257)))),
    ];
    for fx in [PicFx::default(), PicFx::new(31_000, -24_000, 0)] {
        for bitmap in &cases {
            let mut reference = bitmap.to_rgba8();
            fx.apply_rgba(&mut reference);
            let manual = premul_pixmap(w, h, reference.as_raw()).expect("premultiplied fixture");
            let fused = premul_image(bitmap.clone(), fx).expect("fused conversion");
            assert_eq!(fused.data_as_u8_slice(), manual.data_as_u8_slice(), "{:?}", bitmap.color());
        }
    }
}

#[test]
fn page_border_triple_has_three_closed_orange_corners_with_clear_gaps() {
    use skaf_docs_model::props::{Border, BorderStyle, Borders};
    let mut doc = Document::new();
    doc.last_section.page_border_settings.from_page = true;
    doc.last_section.page_borders =
        Some(Borders::box_(Border { style: BorderStyle::Triple, color: Some(Rgb(237, 125, 49)), metrics: From::from((3., 24.)) }));
    let plan = layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default());
    let page = &plan.pages[0];
    for x in [24., page.w - 24.] {
        for y in [24., page.h - 24.] {
            let area = Rect::new(x - 10., y - 10., 20., 20.);
            let image = render_area(&doc, page, area, 10., &RenderOptions::default());
            for i in [46, 100, 154] {
                let j = if (x == 24.) == (y == 24.) { i } else { 200 - i };
                assert_eq!(image.pixel(i, j), [237, 125, 49, 255], "corner at {x}, {y}");
            }
            for i in [73, 127] {
                let j = if (x == 24.) == (y == 24.) { i } else { 200 - i };
                assert_eq!(image.pixel(i, j), [255; 4], "gap at {x}, {y}");
            }
        }
    }
}

#[test]
fn page_border_patterns_reach_the_last_corner_even_when_a_dash_ends_early() {
    use BorderStyle::{DashSmallGap, Dashed, DotDash, DotDotDash, Dotted, Wave};
    use skaf_docs_model::props::{Border, BorderStyle, Borders};
    let mut doc = Document::new();
    doc.last_section.page_border_settings.from_page = true;
    doc.last_section.page_w = 160.;
    doc.last_section.page_h = 190.;
    for style in [Dashed, DashSmallGap, Dotted, DotDash, DotDotDash, Wave] {
        doc.last_section.page_borders = Some(Borders::box_(Border { style, color: None, metrics: From::from((3., 24.)) }));
        let plan = layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default());
        let page = &plan.pages[0];
        let area = Rect::new(page.w - 26., page.h - 26., 4., 4.);
        let image = render_area(&doc, page, area, 8., &RenderOptions::default());
        assert_eq!(image.pixel(16, 16), [0, 0, 0, 255], "{style:?}");
    }
}

#[test]
fn page_art_draws_continuous_miters_at_every_corner() {
    use skaf_docs_model::{
        props::{Border, Borders},
        section::PageBorderArt,
    };
    let mut doc = Document::new();
    let sec = &mut doc.last_section;
    sec.page_w = 170.5;
    sec.page_h = 202.25;
    sec.page_border_settings.from_page = true;
    sec.page_borders = Some(Borders::box_(Border::single(20.).with_spacing(20.)));
    for fx in &mut sec.page_border_settings.effects {
        fx.art = PageBorderArt::from_ooxml("basicBlackDashes");
    }
    let plan = layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default());
    let page = &plan.pages[0];
    for (x, h) in [(20., 1.), (page.w - 20., -1.)] {
        for (y, v) in [(20., 1.), (page.h - 20., -1.)] {
            let img = render_area(&doc, page, Rect::new(x - 16., y - 16., 32., 32.), 5., &RenderOptions::default());
            for d in 0..32 {
                let a = (80. + d as f32 * h) as u32;
                let b = (80. + d as f32 * v) as u32;
                assert_eq!(img.pixel(a, 80), [0, 0, 0, 255], "horizontal ({x},{y}) at {d}");
                assert_eq!(img.pixel(80, b), [0, 0, 0, 255], "vertical ({x},{y}) at {d}");
            }
        }
    }
}
