use super::{
    Columns, MARGIN_PRESETS, SectionProps, SectionStart, columns_preset_at, margins_preset_at, page_setup_range, sect, section_index_of_focus,
    text_direction_at,
};
use crate::{Selection, Session, layout::Placed};
use document::{
    Document, InlineObject, Pos, StoryRef,
    props::TextDirection,
    section::{self, LineNumberRestart, NumFormat},
};
use serde_json::{Value, json};

fn page(text: &str) -> Session {
    Session::new(Document::from_text(text))
}

fn command(file: &mut Session, verb: &str, args: Value) -> Value {
    file.run(verb, &args).unwrap_or_else(|error| panic!("{verb} failed: {error}"))
}

fn simple(file: &mut Session, verb: &str) {
    command(file, verb, json!({}));
}

fn denied(file: &mut Session, verb: &str, args: Value) {
    let before = (file.doc.clone(), file.sel.clone(), file.undo_depth());
    assert!(file.run(verb, &args).is_err(), "{verb} accepted {args}");
    assert_eq!((&file.doc, &file.sel, file.undo_depth()), (&before.0, &before.1, before.2));
}

fn section_args(update: impl FnOnce(&mut Value)) -> Value {
    let mut settings = serde_json::to_value(SectionProps::default()).unwrap();
    update(&mut settings);
    json!({"section":settings})
}

#[test]
fn raw_page_setup_rejects_nonfinite_geometry_and_cannot_consume_the_page() {
    let mut file = page("Title\nArticle");
    let overflow = json!(1e300);
    let cases = [
        ("pageW", overflow.clone()),
        ("marginTop", overflow.clone()),
        ("header", overflow.clone()),
        ("columns", json!({"space":overflow})),
        ("columns", json!({"widths":[[overflow,0],[100,0]]})),
        ("lineNumbers", json!({"distance":overflow})),
        ("docGrid", json!({"type":"lines","linePitch":overflow})),
        ("pageBorders", json!({"top":{"style":"single","width":1,"space":overflow}})),
        ("pageBorders", json!({"top":{"style":"single","width":overflow,"space":1}})),
        ("marginLeft", json!(5000)),
        ("marginTop", json!(760)),
        ("gutter", json!(800)),
        ("pageW", json!(-2)),
        ("pageH", json!(0)),
        ("pageH", json!("hundred")),
    ];
    for (key, malformed) in cases {
        denied(
            &mut file,
            "layout.pageSetup",
            section_args(|p| {
                if key == "columns" {
                    for (key, value) in malformed.as_object().unwrap() {
                        p["columns"][key] = value.clone();
                    }
                } else {
                    p[key] = malformed;
                }
            }),
        );
    }
}

#[test]
fn raw_page_setup_clamps_geometry_and_preserves_exact_vertical_margins() {
    let mut file = page("Small card");
    let request = section_args(|s| {
        for (edge, value) in [
            ("pageW", 120.),
            ("pageH", 115.),
            ("marginTop", -12.),
            ("marginBottom", 0.),
            ("marginLeft", -7.),
            ("marginRight", 0.),
            ("header", -9.),
            ("footer", 1e6),
        ] {
            s[edge] = json!(value);
        }
        s["columns"]["count"] = json!(1024);
        s["columns"]["space"] = json!(-10.);
        s["lineNumbers"] = json!({"countBy":0,"start":0,"distance":1e6,"restart":"section"});
        s["docGrid"] = json!({"type":"lines","linePitch":1e9,"charSpace":2_000_000_000});
        s["pageNumStart"] = json!(3_000_000_000u64);
        s["footnotePr"] = json!({"numStart":3_000_000_000u64});
        s["endnotePr"] = json!({"numStart":0});
        s["pageBorders"] = json!({
            "top":{"style":"single","width":100000,"space":-5},
            "left":{"style":"single","width":0,"space":100000}
        });
    });
    command(&mut file, "layout.pageSetup", request);
    let setup = sect(&file);
    assert_eq!([setup.page_w, setup.page_h, setup.margin_top, setup.margin_left, setup.header, setup.footer], [120., 115., -12., 0., 0., 115.]);
    assert_eq!((setup.columns.count, setup.columns.space), (12, 0.));
    let numbering = setup.line_numbers.unwrap();
    assert_eq!((numbering.start, numbering.count_by, numbering.distance), (1, 1, 1584.));
    let grid = setup.doc_grid.unwrap();
    assert_eq!((grid.line_pitch, grid.char_space), (section::MAX_GRID_PITCH, section::MAX_CHAR_SPACE));
    assert_eq!(
        (setup.page_num_start, setup.footnote_pr.num_start, setup.endnote_pr.num_start),
        (Some(100_000), Some(section::MAX_NOTE_START), Some(1))
    );
    let edges = setup.page_borders.unwrap();
    for (edge, expected) in [(edges.outer[0], (6., 0.)), (edges.outer[3], (0.25, 31.))] {
        let edge = edge.unwrap();
        assert_eq!((edge.metrics.width, edge.metrics.space), expected);
    }
}

