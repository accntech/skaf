//! Paragraph shaping records and line geometry for painting and editing.
//! All distances are in points. Input text positions are UTF-8 byte offsets.
use super::{
    CharProps, Document, FaceRef, FieldCtx, Level, NumFormat, NumeralMode, ParaProps, ResolvedChar, TabLeader,
    grid::{Exclusion, Grid},
};
use skaf_docs_fonts::{FontDb, word};
use skaf_docs_model::{props::EmphasisMark, symbol_fonts};
use std::{ops::Range, sync::Arc};

/// Preserve a symbol font's own mapping when installed. Otherwise, translate
/// the byte to Unicode for the chosen face and its fallbacks.
#[derive(Clone)]
pub(super) struct SymbolRun<'a> {
    face: FaceRef,
    family: &'a str,
    native: bool,
}

impl<'a> SymbolRun<'a> {
    pub(super) fn of(name: &'a str, selection: &word::Resolved) -> Option<Self> {
        symbol_fonts::is_symbol_font(name).then(|| Self { family: name, face: selection.face.clone(), native: !selection.substituted })
    }

    pub(super) fn show(&self, fonts: &FontDb, input: char) -> char {
        if self.native {
            if self.face.covers(input) {
                return input;
            }
            if (' '..='ÿ').contains(&input)
                && let Some(private) = char::from_u32(0xf000 | u32::from(input))
                && self.face.covers(private)
            {
                return private;
            }
        }
        let Some(mapped) = symbol_fonts::symbol_char(self.family, input) else { return input };
        let alternative = match mapped {
            '⚫' => '●',
            '◼' => '■',
            '⮚' => '➢',
            _ => return mapped,
        };
        let available = |ch| self.face.covers(ch) || fonts.fallback_for(ch, self.face.id()).is_some();
        if available(mapped) || !available(alternative) { mapped } else { alternative }
    }
}

pub(super) fn undrawable_bullet(fonts: &FontDb, label: &str, level: &Level, style: &ResolvedChar) -> bool {
    if level.format != NumFormat::Bullet {
        return false;
    }
    let mut selected = None;
    for ch in label.chars() {
        if !matches!(ch,'\u{e000}'..='\u{f8ff}'|'\u{f0000}'..=char::MAX) || symbol_fonts::symbol_char(&style.font, ch).is_some() {
            continue;
        }
        let actual = selected.get_or_insert_with(|| word::resolve_in(fonts, &style.font, style.bold, style.italic));
        if actual.substituted || !actual.face.covers(ch) {
            return true;
        }
    }
    false
}

/// Font selection and vertical metrics shared by consecutive glyphs.
#[derive(Debug, Clone)]
pub struct StyleRun {
    pub rc: Arc<ResolvedChar>,
    /// Fallback can change the drawing face without changing the requested metrics.
    pub requested_face: FaceRef,
    pub face: FaceRef,
    pub size: f32,
    pub ascent: f32,
    pub descent: f32,
    pub shift: f32,
    pub synth_italic: bool,
    pub synth_bold: bool,
}

impl StyleRun {
    pub fn shifted(&self, above: f32, below: f32) -> (f32, f32) {
        let rise = self.rc.position;
        let [top, bottom] = [above + rise, below - rise].map(|height| height.max(0.0));
        (top, bottom)
    }

    /// Superscripts and subscripts keep the line height of the unscaled text.
    /// Emphasis accents may need extra room on one side of the baseline.
    pub fn line_extent(&self) -> (f32, f32) {
        let em = self.rc.size;
        let rendered = self.rc.draw_size();
        let ratio = if rendered > 0. { em / rendered } else { 1. };
        let (top, bottom) = self.shifted(self.ascent * ratio, self.descent * ratio);
        let unit = if em.is_finite() { em.clamp(0., 1638.) } else { 0. };
        match self.rc.emphasis {
            EmphasisMark::None => (top, bottom),
            EmphasisMark::UnderDot => (top, bottom.max(0.42 * unit - self.rc.position.min(0.))),
            _ => (top.max(1.32 * unit + self.rc.position.max(0.)), bottom),
        }
    }
}

/// Position relative to a cluster's baseline origin.
#[derive(Debug, Copy, Clone)]
pub struct Glyph {
    pub gid: u32,
    pub offset: [f32; 2],
}

