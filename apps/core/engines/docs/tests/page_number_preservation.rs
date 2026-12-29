#![cfg(test)]

use std::sync::Arc;

use document::para::{GroupChild, InlineObject};
use document::props::{Align, CharProps};
use document::{Block, Document, Paragraph, PartKind, Path, StoryRef, Table, para_block};
use serde_json::{Value, json};
use skaf_docs_engine::{Selection, Session};

#[derive(Clone, Copy)]
enum Margin {
    Header,
    Footer,
}

const MARGINS: [Margin; 2] = [Margin::Footer, Margin::Header];

fn command(session: &mut Session, name: &str, args: Value) -> Value {
    session.run(name, &args).unwrap_or_else(|error| panic!("{name} {args}: {error}"))
}

fn story(result: Value) -> StoryRef {
    StoryRef::part(u32::try_from(result["story"].as_u64().unwrap()).unwrap())
}

fn session() -> Session {
    Session::new(Document::from_text("Main body"))
}

impl Margin {
    fn create(self, session: &mut Session, text: &str) -> StoryRef {
        let action = match self {
            Self::Header => "insert.header",
            Self::Footer => "insert.footer",
        };
        story(command(session, action, json!({ "text": text })))
    }

    fn number(self, session: &mut Session, totals: bool, align: Option<Align>) -> Value {
        let position = match self {
            Self::Header => "top",
            Self::Footer => "bottom",
        };
        let format = if totals { "x of y" } else { "plain" };
        let mut args = json!({ "position": position, "format": format });
        if let Some(align) = align {
            args["align"] = json!(match align {
                Align::Left => "left",
                Align::Right => "right",
                Align::Center => "center",
                _ => panic!("unsupported test alignment"),
            });
        }
        command(session, "insert.pageNumber", args)
    }

    fn find(self, document: &Document) -> StoryRef {
        let section = &document.last_section;
        let part = match self {
            Self::Header => section.headers.default,
            Self::Footer => section.footers.default,
        };
        StoryRef::part(part.unwrap())
    }
}

fn field_count(document: &Document, part: StoryRef, verb: &str) -> usize {
    let mut count = 0;
    for path in document.para_paths(part) {
        let paragraph = document.para(part, &path).unwrap();
        for object in &paragraph.objects {
            let instruction = match object {
                InlineObject::Field { instr, .. } | InlineObject::FieldStart { instr, .. } => instr,
                _ => continue,
            };
            if instruction.split_ascii_whitespace().next().is_some_and(|opcode| opcode.eq_ignore_ascii_case(verb)) {
                count += 1;
            }
        }
    }
    count
}

fn assert_numbers(document: &Document, part: StoryRef, totals: bool) {
    assert_eq!(field_count(document, part, "PAGE"), 1);
    assert_eq!(field_count(document, part, "NUMPAGES"), usize::from(totals));
}

fn inline_field(instruction: &str) -> InlineObject {
    InlineObject::Field { instr: instruction.into(), result: "3".into(), code: false, form: String::new(), dirty: false, locked: false }
}

fn append_object(paragraph: &mut Paragraph, object: InlineObject) {
    paragraph.insert_object(paragraph.len(), object, &CharProps::default()).unwrap();
}

fn reload(document: &Document) -> Document {
    let bytes = docx::write(document).unwrap();
    docx::read(&bytes).unwrap()
}

fn update_first(session: &mut Session, part: StoryRef) -> &mut Paragraph {
    session.doc.para_mut(part, &Path::top(0)).unwrap()
}

fn labeled_table(text: &str) -> Arc<Block> {
    let mut table = Table::new(1, 2, 240.);
    let label = Paragraph::with_text(text, CharProps { bold: Some(true), ..Default::default() });
    table.rows[0].cells[0].blocks[0] = para_block(label);
    Arc::new(Block::Grid(table))
}

fn keep_undo_and_redo(session: &mut Session, before: Document, after: Document) {
    let selection = session.sel.clone();
    command(session, "edit.undo", json!({}));
    assert_eq!(session.doc, before);
    assert_eq!(session.sel, selection);
    command(session, "edit.redo", json!({}));
    assert_eq!(session.doc, after);
    assert_eq!(session.sel, selection);
}

