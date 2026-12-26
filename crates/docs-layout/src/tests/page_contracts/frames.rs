use super::*;
use crate::hit::Caret;
use crate::tests::page_contracts::field_pages::equation_numbers;
use skaf_docs_model::{
    para::{Anchor, Float, Wrap},
    props::{LineSpacing, NumRef, Rgb, TextFrame},
};

const WIDTH: f32 = 156.;
const X: f32 = 338.;
const Y: f32 = 183.;
const LONG: &str = "Survey notes include an inventory of every marked location on the riverbank.";

fn page_frame(x: f32, y: f32, width: f32, wrap: &str) -> TextFrame {
    TextFrame {
        extent: From::from((Some(width), None, false)),
        horizontal: From::from((x, None, "page".into(), 0.)),
        vertical: From::from((y, None, "page".into(), 0.)),
        wrap: wrap.into(),
        ..Default::default()
    }
}

fn exact_frame(x: f32, y: f32, width: f32, height: f32, wrap: &str) -> TextFrame {
    {
        let (value_h, value_h_exact, mut frame) = (Some(height), true, page_frame(x, y, width, wrap));
        frame.extent.h = value_h;
        frame.extent.h_exact = value_h_exact;
        frame
    }
}

fn set_frame(doc: &mut Document, block: usize, frame: TextFrame) {
    doc.para_mut(StoryRef::Body, &Path::top(block)).unwrap().props.frame = Some(frame);
}

fn at(layout: &DocLayout, block: usize, byte: usize) -> Caret {
    layout.caret(&Pos::body(block, byte)).unwrap()
}

fn close(actual: f32, target: f32) {
    assert!((actual - target).abs() < 0.5, "expected {target}, got {actual}");
}

#[test]
fn print_page_coordinates_and_reading_order_diverge_for_absolute_frames() {
    crate::test_fonts();
    let text = "Inset caption";
    let mut doc = Document::from_text(&format!("Survey\nMap\nNorth bank\nAccess\nWarning\n{text}\nEast bank"));
    set_frame(&mut doc, 5, page_frame(X, Y, WIDTH, "notBeside"));
    let note = footnote(&mut doc, &Pos::body(5, text.len()), "The survey was completed on Tuesday.");
    let mut margin_frame = page_frame(0., 0., WIDTH, "notBeside");
    margin_frame.horizontal.anchor = "margin".into();
    set_frame(&mut doc, 6, margin_frame);

    let print = lay(&doc);
    let absolute = at(&print, 5, 0);
    close(absolute.x, X);
    close(absolute.top, Y);
    assert!(print.caret(&doc.start_of(StoryRef::part(note))).is_some());
    let flowed = at(&print, 6, 0);
    close(flowed.x, doc.last_section.margin_left);
    assert!(flowed.top > absolute.top);

    let read =
        layout(&doc, &mut LayoutCache::new(), &LayoutOptions { view: ViewMode::Read, web_width: 244., read_height: 385., ..Default::default() });
    let start = at(&read, 5, 0);
    let end = at(&read, 5, text.len());
    let preceding = at(&read, 4, 0);
    let width = read.pages[start.page].w;
    assert!(start.x >= 0. && end.x <= width);
    assert!(start.page > preceding.page || start.top >= preceding.top + preceding.height - 0.5);
    assert!(absolute.x > width && (absolute.top - start.top).abs() > 1.);
}

#[test]
fn frames_without_y_follow_their_paragraphs_and_respect_horizontal_size() {
    crate::test_fonts();
    for (width, x) in [(None, 0.), (Some(WIDTH), 0.), (Some(WIDTH), X)] {
        let mut doc = Document::from_text(&format!("Introduction\n{LONG}\n{LONG}\nAfter the notes"));
        for block in [1, 2] {
            let mut frame = page_frame(x, 0., WIDTH, "around");
            frame.extent.w = width;
            set_frame(&mut doc, block, frame);
        }
        let layout = lay(&doc);
        let initial = at(&layout, 0, 0);
        let expected_x = if x == 0. { initial.x } else { x };
        let mut previous = initial.top;
        for block in 1..=2 {
            let start = at(&layout, block, 0);
            let end = at(&layout, block, LONG.len());
            close(start.x, expected_x);
            assert!(start.top > previous);
            if let Some(width) = width {
                assert!(end.top > start.top && end.x < start.x + width + 0.5);
            }
            previous = end.top;
        }
        assert!(at(&layout, 3, 0).top > previous);
    }

    let mut doc = Document::from_text("Introduction\nNote");
    let right = {
        let (value_x_align, mut frame) = (Some("right".into()), page_frame(0., 0., WIDTH, "notBeside"));
        frame.horizontal.alignment = value_x_align;
        frame
    };
    set_frame(&mut doc, 1, right);
    let layout = lay(&doc);
    let start = at(&layout, 1, 0);
    close(start.x, layout.pages[0].w - WIDTH);
    assert!(start.x > at(&layout, 0, 0).x + 300.);
}

