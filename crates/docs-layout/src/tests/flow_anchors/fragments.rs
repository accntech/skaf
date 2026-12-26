use super::*;
use skaf_docs_model::{
    Paragraph, PartKind, math,
    para::{NoteKind, OBJ, PAGE_BREAK},
    para_block,
};
#[derive(Debug, PartialEq)]
struct Row {
    offset: usize,
    top: f32,
    inset: f32,
}
fn rows(layout: &DocLayout, index: usize) -> Vec<Row> {
    let mut rows = vec![];
    for part in &layout.pages[index].items {
        let Placed::Lines { story: StoryRef::Body, path, y, para, l0, l1, .. } = part else { continue };
        if *path != Path::top(0) {
            continue;
        }
        let slice = &para.lines[*l0..*l1];
        let shift = *y - slice[0].top;
        for line in slice {
            rows.push(Row { offset: line.start, top: shift + line.top, inset: line.left });
        }
    }
    rows
}
fn prose() -> Document {
    crate::test_fonts();
    Document::from_text(&"Our crew sampled the north bank at high tide. ".repeat(535))
}
fn attach(doc: &mut Document, pos: &Pos, object: InlineObject) {
    doc.insert_object(pos, object, &Default::default()).unwrap();
}
fn label(y: f32) -> InlineObject {
    rect_shape(106., 54., Float { wrap: Wrap::Square, ..page_float(72., y) })
}
fn boxes_in(layout: &DocLayout) -> Vec<(usize, Rect)> {
    layout.pages.iter().enumerate().flat_map(|(index, page)| shapes(&page.items).into_iter().map(move |r| (index, r))).collect()
}
fn single(layout: &DocLayout, index: usize) -> Rect {
    let marked = boxes_in(layout);
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].0, index);
    marked[0].1
}
fn check_wrap(layout: &DocLayout, index: usize, r: Rect, end: usize) {
    let mut count = 0;
    for row in rows(layout, index) {
        if row.offset < end && row.top > r.y && row.top < r.y + r.h {
            assert!(row.inset >= r.w, "{row:?} overlaps {r:?}");
            count += 1;
        }
    }
    assert!(count > 0);
}

