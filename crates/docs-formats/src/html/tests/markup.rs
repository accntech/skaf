use super::*;

#[test]
fn entities_decode_without_eating_unrecognized_input() {
    let symbols = [
        ("lt", "<"),
        ("gt", ">"),
        ("minus", "−"),
        ("COPY", "©"),
        ("EURO", "€"),
        ("TRADE", "™"),
        ("frac12", "½"),
        ("frac34", "¾"),
        ("theta", "θ"),
        ("lambda", "λ"),
        ("Delta", "Δ"),
        ("nabla", "∇"),
        ("sum", "∑"),
        ("radic", "√"),
        ("ne", "≠"),
        ("le", "≤"),
        ("ge", "≥"),
        ("hearts", "♥"),
        ("#233", "é"),
        ("#xe9", "é"),
    ];
    for (entity, expected) in symbols {
        assert_eq!(unescape(&format!("(&{entity};)")), format!("({expected})"));
    }
    for literal in ["&", "&missing;", "&#+233;", "&#x+e9;"] {
        assert_eq!(unescape(&format!("L{literal}R")), format!("L{literal}R"));
    }
}

#[test]
fn charset_selection_handles_metadata_http_hints_and_missing_byte_order_marks() {
    for (label, bytes, expected) in [
        ("ISO-8859-2", &[0xa9, 0xb9][..], "Šš"),
        ("windows-1252", &[0x8a, 0x80], "Š€"),
        ("iso-8859-1", &[0xe8, 0xe9], "èé"),
        ("gbk", &[0xc4, 0xe3, 0xba, 0xc3], "你好"),
    ] {
        assert_eq!(decode_as(bytes, Some(label)), expected);
        for meta in [format!("<meta charset='{label}'>"), format!("<meta http-equiv='Content-Type' content='text/html; charset={label}'>")] {
            let document = [meta.as_bytes(), b"<p>", bytes, b"</p>"].concat();
            assert!(decode(&document).ends_with(&format!("<p>{expected}</p>")));
        }
    }
    assert_eq!(decode_as("日é".as_bytes(), Some("utf-16")), "日é");
    let xml = "<?xml version='1.0' encoding='utf-8'?><p>ø</p>";
    assert_eq!(decode(xml.as_bytes()), xml);
}

#[test]
fn whitespace_depends_on_element_and_character_reference_origin() {
    for separator in ["\r", "\n", "\r\n"] {
        let body = ["", "  one", " <b>two</b>", "", "   three"].join(separator);
        let flow = parse(&format!("<pre>{body}</pre>"));
        assert_eq!(lines(&flow), ["  one", " two", "", "   three"]);
        assert!(flow.blocks.iter().all(|b| matches!(paragraph(b).kind, Kind::Code)));
        let p = paragraph(&flow.blocks[1]);
        let (word, fmt) = run(p, p.inlines.len() - 1);
        assert!(word == "two" && fmt.bold);
    }
    for css in ["pre", "pre-wrap"] {
        let flow = parse(&format!("<p style='white-space:{css}'>\n  v  w&#13;x\r\r\ny  \n</p>"));
        assert_eq!(lines(&flow), ["  v  w\rx\n\ny  "]);
        assert!(matches!(paragraph(&flow.blocks[0]).kind, Kind::Normal));
    }
    let flow = parse("<pre>  edge  </pre><p>  v \r\nx\ry  </p><a href='https://x.test/u\rv\r\nw&#13;y'>next</a>");
    assert_eq!(lines(&flow), ["  edge  ", "v x y", "next"]);
    assert_eq!(run(paragraph(&flow.blocks[2]), 0).1.link.as_deref(), Some("https://x.test/u\nv\nw\ry"));
}

