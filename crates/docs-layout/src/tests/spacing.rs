use super::*;
use skaf_docs_model::{
    CharProps, ListKind, Paragraph, PartKind, SectionProps, Style, para_block,
    props::{LineSpacing, NumRef, TextFrame},
    section::SectionStart,
};

const STEP: f32 = 24.0;
const PRIMARY: &str = "Report";
const SECONDARY: &str = "Attachment";

#[derive(Clone, Copy, Debug)]
enum Flow {
    Body,
    Cell,
    Header,
}

fn setup() {
    crate::test_fonts();
}

fn nearly(actual: f32, expected: f32, variant: impl std::fmt::Debug) {
    assert!((actual - expected).abs() < 0.01, "{variant:?}: measured {actual}, expected {expected}");
}

fn sheet() -> Document {
    let mut doc = Document::new();
    for label in [PRIMARY, SECONDARY] {
        Arc::make_mut(&mut doc.styles).upsert(Style { id: label.into(), name: label.into(), ..Default::default() });
    }
    doc
}

fn paragraph(text: &str, properties: ParaProps, calibrated: bool) -> Paragraph {
    let chars =
        if calibrated { CharProps { font: Some(WRAP_TEST_FONT.into()), size: Some(12.0), ..Default::default() } } else { CharProps::default() };
    let mut paragraph = Paragraph::with_text(text, chars);
    paragraph.props = properties;
    paragraph
}

fn spacing(style: Option<&str>, before: f32, after: f32, contextual: Option<bool>) -> ParaProps {
    ParaProps {
        style: style.map(str::to_owned),
        space_before: Some(before),
        space_after: Some(after),
        contextual_spacing: contextual,
        line_spacing: Some(LineSpacing::fixed(STEP)),
        ..Default::default()
    }
}

fn put(doc: &mut Document, flow: Flow, paragraphs: Vec<Arc<Block>>, unstyled_cell: bool) {
    match flow {
        Flow::Body => doc.body = paragraphs,
        Flow::Header => doc.last_section.headers.default = Some(doc.add_part(PartKind::Header, paragraphs)),
        Flow::Cell => {
            let mut table = Table::new(1, 1, if unstyled_cell { 468.0 } else { 400.0 });
            if unstyled_cell {
                table.props.style = None;
                table.props.cell_margins = Some([0.0; 4]);
            }
            table.rows[0].cells[0].blocks = paragraphs;
            doc.body = vec![Arc::new(Block::Grid(table))];
        }
    }
}

fn first_baselines(doc: &Document, flow: Flow) -> Vec<f32> {
    let result = lay(doc);
    let page = &result.pages[0];
    let visible = if matches!(flow, Flow::Header) { &page.header } else { &page.items };
    visible
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { para, l0, y, .. } => para.lines.get(*l0).map(|line| *y + line.baseline),
            _ => None,
        })
        .collect()
}

fn single_gap(doc: &Document, flow: Flow) -> f32 {
    let rows = first_baselines(doc, flow);
    let [above, below] = rows.as_slice() else { panic!("two visible lines expected, got {rows:?}") };
    below - above - STEP
}

