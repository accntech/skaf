//! Exercise editing through the command registry, including key-by-key input and revision resolution.
use document::props::{BorderStyle, VertAlign};
use document::{Document, Pos, StoryRef};
use serde_json::json;
use std::sync::Arc;

use crate::Session;

use super::s;

fn run(session: &mut Session, command: &str, args: serde_json::Value) {
    super::run(session, command, args);
}

fn typ(session: &mut Session, keys: &str) {
    let mut buffer = [0; 4];
    for key in keys.chars() {
        match key {
            '\n' => run(session, "text.newParagraph", json!({})),
            '\t' => run(session, "text.tab", json!({})),
            '\u{8}' => run(session, "text.backspace", json!({})),
            scalar => {
                let text: &str = scalar.encode_utf8(&mut buffer);
                run(session, "text.insert", json!({ "text": text }));
            }
        }
    }
}

fn typed(keys: &str) -> Session {
    let mut edit = s();
    if !keys.is_empty() {
        typ(&mut edit, keys);
    }
    edit
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ParagraphRow<'a> {
    text: &'a str,
    level: Option<u8>,
    list_style: bool,
}

fn paras(session: &Session) -> Vec<ParagraphRow<'_>> {
    session
        .doc
        .body
        .iter()
        .filter_map(|block| block.as_para())
        .map(|p| {
            let style = p.props.style.as_deref();
            let level = p.props.numbering.and_then(|r| (r.num() != 0).then_some(r.level()));
            ParagraphRow { text: &p.text, level, list_style: style == Some("ListParagraph") }
        })
        .collect()
}

fn para(text: &str, level: Option<u8>) -> ParagraphRow<'_> {
    ParagraphRow { text, level, list_style: level.is_some() }
}

fn label_at(session: &Session, index: usize) -> &str {
    let paragraph = session.doc.body[index].as_para().expect("list paragraph");
    let reference = paragraph.props.numbering.expect("numbering assignment");
    session.doc.numbering.level(reference.num(), reference.level()).map_or("", |level| level.text.as_str())
}

fn raw_rows(session: &Session) -> Vec<String> {
    super::body_texts(session).into_iter().map(str::to_owned).collect()
}

fn indents(session: &Session) -> (Option<f32>, Option<f32>) {
    let paragraph = session.doc.body[0].as_para().expect("the fixture starts with a paragraph");
    let props = &paragraph.props;
    (props.indent_left, props.indent_first)
}

mod typing_context {
    use super::*;
    use document::props::Align;

    #[test]
    fn deleting_a_blank_heading_keeps_the_following_body_style() {
        let mut edit = Session::new(Document::from_text("\nText belonging to the body."));
        run(&mut edit, "para.style", json!({"style":"Heading1"}));
        run(&mut edit, "text.delete", json!({}));
        assert_eq!(raw_rows(&edit), ["Text belonging to the body."]);
        assert_eq!(edit.doc.para_at(&Pos::body(0, 0)).unwrap().props.style, None);
        assert_eq!(layout::outline::levels(&edit.doc), [layout::outline::BODY]);
    }

    #[test]
    fn table_cells_copy_explicit_insertion_fonts_without_freezing_document_defaults() {
        for direct in [false, true] {
            for selected_text in [false, true] {
                let mut edit = if selected_text { typed("An earlier paragraph") } else { s() };
                if selected_text {
                    run(&mut edit, "select.all", json!({}));
                }
                if direct {
                    run(&mut edit, "format.font", json!({"name":"DejaVu Sans","eastAsia":"Noto Serif CJK JP"}));
                    run(&mut edit, "format.size", json!({"size":22}));
                }
                if selected_text {
                    run(&mut edit, "caret.docEnd", json!({}));
                }
                run(&mut edit, "insert.table", json!({"rows":2,"cols":2}));
                let (table, _, _) = edit.sel.drag.end.path.cell().unwrap();
                let reopened = docx::read(&docx::write(&edit.doc).unwrap()).unwrap();
                for doc in [edit.doc, reopened] {
                    let mut editing = Session::new(doc);
                    for (row, col) in [(0, 1), (1, 0), (0, 0), (1, 1)] {
                        let mut path = table.clone();
                        path.0.extend([row, col, 0]);
                        let at = Pos::new(StoryRef::Body, path, 0);
                        let check = |props: &document::CharProps| {
                            let font = direct.then_some("DejaVu Sans");
                            let size = direct.then_some(22.0);
                            assert_eq!(
                                (props.font.as_deref(), props.font_cs.as_deref(), props.font_ea.as_deref(), props.size, props.size_cs),
                                (font, font, direct.then_some("Noto Serif CJK JP"), size, size)
                            );
                        };
                        check(&editing.doc.para_at(&at).unwrap().mark);
                        run(&mut editing, "caret.set", json!({"pos":at}));
                        typ(&mut editing, "Ink");
                        let p = editing.doc.para_at(&at).unwrap();
                        assert_eq!(p.plain_text(), "Ink");
                        check(p.props_of_char(0));
                    }
                }
            }
        }
    }

    #[test]
    fn sample_generators_accept_valid_parameters_and_fall_back_for_invalid_values() {
        let valid = [
            ("", (5, 3)),
            ("2", (2, 3)),
            (" 2 ", (2, 3)),
            ("2,4", (2, 4)),
            ("2, 4", (2, 4)),
            (" 2 , 4 ", (2, 4)),
            ("1,1", (1, 1)),
            ("200,1", (200, 1)),
            ("1,200", (1, 200)),
        ];
        let invalid = ["0", "-1", "201", "abc", "1.5", "99999999999999999999999999", "2,0", "0,4", "2,201", "2,no", "2,", ",4", "1,2,3"];
        for (name, starts) in [("rand", "A blank page"), ("lorem", "Lorem ipsum")] {
            for (args, (paragraphs, sentences)) in valid.into_iter().chain(invalid.into_iter().map(|arg| (arg, (5, 3)))) {
                let input = format!("={name}({args})");
                let mut edit = typed(&input);
                let depth = edit.undo_depth();
                typ(&mut edit, "\n");
                let lines = raw_rows(&edit);
                assert_eq!(lines.len(), paragraphs + 1, "{input}");
                assert!(lines[..paragraphs].iter().all(|line| line.starts_with(starts) && line.matches('.').count() == sentences), "{input}");
                assert_eq!(lines[paragraphs], "");
                assert_eq!(edit.sel.drag.end, Pos::body(paragraphs, 0));
                assert_eq!(edit.undo_depth(), depth + 1);
                let expanded = edit.doc.clone();
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(raw_rows(&edit), [input]);
                run(&mut edit, "edit.redo", json!({}));
                assert_eq!(edit.doc, expanded);
            }
        }
    }

    #[test]
    fn sample_generators_require_exact_text_and_plain_end_of_paragraph_input() {
        for literal in [" =rand()", "=rand() ", "Text =rand()", "=lorem() followed", "=random()", "=rand(", "=rand(())"] {
            assert_eq!(raw_rows(&typed(&format!("{literal}\n"))), [literal, ""]);
        }
        let mut edit = typed("=rand()");
        run(&mut edit, "caret.home", json!({}));
        typ(&mut edit, "\n");
        assert_eq!(raw_rows(&edit), ["", "=rand()"]);
        let mut edit = typed("=rand()notes");
        edit.sel = crate::Selection::new(Pos::body(0, 7), Pos::body(0, 12));
        typ(&mut edit, "\n");
        assert_eq!(raw_rows(&edit), ["=rand()", ""]);
    }

    #[test]
    fn generated_text_inherits_formatting_and_resolves_as_one_tracked_replacement() {
        let mut edit = s();
        run(&mut edit, "format.bold", json!({}));
        run(&mut edit, "para.alignCenter", json!({}));
        typ(&mut edit, "=lorem(2,1)");
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        typ(&mut edit, "\n");
        assert!(edit.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| &p.runs).any(|r| r.props.ins.is_some()));
        run(&mut edit, "review.rejectAll", json!({}));
        assert_eq!(raw_rows(&edit), ["=lorem(2,1)"]);
        run(&mut edit, "edit.undo", json!({}));
        run(&mut edit, "review.acceptAll", json!({}));
        let rows = raw_rows(&edit);
        assert_eq!(rows.len(), 3);
        assert!(rows[..2].iter().all(|line| line.starts_with("Lorem ipsum")));
        for p in edit.doc.body.iter().filter_map(|b| b.as_para()).take(2) {
            assert_eq!((p.props.align, p.props_of_char(0).bold), (Some(Align::Center), Some(true)));
        }
    }
}

mod list_keystrokes {
    use super::*;
    use document::{
        props::{NumRef, ParaProps},
        styles::Style,
    };

    #[test]
    fn empty_list_items_outdent_then_exit_and_allow_more_blank_paragraphs() {
        for (prefix, levels, extra, tail_level, blanks) in [
            ("* a", &[0][..], 2, None, 0),
            ("* a", &[0][..], 3, None, 1),
            ("1. a", &[0][..], 4, None, 2),
            ("* a\n\tb", &[0, 1][..], 2, Some(0), 0),
            ("* a\n\tb", &[0, 1][..], 3, None, 0),
            ("* a\n\tb", &[0, 1][..], 4, None, 1),
            ("* a\n\tb\n\tc", &[0, 1, 2][..], 4, None, 0),
            ("1. a\n\tb", &[0, 1][..], 3, None, 0),
        ] {
            let mut edit = typed(&format!("{prefix}{}outside", "\n".repeat(extra)));
            let expected: Vec<_> = ["A", "B", "C"]
                .into_iter()
                .zip(levels)
                .map(|(text, level)| para(text, Some(*level)))
                .chain(std::iter::repeat_n(para("", None), blanks))
                .chain([para("outside", tail_level)])
                .collect();
            assert_eq!(paras(&edit), expected, "{prefix:?} {extra}");
            if tail_level.is_none() {
                let p = edit.doc.para_at(&edit.sel.drag.end).unwrap();
                assert_eq!(p.props.style, None);
                assert_eq!(p.props.numbering, None);
                typ(&mut edit, "\nMore");
                assert_eq!(paras(&edit).last(), Some(&para("More", None)));
            }
        }
    }

    #[test]
    fn outdenting_an_empty_item_clears_direct_indents_and_one_undo_restores_them() {
        let fixture = typed("* First\n\tSecond\n");
        let pos = fixture.sel.drag.end.clone();
        let nested = fixture.doc.para_at(&pos).unwrap().props.numbering.unwrap();
        assert_eq!(nested.level(), 1);
        let mut template = fixture.doc;
        Arc::make_mut(&mut template.styles).upsert(Style {
            id: "ChildItem".into(),
            name: "Child Item".into(),
            para: ParaProps { numbering: Some(nested), ..Default::default() },
            ..Default::default()
        });
        let mut initial = None;
        for direct in [true, false] {
            for indent in ["none", "points", "chars"] {
                let mut doc = template.clone();
                let p = &mut doc.para_mut(pos.story, &pos.path).unwrap().props;
                p.style = Some("ChildItem".into());
                p.numbering = direct.then_some(nested);
                p.indent_right = Some(17.0);
                p.space_after = Some(7.0);
                let expected = ParaProps { numbering: Some(NumRef::new(nested.num(), 0)), ..p.clone() };
                match indent {
                    "points" => {
                        p.indent_left = Some(143.0);
                        p.indent_first = Some(-23.0);
                    }
                    "chars" => {
                        p.indent_left_chars = Some(7.0);
                        p.indent_first_chars = Some(-2.0);
                    }
                    _ => {}
                }
                let before = p.clone();
                let mut edit = Session::new(doc);
                edit.sel = crate::Selection::caret(pos.clone());
                let depth = edit.undo_depth();
                typ(&mut edit, "\n");
                let x = edit.layout().caret(&pos).unwrap().x;
                assert_eq!(initial.get_or_insert(x), &x);
                assert_eq!(edit.doc.para_at(&pos).unwrap().props, expected);
                assert_eq!(edit.sel.drag.end, pos);
                assert_eq!(edit.undo_depth(), depth + 1);
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(edit.doc.para_at(&pos).unwrap().props, before);
            }
        }
    }

    #[test]
    fn inherited_numbering_keeps_the_same_enter_behavior_after_docx_export() {
        let mut doc = typed("1. Start\nKeep\n\tNested\nAnother\n").doc;
        let top = doc.para_at(&Pos::body(0, 0)).unwrap().props.numbering.unwrap();
        let nested = doc.para_at(&Pos::body(2, 0)).unwrap().props.numbering.unwrap();
        assert_ne!(top.level(), nested.level());
        for (number, id) in [(top, "Entry"), (nested, "SubEntry")] {
            Arc::make_mut(&mut doc.styles).upsert(Style {
                id: id.into(),
                name: id.into(),
                para: ParaProps { numbering: Some(number), ..Default::default() },
                ..Default::default()
            });
        }
        for i in 0..5 {
            let p = doc.para_mut(StoryRef::Body, &document::Path::top(i)).unwrap();
            p.props.style = Some(if i < 2 { "Entry" } else { "SubEntry" }.into());
            p.props.numbering = None;
        }
        let mut edit = Session::new(docx::read(&docx::write(&doc).unwrap()).unwrap());
        let levels = |edit: &Session| {
            edit.doc
                .body
                .iter()
                .filter_map(|b| b.as_para())
                .map(|p| edit.doc.styles.resolve_para(&p.props).numbering.filter(|r| r.num() != 0).map(|r| r.level()))
                .collect::<Vec<_>>()
        };
        let starts = [Some(0), Some(0), Some(1), Some(1), Some(1)];
        assert_eq!(levels(&edit), starts);
        edit.sel = crate::Selection::caret(Pos::body(4, 0));
        typ(&mut edit, "\n");
        assert_eq!(levels(&edit), [Some(0), Some(0), Some(1), Some(1), Some(0)]);
        assert_eq!(edit.sel.drag.end, Pos::body(4, 0));
        typ(&mut edit, "\n");
        assert_eq!(levels(&edit), [Some(0), Some(0), Some(1), Some(1), None]);
        for _ in 0..2 {
            run(&mut edit, "edit.undo", json!({}));
        }
        assert_eq!(levels(&edit), starts);
    }

    #[test]
    fn tab_backtab_and_enter_change_levels_or_split_active_items() {
        let mut edit = typed("1. Oak\nElm\n\tFir\nPine\n");
        run(&mut edit, "text.backTab", json!({}));
        typ(&mut edit, "Ash\n\nDone");
        let expected = [("Oak", Some(0)), ("Elm", Some(0)), ("Fir", Some(1)), ("Pine", Some(1)), ("Ash", Some(0)), ("Done", None)];
        assert_eq!(paras(&edit), expected.map(|(t, n)| para(t, n)));
        for (text, offset, after) in [
            ("* First last", 6, vec![para("First ", Some(0)), para("Xlast", Some(0))]),
            ("* First\nlast", 0, vec![para("First", Some(0)), para("", Some(0)), para("Xlast", Some(0))]),
        ] {
            let mut edit = typed(text);
            let start = Pos::body(edit.doc.body.len() - 1, offset);
            run(&mut edit, "caret.set", json!({"pos":start}));
            typ(&mut edit, "\nX");
            assert_eq!(paras(&edit), after);
        }
    }

    #[test]
    fn backspace_at_list_start_removes_numbering_then_indentation_before_joining() {
        let mut edit = typed("* First\nSecond");
        run(&mut edit, "caret.home", json!({}));
        let pos = Pos::body(1, 0);
        let x = edit.layout().caret(&pos).unwrap().x;
        typ(&mut edit, "\u{8}");
        assert_eq!(paras(&edit)[1], ParagraphRow { text: "Second", level: None, list_style: true });
        assert_eq!(edit.layout().caret(&pos).unwrap().x, x);
        typ(&mut edit, "\u{8}|");
        assert_eq!(paras(&edit), [para("First", Some(0)), para("|Second", None)]);
        assert_eq!(paras(&typed("* First\n\u{8}X")), [para("First", Some(0)), ParagraphRow { text: "X", level: None, list_style: true }]);
    }

    #[test]
    fn list_triggers_start_the_requested_kind_and_undo_leaves_the_typed_trigger() {
        use document::section::NumFormat;
        for (trigger, input, expected, label, format) in [
            ("- ", "Birch\nAsh", ["Birch", "Ash"], "-", NumFormat::Bullet),
            ("1) ", "Birch\nAsh", ["Birch", "Ash"], "%1)", NumFormat::Decimal),
            ("a. ", "Birch\nash", ["Birch", "ash"], "%1.", NumFormat::LowerLetter),
        ] {
            let edit = typed(&format!("{trigger}{input}"));
            let n = edit.doc.para_at(&Pos::body(0, 0)).unwrap().props.numbering.unwrap();
            assert_eq!(edit.doc.numbering.level(n.num(), 0).unwrap().format, format);
            assert_eq!(label_at(&edit, 0), label);
            assert_eq!(paras(&edit), expected.map(|t| para(t, Some(0))));
        }
        let mut edit = typed("Coastal view");
        run(&mut edit, "caret.home", json!({}));
        typ(&mut edit, "- ");
        assert_eq!(paras(&edit), [para("Coastal view", Some(0))]);
        assert_eq!(label_at(&edit, 0), "-");
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(paras(&edit), [para("- Coastal view", None)]);
        let mut bullet = typed("* ");
        assert_eq!(paras(&bullet)[0].level, Some(0));
        run(&mut bullet, "edit.undo", json!({}));
        typ(&mut bullet, "z");
        assert_eq!(paras(&bullet), [para("* z", None)]);
        let mut replacement = typed("teh ");
        run(&mut replacement, "edit.undo", json!({}));
        assert_eq!(raw_rows(&replacement), ["teh "]);
        let edit = typed("1. a\nb\n\nBreak\n1. c\nd");
        let num = |i| edit.doc.para_at(&Pos::body(i, 0)).unwrap().props.numbering.unwrap().num();
        assert_eq!((num(0), num(3)), (num(1), num(4)));
        assert_ne!(num(0), num(3));
    }

    #[test]
    fn autocorrect_numbered_lists_follow_the_typed_start() {
        use document::numbering::Counters;

        for (marker, labels) in [("2. ", ["2.", "3."]), ("10) ", ["10)", "11)"])] {
            let edit = typed(&format!("{marker}teh\nrecieve "));
            assert_eq!(paras(&edit), [para("The", Some(0)), para("Receive ", Some(0))]);
            let mut counters = Counters::default();
            for (block, label) in edit.doc.body.iter().zip(labels) {
                let list = block.as_para().unwrap().props.numbering.unwrap();
                assert_eq!(counters.next_label(&edit.doc.numbering, list.num(), list.level()).unwrap().0, label);
            }
            let mut edit = typed(marker);
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(paras(&edit), [para(marker, None)]);
        }
        for literal in ["01. ", "2.5 ", "100001. "] {
            assert_eq!(paras(&typed(literal)), [para(literal, None)]);
        }
    }

    #[test]
    fn autocorrect_continues_matching_numbering_from_the_existing_layout() {
        for (first, second, third) in [("2.", "3.", "4."), ("8)", "9)", "10)")] {
            let edit = typed(&format!("{first} First\n{second} Second\n\nInterlude\n{third} teh "));
            let refs: Vec<_> = edit.doc.body.iter().filter_map(|block| block.as_para()?.props.numbering).collect();
            assert_eq!(refs.len(), 3);
            assert!(refs.iter().all(|reference| *reference == refs[0]));
            assert_eq!(paras(&edit).iter().map(|row| row.text).collect::<Vec<_>>(), ["First", "Second", "Interlude", "The "]);
        }
        let edit = typed("1. First\n7. Keep this text\n\n8. Start a new list");
        let refs: Vec<_> = edit.doc.body.iter().filter_map(|block| block.as_para()?.props.numbering).collect();
        assert_eq!(refs.len(), 3);
        assert_eq!(refs[0], refs[1]);
        assert_ne!(refs[1], refs[2]);
        assert_eq!(paras(&edit)[1].text, "7. Keep this text");
    }

    #[test]
    fn autocorrect_matches_compound_labels_and_reuses_their_levels() {
        use document::{ListKind, Path, props::NumRef};

        for (typed_labels, levels) in [(["1.2.", "1.3."], [1, 1]), (["1.1.1.", "1.1.2."], [2, 2])] {
            let mut edit = typed("Root\nChild\nInterlude\n");
            let id = Arc::make_mut(&mut edit.doc.numbering).try_add_list(ListKind::Legal).unwrap();
            for (index, level) in [0, 1].into_iter().enumerate() {
                edit.doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.numbering = Some(NumRef::new(id, level));
            }
            edit.relayout();

            typ(&mut edit, &format!("{} teh\n{} recieve ", typed_labels[0], typed_labels[1]));
            for (i, level) in levels.into_iter().enumerate() {
                assert_eq!(edit.doc.para_at(&Pos::body(i + 3, 0)).unwrap().props.numbering, Some(NumRef::new(id, level)));
            }
            assert_eq!(paras(&edit)[3].text, "The");
            assert_eq!(paras(&edit)[4].text, "Receive ");
            assert_eq!(
                numbers(&mut edit).iter().filter_map(|(label, _)| label.as_deref()).collect::<Vec<_>>(),
                ["1.", "1.1.", typed_labels[0], typed_labels[1]]
            );

            typ(&mut edit, "\n9.4. Literal");
            assert_eq!(paras(&edit)[5].text, "9.4. Literal");
        }
        assert_eq!(paras(&typed("1.2. ")), [para("1.2. ", None)]);
    }

    #[test]
    fn autocorrect_continues_lettered_and_roman_lists() {
        for labels in [["A.", "B.", "C."], ["a)", "b)", "c)"], ["I.", "II.", "III."], ["i.", "ii.", "iii."]] {
            let [first, second, third] = labels;
            let mut edit = typed(&format!("{first} First\n{second} Second\n\nInterlude\n{third} teh "));
            let refs: Vec<_> = edit.doc.body.iter().filter_map(|block| block.as_para()?.props.numbering).collect();
            assert_eq!(refs.len(), 3, "{labels:?}");
            assert!(refs.iter().all(|reference| *reference == refs[0]), "{labels:?}");
            assert_eq!(paras(&edit)[3].text, "The ");
            assert_eq!(numbers(&mut edit).iter().filter_map(|(label, _)| label.as_deref()).collect::<Vec<_>>(), labels);
        }
        let mut edit = typed("A. First\nB\nC\nD\nE\nF\nG\nH\nI. Last");
        assert_eq!(paras(&edit)[8].text, "Last");
        assert_eq!(numbers(&mut edit)[8].0.as_deref(), Some("I."));
        for literal in ["Dr. ", "II. ", "A.ii. "] {
            assert_eq!(paras(&typed(literal)), [para(literal, None)]);
        }
        let mut edit = s();
        run(&mut edit, "tools.autocorrect", json!({"numbering":false}));
        typ(&mut edit, "i. ");
        assert_eq!(paras(&edit), [para("I. ", None)]);
    }

    #[test]
    fn autocorrect_matches_mixed_lettered_and_roman_levels() {
        use document::{ListKind, Path, numbering::levels_for, props::NumRef, section::NumFormat};

        let mut edit = typed("Root\nChild\nInterlude\n");
        let mut levels = levels_for(ListKind::UpperLetter);
        levels[1].format = NumFormat::LowerRoman;
        levels[1].text = "%1.%2.".into();
        let id = Arc::make_mut(&mut edit.doc.numbering).try_add_levels(None, levels).unwrap();
        for (index, level) in [0, 1].into_iter().enumerate() {
            edit.doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.numbering = Some(NumRef::new(id, level));
        }
        edit.relayout();
        typ(&mut edit, "A.ii. teh\nA.iii. recieve ");
        assert_eq!(paras(&edit)[3..], [para("The", Some(1)), para("Receive ", Some(1))]);
        assert_eq!(numbers(&mut edit).iter().filter_map(|(label, _)| label.as_deref()).collect::<Vec<_>>(), ["A.", "A.i.", "A.ii.", "A.iii."]);
    }

    #[test]
    fn autocorrect_matches_custom_bullets_and_numbering() {
        for (format, template, labels, option) in [
            ("bullet", "◆", ["◆", "◆", "◆"], json!({"bullets":false})),
            ("decimal", "step %1:", ["step 1:", "step 2:", "step 3:"], json!({"numbering":false})),
        ] {
            let mut edit = typed("First");
            run(&mut edit, "list.define", json!({"levels":[{"format":format,"text":template}]}));
            let id = edit.doc.para_at(&Pos::body(0, 0)).unwrap().props.numbering.unwrap();
            typ(&mut edit, &format!("\n{} Second\n\nordinary prose\n{} teh ", labels[1], labels[2]));
            assert_eq!(paras(&edit).iter().map(|row| row.text).collect::<Vec<_>>(), ["First", "Second", "Ordinary prose", "The "]);
            for index in [0, 1, 3] {
                assert_eq!(edit.doc.para_at(&Pos::body(index, 0)).unwrap().props.numbering, Some(id));
            }
            assert_eq!(numbers(&mut edit).iter().filter_map(|(label, _)| label.as_deref()).collect::<Vec<_>>(), labels);

            typ(&mut edit, "\n\n");
            run(&mut edit, "tools.autocorrect", option);
            let next = if format == "bullet" { "◆ " } else { "Step 4: " };
            typ(&mut edit, next);
            assert_eq!(paras(&edit).last(), Some(&para(next, None)));
        }
        assert_eq!(paras(&typed("◆ ")), [para("◆ ", None)]);
    }

    #[test]
    fn automatic_bullets_borders_and_tables_do_not_replace_a_style_numbered_heading() {
        let mut edit = typed("Start");
        run(&mut edit, "para.heading1", json!({}));
        run(&mut edit, "list.multilevelPreset", json!({"preset":"headings"}));
        typ(&mut edit, "\nContinue");
        run(&mut edit, "para.heading2", json!({}));
        assert_eq!(edit.doc.para_at(&Pos::body(1, 0)).unwrap().props.numbering, None);
        run(&mut edit, "caret.home", json!({}));
        typ(&mut edit, "- ");
        assert_eq!(raw_rows(&edit), ["Start", "- Continue"]);
        assert_eq!(numbers(&mut edit), [num(Some("1"), "Heading1"), num(Some("1.1"), "Heading2")]);
        for prefix in ["", "Earlier\n"] {
            for chars in ["---", "+--+--+"] {
                let mut edit = typed(&format!("{prefix}{chars}"));
                run(&mut edit, "para.heading1", json!({}));
                run(&mut edit, "list.multilevelPreset", json!({"preset":"headings"}));
                assert_eq!(edit.doc.para_at(&edit.sel.drag.end).unwrap().props.numbering, None);
                typ(&mut edit, "\nText");
                assert_eq!(edit.doc.plain_text(StoryRef::Body), format!("{prefix}{chars}\nText"));
                assert!(edit.doc.body.iter().all(|block| block.as_para().is_some_and(|p| p.props.borders.is_none())));
                let want = [num(Some("1"), "Heading1"), num(None, "Normal")];
                let found = numbers(&mut edit);
                assert_eq!(&found[found.len() - 2..], want);
                if !prefix.is_empty() {
                    assert_eq!(found[0], num(None, "Normal"));
                }
            }
        }
    }
}

mod autocorrect_rules {
    use super::*;

    use crate::tests::text as body;

    #[test]
    fn autocorrect_applies_inside_bulleted_and_numbered_items() {
        for marker in ["* ", "1. "] {
            let edit = typed(&format!("{marker}teh first\nteh second "));
            assert_eq!(paras(&edit), [para("The first", Some(0)), para("The second ", Some(0))]);

            let mut edit = s();
            run(&mut edit, "tools.autocorrect", json!({"replaceText":false,"bullets":false,"numbering":false,"capSentences":false}));
            typ(&mut edit, &format!("{marker}teh "));
            assert_eq!(paras(&edit), [para(&format!("{marker}teh "), None)]);
        }
    }

    #[test]
    fn english_defaults_cover_phrases_mixed_case_and_smart_quotes() {
        assert_eq!(body(&typed("deja vu. Ameria could of been right. I\"m sure (e) ")), "Déjà vu. America could have been right. I’m sure € ");
        assert_eq!(body(&typed("they're are options ")), "There are options ");
        let mut edit = s();
        run(&mut edit, "review.language", json!({"lang":"pl-PL","default":true}));
        typ(&mut edit, "Ameria could of been I\"m (e) ");
        assert_eq!(body(&edit), "Ameria could of been I”m € ");
    }

    #[test]
    fn replacements_apply_at_word_boundaries_while_exempt_spellings_remain_literal() {
        for (input, expected) in [
            (
                "teh dog waved. hello (c) \"said\" don't -- yes wait... i can. e.g. this. ",
                "The dog waved. Hello © “said” don’t – yes wait… I can. E.g. this. ",
            ),
            ("see e.g. the plan. Ask K. stein or Dr. fox ", "See e.g. the plan. Ask K. stein or Dr. fox "),
            ("1/2 cup. iPhone. find notes.txt ", "½ cup. iPhone. Find notes.txt "),
            ("hello\nteh start\n", "Hello\nThe start\n"),
            ("\"'small'\" '\"inner\"' (\"'inside'\")", "“‘small’” ‘“inner”’ (“‘inside’”)"),
            ("\"\" ''", "“” ‘’"),
            ("«'ici'» „'dort'“", "«‘ici’» „‘dort’“"),
        ] {
            assert_eq!(body(&typed(input)), expected, "{input}");
        }
    }

