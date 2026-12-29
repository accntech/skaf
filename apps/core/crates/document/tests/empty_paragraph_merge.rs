use document::{
    Block, Document, InlineObject, Paragraph, PartKind, Path, Pos, Revision, RevisionKind, StoryRef, Table,
    control::ContentControl,
    para_block,
    props::{Align, CharProps},
};
use std::sync::Arc;

fn writable(doc: &mut Document, index: usize) -> document::Result<&mut Paragraph> {
    doc.para_mut(StoryRef::Body, &Path::top(index))
}

fn paragraph(doc: &Document, at: usize) -> Result<&Paragraph, String> {
    doc.para_at(&Pos::body(at, 0)).ok_or_else(|| format!("missing body paragraph at index {at}"))
}

fn sample(heading: &str, following_style: Option<&str>) -> document::Result<Document> {
    let mut doc = Document::new();
    let mut first = Paragraph::with_text(heading, CharProps::default()).styled("Heading1");
    first.props.outline_level = Some(0);
    first.mark.bold = Some(true);
    first.mark.size = Some(40.0);

    let mut body = Paragraph::with_text("Body paragraph.", CharProps::default());
    body.props.style = following_style.map(str::to_owned);
    body.props.align = Some(Align::Right);
    body.props.indent_left = Some(18.0);
    body.props.space_after = Some(7.0);
    body.props.keep_next = Some(false);
    body.mark.bold = Some(false);
    body.mark.size = Some(11.0);
    body.mark.lang = Some("en-GB".into());
    body.format(0, 4, &|props| props.italic = Some(true))?;
    doc.body = [first, body].into_iter().map(para_block).collect();
    Ok(doc)
}

fn compare_format(after: &Paragraph, expected: &Paragraph) -> serde_json::Result<()> {
    assert_eq!((&after.props, &after.mark), (&expected.props, &expected.mark));
    assert_eq!(serde_json::to_value(&after.runs)?, serde_json::to_value(&expected.runs)?);
    Ok(())
}

#[test]
fn the_empty_leading_paragraph_does_not_choose_the_joined_style() -> Result<(), Box<dyn std::error::Error>> {
    let beginning = Pos::body(0, 0);
    let next = Pos::body(1, 0);
    for before in ["Heading1", "Heading3", "Normal"] {
        for after in [None, Some("Normal"), Some("Heading2")] {
            let mut doc = sample("", after)?;
            writable(&mut doc, 0)?.props.style = Some(before.into());
            let survivor = paragraph(&doc, 1)?.clone();
            let caret = doc.delete_range(&beginning, &next)?;
            let merged = paragraph(&doc, 0)?;
            assert_eq!((caret, merged.text.as_str()), (beginning.clone(), survivor.text.as_str()));
            compare_format(merged, &survivor)?;
        }
    }
    Ok(())
}

#[test]
fn a_three_paragraph_deletion_uses_the_surviving_tail_in_either_direction() -> Result<(), Box<dyn std::error::Error>> {
    let start = Pos::body(0, 0);
    let end = Pos::body(2, 5);
    for (first, last) in [(&start, &end), (&end, &start)] {
        let mut doc = sample("", None)?;
        let middle = Paragraph::with_text("Discarded text", CharProps::default()).styled("Heading2");
        doc.body.insert(1, para_block(middle));
        let mut survivor = paragraph(&doc, 2)?.clone();
        survivor.delete(0, 5)?;
        doc.delete_range(first, last)?;
        let merged = paragraph(&doc, 0)?;
        assert_eq!((doc.body.len(), merged.text.as_str()), (1, "paragraph."));
        compare_format(merged, &survivor)?;
    }
    Ok(())
}

