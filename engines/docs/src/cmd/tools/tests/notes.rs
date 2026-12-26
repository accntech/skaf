use super::*;
use skaf_docs_model::para::{OBJ, ShapeKind};
use skaf_docs_model::props::{Align, PropChange};
use skaf_docs_model::table::MAX_TABLE_DEPTH;
use skaf_docs_model::{PartKind, Path, Revision};

const BODY: StoryRef = StoryRef::Body;
const AUTHOR: &str = "Comparison reviewer";

fn add_note(session: &mut Session, at: Pos, label: &str, kind: PartKind) -> u32 {
    session.run("caret.set", &json!({"pos": at})).unwrap();
    let command = if kind == PartKind::Endnote { "references.endnote" } else { "references.footnote" };
    session.run(command, &json!({"text": label})).unwrap();
    *session.doc.parts.keys().next_back().unwrap()
}

fn note_at_end(session: &mut Session, block: usize, label: &str) -> u32 {
    let position = session.doc.body[block].as_para().unwrap().len();
    add_note(session, Pos::body(block, position), label, PartKind::Footnote)
}

fn first(doc: &Document, story: StoryRef) -> &Paragraph {
    doc.para(story, &Path::top(0)).unwrap()
}

fn part(doc: &Document, id: u32) -> &Paragraph {
    first(doc, StoryRef::part(id))
}

fn edit_note(doc: &mut Document, id: u32) -> &mut Paragraph {
    doc.para_mut(StoryRef::part(id), &Path::top(0)).unwrap()
}

fn references(para: &Paragraph) -> Vec<(u32, &CharProps)> {
    para.text
        .match_indices(OBJ)
        .zip(&para.objects)
        .filter_map(|((at, _), object)| match object {
            InlineObject::NoteRef { id, .. } => Some((*id, para.props_of_char(at))),
            _ => None,
        })
        .collect()
}

fn with_incoming(base: &mut Session, incoming: &Session, enable_notes: bool) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("revision.docx");
    crate::io::save_path(&source, &incoming.doc).unwrap();
    base.run("review.compare", &json!({"path": source, "footnotes": enable_notes, "author": AUTHOR})).unwrap()
}

fn reopen(doc: &Document) -> Document {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("copy.docx");
    crate::io::save_path(&file, doc).unwrap();
    crate::io::open_path(&file).unwrap()
}

fn is_changed(props: &CharProps) -> bool {
    props.del.is_some() || props.ins.is_some()
}

fn marked(para: &Paragraph, fragment: &str, insertion: bool) -> bool {
    para.run_ranges().any(|(bytes, props)| (if insertion { props.ins.is_some() } else { props.del.is_some() }) && para.text[bytes].contains(fragment))
}

fn parts_with(doc: &Document, kind: PartKind) -> Vec<u32> {
    doc.parts.iter().filter(|(_, p)| p.kind == kind).map(|(&id, _)| id).collect()
}

fn chosen(doc: &Document, accept: bool) -> Document {
    let mut editor = Session::new(doc.clone());
    editor.run(if accept { "review.acceptAll" } else { "review.rejectAll" }, &json!({})).unwrap();
    editor.doc
}

#[test]
fn text_changes_are_tracked_inside_paired_notes_and_survive_docx() {
    for kind in [PartKind::Footnote, PartKind::Endnote] {
        let without = Document::from_text("Cited work.");
        let mut base = Session::new(without.clone());
        let mut incoming = Session::new(without);
        let id = add_note(&mut base, Pos::body(0, 5), "First transcript", kind);
        add_note(&mut incoming, Pos::body(0, 5), "Second transcript", kind);
        let report = with_incoming(&mut base, &incoming, true);
        assert!(report["changes"].as_u64().unwrap() > 0);
        let body = first(&base.doc, BODY);
        assert_eq!(references(body).len(), 1);
        assert_eq!(references(body)[0].0, id);
        assert!(body.runs.iter().all(|r| !is_changed(&r.props)));
        assert!(marked(part(&base.doc, id), "First", false));
        assert!(marked(part(&base.doc, id), "Second", true));
        let loaded = reopen(&base.doc);
        let carried = part(&loaded, parts_with(&loaded, kind)[0]);
        assert!(marked(carried, "First", false));
        assert!(marked(carried, "Second", true));
        for (accept, expected) in [(true, "Second transcript"), (false, "First transcript")] {
            assert!(part(&chosen(&base.doc, accept), id).plain_text().contains(expected));
        }
    }
}

