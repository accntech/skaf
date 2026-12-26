use super::*;
use skaf_docs_model::para::{Anchor, COLUMN_BREAK, Float, LINE_BREAK, Wrap};
use skaf_docs_model::props::{LineSpacing, TableFloat};
use skaf_docs_model::section::{SectionProps, SectionStart};

pub(in crate::tests) fn para_boxes(layout: &DocLayout) -> Vec<(usize, f32, f32, f32)> {
    let mut entries = std::collections::BTreeMap::new();
    for (index, page) in layout.pages.iter().enumerate() {
        for item in &page.items {
            if let Placed::Lines { story: StoryRef::Body, path, x, y, para, l0, l1, .. } = item
                && let [block] = path.0.as_slice()
            {
                let bottom = item_bottom(*y, para, *l0, *l1).unwrap_or(*y);
                entries.entry(*block).or_insert((index, *x, *y, bottom));
            }
        }
    }
    entries.into_values().collect()
}

fn numbered_rows(n: usize, stem: &str, separator: &str) -> String {
    (0..n).map(|i| format!("{stem} {i}")).collect::<Vec<_>>().join(separator)
}

fn paragraph(doc: &mut Document, idx: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(idx)).unwrap()
}

fn columns(n: u32, sep: bool) -> SectionProps {
    let mut section = SectionProps { start: SectionStart::Continuous, ..Default::default() };
    section.columns.count = n;
    section.columns.separator = sep;
    section
}

