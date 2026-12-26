//! Outline view, heading edits and subtree movement.

use std::{
    collections::{BTreeSet, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};

use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skaf_docs_layout::{
    ViewMode,
    outline::{self, BODY, OutlineView},
};
use skaf_docs_model::{Document, Pos, StoryRef};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutlineState<Headings = Vec<(usize, u64)>> {
    /// Body index and text fingerprint for collapsed headings.
    pub collapsed: Headings,
    #[serde(flatten)]
    pub display: OutlineDisplay,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutlineDisplay {
    pub show_level: u8,
    pub first_line_only: bool,
    pub hide_formatting: bool,
}

impl<Headings> std::ops::Deref for OutlineState<Headings> {
    type Target = OutlineDisplay;

    fn deref(&self) -> &Self::Target {
        &self.display
    }
}

impl<Headings> std::ops::DerefMut for OutlineState<Headings> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.display
    }
}

impl OutlineState {
    fn borrowed(&self) -> OutlineState<&[(usize, u64)]> {
        OutlineState { collapsed: &self.collapsed, display: self.display }
    }
}
impl<Headings: AsRef<[(usize, u64)]>> OutlineState<Headings> {
    pub fn view(&self) -> OutlineView {
        let OutlineDisplay { show_level, first_line_only, hide_formatting } = self.display;
        OutlineView::with_headings(self.collapsed.as_ref().iter().map(|&(index, _)| index).collect(), show_level, first_line_only, hide_formatting)
    }
}

const TOOLS: &str = "Outlining › Outline Tools";
const LEVEL: &str = r#"{"level": 1-9 | "body"}"#;
const BLOCK: &str = r#"{"block"?: body paragraph index (defaults to the selection)}"#;
const TOGGLE: &str = r#"{"value"?: bool}"#;

const OUTLINE_REQUIRED: &str = "only in Outline view";

fn only_outline(session: &Session) -> Option<&'static str> {
    match session.view.mode {
        ViewMode::Outline => None,
        _ => Some(OUTLINE_REQUIRED),
    }
}

fn joined(session: &mut Session, action: &str) -> CmdResult {
    session.join_next_undo();
    session.run(action, &json!({}))
}

