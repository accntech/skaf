use super::*;
use ::ui::{input_height, surface::SurfaceExt as _};
use gpui_component::ActiveTheme as _;
use gpui_component::input::InputContent;
use serde_json::json;
use skaf_docs::{
    Selection,
    doc::{
        math::{MNode, MathJc, parse_linear, to_linear},
        math_edit::MathPos,
        para::{InlineObject, OBJ, ShapeKind},
        props::{Align, LineSpacing, TextDirection},
    },
    layout::{
        Placed,
        hit::{Caret, EquationBox, ObjectHit},
    },
};

pub(crate) mod fraction;
pub(crate) mod grip;
use fraction::{FractionDraft, MAX_OPERAND_UNITS};
pub(super) use grip::{EquationDrag, track};

pub(super) enum DraftState {
    Closed,
    Editing(EquationEditor),
}

impl DraftState {
    pub(super) fn active(&self) -> bool {
        matches!(self, Self::Editing(_))
    }

    pub(super) fn draft(&self) -> Option<&EquationEditor> {
        match self {
            Self::Closed => None,
            Self::Editing(draft) => Some(draft),
        }
    }

    fn draft_mut(&mut self) -> Option<&mut EquationEditor> {
        match self {
            Self::Closed => None,
            Self::Editing(draft) => Some(draft),
        }
    }

    fn close(&mut self) -> Option<EquationEditor> {
        match std::mem::replace(self, Self::Closed) {
            Self::Closed => None,
            Self::Editing(draft) => Some(draft),
        }
    }
}

enum Validation {
    Unchecked,
    Rejected(String),
}

impl Validation {
    fn message(&self) -> Option<&str> {
        match self {
            Self::Unchecked => None,
            Self::Rejected(error) => Some(error),
        }
    }
}

pub(super) struct EquationEditor {
    input: Entity<InputState>,
    target: Option<Pos>,
    selection: Selection,
    initial: String,
    revision: u64,
    page: usize,
    previous_panel: (DocsPanel, bool, ScrollHandle),
    validation: Validation,
    changed: bool,
    preview: Option<EquationPreview>,
    fraction: Option<FractionDraft>,
}

impl EquationEditor {
    fn refresh_fraction<Editor: crate::Host>(&mut self, cx: &mut Context<Editor>) {
        if let Some(fraction) = &self.fraction {
            self.changed = fraction.changed(&self.input.read(cx).content());
            self.validation = Validation::Unchecked;
            cx.notify();
        }
    }
}

#[derive(Clone)]
pub(super) struct EquationPreview {
    pub frame: Rc<WordPreview>,
    at: Pos,
    inserted: bool,
    surface: EquationSurface,
}

#[derive(Clone)]
enum EquationSurface {
    Linear {
        slot: ObjectHit,
        field: LinearField,
    },
    Fraction {
        equation: EquationBox,
        content: InputContent,
    },
}

impl EquationPreview {
    pub(super) fn inserts_equation(&self) -> bool {
        self.inserted
    }

    pub(super) fn source_position(&self, mut pos: Pos) -> Pos {
        if self.inserted && pos.story == self.at.story && pos.path == self.at.path {
            pos.off -= pos.off.saturating_sub(self.at.off).min(OBJ.len_utf8());
        }
        pos
    }

    pub(super) fn fraction_hit(&self, page: usize, x: f32, y: f32) -> Option<MathPos> {
        if !matches!(self.surface, EquationSurface::Fraction { .. }) {
            return None;
        }
        let (pos, hit) = self.frame.layout.equation_hit(page, x, y, self.at.story)?;
        (pos == self.at).then_some(hit)
    }

    pub(super) fn fraction_frame_contains(&self, page: usize, x: f32, y: f32, scale: f32) -> bool {
        let EquationSurface::Fraction { equation, .. } = &self.surface else {
            return false;
        };
        let pad = fraction::FRAME_PADDING / scale;
        equation.page == page
            && (equation.x - pad..=equation.x + equation.math.width + pad).contains(&x)
            && (equation.base - equation.math.ascent - pad
                ..=equation.base + equation.math.descent + pad)
                .contains(&y)
    }

    pub(super) fn caret(&self) -> Caret {
        match &self.surface {
            EquationSurface::Linear { slot, .. } => Caret::within(
                slot.page,
                skaf_docs::doc::geom::Rect::new(slot.rect.x, slot.rect.y, slot.rect.w, slot.rect.h),
            ),
            EquationSurface::Fraction { equation, .. } => Caret::within(
                equation.page,
                skaf_docs::doc::geom::Rect::new(
                    equation.x,
                    equation.top,
                    equation.math.width,
                    equation.bottom - equation.top,
                ),
            ),
        }
    }
}

impl EquationEditor {
    pub(super) fn needs_save(&self) -> bool {
        self.changed
    }
}

// The preview and the controls must agree on the row breaks, even during zoom.
#[derive(Clone, Copy)]
struct LinearField {
    scale: f32,
    width: f32,
    invalid: bool,
}

impl LinearField {
    fn stacked(self) -> bool {
        self.width < 184.
    }

