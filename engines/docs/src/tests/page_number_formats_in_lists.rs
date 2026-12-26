//! Generated references use the page labels from print pagination.

use serde_json::{Value, json};
use skaf_docs_model::para::InlineObject;
use skaf_docs_model::{CharProps, Document, Pos, StoryRef};

use crate::Session;

const COVER: &str = "Cover sheet";
const INTRO: &str = "Foreword";
const CHAPTER: &str = "First chapter";

fn issue(session: &mut Session, command: &str, args: Value) {
    session.run(command, &args).unwrap_or_else(|error| panic!("{command}: {error}"));
}

fn simple(session: &mut Session, command: &str) {
    issue(session, command, json!({}));
}

fn select(session: &mut Session, text: &str) {
    issue(session, "select.text", json!({"text":text}));
}

fn set_format(session: &mut Session, format: &str, start: u32) {
    issue(session, "layout.pageNumberFormat", json!({"format": format, "start": start}));
}

fn example(section: bool) -> Session {
    let mut doc = Session::new(Document::from_text(&[COVER, INTRO, CHAPTER].join("\n")));
    for (heading, break_kind) in [(INTRO, "page"), (CHAPTER, if section { "nextPage" } else { "page" })] {
        select(&mut doc, heading);
        issue(&mut doc, "styles.apply", json!({"style":"Heading 1"}));
        simple(&mut doc, "caret.home");
        issue(&mut doc, "layout.break", json!({"kind":break_kind}));
    }
    if section {
        select(&mut doc, CHAPTER);
        set_format(&mut doc, "decimal", 1);
        simple(&mut doc, "caret.docStart");
        set_format(&mut doc, "lowerRoman", 1);
    }
    doc
}

fn toc(session: &mut Session, hyperlinks: bool) {
    simple(session, "caret.docStart");
    issue(session, "references.toc", json!({"levels":1,"hyperlinks":hyperlinks,"rightAlign":false}));
}

fn toc_text(session: &Session) -> Vec<String> {
    session
        .doc
        .body
        .iter()
        .filter_map(|block| block.as_para())
        .filter(|para| para.props.style.as_deref() == Some("TOC1"))
        .map(|para| para.plain_text())
        .collect()
}

fn fields(session: &Session) -> Vec<(&str, &str)> {
    session
        .doc
        .body
        .iter()
        .filter_map(|block| block.as_para())
        .flat_map(|para| &para.objects)
        .filter_map(|object| {
            let InlineObject::Field { instr, result, .. } = object else { return None };
            (instr.split_whitespace().next() == Some("PAGEREF")).then_some((instr.as_str(), result.as_str()))
        })
        .collect()
}

fn pages(session: &Session) -> Vec<&str> {
    fields(session).into_iter().map(|(_, result)| result).collect()
}

fn cross_ref(session: &mut Session, heading: &str) {
    simple(session, "caret.docEnd");
    issue(session, "insert.crossReference", json!({"to":"heading","target":heading,"show":"page"}));
}

fn index(session: &mut Session) {
    simple(session, "caret.docEnd");
    issue(session, "references.index", json!({"columns":1,"rightAlign":false}));
}

fn mark(session: &mut Session, text: &str, entry: &str) {
    select(session, text);
    issue(session, "references.markEntry", json!({"entry": entry}));
}

fn last_line(session: &Session, label: &str) -> String {
    let all = session.doc.plain_text(StoryRef::Body);
    all.lines().rev().find(|line| line.starts_with(label)).unwrap_or_else(|| panic!("no {label:?} line in {all:?}")).to_owned()
}

fn index_pages(session: &Session, name: &str) -> String {
    last_line(session, name).strip_prefix(name).unwrap().trim_start_matches(|ch: char| ch.is_whitespace() || ch == ',' || ch == ':').to_owned()
}

#[test]
fn contents_labels_use_formats_and_restart_values_from_each_section() {
    for (first, latter, expected) in [(("lowerRoman", 1), ("decimal", 1), ["ii", "1"]), (("upperRoman", 4), ("lowerLetter", 3), ["V", "c"])] {
        let mut doc = example(true);
        simple(&mut doc, "caret.docStart");
        set_format(&mut doc, first.0, first.1);
        select(&mut doc, CHAPTER);
        set_format(&mut doc, latter.0, latter.1);
        toc(&mut doc, false);
        assert_eq!(toc_text(&doc), [format!("{INTRO} {}", expected[0]), format!("{CHAPTER} {}", expected[1])]);
        assert!(pages(&doc).is_empty());
    }
}

#[test]
fn linked_contents_stores_the_formatted_page_before_and_after_field_update() {
    let mut doc = example(true);
    toc(&mut doc, true);
    assert_eq!(pages(&doc), ["ii", "1"]);
    let first: Vec<_> = fields(&doc).into_iter().map(|(instruction, result)| (instruction.to_owned(), result.to_owned())).collect();
    assert_ne!(first[0].0, first[1].0);
    crate::cmd::references::update_fields_in(&mut doc, true).unwrap();
    let updated: Vec<_> = fields(&doc).into_iter().map(|(instruction, result)| (instruction.to_owned(), result.to_owned())).collect();
    assert_eq!(updated, first);
}

#[test]
fn index_and_cross_reference_use_the_same_printed_page_labels() {
    let mut doc = example(true);
    for (heading, label) in [(INTRO, "Matter entry"), (CHAPTER, "Chapter entry")] {
        mark(&mut doc, heading, label);
    }
    index(&mut doc);
    assert_eq!(index_pages(&doc, "Matter entry"), "ii");
    assert_eq!(index_pages(&doc, "Chapter entry"), "1");

    let mut reference = example(true);
    cross_ref(&mut reference, INTRO);
    assert_eq!(pages(&reference), ["ii"]);
}

