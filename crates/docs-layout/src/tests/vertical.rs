//! Vertical text positions, drawing, and navigation in body text and containers.

use super::lay as render;
use crate::*;
use skaf_docs_model::para::{Anchor, LINE_BREAK};
use skaf_docs_model::props::{Rgb, TableFloat, TextColor, TextVert};
use skaf_docs_model::section::SectionStart;
use skaf_docs_model::{PartKind, Pos, Table, TextBody, para_block};

use display::Draw;

const JAPANESE: &str = "日本語のテキスト";

fn vertical(text: &str, turn: TextDirection) -> Document {
    let mut doc = Document::from_text(text);
    doc.last_section.text_direction = turn;
    doc
}

fn flowing_text() -> String {
    let mut text = "Vertical text wraps along the height of the page. ".repeat(10);
    text.push('\n');
    text.push_str(JAPANESE);
    text
}

fn text_items(items: &[Placed]) -> impl DoubleEndedIterator<Item = (&Path, &ParaLayout, usize, usize, TextDirection)> {
    items.iter().filter_map(|item| match item {
        Placed::Lines { path, para, l0, l1, turn, .. } => Some((path, para.as_ref(), *l0, *l1, *turn)),
        _ => None,
    })
}

#[test]
fn vertical_sections_place_lines_and_carets_on_rotated_axes() {
    let text = flowing_text();
    for direction in [TextDirection::Down, TextDirection::Up] {
        let doc = vertical(&text, direction);
        let output = render(&doc);
        let page = &output.pages[0];
        let first = output.caret(&Pos::body(0, 0)).unwrap();
        let next_char = output.caret(&Pos::body(0, 2)).unwrap();
        let next_paragraph = output.caret(&Pos::body(1, 0)).unwrap();
        let lines: Vec<_> = text_items(&page.items).collect();
        assert!(lines.iter().all(|item| item.4 == direction));
        if direction == TextDirection::Up {
            assert!(next_paragraph.x > first.x);
            assert!(next_char.top < first.top);
            continue;
        }

        let section = &doc.last_section;
        assert_eq!((page.w, page.h), (section.page_w, section.page_h));
        assert!(page.body.x >= section.margin_left - 0.5);
        assert!(page.body.right() <= page.w - section.margin_right + 0.5);
        assert!(lines.len() >= 2);
        assert!(next_paragraph.x < first.x);
        assert!(first.x <= page.body.right() + 0.5 && first.top >= page.body.y - 0.5);
        assert!(next_char.top > first.top && (next_char.x - first.x).abs() < 0.5);
        assert!(first.width > first.height);

        let (_, para, start, end, _) = lines[0];
        assert!(end > start + 1);
        let second_line = para.lines[start + 1].start;
        assert!(second_line < text.find('\n').unwrap());
        let second = output.caret(&Pos::body(0, second_line + 1)).unwrap();
        assert!(second.x < first.x - 1.0);
        for (offset, caret) in [(0, first), (2, next_char), (second_line + 1, second)] {
            let hit = output.hit(caret.page, caret.x + caret.width / 2.0, caret.top + 0.2, StoryRef::Body).unwrap();
            assert_eq!(hit.off, offset);
        }
        let below = output.hit(0, next_paragraph.x + next_paragraph.width / 2.0, page.body.bottom() - 2.0, StoryRef::Body).unwrap();
        assert_eq!(below.path, Path::top(1));
    }
}

fn for_each_glyph(draws: &[Draw], centre: Option<(f32, f32, f32)>, visit: &mut impl FnMut(&Draw, Option<(f32, f32, f32)>)) {
    for draw in draws {
        match draw {
            Draw::Turned { items, .. } => for_each_glyph(items, centre, visit),
            Draw::Rotated { cx, cy, spin, items, .. } => for_each_glyph(items, Some((*cx, *cy, spin.deg)), visit),
            Draw::Glyphs { .. } => visit(draw, centre),
            _ => {}
        }
    }
}