pub fn specs() -> Vec<CommandSpec> {
    macro_rules! change {
        ($id:expr, $caption:expr, $command:expr) => {
            CommandSpec::new(concat!("outline.", $id), $caption, TOOLS, $command)
        };
    }
    macro_rules! pure {
        ($id:expr, $caption:expr, $command:expr) => {
            change!($id, $caption, $command).when(only_outline).pure()
        };
    }
    macro_rules! depth {
        ($n:literal) => {
            pure!(concat!("showLevel", $n), concat!("Show Level ", $n), |s, _| show_depth(s, $n)).key(concat!("Alt+Shift+", $n))
        };
    }
    let show = |session: &mut Session, args: &Value| depth_param(args, "all").and_then(|level| show_depth(session, level.unwrap_or(0)));
    let set = |session: &mut Session, args: &Value| depth_param(args, "body").and_then(|level| change_levels(session, level));
    let mut commands = vec![
        change!("promoteToHeading1", "Make top-level heading", |s, _| change_levels(s, Some(1))),
        change!("promote", "Raise heading level", |s, _| joined(s, "para.promote")),
        change!("demote", "Lower heading level", |s, _| joined(s, "para.demote")),
        change!("demoteToBody", "Make body paragraph", |s, _| change_levels(s, None)),
        change!("level", "Set heading level", set).params(LEVEL),
        change!("moveUp", "Move section up", |s, _| joined(s, "para.moveUp")),
        change!("moveDown", "Move section down", |s, _| joined(s, "para.moveDown")),
        pure!("expand", "Unfold heading", |s, args| fold(s, args, Fold::Expand)).key("Alt+Shift+=").params(BLOCK),
        pure!("collapse", "Fold heading", |s, args| fold(s, args, Fold::Collapse)).key("Alt+Shift+-").params(BLOCK),
        pure!("toggle", "Toggle Heading Expansion", |s, args| fold(s, args, Fold::Toggle)).params(BLOCK),
        pure!("selectSubtree", "Select the Heading and Its Content", select_branch).params(BLOCK),
        pure!("showLevel", "Limit displayed levels", show).params(r#"{"level": 1-9 | "all"}"#),
    ];
    commands.extend([depth!(1), depth!(2), depth!(3), depth!(4), depth!(5), depth!(6), depth!(7), depth!(8), depth!(9)]);
    commands.extend([
        pure!("showAll", "Show All Levels", |s, _| show_depth(s, 0)).key("Alt+Shift+A"),
        pure!("firstLineOnly", "Show opening lines only", first_line).key(super::non_mac("Alt+Shift+L")).params(TOGGLE),
        pure!("showFormatting", "Display outline formatting", formatting).params(TOGGLE),
        CommandSpec::new("outline.close", "Return to page view", "Outlining › Close", |s, _| s.run("view.printLayout", &json!({})))
            .when(only_outline)
            .pure(),
        CommandSpec::new("outline.state", "Outline State", "Outlining", |s, _| describe(s)).pure(),
    ]);
    commands
}

fn depth_param(args: &Value, special: &str) -> Result<Option<u8>, CmdError> {
    let field = args.get("level");
    if field.and_then(Value::as_str).is_some_and(|text| text.eq_ignore_ascii_case(special)) {
        return Ok(None);
    }
    if let Some(level @ 1..=9) = field.and_then(Value::as_u64) {
        return Ok(Some(level as u8));
    }
    let requirement = if field.is_some() { "must be" } else { "is required and must be" };
    Err(CmdError::Params(format!("`level` {requirement} 1–9 or {special:?}")))
}

fn show_depth(session: &mut Session, level: u8) -> CmdResult {
    session.view.outline.show_level = level;
    session.view.outline.collapsed.clear();
    Ok(json!({"showLevel": level}))
}

fn first_line(session: &mut Session, args: &Value) -> CmdResult {
    let state = &mut session.view.outline.first_line_only;
    *state = p::bool(args, "value").unwrap_or(!*state);
    Ok(json!({"value": *state}))
}

fn formatting(session: &mut Session, args: &Value) -> CmdResult {
    let hidden = &mut session.view.outline.hide_formatting;
    let visible = p::bool(args, "value").unwrap_or(*hidden);
    *hidden = !visible;
    Ok(json!({"value": visible}))
}

fn describe(session: &Session) -> CmdResult {
    let view = session.view.outline.borrowed().view();
    let depths = outline::levels(&session.doc);
    let displayed: Vec<_> = outline::hidden(&depths, &view).into_iter().enumerate().filter_map(|(i, hidden)| (!hidden).then_some(i)).collect();
    Ok(json!({
        "levels": depths, "shown": displayed, "collapsed": view.collapsed,
        "showLevel": view.depth, "firstLineOnly": view.first_line_only(), "showFormatting": !view.plain(),
    }))
}

fn block_selection(session: &Session) -> Option<Range<usize>> {
    let (start, stop) = session.sel.ordered_refs();
    if start.story != StoryRef::Body || stop.story != StoryRef::Body {
        return None;
    }
    let lo = start.path.0.first().copied()? as usize;
    let hi = stop.path.0.first().copied()? as usize;
    let include_stop = lo == hi || (stop.off, stop.path.0.len()) != (0, 1);
    Some(lo..hi.saturating_add(usize::from(include_stop)))
}

fn block_argument(args: &Value) -> Option<usize> {
    args.get("block").and_then(Value::as_u64).map(|value| usize::try_from(value).unwrap_or(usize::MAX))
}

/// Index the exclusive end and immediate heading parent of every block.
struct Branches {
    depth: Vec<u8>,
    end: Vec<usize>,
    parent: Vec<Option<usize>>,
}

impl Branches {
    fn new(doc: &Document) -> Self {
        let depth = outline::levels(doc);
        let mut end = vec![depth.len(); depth.len()];
        let mut parent = Vec::with_capacity(depth.len());
        let mut stack = Vec::<usize>::with_capacity(9);
        for (index, &level) in depth.iter().enumerate() {
            while let Some(ancestor) = stack.last().copied().filter(|&ancestor| depth[ancestor] >= level) {
                end[ancestor] = index;
                stack.pop();
            }
            parent.push(stack.last().copied());
            if level < BODY {
                stack.push(index);
            } else {
                end[index] = index + 1;
            }
        }
        Self { depth, end, parent }
    }

    fn heading(&self, index: usize) -> bool {
        self.depth.get(index).is_some_and(|&depth| depth < BODY)
    }

    fn descendants(&self, heading: usize) -> Range<usize> {
        heading + 1..self.end[heading]
    }

    fn has_children(&self, heading: usize) -> bool {
        !self.descendants(heading).is_empty()
    }

    fn targets(&self, session: &Session, args: &Value) -> Vec<usize> {
        if let Some(picked) = block_argument(args) {
            return self.heading(picked).then_some(picked).into_iter().collect();
        }
        let Some(range) = block_selection(session) else { return Vec::new() };
        let mut heads: Vec<_> = (range.start..range.end.min(self.depth.len())).filter(|&index| self.heading(index)).collect();
        if heads.is_empty()
            && let Some(parent) = (0..=range.start.min(self.depth.len().saturating_sub(1))).rfind(|&index| self.heading(index))
        {
            heads.push(parent);
        }
        heads
    }

    fn hidden_by_parent(&self, at: usize, collapsed: &[bool]) -> bool {
        let mut parent = self.parent[at];
        while let Some(index) = parent {
            if collapsed[index] {
                return true;
            }
            parent = self.parent[index];
        }
        false
    }

    fn visible_descendants<'a>(&'a self, head: usize, collapsed: &'a [bool]) -> impl Iterator<Item = usize> + 'a {
        let mut cursor = self.descendants(head);
        if self.hidden_by_parent(head, collapsed) {
            cursor.start = cursor.end;
        }
        std::iter::from_fn(move || {
            let child = cursor.next()?;
            if collapsed[child] {
                cursor.start = self.end[child];
            }
            Some(child)
        })
    }
}

fn fingerprint(doc: &Document, index: usize) -> Option<u64> {
    let text = &doc.body.get(index)?.as_para()?.text;
    let mut digest = DefaultHasher::new();
    text.hash(&mut digest);
    Some(digest.finish())
}

enum Fold {
    Expand,
    Collapse,
    Toggle,
}

fn fold(session: &mut Session, args: &Value, action: Fold) -> CmdResult {
    let tree = Branches::new(&session.doc);
    let targets = tree.targets(session, args);
    let old = &session.view.outline;
    let open_all = matches!(action, Fold::Toggle) && targets.first().is_some_and(|head| old.collapsed.iter().any(|(index, _)| index == head));
    let mut collapsed = vec![false; tree.depth.len()];
    for &(index, _) in &old.collapsed {
        if let Some(flag) = collapsed.get_mut(index) {
            *flag = tree.heading(index);
        }
    }
    if (1..=9).contains(&old.show_level) {
        let hidden = outline::hidden(&tree.depth, &old.view());
        let mut next_visible = tree.depth.len();
        for (index, &hidden) in hidden.iter().enumerate().rev() {
            if hidden {
                continue;
            }
            if tree.heading(index) && tree.has_children(index) && next_visible >= tree.end[index] {
                collapsed[index] = true;
            }
            next_visible = index;
        }
        session.view.outline.show_level = 0;
    }

    let mut group = Vec::new();
    for head in targets {
        if matches!(action, Fold::Toggle) {
            if open_all {
                collapsed[head..tree.end[head]].fill(false);
            } else if tree.has_children(head) {
                collapsed[head] = true;
            }
            continue;
        }
        let opening = matches!(action, Fold::Expand);
        if opening && std::mem::take(&mut collapsed[head]) {
            continue;
        }
        if !tree.has_children(head) || collapsed[head] {
            continue;
        }
        group.clear();
        let mut chosen = None;
        for child in tree.visible_descendants(head, &collapsed) {
            let eligible = if opening { collapsed[child] } else { tree.has_children(child) && !collapsed[child] };
            if !eligible {
                continue;
            }
            let level = tree.depth[child];
            if chosen.is_none_or(|depth| if opening { level < depth } else { level > depth }) {
                group.clear();
                chosen = Some(level);
            }
            if chosen == Some(level) {
                group.push(child);
            }
        }
        if group.is_empty() && !opening {
            collapsed[head] = true;
        } else {
            for &index in &group {
                collapsed[index] = !opening;
            }
        }
    }
    session.view.outline.collapsed = collapsed
        .into_iter()
        .enumerate()
        .filter(|(_, flag)| *flag)
        .filter_map(|(index, _)| fingerprint(&session.doc, index).map(|hash| (index, hash)))
        .collect();
    super::sel_result(session)
}

fn paragraph_end(doc: &Document, index: usize) -> Pos {
    if let Some(para) = doc.body.get(index).and_then(|block| block.as_para()) {
        Pos::body(index, para.text.len())
    } else {
        doc.clamp(&Pos::body(index.saturating_add(1), 0))
    }
}

fn select_branch(session: &mut Session, args: &Value) -> CmdResult {
    let head = block_argument(args)
        .or_else(|| block_selection(session).map(|selected| selected.start))
        .ok_or_else(|| CmdError::Failed("Move the caret to the document body.".into()))?;
    let depths = outline::levels(&session.doc);
    if head >= depths.len() {
        return Err(CmdError::Params("Choose a `block` within the document.".into()));
    }
    session.sel = Selection::new(session.doc.clamp(&Pos::body(head, 0)), paragraph_end(&session.doc, outline::subtree_end(&depths, head) - 1));
    session.goal_x = None;
    super::sel_result(session)
}

fn change_levels(session: &mut Session, level: Option<u8>) -> CmdResult {
    let (first, last) = session.sel.ordered();
    let story = first.story;
    let targets = session.doc.paths_between(&first, &last);
    if targets.is_empty() {
        return Err(CmdError::Failed("Select the paragraphs whose level you want to change.".into()));
    }
    for target in targets {
        super::para::set_heading(session, story, &target, level)?;
    }
    super::sel_result(session)
}

pub(crate) fn hidden_subheadings(session: &Session) -> Vec<(usize, u8)> {
    let state = &session.view.outline;
    if session.view.mode != ViewMode::Outline || state.collapsed.is_empty() {
        return Vec::new();
    }
    let Some(selected) = block_selection(session) else { return Vec::new() };
    let tree = Branches::new(&session.doc);
    let skipped = outline::hidden(&tree.depth, &state.view());
    let mut seen = vec![false; tree.depth.len()];
    let mut descendants = Vec::new();
    for &(index, _) in &state.collapsed {
        if !selected.contains(&index) || index >= tree.depth.len() {
            continue;
        }
        for child in tree.descendants(index) {
            if skipped[child] && tree.heading(child) && !std::mem::replace(&mut seen[child], true) {
                descendants.push((child, tree.depth[child]));
            }
        }
    }
    descendants
}

pub(crate) fn move_shown(session: &mut Session, up: bool) -> Option<CmdResult> {
    let (start, end) = session.sel.ordered();
    if session.view.mode != ViewMode::Outline || start.path.0.len() != 1 || end.path.0.len() != 1 {
        return None;
    }
    let selected = block_selection(session)?;
    let depths = outline::levels(&session.doc);
    let skipped = outline::hidden(&depths, &session.view.outline.view());
    Some(move_blocks(session, selected, &skipped, up))
}

fn move_blocks(session: &mut Session, mut selected: Range<usize>, hidden: &[bool], up: bool) -> CmdResult {
    let count = hidden.len();
    if selected.is_empty() || selected.end > count {
        return Err(CmdError::Failed("bad range".into()));
    }
    while hidden.get(selected.end).copied() == Some(true) {
        selected.end += 1;
    }
    let (exchange, new_start) = if up {
        let previous = hidden[..selected.start]
            .iter()
            .rposition(|&skipped| !skipped)
            .ok_or_else(|| CmdError::Failed("The item is already at the top.".into()))?;
        (previous..selected.end, previous)
    } else {
        let remaining = hidden
            .get(selected.end..)
            .filter(|tail| !tail.is_empty())
            .ok_or_else(|| CmdError::Failed("The item is already at the bottom.".into()))?;
        let next_count = 1 + remaining.iter().skip(1).take_while(|&&skipped| skipped).count();
        (selected.start..selected.end + next_count, selected.start + next_count)
    };

    let (start, _) = session.sel.ordered();
    let blocks = session.doc.container_mut(StoryRef::Body, &start.path)?;
    let segment = blocks.get_mut(exchange.clone()).ok_or_else(|| CmdError::Failed("bad range".into()))?;
    if segment.iter().any(|block| block.as_para().is_some_and(|para| para.section.is_some())) {
        return Err(CmdError::Failed("Choose a destination within the current section.".into()));
    }
    let left_segment = if up { selected.start - exchange.start } else { selected.len() };
    segment.rotate_left(left_segment);

    let map_position = |position: &Pos| {
        let old_index = position.path.last();
        let new_end = new_start + selected.len();
        let mapped = if selected.contains(&old_index) {
            (position.clone()).with_path(position.path.with_last(new_start + old_index - selected.start))
        } else if new_end < count {
            Pos::body(new_end, 0)
        } else {
            paragraph_end(&session.doc, new_end - 1)
        };
        session.doc.clamp(&mapped)
    };
    session.sel = Selection::new(map_position(&session.sel.drag.start), map_position(&session.sel.drag.end));
    session.goal_x = None;
    super::sel_result(session)
}

fn nearest(index: usize, candidates: &BTreeSet<usize>) -> Option<usize> {
    let left = candidates.range(..=index).next_back().copied();
    let right = candidates.range(index..).next().copied();
    left.into_iter().chain(right).min_by_key(|&at| (index.abs_diff(at), at))
}

fn carry_folds(session: &mut Session) {
    let view = &mut session.view.outline;
    // Normal keystrokes elsewhere in the document leave this list in place.
    if view.collapsed.windows(2).all(|pair| pair[0].0 < pair[1].0)
        && view.collapsed.iter().all(|&(index, original)| {
            session.doc.body.get(index).and_then(|block| block.as_para()).is_some_and(|para| outline::para_level(&session.doc, para) < BODY)
                && fingerprint(&session.doc, index) == Some(original)
        })
    {
        return;
    }

    let mut positions: HashMap<u64, BTreeSet<usize>> = HashMap::new();
    let mut hashes = Vec::with_capacity(session.doc.body.len());
    for (index, block) in session.doc.body.iter().enumerate() {
        let fingerprint =
            block.as_para().filter(|para| outline::para_level(&session.doc, para) < BODY).and_then(|_| fingerprint(&session.doc, index));
        if let Some(hash) = fingerprint {
            positions.entry(hash).or_default().insert(index);
        }
        hashes.push(fingerprint);
    }

    let mut updated = Vec::with_capacity(view.collapsed.len().min(hashes.len()));
    for &(original, hash) in &view.collapsed {
        let destination =
            positions.get(&hash).and_then(|same| nearest(original, same)).or_else(|| hashes.get(original).and_then(|hash| hash.map(|_| original)));
        if let Some(index) = destination
            && let Some(new_hash) = hashes[index].take()
        {
            if let Some(open) = positions.get_mut(&new_hash) {
                open.remove(&index);
            }
            updated.push((index, new_hash));
        }
    }
    updated.sort_unstable();
    view.collapsed = updated;
}

pub(crate) fn after_command(session: &mut Session, before: &Selection, changed: bool) {
    if changed && !session.view.outline.collapsed.is_empty() {
        carry_folds(session);
    }
    if session.view.mode == ViewMode::Outline && session.sel.is_collapsed() && session.sel.drag.end.story == StoryRef::Body {
        let layout = session.layout();
        if layout.caret(&session.sel.drag.end).is_none() {
            let focus = session.sel.drag.end.clone();
            if let Some(visible) = shown_pos(session, &focus, before.drag.end <= focus) {
                session.sel = Selection::caret(visible);
            }
        }
    }
}

pub(crate) fn shown_pos(session: &mut Session, pos: &Pos, forward: bool) -> Option<Pos> {
    if !matches!((session.view.mode, pos.story), (ViewMode::Outline, StoryRef::Body)) {
        return None;
    }
    let &block = pos.path.0.first()?;
    let index = block as usize;
    let flags = outline::hidden(&outline::levels(&session.doc), &session.view.outline.view());
    let pivot = index.saturating_add(1).min(flags.len());
    let paragraph = |i: usize| !flags[i] && session.doc.body.get(i).is_some_and(|b| b.as_para().is_some());
    let preceding = || (0..pivot).rev().find(|&i| paragraph(i));
    let next = || (pivot..flags.len()).find(|&i| paragraph(i));
    let dest = match forward {
        true => next().or_else(preceding),
        false => preceding().or_else(next),
    }?;
    // Only a backwards jump to a different paragraph needs a layout query.
    let mut target = Pos::body(dest, 0);
    if dest < index {
        let end = paragraph_end(&session.doc, dest);
        if session.layout().caret(&end).is_some() {
            target = end
        }
    }
    Some(session.doc.clamp(&target))
}