#[test]
fn setup_supports_valid_sizes_and_refuses_margins_on_very_small_stock() {
    let mut file = page("Single word");
    command(
        &mut file,
        "layout.pageSetup",
        section_args(|s| {
            s["pageW"] = json!(560);
            s["pageH"] = json!(840);
            s["marginLeft"] = json!(51);
            s["columns"]["count"] = json!(2);
        }),
    );
    let configured = sect(&file);
    assert_eq!((configured.page_w, configured.page_h, configured.margin_left, configured.columns.count), (560., 840., 51., 2));
    for (margin, gutter) in [(1., 0.), (0., 1.), (0., 0.)] {
        let tiny = section_args(|s| {
            for (key, value) in [
                ("pageW", 9.25),
                ("pageH", 21.5),
                ("marginTop", margin),
                ("marginBottom", margin),
                ("marginLeft", margin),
                ("marginRight", margin),
                ("gutter", gutter),
            ] {
                s[key] = json!(value);
            }
        });
        if margin == 0. && gutter == 0. {
            command(&mut file, "layout.pageSetup", tiny);
            assert_eq!((sect(&file).page_w, sect(&file).page_h), (9.25, 21.5));
        } else {
            denied(&mut file, "layout.pageSetup", tiny);
        }
    }
}

#[test]
fn wide_pages_cap_column_counts_and_single_custom_widths_become_equal_columns() {
    let mut file = page("Columns");
    command(
        &mut file,
        "layout.pageSetup",
        section_args(|p| {
            p["pageW"] = json!(50_000.);
            p["pageH"] = json!(800.);
            p["landscape"] = json!(false);
            p["columns"]["count"] = json!(5);
            p["columns"]["widths"] = json!(vec![[1., 50_000.]; 37]);
        }),
    );
    let config = sect(&file);
    assert_eq!((config.page_w, config.landscape, config.columns.count), (1584., true, 12));
    assert_eq!(config.columns.widths.len(), config.columns.count as usize);
    assert!(config.columns.widths.iter().all(|&(w, gap)| w >= 18. && (0. ..=300.).contains(&gap)));
    command(&mut file, "layout.pageSetup", section_args(|p| p["columns"]["widths"] = json!([[190., 0.]])));
    assert!(sect(&file).columns.widths.is_empty());
}

#[test]
fn exact_vertical_margins_survive_saved_settings_and_change_orientation_as_sizes() {
    let mut file = page("Page");
    file.doc.last_section.margin_top = -52.;
    file.doc.last_section.margin_bottom = -49.;
    let mut serialized = command(&mut file, "layout.pageSetup", json!({}));
    serialized["marginLeft"] = json!(61.);
    command(&mut file, "layout.pageSetup", json!({"section":serialized}));
    let start = sect(&file);
    assert_eq!((start.margin_top, start.margin_bottom, start.margin_left), (-52., -49., 61.));
    denied(
        &mut file,
        "layout.pageSetup",
        section_args(|p| {
            p["pageH"] = json!(110.);
            p["marginTop"] = json!(-49.);
            p["marginBottom"] = json!(-45.);
        }),
    );
    command(&mut file, "layout.margins", json!({"left":86}));
    assert_eq!((sect(&file).margin_top, sect(&file).margin_bottom, sect(&file).margin_left), (-52., -49., 86.));
    command(&mut file, "layout.margins", json!({"top":-26}));
    assert_eq!(sect(&file).margin_top, 0.);
    assert_eq!(sect(&file).margin_bottom, -49.);
    file.doc.last_section.margin_top = -52.;
    command(&mut file, "layout.orientation", json!({"value":"landscape"}));
    let next = sect(&file);
    let mut vertical_edges = [next.margin_left, next.margin_right];
    vertical_edges.sort_by(f32::total_cmp);
    assert_eq!(vertical_edges, [49., 52.]);
}

#[test]
fn text_direction_rotates_the_active_cell_or_section_in_one_undo_step() {
    let mut file = page("Landscape page");
    command(&mut file, "layout.textDirection", json!({"value":"down"}));
    assert_eq!(text_direction_at(&file), TextDirection::Down);
    simple(&mut file, "layout.textDirection");
    assert_eq!(sect(&file).text_direction, TextDirection::Up);
    simple(&mut file, "edit.undo");
    assert_eq!(sect(&file).text_direction, TextDirection::Down);
    denied(&mut file, "layout.textDirection", json!({"value":"diagonal"}));
    command(&mut file, "insert.table", json!({"rows":1,"cols":2}));
    assert!(file.sel.drag.end.path.cell().is_some());
    command(&mut file, "layout.textDirection", json!({"value":"btLr"}));
    assert_eq!((text_direction_at(&file), sect(&file).text_direction), (TextDirection::Up, TextDirection::Down));
}

