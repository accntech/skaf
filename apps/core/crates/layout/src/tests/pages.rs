//! Page geometry and live-field contracts exercised through layout and display positions.
use crate::*;
use document::{
    PartKind, Pos, Table,
    para::{Anchor, Float, FloatAlign, InlineObject, NoteKind, ShapeKind, Wrap},
    para_block,
    props::{Border, Borders, HeightRule, LineSpacing},
    section::{DocGrid, DocGridType, NumFormat},
};

const TOL: f32 = 0.011;
const LONG_LINE: &str = "Several terms make this paragraph wrap through the remaining space on the page. ";

fn screen(d: &Document) -> DocLayout {
    layout(d, &mut LayoutCache::new(), &LayoutOptions::default())
}

fn output(d: &Document) -> DocLayout {
    layout(d, &mut LayoutCache::new(), &LayoutOptions { output_page_refs: true, ..Default::default() })
}

fn paragraph(content: &str, objects: impl IntoIterator<Item = InlineObject>) -> Arc<Block> {
    let mut p = Paragraph::with_text(content, Default::default());
    for item in objects {
        p.insert_object(p.len(), item, &Default::default()).unwrap();
    }
    para_block(p)
}

fn repeat(text: &str, count: usize) -> Vec<Arc<Block>> {
    (0..count).map(|_| paragraph(text, [])).collect()
}

fn bounds(pieces: &[Placed], id: StoryRef) -> (f32, f32) {
    let mut spans = pieces.iter().filter(|item| matches!(item,Placed::Lines {story,..} if *story==id)).map(|item| item.vertical_span());
    let first = spans.next().expect("story visible");
    spans.fold(first, |(top, bottom), (a, b)| (top.min(a), bottom.max(b)))
}

fn field(code: &str, value: &str, lock: bool) -> InlineObject {
    InlineObject::Field { instr: code.into(), result: value.into(), locked: lock, dirty: false, code: false, form: String::new() }
}

fn reference(name: &str) -> InlineObject {
    field(&format!("PAGEREF {name}"), "9", false)
}

fn add(d: &mut Document, block: usize, object: InlineObject) {
    let p = d.para_mut(StoryRef::Body, &Path::top(block)).unwrap();
    p.insert_object(p.len(), object, &Default::default()).unwrap();
}

fn mark(name: &str) -> InlineObject {
    InlineObject::BookmarkStart { name: name.into() }
}

fn box_shape(story: u32) -> InlineObject {
    InlineObject::Shape {
        story: Some(story),
        kind: ShapeKind::TextBox,
        w: 100.,
        h: 40.,
        float: Float::default(),
        fill: None,
        stroke: None,
        stroke_width: 0.,
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    }
}

fn footer(doc: &mut Document, objects: impl IntoIterator<Item = InlineObject>) -> u32 {
    doc.add_part(PartKind::Footer, vec![paragraph("", objects)])
}

fn values(items: &[Placed], story: Option<StoryRef>) -> Vec<&str> {
    items
        .iter()
        .filter_map(|it| match it {
            Placed::Lines { para, story: place, .. } if story.is_none_or(|s| s == *place) => Some(&para.shown),
            _ => None,
        })
        .flatten()
        .map(|value| value.1.as_str())
        .collect()
}

fn footer_values(doc: &DocLayout) -> Vec<String> {
    doc.pages.iter().map(|page| values(&page.footer, None).join("/")).collect()
}

fn break_before(doc: &mut Document, multiple: &[usize]) {
    for &index in multiple {
        doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.page_break_before = Some(true);
    }
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < TOL, "{a} vs {b}");
}
fn binding(doc: &mut Document, mirror: bool) {
    doc.settings.mirror_margins = mirror;
    let sec = &mut doc.last_section;
    (sec.margin_left, sec.margin_right, sec.gutter) = (108., 36., 10.);
}

#[test]
fn binding_margin_and_gutter_mirror_on_even_pages() {
    crate::test_fonts();
    let mut d = Document::new();
    d.body = repeat("Report", 100);
    for mirror in [false, true] {
        binding(&mut d, mirror);
        let placed = screen(&d);
        assert!(placed.pages.len() >= 2);
        for sheet in &placed.pages {
            let x = if mirror && sheet.number.is_multiple_of(2) { 36. } else { 118. };
            close(sheet.body.x, x);
            close(sheet.body.w, d.last_section.text_width());
            let actual = sheet
                .items
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { story: StoryRef::Body, x, .. } => Some(*x),
                    _ => None,
                })
                .unwrap();
            close(actual, x);
        }
    }
}