#[test]
fn wrapping_a_fixed_frame_handles_page_break_requests_and_full_pages() {
    crate::test_fonts();
    for wrap in ["around", "notBeside"] {
        for page_break in [false, true] {
            let mut doc = Document::from_text("Chart label\nFirst body paragraph");
            let margins = &doc.last_section;
            let left = margins.margin_left;
            let top = margins.margin_top;
            set_frame(&mut doc, 0, exact_frame(left, top, WIDTH, 106., wrap));
            doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.page_break_before = Some(page_break);
            let measured = lay(&doc);
            let flow = at(&measured, 1, 0);
            assert_eq!((measured.pages.len(), flow.page), (1, 0));
            if wrap == "around" {
                assert!(flow.x >= left + WIDTH - 0.5 && flow.top < top + 106.);
            } else {
                assert!(flow.top >= top + 106. - 0.5);
            }
        }
    }
    let mut full = Document::from_text("Full-height contents\nResume here");
    let top = full.last_section.margin_top;
    let frame = exact_frame(full.last_section.margin_left, top, WIDTH, full.last_section.page_h - top, "notBeside");
    set_frame(&mut full, 0, frame);
    let next = at(&lay(&full), 1, 0);
    assert_eq!(next.page, 1);
    assert!(next.top < top + 106.);
}

#[test]
fn a_fixed_frame_outside_the_margin_still_obstructs_negative_indents() {
    crate::test_fonts();
    for rtl in [false, true] {
        let mut doc = Document::from_text("Margin frame\nNegative indent");
        let x = if rtl { doc.last_section.page_w - 46. } else { 0. };
        let top = doc.last_section.margin_top;
        let frame = exact_frame(x, top, 46., doc.last_section.page_h - top, "notBeside");
        set_frame(&mut doc, 0, frame);
        let body = &mut doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props;
        body.indent_left = Some(-72.);
        body.bidi = Some(rtl);
        assert_eq!(at(&lay(&doc), 1, 0).page, 1, "direction {rtl}");
    }
}

#[test]
fn right_alignment_uses_measured_width_only_when_no_width_is_declared() {
    crate::test_fonts();
    let mut doc = Document::from_text("Opening\nScale\nFixed width\nMap\nClosing");
    let page_width = 448.;
    doc.last_section.page_w = page_width;
    doc.last_section.page_h = 607.;
    doc.last_section.margin_left = 38.;
    doc.last_section.margin_right = 38.;
    let automatic = {
        let (value_w, value_x_align, mut frame) = (None, Some("right".into()), page_frame(0., 115., 0., "none"));
        frame.extent.w = value_w;
        frame.horizontal.alignment = value_x_align;
        frame
    };
    let declared = {
        let (value_w, value_y, mut frame) = (Some(82.), 160., automatic.clone());
        frame.extent.w = value_w;
        frame.vertical.offset = value_y;
        frame
    };
    set_frame(&mut doc, 1, automatic);
    set_frame(&mut doc, 2, declared);
    set_frame(&mut doc, 3, page_frame(343., 209., 82., "none"));
    set_frame(&mut doc, 4, page_frame(0., 0., WIDTH, "around"));
    let layout = lay(&doc);
    assert_eq!(layout.pages.len(), 1);
    let auto = at(&layout, 1, 0);
    close(auto.top, 115.);
    close(at(&layout, 1, "Scale".len()).x, page_width);
    assert!(auto.x > page_width - 60.);
    for (block, expected) in [(2, (page_width - 82., 160.)), (3, (343., 209.))] {
        let start = at(&layout, block, 0);
        close(start.x, expected.0);
        close(start.top, expected.1);
    }
    let first = at(&layout, 0, 0);
    let last = at(&layout, 4, 0);
    close(first.x, 38.);
    close(last.x, first.x);
    assert!(first.top < last.top && last.top < auto.top);
}

