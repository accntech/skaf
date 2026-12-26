//! Regression cases for the page-fit command and its document history.
use crate::{CmdError, Session};
use serde_json::{Value, json};
use skaf_docs_layout::{DECOR_STORY, Placed};
use skaf_docs_model::{
    Block, Blocks, Document, FitState, InlineObject, Paragraph, PartKind, Pos, StoryRef, Style, StyleKind, Table,
    para::{NoteKind, PAGE_BREAK, ShapeKind},
    para_block,
    props::{CharProps, LineSpacing, VertAlign},
    section::{LineNumbering, PageVAlign},
    styles::TableStyleParts,
};
use std::sync::Arc;

const FIT: &str = "layout.fitOnePage";
const FONT: &str = "Inter";

fn run(session: &mut Session, command: &str, args: Value) -> Value {
    session.run(command, &args).unwrap_or_else(|error| panic!("{command} failed: {error}"))
}

fn sample(rows: usize) -> Session {
    let text: String = (1..=rows).map(|line| format!("Entry {line} lists supplies for the workshop schedule.\n")).collect();
    let mut doc = Document::from_text(&text);
    Arc::make_mut(&mut doc.styles).default_chr.font = Some(FONT.into());
    Session::new(doc)
}

fn invalidated(file: &mut Session) {
    file.touch();
    file.relayout();
}

fn pages(file: &mut Session) -> usize {
    file.layout().pages.len()
}

fn fit(file: &mut Session, settings: Value) {
    run(file, FIT, settings);
    assert_eq!(pages(file), 1);
}

fn refused(file: &mut Session, args: Value, reason: &str) {
    let before = (file.doc.clone(), file.sel.clone(), file.undo_depth());
    let error = file.run(FIT, &args).expect_err("fit must be refused");
    assert!(error.to_string().contains(reason), "expected {reason:?}, got {error}");
    assert_eq!((&file.doc, &file.sel, file.undo_depth()), (&before.0, &before.1, before.2));
}

fn boundary(make: impl Fn(usize) -> Session) -> usize {
    let (mut fits, mut spills) = (1, 128);
    assert_eq!(pages(&mut make(fits)), 1);
    assert!(pages(&mut make(spills)) >= 2);
    while spills - fits > 1 {
        let mid = (spills + fits) / 2;
        if pages(&mut make(mid)) == 1 {
            fits = mid;
        } else {
            spills = mid;
        }
    }
    spills
}

fn slight_spill() -> Session {
    let mut file = sample(boundary(sample));
    assert_eq!(pages(&mut file), 2);
    file
}

fn all_paragraphs(file: &mut Session, mut change: impl FnMut(&mut Paragraph)) {
    for block in &mut file.doc.body {
        if let Block::Text(p) = Arc::make_mut(block) {
            change(p);
        }
    }
    invalidated(file);
}

fn first(file: &mut Session) -> &mut Paragraph {
    file.doc.para_mut(StoryRef::Body, &skaf_docs_model::Path::top(0)).unwrap()
}

fn set_font(file: &mut Session, points: f32, mark: bool) {
    all_paragraphs(file, |para| {
        if mark {
            para.mark.size = Some(points);
        }
        for run in &mut para.runs {
            run.props.size = Some(points);
        }
    });
}

fn at_size(rows: usize, points: f32, mark: bool) -> Session {
    let mut file = sample(rows);
    set_font(&mut file, points, mark);
    file
}

fn assert_font(file: &mut Session) {
    let layout = file.layout();
    let mut count = 0;
    for item in layout.pages.iter().flat_map(|page| &page.items) {
        if let Placed::Lines { story: StoryRef::Body, para, .. } = item {
            for style in &para.styles {
                assert_eq!(style.face.family, FONT);
                count += 1;
            }
        }
    }
    assert!(count > 0);
}