#[test]
fn paired_note_formatting_retains_reference_style_and_the_text_styles() {
    let mut base = Session::new(Document::from_text("Source."));
    let mut incoming = Session::new(base.doc.clone());
    let a = note_at_end(&mut base, 0, "Shared proof");
    let b = note_at_end(&mut incoming, 0, "Shared added proof");
    for (doc, id) in [(&mut base.doc, a), (&mut incoming.doc, b)] {
        let p = edit_note(doc, id);
        let at = p.text.find("Shared").unwrap();
        p.format(at, at + "Shared".len(), &|props| props.bold = Some(true)).unwrap();
    }
    let added = edit_note(&mut incoming.doc, b);
    let at = added.text.find("added").unwrap();
    added.format(at, at + 5, &|props| props.italic = Some(true)).unwrap();
    let report = with_incoming(&mut base, &incoming, true);
    assert!(report["changes"].as_u64().unwrap() > 0);
    let p = part(&base.doc, a);
    assert_eq!(p.props_of_char(0).style.as_deref(), Some("FootnoteReference"));
    let held = p.props_of_char(p.text.find("Shared").unwrap());
    assert_eq!(held.bold, Some(true));
    assert_ne!(held.style.as_deref(), Some("FootnoteReference"));
    let adopted = p.props_of_char(p.text.find("added").unwrap());
    assert!(adopted.ins.is_some());
    assert_eq!(adopted.italic, Some(true));

    let mut simple = Session::new(Document::from_text("Citation."));
    let simple_id = note_at_end(&mut simple, 0, "Same content");
    let mut aligned = Session::new(simple.doc.clone());
    edit_note(&mut aligned.doc, simple_id).props.align = Some(Align::Center);
    assert_eq!(with_incoming(&mut simple, &aligned, true)["changes"], 1);
    assert_eq!(part(&simple.doc, simple_id).props.align, Some(Align::Center));
    assert!(part(&simple.doc, simple_id).props.fmt_change.is_some());
    let rejected = chosen(&simple.doc, false);
    assert!(part(&rejected, simple_id).props.fmt_change.is_none());
    assert_eq!(part(&rejected, simple_id).props.align, None);
}

#[test]
fn disabling_notes_keeps_paired_footnotes_and_remaps_only_new_ids() {
    let mut base = Session::new(Document::from_text("Beginning.\nMiddle."));
    let discarded = note_at_end(&mut base, 0, "Source one");
    let kept = note_at_end(&mut base, 1, "Source two");
    let mut revised_only = Session::new(base.doc.clone());
    let leaf = edit_note(&mut revised_only.doc, kept);
    leaf.insert_text(leaf.len(), " Changed", &CharProps::default()).unwrap();
    let mut disabled = Session::new(base.doc.clone());
    let report = with_incoming(&mut disabled, &revised_only, false);
    assert_eq!(report["changes"], 0);
    assert!(!report["notHonoured"].as_array().unwrap().contains(&json!("footnotes")));
    assert!(part(&disabled.doc, kept).plain_text().contains("Source two"));
    assert!(part(&disabled.doc, kept).runs.iter().all(|r| !is_changed(&r.props)));
    assert!(!part(&disabled.doc, kept).plain_text().contains("Changed"));

    let mut incoming = Session::new(Document::from_text("Beginning.\nMiddle.\nEnding."));
    note_at_end(&mut incoming, 1, "Source two");
    note_at_end(&mut incoming, 2, "Source three");
    with_incoming(&mut base, &incoming, false);
    let body_ids = base.doc.body.iter().filter_map(|b| b.as_para()).flat_map(references).map(|(id, _)| id).collect::<Vec<_>>();
    assert!(body_ids.contains(&kept));
    let new = *body_ids.last().unwrap();
    assert_ne!(new, kept);
    assert_ne!(new, discarded);
    assert_eq!(base.doc.parts[&new].kind, PartKind::Footnote);
    let loaded = reopen(&base.doc);
    for (anchor, expected) in [("Middle.", "Source two"), ("Ending.", "Source three")] {
        let owner = loaded.body.iter().filter_map(|b| b.as_para()).find(|p| p.plain_text() == anchor).unwrap();
        assert!(part(&loaded, references(owner)[0].0).plain_text().contains(expected));
    }
}

