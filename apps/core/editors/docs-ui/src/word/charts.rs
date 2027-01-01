//! Insert and edit Word charts through the document session.
use super::*;
use ::ui::{Button, action_button, field, input_height};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use serde_json::{Value, json};
use skaf_docs::doc::{
    chart::{ChartSpec, ChartType, LegendPos},
    graphic::{Graphic, GraphicKind},
    para::InlineObject,
};

pub(crate) mod data;
pub(crate) mod previews;
pub(crate) mod worksheet;

#[derive(Clone, Copy)]
struct ChartPreset {
    kind: ChartType,
    three_d: bool,
}

impl ChartPreset {
    fn id(self) -> &'static str {
        if self.three_d
            && let Some(id) = self.kind.id_3d()
        {
            return id;
        }
        self.kind.id()
    }

    fn label(self) -> &'static str {
        if self.three_d
            && let Some(label) = self.kind.label_3d()
        {
            return label;
        }
        self.kind.label()
    }
}

#[derive(Default)]
pub(super) struct ChartState {
    selection: Option<ChartSelection>,
}

struct ChartSelection {
    pos: Pos,
    model: Arc<ChartSpec>,
    title: Entity<InputState>,
    title_edit: TitleGesture,
    legend_position: LegendPos,
}

enum TitleGesture {
    Idle,
    Editing(TitleEdit),
}

impl TitleGesture {
    fn current(&self, session: &WordSession) -> Option<&TitleEdit> {
        match self {
            Self::Editing(edit)
                if edit.revision == session.rev()
                    && session.dirty
                    && session.undo_mark() == edit.mark + 1
                    && session.undo_depth() > 0 =>
            {
                Some(edit)
            }
            _ => None,
        }
    }
}

struct TitleEdit {
    mark: u64,
    revision: u64,
    original: String,
}

impl WordTab {
    pub(super) fn selected_word_chart(&self) -> Option<&Graphic> {
        chart_selection(&self.session).map(|(_, graphic)| graphic)
    }

    pub(super) fn retarget_chart_inputs(&mut self) {
        if self.session.also_selected.is_empty()
            && let Some((pos, graphic)) = chart_selection(&self.session)
            && let Some(selection) = &mut self.charts.selection
            && graphic
                .chart
                .as_ref()
                .is_some_and(|model| Arc::ptr_eq(model, &selection.model))
        {
            selection.pos = pos;
        }
    }

    pub(super) fn retarget_chart_style<Editor: crate::Host>(
        &mut self,
        command: &str,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        if let Some((pos, graphic)) = chart_selection(&self.session)
            && let Some(model) = &graphic.chart
            && let Some(state) = &mut self.charts.selection
            && state.pos == pos
            && !Arc::ptr_eq(&state.model, model)
            && state.model.categories == model.categories
            && state.model.series.len() == model.series.len()
            && state
                .model
                .series
                .iter()
                .zip(&model.series)
                .all(|(before, after)| before.name == after.name && before.values == after.values)
        {
            // Replacing the active input here moves the caret and trims a space
            // before the next word can be typed.
            if command != "chart.title" {
                state.title_edit = TitleGesture::Idle;
            }
            if command != "chart.title" && state.model.title != model.title {
                state.title.update(cx, |input, cx| {
                    input.set_value(model.title.clone().unwrap_or_default(), w, cx)
                });
            }
            if let Some(pos) = model.legend {
                state.legend_position = pos;
            }
            state.model = model.clone();
        }
    }

    fn chart_target(&self, at: &Pos, expected: &Arc<ChartSpec>) -> bool {
        self.inspector
            && self.panel == DocsPanel::Picture
            && self.session.also_selected.is_empty()
            && chart_selection(&self.session).is_some_and(|(pos, graphic)| {
                &pos == at
                    && graphic
                        .chart
                        .as_ref()
                        .is_some_and(|model| Arc::ptr_eq(model, expected))
            })
    }
}