fn widthless(text: &str, indent: f32, spacing: Option<f32>) -> DocLayout {
    crate::test_fonts();
    let mut doc = Document::from_text(text);
    doc.last_section.page_w = 461.;
    let p = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    p.props.bidi = Some(false);
    p.props.indent_first = Some(indent);
    p.runs[0].props.spacing = spacing;
    p.props.frame = Some({
        let (value_w, value_x_align, mut frame) = (None, Some("right".into()), page_frame(0., 113., 0., "none"));
        frame.extent.w = value_w;
        frame.horizontal.alignment = value_x_align;
        frame
    });
    lay(&doc)
}

fn widthless_line(layout: &DocLayout) -> (&crate::para::Line, f32) {
    let item = layout.pages[0].items.iter().find_map(|item| {
        if let Placed::Lines { path, para, x, .. } = item
            && *path == Path::top(0)
        {
            assert_eq!(para.lines.len(), 1);
            return Some((&para.lines[0], *x));
        }
        None
    });
    item.unwrap()
}

#[test]
fn right_aligned_auto_width_spans_indent_and_visual_advances() {
    let text = "latitude south";
    let doc = widthless(text, 31., None);
    let start = at(&doc, 0, 0);
    let end = at(&doc, 0, text.len());
    let (_, left) = widthless_line(&doc);
    close(start.top, 113.);
    close(start.x - left, 31.);
    close(end.top, start.top);
    close(end.x, doc.pages[0].w);

    let mixed = widthless("route אבגד", 0., None);
    let (line, origin) = widthless_line(&mixed);
    assert!(line.vis.iter().any(crate::para::VisCl::is_rtl));
    assert!(line.visual_end_x() > line.end_x() + 1.);
    close(origin + line.visual_end_x(), mixed.pages[0].w);

    for (spacing, negative) in [(None, false), (Some(-33.), true)] {
        let rtl = widthless("מ", 0., spacing);
        let (line, origin) = widthless_line(&rtl);
        let [cluster] = line.vis.as_slice() else { panic!("expected a single RTL cluster") };
        assert!(cluster.is_rtl() && cluster.w.abs() > 1.);
        assert_eq!(cluster.w.is_sign_negative(), negative);
        close(rtl.pages[0].w - origin, cluster.w.abs());
    }
}

#[test]
fn environment_fingerprint_changes_with_document_settings() {
    use skaf_docs_model::section::NumFormat;
    let mut doc = Document::new();
    let mut cache = LayoutCache::new();
    let options = LayoutOptions::default();
    let signature = |doc: &Document, cache: &mut LayoutCache| crate::cache::env_hash(doc, cache, &options);
    let update: [fn(&mut Document); 4] = [
        |d| Arc::make_mut(&mut d.styles).default_para.space_after = Some(14.),
        |d| Arc::make_mut(&mut d.numbering).abstracts.push(Default::default()),
        |d| d.settings.default_tab = 51.,
        |d| d.settings.footnote_format = NumFormat::LowerRoman,
    ];
    let mut seen = signature(&doc, &mut cache);
    for change in update {
        assert_eq!(signature(&doc, &mut cache), seen);
        change(&mut doc);
        let revised = signature(&doc, &mut cache);
        assert_ne!(revised, seen);
        seen = revised;
    }
    cache.clear();
    assert_eq!(signature(&doc, &mut cache), seen);
}

#[test]
fn cache_retention_limits_unused_revisions_during_typing() {
    crate::test_fonts();
    let options = LayoutOptions::default();
    let mut doc = Document::from_text(&"sample\n".repeat(645));
    let mut cache = LayoutCache::new();
    layout(&doc, &mut cache, &options);
    let baseline = cache.len();
    for (index, stamp) in ["+", "-"].into_iter().cycle().take(90).enumerate() {
        for row in 0..23 {
            let byte = if index % 2 == 0 { 0 } else { 1 };
            doc.insert_text(&Pos::body(row, byte), stamp, &Default::default()).unwrap();
        }
        layout(&doc, &mut cache, &options);
        assert!(cache.len() <= baseline + 1025, "pass {index} left {} entries", cache.len());
    }
}

