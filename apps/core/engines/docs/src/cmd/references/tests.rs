//! Reference command contracts. Check the model, page layout and serialized fields independently.
use super::*;
use document::{
    Document,
    para::OBJ,
    props::{LineSpacing, NumRef},
};
use std::sync::Arc;

fn edit(text: &str) -> Session {
    Session::new(Document::from_text(text))
}
fn send(app: &mut Session, key: &str, args: Value) {
    app.run(key, &args).unwrap_or_else(|e| panic!("{key} {args:?}: {e:?}"));
}
fn simple(app: &mut Session, key: &str) {
    send(app, key, json!({}))
}
fn select(app: &mut Session, needle: &str) {
    send(app, "select.text", json!({"text":needle}));
}
fn style(app: &mut Session, text: &str, name: &str) {
    select(app, text);
    send(app, "styles.apply", json!({"style":name}));
}
fn mark(app: &mut Session, text: &str, name: &str) {
    select(app, text);
    send(app, "insert.bookmark", json!({"name":name}));
}
fn field(app: &mut Session, code: &str, old: &str) {
    send(app, "insert.field", json!({"instr":code,"result":old}));
}
fn at(doc: &Document, i: usize) -> &Paragraph {
    doc.body[i].as_para().unwrap()
}
fn modify(doc: &mut Document, i: usize) -> &mut Paragraph {
    let p = doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap();
    p.touch();
    p
}
fn contents(doc: &Document, story: StoryRef) -> Vec<(String, String)> {
    doc.para_paths(story)
        .into_iter()
        .flat_map(|path| doc.para(story, &path).unwrap().objects.iter())
        .filter_map(|o| if let InlineObject::Field { instr, result, .. } = o { Some((instr.clone(), result.clone())) } else { None })
        .collect()
}
fn results(doc: &Document, story: StoryRef) -> Vec<String> {
    contents(doc, story).into_iter().map(|pair| pair.1).collect()
}
fn object(code: &str, cached: &str, locked: bool) -> InlineObject {
    InlineObject::Field { code: false, form: Default::default(), dirty: false, instr: code.into(), locked, result: cached.into() }
}

#[test]
fn clicked_field_commands_change_only_the_targeted_field() {
    let mut app = edit("Caption");
    mark(&mut app, "Caption", "label");
    let para = modify(&mut app.doc, 0);
    let first = Pos::body(0, para.len());
    append(para, object("REF label", "first old", false));
    let second = Pos::body(0, para.len());
    append(para, object("REF label", "second old", false));
    app.sel = Selection::caret(first.clone());
    let selection = app.sel.clone();

    send(&mut app, "fields.toggleCode", json!({"at":second}));
    assert!(!crate::cmd::fields::inline_at(&app, &first).unwrap().code_visible());
    assert!(crate::cmd::fields::inline_at(&app, &second).unwrap().code_visible());
    send(&mut app, "references.updateFields", json!({"at":second}));
    assert_eq!(results(&app.doc, StoryRef::Body), ["first old", "Caption"]);
    assert!(!crate::cmd::fields::inline_at(&app, &second).unwrap().code_visible());
    assert_eq!(app.sel, selection);
}
fn append(p: &mut Paragraph, obj: InlineObject) {
    p.insert_object(p.len(), obj, &CharProps::default()).unwrap();
}
fn header(doc: &mut Document, codes: &[&str]) -> StoryRef {
    let mut line = Paragraph::new();
    for &code in codes {
        append(&mut line, object(code, "cached", false));
    }
    StoryRef::part(doc.add_part(PartKind::Header, vec![Arc::new(Block::Text(line))]))
}
fn in_header(app: &mut Session, codes: &[&str]) -> Vec<String> {
    let part = header(&mut app.doc, codes);
    app.sel = Selection::caret(app.doc.start_of(part));
    simple(app, "references.updateFields");
    results(&app.doc, part)
}
fn reopen(doc: &Document) -> Document {
    let bytes = docx::write(doc).unwrap();
    docx::read(&bytes).unwrap()
}
fn picture(app: &mut Session, width: f64) {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([80, 90, 10, 255]));
    let data = units::picture::encode_format(&img.into(), image::ImageFormat::Png).unwrap();
    send(app, "insert.picture", json!({"width":width,"data":crate::cmd::insert::base64_encode(&data)}));
    let (mut end, _) = crate::cmd::objects::selected(app).unwrap();
    let start = end.clone();
    end.off += OBJ.len_utf8();
    app.sel = Selection::new(start, end);
    assert!(crate::cmd::objects::object_selection(app).is_some());
}
fn caption(app: &mut Session, side: &str) {
    let args = json!({"label":"Figure","position":side,"text":"Bridges"});
    assert_eq!(caption_preview(app, &args).unwrap(), "Figure 1");
    send(app, "references.caption", args);
}
#[test]
fn picture_placement_roundtrip_and_undo() {
    for side in ["above", "below"] {
        let mut app = edit("Next line");
        picture(&mut app, 28.);
        let before = app.doc.clone();
        let history = app.undo_depth();
        caption(&mut app, side);
        assert_eq!(app.undo_depth(), history + 1);
        let after = reopen(&app.doc);
        for doc in [&app.doc, &after] {
            let i = usize::from(side == "below");
            assert_eq!(doc.body.len(), 2 + i);
            assert_eq!(at(doc, i).plain_text(), "Figure 1: Bridges");
            assert_eq!(at(doc, i).props.style.as_deref(), Some("Caption"));
            assert_eq!(at(doc, 0).props.keep_next, Some(true));
            assert_eq!(at(doc, 1 - i).objects.len(), 1);
            if i != 0 {
                assert_eq!(at(doc, 0).text, OBJ.to_string());
                assert_eq!(at(doc, 2).plain_text(), "Next line");
            }
        }
        if side == "above" {
            assert_eq!(at(&before, 0), at(&app.doc, 1));
        }
        simple(&mut app, "edit.undo");
        assert_eq!(app.doc, before);
    }
}
#[test]
fn figure_in_cell_adds_a_local_caption() {
    let mut app = edit("");
    send(&mut app, "insert.table", json!({"cols":2,"rows":2}));
    picture(&mut app, 12.);
    let (path, row, col) = app.sel.drag.start.path.cell().unwrap();
    assert_eq!(app.sel.drag.start.path.depth(), 1);
    caption(&mut app, "below");
    let blocks = &app.doc.table(StoryRef::Body, &path).unwrap().rows[row].cells[col].blocks;
    assert_eq!(blocks.len(), 2);
    let p = blocks[0].as_para().unwrap();
    assert_eq!((p.text.clone(), p.objects.len()), (OBJ.to_string(), 1));
    assert_eq!(blocks[1].as_para().unwrap().plain_text(), "Figure 1: Bridges");
}
fn page(app: &mut Session, n: usize) -> usize {
    app.layout()
        .pages
        .iter()
        .position(|pg| pg.items.iter().any(|item| matches!(item,layout::Placed::Lines{story:StoryRef::Body,path,..} if *path==Path::top(n))))
        .unwrap()
}
#[test]
fn inline_figure_moves_if_only_one_line_will_fit() {
    let mut app = edit(&format!("{}Description", "Introduction\n".repeat(20)));
    let fonts = Arc::make_mut(&mut app.doc.styles);
    fonts.default_chr.font = Some("Source Sans 3".into());
    fonts.default_chr.size = Some(12.);
    let available = 38.;
    let gap = (app.doc.last_section.text_height() - available) / 20. - 14.;
    for i in 0..=20 {
        let fmt = &mut modify(&mut app.doc, i).props;
        fmt.space_before = Some(0.);
        fmt.space_after = Some(if i < 20 { gap } else { 8. });
        fmt.line_spacing = (i < 20).then_some(LineSpacing::fixed(14.));
    }
    app.touch();
    app.sel = Selection::caret(Pos::body(20, 0));
    picture(&mut app, 30.);
    caption(&mut app, "below");
    let pair = [page(&mut app, 20), page(&mut app, 21)];
    let mut independent = app.doc.clone();
    modify(&mut independent, 20).props.keep_next = Some(false);
    let mut probe = Session::new(independent);
    let split = [page(&mut probe, 20), page(&mut probe, 21)];
    let layout = probe.layout();
    let measure = |i| {
        layout
            .pages
            .iter()
            .flat_map(|pg| &pg.items)
            .find_map(|placed| {
                if let layout::Placed::Lines { story: StoryRef::Body, para, path, y, .. } = placed
                    && *path == Path::top(i)
                {
                    Some((*y, para.height, para.rp.space_after))
                } else {
                    None
                }
            })
            .unwrap()
    };
    let (y, h, a) = measure(19);
    let (_, image, _) = measure(20);
    let (_, text, _) = measure(21);
    assert_eq!((pair, split), ([1, 1], [0, 1]), "actual room {}, image {image}, text {text}", layout.pages[0].body.bottom() - y - h - a);
    assert!((layout.pages[0].body.bottom() - y - h - a - available).abs() < 0.02);
    assert!(image >= 29.9 && image.max(text) + 4. <= available && image + text >= available + 4.);
}