#[test]
fn a_join_moves_the_opening_control_without_overwriting_surviving_revision_marks() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = sample("", Some("Normal"))?;
    doc.body.insert(1, para_block(Paragraph::with_text("Removed", CharProps::default())));
    doc.body.push(para_block(Paragraph::with_text("After", CharProps::default())));
    for kind in [RevisionKind::Insert, RevisionKind::Delete] {
        doc.revisions.push(Revision { kind, ..Revision::default() });
    }
    let tail = writable(&mut doc, 2)?;
    (tail.mark.ins, tail.mark.del) = (Some(0), Some(1));
    let expected = tail.clone();
    let marker_props = CharProps { bold: Some(true), ins: Some(0), ..CharProps::default() };
    let start = Pos::body(0, 0);
    let old_start = Pos::body(1, 0);
    let old_end = Pos::body(3, 5);
    let open = InlineObject::ControlStart { control: Box::new(ContentControl::default()) };
    doc.insert_object(&old_start, open, &marker_props)?;
    doc.insert_object(&old_end, InlineObject::ControlEnd, &CharProps::default())?;
    assert_eq!(doc.control_ranges(StoryRef::Body).len(), 1);
    doc.delete_range(&start, &Pos::body(2, 0))?;
    let joined = paragraph(&doc, 0)?;
    assert_eq!((&joined.props, &joined.mark), (&expected.props, &expected.mark));
    assert_eq!(joined.props_of_char(0), &marker_props);
    assert!(matches!(joined.objects.as_slice(), [InlineObject::ControlStart { .. }]));
    assert_eq!(joined.text, ["\u{fffc}", &expected.text].concat());
    let restored = doc.control_ranges(StoryRef::Body);
    assert_eq!(restored.len(), 1);
    assert_eq!((&restored[0].start, &restored[0].end), (&start, &Pos::body(1, 5)));
    assert!(!doc.has_unbalanced_controls());
    Ok(())
}

#[test]
fn preserving_the_following_format_applies_to_cells_and_headers() -> Result<(), Box<dyn std::error::Error>> {
    for part_kind in [None, Some(PartKind::Header)] {
        let mut doc = sample("", Some("Normal"))?;
        let format = paragraph(&doc, 1)?.clone();
        let (story, first, second) = if let Some(kind) = part_kind {
            let header = doc.add_part(kind, doc.body.clone());
            (StoryRef::part(header), Path::top(0), Path::top(1))
        } else {
            let mut grid = Table::new(1, 1, 300.);
            grid.rows[0].cells[0].blocks = std::mem::take(&mut doc.body);
            doc.body.extend([Arc::new(Block::Grid(grid)), para_block(Paragraph::new())]);
            (StoryRef::Body, Path(vec![0, 0, 0, 0]), Path(vec![0, 0, 0, 1]))
        };
        let address = |path| Pos::new(story, path, 0);
        let first = address(first);
        doc.delete_range(&first, &address(second))?;
        compare_format(doc.para_at(&first).ok_or("missing joined paragraph")?, &format)?;
    }
    Ok(())
}

#[test]
fn removing_an_empty_section_inherits_its_header_without_replacing_tail_page_settings() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = sample("", None)?;
    let format = paragraph(&doc, 1)?.clone();
    let title = Paragraph::with_text("Header", CharProps::default());
    let header = doc.add_part(PartKind::Header, vec![para_block(title)]);
    let mut section = doc.last_section.clone();
    section.headers.default = Some(header);
    writable(&mut doc, 0)?.section = Some(Box::new(section));
    doc.last_section.margin_left = 96.;
    doc.delete_range(&Pos::body(0, 0), &Pos::body(1, 0))?;
    let following = paragraph(&doc, 0)?;
    compare_format(following, &format)?;
    assert!(following.section.is_none());
    assert_eq!((doc.last_section.headers.default, doc.last_section.margin_left), (Some(header), 96.));
    Ok(())
}

#[test]
fn a_nonempty_leading_paragraph_supplies_its_style_even_if_all_its_text_is_deleted() -> Result<(), Box<dyn std::error::Error>> {
    for start in [0, "Heading".len()] {
        let mut doc = sample("Heading", None)?;
        let props = paragraph(&doc, 0)?.props.clone();
        doc.delete_range(&Pos::body(0, start), &Pos::body(1, 0))?;
        assert_eq!(paragraph(&doc, 0)?.props, props);
    }
    Ok(())
}

#[test]
fn deleting_only_a_soft_break_leaves_paragraph_count_and_style_intact() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = sample("", None)?;
    let first = writable(&mut doc, 0)?;
    first.insert_text(0, "\nHeading", &CharProps::default())?;
    let props = first.props.clone();
    doc.delete_range(&Pos::body(0, 0), &Pos::body(0, 1))?;
    assert_eq!(doc.body.len(), 2);
    assert_eq!(paragraph(&doc, 0)?.props, props);
    Ok(())
}
