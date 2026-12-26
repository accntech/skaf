use super::*;
use serde_json::Value;
use skaf_docs_layout::{NumeralMode, Placed};
use skaf_docs_model::Document;

fn cmd(edit: &mut Session, id: &str) -> Value {
    run(edit, id, json!({}))
}
fn value(edit: &mut Session, id: &str, setting: Value) -> Value {
    run(edit, id, json!({"value":setting}))
}
fn doc(value: &str) -> Session {
    Session::new(Document::from_text(value))
}

#[test]
fn page_and_table_overlays_have_independent_view_state() {
    let mut edit = doc("Review");
    let before = (text(&edit), edit.undo_labels());
    for (command, setting, expected) in [
        (None, None, (false, false)),
        (Some("view.gridlines"), None, (true, false)),
        (Some("table.viewGridlines"), None, (true, true)),
        (Some("view.gridlines"), Some(false), (false, true)),
        (Some("view.gridlines"), Some(false), (false, true)),
        (Some("table.viewGridlines"), None, (false, false)),
    ] {
        if let Some(id) = command {
            let result = match setting {
                Some(v) => value(&mut edit, id, json!(v)),
                None => cmd(&mut edit, id),
            };
            assert_eq!(result["value"], if id == "view.gridlines" { expected.0 } else { expected.1 });
        }
        assert_eq!((edit.view.gridlines, edit.view.table_gridlines), expected);
    }
    let info = cmd(&mut edit, "view.state");
    assert_eq!((info["gridlines"].as_bool(), info["tableGridlines"].as_bool()), (Some(false), Some(false)));
    assert_eq!((text(&edit), edit.undo_labels()), before);
}

#[test]
fn focus_and_full_screen_view_are_mutually_exclusive_while_window_full_screen_is_independent() {
    let mut edit = doc("Review");
    let before = (text(&edit), edit.undo_labels());
    for (id, arg, reported, expected) in [
        ("view.focus", None, true, (true, false)),
        ("view.fullScreenView", None, true, (false, true)),
        ("view.focus", Some(true), true, (true, false)),
        ("view.focus", None, false, (false, false)),
        ("view.fullScreenView", Some(false), false, (false, false)),
        ("view.focus", Some(true), true, (true, false)),
        ("view.fullScreen", Some(true), true, (true, false)),
        ("view.focus", Some(false), false, (false, false)),
        ("view.fullScreen", Some(false), false, (false, false)),
    ] {
        assert!(edit.registry.get(id).is_some());
        let result = match arg {
            Some(v) => value(&mut edit, id, json!(v)),
            None => cmd(&mut edit, id),
        };
        assert_eq!(result["value"], reported);
        assert_eq!((edit.view.focus_mode, edit.view.full_screen_view), expected);
        if id == "view.fullScreen" {
            assert_eq!(edit.view.full_screen, reported);
        }
    }
    cmd(&mut edit, "view.immersive");
    assert!(edit.view.read_mode && !edit.view.focus_mode);
    assert_eq!((text(&edit), edit.undo_labels()), before);
}

#[test]
fn navigation_opens_in_each_view_and_theme_requests_stay_in_the_frontend() {
    let mut edit = doc("Navigation");
    for id in ["view.printLayout", "view.webLayout", "view.readMode"] {
        cmd(&mut edit, id);
        let current = (edit.view.mode, edit.view.read_mode);
        edit.view.nav_pane = false;
        value(&mut edit, "view.navigationPane", json!(true));
        assert!(edit.view.nav_pane);
        assert_eq!((edit.view.mode, edit.view.read_mode), current);
    }
    let previous = (edit.dirty, edit.undo_labels(), text(&edit));
    for theme in ["light", "dark", "system"] {
        assert_eq!(value(&mut edit, "view.interfaceTheme", json!(theme))["value"], theme);
        assert_eq!(edit.ui_requests.last().unwrap()["interfaceTheme"], theme);
    }
    assert_eq!(cmd(&mut edit, "view.interfaceTheme")["value"], "toggle");
    assert_eq!(edit.ui_requests.last().unwrap()["toggle"], "interfaceTheme");
    for invalid in [json!("blue"), json!(7)] {
        assert!(edit.run("view.interfaceTheme", &json!({"value":invalid})).is_err());
    }
    assert_eq!((edit.dirty, edit.undo_labels(), text(&edit)), previous);
}