#[test]
fn numbering_round_trips_margin_text_table_and_history() {
    for (margin, totals) in MARGINS.into_iter().flat_map(|margin| [(margin, false), (margin, true)]) {
        let mut view = session();
        let part = margin.create(&mut view, "Letterhead\nSecond row");
        update_first(&mut view, part).props.align = Some(Align::Right);
        view.doc.story_mut(part).unwrap().push(labeled_table("Table cell"));
        let prefix = view.doc.story(part).unwrap().clone();
        let before = view.doc.clone();
        let selection = view.sel.clone();
        let depth = view.undo_depth();

        margin.number(&mut view, totals, None);
        assert!(view.doc.story(part).unwrap().starts_with(&prefix));
        assert_eq!(view.sel, selection);
        assert_eq!(view.undo_depth(), depth + 1);
        assert_numbers(&view.doc, part, totals);
        let after = view.doc.clone();
        keep_undo_and_redo(&mut view, before, after);

        let mut saved = view.doc.clone();
        margin.number(&mut view, totals, None);
        assert_eq!(view.doc, saved);
        for _ in 0..2 {
            saved = reload(&saved);
            let margin_part = margin.find(&saved);
            assert_eq!(saved.plain_text(StoryRef::Body), "Main body");
            assert!(saved.plain_text(margin_part).starts_with("Letterhead\nSecond row\nTable cell"));
            assert_eq!(saved.para(margin_part, &Path::top(0)).unwrap().props.align, Some(Align::Right));
            let table = saved.story(margin_part).unwrap()[2].as_table().unwrap();
            assert_eq!(table.rows[0].cells[0].blocks[0].as_para().unwrap().props_at(0).bold, Some(true));
            assert_numbers(&saved, margin_part, totals);
        }
    }
}

#[test]
fn a_page_instruction_is_detected_at_any_supported_table_depth() {
    for depth in [1, 17] {
        let mut view = session();
        let part = Margin::Footer.create(&mut view, "Running footer");
        let mut leaf = Paragraph::with_text("folio ", CharProps::default());
        append_object(&mut leaf, inline_field(" page \\* MERGEFORMAT "));
        let tower = (0..depth).fold(para_block(leaf), |block, _| {
            let mut table = Table::new(1, 1, 260.);
            table.rows[0].cells[0].blocks[0] = block;
            Arc::new(Block::Grid(table))
        });
        view.doc.story_mut(part).unwrap().push(tower);
        let before = view.doc.clone();
        Margin::Footer.number(&mut view, true, None);
        assert_eq!(view.doc, before, "existing field changed at table depth {depth}");
    }
}

#[test]
fn only_an_existing_page_field_suppresses_numbering() {
    let mut view = session();
    let part = Margin::Header.create(&mut view, "");
    update_first(&mut view, part).props.align = Some(Align::Right);
    let formatted_empty = update_first(&mut view, part).clone();
    let mut reference = Paragraph::new();
    append_object(&mut reference, inline_field("PAGEREF marker"));
    view.doc.story_mut(part).unwrap().push(para_block(reference));
    Margin::Header.number(&mut view, false, None);
    assert_eq!(update_first(&mut view, part), &formatted_empty);
    assert_eq!(field_count(&view.doc, part, "PAGEREF"), 1);
    assert_numbers(&view.doc, part, false);

    let mut view = session();
    let part = Margin::Header.create(&mut view, "Printed ");
    let paragraph = update_first(&mut view, part);
    append_object(paragraph, InlineObject::FieldStart { form: String::new(), instr: "PAGE".into(), locked: true, dirty: true });
    paragraph.insert_text(paragraph.len(), "9", &CharProps::default()).unwrap();
    append_object(paragraph, InlineObject::FieldEnd);
    let imported = view.doc.clone();
    Margin::Header.number(&mut view, false, None);
    assert_eq!(view.doc, imported);
}

fn current_number(view: &mut Session) {
    command(view, "insert.pageNumber", json!({ "position": "current" }));
}

#[test]
fn blank_margins_need_one_line_and_inline_numbers_replace_the_selection() {
    for margin in MARGINS {
        let mut view = Session::new(Document::new());
        let part = story(margin.number(&mut view, false, None));
        assert_eq!(view.doc.story(part).unwrap().len(), 1);
    }

    let mut view = Session::new(Document::from_text("Left replace right"));
    command(&mut view, "select.text", json!({ "text": "replace" }));
    let before = view.doc.clone();
    current_number(&mut view);
    assert!(view.doc.parts.is_empty());
    assert_numbers(&view.doc, StoryRef::Body, false);
    let body = view.doc.plain_text(StoryRef::Body);
    assert!(body.starts_with("Left ") && body.ends_with(" right"));
    assert!(!body.contains("replace"));
    command(&mut view, "edit.undo", json!({}));
    assert_eq!(view.doc, before);
}

