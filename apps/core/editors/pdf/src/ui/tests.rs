mod focus;
mod home;
mod reader;
mod scrolling;
mod tab_menu;
mod toolbar;
mod word;
mod word_rejection;

use super::{Command, Editor, Preferences, Root};
use gpui::{
    AppContext as _, Focusable as _, Modifiers, MouseButton, Point, TestAppContext,
    VisualTestContext, point, px, size,
};
use skaf_docs_ui::extensions::*;
use std::time::Duration;

fn single_page_preferences() -> Preferences {
    let mut prefs = Preferences::default();
    prefs.reading.continuous = false;
    prefs.reading.show_sidebar = true;
    prefs.reading.show_tools = true;
    prefs
}
