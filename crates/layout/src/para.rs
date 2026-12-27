//! Paragraph shaping and caret geometry.

use document::{
    Document, Paragraph,
    math::MathJc,
    numbering::{Level, LevelSuffix},
    para::{OBJ, PTabAlign, PTabBase, RubyAlign, SOFT_HYPHEN, WrapText},
    props::{Align, CharProps, LineSpacing, ParaProps, TabAlign, TabLeader, TabStop},
    resolve::{ResolvedChar, ResolvedPara},
    section::NumFormat,
};
use font_store::FaceRef;
use std::{collections::VecDeque, ops::Range, sync::Arc};

use crate::{
    NumeralMode,
    fields::{FIELD_SHADING, FieldCtx, field_code_text, field_text_on, reference_link},
};

// Create shaped runs and their editing coordinates.
mod bidi;
mod builder;
mod chars;
mod model;
mod twin_metrics;

// Position the runs and resolve the line's available width.
mod grid;
mod justify;
mod lines;
mod paragraph;
mod tabs;

mod proof;

pub use self::{
    bidi::{bidi_levels, visual_order},
    chars::{draws_something, east_asian_substitute_face, reported_font_name, substitute_face},
    grid::{Exclusion, Grid, is_east_asian},
    model::{CellText, ClKind, Cluster, Enclosed, Glyph, Label, LabelRun, Line, LineEnd, PARA_MARK_WIDTH, ParaEnv, RubyLayout, StyleRun, VisCl},
    paragraph::layout_para,
    proof::{ProofRun, is_list_item, is_list_item_in, paragraph_issues, proof_runs, proof_runs_in, proof_text},
};
pub(crate) use self::{
    builder::{cluster_face, draws_all, left_out},
    chars::{caps_char, push_caps},
    lines::{block_spans, takes_room},
};

/// The painter uses zero margins here to invert the line measurement after
/// handling the two effect edges on each axis separately.
pub(crate) fn drawing_extent(anchor: &document::para::Float, [w, h]: [f32; 2], [l, t, r, b]: [f32; 4], modern: bool) -> [f32; 2] {
    let (dx, dy) = anchor.line_pad(w, h, modern);
    [w + l + r + dx * 2., h + t + b + dy * 2.]
}

#[cfg(test)]
pub(crate) use self::{
    builder::is_times_twin,
    chars::{ligature_features, remap_range, thai_run_face_in},
    paragraph::{glue_objects, layout_para_in, word_widths},
};

/// Resolve a run's East Asian font request before choosing a fallback.
pub fn east_asian_font<'a>(doc: &'a Document, run: &'a ResolvedChar) -> Option<&'a str> {
    chars::east_asian_font(doc, run)
}

/// Shaped content, line geometry and the associated editing positions.
#[derive(Clone, Debug)]
pub struct ParaLayout {
    pub rp: ResolvedPara,
    pub styles: Vec<StyleRun>,
    pub glyphs: Vec<Glyph>,
    pub clusters: Vec<Cluster>,
    pub lines: Vec<Line>,
    pub text_len: usize,
    /// Height without paragraph spacing.
    pub height: f32,
    /// Drawing boundaries inside a single editable text cluster.
    joined_cluster_starts: Vec<usize>,
    /// Resolved substitutes and the events that need font notices.
    pub substituted: Vec<(String, FaceRef)>,
    pub(crate) font_notices: Vec<crate::substituted::FontNotices>,
    pub label: Option<Label>,
    /// Drop cap cluster count, number of occupied lines and text indent.
    pub drop_cap: Option<(usize, u8, f32)>,
    pub drop_cap_w: f32,
    /// Ordered cluster indices with discretionary hyphens.
    pub hyph_after: Vec<u32>,
    /// Paragraph embedding levels by byte. Plain LTR has no level map.
    pub bidi_levels: Vec<u8>,
    pub has_page_fields: bool,
    /// Note reference cluster and story identifier.
    pub notes: Vec<(usize, u32)>,
    /// Sorted proofing ranges with a flag for grammar.
    pub issues: Vec<(usize, usize, bool)>,
    /// Equation layouts are indexed by inline object.
    pub maths: Vec<(usize, Arc<crate::math::MathLayout>)>,
    pub check_boxes: Vec<usize>,
    pub text_objects: Vec<usize>,
    pub rubies: Vec<RubyLayout>,
    pub displays: Vec<(usize, MathJc)>,
    pub ptabs: Vec<(usize, PTabAlign, PTabBase, TabLeader)>,
    /// Source intervals omitted while drawing, including hidden text.
    pub left_out: Vec<Range<usize>>,
    /// Replacement display text and source intervals for its glyphs.
    pub shown: Vec<(usize, String, Vec<Range<usize>>)>,
    pub enclosures: Vec<(usize, Enclosed)>,
    /// CJK boundary space keyed by cluster. The last cluster drops it.
    pub auto_space: Vec<(usize, f32)>,
    /// Continuation of a paragraph with a hidden terminal mark.
    pub joined: bool,
    /// Estimated line height used when avoiding text-wrap exclusions.
    pub(crate) row_est: f32,
}

