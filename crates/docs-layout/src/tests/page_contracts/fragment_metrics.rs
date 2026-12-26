use super::*;
use skaf_docs_model::{
    para::{Float, PAGE_BREAK, Wrap},
    props::{HeightRule, LineSpacing, VAlign},
};

fn sized_line(text: &str, size: f32, pitch: LineSpacing) -> Paragraph {
    let mut p = Paragraph::with_text(text, CharProps { size: Some(size), ..Default::default() });
    p.props.line_spacing = Some(pitch);
    p.props.space_before = Some(0.);
    p.props.space_after = Some(0.);
    p
}

fn layout_table(table: Table) -> Document {
    let mut d = Document::new();
    d.body = vec![Arc::new(Block::Grid(table))];
    d
}

fn cell_rects(layout: &DocLayout) -> impl Iterator<Item = Rect> + '_ {
    layout.pages[0].items.iter().filter_map(|item| if let Placed::Cell { rect, .. } = item { Some(*rect) } else { None })
}

fn metric(actual: f32, desired: f32, tolerance: f32) {
    assert!((actual - desired).abs() < tolerance, "wanted {desired}, measured {actual}");
}

#[test]
fn next_page_section_spacing_uses_its_own_before_gap_with_the_configured_rule() {
    for sum in [false, true] {
        let mut doc = Document::from_text("End of ledger\nNew ledger");
        doc.settings.sum_paragraph_spacing = sum;
        for (row, before, after) in [(0, None, Some(11.)), (1, Some(28.), None)] {
            let p = doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap();
            p.props.space_before = before;
            p.props.space_after = after;
            if row == 0 {
                p.section = Some(Box::default());
            }
        }
        let plan = lay(&doc);
        let line = plan.pages[1]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, y, .. } if *path == Path::top(1) => Some(*y),
                _ => None,
            })
            .unwrap();
        metric(line - doc.last_section.margin_top, if sum { 28. } else { 17. }, 0.01);
    }
}

#[test]
fn an_explicit_horizontal_padding_does_not_override_inherited_vertical_padding() {
    crate::test_fonts();
    for (top, bottom) in [(3.25, 3.25), (5., 9.5)] {
        let mut table = Table::new(1, 1, 217.);
        table.props.style = None;
        table.props.cell_margins = Some([top, 4.25, bottom, 3.75]);
        let first = &mut table.rows[0].cells[0];
        first.props.margins = None;
        first.props.partial_margins = Some([None, Some(0.), None, None]);
        first.blocks = vec![skaf_docs_model::para_block(sized_line("Survey point", 10., LineSpacing::fixed(13.)))];
        let plan = lay(&layout_table(table));
        metric(cell_rects(&plan).next().unwrap().h, 13. + top + bottom, 0.01);
    }
}

#[test]
fn a_tall_equation_can_expand_flexible_pitch_but_preserves_the_fixed_baseline() {
    use skaf_docs_model::math::{Math, parse_linear};
    crate::test_fonts();
    for display in [false, true] {
        for mode in [LineSpacing::fixed(13.), LineSpacing::minimum(13.), LineSpacing::Multiple(1.)] {
            let measure = |equation| {
                let mut p = sized_line(if equation { "" } else { "P" }, 13., mode);
                let style = CharProps { font: Some(skaf_docs_model::styles::BODY_FONT.into()), size: Some(13.), ..Default::default() };
                if equation {
                    let linear = "p/(q/(r/s))";
                    p.push_object(
                        InlineObject::Equation { linear: linear.into(), display, math: Math { nodes: parse_linear(linear), ..Default::default() } },
                        &style,
                    );
                } else {
                    p.runs[0].props = style;
                }
                let mut d = Document::from_text("Following line");
                d.body.insert(0, skaf_docs_model::para_block(p));
                let plan = lay(&d);
                let baseline = plan.pages[0]
                    .items
                    .iter()
                    .find_map(|it| match it {
                        Placed::Lines { path, y, para, .. } if *path == Path::top(0) => Some(*y + para.lines[0].baseline),
                        _ => None,
                    })
                    .unwrap();
                (baseline, para_at(&plan, &[1])[0].1)
            };
            let plain = measure(false);
            let equation = measure(true);
            if matches!(mode, LineSpacing::Physical { exact: true, .. }) {
                metric(equation.0, plain.0, 0.01);
                metric(equation.1, plain.1, 0.01);
            } else {
                assert!(equation.1 > plain.1, "{display} {mode:?}");
            }
        }
    }
}

#[test]
fn off_line_objects_do_not_import_their_font_height_into_the_anchor_line() {
    crate::test_fonts();
    let following_line = |wrap, size| {
        let mut p = sized_line("Map legend", 8., LineSpacing::Multiple(1.));
        p.mark.size = Some(8.);
        p.insert_object(0, picture(2., 2., Float { wrap, ..Default::default() }), &CharProps { size: Some(size), ..Default::default() }).unwrap();
        let mut doc = Document::from_text("Entry");
        doc.body.insert(0, skaf_docs_model::para_block(p));
        let plan = lay(&doc);
        plan.caret(&Pos::body(1, 0)).unwrap().top - plan.caret(&Pos::body(0, 0)).unwrap().top
    };
    for wrap in [Wrap::Inline, Wrap::BehindText, Wrap::InFrontOfText] {
        let growth = following_line(wrap, 44.) - following_line(wrap, 8.);
        if wrap == Wrap::Inline {
            assert!(growth > 0.);
        } else {
            metric(growth, 0., 0.01);
        }
    }
}

