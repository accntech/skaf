//! Layout checks for paragraphs that share a line across a hidden mark.

use crate::{DocLayout, LayoutCache, LayoutOptions, Placed, hit, layout};
use skaf_docs_model::{
    Block, Document, ListKind, Path, Pos, StoryRef, Table,
    para::{Anchor, Float, Wrap},
    props::{Border, Borders, LineSpacing, NumRef, TextFrame},
};
use std::sync::Arc;

fn body(p: usize, off: usize) -> Pos {
    Pos::body(p, off)
}

struct Example {
    doc: Document,
    in_table: bool,
}

impl Example {
    fn new(before: &str, after: &str) -> Self {
        let mut doc = Document::from_text(&format!("{before}\n{after}"));
        doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().mark.hidden = Some(true);
        Self { doc, in_table: false }
    }

    fn table(mut self, framed_style: Option<TextFrame>) -> Self {
        let mut table = Table::new(1, 1, 400.0);
        std::mem::swap(&mut table.rows[0].cells[0].blocks, &mut self.doc.body);
        if let Some(frame) = framed_style {
            let style = "TableGrid";
            Arc::make_mut(&mut self.doc.styles).get_mut(style).unwrap().para.frame = Some(frame);
            table.props.style = Some(style.into());
        }
        self.doc.body = vec![Arc::new(Block::Grid(table))];
        self.in_table = true;
        self
    }

    fn arrange(&self) -> DocLayout {
        self.arrange_with(LayoutOptions::default())
    }

    fn arrange_with(&self, options: LayoutOptions) -> DocLayout {
        layout(&self.doc, &mut LayoutCache::new(), &options)
    }

    fn location(&self, line: u32) -> Path {
        if self.in_table { Path(vec![0, 0, 0, line]) } else { Path::top(line as usize) }
    }
}

fn horizontal_borders(layout: &DocLayout, page: usize, width: f32) -> impl Iterator<Item = f32> + '_ {
    layout.pages[page].items.iter().filter_map(move |item| {
        if let Placed::Rule { y0, y1, border, .. } = item
            && y0 == y1
            && border.metrics.width == width
        {
            return Some(*y0);
        }
        None
    })
}

#[test]
fn a_joined_paragraph_moved_to_the_next_page_gets_its_top_border() {
    let after = "Balance due on account. ".repeat(24);
    let border_width = 1.5;
    // Move the joined line across the page boundary by adding an increasingly
    // long preamble. Font metrics determine which preamble reaches the edge.
    let on_new_page = (15..90).find_map(|n| {
        let mut doc = Document::from_text(&format!("{}Balance\n{after}", "Transactions\n".repeat(n)));
        doc.para_mut(StoryRef::Body, &Path::top(n)).unwrap().mark.hidden = Some(true);
        let next = doc.para_mut(StoryRef::Body, &Path::top(n + 1)).unwrap();
        next.props.keep_lines = Some(true);
        next.props.borders = Some(Borders::all(Border::single(border_width)));
        let paged = layout(&doc, &mut LayoutCache::new(), &LayoutOptions::default());
        let (prior, kept) = (paged.caret(&body(n, 0))?, paged.caret(&body(n + 1, 0))?);
        (kept.page > prior.page).then_some((paged, kept.page, kept.top))
    });
    let (paged, page, top) = on_new_page.expect("a boundary where the next paragraph must be moved as a unit");
    assert_eq!(horizontal_borders(&paged, page, border_width).filter(|edge| *edge < top).count(), 1);
}

#[test]
fn a_joined_first_line_below_the_shared_line_does_not_cut_the_line_above() {
    let wide_word = format!("{} next", "W".repeat(48));
    let mut example = Example::new("First", &wide_word);
    super::in_wrap_test_font(&mut example.doc);
    example.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.indent_left = Some(20.0);
    let paged = example.arrange();
    let lines = hit::page_lines(&paged.pages[0], StoryRef::Body);
    let previous = lines.iter().find(|line| line.source.path == &example.location(0)).unwrap();
    let next = lines.iter().find(|line| line.source.path == &example.location(1) && line.source.li == 0).unwrap();
    assert!(next.top - previous.top > 1.0);
    assert!(previous.right + 0.5 >= paged.caret(&body(0, 5)).unwrap().x);
}

#[test]
fn a_joined_paragraphs_drawings_are_relative_to_the_shared_line() {
    let mut example = Example::new("First", "Second\nLast");
    super::text_box_at(
        &mut example.doc,
        &body(1, 0),
        "Box",
        100.0,
        40.0,
        Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 200.0, dist: 0.0, ..Default::default() },
    );
    let example = example.table(None);
    let paged = example.arrange();
    let lines = hit::page_lines(&paged.pages[0], StoryRef::Body);
    let start = lines.iter().find(|line| line.source.path == &example.location(0)).unwrap();
    let box_top = paged.pages[0]
        .items
        .iter()
        .find_map(|item| if let Placed::Lines { story: StoryRef(Some(_)), y, .. } = item { Some(*y) } else { None })
        .expect("the anchored box must be laid out");
    assert!(box_top < start.top + 12.0, "box at {box_top} instead of the shared line at {}", start.top);
}

