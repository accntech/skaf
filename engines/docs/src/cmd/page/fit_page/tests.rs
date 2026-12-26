use super::*;
use skaf_docs_model::{
    Block, CharProps, FitState, Paragraph, Path, Style, StyleKind, Table, para::PAGE_BREAK, para_block, props::LineSpacing, styles::TableStyleParts,
};
use std::sync::Arc;

fn inspect(doc: &Document) -> Profile {
    Profile::read(doc, &LayoutOptions::default(), Mode::Baseline)
}
fn para(doc: &mut Document, index: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap()
}
fn styled_pair() -> Document {
    let mut doc = Document::from_text("Summary\nFirst item");
    for (idx, size, leading) in [(0, 15., LineSpacing::fixed(18.)), (1, 12., LineSpacing::Multiple(1.5))] {
        let p = para(&mut doc, idx);
        p.props.space_before = Some(16.);
        p.props.space_after = Some(0.);
        p.props.line_spacing = Some(leading);
        p.runs[0].props.size = Some(size);
    }
    doc
}

#[test]
fn candidate_search_has_a_finite_prefix_then_half_point_steps() {
    for bad in [-1., 0.] {
        let mut session = Session::new(styled_pair());
        assert!(matches!(fit_one_page(&mut session, &serde_json::json!({"stepPt":bad})), Err(CmdError::Params(_))));
    }
    let points = schedule(2., Some(0.001), false);
    assert_eq!(points.len(), MAX_FINE_STEPS + 4);
    assert_eq!(&points[MAX_FINE_STEPS..], &[(0.5, 1.), (1., 1.), (1.5, 1.), (2., 1.)]);
    assert_eq!(schedule(0., None, false), []);
    assert_eq!(schedule(2., None, false), [(0.5, 1.), (1., 1.), (2., 1.)]);
    assert_eq!(schedule(0., None, true), [(0., 0.94), (0., 0.92), (0., 0.90), (0., 0.88)]);
}

#[test]
fn measure_overlapping_non_text_items_without_double_counting() {
    assert_eq!(height(vec![]), 0.);
    assert_eq!(height(vec![(7., 13.), (3., 10.), (6., 8.), (13., 16.), (31., 29.), (f32::NAN, 2.)]), 13.);
    let mut page = Page { body: skaf_docs_geom::Rect::new(0., 0., 400., 600.), ..Default::default() };
    for (index, y) in [0., 75.].into_iter().enumerate() {
        page.items.push(Placed::Cell {
            story: StoryRef::Body,
            table: Path::top(1),
            row: index,
            cell: 0,
            rect: skaf_docs_geom::Rect::new(0., y, 150., 225.),
            covered: false,
            clip: false,
        });
    }
    assert_eq!(spill(&Document::new(), &page), (0, 0.5));
}

#[test]
fn paragraph_breaks_resolve_direct_style_and_nested_properties() {
    let mut doc = styled_pair();
    let mut style = Style { id: "Lead".into(), name: "Lead".into(), kind: StyleKind::Paragraph, ..Default::default() };
    style.para.page_break_before = Some(true);
    Arc::make_mut(&mut doc.styles).upsert(style);
    let props = &mut para(&mut doc, 1).props;
    props.style = Some("Lead".into());
    assert!(inspect(&doc).forced_break);
    para(&mut doc, 1).props.page_break_before = Some(false);
    assert!(!inspect(&doc).forced_break);
    para(&mut doc, 1).props.page_break_before = Some(true);
    assert!(inspect(&doc).forced_break);
    let mut outer = Table::new(1, 2, 260.);
    let mut inner = Table::new(1, 1, 90.);
    inner.rows[0].cells[0].blocks = std::mem::take(&mut doc.body);
    outer.rows[0].cells[1].blocks = vec![Arc::new(Block::Grid(inner))];
    doc.body = vec![Arc::new(Block::Grid(outer)), para_block(Paragraph::with_text("Tail", CharProps::default()))];
    let result = inspect(&doc);
    assert!(result.forced_break);
    let sizes = &result.state.original_font_locations;
    assert_eq!(sizes["body/0/tbl/r0/c1/0/tbl/r0/c0/1/r0/size"], 12.);
    assert!(sizes.contains_key("body/1/r0/size"));
}

#[test]
fn manual_breaks_obey_revision_and_hidden_text_visibility() {
    for hidden in [false, true] {
        let mut doc = Document::from_text(&format!("old{PAGE_BREAK}new"));
        let style = &mut para(&mut doc, 0).runs[0].props;
        if hidden {
            style.hidden = Some(true)
        } else {
            style.del = Some(2)
        }
        for shown in [false, true] {
            let opts = LayoutOptions {
                show_hidden: shown,
                hide_deleted: !shown,
                hide_marked: Default::default(),
                deletions_in_balloons: false,
                ..Default::default()
            };
            assert_eq!(Profile::read(&doc, &opts, Mode::Baseline).forced_break, shown);
        }
    }
}

