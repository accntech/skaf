//! Three-column presets remain editable in the section's header or footer.
use serde_json::json;
use skaf_docs_engine::Session;
use skaf_docs_model::{Document, Path, Pos, StoryRef, props::Align};

const BODY: &str = "Body text";
const COLUMNS: [(&str, Align); 3] = [("Left text", Align::Left), ("Middle text", Align::Center), ("Right text", Align::Right)];

#[derive(Clone, Copy)]
struct StoryPreset {
    insert: &'static str,
    style: &'static str,
}

impl StoryPreset {
    const HEADER: Self = Self { insert: "insert.header", style: "Header" };
    const FOOTER: Self = Self { insert: "insert.footer", style: "Footer" };

    fn story(self, document: &Document) -> StoryRef {
        let section = &document.last_section;
        let stories = if self.insert == Self::HEADER.insert { section.headers } else { section.footers };
        StoryRef::part(stories.default.expect("preset is wired to the default story"))
    }

    fn check_cells(self, document: &Document, width: f32, filled: bool) {
        let story = self.story(document);
        let blocks = document.story(story).expect("the header or footer exists");
        let grid = blocks.first().and_then(|block| block.as_table()).expect("the preset starts with an editable table");
        let [row] = grid.rows.as_slice() else { panic!("expected one row") };
        assert_eq!(row.cells.len(), COLUMNS.len());
        assert_eq!(grid.grid.len(), COLUMNS.len());
        assert!(grid.props.fixed, "typing cannot change the column widths");
        assert!(!grid.props.borders.expect("border settings").any_visible());
        assert_ne!(grid.props.style.as_deref(), Some("TableGrid"));
        for (index, (cell, (label, align))) in row.cells.iter().zip(COLUMNS).enumerate() {
            assert_eq!(cell.span(), 1, "column {index}");
            assert!((grid.grid[index] - width / 3.0).abs() < 0.03, "column {index} is not one third of {width} points");
            let [block] = cell.blocks.as_slice() else { panic!("expected one paragraph in column {index}") };
            let paragraph = block.as_para().expect("expected editable text");
            assert_eq!(paragraph.props.style.as_deref(), Some(self.style));
            assert_eq!(paragraph.props.align, Some(align));
            assert_eq!(paragraph.text, if filled { label } else { "" });
            if filled {
                for (_, props) in paragraph.run_ranges() {
                    assert_eq!(props.bold == Some(true), index == 1, "column {index}");
                }
            }
        }
        assert!((grid.grid.iter().sum::<f32>() - width).abs() < 0.1);
        assert_eq!(document.plain_text(StoryRef::Body), BODY);
    }
}

fn column_start(story: StoryRef, col: usize) -> Pos {
    Pos::new(story, Path(vec![0, 0, col as u32, 0]), 0)
}

#[test]
fn three_columns_are_borderless_cells_with_the_story_style_and_section_width() {
    for preset in [StoryPreset::HEADER, StoryPreset::FOOTER] {
        for replace in [false, true] {
            let mut document = Document::from_text(BODY);
            let section = &mut document.last_section;
            section.page_w = if replace { 612.0 } else { 540.0 };
            section.margin_left = 72.0;
            section.margin_right = 45.0;
            let width = section.text_width();
            let mut session = Session::new(document);

            if replace {
                session.run(preset.insert, &json!({ "text": "Prior content" })).unwrap();
                session.run("insert.closeHeader", &json!({})).unwrap();
            }
            let before = session.doc.clone();
            let depth = session.undo_depth();
            let result = session.run(preset.insert, &json!({ "preset": "blankThree" })).unwrap();
            let story = preset.story(&session.doc);
            assert_eq!(story, StoryRef::part(result["story"].as_u64().unwrap() as u32));
            assert_eq!(session.sel.drag.end, column_start(story, 0));
            preset.check_cells(&session.doc, width, false);
            let blank = session.doc.clone();

            assert_eq!(session.undo_depth(), depth + 1);
            session.run("edit.undo", &json!({})).unwrap();
            assert_eq!(session.doc, before);
            session.run("edit.redo", &json!({})).unwrap();
            assert_eq!(session.doc, blank);

            for (index, (text, _)) in COLUMNS.into_iter().enumerate() {
                if index != 0 {
                    session.run("text.tab", &json!({})).unwrap();
                }
                assert_eq!(session.sel.drag.end, column_start(story, index));
                session.run("text.insert", &json!({ "text": text })).unwrap();
            }
            let filled = session.doc.clone();
            session.run("edit.undo", &json!({})).unwrap();
            let partial = session.doc.plain_text(story);
            assert!(partial.contains(COLUMNS[0].0) && partial.contains(COLUMNS[1].0));
            assert!(!partial.contains(COLUMNS[2].0));
            session.run("edit.redo", &json!({})).unwrap();
            assert_eq!(session.doc, filled);

            session.run("select.text", &json!({ "text": COLUMNS[1].0 })).unwrap();
            session.run("format.bold", &json!({ "value": true })).unwrap();
            preset.check_cells(&session.doc, width, true);
            let mut restored = session.doc;
            for _ in 0..2 {
                let archive = skaf_docs_docx::write(&restored).expect("save the three aligned cells");
                restored = skaf_docs_docx::read(&archive).expect("reopen a three-column story");
                preset.check_cells(&restored, width, true);
            }
        }
    }
}

#[test]
fn explicit_text_keeps_precedence_over_the_preset() {
    for preset in [StoryPreset::HEADER, StoryPreset::FOOTER] {
        let mut session = Session::new(Document::from_text(BODY));
        let caption = "Keep explicit text";
        session.run(preset.insert, &json!({ "text": caption, "preset": "blankThree" })).unwrap();
        let blocks = session.doc.story(preset.story(&session.doc)).unwrap();
        let paragraph = blocks.first().and_then(|block| block.as_para()).expect("the explicit content is a paragraph");
        assert_eq!(paragraph.text, caption);
        assert!(blocks.iter().all(|block| block.as_para().is_some()));
        assert_eq!(session.doc.plain_text(StoryRef::Body), BODY);
    }
}
