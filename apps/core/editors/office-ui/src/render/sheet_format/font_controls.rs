//! Connect the shared typography controls to a selected range of cells.
use std::sync::Arc;

use desktop_shell::controls::{font_family, font_size};
use gpui::{prelude::*, *};
use gpui_component::input::InputEvent;
use ui::{InputState, chrome::toolbar_dropdown};

use super::{FONT_SIZES, StyleTarget};

#[derive(IntoElement)]
pub(super) struct FontFamilyControl {
    pub id: SharedString,
    pub current: Option<String>,
    pub width: Option<Pixels>,
    pub enabled: bool,
    pub target: StyleTarget,
}

impl RenderOnce for FontFamilyControl {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = w.use_keyed_state((ElementId::from(self.id.clone()), "family"), cx, |_, _| {
            None::<font_family::Picker>
        });
        let trigger = toolbar_dropdown(
            self.id.clone(),
            "Font family",
            self.current.as_deref().unwrap_or("Mixed fonts").to_owned(),
            self.width.unwrap_or(px(142.)),
            self.enabled,
        )
        .when(self.width.is_none(), |trigger| trigger.w_full());
        if !self.enabled {
            return trigger.into_any_element();
        }
        let picker = state.read(cx).clone();
        let id = self.id;
        let popup = font_family::popover(
            SharedString::from(format!("{id}-picker")),
            trigger,
            picker.as_ref(),
            cx,
        )
        .when(self.width.is_none(), |popup| {
            popup.trigger_style(div().w_full().style().clone())
        });
        popup
            .on_open_change(w.listener_for(&state, move |picker, open: &bool, w, cx| {
                if *open {
                    let entity = font_family::new_picker(
                        id.clone(),
                        self.current.clone().unwrap_or_default(),
                        false,
                        font_family::PickerLayout {
                            width: font_family::PANEL_WIDTH,
                            header_height: font_family::HEADER_HEIGHT,
                            height: font_family::picker_height,
                        },
                        &["Calibri", "Aptos", "Courier New"],
                        w,
                        cx,
                    );
                    let target = self.target.clone();
                    cx.subscribe_in(
                        &entity,
                        w,
                        move |picker, source, family: &SharedString, w, cx| {
                            if picker.as_ref() != Some(source) {
                                return;
                            }
                            *picker = None;
                            let family = family.to_string();
                            target.apply(
                                Arc::new(move |style| style.font.family = Some(family.clone())),
                                w,
                                cx,
                            );
                            cx.notify();
                        },
                    )
                    .detach();
                    w.focus(&entity.focus_handle(cx), cx);
                    *picker = Some(entity);
                } else if let Some(entity) = picker.take()
                    && entity.focus_handle(cx).is_focused(w)
                {
                    self.target.restore_focus(w, cx);
                }
                cx.notify();
            }))
            .into_any_element()
    }
}

struct SizeEditor {
    input: Entity<InputState>,
    current: Option<f32>,
    target: StyleTarget,
    edit: Option<(StyleTarget, Option<f32>)>,
    presets: font_size::Presets,
    syncing: bool,
}

impl SizeEditor {
    fn begin(&mut self) {
        if self.edit.is_none() {
            self.edit = Some((self.target.clone(), self.current));
        }
    }

    fn set_value(&mut self, value: String, w: &mut Window, cx: &mut Context<Self>) {
        self.syncing = true;
        self.input
            .update(cx, |input, cx| input.set_value(value, w, cx));
        self.syncing = false;
    }

