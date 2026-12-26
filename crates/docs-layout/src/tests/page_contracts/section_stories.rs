use super::*;
use skaf_docs_model::para::Anchor;
use skaf_docs_model::props::{HeightRule, LineSpacing, NumRef, TableFloat};
use skaf_docs_model::section::{SectionProps, SectionStart};
use skaf_docs_model::{ListKind, PartKind};

fn fixed_para(p: &mut Paragraph, height: f32) {
    p.props.space_before = Some(0.0);
    p.props.space_after = Some(0.0);
    p.props.line_spacing = Some(LineSpacing::fixed(height));
    p.props.widow_control = Some(false);
}

fn edit(doc: &mut Document, idx: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(idx)).unwrap()
}

fn continuous() -> SectionProps {
    SectionProps { start: SectionStart::Continuous, ..Default::default() }
}

#[test]
fn kept_continuous_section_text_uses_available_space_on_the_destination_page() {
    for tall_header in [false, true] {
        let (preceding, long_text) = if tall_header { (1, "Word ".repeat(305)) } else { (53, "Word ".repeat(50)) };
        let text = format!("{}{}", "Prefix\n".repeat(preceding), long_text);
        let mut doc = Document::from_text(&text);
        for i in 0..=preceding {
            fixed_para(edit(&mut doc, i), 12.0);
        }
        let mut prior = doc.last_section.clone();
        if tall_header {
            let mut probe = Document::from_text(&long_text);
            fixed_para(edit(&mut probe, 0), 12.0);
            let measured = lay(&probe);
            let last = measured.caret(&Pos::body(0, long_text.len())).unwrap();
            assert_eq!(last.page, 0);
            let first = measured.caret(&Pos::body(0, 0)).unwrap();
            let paragraph_height = last.top - first.top + 12.0;
            assert!(paragraph_height > 120.0 && paragraph_height + 12.0 < 648.0);
            let space = prior.page_h - prior.margin_bottom - prior.header - paragraph_height + 22.0;
            let mut header = Paragraph::with_text("Large header", Default::default());
            fixed_para(&mut header, space);
            let id = doc.add_part(PartKind::Header, vec![skaf_docs_model::para_block(header)]);
            prior.title_page = true;
            prior.headers.first = Some(id);
        }
        prior.start = SectionStart::Continuous;
        edit(&mut doc, preceding - 1).section = Some(Box::new(prior));
        edit(&mut doc, preceding).props.keep_lines = Some(true);
        doc.last_section.start = SectionStart::Continuous;
        let layout = lay(&doc);
        let before = layout.caret(&Pos::body(preceding - 1, 0)).unwrap();
        assert_eq!(before.page, 0);
        if tall_header {
            assert!(before.top > doc.last_section.margin_top + 100.0);
        }
        for offset in [0, long_text.len()] {
            assert_eq!(layout.caret(&Pos::body(preceding, offset)).unwrap().page, 1);
        }
    }
}

#[test]
fn title_stories_are_used_only_when_the_section_starts_at_the_top_of_a_page() {
    for (start, split) in [(SectionStart::Continuous, false), (SectionStart::Continuous, true), (SectionStart::NextPage, false)] {
        let boundary = if split { 43 } else { 17 };
        let mut lines = (0..boundary).map(|i| format!("Earlier paragraph {i}")).collect::<Vec<_>>();
        if split {
            lines.push("Data ".repeat(1230));
        }
        lines.extend((0..128).map(|i| format!("Later paragraph {i}")));
        let mut doc = Document::from_text(&lines.join("\n"));
        let mut before = doc.last_section.clone();
        let labels = ["First section", "Title page", "Following pages"];
        let [h1, ht, h2] =
            labels.map(|label| doc.add_part(PartKind::Header, vec![skaf_docs_model::para_block(Paragraph::with_text(label, Default::default()))]));
        let [f1, ft, f2] =
            labels.map(|label| doc.add_part(PartKind::Footer, vec![skaf_docs_model::para_block(Paragraph::with_text(label, Default::default()))]));
        before.headers.default = Some(h1);
        before.footers.default = Some(f1);
        edit(&mut doc, boundary - 1).section = Some(Box::new(before));
        let next = &mut doc.last_section;
        next.start = start;
        next.title_page = true;
        next.headers.first = Some(ht);
        next.footers.first = Some(ft);
        next.headers.default = Some(h2);
        next.footers.default = Some(f2);

        let layout = lay(&doc);
        let first = layout.caret(&Pos::body(boundary, 0)).unwrap().page;
        let previous = layout.caret(&Pos::body(boundary - 1, 0)).unwrap().page;
        assert!(layout.pages.len() > first + 2);
        if start == SectionStart::Continuous {
            assert_eq!(first, previous);
            assert_eq!(layout.pages[first].header_story, Some(h1));
            assert_eq!(layout.pages[first].footer_story, Some(f1));
        } else {
            assert!(first > previous);
            assert_eq!(layout.pages[first].header_story, Some(ht));
            assert_eq!(layout.pages[first].footer_story, Some(ft));
            assert_eq!(layout.pages[first].hf_slot, crate::HfSlot::First);
        }
        if split {
            assert_eq!(layout.pages[first + 1].first_block, boundary);
        }
        for page in &layout.pages[first + 1..] {
            assert_eq!(page.header_story, Some(h2));
            assert_eq!(page.footer_story, Some(f2));
            assert_eq!(page.hf_slot, crate::HfSlot::Default);
        }
    }
}

