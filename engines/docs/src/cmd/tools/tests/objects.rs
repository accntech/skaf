use super::*;
use skaf_docs_model::{
    PartKind,
    para::{GroupChild, OBJ},
    props::{Align, Rgb},
    table::{MAX_TABLE_DEPTH, Table},
};

const LABEL: &str = "Site plan";
const SHADE: Rgb = Rgb(218, 239, 206);
const ORIGINAL: Rgb = Rgb(35, 137, 192);
const UPDATE: Rgb = Rgb(212, 97, 24);

fn bitmap(Rgb(r, g, b): Rgb) -> Vec<u8> {
    let rgba = image::RgbaImage::from_pixel(16, 12, image::Rgba([r, g, b, 255]));
    skaf_docs_geom::picture::encode_format(&rgba.into(), image::ImageFormat::Png).unwrap()
}

fn drawing(key: String) -> InlineObject {
    InlineObject::Image {
        media: key,
        w: 110.0,
        h: 73.0,
        alt: "Office drawing".into(),
        float: Default::default(),
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
    }
}

fn para(text: &str, media: Option<String>) -> Paragraph {
    let mut p = Paragraph::with_text(text, Default::default());
    if let Some(media) = media {
        p.insert_object(text.len(), drawing(media), &CharProps::default()).unwrap();
    }
    p
}

fn front(doc: &Document) -> &Paragraph {
    doc.body[0].as_para().unwrap()
}

fn round_trip(doc: &Document) -> Document {
    skaf_docs_docx::read(&skaf_docs_docx::write(doc).unwrap()).unwrap()
}

fn compare(base: &Document, next: &Document, show: &str, formatting: bool, ext: &str) -> (Session, Value) {
    let sandbox = tempfile::tempdir().unwrap();
    let revised = sandbox.path().join(format!("revision.{ext}"));
    crate::io::save_path(&revised, next).unwrap();
    let mut view = Session::new(base.clone());
    let options = json!({"path": revised.to_string_lossy(), "showIn": show, "formatting": formatting});
    let response = view.run("review.compare", &options).unwrap();
    (view, response)
}

fn resolve(doc: &Document, accept: bool) -> Document {
    let mut session = Session::new(doc.clone());
    session.run(if accept { "review.acceptAll" } else { "review.rejectAll" }, &json!({})).unwrap();
    session.doc
}

fn deferred(report: &Value) -> bool {
    report["notHonoured"].as_array().unwrap().contains(&json!("tables"))
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Mark {
    Removed,
    Added,
    Plain,
}

fn mark(props: &CharProps) -> Mark {
    match (props.del.is_some(), props.ins.is_some()) {
        (true, false) => Mark::Removed,
        (false, true) => Mark::Added,
        (false, false) => Mark::Plain,
        (true, true) => panic!("one anchor cannot be both inserted and deleted"),
    }
}

fn images<'a>(doc: &'a Document, p: &Paragraph) -> Vec<(Mark, &'a [u8])> {
    let mut keys = std::collections::BTreeSet::new();
    p.objects_with_offsets()
        .map(|(off, object)| {
            let InlineObject::Image { media, .. } = object else { panic!("expected image at {off}") };
            assert!(keys.insert(media), "different versions should use distinct media keys");
            (mark(p.props_of_char(off)), doc.media[media].as_slice())
        })
        .collect()
}

fn editable_photo(doc: &Document, p: &Paragraph, text: &str, first: &[u8], second: Option<&[u8]>) {
    assert_eq!(p.plain_text(), text);
    assert_eq!(mark(p.props_of_char(0)), Mark::Plain, "the paragraph's existing text is unchanged");
    let actual = images(doc, p);
    if let Some(revised) = second {
        assert_eq!(actual, [(Mark::Removed, first), (Mark::Added, revised)]);
    } else {
        assert_eq!(actual, [(Mark::Plain, first)]);
    }
}

fn photo_doc(color: Rgb, formatted: bool) -> Document {
    let mut doc = Document::new();
    let key = doc.add_media(bitmap(color), "png");
    let mut p = Paragraph::with_text(LABEL, CharProps { bold: formatted.then_some(true), ..Default::default() });
    p.props.align = formatted.then_some(Align::Center);
    p.mark.italic = formatted.then_some(true);
    p.insert_object(LABEL.len(), drawing(key), &CharProps::default()).unwrap();
    doc.body = vec![para_block(p)];
    doc
}

