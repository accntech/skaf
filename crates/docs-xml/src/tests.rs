use super::*;
use std::borrow::Cow;

#[test]
fn xml_budget_is_returned_only_after_a_complete_record() {
    let limits = Limits { max_attrs_total: 2, max_nodes: 4, max_elements: 3, ..Limits::DEFAULT };
    let opts = Options::local().with_limits(limits);
    let data = b"<grid a='0'><row id='1'><v>1</v></row><row id='2'><v>2</v></row><row id='3'><v/><v/></row></grid>";
    let mut keys = Vec::new();
    let (partial, err) = opts.parse_streaming_partial(data, &["row"], |r| {
        keys.push((r.attr_u32("id"), r.deep_text()));
        Ok::<_, Error>(())
    });
    assert_eq!(keys, [(Some(1), "1".to_owned()), (Some(2), "2".to_owned())]);
    assert_eq!(err, Some(Error::TooManyElements(3)));
    assert_eq!(partial.unwrap().child_attr("row", "id"), Some("3"));
    assert!(opts.parse(data).unwrap_err().is_limit());
}
#[test]
fn reference_expansion_cannot_fetch_or_recurse() {
    let doc = br#"<!DOCTYPE p [<!ENTITY local SYSTEM "file:///never">]><p>&local;&amp;lt;</p>"#;
    assert_eq!(parse(doc).unwrap().text(), "&lt;");
    for doctype in [Doctype::Reject, Doctype::RejectInternalSubset] {
        assert_eq!(Options { doctype, ..Default::default() }.parse(doc), Err(Error::Doctype));
    }
    assert!(matches!(Options::default().strict().parse(doc), Err(Error::UnknownEntity { .. })));
    assert_eq!(unescape("&amp;#10;&#13;"), "&#10;\r");
    assert_eq!(entity("#xDFFF"), None);
}
#[test]
fn scoped_attributes_are_checked_before_aliasing() {
    let canon = Canonical::new(&[("p", "urn:page"), ("s", "urn:span")]);
    let opts = Options::canonical(&canon).strict();
    let tree = opts.parse(b"<p xmlns='urn:page' xmlns:a='urn:span'><a:x xmlns:a='urn:page'/><a:y/></p>").unwrap();
    assert_eq!(tree.to_xml(), "<p:p><p:x/><s:y/></p:p>");
    let same = b"<x xmlns:u='urn:span' xmlns:t='urn:span' u:id='a' t:id='b'/>";
    assert!(matches!(opts.parse(same), Err(Error::Syntax { .. })));
}
#[test]
fn preserving_offsets_does_not_require_building_a_tree() {
    let input = b"<p>t<tab/> &lt;</p>";
    let mut ev = Options::default().events(input);
    let mut ranges = vec![];
    while ev.next().unwrap().is_some() {
        ranges.push(ev.span());
    }
    assert_eq!(ranges, [0..3, 3..4, 4..10, 4..10, 10..11, 11..15, 15..19]);
    let broken = format!("{}<i x='5'/><", "<br>".repeat(8192));
    assert_eq!(Options::local().first_start(broken.as_bytes(), "i").unwrap().attr_i64("x"), Some(5));
}
#[test]
fn round_trip_mixed_utf16_and_escaped_attributes() {
    let mut w = Writer::document();
    w.tag("p").attr("label", "\"<&\t\n\r").open();
    w.cdata("a]]>b");
    w.leaf("字", &[], "🦆");
    let encoded: Vec<u8> = std::iter::once(0xfeff).chain(w.finish().encode_utf16()).flat_map(u16::to_be_bytes).collect();
    let root = parse(&encoded).unwrap();
    assert_eq!(root.attr("label"), Some("\"<&\t\n\r"));
    assert_eq!(root.deep_text(), "a]]>b🦆");
    assert!(matches!(root.text(), Cow::Borrowed(_)));
    assert_eq!(root.node_count(), 4);
}
#[test]
fn writer_quarantines_invalid_subtrees() {
    let mut writer = Writer::new();
    writer.open("r", &[]);
    writer.open("bad name", &[]);
    writer.empty("discard", &[]);
    writer.close();
    writer.tag("ok").attr("x=\"evil\"", "foo").text("<&>");
    assert_eq!(writer.finish(), "<r><ok>&lt;&amp;&gt;</ok></r>");
    assert_eq!(El::new("r").with_child(El::new("!")).to_xml(), "<r/>");
}
#[test]
fn incomplete_inputs_never_bypass_strict_checks() {
    let strict = Options::default().strict();
    let bytes = b"<a x='t'><b>hi</b></a>";
    for end in 0..bytes.len() {
        assert!(strict.parse(&bytes[..end]).is_err());
    }
    assert!(strict.parse(bytes).is_ok());
    assert_eq!(strict.parse(b"<x>\xff</x>"), Err(Error::Encoding(3)));
    assert!(strict.parse(b"<x/><y/>").is_err());
    assert!(strict.parse(b"<x>&amp</x>").is_err());
}
#[test]
fn scalar_readers_handle_overflow_and_whitespace() {
    assert_eq!(value::to_f64("NaN"), None);
    assert_eq!(value::to_i32_lossy("99e22"), Some(i32::MAX));
    assert_eq!(value::to_i64_lossy("9223372036854775807"), Some(i64::MAX));
    assert_eq!(value::to_u32_lossy("-1.4"), Some(0));
    assert_eq!(value::to_bool(" t "), Some(true));
}

#[test]
fn formatting_failure_never_commits_a_partial_attribute() {
    struct Broken;
    impl std::fmt::Display for Broken {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("partial\"<")?;
            Err(std::fmt::Error)
        }
    }
    let mut output = Writer::new();
    output.tag("x").attr("missing", Broken).attr("ok", "β").open();
    output.leaf("y", &[("wrong name", "ignored"), ("a", "\"\t")], "A&B");
    output.empty("z", &[]);
    assert_eq!(output.finish(), r#"<x ok="β"><y a="&quot;&#9;">A&amp;B</y><z/></x>"#);
}

#[test]
fn single_child_builders_and_mixed_text_retain_dialect_semantics() {
    let mut e = El::new("root").with_attr("key", 7).with_attr("key", 9).with_text("start");
    assert_eq!(e.attrs.len(), 1);
    assert_eq!(e.attr("key"), Some("9"));
    assert!(matches!(e.text(), Cow::Borrowed("start")));
    e.push(El::new("annotation").with_text("child"));
    e.push(Node::CData("end".into()));
    assert_eq!(e.text(), "startend");
    assert_eq!(e.deep_text(), "startchildend");
}
