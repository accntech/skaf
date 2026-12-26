use super::*;
use skaf_docs_model::props::{CellMergeChange, MergeMark};

const SHADE: Rgb = Rgb(236, 245, 189);

fn format_change<T: Default>(id: Option<u32>) -> Option<Box<PropChange<T>>> {
    id.and_then(|id| PropChange::boxed(id, T::default()))
}

fn changed_paragraph(id: Option<u32>, text: &str) -> Paragraph {
    let mut p = Paragraph::with_text(text, CharProps { bold: Some(true), fmt_change: format_change(id), ..Default::default() });
    p.mark.italic = Some(true);
    p.mark.fmt_change = format_change(id);
    p.props.align = Some(Align::Center);
    p.props.fmt_change = format_change(id);
    p
}

fn decorated_cell(id: Option<u32>, children: Vec<Arc<Block>>) -> Cell {
    let mut item = cell(children);
    item.props.shading = Some(SHADE);
    item.props.fmt_change = format_change(id);
    item
}

fn formatted_book(author: Option<&str>, neighbor: &str, inner: bool) -> Document {
    let mut doc = Document::new();
    let id = author.map(|author| revision(&mut doc, RevisionKind::Format, author));
    let content = para_block(changed_paragraph(id, "Reference line"));
    let item = decorated_cell(id, if inner { vec![boxed(vec![content]), text_block("")] } else { vec![content] });
    let row = Row { cells: vec![item, cell(vec![text_block(neighbor)])], ..Default::default() };
    let mut tbl = Table { grid: vec![100.0, 200.0], rows: vec![row], ..Default::default() };
    tbl.props.align = Some(Align::Center);
    tbl.props.fmt_change = format_change(id);
    tbl.rows[0].props.cant_split = true;
    tbl.rows[0].props.fmt_change = format_change(id);
    doc.body = vec![Arc::new(Block::Grid(tbl)), text_block("")];
    doc
}

fn formatting_ids(doc: &Document, nested: bool) -> [Option<u32>; 6] {
    let table = doc.body[0].as_table().unwrap();
    let row = &table.rows[0];
    let item = &row.cells[0];
    let path = if nested { Path(vec![0, 0, 0, 0, 0, 0, 0]) } else { Path(vec![0, 0, 0, 0]) };
    let p = doc.para(BODY, &path).unwrap();
    [
        table.props.fmt_change.as_ref().map(|c| c.edit.revision),
        row.props.fmt_change.as_ref().map(|c| c.edit.revision),
        item.props.fmt_change.as_ref().map(|c| c.edit.revision),
        p.props.fmt_change.as_ref().map(|c| c.edit.revision),
        p.mark.fmt_change.as_ref().map(|c| c.edit.revision),
        p.props_of_char(0).fmt_change.as_ref().map(|c| c.edit.revision),
    ]
}

#[test]
fn base_format_history_survives_at_all_six_levels_in_matching_and_edited_tables() {
    for nested in [false, true] {
        for neighbor in ["Match this", "New value"] {
            let original = formatted_book(Some(EDITOR), "Match this", nested);
            let incoming = formatted_book(Some("Other reviewer"), neighbor, nested);
            let (out, tally) = compare(&original, &incoming);
            assert_eq!(tally["changes"] == 0, neighbor == "Match this");
            assert_eq!(formatting_ids(&out.doc, nested), [Some(0); 6]);
            assert_eq!(out.doc.revisions[0].author, EDITOR);
            assert_refs_in_range(&out.doc);
            let kept = resolve(&out.doc, true);
            let reverted = resolve(&out.doc, false);
            assert_eq!(formatting_ids(&kept, nested), [None; 6]);
            assert_eq!(formatting_ids(&reverted, nested), [None; 6]);
            let kept_top = kept.body[0].as_table().unwrap();
            let old_top = reverted.body[0].as_table().unwrap();
            assert_eq!(kept_top.props.align, Some(Align::Center));
            assert_eq!(old_top.props.align, None);
            assert!(kept_top.rows[0].props.cant_split);
            assert!(!old_top.rows[0].props.cant_split);
            assert_eq!(kept_top.rows[0].cells[0].props.shading, Some(SHADE));
            assert_eq!(old_top.rows[0].cells[0].props.shading, None);
        }
    }
}