    #[test]
    fn arrow_replacements_obey_undo_and_preferences_and_preserve_character_format() {
        for (input, expected) in [("go --> ", "Go → "), ("go --> there", "Go → there"), ("--> ", "→ ")] {
            let mut edit = typed(input);
            assert_eq!(body(&edit), expected);
            assert!(paras(&edit).iter().all(|row| row.level.is_none()));
            if input == "go --> " {
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(body(&edit), "Go --> ");
            }
        }
        for prefs in [json!({"enabled":false}), json!({"replaceText":false}), json!({"delete":"-->"})] {
            let mut edit = s();
            run(&mut edit, "tools.autocorrect", prefs);
            typ(&mut edit, "go --> there");
            assert!(body(&edit).ends_with(" --> there"));
        }
        let mut edit = s();
        run(&mut edit, "review.language", json!({"lang":"pl-PL","default":true}));
        typ(&mut edit, "go --> there");
        assert_eq!(body(&edit), "Go → there");
        for from in ["==>", "-->"] {
            let mut edit = s();
            run(&mut edit, "tools.autocorrect", json!({"add":{"from":from,"to":"➜"}}));
            run(&mut edit, "format.font", json!({"name":"DejaVu Sans"}));
            run(&mut edit, "format.size", json!({"size":19}));
            typ(&mut edit, &format!("a {from} b"));
            assert_eq!(body(&edit).to_lowercase(), "a ➜ b");
            let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
            for ch in ['➜', 'b'] {
                let style = p.props_of_char(p.text.find(ch).unwrap());
                assert_eq!(style, p.props_of_char(0));
                assert_eq!((style.font.as_deref(), style.size), (Some("DejaVu Sans"), Some(19.0)));
            }
        }
        let mut edit = s();
        run(&mut edit, "tools.autocorrect", json!({"add":{"from":"-->","to":"route"}}));
        typ(&mut edit, "go --> there");
        assert_eq!(body(&edit), "Go route there");
    }

    #[test]
    fn dictionary_replacements_follow_direct_default_and_editing_languages() {
        for (lang, setup, expected) in [
            ("pl-PL", "default", "Ala i pies. Kawa i herbata teh © "),
            ("pl-PL", "editing", "Ala i pies. Kawa i herbata teh © "),
            ("pl-PL", "untagged", "Ala i pies. Kawa i herbata teh © "),
            ("en-GB", "default", "Ala I pies. Kawa I herbata the © "),
            ("eng", "default", "Ala I pies. Kawa I herbata the © "),
            ("", "implicit", "Ala I pies. Kawa I herbata the © "),
        ] {
            let mut edit = s();
            match setup {
                "default" => run(&mut edit, "review.language", json!({"lang":lang,"default":true})),
                "editing" | "untagged" => {
                    edit.set_editing_language(Some(lang));
                    if setup == "untagged" {
                        Arc::make_mut(&mut edit.doc.styles).default_chr.lang = None;
                    }
                }
                _ => {}
            }
            typ(&mut edit, "Ala i pies. kawa i herbata teh (c) ");
            assert_eq!(body(&edit), expected, "{lang} {setup}");
        }
        let mut edit = typed("Ala");
        run(&mut edit, "select.all", json!({}));
        run(&mut edit, "review.language", json!({"lang":"pl-PL"}));
        run(&mut edit, "caret.docEnd", json!({}));
        typ(&mut edit, " i pies ");
        assert_eq!(body(&edit), "Ala i pies ");
    }

    #[test]
    fn autocorrect_configuration_supports_custom_entries_exceptions_and_disabling_formats() {
        let mut edit = s();
        run(&mut edit, "tools.autocorrect", json!({"add":{"from":"sd","to":"Skaf Docs"}}));
        run(&mut edit, "tools.autocorrect", json!({"delete":"teh"}));
        run(&mut edit, "tools.autocorrect", json!({"addException":"approx."}));
        typ(&mut edit, "sd starts on monday. teh wait is approx. five days ");
        assert_eq!(body(&edit), "Skaf Docs starts on Monday. Teh wait is approx. five days ");
        let mut edit = s();
        run(&mut edit, "tools.autocorrect", json!({"smartQuotes":false,"dashes":false,"bullets":false,"capSentences":false,"capDays":false}));
        let literal = "* \"check\" a -- b tuesday ";
        typ(&mut edit, literal);
        assert_eq!(body(&edit), literal);
        assert_eq!(paras(&edit)[0].level, None);
    }

    #[test]
    fn ordinal_link_and_replacement_rules_honor_wide_and_nonbreaking_spaces() {
        for space in ['\u{a0}', '\u{3000}', '\u{202f}', '\u{2007}'] {
            let edit = typed(&format!("x{space}teh "));
            assert_eq!(body(&edit), format!("x{space}the "));
        }
        for space in ['\u{a0}', '\u{3000}'] {
            let edit = typed(&format!("end.{space}hello "));
            assert_eq!(body(&edit), format!("End.{space}Hello "));
            let edit = typed(&format!("see{space}https://example.org/dock, then{space}the{space}1st and{space}22nd and 13th not 1th "));
            let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
            assert_eq!(p.props_of_char(p.text.find("https").unwrap()).link.as_deref(), Some("https://example.org/dock"));
            for (ordinal, styled) in [("1st", true), ("22nd", true), ("13th", true), ("1th", false)] {
                let offset = p.text.find(ordinal).unwrap() + ordinal.len() - 2;
                assert_eq!(p.props_of_char(offset).vert_align == Some(VertAlign::Superscript), styled, "{ordinal}");
            }
        }
    }
}

mod word_marks {
    use super::*;

    fn fixture(capitals: bool) -> Session {
        let mut edit = s();
        run(&mut edit, "tools.autocorrect", json!({"boldItalic":true,"capSentences":capitals}));
        edit
    }

    fn style<'a>(edit: &'a Session, row: usize, word: &str) -> &'a document::CharProps {
        let p = edit.doc.para_at(&Pos::body(row, 0)).unwrap();
        p.props_of_char(p.text.find(word).unwrap_or_else(|| panic!("missing {word:?} in {:?}", p.text)))
    }

    #[test]
    fn balanced_marks_format_words_and_do_not_change_surrounding_runs_or_paragraphs() {
        let mut edit = fixture(false);
        typ(&mut edit, "a *clear* plan, _quite_ good *two words*. next\n*last*\nnew");
        assert_eq!(raw_rows(&edit), ["a clear plan, quite good two words. next", "last", "new"]);
        for (word, bold, italic) in [
            ("clear", true, false),
            ("quite", false, true),
            ("two", true, false),
            ("words", true, false),
            (" plan", false, false),
            (" good", false, false),
            (". next", false, false),
        ] {
            let p = style(&edit, 0, word);
            assert_eq!(
                (p.bold == Some(true), p.italic == Some(true), p.bold_cs == Some(true), p.italic_cs == Some(true)),
                (bold, italic, bold, italic)
            );
        }
        for i in 1..=2 {
            let p = edit.doc.para_at(&Pos::body(i, 0)).unwrap();
            assert_eq!((p.props_of_char(0).bold, p.mark.bold), ((i == 1).then_some(true), None));
        }
        let mut edit = fixture(true);
        typ(&mut edit, "a\u{a0}*word* ");
        assert_eq!(raw_rows(&edit), ["a\u{a0}word "]);
        let mut edit = fixture(true);
        typ(&mut edit, "*");
        run(&mut edit, "format.color", json!({"color":"CB2135"}));
        typ(&mut edit, "ink");
        run(&mut edit, "format.color", json!({"color":"auto"}));
        typ(&mut edit, "*\nnext");
        let ink = style(&edit, 0, "Ink").color;
        let next = edit.doc.para_at(&Pos::body(1, 0)).unwrap();
        assert!(ink.is_some());
        assert_ne!(next.mark.color, ink);
        assert_ne!(next.props_of_char(0).color, ink);
        let mut edit = fixture(true);
        run(&mut edit, "para.heading1", json!({}));
        run(&mut edit, "format.bold", json!({}));
        typ(&mut edit, "*heading*\n");
        let next = edit.doc.para_at(&Pos::body(1, 0)).unwrap();
        assert_eq!((next.props.style.as_deref(), next.mark.bold), (Some("Normal"), None));
    }

    #[test]
    fn formatting_mark_replacement_keeps_revision_boundaries_and_is_undoable() {
        for state in ["new", "pre-existing", "another author"] {
            let mut edit = fixture(true);
            if state != "pre-existing" {
                run(&mut edit, "review.trackChanges", json!({"value":true}));
                run(&mut edit, "file.setAuthor", json!({"name":"Rosa"}));
            }
            typ(&mut edit, "x *route*");
            if state == "pre-existing" {
                run(&mut edit, "review.trackChanges", json!({"value":true}));
            }
            if state == "another author" {
                run(&mut edit, "file.setAuthor", json!({"name":"Milo"}));
            }
            typ(&mut edit, " ");
            assert_eq!(raw_rows(&edit), [if state == "new" { "X route " } else { "X *route* " }]);
        }
        let paragraph_marks = ["x *route*\n", "x route\n"].map(|keys| {
            let mut edit = fixture(true);
            run(&mut edit, "review.trackChanges", json!({"value":true}));
            typ(&mut edit, keys);
            edit.doc.body.iter().filter_map(|block| block.as_para()).map(|p| (p.mark.ins.is_some(), p.mark.del.is_some())).collect::<Vec<_>>()
        });
        assert_eq!(paragraph_marks[0], paragraph_marks[1]);
        for (end, rows) in [(" ", vec!["A route "]), ("\n", vec!["A route", ""])] {
            let mut edit = fixture(true);
            typ(&mut edit, &format!("a *route*{end}"));
            assert_eq!(raw_rows(&edit), rows);
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(edit.doc.plain_text(StoryRef::Body), format!("A *route*{end}"));
        }
    }

    #[test]
    fn text_inside_formatting_marks_can_also_be_corrected_and_hyperlinked() {
        for (keys, rows, rewind, chr) in [
            ("*teh* end. _sd_.", vec!["The end. Skaf Docs."], "The end. _sd_.", "italic"),
            ("*teh*\nok. *sd*\nnext", vec!["The", "Ok. Skaf Docs", "next"], "Ok. *sd*", "bold"),
            ("*teh dock* and _teh pier_ ", vec!["The dock and the pier "], "_teh pier_", "none"),
        ] {
            let mut edit = fixture(true);
            run(&mut edit, "tools.autocorrect", json!({"add":{"from":"sd","to":"Skaf Docs"}}));
            typ(&mut edit, keys);
            assert_eq!(raw_rows(&edit), rows);
            assert_eq!(style(&edit, 0, "The").bold, Some(true));
            match chr {
                "italic" => {
                    assert_eq!(style(&edit, 0, "Skaf Docs").italic, Some(true));
                    assert_eq!(style(&edit, 0, " end").bold, None);
                }
                "bold" => assert_eq!(style(&edit, 1, "Skaf Docs").bold, Some(true)),
                _ => {
                    assert_eq!(style(&edit, 0, "the pier").italic, Some(true));
                    assert_eq!(style(&edit, 0, " and").bold, None);
                }
            }
            if chr == "italic" {
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(raw_rows(&edit), [rewind]);
            }
        }
        let mut edit = fixture(true);
        typ(&mut edit, "*teh*\n");
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), ["*teh*", ""]);
        for (marker, address, bold, italic) in [('*', "www.example.net/tides", Some(true), None), ('_', "www.example.org/weather", None, Some(true))]
        {
            let mut edit = fixture(true);
            typ(&mut edit, &format!("read {marker}{address}{marker} before sailing "));
            assert_eq!(raw_rows(&edit), [format!("Read {address} before sailing ")]);
            let linked = style(&edit, 0, address);
            assert!(linked.link.is_some());
            assert_eq!((linked.bold, linked.italic), (bold, italic));
            for plain in ["Read ", " before sailing"] {
                let ordinary = style(&edit, 0, plain);
                assert!(ordinary.bold.is_none() && ordinary.italic.is_none() && ordinary.link.is_none());
            }
        }
    }

    #[test]
    fn false_delimiters_protection_and_embedded_controls_keep_the_original_marks() {
        for token in ["7*9*", "survey_cost_", "* reef*", "*reef *", "**", "__", "*?*", "_+_"] {
            let mut edit = fixture(false);
            let keys = format!("field {token} ");
            typ(&mut edit, &keys);
            assert_eq!(raw_rows(&edit), [keys]);
        }
        assert_eq!(raw_rows(&typed("*weight* _slant_ ")), ["*weight* _slant_ "]);
        let mut edit = fixture(true);
        run(&mut edit, "review.restrict", json!({"mode":"none","formatting":true}));
        typ(&mut edit, "*weight* ");
        assert_eq!(raw_rows(&edit), ["*weight* "]);
        let mut edit = fixture(true);
        typ(&mut edit, "x *");
        run(&mut edit, "developer.checkBox", json!({}));
        run(&mut edit, "caret.docEnd", json!({}));
        typ(&mut edit, "* ");
        assert_eq!(raw_rows(&edit)[0].matches('*').count(), 2);
    }

    #[test]
    fn hyperlinks_stop_before_trailing_punctuation_and_dashes_preserve_the_text_font() {
        let mut edit = typed("see https://example.org/route, then ");
        typ(&mut edit, "continue");
        assert_eq!(style(&edit, 0, "https").link.as_deref(), Some("https://example.org/route"));
        assert_eq!(style(&edit, 0, ",").link, None);
        assert_eq!(style(&edit, 0, "continue").link, None);
        for (keys, expected) in [
            ("ports -- islands ", "Ports – islands "),
            ("ports - islands ", "Ports – islands "),
            ("ports--islands ", "Ports—islands "),
            ("musée--port ", "Musée—port "),
        ] {
            assert_eq!(raw_rows(&typed(keys)), [expected]);
        }
        for (symbol, font, following, substitution) in [
            ("\u{F0FC}", "Wingdings", "--f ", "—"),
            ("\u{F0FC} ", "Wingdings", "-- f ", "–"),
            ("\u{F0FC} ", "Wingdings", "- f ", "–"),
            ("(", "Symbol", "c) ", "©"),
            ("m", "Wingdings", "onday ", "M"),
        ] {
            let mut edit = s();
            if font == "Wingdings" && symbol.starts_with('\u{F0FC}') {
                typ(&mut edit, "e");
            }
            run(&mut edit, "insert.symbol", json!({"char":symbol,"font":font}));
            typ(&mut edit, following);
            assert_eq!(style(&edit, 0, substitution).sym_font, None, "{following}");
        }
    }
}

mod structural_autoformat {
    use super::*;
    use document::props::{Align, Border};

    fn p(edit: &Session, row: usize) -> &document::Paragraph {
        edit.doc.para_at(&Pos::body(row, 0)).unwrap()
    }

    fn line(edit: &Session, row: usize) -> Option<Border> {
        p(edit, row).props.borders.and_then(|b| b.outer[2])
    }

    fn deleted(edit: &Session, row: usize, value: &str) {
        let p = p(edit, row);
        assert_eq!(p.text, value);
        assert!(!p.runs.is_empty());
        assert!(p.runs.iter().all(|run| run.props.del.is_some()));
    }

    fn track(edit: &mut Session) {
        run(edit, "review.trackChanges", json!({"value":true}));
    }

    #[test]
    fn autoformat_applies_the_requested_border_and_can_undo_only_the_conversion() {
        for (keys, style) in [("---", BorderStyle::Single), ("===", BorderStyle::Double), ("***", BorderStyle::Dotted), ("___", BorderStyle::Thick)] {
            for prefix in ["", "Previous\n"] {
                let mut edit = typed(&format!("{prefix}{keys}\n"));
                assert_eq!(line(&edit, 0).map(|border| border.style), Some(style));
                assert!(line(&edit, 1).is_none());
                let rows = raw_rows(&edit);
                assert_eq!(rows, [prefix.trim_end(), ""]);
                run(&mut edit, "edit.undo", json!({}));
                let mut plain = vec![keys, ""];
                if !prefix.is_empty() {
                    plain.insert(0, prefix.trim_end());
                }
                assert_eq!(raw_rows(&edit), plain);
                assert!(edit.doc.body.iter().all(|b| b.as_para().unwrap().props.borders.is_none()));
                assert_eq!(edit.sel.drag.end, Pos::body(plain.len() - 1, 0));
                run(&mut edit, "edit.undo", json!({}));
                plain.pop();
                assert_eq!(raw_rows(&edit), plain);
            }
        }
        let edit = typed("Previous\n---\nNext");
        assert_eq!(raw_rows(&edit), ["Previous", "Next"]);
    }

    #[test]
    fn tracked_border_conversion_preserves_deleted_characters_and_retains_the_right_style_history() {
        for prefix in ["", "Earlier\n"] {
            let mut edit = typed(&format!("{prefix}---"));
            track(&mut edit);
            typ(&mut edit, "\n");
            let row = usize::from(!prefix.is_empty());
            assert!(line(&edit, 0).is_some() && p(&edit, 0).props.fmt_change.is_some());
            deleted(&edit, row, "---");
            if row == 1 {
                typ(&mut edit, "\n");
                assert_eq!(raw_rows(&edit), ["Earlier", "---", ""]);
                assert_eq!(edit.sel.drag.end, Pos::body(2, 0));
                run(&mut edit, "edit.undo", json!({}));
            }
            run(&mut edit, "review.rejectAll", json!({}));
            assert_eq!(raw_rows(&edit).last().unwrap(), "---");
            assert!(line(&edit, 0).is_none());
            run(&mut edit, "edit.undo", json!({}));
            run(&mut edit, "review.acceptAll", json!({}));
            assert!(line(&edit, 0).is_some());
        }
        let mut edit = s();
        track(&mut edit);
        typ(&mut edit, "---\n");
        assert_eq!(raw_rows(&edit), ["", ""]);
        assert!(p(&edit, 0).props.fmt_change.is_some() && line(&edit, 0).is_some());
        run(&mut edit, "review.rejectAll", json!({}));
        assert!(line(&edit, 0).is_none());
        for case in ["same author", "second author", "no formatting markup"] {
            let mut edit = typed("---");
            track(&mut edit);
            edit.author = "Rosa".into();
            let revised_align = match case {
                "no formatting markup" => {
                    edit.prefs.markup.track_formatting = false;
                    None
                }
                _ => {
                    run(&mut edit, "para.align", json!({"value":"center"}));
                    p(&edit, 0).props.fmt_change.as_ref().map(|c| c.edit.revision)
                }
            };
            if case == "second author" {
                edit.author = "Milo".into();
            }
            typ(&mut edit, "\n");
            deleted(&edit, 0, "---");
            assert!(line(&edit, 0).is_some());
            let change = p(&edit, 0).props.fmt_change.as_ref();
            let expected_align = (case == "second author").then_some(Align::Center);
            match case {
                "same author" => assert_eq!(change.map(|c| (c.edit.revision, c.edit.previous.align)), Some((revised_align.unwrap(), None))),
                "second author" => {
                    let change = change.unwrap();
                    assert_eq!(change.edit.previous.align, expected_align);
                    assert_eq!(edit.doc.revisions[change.edit.revision as usize].author, "Milo");
                }
                _ => assert!(change.is_none()),
            }
            assert!(change.is_none_or(|c| c.edit.previous.borders.and_then(|b| b.outer[2]).is_none()));
            run(&mut edit, "review.rejectAll", json!({}));
            assert_eq!(
                (p(&edit, 0).text.as_str(), p(&edit, 0).props.align, line(&edit, 0).is_some()),
                ("---", expected_align, case == "no formatting markup")
            );
        }
    }

    #[test]
    fn convertible_lines_in_locked_ancestors_refuse_editing_without_mutation() {
        let mut edit = Session::new(Document::from_text("Outer\nStart\n---\nEnd\nFooter"));
        for (tag, a, b) in [("protected", Pos::body(0, 0), Pos::body(4, 6)), ("editable", Pos::body(1, 0), Pos::body(3, 3))] {
            edit.sel = crate::Selection::new(a, b);
            run(&mut edit, "developer.richText", json!({"tag":tag}));
        }
        run(&mut edit, "developer.properties", json!({"control":"protected","lockEdit":true}));
        let snapshot = edit.doc.clone();
        for command in ["text.backspace", "text.newParagraph"] {
            edit.sel = crate::Selection::caret(Pos::body(2, 3));
            assert!(edit.run(command, &json!({})).is_err(), "{command}");
            assert_eq!(edit.doc, snapshot);
        }
        assert_eq!((p(&edit, 2).text.as_str(), line(&edit, 2)), ("---", None));
    }

    #[test]
    fn grid_line_conversion_produces_editable_cells_and_records_a_tracked_deletion() {
        let grid = "+---+---------+";
        for tracked in [false, true] {
            let mut edit = typed(grid);
            if tracked {
                track(&mut edit);
            }
            typ(&mut edit, "\nZ");
            let table = edit.doc.body[0].as_table().unwrap();
            assert_eq!((table.rows.len(), table.grid.len()), (1, 2));
            assert!((table.grid[1] / table.grid[0] - 3.0).abs() < 0.01);
            assert_eq!(table.rows[0].cells[0].blocks[0].as_para().unwrap().text, "Z");
            if tracked {
                deleted(&edit, 1, grid);
                run(&mut edit, "caret.set", json!({"pos":Pos::body(1,grid.len())}));
                typ(&mut edit, "\n");
                assert_eq!(edit.doc.body.iter().filter(|b| b.as_table().is_some()).count(), 1);
                run(&mut edit, "edit.undo", json!({}));
                run(&mut edit, "review.rejectAll", json!({}));
                assert_eq!(edit.doc.body.len(), 2);
                assert!(edit.doc.body[0].as_table().is_some());
                assert_eq!(p(&edit, 1).text, grid);
            } else {
                assert!(p(&edit, 1).is_empty());
                for _ in 0..2 {
                    run(&mut edit, "edit.undo", json!({}));
                }
                assert_eq!(raw_rows(&edit), [grid, ""]);
                assert!(edit.doc.body.iter().all(|b| b.as_para().is_some()));
            }
        }
        assert_eq!(raw_rows(&typed("x +--+--+\n")), ["X +--+--+", ""]);
        assert!(typed(&format!("+{}\n", "-+".repeat(64))).doc.body.iter().all(|b| b.as_para().is_some()));
    }
}

mod tab_indentation {
    use super::*;
    use document::{ListKind, props::NumRef};

    fn indent(edit: &Session) -> (Option<f32>, Option<f32>) {
        let props = &edit.doc.para_at(&Pos::body(0, 0)).unwrap().props;
        (props.indent_left, props.indent_first)
    }

    fn enable(edit: &mut Session) {
        run(edit, "tools.autocorrect", json!({"tabIndent":true}));
    }

    #[test]
    fn first_line_tab_and_backspace_change_first_line_then_whole_paragraph_indentation() {
        let mut edit = typed("A few words");
        enable(&mut edit);
        run(&mut edit, "caret.docStart", json!({}));
        for (key, expected) in
            [("\t", (None, Some(36.0))), ("\t", (Some(36.0), Some(36.0))), ("\u{8}", (Some(36.0), Some(0.0))), ("\u{8}\u{8}", (Some(0.0), Some(0.0)))]
        {
            typ(&mut edit, key);
            assert_eq!(indent(&edit), expected);
            assert_eq!(raw_rows(&edit), ["A few words"]);
        }
        typ(&mut edit, "\t");
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(indent(&edit), (Some(0.0), Some(0.0)));
        for (on, chars) in [(true, true), (false, true), (false, false)] {
            let mut edit = typed("North\nSouth");
            if on {
                enable(&mut edit);
            }
            let after = Pos::body(1, 0);
            let props = &mut edit.doc.para_mut(StoryRef::Body, &after.path).unwrap().props;
            if chars {
                props.indent_left_chars = Some(6.0);
            } else {
                props.indent_left = Some(72.0);
            }
            edit.sel = crate::Selection::caret(after.clone());
            typ(&mut edit, "\u{8}");
            if on {
                assert_eq!(raw_rows(&edit), ["North", "South"]);
                let props = &edit.doc.para_at(&after).unwrap().props;
                assert_eq!((props.indent_left, props.indent_left_chars), (Some(36.0), Some(0.0)));
            } else {
                assert_eq!(raw_rows(&edit), ["NorthSouth"]);
            }
        }
    }

    #[test]
    fn tab_inserts_a_literal_under_formatting_protection_and_in_empty_paragraphs() {
        let mut edit = typed("North");
        enable(&mut edit);
        run(&mut edit, "text.lineBreak", json!({}));
        typ(&mut edit, "South");
        run(&mut edit, "review.restrict", json!({"mode":"none","formatting":true}));
        for cmd in ["caret.home", "caret.docStart"] {
            run(&mut edit, cmd, json!({}));
            typ(&mut edit, "\t");
        }
        assert_eq!(edit.doc.plain_text(StoryRef::Body), "\tNorth\n\tSouth");
        assert_eq!(indent(&edit), (None, None));
        edit.doc.para_mut(StoryRef::Body, &Pos::body(0, 0).path).unwrap().props.indent_left = Some(36.0);
        typ(&mut edit, "\u{8}\u{8}");
        assert_eq!(edit.doc.plain_text(StoryRef::Body), "North\n\tSouth");
        assert_eq!(indent(&edit), (Some(36.0), None));
        for (mut edit, on, keys, expected) in [
            (s(), true, "\tText", "\tText"),
            (typed("Route"), false, "\t", "\tRoute"),
            (style_inherited_list(ListKind::Numbered, false), true, "\t", "\tAlpha\nBeta"),
        ] {
            if on {
                enable(&mut edit);
            }
            run(&mut edit, "caret.docStart", json!({}));
            typ(&mut edit, keys);
            assert_eq!(edit.doc.plain_text(StoryRef::Body), expected);
            assert_eq!(indent(&edit), (None, None));
        }
    }

    #[test]
    fn later_line_tab_indents_the_paragraph_or_promotes_the_list_but_cell_tab_navigates() {
        let mut edit = typed(&"A line continues into the next row on this page. ".repeat(8));
        enable(&mut edit);
        for key in ["caret.docStart", "caret.down", "caret.home"] {
            run(&mut edit, key, json!({}));
        }
        assert!(edit.sel.drag.end.off > 0);
        typ(&mut edit, "\t");
        assert_eq!(indent(&edit), (Some(36.0), None));
        assert!(!edit.doc.plain_text(StoryRef::Body).contains('\t'));
        let mut edit = typed("North");
        enable(&mut edit);
        run(&mut edit, "text.lineBreak", json!({}));
        typ(&mut edit, "South");
        run(&mut edit, "caret.home", json!({}));
        typ(&mut edit, "\t");
        assert_eq!(indent(&edit), (Some(36.0), None));
        run(&mut edit, "caret.right", json!({}));
        typ(&mut edit, "\t");
        assert_eq!(edit.doc.plain_text(StoryRef::Body), "North\nS\touth");
        for invalid_level in [false, true] {
            let mut edit = style_inherited_list(ListKind::Numbered, false);
            enable(&mut edit);
            if invalid_level {
                let list = Arc::make_mut(&mut edit.doc.styles).styles.iter_mut().find(|style| style.id == "ListBase").unwrap();
                list.para.numbering = list.para.numbering.map(|n| NumRef::new(n.num(), u8::MAX));
            }
            for cmd in ["caret.docStart", "caret.end", "text.lineBreak"] {
                run(&mut edit, cmd, json!({}));
            }
            typ(&mut edit, "Other");
            run(&mut edit, "caret.home", json!({}));
            typ(&mut edit, "\t");
            let item = |edit: &Session, i| edit.doc.para_at(&Pos::body(i, 0)).unwrap().props.numbering.unwrap();
            assert_eq!(item(&edit, 0).level(), if invalid_level { 8 } else { 1 });
            assert!(!edit.doc.plain_text(StoryRef::Body).contains('\t'));
            assert_eq!(indent(&edit), (None, None));
            if invalid_level {
                let num = item(&edit, 0).num();
                for (row, verb) in [(1, "text.tab"), (0, "text.tab"), (0, "outline.demote")] {
                    let at = Pos::body(row, 0);
                    edit.doc.para_mut(StoryRef::Body, &at.path).unwrap().props.numbering = Some(NumRef::new(num, u8::MAX));
                    edit.sel = crate::Selection::caret(at);
                    if row == 0 && verb == "text.tab" {
                        run(&mut edit, "caret.down", json!({}));
                        run(&mut edit, "caret.home", json!({}));
                        assert_eq!(edit.sel.drag.end, Pos::body(0, 6));
                    }
                    run(&mut edit, verb, json!({}));
                    assert_eq!(item(&edit, row).level(), 8);
                }
            }
        }
        let mut edit = typed("+--+--+\nZ");
        enable(&mut edit);
        run(&mut edit, "caret.home", json!({}));
        typ(&mut edit, "\t");
        assert_eq!(edit.sel.drag.end.path.cell().map(|(_, r, c)| (r, c)), Some((0, 1)));
        let p = edit.doc.body[0].as_table().unwrap().rows[0].cells[0].blocks[0].as_para().unwrap();
        assert_eq!((p.text.as_str(), p.props.indent_left, p.props.indent_first), ("Z", None, None));
    }
}

fn texts(session: &Session) -> Vec<String> {
    super::body_texts(session).into_iter().map(str::to_lowercase).collect()
}

mod heading_autostyle {
    use super::*;
    use document::{
        ListKind,
        props::{Align, NumRef},
    };

    fn enabled(keys: &str) -> Session {
        let mut edit = s();
        run(&mut edit, "tools.autocorrect", json!({"headingStyles":true}));
        typ(&mut edit, keys);
        edit
    }

    fn para(edit: &Session, row: usize) -> &document::Paragraph {
        edit.doc.para_at(&Pos::body(row, 0)).unwrap()
    }