#[test]
fn clearance_above_paragraphs_lets_unedited_layout_move_with_cache_hits() {
    crate::test_fonts();
    for cell in [false, true] {
        let mut paragraphs = Vec::new();
        for row in 0..7 {
            let mut p = Paragraph::with_text(&format!("Survey heading {row}"), Default::default());
            p.props.line_spacing = Some(LineSpacing::fixed(13.));
            p.props.space_before = Some(if row == 2 && !cell { 12. } else { 0. });
            p.props.space_after = Some(0.);
            paragraphs.push(skaf_docs_model::para_block(p));
        }
        let mut doc = Document::new();
        doc.body = if cell {
            let mut table = Table::new(1, 1, 468.);
            table.props.fixed = true;
            table.rows[0].cells[0].blocks = paragraphs;
            vec![Arc::new(Block::Grid(table))]
        } else {
            paragraphs
        };
        let pos = |row| Pos::new(StoryRef::Body, if cell { Path(vec![0, 0, 0, row as u32]) } else { Path::top(row) }, 0);
        let above = Float { wrap: Wrap::TopAndBottom, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Default::default() };
        doc.insert_object(&pos(0), rect_shape(115., 9., above), &Default::default()).unwrap();
        let options = LayoutOptions::default();
        let mut cache = LayoutCache::new();
        let before = layout(&doc, &mut cache, &options).caret(&pos(5)).unwrap();
        let count = cache.misses;
        if cell {
            assert_eq!(count, 8, "only the anchor paragraph should be laid out twice");
        }
        let edited = if cell { 1 } else { 3 };
        doc.insert_text(&pos(edited), &"station ".repeat(33), &Default::default()).unwrap();
        let after = layout(&doc, &mut cache, &options).caret(&pos(5)).unwrap();
        assert!(after.top > before.top + 10.);
        assert_eq!(cache.misses, count + 1, "only the edited paragraph may miss");
    }
}

#[test]
fn page_share_uses_physical_width_for_headers_and_turned_width_for_body() {
    let mut doc = Document::from_text("Survey");
    doc.last_section.text_direction = TextDirection::Down;
    doc.last_section.page_w = 470.;
    doc.last_section.page_h = 630.;
    let placed = lay(&doc);
    let opts = LayoutOptions::default();
    for (part, expected) in [(None, 470.), (Some(0), 630.)] {
        assert_eq!(crate::share_base_on(&doc, &placed.pages[0], part, &opts, skaf_docs_model::para::SizeFrom::Page, true), expected);
    }
}

fn add_shape(doc: &mut Document, byte: usize, size: (f32, f32), float: Float) {
    doc.insert_object(&Pos::body(0, byte), rect_shape(size.0, size.1, float), &Default::default()).unwrap();
}

#[test]
fn objects_inside_an_absolute_frame_remain_visible_and_hit_testable() {
    crate::test_fonts();
    let mut doc = Document::from_text("Logo\nBody");
    set_frame(&mut doc, 0, page_frame(287., 105., 207., "around"));
    add_shape(&mut doc, "Logo".len(), (42., 19.), Float::default());
    add_shape(&mut doc, 0, (31., 29.), page_float(391., 492.));
    let layout = lay(&doc);
    let items = &layout.pages[0].items;
    assert!(shapes(items).iter().any(|r| (r.x - 391.).abs() < 0.5 && (r.y - 492.).abs() < 0.5));
    let hits: Vec<_> = items.iter().filter_map(|item| if let Placed::Object { rect, .. } = item { Some(rect) } else { None }).collect();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().any(|r| (r.w - 42.).abs() < 0.5 && (287. ..494.).contains(&r.x) && (104. ..146.).contains(&r.y)));
}

#[test]
fn a_float_anchored_inside_the_frame_can_wrap_either_story() {
    crate::test_fonts();
    for target_frame in [false, true] {
        let mut doc = Document::from_text(&format!("{LONG}\n{LONG}"));
        let (left, top, width) = if target_frame { (295., 24., 83.) } else { (72., 72., 146.) };
        set_frame(&mut doc, 0, page_frame(295., 24., 205., "around"));
        add_shape(&mut doc, 0, (width, 89.), Float { wrap: Wrap::Square, ..page_float(left, top) });
        let point = if target_frame { (0, 1) } else { (1, 0) };
        let caret = at(&lay(&doc), point.0, point.1);
        assert!(caret.x >= left + width, "{caret:?} overlaps the float");
    }
}

#[test]
fn front_object_from_a_frame_is_drawn_after_body_text() {
    crate::test_fonts();
    let mut doc = Document::from_text("Stamp\nBody under stamp");
    set_frame(&mut doc, 0, page_frame(296., 25., 110., "none"));
    add_shape(&mut doc, 0, (139., 104.), page_float(75., 76.));
    let layout = lay(&doc);
    let row = &layout.pages[0].items;
    let body = row.iter().position(|item| matches!(item, Placed::Lines { path, .. } if *path == Path::top(1))).unwrap();
    let shape = row.iter().position(|item| matches!(item, Placed::Shape { .. })).unwrap();
    assert!(shape > body);
}