fn hard_break(kind: ClKind) -> bool {
    matches!(kind, ClKind::LineBreak | ClKind::PageBreak | ClKind::ColumnBreak)
}

impl ParaLayout {
    pub(crate) fn shares_line(&self) -> bool {
        match self.lines.first() {
            Some(line) if self.joined => line.top <= 0.01,
            _ => false,
        }
    }

    pub(crate) fn rule_room(&self, line: &Line, cluster: usize) -> f32 {
        if line.rtl {
            self.clusters.get(cluster).map_or(0., |c| c.adv)
        } else {
            let indent = if line.c0 == 0 { self.rp.indent_first } else { 0. };
            (line.right + indent - line.cl_left(cluster).unwrap_or_default()).max(0.)
        }
    }

    fn is_edit_boundary(&self, offset: usize) -> bool {
        let interior = &self.joined_cluster_starts;
        if interior.is_empty() {
            return true;
        }
        let index = interior.partition_point(|&start| start < offset);
        interior.get(index) != Some(&offset)
    }

    fn atomic_advance(&self, index: usize) -> f32 {
        let Some((first, rest)) = self.clusters.get(index..).and_then(<[Cluster]>::split_first) else { return 0. };
        if !self.is_edit_boundary(first.start) {
            return first.adv;
        }
        rest.iter().take_while(|c| !self.is_edit_boundary(c.start)).fold(first.adv, |sum, c| sum + c.adv)
    }

    fn auto_space_after(&self, cluster: usize) -> f32 {
        self.auto_space.binary_search_by(|entry| entry.0.cmp(&cluster)).map(|i| self.auto_space[i].1).unwrap_or_default()
    }

    /// An opening page break puts the list marker on the next text line.
    pub fn label_line(&self) -> usize {
        let [first, _, ..] = self.lines.as_slice() else { return 0 };
        let Some(initial) = self.clusters.get(first.c0..first.c1) else { return 0 };
        usize::from(first.end == LineEnd::PageBreak && initial.iter().all(|c| matches!(c.kind, ClKind::PageBreak | ClKind::Marker)))
    }

