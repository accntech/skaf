//! Resolve an equation tree into positioned atoms and editor caret slots.

use super::{
    C, Ctx, FontDb, LimLoc, MAX_DEPTH, MItem, MNode, MRun, MScr, MSty, Rgb, ScriptKind,
    bx::{Bx, Cls, St, classes, compose, finalize},
    glyphs::TextAtom,
    is_integral, math_alnum,
    state::{MAX_NODES, class_of},
};
use skaf_docs_fonts::FaceRef;

// Positions are bounded by the node and shaped-scalar budgets. The text
// offset can count unshaped input, so keep that one at native width.
pub(super) struct DisplayFence {
    atom: u32,
    node: u32,
    offset: usize,
}

// The candidates are produced in document order and evaluated from the end.
// Each successful split occupies a contiguous stretch of this shared buffer.
#[derive(Default)]
struct FenceSplits {
    lengths: Vec<(usize, usize)>,
    fragments: Vec<Bx>,
}

impl FenceSplits {
    fn apply(self, atoms: impl ExactSizeIterator<Item = Bx>) -> Vec<Bx> {
        let size = atoms.len() - self.lengths.len() + self.fragments.len();
        let mut boxes = Vec::with_capacity(size);
        let mut splits = self.lengths.into_iter().rev().peekable();
        let mut replacement = self.fragments.into_iter().rev();
        for (index, original) in atoms.enumerate() {
            match splits.next_if(|&(atom, _)| atom == index) {
                Some((_, count)) => boxes.extend(replacement.by_ref().take(count)),
                None => boxes.push(original),
            }
        }
        boxes
    }
}

#[cfg(test)]
mod fence_tests;

impl Ctx {
    pub(super) fn arg(&mut self, children: &[MNode], style: St, depth: usize) -> Bx {
        let row = self.row(children, style, depth, 0).into_iter().map(|(atom, _)| atom).collect();
        let em = self.em(style);
        let mut out = compose(row, style, em);
        finalize(&mut out, &self.path, em);
        out
    }

    pub(super) fn sub(&mut self, argument: usize, children: &[MNode], style: St, depth: usize) -> Bx {
        if let Some(&parent) = self.node_stack.last() {
            self.path.push((parent, argument));
        } else {
            self.path.push((0, argument));
        }
        let result = match children {
            [] => self.placeholder(style),
            _ => self.arg(children, style, depth),
        };
        self.path.pop();
        result
    }

    pub(super) fn placeholder(&mut self, st: St) -> Bx {
        let em = self.em(st);
        let inset = em * 0.05;
        let top = em * 0.7;
        let below = em * 0.06;
        let span = em * 0.56;
        let corners = [(inset, -below), (inset + span, -below), (inset + span, top), (inset, top)];
        let items = (0..4)
            .map(|edge| {
                let (x0, y0) = corners[edge];
                let (x1, y1) = corners[(edge + 1) % 4];
                MItem::ScreenOnly(Box::new(MItem::Line { x0, y0, x1, y1, width: (em * 0.035).max(0.4), color: Rgb(96, 96, 96), dotted: true }))
            })
            .collect();
        let mut frame = Bx { w: span + inset * 2., a: top, d: below, items, ..Bx::default() };
        frame.slot(&self.path, 0, inset);
        finalize(&mut frame, &self.path, em);
        frame
    }

    pub(super) fn hint(&mut self, st: St) -> Bx {
        let scale = self.size(st);
        let prompt = skaf_docs_fonts::word::resolve(&self.text_font, false, false);
        let synth = (prompt.synth_bold, prompt.synth_italic);
        let Bx { w, a, d, ic, items, classes, .. } = self.glyphs(prompt.face, "Type an equation", scale, 0, Rgb(128, 128, 128), synth);
        let mut display =
            Bx { w, a, d, ic, classes, items: items.into_iter().map(|glyph| MItem::ScreenOnly(Box::new(glyph))).collect(), ..Bx::default() };
        display.slot(&[], 0, 0.);
        finalize(&mut display, &[], scale);
        display
    }