#[test]
fn top_binding_gutter_leaves_the_horizontal_text_area_intact() {
    let mut doc = Document::from_text("Recto\nVerso");
    binding(&mut doc, false);
    doc.settings.gutter_at_top = true;
    doc.last_section.margin_top = 48.;
    break_before(&mut doc, &[1]);

    let placed = screen(&doc);
    assert_eq!(placed.pages.len(), 2);
    for page in &placed.pages {
        close(page.body.x, 108.);
        close(page.body.y, 58.);
        close(page.body.w, doc.last_section.page_w - 144.);
    }

    doc.settings.mirror_margins = true;
    let mirrored = screen(&doc);
    close(mirrored.pages[0].body.x, 118.);
    close(mirrored.pages[1].body.x, 36.);
    for page in &mirrored.pages {
        close(page.body.y, 48.);
        close(page.body.w, doc.last_section.page_w - 154.);
    }
}

#[test]
fn floating_geometry_is_invariant_only_for_absolute_anchors() {
    crate::test_fonts();
    let mut d = Document::from_text("Recto\nVerso");
    binding(&mut d, true);
    break_before(&mut d, &[1]);
    let cases = [
        (Anchor::Margin, Some(FloatAlign::Outside), 0., 20., 556., 36.),
        (Anchor::OutsideMargin, Some(FloatAlign::Center), 0., 22., 583., 7.),
        (Anchor::InsideMargin, Some(FloatAlign::Center), 0., 24., 47., 541.),
        (Anchor::Page, Some(FloatAlign::Inside), 0., 26., 0., 586.),
        (Anchor::Page, None, 10., 28., 10., 10.),
        (Anchor::LeftMargin, Some(FloatAlign::End), 0., 30., 88., 6.),
    ];
    for page in 0..2 {
        for (anchor, align, offset, width, _, _) in cases {
            let float = Float { wrap: Wrap::InFrontOfText, h_rel: anchor, h_align: align, x: offset, ..Default::default() };
            add(&mut d, page, super::rect_shape(width, 10., float));
        }
    }
    let report = screen(&d);
    assert_eq!(report.pages.len(), 2);
    let at = |items: &[Placed], w: f32| super::shapes(items).iter().find(|r| (r.w - w).abs() < TOL).unwrap().x;
    for (page, sheet) in report.pages.iter().enumerate() {
        assert_eq!(super::shapes(&sheet.items).len(), cases.len());
        for (_, _, _, w, odd, even) in cases {
            close(at(&sheet.items, w), if page == 0 { odd } else { even });
        }
    }
    d.settings.mirror_margins = false;
    let ordinary = screen(&d);
    for (width, x) in [(20., 118.), (26., 586.), (28., 10.)] {
        close(at(&ordinary.pages[1].items, width), x);
    }
    for anchored in [false, true] {
        let float = if anchored {
            TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Paragraph, x: 200., ..Default::default() }
        } else {
            TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Paragraph, h_align: Some(FloatAlign::Outside), ..Default::default() }
        };
        let run = |even| {
            let mut d = Document::from_text("Recto\nVerso\nTail");
            binding(&mut d, true);
            if even {
                break_before(&mut d, &[1]);
            }
            let mut t = Table::new(1, 1, 100.);
            t.props.float = Some(float);
            d.insert_block(StoryRef::Body, &Path::top(2), Block::Grid(t)).unwrap();
            screen(&d).pages[usize::from(even)]
                .items
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { story: StoryRef::Body, path, x, .. } if path.0.len() > 1 => Some(*x),
                    _ => None,
                })
                .unwrap()
        };
        let (a, b) = (run(false), run(true));
        if anchored {
            close(a, b);
        } else {
            assert!((476. - TOL..576.).contains(&a) && (36. - TOL..56.).contains(&b));
        }
    }
}

