//! Shared window controls used when rendering a Word tab.
use desktop_shell::sidebar::Sidebar;
use gpui::{AnyElement, Bounds, Context, Div, FocusHandle, Pixels, Size, Stateful, Window};
use gpui_base::Positioner;
use ui::{Button, Colors};

/// Window and toolbar operations supplied by the shared desktop host.
pub trait Chrome: Sized + 'static {
    fn colors(&self) -> Colors;
    fn focus(&self) -> &FocusHandle;
    fn panel_widths(&self) -> (Option<f32>, Option<f32>);
    fn document_strip(&mut self, width: Pixels, cx: &Context<Self>) -> Div;
    fn page_toolbar_frame(
        &self,
        viewport: Bounds<Pixels>,
        compact: bool,
        focus: bool,
        opacity: f32,
        cx: &Context<Self>,
    ) -> (Positioner, Stateful<Div>);
    fn page_toolbar_visibility_button(&self, target: Pixels, cx: &Context<Self>) -> Button;
    fn with_page_toolbar(
        &self,
        paper: Div,
        viewport: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
        render: impl FnOnce(f32, &mut Context<Self>) -> Positioner,
    ) -> Div;
    fn focus_masks(
        &self,
        paper: Div,
        opacity: f32,
        viewport: Size<Pixels>,
        distances: [Pixels; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div;
    fn alignment_button(&self, target: Pixels, cx: &Context<Self>) -> AnyElement;
    fn page_view_button(&self, cx: &Context<Self>) -> AnyElement;
    fn zoom_button(&self, compact: bool, cx: &Context<Self>) -> AnyElement;
    fn exit_focus_button(&self, target: Pixels, compact: bool, cx: &Context<Self>) -> Button;
    fn resize_panel(&mut self, panel: Sidebar, width: Option<f32>, cx: &mut Context<Self>);
    fn toggle_focus_mode(&mut self, window: &mut Window) -> anyhow::Result<()>;
    fn leave_focus_mode(&mut self);
    fn focus_continuous(&self) -> Option<bool>;
    fn toggle_focus_continuous(&mut self);
    fn view_continuous(&self) -> bool;
    fn focus_page_input(&mut self, window: &mut Window, cx: &mut Context<Self>);
}