#[test]
fn incoming_formatting_history_never_adopts_a_base_revision_number() {
    let layout = formatted_book(None, "Side", false);
    for text in ["Side", "Changed"] {
        let mut original = layout.clone();
        revision(&mut original, RevisionKind::Delete, "Different base author");
        let incoming = formatted_book(Some("Incoming author"), text, false);
        let (out, _) = compare_native(&original, &incoming, false);
        assert_eq!(formatting_ids(&out.doc, false), [None; 6]);
        assert_refs_in_range(&out.doc);
        for accept in [true, false] {
            let result = resolve(&out.doc, accept);
            let leaf = result.para(BODY, &Path(vec![0, 0, 0, 0])).unwrap();
            assert_eq!(leaf.props_of_char(0).bold, Some(true));
            assert!(leaf.mark.fmt_change.is_none());
            assert_eq!(leaf.props.align, Some(Align::Center));
        }
    }
}

#[test]
fn matched_paragraph_keeps_base_format_and_drops_incoming_numbering_and_insertions() {
    let mut original = Document::new();
    let base_id = revision(&mut original, RevisionKind::Format, EDITOR);
    original.body[0] = para_block(changed_paragraph(Some(base_id), "Keep"));
    let mut incoming = Document::new();
    let gone = revision(&mut incoming, RevisionKind::Delete, "Another author");
    let stage = revision(&mut incoming, RevisionKind::Insert, "Another author");
    let fmt = revision(&mut incoming, RevisionKind::Format, "Another author");
    let mut p = changed_paragraph(Some(fmt), "Discard Keep");
    p.format(0, 8, &|props| props.del = Some(gone)).unwrap();
    p.format(8, 12, &|props| props.ins = Some(stage)).unwrap();
    p.props.num_change = Some(Box::new(NumChange { edit: From::from((fmt, "1.".into())) }));
    incoming.body[0] = para_block(p);
    let (out, tally) = compare(&original, &incoming);
    assert_eq!(tally["changes"], 0, "{tally}");
    let leaf = out.doc.body[0].as_para().unwrap();
    assert_eq!(leaf.plain_text(), "Keep");
    assert_eq!(leaf.props.fmt_change.as_ref().unwrap().edit.revision, base_id);
    assert_eq!(leaf.mark.fmt_change.as_ref().unwrap().edit.revision, base_id);
    assert_eq!(leaf.props.num_change, None);
    assert!(leaf.runs.iter().all(|r| r.props.del.is_none() && r.props.ins.is_none()));
    assert_refs_in_range(&out.doc);
    let rejected = resolve(&out.doc, false);
    let leaf = rejected.body[0].as_para().unwrap();
    assert_eq!(leaf.props_of_char(0).bold, None);
    assert_eq!(leaf.props.align, None);
}

#[test]
fn matching_base_numbering_and_merge_changes_keep_their_author() {
    let source = |author: &str, neighbor: &str| {
        let mut d = formatted_book(None, neighbor, false);
        let rev = revision(&mut d, RevisionKind::Format, author);
        let Block::Grid(t) = Arc::make_mut(&mut d.body[0]) else { panic!("expected table") };
        let c = &mut t.rows[0].cells[0];
        c.props.merge_change = Some(CellMergeChange::new(rev, None, Some(MergeMark::Continue)));
        let Block::Text(p) = Arc::make_mut(&mut c.blocks[0]) else { panic!("expected paragraph") };
        p.props.num_change = Some(Box::new(NumChange { edit: From::from((rev, "5.".into())) }));
        d
    };
    let (out, _) = compare_native(&source(EDITOR, "First"), &source("Foreign author", "Second"), false);
    let cell = &out.doc.body[0].as_table().unwrap().rows[0].cells[0];
    let cell_rev = cell.props.merge_change.as_ref().unwrap().rev;
    let num = cell.blocks[0].as_para().unwrap().props.num_change.as_ref().unwrap();
    assert_eq!(num.edit.previous, "5.");
    assert_eq!(out.doc.revisions[cell_rev as usize].author, EDITOR);
    assert_eq!(out.doc.revisions[num.edit.revision as usize].author, EDITOR);
}

