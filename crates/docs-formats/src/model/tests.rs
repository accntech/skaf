use super::*;
use std::{borrow::Cow, io::Cursor, sync::Arc};

#[test]
fn typed_colors_render_over_white() {
    use skaf_docs_reader_model::Rgb;
    for (s, color) in [
        ("#44332280", Rgb(161, 153, 144)),
        ("hsl(0.5turn 100% 50% / 0.5)", Rgb(128, 255, 255)),
        ("rgba(12 34 56 / none)", Rgb(255, 255, 255)),
        ("rgb(50% 30% 10%)", Rgb(128, 77, 26)),
        ("rgb(100,206,30,34%)", Rgb(202, 238, 178)),
        ("navy", Rgb(0, 0, 128)),
    ] {
        assert_eq!(parse_color(s), Some(color), "{s}");
    }
    for invalid in ["currentColor", "#abcxyz", "hsl(20 50 4%%)", "rgb(1 2)"] {
        assert!(parse_color(invalid).is_none());
    }
}

#[test]
fn image_size_is_read_from_headers_and_pixels_are_shared() -> Result<(), image::ImageError> {
    let mut writer = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(40, 20).write_to(&mut writer, image::ImageFormat::Png)?;
    let bytes = Arc::new(writer.into_inner());
    assert_eq!(image_px(&bytes), Some((40, 20)));
    let image = make_img(bytes.clone(), Some(960.0), None, "cover");
    assert!(image.is_some_and(|p| Arc::ptr_eq(&bytes, &p.data) && (p.w, p.h) == (468.0, 234.0) && p.ext == "png" && p.alt == "cover"));
    assert_eq!(mime_of("webp"), "image/webp");
    Ok(())
}

#[test]
fn uri_payloads_and_malformed_escapes() {
    let raw = [0, 251, 255, 33, 10];
    for len in 0..=raw.len() {
        let bytes = &raw[..len];
        let encoded = base64_encode(bytes);
        assert_eq!(base64_decode(&encoded).as_deref(), Some(bytes));
        assert_eq!(data_uri(&format!("data:image/x;base64,{encoded}")).as_deref(), Some(bytes));
    }
    assert_eq!(base64_decode(" -___\n=tail!"), Some(vec![251, 255, 255]));
    assert_eq!(base64_decode("x!"), None);
    assert_eq!(data_uri("data:,a+b%20c%T0"), Some(b"a+b c%T0".to_vec()));
}

#[test]
fn number_formats_restart_on_new_parent_and_saturate() {
    let mut counter = ListCounter::default();
    let mut item = ListInfo { ordered: true, start: 27, ..ListInfo::default() };
    assert_eq!(counter.label(item), "27.");
    item.level = 1;
    assert_eq!(counter.label(item), "aa.");
    assert_eq!(counter.label(item), "bb.");
    item.level = 0;
    item.start = 1;
    assert_eq!(counter.next(item), 28);
    item.level = 1;
    assert_eq!(counter.label(item), "a.");
    item.ordered = false;
    assert_eq!(counter.label(item), "◦");
    counter.reset();
    item.start = u32::MAX;
    assert_eq!(counter.next(item), u32::MAX);
    assert_eq!(counter.next(item), u32::MAX);
}

#[test]
fn flattening_and_anchor_scan_preserve_document_order() {
    let first = Para { inlines: vec![Inline::Anchor("part".into())], ..Para::default() };
    let last = Para { inlines: vec![Inline::AnchorEnd("part".into())], ..Para::default() };
    let mut block = FBlock::paragraph(last.clone());
    for _ in 0..64 {
        block = FBlock::table(FTable { rows: vec![vec![Cell { blocks: vec![block], ..Cell::default() }]], ..FTable::default() });
    }
    let tree = [FBlock::paragraph(first.clone()), block];
    assert_eq!(flatten_tables(&tree), [FBlock::paragraph(first), FBlock::paragraph(last)]);
    assert_eq!(ranged_anchors(&tree), std::collections::HashSet::from(["part".to_owned()]));
}

#[test]
fn textual_fallbacks_preserve_runs_and_borrow_unchanged_input() {
    let plain = Fmt::default();
    let t = |s: &str| Inline::Text(s.into(), plain.clone());
    let expr = [t("x="), Inline::Equation { linear: "2".into(), display: false }, t("!")];
    assert_eq!(&*equations_as_text(&expr), [t("x=2!")]);
    assert!(matches!(ruby_as_text(&expr), Cow::Borrowed(_)));
    let ruby = [t("a"), Inline::Ruby { base: "字".into(), ruby: "じ".into(), fmt: plain.clone() }, t("b")];
    assert_eq!(&*ruby_as_text(&ruby), [t("a字"), t("b")]);
    assert_eq!(clean_text("x\r\n\u{fffc}\t\x07"), "x\n\t");
}
