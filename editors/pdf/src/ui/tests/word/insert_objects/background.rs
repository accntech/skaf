use super::*;
use serde_json::json;
use skaf_docs::doc::{
    Document,
    props::{BorderStyle, Borders, Rgb},
};

fn pick_weight(view: &mut VisualTestContext, keys: &str) {
    reveal_in_inspector(view, "word-page-border-width");
    click(view, "word-page-border-width");
    view.simulate_mouse_move(point(px(2.), px(2.)), None, Modifiers::default());
    draw(view);
    view.simulate_keystrokes(keys);
    draw(view);
}

fn background_panel(view: &mut VisualTestContext, editor: &Entity<Editor>, button: &'static str) {
    view.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.dispatch(
                Command::Word(Action::Panel(crate::word::DocsPanel::Layout)),
                w,
                cx,
            );
        });
    });
    draw(view);
    if view.debug_bounds(button).is_none() {
        click(view, "word-layout-background");
    }
    reveal_in_inspector(view, button);
    click(view, button);
}

fn reopen(doc: &Document) -> Document {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("background.docx");
    Storage::default().save(&path, doc, true).unwrap();
    Storage::open(&path, std::fs::read(&path).unwrap())
        .unwrap()
        .1
}

#[gpui::test]
fn page_color_swatches_custom_and_no_color_round_trip(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    background_panel(&mut view, &editor, "word-layout-page-color");
    click(&mut view, "word-page-color-palette");
    assert!(view.debug_bounds("word-page-color-standard-8").is_none());
    assert!(view.debug_bounds("word-page-color-none").is_some());
    click(&mut view, "word-page-color-palette");
    click(&mut view, "word-page-color-standard-8");
    let current = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .settings
                .page_color
        })
    };
    assert_eq!(current(&mut view), Some(Rgb(0, 32, 96)));
    click(&mut view, "word-page-color-custom");
    view.simulate_input("#13579B");
    view.simulate_keystrokes("enter");
    draw(&mut view);
    assert_eq!(current(&mut view), Some(Rgb(19, 87, 155)));
    let doc = view.update(|_, cx| editor.read(cx).word().unwrap().session.doc.clone());
    assert_eq!(reopen(&doc).settings.page_color, Some(Rgb(19, 87, 155)));
    click(&mut view, "word-page-color-none");
    assert_eq!(current(&mut view), None);
    click(&mut view, "word-undo");
    assert_eq!(current(&mut view), Some(Rgb(19, 87, 155)));
}

#[gpui::test]
fn page_borders_auto_apply_by_section_or_document_and_round_trip(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    view.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            let session = &mut editor.word_mut().unwrap().session;
            session
                .run("layout.break", &json!({"kind":"nextPage"}))
                .unwrap();
            assert_eq!(skaf_docs::section_index_of_focus(session), 1);
            cx.notify();
        });
    });
    background_panel(&mut view, &editor, "word-layout-page-borders");
    let border_state = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .sections()
                .iter()
                .map(|(_, s)| s.page_borders)
                .collect::<Vec<Option<Borders>>>()
        })
    };
    assert!(view.debug_bounds("word-page-border-apply").is_none());
    click(&mut view, "word-page-border-box");
    assert!(border_state(&mut view)[1].unwrap().outer[1].is_some());
    click(&mut view, "word-page-border-right");
    assert!(border_state(&mut view)[1].unwrap().outer[1].is_none());
    click(&mut view, "word-page-border-dashed");
    assert_eq!(
        border_state(&mut view)[1].unwrap().outer[0].unwrap().style,
        BorderStyle::Dashed
    );
    pick_weight(&mut view, "up up up enter"); // 3 pt
    assert_eq!(
        border_state(&mut view)[1].unwrap().outer[0]
            .unwrap()
            .metrics
            .width,
        3.
    );
    let scope_bounds = view
        .debug_bounds("word-page-border-scope-document")
        .unwrap();
    reveal_in_inspector(&mut view, "word-page-border-stroke");
    click(&mut view, "word-page-border-stroke");
    assert!(view.debug_bounds("word-page-border-dashed").is_none());
    assert_eq!(
        view.debug_bounds("word-page-border-scope-document"),
        Some(scope_bounds)
    );
    reveal_in_inspector(&mut view, "word-page-border-stroke");
    click(&mut view, "word-page-border-stroke");
    reveal_in_inspector(&mut view, "word-page-border-color-standard-8");
    click(&mut view, "word-page-border-color-standard-8");
    let applied = border_state(&mut view);
    assert_eq!(applied[0], None);
    let sides = applied[1].expect("current section borders");
    assert!(sides.outer[1].is_none());
    for border in [sides.outer[0], sides.outer[3], sides.outer[2]] {
        let border = border.expect("selected side");
        assert_eq!(border.style, BorderStyle::Dashed);
        assert_eq!(border.metrics.width, 3.);
        assert_eq!(border.color, Some(Rgb(0, 32, 96)));
    }
    let doc = view.update(|_, cx| editor.read(cx).word().unwrap().session.doc.clone());
    assert_eq!(reopen(&doc).sections()[1].1.page_borders, Some(sides));
    click(&mut view, "word-page-border-scope-document");
    assert_eq!(border_state(&mut view), applied);
    click(&mut view, "word-page-border-color-standard-8");
    assert_eq!(border_state(&mut view), vec![Some(sides); 2]);
    click(&mut view, "word-undo");
    assert_eq!(border_state(&mut view), applied);
    reveal_in_inspector(&mut view, "word-page-border-none");
    click(&mut view, "word-page-border-none");
    assert_eq!(border_state(&mut view), vec![None, None]);
    click(&mut view, "word-undo");
    assert_eq!(border_state(&mut view), applied);
}

