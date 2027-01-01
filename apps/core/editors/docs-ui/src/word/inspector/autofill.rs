//! Spreadsheet data and selections belong to the current template tab.
use super::*;
use ::ui::surface::{CONTROL, SurfaceExt as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use skaf_docs::mail::{self, AutofillSource};
use std::collections::{BTreeMap, HashMap};

pub(crate) mod review;

const DATA_PAGE_SIZES: [usize; 4] = [5, 10, 25, 50];
const INSERT_FIELDS_GROUP: &str = "word-autofill-insert";

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum Step {
    #[default]
    Data,
    Match,
    Preview,
}

impl Step {
    fn index(self) -> usize {
        match self {
            Self::Data => 0,
            Self::Match => 1,
            Self::Preview => 2,
        }
    }
}

#[derive(Default)]
enum Work {
    #[default]
    Idle,
    RestoringSource,
    LoadingSource,
    PreparingPrint,
    SavingPdfs,
}

#[derive(Default)]
enum Restore {
    #[default]
    Available,
    Attempted,
}

#[derive(Default)]
enum PreviewDocument {
    #[default]
    Template,
    Recipient {
        revision: u64,
        frame: Rc<WordPreview>,
    },
}

#[derive(Default)]
enum ReviewLayout {
    #[default]
    Rows,
    Document,
}

#[derive(Default)]
enum PreviewPageRail {
    #[default]
    Automatic,
    Shown,
    Hidden,
}

#[derive(Default)]
pub(in crate::word) struct PreviewWorkspace {
    document: PreviewDocument,
    layout: ReviewLayout,
    rail: PreviewPageRail,
}

impl PreviewWorkspace {
    pub(in crate::word) fn frame(&self, requested: u64) -> Option<&Rc<WordPreview>> {
        match &self.document {
            PreviewDocument::Recipient { revision, frame } if *revision == requested => Some(frame),
            _ => None,
        }
    }

    pub(in crate::word) fn install(&mut self, revision: u64, frame: Rc<WordPreview>) {
        self.document = PreviewDocument::Recipient { revision, frame };
    }

    pub(in crate::word) fn show_template(&mut self) {
        self.document = PreviewDocument::Template;
    }

    pub(in crate::word) fn rail_visible(&self, automatic: bool) -> bool {
        match self.rail {
            PreviewPageRail::Automatic => automatic,
            PreviewPageRail::Shown => true,
            PreviewPageRail::Hidden => false,
        }
    }

    pub(in crate::word) fn set_rail_visible(&mut self, visible: bool) {
        self.rail = if visible {
            PreviewPageRail::Shown
        } else {
            PreviewPageRail::Hidden
        };
    }

    fn set_document_only(&mut self, document: bool) {
        self.layout = if document {
            ReviewLayout::Document
        } else {
            ReviewLayout::Rows
        };
    }
}

#[derive(Default)]
pub(in crate::word) struct Autofill {
    step: Step,
    path: Option<PathBuf>,
    sheets: Vec<String>,
    sheet: Option<String>,
    source: Option<Arc<mail::MergeState>>,
    matches: HashMap<String, usize>,
    active_field: Option<(String, Pos)>,
    saved_matches: BTreeMap<String, String>,
    included: Vec<bool>,
    missing: Vec<bool>,
    data_page: usize,
    data_page_size: usize,
    data_scroll: ScrollHandle,
    row: usize,
    review: review::Review,
    pub(in crate::word) preview: PreviewWorkspace,
    review_revision: Option<u64>,
    restore: Restore,
    work: Work,
    error: Option<String>,
}

impl Autofill {
    fn busy(&self) -> bool {
        !matches!(self.work, Work::Idle)
    }

    pub(in crate::word) fn from_doc(doc: &WordDocument, path: Option<&Path>) -> Self {
        let Some(link) = mail::autofill_link_for_document(doc, path) else {
            return Self::default();
        };
        Self {
            path: Some(PathBuf::from(link.path)),
            sheet: link.sheet,
            saved_matches: link.matches,
            ..Default::default()
        }
    }

    fn link(&self) -> Option<mail::AutofillLink> {
        let path = self.path.as_deref()?.to_str()?.to_owned();
        let matches = if let Some(source) = &self.source {
            self.matches
                .iter()
                .filter_map(|(field, &column)| {
                    source
                        .headers
                        .get(column)
                        .map(|header| (field.clone(), header.clone()))
                })
                .collect()
        } else {
            self.saved_matches.clone()
        };
        Some(mail::AutofillLink {
            path,
            sheet: self.sheet.clone(),
            matches,
        })
    }

    fn apply_saved_matches(&mut self) {
        let Some(source) = &self.source else { return };
        self.matches.clear();
        for (field, column_name) in &self.saved_matches {
            if let Some(index) = source
                .headers
                .iter()
                .position(|header| header.eq_ignore_ascii_case(column_name))
            {
                self.matches.insert(field.clone(), index);
            }
        }
    }

    pub(in crate::word) fn active_field(&self) -> Option<&str> {
        self.active_field.as_ref().map(|(name, _)| name.as_str())
    }

    pub(in crate::word) fn has_field_selection(&self, selection: &skaf_docs::Selection) -> bool {
        self.active_field.as_ref().is_some_and(|(_, start)| {
            let end = &selection.drag.end;
            selection.drag.start == *start
                && end.story == start.story
                && end.path == start.path
                && end.off == start.off + skaf_docs::doc::para::OBJ.len_utf8()
        })
    }

    pub(in crate::word) fn select_field(&mut self, field: Option<(String, Pos)>) {
        self.active_field = field;
        if self.active_field.is_some() && self.source.is_some() && !self.busy() {
            self.step = Step::Match;
            self.error = None;
        }
    }

    pub(in crate::word) fn leave_preview(&mut self) {
        if self.step == Step::Preview {
            self.step = Step::Match;
        }
        self.preview.set_document_only(false);
        self.preview.show_template();
    }

    fn data_page_size(&self) -> usize {
        if DATA_PAGE_SIZES.contains(&self.data_page_size) {
            self.data_page_size
        } else {
            DATA_PAGE_SIZES[0]
        }
    }

    fn first_incomplete(&self) -> Option<usize> {
        self.included
            .iter()
            .zip(&self.missing)
            .position(|(&included, &missing)| included && missing)
    }

    fn incomplete_count(&self) -> usize {
        self.included
            .iter()
            .zip(&self.missing)
            .filter(|&(&included, &missing)| included && missing)
            .count()
    }

    fn selected_count(&self) -> usize {
        self.included.iter().filter(|&&included| included).count()
    }

    fn can_output(&self, revision: u64) -> bool {
        self.step == Step::Preview
            && self.review_revision == Some(revision)
            && !self.busy()
            && self.selected_count() > 0
            && self.first_incomplete().is_none()
    }
}

fn detail(c: Colors, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(c.muted)
        .child(text.into())
}

fn warning_color(c: Colors) -> Rgba {
    rgb(if c.dark { 0xf59e0b } else { 0xd97706 })
}

fn missing_field_name(
    tab: &WordTab,
    source: &mail::MergeState,
    row_index: usize,
) -> Option<String> {
    let values = source.rows.get(row_index)?;
    mail::autofill_fields(&tab.session)
        .into_iter()
        .find(|field| {
            mail::autofill_column(field, source, &tab.autofill.matches).is_none_or(|col| {
                values
                    .get(col)
                    .map(|text| text.trim().is_empty())
                    .unwrap_or(true)
            })
        })
}

fn row_summary(values: &[String], row_index: usize) -> (String, Option<String>) {
    let mut non_empty = values
        .iter()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty());
    let primary = non_empty
        .next()
        .map_or_else(|| format!("Row {}", row_index + 1), ToOwned::to_owned);
    let secondary = non_empty.next().map(ToOwned::to_owned);
    (primary, secondary)
}