#[test]
fn table_outdents_follow_compatibility_mode_and_indent_source() {
    setup();
    let probes = [
        (14, None, None, 1.0, 0.0, Some(7.2), 7.2),
        (15, None, None, 1.0, 0.0, Some(7.2), 7.2),
        (12, Some(0.0), None, 0.0, 0.0, Some(7.2), 0.0),
        (12, Some(0.0), None, 10.0, 10.0, Some(2.0), 0.0),
        (12, Some(20.0), None, 10.0, 10.0, Some(2.0), 20.0),
        (12, None, None, 0.0, 0.0, Some(7.2), 7.2),
        (12, None, None, 10.0, 10.0, Some(2.0), 2.0),
        (15, Some(0.0), None, 1.0, 1.0, Some(7.2), 7.2),
        (15, None, None, 1.0, 1.0, Some(7.2), 7.2),
        (12, None, Some("TableGrid"), 5.4, 5.4, None, 0.0),
        (12, None, None, 5.4, 5.4, None, 5.4),
        (15, None, Some("TableGrid"), 5.4, 5.4, None, 5.65),
    ];
    for (mode, indent, style, margin, trailing, own, expected) in probes {
        let mut doc = Document::new();
        doc.settings.compat_mode = Some(mode);
        let mut grid = Table::new(1, 2, 400.0);
        grid.props.style = style.map(str::to_owned);
        grid.props.indent = indent;
        grid.props.cell_margins = Some([0.0, margin, 0.0, trailing]);
        for (position, cell) in grid.rows[0].cells.iter_mut().enumerate() {
            cell.props.margins = own.map(|edge| {
                let edge = if position == 0 { edge } else { 7.2 };
                [3.6, edge, 3.6, edge]
            });
            cell.blocks = vec![para_block(paragraph("Cargo", ParaProps::default(), false))];
        }
        doc.body = vec![Arc::new(Block::Grid(grid))];
        let result = lay(&doc);
        let start = result.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { para, l0, x, path, .. } if path == &Path(vec![0, 0, 0, 0]) => {
                    let row = &para.lines[*l0];
                    Some(x + row.cl_left(row.c0).unwrap_or_default())
                }
                _ => None,
            })
            .expect("first cell text");
        nearly(start - doc.last_section.margin_left, expected, (mode, indent, style, margin, own));
    }
}

#[test]
fn legacy_cell_spacing_exception_is_specific_to_its_modes_and_story_location() {
    setup();
    for (mode, enabled, flow, expected) in [
        (11, true, Flow::Cell, 12.0),
        (12, true, Flow::Cell, 12.0),
        (14, true, Flow::Cell, 12.0),
        (11, false, Flow::Cell, 0.0),
        (12, false, Flow::Cell, 0.0),
        (14, false, Flow::Cell, 0.0),
        (15, false, Flow::Cell, 0.0),
        (15, true, Flow::Cell, 0.0),
        (14, true, Flow::Body, 0.0),
        (15, true, Flow::Body, 0.0),
        (14, true, Flow::Header, 0.0),
        (15, true, Flow::Header, 0.0),
    ] {
        let mut doc = Document::new();
        doc.settings.compat_mode = Some(mode);
        doc.settings.allow_space_of_same_style_in_table = enabled;
        let lines = [("Train arrivals", 12.0), ("Train departures", 0.0)]
            .map(|(text, after)| para_block(paragraph(text, spacing(None, 0.0, after, Some(true)), true)));
        put(&mut doc, flow, lines.into(), true);
        nearly(single_gap(&doc, flow), expected, (mode, enabled, flow));
    }
}

fn end_of_cell(style: &str, context: bool, next: Option<&str>, after: Option<&str>, tail: &str, legacy: bool) -> f32 {
    let mut doc = sheet();
    Arc::make_mut(&mut doc.styles).upsert(Style {
        id: SECONDARY.into(),
        name: SECONDARY.into(),
        based_on: Some("Normal".into()),
        ..Default::default()
    });
    if legacy {
        doc.settings.compat_mode = Some(14);
        doc.settings.allow_space_of_same_style_in_table = true;
    }
    let mut grid = Table::new(1, if next.is_some() { 2 } else { 1 }, 468.0);
    grid.props.style = None;
    grid.props.cell_margins = Some([0.0; 4]);
    let line = |text, style, after, context| para_block(paragraph(text, spacing(style, 0.0, after, context), true));
    grid.rows[0].cells[0].blocks = vec![line("Station name", None, 0.0, None), line(tail, Some(style), 12.0, Some(context))];
    if let Some(neighbor) = next {
        grid.rows[0].cells[1].blocks = vec![line("Route", Some(neighbor), 0.0, None)];
    }
    doc.body = vec![Arc::new(Block::Grid(grid)), line("Next station", after, 0.0, None)];
    let view = lay(&doc);
    let baseline = |key: &[u32]| {
        view.pages[0]
            .items
            .iter()
            .find_map(|placed| match placed {
                Placed::Lines { para, path, y, l0, .. } if path.0 == key => Some(y + para.lines[*l0].baseline),
                _ => None,
            })
            .expect("measurable baseline")
    };
    baseline(&[1]) - baseline(&[0, 0, 0, 1])
}

