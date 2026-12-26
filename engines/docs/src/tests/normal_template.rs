//! Default formatting through multiple documents, restart, and failed transactions.
use crate::{
    Session,
    normal_template::{self, MemoryStore, NormalStore},
};
use serde_json::{Value, json};
use skaf_docs_model::{
    Align, Document, ListKind, ParaProps, Rgb, StoryRef, TextColor,
    props::{LineSpacing, NumRef},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const FACE: &str = "Palatino";

fn window<S: NormalStore + 'static>(store: &Arc<S>, text: &str) -> Session {
    let mut session = Session::new(Document::from_text(text));
    session.normal_store = Some(store.clone());
    session
}

use super::run;

fn font(doc: &Document) -> (String, f32) {
    let style = doc.styles.resolve_char(Some("Normal"), &Default::default());
    (style.font, style.size)
}

fn saved(store: &Arc<MemoryStore>) -> Document {
    window(store, "").normal_document()
}

fn encoded(file: &mut Session, path: &str, bytes: &[u8]) {
    run(file, "file.open", json!({"path":path,"data":crate::cmd::insert::base64_encode(bytes)}));
}

fn set_font(file: &mut Session, face: &str, points: f32) {
    run(file, "format.setDefault", json!({"props":{"font":face,"size":points}}));
}

#[test]
fn a_saved_default_applies_to_every_blank_and_plain_text_document_path() {
    let store = MemoryStore::new();
    let expected = (FACE.to_owned(), 15.);
    let mut installer = window(&store, "Notes");
    set_font(&mut installer, FACE, 15.);
    assert_eq!(font(&installer.doc), expected);
    assert!(store.get().is_some());
    assert_eq!(font(&saved(&store)), expected);

    let mut fresh = window(&store, "");
    for parameters in [json!({}), json!({"template":"blank"})] {
        run(&mut fresh, "file.new", parameters);
        assert_eq!(font(&fresh.doc), expected);
    }
    for _ in 0..4 {
        run(&mut fresh, "file.closeDocument", json!({"force":true}));
    }
    assert_eq!(fresh.documents().len(), 1);
    assert_eq!(font(&fresh.doc), expected);
    for (name, bytes) in [("draft.docx", b"".as_slice()), ("brief.txt", b"Plain body\n"), ("brief.md", b"# Brief\n\nBody\n")] {
        encoded(&mut fresh, name, bytes);
        assert_eq!(font(&fresh.doc), expected, "{name}");
    }
    run(&mut fresh, "file.new", json!({"template":"letter"}));
    assert_ne!(font(&fresh.doc).0, FACE);
    let bytes = crate::io::save_bytes("outside.docx", &Document::from_text("A separate document")).unwrap();
    encoded(&mut fresh, "outside.docx", &bytes);
    assert_ne!(font(&fresh.doc).0, FACE);
}

#[test]
fn document_only_changes_and_shared_defaults_have_distinct_undo_and_reset() {
    let store = MemoryStore::new();
    let mut file = window(&store, "Entry");
    let defaults = font(&saved(&store));
    run(&mut file, "format.setDefault", json!({"scope":"document","props":{"font":FACE}}));
    assert_eq!(font(&file.doc).0, FACE);
    assert!(store.get().is_none());
    run(&mut file, "edit.undo", json!({}));
    assert_eq!(font(&file.doc), defaults);
    run(&mut file, "para.setDefault", json!({"props":{"spaceAfter":22}}));
    run(&mut file, "edit.undo", json!({}));
    assert_ne!(file.doc.styles.default_para.space_after, Some(22.));
    assert_eq!(saved(&store).styles.default_para.space_after, Some(22.));

    set_font(&mut file, FACE, 15.);
    run(&mut file, "defaults.reset", json!({}));
    assert!(store.get().is_none());
    assert_eq!(font(&file.doc).0, FACE);
    run(&mut file, "file.new", json!({}));
    assert_eq!(font(&file.doc), defaults);
}

