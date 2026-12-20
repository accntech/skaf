# Maintaining dependency patches

Run the commands from the repository root with Git and the pinned Rust toolchain.
The [xtask workspace](../xtask/Cargo.toml) has a separate lockfile so Cargo can
compile it before the application’s path dependencies exist.

```sh
cargo xtask cargo test --locked --workspace
```

The wrapper runs [preparation](../xtask/src/patches.rs) before Cargo and
keeps Cargo's stdout available for tools that parse JSON. It forwards offline
mode from `--offline`, `--frozen` or `CARGO_NET_OFFLINE=true`. The macOS packaging
script, license collector and development launcher also prepare their dependencies.

## Using Cargo directly

Run `cargo xtask prepare` after cloning or changing the patches,
before rust-analyzer or plain Cargo reads [Cargo.toml](../Cargo.toml). Cargo
resolves path dependencies before it runs any build script.

The [manifest](../patches/manifest.json) selects sources and files to keep.
Preparation reads Cargo's local caches when available. Otherwise it downloads
five checksum-pinned crates and fetches pinned commits for Craft and
WordCraft. Downloads go to `vendor/.patch-cache/`. It verifies each patch,
applies it in staging and verifies every output tree before replacing the
generated `vendor/.prepared/` directory. Both directories are ignored by Git.
Changes made inside a generated package can be overwritten.

- `CARGO_NET_OFFLINE=true cargo xtask prepare` uses only cached sources for both
  xtask and the patches. Use `cargo xtask prepare --offline` to restrict just
  patch preparation.
- `cargo xtask prepare --check` detects missing or modified
  output without writing files or making network requests.
- `cargo test --locked --manifest-path xtask/Cargo.toml` tests the tools offline
  and checks the manifest against Cargo's overrides and lockfile.

## Local changes to retire

| Local patches | When to remove them |
|---|---|
| Craft localization, metadata, MIME and PDF | Move all Craft pins together when these six packages stop pulling in Chrono. The patches use `time` and the browser's Date API. |
| GPUI Base | The Linux reduced-motion integration supports ashpd 0.14 or later. The menu API must also match GPUI. Keep the scroll motion option until upstream can disable momentum at the edge while preserving direct pull resistance. |
| GPUI Component | The palette macros drop `paste`. Check the pinned GPUI menu and typed font-feature APIs, including tabular numerals. Keep the MenuSurfaces hook until upstream supports custom backgrounds for open menus and highlighted rows. |
| AccessKit Unix | The native adapter supports zbus 6 and compatible AT-SPI releases. The current patch uses the published NexAccess adapter, common types, protocol and proxies. Verify the event and cache signatures, socket registration, executor and proxy behavior together. |
| NexAccess AT-SPI Proxies | The Application proxy uses the accessible root and Cache uses the cache path. Keep the regression tests until a release passes them without the two routing fixes. |
| rav1e | A compatible release uses `pastey` or removes `paste`. This 0.8.1 backport preserves the optional AVIF encoder required by the lockfile. Test both color and alpha streams when updating. |

## WordCraft

The layout and PDF patches keep dot-dash and dot-dot-dash underlines distinct
from dashed underlines in both the page raster and PDF output. Remove the
stroke changes when upstream supports these patterns. Keep the source
revisions aligned with the engine pin in `editors/docs/Cargo.toml`.

The layout patch also lets the Docs editor draw clickable web links in blue
with a single underline. Keep `DisplayOptions::link_color` until upstream
supports styling links on screen without changing saved or exported content.

The desktop editor pins WordCraft in editors/docs/Cargo.toml. WordCraft and Skaf use different revisions of craft-libs. A repository-wide path override for DOCX or DrawingML would mix the two revisions’ XML and document types. Each revision therefore uses its own upstream DOCX and DrawingML. WordCraft itself also needs Chrono. The patch inventory test limits direct Chrono use to the document readers and WordCraft. Keep the krilla override aligned with the prepared craft-pdf writer.

## Linux accessibility

