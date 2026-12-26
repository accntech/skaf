use super::*;
use skaf_docs_model::{Block, CharProps, InlineObject, Paragraph, PartKind, Style, StyleKind, Table, para_block};

fn hidden() -> CharProps {
    CharProps { hidden: Some(true), ..Default::default() }
}
fn scrub(e: &mut Session) -> Value {
    let result = run(e, "file.inspect", json!({"remove":["hidden"]}));
    assert_eq!(result["residual"], json!([]));
    result
}
fn all(doc: &Document) -> String {
    let mut result = doc.plain_text(StoryRef::Body);
    for id in doc.parts.keys() {
        result.push_str(&doc.plain_text(StoryRef::part(*id)));
    }
    result
}

#[test]
fn inspection_follows_styles_in_every_story_and_redacts_on_disk() {
    let mut e = draft("Public");
    for command in ["review.newComment", "insert.textBox", "references.footnote", "references.endnote", "insert.header", "insert.footer"] {
        e.sel = crate::Selection::caret(Pos::body(0, 0));
        run(&mut e, command, json!({"text":"Marker"}));
    }
    for (id, kind) in [("MaskInline", StyleKind::Character), ("MaskBlock", StyleKind::Paragraph)] {
        Arc::make_mut(&mut e.doc.styles).upsert(Style { id: id.into(), name: id.into(), kind, chr: hidden(), ..Default::default() });
    }
    let fixture = |tag: &str| {
        let mut record = Paragraph::with_text(&format!("visible-{tag} "), CharProps::default());
        record.insert_text(record.len(), &format!("private-{tag}-run"), &hidden()).unwrap();
        record.insert_text(record.len(), " public ", &CharProps::default()).unwrap();
        let masked = CharProps { style: Some("MaskInline".into()), ..Default::default() };
        record.insert_text(record.len(), &format!("private-{tag}-style"), &masked).unwrap();
        let mut block = Paragraph::with_text(&format!("private-{tag}-block"), CharProps::default());
        block.props.style = Some("MaskBlock".into());
        let mut exception = Paragraph::with_text(&format!("override-{tag}"), CharProps { hidden: Some(false), ..Default::default() });
        exception.props.style = block.props.style.clone();
        [para_block(record), para_block(block), para_block(exception)]
    };
    let mut table = Table::new(1, 1, 160.);
    table.rows[0].cells[0].blocks = fixture("cell").into();
    e.doc.body.extend(fixture("body"));
    e.doc.body.push(Arc::new(Block::Grid(table)));
    e.doc.body.push(para_block(Paragraph::new()));
    let mut sources = vec![("body", "body"), ("cell", "body")];
    for part in e.doc.parts.values_mut() {
        let tag = match part.kind {
            PartKind::Header => "header",
            PartKind::Footer => "footer",
            PartKind::TextBox => "textBox",
            PartKind::Comment => "comment",
            PartKind::Footnote => "footnote",
            PartKind::Endnote => "endnote",
        };
        part.blocks.extend(fixture(tag));
        sources.push((tag, tag));
    }
    assert_eq!(sources.len(), 8);
    let before = e.doc.clone();
    let found = action(&mut e, "file.inspect");
    let matches = found["found"]["hidden"].as_array().unwrap();
    for &(tag, story) in &sources {
        for hidden_kind in ["style", "run", "block"] {
            let key = format!("private-{tag}-{hidden_kind}");
            assert!(matches.iter().any(|item| item["story"] == story && item["text"].as_str().unwrap().contains(&key)), "{key} {matches:?}");
        }
    }
    assert!(matches.iter().all(|v| !v["text"].as_str().unwrap().contains("visible-")));
    let mark = e.undo_depth();
    scrub(&mut e);
    assert_eq!(e.undo_depth(), mark + 1);
    for story in std::iter::once(StoryRef::Body).chain(e.doc.parts.keys().copied().map(StoryRef::part)) {
        let lost = if story == StoryRef::Body { 2 } else { 1 };
        assert_eq!(e.doc.para_paths(story).len() + lost, before.para_paths(story).len());
    }
    let after = all(&e.doc);
    for &(tag, _) in &sources {
        assert!(after.contains(&format!("visible-{tag}")) && after.contains(&format!("override-{tag}")));
    }
    assert!(!after.contains("private-"));
    action(&mut e, "edit.undo");
    assert_eq!(all(&e.doc), all(&before));
    action(&mut e, "edit.redo");
    assert_eq!(all(&e.doc), after);
    assert_eq!(action(&mut e, "file.inspect")["found"]["hiddenText"], false);
    let saved = all(&roundtrip(&e.doc));
    assert!(!saved.contains("private-"));
    for tag in ["cell", "comment", "endnote", "header"] {
        assert!(saved.contains(&format!("override-{tag}")));
    }
}

