use super::*;
use skaf_docs_model::para::{Float, LINE_BREAK, ShapeKind};
use skaf_docs_model::props::{CharProps, LineSpacing, NumRef};
use skaf_docs_model::{ListKind, OdfLayout, PartKind};

fn first_body(page: &Page) -> &ParaLayout {
    page.items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, para, .. } => Some(para.as_ref()),
            _ => None,
        })
        .unwrap()
}

fn inline_doc(objects: impl IntoIterator<Item = InlineObject>, spacing: LineSpacing, formatting: CharProps, manual_break: bool) -> Document {
    let mut paragraph = Paragraph::new();
    paragraph.props.line_spacing = Some(spacing);
    for object in objects {
        paragraph.insert_object(paragraph.len(), object, &formatting).unwrap();
    }
    if manual_break {
        paragraph.insert_text(paragraph.len(), &LINE_BREAK.to_string(), &formatting).unwrap();
    }
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(paragraph)];
    doc
}

fn same(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.01, "{actual} vs {expected}");
}

fn default_picture(width: f32, height: f32) -> InlineObject {
    picture(width, height, Float::default())
}

#[test]
fn percentage_line_spacing_adds_font_leading_without_scaling_an_inline_picture() {
    crate::test_fonts();
    let arial = CharProps { font: Some("Arial".into()), size: Some(10.0), ..Default::default() };
    for (multiple, font, manual_break) in std::iter::once((1.15, CharProps::default(), false))
        .chain([1.0, 1.15, 2.0].into_iter().flat_map(|multiple| [false, true].map(|line_break| (multiple, arial.clone(), line_break))))
    {
        let doc = inline_doc([default_picture(144.0, 144.0)], LineSpacing::Multiple(multiple), font, manual_break);
        let view = lay(&doc);
        let text = first_body(&view.pages[0]);
        let line = &text.lines[0];
        let style = &text.styles[text.clusters[0].style as usize];
        let font = style.ascent + style.descent;
        same(line.height, (144.0 + font * (multiple - 1.0)).max(font * multiple));
        same(line.baseline - line.top, 144.0);
        assert_eq!(line.end, if manual_break { para::LineEnd::LineBreak } else { para::LineEnd::Para });
    }
}

fn inline_box(id: u32, hidden: bool) -> InlineObject {
    let mut object = picture(90.0, 144.0, Float { hidden, ..Default::default() });
    if let InlineObject::Shape { kind, story, .. } = &mut object {
        *kind = ShapeKind::TextBox;
        *story = Some(id);
    }
    object
}

#[test]
fn only_a_visible_text_box_preserves_font_descent_beside_an_inline_picture() {
    let font = CharProps { font: Some("Arial".into()), size: Some(10.0), ..Default::default() };
    for (hidden, picture, spacing) in [
        (false, false, 1.0),
        (false, true, 1.0),
        (false, false, 1.15),
        (false, true, 1.15),
        (false, false, 2.0),
        (false, true, 2.0),
        (true, true, 1.0),
    ] {
        let mut doc = Document::new();
        let id = doc.add_part(PartKind::TextBox, vec![skaf_docs_model::para_block(Paragraph::with_text("Box content", Default::default()))]);
        let objects = std::iter::once(inline_box(id, hidden)).chain(picture.then(|| default_picture(90.0, 144.0)));
        doc.body = inline_doc(objects, LineSpacing::Multiple(spacing), font.clone(), false).body;
        let view = lay(&doc);
        let text = first_body(&view.pages[0]);
        let line = &text.lines[0];
        if hidden {
            same(line.height, 144.0);
        } else {
            let style = &text.styles[text.clusters[0].style as usize];
            let visual_height = text.clusters.iter().map(|cluster| cluster.obj_h).fold(0.0, f32::max);
            assert!(visual_height > style.ascent && line.height.is_finite());
            let natural = style.ascent + style.descent;
            same(line.height, (visual_height + style.descent + (spacing - 1.0) * natural).max(natural * spacing));
            same(line.baseline - line.top, visual_height);
        }
    }
}

