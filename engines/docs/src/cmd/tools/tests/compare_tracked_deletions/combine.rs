use super::*;
use skaf_docs_model::para::{PTabAlign, PTabBase, Run};

fn combine(a: &Document, b: &Document, level: &str) -> Session {
    run_command(a, b, "review.combine", json!({"level": level}), false, false).0
}

fn deleted_author<'a>(doc: &'a Document, props: &CharProps) -> &'a str {
    let index = props.del.unwrap();
    let change = &doc.revisions[index as usize];
    assert_eq!(change.kind, RevisionKind::Delete);
    &change.author
}

#[test]
fn matched_pending_text_can_be_accepted_or_rejected_on_either_side() {
    let sentence = "Include the preliminary survey.";
    let annotated = pending_word(sentence, "preliminary ");
    let plain = Document::from_text(sentence);
    for level in ["word", "character"] {
        for (src, dst, expected_author) in [(&annotated, &plain, EDITOR), (&plain, &annotated, COMPARER)] {
            let out = combine(src, dst, level);
            endpoints(&out.doc, BODY, "Include the survey.", sentence);
            assert_refs_in_range(&out.doc);
            let p = out.doc.body[0].as_para().unwrap();
            assert_eq!(p.mark.ins, None);
            assert_eq!(deleted_author(&out.doc, p.props_of_char("Include the ".len())), expected_author);
            assert_eq!(p.props_of_char(0).del, None);
            assert_eq!(p.props_of_char("Include the preliminary ".len()).del, None);
            let mut reviewed = Session::new(out.doc.clone());
            let list = reviewed.run("review.changes", &json!({})).unwrap();
            let entries = list.as_array().unwrap();
            assert_eq!(entries.len(), 1, "{list}");
            assert_eq!(entries[0]["kind"], "delete");
            reviewed.run("review.nextChange", &json!({})).unwrap();
            reviewed.run("review.accept", &json!({})).unwrap();
            assert_eq!(reviewed.doc.plain_text(BODY), "Include the survey.");
        }
    }
}

#[test]
fn whole_paragraph_deletions_remain_reviewable_even_when_one_input_lacks_the_paragraph() {
    let draft = "Before\nPending section\nAfter";
    let with_marks = pending_range(draft, (1, 0), (2, 0));
    for (a, b) in [(&with_marks, Document::from_text(draft)), (&with_marks, Document::from_text("Before\nAfter"))] {
        let out = combine(a, &b, "word");
        let pending = out.doc.body[1].as_para().unwrap();
        assert_eq!(pending.plain_text(), "Pending section");
        assert_eq!(deleted_author(&out.doc, &pending.mark), EDITOR);
        assert!(pending.runs.iter().all(|r| deleted_author(&out.doc, &r.props) == EDITOR));
        endpoints(&out.doc, BODY, "Before\nAfter", draft);
    }
    let out = combine(&Document::from_text(draft), &with_marks, "word");
    assert!(out.doc.body[1].as_para().unwrap().mark.del.is_some());
    endpoints(&out.doc, BODY, "Before\nAfter", draft);
}

#[test]
fn retained_cell_history_is_readable_in_a_matched_table() {
    let mut prior = pending_word("Use interim name", "interim ");
    let mut other = Document::from_text("Use interim name");
    for document in [&mut prior, &mut other] {
        document.body = vec![table(vec![vec![cell(document.body.clone()), cell(vec![text_block("Current figure")])]]), text_block("")];
    }
    let out = combine(&prior, &other, "word");
    let leaf = |doc: &Document| doc.body[0].as_table().unwrap().rows[0].cells[0].blocks[0].as_para().unwrap().plain_text();
    let p = out.doc.body[0].as_table().unwrap().rows[0].cells[0].blocks[0].as_para().unwrap();
    assert_eq!(deleted_author(&out.doc, p.props_of_char(4)), EDITOR);
    assert_eq!(leaf(&resolve(&out.doc, true)), "Use name");
    assert_eq!(leaf(&resolve(&out.doc, false)), "Use interim name");
    assert_refs_in_range(&out.doc);
}