fn chart_selection(session: &WordSession) -> Option<(Pos, &Graphic)> {
    let (pos, obj) = skaf_docs::object_selection(session)?;
    match obj {
        InlineObject::Graphic { graphic, .. } if graphic.kind == GraphicKind::Chart => {
            Some((pos, graphic))
        }
        _ => None,
    }
}

#[derive(Clone)]
struct ChartTarget {
    tab: Option<WordId>,
    pos: Pos,
    model: Arc<ChartSpec>,
}

impl ChartSelection {
    fn target(&self, tab: Option<WordId>) -> ChartTarget {
        ChartTarget {
            tab,
            pos: self.pos.clone(),
            model: self.model.clone(),
        }
    }
}

impl ChartTarget {
    fn is_current<Editor: crate::Host>(&self, editor: &Editor) -> bool {
        editor.active_word() == self.tab
            && editor
                .word()
                .is_some_and(|tab| tab.chart_target(&self.pos, &self.model))
    }
}

pub(in crate::word) trait WordChartsExt: crate::Host {
    fn sync_word_chart_inputs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let tab_id = self.active_word();
        let Some(tab) = self.word_mut() else { return };
        let selected = tab
            .session
            .also_selected
            .is_empty()
            .then(|| chart_selection(&tab.session))
            .flatten()
            .and_then(|(pos, graphic)| Some((pos, graphic.chart.clone()?)));
        let Some((pos, model)) = selected else {
            tab.charts.selection = None;
            return;
        };
        if tab
            .charts
            .selection
            .as_ref()
            .is_some_and(|state| state.pos == pos && Arc::ptr_eq(&state.model, &model))
        {
            return;
        }
        let title = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Chart title")
                .validate(|text, _| text.chars().count() <= skaf_docs::doc::chart::MAX_TEXT)
                .default_value(model.title.as_deref().unwrap_or_default().to_owned())
        });
        cx.subscribe_in(&title, w, move |editor, input, event, w, cx| {
            if editor.active_word() != tab_id {
                return;
            }
            let Some(selection) = editor
                .word()
                .and_then(|tab| tab.charts.selection.as_ref())
                .filter(|selection| selection.title == *input)
            else {
                return;
            };
            let target = selection.target(tab_id);
            if !target.is_current(editor) {
                return;
            }
            match event {
                InputEvent::Change
                    if !editor.has_dialog() && input.focus_handle(cx).is_focused(w) =>
                {
                    editor.apply_chart_title(&target, w, cx);
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    if let Some(selection) = editor
                        .word_mut()
                        .and_then(|tab| tab.charts.selection.as_mut())
                    {
                        selection.title_edit = TitleGesture::Idle;
                        let committed = target.model.title.as_deref().unwrap_or_default();
                        if input.read(cx).value().as_str() != committed {
                            input.update(cx, |field, cx| {
                                field.set_value(committed.to_owned(), w, cx)
                            });
                        }
                    }
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        w.focus(editor.focus(), cx);
                    }
                }
                _ => {}
            }
        })
        .detach();
        tab.charts.selection = Some(ChartSelection {
            legend_position: model.legend.unwrap_or(LegendPos::Bottom),
            pos,
            model,
            title,
            title_edit: TitleGesture::Idle,
        });
    }

    fn word_chart_panel(&self, cx: &Context<Self>) -> Div {
        let Some(tab) = self.word() else { return div() };
        let colors = self.colors();
        crate::ui::section_list()
            .text_size(px(13.))
            .child(tab.property_group(
                "word-insert-chart-2d-section",
                "2D charts",
                self.word_chart_gallery(&ChartType::ALL, false, tab, colors, cx),
                cx,
            ))
            .child(tab.property_group(
                "word-insert-chart-3d-section",
                "3D charts",
                self.word_chart_gallery(&ChartType::THREE_D, true, tab, colors, cx),
                cx,
            ))
    }

    fn word_chart_data(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let c = self.colors();
        let panel = col().gap(px(6.));
        let Some(selection) = &tab.charts.selection else {
            return panel.child(label(
                "Skaf preserves this imported chart. Its data and design are read-only.",
                c,
            ));
        };
        let target = selection.target(self.active_word());
        let model = &selection.model;
        let rows = model.categories.len();
        let series = model.series.len();
        panel
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(c.muted)
                            .child(format!(
                                "{rows} {} × {series} series",
                                if rows == 1 { "row" } else { "rows" }
                            )),
                    )
                    .child(
                        action_button(
                            "word-chart-edit-data",
                            "Edit data",
                            cx.listener(move |editor, _, w, cx| {
                                if target.is_current(editor)
                                    && editor.word_command_enabled("chart.editData")
                                {
                                    editor.open_chart_worksheet(w, cx);
                                }
                            }),
                        )
                        .enabled(tab.command_enabled("chart.editData"))
                        .outline()
                        .labeled("table", "Edit data"),
                    ),
            )
            .when(model.kind.is_round() && series > 1, |panel| {
                panel.child(label(
                    "Only the first series is plotted. The others stay in the worksheet.",
                    c,
                ))
            })
            .when(
                model.kind == ChartType::Scatter && data::first_text_x(&model.categories).is_some(),
                |panel| {
                    panel.child(label(
                        "The X axis uses row numbers because some categories contain text.",
                        c,
                    ))
                },
            )
            .when(
                tab.selected_word_chart()
                    .is_some_and(|g| g.source.is_some()),
                |panel| {
                    panel.child(label(
                        "The embedded Excel workbook keeps its original range and chart design.",
                        c,
                    ))
                },
            )
    }

    fn word_chart_style(&self, tab: &WordTab, cx: &Context<Self>) -> Option<Div> {
        let selection = tab.charts.selection.as_ref()?;
        if tab.selected_word_chart()?.source.is_some() {
            return None;
        }
        let target = selection.target(self.active_word());
        let model = &selection.model;
        let c = self.colors();
        let labels_target = target.clone();
        let legend_target = target.clone();
        let restore_legend = selection.legend_position.id();
        let legend = ::ui::Checkbox::new(
            "word-chart-show-legend",
            "Legend",
            model.legend.is_some(),
            cx.listener(move |editor, on: &bool, w, cx| {
                if legend_target.is_current(editor) && editor.word_command_enabled("chart.legend") {
                    let pos = if *on { restore_legend } else { "none" };
                    editor.run_word("chart.legend", json!({"pos":pos}), w, cx);
                }
            }),
        )
        .enabled(tab.command_enabled("chart.legend"))
        .h(px(32.));
        let labels = ::ui::Checkbox::new(
            "word-chart-data-labels",
            "Data labels",
            model.data_labels,
            cx.listener(move |editor, on: &bool, w, cx| {
                if labels_target.is_current(editor)
                    && editor.word_command_enabled("chart.dataLabels")
                {
                    editor.run_word("chart.dataLabels", json!({"on":on}), w, cx);
                }
            }),
        )
        .enabled(tab.command_enabled("chart.dataLabels"))
        .h(px(32.))
        .w_full();

        let chart_type = Choice::Type(ChartPreset {
            kind: model.kind,
            three_d: model.three_d,
        });
        Some(
            col()
                .gap(px(4.))
                .child(label("Type", c))
                .child(choice(
                    chart_type,
                    tab.command_enabled("chart.type"),
                    &target,
                    cx,
                ))
                .when(tab.command_enabled("chart.colors"), |panel| {
                    panel.child(palettes(
                        &target,
                        &tab.session.doc.settings.theme_colors,
                        c,
                        cx,
                    ))
                })
                .child(
                    row().child(label("Title", c).w(px(54.)).flex_none()).child(
                        div().flex_1().min_w_0().child(
                            field(&selection.title, false, |input| {
                                input_height(
                                    input
                                        .aria_label("Chart title")
                                        .disabled(!tab.command_enabled("chart.title"))
                                        .text_size(px(13.)),
                                    px(32.),
                                )
                            })
                            .debug_selector(|| "word-chart-title".into()),
                        ),
                    ),
                )
                .child(
                    row()
                        .gap(px(6.))
                        .child(div().w(px(92.)).flex_none().child(legend))
                        .when_some(model.legend, |line, pos| {
                            line.child(choice(
                                Choice::Legend(pos),
                                tab.command_enabled("chart.legend"),
                                &target,
                                cx,
                            ))
                        }),
                )
                .child(labels),
        )
    }
}
impl<T: crate::Host> WordChartsExt for T {}