#[test]
fn section_format_comparison_preserves_the_base_old_margin() {
    let book = |previous, current, author| {
        let mut d = Document::from_text("Front\nContinuation");
        let rev = revision(&mut d, RevisionKind::Format, author);
        let mut section = d.last_section.clone();
        let mut old = section.clone();
        old.margin_left = previous;
        section.margin_left = current;
        section.fmt_change = PropChange::boxed(rev, old);
        body_para(&mut d).section = Some(Box::new(section));
        d
    };
    let base = book(72.0, 50.0, EDITOR);
    let incoming = book(36.0, 50.0, "Revised author");
    let (out, tally) = compare(&base, &incoming);
    assert_eq!(tally["changes"], 0);
    assert_refs_in_range(&out.doc);
    for (accept, expected) in [(true, 50.0), (false, 72.0)] {
        let final_doc = resolve(&out.doc, accept);
        let section = final_doc.body[0].as_para().unwrap().section.as_deref().unwrap();
        assert_eq!(section.margin_left, expected);
        assert!(section.fmt_change.is_none());
    }
}

#[test]
fn imported_blocks_and_text_box_content_keep_visible_styles_without_foreign_history() {
    let base = Document::from_text("Anchor.");
    let mut incoming = Document::from_text("Anchor.\nAdded area");
    let rev = revision(&mut incoming, RevisionKind::Format, "Related editor");
    incoming.body[1] = para_block(changed_paragraph(Some(rev), "Added area"));
    let id = incoming.add_part(PartKind::TextBox, vec![para_block(changed_paragraph(Some(rev), "Boxed area"))]);
    object(body_para(&mut incoming), box_anchor(id), None);
    let (out, _) = compare(&base, &incoming);
    let added = resolve(&out.doc, true);
    let restored = resolve(&out.doc, false);
    assert_eq!(restored.plain_text(BODY), "Anchor.");
    assert!(added.plain_text(BODY).contains("Added area"));
    assert_refs_in_range(&out.doc);
    let box_text = added.parts.values().find(|part| part.kind == PartKind::TextBox).unwrap().blocks[0].as_para().unwrap();
    assert_eq!(box_text.plain_text(), "Boxed area");
    assert_eq!(box_text.props_of_char(0).bold, Some(true));
    assert_eq!(box_text.props.align, Some(Align::Center));
    assert_eq!(box_text.props.fmt_change, None);
}

#[test]
fn overlapping_formatted_runs_preserve_exact_base_revision_coverage() {
    let make = |author, stale| {
        let mut document = Document::new();
        let del = revision(&mut document, RevisionKind::Delete, author);
        let fmt = revision(&mut document, RevisionKind::Format, author);
        let p = body_para(&mut document);
        for counter in 0..512 {
            if stale {
                add_text(p, "old ", &CharProps { del: Some(del), ..Default::default() });
            }
            let changed = counter % 2 == 0;
            add_text(
                p,
                if changed { "a" } else { "b" },
                &CharProps {
                    bold: Some(changed),
                    fmt_change: changed.then(|| PropChange::boxed(fmt, CharProps::default()).unwrap()),
                    ..Default::default()
                },
            );
        }
        document.body = vec![boxed(document.body), text_block("")];
        document
    };
    let base = make(EDITOR, false);
    let incoming = make("Foreign", true);
    let (out, status) = compare(&base, &incoming);
    assert_eq!(status["changes"], 0);
    assert_refs_in_range(&out.doc);
    let p = out.doc.para(BODY, &Path(vec![0, 0, 0, 0])).unwrap();
    assert_eq!(p.plain_text(), "ab".repeat(256));
    assert_eq!(p.runs.len(), 512);
    for (index, run) in p.runs.iter().enumerate() {
        assert_eq!(run.props.fmt_change.as_ref().map(|x| x.edit.revision), (index % 2 == 0).then_some(1));
    }
}

