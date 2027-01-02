use std::{cell::Cell, rc::Rc};

use gpui::{Context, Div, FontWeight, Window, div, prelude::*, px};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{CellKind, CellState, CellValue};
use ui::surface::SurfaceExt as _;

use crate::{
    OfficeView,
    document::{DraftValue, Target, column_label},
    render::short_text,
};

fn literal_text(view: &OfficeView, target: Target) -> Option<String> {
    let Target::Cell(sheet, row, column) = target else {
        return None;
    };
    let cell = view.workbook_session()?.cell(sheet, row, column).ok()?;
    let value = cell.value?;
    (cell.state == CellState::Literal
        && cell.formula.is_none()
        && value.kind == CellKind::Text
        && value.text.chars().any(char::is_alphabetic))
    .then_some(value.text)
}

pub(super) fn can_show_thesaurus(view: &OfficeView, target: Target) -> bool {
    literal_text(view, target).is_some()
}

pub(super) fn show_thesaurus(
    view: &mut OfficeView,
    target: Target,
    w: &mut Window,
    cx: &mut Context<OfficeView>,
) {
    if !view.allow_navigation(cx) {
        return;
    }
    let Target::Cell(sheet, row, column) = target else {
        return;
    };
    let Some(text) = literal_text(view, target) else {
        return;
    };
    let word = text.trim();
    let query = short_text(word, 96);
    let address = format!("Cell {}{}", column_label(column), row + 1);
    let synonyms = proof::synonyms(&word.to_lowercase());
    let grouped = view.grouped_worksheet_targets().len() > 1;
    let editable = !grouped
        && view
            .workbook_session()
            .is_some_and(|book| book.can_edit_cell(sheet, row, column));
    let selected = Rc::new(Cell::new(None::<&'static str>));
    let validation_failed = Rc::new(Cell::new(false));
    let editor = cx.weak_entity();
    w.open_dialog(cx, move |dialog, w, app| {
        let colors = ui::palette(app);
        let width = (w.viewport_size().width - px(32.)).clamp(px(240.), px(468.));
        let columns = if width >= px(438.) {
            3
        } else if width >= px(340.) {
            2
        } else {
            1
        };
        let choice = selected.get();
        let preview = choice.map(|term| short_text(replace_term(&text, term).trim(), 96));
        let comparison = ui::row()
            .debug_selector(|| "sheet-thesaurus-comparison".into())
            .relative()
            .squircle_frame(px(10.), colors.soft, colors.line)
            .items_center()
            .gap(px(13.))
            .p(px(14.))
            .child(word_column(&address, &query, true, colors))
            .when(editable && !synonyms.is_empty(), |row| {
                row.child(ui::icon("arrow-right", 16.).text_color(colors.muted))
                    .child(word_column(
                        "Replacement",
                        preview.as_deref().unwrap_or("Select a synonym"),
                        choice.is_some(),
                        colors,
                    ))
            });
        let body =
            ui::col()
                .gap(px(14.))
                .child(comparison)
                .when(synonyms.is_empty(), |body| {
                    body.child(
                        div()
                            .text_size(px(13.))
                            .text_color(colors.muted)
                            .child("No synonyms found."),
                    )
                })
                .when(!synonyms.is_empty(), |body| {
                    let options =
                        ui::col()
                            .gap(px(3.))
                            .children(synonyms.chunks(columns).enumerate().map(|(row, terms)| {
                                ui::row()
                                    .gap(px(6.))
                                    .children(terms.iter().enumerate().map(|(column, &term)| {
                                        let index = row * columns + column;
                                        let active = choice == Some(term);
                                        let selection = selected.clone();
                                        let validation_failed = validation_failed.clone();
                                        ui::action_button(
                                            ("sheet-synonym", index),
                                            term,
                                            move |_, w, _| {
                                                selection.set(Some(term));
                                                validation_failed.set(false);
                                                w.refresh();
                                            },
                                        )
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(33.))
                                        .px(px(9.))
                                        .gap(px(5.))
                                        .text_size(px(13.))
                                        .child(
                                            div()
                                                .debug_selector(move || {
                                                    format!("sheet-synonym-term-{index}")
                                                })
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(term),
                                        )
                                        .when(active, |button| button.child(ui::icon("check", 14.)))
                                        .selected(active)
                                        .enabled(editable)
                                    }))
                                    .children((terms.len()..columns).map(|_| div().flex_1()))
                            }));
                    body.child(
                        ui::col()
                            .gap(px(5.))
                            .child(
                                div()
                                    .px(px(9.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(colors.muted)
                                    .child("Synonyms"),
                            )
                            .child(options),
                    )
                })
                .when(validation_failed.get(), |body| {
                    body.child(
                        div()
                            .text_size(px(13.))
                            .text_color(colors.danger)
                            .child("This replacement does not match the cell’s validation rule."),
                    )
                })
                .when(!editable && !synonyms.is_empty(), |body| {
                    body.child(div().text_size(px(13.)).text_color(colors.muted).child(
                        if grouped {
                            "Ungroup the worksheets to replace the cell text."
                        } else {
                            "This cell is read-only."
                        },
                    ))
                });
        let apply = ui::action_button("sheet-thesaurus-apply", "Replace", {
            let editor = editor.clone();
            let text = text.clone();
            let validation_failed = validation_failed.clone();
            move |_, w, cx| {
                let Some(term) = choice else {
                    return;
                };
                let _ = editor.update(cx, |view, cx| {
                    if view.index != sheet
                        || !view
                            .selected_range()
                            .is_some_and(|range| range.contains((row, column)))
                        || !view.allow_navigation(cx)
                        || literal_text(view, target).as_deref() != Some(text.as_str())
                        || view.grouped_worksheet_targets().len() > 1
                    {
                        return;
                    }
                    let replacement = replace_term(&text, term);
                    let Some(book) = view.workbook_session() else {
                        return;
                    };
                    if !book.can_edit_cell(sheet, row, column) {
                        return;
                    }
                    if !book.accepts_validated_entry(
                        sheet,
                        row,
                        column,
                        CellValue::Text(&replacement),
                    ) {
                        validation_failed.set(true);
                        w.refresh();
                        return;
                    }
                    w.close_dialog(cx);
                    view.stage(target, DraftValue::Text(replacement), w, cx);
                });
            }
        })
        .labeled("", "Replace")
        .primary()
        .enabled(editable && choice.is_some());
        ui::dialog::form(dialog, "sheet-thesaurus", "Thesaurus", body, apply, colors).width(width)
    });
}

fn word_column(label: &str, word: &str, emphasized: bool, colors: ui::Colors) -> Div {
    ui::col()
        .flex_1()
        .min_w_0()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.muted)
                .child(label.to_owned()),
        )
        .child(
            div()
                .h(px(33.))
                .line_height(px(33.))
                .truncate()
                .when(emphasized, |text| {
                    text.text_size(px(27.)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!emphasized, |text| {
                    text.text_size(px(13.)).text_color(colors.muted)
                })
                .child(word.to_owned()),
        )
}

fn replace_term(original: &str, synonym: &str) -> String {
    let word = original.trim();
    let start = original.len() - original.trim_start().len();
    let end = start + word.len();
    let synonym = if word.chars().all(|ch| ch.is_ascii_uppercase()) {
        synonym.to_ascii_uppercase()
    } else if word.starts_with(|ch: char| ch.is_ascii_uppercase()) {
        let mut synonym = synonym.to_owned();
        if let Some(initial) = synonym.get_mut(..1) {
            initial.make_ascii_uppercase();
        }
        synonym
    } else {
        synonym.to_owned()
    };
    format!("{}{synonym}{}", &original[..start], &original[end..])
}