#[test]
fn photo_replacement_at_the_same_size_delivers_two_distinct_editable_images() {
    let original = photo_doc(ORIGINAL, false);
    let revised = photo_doc(UPDATE, false);
    let (compared, result) = compare(&original, &revised, "new", true, "docx");
    let source = bitmap(ORIGINAL);
    let update = bitmap(UPDATE);
    assert_eq!(result["changes"], 1);
    for doc in [&compared.doc, &round_trip(&compared.doc)] {
        editable_photo(doc, front(doc), LABEL, &source, Some(&update));
    }

    let (same, result) = compare(&original, &original, "new", true, "docx");
    assert_eq!(result["changes"], 0);
    editable_photo(&same.doc, front(&same.doc), LABEL, &source, None);

    let mut raw = Document::new();
    raw.media.insert("raw-photo".into(), Arc::new(update.clone()));
    raw.body = vec![para_block(para(LABEL, Some("raw-photo".into())))];
    let (compared, result) = compare(&original, &raw, "new", true, "json");
    assert_eq!(result["changes"], 1);
    assert!(
        compared.doc.media.iter().any(|(name, data)| name.ends_with(".bin") && data.as_slice() == update),
        "extensionless media uses a binary fallback"
    );
    editable_photo(&compared.doc, front(&compared.doc), LABEL, &source, Some(&update));
}

#[test]
fn remapping_media_walks_nested_groups_without_losing_the_leaf_image() {
    let mut root = drawing("old-drawing.png".into());
    for _ in 0..24 {
        root = InlineObject::Group {
            w: 110.0,
            h: 73.0,
            ch_w: 110.0,
            ch_h: 73.0,
            float: Default::default(),
            children: vec![GroupChild { x: 0.0, y: 0.0, obj: root }],
            canvas: None,
        };
    }
    super::super::compare::remap_object_media(&mut root, &mut |key| (key == "old-drawing.png").then(|| "adopted.png".into()));
    let mut object = &root;
    for _ in 0..24 {
        let InlineObject::Group { children, .. } = object else { panic!("expected nested group") };
        assert_eq!(children.len(), 1);
        object = &children[0].obj;
    }
    assert!(matches!(object, InlineObject::Image { media, .. } if media == "adopted.png"));
}

#[test]
fn paragraph_replacement_tracks_text_paragraph_and_mark_styles_only_when_enabled() {
    let original = photo_doc(ORIGINAL, false);
    let revised = photo_doc(UPDATE, true);
    let source = bitmap(ORIGINAL);
    let update = bitmap(UPDATE);
    for formatting in [true, false] {
        let (compared, result) = compare(&original, &revised, "new", formatting, "docx");
        assert_eq!(result["changes"], 1);
        let p = front(&compared.doc);
        assert_eq!(
            (p.props_of_char(0).fmt_change.is_some(), p.props.fmt_change.is_some(), p.mark.fmt_change.is_some()),
            (formatting, formatting, formatting),
        );
        if formatting {
            assert_eq!((p.props_of_char(0).bold, p.props.align, p.mark.italic), (Some(true), Some(Align::Center), Some(true)));
        }
        editable_photo(&compared.doc, p, LABEL, &source, Some(&update));
        let reopened = round_trip(&compared.doc);
        if formatting {
            for accept in [true, false] {
                let doc = resolve(&reopened, accept);
                let p = front(&doc);
                editable_photo(&doc, p, LABEL, if accept { &update } else { &source }, None);
                assert_eq!(p.props_of_char(0).bold == Some(true), accept);
                assert_eq!(p.props.align, accept.then_some(Align::Center));
                assert_eq!(p.mark.italic == Some(true), accept);
                assert!(p.props_of_char(0).fmt_change.is_none() && p.props.fmt_change.is_none() && p.mark.fmt_change.is_none());
            }
        }
    }
}

fn only_table(blocks: &[Arc<Block>]) -> &Table {
    let mut tables = blocks.iter().filter_map(|b| b.as_table());
    let first = tables.next().expect("missing table");
    assert!(tables.next().is_none(), "duplicate table shell");
    first
}

fn corner(table: &Table) -> &Paragraph {
    table.rows[0].cells[0].blocks[0].as_para().unwrap()
}

