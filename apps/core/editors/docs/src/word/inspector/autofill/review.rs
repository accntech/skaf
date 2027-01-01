//! Search, selection and preview controls for the current Autofill source.
use super::*;
use gpui_component::{input::Undo, live_region::LiveRegion};
use std::{ops::Range, time::Instant};

const ROW_HEIGHT: Pixels = px(42.);
const SEARCH_HEIGHT: Pixels = px(26.);

struct OutgoingRows {
    top: Pixels,
    rows: Vec<usize>,
}

#[derive(Default)]
enum ResultsMotion {
    #[default]
    Steady,
    Crossfade {
        started: Instant,
        previous: Option<OutgoingRows>,
    },
}

struct ResultsFrame<'a> {
    incoming: f32,
    outgoing: f32,
    previous: Option<&'a OutgoingRows>,
}

#[derive(Default)]
pub(super) struct Review {
    search: Option<Entity<InputState>>,
    pub(super) index: Vec<String>,
    query: String,
    matches: Vec<usize>,
    visible: Vec<usize>,
    selected_only: bool,
    matching_selected: usize,
    undo: Vec<(usize, bool)>,
    filter_focus: Option<[FocusHandle; 2]>,
    compact_focus: Option<FocusHandle>,
    row_focus: Option<(usize, bool, FocusHandle)>,
    scroll: UniformListScrollHandle,
    motion: ResultsMotion,
}

pub(super) fn index_rows(source: &mail::MergeState) -> Vec<String> {
    source.rows.iter().map(|row| fold(&row.join(" "))).collect()
}

fn fold(value: &str) -> String {
    nucleo_matcher::chars::graphemes(value)
        .map(nucleo_matcher::chars::normalize)
        .flat_map(char::to_lowercase)
        .collect()
}

impl Review {
    fn filter(&mut self, query: String, included: &[bool], cx: &App) {
        self.query = fold(query.trim());
        let terms: Vec<_> = self.query.split_whitespace().collect();
        self.matches = self
            .index
            .iter()
            .enumerate()
            .filter_map(|(index, row)| terms.iter().all(|term| row.contains(term)).then_some(index))
            .collect();
        self.update_visible(included, cx);
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(0.)));
    }

    fn update_visible(&mut self, included: &[bool], cx: &App) {
        let selected_only = self.selected_only;
        let rows = self
            .matches
            .iter()
            .copied()
            .filter(|&index| !selected_only || included[index]);
        if self.visible.iter().copied().ne(rows.clone()) {
            let scroll = self.scroll.0.borrow();
            let offset = -scroll.base_handle.offset().y;
            let height = scroll
                .last_item_size
                .map_or(px(0.), |size| size.item.height);
            let first = ((offset / ROW_HEIGHT).floor().max(0.) as usize).min(self.visible.len());
            let shown = if height > px(0.) {
                (height / ROW_HEIGHT).ceil() as usize + 1
            } else {
                0
            };
            let end = (first + shown).min(self.visible.len());
            // Retain only the rows that were on screen. The live list can switch immediately.
            self.motion = ResultsMotion::Crossfade {
                started: cx.background_executor().now(),
                previous: (first < end).then(|| OutgoingRows {
                    top: ROW_HEIGHT * first - offset,
                    rows: self.visible[first..end].to_vec(),
                }),
            };
            self.visible.clear();
            self.visible.extend(rows);
        }
        self.matching_selected = self
            .matches
            .iter()
            .filter(|&&index| included[index])
            .count();
    }

    fn sample_results(&self, w: &Window, cx: &App) -> ResultsFrame<'_> {
        let steady = ResultsFrame {
            incoming: 1.,
            outgoing: 0.,
            previous: None,
        };
        let ResultsMotion::Crossfade { started, previous } = &self.motion else {
            return steady;
        };
        if cx.reduce_motion() {
            return steady;
        }
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(*started)
            .as_secs_f32();
        let incoming = ::ui::motion::ease_out((elapsed / 0.160).min(1.));
        let outgoing = 1. - ::ui::motion::ease_out((elapsed / 0.110).min(1.));
        if incoming < 1. {
            w.request_animation_frame();
        }
        ResultsFrame {
            incoming,
            outgoing,
            previous: previous.as_ref().filter(|_| outgoing > 0.),
        }
    }

    fn focus_filter(&self, w: &mut Window, cx: &mut App) {
        if let Some(focus) = &self.filter_focus {
            focus[usize::from(self.selected_only)].focus(w, cx);
        }
    }

    fn focus_row(&mut self, position: usize, checkbox: bool, w: &mut Window, cx: &mut App) {
        let Some(&row) = self.visible.get(position) else {
            return;
        };
        let focus = cx.focus_handle();
        self.scroll
            .scroll_to_item(position, ScrollStrategy::Nearest);
        focus.focus(w, cx);
        self.row_focus = Some((row, checkbox, focus));
    }

    fn row_control_focus(
        &self,
        row: usize,
        checkbox: bool,
        w: &mut Window,
        cx: &mut App,
    ) -> FocusHandle {
        if let Some((index, control, focus)) = &self.row_focus
            && *index == row
            && *control == checkbox
        {
            return focus.clone();
        }
        let id = if checkbox {
            "word-autofill-include"
        } else {
            "word-autofill-row"
        };
        ::ui::surface::focus_handle((id, row).into(), w, cx)
    }
}