#[test]
fn independent_sessions_merge_their_defaults_without_losing_untouched_properties() {
    let store = MemoryStore::new();
    let (mut left, mut right) = (window(&store, "One"), window(&store, "Two"));
    set_font(&mut left, FACE, 14.);
    run(&mut right, "para.setDefault", json!({"props":{"spaceAfter":6}}));
    run(&mut right, "layout.margins", json!({"left":60,"right":60,"top":110,"bottom":110}));
    run(&mut right, "layout.setDefault", json!({}));
    let latest = saved(&store);
    assert_eq!(font(&latest), (FACE.into(), 14.));
    assert_eq!(latest.styles.default_para.space_after, Some(6.));
    assert_eq!((latest.last_section.margin_left, latest.last_section.margin_top), (60., 110.));
}

#[test]
fn region_paper_is_used_until_page_setup_is_saved() {
    let store = MemoryStore::new();
    let mut file = window(&store, "Desk");
    run(&mut file, "file.options", json!({"region":"de-DE"}));
    assert_eq!(file.normal_document().last_section.page_w, 595.28);
    run(&mut file, "format.setDefault", json!({"props":{"bold":true}}));
    assert_eq!(file.normal_document().last_section.page_w, 595.28);
    run(&mut file, "layout.size", json!({"name":"Letter"}));
    run(&mut file, "layout.orientation", json!({"value":"landscape"}));
    run(&mut file, "layout.verticalAlign", json!({"value":"center"}));
    run(&mut file, "layout.differentOddEven", json!({"value":true}));
    file.doc.last_section.header = 31.;
    run(&mut file, "layout.setDefault", json!({"scope":"new"}));
    let after = saved(&store);
    let (actual, wanted) = (&after.last_section, &file.doc.last_section);
    assert_eq!((actual.page_w, actual.page_h, actual.valign), (wanted.page_w, wanted.page_h, wanted.valign));
    assert!(actual.landscape);
    assert_eq!(actual.header, 31.);
    assert!(after.settings.even_odd_headers);
    assert_eq!(after.styles.default_chr.bold, Some(true));
}

#[test]
fn design_defaults_and_new_styles_keep_their_own_attributes() {
    let storage = MemoryStore::new();
    let mut file = window(&storage, "Style notes");
    for (command, settings) in [
        ("design.theme", json!({"name":"Studio"})),
        ("design.styleSet", json!({"name":"centered"})),
        ("design.paragraphSpacing", json!({"value":"double"})),
    ] {
        run(&mut file, command, settings);
    }
    run(&mut file, "design.setDefault", json!({}));
    run(&mut file, "styles.create", json!({"name":"Memo insert","basedOn":"Normal"}));
    run(&mut file, "styles.modify", json!({"style":"Memo insert","chr":{"italic":true,"size":17}}));
    run(&mut file, "styles.setDefault", json!({"style":"Memo insert"}));
    let fresh = saved(&storage);
    assert_eq!((&*fresh.settings.theme_name, &*fresh.settings.minor_font), ("Studio", "Georgia"));
    assert_eq!(fresh.styles.get("Heading1").and_then(|h| h.para.align), Some(Align::Center));
    assert_eq!(fresh.styles.default_para.line_spacing, Some(LineSpacing::Multiple(2.)));
    let memo = fresh.styles.styles.iter().find(|style| style.name == "Memo insert").unwrap();
    assert_eq!((memo.chr.italic, memo.chr.size), (Some(true), Some(17.)));
    assert!(file.run("styles.setDefault", &json!({"style":"Missing style"})).is_err());
    let local = MemoryStore::new();
    let mut isolated = window(&local, "Separate design");
    run(&mut isolated, "design.setDefault", json!({"scope":"document"}));
    assert!(local.get().is_none());
}

#[test]
fn saving_numbered_styles_reuses_their_definitions_without_colliding_with_new_lists() {
    for command in ["design.setDefault", "styles.setDefault"] {
        let store = MemoryStore::new();
        let mut file = window(&store, "Current");
        let key = Arc::make_mut(&mut file.doc.numbering).add_list(ListKind::Numbered);
        Arc::make_mut(&mut file.doc.styles).get_mut("Heading1").unwrap().para.numbering = Some(NumRef::new(key, 0));
        run(&mut file, command, json!({"style":"Heading1"}));
        for _ in 0..3 {
            for op in ["styles.setDefault", "design.setDefault"] {
                run(&mut file, op, json!({"style":"Heading1"}));
            }
            let template = normal_template::parse(&store.get().unwrap()).unwrap();
            assert_eq!((template.numbering.nums.len(), template.numbering.abstracts.len()), (1, 1));
        }
        let mut fresh = window(&store, "");
        run(&mut fresh, "file.new", json!({}));
        let heading = fresh.doc.styles.get("Heading1").and_then(|style| style.para.numbering).unwrap();
        assert!(fresh.doc.numbering.num(heading.num()).is_some());
        run(&mut fresh, "text.insert", json!({"text":"Independent list"}));
        run(&mut fresh, "para.numbering", json!({}));
        let own = fresh.doc.para_at(&fresh.sel.drag.end).unwrap().props.numbering.unwrap();
        assert_ne!(own.num(), heading.num());
        assert_eq!(fresh.doc.styles.get("Heading1").unwrap().para.numbering, Some(heading));
    }
}

