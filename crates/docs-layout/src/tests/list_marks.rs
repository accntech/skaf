use super::*;
use skaf_docs_model::{
    ListKind, Revision, RevisionKind, SectionProps,
    props::NumRef,
    section::{NumFormat, SectionStart},
};

fn new_list(doc: &mut Document, kind: ListKind) -> NumRef {
    let num = Arc::make_mut(&mut doc.numbering).add_list(kind);
    NumRef::new(num, 0)
}

fn apply_list(doc: &mut Document, items: impl IntoIterator<Item = usize>, number: NumRef) {
    for index in items {
        doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.numbering = Some(number);
    }
}

fn location_labels(view: &DocLayout) -> Vec<(usize, Option<&str>, f32)> {
    view.pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|placed| match placed {
            Placed::Lines { path, para, y, .. } => Some((path.0[0] as usize, para.label.as_ref().map(|label| label.text.as_str()), *y)),
            _ => None,
        })
        .collect()
}

fn close(actual: f32, expected: f32, tolerance: f32) {
    assert!((actual - expected).abs() < tolerance, "{actual} vs {expected}");
}

#[test]
fn ordered_and_literal_labels_position_text_at_the_authored_indent() {
    crate::test_fonts();
    let mut list = Document::from_text("Departure\nArrival\nReturn");
    let id = new_list(&mut list, ListKind::Numbered);
    apply_list(&mut list, 0..3, id);
    let positions = lay(&list);
    assert_eq!(labels(&positions), ["1.", "2.", "3."]);
    close(positions.caret(&Pos::body(0, 0)).unwrap().x, 108., 0.5);

    for (literal, indent, hanging, expected) in [("ARRIVAL:", 72., 72., 144.), ("", 72., 72., 144.), ("", 0., 0., 72.), ("", 50., 0., 122.)] {
        let mut doc = Document::from_text("A");
        let id = new_list(&mut doc, ListKind::Numbered);
        let lists = Arc::make_mut(&mut doc.numbering);
        let abstract_id = lists.num(id.num()).unwrap().abstract_id;
        let level = &mut lists.abstracts.iter_mut().find(|template| template.id == abstract_id).unwrap().levels[0];
        (level.format, level.text, level.indent, level.hanging) = (NumFormat::None, literal.into(), indent, hanging);
        apply_list(&mut doc, [0], id);
        let geometry = lay(&doc);
        assert_eq!(labels(&geometry), [literal]);
        close(geometry.caret(&Pos::body(0, 0)).unwrap().x, expected, 0.5);
    }
}

#[test]
fn shaping_a_list_label_uses_the_same_advance_with_character_kerning_on_or_off() {
    crate::test_fonts();
    let font = |kerning| {
        let mut doc = Document::from_text("Platform");
        let mut levels = skaf_docs_model::numbering::levels_for(ListKind::Numbered);
        levels[0].text = "AVA To WA %1.".into();
        let num = Arc::make_mut(&mut doc.numbering).try_add_levels(None, levels).unwrap();
        apply_list(&mut doc, [0], NumRef::new(num, 0));
        Arc::make_mut(&mut doc.styles).default_chr.kern = Some(kerning);
        lay(&doc).pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { para, .. } => para.label.as_ref().map(|value| value.width),
                _ => None,
            })
            .unwrap()
    };
    close(font(0.), font(1.), 0.01);
}

#[test]
fn restart_after_section_break_applies_to_normal_and_balanced_sections() {
    crate::test_fonts();
    for (reset, columns, count, break_at, want) in [
        (true, 1, 4, 1, vec!["1.", "2.", "1.", "2."]),
        (false, 1, 4, 1, vec!["1.", "2.", "3.", "4."]),
        (true, 2, 5, 2, vec!["1.", "2.", "3.", "1.", "2."]),
    ] {
        let source = ["Oak", "Ash", "Elm", "Beech", "Larch"][..count].join("\n");
        let mut doc = Document::from_text(&source);
        let id = new_list(&mut doc, ListKind::Numbered);
        let lists = Arc::make_mut(&mut doc.numbering);
        let abstract_id = lists.num(id.num()).unwrap().abstract_id;
        lists.abstracts.iter_mut().find(|template| template.id == abstract_id).unwrap().restart_after_section_break = reset;
        apply_list(&mut doc, 0..count, id);
        let mut section = SectionProps::default();
        section.columns.count = columns;
        doc.para_mut(StoryRef::Body, &Path::top(break_at)).unwrap().section = Some(Box::new(section));
        if columns == 2 {
            doc.last_section.start = SectionStart::Continuous;
        }
        let model = lay(&doc);
        assert_eq!(labels(&model), want, "{reset} {columns}");
    }
}

