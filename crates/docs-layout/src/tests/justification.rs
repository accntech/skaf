use super::*;
use skaf_docs_model::para::OBJ;
use skaf_docs_model::props::{CharProps, TabAlign, TabLeader, TabStop};

fn arranged(content: &str, mode: u32, alignment: Align, width: f32, tabs: &[TabStop], font: bool) -> Document {
    let mut doc = Document::new();
    doc.settings.compat_mode = Some(mode);
    let characters =
        if font { CharProps { font: Some("Source Sans 3".into()), size: Some(12.0), ..Default::default() } } else { CharProps::default() };
    let mut text = Paragraph::with_text(content, characters);
    text.props.align = Some(alignment);
    text.props.indent_right = Some(doc.last_section.text_width() - width);
    if !tabs.is_empty() {
        text.props.tabs = Some(tabs.to_vec());
    }
    doc.body = vec![skaf_docs_model::para_block(text)];
    doc
}

fn paragraph(view: &DocLayout) -> (&ParaLayout, f32) {
    view.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, x, para, .. } => Some((para.as_ref(), *x)),
            _ => None,
        })
        .unwrap()
}

fn first_content<'a>(doc: &'a Document, view: &DocLayout) -> &'a str {
    let (text, _) = paragraph(view);
    let line = &text.lines[0];
    &doc.body[0].as_para().unwrap().text[line.start..line.stop]
}

fn ink_edges(doc: &Document, view: &DocLayout) -> Vec<f32> {
    let source = &doc.body[0].as_para().unwrap().text;
    view.pages
        .iter()
        .flat_map(|page| &page.items)
        .flat_map(|item| {
            let (part, offset) = match item {
                Placed::Lines { para, l0, l1, x, .. } => (Some((para, *l0..*l1)), *x),
                _ => (None, 0.0),
            };
            part.into_iter().flat_map(move |(text, range)| {
                range.map(move |index| {
                    let line = &text.lines[index];
                    let end = line.start + source[line.start..line.stop].trim_end().len();
                    offset + text.x_of(index, end).unwrap()
                })
            })
        })
        .collect()
}

fn first_words(doc: &Document) -> usize {
    first_content(doc, &lay(doc)).split(|ch: char| ch.is_whitespace() || ch == OBJ).filter(|piece| !piece.is_empty()).count()
}

fn natural_metrics(first: &str, second: &str) -> (f32, f32, f32) {
    let doc = arranged(&format!("{first} {second}"), 15, Align::Left, 468.0, &[], true);
    let view = lay(&doc);
    let (text, _) = paragraph(&view);
    let x = |off| text.x_of(0, off).unwrap();
    let end = first.len() + 1;
    (x(first.len()) - x(0), x(end) - x(first.len()), x(end + second.len()) - x(end))
}

const SENTENCE: &str = "We set out at six to see if the fog had let up. A bell rang and a pair of gulls flew out to sea. ";

#[test]
fn modern_justification_fits_more_words_without_painting_beyond_the_margin() {
    crate::test_fonts();
    let string = SENTENCE.repeat(40);
    let measure = |mode| {
        let mut doc = arranged(&string, mode, Align::Justify, 468.0, &[], false);
        in_wrap_test_font(&mut doc);
        let view = lay(&doc);
        (lines_of(&view), ink_edges(&doc, &view))
    };
    let (modern, right) = measure(15);
    let (legacy, older) = measure(14);
    assert!(modern < legacy);
    assert!(right.iter().chain(&older).all(|end| *end <= 540.05));
    assert!(right[..right.len() - 1].iter().all(|end| (*end - 540.0).abs() < 0.05));
}

#[test]
fn leading_spaces_keep_their_width_under_both_justification_modes() {
    let body = SENTENCE.repeat(4);
    let spaces = " ".repeat(20);
    let measure = |align, hidden: &str, object| {
        let mut doc = arranged(&format!("{hidden}{spaces}{body}"), 15, align, 468.0, &[], false);
        doc.settings.compat_mode = None;
        if !hidden.is_empty() {
            doc.format_range(&Pos::body(0, 0), &Pos::body(0, hidden.len()), &|style| style.hidden = Some(true)).unwrap();
        }
        if object {
            doc.insert_object(&Pos::body(0, 0), rect_shape(20.0, 20.0, page_float(400.0, 600.0)), &Default::default()).unwrap();
        }
        let source = &doc.body[0].as_para().unwrap().text;
        let view = lay(&doc);
        let (text, origin) = paragraph(&view);
        assert!(text.lines.len() > 1);
        let first = &text.lines[0];
        let end = first.start + source[first.start..first.stop].trim_end().len();
        let x = |off| text.x_of(0, off).unwrap();
        (x(source.len() - body.len()), end, origin + x(end - 1), origin + x(end))
    };
    for (hidden, object) in [("", false), ("hidden", false), ("", true)] {
        let plain = measure(Align::Left, hidden, object);
        for align in [Align::Justify, Align::Distribute] {
            let justified = measure(align, hidden, object);
            assert!((justified.0 - plain.0).abs() < 0.01);
            assert_eq!(justified.1, plain.1);
            assert!(justified.2 > plain.2 + 1.0);
            assert!((justified.2 + plain.3 - plain.2 - 540.0).abs() < 0.05);
        }
    }
}

