use super::*;
use display::Draw;
use document::CharProps;
use document::graphic::{Graphic, GraphicItem, GraphicKind, PathSeg, TextAlign};
use document::para::{Anchor, Float, ShapeKind, Wrap};
use font_store::FontDb;

fn wrap_float() -> Float {
    Float { h_rel: Anchor::Column, v_rel: Anchor::Paragraph, wrap: Wrap::Square, dist: 9.0, ..Default::default() }
}

#[test]
fn hiding_a_shape_in_a_nested_story_removes_its_display_hit_area_and_wrap() {
    for boxed in [false, true] {
        let mut doc = Document::from_text("Body");
        let phrase = "Text flows around the diagram in this paragraph. ".repeat(6);
        let anchor = if boxed {
            let part = text_box(&mut doc, 0, &phrase, 230.0, 200.0, Default::default());
            Pos::new(StoryRef::part(part), Path::top(0), 0)
        } else {
            let mut table = Table::new(1, 2, 468.0);
            table.rows[0].cells[0].blocks = vec![document::para_block(Paragraph::with_text(&phrase, Default::default()))];
            doc.body.push(Arc::new(Block::Grid(table)));
            Pos::new(StoryRef::Body, Path(vec![1, 0, 0, 0]), 0)
        };
        let props = CharProps { hidden: Some(true), ..Default::default() };
        doc.insert_object(&anchor, rect_shape(62.0, 43.0, wrap_float()), &props).unwrap();
        let measure = |show_hidden| {
            let layout = layout(&doc, &mut LayoutCache::new(), &LayoutOptions { show_hidden, ..Default::default() });
            let items = &layout.pages[0].items;
            let hit = items
                .iter()
                .filter(|item| matches!(item, Placed::Object { story, path, .. } if *story == anchor.story && *path == anchor.path))
                .count();
            let inset = items
                .iter()
                .find_map(|item| match item {
                    Placed::Lines { story, path, para, .. } if *story == anchor.story && *path == anchor.path => Some(para.lines[0].left),
                    _ => None,
                })
                .unwrap();
            (shapes(items).len(), hit, inset)
        };
        let (drawn, hit, offset) = measure(true);
        let (absent, missing, clear) = measure(false);
        assert_eq!((drawn - absent, hit - missing), (1, 1));
        if !boxed {
            assert!(offset >= 62.0);
            assert_eq!(clear, 0.0);
        }
    }
}

#[test]
fn the_visibility_scan_resolves_character_defaults_from_the_table_style() {
    let mut paragraph = Paragraph::with_text("Items", Default::default());
    paragraph.push_object(rect_shape(11.0, 9.0, Default::default()), &Default::default());
    let doc = Document::new();
    let default = CharProps { hidden: Some(true), ..Default::default() };
    for (table_formatting, show_hidden, want) in [(None, false, false), (Some(&default), false, true), (Some(&default), true, false)] {
        assert_eq!(left_out_objects(&doc, &paragraph, table_formatting, show_hidden, HideDeleted::default())(0), want);
    }
}

fn attribute_label(text: &str, rect: [f32; 4], size: f32, font: Option<&str>, bold: bool, angle: f32) -> GraphicItem {
    GraphicItem::Text { rect, text: text.into(), size, color: Rgb::BLACK, bold, align: TextAlign::Center, font: font.map(String::from), angle }
}

fn chart_doc(items: Vec<GraphicItem>, dimensions: [f32; 2], frame: [f32; 2], kind: GraphicKind, alt: &str) -> Document {
    let mut doc = Document::from_text("\nAfter figure");
    let graphic = Graphic { kind, items, w: dimensions[0], h: dimensions[1], ..Default::default() };
    let inline = InlineObject::Graphic { w: frame[0], h: frame[1], alt: alt.into(), float: Default::default(), graphic: Arc::new(graphic) };
    doc.insert_object(&Pos::body(0, 0), inline, &Default::default()).unwrap();
    doc
}

fn show(doc: &Document) -> Vec<Draw> {
    let layout = lay(doc);
    display::page_display(doc, &layout.pages[0], &Default::default())
}

