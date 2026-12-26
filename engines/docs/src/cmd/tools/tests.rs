//! Command regression tests. Fixtures are separated by behavior so disk,
//! layout and command-state dependencies stay local to each group.
use super::compare::{Op, collapse_noise_matches, lcs_ops, token_borrowing_stats};
use crate::{CmdError, Selection, Session};
use serde_json::{Value, json};
use skaf_docs_model::{Block, CharProps, Document, InlineObject, Paragraph, Pos, RevisionKind, StoryRef, para_block};
use std::sync::Arc;
mod compare_stage0;
mod compare_tracked_deletions;

mod alignment;
mod commands;
mod field_codes;
mod notes;
mod objects;
mod paragraphs;
mod running;
