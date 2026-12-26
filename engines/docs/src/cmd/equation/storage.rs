use std::borrow::Cow;

use skaf_docs_model::{
    InlineObject, Pos, StoryRef,
    math::{Arg, MNode, Math, parse_linear, to_linear},
    math_edit::{self as me, MathPos},
};

use crate::{CmdError, ImeEditOutcome, Session};

pub(super) const MARKER: usize = skaf_docs_model::para::OBJ.len_utf8();

pub(super) struct Source<'a> {
    pub linear: &'a str,
    pub display: bool,
    pub math: &'a Math,
}

impl<'a> Source<'a> {
    pub fn lazy(&self) -> bool {
        self.math.nodes.is_empty() && !self.math.linear && !self.linear.is_empty()
    }

    pub fn nodes(&self) -> Cow<'a, Arg> {
        if self.lazy() { Cow::Owned(parse_linear(self.linear)) } else { Cow::Borrowed(&self.math.nodes) }
    }
}

pub(super) fn at<'a>(editor: &'a Session, position: &Pos) -> Option<Source<'a>> {
    if let InlineObject::Equation { linear, display, math } = editor.doc.para_at(position)?.object_at(position.off)? {
        Some(Source { linear, display: *display, math })
    } else {
        None
    }
}

pub(super) fn nearby(editor: &Session) -> Option<Pos> {
    if let Some(active) = &editor.math {
        return Some(active.at.clone());
    }
    let focus = &editor.sel.drag.end;
    let paragraph = editor.doc.para_at(focus)?;
    let is_formula = |offset| matches!(paragraph.object_at(offset), Some(InlineObject::Equation { .. }));
    if is_formula(focus.off) {
        return Some(focus.clone());
    }

    let previous = focus.off.checked_sub(MARKER)?;
    if is_formula(previous) {
        return Some(Pos { off: previous, ..focus.clone() });
    }
    let (start, end) = editor.sel.ordered();
    (start.path == end.path && end.off == start.off.saturating_add(MARKER) && is_formula(start.off)).then_some(start)
}

pub(super) fn locate(editor: &Session) -> Result<Pos, CmdError> {
    nearby(editor).ok_or_else(|| CmdError::Disabled("Place the caret inside an equation.".into()))
}

pub(super) fn require<'a>(editor: &'a Session, position: &Pos) -> Result<Source<'a>, CmdError> {
    at(editor, position).ok_or_else(|| CmdError::Failed("Choose a position that contains an equation.".into()))
}

#[derive(Clone, Copy, Default)]
pub(super) struct Effect {
    pub content: bool,
    pub state: bool,
}

impl Effect {
    pub const CONTENT: Self = Self { content: true, state: true };

    pub fn include(&mut self, change: Self) {
        self.content |= change.content;
        self.state |= change.state;
    }

    pub fn record(self, editor: &mut Session, transformed: bool) {
        editor.set_ime_edit_outcome(ImeEditOutcome {
            classified: true,
            content_changed: self.content,
            state_changed: self.state || self.content,
            transformed,
            selection_changed: false,
        });
    }
}