fn spill_margin(file: &mut Session) {
    assert_eq!(pages(file), 1);
    let last = file.doc.body.len() - 1;
    let before = file.doc.body[last].as_para().unwrap().props.space_before.unwrap_or_default();
    let mut place = |tics: u32| {
        let p = file.doc.para_mut(StoryRef::Body, &skaf_docs_model::Path::top(last)).unwrap();
        p.props.space_before = Some(before + tics as f32 / 2.);
        invalidated(file);
        pages(file)
    };
    let (mut fits, mut spills) = (0, 400);
    assert_eq!(place(spills), 2, "one last paragraph must be able to spill");
    while spills - fits > 1 {
        let step = (spills + fits) / 2;
        if place(step) == 1 {
            fits = step;
        } else {
            spills = step;
        }
    }
    assert_eq!(place(spills), 2);
}

fn font_args(limit: f32) -> Value {
    json!({"maxDeltaPt":limit,"adjustSpacing":false})
}

fn font_budget(file: &Session, delta: f32) {
    assert_eq!(file.doc.fit_state.as_ref().map(|state| state.cum_delta), Some(delta));
}

fn add_rows(file: &mut Session, count: usize) {
    for index in 1..=count {
        run(file, "text.insert", json!({"text":format!("Supplementary entry {index}\n")}));
    }
    assert_eq!(pages(file), 2);
}

#[test]
fn already_fitted_pages_report_failure_even_with_an_exhausted_budget() {
    for exhausted in [false, true] {
        let mut file = sample(4);
        if exhausted {
            exhaust_budget(&mut file);
        }
        let before = file.doc.clone();
        let reply = file.run(FIT, &json!({}));
        assert!(matches!(reply, Err(CmdError::Failed(_))));
        assert!(reply.unwrap_err().to_string().contains("already fits on one page"));
        assert_eq!(file.doc, before);
    }
}

#[test]
fn manual_section_and_paragraph_breaks_cannot_be_shrunk_away() {
    for (index, mut file) in
        [Session::new(Document::from_text(&format!("Before\n{PAGE_BREAK}After"))), slight_spill(), Session::new(Document::from_text("Beginning"))]
            .into_iter()
            .enumerate()
    {
        if index == 1 {
            let paragraph = file.doc.para_mut(StoryRef::Body, &skaf_docs_model::Path::top(1)).unwrap();
            paragraph.props.page_break_before = Some(true);
            invalidated(&mut file);
        } else if index == 2 {
            file.sel = crate::Selection::caret(file.doc.end_of(StoryRef::Body));
            run(&mut file, "layout.break", json!({"kind":"nextPage"}));
            run(&mut file, "text.insert", json!({"text":"Next section"}));
        }
        assert_eq!(pages(&mut file), 2);
        refused(&mut file, json!({}), "explicit page or section breaks");
    }
}

#[test]
fn condensing_a_small_overflow_changes_only_typography_and_groups_undo() {
    let mut file = slight_spill();
    let original = file.doc.clone();
    let original_plain = original.plain_text(StoryRef::Body);
    let before = file.undo_depth();
    fit(&mut file, json!({}));
    assert_eq!(file.doc.plain_text(StoryRef::Body), original_plain);
    assert!(file.status.contains("Document fitted to 1 page"));
    assert!(file.doc.custom_props.is_empty());
    assert_eq!(file.undo_depth(), before + 1);
    run(&mut file, "edit.undo", json!({}));
    assert_eq!(file.doc, original);
    assert_eq!(pages(&mut file), 2);
    run(&mut file, "edit.redo", json!({}));
    assert_eq!(pages(&mut file), 1);
}

#[test]
fn font_delta_limit_and_fine_steps_bound_candidate_search() {
    let mut file = slight_spill();
    refused(&mut file, font_args(0.), "no permitted typography adjustment");
    fit(&mut file, font_args(0.5));
    font_budget(&file, 0.5);

    let make = |rows| at_size(rows, 11.4, true);
    let rows = boundary(make) - 1;
    let mut fine = at_size(rows, 11.1, true);
    spill_margin(&mut fine);
    set_font(&mut fine, 11.4, true);
    assert_font(&mut fine);
    refused(&mut fine, font_args(0.4), "no permitted typography adjustment");
    refused(&mut fine, json!({"maxDeltaPt":0.3,"stepPt":0.1,"adjustSpacing":false}), "no permitted typography adjustment");
    fit(&mut fine, json!({"maxDeltaPt":0.4,"stepPt":0.1,"adjustSpacing":false}));
    assert!(fine.status.contains("font: -0.4 pt"));

    let mut precise = slight_spill();
    fit(&mut precise, json!({"maxDeltaPt":2.0,"stepPt":0.001,"adjustSpacing":false}));
}

