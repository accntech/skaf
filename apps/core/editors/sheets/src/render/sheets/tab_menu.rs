use std::{cell::Cell, rc::Rc};

use desktop_shell::controls::custom_color::draft_palette;
use gpui::{prelude::*, *};
use gpui_base::actions::Cancel;
use gpui_base::input::{InputAccessibility, InputEditorStyle};
use gpui_component::{
    WindowExt as _,
    input::{Enter, InputEvent},
};
use skaf_sheets_engine::{SheetVisibility, WorkbookSession};
use ui::color::{STANDARD_COLORS, palette_heading, parse_hex, theme_name};
use ui::{Button, Checkbox, Colors, InputState, action_button, col, row};

use super::{
    MAX_SHEET_TAB_WIDTH, MIN_ACTIVE_TAB_WIDTH, OfficeView, PopupMenu, PopupMenuItem,
    SHEET_BACKGROUND, SHEET_FOREGROUND, SheetTool, selected_sheet_tab_surface,
};
use crate::document::{Contents, Edits};
use crate::render::sheet_format::colors::theme_color;

mod commands;
mod move_copy;
#[cfg(test)]
mod tests;

pub(super) struct SheetRename {
    pub(super) sheet: usize,
    pub(super) input: Entity<InputState>,
    width: Pixels,
    invalid: bool,
}

impl OfficeView {
    pub(super) fn can_edit_sheet_tabs(&self, cx: &App) -> bool {
        !self.busy()
            && !self.draft_changed(cx)
            && !self.browsing_formula_sheet()
            && !self.sheets.grid.inline_active()
            && !self.sheets.grid.resizing()
    }

    pub(super) fn extend_worksheet_group(
        &mut self,
        sheet: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_sheet_tabs(cx)
            || !self.worksheet_is_visible(sheet)
            || !self
                .workbook_session()
                .is_some_and(|book| book.has_cell_grid(sheet))
        {
            return;
        }
        let anchor = self.index;
        self.set_worksheet_group(Some(anchor.min(sheet)..=anchor.max(sheet)));
        self.sheets.grid.focus(w, cx);
        cx.notify();
    }

    pub(super) fn begin_sheet_rename(
        &mut self,
        sheet: usize,
        select_all: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        let Some(book) = self
            .workbook_session()
            .filter(|book| book.can_edit_sheet_structure())
        else {
            return;
        };
        let Some(name) = book.sheet_names().get(sheet).cloned() else {
            return;
        };
        let width = self
            .visible_worksheet_indices()
            .position(|index| index == sheet)
            .and_then(|slot| self.sheets.tabs.bounds_for_item(slot))
            .map_or(MIN_ACTIVE_TAB_WIDTH, |bounds| bounds.size.width)
            .clamp(MIN_ACTIVE_TAB_WIDTH, MAX_SHEET_TAB_WIDTH);
        self.select_sheet(sheet, w, cx);
        if self.index != sheet {
            return;
        }
        self.status = None;

        let ink = rgb(SHEET_FOREGROUND);
        let input = cx.new(|cx| {
            let mut input = InputState::new(w, cx).default_value(name);
            input.set_accessibility(
                InputAccessibility::new(Some(Role::TextInput))
                    .with_label(Some("Worksheet name".into())),
            );
            input.set_editor_style(InputEditorStyle {
                foreground: ink.into(),
                background: rgb(SHEET_BACKGROUND).into(),
                caret: ink.opacity(0.65).into(),
                selection: ink.opacity(0.24).into(),
                ..InputEditorStyle::default()
            });
            input
        });
        cx.subscribe_in(&input, w, |view, input, event, _, cx| {
            let Some(rename) = view
                .sheets
                .rename
                .as_mut()
                .filter(|rename| rename.input == *input)
            else {
                return;
            };
            match event {
                InputEvent::Change if rename.invalid => {
                    rename.invalid = false;
                    view.status = None;
                    cx.notify();
                }
                InputEvent::Blur => view.close_sheet_rename(cx),
                _ => {}
            }
        })
        .detach();
        input.update(cx, |input, cx| {
            input.focus(w, cx);
            if select_all {
                input.select_all(w, cx);
            } else {
                input.set_selected_range(0..0, cx);
            }
        });
        self.sheets.rename = Some(SheetRename {
            sheet,
            input,
            width,
            invalid: false,
        });
        cx.notify();
    }

