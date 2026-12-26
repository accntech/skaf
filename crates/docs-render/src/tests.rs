use super::*;
use crate::media::fit_cache;
use skaf_docs_layout::display::page_display;
use skaf_docs_layout::{LayoutCache, LayoutOptions, layout};

mod color_glyphs;

fn body_layout(doc: &Document) -> skaf_docs_layout::DocLayout {
    layout(doc, &mut LayoutCache::default(), &LayoutOptions::default())
}

#[test]
fn text_shading_pixels_and_caret_samples_repeat_the_same_mask() {
    use skaf_docs_model::{
        Pos,
        props::{RunShading, ShadingPattern},
    };
    let mut doc = Document::from_text(&" ".repeat(36));
    let foreground = Rgb(231, 10, 9);
    let paper = Rgb(13, 20, 198);
    doc.settings.page_color = Some(paper);
    let mask = Shading { foreground: Some(foreground), background: None, pattern: ShadingPattern::ThinVerticalStripe };
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, 36), &|value| {
        value.shading = mask.preview();
        value.shading_detail = Some(Arc::new(RunShading { mask, foreground_theme: None, background_theme: None }));
    })
    .unwrap();

    let laid_out = body_layout(&doc);
    let caret = laid_out.caret(&Pos::body(0, 1)).unwrap();
    let y = (caret.top + caret.height * 0.5).floor() as u32 * 2;
    let column = (caret.x / 4.).ceil() as u32 * 8;
    let options = RenderOptions::default();
    let page = &laid_out.pages[0];
    let bitmap = render_page(&doc, page, 2., &options);
    for x in column..column + 8 {
        let target = if x.is_multiple_of(4) { foreground } else { paper };
        let Rgb(r, g, b) = target;
        let sampled = background_at(&doc, page, &options, (x as f32 + 0.5) * 0.5, (y as f32 + 0.5) * 0.5);
        assert_eq!(sampled, target);
        assert_eq!(bitmap.pixel(x, y), [r, g, b, 255]);
    }
}

fn sample_colors(raster: &Rendered, below: u8) -> Option<([u32; 2], [u32; 2])> {
    let mut painted = image_pixels(raster).filter(|&(_, _, pixel)| pixel[0] < below);
    let (x, y, _) = painted.next()?;
    Some(painted.fold(([x, y], [x, y]), |([left, top], [right, bottom]), (x, y, _)| ([left.min(x), top.min(y)], [right.max(x), bottom.max(y)])))
}

fn patch_metric_font() -> String {
    let mut sfnt = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/SourceSans3-Regular.ttf")).unwrap();
    let title = "Tested Sans 3";
    let plain = "Source Sans 3";
    let mut renamed = 0;
    for encoding in [false, true] {
        let encoded =
            |s: &str| -> Vec<u8> { if encoding { s.encode_utf16().flat_map(|v| v.to_be_bytes()).collect() } else { s.as_bytes().to_vec() } };
        let (before, after) = (encoded(plain), encoded(title));
        let matches = sfnt.windows(before.len()).enumerate().filter(|(_, window)| *window == before).map(|(i, _)| i).collect::<Vec<_>>();
        renamed += matches.len();
        for at in matches {
            sfnt[at..at + after.len()].copy_from_slice(&after);
        }
    }
    assert!(renamed > 0);
    let tables = usize::from(u16::from_be_bytes(sfnt[4..6].try_into().unwrap()));
    let directory = &sfnt[12..12 + tables * 16];
    let find = |tag: &[u8; 4]| {
        directory
            .as_chunks::<16>()
            .0
            .iter()
            .find(|table| &table[..4] == tag)
            .map(|table| u32::from_be_bytes(table[8..12].try_into().unwrap()) as usize)
            .unwrap()
    };
    let units_at = find(b"head") + 18;
    let units = f64::from(u16::from_be_bytes(sfnt[units_at..units_at + 2].try_into().unwrap()));
    let ascent = ((1.815 * units) as i16).to_be_bytes();
    let indexes = [find(b"hhea") + 4, find(b"OS/2") + 68, find(b"OS/2") + 74];
    for offset in indexes {
        sfnt[offset..offset + 2].copy_from_slice(&ascent);
    }
    assert!(FontDb::global().add_font(sfnt) > 0);
    title.to_string()
}

#[test]
fn font_menu_centers_capitals_even_if_the_fonts_ascent_is_two_ems() {
    let name = patch_metric_font();
    let regular = FontDb::global().face(skaf_docs_fonts::FALLBACK_FAMILY, "Regular");
    let tall = FontDb::global().face(&name, "Regular");
    assert_eq!(tall.family, name);
    assert!(tall.ascent > regular.ascent * 1.5);
    let preview = |face| sample_colors(&render_text_line(face, "Mint Display", 13., 244., 22., 2., 2.), 128).unwrap();
    let ([_, top], [_, bottom]) = preview(&regular);
    assert_eq!(preview(&tall), preview(&regular));
    assert!(top > 0 && bottom < 43 && top.abs_diff(43 - bottom) <= 6, "{top} {bottom}");
}

#[test]
fn caret_ink_uses_page_override_highlight_and_dark_paper_colors() {
    use skaf_docs_model::{Pos, props::Highlight};
    let mut doc = Document::from_text("First and more text");
    let caret_background = |doc: &Document, mode: &RenderOptions, offset| {
        let measure = body_layout(doc);
        let cursor = measure.caret_on(&Pos::body(0, offset), 0).unwrap();
        let page = &measure.pages[cursor.page];
        background_at(doc, page, mode, cursor.x, cursor.top + cursor.height * 0.5)
    };
    let light = RenderOptions::default();
    let dark = RenderOptions { appearance: crate::PaperAppearance { dark: true, ..Default::default() }, ..Default::default() };
    assert_eq!(caret_background(&doc, &light, 2), WHITE);
    assert_eq!(caret_background(&doc, &dark, 2), Rgb(51, 51, 51));
    doc.settings.page_color = Some(Rgb(15, 16, 64));
    assert_eq!(caret_background(&doc, &light, 2), Rgb(15, 16, 64));
    doc.settings.page_color = None;
    let page = &body_layout(&doc).pages[0];
    assert_eq!(background_at(&doc, page, &light, f32::NAN, f32::INFINITY), WHITE);
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, 5), &|paint| paint.highlight = Some(Highlight::Black)).unwrap();
    assert_eq!(caret_background(&doc, &light, 2), BLACK);
    assert_eq!(caret_background(&doc, &light, 9), WHITE);
}

#[test]
fn caret_paint_samples_only_the_filled_ellipse_silhouette() {
    let drawing = Draw::Shape {
        rect: DocRect::new(40., 60., 200., 100.),
        kind: ShapeKind::Ellipse,
        fill: Some(Paint::solid(BLACK)),
        stroke: None,
        stroke_width: 0.,
        effects: Default::default(),
        corner: None,
        dash: vec![],
        cap: LineCap::Flat,
    };
    let state = RenderOptions::default();
    for (location, expected) in [((140., 110.), [0.; 3]), ((41., 61.), [255.; 3]), ((20., 20.), [255.; 3])] {
        let mut current = [255.; 3];
        blend_backgrounds(std::slice::from_ref(&drawing), DocPoint::new(location.0, location.1), &state, &mut current, 0);
        assert_eq!(current, expected);
    }
}

#[test]
fn ordinary_pages_render_text_inside_letter_paper() {
    let doc = Document::from_text("Painted page at actual size");
    let result = snapshot(&doc, &RenderOptions::default(), 1.);
    assert_eq!((result.width(), result.height()), (612, 792));
    assert_eq!(result.pixel(5, 5), [255; 4]);
    assert!(image_pixels(&result).filter(|&(x, y, px)| (72..300).contains(&x) && (72..100).contains(&y) && px[0] < 128).count() > 30);
    assert!(!result.to_png().is_empty());
}

#[test]
fn vertical_table_directions_draw_text_along_the_height() {
    use skaf_docs_model::{Block, Paragraph, Path, StoryRef, Table, para_block, props::TextDirection};
    for (direction, vertical) in [(TextDirection::Horizontal, false), (TextDirection::Down, true), (TextDirection::Up, true)] {
        let mut doc = Document::from_text("Start\nFinish");
        let mut table = Table::new(1, 2, 400.);
        let cell = &mut table.rows[0].cells[0];
        cell.blocks = vec![para_block(Paragraph::with_text("HHHHHHHHHHHH", Default::default()))];
        cell.props.text_direction = direction;
        doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
        let page = snapshot(&doc, &RenderOptions::default(), 1.);
        let pixels = image_pixels(&page).filter(|&(x, y, rgba)| (80..264).contains(&x) && (140..190).contains(&y) && rgba[0] < 128).count();
        if vertical {
            assert!(pixels > 30, "{pixels}");
        } else {
            assert_eq!(pixels, 0);
        }
    }
}

fn insert_shape(doc: &mut Document, (x, y, w, h): (f32, f32, f32, f32), fill: skaf_docs_model::fill::Fill, effect: ShapeEffects, float: bool) {
    use skaf_docs_model::{
        Pos,
        para::{Float, InlineObject, Wrap},
    };
    let placement = if float { Float { x, y, wrap: Wrap::InFrontOfText, ..Default::default() } } else { Float::default() };
    let shape = InlineObject::Shape {
        kind: ShapeKind::Rectangle,
        w,
        h,
        fill: Some(fill),
        stroke: None,
        stroke_width: 0.,
        float: placement,
        story: None,
        freeform: None,
        effects: effect,
        extra: Default::default(),
    };
    doc.insert_object(&Pos::body(0, 0), shape, &Default::default()).unwrap();
}

#[test]
fn shadow_has_a_direction_while_glow_reaches_both_sides() {
    use skaf_docs_model::{
        effects::{Glow, Shadow},
        fill::Fill,
    };
    let capture = |effect| {
        let mut doc = Document::from_text("");
        insert_shape(&mut doc, (0., 0., 100., 60.), Fill::solid(Rgb(0, 0, 255)), effect, false);
        snapshot(&doc, &RenderOptions::default(), 1.)
    };
    let blue_bounds = |frame: &Rendered| {
        image_pixels(frame)
            .filter(|&(_, _, [r, _, b, _])| r < 40 && b > 200)
            .fold(([u32::MAX; 2], [0; 2]), |([left, top], [right, bottom]), (x, y, _)| ([left.min(x), top.min(y)], [right.max(x), bottom.max(y)]))
    };
    let plain = capture(ShapeEffects::default());
    let ([left, top], [right, bottom]) = blue_bounds(&plain);
    assert!(right - left > 90 && bottom - top > 50);
    let gray_strip = |image: &Rendered, left: u32, right: u32| {
        image_pixels(image)
            .filter(|&(x, y, [r, g, b, _])| (left..right).contains(&x) && (top + 10..bottom).contains(&y) && r < 200 && r == g && r == b)
            .count()
    };
    assert_eq!(gray_strip(&plain, left - 6, left - 2), 0);
    assert_eq!(gray_strip(&plain, right + 2, right + 6), 0);
    let shadow = Shadow { color: BLACK, transparency: 30., blur: 2., distance: 8., angle: 0., rot_with_shape: false };
    let shaded = capture(ShapeEffects { shadow: Some(shadow), ..Default::default() });
    assert_eq!(blue_bounds(&shaded), ([left, top], [right, bottom]));
    assert_eq!(gray_strip(&shaded, left - 6, left - 2), 0);
    assert!(gray_strip(&shaded, right + 2, right + 6) > 100);
    let glowing = capture(ShapeEffects { glow: Some(Glow::new(Rgb(255, 0, 0), 6., 0.)), ..Default::default() });
    for x in [left - 2, right + 2] {
        assert!(matches!(glowing.pixel(x, (top + bottom) / 2), [r, g, _, _] if r > 200 && g < 200));
    }
}

#[test]
fn gradient_axes_and_transparency_are_preserved_through_layout() {
    use skaf_docs_model::{
        fill::{Fill, Gradient, GradientFlip, GradientKind, PathShape},
        wordart::GradStop,
    };
    let gradient = |kind| {
        Fill::Gradient(Arc::new(Gradient {
            kind,
            tile: None,
            rot_with_shape: true,
            flip: GradientFlip::None,
            stops: [BLACK, WHITE].into_iter().enumerate().map(|(n, color)| GradStop { pos: n as f32 * 100., ink: From::from((color, 0.)) }).collect(),
        }))
    };
    let mut page = Document::from_text("");
    let drawings = [
        (0., gradient(GradientKind::Linear { angle: 90., scaled: false })),
        (150., gradient(GradientKind::Path { shape: PathShape::Circle, focus: [50.; 4] })),
        (300., Fill::solid(Rgb(0, 0, 128))),
        (300., Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: WHITE, transparency: 70. })),
    ];
    for (x, paint) in drawings.into_iter().rev() {
        insert_shape(&mut page, (x, 0., 100., 100.), paint, ShapeEffects::default(), true);
    }
    let measured = body_layout(&page);
    let p = &measured.pages[0];
    let view = render_page(&page, p, 1., &RenderOptions::default());
    let rects: Vec<_> = page_display(&page, p, &DisplayOptions::default())
        .iter()
        .filter_map(|item| if let Draw::Shape { rect, .. } = item { Some(*rect) } else { None })
        .collect();
    let until = |range: std::ops::Range<u32>| {
        image_pixels(&view).find(|&(x, y, px)| range.contains(&x) && y < 400 && px[0] < 128).map(|(x, y, _)| (x, y)).unwrap()
    };
    let point = |x: f32, y: f32| view.pixel(x.round() as u32, y.round() as u32);
    if rects.len() == 4 {
        let left = rects.iter().min_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        let circle = rects.iter().find(|r| (r.x - left.x - 150.).abs() < 1.).unwrap();
        let navy = rects.iter().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
        let top = point(left.x + 50., left.y + 10.)[0];
        let bottom = point(left.x + 50., left.y + 90.)[0];
        assert!(top < 80 && bottom > 175);
        let center = point(circle.x + 50., circle.y + 50.)[0];
        let edge = point(circle.x + 4., circle.y + 50.)[0];
        assert!(center.abs_diff(edge) > 90);
        let [r, _, b, _] = point(navy.x + 50., navy.y + 50.);
        assert!((60..120).contains(&r) && (150..230).contains(&b));
    } else {
        // Layout can wrap floating shapes in figures. The first dark band
        // provides the common page-relative origin for all four shapes.
        let (x, y) = until(0..150);
        let top = view.pixel(x + 40, y + 10)[0];
        let bottom = view.pixel(x + 40, y + 90)[0];
        assert!(top.abs_diff(bottom) > 150);
        assert!(view.pixel(x + 200, y + 50)[0].abs_diff(view.pixel(x + 155, y + 50)[0]) > 90);
        let [r, _, b, _] = view.pixel(x + 350, y + 50);
        assert!((60..120).contains(&r) && (150..230).contains(&b));
    }
}