#[test]
fn deleting_inserting_and_editing_notes_do_not_retarget_retained_references() {
    for edited in [false, true] {
        let body = Document::from_text("West.\nCenter.\nEast.");
        let mut base = Session::new(body.clone());
        let mut incoming = Session::new(body);
        let old = note_at_end(&mut base, 0, "Retired note");
        let paired = note_at_end(&mut base, 1, "Center material");
        note_at_end(&mut incoming, 1, if edited { "Center revised material" } else { "Center material" });
        note_at_end(&mut incoming, 2, "New note");
        assert!(with_incoming(&mut base, &incoming, true)["changes"].as_u64().unwrap() > 0);
        let refs = |n: usize| references(base.doc.body[n].as_para().unwrap());
        assert_eq!(refs(0)[0].0, old);
        assert!(refs(0)[0].1.del.is_some());
        assert_eq!(refs(1)[0].0, paired);
        assert!(!is_changed(refs(1)[0].1));
        assert!(refs(2)[0].1.ins.is_some());
        assert!(part(&base.doc, old).runs.iter().all(|r| r.props.del.is_some()));
        assert!(part(&base.doc, refs(2)[0].0).runs.iter().all(|r| r.props.ins.is_some()));
        assert_eq!(marked(part(&base.doc, paired), "revised", true), edited);
    }
}

#[test]
fn lcs_scoring_respects_remaining_work_and_uses_exact_ends() {
    for (a, b, expected) in [
        (&["red", "gold", "olive"][..], &["red", "gold", "olive"][..], 3),
        (&["red", "sand", "olive"][..], &["red", "gold", "olive"][..], 2),
        (&["north", "center", "east", "south"][..], &["up", "center", "east", "down"][..], 2),
        (&["left", "up"][..], &["right", "down"][..], 0),
    ] {
        let mut exhausted = 0;
        assert_eq!(super::super::compare::lcs_len(a, b, &mut exhausted), expected);
        assert_eq!(exhausted, 0);
    }
    let mut budget = 25;
    let common = super::super::compare::lcs_len(&["a", "x", "b"], &["a", "y", "b"], &mut budget);
    assert_eq!((common, budget), (2, 24));
}

#[test]
fn many_long_notes_remain_paired_after_alignment_exhausts_its_budget() {
    let make = |old| {
        let label = if old { "Source references" } else { "Updated citations" };
        let lines = (0..30).map(|i| format!("Topic {i}. {label}.")).collect::<Vec<_>>().join("\n");
        let mut archive = Session::new(Document::from_text(&lines));
        let difference = if old { "conclusions" } else { "discoveries" };
        let context = "quote archive record profile methods tools tests estimate links historical audience ".repeat(7);
        for i in 0..30 {
            let value = format!("Primary index {i} lists {difference} with documentation. {context}");
            note_at_end(&mut archive, i, &value);
        }
        archive
    };
    let mut original = make(true);
    let updated = make(false);
    assert!(with_incoming(&mut original, &updated, true)["changes"].as_u64().unwrap() >= 30);
    let notes = parts_with(&original.doc, PartKind::Footnote);
    assert_eq!(notes.len(), 30);
    for id in notes {
        let note = part(&original.doc, id);
        assert!(marked(note, "conclusions", false), "{}", note.plain_text());
        assert!(marked(note, "discoveries", true), "{}", note.plain_text());
    }
}