#[test]
fn tall_and_linked_bands_reduce_body_space_with_positive_margins() {
    crate::test_fonts();
    let mut d = Document::new();
    d.body = repeat("Flow", 65);
    let id = d.add_part(PartKind::Footer, repeat("Footer", 8));
    d.last_section.footers.default = Some(id);
    let pages = screen(&d);
    assert!(pages.pages.len() >= 2);
    let mut paragraphs = 0;
    for sheet in &pages.pages {
        let top = bounds(&sheet.footer, StoryRef::part(id)).0;
        assert!(top < 720.);
        assert!(bounds(&sheet.items, StoryRef::Body).1 <= top + TOL && sheet.body.bottom() <= top + TOL);
        paragraphs += sheet.items.iter().filter(|piece| matches!(piece, Placed::Lines { story: StoryRef::Body, l0: 0, .. })).count();
    }
    assert_eq!(paragraphs, d.body.len());
    d.parts.get_mut(&id).unwrap().blocks = repeat("Footer", 1);
    close(screen(&d).pages[0].body.bottom(), 720.);

    let mut sections = Document::from_text("Report\nAppendix");
    let banner = sections.add_part(PartKind::Header, repeat("Header", 8));
    let mut first = sections.last_section.clone();
    first.headers.default = Some(banner);
    sections.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(first));
    let report = screen(&sections);
    assert_eq!(report.pages.len(), 2);
    for sheet in &report.pages {
        assert_eq!(sheet.header_story, Some(banner));
        let end = bounds(&sheet.header, StoryRef::part(banner)).1;
        assert!(end > 72. && bounds(&sheet.items, StoryRef::Body).0 >= end - TOL);
    }
    close(report.pages[0].body.y, report.pages[1].body.y);
}

#[test]
fn exact_signed_margins_can_allow_the_bands_to_overlap() {
    crate::test_fonts();
    let mut d = Document::new();
    d.body = repeat("Flow", 100);
    let head = d.add_part(PartKind::Header, repeat("Head", 6));
    let foot = d.add_part(PartKind::Footer, repeat("Footer", 6));
    let sec = &mut d.last_section;
    (sec.page_w, sec.page_h, sec.header, sec.footer) = (595.3, 841.9, 36., 36.);
    sec.headers.default = Some(head);
    sec.footers.default = Some(foot);
    let mut counts = Vec::new();
    for magnitude in [-60., 60.] {
        d.last_section.margin_top = magnitude;
        d.last_section.margin_bottom = magnitude;
        let view = screen(&d);
        counts.push(view.pages.len());
        let page = &view.pages[0];
        let body = bounds(&page.items, StoryRef::Body);
        let header = bounds(&page.header, StoryRef::part(head));
        let footer = bounds(&page.footer, StoryRef::part(foot));
        assert!(header.1 > 60. && footer.0 < 781.9);
        if magnitude < 0. {
            assert!((body.0 - 60.).abs() < 0.5 && body.1 <= 781.9 + TOL && body.1 > footer.0);
        } else {
            assert!(body.0 >= header.1 - TOL && body.1 <= footer.0 + TOL);
        }
    }
    assert!(counts[0] < counts[1]);
}

#[test]
fn footer_rules_reserve_body_clearance_for_the_full_stroke() {
    crate::test_fonts();
    let mut d = Document::new();
    d.body = repeat("Body", 40);
    (d.last_section.page_h, d.last_section.margin_bottom, d.last_section.footer) = (400., 36., 16.);
    let mut box_ = Table::new(1, 1, d.last_section.text_width());
    box_.rows[0].props.height = Some(160.);
    box_.rows[0].props.height_rule = HeightRule::Exact;
    box_.props.borders = Some(Borders::all(Border::single(4.)));
    let id = d.add_part(PartKind::Footer, vec![Arc::new(Block::Grid(box_))]);
    d.last_section.footers.default = Some(id);
    for page in screen(&d).pages {
        let first_rule = page
            .footer
            .iter()
            .filter_map(|piece| match piece {
                Placed::Rule { y0, y1, border, .. } if (y0 - y1).abs() < TOL => Some(y0 - border.metrics.width / 2.),
                _ => None,
            })
            .reduce(f32::min)
            .unwrap();
        assert!(page.body.bottom() <= first_rule + TOL);
    }
}

