//! Fit to page by scaling editable stories and the styles they inherit.
use crate::{
    Block, Blocks, Document, Paragraph, Table,
    edit::{each_para, each_para_mut},
    para::InlineObject,
    parts::PartKind,
    props::{CharProps, DEFAULT_FONT_SIZE, LineSpacing, ParaProps},
    styles::{PartSet, StyleSheet, TableStyleProps},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    slice::IterMut,
    sync::Arc,
};

/// Saved inputs and results used to restore the original typography on request.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FitState {
    pub cum_delta: f32,
    pub cum_space: f32,
    pub reduced_font_sizes: Vec<f32>,
    pub reduced_line_spacings: Vec<LineSpacing>,
    pub reduced_paragraph_spacings: Vec<f32>,
    pub original_font_sizes: Vec<f32>,
    pub original_line_spacings: Vec<LineSpacing>,
    pub original_paragraph_spacings: Vec<f32>,
    pub original_font_locations: BTreeMap<String, f32>,
    pub original_line_spacing_locations: BTreeMap<String, LineSpacing>,
    pub original_paragraph_spacing_locations: BTreeMap<String, f32>,
}

#[derive(Clone, Copy)]
struct Reduction {
    points: f32,
    factor: f32,
}

impl Reduction {
    fn from_inputs(points: f32, factor: f32) -> Option<Self> {
        if !points.is_finite() || !factor.is_finite() {
            return None;
        }
        let adjustment = Self { points: points.max(0.), factor: factor.clamp(0.1, 1.) };
        (adjustment.points > 0. || 1. - adjustment.factor >= f32::EPSILON).then_some(adjustment)
    }
    fn spacing_enabled(self) -> bool {
        self.factor < 1.0 - f32::EPSILON
    }

    fn font(self, original: f32) -> f32 {
        if self.points == 0. {
            return original;
        }
        let requested = (original - self.points).clamp(4., 1638.);
        upward(requested, 2., 0.).min(original)
    }

    fn gap(self, original: f32) -> f32 {
        let original = original.max(0.);
        let reduced = (original * self.factor).clamp(0., 1584.);
        upward(reduced, 100., 0.0001).min(original)
    }

    fn line(self, setting: LineSpacing) -> LineSpacing {
        let scale = self.factor.max(0.94);
        let fixed = |original: f32| {
            let target = (original * self.factor).max(original * 0.94).clamp(0., 1584.);
            upward(target, 2., 0.).min(original)
        };
        match setting {
            LineSpacing::Physical { length: value, exact: false } => LineSpacing::minimum(fixed(value)),
            LineSpacing::Physical { length: value, exact: true } => LineSpacing::fixed(fixed(value)),
            LineSpacing::Multiple(value) => {
                let target = if value >= 0. { value * scale } else { (value * self.factor).max(value * 0.94) };
                LineSpacing::Multiple(upward(target.clamp(0.5, 132.), 100., 0.).min(value))
            }
        }
    }

    fn character(self, properties: &mut CharProps) {
        if self.points == 0. {
            return;
        }
        for size in [&mut properties.size, &mut properties.size_cs].into_iter().flatten() {
            *size = self.font(*size);
        }
    }

    fn paragraph(self, properties: &mut ParaProps) {
        if !self.spacing_enabled() {
            return;
        }
        for gap in [&mut properties.space_before, &mut properties.space_after].into_iter().flatten() {
            *gap = self.gap(*gap);
        }
        properties.line_spacing = properties.line_spacing.map(|current| self.line(current));
    }

    fn styles(self, stylesheet: &mut StyleSheet) {
        if self.points > 0. {
            stylesheet.default_chr.size.get_or_insert(DEFAULT_FONT_SIZE);
            self.character(&mut stylesheet.default_chr);
        }
        self.paragraph(&mut stylesheet.default_para);
        for style in &mut stylesheet.styles {
            let is_header_footer = [&style.id, &style.name].into_iter().any(|s| s.eq_ignore_ascii_case("header") || s.eq_ignore_ascii_case("footer"));
            if is_header_footer {
                continue;
            }
            self.character(&mut style.chr);
            self.paragraph(&mut style.para);
            if self.points > 0.
                && let Some(parts) = &mut style.table
            {
                for props in [
                    &mut parts.header_chr,
                    &mut parts.band_chr,
                    &mut parts.first_col_chr,
                    &mut parts.last_col_chr,
                    &mut parts.total_chr,
                    &mut parts.col_band_chr,
                ]
                .into_iter()
                .chain(parts.regions.values_mut().map(|region| &mut region.chr))
                {
                    self.character(props);
                }
            }
        }
    }