#[test]
fn larger_allowed_reduction_works_but_heavy_overflow_receives_its_own_error() {
    for (extra, allowed) in [(8, true), (16, false)] {
        let mut file = slight_spill();
        add_rows(&mut file, extra);
        if allowed {
            fit(&mut file, json!({"maxDeltaPt":3.0}));
        } else {
            refused(&mut file, json!({"maxDeltaPt":0.5}), "exceeds limits for aesthetic page reduction");
        }
    }
}

#[test]
fn spacing_can_shrink_at_the_readability_floor_without_spending_font_budget() {
    for points in [8., 8.5] {
        let make = |rows| at_size(rows, points, false);
        let mut file = make(boundary(make));
        assert!(file.doc.fit_state.is_none());
        refused(&mut file, font_args(0.5), "readability limits");
        if points == 8.5 {
            fit(&mut file, json!({}));
            assert!(file.status.contains("spacing: "));
            assert!(!file.status.contains("font: -"));
            font_budget(&file, 0.);
        }
    }
}

fn exhaust_budget(file: &mut Session) {
    all_paragraphs(file, |p| {
        p.props.line_spacing = Some(LineSpacing::Multiple(0.94));
        for run in &mut p.runs {
            run.props.size = Some(11.);
        }
    });
    file.doc.fit_state = Some(FitState {
        cum_delta: 1.,
        cum_space: 0.94,
        original_font_sizes: vec![12.],
        original_line_spacings: vec![LineSpacing::Multiple(1.)],
        ..Default::default()
    });
}

#[test]
fn an_exhausted_document_cannot_shrink_until_its_typography_is_restored() {
    let make = |rows| {
        let mut file = sample(rows);
        exhaust_budget(&mut file);
        file
    };
    let mut exhausted = make(boundary(make));
    refused(&mut exhausted, json!({}), "readability limits");
    let mut file = slight_spill();
    fit(&mut file, json!({}));
    let normal = Arc::make_mut(&mut file.doc.styles).get_mut("Normal").unwrap();
    normal.chr.size = Some(12.);
    normal.para.line_spacing = Some(LineSpacing::Multiple(1.15));
    all_paragraphs(&mut file, |p| {
        p.props.line_spacing = None;
        for run in &mut p.runs {
            run.props.size = None;
        }
    });
    for _ in 0..32 {
        if pages(&mut file) > 1 {
            break;
        }
        run(&mut file, "text.insert", json!({"text":"Restored typography sample.\n"}));
    }
    assert_eq!(pages(&mut file), 2);
    fit(&mut file, json!({}));
}

#[test]
fn cumulative_font_budget_survives_small_run_restoration_and_native_json_reopen() {
    for restore_small in [false, true] {
        let mut file = slight_spill();
        if restore_small {
            first(&mut file).push_text(" Detail", &CharProps { size: Some(9.), ..Default::default() });
            invalidated(&mut file);
        }
        fit(&mut file, font_args(0.5));
        font_budget(&file, 0.5);
        if restore_small {
            first(&mut file).runs.last_mut().unwrap().props.size = Some(12.);
            invalidated(&mut file);
        }
        add_rows(&mut file, 12);
        let before = file.doc.clone();
        assert!(file.run(FIT, &json!({})).is_err());
        assert_eq!(file.doc, before);
    }

    let mut original = sample(boundary(sample) - 1);
    spill_margin(&mut original);
    assert_font(&mut original);
    fit(&mut original, font_args(0.5));
    let stored = serde_json::to_vec(&original.doc).unwrap();
    let reopened: Document = serde_json::from_slice(&stored).unwrap();
    let mut file = Session::new(reopened);
    assert!(file.doc.custom_props.is_empty());
    font_budget(&file, 0.5);
    spill_margin(&mut file);
    fit(&mut file, font_args(0.5));
    font_budget(&file, 1.0);
    spill_margin(&mut file);
    refused(&mut file, font_args(0.5), "no permitted typography adjustment");
}