    fn style(edit: &Session, row: usize) -> Option<&str> {
        para(edit, row).props.style.as_deref()
    }

    fn headings(edit: &Session) -> Vec<(usize, &str)> {
        edit.doc
            .body
            .iter()
            .enumerate()
            .filter_map(|(i, b)| b.as_para()?.props.style.as_deref().filter(|s| s.starts_with("Heading")).map(|s| (i, s)))
            .collect()
    }

    fn go(edit: &mut Session, row: usize, off: usize) {
        run(edit, "caret.set", json!({"pos":Pos::body(row,off)}));
    }

    #[test]
    fn short_body_lines_become_headings_only_after_a_second_enter_when_enabled() {
        for (line, tabs, rank) in [("Overview", 0, "Heading1"), ("Field methods", 1, "Heading2"), ("Equipment 2", 2, "Heading3")] {
            let edit = enabled(&format!("{}{line}\n\nWords", "\t".repeat(tabs)));
            assert_eq!(raw_rows(&edit), [line, "Words"]);
            assert_eq!(headings(&edit), [(0, rank)]);
            if tabs == 1 {
                let mut edit = enabled(&format!("\t{line}\n\n"));
                assert_eq!(edit.sel.drag.end, Pos::body(1, 0));
                run(&mut edit, "edit.undo", json!({}));
                assert!(headings(&edit).is_empty());
                assert_eq!(edit.doc.plain_text(StoryRef::Body), format!("\t{line}\n\n"));
                assert_eq!(edit.sel.drag.end, Pos::body(2, 0));
            }
        }
        let title = "Notes on the coastal survey";
        assert_eq!(headings(&enabled(&format!("{title}\n\n"))), [(0, "Heading1")]);
        assert!(headings(&enabled(&format!("{title} map\n\n"))).is_empty());
        assert!(headings(&enabled("Overview\nWords")).is_empty());
        let default = typed("Overview\n\n");
        assert_eq!(raw_rows(&default), ["Overview", "", ""]);
        assert!(headings(&default).is_empty());
    }

    #[test]
    fn a_list_punctuation_outline_level_and_protected_style_can_exclude_automatic_headings() {
        for keys in ["Dear Madam,\n\n", "What time?\n\n", "\t\t\tDeep\n\n", "* Item\n\n"] {
            assert!(headings(&enabled(keys)).is_empty(), "{keys:?}");
        }
        let mut edit = enabled("");
        run(&mut edit, "para.style", json!({"style":"Quote"}));
        typ(&mut edit, "Words\n\n");
        assert_eq!(style(&edit, 0), Some("Quote"));
        let mut edit = enabled("");
        let num = Arc::make_mut(&mut edit.doc.numbering).try_add_list(ListKind::Bullet).unwrap();
        Arc::make_mut(&mut edit.doc.styles).get_mut("Normal").unwrap().para.numbering = Some(NumRef::new(num, 0));
        typ(&mut edit, "Item\n\n");
        assert!(headings(&edit).is_empty());
        for (level, expected) in [(0, None), (8, None), (9, Some("Heading1")), (u8::MAX, Some("Heading1"))] {
            let mut edit = enabled("Overview\n");
            edit.doc.para_mut(StoryRef::Body, &Pos::body(0, 0).path).unwrap().props.outline_level = Some(level);
            typ(&mut edit, "\n");
            assert_eq!(style(&edit, 0), expected);
        }
        let mut edit = enabled("");
        run(&mut edit, "review.restrict", json!({"mode":"none","formatting":true,"lockedStyles":["Heading1"]}));
        typ(&mut edit, "Reserved\n\n\tAllowed\n\n");
        assert_eq!(style(&edit, 0), None);
        assert!(headings(&edit).iter().any(|&(i, s)| s == "Heading2" && para(&edit, i).text == "Allowed"));
    }

    #[test]
    fn tracked_headings_rollback_existing_tabs_and_preserve_earlier_formatting_by_other_authors() {
        for (existing_tab, insert_tab, prior, same_author) in [
            (false, false, false, true),
            (true, false, false, true),
            (false, true, false, true),
            (false, false, true, false),
            (false, true, true, false),
            (false, true, true, true),
        ] {
            let mut edit = enabled(if existing_tab { "\tMethods\n" } else { "Methods\n" });
            run(&mut edit, "review.trackChanges", json!({"value":true}));
            edit.author = "Rosa".into();
            if prior {
                go(&mut edit, 0, 0);
                run(&mut edit, "para.align", json!({"value":"center"}));
            }
            if !same_author {
                edit.author = "Milo".into();
            }
            if insert_tab {
                go(&mut edit, 0, 0);
                typ(&mut edit, "\t");
            }
            go(&mut edit, 1, 0);
            typ(&mut edit, "\n");
            let p = para(&edit, 0);
            assert_eq!(p.props.style.as_deref(), Some(if existing_tab || insert_tab { "Heading2" } else { "Heading1" }));
            assert_eq!(p.text, if existing_tab { "\tMethods" } else { "Methods" });
            let change = p.props.fmt_change.as_ref().unwrap();
            let original_align = (prior && !same_author).then_some(Align::Center);
            assert_eq!((change.edit.previous.style.as_deref(), change.edit.previous.align), (None, original_align));
            assert_eq!(edit.doc.revisions[change.edit.revision as usize].author, if same_author { "Rosa" } else { "Milo" });
            if existing_tab {
                assert!(p.props_of_char(0).del.is_some());
            }
            run(&mut edit, "review.rejectAll", json!({}));
            let p = para(&edit, 0);
            assert_eq!(
                (p.text.as_str(), p.props.style.as_deref(), p.props.align),
                (if existing_tab { "\tMethods" } else { "Methods" }, None, original_align)
            );
        }
        let mut edit = enabled("Old overview\n");
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        go(&mut edit, 0, 3);
        typ(&mut edit, "\u{8}\u{8}\u{8}");
        go(&mut edit, 1, 0);
        typ(&mut edit, "\n");
        assert!(headings(&edit).is_empty());
    }

    #[test]
    fn the_editable_region_can_split_without_restyling_its_protected_neighbor() {
        let mut edit = Session::new(Document::from_text("Title\nA\nEnd."));
        run(&mut edit, "tools.autocorrect", json!({"headingStyles":true}));
        edit.sel = crate::Selection::new(Pos::body(0, 5), Pos::body(2, 0));
        run(&mut edit, "review.restrict", json!({"exception":"add"}));
        run(&mut edit, "review.restrict", json!({"mode":"readOnly"}));
        run(&mut edit, "select.text", json!({"text":"A"}));
        typ(&mut edit, "\n\n");
        assert_eq!(edit.doc.body.len(), 5);
        assert!(headings(&edit).is_empty());
        typ(&mut edit, "---\n");
        assert!(para(&edit, 2).props.borders.and_then(|b| b.outer[2]).is_some());
        assert_eq!(edit.doc.plain_text(StoryRef::Body).replace(document::para::OBJ, ""), "Title\n\n\n\nEnd.");
    }
}

mod typing_sequences {
    use super::*;

    #[test]
    fn arrow_bullets_smileys_and_soft_breaks_each_preserve_the_expected_list_structure() {
        for (trigger, bullet) in [(">", "➢"), ("->", "➔"), ("=>", "⇨")] {
            let edit = typed(&format!("{trigger} entry\nnext"));
            assert_eq!(paras(&edit), [para("Entry", Some(0)), para("next", Some(0))]);
            assert_eq!(label_at(&edit, 0), bullet);
        }
        let edit = typed("* a\n\n> b");
        assert_eq!((label_at(&edit, 0), label_at(&edit, 1)), ("•", "➢"));
        for (keys, glyph) in [(":)", "☺"), (":(", "☹"), (":|", "😐"), (":-)", "☺")] {
            for word in ["", "status"] {
                let input = format!("log {word}{keys} ");
                assert_eq!(raw_rows(&typed(&input)), [format!("Log {word}{glyph} ")]);
            }
        }
        assert_eq!(paras(&typed("* \nOrdinary")), [para("Ordinary", None)]);
        let mut edit = typed("* Started");
        run(&mut edit, "text.lineBreak", json!({}));
        typ(&mut edit, "kept\nnext");
        assert_eq!(paras(&edit), [para("Started\nkept", Some(0)), para("next", Some(0))]);
    }

    #[test]
    fn large_mixed_input_combines_text_replacements_indents_and_list_keystrokes() {
        let mut edit = s();
        let prose = "The marina's offices are always busy when the tide turns. ";
        typ(&mut edit, &format!("Dispatch\n{}\nSupplies:\n* Rope, 1/2 spool\nThe 1st box\n\tSpare hook\nSpare plank\n", prose.repeat(24)));
        run(&mut edit, "text.backTab", json!({}));
        typ(&mut edit, "Coffee\n\nSchedule:\n1. Sound the bell\nUnlock the gate\n\tBring the tools\n");
        run(&mut edit, "text.backTab", json!({}));
        typ(&mut edit, "File the report\n\n---\nBy noon it rained -- hard.\na. Inspect the sail\nCheck the hull\n\n");
        typ(&mut edit, &format!("Closing. teh office shut. {}\n* note again\nother\n\n\nFinish.", prose.repeat(12)));
        let expected = [
            ("Dispatch", None),
            ("The marina’s offices", None),
            ("Supplies:", None),
            ("Rope, ½ spool", Some(0)),
            ("The 1st box", Some(0)),
            ("Spare hook", Some(1)),
            ("Spare plank", Some(1)),
            ("Coffee", Some(0)),
            ("Schedule:", None),
            ("Sound the bell", Some(0)),
            ("Unlock the gate", Some(0)),
            ("Bring the tools", Some(1)),
            ("File the report", Some(0)),
            ("By noon it rained", None),
            ("Inspect the sail", Some(0)),
            ("Check the hull", Some(0)),
            ("Closing. The office shut.", None),
            ("Note again", Some(0)),
            ("Other", Some(0)),
            ("", None),
            ("Finish.", None),
        ];
        let rows = paras(&edit);
        assert_eq!(rows.len(), expected.len());
        for (actual, (prefix, level)) in rows.iter().zip(expected) {
            assert!(actual.text.starts_with(prefix), "{:?} should start with {prefix:?}", actual.text);
            if prefix.is_empty() {
                assert!(actual.text.is_empty());
            }
            assert_eq!((actual.level, actual.list_style), (level, level.is_some()));
        }
    }

    #[test]
    fn tracked_enter_and_backspace_distinguish_new_and_existing_paragraph_marks() {
        let mut edit = typed("north");
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        typ(&mut edit, "\nsouth");
        assert_eq!(texts(&edit), ["north", "south"]);
        assert!(edit.doc.para_at(&Pos::body(0, 0)).unwrap().mark.ins.is_some());
        typ(&mut edit, "\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}");
        assert_eq!(texts(&edit), ["north"]);
        typ(&mut edit, "\n");
        run(&mut edit, "review.rejectAll", json!({}));
        assert_eq!(texts(&edit), ["north"]);
        let mut edit = typed("north\nsouth");
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        run(&mut edit, "caret.set", json!({"pos":Pos::body(1,0)}));
        typ(&mut edit, "\u{8}");
        assert_eq!(texts(&edit), ["north", "south"]);
        assert_eq!(edit.sel.drag.end, Pos::body(0, 5));
        assert!(edit.doc.para_at(&Pos::body(0, 0)).unwrap().mark.del.is_some());
    }
}

fn links(edit: &Session) -> Vec<(String, bool)> {
    let mut result = Vec::new();
    for block in &edit.doc.body {
        let Some(paragraph) = block.as_para() else { continue };
        let mut label = String::new();
        for (bytes, run) in paragraph.run_ranges() {
            if run.link.is_some() {
                label.push_str(&paragraph.text[bytes]);
            }
        }
        result.push((label, paragraph.mark.link.is_some()));
    }
    result
}

mod hyperlink_typing {
    use super::*;
    use document::{InlineObject, Path, para::OBJ};

    const URL: &str = "https://example.org/";

    fn pick(edit: &mut Session, text: &str) {
        run(edit, "select.text", json!({"text":text}));
    }
    fn go(edit: &mut Session, row: usize, off: usize) {
        run(edit, "caret.set", json!({"pos":Pos::body(row,off)}));
    }
    fn link(edit: &mut Session, label: &str) -> serde_json::Value {
        edit.run("insert.link", &json!({"url":URL,"text":label})).unwrap()
    }

    fn linked(edit: &Session) -> Vec<String> {
        edit.doc
            .body
            .iter()
            .filter_map(|block| block.as_para())
            .map(|p| {
                assert!(p.mark.link.is_none());
                p.run_ranges().filter(|(_, props)| props.link.is_some()).map(|(span, _)| &p.text[span]).collect()
            })
            .collect()
    }

    #[test]
    fn link_boundaries_and_paragraph_marks_keep_typing_outside_but_extend_inside() {
        let mut edit = typed("go\nlabel");
        pick(&mut edit, "label");
        run(&mut edit, "insert.link", json!({"url":URL}));
        go(&mut edit, 1, 5);
        typ(&mut edit, "\nnext");
        go(&mut edit, 1, 0);
        typ(&mut edit, "\n");
        go(&mut edit, 1, 0);
        typ(&mut edit, "above");
        assert_eq!(texts(&edit), ["go", "above", "label", "next"]);
        assert_eq!(linked(&edit), ["", "", "Label", ""]);
        let mut edit = typed("see ");
        link(&mut edit, "link");
        typ(&mut edit, " now");
        go(&mut edit, 0, 8);
        typ(&mut edit, "!");
        go(&mut edit, 0, 4);
        typ(&mut edit, "a ");
        go(&mut edit, 0, 8);
        typ(&mut edit, "x");
        go(&mut edit, 0, 11);
        typ(&mut edit, "\nmore");
        assert_eq!(texts(&edit), ["see a lixnk", "more! now"]);
        assert_eq!(linked(&edit), ["lixnk", ""]);
    }

    #[test]
    fn replacing_a_link_label_preserves_the_new_selection_formatting_and_is_tracked() {
        let mut edit = typed("go see boat and bell now");
        pick(&mut edit, "boat");
        run(&mut edit, "format.bold", json!({}));
        link(&mut edit, "Ship");
        typ(&mut edit, "!");
        assert_eq!(texts(&edit), ["go see ship! and bell now"]);
        assert_eq!(linked(&edit), ["Ship"]);
        let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
        assert_eq!(p.props_of_char(p.text.find("Ship").unwrap()).bold, Some(true));
        pick(&mut edit, "see");
        assert!(link(&mut edit, "see").get("warning").is_none());
        pick(&mut edit, "now");
        link(&mut edit, "two\nlines");
        assert_eq!(texts(&edit), ["go see ship! and bell now"]);
        pick(&mut edit, "bell");
        run(&mut edit, "format.bold", json!({}));
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        link(&mut edit, "Chime");
        let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
        assert!(p.run_ranges().any(|(span, style)| &p.text[span] == "bell" && style.del.is_some()));
        assert!(
            p.run_ranges().any(|(span, style)| &p.text[span] == "Chime" && style.bold == Some(true) && style.link.is_some() && style.ins.is_some())
        );
        let mut edit = typed("boat");
        pick(&mut edit, "boat");
        run(&mut edit, "format.bold", json!({}));
        link(&mut edit, "Ship");
        for (select, next) in [("select.all", "Barge"), ("select.word", "Ferry"), ("select.range", "Tug")] {
            let args = if select == "select.range" { json!({"anchor":Pos::body(0,0),"focus":edit.sel.drag.end}) } else { json!({}) };
            run(&mut edit, select, args);
            link(&mut edit, next);
            let row = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
            assert!(row.run_ranges().any(|(span, style)| &row.text[span] == next && style.bold == Some(true)));
        }
    }

    #[test]
    fn hyperlinking_multiple_lines_and_a_field_result_keeps_the_existing_display_text() {
        let mut multi = typed("north\nsouth");
        run(&mut multi, "select.all", json!({}));
        let response = link(&mut multi, "both");
        assert_eq!(texts(&multi), ["north", "south"]);
        assert_eq!(linked(&multi), ["North", "south"]);
        let warning = response["warning"].as_str().unwrap();
        assert!(!warning.is_empty());
        assert_eq!(multi.status, warning);
        let mut manual = typed("north");
        run(&mut manual, "text.lineBreak", json!({}));
        typ(&mut manual, "south");
        run(&mut manual, "select.all", json!({}));
        link(&mut manual, "both");
        assert_eq!(manual.doc.plain_text(StoryRef::Body), "north\nsouth");
        let mut doc = Document::from_text("See ");
        let p = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        let props = Default::default();
        let start = p.len();
        p.insert_object(
            start,
            InlineObject::FieldStart { form: String::new(), instr: "ADDIN ZOTERO_ITEM CSL_CITATION {}".into(), locked: false, dirty: false },
            &props,
        )
        .unwrap();
        let n = p.insert_text(p.len(), "(Marin 2021)", &props).unwrap();
        p.insert_object(start + OBJ.len_utf8() + n, InlineObject::FieldEnd, &props).unwrap();
        let mut edit = Session::new(doc);
        pick(&mut edit, "Marin");
        link(&mut edit, "Blake");
        assert_eq!(edit.doc.plain_text(StoryRef::Body), "See (Marin 2021)");
        assert_eq!(edit.doc.field_ranges(StoryRef::Body).len(), 1);
    }
}

fn with_bold(text: &str, from: usize, to: usize, caret: usize) -> Session {
    let mut edit = Session::new(Document::from_text(text));
    run(&mut edit, "select.range", json!({"anchor":Pos::body(0,from),"focus":Pos::body(0,to)}));
    run(&mut edit, "format.bold", json!({"value":true}));
    run(&mut edit, "caret.set", json!({"pos":Pos::body(0,caret)}));
    edit
}

fn bold_at(edit: &Session, offset: usize) -> bool {
    let first = edit.doc.body[0].as_para().expect("typed text belongs to the first paragraph");
    first.props_of_char(offset).bold.unwrap_or_default()
}

mod backspace_context {
    use super::*;

    fn go(edit: &mut Session, row: usize, offset: usize) {
        run(edit, "caret.set", json!({"pos":Pos::body(row,offset)}));
    }

    fn mark(edit: &mut Session, a: Pos, b: Pos) {
        run(edit, "select.range", json!({"anchor":a,"focus":b}));
    }

    fn bold_state(edit: &mut Session) -> bool {
        edit.run("format.state", &json!({})).unwrap()["bold"].as_bool().unwrap()
    }

    #[test]
    fn a_column_selection_spanning_wrapped_lines_is_not_a_single_line_selection() {
        let mut edit = typed("North east south west center triangle square circle octagon trapezoid rhombus pentagon hexagon");
        let geometry = edit.layout();
        let length = edit.doc.para_at(&Pos::body(0, 0)).unwrap().len();
        let carets = (0..=length).filter_map(|off| geometry.caret_on(&Pos::body(0, off), 0).map(|caret| (off, caret.top)));
        let row = carets.clone().next().unwrap();
        let lower = carets.filter(|entry| entry.1 != row.1).nth(10).unwrap().0;
        run(&mut edit, "select.column", json!({"anchor":Pos::body(0,row.0),"focus":Pos::body(0,lower)}));
        let segments = edit.column_segments().unwrap();
        assert_eq!(segments.len(), 2);
        assert!(segments.iter().all(|(a, b)| a.path == Pos::body(0, 0).path && b.path == a.path));
        assert!(!crate::cmd::insert::selection_is_one_line(&edit));
    }

    #[test]
    fn selecting_creates_a_typing_undo_boundary_but_inspection_does_not() {
        let mut edit = typed("route");
        let prefix = "ro";
        run(&mut edit, "select.text", json!({"text":"ut"}));
        typ(&mut edit, "X");
        assert_eq!(raw_rows(&edit), [format!("{prefix}Xe")]);
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), ["route"]);
        assert_eq!(edit.selected_text(), "ut");
        assert!(edit.can_undo());
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), [""]);
        let mut edit = typed("route");
        run(&mut edit, "document.inspect", json!({}));
        typ(&mut edit, "X");
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), [""]);
    }

    #[test]
    fn undo_and_redo_restore_pending_bold_and_a_no_op_does_not_dirty_the_document() {
        for redo in [false, true] {
            let mut edit = s();
            run(&mut edit, "format.bold", json!({"value":true}));
            run(&mut edit, "edit.undo", json!({}));
            assert_ne!(edit.typing_props().bold, Some(true));
            if redo {
                run(&mut edit, "edit.redo", json!({}));
            }
            typ(&mut edit, "bay");
            assert_eq!(raw_rows(&edit), ["bay"]);
            assert_eq!(bold_at(&edit, 0), redo);
        }
        let mut edit = typed("route");
        go(&mut edit, 0, 0);
        edit.dirty = false;
        let depth = edit.undo_depth();
        typ(&mut edit, "\u{8}");
        assert_eq!(edit.undo_depth(), depth);
        assert!(!edit.dirty);
        assert_eq!(raw_rows(&edit), ["route"]);
    }

    #[test]
    fn formatting_carries_only_from_the_most_recent_deleted_character() {
        for (text, formatted, caret, second_delete, insert, want, off, bold) in [
            ("Top end", (0, 3), 4, false, "X", "TopXend", 3, false),
            ("top End", (4, 7), 5, false, "XY", "top XYnd", 4, true),
            ("Top end", (0, 3), 4, true, "X", "ToXend", 2, true),
            ("Ab c", (0, 2), 3, false, "X", "AbXc", 2, false),
        ] {
            let mut edit = with_bold(text, formatted.0, formatted.1, caret);
            if text == "Ab c" {
                mark(&mut edit, Pos::body(0, 3), Pos::body(0, 4));
                run(&mut edit, "format.bold", json!({"value":true}));
                go(&mut edit, 0, caret);
            }
            typ(&mut edit, if second_delete { "\u{8}\u{8}" } else { "\u{8}" });
            assert_eq!(bold_state(&mut edit), bold);
            typ(&mut edit, insert);
            assert_eq!(raw_rows(&edit), [want]);
            assert!((off..off + insert.len()).all(|idx| bold_at(&edit, idx) == bold));
        }
        for verb in ["text.delete", "text.backspace"] {
            let mut edit = with_bold("Top end", 0, 3, 3);
            mark(&mut edit, Pos::body(0, 3), Pos::body(0, 5));
            run(&mut edit, verb, json!({}));
            typ(&mut edit, "X");
            assert!(bold_at(&edit, 3));
        }
        let mut edit = with_bold("Top end", 0, 3, 3);
        run(&mut edit, "text.delete", json!({}));
        typ(&mut edit, "X");
        assert_eq!(raw_rows(&edit), ["TopXend"]);
        assert!(bold_at(&edit, 3));
        let mut edit = with_bold("Top end", 0, 3, 4);
        typ(&mut edit, "\u{8}");
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(edit.sel.drag.end, Pos::body(0, 4));
        assert_eq!(edit.pending_props().cloned(), None);
        let mut edit = with_bold("Top end", 0, 3, 4);
        typ(&mut edit, "\u{8}");
        for command in ["caret.right", "caret.left"] {
            run(&mut edit, command, json!({}));
        }
        assert_eq!(edit.typing_props().bold, Some(true));
        typ(&mut edit, "X");
        assert!(bold_at(&edit, 3));
    }

    #[test]
    fn no_op_backspace_variants_keep_pending_format_but_a_successful_join_or_word_delete_resets_it() {
        for cmd in ["text.backspace", "text.deleteWordBack"] {
            let mut edit = with_bold("Ab tack", 0, 1, 1);
            typ(&mut edit, "\u{8}");
            run(&mut edit, cmd, json!({}));
            assert!(bold_state(&mut edit));
            typ(&mut edit, "X");
            assert_eq!(raw_rows(&edit), ["Xb tack"]);
            assert!(bold_at(&edit, 0) && !bold_at(&edit, 1));
            let mut edit = Session::new(Document::from_text("bay"));
            run(&mut edit, "format.bold", json!({"value":true}));
            run(&mut edit, cmd, json!({}));
            typ(&mut edit, "X");
            assert_eq!(raw_rows(&edit), ["Xbay"]);
            assert!(bold_at(&edit, 0) && !bold_at(&edit, 1));
            let mut edit = Session::new(Document::from_text("ending\nAb"));
            mark(&mut edit, Pos::body(1, 0), Pos::body(1, 2));
            run(&mut edit, "format.bold", json!({"value":true}));
            go(&mut edit, 1, 1);
            typ(&mut edit, "\u{8}");
            run(&mut edit, cmd, json!({}));
            typ(&mut edit, "X");
            assert_eq!(raw_rows(&edit), ["endingXb"]);
            assert!(!bold_at(&edit, 6) && bold_at(&edit, 7));
        }
        let mut edit = with_bold("ok pi Ab", 6, 7, 7);
        typ(&mut edit, "\u{8}");
        run(&mut edit, "text.deleteWordBack", json!({}));
        typ(&mut edit, "X");
        assert_eq!(raw_rows(&edit), ["ok Xb"]);
        assert!(!bold_at(&edit, 3));
    }

    #[test]
    fn movement_and_navigation_clear_carried_formatting_only_when_the_caret_changes() {
        for (change, expected, bold) in [
            ("find match", "y plain Q", false),
            ("find none", "Qy plain word", true),
            ("direct", "y plain Qword", false),
            ("go and return", "Qy plain word", false),
            ("same location", "Qy plain word", true),
        ] {
            let mut edit = with_bold("Xy plain word", 0, 1, 1);
            typ(&mut edit, "\u{8}");
            match change {
                "find match" => run(&mut edit, "edit.find", json!({"text":"word"})),
                "find none" => run(&mut edit, "edit.find", json!({"text":"absent"})),
                "direct" => edit.sel = crate::Selection::caret(Pos::body(0, 8)),
                "go and return" => {
                    edit.set_selection(crate::Selection::caret(Pos::body(0, 8)));
                    edit.set_selection(crate::Selection::caret(Pos::body(0, 0)));
                }
                _ => edit.set_selection(crate::Selection::caret(Pos::body(0, 0))),
            }
            assert_eq!(edit.typing_props().bold == Some(true), bold, "{change}");
            typ(&mut edit, "Q");
            assert_eq!(raw_rows(&edit), [expected]);
            assert_eq!(bold_at(&edit, expected.find('Q').unwrap()), bold);
        }
        let mut edit = with_bold("Xy plain\nword", 0, 1, 1);
        typ(&mut edit, "\u{8}");
        run(&mut edit, "edit.goto", json!({"paragraph":2}));
        assert_eq!(edit.sel, crate::Selection::caret(Pos::body(1, 0)));
        typ(&mut edit, "Q");
        let p = edit.doc.para_at(&Pos::body(1, 0)).unwrap();
        assert_eq!(p.text, "Qword");
        assert_ne!(p.props_of_char(0).bold, Some(true));
    }

    #[test]
    fn a_successful_paste_uses_the_clipboard_style_and_failed_pastes_keep_the_local_style() {
        let mut edit = with_bold("hello word Cabin", 11, 16, 0);
        mark(&mut edit, Pos::body(0, 11), Pos::body(0, 16));
        run(&mut edit, "edit.copy", json!({}));
        go(&mut edit, 0, 8);
        typ(&mut edit, "\u{8}");
        run(&mut edit, "edit.paste", json!({}));
        typ(&mut edit, "!");
        assert_eq!(raw_rows(&edit), ["hello wCabin!rd Cabin"]);
        assert!(bold_at(&edit, 7) && bold_at(&edit, 12));
        for mode in ["text", "empty", "internal empty"] {
            let mut edit = with_bold("ab Cd", 3, 4, 4);
            typ(&mut edit, "\u{8}");
            match mode {
                "text" => run(&mut edit, "edit.paste", json!({"text":"zz"})),
                "empty" => assert!(edit.run("edit.paste", &json!({})).is_err()),
                _ => assert!(crate::cmd::paste::paste_content(&mut edit, &json!({})).is_err()),
            }
            if mode == "internal empty" {
                assert_eq!(edit.waiting().and_then(|p| p.bold), Some(true));
            }
            typ(&mut edit, "!");
            assert_eq!(raw_rows(&edit), [if mode == "text" { "ab zz!d" } else { "ab !d" }]);
            assert!((3..if mode == "text" { 6 } else { 4 }).all(|i| bold_at(&edit, i) == (mode != "text")));
        }
    }

    #[test]
    fn undo_and_refused_edits_keep_pending_formatting_at_the_original_caret() {
        let mut edit = with_bold("ab Cd", 3, 4, 4);
        typ(&mut edit, "\u{8}YX");
        assert_eq!(raw_rows(&edit), ["ab YXd"]);
        assert!(bold_at(&edit, 3) && bold_at(&edit, 4) && !bold_at(&edit, 5));
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), ["ab d"]);
        typ(&mut edit, "Z");
        assert_eq!(raw_rows(&edit), ["ab Zd"]);
        assert!(bold_at(&edit, 3));
        let mut edit = with_bold("abC", 2, 3, 3);
        mark(&mut edit, Pos::body(0, 0), Pos::body(0, 3));
        run(&mut edit, "developer.richText", json!({"tag":"locked"}));
        let marker = document::para::OBJ.len_utf8();
        go(&mut edit, 0, marker + 3);
        typ(&mut edit, "\u{8}");
        run(&mut edit, "developer.properties", json!({"control":"locked","lockEdit":true}));
        for restore_manually in [false, true] {
            if restore_manually {
                go(&mut edit, 0, marker + 1);
                edit.set_pending_props(document::CharProps { bold: Some(true), ..Default::default() });
            }
            let doc = edit.doc.clone();
            let selection = edit.sel.clone();
            assert_eq!(edit.waiting().and_then(|p| p.bold), Some(true));
            assert!(edit.run("text.backspace", &json!({})).is_err());
            assert_eq!((edit.doc.clone(), edit.sel.clone()), (doc, selection));
            assert_eq!(edit.waiting().and_then(|p| p.bold), Some(true));
        }
    }

    #[test]
    fn backspacing_tracked_text_distinguishes_a_deletion_from_removing_ones_own_insertion() {
        for move_caret in [false, true] {
            let mut edit = with_bold("xy Abc", 3, 6, 4);
            run(&mut edit, "review.trackChanges", json!({"value":true}));
            typ(&mut edit, "\u{8}");
            assert!(bold_state(&mut edit));
            if move_caret {
                run(&mut edit, "caret.right", json!({}));
                run(&mut edit, "caret.left", json!({}));
            }
            assert_eq!(edit.sel.drag.end, Pos::body(0, 3));
            typ(&mut edit, "X");
            let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
            assert_eq!(p.text, "xy XAbc");
            let x = p.props_of_char(3);
            assert!(x.ins.is_some() && x.del.is_none());
            assert_eq!(x.bold == Some(true), !move_caret);
            assert!(p.props_of_char(4).del.is_some() && p.props_of_char(5).del.is_none());
        }
        let mut edit = Session::new(Document::from_text("xy "));
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        go(&mut edit, 0, 3);
        run(&mut edit, "format.bold", json!({"value":true}));
        typ(&mut edit, "A");
        go(&mut edit, 0, 4);
        typ(&mut edit, "\u{8}");
        assert_eq!(raw_rows(&edit), ["xy "]);
        typ(&mut edit, "X");
        let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
        assert_eq!(p.text, "xy X");
        let x = p.props_of_char(3);
        assert!(x.ins.is_some() && x.del.is_none() && x.bold == Some(true));
    }
}