#[test]
fn shrink_allowance_accounts_for_word_advance_number_of_spaces_and_space_width() {
    let (first, gap, last) = natural_metrics("a", "the");
    let words = 48;
    let needed = words as f32 * (first + gap) + last;
    let share = 0.3337 + 0.215 / words as f32;
    assert!(share < 0.34 && words as f32 * gap * 0.25 > 0.36 * (last + gap));
    let source = format!("{} the {}", vec!["a"; words].join(" "), vec!["tail"; 30].join(" "));
    for (fraction, expected) in [(share - 0.004, words + 1), (0.345, words)] {
        let width = needed - fraction * (last + gap);
        assert_eq!(first_words(&arranged(&source, 15, Align::Justify, width, &[], true)), expected);
    }

    let words = 12;
    for term in ["nn", "nnnn", "nnnnnnnn"] {
        let (width, gap, _) = natural_metrics(term, term);
        let spaces = words as f32 * gap;
        let allowance = (spaces * 0.25).min((0.3337 + 0.215 / words as f32) * (width + gap));
        let needed = (words + 1) as f32 * width + spaces;
        let content = vec![term; words * 3].join(" ");
        for (offset, expected) in [(-0.1, words + 1), (0.1, words)] {
            assert_eq!(first_words(&arranged(&content, 15, Align::Justify, needed - allowance - offset, &[], true)), expected, "{term}/{offset}");
        }
        assert_eq!(first_words(&arranged(&content, 15, Align::Left, needed - 0.1, &[], true)), words);
    }
}

#[test]
fn a_run_of_spaces_contributes_its_whole_width_even_with_a_bookmark() {
    for (term, run) in [("nn", 1), ("nn", 3), ("nn", 6), ("nn", 12), ("กก", 12)] {
        let (word, gap, _) = natural_metrics(term, term);
        let count = 6;
        let spaces = (count - 1 + run) as f32 * gap;
        let allowable = (spaces * 0.25).min(0.355 * (word + run as f32 * gap));
        if run >= 6 {
            assert!(allowable > 0.355 * (word + gap) + 0.5);
        }
        let prefix = vec![term; count].join(" ");
        let content = format!("{prefix}{}{}", " ".repeat(run), vec![term; 20].join(" "));
        let needed = (count + 1) as f32 * word + spaces;
        for bookmark in [false, true] {
            for (over, expected) in [(-0.1, count + 1), (0.1, count)] {
                let mut doc = arranged(&content, 15, Align::Justify, needed - allowable - over, &[], true);
                if bookmark {
                    doc.insert_object(&Pos::body(0, prefix.len() + run - 1), InlineObject::BookmarkStart { name: "Gap".into() }, &Default::default())
                        .unwrap();
                }
                assert_eq!(first_words(&doc), expected, "{term}/{run}/{bookmark}/{over}");
            }
        }
        for alignment in [Align::Left, Align::Distribute] {
            let doc = arranged(&content, 15, alignment, needed - 0.1, &[], true);
            assert_eq!(first_words(&doc), count);
        }
    }
}

fn tab(pos: f32, align: TabAlign) -> TabStop {
    TabStop { pos, appearance: From::from((align, TabLeader::None)) }
}

