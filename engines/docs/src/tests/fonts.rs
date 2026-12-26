//! Font commands, document-scoped faces, and reporting against the laid-out text.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use skaf_docs_model::props::ThemeFont;
use skaf_docs_model::{CharProps, Document, Paragraph, Part, PartKind, Path as DocPath, Pos, StoryRef, para_block};

use crate::Session;
use crate::cmd::font::{self, MissingFont};
use crate::cmd::insert::base64_encode;

const MONO: &str = "JetBrains Mono";
const MONO_FILE: &str = "JetBrainsMono-Regular.ttf";
const PROBE: &str = "lilies fill little tins";
const GONE: &str = "Skaf Fixture Absent Family";

fn call(session: &mut Session, command: &str, args: Value) -> Value {
    session.run(command, &args).unwrap_or_else(|error| panic!("{command}: {error}"))
}

fn bare(session: &mut Session, command: &str) -> Value {
    call(session, command, json!({}))
}

fn body(blocks: impl IntoIterator<Item = Paragraph>) -> Document {
    let mut doc = Document::new();
    doc.body = blocks.into_iter().map(para_block).collect();
    doc
}

fn text(content: &str, family: &str) -> Paragraph {
    Paragraph::with_text(content, CharProps { font: Some(family.into()), ..Default::default() })
}

fn missing(doc: Document) -> Vec<MissingFont> {
    let mut session = Session::new(doc);
    let plan = session.layout();
    font::missing_fonts(&session.doc, &plan)
}

fn names(list: &[MissingFont]) -> Vec<&str> {
    list.iter().map(|item| item.font.as_str()).collect()
}

fn choose_font(session: &mut Session, name: &str) {
    call(session, "format.font", json!({"name": name}));
}

fn range(session: &mut Session, first: usize, last: usize) {
    call(session, "select.range", json!({"anchor":Pos::body(0,first), "focus":Pos::body(0,last)}));
}

#[test]
fn format_state_resolves_theme_fonts_then_compares_the_selected_runs() {
    let mut doc = Document::from_text("漢字文");
    let limit = ["漢".len(), "漢字".len()];
    {
        let defaults = &mut Arc::make_mut(&mut doc.styles).default_chr;
        defaults.font = Some("Fixture Latin".into());
        defaults.font_ea = Some("Times New Roman".into());
        let para = doc.para_mut(StoryRef::Body, &DocPath::top(0)).unwrap();
        para.format(0, limit[1], &|p| p.font_ea_theme = Some(ThemeFont::MinorEastAsia)).unwrap();
        para.format(limit[0], limit[1], &|p| p.font = Some("Second Latin".into())).unwrap();
    }
    for theme in [false, true] {
        let mut subject = doc.clone();
        if theme {
            subject.passthrough.insert(skaf_docs_model::interop::THEME_FONTS.into(), Arc::new(b"minor\tface\tea\tFixture CJK\n".to_vec()));
        }
        let mut session = Session::new(subject);
        for (start, stop, fallback) in [(0, limit[0], "Fixture Latin"), (limit[0], limit[1], "Second Latin")] {
            range(&mut session, start, stop);
            assert_eq!(bare(&mut session, "format.state")["fontEastAsia"], if theme { "Fixture CJK" } else { fallback });
        }
        range(&mut session, 0, limit[1]);
        let together = bare(&mut session, "format.state");
        assert_eq!(together["fontEastAsia"], if theme { json!("Fixture CJK") } else { Value::Null });
        bare(&mut session, "select.all");
        assert!(bare(&mut session, "format.state")["fontEastAsia"].is_null());
    }
}

fn fixture_face(filename: &str, source: &str, target: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").join(filename);
    let mut bytes = std::fs::read(path).unwrap();
    let read32 = |bytes: &[u8]| u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    let count = usize::from(u16::from_be_bytes(bytes[4..6].try_into().unwrap()));
    let directory = bytes[12..][..16 * count].as_chunks::<16>().0.iter().find(|row| &row[..4] == b"name").unwrap();
    let start = read32(&directory[8..]);
    let end = start + read32(&directory[12..]);
    let table = &mut bytes[start..end];
    let utf16 = |value: &str| value.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    for (from, to) in [(utf16(source), utf16(target)), (source.as_bytes().to_vec(), target.as_bytes().to_vec())] {
        assert_eq!(from.len(), to.len());
        let hits: Vec<_> = table.windows(from.len()).enumerate().filter_map(|(offset, bytes)| (bytes == from).then_some(offset)).collect();
        for offset in hits {
            table[offset..offset + to.len()].copy_from_slice(&to);
        }
    }
    bytes
}