#[test]
fn manual_and_style_breaks_stay_on_the_image() {
    for via_style in [true, false] {
        let mut app = edit("A\nB\nC");
        app.sel = Selection::caret(Pos::body(1, 0));
        picture(&mut app, 30.);
        if via_style {
            let mut rule = document::Style { id: "Top".into(), name: "Top".into(), based_on: Some("Normal".into()), ..Default::default() };
            rule.para.page_break_before = Some(true);
            Arc::make_mut(&mut app.doc.styles).styles.push(rule);
            modify(&mut app.doc, 1).props.style = Some("Top".into());
        } else {
            modify(&mut app.doc, 1).props.page_break_before = Some(true);
        }
        modify(&mut app.doc, 2).props.page_break_before = Some(true);
        caption(&mut app, "below");
        assert_eq!(std::array::from_fn(|i| page(&mut app, i)), [0, 1, 1, 1, 2]);
    }
}
#[test]
fn continuation_and_caption_do_not_count_as_new_list_items() {
    let mut app = edit("Frame\nEnd");
    let num = Arc::make_mut(&mut app.doc.numbering).add_list(document::ListKind::Numbered);
    for i in 0..2 {
        modify(&mut app.doc, i).props.numbering = Some(NumRef::new(num, 0));
    }
    picture(&mut app, 30.);
    caption(&mut app, "below");
    let index = numbers::para_numbers(&app.doc);
    assert_eq!(index.len(), 2);
    for (i, value) in [(0, "1"), (3, "2")] {
        assert_eq!(numbers::ref_number(&index, &Path::top(i), None, 'n').unwrap(), value);
    }
}
#[test]
fn captions_restart_and_preview_uses_the_same_sequence() {
    let mut app = edit("Land\nGrass\nLava\nSea\nCoral");
    for key in ["Land", "Sea"] {
        style(&mut app, key, "Heading 1");
    }
    for key in ["Coral", "Lava", "Grass"] {
        select(&mut app, key);
        send(
            &mut app,
            "references.caption",
            json!({"label":"Field Shot","format":"upperLetter","chapter":1,"separator":".","position":"above","text":key}),
        );
    }
    assert!(contents(&app.doc, StoryRef::Body).contains(&(r"SEQ Field_Shot \* ALPHABETIC \s 1".into(), "A".into())));
    for (n, want) in [(1, "1.A: Grass"), (3, "1.B: Lava"), (6, "2.A: Coral")] {
        assert_eq!(at(&app.doc, n).plain_text(), format!("Field Shot {want}"));
        assert_eq!(at(&app.doc, n + 1).plain_text(), want.split_once(": ").unwrap().1);
    }
    simple(&mut app, "caret.docEnd");
    send(&mut app, "references.caption", json!({"label":"Table","format":"ROMAN","excludeLabel":true}));
    assert_eq!(at(&app.doc, app.doc.body.len() - 1).plain_text(), "I");
}

