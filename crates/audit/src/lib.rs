//! Detect exposed text underneath opaque page decorations and pending redactions.
//!
//! A finding is evidence for review. Absence of findings cannot certify removal:
//! this checker considers page text and rectangular evidence (including form
//! paints), and has no model of arbitrary artwork, patterns or blended layers.
//! No report is returned if a decode or resource limit interrupts a page.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod cover;
mod marks;
mod path;
#[cfg(test)]
mod tests;

use baya_pdf_edit::TextLine;
use craft_pdf::cos::Document;
use std::collections::HashSet;

type Box2 = [f64; 4];
type Colour = [f64; 3];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindingKind {
    CoveredText,
    UnappliedMark,
    HiddenUnderWhite,
}

impl FindingKind {
    /// Stable CLI identifier.
    pub fn id(self) -> &'static str {
        match self {
            Self::HiddenUnderWhite => "hidden-under-white",
            Self::CoveredText => "covered-text",
            Self::UnappliedMark => "unapplied-mark",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditFinding {
    /// Zero-based index into the source PDF.
    pub page: usize,
    pub kind: FindingKind,
    /// Left, bottom, right and top in the page coordinate system.
    pub rect: [f64; 4],
    /// Empty if copying is restricted or the pending mark contains no text.
    pub covered_text: String,
}

#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error(transparent)]
    Cos(#[from] craft_pdf::cos::CosError),
    #[error(transparent)]
    Edit(#[from] baya_pdf_edit::EditError),
    #[error("page {0}: {1}")]
    Text(usize, String),
    #[error("content walk exceeded the operator bound")]
    TooManyOps,
    #[error("form XObjects nest deeper than the audit follows")]
    TooDeep,
    #[error("content walk entered more form XObjects than the audit follows")]
    TooManyForms,
    #[error("page has a malformed /Annots entry")]
    BadAnnots,
    #[error("page has more covers and text lines than the audit compares")]
    TooManyComparisons,
    #[error("covered text exceeds the audit's report budget")]
    TooMuchOutput,
    #[error("filled paths overlap in more ways than the audit works out")]
    TooMuchPathWork,
}

#[derive(Clone, Copy)]
struct Limits {
    comparisons: usize,
    covered_text: usize,
}

impl Limits {
    const DEFAULT: Self = Self { comparisons: 50_000_000, covered_text: 64 << 20 };
}

const TEXT_BYTES_PER_COMPARISON: usize = 16;

struct Budget {
    limits: Limits,
    page_cost: usize,
    comparisons: usize,
    covered_text: usize,
}

fn charge(total: &mut usize, cost: usize, max: usize, error: AuditError) -> Result<(), AuditError> {
    *total = total.checked_add(cost).filter(|&after| after <= max).ok_or(error)?;
    Ok(())
}

impl Budget {
    fn start_page(&mut self, lines: &[TextLine]) {
        self.comparisons = 0;
        self.page_cost = lines.iter().map(|l| usize::max(1, l.runs().count().max(l.ink.len()))).fold(0, usize::saturating_add);
    }

    // The accounting unit is one area/run comparison. Charge before traversing
    // the text, including runs made only of positioning or whitespace.
    fn hidden_text(
        &mut self,
        lines: &[TextLine],
        copying: bool,
        areas: &[Box2],
        matches: impl Fn(&TextLine) -> bool,
    ) -> Result<Option<String>, AuditError> {
        let checks = self.page_cost.checked_mul(areas.len()).ok_or(AuditError::TooManyComparisons)?;
        charge(&mut self.comparisons, checks, self.limits.comparisons, AuditError::TooManyComparisons)?;
        let mut text = String::new();
        for line in lines.iter().filter(|l| matches(l)) {
            charge(&mut self.comparisons, line.text.len() / TEXT_BYTES_PER_COMPARISON, self.limits.comparisons, AuditError::TooManyComparisons)?;
            if line.text.trim().is_empty() {
                continue;
            }
            if !copying {
                return Ok(Some(text));
            }
            let remaining = self.limits.covered_text.saturating_sub(self.covered_text);
            let mut append = |content: &str, space: bool| -> Result<(), AuditError> {
                let insert = space && !text.is_empty();
                if content.len().saturating_add(usize::from(insert)) > remaining.saturating_sub(text.len()) {
                    return Err(AuditError::TooMuchOutput);
                }
                if insert {
                    text.push(' ');
                }
                text.push_str(content);
                Ok(())
            };
            let mut previous = None;
            for (index, (word, ink, space)) in line.runs().enumerate() {
                let word = word.trim();
                if word.is_empty() || !ink.iter().any(|b| areas.iter().any(|a| overlap(a, b) > 0.0)) {
                    continue;
                }
                append(word, space || previous != index.checked_sub(1) || index == 0)?;
                previous = Some(index);
            }
            if previous.is_none() {
                append(line.text.trim(), true)?;
            }
        }
        Ok((!text.is_empty()).then_some(text))
    }
}

fn area(b: &Box2) -> f64 {
    (b[2] - b[0]).max(0.) * (b[3] - b[1]).max(0.)
}

fn overlap(a: &Box2, b: &Box2) -> f64 {
    area(&cover::intersection(*a, *b))
}

fn covers(region: &Box2, line: &TextLine) -> bool {
    let mut ink = 0.;
    let mut occluded = 0.;
    for word in &line.ink {
        let covered = overlap(region, word);
        let size = area(word);
        if covered > 0. && 2. * covered >= size {
            return true;
        }
        ink += size;
        occluded += covered;
    }
    if occluded > 0. && occluded >= ink * 0.4 {
        return true;
    }
    let line_size = area(&line.rect);
    (line.ink.is_empty() || occluded > 0.) && line_size > 0. && overlap(region, &line.rect) >= 0.4 * line_size
}

fn brightness(rgb: Colour) -> f64 {
    let [r, g, b] = rgb.map(|x| {
        let x = x.clamp(0., 1.);
        if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn low_contrast(a: f64, b: f64) -> bool {
    a.max(b) + 0.05 < 3. * (a.min(b) + 0.05)
}

fn hides(paint: &cover::FilledRect, line: &TextLine) -> bool {
    if paint.pos <= line.first_paint_pos() || !covers(&paint.rect, line) {
        return false;
    }
    let shade = brightness(paint.rgb);
    let white = shade >= 0.9;
    if let Some(glyphs) = &paint.glyph_source
        && line.drawn_within(&glyphs.operators)
    {
        return white && glyphs.painted;
    }
    white || low_contrast(shade, brightness(line.color))
}

fn reported(mut rect: Box2, crop: Box2) -> Box2 {
    for axis in 0..2 {
        let end = axis + 2;
        if !rect[axis].is_finite() {
            rect[axis] = crop[axis].min(rect[end]);
        }
        if !rect[end].is_finite() {
            rect[end] = crop[end].max(rect[axis]);
        }
    }
    rect
}

/// Inspect the whole document. Text extraction honors the PDF copy permission.
pub fn audit_redactions(doc: &Document) -> Result<Vec<AuditFinding>, AuditError> {
    audit(doc, Limits::DEFAULT)
}

fn audit(doc: &Document, limits: Limits) -> Result<Vec<AuditFinding>, AuditError> {
    let mut result = Vec::new();
    let mut budget = Budget { limits, page_cost: 0, comparisons: 0, covered_text: 0 };
    let copying = doc.permissions().is_none_or(|rights| rights.copy());
    let off = cover::disabled_groups(doc);
    for (page, source) in baya_pdf_model::pages(doc).iter().enumerate() {
        let mut blanks = HashSet::new();
        let lines =
            baya_pdf_edit::glyph_text_lines_with_blank_clips(doc, source, &mut blanks).map_err(|err| AuditError::Text(page, err.to_string()))?;
        budget.start_page(&lines);
        let crop = source.crop(doc);
        // Keep the page's raster commands out of the report. Emit each candidate
        // as soon as the interpreter reaches its paint operator.
        let mut record = |kind, rect, areas: &[Box2], predicate: &dyn Fn(&TextLine) -> bool| -> Result<(), AuditError> {
            let matched = budget.hidden_text(&lines, copying, areas, predicate)?;
            if matched.is_some() || kind == FindingKind::UnappliedMark {
                let covered_text = matched.unwrap_or_default();
                let bytes = covered_text.len().saturating_add(size_of::<AuditFinding>());
                charge(&mut budget.covered_text, bytes, limits.covered_text, AuditError::TooMuchOutput)?;
                result.push(AuditFinding { page, kind, rect: reported(rect, crop), covered_text });
            }
            Ok(())
        };
        cover::scan(doc, &source.dict, &off, &blanks, &mut |paint| {
            let kind = if brightness(paint.rgb) >= 0.9 { FindingKind::HiddenUnderWhite } else { FindingKind::CoveredText };
            record(kind, paint.rect, &[paint.rect], &|l| hides(&paint, l))
        })?;
        marks::visit(doc, &source.dict, |kind, rect, areas, shade| {
            record(kind, rect, areas, &|line| {
                areas.iter().any(|r| covers(r, line)) && shade.is_none_or(|value| low_contrast(value, brightness(line.color)))
            })
        })?;
    }
    Ok(result)
}