    fn shortcuts<Editor: crate::Host>(self, unit: f32, paper: Colors, cx: &Context<Editor>) -> Div {
        // Keep all three symbols on narrow lines without shrinking the hit targets vertically.
        let symbol_unit = unit * (self.width / 96.).min(1.);
        let gap = px(4. * symbol_unit);
        row()
            .border_t_1()
            .border_color(paper.line)
            .pt(px(3. * unit))
            .gap(gap)
            .children(Structure::ALL.into_iter().zip(["a/b", "x²", "√x"]).map(
                |((structure, id, label, _), symbol)| {
                    ::ui::control(id, label, paper)
                        .debug_selector(move || id.into())
                        .h(px(26. * unit))
                        .flex_1()
                        .gap(gap)
                        .min_w_0()
                        .justify_center()
                        .text_size(px(13. * symbol_unit))
                        .text_color(paper.fg)
                        .tooltip(move |_, cx| ::ui::tooltip(label, cx))
                        .on_click(cx.listener(move |editor, _, w, cx| {
                            editor.insert_word_equation_structure(structure, w, cx);
                        }))
                        .child(div().font_weight(FontWeight::MEDIUM).child(symbol))
                        .when(self.width >= 268., |tool| {
                            tool.child(
                                div()
                                    .text_color(paper.muted)
                                    .text_size(px(11. * unit))
                                    .child(label),
                            )
                        })
                },
            ))
    }

    fn height(self) -> f32 {
        let actions = if self.stacked() { 34. } else { 0. };
        let error = if self.invalid {
            4. + 16. * (180. / (self.width - 12.).max(60.)).ceil()
        } else {
            0.
        };
        // Reserve the input and shortcut rows even when the sidebar is open.
        48. + actions + 34. + error
    }
}

#[derive(Clone, Copy)]
enum Structure {
    Fraction,
    Power,
    Root,
}

impl Structure {
    const ALL: [(Self, &'static str, &'static str, &'static str); 3] = [
        (
            Self::Fraction,
            "word-equation-fraction",
            "Fraction",
            "(a+b)/c",
        ),
        (Self::Power, "word-equation-power", "Power", "x^2"),
        (Self::Root, "word-equation-root", "Root", "√(x)"),
    ];

    fn wrap(self, operand: &str) -> (String, Range<usize>) {
        match (self, operand.is_empty()) {
            (Self::Fraction, true) => ("a/b".into(), 0..1),
            (Self::Power, true) => ("x^2".into(), 0..1),
            (Self::Fraction | Self::Power, false) => {
                let operator = if matches!(self, Self::Fraction) {
                    "/b"
                } else {
                    "^2"
                };
                let value = format!("({operand}){operator}");
                let len = value.len();
                (value, len - 1..len)
            }
            (Self::Root, empty) => {
                let value = format!("√({})", if empty { "x" } else { operand });
                let end = value.len() - 1;
                (value, "√(".len()..end)
            }
        }
    }
}

fn validate(source: &str) -> Result<String, &'static str> {
    let source = source.trim();
    if source.is_empty() {
        return Err("Enter an equation.");
    }
    if source.chars().count() > 20_000 {
        return Err("The equation is too long.");
    }
    let mut parens = 0;
    for ch in source.chars() {
        match ch {
            '(' => parens += 1,
            ')' if parens == 0 => return Err("Add an opening parenthesis."),
            ')' => parens -= 1,
            _ => (),
        }
    }
    if parens != 0 {
        return Err("Add a closing parenthesis.");
    }
    if source.ends_with(['=', '+', '-', '−', '/', '^', '_', '√']) {
        return Err("Complete the expression.");
    }
    // The input also accepts the familiar ASCII spelling of the radical.
    let mut normalized = String::new();
    for (i, part) in source.split("sqrt(").enumerate() {
        if i != 0 {
            let in_name = normalized
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
            normalized.push_str(if in_name { "sqrt(" } else { "√(" });
        }
        normalized.push_str(part);
    }
    Ok(normalized)
}

fn math_row(nodes: &[MNode], c: Colors, depth: usize) -> Div {
    row()
        .items_center()
        .children(nodes.iter().take(24).map(|node| math_node(node, c, depth)))
}

fn math_node(node: &MNode, c: Colors, depth: usize) -> Div {
    let text = |node| div().child(to_linear(std::slice::from_ref(node)));
    if depth >= 5 {
        return text(node);
    }
    let body = |nodes: &[MNode]| math_row(nodes, c, depth + 1);
    match node {
        MNode::Run(run) => div().child(run.text.clone()),
        MNode::Frac { num, den, .. } => col()
            .items_center()
            .px(px(3.))
            .child(div().px(px(3.)).child(body(num)))
            .child(div().w_full().h(px(1.)).bg(c.fg))
            .child(div().px(px(3.)).child(body(den))),
        MNode::Script { base, sub, sup, .. } => row().items_center().child(body(base)).child(
            col()
                .line_height(px(11.))
                .text_size(px(10.))
                .child(div().min_h(px(7.)).child(body(sup)))
                .child(div().min_h(px(7.)).child(body(sub))),
        ),
        MNode::Rad { deg, e, .. } if deg.is_empty() => row()
            .items_center()
            .child(div().child("√"))
            .child(div().border_t_1().border_color(c.fg).child(body(e))),
        _ => text(node),
    }
}