#[test]
fn long_notes_continue_with_carets_on_the_correct_page() {
    crate::test_fonts();
    let mut doc = Document::from_text("Start");
    let note = doc.add_part(PartKind::Endnote, repeat("Question", 80));
    add(&mut doc, 0, InlineObject::NoteRef { kind: NoteKind::Endnote, id: note, custom: String::new() });
    let report = screen(&doc);
    assert!(report.pages.len() >= 2);
    let paths = report.pages.iter().flat_map(|sheet| {
        sheet.items.iter().filter_map(|piece| match piece {
            Placed::Lines { story: StoryRef(Some(id)), path, l0: 0, .. } if *id == note => {
                let (top, end) = piece.vertical_span();
                assert!(top >= sheet.body.y - TOL && end <= sheet.body.bottom() + TOL);
                Some(path.0[0])
            }
            _ => None,
        })
    });
    assert!(paths.eq(0..80));
    assert!(report.caret(&Pos::new(StoryRef::part(note), Path::top(79), 0)).unwrap().top < 720.);

    let mut doc = Document::new();
    doc.body = repeat("Body", 16);
    let note = doc.add_part(PartKind::Footnote, repeat(&"A long footnote continues across pages. ".repeat(100), 1));
    add(&mut doc, 4, InlineObject::NoteRef { kind: NoteKind::Footnote, id: note, custom: String::new() });
    let report = screen(&doc);
    let (layout, start) = report.pages[1]
        .items
        .iter()
        .find_map(|part| match part {
            Placed::Lines { story: StoryRef(Some(id)), para, l0, .. } if *id == note && *l0 > 0 => Some((para, *l0)),
            _ => None,
        })
        .unwrap();
    let cursor = |offset| Pos::new(StoryRef::part(note), Path::top(0), offset);
    let continued = cursor(layout.lines[start + 1].start);
    for hint in [0, 1] {
        assert_eq!(report.caret_on(&cursor(0), hint).unwrap().page, 0);
        assert_eq!(report.caret_on(&continued, hint).unwrap().page, 1);
        let earlier = report.vertical(&continued, None, -1, hint).unwrap().0;
        assert_eq!(layout.line_of(earlier.off), start);
    }
}

#[test]
fn footer_fields_use_the_correct_section_target_and_refresh_after_edits() {
    crate::test_fonts();
    let mut doc = Document::from_text("A I\nA II\nA III\nB I\nB II");
    let make = |doc: &mut Document, name: &str| footer(doc, [field("PAGE", "9", false), reference(&format!("{name} \\* Arabic \\* MERGEFORMAT"))]);
    let alpha = make(&mut doc, "Alpha");
    let beta = make(&mut doc, "Beta");
    break_before(&mut doc, &[1, 2, 4]);
    add(&mut doc, 2, mark("Alpha"));
    add(&mut doc, 4, mark("Beta"));
    let mut initial = doc.last_section.clone();
    initial.page_num_start = Some(1);
    initial.footers.default = Some(alpha);
    doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap().section = Some(Box::new(initial));
    doc.last_section.page_num_start = Some(1);
    doc.last_section.footers.default = Some(beta);
    let mut cache = LayoutCache::new();
    let opts = LayoutOptions::default();
    let before = layout(&doc, &mut cache, &opts);
    assert_eq!(footer_values(&before), ["1/3", "2/3", "3/3", "1/2", "2/2"]);
    let last = doc.para_mut(StoryRef::Body, &Path::top(4)).unwrap();
    last.delete(last.len() - '\u{FFFC}'.len_utf8(), last.len()).unwrap();
    add(&mut doc, 3, mark("Beta"));
    assert_eq!(footer_values(&layout(&doc, &mut cache, &opts)), ["1/3", "2/3", "3/3", "1/1", "2/1"]);
}

#[test]
fn editor_preserves_body_results_while_output_recalculates_unlocked_fields() {
    let mut doc = Document::from_text("Query\nFrozen\nBreak\nTarget");
    add(&mut doc, 0, reference("Target \\h"));
    add(&mut doc, 1, field("PAGEREF Target", "9", true));
    add(&mut doc, 3, mark("Target"));
    break_before(&mut doc, &[2, 3]);
    assert!(crate::headers::flow_refers_to_pages(&doc));
    let mut frozen = doc.clone();
    let paragraph = frozen.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    if let InlineObject::Field { locked, .. } = &mut paragraph.objects[0] {
        *locked = true;
    }
    assert!(!crate::headers::flow_refers_to_pages(&frozen));
    let actual = |view: DocLayout| values(&view.pages[0].items, Some(StoryRef::Body)).join("/");
    assert_eq!(screen(&doc).pages.len(), 3);
    assert_eq!(actual(screen(&doc)), "9/9");
    assert_eq!(actual(output(&doc)), "3/9");

    let first = doc.last_section.clone();
    doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().section = Some(Box::new(first));
    doc.last_section.page_num_start = Some(1);
    let printed = output(&doc);
    assert!(printed.pages.iter().map(|page| page.number).eq([1, 1, 2]));
    assert_eq!(actual(printed), "2/9");
    let id = footer(&mut doc, [reference("Target"), field("PAGEREF Target", "9", true)]);
    doc.last_section.footers.default = Some(id);
    assert_eq!(footer_values(&screen(&doc)).last().unwrap(), "2/9");
    assert_eq!(actual(screen(&doc)), "9/9");
}

