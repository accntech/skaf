use super::*;
use skaf_docs_model::{
    CharProps, Paragraph,
    para::{LINE_BREAK, OBJ, PTabAlign, PTabBase},
    para_block,
    props::{TabAlign, TabLeader, TabStop},
};

fn layout_for(doc: &Document) -> DocLayout {
    crate::test_fonts();
    lay(doc)
}

fn change(doc: &mut Document, at: usize, properties: impl Fn(&mut ParaProps)) {
    doc.format_paragraphs(&Pos::body(at, 0), &Pos::body(at, 0), &properties).unwrap();
}

fn stop(advance: f32, alignment: TabAlign, leader: TabLeader) -> TabStop {
    TabStop { pos: advance, appearance: From::from((alignment, leader)) }
}

fn cursor(layout: &DocLayout, offset: usize) -> crate::hit::Caret {
    layout.caret(&Pos::body(0, offset)).expect("body caret")
}

fn paragraph_geometry(layout: &DocLayout) -> &ParaLayout {
    layout.pages[0]
        .items
        .iter()
        .find_map(|piece| match piece {
            Placed::Lines { para, .. } => Some(para.as_ref()),
            _ => None,
        })
        .expect("laid-out paragraph")
}

fn near(measured: f32, expected: f32, error: f32, variant: impl std::fmt::Debug) {
    assert!((measured - expected).abs() < error, "{variant:?}: {measured}, expected {expected}");
}

#[test]
fn caret_alignment_includes_text_lines_and_empty_lines_after_breaks() {
    let word = "Cat";
    let mut doc = Document::from_text(&[word; 3].join("\n"));
    for (index, alignment) in [(1, Align::Center), (2, Align::Right)] {
        change(&mut doc, index, |props| props.align = Some(alignment));
    }
    let view = layout_for(&doc);
    let hit = |block, offset| view.caret(&Pos::body(block, offset)).unwrap().x;
    near(hit(0, 0), 72., 0.5, "left alignment");
    assert!((250.0..320.0).contains(&hit(1, 0)));
    near(hit(2, word.len()), 540., 1., "right alignment");

    let ending = format!("Station code{LINE_BREAK}");
    for rtl in [false, true] {
        for (alignment, base) in [(Align::Left, 72.0), (Align::Center, 306.0), (Align::Right, 540.0), (Align::Justify, 72.0)] {
            let mut broken = Document::new();
            broken.body = vec![para_block(Paragraph::with_text(&ending, CharProps::default()))];
            change(&mut broken, 0, |props| {
                props.align = Some(alignment);
                props.bidi = Some(rtl);
            });
            let expected = if rtl { 612.0 - base } else { base };
            near(cursor(&layout_for(&broken), ending.len()).x, expected, 1.0, (alignment, rtl));
        }
    }

    let mut empty = Document::from_text("");
    change(&mut empty, 0, |props| props.align = Some(Align::Center));
    near(cursor(&layout_for(&empty), 0).x, 306., 1., "empty centered paragraph");
}

#[test]
fn ordinary_tabs_obey_default_stop_arithmetic_on_both_sides_of_the_margin() {
    for (indent, prefix, expected) in [
        (None, "c\t", 36.0),
        (Some(-60.0), "c\t\t", -36.0),
        (Some(-72.0), "\t", -72.0),
        (Some(-60.0), "\t", -36.0),
        (Some(-60.0), "\t \t", 0.0),
        (Some(0.0), "c\t\t", 72.0),
    ] {
        let mut doc = Document::from_text(&format!("{prefix}O"));
        change(&mut doc, 0, |props| props.indent_left = indent);
        let x = cursor(&layout_for(&doc), prefix.len()).x;
        near(x - doc.last_section.margin_left, expected, 0.5, (indent, prefix));
    }
}

