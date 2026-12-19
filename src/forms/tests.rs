mod navigation;
mod widgets;

use super::{
    Command, Edit, Editor, FieldSection, FieldValue, Panel, Root, display_values, field_details,
    field_label, field_pages, field_rows_by_page, number_repeated_labels, targets,
};
use crate::preferences::Preferences;
use baya_pdf_engine::{Changes, FieldProps, NewField, Protection, Session};
use gpui::{
    AppContext as _, ClipboardItem, Modifiers, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_component::input::{Copy, Cut};
