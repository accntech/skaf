use super::*;

fn two_pages() -> Session {
    let mut s = state("First");
    call(&mut s, "caret.docEnd");
    call(&mut s, "insert.pageBreak");
    type_text(&mut s, "Second");
    assert_eq!(s.layout().pages.len(), 2);
    s
}

fn enter(s: &mut Session, footer: bool, page: Option<usize>) -> u32 {
    let id = if footer { "insert.editFooter" } else { "insert.editHeader" };
    let params = page.map_or_else(|| json!({}), |index| json!({"page":index}));
    let story = invoke(s, id, params)["story"].as_u64().unwrap();
    let story = u32::try_from(story).unwrap();
    assert_eq!(s.sel.drag.end.story, StoryRef::part(story));
    story
}

fn close(s: &mut Session) {
    call(s, "insert.closeHeader");
    assert!(!s.in_header_footer());
}

fn write_at(s: &mut Session, footer: bool, page: usize, text: &str) -> u32 {
    let story = enter(s, footer, Some(page));
    type_text(s, text);
    close(s);
    story
}

fn many(s: &Session) -> usize {
    s.doc.parts.values().filter(|part| matches!(part.kind, PartKind::Header | PartKind::Footer)).count()
}

fn by_page(s: &mut Session) -> Vec<(Option<u32>, Option<u32>)> {
    s.layout().pages.iter().map(|page| (page.header_story, page.footer_story)).collect()
}

fn saved(s: &Session) -> Document {
    skaf_docs_docx::read(&skaf_docs_docx::write(&s.doc).unwrap()).unwrap()
}

fn next_section(s: &mut Session) {
    invoke(s, "layout.break", json!({"kind":"nextPage"}));
    type_text(s, "Third section");
}

fn variant(s: &mut Session, setting: &str) {
    invoke(s, setting, json!({"value":true}));
}

#[test]
fn oversized_preset_content_leaves_selection_and_parts_intact() {
    let mut s = state("Body");
    let snapshot = s.doc.clone();
    let cursor = s.sel.clone();
    for id in ["insert.header", "insert.footer"] {
        let error = s.run(id, &json!({"text":"\n".repeat(4096)})).unwrap_err();
        assert!(matches!(error,CmdError::Params(ref message) if message.contains("size limit")));
        assert_eq!(s.doc, snapshot);
        assert_eq!(s.sel, cursor);
    }
}

#[test]
fn close_returns_to_body_caret_or_range_regardless_of_invocation_page() {
    let mut s = two_pages();
    pick(&mut s, "Second");
    let range = s.sel.clone();
    enter(&mut s, false, None);
    type_text(&mut s, "Header with content");
    close(&mut s);
    assert_eq!(s.sel, range);
    enter(&mut s, true, Some(1));
    close(&mut s);
    assert_eq!(s.sel, range);
    assert_eq!(s.doc.last_section.footers, Default::default());

    let mut s = state("First paragraph.\nSelection remains here.");
    let cursor = Selection::caret(Pos::body(1, 6));
    for index in [None, Some(0)] {
        s.sel = cursor.clone();
        enter(&mut s, true, index);
        close(&mut s);
        assert_eq!(s.sel, cursor);
    }
}

#[test]
fn entering_creates_correct_slot_and_empty_slots_are_pruned_when_closing() {
    let mut s = two_pages();
    let id = enter(&mut s, false, Some(1));
    assert_eq!(s.doc.last_section.headers.default, Some(id));
    close(&mut s);
    assert!(!s.doc.parts.contains_key(&id));
    assert_eq!(s.doc.last_section.headers, Default::default());
    assert!(saved(&s).parts.values().all(|part| !matches!(part.kind, PartKind::Header | PartKind::Footer)));

    let foot = write_at(&mut s, true, 0, "Page footer");
    assert_eq!(s.doc.last_section.footers.default, Some(foot));
    assert_eq!(by_page(&mut s)[1].1, Some(foot));

    variant(&mut s, "layout.differentFirstPage");
    let first = write_at(&mut s, false, 0, "First heading");
    assert_eq!(s.doc.last_section.headers.first, Some(first));
    assert_eq!(s.doc.last_section.headers.default, None);
    variant(&mut s, "layout.differentOddEven");
    let even = write_at(&mut s, false, 1, "Even heading");
    assert_eq!(s.doc.last_section.headers.even, Some(even));
    assert_eq!(enter(&mut s, false, Some(0)), first);
    for invalid in [99, u64::MAX] {
        assert!(s.run("insert.editHeader", &json!({"page":invalid})).is_err());
    }
}