#[test]
fn deleting_a_section_mark_recomputes_an_empty_paragraph_and_paints_it() {
    crate::test_fonts();
    let mut doc = Document::new();
    let pos = Pos::body(0, 0);
    let paragraph = doc.para_mut(pos.story, &pos.path).unwrap();
    paragraph.props.shading = Some(Rgb(177, 188, 199));
    paragraph.section = Some(Box::default());
    let revision = paragraph.rev;
    let mut cache = LayoutCache::new();
    let opts = LayoutOptions::default();
    let fills = |page: &DocLayout| page.pages[0].items.iter().filter(|item| matches!(item, Placed::Fill { .. })).count();
    assert_eq!(fills(&layout(&doc, &mut cache, &opts)), 0);
    let misses = cache.misses;
    assert!(doc.remove_section_break(0));
    assert_ne!(doc.para(pos.story, &pos.path).unwrap().rev, revision);
    assert_eq!(fills(&layout(&doc, &mut cache, &opts)), 1);
    assert!(cache.misses > misses);
}

#[test]
fn top_and_bottom_frame_floats_advance_body_or_frame_text() {
    crate::test_fonts();
    for float_over_body in [true, false] {
        let mut doc = Document::from_text("Frame text\nNext paragraph");
        set_frame(&mut doc, 0, page_frame(311., 106., 203., if float_over_body { "none" } else { "around" }));
        let (x, y, height) = if float_over_body { (72., 72., 720.) } else { (311., 106., 43.) };
        add_shape(&mut doc, 0, (203., height), Float { wrap: Wrap::TopAndBottom, ..page_float(x, y) });
        let layout = lay(&doc);
        if float_over_body {
            assert_eq!(at(&layout, 1, 0).page, 1);
        } else {
            assert!(at(&layout, 0, 1).top >= y + height - 0.5);
        }
    }
}

#[test]
fn bottom_aligned_frame_repositions_its_lines_after_wrapping() {
    crate::test_fonts();
    let mut doc = Document::from_text(&format!("{LONG}\nBody"));
    const FRAME_X: f32 = 309.;
    const FRAME_WIDTH: f32 = 148.;
    set_frame(&mut doc, 0, {
        let (value_y_align, mut frame) = (Some("bottom".into()), page_frame(FRAME_X, 0., FRAME_WIDTH, "around"));
        frame.vertical.alignment = value_y_align;
        frame
    });
    let top = doc.last_section.page_h - 33.;
    let height = 21.;
    add_shape(&mut doc, 0, (FRAME_WIDTH, height), Float { wrap: Wrap::TopAndBottom, ..page_float(FRAME_X, top) });
    let layout = lay(&doc);
    for offset in 1..doc.body[0].as_para().unwrap().len() {
        let caret = at(&layout, 0, offset);
        assert!(caret.top + caret.height <= top + 0.5 || caret.top >= top + height - 0.5, "{caret:?}");
    }
}

#[test]
fn a_frame_that_reflows_keeps_single_sequence_numbers() {
    use skaf_docs_model::math::{Math, parse_linear};
    crate::test_fonts();
    let mut doc = Document::from_text("\nThen");
    set_frame(&mut doc, 0, page_frame(296., 98., 215., "around"));
    for (row, offset, input) in [(0, 0, "u=v#"), (1, 4, "s=t#")] {
        let equation =
            InlineObject::Equation { linear: input.into(), display: true, math: Math { nodes: parse_linear(input), ..Default::default() } };
        doc.insert_object(&Pos::body(row, offset), equation, &Default::default()).unwrap();
    }
    add_shape(&mut doc, 0, (41., 39.), Float { wrap: Wrap::Square, ..page_float(296., 98.) });
    assert_eq!(equation_numbers(&lay(&doc)), ["(1)", "(2)"]);
}

#[test]
fn a_list_uses_the_symbol_of_its_bullet_code_and_font() {
    crate::test_fonts();
    let mut doc = Document::from_text("Checkpoint");
    let num = Arc::make_mut(&mut doc.numbering);
    let id = num.add_list(skaf_docs_model::ListKind::marker('§'));
    num.abstracts.iter_mut().flat_map(|entry| entry.levels.first_mut()).for_each(|level| level.chr.font = Some("Wingdings".into()));
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.numbering = Some(NumRef::new(id, 0));
    let placed = lay(&doc);
    let labels = placed.pages[0]
        .items
        .iter()
        .filter_map(|item| if let Placed::Lines { para, .. } = item { para.label.as_ref().map(|label| label.text.as_str()) } else { None });
    assert_eq!(labels.collect::<Vec<_>>(), ["▪"]);
}
