//! Editing operations within equation arguments. Offsets count Unicode
//! scalars in text runs and count every structure as one unit.
use crate::math::{
    Arg, FracKind, LimLoc, MAX_DEPTH, MAX_MATRIX_COLS, MAX_MATRIX_ROWS, MNode, MRun, MScr, MSty, ScriptKind, has_number_mark, merge_runs, to_linear,
};
use std::collections::{HashMap, VecDeque};
use std::ops::ControlFlow;

type Step = (usize, usize);

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct MathPos {
    pub argument: ArgumentRoute,
    pub off: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ArgumentRoute {
    /// From the root, pairs of node indices and argument numbers.
    pub path: Vec<Step>,
}

impl std::ops::Deref for MathPos {
    type Target = ArgumentRoute;
    fn deref(&self) -> &Self::Target {
        &self.argument
    }
}
impl std::ops::DerefMut for MathPos {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.argument
    }
}

crate::native_record::native_adapter! {
    MathPos, SavedEquationPosition, "MathPos",
    wire { #[serde(default)] "path" => route: Vec<Step>, #[serde(default)] "off" => scalar: usize },
    from record => Self::new(record.route, record.scalar),
    project position { "path" => &position.argument.path, "off" => position.off }
}

impl MathPos {
    pub fn new(path: Vec<(usize, usize)>, off: usize) -> Self {
        Self { argument: ArgumentRoute { path }, off }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TypeStyle {
    alphabet: TypingAlphabet,
    weight: WeightChoice,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TypingAlphabet {
    #[default]
    Math,
    Text,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WeightChoice {
    #[default]
    Inherit,
    Regular,
    Bold,
}

impl TypeStyle {
    pub const fn new(normal_text: bool, bold: Option<bool>) -> Self {
        let alphabet = if normal_text { TypingAlphabet::Text } else { TypingAlphabet::Math };
        let weight = match bold {
            Some(true) => WeightChoice::Bold,
            Some(false) => WeightChoice::Regular,
            None => WeightChoice::Inherit,
        };
        Self { alphabet, weight }
    }

    pub fn normal_text(self) -> bool {
        self.alphabet == TypingAlphabet::Text
    }

    /// Linear editing keeps the weight choice and uses equation input conventions.
    pub const fn linear_input(self) -> Self {
        Self { alphabet: TypingAlphabet::Math, ..self }
    }

    fn accepts(self, run: &MRun) -> bool {
        !run.lit && run.nor == self.normal_text() && self.requested_bold().is_none_or(|bold| is_bold(run) == bold)
    }

    fn requested_bold(self) -> Option<bool> {
        match self.weight {
            WeightChoice::Inherit => None,
            WeightChoice::Regular => Some(false),
            WeightChoice::Bold => Some(true),
        }
    }

    fn begin_run(self, text: &str, context: impl FnOnce() -> bool) -> MRun {
        let mut run = MRun::new(text);
        if self.normal_text() {
            run.nor = true;
            run.sty = Some(MSty::Plain);
        }
        if self.weight == WeightChoice::Bold {
            switch_weight(&mut run, true, context());
        }
        run
    }
}

pub fn is_bold(run: &MRun) -> bool {
    run.sty.is_some_and(styled_bold)
}

fn styled_bold(style: MSty) -> bool {
    match style {
        MSty::Bold | MSty::BoldItalic => true,
        MSty::Plain | MSty::Italic => false,
    }
}

fn slant(run: &MRun, c: char, function_name: bool) -> Option<bool> {
    if !c.is_alphabetic() {
        return None;
    }
    Some(run.scr == MScr::Roman && !run.lit && !function_name && !('Α'..='Ω').contains(&c))
}

fn switch_weight(run: &mut MRun, on: bool, upright: bool) {
    use MSty::*;
    let original = &*run;
    let inferred = |context| original.text.chars().filter_map(move |letter| slant(original, letter, context));
    run.sty = match (on, run.sty) {
        (true, None) => {
            let upright_letter = run.nor || inferred(upright).next() == Some(false);
            Some(if upright_letter { Bold } else { BoldItalic })
        }
        (true, Some(Plain)) => Some(Bold),
        (true, Some(Italic)) => Some(BoldItalic),
        (false, Some(Bold)) => (run.nor || inferred(false).any(|value| value)).then_some(Plain),
        (false, Some(BoldItalic)) => (run.nor || inferred(upright).any(|value| !value)).then_some(Italic),
        (_, original) => original,
    };
}

pub fn set_bold(run: &mut MRun, on: bool) {
    switch_weight(run, on, false)
}

pub fn bolded(run: MRun, on: bool) -> Vec<MRun> {
    weighted(run, on, false)
}

fn with_text(sample: &MRun, text: String, preserve_break: bool) -> MRun {
    MRun {
        text,
        sty: sample.sty,
        scr: sample.scr,
        nor: sample.nor,
        lit: sample.lit,
        size: sample.size,
        color: sample.color,
        font: sample.font.clone(),
        brk: if preserve_break { sample.brk } else { None },
    }
}

fn weighted(mut run: MRun, on: bool, upright: bool) -> Vec<MRun> {
    if !on || run.sty.is_some() || run.nor {
        switch_weight(&mut run, on, upright);
        return vec![run];
    }
    let mut styled_letters = run.text.char_indices().filter_map(|(byte, c)| slant(&run, c, upright).map(|tilt| (byte, tilt)));
    let (_, mut tilt) = styled_letters.next().unwrap_or((0, true));
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut add = |start: usize, end: usize, tilt: bool| {
        let mut part = with_text(&run, run.text[start..end].into(), start == 0);
        part.sty = Some(if tilt { MSty::BoldItalic } else { MSty::Bold });
        pieces.push(part);
    };
    for (byte, next) in styled_letters {
        if next != tilt {
            add(start, byte, tilt);
            (start, tilt) = (byte, next);
        }
    }
    if start == 0 {
        switch_weight(&mut run, true, upright);
        vec![run]
    } else {
        add(start, run.text.len(), tilt);
        pieces
    }
}

fn context(node: &MNode, slot: usize, current: bool) -> bool {
    match node {
        MNode::Func { .. } if slot < 2 => slot == 0,
        MNode::Lim { .. } if slot == 1 => false,
        _ => current,
    }
}

fn context_at(root: &Arg, path: &[Step]) -> bool {
    let mut nodes = root;
    let mut upright = false;
    for &(at, slot) in path.iter().take(MAX_DEPTH) {
        let Some(node) = nodes.get(at) else { break };
        upright = context(node, slot, upright);
        let Some(next) = child(node, slot) else { break };
        nodes = next;
    }
    upright
}

pub fn set_bold_all(root: &mut Arg, on: bool) {
    fn change(nodes: &mut Arg, on: bool, upright: bool, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        if on {
            let mut replacement = Vec::with_capacity(nodes.len());
            for item in nodes.drain(..) {
                match item {
                    MNode::Run(run) => replacement.extend(weighted(run, true, upright).into_iter().map(MNode::Run)),
                    mut structure => {
                        let function = matches!(structure, MNode::Func { .. });
                        let limit = matches!(structure, MNode::Lim { .. });
                        let mut slot = 0;
                        structure.visit_mut(|arg| {
                            let inherited = if function {
                                slot == 0
                            } else if limit && slot == 1 {
                                false
                            } else {
                                upright
                            };
                            change(arg, true, inherited, depth + 1);
                            slot += 1;
                        });
                        replacement.push(structure);
                    }
                }
            }
            *nodes = replacement;
        } else {
            for node in nodes {
                match node {
                    MNode::Run(run) => switch_weight(run, false, upright),
                    structure => {
                        let function = matches!(structure, MNode::Func { .. });
                        let limit = matches!(structure, MNode::Lim { .. });
                        let mut slot = 0;
                        structure.visit_mut(|arg| {
                            let inherited = if function {
                                slot == 0
                            } else if limit && slot == 1 {
                                false
                            } else {
                                upright
                            };
                            change(arg, false, inherited, depth + 1);
                            slot += 1;
                        });
                    }
                }
            }
        }
    }
    change(root, on, false, 0);
    *root = merge_runs(std::mem::take(root));
}

pub fn units(nodes: &[MNode]) -> usize {
    let mut total = 0usize;
    for node in nodes {
        let Some(sum) = total.checked_add(width(node)) else { return usize::MAX };
        total = sum;
    }
    total
}

fn width(node: &MNode) -> usize {
    if let MNode::Run(run) = node { run.text.chars().count() } else { 1 }
}

pub fn child_count(node: &MNode) -> usize {
    match node {
        MNode::Matrix { rows, .. } => rows.iter().map(Vec::len).sum(),
        _ => node.args().count(),
    }
}

pub fn child(node: &MNode, i: usize) -> Option<&Arg> {
    node.args().nth(i)
}

pub fn child_mut(node: &mut MNode, i: usize) -> Option<&mut Arg> {
    fn take<T, const N: usize>(items: [T; N], i: usize) -> Option<T> {
        items.into_iter().nth(i)
    }
    match node {
        MNode::Run(_) => None,
        MNode::Frac { num, den, .. } => take([num, den], i),
        MNode::Script { base, sub, sup, .. } => take([base, sub, sup], i),
        MNode::Rad { deg, e, .. } => take([deg, e], i),
        MNode::Nary { sub, sup, e, .. } => take([sub, sup, e], i),
        MNode::Func { name, e } => take([name, e], i),
        MNode::Lim { e, lim, .. } => take([e, lim], i),
        MNode::Delim { elems, .. } | MNode::EqArr { rows: elems } => elems.get_mut(i),
        MNode::Matrix { rows, .. } => {
            let (_, r, c) = matrix_location(rows, i)?;
            rows.get_mut(r)?.get_mut(c)
        }
        MNode::Acc { e, .. }
        | MNode::Bar { e, .. }
        | MNode::BorderBox { e, .. }
        | MNode::Boxed { e }
        | MNode::GroupChr { e, .. }
        | MNode::Phant { e, .. } => (i == 0).then_some(e),
    }
}

fn adjusted_slots(node: &MNode) -> Option<&'static [usize]> {
    match node {
        MNode::Script { kind, .. } => Some(match kind {
            ScriptKind::Sup => &[0, 2],
            ScriptKind::Sub => &[0, 1],
            ScriptKind::Pre => &[1, 2, 0],
            ScriptKind::SubSup => &[0, 1, 2],
        }),
        MNode::Rad { deg_hide: true, .. } => Some(&[1]),
        MNode::Nary { sub_hide, sup_hide, .. } => Some(match (*sub_hide, *sup_hide) {
            (false, false) => &[0, 1, 2],
            (true, false) => &[1, 2],
            (false, true) => &[0, 2],
            (true, true) => &[2],
        }),
        _ => None,
    }
}

pub fn nav_children(node: &MNode) -> Vec<usize> {
    match adjusted_slots(node) {
        Some(order) => order.to_vec(),
        None => (0..child_count(node)).collect(),
    }
}

fn visible_children(node: &MNode) -> impl Iterator<Item = (usize, &Arg)> {
    let order = adjusted_slots(node);
    let special = order.into_iter().flatten().filter_map(move |&slot| child(node, slot).map(|arg| (slot, arg)));
    let plain = order.is_none().then(|| node.args().enumerate());
    special.chain(plain.into_iter().flatten())
}

pub fn arg_at<'a>(root: &'a Arg, path: &[(usize, usize)]) -> Option<&'a Arg> {
    path.iter().try_fold(root, |arg, &(index, slot)| child(arg.get(index)?, slot))
}

pub fn arg_at_mut<'a>(root: &'a mut Arg, path: &[(usize, usize)]) -> Option<&'a mut Arg> {
    path.iter().try_fold(root, |arg, &(index, slot)| child_mut(arg.get_mut(index)?, slot))
}

