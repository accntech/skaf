//! Skaf Docs editing API.
//!
//! Create a [Session] with a [doc::Document]. Call [Session::run] with
//! a command identifier and JSON parameters. [Registry::describe] lists
//! the public commands in presentation order.
#![deny(clippy::todo, clippy::panic, clippy::expect_used, clippy::unwrap_used, clippy::unimplemented, clippy::unreachable)]
#![allow(clippy::type_complexity, reason = "Document and editing APIs expose nested model types")]

mod commands;
pub mod p;
pub use commands::{CmdError, CmdResult, CommandSpec, Registry};

// Public model, geometry and presentation interfaces.
pub use skaf_docs_geom::{PAPER_SIZES, Region, paper_name, parse_measure};
pub use skaf_docs_layout as layout;
pub use skaf_docs_model as doc;
pub use skaf_docs_proof as proof;
pub use skaf_docs_render as render;

pub mod catalog;
pub mod cmd;
pub mod keymap;
pub mod math_gallery;
pub mod print;
pub mod ribbon;
pub mod sample;
pub mod speech;
pub mod strict;
pub use ribbon::RibbonLayout;

// Document storage and optional resources.
pub mod custom_dict;
pub mod file_access;
pub mod io;
mod io_ext;
pub mod malloc_tuning;
pub mod normal_template;
pub mod packs;
pub mod recovery;
pub use io::Password;

// Mutable state lives in a session. Re-export its external handles here.
pub(crate) mod doc_state;
pub(crate) mod ime;
pub(crate) mod locale;
pub(crate) mod prefs;
mod session;
pub(crate) mod snapshot;
pub(crate) mod view;
pub use locale::{set_bookmark_error, set_reference_error, system_locale};
pub use session::{
    CellRange, ColumnBlock, DocInfo, DocState, EditSnapshot, FindState, MathEdit, Prefs, Selection, Session, StylesPaneDock, UNDO_LIST_MAX,
    ViewState, WindowView, next_math_session, set_system_locale,
};

/// An input method can rely on a direct text edit only when the handler
/// classified it, the content changed and automatic formatting left it alone.
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
pub struct ImeEditOutcome {
    pub classified: bool,
    /// Includes changes to formatting and representation.
    pub state_changed: bool,
    /// Text seen by the input method changed.
    pub content_changed: bool,
    /// The session records caret motion after dispatch.
    pub selection_changed: bool,
    /// Automatic correction or conversion affected the input.
    pub transformed: bool,
}

/// Limit on deletion steps in a single equation edit.
pub const MAX_EQUATION_DELETE_UNITS: usize = 64;
/// Limit on input characters before equation layout.
pub const MAX_EQUATION_TYPE_CHARS: usize = 10_000;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_typing;
