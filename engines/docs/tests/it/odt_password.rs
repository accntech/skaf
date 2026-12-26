use super::odt_objects::part;
use skaf_docs_engine::io;
use skaf_docs_model::Document;

#[test]
fn document_and_template_report_password_state_and_reopen_all_paragraphs() {
    let doc = Document::from_text("Field report\nCafé North");
    for ext in ["odt", "ott"] {
        let name = format!("report.{ext}");
        assert!(io::OPEN_EXTS.contains(&ext) && io::SAVE_EXTS.contains(&ext) && io::can_encrypt(&name));
        let plain = io::save_bytes(&name, &doc).expect("unencrypted save");
        if ext == "ott" {
            assert_eq!(part(&plain, "mimetype"), skaf_docs_formats::odt::TEMPLATE_MIME);
        }
        let (reopened, locked) = io::open_bytes_with(&name, &plain, None).expect("plain document");
        assert!(!locked);
        let encrypted = io::save_bytes_with(&name, &reopened, Some("orchard lock"), &Default::default()).expect("encrypted save");
        assert!(skaf_docs_formats::odt::is_encrypted(&encrypted));
        for (password, missing) in [(None, true), (Some("typo"), false)] {
            let e = io::open_bytes_with(&name, &encrypted, password).expect_err("input requires correct password");
            assert_eq!((io::needs_password(&e), io::wrong_password(&e)), (missing, !missing));
        }
        let (read, locked) = io::open_bytes_with(&name, &encrypted, Some("orchard lock")).expect("unlock");
        assert!(locked);
        for d in [&read, &reopened] {
            assert_eq!(d.body.iter().filter_map(|b| b.as_para()).map(|p| p.text.as_str()).collect::<Vec<_>>(), ["Field report", "Café North"]);
        }
    }
}
