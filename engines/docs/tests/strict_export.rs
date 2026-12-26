//! End-to-end strict export contract. Each case owns a temporary directory,
//! including when a command is expected to fail before opening the output.
use serde_json::{Value, json};
use skaf_docs_engine::{CmdError, Session};
use skaf_docs_fonts::{FontDb, word};
use skaf_docs_model::{Document, MissingPicture, MissingPictureReason, PagePicture, Watermark};
use std::{
    fs,
    path::Path,
    sync::{Arc, OnceLock},
};

fn open(doc: Document) -> Session {
    assert!(FontDb::init_test_fonts());
    Session::new(doc)
}

fn absent(n: usize) -> &'static str {
    static SAMPLE: OnceLock<String> = OnceLock::new();
    let available = SAMPLE.get_or_init(|| {
        assert!(FontDb::init_test_fonts());
        let font = word::resolve(&Document::default().settings.minor_font, false, false).face;
        let db = FontDb::global();
        (0x40000..0x50000)
            .filter_map(char::from_u32)
            .filter(|&ch| !font.covers(ch) && db.fallback_styled(ch, font.id(), false, false).is_none() && db.fallback_for(ch, font.id()).is_none())
            .take(300)
            .collect()
    });
    // All scalars in plane four occupy exactly four UTF-8 bytes.
    &available[..4 * n]
}
fn code(c: char) -> String {
    format!("U+{:04X}", u32::from(c))
}
fn broken() -> Session {
    open(Document::from_text(&format!("a{}b", absent(1))))
}
fn inspect(session: &mut Session) -> Value {
    session.run("file.strictReport", &json!({})).unwrap()
}

fn reject(session: &mut Session, path: &Path, cmd: &str) -> String {
    let previous = fs::read(path).ok();
    let error = session.run(cmd, &json!({"strict":true,"path":path})).unwrap_err();
    assert_eq!(fs::read(path).ok(), previous, "{cmd}");
    match error {
        CmdError::Failed(reason) if reason.starts_with("strict: ") => reason,
        other => panic!("unexpected {cmd} failure {other:?}"),
    }
}

#[test]
fn strict_refuses_an_uncovered_character_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = broken();
    let label = code(absent(1).chars().next().unwrap());
    for (ext, command) in [("pdf", "file.exportPdf"), ("png", "file.exportPng")] {
        let output = dir.path().join(format!("result.{ext}"));
        for cmd in [command, "file.save", "file.saveAs"] {
            let reason = reject(&mut session, &output, cmd);
            assert!(reason.contains(&format!("{label} (×1)")), "{reason}");
        }
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_refusal_leaves_an_existing_output_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("existing.pdf");
    fs::write(&target, b"keep previous export").unwrap();
    reject(&mut broken(), &target, "file.exportPdf");
}

#[test]
fn a_refused_save_leaves_the_stamps_path_and_dirty_flag_alone() {
    let temp = tempfile::tempdir().unwrap();
    let mut s = broken();
    s.dirty = true;
    let before = serde_json::to_vec(&s.doc).unwrap();
    reject(&mut s, &temp.path().join("draft.pdf"), "file.save");
    assert_eq!(before, serde_json::to_vec(&s.doc).unwrap());
    assert!(s.path.is_none() && s.dirty);
}

fn output(s: &mut Session, cmd: &str, ext: &str, strict: Option<bool>) -> Vec<u8> {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(format!("export.{ext}"));
    let mut args = json!({"path":path});
    if let Some(on) = strict {
        args["strict"] = json!(on)
    }
    s.run(cmd, &args).unwrap();
    let data = fs::read(path).unwrap();
    let magic: &[u8] = if ext == "pdf" { b"%PDF-" } else { b"\x89PNG" };
    assert!(data.starts_with(magic));
    data
}