    fn apply_sheet_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = self.sheets.rename.as_ref() else {
            return;
        };
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        let name = rename.input.read(cx).value();
        match book.rename_sheet(rename.sheet, &name) {
            Ok(changed) => {
                self.close_sheet_rename(cx);
                if changed {
                    self.publish_sheet_tabs(book);
                    self.refresh_input(w, cx);
                    self.refresh_sheet_results(w, cx);
                }
                self.sheets.grid.focus(w, cx);
            }
            Err(error) => {
                if let Some(rename) = &mut self.sheets.rename {
                    rename.invalid = true;
                }
                self.status = Some((true, error.to_string()));
                cx.notify();
            }
        }
    }

    fn close_sheet_rename(&mut self, cx: &mut Context<Self>) {
        if self
            .sheets
            .rename
            .take()
            .is_some_and(|rename| rename.invalid)
        {
            self.status = None;
        }
        cx.notify();
    }

    pub(super) fn sheet_rename_field(
        &self,
        rename: &SheetRename,
        c: Colors,
        tab_color: Option<Rgba>,
        cx: &Context<Self>,
    ) -> Div {
        row()
            .debug_selector(|| "worksheet-tab-rename".into())
            .relative()
            .w(rename.width)
            .h_full()
            .flex_none()
            .items_center()
            .pl(px(20.))
            .pr(px(6.))
            .on_action(cx.listener(|view, _: &Enter, w, cx| {
                w.prevent_default();
                view.apply_sheet_rename(w, cx);
            }))
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, w, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => view.apply_sheet_rename(w, cx),
                    "escape" => {
                        view.close_sheet_rename(cx);
                        view.sheets.grid.focus(w, cx);
                    }
                    _ => return,
                }
                w.prevent_default();
                cx.stop_propagation();
            }))
            .child(selected_sheet_tab_surface(tab_color, c.line))
            .child(
                div()
                    .relative()
                    .debug_selector(|| "worksheet-tab-rename-input".into())
                    .flex_1()
                    .min_w_0()
                    .h(px(18.))
                    .overflow_hidden()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(SHEET_FOREGROUND))
                    .child(rename.input.clone()),
            )
    }

    pub(super) fn publish_sheet_tabs(&mut self, book: WorkbookSession) {
        if let Some(opened) = &mut self.opened {
            opened.contents = Contents::Workbook {
                names: book.sheet_names().to_vec(),
            };
            let previous = std::mem::replace(&mut opened.edits, Edits::Workbook(book));
            let weight = previous.snapshot_weight();
            self.history.apply(previous, weight);
        }
    }

    pub(super) fn sheet_tab_menu(
        &self,
        sheet: usize,
        c: Colors,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let editor = cx.weak_entity();
        move |menu, w, cx| {
            let Some(entity) = editor.upgrade() else {
                return menu;
            };
            let view = entity.read(cx);
            let Some(book) = view.workbook_session() else {
                return menu;
            };
            let editable = view.can_edit_sheet_tabs(cx);
            let structure = editable && book.can_edit_sheet_structure();
            let names = book.sheet_names().to_vec();
            let can_color = editable && book.can_set_sheet_tab_color(sheet);
            let theme = *book.theme_colors();
            let selected_color = book.sheet_tab_color(sheet);
            let contrast = view.sheets.tab_color_high_contrast.clone();
            let can_copy = structure && book.can_copy_sheet(sheet);
            let can_delete = structure && book.can_delete_sheet(sheet);
            let can_hide = structure && book.can_hide_sheet(sheet);
            let protected = book.sheet_protected(sheet);
            let can_protect = editable
                && book.has_cell_grid(sheet)
                && (!protected || book.can_unprotect_sheet(sheet));
            let hidden = names
                .iter()
                .enumerate()
                .filter(|(index, _)| book.sheet_visibility(*index) == Some(SheetVisibility::Hidden))
                .map(|(index, name)| (index, name.clone()))
                .collect::<Vec<_>>();
            let grouped = view.sheets.worksheet_group.is_some();
            let can_group = editable
                && book.has_cell_grid(sheet)
                && (grouped
                    || view
                        .visible_worksheet_indices()
                        .filter(|&index| book.has_cell_grid(index))
                        .nth(1)
                        .is_some());
            let fill_enabled = [SheetTool::FillDown, SheetTool::FillRight]
                .map(|tool| editable && view.index == sheet && tool.enabled(view, cx));
            let menu = menu
                .accessibility_label("Worksheet tab actions")
                .item(tab_item(
                    &editor,
                    "Insert Sheet",
                    structure,
                    move |v, w, cx| v.insert_sheet_before(sheet, w, cx),
                ))
                .item(tab_item(&editor, "Delete", can_delete, move |v, w, cx| {
                    v.confirm_delete_sheet(sheet, w, cx)
                }))
                .item(tab_item(&editor, "Rename", structure, move |v, w, cx| {
                    v.begin_sheet_rename(sheet, false, w, cx)
                }));
            let menu = menu
                .item(tab_item(
                    &editor,
                    "Move or Copy…",
                    structure && (names.len() > 1 || can_copy),
                    move |view, w, cx| view.open_move_or_copy(sheet, w, cx),
                ))
                .item(tab_item(
                    &editor,
                    if protected {
                        "Unprotect Sheet"
                    } else {
                        "Protect Sheet…"
                    },
                    can_protect,
                    move |v, w, cx| v.change_worksheet_protection(sheet, !protected, w, cx),
                ));
            let menu = if can_color {
                let choose_editor = editor.clone();
                let choose = Rc::new(move |color, w: &mut Window, cx: &mut App| {
                    let _ = choose_editor
                        .update(cx, |v, cx| v.change_sheet_tab_color(sheet, color, w, cx));
                });
                menu.submenu("Tab Color", w, cx, move |menu, w, _| {
                    tab_colors(
                        menu,
                        w,
                        c,
                        theme,
                        selected_color,
                        contrast.clone(),
                        choose.clone(),
                    )
                })
            } else {
                menu.item(PopupMenuItem::new("Tab Color").disabled(true))
            };
            let menu =
                menu.separator()
                    .item(tab_item(&editor, "Hide", can_hide, move |v, w, cx| {
                        v.set_worksheet_visibility(sheet, SheetVisibility::Hidden, w, cx);
                    }));
            let unhide_editor = editor.clone();
            let menu = if structure && !hidden.is_empty() {
                menu.submenu("Unhide…", w, cx, move |menu, w, _| {
                    hidden.iter().fold(
                        menu.max_h((w.viewport_size().height - px(60.)).max(px(100.)))
                            .scrollable(true),
                        |menu, (index, name)| {
                            let index = *index;
                            menu.item(tab_item(
                                &unhide_editor,
                                name.clone(),
                                true,
                                move |v, w, cx| {
                                    v.set_worksheet_visibility(
                                        index,
                                        SheetVisibility::Visible,
                                        w,
                                        cx,
                                    );
                                },
                            ))
                        },
                    )
                })
            } else {
                menu.item(PopupMenuItem::new("Unhide…").disabled(true))
            };
            let fill_editor = editor.clone();
            menu.separator()
                .item(tab_item(
                    &editor,
                    if grouped {
                        "Ungroup Sheets"
                    } else {
                        "Select All Sheets"
                    },
                    can_group,
                    move |v, w, cx| v.group_worksheets(sheet, !grouped, w, cx),
                ))
                .separator()
                .submenu("AutoFill", w, cx, move |mut menu, _, _| {
                    for (tool, enabled) in [SheetTool::FillDown, SheetTool::FillRight]
                        .into_iter()
                        .zip(fill_enabled)
                    {
                        menu = menu.item(tab_item(
                            &fill_editor,
                            tool.label(),
                            enabled,
                            move |v, w, cx| tool.invoke(v, w, cx),
                        ));
                    }
                    menu
                })
        }
    }

    fn insert_sheet_before(&mut self, sheet: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        let Some(mut book) = self
            .workbook_session()
            .filter(|book| book.can_edit_sheet_structure())
            .cloned()
        else {
            return;
        };
        let old_names = book.sheet_names().to_vec();
        if let Ok(from) = book.add_sheet()
            && book.move_sheet(from, sheet).is_ok()
        {
            let active = self.remap_sheet_views(&old_names, book.sheet_names());
            self.publish_sheet_tabs(book);
            self.set_worksheet_grouped(false);
            self.index = active;
            self.restore_sheet_view(sheet, w, cx);
            self.sheets.grid.focus(w, cx);
            self.refresh_sheet_results(w, cx);
            cx.notify();
        }
    }

    fn change_sheet_tab_color(
        &mut self,
        sheet: usize,
        color: Option<u32>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_sheet_tabs(cx) {
            return;
        }
        let Some(mut book) = self.workbook_session().cloned() else {
            return;
        };
        if let Ok(true) = book.set_sheet_tab_color(sheet, color) {
            self.publish_sheet_tabs(book);
            self.refresh_sheet_results(w, cx);
            cx.notify();
        }
    }
}

