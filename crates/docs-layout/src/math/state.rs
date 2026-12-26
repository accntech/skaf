//! Per-expression font metrics, caret traversal and layout work limit.
use std::cell::Cell;

use super::{Arc, C, FaceRef, MItem, MathTable, Rgb, bx::Bx};
pub(super) use skaf_docs_model::math::math_class as class_of;

pub(super) const MAX_NODES: usize = 200_000;
// Payload text in a single run also consumes shaping work.
pub(super) const MAX_RUN_SCALARS: usize = 200_000;

pub(super) struct Ctx {
    // The two stacks describe the current argument and the operator owning it.
    pub(super) path: Vec<(usize, usize)>,
    pub(super) node_stack: Vec<usize>,
    pub(super) nodes: usize,
    pub(super) run_scalars: Cell<usize>,
    pub(super) base: f32,
    pub(super) color: Rgb,
    pub(super) face: FaceRef,
    pub(super) text_font: String,
    pub(super) upem: f32,
    pub(super) t: Option<Arc<MathTable>>,
}

impl Ctx {
    /// All recursive visits, including a second pass over a fence, draw
    /// from the same allowance. Exhaustion must leave the counter stable.
    pub(super) fn visit_node(&mut self) -> bool {
        if self.nodes >= MAX_NODES {
            return false;
        }
        self.nodes += 1;
        true
    }

    pub(super) fn take_run_text<'a>(&self, text: &'a str) -> &'a str {
        let remaining = MAX_RUN_SCALARS - self.run_scalars.get();
        if remaining == 0 {
            return "";
        }
        let mut offsets = text.char_indices();
        let (end, consumed) = if let Some((byte, _)) = offsets.nth(remaining) { (byte, remaining) } else { (text.len(), text.chars().count()) };
        self.run_scalars.set(self.run_scalars.get() + consumed);
        &text[..end]
    }
}

/// Font-independent proportions in hundredths of an em. Keep shared
/// measurements in one place so equivalent constructions align.
pub(super) fn fallback(metric: C) -> f32 {
    use C::*;
    let hundredths: i16 = match metric {
        RadicalKernAfterDegree => -55,
        FractionDenominatorGapMin | FractionNumeratorGapMin => 4,
        OverbarRuleThickness
        | UnderbarRuleThickness
        | FractionRuleThickness
        | RadicalRuleThickness
        | RadicalExtraAscender
        | RadicalVerticalGap
        | UnderbarExtraDescender
        | OverbarExtraAscender
        | SpaceAfterScript
        | SubscriptBaselineDropMin => 5,
        UpperLimitGapMin | LowerLimitGapMin | SkewedFractionVerticalGap | StretchStackGapAboveMin | StretchStackGapBelowMin => 10,
        SuperscriptBottomMin => 11,
        FractionDenomDisplayStyleGapMin | FractionNumDisplayStyleGapMin | StackGapMin => 12,
        MathLeading | OverbarVerticalGap | UnderbarVerticalGap | RadicalDisplayStyleVerticalGap => 15,
        SubscriptShiftDown | SubSuperscriptGapMin | UpperLimitBaselineRiseMin | StretchStackTopShiftUp => 20,
        AxisHeight | SuperscriptBaselineDropMax => 25,
        RadicalKernBeforeDegree | StackDisplayStyleGapMin => 28,
        SuperscriptShiftUpCramped => 29,
        FractionDenominatorShiftDown | StackBottomShiftDown => 34,
        SkewedFractionHorizontalGap => 35,
        SuperscriptShiftUp | SuperscriptBottomMaxWithSubscript | SubscriptTopMax => 36,
        FractionNumeratorShiftUp => 39,
        StackTopShiftUp => 44,
        AccentBaseHeight => 45,
        LowerLimitBaselineDropMin | StretchStackBottomShiftDown => 60,
        FlattenedAccentBaseHeight => 66,
        StackTopDisplayStyleShiftUp | FractionNumeratorDisplayStyleShiftUp => 68,
        StackBottomDisplayStyleShiftDown | FractionDenominatorDisplayStyleShiftDown => 69,
    };
    f32::from(hundredths) / 100.
}

pub(super) fn wide_accent(ch: char) -> bool {
    matches!(ch,'\u{20d0}'..='\u{20d1}'|'\u{20d6}'..='\u{20d7}'|'\u{20e1}'|'←'|'→'|'↔'|'⎴'|'⎵'|'\u{23dc}'..='\u{23df}')
}

pub(super) fn op_char(atom: &Bx) -> Option<char> {
    atom.items.iter().find_map(|item| match item {
        MItem::Glyphs { text, .. } if text.len() <= 4 => text.parse::<char>().ok(),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stretching_accepts_horizontal_pairs_only() {
        for (set, expected) in [("←→↔⏜⏝⏞⏟⎴⎵", true), ("↑↓↕^~∫", false)] {
            for ch in set.chars() {
                assert_eq!(wide_accent(ch), expected, "{ch}");
            }
        }
    }
}
