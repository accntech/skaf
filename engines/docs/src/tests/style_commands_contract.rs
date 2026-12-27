use super::*;
use crate::CmdError;
use document::{CharProps, Document, ParaProps, props::Align};
use serde_json::Value;

fn edit(value: &str) -> Session {
    Session::new(Document::from_text(value))
}
fn action(edit: &mut Session, id: &str) -> Value {
    run(edit, id, json!({}))
}
fn apply(edit: &mut Session, id: &str) {
    run(edit, "styles.apply", json!({"style":id}));
}
fn params(edit: &mut Session, id: &str, args: Value, keywords: &[&str]) {
    let error = edit.run(id, &args).unwrap_err();
    assert!(matches!(error,CmdError::Params(ref m) if keywords.iter().all(|key|m.contains(key))), "{id} {error:?}");
}
fn modify(edit: &mut Session, args: Value) {
    run(edit, "styles.modify", args);
}

#[test]
fn styles_apply_by_display_name_with_undo_and_redo() {
    for (name, id) in [("Heading 1", "Heading1"), ("Heading 2", "Heading2")] {
        let mut edit = edit("Introduction");
        apply(&mut edit, name);
        assert_eq!(para_style(&edit, 0).as_deref(), Some(id));
        assert_eq!(edit.undo_label(), Some("Apply Style"));
        assert!(edit.dirty);
        action(&mut edit, "edit.undo");
        assert_eq!(para_style(&edit, 0), None);
        assert_eq!(text(&edit), "Introduction");
        action(&mut edit, "edit.redo");
        assert_eq!(para_style(&edit, 0).as_deref(), Some(id));
    }
}

#[test]
fn styles_apply_spans_paragraphs_and_character_styles_apply_within_the_selected_text() {
    let mut edit = edit("Find this token\nDescription\nNotes");
    run(&mut edit, "select.text", json!({"text":"this"}));
    apply(&mut edit, "Strong");
    let p = edit.doc.para_at(&Pos::body(0, 0)).unwrap();
    assert_eq!(p.props_of_char(6).style.as_deref(), Some("Strong"));
    assert_eq!(p.props_of_char(0).style, None);
    assert_eq!(p.props.style, None);
    action(&mut edit, "select.all");
    apply(&mut edit, "Quote");
    assert!((0..3).all(|i| para_style(&edit, i).as_deref() == Some("Quote")));
    action(&mut edit, "edit.undo");
    assert!((0..3).all(|i| para_style(&edit, i).is_none()));
}

#[test]
fn styles_pane_changes_are_idempotent_and_excluded_from_document_history() {
    let mut edit = edit("Introduction");
    let before = edit.undo_labels();
    assert_eq!(action(&mut edit, "view.stylesPaneDock")["dock"], "right");
    assert_eq!(action(&mut edit, "view.state")["stylesPaneDock"], "right");
    for dock in ["left", "float", "right", "left"] {
        assert_eq!(run(&mut edit, "view.stylesPaneDock", json!({"dock":dock})), json!({"dock":dock}));
        assert_eq!(action(&mut edit, "view.stylesPaneDock")["dock"], dock);
        assert_eq!(action(&mut edit, "view.state")["stylesPaneDock"], dock);
    }
    for value in [json!("top"), json!(7), Value::Null, json!(["left"]), json!("LEFT ")] {
        assert!(edit.run("view.stylesPaneDock", &json!({"dock":value})).is_err());
        assert_eq!(action(&mut edit, "view.stylesPaneDock")["dock"], "left");
    }
    assert!(!edit.view.styles_pane);
    for protection in [None, Some("readOnly".to_string())] {
        edit.doc.settings.protection = protection;
        edit.view.styles_pane = false;
        for _ in 0..2 {
            assert_eq!(action(&mut edit, "styles.apply"), json!({"pane":true}));
            assert!(edit.view.styles_pane);
        }
    }
    assert_eq!(edit.undo_labels(), before);
    assert!(!edit.dirty);
}

#[test]
fn invalid_style_names_preserve_content_styles_and_history() {
    let mut edit = edit("Introduction");
    let (before, steps) = (edit.doc.clone(), edit.undo_labels());
    for value in [json!(3), Value::Null, json!([]), json!({}), json!(""), json!("   "), json!(false)] {
        params(&mut edit, "styles.apply", json!({"style":value}), &[]);
    }
    assert!(edit.run("styles.apply", &json!({"style":"missing-style-example"})).is_err());
    assert_eq!(edit.undo_labels(), steps);
    assert_eq!(edit.doc, before);
    assert_eq!(para_style(&edit, 0), None);
    assert!(!edit.can_redo());
}

