use super::*;
use ::ui::choice;
use gpui_base::{Align, Placement, Positioner};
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
        if s.submitting() {
            return true;
        }
        if matches!(key, "enter" | "space")
            && let Some(p) = s.choices()
            && let Some(i) = p.rows.iter().position(|row| row.is_focused(w))
        {
            self.choose_print_option(i, w, cx);
            return true;
        }
        if s.preview_expanded() {
            match key {
                "left" | "pageup" => {
                    let prev = s.index.saturating_sub(1);
                    self.preview_side(prev, cx);
                    return true;
                }
                "right" | "pagedown" => {
                    let next = s.index + 1;
                    self.preview_side(next, cx);
                    return true;
                }
                "+" | "=" => {
                    s.preview_zoom = s.preview_zoom.zoom_in();
                    s.cancel_preview_pan();
                    cx.notify();
                    return true;
                }
                "-" => {
                    s.preview_zoom = s.preview_zoom.zoom_out();
                    s.cancel_preview_pan();
                    cx.notify();
                    return true;
                }
                "0" => {
                    s.preview_zoom = PreviewZoom::Fit;
                    s.cancel_preview_pan();
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        s.handle_key(key, w, cx)
    }

    fn choose_print_option(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.print_setup() else { return };
        let Some(p) = s.choices() else { return };
        let select = p.select.clone();
        s.back(w, cx);
        select(i, self, w, cx);
    }
}

impl Setup {
    pub(super) fn preview_expanded(&self) -> bool {
        matches!(self.presentation, PrintPresentation::ExpandedPreview)
    }

    pub(super) fn expand_preview(&mut self) {
        self.presentation = PrintPresentation::ExpandedPreview;
    }

    pub(super) fn choices(&self) -> Option<&Picker> {
        match &self.presentation {
            PrintPresentation::Choosing(picker) => Some(picker),
            _ => None,
        }
    }

    pub(in crate::dialogs) fn nested_label(&self) -> Option<&'static str> {
        self.preview_expanded().then_some("Preview")
    }

    pub(in crate::dialogs) fn nested(&self) -> bool {
        self.preview_expanded()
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
        let label = match std::mem::replace(&mut self.presentation, PrintPresentation::Settings) {
            PrintPresentation::Choosing(picker) => picker.label,
            _ => "Enlarge preview",
        };
        self.cancel_preview_pan();
        w.focus(&self.trigger(label, cx), cx);
        cx.notify();
    }

    fn handle_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Editor>) -> bool {
        if key == "tab" && self.choices().is_some() {
            self.back(w, cx);
            return false;
        }
        if key == "escape" && (self.choices().is_some() || self.preview_expanded()) {
            self.back(w, cx);
            return true;
        }
        let Some(p) = self.choices() else { return false };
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
        self.presentation = PrintPresentation::Choosing(Picker {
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
        body_bottom_padding: Pixels,
        cx: &Context<Editor>,
    ) -> Option<AnyElement> {
        let picker = self.choices()?;
        let bounds = self.trigger_info(picker.label, cx).bounds.get();
        let gap = choice::OFFSET;
        let margin = px(8.);
        let cap = px(if compact { 284. } else { 280. });
        let row = if compact {
            px(::ui::TOUCH_TARGET)
        } else {
            choice::ROW_HEIGHT
        };
        let rows = picker.names.len();
        let needed =
            (row * rows as f32 + choice::GAP * rows.saturating_sub(1) as f32 + choice::INSET * 2.)
                .min(cap);
        let minimum = (row * 2. + choice::GAP + choice::INSET * 2.).min(needed);
        let footer_limit = self.scroll.bounds().bottom() + body_bottom_padding - margin;
        let viewport_below = viewport.height - bounds.bottom() - margin - gap;
        let below = (footer_limit - bounds.bottom() - gap).min(viewport_below);
        let above = bounds.top() - margin - gap;
        let (side, space) = popup_placement(below, above, viewport_below, needed, minimum);
        let menu = picker
            .view(compact, self.printers().len(), cx)
            .w(bounds.size.width)
            .max_h(space.clamp(px(54.), cap));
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
            px(::ui::TOUCH_TARGET)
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
                ::ui::action_button(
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
            .child(::ui::smooth_scroll_with(list, &self.scroll))
            .child(
                super::view::scrollbar(&self.scroll)
                    .top(choice::INSET)
                    .bottom(choice::INSET),
            )
    }
}

/// Prefer opening below without covering the footer; flip above when the full menu fits
/// there instead of clipping rows below.
fn popup_placement(
    below: Pixels,
    above: Pixels,
    viewport_below: Pixels,
    needed: Pixels,
    minimum: Pixels,
) -> (Placement, Pixels) {
    if below >= needed {
        (Placement::Bottom, below)
    } else if above >= needed {
        (Placement::Top, above)
    } else if below >= minimum && below >= above {
        (Placement::Bottom, below)
    } else if above >= minimum {
        (Placement::Top, above)
    } else if viewport_below >= above {
        (Placement::Bottom, viewport_below)
    } else {
        (Placement::Top, above)
    }
}

#[cfg(test)]
mod tests {
    use super::popup_placement;
    use gpui::px;
    use gpui_base::Placement;

    #[test]
    fn popup_opens_below_when_full_menu_fits_above_footer() {
        // Three-row Subset menu (90 px) with 98 px left above the footer.
        let (side, space) = popup_placement(px(98.), px(450.), px(210.), px(90.), px(62.));
        assert_eq!(side, Placement::Bottom);
        assert_eq!(space, px(98.));
    }

    #[test]
    fn popup_flips_above_when_below_would_clip_short_menu() {
        let (side, space) = popup_placement(px(60.), px(450.), px(160.), px(90.), px(62.));
        assert_eq!(side, Placement::Top);
        assert_eq!(space, px(450.));
    }

    #[test]
    fn popup_uses_larger_side_when_neither_fits_full_menu() {
        let (side, space) = popup_placement(px(100.), px(200.), px(180.), px(280.), px(62.));
        assert_eq!(side, Placement::Top);
        assert_eq!(space, px(200.));

        let (side, space) = popup_placement(px(180.), px(120.), px(260.), px(280.), px(62.));
        assert_eq!(side, Placement::Bottom);
        assert_eq!(space, px(180.));
    }

    #[test]
    fn popup_falls_back_to_viewport_when_both_sides_are_too_tight() {
        let (side, space) = popup_placement(px(20.), px(40.), px(120.), px(90.), px(62.));
        assert_eq!(side, Placement::Bottom);
        assert_eq!(space, px(120.));
    }
}
