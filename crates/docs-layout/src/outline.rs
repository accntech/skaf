//! Structure and display marks for an outline view of the document body.

use std::{collections::BTreeSet, sync::Arc};

use skaf_docs_geom::Rect;
use skaf_docs_model::{
    Document, Paragraph, StoryRef,
    fill::Fill,
    para::ShapeKind,
    props::{Align, Border, BorderStyle, CharProps, Rgb},
};

use crate::{DocLayout, ParaLayout, Placed};

pub const BODY: u8 = 10;
pub const LEVEL_INDENT: f32 = 21.6;
pub const SYMBOL_W: f32 = 16.0;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct OutlineView<Headings = BTreeSet<usize>> {
    pub collapsed: Headings,
    pub depth: u8,
    presentation: u8,
}

impl<H> OutlineView<H> {
    pub fn with_headings(collapsed: H, depth: u8, first_line: bool, strip_style: bool) -> Self {
        Self { collapsed, depth, presentation: u8::from(first_line) | u8::from(strip_style) << 1 }
    }
    pub const fn first_line_only(&self) -> bool {
        self.presentation & 1 != 0
    }
    pub const fn plain(&self) -> bool {
        self.presentation & 2 != 0
    }
}

impl OutlineView {
    /// Visit each visible heading once and carry its collapsed depth until a sibling or ancestor arrives.
    pub(crate) fn hidden_blocks(&self, levels: &[u8]) -> Vec<bool> {
        let max_level = self.deepest();
        let mut collapsed_depth = None;
        let mut collapsed = self.collapsed.iter().copied().peekable();
        levels
            .iter()
            .enumerate()
            .map(|(index, &level)| {
                while collapsed.peek().is_some_and(|&heading| heading < index) {
                    collapsed.next();
                }
                if collapsed_depth.is_some_and(|depth| level > depth) {
                    return true;
                }
                collapsed_depth = None;
                if level > max_level {
                    return true;
                }
                if level < BODY && collapsed.next_if_eq(&index).is_some() {
                    collapsed_depth = Some(level);
                }
                false
            })
            .collect()
    }
}

impl<H> OutlineView<H> {
    pub fn deepest(&self) -> u8 {
        match self.depth {
            level @ 1..=9 => level,
            _ => BODY,
        }
    }
}

/// Outline numbering is one-based. A paragraph's local properties can override its style.
pub fn para_level(doc: &Document, paragraph: &Paragraph) -> u8 {
    match doc.styles.resolve_para(&paragraph.props).outline_level {
        Some(level @ 0..=8) => level + 1,
        _ => BODY,
    }
}

pub fn levels(doc: &Document) -> Vec<u8> {
    doc.body.iter().map(|block| block.as_para().map_or(BODY, |para| para_level(doc, para))).collect()
}

pub fn subtree_end(levels: &[u8], heading: usize) -> usize {
    let Some(&depth) = levels.get(heading) else { return heading };
    let start = heading + 1;
    if depth >= BODY { start } else { start + levels[start..].iter().take_while(|&&child| child > depth).count() }
}

pub fn has_children(levels: &[u8], heading: usize) -> bool {
    matches!(levels.get(heading..).and_then(|tail| tail.first_chunk::<2>()), Some([depth, child]) if *depth < BODY && depth < child)
}

/// Fill the interval below each visible collapsed heading. Nested collapsed
/// headings in an already hidden interval do not trigger a second walk.
pub fn hidden(levels: &[u8], view: &OutlineView) -> Vec<bool> {
    view.hidden_blocks(levels)
}

pub fn indent(levels: &[u8], index: usize) -> f32 {
    let Some((&level, prior)) = levels.get(..=index).and_then(<[u8]>::split_last) else { return 0. };
    let offset = if level < BODY { level.saturating_sub(1) } else { prior.iter().rfind(|&&depth| depth < BODY).copied().unwrap_or(0) };
    LEVEL_INDENT * f32::from(offset)
}

pub(crate) fn indents(levels: &[u8]) -> Vec<f32> {
    let mut heading = 0;
    levels
        .iter()
        .map(|&level| {
            let depth = if level < BODY {
                heading = level;
                level.saturating_sub(1)
            } else {
                heading
            };
            LEVEL_INDENT * f32::from(depth)
        })
        .collect()
}

/// Remove display styling from a run while retaining properties that control
/// revision display, editing marks, and language processing.
fn without_visual_style(source: &CharProps) -> CharProps {
    let mut result = CharProps::default();
    result.lang.clone_from(&source.lang);
    result.lang_ea.clone_from(&source.lang_ea);
    result.lang_bidi.clone_from(&source.lang_bidi);
    result.link.clone_from(&source.link);
    result.hidden = source.hidden;
    result.no_proof = source.no_proof;
    result.rtl = source.rtl;
    result.cs = source.cs;
    result.del = source.del;
    result.ins = source.ins;
    result
}