fn autofill_can_preview(tab: &WordTab) -> bool {
    let Some(source) = &tab.autofill.source else {
        return false;
    };
    if source.rows.is_empty() {
        return false;
    }
    let fields = mail::autofill_fields(&tab.session);
    if fields.is_empty() && !mail::autofill_has_fields(&tab.session) {
        return false;
    }
    fields
        .iter()
        .all(|field| mail::autofill_column(field, source, &tab.autofill.matches).is_some())
}

fn section(c: Colors, heading: &'static str, text: &'static str) -> Div {
    col()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading),
        )
        .child(detail(c, text))
}

fn framed_card(bg: Rgba, border: Rgba) -> Div {
    col().relative().squircle_frame(px(9.), bg, border)
}

pub(in crate::word) trait WordInspectorAutofillExt: crate::Host {
    fn autofill_panel(
        &self,
        tab: &WordTab,
        width: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let c = self.colors();
        let state = &tab.autofill;
        let current = state.step.index();
        let document = self.active_word().map_or(0, |id| id.0);
        let progress = w.with_element_namespace(("word-autofill-stepper", document), |w| {
            ::ui::motion::tween("progress", current as f32, 240, w, cx)
        });
        let steps = [
            (Step::Data, "Data"),
            (Step::Match, "Match"),
            (Step::Preview, "Preview"),
        ];
        let narrow = width < 260.;
        let badge_size = px(if narrow { 16. } else { 20. });
        let badge_ring = px(if narrow { 2. } else { 4. });
        let mut stepper = row()
            .w_full()
            .items_center()
            .gap(px(if narrow { 3. } else { 4. }))
            .debug_selector(|| "word-autofill-stepper".into());
        for (index, (step, label)) in steps.into_iter().enumerate() {
            let reached = if index == 0 {
                1.
            } else {
                ((progress - (index as f32 - 0.55)) / 0.55).clamp(0., 1.)
            };
            let done = ((progress - index as f32) / 0.55).clamp(0., 1.);
            let active = (1. - (progress - index as f32).abs()).clamp(0., 1.);
            let badge_bg = c.bg.blend(c.button_primary.alpha(reached));
            let badge_border = c.line.blend(c.button_primary.alpha(reached));
            let badge_fg = c.muted.blend(c.button_primary_fg.alpha(reached));
            let label_fg = c.muted.blend(c.fg.alpha(reached));
            let halo = div()
                .size(badge_size + badge_ring)
                .rounded_full()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .bg(c.button_primary.alpha(0.18 * active))
                .child(
                    div()
                        .relative()
                        .size(badge_size)
                        .rounded_full()
                        .border_1()
                        .border_color(badge_border)
                        .bg(badge_bg)
                        .text_color(badge_fg)
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .opacity(1. - done)
                                .child(format!("{}", index + 1)),
                        )
                        .when(done > 0.01, |badge| {
                            badge.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .opacity(done)
                                    .child(::ui::icon("check", 11.)),
                            )
                        }),
                );
            let caption = div()
                .text_size(px(if narrow { 11.5 } else { 12. }))
                .text_color(label_fg)
                .when(index == current, |text| {
                    text.font_weight(FontWeight::SEMIBOLD)
                })
                .child(label);
            let button = action_button(
                ("word-autofill-step", index),
                label,
                cx.listener(move |editor, _, w, cx| {
                    if step == Step::Preview {
                        editor.begin_autofill_preview(w, cx);
                    } else {
                        editor.autofill_step(step, cx);
                    }
                }),
            )
            .enabled(
                !state.busy()
                    && match step {
                        Step::Data => true,
                        Step::Match => state.source.is_some(),
                        Step::Preview => {
                            state.step != Step::Data
                                && !tab.storage.read_only()
                                && autofill_can_preview(tab)
                        }
                    },
            )
            .reveal_on_focus(&tab.inspector_scroll)
            .flex_none()
            .h(px(28.))
            .px(px(if narrow { 0. } else { 3. }))
            .gap(px(if narrow { 3. } else { 5. }))
            .child(halo)
            .child(caption);
            stepper = stepper.child(button);
            if index + 1 < steps.len() {
                let fill = (progress - index as f32).clamp(0., 1.);
                stepper = stepper.child(
                    div()
                        .flex_1()
                        .h(px(2.))
                        .min_w(px(if narrow { 2. } else { 8. }))
                        .rounded_full()
                        .bg(c.line)
                        .overflow_hidden()
                        .child(div().h_full().w(relative(fill)).bg(c.button_primary)),
                );
            }
        }
        let content = match state.step {
            Step::Data => self.autofill_data(tab, c, cx),
            Step::Match => self.autofill_fields(tab, c, cx),
            Step::Preview => self.autofill_review(tab, c, w, cx),
        };
        let content = if state.step == Step::Data && state.source.is_none() {
            content.when_some(state.active_field(), |body, field| {
                body.child(
                    div().px(px(6.)).child(
                        framed_card(c.bg, c.line)
                            .p(px(9.))
                            .gap(px(4.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(field.replace('_', " ")),
                            )
                            .child(detail(c, "Choose a spreadsheet to match this field.")),
                    ),
                )
            })
        } else {
            content
        };
        let content = content.with_animation(
            ("word-autofill-content", current),
            ::ui::motion::enter(160),
            |body, t| body.opacity(0.76 + 0.24 * t),
        );
        crate::ui::section_list()
            .when(state.step == Step::Preview, |body| body.flex_1().min_h_0())
            .pt(px(4.))
            .text_size(px(13.))
            .child(div().px(px(6.)).child(stepper))
            .when(tab.storage.read_only(), |panel| {
                panel.child(
                    div().px(px(6.)).child(
                        row()
                            .relative()
                            .gap(px(8.))
                            .items_start()
                            .squircle_frame(px(9.), c.soft, c.line)
                            .p(px(10.))
                            .child(::ui::icon("lock", 14.).text_color(c.muted).mt(px(2.)))
                            .child(
                                col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("This document is read-only"),
                                    )
                                    .child(detail(
                                        c,
                                        "Save an editable copy to use Autofill with this template.",
                                    )),
                            ),
                    ),
                )
            })
            .when_some(state.error.clone(), |panel, error| {
                panel.child(
                    div().px(px(6.)).child(
                        row()
                            .relative()
                            .gap(px(8.))
                            .items_start()
                            .squircle_frame(
                                px(9.),
                                c.danger.alpha(if c.dark { 0.14 } else { 0.08 }),
                                c.danger,
                            )
                            .p(px(10.))
                            .child(
                                ::ui::icon("triangle-alert", 14.)
                                    .text_color(c.danger)
                                    .mt(px(2.)),
                            )
                            .child(div().flex_1().min_w_0().text_size(px(12.)).child(error)),
                    ),
                )
            })
            .child(content)
    }

    fn autofill_fields(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let state = &tab.autofill;
        let Some(source) = &state.source else {
            return div();
        };
        let fields = mail::autofill_fields(&tab.session);
        let matched = fields
            .iter()
            .filter(|name| mail::autofill_column(name, source, &state.matches).is_some())
            .count();
        let total = fields.len();
        let unmatched = total.saturating_sub(matched);
        let active = fields
            .iter()
            .position(|field| state.active_field() == Some(field));
        let mapping_row = |index, field: String, selected| {
            let column = mail::autofill_column(&field, source, &state.matches);
            let example = column.and_then(|column| {
                source
                    .rows
                    .iter()
                    .filter_map(|row| row.get(column))
                    .find(|text| !text.trim().is_empty())
            });
            row()
                .gap(px(10.))
                .items_start()
                .px(px(9.))
                .py(px(8.))
                .border_t_1()
                .border_color(c.line)
                .when(selected, |row| row.bg(c.button_primary.alpha(0.07)))
                .child(
                    div()
                        .w(relative(0.42))
                        .flex_none()
                        .min_w_0()
                        .pt(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(field.replace('_', " ")),
                )
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(self.autofill_column_menu(tab, index, field, source, column, cx))
                        .when(column.is_none(), |body| {
                            body.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c.danger)
                                    .px(px(2.))
                                    .child("Required to preview"),
                            )
                        })
                        .when_some(example, |body, example| {
                            body.child(detail(c, example.clone()).px(px(2.)).truncate())
                        }),
                )
        };
        let selected_match = active.map(|index| mapping_row(index, fields[index].clone(), true));
        let mapping = fields
            .into_iter()
            .enumerate()
            .filter(|(index, _)| Some(*index) != active)
            .map(|(index, field)| mapping_row(index, field, false));
        let insert_chips =
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .children(source.headers.iter().enumerate().map(|(index, field)| {
                    let name = field.clone();
                    let label = format!("Insert {name}");
                    action_button(
                        ("word-autofill-insert", index),
                        label,
                        cx.listener(move |editor, _, w, cx| {
                            editor.run_word("mailings.insertField", json!({"field":name}), w, cx)
                        }),
                    )
                    .enabled(tab.command_enabled("mailings.insertField"))
                    .reveal_on_focus(&tab.inspector_scroll)
                    .outline()
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(4.))
                    .child(::ui::icon("plus", 12.))
                    .child(div().text_size(px(12.)).truncate().child(field.clone()))
                }));
        if total == 0 {
            return col()
                .gap(px(10.))
                .px(px(6.))
                .child(section(
                    c,
                    "Insert template fields",
                    "This document has no fields yet. Place your cursor in the template, then click a column to insert it.",
                ))
                .child(insert_chips);
        }
        let status = if unmatched == 0 {
            format!("All {total} fields matched")
        } else if unmatched == 1 {
            format!("{matched} of {total} fields matched · 1 needs a column")
        } else {
            format!("{matched} of {total} fields matched · {unmatched} need a column")
        };
        let header = row()
            .gap(px(10.))
            .px(px(9.))
            .py(px(7.))
            .rounded_t(px(8.))
            .bg(c.soft)
            .child(
                detail(c, "Template field")
                    .font_weight(FontWeight::SEMIBOLD)
                    .w(relative(0.42))
                    .flex_none()
                    .min_w_0(),
            )
            .child(
                detail(c, "Spreadsheet column")
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_1()
                    .min_w_0(),
            );
        crate::ui::section_list()
            .child(
                col()
                    .gap(px(10.))
                    .px(px(6.))
                    .child(
                        col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Match template fields"),
                            )
                            .child(detail(c, status)),
                    )
                    .when_some(selected_match, |section, selected_match| {
                        section.child(
                            framed_card(c.bg, c.line)
                                .debug_selector(|| "word-autofill-field-match".into())
                                .child(
                                    detail(c, "Field match")
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .px(px(9.))
                                        .py(px(7.)),
                                )
                                .child(selected_match),
                        )
                    })
                    .when(total > usize::from(active.is_some()), |section| {
                        section.child(framed_card(c.bg, c.line).child(header).children(mapping))
                    }),
            )
            .child(
                tab.property_group(
                    INSERT_FIELDS_GROUP,
                    "Insert fields",
                    col()
                        .gap(px(8.))
                        .child(detail(
                            c,
                            "Place the caret in the template, then click a column.",
                        ))
                        .child(insert_chips),
                    cx,
                ),
            )
    }

    fn autofill_footer(&self, tab: &WordTab, cx: &Context<Self>) -> Div {
        let state = &tab.autofill;
        let editable = !tab.storage.read_only() && !state.busy();
        let can_output = editable && state.can_output(tab.session.rev());
        let back = |target| {
            action_button(
                "word-autofill-back",
                "Back",
                cx.listener(move |editor, _, _, cx| editor.autofill_step(target, cx)),
            )
            .outline()
            .h(px(32.))
            .px(px(10.))
            .child("Back")
        };
        let c = self.colors();
        let footer = row()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .border_t_1()
            .border_color(c.line)
            .bg(c.bg)
            .px(px(15.))
            .py(px(10.));
        match state.step {
            Step::Data if state.path.is_some() => {
                let has_rows = state.source.as_ref().is_some_and(|s| !s.rows.is_empty());
                footer.justify_end().child(
                    action_button(
                        "word-autofill-match",
                        "Match fields",
                        cx.listener(|editor, _, _, cx| editor.autofill_step(Step::Match, cx)),
                    )
                    .primary()
                    .enabled(editable && has_rows)
                    .h(px(32.))
                    .px(px(10.))
                    .child("Match fields"),
                )
            }
            Step::Match => footer.child(back(Step::Data)).child(
                action_button(
                    "word-autofill-preview",
                    "Preview documents",
                    cx.listener(|editor, _, w, cx| editor.begin_autofill_preview(w, cx)),
                )
                .primary()
                .enabled(editable && autofill_can_preview(tab))
                .h(px(32.))
                .px(px(10.))
                .child("Preview documents"),
            ),
            Step::Preview => footer
                .flex_wrap()
                .child(self.autofill_output_scope(tab, c).min_w(px(78.)))
                .child(
                    row()
                        .flex_none()
                        .gap(px(6.))
                        .child(
                            action_button(
                                "word-autofill-save-pdfs",
                                "Save one PDF per selected record",
                                cx.listener(|editor, _, w, cx| editor.save_autofill_pdfs(w, cx)),
                            )
                            .outline()
                            .enabled(can_output)
                            .labeled("save-all", "Save as PDFs"),
                        )
                        .child(
                            action_button(
                                "word-autofill-print",
                                "Print selected rows",
                                cx.listener(|editor, _, w, cx| editor.print_autofill(w, cx)),
                            )
                            .primary()
                            .enabled(can_output)
                            .labeled("printer", "Print"),
                        ),
                ),
            Step::Data => div(),
        }
    }

    fn restore_autofill_source(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_word() else {
            return;
        };
        let Some(tab) = self.word_mut() else { return };
        if tab.autofill.busy()
            || tab.autofill.source.is_some()
            || matches!(tab.autofill.restore, Restore::Attempted)
        {
            return;
        }
        let Some(path) = tab.autofill.path.clone() else {
            return;
        };
        let saved_sheet = tab.autofill.sheet.clone();
        tab.autofill.restore = Restore::Attempted;
        tab.autofill.work = Work::RestoringSource;
        tab.autofill.error = None;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let work_path = path.clone();
            let result = cx
                .background_spawn(async move {
                    let loaded =
                        mail::read_saved_autofill_source(&work_path, saved_sheet.as_deref())?;
                    let index = loaded
                        .data
                        .as_ref()
                        .map_or_else(Vec::new, |(merge, _)| review::index_rows(merge));
                    Ok::<_, anyhow::Error>((loaded, index))
                })
                .await;
            let _ = this.update(cx, |editor, cx| {
                let Some(tab) = editor.words_mut().tabs.get_mut(&id) else {
                    return;
                };
                let state = &mut tab.autofill;
                state.work = Work::Idle;
                match result {
                    Ok((loaded, index)) => {
                        state.sheets = loaded.sheets;
                        if let Some((merge, sheet)) = loaded.data {
                            state.included = vec![false; merge.rows.len()];
                            state.source = Some(Arc::new(merge));
                            state.review.index = index;
                            state.sheet = sheet;
                            state.apply_saved_matches();
                            if state.active_field.is_some() {
                                state.step = Step::Match;
                            }
                        }
                        tab.autofill.preview.show_template();
                    }
                    Err(error) => state.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close_autofill_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        if !tab.showing_autofill_preview() {
            return;
        }
        tab.autofill.preview.show_template();
        tab.autofill.preview.set_document_only(false);
        let hint = tab.session.page_hint;
        tab.viewport.view.page = tab
            .session
            .layout()
            .caret_on(&tab.session.sel.drag.end, hint)
            .map_or(hint, |caret| caret.page);
        tab.viewport.reveal = Some(stack::Reveal::Caret);
        w.focus(self.focus(), cx);
        w.notify_text_selection_changed(self.focus());
        cx.notify();
    }

    fn preview_autofill_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.word_mut() else { return };
        let needs_review = !tab.showing_autofill_preview();
        let state = &mut tab.autofill;
        let Some(source) = &state.source else {
            return;
        };
        if state.busy() || row >= source.rows.len() {
            return;
        }
        if needs_review {
            let fields = mail::autofill_fields(&tab.session);
            state.error = if fields.is_empty() && !mail::autofill_has_fields(&tab.session) {
                Some("Insert at least one field in the template.".into())
            } else {
                fields
                    .iter()
                    .find(|field| mail::autofill_column(field, source, &state.matches).is_none())
                    .map(|field| format!("Choose a spreadsheet column for {field}."))
            };
            if state.error.is_some() {
                cx.notify();
                return;
            }
            state.missing = mail::autofill_missing_rows(&fields, source, &state.matches);
        }
        let preview = mail::autofill_preview_document(&tab.session, source, &state.matches, row);
        match preview {
            Ok(document) => {
                if tab.set_autofill_preview(document) {
                    if tab.autofill.step != Step::Preview {
                        tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
                    }
                    tab.autofill.step = Step::Preview;
                    tab.autofill.row = row;
                    tab.autofill.review_revision = Some(tab.session.rev());
                    tab.autofill.error = None;
                } else {
                    tab.autofill.error = Some(
                        "The document changed. Return to Match and try the preview again.".into(),
                    );
                }
            }
            Err(error) => tab.autofill.error = Some(error.to_string()),
        }
        cx.notify();
    }
}
impl<T: crate::Host> WordInspectorAutofillExt for T {}

trait WordInspectorAutofillLocal: crate::Host {
    fn autofill_data(&self, tab: &WordTab, c: Colors, cx: &Context<Self>) -> Div {
        let state = &tab.autofill;
        let read_only = tab.storage.read_only();
        let (heading, subtitle) = if state.source.is_some() {
            ("Check your data", "Review columns and sample rows.")
        } else if state.path.is_some() && !state.sheets.is_empty() {
            ("Choose a sheet", "Pick the sheet that holds your rows.")
        } else {
            (
                "Add a spreadsheet",
                "One row per document. Put column names in row 1.",
            )
        };
        let choose_card = framed_card(c.soft, c.line)
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .py(px(18.))
            .child(
                div()
                    .relative()
                    .w(px(34.))
                    .h(px(34.))
                    .squircle_frame(CONTROL, c.bg, c.line)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(::ui::icon("sheet", 16.).text_color(c.button_primary)),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Choose an Excel or CSV file"),
            )
            .child(detail(c, "Supports .xlsx and .csv spreadsheets"))
            .child(
                action_button(
                    "word-autofill-source",
                    "Choose spreadsheet",
                    cx.listener(|editor, _, w, cx| editor.pick_autofill_source(w, cx)),
                )
                .primary()
                .enabled(!state.busy() && !read_only)
                .reveal_on_focus(&tab.inspector_scroll)
                .h(px(32.))
                .px(px(10.))
                .child("Choose spreadsheet…"),
            );
        let source_card = state.path.is_some().then(|| {
            let meta = if let Some(source) = &state.source {
                format!(
                    "{} rows · {} columns",
                    source.rows.len(),
                    source.headers.len()
                )
            } else if !state.sheets.is_empty() {
                format!("{} sheets", state.sheets.len())
            } else {
                "Spreadsheet".into()
            };
            row()
                .relative()
                .gap(px(9.))
                .items_center()
                .squircle_frame(px(9.), c.soft, c.line)
                .p(px(9.))
                .child(
                    div()
                        .relative()
                        .w(px(30.))
                        .h(px(30.))
                        .squircle_frame(CONTROL, c.bg, c.line)
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(::ui::icon("sheet", 15.).text_color(c.button_primary)),
                )
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(12.5))
                                .truncate()
                                .child(state.path.as_deref().map_or_else(String::new, Self::name)),
                        )
                        .child(detail(c, meta).truncate()),
                )
                .child(
                    action_button(
                        "word-autofill-source",
                        "Change spreadsheet",
                        cx.listener(|editor, _, w, cx| editor.pick_autofill_source(w, cx)),
                    )
                    .enabled(!state.busy() && !read_only)
                    .reveal_on_focus(&tab.inspector_scroll)
                    .outline()
                    .h(px(28.))
                    .px(px(8.))
                    .flex_none()
                    .child("Change…"),
                )
        });
        col()
            .gap(px(10.))
            .px(px(6.))
            .child(section(c, heading, subtitle))
            .when_none(&source_card, |group| group.child(choose_card))
            .when_some(source_card, |group, card| group.child(card))
            .when(state.busy(), |group| {
                group.child(
                    row()
                        .gap(px(6.))
                        .items_center()
                        .px(px(2.))
                        .child(detail(c, "Reading spreadsheet…")),
                )
            })
            .when(!state.sheets.is_empty(), |group| {
                group.child(
                    col()
                        .gap(px(4.))
                        .child(detail(c, "Sheet").font_weight(FontWeight::MEDIUM))
                        .child(self.autofill_sheet_menu(tab, cx)),
                )
            })
            .when_some(state.source.as_ref(), |group, source| {
                let total_rows = source.rows.len();
                let total_cols = source.headers.len();
                let page_size = state.data_page_size();
                let pages = total_rows.div_ceil(page_size).max(1);
                let page = state.data_page.min(pages - 1);
                let start = page * page_size;
                let visible = &source.rows[start..(start + page_size).min(total_rows)];
                let widths: Vec<f32> = source
                    .headers
                    .iter()
                    .enumerate()
                    .map(|(col_index, name)| {
                        let sample_chars = visible
                            .iter()
                            .filter_map(|values| values.get(col_index))
                            .map(|value| value.chars().count())
                            .max()
                            .unwrap_or(0);
                        let chars = name.chars().count().max(sample_chars) as f32;
                        (chars * 7.2 + 20.).clamp(88., 164.)
                    })
                    .collect();

                let gutter = col()
                    .flex_none()
                    .w(px(34.))
                    .rounded_tl(px(8.))
                    .border_r_1()
                    .border_color(c.line)
                    .bg(c.soft)
                    .child(
                        div()
                            .h(px(30.))
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(detail(c, "#").font_weight(FontWeight::SEMIBOLD)),
                    )
                    .children((0..visible.len()).map(|offset| {
                        div()
                            .h(px(32.))
                            .px(px(6.))
                            .border_t_1()
                            .border_color(c.line)
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(detail(c, format!("{}", start + offset + 1)))
                    }));

                let header = row()
                    .h(px(30.))
                    .children(source.headers.iter().zip(&widths).map(|(name, &width)| {
                        div()
                            .w(px(width))
                            .flex_none()
                            .h_full()
                            .px(px(9.))
                            .flex()
                            .items_center()
                            .child(
                                detail(c, name.clone())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .w_full()
                                    .truncate(),
                            )
                    }));

                let rows = visible.iter().map(|values| {
                    row().h(px(32.)).border_t_1().border_color(c.line).children(
                        widths.iter().enumerate().map(|(col_index, &width)| {
                            let value = values
                                .get(col_index)
                                .map(|text| text.trim())
                                .filter(|text| !text.is_empty());
                            div()
                                .w(px(width))
                                .flex_none()
                                .h_full()
                                .px(px(9.))
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .w_full()
                                        .text_size(px(12.))
                                        .truncate()
                                        .when(value.is_none(), |cell| cell.text_color(c.muted))
                                        .child(value.unwrap_or("—").to_owned()),
                                )
                        }),
                    )
                });

                let total_width: f32 = widths.iter().sum();
                let wide_table = total_cols > 2;
                let table_body = if visible.is_empty() {
                    div()
                        .p(px(12.))
                        .child(detail(c, "No data rows found under the header row."))
                        .into_any_element()
                } else {
                    let scroll = &state.data_scroll;
                    let lane = div()
                        .id("word-autofill-data-scroll")
                        .debug_selector(|| "word-autofill-data-scroll".into())
                        .w_full()
                        .overflow_x_scroll()
                        .track_scroll(scroll)
                        .child(
                            col()
                                .w(px(total_width))
                                .min_w_full()
                                .child(header)
                                .children(rows),
                        );
                    let scrollbar = (cx.global::<gpui_component::menu::MenuSurfaces>().scrollbar)(
                        Scrollbar::horizontal(scroll).mode(if wide_table {
                            ScrollbarMode::Always
                        } else {
                            ScrollbarMode::Hover
                        }),
                        cx,
                    );
                    row()
                        .w_full()
                        .items_start()
                        .child(gutter)
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .right_0()
                                        .h(px(30.))
                                        .rounded_tr(px(8.))
                                        .bg(c.soft),
                                )
                                .child(::ui::smooth_scroll_with(lane, scroll))
                                .child(scrollbar),
                        )
                        .into_any_element()
                };

                let can_page = total_rows > DATA_PAGE_SIZES[0];
                let range = if total_rows == 0 {
                    "0 rows".into()
                } else if can_page {
                    format!("{}–{} of {total_rows}", start + 1, start + visible.len())
                } else if wide_table {
                    "Scroll right for more columns".into()
                } else {
                    format!("{total_rows} rows")
                };
                let footer = row()
                    .justify_between()
                    .items_center()
                    .gap(px(6.))
                    .px(px(9.))
                    .py(px(6.))
                    .rounded_b(px(8.))
                    .border_t_1()
                    .border_color(c.line)
                    .bg(c.soft)
                    .child(detail(c, range).truncate())
                    .when(!can_page && wide_table, |bar| {
                        bar.child(detail(c, format!("{total_cols} cols")).flex_none())
                    })
                    .when(can_page, |bar| {
                        bar.child(
                            row()
                                .flex_none()
                                .items_center()
                                .gap(px(4.))
                                .child(self.autofill_page_size_menu(tab, page_size, start, cx))
                                .when(pages > 1, |nav| {
                                    nav.child(
                                        action_button(
                                            "word-autofill-data-prev",
                                            "Previous sample rows",
                                            cx.listener(move |editor, _, _, cx| {
                                                if let Some(tab) = editor.word_mut() {
                                                    tab.autofill.data_page =
                                                        tab.autofill.data_page.saturating_sub(1);
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                        .enabled(page > 0)
                                        .reveal_on_focus(&tab.inspector_scroll)
                                        .outline()
                                        .w(px(26.))
                                        .h(px(26.))
                                        .child(::ui::icon("chevron-left", 12.)),
                                    )
                                    .child(
                                        action_button(
                                            "word-autofill-data-next",
                                            "Next sample rows",
                                            cx.listener(move |editor, _, _, cx| {
                                                if let Some(tab) = editor.word_mut() {
                                                    tab.autofill.data_page =
                                                        (tab.autofill.data_page + 1).min(pages - 1);
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                        .enabled(page + 1 < pages)
                                        .reveal_on_focus(&tab.inspector_scroll)
                                        .outline()
                                        .w(px(26.))
                                        .h(px(26.))
                                        .child(::ui::icon("chevron-right", 12.)),
                                    )
                                }),
                        )
                    });

                group.child(framed_card(c.bg, c.line).child(table_body).child(footer))
            })
    }

    fn autofill_page_size_menu(
        &self,
        tab: &WordTab,
        current: usize,
        start: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = self.active_word();
        let entity = cx.entity().downgrade();
        Button::new(
            "word-autofill-data-page-size",
            format!("Rows per page, {current}"),
        )
        .reveal_on_focus(&tab.inspector_scroll)
        .outline()
        .h(px(26.))
        .px(px(6.))
        .gap(px(3.))
        .text_size(px(11.5))
        .child(format!("{current} / page"))
        .child(::ui::icon("chevron-down", 11.).flex_none())
        .dropdown_menu(move |mut menu, _, _| {
            for size in DATA_PAGE_SIZES {
                let entity = entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{size} rows per page"))
                        .checked(current == size)
                        .on_click(move |_, _, cx| {
                            let _ = entity.update(cx, |editor, cx| {
                                if editor.active_word() == id
                                    && let Some(tab) = editor.word_mut()
                                {
                                    tab.autofill.data_page_size = size;
                                    tab.autofill.data_page = start / size;
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        })
    }

    fn autofill_sheet_menu(&self, tab: &WordTab, cx: &Context<Self>) -> impl IntoElement {
        let id = self.active_word();
        let entity = cx.entity().downgrade();
        let sheets = tab.autofill.sheets.clone();
        let selected = tab.autofill.sheet.clone();
        let label = selected.clone().unwrap_or_else(|| "Choose a sheet".into());
        Button::new("word-autofill-sheet", "Choose a sheet")
            .enabled(!tab.autofill.busy() && !tab.storage.read_only())
            .reveal_on_focus(&tab.inspector_scroll)
            .outline()
            .h(px(32.))
            .justify_between()
            .px(px(8.))
            .gap(px(5.))
            .child(div().min_w_0().truncate().child(label))
            .child(::ui::icon("chevron-down", 13.).flex_none())
            .dropdown_menu(move |mut menu, _, _| {
                for (index, sheet) in sheets.iter().enumerate() {
                    let entity = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(sheet.clone())
                            .checked(selected.as_ref() == Some(sheet))
                            .on_click(move |_, w, cx| {
                                let _ = entity.update(cx, |editor, cx| {
                                    if editor.active_word() == id
                                        && let Some(path) =
                                            editor.word().and_then(|tab| tab.autofill.path.clone())
                                    {
                                        editor.load_autofill_source(path, Some(index), w, cx);
                                    }
                                });
                            }),
                    );
                }
                menu
            })
    }

    fn autofill_column_menu(
        &self,
        tab: &WordTab,
        index: usize,
        field: String,
        source: &mail::MergeState,
        column: Option<usize>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let columns = source.headers.clone();
        let unmatched = column.is_none();
        let label = column
            .and_then(|column| columns.get(column))
            .cloned()
            .unwrap_or_else(|| "Choose a column".into());
        let entity = cx.entity().downgrade();
        let id = self.active_word();
        Button::new(
            ("word-autofill-column", index),
            format!("Column for {field}"),
        )
        .enabled(!tab.storage.read_only())
        .reveal_on_focus(&tab.inspector_scroll)
        .when(unmatched, Button::danger)
        .when(!unmatched, Button::outline)
        .w_full()
        .h(px(32.))
        .justify_between()
        .px(px(8.))
        .gap(px(5.))
        .child(div().min_w_0().truncate().child(label))
        .child(::ui::icon("chevron-down", 13.).flex_none())
        .dropdown_menu(move |mut menu, _, _| {
            for (index, label) in columns.iter().enumerate() {
                let entity = entity.clone();
                let field = field.clone();
                let item = PopupMenuItem::new(label.clone())
                    .checked(column == Some(index))
                    .on_click(move |_, _, cx| {
                        let _ = entity.update(cx, |editor, cx| {
                            if editor.active_word() == id
                                && let Some(tab) = editor.word_mut()
                            {
                                tab.autofill.matches.insert(field.clone(), index);
                                tab.autofill.error = None;
                                sync_autofill_link(tab);
                                cx.notify();
                            }
                        });
                    });
                menu = menu.item(item);
            }
            menu
        })
    }

    fn autofill_step(&mut self, step: Step, cx: &mut Context<Self>) {
        if let Some(tab) = self.word_mut() {
            if tab.autofill.busy() || (step == Step::Match && tab.autofill.source.is_none()) {
                return;
            }
            if tab.autofill.step == Step::Data && step == Step::Match {
                if mail::autofill_has_fields(&tab.session) {
                    tab.collapsed_groups.insert(INSERT_FIELDS_GROUP);
                } else {
                    tab.collapsed_groups.remove(INSERT_FIELDS_GROUP);
                }
            }
            tab.autofill.preview.set_document_only(false);
            tab.autofill.step = step;
            tab.autofill.error = None;
            tab.autofill.preview.show_template();
            tab.inspector_scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }
    }

    fn pick_autofill_source(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.active_word();
        let answer = Self::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose a spreadsheet".into()),
            },
            Some(crate::files::FileTypes::Recipients),
        );
        cx.spawn_in(w, async move |this, cx| {
            let answer = answer.await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    if editor.active_word() != id {
                        return;
                    }
                    match answer {
                        Ok(Some(paths)) => {
                            if let Some(path) = paths.into_iter().next() {
                                editor.load_autofill_source(path, None, w, cx);
                            }
                        }
                        Ok(None) => {}
                        Err(error) => editor.notice_error(error, cx),
                    }
                })
            });
        })
        .detach();
    }

    fn load_autofill_source(
        &mut self,
        path: PathBuf,
        sheet: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active_word() else {
            return;
        };
        let Some(tab) = self.word_mut() else { return };
        if tab.autofill.busy() || tab.storage.read_only() {
            return;
        }
        tab.autofill.work = Work::LoadingSource;
        tab.autofill.error = None;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let work_path = path.clone();
            let result = cx
                .background_spawn(async move {
                    let source = mail::read_autofill_source(&work_path, sheet)?;
                    let index = match &source {
                        AutofillSource::Sheets(_) => Vec::new(),
                        AutofillSource::Data { merge, .. } => review::index_rows(merge),
                    };
                    Ok::<_, anyhow::Error>((source, index))
                })
                .await;
            let _ = this.update(cx, |editor, cx| {
                let Some(tab) = editor.words_mut().tabs.get_mut(&id) else {
                    return;
                };
                let state = &mut tab.autofill;
                state.work = Work::Idle;
                match result {
                    Ok((result, index)) => {
                        let sheets = if sheet.is_some() {
                            std::mem::take(&mut state.sheets)
                        } else {
                            Vec::new()
                        };
                        *state = Autofill {
                            path: Some(path),
                            sheets,
                            active_field: state.active_field.take(),
                            restore: Restore::Attempted,
                            ..Default::default()
                        };
                        match result {
                            AutofillSource::Sheets(sheets) => state.sheets = sheets,
                            AutofillSource::Data { merge, sheet } => {
                                state.included = vec![false; merge.rows.len()];
                                state.source = Some(Arc::new(merge));
                                state.review.index = index;
                                state.sheet = sheet;
                                if state.active_field.is_some() {
                                    state.step = Step::Match;
                                }
                            }
                        }
                        tab.autofill.preview.show_template();
                        sync_autofill_link(tab);
                    }
                    Err(error) => state.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_autofill_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.prepare_autofill_review(w, cx);
        if let Some(row) = self.word().map(|tab| tab.autofill.row) {
            self.preview_autofill_row(row, cx);
        }
    }

    fn print_autofill(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_word() else {
            return;
        };
        let Some(tab) = self.word_mut() else { return };
        let state = &mut tab.autofill;
        let Some(source) = &state.source else { return };
        if tab.storage.read_only() || !state.can_output(tab.session.rev()) {
            return;
        }
        let rev = tab.session.rev();
        let template = tab.session.doc.clone();
        let source = Arc::clone(source);
        let matches = state.matches.clone();
        let included = state.included.clone();
        state.work = Work::PreparingPrint;
        state.error = None;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let template = WordSession::new(template);
                    mail::create_autofill_documents(&template, &source, &matches, &included)
                })
                .await;
            let _ = cx.update(|w, cx| {
                this.update(cx, |editor, cx| {
                    let can_present = editor.active_word() == Some(id) && !editor.has_dialog();
                    let Some(tab) = editor.words_mut().tabs.get_mut(&id) else {
                        return;
                    };
                    tab.autofill.work = Work::Idle;
                    cx.notify();
                    if !can_present || tab.session.rev() != rev || !tab.autofill.reviewing_rows() {
                        return;
                    }
                    match result {
                        Ok((document, count)) => editor.show_autofill_print(document, count, w, cx),
                        Err(error) => tab.autofill.error = Some(error.to_string()),
                    }
                })
            });
        })
        .detach();
    }

    fn save_autofill_pdfs(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_word() else {
            return;
        };
        let Some(tab) = self.word_mut() else { return };
        let directory = tab.save_directory();
        let state = &mut tab.autofill;
        let Some(source) = &state.source else { return };
        if tab.storage.read_only() || !state.can_output(tab.session.rev()) {
            return;
        }
        let template = tab.session.doc.clone();
        let name = tab.name.clone();
        let source = Arc::clone(source);
        let matches = state.matches.clone();
        let included = state.included.clone();
        let selected = state.selected_count();
        state.work = Work::SavingPdfs;
        state.error = None;
        let open_files = self.open_files();
        let destination = desktop_shell::file_picker::choose_folder(w, cx, &directory);
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = async {
                let Some(folder) = destination.await? else {
                    return Ok(None);
                };
                cx.background_spawn(async move {
                    let template = WordSession::new(template);
                    let count = Self::save_pdfs(
                        &folder,
                        &name,
                        &template,
                        &source,
                        &matches,
                        &included,
                        &open_files,
                    )?;
                    anyhow::Ok(Some((folder, count)))
                })
                .await
            }
            .await;
            let _ = cx.update(|_, cx| {
                this.update(cx, |editor, cx| {
                    let tab = editor.words_mut().tabs.get_mut(&id);
                    if let Some(tab) = tab {
                        tab.autofill.work = Work::Idle;
                    }
                    match result {
                        Ok(Some((folder, count))) => {
                            let mut message = format!(
                                "Saved {count} {} in {}.",
                                if count == 1 { "PDF" } else { "PDFs" },
                                Self::name(&folder),
                            );
                            if count < selected {
                                message.push_str(&format!(
                                    " Template rules skipped {}.",
                                    selected - count
                                ));
                            }
                            editor.message(message, cx);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            let message = error.to_string();
                            if editor.active_word() == Some(id)
                                && let Some(tab) = editor.words_mut().tabs.get_mut(&id)
                                && tab.autofill.reviewing_rows()
                            {
                                tab.autofill.error = Some(message);
                            } else {
                                editor.notice_error(message, cx);
                            }
                        }
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }
}
impl<T: crate::Host> WordInspectorAutofillLocal for T {}

fn sync_autofill_link(tab: &mut WordTab) {
    if tab.storage.read_only() {
        return;
    }
    let link = tab.autofill.link();
    if mail::set_autofill_link(&mut tab.session.doc, link.as_ref()) {
        tab.session.dirty = true;
    }
}