#[test]
fn reduced_complex_script_size_alone_retains_cumulative_provenance() {
    let mut file = slight_spill();
    let initial_style = Arc::clone(&file.doc.styles);
    first(&mut file).runs[0].props.size_cs = Some(14.);
    invalidated(&mut file);
    fit(&mut file, font_args(0.5));
    font_budget(&file, 0.5);
    assert_eq!(first(&mut file).runs[0].props.size_cs, Some(13.5));
    file.doc.styles = initial_style;
    invalidated(&mut file);
    assert_eq!(pages(&mut file), 2);
    fit(&mut file, font_args(0.5));
    font_budget(&file, 1.);
    let snapshot = file.doc.clone();
    assert!(file.run(FIT, &font_args(0.5)).is_err());
    assert_eq!(file.doc, snapshot);
}

fn size(points: f32) -> CharProps {
    CharProps { size: Some(points), ..Default::default() }
}

#[test]
fn a_trial_cannot_leave_editable_body_and_table_text_below_the_readability_floor() {
    let mut complex = slight_spill();
    complex.doc.body.insert(
        0,
        para_block(Paragraph::with_text("تجربة كتابة", CharProps { size: Some(12.), size_cs: Some(9.), cs: Some(true), ..Default::default() })),
    );
    invalidated(&mut complex);
    assert_eq!(pages(&mut complex), 2);
    let _ = complex.run(FIT, &font_args(1.));
    assert!(first(&mut complex).runs[0].props.size_cs.unwrap() >= 8.5);

    let mut box_file = slight_spill();
    let part = box_file.doc.add_part(PartKind::TextBox, vec![para_block(Paragraph::with_text("Attached panel", size(9.)))]);
    let shape = InlineObject::Shape {
        kind: ShapeKind::TextBox,
        w: 100.,
        h: 48.,
        fill: None,
        stroke: None,
        stroke_width: 0.5,
        float: Default::default(),
        story: Some(part),
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    };
    box_file.doc.insert_object(&Pos::body(0, 0), shape, &CharProps::default()).unwrap();
    invalidated(&mut box_file);
    assert_eq!(pages(&mut box_file), 2);
    let _ = box_file.run(FIT, &font_args(1.));
    let text = box_file.doc.para(StoryRef::part(part), &skaf_docs_model::Path::top(0)).unwrap();
    assert!(text.runs[0].props.size.unwrap() >= 8.5);

    for style in [false, true] {
        let name = "Table copy";
        let mut file = slight_spill();
        let mut table = Table::new(1, 1, 400.);
        if style {
            Arc::make_mut(&mut file.doc.styles).upsert(Style {
                id: name.into(),
                name: name.into(),
                kind: StyleKind::Table,
                chr: size(9.),
                table: Some(TableStyleParts::default()),
                ..Default::default()
            });
            table.props.style = Some(name.into());
        }
        let styling = if style { CharProps::default() } else { size(9.) };
        table.rows[0].cells[0].blocks = vec![para_block(Paragraph::with_text("Recorded values", styling))];
        file.doc.body.insert(0, Arc::new(Block::Grid(table)));
        invalidated(&mut file);
        assert_eq!(pages(&mut file), 2);
        let _ = file.run(FIT, &font_args(1.));
        let resolved = if style {
            file.doc.styles.table_style(name).unwrap().text.run.size.unwrap()
        } else {
            file.doc.body[0].as_table().unwrap().rows[0].cells[0].blocks[0].as_para().unwrap().runs[0].props.size.unwrap()
        };
        assert!(resolved >= 8.5);
    }
}