pub(crate) fn outline_para(doc: &Document, input: &Paragraph, plain: bool) -> Paragraph {
    let mut para = input.clone();
    let format = &mut para.props;
    format.align = Some(Align::Left);
    format.indent_first = Some(0.);
    format.indent_left = Some(0.);
    format.indent_right = Some(0.);
    format.page_break_before = Some(false);
    format.drop_cap = None;
    if plain {
        format.numbering = format.numbering.or_else(|| doc.styles.resolve_para(&input.props).numbering);
        format.style = None;
        format.outline_level = None;
        format.shading = None;
        format.shading_detail = None;
        format.borders = None;
        para.mark = without_visual_style(&para.mark);
        for run in &mut para.runs {
            run.props = without_visual_style(&run.props);
        }
    }
    para
}

const MARK_GRAY: Rgb = Rgb(110, 110, 110);

pub(crate) fn symbol_items(layout: &Arc<ParaLayout>, x: f32, y: f32, depth: u8, children: bool, collapsed: bool) -> Vec<Placed> {
    let Some(line) = layout.lines.first() else { return Vec::new() };
    let is_heading = depth < BODY;
    let ascent = line.baseline - line.top;
    let cx = x - (SYMBOL_W - 6.);
    let cy = y + 0.62 * ascent.max(4.);
    let radius = if is_heading { 4.6 } else { 2. };
    let mut items = Vec::with_capacity(if is_heading { 2 + usize::from(children) + usize::from(collapsed) } else { 1 });
    items.push(Placed::Shape {
        kind: ShapeKind::Ellipse,
        rect: Rect::new(cx - radius, cy - radius, 2. * radius, 2. * radius),
        fill: Some(Fill::solid(MARK_GRAY)),
        stroke: None,
        stroke_width: 0.,
        freeform: None,
        effects: Default::default(),
        spin: Default::default(),
        extra: Default::default(),
        object: None,
        alt: String::new(),
    });
    if is_heading {
        let white = Border { style: BorderStyle::Single, color: Some(Rgb::WHITE), metrics: From::from((1.1, 0.)) };
        items.push(rule(cx - 2.6, cy, cx + 2.6, cy, white));
        if children {
            items.push(rule(cx, cy - 2.6, cx, cy + 2.6, white));
        }
        if collapsed {
            let end_x = x + line.xs.last().copied().unwrap_or_default().max(12.);
            let baseline = y + ascent + 3.;
            let wave = Border { style: BorderStyle::Wave, color: Some(MARK_GRAY), metrics: From::from((0.75, 0.)) };
            items.push(rule(x, baseline, end_x, baseline, wave));
        }
    }
    items
}

fn rule(x0: f32, y0: f32, x1: f32, y1: f32, border: Border) -> Placed {
    Placed::Rule { x0, y0, x1, y1, border }
}

impl DocLayout {
    pub fn outline_symbol_at(&self, page: usize, x: f32, y: f32) -> Option<usize> {
        for item in &self.pages.get(page)?.items {
            if let Placed::Lines { story: StoryRef::Body, path, para, l0: 0, x: origin_x, y: origin_y, .. } = item
                && let [body] = path.0.as_slice()
                && let Some(line) = para.lines.first()
                && (*origin_x - SYMBOL_W..=*origin_x).contains(&x)
                && (*origin_y..=*origin_y + line.height.max(8.)).contains(&y)
            {
                return Some(*body as usize);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapse_skips_descendants_without_hiding_later_siblings() {
        let tree = [BODY, 1, BODY, 3, 4, BODY, 3, BODY, 1, BODY];
        let view = OutlineView { collapsed: BTreeSet::from([3, 4, 7, 99]), ..Default::default() };
        assert_eq!(hidden(&tree, &view), [false, false, false, false, true, true, false, false, false, false]);
        assert_eq!(subtree_end(&tree, 3), 6);
        assert_eq!(subtree_end(&tree, tree.len()), tree.len());
        assert!(has_children(&tree, 1));
        assert!(!has_children(&tree, usize::MAX));
        assert!(!has_children(&tree, 5));
    }

    #[test]
    fn show_level_and_linear_indent_follow_one_based_headings() {
        let tree = [BODY, 1, 2, BODY, 2, 1, BODY];
        let show_top = OutlineView { depth: 1, ..Default::default() };
        assert_eq!(hidden(&tree, &show_top), [true, false, true, true, true, false, true]);
        let show_subheadings = OutlineView { depth: 2, ..show_top };
        assert_eq!(hidden(&tree, &show_subheadings), [true, false, false, true, false, false, true]);
        let positions = indents(&tree);
        assert_eq!(positions, [0., 0., LEVEL_INDENT, LEVEL_INDENT * 2., LEVEL_INDENT, 0., LEVEL_INDENT]);
        for (index, expected) in positions.into_iter().enumerate() {
            assert_eq!(indent(&tree, index), expected);
        }
        assert_eq!(indent(&tree, usize::MAX), 0.);
    }
}
