use super::*;
use skaf_docs_model::{Block, CharProps, Document, InlineObject, Paragraph, Table, fill::Fill, table::MAX_TABLE_DEPTH};

fn native_save(doc: &Document, ext: &str) -> Document {
    let name = format!("migration.{ext}");
    crate::io::open_bytes(&name, &crate::io::save_bytes(&name, doc).unwrap()).unwrap()
}
fn nest_to_edit_limit(edit: &mut Session) {
    for _ in 0..MAX_TABLE_DEPTH {
        run(edit, "insert.table", json!({"rows":1,"cols":1}));
    }
    assert_eq!(edit.sel.drag.end.path.depth(), MAX_TABLE_DEPTH);
}

#[test]
fn the_editing_depth_limit_round_trips_and_paste_falls_back_to_cell_text() {
    let mut edit = s();
    nest_to_edit_limit(&mut edit);
    assert_eq!(native_save(&edit.doc, "json"), edit.doc);
    let before = edit.doc.clone();
    let err = edit.run("insert.table", &json!({"rows":1,"cols":1})).unwrap_err().to_string();
    assert!(err.contains(&format!("{MAX_TABLE_DEPTH} deep")), "{err}");
    assert_eq!(edit.doc, before);
    for (op, text) in [("edit.pasteNestedTable", "nested"), ("edit.paste", "overlaid")] {
        run(&mut edit, op, json!({"text":text,"html":format!("<table><tr><td>{text}</td></tr></table>")}));
        assert_eq!(edit.sel.drag.end.path.depth(), MAX_TABLE_DEPTH);
        let path = &edit.sel.drag.end.path;
        let leaf = (0..).map_while(|i| edit.doc.block(StoryRef::Body, &path.with_last(i))).collect::<Vec<_>>();
        assert!(leaf.iter().all(|b| b.as_table().is_none()));
        assert!(leaf.iter().any(|b| b.as_para().is_some_and(|p| p.text.contains(text))));
    }
}

fn deep_content(levels: usize, tail: bool) -> Document {
    let mut node = Block::Text(Paragraph::with_text("deep leaf", CharProps::default()));
    for _ in 0..levels {
        let mut t = Table::new(1, 1, 180.);
        let cell = &mut t.rows[0].cells[0].blocks;
        cell.clear();
        cell.push(Arc::new(node));
        if tail {
            cell.push(Arc::new(Block::Text(Paragraph::new())));
        }
        node = Block::Grid(t);
    }
    let mut doc = Document::new();
    doc.body = vec![Arc::new(node)];
    if tail {
        doc.body.push(Arc::new(Block::Text(Paragraph::new())));
    }
    doc
}

#[test]
fn native_json_reopens_deep_imports_and_has_a_checked_depth_bound() {
    use crate::io::{NATIVE_MAX_DEPTH, json_depth, open_bytes, save_bytes};
    let imported = native_save(&deep_content(24, true), "docx");
    let inside = |doc: &Document| {
        let mut node = &*doc.body[0];
        let mut depth = 0;
        while let Some(table) = node.as_table() {
            depth += 1;
            node = &table.rows[0].cells[0].blocks[0];
        }
        (depth, node.as_para().unwrap().plain_text())
    };
    assert!(inside(&imported).0 > MAX_TABLE_DEPTH);
    assert_eq!(inside(&imported).1, "deep leaf");
    assert_eq!(native_save(&imported, "json"), imported);

    let nested = |depth| save_bytes("safe.json", &deep_content(depth, false)).unwrap();
    let level = (24..).find(|&depth| json_depth(&nested(depth)) > NATIVE_MAX_DEPTH).unwrap() - 1;
    let at_limit = nested(level);
    let accepted = std::thread::Builder::new().stack_size(1 << 20).spawn(move || open_bytes("safe.json", &at_limit).is_ok()).unwrap().join().unwrap();
    assert!(accepted);
    assert!(open_bytes("deep.json", &nested(level + 1)).is_err());
    for specimen in ["[".repeat(1_000_000), format!(r#"{{"body":{}"#, "[".repeat(100_000)), r#"{"b":"#.repeat(100_000)] {
        assert!(open_bytes("invalid.json", specimen.as_bytes()).is_err());
    }
    assert_eq!(json_depth(br#"{"text":"[[[{{\"[["}"#), 1);
}

#[test]
fn a_deep_text_box_cell_round_trips_shape_fill_and_tracked_text_effects() {
    let mut edit = s();
    for (cmd, args) in [
        ("insert.shape", json!({"kind":"rectangle"})),
        ("shape.fill", json!({"gradient":{"stops":[{"pos":0,"color":"D4123A"},{"pos":100,"color":"0959B0"}]}})),
        ("select.collapse", json!({"end":true})),
        ("text.insert", json!({"text":"Color"})),
        ("select.text", json!({"text":"Color"})),
        ("format.textEffects", json!({"fill":{"gradient":["D4123A","0959B0"]},"shadow":{"color":"D4123A"}})),
        ("review.trackChanges", json!({"value":true})),
        ("format.textEffects", json!({"fill":{"gradient":["1FB478","0959B0"]},"glow":{"color":"1FB478"}})),
        ("review.trackChanges", json!({"value":false})),
        ("select.all", json!({})),
        ("edit.copy", json!({})),
        ("select.collapse", json!({"end":true})),
        ("insert.textBox", json!({"text":"frame"})),
    ] {
        run(&mut edit, cmd, args);
    }
    nest_to_edit_limit(&mut edit);
    assert_ne!(edit.sel.drag.end.story, StoryRef::Body);
    run(&mut edit, "edit.paste", json!({}));
    let inner = edit.doc.block(edit.sel.drag.end.story, &edit.sel.drag.end.path).and_then(Block::as_para).unwrap();
    assert!(inner.objects.iter().any(|object| matches!(object, InlineObject::Shape { fill: Some(Fill::Gradient(_)), .. })));
    assert!(inner.runs.iter().any(|r| r.props.text_effects.is_some() && r.props.fmt_change.as_ref().is_some_and(|c| c.old.text_effects.is_some())));
    assert_eq!(native_save(&edit.doc, "json"), edit.doc);
}
