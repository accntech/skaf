//! Text editing inside a built-up fraction, using the math layout's own caret positions.
use super::*;
use gpui::ClipboardItem;
use gpui_base::UndoHistory;
use gpui_component::input::{
    Copy, Cut, Enter, IndentInline, InlineToken, InputContent, OutdentInline, Paste, Redo, Undo,
};
use serde::{Deserialize, Serialize};
use skaf_docs::{
    CmdError,
    doc::{
        math::{Arg, FracKind, MRun, Math},
        math_edit::{MathPos, MathSpan, arg_at, delete_span, insert_nodes, span_nodes, units},
    },
    layout::hit::EquationBox,
};
use std::{cmp::Ordering, ops::Range};

pub(super) struct FractionDraft {
    original: Rc<Math>,
    math: Rc<Math>,
    pub slot: TextSlot,
    input: OperandInput,
    history: UndoHistory<OperandEdit>,
    typing: TypingPhase,
}

#[derive(Clone)]
pub(super) struct TextSlot {
    path: Vec<(usize, usize)>,
    operand_depth: usize,
    start: usize,
    pub content: InputContent,
    objects: Rc<[MNode]>,
    cursor: usize,
    label: &'static str,
}

#[derive(Clone)]
struct OperandInput {
    content: InputContent,
    selection: Range<usize>,
}

#[derive(Clone)]
struct OperandState {
    math: Rc<Math>,
    slot: TextSlot,
    input: OperandInput,
}

#[derive(Clone)]
struct OperandEdit {
    before: OperandState,
    after: OperandState,
}

enum TypingPhase {
    Idle,
    Joining(TypingRun),
}

impl TypingPhase {
    fn run(&self) -> Option<&TypingRun> {
        match self {
            Self::Idle => None,
            Self::Joining(run) => Some(run),
        }
    }
}

struct TypingRun {
    direction: Ordering,
    last_edit: Instant,
    changes: usize,
}

impl OperandInput {
    fn typing_direction(&self, previous: &Self) -> Option<Ordering> {
        if !self.selection.is_empty() {
            return None;
        }
        let caret = self.selection.start;
        let before = previous.selection.start;
        let direction = caret.cmp(&before);
        let changed = match direction {
            Ordering::Greater => self.content.text().get(before..caret),
            Ordering::Less if previous.selection.is_empty() => {
                previous.content.text().get(caret..before)
            }
            Ordering::Equal if previous.selection.is_empty() => {
                let removed = previous
                    .content
                    .text()
                    .len()
                    .checked_sub(self.content.text().len())?;
                previous.content.text().get(caret..caret + removed)
            }
            _ => None,
        }?;
        (changed.chars().count() == 1).then_some(direction)
    }
}

#[derive(Serialize, Deserialize)]
struct MathClipboard {
    skaf_equation_nodes: Arg,
}

pub(super) const FRAME_PADDING: f32 = 4.;
pub(super) const MAX_OPERAND_UNITS: usize = 20_000;

impl TextSlot {
    fn at(math: &Math, mut hit: MathPos, whole_operand: bool) -> Option<Self> {
        let (depth, side) =
            hit.path
                .iter()
                .copied()
                .enumerate()
                .rev()
                .find_map(|(depth, (index, side))| {
                    let node = arg_at(&math.nodes, &hit.path[..depth])?.get(index)?;
                    matches!(
                        node,
                        MNode::Frac {
                            kind: FracKind::Bar | FracKind::NoBar,
                            ..
                        }
                    )
                    .then_some((depth, side))
                })?;
        let operand_depth = depth + 1;
        if whole_operand {
            hit.path.truncate(operand_depth);
        }
        let label = if side == 0 {
            "Numerator"
        } else {
            "Denominator"
        };
        let arg = arg_at(&math.nodes, &hit.path)?;
        let mut span = MathSpan::new(hit.argument.path, 0..units(arg));
        if !whole_operand {
            let mut off = 0;
            for node in arg {
                if let MNode::Run(run) = node {
                    off += run.text.chars().count();
                } else {
                    if hit.off <= off {
                        span.offsets.end = off;
                        break;
                    }
                    off += 1;
                    span.offsets.start = off;
                }
            }
        }
        let mut slot = Self::project(math, span, operand_depth, label);
        slot.cursor = slot
            .content
            .text()
            .char_indices()
            .nth(hit.off.saturating_sub(slot.start))
            .map_or(slot.content.text().len(), |(byte, _)| byte);
        Some(slot)
    }

