//! Column presets and a draft for custom page columns.

use super::*;
use skaf_docs::{MAX_COLUMN_GAP, MAX_COLUMNS, MIN_COLUMN_WIDTH, doc::section::Columns};

const COMMAND: &str = "layout.columns";

struct Measure {
    input: Entity<InputState>,
    original: f32,
    shown: String,
}

impl Measure {
    fn new<Editor: crate::Host>(
        original: f32,
        session: &WordSession,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let shown = session.units().number(original, '.');
        let input = cx.new(|cx| InputState::new(w, cx).default_value(shown.clone()));
        cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        Self {
            input,
            original,
            shown,
        }
    }

    fn value(&self, session: &WordSession, cx: &App) -> Option<f32> {
        let text = self.input.read(cx).value();
        if text.trim() == self.shown {
            Some(self.original)
        } else {
            skaf_docs::parse_measure(&text, session.units())
        }
    }

    fn control(
        &self,
        label: String,
        unit: &str,
        min: f32,
        max: f32,
        session: &WordSession,
    ) -> impl IntoElement {
        let point = session.units().pt_per_unit();
        ::ui::NumberControl::new(&self.input, label, unit.to_owned())
            .range(
                f64::from(min / point),
                f64::from(max / point),
                if point >= 12. { 0.1 } else { 1. },
            )
            .fallback(f64::from(self.original / point))
            .build()
    }
}

pub(super) struct ColumnDraft {
    count: u32,
    equal: bool,
    separator: bool,
    gap: Measure,
    rows: Vec<(Measure, Option<Measure>)>,
}

impl ColumnDraft {
    fn new<Editor: crate::Host>(
        sec: &SectionProps,
        session: &WordSession,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) -> Self {
        let columns = &sec.columns;
        let count = columns.count.clamp(1, MAX_COLUMNS);
        let mut draft = Self {
            count,
            equal: columns.widths.len() != count as usize || count == 1,
            separator: columns.separator,
            gap: Measure::new(columns.space, session, w, cx),
            rows: Vec::new(),
        };
        if !draft.equal {
            draft.set_rows(columns.widths.iter().copied(), session, w, cx);
        }
        draft
    }

    fn set_rows<Editor: crate::Host>(
        &mut self,
        values: impl IntoIterator<Item = (f32, f32)>,
        session: &WordSession,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        self.rows = values
            .into_iter()
            .enumerate()
            .map(|(i, (width, gap))| {
                (
                    Measure::new(width, session, w, cx),
                    (i + 1 < self.count as usize).then(|| Measure::new(gap, session, w, cx)),
                )
            })
            .collect();
    }

    fn reset_rows<Editor: crate::Host>(
        &mut self,
        room: f32,
        session: &WordSession,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        let gap = self.gap.value(session, cx).unwrap_or_default().clamp(
            0.,
            MAX_COLUMN_GAP.min(
                ((room - MIN_COLUMN_WIDTH * self.count as f32) / (self.count - 1).max(1) as f32)
                    .max(0.),
            ),
        );
        let width =
            ((room - gap * (self.count - 1) as f32) / self.count as f32).max(MIN_COLUMN_WIDTH);
        self.set_rows(
            std::iter::repeat_n((width, gap), self.count as usize),
            session,
            w,
            cx,
        );
    }

    fn values(&self, room: f32, session: &WordSession, cx: &App) -> Result<Columns, &'static str> {
        let count = self.count;
        if count == 1 {
            return Ok(Columns::default());
        }
        let read = |field: &Measure, min, max| {
            field.value(session, cx).filter(|v| (min..=max).contains(v))
        };
        let too_wide = "The columns and spacing must fit within the text area.";
        let gap_error = "Enter a spacing from 0 to 300 points.";
        let mut columns = Columns {
            count,
            separator: self.separator,
            ..Columns::default()
        };
        if self.equal {
            columns.space = read(&self.gap, 0., MAX_COLUMN_GAP).ok_or(gap_error)?;
            if MIN_COLUMN_WIDTH * count as f32 + columns.space * (count - 1) as f32 > room + 0.001 {
                return Err(too_wide);
            }
        } else {
            for (width, gap) in &self.rows {
                let width = read(width, MIN_COLUMN_WIDTH, f32::MAX)
                    .ok_or("Enter a width of at least 18 points for each column.")?;
                let gap = gap
                    .as_ref()
                    .map_or(Some(0.), |field| read(field, 0., MAX_COLUMN_GAP))
                    .ok_or(gap_error)?;
                columns.widths.push((width, gap));
            }
            if columns
                .widths
                .iter()
                .map(|(width, gap)| width + gap)
                .sum::<f32>()
                > room + 0.05
            {
                return Err(too_wide);
            }
            columns.space = columns.widths[0].1;
        }
        Ok(columns)
    }
}

