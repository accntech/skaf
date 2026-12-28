mod data;
mod flatten;
mod widgets;

use std::path::Path;
use std::process::Command;

use crate::support::FixtureDirectory;
use lopdf::Document;
use serde_json::{Value, json};

fn run(directory: &Path, steps: Value, succeeds: bool) -> Value {
    std::fs::write(directory.join("form-steps.json"), steps.to_string()).unwrap();
    let output = Command::new(crate::support::program())
        .args([
            "run",
            "--root",
            ".",
            "--script",
            "form-steps.json",
            "--report",
        ])
        .current_dir(directory)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        succeeds,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn fills_and_resets_form_fields_and_preserves_values_after_reopening() {
    let directory = FixtureDirectory::new();
    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","rect":[45,50,185,75],"name":"Shipping"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"checkbox","rect":[50,85,70,105],"name":"Insured"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"combo","rect":[50,120,170,145],"name":"Courier","options":["Parcel","Freight"]}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"list","rect":[50,150,170,235],"name":"Services","options":["Signed","Tracked"],"multi_select":true}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Shipping":"Portland","Insured":true,"Courier":"Freight","Services":["Signed","Tracked"]}}},
            {"tool":"doc_save","args":{"doc":1,"path":"shipment.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"shipment.pdf"}},
            {"tool":"form_fields","args":{"doc":2}},
            {"tool":"form_reset","args":{"doc":2,"fields":["Shipping","Insured"]}},
            {"tool":"form_fields","args":{"doc":2}},
            {"tool":"edit_undo","args":{"doc":2}},
            {"tool":"form_fields","args":{"doc":2}},
            {"tool":"doc_info","args":{"doc":2}}
        ]),
        true,
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    let field = |step: usize, name: &str| {
        result(step)["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap()
    };
    assert_eq!(result(5)["filled"], 4);
    assert_eq!(result(8)["count"], 4);
    assert_eq!(field(8, "Shipping")["value"], "Portland");
    assert_eq!(
        field(8, "Shipping")["rect"],
        json!([45.0, 50.0, 185.0, 75.0])
    );
    assert_eq!(field(8, "Insured")["value"], true);
    assert_eq!(field(8, "Insured")["export_values"], json!(["Yes"]));
    assert_eq!(field(8, "Courier")["selected"], json!([2]));
    assert_eq!(field(8, "Services")["value"], json!(["Signed", "Tracked"]));
    assert_eq!(field(8, "Services")["selected"], json!([1, 2]));
    assert_eq!(field(10, "Shipping")["value"], Value::Null);
    assert_eq!(field(10, "Insured")["value"], false);
    assert_eq!(field(10, "Courier")["value"], "Freight");
    assert_eq!(field(12, "Shipping")["value"], "Portland");
    assert_eq!(field(13, "Shipping")["kind"], "Text");
    let pdf = Document::load(directory.path().join("shipment.pdf")).unwrap();
    let page = pdf.get_dictionary(pdf.get_pages()[&1]).unwrap();
    assert!(page.has(b"Annots"));
    assert!(pdf.catalog().unwrap().has(b"AcroForm"));
}

#[test]
fn copies_a_filled_field_moves_tab_order_and_deletes_the_copy() {
    let directory = FixtureDirectory::new();
    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","rect":[50,50,110,75],"name":"Contact"}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Contact":"Jamie"}}},
            {"tool":"form_copy_field","args":{"doc":1,"field":"Contact","page":1,"dx":30,"dy":50}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"form_tab_order","args":{"doc":1,"field":"Contact1","move":"earlier"}},
            {"tool":"form_tab_order","args":{"doc":1,"order":"row"}},
            {"tool":"form_calculation_order","args":{"doc":1}},
            {"tool":"form_calculation_order","args":{"doc":1,"order":[]}},
            {"tool":"form_delete_field","args":{"doc":1,"field":"Contact1"}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"form_fields","args":{"doc":1}}
        ]),
        true,
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert_eq!(result(2)["undo"], "Fill in Contact");
    assert_eq!(result(3)["field"], "Contact1");
    let copied = &result(4)["fields"][1];
    assert_eq!(copied["value"], "Jamie");
    assert_eq!(copied["rect"], json!([80.0, 100.0, 140.0, 125.0]));
    assert_eq!(result(5)["tab_order"], json!(["Contact1", "Contact"]));
    assert_eq!(result(6)["tab_order"], json!(["Contact", "Contact1"]));
    assert_eq!(result(6)["page_tabs"], json!(["row"]));
    assert_eq!(
        result(7),
        &json!({"calculation_order":[],"extra":[],"fields":[],"fixable":false})
    );
    assert_eq!(result(8)["calculation_order"], json!([]));
    assert_eq!(result(10)["count"], 1);
    assert_eq!(result(12)["count"], 2);
}

