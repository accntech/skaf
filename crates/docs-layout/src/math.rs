//! Coordinates glyphs and caret stops for a laid-out equation.
//!
//! Internal equation coordinates increase to the right and above the baseline.

use std::sync::Arc;

use skaf_docs_fonts::{
    FaceRef, FontDb,
    math::{C, Construction, MathTable, glyph_bounds},
};
use skaf_docs_model::{
    math::{
        Arg, BrkBin, BrkBinSub, ColJc, FracKind, LimLoc, MAX_DEPTH, MNode, MRun, MScr, MSty, Math, MathProps, ScriptKind, is_integral, math_alnum,
        parse_linear,
    },
    props::{Rgb, TextColor},
    resolve::ResolvedChar,
};

// The shaping context and equation boxes own metrics and caret geometry.
mod bx;
mod state;
use self::{bx::St, state::Ctx};

// Row and node code combine glyphs into editable math constructions.
mod glyphs;
mod nodes;
mod rows;
mod structs;

#[derive(Clone, Debug)]
pub enum MItem {
    Glyphs {
        text: String,
        glyphs: Vec<(u32, f32, f32)>,
        ranges: Vec<std::ops::Range<usize>>,
        face: FaceRef,
        size: f32,
        color: Rgb,
        synth_bold: bool,
        synth_italic: bool,
    },
    Rect {
        x: f32,
        /// Bottom edge in the equation's upward-positive coordinates.
        y: f32,
        w: f32,
        h: f32,
        color: Rgb,
    },
    /// A rule between two points, such as a fraction bar.
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        /// Weight in points at the equation's rendered size.
        width: f32,
        color: Rgb,
        dotted: bool,
    },
    ScreenOnly(Box<MItem>),
}

impl MItem {
    fn shift(&mut self, dx: f32, dy: f32) {
        let translate = |x: &mut f32, y: &mut f32| {
            *x += dx;
            *y += dy;
        };
        let mut item = self;
        while let Self::ScreenOnly(inner) = item {
            item = inner.as_mut();
        }
        match item {
            Self::Glyphs { glyphs, .. } => {
                for (_, x, y) in glyphs {
                    translate(x, y);
                }
            }
            Self::Rect { x, y, .. } => translate(x, y),
            Self::Line { x0, y0, x1, y1, .. } => {
                translate(x0, y0);
                translate(x1, y1);
            }
            Self::ScreenOnly(_) => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Slot<P = Vec<(usize, usize)>> {
    pub path: P,
    pub off: usize,
    pub caret: SlotGeometry,
}

/// Caret alignment in math coordinates, where Y increases above the baseline.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SlotGeometry {
    pub x: f32,
    pub y: f32,
    pub a: f32,
    pub d: f32,
}

impl<P> std::ops::Deref for Slot<P> {
    type Target = SlotGeometry;
    fn deref(&self) -> &Self::Target {
        &self.caret
    }
}
impl<P> std::ops::DerefMut for Slot<P> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.caret
    }
}

