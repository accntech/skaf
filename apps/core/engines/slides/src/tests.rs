use super::*;
use archive::{Compression, Writer};

fn package(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = Writer::new();
    for (name, text) in entries {
        zip.add(name, text.as_bytes(), Compression::Stored).unwrap();
    }
    zip.finish().unwrap()
}

#[test]
fn powerpoint_follows_deck_order_and_reads_title_text() {
    let root = r#"<Relationships>
        <Relationship Id="deck" Type="officeDocument" Target="slides/deck.xml"/>
    </Relationships>"#;
    let deck = r#"<deck:presentation xmlns:deck="http://schemas.openxmlformats.org/presentationml/2006/main"
        xmlns:l="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
        <deck:sldIdLst><deck:sldId l:id="b"/><deck:sldId l:id="a"/></deck:sldIdLst>
        <deck:sldSz cx="9144000" cy="5143500"/>
    </deck:presentation>"#;
    let rels = r#"<Relationships>
        <Relationship Id="a" Type="slide" Target="a.xml"/>
        <Relationship Id="b" Type="slide" Target="b.xml"/>
    </Relationships>"#;
    let slide = |title, show| {
        format!(
            r#"<p:sld show="{show}" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
        xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
        <p:cSld><p:spTree><p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
        <p:txBody><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
    </p:sld>"#
        )
    };
    let a = slide("First file", "1");
    let b = slide("First slide", "0");
    let data = package(&[
        ("_rels/.rels", root),
        ("slides/deck.xml", deck),
        ("slides/_rels/deck.xml.rels", rels),
        ("slides/a.xml", &a),
        ("slides/b.xml", &b),
    ]);
    let document = Presentation::open(&data).unwrap();
    assert_eq!(document.format(), Format::PowerPoint);
    assert_eq!(
        document.slide_size(),
        Some(SlideSize {
            width_emu: 9144000,
            height_emu: 5143500
        })
    );
    assert_eq!(document.slides()[0].title.as_deref(), Some("First slide"));
    assert!(document.slides()[0].hidden);
    assert_eq!(document.slides()[1].paragraphs, ["First file"]);

    let external = rels.replace(
        "Target=\"b.xml\"",
        "Target=\"https://example.com/slide.xml\" TargetMode=\"External\"",
    );
    let data = package(&[
        ("_rels/.rels", root),
        ("slides/deck.xml", deck),
        ("slides/_rels/deck.xml.rels", &external),
        ("slides/a.xml", &a),
    ]);
    assert!(matches!(
        Presentation::open(&data),
        Err(Error::MissingSlide(1))
    ));
}

#[test]
fn opendocument_reads_nested_text_and_filters_notes() {
    let data = package(&[
        (
            "mimetype",
            "application/vnd.oasis.opendocument.presentation",
        ),
        (
            "content.xml",
            r#"<o:document-content xmlns:o="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
            xmlns:d="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
            xmlns:t="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
            xmlns:p="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0">
            <o:body><o:presentation><d:page d:name="Intro"><d:frame p:class="title"><d:text-box>
                <t:p>Hello<t:s t:c="2"/><t:span>world</t:span></t:p>
            </d:text-box></d:frame><p:notes><t:p>Private notes</t:p></p:notes></d:page></o:presentation></o:body>
        </o:document-content>"#,
        ),
    ]);
    let document = Presentation::open(&data).unwrap();
    assert_eq!(document.format(), Format::OpenDocument);
    assert_eq!(document.slides()[0].name.as_deref(), Some("Intro"));
    assert_eq!(document.slides()[0].title.as_deref(), Some("Hello  world"));
    assert_eq!(document.slides()[0].paragraphs, ["Hello  world"]);
}