#[test]
fn malformed_document_preserves_structure_and_list_depth() {
    let flow = parse(
        "<head><title>A &amp; Z</title><script>q<x</script><style>q{}</style><body><h1>Report</h1><p>Day <b>one<p>Day <i>two</i>   ends<ul><li>north<li>south<ol><li>east</ol></ul><table><tr><td>r<td colspan=2>s<tr><th>v</table><blockquote>quote</blockquote><pre>3\n4</pre>",
    );
    assert_eq!(flow.meta.title, "A & Z");
    assert_eq!(flow.blocks.len(), 10);
    for (offset, text, kind) in [
        (0, "Report", Kind::Heading(1)),
        (1, "Day one", Kind::Normal),
        (2, "Day two ends", Kind::Normal),
        (7, "quote", Kind::Quote),
        (8, "3", Kind::Code),
        (9, "4", Kind::Code),
    ] {
        let p = paragraph(&flow.blocks[offset]);
        assert_eq!((&p.text()[..], p.kind), (text, kind));
        assert!(p.list.is_none());
    }
    assert!(run(paragraph(&flow.blocks[1]), 1).1.bold);
    for (idx, (label, ordered, depth)) in [("north", false, 0), ("south", false, 0), ("east", true, 1)].into_iter().enumerate() {
        let p = paragraph(&flow.blocks[3 + idx]);
        assert_eq!(p.text(), label);
        assert_eq!(p.list.map(|item| (item.ordered, item.level)), Some((ordered, depth)));
    }
    assert_eq!((grid(&flow.blocks).rows.len(), grid(&flow.blocks).cols()), (2, 3));
}

#[test]
fn opening_body_content_ends_the_head_and_keeps_metadata() {
    let prefix = "<!doctype html><html><head><meta charset=utf-8><title>Q &amp; A</title><meta name=author content='Liv'><style>p{}</style><script>ignore</script>";
    for tag in ["p", "div", "span", "a href='/about'", "my-element"] {
        let end = tag.split(' ').next().expect("element name");
        let f = parse(&format!("{prefix}<{tag}>Read me</{end}>"));
        assert_eq!((f.meta.title.as_str(), f.meta.author.as_str()), ("Q & A", "Liv"));
        assert_eq!(lines(&f), ["Read me"]);
    }
    for (body, expected) in [("<body><p>Start<p>Finish", vec!["Start", "Finish"]), ("<textarea>scratch</textarea>Read me", vec!["Read me"])] {
        let f = parse(&format!("{prefix}{body}"));
        assert_eq!(f.meta.title, "Q & A");
        assert_eq!(f.meta.author, "Liv");
        assert_eq!(lines(&f), expected);
    }
}

#[test]
fn raw_text_and_short_comments_resume_at_the_right_delimiter() {
    for (tag, false_end) in [("script", "scripted"), ("style", "styles")] {
        let f = parse(&format!("<{tag}>/* </{false_end}> <b>hidden</b> */</{tag}><p>visible"));
        assert_eq!(lines(&f), ["visible"]);
    }
    for end in [">", "->"] {
        let doc = import(&format!("<p>left<!--{end}right<p>tail")).expect("short comment");
        assert_eq!(doc.plain_text(Default::default()), "leftright\ntail");
    }
}

#[test]
fn inline_breaks_and_whitespace_round_trip() {
    let f = parse("<p style='text-align:center'><b style='color:#123456'>Start</b> <a href='https://q.test'>site</a><br>key<wbr>board<wbr>end");
    let p = paragraph(&f.blocks[0]);
    assert_eq!(p.align, Some(Align::Center));
    assert_eq!(p.text(), "Start site\nkey\u{200b}board\u{200b}end");
    let (s, fmt) = run(p, 0);
    assert_eq!((s, fmt.bold, fmt.color), ("Start", true, Some(Rgb(18, 52, 86))));
    assert!(p.inlines.iter().any(|i| matches!(i,Inline::Text(s,f) if s=="site" && f.link.as_deref()==Some("https://q.test"))));
    let output = export(&Document::from_text(" indented")).expect("export text");
    assert!(!output.contains("<p> indented"));
    assert_eq!(import(&output).expect("reopen").plain_text(Default::default()).replace('\u{a0}', " "), " indented");
}

#[test]
fn alternating_leading_breaks_have_bounded_processing_time() {
    let markup = format!("<p>{}payload", "<i><br></i><strong><br></strong>".repeat(100_000));
    let started = std::time::Instant::now();
    assert_eq!(lines(&parse(&markup)), ["payload"]);
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
}