#[test]
fn reports_unknown_fields_in_a_fill_request() {
    let directory = FixtureDirectory::new();
    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","rect":[50,50,110,75],"name":"Contact"}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Contact":"Jamie","Unlisted":"value"}}}
        ]),
        false,
    );
    assert!(
        report["steps"][2]["error"]
            .as_str()
            .unwrap()
            .contains("Unlisted")
    );
}

#[test]
fn fills_a_nested_field_preserving_an_unrelated_page_annotation() {
    use crate::support::one_page_pdf;
    use lopdf::{Object, dictionary, text_string};

    let directory = FixtureDirectory::new();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let page = pdf.get_pages()[&1];
    let parent = pdf.new_object_id();
    let field = pdf.new_object_id();
    let widget = pdf.add_object(dictionary! {
        "Type"=>"Annot","Subtype"=>"Widget","Parent"=>field,"P"=>page,
        "Rect"=>vec![30.into(),40.into(),150.into(),65.into()],
    });
    let other = pdf.add_object(dictionary! {
        "Type"=>"Annot","Subtype"=>"Text","Contents"=>text_string("Retain this note"),
        "Rect"=>vec![50.into(),60.into(),70.into(),90.into()],
    });
    pdf.objects.insert(
        parent,
        dictionary! {"T"=>text_string("Dispatch"),"Kids"=>vec![Object::Reference(field)]}.into(),
    );
    pdf.objects.insert(
        field,
        dictionary! {"FT"=>"Tx","T"=>text_string("City"),"Parent"=>parent,
        "Kids"=>vec![Object::Reference(widget)]}
        .into(),
    );
    pdf.get_dictionary_mut(page).unwrap().set(
        "Annots",
        vec![Object::Reference(widget), Object::Reference(other)],
    );
    pdf.catalog_mut().unwrap().set(
        "AcroForm",
        dictionary! {"Fields"=>vec![Object::Reference(parent)]},
    );
    pdf.save(directory.path().join("nested.pdf")).unwrap();

    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_open","args":{"path":"nested.pdf"}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Dispatch.City":"Miami"}}},
            {"tool":"doc_save","args":{"doc":1,"path":"filled.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"filled.pdf"}},
            {"tool":"form_fields","args":{"doc":2}}
        ]),
        true,
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert_eq!(result(1)["fields"][0]["name"], "Dispatch.City");
    assert_eq!(result(5)["fields"][0]["value"], "Miami");
    let saved = Document::load(directory.path().join("filled.pdf")).unwrap();
    let page = saved.get_dictionary(saved.get_pages()[&1]).unwrap();
    let annots = saved
        .dereference(page.get(b"Annots").unwrap())
        .unwrap()
        .1
        .as_array()
        .unwrap();
    assert!(annots.iter().any(|item| {
        saved
            .dereference(item)
            .unwrap()
            .1
            .as_dict()
            .unwrap()
            .get(b"Subtype")
            .unwrap()
            .as_name()
            .unwrap()
            == b"Text"
    }));
}

#[test]
fn adds_a_table_and_updates_field_properties_as_one_edit() {
    let directory = FixtureDirectory::new();
    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"text","rect":[20,30,120,55],"name":"Item","multiline":true}},
            {"tool":"form_set_props","args":{"doc":1,"field":"Item","tooltip":"Enter item requested","name":"ItemDetail","required":true,"default":"Paper","max_length":25}},
            {"tool":"form_reset","args":{"doc":1}},
            {"tool":"form_add_field_table","args":{"doc":1,"page":1,"rect":[100,100,220,200],"rows":2,"columns":2,"names":["Item","Units"],"first_row":3,"widths":[2,1],"column_gap":15,"row_gap":10}},
            {"tool":"form_set_props","args":{"doc":1,"fields":["Units3","Units4"],"read_only":true}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"form_fields","args":{"doc":1}}
        ]),
        true,
    );
    let result = |step: usize| &report["steps"][step]["result"][0];
    assert_eq!(result(2)["field"], "ItemDetail");
    assert_eq!(result(2)["formulas_updated"], json!([]));
    assert_eq!(
        result(4)["fields"],
        json!(["Item3", "Units3", "Item4", "Units4"])
    );
    assert_eq!(result(5)["fields"], json!(["Units3", "Units4"]));
    let fields = &result(6)["fields"];
    assert_eq!(fields[0]["value"], "Paper");
    assert_eq!(fields[0]["tooltip"], "Enter item requested");
    assert_eq!(fields[0]["required"], true);
    assert_eq!(fields[0]["max_length"], 25);
    assert_eq!(fields[1]["rect"], json!([100.0, 100.0, 170.0, 145.0]));
    assert_eq!(fields[2]["rect"], json!([185.0, 100.0, 220.0, 145.0]));
    assert_eq!(fields[2]["read_only"], true);
    assert_eq!(result(8)["fields"][2]["read_only"], false);
}