#[test]
fn end_of_cell_spacing_uses_the_mark_style_instead_of_adjacent_cells_or_body_text() {
    setup();
    let kept = end_of_cell("Normal", false, None, None, "Platform", false);
    for (style, neighbor, following, tail, legacy, expected) in [
        (SECONDARY, None, None, "Platform", false, kept),
        ("Normal", None, None, "Platform", false, kept - 12.0),
        ("Unregistered", None, None, "Platform", false, kept - 12.0),
        ("Normal", Some(SECONDARY), None, "Platform", false, kept - 12.0),
        ("Normal", None, Some(SECONDARY), "Platform", false, kept - 12.0),
        (SECONDARY, Some("Normal"), Some("Normal"), "Platform", false, kept),
        ("Normal", None, None, "", false, kept - 12.0),
        ("Normal", None, None, "Platform", true, kept),
    ] {
        nearly(end_of_cell(style, true, neighbor, following, tail, legacy), expected, (style, neighbor, following, tail, legacy));
    }
}

#[test]
fn contextual_spacing_suppresses_each_side_according_to_its_flag_and_style() {
    setup();
    for flow in [Flow::Body, Flow::Header] {
        for (after, before, upper_flag, lower_flag, same_style, expected) in [
            (12.0, 8.0, true, false, true, 0.0),
            (10.0, 12.0, true, false, true, 2.0),
            (12.0, 8.0, false, true, true, 12.0),
            (12.0, 8.0, true, true, true, 0.0),
            (12.0, 0.0, true, true, false, 12.0),
            (12.0, 0.0, false, false, true, 12.0),
        ] {
            let mut doc = sheet();
            let lower = if same_style { PRIMARY } else { SECONDARY };
            let elements = [
                ("Platform one", spacing(Some(PRIMARY), 0.0, after, Some(upper_flag))),
                ("Platform two", spacing(Some(lower), before, 0.0, Some(lower_flag))),
            ]
            .map(|(text, props)| para_block(paragraph(text, props, true)));
            put(&mut doc, flow, elements.into(), false);
            nearly(single_gap(&doc, flow), expected, (flow, after, before, upper_flag, lower_flag, same_style));
        }
    }
}

fn finish(paragraph: &mut Paragraph) {
    paragraph.section = Some(Box::new(SectionProps::default()));
}

fn continuous(doc: &mut Document, elements: impl IntoIterator<Item = Paragraph>) -> DocLayout {
    doc.body = elements.into_iter().map(para_block).collect();
    doc.last_section.start = SectionStart::Continuous;
    lay(doc)
}

#[test]
fn continuous_break_spacing_compares_the_next_paragraph_with_the_closing_style() {
    setup();
    for split_at_mark in [false, true] {
        for (context, same, expected) in [(true, true, 0.0), (true, false, 12.0), (false, true, 12.0)] {
            let mut doc = sheet();
            let closing = if same { PRIMARY } else { SECONDARY };
            let mut elements = vec![paragraph("First stop", spacing(Some(PRIMARY), 0.0, 0.0, None), true)];
            if split_at_mark {
                elements.push(paragraph("", spacing(Some(PRIMARY), 0.0, 0.0, None), true));
            }
            let end = elements.last_mut().unwrap();
            end.props.style = Some(closing.into());
            finish(end);
            elements.push(paragraph("Next stop", spacing(Some(PRIMARY), 12.0, 0.0, Some(context)), true));
            continuous(&mut doc, elements);
            let baselines = first_baselines(&doc, Flow::Body);
            nearly(baselines.last().unwrap() - baselines.first().unwrap() - STEP, expected, (split_at_mark, context, same));
        }
    }
}

