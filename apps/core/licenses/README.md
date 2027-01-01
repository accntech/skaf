# Skaf release notices

Run `cargo xtask licenses target/notices` to inspect the files without rebuilding the app. The macOS packaging script runs the same collector before signing. It reads the active Rust toolchain, Cargo's locked native dependency tree and the local sources. This collector is for the desktop app, including its build dependencies. It preserves the engine attribution, original MIT text and embedded source notices. Crate license expressions in the index describe upstream choices. A single Apache 2.0 text covers packages distributed under that option when their archives omit a license file.

When dependencies change, review new licenses and nested data files, especially fonts, copied code, and packages with multiple simultaneous obligations. Check `extra_notices` and `upstream_notices` in the [collector](../xtask/src/licenses.rs) against the new revisions. The generator includes the license paths from optional Craft font manifests when `CRAFT_FONTS_DIR` is set. The OCR models in `ATTRIBUTION.toml` are separate downloads and are absent from the app and CLI packages.

The `epaint_default_fonts` archive ships its notices under `fonts/`. The collector
includes the Hack and Bitstream Vera notice, the SIL Open Font License, the
Ubuntu Font Licence, and the egui icon attribution and MIT license. The
upstream MIT notice covers the crate code.

## Standalone CLI

`scripts/package-macos.sh --cli-only` runs the [standalone packager](../cli/verification/src/package.rs). It stages the executable, Skaf license and target-specific notices using the same checks as [preflight](../cli/verification/src/preflight.rs). The archive contains `skaf-cli`, `LICENSE` and `notices/`. The unpacked distribution keeps the latter two inside `dist/skaf-cli-licenses/`. This directory is replaced as a unit, so notices from an older release cannot be mixed into a new one.

The release gate compares both binary and archive hashes with the [qualification record](../cli/QUALIFICATION.json). Debug builds still check the dependency graph, native libraries, notices, and command inventory. Keep old executable and license pairs together for rollback. The independent `apps/core/cli/` workspace uses its own manifest and lockfile. The desktop attribution comes from `engines/pdf/`.

## Supplementary files

`source-notices.txt` preserves copyright and license notices inside source files and Adobe glyph data. Each section identifies the original package version and source file or contributor group. Review these excerpts when those packages change.

These notices fill gaps in the crates.io archives. The links point to revisions from the crates' source metadata.

| File | Origin |
| --- | --- |
| `alloc-stdlib-BSD.txt` | Dropbox [0.2.4](https://github.com/dropbox/rust-alloc-no-stdlib/blob/ae42d22078b98549e987d2f03d12df7b984fde47/LICENSE) and [0.3.0](https://github.com/dropbox/rust-alloc-no-stdlib/blob/0a81fd6928ea3b33c8cd484aa4575d50ffb98012/LICENSE) |
| `boa-MIT.txt` | [Boa 0.22.0](https://github.com/boa-dev/boa/blob/337a3668a0dc86dd401ea20906e782249a64a228/LICENSE-MIT) and [utility crates](https://github.com/boa-dev/boa/blob/ad8739f5e0b51d20faf7a2cce98afa5c40121438/LICENSE-MIT) |
| `epaint_default_fonts-MIT.txt` | [egui 0.37.0](https://github.com/emilk/egui/blob/841a328ba2dd8f6996beb7189ebb7fc00e668a2a/LICENSE-MIT) |
| `harfrust-MIT.txt` | [HarfRust 0.5.2](https://github.com/harfbuzz/harfrust/blob/efdae3142ab76a2f1524d72cff9e3dfdc5afd7ca/LICENSE) |
| `i_key_sort-MIT.txt` | [iKeySort 0.12.0](https://github.com/iShape-Rust/iKeySort/blob/688424e09b7758d04e62e350160d164c7384f54b/LICENSE) |
| `objc2-MIT.txt`, `objc2-LICENSE.md` | [Original MIT text](https://github.com/madsmtm/objc2/blob/5237cbf081d04ef75a1f6a207b4018e7c1ae7438/LICENSE.txt) and [licensing notes for objc2 0.6.5 and related crates](https://github.com/madsmtm/objc2/blob/d7d2fa23ceaa5e6096c923b081040e5d81b3b9df/LICENSE.md) |
| `RaTeX-MIT.txt`, `RaTeX-THIRD_PARTY_NOTICES.txt`, `RaTeX-KaTeX-fonts-NOTICE.txt`, `RaTeX-SIL-OFL-1.1.txt` | [RaTeX 0.1.14 license and font notices](https://github.com/erweixin/RaTeX/tree/08cae05377938391117913ca4f278e6a3ffb6a8a) |
| `Symphonia-MPL-2.0.txt` | [Symphonia 0.5.5](https://github.com/pdeljanov/Symphonia/blob/6d533f26150953a882a6a111ebd13f0abf7129d5/LICENSE) |
| `qrcodegen-MIT.txt` | Project Nayuki, from the header of `src/lib.rs` in [qrcodegen 1.8.0](https://docs.rs/crate/qrcodegen/1.8.0/source/src/lib.rs). |
| `seahash-MIT.txt` | [SeaHash 4.1.0](https://gitlab.redox-os.org/redox-os/seahash/-/blob/94b632aeac099031c373599313d5b5f0acbbaec0/Cargo.toml) declares MIT and lists the authors. Neither the archive nor the source revision contains a license file. This notice combines that attribution with the [standard MIT terms](https://opensource.org/license/mit). |
| `taffy-MIT.txt` | [Taffy 0.16.1](https://github.com/DioxusLabs/taffy/blob/d0ab9cf7344d702d2d24774d31e5237bde989c14/LICENSE) |
