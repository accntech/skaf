use super::*;
use skaf_docs_model::{
    para::{COLUMN_BREAK, PAGE_BREAK},
    props::{LineSpacing, NumRef},
    styles::{Style, StyleKind},
};

const PREAMBLE: usize = 30;
const PITCH: f32 = 13.;

fn text_block(text: &str, mut props: ParaProps) -> Arc<Block> {
    props.space_before = Some(0.);
    props.space_after = Some(0.);
    props.line_spacing = Some(LineSpacing::fixed(PITCH));
    let mut p = Paragraph::with_text(text, Default::default());
    p.props = props;
    skaf_docs_model::para_block(p)
}

fn section(filled_lines: usize, tail: impl IntoIterator<Item = Arc<Block>>) -> Document {
    let mut doc = Document::new();
    let extent = (PREAMBLE + filled_lines) as f32 * PITCH;
    doc.last_section.page_h = extent + doc.last_section.margin_top + doc.last_section.margin_bottom + 0.005;
    doc.body = (0..PREAMBLE).map(|i| text_block(&format!("Schedule row {i}"), Default::default())).chain(tail).collect();
    doc
}

fn page_of(plan: &DocLayout, block: usize, offset: usize) -> usize {
    plan.caret(&Pos::body(PREAMBLE + block, offset)).unwrap().page
}

fn consecutive_pages(plan: &DocLayout, block: usize, text: &str, lines: usize) -> Vec<usize> {
    std::iter::once(0).chain(text.match_indices('\n').map(|(index, _)| index + 1)).take(lines).map(|off| page_of(plan, block, off)).collect()
}

#[test]
fn numbered_styles_resolve_indent_on_the_most_derived_numbered_style() {
    crate::test_fonts();
    let mut doc = Document::from_text("Measurement");
    let number = Arc::make_mut(&mut doc.numbering).add_list(skaf_docs_model::ListKind::Numbered);
    let numbers = Some(NumRef::new(number, 0));
    let indent = Some(58.5);
    let styles = [
        ("SurveyBoth", None, indent, numbers),
        ("SurveyNumber", None, None, numbers),
        ("SurveyIndented", Some("SurveyNumber"), indent, None),
        ("SurveyIndentBase", None, indent, None),
        ("SurveyListAfter", Some("SurveyIndentBase"), None, numbers),
    ];
    let sheet = Arc::make_mut(&mut doc.styles);
    for (id, parent, indent_left, numbering) in styles {
        sheet.upsert(Style {
            id: id.into(),
            name: id.into(),
            based_on: parent.map(str::to_owned),
            kind: StyleKind::Paragraph,
            para: ParaProps { indent_left, numbering, ..Default::default() },
            ..Default::default()
        });
    }
    let disabled = Some(NumRef::new(0, 0));
    for (style, numbering, direct, wanted) in [
        ("SurveyBoth", None, None, 58.5),
        ("SurveyIndented", None, None, 58.5),
        ("SurveyListAfter", None, None, 36.),
        ("SurveyBoth", numbers, None, 36.),
        ("SurveyBoth", disabled, None, 0.),
        ("SurveyIndentBase", disabled, None, 0.),
        ("SurveyBoth", disabled, Some(12.), 12.),
    ] {
        let p = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        p.props = ParaProps { style: Some(style.into()), numbering, indent_left: direct, ..Default::default() };
        let result = lay(&doc).caret(&Pos::body(0, 0)).unwrap().x;
        assert!((result - doc.last_section.margin_left - wanted).abs() < 0.5, "{style} {numbering:?} {direct:?}: {result}");
    }
}

#[test]
fn the_end_of_a_page_keeps_a_whole_candidate_with_its_successor() {
    crate::test_fonts();
    const TEXT: &str = "Amber\nBirch\nCedar\nElm\nFir";
    let pages = |room, keep, whole, chain| {
        let kept = ParaProps { keep_next: Some(keep), keep_lines: Some(whole), widow_control: Some(false), ..Default::default() };
        let successor = ParaProps { keep_next: Some(chain), ..Default::default() };
        let doc = section(room, [text_block(TEXT, kept), text_block("Groves", successor), text_block("Survey notes", Default::default())]);
        let plan = lay(&doc);
        consecutive_pages(&plan, 0, TEXT, 5).into_iter().chain([page_of(&plan, 1, 0)]).collect::<Vec<_>>()
    };
    assert_eq!(pages(5, false, false, false), [0, 0, 0, 0, 0, 1]);
    assert_eq!(pages(5, true, false, false), [1, 1, 1, 1, 1, 1]);
    let normal = pages(4, false, false, false);
    assert_eq!((normal[0], normal[4]), (0, 1));
    assert_eq!(pages(4, true, false, false), normal);
    assert_eq!(pages(4, true, true, false), [1, 1, 1, 1, 1, 1]);
    assert_eq!(pages(6, true, false, true), [1, 1, 1, 1, 1, 1]);
}