fn table_doc(layout: (usize, usize), spans: Option<[u32; 2]>, width: f32, colored: Option<Rgb>, styled: bool) -> Document {
    let mut doc = Document::new();
    let key = colored.map(|color| doc.add_media(bitmap(color), "png"));
    let mut t = Table::new(layout.0, layout.1, width);
    if let Some(spans) = spans {
        t.rows[0].cells.truncate(2);
        for (cell, span) in t.rows[0].cells.iter_mut().zip(spans) {
            cell.props.span = span;
        }
    }
    t.rows[0].cells[0].blocks = vec![para_block(para(LABEL, key))];
    if layout.0 == 2 {
        t.rows[1].cells[0].blocks = vec![para_block(para("Caption", None))];
    } else if layout.1 > 1 {
        t.rows[0].cells[1].blocks = vec![para_block(para("Caption", None))];
    }
    if styled {
        t.props.align = Some(Align::Center);
        t.rows[0].props.cant_split = true;
        t.rows[0].cells[0].props.shading = Some(SHADE);
    }
    doc.body = vec![Arc::new(Block::Grid(t)), para_block(Paragraph::new())];
    doc
}

#[test]
fn a_table_picture_edit_survives_docx_resolution_and_skips_unrelated_header_media() {
    let original = table_doc((1, 1), None, 224.0, Some(ORIGINAL), false);
    let mut revised = table_doc((1, 1), None, 224.0, Some(UPDATE), false);
    let other = bitmap(Rgb(141, 36, 80));
    let header_key = revised.add_media(other.clone(), "png");
    let header = revised.add_part(PartKind::Header, vec![para_block(para("Above the page", Some(header_key)))]);
    revised.last_section.headers.default = Some(header);
    let source = bitmap(ORIGINAL);
    let update = bitmap(UPDATE);
    let (compared, result) = compare(&original, &revised, "new", true, "docx");
    assert_eq!(result["changes"], 1);
    assert!(!deferred(&result));
    assert!(!compared.doc.media.values().any(|blob| blob.as_slice() == other));
    let check = |doc: &Document, keep, add| {
        let table = only_table(&doc.body);
        assert_eq!((table.rows.len(), table.rows[0].cells.len()), (1, 1));
        editable_photo(doc, corner(table), LABEL, keep, add);
    };
    check(&compared.doc, &source, Some(update.as_slice()));
    let reloaded = round_trip(&compared.doc);
    check(&reloaded, &source, Some(update.as_slice()));
    for accept in [true, false] {
        let doc = round_trip(&resolve(&reloaded, accept));
        check(&doc, if accept { &update } else { &source }, None);
    }
    let (same, report) = compare(&original, &original, "new", true, "docx");
    assert_eq!(report["changes"], 0);
    check(&same.doc, &source, None);
}

#[test]
fn changing_the_cell_geometry_defers_a_picture_edit_only_when_the_media_differ() {
    let original = bitmap(ORIGINAL);
    for (from, to, merges, count) in [((1, 2), (2, 1), false, 0), ((1, 3), (1, 3), true, 0)] {
        let base = table_doc(from, merges.then_some([1, 2]), 243.0, Some(ORIGINAL), false);
        for edited in if merges { &[false, true][..] } else { &[true] } {
            let next = table_doc(to, merges.then_some([2, 1]), 243.0, Some(if *edited { UPDATE } else { ORIGINAL }), false);
            let (compared, report) = compare(&base, &next, "new", true, "docx");
            assert_eq!(report["changes"], count);
            assert_eq!(deferred(&report), *edited);
            for doc in [compared.doc.clone(), resolve(&compared.doc, true), resolve(&compared.doc, false)] {
                let t = only_table(&doc.body);
                assert_eq!((t.rows.len(), t.rows[0].cells.len()), (1, 2));
                if *edited && merges {
                    assert_eq!([t.rows[0].cells[0].span(), t.rows[0].cells[1].span()], [1, 2]);
                }
                editable_photo(&doc, corner(t), LABEL, &original, None);
            }
        }
    }
}

fn nested_doc(depth: usize, color: Rgb) -> Document {
    let mut doc = Document::new();
    let media = doc.add_media(bitmap(color), "png");
    let mut block = para_block(para("Foundation drawing", Some(media)));
    for _ in 0..depth {
        let mut table = Table::new(1, 1, 201.0);
        table.rows[0].cells[0].blocks = vec![block, para_block(Paragraph::new())];
        block = Arc::new(Block::Grid(table));
    }
    doc.body = vec![block, para_block(Paragraph::new())];
    doc
}