#[test]
fn list_counts_include_break_only_and_hidden_items_without_drawing_them() {
    crate::test_fonts();
    for (kind, expected) in [
        (ListKind::Numbered, [Some("1."), None, Some("3."), Some("4."), Some("5.")]),
        (ListKind::Bullet, [Some("•"), None, Some("•"), Some("•"), Some("•")]),
    ] {
        let mut doc = Document::from_text("Arrival\n\u{c}\nDeparture\n\nAfter");
        let id = new_list(&mut doc, kind);
        apply_list(&mut doc, 0..5, id);
        let result = lay(&doc);
        let rendered = location_labels(&result);
        assert_eq!(rendered.iter().map(|&(i, label, _)| (i, label)).collect::<Vec<_>>(), expected.into_iter().enumerate().collect::<Vec<_>>());
    }

    let body = |hidden: Option<&str>, table| {
        let paragraphs = hidden.map_or_else(|| "Dock\nGate\nPlatform".into(), |word| format!("Dock\n{word}\nGate\nPlatform"));
        let mut doc = Document::from_text(&paragraphs);
        let id = new_list(&mut doc, ListKind::Numbered);
        let total = doc.body.len();
        apply_list(&mut doc, 0..total, id);
        if let Some(text) = hidden {
            if !text.is_empty() {
                doc.format_range(&Pos::body(1, 0), &Pos::body(1, text.len()), &|props| props.hidden = Some(true)).unwrap();
            }
            doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().mark.hidden = Some(true);
        }
        if table {
            let mut grid = Table::new(1, 1, 400.0);
            grid.rows[0].cells[0].blocks = std::mem::take(&mut doc.body);
            doc.body.push(Arc::new(Block::Grid(grid)));
        }
        doc
    };
    for table in [true, false] {
        let regular = lay(&body(None, table));
        let expected_top = location_labels(&regular)[1].2;
        for label in ["", "Closed"] {
            for show_hidden in [false, true] {
                let doc = body(Some(label), table);
                let view = layout(&doc, &mut LayoutCache::new(), &LayoutOptions { show_hidden, ..Default::default() });
                let rows = location_labels(&view);
                let desired = if show_hidden { Some("2.") } else { None };
                assert_eq!(rows.iter().map(|&(_, text, _)| text).collect::<Vec<_>>(), [Some("1."), desired, Some("3."), Some("4.")]);
                if show_hidden {
                    assert!(rows[2].2 > expected_top + 5.);
                } else {
                    close(rows[2].2, expected_top, 0.01);
                }
            }
        }
    }
}

fn glyphs_in<'a>(draw: &'a [display::Draw], matching: &str) -> Option<&'a display::Draw> {
    draw.iter().find(|item| matches!(item, display::Draw::Glyphs { text, .. } if text.contains(matching)))
}

fn glyph_start(draw: &[display::Draw], matching: &str) -> (Rgb, f32) {
    match glyphs_in(draw, matching).unwrap_or_else(|| panic!("missing glyph run for {matching}")) {
        display::Draw::Glyphs { color, glyphs, .. } => (*color, glyphs.first().unwrap().1),
        _ => unreachable!(),
    }
}

fn line_through(draw: &[display::Draw], at: f32) -> bool {
    draw.iter().any(|item| match item {
        display::Draw::Line { x0, x1, y0, y1, .. } => (y1 - y0).abs() < 0.01 && *x0 <= at + 0.01 && *x1 > at + 1.0,
        _ => false,
    })
}

