//! Local MCP entry point using one JSON-RPC message per line on stdio.
mod files;
mod protocol;
mod tools;

use anyhow::{Context, Result, bail};
use files::Folder;
use std::{ffi::OsString, io, path::PathBuf};

pub fn folders(args: impl IntoIterator<Item = OsString>) -> Result<tools::Tools> {
    let mut read = None;
    let mut write = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let slot = match arg.to_str() {
            Some("--root") if read.is_none() => &mut read,
            Some("--write-root") if write.is_none() => &mut write,
            _ => bail!("Usage: skaf-mcp --root FOLDER [--write-root FOLDER]"),
        };
        *slot = Some(PathBuf::from(
            args.next().context("Expected a folder argument.")?,
        ));
    }
    let root = read.context("Usage: skaf-mcp --root FOLDER [--write-root FOLDER]")?;
    Ok(tools::Tools {
        desktop: None,
        read: Folder::open(&root).context("Cannot open the input folder.")?,
        write: write
            .as_deref()
            .map(Folder::open)
            .transpose()
            .context("Cannot open the output folder.")?,
    })
}

pub use desktop_control::{Receiver, channel};
pub use tools::Tools;

pub fn serve(mut tools: Tools, desktop: Option<desktop_control::Client>) -> Result<()> {
    tools.desktop = desktop;
    protocol::serve(io::stdin().lock(), io::stdout().lock(), &tools)
}
pub use protocol::MAX_REQUEST;
