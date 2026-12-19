use crate::support::{FixtureDirectory, one_page_pdf};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn text_script(steps: Value, mono: bool) -> (Value, FixtureDirectory) {
    let dir = FixtureDirectory::new();
    let mut pdf = one_page_pdf();
    if mono {
        let start = pdf
            .windows(b"Helvetica".len())
            .position(|window| window == b"Helvetica")
            .unwrap();
        pdf[start..start + 9].copy_from_slice(b"Courier  ");
    }
    fs::write(dir.path().join("sample.pdf"), pdf).unwrap();
    let mut script = vec![json!({"tool":"doc_open","args":{"path":"sample.pdf"}})];
    script.extend(steps.as_array().unwrap().iter().cloned());
    fs::write(dir.path().join("steps.json"), json!(script).to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .current_dir(dir.path())
        .args(["run", "--script", "steps.json", "--report"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (serde_json::from_slice(&output.stdout).unwrap(), dir)
}

#[test]
fn extracts_and_counts_text_in_the_same_document_session() {
    let (report, _) = text_script(
        json!([
            {"tool":"text_extract","args":{"doc":1,"pages":[1,1]}},
            {"tool":"text_word_count","args":{"doc":1,"pages":[1,1]}},
            {"tool":"text_styles","args":{"doc":1}}
        ]),
        false,
    );
    let pages = &report["steps"][1]["result"][0]["pages"];
    assert_eq!(pages.as_array().unwrap().len(), 2);
    assert_eq!(pages[0]["text"], "Independent sample");
    assert_eq!(pages[1]["text"], pages[0]["text"]);
    let counts = &report["steps"][2]["result"][0];
    assert_eq!(counts["pages"].as_array().unwrap().len(), 1);
    assert_eq!(
        counts["total"],
        json!({"words":2,"characters":18,"characters_without_spaces":17})
    );
    assert_eq!(
        report["steps"][3]["result"][0]["styles"][0]["font"],
        "Helvetica"
    );
}

#[test]
fn searches_courier_with_rectangle_and_continuation() {
    let (report, _) = text_script(
        json!([
            {"tool":"text_find","args":{"doc":1,"query":"SAMPLE","limit":1,"stop_at_limit":true}},
            {"tool":"text_extract","args":{"doc":1,"rect":[101,0,180,72],"format":"html"}},
            {"tool":"text_lines","args":{"doc":1,"page":1}}
        ]),
        true,
    );
    let hit = &report["steps"][1]["result"][0];
    assert_eq!(hit["matches"][0]["text"], "sample");
    assert_eq!(hit["next"], json!({"start_page":1,"skip":1}));
    assert_eq!(hit["complete"], false);
    let actual = hit["matches"][0]["rects"][0].as_array().unwrap();
    for (actual, expected) in actual.iter().zip([104.4, 26.4, 147.6, 38.4]) {
        assert!(
            (actual.as_f64().unwrap() - expected).abs() < 0.1,
            "{actual} vs {expected}"
        );
    }
    let page = &report["steps"][2]["result"][0]["pages"][0];
    assert_eq!(page["text"], "sample");
    assert!(
        page["html"]
            .as_str()
            .unwrap()
            .contains("font-family:'Courier'")
    );
    let line = &report["steps"][3]["result"][0]["lines"][0];
    assert_eq!(line["font"], "Courier");
    assert_eq!(line["text"], "Independent sample");
}

#[test]
fn text_paragraph_listing_matches_page_render_numbering() {
    let (report, _) = text_script(
        json!([
            {"tool":"text_paragraphs","args":{"doc":1,"page":1}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72,"hide_text_block":1}},
            {"tool":"text_extract","args":{"doc":1,"pages":[1]}}
        ]),
        true,
    );
    let paragraph = &report["steps"][1]["result"][0]["paragraphs"][0];
    assert_eq!(paragraph["paragraph"], 1);
    assert_eq!(paragraph["text"], "Independent sample");
    let full = &report["steps"][2]["result"][0];
    let hidden = &report["steps"][3]["result"][0];
    assert_eq!(full["width"], hidden["width"]);
    assert_eq!(full["height"], hidden["height"]);
    assert!(full["bytes"].as_u64().unwrap() > hidden["bytes"].as_u64().unwrap());
    assert_eq!(
        report["steps"][4]["result"][0]["pages"][0]["text"],
        "Independent sample"
    );
}

#[test]
fn identifies_source_styles_and_exports_repeated_page_text() {
    let (report, directory) = text_script(
        json!([
            {"tool":"text_styles","args":{"doc":1}},
            {"tool":"doc_export_text","args":{"doc":1,"path":"selection.txt","pages":[1,1]}}
        ]),
        true,
    );
    let style = &report["steps"][1]["result"][0]["styles"][0];
    assert_eq!(style["font"], "Courier");
    assert_eq!(style["lines"], 1);
    assert_eq!(style["pages"], 1);
    assert_eq!(style["sample"], "Independent sample");
    let export = &report["steps"][2]["result"][0];
    assert_eq!(export["path"], "selection.txt");
    assert_eq!(export["pages"], 2);
    let text = fs::read(directory.path().join("selection.txt")).unwrap();
    assert_eq!(text, b"Independent sample\n\x0cIndependent sample\n");
    assert_eq!(export["bytes"], text.len());
}