#[test]
fn ordinary_tab_groups_move_by_the_same_slack_when_the_line_is_aligned() {
    let mut basic = Document::from_text("Cargo\tManifest");
    change(&mut basic, 0, |props| props.tabs = Some(vec![stop(400., TabAlign::Right, TabLeader::None)]));
    near(cursor(&layout_for(&basic), "Cargo\tManifest".len()).x, 472., 1., "end at right tab");

    for stops in [
        vec![stop(180., TabAlign::Left, TabLeader::None)],
        vec![stop(234., TabAlign::Center, TabLeader::None)],
        vec![stop(234., TabAlign::Center, TabLeader::None), stop(364.5, TabAlign::Right, TabLeader::None)],
        vec![stop(234., TabAlign::Center, TabLeader::None), stop(468., TabAlign::Right, TabLeader::None)],
    ] {
        let source = if stops.len() == 1 { "Route\tManifest" } else { "Route\tManifest\tTime" };
        let mut doc = Document::from_text(source);
        change(&mut doc, 0, |props| props.tabs = Some(stops.clone()));
        let left = layout_for(&doc);
        let remainder = left.pages[0].body.right() - cursor(&left, source.len()).x;
        for (alignment, shift) in [(Align::Center, remainder * 0.5), (Align::Right, remainder)] {
            change(&mut doc, 0, |props| props.align = Some(alignment));
            let aligned = layout_for(&doc);
            for offset in [0, "Route\t".len(), source.len()] {
                near(cursor(&aligned, offset).x - cursor(&left, offset).x, shift, 0.1, (alignment, &stops, offset));
            }
        }
    }
}

fn positioned(before: &str, after: &str, (left, right): (f32, f32), align: PTabAlign, relative_to: PTabBase, leader: TabLeader) -> Document {
    let mut para = Paragraph::with_text(before, CharProps::default());
    para.props.indent_left = Some(left);
    para.props.indent_right = Some(right);
    para.props.tabs = Some(vec![stop(50.0, TabAlign::Left, TabLeader::None)]);
    para.push_object(InlineObject::PositionalTab { align, relative_to, leader }, &CharProps::default());
    para.push_text(after, &CharProps::default());

    let mut doc = Document::new();
    doc.body = vec![para_block(para)];
    doc
}

#[test]
fn positional_tabs_choose_margin_or_indent_coordinates_and_keep_their_leader() {
    let right = positioned("Route", "West", (0., 36.), PTabAlign::Right, PTabBase::Margin, TabLeader::Dot);
    let painted = layout_for(&right);
    let end = "RouteWest".len() + OBJ.len_utf8();
    near(cursor(&painted, end).x, 540., 1., "margin");
    assert!(paragraph_geometry(&painted).lines[0].leaders.iter().any(|(_, mark)| *mark == TabLeader::Dot));

    let centered = positioned("Å", "Midpoint", (36., 108.), PTabAlign::Center, PTabBase::Indent, TabLeader::None);
    let view = layout_for(&centered);
    let after = "Å".len() + OBJ.len_utf8();
    let center = (cursor(&view, after).x + cursor(&view, after + "Midpoint".len()).x) * 0.5;
    near(center, 270., 1., "center between indents");
}

#[test]
fn a_left_positional_tab_wraps_after_visible_text_but_not_a_bookmark_alone() {
    let preceding = "deck ".repeat(14);
    let doc = positioned(&preceding, "A", (0., 0.), PTabAlign::Left, PTabBase::Margin, TabLeader::None);
    let model = layout_for(&doc);
    let after = cursor(&model, preceding.len() + OBJ.len_utf8());
    assert!(after.top > cursor(&model, 0).top + 1.0);
    near(after.x, 72., 0.5, "wrapped to margin");

    let mut blank = positioned("", "B", (36., 0.), PTabAlign::Left, PTabBase::Margin, TabLeader::None);
    blank.insert_object(&Pos::body(0, 0), InlineObject::BookmarkStart { name: "entry".into() }, &CharProps::default()).unwrap();
    let view = layout_for(&blank);
    assert_eq!(paragraph_geometry(&view).lines.len(), 1);
    near(cursor(&view, OBJ.len_utf8() * 2).x, 108., 0.5, "bookmark does not fill the line");
}

