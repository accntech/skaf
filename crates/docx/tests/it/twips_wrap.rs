use super::border_lines::{fixture, paragraph};

#[test]
fn legacy_twip_width_and_signedness_are_applied_before_conversion() {
    let cases = [
        (r#"<w:ind w:left="66256"/>"#, (Some(36.0), None, None, None, None)),
        (r#"<w:ind w:right="66976"/>"#, (None, Some(72.0), None, None, None)),
        (r#"<w:ind w:start="65556" w:end="-65516"/>"#, (Some(1.0), Some(1.0), None, None, None)),
        (r#"<w:ind w:left="98304" w:hanging="65896"/>"#, (Some(-1638.4), None, Some(-18.0), None, None)),
        (r#"<w:spacing w:before="65537" w:after="65776"/>"#, (None, None, None, Some(0.05), Some(12.0))),
        (r#"<w:spacing w:before="65535"/><w:ind w:left="32767" w:right="-32768"/>"#, (Some(1638.35), Some(-1638.4), None, Some(3276.75), None)),
        (r#"<w:spacing w:before="12pt"/><w:ind w:left="1in" w:right="720"/>"#, (Some(72.0), Some(36.0), None, Some(12.0), None)),
    ];
    for (xml, expected) in cases {
        let doc = fixture(&paragraph(xml, "Measurements"), None, &[]);
        let p = &doc.body[0].as_para().unwrap().props;
        assert_eq!((p.indent_left, p.indent_right, p.indent_first, p.space_before, p.space_after), expected, "{xml}");
    }
}
