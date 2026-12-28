use super::*;
use document::{Comment, InlineObject};

fn add(s: &mut Session, note: &str) -> u32 {
    u32::try_from(run(s, "review.newComment", json!({"text":note}))["id"].as_u64().unwrap()).unwrap()
}

fn reply(s: &mut Session, parent: u32) -> u32 {
    u32::try_from(run(s, "review.reply", json!({"id":parent,"text":"Response"}))["id"].as_u64().unwrap()).unwrap()
}

fn markers(s: &Session) -> Vec<(StoryRef, u32)> {
    let mut output = Vec::new();
    for story in std::iter::once(StoryRef::Body).chain(s.doc.parts.keys().copied().map(StoryRef::part)) {
        s.doc.visit_paragraphs(story, |_, para| {
            output.extend(para.objects.iter().filter_map(|obj| match obj {
                InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } => Some((story, *id)),
                _ => None,
            }));
        });
    }
    output
}

fn listing(s: &mut Session) -> Vec<(u32, Option<StoryRef>)> {
    call(s, "review.comments")
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let key = u32::try_from(item["id"].as_u64().unwrap()).unwrap();
            (key, serde_json::from_value(item["anchor"]["story"].clone()).ok())
        })
        .collect()
}

fn jump(s: &mut Session, direction: &str, count: usize) -> Vec<StoryRef> {
    let command = format!("review.{direction}Comment");
    (0..count)
        .map(|_| {
            call(s, &command);
            s.sel.drag.end.story
        })
        .collect()
}

fn whole(s: &mut Session, name: &str) -> (u32, StoryRef) {
    let current = s.sel.drag.end.story;
    call(s, "select.all");
    (add(s, name), current)
}

#[test]
fn selection_containment_and_pane_mode() {
    for inline in [false, true] {
        let mut s = editor("Cats like a sunny roof.");
        if inline {
            prefs(&mut s, json!({"balloons":"inline"}));
        }
        find(&mut s, "sunny");
        let id = add(&mut s, "check");
        assert_eq!(s.view.comments_pane, inline);
        find(&mut s, "sunny");
        call(&mut s, "caret.left");
        assert_eq!(super::super::comment_range_at_caret(&s), Some(id));
        find(&mut s, "roof");
        assert_eq!(super::super::comment_range_at_caret(&s), None);
        assert_eq!(super::super::comments::comment_at_caret(&s), Some(id));
    }
}

#[test]
fn oversized_edits_preserve_contents_and_crlf_is_normalized() {
    let mut s = editor("Confirm term");
    let id = add(&mut s, "Initial note");
    let part = StoryRef::part(s.doc.comments[&id].part);
    assert!(matches!(s.run("review.editComment", &json!({"id":id,"text":"row\n".repeat(12_000)})), Err(crate::CmdError::Params(_))));
    assert_eq!(s.doc.plain_text(part), "Initial note");
    run(&mut s, "review.editComment", json!({"id":id,"text":"alpha\r\nbeta"}));
    assert_eq!(s.doc.plain_text(part), "alpha\nbeta");
}

#[test]
fn thread_deletion_and_undo_cover_anchors_and_story_parts() {
    for in_header in [false, true] {
        let mut s = editor("Quote");
        let target = if in_header { story(&mut s, "insert.header", "Heading") } else { StoryRef::Body };
        let (root, current) = whole(&mut s, "Lead");
        assert_eq!(current, target);
        let child = reply(&mut s, root);
        let leaf = reply(&mut s, child);
        let before = s.doc.clone();
        let depth = s.undo_depth();
        assert_eq!(markers(&s), [(target, root); 2]);
        assert_eq!(run(&mut s, "review.deleteComment", json!({"id":root}))["deleted"], json!([root, child, leaf]));
        assert!(s.doc.comments.is_empty() && markers(&s).is_empty());
        assert!(before.comments.values().all(|row| !s.doc.parts.contains_key(&row.part)));
        assert_eq!(s.undo_depth(), depth + 1);
        call(&mut s, "edit.undo");
        assert_eq!(s.doc, before);
    }
}