#[test]
fn closing_mark_spacing_is_applied_once_across_a_continuous_break() {
    setup();
    for (style, hidden, next_context, expected) in
        [(PRIMARY, false, true, 0.0), (PRIMARY, false, false, 12.0), (PRIMARY, true, true, 0.0), (SECONDARY, true, true, 0.0)]
    {
        let mut doc = sheet();
        let make = |text, style, context| paragraph(text, spacing(Some(style), 12.0, 10.0, Some(context)), false);
        let mut mark = make("", style, true);
        mark.mark.hidden = Some(hidden);
        finish(&mut mark);
        let result = continuous(&mut doc, [make("Dispatch", PRIMARY, true), mark, make("Arrival", PRIMARY, next_context)]);
        let top = |index| result.caret(&Pos::body(index, 0)).unwrap().top;
        nearly(top(2) - top(0) - STEP, expected, (style, hidden, next_context));
    }
}

fn auto_item(num: u32) -> ParaProps {
    ParaProps { numbering: Some(NumRef::new(num, 0)), space_before_auto: Some(true), space_after_auto: Some(true), ..Default::default() }
}

#[test]
fn right_after_an_empty_section_closer_list_spacing_uses_the_closing_item() {
    setup();
    let mut doc = sheet();
    let id = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
    let plain = ParaProps { space_before: Some(0.0), space_after: Some(0.0), ..Default::default() };
    let mut mark = paragraph("", auto_item(id), false);
    finish(&mut mark);
    let layout = continuous(
        &mut doc,
        [paragraph("Freight", plain.clone(), false), paragraph("Passenger", plain, false), mark, paragraph("Service", auto_item(id), false)],
    );
    let y = |index| layout.caret(&Pos::body(index, 0)).unwrap().top;
    nearly(y(3) - y(1), y(1) - y(0), "adjacent lines");
}

#[test]
fn paragraph_and_list_spacing_use_the_closing_mark_below_a_table() {
    setup();
    let measure = |mark: Option<&str>, numbered| {
        let mut doc = sheet();
        let id = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
        let make = |text, style| {
            let props = if numbered {
                auto_item(id)
            } else {
                ParaProps {
                    style: Some(style),
                    space_before: Some(12.0),
                    space_after: Some(0.0),
                    contextual_spacing: Some(true),
                    ..Default::default()
                }
            };
            paragraph(text, props, false)
        };
        let mut table = Table::new(1, 1, 468.0);
        table.rows[0].cells[0].blocks = vec![para_block(paragraph("Fleet", ParaProps::default(), false))];
        doc.body = vec![Arc::new(Block::Grid(table))];
        if let Some(style) = mark {
            let mut close = make("", String::from(style));
            finish(&mut close);
            doc.body.push(para_block(close));
        }
        doc.body.push(para_block(make("Platform", PRIMARY.into())));
        doc.last_section.start = SectionStart::Continuous;
        let placed = lay(&doc);
        placed.caret(&Pos::body(doc.body.len() - 1, 0)).unwrap().top
    };

    let regular = measure(None, false);
    assert!(measure(Some(PRIMARY), false) < regular - 11.99);
    nearly(measure(Some(SECONDARY), false), regular, "different style");
    assert!(measure(Some(PRIMARY), true) < measure(None, true) - 0.01);
}

#[test]
fn a_framed_closing_mark_of_another_style_preserves_the_space_before_next_text() {
    setup();
    let top_gap = |context| {
        let mut doc = sheet();
        let mut close = paragraph("", spacing(Some(SECONDARY), 0.0, 0.0, None), true);
        finish(&mut close);
        close.props.frame = Some(TextFrame {
            extent: From::from((Some(150.0), None, false)),
            horizontal: From::from((85.05, None, "text".into(), 0.)),
            vertical: From::from((0., None, "text".into(), 0.)),
            wrap: "auto".into(),
            ..Default::default()
        });
        let view = continuous(
            &mut doc,
            [
                paragraph("Loading area", spacing(Some(PRIMARY), 0.0, 0.0, None), true),
                close,
                paragraph("Receiving area", spacing(Some(PRIMARY), 12.0, 0.0, Some(context)), true),
            ],
        );
        let baseline = |index| {
            view.pages[0]
                .items
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { story: StoryRef::Body, path, para, y, l0, .. } if path == &Path::top(index) => Some(y + para.lines[*l0].baseline),
                    _ => None,
                })
                .unwrap()
        };
        baseline(2) - baseline(0) - STEP
    };
    let baseline = top_gap(false);
    nearly(top_gap(true), baseline, "contextual space before");
    assert!(baseline >= 11.99);
}

