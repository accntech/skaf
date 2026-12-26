use super::*;
use skaf_docs_model::{
    para::LINE_BREAK,
    props::{HeightRule, LineSpacing, TextFrame, VAlign},
};

fn para(text: &str, before: f32, after: f32) -> Paragraph {
    let mut p = Paragraph::with_text(text, Default::default());
    p.props.space_before = Some(before);
    p.props.space_after = Some(after);
    p
}

fn compact(text: &str, line: f32, widow: bool) -> Arc<Block> {
    let mut p = para(text, 0., 0.);
    p.props.line_spacing = Some(LineSpacing::fixed(line));
    p.props.widow_control = Some(widow);
    skaf_docs_model::para_block(p)
}

fn positioned(table: Table) -> Document {
    let mut doc = Document::from_text("Supporting notes");
    doc.body.push(Arc::new(Block::Grid(table)));
    doc
}

fn cell_path(table: u32, row: u32, col: u32, block: u32) -> Path {
    Path(vec![table, row, col, block])
}

fn row_top(layout: &DocLayout, row: u32) -> f32 {
    layout.caret(&Pos::new(StoryRef::Body, cell_path(1, row, 0, 0), 0)).unwrap().top
}

fn near(actual: f32, want: f32, tolerance: f32) {
    assert!((actual - want).abs() < tolerance, "expected {want}, got {actual}");
}

#[test]
fn rows_only_drop_the_space_for_hidden_empty_cell_endings() {
    crate::test_fonts();
    let sample = |hide: (bool, bool), text| {
        let mut t = Table::new(3, 2, 320.);
        for (r, row) in t.rows.iter_mut().enumerate() {
            for (col, cell) in row.cells.iter_mut().enumerate() {
                if r == 1 {
                    cell.props.hide_mark = [hide.0, hide.1][col];
                    cell.blocks = if text { vec![skaf_docs_model::para_block(para("North", 0., 0.))] } else { Vec::new() };
                    cell.blocks.push(skaf_docs_model::para_block(para("", 11., 0.)));
                } else {
                    cell.blocks = vec![skaf_docs_model::para_block(para("Reference", 0., 0.))];
                }
            }
        }
        let plan = lay(&positioned(t.clone()));
        let across = row_top(&plan, 2) - row_top(&plan, 0);
        t.rows.remove(1);
        let reference = lay(&positioned(t));
        let baseline = row_top(&reference, 1) - row_top(&reference, 0);
        (across - baseline, baseline)
    };
    let (shown, baseline) = sample((false, false), false);
    assert!(shown > 5.);
    assert!(sample((false, false), true).0 > baseline);
    near(sample((true, false), false).0, shown, 0.011);
    assert!(sample((true, true), false).0 < 1.5);
    near(sample((true, true), true).0, baseline, 0.5);
}

fn ending_height(hide: bool, breaks: usize, after: f32, extra: bool) -> f32 {
    let mut table = Table::new(2, 1, 317.);
    let mut text = String::from("Legend");
    text.extend(std::iter::repeat_n(LINE_BREAK, breaks));
    let slot = &mut table.rows[0].cells[0];
    slot.props.hide_mark = hide;
    slot.blocks = vec![skaf_docs_model::para_block(para(&text, 0., after))];
    if extra {
        slot.blocks.push(skaf_docs_model::para_block(para("Additional description", 0., 0.)));
    }
    table.rows[1].cells[0].blocks = vec![skaf_docs_model::para_block(para("Following row", 0., 0.))];
    let plan = lay(&positioned(table));
    row_top(&plan, 1) - row_top(&plan, 0)
}

#[test]
fn closing_line_breaks_hide_the_terminal_blank_line_only() {
    crate::test_fonts();
    let single = ending_height(false, 0, 0., false);
    near(ending_height(true, 1, 15., false), single, 0.5);
    near(ending_height(true, 2, 15., false), 2. * single, 1.);
    assert!(ending_height(false, 1, 15., false) > 2. * single + 14.);
    assert!(ending_height(true, 1, 0., true) > 2.5 * single);
}

fn split_doc(text: &str, with_center: bool) -> DocLayout {
    const VISIBLE: usize = 21;
    let mut doc = Document::new();
    let s = &mut doc.last_section;
    s.page_w = 420.;
    s.page_h = 2. * 35. + VISIBLE as f32 * 13. + 7. + 5.;
    s.margin_top = 35.;
    s.margin_bottom = 35.;
    s.margin_left = 35.;
    s.margin_right = 35.;
    let mut table = Table::new(1, if with_center { 3 } else { 2 }, 350.);
    table.props.style = None;
    table.props.cell_margins = Some([0.; 4]);
    let cells = &mut table.rows[0].cells;
    cells[1].props.hide_mark = true;
    cells[1].blocks = vec![compact(text, 13., !with_center)];
    if with_center {
        cells[0].props.valign = Some(VAlign::Center);
        cells[0].blocks = vec![compact("Caption", 13., false)];
    }
    let growing = if with_center { 2 } else { 0 };
    cells[growing].blocks = (0..30).map(|row| compact(&format!("Entry {row}"), if with_center { 25. } else { 13. }, false)).collect();
    doc.body = vec![compact("Opening line", 7., false), Arc::new(Block::Grid(table))];
    lay(&doc)
}

