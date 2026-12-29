use crate::Editor;
pub(crate) use desktop_shell::sidebar::Sidebar;
use gpui::Context;

impl Editor {
    pub(crate) fn resize_panel(
        &mut self,
        panel: Sidebar,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        if self.prefs.panel_widths.set(panel, width) {
            self.schedule_profile_save(cx);
            cx.notify();
        }
    }
}