#[test]
fn missing_parent_and_parent_cycle_are_safe() {
    let mut s = editor("Notice");
    let id = whole(&mut s, "Still here").0;
    let missing = id + 500;
    s.doc.comments.get_mut(&id).unwrap().parent = Some(missing);
    assert!(matches!(s.run("review.deleteComment", &json!({"id":missing})), Err(crate::CmdError::Params(_))));
    assert!(s.doc.comments.contains_key(&id));
    assert_eq!(run(&mut s, "review.deleteComment", json!({"id":id}))["deleted"], json!([id]));
    let id = whole(&mut s, "Circular").0;
    let child = reply(&mut s, id);
    s.doc.comments.get_mut(&id).unwrap().parent = Some(child);
    run(&mut s, "review.deleteComment", json!({"id":id}));
    assert!(s.doc.comments.is_empty());
}

#[test]
fn resolve_and_reopen_a_discussion_with_one_history_entry() {
    let mut s = editor("Schedule budget");
    find(&mut s, "Schedule");
    let root = add(&mut s, "Date?");
    let child = reply(&mut s, root);
    let leaf = reply(&mut s, child);
    reply(&mut s, root);
    find(&mut s, "budget");
    let other = add(&mut s, "Amount?");
    find(&mut s, "Schedule");
    let initial = s.doc.clone();
    let depth = s.undo_depth();
    for params in [json!({"id":root,"value":true}), json!({}), json!({"id":leaf})] {
        run(&mut s, "review.resolveComment", params);
        assert!(s.doc.comments.iter().all(|(&id, row)| row.resolved == (id != other)));
        let resolved = s.doc.comments.clone();
        assert_eq!(s.undo_depth(), depth + 1);
        run(&mut s, "review.resolveComment", json!({"id":child,"value":true}));
        assert_eq!(s.undo_depth(), depth + 1);
        call(&mut s, "edit.undo");
        assert_eq!(s.doc, initial);
        call(&mut s, "edit.redo");
        assert_eq!(s.doc.comments, resolved);
        run(&mut s, "review.resolveComment", json!({"id":leaf}));
        assert_eq!(s.doc.comments, initial.comments);
        call(&mut s, "edit.undo");
        assert_eq!(s.doc.comments, resolved);
        call(&mut s, "edit.undo");
        assert_eq!(s.doc, initial);
    }
}

#[test]
fn mixed_thread_state_and_broken_links() {
    for parent in [None, Some(300), Some(12)] {
        let mut doc = Document::from_text("Page");
        for (id, to, resolved) in [(10, parent, true), (11, Some(10), false), (12, Some(11), false), (13, Some(300), false)] {
            doc.comments.insert(id, Comment { parent: to, resolved, ..Default::default() });
        }
        let mut s = Session::new(doc);
        run(&mut s, "review.resolveComment", json!({"id":12}));
        assert_eq!(s.doc.comments.values().map(|m| m.resolved).collect::<Vec<_>>(), [true, true, true, false]);
        run(&mut s, "review.resolveComment", json!({"id":11,"value":false}));
        assert!(s.doc.comments.values().all(|m| !m.resolved));
    }
}

