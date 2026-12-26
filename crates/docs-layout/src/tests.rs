use super::*;
use skaf_docs_model::fill::Fill;
use skaf_docs_model::para::{Float, InlineObject, ShapeKind};
use skaf_docs_model::props::{Align, Border, BorderStyle, Borders, ParaProps, TextDirection};
use skaf_docs_model::{Pos, Table};

mod autospace;
mod page_contracts;
use page_contracts::{equation_numbers, flat, note_pieces, para_boxes, para_pieces, para_props};
mod balanced_tail;
mod bidi;
mod budget;
mod cell_floats;
mod cell_geometry;
mod cell_para_shading;
mod combining_marks;
mod complex;
mod connector_arrows;
mod cursor_and_cache;
mod float_flow;
mod floating_tables;
mod flow_anchors;
use float_flow::ink_end;
mod decorations;
mod float_space_before;
mod float_top;
mod font_selection;
mod form_fields;
mod format_marks;
mod grid;
mod header_legacy_float;
mod initial_letters;
mod inline_metrics;
mod inline_table_wrap;
mod paragraph_borders;
use self::rect_shape as picture;
mod joined;
mod joint_paragraphs;
mod justification;
mod keep_next_section;
mod ligature;
mod line_breaks;
use line_breaks::body_lines;
mod line_end_kern;
mod line_numbers;
pub(crate) mod linear;
mod list_marks;
mod merge_contract;
mod missing_glyphs;
mod nbsp;
mod nested_cant_split;
mod nested_table;
mod numeral;
mod page_geometry;
mod pagination_fixtures;
mod turned_cells;
use pagination_fixtures::{assert_pagination_fixture_font, pagination_filler_leaving, pagination_fixture_diagnostics, pagination_fixture_document};
mod note_anchors;
mod pages;
mod picture_glue;
mod picture_glue_touching;
mod row_splits;
mod section_markers;
mod section_parity;
mod spacing;
mod styleref;
mod table_contact;
mod table_first_line;
mod table_grid_contract;
mod table_headers;
mod table_styles;
mod tabs_geometry;
use table_grid_contract::cell_rect;
use table_styles::cell_para;
mod text_box_hits;
use text_box_hits::{box_rect, text_box, text_box_at};
mod textbox;
mod times_twin_fallback;
mod tracked_effects;
mod vertical;
mod word_measurement;
pub(crate) use word_measurement::{SCALE, cost_ratio, layout_time_ratio};

const WRAP_TEST_FONT: &str = "Source Sans 3";

/// Render each fixture with a fresh cache so assertions never depend on test order.
fn lay(doc: &Document) -> DocLayout {
    layout(doc, &mut LayoutCache::new(), &Default::default())
}

/// Use the bundled family for width-sensitive line break fixtures.
pub(super) fn in_wrap_test_font(doc: &mut Document) {
    if doc.styles.default_chr.font.as_deref() != Some(WRAP_TEST_FONT) {
        let defaults = &mut Arc::make_mut(&mut doc.styles).default_chr;
        defaults.font = Some(WRAP_TEST_FONT.to_owned());
    }
}

fn lines_of(view: &DocLayout) -> usize {
    view.pages
        .iter()
        .flat_map(|page| &page.items)
        .filter_map(|item| match item {
            Placed::Lines { l0, l1, .. } => Some(l1 - l0),
            _ => None,
        })
        .sum()
}

fn footnote(doc: &mut Document, location: &Pos, content: &str) -> u32 {
    use skaf_docs_model::{PartKind, para::NoteKind};
    let paragraph = Paragraph::with_text(content, Default::default());
    let id = doc.add_part(PartKind::Footnote, vec![skaf_docs_model::para_block(paragraph)]);
    let reference = InlineObject::NoteRef { id, kind: NoteKind::Footnote, custom: String::new() };
    doc.insert_object(location, reference, &Default::default()).expect("insert the test footnote reference");
    id
}

fn page_float(x: f32, y: f32) -> skaf_docs_model::para::Float {
    use skaf_docs_model::para::{Anchor, Float, Wrap};
    Float { x, y, dist: 0.0, h_rel: Anchor::Page, v_rel: Anchor::Page, wrap: Wrap::InFrontOfText, ..Default::default() }
}

pub(super) fn rect_shape(width: f32, height: f32, anchor: Float) -> InlineObject {
    unpainted_shape((width, height), ShapeKind::Rectangle, anchor, None)
}

fn text_box_shape((width, height): (f32, f32), story: u32) -> InlineObject {
    unpainted_shape((width, height), ShapeKind::TextBox, Float::default(), Some(story))
}

fn unpainted_shape((w, h): (f32, f32), kind: ShapeKind, float: Float, story: Option<u32>) -> InlineObject {
    InlineObject::Shape {
        kind,
        w,
        h,
        story,
        float,
        // Geometry fixtures need the outline width but leave the outline unpainted.
        stroke_width: 1.0,
        stroke: None,
        fill: None,
        extra: Default::default(),
        freeform: None,
        effects: Default::default(),
    }
}

pub(super) fn shapes(items: &[Placed]) -> Vec<Rect> {
    let mut rectangles = Vec::new();
    for item in items {
        if let Placed::Shape { rect, .. } = item {
            rectangles.push(*rect);
        }
    }
    rectangles
}

fn first_line_top(items: &[Placed]) -> f32 {
    for piece in items {
        if let Placed::Lines { y, story: StoryRef::Body, .. } = piece {
            return *y;
        }
    }
    panic!("expected body text on the page");
}

mod shape_alpha;
