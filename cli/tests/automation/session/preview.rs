use crate::support::run_with_local_home;
use serde_json::json;

#[test]
fn viewing_preferences_and_preview_limits_do_not_modify_saved_pages() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let results = run_with_local_home(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank","width":320,"height":240}},
            {"tool":"doc_save","args":{"doc":1,"path":"white.pdf"}},
            {"tool":"view_reading_colors","args":{"doc":1,"mode":"custom","text":"#AABBCC","background":"#112233"}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"colors.png"},
            {"tool":"render_preview","args":{"max_side":80},"out":"small.png"},
            {"tool":"doc_list","args":{}},
            {"tool":"doc_open","args":{"path":"white.pdf"}},
            {"tool":"page_render","args":{"doc":2,"page":1,"dpi":72},"out":"saved.png"}
        ]),
    );
    assert_eq!(results[2]["text"], "#aabbcc");
    assert_eq!(results[5]["documents"][0]["dirty"], false);
    let sample = |path: &str| {
        image::open(root.join(path))
            .unwrap()
            .to_rgb8()
            .get_pixel(5, 5)
            .0
    };
    assert_eq!(sample("colors.png"), [17, 34, 51]);
    assert_eq!(sample("saved.png"), [255; 3]);
    assert_eq!(
        image::image_dimensions(root.join("small.png")).unwrap(),
        (80, 60)
    );
}