    fn editable(self, blocks: &mut Blocks) {
        for block in blocks {
            each_para_mut(Arc::make_mut(block), 0, &mut |para| {
                self.paragraph(&mut para.props);
                for chr in std::iter::once(&mut para.mark).chain(para.runs.iter_mut().map(|run| &mut run.props)) {
                    self.character(chr);
                }
                para.touch();
            });
        }
    }
}

fn upward(value: f32, increments: f32, tolerance: f32) -> f32 {
    (value * increments - tolerance).ceil() / increments
}

fn frame_story(kind: PartKind) -> bool {
    matches!(kind, PartKind::Header | PartKind::Footer)
}

/// The set of text stories reached from page headers and footers. A visited
/// set also handles linked frames with missing targets or cycles.
pub fn header_footer_text_boxes(doc: &Document) -> BTreeSet<u32> {
    fn inspect(blocks: &Blocks, add: &mut impl FnMut(u32)) {
        for block in blocks {
            each_para(block, 0, &mut |paragraph| {
                for object in &paragraph.objects {
                    match object {
                        InlineObject::Shape { story: Some(id), .. } => add(*id),
                        InlineObject::Group { .. } => object.text_boxes().into_iter().for_each(&mut *add),
                        _ => {}
                    }
                }
            });
        }
    }
    fn queue(id: u32, visited: &mut BTreeSet<u32>, pending: &mut Vec<u32>) {
        if visited.insert(id) {
            pending.push(id);
        }
    }
    let mut discovered = BTreeSet::new();
    let mut pending = Vec::new();
    for part in doc.parts.values().filter(|part| frame_story(part.kind)) {
        inspect(&part.blocks, &mut |id| queue(id, &mut discovered, &mut pending));
    }
    while let Some(id) = pending.pop() {
        if let Some(part) = doc.parts.get(&id) {
            let mut add = |next| queue(next, &mut discovered, &mut pending);
            if let Some(next) = part.body.next {
                add(next);
            }
            inspect(&part.blocks, &mut add);
        }
    }
    discovered
}

struct CellFormat {
    style: Arc<TableStyleProps>,
    text: CharProps,
}

type CellBlocks<'a> = Box<dyn Iterator<Item = (Option<CellFormat>, &'a mut Blocks)> + 'a>;

fn table_cells<'a>(table: &'a mut Table, styles: &StyleSheet) -> CellBlocks<'a> {
    let inherited = table.props.style.as_deref().and_then(|id| styles.table_style(id)).map(Arc::new);
    let look = table.props.look;
    let row_count = table.rows.len();
    let columns = if inherited.is_some() { table.cols() } else { 0 };
    Box::new(table.rows.iter_mut().enumerate().flat_map(move |(r, row)| {
        let first = row.first_grid();
        let st = inherited.clone();
        row.cells.iter_mut().scan(first, move |position, cell| {
            let span = cell.span();
            let column = *position;
            *position = position.saturating_add(span);
            let style = st.as_ref().map(|style| {
                let sizes = (style.parts.band_size.unwrap_or(0), style.parts.col_band_size.unwrap_or(0));
                let selection = PartSet::of_cell(&look, sizes, (r, row_count), (column, span, columns));
                let mut text = style.text.run.clone();
                for part in selection.iter() {
                    text.overlay(&style.part(part).chr);
                }
                CellFormat { style: style.clone(), text }
            });
            Some((style, &mut cell.blocks))
        })
    }))
}

