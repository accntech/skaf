use super::*;
use std::time::{Duration, Instant};

fn read(format: &str, bytes: impl AsRef<[u8]>) -> Document {
    import(format, bytes.as_ref()).expect("registered format").expect("accepted input")
}
fn rendered(format: &str, doc: &Document) -> String {
    String::from_utf8(export(format, doc).expect("registered format").expect("export")).expect("text output")
}
fn timed<T>(seconds: u64, action: impl FnOnce() -> T) -> T {
    let clock = Instant::now();
    let result = action();
    assert!(clock.elapsed() < Duration::from_secs(seconds), "operation took {:?}", clock.elapsed());
    result
}

#[test]
#[cfg_attr(coverage, ignore = "timing requires an uninstrumented build")]
fn recursive_constructs_hit_import_limits_and_equation_scans_finish() {
    for (ext, open, depth, close, needle) in [
        ("html", "<div><table><tr><td>", 5_001, "", "inside"),
        ("rtf", "{\\b ", 100_001, "}", "inside"),
        ("tex", "{\\textbf{", 50_001, "", "inside"),
        ("tex", "\\begin{itemize}\\item ", 10_001, "", "inside"),
    ] {
        let mut data = String::new();
        if ext == "rtf" {
            data.push_str("{\\rtf1 ");
        }
        data.push_str(&open.repeat(depth));
        data.push_str(needle);
        data.push_str(&close.repeat(depth));
        if ext == "rtf" {
            data.push('}');
        }
        assert!(read(ext, &data).plain_text(Default::default()).contains(needle));
    }
    let list = (0..201).map(|n| format!("{}- node\n", "  ".repeat(n))).collect::<String>();
    for source in [format!("{} branch", ">".repeat(10_001)), list, format!("{}{}", "[".repeat(5_001), "](q)".repeat(5_001)), "*w ".repeat(20_001)] {
        read("md", source);
    }
    read("tex", format!("{}entry", "\\begin{tabular}{c}".repeat(2_001)));
    read("tex", format!("$ {}v{} $", "\\frac{".repeat(10_001), "}".repeat(10_001)));
    for (copies, count, column) in [(1, 100_001, "r"), (64, 30, "p{2cm}")] {
        let spec = format!("{}{column}{}", format!("*{{{copies}}}{{").repeat(count), "}".repeat(count));
        assert!(read("tex", format!("\\begin{{tabular}}{{{spec}}}entry\\end{{tabular}}")).plain_text(Default::default()).contains("entry"));
    }
    for (left, right, middle) in [(200_000, 0, ""), (100_000, 100_000, "q")] {
        let equation = format!("{}{middle}{}", "(".repeat(left), ")".repeat(right));
        assert_eq!(timed(10, || crate::latex::linear_to_latex(&equation)), equation);
    }
    for (source, expected) in [("(u)/(v)", r"\frac{u}{v}"), ("((u)/(v))/(w)", r"\frac{\frac{u}{v}}{w}")] {
        assert_eq!(crate::latex::linear_to_latex(source), expected);
    }
    let environments = r"\begin{".repeat(300_001);
    timed(10, || read("tex", environments));
}

#[test]
fn equations_and_bookmarks_export_untrusted_control_words_as_text() {
    let reserved = ["input", "immediate", "write", "bgroup", "egroup", "csname", "endcsname"];
    for word in reserved {
        let source = format!(r"x+\{word} sample");
        let out = crate::latex::linear_to_latex(&source);
        assert!(!out.contains(&format!("\\{word}")));
        if word == "input" {
            assert!(out.contains(r"\backslash input"));
        }
    }
    for text in ["^^5c", "q^^5c", "q^^^^5c", "q^(^^5c)", &format!("{}^^5c{}", "q^(".repeat(45), ")".repeat(45))] {
        assert!(!crate::latex::linear_to_latex(text).contains("^^"));
    }
    for math in [r"\alpha+\sin t+\mathbb C", "q^3^4"] {
        assert_eq!(crate::latex::linear_to_latex(math), math);
    }
    let d = read("tex", r"Guide $\input sample $ \hypertarget{^^5cinput sample ^^5c}{field}.");
    let tex = rendered("tex", &d);
    assert!(!tex.contains(r"\input") && !tex.contains("^^"));
}