#[test]
fn hidden_closing_marks_do_not_change_widow_or_vertical_alignment_at_a_split() {
    crate::test_fonts();
    let text = (0..21).map(|index| format!("Parcel {index}")).collect::<Vec<_>>().join(&LINE_BREAK.to_string());
    let trailing = format!("{text}{LINE_BREAK}");
    let with_widow = split_doc(&trailing, false);
    assert!(with_widow.pages.len() > 1);
    let row = with_widow.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { path, l1, para, .. } if *path == cell_path(1, 0, 1, 0) => Some((*l1, para.lines.len())),
            _ => None,
        })
        .unwrap();
    assert_eq!(row.1, 22);
    assert!(row.0 >= 21);
    let centered = |line: &str| {
        split_doc(line, true).pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, y, .. } if *path == cell_path(1, 0, 0, 0) => Some(*y),
                _ => None,
            })
            .unwrap()
    };
    near(centered(&text), centered(&trailing), 0.011);
}

#[test]
fn turned_cells_apply_the_same_hidden_mark_rule_when_aligned_across_the_row() {
    crate::test_fonts();
    let displacement = |direction, align, hide, text: &str, spacing, empty_tail| {
        let mut table = Table::new(1, 1, 132.);
        table.props.style = None;
        table.props.cell_margins = Some([0.; 4]);
        table.rows[0].props.height = Some(84.);
        table.rows[0].props.height_rule = HeightRule::Exact;
        let cell = &mut table.rows[0].cells[0];
        cell.props.text_direction = direction;
        cell.props.valign = Some(align);
        cell.props.hide_mark = hide;
        cell.blocks = vec![skaf_docs_model::para_block(para(text, 0., spacing))];
        if empty_tail {
            cell.blocks.push(skaf_docs_model::para_block(para("", 0., 0.)));
        }
        lay(&positioned(table)).pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, x, .. } if *path == cell_path(1, 0, 0, 0) => Some(*x),
                _ => None,
            })
            .unwrap()
    };
    for direction in [TextDirection::Up, TextDirection::Down] {
        for align in [VAlign::Center, VAlign::Bottom] {
            let base = displacement(direction, align, false, "Slope", 0., false);
            near(displacement(direction, align, true, &format!("Slope{LINE_BREAK}"), 15., false), base, 0.011);
            near(displacement(direction, align, true, "Slope", 0., true), base, 0.011);
            assert!((displacement(direction, align, false, &format!("Slope{LINE_BREAK}"), 15., false) - base).abs() > 10.);
        }
    }

    let end_of_rotated_row = |hide| {
        let mut table = Table::new(2, 1, 31.);
        table.props.style = None;
        table.props.cell_margins = Some([0.; 4]);
        table.rows[0].props.height = Some(42.);
        table.rows[0].props.height_rule = HeightRule::AtLeast;
        let slot = &mut table.rows[0].cells[0];
        slot.props.text_direction = TextDirection::Up;
        slot.props.hide_mark = hide;
        slot.blocks = vec![compact(&format!("North shore{LINE_BREAK}"), 12., false)];
        table.rows[1].cells[0].blocks = vec![compact("Other row", 12., false)];
        let mut doc = Document::new();
        doc.last_section.margin_top = 0.;
        doc.body = vec![Arc::new(Block::Grid(table))];
        lay(&doc).caret(&Pos::new(StoryRef::Body, cell_path(0, 1, 0, 0), 0)).unwrap().top
    };
    near(end_of_rotated_row(true), 42., 0.5);
    assert!(end_of_rotated_row(false) > 47.);
}

#[test]
fn text_frames_in_table_cells_follow_their_cell_anchor_and_not_the_page() {
    crate::test_fonts();
    for cell_relative in [true, false] {
        let mut table = Table::new(1, 1, 313.);
        let mut caption = para("9", 0., 0.);
        let mode = if cell_relative { "text" } else { "page" };
        caption.props.frame = Some(TextFrame {
            horizontal: From::from((0., cell_relative.then(|| "right".into()), mode.into(), 0.)),
            vertical: From::from((if cell_relative { 0. } else { 781. }, None, mode.into(), 0.)),
            wrap: "around".into(),
            ..Default::default()
        });
        table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(caption), skaf_docs_model::para_block(para("Value at cell left", 0., 0.))];
        let plan = lay(&positioned(table));
        let caret = |block| plan.caret(&Pos::new(StoryRef::Body, cell_path(1, 0, 0, block), 0)).unwrap();
        let (frame, following) = (caret(0), caret(1));
        if cell_relative {
            near(frame.top, following.top, 0.5);
            assert!(frame.x > following.x + 200.);
        } else {
            assert!(following.top > frame.top + 5.);
            assert_eq!(plan.pages.len(), 1);
        }
    }
}

#[test]
fn framing_information_does_not_remove_text_from_a_text_box_flow() {
    crate::test_fonts();
    let mut doc = Document::from_text("Author");
    let id = text_box(&mut doc, 0, "", 169., 129., Default::default());
    doc.parts.get_mut(&id).unwrap().blocks = ["Reporter", "Reviewer", "Approver"]
        .into_iter()
        .enumerate()
        .map(|(row, role)| {
            let mut entry = para(role, 0., 0.);
            entry.props.frame = (row < 2).then(|| TextFrame {
                horizontal: From::from((29., None, "page".into(), 0.)),
                vertical: From::from((8., None, "text".into(), 0.)),
                wrap: "notBeside".into(),
                ..Default::default()
            });
            skaf_docs_model::para_block(entry)
        })
        .collect();
    let layout = lay(&doc);
    let reads = (0..3).map(|row| layout.caret(&Pos::new(StoryRef::part(id), Path::top(row), 0)).unwrap().top).collect::<Vec<_>>();
    assert!(reads.windows(2).all(|pair| pair[1] > pair[0] + 5.));
}
