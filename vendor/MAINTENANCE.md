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
five checksum-pinned crates and fetches the pinned Craft revision.
Downloads go to `vendor/.patch-cache/`. It verifies each patch,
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
| Craft metadata, MIME and PDF | Move all Craft pins together when these packages stop pulling in Chrono. The patches use `time` and the browser's Date API. |
| GPUI Base | The Linux reduced-motion integration supports ashpd 0.14 or later. The menu API must also match GPUI. Keep the scroll motion option until upstream can disable momentum at the edge while preserving direct pull resistance. |
| GPUI Component | The palette macros drop `paste`. Check the pinned GPUI menu and typed font-feature APIs, including tabular numerals. Keep the MenuSurfaces hook until upstream supports custom backgrounds for open menus and highlighted rows. |
| AccessKit Unix | The native adapter supports zbus 6 and compatible AT-SPI releases. The current patch uses the published NexAccess adapter, common types, protocol and proxies. Verify the event and cache signatures, socket registration, executor and proxy behavior together. |
| NexAccess AT-SPI Proxies | The Application proxy uses the accessible root and Cache uses the cache path. Keep the regression tests until a release passes them without the two routing fixes. |
| rav1e | A compatible release uses `pastey` or removes `paste`. This 0.8.1 backport preserves the optional AVIF encoder required by the lockfile. Test both color and alpha streams when updating. |

## Docs engine

The [Docs engine](../engines/docs/README.md) and its supporting crates are
maintained in the workspace. Keep the Krilla override aligned with the
prepared craft-pdf writer.

The [code-page adapter](../crates/code-pages/compat) provides the
\`craft-codepage\` interface to both pinned library revisions. Its tables come
from [the Rust generator](../xtask/src/generate/code_pages.rs). Run
`cargo xtask generate code-pages` to rebuild them.

The [local codec adapter](../crates/text-codecs/compat) satisfies the
`craft-mime` package name in the pinned HTML and LaTeX dependencies. Cargo
selects the adapter directly from the workspace. When updating either importer,
check for new API calls beyond `transfer::base64` and `detect::decode`.

[Skaf Docs proofing](../crates/proof) is a workspace crate. Follow the
[English data instructions](../crates/proof/README.md#english-data) to
rebuild the indexes with `cargo xtask generate english`. Check both local
and embedded language data builds when changing file formats.

## Local image and PDF codecs

These packages use the dependency names expected by existing callers. Cargo
resolves them from workspace paths.

| Local package | Format and compatibility checks |
|---|---|
| [TIFF](compat/tiff) | Classic TIFF and BigTIFF directories, strips, tiles, nested Exif and camera metadata. See [TIFF 6.0](https://www.itu.int/itudoc/itu-t/com16/tiff-fx/docs/tiff6.pdf) and the [BigTIFF format](https://libtiff.gitlab.io/libtiff/specification/bigtiff.html). The published TIFF library encodes RGBA16 samples. |
| [DDS](compat/dds) | [Classic and DX10 containers](https://learn.microsoft.com/en-us/windows/win32/direct3ddds/dx-graphics-dds-pguide), mipmaps and [BC1 through BC5](https://learn.microsoft.com/en-us/windows/win32/direct3d11/texture-block-compression-in-direct3d-11). Check exact pixels for lossless encoding and decoded error bounds for compressed textures. |
| [PostScript scanner](compat/postscript) and [CMap](compat/cmap) | [PDF character maps](https://opensource.adobe.com/dc-acrobat-sdk-docs/standards/pdfstandards/pdf/PDF32000_2008.pdf#page=301) with mixed code widths, Unicode ranges and inherited maps. Official Hayro provides the embedded Adobe resources under their own licenses. |
| [JPEG](compat/jpeg) | Skaf owns the header reader, restart-indexed band reconstruction, coefficient remux and low-memory encoder. The Apache-licensed OxiArc JPEG 0.4.2 decoder handles multi-scan, progressive, arithmetic and 12-bit frames. Its local patch uses input slices and bounds intermediate planes and scan work. The upstream archive has SHA-256 `ced146f375e36f693f120ad867f554b29ad826cf72b42a509c7d653de830a219`. Compare sparse seeks, damaged intervals, colour channels, reduced samples and encoded coefficients. |
| [PDF stream codecs](compat/stream-codecs) | ASCII filters, predictors and bounded LZW, fax and [JBIG2](https://www.itu.int/rec/T-REC-T.88-200002-S/en). Verify per-stream output and work limits and exact pixels when JBIG2 shares symbols between pages. Decoding JBIG2 still uses bounded Hayro. |
| [Print color management](compat/cms) | ICC parsing and transforms use Moxcms. The adapter handles rendering intent, media white, black-point compensation and bounded transform caching. Compare output with actual matrix and LUT profiles. |
| [XML](compat/xml) | Re-exports `xml-tree` under the `craft-xml` package name for pinned PDF crates. |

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

The separate [PKCS#7](forks/craft-pkcs7/PATCH.md), [lopdf](forks/lopdf/PATCH.md),
`forks/vello_common` and `forks/vello_cpu` source overrides predate these changes.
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
