use super::*;
use crate::hit::Caret;
use skaf_docs_model::{
    para::{Anchor, COLUMN_BREAK, Float, PAGE_BREAK, Wrap},
    props::LineSpacing,
    section::{Columns, SectionProps, SectionStart},
    styles::{Style, StyleKind},
};

fn position(plan: &DocLayout, row: usize, byte: usize) -> Caret {
    plan.caret(&Pos::body(row, byte)).unwrap()
}

fn closer(doc: &mut Document, row: usize, continuation: SectionStart, columns: u32) {
    let mut section = SectionProps { start: continuation, ..Default::default() };
    section.columns.count = columns;
    doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap().section = Some(Box::new(section));
}

fn exact(doc: &mut Document, step: f32) {
    for block in &mut doc.body {
        let Block::Text(p) = Arc::make_mut(block) else { continue };
        p.props.line_spacing = Some(LineSpacing::fixed(step));
        p.props.space_before = Some(0.);
        p.props.space_after = Some(0.);
    }
}

fn close(actual: f32, wanted: f32, tolerance: f32) {
    assert!((actual - wanted).abs() < tolerance, "got {actual}, wanted {wanted}");
}

#[test]
fn hidden_continuous_closing_marks_resolve_direct_and_inherited_visibility() {
    crate::test_fonts();
    let where_after = |source: Option<StyleKind>, show_hidden| {
        let mut doc = Document::from_text("\nContinued register");
        exact(&mut doc, 13.);
        closer(&mut doc, 0, SectionStart::NextPage, 1);
        let mark = "StationHidden";
        Arc::make_mut(&mut doc.styles).upsert(Style {
            id: mark.into(),
            name: "Unused section ending".into(),
            kind: source.unwrap_or(StyleKind::Character),
            chr: CharProps { hidden: Some(true), ..Default::default() },
            ..Default::default()
        });
        let p = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        match source {
            Some(StyleKind::Character) => p.mark.style = Some(mark.into()),
            Some(StyleKind::Paragraph) => p.props.style = Some(mark.into()),
            _ => p.mark.hidden = Some(true),
        };
        let mark = doc.body[0].as_para().unwrap();
        assert!(doc.styles.resolve_char(mark.props.style.as_deref(), &mark.mark).hidden);
        doc.last_section.start = SectionStart::Continuous;
        position(&layout(&doc, &mut LayoutCache::new(), &LayoutOptions { show_hidden, ..Default::default() }), 1, 0).top
    };
    for hidden in [false, true] {
        let direct = where_after(None, hidden);
        for kind in [StyleKind::Character, StyleKind::Paragraph] {
            close(where_after(Some(kind), hidden), direct, 0.01);
        }
    }
    close(where_after(None, true) - where_after(None, false), 13., 0.01);
}

#[test]
fn blank_break_paragraphs_follow_their_next_sections_page_and_column_rules() {
    crate::test_fonts();
    let mut doc = Document::from_text("\nRecord A\n\nRecord B\n\nRecord C");
    exact(&mut doc, 14.);
    for (block, section) in [(0, SectionStart::NextPage), (2, SectionStart::Continuous), (4, SectionStart::NextPage)] {
        closer(&mut doc, block, section, 1);
    }
    doc.last_section.start = SectionStart::Continuous;
    let plan = lay(&doc);
    let [a, b, c] = [1, 3, 5].map(|row| position(&plan, row, 0));
    assert_eq!([a.page, b.page, c.page], [0, 1, 1]);
    close(a.top - b.top, 14., 0.011);
    close(c.top - b.top, 14., 0.011);

    for (mark, columns, start) in [
        ("", 1, SectionStart::Continuous),
        ("Visible", 1, SectionStart::Continuous),
        ("", 2, SectionStart::Continuous),
        ("", 1, SectionStart::NextPage),
    ] {
        let mut doc = Document::from_text(&format!("Starting\n{mark}\nLabel East\nLabel West\n\nFinishing"));
        exact(&mut doc, 14.);
        closer(&mut doc, 1, SectionStart::Continuous, 1);
        closer(&mut doc, 4, start, columns);
        doc.last_section.start = SectionStart::Continuous;
        let plan = lay(&doc);
        let [start_run, left, right, end] = [0, 2, 3, 5].map(|row| position(&plan, row, 0));
        if columns == 2 {
            close(left.top, right.top, 0.011);
            assert!(right.x > left.x + 100.);
            close(end.top - left.top, 14., 0.15);
        } else if start == SectionStart::NextPage {
            assert_eq!(left.page, 1);
        } else {
            close(left.top - start_run.top, if mark.is_empty() { 14. } else { 28. }, 0.15);
            close(end.top - right.top, 14., 0.15);
        }
    }
    let mut doc = Document::from_text("Title page\n\nNew heading");
    closer(&mut doc, 1, SectionStart::Continuous, 1);
    doc.last_section.start = SectionStart::Continuous;
    doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap().props.page_break_before = Some(true);
    assert_eq!(position(&lay(&doc), 2, 0).page, 1);
}