trait WordChartsLocal: crate::Host {
    fn word_chart_gallery(
        &self,
        kinds: &[ChartType],
        three_d: bool,
        tab: &WordTab,
        colors: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let enabled = tab.command_enabled("insert.chart");
        let tab_id = self.active_word();
        col().gap(px(4.)).children(kinds.chunks(3).map(|kinds| {
            row()
                .gap(px(4.))
                .children(kinds.iter().copied().map(|kind| {
                    let preset = ChartPreset { kind, three_d };
                    let id = format!("word-insert-chart-{}", preset.id());
                    let label = preset.label();
                    let tile_label = label.strip_prefix("3D ").unwrap_or(label);
                    action_button(
                        SharedString::from(id),
                        label,
                        cx.listener(move |editor, _, w, cx| {
                            editor.insert_word_chart(tab_id, preset, w, cx);
                        }),
                    )
                    .enabled(enabled)
                    .outline()
                    .tip(label)
                    .reveal_on_focus(&tab.inspector_scroll)
                    .flex_1()
                    .min_w_0()
                    .h(px(64.))
                    .px(px(3.))
                    .child(
                        col()
                            .w_full()
                            .items_center()
                            .gap(px(3.))
                            .child(previews::preview(kind, three_d, colors))
                            .child(
                                div()
                                    .w_full()
                                    .h(px(26.))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .text_center()
                                    .text_size(px(11.))
                                    .line_height(px(13.))
                                    .children(
                                        tile_label.split_whitespace().map(|word| div().child(word)),
                                    ),
                            ),
                    )
                }))
                .children((kinds.len()..3).map(|_| div().flex_1().min_w_0()))
        }))
    }

