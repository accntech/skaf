use super::artwork::png;
use super::redlines::extract;
use super::*;
use document::{InlineObject, chart::ChartType};
use formats::odt::{export, export_flat};

pub(super) fn archive(items: &[(&str, &[u8])]) -> Vec<u8> {
    use archive::{Compression, Writer};
    let mut zip = Writer::new();
    for &(name, bytes) in items {
        zip.add(name, bytes, Compression::Stored).unwrap();
    }
    zip.finish().unwrap()
}

#[test]
fn older_reader_options_are_still_deserializable() {
    let settings: crate::Prefs = serde_json::from_value(json!({"odf":{"columnGap":4.5,"preset":"libreoffice"},"countNotes":false})).unwrap();
    assert!(!settings.count_notes);
    let layout: document::OdfLayout = serde_json::from_value(json!({"tabsFromIndent":true,"pictureLinesFitPictures":true})).unwrap();
    assert!(layout.tabs_from_indent);
}

#[test]
fn save_as_can_use_modern_odf_password_protection() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("notes.odt");
    let mut session = s();
    session.doc = Document::from_text("Orchard notes");
    run(&mut session, "file.saveAs", json!({"path":path,"password":"sample password","modernOdfEncryption":true}));

    let bytes = std::fs::read(&path).unwrap();
    let manifest = extract(&bytes, "META-INF/manifest.xml");
    assert!(manifest.contains("argon2id"));
    let (opened, protected) = crate::io::open_bytes_with("notes.odt", &bytes, Some("sample password")).unwrap();
    assert!(protected);
    assert_eq!(opened.plain_text(StoryRef::Body), "Orchard notes");

    run(&mut session, "file.save", json!({}));
    assert!(formats::odt::is_modern_encrypted(&std::fs::read(&path).unwrap()));

    let mut reopened = s();
    run(&mut reopened, "file.open", json!({"path":path,"password":"sample password"}));
    run(&mut reopened, "file.save", json!({}));
    assert!(formats::odt::is_modern_encrypted(&std::fs::read(&path).unwrap()));
}

#[test]
fn imported_chart_names_and_series_are_stable_after_rendering() {
    for kind in ["column", "scatter"] {
        let mut e = s();
        run(&mut e, "insert.chart", json!({"type":kind}));
        for (ext, data) in [("odt", export(&e.doc).unwrap()), ("fodt", export_flat(&e.doc).unwrap())] {
            let doc = crate::io::open_bytes(&format!("sales.{ext}"), &data).unwrap();
            if ext == "odt" {
                let saved = extract(&export(&doc).unwrap(), "content.xml");
                assert!(saved.contains("draw:name=\"Chart1\""));
                assert!(!saved.contains("wcChart"));
            }
            if kind == "scatter" {
                let (drawing, w, h) = doc.body[0]
                    .as_para()
                    .unwrap()
                    .objects
                    .iter()
                    .find_map(|o| match o {
                        InlineObject::Graphic { graphic, w, h, .. } if graphic.chart.is_some() => Some((graphic, *w, *h)),
                        _ => None,
                    })
                    .unwrap();
                let mut model = drawing.chart.as_deref().unwrap().clone();
                assert_eq!(model.kind, ChartType::Scatter);
                assert!(!model.series.is_empty() && model.series.iter().all(|s| s.no_line));
                let draw = |spec| cmd::chart::chart_graphic(spec, &doc.settings.theme_colors, w, h).items;
                assert_eq!(drawing.items, draw(model.clone()));
                for data in &mut model.series {
                    data.no_line = false;
                }
                assert_ne!(drawing.items, draw(model));
            }
        }
    }
}