#[test]
fn japanese_and_unicode_upright_symbols_rotate_individually() {
    const SYMBOLS: &str = "記号▲△■◆●★☆※①②Ⅳ℃の向き";
    for (content, upright, lying) in [(flowing_text(), JAPANESE, "Vertical"), (format!("{SYMBOLS}\nA1→B"), SYMBOLS, "A1→B")] {
        let doc = vertical(&content, TextDirection::Down);
        let output = render(&doc);
        let drawing = display::page_display(&doc, &output.pages[0], &Default::default());
        let (mut standing, mut sideways) = (String::new(), String::new());
        let mut upright_draws = 0;
        let mut upright_angles = Vec::new();
        for turned in drawing.iter().filter(|draw| matches!(draw, Draw::Turned { .. })) {
            for_each_glyph(std::slice::from_ref(turned), None, &mut |draw, rotation| {
                let Draw::Glyphs { text, .. } = draw else { return };
                if let Some((_, _, angle)) = rotation {
                    upright_draws += 1;
                    upright_angles.push(angle);
                    standing.push_str(text);
                } else {
                    sideways.push_str(text);
                }
            });
        }
        assert_eq!(standing, upright);
        if upright == JAPANESE {
            assert_eq!(upright_draws, JAPANESE.chars().count());
            assert!(upright_angles.iter().all(|&angle| angle == 270.0));
            assert!(sideways.contains(lying));
        } else {
            assert_eq!(sideways.trim(), lying);
        }
    }
    for (sample, upright) in [("■◿☀❶➓①⓿Ⅰ℃№※‰∞⌚⬛😀🀄、ア日", true), ("A1→─▟❨➔⟨≠⬀🠀ー「：＜ｱ§×", false)]
    {
        for character in sample.chars() {
            assert_eq!(display::upright_in_vertical(character), upright, "{character} U+{:04X}", character as u32);
        }
    }
}

#[test]
fn changing_the_section_text_direction_starts_a_new_page() {
    let mut doc = vertical("Horizontal\nVertical", TextDirection::Down);
    doc.last_section.start = SectionStart::Continuous;
    let horizontal = SectionProps { start: SectionStart::Continuous, ..SectionProps::default() };
    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(horizontal));
    let output = render(&doc);
    assert_eq!(output.pages.len(), 2);
    assert_eq!(output.caret(&Pos::body(0, 0)).unwrap().width, 0.0);
    assert!(output.caret(&Pos::body(1, 0)).unwrap().width > 0.0);
}

#[test]
fn hit_test_ignores_a_floating_table_when_the_point_is_outside() {
    let mut doc = vertical("Text", TextDirection::Down);
    let mut table = Table::new(3, 2, 200.0);
    table.props.float = Some(TableFloat {
        h_rel: Anchor::Column,
        v_rel: Anchor::Paragraph,
        x: 150.0,
        dist: [9.0, 0.0, 9.0, 0.0],
        overlap: true,
        ..TableFloat::default()
    });
    doc.insert_block(StoryRef::Body, &Path::top(0), Block::Grid(table)).unwrap();
    let output = render(&doc);
    let page = &output.pages[0];
    assert_eq!(page.float_tables, [Path::top(0)]);
    assert!(hit::page_lines(page, StoryRef::Body).is_empty());
    let cell_area = page
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { rect, .. } => Some(*rect),
            _ => None,
        })
        .reduce(|left, right| left.union(&right))
        .unwrap();
    let lines: Vec<_> = page
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, path, .. } => item.turned_bounds().map(|rect| (path, rect)),
            _ => None,
        })
        .collect();
    assert!(!lines.is_empty());
    let x = cell_area.x + cell_area.w / 2.0;
    let y = cell_area.y + cell_area.h / 2.0;
    let mut checked = 0;
    for point in [
        Point::new(cell_area.x - 12.0, y),
        Point::new(cell_area.right() + 12.0, y),
        Point::new(x, cell_area.y - 12.0),
        Point::new(x, cell_area.bottom() + 12.0),
    ] {
        let squared_distance =
            |rect: &Rect| (point.x - point.x.clamp(rect.x, rect.right())).powi(2) + (point.y - point.y.clamp(rect.y, rect.bottom())).powi(2);
        let nearest = lines.iter().min_by(|left, right| squared_distance(&left.1).total_cmp(&squared_distance(&right.1))).unwrap();
        if page.body.contains(point) && lines.iter().all(|(_, rect)| !rect.expand(2.0).contains(point)) && nearest.0.0.len() > 1 {
            checked += 1;
            assert_eq!(output.hit(0, point.x, point.y, StoryRef::Body).unwrap().path, Path::top(1));
        }
    }
    assert!(checked > 0);
    assert!(output.hit(0, x, y, StoryRef::Body).unwrap().path.0.len() > 1);
}

