//! Exercise store identity through edits, part collisions and cyclic edges.
use super::{LINKS, MAIN, Package};
use skaf_docs_model::{Document, Path, Source, StoryRef};

const STORE: &str = "customXml/item1.xml";
const INFO: &str = "customXml/itemProps1.xml";
const SIDE: &str = "customXml/_rels/item1.xml.rels";
const ORDER: &str = r#"<?xml version="1.0"?><o:order xmlns:o="urn:orders"><o:code>A-109</o:code></o:order>"#;
const META: &str = r#"<ds:datastoreItem xmlns:ds="http://schemas.openxmlformats.org/officeDocument/2006/customXml" ds:itemID="{178C9E98-7B0E-44BF-AC0F-53C5313219D1}"><ds:schemaRefs><ds:schemaRef ds:uri="urn:orders"/></ds:schemaRefs></ds:datastoreItem>"#;
const PROPS_MIME: &str = "application/vnd.openxmlformats-officedocument.customXmlProperties+xml";

fn order() -> Package {
    let mut pkg = Package::new(concat!(
        "<w:p><w:r><w:t>Order reference</w:t></w:r></w:p>",
        r#"<w:p><w:sdt><w:sdtPr><w:id w:val="14"/><w:dataBinding w:storeItemID="{178C9E98-7B0E-44BF-AC0F-53C5313219D1}" "#,
        r#"w:xpath="/o:order/o:code" w:prefixMappings="xmlns:o='urn:orders'"/><w:text/></w:sdtPr>"#,
        "<w:sdtContent><w:r><w:t>A-109</w:t></w:r></w:sdtContent></w:sdt></w:p>"
    ));
    pkg.put("[Content_Types].xml",format!(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/{INFO}" ContentType="{PROPS_MIME}"/><Override PartName="/{MAIN}" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#));
    pkg.put(STORE, ORDER);
    pkg.put(INFO, META);
    pkg.relations(LINKS, &[("orders", "customXml", "../customXml/item1.xml")]);
    pkg.relations(SIDE, &[("details", "customXmlProps", "itemProps1.xml")]);
    pkg
}

fn twice(package: Package, inspect: impl Fn(&Package)) {
    let mut doc = package.open();
    for edit in ["Issued ", "Approved "] {
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().insert_text(0, edit, &Default::default()).unwrap();
        let saved = Package::save(&doc);
        inspect(&saved);
        doc = saved.open();
        assert!(doc.plain_text(StoryRef::Body).starts_with(edit));
    }
}

fn target(pkg: &Package, path: &str, url: &str) {
    assert!(pkg.xml(path).elements().any(|r| r.attr("Target") == Some(url)), "missing {url} in {path}");
}

#[test]
fn bound_store_bytes_properties_and_relationships_survive_two_edited_saves() {
    twice(order(), |pkg| {
        assert_eq!(pkg.text(STORE), ORDER);
        assert_eq!(pkg.text(INFO), META);
        let doc = pkg.xml(MAIN);
        let binding = doc
            .child("w:body")
            .unwrap()
            .children("w:p")
            .find_map(|p| p.child("w:sdt"))
            .unwrap()
            .child("w:sdtPr")
            .unwrap()
            .child("w:dataBinding")
            .unwrap();
        assert_eq!(binding.attr("w:xpath"), Some("/o:order/o:code"));
        assert_eq!(binding.attr("w:storeItemID"), pkg.xml(INFO).attr("ds:itemID"));
        target(pkg, LINKS, "../customXml/item1.xml");
        target(pkg, SIDE, "itemProps1.xml");
        assert_eq!(pkg.xml(SIDE).child_attr("Relationship", "Id"), Some("details"));
        assert!(pkg.text("[Content_Types].xml").contains(PROPS_MIME));
    });
}

#[test]
fn package_and_document_roots_share_parts_and_keep_multiple_stores() {
    let mut pkg = order();
    let back = "customXml/_rels/itemProps1.xml.rels";
    let second = "customXml/_rels/prices.xml.rels";
    pkg.relations("_rels/.rels", &[("root", "officeDocument", MAIN), ("order", "customXml", STORE)]);
    pkg.relations(LINKS, &[("A", "customXml", "../customXml/item1.xml"), ("B", "customXml", "../customXml/prices.xml")]);
    pkg.put("customXml/prices.xml", "<prices/>");
    pkg.relations(second, &[("info", "customXmlProps", "itemProps1.xml")]);
    pkg.relations(back, &[("return", "customXml", "item1.xml"), ("schema", "schema", "https://example.invalid/orders")]);
    twice(pkg, |out| {
        assert_eq!(out.text(STORE), ORDER);
        assert_eq!(out.text("customXml/prices.xml"), "<prices/>");
        target(out, "_rels/.rels", STORE);
        target(out, LINKS, "../customXml/prices.xml");
        target(out, second, "itemProps1.xml");
        target(out, back, "item1.xml");
        assert!(
            out.xml(back)
                .elements()
                .any(|link| link.attr("TargetMode") == Some("External") && link.attr("Target") == Some("https://example.invalid/orders"))
        );
    });
}

#[test]
fn absent_and_external_stores_are_not_fetched_or_written() {
    let mut pkg = order();
    pkg.relations(
        LINKS,
        &[
            ("A", "customXml", "../customXml/item1.xml"),
            ("B", "customXml", "../customXml/lost.xml"),
            ("C", "customXml", "https://example.invalid/lost.xml"),
        ],
    );
    pkg.relations(SIDE, &[("dangling", "customXmlProps", "absent.xml")]);
    twice(pkg, |out| {
        assert_eq!(out.text(STORE), ORDER);
        assert!(!out.0.contains_key(SIDE));
        for invalid in ["lost.xml", "example.invalid"] {
            assert!(!out.text(LINKS).contains(invalid));
        }
    });
}

#[test]
fn custom_stores_do_not_shadow_reserved_bibliography_names() {
    let mut doc: Document = order().open();
    doc.sources.push(Source { title: "Order processing".into(), tag: "manual".into(), ..Default::default() });
    let saved = Package::save(&doc);
    assert_eq!(saved.text("customXml/itemProps1_2.xml"), META);
    assert_eq!(saved.text("customXml/item1_2.xml"), ORDER);
    target(&saved, "customXml/_rels/item1_2.xml.rels", "itemProps1_2.xml");
    target(&saved, LINKS, "../customXml/item1_2.xml");
    assert_eq!(saved.open().sources[0].tag, "manual");
}

#[test]
fn opaque_non_utf8_data_and_strict_relationship_types_are_preserved() {
    let strict = "http://purl.oclc.org/ooxml/officeDocument/relationships/customXml";
    let wide: Vec<u8> = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-16\"?><order>東京</order>".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut pkg = order();
    pkg.put(STORE, wide.as_slice());
    pkg.relations(LINKS, &[("wide", strict, "../customXml/item1.xml")]);
    twice(pkg, |out| {
        assert_eq!(out.0[STORE], wide);
        assert!(out.xml(LINKS).elements().any(|rel| rel.attr("Type") == Some(strict)));
    });
}

#[test]
fn reserved_part_targets_are_renamed_instead_of_shadowing_or_looping() {
    let mut pkg = order();
    pkg.put("docProps/foreign.xml", ORDER);
    pkg.relations(LINKS, &[("odd", "customXml", "../docProps/foreign.xml")]);
    twice(pkg, |out| {
        target(out, LINKS, "embeddings/part.xml");
        assert_eq!(out.text("word/embeddings/part.xml"), ORDER);
        assert!(!out.0.contains_key("docProps/foreign.xml"));
        assert!(out.text("docProps/core.xml").contains("coreProperties"));
    });
}