#[test]
fn break_at_end_of_cover_ignores_only_invisible_marks() {
    for (next, expected) in
        [(None, 0), (Some(InlineObject::BookmarkEnd { name: "preface".into() }), 0), (Some(rect_shape(18., 16., Float::default())), 1)]
    {
        let mut doc = Document::from_text(&format!("{PAGE_BREAK}\nIndex"));
        let pos = Pos::body(0, PAGE_BREAK.len_utf8());
        if let Some(o) = next {
            attach(&mut doc, &pos, o);
        }
        attach(&mut doc, &pos, rect_shape(160., 88., page_float(123., 271.)));
        let view = lay(&doc);
        assert_eq!(view.pages.len(), 2);
        let covers: Vec<_> = boxes_in(&view).into_iter().filter(|(_, r)| r.w > 120.).collect();
        assert_eq!(covers.len(), 1);
        assert_eq!((covers[0].0, covers[0].1.y), (expected, 271.));
    }
}
#[test]
fn page_transitions_use_the_destination_margin_for_relative_positions() {
    for (start, row, offset) in [("Summary\n", 1, 0.), ("Summary\n", 1, 126.), ("Introduction ", 0, 6.)] {
        let prefix = if offset == 0. { String::new() } else { PAGE_BREAK.to_string() };
        let mut doc = Document::from_text(&format!("{start}{prefix}{}", "Measurements for today. ".repeat(40)));
        let p = doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap();
        p.props.page_break_before = Some(offset == 0.);
        p.props.space_before = Some(if offset > 100. { 28. } else { 0. });
        let at = if row == 0 {
            start.len() + prefix.len()
        } else if offset > 100. {
            145
        } else {
            0
        };
        let f = Float { v_rel: Anchor::Paragraph, h_rel: Anchor::Column, y: offset, wrap: Wrap::Square, dist: 5., ..Default::default() };
        attach(&mut doc, &Pos::body(row, at), rect_shape(129., 65., f));
        let view = lay(&doc);
        assert_eq!(view.pages.len(), 2);
        let r = single(&view, 1);
        assert!((r.y - 72. - offset).abs() < 0.2, "{r:?}");
        if offset == 0. {
            assert!(view.pages[1].items.iter().any(|it| matches!(it,Placed::Lines{para,l0,..} if para.lines[*l0].left>=129.)));
        }
    }
}
#[test]
fn lookup_paint_and_text_exclusion_agree_even_in_later_fragments() {
    let doc = prose();
    let baseline = lay(&doc);
    for page in [1, 2] {
        let mut edited = doc.clone();
        let at = Pos::body(0, rows(&baseline, page)[6].offset);
        attach(&mut edited, &at, label(262.));
        let view = lay(&edited);
        let r = single(&view, page);
        assert_eq!((r.x, r.y), (72., 262.));
        assert_eq!(view.object(&at, 0).unwrap().page, page);
        check_wrap(&view, page, r, usize::MAX);
        for prior in 0..page {
            assert_eq!(rows(&baseline, prior), rows(&view, prior));
        }
    }
}
#[test]
fn drag_coordinates_stay_local_when_preceding_content_grows() {
    let mut doc = prose();
    let page = rows(&lay(&doc), 1);
    let pos = Pos::body(0, page[7].offset);
    let f = Float { v_rel: Anchor::Paragraph, h_rel: Anchor::Column, x: 95., y: 135., wrap: Wrap::Square, dist: 6., ..Default::default() };
    attach(&mut doc, &pos, rect_shape(115., 70., f));
    let first = lay(&doc);
    let r = single(&first, 1);
    assert_eq!(r.x, 167.);
    assert!((r.y - page[0].top - 135.).abs() < 0.1);
    assert!((first.object(&pos, 1).unwrap().origin.y - page[0].top).abs() < 0.1);
    for _ in 0..3 {
        doc.body.insert(0, para_block(Paragraph::new()));
        assert_eq!(single(&lay(&doc), 1), r);
    }
}
#[test]
fn second_column_anchor_can_reserve_space_in_column_one() {
    let mut doc = prose();
    doc.last_section.columns.count = 2;
    let page = rows(&lay(&doc), 0);
    let turn = page.windows(2).position(|w| w[1].top < w[0].top).unwrap();
    let at = page[turn + 5].offset;
    attach(&mut doc, &Pos::body(0, at), label(205.));
    let view = lay(&doc);
    check_wrap(&view, 0, single(&view, 0), at);
}
#[test]
fn defer_drawing_without_restarting_equation_counters() {
    let mut doc = prose();
    doc.body.push(para_block(Paragraph::new()));
    let at = rows(&lay(&doc), 1)[4].offset;
    attach(&mut doc, &Pos::body(0, at), label(299.));
    for (i, formula) in ["F=ma#", "p=mv#"].into_iter().enumerate() {
        let p = doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap();
        let mut model = math::Math::default();
        model.nodes = math::parse_linear(formula);
        let o = InlineObject::Equation { display: true, math: model, linear: formula.into() };
        p.insert_object(p.len(), o, &Default::default()).unwrap();
    }
    let view = lay(&doc);
    single(&view, 1);
    assert_eq!(equation_numbers(&view), ["(1)", "(2)"]);
}
#[test]
fn draw_order_is_stable_for_unranked_objects_on_either_layer() {
    for wrap in [Wrap::InFrontOfText, Wrap::BehindText] {
        for (priorities, order) in [([4, 9, 3, 1], [3, 2, 0, 1]), ([0; 4], [0, 1, 2, 3]), ([8, 3, 0, 0], [1, 0, 2, 3])] {
            let mut doc = Document::from_text("Port");
            for (i, z) in priorities.into_iter().enumerate() {
                let opts = Float { wrap, z, ..page_float(100. + 30. * i as f32, 137.) };
                attach(&mut doc, &Pos::body(0, i * OBJ.len_utf8()), rect_shape(24., 24., opts));
            }
            let xs: Vec<_> = boxes_in(&lay(&doc)).into_iter().map(|(_, r)| r.x).collect();
            assert_eq!(xs, order.map(|i| 100. + 30. * i as f32));
        }
    }
}

