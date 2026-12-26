use super::*;
use skaf_docs_model::para::NoteKind;
use skaf_docs_model::props::LineSpacing;
use skaf_docs_model::section::{NotePos, NoteProps, NoteRestart, SectionProps, SectionStart};
use skaf_docs_model::{CharProps, PartKind};

fn para(doc: &mut Document, block: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(block)).unwrap()
}

fn add_total_fields(paragraph: &mut Paragraph, names: &[&str]) {
    for &instr in names {
        paragraph.push_object(
            InlineObject::Field { instr: instr.into(), result: "173".into(), locked: false, dirty: false, code: false, form: String::new() },
            &Default::default(),
        );
    }
}

fn totals_footer(doc: &mut Document, names: &[&str]) -> u32 {
    let mut paragraph = Paragraph::new();
    add_total_fields(&mut paragraph, names);
    let id = doc.add_part(PartKind::Footer, vec![skaf_docs_model::para_block(paragraph)]);
    doc.last_section.footers.default = Some(id);
    id
}

fn rendered(items: &[Placed]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { para, .. } => Some(para.shown.iter().map(|(_, text, _)| text.as_str())),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn section_fields_count_shared_pages_in_body_and_footer_from_the_rendered_section() {
    for include_body in [false, true] {
        let mut doc = Document::from_text("Opening\nShared section\nFollowing page\nNew section");
        let id = totals_footer(&mut doc, &["PAGE", "SECTIONPAGES"]);
        let mut first = doc.last_section.clone();
        let mut second = first.clone();
        first.start = SectionStart::NextPage;
        second.start = SectionStart::Continuous;
        para(&mut doc, 0).section = Some(Box::new(first));
        para(&mut doc, 2).section = Some(Box::new(second));
        doc.last_section.start = SectionStart::NextPage;
        doc.last_section.footers.default = Some(id);
        for i in 0..4 {
            let p = para(&mut doc, i);
            p.props.line_spacing = Some(LineSpacing::fixed(12.0));
            p.props.space_before = Some(0.0);
            p.props.space_after = Some(0.0);
            p.props.page_break_before = Some(i == 2);
            if include_body {
                add_total_fields(p, &["PAGE", "SECTIONPAGES"]);
            }
        }
        let layout = lay(&doc);
        assert_eq!(layout.pages.len(), 3);
        let trailer = [["1", "1"], ["2", "2"], ["3", "1"]];
        let body = [&["1", "1", "1", "2"][..], &["2", "2"][..], &["3", "1"][..]];
        for (i, page) in layout.pages.iter().enumerate() {
            assert_eq!(page.section, i);
            assert_eq!(rendered(&page.footer), trailer[i]);
            assert_eq!(rendered(&page.items), if include_body { body[i] } else { &[] });
        }
    }
}

#[test]
fn total_fields_ignore_cached_results_across_single_and_multi_page_documents() {
    for entries in [1, 4] {
        let mut doc = Document::from_text(&["Content"].repeat(entries).join("\n"));
        totals_footer(&mut doc, &["NUMPAGES"]);
        for i in 0..entries {
            let p = para(&mut doc, i);
            p.props.page_break_before = Some(i > 0);
            add_total_fields(p, &["NUMPAGES", "SECTIONPAGES"]);
        }
        let result = lay(&doc);
        assert_eq!(result.pages.len(), entries);
        let count = entries.to_string();
        for page in result.pages {
            assert_eq!(rendered(&page.footer), [count.as_str()]);
            assert_eq!(rendered(&page.items), [count.as_str(); 2]);
        }
    }
}

#[test]
fn footer_totals_are_filled_after_pagination_without_an_extra_body_pass() {
    let mut doc = Document::from_text("One\nTwo\nThree");
    totals_footer(&mut doc, &["NUMPAGES"]);
    for i in 1..3 {
        para(&mut doc, i).props.page_break_before = Some(true);
    }
    let compute = |doc: &Document| {
        layout_pass(
            doc,
            &mut LayoutCache::new(),
            &LayoutOptions::default(),
            (&HashMap::new(), None, &Default::default()),
            &Totals::first_guess(doc.sections().len()),
            true,
            (&EarlyFloats::new(), true),
        )
    };
    let Pass::Break(bound) = compute(&doc) else { panic!("footer total should not require another body pass") };
    assert_eq!(bound.pages.len(), 3);
    assert!(bound.pages.iter().all(|p| rendered(&p.footer) == ["3"]));
    add_total_fields(para(&mut doc, 0), &["NUMPAGES"]);
    let Pass::Continue(Retry::PageCounts(total)) = compute(&doc) else { panic!("body count requires repagination") };
    assert_eq!(total.pages, 3);
}

fn footnote_mark(layout: &DocLayout, id: u32) -> Vec<u32> {
    for page in &layout.pages {
        for item in &page.items {
            if let Placed::Lines { story: StoryRef::Body, para, .. } = item
                && let Some((index, _)) = para.notes.iter().find(|(_, note)| *note == id)
            {
                let cluster = &para.clusters[*index];
                return para.glyphs[cluster.g0 as usize..cluster.g1 as usize].iter().map(|g| g.gid).collect();
            }
        }
    }
    panic!("note marker is not present");
}

#[test]
fn note_reference_numbering_can_restart_at_a_page_or_a_section() {
    let mut doc = Document::from_text(&"Regular entry.\n".repeat(120));
    let refs = [2, 4, 110].map(|block| footnote(&mut doc, &Pos::body(block, 4), "A note describing the entry."));
    let layout = lay(&doc);
    let page_for = |part| layout.caret(&doc.start_of(StoryRef::part(part))).unwrap().page;
    assert!(page_for(refs[2]) > page_for(refs[0]));
    assert_ne!(footnote_mark(&layout, refs[0]), footnote_mark(&layout, refs[2]));
    doc.settings.footnote_pr.num_restart = Some(NoteRestart::EachPage);
    let layout = lay(&doc);
    let [a, b, c] = refs.map(|id| footnote_mark(&layout, id));
    assert_eq!(a, c);
    assert_ne!(a, b);
    doc.settings.footnote_pr = NoteProps::default();
    para(&mut doc, 49).section = Some(Box::default());
    doc.last_section.footnote_pr.num_restart = Some(NoteRestart::EachSect);
    doc.last_section.footnote_pr.num_start = Some(5);
    let numbers = note_info(&doc, HideDeleted::default(), &Default::default());
    assert_eq!(refs.map(|id| numbers[&id].label.0), [1, 2, 5]);
}

#[test]
fn note_placement_respects_section_ends_beneath_text_and_table_cell_references() {
    let mut doc = Document::from_text("First\nClosing\nThird\nFourth");
    let note_text = skaf_docs_model::para_block(Paragraph::with_text("Endnote text", CharProps::default()));
    let endnote = doc.add_part(PartKind::Endnote, vec![note_text]);
    doc.insert_object(&Pos::body(0, 5), InlineObject::NoteRef { id: endnote, kind: NoteKind::Endnote, custom: String::new() }, &Default::default())
        .unwrap();
    para(&mut doc, 1).section = Some(Box::new(SectionProps::default()));
    for pos in [None, Some(NotePos::SectEnd)] {
        doc.settings.endnote_pr.pos = pos;
        let layout = lay(&doc);
        let note_page = layout.caret(&doc.start_of(StoryRef::part(endnote))).unwrap().page;
        let next_page = layout.caret(&Pos::body(2, 0)).unwrap().page;
        assert_eq!((note_page, next_page), (usize::from(pos.is_none()), 1));
    }
    let part = footnote(&mut doc, &Pos::body(0, 2), "Footnote text");
    let at = doc.start_of(StoryRef::part(part));
    let baseline = lay(&doc).caret(&at).unwrap().top;
    doc.settings.footnote_pr.pos = Some(NotePos::BeneathText);
    let layout = lay(&doc);
    let raised = layout.caret(&at).unwrap().top;
    let body = layout.caret(&Pos::body(1, 0)).unwrap();
    assert!(raised > body.top + body.height && raised < baseline - 100.0);

    let mut doc = Document::from_text("After grid");
    let mut table = Table::new(1, 1, 292.0);
    let phrase = "Cell reference";
    table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text(phrase, Default::default()))];
    doc.body.insert(0, Arc::new(Block::Grid(table)));
    let note = footnote(&mut doc, &Pos::new(StoryRef::Body, Path(vec![0, 0, 0, 0]), phrase.len()), "Table cell note");
    let layout = lay(&doc);
    let placed = layout.caret(&doc.start_of(StoryRef::part(note))).unwrap();
    assert_eq!(layout.pages.len(), 1);
    assert_eq!(placed.page, 0);
    assert!(placed.top > layout.caret(&Pos::body(1, 0)).unwrap().top + 100.0);
}