mod unicode_backspace {
    use super::*;

    #[test]
    fn editing_signs_in_myanmar_indic_and_khmer_and_moving_by_syllable() {
        for (input, part, remaining) in
            [("ကြေ့", "ကြေ", Some("ကြ")), ("क्षि", "क्ष", Some("क्")), ("\u{1781}\u{17D2}\u{1798}\u{17C2}", "\u{1781}\u{17D2}\u{1798}", None)]
        {
            let mut edit = typed(input);
            typ(&mut edit, "\u{8}");
            assert_eq!(raw_rows(&edit), [part]);
            if let Some(remaining) = remaining {
                typ(&mut edit, "\u{8}");
                assert_eq!(raw_rows(&edit), [remaining]);
                typ(&mut edit, input.strip_prefix(remaining).unwrap());
                assert_eq!(raw_rows(&edit), [input]);
            }
        }
        let mut edit = typed("မာစာ");
        for (command, offset) in [("caret.left", 6), ("caret.left", 0), ("caret.right", 6)] {
            run(&mut edit, command, json!({}));
            assert_eq!(edit.sel.drag.end.off, offset);
        }
        run(&mut edit, "text.delete", json!({}));
        assert_eq!(raw_rows(&edit), ["မာ"]);
    }

    #[test]
    fn an_arabic_mark_inherits_its_cluster_run_but_a_latin_letter_keeps_its_own_direction() {
        let mut edit = typed("بَ");
        let path = edit.sel.drag.end.path.clone();
        for r in &mut edit.doc.para_mut(StoryRef::Body, &path).unwrap().runs {
            r.props.rtl = Some(true);
        }
        typ(&mut edit, "\u{8}ِ");
        let p = edit.doc.para(StoryRef::Body, &path).unwrap();
        assert_eq!(p.text, "بِ");
        assert_eq!(p.runs.len(), 1);
        assert_eq!(p.props_of_char("ب".len()).rtl, Some(true));
        typ(&mut edit, "a");
        let p = edit.doc.para(StoryRef::Body, &path).unwrap();
        assert_eq!(p.props_of_char(p.len() - 1).rtl, None);
    }

    #[test]
    fn backspace_removes_arabic_marks_individually_and_forward_delete_removes_the_cluster() {
        let codepoints = [
            0x0610, 0x064B, 0x064C, 0x064D, 0x064E, 0x064F, 0x0650, 0x0651, 0x0652, 0x065F, 0x0670, 0x06D6, 0x06DF, 0x06E7, 0x06EA, 0x0897, 0x089F,
            0x08CA, 0x08E1, 0x08E3, 0x08FF, 0x10EFA, 0x10EFF,
        ];
        for scalar in codepoints {
            let original = format!("Δ ت{}", char::from_u32(scalar).unwrap());
            let mut edit = typed(&original);
            typ(&mut edit, "\u{8}");
            assert_eq!(raw_rows(&edit), ["Δ ت"], "U+{scalar:04X}");
            assert_eq!(edit.sel.drag.end.off, "Δ ت".len());
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(raw_rows(&edit), [original]);
            run(&mut edit, "edit.redo", json!({}));
            typ(&mut edit, "ِ");
            assert_eq!(raw_rows(&edit), ["Δ تِ"]);
        }
        for marks in ["\u{0651}\u{064E}", "\u{064E}\u{0651}"] {
            let mut edit = typed(&format!("ب{marks}"));
            for expected in [format!("ب{}", marks.chars().next().unwrap()), "ب".to_owned(), String::new()] {
                typ(&mut edit, "\u{8}");
                assert_eq!(raw_rows(&edit), [expected]);
            }
            let word = format!("ب{marks}ت");
            let mut edit = typed(&word);
            let mut visited = std::collections::BTreeSet::from([edit.sel.drag.end.off]);
            for command in ["caret.right", "caret.right", "caret.left", "caret.left"] {
                run(&mut edit, command, json!({}));
                visited.insert(edit.sel.drag.end.off);
            }
            assert_eq!(visited, std::collections::BTreeSet::from([0, word.len() - "ت".len(), word.len()]));
            edit.sel = crate::Selection::caret(Pos::body(0, 0));
            run(&mut edit, "text.delete", json!({}));
            assert_eq!(raw_rows(&edit), ["ت"]);
        }
        for glyph in ["e\u{0301}", "👩‍💻", "👍🏽", "🇵🇱", "בַ"] {
            assert_eq!(raw_rows(&typed(&format!("a{glyph}\u{8}"))), ["a"], "{glyph}");
        }
    }
}

fn press(edit: &mut Session, shortcut: &str) -> Result<serde_json::Value, crate::CmdError> {
    let command = edit.registry.by_shortcut(shortcut).unwrap_or_else(|| panic!("Unregistered shortcut {shortcut}")).id;
    edit.run(command, &json!({}))
}

fn outline_key(arrow: &str) -> String {
    let modifier = if cfg!(target_os = "macos") { "Ctrl" } else { "Alt" };
    format!("{modifier}+Shift+{arrow}")
}

fn style_of(edit: &Session, row: usize) -> Option<String> {
    edit.doc.para_at(&Pos::body(row, 0)).and_then(|p| p.props.style.clone())
}

fn arrow(edit: &mut Session, key: &str) {
    let (key, extend) = key.strip_prefix("Shift+").map_or((key, false), |key| (key, true));
    if edit.math.is_some() {
        let dir = key.to_ascii_lowercase();
        run(edit, "equation.move", json!({"dir":dir}));
    } else {
        let cmd = edit.registry.by_shortcut(key).unwrap().id;
        run(edit, cmd, json!({"extend":extend}));
    }
}

fn editing(edit: &Session) -> Option<(Pos, document::math_edit::MathPos)> {
    let crate::MathEdit { at, pos, .. } = edit.math.as_ref()?;
    Some((at.clone(), pos.clone()))
}

mod keyboard_navigation {
    use super::*;
    use document::{
        Path,
        math_edit::{MathPos, units},
        para::OBJ,
    };

    fn go(edit: &mut Session, pos: Pos) {
        run(edit, "caret.set", json!({"pos":pos}));
    }

    #[test]
    fn outline_shortcuts_reorder_paragraphs_and_keep_selected_list_items_and_undo() {
        let mut edit = typed("Bay\nInlet\nCreek");
        run(&mut edit, "caret.docStart", json!({}));
        press(&mut edit, &outline_key("Down")).unwrap();
        assert_eq!(raw_rows(&edit), ["Inlet", "Bay", "Creek"]);
        assert_eq!(edit.sel.drag.end, Pos::body(1, 0));
        press(&mut edit, &outline_key("Up")).unwrap();
        assert_eq!(raw_rows(&edit), ["Bay", "Inlet", "Creek"]);
        assert!(press(&mut edit, &outline_key("Up")).is_err());
        for want in [["Inlet", "Bay", "Creek"], ["Bay", "Inlet", "Creek"]] {
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(raw_rows(&edit), want);
        }
        let mut edit = typed("1. Bay\nInlet\n\nCreek");
        run(&mut edit, "select.paragraph", json!({}));
        press(&mut edit, &outline_key("Up")).unwrap();
        assert_eq!(paras(&edit), [para("Bay", Some(0)), para("Creek", None), para("Inlet", Some(0))]);
        press(&mut edit, &outline_key("Down")).unwrap();
        assert!(press(&mut edit, &outline_key("Down")).is_err());
    }

    #[test]
    fn outline_levels_follow_the_preceding_heading_and_are_bounded() {
        let mut edit = typed("Overview\nDetails");
        run(&mut edit, "caret.docStart", json!({}));
        run(&mut edit, "para.heading2", json!({}));
        run(&mut edit, "caret.docEnd", json!({}));
        for (key, expected) in [("Left", 2), ("Right", 3), ("Left", 2), ("Left", 1)] {
            press(&mut edit, &outline_key(key)).unwrap();
            assert_eq!(style_of(&edit, 1), Some(format!("Heading{expected}")));
        }
        assert!(press(&mut edit, &outline_key("Left")).is_err());
        for target in 2..=9 {
            press(&mut edit, &outline_key("Right")).unwrap();
            assert_eq!(style_of(&edit, 1), Some(format!("Heading{target}")));
        }
        assert!(press(&mut edit, &outline_key("Right")).is_err());
        let mut edit = typed("* Bay\nInlet");
        for (key, level) in [("Right", 1), ("Left", 0)] {
            press(&mut edit, &outline_key(key)).unwrap();
            assert_eq!(paras(&edit), [para("Bay", Some(0)), para("Inlet", Some(level))]);
        }
    }

    #[test]
    fn vertical_navigation_enters_the_nearest_cell_and_shift_selects_the_first_row() {
        let mut edit = typed("Above the grid\n");
        run(&mut edit, "insert.table", json!({"rows":2,"cols":2}));
        let (table, _, _) = edit.sel.drag.end.path.cell().unwrap();
        typ(&mut edit, "a");
        for (start, key, row, col, extend) in [
            (Some("caret.docStart"), "caret.down", 0, 0, false),
            (None, "caret.down", 1, 0, false),
            (Some("caret.docEnd"), "caret.up", 1, 0, false),
            (Some("caret.docStart"), "caret.down", 0, 1, true),
        ] {
            if let Some(start) = start {
                run(&mut edit, start, json!({}));
            }
            run(&mut edit, key, json!({"extend":extend}));
            let mut expected = table.0.clone();
            expected.extend([row, col, 0]);
            assert_eq!(edit.sel.drag.end.path, Path(expected));
        }
    }

    #[test]
    fn horizontal_extension_at_a_cell_boundary_selects_character_cell_then_range() {
        let mut edit = s();
        run(&mut edit, "insert.table", json!({"rows":2,"cols":2}));
        let (table, _, _) = edit.sel.drag.end.path.cell().unwrap();
        typ(&mut edit, "ab");
        arrow(&mut edit, "Left");
        for want in [None, Some(((0, 0), (0, 0))), Some(((0, 0), (0, 1)))] {
            arrow(&mut edit, "Shift+Right");
            assert_eq!(edit.cell_range().map(|r| (r.rows, r.cols)), want);
            if want.is_none() {
                assert_eq!((edit.sel.drag.start.off, edit.sel.drag.end.off), (1, 2));
            }
        }
        let mut path = table.0;
        path.extend([1, 0, 0]);
        go(&mut edit, Pos::new(StoryRef::Body, Path(path), 0));
        arrow(&mut edit, "Shift+Right");
        assert_eq!(edit.cell_range().map(|r| (r.rows, r.cols)), Some(((1, 1), (0, 0))));
    }

    #[test]
    fn shift_f5_cycles_previous_caret_positions_after_edits() {
        let mut edit = typed("North\nBay\nInlet");
        run(&mut edit, "caret.docStart", json!({}));
        for expected in [Pos::body(2, 5), Pos::body(1, 3), Pos::body(0, 5), Pos::body(2, 5)] {
            press(&mut edit, "Shift+F5").unwrap();
            assert_eq!(edit.sel.drag.end, expected);
        }
        assert!(s().run("edit.goBack", &json!({})).is_err());
    }

    #[test]
    fn character_code_conversion_validates_inputs_and_supports_undo_and_selection() {
        if !cfg!(target_os = "macos") {
            assert_eq!(s().registry.by_shortcut("Alt+X").map(|c| c.id), Some("text.toggleUnicode"));
        }
        let mut edit = s();
        run(&mut edit, "text.insert", json!({"text":"x 00e9"}));
        for expected in ["x é", "x 00e9"] {
            run(&mut edit, "text.toggleUnicode", json!({}));
            assert_eq!(texts(&edit), [expected]);
        }
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(texts(&edit), ["x é"]);
        run(&mut edit, "text.insert", json!({"text":" U+1F600"}));
        run(&mut edit, "text.toggleUnicode", json!({}));
        assert_eq!(texts(&edit), ["x é 😀"]);
        run(&mut edit, "text.insert", json!({"text":" 2014"}));
        run(&mut edit, "select.text", json!({"text":"2014"}));
        run(&mut edit, "text.toggleUnicode", json!({}));
        assert_eq!(texts(&edit), ["x é 😀 —"]);
    }

    #[test]
    fn numeric_keypad_codes_use_the_configured_windows_code_page_and_reject_unknown_values() {
        use crate::cmd::text::oem_code_page;
        for (locale, want) in
            [(None, 437), (Some("en-US"), 437), (Some("en_GB.UTF-8"), 850), (Some("fr-FR"), 850), (Some("de"), 850), (Some("ru-RU"), 437)]
        {
            assert_eq!(oem_code_page(locale), want);
        }
        let mut edit = s();
        run(&mut edit, "text.insert", json!({"text":"caf"}));
        for (args, space) in [(json!({"code":"0233"}), true), (json!({"code":"233","oem":437}), true), (json!({"code":"155","oem":850}), false)] {
            run(&mut edit, "text.typeCode", args);
            if space {
                run(&mut edit, "text.insert", json!({"text":" "}));
            }
        }
        assert_eq!(raw_rows(&edit), ["Café Θ ø"]);
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), ["Café Θ "]);
        for bad in [json!({"code":"0"}), json!({"code":"65","oem":855}), json!({"code":"065","ansi":932}), json!({"code":"065","ansi":70000})] {
            assert!(edit.run("text.typeCode", &bad).is_err());
            assert_eq!(raw_rows(&edit), ["Café Θ "]);
        }
        for args in [json!({"code":"0185","ansi":1250,"oem":852}), json!({"code":"165","ansi":1250,"oem":852}), json!({"code":"143","oem":866})] {
            run(&mut edit, "text.typeCode", args);
        }
        assert_eq!(raw_rows(&edit), ["Café Θ ąąП"]);
    }

    #[test]
    fn arrows_skip_fully_deleted_paragraphs_but_keep_visible_empty_paragraphs() {
        for (input, last) in [("AB\nCD\nYZ", 2), ("AB\nCD\nEF\nYZ", 3)] {
            let mut edit = typed(input);
            let left = Pos::body(0, 1);
            let right = Pos::body(last, 1);
            run(&mut edit, "review.trackChanges", json!({"value":true}));
            run(&mut edit, "select.range", json!({"anchor":left,"focus":right}));
            run(&mut edit, "text.delete", json!({}));
            for index in 1..last {
                let p = edit.doc.para_at(&Pos::body(index, 0)).unwrap();
                assert!(p.mark.del.is_some() && p.runs.iter().all(|r| r.props.del.is_some()));
            }
            run(&mut edit, "review.markup", json!({"value":"noMarkup"}));
            for (from, dir, across, next) in
                [(left, "Right", Pos::body(last, 0), Pos::body(last, 2)), (right, "Left", Pos::body(0, 2), Pos::body(0, 0))]
            {
                go(&mut edit, from.clone());
                arrow(&mut edit, &format!("Shift+{dir}"));
                assert_eq!((&edit.sel.drag.start, &edit.sel.drag.end), (&from, &across));
                go(&mut edit, from);
                arrow(&mut edit, dir);
                assert!(edit.sel.is_collapsed());
                assert_eq!(edit.sel.drag.end, across);
                arrow(&mut edit, dir);
                assert_eq!(edit.sel.drag.end, next);
            }
            run(&mut edit, "review.markup", json!({"value":"allMarkup"}));
            run(&mut edit, "review.trackingOptions", json!({"balloons":"inline"}));
            for (at, dir, want) in [(Pos::body(0, 2), "Right", Pos::body(1, 0)), (Pos::body(last, 0), "Left", Pos::body(last - 1, 2))] {
                go(&mut edit, at);
                arrow(&mut edit, dir);
                assert_eq!(edit.sel.drag.end, want);
            }
        }
        let mut edit = typed("AB\n\nYZ");
        run(&mut edit, "review.markup", json!({"value":"noMarkup"}));
        for (from, dir) in [(Pos::body(0, 2), "Right"), (Pos::body(2, 0), "Left")] {
            go(&mut edit, from);
            arrow(&mut edit, dir);
            assert_eq!(edit.sel.drag.end, Pos::body(1, 0));
        }
    }

    const EXPRESSION: &str = "u-v";

    fn insert_equation(edit: &mut Session, off: usize) {
        go(edit, Pos::body(0, off));
        run(edit, "insert.equation", json!({"linear":EXPRESSION,"edit":false}));
    }

    fn equation_end() -> MathPos {
        MathPos::new(Vec::new(), units(&document::math::parse_linear(EXPRESSION)))
    }

    fn exit_math(edit: &mut Session, dir: &str) {
        for _ in 0..10 {
            if edit.math.is_none() {
                return;
            }
            arrow(edit, dir);
        }
        panic!("{dir} never left the expression");
    }

    #[test]
    fn arrows_enter_equations_from_either_end_and_shift_selects_an_entire_equation() {
        let bytes = OBJ.len_utf8();
        let mut edit = typed("ab");
        insert_equation(&mut edit, 1);
        for (dir, from, begin, exit, next) in [("Right", 1, MathPos::default(), 1 + bytes, 2 + bytes), ("Left", 1 + bytes, equation_end(), 1, 0)] {
            go(&mut edit, Pos::body(0, from));
            arrow(&mut edit, dir);
            assert_eq!(editing(&edit), Some((Pos::body(0, 1), begin)));
            exit_math(&mut edit, dir);
            assert_eq!(edit.sel.drag.end, Pos::body(0, exit));
            arrow(&mut edit, dir);
            assert_eq!(editing(&edit), None);
            assert_eq!(edit.sel.drag.end, Pos::body(0, next));
        }
        for start in [0, 1] {
            go(&mut edit, Pos::body(0, start));
            arrow(&mut edit, "Shift+Right");
            assert_eq!(editing(&edit), None);
            assert_eq!((edit.sel.drag.start.off, edit.sel.drag.end.off), (start, if start == 1 { 1 + bytes } else { 1 }));
            arrow(&mut edit, if start == 1 { "Left" } else { "Right" });
            assert_eq!(editing(&edit), None);
            assert_eq!(edit.sel, crate::Selection::caret(Pos::body(0, 1)));
        }
        insert_equation(&mut edit, 1);
        go(&mut edit, Pos::body(0, 1));
        for (dir, off) in [("Right", 1), ("Right", 1 + bytes), ("Left", 1 + bytes), ("Left", 1)] {
            arrow(&mut edit, dir);
            assert_eq!(editing(&edit).unwrap().0, Pos::body(0, off));
            exit_math(&mut edit, dir);
        }
    }

    #[test]
    fn navigation_skips_deleted_equations_and_keeps_visible_equations_across_deleted_utf8() {
        let bytes = OBJ.len_utf8();
        let mut edit = typed("ab");
        insert_equation(&mut edit, 1);
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        run(&mut edit, "select.range", json!({"anchor":Pos::body(0,1),"focus":Pos::body(0,1+bytes)}));
        run(&mut edit, "text.delete", json!({}));
        run(&mut edit, "review.markup", json!({"value":"noMarkup"}));
        for (dir, start, end) in [("Right", 1, 2 + bytes), ("Left", 1 + bytes, 0)] {
            go(&mut edit, Pos::body(0, start));
            arrow(&mut edit, dir);
            assert!(editing(&edit).is_none());
            assert_eq!(edit.sel.drag.end, Pos::body(0, end));
        }
        let after = "aø".len();
        for markup in ["noMarkup", "allMarkup"] {
            for (dir, eq, from, across, math) in
                [("Right", after, 1, after + bytes, MathPos::default()), ("Left", 1, after + bytes, 1, equation_end())]
            {
                let mut edit = typed("aøb");
                insert_equation(&mut edit, eq);
                run(&mut edit, "review.trackChanges", json!({"value":true}));
                run(&mut edit, "select.text", json!({"text":"ø"}));
                run(&mut edit, "text.delete", json!({}));
                run(&mut edit, "review.markup", json!({"value":markup}));
                if markup == "allMarkup" {
                    run(&mut edit, "review.trackingOptions", json!({"balloons":"inline","deleteMark":"hidden"}));
                }
                go(&mut edit, Pos::body(0, from));
                arrow(&mut edit, &format!("Shift+{dir}"));
                assert_eq!(editing(&edit), None);
                assert_eq!((edit.sel.drag.start.off, edit.sel.drag.end.off), (from, across));
                go(&mut edit, Pos::body(0, from));
                arrow(&mut edit, dir);
                assert_eq!(editing(&edit), Some((Pos::body(0, eq), math)));
            }
        }
    }
}

mod typing_modes {
    use super::*;
    use document::{InlineObject, para::OBJ};

    fn text(edit: &Session) -> String {
        edit.doc.plain_text(StoryRef::Body)
    }
    fn go(edit: &mut Session, at: usize) {
        run(edit, "caret.set", json!({"pos":Pos::body(0,at)}));
    }
    fn overtype(text: &str, at: usize) -> Session {
        let mut edit = Session::new(Document::from_text(text));
        run(&mut edit, "text.overtype", json!({"value":true}));
        go(&mut edit, at);
        edit
    }

    #[test]
    fn skaf_preserves_initialism_plurals_and_keeps_custom_exceptions_editable() {
        let mut edit = s();
        let word = "PLogs";
        let corrected = "Plogs";
        let listed = edit.run("tools.autocorrect", &json!({"capSentences": false})).unwrap();
        assert_eq!(listed["initialCapsExceptions"], json!([]));
        typ(&mut edit, "GPSs REad ");
        assert_eq!(text(&edit), "GPSs Read ");
        for (setting, expected, text_after_boundary) in
            [("addInitialCapsException", json!([word]), word), ("deleteInitialCapsException", json!([]), corrected)]
        {
            let args = json!({(setting): word});
            let result = edit.run("tools.autocorrect", &args).unwrap();
            assert_eq!(result["initialCapsExceptions"], expected);
            let before = text(&edit);
            typ(&mut edit, word);
            assert_eq!(text(&edit), format!("{before}{word}"));
            typ(&mut edit, " ");
            assert_eq!(text(&edit), format!("{before}{text_after_boundary} "));
        }
    }

    #[test]
    fn accidental_initial_and_caps_lock_capitals_obey_settings_and_independent_undo() {
        for (input, want) in [
            ("the ROutes cross the BOrder. IDs and CDs stay. GPS works ", "The Routes cross the Border. IDs and CDs stay. GPS works "),
            ("TEh ", "The "),
            ("a cHART plots the bOUNDARY. iOS works ", "A Chart plots the Boundary. iOS works "),
        ] {
            assert_eq!(text(&typed(input)), want);
        }
        let mut edit = s();
        run(&mut edit, "tools.autocorrect", json!({"addInitialCapsException":"SData"}));
        typ(&mut edit, "SData ");
        assert_eq!(text(&edit), "SData ");
        for (input, fixed, unfixed) in [("WOrd", "Word ", "WOrd "), ("x wORD", "X Word ", "X wORD ")] {
            let mut edit = typed(input);
            typ(&mut edit, " ");
            assert_eq!(text(&edit), fixed);
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(text(&edit), unfixed);
        }
        let mut edit = s();
        run(&mut edit, "tools.autocorrect", json!({"twoInitialCaps":false,"capsLock":false}));
        typ(&mut edit, "x WOrd wORD ");
        assert_eq!(text(&edit), "X WOrd wORD ");
    }

    #[test]
    fn capitalizing_the_first_word_of_each_table_cell_is_optional_and_undoable() {
        let cell = |edit: &Session, col| {
            edit.doc.body[0].as_table().unwrap().rows[0].cells.get(col).map(|c: &document::table::Cell| c.blocks[0].as_para().unwrap().text.clone())
        };
        for cap in [false, true] {
            let mut edit = s();
            run(&mut edit, "tools.autocorrect", json!({"capCells":cap}));
            run(&mut edit, "insert.table", json!({"rows":1,"cols":2}));
            typ(&mut edit, "oak and birch\twillow ");
            assert_eq!(cell(&edit, 0).as_deref(), Some(if cap { "Oak and birch" } else { "oak and birch" }));
            assert_eq!(cell(&edit, 1).as_deref(), Some(if cap { "Willow " } else { "willow " }));
            if cap {
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(cell(&edit, 1).as_deref(), Some("willow "));
            }
        }
    }

    #[test]
    fn insert_and_overtype_modes_respect_selections_and_paragraph_boundaries() {
        for (replace, input, out) in [(true, "X", "North X"), (false, "XY", "North XYbay")] {
            let mut edit = typed("North bay");
            run(&mut edit, "file.options", json!({"typingReplacesSelection":replace}));
            run(&mut edit, "select.text", json!({"text":"bay"}));
            typ(&mut edit, input);
            assert_eq!(text(&edit), out);
        }
        let mut edit = overtype("Dbcdef\nNext", 1);
        typ(&mut edit, "XY");
        assert_eq!(text(&edit), "DXYdef\nNext");
        go(&mut edit, 5);
        typ(&mut edit, "123");
        assert_eq!(text(&edit), "DXYde123\nNext");
        run(&mut edit, "text.overtype", json!({}));
        go(&mut edit, 0);
        typ(&mut edit, "Z");
        assert_eq!(text(&edit), "ZDXYde123\nNext");
        run(&mut edit, "text.overtype", json!({"value":true}));
        run(&mut edit, "select.text", json!({"text":"XY"}));
        typ(&mut edit, "Q");
        assert_eq!(text(&edit), "ZDQde123\nNext");
    }

    #[test]
    fn overtype_preserves_graphemes_and_caret_snapshots_through_undo_and_redo() {
        let original = "tehe\u{0301}";
        let mut edit = overtype(original, 3);
        run(&mut edit, "review.language", json!({"lang":"en-US","default":true}));
        run(&mut edit, "tools.autocorrect", json!({"enabled":true,"replaceText":true,"capSentences":false}));
        fn assert_state(edit: &Session, expected: &str, caret: usize) {
            assert_eq!(text(edit), expected);
            assert_eq!(edit.sel, crate::Selection::caret(Pos::body(0, caret)));
        }

        run(&mut edit, "text.insert", json!({"text":" "}));
        assert_state(&edit, "the ", 4);
        for action in ["edit.undo", "edit.redo", "edit.undo"] {
            run(&mut edit, action, json!({}));
            assert_state(&edit, if action == "edit.undo" { "teh " } else { "the " }, 4);
        }
        run(&mut edit, "edit.undo", json!({}));
        assert_state(&edit, original, 3);
        for expected in ["teh ", "the "] {
            run(&mut edit, "edit.redo", json!({}));
            assert_state(&edit, expected, 4);
        }
        let original = "e\u{301}x🇦🇧";
        let joined = "X🇺🇦🇧";
        let offset = "X🇺🇦".len();
        for paragraphs in [false, true] {
            let mut edit = overtype(original, 0);
            for (command, args, want, at) in [
                ("text.insert", json!({"text":"X🇺","paragraphs":paragraphs}), joined, offset),
                ("edit.undo", json!({}), original, 0),
                ("edit.redo", json!({}), joined, offset),
            ] {
                run(&mut edit, command, args);
                assert_eq!(text(&edit), want);
                assert_eq!(edit.sel, crate::Selection::caret(Pos::body(0, at)));
            }
        }
    }

    #[test]
    fn typing_signs_extends_the_current_cluster_and_invisible_objects_stop_overtype() {
        for (input, old, expect) in [
            ("क्ष", "गघचछजझ", "क्षघचछजझ"),
            ("ខ្ម", "គឃង", "ខ្មឃង"),
            ("မ္ဘ", "ယရလ", "မ္ဘရလ"),
            ("क्ष", "क्ष abc", "क्ष abc"),
            ("किसी", "किसी abc", "किसी abc"),
            ("e\u{301}", "e\u{301}bcd", "e\u{301}bcd"),
        ] {
            let mut edit = overtype(old, 0);
            for key in input.chars() {
                run(&mut edit, "text.insert", json!({"text":key.to_string(),"raw":true}));
            }
            assert_eq!(text(&edit), expect, "{input} over {old}");
        }
        let mut edit = overtype("abc", 0);
        let position = Pos::body(0, 2);
        let marker = InlineObject::BookmarkStart { name: "stored".into() };
        edit.doc.insert_object(&position, marker.clone(), &Default::default()).unwrap();
        run(&mut edit, "text.insert", json!({"text":"e\u{301}","raw":true}));
        assert_eq!(raw_rows(&edit), [format!("e\u{301}b{OBJ}c")]);
        run(&mut edit, "text.insert", json!({"text":"XY","raw":true}));
        assert_eq!(raw_rows(&edit), [format!("e\u{301}XY{OBJ}c")]);
        assert_eq!(edit.doc.para_at(&position).unwrap().objects_with_offsets().next(), Some((5, &marker)));
    }
}

