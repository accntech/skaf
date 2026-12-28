use super::*;

fn expired(id: u32, text: &str) -> Arc<Block> {
    let mut leaf = Paragraph::with_text(text, CharProps { del: Some(id), ..Default::default() });
    leaf.mark.del = Some(id);
    para_block(leaf)
}

fn block_labels(blocks: &[Arc<Block>]) -> Vec<String> {
    blocks
        .iter()
        .map(|block| match block.as_ref() {
            Block::Text(p) => p.plain_text(),
            Block::Grid(t) => format!("[{}]", block_labels(&t.rows[0].cells[0].blocks).join("|")),
        })
        .collect()
}

#[test]
fn existing_document_deletions_are_resolved_in_both_input_positions() {
    let clean = Document::from_text("Keep the schedule.");
    let old = pending_word("Keep the obsolete schedule.", "obsolete ");
    let new = pending_word("Keep the unofficial schedule.", "unofficial ");
    for (a, b) in [(&old, &clean), (&clean, &new), (&old, &new)] {
        let (out, stats) = compare(a, b);
        assert_eq!(stats["changes"], 0);
        endpoints(&out.doc, BODY, "Keep the schedule.", "Keep the schedule.");
    }
    let changed = Document::from_text("Share the schedule.");
    let (out, stats) = compare(&old, &changed);
    assert!(stats["changes"].as_u64().unwrap() > 0);
    assert!(!out.doc.plain_text(BODY).contains("obsolete"));
    endpoints(&out.doc, BODY, "Share the schedule.", "Keep the schedule.");
}

#[test]
fn joins_across_deleted_marks_and_complete_middle_paragraphs() {
    let deleted = pending_range("Start retired.\nDiscard everything.\nFormer finish.", (0, 6), (2, 7));
    let clean = Document::from_text("Start finish.");
    for out in compare_both(&deleted, &clean) {
        assert_eq!(out.doc.body.len(), 1);
        endpoints(&out.doc, BODY, "Start finish.", "Start finish.");
    }
    let deleted = pending_range("Open.\nOutdated.\nClose.", (1, 0), (2, 0));
    let (out, _) = compare(&Document::from_text("Open.\nRevised."), &deleted);
    endpoints(&out.doc, BODY, "Open.\nClose.", "Open.\nRevised.");
}

#[test]
fn terminal_deleted_paragraphs_preserve_the_minimum_story_structure() {
    for initial in ["", "Retain"] {
        let mut marked = Document::new();
        let id = revision(&mut marked, RevisionKind::Delete, EDITOR);
        marked.body = vec![text_block(initial), expired(id, "First expired"), expired(id, "Last expired")];
        let clean = Document::from_text(initial);
        for nested in [false, true] {
            let mut left = marked.clone();
            let mut right = clean.clone();
            if nested {
                left.body = vec![boxed(left.body), text_block("")];
                right.body = vec![boxed(right.body), text_block("")];
            }
            for output in compare_both(&left, &right) {
                assert_eq!(block_labels(&output.doc.body), block_labels(&right.body));
            }
        }
    }
    let mut entirely_deleted = Document::new();
    let id = revision(&mut entirely_deleted, RevisionKind::Delete, EDITOR);
    entirely_deleted.body = vec![expired(id, "only paragraph")];
    for output in compare_both(&entirely_deleted, &Document::new()) {
        assert_eq!(block_labels(&output.doc.body), [""]);
    }
}

#[test]
fn table_boundaries_need_trailing_paragraphs_and_intertable_separators() {
    for tables in [1, 2] {
        let mut before = Document::new();
        let id = revision(&mut before, RevisionKind::Delete, EDITOR);
        let stale = || expired(id, "removed boundary");
        let mut marked = vec![stale()];
        let mut clean = Vec::new();
        for index in 0..tables {
            let nested = boxed(vec![text_block(&format!("cell {index}"))]);
            marked.extend([nested.clone(), stale()]);
            clean.extend([nested, text_block("")]);
        }
        let mut after = Document::new();
        for levels in 0..3 {
            before.body = marked.clone();
            after.body = clean.clone();
            for output in compare_both(&before, &after) {
                assert_eq!(block_labels(&output.doc.body), block_labels(&after.body), "depth {levels}");
            }
            marked = vec![boxed(marked), text_block("")];
            clean = vec![boxed(clean), text_block("")];
        }
    }
}