#[test]
fn odf_preserves_fractional_twips_and_a_natural_height_for_small_images() {
    let fractional = 72.0 * 2.5 / 2.54;
    let mut doc = inline_doc([default_picture(100.0, fractional)], LineSpacing::Multiple(1.0), CharProps::default(), false);
    let mut cache = LayoutCache::new();
    let mut height = |doc: &Document| {
        let view = layout(doc, &mut cache, &LayoutOptions::default());
        first_body(&view.pages[0]).lines[0].text_asc
    };
    let original = height(&doc);
    doc.settings.odf = Some(OdfLayout::default());
    let odf = height(&doc);
    assert!((odf - fractional).abs() < 0.001 && original < odf && odf - original < 0.05);
    doc.settings.odf = None;
    assert_eq!(height(&doc), original);
    for size in [3.5, 40.0] {
        let mut doc = inline_doc([default_picture(200.0, size)], LineSpacing::Multiple(1.0), CharProps::default(), false);
        doc.settings.odf = Some(OdfLayout::default());
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.space_after = Some(0.0);
        let view = lay(&doc);
        let line = &first_body(&view.pages[0]).lines[0];
        if size == 3.5 {
            assert!(line.height > 10.0);
        } else {
            same(line.height, 40.0);
        }
    }
}

fn bottom_picture(room: f32, height: f32, spacing: f32) -> DocLayout {
    let mut doc = Document::from_text("Before");
    let after = doc.last_section.text_height() - 20.0 - room;
    let props = &mut doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
    props.line_spacing = Some(LineSpacing::fixed(20.0));
    props.space_before = Some(0.0);
    props.space_after = Some(after);
    let mut picture = Paragraph::new();
    picture.props.line_spacing = Some(LineSpacing::Multiple(spacing));
    picture.props.space_before = Some(0.0);
    picture.insert_object(0, default_picture(100.0, height), &Default::default()).unwrap();
    doc.body.push(skaf_docs_model::para_block(picture));
    lay(&doc)
}

fn image_ascent(view: &DocLayout, minimum: f32) -> Option<f32> {
    view.pages[0].items.iter().find_map(|item| match item {
        Placed::Lines { para, l0, .. } => {
            let ascent = para.lines[*l0].text_asc;
            (ascent >= minimum).then_some(ascent)
        }
        _ => None,
    })
}

#[test]
fn inline_pictures_fit_using_whole_twips_without_requiring_room_for_leading() {
    let view = bottom_picture(400.0, 400.05 - 1.0 / 12_700.0, 1.0);
    assert!((image_ascent(&view, 399.0).unwrap() - 400.0).abs() < 0.001);
    assert!(image_ascent(&bottom_picture(400.0, 400.06, 1.0), 399.0).is_none());
    for (room, fits) in [(57.0, true), (56.4, false)] {
        assert_eq!(image_ascent(&bottom_picture(room, 56.7, 1.5), 56.7).is_some(), fits);
    }
}

#[test]
fn text_ascent_and_descent_reference_the_font_with_multiple_and_exact_spacing() {
    crate::test_fonts();
    for (multiple, baseline_share) in [(1.15, 1.0), (2.0, 1.0), (0.8, 0.8)] {
        let mut doc = Document::from_text(&"Branches hang above the canal here. ".repeat(30));
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.line_spacing = Some(LineSpacing::Multiple(multiple));
        let view = lay(&doc);
        let text = first_body(&view.pages[0]);
        assert!(text.lines.len() > 1);
        for line in &text.lines {
            same(line.baseline - line.top, text.styles[0].ascent * baseline_share);
        }
    }
    let mut doc = Document::from_text("Exact");
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.line_spacing = Some(LineSpacing::fixed(30.0));
    let view = lay(&doc);
    let body = first_body(&view.pages[0]);
    let line = &body.lines[0];
    same(line.top + line.height - line.baseline, body.styles[0].descent);
}

#[test]
fn larger_list_labels_do_not_inflate_the_inline_picture_line_height() {
    crate::test_fonts();
    for spacing in [LineSpacing::Multiple(1.25), LineSpacing::minimum(12.0)] {
        let mut doc = inline_doc([default_picture(144.0, 144.0)], spacing, CharProps::default(), false);
        let lists = Arc::make_mut(&mut doc.numbering);
        let list = lists.add_list(ListKind::Bullet);
        lists.abstracts[0].levels[0].chr.size = Some(24.0);
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.numbering = Some(NumRef::new(list, 0));
        let view = lay(&doc);
        let text = first_body(&view.pages[0]);
        let first = &text.lines[0];
        let style = &text.styles[text.clusters[0].style as usize];
        let extra = match spacing {
            LineSpacing::Multiple(m) => (m - 1.0) * (style.ascent + style.descent),
            _ => style.descent,
        };
        same(first.height, 144.0 + extra);
        same(first.baseline - first.top, 144.0);
    }
}