    fn insert_word_chart(
        &mut self,
        tab_id: Option<WordId>,
        preset: ChartPreset,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.word() else { return };
        if self.active_word() != tab_id
            || tab.panel != DocsPanel::Chart
            || !tab.inspector
            || !tab.command_enabled("insert.chart")
        {
            return;
        }
        let revision = tab.session.rev();
        self.run_word(
            "insert.chart",
            json!({"type": preset.id(), "title": "Chart Title"}),
            w,
            cx,
        );
        if !self.word().is_some_and(|tab| tab.session.rev() != revision) {
            return;
        }
        self.open_chart_worksheet(w, cx);
    }

    fn apply_chart_title(&mut self, target: &ChartTarget, w: &mut Window, cx: &mut Context<Self>) {
        if !target.is_current(self) || !self.word_command_enabled("chart.title") {
            return;
        }
        let Some(tab) = self.word() else { return };
        let Some(selection) = &tab.charts.selection else {
            return;
        };
        let title = skaf_docs::doc::chart::clean_text(selection.title.read(cx).value().as_str());
        if title == target.model.title.as_deref().unwrap_or_default() {
            return;
        }
        let revision = tab.session.rev();
        let previous = selection.title_edit.current(&tab.session);
        // Only unwind our own uninterrupted gesture. Returning to the original
        // text should not leave an invisible step in the document's undo stack.
        if let Some(edit) = previous
            && title == edit.original
        {
            let mark = edit.mark;
            if let Some(tab) = self.word_mut() {
                tab.session.revert_since(mark);
                tab.retarget_chart_style("chart.title", w, cx);
                if let Some(selection) = &mut tab.charts.selection {
                    selection.title_edit = TitleGesture::Idle;
                }
                w.notify_text_input_changed(self.focus());
                cx.notify();
            }
            return;
        }
        let mark = previous.map_or_else(|| tab.session.undo_mark(), |edit| edit.mark);
        let original = previous.map_or_else(
            || target.model.title.clone().unwrap_or_default(),
            |edit| edit.original.clone(),
        );
        self.apply_word("chart.title", json!({"text": title}), false, w, cx);
        if let Some(tab) = self.word_mut()
            && tab.session.rev() != revision
            && let Some(selection) = &mut tab.charts.selection
        {
            tab.session.merge_undo_since(mark);
            selection.title_edit = TitleGesture::Editing(TitleEdit {
                mark,
                revision: tab.session.rev(),
                original,
            });
        }
    }
}
impl<T: crate::Host> WordChartsLocal for T {}