#[test]
fn ignore_modes_preserve_the_prior_deletion_and_keep_live_prefixes() {
    for (option, text, deleted) in [("caseChanges", "Use Interim fee", "Interim "), ("whiteSpace", "Use  interim fee", "interim ")] {
        let base = pending_word(text, deleted);
        let incoming = Document::from_text("Use interim fee");
        let (out, report) = run_command(&base, &incoming, "review.combine", json!({option:false}), false, false);
        assert!(report["changes"].as_u64().unwrap() > 0);
        let para = out.doc.body[0].as_para().unwrap();
        assert_eq!(para.props_of_char(0).del, None);
        let start = para.text.find("interim").unwrap();
        assert_eq!(deleted_author(&out.doc, para.props_of_char(start)), EDITOR);
        endpoints(&out.doc, BODY, "Use fee", "Use interim fee");
    }
}

#[test]
fn shared_pending_character_in_replacement_appears_once_in_rejected_document() {
    let incoming = pending_word("Phase xqy ends", "q");
    let base = Document::from_text("Phase pqr ends");
    for level in ["word", "character"] {
        let result = combine(&base, &incoming, level);
        endpoints(&result.doc, BODY, "Phase xy ends", "Phase pqr ends");
        assert_refs_in_range(&result.doc);
    }
}

#[test]
fn expanded_objects_do_not_inherit_a_deleted_prefix() {
    let quote =
        InlineObject::Field { instr: "QUOTE next".into(), result: "next".into(), locked: true, dirty: false, code: false, form: String::new() };
    let tab = InlineObject::PositionalTab { align: PTabAlign::Center, relative_to: PTabBase::Margin, leader: Default::default() };
    for (anchor, visible) in [(quote, "next"), (tab, "\t")] {
        let mut annotated = Document::new();
        let id = revision(&mut annotated, RevisionKind::Delete, EDITOR);
        let input = body_para(&mut annotated);
        add_text(input, "List ", &CharProps::default());
        add_text(input, "pre", &CharProps { del: Some(id), ..Default::default() });
        object(input, anchor, None);
        add_text(input, " compiled", &CharProps::default());
        for former in [visible, "prior"] {
            let original = format!("List pre{former} compiled");
            for level in ["word", "character"] {
                let result = combine(&Document::from_text(&original), &annotated, level);
                endpoints(&result.doc, BODY, &format!("List {visible} compiled"), &original);
                assert_refs_in_range(&result.doc);
            }
        }
    }
}

#[test]
fn deleted_note_reference_restores_the_correct_part_when_rejected() {
    let clean = Document::from_text("Source");
    let mut incoming = clean.clone();
    let id = revision(&mut incoming, RevisionKind::Delete, EDITOR);
    let mut p = Paragraph::new();
    let note_id = incoming.add_part(PartKind::Footnote, vec![text_block("Recovered note")]);
    object(&mut p, note(note_id, NoteKind::Footnote), None);
    add_text(&mut p, " Recovered note", &CharProps::default());
    incoming.parts.get_mut(&note_id).unwrap().blocks = vec![para_block(p)];
    object(body_para(&mut incoming), note(note_id, NoteKind::Footnote), Some(id));
    let out = combine(&clean, &incoming, "word");
    assert_refs_in_range(&out.doc);
    let accepted = resolve(&out.doc, true);
    let rejected = resolve(&out.doc, false);
    assert!(accepted.body[0].as_para().unwrap().objects.is_empty());
    let anchor = &rejected.body[0].as_para().unwrap().objects[0];
    let InlineObject::NoteRef { id, .. } = anchor else { panic!("expected footnote") };
    assert!(rejected.plain_text(StoryRef::part(*id)).contains("Recovered note"));
    let mut reviewed = Session::new(out.doc);
    reviewed.run("review.nextChange", &json!({})).unwrap();
    reviewed.run("review.reject", &json!({})).unwrap();
    assert!(!reviewed.doc.body[0].as_para().unwrap().objects.is_empty());
}