#[test]
fn alignment_past_the_run_limit_keeps_each_note_with_its_original_anchor() {
    let total = super::super::compare::MAX_NOTE_ALIGN_RUN + 1;
    for (shift, drop_first) in [(1, false), (0, true)] {
        let timeline = (0..total).map(|i| format!("Exhibit {i} supplies a citation.")).collect::<Vec<_>>().join("\n");
        let mut base = Session::new(Document::from_text(&timeline));
        let mut incoming = Session::new(Document::from_text(&format!("{}{timeline}", if shift == 1 { "Preface.\n" } else { "" })));
        let ids = (0..total)
            .map(|i| {
                let kept = note_at_end(&mut base, i, &format!("Record #{i}: original account."));
                if i != 0 || !drop_first {
                    note_at_end(&mut incoming, i + shift, &format!("Record #{i}: revised statement."));
                }
                kept
            })
            .collect::<Vec<_>>();
        assert!(with_incoming(&mut base, &incoming, true)["changes"].as_u64().unwrap() >= total as u64);
        assert_eq!(parts_with(&base.doc, PartKind::Footnote).len(), total);
        for (index, id) in ids.iter().copied().enumerate() {
            let body = base.doc.body[index + shift].as_para().unwrap();
            assert_eq!(references(body)[0].0, id);
            let record = part(&base.doc, id);
            if index == 0 && drop_first {
                assert!(references(body)[0].1.del.is_some());
                assert!(record.runs.iter().all(|r| r.props.del.is_some()));
            } else {
                assert!(!is_changed(references(body)[0].1));
                assert!(record.plain_text().contains(&format!("Record #{index}:")));
                assert!(marked(record, "original", false));
                assert!(marked(record, "revised", true));
            }
        }
        let story = StoryRef::part(ids[120]);
        let limit = first(&base.doc, story).len();
        base.run(
            "select.range",
            &json!({
                "anchor": Pos::new(story, Path::top(0), 0),
                "focus": Pos::new(story, Path::top(0), limit),
            }),
        )
        .unwrap();
        base.run("review.reject", &json!({})).unwrap();
        assert_eq!(base.doc.plain_text(story).trim(), "Record #120: original account.");
        assert!(first(&base.doc, story).runs.iter().all(|r| !is_changed(&r.props)));
        assert!(marked(part(&base.doc, ids[121]), "revised", true));
    }
}

#[test]
fn repeated_note_text_is_matched_by_reference_position_and_segment() {
    let mut base = Session::new(Document::from_text("One.\nTwo.\nThree.\nFour.\nFive."));
    let mut incoming = Session::new(base.doc.clone());
    let prior = ["Shared citation", "initial inquiry", "Shared citation", "Shared citation", "initial minutes"];
    let revised = ["Shared citation", "updated inquiry", "Shared citation", "Shared citation", "initial inquiry"];
    let ids = prior
        .into_iter()
        .zip(revised)
        .enumerate()
        .map(|(i, (old, new))| {
            note_at_end(&mut incoming, i, new);
            note_at_end(&mut base, i, old)
        })
        .collect::<Vec<_>>();
    with_incoming(&mut base, &incoming, true);
    assert_eq!(parts_with(&base.doc, PartKind::Footnote), ids);
    for (i, id) in ids.iter().copied().enumerate() {
        let p = base.doc.body[i].as_para().unwrap();
        assert_eq!(references(p)[0].0, id);
        assert!(p.runs.iter().all(|r| !is_changed(&r.props)));
    }
    for (id, old, new) in [(ids[1], "initial", "updated"), (ids[4], "minutes", "inquiry")] {
        let affected = part(&base.doc, id);
        assert!(marked(affected, old, false));
        assert!(marked(affected, new, true));
    }
}