    fn focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.begin();
        self.input.update(cx, |input, cx| {
            input.focus(w, cx);
            input.select_all(w, cx);
        });
        cx.notify();
    }

    fn commit(&mut self, refocus: bool, w: &mut Window, cx: &mut Context<Self>) {
        let draft = self.input.read(cx).value();
        let size = parse_size(&draft);
        if refocus && size.is_none() && !draft.trim().is_empty() {
            return;
        }
        let size = size.filter(|_| {
            self.edit
                .as_ref()
                .is_some_and(|(_, original)| draft.as_str() != size_text(*original))
        });
        self.finish(size, refocus, w, cx);
    }

    fn finish(&mut self, size: Option<f32>, refocus: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some((target, original)) = self.edit.take() else {
            return;
        };
        self.presets.dismiss();
        let changed = size.filter(|size| Some(*size) != original);
        self.set_value(size_text(changed.or(original)), w, cx);
        if let Some(size) = changed {
            target.apply_with_focus(
                Arc::new(move |style| style.font.size_pt = Some(size)),
                refocus,
                w,
                cx,
            );
        } else if refocus {
            target.restore_focus(w, cx);
        }
        cx.notify();
    }

    fn action(&mut self, action: font_size::Action, w: &mut Window, cx: &mut Context<Self>) {
        match action {
            font_size::Action::Focus => self.focus(w, cx),
            font_size::Action::Toggle if self.presets.is_open() => self.commit(true, w, cx),
            font_size::Action::Toggle => {
                self.presets.show(
                    self.current
                        .and_then(|size| font_size::preset_index(&FONT_SIZES, size)),
                );
                self.focus(w, cx);
            }
            font_size::Action::Commit(refocus) => self.commit(refocus, w, cx),
            font_size::Action::Cancel => self.finish(None, true, w, cx),
            font_size::Action::Choose(size) => self.finish(Some(size), true, w, cx),
            font_size::Action::Step(forward) => {
                self.begin();
                if let Some(size) = self.presets.step(&FONT_SIZES, self.current, forward) {
                    self.set_value(font_size::format_size(size), w, cx);
                    self.input.update(cx, |input, cx| input.select_all(w, cx));
                }
                cx.notify();
            }
        }
    }
}

const MAX_SIZE: f32 = 409.;

fn size_text(size: Option<f32>) -> String {
    size.map(font_size::format_size).unwrap_or_default()
}

fn parse_size(text: &str) -> Option<f32> {
    font_size::parse_size(text, MAX_SIZE)
}

#[derive(IntoElement)]
pub(super) struct FontSizeControl {
    pub id: SharedString,
    pub current: Option<f32>,
    pub width: Option<Pixels>,
    pub enabled: bool,
    pub target: StyleTarget,
}