#[derive(Clone, Copy)]
enum SelectionScope {
    All,
    Matches,
    Incomplete,
}

impl Autofill {
    pub(in crate::word) fn reviewing_rows(&self) -> bool {
        self.step == Step::Preview
    }

    pub(in crate::word) fn compact_document(&self) -> bool {
        self.reviewing_rows() && matches!(self.preview.layout, ReviewLayout::Document)
    }

    pub(in crate::word) fn review_needs_scroll(&self, height: Pixels, compact: bool) -> bool {
        self.reviewing_rows() && height < px(if compact { 650. } else { 460. })
    }

    pub(in crate::word) fn preview_status(&self) -> Option<String> {
        let values = self.source.as_ref()?.rows.get(self.row)?;
        let (name, _) = row_summary(values, self.row);
        let included = if self.included[self.row] {
            "Included"
        } else {
            "Excluded"
        };
        let outside = if !self.review.query.is_empty()
            && self.review.matches.binary_search(&self.row).is_err()
        {
            " · Outside search"
        } else {
            ""
        };
        Some(format!("{name} · {included}{outside}"))
    }

    fn change_selection(&mut self, scope: SelectionScope, include: bool, cx: &App) {
        if self.busy() {
            return;
        }
        let mut undo = Vec::new();
        let mut matching = self.review.matches.iter().copied().peekable();
        for (index, checked) in self.included.iter_mut().enumerate() {
            let in_scope = match scope {
                SelectionScope::All => true,
                SelectionScope::Matches => matching.next_if_eq(&index).is_some(),
                SelectionScope::Incomplete => self.missing.get(index).copied().unwrap_or(false),
            };
            if in_scope && *checked != include {
                undo.push((index, *checked));
                *checked = include;
            }
        }
        if !undo.is_empty() {
            self.review.undo = undo;
            self.review.update_visible(&self.included, cx);
        }
    }

    fn undo_selection(&mut self, cx: &App) {
        if self.busy() {
            return;
        }
        for (index, checked) in self.review.undo.drain(..) {
            self.included[index] = checked;
        }
        self.review.update_visible(&self.included, cx);
    }
}

fn formatted_count(count: usize) -> String {
    let digits = count.to_string();
    let mut result = String::new();
    for (index, digit) in digits.bytes().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(',');
        }
        result.push(char::from(digit));
    }
    result
}

fn count_label(count: usize, word: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {word}{plural}", formatted_count(count))
}