#[test]
fn property_commands_reject_unknown_fields_and_accept_existing_nulls() {
    let mut edit = s();
    let mark_bold = |s: &Session| s.doc.para_at(&Pos::body(0, 0)).unwrap().props_of_char(0).bold;
    let alignment = |s: &Session| s.doc.para_at(&Pos::body(0, 0)).unwrap().props.align;
    run(&mut edit, "format.set", json!({"props":{"bold":false}}));
    run(&mut edit, "para.set", json!({"props":{"align":"left"}}));
    assert_eq!((mark_bold(&edit), alignment(&edit)), (Some(false), Some(Align::Left)));
    for (command, args, key) in [
        ("format.set", json!({"props":{"bold":true,"unrecognized":3}}), "unrecognized"),
        ("para.set", json!({"props":{"align":"right","levle":2}}), "levle"),
        ("format.set", json!({}), "props"),
    ] {
        params(&mut edit, command, args, &[key]);
        assert_eq!((mark_bold(&edit), alignment(&edit)), (Some(false), Some(Align::Left)));
    }
    run(&mut edit, "format.set", json!({"props":{"bold":true}}));
    assert_eq!(mark_bold(&edit), Some(true));
    run(&mut edit, "format.set", json!({"props":{"bold":null}}));
    run(&mut edit, "para.set", json!({"props":{"align":null}}));
    assert_eq!((mark_bold(&edit), alignment(&edit)), (Some(true), Some(Align::Left)));
}

#[test]
fn style_property_updates_validate_every_group_before_mutating_any_group() {
    let mut edit = s();
    let previous = edit.doc.styles.clone();
    for args in [
        json!({"style":"Normal","chr":{"bold":true,"extra":4}}),
        json!({"style":"Normal","para":{"align":"center","extra":4}}),
        json!({"style":"Normal","chr":{"bold":true},"para":{"align":"center","extra":4}}),
    ] {
        params(&mut edit, "styles.modify", args, &["extra"]);
        assert_eq!(edit.doc.styles.get("Normal"), previous.get("Normal"));
    }
    for (cmd, args) in [
        ("table.newStyle", json!({"name":"Faulty","apply":false,"para":{"align":"center","extra":4}})),
        ("table.modifyStyle", json!({"style":"Table Grid","para":{"align":"center","extra":4}})),
    ] {
        params(&mut edit, cmd, args, &["extra"]);
        assert!(edit.doc.styles.find("Faulty").is_none());
        assert_eq!(edit.doc.styles.get("TableGrid"), previous.get("TableGrid"));
    }
    modify(&mut edit, json!({"style":"Normal","chr":{"bold":true},"para":{"align":"center"}}));
    let style = edit.doc.styles.get("Normal").unwrap();
    assert_eq!((style.chr.bold, style.para.align), (Some(true), Some(Align::Center)));
}

#[test]
fn generic_property_decoder_accepts_canonical_wire_names_and_null_values() {
    for (map, value) in [(json!({"bold":true}), Some(true)), (json!({"bold":null}), None), (json!({"bold":true,"ignored":null}), Some(true))] {
        let chars: CharProps = crate::p::props(&json!({"props":map}), "props").unwrap().unwrap();
        assert_eq!(chars.bold, value);
    }
    let result = crate::p::props::<CharProps>(&json!({"props":{"bold":true,"unexpected":3}}), "props");
    assert!(matches!(result,Err(CmdError::Params(m)) if m.contains("unexpected")));
    let para: ParaProps = crate::p::props(&json!({"props":{"autoSpaceDE":true,"autoSpaceDN":false}}), "props").unwrap().unwrap();
    assert_eq!((para.auto_space_de, para.auto_space_dn), (Some(true), Some(false)));
}

#[test]
fn nested_style_validation_reports_wire_paths_and_accepted_values() {
    let mut edit = s();
    let style = "Heading1";
    for (args, keys) in [
        (json!({"para":{"space_before":114,"page_break_before":true},"chr":{"size":34}}), vec![]),
        (json!({"chr":{"unknownKey":true}}), vec![]),
        (json!({"para":{"borders":{"Top":{"width":2.0}}}}), vec!["`para.borders`", "`Top`", "`top`"]),
        (json!({"para":{"borders":{"top":{"custom":2.0}}}}), vec!["`para.borders.top`", "`custom`", "`width`"]),
        (json!({"para":{"lineSpacing":{"Multiple":1.5}}}), vec!["`para.lineSpacing`", "`Multiple`", "expected `rule` or `value`"]),
        (json!({"chr":{"textEffects":{"fill":{"type":"gradient","stops":[{"pos":"bad"}]}}}}), vec!["`chr.textEffects.fill.stops[0].pos`"]),
    ] {
        let mut args = args;
        args["style"] = json!(style);
        params(&mut edit, "styles.modify", args, &keys);
        assert_ne!(edit.doc.styles.get(style).unwrap().chr.size, Some(34.));
    }
    modify(&mut edit, json!({"style":style,"para":{"spaceBefore":126.,"pageBreakBefore":true,"borders":{"top":{"width":1.75,"style":"single"}}}}));
    let para = &edit.doc.styles.get(style).unwrap().para;
    assert_eq!((para.space_before, para.page_break_before), (Some(126.), Some(true)));
    assert_eq!(para.borders.as_ref().unwrap().outer[0].unwrap().metrics.width, 1.75);
}