#[test]
fn toc_validation_and_entry_styles() {
    let mut app = edit("North\nCove\nPier\nSouth");
    for (key, kind) in [("North", "Heading 1"), ("Cove", "Heading 2"), ("Pier", "Heading 3"), ("South", "Quote")] {
        style(&mut app, key, kind);
    }
    simple(&mut app, "caret.docStart");
    let before = app.doc.clone();
    let limit = toc::MAX_TOC_TITLE;
    assert!(matches!(app.run("references.toc", &json!({"title":"q".repeat(limit+1)})), Err(CmdError::Params(_))));
    assert_eq!(before, app.doc);
    send(&mut edit(""), "references.toc", json!({"title":"a".repeat(limit)}));
    send(&mut app, "references.toc", json!({"levels":2,"styleLevels":{"Quote":2},"rightAlign":false,"hyperlinks":false}));
    assert_eq!(contents(&app.doc, StoryRef::Body)[0].0, r#"TOC \o "1-2" \z \u \p " " \t "Quote,2""#);
    for (k, (style, key)) in [("TOC1", "North 1"), ("TOC2", "Cove 1"), ("TOC2", "South 1")].into_iter().enumerate() {
        let p = at(&app.doc, k + 1);
        assert_eq!((p.props.style.as_deref(), p.plain_text()), (Some(style), key.into()));
    }
    assert!(app.doc.bookmarks().is_empty());
    send(&mut app, "references.toc", json!({"levels":3,"pageNumbers":false}));
    assert_eq!(app.doc.plain_text(StoryRef::Body).matches("Contents").count(), 1);
    let entry = at(&app.doc, 3);
    assert_eq!(entry.plain_text(), "Pier");
    assert_eq!(entry.props.style.as_deref(), Some("TOC3"));
    let label = entry.runs.iter().find_map(|run| run.props.link.as_ref()).unwrap();
    assert!(app.doc.bookmarks().iter().any(|(id, _)| *label == format!("#{id}")));
}
#[test]
fn toc_remembers_only_the_entry_tabs() {
    let mut app = edit("One\nList\nTwo\t3\nNotes");
    let tab = |pos| TabStop { pos, appearance: From::from((TabAlign::Left, TabLeader::None)) };
    for i in 0..3 {
        let p = modify(&mut app.doc, i);
        p.props.tabs = Some(vec![tab(18. * (1 + i) as f32)]);
        p.props.style = Some("TOC3".into());
    }
    modify(&mut app.doc, 1).insert_object(0, object("TOC", "", false), &Default::default()).unwrap();
    assert_eq!(cached_toc_tabs(&app), vec![("TOC3".into(), vec![tab(54.)])]);
}
fn list(app: &mut Session, depth: usize) -> usize {
    send(app, "references.toc", json!({"levels":depth}));
    let end = toc_range(app).unwrap().1 + 1;
    assert_eq!(app.sel.drag.end.path, Path::top(end));
    end
}
fn type_in(app: &mut Session, value: &str) {
    send(app, "text.insert", json!({"text":value}));
}
#[test]
fn contents_caret_skips_the_link_target_but_preserves_the_heading() {
    let mut app = edit("Maps\nBody");
    send(&mut app, "para.style", json!({"style":"Heading 1"}));
    app.sel = Selection::caret(Pos::body(0, 0));
    let i = list(&mut app, 2);
    for word in ["Maps", "aps"] {
        if word == "aps" {
            simple(&mut app, "text.delete");
        }
        let line = at(&app.doc, i);
        assert_eq!(line.plain_text(), word);
        assert_eq!(line.objects.iter().filter(|o| matches!(o, InlineObject::BookmarkStart { .. })).count(), 1);
    }
}
#[test]
fn contents_in_an_empty_or_existing_document() {
    let mut app = edit("");
    let initial = app.doc.clone();
    assert_eq!(list(&mut app, 2), 1);
    assert_eq!(app.undo_depth(), 1);
    simple(&mut app, "edit.undo");
    assert_eq!(app.doc, initial);
    assert_eq!(app.undo_depth(), 0);
    list(&mut app, 2);
    type_in(&mut app, "\r");
    for (name, text) in [("Heading 1", "Trails\r"), ("Normal", "Walk carefully.")] {
        send(&mut app, "para.style", json!({"style":name}));
        type_in(&mut app, text);
    }
    simple(&mut app, "references.updateToc");
    assert_eq!(at(&app.doc, 0).plain_text(), "Contents");
    assert!(at(&app.doc, 1).plain_text().contains("Trails"));
    assert!(app.doc.plain_text(StoryRef::Body).contains("Walk carefully."));
    assert!(app.doc.body.iter().filter_map(|b| b.as_para()).any(|p| p.plain_text() == "Trails"));
    let mut app = edit("Lead\nSpace\nForest\nRest");
    style(&mut app, "Forest", "Heading 1");
    app.sel = Selection::caret(Pos::body(1, 0));
    let after = list(&mut app, 2);
    assert_eq!(toc_range(&app).unwrap().0, 1);
    assert_eq!(app.sel.drag.end.off, 0);
    assert_eq!(at(&app.doc, 0).plain_text(), "Lead");
    assert_eq!(std::array::from_fn(|k| at(&app.doc, after + k).plain_text()), ["Space", "Forest", "Rest"]);
}
#[test]
fn list_replacement_inserts_a_paragraph_if_needed_and_undo_removes_it() {
    for grid in [true, false] {
        let mut app = edit("");
        let index = list(&mut app, 2);
        if grid {
            send(&mut app, "insert.table", json!({"rows":1,"cols":1}));
        }
        while app.doc.body.get(index).is_some_and(|b| b.as_para().is_some()) {
            app.doc.remove_block(StoryRef::Body, &Path::top(index)).unwrap();
        }
        assert_eq!(app.doc.body.get(index).is_some(), grid);
        let before = app.doc.clone();
        let depth = app.undo_depth();
        let n = list(&mut app, 3);
        assert!(at(&app.doc, n).is_empty());
        assert_eq!(app.doc.body.len(), before.body.len() + 1);
        simple(&mut app, "edit.undo");
        assert_eq!(app.undo_depth(), depth);
        assert_eq!(app.doc, before);
        assert!(contents(&app.doc, StoryRef::Body)[0].0.contains("1-2"));
    }
}
#[test]
fn editing_after_contents_does_not_enter_other_generated_blocks() {
    for key in ["index", "bibliography", "tableOfFigures", "tableOfAuthorities"] {
        let mut app = edit("");
        simple(&mut app, &format!("references.{key}"));
        let title = at(&app.doc, 0).plain_text();
        app.sel = Selection::caret(Pos::body(0, 0));
        let n = list(&mut app, 2);
        assert!(at(&app.doc, n).is_empty());
        type_in(&mut app, "Extra");
        assert_eq!(at(&app.doc, n).plain_text(), "Extra");
        assert_eq!(at(&app.doc, n + 1).plain_text(), title);
        for _ in 0..2 {
            simple(&mut app, "edit.undo");
        }
        assert!(toc_range(&app).is_none());
    }
    let mut app = edit("Old1\nOld2\nAppendix");
    modify(&mut app.doc, 0)
        .insert_object(
            0,
            InlineObject::FieldStart { form: String::new(), instr: "BIBLIOGRAPHY".into(), locked: false, dirty: false },
            &Default::default(),
        )
        .unwrap();
    append(modify(&mut app.doc, 1), InlineObject::FieldEnd);
    let n = list(&mut app, 2);
    assert!(at(&app.doc, n).is_empty());
    type_in(&mut app, "Explanations");
    send(&mut app, "references.updateFields", json!({"all":true}));
    let text = app.doc.plain_text(StoryRef::Body);
    assert_eq!(at(&app.doc, toc_range(&app).unwrap().1 + 1).plain_text(), "Explanations");
    assert!(!text.contains("Old1") && !text.contains("Old2") && text.contains("Appendix"));
}
#[test]
fn shape_captions_keep_the_original_container() {
    let mut app = edit("");
    send(&mut app, "insert.table", json!({"rows":1,"cols":2}));
    let shape = json!({"kind":"ellipse","width":44,"height":34});
    send(&mut app, "insert.shape", shape.clone());
    let save = app.sel.clone();
    let (path, r, c) = save.drag.end.path.cell().unwrap();
    let labels = |s: &Session| {
        s.doc.table(StoryRef::Body, &path).unwrap().rows[r].cells[c].blocks.iter().map(|n| n.as_para().unwrap().plain_text()).collect::<Vec<_>>()
    };
    caption(&mut app, "below");
    assert_eq!(labels(&app)[1], "Figure 1: Bridges");
    app.sel = save;
    send(&mut app, "references.caption", json!({"label":"Figure","text":"Water","position":"above"}));
    let v = labels(&app);
    assert_eq!(v.len(), 3);
    assert_eq!(v[0], "Figure 1: Water");
    assert_eq!(v[2], "Figure 2: Bridges");
    assert!(!app.doc.body.iter().filter_map(|b| b.as_para()).any(|p| p.props.style.as_deref() == Some("Caption")));
    let mut body = edit("Start\nEnd");
    simple(&mut body, "caret.end");
    send(&mut body, "insert.shape", shape);
    send(&mut body, "references.caption", json!({"label":"Figure"}));
    assert_eq!(at(&body.doc, 1).plain_text(), "Figure 1");
}

fn shown(items: &[layout::Placed]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            layout::Placed::Lines { para, .. } => Some(para),
            _ => None,
        })
        .flat_map(|p| p.shown.iter().map(|s| s.1.clone()))
        .collect()
}