fn solid_quantity(raster: &Rendered, channel: usize) -> u64 {
    raster.pixels.as_chunks::<4>().0.iter().fold(0, |sum, pixel| sum + u64::from(255 - pixel[channel]))
}

fn ink(raster: &Rendered) -> u64 {
    solid_quantity(raster, 0)
}

fn grey(raster: &Rendered) -> usize {
    image_pixels(raster).filter(|&(_, _, [r, _, _, _])| (40..215).contains(&r)).count()
}

fn painted_span(raster: &Rendered) -> ([u32; 2], [u32; 2]) {
    image_pixels(raster)
        .filter(|(_, _, [r, _, _, _])| *r < 250)
        .fold(([u32::MAX; 2], [0; 2]), |([l, t], [r, b]), (x, y, _)| ([x.min(l), y.min(t)], [x.max(r), y.max(b)]))
}

fn bundled_letters(text: &str) -> (Document, skaf_docs_layout::DocLayout) {
    let mut doc = Document::from_text(text);
    let defaults = &mut Arc::make_mut(&mut doc.styles).default_chr;
    defaults.font = Some("Source Sans 3".into());
    defaults.size = Some(12.);
    let measured = layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default());
    (doc, measured)
}

fn flat_capitals() -> (Document, skaf_docs_layout::DocLayout) {
    bundled_letters("THE FILE FIT THE HEFT")
}

#[test]
fn stem_gain_is_bounded_and_applies_only_when_requested() {
    for (pixels, expected) in [(0., 0.), (-5., 0.), (f64::NAN, 0.), (10., 0.121), (30., 0.3), (72., 0.3), (72.5, 0.)] {
        assert!((stem_darkening(pixels) - expected).abs() < 1.0e-9);
    }

    let doc = Document::from_text("The archive's new ledger went out Friday morning.");
    let pages = layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default());
    let screen = |strength| {
        let options = RenderOptions { glyphs: crate::ScreenGlyphs { text_darkening: strength, ..Default::default() }, ..Default::default() };
        ink(&render_page(&doc, &pages.pages[0], 2., &options))
    };
    assert_eq!(RenderOptions::default().glyphs.text_darkening, 0.);
    let [none, slight, standard, strong] = [0., 0.5, 1., 1.5].map(screen);
    assert!(none < slight && slight < standard && standard < strong);
    let ratio = standard as f64 / none as f64;
    assert!((1.08..1.6).contains(&ratio), "{ratio}");
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.] {
        assert_eq!(screen(bad), none);
    }
    for saturated in [50., f32::MAX] {
        assert_eq!(screen(saturated), screen(2.));
    }
}

fn foot_level(raster: &Rendered) -> u8 {
    let (_, [_, bottom]) = painted_span(raster);
    image_pixels(raster).filter(|(_, y, _)| *y == bottom).map(|(_, _, px)| px[0]).min().unwrap_or(255)
}

#[test]
fn whole_pixel_baselines_sharpen_the_feet_without_changing_width_or_weight() {
    let (doc, layout) = flat_capitals();
    let page = &layout.pages[0];
    let snapped_options = RenderOptions { glyphs: crate::ScreenGlyphs { baseline_snap: true, ..Default::default() }, ..Default::default() };
    let mut improved = 0;
    for zoom in [1., 1.25, 1.45, 96. / 72. * 1.45, 2., 2.3] {
        let reference = render_page(&doc, page, zoom, &RenderOptions::default());
        let snapped = render_page(&doc, page, zoom, &snapped_options);
        assert!(foot_level(&snapped) < 16, "zoom {zoom}");
        let cloudy = grey(&reference);
        let crisp = grey(&snapped);
        assert!(crisp <= cloudy, "{zoom} {cloudy} {crisp}");
        improved += usize::from(crisp < cloudy);
        let mass = ink(&reference);
        assert!((mass.abs_diff(ink(&snapped)) as f64) < mass as f64 * 0.02);
        let ([left, top], [right, bottom]) = painted_span(&reference);
        let ([l, t], [r, b]) = painted_span(&snapped);
        assert_eq!((l, r), (left, right));
        assert!(t.abs_diff(top) <= 1 && b.abs_diff(bottom) <= 1);
    }
    assert!(improved >= 3);
    assert!(!RenderOptions::default().glyphs.baseline_snap);
}

#[test]
fn stem_darkening_widens_flat_capitals_without_increasing_height() {
    let (doc, layout) = flat_capitals();
    let page = &layout.pages[0];
    let snap = RenderOptions { glyphs: crate::ScreenGlyphs { baseline_snap: true, ..Default::default() }, ..Default::default() };
    let weighted = RenderOptions { glyphs: crate::ScreenGlyphs { text_darkening: 1., ..snap.clone().glyphs }, ..snap.clone() };
    for zoom in [1., 1.45, 2.] {
        let initial = render_page(&doc, page, zoom, &snap);
        let result = render_page(&doc, page, zoom, &weighted);
        let ([left, top], [right, bottom]) = painted_span(&initial);
        let ([l, t], [r, b]) = painted_span(&result);
        assert_eq!((t, b), (top, bottom));
        assert!((l..l + 2).contains(&left) && (right..right + 2).contains(&r));
        assert!(ink(&result) as f64 > 1.05 * ink(&initial) as f64);
    }
}

#[test]
fn sideways_outline_growth_works_with_both_windings_and_retains_the_hole() {
    let shell = Rect::new(0., 0., 10., 10.).to_path(0.1);
    let hole = Rect::new(3., 3., 7., 7.).to_path(0.1).reverse_subpaths();
    let mut ring = shell;
    ring.extend(hole.elements().iter().copied());
    for orientation in [ring.clone(), ring.reverse_subpaths()] {
        let broader = widened(&orientation, 0.5);
        assert_eq!(broader.bounding_box(), Rect::new(-0.5, 0., 10.5, 10.));
        assert!((broader.area().abs() - 98.).abs() < 1.0e-9);
        assert_eq!(broader.elements().len(), orientation.elements().len());
    }
    let disc = kurbo::Circle::new(Point::ZERO, 5.).to_path(0.001);
    let span = widened(&disc, 0.25).bounding_box();
    assert!((span.width() - 10.5).abs() < 0.02);
    assert!((span.height() - 10.).abs() < 0.02);
    for width in [0., -1., f64::NAN, f64::INFINITY] {
        assert_eq!(widened(&ring, width), ring);
    }
    let zero_area = Line::new((0., 0.), (5., 5.)).to_path(0.1);
    assert_eq!(widened(&zero_area, 0.5), zero_area);
    assert!(widened(&BezPath::new(), 0.5).elements().is_empty());
    let mut repeated = BezPath::new();
    repeated.move_to((1., 1.));
    for _ in 0..50 {
        repeated.line_to((1., 1.));
    }
    repeated.line_to((4., 1.));
    repeated.line_to((4., 5.));
    repeated.close_path();
    assert_eq!(widened(&repeated, 0.5).elements().len(), repeated.elements().len());
    repeated.move_to((f64::NAN, 2.));
    repeated.quad_to((1., f64::INFINITY), (0., 0.));
    assert_eq!(widened(&repeated, 0.5).elements().len(), repeated.elements().len());
}

#[test]
fn subpixel_stripe_order_matches_shifted_grayscale_samples() {
    let doc = Document::from_text("One bench fits beside the shelves. Taller crates stand on the left.");
    let page = &layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default()).pages[0];
    let base = Affine::scale(1.25);
    let make = |shift, stripes| {
        let style = RenderOptions { glyphs: crate::ScreenGlyphs { lcd: stripes, ..Default::default() }, ..Default::default() };
        render_region(&doc, page, 700, 200, Affine::translate((shift, 0.)) * base, &style).pixels
    };
    let grey = make(0., None);
    let rgb = make(0., Some(LcdOrder::Rgb));
    let bgr = make(0., Some(LcdOrder::Bgr));
    let minus = make(-1. / 3., None);
    let plus = make(1. / 3., None);
    let mut sums = [0_u64; 3];
    let mut stripes = 0;
    for (index, pixel) in rgb.as_chunks::<4>().0.iter().enumerate() {
        let p = index * 4;
        let expect = [plus[p], grey[p + 1], minus[p + 2], grey[p + 3]];
        assert_eq!(*pixel, expect);
        assert_eq!(&bgr[p..p + 4], &[expect[2], expect[1], expect[0], expect[3]]);
        stripes += usize::from(pixel[0] != pixel[2]);
        for (sum, sample) in sums.iter_mut().zip(pixel) {
            *sum += u64::from(255 - sample);
        }
    }
    assert!(stripes > 200, "{stripes}");
    let [r, g, b] = sums;
    assert!(g > 0);
    assert!((r.abs_diff(g).max(b.abs_diff(g)) as f64) < g as f64 * 0.01);
    assert_eq!(RenderOptions::default().glyphs.lcd, None);
}

#[test]
fn stripe_antialiasing_only_changes_pixels_around_text() {
    let mode = RenderOptions { glyphs: crate::ScreenGlyphs { lcd: Some(LcdOrder::Rgb), ..Default::default() }, ..Default::default() };
    let mut blank = Document::new();
    blank.settings.page_color = Some(Rgb(31, 90, 164));
    assert_eq!(snapshot(&blank, &mode, 0.5).pixels, snapshot(&blank, &RenderOptions::default(), 0.5).pixels);

    let mut doc = Document::from_text("Read this paragraph on colored paper.");
    doc.settings.page_color = Some(Rgb(255, 240, 190));
    let reference = snapshot(&doc, &RenderOptions::default(), 1.25);
    let pixels = snapshot(&doc, &mode, 1.25);
    let paper = reference.pixel(0, 0);
    let ([left, top], [right, bottom]) = image_pixels(&reference)
        .filter(|&(_, _, pixel)| pixel != paper)
        .fold(([u32::MAX; 2], [0; 2]), |([l, t], [r, b]), (x, y, _)| ([x.min(l), y.min(t)], [x.max(r), y.max(b)]));
    let mut differing = 0;
    for (x, y, pixel) in image_pixels(&pixels) {
        if reference.pixel(x, y) != pixel {
            assert!((top..=bottom).contains(&y));
            assert!((left.saturating_sub(1)..=right + 1).contains(&x));
            differing += 1;
        }
    }
    assert!(differing > 50);
}

#[test]
fn premultiplied_stripes_never_exceed_alpha_and_ignore_incomplete_pixels() {
    let samples = ([90, 0, 0, 255, 7, 0, 0, 255], [0, 0, 80, 255, 0, 0, 9, 255]);
    let mut data = [10, 20, 30, 40, 200, 200, 200, 255, 9];
    take_lcd_channels(&mut data, &samples.0, &[]);
    assert_eq!(data, [10, 20, 30, 40, 200, 200, 200, 255, 9]);
    take_lcd_channels(&mut data, &samples.0, &samples.1);
    assert_eq!(data, [40, 20, 40, 40, 7, 200, 9, 255, 9]);
}

fn glyph_run_fixture(text: &str, stretched: f32, bold: bool) -> (Document, Vec<Draw>, DocRect) {
    let (doc, plan) = bundled_letters(text);
    let page = &plan.pages[0];
    let mut lines = Vec::new();
    for (_, items) in page_layers(&doc, page, &DisplayOptions::default()) {
        for mut item in items {
            if let Draw::Glyphs { x_scale, synth_bold, .. } = &mut item {
                *x_scale = stretched;
                *synth_bold = bold;
                lines.push(item);
            }
        }
    }
    assert!(!lines.is_empty());
    (doc, lines, DocRect::new(0., 0., page.w, 200.))
}

fn opacity(raster: &Rendered) -> u64 {
    image_pixels(raster).map(|(_, _, pixel)| u64::from(pixel[3])).sum()
}

#[test]
fn widening_keeps_screen_strength_with_bold_hinting_and_wide_letters() {
    let strength = |text, zoom, hint, stretch, bold| {
        let (doc, draw, area) = glyph_run_fixture(text, stretch, bold);
        let make = |darkening| {
            render_items(
                &doc,
                &draw,
                area,
                zoom,
                &RenderOptions {
                    glyphs: crate::ScreenGlyphs { text_darkening: darkening, hinting: hint, ..Default::default() },
                    ..Default::default()
                },
            )
        };
        let base = opacity(&make(0.));
        let extra = opacity(&make(1.));
        assert!(extra > base && base > 0);
        (extra - base) as f64
    };
    for zoom in [1., 2.] {
        let upright = strength("Bold stems drawn over the outlines", zoom, false, 1., false);
        let bold = strength("Bold stems drawn over the outlines", zoom, false, 1., true);
        assert!(bold > upright * 0.75);
    }
    let normal = strength("H", 2., true, 1., false);
    let stretched = strength("H", 2., true, 4., false);
    assert!((0.6..1.5).contains(&(stretched / normal)));
    for hinted in [false, true] {
        for stretch in [1., 4.] {
            let font_px = 0.02;
            let expected = if hinted { stretch } else { stretch * font_px };
            assert!((0.25 / widen_unit(hinted, font_px, stretch) * expected - 0.25).abs() < 1.0e-12);
        }
    }
}

