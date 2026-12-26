// Synthetic Czech dictionary for proofing and dictionary-folder tests.

use serde_json::json;
use skaf_docs_model::props::BorderStyle;
use skaf_docs_model::{Pos, StoryRef};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{Session, cmd};

mod bidi;
mod caret_contract;
mod chart_edit_contract;
mod clipboard_contract;
mod clipboard_history;
mod column_contract;
mod command_limits_contract;
mod czech_test_dict;
mod document_contracts;
mod documents;
mod file_read_contract;
mod file_workflow_contract;
mod find_apostrophes;
mod find_paragraphs;
mod find_refresh;
mod fit_one_page;
mod font_sizes;
mod fonts;
mod format_contract;
mod format_painter;
mod history_replay;
mod home_borders_cells;
mod ime_noop;
mod ink_contract;
mod linked_styles;
mod markup_navigation_contract;
mod merge_paste_contract;
mod normal_template;
mod page_format_contract;
mod page_number_formats_in_lists;
mod page_sections_contract;
mod para_tools;
mod paragraph_sort;
mod paste_line_breaks;
mod paste_payloads;
mod paste_table_in_cell;
mod preview_contract;
mod print_markup_contract;
mod review_metadata_contract;
mod revision_checks;
mod save_protection_contract;
mod search_commands;
mod similar;
mod startup_options;
mod style_commands_contract;
mod style_tracking_contract;
mod table_layout_contract;
mod table_properties_contract;
mod table_selection_contract;
mod table_sort;
mod table_structure;
mod table_styles_contract;
mod textbox_contract;
mod toc_refresh_contract;
mod tracked_forward_contract;
mod tracked_marks_contract;
mod typing;
mod unbold_pasted;
mod view_contract;
mod wordart;

fn s() -> Session {
    editor("")
}

fn editor(initial: &str) -> Session {
    let document = skaf_docs_model::Document::from_text(initial);
    Session::new(document)
}

fn run(edit: &mut Session, command: &str, input: serde_json::Value) -> serde_json::Value {
    match edit.run(command, &input) {
        Ok(value) => value,
        Err(error) => panic!("Command {command} failed: {error}"),
    }
}

pub(crate) fn text(editor: &Session) -> String {
    body_text(&editor.doc)
}

fn body_text(document: &skaf_docs_model::Document) -> String {
    document.plain_text(StoryRef::Body)
}

fn select(edit: &mut Session, (start, offset): (usize, usize), (end, extent): (usize, usize)) {
    run(edit, "select.range", json!({"anchor": Pos::body(start, offset), "focus": Pos::body(end, extent)}));
}

fn bold_at(edit: &Session, row: usize, offset: usize) -> bool {
    edit.doc.para_at(&Pos::body(row, offset)).is_some_and(|para| para.props_of_char(offset).bold == Some(true))
}

fn table_from(input: &str) -> Session {
    let mut edit = Session::new(skaf_docs_model::Document::from_text(input));
    edit.set_selection(crate::Selection::new(edit.doc.start_of(StoryRef::Body), edit.doc.end_of(StoryRef::Body)));
    run(&mut edit, "table.fromText", json!({}));
    edit
}

fn table_texts(edit: &Session) -> Vec<Vec<String>> {
    let grid = edit.doc.body.iter().filter_map(|b| b.as_table()).next().expect("body table");
    let mut output = Vec::with_capacity(grid.rows.len());
    for row in &grid.rows {
        let mut cells = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            let mut value = String::new();
            for block in &cell.blocks {
                if let Some(line) = block.as_para() {
                    value.push_str(&line.text);
                }
            }
            cells.push(value);
        }
        output.push(cells);
    }
    output
}

fn body_texts(s: &Session) -> Vec<&str> {
    s.doc.body.iter().filter_map(|block| Some(block.as_para()?.text.as_str())).collect()
}

fn style_xml(id: &str, label: &str, paragraph: &str, characters: &str) -> String {
    let mut entry = format!(r#"<w:style w:styleId="{id}" w:type="paragraph"><w:name w:val="{label}"/><w:basedOn w:val="Normal"/>"#);
    for (tag, value) in [("pPr", paragraph), ("rPr", characters)] {
        use std::fmt::Write;
        write!(entry, "<w:{tag}>{value}</w:{tag}>").unwrap();
    }
    entry.push_str("</w:style>");
    entry
}

fn docx_with_styles(body: &str, styles: &str) -> Vec<u8> {
    use skaf_docs_archive::{Compression, Writer};
    const SCHEMA: &str = "http://schemas.openxmlformats.org";
    let relationships = |kind: &str, target: &str| {
        format!(
            r#"<Relationships xmlns="{SCHEMA}/package/2006/relationships"><Relationship Id="rIdFixture" Target="{target}" Type="{SCHEMA}/officeDocument/2006/relationships/{kind}"/></Relationships>"#
        )
    };
    let element = |tag: &str, inner: &str| format!(r#"<w:{tag} xmlns:w="{SCHEMA}/wordprocessingml/2006/main">{inner}</w:{tag}>"#);
    let default_style = r#"<w:style w:styleId="Normal" w:type="paragraph" w:default="1"><w:name w:val="Normal"/></w:style>"#;
    let mut package = Writer::new();
    for (part, xml) in [
        ("_rels/.rels", relationships("officeDocument", "word/document.xml")),
        ("word/document.xml", element("document", &format!("<w:body>{body}</w:body>"))),
        ("word/_rels/document.xml.rels", relationships("styles", "styles.xml")),
        ("word/styles.xml", element("styles", &format!("{default_style}{styles}"))),
    ] {
        package.add(part, xml.as_bytes(), Compression::Deflated).unwrap();
    }
    package.finish().unwrap()
}

fn caught_panic(registry: &crate::Registry, response: &Result<serde_json::Value, crate::CmdError>) -> bool {
    let Err(crate::CmdError::Failed(message)) = response else { return false };
    let name = message.split(" panicked: ").next().filter(|name| name.len() < message.len());
    name.is_some_and(|name| registry.get(name).is_some())
}

#[cfg(not(target_arch = "wasm32"))]
fn scratch_dir(label: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let since_epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let folder = std::env::temp_dir().join(format!("skaf-engine-{label}-{}-{since_epoch}-{serial}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    folder
}

pub(crate) fn tiny_png() -> Vec<u8> {
    let pixel = image::Rgba([200, 30, 30, 255]);
    let image = image::DynamicImage::ImageRgba8(image::ImageBuffer::from_pixel(2, 2, pixel));
    skaf_docs_geom::picture::encode_format(&image, image::ImageFormat::Png).unwrap()
}

fn para_style(edit: &Session, row: usize) -> Option<String> {
    let lines = edit.doc.body.get(row)?.as_para()?;
    lines.props.style.clone()
}

fn column_doc() -> Session {
    let rows = ["abcdef"; 3];
    Session::new(skaf_docs_model::Document::from_text(&rows.join("\n")))
}

fn block(edit: &mut Session) {
    let report = run(edit, "select.column", json!({"anchor": Pos::body(0, 2), "focus": Pos::body(2, 4)}));
    assert_eq!(report["rows"], json!(vec!["cd"; 3]));
}

use crate::custom_dict::dict_test_lock as dictionaries_turn;