impl Glyph {
    pub fn translated(mut self, x: f32, y: f32) -> Self {
        self.offset[0] += x;
        self.offset[1] += y;
        self
    }
    pub fn scaled(mut self, factor: f32) -> Self {
        self.offset = self.offset.map(|value| value * factor);
        self
    }
    pub fn shifted(self, x: f32) -> Self {
        self.translated(x, 0.)
    }
}

/// A mandatory text break and its resulting line boundary share the same kind.
#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum Break {
    Line,
    Sheet,
    Column,
}

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum ClKind {
    Text,
    Space,
    Tab,
    ManualBreak(Break),
    /// Index of the corresponding inline object.
    Object(usize),
    /// Nonpainting content, including hidden runs.
    Marker,
}

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub enum LineEnd {
    Wrap,
    Explicit(Break),
    Paragraph,
}

#[allow(non_upper_case_globals)]
impl ClKind {
    pub const LineBreak: Self = Self::ManualBreak(Break::Line);
    pub const PageBreak: Self = Self::ManualBreak(Break::Sheet);
    pub const ColumnBreak: Self = Self::ManualBreak(Break::Column);

    pub(crate) fn explicit_end(self) -> Option<LineEnd> {
        match self {
            Self::ManualBreak(control) => Some(LineEnd::Explicit(control)),
            _ => None,
        }
    }
}

#[allow(non_upper_case_globals)]
impl LineEnd {
    pub const LineBreak: Self = Self::Explicit(Break::Line);
    pub const PageBreak: Self = Self::Explicit(Break::Sheet);
    pub const ColumnBreak: Self = Self::Explicit(Break::Column);
    pub const Para: Self = Self::Paragraph;

    pub(crate) fn explicit(self) -> bool {
        matches!(self, Self::Explicit(_))
    }
}

/// Part of an atomic editing position. A font change can split the drawing
/// while leaving the character indivisible for wrapping and caret movement.
#[derive(Debug, Clone)]
pub struct Cluster {
    pub kind: ClKind,
    pub start: usize,
    pub end: usize,
    /// Glyph indices in the paragraph. The upper bound is exclusive.
    pub g0: u32,
    pub g1: u32,
    pub style: u32,
    pub(crate) font_notice: u32,
    /// Advance includes kerning to the next cluster until a line breaks here.
    pub adv: f32,
    pub kern: f32,
    pub obj_h: f32,
    pub obj_d: f32,
    /// Height of the largest component in a combined text cluster.
    pub(crate) run_h: f32,
    pub break_after: bool,
    /// Alignment point for a decimal tab.
    pub dot: bool,
}

/// The visual interval occupied by a logical cluster at one bidi level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisCl {
    pub axis: VisualAxis,
    pub level: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisualAxis {
    pub x: f32,
    pub w: f32,
}

impl std::ops::Deref for VisCl {
    type Target = VisualAxis;
    fn deref(&self) -> &Self::Target {
        &self.axis
    }
}

impl VisCl {
    pub(super) fn at(x: f32, width: f32, level: u8) -> Self {
        Self { axis: VisualAxis { x, w: width }, level }
    }

    pub fn translated(self, x: f32, _: f32) -> Self {
        Self::at(self.x + x, self.w, self.level)
    }

    pub fn scaled(self, factor: f32) -> Self {
        Self::at(self.x * factor, self.w * factor, self.level)
    }

    pub fn is_rtl(&self) -> bool {
        self.level & 1 != 0
    }
    pub fn leading(&self) -> f32 {
        self.logical_edges()[0]
    }

    pub fn trailing(&self) -> f32 {
        self.logical_edges()[1]
    }

    fn logical_edges(&self) -> [f32; 2] {
        let left = self.x;
        let right = left + self.w;
        if self.is_rtl() { [right, left] } else { [left, right] }
    }
}

