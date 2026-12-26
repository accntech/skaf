//! Position scripts and compound math boxes using OpenType MATH metrics.

use super::bx::{Bx, Cls, St};
use super::state::wide_accent;
use super::{Arg, C, ColJc, Ctx, FracKind, MItem, MNode, glyph_bounds};

fn centered(container: f32, width: f32) -> f32 {
    (container - width) * 0.5
}

fn side_script_width(script_end: f32, nucleus: f32, pad: f32) -> f32 {
    if script_end > nucleus { script_end + pad } else { nucleus }
}

impl Ctx {
    pub(super) fn limits(&self, nucleus: Bx, lower: Option<Bx>, upper: Option<Bx>, slant: f32, st: St, large: bool) -> Bx {
        let span = lower.iter().chain(&upper).fold(nucleus.w, |width, box_| width.max(box_.w));
        let mut result = Bx { w: span, ..Bx::default() };
        let top = nucleus.a;
        let bottom = nucleus.d;
        let x = centered(span, nucleus.w);
        result.put(nucleus, x, 0.);
        if let Some(label) = upper {
            let gap = self.k(C::UpperLimitGapMin, st) + label.d;
            let shift = if large { gap.max(self.k(C::UpperLimitBaselineRiseMin, st)) } else { gap };
            let x = centered(span, label.w) + slant * 0.5;
            result.put(label, x, top + shift);
        }
        if let Some(label) = lower {
            let gap = self.k(C::LowerLimitGapMin, st) + label.a;
            let shift = if large { gap.max(self.k(C::LowerLimitBaselineDropMin, st)) } else { gap };
            let x = centered(span, label.w) - slant * 0.5;
            result.put(label, x, -(bottom + shift));
        }
        result
    }

    fn script_y(&self, base: &Bx, lower: Option<&Bx>, upper: Option<&Bx>, st: St, single: bool) -> (f32, f32) {
        let k = |metric| self.k(metric, st);
        let mut above = upper.map_or(0., |script| {
            let lift = if st.cramped { C::SuperscriptShiftUpCramped } else { C::SuperscriptShiftUp };
            let required = k(lift).max(script.d + k(C::SuperscriptBottomMin));
            if single { required } else { required.max(base.a - k(C::SuperscriptBaselineDropMax)) }
        });
        let mut below = lower.map_or(0., |script| {
            let required = k(C::SubscriptShiftDown).max(script.a - k(C::SubscriptTopMax));
            if single { required } else { required.max(base.d + k(C::SubscriptBaselineDropMin)) }
        });
        if let (Some(sub), Some(sup)) = (lower, upper) {
            let space = (above - sup.d) - (sub.a - below);
            let minimum = k(C::SubSuperscriptGapMin);
            if space < minimum {
                below += minimum - space;
                let shift = (k(C::SuperscriptBottomMaxWithSubscript) - (above - sup.d)).max(0.);
                above += shift;
                below -= shift;
            }
        }
        (-below, above)
    }

    pub(super) fn attach(&self, base: Bx, sub: Option<Bx>, sup: Option<Bx>, st: St, char_base: bool) -> Bx {
        let (low, high) = self.script_y(&base, sub.as_ref(), sup.as_ref(), st, char_base);
        let width = base.w;
        let rise_x = width + base.ic;
        let mut layout = Bx { w: width, classes: Some(base.edges()), ..Bx::default() };
        layout.put(base, 0., 0.);
        for (script, x, y) in [(sup, rise_x, high), (sub, width, low)] {
            if let Some(box_) = script {
                layout.w = layout.w.max(x + box_.w);
                layout.put(box_, x, y);
            }
        }
        layout.w = side_script_width(layout.w, width, self.k(C::SpaceAfterScript, st));
        layout
    }

    pub(super) fn attach_op(&self, mut operator: Bx, sub: Option<Bx>, sup: Option<Bx>, st: St) -> Bx {
        let shift_x = (operator.w - std::mem::take(&mut operator.ic)).max(0.);
        let (drop, _) = self.script_y(&operator, sub.as_ref(), None, st, false);
        let mut out = self.attach(operator, None, sup, st, false);
        if let Some(script) = sub {
            out.w = out.w.max(shift_x + script.w + self.k(C::SpaceAfterScript, st));
            out.put(script, shift_x, drop);
        }
        out
    }

