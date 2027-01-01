# Local Vello CPU changes

The desktop workspace uses the crates.io release of `vello_cpu 0.0.8`
with [local changes](../../../patches/vello_cpu.patch) applied by
`cargo xtask prepare`. This override is used with the
[Vello Common fork](../vello_common/PATCH.md).

| File | Reason for the override |
| --- | --- |
| `src/dispatch/mod.rs`, `src/dispatch/single_threaded.rs`, `src/render.rs` | Let single-threaded renderers set a maximum coverage budget and report when it was exhausted. Stop admitting fills, strokes and clip paths before their packed strip indexes can overflow. Reset clears the exhaustion flag and retains the configured limit. |
| `src/fine/highp/blend.rs` | Backport [Vello pull request 2000](https://github.com/linebender/vello/pull/2000). Guard the denominator when clipping a gray color so rounding does not turn the result into an invalid value. |

Verify that callers still detect incomplete coverage before using an image.
Retest clipping and high-precision blending against known output and exercise
PDF and Docs rendering with `cargo xtask cargo test --locked -p render -p page-render`.