#[test]
fn unavailable_bookmarks_use_the_correct_error_and_do_not_leak_between_passes() {
    let editor = LayoutOptions::default();
    let print = LayoutOptions { output_page_refs: true, ..Default::default() };
    for other_mark in [false, true] {
        let mut doc = Document::from_text("Target\nAbove\nOther");
        add(&mut doc, 0, reference("Missing \\h"));
        add(&mut doc, 1, reference("Missing \\p"));
        if other_mark {
            add(&mut doc, 2, mark("Other"));
        }
        let mut cache = LayoutCache::new();
        for (options, expected) in [(&editor, ["9", "9"]), (&print, [crate::fields::BOOKMARK_NOT_DEFINED, "9"]), (&editor, ["9", "9"])] {
            let report = layout(&doc, &mut cache, options);
            assert_eq!(values(&report.pages[0].items, None), expected);
        }
        let totals = crate::cache::Totals::first_guess(doc.sections().len());
        let pass = crate::pass::layout_pass(
            &doc,
            &mut LayoutCache::new(),
            &print,
            (&std::collections::HashMap::new(), None, &Default::default()),
            &totals,
            true,
            (&crate::floats::EarlyFloats::new(), true),
        );
        let crate::ctx::Pass::Break(first) = pass else {
            panic!("single page pass");
        };
        assert_eq!(values(&first.pages[0].items, None), ["9", "9"]);
    }
    let mut doc = Document::from_text(&" ".repeat(320));
    let p = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    for offset in (1..=320).rev() {
        p.insert_object(offset, reference("Missing \\h"), &Default::default()).unwrap();
    }
    p.insert_object(0, field("NUMPAGES", "9", false), &Default::default()).unwrap();
    let pages = output(&doc);
    assert!(pages.pages.len() > screen(&doc).pages.len());
    assert_eq!(values(&pages.pages[0].items, None)[0], pages.pages.len().to_string());
}

#[test]
fn body_and_part_targets_resolve_to_their_visible_anchor_pages() {
    for include_body in [false, true] {
        let mut doc = Document::from_text("A\nB\nC");
        break_before(&mut doc, &[1, 2]);
        add(&mut doc, 2, mark("Anchor"));
        let caption = doc.add_part(PartKind::TextBox, vec![paragraph("Box", [reference("Anchor \\h")])]);
        add(&mut doc, 0, box_shape(caption));
        let note = doc.add_part(PartKind::Footnote, vec![paragraph("Note", [mark("NoteMark"), reference("Anchor \\h"), reference("Missing \\h")])]);
        add(&mut doc, 1, InlineObject::NoteRef { kind: NoteKind::Footnote, id: note, custom: String::new() });
        let head = doc.add_part(PartKind::Header, vec![paragraph("Head", [mark("HeadMark")])]);
        doc.last_section.headers.default = Some(head);
        if include_body {
            add(&mut doc, 0, reference("NoteMark \\h"));
            add(&mut doc, 0, reference("HeadMark \\h"));
        }
        assert!(crate::headers::flow_refers_to_pages(&doc));
        let result = output(&doc);
        assert_eq!(result.pages.len(), 3);
        assert_eq!(values(&result.pages[0].items, Some(StoryRef::part(caption))), ["3"]);
        assert_eq!(values(&result.pages[1].items, Some(StoryRef::part(note))), ["3", crate::fields::BOOKMARK_NOT_DEFINED]);
        let body = values(&result.pages[0].items, Some(StoryRef::Body));
        if include_body {
            assert_eq!(body, ["2", "9"]);
        } else {
            assert!(body.is_empty());
        }
        let editor = screen(&doc);
        assert_eq!(values(&editor.pages[0].items, Some(StoryRef::part(caption))), ["9"]);
        assert_eq!(values(&editor.pages[1].items, Some(StoryRef::part(note))), ["9", "9"]);
        if !include_body {
            let parsed = layout(
                &doc,
                &mut LayoutCache::new(),
                &LayoutOptions { output_page_refs: true, bookmark_error: Some(Arc::from("Signet introuvable")), ..Default::default() },
            );
            assert_eq!(values(&parsed.pages[1].items, Some(StoryRef::part(note))), ["3", "Signet introuvable"]);
        }
    }

    let mut doc = Document::from_text("Reference\nSecond");
    let cap = document::MAX_TEXT_BOX_DEPTH;
    let mut previous = None;
    for index in (1..=cap + 1).rev() {
        let items = std::iter::once(mark(&format!("Layer{index}"))).chain(previous.map(box_shape));
        previous = Some(doc.add_part(PartKind::TextBox, vec![paragraph("Box", items)]));
    }
    add(&mut doc, 1, box_shape(previous.unwrap()));
    break_before(&mut doc, &[1]);
    for index in [1, cap, cap + 1] {
        add(&mut doc, 0, reference(&format!("Layer{index} \\h")));
    }
    assert_eq!(values(&output(&doc).pages[0].items, Some(StoryRef::Body)), ["2", "2", "9"]);
}