#[test]
fn a_nested_cell_media_edit_tracks_at_the_depth_limit_and_defers_past_it() {
    let source = bitmap(ORIGINAL);
    let update = bitmap(UPDATE);
    for (depth, supported) in [(MAX_TABLE_DEPTH, true), (MAX_TABLE_DEPTH + 1, false)] {
        let base = nested_doc(depth, ORIGINAL);
        let next = nested_doc(depth, UPDATE);
        let (compared, report) = compare(&base, &next, "new", true, "docx");
        assert_eq!(report["changes"], usize::from(supported));
        assert_eq!(deferred(&report), !supported);
        let doc = &compared.doc;
        let mut blocks = &doc.body[..];
        for _ in 0..depth {
            blocks = &only_table(blocks).rows[0].cells[0].blocks;
        }
        editable_photo(doc, blocks[0].as_para().unwrap(), "Foundation drawing", &source, supported.then_some(update.as_slice()));
    }
}

#[test]
fn table_row_and_cell_properties_have_independent_revisions_that_resolve_with_media() {
    let original = table_doc((1, 1), None, 218.0, Some(ORIGINAL), false);
    let next = table_doc((1, 1), None, 218.0, Some(UPDATE), true);
    let source = bitmap(ORIGINAL);
    let update = bitmap(UPDATE);
    let (compared, report) = compare(&original, &next, "new", true, "docx");
    assert_eq!(report["changes"], 4);
    assert!(!deferred(&report));
    let t = only_table(&compared.doc.body);
    let row = &t.rows[0];
    let cell = &row.cells[0];
    assert!(t.props.fmt_change.is_some() && row.props.fmt_change.is_some() && cell.props.fmt_change.is_some());
    editable_photo(&compared.doc, corner(t), LABEL, &source, Some(&update));
    let reopened = round_trip(&compared.doc);
    for accept in [true, false] {
        let doc = resolve(&reopened, accept);
        let t = only_table(&doc.body);
        let row = &t.rows[0];
        let cell = &row.cells[0];
        assert_eq!(t.props.align, accept.then_some(Align::Center));
        assert_eq!(row.props.cant_split, accept);
        assert_eq!(cell.props.shading, accept.then_some(SHADE));
        assert!(t.props.fmt_change.is_none() && row.props.fmt_change.is_none() && cell.props.fmt_change.is_none());
        editable_photo(&doc, corner(t), LABEL, if accept { &update } else { &source }, None);
    }
    let style_only = table_doc((1, 1), None, 218.0, Some(ORIGINAL), true);
    let (compared, report) = compare(&original, &style_only, "new", false, "docx");
    assert_eq!(report["changes"], 0);
    editable_photo(&compared.doc, corner(only_table(&compared.doc.body)), LABEL, &source, None);
}

#[test]
fn changing_grid_widths_retains_one_table_and_defers_only_image_edits_requiring_structure() {
    let source = bitmap(ORIGINAL);
    let update = bitmap(UPDATE);
    for (pictures, formatting, changes, postponed, width) in
        [(false, true, 0, false, 286.0), (true, true, 0, true, 215.0), (true, false, 1, false, 215.0)]
    {
        let base = table_doc((1, 1), None, 215.0, pictures.then_some(ORIGINAL), false);
        let next = table_doc((1, 1), None, 286.0, pictures.then_some(UPDATE), false);
        let (compared, report) = compare(&base, &next, "new", formatting, "docx");
        assert_eq!(report["changes"], changes);
        assert_eq!(deferred(&report), postponed);
        let t = only_table(&compared.doc.body);
        if formatting {
            assert_eq!(t.grid, [width]);
        }
        if pictures {
            editable_photo(&compared.doc, corner(t), LABEL, &source, (changes == 1).then_some(update.as_slice()));
        }
        for doc in [&compared.doc, &round_trip(&compared.doc)] {
            for accept in [true, false] {
                let resolved = resolve(doc, accept);
                let t = only_table(&resolved.body);
                let p = corner(t);
                if pictures {
                    editable_photo(&resolved, p, LABEL, if changes == 1 && accept { &update } else { &source }, None);
                } else {
                    assert_eq!(t.grid, [width]);
                    assert_eq!(p.plain_text(), LABEL);
                    assert!(p.runs.iter().all(|run| mark(&run.props) == Mark::Plain));
                }
            }
        }
    }
}

fn boxes(paragraphs: &[&str], captions: &[(usize, &str)]) -> (Session, Vec<u32>) {
    let mut doc = Session::new(Document::from_text(&paragraphs.join("\n")));
    let ids = captions
        .iter()
        .map(|&(index, caption)| {
            let pos = Pos::body(index, paragraphs[index].len());
            doc.run("caret.set", &json!({"pos": pos})).unwrap();
            doc.run("insert.textBox", &json!({"text": caption})).unwrap()["story"].as_u64().unwrap() as u32
        })
        .collect();
    doc.run("caret.set", &json!({"pos": Pos::body(0, 0)})).unwrap();
    (doc, ids)
}