#[test]
fn only_spaces_after_the_last_tab_supply_shrink_room() {
    let term = "nnnn";
    let count = 12;
    let (word, gap, _) = natural_metrics(term, term);
    let positions = [tab(120.0, TabAlign::Left), tab(240.0, TabAlign::Left)];
    let single_position = [tab(200.0, TabAlign::Left)];
    for (prefix, tabs, pre_spaces) in [
        ("n n n n n n n n n n n n".to_owned(), single_position.as_slice(), 11),
        (["n n n n n n", "n n n n n n"].join("\t"), positions.as_slice(), 10),
    ] {
        let last = tabs.last().unwrap().pos;
        let space_limit = (count as f32 * gap * 0.25).min(0.355 * (word + gap));
        let all_limit = ((count + pre_spaces) as f32 * gap * 0.25).min(0.355 * (word + gap));
        assert!(all_limit > space_limit + 0.5);
        let content = format!("{prefix}\t{}", vec![term; 3 * count].join(" "));
        let needed = last + (count + 1) as f32 * word + count as f32 * gap;
        let measure = |width| arranged(&content, 15, Align::Justify, width, tabs, true);
        for (over, expected) in [(-0.1, count + 1), (0.1, count)] {
            let doc = measure(needed - space_limit - over);
            let view = lay(&doc);
            assert_eq!(first_content(&doc, &view).rsplit('\t').next().unwrap().split_whitespace().count(), expected);
        }
        let full = lay(&measure(468.0));
        let tight = lay(&measure(needed - space_limit + 0.1));
        let (original, _) = paragraph(&full);
        let (shrunk, _) = paragraph(&tight);
        for i in 0..=prefix.len() {
            assert_eq!(shrunk.x_of(0, i), original.x_of(0, i));
        }
        let start = prefix.len() + 1;
        assert!((shrunk.x_of(0, start).unwrap() - last).abs() < 0.01);
        for i in 1..=count {
            assert!(shrunk.x_of(0, start + i * (term.len() + 1)).unwrap() < last + i as f32 * (word + gap));
        }
    }
}

#[test]
fn a_tab_followed_by_an_unbroken_word_has_no_shrink_room() {
    let word = "OverlongWordWithoutAnySpace";
    let width = natural_metrics(word, word).0;
    let source = format!("n n n n n n n n\t{word}");
    let tabs = [tab(200.0, TabAlign::Left)];
    let measure = |width| lay(&arranged(&source, 15, Align::Justify, width, &tabs, true));
    assert_eq!(paragraph(&measure(200.0 + width - 2.0)).0.lines.len(), 2);
    let fitting = measure(200.0 + width + 50.0);
    let normal = measure(468.0);
    let (fitting, _) = paragraph(&fitting);
    let (normal, _) = paragraph(&normal);
    assert!((0..=source.len()).all(|i| fitting.x_of(0, i) == normal.x_of(0, i)));
}

#[test]
fn leading_default_tabs_allow_word_fit_only_in_modern_mode_and_keep_ink_inside() {
    crate::test_fonts();
    let term = "nnnn";
    let count = 12;
    let (word, gap, _) = natural_metrics(term, term);
    let allowed = (0.25 * count as f32 * gap).min(0.355 * (word + gap));
    let needed = 36.0 + (count + 1) as f32 * word + count as f32 * gap;
    let content = format!("\t{}", vec![term; 3 * count].join(" "));
    for (mode, over, expected) in [(15, -0.1, count + 1), (15, 0.1, count), (14, -0.1, count)] {
        let doc = arranged(&content, mode, Align::Justify, needed - allowed - over, &[], true);
        let view = lay(&doc);
        assert_eq!(first_content(&doc, &view).split('\t').nth(1).unwrap_or_default().split_whitespace().count(), expected);
    }
    for (source, strict) in [(format!("\t{}", SENTENCE.repeat(40)), true), (format!("Item\t{SENTENCE}").repeat(30), false)] {
        let measure = |mode| {
            let mut doc = arranged(&source, mode, Align::Justify, 468.0, &[], false);
            in_wrap_test_font(&mut doc);
            let view = lay(&doc);
            (lines_of(&view), ink_edges(&doc, &view))
        };
        let (modern, ends) = measure(15);
        let (legacy, old) = measure(14);
        if strict {
            assert!(modern < legacy);
            assert!(old.iter().all(|x| *x <= 540.05));
            assert!(ends[..ends.len() - 1].iter().all(|x| (*x - 540.0).abs() < 0.05));
        } else {
            assert!(modern <= legacy);
        }
        assert!(ends.iter().all(|x| *x <= 540.05));
    }
}