    pub(super) fn row(&mut self, children: &[MNode], style: St, depth: usize, offset: usize) -> Vec<(Bx, usize)> {
        if children.is_empty() {
            return Vec::new();
        }
        self.row_with_fences(children, style, depth, offset, None)
    }

    pub(super) fn row_with_fences(
        &mut self,
        children: &[MNode],
        style: St,
        depth: usize,
        mut offset: usize,
        mut fences: Option<&mut Vec<DisplayFence>>,
    ) -> Vec<(Bx, usize)> {
        let mut atom_list = Vec::new();
        if depth > MAX_DEPTH {
            return atom_list;
        }
        let mut segment = 0usize;
        for (index, child) in children.iter().enumerate() {
            if !self.visit_node() {
                break;
            }
            if let MNode::Run(run) = child {
                let start = atom_list.len();
                self.emit_run(run, style, offset, |atom, alignment| {
                    segment += usize::from(alignment);
                    atom_list.push((atom, segment));
                });
                if let Some((first, _)) = atom_list.get_mut(start) {
                    first.brk = run.brk;
                }
                offset = offset.saturating_add(run.text.chars().count());
                continue;
            }

            self.node_stack.push(index);
            let operator = matches!(child, MNode::Func { .. } | MNode::Nary { .. });
            if operator {
                let [mut sign, mut operand] = self.operator(child, style, depth + 1);
                sign.slot(&self.path, offset, 0.);
                operand.slot(&self.path, offset + 1, operand.w);
                atom_list.push((sign, segment));
                atom_list.push((operand, segment));
            } else {
                let mut atom = self.node(child, style, depth + 1);
                atom.slot(&self.path, offset, 0.);
                atom.slot(&self.path, offset + 1, atom.w);
                if let Some(catalog) = fences.as_deref_mut()
                    && matches!(child, MNode::Delim { beg: Some(_), end: Some(_), elems, .. } if elems.len() == 1)
                    && let (Ok(atom), Ok(node)) = (u32::try_from(atom_list.len()), u32::try_from(index))
                {
                    catalog.push(DisplayFence { atom, node, offset });
                }
                atom_list.push((atom, segment));
            }
            self.node_stack.pop();
            offset += 1;
        }
        atom_list
    }

    pub(super) fn open_display_fences(&mut self, children: &[MNode], style: St, atoms: &mut Vec<Bx>, fences: Vec<DisplayFence>, avail: f32) -> bool {
        let mut splits = FenceSplits::default();
        for candidate in fences.into_iter().rev() {
            let capacity = MAX_NODES - self.nodes;
            if capacity == 0 {
                break;
            }
            let index = candidate.atom as usize;
            if let Some(original) = atoms.get(index)
                && original.w > avail
                && let Some(MNode::Delim { beg: Some(begin), end: Some(end), grow, shp_match, elems, .. }) = children.get(candidate.node as usize)
                && let [body] = elems.as_slice()
                && body.len() <= capacity
                && body.iter().all(plain_fence_run)
            {
                let start = splits.fragments.len();
                self.shape_fence_body(body, style, candidate.node as usize, original, &mut splits.fragments);

                let inner = &splits.fragments[start..];
                let wrap = classes(inner)
                    .into_iter()
                    .zip(inner)
                    .any(|(edges, b)| matches!(edges, (Cls::Bin, Cls::Bin) | (Cls::Rel, Cls::Rel)) && b.attachment.is_some() && b.classes.is_some());
                if !wrap {
                    splits.fragments.truncate(start);
                    continue;
                }

                let (ascent, descent) = extents(inner);
                let mut opening = self.delimiter(*begin, ascent, descent, style, *grow, *shp_match).cls(Cls::Open);
                let mut closing = self.delimiter(*end, ascent, descent, style, *grow, *shp_match).cls(Cls::Close);
                opening.slot(&self.path, candidate.offset, 0.);
                closing.slot(&self.path, candidate.offset + 1, closing.w);

                // Store this segment in reverse because the replacement stream
                // walks the complete buffer from the other end.
                splits.fragments[start..].reverse();
                splits.fragments.insert(start, closing);
                splits.fragments.push(opening);
                splits.lengths.push((index, splits.fragments.len() - start));
            }
        }
        if splits.lengths.is_empty() {
            return false;
        }
        *atoms = splits.apply(std::mem::take(atoms).into_iter());
        true
    }

