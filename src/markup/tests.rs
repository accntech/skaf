mod appearance;
mod comments;
mod gestures;
mod handles;

use super::{Appearance, Property, TOOLS, color_channels};
use crate::{Command, Editor, Panel, Preferences, Root, Tool, canvas};
use baya_pdf_engine::Shape;
use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};
