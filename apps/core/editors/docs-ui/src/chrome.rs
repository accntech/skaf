//! Shared window controls used when rendering a Word tab.
use desktop_shell::sidebar::Sidebar;
use gpui::{AnyElement, Context, Div, FocusHandle, Pixels, Size, Stateful, Window};
use ui::Colors;

/// Document state and the editor-specific page input for the shared bottom bar.
pub struct PageControls {
    pub page: usize,
    pub count: usize,
    pub zoom: desktop_shell::workspace::Zoom,
    pub field: Stateful<Div>,
    pub details: Option<Div>,
    pub status: Option<String>,
}

/// Window and toolbar operations supplied by the shared desktop host.
pub trait Chrome: Sized + 'static {
    fn colors(&self) -> Colors;
    fn focus(&self) -> &FocusHandle;
    fn panel_widths(&self) -> (Option<f32>, Option<f32>);
    fn document_strip(&mut self, width: Pixels, cx: &Context<Self>) -> Div;
    fn page_toolbar(
        &self,
        controls: PageControls,
        width: f32,
        transition: &desktop_shell::motion::FocusTransition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement;
    fn focus_masks(
        &self,
        paper: Div,
        opacity: f32,
        viewport: Size<Pixels>,
        distances: [Pixels; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div;
    fn resize_panel(&mut self, panel: Sidebar, width: Option<f32>, cx: &mut Context<Self>);
    fn toggle_focus_mode(&mut self, window: &mut Window) -> anyhow::Result<()>;
    fn leave_focus_mode(&mut self);
    fn focus_continuous(&self) -> Option<bool>;
    fn toggle_focus_continuous(&mut self);
    fn view_continuous(&self) -> bool;
    fn focus_page_input(&mut self, window: &mut Window, cx: &mut Context<Self>);
}