    fn shape_fence_body(&mut self, body: &[MNode], style: St, node: usize, original: &Bx, output: &mut Vec<Bx>) {
        self.path.push((node, 0));
        let height = original.slots.iter().find(|slot| slot.path == self.path).map(|slot| (slot.a, slot.d));
        let mut offset = 0usize;
        for entry in body {
            let MNode::Run(run) = entry else { continue };
            if !self.visit_node() {
                break;
            }
            let shaped = output.len();
            self.emit_run(run, style, offset, |atom, _| output.push(atom));
            if let Some((ascent, descent)) = height {
                for stop in output[shaped..].iter_mut().flat_map(|atom| &mut atom.slots) {
                    (stop.a, stop.d) = (ascent, descent);
                }
            }
            offset = offset.saturating_add(run.text.chars().count());
        }
        self.path.pop();
    }

    pub(super) fn run_atoms(&self, run: &MRun, style: St) -> Vec<Bx> {
        let mut output = Vec::new();
        self.emit_run(run, style, 0, |atom, _| output.push(atom));
        output
    }

    // Stream into the caller's row so a long run never needs a second array of boxes.
    fn emit_run(&self, run: &MRun, style: St, offset: usize, mut emit: impl FnMut(Bx, bool)) {
        let path = self.path.as_slice();
        let size = run.size.filter(|v| v.is_finite()).unwrap_or(self.base).clamp(1., 1638.) * self.scale(style.level());
        let color = run.color.unwrap_or(self.color);
        let text = self.take_run_text(&run.text);
        if run.nor {
            let family = run.font.as_deref().filter(|name| !name.eq_ignore_ascii_case("Cambria Math")).unwrap_or(&self.text_font);
            let (bold, italic) = font_style(run.sty, false);
            let rs = skaf_docs_fonts::word::resolve(family, bold, italic);
            let paint = TextAtom { face: rs.face, text, size, level: 0, color, synth: (rs.synth_bold, rs.synth_italic), path, k0: offset };
            let mut atom = self.text_atom(paint).cls(Cls::Ord);
            atom.attachment = None;
            emit(atom, false);
            return;
        }

        let shape = |text: &str, face: &FaceRef, slant: bool, i| {
            self.text_atom(TextAtom { face: face.clone(), text, size, level: style.level(), color, synth: (false, slant), path, k0: offset + i })
        };
        let mut pending = String::new();
        let mut metrics = (self.face.clone(), false);
        let mut start = 0;
        let flush = |send: &mut dyn FnMut(Bx, bool), pending: &mut String, pair: &(FaceRef, bool), start| {
            if !pending.is_empty() {
                send(shape(pending, &pair.0, pair.1, start).cls(Cls::Ord), false);
                pending.clear();
            }
        };

        for (index, ch) in text.chars().enumerate() {
            let alignment = ch == '&' && !run.lit;
            if alignment || matches!(ch, ' ' | '\u{2061}' | '\u{2062}' | '\u{2063}' | '\u{200B}') {
                flush(&mut emit, &mut pending, &metrics, start);
                let width = if ch == ' ' { size * 0.4 } else { 0. };
                let mut space = Bx { classes: None, w: width, ..Bx::default() };
                space.slot(path, offset + index, 0.);
                space.slot(path, offset + index + 1, width);
                emit(space, alignment);
                continue;
            }
            let literal = run.lit;
            let ch = if literal { ch } else { operator_symbol(ch) };
            let default_slant = !style.upright && !literal && run.scr == MScr::Roman && ch.is_alphabetic() && !('\u{391}'..='\u{3a9}').contains(&ch);
            let (bold, italic) = font_style(run.sty, default_slant);
            let unicode = math_alnum(ch, bold, italic, run.scr);
            let (symbol, slant, covered) = if unicode != ch {
                if self.face.covers(unicode) { (unicode, false, true) } else { (ch, italic, self.face.covers(ch)) }
            } else {
                (ch, false, self.face.covers(ch))
            };
            let fallback = (!covered && !symbol.is_whitespace()).then(|| FontDb::global().fallback_for(symbol, self.face.id())).flatten();
            let face = fallback.map_or_else(|| self.face.clone(), |f| FaceRef::of(&f));
            let class = if literal { Cls::Ord } else { class_of(symbol) };
            if class != Cls::Ord || face != metrics.0 || slant != metrics.1 {
                flush(&mut emit, &mut pending, &metrics, start);
            }
            if class == Cls::Ord {
                if pending.is_empty() {
                    metrics = (face, slant);
                    start = index;
                }
                pending.push(symbol);
            } else {
                let mut utf8 = [0; 4];
                emit(shape(symbol.encode_utf8(&mut utf8), &face, slant, index).cls(class), false);
            }
        }
        flush(&mut emit, &mut pending, &metrics, start);
    }