impl<P> Slot<P> {
    fn hit_cost(&self, x: f32, y: f32) -> f32 {
        let lower = self.y - self.d;
        let upper = self.y + self.a;
        let outside = (lower - y).max(y - upper).max(0.);
        let horizontal = (x - self.x).abs();
        horizontal + if outside == 0. { 0.05 * (self.a + self.d).max(0.1) } else { 3. * outside }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MathLayout<M = Vec<MItem>, S = Vec<Slot>> {
    pub size: MathMetrics,
    pub items: M,
    pub slots: S,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MathMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

impl<M, S> std::ops::Deref for MathLayout<M, S> {
    type Target = MathMetrics;
    fn deref(&self) -> &Self::Target {
        &self.size
    }
}

impl<M: AsRef<[MItem]>, S: AsRef<[Slot]>> MathLayout<M, S> {
    /// Access an equation's geometry without cloning any glyphs or caret stops.
    pub fn as_view(&self) -> MathLayout<&[MItem], &[Slot]> {
        MathLayout { size: self.size, items: self.items.as_ref(), slots: self.slots.as_ref() }
    }
}

impl<M, S: AsRef<[Slot]>> MathLayout<M, S> {
    pub fn slot(&self, argument: &[(usize, usize)], offset: usize) -> Option<&Slot> {
        let mut candidates = self.slots.as_ref().iter().filter(|stop| stop.path == argument);
        let mut best = candidates.next()?;
        let mut distance = best.off.abs_diff(offset);
        while distance != 0 {
            let Some(next) = candidates.next() else { break };
            let gap = next.off.abs_diff(offset);
            if gap < distance {
                best = next;
                distance = gap;
            }
        }
        Some(best)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<&Slot> {
        let mut best = None;
        for stop in self.slots.as_ref() {
            let cost = stop.hit_cost(x, y);
            if best.is_none_or(|(_, lowest)| cost.total_cmp(&lowest).is_lt()) {
                best = Some((stop, cost));
            }
        }
        best.map(|(stop, _)| stop)
    }

    pub fn arg_extent(&self, argument: &[(usize, usize)]) -> Option<(f32, f32, f32, f32)> {
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut top = f32::NEG_INFINITY;
        let mut bottom = f32::NEG_INFINITY;
        let mut found = false;
        for stop in self.slots.as_ref().iter().filter(|stop| stop.path == argument) {
            found = true;
            left = left.min(stop.x);
            right = right.max(stop.x);
            top = top.max(stop.y + stop.a);
            bottom = bottom.max(stop.d - stop.y);
        }
        found.then(|| (left, right, top.min(self.ascent), bottom.min(self.descent)))
    }
}

fn number_marker(row: &[MNode]) -> Option<(usize, usize)> {
    for (index, node) in row.iter().enumerate() {
        if let MNode::Run(run) = node
            && !run.lit
            && let Some(offset) = run.text.find('#')
        {
            return Some((index, offset));
        }
    }
    None
}

pub fn auto_numbers(math: &Math, display: bool) -> u32 {
    let [MNode::EqArr { rows }] = math.nodes.as_slice() else { return 0 };
    if !display {
        return 0;
    }
    u32::try_from(rows.iter().filter(|row| number_marker(row).is_some()).count()).unwrap_or(u32::MAX)
}

fn split_number(row: &[MNode]) -> Option<(Arg, Arg, usize)> {
    let (index, offset) = number_marker(row)?;
    let MNode::Run(run) = &row[index] else { return None };
    let mut equation = row[..index].to_vec();
    let mut label = Vec::new();
    let (left, right) = run.text.split_at(offset);
    let position = equation
        .iter()
        .map(|node| match node {
            MNode::Run(run) => run.text.chars().count(),
            _ => 1,
        })
        .sum::<usize>()
        + left.chars().count();
    if !left.is_empty() {
        equation.push(MNode::Run(MRun { text: left.to_owned(), ..run.clone() }));
    }
    if let Some(right) = right.get(1..).filter(|suffix| !suffix.is_empty()) {
        label.push(MNode::Run(MRun { text: right.to_owned(), ..run.clone() }));
    }
    label.extend_from_slice(&row[index + 1..]);
    Some((equation, label, position))
}

pub fn layout_equation(
    equation: &Math,
    linear: &str,
    format: &ResolvedChar,
    display: bool,
    width: f32,
    styling: &MathProps,
    counter: &mut u32,
) -> MathLayout {
    #[cfg(test)]
    crate::test_fonts();
    let parsed = (equation.nodes.is_empty() && !equation.linear).then(|| parse_linear(linear));
    let content = parsed.as_deref().unwrap_or(&equation.nodes);
    let (face, t) = skaf_docs_fonts::math::resolve_math("Cambria Math");
    let size = format.draw_size().clamp(1., 1638.);
    let mut lay = Ctx {
        t,
        upem: face.upem.max(1.) as f32,
        face,
        base: size,
        color: match format.color {
            TextColor::Auto => Rgb::BLACK,
            TextColor(Some(ink)) => ink,
        },
        text_font: format.font.clone(),
        nodes: 0,
        run_scalars: Default::default(),
        path: Vec::new(),
        node_stack: Vec::new(),
    };
    let style = St::root(display);
    let width = if width.is_finite() { width.clamp(0., 100_000.) } else { 0. };
    let mut geometry = match content {
        [] => lay.hint(style),
        [MNode::EqArr { rows }] if display && rows.iter().any(|row| number_marker(row).is_some()) => lay.numbered(rows, style, width, counter),
        _ if display => lay.wrapped(content, style, width, styling),
        _ => lay.arg(content, style, 0),
    };
    for stop in &mut geometry.slots {
        if stop.a <= 0. && stop.d <= 0. {
            (stop.a, stop.d) = (size * 0.75, size * 0.25);
        }
    }
    MathLayout {
        size: MathMetrics { width: geometry.w.max(0.), ascent: geometry.a.max(0.), descent: geometry.d.max(0.) },
        items: geometry.items,
        slots: geometry.slots,
    }
}

#[cfg(test)]
mod tests;