[NexAccess](https://github.com/thirawat27/nexaccess) is an independent fork.
The two fixed D-Bus paths are `/org/a11y/atspi/accessible/root` for Application
and `/org/a11y/atspi/cache` for Cache. Other object proxies keep the selected
node's path. All retain the original destination. The regression tests adapt
[AT-SPI's proxy tests](https://github.com/odilia-app/atspi/blob/2f3e21e5ad8811b8d8967bf787a2289be03dfb40/atspi-proxies/src/proxy_ext/tests.rs)
and cover the Bus, Status and Socket proxies that AccessKit uses directly.

On Linux, run the standalone proxy tests after preparing the packages. The
command below copies the prepared crate to a temporary directory so Cargo
writes its test lockfile outside the verified tree.

```sh
(
    set -eu
    probe=$(mktemp -d)
    trap 'rm -rf "$probe"' EXIT
    cp -R vendor/.prepared/nexaccess-atspi-proxies "$probe/proxies"
    cp Cargo.lock "$probe/proxies/"
    dbus-run-session -- cargo test --manifest-path "$probe/proxies/Cargo.toml" --lib
)
```

## Upstream revisions

The [manifest](../patches/manifest.json) tracks the selected upstream sources.
Cargo locks full Git commit hashes. Printing uses the same WinPrint revision
as Craft. The AVIF and accessibility dependencies no longer use PR commits.

| Source | Reason and replacement condition |
|---|---|
| [GPUI and GPUI Platform](https://github.com/zed-industries/gpui/commit/5c1b0816df924172b8130752ab0aec4a1bfc09a2) | This revision uses Skrifa and ashpd 0.14 and keeps the RGBA window capture API used by the dialog backdrop. Upgrade the core and platform packages together. Their Git dependencies also supply the Linux platform and wgpu renderer. |
| [fontdb](https://github.com/RazrFalcon/fontdb/commit/aaf5220300454ce30d07fb88d9722927521b7799) | The upstream parser migration still declares 0.23, as required by Cosmic Text 0.19.0. Use a registry release when the renderer accepts a Cosmic Text release with fontdb 0.24 or later. Verify right-to-left text and color glyphs on Linux. |
| [fmt-derive](https://github.com/danielschemmel/fmt-derive/commit/5d7457b49112f3096dc62592b0e48e5809a6f261) | Switch once a compatible crates.io release includes the `manyhow` migration for WinPrint. The pin also supplies fmt-derive-proc. |

The separate [PKCS#7](craft-pkcs7/PATCH.md), [lopdf](lopdf/PATCH.md),
`vello_common` and `vello_cpu` source overrides predate these changes.
Preserve their signature, parser and rendering fixes when updating them.

## Checking upstreams

Run `cargo xtask upstreams` for a human-readable report
or add `--json` for tooling. It compares stable, non-yanked registry versions
and default-branch Git heads against the manifest. A different head can be
unrelated to the patch. The command never updates pins. Lookup errors exit 2.
With `--fail-on-updates`, candidates exit 1 and an unchanged set exits 0.

1. Check the candidate's dependency declarations, enabled features and API.
   Remove its override and corresponding manifest entry and patch together
   when trying an upstream replacement. Resolve the new graph and review the
   lockfile diff. Keep unrelated pins unchanged.
2. If a backport is still needed, edit a scratch copy of the selected source.
   With pristine files under `a/` and modified files under `b/`, use
   `git diff --no-index --no-prefix --binary a b > name.patch` (exit 1 means
   differences). Review the diff and include upstream licenses and notices.
   Update the source pin, patch SHA-256 and reviewed tree digest in the manifest.
   From the root, compute the patch and reconstructed tree digests.

   ```sh
   cargo xtask hash patches/name.patch /path/to/b
   ```

3. Run the automation tests and prepare again. Inspect
   `cargo tree --locked --workspace --target all` and run
   `cargo audit --deny unmaintained`, `cargo fmt --all --check`,
   `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`
   and `cargo test --locked --workspace --no-fail-fast`.
4. Check printing and signing on Windows, plus portals and accessibility on
   Linux. Regenerate notices with `cargo xtask licenses <output-directory>`.
   Update the inventory after verification.