struct Clamped<'tree, 'point> {
    argument: &'tree Arg,
    route: &'point [Step],
    off: usize,
}

fn clamp_arg<'tree, 'point>(root: &'tree Arg, pos: &'point MathPos) -> Clamped<'tree, 'point> {
    let mut argument = root;
    let permitted = &pos.argument.path[..pos.argument.path.len().min(MAX_DEPTH)];
    for (depth, &(index, slot)) in permitted.iter().enumerate() {
        let Some(next) = argument.get(index).and_then(|node| child(node, slot)) else {
            return Clamped { argument, route: &permitted[..depth], off: node_start(argument, index) };
        };
        argument = next;
    }
    Clamped { argument, route: permitted, off: pos.off.min(units(argument)) }
}

pub fn clamp(root: &Arg, pos: &MathPos) -> MathPos {
    let Clamped { route, off, .. } = clamp_arg(root, pos);
    MathPos::new(route.to_vec(), off)
}

pub fn node_start(arg: &[MNode], index: usize) -> usize {
    units(&arg[..index.min(arg.len())])
}

#[derive(Clone, Copy)]
enum Position {
    Between(usize),
    InRun { index: usize, within: usize },
}

/// Attach scalar offsets to nodes so selection and caret logic agree about
/// where empty runs and non-text structures occur.
fn equation_cells(arg: &[MNode]) -> impl Iterator<Item = (&MNode, std::ops::Range<usize>)> {
    arg.iter().scan(0usize, |start, node| {
        let end = start.saturating_add(width(node));
        let span = *start..end;
        *start = end;
        Some((node, span))
    })
}

fn locate(arg: &[MNode], offset: usize) -> Position {
    for (index, (_, span)) in equation_cells(arg).enumerate() {
        if offset == span.start {
            return Position::Between(index);
        }
        if span.contains(&offset) {
            return Position::InRun { index, within: offset - span.start };
        }
    }
    Position::Between(arg.len())
}

fn scalar_byte(text: &str, offset: usize) -> usize {
    if text.is_ascii() || offset >= text.len() {
        offset.min(text.len())
    } else {
        text.char_indices().nth(offset).map_or(text.len(), |(byte, _)| byte)
    }
}

fn split_slot(arg: &mut Arg, offset: usize) -> usize {
    let (index, within) = match locate(arg, offset) {
        Position::Between(i) => return i,
        Position::InRun { index, within } => (index, within),
    };
    let Some(MNode::Run(run)) = arg.get_mut(index) else { return index };
    let tail = run.text.split_off(scalar_byte(&run.text, within));
    let right = with_text(run, tail, false);
    arg.insert(index + 1, MNode::Run(right));
    index + 1
}

fn choice(arg: &[MNode], offset: usize, style: TypeStyle) -> Option<(usize, usize)> {
    let accepts = |index| matches!(arg.get(index), Some(MNode::Run(run)) if style.accepts(run));
    match locate(arg, offset) {
        Position::InRun { index, within } => accepts(index).then_some((index, within)),
        Position::Between(index) => {
            if let Some(i) = index.checked_sub(1).filter(|&i| accepts(i)) {
                Some((i, usize::MAX))
            } else if accepts(index) {
                Some((index, 0))
            } else {
                None
            }
        }
    }
}

pub fn typing_bold(root: &Arg, pos: &MathPos, style: TypeStyle) -> bool {
    if let Some(bold) = style.requested_bold() {
        return bold;
    }
    let point = clamp(root, pos);
    arg_at(root, &point.argument.path)
        .is_some_and(|arg| choice(arg, point.off, style).is_some_and(|(index, _)| matches!(&arg[index],MNode::Run(run) if is_bold(run))))
}

pub fn insert_text(root: &mut Arg, pos: &MathPos, text: &str, style: TypeStyle) -> MathPos {
    let mut point = clamp(root, pos);
    if text.is_empty() {
        return point;
    }
    let uplift = style.weight == WeightChoice::Bold && context_at(root, &point.argument.path);
    if let Some(arg) = arg_at_mut(root, &point.argument.path) {
        if let Some((i, unit)) = choice(arg, point.off, style)
            && let Some(MNode::Run(run)) = arg.get_mut(i)
        {
            run.text.insert_str(scalar_byte(&run.text, unit), text);
        } else {
            let run = style.begin_run(text, || uplift);
            let insertion = split_slot(arg, point.off);
            arg.insert(insertion, MNode::Run(run));
        }
        point.off = point.off.saturating_add(text.chars().count());
    }
    point
}

fn first_empty(node: &MNode, index: usize, path: &mut Vec<Step>, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    for (slot, nodes) in visible_children(node) {
        path.push((index, slot));
        if nodes.is_empty() || nodes.iter().enumerate().any(|(i, node)| first_empty(node, i, path, depth + 1)) {
            return true;
        }
        path.pop();
    }
    false
}

pub fn insert_nodes(root: &mut Arg, pos: &MathPos, new_nodes: Arg) -> MathPos {
    let point = clamp(root, pos);
    let Some(argument) = arg_at_mut(root, &point.argument.path) else { return point };
    let at = split_slot(argument, point.off);
    let mut destination = point.argument.path.clone();
    let empty = new_nodes.iter().enumerate().any(|(n, node)| first_empty(node, at + n, &mut destination, 0));
    let inserted = units(&new_nodes);
    argument.splice(at..at, new_nodes);
    if empty {
        return MathPos::new(destination, 0);
    }
    let offset = node_start(argument, at).saturating_add(inserted);
    tidy(root);
    clamp(root, &MathPos::new(point.argument.path, offset))
}

fn tidy_argument(arg: &mut Arg) {
    crate::math::compact_argument(arg, true);
}