#[test]
fn duplicate_notes_survive_removal_of_the_earlier_anchor_and_its_surrounding_text() {
    for remove_clause in [false, true] {
        let mut base = Session::new(Document::from_text("Opening assertion. Closing argument."));
        let earlier = add_note(&mut base, Pos::body(0, "Opening assertion".len()), "Identical citation", PartKind::Footnote);
        let later =
            add_note(&mut base, Pos::body(0, "Opening assertion. Closing argument".len() + OBJ.len_utf8()), "Identical citation", PartKind::Footnote);
        let formerly = edit_note(&mut base.doc, earlier);
        formerly.format(0, formerly.len(), &|p| p.bold = Some(true)).unwrap();
        let revised_text = if remove_clause { "Closing argument." } else { "Opening assertion. Closing argument." };
        let mut incoming = Session::new(Document::from_text(revised_text));
        add_note(&mut incoming, Pos::body(0, revised_text.len() - 1), "Identical citation", PartKind::Footnote);
        with_incoming(&mut base, &incoming, true);
        let both = references(first(&base.doc, BODY));
        assert_eq!(both.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [earlier, later]);
        assert!(both[0].1.del.is_some());
        assert!(!is_changed(both[1].1));
        assert!(part(&base.doc, earlier).runs.iter().all(|r| r.props.del.is_some()));
        assert!(part(&base.doc, later).runs.iter().all(|r| !is_changed(&r.props) && r.props.fmt_change.is_none()));
    }

    let mut base = Session::new(Document::from_text("First clause.\nLast clause."));
    let old = note_at_end(&mut base, 0, "Repeated reference");
    let keep = note_at_end(&mut base, 1, "Repeated reference");
    let mut incoming = Session::new(Document::from_text("Last clause."));
    note_at_end(&mut incoming, 0, "Repeated reference");
    with_incoming(&mut base, &incoming, true);
    let ids = base.doc.body.iter().filter_map(|b| b.as_para()).flat_map(references).map(|(id, v)| (id, v.del.is_some())).collect::<Vec<_>>();
    assert_eq!(ids, [(old, true), (keep, false)]);
    assert!(part(&base.doc, old).runs.iter().all(|r| r.props.del.is_some()));
}

#[test]
fn moving_a_reference_changes_its_offset_but_keeps_the_body_text() {
    let mut base = Session::new(Document::from_text("Chapter one. Chapter two."));
    let mut incoming = Session::new(base.doc.clone());
    add_note(&mut base, Pos::body(0, "Chapter one".len()), "Comment", PartKind::Footnote);
    add_note(&mut incoming, Pos::body(0, "Chapter one. Chapter two".len()), "Comment", PartKind::Footnote);
    assert!(with_incoming(&mut base, &incoming, true)["changes"].as_u64().unwrap() > 0);
    let p = first(&base.doc, BODY);
    assert!(references(p).iter().any(|(_, props)| props.del.is_some()));
    assert!(references(p).iter().any(|(_, props)| props.ins.is_some()));
    for (accept, prefix) in [(false, "Chapter one"), (true, "Chapter one. Chapter two")] {
        let resolved = chosen(&base.doc, accept);
        let text = &first(&resolved, BODY).text;
        assert_eq!(text.split_once(OBJ).unwrap().0, prefix);
        assert_eq!(resolved.plain_text(BODY), "Chapter one. Chapter two.");
    }
}

#[test]
fn inline_context_breaks_ties_between_two_edited_notes_in_one_paragraph() {
    let text = "Opening. Closing.";
    let mut base = Session::new(Document::from_text(text));
    let old = add_note(&mut base, Pos::body(0, "Opening".len()), "Orange citation.", PartKind::Footnote);
    let mut incoming = Session::new(Document::from_text(text));
    add_note(&mut incoming, Pos::body(0, "Opening".len()), "Yellow citation.", PartKind::Footnote);
    add_note(&mut incoming, Pos::body(0, "Opening. Closing".len() + OBJ.len_utf8()), "Purple citation.", PartKind::Footnote);
    with_incoming(&mut base, &incoming, true);
    assert!(part(&base.doc, old).plain_text().contains("Yellow"));
    assert!(!part(&base.doc, old).plain_text().contains("Purple"));
    let ids = parts_with(&base.doc, PartKind::Footnote);
    assert_eq!(ids.len(), 2);
    let added = part(&base.doc, *ids.iter().find(|&&id| id != old).unwrap());
    assert!(added.plain_text().contains("Purple"));
    assert!(added.runs.iter().all(|r| r.props.ins.is_some()));
}