pub(in crate::word) trait WordEquationOps: crate::Host {
    fn open_word_equation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.start_word_equation(None, None, false, w, cx);
    }

    fn edit_word_equation(
        &mut self,
        pos: Pos,
        hit: Option<MathPos>,
        whole_operand: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_word_equation(Some(pos), hit, whole_operand, w, cx);
    }

    fn edit_word_equation_at_caret(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word() else { return };
        if tab.storage.read_only() {
            self.message("This document is read-only.", cx);
            return;
        }
        let session = &tab.session;
        let at_caret = || {
            let (start, end) = session.sel.ordered();
            let focus = &session.sel.drag.end;
            let para = session.doc.para_at(focus)?;
            let is_equation =
                |off| matches!(para.object_at(off), Some(InlineObject::Equation { .. }));
            if start.story == end.story
                && start.path == end.path
                && end.off - start.off == OBJ.len_utf8()
                && is_equation(start.off)
            {
                Some(start)
            } else if is_equation(focus.off) {
                Some(focus.clone())
            } else {
                let off = focus.off.checked_sub(OBJ.len_utf8())?;
                is_equation(off).then(|| Pos {
                    off,
                    ..focus.clone()
                })
            }
        };
        if let Some(pos) = session
            .math
            .as_ref()
            .map(|math| math.at.clone())
            .or_else(at_caret)
        {
            self.edit_word_equation(pos, None, false, w, cx);
        } else {
            self.message("Place the caret next to an equation to edit it.", cx);
        }
    }

    fn select_word_fraction_slot(
        &mut self,
        hit: MathPos,
        whole_operand: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(draft) = self.word_mut().and_then(|tab| tab.equation.draft_mut()) else {
            return false;
        };
        let Some(fraction) = &mut draft.fraction else {
            return false;
        };
        if !fraction.select(draft.input.read(cx), hit, whole_operand) {
            return false;
        }
        w.focus(&draft.input.focus_handle(cx), cx);
        fraction.sync_input(&draft.input, w, cx);
        draft.preview = None;
        draft.refresh_fraction(cx);
        true
    }

    fn move_word_fraction_slot(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(fraction) = self
            .word()
            .and_then(|tab| tab.equation.draft())
            .and_then(|draft| draft.fraction.as_ref())
        {
            self.select_word_fraction_slot(fraction.slot.other_operand(), true, w, cx);
        }
    }

    fn dismiss_word_equation(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.word_mut() else {
            return false;
        };
        let Some(draft) = tab.equation.close() else {
            return false;
        };
        if tab.panel == DocsPanel::Equation {
            (tab.panel, tab.inspector, tab.inspector_scroll) = draft.previous_panel;
        }
        w.focus(self.focus(), cx);
        cx.notify();
        true
    }

    fn finish_word_equation(
        &mut self,
        explicit: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.word_mut() else {
            return true;
        };
        let Some(draft) = tab.equation.draft() else {
            return true;
        };
        let input = draft.input.clone();
        let content = input.read(cx).content();
        let value = content.text();
        let existing = draft.target.is_some();
        let changed = draft.fraction.as_ref().map_or_else(
            || value.trim() != draft.initial.trim(),
            |fraction| fraction.changed(&content),
        );
        if !changed && (existing || !explicit) {
            self.dismiss_word_equation(w, cx);
            return true;
        }

        let saved = (|| -> Result<(), String> {
            if draft.revision != tab.session.rev() || draft.selection != tab.session.sel {
                return Err("The document changed while this equation was open.".into());
            }
            if tab.storage.read_only() {
                return Err("This document is read-only.".into());
            }
            let result = if let Some(pos) = &draft.target {
                let next = if let Some(fraction) = &draft.fraction {
                    if value.chars().count() > MAX_OPERAND_UNITS {
                        return Err("The fraction entry is too long.".into());
                    }
                    Some(fraction.math(&content))
                } else {
                    None
                };
                let linear = next
                    .as_ref()
                    .map_or_else(|| validate(value), |math| Ok(to_linear(&math.nodes)))?;
                let original = tab.session.sel.clone();
                tab.session.set_selection(Selection::caret(pos.clone()));
                let params = json!({ "linear": linear });
                let result = if let Some(math) = next {
                    tab.session
                        .run_prepared_edit("equation.set", &params, |session| {
                            fraction::write_math(session, pos, math.clone())
                        })
                } else {
                    tab.session.run("equation.set", &params)
                };
                if result.is_err() {
                    tab.session.set_selection(original);
                }
                result
            } else {
                let linear = validate(value)?;
                skaf_docs::insert_equation(&mut tab.session, &linear)
            };
            result.map(|_| ()).map_err(|error| error.to_string())
        })();

        if let Err(error) = saved {
            if let Some(draft) = tab.equation.draft_mut() {
                draft.validation = Validation::Rejected(error);
            }
            w.focus(&input.focus_handle(cx), cx);
            cx.notify();
            return false;
        }
        if let Some(caret) = tab
            .session
            .layout()
            .caret_on(&tab.session.sel.drag.end, tab.session.page_hint)
        {
            tab.viewport.view.page = caret.page;
            tab.session.page_hint = caret.page;
            tab.viewport.reveal = Some(stack::Reveal::Caret);
        }
        self.dismiss_word_equation(w, cx);
        w.notify_text_input_changed(self.focus());
        true
    }
}
impl<T: crate::Host> WordEquationOps for T {}

