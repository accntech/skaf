//! This integration test executable can pin the font registry to Skaf’s bundled faces.
//! WMF Symbol fallback checks then produce the same glyph choices across machines.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod wmf_symbol;

#[test]
fn malformed_metafile_dimensions_stay_out_of_the_render_path() {
    use skaf_docs_layout::{crop_sides, crop_window, metafile_dashes, metafile_miter_limit};
    for bad in [f32::NEG_INFINITY, f32::NAN, f32::INFINITY, -0.5] {
        assert_eq!(crop_sides([bad; 4]), [0.; 4]);
        assert_eq!(crop_window([bad; 4]), [0., 0., 1., 1.]);
        assert_eq!(metafile_miter_limit(bad), 10.);
        assert!(metafile_dashes(&[1., bad], false, 1., 256.).is_none());
    }
}
