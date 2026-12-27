---
name: library-errors
description: Design a Rust library error that callers can inspect and handle.
---

Follow the library's public error API. Preserve typed causes for errors callers
can recover from. Keep upstream types private when changing that dependency
should leave the public API intact. Apply the
[error chain guidance](../error-handling-basics/SKILL.md).
