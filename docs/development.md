# Skaf development guide

The desktop app is built with Rust and Zed GPUI and uses the [Skaf PDF engine](../apps/core/engines/pdf/README.md) and [backend crates](../apps/core/crates). The [standalone CLI](../apps/core/cli/) implements the command and automation interfaces in its own Rust workspace. The [MCP server](../apps/core/mcp) runs as a separate local process or inside an explicitly connected desktop window.

## Editor packages

The [launcher](../apps/core/app/src/main.rs) initializes GPUI. The [window adapter](../apps/core/editors/pdf) displays document tabs in one window. The [workspace](../apps/core/editors/shell/src/workspace/tabs.rs) manages tab order, returning from Home and restoring tabs after a cancelled quit. The [desktop shell](../apps/core/editors/shell) provides common controls, tab navigation, thumbnails, alignment, file dialogs and recovery writes.

The [Docs UI](../apps/core/editors/docs/src/word.rs) owns Word tab state, page rendering, native text input, menus, toolbars, inspectors and editing commands. Its [host interface](../apps/core/editors/docs/src/host.rs) lets the [window adapter](../apps/core/editors/pdf/src/docs_host.rs) supply shared services such as focus, preferences, printing and tab management. The [Docs controller](../apps/core/crates/docs-controller) works without a window.

Run `cargo test -p skaf-docs-ui --lib` for standalone tests. The [desktop integration tests](../apps/core/editors/pdf/src/ui/tests/word.rs) exercise Word through the real window, including clipboard handling and switching between document types. `cargo xtask check` rejects direct and transitive dependencies from Docs UI to the PDF editor or PDF engine.

The [Sheets editor](../apps/core/editors/sheets) contains the workbook interface and the shared workspace host for both formats. The [Slides editor](../apps/core/editors/slides) contains the slide workspace and canvas. The [Sheets engine](../apps/core/engines/sheets) and [Slides engine](../apps/core/engines/slides) provide native readers and copy editors for the desktop editors and the MCP server. The [Office format registry](../apps/core/crates/office-formats) defines supported file extensions. [Conversion](../apps/core/crates/create/src/office.rs) checks source signatures before selecting a converter.

The CLI and the print engine share [page range expansion](../apps/core/cli/src/pdf/selection.rs). The standalone CLI owns the directory-handle implementation in [filesystem/root.rs](../apps/core/cli/src/automation/filesystem/root.rs). The [confined-files crate](../apps/core/crates/confined-files) compiles this same source for Docs and MCP. This keeps the standalone package self-contained.

Lock the stable [live-editing marker](../apps/core/crates/docs-controller/src/live.rs). Atomic publication replaces `Working.docx`. The [Word tab task](../apps/core/editors/docs/src/word/live.rs) checks its tab and revision before applying updates. Receiving a document resets undo history.

For new controls, follow the [shared UI test examples](../apps/core/crates/ui/tests/controls.rs). Wire commands in the host. The [design guide](../apps/core/DESIGN.md) covers interaction rules that span components.

## Monorepo tasks