#[test]
fn recognizers_track_recognized_margin_and_column_presets() {
    let mut file = page("Gutter");
    for (name, _) in MARGIN_PRESETS {
        command(&mut file, "layout.margins", json!({"preset":name}));
        assert_eq!(margins_preset_at(&file), Some(name));
    }
    command(&mut file, "layout.margins", json!({"left":82}));
    assert_eq!(margins_preset_at(&file), None);
    for (id, args) in [
        ("one", json!({"count":1})),
        ("right", json!({"preset":"right"})),
        ("left", json!({"preset":"left"})),
        ("two", json!({"count":2})),
        ("three", json!({"count":3})),
    ] {
        command(&mut file, "layout.columns", args);
        assert_eq!(columns_preset_at(&file), Some(id));
    }
    command(&mut file, "layout.columns", json!({"count":4}));
    assert_eq!(columns_preset_at(&file), None);
}

fn range(file: &mut Session, begin: (usize, usize), end: (usize, usize)) {
    file.sel = Selection::new(Pos::body(begin.0, begin.1), Pos::body(end.0, end.1));
}

fn layout_break(file: &mut Session, kind: &str) {
    command(file, "layout.break", json!({"kind":kind}));
}

fn paragraphs(doc: &Document) -> Vec<String> {
    doc.body.iter().filter_map(|block| block.as_para()).map(|para| para.plain_text()).collect()
}

#[test]
fn continuous_break_keeps_selection_and_survives_docx_reopen() {
    for (before, selection, expected) in [
        ("Lead\nFollowing", ((0, 0), (0, 4)), vec!["", "Lead", "Following"]),
        ("Part alpha\nEnding", ((0, 10), (0, 5)), vec!["Part ", "alpha", "Ending"]),
    ] {
        let mut file = page(before);
        range(&mut file, selection.0, selection.1);
        let saved = (file.selected_text(), file.sel.drag.start > file.sel.drag.end);
        layout_break(&mut file, "continuous");
        assert_eq!((file.selected_text(), file.sel.drag.start > file.sel.drag.end), saved);
        assert_eq!(file.doc.sections().len(), 2);
        assert_eq!(paragraphs(&file.doc), expected);
    }
    let mut file = page("Foreword\nDetail");
    file.sel = Selection::caret(Pos::body(0, "Foreword".len()));
    layout_break(&mut file, "continuous");
    let bytes = docx::write(&file.doc).unwrap();
    let restored = docx::read(&bytes).unwrap();
    assert_eq!(restored.sections().len(), 2);
    assert_eq!(restored.last_section.start, SectionStart::Continuous);
    let mut reopened = Session::new(restored);
    let layout = reopened.layout();
    assert_eq!(layout.pages.len(), 1);
    let mut text: Vec<_> = layout.pages[0]
        .items
        .iter()
        .filter_map(|item| {
            let Placed::Lines { path, y, story: StoryRef::Body, .. } = item else { return None };
            let words = reopened.doc.para(StoryRef::Body, path)?.plain_text();
            (!words.is_empty()).then_some((*y, words))
        })
        .collect();
    text.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(text.into_iter().map(|(_, t)| t).collect::<Vec<_>>(), ["Foreword", "Detail"]);
}

#[test]
fn custom_columns_validate_widths_follow_scope_and_undo_cleanly() {
    let mut file = page("Body\nMore");
    let room = sect(&file).text_width();
    command(&mut file, "layout.columns", json!({"widths":[[146,25],[room-171.,0]],"separator":true}));
    let custom = sect(&file).columns;
    assert_eq!((custom.count, custom.widths.len(), custom.separator), (2, 2, true));
    assert_eq!(custom.widths[0], (146., 25.));
    simple(&mut file, "edit.undo");
    assert_eq!(sect(&file).columns, Columns::default());
    for widths in
        [json!([[room, 25], [80, 0]]), json!([[8, 0], [80, 0]]), json!(vec![[35, 0]; 13]), json!("wrong type"), json!([[1e300, 25], [150, 0]])]
    {
        denied(&mut file, "layout.columns", json!({"widths":widths}));
    }
    file.sel = Selection::caret(Pos::body(0, 4));
    layout_break(&mut file, "nextPage");
    command(&mut file, "layout.columns", json!({"count":3,"apply":"document"}));
    assert_eq!(counts(&file), [3, 3]);
    let mut file = page("Part A\nPart B");
    simple(&mut file, "caret.docEnd");
    command(&mut file, "layout.columns", json!({"count":2,"apply":"forward"}));
    assert_eq!(counts(&file), [1, 2]);
    assert_eq!(file.doc.last_section.start, SectionStart::Continuous);
    denied(&mut file, "layout.columns", json!({"count":2,"apply":"alien"}));
}

