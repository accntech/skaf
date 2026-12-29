//! Share the standalone implementation without adding a desktop dependency to the CLI.
//! Keep the source inside the CLI's reviewed and hashed source tree.
#[path = "../../../cli/src/automation/filesystem/root.rs"]
mod root;
pub use cap_std::fs::{Dir, Metadata, OpenOptions};
pub use root::Root;

#[cfg(unix)]
pub use cap_std::fs::OpenOptionsExt;