#[test]
fn a_header_preset_on_page_one_targets_the_first_page_slot() {
    let mut s = two_pages();
    let normal = write_at(&mut s, false, 1, "Shared heading");
    variant(&mut s, "layout.differentFirstPage");
    assert_eq!(by_page(&mut s)[0].0, None);
    call(&mut s, "caret.docStart");
    let first = invoke(&mut s, "insert.header", json!({"preset":"title"}))["story"].as_u64().unwrap() as u32;
    assert_ne!(normal, first);
    assert_eq!(s.doc.last_section.headers.first, Some(first));
    assert_eq!(by_page(&mut s), [(Some(first), None), (Some(normal), None)]);
    close(&mut s);
    call(&mut s, "caret.docStart");
    let foot = enter(&mut s, true, None);
    assert_eq!((s.doc.last_section.footers.first, s.doc.last_section.footers.default), (Some(foot), None));
}

#[test]
fn removing_content_on_page_one_preserves_later_defaults() {
    for footer in [true, false] {
        let mut s = two_pages();
        variant(&mut s, "layout.differentFirstPage");
        for (is_footer, page, name) in [(false, 0, "Intro"), (true, 0, "Cover foot"), (false, 1, "Body"), (true, 1, "Body foot")] {
            write_at(&mut s, is_footer, page, name);
        }
        let initial = by_page(&mut s);
        assert!(initial.iter().all(|pair| pair.0.is_some() && pair.1.is_some()));
        assert_ne!(initial[0], initial[1]);
        enter(&mut s, footer, Some(0));
        call(&mut s, if footer { "insert.removeFooter" } else { "insert.removeHeader" });
        assert_eq!(s.sel.drag.end.story, StoryRef::Body);
        let surviving = if footer { (initial[0].0, None) } else { (None, initial[0].1) };
        assert_eq!(by_page(&mut s), [surviving, initial[1]]);
        call(&mut s, "edit.undo");
        assert_eq!(by_page(&mut s), initial);
    }
}

#[test]
fn protection_prevents_removal_and_preserves_active_and_return_selection() {
    let mut s = two_pages();
    variant(&mut s, "layout.differentFirstPage");
    write_at(&mut s, false, 0, "Cover title");
    write_at(&mut s, true, 0, "Cover page number");
    pick(&mut s, "Second");
    invoke(&mut s, "review.restrict", json!({"exception":"add"}));
    invoke(&mut s, "review.restrict", json!({"mode":"readOnly"}));
    assert_eq!(s.selected_text(), "Second");
    let before = s.doc.clone();
    let selected = s.sel.clone();
    for footer in [true, false] {
        enter(&mut s, footer, Some(0));
        let active = s.sel.clone();
        let command = if footer { "insert.removeFooter" } else { "insert.removeHeader" };
        let error = s.run(command, &json!({})).unwrap_err();
        assert!(error.to_string().contains("only the editable regions"));
        assert_eq!(s.doc, before);
        assert_eq!(s.sel, active);
        close(&mut s);
        assert_eq!(s.sel, selected);
    }
}