#[test]
fn a_hidden_closing_mark_keeps_room_only_for_drawn_inline_content() {
    let assemble = |object: Option<InlineObject>, hidden| {
        let mut doc = Document::from_text("Lead line\n\nNext section");
        closer(&mut doc, 1, SectionStart::NextPage, 1);
        doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().mark.hidden = Some(true);
        doc.last_section.start = SectionStart::Continuous;
        let at = Pos::body(1, 0);
        if let Some(item) = object {
            doc.insert_object(&at, item, &CharProps { hidden, ..Default::default() }).unwrap();
        }
        let layout = lay(&doc);
        (position(&layout, 2, 0), layout.object(&at, 0).map(|item| item.rect.bottom()))
    };
    let object = |wrap, hidden| rect_shape(136., 69., Float { wrap, hidden, ..Default::default() });
    let clean = assemble(None, None).0;
    let (image, edge) = assemble(Some(object(Wrap::Inline, false)), None);
    assert_eq!(image.page, 0);
    assert!(image.top >= clean.top + 69. - 0.01);
    assert!(image.top >= edge.unwrap() - 0.01);
    for (mode, hidden, run_hidden) in [(Wrap::InFrontOfText, false, None), (Wrap::Inline, true, None), (Wrap::Inline, false, Some(true))] {
        let (after, rect) = assemble(Some(object(mode, hidden)), run_hidden);
        close(after.top, clean.top, 0.01);
        if mode == Wrap::InFrontOfText {
            assert!(rect.is_some());
        }
    }

    let form = r#"<w:ffData><w:name w:val="LedgerOption"/><w:checkBox><w:sizeAuto/></w:checkBox></w:ffData>"#.into();
    let box_field = InlineObject::Field { instr: "FORMCHECKBOX".into(), result: String::new(), locked: false, dirty: false, code: false, form };
    let after = assemble(Some(box_field), None).0;
    assert!(after.top >= clean.top + 8.);
}

#[test]
fn a_run_of_empty_continuous_sections_advances_until_the_next_page_begins() {
    let ends = |count, font| {
        let mut doc = Document::from_text(&format!("Open ledger\n{}Close ledger", "\n".repeat(count)));
        for block in 1..=count {
            closer(&mut doc, block, SectionStart::Continuous, 1);
            doc.para_mut(StoryRef::Body, &Path::top(block)).unwrap().mark.size = font;
        }
        doc.last_section.start = SectionStart::Continuous;
        let plan = lay(&doc);
        let last = position(&plan, count + 1, 0);
        (last.page, last.top - position(&plan, 0, 0).top)
    };
    let gap = ends(3, None).1 - ends(1, None).1;
    assert!(gap > 0.);
    close(ends(5, None).1 - ends(3, None).1, gap, 0.15);
    let near_bottom = ends(55, None);
    assert_eq!(near_bottom.0, 1);
    for (count, size) in [(207, None), (110, Some(25.))] {
        let result = ends(count, size);
        assert_eq!(result.0, 1);
        close(result.1, near_bottom.1, 0.01);
    }
}

#[test]
fn a_paragraph_float_uses_the_origin_above_its_own_before_spacing() {
    crate::test_fonts();
    for (before, previous_after, offset) in
        [(0., 0., 0.), (0., 0., -8.25), (11., 0., 0.), (11., 0., -8.25), (22., 0., 0.), (22., 0., -8.25), (0., 11., 0.)]
    {
        let mut doc = Document::from_text("Above\nCaption");
        for (row, a, b) in [(0, 0., previous_after), (1, before, 0.)] {
            let p = doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap();
            p.props.space_before = Some(a);
            p.props.space_after = Some(b);
        }
        let float = Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, y: offset, ..Default::default() };
        doc.insert_object(&Pos::body(1, "Caption".len()), rect_shape(24., 19., float), &Default::default()).unwrap();
        let plan = lay(&doc);
        let first_bottom = plan.pages[0]
            .items
            .iter()
            .find_map(|part| match part {
                Placed::Lines { path, para, l0, l1, y, .. } if *path == Path::top(0) => crate::item_bottom(*y, para, *l0, *l1),
                _ => None,
            })
            .unwrap();
        let drawn = shapes(&plan.pages[0].items);
        assert_eq!(drawn.len(), 1);
        close(drawn[0].y, first_bottom + offset + previous_after, 1.);
    }
}