#[test]
fn exact_narrow_cell_width_controls_text_wrapping() {
    let mut source = Paragraph::with_text("WW", CharProps { size: Some(6.0), ..Default::default() });
    source.props.space_before = Some(0.0);
    source.props.space_after = Some(0.0);
    let mut doc = Document::new();
    doc.body = vec![para_block(source.clone())];
    let advance = paragraph_geometry(&layout_for(&doc)).clusters.iter().map(|cluster| cluster.adv).sum::<f32>();
    let just_short = advance - 0.25;
    assert!(just_short > 6.0 && advance < 12.0, "{advance}");
    for (width, expected) in [(just_short, 2), (1.0, 2), (12.0, 1)] {
        let mut table = Table::new(1, 1, width);
        table.props.style = None;
        table.props.fixed = true;
        table.props.cell_margins = Some([0.; 4]);
        table.rows[0].cells[0].blocks = vec![para_block(source.clone())];
        doc.body = vec![Arc::new(Block::Grid(table))];
        assert_eq!(paragraph_geometry(&layout_for(&doc)).lines.len(), expected, "{width}: glyph advance {advance}");
    }
}

fn toc_entry(label: &str, page: &str, indent: f32, tab: TabStop) -> Document {
    let mut doc = Document::from_text(&format!("{label}\t{page}"));
    change(&mut doc, 0, |props| {
        props.indent_right = Some(indent);
        props.tabs = Some(vec![tab.clone()]);
    });
    doc
}

fn cluster_line(paragraph: &ParaLayout, cluster: usize) -> usize {
    paragraph.lines.iter().position(|line| (line.c0..line.c1).contains(&cluster)).expect("cluster on a line")
}

#[test]
fn toc_tab_and_page_number_remain_together_across_line_lengths_and_indents() {
    for edge in [400., 468.] {
        for (words, tail) in (20..40).flat_map(|words| (0..4).map(move |tail| (words, tail))) {
            let label = format!("{}{}", "abc ".repeat(words), "y".repeat(tail));
            let mut doc = toc_entry(&label, "63", 0., stop(edge, TabAlign::Right, TabLeader::Dot));
            doc.settings.default_tab = 100.;
            let layout = layout_for(&doc);
            let geometry = paragraph_geometry(&layout);
            let tab = label.len();
            let end = tab + "\t63".len();
            let bound = cursor(&layout, end).x;
            assert!(bound > 72. + edge - 1. && bound < 541., "{edge}, {words}, {tail}: {bound}");
            let line = &geometry.lines[cluster_line(geometry, tab)];
            assert!(line.c1 >= end);
            assert!(line.leaders.iter().any(|&(cluster, _)| cluster == tab));
        }
    }

    let mut fits_at_edge = 0;
    let limit = 540.0;
    for indent in [28.35, 6.] {
        for (words, tail) in (20..40).flat_map(|words| (2..7).map(move |tail| (words, tail))) {
            let label = format!("{}{}", "abc ".repeat(words), "y".repeat(tail));
            let doc = toc_entry(&label, "104", indent, stop(468., TabAlign::Right, TabLeader::Dot));
            let view = layout_for(&doc);
            let geometry = paragraph_geometry(&view);
            let tab = label.len();
            let end = tab + "\t104".len();
            let xy = |at| cursor(&view, at).x;
            let prior = xy(tab - 1);
            let content_end = prior + (prior - xy(tab - 2));
            let number_width = xy(end) - xy(tab + 1);
            let tab_line = cluster_line(geometry, tab);
            let same = tab_line == cluster_line(geometry, tab - 1);
            near(xy(end), limit, 0.5, (indent, words, tail));
            assert_eq!(tab_line, cluster_line(geometry, end - 1));
            assert_eq!(same, content_end + number_width <= limit + 0.01, "{indent}, {words}, {tail}");
            if same && content_end > limit - indent - number_width / 3.0 {
                fits_at_edge += 1;
            }
        }
    }
    assert!(fits_at_edge > 0, "length sweep must reach the edge of the right indent");
}