fn section_rule(layout: &DocLayout, page: usize) -> Vec<(f32, f32)> {
    layout.pages[page]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Rule { x0, x1, y0, y1, .. } if x0 == x1 && (*x0 - 306.0).abs() < 0.5 => Some((*y0, *y1)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_column_rule_covers_the_ink_band_without_surrounding_text_or_spacing() {
    for (count, gap) in [(8, 0.0), (8, 24.0), (1, 24.0)] {
        let content = format!("Preface\n{}\nClosing", numbered_rows(count, "Item", "\n"));
        let mut doc = Document::from_text(&content);
        paragraph(&mut doc, 0).section = Some(Box::default());
        for i in 1..=count {
            let p = paragraph(&mut doc, i);
            p.props.space_before = Some(gap);
            if count != 1 {
                p.props.space_after = Some(gap);
            }
        }
        paragraph(&mut doc, count).section = Some(Box::new(columns(2, true)));
        doc.last_section.start = SectionStart::Continuous;
        let layout = lay(&doc);
        let boxes = para_boxes(&layout);
        let tops = boxes[1..=count].iter().map(|b| b.2).reduce(f32::min).unwrap();
        let ends = boxes[1..=count].iter().map(|b| b.3).reduce(f32::max).unwrap();
        let rules = section_rule(&layout, 0);
        let [(top, bottom)] = rules[..] else { panic!("one separator line {rules:?}") };
        assert!((top - tops).abs() < 0.5 && (bottom - ends).abs() < 0.5);
        assert!(top >= boxes[0].3 - 0.5 && bottom <= boxes[count + 1].2 + 0.5);
        if count == 8 && gap > 0.0 {
            assert!(boxes[1].2 > top + 10.0);
        }
    }
    let mut doc = Document::from_text("A\nB\nC");
    doc.last_section.columns = columns(2, true).columns;
    let result = lay(&doc);
    let [(top, bottom)] = section_rule(&result, 0)[..] else { panic!("one column rule") };
    assert!((top - 72.0).abs() < 0.5 && bottom < 150.0);
}

#[test]
fn column_rules_follow_the_section_when_a_large_line_moves_or_an_earlier_table_floats() {
    let mut doc = Document::from_text("Filler\nTitle\nAfter");
    paragraph(&mut doc, 0).props.space_after = Some(600.0);
    paragraph(&mut doc, 0).section = Some(Box::default());
    let title = paragraph(&mut doc, 1);
    *title = Paragraph::with_text("Title", skaf_docs_model::CharProps { size: Some(40.0), ..Default::default() });
    title.props.space_before = Some(6.0);
    title.section = Some(Box::new(columns(2, true)));
    doc.last_section.start = SectionStart::Continuous;
    let layout = lay(&doc);
    assert_eq!(para_boxes(&layout)[1].0, 1);
    assert!(section_rule(&layout, 0).is_empty());
    assert_eq!(section_rule(&layout, 1).len(), 1);

    let mut doc = Document::from_text("Preface\nEnd\nColumn A\nColumn B\nAfter");
    paragraph(&mut doc, 1).section = Some(Box::default());
    paragraph(&mut doc, 3).section = Some(Box::new(columns(2, true)));
    doc.last_section.start = SectionStart::Continuous;
    let mut table = Table::new(1, 1, 192.0);
    table.props.float = Some(TableFloat { h_rel: Anchor::Margin, v_rel: Anchor::Page, y: 502.0, ..Default::default() });
    doc.body.insert(1, Arc::new(Block::Grid(table)));
    let layout = lay(&doc);
    assert!(layout.pages[0].items.iter().any(|p| matches!(p, Placed::Cell { rect, .. } if rect.y > 490.0)));
    let [(_, end)] = section_rule(&layout, 0)[..] else { panic!("one rule") };
    assert!(end < 300.0 && end <= para_boxes(&layout)[4].2 + 0.5);
}

fn balanced_fixture(start: SectionStart, widths: Vec<(f32, f32)>, ends: bool) -> Document {
    let mut doc = Document::from_text(&numbered_rows(10, "Line", "\n"));
    let mut inner = columns(2, false);
    inner.columns.widths = widths;
    if ends {
        doc.last_section = inner;
    } else {
        paragraph(&mut doc, 9).section = Some(Box::new(inner));
        doc.body.push(skaf_docs_model::para_block(Paragraph::with_text("Continuation", Default::default())));
        doc.last_section.start = start;
    }
    doc
}

fn counts(layout: &DocLayout) -> (usize, f32, usize, f32) {
    let boxes = para_boxes(layout);
    let x0 = boxes[0].1;
    let collect = |left| {
        let cells = boxes[..10].iter().filter(|b| ((b.1 - x0).abs() < 1.0) == left).collect::<Vec<_>>();
        (cells.len(), cells.iter().map(|b| b.3).reduce(f32::max).unwrap_or(0.0))
    };
    let (nl, bl) = collect(true);
    let (nr, br) = collect(false);
    (nl, bl, nr, br)
}

#[test]
fn balancing_follows_continuous_boundaries_explicit_breaks_and_odf_overrides() {
    for widths in [vec![], vec![(195.0, 22.0), (251.0, 0.0)]] {
        let doc = balanced_fixture(SectionStart::Continuous, widths, false);
        let layout = lay(&doc);
        let (left, left_end, right, right_end) = counts(&layout);
        assert!((5..=6).contains(&left) && left + right == 10);
        assert!((left_end - right_end).abs() < 20.0);
        let after = para_boxes(&layout)[10];
        assert_eq!(after.0, 0);
        assert!((left_end - 0.5..left_end + 30.0).contains(&after.2));
    }
    for (start, manual, expected) in [(SectionStart::NextPage, false, (10, 0, 1)), (SectionStart::Continuous, true, (2, 8, 0))] {
        let mut doc = balanced_fixture(start, vec![], false);
        if manual {
            paragraph(&mut doc, 1).push_text(&COLUMN_BREAK.to_string(), &Default::default());
        }
        let layout = lay(&doc);
        let (left, low_left, right, low_right) = counts(&layout);
        let after = para_boxes(&layout)[10];
        assert_eq!((left, right, after.0), expected);
        if manual {
            assert!(low_right > low_left + 50.0 && after.2 >= low_right - 0.5);
        }
    }
    for (last, balance, expected) in [(true, None, 10..=10), (true, Some(true), 5..=6), (false, Some(false), 10..=10)] {
        let mut doc = balanced_fixture(SectionStart::Continuous, vec![], last);
        if last {
            doc.last_section.balance_columns = balance;
        } else {
            paragraph(&mut doc, 9).section.as_mut().unwrap().balance_columns = balance;
        }
        assert!(expected.contains(&counts(&lay(&doc)).0));
    }
}

const PREFIX: usize = 135;

fn tail_doc(tail_count: usize, next_count: usize, extra: usize, closes_tail: bool) -> Document {
    let before = (0..PREFIX).map(|n| format!("F{n}")).collect::<Vec<_>>().join("\n");
    let mut text = format!("{before}\nP1\nQ1\n");
    if extra != 0 {
        text.push_str(&format!("{}\n", numbered_rows(extra, "Item", "\n")));
    }
    if !closes_tail {
        text.push_str("Closing");
    }
    let mut doc = Document::from_text(text.trim_end());
    for i in 0..doc.body.len() {
        let p = paragraph(&mut doc, i);
        p.props.line_spacing = Some(LineSpacing::fixed(14.0));
        p.props.space_before = Some(0.0);
        p.props.space_after = Some(0.0);
    }
    for (index, stem, count) in [(PREFIX, 'P', tail_count), (PREFIX + 1, 'Q', next_count)] {
        let remainder = (2..=count).map(|n| format!("{LINE_BREAK}{stem}{n}")).collect::<String>();
        paragraph(&mut doc, index).push_text(&remainder, &Default::default());
    }
    paragraph(&mut doc, PREFIX).props.keep_next = Some(true);
    paragraph(&mut doc, if closes_tail { PREFIX } else { PREFIX + 1 + extra }).section = Some(Box::new(columns(3, false)));
    doc.last_section.start = SectionStart::Continuous;
    doc
}

fn fragments(layout: &DocLayout, block: usize) -> Vec<(usize, f32, f32, usize)> {
    layout
        .pages
        .iter()
        .enumerate()
        .flat_map(|(page, p)| {
            p.items.iter().filter_map(move |item| match item {
                Placed::Lines { story: StoryRef::Body, path, x, y, l0, l1, .. } if path.0.as_slice() == [block as u32] => {
                    Some((page, *x, *y, l1 - l0))
                }
                _ => None,
            })
        })
        .collect()
}

#[test]
fn a_kept_continued_tail_reserves_its_after_spacing_but_collapses_contextual_gap() {
    for trailing in [0.0, 14.0, 28.0] {
        let mut doc = tail_doc(5, 1, 0, false);
        paragraph(&mut doc, PREFIX).props.space_after = Some(trailing);
        let result = lay(&doc);
        let p = fragments(&result, PREFIX);
        let q = fragments(&result, PREFIX + 1);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].0, p[1].0, p[1].3), (0, 1, 2));
        assert_eq!(q[0].0, 1);
        assert!((q[0].1 - p[1].1).abs() < 0.5 && (q[0].2 - p[1].2 - 28.0 - trailing).abs() < 0.5);
        if trailing == 14.0 {
            let next = paragraph(&mut doc, PREFIX + 1);
            next.props.contextual_spacing = Some(true);
            next.props.space_before = Some(28.0);
            let study = lay(&doc);
            assert_eq!(fragments(&study, PREFIX), p);
            assert_eq!(fragments(&study, PREFIX + 1), q);
        }
    }
    let mut doc = tail_doc(12, 1, 0, true);
    let with_keep = lay(&doc);
    paragraph(&mut doc, PREFIX).props.keep_next = Some(false);
    let without = lay(&doc);
    for n in [PREFIX, PREFIX + 1] {
        assert_eq!(fragments(&with_keep, n), fragments(&without, n));
    }
}