#[test]
fn headers_and_footers_normalize_like_body_cells() {
    let clean = Document::from_text("Main text.");
    let mut marked = clean.clone();
    let id = revision(&mut marked, RevisionKind::Delete, EDITOR);
    let hdr = marked.add_part(PartKind::Header, vec![text_block("Dawn"), boxed(vec![text_block("H")]), expired(id, "after header")]);
    let ftr = marked.add_part(PartKind::Footer, vec![expired(id, "before footer"), boxed(vec![text_block("F")]), expired(id, "after footer")]);
    marked.last_section.headers.default = Some(hdr);
    marked.last_section.footers.default = Some(ftr);
    let (out, stats) = compare_native(&marked, &clean, false);
    assert_eq!(stats["changes"], 0);
    assert_eq!(block_labels(&out.doc.parts[&hdr].blocks), ["Dawn", "[H]", ""]);
    assert_eq!(block_labels(&out.doc.parts[&ftr].blocks), ["[F]", ""]);
}

#[test]
fn paragraph_join_keeps_prefix_properties_and_the_surviving_mark() {
    let mut doc = Document::new();
    let id = revision(&mut doc, RevisionKind::Delete, EDITOR);
    let insert = revision(&mut doc, RevisionKind::Insert, EDITOR);
    let first = fixture_line("Fresh ", |line| {
        line.props.align = Some(Align::Center);
        line.mark.del = Some(id);
        line.mark.bold = Some(true);
    });
    let second = fixture_line("copy ", |line| line.mark.del = Some(id));
    let mut end = fixture_line("here.", |line| {
        line.mark.size = Some(11.0);
        line.mark.ins = Some(insert);
    });
    let mut section = doc.last_section.clone();
    section.margin_left = 52.0;
    let mut end_section = section.clone();
    end_section.margin_top = 54.0;
    end.section = Some(Box::new(end_section.clone()));
    doc.last_section = section;
    doc.body = vec![expired(id, "gone prefix"), para_block(first), para_block(second), para_block(end), text_block("next")];
    let resolved = resolve(&doc, true);
    let (session, stats) = compare_native(&doc, &resolved, false);
    assert_eq!(stats["changes"], 0, "{stats}");
    let first = session.doc.body[0].as_para().unwrap();
    assert_eq!(first.plain_text(), "Fresh copy here.");
    assert_eq!(first.props.align, Some(Align::Center));
    assert_eq!(first.mark.bold, None);
    assert_eq!(first.mark.size, Some(11.0));
    let (edited, _) = compare_native(&doc, &Document::from_text("next"), false);
    let from_base = edited.doc.body[0].as_para().unwrap();
    assert_eq!(from_base.mark.ins, Some(insert));
    assert!(from_base.mark.del.is_some());
    assert_eq!(first.section.as_ref().unwrap().margin_top, end_section.margin_top);
    assert_eq!(session.doc.last_section.margin_left, 52.0);
}

#[test]
fn nested_tracks_normalize_in_both_directions_beyond_sixteen_levels() {
    let mut annotated = Document::new();
    let id = revision(&mut annotated, RevisionKind::Delete, EDITOR);
    let note_id = annotated.add_part(PartKind::Footnote, vec![text_block("Still cited")]);
    let leaf = fixture_line("Visible ", |line| {
        add_text(line, "retired", &CharProps { del: Some(id), ..Default::default() });
        object(line, note(note_id, NoteKind::Footnote), None);
    });
    let clean_leaf = fixture_line("Visible ", |line| object(line, note(note_id, NoteKind::Footnote), None));
    let nest = |leaf| (0..18).fold(vec![para_block(leaf)], |children, _| vec![boxed(children), text_block("")]);
    let mut clean = annotated.clone();
    clean.body = nest(clean_leaf);
    annotated.body = nest(leaf);
    for (source, target) in [(&annotated, &clean), (&clean, &annotated)] {
        let (out, stats) = compare_native(source, target, false);
        assert_eq!(stats["changes"], 0);
        assert_eq!(block_labels(&out.doc.body), block_labels(&clean.body));
        assert_eq!(out.doc.plain_text(StoryRef::part(note_id)), "Still cited");
    }
}