#[allow(clippy::large_enum_variant, reason = "Keep the current cell formatting in the depth stack without a heap allocation for each cell")]
enum Cursor<'a> {
    Story { blocks: IterMut<'a, Arc<Block>>, format: Option<CellFormat> },
    Cells(CellBlocks<'a>),
}

fn retain_story(story: &mut Blocks, original: &StyleSheet, adjustment: Reduction) {
    let mut stack = vec![Cursor::Story { blocks: story.iter_mut(), format: None }];
    while let Some(frame) = stack.last_mut() {
        match frame {
            Cursor::Story { blocks, format } => match blocks.next().map(Arc::make_mut) {
                Some(Block::Grid(table)) => stack.push(Cursor::Cells(table_cells(table, original))),
                Some(Block::Text(para)) => materialize(para, original, format.as_ref(), adjustment),
                None => {
                    stack.pop();
                }
            },
            Cursor::Cells(cells) => {
                if let Some((format, content)) = cells.next() {
                    stack.push(Cursor::Story { blocks: content.iter_mut(), format });
                } else {
                    stack.pop();
                }
            }
        }
    }
}

fn materialize(para: &mut Paragraph, styles: &StyleSheet, format: Option<&CellFormat>, adjustment: Reduction) {
    if adjustment.points > 0. {
        let style = para.props.style.as_deref();
        let table = format.map(|cell| &cell.text);
        for props in std::iter::once(&mut para.mark).chain(para.runs.iter_mut().map(|run| &mut run.props)) {
            if props.size.is_none() || props.size_cs.is_none() {
                let defaults = styles.resolve_char_in(style, table, props);
                props.size.get_or_insert(defaults.size);
                props.size_cs.get_or_insert(defaults.size_cs);
            }
        }
    }
    if adjustment.spacing_enabled() {
        let p = &mut para.props;
        if p.space_before.is_none() || p.space_after.is_none() || p.line_spacing.is_none() {
            let original = styles.resolve_para_in(p, format.map(|cell| &cell.style.text.paragraph));
            p.space_before.get_or_insert(original.space_before);
            p.space_after.get_or_insert(original.space_after);
            p.line_spacing.get_or_insert(original.line_spacing);
        }
    }
}

/// Reduce fonts and paragraph spacing while preserving the layout of page
/// framing and comments, even where these stories inherit edited styles.
pub fn fit_document_typography(doc: &mut Document, delta_pt: f32, space_factor: f32) {
    let Some(adjustment) = Reduction::from_inputs(delta_pt, space_factor) else { return };
    let owned_boxes = header_footer_text_boxes(doc);
    let keep = |id: &u32, kind| frame_story(kind) || kind == PartKind::Comment || owned_boxes.contains(id);
    for (id, part) in &mut doc.parts {
        if keep(id, part.kind) {
            retain_story(&mut part.blocks, &doc.styles, adjustment);
        }
    }
    adjustment.styles(Arc::make_mut(&mut doc.styles));
    adjustment.editable(&mut doc.body);
    for (id, part) in &mut doc.parts {
        if !keep(id, part.kind) {
            adjustment.editable(&mut part.blocks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        para_block,
        styles::{Style, StyleKind, TableStyleParts},
        tests::text_box,
    };

    fn text(value: &str, size: Option<f32>) -> Paragraph {
        Paragraph::with_text(value, CharProps { size, ..CharProps::default() })
    }

    fn first_story(doc: &Document, id: u32) -> &Paragraph {
        doc.parts[&id].blocks[0].as_para().unwrap()
    }

    #[test]
    fn inherited_and_direct_font_hierarchy_shifts_together() {
        let mut doc = Document::from_text("title\nbody\nprefix");
        for (block, id) in doc.body.iter_mut().zip(["Heading1", "Normal", "Normal"]) {
            let Block::Text(para) = Arc::make_mut(block) else { panic!("expected paragraph") };
            para.props.style = Some(id.into());
        }
        let Block::Text(tail) = Arc::make_mut(&mut doc.body[2]) else { panic!("expected paragraph") };
        tail.insert_text(tail.len(), " 24-point words", &CharProps { size: Some(24.), ..Default::default() }).unwrap();
        let level = |doc: &Document, id| doc.styles.resolve_char(Some(id), &CharProps::default()).size;
        let before = [level(&doc, "Heading1"), level(&doc, "Normal")];
        fit_document_typography(&mut doc, 0.5, 1.);
        let after = [level(&doc, "Heading1"), level(&doc, "Normal")];
        assert_eq!(after, before.map(|points| points - 0.5));
        assert_eq!(after[0] - after[1], before[0] - before[1]);
        assert_eq!(doc.body[2].as_para().unwrap().runs[1].props.size, Some(23.5));
    }

    #[test]
    fn protected_headers_and_footers_keep_direct_and_inherited_fonts() {
        let mut doc = Document::from_text("body");
        let header = doc.add_part(PartKind::Header, vec![para_block(text("header", Some(10.)))]);
        let footer = doc.add_part(PartKind::Footer, vec![para_block(text("footer", None))]);
        let original = doc.styles.resolve_char(None, &CharProps::default()).size;
        fit_document_typography(&mut doc, 0.5, 1.);
        assert_eq!(first_story(&doc, header).runs[0].props.size, Some(10.));
        assert_eq!(first_story(&doc, footer).runs[0].props.size, Some(original));
        assert_eq!(doc.styles.resolve_char(None, &CharProps::default()).size, original - 0.5);
    }

    #[test]
    fn notes_and_table_cells_use_editable_typography() {
        let mut doc = Document::new();
        let note = doc.add_part(PartKind::Footnote, vec![para_block(text("note", Some(10.)))]);
        let mut table = Table::new(1, 1, 80.);
        table.rows[0].cells[0].blocks = vec![para_block(text("quantity", Some(12.)))];
        doc.body = vec![Arc::new(Block::Grid(table))];
        fit_document_typography(&mut doc, 0.5, 1.);
        assert_eq!(first_story(&doc, note).runs[0].props.size, Some(9.5));
        let cell = &doc.body[0].as_table().unwrap().rows[0].cells[0];
        assert_eq!(cell.blocks[0].as_para().unwrap().runs[0].props.size, Some(11.5));
    }

    #[test]
    fn the_font_floor_respects_existing_small_and_fractional_sizes() {
        let mut doc = Document::new();
        let mut para = text("small", Some(4.2));
        para.insert_text(5, " floor", &CharProps { size: Some(4.), ..Default::default() }).unwrap();
        doc.body = vec![para_block(para)];
        fit_document_typography(&mut doc, 1., 1.);
        assert!(doc.body[0].as_para().unwrap().runs.iter().all(|run| run.props.size == Some(4.)));
        for (points, delta, expected) in [(2., 0.5, 2.), (3., 0.5, 3.), (5., 0.5, 4.5), (12., 0.3, 12.), (2., 0., 2.)] {
            assert_eq!(Reduction { points: delta, factor: 1. }.font(points), expected);
        }
    }

    #[test]
    fn identity_and_non_finite_inputs_do_not_mutate_document_or_shared_styles() {
        let mut doc = Document::from_text("a\nb");
        doc.add_part(PartKind::Header, vec![para_block(text("frame", None))]);
        doc.add_part(PartKind::Footnote, vec![para_block(text("note", None))]);
        let before = doc.clone();
        for (delta, factor) in [(0., 1.), (f32::NAN, 0.9), (1., f32::INFINITY)] {
            fit_document_typography(&mut doc, delta, factor);
            assert_eq!(doc, before);
            assert!(Arc::ptr_eq(&doc.styles, &before.styles));
        }
    }

    #[test]
    fn spacing_compresses_without_rounding_an_unaffected_font() {
        let mut doc = Document::new();
        let mut para = text("paragraph", Some(9.3));
        para.props.space_before = Some(18.);
        para.props.space_after = Some(12.);
        para.props.line_spacing = Some(LineSpacing::Multiple(1.15));
        doc.body = vec![para_block(para)];
        fit_document_typography(&mut doc, 0., 0.9);
        let props = &doc.body[0].as_para().unwrap();
        assert_eq!(props.runs[0].props.size, Some(9.3));
        assert_eq!(
            (props.props.space_before, props.props.space_after, props.props.line_spacing),
            (Some(16.2), Some(10.8), Some(LineSpacing::Multiple(1.09)))
        );
    }

    #[test]
    fn spacing_rounds_toward_the_original_when_the_request_falls_between_units() {
        for (value, factor, expected) in
            [(0.019, 0.94, 0.019), (18., 0.9, 16.2), (0., 0.9, 0.), (0.3, 0.94, 0.29), (12., 0.94, 11.28), (0., 0.94, 0.)]
        {
            assert_eq!(Reduction { points: 0., factor }.gap(value), expected);
        }
        let tiny = Reduction { points: 0., factor: 0.94 }.gap(0.26);
        assert!(tiny > 0. && tiny <= 0.26);
        for (line, factor, wanted) in [
            (LineSpacing::fixed(7.5), 0.9, LineSpacing::fixed(7.5)),
            (LineSpacing::fixed(10.), 0.9, LineSpacing::fixed(9.5)),
            (LineSpacing::fixed(7.45), 0.94, LineSpacing::fixed(7.45)),
            (LineSpacing::fixed(10.), 0.94, LineSpacing::fixed(9.5)),
            (LineSpacing::Multiple(0.942), 0.94, LineSpacing::Multiple(0.89)),
            (LineSpacing::Multiple(1.), 0.5, LineSpacing::Multiple(0.94)),
        ] {
            assert_eq!(Reduction { points: 0., factor }.line(line), wanted);
        }
    }

    #[test]
    fn header_frames_and_their_linked_cycles_keep_typography() {
        let mut doc = Document::new();
        doc.body = vec![para_block(text("story", Some(12.)))];
        let lead = doc.add_part(PartKind::TextBox, vec![para_block(text("top frame", Some(14.)))]);
        let linked = doc.add_part(PartKind::TextBox, vec![para_block(text("linked frame", Some(15.)))]);
        let body_box = doc.add_part(PartKind::TextBox, vec![para_block(text("body frame", Some(16.)))]);
        doc.parts.get_mut(&lead).unwrap().body.next = Some(linked);
        doc.parts.get_mut(&linked).unwrap().body.next = Some(lead);
        let mut header = text("head", Some(10.));
        header.insert_object(header.len(), text_box(lead), &CharProps::default()).unwrap();
        doc.add_part(PartKind::Header, vec![para_block(header)]);
        assert_eq!(header_footer_text_boxes(&doc), [lead, linked].into_iter().collect());
        fit_document_typography(&mut doc, 2., 1.);
        assert_eq!(doc.body[0].as_para().unwrap().runs[0].props.size, Some(10.));
        for (part, expected) in [(lead, 14.), (linked, 15.), (body_box, 14.)] {
            assert_eq!(first_story(&doc, part).runs[0].props.size, Some(expected));
        }
    }

    #[test]
    fn comment_story_freezes_original_inheritance_before_shared_style_changes() {
        let mut doc = Document::new();
        Arc::make_mut(&mut doc.styles).upsert(Style {
            id: "NoteComment".into(),
            name: "Comment note".into(),
            kind: StyleKind::Paragraph,
            chr: CharProps { size: Some(12.), ..Default::default() },
            para: ParaProps { space_after: Some(6.), line_spacing: Some(LineSpacing::Multiple(1.2)), ..Default::default() },
            ..Default::default()
        });
        let note =
            doc.add_part(PartKind::Comment, vec![para_block(text("default", None).styled("NoteComment")), para_block(text("direct", Some(8.)))]);
        fit_document_typography(&mut doc, 1., 0.94);
        let p = first_story(&doc, note);
        assert_eq!(doc.styles.get("NoteComment").unwrap().chr.size, Some(11.));
        assert_eq!(p.runs[0].props.size, Some(12.));
        assert_eq!((p.props.space_after, p.props.line_spacing), (Some(6.), Some(LineSpacing::Multiple(1.2))));
        assert_eq!(doc.parts[&note].blocks[1].as_para().unwrap().runs[0].props.size, Some(8.));
    }

    #[test]
    fn preserved_header_tables_resolve_styled_cells() {
        let mut doc = Document::new();
        Arc::make_mut(&mut doc.styles).upsert(Style {
            id: "GridHeadline".into(),
            name: "Header cells".into(),
            kind: StyleKind::Table,
            chr: CharProps { size: Some(9.), ..Default::default() },
            table: Some(TableStyleParts::default()),
            ..Default::default()
        });
        let mut table = Table::new(1, 1, 100.);
        table.props.style = Some("GridHeadline".into());
        table.rows[0].cells[0].blocks = vec![para_block(text("table heading", None))];
        let id = doc.add_part(PartKind::Header, vec![Arc::new(Block::Grid(table))]);
        fit_document_typography(&mut doc, 1., 0.95);
        let row = &doc.parts[&id].blocks[0].as_table().unwrap().rows[0];
        assert_eq!(row.cells[0].blocks[0].as_para().unwrap().runs[0].props.size, Some(9.));
    }
}
