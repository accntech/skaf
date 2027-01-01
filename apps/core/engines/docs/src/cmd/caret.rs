//! Text navigation, selection and movement in the current page layout.

use std::ops::Range;

use document::{
    InlineObject, Paragraph, Path, Pos, StoryRef,
    math_edit::MathPos,
    para::{NBSP, OBJ},
    props::TextDirection,
};
use layout::{DocLayout, HideDeleted, ViewMode, VisualStep};
use serde_json::Value;

use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

const NAV: &str = "Navigation";
const EXTEND: &str = r#"{"extend"?: bool}"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

impl Side {
    fn backwards(self) -> bool {
        self == Self::Before
    }
    fn step(self) -> i32 {
        if self.backwards() { -1 } else { 1 }
    }

    fn select<T>(self, first: T, second: T) -> T {
        if self.backwards() { first } else { second }
    }

    fn reverse(self) -> Self {
        self.select(Self::After, Self::Before)
    }
}

enum Travel {
    Arrow(Side, bool),
    Word(Side),
    LineEnd(Side),
    Paragraph(Side),
    Story(Side),
    Page(Side),
}

pub fn specs() -> Vec<CommandSpec> {
    macro_rules! move_key {
        ($id:literal, $label:literal, $binding:expr, $operation:expr) => {
            CommandSpec::new(concat!("caret.", $id), $label, NAV, |s, args| navigate(s, args, $operation)).key($binding).params(EXTEND).pure()
        };
    }
    macro_rules! selection {
        ($id:literal, $label:literal, $execute:expr) => {
            CommandSpec::new(concat!("select.", $id), $label, NAV, $execute).pure()
        };
    }
    use Side::{After, Before};
    use Travel::{Arrow, LineEnd, Page, Paragraph, Story, Word};
    vec![
        move_key!("left", "Left", "Left", Arrow(Before, true)),
        move_key!("right", "Right", "Right", Arrow(After, true)),
        move_key!("up", "Up", "Up", Arrow(Before, false)),
        move_key!("down", "Down", "Down", Arrow(After, false)),
        move_key!("wordLeft", "Word to the left", super::mac_or("Alt+Left", "Mod+Left / Alt+Left"), Word(Before)),
        move_key!("wordRight", "Word to the right", super::mac_or("Alt+Right", "Mod+Right / Alt+Right"), Word(After)),
        move_key!("home", "Start of line", super::mac_or("Home / Mod+Left", "Home"), LineEnd(Before)),
        move_key!("end", "End of line", super::mac_or("End / Mod+Right", "End"), LineEnd(After)),
        move_key!("paraUp", "Previous paragraph", "Mod+Up / Alt+Up", Paragraph(Before)),
        move_key!("paraDown", "Next paragraph", "Mod+Down / Alt+Down", Paragraph(After)),
        move_key!("docStart", "Start of document", "Mod+Home", Story(Before)),
        move_key!("docEnd", "End of document", "Mod+End", Story(After)),
        move_key!("pageUp", "Move up a page", "PageUp", Page(Before)),
        move_key!("pageDown", "Move down a page", "PageDown", Page(After)),
        CommandSpec::new("caret.set", "Set Caret", NAV, place).pure().params(r#"Choose a document position with "pos" (Pos), or give "page" and the point coordinates "x" and "y". Set "extend" to true to keep the selection anchor."#),
        CommandSpec::new("select.all", "Select document", "Home › Editing › Select", whole)
            .key("Mod+A")
            .pure()
            .params(r#"{"whole"?: bool (default, select the story. False grows through the table first)}"#),
        selection!("range", "Select Range", set_range).params(r#"Give two Pos values. "anchor" stays fixed while "focus" identifies the active end."#),
        selection!("word", "Select current word", |s, _| select_at_caret(s, Unit::Word, None)),
        selection!("sentence", "Select current sentence", |s, _| select_at_caret(s, Unit::Sentence, None)),
        selection!("paragraph", "Select current paragraph", select_paragraph),
        selection!("dragUnit", "Extend Selection by Text Unit", drag)
            .params(r#"Give the original "start" and "end" positions and the pointer position "pos" in the same story. Choose a "unit" of word, sentence, line, paragraph or document."#),
        selection!("line", "Select Line", |session, args| select_at_caret(session, Unit::Line, args.get("pos").and_then(super::parse_pos)))
            .params(r#"{"pos"?: Pos}"#),
        selection!("text", "Select Text", select_text).params(r#"Find the nonempty string "text". To select a later match, set "occurrence" to its number, starting at 1."#),
        selection!("collapse", "Collapse Selection", collapse_selection).key("Escape").params(r#"{"end"?: bool (false by default)}"#),
    ]
}

fn with_shift(args: &Value) -> bool {
    p::bool(args, "extend").unwrap_or(false)
}

fn land(session: &mut Session, target: Pos, shift: bool) {
    let selection = &mut session.sel;
    let needs_reset = selection.drag.end != target || (!shift && selection.drag.start != target);
    if shift {
        selection.drag.end = target;
    } else {
        *selection = Selection::caret(target);
    }
    if needs_reset {
        session.clear_pending_formatting();
    }
}

fn direction(session: &Session, pos: &Pos) -> bool {
    session.doc.para_at(pos).is_some_and(|para| session.doc.styles.resolve_para(&para.props).bidi)
}

fn story_edge(session: &Session, story: StoryRef, side: Side) -> Pos {
    if side.backwards() { session.doc.start_of(story) } else { session.doc.end_of(story) }
}

fn adjacent(session: &Session, pos: &Pos, side: Side, skip: bool) -> Option<Pos> {
    let story = pos.story;
    let mut current = pos.path.clone();
    loop {
        let path = if side.backwards() { session.doc.prev_para(story, &current) } else { session.doc.next_para(story, &current) }?;
        let para = session.doc.para(story, &path)?;
        if !skip || para.mark.del.is_none() || para.runs.iter().any(|run| run.props.del.is_none()) {
            return Some(Pos::new(story, path, if side.backwards() { para.len() } else { 0 }));
        }
        current = path;
    }
}

fn navigate(session: &mut Session, args: &Value, motion: Travel) -> CmdResult {
    let start = session.sel.drag.end.clone();
    let shift = with_shift(args);
    match motion {
        Travel::Arrow(side, horizontal) => arrow(session, &start, side, horizontal, shift),
        Travel::Page(side) => page_travel(session, &start, side, shift),
        other => {
            let target = match other {
                Travel::Word(side) => {
                    let reading = if direction(session, &start) { side.reverse() } else { side };
                    word_step(session, &start, reading)
                }
                Travel::LineEnd(side) => {
                    session.layout().line_bounds(&start, session.page_hint).map_or_else(|| start.clone(), |(a, b)| side.select(a, b))
                }
                Travel::Paragraph(side) => paragraph_step(session, &start, side),
                Travel::Story(side) => story_edge(session, start.story, side),
                _ => start,
            };
            session.goal_x = None;
            land(session, target, shift);
            super::sel_result(session)
        }
    }
}

fn collapse_to(session: &mut Session, side: Side) {
    let (first, last) = session.sel.ordered();
    session.sel = Selection::caret(side.select(first, last));
}

fn arrow(session: &mut Session, start: &Pos, physical: Side, horizontal: bool, shift: bool) -> CmdResult {
    let page = session.page_hint;
    let layout = session.layout();
    if let Some(orientation) = layout.turn_at(start, page) {
        let down = orientation == TextDirection::Down;
        if horizontal {
            let next = down == physical.backwards();
            let logical = if next { Side::After } else { Side::Before };
            if !shift && !session.sel.is_collapsed() {
                collapse_to(session, logical);
                session.goal_x = None;
                return super::sel_result(session);
            }
            if let Some((target, goal)) = layout.turned_line(start, session.goal_x, next, page) {
                session.goal_x = Some(goal);
                land(session, target, shift);
                return super::sel_result(session);
            }
        } else {
            let logical = if down { physical } else { physical.reverse() };
            return across_words(session, &layout, start, logical, shift);
        }
    }
    if horizontal {
        return across_words(session, &layout, start, physical, shift);
    }
    let target = if let Some((pos, horizontal_goal)) = layout.vertical(start, session.goal_x, physical.step(), page) {
        session.goal_x = Some(horizontal_goal);
        pos
    } else {
        story_edge(session, start.story, physical)
    };
    if let Some(caret) = layout.caret_on(&target, page) {
        session.set_page_hint(caret.page);
    }
    land(session, target, shift);
    super::sel_result(session)
}

fn across_words(session: &mut Session, layout: &DocLayout, start: &Pos, side: Side, shift: bool) -> CmdResult {
    let rtl = direction(session, start);
    session.goal_x = None;
    if !shift && !session.sel.is_collapsed() {
        collapse_to(session, if rtl { side.reverse() } else { side });
        return super::sel_result(session);
    }
    let hidden = session.layout_hides_deleted(start.story);
    let mixed = rtl || session.doc.para_at(start).is_some_and(|para| document::bidi::has_rtl(&para.text));
    let target = if mixed {
        visual_position(session, layout, start, side, hidden)
    } else {
        let edge = exposed_edge(session, start, side, hidden);
        if !shift && session.equation_exit != crate::session::EquationExit::AfterObject {
            let object = if side.backwards() { edge.checked_sub(OBJ.len_utf8()) } else { Some(edge) };
            if let Some(offset) = object
                && let Some(para) = session.doc.para_at(start)
                && matches!(para.object_at(offset), Some(InlineObject::Equation { .. }))
                && !hidden.hides(&session.doc, para.props_of_char(offset).del)
            {
                session.sel = Selection::caret(at_offset(start, offset));
                session.clear_pending_formatting();
                return super::equation::edit_at(session, (!side.backwards()).then(MathPos::default));
            }
        }
        grapheme(session, start, edge, side)
    };
    land(session, target, shift);
    super::sel_result(session)
}

fn visual_position(session: &Session, layout: &DocLayout, from: &Pos, side: Side, hidden: HideDeleted) -> Pos {
    let ordinary = |start, side| grapheme(session, start, exposed_edge(session, start, side, hidden), side);
    match layout.visual_step(from, side.backwards(), session.page_hint) {
        Some(VisualStep::Position(target)) => target,
        Some(VisualStep::Boundary(layout::hit::VisualBoundary { bytes, last_line, right_to_left: rtl })) => {
            let std::ops::Range { start, end: stop } = bytes;
            if side.backwards() != rtl {
                ordinary(&at_offset(from, start), Side::Before)
            } else if last_line {
                let final_byte = session.doc.para_at(from).map_or(stop, Paragraph::len);
                ordinary(&at_offset(from, final_byte), Side::After)
            } else {
                at_offset(from, stop)
            }
        }
        None => ordinary(from, side),
    }
}

fn at_offset(pos: &Pos, off: usize) -> Pos {
    Pos { off, ..pos.clone() }
}

fn grapheme(session: &Session, from: &Pos, edge: usize, side: Side) -> Pos {
    if let Some(para) = session.doc.para_at(from) {
        match side {
            Side::Before if edge > 0 => return at_offset(from, para.prev_boundary(edge)),
            Side::After if edge < para.len() => return at_offset(from, para.next_boundary(edge)),
            _ => {}
        }
    }
    adjacent(session, from, side, !session.view.show_markup).unwrap_or_else(|| from.clone())
}

/// Walk run offsets without allocating a second copy of the run list.
struct RunCursor<'a> {
    para: &'a Paragraph,
    side: Side,
    index: Option<usize>,
    boundary: usize,
}

impl<'a> RunCursor<'a> {
    fn at(para: &'a Paragraph, byte: usize, side: Side) -> Option<Self> {
        if byte >= para.len() {
            return None;
        }
        let found = if byte * 2 < para.len() {
            para.run_ranges().enumerate().find_map(|(i, (range, _))| range.contains(&byte).then_some((i, range)))
        } else {
            let mut stop = para.len();
            para.runs.iter().enumerate().rev().find_map(|(i, run)| {
                let from = stop.saturating_sub(run.len);
                let end = std::mem::replace(&mut stop, from);
                (from..end).contains(&byte).then_some((i, from..end))
            })
        };
        let (index, range) = found?;
        Some(Self { para, side, index: Some(index), boundary: side.select(range.end, range.start) })
    }
}

impl<'a> Iterator for RunCursor<'a> {
    type Item = (Range<usize>, Option<u32>);

    fn next(&mut self) -> Option<Self::Item> {
        let index = self.index?;
        let run = self.para.runs.get(index)?;
        let at = self.boundary;
        let range = if self.side.backwards() {
            self.index = index.checked_sub(1);
            self.boundary = at.saturating_sub(run.len);
            self.boundary..at
        } else {
            self.index = index.checked_add(1);
            self.boundary = at.saturating_add(run.len);
            at..self.boundary
        };
        Some((range, run.props.del))
    }
}

fn run_cursor(para: &Paragraph, offset: usize, side: Side) -> Option<RunCursor<'_>> {
    RunCursor::at(para, offset.checked_sub(usize::from(side.backwards()))?, side)
}

fn exposed_edge(session: &Session, pos: &Pos, side: Side, hidden: HideDeleted) -> usize {
    if hidden.any()
        && let Some(cursor) = session.doc.para_at(pos).and_then(|para| run_cursor(para, pos.off, side))
    {
        cursor.take_while(|&(_, id)| hidden.hides(&session.doc, id)).fold(pos.off, |_, (range, _)| side.select(range.start, range.end))
    } else {
        pos.off
    }
}

fn visible_word(para: &Paragraph, offset: usize, side: Side, hides: impl Fn(Option<u32>) -> bool) -> Option<usize> {
    use document::bidi::is_word_char;
    let at = para.clamp(offset);
    let pieces = run_cursor(para, at, side)?.filter(|(_, revision)| !hides(*revision)).filter_map(|(range, _)| {
        let selected = if side.backwards() { range.start..range.end.min(at) } else { range.start.max(at)..range.end };
        Some((selected.start, para.text.get(selected)?))
    });
    if side.backwards() {
        let mut first = None;
        let mut in_word = false;
        for (start, text) in pieces {
            for (relative, ch) in text.char_indices().rev() {
                if in_word && !is_word_char(ch) {
                    return first;
                }
                first = Some(start + relative);
                in_word |= is_word_char(ch);
            }
        }
        first
    } else {
        enum Part {
            Unstarted,
            Word,
            Punctuation,
            Spaces,
        }
        let mut section = Part::Unstarted;
        let mut end = None;
        for (start, text) in pieces {
            for (relative, ch) in text.char_indices() {
                let byte = start + relative;
                if ch == ' ' || ch == NBSP {
                    section = Part::Spaces;
                } else {
                    match section {
                        Part::Unstarted => section = if is_word_char(ch) && ch != '\'' { Part::Word } else { Part::Punctuation },
                        Part::Word if is_word_char(ch) => {}
                        _ => return Some(byte),
                    }
                }
                end = Some(byte + ch.len_utf8());
            }
        }
        end
    }
}

fn word_step(session: &Session, from: &Pos, side: Side) -> Pos {
    let hidden = session.layout_hides_deleted(from.story);
    let within = session.doc.para_at(from).and_then(|para| {
        if hidden.any() {
            visible_word(para, from.off, side, |rev| hidden.hides(&session.doc, rev))
        } else {
            match side {
                Side::Before if from.off != 0 => Some(para.word_start(from.off)),
                Side::After if from.off < para.len() => Some(para.word_end(from.off)),
                _ => None,
            }
        }
    });
    if let Some(next) = within { at_offset(from, next) } else { adjacent(session, from, side, false).unwrap_or_else(|| from.clone()) }
}

fn paragraph_step(session: &Session, from: &Pos, side: Side) -> Pos {
    if side.backwards() && from.off != 0 {
        return at_offset(from, 0);
    }
    if let Some(next) = adjacent(session, from, side, false) {
        at_offset(&next, 0)
    } else if side.backwards() {
        from.clone()
    } else {
        at_offset(from, session.doc.para_at(from).map_or(0, Paragraph::len))
    }
}

fn page_travel(session: &mut Session, from: &Pos, side: Side, shift: bool) -> CmdResult {
    let layout = session.layout();
    let hint = session.page_hint;
    let continuous = !session.view.read_mode && matches!(session.view.mode, ViewMode::Web | ViewMode::Draft | ViewMode::Outline);
    let caret = layout.caret_on(from, hint);
    if continuous {
        let adjusted = if caret.is_none() { super::outline::shown_pos(session, from, false) } else { None };
        let origin = adjusted.as_ref().unwrap_or(from);
        if let Some(caret) = caret.or_else(|| layout.caret_on(origin, hint)) {
            let height = layout.pages.get(caret.page).map_or(0.0, |page| page.h);
            let distance = page_extent(session, origin);
            let y = (caret.top + 1.0 + side.step() as f32 * distance).min(height).max(0.0);
            let target = layout.line_toward(origin, hint, caret.x, y, side.step()).unwrap_or_else(|| from.clone());
            land(session, target, shift);
        }
    } else if let Some(caret) = caret {
        let page = caret.page.saturating_add_signed(side.step() as isize).min(layout.pages.len().saturating_sub(1));
        let target = if page == caret.page {
            story_edge(session, from.story, side)
        } else {
            layout.hit(page, caret.x, caret.top + 1.0, from.story).unwrap_or_else(|| from.clone())
        };
        session.set_page_hint(page);
        land(session, target, shift);
    }
    super::sel_result(session)
}

fn page_extent(session: &Session, origin: &Pos) -> f32 {
    let block = if origin.story == StoryRef::Body { origin.path.0.first().copied().unwrap_or(0) as usize } else { 0 };
    let sections = session.doc.sections();
    let index = sections.partition_point(|&(end, _)| end < block).min(sections.len().saturating_sub(1));
    let height = sections.get(index).map_or(0.0, |(_, section)| section.page_h - section.margin_top.abs() - section.margin_bottom.abs());
    if height.is_finite() { height.max(72.0) } else { 72.0 }
}

fn position(args: &Value, key: &str) -> Result<Pos, CmdError> {
    args.get(key).and_then(super::parse_pos).ok_or_else(|| CmdError::Params(format!("bad `{key}`")))
}

fn place(session: &mut Session, args: &Value) -> CmdResult {
    let target = if args.get("pos").is_some() {
        position(args, "pos")?
    } else {
        let (Some(page), Some(x), Some(y)) = (p::u64(args, "page"), p::f32(args, "x"), p::f32(args, "y")) else {
            return Err(CmdError::Params("Supply `pos` or specify `page`, `x` and `y` together.".into()));
        };
        let page = usize::try_from(page).map_err(|_| CmdError::Params("The selected page contains no text.".into()))?;
        let story = super::story_param(session, args);
        let location = session.layout().hit(page, x, y, story).ok_or_else(|| CmdError::Params("The selected page contains no text.".into()))?;
        session.set_page_hint(page);
        location
    };
    session.goal_x = None;
    let target = session.doc.clamp(&target);
    land(session, target, with_shift(args));
    super::sel_result(session)
}

fn whole(session: &mut Session, args: &Value) -> CmdResult {
    if !session.selects_whole_story() {
        if p::bool(args, "whole") == Some(false)
            && let Some(result) = super::table::grow_select_all(session)
        {
            return result;
        }
        let story = session.sel.drag.end.story;
        session.sel = Selection::new(session.doc.start_of(story), session.doc.end_of(story));
        session.clear_pending_formatting();
    }
    session.clear_rectangular_selection();
    super::sel_result(session)
}

fn set_range(session: &mut Session, args: &Value) -> CmdResult {
    let start = position(args, "anchor")?;
    let finish = position(args, "focus")?;
    session.sel = Selection::new(session.doc.clamp(&start), session.doc.clamp(&finish));
    session.clear_pending_formatting();
    super::sel_result(session)
}

fn collapse_selection(session: &mut Session, args: &Value) -> CmdResult {
    collapse_to(session, if p::bool(args, "end") == Some(true) { Side::After } else { Side::Before });
    super::sel_result(session)
}

/// Text boundaries resolved by the selection commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Text(TextUnit),
    Extent(DocUnit),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextUnit {
    Word,
    Sentence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocUnit {
    Line,
    Paragraph,
    Document,
}

#[allow(non_upper_case_globals)]
impl Unit {
    pub const Word: Self = Self::Text(TextUnit::Word);
    pub const Sentence: Self = Self::Text(TextUnit::Sentence);
    pub const Line: Self = Self::Extent(DocUnit::Line);
    pub const Paragraph: Self = Self::Extent(DocUnit::Paragraph);
    pub const Document: Self = Self::Extent(DocUnit::Document);
    const NAMES: [(&'static str, Self); 5] =
        [("document", Self::Document), ("paragraph", Self::Paragraph), ("line", Self::Line), ("word", Self::Word), ("sentence", Self::Sentence)];

    pub fn name(self) -> &'static str {
        Self::NAMES.iter().find(|(_, unit)| *unit == self).map_or("", |(name, _)| name)
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::NAMES.iter().find_map(|&(key, unit)| (name == key).then_some(unit))
    }
}

fn mark_end(session: &Session, at: &Pos, len: usize) -> Pos {
    let parent = at.path.0.split_last().map(|(_, parent)| parent);
    if let Some(next) = session.doc.next_para(at.story, &at.path)
        && next.0.split_last().map(|(_, candidate)| candidate) == parent
    {
        Pos::new(at.story, next, 0)
    } else {
        at_offset(at, len)
    }
}

pub fn unit_range(session: &mut Session, at: &Pos, unit: Unit) -> (Pos, Pos) {
    let Some(para) = session.doc.para_at(at) else { return (at.clone(), at.clone()) };
    match unit {
        Unit::Document => (session.doc.start_of(at.story), session.doc.end_of(at.story)),
        Unit::Paragraph => (at_offset(at, 0), mark_end(session, at, para.len())),
        Unit::Line => {
            let len = para.len();
            match session.layout().line_span(at, session.page_hint) {
                Some((first, _, true)) => (first, mark_end(session, at, len)),
                Some((first, last, false)) => (first, last),
                None => (at.clone(), at.clone()),
            }
        }
        Unit::Text(boundary) => {
            let (start, end) = match boundary {
                TextUnit::Word => para.word_at(at.off),
                TextUnit::Sentence => para.sentence_at(at.off),
            };
            (at_offset(at, start), at_offset(at, end))
        }
    }
}

fn update_unit_selection(session: &mut Session, unit: Unit) {
    let current = session.sel.drag.end.clone();
    if session.doc.para_at(&current).is_some() {
        let (anchor, focus) = unit_range(session, &current, unit);
        session.sel = Selection::new(anchor, focus);
        session.clear_pending_formatting();
    }
}

fn select_at_caret(session: &mut Session, unit: Unit, origin: Option<Pos>) -> CmdResult {
    if let Some(pos) = origin {
        session.sel = Selection::caret(session.doc.clamp(&pos));
    }
    update_unit_selection(session, unit);
    super::sel_result(session)
}

fn cell_tail(session: &Session) -> Option<(StoryRef, Path, usize, (usize, usize))> {
    let std::ops::Range { start: anchor, end: focus } = &session.sel.drag;
    let left = &anchor.path.0;
    let right = &focus.path.0;
    if anchor.story != focus.story || left.len() != right.len() || left.len() < 4 {
        return None;
    }
    let (table, suffix) = left.split_at(left.len() - 3);
    let [row, cell, paragraph] = *suffix else { return None };
    let end = right.split_last()?.1;
    if end != left.split_last()?.1 {
        return None;
    }
    let route = Path(table.to_vec());
    let story = anchor.story;
    let table = session.doc.table(story, &route)?;
    let (row, cell) = (row as usize, cell as usize);
    let owner = table.rows.get(row)?.cells.get(cell)?;
    if owner.blocks.len().saturating_sub(1) == paragraph as usize {
        Some((story, route, row, super::table::grid_cols(table, row, cell)))
    } else {
        None
    }
}

fn select_paragraph(session: &mut Session, args: &Value) -> CmdResult {
    update_unit_selection(session, Unit::Paragraph);
    if p::bool(args, "cell") == Some(true)
        && let Some((story, table, row, columns)) = cell_tail(session)
    {
        return super::table::select_range(session, story, &table, (row, row), columns);
    }
    super::sel_result(session)
}

fn drag(session: &mut Session, args: &Value) -> CmdResult {
    let unit = p::str(args, "unit")
        .and_then(Unit::parse)
        .ok_or_else(|| CmdError::Params("Choose word, sentence, line, paragraph or document for `unit`.".into()))?;
    let cursor = session.doc.clamp(&position(args, "pos")?);
    let first = session.doc.clamp(&position(args, "start")?);
    let last = session.doc.clamp(&position(args, "end")?);
    if cursor.story != first.story || cursor.story != last.story {
        return super::sel_result(session);
    }
    let (lo, hi) = if first <= last { (first, last) } else { (last, first) };
    let (start, stop) = unit_range(session, &cursor, unit);
    let (anchor, focus) = if unit == Unit::Document {
        (start, stop)
    } else if cursor >= lo {
        (lo, stop.max(hi))
    } else {
        (hi, start.min(lo))
    };
    session.sel = Selection::new(anchor, focus);
    session.goal_x = None;
    session.clear_pending_formatting();
    super::sel_result(session)
}

fn select_text(session: &mut Session, args: &Value) -> CmdResult {
    let needle = p::req_str(args, "text")?;
    if needle.is_empty() {
        return Err(CmdError::Params("Supply a nonempty value for `text`.".into()));
    }
    let mut left = p::u64(args, "occurrence").unwrap_or(1).max(1);
    let story = super::story_param(session, args);
    let mut path = session.doc.start_of(story).paragraph.path;
    loop {
        if let Some(para) = session.doc.para(story, &path) {
            for (start, matched) in para.text.match_indices(needle) {
                left -= 1;
                if left == 0 {
                    session.sel = Selection::new(Pos::new(story, path.clone(), start), Pos::new(story, path, start + matched.len()));
                    session.clear_pending_formatting();
                    return super::sel_result(session);
                }
            }
        }
        let Some(next) = session.doc.next_para(story, &path) else { break };
        path = next;
    }
    Err(CmdError::Failed(format!("`{needle:.160}` not found")))
}