pub(in crate::word) trait WordInspectorAutofillReviewExt: crate::Host {
    fn prepare_autofill_review(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_word() else {
            return;
        };
        let Some(tab) = self.word() else { return };
        if tab.autofill.review.search.is_some() || tab.autofill.source.is_none() {
            return;
        }
        let input = cx.new(|cx| InputState::new(w, cx).placeholder("Search rows"));
        cx.subscribe(&input, move |editor, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(tab) = editor.words_mut().tabs.get_mut(&id)
                && tab.autofill.review.search.as_ref() == Some(&input)
            {
                let query = input.read(cx).value().to_string();
                let state = &mut tab.autofill;
                state.review.filter(query, &state.included, cx);
                cx.notify();
            }
        })
        .detach();
        let Some(tab) = self.words_mut().tabs.get_mut(&id) else {
            return;
        };
        let state = &mut tab.autofill;
        state.review.filter(String::new(), &state.included, cx);
        state.review.compact_focus = Some(cx.focus_handle());
        state.review.filter_focus = Some([cx.focus_handle(), cx.focus_handle()]);
        state.review.search = Some(input);
    }

    fn autofill_review(
        &self,
        tab: &WordTab,
        c: Colors,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &tab.autofill;
        let review = &state.review;
        let Some(search) = &review.search else {
            return div();
        };
        let selected = state.selected_count();
        let visible = review.visible.len();
        let motion = review.sample_results(w, cx);
        let searching = !review.query.is_empty();
        let choice = |id, label, selected_only| {
            let button = action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    editor.change_autofill_view(selected_only, false, w, cx);
                }),
            )
            .enabled(!state.busy())
            .px(px(5.))
            .child(label);
            if let Some(focus) = &review.filter_focus {
                button.track_focus(&focus[usize::from(selected_only)])
            } else {
                button
            }
        };
        let filter_tabs = ::ui::tabs::segmented(
            (
                "word-autofill-row-filter",
                self.active_word().map_or(0, |id| id.0),
            ),
            "Rows to show",
            usize::from(review.selected_only),
            [
                choice("word-autofill-all-rows", "All rows", false),
                choice("word-autofill-selected", "Selected", true),
            ],
            c,
            w,
            cx,
        )
        .w(px(136.));
        let summary = count_label(visible, if searching { "result" } else { "row" });
        let search_field = field(search, false, |input| {
            input_height(
                input
                    .aria_label("Search all spreadsheet columns")
                    .text_size(::ui::SEARCH_TEXT_SIZE)
                    .prefix(::ui::icon("search", 14.).text_color(c.muted))
                    .cleanable(true),
                SEARCH_HEIGHT,
            )
        })
        .flex_none()
        .debug_selector(|| "word-autofill-search".into());
        let filter_bar = row()
            .flex_none()
            .flex_wrap()
            .justify_between()
            .gap(px(4.))
            .px(px(6.))
            .child(filter_tabs)
            .child(
                div()
                    .debug_selector(|| "word-autofill-result-count".into())
                    .child(
                        LiveRegion::new("word-autofill-count-status", summary)
                            .text_size(px(12.))
                            .text_color(c.muted),
                    ),
            );
        let toolbar = col()
            .flex_none()
            .pt(px(2.))
            .pb(px(6.))
            .border_b_1()
            .border_color(c.line)
            .debug_selector(|| "word-autofill-list-toolbar".into())
            .child(search_field)
            .child(filter_bar)
            .when(
                review.selected_only && searching && selected > 0,
                |toolbar| {
                    let label = format!("Show all {} selected", formatted_count(selected));
                    toolbar.child(
                        row().justify_end().px(px(6.)).pt(px(3.)).child(
                            action_button(
                                "word-autofill-show-all-selected",
                                label.clone(),
                                cx.listener(|editor, _, w, cx| {
                                    editor.change_autofill_view(true, true, w, cx)
                                }),
                            )
                            .enabled(!state.busy())
                            .h(px(25.))
                            .px(px(4.))
                            .text_size(px(11.))
                            .child(label),
                        ),
                    )
                },
            );
        col()
            .flex_1()
            .min_h_0()
            .gap(px(7.))
            .px(px(6.))
            .pb(px(8.))
            .when(!state.busy() && !review.undo.is_empty(), |panel| {
                panel.on_action(cx.listener(|editor, _: &Undo, w, cx| {
                    if let Some(tab) = editor.word_mut()
                        && !tab.autofill.busy()
                        && !tab.autofill.review.undo.is_empty()
                        && !tab
                            .autofill
                            .review
                            .search
                            .as_ref()
                            .is_some_and(|search| search.read(cx).has_selection_focus(w, cx))
                    {
                        tab.autofill.undo_selection(cx);
                        cx.notify();
                    } else {
                        cx.propagate();
                    }
                }))
            })
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Preview and select"),
            )
            .children(self.autofill_incomplete_warning(tab, c, cx))
            .child(
                framed_card(c.bg, c.line)
                    .min_h_0()
                    .when_else(
                        visible > 0 || motion.outgoing > 0.,
                        |card| card.flex_1(),
                        |card| card.flex_none(),
                    )
                    .debug_selector(|| "word-autofill-selection-card".into())
                    .child(toolbar)
                    .children(self.autofill_bulk_actions(tab, c, cx))
                    .child(self.autofill_results(tab, c, motion, cx)),
            )
    }

    fn autofill_output_scope(&self, tab: &WordTab, c: Colors) -> Div {
        let selected = tab.autofill.selected_count();
        let outside = selected.saturating_sub(tab.autofill.review.matching_selected);
        let total = if matches!(tab.autofill.work, Work::SavingPdfs) {
            "Saving PDFs…".into()
        } else if tab.autofill.busy() {
            "Preparing print…".into()
        } else {
            format!("{} selected", formatted_count(selected))
        };
        col()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.))
                    .child(LiveRegion::new("word-autofill-print-count", total)),
            )
            .when(outside > 0, |scope| {
                scope.child(detail(
                    c,
                    format!("{} outside this search", formatted_count(outside)),
                ))
            })
            .when(
                tab.autofill.review_revision != Some(tab.session.rev()),
                |scope| scope.child(detail(c, "Preview a row to update the batch.")),
            )
    }

    fn autofill_compact_preview_control(tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        row()
            .flex_none()
            .min_w_0()
            .justify_between()
            .gap(px(6.))
            .px(px(14.))
            .h(px(34.))
            .border_t_1()
            .border_color(c.line)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(c.muted)
                    .text_size(px(11.))
                    .child(if tab.showing_autofill_preview() {
                        tab.autofill.preview_status().unwrap_or_default()
                    } else {
                        "Template".into()
                    }),
            )
            .children(Self::autofill_compact_document_button(tab, cx))
    }

    fn autofill_compact_document_button(tab: &WordTab, cx: &Context<Self>) -> Option<Button> {
        let showing = tab.autofill.compact_document();
        let focus = tab.autofill.review.compact_focus.as_ref()?;
        let return_focus = focus.clone();
        let (id, label) = if showing {
            ("word-autofill-back-to-rows", "Back to rows")
        } else {
            ("word-autofill-view-document", "View document")
        };
        Some(
            action_button(
                id,
                label,
                cx.listener(move |editor, _, w, cx| {
                    if let Some(tab) = editor.word_mut() {
                        tab.autofill.preview.set_document_only(!showing);
                        return_focus.focus(w, cx);
                        cx.notify();
                    }
                }),
            )
            .track_focus(focus)
            .outline()
            .h(px(26.))
            .px(px(6.))
            .text_size(px(11.))
            .child(label),
        )
    }
}
impl<T: crate::Host> WordInspectorAutofillReviewExt for T {}