fn visible_boxes(doc: &Document) -> Vec<(String, Mark)> {
    let mut scenes = Vec::new();
    for path in doc.para_paths(StoryRef::Body) {
        let p = doc.para(StoryRef::Body, &path).unwrap();
        for (offset, obj) in p.objects_with_offsets() {
            for id in obj.text_boxes() {
                assert_eq!(doc.parts[&id].kind, PartKind::TextBox);
                scenes.push((doc.plain_text(StoryRef::part(id)), mark(p.props_of_char(offset))));
            }
        }
    }
    scenes.sort();
    scenes
}

#[test]
fn removing_boxes_preserves_deleted_anchors_and_their_part_ids_in_every_output_mode() {
    let body = ["Previous address", "", "Identical ending"];
    let annotations = [(0, "Changed paragraph note"), (1, "Standalone note"), (2, "Trailing note")];
    for show in ["original", "revised", "new"] {
        let (mut page, ids) = boxes(&body, &annotations);
        page.run("review.compare", &json!({"showIn": show, "text": "New address\nFollow-up\nIdentical ending"})).unwrap();
        for (&id, &(_, text)) in ids.iter().zip(&annotations) {
            let anchor = page.doc.text_box_anchor(id).expect("missing deleted anchor");
            let p = page.doc.para_at(&anchor).unwrap();
            assert_eq!(mark(p.props_of_char(anchor.off - OBJ.len_utf8())), Mark::Removed);
            assert_eq!(page.doc.plain_text(StoryRef::part(id)), text);
        }
        let restored = resolve(&page.doc, false);
        assert_eq!(restored.plain_text(StoryRef::Body), body.join("\n"));
        for (&id, &(_, text)) in ids.iter().zip(&annotations) {
            assert!(restored.text_box_anchor(id).is_some());
            assert_eq!(restored.plain_text(StoryRef::part(id)), text);
        }
    }
}

#[test]
fn replacing_one_box_reuses_shared_text_and_attaches_both_versions_before_resolution() {
    let (before, _) = boxes(&["West yard", "Old note begins.", "Sign off."], &[(1, "Old box"), (2, "Existing box")]);
    let (after, _) = boxes(&["West yard", "New note begins.", "Sign off."], &[(1, "New box"), (2, "Existing box")]);
    let caption = |text: &str, mark| (text.to_string(), mark);
    for mode in ["original", "revised", "new"] {
        let (view, _) = compare(&before.doc, &after.doc, mode, true, "docx");
        assert_eq!(
            visible_boxes(&view.doc),
            [caption("Existing box", Mark::Plain), caption("New box", Mark::Added), caption("Old box", Mark::Removed),]
        );
        for (accept, text) in [(true, "New box"), (false, "Old box")] {
            let resolved = resolve(&view.doc, accept);
            assert_eq!(visible_boxes(&resolved), [caption("Existing box", Mark::Plain), caption(text, Mark::Plain)]);
        }
    }
}

#[test]
fn requested_box_comparison_preserves_the_frame_and_only_tracks_changes_inside_it() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("frames.docx");
    let (new, _) = boxes(&["Report"], &[(0, "Cost total")]);
    crate::io::save_path(&path, &new.doc).unwrap();
    for (flag, accept, expected) in [(false, true, "Cost before"), (true, true, "Cost total"), (true, false, "Cost before")] {
        let (mut app, ids) = boxes(&["Report"], &[(0, "Cost before")]);
        let result = app.run("review.compare", &json!({"path":path,"textBoxes":flag})).unwrap();
        assert_eq!(result["notHonoured"], json!([]));
        assert_eq!(result["changes"], usize::from(flag));
        assert!(app.doc.text_box_anchor(ids[0]).is_some());
        let doc = resolve(&app.doc, accept);
        assert_eq!(visible_boxes(&doc), [(expected.to_owned(), Mark::Plain)]);
    }
}
#[test]
fn unmatched_frames_report_fallback_and_remain_reversible() {
    let (mut app, _) = boxes(&["Introduction"], &[(0, "Details")]);
    let result = app.run("review.compare", &json!({"text":"Introduction","textBoxes":true})).unwrap();
    assert_eq!(result["notHonoured"], json!(["textBoxes"]));
    assert_eq!(visible_boxes(&resolve(&app.doc, false)), [("Details".to_owned(), Mark::Plain)]);
}