#[test]
fn paragraph_anchors_follow_suppressed_spacing_in_each_float_wrap_mode() {
    use skaf_docs_model::para::{Anchor, Float, Wrap};

    setup();
    for wrap in [Wrap::InFrontOfText, Wrap::BehindText, Wrap::Square] {
        let mut doc = sheet();
        let mut previous = paragraph("Morning train", spacing(Some(PRIMARY), 0.0, 10.0, Some(true)), true);
        finish(&mut previous);
        doc.body = [previous, paragraph("Evening train", spacing(Some(PRIMARY), 12.0, 10.0, Some(true)), true)].into_iter().map(para_block).collect();
        doc.last_section.start = SectionStart::Continuous;
        let anchor = Float { wrap, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Default::default() };
        doc.insert_object(&Pos::body(1, 0), picture(20., 20., anchor), &CharProps::default()).unwrap();
        let view = lay(&doc);
        let top = para_boxes(&view)[1].2;
        let anchored = view.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Shape { rect, .. } => Some(rect.y),
                _ => None,
            })
            .expect("anchored shape");
        nearly(top, 96.0, wrap);
        nearly(anchored, top, wrap);
    }
}

fn two_columns(separator: bool) -> SectionProps {
    let mut section = SectionProps { start: SectionStart::Continuous, ..Default::default() };
    section.columns.count = 2;
    section.columns.separator = separator;
    section
}

fn section_line(text: &str, after: f32, context: bool, closes: Option<SectionProps>) -> Paragraph {
    let mut result = paragraph(text, spacing(Some(PRIMARY), 0.0, after, Some(context)), true);
    result.props.widow_control = Some(false);
    result.section = closes.map(Box::new);
    result
}

fn fragments_at(layout: &DocLayout, path: usize) -> Vec<(f32, f32, usize)> {
    layout.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, path: key, x, y, l0, l1, .. } if key == &Path::top(path) => Some((*x, *y, l1 - l0)),
            _ => None,
        })
        .collect()
}

#[test]
fn continuous_sections_share_suppressed_start_spacing_with_columns_and_rules() {
    setup();
    for (middle, outside_after) in [(0, 12.0), (1, 12.0), (2, 24.0)] {
        let mut doc = sheet();
        let mut lines = vec![section_line("Gate", outside_after, true, Some(SectionProps::default()))];
        match middle {
            1 => {
                lines.extend(["Track", "Platform"].map(|text| section_line(text, 0.0, false, None)));
                lines.push(section_line("Stairs", 0.0, false, Some(two_columns(true))));
            }
            2 => lines.push(section_line("Track\nPlatform\nStairs\nExit", 0.0, false, Some(two_columns(true)))),
            _ => {}
        }
        lines.push(section_line("Road", 0.0, false, None));
        let result = continuous(&mut doc, lines);
        let boxes = para_boxes(&result);
        nearly(boxes[1].2, boxes[0].3, middle);
        if middle == 1 {
            let rules: Vec<_> = result.pages[0]
                .items
                .iter()
                .filter_map(|piece| match piece {
                    Placed::Rule { x0, x1, y0, y1, .. } if x0 == x1 => Some((*x0, *y0, *y1)),
                    _ => None,
                })
                .collect();
            let [(_, top, _)] = rules.as_slice() else { panic!("one separator, got {rules:?}") };
            nearly(*top, boxes[1].2, "separator shares the text origin");
        }
        if middle == 2 {
            let pieces = fragments_at(&result, 1);
            let [(left, y1, 2), (right, y2, 2)] = pieces.as_slice() else { panic!("each column has two lines: {pieces:?}") };
            assert!(right > &(left + 100.));
            nearly(*y1, boxes[0].3, "first column");
            nearly(*y2, *y1, "second column");
        }
    }

    for after in [10.0, 24.0] {
        let mut doc = sheet();
        let placed = continuous(
            &mut doc,
            [
                section_line("Cargo", 0.0, false, None),
                section_line("Port", 0.0, false, None),
                section_line("Destination", after, true, Some(two_columns(true))),
                section_line("Postscript", 0.0, true, None),
            ],
        );
        let boxes = para_boxes(&placed);
        let tallest = boxes[..3].iter().map(|entry| entry.3).fold(0.0, f32::max);
        assert!(boxes[2].3 + 0.01 < tallest, "second column is shorter: {boxes:?}");
        assert!(boxes[3].2 + 0.01 >= tallest, "next section below both columns: {boxes:?}");
    }
}

