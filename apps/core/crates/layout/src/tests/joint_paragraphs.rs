use super::*;
use document::{
    ListKind,
    para::{Anchor, Float, Wrap},
    props::NumRef,
    section::{PageVAlign, SectionStart},
};

fn hide_separator(doc: &mut Document, index: usize) {
    doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().mark.hidden = Some(true);
}

fn number(doc: &mut Document, entries: impl IntoIterator<Item = usize>) {
    let num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
    for entry in entries {
        para_props(doc, entry).numbering = Some(NumRef::new(num, 0));
    }
}

fn contain_paragraphs(doc: &mut Document, suppress_outer_border: bool) {
    let mut table = Table::new(1, 1, 400.);
    if suppress_outer_border {
        table.props.borders = Some(Borders::all(Border { style: BorderStyle::None, color: None, metrics: From::from((0., 0.)) }));
    }
    table.rows[0].cells[0].blocks = std::mem::take(&mut doc.body);
    doc.body.push(Arc::new(Block::Grid(table)));
}

#[derive(Debug)]
struct Fragment {
    line_y: f32,
    text_start: f32,
    text_end: f32,
    label: Option<String>,
}

fn fragments(layout: &DocLayout) -> Vec<Fragment> {
    layout
        .pages
        .iter()
        .flat_map(|p| &p.items)
        .filter_map(|piece| match piece {
            Placed::Lines { para, x, y, l0, l1, story: StoryRef::Body, .. } => Some(Fragment {
                line_y: *y,
                text_start: x + para.x_of(*l0, 0)?,
                text_end: x + para.x_of(l1.checked_sub(1)?, para.text_len)?,
                label: para.label.as_ref().map(|label| label.text.clone()),
            }),
            _ => None,
        })
        .collect()
}

fn close(a: f32, b: f32, tolerance: f32) {
    assert!((a - b).abs() < tolerance, "{a} vs {b}");
}

#[test]
fn hidden_mark_chains_share_a_line_without_drawing_the_following_number() {
    crate::test_fonts();
    let model = |paragraphs: &str, hidden: &[usize], cell: bool| {
        let mut doc = Document::from_text(paragraphs);
        let len = doc.body.len();
        number(&mut doc, 0..len);
        for &index in hidden {
            hide_separator(&mut doc, index);
        }
        if cell {
            contain_paragraphs(&mut doc, false);
        }
        doc
    };
    for cell in [false, true] {
        let normal = fragments(&lay(&model("Gate\nPlatform", &[], cell)));
        for (text, hidden, labels, joined) in [
            ("Gate\nOffice\nPlatform", &[0][..], vec![Some("1."), None, Some("3.")], Some(1)),
            ("Gate\n\nPlatform", &[0][..], vec![Some("1."), None, Some("3.")], None),
            ("Gate\n\nOffice\nPlatform", &[0, 1][..], vec![Some("1."), None, None, Some("4.")], Some(2)),
        ] {
            let view = lay(&model(text, hidden, cell));
            let runs = fragments(&view);
            assert_eq!(runs.iter().map(|part| part.label.as_deref()).collect::<Vec<_>>(), labels);
            if let Some(joined) = joined {
                close(runs[joined].line_y, runs[0].line_y, 0.01);
                if joined == 1 {
                    close(runs[joined].text_start, runs[0].text_end, 0.5);
                }
            }
            if runs.len() == 3 {
                close(runs[2].line_y, normal[1].line_y, 0.01);
            }
        }
        let joined = model("Gate\nOffice\nPlatform", &[0], cell);
        let shown = layout(&joined, &mut LayoutCache::new(), &LayoutOptions { show_hidden: true, ..Default::default() });
        let elements = fragments(&shown);
        assert_eq!(elements.iter().map(|part| part.label.as_deref()).collect::<Vec<_>>(), [Some("1."), Some("2."), Some("3.")]);
        assert!(elements[1].line_y > elements[0].line_y + 5.0);
    }
    let view = lay(&model("Gate\nOffice\nPlatform", &[0], false));
    let in_second = view.caret(&Pos::body(1, 2)).unwrap();
    let hit = view.hit(in_second.page, in_second.x + 0.5, in_second.top + in_second.height * 0.5, StoryRef::Body).unwrap();
    assert_eq!(hit.path, Path::top(1));
}