pub(super) const PALETTES: [(&str, [u32; 5]); 4] = [
    (
        "Blue and orange",
        [0x336ce1, 0xf28b54, 0x23a490, 0x945acc, 0xd5aa41],
    ),
    (
        "Teal and gold",
        [0x14776d, 0x67c3a4, 0xd4b74e, 0xed8851, 0x8a68dc],
    ),
    (
        "Violet and pink",
        [0x764bca, 0xd372a4, 0xf1ae49, 0x59aacf, 0x267866],
    ),
    ("Slate", [0x29384f, 0x75879e, 0xbac6d2, 0x3d678d, 0xa58060]),
];

fn palettes<Editor: crate::Host>(
    target: &ChartTarget,
    theme: &[skaf_docs::doc::props::Rgb],
    c: Colors,
    cx: &Context<Editor>,
) -> Div {
    let scheme = font_color::theme_row(theme, 0);
    let theme_colors = std::array::from_fn(|i| scheme[4 + i]);
    let palettes = std::iter::once(("Document theme", theme_colors, None)).chain(
        PALETTES
            .into_iter()
            .enumerate()
            .map(|(i, (name, palette))| (name, palette.map(font_color::unpack), Some(i))),
    );
    row()
        .gap(px(6.))
        .child(label("Colors", c).w(px(54.)).flex_none())
        .child(row().flex_1().min_w_0().gap(px(4.)).children(palettes.map(
            |(name, palette, index)| {
                let active = !target.model.series.is_empty()
                    && target
                        .model
                        .series
                        .iter()
                        .zip(palette.iter().cycle())
                        .all(|(series, &color)| series.fill == index.map(|_| color));
                let target = target.clone();
                let id = index.map_or_else(
                    || "word-chart-theme".into(),
                    |i| format!("word-chart-palette-{i}"),
                );
                let tip = if active && index.is_some() {
                    "Restore theme colors"
                } else {
                    name
                };
                action_button(
                    SharedString::from(id),
                    name,
                    cx.listener(move |editor, _, w, cx| {
                        if target.is_current(editor) && editor.word_command_enabled("chart.colors")
                        {
                            let colors = if active || index.is_none() {
                                Vec::new()
                            } else {
                                palette.map(|color| color.hex()).to_vec()
                            };
                            editor.run_word("chart.colors", json!({"colors":colors}), w, cx);
                        }
                    }),
                )
                .tip(tip)
                .selected(active)
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .p(px(4.))
                .when(active, |button| {
                    button.child(::ui::surface::outline(::ui::surface::CONTROL, px(1.), c.fg))
                })
                .child(
                    row()
                        .w_full()
                        .h(px(18.))
                        .rounded_sm()
                        .overflow_hidden()
                        .children(
                            palette
                                .into_iter()
                                .map(|color| div().flex_1().h_full().bg(font_color::ink(color))),
                        ),
                )
            },
        )))
}

