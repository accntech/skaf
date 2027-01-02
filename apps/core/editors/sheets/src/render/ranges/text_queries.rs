//! Author and refresh explicitly approved local text connections.

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{App, Context, PathPromptOptions, Window, prelude::*, px};
use gpui_component::WindowExt as _;
use skaf_sheets_engine::{CellValue, TextQuerySource, WorkbookSession};
use ui::{Checkbox, action_button, col, row};

use super::{MAX_CLIPBOARD_BYTES, OfficeView, clipboard_value, parse_delimited_records};
use crate::document::{Edits, read_local};

type Connections = Vec<(usize, TextQuerySource)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum QueryView {
    Connections,
    RefreshAll,
    Properties,
}

impl OfficeView {
    pub(in crate::render) fn choose_sheet_text_query(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let revision = self.history.revision();
        let answer = desktop_shell::file_picker::choose(
            w,
            cx,
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Connect to a local text file".into()),
            },
            Some(("Delimited text", vec!["csv", "tsv", "tab"])),
        );
        cx.spawn_in(w, async move |editor, cx| {
            let result = answer.await;
            let _ = cx.update(|w, cx| {
                let _ = editor.update(cx, |view, cx| {
                    let path = match result {
                        Ok(paths) => paths.and_then(|paths| paths.into_iter().next()),
                        Err(error) => {
                            view.set_sheet_error(error, cx);
                            return;
                        }
                    };
                    let Some(path) = path else {
                        return;
                    };
                    if revision != view.history.revision() || view.busy() {
                        return;
                    }
                    view.configure_sheet_text_query(path, revision, w, cx);
                });
            });
        })
        .detach();
    }

    pub(in crate::render) fn open_sheet_queries(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_sheet_text_queries(QueryView::Connections, w, cx);
    }

    pub(in crate::render) fn refresh_sheet_queries(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_sheet_text_queries(QueryView::RefreshAll, w, cx);
    }

    pub(in crate::render) fn open_sheet_query_properties(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_sheet_text_queries(QueryView::Properties, w, cx);
    }

    fn configure_sheet_text_query(
        &mut self,
        path: PathBuf,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path_string) = path.to_str().map(str::to_owned) else {
            self.set_sheet_error(
                anyhow::anyhow!("The text query path must be valid Unicode."),
                cx,
            );
            return;
        };
        let source = TextQuerySource {
            path: path_string,
            tab_separated: path
                .extension()
                .is_some_and(|ext| !ext.eq_ignore_ascii_case("csv")),
            trim: false,
            header: true,
        };
        self.show_sheet_text_query_options(source, None, revision, w, cx);
    }

    fn show_sheet_text_query_options(
        &mut self,
        source: TextQuerySource,
        existing: Option<usize>,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = Rc::new(Cell::new(source.tab_separated));
        let trim = Rc::new(Cell::new(source.trim));
        let headers = Rc::new(Cell::new(source.header));
        let editor = cx.weak_entity();
        w.open_dialog(cx, move |dialog, _, app| {
            let colors = ui::palette(app);
            let delimiter = row()
                .gap_2()
                .children([(false, "Comma"), (true, "Tab")].map(|(value, label)| {
                    let state = tabs.clone();
                    action_button(label, label, move |_, w, _| {
                        state.set(value);
                        w.refresh();
                    })
                    .outline()
                    .selected(tabs.get() == value)
                    .labeled("", label)
                }));
            let body = col()
                .gap_2()
                .child(format!("Source file {}", source.path))
                .child("Delimiter")
                .child(delimiter)
                .child(query_option(
                    "sheets-text-query-trim",
                    "Trim surrounding whitespace",
                    &trim,
                ))
                .child(query_option(
                    "sheets-text-query-headers",
                    "Keep first row as text headers",
                    &headers,
                ))
                .child(if existing.is_some() {
                    "Apply the new settings and refresh the connected worksheet from this file."
                } else {
                    "Load into a new worksheet. The source path is saved with the workbook."
                });
            let apply = {
                let (editor, source, tabs, trim, headers) = (
                    editor.clone(),
                    source.clone(),
                    tabs.clone(),
                    trim.clone(),
                    headers.clone(),
                );
                move |w: &mut Window, app: &mut App| {
                    let options = TextQuerySource {
                        path: source.path.clone(),
                        tab_separated: tabs.get(),
                        trim: trim.get(),
                        header: headers.get(),
                    };
                    editor
                        .update(app, |view, cx| {
                            if let Some(sheet) = existing {
                                view.apply_sheet_text_query_settings(
                                    sheet,
                                    source.clone(),
                                    options,
                                    revision,
                                    w,
                                    cx,
                                )
                            } else {
                                view.create_sheet_text_query(options, revision, w, cx)
                            }
                        })
                        .unwrap_or(false)
                }
            };
            let primary_label = if existing.is_some() {
                "Apply and Refresh"
            } else {
                "Load Connection"
            };
            let primary = action_button("sheets-text-query-load", primary_label, {
                let apply = apply.clone();
                move |_, w, cx| {
                    if apply(w, cx) {
                        w.close_dialog(cx);
                    }
                }
            })
            .primary()
            .labeled("", primary_label);
            ui::dialog::form(
                dialog,
                "sheets-text-query",
                if existing.is_some() {
                    "Query Properties"
                } else {
                    "Connect to Text or CSV"
                },
                body,
                primary,
                colors,
            )
            .width(px(485.))
            .on_ok(move |_, w, cx| apply(w, cx))
        });
    }

    fn apply_sheet_text_query_settings(
        &mut self,
        sheet: usize,
        previous: TextQuerySource,
        settings: TextQuerySource,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.busy() || self.history.revision() != revision || !self.allow_navigation(cx) {
            return false;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return false;
        };
        self.run(
            w,
            cx,
            move || {
                let records = read_query_values(&settings)?;
                let values = query_cells(&settings, &records);
                Ok(book
                    .reconfigure_local_text_query(sheet, &previous, &settings, &values)?
                    .then_some(book))
            },
            |view, book, w, cx| {
                if let Some(book) = book {
                    view.install_sheet_text_query(book, "Query properties applied.".into(), w, cx);
                } else {
                    view.status =
                        Some((false, "Query properties and values are up to date.".into()));
                    cx.notify();
                }
            },
        );
        true
    }

    fn create_sheet_text_query(
        &mut self,
        source: TextQuerySource,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.busy() || revision != self.history.revision() || !self.allow_navigation(cx) {
            return false;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return false;
        };
        self.run(
            w,
            cx,
            move || {
                anyhow::ensure!(
                    book.local_text_query_sources()?.len() < 16,
                    "A workbook can have up to 16 local text connections."
                );
                let records = read_query_values(&source)?;
                let rows = records.len();
                let sheet = book.add_sheet()?;
                stage_query_values(&mut book, sheet, &source, &records, false)?;
                Ok((book, sheet, rows))
            },
            |view, (book, sheet, rows), w, cx| {
                if view.install_sheet_text_query(book, format!("Connected {rows} rows."), w, cx) {
                    view.go_to_range((sheet, 0, 0), (sheet, 0, 0), w, cx);
                }
            },
        );
        true
    }

    fn show_sheet_text_queries(&mut self, mode: QueryView, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.allow_navigation(cx) {
            return;
        }
        let Some(book) = self.workbook_session().cloned() else {
            return;
        };
        let revision = self.history.revision();
        let names = book.sheet_names().to_vec();
        self.run(w, cx, move || Ok(book.local_text_query_sources()?), move |view, queries, w, cx| {
            if queries.is_empty() {
                view.status = Some((false, "This workbook has no local text connections.".into()));
                cx.notify();
                return;
            }
            let active = queries.iter().position(|(sheet, _)| *sheet == view.index);
            if mode == QueryView::Properties && (active.is_some() || queries.len() == 1) {
                let (sheet, source) = queries[active.unwrap_or(0)].clone();
                view.show_sheet_text_query_options(source, Some(sheet), revision, w, cx);
                return;
            }
            let queries = Rc::new(queries);
            let selected = Rc::new(Cell::new(active.unwrap_or(0)));
            let editor = cx.weak_entity();
            w.open_dialog(cx, move |dialog, _, app| {
                let all = mode == QueryView::RefreshAll;
                let rows = col().gap_2().children(queries.iter().enumerate().map(|(index, (sheet, source))| {
                    let selected = selected.clone();
                    let name = names.get(*sheet).map_or("Worksheet", String::as_str);
                    let mode = if source.tab_separated { "Tab" } else { "Comma" };
                    let options = match (source.trim, source.header) {
                        (true, true) => " · Trim spaces · Text headers",
                        (true, false) => " · Trim spaces",
                        (false, true) => " · Text headers",
                        (false, false) => "",
                    };
                    let item = col().min_w_0().gap_1()
                        .child(format!("{name} · {mode}{options}"))
                        .child(gpui::div().text_sm().whitespace_normal().child(source.path.clone()));
                    action_button(("sheets-text-query-source", index), name.to_owned(), {
                        let selected = selected.clone();
                        move |_, w, _| { selected.set(index); w.refresh(); }
                    }).h(px(64.)).w_full().selected(selected.get() == index).justify_start().child(item)
                }));
                let apply = {
                    let (editor, queries, selected) = (editor.clone(), queries.clone(), selected.clone());
                    move |w: &mut Window, app: &mut App| {
                        let targets = if all { queries.as_ref().clone() } else { vec![queries[selected.get()].clone()] };
                        editor.update(app, |view, cx| view.refresh_local_text_connections(targets, revision, w, cx)).unwrap_or(false)
                    }
                };
                let button_label = if all { "Refresh All" } else { "Refresh Selected" };
                let primary = action_button("sheets-text-queries-refresh", button_label, {
                    let apply = apply.clone();
                    move |_, w, cx| { if apply(w, cx) { w.close_dialog(cx); } }
                }).primary().labeled("", button_label);
                let properties = action_button("sheets-text-query-properties", "Query Properties", {
                    let editor = editor.clone();
                    let queries = queries.clone();
                    let selected = selected.clone();
                    move |_, w, cx| {
                        let (sheet, source) = queries[selected.get()].clone();
                        w.close_dialog(cx);
                        let _ = editor.update(cx, |view, cx| {
                            view.show_sheet_text_query_options(source, Some(sheet), revision, w, cx)
                        });
                    }
                }).labeled("settings-2", "Query Properties");
                let body = col().gap_2()
                    .child("Refresh reads the listed local files. It protects changes made to connected cells.")
                    .child(rows)
                    .when(!all, |body| body.child(properties));
                ui::dialog::form(dialog, "sheets-text-queries", if all { "Refresh Local Connections" } else { "Queries & Connections" },
                    body, primary, ui::palette(app))
                    .width(px(570.)).on_ok(move |_, w, cx| apply(w, cx))
            });
        });
    }

    fn refresh_local_text_connections(
        &mut self,
        targets: Connections,
        revision: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.busy() || self.history.revision() != revision || !self.allow_navigation(cx) {
            return false;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return false;
        };
        self.run(
            w,
            cx,
            move || {
                let mut changed = 0;
                for (sheet, source) in targets {
                    let records = read_query_values(&source)?;
                    changed += usize::from(stage_query_values(
                        &mut book, sheet, &source, &records, true,
                    )?);
                }
                Ok((book, changed))
            },
            |view, (book, changed), w, cx| {
                if changed == 0 {
                    view.status = Some((false, "Local connections are up to date.".into()));
                    cx.notify();
                } else {
                    view.install_sheet_text_query(
                        book,
                        format!("Refreshed {changed} local connections."),
                        w,
                        cx,
                    );
                }
            },
        );
        true
    }

    fn install_sheet_text_query(
        &mut self,
        book: WorkbookSession,
        status: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(opened) = &mut self.opened else {
            return false;
        };
        let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
        let weight = previous.snapshot_weight();
        self.history.apply(previous, weight);
        self.refresh_input(w, cx);
        self.refresh_sheet_results(w, cx);
        self.status = Some((false, status));
        cx.notify();
        true
    }
}