#[test]
fn removal_from_a_linked_first_page_creates_an_explicit_blank_override() {
    let mut s = two_pages();
    variant(&mut s, "layout.differentFirstPage");
    let source = write_at(&mut s, false, 0, "Earlier cover");
    next_section(&mut s);
    variant(&mut s, "layout.differentFirstPage");
    s.doc.last_section.headers.first = None;
    s.touch();
    let later = s.layout().pages.iter().position(|page| page.section == 1).unwrap();
    assert_eq!(by_page(&mut s)[later].0, Some(source));
    enter(&mut s, false, Some(later));
    call(&mut s, "insert.removeHeader");
    let blank = s.doc.last_section.headers.first.unwrap();
    assert_ne!(blank, source);
    let pages = by_page(&mut s);
    assert_eq!((pages[0].0, pages[later].0), (Some(source), Some(blank)));
    assert!(s.doc.plain_text(StoryRef::part(blank)).is_empty());

    let mut opened = Session::new(saved(&s));
    let pages = by_page(&mut opened);
    let earlier = pages[0].0.unwrap();
    let later = pages[later].0.unwrap();
    assert_eq!(opened.doc.plain_text(StoryRef::part(earlier)), "Earlier cover");
    assert!(opened.doc.plain_text(StoryRef::part(later)).is_empty());
}