#[test]
fn group_ink_preview_uses_the_members_transform_and_size() {
    use crate::display::Draw;
    use skaf_docs_model::{
        graphic::{Graphic, GraphicItem, GraphicKind},
        para::GroupChild,
    };
    crate::test_fonts();
    const PREVIEW: &str = "pen-preview";
    let (w, h) = (63., 29.);
    let ink = InlineObject::Graphic {
        w,
        h,
        alt: "Ink note".into(),
        float: Float::default(),
        graphic: Arc::new(Graphic {
            kind: GraphicKind::Ink,
            w,
            h,
            items: vec![GraphicItem::Image { rect: [0., 0., w, h], media: PREVIEW.into() }],
            ..Default::default()
        }),
    };
    let (dx, dy) = (23., 32.);
    let group = InlineObject::Group {
        w: 208.,
        h: 105.,
        ch_w: 208.,
        ch_h: 105.,
        children: vec![GroupChild { x: dx, y: dy, obj: ink }],
        float: Float::default(),
        canvas: None,
    };
    let mut doc = Document::from_text("Annotated spot");
    let pos = Pos::body(0, 0);
    doc.insert_object(&pos, group, &Default::default()).unwrap();
    let plan = lay(&doc);
    let frame = plan.object(&pos, 0).unwrap().rect;
    let painted = display::page_display(&doc, &plan.pages[0], &Default::default());
    let mut stack = vec![painted.as_slice()];
    let mut matching = Vec::new();
    while let Some(items) = stack.pop() {
        for item in items {
            match item {
                Draw::Image { rect, media, .. } if media == PREVIEW => matching.push(rect),
                Draw::Rotated { items, .. } | Draw::Clip { items, .. } => stack.push(items),
                Draw::Figure { draws, .. } => stack.push(draws),
                _ => {}
            }
        }
    }
    let [preview] = matching.as_slice() else { panic!("expected one ink preview") };
    for (actual, expected) in [(preview.x, frame.x + dx), (preview.y, frame.y + dy), (preview.w, w), (preview.h, h)] {
        metric(actual, expected, 0.01);
    }
}

#[test]
fn a_typing_range_filters_only_spelling_issues_in_the_affected_paragraph() {
    crate::test_fonts();
    let source = "spelng wrod";
    let doc = Document::from_text(&format!("{source}\nA readable caption"));
    let revised = doc.para(StoryRef::Body, &Path::top(0)).unwrap().rev;
    let opts = LayoutOptions { proofing: true, ..Default::default() };
    let mut cache = LayoutCache::new();
    let warnings = |plan: &DocLayout, grammar| {
        let mut words = Vec::new();
        for item in &plan.pages[0].items {
            if let Placed::Lines { para, path, .. } = item
                && *path == Path::top(0)
            {
                words.extend(para.issues.iter().filter(|issue| issue.2 == grammar).map(|&(a, b, _)| &source[a..b]));
            }
        }
        words
    };
    let annotated = layout(&doc, &mut cache, &opts);
    let all = warnings(&annotated, false);
    let grammar = warnings(&annotated, true);
    assert_eq!(all, ["spelng", "wrod"]);
    let misses = cache.misses;
    for (rev, start, expected) in [(revised, 7, &all[..1]), (revised, 9, &all[..1]), (revised.wrapping_add(1), 7, &all[..])] {
        let mode = LayoutOptions { typing_word: Some(TypingWord::new(rev, start..source.len())), ..opts.clone() };
        let plan = layout(&doc, &mut cache, &mode);
        assert_eq!(warnings(&plan, false), expected);
        assert_eq!(warnings(&plan, true), grammar);
        if start == 7 && rev == revised {
            assert_eq!(cache.misses, misses + 1);
        }
    }
    let unchanged = cache.misses;
    assert_eq!(warnings(&layout(&doc, &mut cache, &opts), false), all);
    assert_eq!(cache.misses, unchanged);
}

fn fragment(text: &str) -> Document {
    let mut doc = Document::new();
    doc.last_section.page_w = 366.;
    let available = doc.last_section.page_w - doc.last_section.margin_left - doc.last_section.margin_right;
    let mut p = sized_line(text, 11., LineSpacing::fixed(14.));
    p.props.space_before = Some(2.);
    p.props.space_after = Some(4.);
    let prefix_bytes: usize = text.chars().take_while(|&ch| ch == PAGE_BREAK || ch == '\n').map(char::len_utf8).sum();
    p.format(0, prefix_bytes, &|style| style.size = Some(3.)).unwrap();
    let mut table = Table::new(1, 1, available);
    table.props.cell_margins = Some([0.; 4]);
    table.rows[0].props.height = Some(22.);
    table.rows[0].props.height_rule = HeightRule::AtLeast;
    table.rows[0].cells[0].props.valign = Some(VAlign::Center);
    table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(p)];
    doc.body = vec![Arc::new(Block::Grid(table))];
    doc
}

