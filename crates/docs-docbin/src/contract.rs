use super::{DocbinError, from_shared_model, is_encrypted, read, read_with_password};
use skaf_docs_model::para::InlineObject as Output;
use skaf_docs_reader_model::{
    self as input,
    para::{GroupChild, InlineObject, Paragraph},
};
use std::sync::Arc;

fn page_group() -> InlineObject {
    let page = InlineObject::Field { dirty: false, locked: true, result: "7".into(), instr: "PAGE".into(), form: String::new(), code: false };
    let marker = GroupChild { x: 4., y: 6., obj: page, link: None };
    InlineObject::Group { children: vec![marker], canvas: None, w: 32., ch_w: 64., h: 24., ch_h: 48., float: Default::default() }
}

#[test]
fn objects_stories_and_shared_bytes_survive_conversion() {
    let mut raw = input::Document::new();
    let mut paragraph = Paragraph::with_text(&"文abc".repeat(1 << 20), Default::default());
    paragraph.objects.push(page_group());
    let mut grid = input::table::Table::default();
    let mut row = input::table::Row::default();
    row.cells.push(input::table::Cell::with_text("A1"));
    grid.rows.push(row);
    raw.body = vec![input::para_block(paragraph), Arc::new(input::Block::Grid(grid))];
    let mut box_part = input::Part::for_kind(input::PartKind::TextBox);
    box_part.blocks = vec![input::para_block(Paragraph::with_text("Sidebar", Default::default()))];
    raw.parts.insert(12, box_part);
    raw.settings.compat_mode = Some(11);
    let asset = Arc::new(vec![19; 1024 * 1024]);
    raw.media.insert("picture.png".into(), Arc::clone(&asset));
    let doc = from_shared_model(raw).unwrap();
    assert!(Arc::ptr_eq(&asset, &doc.media["picture.png"]));
    assert_eq!(Arc::strong_count(&asset), 2);
    assert!(doc.fit_state.is_none());
    assert_eq!(doc.settings.compat_mode, Some(11));
    assert_eq!(doc.body.len(), 2);
    let paragraph = doc.body[0].as_para().unwrap();
    assert_eq!(paragraph.text.len(), 6 << 20);
    assert!(paragraph.text.as_bytes().chunks(6).all(|chunk| chunk == "文abc".as_bytes()));
    let [Output::Group { children, ch_w, ch_h, .. }] = paragraph.objects.as_slice() else { panic!("group missing") };
    assert_eq!((*ch_w, *ch_h), (64., 48.));
    assert_eq!(children.len(), 1);
    let member = &children[0];
    assert_eq!((member.x, member.y), (4., 6.));
    let Output::Field { instr, result, locked, .. } = &member.obj else { panic!("field missing") };
    assert!(*locked);
    assert_eq!((instr.as_str(), result.as_str()), ("PAGE", "7"));
    let cell = &doc.body[1].as_table().unwrap().rows[0].cells[0];
    assert_eq!(cell.blocks[0].as_para().unwrap().text, "A1");
    assert_eq!(doc.parts[&12].blocks[0].as_para().unwrap().text, "Sidebar");
    drop(doc);
    assert_eq!(Arc::strong_count(&asset), 1);
}

#[test]
fn cyclic_sector_lists_stop_before_reading_a_password() {
    let sample = skaf_docs_model::cfb_guard::repeating_difat_sample();
    assert!(!is_encrypted(&sample));
    for attempt in [read(&sample), read_with_password(&sample, None), read_with_password(&sample, Some("irrelevant"))] {
        assert!(matches!(attempt, Err(DocbinError::Limit(_))));
    }
}