#[test]
fn creating_a_story_requires_edit_permission_and_has_a_history_entry() {
    let mut s = two_pages();
    s.doc.settings.protection = Some("readOnly".into());
    for id in ["insert.editHeader", "insert.editFooter"] {
        assert!(s.run(id, &json!({"page":0})).is_err());
    }
    assert_eq!(many(&s), 0);
    s.doc.settings.protection = None;
    let opened = enter(&mut s, false, Some(1));
    assert!(s.doc.parts.contains_key(&opened));
    call(&mut s, "edit.undo");
    assert_eq!(many(&s), 0);
    assert_eq!(s.doc.last_section.headers, Default::default());
    let existing = write_at(&mut s, false, 0, "Visible");
    let depth = s.undo_depth();
    s.doc.settings.protection = Some("readOnly".into());
    assert_eq!(enter(&mut s, false, Some(1)), existing);
    assert_eq!(s.undo_depth(), depth);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn saving_while_editing_an_empty_header_excludes_it_from_the_file() {
    let folder = tempfile::tempdir().unwrap();
    let destination = folder.path().join("empty-header.docx");
    let mut s = two_pages();
    enter(&mut s, false, Some(0));
    invoke(&mut s, "file.save", json!({"path":destination}));
    let contents = skaf_docs_docx::read(&std::fs::read(&destination).unwrap()).unwrap();
    assert!(contents.parts.values().all(|part| part.kind != PartKind::Header));
    assert_eq!(many(&s), 1);
    close(&mut s);
    assert_eq!(many(&s), 0);
    call(&mut s, "edit.undo");
    assert_eq!(many(&s), 1);
    close(&mut s);
    assert_eq!(many(&s), 0);
}

#[test]
fn new_header_in_a_linked_section_can_be_created_from_either_page_or_caret() {
    for explicit in [true, false] {
        let mut s = two_pages();
        next_section(&mut s);
        let n = s.layout().pages.len();
        assert!(n >= 3);
        assert_eq!(s.layout().pages[n - 1].section, 1);
        let header = enter(&mut s, false, explicit.then_some(n - 1));
        type_text(&mut s, "Shared section heading");
        close(&mut s);
        let sections = s.doc.sections();
        assert_eq!(sections[0].1.headers.default, Some(header));
        assert_eq!(sections[1].1.headers.default, None);
        assert!(by_page(&mut s).iter().all(|page| page.0 == Some(header)));
        variant(&mut s, "layout.differentOddEven");
        assert_eq!(by_page(&mut s)[1].0, Some(header));
        assert_eq!(enter(&mut s, false, Some(1)), header);
        assert_eq!(s.doc.sections()[0].1.headers.even, None);
    }
}

#[test]
fn moving_between_story_pages_does_not_replace_the_initial_caret() {
    let mut s = state("Opening\nMain");
    pick(&mut s, "Opening");
    call(&mut s, "caret.end");
    invoke(&mut s, "layout.break", json!({"kind":"nextPage"}));
    write_at(&mut s, true, 0, "Earlier footer");
    let origin = Selection::caret(Pos::body(0, 2));
    s.sel = origin.clone();
    enter(&mut s, true, Some(0));
    enter(&mut s, true, Some(1));
    close(&mut s);
    assert_eq!(s.sel, origin);
}

#[test]
fn page_removal_isolates_linked_sections_and_recalculates_borders() {
    use skaf_docs_layout::Placed;
    use skaf_docs_model::props::{Border, Borders};

    let edges = |s: &mut Session, index: usize| {
        let layout = s.layout();
        let page = &layout.pages[index];
        let mut horizontal = page.items.iter().filter_map(|item| match item {
            Placed::Rule { y0, y1, .. } if y0 == y1 => Some(*y0),
            _ => None,
        });
        [horizontal.next().unwrap(), horizontal.next().unwrap()]
    };
    for footer in [true, false] {
        for from_page in [true, false] {
            let mut s = state("One");
            write_at(&mut s, false, 0, "Title");
            write_at(&mut s, true, 0, "End");
            next_section(&mut s);
            next_section(&mut s);
            let ends: Vec<_> = s.doc.sections().iter().map(|(end, _)| *end).collect();
            let section = s.doc.section_mut(ends[1]);
            section.page_borders = Some(Borders::box_(Border::single(1.).with_spacing(8.)));
            section.page_border_settings.from_page = from_page;
            s.touch();
            let before = by_page(&mut s);
            assert_eq!(before.len(), 3);
            let old_edges = edges(&mut s, 1);
            enter(&mut s, footer, Some(1));
            invoke(&mut s, if footer { "insert.removeFooter" } else { "insert.removeHeader" }, json!({"page":1}));
            assert_eq!(s.story(), StoryRef::Body);
            let after = by_page(&mut s);
            assert_eq!([after[0], after[2]], [before[0], before[2]]);
            let (header, foot) = after[1];
            assert_eq!(s.doc.plain_text(StoryRef::part(header.unwrap())), if footer { "Title" } else { "" });
            assert_eq!(s.doc.plain_text(StoryRef::part(foot.unwrap())), if footer { "" } else { "End" });
            let changed = usize::from(footer);
            let new_edges = edges(&mut s, 1);
            assert_eq!(new_edges[1 - changed], old_edges[1 - changed]);
            if from_page {
                assert_eq!(old_edges, new_edges);
            } else {
                let body = s.layout().pages[1].body;
                assert_eq!(new_edges[changed], if footer { body.bottom() + 8. } else { body.y - 8. });
                assert_ne!(new_edges[changed], old_edges[changed]);
            }
            let mut reopened = Session::new(saved(&s));
            assert_eq!(edges(&mut reopened, 1), new_edges);
            call(&mut s, "edit.undo");
            assert_eq!(by_page(&mut s), before);
            assert_eq!(edges(&mut s, 1), old_edges);
            call(&mut s, "edit.redo");
            assert_eq!(edges(&mut s, 1), new_edges);
        }
    }
}

#[test]
fn removing_a_page_variant_never_clears_another_or_falls_back_to_document_removal() {
    for page in [0, 1] {
        let mut s = two_pages();
        let shared = write_at(&mut s, false, 0, "Shared");
        variant(&mut s, "layout.differentOddEven");
        assert_eq!(by_page(&mut s), [(Some(shared), None); 2]);
        for invalid in [json!(-1), json!(0.5), json!(99), json!("bad")] {
            assert!(s.run("insert.removeHeader", &json!({"page":invalid})).is_err());
        }
        invoke(&mut s, "insert.removeHeader", json!({"page":page}));
        let parts = by_page(&mut s);
        assert_eq!(parts[1 - page].0, Some(shared));
        assert!(parts[page].0.is_none_or(|id| s.doc.plain_text(StoryRef::part(id)).is_empty()));
    }
}
