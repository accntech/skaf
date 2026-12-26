use super::*;
use skaf_docs_model::math::{BrkBin, BrkBinSub, ColJc, FracKind, MRun, MScr, MSty, MathProps, ScriptKind, to_linear};

#[test]
fn strict_display_with_explicit_namespace_has_local_types() {
    let xml = format!(
        r#"<paper><o:oMathPara xmlns:o="{MATH_NS_STRICT}">
      <o:oMathParaPr><o:jc o:val="right"/></o:oMathParaPr>
      <o:oMath>
        <o:f><o:fPr><o:type o:val="skw"/></o:fPr>
          <o:num><o:r><o:t>7</o:t></o:r></o:num>
          <o:den><o:sSub><o:e><o:r><o:t>x</o:t></o:r></o:e><o:sub><o:r><o:t>0</o:t></o:r></o:sub></o:sSub></o:den>
        </o:f>
      </o:oMath>
    </o:oMathPara></paper>"#
    );
    let math = read_str(&xml).unwrap();
    assert_eq!(math.jc, MathJc::Right);
    let [MNode::Frac { kind: FracKind::Skewed, num, den }] = math.nodes.as_slice() else { panic!("missing fraction") };
    assert_eq!(to_linear(num), "7");
    assert!(matches!(&den[0], MNode::Script { kind: ScriptKind::Sub, .. }));
    let regenerated = write_str("", true, &Math { omml: String::new(), ..math.clone() }, None);
    assert_eq!(read_str(&regenerated).unwrap().nodes, math.nodes);
}

#[test]
fn escaped_values_and_invalid_retained_xml_cannot_add_siblings() {
    let invalid = [
        "<m:oMath><m:r></m:oMath>",
        "<m:oMath></m:oMath><w:body/>",
        "<m:oMath>&unsafe;</m:oMath>",
        "<m:oMath>bad]]></m:oMath>",
        "<m:oMath><q:r/></m:oMath>",
        "<m:oMath><m:r m:value=\"<\"/></m:oMath>",
        "<m:oMath xmlns:m=\"urn:unrelated\"/>",
        "<m:oMath><m:r m:x=\"x\" xmlns:b=\"http://schemas.openxmlformats.org/officeDocument/2006/math\" b:x=\"y\"/></m:oMath>",
        "<m:oMath></m:oMath><!--sibling-->",
    ];
    let text = "x<y & z \"quoted\" 'escaped'\r".to_owned();
    for source in invalid {
        let eq = Math { nodes: vec![MNode::Run(MRun::new(&text))], omml: source.into(), ..Default::default() };
        let generated = write_str("", false, &eq, None);
        assert_ne!(generated, source);
        assert!(generated.contains("&lt;y &amp; z"), "{generated}");
        assert_eq!(read_str(&generated).unwrap().nodes, eq.nodes);
    }
}

#[test]
fn retained_math_survives_unchanged_until_its_inherited_color_changes() {
    let raw = r#"<m:oMath><m:r><w:rPr><w:color w:val="4682B4"/></w:rPr><m:t>v</m:t></m:r></m:oMath>"#;
    let mut eq = read_str(raw).unwrap();
    let paint = lift_color(&mut eq);
    assert_eq!(paint, Some(Rgb(70, 130, 180)));
    let saved = eq.omml.clone();
    assert_eq!(write_str("", false, &eq, paint), saved);
    let edited = write_str("", false, &eq, Some(Rgb(255, 105, 0)));
    assert!(edited.contains("FF6900"));
    assert!(!edited.contains("4682B4"));
    let [MNode::Run(run)] = eq.nodes.as_slice() else { panic!("missing run") };
    assert!(run.color.is_none());
}

#[test]
fn drawing_and_word_preserve_normal_text_weight_and_math_styles() {
    let runs = vec![
        MNode::Run(MRun {
            sty: Some(MSty::BoldItalic),
            nor: true,
            font: Some("Noto Serif".into()),
            size: Some(15.5),
            color: Some(Rgb(9, 8, 7)),
            text: "two words".into(),
            ..Default::default()
        }),
        MNode::Run(MRun { sty: Some(MSty::Plain), scr: MScr::DoubleStruck, brk: Some(3), size: Some(15.5), text: "Z".into(), ..Default::default() }),
    ];
    let slides = write_omath_drawingml(&runs, 37.0);
    assert!(slides.contains("<a:solidFill>"));
    assert_eq!(read_str(&slides).unwrap().nodes, runs);
    let document = write_str("", false, &Math { nodes: runs.clone(), ..Default::default() }, None);
    assert_eq!(read_str(&document).unwrap().nodes, runs);
}