use document::{
    Rgb, TextColor,
    wordart::{GradStop, TextEffects, TextFill},
};

fn fill_args(chr: Value) -> Value {
    json!({"style":"Heading1","chr":chr})
}
fn chr_fields(effects: Value, positional: bool) -> Value {
    if positional { Value::Array([vec![Value::Null; 30], vec![effects]].concat()) } else { json!({"textEffects":effects}) }
}
fn payload(fill: Value, positional: bool) -> Value {
    if positional { json!([fill]) } else { json!({"fill":fill}) }
}
fn read_fill(edit: &Session) -> &TextFill {
    edit.doc.styles.get("Heading1").unwrap().chr.text_effects.as_ref().unwrap().fill.as_ref().unwrap()
}

#[test]
fn invalid_text_fill_fields_do_not_rename_or_partly_format_a_style() {
    let mut edit = s();
    let baseline = edit.doc.styles.get("Heading1").unwrap().clone();
    let stops = json!([{"pos":0,"color":"344B68"},{"pos":100,"color":"C08462","transparency":28}]);
    for (value, key) in [
        (json!({"type":"solid","color":"AB2455","extra":1}), "extra"),
        (json!({"type":"none","color":"AB2455"}), "color"),
        (json!({"type":"gradient","stops":stops,"color":"AB2455"}), "color"),
        (json!({"type":"gradient","stops":[{"pos":0,"color":"344B68","extra":1}]}), "extra"),
    ] {
        let mut args = fill_args(chr_fields(payload(value, false), false));
        args["name"] = json!("Replacement");
        args["para"] = json!({"spaceBefore":143});
        params(&mut edit, "styles.modify", args, &[key]);
        assert_eq!(edit.doc.styles.get("Heading1"), Some(&baseline));
    }
    for (value, expected) in [
        (json!({"type":"solid","color":"AB2455"}), TextFill::Flat(document::wordart::ColorOpacity { color: Rgb(171, 36, 85), transparency: 0. })),
        (
            json!({"type":"gradient","angle":47,"stops":stops}),
            TextFill::Gradient { angle: 47., stops: vec![GradStop::new(0., Rgb(52, 75, 104), 0.), GradStop::new(100., Rgb(192, 132, 98), 28.)] },
        ),
        (json!({"type":"none"}), TextFill::None),
    ] {
        modify(&mut edit, fill_args(chr_fields(payload(value, false), false)));
        assert_eq!(read_fill(&edit), &expected);
    }
}

#[test]
fn text_fills_validate_gradient_and_revision_data_in_named_and_positional_forms() {
    let mut edit = s();
    let invalid_stop = json!({"pos":0,"color":"364D53","extra":1});
    let mixed = json!([{"pos":0,"color":"364D53"},[100,"A98162",27]]);
    for chr_is_array in [false, true] {
        for effects_are_array in [false, true] {
            let prior = edit.doc.styles.get("Heading1").unwrap().clone();
            for invalid in [
                json!({"type":"solid","color":"AB2455","extra":1}),
                json!({"type":"gradient","stops":[invalid_stop]}),
                json!(["gradient", [invalid_stop], 50]),
            ] {
                let mut args = fill_args(chr_fields(payload(invalid, effects_are_array), chr_is_array));
                args["name"] = json!("Replacement");
                args["para"] = json!({"spaceBefore":152});
                params(&mut edit, "styles.modify", args, &["unknown field", "extra"]);
                assert_eq!(edit.doc.styles.get("Heading1"), Some(&prior));
            }
            for valid in [json!({"type":"gradient","stops":mixed,"angle":50}), json!(["gradient", mixed, 50])] {
                modify(&mut edit, fill_args(chr_fields(payload(valid, effects_are_array), chr_is_array)));
                assert!(
                    matches!(read_fill(&edit),TextFill::Gradient{angle,stops} if *angle==50. && stops.len()==2 && stops[1].ink.transparency==27.)
                );
            }
        }
    }
    let baseline = edit.doc.styles.get("Heading1").unwrap().clone();
    let previous = chr_fields(payload(json!({"type":"solid","color":"AB2455","extra":1}), true), true);
    params(&mut edit, "styles.modify", fill_args(json!({"fmtChange":{"rev":0,"old":previous}})), &["unknown field", "extra"]);
    assert_eq!(edit.doc.styles.get("Heading1"), Some(&baseline));
}