#[test]
fn a_joined_heading_aligns_baselines_and_never_joins_an_anchored_text_box_story() {
    crate::test_fonts();
    let continuation = "Freight bound for the coast goes through the harbor and across the river. ".repeat(3);
    let mut doc = Document::from_text(&format!("Loading\n{continuation}"));
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, "Loading".len()), &|style| style.size = Some(18.)).unwrap();
    hide_separator(&mut doc, 0);
    let view = lay(&doc);
    let locate = |block| {
        view.pages[0]
            .items
            .iter()
            .filter_map(move |item| match item {
                Placed::Lines { path, para, x, y, l0, l1, .. } if *path == Path::top(block) => Some((*x, *y, *l0, *l1, para)),
                _ => None,
            })
            .flat_map(|(x, y, begin, end, para)| {
                let origin = y - para.lines[begin].top;
                (begin..end).map(move |index| {
                    let line = &para.lines[index];
                    (origin + line.baseline, x + para.x_of(index, line.start).unwrap(), origin + line.top)
                })
            })
            .collect::<Vec<_>>()
    };
    let heading = locate(0)[0];
    let body = locate(1);
    assert!(body.len() >= 2);
    close(body[0].0, heading.0, 0.01);
    assert!(body[0].1 > 100.);
    close(body[1].1, 72., 0.5);
    assert!(body[1].2 > heading.0);

    let mut with_box = Document::from_text("Gate\nOffice");
    hide_separator(&mut with_box, 0);
    let float = Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 200., y: 100., ..Default::default() };
    text_box(&mut with_box, 0, "Board", 100., 40., float);
    let result = lay(&with_box);
    let body = fragments(&result);
    close(body[0].line_y, body[1].line_y, 0.01);
    close(body[0].text_end, body[1].text_start, 0.5);
}

#[test]
fn joined_list_items_restore_the_number_on_page_breaks_but_not_on_wrapped_lines() {
    crate::test_fonts();
    let page_number = |view: &DocLayout, block| {
        view.pages.iter().enumerate().find_map(|(index, page)| {
            page.items.iter().find_map(|item| match item {
                Placed::Lines { path, para, l0: 0, .. } if *path == Path::top(block) => {
                    Some((index, para.label.as_ref().map(|label| label.text.clone())))
                }
                _ => None,
            })
        })
    };
    let moved = (20..80).find_map(|count| {
        let text = format!("{}Dock\n{}", "Reports\n".repeat(count), "Cargo ".repeat(60));
        let mut doc = Document::from_text(&text);
        number(&mut doc, [count, count + 1]);
        hide_separator(&mut doc, count);
        para_props(&mut doc, count + 1).keep_lines = Some(true);
        let view = lay(&doc);
        match (page_number(&view, count), page_number(&view, count + 1)) {
            (Some((0, first)), Some((1, following))) => Some((count, first, following, view)),
            _ => None,
        }
    });
    let (start, above, below, view) = moved.expect("filler sweep must move the next item");
    assert_eq!(above.as_deref(), Some("1."));
    assert_eq!(below.as_deref(), Some("2."));
    let before = view.caret(&Pos::body(start, 0)).unwrap();
    let after = view.caret(&Pos::body(start + 1, 0)).unwrap();
    assert_eq!(after.page, 1);
    close(before.x, after.x, 0.5);

    let wraps = (20..200).find_map(|count| {
        let lead = vec!["nn"; count].join(" ");
        let mut doc = Document::from_text(&format!("{lead}\nDestinationsapproach east"));
        number(&mut doc, [0, 1]);
        hide_separator(&mut doc, 0);
        let view = lay(&doc);
        let end = view.caret(&Pos::body(0, lead.len())).unwrap();
        let next = view.caret(&Pos::body(1, 0)).unwrap();
        ((next.top - end.top).abs() >= 0.5).then_some((view, end, next))
    });
    let (view, end, next) = wraps.expect("one case wraps the first joined word");
    assert!(next.top > end.top);
    close(next.x, view.caret(&Pos::body(0, 0)).unwrap().x, 0.5);
    assert_eq!(page_number(&view, 1).map(|(_, label)| label), Some(None));
}