fn counts(file: &Session) -> Vec<u32> {
    file.doc.sections().iter().map(|(_, setup)| setup.columns.count).collect()
}

#[test]
fn selected_columns_split_at_both_sides_and_reuse_an_existing_section() {
    const TEXT: &str = "Intro\nStart\nred blue gold\nLast\nEnd";
    let mut whole = page(TEXT);
    range(&mut whole, (2, 0), (3, 0));
    let selected = whole.selected_text();
    command(&mut whole, "layout.columns", json!({"count":2}));
    assert_eq!(counts(&whole), [1, 2, 1]);
    assert_eq!(paragraphs(&whole.doc), TEXT.lines().collect::<Vec<_>>());
    assert_eq!(whole.selected_text(), selected);
    assert!(whole.doc.sections().iter().skip(1).all(|(_, setup)| setup.start == SectionStart::Continuous));
    for (end, n) in [((2, "red blue gold".len()), 3), ((3, 0), 2)] {
        range(&mut whole, (2, 0), end);
        let selected = whole.selected_text();
        let result = command(&mut whole, "layout.columns", json!({"count":n}));
        assert_eq!(counts(&whole), [1, n, 1]);
        assert_eq!(whole.selected_text(), selected);
        assert_eq!(result["columns"]["count"], n);
    }
    let mut clean = page(TEXT);
    range(&mut clean, (2, 0), (3, 0));
    command(&mut clean, "layout.columns", json!({"count":2}));
    simple(&mut clean, "edit.undo");
    assert_eq!(paragraphs(&clean.doc), TEXT.lines().collect::<Vec<_>>());
    assert_eq!(counts(&clean), [1]);
    for (selection, expected, widths) in [
        (((2, 8), (2, 4)), vec!["Intro", "Start", "red ", "blue", " gold", "Last", "End"], vec![1, 2, 1]),
        (((0, 0), (1, 0)), TEXT.lines().collect(), vec![2, 1]),
        (((4, 0), (4, 3)), TEXT.lines().collect(), vec![1, 2]),
    ] {
        let mut file = page(TEXT);
        range(&mut file, selection.0, selection.1);
        let selected = (file.selected_text(), file.sel.drag.end < file.sel.drag.start);
        command(&mut file, "layout.columns", json!({"count":2}));
        assert_eq!((file.selected_text(), file.sel.drag.end < file.sel.drag.start), selected);
        assert_eq!(paragraphs(&file.doc), expected);
        assert_eq!(counts(&file), widths);
    }
    let mut file = page(TEXT);
    simple(&mut file, "select.all");
    command(&mut file, "layout.columns", json!({"count":2}));
    assert_eq!(counts(&file), [2]);
    assert_eq!(paragraphs(&file.doc), TEXT.lines().collect::<Vec<_>>());
    simple(&mut file, "caret.docStart");
    denied(&mut file, "layout.columns", json!({"count":3,"apply":"selection"}));
}

#[test]
fn line_number_options_keep_the_restart_value_until_disabled() {
    let mut file = page("Alpha\nBeta");
    command(&mut file, "layout.lineNumbers", json!({"value":"restartSection","start":7,"countBy":3,"distance":15}));
    let settings = sect(&file).line_numbers.unwrap();
    assert_eq!((settings.start, settings.count_by, settings.distance, settings.restart), (7, 3, 15., LineNumberRestart::Section));
    command(&mut file, "layout.lineNumbers", json!({"countBy":1e9,"start":-8}));
    let settings = sect(&file).line_numbers.unwrap();
    assert_eq!((settings.start, settings.count_by, settings.restart), (7, 100, LineNumberRestart::Section));
    command(&mut file, "layout.lineNumbers", json!({"value":"none"}));
    assert!(sect(&file).line_numbers.is_none());
    denied(&mut file, "layout.lineNumbers", json!({"value":"random"}));
}

