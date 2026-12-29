use super::*;
use std::{collections::BTreeMap, sync::Arc};

#[test]
fn relationships_resolve_escaped_parts_and_retain_external_links() {
    let mut links = RelsOut::default();
    let reference = links.add("image", "../assets/a%20b.png", false);
    assert_eq!(reference, links.add("image", "../assets/a%20b.png", false));
    let external = links.add_new("hyperlink", "https://example.org/a%20b?x=1&y=2", true);
    let source_part = "reports/letters/main.xml";
    let package = Package::from_parts(BTreeMap::from([
        (rels_path(source_part), links.to_xml()),
        ("reports/assets/A B.png".into(), vec![1]),
        ("/reports/letters/main.xml".into(), b"<letter/>".to_vec()),
    ]));
    let relationships = package.rels(source_part);
    assert_eq!(relationships.target(&reference), Some("reports/assets/A B.png"));
    assert_eq!(relationships.target(&external), Some("https://example.org/a%20b?x=1&y=2"));
    assert_eq!(relationships.first("image").map(Rel::kind), Some("image"));
    let first = package.get_shared("/reports/assets/A B.png");
    let clone = package.clone();
    assert!(first.zip(clone.get_shared("REPORTS\\ASSETS\\a b.png")).is_some_and(|(a, b)| Arc::ptr_eq(a, b)));
}

#[test]
fn writers_apply_manifest_overrides_and_reuse_payload_bytes() -> Result<(), Error> {
    let mut parts = PackageOut::default();
    parts.xml_part("doc/cover.xml", "document/cover", b"<cover/>".to_vec());
    parts.binary("doc/page.bin", "image/eight-bit", vec![8; 12]);
    parts.binary("doc/detail.bin", "image/sixteen-bit", vec![16; 12]);
    let package = parts.finish()?;
    let view = Package::open(&package, &Limits::new(10, 4000, 8000))?;
    let types = view.content_types();
    assert_eq!(types.of("/DOC/DETAIL.bin"), Some("image/sixteen-bit"));
    assert_eq!(types.of("Doc/Page.Bin"), Some("image/eight-bit"));
    assert_eq!(types.of("doc/cover.XML"), Some("document/cover"));
    assert_eq!(view.xml("DOC/cover.xml", &xml_tree::Options::local())?.map(|element| element.name), Some("cover".to_string()));
    Ok(())
}

#[test]
fn lazy_metadata_caps_and_package_budget_are_independent() -> Result<(), Error> {
    let files = vec![("a.xml".into(), b"abcd".to_vec()), ("b.xml".into(), b"123".to_vec())];
    let bytes = zip_entries(&files)?;
    let mut document = LazyPackage::open(&bytes, &Limits::new(2, 4, 6))?;
    assert!(matches!(document.read_limited("A.xml", 3), Err(Error::PartTooLarge { limit: 3, .. })));
    assert_eq!(document.spent(), 0);
    assert_eq!(document.read("a.xml")?.as_deref(), Some(b"abcd".as_slice()));
    assert!(matches!(document.read("B.xml"), Err(Error::PackageTooLarge { limit: 6 })));
    assert_eq!(document.spent(), 6);
    Ok(())
}

#[test]
fn empty_zip_directories_are_not_opc_parts() -> Result<(), Error> {
    let mut writer = archive::Writer::new();
    writer.add_directory("word")?;
    writer.add_directory("word/_rels")?;
    writer.add("word/document.xml", b"<text>Hello</text>", archive::Compression::Stored)?;
    let bytes = writer.finish()?;
    let mut document = LazyPackage::open(&bytes, &Limits::new(3, 32, 32))?;
    assert_eq!(document.names(), ["word/document.xml"]);
    assert_eq!(document.spent(), 0);
    assert_eq!(document.read("word/document.xml")?.as_deref(), Some(b"<text>Hello</text>".as_slice()));
    assert!(matches!(LazyPackage::open(&bytes, &Limits::new(2, 32, 32)), Err(Error::TooManyEntries { .. })));
    Ok(())
}

#[test]
fn directory_records_cannot_hide_payloads_or_alias_parts() -> Result<(), Error> {
    let limits = Limits::new(10, 32, 32);
    for files in [
        vec![("word/".into(), b"payload".to_vec())],
        vec![("WORD/".into(), Vec::new()), ("word/".into(), Vec::new())],
        vec![("WORD/".into(), Vec::new()), ("word".into(), b"payload".to_vec())],
        vec![("word".into(), b"payload".to_vec()), ("WORD/".into(), Vec::new())],
        vec![("word//".into(), Vec::new())],
    ] {
        let bytes = zip_entries(&files)?;
        assert!(matches!(LazyPackage::open(&bytes, &limits), Err(Error::Zip(_))), "{files:?}");
    }
    Ok(())
}

#[test]
fn package_paths_stay_relative_and_decode_only_valid_percent_escapes() {
    let source = "reports/daily/summary.xml";
    for target in ["reports/notes.xml", "art/plot.svg", "reports/daily/chart.xml"] {
        assert_eq!(resolve(dir_of(source), &relative(source, target)), target);
    }
    assert_eq!(resolve("doc", "..\\..\\data/x#preview"), "data/x");
    assert_eq!(percent_decode("ea%E2%82%AC%3F%zz"), "ea€?%zz");
}

#[test]
fn shared_media_lives_only_until_its_entry_is_written() -> Result<(), Error> {
    let data = Arc::new(vec![12; 2048]);
    let weak = Arc::downgrade(&data);
    let mut output = PackageOut::default();
    output.binary("media/one.bin", "application/octet-stream", vec![1]);
    output.binary_shared("/media/two.bin", "image/test", data);
    assert_eq!(weak.strong_count(), 1);
    let bytes = output.finish()?;
    assert!(weak.upgrade().is_none());
    let view = Package::open(&bytes, &Limits::new(5, 4096, 8192))?;
    assert_eq!(view.content_types().of("media/two.bin"), Some("image/test"));
    assert_eq!(view.get("media/two.bin"), Some([12u8; 2048].as_slice()));
    Ok(())
}

#[test]
fn rewrite_rejects_signed_and_ambiguous_packages() -> Result<(), Error> {
    let replacements = BTreeMap::from([("word/document.xml".to_owned(), b"<changed/>".to_vec())]);
    let limits = Limits::new(10, 4096, 8192);
    let root = br#"<Relationships><Relationship Id="signed"
        Type="http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin"
        Target="custom-signature/origin.sigs"/></Relationships>"#;
    let signed = zip_entries(&[("word/document.xml".into(), b"<original/>".to_vec()), ("_rels/.rels".into(), root.to_vec())])?;
    assert!(matches!(rewrite_parts(&signed, &limits, replacements.clone()), Err(Error::Write(_))));

    let aliases =
        zip_entries(&[("word/document.xml".into(), b"<original/>".to_vec()), ("word/%64ocument.xml".into(), b"<also original/>".to_vec())])?;
    assert!(matches!(rewrite_parts(&aliases, &limits, replacements), Err(Error::Zip(_))));
    Ok(())
}