    fn project(math: &Math, span: MathSpan, operand_depth: usize, label: &'static str) -> Self {
        let mut objects = Vec::new();
        let mut markers = Vec::new();
        let mut text = String::new();
        for node in span_nodes(&math.nodes, &span) {
            match node {
                MNode::Run(run) => text.push_str(&run.text),
                object => {
                    markers.push(text.len()..text.len() + OBJ.len_utf8());
                    text.push(OBJ);
                    objects.push(object);
                }
            }
        }
        // A token distinguishes adjacent structures even though both display as one
        // object character in the hidden input. It moves with that character on edits.
        let mut content = InputContent::new(text);
        for (id, range) in markers.into_iter().enumerate() {
            if let Ok(next) = content
                .clone()
                .with_token(range, InlineToken::new(id.to_string(), OBJ))
            {
                content = next;
            }
        }
        Self {
            path: span.path,
            operand_depth,
            start: span.offsets.start,
            content,
            objects: objects.into(),
            cursor: 0,
            label,
        }
    }

    pub(super) fn side(&self) -> usize {
        self.path[self.operand_depth - 1].1
    }

    pub(super) fn other_operand(&self) -> MathPos {
        self.operand(1 - self.side())
    }

    pub(super) fn operand(&self, side: usize) -> MathPos {
        let mut path = self.path[..self.operand_depth].to_vec();
        path[self.operand_depth - 1].1 = side;
        MathPos::new(path, 0)
    }

    fn offset(&self, value: &str, byte: usize) -> usize {
        self.start + value.get(..byte).map_or(0, |prefix| prefix.chars().count())
    }

    fn span(&self, text: &str, selection: Range<usize>) -> MathSpan {
        MathSpan::new(
            self.path.clone(),
            self.offset(text, selection.start)..self.offset(text, selection.end),
        )
    }

    fn write(&self, math: &mut Math, content: &InputContent) {
        if &self.content == content {
            return;
        }
        let before = input_units(&self.content);
        let after = input_units(content);
        let prefix = before
            .iter()
            .zip(&after)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = before
            .iter()
            .rev()
            .zip(after.iter().rev())
            .take(before.len().min(after.len()) - prefix)
            .take_while(|(a, b)| a == b)
            .count();
        let span = MathSpan::new(
            self.path.clone(),
            self.start + prefix..self.start + before.len() - suffix,
        );
        let mut template = span_nodes(&math.nodes, &span)
            .into_iter()
            .find_map(|node| match node {
                MNode::Run(run) => Some(run),
                _ => None,
            })
            .unwrap_or_default();
        let mut nodes = Vec::new();
        let mut run = String::new();
        for &(ch, object) in &after[prefix..after.len() - suffix] {
            let Some(object) = object.and_then(|id| self.objects.get(id)) else {
                run.push(ch);
                continue;
            };
            if !run.is_empty() {
                nodes.push(MNode::Run(MRun {
                    text: std::mem::take(&mut run),
                    ..template.clone()
                }));
                template.brk = None;
            }
            nodes.push(object.clone());
        }
        if !run.is_empty() {
            nodes.push(MNode::Run(MRun {
                text: run,
                ..template
            }));
        }
        let pos = delete_span(&mut math.nodes, &span);
        if !nodes.is_empty() {
            insert_nodes(&mut math.nodes, &pos, nodes);
        }
    }
}

fn input_units(content: &InputContent) -> Vec<(char, Option<usize>)> {
    let mut tokens = content.tokens().iter().peekable();
    content
        .text()
        .char_indices()
        .map(|(byte, ch)| {
            let object = tokens
                .next_if(|token| token.range().start == byte)
                .and_then(|token| token.token().id().parse().ok());
            (ch, object)
        })
        .collect()
}

impl FractionDraft {
    pub(super) fn new(
        mut math: Math,
        linear: &str,
        hit: MathPos,
        whole_operand: bool,
    ) -> Option<Self> {
        if math.linear {
            return None;
        }
        if math.nodes.is_empty() {
            math.nodes = parse_linear(linear);
        }
        let slot = TextSlot::at(&math, hit, whole_operand)?;
        let math = Rc::new(math);
        Some(Self {
            original: math.clone(),
            math,
            input: OperandInput {
                selection: slot.selection(whole_operand),
                content: slot.content.clone(),
            },
            slot,
            history: UndoHistory::new().max_undos(128),
            typing: TypingPhase::Idle,
        })
    }

