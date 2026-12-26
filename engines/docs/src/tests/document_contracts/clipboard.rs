use super::*;
use skaf_docs_formats::{with_shared_conversion_error as fail, with_shared_conversion_error_after as fail_at};
use skaf_docs_model::{InlineObject, Paragraph, PartKind, para::GroupChild, para_block};

#[test]
fn a_brush_can_be_spent_or_cancelled_without_losing_reusable_formatting() {
    for cancel in [true, false] {
        let mut e = draft("Dark pale gray light");
        select(&mut e, "Dark");
        action(&mut e, "format.bold");
        action(&mut e, "edit.formatPainter");
        assert!(e.painter.is_some());
        action(&mut e, "edit.copyFormat");
        assert!(e.painter.is_none());
        action(&mut e, "edit.formatPainter");
        assert!(e.painter.is_some());
        if cancel {
            action(&mut e, "edit.formatPainter");
            assert!(e.painter.is_none());
        }
        for target in ["pale", "gray"] {
            select(&mut e, target);
            action(&mut e, "edit.pasteFormat");
            assert_eq!(action(&mut e, "format.state")["bold"], true);
            assert!(e.copied_format.is_some() && e.painter.is_none());
        }
        select(&mut e, "light");
        action(&mut e, "edit.formatPainter");
        select(&mut e, "Dark");
        action(&mut e, "edit.pasteFormat");
        assert_ne!(action(&mut e, "format.state")["bold"], true);
        assert_eq!(text(&e), "Dark pale gray light");
    }
}

#[test]
fn copied_appearance_excludes_revision_metadata_and_links() {
    let mut e = draft("North\rSouth");
    run(&mut e, "review.trackChanges", json!({"value":true}));
    select(&mut e, "North");
    action(&mut e, "para.alignCenter");
    run(&mut e, "review.trackChanges", json!({"value":false}));
    select(&mut e, "North");
    assert!(e.doc.body[0].as_para().unwrap().props.fmt_change.is_some());
    action(&mut e, "edit.copyFormat");
    let stored = e.copied_format.as_ref().unwrap().1.as_ref().unwrap();
    assert!(stored.fmt_change.is_none() && stored.num_change.is_none());
    select(&mut e, "South");
    action(&mut e, "edit.pasteFormat");
    let dest = &e.doc.body[1].as_para().unwrap().props;
    assert!(dest.fmt_change.is_none() && dest.num_change.is_none());

    select(&mut e, "North");
    action(&mut e, "format.bold");
    run(&mut e, "insert.link", json!({"url":"https://example.org/a"}));
    select(&mut e, "Nor");
    action(&mut e, "edit.copyFormat");
    let c = &e.copied_format.as_ref().unwrap().0;
    assert_eq!(c.bold, Some(true));
    assert!(c.link.is_none() && c.fmt_change.is_none() && c.ins.is_none() && c.del.is_none());
    point(&mut e, 1, 2);
    action(&mut e, "edit.pasteFormat");
    assert!(e.doc.body[1].as_para().unwrap().props_of_char(2).link.is_none());
}

#[test]
fn destination_link_and_insertion_survive_both_paste_modes() {
    for range in [false, true] {
        let mut e = draft("Title link");
        select(&mut e, "Title");
        action(&mut e, "format.bold");
        action(&mut e, "edit.copyFormat");
        select(&mut e, "link");
        run(&mut e, "insert.link", json!({"url":"https://example.org/page"}));
        action(&mut e, "caret.docEnd");
        run(&mut e, "review.trackChanges", json!({"value":true}));
        run(&mut e, "text.insert", json!({"text":" recent"}));
        run(&mut e, "review.trackChanges", json!({"value":false}));
        for (word, offset) in [("link", 7), ("recent", 12)] {
            if range {
                select(&mut e, word);
            } else {
                point(&mut e, 0, offset);
            }
            let props = |s: &Session| s.doc.body[0].as_para().unwrap().props_of_char(offset).clone();
            let before = props(&e);
            if word == "link" {
                assert!(before.link.is_some());
            } else {
                assert!(before.ins.is_some());
            }
            action(&mut e, "edit.pasteFormat");
            let after = props(&e);
            assert_eq!(after.link, before.link);
            assert_eq!(after.ins, before.ins);
            assert_eq!(after.bold, Some(true));
        }
    }
}

