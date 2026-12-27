---
name: error-handling-basics
description: Preserve Rust error causes and add operation context.
---

Describe the operation in `Display`. Expose the cause through
`Error::source` so chain-aware reports show it once. When adding
`anyhow::Context`, name the operation and resource. See the missing-output
test in `xtask/src/generate.rs`.