#[test]
fn a_note_at_the_deepest_supported_cell_has_a_distinct_resolvable_id() {
    let mut base = Session::new(Document::from_text("Intro."));
    let old = note_at_end(&mut base, 0, "Survey testimony");
    let mut incoming = Session::new(Document::from_text("Intro."));
    incoming.run("caret.set", &json!({"pos": Pos::body(0, 6)})).unwrap();
    for _ in 0..MAX_TABLE_DEPTH {
        incoming.run("insert.table", &json!({"rows": 1, "cols": 1})).unwrap();
    }
    incoming.run("text.insert", &json!({"text": "Deep citation"})).unwrap();
    let position = incoming.sel.drag.end.clone();
    assert_eq!(position.path.depth(), MAX_TABLE_DEPTH);
    add_note(&mut incoming, position, "Interior catalogue index", PartKind::Footnote);
    with_incoming(&mut base, &incoming, true);
    let mut jobs = vec![(0, &base.doc.body)];
    let mut found = None;
    while let Some((depth, blocks)) = jobs.pop() {
        for sub in blocks {
            match sub.as_ref() {
                Block::Grid(t) => jobs.extend(t.rows.iter().flat_map(|r| r.cells.iter().map(|c| (depth + 1, &c.blocks)))),
                Block::Text(p) if depth == MAX_TABLE_DEPTH && p.plain_text().contains("Deep citation") => {
                    found = Some(references(p)[0].0);
                }
                _ => {}
            }
        }
    }
    let id = found.expect("deeply nested reference");
    assert_ne!(id, old);
    assert!(part(&base.doc, id).plain_text().contains("Interior catalogue index"));
    assert!(part(&base.doc, old).plain_text().contains("Survey testimony"));
}

#[test]
fn paired_and_adopted_notes_drop_foreign_revision_indices() {
    let shell = Document::from_text("Before.\nAfter.");
    let mut base = Session::new(shell.clone());
    let mut incoming = Session::new(shell);
    let original = note_at_end(&mut base, 0, "Shared content");
    let paired = note_at_end(&mut incoming, 0, "Shared content");
    let replaced = note_at_end(&mut incoming, 1, "Added reference");
    for category in [RevisionKind::Insert, RevisionKind::Format] {
        incoming.doc.revisions.push(Revision::new(category, "Imported reviewer", "2026-03-05T05:06:07Z"));
    }
    for id in [paired, replaced] {
        let p = edit_note(&mut incoming.doc, id);
        let final_run = p.runs.last_mut().unwrap();
        final_run.props.ins = Some(0);
        final_run.props.fmt_change = PropChange::boxed(1, CharProps::default());
        if id == replaced {
            final_run.props.bold = Some(true);
        }
    }
    let carried = reopen(&incoming.doc);
    assert!(parts_with(&carried, PartKind::Footnote).iter().any(|&id| part(&carried, id).runs.iter().any(|r| r.props.fmt_change.is_some())));
    with_incoming(&mut base, &incoming, true);
    assert!(part(&base.doc, original).runs.iter().all(|r| !is_changed(&r.props) && r.props.fmt_change.is_none()));
    let adopted = references(base.doc.body[1].as_para().unwrap())[0].0;
    let p = part(&base.doc, adopted);
    assert!(p.runs.iter().any(|r| r.props.bold == Some(true)));
    for r in &p.runs {
        assert_eq!(r.props.del, None);
        assert!(r.props.fmt_change.is_none());
        assert_eq!(base.doc.revisions[r.props.ins.unwrap() as usize].author, AUTHOR);
    }
}

fn image(media: &str) -> InlineObject {
    InlineObject::Image {
        media: media.into(),
        w: 30.0,
        h: 20.0,
        alt: "Source scan".into(),
        float: Default::default(),
        crop: [0.0; 4],
        fx: Default::default(),
        ole: None,
    }
}

fn note_box(story: u32) -> InlineObject {
    crate::cmd::tests::fixture_shape(ShapeKind::TextBox, [98.0, 42.0], Default::default(), Some(story), Default::default())
}