#[test]
fn exact_sized_previews_allow_small_difference_in_axis_scales() {
    let (doc, layout) = flat_capitals();
    let page = &layout.pages[0];
    let area = DocRect::new(0., 0., page.w, page.h);
    let style = RenderOptions { glyphs: crate::ScreenGlyphs { baseline_snap: true, ..Default::default() }, ..Default::default() };
    let scale = 1746.155 / page.w;
    let width = 1746;
    let height = (page.h * scale).round() as u32 + 1;
    let sized = render_area_to(&doc, page, area, width, height, &style);
    assert_eq!((sized.width(), sized.height()), (width, height));
    let uniform = render_area(&doc, page, area, scale, &style);
    assert_eq!(uniform.width(), width + 1);
    assert!(foot_level(&sized) < 16 && foot_level(&uniform) < 16);
    for (across, down, upright) in [(2., 2.002, true), (2.933, 2.9334, true), (2., 2.01, false)] {
        assert_eq!(is_upright(Affine::scale_non_uniform(across, down)), upright);
    }
    for (area, size) in [
        (DocRect::new(0., 0., 0., 0.), (10, 10)),
        (DocRect::new(f32::NAN, f32::INFINITY, f32::NAN, -5.), (10, 10)),
        (area, (0, 0)),
        (area, (u32::MAX, 3)),
    ] {
        let frame = render_area_to(&doc, page, area, size.0, size.1, &style);
        assert_ne!(frame.width() * frame.height(), 0);
        assert_eq!(frame.pixels.len(), frame.width() as usize * frame.height() as usize * 4);
    }
}

#[test]
fn hinting_reduces_gray_edges_without_sideways_motion_or_weight_change() {
    let (doc, layout) = bundled_letters("Today the print shop fills with people who make things. The painters set up beside the north windows.");
    let frame = &layout.pages[0];
    let scale = 96. / 72. * 1.45;
    let bare = render_page(&doc, frame, scale, &RenderOptions::default());
    let sharp =
        render_page(&doc, frame, scale, &RenderOptions { glyphs: crate::ScreenGlyphs { hinting: true, ..Default::default() }, ..Default::default() });
    assert!((grey(&sharp) as f64) < grey(&bare) as f64 * 0.97);
    assert!((0.95..1.12).contains(&(ink(&sharp) as f64 / ink(&bare) as f64)));
    let ([l, _], [r, _]) = painted_span(&bare);
    let ([a, _], [b, _]) = painted_span(&sharp);
    assert!(l.abs_diff(a).max(r.abs_diff(b)) <= 1);
    assert!(!RenderOptions::default().glyphs.hinting);
}

#[test]
fn transformed_previews_do_not_snap_text_to_a_different_grid() {
    let (doc, layout) = flat_capitals();
    let page = &layout.pages[0];
    let turn = Affine::translate((300., -50.)) * Affine::rotate(0.3) * Affine::scale(1.9);
    let mirror = Affine::translate((600., 0.)) * Affine::scale_non_uniform(-1.9, 1.9);
    let stretched = Affine::scale_non_uniform(1.9, 2.4);
    for matrix in [turn, mirror, stretched] {
        let make = |settings| render_region(&doc, page, 600, 300, matrix, &settings);
        let bare = make(RenderOptions::default());
        assert!(ink(&bare) > 0, "{matrix:?}");
        for style in [
            RenderOptions { glyphs: crate::ScreenGlyphs { baseline_snap: true, ..Default::default() }, ..Default::default() },
            RenderOptions { glyphs: crate::ScreenGlyphs { hinting: true, ..Default::default() }, ..Default::default() },
        ] {
            assert_eq!(bare.pixels, make(style).pixels);
        }
    }
    for scale in [f64::NAN, 0.] {
        assert!(!is_upright(Affine::scale(scale)));
    }
    assert!(is_upright(Affine::translate((3.5, 7.25)) * Affine::scale(1.93)));
}

fn paper_with_image(fill_type: &str, data: image::RgbaImage, text: &str) -> Document {
    let mut doc = Document::from_text(text);
    let media = doc.add_media(geom::picture::encode_png(&data.into()).unwrap(), "png");
    doc.settings.page_picture = Some(skaf_docs_model::PagePicture { image: From::from((media, String::new())), fill_type: fill_type.into() });
    doc
}

fn snapshot(doc: &Document, opts: &RenderOptions, zoom: f32) -> Rendered {
    let page = layout(doc, &mut LayoutCache::default(), &LayoutOptions::default()).pages.remove(0);
    render_page(doc, &page, zoom, opts)
}

#[test]
fn page_pictures_support_centered_stretched_and_tiled_paper() {
    let lime = [10, 200, 30, 255];
    let paper = [255; 4];
    for (filling, margin) in [("tile", lime), ("frame", lime), ("center", paper)] {
        let mut doc = paper_with_image(filling, image::RgbaImage::from_pixel(8, 8, lime.into()), "sample");
        let style = RenderOptions::default();
        let output = snapshot(&doc, &style, 1.);
        assert_eq!(output.pixel(output.width() / 2, output.height() / 2), lime);
        assert_eq!(output.pixel(5, 5), margin);
        assert!(image_pixels(&output).any(|(x, y, pixel)| (72..150).contains(&x) && (72..110).contains(&y) && pixel[1] < 80));
        let media = &doc.settings.page_picture.as_ref().unwrap().image.media;
        doc.media.insert(media.clone(), Arc::new(vec![0, 1, 2, 3]));
        let broken = snapshot(&doc, &style, 1.);
        assert_eq!(broken.pixel(5, 5), paper);
        assert_eq!(broken.pixel(broken.width() / 2, broken.height() / 2), paper);
    }
}

fn image_pixels(image: &Rendered) -> impl Iterator<Item = (u32, u32, [u8; 4])> + '_ {
    let row = usize::try_from(image.width().max(1)).unwrap();
    image.pixels.as_chunks::<4>().0.iter().enumerate().map(move |(i, &value)| ((i % row) as u32, (i / row) as u32, value))
}

#[test]
fn the_tile_period_is_independent_of_cached_sample_dimensions() {
    let uneven = image::RgbaImage::from_fn(101, 8, |x, _| {
        let v = if x < 4 { 0 } else { 255 };
        [v, v, v, 255].into()
    });
    let doc = paper_with_image("tile", uneven, "");
    let raster = snapshot(&doc, &RenderOptions::default(), 0.5);
    let mut turns = Vec::new();
    let mut previous = raster.pixel(0, 100)[0];
    for x in 1..raster.width() {
        let channel = raster.pixel(x, 100)[0];
        if previous >= 128 && channel < 128 {
            turns.push(x);
        }
        previous = channel;
    }
    assert!(turns.len() >= 6, "{turns:?}");
    for (k, turn) in turns.into_iter().enumerate() {
        assert!((f64::from(turn) - (k + 1) as f64 * 37.875).abs() <= 1.5);
    }
}

#[test]
fn reading_paper_controls_backgrounds_and_caret_without_recoloring_text() {
    let color = Rgb(15, 22, 55);
    let options = [
        (None, false, color, WHITE),
        (Some(SEPIA_PAPER), false, SEPIA_PAPER, SEPIA_PAPER),
        (Some(WHITE), false, WHITE, WHITE),
        (Some(WHITE), true, Rgb(51, 51, 51), Rgb(51, 51, 51)),
        (
            None,
            true,
            RenderOptions { appearance: crate::PaperAppearance { dark: true, ..Default::default() }, ..Default::default() }.ink(color),
            Rgb(51, 51, 51),
        ),
    ];
    let mut doc = Document::from_text("A section of reading text");
    doc.settings.page_color = Some(color);
    let page = layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default()).pages.remove(0);
    for (read_paper, dark, background, empty) in options {
        let mode = RenderOptions { appearance: crate::PaperAppearance { dark, read_paper, ..Default::default() }, ..Default::default() };
        assert_eq!(mode.blank_paper(), empty);
        assert_eq!(mode.paper_of(&doc), background);
        assert_eq!(background_at(&doc, &page, &mode, 5., 5.), background);
        let Rgb(r, g, b) = background;
        assert_eq!(render_page(&doc, &page, 1., &mode).pixel(5, 5), [r, g, b, 255]);
    }

    let tile = paper_with_image("tile", image::RgbaImage::from_pixel(8, 8, [34, 188, 40, 255].into()), "Unchanged letters");
    let reading = RenderOptions { appearance: crate::PaperAppearance { read_paper: Some(SEPIA_PAPER), ..Default::default() }, ..Default::default() };
    assert_eq!(snapshot(&tile, &reading, 1.).pixel(300, 300), [226, 217, 208, 255]);
    assert_eq!(snapshot(&tile, &RenderOptions::default(), 1.).pixel(300, 300), [34, 188, 40, 255]);
    let ink = Document::from_text("Unchanged letters");
    let darkest = |mode: &RenderOptions| image_pixels(&snapshot(&ink, mode, 2.)).map(|(_, _, [r, g, b, _])| r.min(g).min(b)).min().unwrap();
    let plain = darkest(&RenderOptions::default());
    assert!(plain < 64 && darkest(&reading) <= plain + 8);
}