fn first_paragraph(plan: &DocLayout) -> &ParaLayout {
    plan.pages[0].items.iter().find_map(|item| if let Placed::Lines { para, .. } = item { Some(para.as_ref()) } else { None }).unwrap()
}

#[test]
fn a_cell_page_break_is_a_marker_that_keeps_original_unicode_offsets() {
    crate::test_fonts();
    let reference = lay(&fragment("Column"));
    let height = cell_rects(&reference).next().unwrap().h;
    for raw in ["\x0cColumn", "\x0c\x0c\x0cColumn", "Col\x0cumn", "Column\x0c\x0c\x0c", "ü\x0c文"] {
        let plan = lay(&fragment(raw));
        let p = first_paragraph(&plan);
        assert_eq!(cell_rects(&plan).next().unwrap().h, height);
        assert_eq!(p.lines.len(), 1);
        let mut letters = Vec::new();
        for cluster in &p.clusters {
            let contents = &raw[cluster.start..cluster.end];
            if contents == "\x0c" {
                assert_eq!(cluster.kind, para::ClKind::Marker);
            }
            assert_ne!(cluster.kind, para::ClKind::PageBreak);
            if cluster.kind == para::ClKind::Text {
                letters.push(cluster.start);
            }
        }
        let offsets: Vec<_> = raw.char_indices().filter(|&(_, ch)| ch != PAGE_BREAK).map(|(byte, _)| byte).collect();
        assert_eq!(letters, offsets);
    }
    assert!(cell_rects(&lay(&fragment("\n\n\nColumn"))).next().unwrap().h > height);
    assert!(first_paragraph(&lay(&fragment("\x0c"))).clusters.iter().all(|part| part.kind == para::ClKind::Marker));
}

#[test]
fn bookmarks_and_shared_paragraphs_keep_cell_and_body_breaks_distinct() {
    crate::test_fonts();
    for offset in [0, 1, 3] {
        let mut doc = fragment("\x0c\x0c\x0cListed");
        let location = Pos::new(StoryRef::Body, Path(vec![0, 0, 0, 0]), offset);
        doc.insert_object(&location, InlineObject::BookmarkStart { name: "survey".into() }, &Default::default()).unwrap();
        let expected = doc.para(location.story, &location.path).unwrap().clone();
        let plan = lay(&doc);
        let p = first_paragraph(&plan);
        assert_eq!(p.lines.len(), 1);
        assert!(p.clusters.iter().all(|part| part.kind != para::ClKind::PageBreak));
        assert_eq!(p.clusters.iter().find(|cl| cl.kind == para::ClKind::Text).unwrap().start, 6);
        assert_eq!(doc.para(location.story, &location.path), Some(&expected));
    }

    let mut doc = fragment("\x0cAppendix");
    let Block::Grid(inside) = &*doc.body[0] else { unreachable!() };
    doc.body.push(inside.rows[0].cells[0].blocks[0].clone());
    assert_eq!(lay(&doc).pages.len(), 2);
}

#[test]
fn fixed_grids_preserve_subpoint_gaps_and_only_normalize_usable_widths() {
    crate::test_fonts();
    const WIDTH: f32 = 319.;
    for gap in [0.07, 0.37, 1.0, 3.4] {
        let mut table = Table::new(1, 3, WIDTH);
        table.props.fixed = true;
        table.props.width = Some(WIDTH);
        table.grid = vec![111., WIDTH - 111. - gap, gap];
        let row = &mut table.rows[0];
        row.props.grid_after = 1;
        row.props.w_after = Some(gap);
        row.cells.truncate(1);
        row.cells[0].props.span = 2;
        row.cells[0].props.width = Some(WIDTH - gap);
        let plan = lay(&layout_table(table));
        metric(cell_rects(&plan).next().unwrap().w, WIDTH - gap, 0.001);
    }
    let widths = |units: [f32; 2]| {
        let mut table = Table::new(1, 2, WIDTH);
        table.props.fixed = true;
        table.props.width = Some(WIDTH);
        table.grid = units.to_vec();
        table.rows[0].cells.iter_mut().for_each(|cell| cell.props.width = None);
        cell_rects(&lay(&layout_table(table))).map(|rect| rect.w).collect::<Vec<_>>()
    };
    for unusable in [0., -0.7, f32::NAN, f32::INFINITY] {
        assert_eq!(widths([unusable; 2]), [WIDTH / 2.; 2]);
    }
    for small in [0.07, 0.19, 0.49, f32::MIN_POSITIVE, f32::from_bits(1)] {
        for ratio in [1., 3.] {
            let pixels = widths([small, small * ratio]);
            let left = WIDTH / (1. + ratio);
            assert_eq!(pixels.len(), 2);
            for (actual, expected) in pixels.into_iter().zip([left, WIDTH - left]) {
                metric(actual, expected, 0.001);
            }
        }
    }
}