pub fn tidy(root: &mut Arg) {
    crate::math::compact_equation(root, MAX_DEPTH, true);
}

pub fn each_run_mut(root: &mut Arg, f: &mut dyn FnMut(&mut MRun)) {
    fn visit(nodes: &mut Arg, f: &mut dyn FnMut(&mut MRun), depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for node in nodes {
            if let MNode::Run(run) = node {
                f(run);
            } else {
                node.visit_mut(|argument| visit(argument, f, depth + 1));
            }
        }
    }
    visit(root, f, 0)
}

fn dissolve(mut node: MNode) -> Arg {
    let mut out = Vec::new();
    if let Some(order) = adjusted_slots(&node) {
        for &slot in order {
            if let Some(arg) = child_mut(&mut node, slot) {
                out.append(arg);
            }
        }
    } else {
        node.visit_mut(|arg| out.append(arg));
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Back,
    Forward,
}

impl Direction {
    fn previous(self) -> bool {
        self == Self::Back
    }

    fn edge(self, arg: &Arg) -> usize {
        if self.previous() { units(arg) } else { 0 }
    }

    fn unit(self, arg: &Arg, off: usize) -> Option<usize> {
        if self.previous() { off.checked_sub(1) } else { (off < units(arg)).then_some(off) }
    }

    fn step_offset(self, off: usize) -> usize {
        if self.previous() { off.saturating_sub(1) } else { off.saturating_add(1) }
    }
}

fn nav_end(node: &MNode, dir: Direction) -> Option<usize> {
    if let Some(order) = adjusted_slots(node) {
        (if dir.previous() { order.last() } else { order.first() }).copied()
    } else {
        let count = child_count(node);
        (count > 0).then(|| if dir.previous() { count - 1 } else { 0 })
    }
}

fn nav_neighbor(node: &MNode, slot: usize, dir: Direction) -> Option<usize> {
    if let Some(order) = adjusted_slots(node) {
        let index = order.iter().position(|&value| value == slot)?;
        if dir.previous() { order.get(index.checked_sub(1)?).copied() } else { order.get(index + 1).copied() }
    } else if dir.previous() {
        slot.checked_sub(1)
    } else {
        (slot + 1 < child_count(node)).then_some(slot + 1)
    }
}

fn into_child(mut path: Vec<Step>, node: &MNode, index: usize, slot: usize, dir: Direction) -> MathPos {
    let offset = child(node, slot).map_or(0, |a| dir.edge(a));
    path.push((index, slot));
    MathPos::new(path, offset)
}

fn affected(arg: &Arg, unit: usize) -> (usize, usize) {
    match locate(arg, unit) {
        Position::Between(n) => (n, 0),
        Position::InRun { index, within } => (index, within),
    }
}

fn traverse(root: &Arg, point: &MathPos, dir: Direction) -> Option<MathPos> {
    let point = clamp(root, point);
    let arg = arg_at(root, &point.argument.path)?;
    if let Some(unit) = dir.unit(arg, point.off) {
        let (index, _) = affected(arg, unit);
        let node = arg.get(index)?;
        return Some(match nav_end(node, dir) {
            Some(slot) => into_child(point.argument.path, node, index, slot, dir),
            None => MathPos::new(point.argument.path, dir.step_offset(point.off)),
        });
    }
    let (&(index, slot), path) = point.argument.path.split_last()?;
    let parent = arg_at(root, path)?;
    let node = parent.get(index)?;
    Some(match nav_neighbor(node, slot, dir) {
        Some(sibling) => into_child(path.to_vec(), node, index, sibling, dir),
        None => MathPos::new(path.to_vec(), node_start(parent, index) + usize::from(!dir.previous())),
    })
}

pub fn move_left(root: &Arg, point: &MathPos) -> Option<MathPos> {
    traverse(root, point, Direction::Back)
}

pub fn move_right(root: &Arg, point: &MathPos) -> Option<MathPos> {
    traverse(root, point, Direction::Forward)
}

fn erase(root: &mut Arg, point: &MathPos, dir: Direction) -> MathPos {
    let mut point = clamp(root, point);
    let Some(arg) = arg_at_mut(root, &point.argument.path) else { return point };
    if let Some(unit) = dir.unit(arg, point.off) {
        let (index, within) = affected(arg, unit);
        let Some(node) = arg.get_mut(index) else {
            if !dir.previous() {
                tidy(root);
            }
            return clamp(root, &point);
        };
        if let MNode::Run(run) = node {
            let from = scalar_byte(&run.text, within);
            let length = run.text[from..].chars().next().map_or(0, char::len_utf8);
            run.text.replace_range(from..from + length, "");
        } else if visible_children(node).any(|(_, arg)| !arg.is_empty()) {
            if let Some(slot) = nav_end(node, dir) {
                return into_child(point.argument.path, node, index, slot, dir);
            }
            return point;
        } else {
            arg.remove(index);
        }
        point.off = unit;
        tidy(root);
        return clamp(root, &point);
    }
    let Some((&(index, slot), parent_path)) = point.argument.path.split_last() else { return point };
    let Some(parent) = arg_at_mut(root, parent_path) else { return point };
    let Some(node) = parent.get(index) else { return point };
    let start = node_start(parent, index);
    let empty = visible_children(node).all(|(_, arg)| arg.is_empty());
    if empty || dir.previous() && nav_end(node, Direction::Forward) == Some(slot) {
        let contents = parent.remove(index);
        if !empty {
            parent.splice(index..index, dissolve(contents));
        }
        point.argument.path.pop();
        point.off = start;
        tidy(root);
        return clamp(root, &point);
    }
    match nav_neighbor(node, slot, dir) {
        Some(sibling) => into_child(parent_path.to_vec(), node, index, sibling, dir),
        None => {
            point.argument.path.pop();
            point.off = start + usize::from(!dir.previous());
            point
        }
    }
}

pub fn delete_back(root: &mut Arg, pos: &MathPos) -> MathPos {
    erase(root, pos, Direction::Back)
}

pub fn delete_forward(root: &mut Arg, pos: &MathPos) -> MathPos {
    erase(root, pos, Direction::Forward)
}

fn matrix_location(rows: &[Vec<Arg>], mut slot: usize) -> Option<(usize, usize, usize)> {
    let mut base = 0;
    for (row, items) in rows.iter().enumerate() {
        if slot < items.len() {
            return Some((base, row, slot));
        }
        slot -= items.len();
        base += items.len();
    }
    None
}

fn stacked_neighbor(node: &MNode, slot: usize, up: bool) -> Option<usize> {
    match node {
        MNode::Frac { .. } if slot == usize::from(up) => Some(usize::from(!up)),
        MNode::Script { kind, .. } if up && slot != 2 && *kind != ScriptKind::Sub => Some(2),
        MNode::Script { kind, .. } if !up && slot != 1 && *kind != ScriptKind::Sup => Some(1),
        MNode::Nary { sup_hide: false, .. } if up && slot == 0 => Some(1),
        MNode::Nary { sub_hide: false, .. } if !up && slot == 1 => Some(0),
        MNode::Lim { upper, .. } if up == *upper && slot == 0 => Some(1),
        MNode::Lim { upper, .. } if up != *upper && slot == 1 => Some(0),
        MNode::EqArr { rows } => {
            if up {
                slot.checked_sub(1)
            } else {
                (slot + 1 < rows.len()).then_some(slot + 1)
            }
        }
        MNode::Matrix { rows, .. } => {
            let (start, row, col) = matrix_location(rows, slot)?;
            let new_row = if up { row.checked_sub(1)? } else { row + 1 };
            let columns = rows.get(new_row)?.len();
            let target_col = col.min(columns.checked_sub(1)?);
            let target_start = if up { start - columns } else { start + rows[row].len() };
            Some(target_start + target_col)
        }
        _ => None,
    }
}

fn ancestors<'a>(root: &'a Arg, path: &[Step]) -> impl Iterator<Item = (usize, &'a MNode, usize)> {
    let mut arg = root;
    path.iter().enumerate().map_while(move |(level, &(index, slot))| {
        let node = arg.get(index)?;
        arg = child(node, slot)?;
        Some((level, node, slot))
    })
}

pub fn move_vertical(root: &Arg, pos: &MathPos, up: bool) -> Option<MathPos> {
    let point = clamp(root, pos);
    let (level, dest, arg) = ancestors(root, &point.argument.path)
        .filter_map(|(level, node, slot)| {
            let dest = stacked_neighbor(node, slot, up)?;
            Some((level, dest, child(node, dest)?))
        })
        .last()?;
    let edge = units(arg);
    let offset = if level + 1 == point.argument.path.len() { point.off.min(edge) } else { edge };
    let mut path = point.argument.path;
    path.truncate(level + 1);
    path[level].1 = dest;
    Some(MathPos::new(path, offset))
}