#[test]
fn shared_lines_are_single_rows_for_line_numbers_alignment_and_indents() {
    crate::test_fonts();
    let mut doc = Document::from_text("Schedule\nGate\nOffice\nConclusion");
    for index in 0..4 {
        let props = para_props(&mut doc, index);
        props.space_before = Some(0.);
        props.space_after = Some(0.);
    }
    hide_separator(&mut doc, 1);
    doc.last_section.line_numbers = Some(Default::default());
    let top = lay(&doc);
    let numbers = top.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { story, y, .. } if *story == DECOR_STORY => Some(*y),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(numbers.len(), 3);
    assert!(numbers.windows(2).all(|pair| pair[1] > pair[0] + 5.));
    doc.last_section.line_numbers = None;
    doc.last_section.valign = PageVAlign::Justify;
    let justify = lay(&doc);
    let inspect = |index| justify.caret(&Pos::body(index, 0)).unwrap().top;
    close(inspect(1), inspect(2), 0.01);
    let first = inspect(1) - inspect(0);
    assert!(first > 100.);
    close(first, inspect(3) - inspect(1), 0.05);

    let mut hang = Document::from_text("Gate\nh i j");
    hide_separator(&mut hang, 0);
    let props = para_props(&mut hang, 1);
    props.indent_left = Some(0.);
    props.indent_first = Some(-36.);
    let result = lay(&hang);
    let (end, next) = (result.caret(&Pos::body(0, 4)).unwrap(), result.caret(&Pos::body(1, 0)).unwrap());
    close(end.top, next.top, 0.01);
    assert!(next.x >= end.x - 0.01);
}

#[test]
fn a_closing_section_mark_hides_its_fills_and_rules_without_erasing_the_previous_border() {
    crate::test_fonts();
    let tone = Rgb(0xff, 0xc0, 0);
    let line = Some(Border { color: Some(tone), ..Border::single(3.) });
    let edges = Some(Borders { outer: [line, None, line, None], ..Default::default() });
    let counts = |view: &DocLayout| {
        view.pages[0].items.iter().fold((0, 0), |(fills, rules), item| match item {
            Placed::Fill { color, .. } if *color == tone => (fills + 1, rules),
            Placed::Rule { border, .. } if border.color == Some(tone) => (fills, rules + 1),
            _ => (fills, rules),
        })
    };
    for (text, closes, start, paints) in [
        ("", true, SectionStart::Continuous, false),
        ("", true, SectionStart::NextPage, false),
        ("Open", true, SectionStart::Continuous, true),
        ("", false, SectionStart::Continuous, true),
    ] {
        let mut doc = Document::from_text(&format!("Manifest\nEntries\n{text}\nSummary"));
        let mark = doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap();
        mark.props.borders = edges;
        mark.props.shading = Some(tone);
        if closes {
            mark.section = Some(Box::default());
        }
        doc.last_section.start = start;
        let (fill, line) = counts(&lay(&doc));
        assert_eq!((fill > 0, line > 0), (paints, paints), "{start:?} {closes} '{text}'");
    }

    let mut doc = Document::from_text("Manifest\nSector\n\nSummary");
    for block in [1, 2] {
        para_props(&mut doc, block).borders = edges;
    }
    doc.para_mut(StoryRef::Body, &Path::top(2)).unwrap().section = Some(Box::default());
    assert_eq!(counts(&lay(&doc)).1, 2);
}

struct Painted {
    top: f32,
    bottom: f32,
    after: f32,
    shaded: Vec<Rect>,
    lines: Vec<(f32, f32)>,
}