fn add_box(view: &mut Session) -> StoryRef {
    story(command(view, "insert.textBox", json!({ "text": "Folio " })))
}

fn anchor(view: &mut Session, parent: StoryRef, child: StoryRef) -> &mut InlineObject {
    let StoryRef(Some(id)) = child else { panic!("box story must be a part") };
    update_first(view, parent).objects.iter_mut().find(|object| object.text_box() == Some(id)).unwrap()
}

enum BoxPlacement {
    Direct,
    Nested,
    Grouped,
}

#[test]
fn a_margin_finds_numbers_in_anchored_and_grouped_box_stories_after_two_exports() {
    for margin in MARGINS {
        for placement in [BoxPlacement::Direct, BoxPlacement::Nested, BoxPlacement::Grouped] {
            let mut view = session();
            let margin_part = margin.create(&mut view, "Page furniture");
            let box_part = add_box(&mut view);
            if matches!(placement, BoxPlacement::Nested) {
                let child = view.doc.add_part(PartKind::TextBox, vec![para_block(Paragraph::new())]);
                let mut inner_anchor = anchor(&mut view, margin_part, box_part).clone();
                let InlineObject::Shape { story, .. } = &mut inner_anchor else { panic!("expected a shape") };
                *story = Some(child);
                append_object(update_first(&mut view, box_part), inner_anchor);
                view.sel = Selection::caret(view.doc.end_of(StoryRef::part(child)));
            }
            current_number(&mut view);
            if matches!(placement, BoxPlacement::Grouped) {
                let anchor = anchor(&mut view, margin_part, box_part);
                *anchor = InlineObject::Group {
                    children: vec![GroupChild { x: 0., y: 0., obj: anchor.clone(), link: None }],
                    w: 100.,
                    h: 50.,
                    ch_w: 100.,
                    ch_h: 50.,
                    float: Default::default(),
                    canvas: None,
                };
            }

            let saved_selection = view.sel.clone();
            let original = view.doc.clone();
            margin.number(&mut view, !matches!(placement, BoxPlacement::Grouped), None);
            assert_eq!(view.doc, original);
            assert_eq!(view.sel, saved_selection);
            assert_eq!(field_count(&view.doc, margin_part, "PAGE"), 0);
            let mut exported = original;
            for _ in 0..2 {
                exported = reload(&exported);
                for (verb, expected) in [("PAGE", 1), ("NUMPAGES", 0)] {
                    let count: usize = exported.parts.keys().map(|id| field_count(&exported, StoryRef::part(*id), verb)).sum();
                    assert_eq!(count, expected, "unexpected {verb} count in exported stories");
                }
            }
        }
    }
}

#[test]
fn a_foreign_page_field_and_a_cycle_cannot_block_footer_numbering() {
    let mut view = session();
    let body_box = add_box(&mut view);
    current_number(&mut view);
    let footer = Margin::Footer.create(&mut view, "Running footer");
    Margin::Footer.number(&mut view, false, None);
    assert_numbers(&view.doc, body_box, false);
    assert_numbers(&view.doc, footer, false);

    let mut view = session();
    let footer = Margin::Footer.create(&mut view, "Running footer");
    let box_part = add_box(&mut view);
    let self_anchor = anchor(&mut view, footer, box_part).clone();
    append_object(update_first(&mut view, box_part), self_anchor);
    Margin::Footer.number(&mut view, false, None);
    assert_numbers(&view.doc, footer, false);
}

fn assert_noop(view: &mut Session, margin: Margin, totals: bool) {
    view.dirty = false;
    let document = view.doc.clone();
    let depth = view.undo_depth();
    margin.number(view, totals, None);
    assert_eq!(view.doc, document);
    assert_eq!(view.undo_depth(), depth);
    assert!(!view.dirty);
}

#[test]
fn a_numbering_style_update_replaces_only_the_generated_paragraph() {
    for margin in MARGINS {
        let mut view = session();
        let part = margin.create(&mut view, "Running title");
        view.doc.story_mut(part).unwrap().push(labeled_table("Grid label"));
        let content = view.doc.story(part).unwrap().clone();
        let selection = view.sel.clone();
        for (totals, align) in [(false, Align::Left), (true, Align::Right), (false, Align::Center)] {
            let before = view.doc.clone();
            margin.number(&mut view, totals, Some(align));
            let blocks = view.doc.story(part).unwrap();
            assert_eq!(blocks.len(), content.len() + 1);
            assert!(blocks.starts_with(&content));
            assert_eq!(blocks.last().unwrap().as_para().unwrap().props.align, Some(align));
            assert_eq!(view.sel, selection);
            assert_numbers(&view.doc, part, totals);
            let after = view.doc.clone();
            keep_undo_and_redo(&mut view, before, after);
        }
        let reopened = reload(&view.doc);
        let part = margin.find(&reopened);
        assert!(reopened.plain_text(part).starts_with("Running title\nGrid label"));
        assert_numbers(&reopened, part, false);
    }
}