#[test]
fn deleted_runs_are_hidden_and_alternatives_have_one_branch() {
    let input = r#"<m:oMath>
      <w:moveFrom><w:r><w:t>hidden</w:t></w:r></w:moveFrom>
      <w:ins><m:r><w:sym w:font="Symbol" w:char="F070"/></m:r></w:ins>
      <w:customXml><m:r><w:noBreakHyphen/></m:r></w:customXml>
      <mc:AlternateContent><mc:Choice Requires="m"><w:sdt><w:sdtContent><m:r><m:t>chosen</m:t></m:r></w:sdtContent></w:sdt></mc:Choice>
      <mc:Fallback><w:r><w:t>fallback</w:t></w:r></mc:Fallback></mc:AlternateContent>
    </m:oMath>"#;
    let doc = read_str(input).unwrap();
    let [MNode::Run(run)] = doc.nodes.as_slice() else {
        panic!("expected merged run");
    };
    assert_eq!(run.text, "π\u{2011}chosen");
}

#[test]
fn automatic_numbers_count_explicit_rows_and_keep_styles_unchanged() {
    let math = Math {
        nodes: vec![MNode::EqArr {
            rows: vec![
                vec![MNode::Run(MRun::new("x#(iv)"))],
                vec![MNode::Run(MRun { lit: true, ..MRun::new("#") })],
                vec![MNode::Run(MRun::new("z#"))],
            ],
        }],
        jc: MathJc::Center,
        ..Default::default()
    };
    let mut index = 20;
    assert_eq!(resolve_numbers(&math, false, &mut index), None);
    let numbered = resolve_numbers(&math, true, &mut index).unwrap();
    assert_eq!(index, 22);
    assert_eq!(numbered.jc, MathJc::Center);
    let [MNode::EqArr { rows }] = numbered.nodes.as_slice() else {
        panic!("missing array");
    };
    assert!(to_linear(&rows[2]).ends_with("(22)"));
    assert!(to_linear(&rows[0]).ends_with("(iv)"));
}

#[test]
fn math_defaults_and_universal_lengths_match_document_units() {
    let pr = El::new("m:mathPr")
        .with_child(El::new("m:brkBin").with_attr("m:val", "repeat"))
        .with_child(El::new("m:brkBinSub").with_attr("m:val", "+-"))
        .with_child(El::new("m:wrapIndent").with_attr("m:val", "2e0 in"));
    let props = read_math_pr(&pr);
    assert_eq!(props, MathProps::new(BrkBin::Repeat, BrkBinSub::PlusMinus, 144.0, false));
    let mut writer = W::default();
    math_pr(&mut writer, &props);
    assert!(writer.s.contains("m:val=\"2880\""));
}

#[test]
fn matrix_padding_is_bounded_by_supported_column_count() {
    let nodes = vec![MNode::Matrix {
        rows: vec![(0..80).map(|n| vec![MNode::Run(MRun::new(n.to_string()))]).collect(), vec![vec![MNode::Run(MRun::new("a"))]]],
        col_jc: vec![ColJc::Left; 500],
    }];
    let eq = write_omath_drawingml(&nodes, 10.0);
    let doc = read_str(&eq).unwrap();
    let [MNode::Matrix { rows, col_jc }] = doc.nodes.as_slice() else { panic!("missing matrix") };
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.len() == 64));
    assert_eq!(col_jc.as_slice(), [ColJc::Left; 64]);
}

#[test]
fn well_bounded_parser_rejects_incomplete_multiple_and_oversized_roots() {
    for input in ["<m:oMath>", "<m:oMath/><m:oMath/>", "<m:oMath/> trailing", "<v/>"] {
        assert!(parse(input).is_none(), "{input}");
    }
    let depth = "<m:box><m:e>".repeat(700);
    let close = "</m:e></m:box>".repeat(700);
    let overdeep = format!("<m:oMath>{depth}<m:r><m:t>a</m:t></m:r>{close}</m:oMath>");
    assert!(parse(&overdeep).is_none());
    let nodes = "<m:r/>".repeat(MAX_ELEMENTS);
    assert!(parse(&format!("<m:oMath>{nodes}</m:oMath>")).is_none());
}