pub fn home_end(root: &Arg, pos: &MathPos, end: bool) -> MathPos {
    let mut point = clamp(root, pos);
    let destination = if end { arg_at(root, &point.argument.path).map_or(0, |arg| units(arg)) } else { 0 };
    if destination == point.off && !point.argument.path.is_empty() {
        point.argument.path.clear();
        point.off = if end { units(root) } else { 0 };
    } else {
        point.off = destination;
    }
    point
}

fn walk_arguments<B>(
    root: &Arg,
    path: &mut Vec<Step>,
    budget: &mut usize,
    visit: &mut impl FnMut(&[Step], &Arg) -> ControlFlow<B>,
) -> ControlFlow<B> {
    if path.len() > MAX_DEPTH || *budget == 0 {
        return ControlFlow::Continue(());
    }
    *budget -= 1;
    visit(path, root)?;
    for (index, node) in root.iter().enumerate() {
        for (slot, arg) in visible_children(node) {
            if *budget == 0 {
                return ControlFlow::Continue(());
            }
            path.push((index, slot));
            let step = walk_arguments(arg, path, budget, visit);
            path.pop();
            step?;
        }
    }
    ControlFlow::Continue(())
}

pub fn next_placeholder(root: &Arg, pos: &MathPos, back: bool) -> Option<MathPos> {
    let mut circular = None;
    let mut nearest = None::<Vec<Step>>;
    let mut passed = false;
    let result = walk_arguments(root, &mut Vec::new(), &mut 10_001, &mut |path, arg| {
        let cursor = path == pos.argument.path;
        if arg.is_empty() && !path.is_empty() {
            if back && (!passed && !cursor) {
                let current = nearest.get_or_insert_with(Vec::new);
                current.clear();
                current.extend_from_slice(path);
            }
            if passed && !back {
                return ControlFlow::Break(path.to_vec());
            }
            if back || circular.is_none() {
                let current = circular.get_or_insert_with(Vec::new);
                current.clear();
                current.extend_from_slice(path);
            }
        }
        if cursor {
            passed = true;
            if back && let Some(found) = nearest.take() {
                return ControlFlow::Break(found);
            }
        }
        ControlFlow::Continue(())
    });
    match result {
        ControlFlow::Break(path) => Some(MathPos::new(path, 0)),
        ControlFlow::Continue(()) => circular.map(|path| MathPos::new(path, 0)),
    }
}

fn preceding_run(arg: &Arg, offset: usize) -> Option<(usize, usize)> {
    match locate(arg, offset) {
        Position::InRun { index, within } => Some((index, within)),
        Position::Between(index) => Some((index.checked_sub(1)?, usize::MAX)),
    }
}

pub fn autocorrect(root: &mut Arg, pos: &MathPos) -> Option<MathPos> {
    let mut caret = clamp(root, pos);
    let argument = arg_at_mut(root, &caret.argument.path)?;
    let (index, unit) = preceding_run(argument, caret.off)?;
    let MNode::Run(run) = argument.get_mut(index)? else { return None };
    if run.nor || run.lit {
        return None;
    }
    let end = scalar_byte(&run.text, unit);
    let left = run.text.get(..end)?;
    let mut first = end;
    for byte in left.bytes().rev() {
        if !byte.is_ascii_alphanumeric() {
            break;
        }
        first -= 1;
    }
    if first == end || left.as_bytes().get(first.checked_sub(1)?) != Some(&b'\\') {
        return None;
    }
    let character = crate::math_symbols::symbol(&left[first..])?;
    run.text.replace_range(first - 1..end, character.encode_utf8(&mut [0; 4]));
    caret.off -= end - first;
    Some(caret)
}

pub fn nary_before(root: &Arg, pos: &MathPos) -> bool {
    let Clamped { argument, off, .. } = clamp_arg(root, pos);
    let Some((index, unit)) = preceding_run(argument, off) else { return false };
    let Some(MNode::Run(run)) = argument.get(index) else { return false };
    !run.nor && !run.lit && run.text[..scalar_byte(&run.text, unit)].chars().next_back().is_some_and(crate::math::is_nary_char)
}

pub fn nary_node_before(root: &Arg, pos: &MathPos) -> bool {
    let Clamped { argument, off, .. } = clamp_arg(root, pos);
    let Position::Between(index) = locate(argument, off) else { return false };
    matches!(argument[..index].last(), Some(MNode::Nary { .. }))
}

fn linear_structure(s: &str) -> bool {
    s.chars().any(|c| "/⁄∕¦^_√∛∜▒┬┴█■▭□¯▁⟡⏞⏟([{|‖⟨⌈⌊〖├\u{2061}".contains(c) || crate::math_linear::is_combining(c) || crate::math::is_nary_char(c))
        || crate::math_linear::FUNCTION_NAMES.iter().any(|f| s.contains(f))
}

fn eligible(node: &MNode) -> bool {
    match node {
        MNode::Run(r) => !(r.nor || r.lit || r.scr != MScr::Roman || r.color.is_some() || r.size.is_some() || r.font.is_some()),
        MNode::EqArr { .. } | MNode::Matrix { .. } => false,
        _ => true,
    }
}

fn visible_runs(nodes: &[MNode], depth: usize, f: &mut impl FnMut(&MRun)) {
    if depth > MAX_DEPTH {
        return;
    }
    for node in nodes {
        if let MNode::Run(run) = node {
            f(run);
        } else {
            for (_, argument) in visible_children(node) {
                visible_runs(argument, depth + 1, f);
            }
        }
    }
}

fn incomplete(nodes: &[MNode], depth: usize) -> bool {
    depth <= MAX_DEPTH
        && nodes.iter().any(|node| match node {
            MNode::Delim { beg: Some(_), end: None, .. } => true,
            MNode::Run(run) => run.text.contains('\\'),
            _ => node.args().any(|argument| incomplete(argument, depth + 1)),
        })
}

#[derive(Default)]
struct TypedLetters {
    groups: HashMap<char, Occurrences>,
    cursor: usize,
}

#[derive(Default)]
struct Occurrences {
    pending: VecDeque<(usize, bool)>,
    passed: VecDeque<bool>,
}

impl TypedLetters {
    fn from_region(region: &[MNode]) -> Self {
        let mut letters = Self::default();
        let mut at = 0;
        visible_runs(region, 0, &mut |r| {
            let bold = is_bold(r);
            for c in r.text.chars() {
                letters.groups.entry(c).or_default().pending.push_back((at, bold));
                at += 1;
            }
        });
        letters
    }

    fn matches(&mut self, c: char) -> Option<bool> {
        let group = self.groups.get_mut(&c)?;
        while let Some((index, value)) = group.pending.pop_front() {
            if index >= self.cursor {
                self.cursor = index + 1;
                return Some(value);
            }
            group.passed.push_back(value);
        }
        group.passed.pop_front()
    }

    fn style_run(&mut self, run: MRun, upright: bool, out: &mut Arg) -> Option<()> {
        let mut chars = run.text.char_indices();
        let Some((_, first)) = chars.next() else {
            out.push(MNode::Run(run));
            return Some(());
        };
        let mut style = self.matches(first)?;
        let mut start = 0;
        let emit = |out: &mut Arg, text: &str, bold| {
            let fragment = with_text(&run, text.to_owned(), true);
            if bold {
                out.extend(weighted(fragment, true, upright).into_iter().map(MNode::Run));
            } else {
                out.push(MNode::Run(fragment));
            }
        };
        for (byte, c) in chars {
            let next = self.matches(c)?;
            if next != style {
                emit(out, &run.text[start..byte], style);
                (start, style) = (byte, next);
            }
        }
        emit(out, &run.text[start..], style);
        Some(())
    }

    fn apply(&mut self, tree: &mut Arg, upright: bool, depth: usize) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut replacement = Vec::with_capacity(tree.len());
        for mut node in tree.drain(..) {
            if let MNode::Run(run) = node {
                self.style_run(run, upright, &mut replacement)?;
            } else {
                if let Some(slots) = adjusted_slots(&node) {
                    for &slot in slots {
                        let next = context(&node, slot, upright);
                        self.apply(child_mut(&mut node, slot)?, next, depth + 1)?;
                    }
                } else {
                    let function = matches!(node, MNode::Func { .. });
                    let limit = matches!(node, MNode::Lim { .. });
                    let mut slot = 0;
                    let mut valid = Some(());
                    node.visit_mut(|arg| {
                        if valid.is_some() {
                            let next = if function {
                                slot == 0
                            } else if limit && slot == 1 {
                                false
                            } else {
                                upright
                            };
                            valid = self.apply(arg, next, depth + 1);
                        }
                        slot += 1;
                    });
                    valid?;
                }
                replacement.push(node);
            }
        }
        *tree = replacement;
        Some(())
    }
}

