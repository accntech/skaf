---
name: application-errors
description: Report Rust failures at a command or application boundary.
---

Add operation context where I/O errors cross a boundary. At the reporting
boundary, choose the format for the consumer. A terminal report can walk the
source chain. Structured callers should receive the existing error fields.
Keep typed errors when callers can recover.