#[test]
fn graphics_reserve_their_height_and_scale_their_draws_into_the_accessible_figure() {
    let box_item = GraphicItem::Shape {
        alpha: 1.,
        rect: [16.0, 12.0, 80.0, 60.0],
        kind: ShapeKind::Rectangle,
        fill: None,
        stroke: Some(Rgb::BLACK),
        stroke_width: 4.0,
    };
    let path_item = GraphicItem::Path {
        segs: vec![PathSeg::Move(8.0, 20.0), PathSeg::Line(51.0, 78.0), PathSeg::Close],
        fill: None,
        stroke: Some(Rgb::BLACK),
        stroke_width: 2.0,
    };
    let items = vec![box_item, path_item, attribute_label("Revenue", [0.0, 125.0, 320.0, 40.0], 18.0, None, false, 0.0)];
    let doc = chart_doc(items, [400.0, 280.0], [200.0, 140.0], GraphicKind::Chart, "Quarterly revenue");
    let layout = lay(&doc);
    let line_tops = layout.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { y, .. } => Some(*y),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(line_tops.len(), 2);
    assert!(line_tops[1] - line_tops[0] >= 140.0);
    let draw = display::page_display(&doc, &layout.pages[0], &Default::default());
    let (alt, children) = draw
        .iter()
        .find_map(|draw| match draw {
            Draw::Figure { alt, draws, .. } => Some((alt.as_str(), draws)),
            _ => None,
        })
        .unwrap();
    assert_eq!(alt, "Quarterly revenue");
    let rect = children
        .iter()
        .find_map(|draw| match draw {
            Draw::Shape { rect, stroke_width, .. } => {
                assert_eq!((rect.w, rect.h, *stroke_width), (40.0, 30.0, 2.0));
                Some(*rect)
            }
            _ => None,
        })
        .unwrap();
    let point = children.iter().find_map(|draw| match draw {
        Draw::Path { segs, .. } => segs.first().copied(),
        _ => None,
    });
    assert!(matches!(point, Some(PathSeg::Move(mx, my)) if (mx - rect.x, my - rect.y) == (-4.0, 4.0)));
    assert!(children.iter().any(|draw| matches!(draw, Draw::Glyphs { text, .. } if text == "Revenue")));
}

#[test]
fn invalid_graphic_dimensions_and_path_commands_do_not_enter_the_display_list() {
    let path = GraphicItem::Path {
        segs: vec![
            PathSeg::Line(5.0, 3.0),
            PathSeg::Move(f32::NAN, 4.0),
            PathSeg::Move(8.0, 12.0),
            PathSeg::Line(25.0, 36.0),
            PathSeg::Line(40.0, f32::INFINITY),
            PathSeg::Close,
            PathSeg::Line(33.0, 53.0),
        ],
        fill: None,
        stroke: Some(Rgb::BLACK),
        stroke_width: 1.0,
    };
    let invalid = [([f32::NAN, 5.0, 10.0, 25.0], 13.0), ([4.0, 6.0, 25.0, f32::INFINITY], 14.0), ([4.0, 8.0, 42.0, 16.0], f32::NAN)];
    let mut items = vec![path];
    items.extend(invalid.into_iter().map(|(rect, size)| attribute_label("Invalid", rect, size, None, false, 0.0)));
    let doc = chart_doc(items, [160.0, 100.0], [160.0, 100.0], GraphicKind::Diagram, "");
    let draws = flat(show(&doc));
    assert!(!draws.iter().any(|draw| matches!(draw, Draw::Glyphs { text, .. } if text == "Invalid")));
    let path = draws
        .iter()
        .find_map(|draw| match draw {
            Draw::Path { segs, .. } => Some(segs.as_slice()),
            _ => None,
        })
        .unwrap();
    assert!(matches!(path, [PathSeg::Move(x, y), PathSeg::Line(a, b), PathSeg::Close]
        if [x, y, a, b].iter().all(|n| n.is_finite())));
}

#[test]
fn a_vertical_axis_label_is_shaped_along_its_height_and_rotated_about_its_center() {
    let items = vec![attribute_label("Volume", [9.0, 22.0, 24.0, 102.0], 11.0, None, false, -90.0)];
    let doc = chart_doc(items, [225.0, 151.0], [225.0, 151.0], GraphicKind::Chart, "");
    let draws = flat(show(&doc));
    let (center, baseline, glyphs) = draws
        .iter()
        .find_map(|draw| match draw {
            Draw::Rotated { cx, cy, spin, items } if spin.deg == 270.0 => items.iter().find_map(|item| match item {
                Draw::Glyphs { glyphs, text, .. } if text == "Volume" => Some((*cx, *cy, glyphs)),
                _ => None,
            }),
            _ => None,
        })
        .unwrap();
    assert!(glyphs[0].1 > center - 51.0 && glyphs.last().unwrap().1 < center + 51.0);
    assert!(glyphs[0].1 < center && glyphs.last().unwrap().1 > center);
    assert!((glyphs[0].2 - baseline).abs() < 10.0);
}

