use super::*;
use body::Flow;
use skaf_docs_model::Pos;
use skaf_docs_model::para::{Anchor, Float, LINE_BREAK, Wrap};
use skaf_docs_model::props::{LineSpacing, NumRef};
use skaf_docs_model::section::{DocGrid, DocGridType};
use spacing::{gap_after, next_first_line};

fn body_paragraph(doc: &mut Document, index: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(index)).expect("body paragraph")
}

fn measured_start(doc: &Document) -> f32 {
    let mut height = 0.0;
    crate::pass::with_flow_page(doc, |ctx, page| {
        height = next_first_line(ctx, 0, page.col_w(), 0, false, &mut ctx.counters.clone());
    });
    height
}

#[test]
fn grid_spacing_offsets_the_reserved_gap() {
    crate::test_fonts();
    let mut doc = Document::from_text("Heading\nFollowing line");
    doc.last_section.doc_grid = Some(DocGrid { kind: DocGridType::Lines, line_pitch: 18.0, char_space: 0 });
    body_paragraph(&mut doc, 0).props.space_after = Some(30.0);
    let next = &mut body_paragraph(&mut doc, 1).props;
    next.space_before = Some(5.0);
    next.space_before_lines = Some(1.0);
    crate::pass::with_flow_page(&doc, |ctx, _| {
        let first = doc.body[0].as_para().expect("first paragraph");
        ctx.grid = para::Grid::of(ctx.doc, &doc.last_section);
        assert_eq!(gap_after(ctx, 0, &ctx.resolve_spaced(&first.props), false), 12.0);
    });
}

#[test]
fn kept_paragraphs_do_not_reserve_a_spacing_override() {
    crate::test_fonts();
    for listed in [false, true] {
        let mut doc = Document::from_text("Heading\nFollowing line");
        if listed {
            let list = Arc::make_mut(&mut doc.numbering).add_list(skaf_docs_model::ListKind::Numbered);
            for index in 0..2 {
                body_paragraph(&mut doc, index).props.numbering = Some(NumRef::new(list, 0));
            }
        }
        body_paragraph(&mut doc, 1).props.space_before = Some(0.0);
        let without_gap = measured_start(&doc);
        let next = &mut body_paragraph(&mut doc, 1).props;
        next.space_before = Some(48.0);
        if listed {
            next.space_before_auto = Some(true);
        } else {
            next.contextual_spacing = Some(true);
        }
        assert_eq!(measured_start(&doc), without_gap);
    }
}

#[test]
fn looking_ahead_uses_section_restart_without_advancing_the_live_list() {
    crate::test_fonts();
    let mut doc = Document::from_text("List before section\nList after section");
    let numbering = Arc::make_mut(&mut doc.numbering);
    let id = numbering.add_list(skaf_docs_model::ListKind::Numbered);
    let base = numbering.num(id).expect("list instance").abstract_id;
    numbering.abstracts.iter_mut().find(|entry| entry.id == base).expect("list definition").restart_after_section_break = true;
    body_paragraph(&mut doc, 0).props.numbering = Some(NumRef::new(id, 0));
    body_paragraph(&mut doc, 0).section = Some(Box::default());
    body_paragraph(&mut doc, 1).props.numbering = Some(NumRef::new(id, 0));
    let mut table = skaf_docs_model::Table::new(1, 1, 200.0);
    table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("cell", Default::default()))];
    doc.body.push(Block::Grid(table).into());
    crate::pass::with_flow_page(&doc, |ctx, page| {
        ctx.next_label(doc.body[0].as_para().expect("numbered paragraph"));
        let live = ctx.counters.values(&doc.numbering, id);
        for index in 0..2 {
            let mut preview = ctx.counters.clone();
            next_first_line(ctx, index, page.col_w(), 0, false, &mut preview);
            assert_eq!(ctx.counters.values(&doc.numbering, id), live);
            if index == 0 {
                assert_eq!(preview.values(&doc.numbering, id).expect("restarted list")[0], 1);
            }
        }
    });
}

fn columns(text: &str) -> Document {
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(Paragraph::with_text(text, Default::default()))];
    doc.settings.compat_mode = Some(15);
    doc.last_section.columns.count = 2;
    body_paragraph(&mut doc, 0).props.line_spacing = Some(LineSpacing::fixed(14.0));
    doc
}

#[test]
fn balancing_checks_the_available_width_again_after_a_keep_moves() {
    crate::test_fonts();
    let mut doc = columns("One two three four five six");
    body_paragraph(&mut doc, 0).props.keep_lines = Some(true);
    let first = doc.body[0].as_para().expect("kept paragraph");
    crate::pass::with_flow_page(&doc, |ctx, page| {
        let top = page.top;
        page.balance = Some((0, 28.1));
        page.cap_columns();
        let narrow = Rect::new(page.col_x(), top, page.col_w() - 26.0, 100.0);
        page.excl.push((narrow, false, None, WrapText::BothSides, AreaKind::Object));
        flow_body(ctx, page, first, BlockPlace { index: 0, body_top: top });
        assert_eq!(location(page), (1, 1));
        let column = page.col_x();
        let drawn = page
            .pages
            .last()
            .expect("page")
            .items
            .iter()
            .any(|item| matches!(item, Placed::Lines { story: StoryRef::Body, l0: 0, l1: 1, x, .. } if (*x - column).abs() < 0.01));
        assert!(drawn);
    });
}

#[test]
fn balancing_removes_a_late_float_if_no_lines_remain_in_the_column() {
    crate::test_fonts();
    let mut doc = columns(&format!("One{LINE_BREAK}Two{LINE_BREAK}Three"));
    body_paragraph(&mut doc, 0).props.widow_control = Some(true);
    let position = Pos::body(0, "One".len() + LINE_BREAK.len_utf8());
    let drawing = Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Float::default() };
    doc.insert_object(&position, crate::tests::rect_shape(20.0, 20.0, drawing), &Default::default()).expect("floating rectangle");
    let paragraph = doc.body[0].as_para().expect("three-line paragraph");
    crate::pass::with_flow_page(&doc, |ctx, page| {
        let top = page.top;
        let height = 14.1;
        page.advance(0, top);
        page.bottom = top + height;
        page.balance = Some((1, height));
        let mut flow = Flow::new(ctx, page, paragraph, (0, top));
        assert!(page.excl.is_empty());
        flow.l0 = 1;
        page.advance(0, top);
        assert!(flow.fresh(page));
        assert!((page.bottom - page.top - height).abs() < 0.01);
        flow.place_due_late(ctx, page);
        assert_eq!(page.excl.len(), 1);
        let fit = flow.fit_lines(ctx, page, &Notes::default(), 0.0);
        assert_eq!(fit.l1, 2);
        let (end, widowed) = flow.settled_end(ctx, page, &fit);
        assert_eq!((end, widowed), (1, true));
        let overflow = end == flow.l0 && flow.fresh(page) && !widowed;
        assert!(!flow.settle_late(page, end, overflow));
        assert!(page.excl.is_empty());
    });
}