#[test]
fn tabs_beyond_the_right_margin_follow_compatibility_mode_and_wrapping_rules() {
    let measure = |mode, alignment, indent, coordinate| {
        let mut doc = toc_entry("Cargo", "24", indent, stop(coordinate, alignment, TabLeader::Dot));
        doc.settings.compat_mode = Some(mode);
        let view = layout_for(&doc);
        let geometry = paragraph_geometry(&view);
        assert_eq!(geometry.lines.len(), 1);
        assert!(geometry.lines[0].leaders.iter().any(|&(cluster, _)| cluster == "Cargo".len()));
        cursor(&view, "Cargo\t24".len()).x
    };
    for (mode, alignment, indent, coordinate, expected) in [
        (15, TabAlign::Right, 0., 500., 540.),
        (15, TabAlign::Center, 0., 500., 540.),
        (15, TabAlign::Right, 36., 500., 504.),
        (14, TabAlign::Right, 0., 500., 572.),
        (15, TabAlign::Right, 36., 450., 522.),
        (15, TabAlign::Right, 0., 300., 372.),
    ] {
        near(measure(mode, alignment, indent, coordinate), expected, 0.5, (mode, alignment, indent, coordinate));
    }
    for alignment in [TabAlign::Right, TabAlign::Center] {
        near(measure(15, alignment, 0., 300.), measure(14, alignment, 0., 300.), 0.5, alignment);
    }

    let doc = toc_entry("Port", "Time", 0., stop(500., TabAlign::Left, TabLeader::None));
    let view = layout_for(&doc);
    assert_eq!(paragraph_geometry(&view).lines.len(), 2);
    near(cursor(&view, "Port\t".len()).x, 72., 0.5, "out-of-range left tab");

    for count in 74..=83 {
        let label = "x".repeat(count);
        let name = "WXYZWXWXYZ1.5";
        let mut doc = toc_entry(&label, name, 0., stop(460., TabAlign::Center, TabLeader::None));
        in_wrap_test_font(&mut doc);
        let model = layout_for(&doc);
        let start = cursor(&model, count + 1).x;
        let end = cursor(&model, count + 1 + name.len()).x;
        near((start + end) * 0.5, 532., 0.5, count);
    }
}

#[test]
fn dot_leaders_end_after_the_last_full_glyph_on_the_subpixel_grid() {
    for (advance, upem, size, expected) in [
        (162., 1000., 16., 2.64),
        (620., 2048., 22., 6.6),
        (512., 2048., 12., 3.0),
        (569., 2048., 10., 2.76),
        (569., 2048., 14., 3.96),
        (620., 2048., 20., 6.12),
    ] {
        near(display::leader_pitch(advance, upem, size), expected, 1e-4, (advance, upem, size));
    }
    let placements = display::leader_xs(72., 528., display::leader_pitch(162., 1000., 16.));
    assert_eq!(placements.len(), 172);
    near(placements[0], 73.92, 1e-3, "first dot");
    near(placements[171], 525.36, 1e-3, "last dot");
    for pitch in [f32::NAN, 0.] {
        assert!(display::leader_xs(72., 528., pitch).is_empty());
    }

    for label in ["C", "Port", "East dock", "Departure terminal"] {
        for slot in 0..12 {
            let location = 300. + 9.7 * slot as f32;
            let doc = toc_entry(label, "24", 0., stop(location, TabAlign::Right, TabLeader::Dot));
            let view = layout_for(&doc);
            let output = display::page_display(&doc, &view.pages[0], &display::DisplayOptions::default());
            let dots = output
                .iter()
                .find_map(|item| match item {
                    display::Draw::Glyphs { text, glyphs, .. } if text.is_empty() => Some(glyphs.iter().map(|glyph| glyph.1).collect::<Vec<_>>()),
                    _ => None,
                })
                .expect("painted leader");
            let step = dots[1] - dots[0];
            assert!(dots.windows(2).all(|pair| (pair[1] - pair[0] - step).abs() < 1e-3));
            let at_600_dpi = step * 600. / 72.;
            near(at_600_dpi, at_600_dpi.round(), 1e-3, (label, slot));
            let left = cursor(&view, label.len()).x;
            let right = cursor(&view, label.len() + 1).x;
            let first = (left / step - 0.001).ceil() * step;
            let last = ((right - step) / step + 0.001).floor() * step;
            near(dots[0], first, 1e-2, (label, slot));
            near(*dots.last().unwrap(), last, 1e-2, (label, slot));
        }
    }
}
fn boxed_float(x: f32, distance: f32) -> skaf_docs_model::para::Float {
    use skaf_docs_model::para::{Anchor, Float, Wrap};
    Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x, dist: distance, ..Default::default() }
}

