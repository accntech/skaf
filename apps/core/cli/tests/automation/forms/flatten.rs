use std::{path::Path, process::Command};

use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};

fn run(dir: &Path, steps: Value) -> Vec<Value> {
    std::fs::write(dir.join("flatten.json"), steps.to_string()).unwrap();
    let result = Command::new(crate::support::program())
        .current_dir(dir)
        .args(["run", "--script", "flatten.json", "--report"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    report["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["result"][0].clone())
        .collect()
}

#[test]
fn flatten_selects_comments_or_fields_and_native_content_keeps_their_appearance() {
    let dir = tempfile::tempdir().unwrap();
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","rect":[20,70,180,100],"name":"Note"}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Note":"Entered information"}}},
            {"tool":"fill_sign_add","args":{"doc":1,"page":1,"type":"text","text":"Signed and read","at":[20,160]}},
            {"tool":"doc_flatten","args":{"doc":1,"comments":true,"fields":false}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"comment_list","args":{"doc":1}},
            {"tool":"doc_flatten","args":{"doc":1,"comments":false,"fields":true}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"flat.pdf","full":true}}
        ]),
    );
    assert_eq!(result[4]["undo"], "Flatten comments");
    assert_eq!(result[5]["fields"][0]["value"], "Entered information");
    assert_eq!(result[6]["count"], 0);
    assert_eq!(result[7]["undo"], "Flatten form fields");
    assert_eq!(result[8]["count"], 0);
    let saved = Document::load(dir.path().join("flat.pdf")).unwrap();
    assert_eq!(
        saved
            .get_page_annotations(saved.get_pages()[&1])
            .unwrap()
            .len(),
        0
    );
    let file = std::sync::Arc::new(std::fs::read(dir.path().join("flat.pdf")).unwrap());
    let inspect = hayro::hayro_syntax::Pdf::new(file).unwrap();
    let cache = hayro::RenderCache::new();
    let settings = hayro::RenderSettings {
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        ..Default::default()
    };
    let pixels = hayro::render(
        &inspect.pages()[0],
        &cache,
        &hayro::hayro_interpret::InterpreterSettings::default(),
        &settings,
    );
    let width = usize::from(pixels.width());
    for region in [70..100, 160..185] {
        let dark = region
            .flat_map(|y| (20..180).map(move |x| (y * width + x) * 4))
            .filter(|&p| pixels.data_as_u8_slice()[p] < 140)
            .count();
        assert!(
            dark > 10,
            "flattened appearance did not draw in its original region"
        );
    }
}

#[test]
fn xfa_conversion_preserves_matching_fallback_widgets_and_drops_packets() {
    let dir = tempfile::tempdir().unwrap();
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let page = pdf.new_object_id();
    let appearance = pdf.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form",
        "BBox"=>vec![0i64.into(),0.into(),100.into(),30.into()],"Resources"=>dictionary!{}},
        b"0.2 0.6 0.9 rg 0 0 100 30 re f".to_vec(),
    ));
    let widget=pdf.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"Widget","FT"=>"Tx",
        "T"=>Object::string_literal("Name"),"V"=>Object::string_literal("Ada"),"P"=>page,
        "Rect"=>vec![50i64.into(),670.into(),150.into(),700.into()],"AP"=>dictionary!{"N"=>appearance}});
    pdf.set_object(page,dictionary!{"Type"=>"Page","Parent"=>pages,"Annots"=>vec![Object::Reference(widget)],"MediaBox"=>vec![0i64.into(),0.into(),612.into(),792.into()]});
    pdf.set_object(
        pages,
        dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
    );
    let template=pdf.add_object(Stream::new(dictionary!{},br#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="Page"><field name="Name"/></subform></template>"#.to_vec()));
    let data=pdf.add_object(Stream::new(dictionary!{},br#"<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><Page><Name>Ada</Name></Page></xfa:data></xfa:datasets>"#.to_vec()));
    let acro=pdf.add_object(dictionary!{"Fields"=>vec![Object::Reference(widget)],"XFA"=>vec![Object::string_literal("template"),template.into(),Object::string_literal("datasets"),data.into()]});
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages,"AcroForm"=>acro});
    pdf.trailer.set("Root", catalog);
    pdf.save(dir.path().join("hybrid.pdf")).unwrap();
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"hybrid.pdf"}},
            {"tool":"xfa_to_static","args":{"doc":1}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"static.pdf","full":true}}
        ]),
    );
    assert_eq!(result[1]["undo"], "Convert to a static form");
    assert_eq!(result[2]["fields"][0]["value"], "Ada");
    let saved = Document::load(dir.path().join("static.pdf")).unwrap();
    let form = saved
        .catalog()
        .unwrap()
        .get_deref(b"AcroForm", &saved)
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(!form.has(b"XFA"));
    assert!(form.has(b"Fields"));
    assert_eq!(
        saved
            .get_page_annotations(saved.get_pages()[&1])
            .unwrap()
            .len(),
        1
    );
}