#[test]
fn proportional_comma_rotates_about_the_centre_of_its_advance() {
    let mut doc = vertical("C、1\n語、で", TextDirection::Down);
    doc.format_range(&Pos::body(0, "C、".len()), &Pos::body(0, "C、1".len()), &|props| props.color = Some(TextColor::explicit(Rgb(0xC0, 0, 0))))
        .unwrap();
    let output = render(&doc);
    let draws = display::page_display(&doc, &output.pages[0], &Default::default());
    let mut count = 0;
    let mut comma: Option<(f32, f32, f32, f32, f32, f32)> = None;
    for_each_glyph(&draws, None, &mut |glyph_draw, rotation| {
        let Draw::Glyphs { text, glyphs, size, face, .. } = glyph_draw else { return };
        if let Some((cx, cy, x, y, advance, em)) = comma.take() {
            let (_, next_x, baseline) = glyphs[0];
            let pen = next_x - advance;
            let optical_shift = 0.05 * em + advance / 2.0;
            for (actual, expected) in [(cx, pen + advance / 2.0), (cy, baseline - 0.38 * em), (x, pen + optical_shift), (y, baseline - optical_shift)]
            {
                assert!((actual - expected).abs() < 0.01, "actual {actual} expected {expected}");
            }
        }
        if text == "、" {
            count += 1;
            let &[(glyph_id, x, y)] = glyphs.as_slice() else { panic!("ideographic comma is one glyph") };
            let (cx, cy, _) = rotation.expect("the comma is upright");
            let advance = face.advance(glyph_id) as f32 * size / face.upem as f32;
            assert!(advance > 0.0 && advance < size * 0.9);
            comma = Some((cx, cy, x, y, advance, *size));
        }
    });
    assert_eq!(count, 2);
    assert!(comma.is_none());
}

#[test]
fn adjacent_vertical_columns_keep_the_logical_caret_position() {
    let doc = vertical("abc\ndef\nghi", TextDirection::Down);
    let output = render(&doc);
    let middle = Pos::body(1, 1);
    assert_eq!(output.turn_at(&middle, 0), Some(TextDirection::Down));
    let (after, goal) = output.turned_line(&middle, None, true, 0).unwrap();
    let (before, _) = output.turned_line(&middle, Some(goal), false, 0).unwrap();
    assert_eq!(after, Pos::body(2, 1));
    assert_eq!(before, Pos::body(0, 1));
    assert!(output.turned_line(&Pos::body(2, 0), None, true, 0).is_none());
    assert_eq!(render(&Document::from_text("abc")).turn_at(&Pos::body(0, 0), 0), None);
}

fn paragraph_blocks(texts: &[&str]) -> Vec<Arc<Block>> {
    texts.iter().map(|text| para_block(Paragraph::with_text(text, Default::default()))).collect()
}

fn table_position(cell: u32, para: u32) -> Pos {
    Pos::new(StoryRef::Body, Path(vec![1, 0, cell, para]), 1)
}

fn assert_steps_between(output: &DocLayout, start: &Pos, end: &Pos, page: usize) {
    let (after, goal) = output.turned_line(start, None, true, page).unwrap();
    assert_eq!(&after, end);
    let (before, _) = output.turned_line(end, Some(goal), false, page).unwrap();
    assert_eq!(&before, start);
    assert!(output.turned_line(start, None, false, page).is_none());
    assert!(output.turned_line(end, None, true, page).is_none());
}