mod paragraph_paste {
    use super::*;

    fn start(edit: &mut Session, at: usize) {
        run(edit, "caret.set", json!({"pos":Pos::body(0,at)}));
    }
    fn range(edit: &mut Session, a: Pos, b: Pos) {
        run(edit, "select.range", json!({"anchor":a,"focus":b}));
    }
    fn track(edit: &mut Session) {
        run(edit, "review.trackChanges", json!({"value":true}));
    }
    fn plain(edit: &Session) -> String {
        edit.doc.plain_text(StoryRef::Body)
    }
    fn reopen(doc: &Document) -> Document {
        docx::read(&docx::write(doc).unwrap()).unwrap()
    }

    #[test]
    fn tracked_paste_retains_new_paragraphs_on_accept_and_restores_old_ones_on_reject() {
        for replacement in ["X\nY", "\n"] {
            let mut edit = Session::new(Document::from_text("AB"));
            start(&mut edit, 1);
            track(&mut edit);
            run(&mut edit, "edit.paste", json!({"text":replacement}));
            let (x, y) = replacement.split_once('\n').unwrap();
            let expected = [format!("A{x}"), format!("{y}B")];
            assert_eq!(raw_rows(&edit), expected);
            run(&mut edit, "review.rejectAll", json!({}));
            assert_eq!(raw_rows(&edit), ["AB"]);
            assert!(edit.doc.revisions.is_empty());
            run(&mut edit, "edit.undo", json!({}));
            run(&mut edit, "review.acceptAll", json!({}));
            assert_eq!(raw_rows(&edit), expected);
        }
        for (original, updated) in
            [("old", "East\nWest"), ("old\nnew", "A\nB"), ("old\nnew", "A\nB\nC"), ("第一行\nسطر ثان", "次の行\nسطر جديد\nFinish")]
        {
            let mut edit = Session::new(Document::from_text(original));
            track(&mut edit);
            run(&mut edit, "select.all", json!({}));
            let before = edit.doc.body.clone();
            let history = edit.undo_depth();
            run(&mut edit, "edit.pasteText", json!({"text":updated}));
            assert_eq!(edit.undo_depth(), history + 1);
            let pending = edit.doc.clone();
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(edit.doc.body, before);
            run(&mut edit, "edit.redo", json!({}));
            assert_eq!(edit.doc.body, pending.body);
            for doc in [&pending, &reopen(&pending)] {
                for (cmd, want) in [("review.acceptAll", updated), ("review.rejectAll", original)] {
                    let mut resolved = Session::new(doc.clone());
                    run(&mut resolved, cmd, json!({}));
                    assert_eq!(plain(&resolved), want);
                    assert!(resolved.doc.revisions.is_empty());
                }
            }
        }
    }

    #[test]
    fn replacing_tracked_text_preserves_the_existing_mark_identity_and_untouched_formatting() {
        let mut edit = typed("old");
        edit.author = "First contributor".into();
        track(&mut edit);
        typ(&mut edit, "\nlast");
        let p = edit.doc.para_mut(StoryRef::Body, &Pos::body(0, 0).path).unwrap();
        p.mark.bold = Some(true);
        p.mark.size = Some(16.0);
        p.format(0, p.len(), &|c| {
            c.bold = Some(true);
            c.size = Some(16.0);
        })
        .unwrap();
        p.props.space_after = Some(9.0);
        let (mark, props) = (p.mark.clone(), p.props.clone());
        assert!(mark.ins.is_some());
        edit.author = "Replacing contributor".into();
        run(&mut edit, "select.all", json!({}));
        run(&mut edit, "edit.pasteText", json!({"text":"R1\nR2"}));
        for (index, prior) in [(0, false), (1, true)] {
            let p = edit.doc.para_at(&Pos::body(index, 0)).unwrap();
            assert!(p.mark.ins.is_some());
            assert_eq!(p.mark.ins == mark.ins, prior);
            assert_eq!(p.mark.del.is_some(), prior);
            assert_eq!((p.mark.bold, p.mark.size, &p.props), (mark.bold, mark.size, &props));
        }
        let mut edit = Session::new(Document::from_text("prefix old\nlast suffix"));
        run(&mut edit, "para.bullets", json!({}));
        range(&mut edit, Pos::body(0, 0), Pos::body(0, 6));
        run(&mut edit, "format.bold", json!({"value":true}));
        range(&mut edit, Pos::body(1, 4), Pos::body(1, 11));
        run(&mut edit, "format.italic", json!({"value":true}));
        track(&mut edit);
        range(&mut edit, Pos::body(0, 7), Pos::body(1, 4));
        run(&mut edit, "edit.pasteText", json!({"text":"R1\nR2"}));
        for doc in [&edit.doc, &reopen(&edit.doc)] {
            let mut accepted = Session::new(doc.clone());
            run(&mut accepted, "review.acceptAll", json!({}));
            assert_eq!(plain(&accepted), "prefix R1\nR2 suffix");
            let before = accepted.doc.para_at(&Pos::body(0, 0)).unwrap();
            let after = accepted.doc.para_at(&Pos::body(1, 0)).unwrap();
            assert!(before.props.numbering.is_some() && before.props_of_char(0).bold == Some(true));
            assert_eq!(after.props_of_char(after.len() - 1).italic, Some(true));
        }
    }

    #[test]
    fn pasted_lines_keep_empty_list_items_and_copy_paragraph_and_character_formatting() {
        for (verb, args) in [
            ("edit.paste", json!({"text":"Start\n\nFinish"})),
            ("edit.pasteText", json!({"text":"Start\n\nFinish"})),
            ("edit.pasteSpecial", json!({"as":"text","text":"Start\n\nFinish"})),
        ] {
            let mut edit = s();
            run(&mut edit, "para.bullets", json!({}));
            run(&mut edit, verb, args);
            assert_eq!(paras(&edit), ["Start", "", "Finish"].map(|t| para(t, Some(0))));
        }
        let mut edit = s();
        run(&mut edit, "para.bullets", json!({}));
        typ(&mut edit, "Start\n\nFinish");
        assert_eq!(paras(&edit), [para("Start", Some(0)), para("Finish", None)]);
        let mut edit = Session::new(Document::from_text("بداية نهاية"));
        run(&mut edit, "para.rtl", json!({}));
        run(&mut edit, "para.indents", json!({"left":23,"right":31}));
        run(&mut edit, "para.spacing", json!({"after":14}));
        let before = edit.doc.body.clone();
        let properties = before[0].as_para().unwrap().props.clone();
        assert_eq!(properties.bidi, Some(true));
        let fragment = ["خريطة", "ميناء", "شاطئ"];
        let insertion = fragment.join("\r\n");
        for command in ["edit.paste", "edit.pasteText"] {
            start(&mut edit, "بداية ".len());
            run(&mut edit, command, json!({"text":insertion}));
            assert_eq!(raw_rows(&edit), [format!("بداية {}", fragment[0]), fragment[1].into(), format!("{}نهاية", fragment[2])]);
            assert!(edit.doc.body.iter().all(|b| b.as_para().unwrap().props == properties));
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(edit.doc.body, before);
        }
        let mut edit = with_bold("Lead ", 0, 5, 5);
        run(&mut edit, "para.alignCenter", json!({}));
        run(&mut edit, "para.spacing", json!({"before":6,"after":18}));
        let props = edit.doc.para_at(&Pos::body(0, 0)).unwrap().props.clone();
        run(&mut edit, "edit.paste", json!({"text":"North.\n\nEast.\n\n\nWest.\n"}));
        assert_eq!(raw_rows(&edit), ["Lead North.", "", "East.", "", "", "West.", ""]);
        assert_eq!(edit.sel.drag.end, Pos::body(6, 0));
        for p in edit.doc.body.iter().filter_map(|b| b.as_para()) {
            assert_eq!(p.props, props);
            assert!(p.runs.iter().all(|r| r.props.bold == Some(true)));
        }
    }
}

mod paragraph_boundaries {
    use super::*;
    use document::{InlineObject, PartKind, Path, para::OBJ, section::SectionStart};

    #[test]
    fn direction_inference_defers_to_existing_text_or_style_and_sets_table_reading_order() {
        for (keys, expected) in [("سلام", Some(true)), ("1. سلام", Some(true)), ("Hello سلام", None), ("سلام\nHello", Some(true))] {
            let edit = typed(keys);
            assert_eq!(edit.doc.para_at(&edit.sel.drag.end).unwrap().props.bidi, expected);
        }
        let mut edit = s();
        Arc::make_mut(&mut edit.doc.styles).get_mut("Normal").unwrap().para.bidi = Some(false);
        typ(&mut edit, "שלום");
        assert_eq!(edit.doc.para_at(&edit.sel.drag.end).unwrap().props.bidi, None);
        let mut edit = typed("سلام");
        let pos = edit.sel.drag.end.clone();
        let p = edit.doc.para_mut(pos.story, &pos.path).unwrap();
        p.props.bidi = None;
        p.touch();
        assert!(edit.layout().caret(&pos).unwrap().x < 300.0);
        let horizontal = |edit: &mut Session| {
            let (_, row, col) = edit.sel.drag.end.path.cell().unwrap();
            let layout = edit.layout();
            let x = layout
                .pages
                .iter()
                .flat_map(|p| &p.items)
                .find_map(|item| match item {
                    layout::Placed::Cell { rect, row: r, cell: c, covered: false, .. } if *r == row && *c == col => Some(rect.x),
                    _ => None,
                })
                .unwrap();
            (col, x)
        };
        for (input, rtl) in [("مرحبا\n", true), ("Hello\n", false)] {
            let mut edit = typed(input);
            run(&mut edit, "insert.table", json!({"rows":1,"cols":3}));
            assert_eq!(edit.doc.body.iter().find_map(|b| b.as_table()).unwrap().props.bidi_visual, rtl);
            let (initial, x) = horizontal(&mut edit);
            typ(&mut edit, "\t");
            let (next, after) = horizontal(&mut edit);
            assert_eq!((initial, next), (0, 1));
            assert_eq!(after < x, rtl);
            run(&mut edit, "text.backTab", json!({}));
            assert_eq!(horizontal(&mut edit), (0, x));
        }
    }

    #[test]
    fn table_removal_and_literal_in_cell_tabs_follow_the_explicit_selection() {
        for prefix in ["", "Before\n"] {
            for verb in ["text.delete", "text.backspace"] {
                let mut edit = typed(prefix);
                run(&mut edit, "insert.table", json!({"rows":2,"cols":2}));
                typ(&mut edit, "A");
                run(&mut edit, "text.insertTab", json!({}));
                typ(&mut edit, "B");
                let (_, r, c) = edit.sel.drag.end.path.cell().unwrap();
                assert_eq!((r, c), (0, 0));
                assert_eq!(edit.doc.para_at(&edit.sel.drag.end).unwrap().text, "A\tB");
                assert_eq!(edit.doc.body.iter().filter(|b| b.as_table().is_some()).count(), 1);
                run(&mut edit, "select.all", json!({}));
                run(&mut edit, verb, json!({}));
                assert!(edit.doc.body.iter().all(|b| b.as_table().is_none()));
                assert_eq!(edit.doc.plain_text(StoryRef::Body), "");
            }
        }
    }

    #[test]
    fn a_typing_click_after_a_citation_is_outside_its_protected_field_text() {
        let mut doc = Document::from_text("Observed ");
        let props = Default::default();
        let p = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        let before = p.len();
        p.insert_object(
            before,
            InlineObject::FieldStart { form: String::new(), instr: "ADDIN ZOTERO_ITEM CSL_CITATION {}".into(), locked: false, dirty: false },
            &props,
        )
        .unwrap();
        let n = p.insert_text(p.len(), "(Jara 2025)", &props).unwrap();
        p.insert_object(before + OBJ.len_utf8() + n, InlineObject::FieldEnd, &props).unwrap();
        let end = p.len();
        let mut edit = Session::new(doc);
        let layout = edit.layout();
        let pos = layout.caret(&Pos::body(0, end)).unwrap();
        let hit = layout.hit(pos.page, pos.x + 20.0, pos.top + pos.height / 2.0, StoryRef::Body).unwrap();
        edit.sel = crate::Selection::caret(hit);
        typ(&mut edit, ". Kept.");
        assert_eq!(edit.doc.plain_text(StoryRef::Body), "Observed (Jara 2025). Kept.");
        let fields = edit.doc.field_ranges(StoryRef::Body);
        assert_eq!(fields.len(), 1);
        let at = Pos { off: fields[0].start.off + OBJ.len_utf8(), ..fields[0].start.clone() };
        assert_eq!(edit.doc.copy_range(&at, &fields[0].end).plain_text(), "(Jara 2025)");
    }

    fn save_open(doc: &Document) -> Document {
        crate::io::open_bytes("sections.docx", &docx::write(doc).unwrap()).unwrap()
    }

    #[test]
    fn deleting_between_sections_adopts_the_following_page_setup_and_can_be_undone() {
        for kind in [None, Some(SectionStart::NextPage), Some(SectionStart::Continuous)] {
            for (verb, at) in [("text.backspace", Pos::body(1, 0)), ("text.delete", Pos::body(0, 4))] {
                let mut edit = if let Some(start) = kind {
                    let mut doc = Document::from_text("Oak.\nAsh.");
                    let first = doc.last_section.clone();
                    doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().section = Some(Box::new(first));
                    doc.last_section.start = start;
                    (doc.last_section.page_w, doc.last_section.page_h) = (792.0, 612.0);
                    Session::new(save_open(&doc))
                } else {
                    let mut edit = typed("Oak.Ash.");
                    edit.sel = crate::Selection::caret(Pos::body(0, 4));
                    run(&mut edit, "layout.break", json!({"kind":"nextPage"}));
                    edit
                };
                let sections = edit.doc.sections();
                assert_eq!(sections.len(), 2);
                assert_eq!(edit.doc.plain_text(StoryRef::Body), "Oak.\nAsh.");
                let last = sections[1].1.clone();
                edit.sel = crate::Selection::caret(at);
                run(&mut edit, verb, json!({}));
                assert_eq!(edit.doc.plain_text(StoryRef::Body), "Oak.Ash.");
                assert_eq!(edit.doc.sections().len(), 1);
                assert_eq!(*edit.doc.sections()[0].1, last);
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(edit.doc.plain_text(StoryRef::Body), "Oak.\nAsh.");
                assert_eq!(edit.doc.sections().len(), 2);
            }
        }
    }

    #[test]
    fn deleting_the_final_section_mark_preserves_an_inherited_header() {
        for has_tail in [false, true] {
            let mut doc = Document::from_text(if has_tail { "Oak.\n\nAsh." } else { "Oak.\n" });
            let header = doc.add_part(PartKind::Header, vec![document::para_block(document::Paragraph::with_text("Dispatch", Default::default()))]);
            let mut first = doc.last_section.clone();
            first.start = SectionStart::Continuous;
            first.headers.default = Some(header);
            let p = doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap();
            p.section = Some(Box::new(first));
            let mut edit = Session::new(save_open(&doc));
            let sections = edit.doc.sections();
            assert_eq!(sections.len(), 2);
            let header = sections[0].1.headers.default;
            assert!(header.is_some() && sections[1].1.headers.default.is_none());
            let mut expected = sections[1].1.clone();
            expected.headers.default = header;
            edit.sel = crate::Selection::caret(Pos::body(1, 0));
            run(&mut edit, "text.delete", json!({}));
            assert_eq!(edit.doc.sections().len(), 1);
            assert_eq!(*edit.doc.sections()[0].1, expected);
            assert_eq!(edit.doc.plain_text(StoryRef::Body), if has_tail { "Oak.\nAsh." } else { "Oak.\n" });
            run(&mut edit, "edit.undo", json!({}));
            let sections = edit.doc.sections();
            assert_eq!(sections.len(), 2);
            assert_eq!((sections[0].1.headers.default, sections[1].1.headers.default), (header, None));
        }
    }
}

mod learned_exceptions {
    use super::*;

    use crate::tests::text as body;
    fn exceptions(edit: &Session) -> &[String] {
        &edit.prefs.autocorrect.exceptions
    }
    fn undo(edit: &mut Session) {
        run(edit, "edit.undo", json!({}));
    }

    #[test]
    fn reversing_sentence_capitalization_learns_an_exception_only_when_enabled() {
        for learn in [true, false] {
            for method in ["undo", "backspace"] {
                let mut edit = s();
                run(&mut edit, "tools.autocorrect", json!({"autoAddFirstLetter":learn}));
                typ(&mut edit, "lift the gate. enter ");
                assert_eq!(body(&edit), "Lift the gate. Enter ");
                if method == "undo" {
                    undo(&mut edit);
                } else {
                    typ(&mut edit, "\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}enter ");
                }
                assert_eq!(body(&edit), if method == "undo" || learn { "Lift the gate. enter " } else { "Lift the gate. Enter " });
                assert_eq!(exceptions(&edit), if learn { &["gate."][..] } else { &[] });
                if learn {
                    typ(&mut edit, "\nthen gate. enter ");
                    assert_eq!(body(&edit), "Lift the gate. enter \nThen gate. enter ");
                }
            }
        }
    }

    #[test]
    fn unrelated_undo_history_and_a_new_document_do_not_generate_exceptions() {
        let mut edit = typed("so teh ");
        assert_eq!(body(&edit), "So the ");
        undo(&mut edit);
        assert_eq!(body(&edit), "So teh ");
        assert!(exceptions(&edit).is_empty());
        assert!(edit.prefs.autocorrect.entries.is_empty() && edit.prefs.autocorrect.removed.is_empty());
        typ(&mut edit, "then teh ");
        assert_eq!(body(&edit), "So teh then the ");
        let mut later = typed("lift the gate. enter with care");
        for _ in 0..2 {
            undo(&mut later);
            assert!(exceptions(&later).is_empty());
        }
        let mut long = typed(&format!("{}lift the gate. enter with care\nthen more", "x\n".repeat(300)));
        undo(&mut long);
        assert!(exceptions(&long).is_empty());
        let mut fresh = typed("lift the gate. enter ");
        run(&mut fresh, "file.new", json!({}));
        typ(&mut fresh, "abc\ndef\nghi\njkl");
        for _ in 0..8 {
            let _ = fresh.run("edit.undo", &json!({}));
        }
        assert!(exceptions(&fresh).is_empty());
        let mut huge = typed(&format!("use {}. then ", "x".repeat(5000)));
        undo(&mut huge);
        assert!(exceptions(&huge).is_empty());
    }

    #[test]
    fn immediately_undoing_the_initial_caps_correction_learns_that_spelling() {
        let mut edit = typed("so TWo ");
        undo(&mut edit);
        assert_eq!(edit.prefs.autocorrect.initial_caps_exceptions, ["TWo"]);
        typ(&mut edit, "then TWo ");
        assert_eq!(body(&edit), "So TWo then TWo ");
    }

    #[test]
    fn lowercase_i_restoration_is_local_and_does_not_consume_an_earlier_sentence_exception() {
        for (retype, expected) in [
            ("so i \u{8} prefer this and i ", "So i prefer this and I "),
            ("so i \u{8}\u{8}i prefer this and i ", "So i prefer this and I "),
            ("i \u{8}\u{8}i ", "i "),
            ("so I \u{8}", "So I"),
        ] {
            assert_eq!(body(&typed(retype)), expected);
        }
        for first_restore in [false, true] {
            let mut edit = typed("lift the gate. so i ");
            assert_eq!(body(&edit), "Lift the gate. So I ");
            if first_restore {
                typ(&mut edit, "\u{8}");
                assert_eq!(body(&edit), "Lift the gate. So i");
                typ(&mut edit, " ");
            }
            for _ in 0.."So I ".chars().count() {
                typ(&mut edit, "\u{8}");
            }
            typ(&mut edit, "so ");
            assert_eq!(body(&edit), "Lift the gate. so ");
            assert_eq!(exceptions(&edit), ["gate."]);
        }
        for direct in [false, true] {
            let mut edit = typed("so i ");
            if direct {
                let saved = edit.sel.clone();
                edit.set_selection(crate::Selection::caret(Pos::body(0, 0)));
                edit.set_selection(saved);
            } else {
                run(&mut edit, "caret.left", json!({}));
                run(&mut edit, "caret.right", json!({}));
            }
            typ(&mut edit, "\u{8}");
            assert_eq!(body(&edit), "So I");
        }
    }

    #[test]
    fn restoring_lowercase_i_preserves_the_character_style_and_the_deleted_separators_style() {
        let mut edit = typed("so ");
        run(&mut edit, "format.bold", json!({"value":true}));
        typ(&mut edit, "i");
        run(&mut edit, "format.bold", json!({"value":false}));
        typ(&mut edit, " ");
        assert_eq!(body(&edit), "So I ");
        assert!(bold_at(&edit, 3) && !bold_at(&edit, 4));
        typ(&mut edit, "\u{8}");
        assert_eq!(body(&edit), "So i");
        assert!(bold_at(&edit, 3));
        assert_eq!(edit.run("format.state", &json!({})).unwrap()["bold"], false);
        typ(&mut edit, "x");
        assert_eq!(body(&edit), "So ix");
        assert!(!bold_at(&edit, 4));
        let mut edit = typed("so ");
        run(&mut edit, "insert.link", json!({"url":"https://example.net","text":"ab"}));
        run(&mut edit, "caret.set", json!({"pos":Pos::body(0,4)}));
        typ(&mut edit, " i ");
        assert_eq!(body(&edit), "So a I b");
        assert_eq!(links(&edit), [("a I b".into(), false)]);
        typ(&mut edit, "\u{8}");
        assert_eq!(body(&edit), "So a ib");
        assert_eq!(links(&edit), [("a ib".into(), false)]);
        typ(&mut edit, "x");
        assert_eq!(body(&edit), "So a ixb");
        assert_eq!(links(&edit), [("a ib".into(), false)]);
    }
}

fn numbers(session: &mut Session) -> Vec<(Option<String>, String)> {
    let displayed = session.layout();
    displayed
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|entry| match entry {
            layout::Placed::Lines { para, path, l0: 0, story: StoryRef::Body, .. } => {
                let style = session.doc.para(StoryRef::Body, path).and_then(|p| p.props.style.clone()).unwrap_or_else(|| "Normal".into());
                Some((para.label.as_ref().map(|label| label.text.clone()), style))
            }
            _ => None,
        })
        .collect()
}

fn num(label: Option<&str>, style: &str) -> (Option<String>, String) {
    match label {
        Some(displayed) => (Some(String::from(displayed)), String::from(style)),
        None => (None, String::from(style)),
    }
}

mod numbered_headings {
    use super::*;

    #[test]
    fn linked_headings_number_new_levels_and_override_a_prior_explicit_numbering_off() {
        let mut edit = typed("Heading A");
        run(&mut edit, "para.heading1", json!({}));
        typ(&mut edit, "\nDetail A");
        run(&mut edit, "para.heading2", json!({}));
        typ(&mut edit, "\nHeading B");
        run(&mut edit, "para.heading1", json!({}));
        run(&mut edit, "list.multilevelPreset", json!({"preset":"headings"}));
        run(&mut edit, "caret.docEnd", json!({}));
        typ(&mut edit, "\n");
        run(&mut edit, "para.heading2", json!({}));
        typ(&mut edit, "Detail B\nBody");
        assert_eq!(
            numbers(&mut edit),
            [num(Some("1"), "Heading1"), num(Some("1.1"), "Heading2"), num(Some("2"), "Heading1"), num(Some("2.1"), "Heading2"), num(None, "Normal"),]
        );
        run(&mut edit, "para.numbering", json!({}));
        run(&mut edit, "para.numbering", json!({"off":true}));
        assert_eq!(numbers(&mut edit)[4].0, None);
        run(&mut edit, "para.heading2", json!({}));
        assert_eq!(numbers(&mut edit)[4], num(Some("2.2"), "Heading2"));
    }

    #[test]
    fn plain_list_commands_and_typed_triggers_keep_heading_and_subtitle_styles() {
        let mut edit = typed("Heading A");
        run(&mut edit, "para.heading1", json!({}));
        run(&mut edit, "para.numbering", json!({}));
        assert_eq!(numbers(&mut edit), [num(Some("1."), "Heading1")]);
        let mut edit = s();
        run(&mut edit, "para.heading1", json!({}));
        typ(&mut edit, "1. Heading A\n");
        run(&mut edit, "para.normal", json!({}));
        typ(&mut edit, "1. Body");
        assert_eq!(numbers(&mut edit), [num(Some("1."), "Heading1"), num(Some("1."), "ListParagraph")]);
        for (style, keys) in [("Heading2", "a) Section"), ("Subtitle", "1. Caption")] {
            let mut edit = s();
            run(&mut edit, "para.style", json!({"style":style}));
            typ(&mut edit, keys);
            let labels = numbers(&mut edit);
            assert_eq!(labels.len(), 1);
            assert!(labels[0].0.is_some());
            assert_eq!(labels[0].1, style);
        }
    }
}

mod table_key_deletion {
    use super::*;
    use document::{
        ListKind, Path,
        props::{Align, NumRef},
        table::Table,
    };

    const GRID: [&str; 9] = ["x1", "y1", "z1", "x2", "y2", "z2", "x3", "y3", "z3"];

    fn at(r: usize, c: usize, block: usize, off: usize) -> Pos {
        Pos::new(StoryRef::Body, Path(vec![1, r as u32, c as u32, block as u32]), off)
    }

    fn go(edit: &mut Session, pos: Pos) {
        run(edit, "caret.set", json!({"pos":pos}));
    }

    fn fixture() -> Session {
        let mut edit = typed("Before\n");
        run(&mut edit, "insert.table", json!({"rows":3,"cols":3}));
        typ(&mut edit, &GRID.join("\t"));
        run(&mut edit, "caret.docEnd", json!({}));
        typ(&mut edit, "after");
        assert_eq!(edit.doc.body.len(), 3);
        assert!(edit.doc.body[1].as_table().is_some());
        edit
    }

    fn table(edit: &Session) -> Option<&Table> {
        edit.doc.body.iter().find_map(|b| b.as_table())
    }

    fn contents(edit: &Session) -> Vec<Vec<Vec<String>>> {
        table(edit).map_or_else(Vec::new, |table| {
            table
                .rows
                .iter()
                .map(|row| {
                    row.cells
                        .iter()
                        .map(|cell| {
                            cell.blocks.iter().map(|block| block.as_para().map_or_else(|| "nested grid".into(), |p| p.plain_text())).collect()
                        })
                        .collect()
                })
                .collect()
        })
    }

    fn check_cells(edit: &Session, want: &[&[&str]]) {
        let only = table(edit).unwrap();
        assert_eq!(only.rows.len(), want.len());
        for (actual, expected) in only.rows.iter().zip(want) {
            assert_eq!(actual.cells.len(), expected.len());
            for (cell, label) in actual.cells.iter().zip(expected.iter()) {
                assert_eq!(cell.blocks.len(), 1);
                assert_eq!(cell.blocks[0].as_para().unwrap().plain_text(), *label);
            }
        }
    }

    #[test]
    fn delete_clears_selected_rows_and_columns_while_backspace_removes_them() {
        for (select, position, removed, emptied) in [
            ("table.selectTable", at(0, 0, 0, 0), vec![], vec![&["", "", ""][..]; 3]),
            (
                "table.selectRow",
                at(1, 0, 0, 0),
                vec![&["x1", "y1", "z1"][..], &["x3", "y3", "z3"]],
                vec![&["x1", "y1", "z1"][..], &["", "", ""], &["x3", "y3", "z3"]],
            ),
            (
                "table.selectColumn",
                at(0, 1, 0, 0),
                vec![&["x1", "z1"][..], &["x2", "z2"], &["x3", "z3"]],
                vec![&["x1", "", "z1"][..], &["x2", "", "z2"], &["x3", "", "z3"]],
            ),
        ] {
            for (verb, expected) in [("text.delete", &emptied), ("text.backspace", &removed)] {
                let mut edit = fixture();
                let before = contents(&edit);
                go(&mut edit, position.clone());
                run(&mut edit, select, json!({}));
                run(&mut edit, verb, json!({}));
                if expected.is_empty() {
                    assert!(table(&edit).is_none());
                    assert_eq!(edit.sel, crate::Selection::caret(Pos::body(1, 0)));
                } else {
                    check_cells(&edit, expected);
                }
                assert_eq!(texts(&edit), ["before", "after"]);
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(contents(&edit), before);
            }
        }
    }

    #[test]
    fn deleting_a_selection_extending_past_the_table_removes_its_structure() {
        for verb in ["text.delete", "text.backspace"] {
            for from_above in [false, true] {
                let mut edit = fixture();
                if from_above {
                    run(&mut edit, "caret.docStart", json!({}));
                    for _ in 0..3 {
                        run(&mut edit, "caret.down", json!({"extend":true}));
                    }
                    assert_eq!(edit.sel.drag.end.path.cell().map(|(_, r, _)| r), Some(2));
                } else {
                    go(&mut edit, at(0, 0, 0, 0));
                    run(&mut edit, "caret.docEnd", json!({"extend":true}));
                }
                run(&mut edit, verb, json!({}));
                assert!(table(&edit).is_none());
                if from_above {
                    assert_eq!(texts(&edit), ["after"]);
                    assert_eq!(edit.sel.drag.end, Pos::body(0, 0));
                } else {
                    assert_eq!(texts(&edit), ["before", ""]);
                }
            }
        }
    }