fn long_paragraph(repeated: usize, props: &CharProps) -> Paragraph {
    let content = "Prepare the equipment and write down how to use it. ".repeat(repeated);
    Paragraph::with_text(&content, props.clone())
}

fn paragraph_file(paragraph: Paragraph) -> Session {
    let mut file = sample(0);
    file.doc.body = vec![para_block(paragraph)];
    invalidated(&mut file);
    file
}

#[test]
fn a_long_paragraph_is_evaluated_using_only_its_lines_placed_on_the_last_page() {
    let make = |rows| paragraph_file(long_paragraph(rows, &CharProps::default()));
    let mut file = make(boundary(make));
    assert_eq!(pages(&mut file), 2);
    assert_eq!(paragraph_file(long_paragraph(1, &CharProps::default())).doc.body.len(), file.doc.body.len());
    fit(&mut file, json!({}));
}

#[test]
fn tiny_paragraph_marks_and_comments_do_not_limit_the_body_text() {
    for comment in [false, true] {
        let mut file = slight_spill();
        if comment {
            file.doc.add_part(PartKind::Comment, vec![para_block(Paragraph::with_text("Reviewer note", size(6.)))]);
        } else {
            first(&mut file).mark.size = Some(1.);
        }
        invalidated(&mut file);
        assert_eq!(pages(&mut file), 2);
        fit(&mut file, json!({}));
    }
}

#[test]
fn inherited_superscript_and_subscript_are_exempt_from_the_font_floor() {
    for alignment in [VertAlign::Superscript, VertAlign::Subscript] {
        let make = |rows| {
            let name = "Annotation glyph";
            let mut p = long_paragraph(rows, &size(11.));
            p.push_text("123", &CharProps { style: Some(name.into()), ..Default::default() });
            let mut file = paragraph_file(p);
            Arc::make_mut(&mut file.doc.styles).upsert(Style {
                id: name.into(),
                name: name.into(),
                kind: StyleKind::Character,
                chr: CharProps { vert_align: Some(alignment), ..size(7.) },
                ..Default::default()
            });
            invalidated(&mut file);
            file
        };
        let mut file = make(boundary(make));
        assert_eq!(pages(&mut file), 2);
        fit(&mut file, json!({}));
    }
}

#[test]
fn zero_delta_never_reduces_a_fractional_font_size() {
    let make = |rows| paragraph_file(long_paragraph(rows, &size(10.3)));
    let mut file = make(boundary(make));
    assert_eq!(pages(&mut file), 2);
    let _ = file.run(FIT, &json!({"maxDeltaPt":0.,"stepPt":0.001}));
    assert_eq!(first(&mut file).runs[0].props.size, Some(10.3));
}

#[test]
fn fit_refuses_to_change_protected_or_tracked_styles() {
    for protect in [false, true] {
        let mut file = slight_spill();
        let phrase = if protect {
            file.doc.settings.protection = Some("none".into());
            file.doc.settings.protect_formatting = true;
            "formatting is limited to the document's styles"
        } else {
            file.doc.settings.track_changes = true;
            file.prefs.markup.track_formatting = true;
            "tracks formatting changes"
        };
        refused(&mut file, json!({}), phrase);
    }
}

#[test]
fn view_flags_determine_whether_small_hidden_or_deleted_text_limits_fit() {
    for hidden in [false, true] {
        for show in [false, true] {
            let mut file = slight_spill();
            let mut small = size(6.);
            if hidden {
                small.hidden = Some(true);
            } else {
                small.del = Some(1);
            }
            first(&mut file).push_text(" Minor suffix", &small);
            file.view.show_markup = !hidden && show;
            file.view.marks = hidden && show;
            file.prefs.marks.set_hidden(false);
            invalidated(&mut file);
            if show {
                refused(&mut file, font_args(0.5), "readability limits");
            } else {
                fit(&mut file, font_args(0.5));
            }
        }
    }
}