#[test]
fn contextual_spacing_does_not_follow_the_text_to_a_new_page() {
    setup();
    for anchored_frame in [false, true] {
        let mut doc = sheet();
        let ordinary = |text, closes: Option<SectionProps>| {
            let mut result = paragraph(text, spacing(Some(PRIMARY), 0.0, 10.0, Some(true)), false);
            result.section = closes.map(Box::new);
            result
        };
        let middle = SectionProps { start: SectionStart::Continuous, ..Default::default() };
        let mut pieces = vec![ordinary("Morning", Some(SectionProps::default())), ordinary("Afternoon", Some(middle))];
        if anchored_frame {
            let mut frame = ordinary("Sign", None);
            frame.props.frame = Some(TextFrame {
                extent: From::from((Some(100.0), None, false)),
                horizontal: From::from((80.0, None, "page".into(), 0.)),
                vertical: From::from((300.0, None, "page".into(), 0.)),
                wrap: "around".into(),
                ..Default::default()
            });
            pieces.push(frame);
        }
        pieces.push(ordinary("Evening", None));
        let last = pieces.len() - 1;
        doc.body = pieces.into_iter().map(para_block).collect();
        doc.last_section.start = SectionStart::NextPage;
        let laid = lay(&doc);
        let (page, _, top, _) = para_boxes(&laid)[last];
        assert_eq!(page, 1, "{anchored_frame}");
        nearly(top, laid.pages[1].body.y, anchored_frame);
    }
}

#[test]
fn section_end_endnotes_reserve_space_before_same_style_continuous_text() {
    use skaf_docs_model::{
        para::NoteKind,
        section::{NotePos, NoteProps},
    };

    setup();
    let mut doc = sheet();
    let lines = [section_line("Origin", 10.0, true, Some(SectionProps::default())), section_line("Arrival", 10.0, true, None)];
    doc.body = lines.into_iter().map(para_block).collect();
    doc.last_section.start = SectionStart::Continuous;
    doc.settings.endnote_pr = NoteProps { pos: Some(NotePos::SectEnd), ..Default::default() };
    let key = doc.add_part(PartKind::Endnote, vec![para_block(paragraph("Track changed.", ParaProps::default(), false))]);
    let note = InlineObject::NoteRef { kind: NoteKind::Endnote, id: key, custom: String::new() };
    doc.insert_object(&Pos::body(0, "Origin".len()), note, &Default::default()).unwrap();

    let layout = lay(&doc);
    let bottom = layout.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { story: StoryRef(Some(part)), .. } if *part == key => Some(item.vertical_span().1),
            _ => None,
        })
        .fold(f32::NEG_INFINITY, f32::max);
    let boxes = para_boxes(&layout);
    assert!(bottom > boxes[0].3);
    assert!(boxes[1].2 + 0.01 >= bottom);
}

#[test]
fn hidden_initial_mark_does_not_shorten_space_above_balanced_columns() {
    setup();
    let mut doc = sheet();
    let mut hidden = section_line("", 10.0, true, None);
    hidden.mark.hidden = Some(true);
    let mut two = section_line("Front\nRear\nUpper\nLower", 0.0, true, Some(two_columns(false)));
    two.props.style = Some(SECONDARY.into());
    let placed = continuous(
        &mut doc,
        [section_line("Cargo", 10.0, true, Some(SectionProps::default())), hidden, two, section_line("Delivery", 10.0, true, None)],
    );
    let pieces = fragments_at(&placed, 2);
    let [(x_first, y_first, _), (x_second, y_second, _)] = pieces.as_slice() else { panic!("two column fragments: {pieces:?}") };
    assert!(*x_second > x_first + 100.0);
    nearly(*y_second, *y_first, "column tops");
    nearly(*y_first - para_boxes(&placed)[0].3, 10.0, "space after before columns");
}