fn rebuild(region: &[MNode], latex: bool, upright: bool) -> Option<Arg> {
    if region.is_empty() || region.iter().any(|n| matches!(n,MNode::Run(r) if r.brk.is_some())) {
        return None;
    }
    let typed = to_linear(region);
    if !latex && !linear_structure(&typed) {
        return None;
    }
    if latex {
        let braces = typed.bytes().fold(0isize, |count, b| {
            count
                + match b {
                    b'{' => 1,
                    b'}' => -1,
                    _ => 0,
                }
        });
        if braces != 0 {
            return None;
        }
    }
    let mut result = if latex { crate::math_latex::parse_latex(&typed) } else { crate::math_linear::parse(&typed) };
    if let [MNode::EqArr { rows }] = result.as_mut_slice()
        && rows.len() == 1
        && rows.first().is_some_and(|arg| has_number_mark(arg))
    {
        result = rows.pop()?;
    }
    if !latex && incomplete(&result, 0) {
        return None;
    }
    let mut styled = false;
    let mut regular = false;
    visible_runs(region, 0, &mut |run| {
        if !run.text.is_empty() {
            if is_bold(run) {
                styled = true;
            } else {
                regular = true;
            }
        }
    });
    if styled {
        if regular {
            TypedLetters::from_region(region).apply(&mut result, upright, 0)?;
        } else {
            set_bold_all(&mut result, true);
        }
    }
    let result = merge_runs(result);
    (merge_runs(region.to_vec()) != result).then_some(result)
}

pub fn build_up(root: &mut Arg, pos: &MathPos, latex: bool) -> Option<MathPos> {
    let point = clamp(root, pos);
    let upright = context_at(root, &point.argument.path);
    let arg = arg_at_mut(root, &point.argument.path)?;
    let end = split_slot(arg, point.off);
    let first = arg[..end].iter().rposition(|node| !eligible(node)).map_or(0, |i| i + 1);
    let result = rebuild(&arg[first..end], latex, upright);
    let out = result.map(|built| {
        let offset = node_start(arg, first).saturating_add(units(&built));
        arg.splice(first..end, built);
        MathPos::new(point.argument.path, offset)
    });
    tidy(root);
    out.map(|pos| clamp(root, &pos))
}

pub fn into_empty_operand(root: &Arg, pos: &MathPos) -> MathPos {
    let mut path = pos.argument.path.clone();
    let Some(mut arg) = arg_at(root, &path) else { return pos.clone() };
    let mut offset = pos.off;
    while path.len() < MAX_DEPTH {
        let Position::Between(end) = locate(arg, offset) else {
            break;
        };
        let Some(index) = end.checked_sub(1) else {
            break;
        };
        let Some(MNode::Nary { e, .. }) = arg.get(index) else {
            break;
        };
        path.push((index, 2));
        if e.is_empty() {
            return MathPos::new(path, 0);
        }
        arg = e;
        offset = units(arg);
    }
    pos.clone()
}

pub fn number_equation(root: &mut Arg) -> bool {
    if !has_number_mark(root) {
        return false;
    }
    let row = std::mem::take(root);
    root.push(MNode::EqArr { rows: vec![row] });
    true
}

const FRACTIONS: [(FracKind, &str, &str); 4] = [
    (FracKind::Bar, "frac.bar", "Change to Stacked Fraction"),
    (FracKind::Skewed, "frac.skewed", "Change to Skewed Fraction"),
    (FracKind::Linear, "frac.linear", "Change to Linear Fraction"),
    (FracKind::NoBar, "frac.noBar", "Remove Fraction Bar"),
];

const MATRIX_MENU: [(&str, &str); 6] = [
    ("matrix.rowAbove", "Insert Row Above"),
    ("matrix.rowBelow", "Insert Row Below"),
    ("matrix.colBefore", "Insert Column Before"),
    ("matrix.colAfter", "Insert Column After"),
    ("matrix.deleteRow", "Delete Row"),
    ("matrix.deleteCol", "Delete Column"),
];

const ROW_MENU: [(&str, &str); 3] =
    [("eqarr.rowAbove", "Insert Equation Before"), ("eqarr.rowBelow", "Insert Equation After"), ("eqarr.deleteRow", "Delete Equation")];

fn label(enabled: bool, yes: &'static str, no: &'static str) -> &'static str {
    if enabled { yes } else { no }
}

fn actions(node: &MNode, mut add: impl FnMut(&'static str, &'static str)) {
    let remove = match node {
        MNode::Frac { kind, .. } => {
            for (form, action, title) in FRACTIONS {
                if form != *kind {
                    add(action, title);
                }
            }
            "Remove Fraction"
        }
        MNode::Rad { deg_hide, .. } => {
            add("rad.toggleDegree", label(*deg_hide, "Show Degree", "Hide Degree"));
            "Remove Radical"
        }
        MNode::Nary { lim_loc, sub_hide, sup_hide, grow, chr, .. } => {
            let side = lim_loc.map_or_else(|| crate::math::is_integral(*chr), |loc| loc == LimLoc::SubSup);
            if side {
                add("nary.limitsUnder", "Change Limit Location to Under-Over");
            } else {
                add("nary.limitsSide", "Change Limit Location to Subscript-Superscript");
            }
            add("nary.toggleLower", label(*sub_hide, "Show Lower Limit", "Hide Lower Limit"));
            add("nary.toggleUpper", label(*sup_hide, "Show Upper Limit", "Hide Upper Limit"));
            add("nary.toggleGrow", label(*grow, "Don't Grow with Argument", "Grow with Argument"));
            "Remove Operator"
        }
        MNode::Delim { grow, elems, .. } => {
            add("delim.addSeparator", "Insert Argument After");
            if elems.len() > 1 {
                add("delim.deleteArgument", "Delete Argument");
            }
            add("delim.toggleGrow", label(*grow, "Don't Stretch Brackets", "Stretch Brackets"));
            "Remove Brackets"
        }
        MNode::Script { kind, .. } => {
            match kind {
                ScriptKind::SubSup => {
                    add("script.removeSub", "Remove Subscript");
                    add("script.removeSup", "Remove Superscript");
                }
                ScriptKind::Sub => add("script.addSup", "Add Superscript"),
                ScriptKind::Sup => add("script.addSub", "Add Subscript"),
                ScriptKind::Pre => {}
            }
            "Remove Scripts"
        }
        MNode::Matrix { .. } => {
            for (id, title) in MATRIX_MENU {
                add(id, title);
            }
            "Remove Matrix"
        }
        MNode::EqArr { .. } => {
            for (id, title) in ROW_MENU {
                add(id, title);
            }
            "Remove Structure"
        }
        MNode::GroupChr { top, .. } => {
            add("group.flip", label(*top, "Move Character Below", "Move Character Above"));
            "Remove Structure"
        }
        MNode::Bar { top, .. } => {
            add("bar.flip", label(*top, "Change to Underbar", "Change to Overbar"));
            "Remove Structure"
        }
        MNode::Acc { .. } => "Remove Accent",
        _ => "Remove Structure",
    };
    add("remove", remove);
}

pub fn structure_actions(root: &Arg, pos: &MathPos) -> Vec<(usize, &'static str, &'static str)> {
    let point = clamp(root, pos);
    let items = ancestors(root, &point.argument.path).collect::<Vec<_>>();
    let mut menu = Vec::new();
    for (level, node, _) in items.into_iter().rev() {
        actions(node, |id, title| menu.push((level, id, title)));
    }
    menu
}

// A structural edit may redirect the caret to a new argument.
enum Destination {
    Stay,
    Slot(usize),
}

fn toggle_slot(hidden: &mut bool, arg: &mut Arg, hidden_target: usize, show_target: usize) -> Destination {
    *hidden = !*hidden;
    if *hidden {
        arg.clear();
        Destination::Slot(hidden_target)
    } else {
        Destination::Slot(show_target)
    }
}

