use super::*;
use serde_json::Value;
use skaf_docs_model::{Block, Paragraph, PartKind};

fn apply(edit: &mut Session, name: &str, args: Value) -> Value {
    run(edit, name, args)
}
fn body(edit: &mut Session, content: &str) {
    apply(edit, "text.insert", json!({"text":content}));
}
fn section_break(edit: &mut Session) {
    apply(edit, "layout.break", json!({"kind":"nextPage"}));
}
fn size(edit: &Session) -> (f32, f32) {
    let section = &edit.doc.last_section;
    (section.page_w, section.page_h)
}
fn paper(edit: &mut Session, width: f32, height: f32) {
    apply(edit, "layout.size", json!({"width":width,"height":height}));
}

#[test]
fn page_setup_and_mirror_settings_are_independent() {
    let mut edit = s();
    apply(&mut edit, "layout.orientation", json!({"value":"landscape"}));
    assert!(edit.doc.last_section.landscape);
    apply(&mut edit, "layout.size", json!({"name":"A4"}));
    assert!((size(&edit).0 - 841.89).abs() < 0.1);
    apply(&mut edit, "layout.margins", json!({"preset":"narrow"}));
    assert_eq!(edit.doc.last_section.margin_left, 36.);
    body(&mut edit, "Green");
    section_break(&mut edit);
    body(&mut edit, "Blue");
    assert_eq!(edit.doc.sections().len(), 2);
    assert_eq!(edit.layout().pages.len(), 2);
    assert!(edit.run("layout.margins", &json!({"left":1000.})).is_err());
    for (args, mirror) in [
        (json!({"preset":"mirrored"}), true),
        (json!({"left":83.}), true),
        (json!({"left":83.,"mirror":false}), false),
        (json!({"mirror":true}), true),
    ] {
        apply(&mut edit, "layout.margins", args);
        assert_eq!(edit.doc.settings.mirror_margins, mirror);
    }
    assert_eq!(edit.doc.last_section.margin_left, 83.);
}

#[test]
fn manual_sizes_clamp_to_letterpress_bounds_and_refuse_no_room_for_text() {
    let mut edit = s();
    paper(&mut edit, 310., 510.);
    assert_eq!(size(&edit), (310., 510.));
    apply(&mut edit, "layout.margins", json!({"top":0.,"bottom":0.,"left":0.,"right":0.}));
    paper(&mut edit, 42., 4500.);
    assert_eq!(size(&edit), (42., 1584.));
    for junk in [
        json!({"width":1e300,"height":420.}),
        json!({"width":"NaN","height":420.}),
        json!({"width":null}),
        json!({}),
        json!({"width":-54.,"height":420.}),
        json!({"width":2.,"height":420.}),
    ] {
        assert!(edit.run("layout.size", &junk).is_err(), "{junk}");
        assert_eq!(size(&edit), (42., 1584.));
    }
    apply(&mut edit, "layout.orientation", json!({"value":"landscape"}));
    paper(&mut edit, 310., 510.);
    assert_eq!(size(&edit), (510., 310.));
    assert!(edit.doc.last_section.landscape);

    let mut edit = s();
    apply(&mut edit, "layout.margins", json!({"preset":"normal"}));
    let initial = edit.doc.last_section.clone();
    for (width, height) in [(120., 510.), (510., 120.), (179., 510.)] {
        let error = edit.run("layout.size", &json!({"width":width,"height":height})).unwrap_err().to_string();
        assert!(error.contains("margins don't fit"));
        assert_eq!(edit.doc.last_section, initial);
    }
    for args in [json!({"top":1900,"bottom":-1800}), json!({"left":1500,"right":-1500}), json!({"left":630,"right":0,"gutter":-630})] {
        let error = edit.run("layout.margins", &args).unwrap_err().to_string();
        assert!(error.contains("margins leave no room for text"));
        assert_eq!(edit.doc.last_section, initial);
    }
    paper(&mut edit, 180., 180.);
    assert_eq!(size(&edit), (180., 180.));
}

fn add_story(edit: &mut Session, kind: PartKind, content: &str) -> u32 {
    edit.doc.add_part(kind, vec![Arc::new(Block::Text(Paragraph::with_text(content, Default::default())))])
}
fn focus(edit: &mut Session, part: u32, page: Option<usize>) {
    edit.sel = crate::Selection::caret(edit.doc.start_of(StoryRef::part(part)));
    if let Some(index) = page {
        edit.page_hint = index;
    }
}
fn two_sections() -> Session {
    let mut edit = s();
    body(&mut edit, "First pane");
    section_break(&mut edit);
    body(&mut edit, "Second pane");
    assert_eq!(edit.doc.sections().len(), 2);
    edit
}