    fn operator(&mut self, operator: &MNode, st: St, depth: usize) -> [Bx; 2] {
        if let MNode::Func { name, e } = operator {
            let name = self.sub(0, name, St { upright: true, ..st }, depth);
            let operand = self.sub(1, e, St { upright: false, ..st }, depth);
            return [name.cls(Cls::Op), operand];
        }
        let MNode::Nary { chr, lim_loc, grow, sub_hide, sup_hide, sub, sup, e } = operator else {
            return [Bx::default(), Bx::default()];
        };
        let operand = self.sub(2, e, st, depth);
        let kind = lim_loc.unwrap_or(if is_integral(*chr) { LimLoc::SubSup } else { LimLoc::UndOvr });
        let sign = self.operator_sign(*chr, *grow, operand.a + operand.d, st);
        let baseline = self.axis(st) - centered(sign.a, sign.d);
        let (slant, width) = (sign.ic, sign.w);
        let mut base = Bx { w: width, ..Bx::default() };
        base.put(sign, 0., baseline);
        let below = (!sub_hide).then(|| self.sub(0, sub, st.script().cramp(), depth));
        let above = (!sup_hide).then(|| self.sub(1, sup, st.script(), depth));
        let box_ = if st.display() && kind == LimLoc::UndOvr {
            self.limits(base, below, above, slant, st, true)
        } else {
            base.ic = slant;
            self.attach_op(base, below, above, st)
        };
        [box_.cls(Cls::Op), operand]
    }

    fn operator_sign(&self, ch: char, grow: bool, contents: f32, st: St) -> Bx {
        let size = self.size(st);
        let id = self.face.glyph_for(ch);
        if id == 0 {
            return self.char_glyphs(ch, if st.display() { size * 1.4 } else { size }, 0);
        }
        let Some(table) = &self.t else {
            return self.glyph_id(id, size, self.color);
        };
        let minimum = if st.display() { table.display_operator_min_height * size / self.upem } else { 0. };
        let target = if grow { minimum.max(contents) } else { minimum };
        if target <= 0. {
            return self.glyph_id(id, size, self.color);
        }
        if grow {
            return self.stretch_v(id, target, size).unwrap_or_else(|| self.glyph_id(id, size, self.color));
        }
        let desired = target.min(size * 1.2) * self.upem / size;
        let (glyph, actual) = table.vert.get(&id).and_then(|recipe| recipe.closest(desired)).unwrap_or((id, desired));
        let scale = if actual > 0. { (desired / actual).clamp(0.6, 1.5) } else { 1. };
        let adjusted = if (0.9..=1.1).contains(&scale) { size } else { size * scale };
        self.glyph_id(glyph, adjusted, self.color)
    }