    fn line_data(&self, index: usize) -> Option<CaretLine<'_>> {
        let line = self.lines.get(index)?;
        let clusters = self.clusters.get(line.c0..line.c1)?;
        let stop = clusters.last().is_none_or(|c| !hard_break(c.kind) && !(line.end == LineEnd::Wrap && index + 1 < self.lines.len()));
        Some(CaretLine { layout: self, line, clusters, stop })
    }

    fn editable_start(&self, offset: usize) -> usize {
        if self.is_edit_boundary(offset) {
            return offset;
        }
        let before = self.clusters.partition_point(|cluster| cluster.start < offset);
        self.clusters[..before].iter().rfind(|cluster| self.is_edit_boundary(cluster.start)).map_or(0, |cluster| cluster.start)
    }

    /// Horizontal position of a UTF-8 offset, clamped to the selected line.
    pub fn x_of(&self, li: usize, off: usize) -> Option<f32> {
        let row = self.line_data(li)?;
        let target = self.editable_start(off);
        let slot = row.clusters.partition_point(|cluster| precedes(cluster, target));
        row.position(slot, target)
    }

    /// Logical caret stops and their visual coordinates in a single sweep.
    pub fn line_carets(&self, li: usize) -> Vec<(usize, Option<f32>)> {
        self.line_data(li).map_or_else(Vec::new, |row| row.positions().collect())
    }

    /// Carets on a unidirectional line cannot extend into trailing spaces past the right margin.
    pub fn caret_limit(&self, li: usize) -> Option<f32> {
        let row = self.line_data(li)?;
        if !row.line.vis.is_empty() {
            return None;
        }
        let occupied =
            row.clusters.iter().rposition(|c| !matches!(c.kind, ClKind::Space | ClKind::Marker) && !hard_break(c.kind)).map_or(0, |last| last + 1);
        let edge = row.line.xs.get(occupied).copied().unwrap_or(row.line.left);
        Some(row.line.right.max(edge))
    }

    /// Wrap boundaries belong to the next line. Explicit breaks retain their final source byte.
    pub fn line_of(&self, off: usize) -> usize {
        let mut index = 0;
        while let Some([line, successor]) = self.lines.get(index..index + 2) {
            if successor.start > off || (matches!(line.end, LineEnd::LineBreak | LineEnd::PageBreak | LineEnd::ColumnBreak) && line.stop > off) {
                break;
            }
            index += 1;
        }
        index
    }

    /// Horizontal bounds for a logical selection. Bidi selections may contain gaps.
    pub fn x_spans(&self, li: usize, from: usize, to: usize) -> Vec<(f32, f32)> {
        let Some(row) = self.line_data(li) else { return vec![] };
        if row.line.vis.is_empty() {
            return self.x_of(li, from).zip(self.x_of(li, to)).into_iter().collect();
        }
        let first = row.clusters.iter().position(|c| c.start < to && c.end > from);
        let last = row.clusters.iter().rposition(|c| c.start < to && c.end > from);
        first.zip(last).map_or_else(Vec::new, |(a, b)| row.line.spans(row.line.c0 + a, row.line.c0 + b + 1))
    }

    pub fn line_offsets(&self, li: usize) -> Vec<usize> {
        self.line_data(li).map_or_else(Vec::new, |row| row.stops().map(|(_, offset)| offset).collect())
    }

    /// Return the first logical stop among those tied for nearest to the pointer.
    pub fn off_at_x(&self, li: usize, x: f32) -> usize {
        let Some(row) = self.line_data(li) else { return self.text_len };
        let mut nearest = row.line.start;
        let mut distance = f32::MAX;
        let mut consider = |offset, position: Option<f32>| {
            if let Some(d) = position.map(|cx| (cx - x).abs()).filter(|d| *d < distance) {
                nearest = offset;
                distance = d;
            }
        };
        if row.line.vis.is_empty() {
            for (slot, offset) in row.stops().take_while(|(slot, _)| *slot < row.line.xs.len()) {
                if row.layout.is_edit_boundary(offset) {
                    consider(offset, row.line.xs.get(slot).copied());
                }
            }
        } else {
            for (offset, position) in row.positions() {
                consider(offset, position);
            }
        }
        nearest
    }

    pub fn caret_metrics(&self, li: usize) -> (f32, f32) {
        self.lines
            .get(li)
            .map_or((10., 3.), |line| (line.text_asc.min(line.baseline - line.top), line.text_desc.min(line.top + line.height - line.baseline)))
    }
}

struct CaretLine<'a> {
    layout: &'a ParaLayout,
    line: &'a Line,
    clusters: &'a [Cluster],
    stop: bool,
}

fn precedes(cluster: &Cluster, offset: usize) -> bool {
    cluster.end <= offset && cluster.start < offset
}

impl CaretLine<'_> {
    fn stops(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.clusters
            .iter()
            .enumerate()
            .filter_map(|(slot, c)| self.layout.is_edit_boundary(c.start).then_some((slot, c.start)))
            .chain(self.stop.then_some((self.clusters.len(), self.line.stop)))
    }

    fn position(&self, slot: usize, offset: usize) -> Option<f32> {
        if self.line.vis.is_empty() {
            return if slot == self.clusters.len() { self.line.xs.last() } else { self.line.xs.get(slot) }.copied();
        }
        let Some(cluster) = self.clusters.get(slot) else { return Some(self.line.end_x()) };
        let next = self.line.vis.get(slot)?;
        if offset > cluster.start || slot == 0 {
            return Some(next.leading());
        }
        let previous = self.line.vis.get(slot - 1)?;
        // At the edge of an embedded run, prefer the edge inside that run.
        Some(if previous.level > next.level { previous.trailing() } else { next.leading() })
    }

    fn positions(&self) -> impl Iterator<Item = (usize, Option<f32>)> + '_ {
        let mut slot = 0;
        let mut previous = 0;
        self.stops().map(move |(_, offset)| {
            if offset < previous {
                slot = 0;
            }
            previous = offset;
            while let Some(cluster) = self.clusters.get(slot) {
                crate::work::steps(1);
                if !precedes(cluster, offset) {
                    break;
                }
                slot += 1;
            }
            (offset, self.position(slot, offset))
        })
    }
}

#[cfg(test)]
mod caret_tests;