#[test]
fn repeated_numbering_keeps_a_clean_document_and_history() {
    for margin in MARGINS {
        for totals in [false, true] {
            let mut view = Session::new(Document::new());
            margin.number(&mut view, totals, None);
            assert_noop(&mut view, margin, totals);
        }
    }
}

#[test]
fn an_imported_margin_reuses_its_empty_paragraph_and_its_formatted_mark() {
    for margin in MARGINS {
        let mut view = session();
        let part = margin.create(&mut view, "");
        update_first(&mut view, part).mark = CharProps { bold: Some(true), italic: Some(true), ..Default::default() };

        let before = reload(&view.doc);
        let part = margin.find(&before);
        let mut view = Session::new(before.clone());
        let mark = update_first(&mut view, part).mark.clone();
        assert_eq!((mark.bold, mark.italic), (Some(true), Some(true)));
        let mut intermediate = before.clone();
        for totals in [false, true] {
            margin.number(&mut view, totals, totals.then_some(Align::Right));
            let blocks = view.doc.story(part).unwrap();
            assert_eq!(blocks.len(), 1);
            let paragraph = blocks[0].as_para().unwrap();
            assert_eq!(paragraph.mark, mark);
            if totals {
                assert_eq!(paragraph.props.align, Some(Align::Right));
            } else {
                intermediate = view.doc.clone();
            }
            assert_numbers(&view.doc, part, totals);
        }
        for expected in [intermediate, before] {
            command(&mut view, "edit.undo", json!({}));
            assert_eq!(view.doc, expected);
        }
    }
}

#[test]
fn preexisting_page_fields_with_user_properties_are_preserved() {
    for modification in 0..3 {
        let mut view = session();
        let margin = Margin::Footer;
        let part = story(margin.number(&mut view, false, None));
        let first = update_first(&mut view, part);
        match modification {
            0 => first.props.indent_left = Some(10.),
            1 => {
                let InlineObject::Field { locked, .. } = &mut first.objects[0] else { panic!("expected generated field") };
                *locked = true;
            }
            _ => {
                let mut paragraph = Paragraph::with_text("Editor field ", CharProps::default());
                append_object(&mut paragraph, inline_field("PAGE"));
                view.doc.story_mut(part).unwrap().push(para_block(paragraph));
            }
        }
        let before = view.doc.clone();
        margin.number(&mut view, true, None);
        assert_eq!(view.doc, before, "modified margin case {modification}");
    }
}

fn cached(document: &Document, part: StoryRef, instruction: &str) -> Option<String> {
    document.para(part, &Path::top(1)).unwrap().objects.iter().find_map(|object| {
        let InlineObject::Field { instr, result, .. } = object else { return None };
        (instr == instruction).then(|| result.clone())
    })
}

#[test]
fn gallery_actions_keep_reopened_field_results_and_the_paragraph_mark() {
    for margin in MARGINS {
        for totals in [false, true] {
            let mut view = session();
            let part = margin.create(&mut view, "Running title");
            margin.number(&mut view, totals, None);
            for object in &mut view.doc.para_mut(part, &Path::top(1)).unwrap().objects {
                if let InlineObject::Field { instr, result, .. } = object {
                    *result = if instr == "PAGE" { "6" } else { "14" }.into();
                }
            }
            let reopened = reload(&view.doc);
            let part = margin.find(&reopened);
            let mut view = Session::new(reopened);
            for (verb, result) in [("PAGE", Some("6")), ("NUMPAGES", totals.then_some("14"))] {
                assert_eq!(cached(&view.doc, part, verb).as_deref(), result);
            }
            assert_noop(&mut view, margin, totals);

            let text = view.doc.story(part).unwrap()[0].clone();
            let mark = view.doc.para(part, &Path::top(1)).unwrap().mark.clone();
            let selection = view.sel.clone();
            for (show_total, align) in [(true, Align::Right), (false, Align::Left)] {
                let previous = view.doc.clone();
                margin.number(&mut view, show_total, Some(align));
                let blocks = view.doc.story(part).unwrap();
                let changed = blocks[1].as_para().unwrap();
                assert_eq!(blocks[0], text);
                assert_eq!(changed.mark, mark);
                assert_eq!(changed.props.align, Some(align));
                assert_eq!(view.sel, selection);
                assert_numbers(&view.doc, part, show_total);
                assert_eq!(cached(&view.doc, part, "PAGE").as_deref(), Some("6"));
                if show_total && totals {
                    assert_eq!(cached(&view.doc, part, "NUMPAGES").as_deref(), Some("14"));
                }
                let changed = view.doc.clone();
                keep_undo_and_redo(&mut view, previous, changed);
            }
        }
    }
}

