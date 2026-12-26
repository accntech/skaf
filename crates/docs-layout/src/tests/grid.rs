//! Physical grid pitch controls line positions without relying on font metrics.

use std::sync::Arc;

use skaf_docs_model::{
    Document, Path, Pos, StoryRef,
    props::LineSpacing,
    section::{DocGrid, DocGridType},
};

use super::{DocLayout, Placed, body_lines, lay};
use crate::para::{Grid, ParaLayout};

const PITCH: f32 = 18.;

fn with_grid(text: &str, kind: DocGridType, spacing: i32) -> Document {
    let mut document = Document::from_text(text);
    for index in 0..document.body.len() {
        let paragraph = document.para_mut(StoryRef::Body, &Path::top(index)).unwrap();
        paragraph.props.line_spacing = Some(LineSpacing::Multiple(1.));
        paragraph.props.space_before = Some(0.);
        paragraph.props.space_after = Some(0.);
    }
    document.last_section.doc_grid = Some(DocGrid { kind, line_pitch: PITCH, char_space: spacing });
    document
}

fn first_paragraph(layout: &DocLayout) -> &ParaLayout {
    layout.pages[0]
        .items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { para, .. } => Some(para.as_ref()),
            _ => None,
        })
        .unwrap()
}

fn paragraph_tops(layout: &DocLayout) -> Vec<(Path, f32)> {
    layout.pages[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { path, y, .. } => Some((path.clone(), *y)),
            _ => None,
        })
        .collect()
}

fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 0.01, "{a} vs {b}");
}

#[test]
fn line_pitch_sets_height_and_the_number_of_lines_on_the_page() {
    crate::test_fonts();
    let text = "Grid row\n".repeat(79) + "Final row";
    let mut document = with_grid(&text, DocGridType::Lines, 0);
    let layout = lay(&document);
    let snapped = first_paragraph(&layout).lines[0].height;
    let usable = document.last_section.page_h - document.last_section.margin_top - document.last_section.margin_bottom;
    assert_eq!(paragraph_tops(&layout).len(), (usable / snapped + 0.001).floor() as usize);
    for page in &layout.pages {
        for item in &page.items {
            if let Placed::Lines { para, l0, l1, .. } = item {
                for line in &para.lines[*l0..*l1] {
                    let cells = line.height / PITCH;
                    assert!(cells >= 1. && (cells - cells.round()).abs() < 0.001, "{}", line.height);
                }
            }
        }
    }
    for index in 0..document.body.len() {
        document.para_mut(StoryRef::Body, &Path::top(index)).unwrap().props.snap_to_grid = Some(false);
    }
    let natural = lay(&with_grid(&text, DocGridType::Default, 0));
    assert_eq!(first_paragraph(&lay(&document)).lines[0].height, first_paragraph(&natural).lines[0].height);
}

fn second_paragraph_step(kind: DocGridType, before: Option<f32>) -> f32 {
    let mut document = with_grid("A\nB", kind, 0);
    let paragraph = document.para_mut(StoryRef::Body, &Path::top(1)).unwrap();
    paragraph.props.space_before = Some(5.);
    paragraph.props.space_before_lines = before;
    let positions = paragraph_tops(&lay(&document));
    positions[1].1 - positions[0].1
}

#[test]
fn line_based_spacing_wins_when_nonzero_and_uses_the_document_pitch() {
    for kind in [DocGridType::Default, DocGridType::Lines, DocGridType::LinesAndChars, DocGridType::SnapToChars] {
        let unit = if kind == DocGridType::Default { 12. } else { PITCH };
        let reference = second_paragraph_step(kind, None);
        for n in [0., 0.5, 1.] {
            let measured = second_paragraph_step(kind, Some(n));
            close(measured - reference, if n == 0. { 0. } else { n * unit - 5. });
        }
    }
}

#[test]
fn ideographs_use_grid_cells_without_changing_latin_advances() {
    crate::test_fonts();
    let text = "日本語の文書abc";
    let mut document = with_grid(text, DocGridType::Lines, 0);
    let size = Grid::reference_cell_size(&document);
    let char_pitch = size + 2.5;
    document.last_section.doc_grid.as_mut().unwrap().char_space = DocGrid::char_space_for(char_pitch, size);
    let natural = lay(&document);
    document.last_section.doc_grid.as_mut().unwrap().kind = DocGridType::LinesAndChars;
    let layout = lay(&document);
    close(document.last_section.grid_char_pitch(size).unwrap(), char_pitch);
    let paragraph = first_paragraph(&layout);
    let positions = &paragraph.lines[0].xs;
    let plain = first_paragraph(&natural);
    let begins_latin = text.find('a').unwrap();
    for (i, cluster) in paragraph.clusters.iter().enumerate() {
        if cluster.start < begins_latin {
            close(positions[i] - positions[0], i as f32 * char_pitch);
            let padding = if cluster.end == begins_latin { size / 4. } else { 0. };
            close(cluster.adv, char_pitch + padding);
        } else {
            close(cluster.adv, plain.clusters[i].adv);
        }
    }
}

fn restrict_width(doc: &mut Document, width: f32) {
    let right = doc.last_section.text_width() - width;
    let start = Pos::body(0, 0);
    doc.format_paragraphs(&start, &start, &|props| props.indent_right = Some(right)).unwrap();
}

#[test]
fn five_grid_slots_fit_five_letters_even_when_the_font_is_kerned() {
    crate::test_fonts();
    let text = "AVAVAVAVAVAVAVAVAVAV";
    let mut document = with_grid(text, DocGridType::SnapToChars, 0);
    let defaults = &mut Arc::make_mut(&mut document.styles).default_chr;
    defaults.font = Some("Inter".into());
    defaults.kern = Some(1.);
    let mut plain = document.clone();
    plain.last_section.doc_grid = None;
    let wide = lay(&plain);
    let clusters = &first_paragraph(&wide).clusters;
    let pair_adjust = clusters[4].kern;
    assert!(pair_adjust < -0.02);
    restrict_width(&mut plain, clusters[..5].iter().map(|cluster| cluster.adv).sum::<f32>() - pair_adjust / 2.);
    assert_eq!(body_lines(&lay(&plain), text)[0], "AVAV");
    let size = Grid::reference_cell_size(&document);
    document.last_section.doc_grid.as_mut().unwrap().char_space = DocGrid::char_space_for(20., size);
    let cell = document.last_section.grid_char_pitch(size).unwrap();
    restrict_width(&mut document, 5. * cell);
    for enabled in [false, true] {
        Arc::make_mut(&mut document.styles).default_chr.kern = Some(if enabled { 1. } else { 0. });
        assert_eq!(body_lines(&lay(&document), text)[0], "AVAVA");
    }
}

#[test]
fn joined_paragraphs_use_the_same_spacing_in_points_and_in_grid_lines() {
    let mut document = with_grid("Alpha\nBeta\nGamma", DocGridType::Lines, 0);
    document.last_section.doc_grid.as_mut().unwrap().line_pitch = 10.;
    document.para_mut(StoryRef::Body, &Path::top(0)).unwrap().mark.hidden = Some(true);
    document.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.space_after = Some(10.);
    let measured = paragraph_tops(&lay(&document));
    let properties = &mut document.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props;
    properties.space_after = Some(0.);
    properties.space_before_lines = Some(1.);
    properties.space_after_lines = Some(1.);
    let converted = paragraph_tops(&lay(&document));
    assert_eq!(converted.len(), measured.len());
    for ((converted, y), (original, reference)) in converted.iter().zip(&measured) {
        assert_eq!(converted, original);
        close(*y, *reference);
    }
}