fn text_positions(geometry: &ParaLayout, line: &para::Line) -> Vec<f32> {
    (line.c0..line.c1).filter(|&at| geometry.clusters[at].kind == para::ClKind::Text).map(|at| line.xs[at - line.c0]).collect()
}

#[test]
fn tabs_behind_floats_preserve_legacy_and_modern_stop_positions() {
    for (mode, prefix, tabs, gap, x, joins_row, expected) in [
        (14, "Dock", 10, 0, 150., true, 360.),
        (14, "Dock", 6, 0, 150., true, 300.),
        (15, "Dock", 6, 0, 150., true, 360.),
        (14, "Dock", 9, 0, 318., false, 36.),
        (15, "Dock", 9, 0, 318., false, 36.),
        (14, "", 1, 0, 30., true, 216.),
        (15, "", 1, 0, 30., true, 216.),
        (14, "Dock", 6, 200, 150., true, 300.),
    ] {
        let mut doc = Document::from_text(&format!("{prefix}{}{}East", "\t".repeat(tabs), " ".repeat(gap)));
        doc.settings.compat_mode = Some(mode);
        doc.insert_object(&Pos::body(0, 0), picture(150., 60., boxed_float(x, 0.)), &CharProps::default()).unwrap();
        let view = layout_for(&doc);
        let geometry = paragraph_geometry(&view);
        let [left, right] = geometry.lines.as_slice() else { panic!("expected two spans: {:?}", geometry.lines) };
        assert_eq!(right.beside, joins_row);
        if joins_row {
            assert_eq!(left.top, right.top);
        }
        let x = text_positions(geometry, right)[0];
        near(x, expected, 0.5, (mode, tabs, gap));
    }

    let mut two = Document::from_text(&format!("Dock{}East", "\t".repeat(10)));
    two.settings.compat_mode = Some(14);
    for (x, width) in [(290., 40.), (150., 100.)] {
        two.insert_object(&Pos::body(0, 0), picture(width, 60., boxed_float(x, 0.)), &CharProps::default()).unwrap();
    }
    let rendered = layout_for(&two);
    let layout = paragraph_geometry(&rendered);
    let row = layout.lines[0].top;
    assert!(
        layout
            .lines
            .iter()
            .any(|line| line.c0 > 0 && line.top == row && text_positions(layout, line).first().is_some_and(|x| (x - 360.0).abs() < 0.5))
    );
}

#[test]
fn tabs_beside_floats_wrap_clear_of_an_obstacle_only_for_out_of_range_stops() {
    let mut legacy = toc_entry("Dock", "Time", 0., stop(500., TabAlign::Left, TabLeader::None));
    legacy.settings.compat_mode = Some(14);
    legacy.insert_object(&Pos::body(0, 0), picture(150., 60., boxed_float(150., 0.)), &CharProps::default()).unwrap();
    let placed = layout_for(&legacy);
    let text = paragraph_geometry(&placed);
    assert_eq!(text.lines.len(), 2);
    for line in &text.lines {
        let xs = text_positions(text, line);
        assert!(!xs.is_empty() && xs.iter().all(|x| *x < 468.0), "{xs:?}");
    }

    for (coordinate, x, height, clear) in [(500., 184., 43., true), (400., 360., 100., false)] {
        let mut doc = toc_entry("Dock", "Time", 0., stop(coordinate, TabAlign::Left, TabLeader::None));
        let object = text_box(&mut doc, "Dock\tTime".len(), "", 100.0, height, boxed_float(x, 9.));
        let laid = layout_for(&doc);
        let exclusion = box_rect(&laid, object);
        let name = cursor(&laid, 0);
        let time = cursor(&laid, "Dock\t".len());
        near(name.x, 72., 0.5, coordinate);
        assert!(name.top < exclusion.bottom());
        near(time.x, 72., 0.5, coordinate);
        assert_eq!(time.top >= exclusion.bottom() - 0.5, clear, "{time:?} / {exclusion:?}");
    }
}

