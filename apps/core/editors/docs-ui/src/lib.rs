//! GPUI components for the Skaf Docs editor.
#![forbid(unsafe_code)]

pub mod fonts;
pub mod viewport;

pub mod actions;
pub mod check_boxes;
pub mod comments;
pub mod outline;
pub mod proofing;
pub mod state;

pub mod chrome;
pub mod extensions;
pub mod files;
mod host;
mod notices;
pub mod palette;
mod ui;
pub mod word;
use ::ui::{Colors, col, color, home::Format as FileFormat, icon, row};
use anyhow::{Context as _, Result, anyhow, ensure};
use desktop_shell::{
    alignment, cursor, motion, sidebar, underline,
    workspace::{View, Zoom},
};
use extensions::*;
use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputEvent, InputState};
pub use host::*;
use std::{
    cell::Cell,
    collections::BTreeSet,
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
