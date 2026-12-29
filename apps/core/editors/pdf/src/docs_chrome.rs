//! Connect Word's shared window controls to the desktop editor.
use crate::Editor;
use ::ui::Colors;
use desktop_shell::sidebar::Sidebar;
use gpui::{AnyElement, Context, Div, FocusHandle, Pixels, Size, Window};
use skaf_docs_ui::chrome::{Chrome, PageControls};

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

    fn page_toolbar(
        &self,
        controls: PageControls,
        width: f32,
        transition: &desktop_shell::motion::FocusTransition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Editor::page_toolbar(self, controls, width, transition, window, cx)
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
