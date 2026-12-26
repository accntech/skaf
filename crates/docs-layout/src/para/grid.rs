//! Section grid metrics, mixed-script spacing and occupied line intervals.
use super::{
    Arc, CharProps, Document, WrapText,
    builder::Builder,
    model::{ClKind, Cluster, StyleRun},
};
use crate::kinsoku::{self, AsianSide};
use skaf_docs_model::{SectionProps, section::DocGridType};

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct Grid {
    baseline: Option<std::num::NonZeroU32>,
    character: Option<CharacterGrid>,
}

fn positive(n: &f32) -> bool {
    n.is_finite() && *n > 0.0
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct CharacterGrid {
    pitch: f32,
    standard_size: f32,
    snap_latin: bool,
}

impl CharacterGrid {
    fn fit(&self, ch: char, cluster: &Cluster, styles: &[StyleRun]) -> Option<f32> {
        let cells = if is_east_asian(ch) {
            styles.get(cluster.style as usize).map_or(1., |style| style.size / self.standard_size).round()
        } else if self.snap_latin && cluster.kind == ClKind::Text {
            (cluster.adv / self.pitch - 0.01).ceil()
        } else {
            return None;
        };
        let width = self.pitch * cells.clamp(1., 64.);
        positive(&width).then_some(width)
    }
}

impl Grid {
    pub fn of(document: &Document, section: &SectionProps) -> Self {
        let Some(step) = section.grid_line_pitch().filter(positive) else { return Self::default() };
        let font_size = Self::reference_cell_size(document);
        let character = section.grid_char_pitch(font_size).filter(positive).map(|pitch| CharacterGrid {
            pitch,
            standard_size: font_size,
            snap_latin: matches!(section.doc_grid.map(|g| g.kind), Some(DocGridType::SnapToChars)),
        });
        Self { baseline: std::num::NonZeroU32::new(step.to_bits()), character }
    }

    /// Normal-style size used to derive the character cell dimensions.
    pub fn reference_cell_size(document: &Document) -> f32 {
        let normal = document.styles.resolve_char(Some("Normal"), &CharProps::default());
        match normal.size {
            n if n.is_finite() => n.clamp(1., 1584.),
            _ => 10.5,
        }
    }

    pub fn baseline_pitch(&self) -> Option<f32> {
        self.baseline.map(|value| f32::from_bits(value.get()))
    }

    pub(crate) fn all_characters(&self) -> bool {
        self.character.is_some_and(|cells| cells.snap_latin)
    }

    pub fn key(&self) -> (u32, u32, u32, bool) {
        let baseline = self.baseline.map_or(0, std::num::NonZeroU32::get);
        self.character.map_or((baseline, 0, 0, false), |c| (baseline, c.pitch.to_bits(), c.standard_size.to_bits(), c.snap_latin))
    }

    pub fn snap_height(&self, height: f32) -> f32 {
        let Some(step) = self.baseline_pitch().filter(positive) else { return height };
        if !height.is_finite() {
            return height;
        }
        // Tolerate a small rounding error at an exact grid boundary.
        let rows = (height / step - 1e-3).ceil();
        (step * rows.clamp(1., 10_000.)).min(1_000_000.)
    }
}

/// The grid covers additional character blocks beyond the line-breaking rules.
pub fn is_east_asian(ch: char) -> bool {
    matches!(ch,
        '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{2fdf}' | '\u{2ff0}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}' | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}'
        | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff01}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}' | '\u{20000}'..='\u{3ffff}')
}

pub(super) fn east_asian(ch: char) -> bool {
    matches!(ch, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}') || kinsoku::is_east_asian(ch)
}

pub(super) fn snap_chars(builder: &mut Builder, text: &str, grid: &Grid) {
    let Some(grid) = grid.character else { return };
    if !grid.snap_latin && text.is_ascii() {
        return;
    }
    for cell in &mut builder.clusters {
        if !positive(&cell.adv) || !matches!(cell.kind, ClKind::Text | ClKind::Space) {
            continue;
        }
        let Some(ch) = text.get(cell.start..).and_then(|tail| tail.chars().next()) else { continue };
        let Some(width) = grid.fit(ch, cell, &builder.formats.records) else { continue };
        let natural = std::mem::replace(&mut cell.adv, width);
        let inset = (width - natural) * 0.5;
        cell.kern = 0.;
        if inset != 0.
            && let Some(slice) = builder.glyphs.get_mut(cell.g0 as usize..cell.g1 as usize)
        {
            for glyph in slice {
                *glyph = glyph.shifted(inset);
            }
        }
    }
}