#[test]
fn vertical_alignment_translation_does_not_increase_measured_spill() {
    let mut file = slight_spill();
    file.doc.last_section.valign = PageVAlign::Bottom;
    invalidated(&mut file);
    assert_eq!(pages(&mut file), 2);
    fit(&mut file, font_args(0.5));
}

fn note(file: &mut Session, blocks: Blocks, last: bool) -> u32 {
    let index = if last { file.doc.body.len() - 1 } else { 0 };
    let part = file.doc.add_part(PartKind::Footnote, blocks);
    let marker = InlineObject::NoteRef { kind: NoteKind::Footnote, id: part, custom: String::new() };
    file.doc.insert_object(&Pos::body(index, 0), marker, &CharProps::default()).unwrap();
    invalidated(file);
    part
}

#[test]
fn footnotes_and_separators_use_occupied_height_regardless_of_vertical_placement() {
    for (last, separator) in [(false, false), (true, false), (true, true)] {
        let mut file = slight_spill();
        if separator {
            file.doc.footnote_separators.separator = Some(vec![para_block(Paragraph::with_text("···", CharProps::default()))]);
        }
        let id = note(&mut file, vec![para_block(Paragraph::with_text("Supporting reference.", CharProps::default()))], last);
        let layout = file.layout();
        assert_eq!(layout.pages.len(), 2);
        let page = &layout.pages[usize::from(last)];
        assert!(page.items.iter().any(|item| matches!(item,Placed::Lines{story:StoryRef(Some(key)),..} if *key==id)));
        if separator {
            assert!(page.items.iter().any(|item| matches!(item,Placed::Lines{story,..} if *story==DECOR_STORY)));
        }
        fit(&mut file, json!({}));
    }
}

#[test]
fn adjacent_footnote_cells_use_one_vertical_interval() {
    let mut file = slight_spill();
    let mut table = Table::new(1, 3, 420.);
    for cell in &mut table.rows[0].cells {
        cell.blocks = vec![para_block(Paragraph::with_text("Deliver the stock to the office again after lunch.", size(21.)))];
    }
    let story = note(&mut file, vec![Arc::new(Block::Grid(table))], true);
    let layout = file.layout();
    assert_eq!(layout.pages.len(), 2);
    let cells = layout.pages[1].items.iter().filter(|entry| matches!(entry,Placed::Cell{story:StoryRef(Some(id)),..} if *id==story)).count();
    assert!(cells >= 2);
    fit(&mut file, json!({"maxDeltaPt":4.}));
}

#[test]
fn decorations_from_line_numbering_are_not_extra_body_lines() {
    let make = |rows| {
        let mut file = sample(rows);
        file.doc.last_section.line_numbers = Some(LineNumbering::default());
        invalidated(&mut file);
        file
    };
    let mut file = make(boundary(make) + 7);
    let layout = file.layout();
    assert_eq!(layout.pages.len(), 2);
    let mut body = 0usize;
    let mut decorations = 0usize;
    for entry in &layout.pages[1].items {
        if let Placed::Lines { story, l0, l1, .. } = entry {
            if *story == StoryRef::Body {
                body += l1 - l0;
            }
            if *story == DECOR_STORY {
                decorations += 1;
            }
        }
    }
    assert!((7..=12).contains(&body));
    assert!(decorations > 0);
    fit(&mut file, json!({"maxDeltaPt":4.}));
}

#[test]
fn changing_paragraph_mark_sizes_leaves_the_fixed_spacing_budget_in_place() {
    let make = |rows| {
        let mut file = sample(rows);
        all_paragraphs(&mut file, |p| p.props.line_spacing = Some(LineSpacing::fixed(16.)));
        file
    };
    let mut file = make(boundary(make));
    let settings = json!({"maxDeltaPt":0.,"adjustSpacing":true});
    fit(&mut file, settings.clone());
    assert!(file.doc.fit_state.as_ref().is_some_and(|state| state.cum_space < 1.));
    all_paragraphs(&mut file, |p| p.mark.size = Some(24.));
    let save = file.doc.clone();
    assert!(file.run(FIT, &settings).is_err());
    assert_eq!(file.doc, save);
}