fn ids(item: &display::Draw) -> Vec<u32> {
    match item {
        display::Draw::Glyphs { glyphs, .. } => glyphs.iter().map(|glyph| glyph.0).collect(),
        _ => unreachable!(),
    }
}

#[test]
fn deleted_list_labels_follow_every_text_revision_display_style() {
    crate::test_fonts();
    let heading = "Outbound freight";
    let mut fresh = Document::from_text(&format!("Summary\n{heading}\nNotes"));
    let list = new_list(&mut fresh, ListKind::Numbered);
    apply_list(&mut fresh, [1], list);
    let plain = LayoutOptions::default();
    let display_plain = display::DisplayOptions { markup: false, ..Default::default() };
    let base_layout = layout(&fresh, &mut LayoutCache::new(), &plain);
    assert!(glyphs_in(&display::page_display(&fresh, &base_layout.pages[0], &display_plain), "1.").is_some());

    let mut joined = fresh.clone();
    joined.revisions.push(Revision { kind: RevisionKind::Delete, author: "Jo".into(), move_name: None, timing: From::from((String::new(), None)) });
    joined.para_mut(StoryRef::Body, &Path::top(1)).unwrap().mark.del = Some(0);
    let joined_view = lay(&joined);
    for markup in [false, true] {
        let visible = display::page_display(&joined, &joined_view.pages[0], &display::DisplayOptions { markup, ..Default::default() });
        let label = glyph_start(&visible, "1.");
        assert_eq!(label.0, glyph_start(&visible, "Outbound").0, "{markup}");
        assert!(!line_through(&visible, label.1), "{markup}");
    }

    let mut deleted = joined;
    deleted.format_range(&Pos::body(1, 0), &Pos::body(1, heading.len()), &|props| props.del = Some(0)).unwrap();
    let deleted_view = lay(&deleted);
    let paint = |doc: &Document, options: &display::DisplayOptions| display::page_display(doc, &deleted_view.pages[0], options);
    let marked = paint(&deleted, &display::DisplayOptions { markup: true, ..Default::default() });
    let (color, x) = glyph_start(&marked, "1.");
    assert_eq!(color, glyph_start(&marked, "Outbound").0);
    assert!(line_through(&marked, x));

    let decorate = |effect| {
        let mut options = display::DisplayOptions { markup: true, ..Default::default() };
        options.revisions.deletion.mark = effect;
        paint(&deleted, &options)
    };
    let caret = decorate(display::DeleteMark::Caret);
    assert!(glyphs_in(&caret, "1.").is_none());
    assert!(caret.iter().any(|item| matches!(item, display::Draw::Line { x1, .. } if (*x1 - x).abs() < 0.01)));
    let bold = decorate(display::DeleteMark::Bold);
    assert!(matches!(glyphs_in(&bold, "1."), Some(display::Draw::Glyphs { synth_bold: true, .. })));
    let hashes = decorate(display::DeleteMark::Hash);
    let hashed = ids(glyphs_in(&hashes, "1.").unwrap());
    let original = ids(glyphs_in(&marked, "1.").unwrap());
    assert_eq!(hashed.len(), original.len());
    assert!(hashed.windows(2).all(|pair| pair[0] == pair[1]) && hashed != original);
    assert!(!line_through(&decorate(display::DeleteMark::ColorOnly), x));
    assert!(glyphs_in(&decorate(display::DeleteMark::Hidden), "1.").is_none());
    let mut disabled = display::DisplayOptions { markup: true, ..Default::default() };
    disabled.revisions.insertions_deletions = false;
    assert!(glyphs_in(&paint(&deleted, &disabled), "1.").is_none());
    let plain = paint(&deleted, &display_plain);
    for omitted in ["Outbound", "1."] {
        assert!(glyphs_in(&plain, omitted).is_none());
    }

    deleted.revisions[0].move_name = Some("transferred".into());
    let mut moved = display::DisplayOptions { markup: true, ..Default::default() };
    moved.revisions.departure.mark = display::DeleteMark::None;
    let drawn = paint(&deleted, &moved);
    assert_eq!(glyph_start(&drawn, "1.").0, glyph_start(&drawn, "Outbound").0);
    assert!(!line_through(&drawn, x));
}
fn set_level(doc: &mut Document, list: NumRef, update: impl FnOnce(&mut skaf_docs_model::numbering::Level)) {
    let lists = Arc::make_mut(&mut doc.numbering);
    let template = lists.num(list.num()).unwrap().abstract_id;
    let level = &mut lists.abstracts.iter_mut().find(|entry| entry.id == template).unwrap().levels[list.level() as usize];
    update(level);
}

