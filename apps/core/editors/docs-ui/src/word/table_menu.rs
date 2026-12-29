use super::{clipboard_menu::Target, *};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use serde_json::{Value, json};

type Choice = (&'static str, &'static str, &'static str, Value, bool);

fn item<Editor: crate::Host>(
    choice: Choice,
    editor: &WeakEntity<Editor>,
    target: &Rc<Target>,
) -> PopupMenuItem {
    let (label, symbol, command, params, enabled) = choice;
    let editor = editor.clone();
    let target = target.clone();
    PopupMenuItem::new(label)
        .icon(icon(symbol, 15.))
        .disabled(!enabled)
        .on_click(move |_, w, cx| {
            let _ = editor.update(cx, |editor, cx| {
                if target.activate(editor, w, cx) && editor.word_command_enabled(command) {
                    editor.run_word(command, params.clone(), w, cx);
                }
            });
        })
}

fn submenu<const N: usize, Editor: crate::Host>(
    menu: PopupMenu,
    (label, symbol): (&'static str, &'static str),
    choices: [Choice; N],
    editor: &WeakEntity<Editor>,
    target: &Rc<Target>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let editor = editor.clone();
    let target = target.clone();
    menu.submenu_with_icon(Some(icon(symbol, 15.)), label, w, cx, move |menu, _, _| {
        choices.iter().cloned().fold(menu, |menu, choice| {
            menu.item(item(choice, &editor, &target))
        })
    })
}

pub(super) fn build<Editor: crate::Host>(
    mut menu: PopupMenu,
    editor: &WeakEntity<Editor>,
    target: &Rc<Target>,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some((path, row, column)) = target.position().path.cell() else {
        return menu;
    };
    let Some(view) = editor.upgrade() else {
        return menu;
    };
    let Some(tab) = view.read(cx).word() else {
        return menu;
    };
    let Some(table) = tab.session.doc.table(target.position().story, &path) else {
        return menu;
    };
    let selected = if target.keeps_selection() {
        skaf_docs::selected_cells(&tab.session)
    } else {
        vec![(row, column)]
    };
    let mut cells_per_row = std::collections::BTreeMap::new();
    for (r, _) in &selected {
        *cells_per_row.entry(*r).or_insert(0) += 1;
    }
    let can_delete_cells = !selected.is_empty()
        && cells_per_row
            .iter()
            .all(|(&r, &count)| table.rows.get(r).is_some_and(|row| count < row.cells.len()));
    let writable = !tab.storage.read_only();
    let plain = |label, symbol, command| (label, symbol, command, json!({}), writable);
    menu = menu
        .accessibility_label("Table cell actions")
        .min_w(px(176.));
    if writable {
        menu = submenu(
            menu,
            ("Insert", "plus"),
            [
                plain("Row Above", "arrow-up", "table.insertRowAbove"),
                plain("Row Below", "arrow-down", "table.insertRowBelow"),
                plain("Column Left", "arrow-left", "table.insertColumnLeft"),
                plain("Column Right", "arrow-right", "table.insertColumnRight"),
            ],
            editor,
            target,
            w,
            cx,
        );
        menu = submenu(
            menu,
            ("Delete", "trash"),
            [
                (
                    "Cells",
                    "grid-2x2",
                    "table.deleteCells",
                    json!({"selection": true}),
                    can_delete_cells,
                ),
                plain("Rows", "table", "table.deleteRow"),
                plain("Columns", "columns-3", "table.deleteColumn"),
                plain("Table", "table", "table.deleteTable"),
            ],
            editor,
            target,
            w,
            cx,
        );
        if selected.len() > 1 {
            menu = menu.item(item(
                plain("Merge Cells", "merge", "table.merge"),
                editor,
                target,
            ));
        }
        let weak = editor.clone();
        let clicked = target.clone();
        menu = menu
            .item(
                PopupMenuItem::new("Split Cells…")
                    .icon(icon("panel-left", 15.))
                    .on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |editor, cx| {
                            if clicked.activate(editor, w, cx) {
                                editor.begin_table_cell_split(w, cx);
                            }
                        });
                    }),
            )
            .separator();
        menu = submenu(
            menu,
            ("Cell Alignment", "position"),
            [
                ("Top", "position-top-center", "top"),
                ("Middle", "position-middle-center", "center"),
                ("Bottom", "position-bottom-center", "bottom"),
            ]
            .map(|(label, symbol, value)| {
                (
                    label,
                    symbol,
                    "table.properties",
                    json!({"valign": value}),
                    true,
                )
            }),
            editor,
            target,
            w,
            cx,
        );
        menu = submenu(
            menu,
            ("AutoFit", "move-horizontal"),
            [
                ("Fit to Contents", "text-align-start", "contents"),
                ("Fit to Page", "fit-page", "window"),
                ("Fixed Widths", "columns-3", "fixed"),
            ]
            .map(|(label, symbol, mode)| {
                (label, symbol, "table.autofit", json!({"mode": mode}), true)
            }),
            editor,
            target,
            w,
            cx,
        );
    }

    let editor = editor.clone();
    let target = target.clone();
    menu.item(
        PopupMenuItem::new("Table Format…")
            .icon(icon("table", 15.))
            .on_click(move |_, w, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    if target.activate(editor, w, cx)
                        && let Some(tab) = editor.word_mut()
                    {
                        tab.show_table_panel(crate::ui::compact_workspace(f32::from(
                            w.viewport_size().width,
                        )));
                        cx.notify();
                    }
                });
            }),
    )
}