fn joint_paint(in_cell: bool, wrapped: bool, owner: usize, border: bool, shading: bool) -> Painted {
    let continuation = if wrapped { format!("Details {}", "freight ".repeat(30)) } else { String::from("Details") };
    let mut doc = Document::from_text(&format!("Cargo\n{continuation}\nSummary"));
    hide_separator(&mut doc, 0);
    let yellow = Rgb(0xff, 0xff, 0);
    let props = para_props(&mut doc, owner);
    props.borders = border.then(|| Borders::all(Border::single(1.5).with_spacing(1.)));
    props.shading = shading.then_some(yellow);
    if in_cell {
        contain_paragraphs(&mut doc, true);
    }
    let view = lay(&doc);

    let caret = |index| {
        let path = if in_cell { Path(vec![0, 0, 0, index]) } else { Path::top(index as usize) };
        view.caret(&Pos::new(StoryRef::Body, path, 0)).unwrap()
    };
    let first = caret(0);
    let mut placed = Painted { top: first.top, bottom: first.top + first.height, after: caret(2).top, shaded: Vec::new(), lines: Vec::new() };
    for item in &view.pages[0].items {
        match item {
            Placed::Fill { rect, color } if *color == yellow => placed.shaded.push(*rect),
            Placed::Rule { y0, y1, border, .. } if border.metrics.width == 1.5 => placed.lines.push((*y0, *y1)),
            _ => {}
        }
    }
    placed
}

#[test]
fn paragraph_paint_belongs_to_the_origin_of_a_shared_line() {
    crate::test_fonts();
    for table in [true, false] {
        let original = joint_paint(table, false, 0, false, false);

        for (border, shading) in [(true, false), (false, true)] {
            let fits = joint_paint(table, false, 1, border, shading);
            assert!(fits.lines.is_empty() && fits.shaded.is_empty());
            close(fits.top, original.top, 0.01);
            close(fits.after, original.after, 0.01);

            let extended = joint_paint(table, true, 1, border, shading);
            if border {
                close(extended.top, original.top, 0.01);
                assert_eq!(extended.lines.iter().filter(|(a, b)| a == b).count(), 1);
                assert!(extended.lines.iter().all(|(a, b)| a.min(*b) >= extended.bottom - 0.01));
            } else {
                assert_eq!(extended.shaded.len(), 1);
                assert!(extended.shaded[0].y >= extended.bottom - 0.01);
            }

            let first = joint_paint(table, false, 0, border, shading);
            if border {
                let lower = first.lines.iter().filter(|(a, b)| a == b).map(|(y, _)| *y).reduce(f32::max).unwrap();
                assert!(lower > original.bottom);
                assert!(first.after >= lower + 0.75 - 0.01);
            } else {
                assert_eq!(first.shaded.len(), 1);
                let background = first.shaded[0];
                assert!(background.y <= first.top + 0.01 && background.bottom() >= first.bottom - 0.01);
            }
        }
    }
}

#[test]
fn joined_paragraphs_reuse_warm_cache_and_keep_the_active_typing_revision() {
    crate::test_fonts();
    let misspellings = "helo wrld";
    let mut doc = Document::from_text(&format!("Cargo\n{misspellings}\nManifest"));
    hide_separator(&mut doc, 0);
    let revision = doc.para(StoryRef::Body, &Path::top(1)).unwrap().rev;
    let marked = |layout: &DocLayout| {
        layout.pages[0]
            .items
            .iter()
            .filter_map(|item| match item {
                Placed::Lines { para, path, .. } if *path == Path::top(1) => Some(&para.issues),
                _ => None,
            })
            .flatten()
            .filter(|(_, _, grammar)| !grammar)
            .map(|&(start, end, _)| &misspellings[start..end])
            .collect::<Vec<_>>()
    };
    let options = LayoutOptions { proofing: true, ..Default::default() };
    let mut cache = LayoutCache::new();
    let first = layout(&doc, &mut cache, &options);
    assert_eq!(marked(&first), ["helo", "wrld"]);
    close(first.caret(&Pos::body(0, 5)).unwrap().top, first.caret(&Pos::body(1, 0)).unwrap().top, 0.01);
    let missed = cache.misses;
    assert_eq!(marked(&layout(&doc, &mut cache, &options)), ["helo", "wrld"]);
    assert_eq!(cache.misses, missed);
    let edit = LayoutOptions { typing_word: Some(TypingWord::new(revision, 5..9)), ..options };
    assert_eq!(marked(&layout(&doc, &mut cache, &edit)), ["helo"]);
}
