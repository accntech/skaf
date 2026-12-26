use super::*;
use gpui_base::{Align, Placement, Positioner};
use skaf_ui::choice;
use std::rc::Rc;

type Select = Rc<dyn Fn(usize, &mut Editor, &mut Window, &mut Context<Editor>)>;

#[derive(Clone)]
pub(super) struct Trigger {
    pub(super) focus: FocusHandle,
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
}

pub(super) struct Picker {
    pub(super) label: &'static str,
    names: Vec<String>,
    selected: Option<usize>,
    rows: Vec<FocusHandle>,
    scroll: ScrollHandle,
    select: Select,
}

impl Editor {
    pub(in crate::dialogs) fn print_key(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(s) = self.print_setup() else {
            return false;
        };
        if s.submitting {
            return true;
        }
        if matches!(key, "enter" | "space")
            && let Some(p) = &s.picker
            && let Some(i) = p.rows.iter().position(|row| row.is_focused(w))
        {
            self.choose_print_option(i, w, cx);
            return true;
        }
        s.handle_key(key, w, cx)
    }

    fn choose_print_option(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.print_setup() else { return };
        let Some(p) = &s.picker else { return };
        let select = p.select.clone();
        s.back(w, cx);
        select(i, self, w, cx);
    }
}

impl Setup {
    pub(in crate::dialogs) fn nested_label(&self) -> Option<&'static str> {
        self.expanded.then_some("Preview")
    }

    pub(in crate::dialogs) fn nested(&self) -> bool {
        self.expanded
    }

    pub(super) fn trigger(&self, label: &'static str, cx: &App) -> FocusHandle {
        self.trigger_info(label, cx).focus
    }

    pub(super) fn trigger_info(&self, label: &'static str, cx: &App) -> Trigger {
        self.triggers
            .borrow_mut()
            .entry(label)
            .or_insert_with(|| Trigger {
                focus: cx.focus_handle().tab_stop(true),
                bounds: Default::default(),
            })
            .clone()
    }

    pub(super) fn back(&mut self, w: &mut Window, cx: &mut Context<Editor>) {
        let label = self.picker.take().map_or("Enlarge preview", |p| p.label);
        self.expanded = false;
        w.focus(&self.trigger(label, cx), cx);
        cx.notify();
    }

    fn handle_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Editor>) -> bool {
        if key == "tab" && self.picker.is_some() {
            self.back(w, cx);
            return false;
        }
        if key == "escape" && (self.picker.is_some() || self.expanded) {
            self.back(w, cx);
            return true;
        }
        let Some(p) = &self.picker else { return false };
        let index = p
            .rows
            .iter()
            .position(|f| f.is_focused(w))
            .unwrap_or_default();
        let last = p.rows.len() - 1;
        let next = match key {
            "up" => index.saturating_sub(1),
            "down" => (index + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        p.scroll.scroll_to_item(next);
        w.focus(&p.rows[next], cx);
        cx.notify();
        true
    }

    pub(super) fn open_choices(
        &mut self,
        label: &'static str,
        names: Vec<String>,
        selected: Option<usize>,
        select: Select,
        w: &mut Window,
        cx: &mut Context<Editor>,
    ) {
        if names.is_empty() {
            return;
        }
        let rows: Vec<_> = names.iter().map(|_| cx.focus_handle()).collect();
        let scroll = ScrollHandle::new();
        let index = selected.unwrap_or_default();
        w.focus(&rows[index], cx);
        scroll.scroll_to_item(index);
        self.picker = Some(Picker {
            label,
            names,
            selected,
            rows,
            scroll,
            select,
        });
        cx.notify();
    }

    pub(in crate::dialogs) fn options_popup(
        &self,
        viewport: Size<Pixels>,
        compact: bool,
        cx: &Context<Editor>,
    ) -> Option<AnyElement> {
        let picker = self.picker.as_ref()?;
        let bounds = self.trigger_info(picker.label, cx).bounds.get();
        let gap = choice::OFFSET;
        let margin = px(8.);
        // Keep the footer clear when the menu can show at least two complete rows.
        let row = if compact {
            px(ui::TOUCH_TARGET)
        } else {
            choice::ROW_HEIGHT
        };
        let minimum = row * 2. + choice::GAP + choice::INSET * 2.;
        let below = self.scroll.bounds().bottom() - bounds.bottom() - gap;
        let above = bounds.top() - margin - gap;
        let (side, space) = if below >= minimum {
            (Placement::Bottom, below)
        } else if above >= minimum {
            (Placement::Top, above)
        } else {
            (
                Placement::Bottom,
                above.max(viewport.height - bounds.bottom() - margin - gap),
            )
        };
        let menu = picker
            .view(compact, self.printers.len(), cx)
            .w(bounds.size.width)
            .max_h(space.clamp(px(54.), px(if compact { 284. } else { 280. })));
        let popup = Positioner::side(bounds)
            .placement(side)
            .align(Align::End)
            .offset(gap)
            .margin(margin)
            .occlude()
            .child(menu);
        // Consume outside clicks so dismissing a list cannot also print or cancel.
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("print-popup-dismiss")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_click(cx.listener(|editor, _, w, cx| {
                            if let Some(s) = editor.print_setup() {
                                s.back(w, cx);
                            }
                        })),
                )
                .child(deferred(popup).with_priority(gpui_base::POPUP_PRIORITY))
                .into_any_element(),
        )
    }
}

impl Picker {
    fn view(&self, compact: bool, printer_count: usize, cx: &Context<Editor>) -> Div {
        let target = if compact {
            px(ui::TOUCH_TARGET)
        } else {
            choice::ROW_HEIGHT
        };
        let list = col()
            .id("print-options")
            .role(Role::ListBox)
            .aria_label(self.label)
            .min_h_0()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .gap(choice::GAP)
            .when(self.names.len() > 5, |list| list.pr(choice::INSET))
            .children(self.names.iter().enumerate().map(|(i, name)| {
                let selected = self.selected == Some(i);
                ui::action_button(
                    ("print-option", i),
                    name.clone(),
                    cx.listener(move |editor, _, w, cx| {
                        editor.choose_print_option(i, w, cx);
                    }),
                )
                .debug_selector(move || format!("print-option-{i}"))
                .track_focus(&self.rows[i])
                .list_option(selected)
                .map(|button| choice::option(button, selected, cx))
                .min_h(target)
                .py(px(3.))
                .when(self.label == "Printer", |b| {
                    b.child(icon(
                        if i < printer_count {
                            "printer"
                        } else {
                            "file-output"
                        },
                        16.,
                    ))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(18.))
                        .whitespace_normal()
                        .child(name.clone()),
                )
                .child(choice::check(selected))
            }));
        choice::panel(cx)
            .debug_selector(|| "print-popup".into())
            .child(skaf_ui::smooth_scroll_with(list, &self.scroll))
            .child(super::view::scrollbar(&self.scroll))
    }
}