#[test]
fn manual_hyphenation_candidates_use_valid_character_offsets() {
    let mut file = page(&"First interoperability dramatically changed characteristics and responsibilities. ".repeat(10));
    let options = command(&mut file, "layout.hyphenation", json!({"zone":32,"caps":false,"limit":2}));
    assert_eq!(options, json!({"value":false,"zone":32.,"caps":false,"limit":2}));
    simple(&mut file, "layout.hyphenation");
    assert!(file.doc.settings.auto_hyphenation);
    command(&mut file, "layout.hyphenation", json!({"value":false}));
    // A discretionary split needs a word wider than the previous line's
    // remaining room, and a prefix short enough to fit. Probe a bounded set
    // of line widths so this fixture is independent of host font metrics.
    let found = (70..=224).step_by(7).any(|width| {
        command(
            &mut file,
            "layout.pageSetup",
            section_args(|p| {
                p["pageW"] = json!(width);
                p["marginLeft"] = json!(0);
                p["marginRight"] = json!(0);
            }),
        );
        command(&mut file, "layout.manualHyphenation", json!({}))["done"] != true
    });
    assert!(found, "no line width produced an eligible discretionary split");
    let mut from = Value::Null;
    let mut inserted = 0;
    for _ in 0..5 {
        let result = command(&mut file, "layout.manualHyphenation", json!({"from":from}));
        if result["done"] == true {
            break;
        }
        let points = result["points"].as_array().unwrap();
        assert!(points.contains(&result["suggest"]));
        let word = result["word"].as_str().unwrap();
        let mut position = crate::cmd::parse_pos(&result["pos"]).unwrap();
        let relative = result["suggest"].as_u64().unwrap() as usize;
        position.off += word.char_indices().nth(relative).unwrap().0;
        command(&mut file, "caret.set", json!({"pos":position}));
        simple(&mut file, "text.optionalHyphen");
        position.off += word.len();
        from = json!(position);
        inserted += 1;
    }
    assert!(inserted > 0);
    assert_eq!(file.doc.plain_text(StoryRef::Body).matches('\u{ad}').count(), inserted);
    assert_eq!(command(&mut file, "layout.manualHyphenation", json!({"from":{"block":999,"off":0}}))["done"], true);
}

#[test]
fn page_number_format_preserves_an_omitted_start_and_clears_an_explicit_null() {
    let mut file = page("Package");
    let steps = [
        (json!({"format":"upperRoman","start":6}), NumFormat::UpperRoman, Some(6)),
        (json!({"format":"lowerLetter"}), NumFormat::LowerLetter, Some(6)),
        (json!({"start":null}), NumFormat::LowerLetter, None),
        (json!({"format":"decimal","start":1}), NumFormat::Decimal, Some(1)),
    ];
    for (params, format, start) in steps {
        let result = command(&mut file, "layout.pageNumberFormat", params);
        let setup = sect(&file);
        assert_eq!((setup.page_num_format, setup.page_num_start), (format, start));
        if format == NumFormat::Decimal {
            assert_eq!(result["pageNumFormat"], "decimal");
            assert_eq!(result["pageNumStart"], 1);
        }
    }
}

fn two_sections() -> Session {
    let mut file = page("Introduction\nChapter");
    file.sel = Selection::caret(Pos::body(0, "Introduction".len()));
    layout_break(&mut file, "nextPage");
    file
}

#[test]
fn one_margin_across_sections_preserves_other_edges_and_mirroring() {
    let mut file = two_sections();
    file.doc.section_mut(0).margin_left = 43.;
    file.doc.last_section.margin_left = 81.;
    let left_edges = |file: &Session| [file.doc.sections()[0].1.margin_left, file.doc.last_section.margin_left];
    file.sel = Selection::new(file.doc.end_of(StoryRef::Body), Pos::body(0, 0));
    assert_eq!(page_setup_range(&file), 0..=1);
    command(&mut file, "layout.margins", json!({"top":54}));
    assert!(file.doc.sections().iter().all(|(_, s)| s.margin_top == 54.));
    assert_eq!(left_edges(&file), [43., 81.]);
    simple(&mut file, "edit.undo");
    assert_eq!(left_edges(&file), [43., 81.]);
    assert!(file.doc.sections().iter().all(|(_, s)| s.margin_top == 72.));

    file.sel = Selection::caret(Pos::body(0, 0));
    assert_eq!(page_setup_range(&file), 0..=0);
    command(&mut file, "layout.margins", json!({"mirror":true}));
    assert!(file.doc.settings.mirror_margins);
    assert_eq!(left_edges(&file), [43., 81.]);
    command(&mut file, "layout.margins", json!({"preset":"narrow","apply":"document"}));
    assert_eq!(left_edges(&file), [36., 36.]);
    assert!(file.doc.settings.mirror_margins);
    assert_eq!(margins_preset_at(&file), Some("narrow"));
    command(&mut file, "layout.margins", json!({"mirror":false}));
    assert!(!file.doc.settings.mirror_margins);
    assert_eq!(left_edges(&file), [36., 36.]);
}

