use super::*;

#[test]
fn capture_word() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SKAF_WORD_SCREENSHOTS") else {
        return Ok(());
    };
    let only = std::env::var("SKAF_WORD_SCREENSHOT_PREFIX").unwrap_or_default();
    use crate::word::DocsPanel;
    let panels = [
        ("styles-dialog-new", DocsPanel::Styles),
        ("styles-dialog-edit", DocsPanel::Styles),
        ("tools", DocsPanel::Tools),
        ("page-color", DocsPanel::PageColor),
        ("page-borders", DocsPanel::PageBorders),
        ("page-art", DocsPanel::PageBorders),
        ("header", DocsPanel::Header),
        ("numbers", DocsPanel::Numbers),
        ("link", DocsPanel::Link),
        ("notes", DocsPanel::Notes),
        ("equation", DocsPanel::Equation),
        ("table", DocsPanel::Table),
        ("shapes", DocsPanel::Shapes),
        ("chart", DocsPanel::Chart),
        ("text-box", DocsPanel::TextBox),
        ("review", DocsPanel::Review),
        ("proof", DocsPanel::Proof),
        ("autofill", DocsPanel::Mail),
        ("live", DocsPanel::Live),
        ("properties", DocsPanel::Properties),
        ("find", DocsPanel::Find),
    ];
    let inspectors = panels.into_iter().flat_map(|(name, panel)| {
        [
            (name, 926., 880., false, Some(panel)),
            (name, 390., 740., true, Some(panel)),
        ]
    });
    let documents = [
        ("docs-shape", 1150., 910., false),
        ("docs-shape-text", 1150., 910., true),
        ("docs-shape-picker", 1150., 910., true),
        ("docs-shape-compact", 390., 740., true),
        ("docs-chart-properties", 1150., 910., false),
        ("docs-chart-floating", 1150., 910., true),
        ("docs-chart-compact", 390., 740., true),
        ("docs-chart-types", 1140., 960., true),
        ("docs-chart-dialog-pie", 1140., 800., true),
        ("docs-chart-dialog", 1300., 900., true),
        ("docs-chart-dialog-compact", 390., 740., false),
        ("docs-chart-dialog-narrow", 320., 640., false),
        ("docs-chart-dialog-short", 926., 440., true),
        ("docs-picture", 1300., 848., false),
        ("docs-picture-adjust", 1100., 850., true),
        ("docs-picture-floating", 1150., 910., true),
        ("docs-picture-compact", 390., 740., true),
        ("docs-picture-crop", 1100., 760., false),
        ("docs-picture-crop-overflow", 1100., 760., false),
        ("docs-picture-crop-compact", 390., 740., false),
        ("docs-picture-layers", 390., 740., false),
        ("pages", 926., 880., false),
        ("outline", 926., 880., false),
        ("pages-compact", 390., 740., true),
        ("outline-compact", 390., 740., true),
        ("docs-link", 390., 740., false),
        ("docs-link-dark", 1100., 760., true),
        ("table-format", 1200., 900., false),
        ("table-format-selection", 1100., 860., true),
        ("table-format-layout", 1200., 1000., false),
        ("table-format-layout-light", 926., 820., false),
        ("table-format-gridlines", 1100., 820., false),
        ("table-format-layout-dark", 926., 880., true),
        ("table-format-dark", 1100., 860., true),
        ("table-format-layout-compact", 390., 780., true),
        ("table-format-compact", 390., 780., false),
        ("table-format-narrow", 926., 820., false),
        ("docs-table-custom", 1300., 848., false),
        ("docs-table-custom-dark", 926., 760., true),
        ("docs-table-custom-compact", 390., 740., true),
        ("docs-table", 1300., 848., false),
        ("docs-table-dark", 926., 760., true),
        ("docs-table-compact", 390., 740., false),
        ("watermark", 926., 880., false),
        ("watermark-dark", 1300., 848., true),
        ("watermark-compact", 390., 740., false),
        ("watermark-picture", 1100., 800., true),
        ("page-setup", 926., 880., false),
        ("page-setup-landscape", 1300., 848., true),
        ("page-setup-compact", 390., 740., false),
        ("docs-format", 926., 960., false),
        ("docs-format-compact", 390., 780., false),
        ("docs-format-dark", 1300., 848., true),
        ("docs-format-font-picker", 1300., 848., true),
        ("docs-wide", 1720., 1080., false),
        ("docs", 1300., 848., false),
        ("docs-continuous", 926., 1050., false),
        ("docs-scrolled", 926., 1050., true),
        ("docs-dark", 1300., 848., true),
        ("docs-narrow", 390., 740., false),
        ("docs-narrow-dark", 390., 740., true),
        ("notice", 1100., 760., false),
        ("notice-dark", 1100., 760., true),
        ("notice-small", 320., 640., false),
    ]
    .into_iter()
    .map(|(name, width, height, dark)| (name, width, height, dark, None));
    for (name, width, height, dark, panel) in inspectors.chain(documents) {
        if !name.starts_with(&only) {
            continue;
        }
        let _proofing_guard = (panel == Some(DocsPanel::Proof)).then(proofing_test_lock);
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            std::sync::Arc::new(::ui::SolarIcons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(|cx| {
            ::ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut handle = None;
        let mut prefs = Preferences {
            follow_system: false,
            dark,
            ..Default::default()
        };
        let navigation = matches!(
            name,
            "pages" | "pages-compact" | "outline" | "outline-compact"
        );
        if navigation {
            prefs.reading.show_tools = false;
            prefs.reading.show_sidebar = false;
        }
        if name == "table-format-layout-light" {
            prefs.themes.light = ::ui::theme::ThemeValues {
                background: 0xeff1f5,
                foreground: 0x4c4f69,
                accent: 0x8839ef,
                contrast: 50,
                ..prefs.themes.light
            };
        }
        let window=cx.open_window(size(px(width),px(height)),|w,cx|{
            let e=cx.new(|cx|Editor::new(vec![],prefs,w,cx));
            handle = Some(e.clone());
            e.update(cx,|editor,cx|{
                let mut s=skaf_docs::Session::new(skaf_docs::doc::Document::new());
                let text="Alpine field notes\nThe first snow settled across the western ridge overnight. By daybreak, the trail was clear enough to reach the lookout.\n\nObservations\nCloud cover lifted at 09:30. We recorded the temperature and wind direction at each station before returning to camp.";
                s.run("text.insert",&serde_json::json!({"text":text,"paragraphs":true})).unwrap();
                for title in ["Alpine field notes","Observations"]{
                    s.run("select.text",&serde_json::json!({"text":title})).unwrap();
                    s.run("para.style",&serde_json::json!({"style":"Heading 1"})).unwrap();
                }
                if navigation {
                    s.run("select.text", &serde_json::json!({"text":"Observations"})).unwrap();
                    s.run("para.style", &serde_json::json!({"style":"Heading 2"})).unwrap();
                }
                if navigation || matches!(name, "docs-continuous" | "docs-scrolled") {
                    s.run("caret.docEnd", &serde_json::json!({})).unwrap();
                    s.run("insert.pageBreak", &serde_json::json!({})).unwrap();
                    s.run("text.insert", &serde_json::json!({"text": "Return route\nWe followed the stream back to the trailhead.", "paragraphs": true})).unwrap();
                    s.run("select.text", &serde_json::json!({"text": "Return route"})).unwrap();
                    s.run("para.style", &serde_json::json!({"style": "Heading 1"})).unwrap();
                }
                if name.starts_with("table-format") {
                    let style = if name == "table-format-gridlines" { "TableNormal" } else { "GridTable4AccentBlue" };
                    table::populate(&mut s, dark, style);
                }
                editor.add_word(Default::default(),s.doc,w,cx);
                if navigation {
                    editor.dispatch(Command::Word(Action::Pages),w,cx);
                    if name.starts_with("outline") {
                        editor.dispatch(Command::Word(Action::Outline(true)),w,cx);
                    }
                }
                if let Some(panel) = panel {
                    let session = editor.test_word_mut().unwrap().session_mut();
                    if name == "page-art" {
                        session.run("design.pageBorders", &serde_json::json!({"art": if dark {"apples"} else {"celticKnotwork"}, "width":24.})).unwrap();
                    } else if panel == DocsPanel::PageBorders {
                        session.run("design.pageBorders", &serde_json::json!({"style":"triple", "width":3., "color":"ED7D31"})).unwrap();
                    }
                    if panel == DocsPanel::Link {
                        session.run("select.text",&serde_json::json!({"text":"western ridge"})).unwrap();
                    }
                    if panel == DocsPanel::Review && !dark {
                        session.run("select.text", &serde_json::json!({"text":"western ridge"})).unwrap();
                        session.run("review.newComment", &serde_json::json!({"text":"Confirm the route name."})).unwrap();
                    }
                    if panel == DocsPanel::Proof {
                        session.run("caret.docEnd", &serde_json::json!({})).unwrap();
                        session.run("text.insert", &serde_json::json!({"text":" The quick brwn fox ran accross the feild. We chekced the weahter and packed supllies for tomorow."})).unwrap();
                    }
                    let action = if panel == DocsPanel::Equation {Action::InsertEquation} else {Action::Panel(panel)};
                    editor.dispatch(Command::Word(action),w,cx);
                    if name.starts_with("styles-dialog-") {
                        let id = (name == "styles-dialog-edit").then(|| "Heading2".to_owned());
                        editor.show(Form::WordStyle(id), w, cx);
                    }
                }
                if name == "table-format-gridlines" {
                    editor.test_word_mut().unwrap().session_mut().view.table_gridlines = true;
                }
                if name.starts_with("table-format-layout") {
                    editor.test_word_mut().unwrap().preview_table_layout();
                }
                if name.starts_with("table-format") && width > 760. {
                    editor.test_word_mut().unwrap().viewport_mut().set_zoom(crate::Zoom::Width);
                }
                if name.starts_with("docs-shape") {
                    let session = editor.test_word_mut().unwrap().session_mut();
                    session.run("insert.drawingAt", &serde_json::json!({
                        "kind": if name == "docs-shape-text" { skaf_docs::doc::para::ShapeKind::TextBox } else { skaf_docs::doc::para::ShapeKind::RoundedRectangle },
                        "page":0, "start":[100,270], "end":[280,385]
                    })).unwrap();
                    if name == "docs-shape-text" {
                        session.run("text.insert", &serde_json::json!({"text":"Route notes"})).unwrap();
                    }
                }
                if name.starts_with("docs-chart-") {
                    let session = editor.test_word_mut().unwrap().session_mut();
                    session.run("caret.docEnd", &serde_json::json!({})).unwrap();
                    let kind = if name.ends_with("-pie") || name == "docs-chart-types" { "pie" } else { "column" };
                    session.run("insert.chart", &serde_json::json!({"type":kind})).unwrap();
                    if matches!(name, "docs-chart-properties" | "docs-chart-floating" | "docs-chart-compact") {
                        session.run("chart.title", &serde_json::json!({"text":"Quarterly sales"})).unwrap();
                    }
                    if name == "docs-chart-floating" {
                        session.run("arrange.bounds", &serde_json::json!({"page":0, "x":94., "y":285.})).unwrap();
                        session.run("chart.colors", &serde_json::json!({"colors":["#14776d", "#67c3a4", "#d4b74e"]})).unwrap();
                    }
                    if name.starts_with("docs-chart-dialog") {
                        editor.open_chart_worksheet(w, cx);
                    }
                }
                if name.starts_with("docs-picture") {
                    let session = editor.test_word_mut().unwrap().session_mut();
                    session.run("caret.docEnd", &serde_json::json!({})).unwrap();
                    session.run("insert.picture", &serde_json::json!({
                        "path":concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/skaf.png"), "width":245
                    })).unwrap();
                    let mut sel = session.sel.clone();
                    sel.drag.start.off -= skaf_docs::doc::para::OBJ.len_utf8();
                    session.set_selection(sel);
                    if name == "docs-picture-floating" {
                        session.run("arrange.bounds", &serde_json::json!({"page":0, "x":120., "y":210.})).unwrap();
                    }
                    if name == "docs-picture-crop-overflow" {
                        let x = session.layout().pages[0].w - 100.;
                        session.run("arrange.bounds", &serde_json::json!({"page":0, "x":x, "y":280.})).unwrap();
                    }
                    if name == "docs-picture-adjust" {
                        session.run("arrange.rotation", &serde_json::json!({"degrees":15})).unwrap();
                    }
                    editor.test_word_mut().unwrap().preview_picture_view(name);
                }
                if name.starts_with("docs-link") {
                    if dark {
                        let session = editor.workspace.secondary.test_tab_mut(editor.active_word().unwrap()).unwrap().session_mut();
                        session.run("select.text", &serde_json::json!({"text":"western ridge"})).unwrap();
                    }
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Link)), w, cx);
                }
                if name.starts_with("docs-table") {
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Table)), w, cx);
                    if name.starts_with("docs-table-custom") {
                        editor.preview_custom_table(w, cx);
                    } else if dark {
                        editor.test_word_mut().unwrap().preview_table_size(10, 6);
                    } else if name == "docs-table" {
                        editor.test_word_mut().unwrap().preview_table_size(4, 3);
                    }
                }
                if name.starts_with("watermark") {
                    let session = editor.test_word_mut().unwrap().session_mut();
                    if name == "watermark-picture" {
                        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/skaf.png");
                        session.run("watermark.picture", &serde_json::json!({
                            "path":path, "washout":false, "transparency":43.25, "scale":35.
                        })).unwrap();
                    } else if name == "watermark-dark" {
                        session.run("watermark.text", &serde_json::json!({"text":"DRAFT","diagonal":true})).unwrap();
                    }
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Watermark)), w, cx);
                }
                if name.starts_with("page-setup") {
                    if name == "page-setup-landscape" {
                        let session = editor.test_word_mut().unwrap().session_mut();
                        session.run("layout.size", &serde_json::json!({"name":"A4"})).unwrap();
                        session.run("layout.orientation", &serde_json::json!({"value":"landscape"})).unwrap();
                        session.run("layout.margins", &serde_json::json!({"preset":"narrow"})).unwrap();
                    }
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Layout)), w, cx);
                }
                if name.starts_with("docs-format") {
                    editor.dispatch(Command::Word(Action::Panel(crate::word::DocsPanel::Format)), w, cx);
                }
                if name.starts_with("notice") {
                    let (storage, doc) = skaf_docs::Storage::open(
                        std::path::Path::new("Imported.rtf"),
                        br"{\rtf1\ansi Sample}".to_vec(),
                    ).unwrap();
                    editor.add_word(storage,doc,w,cx);
                }
                if matches!(name, "docs" | "docs-dark" | "docs-wide") {
                    let session = editor.workspace.secondary.test_tab_mut(editor.active_word().unwrap()).unwrap().session_mut();
                    session.run("file.options", &serde_json::json!({"units":"centimeters"})).unwrap();
                    session.run("para.tabs", &serde_json::json!({"set":[{"pos":315., "align":"left"}]})).unwrap();
                }
            });
            cx.new(|cx|Root::new(e,w,cx))
        })?;
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        if panel == Some(DocsPanel::Proof) {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        }
        if name.starts_with("table-format")
            || matches!(
                name,
                "docs-chart-types" | "docs-shape-picker" | "docs-format-font-picker"
            )
        {
            cx.update_window(window.into(), |_, w, cx| {
                let position = if name == "docs-shape-picker" {
                    // Fill row in the expanded Appearance section at this viewport.
                    point(px(1040.), px(451.))
                } else if name == "docs-format-font-picker" {
                    // Font family in the desktop toolbar.
                    point(px(267.), px(60.))
                } else if name == "docs-chart-types" {
                    // Chart type in the expanded Appearance section at this viewport.
                    point(px(1000.), px(421.))
                } else {
                    handle
                        .as_ref()
                        .unwrap()
                        .update(cx, |e, _| e.test_word_mut().unwrap().test_cell_center(2, 1))
                };
                w.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                w.dispatch_event(
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            })?;
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        }
        if name == "table-format-selection" {
            cx.update_window(window.into(), |_, w, cx| {
                handle.as_ref().unwrap().update(cx, |e, cx| {
                    let tab = e.test_word_mut().unwrap();
                    tab.session_mut()
                        .run("table.shading", &serde_json::json!({"color":"C9E1FA"}))
                        .unwrap();
                    tab.session_mut()
                        .run("table.selectRow", &serde_json::json!({}))
                        .unwrap();
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
        }
        if name.starts_with("docs-picture-crop") {
            cx.update_window(window.into(), |_, w, cx| {
                handle.as_ref().unwrap().update(cx, |e, cx| {
                    e.test_word_mut().unwrap().preview_crop();
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
        }
        if name == "docs-scrolled" {
            cx.update_window(window.into(), |_, w, cx| {
                let editor = handle.as_ref().unwrap();
                editor.update(cx, |e, cx| {
                    e.word()
                        .unwrap()
                        .viewport()
                        .scroll
                        .set_offset(point(px(0.), px(-67.)));
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
        }
        cx.capture_screenshot(window.into())?
            .save(std::path::Path::new(&dir).join(if panel.is_some() && dark {
                format!("{name}-compact.png")
            } else {
                format!("{name}.png")
            }))?;
        if panel == Some(DocsPanel::Proof) {
            cx.update_window(window.into(), |_, w, cx| {
                handle.as_ref().unwrap().update(cx, |editor, cx| {
                    editor.dispatch(Command::Word(Action::Run("review.spelling")), w, cx);
                });
                w.draw(cx).clear(cx);
            })?;
            cx.capture_screenshot(window.into())?
                .save(std::path::Path::new(&dir).join(if dark {
                    "proof-selected-compact.png"
                } else {
                    "proof-selected.png"
                }))?;
        }
        if matches!(name, "docs" | "docs-dark") {
            cx.update_window(window.into(), |_, w, cx| {
                handle.unwrap().update(cx, |e, cx| {
                    e.workspace
                        .secondary
                        .test_tab_mut(e.active_word().unwrap())
                        .unwrap()
                        .preview_margin_drag();
                    cx.notify();
                });
                w.draw(cx).clear(cx);
            })?;
            cx.capture_screenshot(window.into())?
                .save(std::path::Path::new(&dir).join(format!("{name}-guide.png")))?;
        }
    }
    Ok(())
}
