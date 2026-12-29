use super::*;

fn configured(doc: &Document, options: &LayoutOptions) -> DocLayout {
    crate::test_fonts();
    layout(doc, &mut LayoutCache::new(), options)
}

fn printed(doc: &Document) -> DocLayout {
    configured(doc, &LayoutOptions::default())
}

fn middle(view: &DocLayout, pos: &Pos) -> f32 {
    let cursor = view.caret(pos).expect("visible position");
    cursor.top + cursor.height * 0.5
}

fn paragraph_item(view: &DocLayout, block: usize) -> &Placed {
    let path = Path::top(block);
    view.pages
        .iter()
        .flat_map(|page| &page.items)
        .find(|item| matches!(item, Placed::Lines { path: current, story: StoryRef::Body, .. } if current == &path))
        .expect("paragraph drawn in the body")
}

fn body_table(doc: &mut Document, index: usize, rows: usize, cols: usize) {
    doc.insert_block(StoryRef::Body, &Path::top(index), Block::Grid(Table::new(rows, cols, 468.0))).unwrap();
}

#[test]
fn empty_documents_have_a_visible_caret_at_the_first_body_line() {
    let result = printed(&Document::new());
    let [first] = result.pages.as_slice() else { panic!("empty document should occupy one page") };
    assert_eq!(lines_of(&result), 1);
    let cursor = result.caret(&Pos::body(0, 0)).unwrap();
    assert_eq!(cursor.page, 0);
    assert!((cursor.x - 72.0).abs() < 0.5, "{cursor:?}");
    assert!(cursor.top >= 72.0 && cursor.height > 8.0);
    assert!((first.body.x - cursor.x).abs() < 0.5);
}

#[test]
fn showing_hidden_paragraph_marks_restores_their_vertical_space() {
    let compact = Document::from_text("Dispatch notes\nEnd of report");
    let plain = printed(&compact);
    let expected = paragraph_item(&plain, 1).vertical_span().0;
    let mut expanded = compact.clone();
    let mut hidden = document::Paragraph::new();
    hidden.mark.hidden = Some(true);
    expanded.body.splice(1..1, (0..20).map(|_| document::para_block(hidden.clone())));
    let final_layout = printed(&expanded);
    let final_top = paragraph_item(&final_layout, 21).vertical_span().0;
    assert!((final_top - expected).abs() < 0.1, "{final_top} vs {expected}");
    let with_marks = configured(&expanded, &LayoutOptions { show_hidden: true, ..Default::default() });
    assert!(with_marks.caret(&Pos::body(21, 0)).unwrap().top > expected + 100.0);
}

#[test]
fn wrapped_prose_paginates_and_keeps_line_ends_inside_print_width() {
    let passage = "Each freight report includes a departure time and a destination. ";
    let output = printed(&Document::from_text(&passage.repeat(420)));
    assert!(output.pages.len() >= 3);
    for (page, description) in output.pages.iter().enumerate() {
        for item in &description.items {
            if let Placed::Lines { para, l0, l1, x, .. } = item {
                for line in *l0..*l1 {
                    let end = x + para.x_of(line, para.lines[line].stop).unwrap();
                    assert!(end <= 570.0, "page {page}, line {line} ends at {end}");
                }
            }
        }
    }
}

#[test]
fn reading_view_fits_its_window_and_reflows_without_changing_print_metrics() {
    let doc = Document::from_text(&"The evening shift checks each platform before a train departs. ".repeat(290));
    let opts = LayoutOptions { view: ViewMode::Read, web_width: 230.0, read_height: 390.0, ..Default::default() };
    let layout = configured(&doc, &opts);
    let page_count = layout.pages.len();
    assert!(page_count > 5);
    for page in &layout.pages {
        assert_eq!((page.w, page.h), (opts.web_width, opts.read_height));
        assert!(page.body.w < page.w && page.body.h < page.h);
    }

    let web = configured(&doc, &LayoutOptions { view: ViewMode::Web, web_width: opts.web_width, ..Default::default() });
    assert_eq!(lines_of(&layout), lines_of(&web));
    let print = printed(&doc);
    let page_setup = doc.sections()[0].1;
    assert_eq!((print.pages[0].w, print.pages[0].h), (page_setup.page_w, page_setup.page_h));
    for adjusted in [LayoutOptions { read_height: 260.0, ..opts.clone() }, LayoutOptions { read_line_spacing: Some(2.0), ..opts.clone() }] {
        assert!(configured(&doc, &adjusted).pages.len() > page_count);
    }
    let invalid = configured(&doc, &LayoutOptions { web_width: f32::NAN, read_height: f32::INFINITY, ..opts });
    assert!(invalid.pages.iter().all(|page| page.w.is_finite() && page.h.is_finite()));
}