#[test]
fn text_fill_variant_tags_match_the_decoder_in_both_wire_notations() {
    let mut edit = s();
    let bad_stop = json!({"pos":0,"color":"364D53","extra":1});
    let prior = edit.doc.styles.get("Heading1").unwrap().clone();
    for invalid in [
        json!({"type":0,"extra":1}),
        json!({"type":1,"color":"765432","extra":1}),
        json!({"type":2,"stops":[{"pos":0,"color":"364D53"}],"extra":1}),
        json!({"type":2,"stops":[bad_stop]}),
        json!([2, [bad_stop], 52]),
    ] {
        let mut args = fill_args(chr_fields(payload(invalid, true), false));
        args["name"] = json!("Replacement");
        args["para"] = json!({"spaceBefore":152});
        params(&mut edit, "styles.modify", args, &["unknown field", "extra"]);
        assert_eq!(edit.doc.styles.get("Heading1"), Some(&prior));
    }
    let variants = [
        TextFill::None,
        TextFill::Flat(document::wordart::ColorOpacity { color: Rgb(118, 84, 50), transparency: 16. }),
        TextFill::Gradient { angle: 137., stops: vec![GradStop::new(0., Rgb(2, 4, 6), 8.), GradStop::new(100., Rgb(11, 13, 15), 17.)] },
    ];
    let stops = json!([{"pos":0,"color":"020406","transparency":8},[100,"0B0D0F",17]]);
    for (id, (value, array)) in variants.iter().zip([json!([0]), json!([1, "765432", 16]), json!([2, stops, 137])]).enumerate() {
        let effects = TextEffects { fill: Some(value.clone()), ..Default::default() };
        modify(&mut edit, fill_args(json!({"textEffects":serde_json::to_value(&effects).unwrap()})));
        assert_eq!(read_fill(&edit), value);
        let mut wire = serde_json::to_value(value).unwrap();
        wire["type"] = json!(id);
        for form in [wire.clone(), array] {
            modify(&mut edit, fill_args(chr_fields(payload(form, false), false)));
            assert_eq!(read_fill(&edit), value);
        }
        let unchanged = edit.doc.styles.get("Heading1").unwrap().clone();
        wire["extra"] = json!(9);
        params(&mut edit, "styles.modify", fill_args(chr_fields(payload(wire, false), false)), &["unknown field", "extra"]);
        assert_eq!(edit.doc.styles.get("Heading1"), Some(&unchanged));
    }
}

#[test]
fn style_text_colors_accept_hexdigits_auto_and_serialized_rgb() {
    let mut edit = s();
    let rgb = TextColor::explicit(Rgb(45, 66, 87));
    let amber = TextColor::explicit(Rgb(192, 68, 20));
    let current = |s: &Session| s.doc.styles.get("Heading1").unwrap().chr.color;
    for (wire, expected) in [
        (json!("2D4257"), rgb),
        (json!("auto"), TextColor::Auto),
        (json!("#2D4257"), rgb),
        (json!("Auto"), TextColor::Auto),
        (json!({"Rgb":[192,68,20]}), amber),
    ] {
        modify(&mut edit, fill_args(json!({"color":wire})));
        assert_eq!(current(&edit), Some(expected));
    }
    assert_eq!(edit.doc.styles.resolve_char(Some("Heading1"), &CharProps::default()).color, amber);
    for invalid in [json!("2D42"), json!("unknown!"), json!({"Rgb":"2D42"}), json!(9)] {
        params(&mut edit, "styles.modify", fill_args(json!({"color":invalid})), &[]);
        assert_eq!(current(&edit), Some(amber));
    }
    modify(&mut edit, fill_args(json!({"color":{"Rgb":"2D4257"}})));
    assert_eq!(current(&edit), Some(rgb));
}

#[test]
fn undo_snapshots_share_styles_and_numbering_until_a_mutation() {
    let mut edit = edit("One record per department.");
    let sheet = Arc::clone(&edit.doc.styles);
    let lists = Arc::clone(&edit.doc.numbering);
    for word in ["Record", "Note", "Entry", "Response", "Addendum"] {
        run(&mut edit, "text.insert", json!({"text":format!("{word} ")}));
        action(&mut edit, "caret.left");
    }
    assert_eq!(edit.undo_depth(), 5);
    assert!(Arc::strong_count(&sheet) >= 7 && Arc::strong_count(&lists) >= 7);
    assert!(Arc::ptr_eq(&sheet, &edit.doc.styles) && Arc::ptr_eq(&lists, &edit.doc.numbering));
    modify(&mut edit, json!({"style":"Normal","chr":{"bold":true}}));
    assert_ne!(sheet, edit.doc.styles);
    assert!(!Arc::ptr_eq(&sheet, &edit.doc.styles));
    action(&mut edit, "edit.undo");
    assert!(Arc::ptr_eq(&sheet, &edit.doc.styles));
    action(&mut edit, "para.numbering");
    assert!(!Arc::ptr_eq(&lists, &edit.doc.numbering));
    assert!(edit.doc.numbering.nums.len() > lists.nums.len());
    action(&mut edit, "edit.undo");
    assert!(Arc::ptr_eq(&lists, &edit.doc.numbering));
}

