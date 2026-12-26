//! Commands and shared selection helpers for objects in document stories.
mod arrange;
mod availability;
mod embedded;
mod group;
mod picture;
mod select;
mod shape;
mod specs;

pub use {
    arrange::moves_with_text,
    availability::has_picture_format_target,
    embedded::{EmbeddedFile, embedded_file},
    picture::{
        OriginalSize, PictureLook, crop_frame_offset, cropped_original_size, drawn_frame_size, each_picture, fit_size, frame, original_size,
        picture_style, size_with_original,
    },
    select::{edit_obj, min_size, object_selection, picked_objects, selected, selected_all, selected_or_text_box, target_objects},
    shape::{text_box_target, text_box_targets},
    specs::specs,
};

pub(crate) use {
    arrange::{anchor_paragraph, nearest_line, shifted_float_offset},
    availability::has_shape_or_canvas,
    select::select_object,
    shape::set_text_body,
};

pub(super) use select::{first_drawing, selected_marker};

use super::sel_result;
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use serde_json::{Value, json};
use skaf_docs_geom::Spin;
use skaf_docs_model::{
    Pos, StoryRef, TextBody,
    graphic::GraphicKind,
    para::{Float, InlineObject, Wrap, WrapText},
    props::{Rgb, TextVert, VAlign},
};

#[cfg(test)]
pub(crate) use select::all_objects;

#[cfg(test)]
use {
    availability::{has_group, holds_ink},
    group::ungroup,
    picture::{clear_background, grown},
    select::{obj_size, with_obj},
    shape::can_link,
};

#[cfg(test)]
mod tests;