#[test]
fn proofing_language_and_revision_records_stay_out_of_shared_defaults() {
    let store = MemoryStore::new();
    let mut file = window(&store, "Language");
    run(&mut file, "format.setDefault", json!({"props":{"font":FACE,"lang":"fr-CA"}}));
    run(&mut file, "para.setDefault", json!({"props":{"spaceAfter":8,"numChange":{"rev":9,"original":"2."},"fmtChange":null}}));
    let raw = normal_template::parse(&store.get().unwrap()).unwrap();
    assert!(raw.styles.default_chr.lang.is_none());
    assert!(raw.styles.styles.iter().all(|style| style.chr.lang.is_none()));
    assert!(file.doc.styles.default_para.num_change.is_none());
    assert!(raw.styles.default_para.num_change.is_none());
    assert!(raw.styles.get("Normal").is_some_and(|style| style.para.num_change.is_none()));
    assert_eq!(raw.styles.default_para.space_after, Some(8.));
    let mut newer = window(&store, "");
    newer.prefs.default_language = Some("de-DE".into());
    assert_eq!(newer.normal_document().styles.default_chr.lang.as_deref(), Some("de-DE"));
}

#[test]
fn corrupt_or_oversized_template_falls_back_and_a_valid_save_replaces_it() {
    let expected = font(&window(&MemoryStore::new(), "").normal_document());
    for corrupt in [Vec::new(), b"malformed".to_vec(), b"PK\x03\x04broken entries".to_vec(), vec![0; normal_template::MAX_TEMPLATE_BYTES + 1]] {
        let storage = MemoryStore::new();
        storage.put(Some(corrupt));
        let mut file = window(&storage, "");
        assert_eq!(font(&file.normal_document()), expected);
        assert!(file.status.contains("Normal template"));
        run(&mut file, "file.new", json!({}));
        set_font(&mut file, FACE, 12.);
        assert_eq!(font(&saved(&storage)), (FACE.into(), 12.));
    }
}

struct ReadFailure {
    panic: bool,
    saves: AtomicUsize,
}
impl NormalStore for ReadFailure {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        assert!(!self.panic, "fixture panic");
        Err("permission denied".into())
    }
    fn save(&self, _bytes: &[u8]) -> Result<(), String> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn reset(&self) -> Result<(), String> {
        Err("read-only fixture".into())
    }
}

#[test]
fn unreadable_template_or_reader_panic_preserves_document_and_stored_data() {
    for panic in [false, true] {
        let store = Arc::new(ReadFailure { panic, saves: AtomicUsize::new(0) });
        let mut file = window(&store, "Template fallback");
        let expected = font(&saved(&MemoryStore::new()));
        run(&mut file, "file.new", json!({}));
        assert_eq!(font(&file.doc), expected);
        assert!(file.status.contains("Normal template"));
        if panic {
            let _ = file.normal_document();
            assert!(file.status.contains("couldn't be read"));
        }
        let before = file.doc.clone();
        for (id, params) in [
            ("format.setDefault", json!({"props":{"font":FACE}})),
            ("para.setDefault", json!({"props":{"spaceAfter":31}})),
            ("defaults.reset", json!({})),
        ] {
            let error = file.run(id, &params).unwrap_err().to_string();
            if !panic && id != "defaults.reset" {
                assert!(error.contains("permission denied"), "{error}");
            }
            assert_eq!(file.doc, before);
            assert_eq!(store.saves.load(Ordering::SeqCst), 0);
        }
    }
}