fn edit_structure(node: &mut MNode, slot: usize, action: &str) -> Option<Destination> {
    use Destination::{Slot, Stay};
    Some(match node {
        MNode::Frac { kind, .. } if action.starts_with("frac.") => {
            *kind = FRACTIONS.iter().find_map(|&(kind, id, _)| (id == action).then_some(kind)).unwrap_or_default();
            Stay
        }
        MNode::Rad { deg_hide, deg, .. } if action == "rad.toggleDegree" => toggle_slot(deg_hide, deg, 1, 0),
        MNode::Nary { lim_loc, sub_hide, sub, sup_hide, sup, grow, .. } => match action {
            "nary.limitsSide" | "nary.limitsUnder" => {
                *lim_loc = Some(if action == "nary.limitsSide" { LimLoc::SubSup } else { LimLoc::UndOvr });
                Stay
            }
            "nary.toggleLower" => toggle_slot(sub_hide, sub, 2, 0),
            "nary.toggleUpper" => toggle_slot(sup_hide, sup, 2, 1),
            "nary.toggleGrow" => {
                *grow = !*grow;
                Stay
            }
            _ => return None,
        },
        MNode::Delim { elems, sep, grow, .. } => match action {
            "delim.addSeparator" => {
                let next = (slot + 1).min(elems.len());
                elems.insert(next, Vec::new());
                sep.get_or_insert('|');
                Slot(next)
            }
            "delim.deleteArgument" if elems.len() > 1 => {
                let index = slot.min(elems.len() - 1);
                elems.remove(index);
                Slot(index.min(elems.len() - 1))
            }
            "delim.toggleGrow" => {
                *grow = !*grow;
                Stay
            }
            _ => return None,
        },
        MNode::Script { kind, sub, sup, .. } => match action {
            "script.removeSub" => {
                *kind = ScriptKind::Sup;
                sub.clear();
                Slot(2)
            }
            "script.removeSup" => {
                *kind = ScriptKind::Sub;
                sup.clear();
                Slot(1)
            }
            "script.addSup" | "script.addSub" => {
                *kind = ScriptKind::SubSup;
                Slot(if action == "script.addSub" { 1 } else { 2 })
            }
            _ => return None,
        },
        MNode::Matrix { rows, .. } if action.starts_with("matrix.") => Slot(matrix_change(rows, slot, action)),
        MNode::EqArr { rows } if action.starts_with("eqarr.") => rows_change(rows, slot, action),
        MNode::GroupChr { chr, top, .. } if action == "group.flip" => {
            *top = !*top;
            for (over, under) in [('⏞', '⏟'), ('⏜', '⏝'), ('⎴', '⎵')] {
                if *chr == over {
                    *chr = under;
                    break;
                }
                if *chr == under {
                    *chr = over;
                    break;
                }
            }
            Stay
        }
        MNode::Bar { top, .. } if action == "bar.flip" => {
            *top = !*top;
            Stay
        }
        _ => return None,
    })
}

fn matrix_change(rows: &mut Vec<Vec<Arg>>, slot: usize, action: &str) -> usize {
    let (_, row, column) = matrix_location(rows, slot).unwrap_or((0, 0, 0));
    let width = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
    let (mut r, mut c) = (row, column);
    match action {
        "matrix.rowAbove" | "matrix.rowBelow" if rows.len() < MAX_MATRIX_ROWS => {
            r = row + usize::from(action == "matrix.rowBelow");
            rows.insert(r.min(rows.len()), vec![Vec::new(); width]);
        }
        "matrix.colBefore" | "matrix.colAfter" if width < MAX_MATRIX_COLS => {
            c = column + usize::from(action == "matrix.colAfter");
            for cells in rows.iter_mut() {
                cells.insert(c.min(cells.len()), Vec::new());
            }
        }
        "matrix.deleteRow" if rows.len() > 1 => {
            rows.remove(row.min(rows.len() - 1));
            r = row.min(rows.len() - 1);
        }
        "matrix.deleteCol" if width > 1 => {
            for cells in rows.iter_mut() {
                if column < cells.len() {
                    cells.remove(column);
                }
            }
            c = column.min(width - 2);
        }
        _ => {}
    }
    rows.iter().take(r).map(Vec::len).sum::<usize>() + c
}

fn rows_change(rows: &mut Vec<Arg>, slot: usize, action: &str) -> Destination {
    match action {
        "eqarr.rowAbove" | "eqarr.rowBelow" if rows.len() < MAX_MATRIX_ROWS => {
            let insert = (slot + usize::from(action == "eqarr.rowBelow")).min(rows.len());
            rows.insert(insert, Vec::new());
            Destination::Slot(insert)
        }
        "eqarr.deleteRow" if rows.len() > 1 => {
            let deleted = slot.min(rows.len() - 1);
            rows.remove(deleted);
            Destination::Slot(deleted.min(rows.len() - 1))
        }
        _ => Destination::Stay,
    }
}

pub fn apply_structure(root: &mut Arg, pos: &MathPos, level: usize, action: &str) -> Option<MathPos> {
    let mut point = clamp(root, pos);
    let &(index, slot) = point.argument.path.get(level)?;
    let enclosing = arg_at_mut(root, &point.argument.path[..level])?;
    if action == "remove" {
        point.off = node_start(enclosing, index);
        let node = enclosing.remove(index);
        enclosing.splice(index..index, dissolve(node));
        point.argument.path.truncate(level);
    } else if let Destination::Slot(dest) = edit_structure(enclosing.get_mut(index)?, slot, action)? {
        point.argument.path.truncate(level + 1);
        point.argument.path[level].1 = dest;
        point.off = 0;
    }
    tidy(root);
    Some(clamp(root, &point))
}

pub fn set_limits(nodes: &mut Arg, loc: Option<LimLoc>) {
    nodes.iter_mut().for_each(|node| {
        if let MNode::Nary { lim_loc, .. } = node {
            *lim_loc = loc;
        }
    });
}

/// A range of editable units in a single equation argument.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct MathSpan {
    pub path: Vec<Step>,
    pub offsets: std::ops::Range<usize>,
}

impl MathSpan {
    pub fn new(path: Vec<Step>, offsets: std::ops::Range<usize>) -> Self {
        Self { path, offsets }
    }

    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }
}

impl serde::Serialize for MathSpan {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;

        let mut encoded = serializer.serialize_struct("MathSpan", 3)?;
        encoded.serialize_field("path", &self.path)?;
        encoded.serialize_field("start", &self.offsets.start)?;
        encoded.serialize_field("end", &self.offsets.end)?;
        encoded.end()
    }
}

impl<'de> serde::Deserialize<'de> for MathSpan {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename = "MathSpan")]
        struct FileSpan {
            path: Vec<Step>,
            start: usize,
            end: usize,
        }
        let FileSpan { path, start, end } = FileSpan::deserialize(decoder)?;
        Ok(Self::new(path, start..end))
    }
}

pub fn span(root: &Arg, anchor: &MathPos, focus: &MathPos) -> MathSpan {
    let first = clamp_arg(root, anchor);
    let second = clamp_arg(root, focus);
    let shared = first.route.iter().zip(second.route).take_while(|(left, right)| left == right).count();
    let prefix = &first.route[..shared];
    let common = if first.route.len() == shared {
        first.argument
    } else if second.route.len() == shared {
        second.argument
    } else {
        arg_at(root, prefix).unwrap_or(root)
    };
    let project = |point: Clamped<'_, '_>| -> std::ops::Range<usize> {
        match point.route.get(shared) {
            Some(&(index, _)) => {
                let start = node_start(common, index);
                start..start + 1
            }
            None => point.off..point.off,
        }
    };
    let a = project(first);
    let b = project(second);
    MathSpan::new(prefix.to_vec(), a.start.min(b.start)..a.end.max(b.end))
}

pub fn delete_span(root: &mut Arg, range: &MathSpan) -> MathPos {
    if let Some(arg) = arg_at_mut(root, &range.path) {
        let end = range.offsets.end.min(units(arg));
        if range.offsets.start < end {
            let retained = match locate(arg, range.offsets.start) {
                Position::Between(i) => match arg.get(i) {
                    Some(MNode::Run(run)) if width(&arg[i]) > end - range.offsets.start => run.brk,
                    _ => None,
                },
                _ => None,
            };
            let first = split_slot(arg, range.offsets.start);
            let last = split_slot(arg, end);
            if first < last {
                arg.drain(first..last);
                if let Some(marker) = retained
                    && let Some(MNode::Run(run)) = arg.get_mut(first)
                {
                    run.brk = Some(marker);
                }
            }
        }
        tidy_argument(arg);
    }
    clamp(root, &MathPos::new(range.path.clone(), range.offsets.start))
}