struct TableFrame {
    left: f32,
    right: f32,
    start: f32,
    width: f32,
    column_width: f32,
}

fn table_frame(view: ViewMode, indent: f32, rtl: bool, fixed: bool, align: Option<Align>, viewport: (f32, f32)) -> TableFrame {
    let mut doc = Document::from_text("Cargo details");
    body_table(&mut doc, 1, 2, 4);
    if fixed {
        doc.settings.compat_mode = Some(15);
    }
    let Block::Grid(table) = Arc::make_mut(&mut doc.body[1]) else { panic!("expected the table inserted above") };
    table.props.indent = Some(indent);
    table.props.bidi_visual = rtl;
    table.props.align = align;
    if fixed {
        table.props.fixed = true;
    }
    let measured = configured(&doc, &LayoutOptions { view, web_width: viewport.0, read_height: viewport.1, ..Default::default() });
    let first = &measured.pages[0];
    let span = first
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Cell { rect, .. } => Some((rect.x, rect.right())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(span.len(), 8, "both rows visible");
    let left = span.iter().map(|(left, _)| *left).fold(f32::INFINITY, f32::min) - first.body.x;
    let right = span.iter().map(|(_, right)| *right).fold(f32::NEG_INFINITY, f32::max) - first.body.x;
    let column_width = first.body.w;
    let start = if rtl { column_width - right } else { left };
    TableFrame { left, right, width: right - left, start, column_width }
}

#[test]
fn reader_tables_fit_the_column_with_ltr_and_rtl_alignment() {
    let viewport = (360.0, 600.0);
    for (indent, rtl, align) in [
        (0.0, false, None),
        (36.0, false, None),
        (36.0, true, None),
        (36.0, false, Some(Align::Left)),
        (36.0, false, Some(Align::Center)),
        (36.0, false, Some(Align::Right)),
        (36.0, true, Some(Align::Left)),
        (36.0, true, Some(Align::Right)),
    ] {
        let measured = table_frame(ViewMode::Read, indent, rtl, false, align, viewport);
        assert!(measured.width > 0.0);
        assert!(
            measured.left >= -0.5 && measured.right <= measured.column_width + 0.5,
            "{indent}, {rtl}, {align:?}: {}..{} in {}",
            measured.left,
            measured.right,
            measured.column_width
        );
    }
}

#[test]
fn excessive_table_indent_is_reduced_in_reading_view_and_kept_in_print_view() {
    for rtl in [false, true] {
        let frame = |mode, indent| table_frame(mode, indent, rtl, true, None, (360.0, 600.0));
        let ordinary = frame(ViewMode::Read, 0.0);
        let with_indent = frame(ViewMode::Read, 36.0);
        assert!((with_indent.start - ordinary.start - 36.0).abs() < 0.5);
        for authored in [400.0, ordinary.column_width - 12.0] {
            let fitted = frame(ViewMode::Read, authored);
            assert!(fitted.width + 0.5 >= ordinary.width * 0.5, "table reduced to {} from {}", fitted.width, ordinary.width);
            assert!(fitted.start >= -0.5 && fitted.start + fitted.width <= fitted.column_width + 0.5);
            assert!(fitted.start < authored);
        }
        let alongside = frame(ViewMode::Print, 0.0);
        let far = frame(ViewMode::Print, 400.0);
        assert!((far.start - alongside.start - 400.0).abs() < 0.5);
        assert!((far.width - alongside.width).abs() < 0.5);
    }
}

#[test]
fn a_click_at_a_caret_recovers_its_position_and_vertical_moves_cross_paragraphs() {
    let first = "Open the window beside the stairs.";
    let doc = Document::from_text(&format!("{first}\nA fresh line follows."));
    let view = printed(&doc);
    for offset in [0, "Open".len(), "Open the window".len(), first.len()] {
        let position = Pos::body(0, offset);
        let cursor = view.caret(&position).unwrap();
        let click = view.hit(cursor.page, cursor.x + 0.1, middle(&view, &position), StoryRef::Body);
        assert_eq!(click, Some(position), "offset {offset}");
    }
    let first = Pos::body(0, 0);
    let last = Pos::body(1, 0);
    for (start, direction, expect) in [(&first, 1, &last.path), (&Pos::body(1, 3), -1, &first.path)] {
        assert_eq!(&view.vertical(start, None, direction, 0).unwrap().0.path, expect);
    }
    assert!(view.caret(&last).unwrap().top > view.caret(&first).unwrap().top);
}

#[test]
fn top_level_selection_bar_targets_wrapped_lines_and_excludes_invalid_clicks() {
    let section = "A long cargo report lists weights and departure times. ".repeat(9);
    let last = "Complete.";
    let mut doc = Document::from_text(&format!("{section}\n{last}"));
    body_table(&mut doc, 2, 1, 1);
    let laid_out = printed(&doc);
    let page = &laid_out.pages[0];
    let margin = page.body.x * 0.5;
    let first = Pos::body(0, 0);
    let first_y = middle(&laid_out, &first);
    let cursor = laid_out.caret(&first).unwrap();
    let next_y = first_y + cursor.height;
    assert_eq!(laid_out.selection_bar_at(0, margin, first_y), Some(first.clone()));

    let start = laid_out.selection_bar_at(0, margin, next_y).unwrap();
    assert_eq!(start.path, first.path);
    assert!(start.off > 0);
    let (a, b, final_line) = laid_out.line_span(&start, 0).unwrap();
    assert_eq!(a, start);
    assert!(b.off > a.off && !final_line);
    let (_, b, final_line) = laid_out.line_span(&Pos::body(1, 0), 0).unwrap();
    assert_eq!(b.off, last.len());
    assert!(final_line);

    let cell = Pos::new(StoryRef::Body, Path(vec![2, 0, 0, 0]), 0);
    for (index, x, y) in [
        (0, page.body.x + 5.0, first_y),
        (0, margin, page.body.y - 10.0),
        (0, -5.0, first_y),
        (0, f32::NAN, first_y),
        (9, margin, first_y),
        (0, margin, middle(&laid_out, &cell)),
    ] {
        assert_eq!(laid_out.selection_bar_at(index, x, y), None, "{index}, {x}, {y}");
    }
    assert_eq!(laid_out.body_line_at(0, -100.0), Some(first));
}

#[test]
fn selection_bars_follow_each_paragraph_direction_within_one_page() {
    let mut doc = Document::from_text("Opening\nשלום עולם\nClosing");
    let path = Path::top(1);
    doc.para_mut(StoryRef::Body, &path).unwrap().props.bidi = Some(true);
    let result = printed(&doc);
    let page = &result.pages[0];
    let left = page.body.x * 0.5;
    let right = (page.body.right() + page.w) * 0.5;
    for (block, side, opposite) in [(0, left, right), (1, right, left), (2, left, right)] {
        let position = Pos::body(block, 0);
        let y = middle(&result, &position);
        let target = result.selection_bar_at(0, side, y).unwrap();
        assert_eq!(target.path, position.path);
        if block == 1 {
            assert!(result.line_span(&target, 0).is_some());
        } else {
            assert_eq!(target, position);
        }
        assert!(result.selection_bar_at(0, opposite, y).is_none());
    }
    let y = middle(&result, &Pos::body(1, 0));
    for outside in [page.body.right() - 5.0, page.w + 5.0, f32::INFINITY] {
        assert_eq!(result.selection_bar_at(0, outside, y), None);
    }
}

#[test]
fn hidden_deletion_ranges_map_to_one_horizontal_position_and_cannot_receive_a_hit() {
    let before = "Draft ";
    let removed = "obsolete passage ";
    let inserted = "approved";
    let del_start = before.len();
    let del_end = del_start + removed.len();
    let len = del_end + inserted.len();
    let source = format!("{before}{removed}{inserted}");
    let mut doc = Document::from_text(&source);
    doc.format_range(&Pos::body(0, del_start), &Pos::body(0, del_end), &|props| props.del = Some(0)).unwrap();
    doc.format_range(&Pos::body(0, del_end), &Pos::body(0, len), &|props| props.ins = Some(0)).unwrap();

    let rendered = |layout: &DocLayout, markup: bool| {
        let items = display::page_display(&doc, &layout.pages[0], &display::DisplayOptions { markup, ..Default::default() });
        let mut text = String::new();
        let mut decorations = 0;
        for item in items {
            match item {
                display::Draw::Glyphs { text: run, .. } => text.push_str(&run),
                display::Draw::Line { .. } => decorations += 1,
                _ => {}
            }
        }
        (text, decorations)
    };

    let tracked = printed(&doc);
    assert_eq!(rendered(&tracked, true), (source, 3));
    assert!(!rendered(&tracked, false).0.contains(removed.trim()));
    let clean = configured(&doc, &LayoutOptions { hide_deleted: true, ..Default::default() });
    assert_eq!(rendered(&clean, false), (format!("{before}{inserted}"), 0));
    let cursor = |offset| clean.caret(&Pos::body(0, offset)).unwrap();
    assert!((cursor(del_start).x - cursor(del_end).x).abs() < 0.01);
    for offset in 0..=len {
        let caret = cursor(offset);
        let hit = clean.hit(caret.page, caret.x + 0.1, caret.top + caret.height * 0.5, StoryRef::Body).unwrap();
        assert!(hit.off <= del_start || hit.off >= del_end, "offset {offset} hit {hit:?}");
    }
}

#[derive(Debug, Clone, Copy)]
enum SuppressedRun {
    Deleted,
    Hidden,
}

impl SuppressedRun {
    fn marked(self, source: &str, range: std::ops::Range<usize>, column: f32, calibrated_font: bool) -> Document {
        let mut doc = Document::from_text(source);
        if calibrated_font {
            in_wrap_test_font(&mut doc);
        }
        doc.format_range(&Pos::body(0, range.start), &Pos::body(0, range.end), &|format| match self {
            Self::Deleted => format.del = Some(0),
            Self::Hidden => format.hidden = Some(true),
        })
        .unwrap();
        let body_width = doc.last_section.text_width();
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.indent_right = Some(body_width - column);
        doc
    }

    fn options(self, visible: bool) -> LayoutOptions {
        match self {
            Self::Deleted => LayoutOptions { hide_deleted: !visible, ..Default::default() },
            Self::Hidden => LayoutOptions { show_hidden: visible, ..Default::default() },
        }
    }
}

#[test]
fn invisible_soft_hyphens_do_not_draw_a_hyphen() {
    let soft = '\u{ad}';
    for style in [SuppressedRun::Deleted, SuppressedRun::Hidden] {
        let start = "ab";
        let word = format!("{start}{soft}cdef");
        let range = start.len()..start.len() + soft.len_utf8();
        let doc = style.marked(&word, range, 26.0, false);
        for visible in [true, false] {
            let result = configured(&doc, &style.options(visible));
            let Placed::Lines { para, .. } = paragraph_item(&result, 0) else { panic!("expected laid-out paragraph lines") };
            let drawn = para.lines.iter().filter(|line| line.hyphen.is_some()).count();
            assert_eq!(drawn, usize::from(visible), "{style:?}");
        }
    }
}

#[test]
fn invisible_spaces_and_soft_hyphens_do_not_offer_a_line_break() {
    for (style, mark) in [(SuppressedRun::Deleted, "\u{ad}"), (SuppressedRun::Hidden, "\u{ad}"), (SuppressedRun::Hidden, " ")] {
        let leading = "xx ";
        let left = "ab";
        let word = format!("{leading}{left}{mark}cdef");
        let start = leading.len() + left.len();
        let end = start + mark.len();
        let source = style.marked(&word, start..end, 40.0, true);
        for (visible, second_start) in [(true, end), (false, leading.len())] {
            let laid_out = configured(&source, &style.options(visible));
            let Placed::Lines { para, .. } = paragraph_item(&laid_out, 0) else { panic!("expected laid-out paragraph lines") };
            let starts = para.lines.iter().map(|line| para.clusters.get(line.c0).map_or(usize::MAX, |cluster| cluster.start)).collect::<Vec<_>>();
            assert_eq!(starts, [0, second_start], "{style:?} {mark:?}");
        }
    }
}