#[test]
#[cfg_attr(coverage, ignore = "timing requires an uninstrumented build")]
fn adjacent_labels_scale_and_separated_labels_keep_their_positions() {
    timed(10, || {
        for (macro_text, suffix) in [(r"\label{n}", "end"), ("\\label{n} ", "end"), ("\\hypertarget{n}{} ", "")] {
            let src = format!("{}{suffix}", macro_text.repeat(100_001));
            assert!(read("tex", src).body.len() <= 2);
        }
    });
    let parts = [("north", "Read "), ("east", "this "), ("west", "now.")];
    let body = parts.map(|(id, s)| format!(r"\label{{{id}}}{s}")).concat();
    let d = read("tex", body);
    let p = d.body[0].as_para().expect("paragraph");
    let names: Vec<_> = p
        .objects
        .iter()
        .filter_map(|o| match o {
            InlineObject::BookmarkStart { name } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["north", "east", "west"]);
    assert_eq!(d.plain_text(Default::default()).replace(skaf_docs_model::para::OBJ, ""), "Read this now.");
}

#[test]
fn byte_streams_with_and_without_format_headers_return_a_result() {
    for n in [0, 1, 7, 64, 513, 4096] {
        let mut state = 0xb3d1_5679u32;
        let data: Vec<_> = (0..n)
            .map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                (state >> 20) as u8
            })
            .collect();
        for ext in ["txt", "rtf", "md", "html", "odt", "tex"] {
            let _ = import(ext, &data).expect("registered format");
        }
        for (ext, magic) in [("rtf", b"{\\rtf1".as_slice()), ("odt", b"PK\x03\x04")] {
            let _ = import(ext, &[magic, &data].concat()).expect("registered format");
        }
    }
    let mut archive = skaf_docs_archive::Writer::new();
    archive.add("mimetype", b"application/zip", skaf_docs_archive::Compression::Stored).expect("unrelated ZIP mimetype");
    assert!(import("odt", &archive.finish().expect("zip")).expect("registered ODT").is_err());
}

#[test]
fn malformed_rtf_tokens_and_mixed_shift_jis_bytes_terminate() {
    for body in [
        r"\u-1?\u88888888888?\'qq\bin999999999",
        r"{\pict\pngblip deadbeefxx}",
        r"\trowd\cellx-9\intbl q\cell\row\row\cell",
        "}}}}}{{{{{",
        r"\fs-99999\cf998\f-4 word\par",
    ] {
        let _ = import("rtf", format!("{{\\rtf1 {body}}}").as_bytes()).expect("RTF");
    }
    let mut data = b"{\\rtf1\\ansi\\ansicpg932 ".to_vec();
    data.extend(std::iter::repeat_n(0x93, 200_001));
    data.extend_from_slice(br"\'fa\par\'93");
    read("rtf", data);
}

fn reencode(format: &str, source: &str) {
    let d = read(format, source);
    export(format, &d).expect("registered").expect("re-export");
}
fn roundtrip_words(ext: &str, words: &[String]) -> (String, String) {
    let expected = words.join(" ");
    let encoded = export(ext, &Document::from_text(&expected)).expect("registered").expect("export text");
    (expected, read(ext, encoded).plain_text(Default::default()).trim().to_owned())
}
const HTML_TOKEN: &str =
    r#"(</?(ul|ol|li|p|span style='color:red'|table|tr|td|th|h2|blockquote|pre|b|i|br|a href=x|img src=data:,)>|[a-z&;#<>='" ])"#;
const RTF_TOKEN: &str = r"(\\[a-z]{1,9}-?[0-9]{0,5} ?|\\'[a-f0-9]{2}|\\\*|[{}a-z ;])";
const TEX_TOKEN: &str = r"(\\(begin|end)\{(tabular|itemize|verbatim|center|quote|z)\}|\\[A-Za-z]{1,9}\*?|\\[^A-Za-z]|[{}\[\]$&%~^_#a-z ]|\n\n)";

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig { cases: 128, ..Default::default() })]

    #[test]
    fn markdown_token_streams_can_be_reexported(source in r"[\x20-\x7e\r\n\t]{0,320}") {
        reencode("md", &source);
    }

    #[test]
    fn html_fragments_can_be_reexported(parts in proptest::collection::vec(HTML_TOKEN, 0..=125)) {
        reencode("html", &parts.concat());
    }

    #[test]
    fn rtf_lexemes_can_be_reexported(parts in proptest::collection::vec(RTF_TOKEN, 0..=155)) {
        reencode("rtf", &format!("{{\\rtf1 {}", parts.concat()));
    }

    #[test]
    fn latex_token_streams_can_be_reexported(parts in proptest::collection::vec(TEX_TOKEN, 0..=155)) {
        reencode("tex", &parts.concat());
    }

    #[test]
    fn latex_prose_roundtrips_delimiters(words in proptest::collection::vec(r"[A-Za-z0-9~^\\<>|'.!$&%#{}\x60_-]{1,9}", 1..9)) {
        let (expected, actual) = roundtrip_words("tex", &words);
        proptest::prop_assert_eq!(actual, expected);
    }

    #[test]
    fn markdown_prose_roundtrips_delimiters(words in proptest::collection::vec(r"[0-9a-zA-Z\[\]<>\x60.!#*_-]{1,9}", 1..9)) {
        let (expected, actual) = roundtrip_words("md", &words);
        proptest::prop_assert_eq!(actual, expected);
    }
}

