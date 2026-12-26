use super::*;
use skaf_docs_model::connector::HorizontalRule;
use skaf_docs_model::para::{Anchor, Float, LINE_BREAK, PAGE_BREAK, ShapeKind, Wrap};
use skaf_docs_model::props::{Align, LineSpacing, NumRef};
use skaf_docs_model::{CharProps, ListKind};

#[test]
fn a_page_has_room_for_a_continuing_rows_border() {
    for width in [0.5, 2.0, 3.5] {
        let mut table = Table::new(76, 1, 456.0);
        table.props.style = None;
        table.props.borders = Some(Borders::all(Border::single(width)));
        for row in &mut table.rows {
            row.cells[0].blocks = vec![skaf_docs_model::para_block(Paragraph::with_text("Detail", Default::default()))];
        }
        let table = Arc::new(Block::Grid(table));
        for prefix in 19..40 {
            let mut doc = Document::from_text(&["Detail"].repeat(prefix).join("\n"));
            doc.body.push(table.clone());
            let layout = lay(&doc);
            let end = doc.last_section.page_h - doc.last_section.margin_bottom;
            for page in &layout.pages[..layout.pages.len() - 1] {
                let row_bottom = page
                    .items
                    .iter()
                    .filter_map(|entry| match entry {
                        Placed::Cell { rect, .. } => Some(rect.bottom()),
                        _ => None,
                    })
                    .reduce(f32::max);
                if let Some(bottom) = row_bottom {
                    assert!(bottom + width <= end + 0.02, "{prefix} rows, {width} border, body bottom {end}, cell bottom {bottom}");
                }
            }
        }
    }
}

fn numbered(doc: &mut Document, size: Option<f32>) -> NumRef {
    let numbering = Arc::make_mut(&mut doc.numbering);
    let num = numbering.add_list(ListKind::Numbered);
    numbering.abstracts[0].levels[0].chr.size = size;
    NumRef::new(num, 0)
}

fn one_picture(lead: &str, spacing: LineSpacing, height: f32, position: f32, tail: &str, number: bool) -> (Document, DocLayout) {
    let mut doc = Document::new();
    let mut p = Paragraph::with_text(lead, Default::default());
    p.props.line_spacing = Some(spacing);
    if number {
        p.props.numbering = Some(numbered(&mut doc, None));
    }
    p.push_object(picture(42.0, height, Default::default()), &CharProps { position: Some(position), ..Default::default() });
    p.push_text(tail, &Default::default());
    doc.body = vec![skaf_docs_model::para_block(p)];
    let layout = lay(&doc);
    (doc, layout)
}

fn visible_layout<'a>(layout: &'a DocLayout, block: usize) -> &'a crate::para::ParaLayout {
    layout
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, path, para, .. } if *path == Path::top(block) => Some(para.as_ref()),
            _ => None,
        })
        .unwrap()
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.01, "{a} expected {b}");
}

#[test]
fn a_list_label_affects_only_the_line_that_draws_it() {
    let spacing = LineSpacing::Multiple(1.0);
    let picture_only = [false, true].map(|numbering| {
        let (_, layout) = one_picture(&format!("Item line{LINE_BREAK}"), spacing, 136.0, 0.0, "", numbering);
        let para = visible_layout(&layout, 0);
        assert_eq!(para.lines.len(), 2);
        assert_eq!(para.lines[0].end, LineEnd::LineBreak);
        assert_eq!(para.label.is_some(), numbering);
        close(para.lines[1].baseline - para.lines[1].top, 136.0);
        para.lines[1].height
    });
    close(picture_only[0], picture_only[1]);
    let label_height = [false, true].map(|opening| {
        let mut doc = Document::from_text(&format!("Preface\n{}Body", if opening { PAGE_BREAK.to_string() } else { String::new() }));
        let label = numbered(&mut doc, Some(44.0));
        doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.numbering = Some(label);
        let layout = lay(&doc);
        let para = visible_layout(&layout, 1);
        if opening {
            assert!(para.lines[0].height < para.lines[para.label_line()].height - 10.0);
        }
        para.lines[para.label_line()].height
    });
    close(label_height[0], label_height[1]);
    let (_, layout) = one_picture(&PAGE_BREAK.to_string(), LineSpacing::minimum(12.0), 28.0, 0.0, "", true);
    let para = visible_layout(&layout, 0);
    assert_eq!(para.lines.len(), 2);
    close(para.lines[1].height, 28.0 + para.styles[0].descent);
}

