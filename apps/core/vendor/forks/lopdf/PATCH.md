# Local lopdf patch

The desktop workspace uses the [lopdf 0.48.0 crates.io release](https://crates.io/crates/lopdf/0.48.0),
upstream revision `554d6f2c0a68f39feae3b8fdc19d43bfbdbd07b1`, with
[local changes](../../../patches/lopdf.patch) applied by `cargo xtask prepare`.

- Object streams retain the shared parsing budget, bounded index, and validation of member byte ranges. Indirect lookups parse the requested member within its own budget instead of retaining parsed containers in a document-wide cache.
- Eager object loading and its nested stream-length lookups share a bounded diagnostic log.
- Cross-reference recovery retains generation checks, catalog preference and fallback to an xref-stream trailer.
- Upstream 0.48.0 includes bounds for PNG predictor row buffers and TIFF sample buffers. The corresponding 0.45.0 patches were retired.
- The parser's additional inline-image handling uses the same dictionary node limit as indirect-object parsing.

The upstream release omits its test assets. The two small compile-time unit test fixtures came from the same upstream revision. Other asset-dependent vendor tests require the original upstream fixture directory.
