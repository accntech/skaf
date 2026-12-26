use super::*;
use display::Draw;
use skaf_docs_model::CharProps;
use skaf_docs_model::eq::{EncloseShape, EncloseStyle, Enclosure};
use skaf_docs_model::para::{Anchor, CanvasStyle, Float, GroupChild, LINE_BREAK, OBJ, RubyAlign, ShapeKind, Wrap};
use skaf_docs_model::props::{LineSpacing, VertAlign};

fn field(instr: String, result: &str, form: &str) -> InlineObject {
    InlineObject::Field { instr, result: result.into(), locked: false, dirty: false, code: false, form: form.into() }
}

#[test]
fn equation_enclosures_use_vector_outlines_and_plain_overstrikes_do_not() {
    for (shape, style, outline) in
        [(EncloseShape::Circle, EncloseStyle::Shrink, ShapeKind::Ellipse), (EncloseShape::Diamond, EncloseStyle::Enlarge, ShapeKind::Diamond)]
    {
        let mut doc = Document::from_text("x  z");
        let enc = Enclosure::new(shape, style, "P".into());
        doc.insert_object(&Pos::body(0, 2), field(enc.instr(), "P", ""), &Default::default()).unwrap();
        let draw = display::page_display(&doc, &lay(&doc).pages[0], &Default::default());
        let rect = draw
            .iter()
            .find_map(|item| match item {
                Draw::Shape { kind, rect, stroke: Some(_), .. } if *kind == outline => Some(*rect),
                _ => None,
            })
            .unwrap();
        let find = |ch| {
            draw.iter()
                .find_map(|item| match item {
                    Draw::Glyphs { glyphs, ranges, text, size, .. } => {
                        glyphs.iter().zip(ranges).find_map(|(g, range)| (text.get(range.clone()) == Some(ch)).then_some((*size, g.1)))
                    }
                    _ => None,
                })
                .unwrap()
        };
        let (inner, x) = find("P");
        let (font, after) = find("z");
        assert!(x > rect.x && x < rect.right() && after >= rect.right());
        if outline == ShapeKind::Ellipse {
            assert!(inner < font * 0.8 && (rect.h - font * 1.05).abs() < 0.1 && (rect.h - rect.w).abs() < 0.1);
        } else {
            assert!((inner - font).abs() < 0.01 && rect.h > font * 1.5);
        }
    }
    let mut doc = Document::from_text("Start");
    doc.insert_object(&Pos::body(0, 2), field(r"eq \o(=,/)".into(), "", ""), &Default::default()).unwrap();
    let draws = display::page_display(&doc, &lay(&doc).pages[0], &Default::default());
    assert!(!draws.iter().any(|item| matches!(item, Draw::Shape { .. })));
    assert!(draws.iter().any(|item| matches!(item, Draw::Glyphs { text, .. } if text.contains("=/"))));
}

fn chars(size: f32, pos: f32, align: VertAlign, font: &str) -> CharProps {
    CharProps { size: Some(size), position: Some(pos), vert_align: Some(align), font: Some(font.to_owned()), ..Default::default() }
}

fn styled(runs: &[(&str, CharProps)], mark: CharProps) -> Paragraph {
    let mut p = Paragraph::new();
    p.props.line_spacing = Some(LineSpacing::Multiple(1.0));
    for (text, style) in runs {
        p.push_text(text, style);
    }
    p.mark = mark;
    p
}