#[test]
fn strict_passes_and_writes_when_nothing_is_missing() {
    let mut s = open(Document::from_text("Annual report"));
    for (ext, cmd) in [("png", "file.exportPng"), ("pdf", "file.exportPdf")] {
        for operation in [cmd, "file.save"] {
            output(&mut s, operation, ext, Some(true));
        }
    }
}
#[test]
fn strict_passes_a_document_the_same_pdf_as_without_it() {
    let mut s = open(Document::from_text("A short page"));
    let sizes = [None, Some(true)].map(|mode| output(&mut s, "file.exportPdf", "pdf", mode).len());
    assert_eq!(sizes[0], sizes[1]);
}
#[test]
fn strict_is_for_pdf_and_png_outputs_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open(Document::from_text("Draft"));
    for ext in ["docx", "txt", "odt", "html", "jpg"] {
        let command = if ext == "jpg" { "file.exportPng" } else { "file.save" };
        let path = dir.path().join(format!("unsupported.{ext}"));
        let outcome = s.run(command, &json!({"strict":true,"path":path}));
        assert!(matches!(outcome, Err(CmdError::Params(_))), "{outcome:?}");
        assert!(!path.exists());
    }
}
#[test]
fn strict_report_has_the_schema_1_shape() {
    let mut report = json!({"schema":1,"strict":"passed","missing_glyphs":[],"missing_pictures":[],"total_missing_pictures":0,
       "total_missing_glyphs":0,"truncated":false,"pictures_truncated":false,"glyphs_truncated":false});
    assert_eq!(inspect(&mut open(Document::from_text("OK"))), report);
    let missing = absent(1);
    let mut sample = open(Document::from_text(&format!("{missing} and {missing}")));
    report["strict"] = json!("failed");
    report["missing_glyphs"] = json!([{"count":2,"cp":code(missing.chars().next().unwrap())}]);
    report["total_missing_glyphs"] = json!(1);
    assert_eq!(inspect(&mut sample), report);
    assert_eq!(sample.run("file.strictReport", &json!({"page":1})).unwrap(), report);
    assert!(matches!(sample.run("file.strictReport", &json!({"page":99})), Err(CmdError::Params(_))));
}
#[test]
fn strict_report_changes_nothing() {
    let mut s = broken();
    let snapshot = serde_json::to_vec(&s.doc).unwrap();
    let first = inspect(&mut s);
    assert_eq!(first, inspect(&mut s));
    assert!(!s.dirty);
    assert_eq!(snapshot, serde_json::to_vec(&s.doc).unwrap());
}
fn background(text: &str, width: Option<u32>) -> Session {
    let mut doc = Document::from_text(text);
    let data = width.map_or_else(
        || b"unrecognized data".to_vec(),
        |w| {
            let pixels = image::RgbaImage::from_pixel(w, 8, image::Rgba([3, 90, 189, 255]));
            skaf_docs_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(pixels), image::ImageFormat::Png).unwrap()
        },
    );
    let media = "backdrop.png".to_string();
    doc.media.insert(media.clone(), Arc::new(data));
    doc.settings.page_picture = Some(PagePicture { image: From::from((media, String::new())), fill_type: "stretch".into() });
    open(doc)
}