#[test]
fn deleted_parts_and_surviving_shared_anchors_follow_story_reachability() {
    #[derive(Debug, Clone, Copy)]
    enum Root {
        None,
        Body,
        Header,
        Footer,
        Separator,
        Notice,
        LinkedBox,
    }
    for root in [Root::None, Root::Body, Root::Header, Root::Footer, Root::Separator, Root::Notice, Root::LinkedBox] {
        for direct in [true, false] {
            let original = Document::from_text("Root");
            let mut marked = original.clone();
            let id = revision(&mut marked, RevisionKind::Delete, EDITOR);
            let fn_id = marked.add_part(PartKind::Footnote, vec![text_block("Referent")]);
            let orphan = marked.add_part(PartKind::Endnote, vec![text_block("Unrelated orphan")]);
            let target = fixture_line("Inside ", |line| object(line, note(fn_id, NoteKind::Footnote), None));
            let tail = marked.add_part(PartKind::TextBox, vec![para_block(target)]);
            object(body_para(&mut marked), box_anchor(tail), Some(id));
            let host = fixture_line("Host ", |line| object(line, box_anchor(tail), None));
            let part = match root {
                Root::None => None,
                Root::Body => {
                    object(body_para(&mut marked), box_anchor(tail), None);
                    None
                }
                Root::Header => {
                    let hdr = marked.add_part(PartKind::Header, vec![para_block(host)]);
                    marked.last_section.headers.default = Some(hdr);
                    Some(hdr)
                }
                Root::Footer => {
                    let ftr = marked.add_part(PartKind::Footer, vec![para_block(host)]);
                    marked.last_section.footers.default = Some(ftr);
                    Some(ftr)
                }
                Root::Separator => {
                    marked.footnote_separators.separator = Some(vec![para_block(host)]);
                    None
                }
                Root::Notice => {
                    marked.endnote_separators.continuation_notice = Some(vec![para_block(host)]);
                    None
                }
                Root::LinkedBox => {
                    let head = marked.add_part(PartKind::TextBox, vec![text_block("Beginning")]);
                    let middle = marked.add_part(PartKind::TextBox, vec![text_block("Middle")]);
                    marked.parts.get_mut(&head).unwrap().body.next = Some(middle);
                    marked.parts.get_mut(&middle).unwrap().body.next = Some(tail);
                    object(body_para(&mut marked), box_anchor(head), None);
                    Some(head)
                }
            };
            let (out, stats) = compare_native(&marked, &original, direct);
            let retain = !matches!(root, Root::None);
            assert_eq!(out.doc.parts.contains_key(&tail), retain, "{root:?} {direct} {stats}");
            assert_eq!(out.doc.parts.contains_key(&fn_id), retain, "{root:?} {direct} {stats}");
            assert!(out.doc.parts.contains_key(&orphan));
            if let Some(part) = part {
                assert!(out.doc.parts.contains_key(&part));
                if matches!(root, Root::LinkedBox) {
                    let middle = out.doc.parts[&part].body.next.unwrap();
                    assert_eq!(out.doc.parts[&middle].body.next, Some(tail));
                }
            }
        }
    }
}

