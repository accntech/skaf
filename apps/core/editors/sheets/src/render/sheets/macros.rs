use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    ClipboardItem, Context, ListHorizontalSizingBehavior, Window, div, prelude::*, px, uniform_list,
};
use gpui_component::WindowExt as _;
use ui::{action_button, col};

use super::OfficeView;

impl OfficeView {
    pub(super) fn open_sheet_macros(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_navigation(cx) {
            return;
        }
        let Some(book) = self.workbook_session().cloned() else {
            return;
        };
        self.run(
            w,
            cx,
            move || Ok(book.visible_macros()?),
            |_, macros, w, cx| {
                let macros = Rc::new(macros);
                let selected = Rc::new(Cell::new(0usize));
                w.open_dialog(cx, move |dialog, _, app| {
                    let colors = ui::palette(app);
                    let mut body = col().gap_2();
                    if let Some(procedure) = macros.get(selected.get()) {
                        let choices = macros.clone();
                        let list_selection = selected.clone();
                        let list = uniform_list(
                            "sheets-macro-list",
                            macros.len(),
                            move |visible: Range<usize>, _, _| {
                                visible
                                    .map(|index| {
                                        let procedure = &choices[index];
                                        let label =
                                            format!("{}.{}", procedure.module, procedure.name);
                                        let select = list_selection.clone();
                                        action_button(
                                            ("sheets-macro", index),
                                            label.clone(),
                                            move |_, w, _| {
                                                select.set(index);
                                                w.refresh();
                                            },
                                        )
                                        .selected(list_selection.get() == index)
                                        .labeled("", label)
                                        .h(px(28.))
                                        .w_full()
                                        .justify_start()
                                    })
                                    .collect::<Vec<_>>()
                            },
                        )
                        .h(px(28. * macros.len().min(5) as f32))
                        .w_full();
                        let code = macros.clone();
                        let code_index = selected.get();
                        let mut offset = 0;
                        let lines = procedure
                            .source
                            .split_inclusive('\n')
                            .map(|line| {
                                let start = offset;
                                offset += line.len();
                                start..start + line.trim_end_matches(['\r', '\n']).len()
                            })
                            .collect::<Vec<_>>();
                        let source = uniform_list(
                            ("sheets-macro-source", code_index),
                            lines.len(),
                            move |visible: Range<usize>, _, _| {
                                let source = &code[code_index].source;
                                visible
                                    .map(|index| {
                                        div()
                                            .px_2()
                                            .h(px(20.))
                                            .text_size(px(13.))
                                            .font_family("monospace")
                                            .whitespace_nowrap()
                                            .child(source[lines[index].clone()].to_owned())
                                    })
                                    .collect::<Vec<_>>()
                            },
                        )
                        .with_horizontal_sizing_behavior(
                            ListHorizontalSizingBehavior::Unconstrained,
                        )
                        .h(px(232.))
                        .w_full()
                        .bg(colors.soft);
                        body = body.child(list).child(source);
                    } else {
                        body = body.child("This workbook has no visible public VBA procedures.");
                    }
                    let enabled = !macros.is_empty();
                    let button = if enabled {
                        let selected = selected.clone();
                        let code = macros.clone();
                        action_button("sheets-macros-copy", "Copy Source", move |_, _, cx| {
                            if let Some(procedure) = code.get(selected.get()) {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    procedure.source.clone(),
                                ));
                            }
                        })
                        .labeled("copy", "Copy Source")
                    } else {
                        action_button("sheets-macros-done", "Done", |_, w, cx| w.close_dialog(cx))
                            .labeled("", "Done")
                    };
                    ui::dialog::form(
                        dialog,
                        "sheets-macros",
                        "View Macros",
                        body,
                        button.primary(),
                        colors,
                    )
                    .width(px(if enabled { 620. } else { 395. }))
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, size};

    use crate::Root;

    #[gpui::test]
    fn view_macros_opens_read_only_dialog_for_workbooks_without_vba(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            ui::init(cx);
            cx.set_reduce_motion(true);
        });
        let mut editor = None;
        let window = cx.open_window(size(px(1100.), px(680.)), |w, cx| {
            let view = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(view.clone());
            Root::new(view, w, cx)
        });
        let editor = editor.unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        visual.update(|w, cx| {
            editor.update(cx, |view, cx| view.open_sheet_macros(w, cx));
        });
        visual.run_until_parked();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        assert!(visual.debug_bounds("sheets-macros").is_some());
        assert!(visual.debug_bounds("sheets-macros-done").is_some());
        assert!(visual.debug_bounds("sheets-macros-copy").is_none());
    }
}
