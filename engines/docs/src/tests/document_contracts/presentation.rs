use super::*;
use skaf_docs_model::{Path, Style, StyleKind};

#[test]
fn paper_margins_units_and_decimal_separator_follow_active_region() {
    let mut e = s();
    assert_eq!(e.blank_document().last_section.page_w, 612.);
    for (tag, w, h, unit, length) in [("pl-PL", 595.28, 841.89, "centimeters", "2,54 cm"), ("en-US", 612., 792., "inches", "1\"")] {
        run(&mut e, "file.options", json!({"region":tag,"units":"auto"}));
        run(&mut e, "file.new", json!({"template":"blank"}));
        let page = &e.doc.last_section;
        assert_eq!((page.page_w, page.page_h, page.margin_left), (w, h, 72.));
        assert_eq!(e.format_length(72.), length);
        let info = run(&mut e, "file.options", json!({"pane":"advanced","units":"auto"}));
        assert_eq!(info["units"], unit);
        assert_eq!(info["unitsFromRegion"], true);
        if tag == "pl-PL" {
            assert_eq!(info["region"]["decimal"], ",");
            assert_eq!(info["region"]["paper"], "A4");
            run(&mut e, "file.options", json!({"units":"inches"}));
            assert_eq!(e.format_length(108.), "1,5\"");
        } else {
            run(&mut e, "file.options", json!({"units":"centimeters"}));
            assert_eq!(e.format_length(72.), "2.54 cm");
        }
        assert_eq!(serde_json::to_value(&e.prefs).unwrap()["region"], tag);
    }
    e.system_region = skaf_docs_geom::Region::from_tag("ja-JP");
    assert_eq!(e.region().territory, "US");
    let auto = run(&mut e, "file.options", json!({"region":"auto"}));
    assert_eq!(auto["regionFromSystem"], true);
    assert_eq!(auto["region"]["territory"], "JP");
    for (tag, stored) in [("de_AT.UTF-8@euro", Some("de-AT")), ("", None), ("\0\u{ffff}-zz-ZZZZZZZZ", Some("en-US"))] {
        run(&mut e, "file.options", json!({"region":tag}));
        assert_eq!(e.prefs.region.as_deref(), stored);
    }
    for bad in [json!({"region":42}), json!({"units":"miles"})] {
        assert!(e.run("file.options", &bad).is_err());
    }
    run(&mut e, "file.options", json!({"region":"de-DE"}));
    run(&mut e, "file.new", json!({"template":"letter"}));
    assert_eq!(e.doc.last_section.page_w, crate::sample::letter().last_section.page_w);
}

fn spacing(e: &Session) -> (f32, f32, bool, bool) {
    let p = e.doc.styles.resolve_para(&e.doc.para_at(&e.sel.drag.end).unwrap().props);
    (p.space_before, p.space_after, p.before_auto, p.after_auto)
}

#[test]
fn automatic_spacing_is_independent_on_each_side() {
    let mut e = draft("Test line");
    run(&mut e, "para.spacing", json!({"afterAuto":true,"beforeAuto":true}));
    assert_eq!(spacing(&e), (14., 14., true, true));
    run(&mut e, "para.spacing", json!({"before":4}));
    assert_eq!(spacing(&e), (4., 14., false, true));
    action(&mut e, "para.removeSpaceAfter");
    run(&mut e, "para.spacing", json!({"beforeAuto":true}));
    action(&mut e, "para.addSpaceBefore");
    assert_eq!(spacing(&e), (0., 0., false, false));
    run(&mut e, "para.spacing", json!({"afterAuto":"bad"}));
}

#[test]
fn point_values_clear_inherited_lines_only_on_the_requested_side() {
    for style in [true, false] {
        let mut e = draft("Spacing check");
        let styles = Arc::make_mut(&mut e.doc.styles);
        styles.default_para.space_before_lines = Some(2.);
        styles.get_mut("Normal").unwrap().para.space_after_lines = Some(0.5);
        let apply = |e: &mut Session, attrs: Value| {
            if style { run(e, "styles.modify", json!({"style":"Normal","para":attrs})) } else { run(e, "para.set", json!({"props":attrs})) }
        };
        apply(&mut e, json!({"keepNext":true}));
        assert_eq!(spacing(&e), (24., 6., false, false));
        apply(&mut e, json!({"spaceBefore":7}));
        assert_eq!(spacing(&e), (7., 6., false, false));
        apply(&mut e, json!({"spaceAfterLines":1.5,"spaceAfter":1}));
        assert_eq!(spacing(&e).1, 18.);
        apply(&mut e, json!({"spaceAfter":3}));
        assert_eq!(spacing(&e).1, 3.);
    }
    let mut e = draft("Earlier\rLater");
    let p = &mut e.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props;
    p.space_before_lines = Some(1.);
    p.space_after_lines = Some(0.5);
    action(&mut e, "select.all");
    run(&mut e, "para.spacing", json!({"before":3}));
    let props = &e.doc.body[1].as_para().unwrap().props;
    assert_eq!((props.space_before_lines, props.space_after_lines), (Some(0.), Some(0.5)));
    action(&mut e, "para.removeSpaceAfter");
    assert_eq!(spacing(&e).1, 0.);
}

