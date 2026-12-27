# Skaf development guide

The desktop app is built with Rust and Zed GPUI and uses the [Skaf PDF engine](../engines/pdf/README.md) and [backend crates](../crates). The [standalone CLI](../cli/) implements the command and automation interfaces in its own Rust workspace. There is no automation server or remote control endpoint.

## Editor packages

The [launcher](../app/src/main.rs) initializes GPUI. The [PDF host](../editors/pdf) owns tab state and binds commands to [shared controls](../crates/ui). The [Word tab](../editors/pdf/src/word.rs) owns a Docs session per tab. [Docs](../editors/docs), [Sheets](../editors/sheets) and [Slides](../editors/slides) provide headless format recognition for the [Office registry](../crates/create/src/office/format.rs). [Conversion](../crates/create/src/office.rs) checks source signatures before selecting a converter. Sheets and Slides import as PDF copies.

Lock the stable [live-editing marker](../editors/docs/src/live.rs). Atomic publication replaces `Working.docx`. The [Word tab task](../editors/pdf/src/word/live.rs) checks its tab and revision before applying updates. Receiving a document resets undo history.

For new controls, follow the [shared UI test examples](../crates/ui/tests/controls.rs). Wire commands in the host. The [design guide](../DESIGN.md) covers interaction rules that span components.

## Build and run

Install Git, [rustup](https://rustup.rs/) and the [GPUI system dependencies for your platform](https://github.com/zed-industries/gpui/blob/5c1b0816df924172b8130752ab0aec4a1bfc09a2/docs/src/installation.md#system-dependencies). The [toolchain file](../rust-toolchain.toml) pins Rust and its required components. The macOS build uses runtime Metal shaders.

Run `cargo xtask build --desktop-only` to prepare the [dependency patches](../vendor/MAINTENANCE.md) and build the app and its dependencies. Add `--release` for an optimized build. Run `cargo xtask build` to build both the desktop and standalone CLI workspaces.

To use rust-analyzer or Cargo directly, run `cargo xtask prepare` once after cloning and again whenever the patches change.

```sh
cargo xtask prepare
cargo run --locked -p skaf
cargo run --locked -p skaf -- document.pdf
cargo run --locked --manifest-path cli/Cargo.toml -- --help
```

During edits, start with `cargo check --locked -p skaf`, or pass `-p` with the package you changed. For example, use `cargo check --locked -p skaf-pdf` for the PDF and Word editor UI. Run a package test or launch the app when you need to verify behavior. Run one build or check at a time when commands share a Cargo build directory.

Cargo keeps intermediate files under `skaf-build` in its Cargo home, with a separate cache for each workspace. When Cargo home is on the internal drive, a checkout on USB can use that drive for its build cache. The first build populates the new cache. Executables still go to `target/` or `CARGO_TARGET_DIR`. Set `CARGO_BUILD_BUILD_DIR` to override the cache location, or set it to `'{workspace-root}/target'` to use the checkout's existing cache.

On macOS, `scripts/package-macos.sh` builds an ad-hoc-signed `dist/Skaf.app` and the standalone `dist/skaf-cli`. The CLI packager runs in a separate Rust workspace. Use `scripts/package-macos.sh --cli-only` to replace just the CLI and its notices. Pass `debug` for a development build. The app is not notarized.

Distribute the verified CLI archive `dist/skaf-cli-macos.tar.gz` or keep the executable with `dist/skaf-cli-licenses/`. Release packaging checks the executable and archive against [the qualification record](../cli/QUALIFICATION.json). Changes to shipped bytes require [new qualification](../cli/verification/src/preflight.rs). Replaced products are saved together under `target/package-rollback/`.

### GPUI hot reload

The launcher uses [Dioxus CLI 0.7.12](https://github.com/DioxusLabs/dioxus/releases/tag/v0.7.12) with GPUI's Subsecond integration. On macOS and Linux, it downloads and verifies the pinned CLI on the first online run if it cannot find that version. The download goes to `~/.local/share/skaf-dev/bin/dx`. Set `DIOXUS_DX` to the absolute path of an existing Dioxus 0.7.12 executable to use it directly.

```sh
./scripts/dev-hot-reload.sh
```

The first launch builds a baseline for patching. Dioxus stores the development bundle and link archive under `skaf-hot-reload` in Cargo home by default. You can override that location with `CARGO_TARGET_DIR`.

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

## Engine limits

Document JavaScript starts disabled in desktop, CLI and automation sessions. Trusted automation can explicitly enable it within a script via `js_enabled`. See the [desktop engine notes](../engines/pdf/README.md) and [CLI compatibility tests](../cli/tests/) for limits on document processing, providers and file operations.

## Scope and verification

This is a GPUI desktop implementation of core document workflows. Advanced prepress, certificate signing, OCR review, rich text reflow, and true redaction have no dedicated GUI here. The reader shows one page at a time. The CLI provides additional automation workflows.

Run `cargo xtask check` for desktop package boundaries and the bootstrap workspace checks. Run `cargo xtask check --full` for desktop formatting, Clippy and tests, plus tests in the standalone CLI and qualification workspaces. Add `--offline` to use cached sources for preparation and these checks. Run `cargo audit --deny unmaintained` separately when reviewing dependency advisories.

Run `cargo xtask --help` for the full task list. On macOS or Linux, `cargo xtask benchmark` measures the engine and writes `target/benchmark.json`. Use `cargo xtask focused --baseline /path/to/previous/source` to compare word matching and OCR against a prepared source snapshot. Both commands use `/usr/bin/time` to measure peak memory.

## License

Skaf is available under the [MIT License](../LICENSE). Third-party code, fonts and icons retain their own licenses.

The macOS packaging script uses `cargo xtask licenses` to collect notices for the locked desktop build. The app includes `LICENSE`, `THIRD-PARTY-NOTICES.txt` and the accompanying license files in `Skaf.app/Contents/Resources/`. The CLI uses a separate inventory based on its own lockfile and renderer sources. See [packaging notes](../licenses/README.md) for how to update the notices.

## Sources

See the [desktop engine attribution](../engines/pdf/NOTICE.md), [original MIT license](../engines/pdf/LICENSE-MIT) and [standalone CLI notices](../cli/notices/). The native interface uses [GPUI](https://github.com/zed-industries/gpui), GPUI Component and bundled [Solar icons](../assets/LICENSE-SOLAR).