impl RenderOnce for FontSizeControl {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = w.use_keyed_state((ElementId::from(self.id.clone()), "size"), cx, |w, cx| {
            let input = cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder("Mixed")
                    .validate(|text, _| font_size::valid_draft(text))
            });
            cx.subscribe_in(&input, w, |editor: &mut SizeEditor, input, event, w, cx| {
                match event {
                    InputEvent::Focus => {
                        editor.begin();
                        input.update(cx, |input, cx| input.select_all(w, cx));
                    }
                    InputEvent::Change
                        if !editor.syncing && input.focus_handle(cx).is_focused(w) =>
                    {
                        editor.begin();
                        let preset = parse_size(&input.read(cx).value())
                            .and_then(|size| font_size::preset_index(&FONT_SIZES, size));
                        editor.presets.highlight(preset);
                    }
                    InputEvent::PressEnter { .. } => editor.commit(true, w, cx),
                    InputEvent::Blur => editor.commit(false, w, cx),
                    _ => return,
                }
                cx.notify();
            })
            .detach();
            SizeEditor {
                input,
                current: self.current,
                target: self.target.clone(),
                edit: None,
                presets: font_size::Presets::default(),
                syncing: false,
            }
        });
        state.update(cx, |editor, cx| {
            editor.target = self.target;
            editor.current = self.current;
            if editor.edit.is_none() && !editor.input.focus_handle(cx).is_focused(w) {
                let text = size_text(self.current);
                if editor.input.read(cx).value().as_str() != text {
                    editor.set_value(text, w, cx);
                }
            }
        });
        let editor = state.read(cx);
        let control = font_size::Control {
            id: self.id,
            toggle_suffix: "options",
            input: &editor.input,
            current: self.current,
            width: self.width,
            enabled: self.enabled,
            is_open: editor.presets.is_open(),
            active: editor.presets.active(),
            scroll: editor.presets.scroll.clone(),
            sizes: &FONT_SIZES,
            max_size: MAX_SIZE,
        };
        control.render(w, cx, move |action, w, cx| {
            state.update(cx, |editor, cx| editor.action(action, w, cx));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::parse_size;
    use crate::{
        OfficeView, Root,
        document::{Edits, Target},
    };
    use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, point, px, size};
    use gpui_component::WindowExt as _;

    #[test]
    fn editable_point_size_accepts_decimals_and_checks_excel_bounds() {
        assert_eq!(parse_size(" 13.5 "), Some(13.5));
        assert_eq!(parse_size("1"), Some(1.));
        assert_eq!(parse_size("409"), Some(409.));
        for value in ["0", "410", "NaN", "inf", "abc", ""] {
            assert_eq!(parse_size(value), None);
        }
    }

    #[gpui::test]
    fn sheet_font_controls_step_mixed_sizes_edit_points_and_search_families(
        cx: &mut TestAppContext,
    ) {
        cx.update(ui::init);
        let mut editor = None;
        let window = cx.open_window(size(px(1440.), px(800.)), |w, cx| {
            ui::theme::set_theme(
                ui::Colors::new(false),
                ui::theme::DEFAULT_FONT_FAMILY.into(),
                w,
                cx,
            );
            let book = cx.new(|cx| OfficeView::workbook_tab(None, w, cx));
            editor = Some(book.clone());
            Root::new(book, w, cx)
        });
        let editor = editor.unwrap();
        let mut view = VisualTestContext::from_window(window.into(), cx);
        view.run_until_parked();
        view.update(|w, cx| {
            editor.update(cx, |view, cx| {
                let Edits::Workbook(book) = &mut view.opened.as_mut().unwrap().edits else {
                    return;
                };
                book.format_cells(0, (0, 1), (0, 1), |style| {
                    style.font.size_pt = Some(16.);
                })
                .unwrap();
                view.select(Target::Cell(0, 0, 0), w, cx);
                view.sheets.grid.set_selection_end(Some((0, 1)));
            });
            w.draw(cx).clear(cx);
        });
        let click = |view: &mut VisualTestContext, name| {
            let center = view.debug_bounds(name).unwrap().center();
            view.simulate_click(center, Modifiers::default());
            view.run_until_parked();
            view.update(|w, cx| w.draw(cx).clear(cx));
        };
        let sizes = |view: &mut VisualTestContext| {
            view.update(|_, cx| {
                let book = editor.read(cx).workbook_session().unwrap();
                [0, 1].map(|column| book.resolved_cell_style(0, 0, column).unwrap().font.size_pt)
            })
        };
        click(&mut view, "sheets-grow-font");
        assert_eq!(sizes(&mut view), [Some(12.), Some(18.)]);

        let field = view.debug_bounds("sheets-font-size").unwrap();
        view.simulate_click(
            point(field.left() + px(14.), field.center().y),
            Modifiers::default(),
        );
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        view.simulate_input("13.5");
        view.update(|w, cx| {
            let input = w.focused_input(cx).unwrap();
            assert_eq!(input.value(cx).as_str(), "13.5");
        });
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        view.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(sizes(&mut view), [Some(13.5), Some(13.5)]);

        click(&mut view, "sheets-font-size-options");
        assert!(view.debug_bounds("sheets-font-size-list").is_some());
        click(&mut view, "sheets-font-size-option-7");
        assert_eq!(sizes(&mut view), [Some(18.), Some(18.)]);
        assert!(view.debug_bounds("sheets-font-size-list").is_none());

        click(&mut view, "sheets-font");
        assert!(view.debug_bounds("sheets-font-search").is_some());
        view.simulate_input("Courier New");
        view.run_until_parked();
        view.simulate_keystrokes("enter");
        view.run_until_parked();
        view.update(|_, cx| {
            let book = editor.read(cx).workbook_session().unwrap();
            for column in [0, 1] {
                assert_eq!(
                    book.resolved_cell_style(0, 0, column)
                        .unwrap()
                        .font
                        .family
                        .as_deref(),
                    Some("Courier New")
                );
            }
        });
    }
}