fn label_doc(kind: GraphicKind, labels: &[(&str, Option<&str>)]) -> Document {
    let items = labels
        .iter()
        .enumerate()
        .map(|(row, &(text, family))| attribute_label(text, [10.0, 25.0 * row as f32, 220.0, 22.0], 12.0, family, kind == GraphicKind::Chart, 0.0))
        .collect();
    chart_doc(items, [250.0, 120.0], [250.0, 120.0], kind, "")
}

#[test]
fn label_font_fallback_keeps_combining_clusters_together() {
    crate::test_fonts();
    for kind in [GraphicKind::Chart, GraphicKind::Diagram] {
        for (text, family, parts) in [
            ("a ∞\u{338} b", "Source Serif 4", &["a ", "∞\u{338}", " b"][..]),
            ("a ∞\u{338} b", "Source Sans 3", &["a ∞\u{338} b"][..]),
            ("a =\u{338} b", "Source Serif 4", &["a =\u{338} b"][..]),
        ] {
            let doc = label_doc(kind, &[(text, Some(family))]);
            let layout = lay(&doc);
            assert!(layout.missing_glyphs(&doc, &Default::default(), None).chars.is_empty());
            let draws = flat(show(&doc));
            let primary = font_store::word::resolve(family, kind == GraphicKind::Chart, false).face;
            let runs = draws
                .iter()
                .filter_map(|draw| match draw {
                    Draw::Glyphs { face, text, glyphs, .. } if !text.is_empty() && text != "After figure" => Some((face, text.as_str(), glyphs)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(runs.iter().map(|(_, text, _)| *text).collect::<Vec<_>>(), parts);
            assert_eq!(runs.first().unwrap().0.id(), primary.id());
            assert_eq!(runs.last().unwrap().0.id(), primary.id());
            for (_, _, glyphs) in &runs {
                assert!(glyphs.iter().all(|g| g.0 != 0));
            }
            if runs.len() == 3 {
                let face = runs[1].0;
                assert!(face.covers('∞') && face.covers('\u{338}'));
                assert!(runs.windows(2).all(|adjacent| adjacent[0].2[0].1 < adjacent[1].2[0].1));
            }
        }
    }
}

fn sample_font(family: &str, start: u32, end: u32) -> (Vec<u8>, String) {
    let base = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/SourceSans3-Regular.ttf"));
    let same_scalar = (0x1_F916_u64 << 32 | 0x1_F916).to_be_bytes();
    let indexes = base.windows(8).enumerate().filter_map(|(i, w)| (w == same_scalar).then_some(i)).collect::<Vec<_>>();
    assert!(!indexes.is_empty());
    let mut edited = base.to_vec();
    for p in indexes {
        edited[p..p + 4].copy_from_slice(&start.to_be_bytes());
        edited[p + 4..p + 8].copy_from_slice(&end.to_be_bytes());
    }
    (edited, family.to_owned())
}

struct TemporaryFamilies(&'static [&'static str]);

impl Drop for TemporaryFamilies {
    fn drop(&mut self) {
        FontDb::global().remove_document_fonts(self.0);
    }
}

#[test]
fn diagram_fallback_uses_a_shared_face_with_the_primary_style_and_a_separate_symbol_face() {
    crate::test_fonts();
    let db = FontDb::global();
    let families = ["DiagramFixtureMincho", "DiagramFixtureGothic", "DiagramFixtureSymbol", "DiagramFixtureNarrow"];
    let _fonts = TemporaryFamilies(&["DiagramFixtureMincho", "DiagramFixtureGothic", "DiagramFixtureSymbol", "DiagramFixtureNarrow"]);
    db.add_document_fonts(vec![
        sample_font(families[0], 0x3_FF31, 0x3_FF32),
        sample_font(families[1], 0x3_FF31, 0x3_FF32),
        sample_font(families[2], 0xF_0131, 0xF_0131),
        sample_font(families[3], 0x3_FF32, 0x3_FF32),
    ]);
    for (primary, expected, serif) in
        [("Source Serif 4", families[0], true), ("Source Sans 3", families[1], false), (families[1], families[1], false)]
    {
        let doc = label_doc(
            GraphicKind::Diagram,
            &[
                ("\u{3FF31}", Some(primary)),
                ("\u{3FF31} \u{F0131}", Some(if primary == families[1] { "Source Sans 3" } else { primary })),
                ("\u{3FF32}", Some(if primary == families[1] { "Source Sans 3" } else { primary })),
                ("\u{F0131}", None),
            ],
        );
        let mut coverage = [0; 2];
        for draw in flat(show(&doc)) {
            if let Draw::Glyphs { face, text, glyphs, .. } = draw {
                if text.contains(['\u{3FF31}', '\u{3FF32}']) {
                    assert_eq!(face.family, expected, "{primary} {text}");
                    assert_eq!(face.is_serif(), serif);
                    assert!(glyphs.iter().all(|g| g.0 != 0));
                    coverage[0] += 1;
                }
                if text.contains('\u{F0131}') {
                    assert_eq!(face.family, families[2]);
                    coverage[1] += 1;
                }
            }
        }
        assert_eq!(coverage, [3, 2]);
    }
}

#[test]
fn installed_cjk_fallbacks_cover_chart_and_diagram_labels_in_reading_order() {
    crate::test_fonts();
    let title = "Orders 销售额 in spring";
    if FontDb::global().fallback_for('销', 0).is_some() {
        let doc = label_doc(GraphicKind::Chart, &[(title, None)]);
        let draw = flat(show(&doc));
        let mut content = String::new();
        let mut pos = Vec::new();
        for row in &draw {
            if let Draw::Glyphs { face, text, glyphs, .. } = row
                && !text.is_empty()
                && title.contains(text)
            {
                assert!(glyphs.iter().all(|glyph| glyph.0 != 0));
                assert!(text.chars().filter(|c| !c.is_whitespace()).all(|c| face.covers(c)));
                if text.contains('销') {
                    assert!(text.contains("销售额"));
                }
                content.push_str(text);
                pos.extend(glyphs.iter().map(|g| g.1));
            }
        }
        assert_eq!(content, title);
        assert!(pos.windows(2).all(|w| w[0] <= w[1]));
    }
    let labels = ["建立清单", "添加条目", "保存文档"];
    let chars = labels.concat().chars().collect::<Vec<_>>();
    let minor = font_store::word::resolve(&Document::default().settings.minor_font, false, false);
    if FontDb::global().fallback_for_diagram(&chars, minor.face.id(), false).is_some_and(|face| !face.is_serif()) {
        let doc = label_doc(GraphicKind::Diagram, &labels.map(|label| (label, None)));
        let families = flat(show(&doc))
            .into_iter()
            .filter_map(|draw| match draw {
                Draw::Glyphs { face, text, .. } if labels.contains(&text.as_str()) => {
                    assert!(!face.is_serif());
                    Some(face.family.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(families.len(), 3);
        assert!(families.iter().all(|family| *family == families[0]));
    }
}

#[test]
fn an_overwidth_inline_picture_preserves_its_first_line_geometry_except_in_a_text_box() {
    for preceding in [None, Some(rect_shape(43.0, 33.0, page_float(290.0, 305.0))), Some(InlineObject::ControlStart { control: Box::default() })] {
        let mut doc = Document::new();
        let mut at = Pos::body(0, 0);
        if let Some(object) = preceding {
            at = doc.insert_object(&at, object, &Default::default()).unwrap();
        }
        doc.insert_object(&at, picture(720.0, 101.0, Default::default()), &Default::default()).unwrap();
        let layout = lay(&doc);
        let para = layout.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { para, .. } => Some(para),
                _ => None,
            })
            .unwrap();
        assert_eq!(para.lines.len(), 1);
        assert!((para.lines[0].baseline - para.lines[0].top - 101.0).abs() < 0.01);
        assert!(flat(show(&doc)).iter().any(|draw| matches!(draw, Draw::Shape { rect, .. } if rect.w == 720.0 && (rect.h - 101.0).abs() < 0.01)));
    }
    let mut doc = Document::from_text("Main");
    let part = text_box(&mut doc, 0, "", 160.0, 79.0, Default::default());
    doc.insert_object(&Pos::new(StoryRef::part(part), Path::top(0), 0), picture(420.0, 105.0, Default::default()), &Default::default()).unwrap();
    let draws = flat(show(&doc));
    let picture = draws
        .iter()
        .find_map(|draw| match draw {
            Draw::Shape { kind: ShapeKind::Rectangle, rect, .. } => Some(*rect),
            _ => None,
        })
        .unwrap();
    assert!((picture.w - (160.0 - 14.4)).abs() < 0.1);
    assert!((picture.h - picture.w / 4.0).abs() < 0.1);
}