#[test]
fn sizing_from_a_header_changes_its_section_only() {
    let mut edit = two_sections();
    let head = add_story(&mut edit, PartKind::Header, "Banner");
    edit.doc.last_section.headers.default = Some(head);
    focus(&mut edit, head, None);
    assert_eq!(crate::cmd::page::sect(&edit).page_w, edit.doc.last_section.page_w);
    apply(&mut edit, "layout.size", json!({"name":"A4"}));
    let (w, h) = size(&edit);
    assert!((w - 595.28).abs() < 0.1 && (h - 841.89).abs() < 0.1);
    let first = edit.doc.sections()[0].1;
    assert_eq!((first.page_w, first.page_h), (612., 792.));
}

#[test]
fn linked_running_stories_resolve_commands_using_the_section_of_the_current_page() {
    let mut edit = two_sections();
    let first = add_story(&mut edit, PartKind::Header, "Lead");
    let final_header = add_story(&mut edit, PartKind::Header, "Back");
    let initial_footer = add_story(&mut edit, PartKind::Footer, "Initial foot");
    edit.doc.section_mut(0).headers.default = Some(first);
    edit.doc.section_mut(0).footers.default = Some(initial_footer);
    edit.doc.last_section.headers.default = Some(final_header);
    let saved = edit.doc.sections()[0].1.clone();
    for (cmd, args) in [("hf.position", json!({"header":51})), ("design.pageBorders", json!({"kind":"box"}))] {
        focus(&mut edit, final_header, None);
        apply(&mut edit, cmd, args);
    }
    assert_eq!(edit.doc.last_section.header, 51.);
    assert!(edit.doc.last_section.page_borders.is_some());
    focus(&mut edit, final_header, None);
    assert_eq!(apply(&mut edit, "insert.editFooter", json!({}))["story"], initial_footer);
    assert!(edit.doc.last_section.footers.default.is_none());
    focus(&mut edit, final_header, None);
    apply(&mut edit, "insert.footer", json!({"text":"Final foot"}));
    let final_footer = edit.doc.last_section.footers.default.unwrap();
    assert_eq!(edit.doc.plain_text(StoryRef::part(final_footer)), "Final foot");
    focus(&mut edit, final_header, None);
    assert_eq!(apply(&mut edit, "insert.editFooter", json!({}))["story"], final_footer);
    focus(&mut edit, final_header, None);
    apply(&mut edit, "layout.linkToPrevious", json!({}));
    assert!(edit.doc.last_section.headers.default.is_none());
    assert_eq!(*edit.doc.sections()[0].1, saved);
    assert_eq!(edit.doc.plain_text(StoryRef::part(first)), "Lead");
    let layout = edit.layout();
    let second = layout.pages.iter().position(|p| p.section == 1).unwrap();
    assert_eq!(layout.pages[second].header_story, Some(first));
    for (page, footer, height) in [(second, final_footer, 43.), (0, initial_footer, 34.)] {
        focus(&mut edit, first, Some(page));
        assert_eq!(apply(&mut edit, "insert.editFooter", json!({}))["story"], footer);
        focus(&mut edit, first, Some(page));
        apply(&mut edit, "hf.position", json!({"header":height}));
        if page == second {
            assert_eq!(*edit.doc.sections()[0].1, saved);
        } else {
            assert_eq!(edit.doc.sections()[0].1.header, 34.);
        }
        assert_eq!(edit.doc.last_section.header, 43.);
    }
}

#[test]
fn minimum_width_page_can_lay_out_and_export_multiple_columns_and_a_table() {
    let mut edit = s();
    body(&mut edit, "This text wraps on a very narrow printable sheet.");
    apply(&mut edit, "insert.table", json!({"rows":2,"cols":3}));
    body(&mut edit, "Narrow cell");
    apply(&mut edit, "layout.columns", json!({"count":2}));
    let mut state = edit.doc.last_section.clone();
    (state.page_w, state.page_h) = (7.2, 41.);
    (state.margin_top, state.margin_bottom, state.margin_left, state.margin_right, state.gutter) = (0., 0., 0., 0., 0.);
    apply(&mut edit, "layout.pageSetup", json!({"section":state}));
    assert_eq!(size(&edit), (7.2, 41.));
    assert!(!edit.layout().pages.is_empty());
    assert!(crate::io::save_bytes("minimal.pdf", &edit.doc).unwrap().starts_with(b"%PDF"));
}