#[test]
fn a_break_stops_the_keep_chain_even_when_the_break_marker_or_a_border_is_near_the_edge() {
    crate::test_fonts();
    for hard in [PAGE_BREAK, COLUMN_BREAK] {
        for preceding_kept in [false, true] {
            for room in 0..18 {
                let positions = |keep| {
                    let line = hard.to_string();
                    let doc = section(
                        room,
                        [
                            text_block("Heading", ParaProps { keep_next: Some(preceding_kept), ..Default::default() }),
                            text_block(&line, ParaProps { keep_next: Some(keep), ..Default::default() }),
                            text_block("Appendix", Default::default()),
                        ],
                    );
                    let plan = lay(&doc);
                    [page_of(&plan, 0, 0), page_of(&plan, 1, 0), page_of(&plan, 1, line.len()), page_of(&plan, 2, 0)]
                };
                assert_eq!(positions(true), positions(false), "{hard:?} {room} {preceding_kept}");
            }
        }
        for room in 0..18 {
            let props = ParaProps {
                keep_next: Some(true),
                keep_lines: Some(true),
                borders: Some(Borders { outer: [None, None, Some(Border::single(3.5).with_spacing(11.)), None], ..Default::default() }),
                ..Default::default()
            };
            let doc = section(
                room,
                [
                    text_block("Map inset", ParaProps { keep_next: Some(true), ..Default::default() }),
                    text_block(&format!("Document{hard}tail"), props),
                    text_block("Another topic", Default::default()),
                ],
            );
            let plan = lay(&doc);
            assert_eq!(page_of(&plan, 0, 0), page_of(&plan, 1, 0), "{hard:?} {room}");
        }
    }
}

#[test]
fn a_heading_or_chain_follows_content_that_cannot_start_in_the_remaining_space() {
    crate::test_fonts();
    let check = |room, headings: usize, body_lines, widow, whole| {
        let body = if body_lines == 3 { "Ledge\nGround\nCreek" } else { "Ledge\nGround\nCreek\nBanks\nSoil" };
        let headers = (0..headings).map(|n| {
            text_block(&format!("Kept heading {n}"), ParaProps { keep_next: Some(true), keep_lines: Some(body_lines == 3), ..Default::default() })
        });
        let doc =
            section(room, headers.chain([text_block(body, ParaProps { widow_control: Some(widow), keep_lines: Some(whole), ..Default::default() })]));
        let plan = lay(&doc);
        (0..headings).map(|block| page_of(&plan, block, 0)).chain(consecutive_pages(&plan, headings, body, body_lines)).collect::<Vec<_>>()
    };
    assert_eq!(check(2, 1, 5, false, false), [0, 0, 1, 1, 1, 1]);
    assert_eq!(check(2, 1, 5, true, false), [1, 1, 1, 1, 1, 1]);
    for widow in [false, true] {
        assert_eq!(check(3, 1, 5, widow, false), [0, 0, 0, 1, 1, 1]);
    }
    assert_eq!(check(3, 1, 3, false, false), [0, 0, 0, 1]);
    assert_eq!(check(3, 1, 3, true, false), [1, 1, 1, 1]);
    assert_eq!(check(4, 1, 3, true, false), [0, 0, 0, 0]);
    assert_eq!(check(3, 2, 5, false, false), [0, 0, 0, 1, 1, 1, 1]);
    assert_eq!(check(3, 2, 5, true, false), [1, 1, 1, 1, 1, 1, 1]);
    assert_eq!(check(2, 1, 3, false, false), [0, 0, 1, 1]);
    assert_eq!(check(2, 1, 3, false, true), [1, 1, 1, 1]);
}