#[test]
fn bookmarks_do_not_add_lines_to_tabbed_paragraphs_or_change_word_splits() {
    let splits = |tab: bool, marks: &[usize]| {
        let mut doc = if tab {
            toc_entry("", "Time", 0., stop(500., TabAlign::Left, TabLeader::None))
        } else {
            let mut doc = Document::from_text("Mariner");
            doc.last_section.page_w = doc.last_section.margin_left + doc.last_section.margin_right + 30.;
            doc
        };
        for (index, &offset) in marks.iter().enumerate().rev() {
            let marker = InlineObject::BookmarkStart { name: format!("mark-{index}") };
            doc.insert_object(&Pos::body(0, offset), marker, &CharProps::default()).unwrap();
        }
        let view = layout_for(&doc);
        let paragraph = paragraph_geometry(&view);
        paragraph
            .lines
            .iter()
            .map(|line| paragraph.clusters[line.c0..line.c1].iter().filter(|cluster| cluster.kind != para::ClKind::Marker).count())
            .collect::<Vec<_>>()
    };
    assert_eq!(splits(true, &[0]), splits(true, &[]));
    let narrow = splits(false, &[]);
    assert!(narrow.len() > 1);
    for marks in [&[0, 0][..], &[3]] {
        assert_eq!(splits(false, marks), narrow, "{marks:?}");
    }
}

fn measured_tabs(layout: &DocLayout) -> Vec<(usize, usize)> {
    let paragraph = paragraph_geometry(layout);
    paragraph
        .lines
        .iter()
        .map(|line| {
            let start = paragraph.clusters.get(line.c0).map_or(usize::MAX, |cluster| cluster.start);
            (start, line.leaders.len())
        })
        .collect()
}

#[test]
fn an_empty_center_tab_allows_the_following_right_tab_to_reach_the_margin() {
    crate::test_fonts();
    let text = "left\t\tright";
    let mut doc = Document::from_text(text);
    change(&mut doc, 0, |props| props.style = Some("Header".into()));
    near(cursor(&lay(&doc), text.len()).x, 540.0, 1.0, text);
}

#[test]
fn after_wrapping_a_tab_uses_the_first_stop_on_the_new_line() {
    let greeting = "Greetings, public";
    let mut doc = Document::from_text(&format!("\t\t{greeting}"));
    change(&mut doc, 0, |props| {
        props.indent_first = Some(26.95);
        props.tabs = Some(vec![stop(250.9, TabAlign::Center, TabLeader::None), stop(431.25, TabAlign::Left, TabLeader::None)]);
    });
    let view = lay(&doc);
    let (first, start, end) = (cursor(&view, 0), cursor(&view, 2), cursor(&view, 2 + greeting.len()));
    assert!(start.top > first.top + 1.0);
    near(end.top, start.top, 0.5, greeting);
    near((start.x + end.x) * 0.5, 72.0 + 250.9, 0.5, greeting);

    let prefix = "Prefix".repeat(6);
    let mut doc = Document::from_text(&format!("{prefix}\tSynthetic greeting\nFinish"));
    change(&mut doc, 0, |props| {
        props.indent_right = Some(468.0 - 451.3);
        props.tabs = Some(vec![stop(108.0, TabAlign::Left, TabLeader::None), stop(431.25, TabAlign::Left, TabLeader::None)]);
    });
    let view = lay(&doc);
    let last_prefix_letter = cursor(&view, prefix.len() - 1);
    let start = cursor(&view, prefix.len() + 1);
    let finish = view.caret(&Pos::body(1, 0)).unwrap();
    assert!(last_prefix_letter.x > 180.0 && start.top > last_prefix_letter.top + 1.0);
    near(start.x, 180.0, 0.5, "first stop");
    assert!(finish.top > start.top + 1.0);
    near(finish.x, 72.0, 0.01, "margin");
}