#[test]
fn paper_size_applies_to_document_and_preserves_each_orientation_and_code_when_possible() {
    let mut file = two_sections();
    file.doc.last_section.paper_code = Some(44);
    file.sel = Selection::caret(file.doc.end_of(StoryRef::Body));
    command(&mut file, "layout.orientation", json!({"value":"landscape"}));
    command(&mut file, "layout.size", json!({"name":"Letter"}));
    assert_eq!(file.doc.last_section.paper_code, Some(44));
    command(&mut file, "layout.size", json!({"name":"Long Bond","apply":"document"}));
    let sizes = |file: &Session| file.doc.sections().into_iter().map(|(_, s)| (s.page_w, s.page_h, s.landscape)).collect::<Vec<_>>();
    assert_eq!(sizes(&file), [(612., 936., false), (936., 612., true)]);
    assert_eq!(file.doc.last_section.paper_code, None);
    let saved = docx::write(&file.doc).unwrap();
    let reopened = Session::new(docx::read(&saved).unwrap());
    assert_eq!(sizes(&reopened), sizes(&file));
    assert_eq!(reopened.doc.last_section.paper_code, None);

    command(&mut file, "layout.size", json!({"width":701.5,"height":510.25,"landscape":true,"apply":"document"}));
    assert_eq!(sizes(&file), [(701.5, 510.25, true); 2]);
    simple(&mut file, "edit.undo");
    assert_eq!(sizes(&file), [(612., 936., false), (936., 612., true)]);
    command(&mut file, "layout.orientation", json!({"value":"portrait","apply":"document"}));
    assert_eq!(sizes(&file), [(612., 936., false); 2]);
}

#[test]
fn whole_document_includes_empty_final_section_after_a_terminal_break() {
    let mut file = page("Introduction");
    let path = Pos::body(0, 0).paragraph.path;
    file.doc.para_mut(StoryRef::Body, &path).unwrap().section = Some(Box::default());
    assert_eq!(file.doc.sections().len(), 2);
    command(&mut file, "layout.size", json!({"name":"Long Bond","apply":"document"}));
    assert!(file.doc.sections().iter().all(|(_, section)| section.page_h == 936.));
}

#[test]
fn document_edits_roll_back_if_a_later_section_rejects_the_change() {
    let mut file = two_sections();
    file.doc.last_section.margin_left = 250.;
    file.doc.last_section.margin_top = 295.;
    file.sel = Selection::caret(Pos::body(0, 0));
    denied(&mut file, "layout.margins", json!({"right":350.,"mirror":true,"apply":"document"}));
    denied(&mut file, "layout.size", json!({"width":345.,"height":400.,"landscape":true,"apply":"document"}));
}

fn edit_ornament(file: &mut Session, footer: bool, index: usize) {
    command(file, if footer { "insert.editFooter" } else { "insert.editHeader" }, json!({"page":index}));
}

fn ornament(file: &mut Session, footer: bool, text: &str) {
    edit_ornament(file, footer, 0);
    command(file, "text.insert", json!({"text":text}));
    simple(file, "insert.closeHeader");
}

fn page_numbering(file: &mut Session, format: &str, start: u32) {
    command(file, "layout.pageNumberFormat", json!({"format":format,"start":start}));
}

fn numbering(doc: &Document) -> Vec<(NumFormat, Option<u32>)> {
    doc.sections().iter().map(|(_, s)| (s.page_num_format, s.page_num_start)).collect()
}

#[test]
fn active_page_controls_section_edits_with_a_shared_header_or_footer() {
    for (active_page, expect_landscape) in [(0, [true, false]), (1, [false, true])] {
        let mut file = two_sections();
        let body = Selection::caret(file.doc.end_of(StoryRef::Body));
        file.sel = body.clone();
        ornament(&mut file, true, "Shared dispatch");
        assert_eq!(file.sel, body);
        edit_ornament(&mut file, true, 1);
        assert_eq!(section_index_of_focus(&file), 1);
        simple(&mut file, "insert.closeHeader");
        edit_ornament(&mut file, true, active_page);
        assert_eq!(section_index_of_focus(&file), active_page);
        command(&mut file, "layout.orientation", json!({"value":"landscape"}));
        command(&mut file, "layout.size", json!({"name":"A5"}));
        let sections = file.doc.sections();
        let a5 = units::PAPER_SIZES.iter().find(|(name, _, _)| *name == "A5").unwrap();
        let landscape = (a5.1.max(a5.2), a5.1.min(a5.2));
        for (i, (_, props)) in sections.iter().enumerate() {
            assert_eq!(props.landscape, expect_landscape[i]);
            assert_eq!((props.page_w, props.page_h) == landscape, i == active_page);
        }
    }
}

#[test]
fn changing_inherited_footer_margins_keeps_other_edges_and_section_order() {
    let mut file = two_sections();
    command(&mut file, "layout.margins", json!({"top":107}));
    ornament(&mut file, true, "Shared footer");
    edit_ornament(&mut file, true, 1);
    command(&mut file, "layout.margins", json!({"left":88}));
    let sections = file.doc.sections();
    assert_eq!(sections[0].1.margin_left, SectionProps::default().margin_left);
    assert_eq!((sections[1].1.margin_top, sections[1].1.margin_left), (107., 88.));
}