fn dynamic_text_fixture(path: &Path, flow: &str, packets: bool) {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let page=pdf.add_object(dictionary!{"Type"=>"Page","MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()],"Parent"=>pages});
    pdf.set_object(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![Object::Reference(page)]},
    );
    let packet = format!(
        r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/">
<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/">
<subform name="Letter" layout="{flow}">
<pageSet><pageArea name="Sheet"><contentArea x="36pt" y="40pt" w="540pt" h="700pt"/><medium short="612pt" long="792pt"/></pageArea></pageSet>
<field name="Contact" x="50pt" y="92pt" w="160pt" h="30pt"><ui><textEdit/></ui><value><text>Default contact</text></value></field>
<field name="Region" x="55pt" y="130pt" w="140pt" h="30pt"><ui><textEdit/></ui><value><text>Default region</text></value></field>
</subform></template>
<xfa:datasets xmlns:xfa="http://www.xfa.org/schema/xfa-data/1.0/"><xfa:data><Letter><Contact>Ada</Contact><Region>North</Region></Letter></xfa:data></xfa:datasets>
</xdp:xdp>"#
    );
    let xdp = if packets {
        let template = packet.find("<template").unwrap();
        let data = packet.find("<xfa:datasets").unwrap();
        let end = packet.find("</xdp:xdp>").unwrap();
        let mut items = Vec::<Object>::new();
        for (name, chunk) in [
            ("preamble", &packet[..template]),
            ("template", &packet[template..data]),
            ("datasets", &packet[data..end]),
            ("postamble", &packet[end..]),
        ] {
            let id = pdf.add_object(Stream::new(dictionary! {}, chunk.as_bytes().to_vec()));
            items.extend([Object::string_literal(name), id.into()])
        }
        Object::Array(items)
    } else {
        pdf.add_object(Stream::new(dictionary! {}, packet.into_bytes()))
            .into()
    };
    let fields = pdf.add_object(dictionary! {"Fields"=>Vec::<Object>::new(),"XFA"=>xdp});
    let catalog = pdf.add_object(
        dictionary! {"Type"=>"Catalog","Pages"=>pages,"AcroForm"=>fields,"NeedsRendering"=>true},
    );
    pdf.trailer.set("Root", catalog);
    pdf.save(path).unwrap();
}

fn saved_form(pdf: &Document) -> &lopdf::Dictionary {
    pdf.catalog()
        .unwrap()
        .get_deref(b"AcroForm", pdf)
        .unwrap()
        .as_dict()
        .unwrap()
}

#[test]
fn dynamic_xdp_values_survive_save_and_static_conversion() {
    let dir = tempfile::tempdir().unwrap();
    dynamic_text_fixture(&dir.path().join("dynamic.pdf"), "position", true);
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"dynamic.pdf"}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Contact":"Eli & Kim"}}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"edited-xdp.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"edited-xdp.pdf"}},
            {"tool":"form_fields","args":{"doc":2}},
            {"tool":"xfa_to_static","args":{"doc":2}},
            {"tool":"doc_save","args":{"doc":2,"path":"static.pdf","full":true}}
        ]),
    );
    let field = &result[1]["fields"][0];
    assert_eq!(field["name"], "Contact");
    assert_eq!(field["rect"], json!([86.0, 132.0, 246.0, 162.0]));
    assert_eq!(field["value"], "Ada");
    assert_eq!(result[4]["fields"][0]["value"], "Ada");
    assert_eq!(result[8]["fields"][0]["value"], "Eli & Kim");
    let edited = Document::load(dir.path().join("edited-xdp.pdf")).unwrap();
    let xfa = saved_form(&edited).get_deref(b"XFA", &edited).unwrap();
    let data_packet = xfa
        .as_array()
        .unwrap()
        .as_chunks::<2>()
        .0
        .iter()
        .find(|[name, _]| name.as_str().ok() == Some(b"datasets"))
        .unwrap();
    let xml = edited
        .dereference(&data_packet[1])
        .unwrap()
        .1
        .as_stream()
        .unwrap()
        .get_plain_content()
        .unwrap();
    assert!(
        String::from_utf8(xml)
            .unwrap()
            .contains("<Contact>Eli &amp; Kim</Contact>")
    );
    let static_pdf = Document::load(dir.path().join("static.pdf")).unwrap();
    assert!(!saved_form(&static_pdf).has(b"XFA"));
    assert!(!static_pdf.catalog().unwrap().has(b"NeedsRendering"));
    assert_eq!(
        static_pdf
            .get_page_annotations(static_pdf.get_pages()[&1])
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn dynamic_xdp_flows_fields_and_flattens_them_to_page_content() {
    let dir = tempfile::tempdir().unwrap();
    dynamic_text_fixture(&dir.path().join("flow.pdf"), "tb", false);
    let info = Command::new(crate::support::program())
        .current_dir(dir.path())
        .args(["info", "flow.pdf"])
        .output()
        .unwrap();
    assert!(
        info.status.success(),
        "{}",
        String::from_utf8_lossy(&info.stderr)
    );
    let info: Value = serde_json::from_slice(&info.stdout).unwrap();
    assert_eq!(info["xfa"], "dynamic");
    assert_eq!(
        info["xfa_layout"],
        json!({"fields":2,"pages":1,"warnings":[]})
    );
    assert_eq!(info["acroform_fields"], 0);
    assert_eq!(info["fields"], 2);
    let result = run(
        dir.path(),
        json!([
            {"tool":"doc_open","args":{"path":"flow.pdf"}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"doc_flatten","args":{"doc":1,"fields":true,"comments":false}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"flat-xdp.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"flow.pdf"}},
            {"tool":"doc_info","args":{"doc":2}}
        ]),
    );
    assert_eq!(
        result[1]["fields"][0]["rect"],
        json!([36.0, 40.0, 196.0, 70.0])
    );
    assert_eq!(
        result[1]["fields"][1]["rect"],
        json!([36.0, 70.0, 176.0, 100.0])
    );
    assert_eq!(result[3]["count"], 0);
    assert_eq!(result[6]["xfa_layout"], info["xfa_layout"]);
    let pdf = Document::load(dir.path().join("flat-xdp.pdf")).unwrap();
    assert!(!saved_form(&pdf).has(b"XFA"));
    assert_eq!(
        pdf.get_page_annotations(pdf.get_pages()[&1]).unwrap().len(),
        0
    );
    assert!(
        pdf.get_page_content(pdf.get_pages()[&1])
            .windows(2)
            .any(|bytes| bytes == b"Do")
    );
}
