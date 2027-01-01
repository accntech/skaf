//! Opt-in inspector previews. All actions use an in-memory PDF.
use super::*;
use crate::Form;
use skaf_pdf_engine::{AddedText, NewAnnotation, Shape, Style};

#[test]
fn capture_pdf_panels() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os("SKAF_PDF_SCREENSHOTS") else {
        return Ok(());
    };
    let panels = [
        ("tools", Panel::Tools),
        ("pages", Panel::Tools),
        ("bookmarks", Panel::Tools),
        ("find", Panel::Search),
        ("comments", Panel::Comments),
        ("fill", Panel::Fields),
        ("studio", Panel::Studio),
        ("edit", Panel::Edit),
        ("page-tools", Panel::Pages),
        ("attachments", Panel::Files),
        ("layers", Panel::Layers),
        ("info", Panel::Properties),
    ];
    let tools = [
        ("text", Tool::EditText),
        ("artwork", Tool::EditImage),
        ("picture", Tool::EditImage),
        ("components", Tool::Move),
        ("qr", Tool::QrCode),
        ("rectangle", Tool::Box),
        ("highlight", Tool::Highlight),
        ("underline", Tool::Underline),
        ("pen", Tool::Pen),
        ("signature", Tool::Sign),
        ("note", Tool::Note),
    ];
    for (width, height, dark) in [(926., 880., false), (390., 740., true)] {
        let views = panels
            .map(|(name, p)| (name, Command::TogglePanel(p)))
            .into_iter()
            .chain(tools.map(|(name, t)| (name, Command::Mode(t))))
            .chain([
                ("organize", Command::Grid),
                ("split", Command::Split),
                ("extract", Command::Extract),
                ("combine", Command::Pick(crate::Pick::Combine)),
                ("watermark", Command::Ask(Form::Watermark)),
                ("numbers", Command::Ask(Form::NumberPages)),
                ("protect", Command::Ask(Form::Protect)),
                (
                    "compress",
                    Command::Ask(Form::Compressed(Arc::new(vec![0; 8192]), 12288)),
                ),
                ("flatten", Command::StaticCopy),
                ("images", Command::Images),
                ("plain-text", Command::Text),
            ]);
        for (name, command) in views {
            let mut cx = gpui::HeadlessAppContext::with_platform(
                gpui_platform::current_text_system(),
                Arc::new(::ui::SolarIcons),
                gpui_platform::current_headless_renderer,
            );
            cx.update(|cx| {
                ::ui::init(cx);
                cx.set_reduce_motion(true);
            });
            let window = cx.open_window(size(px(width), px(height)), |w, cx| {
                let mut prefs = Preferences {
                    follow_system: false,
                    dark,
                    ..Default::default()
                };
                prefs.reading.show_tools = false;
                let editor = cx.new(|cx| Editor::new(vec![], prefs, w, cx));
                editor.update(cx, |e, cx| {
                    let vector = name == "artwork";
                    let pdf = if name=="layers" {
                        pdf_fixture([
                            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R 5 0 R 6 0 R] /D << /Order [4 0 R 5 0 R 6 0 R] /OFF [5 0 R] >> >> >>",
                            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
                            "<< /Type /OCG /Name (Survey sites) >>",
                            "<< /Type /OCG /Name (Contour lines) >>",
                            "<< /Type /OCG /Name (Labels) >>",
                        ])
                    } else if vector {
                        page_fixture("0.12 0.35 0.65 rg 60 300 170 90 re f")
                    } else {
                        e.workspace.primary.session.create_blank(612., 792., 6).unwrap()
                    };
                    let id = e.workspace.primary.session.open_new("Field notes.pdf", pdf).unwrap();
                    for (page, title) in ["Field notes", "Observations", "Survey sites"]
                        .into_iter()
                        .take(if vector || name=="layers" { 0 } else { 3 })
                        .enumerate()
                    {
                        e.workspace.primary.session
                            .apply(
                                id,
                                Edit::AddBookmark {
                                    parent: vec![],
                                    index: page,
                                    title: title.into(),
                                    page,
                                    left: None,
                                    top: None,
                                },
                            )
                            .unwrap();
                        e.workspace.primary.session
                            .apply(
                                id,
                                Edit::AddText {
                                    page,
                                    text: AddedText {
                                        rect: [60., 670., 520., 718.],
                                        text: title.into(),
                                        size: 22.,
                                        ..Default::default()
                                    },
                                },
                            )
                            .unwrap();
                    }
                    match name {
                        "comments" => {
                            let shape = Shape::Note {
                                at: [72., 600.],
                                icon: Default::default(),
                            };
                            e.workspace.primary.session
                                .apply(
                                    id,
                                    Edit::AddAnnotation(NewAnnotation {
                                        page: 0,
                                        style: Style::default_for(&shape),
                                        shape,
                                        author: "Jordan".into(),
                                        contents: "Please check the survey dates.".into(),
                                    }),
                                )
                                .unwrap();
                        }
                        "fill" | "studio" => {
                            e.workspace.primary.session
                                .apply(
                                    id,
                                    Edit::AddField {
                                        page: 0,
                                        rect: [60., 530., 310., 562.],
                                        kind: skaf_pdf_engine::NewField::Text { multiline: false },
                                        name: Some("Observer".into()),
                                    },
                                )
                                .unwrap();
                        }
                        "picture" => {
                            let mut png = std::io::Cursor::new(Vec::new());
                            image::RgbImage::from_pixel(40, 30, image::Rgb([50, 112, 142]))
                                .write_to(&mut png, image::ImageFormat::Png)
                                .unwrap();
                            e.workspace.primary.session
                                .apply(
                                    id,
                                    Edit::AddImage {
                                        page: 0,
                                        rect: Some([60., 400., 260., 550.]),
                                        name: "Lake.png".into(),
                                        bytes: Arc::new(png.into_inner()),
                                    },
                                )
                                .unwrap();
                        }
                        "attachments" => {
                            e.workspace.primary.session
                                .apply(
                                    id,
                                    Edit::AddAttachment {
                                        name: "Survey sites.csv".into(),
                                        bytes: b"Site,Date".to_vec(),
                                        description: None,
                                        mime: None,
                                    },
                                )
                                .unwrap();
                        }
                        _ => {}
                    }
                    e.switch(Some(id), cx);
                    e.panel = None;
                    if matches!(name, "pages" | "bookmarks") {
                        e.bookmarks = name == "bookmarks";
                        e.left = true;
                        e.compact_drawers.set_navigation(true, false);
                    } else {
                        e.dispatch(command, w, cx);
                        if name == "organize" {
                            e.compact_drawers.set_navigation(true, false);
                        }
                        if name == "text" {
                            let doc = e.doc().unwrap();
                            let page = doc.info.pages[0].clone();
                            let block = doc.text_blocks(0).into_iter().next().unwrap();
                            e.make_draft(Some(0), block, &page, w, cx);
                        }
                        if vector {
                            e.select_picture(0, [60., 190., 230., 280.], true, w, cx);
                        } else if name == "picture" {
                            e.select_picture(0, [60., 242., 260., 392.], false, w, cx);
                        }
                        if name == "find" {
                            e.find_ui.search.update(cx, |s, cx| s.set_value("notes", w, cx));
                            e.find("notes".to_owned(),false,cx);
                        }
                        if e.panel.is_some() && !e.grid() {
                            e.compact_drawers.set_inspector(true, false);
                        }
                    }
                    cx.notify();
                });
                cx.new(|cx| Root::new(editor, w, cx))
            })?;
            cx.run_until_parked();
            cx.advance_clock(std::time::Duration::from_millis(400));
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))?;
            let suffix = if dark { "-compact" } else { "" };
            cx.capture_screenshot(window.into())?
                .save(std::path::Path::new(&dir).join(format!("{name}{suffix}.png")))?;
        }
    }
    Ok(())
}