#[test]
fn page_field_in_a_shared_footer_preserves_existing_text_from_header_or_footer_edits() {
    for editing_footer in [false, true] {
        let mut file = two_sections();
        ornament(&mut file, false, "Letterhead");
        ornament(&mut file, true, "Dispatch office");
        edit_ornament(&mut file, editing_footer, 1);
        assert_eq!(section_index_of_focus(&file), 1);
        command(&mut file, "insert.pageNumber", json!({"position":"bottom","align":"right"}));
        let sections = file.doc.sections();
        let id = sections[0].1.footers.default.unwrap();
        assert_eq!(sections[1].1.footers.default, None);
        let story = StoryRef::part(id);
        assert!(file.doc.plain_text(story).contains("Dispatch office"));
        assert!(file.doc.any_paragraph(story, |p| p.objects.iter().any(|object| {
            let (InlineObject::Field { instr, .. } | InlineObject::FieldStart { instr, .. }) = object else { return false };
            instr.split_whitespace().next().is_some_and(|op| op.eq_ignore_ascii_case("PAGE"))
        })));
        let layout = file.layout();
        assert_eq!(layout.pages[0].footer_story, Some(id));
        assert_eq!(layout.pages[1].footer_story, Some(id));
    }
}

#[test]
fn invalid_page_index_keeps_the_active_section_and_caret() {
    let mut file = two_sections();
    ornament(&mut file, true, "Shared footer");
    edit_ornament(&mut file, true, 1);
    for bad_page in [json!(32768), json!(u64::MAX)] {
        denied(&mut file, "insert.createFooter", json!({"page":bad_page}));
        assert_eq!(section_index_of_focus(&file), 1);
    }
    page_numbering(&mut file, "lowerRoman", 13);
    assert_eq!(numbering(&file.doc), [(NumFormat::Decimal, None), (NumFormat::LowerRoman, Some(13))]);
    assert_eq!(file.layout().pages[1].number, 13);
}

#[test]
fn preview_and_coordinate_navigation_use_the_section_of_a_linked_footer() {
    let mut file = two_sections();
    edit_ornament(&mut file, true, 0);
    command(&mut file, "insert.pageNumber", json!({"position":"bottom"}));
    assert_eq!(file.header_footer.position.section(), Some(0));
    let focus = file.sel.drag.end.clone();
    let layout = file.layout();
    let point = layout.caret_on(&focus, 1).expect("shared footer has a caret on page two");
    let story = match file.sel.drag.end.story {
        StoryRef(Some(id)) => format!("part:{id}"),
        StoryRef::Body => panic!("expected footer"),
    };
    command(&mut file, "caret.set", json!({"page":1,"x":point.x,"y":point.top+point.height/2.,"story":story}));
    assert_eq!(file.header_footer.position.section(), Some(1));
    assert_eq!(section_index_of_focus(&file), 1);
    let saved = numbering(&file.doc);
    let (preview, _, display) = file.preview_layout("layout.pageNumberFormat", &json!({"format":"lowerRoman","start":8})).unwrap();
    assert_eq!(numbering(&preview), [(NumFormat::Decimal, None), (NumFormat::LowerRoman, Some(8))]);
    assert_eq!(numbering(&file.doc), saved);
    let footer: String = display.pages[1]
        .footer
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { para, .. } => Some(para.shown.iter().map(|(_, text, _)| text.as_str())),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(footer.contains("viii"), "{footer}");
    page_numbering(&mut file, "lowerRoman", 5);
    assert_eq!(numbering(&file.doc), [(NumFormat::Decimal, None), (NumFormat::LowerRoman, Some(5))]);
}

fn lines(count: usize) -> String {
    (0..count).map(|i| format!("Line {i}")).collect::<Vec<_>>().join("\n")
}

fn shared_footer_near_page_limit() -> Session {
    let (mut fits, mut spills) = (0, 96);
    while spills - fits > 1 {
        let middle = (spills + fits) / 2;
        let mut probe = page(&lines(middle));
        ornament(&mut probe, true, "Shared");
        if probe.layout().pages.len() == 1 {
            fits = middle;
        } else {
            spills = middle;
        }
    }
    let count = fits.checked_sub(2).expect("font fits several lines");
    let mut file = page(&lines(count));
    simple(&mut file, "caret.docEnd");
    layout_break(&mut file, "nextPage");
    command(&mut file, "text.insert", json!({"text":"Following section"}));
    ornament(&mut file, true, "Shared");
    let pages: Vec<_> = file.layout().pages.iter().map(|page| page.section).collect();
    assert_eq!(pages, [0, 1]);

    edit_ornament(&mut file, true, 1);
    for index in 0..8 {
        simple(&mut file, "text.newParagraph");
        command(&mut file, "text.insert", json!({"text":format!("Supplement {index}")}));
    }
    let pages: Vec<_> = file.layout().pages.iter().map(|page| page.section).collect();
    assert!(pages.len() >= 3);
    assert_eq!(pages[..3], [0, 0, 1]);
    assert_eq!(section_index_of_focus(&file), 1);
    file
}