#[test]
fn ordinary_tabs_stay_on_the_first_line_if_the_next_line_cannot_take_the_tab_group() {
    let prefix = "[1]\t";
    let word = "Wonderful";
    let mut doc = Document::from_text(&format!("\t{word}"));
    let natural = lay(&doc);
    let width = cursor(&natural, word.len() + 1).x - cursor(&natural, 1).x;
    change(&mut doc, 0, |props| props.indent_right = Some(468.0 - width - 10.0));
    assert!(measured_tabs(&lay(&doc)).iter().map(|tab| tab.0).eq([0, 1]));
    doc.insert_object(&Pos::body(0, 0), picture(50.0, 30.0, page_float(300.0, 300.0)), &Default::default()).unwrap();
    assert_eq!(measured_tabs(&lay(&doc)).len(), 2);

    let oversized = Document::from_text(&format!("{prefix}{}", "x".repeat(120)));
    assert_eq!(measured_tabs(&lay(&oversized)).get(1).map(|tab| tab.0), Some(prefix.len()));
    let prefix = "Head\t";
    let mut doc = Document::from_text(&format!("{prefix}{word}"));
    let natural = lay(&doc);
    let width = cursor(&natural, prefix.len() + word.len()).x - cursor(&natural, prefix.len()).x;
    change(&mut doc, 0, |props| {
        props.indent_right = Some(468.0 - (100.0 + width - 5.0));
        props.tabs = Some(vec![stop(100.0, TabAlign::Left, TabLeader::None)]);
    });
    assert!(measured_tabs(&lay(&doc)).iter().map(|tab| tab.0).eq([0, prefix.len()]));
}

#[test]
fn positional_tabs_reflow_with_the_word_while_a_hanging_indent_keeps_the_label_tab() {
    let probe = lay(&Document::from_text("xx"));
    let glyph_width = cursor(&probe, 2).x - cursor(&probe, 1).x;
    let before = "word word ";
    let word = "x".repeat((430.0 / glyph_width) as usize);
    let mut doc = positioned(before, &word, (0.0, 0.0), PTabAlign::Center, PTabBase::Margin, TabLeader::None);
    change(&mut doc, 0, |props| props.tabs = Some(vec![stop(430.0, TabAlign::Left, TabLeader::None)]));
    assert_eq!(measured_tabs(&lay(&doc)).get(1).map(|tab| tab.0), Some(before.len()));

    let prefix = "[1]\t";
    let mut doc = Document::from_text(&format!("{prefix}{}", "x".repeat((450.0 / glyph_width) as usize)));
    change(&mut doc, 0, |props| {
        props.indent_left = Some(36.0);
        props.indent_first = Some(-36.0);
    });
    assert_eq!(measured_tabs(&lay(&doc)).get(1).map(|tab| tab.0), Some(prefix.len()));
}

#[test]
fn a_wrapped_toc_leader_runs_from_the_new_line_start_to_the_page_number() {
    let title = "Heading";
    let text = format!("{title}\t63");
    let probe = lay(&Document::from_text(&text));
    let left = cursor(&probe, 0).x;
    let title_width = cursor(&probe, title.len()).x - left;
    let number_width = cursor(&probe, text.len()).x - cursor(&probe, title.len() + 1).x;
    let line_width = title_width + number_width / 4.0;
    for position in [line_width, title_width - 10.0] {
        let mut doc = Document::from_text(&text);
        doc.settings.default_tab = 720.0;
        change(&mut doc, 0, |props| {
            props.indent_right = Some(468.0 - line_width);
            props.tabs = Some(vec![stop(position, TabAlign::Right, TabLeader::Dot)]);
        });
        let view = lay(&doc);
        assert_eq!(measured_tabs(&view), [(0, 0), (title.len(), 1)]);
        let beginning = cursor(&view, 0);
        let end = cursor(&view, text.len());
        assert!(end.top > beginning.top + 1.0);
        near(end.x, 72.0 + position, 0.5, position);
        let base = view.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { x, .. } => Some(*x),
                _ => None,
            })
            .unwrap();
        let second = &paragraph_geometry(&view).lines[1];
        let cluster = second.leaders[0].0;
        near(base + second.cl_left(cluster).unwrap(), beginning.x, 0.5, position);
        near(base + second.cl_right(cluster).unwrap(), end.x - number_width, 0.5, position);
    }
}