fn measure_object_line(lead: &str, spacing: LineSpacing, size: f32, shift: f32) -> (f32, f32, f32) {
    let (_, layout) = one_picture(lead, spacing, size, shift, "", false);
    let para = visible_layout(&layout, 0);
    let obj = para.clusters.iter().find(|c| matches!(c.kind, crate::para::ClKind::Object(_))).unwrap();
    let font = &para.styles[obj.style as usize];
    let line = &para.lines[0];
    (line.height, line.baseline - line.top - obj.obj_h.max(0.0), font.ascent + font.descent)
}

#[test]
fn positioned_object_extents_drive_line_height_and_leave_exact_pitch_fixed() {
    for factor in [1.0, 1.15, 1.5] {
        let spacing = LineSpacing::Multiple(factor);
        for (lead, height, shift, extent) in [
            ("", 30.0, 0.0, 30.0),
            ("", 30.0, -11.0, 30.0),
            ("", 30.0, -30.0, 30.0),
            ("", 30.0, 9.0, 39.0),
            ("Text", 30.0, -10.0, 30.0),
            ("", 6.0, -30.0, 30.0),
        ] {
            let (used, top, font) = measure_object_line(lead, spacing, height, shift);
            close(used, extent + (factor - 1.0) * font);
            close(top, 0.0);
        }
        for (shift, reach) in [(0.0, 6.0), (-3.0, 6.0), (3.0, 9.0), (-10.0, 10.0)] {
            let (used, top, font) = measure_object_line("", spacing, 6.0, shift);
            close(used, font * factor);
            close(top, font - reach);
        }
        let (used, top, font) = measure_object_line("Text", spacing, 6.0, -30.0);
        let asc = used - 30.0 - (factor - 1.0) * font;
        assert!(asc > 0.0 && asc < font);
        close(top, asc);
    }

    let baseline = [-6.0, -29.0].map(|shift| {
        let (_, layout) = one_picture("Text", LineSpacing::fixed(21.0), 6.0, shift, "", false);
        let line = &visible_layout(&layout, 0).lines[0];
        close(line.height, 21.0);
        line.baseline - line.top
    });
    close(baseline[0], baseline[1]);
}

#[test]
fn form_checkbox_height_scales_with_the_checkbox_font_size() {
    for factor in [1.0, 1.5] {
        let mut doc = Document::new();
        let mut para = Paragraph::new();
        para.props.line_spacing = Some(LineSpacing::Multiple(factor));
        para.push_object(
            InlineObject::Field {
                instr: "FORMCHECKBOX".into(),
                result: String::new(),
                code: false,
                form: r#"<w:ffData><w:name w:val="Complete"/><w:checkBox><w:size w:val="40"/></w:checkBox></w:ffData>"#.into(),
                locked: false,
                dirty: false,
            },
            &CharProps { size: Some(10.0), ..Default::default() },
        );
        doc.body = vec![skaf_docs_model::para_block(para)];
        let layout = lay(&doc);
        let shaped = visible_layout(&layout, 0);
        let item = shaped.clusters.iter().find(|c| matches!(c.kind, crate::para::ClKind::Object(_))).unwrap();
        let font = &shaped.styles[item.style as usize];
        close(shaped.lines[0].height, (font.ascent + font.descent) * 2.0 * factor);
    }
}