#[test]
fn odf_reserves_paragraph_padding_even_without_a_border() {
    let mut doc = Document::from_text("Before\nPadded\nAfter");
    for index in 0..3 {
        let props = &mut doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props;
        props.space_before = Some(0.0);
        props.space_after = Some(0.0);
    }
    let padding = Border { style: BorderStyle::None, color: None, metrics: From::from((0.0, 20.0)) };
    doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.borders = Some(Borders::box_(padding));
    let measure = |doc: &Document| {
        let view = lay(doc);
        let padded = view.caret(&Pos::body(1, 0)).unwrap();
        (padded.x, padded.top, view.caret(&Pos::body(2, 0)).unwrap().top)
    };
    let plain = measure(&doc);
    doc.settings.odf = Some(OdfLayout::default());
    let padded = measure(&doc);
    same(padded.0 - plain.0, 20.0);
    same(padded.1 - plain.1, 20.0);
    same(padded.2 - plain.2, 40.0);
}

#[test]
fn body_content_starts_after_a_tall_header_plus_its_explicit_gap() {
    crate::test_fonts();
    let mut doc = Document::from_text("Body");
    let mut paragraph = Paragraph::new();
    paragraph.props.space_after = Some(0.0);
    paragraph.insert_object(0, default_picture(100.0, 80.0), &Default::default()).unwrap();
    doc.last_section.headers.default = Some(doc.add_part(PartKind::Header, vec![skaf_docs_model::para_block(paragraph)]));
    let view = lay(&doc);
    let end = view.pages[0]
        .header
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, y, .. } => Some(y + para.height),
            _ => None,
        })
        .unwrap();
    assert!(end > doc.last_section.margin_top);
    for gap in [0.0, 14.0] {
        doc.last_section.header_gap = gap;
        let view = lay(&doc);
        let start = view.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { story: StoryRef::Body, y, .. } => Some(*y),
                _ => None,
            })
            .unwrap();
        same(start, end + gap);
    }
}

fn placed_object(text: &ParaLayout) -> &crate::para::Cluster {
    text.clusters.iter().find(|cluster| matches!(cluster.kind, para::ClKind::Object(_))).unwrap()
}

#[test]
fn inline_picture_effects_reserve_extra_width_and_height_and_keep_the_image_inside() {
    crate::test_fonts();
    let effect = Float { effect: [6.0, 12.0, 18.0, 27.0], ..Default::default() };
    let object = picture(100.0, 50.0, effect);
    let doc = inline_doc([object.clone()], LineSpacing::Multiple(1.0), CharProps::default(), false);
    let view = lay(&doc);
    let metrics = placed_object(first_body(&view.pages[0]));
    assert_eq!((metrics.adv, metrics.obj_h), (124.0, 89.0));
    let ink = display::inline_rect(Some(&object), 10.0, 200.0, metrics.adv, (metrics.obj_h, metrics.obj_d), metrics.adv, true);
    assert_eq!(ink, Rect::new(16.0, 123.0, 100.0, 50.0));
}

#[test]
fn shifting_picture_baselines_changes_ascent_and_descent_without_scaling_the_picture() {
    for (offset, ascent, descent, drawn_top) in
        [(0.0, 30.0, 0.0, None), (-30.0, 0.0, 30.0, Some(100.0)), (-500.0, -470.0, 500.0, Some(100.0)), (6.0, 36.0, -6.0, Some(64.0))]
    {
        let object = default_picture(40.0, 30.0);
        let chr = CharProps { position: Some(offset), ..Default::default() };
        let doc = inline_doc([object.clone()], LineSpacing::Multiple(1.0), chr, false);
        let view = lay(&doc);
        let text = first_body(&view.pages[0]);
        let metrics = placed_object(text);
        assert_eq!((metrics.obj_h, metrics.obj_d), (ascent, descent));
        if let Some(expected) = drawn_top {
            let ink = display::inline_rect(Some(&object), 0.0, 100.0, metrics.adv, (ascent, descent), metrics.adv, true);
            assert_eq!((ink.y, ink.h), (expected, 30.0));
        }
        if offset < 0.0 {
            let first = &text.lines[0];
            assert!(first.top + first.height - first.baseline >= descent - 0.01);
        }
    }
}