#[test]
fn footer_repagination_preserves_the_edit_target_and_live_window_state() {
    let mut file = shared_footer_near_page_limit();
    page_numbering(&mut file, "lowerRoman", 10);
    assert_eq!(numbering(&file.doc), [(NumFormat::Decimal, None), (NumFormat::LowerRoman, Some(10))]);

    let state = file.take_view();
    file.put_view(state);
    assert_eq!(section_index_of_focus(&file), 1);

    let state = file.take_view();
    command(&mut file, "select.text", json!({"text":"Line 0"}));
    simple(&mut file, "format.bold");
    file.put_view(state);
    assert_eq!(section_index_of_focus(&file), 1);

    let state = file.take_view();
    simple(&mut file, "caret.docEnd");
    layout_break(&mut file, "nextPage");
    command(&mut file, "text.insert", json!({"text":"Third section"}));
    file.put_view(state);
    assert_eq!(file.header_footer.position.section(), None);
    let _ = file.layout();
    assert_eq!(section_index_of_focus(&file), 0);
}

#[test]
fn removing_a_section_clears_the_stored_footer_section_without_clamping() {
    let mut file = page("Heading\nChapter\nAppendix");
    for phrase in ["Heading", "Chapter"] {
        command(&mut file, "select.text", json!({"text":phrase}));
        simple(&mut file, "caret.end");
        layout_break(&mut file, "nextPage");
    }
    ornament(&mut file, true, "Shared");
    simple(&mut file, "caret.docStart");
    edit_ornament(&mut file, true, 2);
    assert_eq!(section_index_of_focus(&file), 2);
    let saved = file.take_view();
    simple(&mut file, "select.all");
    command(&mut file, "text.insert", json!({"text":"Replacement"}));
    layout_break(&mut file, "nextPage");
    command(&mut file, "text.insert", json!({"text":"Second section"}));
    file.put_view(saved);
    assert_eq!(file.header_footer.position.section(), None);
    assert_eq!(section_index_of_focus(&file), 0);
    let _ = file.layout();
    assert_eq!(section_index_of_focus(&file), 0);
}

#[test]
fn page_boundaries_isolate_a_page_without_adding_pages() {
    let mut file = page("");
    for text in ["First", "Second", "Third", "Fourth"] {
        if text != "First" {
            simple(&mut file, "insert.pageBreak");
        }
        command(&mut file, "text.insert", json!({"text": text}));
    }

    for before_page in [2, 3] {
        command(&mut file, "layout.break", json!({"beforePage": before_page}));
        assert_eq!(file.layout().pages.len(), 4);
    }
    let layout = file.layout();
    assert_eq!(layout.pages.iter().map(|page| page.section).collect::<Vec<_>>(), [0, 0, 1, 2]);

    simple(&mut file, "edit.undo");
    assert_eq!(file.doc.sections().len(), 2);
    assert_eq!(file.layout().pages.len(), 4);
}

#[test]
fn removing_a_section_break_merges_into_preceding_section_and_undoes() {
    let mut file = page("");
    for text in ["First", "Second", "Third", "Fourth"] {
        if text != "First" {
            simple(&mut file, "insert.pageBreak");
        }
        command(&mut file, "text.insert", json!({"text": text}));
    }

    for before_page in [2, 3] {
        command(&mut file, "layout.break", json!({"beforePage": before_page}));
    }
    // Select page 2 (Section 2, index 1) and make it landscape.
    let anchor = file.layout().page_body_start(2).unwrap();
    file.set_selection(Selection::caret(anchor));
    command(&mut file, "layout.orientation", json!({"value": "landscape"}));
    assert!(!file.doc.sections()[0].1.landscape);
    assert!(file.doc.sections()[1].1.landscape);
    assert!(!file.doc.sections()[2].1.landscape);

    assert!(file.run("layout.removeSectionBreak", &json!({"section": 0})).is_err());
    assert!(file.run("layout.removeSectionBreak", &json!({"section": 9})).is_err());

    // Remove Section 2 (index 1); pages merge into Section 1 and keep its portrait setup.
    command(&mut file, "layout.removeSectionBreak", json!({"section": 1}));
    assert_eq!(file.doc.sections().len(), 2);
    assert!(!file.doc.sections()[0].1.landscape);
    assert_eq!(file.layout().pages.iter().map(|p| p.section).collect::<Vec<_>>(), [0, 0, 0, 1]);

    // Undo restores Section 2 with its landscape orientation.
    simple(&mut file, "edit.undo");
    assert_eq!(file.doc.sections().len(), 3);
    assert!(file.doc.sections()[1].1.landscape);

    // Calling without "section" removes the active section (Section 2).
    command(&mut file, "layout.removeSectionBreak", json!({}));
    assert_eq!(file.doc.sections().len(), 2);
    assert!(!file.doc.sections()[0].1.landscape);
    assert!(file.run("layout.removeSectionBreak", &json!({})).is_err());
}
