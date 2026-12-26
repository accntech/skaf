# Skaf PDF engine

The [desktop launcher](../../src), [PDF editor](../../editors/pdf) and
[local automation](../../crates/automation) depend directly on `skaf-pdf-engine`.
The [standalone CLI](../../cli) builds independently. The [backend crates](../../crates)
in the desktop workspace share the parser, codecs and font support from the pinned `craft-libs`
revision. The [workspace manifest](../../Cargo.toml) also selects local patches for
`lopdf`, `vello_common` and `vello_cpu` under `vendor/forks/`. Use
`cargo tree --locked --workspace -i skaf-pdf-engine` to inspect the dependency graph.
See the [source and license notice](NOTICE.md).

## Configuration

Use `SKAF_MODELS` for the OCR model directory, `SKAF_TESSERACT` for a custom
Tesseract executable and `SKAF_SOFFICE` for LibreOffice. The OCR add-on manifest
is named `skaf-ocr-model.txt`. Set `SKAF_SYSTEM_FONTS=0` to disable rendering
with installed fonts. Set `SKAF_BUILD_LABEL` at compile time to label a build.

Skaf Docs converts DOC and DOCX files to PDF locally, including in batch jobs
and Combine. These conversions require no Microsoft Word or LibreOffice installation.

Skaf uses its own markers for image crops, text frames, page wrappers and
content locks. Clipboard transfers use the `urn:skaf:xfdf:1` namespace for
private XFDF attributes. Earlier private markers and settings are no longer
recognized. Opening a document leaves its existing content and author intact.

## Document lifecycle

- [Opening](src/open.rs) prepares a document once. Read-only commands can inspect
  that result without registering a tab. Interactive clients commit it to a
  session. The original file length and counts survive automatic repair and XFA
  form layout.
- [Viewing](src/viewer.rs) creates a worker pool on the first nonempty viewport
  request. The desktop suspends the previous view on tab switches. Each live
  pool has at most four workers. Switching back may require a new render.
  Synchronous exports reuse the prepared display and enforce copy permissions.
- [Editing](src/session/editing.rs) applies changes to a copy-on-write graph.
  Failed refreshes preserve redo. [History](src/history.rs) keeps at most 100
  undo steps. At save time, each document may retain up to 256 MiB of distinct
  previous PDF buffers for undo and redo. Shared buffers count once. Older
  history can expire sooner for large documents.
- [File handling](src/input.rs) checks regular files and bounds reads to the
  size observed on the open handle. The desktop, CLI and batch tools limit each
  source to 512 MiB. Desktop and automation [save checks](src/session/save.rs)
  compare the destination against the handle's saved bytes in 64 KiB blocks.
  If it has changed, use Save As with a fresh path. The desktop also reserves
  other open tabs' destinations. A concurrent write can still occur between
  comparison and replacement.
- [Combining and splitting](src/session/files.rs) support incremental consumption.
  Desktop Combine stores private temporary copies so edits to the source path
  cannot change the previewed PDF. It imports one source group at a time and
  keeps enough information to interleave pages. The destination PDF still
  grows with the imported content. The CLI stages each split
  part beside its target and releases its bytes before generating the next.
  A staging failure leaves the targets alone. A final rename failure can leave
  a partial set and is reported. Desktop splitting keeps the requested result
  tabs in memory.

## Trust and limits

Embedded scripts start off in every session. Native XFA layout and data binding
still work. A trusted caller may opt in with `Session::set_javascript(true)` or
an automation step `{"tool":"js_enabled","args":{"enabled":true}}` before
opening a file in that session. Scripts can affect subsequent documents in that
session. Use trusted automation scripts and constrain their paths with `--root`.

Text and image exports and redaction audits require permission to copy. The
engine forbids unsafe Rust in its own code. These controls do not sandbox the
process or bound the total memory of decoded data, edited objects, display
buffers, additional tabs or external converters. The input limit applies to the
file reader. Callers that supply in-memory bytes must enforce their own limits.

[Print as Image](src/print_raster.rs) preserves each page's display dimensions
in points, including pages rendered at a reduced scale. A job may hold 256 MiB
of unique compressed raster streams. Select fewer pages or lower the resolution
if it exceeds that limit. This budget excludes temporary pixels and output bytes.

Desktop text export stages pages on disk before publication. Automation
`text_extract` limits each response to 64 MiB including an allowance for row
overhead, with a separate 32 MiB HTML budget. Request smaller page ranges for
large documents. The CLI writes `run --report` rows incrementally as one JSON
object, preserving step order and skipped-step reporting.

## Verification

Run `cargo xtask cargo test --locked --workspace` from the repository root.
This prepares the [pinned dependencies](../../vendor/MAINTENANCE.md) first. The test suite
uses a synthetic signing identity in `tests/data`. For the optional recognition
assertions, set `SKAF_MODELS` to a directory containing `text-detection.onnx`
and `text-recognition.onnx` matching the [pinned model hashes](../../ATTRIBUTION.toml).
The large form and signed-document timing probes run in the normal suite.
The signed-document probe uses a 4 MiB stream to bound memory use during parallel
runs. To measure the original 120 MB case, run
`SKAF_FULL_BENCH=1 cargo test --locked --workspace probe_edit_latency_on_a_large_signed_document -- --nocapture`.

The signature discovery test uses a generated PDF unless you set
`SKAF_SIGNATURE_PROBE_SOURCE` to a local PDF to read. The desktop Combine test
checks an injected exporter and uses headless LibreOffice when available.
Set `SKAF_TEST_NATIVE_OFFICE=1` to exercise the desktop converter instead of
headless LibreOffice. This can launch Microsoft Office and prompt for permission.
The dialog test checks the rendered scene on every run. Set `SKAF_TEST_GPU=1`
to check screenshot pixels as well.

### Dependency audit on 17 December 2026

The [local PKCS#7 patch](../../vendor/forks/craft-pkcs7/PATCH.md) uses stable `rsa` 0.10.0.
The signing crate no longer adds its own unused release-candidate dependency.
The native [signing code](../../crates/sign/src/keys.rs) still uses AWS-LC for
private-key operations. Running `cargo audit` with the 16 December advisory
database found zero vulnerabilities, resolving the prior
[RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071.html) finding.

The workspace uses [maintenance patches](../../vendor/MAINTENANCE.md) for date
handling, macro diagnostics, font lookup and Linux desktop integration. Run
`cargo audit --deny unmaintained` against the complete lockfile after updating
dependencies. Use `cargo tree --locked --target all -i <package>` to trace a finding
back to the package that requires it.