    pub(super) fn changed(&self, input: &InputContent) -> bool {
        &self.slot.content != input || self.original.nodes != self.math.nodes
    }

    pub(super) fn math(&self, input: &InputContent) -> Math {
        let mut math = (*self.math).clone();
        if input.text().chars().count() <= MAX_OPERAND_UNITS {
            self.slot.write(&mut math, input);
        }
        math
    }

    pub(super) fn select(&mut self, input: &InputState, hit: MathPos, whole_operand: bool) -> bool {
        let content = input.content();
        if content.text().chars().count() > MAX_OPERAND_UNITS {
            return false;
        }
        let math = self.math(&content);
        let Some(slot) = TextSlot::at(&math, hit, whole_operand) else {
            return false;
        };
        self.remember_input(input);
        self.finish_typing();
        self.math = Rc::new(math);
        self.input = OperandInput {
            selection: slot.selection(whole_operand),
            content: slot.content.clone(),
        };
        self.slot = slot;
        true
    }

    fn snapshot(&self) -> OperandState {
        OperandState {
            math: self.math.clone(),
            slot: self.slot.clone(),
            input: self.input.clone(),
        }
    }

    pub(super) fn remember_input(&mut self, input: &InputState) {
        let content = input.content();
        let selection = input.selected_range();
        if self.input.content != content {
            let before = self.snapshot();
            let next = OperandInput { content, selection };
            let now = Instant::now();
            let typing = next.typing_direction(&self.input).map(|direction| {
                let changes = self
                    .typing
                    .run()
                    .filter(|run| {
                        self.input.selection.is_empty()
                            && run.direction == direction
                            && now.duration_since(run.last_edit) <= Duration::from_millis(750)
                            && run.changes < 32
                    })
                    .map_or(1, |run| run.changes + 1);
                TypingRun {
                    direction,
                    last_edit: now,
                    changes,
                }
            });
            if typing.as_ref().is_some_and(|run| run.changes > 1) {
                self.history.start_grouping();
            } else {
                self.history.end_grouping();
            }
            self.typing = typing.map_or(TypingPhase::Idle, TypingPhase::Joining);
            self.input = next;
            self.record(before);
        } else if self.input.selection != selection {
            self.remember_selection(input);
        }
    }

    pub(super) fn remember_selection(&mut self, input: &InputState) {
        if self.input.selection != input.selected_range() && self.input.content == input.content() {
            self.input.selection = input.selected_range();
            self.finish_typing();
        }
    }

    fn finish_typing(&mut self) {
        self.typing = TypingPhase::Idle;
        self.history.end_grouping();
    }

    // Draft Undo spans both operands. The hidden input only holds the current operand.
    fn record(&mut self, before: OperandState) {
        self.history.push(OperandEdit {
            before,
            after: self.snapshot(),
        });
    }

    fn restore_history(&mut self, redo: bool) -> bool {
        self.finish_typing();
        let change = if redo {
            self.history
                .redo()
                .and_then(|edits| edits.into_iter().last())
                .map(|edit| edit.after)
        } else {
            self.history
                .undo()
                .and_then(|edits| edits.into_iter().last())
                .map(|edit| edit.before)
        };
        let Some(state) = change else { return false };
        self.math = state.math;
        self.slot = state.slot;
        self.input = state.input;
        true
    }

    pub(super) fn can_restore_history(&self, redo: bool) -> bool {
        if redo {
            self.history.can_redo()
        } else {
            self.history.can_undo()
        }
    }

    pub(super) fn sync_input<Editor: crate::Host>(
        &self,
        input: &Entity<InputState>,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        input.update(cx, |input, cx| {
            if input.content() != self.input.content {
                input.set_value(self.input.content.clone(), w, cx);
            }
            input.set_selected_range(self.input.selection.clone(), cx);
        });
    }