#[test]
fn non_left_tab_anchors_prevent_compression_unless_a_later_tab_is_left_aligned() {
    let make = |content, tab, width| lay(&arranged(content, 15, Align::Justify, width, &[tab], true));
    for (source, alignment, stop) in [
        ("lead\tnnnn nnnn nnnn", TabAlign::Right, 280.0),
        ("\t12 34.56789", TabAlign::Decimal, 200.0),
        ("\taaaaaaaaaa bbbbbbbbbb", TabAlign::Center, 250.0),
    ] {
        let normal = make(source, tab(stop, alignment), 468.0);
        let (normal, _) = paragraph(&normal);
        let width = match alignment {
            TabAlign::Right => 240.0,
            TabAlign::Decimal => normal.x_of(0, source.len()).unwrap() - 5.0,
            _ => 260.0,
        };
        let constrained = make(source, tab(stop, alignment), width);
        let (constrained, _) = paragraph(&constrained);
        assert_eq!(constrained.lines.len(), 1);
        assert!((0..=source.len()).all(|i| constrained.x_of(0, i) == normal.x_of(0, i)));
        if alignment == TabAlign::Right {
            assert!((constrained.x_of(0, source.len()).unwrap() - stop).abs() < 0.01);
        } else if alignment == TabAlign::Center {
            let midpoint = (constrained.x_of(0, 1).unwrap() + constrained.x_of(0, source.len()).unwrap()) * 0.5;
            assert!((midpoint - stop).abs() < 0.01);
        }
    }
    let (_, gap, tiny) = natural_metrics("n", "i");
    let prefix = "n ".repeat(12);
    let measured = lay(&arranged(&prefix, 15, Align::Justify, 468.0, &[], true));
    let before = paragraph(&measured).0.x_of(0, prefix.len()).unwrap();
    let allowable = (0.25 * 12.0 * gap).min(0.355 * (gap + tiny));
    let width = before + tiny - allowable + 0.1;
    let trailing_word = format!("\t{prefix}i");
    for alignment in [TabAlign::Right, TabAlign::Center, TabAlign::Decimal] {
        assert_eq!(paragraph(&make(&trailing_word, tab(3.0, alignment), width)).0.lines.len(), 2, "{alignment:?}");
    }
    let term = "nnnn";
    let (word, gap, _) = natural_metrics(term, term);
    let count = 12;
    let room = (0.25 * count as f32 * gap).min(0.355 * (word + gap));
    let content = format!("\taa bb\t{}", vec![term; count * 3].join(" "));
    let tabs = [tab(120.0, TabAlign::Right), tab(160.0, TabAlign::Left)];
    let doc = arranged(&content, 15, Align::Justify, 160.0 + (count + 1) as f32 * word + count as f32 * gap - room + 0.1, &tabs, true);
    let view = lay(&doc);
    assert!((paragraph(&view).0.x_of(0, 6).unwrap() - 120.0).abs() < 0.01);
    assert_eq!(first_content(&doc, &view).rsplit('\t').next().unwrap().split_whitespace().count(), count + 1);
}

#[test]
fn left_center_and_right_alignment_do_not_shrink_spaces_in_modern_mode() {
    crate::test_fonts();
    let content = SENTENCE.repeat(40);
    for align in [Align::Left, Align::Center, Align::Right] {
        let measure = |mode| {
            let mut doc = arranged(&content, mode, align, 468.0, &[], false);
            in_wrap_test_font(&mut doc);
            lines_of(&lay(&doc))
        };
        assert_eq!(measure(15), measure(14), "{align:?}");
    }
}

#[test]
fn a_manual_line_break_obeys_expansion_options_and_keeps_the_last_glyph_width() {
    let first = "We tie the spend";
    let content = format!("{first}\nto a pipe");
    for no_expand in [false, true] {
        let mut doc = arranged(&content, 15, Align::Justify, 468.0, &[], false);
        doc.settings.compat_mode = None;
        doc.settings.do_not_expand_shift_return = no_expand;
        let edges = ink_edges(&doc, &lay(&doc));
        assert_eq!(edges.len(), 2);
        if no_expand {
            assert!(edges[0] < 400.0);
        } else {
            assert!((edges[0] - 540.0).abs() < 0.05 && edges[1] < 400.0);
        }
    }
    let edges = |align| {
        let mut doc = arranged(&content, 15, align, 468.0, &[], false);
        doc.settings.compat_mode = None;
        let view = lay(&doc);
        let (text, x) = paragraph(&view);
        (x + text.x_of(0, first.len() - 1).unwrap(), x + text.x_of(0, first.len()).unwrap())
    };
    let plain = edges(Align::Left);
    let shifted = edges(Align::Distribute);
    assert!((shifted.0 + plain.1 - plain.0 - 540.0).abs() < 0.05);
}