fn spacing(style: &StyleRun, asian: AsianSide) -> f32 {
    if !style.size.is_finite() {
        return 0.;
    }
    // The left-hand glyph supplies the metric. Use half the average Latin
    // advance after Latin text and a quarter em after an East Asian glyph.
    let factor = match asian {
        AsianSide::Right if style.face.upem > 0. => {
            let ratio = style.face.avg_char_width / style.face.upem;
            if ratio.is_finite() { ratio.clamp(0., 1.) as f32 * 0.5 } else { 0.25 }
        }
        _ => 0.25,
    };
    (factor * style.size).clamp(0., 400.)
}

/// Update each eligible seam exactly once. Keep the previous mutable cluster
/// across zero-width markers, so a bookmark does not interrupt text spacing.
pub(super) fn auto_space(builder: &mut Builder, text: &str, de: bool, dn: bool, missing: impl Fn(usize, char) -> bool) -> Vec<(usize, f32)> {
    let mut additions = Vec::new();
    if !(de || dn) {
        return additions;
    }
    let mut alternate = builder.shown.iter().peekable();
    let mut left: Option<(usize, &mut Cluster, char)> = None;
    for (index, right) in builder.clusters.iter_mut().enumerate() {
        if right.kind == ClKind::Marker && right.adv == 0. {
            continue;
        }
        if right.kind != ClKind::Text {
            left = None;
            continue;
        }
        while alternate.next_if(|entry| entry.0 < index).is_some() {}
        let visible = match alternate.next_if(|entry| entry.0 == index) {
            Some(entry) => entry.1.as_str(),
            None => text.get(right.start..right.end).unwrap_or_default(),
        };
        let mut chars = visible.chars();
        let Some(head) = chars.next() else {
            left = None;
            continue;
        };
        if let Some((id, previous, tail)) = left
            && let Some(side) = kinsoku::auto_space(tail, head, de, dn)
        {
            let (offset, glyph) = match side {
                AsianSide::Left => (previous.start, tail),
                AsianSide::Right => (right.start, head),
            };
            if !missing(offset, glyph) {
                let pad = builder.formats.records.get(previous.style as usize).map_or(0., |style| spacing(style, side));
                previous.adv += pad;
                additions.push((id, pad));
            }
        }
        left = Some((index, right, chars.next_back().unwrap_or(head)));
    }
    additions
}

#[derive(PartialEq, Clone, Debug)]
pub struct Exclusion {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    pub side: WrapText,
    /// Optional outline relative to the upper left corner.
    pub contour: Option<Arc<crate::contour::Contour>>,
    pub top_bottom: bool,
    pub tight: bool,
    pub table: bool,
    /// A continuation across a hidden paragraph mark needs a wider opening.
    pub joint: bool,
}

impl Exclusion {
    pub(super) fn intersects_row(&self, y: f32, height: f32, table_height: f32, start: f32, end: f32) -> bool {
        if !(start < self.right && end > self.left && y < self.bottom) {
            return false;
        }
        // Table contact blocks the current row even at exact equality.
        if self.table { y + table_height >= self.top } else { y + height > self.top }
    }
}

#[cfg(test)]
mod metrics {
    use super::*;
    #[test]
    fn corrupted_pitch_cannot_break_line_height() {
        for step in [0f32, -1., f32::INFINITY, f32::NAN] {
            assert_eq!(Grid { baseline: std::num::NonZeroU32::new(step.to_bits()), character: None }.snap_height(13.), 13.);
        }
        let g = Grid { baseline: std::num::NonZeroU32::new(10f32.to_bits()), character: None };
        assert_eq!(g.snap_height(20.001), 20.);
        assert_eq!(g.snap_height(20.02), 30.);
    }
    #[test]
    fn wide_glyph_boundaries_keep_latin_proportional() {
        for ch in ['\u{2fdf}', '\u{2ff0}', '\u{4dbf}', '\u{3130}', '\u{3ffff}'] {
            assert!(is_east_asian(ch))
        }
        for ch in ['A', '\u{2fe0}', '\u{4dc0}', '\u{40000}'] {
            assert!(!is_east_asian(ch))
        }
    }
}