    fn replace_selection(&mut self, input: &InputState, nodes: Arg) -> bool {
        let content = input.content();
        let count = content.text().chars().count();
        if count > MAX_OPERAND_UNITS {
            return false;
        }
        let selected = self.slot.span(content.text(), input.selected_range());
        let inserted = units(&nodes);
        let count = count - (selected.offsets.end - selected.offsets.start) + inserted;
        if count > MAX_OPERAND_UNITS {
            return false;
        }

        let mut math = self.math(&content);
        let at = delete_span(&mut math.nodes, &selected);
        if !nodes.is_empty() {
            insert_nodes(&mut math.nodes, &at, nodes);
        }
        let span = MathSpan::new(selected.path, self.slot.start..self.slot.start + count);
        let slot = TextSlot::project(&math, span, self.slot.operand_depth, self.slot.label);
        let cursor = slot
            .content
            .text()
            .char_indices()
            .nth(selected.offsets.start - self.slot.start + inserted)
            .map_or(slot.content.text().len(), |(byte, _)| byte);
        self.remember_input(input);
        self.finish_typing();
        let before = self.snapshot();
        self.math = Rc::new(math);
        self.input = OperandInput {
            content: slot.content.clone(),
            selection: cursor..cursor,
        };
        self.slot = slot;
        self.record(before);
        true
    }
}

impl TextSlot {
    fn selection(&self, whole_operand: bool) -> Range<usize> {
        if whole_operand {
            0..self.content.text().len()
        } else {
            self.cursor..self.cursor
        }
    }
}

pub(in crate::word) trait WordEquationFractionExt: crate::Host {
    fn restore_word_fraction_history(
        &mut self,
        redo: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.update_fraction(w, cx, |fraction, _| fraction.restore_history(redo))
    }
}
impl<T: crate::Host> WordEquationFractionExt for T {}

trait WordEquationFractionLocal: crate::Host {
    fn copy_fraction_selection(
        &mut self,
        cut: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(draft) = self.word().and_then(|tab| tab.equation.draft()) else {
            return false;
        };
        let Some(fraction) = &draft.fraction else {
            return false;
        };
        let input = draft.input.read(cx);
        let range = input.selected_range();
        if range.is_empty() {
            return false;
        }
        let content = input.content();
        if content.text().chars().count() > MAX_OPERAND_UNITS {
            return true;
        }
        let selection = fraction.slot.span(content.text(), range);
        let nodes = span_nodes(&fraction.math(&content).nodes, &selection);
        if nodes.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(
            to_linear(&nodes),
            MathClipboard {
                skaf_equation_nodes: nodes,
            },
        ));
        if cut {
            self.update_fraction(w, cx, |fraction, input| {
                fraction.replace_selection(input, Vec::new())
            });
        }
        true
    }

    fn paste_fraction_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(nodes) = cx
            .read_from_clipboard()
            .and_then(|item| serde_json::from_str::<MathClipboard>(item.metadata()?).ok())
            .map(|item| item.skaf_equation_nodes)
            .filter(|nodes| !nodes.is_empty())
        else {
            return false;
        };
        self.update_fraction(w, cx, |fraction, input| {
            fraction.replace_selection(input, nodes)
        });
        true
    }

    fn update_fraction(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut FractionDraft, &InputState) -> bool,
    ) -> bool {
        let Some(draft) = self.word_mut().and_then(|tab| tab.equation.draft_mut()) else {
            return false;
        };
        let Some(fraction) = &mut draft.fraction else {
            return false;
        };
        if update(fraction, draft.input.read(cx)) {
            fraction.sync_input(&draft.input, w, cx);
            w.focus(&draft.input.focus_handle(cx), cx);
            draft.preview = None;
            draft.refresh_fraction(cx);
        }
        true
    }
}
impl<T: crate::Host> WordEquationFractionLocal for T {}

pub(super) fn write_math(
    session: &mut WordSession,
    at: &Pos,
    mut next: Math,
) -> Result<serde_json::Value, CmdError> {
    let para = session.doc.para_mut(at.story, &at.path)?;
    let Some(InlineObject::Equation { linear, math, .. }) = para.object_at_mut(at.off) else {
        return Err(CmdError::Disabled("The equation moved.".into()));
    };
    if next.nodes != math.nodes {
        next.omml.clear();
        *linear = to_linear(&next.nodes);
        *math = next;
        para.touch();
    }
    Ok(serde_json::Value::Null)
}

