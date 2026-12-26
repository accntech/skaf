use super::*;
use skaf_docs_model::{Block, CharProps, InlineObject as Item, Paragraph, Table, para_block};

fn header() -> (Session, u32) {
    let mut e = s();
    let number = run(&mut e, "insert.pageNumber", json!({"format":"x of y"}));
    (e, serde_json::from_value(number["story"].clone()).unwrap())
}
fn inspect(e: &mut Session, key: u32) -> Value {
    let mut report = action(e, "document.inspect");
    report["parts"].as_array_mut().unwrap().iter_mut().find(|v| v["id"] == key).unwrap().take()
}
fn simple(count: usize, code: &str) -> Arc<Block> {
    let mut p = Paragraph::new();
    for _ in 0..count {
        let item = Item::Field { instr: code.into(), result: "3".into(), dirty: false, code: false, form: String::new(), locked: false };
        p.insert_object(p.len(), item, &CharProps::default()).unwrap();
    }
    para_block(p)
}
fn wrap(mut child: Arc<Block>, levels: usize) -> Arc<Block> {
    for _ in 0..levels {
        let mut grid = Table::new(1, 1, 162.);
        grid.rows[0].cells[0].blocks = vec![child];
        child = Arc::new(Block::Grid(grid));
    }
    child
}

#[test]
fn page_aware_inspection_observes_field_and_cell_limits() {
    let (mut e, k) = header();
    let info = inspect(&mut e, k);
    assert_eq!(info["text"], "Page 1 of 1");
    for (n, code) in ["PAGE", "NUMPAGES"].into_iter().enumerate() {
        assert_eq!(info["fields"][n], json!({"result":"1","perPage":true,"code":code}));
    }
    for depth in [0, 1, 8, 9] {
        let story = e.doc.parts.get_mut(&k).unwrap();
        story.blocks = vec![wrap(simple(1, "pAgE"), depth), wrap(simple(1, "STYLEREF \"Title\""), depth)];
        let info = inspect(&mut e, k);
        if depth > 8 {
            assert_eq!(info["fieldsTruncated"], true);
            assert!(info.get("fields").is_none());
        } else {
            assert!(info.get("fieldsTruncated").is_none());
            for (i, code) in ["pAgE", "STYLEREF \"Title\""].into_iter().enumerate() {
                assert_eq!(info["fields"][i], json!({"code":code,"result":"3","perPage":true}));
            }
        }
    }
    e.doc.parts.get_mut(&k).unwrap().blocks = vec![simple(201, "AUTHOR")];
    let info = inspect(&mut e, k);
    assert_eq!(info["fieldsTruncated"], true);
    assert_eq!(info["fields"].as_array().unwrap().len(), 200);
}

#[test]
fn range_results_include_line_breaks_and_limit_only_the_overlong_value() {
    let (mut e, k) = header();
    let blocks = &mut e.doc.parts.get_mut(&k).unwrap().blocks;
    blocks.clear();
    let long = "b".repeat(2001);
    let style = CharProps::default();
    for (instr, rows) in [("PAGE", vec!["4   "]), ("TOC", vec!["Part I", "Part II"]), ("BIBLIOGRAPHY", vec![long.as_str()])] {
        for (row, line) in rows.iter().enumerate() {
            let mut p = Paragraph::new();
            if row == 0 {
                p.insert_object(0, Item::FieldStart { instr: instr.into(), locked: false, dirty: false }, &style).unwrap();
            }
            p.insert_text(p.len(), line, &style).unwrap();
            if row + 1 == rows.len() {
                p.insert_object(p.len(), Item::FieldEnd, &style).unwrap();
            }
            blocks.push(para_block(p));
        }
    }
    let report = inspect(&mut e, k);
    let fields = &report["fields"];
    assert_eq!(fields[0], json!({"perPage":true,"result":"4   ","code":"PAGE"}));
    assert_eq!(fields[1], json!({"perPage":false,"result":"Part I\nPart II","code":"TOC"}));
    assert_eq!(fields[2]["result"], &long[..2000]);
    assert_eq!(fields[2]["resultTruncated"], true);
    assert!(report.get("fieldsTruncated").is_none());
}

#[test]
fn oversized_page_numbers_cannot_wrap_or_create_output() {
    let mut e = draft("Start");
    for _ in 0..2 {
        action(&mut e, "insert.pageBreak");
        run(&mut e, "text.insert", json!({"text":"Next"}));
    }
    for page in [0, 1, 2, 1u64 << 32, u64::MAX] {
        let index = usize::try_from(page).unwrap_or(usize::MAX).saturating_sub(1);
        assert_eq!(crate::p::page_index(page), index);
        run(&mut e, "edit.goto", json!({"page":page}));
        let view = e.layout();
        assert_eq!(view.caret_on(&e.sel.drag.end, e.page_hint).unwrap().page, index.min(2));
        if page > u64::from(u32::MAX) {
            assert!(matches!(e.run("caret.set", &json!({"page":page,"x":80,"y":80})), Err(crate::CmdError::Params(_))));
            #[cfg(not(target_arch = "wasm32"))]
            {
                let root = tempfile::tempdir().unwrap();
                let path = root.path().join("print.png");
                assert!(matches!(e.run("file.exportPng", &json!({"page":page,"path":path})), Err(crate::CmdError::Params(_))));
                assert!(!path.exists());
            }
        }
    }
}

#[test]
fn display_preferences_persist_outside_the_file() {
    use cmd::view::{PaperColor, TextSmoothing};
    let mut e = draft("A window setting");
    let snapshot = serde_json::to_vec(&e.doc).unwrap();
    let saved = skaf_docs_docx::write(&e.doc).unwrap();
    e.dirty = false;
    for (key, choices) in [("paperColor", &["green", "cream", "gray", "document"][..]), ("textSmoothing", &["subpixel", "system", "grayscale"][..])] {
        let id = format!("view.{key}");
        for choice in choices {
            e.view.dark_mode = true;
            let reply = run(&mut e, &id, json!({"value":choice}));
            if key == "paperColor" {
                assert_eq!(e.view.dark_mode, *choice == "document");
            } else {
                assert_eq!(reply[key], *choice);
            }
            let persisted = serde_json::to_value(&e.prefs).unwrap();
            let decoded: crate::Prefs = serde_json::from_value(persisted.clone()).unwrap();
            assert_eq!(serde_json::to_value(decoded).unwrap()[key], *choice);
            for params in [json!({}), json!({"value":"other"}), json!({"value":17}), json!({"value":[choice]}), json!({"value":null})] {
                assert!(e.run(&id, &params).is_err());
                assert_eq!(serde_json::to_value(&e.prefs).unwrap(), persisted);
            }
            assert!(!e.dirty);
            assert_eq!(serde_json::to_vec(&e.doc).unwrap(), snapshot);
            assert_eq!(skaf_docs_docx::write(&e.doc).unwrap(), saved);
        }
    }
    for data in [json!({"countNotes":false}), json!({"paperColor":"later","textSmoothing":"later","countNotes":false})] {
        let prefs: crate::Prefs = serde_json::from_value(data).unwrap();
        assert_eq!(prefs.paper_color, PaperColor::Document);
        assert_eq!(prefs.text_smoothing, TextSmoothing::System);
        assert!(!prefs.count_notes);
    }
}