    #[test]
    fn promotion_or_demotion_only_touches_selected_cells_and_includes_a_heading_endpoint() {
        for (verb, target) in [("para.promote", 0), ("para.demote", 2)] {
            let mut edit = fixture();
            let num = Arc::make_mut(&mut edit.doc.numbering).try_add_list(ListKind::Numbered).unwrap();
            let paths = edit.doc.para_paths(StoryRef::Body);
            for path in &paths {
                edit.doc.para_mut(StoryRef::Body, path).unwrap().props.numbering = Some(NumRef::new(num, 1));
            }
            go(&mut edit, at(0, 1, 0, 0));
            run(&mut edit, "table.selectColumn", json!({}));
            let range = edit.cell_range().unwrap();
            assert_eq!((range.rows, range.cols), ((0, 2), (1, 1)));
            let selection = edit.sel.clone();
            run(&mut edit, verb, json!({}));
            assert_eq!(edit.sel, selection);
            for path in &paths {
                let level = if path.cell().is_some_and(|(_, _, col)| col == 1) { target } else { 1 };
                assert_eq!(edit.doc.para(StoryRef::Body, path).unwrap().props.numbering, Some(NumRef::new(num, level)));
            }
            run(&mut edit, "edit.undo", json!({}));
            assert!(paths.iter().all(|path| { edit.doc.para(StoryRef::Body, path).unwrap().props.numbering == Some(NumRef::new(num, 1)) }));
        }
        let mut edit = typed("One\nTwo\nThree");
        for row in 0..3 {
            go(&mut edit, Pos::body(row, 0));
            run(&mut edit, "para.heading2", json!({}));
        }
        assert_eq!(layout::outline::levels(&edit.doc), [2, 2, 2]);
        run(&mut edit, "select.range", json!({"anchor":Pos::body(0,1),"focus":Pos::body(1,0)}));
        assert!(edit.cell_range().is_none());
        run(&mut edit, "para.promote", json!({}));
        assert_eq!(layout::outline::levels(&edit.doc), [1, 1, 2]);
    }

    fn nested(edit: &mut Session) {
        go(edit, at(1, 1, 0, 2));
        run(edit, "text.newParagraph", json!({}));
        run(edit, "insert.table", json!({"rows":2,"cols":2}));
        typ(edit, "inside");
    }

    #[test]
    fn clearing_a_cell_removes_all_nested_blocks_and_inherits_the_final_paragraph_format() {
        let mut master = fixture();
        go(&mut master, at(0, 0, 0, 2));
        run(&mut master, "para.alignCenter", json!({}));
        typ(&mut master, "\nFirst\nSecond");
        run(&mut master, "para.alignRight", json!({}));
        nested(&mut master);
        let nested_table = table(&master).unwrap().rows[1].cells[1].blocks.iter().find(|b| b.as_table().is_some()).unwrap();
        let duplicate = (**nested_table).clone();
        master.doc.insert_block(StoryRef::Body, &at(0, 0, 0, 0).path, duplicate).unwrap();
        let before = contents(&master);
        assert_eq!(before[0][0], ["nested grid", "x1", "First", "Second"]);
        assert!(before[1][1].len() > 2 && before[1][1].contains(&"nested grid".into()));
        let all = 0..before.len();
        for (selector, cursor, rows, columns, verb) in [
            ("table.selectRow", (0, 0), 0..1, all.clone(), "text.delete"),
            ("table.selectColumn", (0, 0), all.clone(), 0..1, "text.delete"),
            ("table.selectRow", (1, 1), 1..2, all.clone(), "text.delete"),
            ("table.selectTable", (0, 0), all.clone(), all, "text.delete"),
            ("table.selectCell", (0, 0), 0..1, 0..1, "text.backspace"),
        ] {
            let hits: Vec<_> = rows.flat_map(|row| columns.clone().map(move |column| (row, column))).collect();
            let mut edit = Session::new(master.doc.clone());
            let (row, column) = cursor;
            let block = usize::from(cursor == (0, 0));
            go(&mut edit, at(row, column, block, 0));
            run(&mut edit, selector, json!({}));
            run(&mut edit, verb, json!({}));
            let mut expected = before.clone();
            for &(r, c) in &hits {
                expected[r][c] = vec![String::new()];
            }
            assert_eq!(contents(&edit), expected);
            if hits.contains(&(0, 0)) {
                assert_eq!(edit.doc.para_at(&at(0, 0, 0, 0)).unwrap().props.align, Some(Align::Right));
            }
            assert!(edit.sel.is_collapsed());
            assert_eq!(edit.sel.drag.end.path.cell().map(|(_, r, c)| (r, c)), hits.first().copied());
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(contents(&edit), before);
        }
    }

    #[test]
    fn nested_tables_single_cell_selections_and_tracked_backspace_keep_the_outer_structure_when_required() {
        let mut edit = fixture();
        nested(&mut edit);
        assert!(contents(&edit)[1][1].contains(&"nested grid".into()));
        run(&mut edit, "table.selectTable", json!({}));
        run(&mut edit, "text.backspace", json!({}));
        assert!(!contents(&edit)[1][1].contains(&"nested grid".into()));
        assert_eq!(edit.sel.drag.end.path.cell().map(|(table, r, c)| (table.0, r, c)), Some((vec![1], 1, 1)));
        assert!(edit.doc.para_at(&edit.sel.drag.end).is_some());
        let mut edit = s();
        run(&mut edit, "insert.table", json!({"rows":2,"cols":2}));
        typ(&mut edit, "x");
        edit.doc.body.retain(|b| b.as_table().is_some());
        assert_eq!(edit.doc.body.len(), 1);
        run(&mut edit, "table.selectTable", json!({}));
        run(&mut edit, "text.backspace", json!({}));
        assert!(table(&edit).is_none());
        assert_eq!(raw_rows(&edit), [""]);
        assert!(edit.doc.para_at(&edit.sel.drag.end).is_some());
        let mut edit = fixture();
        go(&mut edit, at(0, 0, 0, 0));
        run(&mut edit, "review.trackChanges", json!({"value":true}));
        run(&mut edit, "table.selectTable", json!({}));
        run(&mut edit, "text.backspace", json!({}));
        check_cells(&edit, &[&GRID[0..3], &GRID[3..6], &GRID[6..9]]);
        assert_eq!(edit.doc.final_text(StoryRef::Body).replace(['\t', '\n'], ""), "Beforeafter");
        run(&mut edit, "review.rejectAll", json!({}));
        assert_eq!(edit.doc.final_text(StoryRef::Body).replace(['\t', '\n'], ""), format!("Before{}after", GRID.concat()));
        assert!(edit.doc.revisions.is_empty());
        for (rows, cols, position, expected) in
            [(1, 3, at(0, 1, 0, 0), vec![&["x", "", "z"][..]]), (3, 1, at(1, 0, 0, 0), vec![&["x"][..], &[""], &["z"]])]
        {
            let mut edit = typed("Before\n");
            run(&mut edit, "insert.table", json!({"rows":rows,"cols":cols}));
            typ(&mut edit, "x\ty\tz");
            go(&mut edit, position);
            run(&mut edit, "table.selectCell", json!({}));
            run(&mut edit, "text.backspace", json!({}));
            check_cells(&edit, &expected);
        }
    }
}

mod localized_typing {
    use super::*;

    fn language(edit: &mut Session, tag: &str, default: bool) {
        run(edit, "review.language", json!({"lang":tag,"default":default}));
    }
    fn raw(edit: &mut Session, text: &str) {
        run(edit, "text.insert", json!({"text":text,"raw":true}));
    }
    fn change(edit: &mut Session, mode: &str) {
        run(edit, "select.all", json!({}));
        run(edit, "format.changeCase", json!({"mode":mode}));
    }

    #[test]
    fn smart_hebrew_quotes_use_logical_neighbors_including_punctuation_in_acronyms() {
        for (input, want) in
            [("הוא אמר \"שלום\" לי", "הוא אמר “שלום” לי"), ("\"שלום\"", "“שלום”"), ("צה\"ל ", "צה”ל "), ("ג'ירפה 'כן'", "ג’ירפה ‘כן’")]
        {
            let edit = typed(input);
            assert_eq!(raw_rows(&edit), [want]);
            assert_eq!(edit.doc.para_at(&Pos::body(0, 0)).unwrap().props.bidi, Some(true));
        }
    }

    #[test]
    fn autocorrect_uses_locale_sensitive_title_and_lowercase_mapping() {
        for tag in ["tr-TR", "az-AZ", "en-US"] {
            let regional = tag != "en-US";
            for (input, expected, standard) in [
                ("istanbul güzel. ", "İstanbul güzel. ", "Istanbul güzel. "),
                ("İNgilizce ", "İngilizce ", "İngilizce "),
                ("ılık ırmak. ", "Ilık ırmak. ", "Ilık ırmak. "),
                ("iSTANBUL ", "İstanbul ", "Istanbul "),
                ("kızım. TIklamak ", "Kızım. Tıklamak ", "Kızım. Tiklamak "),
            ] {
                let mut edit = s();
                language(&mut edit, tag, true);
                typ(&mut edit, input);
                assert_eq!(raw_rows(&edit), [if regional { expected } else { standard }], "{tag} {input}");
            }
        }
        for input in ["Wİrd ", "wİRD "] {
            let mut edit = s();
            language(&mut edit, "en-US", true);
            typ(&mut edit, input);
            assert_eq!(raw_rows(&edit), ["Wird "]);
        }
    }

    #[test]
    fn explicit_case_conversion_reads_both_default_and_selected_character_languages() {
        for tag in ["tr-TR", "az-AZ", "crh", "en-US"] {
            for (mode, input, regional, standard) in [
                ("upper", "istanbul ışık", "İSTANBUL IŞIK", "ISTANBUL IŞIK"),
                ("lower", "İSTANBUL IŞIK", "istanbul ışık", "i\u{307}stanbul işik"),
                ("title", "istanbul ışık", "İstanbul Işık", "Istanbul Işık"),
                ("sentence", "istanbul. izmir. ışık.", "İstanbul. İzmir. Işık.", "Istanbul. Izmir. Işık."),
                ("toggle", "iIİı", "İıiI", "Iii\u{307}I"),
            ] {
                let mut edit = s();
                language(&mut edit, tag, true);
                raw(&mut edit, input);
                change(&mut edit, mode);
                assert_eq!(raw_rows(&edit), [if tag == "en-US" { standard } else { regional }], "{tag} {mode}");
            }
        }
        for (mode, input, want) in
            [("lower", "IŞIK", "ışık işik"), ("title", "istanbul", "İstanbul Istanbul"), ("upper", "istanbul", "İSTANBUL ISTANBUL")]
        {
            for via_selection in [false, true] {
                let mut edit = s();
                if via_selection {
                    raw(&mut edit, &format!("{input} {input}"));
                    for (from, to, code) in [(0, input.len(), "tr-TR"), (input.len() + 1, input.len() * 2 + 1, "en-US")] {
                        run(&mut edit, "caret.set", json!({"pos":Pos::body(0,from)}));
                        run(&mut edit, "caret.set", json!({"pos":Pos::body(0,to),"extend":true}));
                        language(&mut edit, code, false);
                    }
                } else {
                    language(&mut edit, "tr-TR", false);
                    raw(&mut edit, &format!("{input} "));
                    language(&mut edit, "en-US", false);
                    raw(&mut edit, input);
                }
                change(&mut edit, mode);
                assert_eq!(raw_rows(&edit), [want], "{mode} {via_selection}");
            }
        }
    }
}

mod live_spelling {
    use super::*;
    use document::Path;