fn floating_box(columns: usize, width: f32, top: f32, height: f32) -> Arc<Block> {
    let mut table = Table::new(1, columns, width);
    table.props.cell_margins = Some([0.0; 4]);
    table.props.float = Some(TableFloat {
        x: if columns == 1 { 0.0 } else { 72.0 },
        y: top,
        h_rel: Anchor::Page,
        v_rel: Anchor::Page,
        overlap: false,
        ..Default::default()
    });
    table.rows[0].props.height = Some(height);
    table.rows[0].props.height_rule = HeightRule::Exact;
    Arc::new(Block::Grid(table))
}

#[test]
fn title_header_tables_affect_body_table_collision_only_when_drawn() {
    for start in [SectionStart::NextPage, SectionStart::Continuous] {
        let mut doc = Document::from_text(&["Detail"; 34].join("\n"));
        doc.settings.compat_mode = Some(15);
        for i in 0..doc.body.len() {
            fixed_para(edit(&mut doc, i), 20.0);
        }
        let prior = doc.last_section.clone();
        edit(&mut doc, 9).section = Some(Box::new(prior));
        let title = doc.add_part(PartKind::Header, vec![floating_box(2, 288.0, 63.0, 77.0)]);
        doc.last_section.start = start;
        doc.last_section.title_page = true;
        doc.last_section.headers.first = Some(title);
        doc.body.push(floating_box(2, 288.0, 98.0, 46.0));
        let layout = lay(&doc);
        let first = layout.caret(&Pos::body(10, 0)).unwrap().page;
        let later = start == SectionStart::Continuous;
        assert_eq!(first == layout.caret(&Pos::body(9, 0)).unwrap().page, later);
        let page = &layout.pages[first + usize::from(later)];
        let tops = page
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Cell { rect, .. } => Some(rect.y),
                _ => None,
            })
            .collect::<Vec<_>>();
        let expected = if later { 98.0 } else { 140.0 };
        assert!(!tops.is_empty() && tops.iter().all(|y| (*y - expected).abs() < 0.01), "{start:?} {tops:?}");
    }
}

#[test]
fn title_footer_tables_affect_wrapping_only_on_a_page_using_the_title_footer() {
    for start in [SectionStart::NextPage, SectionStart::Continuous] {
        let paragraph = "Entries flow between the side of the table and the outside margin. ".repeat(5);
        let text = format!("{}{}", "Intro\n".repeat(10), [paragraph.as_str()].repeat(15).join("\n"));
        let mut doc = Document::from_text(&text);
        for i in 10..doc.body.len() {
            fixed_para(edit(&mut doc, i), 24.0);
        }
        let prior = doc.last_section.clone();
        edit(&mut doc, 9).section = Some(Box::new(prior));
        let title = doc.add_part(PartKind::Footer, vec![floating_box(1, 462.0, 102.0, 80.0)]);
        doc.last_section.start = start;
        doc.last_section.title_page = true;
        doc.last_section.footers.first = Some(title);
        let layout = lay(&doc);
        let later = start == SectionStart::Continuous;
        let first = layout.caret(&Pos::body(10, 0)).unwrap().page;
        assert_eq!(first == layout.caret(&Pos::body(9, 0)).unwrap().page, later);
        let page = first + usize::from(later);
        let margin = doc.last_section.margin_left;
        let mut hit = 0;
        for p in 10..doc.body.len() as u32 {
            for (x, y, _, end) in line_boxes(&layout, page, p, margin) {
                if end > 102.01 && y < 181.99 {
                    hit += 1;
                    if later {
                        assert!((x - margin).abs() < 0.01);
                    } else {
                        assert!(x >= 461.99);
                    }
                }
            }
        }
        assert!(hit > 0);
    }
}

