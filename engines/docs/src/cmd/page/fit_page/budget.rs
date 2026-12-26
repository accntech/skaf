//! Saved files may contain location maps or only unkeyed lists of values.
use skaf_docs_model::{FitState, props::LineSpacing};
use std::collections::BTreeMap;

pub(super) const EPS: f32 = 0.0001;

fn line(value: LineSpacing) -> (u8, f32) {
    match value {
        LineSpacing::Physical { length: points, exact: false } => (0, points),
        LineSpacing::Physical { length: points, exact: true } => (1, points),
        LineSpacing::Multiple(lines) => (2, lines),
    }
}

// A changed structure or spacing mode leaves the prior limit in force.
// For older snapshots, query sorted current values for each original interval.
fn reduced<T: Copy>(
    now: (&BTreeMap<String, T>, &[T]),
    then: (&BTreeMap<String, T>, &[T]),
    measure: fn(T) -> (u8, f32),
    lower: impl Fn(f32) -> f32,
) -> bool {
    let (current, values) = now;
    let (original, old) = then;
    if !original.is_empty() {
        return current.len() != original.len()
            || original.iter().any(|(key, &before)| {
                let (unit, minimum) = measure(before);
                !current.get(key).is_some_and(|&after| {
                    let (kind, value) = measure(after);
                    kind == unit && value >= minimum - EPS
                })
            });
    }
    if old.is_empty() {
        return false;
    }
    let mut slots: [Vec<f32>; 3] = Default::default();
    for &item in values {
        let (unit, n) = measure(item);
        if !n.is_nan() {
            slots[unit as usize].push(n);
        }
    }
    for group in &mut slots {
        group.sort_unstable_by(f32::total_cmp);
    }
    old.iter().any(|&item| {
        let (unit, n) = measure(item);
        let bound = lower(n) - EPS;
        let group = &slots[unit as usize];
        let i = group.partition_point(|&x| x < bound);
        group.get(i).is_some_and(|&x| x >= bound && x < n - EPS)
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Budget {
    pub font: f32,
    pub spacing: f32,
}

impl Budget {
    pub fn remaining(base: &FitState, previous: Option<&FitState>) -> Self {
        let mut spent = Self { font: 0., spacing: 1. };
        let Some(prev) = previous else { return spent };
        let points = |n| (0, n);
        if prev.cum_delta > 0.
            && reduced(
                (&base.original_font_locations, &base.original_font_sizes),
                (&prev.original_font_locations, &prev.original_font_sizes),
                points,
                |pt| pt - prev.cum_delta,
            )
        {
            spent.font = prev.cum_delta;
        }
        let scale = |n| n * prev.cum_space;
        if prev.cum_space < 1. - EPS
            && (reduced(
                (&base.original_line_spacing_locations, &base.original_line_spacings),
                (&prev.original_line_spacing_locations, &prev.original_line_spacings),
                line,
                scale,
            ) || reduced(
                (&base.original_paragraph_spacing_locations, &base.original_paragraph_spacings),
                (&prev.original_paragraph_spacing_locations, &prev.original_paragraph_spacings),
                points,
                scale,
            ))
        {
            spent.spacing = prev.cum_space;
        }
        spent
    }

    pub fn limit(self, delta: f32, factor: f32) -> Option<(f32, f32)> {
        if delta > 0. && (self.font >= 1. - EPS || self.font > 0. && self.font + delta > 1. + EPS) {
            return None;
        }
        let use_spacing = self.spacing > 0.94 + EPS && (self.spacing >= 1. - EPS || self.spacing * factor.max(0.94) >= 0.94 - EPS);
        let scale = if use_spacing { factor } else { 1. };
        (delta > 0. || scale < 1. - EPS).then_some((delta, scale))
    }

    pub fn record(self, mut base: FitState, prior: Option<FitState>, current: FitState, delta: f32, scale: f32) -> FitState {
        if let Some(previous) = prior {
            // Move available history out of the successful trial's copy.
            macro_rules! preserve {
                ($($field:ident),*)=>{$(if !previous.$field.is_empty() {base.$field=previous.$field;})*};
            }
            if self.font > 0. {
                preserve!(original_font_sizes, original_font_locations);
            }
            if self.spacing < 1. - EPS {
                preserve!(original_line_spacings, original_line_spacing_locations, original_paragraph_spacings, original_paragraph_spacing_locations);
            }
        }
        base.cum_space = self.spacing * scale;
        base.cum_delta = self.font + delta;
        base.reduced_font_sizes = current.original_font_sizes;
        base.reduced_line_spacings = current.original_line_spacings;
        base.reduced_paragraph_spacings = current.original_paragraph_spacings;
        base
    }
}
