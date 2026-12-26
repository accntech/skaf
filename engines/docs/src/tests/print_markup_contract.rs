use super::*;
use serde_json::Value;
use skaf_docs_model::{Document, Rgb};

fn options(edit: &Session, args: &Value) -> crate::io::ExportOptions {
    cmd::file::export_options(edit, args)
}
fn export(edit: &Session, format: &str, args: &Value) -> Vec<u8> {
    crate::io::save_bytes_opts(&format!("output.{format}"), &edit.doc, &options(edit, args)).unwrap()
}
fn updated_document() -> Session {
    let mut edit = Session::new(Document::from_text("The report is ready on Monday."));
    edit.doc.core.created = "2026-02-01T00:00:00Z".into();
    run(&mut edit, "review.trackChanges", json!({"value":true}));
    run(&mut edit, "select.text", json!({"text":"Monday"}));
    run(&mut edit, "text.insert", json!({"text":"Tuesday"}));
    edit
}
fn tracking_colors(edit: &mut Session, custom: bool) {
    let (insert, deleted) = if custom { ("0000FF", "FF0000") } else { ("byAuthor", "byAuthor") };
    run(edit, "review.trackingOptions", json!({"insertColor":insert,"deleteColor":deleted}));
}

#[test]
fn marked_up_print_and_pdf_exports_use_the_requested_color_for_insertions_and_deletions() {
    let mut edit = updated_document();
    let markup = json!({"markup":true});
    let raw = json!({"markup":true,"compress":false});
    let print = |edit: &Session, args: &Value| edit.print_pdf(args).unwrap().0;
    let before = (export(&edit, "pdf", &markup), print(&edit, &markup));
    assert_eq!((export(&edit, "pdf", &markup), print(&edit, &markup)), before);
    let draw_ops = |data: Vec<u8>| {
        let decoded = String::from_utf8_lossy(&data);
        let ops: Vec<_> = decoded.split_ascii_whitespace().collect();
        [["0", "0", "1", "rg"], ["1", "0", "0", "rg"]].map(|color| ops.windows(4).any(|op| op == color))
    };
    assert_eq!(draw_ops(print(&edit, &raw)), [false, false]);
    tracking_colors(&mut edit, true);
    let revisions = options(&edit, &markup).revisions;
    assert_eq!((revisions.addition.color, revisions.deletion.color), (Some(Rgb(0, 0, 255)), Some(Rgb(255, 0, 0))));
    assert_ne!(export(&edit, "pdf", &markup), before.0);
    assert_ne!(print(&edit, &markup), before.1);
    assert_eq!(draw_ops(print(&edit, &raw)), [true, true]);
}

#[test]
fn image_exports_follow_revision_colors_and_the_hidden_deletion_policy() {
    let mut edit = updated_document();
    let args = json!({"markup":true});
    let render = |edit: &Session| crate::io_ext::render_png(&edit.doc, 0, 1., &options(edit, &args)).unwrap();
    let by_author = render(&edit);
    tracking_colors(&mut edit, true);
    let custom = render(&edit);
    assert_ne!(by_author, custom);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let folder = scratch_dir("markup-png");
        for (with_colors, pixels) in [(false, &by_author), (true, &custom)] {
            tracking_colors(&mut edit, with_colors);
            let path = folder.join(format!("markup-{with_colors}.png"));
            run(&mut edit, "file.exportPng", json!({"path":path.to_string_lossy(),"markup":true,"scale":1.}));
            assert_eq!(&std::fs::read(path).unwrap(), pixels);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
    run(&mut edit, "review.trackingOptions", json!({"deleteMark":"hidden"}));
    assert_ne!(render(&edit), custom);
}

#[test]
fn print_without_markup_excludes_the_space_occupied_by_deleted_paragraphs() {
    let rows: Vec<_> = (1..201).map(|i| format!("Entry {i}: Summary of conditions")).collect();
    let mut edit = Session::new(Document::from_text(&rows.join("\n")));
    run(&mut edit, "review.trackChanges", json!({"value":true}));
    run(&mut edit, "select.all", json!({}));
    run(&mut edit, "text.insert", json!({"text":"Consolidated record"}));
    for markup in [true, false] {
        let (bytes, plan) = edit.print_pdf(&json!({"markup":markup})).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        if markup {
            assert!(plan.chosen() > 1);
        } else {
            assert_eq!(plan.chosen(), 1);
        }
    }
}

#[test]
fn print_markup_includes_thread_context_in_all_supported_exports() {
    let mut edit = Session::new(Document::from_text("The results need confirmation."));
    edit.author = "Mina Reviewer".into();
    run(&mut edit, "select.text", json!({"text":"results"}));
    let id = run(&mut edit, "review.newComment", json!({"text":"Verify the figures"}))["id"].as_u64().unwrap();
    run(&mut edit, "review.reply", json!({"id":id,"text":"Checked"}));
    let defaults = json!({});
    let read = |edit: &Session, format: &str, args: &Value| String::from_utf8(export(edit, format, args)).unwrap();
    assert!(!options(&edit, &defaults).markup);
    for ext in ["html", "txt"] {
        assert!(!read(&edit, ext, &defaults).contains("Verify the figures"));
    }
    let before = export(&edit, "pdf", &defaults);
    assert_eq!(run(&mut edit, "file.printMarkup", json!({}))["value"], true);
    let html = read(&edit, "html", &defaults);
    for fragment in [r#"<section class="comments">"#, "Mina Reviewer", "<q>results</q>", "Checked"] {
        assert!(html.contains(fragment), "{fragment}");
    }
    assert!(html.find("Verify the figures").unwrap() < html.find("</body>").unwrap());
    let txt = read(&edit, "txt", &defaults);
    assert!(txt.contains("[1] Mina Reviewer on “results”: Verify the figures") && txt.contains("Checked"));
    let md = read(&edit, "md", &defaults);
    assert!(md.contains("## Comments") && md.contains("1. **Mina Reviewer**"));
    assert_ne!(export(&edit, "pdf", &defaults), before);
    assert!(!read(&edit, "html", &json!({"markup":false})).contains("Verify the figures"));
    edit.prefs.markup.comments = false;
    assert!(!read(&edit, "html", &defaults).contains("Verify the figures"));
    edit.prefs.markup.comments = true;
    assert_eq!(run(&mut edit, "file.printMarkup", json!({"value":false}))["value"], false);
    assert!(read(&edit, "html", &json!({"markup":true})).contains("Verify the figures"));

    #[cfg(not(target_arch = "wasm32"))]
    {
        let folder = scratch_dir("print-markup");
        let pdf = folder.join("output.pdf");
        let response = run(&mut edit, "file.exportPdf", json!({"path":pdf.to_string_lossy(),"markup":true}));
        assert_eq!(response["markup"], true);
        assert!(std::fs::read(pdf).unwrap().starts_with(b"%PDF-"));
        let png = folder.join("output.png");
        let width = |edit: &mut Session, markup: bool| {
            run(edit, "file.exportPng", json!({"path":png.to_string_lossy(),"markup":markup,"scale":1.0}))["width"].as_u64().unwrap()
        };
        assert!(width(&mut edit, true) > width(&mut edit, false) + 200);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