pub(super) fn field<Editor: crate::Host>(
    draft: &EquationEditor,
    fraction: &FractionDraft,
    equation: &EquationBox,
    scale: f32,
    w: &Window,
    cx: &Context<Editor>,
) -> Option<Stateful<Div>> {
    let slot = &fraction.slot;
    let input = draft.input.read(cx);
    let value = input.value();
    let selection = input.selected_range();
    let start = equation.math.slot(&slot.path, slot.start)?;
    let end = equation
        .math
        .slot(&slot.path, slot.start + value.chars().count())?;
    let first = equation
        .math
        .slot(&slot.path, slot.offset(&value, selection.start))?;
    let last = equation
        .math
        .slot(&slot.path, slot.offset(&value, selection.end))?;
    let width = px(equation.math.width * scale).max(px(2.));
    let height = px((equation.math.ascent + equation.math.descent) * scale).max(px(2.));
    let focused = w.is_window_active() && input.has_selection_focus(w, cx);
    let paper = Colors::new(false);
    let accent = FileFormat::Docs.color(paper);
    let edge = if focused {
        accent.alpha(0.8)
    } else {
        paper.line
    };
    let left = |x: f32| px(x * scale);
    let top = |y: f32| px((equation.math.ascent - y) * scale);
    let input_height_on_page = px((start.a + start.d) * scale).max(px(1.));
    let page = equation.page;
    let field = div()
        .id("word-fraction-editor")
        .debug_selector(|| "word-fraction-editor".into())
        .absolute()
        .left(px(equation.x * scale))
        .top(px((equation.base - equation.math.ascent) * scale))
        .w(width)
        .h(height)
        .cursor_text()
        .child(
            div()
                .id("word-fraction-frame")
                .debug_selector(|| "word-fraction-frame".into())
                .absolute()
                .inset(px(-FRAME_PADDING))
                .child(::ui::surface::outline(::ui::surface::CONTROL, px(1.), edge)),
        )
        .on_key_down(cx.listener(|editor, event: &KeyDownEvent, w, cx| {
            if event.keystroke.key == "escape" {
                editor.dismiss_word_equation(w, cx);
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|editor, _: &Enter, w, cx| {
            // The single-line input propagates Enter. Confirm before that key
            // can reach text input and replace a selected operand.
            editor.finish_word_equation(true, w, cx);
            w.prevent_default();
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|editor, _: &IndentInline, w, cx| {
            editor.move_word_fraction_slot(w, cx);
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|editor, _: &OutdentInline, w, cx| {
            editor.move_word_fraction_slot(w, cx);
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|editor, _: &Copy, w, cx| {
            if editor.copy_fraction_selection(false, w, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|editor, _: &Cut, w, cx| {
            if editor.copy_fraction_selection(true, w, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|editor, _: &Paste, w, cx| {
            if editor.paste_fraction_selection(w, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(|editor, _: &Undo, w, cx| {
            editor.restore_word_fraction_history(false, w, cx);
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|editor, _: &Redo, w, cx| {
            editor.restore_word_fraction_history(true, w, cx);
            cx.stop_propagation();
        }))
        // The input provides selection and IME. The equation
        // raster remains visible and the caret is painted at the native math slot.
        .child(
            div()
                .absolute()
                .left(left(start.x.min(end.x)))
                .top(top(start.y + start.a))
                .w(left((end.x - start.x).abs()).max(px(2.)))
                .h(input_height_on_page)
                .opacity(0.)
                .child(input_height(
                    Input::new(&draft.input)
                        .appearance(false)
                        .aria_label(slot.label),
                    input_height_on_page,
                )),
        )
        .child(
            div()
                .id("word-fraction-hit-target")
                .absolute()
                .inset(px(-FRAME_PADDING))
                .occlude()
                .cursor_text()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, event: &MouseDownEvent, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                        editor.word_pointer(
                            page,
                            event.position,
                            event.modifiers,
                            page::PointerSelect::press(event.click_count),
                            w,
                            cx,
                        );
                    }),
                ),
        )
        .when(focused, |field| {
            let caret_or_selection = if selection.is_empty() {
                div()
                    .debug_selector(|| "word-fraction-caret".into())
                    .left(left(first.x))
                    .top(top(first.y + first.a))
                    .w(px(1.5))
                    .h(px((first.a + first.d) * scale))
                    .bg(accent)
            } else {
                let covers_operand = slot.start == 0 && selection.len() == value.len();
                let (up, down) = equation
                    .math
                    .arg_extent(&slot.path)
                    .filter(|_| covers_operand)
                    .map_or(
                        (first.y + first.a, first.d - first.y),
                        |(_, _, up, down)| (up, down),
                    );
                div()
                    .left(left(first.x.min(last.x)))
                    .top(top(up))
                    .w(left((last.x - first.x).abs()))
                    .h(px((up + down) * scale))
                    .bg(accent.alpha(0.22))
            };
            field.child(caret_or_selection.absolute())
        });
    Some(field)
}
