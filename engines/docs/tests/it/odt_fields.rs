use super::odt_objects::{fixture, roundtrip, xml};
use serde_json::json;
use skaf_docs_engine::{Session, io};
use skaf_docs_model::{InlineObject, StoryRef};

fn load(body: &str) -> Session {
    Session::new(io::open_bytes("lab.odt", &fixture(body, "", &[])).expect("read fields"))
}
fn refresh(session: &mut Session) {
    session.run("references.updateFields", &json!({"all":true})).expect("update fields");
}
fn fields(s: &Session) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    for path in s.doc.para_paths(StoryRef::Body) {
        let p = s.doc.para(StoryRef::Body, &path).expect("paragraph path");
        for obj in &p.objects {
            if let InlineObject::Field { instr, result, .. } = obj {
                fields.push((instr.clone(), result.clone()));
            }
        }
    }
    fields
}
fn values(s: &Session) -> Vec<String> {
    fields(s).into_iter().map(|(_, v)| v).collect()
}

#[test]
fn bookmark_reference_updates_and_stays_live_after_export() {
    let mut s = load(
        "<text:h text:outline-level='1'><text:bookmark-start text:name='unit'/>Flight tests<text:bookmark-end text:name='unit'/></text:h><text:p>Read <text:bookmark-ref text:ref-name='unit' text:reference-format='text'>draft</text:bookmark-ref></text:p>",
    );
    assert_eq!(values(&s), ["draft"]);
    for pass in 0..2 {
        if pass == 1 {
            s = Session::new(roundtrip("lab.odt", &s.doc));
        }
        refresh(&mut s);
        assert_eq!(values(&s), ["Flight tests"]);
    }
}

#[test]
fn numbered_captions_resolve_a_cross_reference_and_a_chapter_name() {
    let mut body = "<text:h text:outline-level='1'>Samples</text:h>".to_owned();
    for (id, label) in [("mapA", "East"), ("mapB", "West")] {
        body += &format!(
            "<text:p>Figure <text:sequence text:name='Figure' text:ref-name='{id}' text:formula='ooow:Figure+1' style:num-format='1'>81</text:sequence> {label}</text:p>"
        );
    }
    body += "<text:p><text:sequence-ref text:ref-name='mapB' text:reference-format='category-and-value'>Figure 81</text:sequence-ref> in <text:chapter text:outline-level='1' text:display='name'>obsolete</text:chapter></text:p>";
    let mut s = load(&body);
    refresh(&mut s);
    assert_eq!(values(&s), ["1", "2", "Figure 2", "Samples"]);
}

#[test]
fn flat_odf_remains_xml_after_the_save() {
    let body = "<office:body><office:text><text:p>Sheet α</text:p><text:p>Sheet β</text:p></office:text></office:body>";
    let mut bytes = xml("document", body)
        .replace("office:version='1.3'", "office:version='1.3' office:mimetype='application/vnd.oasis.opendocument.text'")
        .into_bytes();
    for _ in 0..2 {
        let doc = io::open_bytes("sample.fodt", &bytes).expect("flat input");
        assert_eq!(doc.plain_text(Default::default()), "Sheet α\nSheet β");
        bytes = io::save_bytes("sample.fodt", &doc).expect("flat output");
        assert!(bytes.starts_with(b"<?xml"));
    }
}

#[test]
fn document_properties_and_variables_refresh_from_their_named_values() {
    let mut property = load(
        "<text:user-field-decls><text:user-field-decl text:name='Station' office:value-type='string' office:string-value='Beacon'/></text:user-field-decls><text:p><text:user-field-get text:name='Station'>old</text:user-field-get></text:p>",
    );
    refresh(&mut property);
    assert_eq!(values(&property), ["Beacon"]);
    let mut vars = load(
        "<text:variable-decls><text:variable-decl text:name='direction' office:value-type='string'/></text:variable-decls><text:p><text:variable-set text:name='direction' office:value-type='string' office:string-value='East'>old</text:variable-set> / <text:variable-set text:name='direction' text:display='none' office:value-type='string' office:string-value='South'/> / <text:variable-get text:name='direction'>old</text:variable-get></text:p>",
    );
    refresh(&mut vars);
    let shown = values(&vars);
    assert_eq!(shown.len(), 4);
    assert_eq!((&shown[1][..], &shown[3][..]), ("East", "South"));
}

#[test]
fn a_cached_formula_inside_a_table_recalculates_from_cell_values() {
    let mut body = "<table:table>".to_owned();
    for v in ["2.25", "4.5"] {
        body += &format!(
            "<table:table-row><table:table-cell office:value-type='float' office:value='{v}'><text:p>{v}</text:p></table:table-cell></table:table-row>"
        );
    }
    body += "<table:table-row><table:table-cell table:formula='ooow:sum &lt;A1:A2&gt;' office:value-type='float' office:value='88'><text:p>88</text:p></table:table-cell></table:table-row></table:table>";
    let mut s = load(&body);
    for (update, result) in [(false, "88"), (true, "6.75")] {
        if update {
            refresh(&mut s);
        }
        assert_eq!(fields(&s), [("=SUM(A1:A2)".into(), result.into())]);
    }
}
