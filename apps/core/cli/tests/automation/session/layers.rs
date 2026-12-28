use crate::support::script_results;
use lopdf::{Document, Object, Stream, dictionary, text_string};
use serde_json::json;

#[test]
fn layer_visibility_affects_pixels_without_modifying_the_source() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let mut pdf = Document::with_version("1.7");
    let tree = pdf.new_object_id();
    let group = pdf.add_object(dictionary! {"Type"=>"OCG","Name"=>text_string("Shading")});
    let stream = pdf.add_object(Stream::new(
        dictionary! {},
        b"/OC /Tone BDC 0 0 0 rg 10 10 60 60 re f EMC".to_vec(),
    ));
    let link=pdf.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"Link","Rect"=>vec![10.into(),10.into(),25.into(),25.into()],
        "A"=>dictionary!{"S"=>"JavaScript","JS"=>text_string("console.println('Link confirmed');")}});
    let page=pdf.add_object(dictionary!{"Type"=>"Page","Parent"=>tree,"MediaBox"=>vec![0.into(),0.into(),80.into(),80.into()],
        "Resources"=>dictionary!{"Properties"=>dictionary!{"Tone"=>group}},"Contents"=>stream,"Annots"=>vec![link.into()]});
    pdf.objects.insert(
        tree,
        Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}),
    );
    let catalog=pdf.add_object(dictionary!{"Type"=>"Catalog","Pages"=>tree,"OCProperties"=>dictionary!{
        "OCGs"=>vec![group.into()],"D"=>dictionary!{"Order"=>vec![group.into()],"ON"=>vec![group.into()]}}});
    pdf.trailer.set("Root", catalog);
    pdf.save(root.join("tints.pdf")).unwrap();
    let before = std::fs::read(root.join("tints.pdf")).unwrap();
    let steps = script_results(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"tints.pdf"}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"on.png"},
            {"tool":"layer_set","args":{"doc":1,"layer":"Shading","visible":false}},
            {"tool":"page_render","args":{"doc":1,"page":1,"dpi":72},"out":"off.png"},
            {"tool":"doc_list","args":{}},
            {"tool":"js_enabled","args":{"enabled":true}},
            {"tool":"link_run_javascript","args":{"doc":1,"page":1,"index":1}}
        ]),
        true,
    );
    assert_eq!(steps[2]["layers"][0]["visible"], false);
    assert_eq!(steps[4]["documents"][0]["dirty"], false);
    assert_eq!(steps[6]["console"], json!(["Link confirmed"]));
    let sample = |name: &str| {
        image::open(root.join(name))
            .unwrap()
            .to_rgb8()
            .get_pixel(40, 40)
            .0
    };
    assert_eq!(sample("on.png"), [0; 3]);
    assert_eq!(sample("off.png"), [255; 3]);
    assert_eq!(std::fs::read(root.join("tints.pdf")).unwrap(), before);
}