#[test]
fn many_continuous_sections_preserve_line_flow_and_respect_the_body_limit() {
    let count = 106;
    let mut doc = Document::from_text(&format!("Start\n{}Finish", "Entry\n".repeat(count)));
    let regular = lay(&doc).caret(&Pos::body(count + 1, 0)).unwrap();
    for i in 1..=count {
        edit(&mut doc, i).section = Some(Box::new(continuous()));
    }
    doc.last_section.start = SectionStart::Continuous;
    let sectioned = lay(&doc).caret(&Pos::body(count + 1, 0)).unwrap();
    assert_eq!(sectioned.page, regular.page);
    assert!(regular.page > 0 && (sectioned.top - regular.top).abs() < 0.1);

    let mut doc = Document::from_text(&format!("Start\n{}Finish", "\n".repeat(count)));
    doc.last_section = continuous();
    let num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Bullet);
    for i in 1..=count {
        let paragraph = edit(&mut doc, i);
        paragraph.section = Some(Box::new(continuous()));
        paragraph.props.numbering = Some(NumRef::new(num, 0));
    }
    for numbered_lines in [false, true] {
        if numbered_lines {
            for i in 1..=count {
                edit(&mut doc, i).section.as_mut().unwrap().line_numbers = Some(Default::default());
            }
            doc.last_section.line_numbers = Some(Default::default());
        }
        let layout = lay(&doc);
        let page = &layout.pages[0];
        let mut bullet_count = 0;
        let mut number_count = 0;
        for item in &page.items {
            if let Placed::Lines { para, y, story, .. } = item {
                if para.label.is_some() || *story == DECOR_STORY {
                    assert!(*y < page.body.bottom() - 0.01);
                }
                bullet_count += usize::from(para.label.is_some());
                number_count += usize::from(*story == DECOR_STORY);
            }
        }
        assert!(bullet_count > 10);
        assert_eq!(number_count > 0, numbered_lines);
        assert_eq!(layout.caret(&Pos::body(count + 1, 0)).unwrap().page, 1);
    }
}

#[test]
fn a_continuous_section_marker_after_text_does_not_open_an_empty_line() {
    let gaps = [true, false].map(|close_above| {
        let mut doc = Document::from_text("Report\n\nEntries");
        if close_above {
            edit(&mut doc, 0).section = Some(Box::new(continuous()));
        }
        edit(&mut doc, 1).section = Some(Box::new(continuous()));
        doc.last_section = continuous();
        let layout = lay(&doc);
        layout.caret(&Pos::body(2, 0)).unwrap().top - layout.caret(&Pos::body(0, 0)).unwrap().top
    });
    assert!((gaps[0] - gaps[1]).abs() < 0.01);
}

#[test]
fn the_empty_numbered_closing_marker_resolves_automatic_and_contextual_spacing() {
    let sample = |mode: usize, numbered: bool, has_section: bool| {
        let mut doc = Document::from_text("Lead\nFirst entry\nLast entry\n\nClosing");
        let num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
        Arc::make_mut(&mut doc.styles).upsert(skaf_docs_model::Style { id: "Entries".into(), name: "Entries".into(), ..Default::default() });
        for i in 0..5 {
            let p = edit(&mut doc, i);
            if matches!(i, 1 | 2) || i == 3 && numbered {
                p.props.numbering = Some(NumRef::new(num, 0));
                if mode == 0 {
                    p.props.space_before = Some(5.0);
                    p.props.space_after = Some(5.0);
                    p.props.space_before_auto = Some(true);
                    p.props.space_after_auto = Some(true);
                } else {
                    p.props.style = Some("Entries".into());
                    p.props.space_before = Some(0.0);
                    p.props.space_after = Some(if mode == 3 { 0.0 } else { 8.0 });
                    p.props.contextual_spacing = Some(mode == 1);
                }
            } else {
                p.props.space_before = Some(0.0);
                p.props.space_after = Some(0.0);
            }
        }
        if has_section {
            doc.last_section = continuous();
            edit(&mut doc, 3).section = Some(Box::new(continuous()));
        }
        let layout = lay(&doc);
        let y = |block| layout.caret(&Pos::body(block, 0)).unwrap().top;
        let paint = layout.pages[0]
            .items
            .iter()
            .any(|item| matches!(item, Placed::Lines { para, path, .. } if *path == Path::top(3) && para.label.is_some()));
        (y(4) - y(2), paint)
    };
    let normal_line = sample(3, false, false).0 / 2.0;
    let gaps = [[14.0, 14.0, 14.0, 0.0], [8.0, 8.0, 8.0, 0.0], [8.0, 16.0, 8.0, 8.0], [0.0; 4]];
    for (mode, gap) in gaps.into_iter().enumerate() {
        for (case, extra) in gap.into_iter().enumerate() {
            let numbered = case % 2 == 1;
            let closes = case >= 2;
            let (actual, paint) = sample(mode, numbered, closes);
            let target = normal_line * if closes { 1.0 } else { 2.0 } + extra;
            assert!((actual - target).abs() < 0.5, "{mode}, {case}: {actual} expected {target}");
            assert_eq!(paint, numbered && !closes);
        }
    }
}

#[test]
fn two_column_section_closers_keep_bullets_only_when_they_contain_text() {
    for preceding in (41..137).step_by(4) {
        let mut doc = Document::from_text(&format!("{}Entry\n\nContinuation", "Line\n".repeat(preceding)));
        let num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Bullet);
        let mut columns = continuous();
        columns.columns.count = 2;
        for i in preceding..=preceding + 1 {
            edit(&mut doc, i).section = Some(Box::new(columns.clone()));
            edit(&mut doc, i).props.numbering = Some(NumRef::new(num, 0));
        }
        doc.last_section = continuous();
        let laid = lay(&doc);
        let bullets = laid
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .filter_map(|item| match item {
                Placed::Lines { para, path, .. } if para.label.is_some() => Some(path),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(bullets, [&Path::top(preceding)]);
    }
}