#[test]
fn bookmark_scope_includes_split_paragraphs_tables_and_inherited_number_formats() {
    crate::test_fonts();
    let mut doc = Document::from_text(&"Spacing moves this long paragraph. ".repeat(128));
    add(&mut doc, 0, mark("End"));
    doc.insert_object(&Pos::body(0, 0), mark("Start"), &Default::default()).unwrap();
    let first = footer(&mut doc, [reference("Start"), reference("End")]);
    doc.last_section.footers.default = Some(first);
    assert_eq!(footer_values(&screen(&doc)), ["1/2", "1/2"]);

    let mut doc = Document::from_text("Initial\nTable page");
    break_before(&mut doc, &[1]);
    let mut table = Table::new(1, 1, 280.);
    table.rows[0].cells[0].blocks = vec![paragraph("Inside", [mark("Grid")])];
    doc.insert_block(StoryRef::Body, &Path::top(2), Block::Grid(table)).unwrap();
    let part = footer(&mut doc, [reference("Grid")]);
    doc.last_section.footers.default = Some(part);
    assert_eq!(footer_values(&screen(&doc)), ["2", "2"]);

    let mut doc = Document::from_text("First\nRoman A\nRoman B");
    let initial = doc.last_section.clone();
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(initial));
    doc.last_section.page_num_start = Some(1);
    doc.last_section.page_num_format = NumFormat::LowerRoman;
    break_before(&mut doc, &[2]);
    add(&mut doc, 2, mark("Target"));
    let part = footer(&mut doc, [reference("Target")]);
    doc.last_section.footers.default = Some(part);
    assert_eq!(footer_values(&screen(&doc)), ["", "ii", "ii"]);

    let mut doc = Document::from_text("Earliest\nLater");
    break_before(&mut doc, &[1]);
    add(&mut doc, 1, mark("Duplicate"));
    add(&mut doc, 0, mark("Duplicate"));
    let part = footer(&mut doc, [reference("Duplicate")]);
    doc.last_section.footers.default = Some(part);
    assert_eq!(footer_values(&screen(&doc)), ["1", "1"]);
}

#[test]
fn embedded_footer_boxes_resolve_fields_during_editor_layout() {
    crate::test_fonts();
    let mut doc = Document::from_text("Start\nFollowing");
    break_before(&mut doc, &[1]);
    add(&mut doc, 1, mark("PageTwo"));
    let a = doc.add_part(PartKind::TextBox, vec![paragraph("", [reference("PageTwo")])]);
    let b = doc.add_part(PartKind::TextBox, vec![paragraph("", [reference("PageTwo")])]);
    add(&mut doc, 0, box_shape(a));
    let part = footer(&mut doc, [box_shape(b)]);
    doc.last_section.footers.default = Some(part);
    let report = screen(&doc);
    assert_eq!(values(&report.pages[0].items, Some(StoryRef::part(a))), ["9"]);
    for sheet in &report.pages {
        assert_eq!(values(&sheet.footer, Some(StoryRef::part(b))), ["2"]);
    }
}

#[test]
fn widow_control_breaks_between_two_line_groups() {
    crate::test_fonts();
    let mut split = false;
    for (expected, words) in [(3, 45), (4, 55)] {
        for filler in 30..60 {
            for offset in (0..15).step_by(2) {
                let mut doc = Document::new();
                doc.body = repeat("Place holder", filler);
                doc.body.push(paragraph(&"word ".repeat(words), []));
                doc.body.push(paragraph("Next", []));
                Arc::make_mut(&mut doc.styles).default_chr.font = Some("Source Sans 3".into());
                doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.space_before = Some(offset as f32);
                let view = screen(&doc);
                let parts: Vec<_> = view
                    .pages
                    .iter()
                    .flat_map(|sheet| {
                        sheet.items.iter().filter_map(|piece| {
                            if let Placed::Lines { story: StoryRef::Body, path, para, l0, l1, .. } = piece
                                && path.0 == [filler as u32]
                            {
                                assert_eq!(para.lines.len(), expected);
                                Some(l1 - l0)
                            } else {
                                None
                            }
                        })
                    })
                    .collect();
                assert!(parts.iter().all(|&count| count >= 2));
                assert_eq!(parts.iter().sum::<usize>(), expected);
                split |= expected == 4 && parts.len() == 2;
            }
        }
    }
    assert!(split);
}