#[test]
fn picture_lines_only_add_text_descent_if_they_contain_text() {
    for spacing in [LineSpacing::Multiple(1.0), LineSpacing::minimum(12.0), LineSpacing::minimum(48.0)] {
        for (lead, tail) in [("", ""), ("    ", ""), ("Text ", ""), ("", "\nContinued")] {
            let (_, layout) = one_picture(lead, spacing, 32.0, 0.0, tail, false);
            let rendered = visible_layout(&layout, 0);
            let minimum = if spacing == LineSpacing::minimum(48.0) { 48.0 } else { 32.0 };
            let mut wanted = 32.0;
            if lead == "Text " {
                wanted += rendered.styles[0].descent;
            }
            let line = &rendered.lines[0];
            close(line.height, wanted.max(minimum));
            if !tail.is_empty() {
                assert_eq!(rendered.lines.len(), 2);
            }
            if lead.trim().is_empty() {
                close(line.baseline - line.top, minimum);
            }
        }
    }
    let (height, _, _) = measure_object_line("", LineSpacing::minimum(12.0), 32.0, -26.0);
    close(height, 32.0);
}

fn rule(pct: f32, align: Align, width: f32) -> InlineObject {
    let mut line = rect_shape(width, 1.5, Default::default());
    let InlineObject::Shape { extra, .. } = &mut line else { unreachable!() };
    extra.hr = Some(HorizontalRule { pct, align, standard: width == 0.0 });
    line
}

fn painted_rule(doc: &Document) -> Rect {
    let layout = lay(doc);
    flat(display::page_display(doc, &layout.pages[0], &Default::default()))
        .iter()
        .find_map(|draw| match draw {
            display::Draw::Shape { rect, kind: ShapeKind::Rectangle, .. } if rect.h < 10.0 => Some(*rect),
            _ => None,
        })
        .unwrap()
}

#[test]
fn horizontal_rule_paints_in_the_available_band_and_respects_its_alignment() {
    let measure = |pct, align, obstacle, indent| {
        let mut doc = Document::from_text("Report");
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.indent_first = Some(indent);
        doc.insert_object(&Pos::body(0, 0), rule(pct, align, 0.0), &Default::default()).unwrap();
        if let Some(x) = obstacle {
            let float = Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x, dist: 8.0, ..Default::default() };
            doc.insert_object(&Pos::body(0, 0), rect_shape(98.0, 102.0, float), &Default::default()).unwrap();
        }
        painted_rule(&doc)
    };
    let full = measure(100.0, Align::Left, None, 0.0);
    assert!(full.w > 400.0);
    for (side, offset, lo, hi) in [
        (None, 0.0, full.x, full.right()),
        (None, 31.0, full.x + 31.0, full.right() + 31.0),
        (Some(0.0), 0.0, full.x + 106.0, full.right()),
        (Some(full.w - 98.0), 0.0, full.x, full.right() - 106.0),
    ] {
        for (align, factor) in [(Align::Left, 0.0), (Align::Center, 0.5), (Align::Right, 1.0)] {
            let half = measure(50.0, align, side, offset);
            let want = lo + (hi - lo - full.w / 2.0) * factor;
            assert!((half.x - want).abs() < 0.5);
            close(half.w, full.w / 2.0);
        }
        let wide = measure(100.0, Align::Left, side, offset);
        close(wide.w, full.w);
        assert!((wide.x - lo).abs() < 0.5);
    }
}

#[test]
fn a_rule_in_a_cell_uses_its_column_and_requests_width_only_when_absolute() {
    let grid = |object| {
        let mut table = Table::new(1, 1, 204.0);
        let mut paragraph = Paragraph::new();
        paragraph.push_object(object, &Default::default());
        table.rows[0].cells[0].blocks = vec![skaf_docs_model::para_block(paragraph)];
        table
    };
    let mut doc = Document::new();
    doc.body = vec![Arc::new(Block::Grid(grid(rule(100.0, Align::Left, 0.0))))];
    assert!((150.0..204.0).contains(&painted_rule(&doc).w));
    let request = |pct| {
        let table = grid(rule(pct, Align::Left, 140.0));
        crate::autofit_widths(&crate::measure_table_columns(&doc, &table), 451.0)[0]
    };
    assert!(request(0.0) >= 140.0);
    assert!(request(100.0) < 140.0);
}
