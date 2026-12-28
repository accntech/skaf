mod appearance;
mod comments;
mod gestures;
mod handles;

use super::{Appearance, Property, TOOLS, color_channels};
use crate::{Command, Editor, Panel, Preferences, Root, Tool, canvas};
use gpui::{AppContext as _, TestAppContext, VisualTestContext, px, size};
use skaf_pdf_engine::Shape;
