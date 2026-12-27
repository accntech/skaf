---
name: find-crate-source
description: Locate the source for a Rust dependency.
---

Run `cargo agents crate-info CRATE` if the Cargo extension is installed. See
`cargo agents crate-info --help` for version selection. Alternatively, run
`cargo metadata --locked --format-version 1` in the consuming workspace and
read the resolved package's `manifest_path`.