#[test]
fn undo_eviction_keeps_recent_states_with_shared_resources_and_releases_stale_styles() {
    use crate::doc_state::MAX_UNDO;
    use std::collections::HashSet;
    let paragraphs: Vec<_> = (1..=200).map(|row| format!("Entry {row}: periodic inventory and status review.")).collect();
    let mut edit = edit(&paragraphs.join("\n"));
    let sheets = Arc::make_mut(&mut edit.doc.styles);
    let base = sheets.get("Normal").unwrap().clone();
    for i in 0..600 {
        sheets.upsert(document::Style {
            id: format!("Fixture{i}"),
            name: format!("Fixture {i}"),
            based_on: Some("Normal".into()),
            builtin: false,
            default: false,
            quick: false,
            ..base.clone()
        });
    }
    let lists = Arc::make_mut(&mut edit.doc.numbering);
    for _ in 0..60 {
        lists.add_list(document::ListKind::Legal);
    }
    let mut expired = None;
    let mut records = Vec::with_capacity(1000);
    for step in 0..1000 {
        if step % 100 == 50 {
            modify(&mut edit, json!({"style":"Normal","chr":{"size":11+step/100}}));
        } else {
            run(&mut edit, "text.insert", json!({"text":format!("r{step} ")}));
            action(&mut edit, "caret.left");
        }
        let style = Arc::downgrade(&edit.doc.styles);
        if step == 50 {
            expired = Some(style.clone());
        }
        if step == 149 + MAX_UNDO {
            assert!(expired.as_ref().unwrap().upgrade().is_some());
        }
        if step == 150 + MAX_UNDO {
            assert!(expired.as_ref().unwrap().upgrade().is_none());
        }
        records.push((text(&edit), style, Arc::downgrade(&edit.doc.numbering)));
    }
    assert_eq!(edit.undo_steps_so_far(), 1000);
    assert_eq!(edit.undo_depth(), MAX_UNDO);
    let mut used_styles = HashSet::new();
    let mut used_lists = HashSet::new();
    for (n, (plain, style, numbering)) in records.iter().rev().take(MAX_UNDO + 1).enumerate() {
        assert_eq!(&text(&edit), plain, "undo {n}");
        assert!(Arc::ptr_eq(&edit.doc.styles, &style.upgrade().unwrap()), "undo {n}");
        assert!(Arc::ptr_eq(&edit.doc.numbering, &numbering.upgrade().unwrap()), "undo {n}");
        used_styles.insert(style.as_ptr());
        used_lists.insert(numbering.as_ptr());
        assert_eq!(edit.undo(), n < MAX_UNDO);
    }
    assert_eq!((used_styles.len(), used_lists.len()), (6, 1));
}

#[test]
fn paragraph_and_character_decoders_accept_normal_color_inputs_in_their_nested_fields() {
    let mut edit = edit("Article");
    let ink = Rgb(27, 37, 47);
    let line = |color: Value| json!({"style":"single","width":1,"color":color});
    modify(
        &mut edit,
        json!({
            "style":"Heading1",
            "chr":{"underlineColor":"1B252F","shading":"#1b252f","border":line(json!("1b252f"))},
            "para":{"shading":"1B252F","borders":{"bottom":line(json!("#1b252f"))}}
        }),
    );
    let style = edit.doc.styles.get("Heading1").unwrap();
    assert_eq!(
        [
            style.chr.underline_color,
            style.chr.shading,
            style.chr.border.unwrap().color,
            style.para.shading,
            style.para.borders.unwrap().outer[2].unwrap().color
        ],
        [Some(ink); 5]
    );
    let current = |edit: &Session| edit.doc.para_at(&Pos::body(0, 0)).unwrap().props.shading;
    for (value, expected) in [(json!("B00000"), Rgb(176, 0, 0)), (json!([2, 3, 4]), Rgb(2, 3, 4))] {
        run(&mut edit, "para.set", json!({"props":{"shading":value}}));
        assert_eq!(current(&edit), Some(expected));
    }
    for invalid in [json!("A0000"), json!("auto"), json!([1, 3]), json!([1, 2, 300]), json!(7)] {
        params(&mut edit, "para.set", json!({"props":{"shading":invalid}}), &[]);
        assert_eq!(current(&edit), Some(Rgb(2, 3, 4)));
    }
}

#[test]
fn point_indents_override_local_and_inherited_character_indents() {
    let mut edit = edit("Introduction\nDetails");
    let pos = Pos::body(0, 0);
    let para = edit.doc.para_mut(StoryRef::Body, &pos.path).unwrap();
    para.props.indent_first_chars = Some(4.);
    para.props.indent_first = Some(72.);
    let props = |s: &Session, i: usize| s.doc.para_at(&Pos::body(i, 0)).unwrap().props.clone();
    let resolved = |s: &Session, i: usize| s.doc.styles.resolve_para(&props(s, i));
    assert!((resolved(&edit, 0).indent_first - 72.).abs() > 1.);
    for row in 0..2 {
        run(&mut edit, "caret.set", json!({"pos":Pos::body(row,0)}));
        run(&mut edit, "para.set", json!({"props":{"indentFirst":72.}}));
        assert_eq!(props(&edit, row).indent_first, Some(72.));
        assert_eq!(props(&edit, row).indent_first_chars, (row == 0).then_some(0.));
        assert!((resolved(&edit, row).indent_first - 72.).abs() < 0.01);
    }
    modify(&mut edit, json!({"style":"Normal","para":{"indentLeftChars":2}}));
    run(&mut edit, "para.set", json!({"props":{},"onPage":{"left":34.}}));
    assert_eq!((props(&edit, 1).indent_left, props(&edit, 1).indent_left_chars), (Some(34.), Some(0.)));
    assert!((resolved(&edit, 1).indent_left - 34.).abs() < 0.01);
    run(&mut edit, "para.set", json!({"props":{"indentFirst":22.,"indentFirstChars":2}}));
    assert_eq!(props(&edit, 1).indent_first_chars, Some(2.));
}