#[test]
fn contextual_spacing_across_complete_body_and_cell_runs_does_not_double_subtract() {
    setup();
    for flow in [Flow::Body, Flow::Cell] {
        for numbered in [false, true] {
            let mut doc = sheet();
            let num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
            let lines: &[&str] = if numbered { &["One", "Two", "Three"] } else { &["One", "Two", "Three", "Four"] };
            let blocks = lines
                .iter()
                .map(|text| {
                    let props = if numbered {
                        ParaProps { contextual_spacing: Some(true), line_spacing: Some(LineSpacing::fixed(STEP)), ..auto_item(num) }
                    } else {
                        spacing(Some(PRIMARY), 6.0, 6.0, Some(true))
                    };
                    para_block(paragraph(text, props, !numbered))
                })
                .collect();
            put(&mut doc, flow, blocks, false);
            let baselines = first_baselines(&doc, flow);
            assert_eq!(baselines.len(), lines.len());
            for pair in baselines.windows(2) {
                nearly(pair[1] - pair[0], STEP, (flow, numbered, &baselines));
            }
        }
    }
}

fn gap_at(path_prefix: usize, view: &DocLayout) -> Vec<f32> {
    let mut metrics: Vec<_> = view.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { path, y, para, .. } if path.0.len() == path_prefix => Some((*path.0.last().unwrap(), *y, para.height)),
            _ => None,
        })
        .collect();
    metrics.sort_unstable_by_key(|(index, _, _)| *index);
    metrics.windows(2).map(|pair| pair[1].1 - (pair[0].1 + pair[0].2)).collect()
}

fn paragraph_with_gap(before: f32, after: f32, contextual: bool) -> Paragraph {
    let mut para = Paragraph::with_text("Text", Default::default());
    para.props.space_before = Some(before);
    para.props.space_after = Some(after);
    para.props.contextual_spacing = Some(contextual);
    para
}

#[test]
fn adjacent_paragraphs_combine_their_gaps_according_to_context_and_document_settings() {
    crate::test_fonts();
    for (after, before, contextual, expected) in
        [(6.0, 6.0, false, 6.0), (6.0, 12.0, false, 12.0), (12.0, 6.0, false, 12.0), (0.0, 6.0, false, 6.0), (6.0, 12.0, true, 0.0)]
    {
        let mut doc = Document::new();
        doc.body = [(0.0, after), (before, 0.0)]
            .into_iter()
            .map(|(before, after)| skaf_docs_model::para_block(paragraph_with_gap(before, after, contextual)))
            .collect();
        let gaps = gap_at(1, &lay(&doc));
        assert_eq!(gaps.len(), 1);
        nearly(gaps[0], expected, "first gap");
    }
    for (sum, expected) in [(false, 12.0), (true, 24.0)] {
        let mut doc = Document::new();
        doc.settings.sum_paragraph_spacing = sum;
        doc.body = (0..2).map(|_| skaf_docs_model::para_block(paragraph_with_gap(12.0, 12.0, false))).collect();
        let mut table = Table::new(1, 1, 468.0);
        table.rows[0].cells[0].blocks = doc.body.clone();
        doc.insert_block(StoryRef::Body, &Path::top(2), Block::Grid(table)).unwrap();
        let view = lay(&doc);
        for length in [1, 4] {
            let gaps = gap_at(length, &view);
            assert_eq!(gaps.len(), 1);
            nearly(gaps[0], expected, "first gap");
        }
    }
    for (contextual, expected) in [(false, 6.0), (true, 0.0)] {
        let mut doc = Document::from_text("Start\nFinish");
        let mut table = Table::new(1, 1, 468.0);
        table.rows[0].cells[0].blocks = (0..3).map(|_| skaf_docs_model::para_block(paragraph_with_gap(6.0, 6.0, contextual))).collect();
        doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
        let gaps = gap_at(4, &lay(&doc));
        assert_eq!(gaps.len(), 2);
        for gap in gaps {
            nearly(gap, expected, contextual);
        }
    }
}
