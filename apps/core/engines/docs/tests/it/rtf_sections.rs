use super::odt_sections::check_sections;
use skaf_docs_engine::io;

#[test]
fn nested_footer_controls_and_a_table_do_not_create_body_sections() {
    let mut source = String::from(r"{\rtf1\ansi\paperw11906\paperh16838\margl1000\margr1000 ");
    for (i, (settings, body)) in [
        ("", r"\pard Cover page\par"),
        (r"\lndscpsxn\pgwsxn16838\pghsxn11906\pgnrestart", r"\pard Plan\par\trowd\cellx2300\cellx4600\pard\intbl East\cell West\cell\row\pard "),
        (r"\lndscpsxn\pgwsxn16838\pghsxn11906\cols2\colsx600\linebetcol\sbknone\pgnrestart", r"\pard Aisle A\par\pard Aisle B\par"),
        (r"\pgnrestart", r"\pard Glossary\par"),
    ]
    .into_iter()
    .enumerate()
    {
        source.push_str(r"\sectd");
        source.push_str(settings);
        if i < 2 {
            source +=
                &format!(r"{{\headerr \pard Site {i}\par}}{{\footerr \pard Sheet {{\field{{\*\fldinst PAGE}}{{\fldrslt 1}}}}\sectd\colsx600\par}}");
        }
        source.push_str(body);
        if i < 3 {
            source.push_str(r"\sect ");
        }
    }
    source.push('}');
    let doc = io::open_bytes("plan.rtf", source.as_bytes()).expect("RTF sections");
    let sections = check_sections(&doc, [false, true, true, true], false);
    for (i, section) in sections.iter().enumerate() {
        assert_eq!(section.contains("<w:headerReference"), i < 2);
        assert_eq!(section.contains("<w:footerReference"), i < 2);
    }
    assert!(!sections[0].contains("w:start="));
}