pub fn span_nodes(root: &Arg, range: &MathSpan) -> Arg {
    let mut result = Vec::new();
    if range.is_empty() {
        return result;
    }
    let Some(argument) = arg_at(root, &range.path) else { return result };
    for (node, std::ops::Range { start, end }) in equation_cells(argument).take_while(|(_, span)| span.start < range.offsets.end) {
        if end > range.offsets.start || (start == end && start == range.offsets.start) {
            let left = range.offsets.start.saturating_sub(start);
            let right = (range.offsets.end - start).min(end - start);
            if (left, right) == (0, end - start) {
                result.push(node.clone());
            } else if let MNode::Run(run) = node {
                let a = scalar_byte(&run.text, left);
                let b = scalar_byte(&run.text, right);
                result.push(MNode::Run(with_text(run, run.text[a..b].to_owned(), left == 0)));
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::parse_linear;

    #[test]
    fn selection_ranges_keep_recovery_fields_and_direction() {
        let json = r#"{"path":[[2,0]],"start":6,"end":3}"#;
        let span: MathSpan = serde_json::from_str(json).unwrap();
        assert!(span.is_empty());
        assert_eq!(span.path, vec![(2, 0)]);
        assert_eq!(serde_json::to_string(&span).unwrap(), json);
        assert!(serde_json::from_str::<MathSpan>(r#"{"path":[],"start":1}"#).is_err());
    }

    const PLAIN: TypeStyle = TypeStyle::new(false, None);
    const BOLD: TypeStyle = TypeStyle::new(false, Some(true));
    const REGULAR: TypeStyle = TypeStyle::new(false, Some(false));

    fn top(off: usize) -> MathPos {
        MathPos::new(Vec::new(), off)
    }
    fn slot(node: usize, child: usize, off: usize) -> MathPos {
        MathPos::new(vec![(node, child)], off)
    }
    fn typed(input: &[(&str, TypeStyle)]) -> (Arg, MathPos) {
        let mut text = Vec::new();
        let mut caret = top(0);
        for &(piece, mode) in input {
            caret = insert_text(&mut text, &caret, piece, mode);
        }
        (text, caret)
    }

    fn show(root: &Arg) -> String {
        to_linear(root)
    }
    fn text(s: &str) -> MNode {
        MNode::Run(MRun::new(s))
    }
    fn with_break(s: &str, value: u8) -> MNode {
        MNode::Run(MRun { brk: Some(value), ..MRun::new(s) })
    }
    fn selection(start: usize, end: usize) -> MathSpan {
        MathSpan::new(Vec::new(), start..end)
    }
    fn attributes(root: &Arg) -> Vec<(char, Option<MSty>)> {
        let mut out = Vec::new();
        visible_runs(root, 0, &mut |run| out.extend(run.text.chars().map(|c| (c, run.sty))));
        out
    }
    fn character_style(root: &Arg, wanted: char) -> Option<MSty> {
        attributes(root).into_iter().find_map(|(c, sty)| if c == wanted { Some(sty) } else { None }).flatten()
    }
    fn boldness(root: &Arg) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        visible_runs(root, 0, &mut |run| out.push((run.text.clone(), is_bold(run))));
        out
    }

    #[test]
    fn typing_and_structures() {
        let (mut equation, caret) = typed(&[("x=", PLAIN)]);
        let numerator = insert_nodes(&mut equation, &caret, parse_linear("⬚/⬚"));
        assert_eq!(numerator, slot(1, 0, 0));
        let after = insert_text(&mut equation, &numerator, "a", PLAIN);
        let denominator = move_right(&equation, &after).unwrap();
        assert_eq!(denominator, slot(1, 1, 0));
        let after = insert_text(&mut equation, &denominator, "b", PLAIN);
        let stop = move_right(&equation, &after).unwrap();
        assert_eq!(stop, top(3));
        assert!(move_right(&equation, &stop).is_none());
        assert_eq!(show(&equation), "x=a/b");
        assert_eq!(move_vertical(&equation, &after, true), Some(slot(1, 0, 1)));
    }

    #[test]
    fn equation_selection_projects_to_one_argument_and_preserves_surviving_breaks() {
        exercise_selection_deletion();
        exercise_selection_break_inheritance();
        let equation = parse_linear("x=(a+b)/c+1");
        let cases = [
            (top(0), top(2), "x=", selection(0, 2)),
            (slot(1, 0, 0), slot(1, 0, 2), "a+", MathSpan::new(vec![(1, 0)], 0..2)),
            (slot(1, 0, 1), slot(1, 1, 1), "(a+b)/c", selection(2, 3)),
            (top(1), slot(1, 0, 2), "=(a+b)/c", selection(1, 3)),
        ];
        for (left, right, value, expected) in cases {
            let selected = span(&equation, &left, &right);
            assert_eq!(selected, expected);
            assert_eq!(span(&equation, &right, &left), selected);
            assert_eq!(show(&span_nodes(&equation, &selected)), value);
        }
        let wrong = slot(99, 99, 5);
        assert!(span(&equation, &wrong, &top(999)).is_empty());
        assert!(span_nodes(&equation, &MathSpan { path: wrong.argument.path, ..selection(0, 5) }).is_empty());
    }

    fn exercise_selection_deletion() {
        for (target, render, pos) in [(selection(1, 4), "x1", top(1)), (MathSpan { path: vec![(1, 0)], ..selection(0, 2) }, "x=b/c+1", slot(1, 0, 0))]
        {
            let mut equation = parse_linear("x=(a+b)/c+1");
            assert_eq!(delete_span(&mut equation, &target), pos);
            assert_eq!(show(&equation), render);
        }
        let mut equation = vec![text("x"), text("="), MNode::Frac { kind: FracKind::Bar, num: vec![text("abc")], den: vec![text("d")] }];
        let edit = MathSpan { path: vec![(2, 0)], ..selection(1, 2) };
        assert_eq!(delete_span(&mut equation, &edit), slot(2, 0, 1));
        assert_eq!(show(&equation), "x=ac/d");
        let snapshot = equation.clone();
        delete_span(&mut equation, &MathSpan { path: vec![(99, 99)], ..selection(2, 99) });
        assert_eq!(equation, snapshot);
    }

    fn exercise_selection_break_inheritance() {
        let cases = [
            (vec![text("a"), parse_linear("x/y").remove(0), with_break("b", 0)], 1, 2, vec![text("a"), with_break("b", 0)]),
            (vec![with_break("abc", 0)], 1, 2, vec![with_break("ac", 0)]),
            (vec![with_break("abc", 2)], 0, 1, vec![with_break("bc", 2)]),
            (vec![with_break("abc", 2), with_break("de", 4)], 0, 3, vec![with_break("de", 4)]),
        ];
        for (mut source, left, right, target) in cases {
            assert_eq!(delete_span(&mut source, &selection(left, right)), top(left));
            assert_eq!(source, target);
        }
        assert_eq!(span_nodes(&vec![with_break("abc", 0)], &selection(1, 3)), vec![text("bc")]);
    }

    #[test]
    fn incremental_build_replaces_linear_text_and_preserves_existing_structures() {
        exercise_build_rejects_manual_breaks();
        exercise_build_keeps_a_structured_subscript();
        let (mut eq, end) = typed(&[("x^2+\\alpha", PLAIN)]);
        let corrected = autocorrect(&mut eq, &end).unwrap();
        assert_eq!(show(&eq), "x^2+α");
        let built = build_up(&mut eq, &corrected, false).unwrap();
        assert!(matches!(eq.first(), Some(MNode::Script { kind: ScriptKind::Sup, .. })));
        assert_eq!(built.off, units(&eq));
        for (source, latex, expected) in [("(a+b", false, false), (r"\frac{a}{b}", true, true)] {
            let (mut eq, caret) = typed(&[(source, PLAIN)]);
            assert_eq!(build_up(&mut eq, &caret, latex).is_some(), expected);
            if expected {
                assert!(matches!(eq.as_slice(), [MNode::Frac { .. }]));
            }
        }
    }

    fn exercise_build_rejects_manual_breaks() {
        let original = vec![with_break("a/b+c", 2)];
        let mut eq = original.clone();
        assert!(build_up(&mut eq, &top(3), false).is_none());
        assert_eq!(eq, original);
    }

    fn exercise_build_keeps_a_structured_subscript() {
        let mut eq = Vec::new();
        let base = insert_nodes(&mut eq, &top(0), parse_linear("⬚_⬚"));
        let end = insert_text(&mut eq, &base, "V", PLAIN);
        let sub = move_right(&eq, &end).unwrap();
        let tail = insert_text(&mut eq, &sub, "dd", PLAIN);
        let outside = move_right(&eq, &tail).unwrap();
        assert_eq!(outside, top(1));
        let existing = eq.clone();
        assert!(build_up(&mut eq, &outside, false).is_none());
        assert_eq!(eq, existing);
    }

    #[test]
    fn backspace_dissolves_and_removes() {
        let mut root = parse_linear("√x");
        assert_eq!(delete_back(&mut root, &slot(0, 1, 0)), top(0));
        assert_eq!(show(&root), "x");
        root = parse_linear("a+⬚/⬚");
        assert_eq!(delete_back(&mut root, &top(3)).off, 2);
        assert_eq!(show(&root), "a+");
    }

    #[test]
    fn placeholders_and_numbering() {
        let sum = parse_linear("∑_⬚^⬚▒⬚");
        let first = next_placeholder(&sum, &top(0), false).unwrap();
        assert_eq!(first, slot(0, 0, 0));
        let next = next_placeholder(&sum, &first, false).unwrap();
        assert_eq!(next, slot(0, 1, 0));
        assert_eq!(next_placeholder(&sum, &first, true), Some(slot(0, 2, 0)));
        let mut equation = parse_linear("E=mc^2");
        let last = top(units(&equation));
        let marked = insert_text(&mut equation, &last, "#(1)", PLAIN);
        build_up(&mut equation, &marked, false);
        assert!(number_equation(&mut equation));
        assert_eq!(show(&equation), "E=mc^2#(1)");
    }

    #[test]
    fn structure_actions_work() {
        let mut matrix = parse_linear("■(a&b@c&d)");
        let inside = slot(0, 3, 0);
        assert!(structure_actions(&matrix, &inside).iter().any(|entry| entry.1 == "matrix.rowBelow"));
        let new = apply_structure(&mut matrix, &inside, 0, "matrix.rowBelow").unwrap();
        let new = apply_structure(&mut matrix, &new, 0, "matrix.colAfter").unwrap();
        assert_eq!(show(&matrix), "■(a&b&@c&d&@&&)");
        assert!(apply_structure(&mut matrix, &new, 0, "matrix.deleteRow").is_some());
        let mut rad = parse_linear("√x");
        assert_eq!(apply_structure(&mut rad, &slot(0, 1, 1), 0, "rad.toggleDegree"), Some(slot(0, 0, 0)));
        let mut grouped = parse_linear("a+(b)");
        assert!(apply_structure(&mut grouped, &slot(1, 0, 0), 0, "remove").is_some());
        assert_eq!(show(&grouped), "a+b");
        let all = parse_linear("x=(-b±√(3&b^2-4ac))/2a+∑_(i=1)^n▒i+■(a&b@c&d)+█(x@y)+⏞(a)+¯(b)+x_1^2+(a│b)");
        let _: ControlFlow<()> = walk_arguments(&all, &mut Vec::new(), &mut 10_001, &mut |path, _| {
            let here = MathPos::new(path.to_vec(), 0);
            for (level, action, _) in structure_actions(&all, &here) {
                let mut copy = all.clone();
                apply_structure(&mut copy, &here, level, action);
                assert!(apply_structure(&mut copy, &here, level + 100, action).is_none());
            }
            ControlFlow::Continue(())
        });
    }

    #[test]
    fn hostile_positions_never_panic() {
        let mut eq = parse_linear("x=(-b±√(b^2-4ac))/2a+■(a&b@c&d)");
        for caret in [slot(99, 99, 5), slot(1, 9, 999), MathPos::new(vec![(0, 0); 300], 0), top(0)] {
            move_left(&eq, &caret);
            move_right(&eq, &caret);
            move_vertical(&eq, &caret, true);
            home_end(&eq, &caret, true);
            next_placeholder(&eq, &caret, false);
            insert_text(&mut eq.clone(), &caret, "é", TypeStyle::new(true, None));
            insert_nodes(&mut eq.clone(), &caret, parse_linear("⬚/⬚"));
            delete_back(&mut eq.clone(), &caret);
            delete_forward(&mut eq.clone(), &caret);
            build_up(&mut eq, &caret, false);
            autocorrect(&mut eq, &caret);
        }
        let mut caret = top(0);
        for mover in [move_right as fn(&Arg, &MathPos) -> Option<MathPos>, move_left] {
            for _ in 0..500 {
                let Some(next) = mover(&eq, &caret) else {
                    break;
                };
                caret = next;
            }
            assert!(mover(&eq, &caret).is_none());
        }
        assert_eq!(caret, top(0));
    }

    #[test]
    fn bold_off_keeps_an_explicit_italic() {
        for (content, sty) in [("Γ", Some(MSty::Italic)), ("x", None)] {
            let mut run = MRun { sty, ..MRun::new(content) };
            set_bold(&mut run, true);
            set_bold(&mut run, false);
            assert_eq!(run.sty, sty);
        }
    }

    #[test]
    fn bold_round_trip_keeps_each_letters_default_italic() {
        for source in ["x", "Γ", "xΓ"] {
            let mut eq = vec![text(source)];
            let original = attributes(&eq);
            set_bold_all(&mut eq, true);
            let expected = source.chars().map(|c| (c, Some(if c == 'x' { MSty::BoldItalic } else { MSty::Bold }))).collect::<Vec<_>>();
            assert_eq!(attributes(&eq), expected);
            set_bold_all(&mut eq, false);
            assert_eq!(attributes(&eq), original);
        }
    }

    #[test]
    fn bold_keeps_letters_upright_in_a_function_name() {
        let mut equation = parse_linear("sin^x a");
        assert!(matches!(equation.as_slice(), [MNode::Func { .. }]));
        let ordinary = attributes(&equation);
        set_bold_all(&mut equation, true);
        assert_eq!(character_style(&equation, 'x'), Some(MSty::Bold));
        assert_eq!(character_style(&equation, 'a'), Some(MSty::BoldItalic));
        set_bold_all(&mut equation, false);
        for ((c, current), (_, before)) in attributes(&equation).into_iter().zip(ordinary) {
            if c == 'x' {
                assert!(matches!(current, None | Some(MSty::Plain)));
            } else {
                assert_eq!(current, before);
            }
        }
    }

    #[test]
    fn bold_typing_keeps_letters_upright_in_a_function_name() {
        let mut equation = parse_linear("sin^x a");
        let at = MathPos::new(vec![(0, 0), (0, 2)], 0);
        arg_at_mut(&mut equation, &at.argument.path).unwrap().clear();
        insert_text(&mut equation, &at, "x", BOLD);
        assert_eq!(character_style(&equation, 'x'), Some(MSty::Bold));
        assert_eq!(character_style(&typed(&[("x", BOLD)]).0, 'x'), Some(MSty::BoldItalic));
    }

    #[test]
    fn build_up_keeps_bold_letters_upright_in_a_function_name() {
        let (mut eq, caret) = typed(&[("sin^", PLAIN), ("x", BOLD), ("\u{2061}a", REGULAR)]);
        assert!(build_up(&mut eq, &caret, false).is_some());
        assert!(matches!(eq.as_slice(), [MNode::Func { .. }]));
        assert_eq!(character_style(&eq, 'x'), Some(MSty::Bold));
        assert_eq!(character_style(&eq, 'a'), None);
    }

    #[test]
    fn bold_off_keeps_an_italic_function_name_slanted() {
        let mut equation = parse_linear("sin a");
        let name = arg_at_mut(&mut equation, &[(0, 0)]).unwrap();
        each_run_mut(name, &mut |run| run.sty = Some(MSty::Italic));
        set_bold_all(&mut equation, true);
        set_bold_all(&mut equation, false);
        let name = arg_at(&equation, &[(0, 0)]).unwrap();
        assert!(!name.is_empty());
        assert!(attributes(name).iter().all(|(_, sty)| *sty == Some(MSty::Italic)));
    }

    #[test]
    fn build_up_keeps_bold_and_plain_operands_together() {
        let (mut equation, raw) = typed(&[("a", PLAIN), ("/b", BOLD)]);
        let end = build_up(&mut equation, &raw, false).unwrap();
        assert!(matches!(equation.as_slice(), [MNode::Frac { .. }]));
        assert_eq!(boldness(&equation), [("a".into(), false), ("b".into(), true)]);
        let next = insert_text(&mut equation, &end, "+c/d", PLAIN);
        assert!(build_up(&mut equation, &next, false).is_some());
        assert_eq!(equation.iter().filter(|node| matches!(node, MNode::Frac { .. })).count(), 2);
        let runs = boldness(&equation);
        assert!(runs.contains(&("b".into(), true)));
        assert!(runs.iter().any(|(s, b)| s.contains('d') && !b));
    }

    #[test]
    fn build_up_with_bold_reads_a_superscript_typed_before_its_subscript() {
        let (mut eq, raw) = typed(&[("x", BOLD), ("^2_i", REGULAR)]);
        assert!(build_up(&mut eq, &raw, false).is_some());
        assert!(matches!(eq.as_slice(), [MNode::Script { kind: ScriptKind::SubSup, .. }]));
        let marked = boldness(&eq).into_iter().filter_map(|(s, b)| b.then_some(s)).collect::<Vec<_>>();
        assert_eq!(marked, ["x"]);
    }

    #[test]
    fn typing_bold_follows_the_run_typing_joins() {
        let (mut eq, end) = typed(&[("x", BOLD)]);
        assert!(typing_bold(&eq, &top(0), PLAIN));
        let next = insert_text(&mut eq, &top(0), "y", PLAIN);
        assert_eq!(boldness(&eq), [("yx".into(), true)]);
        assert!(typing_bold(&eq, &next, PLAIN));
        assert!(typing_bold(&eq, &end, PLAIN));
        assert!(!typing_bold(&eq, &top(0), REGULAR));
    }
}