    fn ratio_stack(&self, n: &Bx, d: &Bx, bar: bool, st: St) -> (f32, f32) {
        let k = |v| self.k(v, st);
        if bar {
            let [num, denom, upper, lower] = if st.display() {
                [
                    C::FractionNumeratorDisplayStyleShiftUp,
                    C::FractionDenominatorDisplayStyleShiftDown,
                    C::FractionNumDisplayStyleGapMin,
                    C::FractionDenomDisplayStyleGapMin,
                ]
            } else {
                [C::FractionNumeratorShiftUp, C::FractionDenominatorShiftDown, C::FractionNumeratorGapMin, C::FractionDenominatorGapMin]
            }
            .map(k);
            let axis = self.axis(st);
            let half_rule = k(C::FractionRuleThickness) * 0.5;
            (num.max(upper + half_rule + axis + n.d), denom.max(lower + half_rule - axis + d.a))
        } else {
            let [top, bottom, gap] = if st.display() {
                [C::StackTopDisplayStyleShiftUp, C::StackBottomDisplayStyleShiftDown, C::StackDisplayStyleGapMin]
            } else {
                [C::StackTopShiftUp, C::StackBottomShiftDown, C::StackGapMin]
            }
            .map(k);
            let need = (gap - ((top - n.d) - (d.a - bottom))).max(0.) * 0.5;
            (top + need, bottom + need)
        }
    }

    pub(super) fn frac(&mut self, kind: FracKind, num: &[MNode], den: &[MNode], st: St, depth: usize) -> Bx {
        match kind {
            FracKind::Linear => {
                let head = self.sub(0, num, st, depth);
                let last = self.sub(1, den, st, depth);
                let slash = self.glyphs(self.face.clone(), "/", self.size(st), st.level(), self.color, (false, false)).cls(Cls::Ord);
                // hcat preserves classes and glyph identity rules at the atom boundary.
                super::bx::hcat(vec![head, slash, last])
            }
            FracKind::Skewed => {
                let n = self.sub(0, num, st.script(), depth);
                let d = self.sub(1, den, st.script().cramp(), depth);
                let slash = self.glyphs(self.face.clone(), "⁄", self.size(st), 0, self.color, (false, false));
                let x_gap = self.k(C::SkewedFractionHorizontalGap, st) * 0.5;
                let rise = self.k(C::SkewedFractionVerticalGap, st) * 0.5;
                let x_slash = n.w + x_gap;
                let x_den = x_slash + slash.w + x_gap;
                let mut out = Bx { w: x_den + d.w, ..Bx::default() };
                for (box_, x, y) in [(n, 0., (self.axis(st) + rise).max(0.)), (slash, x_slash, 0.), (d, x_den, -rise)] {
                    out.put(box_, x, y);
                }
                out
            }
            FracKind::Bar | FracKind::NoBar => {
                let smaller = st.frac();
                let top = self.sub(0, num, St { cramped: st.cramped, ..smaller }, depth);
                let bottom = self.sub(1, den, smaller.cramp(), depth);
                let bar = kind == FracKind::Bar;
                let (up, down) = self.ratio_stack(&top, &bottom, bar, st);
                let pad = self.em(st) * 0.08;
                let width = top.w.max(bottom.w) + pad * 2.;
                let mut out = Bx { w: width, ..Bx::default() };
                for (child, dy) in [(top, up), (bottom, -down)] {
                    let dx = centered(width, child.w);
                    out.put(child, dx, dy);
                }
                if bar {
                    let thickness = self.k(C::FractionRuleThickness, st).max(0.4);
                    out.rule([pad * 0.5, self.axis(st) - thickness * 0.5], [width - pad, thickness], self.color);
                }
                out
            }
        }
    }

    pub(super) fn radical(&mut self, degree: &[MNode], hide_degree: bool, radicand: &[MNode], st: St, depth: usize) -> Bx {
        let inner = self.sub(1, radicand, st.cramp(), depth);
        let em = self.size(st);
        let thickness = self.k(C::RadicalRuleThickness, st).max(0.4);
        let spacing = self.k(if st.display() { C::RadicalDisplayStyleVerticalGap } else { C::RadicalVerticalGap }, st);
        let height = inner.a + inner.d + spacing + thickness;
        let sign = self
            .stretch_v(self.face.glyph_for('√'), height, em)
            .unwrap_or_else(|| self.glyphs(self.face.clone(), "√", em, 0, self.color, (false, false)));
        let sign_h = sign.a + sign.d;
        let rule_top = inner.a + (spacing + (sign_h - height).max(0.) * 0.5) + thickness;
        let sign_y = rule_top - sign.a;
        let mut out = Bx::default();
        let mut lead = 0.;
        if !hide_degree {
            let degree_style = st.script().script().cramp();
            let degree = self.sub(0, degree, degree_style, depth);
            let first_kern = self.k(C::RadicalKernBeforeDegree, st);
            lead = (first_kern + degree.w + self.k(C::RadicalKernAfterDegree, st)).max(0.);
            let ratio = self.t.as_ref().map_or(60., |font| font.radical_degree_bottom_raise_percent);
            let y = (sign_y - sign.d) + (ratio / 100.) * sign_h;
            out.put(degree, first_kern, y);
        }
        let x = lead + sign.w;
        out.w = x + inner.w;
        out.put(sign, lead, sign_y);
        out.rule([x, rule_top - thickness], [inner.w, thickness], self.color);
        out.put(inner, x, 0.);
        out.a = out.a.max(rule_top + self.k(C::RadicalExtraAscender, st));
        out
    }

