use super::*;
use skaf_docs_model::section::{Columns, LineNumbering};
use skaf_docs_model::{CharProps, Rgb, Style, StyleKind, TextColor};

fn decorations(page: &Page) -> impl Iterator<Item = (&ParaLayout, f32)> {
    page.items.iter().filter_map(|item| match item {
        Placed::Lines { story, para, x, .. } if *story == DECOR_STORY => Some((para.as_ref(), *x)),
        _ => None,
    })
}

fn numbering_doc(text: &str) -> Document {
    let mut doc = Document::from_text(text);
    doc.last_section.line_numbers = Some(LineNumbering::default());
    doc
}

#[test]
fn numbering_accepts_maximum_counter_starts_and_skips_a_closing_page_breaks_mark() {
    crate::test_fonts();
    let mut doc = numbering_doc("One\nTwo\nThree");
    for block in 0..3 {
        doc.para_mut(StoryRef::Body, &Path::top(block)).unwrap().props.page_break_before = Some(true);
    }
    doc.last_section.page_num_start = Some(u32::MAX);
    doc.last_section.line_numbers.as_mut().unwrap().start = u32::MAX;
    assert!(lay(&doc).pages.len() >= 3);

    let doc = numbering_doc("Text\u{000c}\nNext");
    assert!(lay(&doc).pages.iter().map(|page| decorations(page).count()).eq([1, 1]));
}

#[test]
fn line_numbers_resolve_defaults_and_the_builtin_style_in_localized_documents() {
    let mut doc = numbering_doc("One\nTwo\nThree");
    Arc::make_mut(&mut doc.styles).default_chr.size = Some(12.0);
    let runs = |doc: &Document| {
        decorations(&lay(doc).pages[0])
            .map(|(paragraph, _)| {
                let style = &paragraph.styles[0];
                (style.size, style.rc.color)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(runs(&doc), [(12.0, TextColor::Auto); 3]);
    let color = TextColor::explicit(Rgb(192, 0, 0));
    for (id, name) in [("LineNumber", "line number"), ("Zeilennummer", "Line Number")] {
        let mut custom = doc.clone();
        Arc::make_mut(&mut custom.styles).upsert(Style {
            id: id.into(),
            name: name.into(),
            kind: StyleKind::Character,
            chr: CharProps { size: Some(8.0), color: Some(color), ..Default::default() },
            ..Default::default()
        });
        assert_eq!(runs(&custom), [(8.0, color); 3], "{id}");
    }
}

#[test]
fn numbered_lines_use_the_left_edge_of_their_own_column() {
    crate::test_fonts();
    let mut doc = numbering_doc(&(1..=120).map(|i| format!("Line {i}")).collect::<Vec<_>>().join("\n"));
    let gap = 36.0;
    let section = &mut doc.last_section;
    section.columns = Columns { count: 2, space: gap, separator: false, widths: Vec::new() };
    let first = section.margin_left;
    let second = first + section.gutter + (section.text_width() - gap) / 2.0 + gap;
    let view = lay(&doc);
    let page = &view.pages[0];
    let second_column = page
        .items
        .iter()
        .filter(|item| {
            matches!(
                item, Placed::Lines { story: StoryRef::Body, x, .. } if (x - second).abs() < 0.5
            )
        })
        .count();
    assert!(second_column > 0);
    let mut counts = [0, 0];
    for (paragraph, x) in decorations(page) {
        let right = x + paragraph.lines[0].xs.last().unwrap();
        let index = usize::from(right > first + 1.0);
        counts[index] += 1;
        let margin = [first, second][index];
        assert!((right - (margin - 18.0)).abs() < 0.5, "{right} vs {margin}");
    }
    assert!(counts[0] > 0);
    assert_eq!(counts[1], second_column);
}

#[test]
fn numbering_ignores_lines_in_text_boxes_and_draws_page_borders() {
    crate::test_fonts();
    let mut doc = numbering_doc("One\nTwo\nThree");
    doc.last_section.page_borders = Some(Borders::box_(Border::single(1.0)));
    let id = text_box_at(&mut doc, &Pos::body(2, 5), "Inside the box", 144.0, 72.0, Default::default());
    let view = lay(&doc);
    let page = &view.pages[0];
    assert_eq!(decorations(page).count(), 3);
    assert!(page.items.iter().filter(|item| matches!(item, Placed::Rule { .. })).count() >= 4);
    assert!(view.caret(&Pos::new(StoryRef::part(id), Path::top(0), 0)).is_some());
}
