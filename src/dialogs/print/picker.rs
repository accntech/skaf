use super::*;
use std::rc::Rc;

type Select = Rc<dyn Fn(usize, &mut Editor, &mut Window, &mut Context<Editor>)>;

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
        if matches!(key, "up" | "down")
            && !s.nested()
            && s.printer.is_some()
            && s.fields.copies.focus_handle(cx).is_focused(w)
        {
            s.step_copies(if key == "up" { 1 } else { -1 }, w, cx);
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
        self.picker
            .as_ref()
            .map(|p| p.label)
            .or_else(|| self.expanded.then_some("Preview"))
    }

    pub(in crate::dialogs) fn nested(&self) -> bool {
        self.picker.is_some() || self.expanded
    }

    pub(super) fn trigger(&self, label: &'static str, cx: &App) -> FocusHandle {
        self.triggers
            .borrow_mut()
            .entry(label)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    pub(super) fn back(&mut self, w: &mut Window, cx: &mut Context<Editor>) {
        let label = self.picker.take().map_or("Enlarge preview", |p| p.label);
        self.expanded = false;
        w.focus(&self.trigger(label, cx), cx);
        cx.notify();
    }

    fn handle_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Editor>) -> bool {
        if key == "escape" && self.nested() {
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
        let rows: Vec<_> = names
            .iter()
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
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
}

impl Picker {
    pub(super) fn view(&self, target: Pixels, cx: &Context<Editor>) -> Div {
        let list = col()
            .id("print-options")
            .size_full()
            .min_h_0()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .gap(px(4.))
            .pr(px(8.))
            .children(self.names.iter().enumerate().map(|(i, name)| {
                let selected = self.selected == Some(i);
                ui::action_button(
                    ("print-option", i),
                    name.clone(),
                    cx.listener(move |editor, _, w, cx| {
                        editor.choose_print_option(i, w, cx);
                    }),
                )
                .track_focus(&self.rows[i])
                .min_h(target.max(px(40.)))
                .py(px(7.))
                .px(px(12.))
                .gap(px(8.))
                .w_full()
                .selected(selected)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(19.))
                        .child(name.clone()),
                )
                .when(selected, |b| b.child(icon("check", 16.)))
            }));
        div()
            .relative()
            .min_h_0()
            .flex_1()
            .child(list)
            .child(super::view::scrollbar(&self.scroll))
    }
}