#[test]
fn first_row_visibility_uses_the_table_style() {
    let mut doc = Document::from_text(&format!("left{PAGE_BREAK}right"));
    let mut table = Table::new(2, 1, 180.);
    let mut parts = TableStyleParts::default();
    parts.header_chr.hidden = Some(true);
    let mut theme = Style { kind: StyleKind::Table, table: Some(parts), ..Default::default() };
    theme.id = "Folded".into();
    theme.name = theme.id.clone();
    table.props.style = Some(theme.id.clone());
    table.rows[0].cells[0].blocks = std::mem::take(&mut doc.body);
    doc.body.push(Arc::new(Block::Grid(table)));
    Arc::make_mut(&mut doc.styles).upsert(theme);
    for show_hidden in [true, false] {
        let opts = LayoutOptions { show_hidden, ..Default::default() };
        assert_eq!(Profile::read(&doc, &opts, Mode::Baseline).forced_break, show_hidden);
    }
}

#[test]
fn history_is_keyed_and_resets_separately_for_font_and_spacing() {
    let original = styled_pair();
    let mut before = inspect(&original).state;
    before.cum_delta = 1.;
    before.cum_space = 0.94;
    let check = |doc: &Document, font, spacing| {
        let used = Budget::remaining(&inspect(doc).state, Some(&before));
        assert_eq!((used.font, used.spacing), (font, spacing));
    };
    let mut current = original.clone();
    check(&current, 0., 1.);
    fit_document_typography(&mut current, 1., 0.94);
    check(&current, 1., 0.94);
    current.body.swap(0, 1);
    check(&current, 1., 0.94);
    current.body.swap(0, 1);
    for i in 0..2 {
        para(&mut current, i).props = original.body[i].as_para().unwrap().props.clone();
    }
    check(&current, 1., 1.);
    para(&mut current, 1).runs[0].props.size = Some(15.);
    check(&current, 1., 1.);
    current = original.clone();
    para(&mut current, 1).props.space_before = Some(14.);
    check(&current, 0., 0.94);
    para(&mut current, 1).props.space_before = Some(16.);
    para(&mut current, 0).props.line_spacing = Some(LineSpacing::fixed(17.));
    check(&current, 0., 0.94);
    para(&mut current, 0).props.line_spacing = Some(LineSpacing::minimum(18.));
    check(&current, 0., 0.94);
    para(&mut current, 0).props.line_spacing = Some(LineSpacing::fixed(18.));
    check(&current, 0., 1.);
}

#[test]
fn legacy_history_compares_only_matching_units_and_reductions_within_budget() {
    let previous = FitState {
        original_font_sizes: vec![14., 22.],
        original_line_spacings: vec![LineSpacing::fixed(15.)],
        cum_delta: 1.,
        cum_space: 0.9,
        ..Default::default()
    };
    let mut current = FitState { original_font_sizes: vec![12., 14.], original_line_spacings: vec![LineSpacing::minimum(14.)], ..Default::default() };
    let used = Budget::remaining(&current, Some(&previous));
    assert_eq!((used.font, used.spacing), (0., 1.));
    current.original_font_sizes.push(21.);
    current.original_line_spacings.push(LineSpacing::fixed(14.));
    let used = Budget::remaining(&current, Some(&previous));
    assert_eq!((used.font, used.spacing), (1., 0.9));
    assert_eq!(used.limit(0.5, 0.96), None);
    assert_eq!(used.limit(0., 0.94), None);
}

#[test]
fn probe_uses_the_editors_revisions_and_number_system() {
    let mut editor = Session::new(styled_pair());
    editor.view.mode = ViewMode::Print;
    editor.view.numeral = skaf_docs_layout::NumeralMode::Hindi;
    editor.prefs.markup.insertions_deletions = true;
    editor.prefs.markup.balloons = skaf_docs_layout::display::BalloonMode::Revisions;
    editor.view.proofing = false;
    editor.prefs.mark_grammar = false;
    for markup in [true, false] {
        editor.view.show_markup = markup;
        let print = print_settings(&editor);
        assert_eq!(print.numeral, editor.view.numeral.resolve(crate::locale::system_locale()));
        assert_eq!(print.hide_marked, editor.prefs.markup.hidden_deletions());
        assert_eq!(print.hide_deleted, !markup);
        assert_eq!(print.deletions_in_balloons, editor.revisions_in_balloons());
        let predicted = layout(&editor.doc, &mut LayoutCache::new(), &print).pages.len();
        assert_eq!(editor.layout().pages.len(), predicted);
    }
}