#[test]
fn zoom_preserves_single_column_until_the_layout_or_document_changes() {
    let mut edit = s();
    for (id, single) in [
        ("view.onePage", true),
        ("view.zoomOut", true),
        ("view.multiplePages", false),
        ("view.zoomIn", false),
        ("view.pageWidth", true),
        ("view.sideToSide", false),
        ("view.vertical", true),
    ] {
        cmd(&mut edit, id);
        assert_eq!(edit.view.single_column, single, "{id}");
        if id == "view.zoomOut" {
            assert!(edit.view.fit.is_empty());
        }
        if id == "view.zoomOut" || id == "view.vertical" {
            value(&mut edit, "view.zoom", json!(50));
            assert!(edit.view.fit.is_empty() && edit.view.single_column);
        }
    }
    for fit in [None, Some("view.onePage"), Some("view.pageWidth")] {
        let mut edit = s();
        if let Some(id) = fit {
            cmd(&mut edit, id);
        }
        value(&mut edit, "view.zoom", json!(40));
        assert_eq!(edit.view.single_column, fit.is_some());
        run(&mut edit, "file.open", json!({"path":"info.txt","data":"QlI="}));
        assert!((edit.view.zoom - 1.).abs() < 1e-6);
        assert!(edit.view.fit.is_empty() && !edit.view.single_column);
    }
}