#[test]
fn alternating_runs_and_loose_note_separators_keep_their_live_fragments() {
    let mut marked = Document::new();
    let id = revision(&mut marked, RevisionKind::Delete, EDITOR);
    let dropped = marked.add_part(PartKind::Endnote, vec![text_block("Dropped")]);
    let mut a = Paragraph::new();
    let mut b = Paragraph::new();
    for index in 0..1024 {
        let props = CharProps { del: Some(id), italic: Some(index % 2 != 0), ..Default::default() };
        add_text(&mut a, "discard", &props);
        add_text(&mut b, "discard", &props);
        if index % 128 == 0 {
            add_text(&mut a, "keep ", &CharProps::default());
            add_text(&mut b, "separator ", &CharProps::default());
        }
    }
    object(&mut a, note(dropped, NoteKind::Endnote), Some(id));
    b.mark.del = Some(id);
    let mut empty = Paragraph::new();
    add_text(&mut empty, "Removed", &CharProps { bold: Some(true), del: Some(id), ..Default::default() });
    marked.body = vec![para_block(a), para_block(empty)];
    marked.endnote_separators.separator = Some(vec![para_block(b), text_block("separate")]);
    let mut expected = Document::from_text(&"keep ".repeat(8));
    let mut expected_empty = Paragraph::new();
    expected_empty.mark.bold = Some(true);
    expected.body.push(para_block(expected_empty));
    let (out, result) = compare_native(&marked, &expected, false);
    assert_eq!(result["changes"], 0, "{result}");
    assert_eq!(out.doc.body[1].as_para().unwrap().mark.bold, Some(true));
    let separator = out.doc.endnote_separators.separator.as_ref().unwrap();
    assert_eq!(block_labels(separator), ["separator ".repeat(8), "separate".into()]);
    assert_eq!(separator[0].as_para().unwrap().mark.del, None);
    assert!(!out.doc.parts.contains_key(&dropped));
}

#[test]
fn a_long_chain_of_deleted_marks_joins_into_one_paragraph() {
    let mut marked = Document::new();
    let delete = revision(&mut marked, RevisionKind::Delete, EDITOR);
    let item = "Join this extended block. ";
    let paragraphs = 2000;
    marked.body =
        (0..paragraphs).map(|index| para_block(fixture_line(item, |line| line.mark.del = (index + 1 < paragraphs).then_some(delete)))).collect();
    let text = item.repeat(paragraphs);
    let clean = Document::from_text(&text);
    let (out, report) = compare(&marked, &clean);
    assert_eq!(report["changes"], 0, "{report}");
    assert_eq!(out.doc.body.len(), 1);
    assert_eq!(out.doc.plain_text(BODY), text);
}

#[test]
fn all_editable_stories_keep_the_same_normalized_content_as_accept_all() {
    let mut marked = Document::from_text("Anchor");
    let delete = revision(&mut marked, RevisionKind::Delete, EDITOR);
    let story = || {
        let first = fixture_line("Valid ", |line| {
            line.mark.del = Some(delete);
            add_text(line, "discarded", &CharProps { del: Some(delete), ..Default::default() });
        });
        let mut second = Paragraph::new();
        object(
            &mut second,
            InlineObject::Field {
                instr: "QUOTE answer".into(),
                result: "answer".into(),
                locked: true,
                dirty: false,
                code: false,
                form: String::new(),
            },
            None,
        );
        vec![para_block(first), para_block(second)]
    };
    let header = marked.add_part(PartKind::Header, story());
    let footer = marked.add_part(PartKind::Footer, story());
    let footnote = marked.add_part(PartKind::Footnote, story());
    let endnote = marked.add_part(PartKind::Endnote, story());
    let textbox = marked.add_part(PartKind::TextBox, story());
    marked.last_section.headers.default = Some(header);
    marked.last_section.footers.default = Some(footer);
    let body = body_para(&mut marked);
    object(body, note(footnote, NoteKind::Footnote), None);
    object(body, note(endnote, NoteKind::Endnote), None);
    object(body, box_anchor(textbox), None);
    let plain = resolve(&marked, true);
    for out in compare_both(&marked, &plain) {
        for kind in [PartKind::Header, PartKind::Footer, PartKind::Footnote, PartKind::Endnote, PartKind::TextBox] {
            let part = out.doc.parts.values().find(|part| part.kind == kind).unwrap_or_else(|| panic!("missing {kind:?} story"));
            let blocks = &part.blocks;
            assert_eq!(block_labels(blocks), ["Valid answer"]);
            let leaf = blocks[0].as_para().unwrap();
            assert!(matches!(&leaf.objects[0], InlineObject::Field { instr, .. } if instr == "QUOTE answer"));
        }
    }
}