#[test]
fn an_undecodable_page_background_picture_is_refused_for_pdf_and_png() {
    let temp = tempfile::tempdir().unwrap();
    let mut s = background("Cover", None);
    let report = inspect(&mut s);
    assert_eq!(report["strict"], "failed");
    assert_eq!(report["missing_pictures"], json!([{"part":"backdrop.png","source_part":"background","reason":"unsupported_format"}]));
    for (cmd, name) in [("file.exportPng", "missing.png"), ("file.save", "empty.png"), ("file.exportPdf", "missing.pdf")] {
        assert!(reject(&mut s, &temp.path().join(name), cmd).contains("backdrop.png (background)"));
    }
}
#[test]
fn a_decodable_page_background_picture_passes() {
    assert_eq!(inspect(&mut background("Page", Some(8)))["strict"], "passed");
}
#[test]
fn a_picture_wider_than_the_pdf_draws_is_refused_for_pdf_only() {
    let mut s = background("Landscape", Some(40_000));
    assert_eq!(inspect(&mut s)["strict"], "failed");
    let raster = s.run("file.strictReport", &json!({"page":1})).unwrap();
    assert_eq!(raster["strict"], "passed");
}
#[test]
fn watermark_text_no_font_can_draw_is_refused_and_latin_passes() {
    let marked = |label: &str| {
        let mut doc = Document::from_text("Page");
        doc.settings.watermark = Some({
            let mut mark = Watermark::default();
            mark.typography.text = label.to_string();
            mark
        });
        open(doc)
    };
    let temp = tempfile::tempdir().unwrap();
    let mut bad = marked(absent(2));
    let mut good = marked("INTERNAL");
    assert_eq!(inspect(&mut good)["strict"], "passed");
    let report = inspect(&mut bad);
    assert_eq!(report["strict"], "failed");
    let entries = report["missing_glyphs"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    for (entry, c) in entries.iter().zip(absent(2).chars()) {
        assert_eq!(entry["cp"], code(c))
    }
    for (cmd, ext) in [("file.exportPdf", "pdf"), ("file.exportPng", "png")] {
        reject(&mut bad, &temp.path().join(format!("stamp.{ext}")), cmd);
        output(&mut good, cmd, ext, Some(true));
    }
}
#[test]
fn wordart_text_effects_keep_their_glyphs_in_the_check() {
    use skaf_docs_model::{CharProps, Paragraph, para_block};
    let effects = CharProps { outline: Some(true), shadow: Some(true), ..Default::default() };
    let mut doc = Document::new();
    doc.body = std::iter::once(para_block(Paragraph::with_text(&format!("A{}X", absent(1)), effects))).collect();
    let report = inspect(&mut open(doc));
    assert_eq!(report["missing_glyphs"][0]["cp"], code(absent(1).chars().next().unwrap()));
}
#[test]
fn each_list_says_for_itself_that_it_was_cut() {
    let report = inspect(&mut background(absent(300), None));
    assert_eq!(report["missing_glyphs"].as_array().unwrap().len(), 256);
    assert_eq!(report["glyphs_truncated"], true);
    assert_eq!(report["truncated"], true);
    assert_eq!(report["pictures_truncated"], false);
    assert_eq!(report["total_missing_glyphs"], 300);
    assert_eq!(report["total_missing_pictures"], 1);
    let lines = skaf_docs_engine::strict::lines_from_json(&report);
    assert!(lines[0].starts_with("strict: 300 characters cannot be drawn (first 256 listed): "));
    assert!(lines[0].ends_with(", …") && !lines[1].contains('…'));
}
#[test]
fn a_truncated_report_carries_totals_past_the_cap() {
    let mut doc = Document::from_text(absent(300));
    for n in (0..300).chain(0..300) {
        doc.missing_pictures.push(MissingPicture::new(
            format!("word/media/item-{n}.jpg"),
            "word/document.xml".into(),
            MissingPictureReason::MissingPart,
        ));
    }
    let report = inspect(&mut open(doc));
    for name in ["pictures", "glyphs"] {
        assert_eq!(report[format!("missing_{name}")].as_array().unwrap().len(), 256);
        assert_eq!(report[format!("total_missing_{name}")], 300);
        assert_eq!(report[format!("{name}_truncated")], true);
    }
    assert_eq!(report["truncated"], true);
    assert_eq!(report["missing_pictures"][0]["reason"], "missing_part");
    assert_eq!(report["missing_pictures"][0]["source_part"], "word/document.xml");
}
#[test]
fn strict_off_gives_the_same_png_as_before_even_with_a_missing_character() {
    let mut s = broken();
    let normal = output(&mut s, "file.exportPng", "png", None);
    assert_eq!(normal, output(&mut s, "file.exportPng", "png", Some(false)));
}
