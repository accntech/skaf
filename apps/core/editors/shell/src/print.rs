//! Print dialog components shared by desktop document editors.

pub mod plan;
mod preset;
mod view;

pub use preset::{Mode, Options, PaperChoice, Preset, is_letter, paper_choices, same_paper_size};
pub use view::*;
