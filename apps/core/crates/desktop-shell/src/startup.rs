//! Startup choices in persisted profiles.
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Startup {
    #[default]
    #[serde(alias = "Sample")]
    Home,
    Restore,
    New,
    NewDocument,
    NewSheet,
    NewSlide,
}
