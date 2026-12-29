# Local Vello CPU changes

This directory is based on the crates.io release of `vello_cpu 0.2.0`.
It is selected by the desktop workspace's Cargo patch and used with the
[Vello Common fork](../vello_common/PATCH.md).

| File | Reason for the override |
| --- | --- |
| `src/dispatch/mod.rs`, `src/dispatch/single_threaded.rs`, `src/render.rs` | Let single-threaded renderers set a maximum coverage budget and report when it was exhausted. Stop admitting fills, strokes and clip paths before their packed strip indexes can overflow. Reset clears the exhaustion flag and retains the configured limit. |
| `src/fine/highp/blend.rs` | Backport [Vello pull request 2000](https://github.com/linebender/vello/pull/2000). Guard the denominator when clipping a gray color so rounding does not turn the result into an invalid value. |

Verify that callers still detect incomplete coverage before using an image.
Retest clipping and high-precision blending against known output and exercise
PDF and Docs rendering with `cargo xtask cargo test --locked -p render -p page-render`.