#[test]
fn running_heads_and_body_look_up_local_style_values() {
    let names = ["Delta", "Floodplain", "Estuary"];
    let mut app = edit("Delta\nEast\nFloodplain\nSouth\nEstuary");
    for (i, name) in names.iter().enumerate() {
        style(&mut app, name, "Heading 1");
        if i > 0 {
            modify(&mut app.doc, i * 2).props.page_break_before = Some(true);
        }
    }
    let code = r#"STYLEREF  "heading 1" \* MERGEFORMAT"#;
    let StoryRef(Some(id)) = header(&mut app.doc, &[code]) else { panic!("expected a header story") };
    app.doc.last_section.headers.default = Some(id);
    let saved = reopen(&app.doc);
    for doc in [saved.clone(), reopen(&saved)] {
        let part = StoryRef::part(doc.last_section.headers.default.unwrap());
        assert_eq!(contents(&doc, part)[0].0.trim(), code);
        let mut check = Session::new(doc);
        let labels = check.layout().pages.iter().map(|pg| shown(&pg.header).concat()).collect::<Vec<_>>();
        assert_eq!(labels, names);
    }
    let mut app = edit("Preface\nDelta\nEast\nSecond");
    for name in ["Delta", "Second"] {
        style(&mut app, name, "Heading 1");
    }
    select(&mut app, "East");
    simple(&mut app, "caret.end");
    field(&mut app, r#"STYLEREF "Heading 1" \* MERGEFORMAT"#, "");
    simple(&mut app, "caret.docEnd");
    field(&mut app, r"STYLEREF 1 \p", "");
    simple(&mut app, "caret.docStart");
    field(&mut app, r#"STYLEREF "Heading 1" \p"#, "");
    field(&mut app, r#"STYLEREF "AbsentStyle""#, "");
    assert_eq!(results(&app.doc, StoryRef::Body), ["below", layout::styleref::NO_TEXT, "Delta", "above"]);
}

#[test]
fn bookmark_switches_with_quoted_and_compact_arguments() {
    let mut app = edit("Capital city\nResults");
    mark(&mut app, "Capital city", "City");
    simple(&mut app, "caret.docEnd");
    let tests = [
        (r#"REF "City" \h"#, "Capital city"),
        (r"REF City\h", "Capital city"),
        (r#"PAGEREF "City" \* Roman"#, "I"),
        (r"PAGEREF City \p", "above"),
        (r"REF City \p", "above"),
        (r"REF City \* Upper", "CAPITAL CITY"),
        (r"PAGEREF City \* CardText", "one"),
        (r"SEQ Gallery \* OrdText \* Caps", "First"),
    ];
    for (code, _) in tests {
        field(&mut app, code, "cached");
    }
    field(&mut app, r"FILENAME \* Lower", "cached");
    update_fields(&mut app).unwrap();
    let mut actual = contents(&app.doc, StoryRef::Body);
    assert_eq!(actual.pop().unwrap().1, app.resolved_filenames().0.to_lowercase());
    assert_eq!(actual, tests.map(|(k, v)| (k.to_owned(), v.to_owned())));
}
#[test]
fn scoped_field_refresh_and_locks() {
    for (body, all) in [(true, false), (false, false), (false, true)] {
        let mut app = edit("red green blue");
        app.doc.core.creator = "Mira".into();
        append(modify(&mut app.doc, 0), object("AUTHOR", "cached", false));
        let part = header(&mut app.doc, &["AUTHOR", "NUMWORDS"]);
        append(app.doc.para_mut(part, &Path::top(0)).unwrap(), object("TITLE", "locked", true));
        if !body {
            app.sel = Selection::caret(app.doc.start_of(part));
        }
        send(&mut app, "references.updateFields", json!({"all":all}));
        assert_eq!(results(&app.doc, StoryRef::Body), [if body || all { "Mira" } else { "cached" }]);
        let count = app.doc.word_count().to_string();
        assert_eq!(results(&app.doc, part), if body { ["cached", "cached", "locked"] } else { ["Mira", &count, "locked"] });
        send(&mut app, "references.updateFields", json!({"all":"yes"}));
    }
}
#[test]
fn identity_and_variable_bindings() {
    let mut app = edit("text");
    app.author = "Nora Li".into();
    app.initials.clear();
    assert_eq!(in_header(&mut app, &["USERNAME", "USERINITIALS", r"USERNAME \* Upper", r#"USERNAME "Sam""#]), ["Nora Li", "NL", "NORA LI", "Sam"]);
    let v = in_header(
        &mut app,
        &[r#"SET x "two words""#, "REF x", r"REF X \* Upper", "REF future", "SET future hello", "SET x end", "REF x", "SET", "REF absent"],
    );
    assert_eq!([&v[1], &v[2], &v[3], &v[6]], ["two words", "TWO WORDS", "hello", "end"]);
}
#[test]
fn document_metadata_and_number_rendering() {
    let mut app = edit("One two three");
    let meta = &mut app.doc.core;
    meta.title = "weekly news in brief".into();
    meta.subject = "balance".into();
    meta.description = "first edition".into();
    meta.last_modified_by = "tam".into();
    meta.creator = "Ada WU".into();
    meta.keywords = "draft; paper".into();
    meta.revision = 7;
    let matrix = [
        ("TITLE", "weekly news in brief"),
        ("SUBJECT", "balance"),
        ("COMMENTS", "first edition"),
        ("AUTHOR", "Ada WU"),
        ("LASTSAVEDBY", "tam"),
        ("KEYWORDS", "draft; paper"),
        ("REVNUM", "7"),
        ("NUMCHARS", "11"),
        (r"NUMWORDS \* roman", "iii"),
        (r"REVNUM \* ROMAN", "VII"),
        (r"REVNUM \* OrdText", "seventh"),
        (r"REVNUM \* OrdText \* FirstCap", "Seventh"),
        (r"NUMWORDS \* CardText", "three"),
        (r"NUMWORDS \* CardText \* Caps", "Three"),
        (r"AUTHOR \* Lower", "ada wu"),
        (r"TITLE \* Caps \* MERGEFORMAT", "Weekly News In Brief"),
        (r"COMMENTS \*FirstCap", "First edition"),
        (r"LASTSAVEDBY \* upper", "TAM"),
        (r"DOCPROPERTY Subject \* Upper", "BALANCE"),
        (r"SUBJECT \* Upper", "BALANCE"),
        (r#"SUBJECT "input \* Upper""#, "input * Upper"),
    ];
    assert_eq!(in_header(&mut app, &matrix.map(|x| x.0)), matrix.map(|x| x.1));
    app.doc.core.revision = 1_000_000;
    assert_eq!(
        in_header(&mut app, &[r"REVNUM \* ROMAN", r"REVNUM \* CardText", r"REVNUM \* alphabetic", r"NUMWORDS \* Roman"]),
        ["1000000", "1000000", "1000000", "III"]
    );
}
#[test]
fn set_and_read_properties_in_order() {
    let mut app = edit("journal");
    let note = "ø".repeat(300);
    let v = in_header(
        &mut app,
        &[
            r#"SUBJECT "New issue""#,
            "SUBJECT",
            r#"TITLE "Air" \* MERGEFORMAT"#,
            r#"AUTHOR "Rin""#,
            r#"KEYWORDS "a, z""#,
            &format!("COMMENTS \"{note}\""),
            "DOCPROPERTY Subject",
        ],
    );
    assert_eq!(v[..5], ["New issue", "New issue", "Air", "Rin", "a, z"]);
    assert_eq!(v[5], "ø".repeat(255));
    assert_eq!(v[6], v[0]);
    let m = &app.doc.core;
    assert_eq!([&m.subject, &m.title, &m.creator, &m.keywords, &m.description], [&v[0], &v[2], &v[3], &v[4], &v[5]]);
    assert_eq!(in_header(&mut app, &["SUBJECT Memo", "AUTHOR Lee", r"TITLE Post \* Upper"]), ["Memo", "Lee", "POST"]);
    let m = &app.doc.core;
    assert_eq!([&m.subject, &m.creator, &m.title], ["Memo", "Lee", "Post"]);
}
#[test]
fn escapes_are_confined_to_quoted_arguments() {
    for (arg, raw, want) in [
        (r#""l \* Upper""#, "l * Upper", "l * Upper"),
        (r#""l \\* Upper""#, r"l \* Upper", r"l \* Upper"),
        (r#""end \"s\"""#, r#"end "s""#, r#"end "s""#),
        (r#""fox" \* Upper"#, "fox", "FOX"),
    ] {
        let code = format!("TITLE {arg}");
        let v = properties::new_property_value(&code).unwrap();
        assert_eq!(v, raw);
        assert_eq!(properties::text_result(&code, v), want);
    }
}
#[test]
fn createdate_honors_zone_calendar_and_cached_values() {
    const CODE: &str = r#"CREATEDATE \@ "yyyy-MM""#;
    let mut app = edit("");
    app.doc.core.created = "invalid".into();
    field(&mut app, CODE, "1985-08");
    assert_eq!(results(&app.doc, StoryRef::Body), ["1985-08"]);
    app.doc.core.created.clear();
    app.path = Some(std::env::temp_dir().join("no-date.docx"));
    simple(&mut app, "references.updateFields");
    field(&mut app, CODE, "");
    let today = crate::cmd::insert::format_date("yyyy-MM");
    assert_eq!(results(&app.doc, StoryRef::Body), ["1985-08", &today]);
    app.doc.core.created = "unreadable".into();
    field(&mut app, CODE, "");
    assert_eq!(results(&app.doc, StoryRef::Body), ["1985-08", &today, &today]);
    app.path = None;
    app.doc.core.created.clear();
    simple(&mut app, "references.updateFields");
    assert_eq!(results(&app.doc, StoryRef::Body)[0], today);
    let mut app = edit("");
    field(&mut app, CODE, "old");
    field(&mut app, "CREATEDATE", "old");
    let epoch = 1_557_057_600;
    let day = crate::cmd::local_civil(epoch, crate::cmd::local_offset_secs(epoch)).2;
    assert!([5, 6].contains(&day));
    for stamp in ["2019-05-05T12:00:00Z", "2019-05-05T07:00-05:00", "2019-05-05T12:00Z", "2019-05-05T14:00+02:00"] {
        for (date, month, display) in [("2020-10-30", "2020-10", "10/30/2020".to_owned()), (stamp, "2019-05", format!("5/{day}/2019"))] {
            app.doc.core.created = date.into();
            simple(&mut app, "references.updateFields");
            assert_eq!(results(&app.doc, StoryRef::Body), [month, &display]);
        }
    }
}
#[test]
fn disk_path_and_document_title_are_independent() {
    let mut app = edit("");
    app.doc.core.title = "Final Drawings".into();
    field(&mut app, "FILENAME", "");
    simple(&mut app, "references.updateFields");
    assert_eq!(results(&app.doc, StoryRef::Body), ["Document1"]);
    let display = shown(&app.layout().pages[0].items).concat();
    assert!(display.contains("Document1") && !display.contains("Final Drawings"));
    app.path = Some("/work/design.docx".into());
    field(&mut app, r"FILENAME \p", "");
    simple(&mut app, "references.updateFields");
    assert_eq!(results(&app.doc, StoryRef::Body), ["design.docx", "/work/design.docx"]);
}
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn filename_refresh_after_each_disk_operation() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = edit("current");
    let part = header(&mut app.doc, &["FILENAME", r"FILENAME \p", r"FILENAME \* MERGEFORMAT"]);
    app.sel = Selection::caret(app.doc.start_of(part));
    for (cmd, name) in [("file.save", "First"), ("file.saveAs", "Second"), ("file.rename", "Third")] {
        let leaf = format!("{name}.docx");
        let path = dir.path().join(&leaf);
        send(&mut app, cmd, if cmd == "file.rename" { json!({"name":name}) } else { json!({"path":path}) });
        simple(&mut app, "references.updateFields");
        assert_eq!(results(&app.doc, part), [leaf.clone(), path.display().to_string(), leaf]);
    }
}

#[test]
fn output_refresh_is_lazy_and_does_not_dirty_the_editor() {
    let mut app = edit("Chapter\nHorizon\nLink ");
    style(&mut app, "Chapter", "Heading 1");
    mark(&mut app, "Horizon", "Point");
    let p = modify(&mut app.doc, 2);
    for (name, value, lock) in [
        (r"SEQ Plate \* ARABIC", "6", false),
        (r#"STYLEREF "Heading 1""#, "old", false),
        (r"REF Point \h", "target", false),
        ("NUMWORDS", "800", false),
        ("SEQ Page", "5", true),
    ] {
        append(p, object(name, value, lock));
    }
    app.touch();
    let flatten = |l: &layout::DocLayout| l.pages.iter().flat_map(|page| shown(&page.items)).collect::<Vec<_>>();
    let cache = ["6", "old", "target", "800", "5"];
    assert_eq!(flatten(&app.export_layout()), ["1", "Chapter", "Horizon", "800", "5"]);
    assert_eq!(flatten(&app.layout()), cache);
    assert!(app.print_pdf(&json!({})).unwrap().0.len() > 1000);
    assert_eq!(results(&app.doc, StoryRef::Body), cache);
    update_seq(&mut app).unwrap();
    update_fields(&mut app).unwrap();
    assert!(output_fields(&app.doc).is_none());
}
#[test]
fn output_evaluates_sequence_before_resolving_heading() {
    let mut app = edit("Unit \nReading\nLink ");
    style(&mut app, "Unit ", "Heading 1");
    append(modify(&mut app.doc, 0), object("SEQ Unit", "11", false));
    append(modify(&mut app.doc, 2), object(r#"STYLEREF "Heading 1""#, "bad", false));
    app.touch();
    let preview = output_fields(&app.doc).unwrap();
    assert_eq!(results(&preview, StoryRef::Body), ["1", "Unit 1"]);
    update_fields(&mut app).unwrap();
    assert_eq!(results(&app.doc, StoryRef::Body), ["1", "Unit 1"]);
}
#[test]
fn locked_counters_affect_numbering_and_deleted_counters_do_not() {
    let mut doc = Document::new();
    let p = modify(&mut doc, 0);
    for (index, code) in ["SEQ A", "SEQ A", "SEQ A", "SEQ B", "SEQ B", "SEQ B", r"SEQ C \r 6", "SEQ C"].into_iter().enumerate() {
        let lock = matches!(index, 4 | 6);
        append(p, object(code, if lock { "8" } else { "0" }, lock));
    }
    let start = p.object_offsets()[1];
    doc.format_range(&Pos::body(0, start), &Pos::body(0, start + OBJ.len_utf8()), &|t| t.del = Some(1)).unwrap();
    let preview = output_fields(&doc).unwrap();
    assert_eq!(results(&preview, StoryRef::Body), ["1", "0", "2", "1", "8", "3", "8", "7"]);
    assert_eq!(results(&doc, StoryRef::Body), ["0", "0", "0", "0", "8", "0", "8", "0"]);
}
#[test]
fn repeated_missing_and_multiline_bookmarks_keep_distinct_results() {
    let mut app = edit("last word\nnext line\nOlive\nLime\nOutput ");
    app.sel = Selection::new(Pos::body(0, 5), Pos::body(1, 4));
    send(&mut app, "insert.bookmark", json!({"name":"Two"}));
    mark(&mut app, "Olive", "A");
    mark(&mut app, "Lime", "B");
    let p = modify(&mut app.doc, 4);
    for arg in [r"Two \h", r"A \h", r"B \h", r"A \h", r"Gone \h", r"A \h", r"A \r \h", r"A \n", r"A \w \h", r"Gone \p"] {
        append(p, object(&format!("REF {arg}"), "cached", false));
    }
    for msg in [REFERENCE_NOT_FOUND, "Introuvable"] {
        let refreshed = output_fields_with(&app.doc, msg).unwrap();
        assert_eq!(results(&refreshed, StoryRef::Body), ["cached", "Olive", "Lime", "Olive", msg, "Olive", "cached", "cached", "cached", "cached"]);
    }
    let mut sample = edit("Details ");
    for arg in [r"REF NotHere \h", r"REF NotHere \p"] {
        append(modify(&mut sample.doc, 0), object(arg, "saved", false));
    }
    sample.touch();
    assert_eq!(shown(&sample.export_layout().pages[0].items), [REFERENCE_NOT_FOUND, "saved"]);
    assert_eq!(shown(&sample.layout().pages[0].items), ["saved", "saved"]);
    assert_eq!(results(&sample.doc, StoryRef::Body), ["saved", "saved"]);
}
#[test]
fn current_and_ancestor_labels_follow_number_placeholders() {
    for (template, current, full) in [("%0:%2.", "%0:1", "1%0:1"), ("%1:%2.", "1:1", "1:1"), ("(%2).", "(1)", "1(1)")] {
        let mut app = edit("Root\nLeaf\nCross reference ");
        let db = Arc::make_mut(&mut app.doc.numbering);
        let num = db.add_list(document::ListKind::Numbered);
        db.nums[0].level_overrides.push((1, document::numbering::Level { text: template.into(), ..Default::default() }));
        for i in [0, 1] {
            modify(&mut app.doc, i).props.numbering = Some(NumRef::new(num, i as u8));
        }
        mark(&mut app, "Leaf", "Mark");
        simple(&mut app, "caret.docEnd");
        for code in [r"REF Mark \n", r"REF Mark \w"] {
            field(&mut app, code, "");
        }
        update_fields(&mut app).unwrap();
        assert_eq!(results(&app.doc, StoryRef::Body), [current, full]);
    }
}
#[test]
fn style_dependencies_are_reintroduced_only_when_used() {
    let mut app = edit("");
    let styles = Arc::make_mut(&mut app.doc.styles);
    let gone: Vec<_> =
        styles.styles.iter().filter(|r| r.id.starts_with("TOC") || matches!(&*r.id, "Heading1" | "Caption")).map(|r| r.id.clone()).collect();
    for key in gone {
        styles.remove(&key);
    }
    for (fragment, kind) in [("Map", "Heading 2"), ("Grid", "Heading 3"), ("Key", "Normal")] {
        type_in(&mut app, fragment);
        send(&mut app, "para.style", json!({"style":kind}));
        simple(&mut app, "text.newParagraph");
    }
    send(&mut app, "references.caption", json!({"text":"Levels","label":"Table"}));
    simple(&mut app, "caret.docStart");
    simple(&mut app, "references.toc");
    let styles = &app.doc.styles;
    let ids: Vec<_> = app.doc.body.iter().filter_map(|b| b.as_para()?.props.style.as_deref()).collect();
    for key in ["TOCHeading", "TOC2", "TOC3", "Caption"] {
        assert!(ids.contains(&key));
    }
    for key in ids.into_iter().chain(["Heading1"]) {
        assert!(styles.get(key).is_some(), "{key}");
    }
    for key in ["TOC1", "TOC4"] {
        assert!(styles.get(key).is_none());
    }
    let left = |name| styles.get(name).unwrap().para.indent_left.unwrap_or_default();
    assert!(left("TOC2") < left("TOC3"));
}
#[test]
fn page_reference_uses_post_update_pagination_and_errors_restore_the_cache() {
    for lock in [false, true] {
        let mut app = edit("Plot \nSpot\nLook at ");
        mark(&mut app, "Spot", "Location");
        select(&mut app, "Look at");
        send(&mut app, "review.restrict", json!({"exception":"add"}));
        append(modify(&mut app.doc, 2), object("PAGEREF Location", "6", false));
        let inflated = "8".repeat(55);
        for _ in 0..110 {
            append(modify(&mut app.doc, 0), object("SEQ Plot", &inflated, false));
        }
        app.touch();
        if lock {
            send(&mut app, "review.restrict", json!({"mode":"readOnly"}));
        }
        let before = app.layout().pages.len();
        assert!(before > 1);
        let result = app.run("references.updateFields", &json!({}));
        if lock {
            assert!(result.unwrap_err().to_string().contains("only the editable regions"));
            assert_eq!(app.layout().pages.len(), before);
        } else {
            result.unwrap();
            assert_eq!(app.layout().pages.len(), 1);
            assert_eq!(results(&app.doc, StoryRef::Body).last().unwrap(), "1");
        }
    }
    let mut app = edit("Report details");
    select(&mut app, "details");
    send(&mut app, "review.restrict", json!({"exception":"add"}));
    send(&mut app, "insert.header", json!({"text":"Head"}));
    send(&mut app, "review.restrict", json!({"mode":"readOnly"}));
    simple(&mut app, "insert.editHeader");
    app.touch();
    let error = app.run("insert.field", &json!({"instr":"QUOTE","result":"RejectedContent"})).unwrap_err();
    assert!(error.to_string().contains("only the editable regions"));
    let pg = format!("{:?}", app.layout().pages[0]);
    assert!(pg.contains("Head") && !pg.contains("RejectedContent"));
}

mod import {
    use super::*;
    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
    fn archive(body: String, extras: Vec<(&str, String)>) -> Document {
        let mut package = archive::Writer::new();
        let mut write = |key: &str, s: String| package.add(key, s.as_bytes(), archive::Compression::Deflated).unwrap();
        let relation = |id: &str, kind: &str, target: &str| {
            format!(
                r#"<Relationship Target="{target}" Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}"/>"#
            )
        };
        let wrap = |relations: String| {
            format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relations}</Relationships>"#)
        };
        write("_rels/.rels", wrap(relation("main", "officeDocument", "word/document.xml")));
        write("word/document.xml", format!("<w:document {NS}><w:body>{body}</w:body></w:document>"));
        let mut rels = String::new();
        for (id, xml) in extras {
            let file = format!("{id}.xml");
            rels += &relation(id, id, &file);
            write(&format!("word/{file}"), xml);
        }
        write("word/_rels/document.xml.rels", wrap(rels));
        crate::io::open_bytes("mixed.docx", &package.finish().unwrap()).unwrap()
    }
    fn code(value: &str) -> String {
        format!(
            r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>{value}</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>8</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
        )
    }
    fn bookmark(key: &str, id: usize, runs: String) -> String {
        format!(r#"<w:bookmarkStart w:name="{key}" w:id="{id}"/>{runs}<w:bookmarkEnd w:id="{id}"/>"#)
    }
    #[test]
    fn sequence_numbers_interleave_with_anchored_text_boxes() {
        let seq = code("SEQ Frame");
        let floating = |children: String| {
            format!(
                r#"<w:r><w:pict><v:shape style="position:absolute;width:120pt;height:36pt"><v:textbox><w:txbxContent><w:p>{children}</w:p></w:txbxContent></v:textbox></v:shape></w:pict></w:r>"#
            )
        };
        let first = floating(bookmark("Inside", 3, format!("<w:r><w:t>North-</w:t></w:r>{seq}")));
        let second = floating(seq.clone());
        let link = code(r"REF Inside \h");
        let body = format!("<w:p>{seq}</w:p><w:p>{first}{seq}</w:p><w:p>{seq}{seq}{second}</w:p><w:p>{seq}</w:p><w:p>{link}</w:p><w:sectPr/>");
        let preview = output_fields(&archive(body, vec![])).unwrap();
        let mut values = vec![];
        preview.objects_in_reading_order(&mut |obj| {
            if let InlineObject::Field { result, .. } = obj {
                values.push(result.clone())
            }
        });
        assert_eq!(values, ["1", "2", "3", "4", "5", "6", "7", "North-8"]);
    }
    #[test]
    fn references_can_target_all_attached_story_kinds() {
        let kinds = ["header", "footer", "footnotes", "endnotes", "comments"];
        let mut body = String::new();
        let mut attached = vec![];
        for (i, kind) in kinds.into_iter().enumerate() {
            let anchor = format!("key{i}");
            body += &format!("<w:p>{}</w:p>", code(&format!(r"REF {anchor} \h")));
            let paragraph = format!("<w:p>{}</w:p>", bookmark(&anchor, i + 1, format!("<w:r><w:t>{kind}</w:t></w:r>")));
            let (tag, inner) = match kind {
                "header" => ("hdr", paragraph),
                "footer" => ("ftr", paragraph),
                "comments" => (kind, format!(r#"<w:comment w:id="4" w:author="Tester">{paragraph}</w:comment>"#)),
                _ => {
                    let child = kind.trim_end_matches('s');
                    (kind, format!(r#"<w:{child} w:id="2">{paragraph}</w:{child}>"#))
                }
            };
            attached.push((kind, format!("<w:{tag} {NS}>{inner}</w:{tag}>")));
        }
        body += r#"<w:p><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:endnoteReference w:id="2"/></w:r><w:commentRangeStart w:id="4"/><w:r><w:t>Label</w:t></w:r><w:commentRangeEnd w:id="4"/><w:r><w:commentReference w:id="4"/></w:r></w:p><w:sectPr><w:headerReference r:id="header" w:type="default"/><w:footerReference r:id="footer" w:type="default"/></w:sectPr>"#;
        assert_eq!(results(&output_fields(&archive(body, attached)).unwrap(), StoryRef::Body), kinds);
    }
}