enum Arguments<'a> {
    Single { node: &'a MNode, next: usize, count: usize },
    Group(std::slice::Iter<'a, Arg>),
    Matrix(std::iter::Flatten<std::slice::Iter<'a, Vec<Arg>>>),
}

impl<'a> Arguments<'a> {
    fn of(node: &'a MNode) -> (usize, Self) {
        match node {
            MNode::Matrix { rows, .. } => (2, Self::Matrix(rows.iter().flatten())),
            MNode::Delim { elems, .. } | MNode::EqArr { rows: elems } => (2, Self::Group(elems.iter())),
            _ => (1, Self::Single { node, next: 0, count: me::child_count(node) }),
        }
    }

    fn next(&mut self) -> Option<&'a Arg> {
        match self {
            Self::Single { node, next, count } => {
                if *next < *count {
                    let slot = *next;
                    *next += 1;
                    me::child(node, slot)
                } else {
                    None
                }
            }
            Self::Group(args) => args.next(),
            Self::Matrix(args) => args.next(),
        }
    }
}

/// Keep one suspended argument per nesting level.
fn inspect(nodes: &[MNode], mut visit: impl FnMut(usize, &[MNode])) {
    let mut layers = Vec::new();
    let mut focus = nodes.iter();
    let mut depth = 1;
    visit(depth, nodes);
    loop {
        if let Some(node) = focus.next() {
            let (step, mut children) = Arguments::of(node);
            if let Some(first) = children.next() {
                layers.push((focus, children, depth, step));
                depth += step;
                visit(depth, first);
                focus = first.iter();
            }
        } else {
            let Some((resume, mut children, parent, step)) = layers.pop() else { break };
            if let Some(argument) = children.next() {
                layers.push((resume, children, parent, step));
                depth = parent + step;
                visit(depth, argument);
                focus = argument.iter();
            } else {
                focus = resume;
                depth = parent;
            }
        }
    }
}

pub(super) fn cost(nodes: &[MNode]) -> usize {
    let mut deepest = 1;
    inspect(nodes, |depth, _| deepest = deepest.max(depth));
    deepest
}

pub(super) fn validate_depth(previous: &[MNode], nodes: &[MNode], position: &Pos) -> Result<(), CmdError> {
    const AVAILABLE: usize = 127 - 8;
    const TABLE_CONTAINERS: usize = 6;
    let table_overhead = position.path.depth().saturating_mul(TABLE_CONTAINERS);
    let allowed = (skaf_docs_model::math::MAX_DEPTH / 2).min(AVAILABLE.saturating_sub(table_overhead) / 2);
    let next = cost(nodes);
    if next > allowed && next >= cost(previous) {
        return Err(CmdError::Params("The equation exceeds the nesting limit.".into()));
    }
    Ok(())
}

/// A deleting primitive can remove text, remove an empty structure or replace one structure
/// with its visible contents. The count decreases in each case. It stays fixed on navigation.
pub(super) fn deletable_size(nodes: &[MNode]) -> usize {
    let mut count = 0;
    inspect(nodes, |_, argument| {
        count += argument.len();
        for node in argument {
            if let MNode::Run(run) = node {
                count += run.text.len();
            }
        }
    });
    count
}

pub(super) fn plain(nodes: &[MNode]) -> String {
    nodes
        .iter()
        .filter_map(|node| match node {
            MNode::Run(run) => Some(run.text.as_str()),
            _ => None,
        })
        .collect()
}

pub(super) fn root_end(nodes: &[MNode]) -> MathPos {
    MathPos::new(Vec::new(), me::units(nodes))
}

pub(super) fn literal(nodes: &mut Arg) {
    for node in nodes {
        if let MNode::Run(run) = node {
            run.lit = true;
        }
    }
}

pub(super) struct Update {
    math: Math,
    display: bool,
    linear: String,
    effect: Effect,
}

impl Update {
    pub fn commit(self, editor: &mut Session, position: &Pos) -> Result<Effect, CmdError> {
        if self.effect.state {
            let paragraph = editor.doc.para_mut(position.story, &position.path)?;
            let Some(InlineObject::Equation { math, display, linear }) = paragraph.object_at_mut(position.off) else {
                return Err(CmdError::Failed("Choose a position that contains an equation.".into()));
            };
            *display = self.display;
            *linear = self.linear;
            *math = self.math;
            paragraph.touch();
        }
        Ok(self.effect)
    }
}

pub(super) fn plan<T>(
    source: Source<'_>,
    position: &Pos,
    style_only: bool,
    edit: impl FnOnce(&mut Math, &mut bool) -> Result<T, CmdError>,
) -> Result<(T, Update), CmdError> {
    let previous = source.nodes();
    let mut math = Math { nodes: previous.as_ref().clone(), omml: String::new(), jc: source.math.jc, linear: source.math.linear };
    let mut display = source.display;
    let output = edit(&mut math, &mut display)?;
    let update = prepare(source, position, &previous, style_only, math, display)?;
    Ok((output, update))
}

pub(super) fn prepare(
    source: Source<'_>,
    position: &Pos,
    previous: &[MNode],
    style_only: bool,
    math: Math,
    display: bool,
) -> Result<Update, CmdError> {
    let tree_changed = math.nodes != previous;
    let lazy = source.lazy();
    if tree_changed && (!style_only || lazy) {
        validate_depth(previous, &math.nodes, position)?;
    }
    let linear = if math.linear { plain(&math.nodes) } else { to_linear(&math.nodes) };
    let content = tree_changed || math.linear != source.math.linear;
    let state = content || lazy || display != source.display || math.jc != source.math.jc || linear != source.linear || !source.math.omml.is_empty();
    Ok(Update { math, display, linear, effect: Effect { content, state } })
}

pub(super) fn edit<T>(
    editor: &mut Session,
    position: &Pos,
    change: impl FnOnce(&mut Math, &mut bool) -> Result<T, CmdError>,
) -> Result<(T, Effect), CmdError> {
    let (output, plan) = plan(require(editor, position)?, position, false, change)?;
    Ok((output, plan.commit(editor, position)?))
}

pub(super) fn positions(editor: &Session, story: StoryRef, first: Option<&Pos>, last: Option<&Pos>) -> Vec<Pos> {
    let paths = match (first, last) {
        (Some(first), Some(last)) => editor.doc.paths_between(first, last),
        _ => editor.doc.para_paths(story),
    };
    let mut positions = Vec::new();
    for path in paths {
        let Some(paragraph) = editor.doc.para(story, &path) else { continue };
        let start = first.filter(|first| first.path == path).map_or(0, |first| first.off);
        let stop = last.filter(|last| last.path == path).map_or(paragraph.len(), |last| last.off);
        for (byte, object) in paragraph.objects_with_offsets() {
            if byte >= stop {
                break;
            }
            if byte >= start && matches!(object, InlineObject::Equation { .. }) {
                positions.push(Pos::new(story, path.clone(), byte));
            }
        }
    }
    positions
}