impl MarginFields {
    fn column_room(&self, tab: &WordTab) -> f32 {
        tab.session.doc.sections()[self.sections.clone()]
            .iter()
            .map(|(_, section)| section.text_width())
            .fold(f32::INFINITY, f32::min)
    }
}

pub(in crate::word) trait WordInspectorPageSetupColumnsExt: crate::Host {
    fn column_controls(
        &self,
        tab: &WordTab,
        fields: &MarginFields,
        unit: &'static str,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let sections = tab.session.doc.sections();
        let index = if tab.fields.page_setup.scope == Scope::Page {
            *fields.sections.start()
        } else {
            skaf_docs::section_index_of_focus(&tab.session)
        };
        let sec = sections[index].1;
        let room = fields.column_room(tab);
        let base = col().px(px(6.)).gap(px(8.));
        let enabled = tab.command_enabled(COMMAND);
        if let Draft::Editing(draft) = &tab.fields.page_setup.columns {
            return base.child(self.custom_columns(tab, sec, draft, room, unit, c, cx));
        }
        let mixed = sections[fields.sections.clone()].iter().any(|(_, target)| {
            target.columns != sec.columns && (target.columns.count > 1 || sec.columns.count > 1)
        });
        let active = (!mixed).then(|| skaf_docs::columns_preset(sec)).flatten();
        let mut title = if mixed { "Mixed" } else { "Custom" };
        let choices = column_presets()
            .into_iter()
            .map(|(key, label, args)| {
                let selected = active == Some(key);
                if selected {
                    title = label;
                }
                (label.to_owned(), column_params(tab, args), selected)
            })
            .collect();
        let preset = self.word_choice(
            "word-layout-column-preset",
            "Column preset",
            title.to_owned(),
            COMMAND,
            choices,
            cx,
        );
        let section = sec.clone();
        let customize = action_button(
            "word-layout-column-custom",
            "Custom columns",
            cx.listener(move |editor, _, w, cx| {
                if let Some(tab) = editor.word_mut() {
                    tab.fields.page_setup.columns =
                        Draft::Editing(ColumnDraft::new(&section, &tab.session, w, cx));
                    cx.notify();
                }
            }),
        )
        .debug_selector(|| "word-layout-column-custom".into())
        .reveal_on_focus(&tab.inspector_scroll)
        .enabled(enabled)
        .outline()
        .h(px(32.))
        .child("Custom columns…");
        base.child(
            row().gap(px(10.)).child(column_preview(sec, c)).child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(preset)
                    .child(customize),
            ),
        )
    }
}
impl<T: crate::Host> WordInspectorPageSetupColumnsExt for T {}