#[test]
fn recursively_grouped_text_is_live_and_pastes_as_a_new_story() {
    let mut e = draft("Plan");
    let id: u32 = serde_json::from_value(run(&mut e, "insert.textBox", json!({"text":"Label"}))["story"].clone()).unwrap();
    let unused = e.doc.add_part(PartKind::TextBox, vec![para_block(Paragraph::new())]);
    let body = e.doc.para_mut(StoryRef::Body, &skaf_docs_model::Path::top(0)).unwrap();
    let mut holder = body.objects.pop().unwrap();
    for width in [90., 110., 140.] {
        let child = GroupChild { obj: holder, x: 3., y: 2. };
        holder = InlineObject::Group { children: vec![child], canvas: None, w: width, h: 70., ch_w: width, ch_h: 70., float: Default::default() };
    }
    body.objects.push(holder);
    let mut e = Session::new(e.doc);
    action(&mut e, "caret.docEnd");
    run(&mut e, "text.insert", json!({"text":"."}));
    assert!(!e.doc.parts.contains_key(&unused));
    let boxes = |e: &Session| {
        e.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| p.objects.iter().flat_map(InlineObject::text_boxes)).collect::<Vec<_>>()
    };
    assert_eq!(boxes(&e), vec![id]);
    for cmd in ["select.all", "edit.copy", "caret.docEnd", "edit.paste"] {
        action(&mut e, cmd);
    }
    let ids = boxes(&e);
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    for key in ids {
        assert_eq!(e.doc.plain_text(StoryRef::part(key)), "Label");
    }
}

#[test]
fn cut_and_copy_publish_only_complete_payloads() {
    let mut e = draft("saved rejected");
    select(&mut e, "saved");
    action(&mut e, "edit.copy");
    let snapshot = |e: &Session| {
        (
            e.clipboard_text.clone(),
            e.clipboard_html.clone(),
            e.clipboard_rtf.clone(),
            e.clip_history.len(),
            e.clipboard.as_ref().unwrap().plain_text(),
        )
    };
    let baseline = snapshot(&e);
    assert!(!baseline.1.is_empty() && !baseline.2.is_empty());
    assert_eq!(baseline.4, "saved");
    select(&mut e, "rejected");
    for command in ["edit.copy", "edit.cut"] {
        for index in 0..2 {
            let err = fail_at(index, "unavailable converter", || e.run(command, &json!({}))).unwrap_err();
            assert!(err.to_string().contains("unavailable converter"));
            assert_eq!(snapshot(&e), baseline);
            assert_eq!(text(&e), "saved rejected");
        }
    }
}

#[test]
fn forced_html_is_atomic_automatic_import_can_recover_with_rtf() {
    let mut e = draft("untouched");
    let html = json!({"as":"html","html":"<b>red</b>"});
    let result = fail("format unavailable", || e.run("edit.pasteSpecial", &html));
    assert!(result.unwrap_err().to_string().contains("format unavailable"));
    assert_eq!(text(&e), "untouched");
    assert!(fail("format unavailable", || cmd::paste::rich_fragment(&mut e, &html)).is_none());
    let alt = json!({"html":"<b>red</b>","rtf":r"{\rtf1 blue}"});
    let item = fail_at(0, "format unavailable", || cmd::paste::rich_fragment(&mut e, &alt)).unwrap();
    assert_eq!(item.plain_text(), "blue");
}

#[test]
fn file_conversion_errors_are_visible_and_recoverable() {
    let incoming = Document::from_text("Proposal");
    let reason = "simulated format failure";
    fail(reason, || {
        for (path, source) in [("a.md", "# draft"), ("a.tex", "draft"), ("a.html", "<p>draft</p>"), ("a.rtf", "")] {
            if !source.is_empty() {
                assert!(crate::io::open_bytes(path, source.as_bytes()).unwrap_err().contains(reason));
            }
            assert!(crate::io::save_bytes(path, &incoming).unwrap_err().contains(reason));
        }
    });
    let mut current = draft("Prior");
    for path in ["new.ott", "new.fodt", "new.odt"] {
        let prior = (current.document_id(), text(&current));
        let data = cmd::insert::base64_encode(&crate::io::save_bytes(path, &incoming).unwrap());
        let params = json!({"path":path,"data":data});
        assert!(fail(reason, || current.run("file.open", &params)).unwrap_err().to_string().contains(reason));
        assert_eq!((current.document_id(), text(&current)), prior);
        run(&mut current, "file.open", params);
        assert_eq!(text(&current), "Proposal");
        run(&mut current, "text.insert", json!({"text":" unsaved"}));
    }
}
