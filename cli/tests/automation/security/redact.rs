use crate::support::script_results;
use lopdf::Document;
use serde_json::json;

#[test]
fn redaction_rewrites_content_and_discards_private_metadata() {
    let image = redacted_page();
    for x in 30..130 {
        assert!(image.get_pixel(x, 55)[0] < 10, "gap at {x}")
    }
}

#[test]
fn candidate_mask_includes_the_right_edge_of_the_text() {
    // The reference stops just before this column at 72 dpi.
    assert!(redacted_page().get_pixel(130, 55)[0] < 10);
}

fn redacted_page() -> image::RgbImage {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let result = script_results(
        root,
        json!([
          {"tool":"doc_create","args":{"from":"blank","width":260,"height":140}},
          {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Confidential","at":[25,42],"size":20}},
          {"tool":"doc_set_info","args":{"doc":1,"key":"Title","value":"Confidential"}},
          {"tool":"redact_mark","args":{"doc":1,"page":1,"rect":[20,35,200,80]}},
          {"tool":"redact_clear","args":{"doc":1}},
          {"tool":"redact_mark","args":{"doc":1,"find":"Confidential"}},
          {"tool":"redact_apply","args":{"doc":1}},
          {"tool":"doc_save","args":{"doc":1,"path":"public.pdf","full":true}},
          {"tool":"doc_open","args":{"path":"public.pdf"}},
          {"tool":"page_render","args":{"doc":2,"page":1,"dpi":72},"out":"clean.png"}
        ]),
        true,
    );
    assert_eq!(result[3]["marked"], 1);
    assert_eq!(result[5]["marks_pending"], 1);
    assert_eq!(result[6]["applied"], 1);
    let pdf = Document::load(root.join("public.pdf")).unwrap();
    assert!(!pdf.trailer.has(b"Prev"));
    assert!(!pdf.extract_text(&[1]).unwrap().contains("Confidential"));
    for v in pdf.objects.values() {
        if let Ok(s) = v.as_stream() {
            let bytes = s.get_plain_content().unwrap();
            assert!(!bytes.windows(12).any(|s| s == b"Confidential"));
        }
        assert!(!v.as_dict().is_ok_and(|d| {
            d.get(b"Title")
                .and_then(lopdf::decode_text_string)
                .is_ok_and(|s| s == "Confidential")
        }));
    }
    image::open(root.join("clean.png")).unwrap().to_rgb8()
}
#[test]
fn candidate_undo_followed_by_edit_cannot_overwrite_a_clean_export() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    script_results(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":160,"height":90}},
            {"tool":"page_add_text","args":{"doc":1,"page":1,"text":"Sensitive","at":[10,20]}},
            {"tool":"redact_mark","args":{"doc":1,"whole_pages":true}},
            {"tool":"redact_apply","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"clean.pdf","full":true}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"doc_set_info","args":{"doc":1,"key":"Author","value":"Reviewer"}},
            {"tool":"doc_save","args":{"doc":1,"full":true}}
        ]),
        false,
    );
    let pdf = Document::load(root.join("clean.pdf")).unwrap();
    assert!(!pdf.extract_text(&[1]).unwrap().contains("Sensitive"));
}