#[test]
fn explicit_visibility_overrides_document_default_and_controls_remain_balanced() {
    let mut e = s();
    Arc::make_mut(&mut e.doc.styles).default_chr.hidden = Some(true);
    let show = CharProps { hidden: Some(false), ..Default::default() };
    let mut p = Paragraph::with_text("First ", show.clone());
    p.insert_object(p.len(), InlineObject::ControlStart { control: Box::default() }, &show).unwrap();
    p.insert_text(p.len(), "Second", &show).unwrap();
    p.insert_text(p.len(), "omit", &hidden()).unwrap();
    p.insert_object(p.len(), InlineObject::ControlEnd, &hidden()).unwrap();
    p.insert_text(p.len(), "omit", &hidden()).unwrap();
    p.insert_text(p.len(), " Third", &show).unwrap();
    e.doc.body = vec![para_block(Paragraph::with_text("Inherited", CharProps::default())), para_block(p)];
    scrub(&mut e);
    assert!(!e.doc.has_unbalanced_controls());
    assert_eq!(e.doc.body.len(), 1);
    let visible = e.doc.body[0].as_para().unwrap();
    assert_eq!(visible.text.replace('\u{fffc}', ""), "First Second Third");
    assert!(matches!(visible.objects.as_slice(), [InlineObject::ControlStart { .. }, InlineObject::ControlEnd]));
}

#[test]
fn hidden_note_reference_removes_its_part_and_reports_note_contents() {
    let mut e = draft("Keep");
    let result = run(&mut e, "references.footnote", json!({"text":"Detached"}));
    let key = result["id"].as_u64().unwrap() as u32;
    let p = e.doc.para_mut(StoryRef::Body, &skaf_docs_model::Path::top(0)).unwrap();
    let index = p.text.find('\u{fffc}').unwrap();
    p.format(index, index + 3, &|c| c.hidden = Some(true)).unwrap();
    let redacted = scrub(&mut e);
    assert!(!e.doc.parts.contains_key(&key));
    assert!(redacted["removedNotes"].as_array().unwrap().iter().any(|i| i["kind"] == "footnote" && i["text"].as_str().unwrap().contains("Detached")));
    let saved = roundtrip(&e.doc);
    assert_eq!(saved.plain_text(StoryRef::Body), "Keep");
    assert!(!saved.parts.values().any(|part| part.kind == PartKind::Footnote));
}

#[test]
fn hidden_header_style_is_explicitly_reported_as_residual() {
    use skaf_docs_model::styles::TableStyleParts;
    let mut e = s();
    let style = Style {
        id: "HeaderMask".into(),
        name: "Mask".into(),
        kind: StyleKind::Table,
        table: Some(TableStyleParts { header_chr: hidden(), ..Default::default() }),
        ..Default::default()
    };
    Arc::make_mut(&mut e.doc.styles).upsert(style);
    let mut grid = Table::new(2, 2, 240.);
    grid.props.style = Some("HeaderMask".into());
    e.doc.body.insert(0, Arc::new(Block::Grid(grid)));
    let report = action(&mut e, "file.inspect");
    assert!(
        report["found"]["unsupported"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["object"] == "table" && i["style"] == "HeaderMask" && i["story"] == "body")
    );
    let result = run(&mut e, "file.inspect", json!({"remove":["hidden"]}));
    assert!(result["residual"].as_array().unwrap().iter().any(|i| i["object"] == "table"));
}

#[test]
fn removal_retains_the_structural_separator_between_tables() {
    let mut e = s();
    let mut between = Paragraph::with_text("sensitive", hidden());
    between.mark.hidden = Some(true);
    let grid = || Arc::new(Block::Grid(Table::new(1, 1, 100.)));
    e.doc.body = vec![grid(), para_block(between), grid(), para_block(Paragraph::new())];
    scrub(&mut e);
    let mark = e.doc.body[1].as_para().unwrap();
    assert!(mark.is_empty() && mark.mark.hidden == Some(true));
    assert_eq!(e.doc.body.len(), 4);
    assert_eq!(action(&mut e, "file.inspect")["found"]["hiddenText"], false);
    assert_eq!(roundtrip(&e.doc).body.iter().filter(|b| b.as_table().is_some()).count(), 2);
}

#[test]
#[cfg_attr(coverage, ignore = "instrumentation changes the time budget")]
fn report_limit_does_not_limit_removal() {
    let mut e = s();
    e.doc.body = (0..2000)
        .map(|i| {
            let mut line = Paragraph::with_text(&format!("Item {i} "), CharProps::default());
            line.insert_text(line.len(), "classified", &hidden()).unwrap();
            line.insert_text(line.len(), "tail", &CharProps::default()).unwrap();
            para_block(line)
        })
        .collect();
    let start = std::time::Instant::now();
    let before = action(&mut e, "file.inspect");
    let report = &before["found"];
    assert_eq!(report["hiddenCount"], 2000);
    assert_eq!(report["hidden"].as_array().unwrap().len(), 1000);
    assert_eq!(report["truncated"], true);
    scrub(&mut e);
    assert!(text(&e).ends_with("Item 1999 tail") && !text(&e).contains("classified"));
    assert!(start.elapsed().as_secs() < 20);
}
