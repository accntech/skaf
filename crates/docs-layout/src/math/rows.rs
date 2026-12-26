use super::bx::{Bx, Cls, St, classes, compose, finalize, gaps_between, gaps_for};
use super::state::op_char;
use super::{Arg, BrkBin, BrkBinSub, Ctx, MNode, MRun, MSty, MathProps, split_number};

const MAX_ARRAY_ROWS: usize = 1000;
const MAX_ALIGNMENT_COLUMNS: usize = 64;
const FIT_TOLERANCE: f32 = 0.01;

struct Break {
    at: usize,
    align: Option<u8>,
    repeat: Option<usize>,
}

struct WrappedRow {
    stop: usize,
    at: usize,
    align: Option<u8>,
    prefix: Option<Bx>,
    replacement: Option<Bx>,
}

fn baselines<'a>(rows: impl Iterator<Item = &'a Bx>, gap: f32, skip: f32) -> Vec<f32> {
    let mut previous: Option<f32> = None;
    let mut baseline = 0.0;
    rows.map(|row| {
        if let Some(descent) = previous {
            baseline -= (descent + gap + row.a).max(skip);
        }
        previous = Some(row.d);
        baseline
    })
    .collect()
}

impl Ctx {
    pub(super) fn stack_rows(&self, rows: Vec<(Bx, f32)>, st: St, gap: f32, min_skip: f32) -> (Bx, Vec<f32>) {
        let mut baselines = baselines(rows.iter().map(|(b, _)| b), gap, min_skip);
        let top = rows.first().map_or(0.0, |(row, _)| row.a);
        let bottom = baselines.last().copied().unwrap_or(0.0) - rows.last().map_or(0.0, |(row, _)| row.d);
        let shift = self.axis(st) - 0.5 * (top + bottom);
        let mut stack = Bx::default();
        for ((row, left), y) in rows.into_iter().zip(&mut baselines) {
            *y += shift;
            stack.w = stack.w.max(left + row.w);
            stack.put(row, left, *y);
        }
        (stack, baselines)
    }

    pub(super) fn eq_arr(&mut self, rows: &[Arg], st: St, depth: usize) -> Bx {
        self.eq_rows(rows.iter().map(Vec::as_slice), st, depth).0
    }

