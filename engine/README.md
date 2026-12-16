# Baya PDF engine

The desktop, CLI and [local automation](../crates/automation) depend directly on
`baya-pdf-engine`. The [backend crates](../crates) live in the same workspace.
They share the parser, codecs and font support from the pinned `craft-libs`
revision. The [workspace manifest](../Cargo.toml) also selects local patches for
`lopdf`, `vello_common` and `vello_cpu` under `vendor/`. Use
`cargo tree --locked -i baya-pdf-engine` to inspect the dependency graph.
See the [source and license notice](NOTICE.md).

## Configuration

Use `BAYA_PDF_MODELS` for the OCR model directory, `BAYA_PDF_TESSERACT` for a custom
Tesseract executable and `BAYA_PDF_SOFFICE` for LibreOffice. The OCR add-on manifest
is named `baya-pdf-ocr-model.txt`. Set `BAYA_PDF_SYSTEM_FONTS=0` to disable rendering
with installed fonts. Set `BAYA_PDF_BUILD_LABEL` at compile time to label a build.
Existing installations using the earlier names need to rename those settings.

Baya PDF uses its own markers for new image crops and content wrappers, and
`urn:pdfox:xfdf:1` for private XFDF clipboard attributes. Standard PDF graphics
and XFDF comments remain readable. Earlier private crop markers may no longer
offer Reset Crop, and a clipboard transfer from an earlier build can lose
app-specific appearance settings. Opening a document does not rewrite those
markers or change its author.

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
  source to 512 MiB. The desktop checks for external changes in 64 KiB blocks
  before replacement. This comparison does not lock the file against a
  concurrent writer.
- [Combining and splitting](src/session/files.rs) support incremental consumption.
  File-based combine imports one source at a time. The CLI stages each split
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

## Verification

Run `cargo test --locked --workspace` from the repository root. The test suite
uses a synthetic signing identity in `tests/data`. For the optional recognition
assertions, set `BAYA_PDF_MODELS` to a directory containing `text-detection.onnx`
and `text-recognition.onnx` matching the [pinned model hashes](../ATTRIBUTION.toml).
Run `cargo test --locked --workspace -- --ignored --test-threads=1` separately
for the large form and signed-document timing probes.

### Dependency audit on 15 December 2026

Running `cargo audit` against the original and revised lockfiles with the same
RustSec database produced the same outstanding findings. Neither audit passed.
Both `baya-pdf-sign` and `craft-pkcs7` pin `rsa` to `=0.10.0-rc.18`.
[RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071.html)
lists 0.10.0 and later as patched for a private-key timing issue. The reviewed
native [signature code](../crates/sign/src/keys.rs)
and [PKCS#7 code](https://github.com/storytold/craft-libs/blob/9888a585552d872ec94734daf064f96a0a25c41e/crates/pkcs7/src/keys.rs)
use AWS-LC for RSA private keys. The RustCrypto RSA operation found in
[verification](https://github.com/storytold/craft-libs/blob/9888a585552d872ec94734daf064f96a0a25c41e/crates/pkcs7/src/rsa_pad.rs)
uses a public key. Keep the advisory visible until both pins are updated and
the signing tests pass against a patched release.

The audit also marked `chrono`, `paste`, `proc-macro-error`, `ttf-parser`,
`zbus_names`, `zvariant` and `zvariant_derive` as unmaintained.
These findings cover the complete lockfile, including platform-specific crates.