#[gpui::test]
fn page_border_edge_icons_toggle_only_the_named_side(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    background_panel(&mut view, &editor, "word-layout-page-borders");
    click(&mut view, "word-page-border-box");
    let sides = [
        "word-page-border-top",
        "word-page-border-right",
        "word-page-border-bottom",
        "word-page-border-left",
    ];
    for (index, key) in sides.into_iter().enumerate() {
        let bounds = view.debug_bounds(key).unwrap();
        assert!(bounds.size.width >= px(32.) && bounds.size.height >= px(32.));
        click(&mut view, key);
        let edges = view.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .last_section
                .page_borders
                .unwrap()
        });
        for (i, edge) in [
            edges.outer[0],
            edges.outer[1],
            edges.outer[2],
            edges.outer[3],
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(edge.is_some(), i != index, "{key}");
        }
        click(&mut view, key);
    }
}

#[gpui::test]
fn page_border_pen_and_custom_hex_apply_without_confirmation(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    background_panel(&mut view, &editor, "word-layout-page-borders");
    let borders = |view: &mut VisualTestContext| {
        view.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .last_section
                .page_borders
        })
    };
    click(&mut view, "word-page-border-triple");
    pick_weight(&mut view, "up up up enter"); // 3 pt
    assert_eq!(borders(&mut view), None);
    reveal_in_inspector(&mut view, "word-page-border-top");
    click(&mut view, "word-page-border-top");
    let top = borders(&mut view).unwrap().outer[0].unwrap();
    assert_eq!(top.style, BorderStyle::Triple);
    assert_eq!(top.metrics.width, 3.);
    reveal_in_inspector(&mut view, "word-page-border-color-custom");
    click(&mut view, "word-page-border-color-custom");
    view.simulate_input("#135");
    draw(&mut view);
    assert_eq!(borders(&mut view).unwrap().outer[0], Some(top));
    view.simulate_input("79B");
    draw(&mut view);
    assert_eq!(
        borders(&mut view).unwrap().outer[0].unwrap().color,
        Some(Rgb(19, 87, 155))
    );
    click(&mut view, "word-undo");
    assert_eq!(borders(&mut view).unwrap().outer[0], Some(top));
}

#[gpui::test]
fn page_border_picker_applies_compound_patterned_and_shaded_styles(cx: &mut TestAppContext) {
    let (editor, mut view) = open(cx);
    background_panel(&mut view, &editor, "word-layout-page-borders");
    click(&mut view, "word-page-border-box");
    for (selector, style) in [
        ("word-page-border-dotDotDash", BorderStyle::DotDotDash),
        ("word-page-border-doubleWave", BorderStyle::DoubleWave),
        ("word-page-border-threeDEmboss", BorderStyle::ThreeDEmboss),
        (
            "word-page-border-thinThickThinLargeGap",
            BorderStyle::ThinThickThinLargeGap,
        ),
        ("word-page-border-outset", BorderStyle::Outset),
    ] {
        reveal_in_inspector(&mut view, selector);
        click(&mut view, selector);
        let edges = view.update(|_, cx| {
            editor
                .read(cx)
                .word()
                .unwrap()
                .session
                .doc
                .last_section
                .page_borders
                .unwrap()
        });
        for edge in [
            edges.outer[0],
            edges.outer[1],
            edges.outer[2],
            edges.outer[3],
        ] {
            assert_eq!(edge.unwrap().style, style);
        }
    }
}

#[gpui::test]
fn page_border_art_gallery_paginates_preserves_sizes_and_switches_back_to_lines(
    cx: &mut TestAppContext,
) {
    let (editor, mut view) = open(cx);
    background_panel(&mut view, &editor, "word-layout-page-borders");
    let mut choose = |key| {
        reveal_in_inspector(&mut view, key);
        click(&mut view, key);
    };
    choose("word-page-border-art");
    choose("word-page-border-apples");
    choose("word-page-border-box");
    pick_weight(&mut view, "up up enter"); // 24 pt
    for key in ["word-page-border-art-prev", "word-page-border-zigZagStitch"] {
        reveal_in_inspector(&mut view, key);
        click(&mut view, key);
    }
    let current = |view: &mut VisualTestContext| {
        view.update(|_, cx| editor.read(cx).word().unwrap().session.doc.clone())
    };
    let section = reopen(&current(&mut view)).last_section;
    assert!(
        section
            .page_border_settings
            .effects
            .iter()
            .all(|fx| fx.art.and_then(|art| art.ooxml()) == Some("zigZagStitch"))
    );
    assert_eq!(
        section.page_borders.unwrap().outer[0]
            .unwrap()
            .metrics
            .width,
        24.
    );
    for key in [
        "word-page-border-art-next",
        "word-page-border-apples",
        "word-page-border-lines",
        "word-page-border-double",
    ] {
        reveal_in_inspector(&mut view, key);
        click(&mut view, key);
    }
    let section = current(&mut view).last_section;
    assert!(
        section
            .page_border_settings
            .effects
            .iter()
            .all(|fx| fx.art.is_none())
    );
    assert_eq!(
        section.page_borders.unwrap().outer[0].unwrap().style,
        BorderStyle::Double
    );
    click(&mut view, "word-undo");
    assert!(
        current(&mut view)
            .last_section
            .page_border_settings
            .effects
            .iter()
            .all(|fx| fx.art.and_then(|art| art.ooxml()) == Some("apples"))
    );
}