#[test]
fn relative_html_images_use_the_supplied_resource_loader() {
    let source = "<p><img src='images/sky.png' alt='Sky photo' width='60' height='24'></p><p><img src='lost.png' alt='Unseen'></p><p>End</p>";
    let hits = std::cell::RefCell::new(Vec::new());
    let image = Arc::new(png());
    let d = crate::html::import_with(source, &|path| {
        hits.borrow_mut().push(path.to_owned());
        (path == "images/sky.png").then(|| image.clone())
    })
    .expect("resolve images");
    assert_eq!(hits.into_inner(), ["images/sky.png", "lost.png"]);
    assert_eq!(d.media.len(), 1);
    let visible = d.plain_text(Default::default());
    assert!(visible.contains("Unseen") && !visible.contains("Sky photo") && visible.contains("End"));
    assert!(read("html", source).media.is_empty());
}

#[test]
fn chart_descriptions_are_available_as_image_alternatives() {
    let mut d = Document::from_text("Read chart");
    let p = d.para_mut(skaf_docs_model::StoryRef::Body, &skaf_docs_model::Path::top(0)).expect("paragraph");
    let object = InlineObject::Graphic { graphic: Arc::default(), w: 72., h: 36., alt: "Rain totals".into(), float: Default::default() };
    p.insert_object(5, object, &Default::default()).expect("insert");
    for (ext, markup) in [("html", "<img alt=\"Rain totals\">"), ("md", "![Rain totals]()")] {
        assert!(rendered(ext, &d).contains(markup));
    }
    for ext in ["tex", "rtf", "txt"] {
        assert!(!rendered(ext, &d).contains("Rain totals"));
    }
    assert_eq!(para_texts(&d), ["Read chart"]);
}

#[test]
fn decorative_photos_emit_an_empty_accessibility_label() {
    for decorative in [false, true] {
        let mut d = Document::from_text("Watermark ");
        let media = d.add_media(png(), "png");
        let mut float = skaf_docs_model::para::Float::default();
        float.alt.decorative = decorative;
        let img =
            InlineObject::Image { media, w: 32., h: 18., alt: "Beacon".into(), float, crop: Default::default(), fx: Default::default(), ole: None };
        let p = d.para_mut(Default::default(), &skaf_docs_model::Path::top(0)).expect("paragraph");
        p.insert_object(p.len(), img, &Default::default()).expect("picture");
        let label = if decorative { "" } else { "Beacon" };
        for (ext, marker) in [("md", format!("![{label}](")), ("html", format!("alt=\"{label}\""))] {
            let output = rendered(ext, &d);
            assert!(output.contains(&marker));
            assert_eq!(output.contains("Beacon"), !decorative);
        }
    }
}

#[test]
#[cfg_attr(coverage, ignore = "timing requires an uninstrumented build")]
fn truncated_link_tag_and_entity_scans_finish_within_budget() {
    for (ext, token, count) in
        [("md", "*[", 50_001), ("md", "![q](r", 100_001), ("md", "[q](", 100_001), ("md", "<z", 200_001), ("html", "&#", 500_001)]
    {
        let input = token.repeat(count);
        timed(5, || read(ext, input).plain_text(Default::default()));
    }
}

#[test]
#[cfg_attr(coverage, ignore = "timing requires an uninstrumented build")]
fn unique_unmatched_backtick_lengths_are_preserved_in_linear_time() {
    let mut input = String::new();
    let mut total = 0;
    for length in 1..=2000 {
        if !input.is_empty() {
            input.push(' ');
        }
        input.extend(std::iter::repeat_n('`', length));
        total += length;
    }
    for (left, right) in [("", ""), ("[[[[[[[[", "]]]]]]]]"), ("[", "")] {
        let text = format!("{left}{input}{right}");
        let shown = timed(5, || read("md", text).plain_text(Default::default()));
        assert_eq!(shown.bytes().filter(|&b| b == b'`').count(), total);
    }
}