trait WordEquationLocal: crate::Host {
    fn start_word_equation(
        &mut self,
        pos: Option<Pos>,
        hit: Option<MathPos>,
        whole_operand: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.commit_word_equation(w, cx) {
            return;
        }
        self.end_word_input();
        let Some(tab) = self.word_mut() else { return };
        if tab.storage.read_only() {
            return;
        }
        let mut fraction = None;
        let initial = if let Some(at) = &pos {
            let Some(InlineObject::Equation { linear, math, .. }) = tab
                .session
                .doc
                .para_at(at)
                .and_then(|para| para.object_at(at.off))
            else {
                return;
            };
            fraction =
                hit.and_then(|hit| FractionDraft::new(math.clone(), linear, hit, whole_operand));
            if let Some(fraction) = &fraction {
                fraction.slot.content.text().to_string()
            } else if linear.is_empty() && !math.nodes.is_empty() {
                to_linear(&math.nodes)
            } else {
                linear.clone()
            }
        } else {
            tab.session.selected_text()
        };
        let at = pos.clone().unwrap_or_else(|| tab.session.sel.ordered().0);
        if tab
            .session
            .layout()
            .caret_on(&at, tab.session.page_hint)
            .is_none_or(|caret| caret.height <= 0.)
        {
            self.message(
                "Place the caret in horizontal text to edit an equation.",
                cx,
            );
            return;
        }
        let input = cx.new(|cx| InputState::new(w, cx).default_value(initial.clone()));
        let initial = input.read(cx).value().to_string();
        cx.subscribe_in(&input, w, |editor, input, event, w, cx| {
            let Some(draft) = editor.word_mut().and_then(|t| t.equation.draft_mut()) else {
                return;
            };
            if &draft.input != input {
                return;
            }
            match event {
                InputEvent::Change => {
                    if let Some(fraction) = &mut draft.fraction {
                        fraction.remember_input(input.read(cx));
                        draft.refresh_fraction(cx);
                    } else {
                        draft.changed = input.read(cx).value().trim() != draft.initial.trim();
                        draft.validation = Validation::Unchecked;
                    }
                }
                InputEvent::PressEnter { .. } => {
                    editor.finish_word_equation(true, w, cx);
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        let structured = fraction.is_some();
        if structured {
            cx.observe(&input, |editor, input, cx| {
                if let Some(draft) = editor.word_mut().and_then(|tab| tab.equation.draft_mut())
                    && draft.input == input
                    && let Some(fraction) = &mut draft.fraction
                {
                    fraction.remember_selection(input.read(cx));
                }
                cx.notify();
            })
            .detach();
        }
        let compact = crate::ui::compact_workspace(f32::from(w.viewport_size().width));
        let previous_panel = (tab.panel, tab.inspector, tab.inspector_scroll.clone());
        tab.inspector &= !compact;
        tab.panel = DocsPanel::Equation;
        tab.inspector_scroll = ScrollHandle::new();
        tab.session.math = None;
        tab.session.also_selected.clear();
        tab.equation = DraftState::Editing(EquationEditor {
            input: input.clone(),
            target: pos,
            selection: tab.session.sel.clone(),
            initial,
            revision: tab.session.rev(),
            page: tab.session.page_hint,
            previous_panel,
            validation: Validation::Unchecked,
            changed: false,
            preview: None,
            fraction,
        });
        w.focus(&input.focus_handle(cx), cx);
        if let Some(fraction) = tab
            .equation
            .draft()
            .and_then(|draft| draft.fraction.as_ref())
        {
            fraction.sync_input(&input, w, cx);
        } else {
            input.update(cx, |input, cx| input.select_all(w, cx));
        }
        tab.viewport.reveal = Some(stack::Reveal::Caret);
        cx.notify();
    }

    fn insert_word_equation_structure(
        &mut self,
        structure: Structure,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.word().and_then(|t| t.equation.draft()) else {
            return;
        };
        let input = draft.input.clone();
        input.update(cx, |input, cx| {
            let value = input.value();
            let range = input.selected_range();
            let selected = value[range.clone()].trim();
            let range = if selected.is_empty() {
                0..value.len()
            } else {
                range
            };
            let (part, slot) = structure.wrap(value[range.clone()].trim());
            let mut next = value.to_string();
            next.replace_range(range.clone(), &part);
            input.replace_all(next, w, cx);
            input.set_selected_range(range.start + slot.start..range.start + slot.end, cx);
        });
        w.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }
}
impl<T: crate::Host> WordEquationLocal for T {}

pub trait WordEquationExt: crate::Host {
    fn commit_word_equation(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.finish_word_equation(false, w, cx)
    }
}
impl<T: crate::Host> WordEquationExt for T {}

fn fraction_icon(side: usize, ink: Rgba, muted: Rgba) -> Div {
    let part = |index| {
        div()
            .w(px(10.))
            .h(px(5.))
            .squircle(px(1.5), if side == index { ink } else { muted.alpha(0.3) })
    };
    col()
        .items_center()
        .gap(px(2.))
        .child(part(0))
        .child(div().w(px(16.)).h(px(1.)).bg(ink))
        .child(part(1))
}

fn fraction_tools<Editor: crate::Host>(
    slot: &fraction::TextSlot,
    scroll: &ScrollHandle,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let accent = FileFormat::Docs.color(c);
    let operands = [
        ("word-edit-numerator", "Numerator"),
        ("word-edit-denominator", "Denominator"),
    ];
    let choices = operands.into_iter().enumerate().map(|(side, (id, label))| {
        let selected = side == slot.side();
        let hit = slot.operand(side);
        ::ui::action_button(
            id,
            label,
            cx.listener(move |editor, _, w, cx| {
                editor.select_word_fraction_slot(hit.clone(), true, w, cx);
            }),
        )
        .reveal_on_focus(scroll)
        .outline()
        .selected(selected)
        .w_full()
        .h(px(32.))
        .px(px(8.))
        .gap(px(8.))
        .justify_start()
        .font_weight(FontWeight::MEDIUM)
        .child(fraction_icon(
            side,
            if selected { accent } else { c.muted },
            c.muted,
        ))
        .child(label)
        .when(selected, |button| {
            button.child(::ui::spacer()).child(
                div()
                    .debug_selector(|| "word-fraction-selected".into())
                    .child(::ui::icon("check", 16.).text_color(accent)),
            )
        })
    });
    col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(c.muted)
                .child("Edit on the page. Press Tab to switch."),
        )
        .children(choices)
}

fn structure_buttons<Editor: crate::Host>(
    scroll: &ScrollHandle,
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    row()
        .gap(px(6.))
        .children(Structure::ALL.map(|(structure, id, label, _)| {
            ::ui::control(("word-equation-sidebar", structure as usize), label, c)
                .surface(c.soft, Some(c.line))
                .debug_selector(move || format!("{id}-sidebar"))
                .reveal_on_focus(scroll)
                .on_click(cx.listener(move |editor, _, w, cx| {
                    editor.insert_word_equation_structure(structure, w, cx);
                }))
                .flex_1()
                .min_w_0()
                .h(px(54.))
                .justify_center()
                .text_color(c.fg)
                .child(
                    col()
                        .items_center()
                        .gap(px(2.))
                        .line_height(px(14.))
                        .text_size(px(11.))
                        .child(div().h(px(26.)).flex().items_center().child(math_row(
                            &parse_linear(&structure.wrap("").0),
                            c,
                            0,
                        )))
                        .child(label),
                )
        }))
}

impl WordTab {
    pub(super) fn history_available(&self, redo: bool) -> bool {
        if let Some(fraction) = self
            .equation
            .draft()
            .and_then(|draft| draft.fraction.as_ref())
        {
            fraction.can_restore_history(redo)
        } else if redo {
            self.session.can_redo()
        } else {
            self.session.can_undo()
        }
    }

    pub(super) fn shown_equation(&self) -> Option<EquationPreview> {
        self.equation.draft()?.preview.clone()
    }

    pub(super) fn sync_equation_after_checkbox(
        &mut self,
        at: &Pos,
        old_end: usize,
        new_end: usize,
        old_revision: u64,
    ) {
        let Some(draft) = self
            .equation
            .draft_mut()
            .filter(|draft| draft.revision == old_revision)
        else {
            return;
        };
        if let Some(target) = &mut draft.target
            && target.story == at.story
            && target.path == at.path
            && target.off >= old_end
        {
            target.off = new_end + (target.off - old_end);
        }
        draft.revision = self.session.rev();
        draft.selection = self.session.sel.clone();
        draft.preview = None;
    }

    pub(super) fn equation_preview(
        &mut self,
        viewport: Size<Pixels>,
        cx: &App,
    ) -> Option<EquationPreview> {
        let draft = self.equation.draft_mut()?;
        if let Some(fraction) = &draft.fraction {
            let content = draft.input.read(cx).content();
            if let Some(preview) = &draft.preview
                && matches!(&preview.surface, EquationSurface::Fraction { content: shown, .. } if shown == &content)
            {
                return Some(preview.clone());
            }
            let at = draft.target.clone()?;
            let math = fraction.math(&content);
            let (doc, selection, layout) = self.session.preview_layout_with(|copy| {
                copy.set_selection(Selection::caret(at.clone()));
                fraction::write_math(copy, &at, math)
            })?;
            let equation = layout.equation_box(&at, draft.page)?;
            if self.viewport.view.page != equation.page {
                self.viewport.view.page = equation.page;
                self.viewport.reveal = Some(stack::Reveal::Caret);
            }
            let preview = EquationPreview {
                frame: Rc::new(WordPreview {
                    doc,
                    selection,
                    layout,
                }),
                at,
                inserted: false,
                surface: EquationSurface::Fraction { equation, content },
            };
            draft.preview = Some(preview.clone());
            return Some(preview);
        }
        let continuous_sheet = matches!(
            self.session.view.mode,
            skaf_docs::layout::ViewMode::Reflow(_)
        );
        let scale = self.viewport.stack.destination(
            viewport,
            self.viewport.view.zoom,
            self.viewport.rulers,
            continuous_sheet,
        );
        let invalid = draft.validation.message().is_some();
        if let Some(preview) = &draft.preview
            && let EquationSurface::Linear { field, .. } = preview.surface
            && field.scale == scale
            && field.invalid == invalid
        {
            return Some(preview.clone());
        }
        if draft.preview.is_some() && self.viewport.reveal.is_none() {
            self.viewport.reveal = Some(stack::Reveal::Caret);
        }
        let at = draft
            .target
            .clone()
            .unwrap_or_else(|| draft.selection.ordered().0);
        let inserted = draft.target.is_none();
        let source = self.session.layout();
        let caret = source.caret_on(&at, draft.page)?;
        let sheet = &source.pages[caret.page];
        let line = sheet
            .header
            .iter()
            .chain(&sheet.items)
            .chain(&sheet.footer)
            .find_map(|item| {
                let Placed::Lines {
                    story,
                    path,
                    para,
                    l0,
                    l1,
                    turn: TextDirection::Horizontal,
                    ..
                } = item
                else {
                    return None;
                };
                if *story != at.story || *path != at.path {
                    return None;
                }
                let index = para.line_of(at.off);
                (*l0..*l1)
                    .contains(&index)
                    .then(|| (&para.lines[index], &para.rp))
            })?;
        let page_frame = line.1.frame.as_ref().is_some_and(|frame| {
            frame.horizontal.anchor == "page"
                && frame.vertical.anchor == "page"
                && frame.extent.w.is_none()
        });
        let available = if page_frame {
            sheet.w
        } else {
            line.0.right - line.0.left
        };
        // Use the rest of a short line instead of leaving a sliver for the
        // first few characters of the document text following the editor.
        let width = if available * scale < 364. {
            available.max(1.)
        } else {
            300. / scale
        };
        let field = LinearField {
            scale,
            width: width * scale,
            invalid,
        };
        let height = field.height() / scale;
        let exact_spacing = matches!(
            line.1.line_spacing,
            LineSpacing::Physical { exact: true, .. }
        );
        // This transparent inline drawing exists only in the preview document. Native line
        // breaking and pagination reserve its entire frame, including room for the controls.
        let slot = InlineObject::Shape {
            kind: ShapeKind::Rectangle,
            w: width,
            h: height,
            fill: None,
            stroke: None,
            stroke_width: 0.,
            float: Default::default(),
            story: None,
            freeform: None,
            effects: Default::default(),
            extra: Default::default(),
        };
        let (doc, selection, layout) = self.session.preview_layout_with(|copy| {
            let para = copy.doc.para_mut(at.story, &at.path)?;
            // The temporary editor is often wider than the equation. Keep
            // the controls on paper without changing the saved position.
            if page_frame && let Some(frame) = &mut para.props.frame {
                frame.horizontal.offset = frame.horizontal.offset.min((sheet.w - width).max(0.));
                frame.vertical.offset = frame.vertical.offset.min((sheet.h - height).max(0.05));
            }
            if inserted {
                let props = para.props_at(at.off).clone();
                para.insert_object(at.off, slot, &props)?;
            } else {
                let Some(object @ InlineObject::Equation { .. }) = para.object_at_mut(at.off)
                else {
                    return Err(skaf_docs::CmdError::Disabled("The equation moved.".into()));
                };
                let alignment = match object {
                    InlineObject::Equation {
                        display: true,
                        math,
                        ..
                    } => Some(match math.jc {
                        MathJc::Center | MathJc::CenterGroup => Align::Center,
                        MathJc::Left => Align::Left,
                        MathJc::Right => Align::Right,
                    }),
                    _ => None,
                };
                *object = slot;
                if let Some(alignment) = alignment.filter(|_| para.text.trim() == "\u{fffc}") {
                    para.props.align = Some(alignment);
                }
            }
            if exact_spacing {
                para.props.line_spacing = Some(LineSpacing::minimum(height));
            }
            para.touch();
            copy.set_selection(Selection::caret(at.clone()));
            Ok(serde_json::Value::Null)
        })?;
        let slot = layout.object(&at, caret.page)?;
        self.viewport.view.page = slot.page;
        let preview = EquationPreview {
            frame: Rc::new(WordPreview {
                doc,
                selection,
                layout,
            }),
            at,
            inserted,
            surface: EquationSurface::Linear { slot, field },
        };
        draft.preview = Some(preview.clone());
        Some(preview)
    }

    pub(super) fn equation_tools<Editor: crate::Host>(
        &self,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Div {
        let controls = crate::ui::section_list().text_size(px(13.));
        if let Some(fraction) = self
            .equation
            .draft()
            .and_then(|draft| draft.fraction.as_ref())
        {
            return controls.child(self.property_group(
                "word-equation-operands",
                "Fraction",
                fraction_tools(&fraction.slot, &self.inspector_scroll, c, cx),
                cx,
            ));
        }
        let mono = &cx.theme().mono_font_family;
        let syntax = col()
            .gap(px(6.))
            .children(Structure::ALL.map(|(_, _, label, example)| {
                row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .text_color(c.muted)
                    .child(label)
                    .child(
                        div()
                            .squircle_frame(px(4.), c.soft, c.line)
                            .px(px(6.))
                            .py(px(2.))
                            .font_family(mono.clone())
                            .text_size(px(12.))
                            .text_color(c.fg)
                            .child(example),
                    )
            }));
        controls
            .child(self.property_group(
                "word-equation-structures",
                "Structures",
                structure_buttons(&self.inspector_scroll, c, cx),
                cx,
            ))
            .child(self.property_group("word-equation-syntax", "Linear syntax", syntax, cx))
    }

    pub(super) fn fraction_footer<Editor: crate::Host>(
        &self,
        c: Colors,
        cx: &Context<Editor>,
    ) -> Option<Div> {
        let draft = self.equation.draft()?;
        draft.fraction.as_ref()?;
        Some(
            col()
                .flex_none()
                .px(px(15.))
                .py(px(10.))
                .gap(px(6.))
                .text_size(px(13.))
                .when_some(
                    draft.validation.message().map(str::to_owned),
                    |footer, error| {
                        footer.child(div().text_size(px(12.)).text_color(c.danger).child(error))
                    },
                )
                .child(
                    row()
                        .justify_end()
                        .gap(px(6.))
                        .child(
                            ::ui::action_button(
                                "word-fraction-cancel",
                                "Cancel equation",
                                cx.listener(|editor, _, w, cx| {
                                    editor.dismiss_word_equation(w, cx);
                                }),
                            )
                            .outline()
                            .labeled("", "Cancel"),
                        )
                        .child(
                            ::ui::action_button(
                                "word-fraction-apply",
                                "Apply equation",
                                cx.listener(|editor, _, w, cx| {
                                    editor.finish_word_equation(true, w, cx);
                                }),
                            )
                            .primary()
                            .labeled("", "Done")
                            .min_w(px(72.)),
                        ),
                ),
        )
    }

    pub(super) fn equation_field<Editor: crate::Host>(
        &self,
        preview: &EquationPreview,
        w: &Window,
        cx: &Context<Editor>,
    ) -> Option<Stateful<Div>> {
        let draft = self.equation.draft()?;
        let (slot, field) = match &preview.surface {
            EquationSurface::Linear { slot, field } => (slot, *field),
            EquationSurface::Fraction { equation, .. } => {
                return fraction::field(
                    draft,
                    draft.fraction.as_ref()?,
                    equation,
                    self.viewport.stack.scale,
                    w,
                    cx,
                );
            }
        };
        let rect = slot.rect;
        let scale = self.viewport.stack.scale;
        let width = px(rect.w * scale);
        let height = px(rect.h * scale);
        let paper = Colors::new(false);
        let accent = FileFormat::Docs.color(paper);
        let focused = w.is_window_active() && draft.input.read(cx).has_selection_focus(w, cx);
        let edge = if draft.validation.message().is_some() {
            paper.danger
        } else if focused {
            accent
        } else {
            paper.line
        };
        let unit = (scale / field.scale).min(1.);
        let row_height = px(30. * unit);
        let gap = px(4. * unit);
        let button_width = row_height.min(((width - gap * 5.) / 2.).max(px(0.)));
        let mut primary = paper;
        primary.hover = accent.blend(rgb(0).alpha(0.12));
        primary.line = accent.blend(rgb(0).alpha(0.22));
        let actions = row()
            .flex_none()
            .gap(gap)
            .child(
                ::ui::control("word-equation-cancel", "Cancel equation", paper)
                    .debug_selector(|| "word-equation-cancel".into())
                    .w(button_width)
                    .h(row_height)
                    .justify_center()
                    .text_color(paper.muted)
                    .tooltip(|_, cx| ::ui::tooltip("Cancel equation (Esc)", cx))
                    .on_click(cx.listener(|editor, _, w, cx| {
                        editor.dismiss_word_equation(w, cx);
                    }))
                    .child(::ui::icon("x", 16. * unit)),
            )
            .child(
                ::ui::control("word-equation-done", "Apply equation", primary)
                    .debug_selector(|| "word-equation-done".into())
                    .surface(accent, None)
                    .w(button_width)
                    .h(row_height)
                    .justify_center()
                    .tooltip(|_, cx| ::ui::tooltip("Apply equation (Enter)", cx))
                    .on_click(cx.listener(|editor, _, w, cx| {
                        editor.finish_word_equation(true, w, cx);
                    }))
                    .child(::ui::icon("check", 18. * unit).text_color(paper.bg)),
            );
        let input = div()
            .relative()
            .min_w_0()
            .when(field.stacked(), |input| input.w_full())
            .when(!field.stacked(), |input| input.flex_1())
            .debug_selector(|| "word-equation-input".into())
            // Paper stays white in dark mode. Keep the hint on the paper palette
            // and use a shorter math symbol when the word would be clipped.
            .when(draft.input.read(cx).value().is_empty(), |input| {
                input.child(
                    row()
                        .absolute()
                        .inset_0()
                        .pl(px(6. * unit))
                        .text_size(px(14. * unit))
                        .text_color(paper.muted)
                        .child(if field.width >= 96. {
                            "Equation"
                        } else {
                            "ƒx"
                        }),
                )
            })
            .child(input_height(
                Input::new(&draft.input)
                    .appearance(false)
                    .aria_label("Equation")
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(14. * unit))
                    .text_color(paper.fg)
                    .px(px(6. * unit)),
                row_height,
            ))
            .child(equation_caret(draft.input.clone(), accent));
        Some(
            col()
                .id("word-equation-editor")
                .debug_selector(|| "word-equation-editor".into())
                .absolute()
                .left(px(rect.x * scale))
                .top(px(rect.y * scale))
                .w(width)
                .h(height)
                .justify_center()
                .gap(gap)
                .px(gap)
                .overflow_hidden()
                .text_color(paper.fg)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|editor, event: &KeyDownEvent, w, cx| {
                    if event.keystroke.key == "escape" {
                        editor.dismiss_word_equation(w, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    col()
                        .relative()
                        .flex_none()
                        .squircle_frame(px(11. * unit), paper.bg, edge)
                        .p(px(3. * unit))
                        .gap(gap)
                        .debug_selector(|| "word-equation-frame".into())
                        .when(focused, |frame| {
                            frame.child(
                                ::ui::surface::outline(
                                    px(13. * unit),
                                    px(2. * unit),
                                    edge.alpha(0.15),
                                )
                                .inset(px(-3. * unit)),
                            )
                        })
                        .child(
                            row()
                                .gap(gap)
                                .when(field.stacked(), |line| line.flex_col().items_end())
                                .child(input)
                                .when(!field.stacked(), |line| {
                                    line.child(div().w(px(1.)).h(px(18. * unit)).bg(paper.line))
                                })
                                .child(actions),
                        )
                        .child(field.shortcuts(unit, paper, cx))
                        .when_some(
                            draft.validation.message().map(str::to_owned),
                            |form, error| {
                                form.child(
                                    div()
                                        .debug_selector(|| "word-equation-error".into())
                                        .line_height(px(16. * unit))
                                        .text_size(px(11. * unit))
                                        .text_color(paper.danger)
                                        .child(error),
                                )
                            },
                        ),
                ),
        )
    }
}

fn equation_caret(input: Entity<InputState>, color: Rgba) -> impl IntoElement {
    // The page stays white in every theme. Paint the input's own caret geometry in
    // the page accent so it remains legible and visible throughout the edit.
    gpui::canvas(
        |_, _, _| (),
        move |_, _, w, cx| {
            let input = input.read(cx);
            if w.is_window_active()
                && input.has_selection_focus(w, cx)
                && input.selected_range().is_empty()
                && let Some(geometry) = input.prepaint_caret_geometry()
            {
                w.with_content_mask(
                    Some(ContentMask {
                        bounds: geometry.input_bounds(),
                    }),
                    |w| w.paint_quad(fill(geometry.cursor_bounds(), color)),
                );
            }
        },
    )
    .absolute()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::{MNode, Structure, parse_linear, validate};

    #[test]
    fn templates_create_native_math_structures() {
        let (value, slot) = Structure::Fraction.wrap("α+β");
        assert_eq!(&value[slot], "b");
        assert!(matches!(
            parse_linear(&value).as_slice(),
            [MNode::Frac { .. }]
        ));

        let (value, slot) = Structure::Power.wrap("α");
        assert_eq!(&value[slot], "2");
        assert!(matches!(
            parse_linear(&value).as_slice(),
            [MNode::Script { .. }]
        ));

        let (value, slot) = Structure::Root.wrap("αβ");
        assert_eq!(&value[slot], "αβ");
        assert!(matches!(
            parse_linear(&value).as_slice(),
            [MNode::Rad { .. }]
        ));
    }

    #[test]
    fn draft_accepts_ascii_radical_and_keeps_incomplete_drafts_open() {
        assert_eq!(validate("sqrt(α)").as_deref(), Ok("√(α)"));
        assert_eq!(validate("asqrt(α)").as_deref(), Ok("asqrt(α)"));
        for incomplete in ["", "x/", "(a+b", "x^"] {
            assert!(validate(incomplete).is_err());
        }
    }
}
