use serde_json::{Value, json};

use super::{preview, printers, scripts};
use crate::automation::{
    actions, analysis, annotations, commands, content, document, forms, ocr, output, pages,
    security,
};

pub(super) fn tools() -> Vec<Value> {
    let document_id = json!({"type":"integer","minimum":1});
    let path = json!({"type":"string"});
    let boolean = json!({"type":"boolean"});
    let mut registry = vec![
        tool(
            "doc_open",
            "Open a local PDF in the script session.",
            false,
            Some("file.open"),
            &["path"],
            json!({"path":path,"password":{"type":"string"}}),
        ),
        tool(
            "doc_list",
            "List the documents open in the script session.",
            true,
            None,
            &[],
            json!({}),
        ),
        tool(
            "doc_initial_view",
            "Read or change the page, zoom, layout and viewer options used on opening.",
            false,
            None,
            &["doc"],
            document::view::schema(),
        ),
        tool(
            "doc_info",
            "Describe a document and its selected page geometry.",
            true,
            Some("file.properties"),
            &["doc"],
            json!({"doc":document_id,
                "box_pages":{"type":"array","minItems":1,"items":document_id}}),
        ),
        tool(
            "doc_inspect",
            "Inspect one open document or all documents in the session.",
            true,
            None,
            &[],
            json!({"doc":document_id}),
        ),
        tool(
            "doc_set_info",
            "Change a PDF information entry. An empty value removes it.",
            false,
            None,
            &["doc", "key", "value"],
            json!({"doc":document_id,"key":{"type":"string"},"value":{"type":"string"}}),
        ),
        tool(
            "doc_create",
            "Create a PDF from blank pages, text, or images.",
            false,
            None,
            &["from"],
            document::create::schema(),
        ),
        tool(
            "doc_close",
            "Close one document and optionally discard its unsaved changes.",
            false,
            Some("file.close"),
            &["doc"],
            json!({"doc":document_id,"discard_changes":boolean}),
        ),
        tool(
            "page_rotate",
            "Rotate pages selected by page number, orientation, or parity.",
            false,
            Some("page.rotate"),
            &["doc", "degrees"],
            json!({"doc":document_id,"pages":{"type":"array","minItems":1,"items":document_id},
                "degrees":{"type":"integer"},"subset":{"type":"string","enum":["all","even","odd"]},
                "orientation":{"type":"string","enum":["all","landscape","portrait"]}}),
        ),
        tool(
            "page_render",
            "Render a page of an open PDF to PNG.",
            true,
            None,
            &["doc", "page"],
            json!({"doc":document_id,"page":document_id,"hide_text_block":document_id,"hide_added_text":document_id,
                "dpi":{"type":"number","minimum":1,"maximum":600}}),
        ),
        tool(
            "page_add_text",
            "Place text on an open PDF page.",
            false,
            Some("edit.text"),
            &["doc", "page", "text"],
            content::added_text::schema(),
        ),
        tool(
            "doc_rename",
            "Rename a saved document in its existing directory.",
            false,
            None,
            &["doc", "name"],
            json!({"doc":document_id,"name":path}),
        ),
        tool(
            "doc_export_images",
            "Render selected pages into an image directory.",
            false,
            Some("export.image"),
            &["doc", "folder"],
            output::export::schema(),
        ),
        tool(
            "doc_save",
            "Save the document at its current path or to a new file.",
            false,
            Some("file.save"),
            &["doc"],
            json!({"doc":document_id,"path":path,"full":boolean,"flatten_fill_sign":boolean}),
        ),
        tool(
            "doc_audit_redactions",
            "Inspect an open PDF for visible coverings over selectable text.",
            true,
            None,
            &["doc"],
            json!({"doc":document_id}),
        ),
        tool(
            "doc_reduce",
            "Write an optimized copy if it is smaller than the original.",
            false,
            Some("optimize.reduce"),
            &["doc", "path"],
            json!({"doc":document_id,"path":path}),
        ),
        tool(
            "doc_batch",
            "Convert, recognize or optimize sets of documents.",
            false,
            None,
            &["paths", "out_dir", "steps"],
            json!({
                "paths":{"type":"array","minItems":1,"maxItems":1000,"items":path},
                "out_dir":path,"steps":{"type":"array","minItems":1,"maxItems":3,"uniqueItems":true,
                    "items":{"type":"string","enum":["convert","ocr","optimize"]}},
                "recursive":boolean,"skip_text_pages":boolean,"stop_on_error":boolean,"dry_run":boolean,
                "dpi":{"type":"number","minimum":72,"maximum":600},
                "ppi":{"type":"number","minimum":9,"maximum":1600},
                "quality":{"type":"integer","minimum":1,"maximum":100},
                "language":{"type":"string"}}),
        ),
        tool(
            "edit_undo",
            "Reverse the most recent session edit.",
            false,
            Some("edit.undo"),
            &["doc"],
            json!({"doc":document_id}),
        ),
        tool(
            "edit_redo",
            "Reapply the most recently reversed session edit.",
            false,
            Some("edit.redo"),
            &["doc"],
            json!({"doc":document_id}),
        ),
    ];
    registry.extend(pages::navigation::tools());
    registry.extend(document::assembly::definitions());
    registry.extend(document::attachments::tools());
    registry.extend(pages::bookmarks::tools());
    registry.extend(annotations::measure::tools());
    registry.extend(content::images::tools());
    registry.extend(forms::tools());
    registry.extend(analysis::accessibility::tools());
    registry.extend(annotations::marks::tools());
    registry.extend(content::edit::tools());
    registry.push(tool(
        "ocr_models",
        "Inspect local OCR model manifests and verify their files.",
        true,
        Some("ocr.recognize"),
        &[],
        ocr::models::schema(),
    ));
    registry.extend(ocr::tools());
    registry.extend(analysis::compare::tools());
    registry.extend(actions::tools());
    registry.extend(printers::tools());
    registry.push(tool("fill_sign_date_format","Choose how to display dates for this signing session.",false,None,&[],json!({"format":{"type":"string","minLength":1,"maxLength":64},"language":{"type":"string"}})));
    registry.push(tool("doc_export_office","Export text to Word, HTML, Markdown or RTF, or create a slide for each rendered page.",false,Some("export.docx"),&["doc","path"],json!({"doc":document_id,"path":path,"html_mode":{"type":"string","default":"rich","enum":["rich","simple"]}})));
    registry.push(tool("layer_set","Change the session visibility of one layer or all layers sharing a name.",false,None,&["doc","layer","visible"],json!({"doc":document_id,"layer":{"type":["string","integer"]},"visible":{"type":"boolean"}})));
    registry.extend(preview::tools());
    registry.extend(security::signatures::tools());
    registry.push(output::print::tool());
    registry.extend(security::protection::tools());
    registry.extend(scripts::tools());
    registry.extend(content::fonts::tools());
    registry.extend(analysis::structure::tools());
    registry.extend(forms::data::tools());
    registry.extend(content::objects::tools());
    registry.extend(security::privacy::tools());
    registry.extend(forms::widgets::tools());
    registry.extend(output::press::tools());
    registry.extend(content::model_3d::tools());
    registry.extend(forms::flatten::tools());
    registry.extend(output::standards::tools());
    registry.extend(security::redact::tools());
    registry.extend(commands::definitions());
    registry.extend(annotations::comments::tools());
    registry.extend(pages::links::tools());
    registry.extend(pages::edit::tools());
    registry.extend(pages::properties::tools());
    registry.extend(document::revisions::tools());
    registry.extend(content::text::tools());
    registry
}

pub(super) fn tool(
    name: &str,
    description: &str,
    read_only: bool,
    command: Option<&str>,
    required: &[&str],
    properties: Value,
) -> Value {
    json!({"name":name,"description":description,"read_only":read_only,"command":command,"input_schema":{
        "type":"object","additionalProperties":false,"required":required,"properties":properties}})
}
