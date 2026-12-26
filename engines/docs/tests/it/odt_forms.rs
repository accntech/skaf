use super::odt_objects::{fixture, part, roundtrip};
use skaf_docs_engine::io;
use skaf_docs_model::{Document, InlineObject, control::ControlKind};

fn check(doc: &Document) {
    let mut controls = Vec::new();
    for p in doc.body.iter().filter_map(|b| b.as_para()) {
        for obj in &p.objects {
            if let InlineObject::ControlStart { control } = obj {
                if let ControlKind::DropDown { items, .. } = &control.kind {
                    assert_eq!(items.len(), 3);
                }
                controls.push(control.kind.name());
            }
        }
    }
    assert_eq!(controls, ["dropDown", "checkBox"]);
}
#[test]
fn form_declarations_bind_to_their_drawings_across_both_formats() {
    let options = ["Depot", "Workshop", "Office"]
        .map(|label| format!("<form:option form:label='{label}' form:current-selected='{}'/>", label == "Workshop"))
        .join("");
    let declarations = format!(
        "<office:forms><form:form form:name='Dispatch'><form:checkbox form:id='accepted' form:name='Accept' form:current-state='unchecked'/><form:listbox form:id='site' form:name='Site' form:dropdown='true'>{options}</form:listbox></form:form></office:forms>"
    );
    let html = format!("{declarations}<text:p>Site <draw:control draw:control='site'/> / <draw:control draw:control='accepted'/></text:p>");
    let opened = io::open_bytes("dispatch.odt", &fixture(&html, "", &[])).expect("ODT form");
    check(&opened);
    assert_eq!(
        opened.body.iter().filter_map(|b| b.as_para()).map(|p| p.text.replace(skaf_docs_model::para::OBJ, "")).collect::<String>(),
        "Site Workshop / ☐"
    );
    let bytes = io::save_bytes("dispatch.docx", &opened).expect("DOCX form");
    let main = part(&bytes, "word/document.xml");
    for tag in ["<w:dropDownList", "w14:checkbox"] {
        assert!(main.contains(tag), "{tag}");
    }
    let word = io::open_bytes("dispatch.docx", &bytes).expect("read DOCX");
    check(&word);
    check(&roundtrip("dispatch.odt", &word));
}
