use super::*;
use skaf_docs_layout::display::{DisplayOptions, Draw, MOVE_COLOR, Stroke, page_display, revision_color};
use skaf_docs_model::{Revision, RevisionKind, Rgb};

fn page(s: &mut Session, marks: bool) -> (Vec<Draw>, f32) {
    let frame = &s.layout().pages[0];
    let items = page_display(&s.doc, frame, &DisplayOptions { marks, revisions: s.prefs.markup.clone(), ..Default::default() });
    (items, frame.body.x)
}

fn text(items: &[Draw]) -> String {
    items
        .iter()
        .filter_map(|item| match item {
            Draw::Glyphs { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn style(items: &[Draw], word: &str) -> Vec<(Rgb, bool, bool)> {
    items
        .iter()
        .filter_map(|item| match item {
            Draw::Glyphs { text, color, synth_bold, synth_italic, .. } if text.contains(word) => Some((*color, *synth_bold, *synth_italic)),
            _ => None,
        })
        .collect()
}

fn decoration(items: &[Draw]) -> Vec<(Rgb, Stroke)> {
    items
        .iter()
        .filter_map(|item| match item {
            Draw::Line { y0, y1, color, stroke, .. } if y0 == y1 => Some((*color, *stroke)),
            _ => None,
        })
        .collect()
}

fn margin_bars(items: &[Draw], left: f32) -> usize {
    items.iter().filter(|item| matches!(item,Draw::Line{x0,x1,..} if x0==x1 && *x0<left)).count()
}

fn tracked_move() -> Session {
    let mut s = editor("Origin.\nRelocate me.\nTail.");
    track(&mut s, true);
    choose(&mut s, Pos::body(1, 0), Pos::body(2, 0));
    call(&mut s, "edit.cut");
    caret(&mut s, Pos::body(0, 0));
    call(&mut s, "edit.paste");
    s
}

#[test]
fn display_options_modulate_strokes_colours_and_empty_space() {
    let mut s = editor("Keep gone");
    track(&mut s, true);
    caret(&mut s, Pos::body(0, 0));
    type_text(&mut s, "New ");
    select(&mut s, StoryRef::Body, 9, 13);
    call(&mut s, "text.delete");
    let (default, left) = page(&mut s, false);
    assert_eq!(margin_bars(&default, left), 1);
    assert_eq!(decoration(&default).len(), 2);
    assert_ne!(style(&default, "New")[0].0, Rgb::BLACK);
    assert_ne!(style(&default, "gone")[0].0, Rgb::BLACK);

    let options = prefs(&mut s, json!({"insertMark":"bold","insertColor":"00AA00","deleteMark":"hidden","changedLines":"none","balloons":"inline"}));
    assert_eq!(
        (options["insertMark"].as_str(), options["deleteColor"].as_str(), options["balloons"].as_str()),
        (Some("bold"), Some("byAuthor"), Some("inline"))
    );
    let (rendered, left) = page(&mut s, false);
    assert_eq!(style(&rendered, "New"), [(Rgb(0, 170, 0), true, false)]);
    assert!(!text(&rendered).contains("gone"));
    assert!(decoration(&rendered).is_empty());
    assert_eq!(margin_bars(&rendered, left), 0);
    assert!(s.run("review.trackingOptions", &json!({"insertColor":"FFFFFF","deleteMark":"bad"})).is_err());
    assert_eq!(call(&mut s, "review.trackingOptions")["insertColor"], "00AA00");

    prefs(&mut s, json!({"deleteMark":"none"}));
    let (rendered, _) = page(&mut s, false);
    assert!(decoration(&rendered).is_empty());
    assert_eq!(style(&rendered, "gone")[0].0, revision_color(0));
}

#[test]
fn move_strokes_and_glyph_traits_follow_separate_source_and_destination_settings() {
    let mut s = tracked_move();
    let options = call(&mut s, "review.trackingOptions");
    for (key, expected) in [("moveFromMark", "doubleStrikethrough"), ("moveToMark", "doubleUnderline")] {
        assert_eq!(options[key], expected);
    }
    for key in ["moveFromColor", "moveToColor"] {
        assert_eq!(options[key], MOVE_COLOR.hex());
    }
    let (default, left) = page(&mut s, false);
    assert_eq!(decoration(&default), [(MOVE_COLOR, Stroke::Double); 2]);
    let default_count = margin_bars(&default, left);
    assert!(default_count > 0);

    let options = prefs(&mut s, json!({"moveFromMark":"strikethrough","moveFromColor":"FF0000","moveToMark":"bold","moveToColor":"0000FF"}));
    assert_eq!(options["moveToColor"], "0000FF");
    let (now, _) = page(&mut s, false);
    assert_eq!(decoration(&now), [(Rgb(255, 0, 0), Stroke::Solid)]);
    assert_eq!(style(&now, "Relocate"), [(Rgb(0, 0, 255), true, false), (Rgb(255, 0, 0), false, false)]);
    prefs(&mut s, json!({"moveToColor":"byAuthor"}));
    assert_eq!(style(&page(&mut s, false).0, "Relocate")[0], (revision_color(0), true, false));

    let mut s = tracked_move();
    prefs(&mut s, json!({"moveToMark":"none"}));
    let (plain, left) = page(&mut s, false);
    assert_eq!(style(&plain, "Relocate"), [(Rgb::BLACK, false, false), (MOVE_COLOR, false, false)]);
    assert_eq!(decoration(&plain), [(MOVE_COLOR, Stroke::Double)]);
    assert_eq!(margin_bars(&plain, left), default_count);

    for (mark, expected_mark, strokes) in [
        ("none", (Rgb::BLACK, false, false), vec![]),
        ("bold", (MOVE_COLOR, true, false), vec![]),
        ("italic", (MOVE_COLOR, false, true), vec![]),
        ("doubleUnderline", (MOVE_COLOR, false, false), vec![(MOVE_COLOR, Stroke::Double)]),
    ] {
        prefs(&mut s, json!({"moveFromMark":mark,"moveToColor":"byAuthor"}));
        let (items, _) = page(&mut s, false);
        assert_eq!(style(&items, "Relocate")[1], expected_mark, "{mark}");
        assert_eq!(decoration(&items), strokes);
    }
    assert_eq!(prefs(&mut s, json!({"deleteMark":"none"}))["moveFromMark"], "doubleUnderline");
    for args in [json!({"moveToMark":"sparkles"}), json!({"moveFromColor":"green"})] {
        assert!(s.run("review.trackingOptions", &args).is_err());
    }
}

#[test]
fn hidden_source_takes_no_caret_or_paragraph_height() {
    fn geometry(s: &mut Session, block: usize, byte: usize) -> (f32, f32) {
        let caret = s.layout().caret(&Pos::body(block, byte)).unwrap();
        (caret.x, caret.top)
    }
    let mut committed = tracked_move();
    call(&mut committed, "review.acceptAll");
    let row = geometry(&mut committed, 2, 0).1;
    let mut s = tracked_move();
    prefs(&mut s, json!({"moveFromMark":"hidden"}));
    assert_eq!(s.doc.body.len(), 4);
    assert!((geometry(&mut s, 3, 0).1 - row).abs() < 0.01);
    assert_eq!(geometry(&mut s, 2, 0), geometry(&mut s, 2, 5));
    assert_eq!(geometry(&mut s, 2, 0), geometry(&mut s, 3, 0));
    let (items, _) = page(&mut s, true);
    assert_eq!(text(&items).matches("Relocate").count(), 1);
    assert_eq!(items.iter().filter(|draw| matches!(draw, Draw::Mark { ch: '¶', .. })).count(), 3);
    prefs(&mut s, json!({"moveFromMark":"doubleStrikethrough","deleteMark":"hidden"}));
    assert!(geometry(&mut s, 3, 0).1 > row + 1.0);
    let (items, _) = page(&mut s, false);
    assert_eq!(text(&items).matches("Relocate").count(), 2);
    assert!(decoration(&items).contains(&(MOVE_COLOR, Stroke::Double)));
}

#[test]
fn user_preferences_and_document_move_tracking_have_separate_undo() {
    let mut s = editor("");
    assert_eq!(call(&mut s, "review.trackingOptions")["commentDisplay"], "margin");
    prefs(&mut s, json!({"commentDisplay":"selected","trackMoves":true}));
    assert_eq!(call(&mut s, "review.trackingOptions")["commentDisplay"], "selected");
    assert!(!s.can_undo());
    assert!(s.run("review.trackingOptions", &json!({"commentDisplay":"never"})).is_err());
    assert_eq!(prefs(&mut s, json!({"commentDisplay":"margin"}))["commentDisplay"], "margin");
    assert_eq!(prefs(&mut s, json!({"trackMoves":false}))["trackMoves"], false);
    assert!(s.dirty && s.can_undo());
    call(&mut s, "edit.undo");
    assert!(s.doc.settings.track_moves && !s.can_undo());
    assert!(s.run("review.trackingOptions", &json!({"trackMoves":false,"moveToMark":"bad"})).is_err());
    assert!(s.doc.settings.track_moves);
    assert!(serde_json::from_value::<skaf_docs_model::Settings>(json!({"trackChanges":true})).unwrap().track_moves);
}

#[test]
fn only_body_deletions_go_in_balloons() {
    let mut s = editor("Body erased tail");
    let mut regions = Vec::new();
    for (command, word) in [
        ("insert.header", "alpha"),
        ("insert.footer", "beta"),
        ("references.footnote", "gamma"),
        ("references.endnote", "delta"),
        ("insert.textBox", "epsilon"),
    ] {
        caret(&mut s, Pos::body(0, 4));
        let part = story(&mut s, command, word);
        regions.push((part, word));
        call(&mut s, "insert.closeHeader");
    }
    regions.insert(0, (StoryRef::Body, "erased"));
    track(&mut s, true);
    let mut body_start = 0;
    for (id, word) in &regions {
        let offset = para(&s, *id).text.find(word).unwrap();
        select(&mut s, *id, offset, offset + word.len());
        call(&mut s, "text.delete");
        assert!(para(&s, *id).props_of_char(offset).del.is_some());
        if *id == StoryRef::Body {
            body_start = offset;
        }
    }
    let (before, _) = page(&mut s, false);
    assert!(regions.iter().all(|(_, word)| text(&before).contains(word)));
    prefs(&mut s, json!({"balloons":"revisions"}));
    assert!(s.revisions_in_balloons());
    let (after, left) = page(&mut s, false);
    assert_eq!(decoration(&after).len() + 1, decoration(&before).len());
    assert!(margin_bars(&after, left) > 0);
    assert!(regions[1..].iter().all(|(_, word)| text(&after).contains(word)));
    assert!(!text(&after).contains("erased"));
    let at = Pos::body(0, body_start);
    assert_eq!(super::super::deletion_balloons(&s), [super::super::DeletionBalloon::new(at.clone(), "Jo".into(), "erased".into())]);
    let page = s.layout();
    let x = page.caret(&at).unwrap().x;
    assert!((page.caret(&Pos::body(0, body_start + 6)).unwrap().x - x).abs() < 0.01);
    for open in [true, false] {
        pane(&mut s, open);
        assert_eq!(s.revisions_in_balloons(), !open);
        assert_eq!(text(&page_for_text(&mut s)).contains("erased"), open);
    }
    prefs(&mut s, json!({"balloons":"inline"}));
    assert!(text(&page_for_text(&mut s)).contains("erased"));
}

fn page_for_text(s: &mut Session) -> Vec<Draw> {
    page(s, false).0
}

#[test]
fn balloon_text_merges_by_author_and_truncates_unicode() {
    let balloon = super::super::deletion_balloons;
    let mut s = editor("one élan\nété four");
    track(&mut s, true);
    select(&mut s, StoryRef::Body, 4, 9);
    call(&mut s, "text.delete");
    choose(&mut s, Pos::body(0, 9), Pos::body(1, 5));
    call(&mut s, "text.delete");
    s.author = "Kim".into();
    choose(&mut s, Pos::body(1, 5), Pos::body(1, 10));
    call(&mut s, "text.delete");
    let rows = balloon(&s);
    assert_eq!(rows.iter().map(|b| (b.author.as_str(), b.text.as_str())).collect::<Vec<_>>(), [("Jo", "élan¶été"), ("Kim", " four")]);
    assert_eq!(rows[0].position(), &Pos::body(0, 4));

    let mut long = editor(&"猫 ".repeat(505));
    track(&mut long, true);
    call(&mut long, "select.all");
    call(&mut long, "text.delete");
    let rows = balloon(&long);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text.chars().count(), super::super::DELETION_TEXT_CHARS + 1);
    assert!(rows[0].text.ends_with('…'));
}

#[test]
fn paired_moves_have_one_anchor_per_end_and_no_deletion_balloon() {
    use super::super::{deletion_balloons, has_deletions, move_changes};
    let mut s = tracked_move();
    prefs(&mut s, json!({"balloons":"revisions"}));
    let ends = move_changes(&s);
    assert_eq!(ends, [(Pos::body(0, 0), "Jo".into(), false), (Pos::body(2, 0), "Jo".into(), true)]);
    assert!(!has_deletions(&s.doc) && deletion_balloons(&s).is_empty());
    assert_eq!(text(&page_for_text(&mut s)), "Relocate me.Origin.Tail.");
    choose(&mut s, Pos::body(3, 0), Pos::body(3, 4));
    call(&mut s, "text.delete");
    assert!(has_deletions(&s.doc));
    assert_eq!(deletion_balloons(&s)[0].text, "Tail");
    assert_eq!(move_changes(&s), ends);
}

fn arrows(s: &mut Session, story: StoryRef, before: [usize; 2], after: [usize; 2]) {
    for (key, input, expected) in [("Right", before[0], after[0]), ("Left", before[1], after[1])] {
        let command = s.registry.by_shortcut(key).unwrap().id;
        for extend in [true, false] {
            caret(s, place(story, input));
            run(s, command, json!({"extend":extend}));
            assert_eq!(s.sel.drag.end, place(story, expected), "{key} {story:?} {extend}");
            assert_eq!(s.sel.drag.start, place(story, if extend { input } else { expected }));
        }
    }
}

fn word_motion(s: &mut Session, story: StoryRef, from: usize, command: &str, target: usize) {
    caret(s, place(story, from));
    call(s, command);
    assert_eq!(s.sel.drag.end, place(story, target), "{command} from {from}");
}

#[test]
fn arrow_and_word_movement_follow_balloon_visibility_and_markup() {
    let mut s = editor("sun ash sky");
    let header = story(&mut s, "insert.header", "moon ash sky");
    call(&mut s, "insert.closeHeader");
    track(&mut s, true);
    for (id, start) in [(StoryRef::Body, 4), (header, 5)] {
        select(&mut s, id, start, start + 4);
        call(&mut s, "text.delete");
    }
    for (balloons, show_pane, no_markup, hide_body, hide_header) in [
        ("revisions", false, false, true, false),
        ("revisions", true, false, false, false),
        ("inline", false, false, false, false),
        ("inline", false, true, true, true),
    ] {
        prefs(&mut s, json!({"balloons":balloons}));
        pane(&mut s, show_pane);
        if no_markup {
            run(&mut s, "review.markup", json!({"value":"noMarkup"}));
        }
        for (id, start, hide) in [(StoryRef::Body, 4, hide_body), (header, 5, hide_header)] {
            let (forward, backward) = if hide { (start + 5, start - 1) } else { (start + 1, start + 3) };
            arrows(&mut s, id, [start, start + 4], [forward, backward]);
            word_motion(&mut s, id, 0, "caret.wordRight", if hide { start + 4 } else { start });
        }
    }
    word_motion(&mut s, StoryRef::Body, 8, "caret.wordLeft", 0);
}

#[test]
fn arrows_and_words_can_hide_move_sources_and_deletions_independently() {
    fn mix(text: &str, bounds: [usize; 4]) -> Session {
        let mut s = editor(text);
        let mut removed = Revision::new(RevisionKind::Delete, "Jo", "");
        s.doc.revisions.push(removed.clone());
        removed.move_name = Some("move".into());
        s.doc.revisions.push(removed.clone());
        removed.kind = RevisionKind::Insert;
        s.doc.revisions.push(removed);
        let [a, b, c, d] = bounds;
        for (id, left, right, ins) in [(0, a, b, false), (1, b, c, false), (2, c, d, true)] {
            s.doc
                .format_range(&Pos::body(0, left), &Pos::body(0, right), &|props| {
                    if ins { props.ins = Some(id) } else { props.del = Some(id) }
                })
                .unwrap();
        }
        s
    }
    let mut letters = mix("AxyuvZuv", [1, 3, 5, 8]);
    let mut words = mix("one ash fog sky", [4, 8, 12, 15]);
    for (d, m, chars, start, right, left) in
        [(false, false, [2, 4], 4, 8, 8), (true, false, [4, 4], 0, 8, 8), (false, true, [2, 2], 4, 12, 4), (true, true, [6, 0], 0, 12, 0)]
    {
        let mark = |v| if v { "hidden" } else { "strikethrough" };
        let args = json!({"balloons":"inline","deleteMark":mark(d),"moveFromMark":mark(m)});
        prefs(&mut letters, args.clone());
        prefs(&mut words, args);
        arrows(&mut letters, StoryRef::Body, [1, 5], chars);
        word_motion(&mut words, StoryRef::Body, start, "caret.wordRight", right);
        word_motion(&mut words, StoryRef::Body, 12, "caret.wordLeft", left);
    }
    prefs(&mut words, json!({"deleteMark":"hidden","moveFromMark":"strikethrough"}));
    word_motion(&mut words, StoryRef::Body, 8, "caret.wordLeft", 0);
}