#[test]
fn a_direct_setting_overrides_row_style_spacing() {
    let mut e = s();
    let mut style = Style { kind: StyleKind::Table, id: "Roomy".into(), name: "Roomy".into(), ..Default::default() };
    style.para.space_before_lines = Some(1.);
    Arc::make_mut(&mut e.doc.styles).upsert(style);
    run(&mut e, "insert.table", json!({"rows":1,"cols":1}));
    let i = e.doc.body.iter().position(|b| b.as_table().is_some()).unwrap();
    e.doc.table_mut(StoryRef::Body, &Path::top(i)).unwrap().props.style = Some("Roomy".into());
    let inherited = e.doc.styles.table_style("Roomy").unwrap().text.paragraph;
    let before = |e: &Session| e.doc.styles.resolve_para_in(&e.doc.para_at(&e.sel.drag.end).unwrap().props, Some(&inherited)).space_before;
    assert_eq!(before(&e), 12.);
    run(&mut e, "para.spacing", json!({"before":5}));
    assert_eq!(before(&e), 5.);
    assert_eq!(e.doc.para_at(&e.sel.drag.end).unwrap().props.space_before_lines, Some(0.));
}

#[test]
fn navigation_requests_do_not_dirty_documents_and_offsets_saturate() {
    let mut e = draft("north east south");
    e.dirty = false;
    for (id, request) in
        [("edit.find", json!({"focus":"navSearch"})), ("edit.findReplace", json!({"open":"replace"})), ("edit.goto", json!({"open":"goto"}))]
    {
        action(&mut e, id);
        assert_eq!(e.ui_requests.pop(), Some(request));
        assert!(!e.dirty);
    }
    assert!(e.view.nav_pane);
    assert!(e.run("edit.findReplace", &json!({"tab":"unknown"})).is_err());
    run(&mut e, "edit.find", json!({"text":"east"}));
    run(&mut e, "edit.replace", json!({"with":"west"}));
    assert_eq!(text(&e), "north west south");
    for (id, args) in [("edit.replace", json!({})), ("edit.replaceAll", json!({})), ("edit.replaceAll", json!({"find":"x","replace":"y"}))] {
        assert!(s().run(id, &args).unwrap_err().to_string().contains("`text` (string) is required"));
    }
    for i in 1..5 {
        action(&mut e, "insert.pageBreak");
        run(&mut e, "text.insert", json!({"text":i.to_string()}));
    }
    run(&mut e, "edit.goto", json!({"page":1}));
    for (shift, index) in [(2, 2), (-1, 1), (100, 4), (-100, 0), (i64::MIN, 0)] {
        run(&mut e, "edit.goto", json!({"pageBy":shift}));
        assert_eq!(e.layout().caret_on(&e.sel.drag.end, e.page_hint).unwrap().page, index);
    }
}

#[test]
fn window_pairing_requires_a_host_and_releases_previous_pair() {
    use cmd::view::OtherWindow;
    let mut e = s();
    let pair = "view.sideBySide";
    for command in [pair, "view.arrangeAll", "view.syncScroll"] {
        assert!(e.run(command, &json!({})).is_err());
    }
    e.windows.available = true;
    action(&mut e, "view.arrangeAll");
    assert_eq!(e.ui_requests.pop(), Some(json!({"windows":"arrange"})));
    assert!(e.run(pair, &json!({})).is_err());
    e.windows.others = vec![OtherWindow::new(11, "East".into()), OtherWindow::new(12, "West".into())];
    let err = e.run(pair, &json!({})).unwrap_err().to_string();
    assert!(err.contains("11 (East)") && err.contains("12 (West)"));
    for window in [json!(13), json!("11")] {
        assert!(e.run(pair, &json!({"window":window})).is_err());
    }
    assert!(e.run("view.syncScroll", &json!({})).is_err());
    run(&mut e, pair, json!({"window":11}));
    assert!(e.windows.sync_scroll);
    assert_eq!(e.ui_requests.pop(), Some(json!({"windows":"sideBySide","with":11})));
    action(&mut e, "view.syncScroll");
    assert_eq!(e.ui_requests.pop(), Some(json!({"windows":"syncScroll","with":11,"value":false})));
    let unchanged = run(&mut e, pair, json!({"value":true,"window":11}));
    assert!(!e.windows.sync_scroll && e.ui_requests.is_empty());
    assert_eq!(unchanged["syncScroll"], false);
    run(&mut e, pair, json!({"window":12}));
    action(&mut e, pair);
    assert_eq!(
        e.ui_requests,
        [json!({"windows":"sideBySide","off":11}), json!({"windows":"sideBySide","with":12}), json!({"windows":"sideBySide","off":12})]
    );
    assert!(e.windows.side_by_side.is_none() && !e.windows.sync_scroll && !e.dirty);
}
