//! Connect Word's shared window controls to the desktop editor.
use crate::Editor;
use ::ui::{Button, Colors};
use desktop_shell::sidebar::Sidebar;
use gpui::{
    AnyElement, Bounds, Context, Div, FocusHandle, IntoElement, Pixels, Size, Stateful, Window,
};
use gpui_base::Positioner;
use skaf_docs_ui::chrome::Chrome;

impl Chrome for Editor {
    fn colors(&self) -> Colors {
        Editor::colors(self)
    }

    fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    fn panel_widths(&self) -> (Option<f32>, Option<f32>) {
        let widths = &self.prefs.panel_widths;
        (widths.navigation, widths.inspector)
    }

    fn document_strip(&mut self, width: Pixels, cx: &Context<Self>) -> Div {
        Editor::document_strip(self, width, cx)
    }

    fn page_toolbar_frame(
        &self,
        viewport: Bounds<Pixels>,
        compact: bool,
        focus: bool,
        opacity: f32,
        cx: &Context<Self>,
    ) -> (Positioner, Stateful<Div>) {
        Editor::page_toolbar_frame(self, viewport, compact, focus, opacity, cx)
    }

    fn page_toolbar_visibility_button(&self, target: Pixels, cx: &Context<Self>) -> Button {
        Editor::page_toolbar_visibility_button(self, target, cx)
    }

    fn with_page_toolbar(
        &self,
        paper: Div,
        viewport: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
        render: impl FnOnce(f32, &mut Context<Self>) -> Positioner,
    ) -> Div {
        Editor::with_page_toolbar(self, paper, viewport, window, cx, render)
    }

    fn focus_masks(
        &self,
        paper: Div,
        opacity: f32,
        viewport: Size<Pixels>,
        distances: [Pixels; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        Editor::focus_masks(self, paper, opacity, viewport, distances, window, cx)
    }

    fn alignment_button(&self, target: Pixels, cx: &Context<Self>) -> AnyElement {
        Editor::alignment_button(self, target, cx).into_any_element()
    }

    fn page_view_button(&self, cx: &Context<Self>) -> AnyElement {
        Editor::page_view_button(self, cx).into_any_element()
    }

    fn zoom_button(&self, compact: bool, cx: &Context<Self>) -> AnyElement {
        Editor::zoom_button(self, compact, cx)
    }

    fn exit_focus_button(&self, target: Pixels, compact: bool, cx: &Context<Self>) -> Button {
        Editor::exit_focus_button(self, target, compact, cx)
    }

    fn resize_panel(&mut self, panel: Sidebar, width: Option<f32>, cx: &mut Context<Self>) {
        Editor::resize_panel(self, panel, width, cx);
    }

    fn toggle_focus_mode(&mut self, window: &mut Window) -> anyhow::Result<()> {
        Editor::toggle_focus_mode(self, window)
    }

    fn leave_focus_mode(&mut self) {
        Editor::leave_focus_mode(self);
    }

    fn focus_continuous(&self) -> Option<bool> {
        self.focus_mode.as_ref().map(|mode| mode.continuous)
    }

    fn toggle_focus_continuous(&mut self) {
        if let Some(mode) = &mut self.focus_mode {
            mode.continuous = !mode.continuous;
        }
    }

    fn view_continuous(&self) -> bool {
        Editor::view_continuous(self)
    }

    fn focus_page_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        Editor::focus_page_input(self, window, cx);
    }
}