/// Geometry relative to the paragraph's first line and the column's left edge.
#[derive(Debug, Clone)]
pub struct Line {
    /// Half-open cluster interval.
    pub c0: usize,
    pub c1: usize,
    /// Corresponding source text interval.
    pub start: usize,
    pub stop: usize,
    pub end: LineEnd,
    pub top: f32,
    pub baseline: f32,
    pub height: f32,
    pub text_asc: f32,
    pub text_desc: f32,
    /// Excess line spacing that can extend into the bottom margin.
    pub leading: f32,
    pub left: f32,
    pub right: f32,
    /// Logical cluster boundaries, including the terminal position.
    pub xs: Vec<f32>,
    /// When present these visual rectangles supersede logical positions.
    pub vis: Vec<VisCl>,
    pub rtl: bool,
    /// Another line fragment occupies the same row across a floating object.
    pub beside: bool,
    pub leaders: Vec<(usize, TabLeader)>,
    /// Optional discretionary hyphen with style, glyph and advance.
    pub hyphen: Option<(u32, u32, f32)>,
}

pub const PARA_MARK_WIDTH: f32 = 5.;

impl Line {
    fn edge(&self, cluster: usize, right: bool) -> Option<f32> {
        let i = cluster.checked_sub(self.c0)?;
        if self.vis.is_empty() {
            return self.xs.get(i.checked_add(usize::from(right))?).copied();
        }
        let pos = self.vis.get(i)?;
        Some(if right { pos.x + pos.w } else { pos.x })
    }
    pub fn cl_left(&self, k: usize) -> Option<f32> {
        self.edge(k, false)
    }
    pub fn cl_right(&self, k: usize) -> Option<f32> {
        self.edge(k, true)
    }
    pub fn cl_rtl(&self, k: usize) -> bool {
        let Some(slot) = k.checked_sub(self.c0) else { return false };
        match self.vis.get(slot) {
            None => false,
            Some(visible) => visible.is_rtl(),
        }
    }
    /// End of the last logical cluster, including any inserted hyphen.
    pub fn end_x(&self) -> f32 {
        let Some(last) = self.vis.last() else { return self.xs.last().copied().unwrap_or(self.left) };
        let advance = self.hyphen.map_or(0., |(_, _, w)| w);
        last.trailing() + if last.is_rtl() { -advance } else { advance }
    }
    pub fn visual_end_x(&self) -> f32 {
        let mut result = self.end_x();
        for cluster in &self.vis {
            result = if self.rtl { result.min(cluster.x) } else { result.max(cluster.x + cluster.w) };
        }
        result
    }
    pub fn mark_box(&self) -> (f32, f32) {
        let offset = if self.rtl { PARA_MARK_WIDTH } else { 0. };
        (self.visual_end_x() - offset, PARA_MARK_WIDTH)
    }
    pub fn hyphen_x(&self, width: f32) -> f32 {
        if let Some(last) = self.vis.last() {
            return last.trailing() - if last.is_rtl() { width } else { 0. };
        }
        self.xs.last().copied().unwrap_or_default() - width
    }

    /// Convert a logical selection into disjoint painted intervals. A bidi
    /// selection can contain gaps. Merge touching boxes in the same buffer.
    pub fn spans(&self, from: usize, to: usize) -> Vec<(f32, f32)> {
        let first = from.max(self.c0);
        let past = to.min(self.c1);
        if past <= first {
            return vec![];
        }
        if self.vis.is_empty() {
            return self.cl_left(first).zip(self.cl_left(past).or_else(|| self.xs.last().copied())).into_iter().collect();
        }
        let Some(selected) = self.vis.get(first - self.c0..past - self.c0) else { return vec![] };
        let mut spans = selected.iter().filter_map(|c| (c.w > 0.).then_some((c.x, c.x + c.w))).collect::<Vec<_>>();
        spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        spans.dedup_by(|next, last| {
            if next.0 <= last.1 + 0.01 {
                last.1 = last.1.max(next.1);
                true
            } else {
                false
            }
        });
        spans
    }
}

/// A paragraph's list marker. Each run uses a range in the shared glyph buffer.
#[derive(Debug, Clone)]
pub struct Label {
    pub text: String,
    pub picture: Option<u32>,
    pub x: f32,
    pub width: f32,
    pub ascent: f32,
    pub style: u32,
    pub(crate) font_notice: u32,
    pub runs: Vec<LabelRun>,
    pub glyphs: Vec<Glyph>,
}
#[derive(Debug, Clone)]
pub struct LabelRun {
    pub text: String,
    pub style: u32,
    pub glyphs: Range<usize>,
}