fn ihdr_only_png(width: u32, height: u32) -> Vec<u8> {
    const SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    let mut png = SIGNATURE.to_vec();
    let mut dimensions = [0; 13];
    dimensions[..4].copy_from_slice(&width.to_be_bytes());
    dimensions[4..8].copy_from_slice(&height.to_be_bytes());
    dimensions[8..10].copy_from_slice(&[8, 6]);
    for (tag, content) in [(b"IHDR", &dimensions[..]), (b"IDAT", &[0x78, 0x9c, 0, 0])] {
        png.extend((content.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend(tag);
        png.extend(content);
        let checksum = png[start..].iter().fold(u32::MAX, |state, sample| {
            (0..8).fold(state ^ u32::from(*sample), |current, _| (current >> 1) ^ if current & 1 == 1 { 0xedb8_8320 } else { 0 })
        });
        png.extend((!checksum).to_be_bytes());
    }
    png
}

#[test]
fn image_decode_accounts_for_straight_and_premultiplied_color() {
    use geom::picture::{Refusal, encode_png};
    let small = image::RgbaImage::from_pixel(16, 8, [7, 23, 61, 255].into());
    let wide = image::ImageBuffer::<image::Rgba<u16>, _>::from_pixel(16, 8, [1500, 2600, 3700, 65000].into());
    let tone = skaf_docs_model::picfx::PicFx::default();
    for (file, peak) in [(encode_png(&small.into()).unwrap(), 1024), (encode_png(&wide.into()).unwrap(), 1536)] {
        let decoded = decode_pixmap_within(&file, tone, peak).expect("exact budget");
        assert_eq!((decoded.width(), decoded.height()), (16, 8));
        assert_eq!(decode_pixmap_within(&file, tone, peak - 1).err(), Some(Refusal::TooLarge { width: 16, height: 8 }));
    }
    let size = (60_000, 60_000);
    let broken = ihdr_only_png(size.0, size.1);
    assert_eq!(image_size(&broken), Some(size));
    assert!(decode_pixmap(&broken).is_none());
}

#[test]
fn owned_and_borrowed_raster_conversion_agree() {
    let frame = Rendered::with_pixels([3, 1], vec![5, 10, 20, 72, 26, 53, 89, 255, 0, 0, 0, 0]);
    assert_eq!(frame.as_view().to_straight(), frame.clone().into_straight());
    assert_eq!(frame.to_png(), frame.into_png());
}

#[test]
fn export_rejects_inconsistent_buffers_and_stays_address_safe() {
    for (width, height, bytes, valid) in
        [(60000, 60000, 0, false), (2, 2, 4, false), (1, 1, 8, false), (2, 2, 16, true), (u32::MAX, u32::MAX, 0, false)]
    {
        let frame = Rendered::with_pixels([width, height], vec![255; bytes]);
        assert_eq!(!frame.to_png().is_empty(), valid);
        assert_eq!(!frame.to_jpeg(81).is_empty(), valid);
        assert_eq!(!frame.clone().into_png().is_empty(), valid);
        if width == u32::MAX {
            assert_eq!(frame.pixel(width - 1, height - 1), [0; 4]);
        }
    }
}

#[test]
fn hostile_raster_requests_stay_within_side_and_pixel_limits() {
    let doc = Document::new();
    let page = layout(&doc, &mut LayoutCache::default(), &LayoutOptions::default()).pages.remove(0);
    let options = RenderOptions::default();
    for (w, h, expected) in [(300, 200, Some((300, 200))), (3000, 2000, None)] {
        let result = render_region_capped(&doc, &page, w, h, Affine::scale(4.), &options, 100_000);
        let pixels = u64::from(result.width()) * u64::from(result.height());
        assert!(pixels > 0 && pixels <= 100_000);
        assert_eq!(result.pixels.len() as u64, pixels * 4);
        if let Some(size) = expected {
            assert_eq!((result.width(), result.height()), size);
        } else {
            assert!(result.width() > 300 && result.height() > 200);
        }
    }
    assert_eq!(render_page(&doc, &page, f32::NAN, &options).width(), 612);
    assert!(render_page(&doc, &page, 1.0e9, &options).width() <= MAX_SIDE);
    assert!(decode_pixmap(b"broken").is_none());
}

fn first_scan_jpeg(width: u16, height: u16) -> Vec<u8> {
    use geom::picture::encode_jpeg;
    let mut file = encode_jpeg(&[0; 16 * 16 * 3], 16, 16, 80).unwrap();
    let marker = |bytes: &[u8], code| bytes.windows(2).position(|pair| pair == [255, code]).unwrap();
    let frame = marker(&file, 192);
    let scan = marker(&file, 218);
    file[frame + 1] = 194; // SOF2 uses progressive scans.
    let mut size = [0; 4];
    size[..2].copy_from_slice(&height.to_be_bytes());
    size[2..].copy_from_slice(&width.to_be_bytes());
    file[frame + 5..frame + 9].copy_from_slice(&size);
    let components = usize::from(file[frame + 9]);
    for index in 0..components {
        file[frame + 11 + 3 * index] = 0x11;
    }
    let scan_count = usize::from(file[scan + 4]);
    file[scan + 2 * scan_count + 6] = 0; // DC coefficients only.
    file
}

#[test]
fn progressive_decodes_budget_coefficient_memory() {
    let pixels = 7900;
    let encoded = first_scan_jpeg(pixels, pixels);
    assert!(geom::decode_fits(pixels.into(), pixels.into(), geom::MAX_DECODED_BYTES));
    assert!(decode_pixmap(&encoded).is_none());
    let ordinary = geom::picture::encode_jpeg(&[0; 64 * 64 * 3], 64, 64, 80).unwrap();
    assert!(decode_pixmap(&ordinary).is_some());
}

#[test]
fn raster_cache_reduces_oversized_images_without_retaining_the_source() {
    let sample = vello_cpu::color::PremulRgba8 { r: 40, g: 80, b: 120, a: 200 };
    let oversize = Arc::new(Pixmap::from_parts(vec![sample; 36_000_000], 6000, 6000));
    let thumb = cacheable(oversize);
    assert_eq!(thumb.width(), thumb.height());
    assert!(thumb.width() >= 3000);
    let budget = thumb.data_as_u8_slice().len();
    assert!(budget <= CACHE_BYTES / 2);
    assert!(thumb.data().iter().all(|pixel| *pixel == sample));
    let source = Arc::new(vec![0; CACHE_BYTES + 1]);
    let mut cache = MediaCache::default();
    cache.insert("thumb", &source, thumb, budget);
    assert!(cache.get("thumb", &source).is_some());
    assert_eq!(Arc::strong_count(&source), 1);

    let small = Arc::new(Pixmap::from_parts(vec![sample; 5000], 100, 50));
    assert!(Arc::ptr_eq(&small, &cacheable(Arc::clone(&small))));
}

#[test]
fn box_filter_averages_premultiplied_samples_in_pairs() {
    let encode = |sample| vello_cpu::color::PremulRgba8 { r: sample, g: sample, b: sample, a: u8::MAX };
    let source = Pixmap::from_parts([0, 100, 200, 40].into_iter().map(encode).collect(), 4, 1);
    let shrunk = shrink(&source, 2).expect("two samples");
    assert_eq!((shrunk.width(), shrunk.height()), (2, 1));
    assert_eq!(shrunk.data(), &[encode(50), encode(120)]);
    for limits in [0, 4] {
        assert!(shrink(&source, limits).is_none());
    }
}

fn with_header(text: &str, blocks: Vec<Arc<skaf_docs_model::Block>>) -> Document {
    let mut doc = Document::from_text(text);
    let entry = doc.add_part(skaf_docs_model::PartKind::Header, blocks);
    doc.last_section.headers.default = Some(entry);
    doc
}

fn header_shape(frame: (f32, f32), kind: ShapeKind, wrap: skaf_docs_model::para::Wrap, corner: Option<u32>) -> skaf_docs_model::para::InlineObject {
    use skaf_docs_model::{
        connector::ShapeExtra,
        fill::Fill,
        para::{Float, InlineObject},
    };
    InlineObject::Shape {
        kind,
        w: frame.0,
        h: frame.1,
        fill: Some(Fill::solid(BLACK)),
        stroke: None,
        stroke_width: 0.,
        float: Float { wrap, ..Default::default() },
        story: None,
        freeform: None,
        effects: ShapeEffects::default(),
        extra: ShapeExtra { corner, ..Default::default() },
    }
}

#[test]
fn header_paint_order_and_frame_holes_survive_layer_dimming() {
    use skaf_docs_model::{Paragraph, para::Wrap, para_block};
    for filled in [false, true] {
        let mut header = Paragraph::with_text(if filled { "Letterhead" } else { "" }, Default::default());
        let object = if filled {
            header.props.shading = Some(Rgb(255, 0, 0));
            header_shape((40., 40.), ShapeKind::Rectangle, Wrap::InFrontOfText, None)
        } else {
            header_shape((200., 100.), ShapeKind::Frame, Wrap::BehindText, Some(10_000))
        };
        header.insert_object(0, object, &Default::default()).unwrap();
        let doc = with_header("Body", vec![para_block(header)]);
        let plan = body_layout(&doc);
        let page = &plan.pages[0];
        let frame =
            page.header.iter().find_map(|entry| if let skaf_docs_layout::Placed::Shape { rect, .. } = entry { Some(*rect) } else { None }).unwrap();
        for dim_header in [false, true] {
            let display = DisplayOptions { dim_header, ..Default::default() };
            let raster = render_page(&doc, page, 1., &RenderOptions { display, ..Default::default() });
            if filled {
                let [r, g, b, _] = sample_at(&raster, frame, 1., 0.5, 0.075);
                assert_eq!(r, g);
                assert_eq!(g, b);
                if !dim_header {
                    assert_eq!(r, 0);
                }
            } else if !dim_header {
                for x in [0.025, 0.975] {
                    assert_eq!(sample_at(&raster, frame, 1., x, 0.5)[0], 0);
                }
                for y in [0.15, 0.5] {
                    assert_eq!(sample_at(&raster, frame, 1., 0.5, y)[0], 255);
                }
            }
        }
    }
}

#[test]
fn dimmed_header_images_render_into_exportable_rasters() {
    use skaf_docs_model::{Paragraph, para::InlineObject, para_block};
    let mut header = Paragraph::new();
    let mut doc = with_header("Body", Vec::new());
    let png = geom::picture::encode_png(&image::RgbaImage::from_pixel(4, 4, [200, 0, 0, 255].into()).into()).unwrap();
    let media = doc.add_media(png, "png");
    header
        .insert_object(
            0,
            InlineObject::Image {
                media,
                w: 40.,
                h: 40.,
                alt: String::new(),
                crop: [0.; 4],
                fx: Default::default(),
                float: Default::default(),
                ole: None,
            },
            &Default::default(),
        )
        .unwrap();
    doc.last_section.headers.default = Some(doc.add_part(skaf_docs_model::PartKind::Header, vec![para_block(header)]));
    let mode = RenderOptions::default();
    assert!(mode.display.dim_header);
    assert!(snapshot(&doc, &mode, 1.).to_png().starts_with(b"\x89PNG"));
}

#[test]
fn picture_tone_and_opacity_are_independent_for_inline_and_floating_uses() {
    use skaf_docs_model::{
        Pos,
        para::{Anchor, Float, InlineObject, Wrap},
        picfx::PicFx,
    };
    let encoded = geom::picture::encode_png(&image::RgbaImage::from_pixel(4, 4, [100, 100, 100, 255].into()).into()).unwrap();
    let mut doc = Document::from_text("");
    let media = doc.add_media(encoded, "png");
    let light = PicFx::new(80_000, -80_000, 0);
    for (fx, x) in [(PicFx::default(), Some(100.)), (light, Some(200.)), (PicFx::new(0, 0, 50_000), Some(300.)), (light, None)] {
        let float = x.map_or_else(Float::default, |x| Float {
            x,
            y: 400.,
            h_rel: Anchor::Page,
            v_rel: Anchor::Page,
            wrap: Wrap::BehindText,
            ..Default::default()
        });
        doc.insert_object(
            &Pos::body(0, 0),
            InlineObject::Image { media: media.clone(), w: 40., h: 40., fx, float, alt: String::new(), ole: None, crop: [0.; 4] },
            &Default::default(),
        )
        .unwrap();
    }
    let result = snapshot(&doc, &RenderOptions::default(), 1.);
    for (x, expected, tolerance) in [(120, 100, 0), (220, 244, 2), (320, 177, 3)] {
        let rgba = result.pixel(x, 420);
        assert_eq!(rgba[3], 255);
        assert!(rgba[..3].iter().all(|&value| u8::abs_diff(value, expected) <= tolerance), "{rgba:?}");
    }
    let top: Vec<_> =
        image_pixels(&result).filter(|&(x, y, _)| (60..140).contains(&x) && (60..140).contains(&y)).map(|(_, _, pixel)| pixel).collect();
    assert!(!top.iter().any(|pixel| pixel[0] == 100));
    assert!(top.iter().filter(|[r, _, b, _]| r.abs_diff(244) <= 2 && r == b).count() > 1000);
}

#[test]
fn butt_caps_keep_table_rules_within_their_length() {
    for (stroke, y) in [(Stroke::Solid, 10), (Stroke::Double, 3)] {
        let rule = Draw::Line { x0: 10., y0: 10., x1: 30., y1: 10., width: 8., color: BLACK, stroke, alpha: 1., text_bg: None };
        let area = DocRect::new(0., 0., 40., 20.);
        let output = render_items(&Document::new(), &[rule], area, 1., &RenderOptions::default());
        assert!(output.pixel(15, y)[3] > 128);
        for column in [6, 31, 33] {
            assert_eq!(output.pixel(column, y)[3], 0);
        }
    }
}

#[test]
fn header_dimming_composites_the_whole_table_before_fading() {
    use skaf_docs_model::{Block, Paragraph, Table, para_block};
    let draw = |width, body, blank_tail| {
        let mut blocks = vec![Arc::new(Block::Grid(Table::new(2, 2, width)))];
        if blank_tail {
            blocks.push(para_block(Paragraph::new()));
        }
        with_header(body, blocks)
    };
    let mode = |dim_header| RenderOptions { display: DisplayOptions { dim_header, ..Default::default() }, ..Default::default() };
    let doc = draw(200., "", true);
    let plain = snapshot(&doc, &mode(false), 3.);
    let faded = snapshot(&doc, &mode(true), 3.);
    let mut painted = 0;
    for (x, y, [solid, _, _, _]) in image_pixels(&plain) {
        let desired = 255. - 0.45 * f32::from(255 - solid);
        let dim = faded.pixel(x, y)[0];
        assert!((f32::from(dim) - desired).abs() <= 2.);
        painted += usize::from(solid < 128);
    }
    assert!(painted > 100);

    let doc = draw(300., "Body", false);
    let plan = body_layout(&doc);
    let page = &plan.pages[0];
    let mut vertical: Vec<_> = Vec::new();
    let mut horizontal: Vec<_> = Vec::new();
    for node in &page.header {
        if let skaf_docs_layout::Placed::Rule { x0, x1, y0, y1, .. } = *node {
            if x0 == x1 {
                vertical.push((x0, y0, y1));
            }
            if y0 == y1 {
                horizontal.push((x0, x1, y0));
            }
        }
    }
    let &(left, top, lower) = vertical.iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    let &(start, end, level) = horizontal.iter().find(|(_, _, y)| (*y - top).abs() < 0.01).unwrap();
    let last = horizontal.iter().map(|entry| entry.2).fold(f32::NEG_INFINITY, f32::max);
    assert!(left >= start && left <= end && (top..=lower).contains(&level));
    let (plain, half) = (render_page(&doc, page, 8., &mode(false)), render_page(&doc, page, 8., &mode(true)));
    let tone = |input: &Rendered, x: f32, y: f32| {
        let (x, y) = ((x * 8.) as u32, (y * 8.) as u32);
        (y - 2..=y + 2).map(|row| (x - 2..=x + 2).map(|column| input.pixel(column, row)[0]).min().unwrap()).min().unwrap()
    };
    let outer = tone(&half, left + 30., level);
    assert!(outer > 0 && tone(&plain, left + 30., level) < outer);
    assert_eq!(tone(&half, left, level), outer);
    assert_eq!(tone(&half, start + 150., level + (last - level) / 4.), outer);
    assert_eq!(tone(&plain, left, level), tone(&plain, left + 30., level));
}

#[test]
fn dark_pages_invert_luminance_and_keep_hue() {
    for (before, after) in [(WHITE, BLACK), (BLACK, WHITE), (Rgb(255, 0, 0), Rgb(255, 0, 0)), (Rgb(0, 0, 128), Rgb(127, 127, 255))] {
        assert_eq!(invert_lightness(before), after);
    }
    let options = RenderOptions { appearance: crate::PaperAppearance { dark: true, ..Default::default() }, ..Default::default() };
    let doc = Document::from_text("A page that uses dark paper");
    assert_eq!(options.ink(WHITE), Rgb(51, 51, 51));
    assert_eq!(options.ink(BLACK), WHITE);
    let result = snapshot(&doc, &options, 1.);
    assert_eq!(result.pixel(5, 5), [51, 51, 51, 255]);
    assert!(image_pixels(&result).filter(|&(x, y, px)| (72..300).contains(&x) && (72..100).contains(&y) && px[0] > 128).count() > 30);
}

fn letter_effect_doc(content: &str, mut options: skaf_docs_model::CharProps, size: f32) -> Document {
    options.size = Some(size);
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(skaf_docs_model::Paragraph::with_text(content, options))];
    doc
}

#[test]
fn legacy_letter_outline_is_hollow_and_relief_casts_in_its_own_direction() {
    use skaf_docs_model::{
        CharProps,
        wordart::{TextEffects, TextFill},
    };
    let frame = |paint: CharProps, offset: f32| {
        let doc = letter_effect_doc("HHHH", CharProps { bold: Some(true), ..paint }, 40.);
        let plan = body_layout(&doc);
        render_area(&doc, &plan.pages[0], DocRect::new(-offset, -offset, 400., 150.), 2., &RenderOptions::default())
    };
    let bars = |image: &Rendered, test: fn(u8) -> bool| image_pixels(image).filter(|(_, _, pixel)| test(pixel[0])).count();
    let plain = frame(CharProps::default(), 0.);
    let outlined = frame(CharProps { outline: Some(true), ..Default::default() }, 0.);
    let (full, edge) = (bars(&plain, |ink| ink < 100), bars(&outlined, |ink| ink < 100));
    assert!(edge > 0 && edge < full * 3 / 4);
    let paint = || CharProps {
        text_effects: Some(Box::new(TextEffects {
            fill: Some(TextFill::Flat(skaf_docs_model::wordart::ColorOpacity { color: BLACK, transparency: 0. })),
            ..Default::default()
        })),
        ..Default::default()
    };
    let native = frame(paint(), 0.);
    for (effect, direction) in [
        (CharProps { shadow: Some(true), ..Default::default() }, 1.),
        (CharProps { emboss: Some(true), ..Default::default() }, 1.),
        (CharProps { engrave: Some(true), ..Default::default() }, -1.),
    ] {
        let output = frame(effect, 0.);
        assert!(bars(&output, |v| (100..220).contains(&v)) > bars(&plain, |v| (100..220).contains(&v)) * 2);
        let step = direction * std::f32::consts::SQRT_2;
        let correct = frame(paint(), step);
        let backward = frame(paint(), -step);
        let mut agreement = 0;
        for (x, y, pixel) in image_pixels(&output) {
            if (120..=136).contains(&pixel[0]) && native.pixel(x, y)[0] == 255 {
                assert!(correct.pixel(x, y)[0] < 255, "unexplained relief pixel {x},{y}");
                agreement += usize::from(correct.pixel(x, y)[0] < 60 && backward.pixel(x, y)[0] == 255);
            }
        }
        assert!(agreement > 100);
    }
}

#[test]
fn all_dark_highlight_colors_keep_automatic_and_explicit_text_readable() {
    use skaf_docs_layout::display::text_color;
    use skaf_docs_model::props::{Highlight, TextColor};
    let baseline = RenderOptions::default();
    let night = RenderOptions { appearance: crate::PaperAppearance { dark: true, ..Default::default() }, ..Default::default() };
    let colors: Vec<_> = Highlight::ALL.iter().filter_map(|kind| kind.rgb()).collect();
    assert_eq!(colors.len(), 16);
    for &rgb in &colors {
        let background = night.ink_bg(rgb);
        assert_eq!(baseline.ink_bg(rgb), rgb);
        assert_eq!(baseline.ink_text(rgb, Some(rgb)), rgb);
        for tint in [text_color(&TextColor::Auto, Some(rgb)), BLACK] {
            assert_eq!(night.ink_text(tint, Some(rgb)), WHITE);
            assert!(contrast(WHITE, background) >= 4.5);
        }
        for tint in [Rgb(0, 0, 255), Rgb(255, 0, 0)].into_iter().chain(colors.iter().copied()) {
            assert!(contrast(night.ink_text(tint, Some(rgb)), background) >= 4.5);
        }
    }
    let Rgb(r, g, b) = night.ink_bg(Rgb(255, 255, 0));
    assert!(r == g && g > b && r.abs_diff(74) <= 8 && b.abs_diff(16) <= 8);
    assert_eq!(night.ink_text(WHITE, None), night.ink(WHITE));
}

#[test]
fn dark_highlights_keep_yellow_hue_and_white_letter_details() {
    use skaf_docs_model::{
        CharProps,
        props::{Highlight, Underline},
    };
    let dark = RenderOptions { appearance: crate::PaperAppearance { dark: true, ..Default::default() }, ..Default::default() };
    let phrase = "HHHH HHHH";
    let doc = letter_effect_doc(phrase, CharProps { highlight: Some(Highlight::Yellow), ..Default::default() }, 24.);
    let plan = body_layout(&doc);
    let page = &plan.pages[0];
    for item in page_display(&doc, page, &DisplayOptions::default()) {
        if let Draw::Fill { rect, color: Rgb(255, 255, 0), .. } = item {
            let (x, y) = ((rect.x + 1.5) as u32, (rect.y + 1.5) as u32);
            let light = render_page(&doc, page, 1., &RenderOptions::default());
            assert_eq!(light.pixel(x, y), [255, 255, 0, 255]);
            let [r, g, b, _] = render_page(&doc, page, 1., &dark).pixel(x, y);
            assert!(r < 96 && g < 96 && r.abs_diff(g) <= 4 && g > b.saturating_add(32));
            break;
        }
    }
    let cp = CharProps { highlight: Some(Highlight::Black), underline: Some(Underline::Thick), shadow: Some(true), ..Default::default() };
    let doc = letter_effect_doc(phrase, cp, 24.);
    let drawn = body_layout(&doc);
    let page = &drawn.pages[0];
    let mut underline = false;
    let mut shadow = false;
    for item in page_display(&doc, page, &DisplayOptions::default()) {
        match item {
            Draw::Line { x0, x1, y0, width, .. } => {
                underline = true;
                assert!(width >= 1.5);
                let view = render_page(&doc, page, 4., &dark);
                let color = view.pixel(((x0 + x1) / 2.) as u32 * 4, y0.round() as u32 * 4);
                assert!(color[..3].iter().all(|&channel| channel > 192));
            }
            Draw::Art { path, text_bg, .. } => {
                shadow = true;
                assert!(text_bg.is_some());
                let bounds = skaf_docs_layout::wordart::path_box(&path).unwrap();
                let view = render_page(&doc, page, 2., &dark);
                let highlights = image_pixels(&view)
                    .filter(|&(x, y, pixel)| bounds.contains(Point::new(f64::from(x) / 2., f64::from(y) / 2.)) && pixel[..3].iter().all(|&c| c > 224))
                    .count();
                assert!(highlights > 200);
            }
            _ => {}
        }
    }
    assert!(underline && shadow);
}

fn le32(words: &[i32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(words.len() * 4);
    words.iter().for_each(|word| bytes.extend_from_slice(&word.to_le_bytes()));
    bytes
}

fn emf_rec(kind: u32, payload: &[u8]) -> Vec<u8> {
    let size = 8 + payload.len();
    let mut record = Vec::with_capacity(size);
    record.extend(kind.to_le_bytes());
    record.extend((size as u32).to_le_bytes());
    record.extend(payload);
    record
}

struct Drawing(Vec<u8>);

impl Drawing {
    fn square(logical: i32) -> Self {
        let mm100 = logical * 25;
        let mut header = vec![0_u8; 80];
        header[0..16].copy_from_slice(&le32(&[0, 0, logical, logical]));
        header[16..32].copy_from_slice(&le32(&[0, 0, mm100, mm100]));
        header[32..36].copy_from_slice(b" EMF");
        header[64..80].copy_from_slice(&le32(&[1280, 1024, 320, 256]));
        Self(emf_rec(1, &header))
    }

    fn words(&mut self, kind: u32, args: &[i32]) {
        self.0.extend(emf_rec(kind, &le32(args)));
    }

    fn brush(&mut self, bgr: i32) {
        self.words(39, &[1, 0, bgr, 0]);
        self.words(37, &[1]);
    }

    fn finish(mut self) -> Vec<u8> {
        self.words(14, &[0; 3]);
        self.0
    }
}

fn red_right_half_emf() -> Vec<u8> {
    let mut scene = Drawing::square(100);
    scene.brush(255);
    scene.words(43, &[50, 0, 100, 100]);
    scene.finish()
}

fn emf_with_1bpp_bitmap(width: i32, height: i32) -> Vec<u8> {
    let mut scene = Drawing::square(100);
    let scanline = (width as usize).div_ceil(32) * 4;
    let length = scanline * height as usize;
    let mut dib = le32(&[0, 0, 100, 100, 0, 0, 0, 0, width, height, 80, 48, 128, length as i32, 0, 0xCC0020, 100, 100]);
    dib.extend(le32(&[40, width, height, 0x10001, 0, 0, 0, 0, 2, 0]));
    dib.extend([0, 0, 0, 0, 255, 255, 255, 0]);
    let stripe = [0x11, 0x5a, 0xa5, 0xcc, 0x87];
    dib.extend(stripe.iter().copied().cycle().take(length));
    scene.0.extend(emf_rec(81, &dib));
    scene.finish()
}

fn emf_with_shapes(count: usize) -> Vec<u8> {
    let mut scene = Drawing::square(1600);
    scene.brush(255);
    let row = count.isqrt().max(1) + 1;
    let step = (1600 / row).max(2) as i32;
    for index in 0..count {
        let (x, y) = ((index % row) as i32 * step, (index / row) as i32 * step);
        let op = if index.is_multiple_of(2) { 42 } else { 43 };
        scene.words(op, &[x, y, x + step - 1, y + step - 1]);
    }
    scene.finish()
}

#[test]
fn red_vector_paint_leaves_its_empty_half_as_paper() {
    let (result, frame) = emf_on_page(red_right_half_emf(), [0.; 4], 1.);
    let y = (frame.y + 0.5 * frame.h) as u32;
    let sample = |fraction| result.pixel((frame.x + fraction * frame.w) as u32, y);
    assert!(is_red(sample(0.75)));
    assert!(is_paper(sample(0.25)));
}

#[test]
fn oversize_metafile_rasters_share_the_cache_with_smaller_drawings() {
    let mut doc = Document::new();
    let sources = [(64, 64), (8000, 5000), (7999, 5000), (7998, 5000), (7997, 5000)];
    let keys: Vec<_> = sources
        .into_iter()
        .enumerate()
        .map(|(i, (w, h))| {
            let key = format!("cache-queue-{i}.emf");
            doc.media.insert(key.clone(), Arc::new(emf_with_1bpp_bitmap(w, h)));
            key
        })
        .collect();
    let store = media::VectorCache::default();
    let load = |name: &str| vector_for(&store, &doc, name).expect("known EMF");
    let initial = keys.iter().map(|name| load(name)).collect::<Vec<_>>();
    for rounds in 0..3 {
        for (key, original) in keys.iter().zip(&initial) {
            let bitmap = load(key);
            assert!(Arc::ptr_eq(original, &bitmap), "decode repeated during pass {rounds}");
            assert!(bitmap.bytes() <= CACHE_BYTES / 8);
        }
    }
    assert!(lock(&store).bytes <= CACHE_BYTES);
}

fn elapsed_ms<T>(run: impl FnOnce() -> T) -> (T, f64) {
    let start = std::time::Instant::now();
    let result = run();
    (result, start.elapsed().as_secs_f64() * 1000.)
}

#[test]
#[ignore = "timing only"]
fn huge_metafile_repaint_time() {
    let mut doc = Document::new();
    let file = doc.add_media(emf_with_1bpp_bitmap(8000, 5000), "emf");
    let store = media::VectorCache::default();
    for repaint in 1..=4 {
        let (loaded, elapsed) = elapsed_ms(|| vector_for(&store, &doc, &file));
        assert!(loaded.is_some());
        eprintln!("repaint {repaint}: vector_for {elapsed:.1} ms");
    }
}

fn placed_paths(items: &[PlacedItem]) -> impl Iterator<Item = &BezPath> {
    items.iter().filter_map(|entry| if let PlacedItem::Path { path, .. } = entry { Some(path) } else { None })
}

fn cache_input(doc: &mut Document, name: &str, shapes: usize) {
    doc.media.insert(name.to_string(), Arc::new(emf_with_shapes(shapes)));
}

#[test]
fn metafile_placements_follow_frame_and_crop_identity() {
    let mut doc = Document::new();
    let name = "placement.emf";
    cache_input(&mut doc, name, 20);
    let store = media::VectorCache::default();
    let vector = vector_for(&store, &doc, name).unwrap();
    let (wide, narrow) = (Rect::new(10., 10., 80., 80.), Rect::new(10., 10., 45., 45.));
    let draw = |rect, crop| placed_for(&store, &doc, name, &vector, &rect, &crop);
    let whole = draw(wide, [0.; 4]);
    assert_eq!(placed_paths(&whole).count(), 20);
    assert!(Arc::ptr_eq(&whole, &draw(wide, [0.; 4])));
    for (frame, crop) in [(narrow, [0.; 4]), (wide, [0.25, 0., 0., 0.])] {
        let new = draw(frame, crop);
        assert!(!Arc::ptr_eq(&whole, &new));
        assert!(!placed_paths(&whole).eq(placed_paths(&new)));
    }
    assert!(placed_paths(&whole).eq(placed_paths(&draw(wide, [0.; 4]))));
}

#[test]
fn placements_can_be_rebuilt_when_cache_is_full_and_kept_when_a_source_disappears() {
    let mut doc = Document::new();
    let entries = [("map.emf", 20), ("profile.emf", 21)];
    for (file, size) in entries {
        cache_input(&mut doc, file, size);
    }
    let cache = media::VectorCache::default();
    let original = entries.map(|(key, _)| vector_for(&cache, &doc, key).expect("fixture geometry"));
    let [primary, filler] = original;
    let room = CACHE_BYTES - primary.bytes();
    lock(&cache).insert(entries[1].0, &doc.media[entries[1].0], Some(Arc::clone(&filler)), room);
    let frame = Rect::new(0., 0., 100., 100.);
    let render = |doc: &Document| placed_for(&cache, doc, entries[0].0, &primary, &frame, &[0.; 4]);
    let first = render(&doc);
    assert_eq!(placed_paths(&first).count(), 20);
    assert!(!Arc::ptr_eq(&first, &render(&doc)));
    for ((key, _), previous) in entries.into_iter().zip([&primary, &filler]) {
        assert!(Arc::ptr_eq(previous, &vector_for(&cache, &doc, key).unwrap()));
    }
    assert_eq!(lock(&cache).bytes, CACHE_BYTES);
    doc.media.remove(entries[1].0);
    let next = render(&doc);
    assert!(Arc::ptr_eq(&next, &render(&doc)));
    assert!(lock(&cache).bytes < CACHE_BYTES);
}

#[test]
fn cache_eviction_sheds_the_oldest_placement_before_parsed_geometry() {
    let mut doc = Document::new();
    let names = ["outlines.emf", "layers.emf", "borders.emf"];
    for (n, file) in names.into_iter().enumerate() {
        cache_input(&mut doc, file, 20 + n);
    }
    let cache = media::VectorCache::default();
    let retained = |file| vector_for(&cache, &doc, file).unwrap();
    let frame = Rect::new(0., 0., 100., 100.);
    let draw = |file, parsed| placed_for(&cache, &doc, file, parsed, &frame, &[0.; 4]);
    let first = retained(names[0]);
    let prior = draw(names[0], &first);
    let second = retained(names[1]);
    let spare = draw(names[1], &second);
    let parse_cost = media::build_vector(&doc.media[names[2]]).unwrap().bytes();
    let fill = CACHE_BYTES - lock(&cache).bytes - parse_cost + 1;
    let scratch = Arc::new(vec![0]);
    lock(&cache).insert("pressure", &scratch, None, fill);
    assert!(lock(&cache).bytes + parse_cost > CACHE_BYTES);
    let third = retained(names[2]);
    let _placed = draw(names[2], &third);
    assert!(lock(&cache).bytes <= CACHE_BYTES);
    for (file, first_read) in names.into_iter().zip([&first, &second, &third]) {
        assert!(Arc::ptr_eq(first_read, &retained(file)));
    }
    let rebuilt = draw(names[0], &first);
    assert!(!Arc::ptr_eq(&prior, &rebuilt));
    assert!(placed_paths(&prior).eq(placed_paths(&rebuilt)));
    assert!(Arc::ptr_eq(&spare, &draw(names[1], &second)));
}

#[test]
fn retained_metafile_path_memory_counts_actual_placed_items() {
    let mut scene = Drawing::square(100);
    let mut points = Vec::with_capacity(1005);
    points.extend([0, 0, 100, 100, 500]);
    for order in 0..500 {
        points.extend([order % 100, order % 99]);
    }
    let line = emf_rec(4, &le32(&points));
    for _ in 0..5000 {
        scene.0.extend_from_slice(&line);
    }
    let mut doc = Document::new();
    let key = doc.add_media(scene.finish(), "emf");
    let store = media::VectorCache::default();
    let vector = vector_for(&store, &doc, &key).unwrap();
    let before = lock(&store).bytes;
    let frame = Rect::new(0., 0., 100., 100.);
    let placed = placed_for(&store, &doc, &key, &vector, &frame, &[0.; 4]);
    assert!((1..5000).contains(&placed.len()));
    let charge = lock(&store).bytes;
    let path_memory = placed_paths(&placed).map(|path| std::mem::size_of_val(path.elements())).sum::<usize>();
    assert!(path_memory > 0 && charge >= before + path_memory && charge <= CACHE_BYTES);
    let read = vector_for(&store, &doc, &key).unwrap();
    assert!(Arc::ptr_eq(&read, &vector));
    assert!(Arc::ptr_eq(&placed, &placed_for(&store, &doc, &key, &read, &frame, &[0.; 4])));
    assert_eq!(lock(&store).bytes, charge);
}

#[test]
fn identical_adjacent_clip_regions_share_one_placement_charge() {
    let allocated = |lefts| {
        let mut picture = Drawing::square(100);
        for left in lefts {
            for (code, numbers) in [(33, vec![]), (30, vec![left, 0, 100, 100]), (43, vec![0, 0, 100, 100]), (34, vec![-1])] {
                picture.words(code, &numbers);
            }
        }
        let mut doc = Document::new();
        let key = doc.add_media(picture.finish(), "emf");
        let cache = media::VectorCache::default();
        let drawing = vector_for(&cache, &doc, &key).unwrap();
        let initial = lock(&cache).bytes;
        let sheet = Rect::new(0., 0., 100., 100.);
        let placed = placed_for(&cache, &doc, &key, &drawing, &sheet, &[0.; 4]);
        assert_eq!(placed.len(), 4);
        lock(&cache).bytes - initial
    };
    let same = allocated([17; 4]);
    let grouped = allocated([17, 17, 22, 22]);
    let split = allocated([17, 22, 17, 22]);
    assert!(grouped > same);
    assert_eq!(split - grouped, (grouped - same) * 2);
}

#[test]
#[ignore = "timing only"]
fn metafile_redraw_time() {
    let median = |runner: &mut dyn FnMut()| {
        let mut durations = std::array::from_fn::<_, 9, _>(|_| elapsed_ms(&mut *runner).1);
        *durations.select_nth_unstable_by(4, f64::total_cmp).1
    };
    for count in [1000, 10_000, 100_000] {
        let mut doc = Document::new();
        let key = doc.add_media(emf_with_shapes(count), "emf");
        let mut p = skaf_docs_model::Paragraph::new();
        let object = skaf_docs_model::para::InlineObject::Image {
            media: key,
            w: 300.,
            h: 300.,
            alt: String::new(),
            float: Default::default(),
            crop: [0.; 4],
            fx: Default::default(),
            ole: None,
        };
        p.insert_object(0, object, &Default::default()).unwrap();
        doc.body = vec![skaf_docs_model::para_block(p)];
        let prepared = body_layout(&doc);
        let page = &prepared.pages[0];
        let options = RenderOptions::default();
        let draw = || drop(render_page(&doc, page, 1., &options));
        draw();
        let whole = median(&mut || draw());
        let width = page.w * 0.25;
        let height = page.h * 0.25;
        let tiles = median(&mut || {
            for y in 0..4 {
                for x in 0..4 {
                    let tile = DocRect::new(x as f32 * width, y as f32 * height, width, height);
                    drop(render_area(&doc, page, tile, 4., &options));
                }
            }
        });
        eprintln!("RESULT n={count} redraw_ms={whole:.2} tiles16_ms={tiles:.2}");
    }
}

fn bitmap_tile(side: u16) -> Option<Pixmap> {
    let color = vello_cpu::color::PremulRgba8 { r: 1, g: 2, b: 3, a: 255 };
    Some(Pixmap::from_parts(vec![color; usize::from(side).pow(2)], side, side))
}

fn tile_bytes(items: &[Option<Pixmap>]) -> usize {
    items.iter().flatten().map(|raster| raster.data_as_u8_slice().len()).sum()
}

#[test]
fn large_metafiles_divide_the_raster_budget_by_bitmap_area() {
    let result = fit_cache(vec![bitmap_tile(1000), None, bitmap_tile(2000)], 1_000_000);
    assert!(result[1].is_none());
    assert_eq!(result.iter().flatten().map(Pixmap::width).collect::<Vec<_>>(), [1000, 2000]);
    let geometry = 4_000_000;
    let result = fit_cache(vec![bitmap_tile(6000), bitmap_tile(3000)], geometry);
    assert!(tile_bytes(&result) + geometry <= CACHE_BYTES / 8);
    assert_eq!(result.iter().flatten().map(Pixmap::width).collect::<Vec<_>>(), [1500, 750]);
    let unchanged = bitmap_tile(1).unwrap();
    assert!(result[0].as_ref().unwrap().data().iter().all(|value| *value == unchanged.data()[0]));
}

#[test]
fn heavy_metafile_geometry_keeps_a_positive_raster_allowance() {
    let mut store = MediaCache::default();
    let source = Arc::new(vec![1]);
    let cases = [CACHE_BYTES / 8 - 1, CACHE_BYTES / 8, CACHE_BYTES / 8 + 1, CACHE_BYTES / 8 + 4_000_000];
    for geometry in cases {
        let retained = tile_bytes(&fit_cache(vec![bitmap_tile(6000)], geometry));
        assert!((1..6000 * 6000 * 4).contains(&retained));
        assert!(retained + geometry <= CACHE_BYTES / 4);
        store.insert("complex", &source, retained, retained + geometry);
        assert_eq!(store.get("complex", &source), Some(retained));
    }
    assert_eq!(tile_bytes(&fit_cache(vec![bitmap_tile(6000)], CACHE_BYTES)), 6000 * 6000 * 4);
}

const PLUS_VERSION: u32 = 0xDBC0_1002;

fn plus_rec(record: u16, flags: u16, data: &[u8]) -> Vec<u8> {
    let size = data.len() as u32;
    let mut bytes = Vec::with_capacity(12 + data.len());
    bytes.extend(record.to_le_bytes());
    bytes.extend(flags.to_le_bytes());
    bytes.extend((size + 12).to_le_bytes());
    bytes.extend(size.to_le_bytes());
    bytes.extend_from_slice(data);
    bytes
}

fn emf_plus_file(records: &[Vec<u8>]) -> Vec<u8> {
    let header = plus_rec(0x4001, 0, &le32(&[PLUS_VERSION as i32, 1, 96, 96]));
    let end = plus_rec(0x4002, 0, &[]);
    let total = 4 + header.len() + records.iter().map(Vec::len).sum::<usize>() + end.len();
    let mut comment = (total as u32).to_le_bytes().to_vec();
    comment.extend(b"EMF+");
    comment.extend(header);
    for record in records {
        comment.extend(record);
    }
    comment.extend(end);
    let mut emf = Drawing::square(100);
    emf.0.extend(emf_rec(70, &comment));
    emf.finish()
}

fn inline_picture_doc(data: Vec<u8>, ext: &str, (w, h): (f32, f32), crop: [f32; 4]) -> Document {
    use skaf_docs_model::{Pos, para::InlineObject};
    let mut doc = Document::from_text("");
    let media = doc.add_media(data, ext);
    doc.insert_object(
        &Pos::body(0, 0),
        InlineObject::Image { media, w, h, crop, fx: Default::default(), float: Default::default(), alt: String::new(), ole: None },
        &Default::default(),
    )
    .unwrap();
    doc
}

fn picture_box(doc: &Document, plan: &skaf_docs_layout::DocLayout) -> DocRect {
    let page = &plan.pages[0];
    page_display(doc, page, &DisplayOptions::default())
        .into_iter()
        .find_map(|entry| if let Draw::Image { rect, .. } = entry { Some(rect) } else { None })
        .expect("an image is present")
}

fn emf_on_page(data: Vec<u8>, crop: [f32; 4], scale: f32) -> (Rendered, DocRect) {
    let result = emf_on_page_sized(data, (70., 70.), crop, scale);
    assert!(result.1.w.is_finite() && result.1.h.is_finite());
    result
}

fn emf_on_page_sized(data: Vec<u8>, size: (f32, f32), crop: [f32; 4], scale: f32) -> (Rendered, DocRect) {
    let doc = inline_picture_doc(data, "emf", size, crop);
    let plan = body_layout(&doc);
    let frame = picture_box(&doc, &plan);
    (render_page(&doc, &plan.pages[0], scale, &RenderOptions::default()), frame)
}

fn is_red([r, g, b, _]: [u8; 4]) -> bool {
    r > 200 && g < 60 && b < 60
}

fn is_paper([r, g, b, _]: [u8; 4]) -> bool {
    r.min(g).min(b) > 200
}

fn sample_at(image: &Rendered, frame: DocRect, zoom: f32, u: f32, v: f32) -> [u8; 4] {
    image.pixel(((frame.x + frame.w * u) * zoom) as u32, ((frame.y + frame.h * v) * zoom) as u32)
}

fn plus_bitmap(w: i32, h: i32, stride: i32, kind: u32, encoded: bool, samples: &[u8]) -> Vec<u8> {
    let mut payload = le32(&[PLUS_VERSION as i32, 1, w, h, stride, kind as i32, i32::from(encoded)]);
    payload.extend_from_slice(samples);
    payload.resize(payload.len().next_multiple_of(4), 0);
    plus_rec(0x4008, 0x0500, &payload)
}

fn floats(items: &[f32]) -> Vec<u8> {
    items.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn draw_plus_bitmap(source: (f32, f32), [x, y, w, h]: [f32; 4]) -> Vec<u8> {
    let mut mapping = le32(&[-1, 2]);
    mapping.extend(floats(&[0., 0., source.0, source.1, x, y, w, h]));
    plus_rec(0x401a, 0, &mapping)
}

#[test]
fn emf_plus_draws_each_supported_bitmap_format_with_correct_alpha() {
    let page = |image, mapping| emf_on_page(emf_plus_file(&[image, mapping]), [0.; 4], 1.);
    for (name, width, height, stride, kind, compressed, payload) in [
        ("ARGB32", 2, 1, 8, 0x0026_200A, false, [0u8, 0, 255, 255].repeat(2)),
        ("RGB24", 2, 1, 8, 0x0002_1808, false, vec![0, 0, 255, 0, 0, 255, 0, 0]),
        ("RGB32", 2, 1, 8, 0x0002_2009, false, [0u8, 0, 255, 0].repeat(2)),
        ("PNG", 8, 8, 0, 0, true, geom::picture::encode_png(&image::RgbImage::from_pixel(8, 8, [255, 0, 0].into()).into()).unwrap()),
        ("JPEG", 8, 8, 0, 0, true, geom::picture::encode_jpeg(&[255_u8, 0, 0].repeat(64), 8, 8, 100).unwrap()),
        ("PARGB", 2, 1, 8, 0x000E_200B, false, vec![0, 0, 255, 255, 0, 0, 128, 128]),
    ] {
        let image = plus_bitmap(width, height, stride, kind, compressed, &payload);
        let draw = draw_plus_bitmap((width as f32, height as f32), [50., 0., 50., 100.]);
        let (raster, frame) = page(image, draw);
        let sample = |fraction| sample_at(&raster, frame, 1., fraction, 0.5);
        assert!(is_paper(sample(0.25)), "{name}");
        if name == "PARGB" {
            assert!(is_red(sample(0.6)));
            let [r, g, b, _] = sample(0.9);
            assert!(r > 235 && (110..145).contains(&g) && (110..145).contains(&b));
        } else {
            assert!(is_red(sample(0.75)), "{name}");
        }
    }
}

#[test]
fn emf_plus_world_transform_turns_bitmap_columns_into_rows() {
    let bitmap = plus_bitmap(2, 1, 8, 0x000E_200B, false, &[0, 0, 255, 255, 255, 0, 0, 255]);
    let turn = plus_rec(0x402a, 0, &floats(&[0., 1., -1., 0., 100., 0.]));
    let draw = draw_plus_bitmap((2., 1.), [25., 25., 50., 50.]);
    let (image, frame) = emf_on_page(emf_plus_file(&[bitmap, turn, draw]), [0.; 4], 1.);
    let [r, _, b, _] = sample_at(&image, frame, 1., 0.35, 0.62);
    assert!(r < 60 && b > 200);
    assert!(is_red(sample_at(&image, frame, 1., 0.65, 0.37)));
}

#[test]
fn metafile_clips_limit_paint_and_reset_on_restore() {
    for path in [false, true] {
        let mut picture = Drawing::square(100);
        picture.brush(255);
        picture.words(33, &[]);
        if path {
            picture.words(59, &[]);
            picture.words(43, &[0, 0, 50, 100]);
            picture.words(60, &[]);
            picture.words(67, &[5]);
        } else {
            picture.words(30, &[0, 0, 50, 100]);
        }
        picture.words(43, &[0, 0, 100, 60]);
        picture.words(34, &[-1]);
        picture.words(43, &[0, 80, 100, 100]);
        let (image, frame) = emf_on_page(picture.finish(), [0.; 4], 1.);
        assert!(is_red(sample_at(&image, frame, 1., 0.25, 0.3)));
        assert!(is_paper(sample_at(&image, frame, 1., 0.75, 0.3)));
        assert!(is_red(sample_at(&image, frame, 1., 0.75, 0.9)));
    }
}

#[test]
fn parsed_clip_rectangles_are_charged_for_every_owning_item() {
    let sizes = [false, true].map(|clipped| {
        let mut drawing = Drawing::square(100);
        if clipped {
            drawing.words(30, &[0, 0, 50, 100]);
        }
        for index in 0..100 {
            drawing.words(43, &[index % 50, 0, index % 50 + 12, 15]);
        }
        media::build_vector(&drawing.finish()).unwrap().bytes()
    });
    assert!(sizes[1] - sizes[0] >= 1600);
}

#[test]
fn a_hatch_with_either_axis_visible_keeps_its_pattern() {
    for (height, zoom, min, max) in [(2., 1., 160, 240), (70., 4., 128, 240)] {
        let mut drawing = Drawing::square(100);
        drawing.words(39, &[1, 2, 255, 1]);
        drawing.words(37, &[1]);
        if height < 3. {
            drawing.words(37, &[0x8000_0008_u32 as i32]); // stock NULL_PEN
        }
        drawing.words(43, &[0, 0, 100, 100]);
        let (image, frame) = emf_on_page_sized(drawing.finish(), (70., height), [0.; 4], zoom);
        let y = ((frame.y + frame.h * 0.5) * zoom) as u32;
        let x0 = ((frame.x + 2.) * zoom) as u32;
        let x1 = ((frame.right() - 2.) * zoom) as u32;
        let (mut ink, mut paper) = (0, 0);
        for column in x0..x1 {
            let green = image.pixel(column, y)[1];
            ink += u32::from(green < min);
            paper += u32::from(green > max);
        }
        assert!(paper > 0 && ink > 0);
        if zoom > 1. {
            assert!(ink < (x1 - x0) * 3 / 4);
        }
    }
}

#[test]
fn cosmetic_metafile_pen_keeps_a_pixel_and_subpixel_dashes_form_a_solid_line() {
    for pattern in [false, true] {
        let mut drawing = Drawing::square(100);
        let (coordinate, zoom) = if pattern {
            drawing.0[8..24].copy_from_slice(&le32(&[0, 0, 1000, 1000]));
            drawing.0[72..80].copy_from_slice(&le32(&[10_000, 10_000]));
            drawing.words(95, &[1, 0, 0, 0, 0, 0x0001_0207, 80, 0, 0, 0, 2, 1, 1]);
            drawing.words(37, &[1]);
            (1000, 1.)
        } else {
            (100, 2.)
        };
        drawing.words(27, &[0, coordinate / 2]);
        drawing.words(54, &[coordinate, coordinate / 2]);
        let (image, frame) = emf_on_page(drawing.finish(), [0.; 4], zoom);
        let y = ((frame.y + frame.h * 0.5) * zoom) as u32;
        if pattern {
            let from = (frame.x + 5.) as u32;
            let to = (frame.right() - 5.) as u32;
            assert!((from..to).all(|x| image.pixel(x, y)[0] < 60));
        } else {
            let center = ((frame.x + frame.w * 0.5) * zoom) as u32;
            assert!((y - 3..=y + 3).any(|row| image.pixel(center, row)[0] < 140));
        }
    }
}

#[test]
fn raster_and_metafile_crops_keep_slivers_and_ignore_negative_sides() {
    let pixels = image::RgbaImage::from_fn(100, 100, |x, _| if x >= 50 { [255, 0, 0, 255].into() } else { [255; 4].into() });
    for (data, extension) in [(red_right_half_emf(), "emf"), (geom::picture::encode_png(&pixels.into()).unwrap(), "png")] {
        for (crop, x, y, red) in
            [([0.47, 0.47, 0.5, 0.5], 0.7, 0.7, false), ([0.5, 0.47, 0.47, 0.5], 0.3, 0.3, true), ([-0.5, 0., 0., 0.], 0.55, 0.5, true)]
        {
            let doc = inline_picture_doc(data.clone(), extension, (70., 70.), crop);
            let plan = body_layout(&doc);
            let frame = picture_box(&doc, &plan);
            let output = render_page(&doc, &plan.pages[0], 1., &RenderOptions::default());
            let pixel = sample_at(&output, frame, 1., x, y);
            assert!(if red { is_red(pixel) } else { is_paper(pixel) }, "{extension} {crop:?} {pixel:?}");
        }
    }
}

fn metafile_letters(text: &str, height: i32, weight: i32, background: Option<i32>) -> Vec<u8> {
    let mut drawing = Drawing::square(100);
    if let Some(color) = background {
        drawing.words(25, &[color]);
    }
    let mut font = le32(&[1, height, 0, 0, 0, weight, 0, 0]);
    font.extend("Arial".encode_utf16().flat_map(u16::to_le_bytes));
    font.resize(96, 0);
    drawing.0.extend(emf_rec(82, &font));
    drawing.words(37, &[1]);
    drawing.words(24, &[0]);
    let mut glyphs = le32(&[0, 0, 100, 100, 1, 0, 0, 5, 40, text.encode_utf16().count() as i32, 76, 0, 0, 0, 0, 0, 0]);
    glyphs.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    glyphs.resize(glyphs.len().next_multiple_of(4), 0);
    drawing.0.extend(emf_rec(84, &glyphs));
    drawing.finish()
}

#[test]
fn metafile_text_draws_letters_and_its_opaque_background_color() {
    for (weight, background) in [(700, None), (400, Some(255))] {
        let (output, frame) = emf_on_page(metafile_letters("WIDE", -20, weight, background), [0.; 4], 2.);
        let bounds = kurbo_rect(&frame);
        let colored = image_pixels(&output)
            .filter(|&(x, y, pixel)| {
                bounds.contains(Point::new(f64::from(x) * 0.5, f64::from(y) * 0.5))
                    && (if background.is_some() { is_red(pixel) } else { pixel[0] < 100 })
            })
            .count();
        assert!(colored > 50, "{colored}");
    }
}

#[test]
fn huge_metafile_letters_are_omitted_and_logged_once() {
    let ((output, _), ms) = elapsed_ms(|| emf_on_page(metafile_letters("WOWS", -2_000_000_000, 400, None), [0.; 4], 1.));
    assert_eq!(output.width(), 612);
    assert!(ms < 10_000.);
    let order = std::sync::atomic::Ordering::Relaxed;
    assert!(OVERSIZED_GLYPHS_NOTED.load(order));
    let latch = std::sync::atomic::AtomicBool::default();
    assert!(!note_oversized_glyphs(&latch, 0));
    assert!(!latch.load(order));
    assert!(note_oversized_glyphs(&latch, 4));
    assert!(!note_oversized_glyphs(&latch, 2));
}

#[test]
fn malformed_metafiles_keep_a_neutral_image_placeholder() {
    let (output, frame) = emf_on_page(Drawing::square(100).0, [0.; 4], 1.);
    assert_eq!(sample_at(&output, frame, 1., 0.5, 0.5), [208, 208, 208, 255]);
}

#[test]
fn preset_silhouettes_cover_their_expected_region() {
    let frame = Rect::new(10., 20., 210., 120.);
    for shape in [
        ShapeKind::Rectangle,
        ShapeKind::RoundedRectangle,
        ShapeKind::Ellipse,
        ShapeKind::Triangle,
        ShapeKind::RightTriangle,
        ShapeKind::Diamond,
        ShapeKind::Line,
        ShapeKind::Star,
        ShapeKind::Heart,
        ShapeKind::Arrow,
        ShapeKind::ArrowLeft,
        ShapeKind::ArrowUp,
        ShapeKind::ArrowDown,
        ShapeKind::TextBox,
        ShapeKind::FlowchartOr,
        ShapeKind::Frame,
        ShapeKind::StraightConnector,
        ShapeKind::ElbowConnector,
        ShapeKind::CurvedConnector,
        ShapeKind::Freeform,
    ] {
        assert!(!shape_path(shape, frame, None).elements().is_empty(), "{shape:?}");
    }
    let origin = Point::new(10., 20.);
    let diagonal = Line::new(origin, (210., 120.)).to_path(0.1);
    assert_eq!(shape_path(ShapeKind::Line, frame, None), diagonal);
    let symbol = shape_path(ShapeKind::FlowchartOr, frame, None);
    for bar in [Line::new((10., 70.), (210., 70.)), Line::new((110., 20.), (110., 120.))] {
        let rule = bar.to_path(0.1);
        assert!(symbol.elements().windows(2).any(|piece| piece == rule.elements()));
    }

    let corner = |adj, location: (f64, f64)| {
        let r = Rect::new(0., 0., 200., 100.);
        shape_path(ShapeKind::RoundedRectangle, r, adj).contains(location.into())
    };
    assert!(corner(Some(0), (1., 1.)));
    assert!(!corner(Some(3565), (1., 1.)) && corner(Some(3565), (4., 4.)));
    assert!(!corner(None, (4., 4.)));
    assert!(!corner(Some(u32::MAX), (14., 14.)) && corner(Some(u32::MAX), (100., 1.)));
}

fn placed_object(
    kind: ShapeKind,
    extent: (f32, f32),
    border: Option<(Rgb, f32)>,
    fill: Option<skaf_docs_model::fill::Fill>,
    extra: connector::ShapeExtra,
    angle: f32,
    zoom: f32,
) -> Rendered {
    use skaf_docs_model::{
        Pos,
        para::{Anchor, Float, InlineObject, Wrap},
    };
    let mut doc = Document::from_text("");
    let object = InlineObject::Shape {
        kind,
        w: extent.0,
        h: extent.1,
        fill,
        stroke: border.map(|(rgb, _)| rgb),
        stroke_width: border.map_or(0., |(_, width)| width),
        float: Float { x: 100., y: 100., h_rel: Anchor::Page, v_rel: Anchor::Page, wrap: Wrap::InFrontOfText, rot: angle, ..Default::default() },
        story: None,
        freeform: None,
        effects: Default::default(),
        extra,
    };
    doc.insert_object(&Pos::body(0, 0), object, &Default::default()).unwrap();
    let prepared = body_layout(&doc);
    render_area(&doc, &prepared.pages[0], DocRect::new(0., 0., 320., 320.), zoom, &RenderOptions::default())
}

#[test]
fn rotated_and_upright_round_rectangles_follow_the_corner_adjustment() {
    use skaf_docs_model::fill::Fill;
    for angle in [0., 90.] {
        for (corner, decisive) in [(Some(0), 0), (None, 255)] {
            let metadata = connector::ShapeExtra { corner, ..Default::default() };
            let picture = placed_object(ShapeKind::RoundedRectangle, (200., 200.), None, Some(Fill::solid(BLACK)), metadata, angle, 1.);
            assert_eq!(picture.pixel(103, 103)[0], decisive);
            assert_eq!(picture.pixel(200, 200)[0], 0);
        }
    }
}

#[test]
fn preset_and_connector_lines_honor_end_caps_and_dotted_gaps() {
    use skaf_docs_model::line_dash::LineDash;
    for shape in [ShapeKind::Line, ShapeKind::StraightConnector] {
        for cap in [LineCap::Flat, LineCap::Square, LineCap::Round] {
            let extra = connector::ShapeExtra { cap, ..Default::default() };
            let thick = placed_object(shape, (40., 0.), Some((BLACK, 10.)), None, extra.clone(), 0., 4.);
            let visible = |x, y| thick.pixel(x, y)[0] < 80;
            assert!(visible(404, 400));
            assert_eq!(visible(388, 400), cap != LineCap::Flat);
            assert_eq!(visible(384, 384), cap == LineCap::Square);
            let extra = connector::ShapeExtra { dash: LineDash::SystemDot, ..extra };
            let dotted = placed_object(shape, (40., 0.), Some((BLACK, 4.)), None, extra, 0., 4.);
            let (dot, gap) = if cap == LineCap::Flat { (408, 424) } else { (402, 416) };
            for (x, expected) in [(dot, true), (gap, false), (gap + 16, true)] {
                assert_eq!(dotted.pixel(x, 400)[0] < 80, expected, "{shape:?} {cap:?} {x}");
            }
        }
    }
}

#[test]
fn dash_patterns_reach_rectangle_borders_and_the_elbow_hairline() {
    use skaf_docs_model::line_dash::LineDash;
    for (shape, width, zoom, first, gap, row) in [(ShapeKind::Rectangle, 1., 4., 406, 422, 400), (ShapeKind::ElbowConnector, 0., 8., 812, 832, 800)] {
        for dash in [LineDash::Dash, LineDash::Solid] {
            let is_dashed = dash == LineDash::Dash;
            let extra = connector::ShapeExtra { dash, ..Default::default() };
            let image = placed_object(shape, (70., 28.), Some((Rgb(192, 0, 0), width)), None, extra, 0., zoom);
            assert!(image.pixel(first, row)[1] < 80);
            if is_dashed {
                assert_eq!(image.pixel(gap, row), [255; 4]);
            } else {
                assert!(image.pixel(gap, row)[1] < 80);
            }
        }
    }
}

#[test]
fn rasterizer_bounds_curve_expansion_and_invalid_dash_patterns() {
    use skaf_docs_model::graphic::PathSeg;
    let control = |distance| {
        let mut outline = BezPath::new();
        outline.move_to(Point::ZERO);
        outline.curve_to((distance, 0.), (distance, distance), (0., distance));
        outline
    };
    for (zoom, value, safe) in [(1., 500., true), (4., 200_000., true), (1., 1.0e15, false), (1.0e12, 10., false), (1., f64::NAN, false)] {
        assert_eq!(path_extent_ok(Affine::scale(zoom), &control(value)), safe);
    }

    let paint_line = |segments| {
        let line = Draw::Path {
            segs: vec![PathSeg::Move(10., 20.), PathSeg::Line(190., 20.)],
            fill: None,
            stroke: Some(BLACK),
            stroke_width: 4.,
            cap: LineCap::Flat,
            dash: segments,
        };
        render_items(&Document::new(), &[line], DocRect::new(0., 0., 200., 40.), 1., &RenderOptions::default())
    };
    let ((), elapsed) = elapsed_ms(|| {
        for unsafe_pattern in [vec![1e-30, 1e-30], vec![1e-30], vec![-1., 2.], vec![f32::NAN, 1.], vec![f32::INFINITY, 1.], vec![0., 0.]] {
            let image = paint_line(unsafe_pattern);
            assert!((12..188).all(|x| image.pixel(x, 20)[3] > 200));
        }
    });
    assert!(elapsed < 10_000.);
    let result = paint_line(vec![10., 10.]);
    assert!(result.pixel(15, 20)[3] > 200);
    assert_eq!(result.pixel(25, 20)[3], 0);
    assert_eq!(safe_dashes([3., 1.], 1000.), [3., 1.]);
    assert!(safe_dashes([0.001, 0.001], 1000.).is_empty());
    assert!(safe_dashes(std::iter::repeat_n(1., 200_000), 1.).is_empty());
}

#[test]
fn snapped_rules_measure_width_and_position_across_the_rule() {
    let uniform = [0.5, 0.6, 0.75].into_iter().flat_map(|zoom| {
        [1., 1.25].map(move |scale| {
            let k = zoom * scale * 96. / 72.;
            (k, k)
        })
    });
    for (kx, ky) in uniform.chain([(2., 2.002), (2.002, 2.), (2.933, 2.9334), (1.3333, 1.3329)]) {
        let view = Affine::new([kx, 0., 0., ky, 37.3, 12.9]);
        assert!(is_upright(view));
        let mut last = [0.; 2];
        for index in 0..40 {
            let coordinate = 10. + f64::from(index) * 17.37;
            for (horizontal, ends, scale, offset) in
                [(true, (5., coordinate, 400., coordinate), ky, 12.9), (false, (coordinate, 5., coordinate, 400.), kx, 37.3)]
            {
                let (width, (x, y)) = snap_rule(view, ends, 0.5).unwrap();
                let center = (coordinate + if horizontal { y } else { x }) * scale + offset;
                let edge = center - width / 2.;
                let unadjusted = coordinate * scale + offset;
                assert!(width >= 1. && width.fract() == 0.);
                assert!((edge - edge.round()).abs() < 1e-9);
                assert!((center - unadjusted).abs() <= width / 2. + 0.5 + 1e-9);
                let axis = usize::from(horizontal);
                if index > 0 {
                    assert_eq!(last[axis], width);
                }
                last[axis] = width;
            }
        }
        assert_eq!((rule_scale(view, true), rule_scale(view, false)), (ky, kx));
        if kx == ky {
            assert_eq!(last[0], last[1]);
        }
    }
    let unequal = Affine::scale_non_uniform(2., 2.002);
    let (width, (_, offset)) = snap_rule(unequal, (5., 250., 400., 250.), 0.5).unwrap();
    assert_eq!(width, 1.);
    assert!(((250. + offset) * 2.002 - 500.5).abs() < 1e-9);
    assert!(snap_rule(Affine::rotate(0.3), (0., 0., 9., 0.), 0.5).is_none());
    assert!(snap_rule(Affine::scale(2.), (0., 0., 9., 4.), 0.5).is_none());
}

fn record_geometry(items: Vec<Item>) -> usize {
    media::geometry_bytes(&Picture { extent: [10., 10.], items, ..Default::default() })
}

#[test]
fn geometry_memory_counts_shared_pattern_and_clip_storage_once() {
    use skaf_docs_metafile::{ClipPath, Tile};
    let tile = Arc::new(Tile::pattern(1000, 1000, vec![0; 4_000_000], [1.; 2], [0.; 2]).unwrap());
    let pattern = || Item::Pattern { segs: vec![Seg::Extend([1., 2.]); 1000], even_odd: false, tile: Arc::clone(&tile), region: None, clips: vec![] };
    let base = record_geometry(vec![]);
    let one = record_geometry(vec![pattern()]);
    let two = record_geometry(vec![pattern(), pattern()]);
    assert!(one - base >= 4_000_000 + 1000 * std::mem::size_of::<Seg>());
    assert!(two - one < 1_000_000);

    let sharing = Arc::new(ClipPath::new(vec![Seg::Extend([1., 2.]); 100_000], false));
    let bitmap = |clips, region| Item::Bitmap {
        rect: [0., 0., 1., 1.],
        transform: [1., 0., 0., 1., 0., 0.],
        width: 1,
        height: 1,
        rgba: vec![],
        region,
        clips,
    };
    let plain = record_geometry(vec![bitmap(vec![], None)]);
    let with = record_geometry(vec![bitmap(vec![Arc::clone(&sharing)], None), bitmap(vec![sharing], None)]);
    let clip = 100_000 * std::mem::size_of::<Seg>();
    assert!((clip..2 * clip).contains(&(with - 2 * plain)));
    assert!(record_geometry(vec![bitmap(vec![], Some(vec![[0.; 4]; 1000]))]) - plain >= 16_000);
}

#[test]
fn geometry_budget_counts_reserved_path_storage_and_boxed_text() {
    use skaf_docs_metafile::{Font, HAlign, LineStyle, Text, VAlign};
    let line = |segments, dash| Item::Path {
        segs: segments,
        fill: None,
        stroke: None,
        line: LineStyle { dash, ..Default::default() },
        even_odd: false,
        region: None,
        clips: Vec::new(),
    };
    let small = || vec![Seg::Extend([1., 2.]); 2];
    let tight = record_geometry(vec![line(small(), vec![1.; 2])]);
    let mut segments = Vec::with_capacity(10_000);
    segments.extend(small());
    let mut dash = Vec::with_capacity(1000);
    dash.extend([1.; 2]);
    let reserved = record_geometry(vec![line(segments, dash)]);
    assert!(reserved - tight >= 9000 * std::mem::size_of::<Seg>() + 990 * std::mem::size_of::<f32>());
    let solid = record_geometry(vec![line(small(), vec![])]);
    let dashed = record_geometry(vec![line(small(), vec![1.; 16])]);
    assert_eq!(dashed - solid, 16 * std::mem::size_of::<f32>());

    let words = |family: &str| {
        Item::Text(Box::new(Text {
            transform: [1., 0., 0., 1., 0., 0.],
            font: Font { family: family.to_string(), ..Default::default() },
            text: "Label".into(),
            dx: vec![1., 2., 3., 4., 5.],
            color: [0, 0, 0, 255],
            background: None,
            h_align: HAlign::Left,
            v_align: VAlign::Top,
            clip: None,
            region: None,
            clips: Vec::new(),
        }))
    };
    let bare = record_geometry(vec![words("")]);
    let family = "Fallback Label Face";
    assert_eq!(record_geometry(vec![words(family)]) - bare, family.len());
    assert!(bare - record_geometry(vec![]) >= std::mem::size_of::<Text>());
}

fn invalid_pixels() -> [(Vec<u8>, &'static str); 3] {
    let mut truncated =
        geom::picture::encode_png(&image::RgbaImage::from_fn(16, 8, |x, y| [(x * 15) as u8, (y * 30) as u8, 200, 255].into()).into()).unwrap();
    truncated.truncate(truncated.len() - 24);
    [(b"non-picture".to_vec(), "bin"), (truncated, "png"), (vec![1, 0, 0, 0, 88, 0, 0, 0], "emf")]
}

#[test]
fn undecodable_pictures_keep_the_reference_gray_boxes() {
    use skaf_docs_model::{Pos, para::InlineObject};
    let mut doc = Document::from_text("");
    for (data, extension) in invalid_pixels() {
        let key = doc.add_media(data, extension);
        doc.insert_object(
            &Pos::body(0, 0),
            InlineObject::Image {
                media: key,
                w: 60.,
                h: 40.,
                alt: String::new(),
                crop: [0.; 4],
                fx: Default::default(),
                float: Default::default(),
                ole: None,
            },
            &Default::default(),
        )
        .unwrap();
    }
    let plan = body_layout(&doc);
    let images = page_display(&doc, &plan.pages[0], &DisplayOptions::default());
    assert_eq!(images.iter().filter(|draw| matches!(draw, Draw::Image { .. })).count(), 3);
    let frame = render_page(&doc, &plan.pages[0], 1., &RenderOptions::default());
    let digest = frame.pixels.iter().fold(0xcbf29ce484222325u64, |accumulator, &byte| (accumulator ^ u64::from(byte)).wrapping_mul(0x100000001b3));
    assert_eq!(digest, 0x79f9f1d3602a9925);
}

fn placeholder_mask(bytes: Vec<u8>) -> Vec<Vec<u8>> {
    let doc = inline_picture_doc(bytes, "png", (200., 150.), [0.; 4]);
    let placed = body_layout(&doc);
    let rect = picture_box(&doc, &placed);
    let painted = render_page(&doc, &placed.pages[0], 1., &RenderOptions::default());
    let (x0, y0) = (rect.x.ceil() as u32, rect.y.ceil() as u32);
    let (x1, y1) = (rect.right().floor() as u32, rect.bottom().floor() as u32);
    (y0..y1).map(|y| (x0..x1).map(|x| painted.pixel(x, y)[0]).collect()).collect()
}

#[test]
fn only_oversize_raster_placeholders_have_three_centered_lines_of_text() {
    let oversized = ihdr_only_png(8333, 8333);
    assert!(decode_pixmap(&oversized).is_none());
    let large = placeholder_mask(oversized);
    let damage = placeholder_mask(b"\x89PNG\r\n\x1a\njunk".to_vec());
    let ink = |sample: u8| sample < 144;
    for raster in [&large, &damage] {
        assert!(raster.iter().flatten().any(|&value| value == 208));
    }
    assert!(damage.iter().flatten().all(|&value| !ink(value)));
    let mut rows = Vec::new();
    let mut columns = Vec::new();
    for (y, line) in large.iter().enumerate() {
        let active = line.iter().copied().enumerate().filter(|(_, channel)| ink(*channel)).map(|(x, _)| x).collect::<Vec<_>>();
        if !active.is_empty() {
            rows.push(y);
            columns.extend(active);
        }
    }
    let min_y = rows[0];
    let max_y = rows[rows.len() - 1];
    assert!(((min_y + max_y) as f64 / 2. - large.len() as f64 / 2.).abs() < 3.);
    let min_x = *columns.iter().min().unwrap();
    let max_x = *columns.iter().max().unwrap();
    assert!(((min_x + max_x) as f64 / 2. - large[0].len() as f64 / 2.).abs() < 3.);
    let gaps = rows.windows(2).filter(|pair| pair[1] > pair[0] + 1).count();
    assert_eq!(gaps, 2);
    let first_bottom = rows.windows(2).find(|pair| pair[1] > pair[0] + 1).unwrap()[0];
    let first = &large[min_y..=first_bottom];
    let start = (0..first[0].len()).find(|&x| first.iter().any(|row| ink(row[x]))).unwrap();
    assert!(first.iter().filter(|row| ink(row[start]) || ink(row[start + 1])).count() >= 5);
}