    fn shown(edit: &mut Session, row: usize) -> Vec<String> {
        let key = Path::top(row);
        let paragraph = edit.doc.para(StoryRef::Body, &key).unwrap().clone();
        let placement = edit.layout();
        placement
            .pages
            .iter()
            .flat_map(|page| &page.items)
            .find_map(|entry| match entry {
                layout::Placed::Lines { path, para, l0: 0, story: StoryRef::Body, .. } if *path == key => {
                    Some(para.issues.iter().filter(|&&(_, _, grammar)| !grammar).map(|&(start, end, _)| paragraph.text[start..end].into()).collect())
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    fn pane(edit: &mut Session) -> Vec<(String, String)> {
        edit.run("review.issues", &json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["kind"] == "spelling")
            .map(|entry| (entry["text"].as_str().unwrap().into(), entry["suggestions"][0].as_str().unwrap_or("").into()))
            .collect()
    }

    fn words(edit: &mut Session) -> Vec<String> {
        pane(edit).into_iter().map(|(word, _)| word).collect()
    }

    #[test]
    fn the_spelling_pane_includes_current_typing_and_squiggles_wait_for_a_word_boundary() {
        let mut edit = typed("The helo");
        assert!(shown(&mut edit, 0).is_empty());
        assert_eq!(words(&mut edit), ["helo"]);
        assert_eq!(edit.run("review.spelling", &json!({})).unwrap()["text"], "helo");
        for finish in [" ", "\n", "\t", "."] {
            let mut edit = typed(&format!("The helo{finish}"));
            assert_eq!(shown(&mut edit, 0), ["helo"]);
        }
        let mut edit = typed("The helo ");
        typ(&mut edit, "wrld");
        assert_eq!(shown(&mut edit, 0), ["helo"]);
        assert_eq!(words(&mut edit), ["helo", "wrld"]);
        typ(&mut edit, ".");
        assert_eq!(shown(&mut edit, 0), ["helo", "wrld"]);
    }

    #[test]
    fn navigation_displays_squiggles_and_returning_does_not_hide_them_until_typing_resumes() {
        for command in ["caret.left", "caret.home", "caret.wordLeft", "caret.docStart", "select.all"] {
            let mut edit = typed("The helo");
            run(&mut edit, command, json!({}));
            assert_eq!(shown(&mut edit, 0), ["helo"]);
            run(&mut edit, "caret.end", json!({}));
            assert_eq!(edit.sel.drag.end, Pos::body(0, 8));
            assert_eq!(shown(&mut edit, 0), ["helo"]);
        }
        let mut edit = typed("Okay\nThe helo");
        assert!(shown(&mut edit, 1).is_empty());
        for at in [Pos::body(0, 2), Pos::body(1, 8)] {
            edit.sel = crate::Selection::caret(at);
            assert_eq!(shown(&mut edit, 1), ["helo"]);
        }
        for verb in ["text.overtype", "text.overtype", "text.delete", "text.backTab"] {
            let _ = edit.run(verb, &json!({}));
            assert_eq!(shown(&mut edit, 1), ["helo"]);
            assert_eq!(raw_rows(&edit), ["Okay", "The helo"]);
        }
        typ(&mut edit, "o");
        assert_eq!(raw_rows(&edit), ["Okay", "The heloo"]);
        assert!(shown(&mut edit, 1).is_empty());
        typ(&mut edit, " ");
        assert_eq!(shown(&mut edit, 1), ["heloo"]);
    }

    #[test]
    fn editing_undo_and_autocorrect_update_the_squiggle_at_the_affected_word() {
        let mut edit = typed("The helo ");
        assert_eq!(shown(&mut edit, 0), ["helo"]);
        typ(&mut edit, "\u{8}");
        assert!(shown(&mut edit, 0).is_empty());
        typ(&mut edit, "\u{8}\u{8}llo ");
        assert_eq!(raw_rows(&edit), ["The hello "]);
        assert!(shown(&mut edit, 0).is_empty());
        let mut edit = typed("I typed teh ");
        assert_eq!(raw_rows(&edit), ["I typed the "]);
        assert!(shown(&mut edit, 0).is_empty());
        let mut edit = s();
        run(&mut edit, "text.insert", json!({"text":"The helo wrld"}));
        assert_eq!(shown(&mut edit, 0), ["helo"]);
        let mut edit = typed("The helo");
        run(&mut edit, "caret.left", json!({}));
        typ(&mut edit, "x");
        assert_eq!(raw_rows(&edit), ["The helxo"]);
        assert!(shown(&mut edit, 0).is_empty());
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), ["The helo"]);
        assert_eq!(shown(&mut edit, 0), words(&mut edit));
        assert_eq!(shown(&mut edit, 0), ["helo"]);
    }

    #[test]
    fn apostrophes_and_hyphens_keep_a_word_active_until_its_end() {
        let mut edit = typed("It doesn'");
        assert_eq!(raw_rows(&edit), ["It doesn’"]);
        assert_eq!(words(&mut edit), ["doesn"]);
        assert!(shown(&mut edit, 0).is_empty());
        typ(&mut edit, "t ");
        assert!(shown(&mut edit, 0).is_empty());
        let mut edit = typed("The nonn-");
        assert_eq!(words(&mut edit), ["nonn"]);
        assert!(shown(&mut edit, 0).is_empty());
        typ(&mut edit, "exist");
        assert!(shown(&mut edit, 0).is_empty());
        typ(&mut edit, " ");
        assert!(!shown(&mut edit, 0).is_empty());
        assert_eq!(shown(&mut edit, 0), words(&mut edit));
        assert_eq!(shown(&mut typed("The helo -"), 0), ["helo"]);
    }

    #[test]
    fn regional_spelling_reports_each_dictionary_variant_and_its_first_suggestion() {
        for (tags, input, want) in [
            (&["en-GB"][..], "The catalogue lists the licence, the programme and the judgement on defence. ", vec![]),
            (&["en-GB"][..], "The centre organised a colour test and organized a team that travelled. ", vec![]),
            (&["en-GB"][..], "Choose a color for the center of the chart. ", vec![("color", "colour"), ("center", "centre")]),
            (&["en-US"][..], "The website has email downloads for a desktop and a smartphone. ", vec![]),
            (&["en-US"][..], "The colour. ", vec![("colour", "color")]),
            (&["en-CA"][..], "We organize the centre by colour. ", vec![]),
            (&["en-CA"][..], "We organise the color. ", vec![("organise", "organize"), ("color", "colour")]),
            (&["en-AU", "en-NZ", "en-IN"][..], "We analyse how the theatre uses colour. ", vec![]),
            (&["en-AU", "en-NZ", "en-IN"][..], "We analyze it. ", vec![("analyze", "analyse")]),
        ] {
            for tag in tags {
                let mut edit = s();
                run(&mut edit, "review.language", json!({"lang":tag,"default":true}));
                typ(&mut edit, input);
                let got = pane(&mut edit);
                let values: Vec<_> = got.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
                assert_eq!(values, want, "{tag} {input}");
            }
        }
        let mut edit = typed("My desktpo emial. ");
        assert_eq!(words(&mut edit), ["desktpo", "emial"]);
        assert_eq!(pane(&mut edit)[0].1, "desktop");
        let mut edit = s();
        run(&mut edit, "file.options", json!({"ignoreNumbers":false}));
        for (valid, wrong) in [("23rd", "23th"), ("111th", "111st"), ("142nd", "142rd")] {
            let sentence = format!("At the {valid} marker use {valid} in the log instead of {wrong}. ");
            typ(&mut edit, &sentence);
            assert_eq!(words(&mut edit).last().map(String::as_str), Some(wrong));
        }
        assert_eq!(words(&mut edit), ["23th", "111st", "142rd"]);
    }
}

mod typed_object_boundaries {
    use super::*;
    use document::para::{COLUMN_BREAK, OBJ, PAGE_BREAK};

    fn inline_picture(edit: &mut Session) {
        let bytes = crate::tests::tiny_png();
        run(edit, "insert.picture", json!({"data":crate::cmd::insert::base64_encode(&bytes),"width":54}));
    }

    #[test]
    fn blank_page_on_either_side_of_a_picture_adds_one_page_and_keeps_one_picture() {
        let mut edit = s();
        inline_picture(&mut edit);
        select_at(&mut edit, Pos::body(0, 0), true);
        let before = (edit.doc.clone(), edit.sel.clone());
        run(&mut edit, "insert.blankPage", json!({}));
        assert_eq!(edit.layout().pages.len(), 2);
        assert_eq!(raw_rows(&edit), [PAGE_BREAK.to_string(), OBJ.to_string()]);
        assert_eq!(selected(&edit).0, Pos::body(1, 0));
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!((&edit.doc, &edit.sel), (&before.0, &before.1));

        edit.sel = crate::Selection::caret(Pos::body(0, OBJ.len_utf8()));
        run(&mut edit, "insert.blankPage", json!({}));
        assert_eq!(edit.layout().pages.len(), 2);
        assert_eq!(raw_rows(&edit), [OBJ.to_string(), PAGE_BREAK.to_string(), String::new()]);
    }

    fn selected(edit: &Session) -> (Pos, &document::InlineObject) {
        crate::cmd::objects::object_selection(edit).unwrap()
    }

    fn select_at(edit: &mut Session, pos: Pos, reverse: bool) {
        let other = Pos { off: pos.off + OBJ.len_utf8(), ..pos.clone() };
        let (anchor, focus) = if reverse { (other, pos) } else { (pos, other) };
        run(edit, "select.range", json!({"anchor":anchor,"focus":focus}));
    }

    fn fixture(floating: bool) -> Session {
        let mut edit = typed("Before\n");
        inline_picture(&mut edit);
        typ(&mut edit, "\nAfter");
        select_at(&mut edit, Pos::body(1, 0), false);
        if floating {
            run(&mut edit, "arrange.wrap", json!({"wrap":"square"}));
            select_at(&mut edit, Pos::body(1, 0), true);
        }
        assert_eq!(selected(&edit).1.is_floating(), floating);
        edit
    }

    #[test]
    fn backward_or_forward_typing_replaces_the_selected_runs_with_their_font() {
        for (anchor, focus) in [(6, 10), (10, 6)] {
            let mut edit = typed("First last");
            run(&mut edit, "select.range", json!({"anchor":Pos::body(0,6),"focus":Pos::body(0,10)}));
            run(&mut edit, "format.font", json!({"name":"DejaVu Sans Mono"}));
            run(&mut edit, "select.range", json!({"anchor":Pos::body(0,anchor),"focus":Pos::body(0,focus)}));
            typ(&mut edit, "X");
            assert_eq!(raw_rows(&edit), ["First X"]);
            let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
            assert_eq!(p.props_of_char(0).font, None);
            assert_eq!(p.props_of_char(6).font.as_deref(), Some("DejaVu Sans Mono"));
        }
    }

    #[test]
    fn line_column_and_page_breaks_leave_selected_pictures_and_shapes_intact() {
        for floating in [false, true] {
            let mut edit = fixture(floating);
            let snapshot = (edit.doc.clone(), edit.sel.clone());
            let picture = selected(&edit).1.clone();
            typ(&mut edit, "\n\n\n");
            assert_eq!((&edit.doc, &edit.sel), (&snapshot.0, &snapshot.1));
            for (verb, mark) in [("text.lineBreak", '\n'), ("text.columnBreak", COLUMN_BREAK), ("text.pageBreak", PAGE_BREAK)] {
                for _ in 0..2 {
                    run(&mut edit, verb, json!({}));
                }
                let (at, want) = if mark == PAGE_BREAK {
                    (Pos::body(3, 0), vec!["Before".into(), mark.to_string(), mark.to_string(), OBJ.to_string(), "After".into()])
                } else {
                    (Pos::body(1, mark.len_utf8() * 2), vec!["Before".into(), format!("{mark}{mark}{OBJ}"), "After".into()])
                };
                assert_eq!(raw_rows(&edit), want);
                assert_eq!(selected(&edit), (at, &picture));
                for _ in 0..2 {
                    run(&mut edit, "edit.undo", json!({}));
                }
                assert_eq!((&edit.doc, &edit.sel), (&snapshot.0, &snapshot.1));
            }
        }
        for picture in [false, true] {
            for (verb, count) in [("insert.pageBreak", 1), ("insert.blankPage", 2)] {
                let mut edit = Session::new(Document::from_text("Before\nAfter"));
                edit.sel = crate::Selection::caret(Pos::body(1, 0));
                if picture {
                    inline_picture(&mut edit);
                    select_at(&mut edit, Pos::body(1, 0), false);
                } else {
                    run(&mut edit, "insert.shape", json!({"kind":"ellipse"}));
                }
                let (document, selection, depth, obj) = (edit.doc.clone(), edit.sel.clone(), edit.undo_depth(), selected(&edit).1.clone());
                run(&mut edit, verb, json!({}));
                let mut want = vec!["Before".into()];
                want.extend(std::iter::repeat_n(PAGE_BREAK.to_string(), count));
                want.push(format!("{OBJ}After"));
                assert_eq!(raw_rows(&edit), want);
                assert_eq!(selected(&edit).1, &obj);
                assert_eq!(edit.undo_depth(), depth + 1);
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!((edit.doc, edit.sel), (document, selection));
            }
        }
        let mut edit = fixture(false);
        run(&mut edit, "developer.picture", json!({}));
        select_at(&mut edit, Pos::body(1, OBJ.len_utf8()), false);
        let image = selected(&edit).1.clone();
        run(&mut edit, "text.lineBreak", json!({}));
        assert!(raw_rows(&edit)[1].starts_with('\n'));
        assert_eq!(selected(&edit).1, &image);
    }

    #[test]
    fn the_caret_visits_every_character_of_a_shaped_ligature() {
        let mut edit = s();
        run(&mut edit, "format.font", json!({"name":"Source Serif 4"}));
        typ(&mut edit, "ffi");
        assert!(
            edit.layout()
                .pages
                .iter()
                .flat_map(|p| &p.items)
                .any(|item| matches!(item,layout::Placed::Lines{para,..} if para.glyphs.len()<para.clusters.len()))
        );
        run(&mut edit, "caret.home", json!({}));
        let mut previous = f32::MIN;
        for offset in 0..=3 {
            let at = edit.sel.drag.end.clone();
            assert_eq!(at.off, offset);
            let x = edit.layout().caret(&at).unwrap().x;
            assert!(x > previous);
            previous = x;
            run(&mut edit, "caret.right", json!({}));
        }
    }
}

fn style_inherited_list(kind: document::ListKind, chain: bool) -> Session {
    use document::{Path, props::NumRef, styles::Style};
    let mut doc = Document::from_text("Alpha\nBeta");
    let number = Arc::make_mut(&mut doc.numbering).try_add_list(kind).unwrap();
    let styles = Arc::make_mut(&mut doc.styles);
    let mut base = Style { id: "ListBase".into(), name: "Source list".into(), ..Default::default() };
    base.para.numbering = Some(NumRef::new(number, 0));
    styles.upsert(base);
    let id = if chain {
        styles.upsert(Style { id: "ListChild".into(), name: "Inherited list".into(), based_on: Some("ListBase".into()), ..Default::default() });
        "ListChild"
    } else {
        "ListBase"
    };
    for row in 0..2 {
        doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap().props.style = Some(id.into());
    }
    Session::new(doc)
}

mod list_styles {
    use super::*;
    use document::{
        ListKind, Path,
        numbering::levels_for,
        props::{Align, NumRef, ParaProps},
        styles::Style,
    };

    const OFF: NumRef = NumRef::new(0, 0);
    const KINDS: [(ListKind, &str, &str); 2] =
        [(ListKind::Bullet, "para.bullets", "para.numbering"), (ListKind::Numbered, "para.numbering", "para.bullets")];

    fn p(doc: &Document, row: usize) -> &document::Paragraph {
        doc.para_at(&Pos::body(row, 0)).unwrap()
    }
    fn effective(doc: &Document, row: usize) -> Option<NumRef> {
        doc.styles.resolve_para(&p(doc, row).props).numbering
    }
    fn placement(edit: &mut Session) {
        edit.sel = crate::Selection::caret(Pos::body(0, 2));
    }
    fn overwrite(edit: &mut Session, row: usize, props: ParaProps) {
        edit.doc.para_mut(StoryRef::Body, &Path::top(row)).unwrap().props = props;
    }
    fn toggled_and_reopened(edit: &mut Session, original: &Document) -> Document {
        assert_eq!((&edit.doc.styles, &edit.doc.numbering), (&original.styles, &original.numbering));
        assert_eq!(p(&edit.doc, 1), p(original, 1));
        let changed = edit.doc.clone();
        run(edit, "edit.undo", json!({}));
        assert_eq!(&edit.doc, original);
        run(edit, "edit.redo", json!({}));
        assert_eq!(edit.doc, changed);
        crate::io::open_bytes("list.docx", &crate::io::save_bytes("list.docx", &edit.doc).unwrap()).unwrap()
    }

    #[test]
    fn toggling_a_list_inherited_from_a_style_is_local_and_serializes_an_explicit_off_value() {
        for (kind, cmd, _) in KINDS {
            for chain in [false, true] {
                let mut edit = style_inherited_list(kind, chain);
                let before = edit.doc.clone();
                placement(&mut edit);
                run(&mut edit, cmd, json!({}));
                assert_eq!(p(&edit.doc, 0).props.numbering, Some(OFF));
                assert_eq!(p(&edit.doc, 0).props.style, p(&before, 0).props.style);
                let saved = toggled_and_reopened(&mut edit, &before);
                assert_eq!(p(&saved, 0).props.numbering, Some(OFF));
                assert!(effective(&saved, 0).is_none() && effective(&saved, 1).is_some_and(|n| n.num() != 0));
                assert_eq!((&*p(&saved, 0).text, &*p(&saved, 1).text), ("Alpha", "Beta"));
            }
            let mut edit = style_inherited_list(kind, true);
            let off = ParaProps { numbering: Some(OFF), ..p(&edit.doc, 0).props.clone() };
            for mixed in [false, true] {
                overwrite(&mut edit, 0, off.clone());
                if mixed {
                    edit.sel = crate::Selection::new(Pos::body(0, 0), Pos::body(1, 4));
                } else {
                    placement(&mut edit);
                }
                run(&mut edit, cmd, json!({}));
                assert!(effective(&edit.doc, 0).is_some_and(|n| n.num() != 0));
                if mixed {
                    assert!(effective(&edit.doc, 1).is_some_and(|n| n.num() != 0));
                }
            }
        }
    }

    #[test]
    fn toggles_read_the_effective_level_and_override_not_the_root_list_kind() {
        for (kind, cmd, wrong) in KINDS {
            let opposite = if kind == ListKind::Bullet { ListKind::Numbered } else { ListKind::Bullet };
            for overridden in [false, true] {
                for explicit in [false, true] {
                    let mut edit = style_inherited_list(kind, true);
                    let r = Arc::make_mut(&mut edit.doc.styles).get_mut("ListBase").unwrap().para.numbering.as_mut().unwrap();
                    r.set_level(1);
                    let number = r.num();
                    let catalog = Arc::make_mut(&mut edit.doc.numbering);
                    catalog.abstracts[0].levels[0] = levels_for(opposite)[0].clone();
                    if overridden {
                        catalog.abstracts[0].levels[1] = levels_for(opposite)[1].clone();
                        catalog.nums[0].level_overrides.push((1, levels_for(kind)[1].clone()));
                    }
                    let before = edit.doc.clone();
                    let args = if explicit { json!({"kind":if kind==ListKind::Bullet{"bullet"}else{"numbered"}}) } else { json!({}) };
                    run(&mut edit, cmd, args);
                    assert_eq!(p(&edit.doc, 0).props.numbering, Some(OFF));
                    assert_eq!((&edit.doc.styles, &edit.doc.numbering, p(&edit.doc, 1)), (&before.styles, &before.numbering, p(&before, 1)));
                    let mut opposite_edit = Session::new(before);
                    run(&mut opposite_edit, wrong, json!({}));
                    assert!(p(&opposite_edit.doc, 0).props.numbering.is_some_and(|n| n.num() != 0));
                    assert!(opposite_edit.doc.numbering.level(number, 1).is_some());
                }
            }
        }
    }

    #[test]
    fn turning_off_inherited_numbering_keeps_the_style_but_turning_off_a_direct_list_clears_it() {
        for (kind, cmd, _) in KINDS {
            let mut direct = Session::new(Document::from_text("Direct item"));
            run(&mut direct, cmd, json!({}));
            assert_eq!(p(&direct.doc, 0).props.style.as_deref(), Some("ListParagraph"));
            run(&mut direct, cmd, json!({}));
            assert!(p(&direct.doc, 0).props.style.is_none() && effective(&direct.doc, 0).is_none());
            let mut edit = style_inherited_list(kind, false);
            Arc::make_mut(&mut edit.doc.styles).upsert(Style {
                id: "ListParagraph".into(),
                name: "Styled item".into(),
                based_on: Some("ListBase".into()),
                para: ParaProps { align: Some(Align::Right), space_after: Some(19.0), ..Default::default() },
                ..Default::default()
            });
            let props = ParaProps { style: Some("ListParagraph".into()), ..p(&edit.doc, 0).props.clone() };
            overwrite(&mut edit, 0, props);
            let before = edit.doc.clone();
            run(&mut edit, cmd, json!({}));
            let saved = toggled_and_reopened(&mut edit, &before);
            for doc in [&edit.doc, &saved] {
                let style = &p(doc, 0).props;
                let resolved = doc.styles.resolve_para(style);
                assert_eq!(style.style.as_deref(), Some("ListParagraph"));
                assert_eq!((resolved.numbering, resolved.align, resolved.space_after), (None, Align::Right, 19.0));
            }
        }
    }

    #[test]
    fn a_new_list_starts_at_the_requested_kind_after_a_differently_formatted_first_level() {
        for (kind, command, _) in KINDS {
            let mut edit = style_inherited_list(kind, false);
            let opposite = if kind == ListKind::Bullet { ListKind::Numbered } else { ListKind::Bullet };
            Arc::make_mut(&mut edit.doc.numbering).abstracts[0].levels[0] = levels_for(opposite)[0].clone();
            let number = edit.doc.numbering.nums[0].id;
            let earlier = ParaProps { numbering: Some(NumRef::new(number, 1)), ..p(&edit.doc, 0).props.clone() };
            overwrite(&mut edit, 0, earlier);
            overwrite(&mut edit, 1, Default::default());
            let before = p(&edit.doc, 0).clone();
            edit.sel = crate::Selection::caret(Pos::body(1, 0));
            run(&mut edit, command, json!({}));
            let r = p(&edit.doc, 1).props.numbering.unwrap();
            assert_eq!(r.level(), 0);
            assert_eq!(
                edit.doc.numbering.level(r.num(), r.level()).unwrap().format == document::section::NumFormat::Bullet,
                kind == ListKind::Bullet
            );
            assert_eq!(p(&edit.doc, 0), &before);
        }
    }
}

mod highlight_format {
    use super::*;
    use document::{CharProps, Paragraph, props::Highlight};
    use serde_json::Value;

    fn color(edit: &mut Session) -> Value {
        edit.run("format.state", &json!({})).unwrap()["highlight"].clone()
    }
    fn apply(edit: &mut Session, color: &str) {
        run(edit, "format.highlight", json!({"color":color}));
    }
    fn toggle(edit: &mut Session) {
        run(edit, "format.highlight", json!({}));
    }
    fn select(edit: &mut Session, text: &str) {
        run(edit, "select.text", json!({"text":text}));
    }
    fn para(edit: &Session, row: usize) -> &Paragraph {
        edit.doc.para_at(&Pos::body(row, 0)).unwrap()
    }
    fn correct(p: &Paragraph, mark: Highlight) {
        assert_eq!(p.mark.highlight, Some(mark));
        assert!(p.runs.iter().all(|run| run.props.highlight == Some(mark)));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_shortcut_toggles_the_last_palette_value_and_explicit_palette_edits_are_idempotent() {
        let mut edit = typed("Amber blue");
        run(&mut edit, "select.all", json!({}));
        for (key, want) in [("toggle", json!("FFFF00")), ("toggle", Value::Null), ("edit.undo", json!("FFFF00")), ("edit.redo", Value::Null)] {
            if key == "toggle" {
                press(&mut edit, "Mod+Alt+H").unwrap();
            } else {
                run(&mut edit, key, json!({}));
            }
            assert_eq!(color(&mut edit), want);
        }
        apply(&mut edit, "blue");
        apply(&mut edit, "blue");
        assert_eq!(color(&mut edit), "0000FF");
        for want in [Value::Null, json!("0000FF")] {
            press(&mut edit, "Mod+Alt+H").unwrap();
            assert_eq!(color(&mut edit), want);
        }
        apply(&mut edit, "none");
        press(&mut edit, "Mod+Alt+H").unwrap();
        assert_eq!(color(&mut edit), Value::Null);
        assert_eq!(raw_rows(&edit), ["Amber blue"]);
    }

    #[test]
    fn toggling_mixed_or_inherited_highlight_and_the_typing_caret_uses_the_effective_color() {
        let mut edit = typed("Alpha Beta ");
        select(&mut edit, "Alpha");
        apply(&mut edit, "blue");
        run(&mut edit, "select.all", json!({}));
        toggle(&mut edit);
        assert_eq!(color(&mut edit), "0000FF");
        toggle(&mut edit);
        assert_eq!(color(&mut edit), Value::Null);
        Arc::make_mut(&mut edit.doc.styles).default_chr.highlight = Some(Highlight::Blue);
        apply(&mut edit, "blue");
        toggle(&mut edit);
        assert!(para(&edit, 0).runs.iter().all(|r| r.props.highlight == Some(Highlight::None)));
        run(&mut edit, "caret.docEnd", json!({}));
        for value in [Highlight::Blue, Highlight::None] {
            toggle(&mut edit);
            assert_eq!(edit.pending_props().unwrap().highlight, Some(value));
        }
        run(&mut edit, "text.insert", json!({"text":"X"}));
        select(&mut edit, "X");
        assert_eq!(color(&mut edit), Value::Null);
        let snapshot = serde_json::to_value(&edit.doc).unwrap();
        assert!(edit.run("format.highlight", &json!({"color":123})).is_err());
        assert_eq!(serde_json::to_value(&edit.doc).unwrap(), snapshot);
        let mut edit = typed("Alpha Beta");
        let caret = |edit: &mut Session| run(edit, "caret.set", json!({"pos":Pos::body(0,1)}));
        caret(&mut edit);
        apply(&mut edit, "yellow");
        assert!(para(&edit, 0).runs.iter().all(|r| r.props.highlight.is_none()));
        assert_eq!(edit.pending_props().unwrap().highlight, Some(Highlight::Yellow));
        typ(&mut edit, "X");
        select(&mut edit, "X");
        assert_eq!(color(&mut edit), "FFFF00");
        select(&mut edit, "Beta");
        assert_eq!(color(&mut edit), Value::Null);
        caret(&mut edit);
        for value in [Highlight::Yellow, Highlight::None, Highlight::Yellow] {
            toggle(&mut edit);
            assert_eq!(edit.pending_props().unwrap().highlight, Some(value));
        }
        run(&mut edit, "format.bold", json!({}));
        typ(&mut edit, "Y");
        select(&mut edit, "Y");
        let state = edit.run("format.state", &json!({})).unwrap();
        assert_eq!((&state["highlight"], &state["bold"]), (&json!("FFFF00"), &json!(true)));
    }

    #[test]
    fn preview_uses_the_remembered_palette_value_without_changing_the_real_session() {
        let mut edit = typed("Alpha");
        run(&mut edit, "select.all", json!({}));
        apply(&mut edit, "blue");
        let (original, depth) = (serde_json::to_value(&edit.doc).unwrap(), edit.undo_depth());
        let (preview, _, _) = edit.preview_layout("format.highlight", &json!({})).unwrap();
        assert!(preview.body[0].as_para().unwrap().runs.iter().all(|r| r.props.highlight == Some(Highlight::None)));
        assert_eq!(serde_json::to_value(&edit.doc).unwrap(), original);
        assert_eq!((edit.last_highlight, edit.undo_depth()), (Highlight::Blue, depth));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_toggle_detects_a_different_resolved_color_after_the_format_state_run_limit() {
        use document::para::Run;
        for count in [10_000, 10_001, 10_002] {
            for inherit in [false, true] {
                let mut doc = Document::from_text(&format!("{}\nZ", "x".repeat(count)));
                let first = doc.para_mut(StoryRef::Body, &Pos::body(0, 0).path).unwrap();
                first.mark.highlight = Some(Highlight::Blue);
                first.runs = (0..count)
                    .map(|i| Run::new(1, CharProps { highlight: Some(Highlight::Blue), bold: Some(i % 2 == 0), ..Default::default() }))
                    .collect();
                if inherit {
                    Arc::make_mut(&mut doc.styles).default_chr.highlight = Some(Highlight::Yellow);
                } else {
                    doc.para_mut(StoryRef::Body, &Pos::body(1, 0).path).unwrap().runs[0].props.highlight = Some(Highlight::Yellow);
                }
                let mut edit = Session::new(doc);
                edit.last_highlight = Highlight::Blue;
                run(&mut edit, "select.all", json!({}));
                let original = serde_json::to_value(&edit.doc).unwrap();
                for want in [Highlight::Blue, Highlight::None] {
                    press(&mut edit, "Mod+Alt+H").unwrap();
                    assert!(edit.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| &p.runs).all(|r| r.props.highlight == Some(want)));
                }
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(para(&edit, 1).props_of_char(0).highlight, Some(Highlight::Blue));
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(serde_json::to_value(&edit.doc).unwrap(), original);
                run(&mut edit, "edit.redo", json!({}));
                assert_eq!(para(&edit, 1).props_of_char(0).highlight, Some(Highlight::Blue));
            }
        }
    }

    #[test]
    fn whole_cell_marks_even_empty_participate_but_unselected_column_marks_do_not() {
        for inherited in [false, true] {
            for empty in [false, true] {
                let mut edit = s();
                run(&mut edit, "insert.table", json!({"rows":2,"cols":2}));
                let (path, _, _) = edit.sel.drag.end.path.cell().unwrap();
                let pos = |row, col| {
                    let mut p = path.clone();
                    p.0.extend([row, col, 0]);
                    Pos::new(StoryRef::Body, p, 0)
                };
                if inherited {
                    Arc::make_mut(&mut edit.doc.styles).default_chr.highlight = Some(Highlight::Yellow);
                }
                for row in 0..2 {
                    for col in 0..2 {
                        let color = if col == 0 { Highlight::Blue } else { Highlight::Red };
                        let target = row == 1 && col == 0;
                        let p = edit.doc.para_mut(StoryRef::Body, &pos(row, col).path).unwrap();
                        *p =
                            Paragraph::with_text(if target && empty { "" } else { "AB" }, CharProps { highlight: Some(color), ..Default::default() });
                        p.mark.highlight = if target { (!inherited).then_some(Highlight::Yellow) } else { Some(color) };
                    }
                }
                edit.last_highlight = Highlight::Blue;
                run(&mut edit, "caret.set", json!({"pos":pos(0,0)}));
                run(&mut edit, "table.selectColumn", json!({}));
                assert!(!edit.cell_range().unwrap().stream);
                let original = serde_json::to_value(&edit.doc).unwrap();
                for want in [Highlight::Blue, Highlight::None] {
                    toggle(&mut edit);
                    for row in 0..2 {
                        correct(edit.doc.para_at(&pos(row, 0)).unwrap(), want);
                        correct(edit.doc.para_at(&pos(row, 1)).unwrap(), Highlight::Red);
                    }
                }
                for _ in 0..2 {
                    run(&mut edit, "edit.undo", json!({}));
                }
                assert_eq!(serde_json::to_value(&edit.doc).unwrap(), original);
                run(&mut edit, "edit.redo", json!({}));
                correct(edit.doc.para_at(&pos(1, 0)).unwrap(), Highlight::Blue);
            }
        }
        let mut doc = Document::from_text("CD\nCD");
        for path in doc.para_paths(StoryRef::Body) {
            let p = doc.para_mut(StoryRef::Body, &path).unwrap();
            p.mark.highlight = Some(Highlight::Yellow);
            for r in &mut p.runs {
                r.props.highlight = Some(Highlight::Blue);
            }
        }
        let mut edit = Session::new(doc);
        edit.last_highlight = Highlight::Blue;
        run(&mut edit, "select.column", json!({"anchor":Pos::body(0,0),"focus":Pos::body(1,1)}));
        toggle(&mut edit);
        for row in 0..2 {
            let p = para(&edit, row);
            assert_eq!(
                (p.props_of_char(0).highlight, p.props_of_char(1).highlight, p.mark.highlight),
                (Some(Highlight::None), Some(Highlight::Blue), Some(Highlight::Yellow))
            );
        }
    }

    #[test]
    fn whole_paragraph_selections_use_mark_colors_even_when_there_are_no_runs() {
        for (text, mismatch) in [("XY", 0), ("XY\n\nXY", 1), ("\n", 0)] {
            let mut doc = Document::from_text(text);
            Arc::make_mut(&mut doc.styles).default_chr.highlight = Some(Highlight::Blue);
            let paths = doc.para_paths(StoryRef::Body);
            for (index, path) in paths.iter().enumerate() {
                let p = doc.para_mut(StoryRef::Body, path).unwrap();
                p.mark.highlight = Some(if index == mismatch { Highlight::Yellow } else { Highlight::Blue });
                for r in &mut p.runs {
                    r.props.highlight = Some(Highlight::Blue);
                }
            }
            let mut edit = Session::new(doc);
            edit.last_highlight = Highlight::Blue;
            run(&mut edit, "select.all", json!({}));
            let original = serde_json::to_value(&edit.doc).unwrap();
            for want in [Highlight::Blue, Highlight::None] {
                toggle(&mut edit);
                for path in &paths {
                    correct(edit.doc.para(StoryRef::Body, path).unwrap(), want);
                }
            }
            for _ in 0..2 {
                run(&mut edit, "edit.undo", json!({}));
            }
            assert_eq!(serde_json::to_value(&edit.doc).unwrap(), original);
        }
    }
}

mod selection_and_boundaries {
    use super::*;
    use document::{InlineObject, Path, para::OBJ};

    fn go(edit: &mut Session, pos: Pos) {
        run(edit, "caret.set", json!({"pos":pos}));
    }

    #[test]
    fn tab_indents_a_full_paragraph_as_one_undo_step_and_replaces_a_partial_selection() {
        let mut edit = typed("Harbor view");
        run(&mut edit, "select.paragraph", json!({}));
        let selected = edit.sel.clone();
        let depth = edit.undo_depth();
        run(&mut edit, "text.tab", json!({}));
        assert_eq!(paras(&edit), [para("Harbor view", None)]);
        assert_eq!(indents(&edit), (Some(36.0), None));
        assert_eq!(edit.undo_depth(), depth + 1);
        assert_eq!(edit.sel, selected);
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(indents(&edit), (None, None));
        assert_eq!(edit.sel, selected);
        run(&mut edit, "select.text", json!({"text":"arbor"}));
        run(&mut edit, "text.tab", json!({}));
        assert_eq!(paras(&edit), [para("H\t view", None)]);
    }

    #[test]
    fn double_space_expands_to_a_period_only_at_sentence_edges_and_when_enabled() {
        let input = |keys: &str, enabled: bool| {
            let mut edit = s();
            run(&mut edit, "tools.autocorrect", json!({"doubleSpacePeriod":true,"enabled":enabled}));
            typ(&mut edit, keys);
            edit
        };
        assert!(!s().prefs.autocorrect.double_space_period);
        assert_eq!(raw_rows(&typed("Ready  now")), ["Ready  now"]);
        assert_eq!(raw_rows(&input("Ready  now", false)), ["Ready  now"]);
        for (keys, want) in [
            ("Ready  now", "Ready. now"),
            ("Ready  now ", "Ready. Now "),
            ("See page 7  Then", "See page 7. Then"),
            ("(all done)  Next", "(all done). Next"),
            ("He said \"done\"  Next", "He said “done”. Next"),
            ("Ready   next", "Ready.  next"),
        ] {
            assert_eq!(raw_rows(&input(keys, true)), [want]);
        }
        for keys in ["Ready.  x", "Ready,  x", "Ready?  x", "Ready;  x", "Ready:  x", "Ready x", "  x", "\n  x", "a\t  x"] {
            assert_eq!(raw_rows(&input(keys, true)), raw_rows(&typed(keys)), "{keys}");
        }
        let mut edit = input("Ready  ", true);
        assert_eq!(raw_rows(&edit), ["Ready. "]);
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), ["Ready  "]);
        run(&mut edit, "select.all", json!({}));
        run(&mut edit, "text.insert", json!({"text":" "}));
        assert_eq!(raw_rows(&edit), [" "]);
    }

    #[test]
    fn floating_and_invisible_anchors_do_not_block_joining_but_locked_content_does() {
        for extra in [false, true] {
            let mut edit = typed("North pier\nSouth pier");
            go(&mut edit, Pos::body(1, 0));
            run(&mut edit, "insert.textBox", json!({"text":"Label"}));
            run(&mut edit, "select.range", json!({"anchor":Pos::body(1,0),"focus":Pos::body(1,OBJ.len_utf8())}));
            run(&mut edit, "arrange.wrap", json!({"wrap":"inFrontOfText"}));
            if extra {
                for obj in [InlineObject::BookmarkStart { name: "here".into() }, InlineObject::CommentStart { id: 2 }] {
                    edit.doc.insert_object(&Pos::body(1, 0), obj, &Default::default()).unwrap();
                }
            }
            let count = if extra { 3 } else { 1 };
            assert_eq!(edit.doc.para_at(&Pos::body(1, 0)).unwrap().object_offsets().len(), count);
            go(&mut edit, Pos::body(1, count * OBJ.len_utf8()));
            run(&mut edit, "text.backspace", json!({}));
            assert_eq!(edit.doc.body.len(), 1);
            let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
            assert_eq!(p.text.replace(OBJ, ""), "North pierSouth pier");
            assert_eq!(p.object_offsets().len(), count);
        }
        let mut edit = typed("Outside\nInside");
        run(&mut edit, "select.range", json!({"anchor":Pos::body(1,0),"focus":Pos::body(1,6)}));
        run(&mut edit, "developer.richText", json!({"tag":"guard"}));
        run(&mut edit, "developer.properties", json!({"control":"guard","lockEdit":true}));
        go(&mut edit, Pos::body(1, 0));
        let snapshot = edit.doc.clone();
        assert!(edit.run("text.backspace", &json!({})).is_err());
        assert_eq!(edit.doc, snapshot);
    }

    fn remove_sentence(edit: &mut Session) {
        run(edit, "text.deleteSentenceBack", json!({}));
    }

    #[test]
    fn deleting_the_previous_sentence_stops_at_caret_paragraph_and_cell_boundaries() {
        for (text, before, expected) in [
            ("First entry. Second entry.", "First entry. Second entry.", "First entry. "),
            ("First entry. Second entry.", "First entry. Sec", "First entry. ond entry."),
            ("First entry. Second entry.", "First entry. ", "Second entry."),
            ("Grüße! Überall café.", "Grüße! Überall café.", "Grüße! "),
            ("Words without punctuation", "Words without", " punctuation"),
            ("One. Two.", "", "One. Two."),
            ("", "", ""),
        ] {
            let mut edit = Session::new(Document::from_text(text));
            edit.sel = crate::Selection::caret(Pos::body(0, before.len()));
            remove_sentence(&mut edit);
            assert_eq!(raw_rows(&edit), [expected]);
            if expected != text {
                run(&mut edit, "edit.undo", json!({}));
                assert_eq!(raw_rows(&edit), [text]);
                run(&mut edit, "edit.redo", json!({}));
                assert_eq!(raw_rows(&edit), [expected]);
            }
        }
        let mut edit = Session::new(Document::from_text("First.\nSecond entry."));
        let end = edit.doc.end_of(StoryRef::Body);
        let from = Pos { off: 0, ..end };
        edit.sel = crate::Selection::caret(from.clone());
        remove_sentence(&mut edit);
        assert_eq!(raw_rows(&edit), ["First.", "Second entry."]);
        edit.sel = crate::Selection::new(from.clone(), Pos { off: 6, ..from });
        remove_sentence(&mut edit);
        assert_eq!(raw_rows(&edit), ["First.", " entry."]);
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(raw_rows(&edit), ["First.", "Second entry."]);
        let mut edit = s();
        run(&mut edit, "insert.table", json!({"rows":1,"cols":2}));
        for text in ["First cell.", "Last cell."] {
            run(&mut edit, "text.insert", json!({"text":text,"raw":true}));
            if text == "First cell." {
                run(&mut edit, "text.tab", json!({}));
            }
        }
        let end = edit.sel.drag.end.clone();
        let before = edit.doc.plain_text(StoryRef::Body);
        edit.sel = crate::Selection::caret(Pos { off: 0, ..end.clone() });
        remove_sentence(&mut edit);
        assert_eq!(edit.doc.plain_text(StoryRef::Body), before);
        edit.sel = crate::Selection::caret(end);
        remove_sentence(&mut edit);
        assert_eq!(edit.doc.para_at(&edit.sel.drag.end).unwrap().text, "");
        assert!(edit.doc.plain_text(StoryRef::Body).contains("First cell."));
    }

    #[test]
    fn deleting_the_previous_sentence_is_tracked_and_respects_read_only() {
        for accept in [false, true] {
            let mut edit = Session::new(Document::from_text("First. Last."));
            edit.sel = crate::Selection::caret(Pos::body(0, 12));
            run(&mut edit, "review.trackChanges", json!({"value":true}));
            remove_sentence(&mut edit);
            let changes = edit.run("review.changes", &json!({})).unwrap();
            assert!(changes.as_array().unwrap().iter().any(|entry| entry["kind"] == "delete"));
            run(&mut edit, if accept { "review.acceptAll" } else { "review.rejectAll" }, json!({}));
            assert_eq!(raw_rows(&edit), [if accept { "First. " } else { "First. Last." }]);
        }
        let mut edit = Session::new(Document::from_text("Keep this."));
        edit.sel = crate::Selection::caret(Pos::body(0, 10));
        run(&mut edit, "review.restrict", json!({"mode":"readOnly"}));
        assert!(edit.run("text.deleteSentenceBack", &json!({})).is_err());
        assert_eq!(raw_rows(&edit), ["Keep this."]);
    }

    #[test]
    fn splitting_paragraphs_removes_drop_caps_only_from_the_new_paragraph() {
        for kind in ["dropped", "margin"] {
            let mut edit = typed("Sails at the pier");
            run(&mut edit, "insert.dropCap", json!({"position":kind,"lines":3,"distance":4,"font":"Liberation Mono"}));
            assert_eq!(edit.doc.para_at(&Pos::body(0, 0)).unwrap().props.drop_cap, Some(3));
            go(&mut edit, Pos::body(0, 10));
            run(&mut edit, "text.newParagraph", json!({}));
            assert_eq!(edit.doc.body.len(), 2);
            let first = &edit.doc.para_at(&Pos::body(0, 0)).unwrap().props;
            let second = &edit.doc.para_at(&Pos::body(1, 0)).unwrap().props;
            assert_eq!(first.drop_cap, Some(3));
            assert!(
                second.drop_cap.is_none() && second.drop_cap_margin.is_none() && second.drop_cap_distance.is_none() && second.drop_cap_font.is_none()
            );
        }
    }

    #[test]
    fn no_op_caret_moves_keep_pending_formatting_and_real_moves_or_collapses_clear_it() {
        let mut edit = typed("Harbor ");
        let old = edit.sel.drag.end.clone();
        run(&mut edit, "format.font", json!({"name":"DejaVu Sans Mono"}));
        run(&mut edit, "format.size", json!({"size":19}));
        let pending = |edit: &Session| edit.pending_props().map(|props| (props.font.clone(), props.size));
        let want = Some((Some("DejaVu Sans Mono".into()), Some(19.0)));
        for extend in [false, true] {
            assert_eq!(pending(&edit), want);
            run(&mut edit, "caret.set", json!({"pos":old,"extend":extend}));
        }
        assert_eq!(pending(&edit), want);
        typ(&mut edit, "watch");
        let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
        for i in 7..12 {
            let props = p.props_of_char(i);
            assert_eq!((props.font.clone(), props.size), want.clone().unwrap());
        }
        for collapse in [false, true] {
            run(&mut edit, "format.font", json!({"name":"Georgia"}));
            run(&mut edit, "format.size", json!({"size":24}));
            assert_eq!(pending(&edit), Some((Some("Georgia".into()), Some(24.0))));
            if collapse {
                edit.sel = crate::Selection::new(Pos::body(0, 0), Pos::body(0, 5));
                go(&mut edit, Pos::body(0, 5));
            } else {
                go(&mut edit, Pos::body(0, 0));
            }
            assert!(edit.pending_props().is_none());
        }
        go(&mut edit, Pos::body(0, 0));
        run(&mut edit, "format.font", json!({"name":"Courier New"}));
        for extend in [false, true] {
            run(&mut edit, "caret.left", json!({"extend":extend}));
            assert_eq!(edit.sel.drag.end, Pos::body(0, 0));
            assert_eq!(edit.pending_props().unwrap().font.as_deref(), Some("Courier New"));
        }
    }

    #[test]
    fn vertical_text_preserves_goal_distance_and_uses_visual_selection_direction() {
        let assign = |edit: &mut Session, anchor: Pos, focus: Pos| {
            edit.sel = crate::Selection::new(anchor, focus);
            edit.goal_x = None;
        };
        for (mode, forward, back, switch, to_earlier) in
            [("down", "caret.down", "caret.up", "caret.left", "caret.right"), ("up", "caret.up", "caret.down", "caret.right", "caret.left")]
        {
            let mut edit = typed("abcd\nx\nabcd");
            run(&mut edit, "layout.textDirection", json!({"value":mode}));
            assign(&mut edit, Pos::body(0, 1), Pos::body(0, 1));
            for (verb, offset) in [(forward, 2), (back, 1)] {
                run(&mut edit, verb, json!({}));
                assert_eq!(edit.sel.drag.end, Pos::body(0, offset));
            }
            assign(&mut edit, Pos::body(0, 3), Pos::body(0, 3));
            for (verb, row, offset) in [(switch, 1, 1), (switch, 2, 3), (to_earlier, 1, 1), (to_earlier, 0, 3)] {
                run(&mut edit, verb, json!({}));
                assert_eq!(edit.sel.drag.end, Pos::body(row, offset));
            }
            for (verb, want) in [(switch, Pos::body(2, 2)), (to_earlier, Pos::body(0, 1))] {
                assign(&mut edit, Pos::body(0, 1), Pos::body(2, 2));
                run(&mut edit, verb, json!({}));
                assert_eq!(edit.sel, crate::Selection::caret(want));
            }
            if mode == "down" {
                assign(&mut edit, Pos::body(1, 1), Pos::body(1, 1));
                run(&mut edit, switch, json!({"extend":true}));
                assert_eq!((edit.sel.drag.start, edit.sel.drag.end), (Pos::body(1, 1), Pos::body(2, 1)));
            }
        }
        let mut edit = s();
        run(&mut edit, "insert.table", json!({"rows":1,"cols":2}));
        run(&mut edit, "text.insert", json!({"text":"abc"}));
        run(&mut edit, "table.textDirection", json!({"value":"down"}));
        let at = |off| Pos::new(StoryRef::Body, Path(vec![0, 0, 0, 0]), off);
        assign(&mut edit, at(2), at(2));
        for (key, off) in [("caret.left", 1), ("caret.right", 2)] {
            run(&mut edit, key, json!({}));
            assert_eq!(edit.sel.drag.end, at(off));
        }
    }
}

mod equation_input {
    use super::*;
    use document::{
        InlineObject,
        math::{MNode, ScriptKind, parse_linear},
    };