/// A phonetic guide above one base cluster.
#[derive(Debug, Clone)]
pub struct RubyLayout {
    pub cluster: usize,
    pub raise: f32,
    pub text: String,
    pub ranges: Vec<Range<usize>>,
    pub glyphs: Vec<(u32, Glyph)>,
}

/// Enclosure bounds measured from the text origin, with positive top above baseline.
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Enclosed {
    pub kind: skaf_docs_model::para::ShapeKind,
    pub x: f32,
    pub top: f32,
    pub w: f32,
    pub h: f32,
    pub stroke: f32,
}

/// Optional style contributions inherited from the table around a cell.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct CellText {
    paragraph: Option<Box<ParaProps>>,
    character: Option<Box<CharProps>>,
}

impl CellText {
    pub(crate) fn from_table(paragraph: &ParaProps) -> Self {
        Self { paragraph: (!paragraph.is_empty()).then(|| Box::new(paragraph.clone())), character: None }
    }

    pub(crate) fn paragraph(&self) -> Option<&ParaProps> {
        self.paragraph.as_deref()
    }

    pub(crate) fn character(&self) -> Option<&CharProps> {
        self.character.as_deref()
    }

    pub(crate) fn overlay(&mut self, paragraph: Option<&ParaProps>, alignment: Option<skaf_docs_model::props::Align>, text: &CharProps) {
        if let Some(overlay) = paragraph.filter(|p| !p.is_empty()) {
            self.paragraph.get_or_insert_with(Box::default).overlay(overlay);
        }
        if let Some(align) = alignment {
            self.paragraph.get_or_insert_with(Box::default).align = Some(align);
        }
        if !text.is_empty() {
            self.character.get_or_insert_with(Box::default).overlay(text);
        }
    }
}

/// Layout context supplied by the column, table and surrounding stories.
pub struct ParaEnv<'a> {
    pub doc: &'a Document,
    pub fields: &'a FieldCtx,
    pub table: Option<&'a CellText>,
    pub label: Option<(String, Level)>,
    pub width: f32,
    pub grid: Grid,
    /// Collapsed spacing actually available above this paragraph.
    pub space_before: f32,
    pub read_line_spacing: Option<f32>,
    pub exclusions: &'a [Exclusion],
    pub fit_objects: bool,
    /// Override heights of boxes fitted to their text, keyed by object index.
    pub fitted: &'a [(usize, f32)],
    pub eq_number: u32,
    pub numeral: NumeralMode,
    pub proofing: Option<crate::ProofOptions>,
    pub typing_word: Option<(usize, usize)>,
    pub show_hidden: bool,
    pub hide_deleted: crate::HideDeleted,
    pub field_codes: bool,
    /// An invisible preceding paragraph mark suppresses this paragraph's label.
    pub joined: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_merges_visual_neighbors_and_keeps_real_gaps() {
        let mut line = Line {
            c0: 4,
            c1: 9,
            start: 0,
            stop: 5,
            end: LineEnd::Para,
            top: 0.,
            baseline: 8.,
            height: 10.,
            text_asc: 8.,
            text_desc: 2.,
            leading: 0.,
            left: 0.,
            right: 60.,
            xs: vec![],
            vis: [(37., 5.), (30., 7.), (8., 0.), (20., 3.), (12., 8.005)].into_iter().map(|(x, w)| VisCl::at(x, w, 1)).collect(),
            rtl: true,
            beside: false,
            leaders: vec![],
            hyphen: Some((0, 0, 3.)),
        };
        assert_eq!(line.spans(0, usize::MAX), [(12., 23.), (30., 42.)]);
        assert_eq!(line.spans(4, 6), [(30., 42.)]);
        assert_eq!(line.mark_box(), (3., 5.));
        line.c0 = 0;
        line.vis.clear();
        assert_eq!(line.cl_right(usize::MAX), None);
    }
}

#[test]
fn page_offsets_and_zoom_preserve_glyph_and_direction() {
    let glyph = Glyph { gid: 47, offset: [1., -1.] }.translated(4., 3.).scaled(2.);
    assert_eq!((glyph.gid, glyph.offset[0], glyph.offset[1]), (47, 10., 4.));
    let cluster = VisCl::at(2., 4., 1).scaled(2.).translated(3., 0.);
    assert_eq!((cluster.leading(), cluster.trailing(), cluster.level), (15., 7., 1));
}