#[test]
fn a_single_decimal_section_uses_plain_numbers_for_all_references() {
    let mut standalone = example(false);
    toc(&mut standalone, false);
    assert_eq!(toc_text(&standalone), [format!("{INTRO} 2"), format!("{CHAPTER} 3")]);

    let mut links = example(false);
    toc(&mut links, true);
    assert_eq!(pages(&links), ["2", "3"]);

    let mut reference = example(false);
    cross_ref(&mut reference, INTRO);
    assert_eq!(pages(&reference), ["2"]);

    let mut index_doc = example(false);
    for (heading, name, _) in [(INTRO, "Front matter", "2"), (CHAPTER, "Main matter", "3")] {
        mark(&mut index_doc, heading, name);
    }
    index(&mut index_doc);
    assert_eq!(index_pages(&index_doc, "Front matter"), "2");
    assert_eq!(index_pages(&index_doc, "Main matter"), "3");
}

#[test]
fn two_pages_with_the_same_printed_label_stay_distinct_in_the_index() {
    let mut doc = example(true);
    simple(&mut doc, "caret.docStart");
    set_format(&mut doc, "decimal", 1);
    for text in [COVER, CHAPTER] {
        mark(&mut doc, text, "Recurring subject");
    }
    index(&mut doc);
    assert_eq!(index_pages(&doc, "Recurring subject"), "1, 1");
}

fn locate(session: &Session, text: &str) -> Pos {
    session
        .doc
        .para_paths(StoryRef::Body)
        .into_iter()
        .find_map(|path| {
            let offset = session.doc.para(StoryRef::Body, &path)?.text.find(text)?;
            Some(Pos::new(StoryRef::Body, path, offset))
        })
        .unwrap_or_else(|| panic!("no paragraph contains {text:?}"))
}

fn add_boundary(session: &mut Session, at: &Pos, name: &str, start: bool) {
    let name = name.to_owned();
    let object = if start { InlineObject::BookmarkStart { name } } else { InlineObject::BookmarkEnd { name } };
    session.doc.insert_object(at, object, &CharProps::default()).unwrap();
}

#[test]
fn index_ranges_display_both_distinct_pages_or_one_start_page() {
    for (end, expected) in [(Some((CHAPTER, true)), "ii\u{2013}1"), (Some((INTRO, false)), "ii"), (None, "ii")] {
        let mut doc = example(true);
        let start = locate(&doc, INTRO);
        if let Some((text, paragraph_end)) = end {
            let mut pos = locate(&doc, text);
            pos.off = if paragraph_end { doc.doc.para_at(&pos).unwrap().len() } else { pos.off + text.len() };
            add_boundary(&mut doc, &pos, "EntrySpan", false);
        }
        add_boundary(&mut doc, &start, "EntrySpan", true);
        select(&mut doc, COVER);
        issue(&mut doc, "references.markEntry", json!({"entry":"Range topic","bookmark":"EntrySpan"}));
        index(&mut doc);
        assert_eq!(index_pages(&doc, "Range topic"), expected);
    }
}

#[test]
fn a_reference_reuses_the_bookmark_when_its_start_precedes_the_page_break() {
    let mut doc = example(true);
    let mut boundary = locate(&doc, INTRO);
    let name = "_Ref000000007";
    boundary.off = doc.doc.para_at(&boundary).unwrap().len();
    add_boundary(&mut doc, &boundary, name, false);
    boundary.off = 0;
    add_boundary(&mut doc, &boundary, name, true);
    cross_ref(&mut doc, INTRO);
    let bookmarks: Vec<_> = doc.doc.bookmarks().into_iter().filter(|bookmark| bookmark.0.starts_with("_Ref")).map(|bookmark| bookmark.0).collect();
    assert_eq!(bookmarks, [name]);
    let stored = fields(&doc);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].0.split_whitespace().nth(1), Some(name));
    assert_eq!(stored[0].1, "ii");
}

#[test]
fn generated_values_follow_print_pages_in_every_view_at_insert_and_update() {
    for view in ["view.printLayout", "view.webLayout", "view.draft", "view.outline", "view.readMode"] {
        let in_view = || {
            let mut doc = example(false);
            simple(&mut doc, view);
            doc
        };
        let mut contents = in_view();
        toc(&mut contents, false);
        assert_eq!(toc_text(&contents), [format!("{INTRO} 2"), format!("{CHAPTER} 3")], "{view}");
        let mut reference = in_view();
        cross_ref(&mut reference, CHAPTER);
        assert_eq!(pages(&reference), ["3"], "{view}");
        let mut entries = in_view();
        mark(&mut entries, CHAPTER, "Main entry");
        index(&mut entries);
        assert_eq!(index_pages(&entries, "Main entry"), "3", "{view}");

        let mut linked_toc = example(false);
        toc(&mut linked_toc, true);
        let mut linked_ref = example(false);
        cross_ref(&mut linked_ref, CHAPTER);
        for (run, expected) in [(&mut linked_toc, ["2", "3"].as_slice()), (&mut linked_ref, &["3"])] {
            simple(run, view);
            issue(run, "references.updateFields", json!({"all":true}));
            assert_eq!(pages(run), expected, "{view}");
        }

        let mut figures = in_view();
        select(&mut figures, CHAPTER);
        issue(&mut figures, "references.caption", json!({"label":"Figure","text":"The fountain"}));
        simple(&mut figures, "caret.docEnd");
        simple(&mut figures, "references.tableOfFigures");
        let item = last_line(&figures, "Figure 1");
        assert!(item.contains("The fountain") && item.ends_with('3'), "{view}: {item:?}");
    }
}