    pub(super) fn accent(&mut self, mark: char, contents: &[MNode], st: St, depth: usize) -> Bx {
        let base = self.sub(0, contents, st.cramp(), depth);
        let mut out = Bx { classes: Some(base.edges()), w: base.w, ..Bx::default() };
        if matches!(mark, '\u{305}' | '\u{AF}' | '\u{304}' | '\u{203E}') {
            let y = base.a + self.k(C::OverbarVerticalGap, st);
            out.put(base, 0., 0.);
            out.rule([0., y], [out.w, self.k(C::OverbarRuleThickness, st).max(0.4)], self.color);
            return out;
        }

        let size = self.size(st);
        let id = self.face.glyph_for(mark);
        let scale = size / self.upem;
        let accent = if id == 0 {
            self.char_glyphs(mark, size, 0)
        } else {
            let pick = || glyph_bounds(&self.face, id).map_or(0., |(left, _, right, _)| (right - left) * size / self.upem);
            if wide_accent(mark) && base.w > pick() * 1.2 {
                self.stretch_h(id, base.w, size).unwrap_or_else(|| self.glyph_id(id, size, self.color))
            } else {
                self.glyph_id(id, size, self.color)
            }
        };
        let attach = base.attachment.unwrap_or(base.w * 0.5);
        let mut accent_point = accent.w * 0.5;
        if let Some(MItem::Glyphs { glyphs, .. }) = accent.items.first()
            && let [(id, ..)] = glyphs.as_slice()
        {
            accent_point = self.t.as_ref().and_then(|math| math.top_accent.get(id)).map_or_else(
                || glyph_bounds(&self.face, *id).map_or(accent_point, |(left, _, right, _)| (left + right) * 0.5 * scale),
                |point| point * scale,
            );
        }
        let left = attach - accent_point;
        let shift = if left < 0. && accent.w > base.w { centered(base.w, accent.w) } else { left };
        let y = (base.a - self.k(C::AccentBaseHeight, st)).max(0.);
        out.ic = base.ic;
        out.put(base, 0., 0.);
        out.put(accent, shift, y);
        out
    }

    pub(super) fn matrix(&mut self, rows: &[Vec<Arg>], justifications: &[ColJc], st: St, depth: usize) -> Bx {
        const ROW_CAP: usize = 1000;
        const COL_CAP: usize = 64;

        let rows = &rows[..rows.len().min(ROW_CAP)];
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0).min(COL_CAP);
        let mut widths = [0f32; COL_CAP];
        let mut boxes = Vec::with_capacity(rows.iter().map(|row| row.len().min(COL_CAP)).sum());
        let mut slot = 0usize;
        for row in rows {
            for (col, symbols) in row.iter().take(COL_CAP).enumerate() {
                let cell = self.sub(slot + col, symbols, st, depth);
                widths[col] = widths[col].max(cell.w);
                boxes.push(cell);
            }
            // Editor cursor slots count all logical columns, including clipped ones.
            slot = slot.saturating_add(row.len());
        }

        let em = self.em(st);
        let gap = em * 0.8;
        let mut cells = boxes.into_iter();
        let placed = rows
            .iter()
            .map(|source| {
                let mut row = Bx::default();
                let mut left = 0.;
                for (i, cell) in (&mut cells).take(source.len().min(COL_CAP)).enumerate() {
                    let spare = widths[i] - cell.w;
                    let align = match justifications.get(i).copied().unwrap_or_default() {
                        ColJc::Center => spare * 0.5,
                        ColJc::Left => 0.,
                        ColJc::Right => spare,
                    };
                    row.put(cell, left + align, 0.);
                    left += widths[i] + gap;
                }
                row.w = (left - gap).max(0.);
                (row, 0.)
            })
            .collect();
        let (mut result, _) = self.stack_rows(placed, st, em * 0.25, em * 1.2);
        result.w = widths[..cols].iter().sum::<f32>() + gap * cols.saturating_sub(1) as f32;
        result
    }
}