    fn enter(keys: &str, latex: bool) -> Session {
        let mut edit = s();
        run(&mut edit, "insert.equation", json!({}));
        if latex {
            run(&mut edit, "equation.inputFormat", json!({"format":"latex"}));
        }
        for ch in keys.chars() {
            run(&mut edit, "equation.type", json!({"text":ch.to_string()}));
        }
        edit
    }

    #[test]
    fn equation_names_commit_at_punctuation_or_spaces_without_consuming_symbol_prefixes() {
        for (name, coefficient) in [("c", 25), ("d", 36)] {
            let keys = format!("{name}={coefficient}\\sqrt(13)/13 ");
            let got = enter(&keys, false).run("equation.get", &json!({})).unwrap();
            assert_eq!(got["linear"], format!("{name}=({coefficient}√13)/13"));
            assert_eq!(got["latex"], format!("{name}=\\frac{{{coefficient}\\sqrt{{13}}}}{{13}}"));
        }
        for keys in ["\\sqrt z ", "\\sqrt (z) "] {
            let got = enter(keys, false).run("equation.get", &json!({})).unwrap();
            assert_eq!((got["linear"].as_str(), got["latex"].as_str()), (Some("√z"), Some("\\sqrt{z}")));
        }
        for (keys, latex, want) in [
            ("\\alpha+\\beta ", false, "α+β"),
            ("\\alpha+", false, "α+"),
            ("\\alpha ", false, "α"),
            ("\\in ", false, "∈"),
            ("\\in+", false, "∈+"),
            ("\\int ", false, "∫"),
            ("\\int+", false, "∫+"),
            ("\\infty ", false, "∞"),
            ("\\le+\\leq ", false, "≤+≤"),
            ("\\alp+", false, "\\alp+"),
            ("\\alpha\\beta ", false, "αβ"),
            ("\\alphax", false, "\\alphax"),
            ("\\alpha1", false, "\\alpha1"),
            ("\\sqrt{2} ", true, "√2"),
        ] {
            assert_eq!(enter(keys, latex).run("equation.get", &json!({})).unwrap()["linear"], want, "{keys}");
        }
    }

    #[test]
    fn nested_superscripts_build_to_the_right_during_key_by_key_input() {
        let edit = enter("u^v^w ", false);
        let at = &edit.math.as_ref().unwrap().at;
        let object = edit.doc.para_at(at).unwrap().object_at(at.off).unwrap();
        let InlineObject::Equation { math, linear, .. } = object else {
            panic!("expected equation");
        };
        let nodes = if math.nodes.is_empty() && !math.linear { parse_linear(linear) } else { math.nodes.clone() };
        let script = |nodes: &[MNode], expected: &str| match nodes {
            [MNode::Script { kind: ScriptKind::Sup, base, .. }] => assert!(matches!(base.as_slice(),[MNode::Run(r)] if r.text==expected)),
            _ => panic!("Expected a superscript, got {nodes:?}"),
        };
        script(&nodes, "u");
        let [MNode::Script { sup, .. }] = &nodes[..] else { panic!("expected a superscript") };
        script(sup, "v");
        let [MNode::Script { sup, .. }] = &sup[..] else { panic!("expected a nested superscript") };
        assert!(matches!(sup.as_slice(),[MNode::Run(r)]if r.text=="w"));
    }
}

mod numbering_gallery {
    use super::*;

    const PRESETS: [(&str, [&str; 3]); 7] = [
        ("numbered", ["1.", "2.", "3."]),
        ("numberedParen", ["1)", "2)", "3)"]),
        ("outline", ["I.", "II.", "III."]),
        ("upperLetter", ["A.", "B.", "C."]),
        ("lowerLetter", ["a)", "b)", "c)"]),
        ("lowerLetterDot", ["a.", "b.", "c."]),
        ("lowerRoman", ["i.", "ii.", "iii."]),
    ];

    fn preset(edit: &mut Session, kind: &str) {
        run(edit, "para.numbering", json!({"kind":kind}));
    }

    #[test]
    fn every_gallery_preset_has_its_own_labels_selecting_it_again_turns_it_off_and_switching_keeps_it() {
        let labels = |edit: &mut Session| numbers(edit).into_iter().map(|(label, _)| label.unwrap_or_default()).collect::<Vec<_>>();
        for (kind, want) in PRESETS {
            let mut edit = typed("North\nCenter\nSouth");
            run(&mut edit, "select.all", json!({}));
            preset(&mut edit, kind);
            assert_eq!(labels(&mut edit), want);
            preset(&mut edit, kind);
            assert_eq!(labels(&mut edit), ["", "", ""]);
        }
        let mut edit = typed("North\nCenter\nSouth");
        run(&mut edit, "select.all", json!({}));
        for (kind, want) in PRESETS {
            preset(&mut edit, kind);
            assert_eq!(labels(&mut edit), want);
        }
        for (from, _) in PRESETS {
            for (to, _) in PRESETS.into_iter().filter(|(to, _)| *to != from) {
                for level in 0..9 {
                    let mut edit = typed("North");
                    preset(&mut edit, from);
                    run(&mut edit, "para.listLevel", json!({"level":level}));
                    preset(&mut edit, to);
                    assert!(numbers(&mut edit)[0].0.is_some(), "{from} → {to}, level {level}");
                }
            }
        }
    }

    #[test]
    fn changing_depth_overrides_direct_ruler_offsets_but_plain_ruler_edits_move_the_list() {
        fn measurements(edit: &mut Session) -> (f32, f32) {
            edit.layout()
                .pages
                .iter()
                .flat_map(|p| &p.items)
                .find_map(|item| match item {
                    layout::Placed::Lines { para, l0: 0, .. } => Some((para.label.as_ref()?.x, *para.lines.first()?.xs.first()?)),
                    _ => None,
                })
                .unwrap()
        }
        for (command, args, start) in [
            ("para.listLevel", json!({"level":1}), 0),
            ("para.indent", json!({}), 0),
            ("para.demote", json!({}), 0),
            ("text.tab", json!({}), 0),
            ("text.backTab", json!({}), 1),
            ("para.outdent", json!({}), 1),
            ("para.promote", json!({}), 1),
        ] {
            let outcomes = [false, true].map(|manual| {
                let mut edit = typed("Item");
                preset(&mut edit, "upperLetter");
                if start != 0 {
                    run(&mut edit, "para.listLevel", json!({"level":start}));
                }
                let original = measurements(&mut edit);
                if manual {
                    run(&mut edit, "para.indents", json!({"left":128,"firstLine":-8}));
                    assert_ne!(measurements(&mut edit), original);
                }
                if command == "text.tab" {
                    run(&mut edit, "caret.home", json!({}));
                }
                run(&mut edit, command, args.clone());
                measurements(&mut edit)
            });
            assert_eq!(outcomes[0], outcomes[1], "{command}");
        }
    }
}

mod paste_spacing {
    use super::*;
    use document::{Document, InlineObject, Path, para::OBJ};

    fn at(text: &str, position: Option<usize>) -> Session {
        let mut edit = Session::new(Document::from_text(text));
        let pos = position.map_or_else(|| edit.doc.end_of(StoryRef::Body), |offset| Pos::body(0, offset));
        run(&mut edit, "caret.set", json!({"pos": pos}));
        edit
    }

    use crate::tests::text as body;

    fn range(edit: &mut Session, anchor: Pos, focus: Pos) {
        run(edit, "select.range", json!({"anchor": anchor, "focus": focus}));
    }

    fn span(edit: &mut Session, a: usize, b: usize) {
        range(edit, Pos::body(0, a), Pos::body(0, b));
    }

    fn track(edit: &mut Session) {
        run(edit, "review.trackChanges", json!({"value": true}));
    }

    fn paste(edit: &mut Session, text: &str) {
        run(edit, "edit.paste", json!({"text": text}));
    }

    #[test]
    fn all_paste_formats_add_exactly_one_space_after_a_completed_sentence() {
        let direct = [
            ("edit.paste", json!({"text":"quay"})),
            ("edit.paste", json!({"html":"<p><strong>quay</strong></p>"})),
            ("edit.pasteText", json!({"text":"quay"})),
            ("edit.pasteMerge", json!({"html":"<p><em>quay</em></p>"})),
            ("edit.pasteSpecial", json!({"as":"text","text":"quay"})),
            ("edit.pasteSpecial", json!({"as":"html","html":"<p>quay</p>"})),
            ("edit.pasteSpecial", json!({"as":"rtf","rtf":r"{\rtf1\ansi quay}"})),
            ("edit.pasteNestedTable", json!({"html":"<p>quay</p>"})),
        ];
        let mut edit = at("north south. Closed.", None);
        for (verb, args) in direct {
            run(&mut edit, "caret.docEnd", json!({}));
            run(&mut edit, verb, args);
            assert_eq!(body(&edit), "north south. Closed. quay", "{verb}");
            run(&mut edit, "edit.undo", json!({}));
        }
        for (from, to) in [(0, 5), (6, 11)] {
            span(&mut edit, from, to);
            run(&mut edit, "edit.copy", json!({}));
        }
        for (verb, args, expected) in [
            ("edit.pasteClipboardItem", json!({"index":0}), "north south. Closed. south"),
            ("edit.pasteAllClipboard", json!({}), "north south. Closed. northsouth"),
        ] {
            run(&mut edit, "caret.docEnd", json!({}));
            let before = body(&edit);
            run(&mut edit, verb, args);
            let pasted = body(&edit);
            if verb == "edit.pasteClipboardItem" {
                assert!(pasted.strip_prefix(&before).is_some_and(|s| s.starts_with(' ') && !s.starts_with("  ")));
            } else {
                assert_eq!(pasted, expected);
            }
            run(&mut edit, "edit.undo", json!({}));
            assert_eq!(body(&edit), before);
        }
    }

    #[test]
    fn sentence_spacing_checks_punctuation_and_neighbors_without_changing_words() {
        for (prefix, new, space) in [
            ("Closed.", "open", true),
            ("Closed!", "open", true),
            ("Closed?", "open", true),
            ("Closed. ", "open", false),
            ("part", "ed", false),
            ("4.", "21", false),
            ("(", "open", false),
            ("...", "open", false),
            ("Closed.", " open", false),
            ("Closed,", "open", false),
            ("Closed;", "open", false),
            ("Closed:", "open", false),
            ("你好.", "世界", false),
            ("你好.", "ひらがな", false),
            ("你好.", "カタカナ", false),
            ("你好.", "ｶﾀｶﾅ", false),
            ("你好.", "𠀀", false),
            ("你好.", "สวัสดี", false),
            ("你好.", "word", true),
            ("你好.", "слово", true),
        ] {
            let mut edit = at(prefix, None);
            paste(&mut edit, new);
            assert_eq!(body(&edit), format!("{prefix}{}{new}", if space { " " } else { "" }), "{prefix:?} + {new:?}");
        }
        let mut edit = at("a.b", Some(2));
        paste(&mut edit, "x");
        assert_eq!(body(&edit), "a.xb");
        let mut edit = at("Closed!", None);
        run(&mut edit, "file.options", json!({"pasteAdjustsSpacing":false}));
        paste(&mut edit, "again");
        assert_eq!(body(&edit), "Closed!again");
    }

    #[test]
    fn replacement_uses_the_first_visible_character_of_linear_and_column_selections() {
        for column in [false, true] {
            for (line, from, to, word, expected) in
                [("www.example.edu", 12, 15, "gov", "www.example.gov"), ("Hello. x", 6, 8, "again", "Hello. again")]
            {
                let before = if column { format!("{line}\n{line}") } else { line.into() };
                let mut edit = at(&before, None);
                let verb = if column { "select.column" } else { "select.range" };
                run(&mut edit, verb, json!({"anchor":Pos::body(0,from),"focus":Pos::body(usize::from(column),to)}));
                assert_eq!(edit.column_segments().is_some(), column);
                paste(&mut edit, word);
                let got = body(&edit);
                assert_eq!(got.lines().next(), Some(expected), "{verb}");
                assert!(!got.contains(". gov"));
                if !column && line.starts_with("www.") {
                    span(&mut edit, from, to);
                    run(&mut edit, "edit.paste", json!({"html":"<p><strong>net</strong></p>"}));
                    assert_eq!(body(&edit), "www.example.net");
                }
            }
        }
    }

    #[test]
    fn spacing_is_part_of_the_pasted_revision_and_the_same_undo_step() {
        let mut edit = at("Released.", None);
        track(&mut edit);
        let history = edit.undo_depth();
        paste(&mut edit, "repeat");
        assert_eq!(body(&edit), "Released. repeat");
        assert_eq!(edit.undo_depth(), history + 1);
        run(&mut edit, "review.rejectAll", json!({}));
        assert_eq!(body(&edit), "Released.");
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(body(&edit), "Released. repeat");
        run(&mut edit, "edit.undo", json!({}));
        assert_eq!(body(&edit), "Released.");

        let mut edit = at("A. Carry the crate. B.", None);
        track(&mut edit);
        let end = "A. Carry the crate.".len();
        span(&mut edit, 3, end);
        run(&mut edit, "edit.cut", json!({}));
        run(&mut edit, "caret.set", json!({"pos":Pos::body(0,2)}));
        run(&mut edit, "edit.paste", json!({}));
        let inserted = |edit: &Session| {
            let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
            p.run_ranges().filter(|(_, props)| props.ins.is_some()).map(|(range, _)| &p.text[range]).collect::<String>()
        };
        assert_eq!(inserted(&edit), " Carry the crate.");
        let offset = body(&edit).find("Carry").unwrap();
        span(&mut edit, offset, offset + "Carry the crate.".len());
        run(&mut edit, "review.reject", json!({}));
        assert!(inserted(&edit).is_empty());
        assert_eq!(body(&edit), "A. Carry the crate. B.");
    }

    #[test]
    fn spacing_reads_the_accepted_neighbors_and_the_visible_start_of_copied_text() {
        for (before, from, to, dest, word, expected) in [("release.", 7, 8, 8, "note", "releasenote"), ("Hi.removeZ", 3, 9, 3, "x", "Hi.xZ")] {
            let mut edit = at(before, None);
            track(&mut edit);
            span(&mut edit, from, to);
            run(&mut edit, "text.delete", json!({}));
            run(&mut edit, "caret.set", json!({"pos":Pos::body(0,dest)}));
            paste(&mut edit, word);
            run(&mut edit, "review.acceptAll", json!({}));
            assert_eq!(body(&edit), expected);
        }
        let mut edit = at("9west Corner.", None);
        track(&mut edit);
        span(&mut edit, 0, 1);
        run(&mut edit, "text.delete", json!({}));
        span(&mut edit, 0, 5);
        run(&mut edit, "edit.copy", json!({}));
        run(&mut edit, "caret.docEnd", json!({}));
        run(&mut edit, "edit.paste", json!({}));
        run(&mut edit, "review.acceptAll", json!({}));
        assert_eq!(body(&edit), "west Corner. west");
    }

    #[test]
    fn comment_and_bookmark_boundaries_do_not_affect_word_spacing() {
        for (verb, args) in [("review.newComment", json!({"text":"Check spelling"})), ("insert.bookmark", json!({"name":"Shed"}))] {
            let mut edit = at("Last stop.", None);
            run(&mut edit, "select.text", json!({"text":"stop."}));
            run(&mut edit, verb, args.clone());
            run(&mut edit, "caret.docEnd", json!({}));
            paste(&mut edit, "continue");
            assert_eq!(body(&edit), "Last stop. continue");
            let mut edit = at("sample.example.org", None);
            run(&mut edit, "select.text", json!({"text":"org"}));
            run(&mut edit, verb, args);
            let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
            let (start, end) = (p.text.find(OBJ).unwrap(), p.len());
            span(&mut edit, start, end);
            paste(&mut edit, "com");
            assert_eq!(body(&edit), "sample.example.com");
        }
    }

    #[test]
    fn placeholder_and_field_markers_do_not_count_as_visible_neighbors() {
        let mut edit = s();
        run(&mut edit, "developer.plainText", json!({}));
        run(&mut edit, "developer.properties", json!({"placeholder":"Fill this in."}));
        let end = edit.doc.control_at(&edit.sel.drag.end).unwrap().markers.end;
        run(&mut edit, "caret.set", json!({"pos":end}));
        assert!(edit.doc.control_at(&edit.sel.drag.end).unwrap().control.showing_placeholder);
        paste(&mut edit, "Ida");
        assert_eq!(body(&edit), "Ida");

        for (tail, html, expected) in [("9", false, "Ready.text9"), ("", false, "Ready. text"), (" remaining", true, "Ready. text remaining")] {
            let mut doc = Document::new();
            let p = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
            let props = Default::default();
            p.insert_object(0, InlineObject::FieldStart { form: String::new(), instr: "ADDIN Local".into(), locked: false, dirty: false }, &props)
                .unwrap();
            p.insert_text(p.len(), "Ready.", &props).unwrap();
            let before_end = p.len();
            p.insert_object(before_end, InlineObject::FieldEnd, &props).unwrap();
            p.insert_text(p.len(), tail, &props).unwrap();
            let mut edit = Session::new(doc);
            edit.sel = crate::Selection::caret(Pos::body(0, before_end));
            if html {
                run(&mut edit, "edit.paste", json!({"html":"<p>text</p>"}));
            } else {
                paste(&mut edit, "text");
            }
            assert!(body(&edit).ends_with(expected), "{:?}", body(&edit));
        }
    }

    #[test]
    fn a_deleted_paragraph_mark_is_transparent_in_either_direction() {
        for (following, caret_paragraph, deleted, expected) in
            [("Z", 0, true, "Ready.textZ"), ("Z", 0, false, "Ready. text\nZ"), ("", 1, true, "Ready. text")]
        {
            let mut edit = at(&format!("Ready.\n{following}"), None);
            let stop = Pos::body(0, "Ready.".len());
            if deleted {
                track(&mut edit);
                range(&mut edit, stop.clone(), Pos::body(1, 0));
                run(&mut edit, "text.delete", json!({}));
                assert!(edit.doc.para_at(&stop).unwrap().mark.del.is_some());
            }
            let caret = if caret_paragraph == 0 { stop } else { Pos::body(1, 0) };
            run(&mut edit, "caret.set", json!({"pos":caret}));
            paste(&mut edit, "text");
            if deleted {
                run(&mut edit, "review.acceptAll", json!({}));
            }
            assert_eq!(body(&edit), expected);
        }
    }
}

mod page_break_editing {
    use super::*;
    use document::{
        Document, Path,
        para::{OBJ, PAGE_BREAK},
        props::Align,
    };

    fn fixture(text: &str, off: usize) -> Session {
        let mut session = typed(text);
        session.sel = crate::Selection::caret(Pos::body(0, off));
        session
    }

    fn page(session: &mut Session) -> Option<usize> {
        let pos = session.sel.drag.end.clone();
        session.layout().page_of(&pos)
    }

    #[test]
    fn insertion_commands_put_the_break_in_its_own_paragraph_and_move_the_caret() {
        let marker = PAGE_BREAK.to_string();
        for (cmd, args) in [("text.pageBreak", json!({})), ("insert.pageBreak", json!({})), ("layout.break", json!({"kind":"page"}))] {
            for (text, off, expected) in [
                ("lowhigh", 3, vec!["low", marker.as_str(), "high"]),
                ("low", 3, vec!["low", marker.as_str(), ""]),
                ("low", 0, vec![marker.as_str(), "low"]),
            ] {
                let mut session = fixture(text, off);
                run(&mut session, cmd, args.clone());
                assert_eq!(raw_rows(&session), expected, "{cmd}");
                assert_eq!(session.sel.drag.end, Pos::body(expected.len() - 1, 0));
                assert_eq!(page(&mut session), Some(1));
                if text == "lowhigh" {
                    run(&mut session, "para.alignCenter", json!({}));
                    let aligns = session.doc.body.iter().map(|b| b.as_para().unwrap().props.align).collect::<Vec<_>>();
                    assert_eq!(aligns, [None, None, Some(Align::Center)]);
                    run(&mut session, "edit.undo", json!({}));
                    typ(&mut session, "\n");
                    assert_eq!(raw_rows(&session), ["low", marker.as_str(), "", "high"]);
                    assert_eq!(page(&mut session), Some(1));
                    run(&mut session, "edit.undo", json!({}));
                }
                run(&mut session, "edit.undo", json!({}));
                assert_eq!(raw_rows(&session), [text]);
            }
        }
    }

    #[test]
    fn blank_page_at_a_document_boundary_adds_one_page_per_command() {
        for (text, off) in [("", 0), ("low", 0), ("low", 3)] {
            let mut session = fixture(text, off);
            for count in 2..=3 {
                run(&mut session, "insert.blankPage", json!({}));
                assert_eq!(session.layout().pages.len(), count);
                assert_eq!(page(&mut session), Some(count - 1));
            }
            run(&mut session, "edit.undo", json!({}));
            assert_eq!(session.layout().pages.len(), 2);
            run(&mut session, "edit.undo", json!({}));
            assert_eq!(raw_rows(&session), [text]);
        }
    }

    #[test]
    fn blank_page_reuses_an_existing_page_break_on_either_side() {
        for pos in [Pos::body(0, 3), Pos::body(1, 0), Pos::body(2, 0)] {
            let mut session = fixture("lowhigh", 3);
            run(&mut session, "insert.pageBreak", json!({}));
            session.sel = crate::Selection::caret(pos);
            run(&mut session, "insert.blankPage", json!({}));
            let layout = session.layout();
            assert_eq!(layout.pages.len(), 3);
            assert_eq!(layout.page_of(&Pos::body(0, 0)), Some(0));
            assert_eq!(layout.page_of(&session.doc.end_of(StoryRef::Body)), Some(2));
        }
    }

    #[test]
    fn page_breaks_in_cells_headers_and_single_line_controls_stay_inside_the_paragraph() {
        let mut session = s();
        run(&mut session, "insert.table", json!({"rows":1,"cols":1}));
        typ(&mut session, "lamp");
        run(&mut session, "text.pageBreak", json!({}));
        assert_eq!(session.doc.para_at(&session.sel.drag.end).unwrap().text, format!("lamp{PAGE_BREAK}"));
        let mut session = Session::new(Document::new());
        let part =
            session.doc.add_part(document::PartKind::Header, vec![document::para_block(document::Paragraph::with_text("lamp", Default::default()))]);
        session.doc.last_section.headers.default = Some(part);
        let story = StoryRef::part(part);
        session.sel = crate::Selection::caret(Pos::new(story, Path::top(0), 2));
        run(&mut session, "text.pageBreak", json!({}));
        assert_eq!(session.doc.para_at(&session.sel.drag.end).unwrap().text, format!("la{PAGE_BREAK}mp"));
        assert_eq!(session.doc.para_paths(story), [Path::top(0)]);
        let mut session = s();
        run(&mut session, "developer.plainText", json!({}));
        typ(&mut session, "lamp");
        run(&mut session, "text.pageBreak", json!({}));
        assert_eq!(raw_rows(&session), [format!("{OBJ}lamp{PAGE_BREAK}{OBJ}")]);

        let end_first = OBJ.len_utf8() + 2;
        let after = OBJ.len_utf8() * 2 + 3;
        for (a, b, expected) in
            [(0, end_first, vec![PAGE_BREAK.to_string(), format!("{OBJ}b{OBJ}y")]), (end_first, after, vec![format!("x{OBJ}a{PAGE_BREAK}{OBJ}y")])]
        {
            for (anchor, focus) in [(a, b), (b, a)] {
                let mut session = typed("x");
                run(&mut session, "developer.plainText", json!({}));
                typ(&mut session, "ab");
                run(&mut session, "caret.docEnd", json!({}));
                typ(&mut session, "y");
                session.sel = crate::Selection::new(Pos::body(0, anchor), Pos::body(0, focus));
                run(&mut session, "text.pageBreak", json!({}));
                assert_eq!(raw_rows(&session), expected);
            }
        }
    }

    #[test]
    fn deleting_adjacent_to_a_break_joins_the_matching_paragraphs_before_removing_the_break() {
        for (original, verb, dest, expected, caret) in [
            ("lowhigh", "text.backspace", None, vec!["low".into(), format!("{PAGE_BREAK}high")], Pos::body(1, 1)),
            ("lowhigh", "text.delete", Some(Pos::body(0, 3)), vec![format!("low{PAGE_BREAK}"), "high".into()], Pos::body(0, 3)),
            ("low", "text.backspace", None, vec!["low".into(), PAGE_BREAK.to_string()], Pos::body(1, 1)),
        ] {
            let mut session = fixture(original, 3);
            run(&mut session, "text.pageBreak", json!({}));
            if let Some(pos) = dest {
                session.sel = crate::Selection::caret(pos);
            }
            run(&mut session, verb, json!({}));
            assert_eq!(raw_rows(&session), expected);
            assert_eq!(session.sel.drag.end, caret);
            if original == "lowhigh" && verb == "text.backspace" {
                assert_eq!(page(&mut session), Some(1));
            }
        }
        let mut session = fixture("low", 3);
        run(&mut session, "text.pageBreak", json!({}));
        typ(&mut session, "1. high");
        session.sel = crate::Selection::caret(Pos::body(2, 0));
        for keep_indent in [true, false] {
            run(&mut session, "text.backspace", json!({}));
            assert_eq!(paras(&session)[2], ParagraphRow { text: "high", level: None, list_style: keep_indent });
        }
        run(&mut session, "text.backspace", json!({}));
        assert_eq!(raw_rows(&session), ["low".into(), format!("{PAGE_BREAK}high")]);
    }

    #[test]
    fn a_break_replaces_a_selection_at_its_first_offset_in_either_direction() {
        let marker = PAGE_BREAK.to_string();
        for (a, b, expected) in [(0, 3, vec![marker.as_str(), " high"]), (4, 8, vec!["Low ", marker.as_str(), ""])] {
            for (anchor, focus) in [(a, b), (b, a)] {
                let mut edit = fixture("low high", 0);
                edit.sel = crate::Selection::new(Pos::body(0, anchor), Pos::body(0, focus));
                run(&mut edit, "text.pageBreak", json!({}));
                assert_eq!(raw_rows(&edit), expected);
                assert_eq!(edit.sel.drag.end, Pos::body(expected.len() - 1, 0));
            }
        }
    }

    #[test]
    fn a_split_preserves_heading_and_list_format_and_tracks_both_break_marks() {
        for kind in ["heading", "list", "tracked"] {
            let mut session = if kind == "list" { fixture("1. lowhigh", 3) } else { fixture("lowhigh", 3) };
            if kind == "heading" {
                run(&mut session, "para.heading1", json!({}));
            }
            if kind == "tracked" {
                session.doc.settings.track_changes = true;
            }
            let style = session.doc.para_at(&Pos::body(0, 0)).unwrap().props.style.clone();
            let depth = session.undo_depth();
            run(&mut session, "text.pageBreak", json!({}));
            assert_eq!(raw_rows(&session), ["low".to_string(), PAGE_BREAK.to_string(), "high".into()]);
            let blocks: Vec<_> = session.doc.body.iter().map(|b| b.as_para().unwrap()).collect();
            if kind == "heading" {
                assert!(style.is_some() && blocks.iter().all(|p| p.props.style == style));
            }
            if kind == "list" {
                assert!(blocks.iter().all(|p| p.props.numbering.is_some()));
            }
            if kind == "tracked" {
                assert!(blocks[0].mark.ins.is_some() && blocks[1].mark.ins.is_some() && blocks[1].props_of_char(0).ins.is_some());
                assert_eq!(session.undo_depth(), depth + 1);
                run(&mut session, "edit.undo", json!({}));
                assert_eq!(raw_rows(&session), ["lowhigh"]);
            }
        }
    }

    #[test]
    fn refreshing_the_contents_leaves_the_first_heading_on_the_next_page() {
        let mut session = s();
        run(&mut session, "references.toc", json!({}));
        run(&mut session, "caret.docEnd", json!({}));
        run(&mut session, "insert.pageBreak", json!({}));
        for chapter in 1..=15 {
            run(&mut session, "para.style", json!({"style":"Heading 1"}));
            run(&mut session, "text.insert", json!({"text":format!("Chapter {chapter}")}));
            run(&mut session, "text.newParagraph", json!({}));
        }
        run(&mut session, "caret.docStart", json!({}));
        run(&mut session, "references.toc", json!({}));
        let rows = raw_rows(&session);
        let chapter = rows.iter().position(|row| row.contains("Chapter 1") && !row.contains('\t')).unwrap();
        assert_eq!(session.layout().page_of(&Pos::body(chapter, "Chapter 1".len())), Some(1));
        assert_eq!(rows.iter().filter(|p| p.contains(PAGE_BREAK)).collect::<Vec<_>>(), [&PAGE_BREAK.to_string()]);
    }

    #[test]
    fn undoing_a_sentence_capital_keeps_the_paragraph_break() {
        let mut session = typed("garden\n");
        assert_eq!(raw_rows(&session), ["Garden", ""]);
        run(&mut session, "edit.undo", json!({}));
        assert_eq!(raw_rows(&session), ["garden", ""]);
        assert_eq!(session.sel.drag.end, Pos::body(1, 0));
    }
}