Install [Bun 1.5.0](https://bun.sh/). From the repository root, run `bun install --frozen-lockfile`. For the desktop app and CLI, install the [native build dependencies](#build-and-run). For the public site, install [Node.js](https://nodejs.org/) 22.23.4 or later.

| Command | What it runs |
| --- | --- |
| `bun run build` | Build the desktop Cargo workspace, standalone CLI and Astro site. |
| `bun run check` | Check the desktop, CLI, Astro site and build tools. |
| `bun run test` | Test the desktop, CLI, CLI qualification tools and build tools. |
| `bun run verify` | Check desktop package boundaries, format, lint and test every Rust workspace, and verify the native Word codecs. |
| `bun run dev` | Start the Astro dev server and [desktop hot reload](#gpui-hot-reload). |

| Turborepo workspace | Source |
| --- | --- |
| `@skaf/core` | All [Rust projects](../apps/core), including the [CLI](../apps/core/cli) and [build tools](../apps/core/xtask) in separate Cargo workspaces. |
| `@skaf/docs` | The [Astro public site](../apps/docs). |

Run Rust checks with `bun run check --filter=@skaf/core`. To build the Rust projects in release mode, run `bun run build --filter=@skaf/core -- --release`. Use Cargo from `apps/core` to target an individual Rust crate.

Cargo handles incremental builds for Rust tasks. Turborepo caches the Astro build output under `apps/docs/dist/`.

### Public site

Run these commands from the repository root to work on the site by itself.

```sh
bun run dev --filter=@skaf/docs
bun run check --filter=@skaf/docs
bun run build --filter=@skaf/docs
```

Edit the [home page](../apps/docs/src/pages/index.astro). The build writes a static site to `apps/docs/dist/`.

## Build and run

Install Git, [rustup](https://rustup.rs/) and the [GPUI system dependencies for your platform](https://github.com/zed-industries/gpui/blob/5c1b0816df924172b8130752ab0aec4a1bfc09a2/docs/src/installation.md#system-dependencies). The [toolchain file](../rust-toolchain.toml) pins Rust and its required components. The macOS build uses runtime Metal shaders.

Run `cargo xtask build --desktop-only` to prepare the [dependency patches](../apps/core/vendor/MAINTENANCE.md) and build the app and its dependencies. Add `--release` for an optimized build. Run `cargo xtask build` to build both the desktop and standalone CLI workspaces.

To use rust-analyzer or Cargo directly, enter `apps/core` and run `cargo xtask prepare` once after cloning and again whenever the patches change.

```sh
cd apps/core
cargo xtask prepare
cargo run --locked -p skaf
cargo run --locked -p skaf -- document.pdf
cargo run --locked --manifest-path cli/Cargo.toml -- --help
```

During edits, start with `cargo check --locked -p skaf`, or pass `-p` with the package you changed. For example, use `cargo check --locked -p skaf-pdf` for the PDF and Word editor UI. Run a package test or launch the app when you need to verify behavior. Run one build or check at a time when commands share a Cargo build directory.

Cargo keeps intermediate files and executables in each Cargo workspace’s `target/` directory (or `CARGO_TARGET_DIR`). Set `CARGO_BUILD_BUILD_DIR` if you want to store intermediate build caches elsewhere.

On macOS, `scripts/package-macos.sh` builds `dist/Skaf.app` and the standalone `dist/skaf-cli`. Use `--desktop-only` for the app or `--cli-only` for the CLI and its notices. Pass `debug` for a development build or `--dmg` to create `dist/Skaf.dmg`. The desktop bundle gets its version from the desktop Cargo package. Set `SKAF_MAC_BUILD_VERSION` to override the bundle build number.

The script uses ad-hoc signing by default. Set `SKAF_MAC_SIGN_IDENTITY` to a Developer ID Application identity installed in the local keychain for a hardened-runtime build. Set `SKAF_MAC_NOTARY_PROFILE` to a profile already stored with `notarytool` to submit the release disk image and staple the result. The script saves the finished package locally.

On Linux, run `bash apps/core/scripts/package-linux.sh` to build a native desktop archive. Add `--deb` on Debian or Ubuntu with `dpkg-dev` installed to also build a Debian package. Run the portable archive on a compatible system with the [GPUI runtime dependencies](https://gpui.rs/docs/platforms/linux/).

On Windows, run `pwsh -File apps/core/scripts/package-windows.ps1` from a native Rust build environment. The desktop archive contains `Skaf.exe` and its licenses. The Linux and Windows archives go to `dist`. Relative Cargo target directory overrides start from `apps/core`.

Distribute the verified CLI archive `dist/skaf-cli-macos.tar.gz` or keep the executable with `dist/skaf-cli-licenses/`. Release packaging checks the executable and archive against [the qualification record](../apps/core/cli/QUALIFICATION.json). Changes to shipped bytes require [new qualification](../apps/core/cli/verification/src/preflight.rs). Replaced products are saved together under `target/package-rollback/`.

For everyday compatibility checks, run `cargo test --locked --manifest-path cli/Cargo.toml --test compatibility candidate_commands_and_wire_contracts`. This compares the command list with the reviewed list and checks all 233 tool names, command IDs, read-only flags and input schemas against [the local development snapshot](../apps/core/cli/tests/automation/session/tools.json). The snapshot records the current candidate and runs without a reference executable or sandbox. Review each affected entry when changing a public contract. Release qualification still checks the pinned original independently.

The approved [CLI baseline](../apps/core/cli/verification/BASELINE.json) uses the exact candidate from the previous qualification as the regression reference. The original qualification is preserved at commit `1bc8f322`. If the reference needs to be recovered, build the standalone CLI from that commit with its locked verifier. Check the executable and archive against the recorded hashes before using it. The separately pinned upstream build and source revision supply the provenance comparison.

Run qualification on native macOS using the pinned Rust toolchain and Xcode tools. Fetch the locked dependencies before running the offline build. Put the recorded OpenSSL and Tesseract executables first on `PATH` and unset `SKAF_OPENSSL` and `SKAF_TESSERACT` for both binaries. The verifier uses `sandbox-exec` for isolated acceptance. The live keychain check compares identities in memory and reports only the result and counts.

From `apps/core`, run preflight with the qualified reference, the pinned upstream executable, and the upstream Git checkout.

```sh
cargo run --locked --manifest-path cli/verification/Cargo.toml -- \
  preflight --reference /path/to/qualified/skaf-cli \
  --upstream /path/to/upstream-cli --upstream-source /path/to/upstream-checkout \
  --output /path/to/preflight.json --compare-keychain
```

Run `exercise-matrix` with the passing report, the same reference, and the release candidate whose binary digest matches the report. Use `--summary` to write the new qualification record to a separate path for review and `--archive` to export the verified release archive. After reviewing and adopting the generated record, run `package-macos release --check` to verify the exact package without installing it.

### GPUI hot reload

The launcher uses [Dioxus CLI 0.7.12](https://github.com/DioxusLabs/dioxus/releases/tag/v0.7.12) with GPUI's Subsecond integration. On macOS and Linux, it downloads and verifies the pinned CLI on the first online run if it cannot find that version. The download goes to `~/.local/share/skaf-dev/bin/dx`. Set `DIOXUS_DX` to the absolute path of an existing Dioxus 0.7.12 executable to use it directly.

```sh
./scripts/dev-hot-reload.sh
```

The first launch builds a baseline for patching. Dioxus stores the development bundle and link archive under `apps/core/target/hot-reload` by default. You can override that location with `CARGO_TARGET_DIR`.

Keep the session running and save a change to a GPUI render function. The window refreshes with its current document and page. Use `--interactive false` for plain logs in an agent or terminal without a TUI. To see GPUI's `hot reload applied` message if your shell filters out info logs, launch with `RUST_LOG=gpui::hot_reload=info`. Changes to types that are already part of the running app's state may require a restart. Use the normal `cargo run` command for a regular development build.

## CLI

```sh
dist/skaf-cli info document.pdf
dist/skaf-cli text document.pdf --page 2
dist/skaf-cli render document.pdf --page 1 --dpi 144 --out cover.png
dist/skaf-cli extract document.pdf --pages 3-5 --out chapters.pdf
dist/skaf-cli edit chapters.pdf --rotate 1:90 --out rotated.pdf
dist/skaf-cli combine chapters.pdf rotated.pdf --out combined.pdf
dist/skaf-cli split combined.pdf --every 2 --out-dir parts
```

The CLI also supports `audit`, `check`, `batch`, `tools` and `run`. The last two expose the local tool catalogue and in-process scripts. Use `--help` for arguments. Use trusted scripts and `--root DIR` to constrain script file access.

For a local CLI run, set `SKAF_OPENSSL` or `SKAF_TESSERACT` to the absolute path of a trusted executable to choose a provider. A missing or relative override disables that provider. With no override, Skaf searches absolute entries in `PATH`. Release verification requires both overrides to be unset so it can record and compare the same providers for both binaries.

## Shared document commands

The independent CLI can use the same local operations as MCP. Build both executables into one directory from `apps/core`. The CLI uses the adjacent `skaf-mcp` executable. Its original PDF commands and 233 standalone tools work without that executable.

```sh
cargo build --locked -p skaf-mcp --target-dir target
cargo build --locked --manifest-path cli/Cargo.toml --target-dir target
target/debug/skaf-cli tools --engine --root .
echo '{"path":"sales.xlsx","sheet":1,"row":1,"column":1,"rows":10,"columns":2}' |
  target/debug/skaf-cli run --engine workbook_range --root .
echo '{"path":"sales.xlsx","output":"copy.xlsx","sheet":1,"row":1,"column":1,"values":[[3],[5]]}' |
  target/debug/skaf-cli run --engine workbook_set_range --root . --write-root .
echo '{"path":"copy.xlsx"}' | target/debug/skaf-cli run --engine workbook_verify --root .
```

Each invocation reads one JSON object from standard input and prints the result. The 128 KiB request limit, relative paths, output permissions and copy rules match the server. The desktop uses the same workbook and presentation editing sessions.

### Check interoperability

Run the following in `apps/core` with a Python 3.12 virtual environment active. The check creates temporary files with independent writers, exercises CLI and MCP, reopens saved packages with independent readers and compares original file hashes. It checks PDF pages, Word runs and tables, sparse cells, formula caches, slide positions and untouched media. CI runs this on each desktop platform and stores the timing report. The macOS job also runs the Docs controller against a generated Word file. The Linux job checks 103 DOCX, 158 binary Word, six Excel, four PowerPoint and one PDF file from the [pinned Apache POI data](https://github.com/apache/poi/tree/fbc525241500155221aab68dbf33749f6874372c/test-data). To include the Excel, PowerPoint and PDF samples locally, add `--poi /path/to/poi/test-data` to the Python command. See the [Word codec checks](../apps/core/engines/docs/README.md#local-word-codecs) for the Word fixture variables.

```sh
python -m pip install -r scripts/interop-requirements.txt
cargo build --locked -p skaf-mcp --bins --example interop --target-dir target
cargo build --locked --manifest-path cli/Cargo.toml --target-dir target
python scripts/check-interop.py target/debug --word-session --report target/interop.json
cargo test --locked -p skaf-sheets-engine --lib large_sparse_session -- --nocapture
```

## Local MCP server

From `apps/core`, build the server for a local MCP client.

```sh
cargo build --locked -p skaf-mcp
```

Set the client command to the absolute path of `target/debug/skaf-mcp` (or `skaf-mcp.exe` on Windows). Supply `--root /absolute/path/to/input` as arguments. The server reads PDF properties and page text, Docs body text, worksheet values and formula states, and slide text from this folder. Use paths relative to the input folder in tool calls.

Sheet, row, column, page and paragraph numbers start at one. Use `workbook_rows` for a compact preview with matching `row_numbers`. For XLSX and XLSM, use `workbook_cell` or `workbook_range` for absolute positions. A range includes blank cells, up to 64 rows and 64 columns. Continue from `next_row` or `next_column` until it is null. Read a single cell for a longer value if `truncated` is true.

Each cell distinguishes its current value from a formula's saved cache. Use `workbook_verify` to count matches, differences, missing caches and formulas Skaf cannot evaluate. It reports the first 100 mismatches. See the [calculation limits](../apps/core/engines/sheets/README.md).

Use `slides_layout` to inspect shape IDs, editable bounds and approximate previews. Positions and dimensions use 914,400 English Metric Units per inch. Use the returned ID with `slides_set_shape`, or supply new bounds and text to `slides_insert_text_box`.

Add `--write-root /absolute/path/to/output` to enable `pdf_create`, `docs_create`, `workbook_set_cell`, `workbook_set_range`, `slides_set_paragraph`, `slides_set_shape` and `slides_insert_text_box`. A range write accepts a rectangle of literal values up to 64 by 64. Null clears a cell. One invalid destination rejects the entire batch. Output paths are relative to that folder. Keep the original workbook or presentation extension. The server refuses to overwrite files. Each input or output is limited to 64 MiB.

To present a copy in a new desktop session, set the MCP client command to the desktop executable and pass `--mcp --root /absolute/path/to/input`. The connection uses standard input and output. It opens no network port. The optional output folder follows the same rules as the standalone server.

- `desktop_present` opens a detached PDF or DOCX copy from the input folder with PDF JavaScript disabled.
- `desktop_status` reports the file type, page number, page count and whether the copy has unsaved changes.
- `desktop_go_to_page` navigates the copy. Both status and navigation require the most recently presented tab to be active. Finish any open dialog or edit first.

## OpenDocument password protection

Set `modernOdfEncryption` to `true` in the Docs `file.saveAs` command with a `password` and an `.odt` or `.ott` path to use the modern LibreOffice-compatible encryption profile. Skaf preserves the profile when saving an open OpenDocument file. Newly encrypted files use the legacy profile unless you opt in. Set `modernOdfEncryption` to `false` to write a file for older readers.

## Engine limits

Document JavaScript starts disabled in desktop, CLI and automation sessions. Trusted automation can explicitly enable it within a script via `js_enabled`. See the [desktop engine notes](../apps/core/engines/pdf/README.md) and [CLI compatibility tests](../apps/core/cli/tests/) for limits on document processing, providers and file operations.

## Scope and verification

The desktop app provides page OCR, text redaction, certificate signing, comparison, and accessibility and PDF/A reports through the **PDF Tools** menu. The CLI provides additional batch and automation workflows. See the [editor guide](editor.md) for the desktop steps.

Run `cargo xtask check` for desktop package boundaries and the bootstrap workspace checks. For the full matrix, install the Word engine's WebAssembly target with `rustup target add wasm32-unknown-unknown`, then run `cargo xtask check --full`. Add `--offline` to use cached sources for preparation and checks. GitHub Actions runs the full matrix on macOS, checks Linux and Windows compilation, and checks and builds the documentation site. Run `cargo audit --deny unmaintained` separately when reviewing dependency advisories.

Run `cargo xtask --help` for the full task list. On macOS or Linux, `cargo xtask benchmark` measures the engine and writes `apps/core/target/benchmark.json`. Use `cargo xtask focused --baseline /path/to/previous/source` to compare word matching and OCR against a prepared source snapshot. Both commands use `/usr/bin/time` to measure peak memory.

## License

Skaf is available under the [MIT License](../LICENSE). Third-party code, fonts and icons retain their own licenses.

The macOS packaging script uses `cargo xtask licenses` to collect notices for the locked desktop build. The app includes `LICENSE`, `THIRD-PARTY-NOTICES.txt` and the accompanying license files in `Skaf.app/Contents/Resources/`. The CLI uses a separate inventory based on its own lockfile and renderer sources. See [packaging notes](../apps/core/licenses/README.md) for how to update the notices.

## Sources

See the [desktop engine attribution](../apps/core/engines/pdf/NOTICE.md), [original MIT license](../apps/core/engines/pdf/LICENSE-MIT) and [standalone CLI notices](../apps/core/cli/notices/). The native interface uses [GPUI](https://github.com/zed-industries/gpui), GPUI Component and bundled [Solar icons](../apps/core/assets/LICENSE-SOLAR).