fn shaped(p: Paragraph) -> Arc<crate::para::ParaLayout> {
    let mut doc = Document::new();
    doc.body = vec![skaf_docs_model::para_block(p)];
    lay(&doc).pages[0]
        .items
        .iter()
        .find_map(|entry| match entry {
            Placed::Lines { para, .. } => Some(para.clone()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn subscript_and_superscript_keep_full_size_line_height_but_use_rounded_glyph_advances() {
    for size in [11.0, 23.0] {
        let plain = chars(size, 0.0, VertAlign::Baseline, "Source Sans 3");
        let base = shaped(styled(&[("Mixed case", plain.clone())], plain.clone())).lines[0].height;
        for align in [VertAlign::Superscript, VertAlign::Subscript] {
            let small = chars(size, 0.0, align, "Source Sans 3");
            let all = shaped(styled(&[("Mixed case", small.clone())], small.clone()));
            let part = shaped(styled(&[("Mixed ", plain.clone()), ("case", small.clone())], small));
            assert!((all.lines[0].height - base).abs() < 0.01);
            assert!((part.lines[0].height - base).abs() < 0.01);
        }
        let lower = chars(size, -6.0, VertAlign::Subscript, "Source Sans 3");
        let part = shaped(styled(&[("Mixed ", plain), ("case", lower.clone())], lower));
        assert!((part.lines[0].height - base - 6.0).abs() < 0.01);
    }
    let span = |size, align| {
        let style = chars(size, 0.0, align, WRAP_TEST_FONT);
        let lp = shaped(styled(&[("0427183695", style.clone())], style));
        let ends = &lp.lines[0].xs;
        ends.last().unwrap() - ends.first().unwrap()
    };
    for align in [VertAlign::Superscript, VertAlign::Subscript] {
        assert!((span(11.0, align) - span(7.0, VertAlign::Baseline)).abs() < 0.01);
    }
}

#[test]
fn a_shifted_font_box_recalculates_both_edges_and_respects_adjacent_runs() {
    let normal = chars(12.0, 0.0, VertAlign::Baseline, "Source Sans 3");
    let box_at = |p| shaped(p).lines.iter().map(|line| (line.height, line.baseline - line.top)).collect::<Vec<_>>();
    let [(height, ascent)] = box_at(styled(&[("Bqj", normal.clone())], normal.clone()))[..] else { panic!("single line") };
    let descent = height - ascent;
    let shifted = |scale: f32, by: f32| {
        let a = (scale * ascent + by).max(0.0);
        let d = (scale * descent - by).max(0.0);
        (a + d, a)
    };
    let close = |found: (f32, f32), expected: (f32, f32)| {
        assert!((found.0 - expected.0).abs() < 0.01 && (found.1 - expected.1).abs() < 0.01, "{found:?} vs {expected:?}");
    };
    for offset in [-21.0, -7.0, 0.0, 7.0] {
        let char_style = chars(12.0, offset, VertAlign::Baseline, "Source Sans 3");
        close(box_at(styled(&[("Bqj", char_style.clone())], char_style.clone()))[0], shifted(1.0, offset));
        close(box_at(styled(&[], char_style.clone()))[0], shifted(1.0, offset));
        let text = format!("Bqj{LINE_BREAK}");
        let broken = box_at(styled(&[(&text, normal.clone())], char_style));
        close(broken[0], (height, ascent));
        close(*broken.last().unwrap(), shifted(1.0, offset));
    }
    for align in [VertAlign::Subscript, VertAlign::Superscript] {
        for offset in [-7.0, 7.0] {
            let mark = chars(12.0, offset, align, "Source Sans 3");
            let text = format!("Bqj{LINE_BREAK}");
            close(box_at(styled(&[(&text, normal.clone())], mark.clone()))[1], shifted(8.0 / 12.0, offset));
            close(box_at(styled(&[], mark))[0], shifted(8.0 / 12.0, offset));
        }
    }
    for offset in [-7.0, 7.0] {
        let other = chars(12.0, offset, VertAlign::Baseline, "Source Sans 3");
        let joint = box_at(styled(&[("Bqj ", normal.clone()), ("Label", other)], normal.clone()));
        close(joint[0], (height + 7.0, ascent + offset.max(0.0)));
    }
    let mut checkbox = styled(&[], normal);
    checkbox.push_object(
        field("FORMCHECKBOX".into(), "", "<w:ffData><w:name w:val=\"Reviewed\"/><w:checkBox><w:sizeAuto/></w:checkBox></w:ffData>"),
        &chars(12.0, -7.0, VertAlign::Baseline, "Source Sans 3"),
    );
    let line = shaped(checkbox);
    let object = line.clusters.iter().find(|c| matches!(c.kind, crate::para::ClKind::Object(_))).unwrap();
    assert!(line.lines[0].baseline - object.obj_h - line.lines[0].top >= -0.01);
}

#[test]
fn ruby_draws_a_centered_small_annotation_above_the_base_and_keeps_one_caret_step() {
    let plain = Document::from_text("Read marks aloud");
    let mut doc = Document::from_text("Read  aloud");
    let reading = "an annotated pronunciation";
    let ruby = InlineObject::Ruby {
        base: "marks".into(),
        ruby: reading.into(),
        align: RubyAlign::Center,
        size: 6.0,
        raise: 12.0,
        base_size: 12.0,
        lang: String::new(),
        props: Default::default(),
    };
    let at = Pos::body(0, 5);
    doc.insert_object(&at, ruby, &Default::default()).unwrap();
    let result = lay(&doc);
    let height = |l: &DocLayout| {
        l.pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { para, .. } => Some(para.lines[0].height),
                _ => None,
            })
            .unwrap()
    };
    assert!(height(&result) > height(&lay(&plain)) + 3.0);
    let draws = display::page_display(&doc, &result.pages[0], &Default::default());
    let glyph = |label: &str, index: usize| {
        draws
            .iter()
            .find_map(|item| match item {
                Draw::Glyphs { text, glyphs, size, .. } if text.contains(label) => Some((*size, glyphs[index].1, glyphs[index].2)),
                _ => None,
            })
            .unwrap()
    };
    let (_, base_x, base_y) = glyph("Read marks", 5);
    let (size, note_x, note_y) = glyph(reading, 0);
    let before = result.caret(&at).unwrap().x;
    let after = result.caret(&Pos::body(0, 5 + OBJ.len_utf8())).unwrap().x;
    assert_eq!(size, 6.0);
    assert!((base_y - note_y - 12.0).abs() < 0.01);
    assert!((note_x - before).abs() < 0.5 && base_x > before + 1.0);
    assert_eq!(doc.body[0].as_para().unwrap().plain_text(), "Read marks aloud");
    assert!(after - before > 30.0);
}

#[test]
fn canvases_rotate_the_background_clip_and_member_together() {
    for floating in [false, true] {
        let mut doc = Document::from_text("Text beside drawing");
        let anchor = if floating {
            Float { rot: 90.0, wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 104.0, y: 105.0, ..Default::default() }
        } else {
            Float { rot: 90.0, ..Default::default() }
        };
        let color = Rgb(223, 234, 245);
        let canvas = InlineObject::Group {
            w: 190.0,
            h: 94.0,
            ch_w: 190.0,
            ch_h: 94.0,
            float: anchor,
            children: vec![GroupChild { x: 18.0, y: 25.0, obj: rect_shape(58.0, 37.0, Float { rot: 11.0, ..Default::default() }) }],
            canvas: Some(CanvasStyle { fill: Some(Fill::solid(color)), stroke: None, stroke_width: 0.0 }),
        };
        let at = Pos::body(0, 0);
        doc.insert_object(&at, canvas, &Default::default()).unwrap();
        let layout = lay(&doc);
        let hit = layout.object(&at, 0).unwrap();
        assert_eq!(hit.spin.deg, 90.0);
        let draws = display::page_display(&doc, &layout.pages[0], &Default::default());
        let group = draws
            .iter()
            .filter_map(|item| match item {
                Draw::Rotated { items, spin, .. } if spin.deg == 90.0 => Some(items),
                _ => None,
            })
            .flatten()
            .collect::<Vec<_>>();
        let base = group
            .iter()
            .find_map(|item| match item {
                Draw::Shape { rect, .. } if (rect.w - 190.0).abs() < 0.01 && (rect.h - 94.0).abs() < 0.01 => Some(*rect),
                _ => None,
            })
            .unwrap_or_else(|| panic!("canvas commands: {group:?}"));
        let (clip, members) = group
            .iter()
            .find_map(|item| match item {
                Draw::Clip { rect, items } => Some((rect, items)),
                _ => None,
            })
            .unwrap();
        assert_eq!((base.x, base.y, base.w, base.h), (clip.x, clip.y, 190.0, 94.0));
        let [Draw::Rotated { spin, items, .. }] = members.as_slice() else { panic!("one turned member") };
        assert_eq!(spin.deg, 11.0);
        assert!(
            matches!(items.as_slice(), [Draw::Shape { rect, .. }] if (rect.x - clip.x - 18.0).abs() < 0.01 && (rect.y - clip.y - 25.0).abs() < 0.01)
        );
        if floating {
            let f = hit.rect;
            assert!(layout.object_at(0, f.x + 4.0, f.y + 47.0, 0.0).is_none());
            assert!(layout.object_at(0, f.x + 95.0, f.y + 47.0 - 76.0, 0.0).is_some());
        }
    }
}

#[test]
fn mirrored_indents_switch_from_inner_left_to_inner_right_after_a_page_break() {
    let mut doc = Document::from_text("Odd page\nEven page");
    for n in 0..2 {
        let p = doc.para_mut(StoryRef::Body, &Path::top(n)).unwrap();
        p.props.indent_left = Some(68.0);
        p.props.mirror_indents = Some(true);
        p.props.page_break_before = Some(n == 1);
    }
    let result = lay(&doc);
    let positions = [0, 1].map(|n| result.caret(&Pos::body(n, 0)).unwrap());
    assert_eq!((positions[0].page, positions[1].page), (0, 1));
    assert!((positions[0].x - 140.0).abs() < 0.5 && (positions[1].x - 72.0).abs() < 0.5);
}