trait WordInspectorAutofillReviewLocal: crate::Host {
    fn change_autofill_view(
        &mut self,
        selected_only: bool,
        clear_query: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word_mut() else { return };
        let state = &mut tab.autofill;
        let review = &mut state.review;
        review.selected_only = selected_only;
        if clear_query {
            if let Some(input) = &review.search {
                input.update(cx, |input, cx| input.set_value("", w, cx));
            }
            review.filter(String::new(), &state.included, cx);
        } else {
            review.update_visible(&state.included, cx);
            review
                .scroll
                .0
                .borrow()
                .base_handle
                .set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    fn autofill_bulk_actions(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Option<Div> {
        let state = &tab.autofill;
        let review = &state.review;
        let selected = state.selected_count();
        let visible = review.visible.len();
        let searching = !review.query.is_empty();
        let bulk_check = !review.selected_only && visible > 0;
        let remove_matches = review.selected_only && searching && visible > 0;
        if !bulk_check && !remove_matches && selected == 0 {
            return None;
        }

        Some(
            row()
                .flex_none()
                .flex_wrap()
                .justify_between()
                .when(!bulk_check && !remove_matches, |bar| bar.justify_end())
                .gap(px(4.))
                .px(px(8.))
                .py(px(3.))
                .border_b_1()
                .border_color(c.line)
                .when(bulk_check, |bar| {
                    let checked = review.matching_selected == visible;
                    let scope = count_label(visible, if searching { "result" } else { "row" });
                    let label = if checked {
                        format!("All {scope} selected")
                    } else {
                        format!("Select all {scope}")
                    };
                    bar.child(
                        ::ui::Checkbox::named(
                            "word-autofill-select-all",
                            label,
                            checked,
                            cx.listener(|editor, checked, _, cx| {
                                if let Some(tab) = editor.word_mut() {
                                    tab.autofill.change_selection(
                                        SelectionScope::Matches,
                                        *checked,
                                        cx,
                                    );
                                    cx.notify();
                                }
                            }),
                        )
                        .enabled(!state.busy())
                        .mixed(review.matching_selected > 0 && !checked)
                        .h(px(24.))
                        .text_size(px(12.)),
                    )
                })
                .when(remove_matches, |bar| {
                    let label = format!("Remove {}", count_label(visible, "matching row"));
                    bar.child(
                        action_button(
                            "word-autofill-remove-matches",
                            label.clone(),
                            cx.listener(|editor, _, w, cx| {
                                if let Some(tab) = editor.word_mut() {
                                    let state = &mut tab.autofill;
                                    state.change_selection(SelectionScope::Matches, false, cx);
                                    state.review.focus_filter(w, cx);
                                    cx.notify();
                                }
                            }),
                        )
                        .enabled(!state.busy())
                        .h(px(24.))
                        .px(px(4.))
                        .text_size(px(12.))
                        .child(label),
                    )
                })
                .when(selected > 0, |bar| {
                    let label = if searching {
                        format!("Clear all {} selected", formatted_count(selected))
                    } else {
                        "Clear selection".into()
                    };
                    bar.child(
                        action_button(
                            "word-autofill-clear-selection",
                            format!("Clear all {}", count_label(selected, "selected row")),
                            cx.listener(|editor, _, w, cx| {
                                if let Some(tab) = editor.word_mut() {
                                    let state = &mut tab.autofill;
                                    state.change_selection(SelectionScope::All, false, cx);
                                    state.review.focus_filter(w, cx);
                                    cx.notify();
                                }
                            }),
                        )
                        .enabled(!state.busy())
                        .h(px(24.))
                        .px(px(4.))
                        .text_size(px(11.))
                        .child(label),
                    )
                }),
        )
    }

    fn autofill_results(
        &self,
        tab: &WordTab,
        c: Colors,
        ResultsFrame {
            incoming,
            outgoing,
            previous,
        }: ResultsFrame<'_>,
        cx: &Context<Self>,
    ) -> Div {
        let review = &tab.autofill.review;
        let results = self
            .autofill_live_results(tab, c, cx)
            .opacity(0.18 + 0.82 * incoming);
        col()
            .relative()
            .min_h_0()
            .overflow_hidden()
            .when_else(
                !review.visible.is_empty() || outgoing > 0.,
                |list| list.flex_1(),
                |list| list.flex_none(),
            )
            .when_some(
                previous.zip(tab.autofill.source.as_ref()),
                |list, (previous, source)| {
                    list.child(
                        col()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(previous.top)
                            .opacity(outgoing * 0.75)
                            .debug_selector(|| "word-autofill-outgoing-results".into())
                            .children(previous.rows.iter().filter_map(|&index| {
                                let (name, secondary) = row_summary(source.rows.get(index)?, index);
                                let included = *tab.autofill.included.get(index)?;
                                Some(
                                    row()
                                        .h(ROW_HEIGHT)
                                        .flex_none()
                                        .gap(px(5.))
                                        .px(px(8.))
                                        .border_b_1()
                                        .border_color(c.line)
                                        .child(
                                            row()
                                                .flex_none()
                                                .w(px(23.))
                                                .justify_center()
                                                .child(::ui::inspector::toggle_mark(included, c)),
                                        )
                                        .child(
                                            col()
                                                .flex_1()
                                                .min_w_0()
                                                .px(px(3.))
                                                .justify_center()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(12.5))
                                                        .child(name),
                                                )
                                                .children(secondary.map(|text| {
                                                    div()
                                                        .truncate()
                                                        .text_size(px(11.))
                                                        .text_color(c.muted)
                                                        .child(text)
                                                })),
                                        ),
                                )
                            })),
                    )
                },
            )
            .child(results)
    }

    fn autofill_live_results(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let review = &tab.autofill.review;
        let count = review.visible.len();
        if count == 0 {
            let message = if review.query.is_empty() {
                "No rows selected."
            } else if review.selected_only {
                "No selected rows match this search."
            } else {
                "No rows match this search."
            };
            return div()
                .flex_none()
                .p(px(8.))
                .child(detail(c, message))
                .debug_selector(|| "word-autofill-empty-results".into());
        }
        let Some(id) = self.active_word() else {
            return div();
        };
        let list = gpui::uniform_list(
            ("word-autofill-results", id.0),
            count,
            cx.processor(move |editor, visible: Range<usize>, w, cx| {
                let Some(tab) = editor.word().filter(|_| editor.active_word() == Some(id)) else {
                    return Vec::new();
                };
                visible
                    .filter_map(|position| {
                        let index = *tab.autofill.review.visible.get(position)?;
                        Some(editor.autofill_result(tab, position, index, editor.colors(), w, cx))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&review.scroll)
        .size_full();
        let scroll = &review.scroll.0.borrow().base_handle;
        col().flex_1().min_h_0().child(
            col()
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .id("word-autofill-results")
                .debug_selector(|| "word-autofill-results".into())
                .role(Role::List)
                .aria_label("Spreadsheet rows")
                .child(::ui::smooth_scroll_with(list, scroll))
                .child(Scrollbar::vertical(scroll).mode(ScrollbarMode::Hover)),
        )
    }

    fn autofill_result(
        &self,
        tab: &WordTab,
        position: usize,
        index: usize,
        c: Colors,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &tab.autofill;
        let Some(source) = state.source.as_ref() else {
            return div();
        };
        let Some(row_data) = source.rows.get(index) else {
            return div();
        };
        let Some(&included) = state.included.get(index) else {
            return div();
        };
        let (name, id) = row_summary(row_data, index);
        let current = state.row == index && tab.showing_autofill_preview();
        let missing = state.review_revision == Some(tab.session.rev())
            && state.missing.get(index) == Some(&true);
        let checkbox_focus = state.review.row_control_focus(index, true, w, cx);
        let preview_focus = state.review.row_control_focus(index, false, w, cx);
        let keyboard_focus = checkbox_focus.clone();
        let checkbox_label = id.as_ref().map_or_else(
            || format!("Include {name}"),
            |id| format!("Include {name}, {id}"),
        );
        let preview_label = format!("{} {name}", if current { "Viewing" } else { "Preview" });
        let subtitle = if missing {
            missing_field_name(tab, source, index)
                .map_or_else(|| "Missing value".into(), |name| format!("Missing {name}"))
        } else {
            id.unwrap_or_default()
        };
        row()
            .h(ROW_HEIGHT)
            .w_full()
            .gap(px(5.))
            .px(px(8.))
            .relative()
            .when(position + 1 < state.review.visible.len(), |row| {
                row.border_b_1().border_color(c.line)
            })
            .when(current, |row| {
                row.bg(c
                    .bg
                    .blend(c.button_primary.alpha(if c.dark { 0.16 } else { 0.08 })))
                    .child(
                        div()
                            .absolute()
                            .top(px(4.))
                            .bottom(px(4.))
                            .left_0()
                            .w(px(2.))
                            .rounded_full()
                            .bg(c.button_primary),
                    )
            })
            .on_key_down(cx.listener(move |editor, event: &KeyDownEvent, w, cx| {
                let delta = match event.keystroke.key.as_str() {
                    "up" => -1,
                    "down" => 1,
                    "pageup" => -7,
                    "pagedown" => 7,
                    "home" => isize::MIN,
                    "end" => isize::MAX,
                    _ => return,
                };
                let Some(tab) = editor.word_mut() else { return };
                let review = &mut tab.autofill.review;
                let target = position
                    .saturating_add_signed(delta)
                    .min(review.visible.len().saturating_sub(1));
                review.focus_row(target, keyboard_focus.is_focused(w), w, cx);
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                ::ui::Checkbox::named(
                    ("word-autofill-include", index),
                    checkbox_label,
                    included,
                    cx.listener(move |editor, checked, w, cx| {
                        if let Some(tab) = editor.word_mut() {
                            let state = &mut tab.autofill;
                            state.included[index] = *checked;
                            state.review.undo.retain(|(row, _)| *row != index);
                            state.review.update_visible(&state.included, cx);
                            if state.review.selected_only && !checked {
                                let next =
                                    position.min(state.review.visible.len().saturating_sub(1));
                                if !state.review.visible.is_empty() {
                                    state.review.focus_row(next, true, w, cx);
                                } else if let Some(search) = &state.review.search {
                                    search.update(cx, |input, cx| input.focus(w, cx));
                                }
                            }
                            cx.notify();
                        }
                    }),
                )
                .indicator_only()
                .enabled(!state.busy())
                .track_focus(&checkbox_focus)
                .w(px(23.))
                .h(px(27.))
                .justify_center(),
            )
            .child(
                action_button(
                    ("word-autofill-row", index),
                    preview_label,
                    cx.listener(move |editor, _, _, cx| editor.preview_autofill_row(index, cx)),
                )
                .plain()
                .track_focus(&preview_focus)
                .enabled(!state.busy())
                .flex_1()
                .min_w_0()
                .h_full()
                .px(px(3.))
                .justify_start()
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .justify_center()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(if current {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .child(name),
                        )
                        .when(!subtitle.is_empty(), |cell| {
                            cell.child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(if missing { warning_color(c) } else { c.muted })
                                    .child(subtitle),
                            )
                        }),
                ),
            )
            .when(current, |row| {
                row.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(c.button_primary)
                        .bg(c.button_primary.alpha(if c.dark { 0.22 } else { 0.14 }))
                        .rounded_full()
                        .px(px(6.))
                        .child("Viewing"),
                )
            })
    }

    fn autofill_incomplete_warning(
        &self,
        tab: &WordTab,
        c: Colors,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let state = &tab.autofill;
        if state.review_revision != Some(tab.session.rev()) {
            return None;
        }
        let index = state.first_incomplete()?;
        let count = state.incomplete_count();
        let message = if count == 1 {
            "1 selected row is missing a value".into()
        } else {
            format!("{count} selected rows are missing values")
        };
        Some(
            framed_card(c.soft, c.line)
                .flex_none()
                .gap(px(4.))
                .p(px(7.))
                .child(detail(c, message).text_color(warning_color(c)))
                .child(
                    row()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(
                            action_button(
                                "word-autofill-missing",
                                "Preview first incomplete row",
                                cx.listener(move |editor, _, _, cx| {
                                    editor.preview_autofill_row(index, cx)
                                }),
                            )
                            .outline()
                            .h(px(25.))
                            .px(px(6.))
                            .child(format!("View row {}", index + 1)),
                        )
                        .child(
                            action_button(
                                "word-autofill-exclude-incomplete",
                                "Exclude incomplete rows",
                                cx.listener(|editor, _, _, cx| {
                                    if let Some(tab) = editor.word_mut() {
                                        tab.autofill.change_selection(
                                            SelectionScope::Incomplete,
                                            false,
                                            cx,
                                        );
                                        cx.notify();
                                    }
                                }),
                            )
                            .outline()
                            .h(px(25.))
                            .px(px(6.))
                            .child("Exclude incomplete"),
                        ),
                ),
        )
    }
}
impl<T: crate::Host> WordInspectorAutofillReviewLocal for T {}