#[test]
fn unequal_columns_break_continuation_lines_to_the_destination_width() {
    crate::test_fonts();
    let label = "Notes";
    let long = "Compare the published survey with the readings from all available observation points beside the western track.";
    let mut doc = Document::from_text(&format!("{label}{COLUMN_BREAK}{long}"));
    doc.last_section.columns = Columns { count: 2, space: 25., separator: false, widths: vec![(73., 44.), (351., 0.)] };
    let plan = lay(&doc);
    let wide = plan.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { x, l0, l1, .. } => Some((*x, l1 - l0)),
            _ => None,
        })
        .last()
        .unwrap();
    assert!(wide.0 > doc.last_section.margin_left + 73. && wide.1 <= 3, "{wide:?}");
}

fn separated(body: &str, before: f32, after: f32, break_before: bool) -> Arc<Block> {
    let mut p = Paragraph::with_text(body, Default::default());
    p.props.space_before = Some(before);
    p.props.space_after = Some(after);
    p.props.page_break_before = Some(break_before);
    skaf_docs_model::para_block(p)
}

#[test]
fn spacing_at_a_page_break_depends_on_where_its_marker_is_stored() {
    crate::test_fonts();
    let new_page = |from, into, mode, offset| {
        let mut doc = Document::new();
        doc.settings.compat_mode = Some(mode);
        doc.body = vec![from, into];
        position(&lay(&doc), 1, offset)
    };
    let top = new_page(separated("Lead", 0., 0., false), separated("Target", 0., 0., true), 15, 0).top;
    for mode in [12, 14, 15] {
        for marker in [PAGE_BREAK.to_string(), format!("Lead{PAGE_BREAK}")] {
            for (before, pbb) in [(0., false), (26., false), (0., true)] {
                let y = new_page(separated(&marker, 0., 13.2, false), separated("Target", before, 0., pbb), mode, 0);
                assert_eq!(y.page, 1);
                close(y.top, top, 0.05);
            }
        }
    }
    let leading_marker = format!("{PAGE_BREAK}Target");
    let remains = new_page(separated("Lead", 0., 0., false), separated(&leading_marker, 26., 0., false), 15, PAGE_BREAK.len_utf8());
    assert_eq!(remains.page, 1);
    close(remains.top, top + 26., 0.05);
    for (mode, previous_after, expected) in [(14, 0., 26.), (15, 0., 0.), (14, 11., 15.), (14, 38., 0.)] {
        let result = new_page(separated("Lead", 0., previous_after, false), separated("Target", 26., 0., true), mode, 0);
        assert_eq!(result.page, 1);
        close(result.top, top + expected, 0.05);
    }

    let table_top = |marker: Option<&str>| {
        let mut doc = Document::new();
        doc.body = marker.map(|value| separated(value, 0., 13.2, false)).into_iter().collect();
        doc.body.push(Arc::new(Block::Grid(Table::new(1, 1, 435.))));
        let plan = lay(&doc);
        let page = plan.pages.last().unwrap();
        let cell_y = page.items.iter().find_map(|part| if let Placed::Cell { rect, .. } = part { Some(rect.y) } else { None }).unwrap();
        (plan.pages.len(), cell_y)
    };
    let (_, alone) = table_top(None);
    let lead = format!("Opening{PAGE_BREAK}");
    for marker in [PAGE_BREAK.to_string(), lead.clone()] {
        let found = table_top(Some(&marker));
        assert_eq!(found.0, 2);
        close(found.1, alone, 0.05);
    }
    let mut doc = Document::new();
    doc.body = vec![separated(&lead, 0., 0., false), separated("Target", 0., 0., false)];
    assert!(lay(&doc).caret(&Pos::body(0, lead.len())).is_some());
}