#[test]
fn delimiters_in_link_text_and_code_spans_keep_their_context() {
    let flow = crate::markdown::parse(r"\``q` `` m ` n `` cd ``` ef `r` [v `]` w](https://x.test) [a ` b](https://y.test) ``z");
    let FBlock::Paragraph(p) = &flow.blocks[0] else { panic!("paragraph") };
    let mut code = Vec::new();
    let mut links = std::collections::BTreeMap::<&str, String>::new();
    for inline in &p.inlines {
        if let model::Inline::Text(value, fmt) = inline {
            if fmt.code {
                code.push(value.as_str());
            }
            if let Some(url) = fmt.link.as_deref() {
                links.entry(url).or_default().push_str(value);
            }
        }
    }
    assert_eq!(code, ["q", "m ` n", "r", "]"]);
    assert_eq!(links["https://x.test"], "v ] w");
    assert_eq!(links["https://y.test"], "a ` b");
    assert_eq!(p.text(), "`q m ` n cd ``` ef r v ] w a ` b ``z");
}

#[test]
fn tex_address_arguments_preserve_query_separators() {
    let url = "https://host.test/search?year=2&area=9";
    for (source, label) in [(format!(r"\href{{{url}}}{{find}}"), "find"), (format!(r"\url{{{url}}}"), url)] {
        let blocks = flat(&read("tex", source));
        let mut seen = Vec::new();
        for b in &blocks {
            if let FBlock::Paragraph(p) = b {
                for inline in &p.inlines {
                    if let model::Inline::Text(t, f) = inline {
                        seen.push((t.as_str(), f.link.as_deref()));
                    }
                }
            }
        }
        assert_eq!(seen, [(label, Some(url))]);
    }
}

#[test]
fn earlier_brackets_do_not_consume_the_link_budget() {
    let url = "https://route.test";
    let check = |text: &str, expected: Vec<String>| {
        let f = crate::markdown::parse(text);
        let FBlock::Paragraph(p) = &f.blocks[0] else { panic!("paragraph") };
        let mut got: Vec<_> = p
            .inlines
            .iter()
            .filter_map(|i| match i {
                model::Inline::Text(_, f) => f.link.as_deref(),
                _ => None,
            })
            .collect();
        got.dedup();
        assert_eq!(got, expected);
    };
    check(&format!("Domain [0, 3) see [map]({url})"), vec![url.into()]);
    let refs = (1..=16).map(|i| format!("[{i}] ")).collect::<String>();
    check(&format!("{refs}{}[map]({url})", "road ".repeat(4100)), vec![url.into()]);
    let expected = (0..64).map(|i| format!("{url}/{i}")).collect::<Vec<_>>();
    let source = expected.iter().map(|u| format!("[map]({u}) {}", "spot ".repeat(22))).collect::<String>();
    check(&source, expected);
}

#[test]
fn ordinary_links_images_markup_and_entities_survive_bounded_scanning() {
    let d = read("md", "Visit [a *map*](https://place.test/p(q) plus ![pin](pin.png) & &amp; <b>nearby</b> <https://place.test>.");
    let plain = d.plain_text(Default::default());
    assert!(plain.contains("a map") && plain.contains("& &"));
    let unknown = "z".repeat(48);
    let html = format!("<p>&lt;&amp;&#66;&eacute; &neverknown; &#x42; &{unknown};</p>");
    assert_eq!(read("html", html).plain_text(Default::default()).trim(), format!("<&Bé &neverknown; B &{unknown};"));
}

#[test]
fn html_and_markdown_keep_link_labels_while_filtering_targets() {
    let cases = [
        ("Alpha", "javascript:placeholder", false),
        ("Beta", "jaVa\nScript:placeholder", false),
        ("Gamma", "vbscript:placeholder", false),
        ("Delta", "data:text/plain,placeholder", false),
        ("Site", "https://site.test/read", true),
        ("Post", "mailto:team@site.test", true),
        ("Top", "#list", true),
        ("Next", "news.html", true),
    ];
    let mut p = Paragraph::new();
    for (name, href, _) in cases {
        p.insert_text(p.len(), name, &CharProps { link: Some(href.into()), ..Default::default() }).expect("link label");
        p.insert_text(p.len(), " | ", &Default::default()).expect("separator");
    }
    let mut doc = Document::new();
    doc.body = vec![para_block(p)];
    let html = rendered("html", &doc);
    let md = rendered("md", &doc);
    for output in [&html, &md] {
        let folded = output.to_ascii_lowercase().replace('\n', "");
        for blocked in ["javascript", "vbscript", "data:"] {
            assert!(!folded.contains(blocked));
        }
    }
    for (name, url, allowed) in cases {
        assert!(html.contains(name) && md.contains(name));
        assert_eq!(html.contains(&format!(">{name}</a>")), allowed);
        assert_eq!(md.contains(&format!("[{name}](")), allowed);
        if allowed {
            assert!(html.contains(&format!("<a href=\"{url}\">{name}</a>")));
            assert!(md.contains(&format!("[{name}]({url})")));
        }
    }
}
