//! Integration checks grouped by the format or editing contract they exercise.
mod content_controls;
mod comment_ids;
mod comment_anchors;
mod macro_packages;
mod three_column_headers;
mod date_fields;
mod ref_paragraph_numbers;

mod odt_objects;
mod odt_toc;
mod odt_charts;
mod odt_fields;
mod odt_password;
mod odt_forms;
mod recovery_format;

// These suites exercise native path handling.
#[cfg(not(target_arch = "wasm32"))]
mod safe_save;
#[cfg(not(target_arch = "wasm32"))]
mod odt_sections;
#[cfg(not(target_arch = "wasm32"))]
mod rtf_sections;

use serde_json::json;
use skaf_docs_engine::{Session, io};
use skaf_docs_model::{Document, StoryRef};

fn check_bold_range(file: &str, word: &str, source: &str) {
    let mut book = Session::new(Document::from_text(source));
    book.run("select.text", &json!({"text":word})).unwrap();
    book.run("format.bold", &json!({"value":true})).unwrap();
    let serialized = io::save_bytes(file, &book.doc).unwrap();
    let reopened = io::open_bytes(file, &serialized).unwrap();
    let mut lines = Vec::new();
    let mut marked = String::new();
    for id in reopened.para_paths(StoryRef::Body) {
        let line = reopened.para(StoryRef::Body, &id).unwrap();
        lines.push(line.text.as_str());
        for (range, style) in line.run_ranges() {
            if style.bold == Some(true) {
                marked.push_str(&line.text[range]);
            }
        }
    }
    assert_eq!(source, lines.join("\n"), "{file}");
    assert_eq!(word, marked, "{file}");
}

#[test]
fn unicode_selection_and_run_formatting_survive_document_roundtrips() {
    for file in ["words.odt", "words.docx"] {
        check_bold_range(file, "Příliš", "Příliš žluťoučký kůň\n日本語");
        check_bold_range(file, "mañana", "Μέρα mañana 終\nSecond line");
    }
}