#[derive(Clone, Copy)]
enum Choice {
    Type(ChartPreset),
    Legend(LegendPos),
}

impl Choice {
    fn value(self) -> &'static str {
        match self {
            Self::Type(preset) => preset.id(),
            Self::Legend(pos) => pos.id(),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Type(preset) => preset.label(),
            Self::Legend(LegendPos::Top) => "Top",
            Self::Legend(LegendPos::Right) => "Right",
            Self::Legend(LegendPos::Bottom) => "Bottom",
            Self::Legend(LegendPos::Left) => "Left",
        }
    }

    fn content(self, c: Colors, trigger: bool) -> Div {
        row()
            .gap(px(6.))
            .flex_1()
            .min_w_0()
            .map(|row| match self {
                Self::Type(preset) => row.child(
                    div()
                        .flex_none()
                        .debug_selector(|| {
                            format!(
                                "word-chart-{}-{}",
                                if trigger { "current" } else { "option" },
                                preset.id()
                            )
                        })
                        .child(previews::icon(preset, c)),
                ),
                Self::Legend(_) => row,
            })
            .child(div().min_w_0().truncate().child(self.label()))
    }
}

fn label(title: &'static str, c: Colors) -> Div {
    div().text_size(px(12.)).text_color(c.muted).child(title)
}

fn choice<Editor: crate::Host>(
    current: Choice,
    enabled: bool,
    target: &ChartTarget,
    cx: &Context<Editor>,
) -> Div {
    let (id, title, command, key, options) = match current {
        Choice::Type(_) => (
            "word-chart-type",
            "Chart type",
            "chart.type",
            "type",
            ChartType::ALL
                .into_iter()
                .map(|kind| ChartPreset {
                    kind,
                    three_d: false,
                })
                .chain(ChartType::THREE_D.into_iter().map(|kind| ChartPreset {
                    kind,
                    three_d: true,
                }))
                .map(Choice::Type)
                .collect::<Vec<_>>(),
        ),
        Choice::Legend(_) => (
            "word-chart-legend",
            "Legend position",
            "chart.legend",
            "pos",
            [
                LegendPos::Top,
                LegendPos::Right,
                LegendPos::Bottom,
                LegendPos::Left,
            ]
            .into_iter()
            .map(Choice::Legend)
            .collect(),
        ),
    };
    let c = ::ui::palette(cx);
    let weak = cx.weak_entity();
    let target = target.clone();
    div()
        .min_w_0()
        .map(|slot| match current {
            Choice::Type(_) => slot.w_full(),
            Choice::Legend(_) => slot.flex_1(),
        })
        .child(
            Button::new(id, format!("{title}, {}", current.label()))
                .outline()
                .enabled(enabled)
                .tip(current.label())
                .justify_between()
                .gap(px(4.))
                .w_full()
                .h(px(32.))
                .px(px(8.))
                .child(current.content(c, true))
                .child(icon("chevron-down", 12.))
                .choice_menu(move |menu, w, _| {
                    let menu = menu.accessibility_label(title);
                    let menu = if matches!(current, Choice::Type(_)) {
                        menu.scrollable(true)
                            .max_h(w.viewport_size().height - px(24.))
                    } else {
                        menu
                    };
                    options
                        .iter()
                        .enumerate()
                        .fold(menu, |menu, (index, &option)| {
                            let menu = if index == ChartType::ALL.len() {
                                menu.separator()
                            } else {
                                menu
                            };
                            let value = option.value();
                            let checked = current.value() == value;
                            let weak = weak.clone();
                            let target = target.clone();
                            menu.item(
                                PopupMenuItem::element(move |_, _| option.content(c, false))
                                    .accessibility_label(option.label())
                                    .checked(checked)
                                    .on_click(move |_, w, cx| {
                                        let _ = weak.update(cx, |editor, cx| {
                                            if !checked
                                                && target.is_current(editor)
                                                && editor.word_command_enabled(command)
                                            {
                                                editor.run_word(
                                                    command,
                                                    json!({key: value}),
                                                    w,
                                                    cx,
                                                );
                                            }
                                        });
                                    }),
                            )
                        })
                }),
        )
}