#[test]
fn alternating_deleted_runs_survive_a_large_word_replacement() {
    let length = 4000;
    let mut incoming = Document::new();
    let id = revision(&mut incoming, RevisionKind::Delete, EDITOR);
    let p = body_para(&mut incoming);
    p.text = "xk".repeat(length / 2);
    p.runs = (0..length).map(|i| Run::new(1, CharProps { del: (i % 2 == 0).then_some(id), ..Default::default() })).collect();
    let original = Document::from_text("former");
    let (out, _) = run_command(&original, &incoming, "review.combine", json!({}), true, false);
    assert_eq!(out.doc.body[0].as_para().unwrap().runs.len(), length + 1);
    endpoints(&out.doc, BODY, &"k".repeat(length / 2), "former");
    assert_refs_in_range(&out.doc);
}

#[test]
fn an_inserted_paragraph_retains_its_own_pending_deletion_marks() {
    let without = Document::from_text("Earlier\nLater");
    for whole_paragraph in [true, false] {
        let text = "Earlier\nInsert provisional name\nLater";
        let range = if whole_paragraph { ((1, 0), (2, 0)) } else { ((1, 7), (1, 19)) };
        let marked = pending_range(text, range.0, range.1);
        let out = combine(&without, &marked, "word");
        let entry = out.doc.body[1].as_para().unwrap();
        assert_eq!(entry.plain_text(), "Insert provisional name");
        assert!(entry.props_of_char(7).del.is_some());
        assert!(entry.props_of_char(7).ins.is_some());
        assert_eq!(entry.mark.del.is_some(), whole_paragraph);
        let expected = if whole_paragraph { "Earlier\nLater" } else { "Earlier\nInsert name\nLater" };
        endpoints(&out.doc, BODY, expected, "Earlier\nLater");
        assert_refs_in_range(&out.doc);

        let (comparison, _) = compare(&without, &marked);
        assert!(!comparison.doc.plain_text(BODY).contains("provisional"));
        endpoints(&comparison.doc, BODY, expected, "Earlier\nLater");
    }
}

#[test]
fn a_deleted_footnote_keeps_the_author_of_a_preexisting_deleted_run() {
    let baseline = Document::from_text("Source");
    let mut annotated = baseline.clone();
    let deleted = revision(&mut annotated, RevisionKind::Delete, EDITOR);
    let footnote = annotated.add_part(PartKind::Footnote, vec![text_block("")]);
    let mut leaf = Paragraph::new();
    object(&mut leaf, note(footnote, NoteKind::Footnote), None);
    add_text(&mut leaf, " ", &CharProps::default());
    let deleted_at = leaf.len();
    add_text(&mut leaf, "Preliminary ", &CharProps { del: Some(deleted), ..Default::default() });
    let surviving_at = leaf.len();
    add_text(&mut leaf, "Reference", &CharProps::default());
    annotated.parts.get_mut(&footnote).unwrap().blocks = vec![para_block(leaf)];
    object(body_para(&mut annotated), note(footnote, NoteKind::Footnote), None);
    let out = combine(&annotated, &baseline, "word");
    let leaf = out.doc.para(StoryRef::part(footnote), &Path::top(0)).unwrap();
    assert_eq!(deleted_author(&out.doc, leaf.props_of_char(deleted_at)), EDITOR);
    assert_eq!(deleted_author(&out.doc, leaf.props_of_char(surviving_at)), COMPARER);
    assert_eq!(deleted_author(&out.doc, &leaf.mark), COMPARER);
    assert_refs_in_range(&out.doc);
}

#[test]
fn a_partial_deleted_token_does_not_inherit_the_adjacent_insertion() {
    let initial = Document::from_text("Keep entry.");
    let pending = pending_word("Keep obsolete entry.", "obsolete");
    let out = combine(&initial, &pending, "word");
    let leaf = out.doc.body[0].as_para().unwrap();
    let position = leaf.text.find("obsolete").unwrap();
    let obsolete = leaf.props_of_char(position);
    let space = leaf.props_of_char(position + "obsolete".len());
    assert!(obsolete.del.is_some());
    assert!(obsolete.ins.is_none());
    assert!(space.ins.is_some());
    assert!(space.del.is_none());
    assert_eq!(resolve(&out.doc, true).plain_text(BODY), "Keep  entry.");
}