trait WordInspectorPageSetupColumnsLocal: crate::Host {
    #[allow(clippy::too_many_arguments)]
    fn custom_columns(
        &self,
        tab: &WordTab,
        sec: &SectionProps,
        draft: &ColumnDraft,
        room: f32,
        unit: &'static str,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let values = draft.values(room, &tab.session, cx);
        let mut preview = sec.clone();
        if let Ok(columns) = &values {
            preview.columns.clone_from(columns);
        }
        let weak = cx.weak_entity();
        let tab_id = self.active_word();
        let current = draft.count;
        let enabled = tab.command_enabled(COMMAND);
        let count = word_choice_button(
            "word-layout-column-count",
            "Number of columns",
            current.to_string(),
        )
        .debug_selector(|| "word-layout-column-count".into())
        .enabled(enabled)
        .choice_menu(move |mut menu, _, _| {
            for count in 1..=MAX_COLUMNS {
                let weak = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(count.to_string())
                        .checked(count == current)
                        .on_click(move |_, w, cx| {
                            _ = weak.update(cx, |editor, cx| {
                                if editor.active_word() == tab_id
                                    && let Some(tab) = editor.word_mut()
                                    && let Draft::Editing(draft) =
                                        &mut tab.fields.page_setup.columns
                                    && draft.count != count
                                {
                                    draft.count = count;
                                    if !draft.equal && count > 1 {
                                        draft.reset_rows(room, &tab.session, w, cx);
                                    }
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu.accessibility_label("Number of columns")
                .max_h(px(300.))
                .scrollable(true)
        });
        let equal = ::ui::Checkbox::new(
            "word-layout-column-equal",
            "Equal column width",
            current == 1 || draft.equal,
            cx.listener(move |editor, value: &bool, w, cx| {
                if let Some(tab) = editor.word_mut()
                    && let Draft::Editing(draft) = &mut tab.fields.page_setup.columns
                {
                    draft.equal = *value;
                    if !*value {
                        draft.reset_rows(room, &tab.session, w, cx);
                    }
                    cx.notify();
                }
            }),
        )
        .enabled(enabled && current > 1);
        let separator = ::ui::Checkbox::new(
            "word-layout-column-separator",
            "Line between columns",
            current > 1 && draft.separator,
            cx.listener(|editor, value: &bool, _, cx| {
                if let Some(draft) = editor
                    .word_mut()
                    .and_then(|tab| tab.fields.page_setup.columns.current_mut())
                {
                    draft.separator = *value;
                    cx.notify();
                }
            }),
        )
        .enabled(enabled && current > 1);
        let cancel = action_button(
            "word-layout-column-cancel",
            "Cancel",
            cx.listener(|editor, _, _, cx| {
                if let Some(tab) = editor.word_mut() {
                    tab.fields.page_setup.columns = Draft::Closed;
                }
                cx.notify();
            }),
        )
        .debug_selector(|| "word-layout-column-cancel".into())
        .outline()
        .flex_1()
        .h(px(30.))
        .child("Cancel");
        let params = values.as_ref().ok().map(|columns| {
            column_params(
                tab,
                json!({
                    "count": columns.count, "space": columns.space, "separator": columns.separator,
                    "widths": (!columns.widths.is_empty()).then_some(&columns.widths),
                }),
            )
        });
        let apply = action_button(
            "word-layout-column-apply",
            "Apply columns",
            cx.listener({
                let params = params.clone();
                move |editor, _, w, cx| {
                    if let Some(params) = &params
                        && let Some(tab) = editor.word_mut()
                        && tab.command_enabled(COMMAND)
                    {
                        tab.fields.page_setup.columns = Draft::Closed;
                        editor.run_word(COMMAND, params.clone(), w, cx);
                    }
                }
            }),
        )
        .debug_selector(|| "word-layout-column-apply".into())
        .primary()
        .enabled(enabled && params.is_some())
        .flex_1()
        .h(px(30.))
        .child("Apply columns");

        let label = |text: &'static str| div().text_size(px(12.)).text_color(c.muted).child(text);
        let mut body = col()
            .gap(px(6.))
            .child(
                row().gap(px(10.)).child(column_preview(&preview, c)).child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(label("Number of columns"))
                        .child(count),
                ),
            )
            .child(equal)
            .child(separator);
        if current > 1 {
            if draft.equal {
                body = body.child(label("Spacing")).child(
                    div()
                        .mx(px(-6.))
                        .debug_selector(|| "word-layout-column-gap".into())
                        .child(draft.gap.control(
                            "Spacing".into(),
                            unit,
                            0.,
                            MAX_COLUMN_GAP,
                            &tab.session,
                        )),
                );
            } else {
                body = body.child(
                    row()
                        .gap(px(6.))
                        .child(div().w(px(16.)))
                        .child(div().flex_1().child(label("Width")))
                        .child(div().flex_1().child(label("Spacing"))),
                );
                for (index, (width, gap)) in draft.rows.iter().enumerate() {
                    let number = index + 1;
                    body = body.child(
                        row()
                            .gap(px(6.))
                            .child(
                                div()
                                    .w(px(16.))
                                    .text_size(px(12.))
                                    .child(number.to_string()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .debug_selector(move || {
                                        format!("word-layout-column-width-{number}")
                                    })
                                    .child(
                                        width
                                            .control(
                                                format!("Column {number} width"),
                                                unit,
                                                MIN_COLUMN_WIDTH,
                                                room.max(MIN_COLUMN_WIDTH),
                                                &tab.session,
                                            )
                                            .into_any_element(),
                                    ),
                            )
                            .child(div().flex_1().min_w_0().when_some(
                                gap.as_ref(),
                                |element, gap| {
                                    element
                                        .debug_selector(move || {
                                            format!("word-layout-column-gap-{number}")
                                        })
                                        .child(
                                            gap.control(
                                                format!("Space after column {number}"),
                                                unit,
                                                0.,
                                                MAX_COLUMN_GAP,
                                                &tab.session,
                                            )
                                            .into_any_element(),
                                        )
                                },
                            )),
                    );
                }
            }
        }
        body.when_some(values.err(), |body, message| {
            body.child(
                div()
                    .text_size(px(12.))
                    .text_color(c.danger)
                    .debug_selector(|| "word-layout-column-error".into())
                    .child(message),
            )
        })
        .child(row().gap(px(6.)).child(cancel).child(apply))
    }
}
impl<T: crate::Host> WordInspectorPageSetupColumnsLocal for T {}

fn column_params(tab: &WordTab, mut args: Value) -> Value {
    // Page Setup targets sections explicitly, even when body text is selected.
    args["apply"] = json!("section");
    tab.fields.page_setup.params(tab.viewport.view.page, args)
}

fn column_preview(sec: &SectionProps, c: Colors) -> Div {
    div()
        .debug_selector(|| "word-layout-column-preview".into())
        .child(page_preview(sec, None, false, c))
}