fn query_option(id: &'static str, label: &'static str, state: &Rc<Cell<bool>>) -> Checkbox {
    let state = state.clone();
    Checkbox::new(id, label, state.get(), move |checked, w, _| {
        state.set(*checked);
        w.refresh();
    })
}

fn read_query_values(source: &TextQuerySource) -> anyhow::Result<Vec<Vec<String>>> {
    let bytes = read_local(Path::new(&source.path), MAX_CLIPBOARD_BYTES as u64)?;
    let content = std::str::from_utf8(&bytes)?;
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    anyhow::ensure!(!content.is_empty(), "The text query source is empty.");
    parse_delimited_records(content, if source.tab_separated { '\t' } else { ',' })
}

fn stage_query_values(
    book: &mut WorkbookSession,
    sheet: usize,
    source: &TextQuerySource,
    records: &[Vec<String>],
    refresh: bool,
) -> anyhow::Result<bool> {
    let values = query_cells(source, records);
    Ok(book.apply_local_text_query(sheet, source, &values, refresh)?)
}

fn query_cells<'a>(
    source: &TextQuerySource,
    records: &'a [Vec<String>],
) -> Vec<Vec<CellValue<'a>>> {
    records
        .iter()
        .enumerate()
        .map(|(index, row)| {
            row.iter()
                .map(|text| {
                    let text = if source.trim {
                        text.trim()
                    } else {
                        text.as_str()
                    };
                    if index == 0 && source.header && !text.is_empty() {
                        CellValue::Text(text)
                    } else {
                        clipboard_value(text)
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn text_queries_configure_headers_trim_and_refresh_explicitly() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("inventory.tsv");
    let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
    let source = TextQuerySource {
        path: path.to_string_lossy().into_owned(),
        tab_separated: true,
        trim: true,
        header: true,
    };
    std::fs::write(&path, " 2026 \t Units \n=1+2\t 12 \n")?;
    let initial = read_query_values(&source)?;
    assert!(stage_query_values(&mut book, 0, &source, &initial, false)?);
    let mut book = WorkbookSession::open(book.save_bytes()?.into())?;
    assert_eq!(
        book.cell(0, 0, 0)?.value.unwrap().kind,
        skaf_sheets_engine::CellKind::Text
    );
    assert_eq!(book.cell(0, 0, 0)?.value.unwrap().text, "2026");
    assert!(book.cell(0, 1, 0)?.formula.is_none());
    std::fs::write(&path, "2026\tUnits\n=1+2\t19\n")?;
    assert_eq!(book.cell(0, 1, 1)?.value.unwrap().text, "12");
    assert!(stage_query_values(
        &mut book,
        0,
        &source,
        &read_query_values(&source)?,
        true
    )?);
    assert_eq!(book.cell(0, 1, 1)?.value.unwrap().text, "19");
    Ok(())
}

#[cfg(test)]
mod native_tests {
    use std::sync::Arc;

    use gpui::{
        AnyWindowHandle, HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size,
    };

    use super::*;
    use crate::{PreparedOffice, Root};

    #[test]
    fn queries_dialog_confirms_source_before_refreshing_the_worksheet() -> anyhow::Result<()> {
        let capture_dir = std::env::var_os("SKAF_SHEET_QUERY_CAPTURE").map(PathBuf::from);
        if let Some(path) = &capture_dir {
            std::fs::create_dir_all(path)?;
        }
        let files = tempfile::tempdir()?;
        let source_path = files.path().join("inventory.csv");
        let workbook_path = files.path().join("Inventory.xlsx");
        let mut book = WorkbookSession::open(skaf_sheets_engine::new_workbook()?.into())?;
        let source = TextQuerySource {
            path: source_path.to_string_lossy().into_owned(),
            tab_separated: false,
            trim: false,
            header: true,
        };
        std::fs::write(&source_path, "Name,Units\nApples,12\n")?;
        assert!(stage_query_values(
            &mut book,
            0,
            &source,
            &read_query_values(&source)?,
            false
        )?);
        std::fs::write(&workbook_path, book.save_bytes()?)?;
        std::fs::write(&source_path, "Name,Units\nApples,30\n")?;
        let prepared = PreparedOffice::open(workbook_path)?;
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_text_system(),
            Arc::new(ui::SolarIcons),
            if capture_dir.is_some() {
                gpui_platform::current_headless_renderer
            } else {
                || Ok(None)
            },
        );
        cx.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(1040.), px(680.)), |w, cx| {
                let workbook = cx.new(|cx| OfficeView::workbook_tab(Some(prepared), w, cx));
                editor = Some(workbook.clone());
                cx.new(|cx| Root::new(workbook, w, cx))
            })?
            .into();
        let editor = editor.unwrap();
        let mut app = TestAppContext::single();
        app.app = cx.app.clone();
        let mut view = VisualTestContext::from_window(window, &app);
        let capture = |cx: &mut HeadlessAppContext, name: &str| -> anyhow::Result<()> {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.draw(cx).clear(cx))?;
            if let Some(path) = &capture_dir {
                cx.capture_screenshot(window)?.save(path.join(name))?;
            }
            Ok(())
        };
        capture(&mut cx, "00-query-before.png")?;
        view.update(|w, cx| editor.update(cx, |view, cx| view.refresh_sheet_queries(w, cx)));
        capture(&mut cx, "01-query-confirm.png")?;
        view.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert_eq!(book.cell(0, 1, 1).unwrap().value.unwrap().text, "12");
        });
        let refresh = view
            .debug_bounds("sheets-text-queries-refresh")
            .unwrap()
            .center();
        view.simulate_click(refresh, Modifiers::default());
        capture(&mut cx, "02-query-refreshed.png")?;
        view.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            assert_eq!(book.cell(0, 1, 1).unwrap().value.unwrap().text, "30");
        });
        std::fs::write(&source_path, "2027,Units\nApples,30\n")?;
        view.update(|w, cx| editor.update(cx, |view, cx| view.open_sheet_query_properties(w, cx)));
        capture(&mut cx, "03-query-properties.png")?;
        let headers = view
            .debug_bounds("sheets-text-query-headers")
            .unwrap()
            .center();
        view.simulate_click(headers, Modifiers::default());
        cx.run_until_parked();
        let apply = view
            .debug_bounds("sheets-text-query-load")
            .unwrap()
            .center();
        view.simulate_click(apply, Modifiers::default());
        capture(&mut cx, "04-query-properties-applied.png")?;
        let verified = view.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            let updated = book.local_text_query_sources().unwrap();
            assert!(!updated[0].1.header);
            assert_eq!(
                book.cell(0, 0, 0).unwrap().value.unwrap().kind,
                skaf_sheets_engine::CellKind::Number
            );
            capture_dir.as_ref().map(|_| book.save_bytes().unwrap())
        });
        if let Some((path, bytes)) = capture_dir.as_ref().zip(verified) {
            std::fs::write(path.join("local-text-query.xlsx"), bytes)?;
        }
        Ok(())
    }
}