fn tab_item(
    editor: &WeakEntity<OfficeView>,
    label: impl Into<SharedString>,
    enabled: bool,
    action: impl Fn(&mut OfficeView, &mut Window, &mut Context<OfficeView>) + 'static,
) -> PopupMenuItem {
    let editor = editor.clone();
    PopupMenuItem::new(label)
        .disabled(!enabled)
        .on_click(move |_, w, cx| {
            let _ = editor.update(cx, |view, cx| action(view, w, cx));
        })
}

type ChooseColor = Rc<dyn Fn(Option<u32>, &mut Window, &mut App)>;

fn tab_colors(
    menu: PopupMenu,
    w: &Window,
    c: Colors,
    theme: [u32; 12],
    selected: Option<u32>,
    contrast: Rc<Cell<bool>>,
    choose: ChooseColor,
) -> PopupMenu {
    let clear = choose.clone();
    let theme_choose = choose.clone();
    let standard_choose = choose.clone();
    let contrast_checkbox = contrast.clone();
    let theme_contrast = contrast.clone();
    let standard_contrast = contrast.clone();
    let contrast_keyboard = contrast.clone();
    menu.min_w(px(250.))
        .max_h((w.viewport_size().height - px(60.)).max(px(100.)))
        .scrollable(true)
        .item(
            PopupMenuItem::element(move |_, _| {
                let preference = contrast_checkbox.clone();
                row()
                    .debug_selector(|| "worksheet-color-contrast".into())
                    .child(
                        Checkbox::new(
                            "tab-color-high-contrast",
                            "High Contrast Only",
                            preference.get(),
                            move |checked, w, cx| {
                                cx.stop_propagation();
                                w.prevent_default();
                                preference.set(*checked);
                                w.refresh();
                            },
                        )
                        .text_sm(),
                    )
            })
            .accessibility_label("High Contrast Only")
            .on_click(move |_, _, _| contrast_keyboard.set(!contrast_keyboard.get())),
        )
        .item(PopupMenuItem::new("No Color").on_click(move |_, w, cx| clear(None, w, cx)))
        .separator()
        .item(
            PopupMenuItem::element(move |_, _| {
                col()
                    .gap(px(3.))
                    .child(palette_heading("Theme Colors", c))
                    .children((0..=5).map(|shade| {
                        row()
                            .gap(px(1.))
                            .children(theme[..10].iter().enumerate().map(|(index, &color)| {
                                let label = if shade == 0 {
                                    theme_name(index)
                                } else {
                                    format!("{}, shade {shade}", theme_name(index))
                                };
                                let color = theme_color(color, shade);
                                swatch(
                                    ("tab-theme", shade * 10 + index),
                                    label,
                                    color,
                                    selected,
                                    !theme_contrast.get() || tab_color_has_contrast(color, c),
                                    &theme_choose,
                                )
                            }))
                    }))
            })
            .without_hover_highlight()
            .accessibility_label("Theme Colors"),
        )
        .item(
            PopupMenuItem::element(move |_, _| {
                col()
                    .gap(px(3.))
                    .child(palette_heading("Standard Colors", c))
                    .child(
                        row()
                            .gap(px(1.))
                            .children(STANDARD_COLORS.into_iter().enumerate().map(
                                |(index, (label, color))| {
                                    swatch(
                                        ("tab-standard", index),
                                        label.into(),
                                        color,
                                        selected,
                                        !standard_contrast.get()
                                            || tab_color_has_contrast(color, c),
                                        &standard_choose,
                                    )
                                },
                            )),
                    )
            })
            .without_hover_highlight()
            .accessibility_label("Standard Colors"),
        )
        .separator()
        .item(
            PopupMenuItem::new("More Colors…").on_click(move |_, w, cx| {
                let choose = choose.clone();
                let high_contrast = contrast.get();
                w.defer(cx, move |w, cx| {
                    open_custom_color(selected, choose, high_contrast, c, w, cx)
                });
            }),
        )
}