#[test]
fn built_in_and_custom_templates_replace_cleanly_in_margins() {
    let mut view = session();
    let part = Margin::Footer.create(&mut view, "Running footer");

    command(&mut view, "insert.pageNumber", json!({ "position": "bottom", "align": "center", "format": "dashed" }));
    let para = view.doc.story(part).unwrap()[1].as_para().unwrap();
    assert_eq!(para.text, "- \u{fffc} -");
    assert_eq!(para.props.align, Some(Align::Center));
    assert_numbers(&view.doc, part, false);

    command(&mut view, "insert.pageNumber", json!({ "position": "bottom", "align": "left", "format": "page" }));
    assert_eq!(view.doc.story(part).unwrap().len(), 2);
    let para = view.doc.story(part).unwrap()[1].as_para().unwrap();
    assert_eq!(para.text, "Page \u{fffc}");
    assert_eq!(para.props.align, Some(Align::Left));
    assert_numbers(&view.doc, part, false);

    command(&mut view, "insert.pageNumber", json!({ "position": "bottom", "align": "right", "format": "1 of n" }));
    assert_eq!(view.doc.story(part).unwrap().len(), 2);
    let para = view.doc.story(part).unwrap()[1].as_para().unwrap();
    assert_eq!(para.text, "\u{fffc} of \u{fffc}");
    assert_eq!(para.props_at(0).bold, None);
    assert_numbers(&view.doc, part, true);

    command(&mut view, "insert.pageNumber", json!({ "position": "bottom", "align": "right", "format": "x of y" }));
    assert_eq!(view.doc.story(part).unwrap().len(), 2);
    let para = view.doc.story(part).unwrap()[1].as_para().unwrap();
    assert_eq!(para.text, "Page \u{fffc} of \u{fffc}");
    assert_eq!(para.runs[1].props.bold, Some(true));
    assert_numbers(&view.doc, part, true);

    command(&mut view, "insert.pageNumber", json!({ "position": "bottom", "align": "left", "template": "Page {page} / {total}" }));
    assert_eq!(view.doc.story(part).unwrap().len(), 2);
    let para = view.doc.story(part).unwrap()[1].as_para().unwrap();
    assert_eq!(para.text, "Page \u{fffc} / \u{fffc}");
    assert_eq!(para.props.align, Some(Align::Left));
    assert_numbers(&view.doc, part, true);

    // Moving a custom template updates its alignment without duplicating.
    command(&mut view, "insert.pageNumber", json!({ "position": "bottom", "align": "right", "template": "Page {page} / {total}" }));
    assert_eq!(view.doc.story(part).unwrap().len(), 2);
    assert_eq!(view.doc.story(part).unwrap()[1].as_para().unwrap().props.align, Some(Align::Right));

    // Reject empty or overly long custom templates.
    assert!(view.run("insert.pageNumber", &json!({ "position": "bottom", "template": "   " })).is_err());
    assert!(view.run("insert.pageNumber", &json!({ "position": "bottom", "template": "x".repeat(201) })).is_err());
}

#[test]
fn inline_page_number_uses_selected_format_or_template() {
    let mut view = Session::new(Document::from_text("See "));
    view.sel = Selection::caret(view.doc.end_of(StoryRef::Body));
    let before = view.doc.clone();

    command(&mut view, "insert.pageNumber", json!({ "position": "current", "format": "dashed" }));
    let para = view.doc.para(StoryRef::Body, &Path::top(0)).unwrap();
    assert_eq!(para.text, "See - \u{fffc} -");
    assert_numbers(&view.doc, StoryRef::Body, false);

    command(&mut view, "edit.undo", json!({}));
    assert_eq!(view.doc, before);

    command(&mut view, "insert.pageNumber", json!({ "position": "current", "template": "Page {page} / {total}" }));
    let para = view.doc.para(StoryRef::Body, &Path::top(0)).unwrap();
    assert_eq!(para.text, "See Page \u{fffc} / \u{fffc}");
    assert_numbers(&view.doc, StoryRef::Body, true);
}

