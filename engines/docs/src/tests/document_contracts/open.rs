use super::*;
use crate::io::{ExportOptions, open_bytes, open_path, save_bytes, save_bytes_opts};

fn load(path: &str, data: &[u8]) -> String {
    open_bytes(path, data).unwrap_or_else(|err| panic!("{path} {err}")).plain_text(StoryRef::Body)
}

#[test]
fn detect_word_containers_even_under_legacy_and_backup_suffixes() {
    let sentence = "Tài liệu về mây";
    let doc = Document::from_text(sentence);
    for kind in ["docx", "xml", "legacy"] {
        let bytes = match kind {
            "docx" => save_bytes("input.docx", &doc).unwrap(),
            "xml" => save_bytes("input.xml", &doc).unwrap(),
            _ => save_bytes_opts("input.xml", &doc, &ExportOptions { word2003: true, ..Default::default() }).unwrap(),
        };
        if kind != "docx" {
            let marker = if kind == "legacy" { "w:wordDocument" } else { "pkg:package" };
            assert!(std::str::from_utf8(&bytes).unwrap().contains(marker));
        }
        for name in ["receipt.dat.doc", "receipt.DOC", "draft.dot", "draft.docx", "draft.rtf"] {
            assert!(load(name, &bytes).contains(sentence), "{name} {kind}");
        }
        if kind == "docx" {
            assert_eq!(load("draft.bak", &bytes), load("draft.docx", &bytes));
        }
        if kind == "legacy" {
            assert!(load("稿.doc", &[b"\xef\xbb\xbf \n".as_slice(), &bytes].concat()).contains(sentence));
        }
    }
    for name in ["Май.doc", "listing.DOC", "memo.dot", "draft.docx", "vote.tmp", "draft.rtf"] {
        let parsed = load(name, br"{\rtf1\ansi\ansicpg1251 \'cc\'e0\'e9\par {\b June}\par}");
        assert!(parsed.contains("Май") && parsed.contains("June"));
    }
}

#[test]
fn html_sniffer_respects_extension_and_tag_boundaries() {
    for page in [
        "<html xmlns:w=\"urn:schemas-microsoft-com:office:word\"><head><meta charset=utf-8></head><body><p class=MsoNormal><i>Mùa</i> xuân</p></body></html>",
        "\u{feff}<!doctype html>\n<!-- test --><html><body><h2>Mùa</h2><div>xuân</div></body></html>",
        "<?xml version='1.0' encoding='utf-8'?><!DOCTYPE HTML PUBLIC 'test' 'test'><HTML><BODY>Mùa xuân</BODY></HTML>",
    ] {
        for name in ["input.doc", "input.docx", "input.rtf"] {
            let words = load(name, page.as_bytes());
            assert!(words.contains("Mùa") && words.contains("xuân") && !words.contains('<'), "{words}");
        }
        assert!(load("server.log", page.as_bytes()).contains('<'));
    }
    for fragment in ["<htmlfile>unsafe</htmlfile>", "<!DOCTYPE htmlfile><htmlfile/>", "<?xml version='1.0'?><info/>", "\0\x01invalid"] {
        assert!(open_bytes("dump.doc", fragment.as_bytes()).is_err());
    }
}

#[test]
fn unknown_names_accept_text_but_reject_binary() {
    for name in ["app.log", "config.ini", "caption.srt", "MANUAL", "/tmp/1.0/HELP", r"D:\program.1\NOTES", "road.M3U8"] {
        for prefix in ["", "\u{feff}"] {
            assert_eq!(load(name, format!("{prefix}á方\r\nНочь").as_bytes()), "á方\nНочь");
        }
    }
    assert_eq!(load("data.m3u", b"\xc9tude \x97 fin\r\n"), "Étude — fin\n");
    for (name, data) in
        [("wave.bin", b"\0\x01\x02\xff".as_slice()), ("thumb", b"\x89PNG\r\n\x1a\n\0\0"), ("clip.mp3", b"ID3\x04\0\0\0\0\x01\x02\x03")]
    {
        let message = open_bytes(name, data).unwrap_err();
        assert!(message.contains(name) && message.contains("not a document"), "{message}");
    }
    assert!(open_bytes("manual.pdf", b"%PDF-1.5\n").is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn disk_and_picker_open_are_transactional() {
    let sandbox = tempfile::tempdir().unwrap();
    let path = sandbox.path().join("session listing.m3u");
    std::fs::write(&path, b"one\ncaf\xe9\nthree\n").unwrap();
    let mut editor = s();
    let metadata = run(&mut editor, "file.open", json!({"path":path}));
    assert_eq!(metadata["paragraphs"], 4);
    assert!(text(&editor).contains("café"));
    let picker = |input: &[u8]| json!({"data":cmd::insert::base64_encode(input),"path":"notes.m3u8"});
    run(&mut editor, "file.open", picker("Ночь".as_bytes()));
    assert!(editor.run("file.open", &picker(b"\0\x01\x02\0")).is_err());
    assert_eq!(text(&editor), "Ночь");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn empty_disk_document_uses_regional_defaults_and_saves_in_place() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("Draft.docx");
    std::fs::write(&path, []).unwrap();
    let mut editor = draft("superseded");
    run(&mut editor, "file.options", json!({"region":"it-IT"}));
    editor.set_editing_language(Some("it-IT"));
    let info = run(&mut editor, "file.open", json!({"path":path}));
    assert_eq!((info["paragraphs"].as_u64(), info["words"].as_u64()), (Some(1), Some(0)));
    assert_eq!(editor.path.as_ref(), Some(&path));
    assert_eq!(editor.doc.styles.default_chr.lang.as_deref(), Some("it-IT"));
    assert!(!editor.dirty && text(&editor).is_empty());
    assert_eq!((editor.doc.last_section.page_w, editor.doc.last_section.page_h), (595.28, 841.89));
    run(&mut editor, "text.insert", json!({"text":"Buongiorno"}));
    assert_eq!(action(&mut editor, "file.save")["saved"], true);
    assert!(editor.ui_requests.iter().all(|event| event["open"] != "saveAs"));
    assert_eq!(open_path(&path).unwrap().plain_text(StoryRef::Body), "Buongiorno");
    run(&mut editor, "file.open", json!({"path":"upload.docx","data":""}));
    assert!(text(&editor).is_empty() && editor.doc.last_section.page_w == 595.28);
}