fn put_object(doc: &mut Document, id: u32, object: InlineObject) {
    let p = edit_note(doc, id);
    p.insert_object(p.len(), object, &CharProps::default()).unwrap();
}

fn media_for(doc: &Document, id: u32) -> Vec<&[u8]> {
    part(doc, id)
        .objects
        .iter()
        .filter_map(|object| match object {
            InlineObject::Image { media, .. } => Some(doc.media[media].as_slice()),
            _ => None,
        })
        .collect()
}

fn boxed_story(doc: &mut Document, text: &str) -> u32 {
    doc.add_part(PartKind::TextBox, vec![para_block(Paragraph::with_text(text, CharProps::default()))])
}

fn box_id(doc: &Document, id: u32) -> u32 {
    part(doc, id).objects.iter().find_map(InlineObject::text_box).unwrap()
}

#[test]
fn a_new_text_box_inside_a_paired_note_is_adopted_before_diffing() {
    let mut base = Session::new(Document::from_text("Note pointer."));
    let note = note_at_end(&mut base, 0, "Shared source");
    let mut incoming = Session::new(base.doc.clone());
    let boxed = boxed_story(&mut incoming.doc, "Additional commentary");
    put_object(&mut incoming.doc, note, note_box(boxed));
    let result = with_incoming(&mut base, &incoming, true);
    assert!(result["changes"].as_u64().unwrap() > 0);
    let adopted = box_id(&base.doc, note);
    assert_eq!(base.doc.parts[&adopted].kind, PartKind::TextBox);
    assert_eq!(part(&base.doc, adopted).plain_text(), "Additional commentary");
}

#[test]
fn note_media_collisions_and_nested_text_box_images_round_trip_independently() {
    let png = |color| {
        let sample = image::RgbaImage::from_pixel(5, 3, image::Rgba(color));
        skaf_docs_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(sample), image::ImageFormat::Png).unwrap()
    };
    let red = png([230, 0, 5, 255]);
    let blue = png([0, 90, 220, 255]);
    let green = png([0, 170, 80, 255]);
    let mut base = Session::new(Document::from_text("Shared anchor.\nSecond anchor."));
    let mut incoming = Session::new(base.doc.clone());
    let old = note_at_end(&mut base, 0, "Shared source");
    let revised = note_at_end(&mut incoming, 0, "Shared source");
    let adopted = note_at_end(&mut incoming, 1, "Added source");
    for (doc, bytes) in [(&mut base.doc, &red), (&mut incoming.doc, &blue)] {
        doc.media.insert("image1.png".into(), Arc::new(bytes.clone()));
    }
    incoming.doc.media.insert("image2.png".into(), Arc::new(green.clone()));
    put_object(&mut base.doc, old, image("image1.png"));
    put_object(&mut incoming.doc, revised, image("image1.png"));
    put_object(&mut incoming.doc, adopted, image("image1.png"));
    let parent = boxed_story(&mut incoming.doc, "Outside");
    let child = boxed_story(&mut incoming.doc, "Inside");
    put_object(&mut incoming.doc, adopted, note_box(parent));
    put_object(&mut incoming.doc, parent, note_box(child));
    put_object(&mut incoming.doc, child, image("image2.png"));
    assert_eq!(reopen(&incoming.doc).media["image1.png"].as_slice(), blue);
    let result = with_incoming(&mut base, &incoming, true);
    assert!(result["changes"].as_u64().unwrap() > 0);
    let out = reopen(&base.doc);
    assert_eq!(parts_with(&out, PartKind::Footnote).len(), 2);
    let shared = references(out.body[0].as_para().unwrap())[0].0;
    let new = references(out.body[1].as_para().unwrap())[0].0;
    let distinct = media_for(&out, shared);
    assert_eq!(distinct.len(), 2);
    assert!(distinct.contains(&red.as_slice()));
    assert!(distinct.contains(&blue.as_slice()));
    assert_eq!(media_for(&out, new), [blue.as_slice()]);
    assert_eq!(media_for(&out, box_id(&out, box_id(&out, new))), [green.as_slice()]);
}