fn x_at_end(session: &mut Session, value: &str) -> f32 {
    session.layout().caret_on(&Pos::body(0, value.len()), 0).unwrap().x
}

fn install(session: &mut Session, filename: &str, font: &[u8]) -> Value {
    call(session, "font.add", json!({"name":filename,"data":base64_encode(font)}))
}

#[test]
fn installing_and_removing_a_font_relayouts_the_existing_document() {
    let family = "Active Face 42";
    let mut session = Session::new(body([text(PROBE, family)]));
    let expected = x_at_end(&mut Session::new(body([text(PROBE, MONO)])), PROBE);
    let original = x_at_end(&mut session, PROBE);
    let snapshot = session.doc.clone();
    assert!((expected - original).abs() > 1.0);
    let bytes = fixture_face(MONO_FILE, MONO, family);
    let registered = install(&mut session, "active.ttf", &bytes);
    assert_eq!(registered["families"], json!([family]));
    assert_eq!(registered["faces"][0]["style"], "Regular");
    assert_eq!(session.doc, snapshot);
    assert!((x_at_end(&mut session, PROBE) - expected).abs() < 0.01);

    let all = call(&mut session, "font.list", json!({"all":true}));
    assert!(all["fonts"].as_array().unwrap().iter().any(|font| font["families"] == json!([family])));
    assert!(all["families"].as_array().unwrap().iter().any(|listed| listed == family));
    assert!(crate::io::save_bytes("font.pdf", &session.doc).unwrap().starts_with(b"%PDF"));
    let repeated = session.run("font.add", &json!({"name":"again.ttf","data":base64_encode(&bytes)})).unwrap_err();
    assert!(repeated.to_string().contains("already available"));

    let removal = call(&mut session, "font.remove", json!({"family":family}));
    assert_eq!(removal["removed"].as_array().unwrap().len(), 1);
    assert_eq!(session.doc, snapshot);
    assert!((x_at_end(&mut session, PROBE) - original).abs() < 0.01);
    assert!(session.run("font.remove", &json!({"family":family})).is_err());
}

#[test]
fn unrelated_fonts_leave_sample_layout_unchanged() {
    let mut session = Session::new(crate::sample::sample_document());
    let capture = |session: &mut Session| {
        let layout = session.layout();
        let positions = (0..session.doc.body.len().min(12))
            .filter_map(|index| {
                let caret = layout.caret_on(&Pos::body(index, 0), 0)?;
                Some((caret.page, caret.x, caret.top))
            })
            .collect::<Vec<_>>();
        (layout.pages.len(), positions)
    };
    let (page_count, points) = capture(&mut session);
    assert!(!points.is_empty());
    let bytes = fixture_face("SourceSerif4-Bold.ttf", "Source Serif 4", "Fixture Serif4");
    install(&mut session, "unused.ttf", &bytes);
    assert_eq!(capture(&mut session), (page_count, points));
}

#[test]
fn rejected_inputs_and_ui_font_requests_do_not_mutate_the_document() {
    let mut session = Session::new(Document::new());
    let before = session.doc.clone();
    for input in [
        json!({"data":base64_encode(b"not an SFNT")}),
        json!({"data":"%%%%"}),
        json!({"data":base64_encode(b"wOF2\0\x01\0\0\xff\xff\xff\xff")}),
        json!({"path":"/nonexistent/fixture.ttf"}),
        json!({"path":env!("CARGO_MANIFEST_DIR")}),
        json!({"path":concat!(env!("CARGO_MANIFEST_DIR"),"/Cargo.toml")}),
        json!({"url":"https://fonts.googleapis.com/css2?family=Roboto"}),
    ] {
        assert!(session.run("font.add", &input).is_err(), "{input}");
    }
    for request in [json!({}), json!({"family":"Source Sans 3"})] {
        assert!(session.run("font.remove", &request).is_err());
    }
    for (command, picker) in [("font.add", "addFont"), ("font.loadSystem", "loadSystemFonts")] {
        let previous = session.ui_requests.len();
        assert_eq!(bare(&mut session, command)["pending"], true);
        assert!(session.ui_requests[previous..].iter().any(|request| request["open"] == picker));
    }
    assert_eq!(session.doc, before);
}

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const ZERO: &str = "{00000000-0000-0000-0000-000000000000}";
const GUID: &str = "{01AB23CD-45EF-6789-ABCD-EFAB01234567}";

