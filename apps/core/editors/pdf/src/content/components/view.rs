use super::*;

impl Editor {
    pub(crate) fn component_cursor(&self) -> CursorStyle {
        if self.component_dragging() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::Arrow
        }
    }
}

impl Editor {
    pub(in crate::content) fn component_overlays(&self) -> Vec<AnyElement> {
        let pointer = self.content.components.pointer;
        let offset = pointer.offset().unwrap_or([0.; 2]);
        let blue = rgb(0x116cca);
        let cursor = if pointer.press().is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        };
        let mut overlays: Vec<_> = self
            .component_bounds()
            .map(|bounds| translated(bounds, offset))
            .or_else(|| {
                let selection = &self.content.components;
                (selection.key == self.inventory_key())
                    .then(|| {
                        selection
                            .reselect
                            .iter()
                            .map(|item| item.bounds)
                            .reduce(enclosing_rect)
                    })
                    .flatten()
            })
            .into_iter()
            .map(|bounds| {
                frame(bounds, self.scale)
                    .border_1()
                    .border_color(blue)
                    .when(self.component_items().len() == 1, |frame| {
                        frame.cursor(cursor)
                    })
                    .into_any_element()
            })
            .collect();
        if let Some(handle) = self.component_handle() {
            overlays.push(
                frame(translated(handle, offset), self.scale)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(cursor)
                    .child(::ui::move_handle(matches!(pointer, Pointer::Dragging { .. })))
                    .into_any_element(),
            );
        }
        overlays
    }

    pub(in crate::content) fn component_panel(&self, cx: &Context<Self>) -> Div {
        let count = self.component_items().len();
        let message = if count == 0 {
            "Click or drag a component. Shift-click to add or remove items.".to_owned()
        } else {
            format!("{count} selected")
        };
        let c = self.colors();
        let selection = col()
            .gap(px(6.))
            .child(div().text_size(px(12.)).text_color(c.muted).child(message))
            .when(!self.continuous() && self.inventory().is_none(), |p| {
                p.child(
                    div()
                        .text_size(px(12.))
                        .child("Finding selectable components…"),
                )
            });
        let actions = col()
            .gap(px(6.))
            .when(count > 0, |p| {
                p.child(
                    crate::ui::labeled(
                        "delete-selected-components",
                        "trash",
                        "Delete selected",
                        Command::DeleteSelectedComponents,
                        cx,
                    )
                    .danger()
                    .tip("Delete selected components · Delete or Backspace"),
                )
            })
            .child(
                crate::ui::labeled(
                    "exit-component-selection",
                    "mouse-pointer-2",
                    "Back to Select",
                    Command::Mode(Tool::Select),
                    cx,
                )
                .outline(),
            );
        crate::ui::section_list()
            .child(self.pdf_group("pdf-component-selection", "Components", selection, cx))
            .child(self.pdf_group("pdf-component-actions", "Quick actions", actions, cx))
    }
}
