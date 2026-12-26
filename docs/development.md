# Skaf development guide

The desktop app is built with Rust and Zed GPUI and uses the [Skaf PDF engine](../engines/pdf/README.md) and [backend crates](../crates). The [standalone CLI](../cli/) implements the command and automation interfaces in its own Rust workspace. There is no automation server or remote control endpoint.

## Editor packages

[The desktop launcher](../src/main.rs) starts GPUI, handles command-line paths and file-open events, and configures the window. Run it with `cargo run --locked -p skaf` after [preparing the workspace](#build-and-run).

| Package | Source | Current responsibilities |
| --- | --- | --- |
| `skaf-ui` | [crates/ui](../crates/ui) | Window frames, document tabs, GPUI controls, themes, icons and motion |
| `skaf-pdf-engine` | [engines/pdf](../engines/pdf) | PDF sessions, rendering, editing, undo and save operations |
| `skaf-pdf` | [editors/pdf](../editors/pdf) | PDF editor, document tabs, page views, tools and UI tests |
| `skaf-docs-engine` | [engines/docs](../engines/docs) | Document sessions, editing commands, undo, layout and export |
| `skaf-docs` | [editors/docs](../editors/docs) | Checked document storage, format registry and macOS conversion commands |
| `skaf-sheets` | [editors/sheets](../editors/sheets) | Workbook formats and macOS Excel export commands |
| `skaf-slides` | [editors/slides](../editors/slides) | Presentation formats and macOS PowerPoint export commands |

The [Docs view](../editors/pdf/src/word.rs) uses the existing GPUI host and keeps a separate Docs session for each Word tab. The headless Docs crate provides storage and the editing API. Sheets and Slides still import as PDF copies. See the [interoperability checks](word-processing-results.md). The [Office format registry](../crates/create/src/office/format.rs) uses each package’s extension list for file selection, recognition and Combine Files. The [conversion code](../crates/create/src/office.rs) checks file signatures and manages the external converters. The [PDF export writers](../crates/export) handle the reverse direction.

[Live editing](../editors/docs/src/live.rs) keeps a separate `Working.docx` in a new `.skaflive` directory. Writers lock the stable `.skaf-live-v1` marker because each publish replaces the DOCX atomically. The [tab task](../editors/pdf/src/word/live.rs) polls in the background every 650 ms and checks the tab and revision before applying results. Receiving a document resets undo history. Keep the tests for concurrent changes, overlapping edits, invalid replacements and lock contention in `cargo test -p skaf-docs --test live`. Run `cargo test -p skaf-pdf two_live_windows` for the controls and tab lifecycle.

### Using the shared UI

Desktop views can import controls directly from [`skaf_ui`](../crates/ui/src/lib.rs). The launcher registers `skaf_ui::SolarIcons` and calls `skaf_ui::init` once at startup. When opening a window, call `skaf_ui::theme::set_theme` with its palette. Use `skaf_ui::palette(cx)` to read the current colors.

Keep document state and commands in each editor. Pass a GPUI listener to `action_button` or a view callback to `inspector::checkbox`. The [standalone formatting view](../crates/ui/tests/controls.rs) shows both patterns. The [PDF bindings](../editors/pdf/src/ui/button.rs) show how to connect the same controls to editor commands.

The [shared Home view](../crates/ui/src/home.rs) defines the four file types and their creation labels. Editors supply the commands for each type. Use [`skaf_ui::chrome`](../crates/ui/src/chrome.rs) for title bars, tab strips and toolbars. Each editor supplies its own tab selection and close actions, as in the [PDF title bar](../editors/pdf/src/ui/titlebar.rs).

Keep `skaf-ui` independent of the engine and editor packages. When adding desktop views for Docs, Sheets or Slides, keep their format registries usable without GPUI so conversion works in headless builds.

Run `cargo test --locked -p skaf-ui -p skaf-pdf` for shared controls and PDF integration tests and `cargo test --locked -p skaf-create office` for Office recognition and conversion tests.

## Build and run

Install Git, [rustup](https://rustup.rs/) and the [GPUI system dependencies for your platform](https://github.com/zed-industries/gpui/blob/5c1b0816df924172b8130752ab0aec4a1bfc09a2/docs/src/installation.md#system-dependencies). The workspace pins Rust 1.100.0. The macOS build uses runtime Metal shaders.

Run `cargo xtask build` from the repository root to prepare the [dependency patches](../vendor/MAINTENANCE.md) and build both the editor and CLI. Add `--release` for an optimized build.

To use rust-analyzer or Cargo directly, run `cargo xtask prepare` once after cloning and again whenever the patches change.

```sh
cargo xtask prepare
cargo run --locked -p skaf
cargo run --locked -p skaf -- document.pdf
cargo run --locked --manifest-path cli/Cargo.toml -- --help
```

On macOS, `scripts/package-macos.sh` builds an ad-hoc-signed `dist/Skaf.app` and the standalone `dist/skaf-cli`. The CLI packager runs in a separate Rust workspace. Use `scripts/package-macos.sh --cli-only` to replace just the CLI and its notices. Pass `debug` for a development build. The app is not notarized.

Distribute the verified CLI archive `dist/skaf-cli-macos.tar.gz` or keep the executable with `dist/skaf-cli-licenses/`. Release packaging checks the executable and archive against [the qualification record](../cli/QUALIFICATION.json). Changes to shipped bytes require [new qualification](../cli/verification/src/preflight.rs). Replaced products are saved together under `target/package-rollback/`.

### GPUI hot reload

Use the [Dioxus CLI 0.7.12](https://github.com/DioxusLabs/dioxus/releases/tag/v0.7.12) to run the editor with GPUI's Subsecond integration. If the Dioxus `dx` is on your `PATH`, run the script directly. If another tool provides `dx`, set `DIOXUS_DX` to the absolute path of the Dioxus executable or place it at `~/.local/share/skaf-dev/bin/dx`.

```sh
./scripts/dev-hot-reload.sh
```

Save a change to a GPUI render function while the editor is running. The window refreshes with its current document and page. To see GPUI's `hot reload applied` message if your shell filters out info logs, launch with `RUST_LOG=gpui::hot_reload=info`. Changes to types that are already part of the running app's state may require a restart. Use the normal `cargo run` command for a regular development build.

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

## Engine limits

Document JavaScript starts disabled in desktop, CLI and automation sessions. Trusted automation can explicitly enable it within a script via `js_enabled`. See the [desktop engine notes](../engines/pdf/README.md) and [CLI compatibility tests](../cli/tests/) for limits on document processing, providers and file operations.

## Scope and verification

This is a GPUI desktop implementation of core document workflows. Advanced prepress, certificate signing, OCR review, rich text reflow, and true redaction have no dedicated GUI here. The reader shows one page at a time. The CLI provides additional automation workflows.

```sh
cargo fmt --manifest-path xtask/Cargo.toml --check
cargo test --locked --manifest-path xtask/Cargo.toml
cargo xtask cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
cargo test --locked --manifest-path cli/Cargo.toml --workspace
cargo test --locked --manifest-path cli/verification/Cargo.toml
cargo run --locked --manifest-path cli/verification/Cargo.toml -- --help
cargo audit --deny unmaintained  # requires cargo-audit
```

Run `cargo xtask --help` for the full task list. On macOS or Linux, `cargo xtask benchmark` measures the engine and writes `target/benchmark.json`. Use `cargo xtask focused --baseline /path/to/previous/source` to compare word matching and OCR against a prepared source snapshot. Both commands use `/usr/bin/time` to measure peak memory.

## License

Skaf is available under the [MIT License](../LICENSE). Third-party code, fonts and icons retain their own licenses.

The macOS packaging script uses `cargo xtask licenses` to collect notices for the locked desktop build. The app includes `LICENSE`, `THIRD-PARTY-NOTICES.txt` and the accompanying license files in `Skaf.app/Contents/Resources/`. The CLI uses a separate inventory based on its own lockfile and renderer sources. See [packaging notes](../licenses/README.md) for how to update the notices.

## Sources

See the [desktop engine attribution](../engines/pdf/NOTICE.md), [original MIT license](../engines/pdf/LICENSE-MIT) and [standalone CLI notices](../cli/notices/). The native interface uses [GPUI](https://github.com/zed-industries/gpui), GPUI Component and bundled [Solar icons](../assets/LICENSE-SOLAR).