fn relation(kind: &str, target: &str) -> String {
    format!(r#"<Relationships xmlns="{REL}"><Relationship Id="related" Type="{R}/{kind}" Target="{target}"/></Relationships>"#)
}

fn docx_font(family: &str, data: Option<(&[u8], bool, bool)>, sample: &str) -> Vec<u8> {
    let mut zip = skaf_docs_archive::Writer::new();
    let mut write = |name: &str, bytes: &[u8]| zip.add(name, bytes, skaf_docs_archive::Compression::Deflated).unwrap();
    write("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="ttf" ContentType="application/x-font-ttf"/><Default Extension="odttf" ContentType="application/vnd.openxmlformats-officedocument.obfuscatedFont"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/fontTable.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml"/></Types>"#);
    write("_rels/.rels", relation("officeDocument", "word/document.xml").as_bytes());
    write("word/_rels/document.xml.rels", relation("fontTable", "fontTable.xml").as_bytes());
    write("word/document.xml", format!(r#"<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:rPr><w:rFonts w:hAnsi="{family}" w:ascii="{family}"/><w:sz w:val="20"/></w:rPr><w:t>{sample}</w:t></w:r></w:p></w:body></w:document>"#).as_bytes());
    let mut declaration = String::new();
    if let Some((source, odttf, subset)) = data {
        let mut binary = source.to_vec();
        let (ext, key) = if odttf {
            let mask: [u8; 16] = [0x67, 0x45, 0x23, 0x01, 0xAB, 0xEF, 0xCD, 0xAB, 0x89, 0x67, 0xEF, 0x45, 0xCD, 0x23, 0xAB, 0x01];
            for (byte, xor) in binary[..32].iter_mut().zip(mask.into_iter().cycle()) {
                *byte ^= xor;
            }
            ("odttf", GUID)
        } else {
            ("ttf", ZERO)
        };
        let target = format!("fonts/fixture.{ext}");
        write("word/_rels/fontTable.xml.rels", relation("font", &target).as_bytes());
        write(&format!("word/{target}"), &binary);
        declaration = format!(r#"<w:embedRegular r:id="related" w:fontKey="{key}" w:subsetted="{}"/>"#, u8::from(subset));
    }
    let table = format!(r#"<w:fonts xmlns:w="{W}" xmlns:r="{R}"><w:font w:name="{family}">{declaration}</w:font></w:fonts>"#);
    write("word/fontTable.xml", table.as_bytes());
    zip.finish().unwrap()
}

#[test]
fn embedded_fonts_cover_plain_obfuscated_and_subset_package_variants() {
    let render = |family: &str, data: Option<(&[u8], bool, bool)>| {
        let package = docx_font(family, data, PROBE);
        let doc = crate::io::open_bytes("font.docx", &package).unwrap();
        assert_eq!(doc.body[0].as_para().unwrap().runs[0].props.font.as_deref(), Some(family));
        x_at_end(&mut Session::new(doc), PROBE)
    };
    let bundled = render(MONO, None);
    for (family, internal, obfuscated, subset) in [
        ("Fixture Font 1", "Fixture Font 1", false, false),
        ("Fixture Font 2", "Fixture Font 2", true, false),
        ("ABCDXY+Doc Face", "__FNT_SUBSET_3", true, true),
    ] {
        let absent = render(family, None);
        let bytes = fixture_face(MONO_FILE, MONO, internal);
        let present = render(family, Some((&bytes, obfuscated, subset)));
        assert!((absent - bundled).abs() > 1.0, "{family}");
        assert!((present - bundled).abs() < 0.01, "{family}");
    }
}

#[test]
fn font_box_and_report_agree_for_a_selected_missing_family() {
    let mut session = Session::new(body([text("Known", MONO), text("Other", MONO)]));
    bare(&mut session, "select.all");
    assert!(bare(&mut session, "format.state")["fontShownAs"].is_null());
    assert_eq!(bare(&mut session, "font.missing")["missing"], json!([]));
    call(&mut session, "select.text", json!({"text":"Other"}));
    choose_font(&mut session, GONE);
    let state = bare(&mut session, "format.state");
    let substitute = state["fontShownAs"].as_str().unwrap();
    assert_eq!(state["font"], GONE);
    assert!(!substitute.is_empty() && substitute != GONE);
    let report = bare(&mut session, "font.missing");
    assert_eq!(report["missing"].as_array().unwrap().len(), 1);
    assert_eq!(report["missing"][0]["font"], GONE);
    assert_eq!(report["missing"][0]["shownAs"], json!([substitute]));
    bare(&mut session, "select.all");
    assert!(bare(&mut session, "format.state")["fontShownAs"].is_null());
}

#[test]
fn missing_style_fonts_are_reported_once_text_uses_them() {
    for active in [false, true] {
        let mut doc = Session::new(Document::from_text("Document"));
        let style = "Catalog fixture";
        call(&mut doc, "styles.create", json!({"name":style}));
        call(&mut doc, "styles.modify", json!({"style":style,"chr":{"font":GONE}}));
        call(&mut doc, "para.style", json!({"style":if active { style } else { "Normal" }}));
        if !active {
            bare(&mut doc, "select.all");
            choose_font(&mut doc, MONO);
        }
        let state = bare(&mut doc, "font.missing");
        let reported = state["missing"].as_array().unwrap();
        if active {
            assert_eq!(reported.len(), 1);
            assert_eq!(reported[0]["font"], GONE);
        } else {
            assert!(reported.is_empty());
        }
    }
}

#[test]
fn only_distinct_families_in_visible_reachable_text_are_reported() {
    let invisible = " \u{FFFC}\t\u{200B}\u{FEFF}\u{FE0F}\u{3164}\u{034F}";
    let mut doc = body([
        text("alpha", GONE),
        text("beta", &GONE.to_lowercase()),
        text("gamma", MONO),
        text(invisible, "Invisible Font Fixture"),
        Paragraph::with_text("hidden", CharProps { font: Some("Hidden Fixture".into()), hidden: Some(true), ..Default::default() }),
    ]);
    doc.parts.insert(77, Part::new(PartKind::TextBox, vec![para_block(text("detached", "Unlinked Fixture"))], Default::default()));
    let tally = missing(doc);
    assert_eq!(tally.len(), 1);
    assert!(tally[0].font.eq_ignore_ascii_case(GONE));
    assert!(!tally[0].shown_as.is_empty());
}

#[test]
fn metric_compatibility_reflects_the_body_face_even_with_emoji_fallback() {
    let tally = missing(body([text("Letters 😀", "Arial"), text("Other", GONE)]));
    assert!(!tally.iter().find(|item| item.font == GONE).unwrap().metric_compatible);
    let arial = tally.iter().find(|item| item.font == "Arial");
    let replaced = font::shown_as(&Document::new(), "Arial");
    assert_eq!(arial.map(|item| item.metric_compatible), replaced.as_ref().map(|family| skaf_docs_fonts::word::metric_compatible("Arial", family)));
}

#[test]
fn roman_font_hints_are_reported_with_the_resolved_cambria_face() {
    let mut doc = body([text("Letters", GONE)]);
    doc.settings.roman_fonts.push(GONE.into());
    let selected = skaf_docs_fonts::word::resolve("Cambria", false, false).face.get().family.clone();
    let tally = missing(doc.clone());
    assert_eq!(names(&tally), [GONE]);
    assert_eq!(tally[0].shown_as, [selected.as_str()]);
    assert!(!tally[0].metric_compatible);
    let mut session = Session::new(doc);
    bare(&mut session, "select.all");
    assert_eq!(bare(&mut session, "format.state")["fontShownAs"], selected);
}

#[test]
fn reports_track_the_script_slot_that_contributed_characters() {
    let east = "Fixture Asian Missing";
    let latin = "Fixture Latin Missing";
    for (value, basic, cjk, names_expected) in [
        ("abc", MONO, Some(east), vec![]),
        ("abc 日本語", MONO, Some(east), vec![east]),
        ("日本語", latin, Some(east), vec![east]),
        ("abc 日本語", latin, Some(east), vec![east, latin]),
        ("日本語", latin, None, vec![latin]),
    ] {
        let tally = missing(body([Paragraph::with_text(
            value,
            CharProps { font: Some(basic.into()), font_ea: cjk.map(String::from), ..Default::default() },
        )]));
        assert_eq!(names(&tally), names_expected);
        assert!(tally.iter().all(|item| !item.shown_as.is_empty() && !item.metric_compatible));
    }
}

#[test]
fn intentional_symbols_are_excluded_even_in_a_complex_script_slot() {
    let tally = missing(body([
        text("\u{F0B7}", "Symbol"),
        text("\u{F0FC}", "Wingdings"),
        Paragraph::with_text("سلام", CharProps { font: Some(MONO.into()), font_cs: Some("Symbol".into()), ..Default::default() }),
    ]));
    assert!(tally.is_empty());
    let mut session = Session::new(body([text("\u{F0FC}", "Wingdings")]));
    bare(&mut session, "select.all");
    if skaf_docs_fonts::word::resolve("Wingdings", false, false).substituted {
        assert!(bare(&mut session, "format.state")["fontShownAs"].is_string());
    }
    assert_eq!(bare(&mut session, "font.missing")["missing"], json!([]));
}

#[test]
fn command_search_reports_names_then_summarizes_overflow() {
    for count in [1, 40] {
        let mut session = Session::new(body((0..count).map(|index| text("Sample", &format!("Fixture Missing {index:02}")))));
        let results = bare(&mut session, "font.missing");
        assert_eq!(results["missing"].as_array().unwrap().len(), count);
        assert!(session.status.contains("Fixture Missing 00"));
        if count > 1 {
            assert!(session.status.ends_with(" and 35 more"));
            assert!(session.status.len() < 300);
        }
    }
}

#[test]
fn defaults_choose_bundled_inter_with_real_bold_and_italic_faces() {
    let doc = body([Paragraph::with_text("Text", CharProps::default())]);
    for style in [None, Some("Heading1")] {
        assert_eq!(doc.styles.resolve_char(style, &CharProps::default()).font, "Inter");
    }
    assert!(missing(doc).is_empty());
    for bold in [false, true] {
        for italic in [false, true] {
            let loaded = skaf_docs_fonts::word::resolve("Inter", bold, italic);
            assert!(!loaded.substituted && !loaded.synth_bold && !loaded.synth_italic);
            let font = loaded.face.get();
            assert_eq!(font.family, "Inter");
            assert_eq!((font.weight >= 700.0, font.italic), (bold, italic));
        }
    }
}

#[test]
fn published_download_metadata_is_exposed_for_known_missing_families() {
    let installed = skaf_docs_fonts::FontDb::global().has_family("Aptos");
    let doc = body([text("Licensed publishing", "Aptos"), text("Unknown fixture", GONE)]);
    let tally = missing(doc.clone());
    assert!(tally.iter().find(|item| item.font == GONE).unwrap().download.is_none());
    let mut session = Session::new(doc);
    let response = bare(&mut session, "font.missing");
    let list = response["missing"].as_array().unwrap();
    assert!(list.iter().find(|entry| entry["font"] == GONE).unwrap().get("download").is_none());
    if installed {
        assert!(!list.iter().any(|entry| entry["font"] == "Aptos"));
    } else {
        assert_eq!(tally.iter().find(|item| item.font == "Aptos").unwrap().download.as_ref().unwrap().publisher(), "Microsoft");
        let details = &list.iter().find(|entry| entry["font"] == "Aptos").unwrap()["download"];
        assert_eq!(details["publisher"], "Microsoft");
        assert_eq!(details["restricted"], false);
        assert!(details["url"].as_str().unwrap().starts_with("https://www.microsoft.com/"));
    }
}

#[test]
fn long_and_padded_names_obey_reporting_limits_and_key_identity() {
    let unicode = format!("Fixture {}", "é".repeat(100_000));
    let padded = format!("   Fixture {}", "x".repeat(400));
    for (index, source) in [unicode, padded].into_iter().enumerate() {
        let doc = body([text("Letters", &source)]);
        let reports = missing(doc.clone());
        assert_eq!(reports.len(), 1);
        let visible = &reports[0].font;
        assert!(visible.chars().count() <= 256);
        if index == 1 {
            assert_eq!(font::font_key(&source), font::font_key(visible));
            let mut session = Session::new(doc);
            bare(&mut session, "font.missing");
            assert!(session.status.chars().count() < 80);
        }
    }
    let arial = missing(body([text("Visible", "Arial ")]));
    if let Some(found) = arial.iter().find(|item| item.font == "Arial") {
        let drawn = found.shown_as.first().unwrap();
        assert_eq!(found.metric_compatible, skaf_docs_fonts::word::metric_compatible("Arial", drawn));
    }
    assert!(missing(body([text("Text", " "), text("More", "\t")])).is_empty());
}

#[test]
fn font_report_caps_distinct_substitutions() {
    let doc = body((0..3000).map(|index| text("x", &format!("Fixture missing face {index}"))));
    let tally = missing(doc);
    assert!((1..=skaf_docs_layout::MAX_SUBSTITUTED).contains(&tally.len()));
    let unique: std::collections::HashSet<_> = tally.iter().map(|entry| entry.font.as_str()).collect();
    assert_eq!(unique.len(), tally.len());
}

#[test]
fn invisible_characters_do_not_count_as_typeset() {
    for (sample, expect) in [("a日€😀", true), (" \t\u{FFFC}\u{00AD}\u{200B}\u{FE0F}\u{3164}\u{FFF0}\u{1BCA0}\u{E0041}", false)] {
        for glyph in sample.chars() {
            assert_eq!(skaf_docs_layout::para::draws_something(glyph), expect, "U+{:04X}", glyph as u32);
        }
    }
}

#[test]
fn an_east_asian_slot_reports_the_same_fallback_as_layout() {
    let east = "Fixture Unknown Mincho";
    let mut doc = body([Paragraph::with_text("日", CharProps { font: Some(MONO.into()), font_ea: Some(east.into()), ..Default::default() })]);
    doc.settings.roman_fonts = vec![east.into()];
    let shown = font::east_asian_shown_as(&doc, east, MONO).unwrap();
    assert!(font::east_asian_shown_as(&doc, MONO, MONO).is_none());
    let result = missing(doc);
    assert_eq!(names(&result), [east]);
    assert_eq!(result[0].shown_as, [shown]);
}

#[test]
fn semicolon_fallback_lists_retain_candidate_order_and_docx_value() {
    let db = skaf_docs_fonts::FontDb::global();
    let office = "Liberation Sans;Arial";
    let document = body([text("Letters", office)]);
    let installed = db.has_family("Liberation Sans") || db.has_family("Arial");
    let bytes = crate::io::save_bytes("fallback.docx", &document).unwrap();
    let loaded = skaf_docs_docx::read(&bytes).unwrap();
    assert_eq!(loaded.body[0].as_para().unwrap().runs[0].props.font.as_deref(), Some(office));
    if installed {
        assert!(missing(document).is_empty());
        assert!(missing(loaded).is_empty());
    }
    assert!(missing(body([text("Letters", "NonExistentSans123;Source Sans 3")])).is_empty());
    for (list, usable) in [
        ("NonExistentSans123;Times New Roman", db.has_family("Times New Roman") || db.has_family("NonExistentSans123")),
        ("NonExistentSans123;NonExistentSerif123", false),
    ] {
        if usable {
            continue;
        }
        let result = missing(body([text("Letters", list)]));
        assert_eq!(names(&result), [list]);
        let drawn = &result[0].shown_as[0];
        assert!(drawn.contains("Serif") || ["Times", "Times New Roman", "Tinos", "Caladea", "Georgia"].contains(&drawn.as_str()), "{drawn}");
    }
}

#[test]
fn embedding_lifetime_follows_documents_and_their_last_snapshot() {
    let name = "Fixture Life 4";
    let source = fixture_face(MONO_FILE, MONO, name);
    let blob = docx_font(name, Some((&source, false, false)), "Retained");
    let open = || crate::io::open_bytes("retained.docx", &blob).unwrap();
    let db = skaf_docs_fonts::FontDb::global();
    assert!(!db.has_family(name));
    let a = open();
    let b = open();
    let undo = a.clone();
    let face = skaf_docs_fonts::word::resolve(name, false, false).face;
    assert_eq!(face.family, name);
    for document in [a, b] {
        drop(document);
        assert!(db.has_family(name));
    }
    drop(undo);
    assert!(!db.has_family(name));
    assert_ne!(face.glyph_for('A'), 0);
    assert_ne!(skaf_docs_fonts::word::resolve(name, false, false).face.id(), face.id());
}