#[test]
fn headless_and_protected_documents_do_not_write_the_shared_template() {
    let mut file = Session::new(Document::from_text("Offline"));
    for (op, params) in [
        ("design.setDefault", json!({})),
        ("defaults.reset", json!({})),
        ("format.setDefault", json!({"props":{"font":FACE}})),
        ("format.setDefault", json!({"scope":"anywhere","props":{"font":FACE}})),
    ] {
        assert!(file.run(op, &params).is_err(), "{op}");
    }
    run(&mut file, "format.setDefault", json!({"scope":"document","props":{"font":FACE,"size":1e30}}));
    assert_eq!(font(&file.doc).0, FACE);
    assert!(file.doc.styles.default_chr.size.is_some_and(|value| value <= 1638.));

    for mode in ["none", "readOnly"] {
        let store = MemoryStore::new();
        let mut file = window(&store, "Protected\nAvailable");
        run(&mut file, "select.text", json!({"text":"Available"}));
        run(&mut file, "review.restrict", json!({"exception":"add"}));
        run(&mut file, "review.restrict", json!({"mode":mode,"formatting":mode=="none"}));
        run(&mut file, "select.text", json!({"text":"Available"}));
        let snapshot = file.doc.clone();
        for scope in ["document", "new"] {
            for (command, props) in [("format.setDefault", json!({"font":FACE})), ("para.setDefault", json!({"spaceAfter":24}))] {
                assert!(file.run(command, &json!({"scope":scope,"props":props})).is_err(), "{mode} {scope} {command}");
                assert_eq!(file.doc, snapshot);
                assert!(store.get().is_none());
            }
        }
        if mode == "none" {
            assert!(file.run("styles.modify", &json!({"style":"Normal","chr":{"font":FACE}})).is_err());
        }
        assert_ne!(font(&saved(&store)).0, FACE);
    }
}

fn define_action(file: &mut Session, name: &str, steps: Vec<(&str, Value)>) {
    let steps: Vec<_> = steps.into_iter().map(|(command, params)| json!({"command":command,"params":params})).collect();
    run(file, "tools.macros", json!({"define":{"name":name,"steps":steps}}));
}

#[test]
fn template_macro_side_effects_commit_in_order_only_after_success() {
    let store = MemoryStore::new();
    let mut file = window(&store, "");
    for starting in [false, true] {
        store.put(None);
        if starting {
            set_font(&mut file, FACE, 16.);
        }
        let before = store.get();
        let steps = if starting {
            vec![("defaults.reset", json!({}))]
        } else {
            vec![("format.setDefault", json!({"props":{"font":FACE}})), ("para.setDefault", json!({"props":{"spaceAfter":33}}))]
        };
        let failing = steps.into_iter().chain([("bogus.command", json!({}))]).collect();
        define_action(&mut file, "should rollback", failing);
        assert!(file.run("tools.macros", &json!({"run":"should rollback"})).is_err());
        assert_eq!(store.get(), before);
    }
    let builtin = font(&saved(&MemoryStore::new()));
    for reset_first in [false, true] {
        set_font(&mut file, FACE, 16.);
        let mut steps = vec![("defaults.reset", json!({})), ("format.setDefault", json!({"props":{"font":"Garamond"}}))];
        if !reset_first {
            steps.reverse();
        }
        define_action(&mut file, "arranged steps", steps);
        run(&mut file, "tools.macros", json!({"run":"arranged steps"}));
        if reset_first {
            assert_eq!(font(&saved(&store)), ("Garamond".into(), builtin.1));
        } else {
            assert!(store.get().is_none());
        }
    }
}

#[test]
fn repeat_and_record_playback_skip_default_writes_but_keep_text_edits() {
    let store = MemoryStore::new();
    let mut file = window(&store, "");
    run(&mut file, "tools.recordMacro", json!({"name":"entry"}));
    run(&mut file, "text.insert", json!({"text":"Row "}));
    set_font(&mut file, FACE, 14.);
    run(&mut file, "tools.recordMacro", json!({}));
    store.put(None);
    let _ = file.run("edit.repeat", &json!({}));
    assert!(store.get().is_none());
    run(&mut file, "tools.macros", json!({"run":"entry"}));
    assert!(store.get().is_none());
    assert_eq!(file.doc.plain_text(StoryRef::Body), "Row Row Row ");
}