#[test]
fn page_fields_use_local_formats_in_text_tables_and_reflow() {
    for in_table in [false, true] {
        let mut doc = Document::from_text("Number A\nNumber B");
        doc.last_section.page_num_format = NumFormat::CardinalText;
        if in_table {
            let mut table = Table::new(1, 1, 200.);
            table.rows[0].cells[0].blocks = vec![paragraph("Table", [field("PAGE", "1", false)])];
            doc.insert_block(StoryRef::Body, &Path::top(0), Block::Grid(table)).unwrap();
        } else {
            add(&mut doc, 0, field("PAGE", "1", false));
            add(&mut doc, 1, field(r"PAGE \* Upper", "1", false));
        }
        assert_eq!(values(&screen(&doc).pages[0].items, None), if in_table { vec!["one"] } else { vec!["one", "ONE"] });
    }
    let mut doc = Document::from_text("Intro\nCurrent");
    let prior = doc.last_section.clone();
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(prior));
    doc.last_section.page_num_format = NumFormat::CardinalText;
    add(&mut doc, 1, field("PAGE", "1", false));
    for view in [ViewMode::Web, ViewMode::Draft, ViewMode::Read, ViewMode::Outline] {
        let layout = layout(&doc, &mut LayoutCache::new(), &LayoutOptions { view, ..Default::default() });
        let mut count = 0;
        for sheet in &layout.pages {
            for piece in &sheet.items {
                if let Placed::Lines { path, para, .. } = piece
                    && path.0 == [1]
                {
                    let displayed = para.shown.iter().map(|v| v.1.as_str()).collect::<String>();
                    assert!(displayed.ends_with(&NumFormat::CardinalText.format(sheet.number).to_lowercase()));
                    count += 1;
                }
            }
        }
        assert!(count > 0);
    }
}

#[test]
fn section_local_header_probe_uses_the_sections_grid_and_field_values() {
    let plain = |grid| {
        let mut doc = Document::from_text("Earlier section\nNew section");
        let banner = doc.add_part(PartKind::Header, repeat("Heading", 8));
        let first = SectionProps { doc_grid: grid, ..doc.last_section.clone() };
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(first));
        doc.last_section.headers.default = Some(banner);
        let report = screen(&doc);
        assert_eq!(report.pages.len(), 2);
        report.pages[1].body.y
    };
    let baseline = plain(None);
    assert!(baseline > 72.);
    close(baseline, plain(Some(DocGrid { kind: DocGridType::Lines, line_pitch: 18., char_space: 0 })));

    let mut doc = Document::from_text(&format!("First\n{}", "Later\n".repeat(22)));
    let count = doc.body.len();
    break_before(&mut doc, &(2..count).collect::<Vec<_>>());
    let make = || {
        let mut value = field(r"SECTIONPAGES \* CardText", "", false);
        if let InlineObject::Field { dirty, .. } = &mut value {
            *dirty = true;
        }
        value
    };
    add(&mut doc, 0, make());
    let banner = doc.add_part(PartKind::Header, vec![paragraph("", (0..60).map(|_| make()))]);
    let previous = doc.last_section.clone();
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(previous));
    doc.last_section.headers.default = Some(banner);
    let result = screen(&doc);
    assert_eq!(result.pages.len(), 24);
    let page = &result.pages[1];
    let header_bottom = bounds(&page.header, StoryRef::part(banner)).1;
    assert!(header_bottom > 72. && page.body.y >= header_bottom - TOL);
}

#[test]
fn footer_roman_page_numbers_survive_total_page_count_shaping() {
    crate::test_fonts();
    let mut doc = Document::new();
    let band = footer(&mut doc, [field("PAGE", "", false)]);
    doc.last_section.footers.default = Some(band);
    doc.body.push(paragraph(" pages", [field("NUMPAGES", "", false)]));
    doc.body.extend(repeat(&"word ".repeat(40), 40));
    let end = doc.body.len();
    doc.body.push(paragraph("Switch", []));
    let earlier = doc.last_section.clone();
    doc.para_mut(StoryRef::Body, &Path::top(end)).unwrap().section = Some(Box::new(earlier));
    doc.body.extend(repeat(&"word ".repeat(40), 120));
    doc.last_section.page_num_start = Some(1);
    doc.last_section.page_num_format = NumFormat::LowerRoman;
    let report = screen(&doc);
    let pages = report.pages.iter().filter(|page| page.section == 1).collect::<Vec<_>>();
    assert!(pages.len() > 5);
    for page in pages {
        let want = NumFormat::LowerRoman.format(page.number);
        assert_eq!(values(&page.footer, Some(StoryRef::part(band))), [want]);
    }
}