#[test]
fn replacement_does_not_override_a_pending_insertion_in_the_original() {
    let mut original = Document::from_text("Retain.\nRemove pending entry.\nEnd.");
    let id = revision(&mut original, RevisionKind::Insert, EDITOR);
    let entry = original.para_mut(BODY, &Path::top(1)).unwrap();
    entry.mark.ins = Some(id);
    entry.format(7, 15, &|props| props.ins = Some(id)).unwrap();
    let target = Document::from_text("Retain.\nEnd.");
    let (out, _) = compare(&original, &target);
    let entry = out.doc.body[1].as_para().unwrap();
    assert_eq!(entry.mark.ins, Some(id));
    assert!(entry.mark.del.is_some());
    assert!(entry.runs.iter().any(|run| run.props.ins == Some(id) && run.props.del.is_some()));
    let expected = resolve(&original, false).plain_text(BODY);
    endpoints(&out.doc, BODY, "Retain.\nEnd.", &expected);
}

#[test]
fn shifted_and_widened_cells_do_not_inherit_base_formatting_history() {
    let make_book = |spans: &[u32], offset, previous: bool| {
        let mut doc = Document::new();
        let id = previous.then(|| revision(&mut doc, RevisionKind::Format, EDITOR));
        let mut cells = Vec::new();
        for (index, span) in spans.iter().copied().enumerate() {
            let p = changed_paragraph(id, &format!("Shared {index}"));
            let mut cell = decorated_cell(id, vec![para_block(p)]);
            cell.props.span = span;
            cells.push(cell);
        }
        let mut row = Row { cells, ..Default::default() };
        row.props.grid_before = offset;
        let mut body_table = Table { grid: vec![120.0; spans.iter().sum::<u32>() as usize + offset as usize], rows: vec![row], ..Default::default() };
        body_table.props.fmt_change = format_change(id);
        doc.body = vec![Arc::new(Block::Grid(body_table)), text_block("")];
        doc
    };
    for (a, b, x, y) in [(&[1][..], &[2][..], 0, 0), (&[2, 1, 1][..], &[1, 1, 2][..], 0, 0), (&[1, 1][..], &[1, 1][..], 0, 1)] {
        let (out, report) = compare_native(&make_book(a, x, true), &make_book(b, y, false), false);
        assert_eq!(report["changes"], 0, "{report}");
        assert_refs_in_range(&out.doc);
        let rolled_back = resolve(&out.doc, false);
        for doc in [&out.doc, &rolled_back] {
            let table = doc.body[0].as_table().unwrap();
            for (i, item) in table.rows[0].cells.iter().enumerate() {
                assert_eq!(item.span(), usize::try_from(b[i]).unwrap());
                assert_eq!(item.props.shading, Some(SHADE));
                assert!(item.props.fmt_change.is_none());
                assert!(item.blocks[0].as_para().unwrap().props_of_char(0).fmt_change.is_none());
            }
        }
    }
}

#[test]
fn vertical_merge_matching_checks_the_full_chain_extent() {
    use skaf_docs_model::props::VMerge;

    let build = |limit: usize, prior: bool| {
        let mut doc = Document::new();
        let id = prior.then(|| revision(&mut doc, RevisionKind::Format, EDITOR));
        let rows = (0..80)
            .map(|row| {
                (0..2)
                    .map(|column| {
                        let marked = matches!(row, 0 | 28 | 51);
                        let leaf = if marked { changed_paragraph(id, &format!("Row {row}, {column}")) } else { Paragraph::new() };
                        let mut cell = if marked { decorated_cell(id, vec![para_block(leaf)]) } else { Cell::empty() };
                        cell.props.vmerge = match (column, row) {
                            (_, 0) | (0, 51) => VMerge::Restart,
                            (1, index) if index >= limit => VMerge::None,
                            _ => VMerge::Continue,
                        };
                        cell
                    })
                    .collect()
            })
            .collect();
        doc.body = vec![table(rows), text_block("")];
        doc
    };
    let (out, report) = compare_native(&build(79, true), &build(80, false), false);
    assert_eq!(report["changes"], 0);
    assert_refs_in_range(&out.doc);
    let table = out.doc.body[0].as_table().unwrap();
    for row in [0, 28, 51] {
        for column in 0..2 {
            let item = &table.rows[row].cells[column];
            let should_retain = column == 0;
            assert_eq!(item.props.fmt_change.is_some(), should_retain);
            assert_eq!(item.blocks[0].as_para().unwrap().props_of_char(0).fmt_change.is_some(), should_retain);
            assert_eq!(item.props.shading, Some(SHADE));
        }
    }
}