#[test]
fn page_defaults_follow_the_current_footnote_section_and_roundtrip_supported_geometry() {
    let store = MemoryStore::new();
    let mut file = window(&store, "First section");
    run(&mut file, "caret.docEnd", json!({}));
    run(&mut file, "layout.margins", json!({"left":103,"right":103}));
    run(&mut file, "layout.break", json!({"kind":"nextPage"}));
    run(&mut file, "text.insert", json!({"text":"Second section"}));
    run(&mut file, "layout.margins", json!({"left":53,"right":53}));
    run(&mut file, "references.footnote", json!({}));
    assert_ne!(file.sel.drag.end.story, StoryRef::Body);
    run(&mut file, "layout.setDefault", json!({}));
    assert_eq!(saved(&store).last_section.margin_left, 53.);
    for (w, h, side, vertical) in [(1584., 1584., 0., 0.), (612., 792., 288., 378.), (1584., 1584., 774., 774.), (42., 42., 3., 3.)] {
        let mut file = window(&store, "Size");
        run(&mut file, "layout.margins", json!({"left":0,"right":0,"top":0,"bottom":0}));
        run(&mut file, "layout.size", json!({"width":w,"height":h}));
        run(&mut file, "layout.margins", json!({"left":side,"right":side,"top":vertical,"bottom":vertical}));
        run(&mut file, "layout.setDefault", json!({}));
        let metrics = saved(&store).last_section;
        assert_eq!(
            [metrics.page_w, metrics.page_h, metrics.margin_left, metrics.margin_right, metrics.margin_top, metrics.margin_bottom],
            [w, h, side, side, vertical, vertical]
        );
    }
}

#[test]
fn default_formatting_keeps_only_requested_attributes_and_supports_color_reset() {
    let store = MemoryStore::new();
    let mut foreign = Document::from_text("Other editor");
    let styles = Arc::make_mut(&mut foreign.styles);
    let normal = styles.get_mut("Normal").unwrap();
    normal.para.align = Some(Align::Justify);
    normal.chr.italic = Some(true);
    styles.default_para.space_before = Some(39.);
    let bytes = crate::io::save_bytes("foreign.docx", &foreign).unwrap();
    let mut file = window(&store, "");
    encoded(&mut file, "foreign.docx", &bytes);
    set_font(&mut file, FACE, 13.);
    run(&mut file, "para.setDefault", json!({"props":{"spaceAfter":10}}));
    let fresh = saved(&store);
    let rendered = fresh.styles.resolve_para(&ParaProps { style: Some("Normal".into()), ..Default::default() });
    assert_eq!(font(&fresh), (FACE.into(), 13.));
    assert_eq!(rendered.space_after, 10.);
    assert_ne!(rendered.space_before, 39.);
    assert_ne!(rendered.align, Align::Justify);
    assert!(!fresh.styles.resolve_char(Some("Normal"), &Default::default()).italic);
    for (value, color) in [("1122CC", TextColor::explicit(Rgb(17, 34, 204))), ("Auto", TextColor::Auto)] {
        run(&mut file, "format.setDefault", json!({"props":{"color":value}}));
        let reproduced = saved(&store);
        assert_eq!(reproduced.styles.resolve_char(Some("Normal"), &Default::default()).color, color);
    }
}

#[test]
fn malformed_command_arguments_cannot_leave_an_unreadable_template() {
    let inputs = [
        Value::Null,
        json!({}),
        json!({"scope":0}),
        json!({"scope":"new","props":true}),
        json!({"scope":"new","props":{"size":1e30,"spacing":-1e30,"kern":1e30,"font":"\u{0}\u{ffff}","color":"xx"}}),
        json!({"scope":"new","props":{"spaceAfter":1e30,"indentLeft":-1e30,"lineSpacing":{"rule":"multiple","value":1e30},"tabs":[[1e30]]}}),
        json!({"scope":"document","style":"\u{0}","props":{"bold":"false"}}),
        json!({"style":-1}),
    ];
    for name in ["format.setDefault", "para.setDefault", "layout.setDefault", "styles.setDefault", "design.setDefault", "defaults.reset"] {
        for args in &inputs {
            let store = MemoryStore::new();
            let mut sample = Session::new(crate::sample::sample_document());
            sample.normal_store = Some(store.clone());
            let _ = sample.run(name, args);
            let _ = sample.layout();
            if let Some(snapshot) = store.get() {
                assert!(normal_template::parse(&snapshot).is_ok(), "{name} with {args} wrote an unreadable template");
                let _ = saved(&store);
            }
        }
    }
}