#[test]
fn last_body_line_can_use_trailing_leading_outside_the_text_area() {
    #[derive(Clone, Copy)]
    enum Bottom {
        Margin,
        FirstEmpty,
        DefaultEmpty,
        Tall,
        Offset,
    }
    for (spacing, region) in [
        (1.15, Bottom::Margin),
        (1.5, Bottom::Margin),
        (2., Bottom::Margin),
        (1.5, Bottom::FirstEmpty),
        (1.5, Bottom::DefaultEmpty),
        (1.5, Bottom::Tall),
        (1.5, Bottom::Offset),
    ] {
        let mut crosses = false;
        for shift in (0..28).step_by(2) {
            let mut doc = Document::from_text(&LONG_LINE.repeat(60));
            let p = &mut doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
            p.line_spacing = Some(LineSpacing::Multiple(spacing));
            p.space_before = Some(shift as f32);
            p.widow_control = Some(false);
            if !matches!(region, Bottom::Margin) {
                let content = match region {
                    Bottom::FirstEmpty | Bottom::DefaultEmpty => {
                        let mut p = Paragraph::new();
                        p.props.line_spacing = Some(LineSpacing::fixed(120.));
                        vec![para_block(p)]
                    }
                    Bottom::Tall => repeat("Footer line", 4),
                    Bottom::Offset => repeat("6", 1),
                    Bottom::Margin => panic!("the margin-only case has no footer part"),
                };
                let id = doc.add_part(PartKind::Footer, content);
                if matches!(region, Bottom::FirstEmpty) {
                    doc.last_section.title_page = true;
                    doc.last_section.footers.first = Some(id);
                } else {
                    doc.last_section.footers.default = Some(id);
                }
                if matches!(region, Bottom::Offset) {
                    doc.last_section.footer = 72.;
                }
            }
            let report = screen(&doc);
            assert!(report.pages.len() >= 2);
            let sheet = &report.pages[0];
            let limit = sheet.body.bottom();
            let nominal = doc.last_section.page_h - doc.last_section.margin_bottom;
            if matches!(region, Bottom::Margin) {
                close(nominal, limit);
            } else {
                assert!(limit < nominal - 1.);
            }
            let (start, range, shape) = sheet
                .items
                .iter()
                .find_map(|piece| match piece {
                    Placed::Lines { story: StoryRef::Body, y, l0, l1, para, .. } => Some((*y, *l0..*l1, para)),
                    _ => None,
                })
                .unwrap();
            let first = &shape.lines[range.start];
            let last = &shape.lines[range.end - 1];
            let after = &shape.lines[range.end];
            let last_y = start + last.top - first.top;
            let finish = |line: &crate::para::Line| line.baseline - line.top + line.text_desc;
            assert!(last_y + finish(last) <= limit + TOL);
            assert!(last_y + last.height + finish(after) > limit + TOL);
            crosses |= last_y + last.height > limit + TOL;
        }
        assert!(crosses);
    }
}

#[test]
fn the_picture_height_decides_whether_a_multiple_spaced_line_fits() {
    crate::test_fonts();
    let draw = |height| {
        let mut doc = Document::from_text("Opening text\n");
        for item in &mut doc.body {
            if let Block::Text(line) = Arc::make_mut(item) {
                line.props.line_spacing = Some(LineSpacing::Multiple(1.15));
                line.props.space_after = Some(0.);
                line.props.space_before = Some(0.);
            }
        }
        add(&mut doc, 1, super::rect_shape(200., height, Float::default()));
        screen(&doc)
    };
    let probe = draw(10.);
    let page = &probe.pages[0];
    let y = page
        .items
        .iter()
        .filter_map(|piece| match piece {
            Placed::Lines { story: StoryRef::Body, y, .. } => Some(*y),
            _ => None,
        })
        .reduce(f32::max)
        .unwrap();
    let available = page.body.bottom() - y;
    assert!(available > 500.);
    assert_eq!(draw(available - 1.).pages.len(), 1);
    assert_eq!(draw(available + 0.5).pages.len(), 2);
}