#[test]
fn zoom_steps_leave_fit_modes_and_reach_both_limits() {
    let mut edit = s();
    let pct = |edit: &Session| (edit.view.zoom * 100.).round() as i32;
    cmd(&mut edit, "view.zoomIn");
    assert_eq!(pct(&edit), 110);
    for _ in 0..2 {
        cmd(&mut edit, "view.zoomOut");
    }
    assert_eq!(pct(&edit), 90);
    for fit in ["view.pageWidth", "view.onePage", "view.multiplePages"] {
        for (id, expected) in [("view.zoomIn", 170), ("view.zoomOut", 150)] {
            cmd(&mut edit, fit);
            assert!(!edit.view.fit.is_empty());
            edit.view.zoom = 1.63;
            cmd(&mut edit, id);
            assert_eq!(pct(&edit), expected, "{fit} {id}");
            assert!(edit.view.fit.is_empty());
            if expected == 170 {
                assert!(!edit.view.multi_page);
            }
        }
    }
    for (id, last, direction) in [("view.zoomIn", 500, 1), ("view.zoomOut", 10, -1)] {
        for _ in 0..60 {
            let from = pct(&edit);
            cmd(&mut edit, id);
            let to = pct(&edit);
            assert!(to == last || (to - from).signum() == direction);
        }
        assert_eq!(pct(&edit), last);
    }
    cmd(&mut edit, "view.zoom100");
    assert_eq!(pct(&edit), 100);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn persisted_zoom_restores_document_zoom_and_leaves_view_only_defaults_local() {
    let dir = scratch_dir("zoom-persistence");
    let fixture = dir.join("zoom.docx");
    let path = fixture.to_string_lossy();
    let file = json!({"path":path});
    let mut edit = doc("Saved setting");
    run(&mut edit, "file.save", file.clone());
    cmd(&mut edit, "view.onePage");
    assert!(!edit.dirty);
    cmd(&mut edit, "file.save");
    let mut elsewhere = s();
    run(&mut elsewhere, "file.open", file.clone());
    assert_eq!(elsewhere.view.fit, "onePage");
    assert!(elsewhere.view.single_column && !elsewhere.view.multi_page && !elsewhere.dirty);
    value(&mut elsewhere, "view.zoom", json!(80));
    cmd(&mut elsewhere, "file.save");
    cmd(&mut edit, "file.closeDocument");
    run(&mut edit, "file.open", file.clone());
    assert!(edit.view.fit.is_empty() && !edit.view.single_column);
    assert!((edit.view.zoom - 0.8).abs() < 1e-6);
    cmd(&mut edit, "view.vertical");
    cmd(&mut edit, "view.zoom100");
    assert!(edit.view.single_column);
    cmd(&mut edit, "file.save");
    cmd(&mut edit, "file.closeDocument");
    cmd(&mut edit, "view.vertical");
    value(&mut edit, "view.zoom", json!(40));
    assert!(edit.view.single_column && (edit.view.zoom - 0.4).abs() < 1e-6);
    run(&mut edit, "file.open", file);
    assert!(edit.doc.settings.zoom.is_none());
    assert!((edit.view.zoom - 1.).abs() < 1e-6 && !edit.view.single_column);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn read_mode_reflows_by_viewport_text_size_and_spacing_without_affecting_print_layout() {
    let mut edit = doc(&"Daily readings and historical notes. ".repeat(240));
    let (before, dirty) = (edit.doc.clone(), edit.dirty);
    let print = edit.export_layout();
    cmd(&mut edit, "view.readMode");
    assert!(edit.view.read_mode);
    edit.view.read_width = 245.;
    edit.view.read_height = 425.;
    let layout = edit.layout();
    assert!(layout.pages.len() > print.pages.len());
    assert!(layout.pages.iter().all(|p| p.w == 245. && p.h == 425.));
    edit.view.read_height = 265.;
    assert!(edit.layout().pages.len() > layout.pages.len());
    edit.view.read_width = 305.;
    assert_eq!(edit.layout().pages[0].w, 305.);
    let encoded = serde_json::to_value(&edit.view).unwrap();
    for key in ["readWidth", "readHeight"] {
        assert!(encoded.get(key).is_none());
    }
    let default: crate::ViewState = serde_json::from_value(encoded).unwrap();
    assert_eq!((default.read_width, default.read_height), (300., 500.));

    value(&mut edit, "view.readColumnWidth", json!("page"));
    value(&mut edit, "view.readTextSize", json!(125));
    let compact = edit.layout().pages.len();
    value(&mut edit, "view.readLineSpacing", json!(2.));
    assert_eq!((edit.view.read_column_width, edit.view.read_zoom, edit.view.read_line_spacing), (Some(612.), 1.25, Some(2.)));
    assert!(edit.layout().pages.len() > compact);
    let encoded = serde_json::to_value(&edit.view).unwrap();
    for (id, setting, key) in [
        ("view.readTextSize", json!(-11), "readZoom"),
        ("view.readLineSpacing", json!(0.01), "readLineSpacing"),
        ("view.readColumnWidth", json!("oversize"), "readColumnWidth"),
    ] {
        assert!(edit.run(id, &json!({"value":setting})).is_err());
        assert!(encoded.get(key).is_none());
    }
    cmd(&mut edit, "view.printLayout");
    assert!(!edit.view.read_mode);
    assert_eq!(edit.layout().pages[0].w, print.pages[0].w);
    assert_eq!(edit.export_layout().pages.len(), print.pages.len());
    assert_eq!((edit.doc.clone(), edit.dirty), (before, dirty));
    cmd(&mut edit, "view.readMode");
    assert_eq!((edit.view.read_column_width, edit.view.read_zoom, edit.view.read_line_spacing), (None, 1., None));
}

#[test]
fn reading_page_color_follows_preferences_across_modes_and_document_switches() {
    use crate::cmd::view::ReadPageColor as Color;
    let mut edit = s();
    let before = (edit.doc.clone(), edit.dirty);
    cmd(&mut edit, "view.readMode");
    assert_eq!(edit.view.read_page_color, Color::None);
    for (name, state) in [("sepia", Color::Sepia), ("inverse", Color::Inverse)] {
        assert_eq!(value(&mut edit, "view.readPageColor", json!(name))["pageColor"], name);
        assert_eq!((edit.view.read_page_color, edit.prefs.read_page_color), (state, state));
    }
    for bad in [json!({"value":"black"}), json!({"value":2}), json!({})] {
        assert!(edit.run("view.readPageColor", &bad).is_err());
        assert_eq!((edit.view.read_page_color, edit.prefs.read_page_color), (Color::Inverse, Color::Inverse));
    }
    assert!(serde_json::to_value(&edit.view).unwrap().get("readPageColor").is_none());
    assert_eq!((edit.doc.clone(), edit.dirty), before);
    value(&mut edit, "view.readTextSize", json!(150));
    cmd(&mut edit, "view.printLayout");
    cmd(&mut edit, "view.readMode");
    assert_eq!((edit.view.read_page_color, edit.view.read_zoom), (Color::Inverse, 1.));

    let mut edit = s();
    edit.prefs.read_page_color = Color::Sepia;
    cmd(&mut edit, "view.readMode");
    assert_eq!(edit.view.read_page_color, Color::Sepia);
    let initial = edit.document_id();
    edit.view.read_page_color = Color::None;
    cmd(&mut edit, "file.new");
    assert_eq!(edit.view.read_page_color, Color::Sepia);
    value(&mut edit, "view.readPageColor", json!("inverse"));
    edit.activate(initial).unwrap();
    assert_eq!(edit.view.read_page_color, Color::Inverse);
    edit.view.read_page_color = Color::None;
    run(&mut edit, "file.open", json!({"path":"blank.docx","data":""}));
    assert_eq!(edit.view.read_page_color, Color::Inverse);
    edit.view.read_page_color = Color::None;
    edit.set_document(Document::new());
    assert_eq!(edit.view.read_page_color, Color::Inverse);
}

#[test]
fn numeral_view_settings_propagate_to_layout_pdf_and_png_without_rewriting_text() {
    let mut edit = doc("Inventory 2025");
    edit.doc.core.created = "2024-02-13T00:00:00Z".into();
    assert_eq!(edit.view.numeral, NumeralMode::Arabic);
    let glyphs = |edit: &Session| {
        edit.export_layout()
            .pages
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                Placed::Lines { para, .. } => Some(&para.glyphs),
                _ => None,
            })
            .flatten()
            .map(|glyph| glyph.gid)
            .collect::<Vec<_>>()
    };
    let render = |edit: &Session, name: &str| crate::io::save_bytes_opts(name, &edit.doc, &cmd::file::export_options(edit, &json!({}))).unwrap();
    let baseline = glyphs(&edit);
    let files = [render(&edit, "sheet.pdf"), render(&edit, "sheet.png")];
    assert!(!baseline.is_empty());
    assert_eq!(render(&edit, "sheet.pdf"), files[0]);

    assert_eq!(value(&mut edit, "view.numeral", json!("hindi"))["value"], "hindi");
    assert_eq!(edit.view.numeral, NumeralMode::Hindi);
    assert_eq!(cmd(&mut edit, "view.numeral")["value"], "hindi");
    assert_eq!(cmd::file::export_options(&edit, &json!({})).numeral, NumeralMode::Hindi);
    assert_ne!(glyphs(&edit), baseline);
    for (i, name) in ["sheet.pdf", "sheet.png"].into_iter().enumerate() {
        assert_ne!(render(&edit, name), files[i]);
    }
    value(&mut edit, "view.numeral", json!("CONTEXT"));
    assert_eq!(edit.view.numeral, NumeralMode::Context);
    for invalid in [json!("western"), json!(5), json!(["hindi"])] {
        assert!(edit.run("view.numeral", &json!({"value":invalid})).is_err());
        assert_eq!(edit.view.numeral, NumeralMode::Context);
    }
    value(&mut edit, "view.numeral", json!("hindi"));
    let _ = edit.layout();
    assert_eq!(text(&edit), "Inventory 2025");
}

#[test]
fn comment_dates_are_between_clock_readings_taken_around_the_command() {
    let start = cmd::now_unix();
    assert!(start > 1_760_000_000);
    let mut edit = doc("Updated");
    run(&mut edit, "select.text", json!({"text":"Updated"}));
    run(&mut edit, "review.newComment", json!({"text":"Confirm the date"}));
    let now = cmd::now_unix();
    let data = cmd(&mut edit, "review.comments");
    let timestamp = data[0]["date"].as_str().unwrap();
    assert!(timestamp >= cmd::iso_from_unix_secs(start).as_str());
    assert!(timestamp <= cmd::iso_from_unix_secs(now).as_str());
}