#[test]
fn marker_normalization_is_specific_to_odf() {
    let mut e = s();
    run(&mut e, "insert.chart", json!({"type":"scatter"}));
    let is_chart = |o: &InlineObject| matches!(o,InlineObject::Graphic{graphic,..} if graphic.chart.is_some());
    e.doc.fill_objects(&is_chart, &mut |o| {
        if let InlineObject::Graphic { graphic, .. } = o {
            let g = Arc::make_mut(graphic);
            g.items.clear();
            for series in &mut Arc::make_mut(g.chart.as_mut().unwrap()).series {
                series.no_line = false;
                series.markers = Some(false);
            }
        }
    });
    for odf in [true, false] {
        let mut d = e.doc.clone();
        crate::io_ext::draw_charts(&mut d, odf);
        let o = d.body[0].as_para().unwrap().objects.iter().find(|o| is_chart(o)).unwrap();
        let InlineObject::Graphic { graphic, .. } = o else { panic!("expected a graphic object") };
        let rows = &graphic.chart.as_ref().unwrap().series;
        assert!(!rows.is_empty());
        for series in rows {
            assert_eq!((series.no_line, series.markers), (odf, (!odf).then_some(false)));
        }
    }
}

fn example(frame: &str) -> Document {
    let ns = ["office", "text", "style", "draw", "fo", "svg"]
        .map(|key| {
            let urn = match key {
                "fo" => "xsl-fo-compatible",
                "svg" => "svg-compatible",
                "draw" => "drawing",
                x => x,
            };
            format!(r#"xmlns:{key}="urn:oasis:names:tc:opendocument:xmlns:{urn}:1.0""#)
        })
        .join(" ");
    let design = format!(
        r#"<office:document-styles {ns}>
        <office:styles><style:default-style style:family="paragraph"><style:text-properties fo:language="fr" fo:country="CA"/></style:default-style></office:styles>
        <office:automatic-styles><style:page-layout style:name="letter"><style:page-layout-properties fo:margin-left="1in" fo:margin-right="1in" fo:margin-top="1in" fo:margin-bottom="1in" fo:page-width="7in" fo:page-height="10in"/></style:page-layout></office:automatic-styles>
        <office:master-styles><style:master-page style:name="Standard" style:page-layout-name="letter"/></office:master-styles></office:document-styles>"#
    );
    let body = format!(
        r#"<office:document-content {ns} xmlns:xlink="http://www.w3.org/1999/xlink">
        <office:body><office:text><text:p>Québec<draw:frame {frame}><draw:image xlink:href="Pictures/map.png"/></draw:frame></text:p></office:text></office:body></office:document-content>"#
    );
    let file = archive(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("styles.xml", design.as_bytes()),
        ("content.xml", body.as_bytes()),
        ("Pictures/map.png", &png(960, 480)),
    ]);
    crate::io::open_bytes("map.odt", &file).unwrap()
}

#[test]
fn missing_picture_size_fits_the_column_while_explicit_dimensions_survive() {
    for (anchor, size, expected) in [
        ("paragraph", r#"svg:x="-0.5in" svg:width="6in" svg:height="3in""#, 432.),
        ("as-char", "", 360.),
        ("as-char", r#"svg:width="6in" svg:height="3in""#, 432.),
    ] {
        let mut d = example(&format!(r#"text:anchor-type="{anchor}" {size}"#));
        for _ in 0..2 {
            let (w, h) = d.body[0]
                .as_para()
                .unwrap()
                .objects
                .iter()
                .find_map(|o| match o {
                    InlineObject::Image { w, h, .. } => Some((*w, *h)),
                    _ => None,
                })
                .unwrap();
            assert!((w - expected).abs() < 0.5 && (h * 2. - w).abs() < 0.5, "{anchor} {w} {h}");
            d = crate::io::open_bytes("map.odt", &export(&d).unwrap()).unwrap();
        }
    }
}

#[test]
fn paragraph_changes_retain_imported_language() {
    for id in ["styles.create", "para.numbering"] {
        let mut e = Session::new(example(r#"text:anchor-type="as-char""#));
        assert_eq!(cmd::default_lang(&e).as_deref(), Some("fr-CA"));
        run(&mut e, id, json!({"name":"Rapport"}));
        let read = crate::io::open_bytes("fr.odt", &export(&e.doc).unwrap()).unwrap();
        assert_eq!(read.styles.default_chr.lang.as_deref(), Some("fr-CA"));
    }
}