#[test]
fn remove_page_number_clears_only_number_paragraphs_and_prunes_empty_bands() {
    // 1. Standalone footer page number removes the footer slot completely.
    let mut view = session();
    command(&mut view, "insert.pageNumber", json!({ "position": "bottom", "align": "right", "format": "x of y" }));
    assert!(view.doc.last_section.footers.default.is_some());
    let before_remove = view.doc.clone();
    command(&mut view, "insert.removePageNumber", json!({ "page": 0 }));
    assert!(view.doc.last_section.footers.default.is_none());
    command(&mut view, "edit.undo", json!({}));
    assert_eq!(view.doc, before_remove);

    // 2. Mixed header keeps letterhead text while removing the page number paragraph.
    let mut view = session();
    let header = Margin::Header.create(&mut view, "Letterhead");
    command(&mut view, "insert.pageNumber", json!({ "position": "top", "align": "right", "template": "p. {page}" }));
    assert_eq!(view.doc.story(header).unwrap().len(), 2);
    command(&mut view, "insert.removePageNumber", json!({ "page": 0 }));
    assert_eq!(view.doc.last_section.headers.default, Some(header.0.unwrap()));
    assert_eq!(view.doc.story(header).unwrap().len(), 1);
    assert_eq!(view.doc.plain_text(header), "Letterhead");
    assert_eq!(field_count(&view.doc, header, "PAGE"), 0);
}

#[test]
fn moving_a_gallery_number_keeps_other_footer_content() {
    let mut view = session();
    let footer = Margin::Footer.create(&mut view, "Keep this footer");
    Margin::Footer.number(&mut view, true, Some(Align::Right));
    let header = story(command(&mut view, "insert.pageNumber", json!({"position": "top", "align": "center", "format": "page", "move": true})));
    assert_eq!(field_count(&view.doc, footer, "PAGE"), 0);
    assert_eq!(view.doc.story(footer).unwrap()[0].as_para().unwrap().text, "Keep this footer");
    assert_numbers(&view.doc, header, false);
}

#[test]
fn inspector_updates_a_standalone_imported_footer_number() {
    let mut view = session();
    let footer = Margin::Footer.create(&mut view, "");
    append_object(update_first(&mut view, footer), inline_field("PAGE"));
    command(&mut view, "insert.pageNumber", json!({"position": "bottom", "align": "right", "format": "x of y", "move": true}));
    assert_numbers(&view.doc, footer, true);
    assert_eq!(view.doc.story(footer).unwrap()[0].as_para().unwrap().props.align, Some(Align::Right));
}

#[test]
fn inspector_updates_and_moves_imported_labeled_page_numbers() {
    // 1. Imported "Page 1" using a complex OOXML field (FieldStart + cached result + FieldEnd).
    let mut view = session();
    let footer = Margin::Footer.create(&mut view, "Page ");
    let para = update_first(&mut view, footer);
    para.props.align = Some(Align::Center);
    append_object(para, InlineObject::FieldStart { form: String::new(), instr: " PAGE \\* MERGEFORMAT ".into(), locked: false, dirty: false });
    para.insert_text(para.len(), "1", &CharProps::default()).unwrap();
    append_object(para, InlineObject::FieldEnd);

    command(&mut view, "insert.pageNumber", json!({"position": "bottom", "align": "center", "format": "1 of n", "move": true}));
    assert_numbers(&view.doc, footer, true);
    assert_eq!(view.doc.story(footer).unwrap()[0].as_para().unwrap().text, "\u{fffc} of \u{fffc}");

    // Moving it to the header removes the old footer cleanly.
    let header = story(command(&mut view, "insert.pageNumber", json!({"position": "top", "align": "right", "format": "page", "move": true})));
    assert_numbers(&view.doc, header, false);
    assert!(view.doc.last_section.footers.default.is_none());

    // 2. A genuinely complex footer with non-page-number text on the same line is still protected.
    let mut view = session();
    let footer = Margin::Footer.create(&mut view, "Confidential — Page ");
    append_object(update_first(&mut view, footer), inline_field("PAGE"));
    let before = view.doc.clone();
    assert!(view.run("insert.pageNumber", &json!({"position": "bottom", "align": "center", "format": "1 of n", "move": true})).is_err());
    assert_eq!(view.doc, before);
}