    fn node(&mut self, source: &MNode, st: St, level: usize) -> Bx {
        if level > MAX_DEPTH {
            return Bx::default();
        }
        let depth = level + 1;
        match source {
            MNode::Run(run) => compose(self.run_atoms(run, st), st, self.em(st)),
            MNode::Frac { kind, num, den } => self.frac(*kind, num, den, st, depth),
            MNode::Rad { deg, deg_hide, e } => self.radical(deg, *deg_hide, e, st, depth),
            MNode::Nary { .. } | MNode::Func { .. } => compose(Vec::from(self.operator(source, st, depth)), st, self.em(st)),
            MNode::Script { kind, base, sub, sup } => {
                let base = self.sub(0, base, st, depth);
                let script_style = st.script();
                let low = (*kind != ScriptKind::Sup).then(|| self.sub(1, sub, script_style.cramp(), depth));
                let high = (*kind != ScriptKind::Sub).then(|| self.sub(2, sup, script_style, depth));
                if *kind == ScriptKind::Pre {
                    let mut result = self.attach(Bx::default(), low, high, st, false);
                    result.classes = Some(base.edges());
                    result.advance(base, 0.);
                    result
                } else {
                    let single = base.attachment.is_some();
                    self.attach(base, low, high, st, single)
                }
            }
            MNode::Delim { beg, end, sep, grow, shp_match, elems } => {
                let children = elems.iter().enumerate().map(|(index, row)| self.sub(index, row, st, depth)).collect::<Vec<_>>();
                let (above, below) = extents(&children);
                let delimiter = |ch| self.delimiter(ch, above, below, st, *grow, *shp_match);
                let mut result =
                    Bx { classes: Some((beg.map_or(Cls::Inner, |_| Cls::Open), end.map_or(Cls::Inner, |_| Cls::Close))), ..Bx::default() };
                if let Some(ch) = beg {
                    result.advance(delimiter(*ch), 0.);
                }
                for (index, child) in children.into_iter().enumerate() {
                    if index != 0
                        && let Some(ch) = sep
                    {
                        result.advance(delimiter(*ch), 0.);
                    }
                    result.advance(child, 0.);
                }
                if let Some(ch) = end {
                    result.advance(delimiter(*ch), 0.);
                }
                result
            }
            MNode::Lim { upper, e, lim } => {
                let base = self.sub(0, e, st, depth);
                let classes = base.edges();
                let small = St { upright: false, ..st.script() };
                let child = self.sub(1, lim, if *upper { small } else { small.cramp() }, depth);
                let (low, high) = if *upper { (None, Some(child)) } else { (Some(child), None) };
                let mut result = self.limits(base, low, high, 0., st, false);
                result.classes = Some(classes);
                result
            }
            MNode::Acc { chr, e } => self.accent(*chr, e, st, depth),
            MNode::Bar { top, e } => {
                let box_ = self.sub(0, e, st, depth);
                self.bar(box_, *top, st)
            }
            MNode::BorderBox { hide, strike, e } => {
                let box_ = self.sub(0, e, st, depth);
                self.border_box(box_, hide, strike, st)
            }
            MNode::Boxed { e } => self.sub(0, e, st, depth),
            MNode::GroupChr { chr, top, e } => {
                let box_ = self.sub(0, e, st, depth);
                self.group_chr(box_, *chr, *top, st)
            }
            MNode::EqArr { rows } => self.eq_arr(rows, st, depth),
            MNode::Matrix { rows, col_jc } => self.matrix(rows, col_jc, st, depth),
            MNode::Phant { show, zero_wid, zero_asc, zero_desc, e } => {
                let mut result = self.sub(0, e, st, depth);
                if !show {
                    result.items.clear();
                }
                if *zero_wid {
                    result.w = 0.;
                }
                if *zero_asc {
                    result.a = 0.;
                }
                if *zero_desc {
                    result.d = 0.;
                }
                result.attachment = None;
                result
            }
        }
    }