#[test]
fn navigation_stays_in_its_table_cell_on_ordinary_and_repeated_rows() {
    for repeat in [false, true] {
        let mut doc = Document::from_text("Before table");
        let mut table = Table::new(if repeat { 80 } else { 1 }, if repeat { 2 } else { 3 }, 468.0);
        table.rows[0].props.header = repeat;
        let active_cell = usize::from(!repeat);
        for (index, cell) in table.rows[0].cells.iter_mut().enumerate() {
            cell.props.text_direction = TextDirection::Down;
            cell.blocks = paragraph_blocks(if index == active_cell { &["abc", "def"] } else { &["xyz"] });
        }
        doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
        let output = render(&doc);
        let begin = table_position(active_cell as u32, 0);
        let end = table_position(active_cell as u32, 1);
        if repeat {
            assert!(output.pages.len() >= 2);
            for (page, layout) in output.pages.iter().take(2).enumerate() {
                for position in [&begin, &end] {
                    assert!(text_items(&layout.items).any(|(path, _, _, _, turn)| path == &position.path && turn == TextDirection::Down));
                }
                assert_steps_between(&output, &begin, &end, page);
            }
        } else {
            assert_steps_between(&output, &begin, &end, 0);
            for cell in [0, 2] {
                for direction in [false, true] {
                    assert!(output.turned_line(&table_position(cell, 0), None, direction, 0).is_none());
                }
            }
        }
    }
}

#[test]
fn moving_between_body_pages_works_between_and_within_paragraphs() {
    for single_paragraph in [false, true] {
        let doc = if single_paragraph {
            let text = ["column"; 110].join(&LINE_BREAK.to_string());
            let mut doc = Document::new();
            doc.body = paragraph_blocks(&[&text]);
            doc.last_section.text_direction = TextDirection::Down;
            doc
        } else {
            let paragraphs = (0..60).map(|index| format!("col{index:02}")).collect::<Vec<_>>();
            vertical(&paragraphs.join("\n"), TextDirection::Down)
        };
        let output = render(&doc);
        assert!(output.pages.len() >= 2);
        let (out_path, out_para, _, out_end, _) = text_items(&output.pages[0].items).next_back().unwrap();
        let (in_path, in_para, in_start, _, _) = text_items(&output.pages[1].items).next().unwrap();
        let (before, expected) = if single_paragraph {
            assert_eq!(out_path, &Path::top(0));
            assert_eq!(in_path, out_path);
            assert_eq!(out_end, in_start);
            (Pos::body(0, out_para.lines[out_end - 1].start + 1), Pos::body(0, in_para.lines[in_start].start + 1))
        } else {
            assert_eq!(in_path.last(), out_path.last() + 1);
            (Pos::body(out_path.last(), 2), Pos::body(in_path.last(), 2))
        };
        let (after, goal) = output.turned_line(&before, None, true, 0).unwrap();
        assert_eq!(after, expected);
        assert_eq!(output.caret_on(&after, 1).unwrap().page, 1);
        assert_eq!(output.turned_line(&after, Some(goal), false, 1).unwrap().0, before);
    }
}

#[test]
fn navigation_does_not_enter_the_copy_of_a_header_text_box_on_another_page() {
    let text = (0..200).map(|i| format!("line{i:03}")).collect::<Vec<_>>().join("\n");
    let mut doc = Document::from_text(&text);
    let boxed = doc.add_part(PartKind::TextBox, paragraph_blocks(&["ab", "cd"]));
    doc.parts.get_mut(&boxed).unwrap().body = TextBody { vert: TextVert::Vert, ..TextBody::default() };
    let shape = super::text_box_shape((100.0, 100.0), boxed);
    let mut heading = Paragraph::with_text("Header", Default::default());
    heading.insert_object(6, shape, &Default::default()).unwrap();
    let header = doc.add_part(PartKind::Header, vec![para_block(heading)]);
    doc.last_section.headers.default = Some(header);
    let output = render(&doc);
    assert!(output.pages.len() >= 4);
    let at = |index| Pos::new(StoryRef::part(boxed), Path::top(index), 1);
    for page in 1..3 {
        assert_steps_between(&output, &at(0), &at(1), page);
    }
}