#[test]
fn an_omitted_frame_lock_survives_geometry_changes_until_explicitly_released() {
    let mut edit = edit("Legend");
    let pos = Pos::body(0, 0);
    edit.doc.para_mut(StoryRef::Body, &pos.path).unwrap().props.frame =
        Some(document::props::TextFrame { anchor_lock: Some(true), ..Default::default() });
    run(&mut edit, "para.set", json!({"props":{"frame":{"x":35.,"y":75.,"w":105.}}}));
    let frame = edit.doc.para_at(&pos).unwrap().props.frame.as_ref().unwrap();
    assert_eq!((frame.horizontal.offset, frame.vertical.offset, frame.extent.w, frame.anchor_lock), (35., 75., Some(105.), Some(true)));
    run(&mut edit, "para.set", json!({"props":{"frame":{"x":58.,"anchorLock":false}}}));
    assert_eq!(edit.doc.para_at(&pos).unwrap().props.frame.as_ref().unwrap().anchor_lock, Some(false));
}

#[test]
fn matching_a_heading_absorbs_direct_formatting_and_keeps_its_outline_level() {
    let mut edit = edit("Scope\nTechnical details");
    apply(&mut edit, "Heading 2");
    run(&mut edit, "caret.set", json!({"pos":Pos::body(1,0)}));
    apply(&mut edit, "Normal");
    run(&mut edit, "select.text", json!({"text":"Technical details"}));
    run(&mut edit, "format.size", json!({"size":21}));
    action(&mut edit, "format.italic");
    run(&mut edit, "format.color", json!({"color":"C04414"}));
    action(&mut edit, "para.alignCenter");
    let before = edit.undo_depth();
    let normal_font = edit.doc.styles.resolve_char(Some("Normal"), &CharProps::default()).font;
    run(&mut edit, "styles.updateToMatch", json!({"style":"Heading2"}));
    let c = edit.doc.styles.resolve_char(Some("Heading2"), &CharProps::default());
    assert_eq!((c.size, c.italic, c.color, c.font), (21., true, TextColor::explicit(Rgb(192, 68, 20)), normal_font));
    let body = edit.doc.para_at(&Pos::body(1, 0)).unwrap();
    assert_eq!(body.props.style.as_deref(), Some("Heading2"));
    assert!(body.props_of_char(0).formatting().is_empty());
    assert_eq!(body.props.align, None);
    let assigned = edit.doc.styles.resolve_para(&body.props);
    assert_eq!((assigned.align, assigned.outline_level), (Align::Center, Some(1)));
    assert_eq!(edit.undo_depth(), before + 1);
    action(&mut edit, "edit.undo");
    assert_eq!(edit.doc.styles.resolve_char(Some("Heading2"), &CharProps::default()).size, 16.);
    assert_eq!(para_style(&edit, 1).as_deref(), Some("Normal"));
}

#[test]
fn style_application_is_disabled_for_protected_documents() {
    let mut edit = edit("Protected");
    edit.doc.settings.protection = Some("readOnly".into());
    let before = edit.undo_labels();
    assert!(matches!(edit.run("styles.apply", &json!({"style":"Heading 1"})), Err(CmdError::Disabled(_))));
    assert_eq!(para_style(&edit, 0), None);
    assert_eq!(edit.undo_labels(), before);
}