#[test]
fn round_trips_paragraph_edits_and_preserves_unmodified_parts() {
    let root = r#"<Relationships>
        <Relationship Id="deck" Type="officeDocument" Target="ppt/presentation.xml"/>
    </Relationships>"#;
    let deck = r#"<presentation xmlns="http://schemas.openxmlformats.org/presentationml/2006/main"
        xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
        <sldIdLst><sldId r:id="second"/><sldId r:id="first"/></sldIdLst>
    </presentation>"#;
    let rels = r#"<Relationships>
        <Relationship Id="first" Type="slide" Target="slides/slide17.xml"/>
        <Relationship Id="second" Type="slide" Target="slides/slide5.xml"/>
    </Relationships>"#;
    let original = package(&[
        ("_rels/.rels", root),
        ("ppt/presentation.xml", deck),
        ("ppt/_rels/presentation.xml.rels", rels),
        (
            "ppt/slides/slide17.xml",
            r#"<sld xmlns="http://schemas.openxmlformats.org/presentationml/2006/main">
          <cSld name="Unchanged"/></sld>"#,
        ),
        (
            "ppt/slides/slide5.xml",
            r#"
          <slide:sld xmlns:slide="http://schemas.openxmlformats.org/presentationml/2006/main"
             xmlns:text="http://schemas.openxmlformats.org/drawingml/2006/main"
             xmlns:ext="urn:example">
            <slide:cSld name="Title slide"><slide:spTree><slide:sp>
              <slide:nvSpPr><slide:nvPr><slide:ph type="title"/></slide:nvPr></slide:nvSpPr>
              <slide:txBody><text:p><text:r><text:rPr b="1"/><text:t>Top</text:t></text:r>
                <text:r><text:rPr i="1"/><text:t> Shelf</text:t></text:r></text:p>
                <text:p><text:r><text:t/></text:r></text:p>
                <text:p><text:r><text:t>Keep</text:t></text:r></text:p>
                <text:p><text:fld id="1" type="slidenum"><text:t>3</text:t></text:fld></text:p>
              </slide:txBody>
              <ext:children><ext:p>Unchanged markup</ext:p></ext:children>
            </slide:sp></slide:spTree></slide:cSld>
          </slide:sld>"#,
        ),
        ("ppt/media/clip.mp4", "Opaque media"),
    ]);
    let mut editor = PresentationEditor::open(&original).unwrap();
    assert_eq!(editor.save_bytes().unwrap(), original);
    assert!(editor.set_paragraph(0, 2, "18").is_err());
    assert!(editor.set_paragraph(0, 1, "new\nline").is_err());
    editor.set_paragraph(0, 0, "🌍 & <slide>").unwrap();
    editor.set_paragraph(0, 1, "").unwrap();
    editor.set_hidden(0, true).unwrap();
    editor.set_hidden(1, false).unwrap();
    assert_eq!(
        editor.presentation().slides()[0].paragraphs,
        ["Top Shelf", "Keep", "3"]
    );

    let saved = editor.save_bytes().unwrap();
    let reread = Presentation::open(&saved).unwrap();
    assert!(reread.slides()[0].hidden);
    assert_eq!(reread.slides()[0].title.as_deref(), Some("🌍 & <slide>"));
    assert_eq!(reread.slides()[0].paragraphs, ["🌍 & <slide>", "3"]);
    let mut package = LazyPackage::open(&saved, &PACKAGE_LIMITS).unwrap();
    let mut before = LazyPackage::open(&original, &PACKAGE_LIMITS).unwrap();
    for part in [
        "ppt/slides/slide17.xml",
        "ppt/media/clip.mp4",
        "ppt/presentation.xml",
    ] {
        assert_eq!(package.read(part).unwrap(), before.read(part).unwrap());
    }
    let slide = String::from_utf8(package.read("ppt/slides/slide5.xml").unwrap().unwrap()).unwrap();
    assert!(slide.contains(r#"<text:rPr b="1"/><text:t>🌍 &amp;</text:t>"#));
    assert!(slide.contains(r#"<text:rPr i="1"/><text:t> &lt;slide&gt;</text:t>"#));
    assert!(slide.contains("<ext:children><ext:p>Unchanged markup</ext:p></ext:children>"));
}

#[test]
fn renders_positioned_text_with_theme_geometry_and_inherited_placeholders() -> Result<(), Error> {
    let data = package(&[
        (
            "_rels/.rels",
            r#"<Relationships><Relationship Id="deck" Type="officeDocument" Target="deck.xml"/></Relationships>"#,
        ),
        (
            "deck.xml",
            r#"<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
            <p:sldIdLst><p:sldId r:id="slide"/></p:sldIdLst><p:sldSz cx="9144000" cy="5143500"/>
        </p:presentation>"#,
        ),
        (
            "_rels/deck.xml.rels",
            r#"<Relationships><Relationship Id="slide" Type="slide" Target="slides/one.xml"/></Relationships>"#,
        ),
        (
            "slides/_rels/one.xml.rels",
            r#"<Relationships><Relationship Id="layout" Type="slideLayout" Target="../layout.xml"/></Relationships>"#,
        ),
        (
            "_rels/layout.xml.rels",
            r#"<Relationships><Relationship Id="master" Type="slideMaster" Target="master.xml"/></Relationships>"#,
        ),
        (
            "_rels/master.xml.rels",
            r#"<Relationships><Relationship Id="theme" Type="theme" Target="theme.xml"/></Relationships>"#,
        ),
        (
            "theme.xml",
            r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
            <a:themeElements><a:clrScheme><a:accent1><a:srgbClr val="236FA2"/></a:accent1>
            <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1></a:clrScheme></a:themeElements>
        </a:theme>"#,
        ),
        (
            "master.xml",
            r#"<p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"/>"#,
        ),
        (
            "layout.xml",
            r#"<p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
            xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
            <p:cSld><p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill></p:bgPr></p:bg>
            <p:spTree><p:sp>
              <p:nvSpPr><p:cNvPr id="3"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
              <p:spPr><a:xfrm><a:off x="100" y="200"/><a:ext cx="4000000" cy="800000"/></a:xfrm></p:spPr>
            </p:sp></p:spTree></p:cSld>
        </p:sldLayout>"#,
        ),
        (
            "slides/one.xml",
            r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
            xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
            <p:cSld><p:spTree>
              <p:sp><p:nvSpPr><p:cNvPr id="3"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
                <p:txBody><a:bodyPr/><a:p><a:r><a:t>Inherited position</a:t></a:r></a:p></p:txBody>
              </p:sp>
              <p:sp><p:nvSpPr><p:cNvPr id="4" name="Activity"/><p:nvPr/></p:nvSpPr>
                <p:spPr><a:xfrm><a:off x="3200000" y="700000"/><a:ext cx="5000000" cy="3400000"/></a:xfrm>
                  <a:prstGeom prst="roundRect"/><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></p:spPr>
                <p:txBody><a:bodyPr anchor="ctr" lIns="110000"/><a:p><a:pPr algn="r"/>
                  <a:r><a:rPr sz="2400" b="1"><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></a:rPr>
                  <a:t>Activity</a:t></a:r>
                </a:p></p:txBody>
              </p:sp>
            </p:spTree></p:cSld>
        </p:sld>"#,
        ),
    ]);
    let mut editor = PresentationEditor::open(&data)?;
    let layout = editor.slide_layout(0)?;
    assert_eq!(layout.size.width_emu, 9_144_000);
    assert_eq!(layout.background, 0xff_ffff);
    assert_eq!(layout.shapes.len(), 2);
    assert_eq!(layout.shapes[0].bounds.x, 100);
    assert_eq!(layout.shapes[0].bounds.width, 4_000_000);
    assert!(!layout.shapes[0].editable);
    assert!(
        editor
            .set_shape_bounds(0, 3, layout.shapes[0].bounds)
            .is_err()
    );
    let shape = &layout.shapes[1];
    assert_eq!(shape.id, 4);
    assert_eq!(shape.fill, Some(0x23_6fa2));
    assert_eq!(shape.geometry, Geometry::RoundedRectangle);
    assert_eq!(shape.vertical, Vertical::Center);
    assert_eq!(shape.insets[0], 110_000);
    assert_eq!(shape.paragraphs[0].alignment, Align::Right);
    assert_eq!(shape.paragraphs[0].runs[0].size, 2400);
    assert_eq!(shape.paragraphs[0].runs[0].text, "Activity");
    assert!(shape.paragraphs[0].runs[0].bold);
    Ok(())
}

#[test]
fn moves_and_inserts_shapes_in_strict_pptx_and_preserves_unrelated_data() -> Result<(), Error> {
    let input = package(&[
        (
            "_rels/.rels",
            r#"<Relationships><Relationship Id="deck" Type="officeDocument" Target="ppt/presentation.xml"/></Relationships>"#,
        ),
        (
            "ppt/presentation.xml",
            r#"<presentation xmlns="http://purl.oclc.org/ooxml/presentationml/main"
            xmlns:r="http://purl.oclc.org/ooxml/officeDocument/relationships">
            <sldIdLst><sldId r:id="slide"/></sldIdLst>
        </presentation>"#,
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            r#"<Relationships><Relationship Id="slide" Type="slide" Target="slides/a.xml"/></Relationships>"#,
        ),
        (
            "ppt/slides/a.xml",
            r#"<sld xmlns="http://purl.oclc.org/ooxml/presentationml/main"
              xmlns:g="http://purl.oclc.org/ooxml/drawingml/main" xmlns:e="urn:test">
            <cSld><spTree>
              <nvGrpSpPr><cNvPr id="1"/></nvGrpSpPr>
              <sp><nvSpPr><cNvPr id="7" name="Existing"/><cNvSpPr txBox="1"/><nvPr/></nvSpPr>
                <spPr><g:xfrm><g:off x="500000" y="1500000"/><g:ext cx="3000000" cy="900000"/></g:xfrm>
                  <g:prstGeom prst="rect"><g:avLst/></g:prstGeom></spPr>
                <txBody><g:bodyPr/><g:p><g:r><g:rPr i="1"/><g:t>Keep</g:t></g:r></g:p></txBody>
              </sp>
              <extLst><ext uri="opaque"><e:data>preserved</e:data></ext></extLst>
            </spTree></cSld>
        </sld>"#,
        ),
        ("ppt/media/opaque.bin", "Preserve this data"),
    ]);
    let mut editor = PresentationEditor::open(&input)?;
    let moved = ShapeBounds {
        x: -250_000,
        y: 2_000_000,
        width: 4_000_000,
        height: 600_000,
    };
    let inserted = ShapeBounds {
        x: 1_000_000,
        y: 4_000_000,
        width: 3_000_000,
        height: 500_000,
    };
    assert!(editor.set_shape_bounds(0, 242, moved).is_err());
    assert!(
        editor
            .insert_text_box(
                0,
                ShapeBounds {
                    width: 0,
                    ..inserted
                },
                "Invalid"
            )
            .is_err()
    );
    editor.set_shape_bounds(0, 7, moved)?;
    editor.set_paragraph(0, 0, "Edited")?;
    assert_eq!(editor.insert_text_box(0, inserted, "One & two <three>")?, 8);
    assert_eq!(editor.insert_text_box(0, inserted, "Next")?, 9);
    editor.set_shape_bounds(0, 9, moved)?;
    let before = editor.slide_layout(0)?;
    assert_eq!(before.shapes[0].bounds, moved);
    assert_eq!(before.shapes[0].paragraphs[0].runs[0].text, "Edited");
    assert!(before.shapes[0].paragraphs[0].runs[0].italic);
    let saved = editor.save_bytes()?;
    let saved_editor = PresentationEditor::open(&saved)?;
    assert_eq!(
        saved_editor.presentation().slides()[0].paragraphs,
        ["Edited", "One & two <three>", "Next"]
    );
    let after = saved_editor.slide_layout(0)?;
    assert_eq!(
        after
            .shapes
            .iter()
            .map(|shape| (shape.id, shape.bounds))
            .collect::<Vec<_>>(),
        [(7, moved), (8, inserted), (9, moved)]
    );
    let mut original = LazyPackage::open(&input, &PACKAGE_LIMITS)?;
    let mut output = LazyPackage::open(&saved, &PACKAGE_LIMITS)?;
    for unchanged in [
        "_rels/.rels",
        "ppt/presentation.xml",
        "ppt/_rels/presentation.xml.rels",
        "ppt/media/opaque.bin",
    ] {
        assert_eq!(original.read(unchanged)?, output.read(unchanged)?);
    }
    let slide = String::from_utf8(output.read("ppt/slides/a.xml")?.unwrap()).unwrap();
    assert!(slide.contains(r#"<g:rPr i="1"/>"#));
    assert!(slide.contains("<e:data>preserved</e:data>"));
    assert!(slide.find("</p:sp>").unwrap() < slide.find("<extLst>").unwrap());
    Ok(())
}

#[test]
fn owned_deck_snapshots_keep_inserted_ids_and_isolate_later_edits() -> Result<(), Error> {
    use std::sync::Arc;

    let bytes: Arc<[u8]> = new_presentation()?.into();
    let mut editor = PresentationEditor::open_shared(bytes.clone())?;
    let preview = editor.slide_layout(0)?;
    let bounds = ShapeBounds {
        x: 400_000,
        y: 2_400_000,
        width: 5_000_000,
        height: 800_000,
    };
    let id = editor.insert_text_box(0, bounds, "First version")?;
    let before = editor.clone();
    assert!(std::ptr::eq(editor.presentation(), before.presentation()));
    editor.set_inserted_text(0, id, "Second version")?;
    editor.set_shape_bounds(
        0,
        id,
        ShapeBounds {
            width: 4_000_000,
            ..bounds
        },
    )?;
    assert!(
        editor
            .set_inserted_text(0, id, "Line one\nLine two")
            .is_err()
    );
    assert!(editor.set_inserted_text(0, id + 1, "Missing").is_err());

    let original = Presentation::open(&bytes)?;
    assert_eq!(
        original.slides()[0].paragraphs,
        ["Presentation title", "Subtitle"]
    );
    let saved = editor.save_bytes()?;
    let saved_editor = PresentationEditor::open(&saved)?;
    assert_eq!(
        saved_editor.presentation().slides()[0].paragraphs[2],
        "Second version"
    );
    assert_eq!(
        saved_editor.slide_layout(0)?.shapes[preview.shapes.len()].id,
        id
    );
    let before = before.slide_layout(0)?;
    let original_insertion = &before.shapes[preview.shapes.len()];
    assert_eq!(original_insertion.bounds, bounds);
    assert_eq!(
        original_insertion.paragraphs[0].runs[0].text,
        "First version"
    );
    Ok(())
}
