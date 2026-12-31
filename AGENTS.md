# Skaf repository instructions

## Build and verify

- For desktop Rust changes, run `cargo xtask cargo check --locked -p <package>` from the repository root and run focused tests for the behavior you changed. The wrapper prepares dependencies before running Cargo. For plain Cargo or rust-analyzer, run `cargo xtask prepare` first and use `apps/core` as the workspace. Run standalone CLI commands from `apps/core/cli`, which has its own lockfile. See the [build guide](docs/development.md#build-and-run).
- For dependency patches, edit the tracked [patch sources and manifest](apps/core/patches) and regenerate `apps/core/vendor/.prepared/`. See [dependency maintenance](apps/core/vendor/MAINTENANCE.md).
- Run `cargo xtask check` when desktop package dependencies change. It checks dependency boundaries and runs build-tool tests. For the full Rust matrix, use `cargo xtask check --full`. For public-site changes, run `bun run check --filter=@skaf/docs` from the repository root. See the [verification guide](docs/development.md#scope-and-verification) and [site commands](docs/development.md#public-site).

## Desktop UI

- Read the [desktop design guide](apps/core/DESIGN.md) before changing editor UI. Reuse controls from `apps/core/crates/ui` and wire document commands in the editor or host. Keep the shared UI and desktop shell independent of editors and engines. For Docs tab state and its window host, see the [editor package guide](docs/development.md#editor-packages).

## In-app dialogs

When adding a dialog or changing its frame or footer, use the shared components in [ui/src/dialog.rs](apps/core/crates/ui/src/dialog.rs). For a GPUI-hosted dialog, build the card with `ui::dialog::form` inside `WindowExt::open_dialog`, as [More borders](apps/core/editors/office-ui/src/render/sheet_format/border_menu.rs) does. For dialogs in the workspace's own host, use `ui::dialog::card`.

If a dialog needs a capability the shared component lacks, extend the shared component. Before finishing, verify that each new or restyled dialog renders the shared Skaf frame.

## Document and automation compatibility

- For changes to importing, saving, or exporting documents, use the [interoperability checks](docs/development.md#check-interoperability). Where supported, reopen the edited file with an independent reader and verify that operations that save a copy preserve the original.
- For changes to standalone CLI commands or tool schemas, run `cargo test --locked --test compatibility candidate_commands_and_wire_contracts` from `apps/core/cli` and review each affected entry in the [tool snapshot](apps/core/cli/tests/automation/session/tools.json).