#[test]
fn styles_inspector_reports_and_clears_each_formatting_layer_independently() {
    let mut edit = edit("Introduction");
    action(&mut edit, "para.heading1");
    action(&mut edit, "select.all");
    run(&mut edit, "format.bold", json!({"value":true}));
    action(&mut edit, "para.alignCenter");
    let inspect = |edit: &mut Session| action(edit, "styles.inspect");
    let state = inspect(&mut edit);
    assert_eq!(state["paragraph"]["style"], "Heading1");
    assert_eq!(state["paragraph"]["styleName"], "Heading 1");
    assert!(state["paragraph"]["direct"].as_array().unwrap().iter().any(|p| p["prop"] == "align" && p["value"] == "center"));
    assert!(state["character"]["style"].is_null());
    let bold = json!([{"prop":"bold","value":true},{"prop":"boldCs","value":true}]);
    assert_eq!(state["character"]["direct"], bold);
    run(&mut edit, "format.size", json!({"size":20}));
    assert_eq!(inspect(&mut edit)["character"]["direct"], bold);
    run(&mut edit, "format.charStyle", json!({"style":"Emphasis"}));
    let state = inspect(&mut edit);
    assert_eq!(state["character"]["style"], "Emphasis");
    assert_eq!(state["character"]["styleName"], "Emphasis");

    for layer in ["characterStyle", "characterFormatting", "paragraphFormatting", "paragraphStyle"] {
        run(&mut edit, "styles.inspectorClear", json!({"level":layer}));
        let state = inspect(&mut edit);
        match layer {
            "characterStyle" => assert!(state["character"]["style"].is_null()),
            "characterFormatting" => {
                assert_eq!(state["character"]["direct"], json!([]));
                assert_eq!(state["paragraph"]["style"], "Heading1");
                assert!(!state["paragraph"]["direct"].as_array().unwrap().is_empty());
                assert_eq!(action(&mut edit, "format.state")["bold"], false);
            }
            "paragraphFormatting" => {
                assert_eq!(state["paragraph"]["direct"], json!([]));
                assert_eq!(state["paragraph"]["style"], "Heading1");
            }
            _ => assert_eq!(state["paragraph"]["style"], "Normal"),
        }
    }
    action(&mut edit, "edit.undo");
    assert_eq!(inspect(&mut edit)["paragraph"]["style"], "Heading1");
    assert_eq!(text(&edit), "Introduction");
}

#[test]
fn style_inspection_handles_invalid_arguments_and_clamps_stale_selection_positions() {
    let mut edit = Session::new(crate::sample::sample_document());
    let pane = action(&mut edit, "styles.inspector");
    assert_eq!(pane["pane"], true);
    assert!(edit.view.style_inspector);
    assert_eq!(pane["paragraph"]["styleName"], "Title");
    assert_eq!(run(&mut edit, "styles.inspector", json!({"value":false}))["pane"], false);
    let before = text(&edit);
    for invalid in [Value::Null, json!({}), json!({"level":9}), json!({"level":"unknown"}), json!({"level":""})] {
        assert!(edit.run("styles.inspectorClear", &invalid).is_err());
    }
    assert_eq!(text(&edit), before);
    assert!(edit.run("styles.inspector", &json!({"value":"open"})).is_ok());
    edit.sel.drag.start = Pos::body(0, 0);
    edit.sel.drag.end = Pos::body(100_000, 1_000_000);
    action(&mut edit, "styles.inspect");
    run(&mut edit, "styles.inspectorClear", json!({"level":"characterFormatting"}));
}

#[test]
fn advanced_find_dialog_and_highlights_update_with_the_search_and_document() {
    let mut edit = edit("tag label tag\nTag");
    action(&mut edit, "edit.advancedFind");
    assert_eq!(edit.ui_requests.last(), Some(&json!({"open":"find"})));
    let query = |edit: &mut Session, args: Value| run(edit, "edit.advancedFind", args)["count"].clone();
    assert_eq!(query(&mut edit, json!({"text":"tag","highlight":true})), 3);
    assert_eq!(edit.find_highlights().len(), 3);
    assert_eq!(query(&mut edit, json!({"text":"tag","matchCase":true})), 2);
    assert_eq!(edit.find_highlights().len(), 2);
    run(&mut edit, "text.insert", json!({"text":" tag"}));
    assert_eq!(edit.find_highlights().len(), 3);
    run(&mut edit, "select.text", json!({"text":"tag label"}));
    assert_eq!(query(&mut edit, json!({"text":"tag","in":"selection"})), 1);
    run(&mut edit, "edit.advancedFind", json!({"highlight":false}));
    assert!(edit.find_highlights().is_empty());
    for bad in [json!({"text":"tag","in":"unknown"}), json!({"text":"(","regex":true})] {
        assert!(edit.run("edit.advancedFind", &bad).is_err());
    }
    action(&mut edit, "select.all");
    action(&mut edit, "text.delete");
    assert!(edit.run("edit.advancedFind", &json!({"text":"tag","in":"selection"})).is_err());
}

#[test]
fn manage_styles_reports_all_style_kinds_in_requested_order() {
    let mut edit = s();
    let response = run(&mut edit, "styles.manage", json!({"sort":"alphabetical"}));
    let rows = response.as_array().unwrap();
    let lookup = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap();
    for (name, kind) in [("Normal", "paragraph"), ("Heading 1", "linked"), ("Table Grid", "table")] {
        assert_eq!(lookup(name)["type"], kind);
    }
    let normal = lookup("Normal");
    assert!(normal["builtIn"] == true && normal["inGallery"] == true);
    let heading = lookup("Heading 1");
    assert!(heading["basedOn"] == "Normal" && heading["format"]["size"].is_number());
    assert!(rows.iter().any(|r| r["type"] == "character"));
    assert!(!rows.iter().any(|r| r["id"] == "Heading1Char"));
    let names: Vec<_> = rows.iter().map(|r| r["name"].as_str().unwrap().to_lowercase()).collect();
    assert!(names.is_sorted());
    assert_eq!(action(&mut edit, "styles.manage")[0]["name"], "Normal");
    assert!(edit.run("styles.manage", &json!({"sort":"unknown"})).is_err());
    assert!(!edit.dirty);
}