fn cite(doc: &mut Document, offset: usize, words: &str) -> u32 {
    let mut body = Paragraph::with_text(words, Default::default()).styled("FootnoteText");
    body.props.space_after = Some(0.);
    let id = doc.add_part(PartKind::Footnote, vec![para_block(body)]);
    let note = InlineObject::NoteRef { custom: String::new(), id, kind: NoteKind::Footnote };
    attach(doc, &Pos::body(0, offset), note);
    id
}
fn annotated() -> Document {
    let mut doc = prose();
    cite(&mut doc, 8, &"Some measurements were taken in heavy rain. ".repeat(19));
    doc
}
#[test]
fn notes_reserve_space_before_each_anchor_is_resolved() {
    for (first, later) in [(false, true), (true, false), (true, true)] {
        let mut doc = annotated();
        let starts = rows(&lay(&doc), 1);
        for (add, index, y) in [(later, 4, 381.), (first, 0, 266.)] {
            if add {
                attach(&mut doc, &Pos::body(0, starts[index].offset), label(y));
            }
        }
        let view = lay(&doc);
        let painted = boxes_in(&view);
        assert_eq!(painted.len(), usize::from(first) + usize::from(later));
        for (page, r) in painted {
            assert_eq!((page, r.y), if page == 0 { (0, 266.) } else { (1, 381.) });
            check_wrap(&view, page, r, usize::MAX);
        }
    }
}
#[test]
fn a_marker_displaced_by_wrapping_does_not_leave_a_stale_note() {
    let mut doc = annotated();
    let anchor = rows(&lay(&doc), 1)[0].offset;
    let id = cite(&mut doc, anchor, "Rain stopped at noon.");
    attach(&mut doc, &Pos::body(0, anchor), label(266.));
    let view = lay(&doc);
    single(&view, 0);
    assert_eq!(view.page_of(&Pos::body(0, anchor + OBJ.len_utf8())), Some(1));
    let mut pages = vec![];
    for (i, page) in view.pages.iter().enumerate() {
        for item in &page.items {
            if matches!(item,Placed::Lines{story:StoryRef(Some(key)),..} if *key==id) {
                pages.push(i);
            }
        }
    }
    assert_eq!(pages, [1]);
}
#[test]
fn external_and_self_induced_breaks_have_different_exclusion_zones() {
    for by_note in [true, false] {
        let mut doc = prose();
        let second = rows(&lay(&doc), 1);
        let (at, object) = if by_note {
            cite(&mut doc, second[2].offset, &"Replicate sample also sent to the lab. ".repeat(28));
            (rows(&lay(&doc), 2)[0].offset + 5, label(301.))
        } else {
            (second.last().unwrap().offset + 2, rect_shape(204., 119., Float { wrap: Wrap::Square, ..page_float(72., 301.) }))
        };
        attach(&mut doc, &Pos::body(0, at), object);
        let view = lay(&doc);
        assert!(rows(&view, 2)[0].offset <= at);
        let r = single(&view, if by_note { 2 } else { 1 });
        if by_note {
            assert!(rows(&view, 1).iter().all(|line| line.inset < 1.));
        } else {
            check_wrap(&view, 1, r, usize::MAX);
        }
    }
}
#[test]
fn a_two_line_final_fragment_owns_the_object_on_its_first_line() {
    let source = "Dawn to dusk. ".repeat(1800);
    let full = lay(&Document::from_text(&source));
    let cutoff = rows(&full, 2)[0].offset;
    let mut doc = Document::from_text(&source[..cutoff + 5]);
    let view = lay(&doc);
    let tail = rows(&view, 2);
    assert_eq!(tail.len(), 2);
    assert!(rows(&view, 0).len() > rows(&view, 1).len());
    attach(&mut doc, &Pos::body(0, tail[0].offset + 1), rect_shape(83., 46., page_float(101., 205.)));
    single(&lay(&doc), 2);
}
