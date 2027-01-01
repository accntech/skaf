# Local Vello Common changes

The desktop workspace uses the crates.io release of `vello_common 0.0.8`
with [local changes](../../../patches/vello_common.patch) applied by
`cargo xtask prepare`. This override is used with the
[Vello CPU fork](../vello_cpu/PATCH.md).

| File | Reason for the override |
| --- | --- |
| `src/clip.rs` | Begin clipping at the first row where both paths have strips. Rows above that point cannot produce an intersection and can add substantial work when many small paths share a large page clip. |
| `src/flatten.rs` | Retry strokes that produce a non-finite outline. The retry replaces curves that are nearly straight with lines and gives a cubic with an exactly zero final handle a short handle. Finite initial strokes use their existing outlines. |
| `src/flatten_simd.rs` | Clamp a subdivision boundary when floating-point rounding would otherwise put a SIMD write past the allocated output. |
| `src/strip_generator.rs` | Check whether another path fits the coverage budget before allocating strip coverage. A strip stores its coverage index in 31 bits. The Vello CPU fork uses this check. |

Retest clipping, wide and nearly straight strokes, extreme finite curves, and
the coverage limit before replacing the override. The changed modules include
focused regression tests. Validate PDF rendering with
`cargo xtask cargo test --locked -p render -p page-render`.