fn swatch(
    id: (&'static str, usize),
    label: String,
    color: u32,
    selected: Option<u32>,
    enabled: bool,
    choose: &ChooseColor,
) -> Button {
    let choose = choose.clone();
    let label = format!("{label} · #{color:06X}");
    action_button(id, label.clone(), move |_, w, cx| {
        cx.stop_propagation();
        w.dispatch_action(Box::new(Cancel), cx);
        choose(Some(color), w, cx);
    })
    .debug_selector(move || format!("{}-{}", id.0, id.1))
    .tip(label)
    .size(px(22.))
    .color_option(rgb(color), px(17.), false)
    .enabled(enabled)
    .when(!enabled, |swatch| swatch.opacity(0.25))
    .selected(selected == Some(color))
}

fn tab_color_has_contrast(color: u32, c: Colors) -> bool {
    [c.bg, rgb(super::SHEET_BACKGROUND)]
        .into_iter()
        .all(|background| ui::theme::contrast_ratio(rgb(color), background) >= 3.)
}

fn open_custom_color(
    selected: Option<u32>,
    choose: ChooseColor,
    high_contrast: bool,
    c: Colors,
    w: &mut Window,
    cx: &mut App,
) {
    let value = selected.map_or_else(String::new, |color| format!("#{color:06X}"));
    let input = cx.new(|cx| {
        InputState::new(w, cx)
            .placeholder("#RRGGBB")
            .default_value(value)
    });
    let handle = w.window_handle();
    cx.subscribe(&input, move |_, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            let _ = handle.update(cx, |_, w, _| w.refresh());
        }
    })
    .detach();
    w.open_dialog(cx, move |dialog, _, cx| {
        let color = parse_hex(&input.read(cx).value());
        let allowed = |color| !high_contrast || tab_color_has_contrast(color, c);
        let valid = color.filter(|&color| allowed(color));
        let choose = choose.clone();
        let body = col()
            .gap_2()
            .text_size(px(14.))
            .line_height(px(20.))
            .child("Hex color")
            .child(
                ui::field(&input, false, |input| input.aria_label("Hex color"))
                    .m(px(-ui::FIELD_GUTTER)),
            )
            .when(high_contrast, |body| {
                body.child("Choose a color that stands out against the worksheet tabs.")
            })
            .child(draft_palette(&input, color, allowed));
        let apply = action_button("apply-custom-tab-color", "Apply", move |_, w, cx| {
            if let Some(color) = valid {
                w.close_dialog(cx);
                choose(Some(color), w, cx);
            }
        })
        .enabled(valid.is_some())
        .primary()
        .labeled("", "Apply");
        ui::dialog::form(dialog, "worksheet-tab-color", "Tab Color", body, apply, c)
            .width(px(300.))
            .overlay_closable(true)
    });
}