#[test]
fn bulk_delete_applies_either_to_resolved_threads_or_every_thread() {
    let mut s = editor("Top middle bottom");
    let ids = ["Top", "middle", "bottom"].map(|word| {
        find(&mut s, word);
        add(&mut s, word)
    });
    let child = reply(&mut s, ids[0]);
    assert_eq!(run(&mut s, "review.deleteComment", json!({"resolved":true}))["deleted"], json!([]));
    assert_eq!(s.doc.comments.len(), 4);
    assert_eq!(markers(&s).len(), 6);
    for root in [ids[0], ids[2]] {
        run(&mut s, "review.resolveComment", json!({"id":root,"value":true}));
    }
    let before = s.doc.clone();
    let depth = s.undo_depth();
    let removed = run(&mut s, "review.deleteComment", json!({"resolved":true}));
    let mut expected = vec![ids[0], ids[2], child];
    expected.sort_unstable();
    let mut actual: Vec<u32> = serde_json::from_value(removed["deleted"].clone()).unwrap();
    actual.sort_unstable();
    assert_eq!(actual, expected);
    assert_eq!(s.doc.comments.keys().copied().collect::<Vec<_>>(), [ids[1]]);
    assert_eq!(markers(&s), [(StoryRef::Body, ids[1]); 2]);
    for id in expected {
        assert!(!s.doc.parts.contains_key(&before.comments[&id].part));
    }
    assert!(s.doc.parts.contains_key(&before.comments[&ids[1]].part));
    assert_eq!(s.undo_depth(), depth + 1);
    call(&mut s, "edit.undo");
    assert_eq!(s.doc, before);
    run(&mut s, "review.deleteComment", json!({"all":true}));
    assert!(s.doc.comments.is_empty() && s.doc.parts.is_empty() && markers(&s).is_empty());
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn deep_discussion_deletion_meets_the_time_limit() {
    let mut s = editor("Proposal");
    let root = whole(&mut s, "Pending").0;
    let template = s.doc.comments[&root].clone();
    s.doc.comments.extend((root + 1..=root + 50_000).map(|id| (id, Comment { parent: Some(id - 1), ..template.clone() })));
    let started = std::time::Instant::now();
    run(&mut s, "review.deleteComment", json!({"id":root}));
    assert!(s.doc.comments.is_empty());
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn cross_story_navigation_follows_display_order_and_omits_hidden_stories() {
    let mut s = editor("Annual report summary.");
    let mut comments = Vec::new();
    for (command, name) in [("insert.footer", "Footer"), ("insert.header", "Header"), ("insert.textBox", "Box"), ("references.footnote", "Note")] {
        call(&mut s, "caret.docEnd");
        story(&mut s, command, name);
        comments.push(whole(&mut s, name));
        call(&mut s, "insert.closeHeader");
    }
    find(&mut s, "summary");
    let main = add(&mut s, "Review");
    let order = [(main, StoryRef::Body), comments[2], comments[3], comments[1], comments[0]];
    assert_eq!(listing(&mut s), order.map(|(id, story)| (id, Some(story))));
    call(&mut s, "caret.docStart");
    let forward: Vec<_> = order.iter().chain(&order[..1]).map(|&(_, story)| story).collect();
    assert_eq!(jump(&mut s, "next", 6), forward);
    let backward: Vec<_> = order.iter().rev().map(|&(_, story)| story).collect();
    assert_eq!(jump(&mut s, "previous", 5), backward);
    call(&mut s, "insert.removeHeader");
    call(&mut s, "caret.docEnd");
    call(&mut s, "text.backspace");
    let visible = listing(&mut s);
    let hidden = [comments[1], comments[3]];
    for (id, story) in hidden {
        assert!(!s.doc.shown_stories().contains(&story));
        assert!(visible.contains(&(id, None)));
    }
    assert!(jump(&mut s, "next", 7).iter().all(|story| hidden.iter().all(|(_, hidden)| story != hidden)));
}

fn edit_header(s: &mut Session, page: usize) -> (u32, StoryRef) {
    run(s, "insert.editHeader", json!({"page":page}));
    type_text(s, "Contact");
    let result = whole(s, "verify");
    call(s, "insert.closeHeader");
    result
}

fn two_pages() -> Session {
    let mut s = editor("Early page");
    call(&mut s, "caret.docEnd");
    call(&mut s, "insert.pageBreak");
    type_text(&mut s, "Late page");
    s
}

#[test]
fn header_variant_visibility_and_first_before_default_order() {
    for (feature, page) in [("layout.differentFirstPage", 0), ("layout.differentOddEven", 1)] {
        let mut s = two_pages();
        caret(&mut s, Pos::body(0, 0));
        find(&mut s, "Early");
        let body_id = add(&mut s, "Body");
        run(&mut s, feature, json!({"value":true}));
        let (id, story) = edit_header(&mut s, page);
        let headers = s.doc.sections()[0].1.headers;
        let slot = if page == 0 { headers.first } else { headers.even };
        assert_eq!(slot.map(StoryRef::part), Some(story));
        run(&mut s, feature, json!({"value":false}));
        call(&mut s, "caret.docStart");
        assert!(listing(&mut s).contains(&(id, None)));
        assert!(listing(&mut s).contains(&(body_id, Some(StoryRef::Body))));
        assert_eq!(jump(&mut s, "next", 3), [StoryRef::Body; 3]);
        run(&mut s, feature, json!({"value":true}));
        assert!(listing(&mut s).contains(&(id, Some(story))));
    }
    let mut s = two_pages();
    run(&mut s, "layout.differentFirstPage", json!({"value":true}));
    let normal = edit_header(&mut s, 1);
    let first = edit_header(&mut s, 0);
    assert_ne!(normal.1, first.1);
    assert_eq!(listing(&mut s), [first, normal].map(|(id, story)| (id, Some(story))));
    call(&mut s, "caret.docStart");
    assert_eq!(jump(&mut s, "next", 2), [first.1, normal.1]);
}

#[test]
fn linked_boxes_and_comment_text_do_not_offer_secondary_anchors() {
    let mut s = editor("Plan");
    find(&mut s, "Plan");
    let id = add(&mut s, "Lead");
    let comment_body = StoryRef::part(s.doc.comments[&id].part);
    s.doc.insert_object(&place(comment_body, 0), InlineObject::CommentStart { id }, &Default::default()).unwrap();
    assert_eq!(listing(&mut s), [(id, Some(StoryRef::Body))]);
    call(&mut s, "caret.docEnd");
    let lead = story(&mut s, "insert.textBox", "Box One");
    call(&mut s, "insert.closeHeader");
    call(&mut s, "caret.docEnd");
    story(&mut s, "insert.textBox", " ");
    let (id, follower) = whole(&mut s, "Hidden unless unlinked");
    call(&mut s, "insert.closeHeader");
    caret(&mut s, place(lead, 0));
    run(&mut s, "shape.link", json!({"target":1}));
    call(&mut s, "caret.docStart");
    assert!(listing(&mut s).contains(&(id, None)));
    assert!(!jump(&mut s, "next", 3).contains(&follower));
    caret(&mut s, place(lead, 0));
    call(&mut s, "shape.breakLink");
    assert!(listing(&mut s).contains(&(id, Some(follower))));
}

#[test]
fn spelling_wrap_and_implicit_lookup_in_both_selection_directions() {
    for text in ["The brwn horse and brwn dog.", "The brwn horse.\nThe brwn dog."] {
        let mut s = editor(text);
        let begin = run(&mut s, "review.spelling", json!({"wrap":false}));
        let next = run(&mut s, "review.spelling", json!({"wrap":false}));
        assert_eq!(begin["text"], "brwn");
        assert_eq!(next["text"], "brwn");
        assert_ne!(begin["start"], next["start"]);
        assert_eq!(run(&mut s, "review.spelling", json!({"wrap":false}))["done"], true);
        assert_eq!(call(&mut s, "review.spelling")["start"], begin["start"]);
    }
    for reversed in [true, false] {
        let mut s = editor("A sentense sentense.");
        s.sel = Selection::caret(Pos::body(0, 11));
        let second = run(&mut s, "review.spelling", json!({"wrap":false}));
        assert_eq!((second["kind"].as_str(), second["start"]["off"].as_u64()), (Some("spelling"), Some(11)));
        assert_eq!(second["text"], "sentense");
        assert!(
            call(&mut s, "review.issues").as_array().unwrap().iter().any(|issue| issue["kind"] == "grammar" && issue["text"] == "sentense sentense")
        );
        if reversed {
            std::mem::swap(&mut s.sel.drag.start, &mut s.sel.drag.end);
        }
        let before = s.sel.clone();
        let mut details = second.clone();
        let fields = details.as_object_mut().unwrap();
        assert_eq!(fields.remove("index"), Some(json!(3)));
        assert_eq!(fields.remove("total"), Some(json!(3)));
        for args in [json!({}), json!({"pos":null}), json!({"pos":{"off":"bad"}})] {
            assert_eq!(run(&mut s, "review.suggestions", args), details);
        }
        let off = s.sel.drag.end.off;
        let explicit = run(&mut s, "review.suggestions", json!({"pos":Pos::body(0,off)}));
        assert_eq!((explicit["kind"].as_str(), explicit["text"].as_str()), (Some("grammar"), Some("sentense sentense")));
        assert_eq!((explicit["start"]["off"].as_u64(), explicit["end"]["off"].as_u64()), (Some(2), Some(19)));
        assert_eq!(s.sel, before);
        let other = run(&mut s, "review.suggestions", json!({"pos":Pos::body(0,5)}));
        assert_eq!(other["kind"], "spelling");
        assert_eq!(other["start"]["off"], 2);
        run(&mut s, "review.applySuggestion", json!({"text":"sentence"}));
        assert_eq!(body(&s), "A sentense sentence.");
        call(&mut s, "edit.undo");
        assert_eq!(body(&s), "A sentense sentense.");
    }
}
