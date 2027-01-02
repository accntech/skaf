use std::{collections::BTreeMap, path::PathBuf};

use gpui::{
    AnyWindowHandle, App, ClipboardItem, Context, EntityId, Global, WeakEntity, Window, prelude::*,
    px,
};
use gpui_component::WindowExt as _;

use crate::{OfficeView, document::Edits, render::ranges::CellRange};

#[derive(Default)]
struct OpenWorkbooks(BTreeMap<EntityId, (AnyWindowHandle, WeakEntity<OfficeView>)>);

impl Global for OpenWorkbooks {}

#[derive(Clone)]
struct WorkbookTarget {
    name: String,
    window: AnyWindowHandle,
    activate_tab: Option<crate::ActivateWorkbookTab>,
}

impl WorkbookTarget {
    fn activate(&self, current: &mut Window, cx: &mut App) {
        let activate_tab = self.activate_tab.clone();
        let activate = move |w: &mut Window, cx: &mut App| {
            w.activate_window();
            if let Some(activate_tab) = activate_tab {
                activate_tab(w, cx);
            }
        };
        if self.window.window_id() == current.window_handle().window_id() {
            activate(current, cx);
        } else {
            let _ = self.window.update(cx, |_, w, cx| activate(w, cx));
        }
    }
}

#[derive(Clone)]
pub(super) struct ClipboardOrigin {
    pub editor: WeakEntity<OfficeView>,
    pub window: AnyWindowHandle,
    pub path: Option<PathBuf>,
    pub sheet: String,
    pub range: CellRange,
    pub revision: u64,
    pub cut: bool,
    pub copy_snapshot: Option<skaf_sheets_engine::WorkbookSession>,
}

struct SheetClipboard {
    item: ClipboardItem,
    origin: ClipboardOrigin,
}

impl Global for SheetClipboard {}

impl OfficeView {
    pub(super) fn record_clipboard_origin(
        &self,
        item: ClipboardItem,
        sheet: String,
        range: CellRange,
        cut: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let origin = ClipboardOrigin {
            editor: cx.weak_entity(),
            window: w.window_handle(),
            path: self.tab_path().map(ToOwned::to_owned),
            sheet,
            range,
            revision: self.history.revision(),
            cut,
            copy_snapshot: if cut {
                None
            } else {
                self.workbook_session().cloned()
            },
        };
        cx.set_global(SheetClipboard { item, origin });
    }

    pub(super) fn clipboard_origin(
        &self,
        item: &ClipboardItem,
        cx: &Context<Self>,
    ) -> Option<ClipboardOrigin> {
        let saved = cx.try_global::<SheetClipboard>()?;
        (&saved.item == item).then(|| saved.origin.clone())
    }
    pub(crate) fn register_open_workbook(&self, w: &Window, cx: &mut Context<Self>) {
        if !cx.has_global::<OpenWorkbooks>() {
            cx.set_global(OpenWorkbooks::default());
        }
        let editor = cx.weak_entity();
        let registry = &mut cx.global_mut::<OpenWorkbooks>().0;
        registry.retain(|_, (_, editor)| editor.upgrade().is_some());
        registry.insert(editor.entity_id(), (w.window_handle(), editor));
    }

    pub(super) fn open_workbook_switcher(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let active = cx.entity_id();
        let current = w.window_handle().window_id();
        let mut targets: Vec<_> = cx
            .try_global::<OpenWorkbooks>()
            .into_iter()
            .flat_map(|registry| registry.0.iter())
            .filter(|(id, _)| **id != active)
            .filter_map(|(_, (window, editor))| {
                let view = editor.upgrade()?;
                let view = view.read(cx);
                let activate_tab = view.activate_workbook_tab.clone();
                if window.window_id() == current && activate_tab.is_none() {
                    return None;
                }
                Some(WorkbookTarget {
                    name: view.tab_name(),
                    window: *window,
                    activate_tab,
                })
            })
            .collect();
        targets.sort_by(|left, right| left.name.cmp(&right.name));
        w.open_dialog(cx, move |dialog, _, app| {
            let body = ui::col()
                .id("sheets-workbook-switcher-list")
                .max_h(px(310.))
                .overflow_y_scroll()
                .when(targets.is_empty(), |body| {
                    body.child("There are no other open workbooks.")
                })
                .children(targets.iter().cloned().enumerate().map(|(index, target)| {
                    ui::action_button(("sheets-switch-workbook", index), target.name.clone(), {
                        let target = target.clone();
                        move |_, w, cx| {
                            w.close_dialog(cx);
                            target.activate(w, cx);
                        }
                    })
                    .debug_selector(move || format!("sheets-switch-workbook-{index}"))
                    .labeled("sheet", target.name)
                    .w_full()
                    .justify_start()
                }));
            let close = ui::action_button("sheets-switch-workbook-close", "Done", |_, w, cx| {
                w.close_dialog(cx);
            })
            .labeled("", "Done");
            ui::dialog::form(
                dialog,
                "sheets-workbook-switcher",
                "Switch Workbooks",
                body,
                close,
                ui::palette(app),
            )
            .width(px(360.))
        });
    }

    pub(super) fn recalculate_open_workbooks(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let current = cx.entity_id();
        let current_window = w.window_handle().window_id();
        let peers: Vec<_> = cx
            .try_global::<OpenWorkbooks>()
            .into_iter()
            .flat_map(|registry| registry.0.iter())
            .filter(|(id, _)| **id != current)
            .map(|(_, (window, editor))| (*window, editor.clone()))
            .collect();
        self.recalculate_workbook(w, cx);
        for (window, editor) in peers {
            if window.window_id() == current_window {
                let _ = editor.update(cx, |view, cx| view.recalculate_workbook(w, cx));
            } else {
                let _ = window.update(cx, |_, w, cx| {
                    let _ = editor.update(cx, |view, cx| view.recalculate_workbook(w, cx));
                });
            }
        }
    }