#[test]
fn deleting_a_custom_paragraph_style_rebases_children_and_has_one_undo_step() {
    let mut edit = edit("Topic");
    let base = "Proposal";
    let child = "Detail";
    run(&mut edit, "styles.create", json!({"name":base,"basedOn":"Heading 1"}));
    run(&mut edit, "styles.create", json!({"name":child,"basedOn":base,"fromSelection":false}));
    apply(&mut edit, base);
    assert_eq!(para_style(&edit, 0).as_deref(), Some(base));
    assert_eq!(run(&mut edit, "styles.delete", json!({"style":base}))["restyled"], 1);
    assert!(edit.doc.styles.get(base).is_none());
    assert_eq!(para_style(&edit, 0).as_deref(), Some("Heading1"));
    assert_eq!(edit.doc.styles.get(child).unwrap().based_on.as_deref(), Some("Heading1"));
    action(&mut edit, "edit.undo");
    assert!(edit.doc.styles.get(base).is_some());
    assert_eq!(para_style(&edit, 0).as_deref(), Some(base));
    for name in ["Heading 1", "Unknown style"] {
        assert!(edit.run("styles.delete", &json!({"style":name})).is_err());
    }
    assert!(edit.doc.styles.get("Heading1").is_some());
}

#[test]
fn style_gallery_visibility_round_trips_and_can_be_undone() {
    let mut edit = s();
    let custom = "ReviewStyle";
    run(&mut edit, "styles.create", json!({"name":custom,"fromSelection":false}));
    for (name, args) in [("Heading 1", json!({"gallery":false})), (custom, json!({"hidden":true})), ("Heading 4", json!({"gallery":true}))] {
        let mut change = args;
        change["style"] = json!(name);
        run(&mut edit, "styles.setVisibility", change);
    }
    assert!(edit.run("styles.setVisibility", &json!({"style":custom})).is_err());
    let visible = edit.doc.styles.gallery();
    for (name, shown) in [("Heading1", false), (custom, false), ("Heading4", true)] {
        assert_eq!(visible.iter().any(|s| s.id == name), shown);
    }
    let bytes = crate::io::save_bytes("visibility.docx", &edit.doc).unwrap();
    let reopened = crate::io::open_bytes("visibility.docx", &bytes).unwrap();
    let style = |name: &str| reopened.styles.get(name).unwrap();
    assert!(!style("Heading1").quick && !style("Heading1").hidden);
    assert!(style(custom).hidden && !style(custom).builtin);
    assert!(style("Heading4").quick);
    action(&mut edit, "edit.undo");
    assert!(!edit.doc.styles.get("Heading4").unwrap().quick);
}

#[test]
fn style_selection_formats_disjoint_matches_in_one_edit() {
    let mut edit = edit("First\nBetween\nThird");
    for text in ["First", "Third"] {
        run(&mut edit, "select.text", json!({"text": text}));
        apply(&mut edit, "Quote");
    }
    run(&mut edit, "select.style", json!({"style": "Quote"}));
    let rows = edit.column_segments().unwrap();
    assert_eq!(rows, &[(Pos::body(0, 0), Pos::body(0, 5)), (Pos::body(2, 0), Pos::body(2, 5))]);
    action(&mut edit, "format.bold");
    for (index, expected) in [(0, Some(true)), (1, None), (2, Some(true))] {
        assert_eq!(edit.doc.para_at(&Pos::body(index, 0)).unwrap().props_of_char(0).bold, expected);
    }
    action(&mut edit, "edit.undo");
    assert!((0..3).all(|index| edit.doc.para_at(&Pos::body(index, 0)).unwrap().props_of_char(0).bold.is_none()));
    run(&mut edit, "select.style", json!({"style": "Quote"}));
    apply(&mut edit, "Heading 1");
    assert_eq!(para_style(&edit, 0).as_deref(), Some("Heading1"));
    assert_eq!(para_style(&edit, 1), None);
    assert_eq!(para_style(&edit, 2).as_deref(), Some("Heading1"));
}

#[test]
fn style_selection_matches_character_runs_without_intervening_text() {
    let mut edit = edit("Keep this. Also keep that.");
    for text in ["this", "that"] {
        run(&mut edit, "select.text", json!({"text": text}));
        apply(&mut edit, "Strong");
    }
    run(&mut edit, "select.style", json!({"style": "Strong"}));
    assert_eq!(edit.column_segments().unwrap(), &[(Pos::body(0, 5), Pos::body(0, 9)), (Pos::body(0, 21), Pos::body(0, 25))]);
    action(&mut edit, "select.all");
    assert!(!edit.has_style_selection());
}