    fn bar(&self, nucleus: Bx, above: bool, st: St) -> Bx {
        let (rule, gap, extra) = if above {
            (C::OverbarRuleThickness, C::OverbarVerticalGap, C::OverbarExtraAscender)
        } else {
            (C::UnderbarRuleThickness, C::UnderbarVerticalGap, C::UnderbarExtraDescender)
        };
        let width = self.k(rule, st).max(0.4);
        let space = self.k(gap, st);
        let y = if above { nucleus.a + space } else { -nucleus.d - space - width };
        let advance = nucleus.w;
        let mut result = Bx { w: advance, ..Bx::default() };
        result.put(nucleus, 0., 0.);
        result.rule([0., y], [advance, width], self.color);
        if above {
            result.a = result.a.max(y + width + self.k(extra, st));
        } else {
            result.d = result.d.max(-y + self.k(extra, st));
        }
        result
    }

    fn border_box(&self, nucleus: Bx, hidden: &[bool; 4], strike: &[bool; 4], st: St) -> Bx {
        let pad = self.em(st) * 0.12;
        let rule = self.k(C::FractionRuleThickness, st).max(0.4);
        let width = (nucleus.w + pad * 2.) + rule * 2.;
        let inner_top = nucleus.a + pad;
        let low = -(nucleus.d + pad) - rule;
        let high = inner_top + rule;
        let mut result = Bx { w: width, ..Bx::default() };
        let middle = (inner_top - (nucleus.d + pad)) * 0.5;
        result.put(nucleus, pad + rule, 0.);
        let sides = [(0., inner_top, width, rule), (0., low, width, rule), (0., low, rule, high - low), (width - rule, low, rule, high - low)];
        for ((x, y, w, h), &hide) in sides.into_iter().zip(hidden) {
            if !hide {
                result.rule([x, y], [w, h], self.color);
            }
        }
        let center = width * 0.5;
        let strikes = [(0., middle, width, middle), (center, low, center, high), (0., low, width, high), (0., high, width, low)];
        for ((x0, y0, x1, y1), &show) in strikes.into_iter().zip(strike) {
            if show {
                result.items.push(MItem::Line { x0, y0, x1, y1, width: rule, color: self.color, dotted: false });
            }
        }
        (result.a, result.d) = (result.a.max(high), result.d.max(-low));
        result
    }

    fn group_chr(&self, nucleus: Bx, mark: char, top: bool, st: St) -> Bx {
        let scale = self.size(st);
        let sign = self.stretch_h(self.face.glyph_for(mark), nucleus.w, scale).unwrap_or_else(|| self.char_glyphs(mark, scale, 0));
        let span = nucleus.w.max(sign.w);
        let mut out = Bx { w: span, ..Bx::default() };
        let y = if top {
            nucleus.a + self.k(C::StretchStackGapAboveMin, st) + sign.d
        } else {
            -nucleus.d - self.k(C::StretchStackGapBelowMin, st) - sign.a
        };
        let (a, b) = (centered(span, nucleus.w), centered(span, sign.w));
        out.put(nucleus, a, 0.);
        out.put(sign, b, y);
        out
    }
}

fn operator_symbol(ch: char) -> char {
    match ch {
        '-' => '−',
        '*' => '∗',
        '\'' => '′',
        _ => ch,
    }
}

fn font_style(style: Option<MSty>, default_slant: bool) -> (bool, bool) {
    match style {
        Some(MSty::Plain) => (false, false),
        Some(MSty::Bold) => (true, false),
        Some(MSty::Italic) => (false, true),
        Some(MSty::BoldItalic) => (true, true),
        None => (false, default_slant),
    }
}

fn plain_fence_run(node: &MNode) -> bool {
    let MNode::Run(run) = node else { return false };
    run.brk.is_none() && !run.lit && !run.nor && !run.text.contains('&')
}

fn extents(boxes: &[Bx]) -> (f32, f32) {
    boxes.iter().fold((0f32, 0f32), |(above, below), box_| (above.max(box_.a), below.max(box_.d)))
}

fn centered(wide: f32, narrow: f32) -> f32 {
    (wide - narrow) * 0.5
}