#[test]
fn a_margin_anchored_frame_in_a_cell_joins_after_a_hidden_mark() {
    let mut example = Example::new("Leading", "Margin frame");
    example.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.frame = Some(TextFrame {
        horizontal: From::from((0., None, "page".into(), 0.)),
        vertical: From::from((0., None, "margin".into(), 0.)),
        ..Default::default()
    });
    let example = example.table(None);
    let paged = example.arrange();
    let items = &paged.pages[0].items;
    let tops = [0, 1].map(|i| {
        let wanted = example.location(i);
        items
            .iter()
            .find_map(|item| {
                if let Placed::Lines { story: StoryRef::Body, y, path, .. } = item
                    && path == &wanted
                {
                    Some(*y)
                } else {
                    None
                }
            })
            .unwrap()
    });
    assert!((tops[0] - tops[1]).abs() < 1.0, "cell lines at {tops:?}");
}

#[test]
fn a_text_frame_after_a_hidden_mark_is_not_joined() {
    let anchored = || TextFrame {
        horizontal: From::from((0., Some("right".into()), "text".into(), 0.)),
        vertical: From::from((0., None, "text".into(), 0.)),
        wrap: "around".into(),
        ..Default::default()
    };
    for inherit in [true, false] {
        let mut example = Example::new("Prelude", "Following");
        let list = Arc::make_mut(&mut example.doc.numbering).add_list(ListKind::Numbered);
        for i in 0..2 {
            example.doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap().props.numbering = Some(NumRef::new(list, 0));
        }
        let frame = anchored();
        let (i, direct) = if inherit {
            (0, {
                let (value_w, value_h, mut frame) = (Some(0.0), Some(0.0), anchored());
                frame.extent.w = value_w;
                frame.extent.h = value_h;
                frame
            })
        } else {
            (1, anchored())
        };
        example.doc.para_mut(StoryRef::Body, &Path::top(i)).unwrap().props.frame = Some(direct);
        let example = example.table(inherit.then_some(frame));
        let wanted = example.location(1);
        let lines = example.arrange();
        assert!(
            lines.pages[0].items.iter().any(|item| matches!(
                item, Placed::Lines { path, para, .. } if path == &wanted && para.label.is_some()
            )),
            "the framed list item needs a visible label, including a frame inherited from its table style"
        );
    }
}

#[test]
fn a_joined_paragraphs_later_lines_start_below_a_taller_shared_line() {
    let ordinary = [None, Some(LineSpacing::fixed(12.0)), Some(LineSpacing::minimum(12.0)), Some(LineSpacing::Multiple(2.0))];
    let after = "paragraph text ".repeat(42);
    for table in [false, true] {
        let spaced = ordinary.into_iter().flat_map(|spacing| [false, true].map(move |border| (spacing, border, None)));
        let tall_word = [60, 70, 80].map(|i| (None, false, Some(i)));
        for (spacing, border, zoom) in spaced.chain(tall_word) {
            let mut example = Example::new("Heading", &after);
            example.doc.format_range(&body(0, 0), &body(0, 7), &|c| c.size = Some(40.0)).unwrap();
            if let Some(i) = zoom {
                example.doc.format_range(&body(1, i), &body(1, i + 4), &|c| c.size = Some(30.0)).unwrap();
            }
            if border {
                example.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props.borders =
                    Some(Borders { outer: [None, None, Some(Border::single(1.5).with_spacing(4.0)), None], ..Default::default() });
            }
            example.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.line_spacing = spacing;
            if table {
                example = example.table(None);
            }
            let paged = example.arrange();
            let lines = hit::page_lines(&paged.pages[0], StoryRef::Body);
            let heading = lines.iter().find(|l| l.source.path == &example.location(0)).unwrap();
            let first = lines.iter().find(|l| l.source.path == &example.location(1) && l.source.li == 0).unwrap();
            let minimum_top = horizontal_borders(&paged, 0, 1.5).fold(heading.bottom, f32::max);
            assert!(first.top < heading.bottom - 1.0, "the first lines of the paragraphs share a row");
            assert!(!border || minimum_top > heading.bottom, "the bottom border extends below the shared row");
            let following: Vec<_> = lines.iter().filter(|l| l.source.path == &example.location(1) && l.source.li != 0).collect();
            assert!(following.len() >= 2);
            assert!(
                following.iter().all(|l| l.top + 0.01 >= minimum_top),
                "a continuation started above {minimum_top}, table {table}, spacing {spacing:?}, border {border}, enlarged word {zoom:?}"
            );
        }
    }
}

#[test]
fn a_style_separator_keeps_the_shared_line_when_hidden_text_is_shown() {
    let mut example = Example::new("Heading", "Body");
    example.doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().mark.spec_vanish = Some(true);
    let opts = LayoutOptions { show_hidden: true, ..Default::default() };
    let paged = example.arrange_with(opts);
    let a = paged.caret(&body(0, 0)).unwrap();
    let b = paged.caret(&body(1, 0)).unwrap();
    assert!((a.top - b.top).abs() < 1.0);
}