#[test]
fn copies_and_deletes_widgets_from_a_nested_multi_widget_field() {
    use crate::support::one_page_pdf;
    use lopdf::{Object, dictionary, text_string};

    let directory = FixtureDirectory::new();
    let root = directory.path();
    let mut pdf = Document::load_mem(&one_page_pdf()).unwrap();
    let page = pdf.get_pages()[&1];
    let parent = pdf.new_object_id();
    let field = pdf.new_object_id();
    let widgets = [[10, 18, 50, 35], [60, 20, 110, 37]].map(|rect| {
        pdf.add_object(dictionary! {
            "Type"=>"Annot", "Subtype"=>"Widget", "Parent"=>field, "P"=>page,
            "Rect"=>rect.map(Object::from).to_vec(),
            "MK"=>dictionary!{"BG"=>vec![1.into(),1.into(),0.into()]},
        })
    });
    let note = pdf.add_object(dictionary! {
        "Type"=>"Annot", "Subtype"=>"Text",
        "Rect"=>vec![10.into(),10.into(),15.into(),15.into()],
        "Contents"=>text_string("Other annotation"),
    });
    pdf.set_object(parent,dictionary! {"T"=>text_string("Office"),"FT"=>"Tx","Ff"=>2,"Kids"=>vec![Object::Reference(field)]});
    pdf.set_object(
        field,
        dictionary! {
            "T"=>text_string("Room"),"Parent"=>parent,
            "V"=>text_string("Twelve"),"DV"=>text_string("Eight"),
            "Kids"=>widgets.map(Object::Reference).to_vec(),
        },
    );
    pdf.get_dictionary_mut(page).unwrap().set(
        "Annots",
        [widgets[0], note, widgets[1]]
            .map(Object::Reference)
            .to_vec(),
    );
    pdf.catalog_mut().unwrap().set(
        "AcroForm",
        dictionary! {"Fields"=>vec![Object::Reference(parent)]},
    );
    pdf.save(root.join("multi.pdf")).unwrap();

    let report = run(
        root,
        json!([
            {"tool":"doc_open","args":{"path":"multi.pdf"}},
            {"tool":"form_copy_field","args":{"doc":1,"field":"Office.Room","page":1,"dx":8,"dy":-5}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"form_delete_field","args":{"doc":1,"field":"Office.Room","widget":1}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"form_delete_field","args":{"doc":1,"field":"Office.Room"}},
            {"tool":"form_fields","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"widgets.pdf","full":true}}
        ]),
        true,
    );
    let fields = |index: usize| &report["steps"][index]["result"][0]["fields"];
    assert_eq!(fields(2).as_array().unwrap().len(), 2);
    assert_eq!(report["steps"][1]["result"][0]["field"], "Room1");
    assert_eq!(fields(2)[1]["required"], true);
    assert_eq!(fields(2)[1]["value"], "Twelve");
    assert_eq!(fields(2)[1]["rect"], json!([18.0, 32.0, 58.0, 49.0]));
    assert_eq!(fields(4)[0]["rect"], json!([60.0, 35.0, 110.0, 52.0]));
    assert_eq!(fields(6).as_array().unwrap().len(), 1);
    assert_eq!(fields(6)[0]["name"], "Room1");
    let saved = Document::load(root.join("widgets.pdf")).unwrap();
    let annots = saved.get_page_annotations(saved.get_pages()[&1]).unwrap();
    assert_eq!(annots.len(), 3);
    assert!(
        annots
            .iter()
            .any(|annot| annot.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Text"))
    );
}

#[test]
fn copies_filled_choice_and_checkbox_fields_without_affecting_the_originals() {
    let directory = FixtureDirectory::new();
    let report = run(
        directory.path(),
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"checkbox","name":"Ready","rect":[30,45,55,65]}},
            {"tool":"form_add_field","args":{"doc":1,"page":1,"type":"combo","name":"Route","rect":[30,85,115,105],"options":["East","West"]}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Ready":true,"Route":"West"}}},
            {"tool":"form_copy_field","args":{"doc":1,"page":1,"field":"Ready","dx":90}},
            {"tool":"form_copy_field","args":{"doc":1,"page":1,"field":"Route","dx":90}},
            {"tool":"form_fill","args":{"doc":1,"values":{"Ready1":false,"Route1":"East"}}},
            {"tool":"doc_save","args":{"doc":1,"path":"copies.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"copies.pdf"}},
            {"tool":"form_fields","args":{"doc":2}}
        ]),
        true,
    );
    let fields = report["steps"][9]["result"][0]["fields"]
        .as_array()
        .unwrap();
    let named = |name| fields.iter().find(|field| field["name"] == name).unwrap();
    assert_eq!(named("Ready")["value"], true);
    assert_eq!(named("Ready1")["value"], false);
    assert_eq!(named("Route")["value"], "West");
    assert_eq!(named("Route1")["value"], "East");
}
