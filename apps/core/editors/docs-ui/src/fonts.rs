//! Docs font picker exports.
pub use desktop_shell::controls::font_family::{FontPicker, Picker, PickerLayout};

pub fn new_picker(
    current: String,
    panel: bool,
    layout: PickerLayout,
    w: &mut gpui::Window,
    cx: &mut gpui::App,
) -> Picker {
    desktop_shell::controls::font_family::new_picker(
        "word-font".into(),
        current,
        panel,
        layout,
        &[],
        w,
        cx,
    )
}
