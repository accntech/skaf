use super::artwork::png;
use super::opendocument::archive;
use super::*;
use skaf_docs_model::{Align, InlineObject};

fn chunk(suffix: &str, kind: &str, bytes: &[u8]) -> Document {
    let word = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let pkg = "http://schemas.openxmlformats.org/package/2006";
    let file = format!("attachment.{suffix}");
    let manifest = format!(
        r#"<Types xmlns="{pkg}/content-types">
        <Default ContentType="application/vnd.openxmlformats-package.relationships+xml" Extension="rels"/>
        <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
        <Default ContentType="{kind}" Extension="{suffix}"/></Types>"#
    );
    let link = |name: &str, target: &str| {
        format!(r#"<Relationships xmlns="{pkg}/relationships"><Relationship Type="{rel}/{name}" Id="x1" Target="{target}"/></Relationships>"#)
    };
    let xml = format!(
        r#"<w:document xmlns:w="{word}" xmlns:r="{rel}"><w:body>
        <w:p><w:r><w:t>Summary</w:t></w:r></w:p><w:altChunk r:id="x1"/>
        <w:p><w:r><w:t>Signature</w:t></w:r></w:p></w:body></w:document>"#
    );
    let zip = archive(&[
        ("[Content_Types].xml", manifest.as_bytes()),
        ("word/document.xml", xml.as_bytes()),
        ("_rels/.rels", link("officeDocument", "word/document.xml").as_bytes()),
        ("word/_rels/document.xml.rels", link("aFChunk", &file).as_bytes()),
        (&format!("word/{file}"), bytes),
    ]);
    crate::io::open_bytes("package.docx", &zip).unwrap()
}

fn multipart(picture: &[u8]) -> String {
    let data = cmd::insert::base64_encode(picture);
    format!(
        r#"MIME-Version: 1.0
Content-Type: multipart/related; boundary="mail"

--mail
Content-Type: text/html; charset=utf-8
Content-Location: file:///D:/index.html
Content-Transfer-Encoding: quoted-printable

<style>.name {{ text-align:center }}</style><p class=3D"name">Caf=C3=A9</p><p><img src=3D"img/card.png"></p>
--mail
Content-Location: file:///D:/img/card.png
Content-Type: image/png
Content-Transfer-Encoding: base64

{data}
--mail--
"#
    )
    .replace('\n', "\r\n")
}
fn image_keys(d: &Document) -> Vec<&str> {
    d.body
        .iter()
        .filter_map(|b| b.as_para())
        .flat_map(|p| &p.objects)
        .filter_map(|o| match o {
            InlineObject::Image { media, .. } => Some(media.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn web_archive_detection_and_embedded_content_follow_media_type() {
    let card = png(12, 8);
    let email = multipart(&card);
    for filename in ["card.rtf", "card.docx", "card.doc"] {
        let doc = crate::io::open_bytes(filename, email.as_bytes()).unwrap();
        assert!(doc.plain_text(StoryRef::Body).starts_with("Café"));
    }
    for (ext, mime, data, prefix) in [
        ("txt", "text/plain", "Chapter 2".as_bytes(), "Chapter 2"),
        ("html", "text/html; charset=windows-1250", b"<p>\x8akola</p>", "Škola"),
        ("rtf", "application/rtf", br"{\rtf1\ansi Note\par}", "Note"),
        ("mht", "message/rfc822", email.as_bytes(), "Café"),
        ("dat", "", email.as_bytes(), "Café"),
    ] {
        let doc = chunk(ext, mime, data);
        let body = doc.plain_text(StoryRef::Body);
        assert!(body.starts_with(&format!("Summary\n{prefix}")) && body.ends_with("Signature"), "{ext}: {body}");
        if ext == "mht" {
            let para = doc.body[1].as_para().unwrap();
            assert_eq!(para.props.align, Some(Align::Center));
            assert_eq!(para.props_of_char(0).font.as_deref(), Some("Times New Roman"));
            let keys = image_keys(&doc);
            assert_eq!(keys.len(), 1);
            assert_eq!(doc.media.get(keys[0]).unwrap().to_vec(), card);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn insert_file_remaps_both_media_and_list_numbers() {
    use skaf_docs_model::{numbering::ListKind, section::NumFormat};
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("inventory.docx");
    let picture = png(25, 12);
    let mut source = draft("Item");
    action(&mut source, "para.bullets");
    run(&mut source, "insert.picture", json!({"data":cmd::insert::base64_encode(&picture)}));
    run(&mut source, "text.insert", json!({"text":"\r"}));
    std::fs::write(&file, skaf_docs_docx::write(&source.doc).unwrap()).unwrap();
    let mut dest = s();
    let occupied = dest.doc.add_media(vec![5, 4, 3], "png");
    let prior = Arc::make_mut(&mut dest.doc.numbering).add_list(ListKind::Numbered);
    run(&mut dest, "insert.textFromFile", json!({"path":file}));
    let keys = image_keys(&dest.doc);
    assert_eq!(keys.len(), 1);
    assert_ne!(keys[0], occupied);
    assert_eq!(dest.doc.media.get(keys[0]).unwrap().to_vec(), picture);
    let list = dest.doc.body.iter().filter_map(|b| b.as_para()?.props.numbering).next().unwrap();
    assert_ne!(list.num(), prior);
    assert_eq!(dest.doc.numbering.level(list.num(), 0).unwrap().format, NumFormat::Bullet);
}

#[test]
fn images_use_the_available_print_area_at_the_caret() {
    let encoded = cmd::insert::base64_encode(&png(1200, 300));
    let page = crate::io::text_width(&s().doc);
    for mode in ["web", "body", "column", "cell", "nested"] {
        for paste in [false, true] {
            let mut e = s();
            match mode {
                "web" => {
                    action(&mut e, "view.webLayout");
                    e.view.web_width = 300.;
                    assert!(e.layout().pages[0].w < page);
                }
                "column" => {
                    run(&mut e, "layout.columns", json!({"count":2}));
                }
                "cell" | "nested" => {
                    run(&mut e, "insert.table", json!({"rows":1,"cols":3}));
                    if mode == "nested" {
                        run(&mut e, "insert.table", json!({"rows":1,"cols":6}));
                        assert!(e.sel.drag.end.path.depth() > 1);
                    }
                }
                _ => {}
            }
            let space = e.room_at(&e.sel.drag.end.clone());
            match mode {
                "web" | "body" => assert!((space - page).abs() < 0.5),
                "column" => assert!((space - e.doc.sections()[0].1.column_boxes()[0].1).abs() < 0.5),
                "cell" => assert!((page / 3. - space).abs() < 20.),
                _ => assert!(space <= page / 6.),
            }
            if paste {
                let html = format!(r#"<p><img src="data:image/png;base64,{encoded}"></p>"#);
                run(&mut e, "edit.pasteSpecial", json!({"as":"html","html":html}));
            } else {
                run(&mut e, "insert.picture", json!({"data":encoded}));
            }
            let mut sizes = vec![];
            e.doc.fill_objects(&|o| matches!(o, InlineObject::Image { .. }), &mut |o| {
                if let InlineObject::Image { w, h, .. } = o {
                    sizes.push((*w, *h));
                }
            });
            assert_eq!(sizes.len(), 1);
            let (w, h) = sizes[0];
            assert!((w - space).abs() < 0.5 && (h * 4. - w).abs() < 0.1, "{mode} {paste} {w} {h} {space}");
        }
    }
    let mut reader = draft("Print");
    action(&mut reader, "view.readMode");
    reader.view.read_width = 210.;
    assert!((reader.room_at(&reader.sel.drag.end.clone()) - page).abs() < 0.5);
}

#[test]
fn available_width_can_change_on_one_page() {
    let bytes = crate::tests::docx_with_styles(
        r#"<w:p><w:pPr><w:sectPr><w:cols w:num="2"/></w:sectPr></w:pPr><w:r><w:t>Split</w:t></w:r></w:p>
    <w:p><w:r><w:t>Full</w:t></w:r></w:p><w:sectPr><w:type w:val="continuous"/><w:cols w:num="1"/></w:sectPr>"#,
        "",
    );
    let mut e = Session::new(skaf_docs_docx::read(&bytes).unwrap());
    let first = e.doc.sections()[0].1.column_boxes()[0].1;
    let end = e.doc.end_of(StoryRef::Body);
    assert!(e.room_at(&end) > first + 50.);
}