fn first_text(view: &DocLayout) -> &ParaLayout {
    view.pages[0]
        .items
        .iter()
        .find_map(|piece| match piece {
            Placed::Lines { para, .. } => Some(para.as_ref()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn numbered_text_after_a_leading_page_break_places_its_label_on_its_own_page() {
    crate::test_fonts();
    let mut doc = Document::from_text("Schedule\n\u{c}Appendix");
    let item = new_list(&mut doc, ListKind::Numbered);
    apply_list(&mut doc, [1], item);
    let view = lay(&doc);
    let present = view
        .pages
        .iter()
        .enumerate()
        .filter_map(|(page, content)| {
            flat(display::page_display(&doc, content, &Default::default()))
                .iter()
                .any(|glyph| matches!(glyph, display::Draw::Glyphs { text, .. } if text == "1."))
                .then_some(page)
        })
        .collect::<Vec<_>>();
    assert_eq!(present, [1]);
}

#[test]
fn cyrillic_and_cjk_labels_use_glyphs_from_their_own_font_runs() {
    crate::test_fonts();
    for (format, pattern, expected) in [
        (NumFormat::RussianLower, "%1)", Some(["а)", "б)", "в)"])),
        (NumFormat::ChineseCounting, "%1、", Some(["一、", "二、", "三、"])),
        (NumFormat::Decimal, "%1、", None),
    ] {
        let source = if format == NumFormat::RussianLower { "север\nюг\nвосток" } else { "春\n夏\n秋" };
        let mut doc = Document::from_text(source);
        let list = new_list(&mut doc, ListKind::Numbered);
        set_level(&mut doc, list, |level| {
            level.text = pattern.into();
            level.format = format;
        });
        apply_list(&mut doc, 0..3, list);
        let view = lay(&doc);
        if let Some(want) = expected {
            assert_eq!(labels(&view), want);
        }
        for item in &view.pages[0].items {
            let Placed::Lines { para, .. } = item else { continue };
            let Some(label) = &para.label else { continue };
            assert_eq!(label.runs.iter().map(|run| run.text.as_str()).collect::<String>(), label.text);
            for run in &label.runs {
                let face = &para.styles[run.style as usize].face;
                for character in run.text.chars() {
                    let id = face.glyph_for(character);
                    assert!(label.glyphs[run.glyphs.clone()].iter().any(|glyph| glyph.gid == id), "{character}");
                    if format == NumFormat::RussianLower {
                        assert_ne!(id, 0);
                    }
                }
            }
        }
    }
}

#[test]
fn symbol_bullets_use_unicode_and_the_original_symbol_metrics() {
    crate::test_fonts();
    for (kind, font, level, private_code, expected) in
        [(ListKind::marker('\u{f0b7}'), "Symbol", 0, '\u{f0b7}', "•"), (ListKind::Bullet, "Missing Bullet Fixture Font", 1, '\u{f081}', "○")]
    {
        let mut doc = Document::from_text("Stops");
        let mut list = new_list(&mut doc, kind);
        list.set_level(level);
        set_level(&mut doc, list, |entry| {
            entry.text = private_code.to_string();
            entry.chr.font = Some(font.into());
        });
        apply_list(&mut doc, [0], list);
        let view = lay(&doc);
        let label = first_text(&view).label.as_ref().unwrap();
        assert_eq!(label.text, expected);
        assert_eq!(label.glyphs.len(), 1);
    }

    let height = |font: Option<&str>| {
        let mut doc = Document::from_text("Route");
        if let Some(font) = font {
            let list = new_list(&mut doc, ListKind::marker('\u{f0b7}'));
            set_level(&mut doc, list, |level| level.chr.font = Some(font.into()));
            apply_list(&mut doc, [0], list);
        }
        let view = lay(&doc);
        let text = first_text(&view);
        let ascent = text.label.as_ref().map_or(0., |label| label.ascent);
        let size = text.styles.iter().map(|style| style.size).fold(0., f32::max);
        (ascent, size, text.lines[0].height, text.lines[0].text_asc)
    };
    let canonical = height(Some("Symbol"));
    assert_eq!(height(Some("Symbol (PCL6)")), canonical);
    if skaf_docs_fonts::word::resolve("Symbol", false, false).substituted {
        let (ascent, size, line, text_asc) = canonical;
        close(ascent, (1.005 * f64::from(size)) as f32, 0.01);
        let extra = ascent - text_asc;
        assert!(extra > 0.0);
        close(line, height(None).2 + extra, 0.01);
    }
}

#[test]
fn private_symbol_codes_display_as_unicode_without_mutating_stored_text() {
    crate::test_fonts();
    for (text, range, face, displayed) in [("\u{f0b3}", 0..3, "Symbol (PCL6)", "≥"), ("Hi J\u{f0fc} ok", 3..7, "Wingdings", "Hi ☺✓ ok")] {
        let mut doc = Document::from_text(text);
        doc.format_range(&Pos::body(0, range.start), &Pos::body(0, range.end), &|props| props.font = Some(face.into())).unwrap();
        let result = lay(&doc);
        let painted = display::page_display(&doc, &result.pages[0], &display::DisplayOptions::default());
        let output = painted
            .iter()
            .filter_map(|item| match item {
                display::Draw::Glyphs { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>();
        assert_eq!(output, displayed);
        assert_eq!(doc.plain_text(StoryRef::Body), text);

        if face == "Wingdings" && skaf_docs_fonts::word::resolve(face, false, false).substituted {
            for character in ['☺', '✓'] {
                let (run_face, glyphs) = painted
                    .iter()
                    .find_map(|item| match item {
                        display::Draw::Glyphs { face, glyphs, text, .. } if text.contains(character) => Some((face, glyphs)),
                        _ => None,
                    })
                    .unwrap();
                if run_face.covers(character) {
                    assert!(glyphs.iter().any(|glyph| glyph.0 == run_face.glyph_for(character)));
                } else {
                    assert!(!glyphs.iter().any(|glyph| glyph.0 != 0 && glyph.0 == run_face.glyph_for('J')));
                }
            }
        }
    }
}

fn labels(view: &DocLayout) -> Vec<String> {
    let mut output = Vec::new();
    for page in &view.pages {
        for piece in &page.items {
            if let Placed::Lines { l0: 0, para, .. } = piece
                && let Some(label) = &para.label
            {
                output.push(label.text.to_owned());
            }
        }
    }
    output
}

#[test]
fn list_reflow_does_not_advance_numbering_twice_across_pages_or_cell_floats() {
    use skaf_docs_model::para::{Anchor, Float, Wrap};
    crate::test_fonts();
    for in_cell in [false, true] {
        let mut doc = Document::new();
        let list = new_list(&mut doc, ListKind::Numbered);
        let mut items = ["First entry", "Middle entry", "Last entry"].map(|text| Paragraph::with_text(text, Default::default()));
        for item in &mut items {
            item.props.numbering = Some(list);
            if !in_cell {
                item.props.space_before = Some(6.0);
                item.props.contextual_spacing = Some(true);
            }
        }
        if in_cell {
            doc.body = Document::from_text("Body.").body;
            let anchor = Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Default::default() };
            items[0].insert_object(0, rect_shape(40.0, 60.0, anchor), &Default::default()).unwrap();
            let mut table = Table::new(1, 1, 468.0);
            table.rows[0].cells[0].blocks = items.into_iter().map(skaf_docs_model::para_block).collect();
            doc.insert_block(StoryRef::Body, &Path::top(1), Block::Grid(table)).unwrap();
        } else {
            items[2].props.page_break_before = Some(true);
            doc.body = items.into_iter().map(skaf_docs_model::para_block).collect();
        }
        let view = lay(&doc);
        if !in_cell {
            assert_eq!(view.pages.len(), 2);
        }
        assert_eq!(labels(&view), ["1.", "2.", "3."]);
    }
}