#[test]
fn rotated_inline_frames_keep_their_center_and_clip_only_unreserved_overhang() {
    for (degrees, bare_turn, compat, expected) in [
        (90.0, true, 12, (120.0, 60.0)),
        (45.0, true, 12, (120.0, 60.0)),
        (180.0, true, 12, (120.0, 60.0)),
        (90.0, true, 15, (60.0, 120.0)),
        (45.0, true, 15, (60.0, 120.0)),
        (135.0, true, 15, (120.0, 60.0)),
        (270.0, true, 15, (60.0, 120.0)),
        (90.0, false, 12, (60.0, 120.0)),
        (45.0, false, 15, (127.0, 127.0)),
    ] {
        let object = picture(120.0, 60.0, Float { rot: degrees, bare_turn, ..Default::default() });
        let mut doc = inline_doc([object.clone()], LineSpacing::Multiple(1.0), CharProps::default(), false);
        doc.settings.compat_mode = Some(compat);
        let view = lay(&doc);
        let page = &view.pages[0];
        let metrics = placed_object(first_body(page));
        let (width, height) = (metrics.adv, metrics.obj_h);
        assert_eq!((width.round(), height.round()), expected);
        let ink = display::inline_rect(Some(&object), 0.0, 200.0, width, (height, metrics.obj_d), width, compat >= 15);
        assert_eq!((ink.w, ink.h), (120.0, 60.0));
        assert_eq!((ink.x + ink.w * 0.5, ink.y + ink.h * 0.5), (width * 0.5, 200.0 - height * 0.5));
        let (sine, cosine) = f64::from(degrees).to_radians().sin_cos();
        let overhang = bare_turn && f64::from(height) < 120.0 * sine.abs() + 60.0 * cosine.abs() - 0.1;
        let clips: Vec<_> = display::page_display(&doc, page, &Default::default())
            .into_iter()
            .filter_map(|draw| match draw {
                display::Draw::Clip { rect, .. } => Some(rect),
                _ => None,
            })
            .collect();
        assert_eq!(clips.len(), usize::from(overhang));
        if let Some(clip) = clips.first() {
            assert!(clip.h >= height && clip.w > 4000.0);
        }
    }
}

#[test]
fn mixed_font_lines_add_leading_from_the_largest_single_font_height() {
    let fonts = [("Inter", 12.0), ("Source Serif 4", 10.5)];
    let style = |(family, size): (&str, f32)| CharProps { font: Some(family.into()), size: Some(size), ..Default::default() };
    let measure = |fonts: &[(&str, f32)], multiple, make_picture| {
        let mut paragraph = Paragraph::new();
        for &font in fonts {
            paragraph.push_text("run ", &style(font));
        }
        if make_picture {
            paragraph.insert_object(paragraph.len(), default_picture(30.0, 40.0), &style(fonts[0])).unwrap();
        }
        paragraph.props.line_spacing = Some(LineSpacing::Multiple(multiple));
        let mut doc = Document::new();
        doc.body = vec![skaf_docs_model::para_block(paragraph)];
        let view = lay(&doc);
        first_body(&view.pages[0]).lines[0].height
    };
    let tallest = measure(&fonts[..1], 1.0, false).max(measure(&fonts[1..], 1.0, false));
    let mixed = measure(&fonts, 1.0, false);
    let picture = measure(&fonts, 1.0, true);
    assert!(mixed > tallest + 0.1 && picture > mixed);
    for (has_picture, height) in [(false, mixed), (true, picture)] {
        for multiplier in [1.5, 2.0] {
            same(measure(&fonts, multiplier, has_picture), height + (multiplier - 1.0) * tallest);
        }
    }
}

#[test]
fn collapsed_effect_edges_keep_the_ink_origin_and_do_not_invert_the_frame() {
    let anchor = Float { effect: [7., 6., 4., 8.], ..Default::default() };
    let photo = picture(48., 16., anchor);
    let rect = display::inline_rect(Some(&photo), 18., 34., 5., (-2., 9.), 100., true);
    assert_eq!(rect, Rect::new(25., 40., 0., 0.));
    assert_eq!(display::inline_rect(None, 18., 34., 5., (-2., 9.), 100., true), Rect::new(18., 34., 5., 7.));
}