    fn eq_rows<'a>(&mut self, rows: impl Iterator<Item = &'a [MNode]>, st: St, depth: usize) -> (Bx, Vec<f32>) {
        let em = self.em(st);
        let node = self.node_stack.last().copied().unwrap_or(0);
        let mut columns = Vec::<f32>::new();
        let mut centered_width = 0.0f32;
        let mut grid = Vec::new();
        for (i, nodes) in rows.take(MAX_ARRAY_ROWS).enumerate() {
            self.path.push((node, i));
            let atoms = if nodes.is_empty() { vec![(self.placeholder(st), 0)] } else { self.row(nodes, st, depth, 0) };
            self.path.pop();

            let gaps = gaps_for(atoms.iter().map(|(b, _)| b), st, em);
            let count = atoms.last().map_or(1, |(_, col)| (col + 1).min(MAX_ALIGNMENT_COLUMNS));
            let mut cells: Vec<Bx> = (0..count).map(|_| Bx::default()).collect();
            for ((atom, col), gap) in atoms.into_iter().zip(gaps) {
                cells[col.min(count - 1)].advance(atom, gap);
            }
            if count == 1 {
                centered_width = centered_width.max(cells[0].w);
            } else {
                columns.resize(columns.len().max(count), 0.0);
                for (width, cell) in columns.iter_mut().zip(&cells) {
                    *width = width.max(cell.w);
                }
            }
            grid.push(cells);
        }

        let column_width: f32 = columns.iter().sum();
        let width = column_width.max(centered_width);
        let mut placed = Vec::with_capacity(grid.len());
        for (i, mut segments) in grid.into_iter().enumerate() {
            let (mut row, drawn_width) = if segments.len() == 1 {
                let row = segments.pop().unwrap_or_default();
                let width = row.w;
                (row, width)
            } else {
                let mut row = Bx::default();
                for (col, (cell, &cw)) in segments.into_iter().zip(&columns).enumerate() {
                    let left = row.w + if col % 2 == 0 { cw - cell.w } else { 0.0 };
                    row.w += cw;
                    row.put(cell, left, 0.0);
                }
                (row, column_width)
            };
            self.path.push((node, i));
            finalize(&mut row, &self.path, em);
            self.path.pop();
            placed.push((row, 0.5 * (width - drawn_width)));
        }

        let (mut array, bases) = self.stack_rows(placed, st, em * 0.1, em * 1.1);
        array.w = array.w.max(width);
        (array, bases)
    }

    pub(super) fn numbered(&mut self, rows: &[Arg], st: St, avail: f32, counter: &mut u32) -> Bx {
        let em = self.em(st);
        let rows = &rows[..rows.len().min(MAX_ARRAY_ROWS)];
        let numbers: Vec<_> = rows.iter().map(|row| split_number(row)).collect();
        let equations = rows.iter().zip(&numbers).map(|(row, parts)| parts.as_ref().map_or(row.as_slice(), |(eq, _, _)| eq.as_slice()));
        self.node_stack.push(0);
        let (equations, baseline) = self.eq_rows(equations, st, 1);
        let mut labels = Vec::new();
        let mut label_width = 0.0f32;
        for ((i, parts), y) in numbers.into_iter().enumerate().zip(baseline) {
            let Some((_, manual, hash)) = parts else { continue };
            self.path.push((0, i));
            *counter = counter.saturating_add(1);
            let mut label = if manual.is_empty() {
                let run = MRun { text: format!("({counter})"), sty: Some(MSty::Plain), ..MRun::default() };
                let mut text = compose(self.run_atoms(&run, St { upright: true, ..st }), st, em);
                text.slots.clear();
                text
            } else {
                let atoms = self.row(&manual, st, 2, hash + 1);
                compose(atoms.into_iter().map(|(b, _)| b).collect(), st, em)
            };
            label.slot(&self.path, hash + 1, 0.0);
            finalize(&mut label, &self.path, em);
            self.path.pop();
            label_width = label_width.max(label.w);
            labels.push((label, y));
        }
        self.node_stack.pop();

        let reserved = equations.w + em + label_width;
        let left = ((avail - equations.w) * 0.5).min(avail - reserved).max(0.0);
        let width = avail.max(left + reserved);
        let mut out = Bx { w: width, ..Bx::default() };
        out.put(equations, left, 0.0);
        for (label, y) in labels {
            let x = width - label.w;
            out.put(label, x, y);
        }
        out
    }

    pub(super) fn wrapped(&mut self, nodes: &[MNode], st: St, avail: f32, props: &MathProps) -> Bx {
        let em = self.em(st);
        let mut fences = Vec::new();
        let mut atoms: Vec<_> =
            self.row_with_fences(nodes, st, 0, 0, st.display().then_some(&mut fences)).into_iter().map(|(atom, _)| atom).collect();
        let mut gaps = gaps_between(&atoms, st, em);
        let width = atoms.iter().map(|atom| atom.w).sum::<f32>() + gaps.iter().sum::<f32>();
        let manual = atoms.iter().skip(1).any(|atom| atom.brk.is_some());
        let indent = if props.continuation.indent.is_finite() { props.continuation.indent.clamp(0.0, 1584.0).min(avail * 0.5) } else { 0.0 };
        let remaining = if props.continuation.at_right { avail } else { avail - indent };
        if !manual && width <= avail + FIT_TOLERANCE || atoms.len() < 2 && fences.is_empty() {
            let mut result = compose(atoms, st, em);
            finalize(&mut result, &self.path, em);
            return result;
        }
        if st.display() && !manual && self.open_display_fences(nodes, st, &mut atoms, fences, remaining) {
            gaps = gaps_between(&atoms, st, em);
        }
        if atoms.len() < 2 {
            let mut result = compose(atoms, st, em);
            finalize(&mut result, &self.path, em);
            return result;
        }

        let operators: Vec<_> = classes(&atoms)
            .into_iter()
            .zip(&atoms)
            .map(|((first, last), atom)| first == last && matches!(first, Cls::Bin | Cls::Rel) && atom.attachment.is_some() && atom.classes.is_some())
            .collect();
        let mut boundaries = vec![Break { at: 0, align: None, repeat: None }];
        for (i, (atom, &is_operator)) in atoms.iter().zip(&operators).enumerate().skip(1) {
            if !is_operator && atom.brk.is_none() {
                continue;
            }
            let at = i + usize::from(is_operator && props.operators.placement != BrkBin::Before);
            if at < atoms.len() {
                let repeat = (is_operator && props.operators.placement == BrkBin::Repeat).then_some(i);
                if let Some(last) = boundaries.last_mut().filter(|last| last.at == at) {
                    last.align = atom.brk.or(last.align);
                    last.repeat = repeat.or(last.repeat);
                } else {
                    boundaries.push(Break { at, align: atom.brk, repeat });
                }
            }
        }
        boundaries.push(Break { at: atoms.len(), align: None, repeat: None });

        let mut lines: Vec<WrappedRow> = Vec::new();
        let mut used = 0.0;
        let mut auto = false;
        for pair in boundaries.windows(2) {
            let start = &pair[0];
            let stop = pair[1].at;
            let lead = gaps[start.at];
            let segment_width: f32 = (start.at..stop).map(|i| atoms[i].w + if i == start.at { 0.0 } else { gaps[i] }).sum();
            let budget = if lines.len() <= 1 { avail } else { remaining };
            if let Some(last) = lines.last_mut() {
                if start.align.is_none() && used + lead + segment_width <= budget + FIT_TOLERANCE {
                    last.stop = stop;
                    used += lead + segment_width;
                    continue;
                }
                auto |= start.align.is_none();
            }

            let mut prefix = None;
            if let Some(i) = start.repeat
                && let Some(original) = op_char(&atoms[i])
            {
                let (end, begin) = repeated_sign(original, props.operators.repeated_subtraction);
                prefix = self.op_glyph(&atoms[i], begin, st);
                if end != original
                    && let Some(last) = lines.last_mut()
                {
                    last.replacement = self.op_glyph(&atoms[i], end, st);
                }
            }
            used = segment_width + prefix.as_ref().map_or(0.0, |b| b.w + lead);
            lines.push(WrappedRow { stop, at: start.at, align: start.align, prefix, replacement: None });
        }

        let mut operator_columns = Vec::new();
        let mut atoms = atoms.into_iter();
        let mut rows = Vec::with_capacity(lines.len());
        let mut max_width = 0.0f32;
        for (i, line) in lines.into_iter().enumerate() {
            let mut row = Bx::default();
            let prefixed = line.prefix.is_some();
            if let Some(sign) = line.prefix {
                row.advance(sign, 0.0);
            }
            let mut replacement = line.replacement;
            for (j, mut atom) in (line.at..line.stop).zip(atoms.by_ref()) {
                let gap = if j == line.at && !prefixed { 0.0 } else { gaps[j] };
                if j + 1 == line.stop
                    && let Some(mut sign) = replacement.take()
                {
                    let ratio = if atom.w > 0.0 { sign.w / atom.w } else { 1.0 };
                    sign.slots = atom.slots;
                    for caret in &mut sign.slots {
                        caret.x *= ratio;
                    }
                    atom = sign;
                }
                if i == 0 && operators[j] {
                    operator_columns.push(row.w + gap);
                }
                row.advance(atom, gap);
            }
            finalize(&mut row, &self.path, em);
            max_width = max_width.max(row.w);
            rows.push((row, line.align));
        }
        let right = if auto { max_width.max(avail) } else { max_width };
        let baseline = baselines(rows.iter().map(|(row, _)| row), 0.2 * em, 1.25 * em);
        let mut out = Bx { w: right, ..Bx::default() };
        for (i, ((row, align), y)) in rows.into_iter().zip(baseline).enumerate() {
            let left = if i == 0 {
                0.0
            } else if let Some(&x) = align.and_then(|slot| slot.checked_sub(1)).and_then(|slot| operator_columns.get(usize::from(slot))) {
                x
            } else if props.continuation.at_right {
                (right - row.w).max(0.0)
            } else {
                indent
            };
            out.w = out.w.max(left + row.w);
            out.put(row, left, y);
        }
        out
    }
}

fn repeated_sign(original: char, policy: BrkBinSub) -> (char, char) {
    if !matches!(original, '−' | '-') {
        return (original, original);
    }
    match policy {
        BrkBinSub::MinusMinus => ('−', '−'),
        BrkBinSub::MinusPlus => ('−', '+'),
        BrkBinSub::PlusMinus => ('+', '−'),
    }
}