    pub(crate) fn recalculate_workbook(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            self.recalculate_after_edit = true;
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || {
                book.recalculate_all();
                Ok(book)
            },
            |view, book, w, cx| {
                if let Some(opened) = &mut view.opened {
                    opened.edits = Edits::Workbook(book);
                    view.refresh_sheet_results(w, cx);
                }
            },
        );
    }
}

#[test]
fn switch_workbooks_activates_the_selected_open_tab() -> anyhow::Result<()> {
    use crate::{PreparedOffice, Root};
    use gpui::{HeadlessAppContext, Modifiers, TestAppContext, VisualTestContext, size};
    use std::{cell::Cell, rc::Rc, sync::Arc};

    let directory = tempfile::tempdir()?;
    let bytes = skaf_sheets_engine::new_workbook()?;
    let prepare = |name| {
        let path = directory.path().join(name);
        std::fs::write(&path, &bytes)?;
        PreparedOffice::open(path)
    };
    let first = prepare("Budget.xlsx")?;
    let second = prepare("Forecast.xlsx")?;
    let output = std::env::var_os("SKAF_SHEET_WINDOW_CAPTURE").map(std::path::PathBuf::from);
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        if output.is_some() {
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
    let mut tabs = None;
    let activated = Rc::new(Cell::new(false));
    let window: AnyWindowHandle = cx
        .open_window(size(px(850.), px(550.)), |w, cx| {
            let first = cx.new(|cx| OfficeView::workbook_tab(Some(first), w, cx));
            let second = cx.new(|cx| {
                let mut workbook = OfficeView::workbook_tab(Some(second), w, cx);
                let activated = activated.clone();
                workbook.on_activate_workbook_tab(move |_, _| activated.set(true));
                workbook
            });
            tabs = Some((first.clone(), second));
            cx.new(|cx| Root::new(first, w, cx))
        })?
        .into();
    let (first, _second) = tabs.unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        first.update(cx, |editor, cx| editor.open_workbook_switcher(w, cx));
        w.draw(cx).clear(cx);
    })?;
    let mut app = TestAppContext::single();
    app.app = cx.app.clone();
    let mut view = VisualTestContext::from_window(window, &app);
    if let Some(output) = output {
        cx.capture_screenshot(window)?
            .save(output.join("switch-workbooks.png"))?;
    }
    let result = view.debug_bounds("sheets-switch-workbook-0").unwrap();
    view.simulate_click(result.center(), Modifiers::default());
    cx.run_until_parked();
    assert!(activated.get());
    Ok(())
}

#[test]
fn keyboard_recalculates_and_cuts_between_two_open_workbooks() -> anyhow::Result<()> {
    use crate::{PreparedOffice, Root};
    use gpui::{AppContext as _, HeadlessAppContext, Keystroke, px, size};
    use skaf_sheets_engine::{CellValue, WorkbookSession, new_workbook};
    use std::sync::Arc;

    let files = tempfile::tempdir()?;
    let mut book = WorkbookSession::open(new_workbook()?.into())?;
    book.edit_cell(0, 0, 0, CellValue::Formula("1+2"))?;
    let bytes = book.save_bytes()?;
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(ui::SolarIcons),
        || Ok(None),
    );
    cx.update(|cx| {
        gpui_component::init(cx);
        ui::init(cx);
    });
    let mut editors = Vec::new();
    let mut windows = Vec::new();
    for name in ["Source.xlsx", "Target.xlsx"] {
        let path = files.path().join(name);
        std::fs::write(&path, &bytes)?;
        let workbook = PreparedOffice::open(path)?;
        let handle = cx.open_window(size(px(640.), px(400.)), |w, cx| {
            let editor = cx.new(|cx| OfficeView::workbook_tab(Some(workbook), w, cx));
            editors.push(editor.clone());
            cx.new(|cx| Root::new(editor, w, cx))
        })?;
        windows.push(handle);
    }
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(editors.iter().all(|editor| {
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .recalculated_cells()
                == 0
        }));
    });
    cx.update_window(windows[0].into(), |_, w, cx| {
        editors[0].update(cx, |view, cx| view.sheets.grid.focus(w, cx));
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(Keystroke::parse("f9").unwrap(), cx);
    })?;
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(editors.iter().all(|editor| {
            editor
                .read(cx)
                .workbook_session()
                .unwrap()
                .recalculated_cells()
                == 1
        }));
    });
    let (cut, paste) = if cfg!(target_os = "macos") {
        ("cmd-x", "cmd-v")
    } else {
        ("ctrl-x", "ctrl-v")
    };
    cx.update_window(windows[0].into(), |_, w, cx| {
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(Keystroke::parse(cut).unwrap(), cx);
    })?;
    cx.update_window(windows[1].into(), |_, w, cx| {
        editors[1].update(cx, |view, cx| {
            view.go_to_range((0, 1, 1), (0, 1, 1), w, cx);
            view.sheets.grid.focus(w, cx);
        });
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(Keystroke::parse(paste).unwrap(), cx);
    })?;
    cx.run_until_parked();
    cx.update(|cx| {
        let source = editors[0].read(cx).workbook_session().unwrap();
        let destination = editors[1].read(cx).workbook_session().unwrap();
        assert!(source.grid_cell(0, 0, 0).unwrap().is_none());
        let cell = destination.cell(0, 1, 1).unwrap();
        assert_eq!(cell.formula.as_deref(), Some("1+2"));
        assert_eq!(cell.value.unwrap().text, "3");
    });
    Ok(())
}