/// Insert next to the selected text, retaining the original selection for undo.
pub(super) fn run_chart_insert(
    session: &mut WordSession,
    params: &Value,
) -> Result<Value, skaf_docs::CmdError> {
    const COMMAND: &str = "insert.chart";
    let run = session
        .registry
        .get(COMMAND)
        .ok_or_else(|| skaf_docs::CmdError::Unknown(COMMAND.to_owned()))?
        .run;
    if !params.get("type").is_some_and(|kind| !kind.is_null()) && params.get("data").is_none() {
        return session.run(COMMAND, params);
    }
    session.run_prepared_edit(COMMAND, params, |session| {
        session.sel = skaf_docs::Selection::caret(session.sel.ordered().1);
        run(session, params)
    })
}

#[cfg(test)]
mod tests {
    use super::{WordSession, chart_selection, json, run_chart_insert};
    use skaf_docs::{
        Selection,
        doc::{Document, StoryRef},
    };

    #[test]
    fn word_chart_insert_preserves_selected_text_and_undo_restores_selection() {
        let mut session = WordSession::new(Document::from_text("Keep this text"));
        let start = session.doc.start_of(StoryRef::Body);
        let end = session.doc.end_of(StoryRef::Body);
        let selected = Selection::new(end, start);
        session.set_selection(selected.clone());
        run_chart_insert(&mut session, &json!({"type":"column"})).unwrap();
        assert!(
            session
                .doc
                .plain_text(StoryRef::Body)
                .contains("Keep this text")
        );
        assert!(chart_selection(&session).is_some());
        session.run("edit.undo", &json!({})).unwrap();
        assert_eq!(session.sel, selected);
        assert!(chart_selection(&session).is_none());
    }

    #[test]
    fn word_chart_gallery_round_trips_all_types_with_editable_data() -> anyhow::Result<()> {
        use skaf_docs::{
            Storage,
            doc::{chart::ChartType, para::InlineObject},
        };
        let dir = tempfile::tempdir()?;
        for kind in ChartType::ALL {
            let mut session = WordSession::new(Document::new());
            run_chart_insert(&mut session, &json!({"type":kind.id(),"title":"Visits"}))?;
            session.run(
                "chart.editData",
                &json!({"categories":["1","2"],"series":[{"name":"Count","values":[41,73]}]}),
            )?;
            session.run("chart.dataLabels", &json!({"on":true}))?;
            let path = dir.path().join(format!("{}.docx", kind.id()));
            Storage::default().save(&path, &session.doc, true)?;
            let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
            let Some(InlineObject::Graphic { graphic, .. }) = doc
                .para_at(&doc.start_of(StoryRef::Body))
                .and_then(|p| p.object_at(0))
            else {
                panic!("missing {kind:?} chart")
            };
            let chart = graphic
                .chart
                .as_ref()
                .unwrap_or_else(|| panic!("{kind:?} no longer editable"));
            assert_eq!(chart.kind, kind);
            assert_eq!(chart.title.as_deref(), Some("Visits"));
            assert_eq!(chart.series[0].values, [Some(41.), Some(73.)]);
            assert!(chart.data_labels);
        }
        Ok(())
    }

    #[test]
    fn word_chart_insert_restores_selection_when_the_chart_type_is_invalid() {
        let mut session = WordSession::new(Document::from_text("Keep this text"));
        let selected = Selection::new(
            session.doc.start_of(StoryRef::Body),
            session.doc.end_of(StoryRef::Body),
        );
        session.set_selection(selected.clone());
        assert!(run_chart_insert(&mut session, &json!({"type":"invalid"})).is_err());
        assert_eq!(session.sel, selected);
        assert_eq!(session.doc.plain_text(StoryRef::Body), "Keep this text");
    }
}