#[test]
fn column_balancing_keeps_both_halves_of_a_row_wrapping_around_a_float_together() {
    let mut doc = tail_doc(3, 5, 0, false);
    let p = paragraph(&mut doc, PREFIX);
    let offset = p.len() + LINE_BREAK.len_utf8();
    p.push_text(&format!("{LINE_BREAK}word word word word word"), &Default::default());
    let f = Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 36.0, ..Default::default() };
    doc.insert_object(&Pos::body(PREFIX, offset), rect_shape(60.0, 42.0, f), &Default::default()).unwrap();
    let laid = lay(&doc);
    let mut split_row = false;
    for (idx, page) in laid.pages.iter().enumerate() {
        for item in &page.items {
            if let Placed::Lines { path, para, l0, l1, .. } = item
                && path.0.as_slice() == [PREFIX as u32]
                && *l0 > 0
            {
                split_row |= idx == 1 && para.lines[*l0..].iter().any(|line| line.beside);
                assert!(!para.lines.get(*l1).is_some_and(|next| next.beside));
            }
        }
    }
    assert!(split_row);
    assert_eq!(fragments(&laid, PREFIX + 1)[0].0, 1);
}

#[test]
fn column_balancing_places_every_line_when_keep_constraints_are_too_large() {
    let mut doc = tail_doc(5, 60, 0, false);
    paragraph(&mut doc, PREFIX + 1).props.keep_lines = Some(true);
    let layout = lay(&doc);
    assert_eq!(layout.pages.len(), 2);
    for (n, total) in [(PREFIX, 5), (PREFIX + 1, 60)] {
        assert_eq!(fragments(&layout, n).iter().map(|piece| piece.3).sum::<usize>(), total);
    }
    assert!(fragments(&layout, PREFIX + 1).iter().all(|piece| piece.0 == 1));
    assert!(fragments(&layout, PREFIX)[1..].iter().all(|piece| piece.0 == 1));
    let doc = tail_doc(49, 1, 91, false);
    let result = lay(&doc);
    for i in 0..doc.body.len() {
        let after = if i == PREFIX { 49 } else { 1 };
        assert_eq!(fragments(&result, i).iter().map(|piece| piece.3).sum::<usize>(), after);
    }
}
