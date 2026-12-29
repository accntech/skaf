use super::*;

/// #1203: an `/Indexed` palette over Lab looks its entries up as
/// `byte / 255`, which must map onto L* 0..100 and the a*/b* /Range. They
/// were read as raw L*a*b* (L* below 1), so such palettes drew near black.
#[test]
fn indexed_palettes_over_lab_keep_their_colours() {
    let lab = "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]";
    let render = |content: &str| -> [u8; 4] {
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << /L {lab} /I [/Indexed {lab} 1 <000000 80CCB2>] >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            content.len()
        )
        .into_bytes();
        let page = PageRenderer::new(Arc::new(bytes), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        assert!(page.error.is_none(), "{content}: {:?}", page.error);
        assert_eq!((page.width, page.height), (200, 200));
        let start = (100 * page.width as usize + 100) * 4;
        let mut pixel = [0; 4];
        pixel.copy_from_slice(page.rgba.get(start..start + 4).expect("centre pixel"));
        pixel
    };

    // Palette entry 1 is <80 CC B2>: L* = 128/255·100, a* = -100 + 204/255·200,
    // b* = -100 + 178/255·200, about Lab (50.2 60 39.6): a warm red.
    let indexed = render("/I cs 1 sc 0 0 200 200 re f");
    let direct =
        render(&format!("/L cs {} {} {} sc 0 0 200 200 re f", 128.0 / 255.0 * 100.0, -100.0 + 204.0 / 255.0 * 200.0, -100.0 + 178.0 / 255.0 * 200.0));
    for (channel, (got, want)) in indexed.iter().zip(direct).enumerate() {
        assert!(got.abs_diff(want) <= 1, "channel {channel}: indexed {indexed:?}, direct {direct:?}");
    }
    assert!(indexed[0] > 180, "the palette red must not render near black: {indexed:?}");
}

/// An image's `/Decode` pairs can have a reference at the start of a pair. Its read took that for
/// the whole pair, found no pair there, and ended the array, so the image didn't draw at all.
#[test]
fn a_decode_array_with_references_in_it_is_read() {
    let render = |width_of: &str, decode: &str, space: &str, data: &str| -> [u8; 4] {
        let content = "1 0 0 rg 0 0 200 200 re f q 200 0 0 200 0 0 cm /Im Do Q";
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im 5 0 R >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj << /Type /XObject /Subtype /Image /Width {width_of} /Height 1 /BitsPerComponent 8 /ColorSpace {space} /Decode {decode} /Filter /ASCIIHexDecode /Length {} >> stream\n{data}\nendstream endobj\n\
                 6 0 obj 1 endobj\n\
                 7 0 obj 0 endobj\n\
                 8 0 obj 8 0 R endobj\n\
                 9 0 obj 10 0 R endobj\n\
                 10 0 obj 9 0 R endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            content.len(),
            data.len()
        )
        .into_bytes();
        let page = PageRenderer::new(Arc::new(bytes), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        assert!(page.error.is_none(), "{decode}: {:?}", page.error);
        let start = (100 * page.width as usize + 100) * 4;
        let mut pixel = [0; 4];
        pixel.copy_from_slice(page.rgba.get(start..start + 4).expect("centre pixel"));
        pixel
    };
    let grey = render("1", "[1 0]", "/DeviceGray", "40>");
    assert_eq!(grey, [191, 191, 191, 255], "the direct form inverts the sample");
    for decode in ["[6 0 R 0]", "[1 7 0 R]", "[6 0 R 7 0 R]"] {
        assert_eq!(render("1", decode, "/DeviceGray", "40>"), grey, "{decode}");
    }
    let rgb = render("1", "[1 0 1 0 1 0]", "/DeviceRGB", "204060>");
    for decode in ["[6 0 R 0 1 0 1 0]", "[1 0 6 0 R 0 1 0]", "[1 0 1 0 6 0 R 0]", "[6 0 R 7 0 R 6 0 R 7 0 R 6 0 R 7 0 R]"] {
        assert_eq!(render("1", decode, "/DeviceRGB", "204060>"), rgb, "{decode}");
    }
    // A reference that only leads back to itself holds no number, and reads as one that names
    // nothing does.
    let missing = render("1", "[99 0 R 0]", "/DeviceGray", "40>");
    for decode in ["[8 0 R 0]", "[1 8 0 R]", "[9 0 R 0]", "[1 9 0 R]", "[8 0 R 9 0 R]"] {
        assert_eq!(render("1", decode, "/DeviceGray", "40>"), missing, "{decode}");
    }
}

/// The lookup table of an `/Indexed` space is a string or a stream, and any part of the space can
/// be indirect (ISO 32000-2 §8.6.6.3, §7.3.10). A table in an indirect string was lost: reading it
/// as a stream used up the reference, so the space couldn't be read and drew in grey.
#[test]
fn an_indexed_lookup_table_is_read_in_every_legal_form() {
    let render = |space: &str, content: &str, extra: &str| -> [u8; 4] {
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << /I {space} >> /XObject << /Im 9 0 R >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj <000000FF0000> endobj\n\
                 6 0 obj << /Filter /ASCIIHexDecode /Length 13 >> stream\n000000FF0000>\nendstream endobj\n\
                 7 0 obj /DeviceRGB endobj\n\
                 8 0 obj 1 endobj\n\
                 {extra}\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            content.len()
        )
        .into_bytes();
        let page = PageRenderer::new(Arc::new(bytes), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        assert!(page.error.is_none(), "{space}: {:?}", page.error);
        let start = (100 * page.width as usize + 100) * 4;
        let mut pixel = [0; 4];
        pixel.copy_from_slice(page.rgba.get(start..start + 4).expect("centre pixel"));
        pixel
    };
    let paint = "/I cs 1 sc 0 0 200 200 re f";
    // One byte of index 1, as an image in the same space: the image path reads it too.
    let image = "9 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace [/Indexed /DeviceRGB 1 5 0 R] /Filter /ASCIIHexDecode /Length 3 >> stream\n01>\nendstream endobj";
    for space in [
        "[/Indexed /DeviceRGB 1 <000000FF0000>]",
        "[/Indexed /DeviceRGB 1 5 0 R]",
        "[/Indexed /DeviceRGB 1 6 0 R]",
        "[/Indexed 7 0 R 8 0 R 5 0 R]",
        "[/I /DeviceRGB 1 5 0 R]",
    ] {
        assert_eq!(render(space, paint, ""), [255, 0, 0, 255], "{space}");
    }
    let indirect = "10 0 obj [/Indexed /DeviceRGB 1 5 0 R] endobj";
    assert_eq!(render("10 0 R", paint, indirect), [255, 0, 0, 255], "the whole space by reference");
    assert_eq!(render("/DeviceRGB", "q 200 0 0 200 0 0 cm /Im Do Q", image), [255, 0, 0, 255], "an image's table by reference");
    // What's neither table form leaves the space unreadable, as a missing table does.
    for space in ["[/Indexed /DeviceRGB 1 8 0 R]", "[/Indexed /DeviceRGB 1 99 0 R]", "[/Indexed /DeviceRGB 1]"] {
        let _ = render(space, paint, "");
    }
    // So does a table that only leads back to itself, and the read of it ends.
    let cycle = "11 0 obj 11 0 R endobj 12 0 obj 13 0 R endobj 13 0 obj 12 0 R endobj";
    for space in ["[/Indexed /DeviceRGB 1 11 0 R]", "[/Indexed /DeviceRGB 1 12 0 R]"] {
        let _ = render(space, paint, cycle);
    }
}

// Metadata-only: the test budget is 128 pixels and no image buffer is allocated.
#[test]
fn image_resampling_rejects_anisotropic_target_growth() {
    assert_eq!(hayro::image_resampling_size(16, 1, 1, 16, 0.5, 32.0, 128, true), None);
    assert_eq!(hayro::image_resampling_size(16, 1, 3, 48, 0.5, 32.0, 128, true), None);
    assert_eq!(hayro::image_resampling_size(16, 1, 4, 64, 0.5, 32.0, 128, true), None);
}

#[test]
fn image_resampling_bounds_intermediate_before_planning() {
    // Source and destination are each 128 pixels, but their crossed dimensions are 256.
    assert_eq!(hayro::image_resampling_size(16, 8, 4, 512, 0.5, 2.0, 128, true), None);
}

#[test]
fn image_resampling_rejects_invalid_sources_and_scales() {
    assert_eq!(hayro::image_resampling_size(4, 4, 3, 47, 0.5, 0.5, 128, true), None);
    assert_eq!(hayro::image_resampling_size(4, 4, 3, 49, 0.5, 0.5, 128, true), None);
    for scale in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0] {
        assert_eq!(hayro::image_resampling_size(4, 4, 3, 48, 0.5, scale, 128, true), None);
    }
}

#[test]
fn image_resampling_keeps_valid_sizes_and_exact_limits() {
    assert_eq!(hayro::image_resampling_size(16, 8, 1, 128, 0.5, 0.5, 128, true), Some((8, 4)));
    assert_eq!(hayro::image_resampling_size(16, 1, 3, 48, 0.5, 8.0, 128, true), Some((8, 8)));
    assert_eq!(hayro::image_resampling_size(16, 8, 4, 512, 1.0, 1.0, 128, true), Some((16, 8)));
    assert_eq!(hayro::image_resampling_size(0, 8, 1, 0, 1.0, 1.0, 128, true), None);
    assert_eq!(hayro::image_resampling_size(16, 9, 1, 144, 1.0, 1.0, 128, true), None);
    assert_eq!(hayro::image_resampling_size(65_536, 1, 1, 65_536, 1.0, 1.0, u64::MAX, true), None);
    for channels in [1, 3, 4] {
        assert_eq!(hayro::image_resampling_size(65_536, 1, channels, 65_536 * channels, 1.0 / 4096.0, 1.0, 65_536, true), Some((16, 1)));
    }
    assert_eq!(hayro::image_resampling_size(65_535, 1, 1, 65_535, 1.0, 1.0, 65_535, true), Some((65_535, 1)));
    assert_eq!(hayro::image_resampling_size((1 << 20) + 1, 1, 1, (1 << 20) + 1, 1.0 / 4096.0, 1.0, 1 << 28, true), None);
}

#[test]
fn image_resampling_padded_backend_dimensions_stay_checked() {
    // A Type 3 image's two-pixel frame may reach u16::MAX exactly, never wrap to zero.
    assert_eq!(hayro::image_resampling_size(65_531 + 4, 1 + 4, 4, 65_535 * 5 * 4, 1.0, 1.0, 65_535 * 5, true), Some((65_535, 5)));
    assert_eq!(hayro::image_resampling_size(65_531 + 4, 1 + 4, 4, 65_535 * 5 * 4, 1.0, 1.0, 65_535 * 5 - 1, true), None);
    assert_eq!(hayro::image_resampling_size(65_532 + 4, 1 + 4, 4, 65_536 * 5 * 4, 1.0, 1.0, 1 << 28, true), None);
}

/// Nearest-neighbour copies source pixels and needs no filter tables, so a source wider than the
/// Catmull-Rom side cap still shrinks. The pixel budget applies to it all the same.
#[test]
fn image_resampling_nearest_accepts_wide_sources_the_filter_refuses() {
    let wide: u32 = (1 << 20) + 1;
    assert_eq!(hayro::image_resampling_size(wide, 1, 1, wide as usize, 1.0 / 4096.0, 1.0, 1 << 28, true), None);
    assert_eq!(hayro::image_resampling_size(wide, 1, 1, wide as usize, 1.0 / 4096.0, 1.0, 1 << 28, false), Some((257, 1)));
    assert_eq!(hayro::image_resampling_size(wide, 1, 1, wide as usize, 1.0 / 4096.0, 1.0, 256, false), None);
}

// Safe on the original renderer too: 192 KiB RGB / 64 KiB gray sources shrink to 16 pixels.
#[test]
fn image_resampling_wide_sources_shrink_before_backend_side_limits() {
    for (space, encoded, expected) in
        [("DeviceRGB", "ff0000".repeat(65_536), [255, 0, 0, 255]), ("DeviceGray", "7f".repeat(65_536), [127, 127, 127, 255])]
    {
        let pdf = strip_image_pdf(65_536, "q 16 0 0 1 2 2 cm /Im0 Do Q\n", space, &encoded, None);
        let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
        assert!(page.error.is_none(), "{space}: {:?}", page.error);
        assert_eq!((page.width, page.height), (20, 4));
        let pixel = |x: usize| &page.rgba[(20 + x) * 4..][..4];
        assert_eq!(pixel(1), &[255, 255, 255, 255], "{space}: left placement");
        assert_eq!(pixel(3), &expected, "{space}: source image was not dropped");
        assert_eq!(pixel(17), &expected, "{space}: right placement");
        assert_eq!(pixel(19), &[255, 255, 255, 255], "{space}: right placement");
    }
}

#[test]
fn image_resampling_wide_transparent_sources_still_shrink() {
    let data = "ff0000".repeat(65_536);
    let alpha = "7f".repeat(65_536);
    let pdf = strip_image_pdf(65_536, "q 16 0 0 1 2 2 cm /Im0 Do Q\n", "DeviceRGB", &data, Some(&alpha));
    let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (20, 4));
    assert_eq!(&page.rgba[(20 + 3) * 4..][..4], &[255, 128, 128, 255]);
}

#[test]
fn image_resampling_mismatched_alpha_mask_keeps_pixels_and_placement() {
    let data = "ff0000".repeat(16);
    let alpha = "7f".repeat(8);
    let pdf = strip_image_pdf(16, "q 16 0 0 1 2 2 cm /Im0 Do Q\n", "DeviceRGB", &data, Some(&alpha));
    let pdf = String::from_utf8(pdf)
        .unwrap()
        .replace("6 0 obj << /Type /XObject /Subtype /Image /Width 16", "6 0 obj << /Type /XObject /Subtype /Image /Width 8");
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (20, 4));
    let pixel = |x: usize| &page.rgba[(20 + x) * 4..][..4];
    assert_eq!(pixel(1), &[255, 255, 255, 255]);
    assert_eq!(pixel(3), &[255, 128, 128, 255]);
    assert_eq!(pixel(17), &[255, 128, 128, 255]);
    assert_eq!(pixel(19), &[255, 255, 255, 255]);
}

/// #3306: a JP2 image whose colour specification names an enumerated colour space the
/// decoder refuses (CIEJab in a veraPDF fixture, or YPbPr, or bilevel for one component) is
/// drawn as if it had none, by its component count, as MuPDF and Poppler draw it: the
/// midpoint image shows mid-grey instead of nothing. A space the decoder knows (sRGB) is
/// drawn as before.
#[test]
fn a_jp2_image_in_a_refused_enumerated_colour_space_is_drawn() {
    for (components, enumerated) in [(3, 19), (3, 22), (1, 15), (3, 16)] {
        let mut r = PageRenderer::new(Arc::new(jp2_midpoint_pdf(components, enumerated)), RenderConfig::default());
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{enumerated}: {:?}", page.error);
        let px = &page.rgba[((40 - 15) * 40 + 15) * 4..][..3];
        assert!(px.iter().all(|&v| (120..=136).contains(&v)), "enum {enumerated}, {components} component(s): {px:?}");
    }
}

#[test]
fn jpx_stream_bit_depth_boundaries_do_not_panic() {
    use hayro::hayro_syntax::bit_reader::BitReader;
    use hayro::hayro_syntax::object::stream::ImageDecodeParams;

    for (bpc, expected) in [(1, 1), (8, 128), (16, 32_896), (31, 1_077_952_576), (32, 2_155_905_152)] {
        let pdf = Pdf::new(Arc::new(jpx_midpoint_pdf(bpc, 1))).unwrap();
        let stream = pdf.objects().into_iter().filter_map(|object| object.into_stream()).find(|stream| !stream.filters().is_empty()).unwrap();
        let decoded = stream.decoded_image(&ImageDecodeParams { bpc: Some(bpc), ..Default::default() }).unwrap();
        let image = decoded.image_data.unwrap();
        assert_eq!((image.width, image.height, image.bits_per_component), (1, 1, bpc));
        assert_eq!(decoded.data.len(), usize::from(bpc).div_ceil(8));
        assert_eq!(BitReader::new(&decoded.data).read(bpc), Some(expected), "{bpc}-bit midpoint");
    }
}

#[test]
fn jpx_streams_reject_out_of_range_bit_depths() {
    use hayro::hayro_syntax::object::stream::ImageDecodeParams;

    for bpc in [0, 33, 255] {
        let pdf = Pdf::new(Arc::new(jpx_midpoint_pdf(bpc, 1))).unwrap();
        let stream = pdf.objects().into_iter().filter_map(|object| object.into_stream()).find(|stream| !stream.filters().is_empty()).unwrap();
        assert!(stream.decoded_image(&ImageDecodeParams { bpc: Some(bpc), ..Default::default() }).is_err());
    }
}

#[test]
fn jpx_gray_rgb_and_alpha_keep_eight_bit_samples() {
    use hayro::hayro_syntax::object::stream::ImageDecodeParams;

    for components in [1, 3, 4] {
        let pdf = Pdf::new(Arc::new(jpx_midpoint_pdf(8, components))).unwrap();
        let stream = pdf.objects().into_iter().filter_map(|object| object.into_stream()).find(|stream| !stream.filters().is_empty()).unwrap();
        let decoded = stream.decoded_image(&ImageDecodeParams::default()).unwrap();
        let expected_colors = usize::from(components.min(3));
        assert_eq!(decoded.data.as_ref(), vec![128; expected_colors]);
        let alpha = decoded.image_data.unwrap().alpha;
        assert_eq!(alpha, (components == 4).then(|| vec![128]));
    }
}

#[test]
fn jpx_32_bit_image_does_not_prevent_other_page_content_from_rendering() {
    for bpc in [8, 32] {
        let mut renderer = PageRenderer::new(Arc::new(jpx_midpoint_pdf(bpc, 1)), RenderConfig::default());
        let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{bpc} bits: {:?}", page.error);
        assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "other page content draws");
        if bpc == 8 {
            assert_eq!(&page.rgba[((25 * 40 + 15) * 4)..][..4], &[128, 128, 128, 255], "the valid image paints gray");
        }
    }
}

/// #3884: a JPX image filling a `/Rotate 90` page (Acrobat Paper Capture scans) crashed the page
/// with "attempt to divide by zero". The decode-size hint mapped the image's corners as points,
/// so it took in the translation, and on a rotated page one corner lands on the device origin:
/// a hint side of 0, which `hayro-jpeg2000` divides the image size by. The hint now comes from
/// the transform's linear part and is never below one pixel. Negative, past-360 and
/// non-multiple-of-90 `/Rotate` values (invalid, ISO 32000-2 §7.7.3.3) must not panic either.
#[test]
fn jpx_image_on_a_rotated_page_draws_instead_of_crashing() {
    let codestream = jpx_midpoint_codestream(1);
    for rotate in [0, 90, 180, 270, -90, 450, 45] {
        let content = "q 40 0 0 40 0 0 cm /Im1 Do Q";
        let mut bytes = format!(
            "%PDF-1.7\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Rotate {rotate} /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n\
4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode /Length {} >> stream\n",
            content.len(),
            codestream.len()
        )
        .into_bytes();
        bytes.extend_from_slice(&codestream);
        bytes.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF");
        let mut renderer = PageRenderer::new(Arc::new(bytes), RenderConfig::default());
        for scale in [0.5, 1.0, 1.5] {
            let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale, tag: 0, ..Default::default() });
            assert!(page.error.is_none(), "/Rotate {rotate} at {scale}x: {:?}", page.error);
            let centre = (page.height / 2 * page.width + page.width / 2) as usize * 4;
            assert_eq!(page.rgba.get(centre..centre + 4), Some(&[128, 128, 128, 255][..]), "/Rotate {rotate} at {scale}x paints the image");
        }
    }
}

/// From the nightly `cargo xtask fuzz` (CI caps each child at 4 GiB): a stencil mask claiming
/// /W 4294967295 and a CCITT image claiming /Columns 4294967295 each allocated 4 GiB while
/// decoding (locally: 9.6 GB and 4.3 GB). Vendored hayro patches `image_size_ok` and
/// `ccitt_size_ok` refuse such sizes before decoding; the rest of the page still draws.
#[test]
fn absurd_mask_and_fax_sizes_are_refused_before_decoding() {
    assert!(hayro::hayro_interpret::image_size_ok(8000, 8000));
    assert!(!hayro::hayro_interpret::image_size_ok(4_294_967_295, 2));
    assert!(!hayro::hayro_interpret::image_size_ok(0, 10));
    assert!(hayro::hayro_syntax::ccitt_size_ok(1728, 2200), "a fax page");
    assert!(!hayro::hayro_syntax::ccitt_size_ok(4_294_967_295, 26));
    assert!(!hayro::hayro_syntax::ccitt_size_ok(1 << 19, 1 << 12));
    let page = |content: &str, xobject: &str| {
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj {xobject} endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
            let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
        });
        let page = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("an absurd image must not stall the renderer");
        assert!(page.error.is_none(), "{:?}", page.error);
        assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the rest of the page draws");
    };
    let red = "1 0 0 rg 0 0 4 4 re f";
    page(&format!("q 20 0 0 20 5 5 cm BI /W 4294967295 /H 2 /IM true /BPC 1 ID \u{0}\u{ff}\u{ff}\u{0} EI Q {red}"), "<< >>");
    let fax = "<< /Type /XObject /Subtype /Image /Width 81 /Height 26 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /CCITTFaxDecode /DecodeParms << /Columns 4294967295 /Rows 26 /K -1 >> /Length 4 >> stream\n\u{0}\u{0}\u{0}\u{0}\nendstream";
    page(&format!("q 20 0 0 20 5 5 cm /Im1 Do Q {red}"), fax);
}

/// Scanners and fax services write Group 4 pages with `/Rows 0`, which ISO 32000-2 Table 11
/// defines as "height not predetermined" (the default), not as zero rows. Such a page used to
/// render blank. The image is an 8 × 4 all-black Group 4 stream, hand-encoded from ITU-T T.6:
/// one horizontal-mode row (white 0, black 8), three V0 rows, then EOFB.
#[test]
fn group4_fax_with_rows_zero_decodes_to_the_image_height() {
    const ALL_BLACK_8X4: [u8; 6] = [0x26, 0xa2, 0xfe, 0x00, 0x20, 0x02];
    for rows in ["", "/Rows 4", "/Rows 0"] {
        let content = "q 20 0 0 20 5 5 cm /Im1 Do Q";
        let mut pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 8 {rows} >> /Length {} >> stream\n",
            content.len(),
            ALL_BLACK_8X4.len()
        )
        .into_bytes();
        pdf.extend_from_slice(&ALL_BLACK_8X4);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF");
        let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{rows:?}: {:?}", page.error);
        assert_eq!(&page.rgba[((24 * 40 + 15) * 4)..][..4], &[0, 0, 0, 255], "{rows:?}: the fax image paints black");
        assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 255, 255, 255], "{rows:?}: outside the image stays white");
    }
}

/// #3308: a fax image whose `/Rows` says fewer rows than its `/Height` (a plotter driver wrote
/// `/Rows` equal to `/Columns`) is decoded to its height: only the first `/Rows` rows were
/// decoded and the rest drawn black, as MuPDF and Acrobat don't. `/BlackIs1` turns the fixture
/// white, so rows left undecoded show as black. Also through an `/Indexed` colour space, the
/// filter's other output path.
#[test]
fn group4_fax_with_rows_below_its_height_decodes_to_the_image_height() {
    const ALL_BLACK_8X4: [u8; 6] = [0x26, 0xa2, 0xfe, 0x00, 0x20, 0x02];
    for (space, rows) in [("/DeviceGray", "/Rows 2"), ("[/Indexed /DeviceRGB 1 <000000FFFFFF>]", "/Rows 2"), ("/DeviceGray", "/Rows 4")] {
        let content = "q 20 0 0 20 5 5 cm /Im1 Do Q";
        let mut pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 4 /ColorSpace {space} /BitsPerComponent 1 /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 8 {rows} /BlackIs1 true >> /Length {} >> stream
",
            content.len(),
            ALL_BLACK_8X4.len()
        )
        .into_bytes();
        pdf.extend_from_slice(&ALL_BLACK_8X4);
        pdf.extend_from_slice(
            b"
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        );
        let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{space} {rows}: {:?}", page.error);
        for y in [17, 22, 27, 32] {
            assert_eq!(&page.rgba[((y * 40 + 15) * 4)..][..4], &[255, 255, 255, 255], "{space} {rows}: image row at y {y} is decoded");
        }
    }
}

/// PDFBOX-771: a fax image whose `/Rows` says more rows than its `/Height` (1,084,975,104 on a
/// 2,592-column scan) is decoded to its height, as the image is (ISO 32000-2 Table 87): the
/// decoder was asked for `/Rows` rows, which the size check refused, so every page drew blank.
/// Also through an `/Indexed` colour space, the filter's other output path. Samples past the
/// decoded data read as black there, so a second image striped black, white, black, white shows
/// that every row up to the last is decoded.
#[test]
fn group4_fax_with_rows_past_its_height_decodes_to_the_image_height() {
    const ALL_BLACK_8X4: [u8; 6] = [0x26, 0xa2, 0xfe, 0x00, 0x20, 0x02];
    // Each row in horizontal mode: black rows as white 0 + black 8, white rows as white 8 +
    // black 0 (ITU-T T.6 §2.2.3.3, codes from Table 2/T.6), then EOFB.
    const STRIPED_8X4: [u8; 12] = [0x26, 0xa2, 0x99, 0x86, 0xe4, 0xd4, 0x53, 0x30, 0xdc, 0x00, 0x40, 0x04];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    let images: [(&[u8], [[u8; 4]; 4]); 2] = [(&ALL_BLACK_8X4, [BLACK; 4]), (&STRIPED_8X4, [BLACK, WHITE, BLACK, WHITE])];
    for ((data, expected), space) in images.iter().flat_map(|i| ["/DeviceGray", "[/Indexed /DeviceRGB 1 <000000FFFFFF>]"].map(|s| (i, s))) {
        for rows in ["/Rows 5", "/Rows 1000000000", "/Rows 4294967295"] {
            let content = "q 20 0 0 20 5 5 cm /Im1 Do Q";
            let mut pdf = format!(
                "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 4 /ColorSpace {space} /BitsPerComponent 1 /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 8 {rows} >> /Length {} >> stream
",
                content.len(),
                data.len()
            )
            .into_bytes();
            pdf.extend_from_slice(data);
            pdf.extend_from_slice(
                b"
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            );
            let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
            let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
            assert!(page.error.is_none(), "{space} {rows}: {:?}", page.error);
            for (y, colour) in [17, 22, 27, 32].into_iter().zip(expected) {
                assert_eq!(&page.rgba[((y * 40 + 15) * 4)..][..4], colour, "{space} {rows}: image row at y {y}");
            }
            assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 255, 255, 255], "{space} {rows}: outside the image stays white");
        }
    }
}

#[test]
fn tiff_predictor_packed_rgb_rows_keep_their_byte_boundaries() {
    use hayro_syntax::object::{FromBytes, Object};
    use std::io::Write;

    // Red then green, with only the real sample bits compared: row padding may change.
    // The three-column case also checks horizontal differencing: red/green/blue and
    // green/red/blue, whose one-bit component differences wrap modulo two.
    struct RowCase {
        bpc: u8,
        columns: u32,
        encoded: &'static [u8],
        expected: &'static [u8],
        masks: &'static [u8],
    }
    let cases = [
        RowCase { bpc: 1, columns: 1, encoded: &[0x80, 0x40], expected: &[0x80, 0x40], masks: &[0xe0] },
        RowCase { bpc: 2, columns: 1, encoded: &[0xc0, 0x30], expected: &[0xc0, 0x30], masks: &[0xfc] },
        RowCase { bpc: 4, columns: 1, encoded: &[0xf0, 0, 0x0f, 0], expected: &[0xf0, 0, 0x0f, 0], masks: &[0xff, 0xf0] },
        RowCase { bpc: 1, columns: 3, encoded: &[0x99, 0x80, 0x5a, 0x80], expected: &[0x88, 0x80, 0x50, 0x80], masks: &[0xff, 0x80] },
        RowCase { bpc: 8, columns: 1, encoded: &[255, 0, 0, 0, 255, 0], expected: &[255, 0, 0, 0, 255, 0], masks: &[0xff, 0xff, 0xff] },
    ];
    for RowCase { bpc, columns, encoded, expected, masks } in cases {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(encoded).unwrap();
        let compressed = encoder.finish().unwrap();
        let mut bytes = format!(
            "<< /Filter /FlateDecode /DecodeParms << /Predictor 2 /Colors 3 /BitsPerComponent {bpc} /Columns {columns} >> /Length {} >> stream\n",
            compressed.len()
        )
        .into_bytes();
        bytes.extend_from_slice(&compressed);
        bytes.extend_from_slice(b"\nendstream");
        let Object::Stream(stream) = Object::from_bytes(&bytes).unwrap() else { panic!("stream expected") };
        let decoded = stream.decoded().unwrap();
        assert_eq!(decoded.len(), expected.len());
        for ((actual, expected), mask) in decoded.iter().zip(expected).zip(masks.iter().cycle()) {
            assert_eq!(actual & mask, *expected, "{bpc}-bit RGB, {columns} columns");
        }
    }
}

#[test]
fn tiff_predictor_packed_rgb_image_renders_every_row() {
    use std::io::Write;

    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&[0x80, 0x40]).unwrap();
    let compressed = encoder.finish().unwrap();
    let content = "q 40 0 0 40 0 0 cm /Im1 Do Q";
    let mut pdf = format!(
        "%PDF-1.7\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n\
4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 1 /Filter /FlateDecode /DecodeParms << /Predictor 2 /Colors 3 /BitsPerComponent 1 /Columns 1 >> /Length {} >> stream\n",
        content.len(),
        compressed.len()
    )
    .into_bytes();
    pdf.extend_from_slice(&compressed);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (40, 40));
    let pixel = |y: usize| &page.rgba[((y * 40 + 20) * 4)..][..4];
    assert_eq!(pixel(10), &[255, 0, 0, 255]);
    assert_eq!(pixel(30), &[0, 255, 0, 255]);
}

/// From the nightly `cargo xtask fuzz`: a FlateDecode predictor with `/Columns
/// 9223372036854775807` wrapped to a 2^61-byte row allocation (an abort on any machine), and
/// a line width of 9223372036854775807 made stroke expansion allocate 10 GB. Vendored hayro
/// patches: saturating predictor rows refused when longer than the data, and stroke widths
/// clamped to a few canvases. The page still renders, with the huge stroke covering it.
#[test]
fn absurd_predictor_columns_and_line_widths_render() {
    let render = |streams: &[&str]| {
        let mut objs = String::new();
        let mut refs = Vec::new();
        for (i, s) in streams.iter().enumerate() {
            let n = 4 + i;
            refs.push(format!("{n} 0 R"));
            objs.push_str(&format!("{n} 0 obj {s} endobj\n"));
        }
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents [{}] >> endobj
{objs}trailer << /Root 1 0 R >>
%%EOF",
            refs.join(" ")
        );
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
            let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
        });
        let page = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("must not stall the renderer");
        assert!(page.error.is_none(), "{:?}", page.error);
        page
    };
    let plain = |content: &str| format!("<< /Length {} >> stream\n{content}\nendstream", content.len());
    // Stored (uncompressed) zlib data, so the stream needs no encoder: header, one final
    // stored block of two bytes, checksum.
    let predicted = "<< /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 9223372036854775807 >> /Length 13 >> stream\nx\u{1}\u{1}\u{2}\u{0}\u{fd}\u{ff}\u{0}\u{0}\u{0}\u{1}\u{0}\u{1}\nendstream";
    let page = render(&[predicted, &plain("1 0 0 rg 0 0 4 4 re f")]);
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the other content stream draws");
    let page = render(&[&plain("1 0 0 RG 9223372036854775807 w 10 20 m 30 20 l S")]);
    // Butt caps: the stroke covers the band over the segment (x 10 to 30) top to bottom.
    for (x, y) in [(20, 0), (20, 39), (12, 0), (28, 39)] {
        assert_eq!(&page.rgba[((y * 40 + x) * 4)..][..4], &[255, 0, 0, 255], "({x}, {y}) under the huge stroke");
    }
    assert_eq!(&page.rgba[((20 * 40 + 2) * 4)..][..4], &[255, 255, 255, 255], "beyond the butt cap");
}

/// From the nightly `cargo xtask fuzz`: many small inline images, each with "EI" (followed
/// by a space) inside its data, and no text anywhere. To decide whether such an "EI" ends the
/// data, the parser re-read the rest of the stream as content, and that re-read did the same
/// for every inline image it met, nesting through the whole stream: 50 images (3 KB) ran for
/// over ten minutes. Vendored hayro-syntax patch: the re-read doesn't nest, and the search is
/// bounded.
#[test]
fn inline_images_with_ei_in_their_data_parse_in_linear_time() {
    let image = b"q 1 0 0 1 0 0 cm\nBI\n/IM true\n/W 8\n/H 2\n/BPC 1\nID \x01 EI \x02\nEI Q\n";
    let content: Vec<u8> = image.iter().copied().cycle().take(image.len() * 200).collect();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut iter = hayro::hayro_syntax::content::TypedIter::new(&content);
        let mut ops = 0usize;
        while iter.next().is_some() {
            ops += 1;
        }
        let _ = tx.send(ops);
    });
    let ops = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("inline images must not stall the parser");
    assert!(ops >= 200 * 4, "every image and its q/cm/Q are read: {ops}");
}

/// From the nightly `cargo xtask fuzz`: a JBIG2 image whose stream declares a page and a
/// generic region of 65535 × 65535 pixels (each side within JBIG2's limit) behind a small
/// /Width and /Height: decoding its 4.3 billion pixels one by one took minutes. Vendored
/// hayro-jbig2 patch: at most 2^28 pixels per bitmap, and as many per symbol dictionary.
#[test]
fn jbig2_regions_of_billions_of_pixels_are_refused() {
    // Embedded JBIG2 segments (ISO 14492 §7.2): page information, then an immediate generic
    // region, both 65535 × 65535, followed by arithmetic-coded data.
    let mut jbig2 = Vec::new();
    let mut segment = |number: u32, kind: u8, data: &[u8]| {
        jbig2.extend_from_slice(&number.to_be_bytes());
        jbig2.extend_from_slice(&[kind, 0, 1]);
        jbig2.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        jbig2.extend_from_slice(data);
    };
    let side = 65535u32.to_be_bytes();
    let mut page = Vec::new();
    page.extend_from_slice(&side);
    page.extend_from_slice(&side);
    page.extend_from_slice(&[0; 8]); // resolution
    page.extend_from_slice(&[0, 0, 0]); // flags, striping
    segment(0, 48, &page);
    let mut region = Vec::new();
    region.extend_from_slice(&side);
    region.extend_from_slice(&side);
    region.extend_from_slice(&[0; 9]); // x, y, combination operator
    region.push(0); // arithmetic coding, template 0
    region.extend_from_slice(&[3, 0xff, 0xfd, 0xff, 2, 0xfe, 0xfe, 0xfe]); // AT pixels
    region.extend_from_slice(&[0x5a; 64]);
    segment(1, 38, &region);
    let content = b"q 20 0 0 20 5 5 cm /Im1 Do Q 1 0 0 rg 0 0 4 4 re f";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
    pdf.extend_from_slice(content);
    pdf.extend_from_slice(b"\nendstream endobj\n");
    pdf.extend_from_slice(
        format!("5 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 8 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode /Length {} >> stream\n", jbig2.len())
            .as_bytes(),
    );
    pdf.extend_from_slice(&jbig2);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("a huge JBIG2 region must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the rest of the page draws");
}

/// A `JBIG2Decode` image whose data starts with a JBIG2 file header (ISO 14492 D.4) draws, in
/// either organization the header declares (hayro-jbig2 patch 17): sequential (flags bit 0 is 1,
/// D.1) and random access (bit 0 is 0, D.2: the segment headers, ending with an end of file
/// segment, then their data). A header with reserved flag bits set leaves the image out.
#[test]
fn a_jbig2_image_with_a_file_header_draws() {
    const ID: [u8; 8] = [0x97, 0x4A, 0x42, 0x32, 0x0D, 0x0A, 0x1A, 0x0A];
    let page = black_jbig2_page();
    let header = |flags: u8| [&ID[..], &[flags], &1u32.to_be_bytes()].concat();
    let (page_header, page_data) = page.split_at(11);
    let end_of_file = [0, 0, 0, 1, 51, 0, 1, 0, 0, 0, 0];
    assert!(jbig2_image_draws(&page), "without a header");
    assert!(jbig2_image_draws(&[&header(0x01)[..], &page].concat()), "sequential");
    assert!(jbig2_image_draws(&[&header(0x00)[..], page_header, &end_of_file, page_data].concat()), "random access");
    assert!(!jbig2_image_draws(&[&header(0x11)[..], &page].concat()), "reserved flag bits");
}

/// The JBIG2 images of a page share one allowance, down to the step, and the next page starts with
/// its own. The images differ by an extension segment: one image decoded again isn't decoded twice.
#[test]
fn the_jbig2_images_of_a_page_share_one_allowance() {
    let image = |number: u8, id: u8| {
        let mut stream = black_jbig2_page();
        jbig2_segment(&mut stream, 1, 62, &[], &[0, 0, 0, 0, id]);
        let mut object = format!(
            "{number} 0 obj << /Type /XObject /Subtype /Image /Width 16 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode /Length {} >> stream\n",
            stream.len()
        )
        .into_bytes();
        object.extend_from_slice(&stream);
        object.extend_from_slice(b"\nendstream endobj\n");
        object
    };
    let page = |number: u8, content: u8, xobjects: &str| {
        format!("{number} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents {content} 0 R /Resources << /XObject << {xobjects} >> >> >> endobj\n").into_bytes()
    };
    let content = |number: u8, text: &str| format!("{number} 0 obj << /Length {} >> stream\n{text}\nendstream endobj\n", text.len()).into_bytes();
    let mut pdf =
        b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj\n".to_vec();
    pdf.extend(page(3, 5, "/A 7 0 R /B 8 0 R"));
    pdf.extend(page(4, 6, "/C 9 0 R"));
    pdf.extend(content(5, "q 20 0 0 40 0 0 cm /A Do Q q 20 0 0 40 20 0 cm /B Do Q"));
    pdf.extend(content(6, "q 20 0 0 40 0 0 cm /C Do Q"));
    pdf.extend(image(7, 1));
    pdf.extend(image(8, 2));
    pdf.extend(image(9, 3));
    pdf.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
    let pdf = Arc::new(pdf);
    let black = |page: &RenderedPage, x: usize| match &page.rgba[((20 * 40 + x) * 4)..][..4] {
        [0, 0, 0, 255] => true,
        [255, 255, 255, 255] => false,
        other => panic!("neither an image nor the page: {other:?}"),
    };
    let pages = |work: u64| {
        let mut renderer = PageRenderer::new(pdf.clone(), RenderConfig { jbig2_work: Some(work), ..RenderConfig::default() });
        [0, 1].map(|page| renderer.render(RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }))
    };
    let drawn = |work: u64| {
        let [first, _] = pages(work);
        assert!(first.error.is_none(), "{:?}", first.error);
        (black(&first, 10), black(&first, 30))
    };
    let one = (1..1_000).find(|work| drawn(*work).0).expect("a small image is cheap");
    assert_eq!(drawn(one - 1), (false, false), "a step short of the first");
    assert_eq!(drawn(one), (true, false), "enough for one");
    assert_eq!(drawn(2 * one - 1), (true, false), "a step short of both");
    assert_eq!(drawn(2 * one), (true, true), "enough for both");
    let [first, second] = pages(one);
    assert!(first.warnings.contains(&RenderWarning::ContentTruncated), "the page says it left something out: {:?}", first.warnings);
    assert!(pages(2 * one)[0].warnings.is_empty(), "and only then");
    assert!(black(&second, 10), "the next page has its own allowance, though this one spent all of it");
    let usual = PageRenderer::new(pdf.clone(), RenderConfig::default()).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        tile: None,
        scale: 1.0,
        tag: 0,
        ..Default::default()
    });
    assert!(black(&usual, 10) && black(&usual, 30), "the usual allowance is far above a page like this");
}

/// Without its mask a picture would show what the mask hides, so a JBIG2 mask past the page's
/// allowance takes the picture with it, and the page says so. A mask that can't be read for any
/// other reason leaves the picture, as it did.
#[test]
fn a_picture_whose_jbig2_mask_is_past_the_pages_allowance_is_not_drawn() {
    let draw = |entry: &str, filter: &str, mask: &[u8], work: u64| {
        let content = b"q 20 0 0 20 5 5 cm /Im1 Do Q";
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(b"\nendstream endobj\n");
        pdf.extend_from_slice(
            format!("5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray {entry} 6 0 R /Length 1 >> stream\n\0\nendstream endobj\n").as_bytes(),
        );
        let kind = if entry == "/Mask" { "/ImageMask true" } else { "/ColorSpace /DeviceGray" };
        pdf.extend_from_slice(
            format!(
                "6 0 obj << /Type /XObject /Subtype /Image /Width 16 /Height 2 /BitsPerComponent 1 {kind} /Filter {filter} /Length {} >> stream\n",
                mask.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(mask);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let config = RenderConfig { jbig2_work: Some(work), ..RenderConfig::default() };
        let page = PageRenderer::new(Arc::new(pdf), config).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            ..Default::default()
        });
        assert!(page.error.is_none(), "{:?}", page.error);
        let shown = match &page.rgba[((25 * 40 + 15) * 4)..][..4] {
            [0, 0, 0, 255] => true,
            [255, 255, 255, 255] => false,
            other => panic!("neither the picture nor the page: {other:?}"),
        };
        (shown, page.warnings.contains(&RenderWarning::ContentTruncated))
    };
    let mask = black_jbig2_page();
    let jbig2 = "/JBIG2Decode";
    assert_eq!(draw("/SMask", jbig2, &mask, u64::MAX), (false, false), "the mask hides all of it");
    assert_eq!(draw("/SMask", jbig2, &mask, 0), (false, true), "past the allowance a soft mask hides it too");
    assert_eq!(draw("/Mask", jbig2, &mask, 0), (false, true), "and so does a stencil mask");
    assert_eq!(draw("/SMask", jbig2, b"no JBIG2 here", 1 << 20), (true, false), "any other bad mask is no mask");
    let other = draw("/SMask", "/DCTDecode", b"no JPEG here", 0);
    assert_eq!(other, (true, false), "and a page with nothing left says nothing of a mask that isn't JBIG2");
}

/// A JBIG2 mask one of the decoder's limits refuses takes its picture with it, as one left out for
/// the page's allowance does: the file isn't to blame, and a scan's colour layer drawn without its
/// mask covers the page in noise (#6722). A mask the file damaged leaves its picture whole, as
/// upstream draws it. A size the file damaged can read as past a limit, and is taken for one.
#[test]
fn a_picture_whose_jbig2_mask_a_decoder_limit_refuses_is_not_drawn() {
    let draws = |entry: &str, (width, height): (u32, u32), mask: &[u8]| {
        let content = b"q 20 0 0 20 5 5 cm /Im1 Do Q";
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(b"\nendstream endobj\n");
        pdf.extend_from_slice(
            format!("5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray {entry} 6 0 R /Length 1 >> stream\n\0\nendstream endobj\n").as_bytes(),
        );
        let kind = if entry == "/Mask" { "/ImageMask true" } else { "/ColorSpace /DeviceGray" };
        pdf.extend_from_slice(
            format!(
                "6 0 obj << /Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 1 {kind} /Filter /JBIG2Decode /Length {} >> stream\n",
                mask.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(mask);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let page = PageRenderer::new(Arc::new(pdf), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            ..Default::default()
        });
        assert!(page.error.is_none(), "{:?}", page.error);
        let shown = match &page.rgba[((25 * 40 + 15) * 4)..][..4] {
            [0, 0, 0, 255] => true,
            [255, 255, 255, 255] => false,
            other => panic!("neither the picture nor the page: {other:?}"),
        };
        (shown, page.warnings.contains(&RenderWarning::ContentTruncated))
    };
    let out = (false, true);
    // A page a column wider than the decoder's bound on a side, as the mask's dictionary says too.
    let wide = black_jbig2_page_of(65536, 2);
    assert_eq!(draws("/SMask", (65536, 2), &wide), out, "a soft mask past the decoder's bound on a side");
    assert_eq!(draws("/Mask", (65536, 2), &wide), out, "a stencil mask past it");
    // A page of 65,535 rows and columns, past the pixels the renderer decodes, as the dictionary
    // says too.
    let large = black_jbig2_page_of(65535, 65535);
    assert_eq!(draws("/SMask", (65535, 65535), &large), out, "a soft mask past the renderer's bound on pixels");
    assert_eq!(draws("/Mask", (65535, 65535), &large), out, "a stencil mask past it");
    // A dictionary of more symbol pixels than a page holds.
    let mut dictionary = black_jbig2_page();
    jbig2_segment(&mut dictionary, 1, 0, &[], &wide_jbig2_dictionary(65535, &[2048, 2049]));
    assert_eq!(draws("/SMask", (16, 2), &dictionary), out, "a soft mask whose dictionary is past its bound");
    // Cut short in its dictionary: the file's damage, not a limit.
    let mut damaged = black_jbig2_page();
    jbig2_segment(&mut damaged, 1, 0, &[], &wide_jbig2_dictionary(100, &[100])[..12]);
    assert_eq!(draws("/SMask", (16, 2), &damaged), (true, false), "a damaged mask is no mask");
    // Control: the stream's page is far larger than the dictionary says. That is damage, which
    // reads as past the decoder's bound on pixels, and is taken for it: it can't be told from a
    // hostile size, and leaving the picture out is the safe side.
    let disagreeing = black_jbig2_page_of(65535, 65535);
    assert_eq!(draws("/SMask", (16, 2), &disagreeing), out, "a size damaged past a limit is taken for one");

    // A stencil mask a limit refused is drawn on its own: it takes nothing else out, and is a
    // failed image, not content left out (`a_jbig2_image_drawn_on_its_own_that_a_limit_refuses_is_a_failed_image`).
    // Nor does it leave anything behind for the next picture: one whose mask is never decoded (it
    // has no /Width) is drawn whole, as upstream draws it.
    let content = b"q 4 0 0 4 30 30 cm /St Do Q q 20 0 0 20 5 5 cm /Im1 Do Q";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R /St 7 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
    pdf.extend_from_slice(content);
    pdf.extend_from_slice(b"\nendstream endobj\n5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 6 0 R /Length 1 >> stream\n\0\nendstream endobj\n");
    let mask = black_jbig2_page();
    pdf.extend_from_slice(format!("6 0 obj << /Type /XObject /Subtype /Image /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode /Length {} >> stream\n", mask.len()).as_bytes());
    pdf.extend_from_slice(&mask);
    pdf.extend_from_slice(format!("\nendstream endobj\n7 0 obj << /Type /XObject /Subtype /Image /Width 65536 /Height 2 /ImageMask true /Filter /JBIG2Decode /Length {} >> stream\n", wide.len()).as_bytes());
    pdf.extend_from_slice(&wide);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let page = PageRenderer::new(Arc::new(pdf), RenderConfig::default()).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        tile: None,
        scale: 1.0,
        tag: 0,
        ..Default::default()
    });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(&page.rgba[((25 * 40 + 15) * 4)..][..4], [0, 0, 0, 255], "the picture after the stencil is drawn whole");
    assert!(page.warnings.is_empty(), "the stencil left nothing out: {:?}", page.warnings);
}

/// A JBIG2 image drawn on its own that a limit refuses, a stencil mask included, takes nothing else
/// out, so it is a failed image, as it was before #6722: only a picture's mask refused by a limit
/// is reported as content left out, with the picture it takes along (patch 73). Refused by the
/// decoder's bound on a side or by the renderer's bound on pixels, each image's `/Width` and
/// `/Height` those of its JBIG2 page.
#[test]
fn a_jbig2_image_drawn_on_its_own_that_a_limit_refuses_is_a_failed_image() {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, Paint, PathDrawMode, SoftMask,
        TransformExt, interpret_page,
    };
    use kurbo::{Affine, BezPath, Rect};

    /// Asks each image for its pixels, which decodes it, and draws nothing.
    struct Pixels;
    impl<'a> Device<'a> for Pixels {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'a>, _: &PathDrawMode) {}
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn draw_glyph(&mut self, _: &Glyph<'a>, _: Affine, _: Affine, _: &Paint<'a>, _: &GlyphDrawMode) {}
        fn draw_image(&mut self, image: Image<'a, '_>, _: Affine) {
            match image {
                Image::Raster(r) => r.with_rgba(|_, _| {}, Some((20, 20))),
                Image::Stencil(s) => s.with_stencil(|_, _| {}, Some((20, 20))),
            }
        }
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }

    // The warnings drawing one image reports.
    let warnings = |kind: &str, (width, height): (u32, u32)| {
        let stream = black_jbig2_page_of(width, height);
        let content = "q 20 0 0 20 5 5 cm /Im Do Q";
        let mut pdf = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im 5 0 R >> >> >> endobj\n4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n5 0 obj << /Type /XObject /Subtype /Image /Width {width} /Height {height} {kind} /Filter /JBIG2Decode /Length {} >> stream\n",
            content.len(),
            stream.len()
        )
        .into_bytes();
        pdf.extend_from_slice(&stream);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let pdf = Pdf::new(Arc::new(pdf)).expect("parses");
        let page = &pdf.pages()[0];
        let cache = InterpreterCache::new();
        let reported = Arc::new(Mutex::new(Vec::new()));
        let settings = InterpreterSettings {
            warning_sink: {
                let reported = reported.clone();
                Arc::new(move |warning| reported.lock().unwrap().push(format!("{warning:?}")))
            },
            ..InterpreterSettings::default()
        };
        let mut ctx = Context::new(page.initial_transform(true).to_kurbo(), Rect::new(0.0, 0.0, 40.0, 40.0), &cache, page.xref(), settings);
        interpret_page(page, &mut ctx, &mut Pixels);
        reported.lock().unwrap().clone()
    };
    let stencil = "/ImageMask true";
    let raster = "/BitsPerComponent 1 /ColorSpace /DeviceGray";
    let failed = ["ImageDecodeFailure"];
    assert_eq!(warnings(stencil, (65536, 2)), failed, "a stencil mask past the decoder's bound on a side");
    assert_eq!(warnings(stencil, (65535, 65535)), failed, "a stencil mask past the renderer's bound on pixels");
    assert_eq!(warnings(raster, (65536, 2)), failed, "an image past the decoder's bound on a side");
    assert_eq!(warnings(raster, (65535, 65535)), failed, "an image past the renderer's bound on pixels");
}

/// What refused one image says nothing of the next: after a picture one of the decoder's limits
/// refused, a stencil mask and a soft mask whose filters fail before JBIG2 is reached (LZW data that
/// doesn't decode) are bad, not refused by a limit, on that page and on the next. The decoder's
/// note of the refusal was read before a decode had set it, and outlived its page: the stencil
/// said content was left out, and the picture under the soft mask wasn't drawn.
#[test]
fn a_limit_refusal_says_nothing_of_the_next_image() {
    let refused = black_jbig2_page_of(65536, 2);
    let bad = [0xff; 64];
    let page = |number: u8, content: u8| {
        format!("{number} 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents {content} 0 R /Resources << /XObject << /Big 7 0 R /St 8 0 R /Im 9 0 R >> >> >> endobj\n").into_bytes()
    };
    let content = |number: u8, text: &str| format!("{number} 0 obj << /Length {} >> stream\n{text}\nendstream endobj\n", text.len()).into_bytes();
    let object = |number: u8, dict: &str, data: &[u8]| {
        let mut object = format!("{number} 0 obj << {dict} /Length {} >> stream\n", data.len()).into_bytes();
        object.extend_from_slice(data);
        object.extend_from_slice(b"\nendstream endobj\n");
        object
    };
    let mut pdf =
        b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj\n".to_vec();
    pdf.extend(page(3, 5));
    pdf.extend(page(4, 6));
    pdf.extend(content(5, "q 10 0 0 10 30 30 cm /Big Do Q q 10 0 0 10 30 0 cm 0 g /St Do Q q 20 0 0 20 5 5 cm /Im Do Q"));
    pdf.extend(content(6, "q 10 0 0 10 30 0 cm 0 g /St Do Q q 20 0 0 20 5 5 cm /Im Do Q"));
    pdf.extend(object(
        7,
        "/Type /XObject /Subtype /Image /Width 65536 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode",
        &refused,
    ));
    pdf.extend(object(8, "/Type /XObject /Subtype /Image /Width 16 /Height 2 /ImageMask true /Filter [/LZWDecode /JBIG2Decode]", &bad));
    pdf.extend(object(9, "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 10 0 R", &[0]));
    pdf.extend(object(
        10,
        "/Type /XObject /Subtype /Image /Width 16 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter [/LZWDecode /JBIG2Decode]",
        &bad,
    ));
    pdf.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
    // Both pages from one renderer, on one thread.
    let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let [first, second] =
        [0, 1].map(|page| renderer.render(RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
    let drawn = |page: &RenderedPage| {
        assert!(page.error.is_none(), "{:?}", page.error);
        (page.rgba[((25 * 40 + 15) * 4)..][..4] == [0, 0, 0, 255], page.warnings.contains(&RenderWarning::ContentTruncated))
    };
    // The next page first: on the page of the refusal, the stale note shows whether or not it
    // outlives the page.
    assert_eq!(drawn(&second), (true, false), "on the next page, the picture is drawn and nothing was left out");
    assert_eq!(drawn(&first), (true, false), "on its page, the picture is drawn and nothing was left out");
}

/// A JPX picture is decoded again for each size a page draws it at, while a soft mask far larger
/// than where it is drawn is averaged down once and kept for the sizes it serves (patch 82). A
/// JBIG2 mask a decoder limit refused is kept refused, so the picture drawn at another size is left
/// out again, not drawn whole because the mask wasn't decoded that time. The scans of #6722 are
/// JPX under such a mask.
#[test]
fn a_jpx_picture_whose_jbig2_mask_a_limit_refuses_stays_out_at_every_size() {
    // A page a column wider than the decoder's bound on a side, as the mask's dictionary says too.
    let wide = black_jbig2_page_of(65536, 2);
    // A 64 × 64 grey JPX codestream, every sample 128 (as `jpx_midpoint_pdf`'s, larger): larger
    // than where it is drawn, it is decoded for each size it is drawn at.
    let mut codestream = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0]; // SOC, SIZ, Rsiz.
    for value in [64_u32, 64, 0, 0, 64, 64, 0, 0] {
        codestream.extend_from_slice(&value.to_be_bytes());
    }
    codestream.extend_from_slice(&[0, 1, 7, 1, 1]); // One component, eight bits.
    // COD: one decomposition level, so it decodes at half its size for a small target; QCD: no
    // quantization, the four subbands' exponents.
    codestream.extend_from_slice(&[0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 1, 4, 4, 0, 1]);
    codestream.extend_from_slice(&[0xff, 0x5c, 0, 7, 0x40, 0x40, 0x48, 0x48, 0x50]);
    codestream.extend_from_slice(&[0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 16, 0, 1, 0xff, 0x93, 0, 0]); // SOT, SOD, two empty packets.
    codestream.extend_from_slice(&[0xff, 0xd9]); // EOC.
    // At 10, 20 and 10 units square: the second draw is a new size for the picture.
    let content = b"q 10 0 0 10 2 2 cm /Im1 Do Q q 20 0 0 20 16 16 cm /Im1 Do Q q 10 0 0 10 2 28 cm /Im1 Do Q";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
    pdf.extend_from_slice(content);
    pdf.extend_from_slice(
        format!("\nendstream endobj\n5 0 obj << /Type /XObject /Subtype /Image /Width 64 /Height 64 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 6 0 R /Filter /JPXDecode /Length {} >> stream\n", codestream.len())
            .as_bytes(),
    );
    pdf.extend_from_slice(&codestream);
    pdf.extend_from_slice(
        format!("\nendstream endobj\n6 0 obj << /Type /XObject /Subtype /Image /Width 65536 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode /Length {} >> stream\n", wide.len())
            .as_bytes(),
    );
    pdf.extend_from_slice(&wide);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let page = PageRenderer::new(Arc::new(pdf), RenderConfig::default()).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        tile: None,
        scale: 1.0,
        tag: 0,
        ..Default::default()
    });
    assert!(page.error.is_none(), "{:?}", page.error);
    // The middle of each draw, in rows from the top.
    let shown = [(33, 7), (14, 26), (7, 7)].map(|(row, column)| page.rgba[(row * 40 + column) * 4..][..4] != [255, 255, 255, 255]);
    assert_eq!(shown, [false; 3], "drawn at 10, 20 and 10");
    assert!(page.warnings.contains(&RenderWarning::ContentTruncated));
}

/// A page's allowance ends with it, so what decodes on its thread afterwards has no page to run out
/// on, and a `Context` used again starts afresh.
#[test]
fn a_pages_jbig2_allowance_ends_with_the_page() {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, Paint, PathDrawMode, SoftMask,
        TransformExt, interpret_page,
    };
    use hayro_syntax::page_jbig2_work_spent;
    use kurbo::{Affine, BezPath, Rect};

    /// Notes at each path whether the page has run out.
    struct Spent(Vec<bool>);
    impl<'a> Device<'a> for Spent {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'a>, _: &PathDrawMode) {
            self.0.push(page_jbig2_work_spent());
        }
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn draw_glyph(&mut self, _: &Glyph<'a>, _: Affine, _: Affine, _: &Paint<'a>, _: &GlyphDrawMode) {}
        fn draw_image(&mut self, _: Image<'a, '_>, _: Affine) {}
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }

    let content = "0 0 4 4 re f";
    let bytes = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R >> endobj\n4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n",
        content.len()
    );
    let pdf = Pdf::new(Arc::new(bytes.into_bytes())).expect("parses");
    let page = &pdf.pages()[0];
    let cache = InterpreterCache::new();
    let settings = InterpreterSettings { jbig2_work: 0, ..InterpreterSettings::default() };
    let mut ctx = Context::new(page.initial_transform(true).to_kurbo(), Rect::new(0.0, 0.0, 40.0, 40.0), &cache, page.xref(), settings);
    let mut device = Spent(Vec::new());
    for _ in 0..2 {
        interpret_page(page, &mut ctx, &mut device);
        assert!(!page_jbig2_work_spent(), "no page is being drawn");
    }
    assert_eq!(device.0, [true, true], "each time, the page has what its settings give it");
}

/// An image that can't be decoded has still cost its reading, which a page repeats for each time
/// it draws one, since such an image isn't kept. So what it reads comes out of the page's allowance,
/// and an image after it has less. Allowed exactly what the good one takes, it isn't drawn behind
/// the bad one, and is drawn alone.
#[test]
fn an_image_that_fails_spends_the_pages_allowance_too() {
    let image = |number: u8, stream: &[u8]| {
        let mut object = format!(
            "{number} 0 obj << /Type /XObject /Subtype /Image /Width 16 /Height 2 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode /Length {} >> stream\n",
            stream.len()
        )
        .into_bytes();
        object.extend_from_slice(stream);
        object.extend_from_slice(b"\nendstream endobj\n");
        object
    };
    let pdf = |content: &str| {
        let mut pdf = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Bad 5 0 R /Good 6 0 R >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n",
            content.len()
        )
        .into_bytes();
        pdf.extend(image(5, &[0xFF; 64]));
        pdf.extend(image(6, &black_jbig2_page()));
        pdf.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
        Arc::new(pdf)
    };
    let good = "q 40 0 0 40 0 0 cm /Good Do Q";
    let drawn = |content: &str, work: u64| {
        let config = RenderConfig { jbig2_work: Some(work), ..RenderConfig::default() };
        let page = PageRenderer::new(pdf(content), config).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            ..Default::default()
        });
        assert!(page.error.is_none(), "{:?}", page.error);
        page.rgba[((20 * 40 + 20) * 4)..][..4] == [0, 0, 0, 255]
    };
    let cost = (1..2_000).find(|work| drawn(good, *work)).expect("a small image is cheap");
    assert!(!drawn(&format!("q 1 0 0 1 0 0 cm /Bad Do Q {good}"), cost), "the bad one spent some of it");
    assert!(drawn(&format!("q 1 0 0 1 0 0 cm /Bad Do Q {good}"), cost + 4 * 64), "and what it spent is its reading");
}

/// Each JBIG2 segment's bitmaps are bounded, but nothing bounded what a page's segments hold for
/// later ones: a stream of a few dozen bytes an intermediate region (16,384 samples a side, every
/// row typical) held 33 MB each, so a few kilobytes could exhaust memory. Vendored hayro-jbig2
/// patch: what regions, dictionaries and tables hold is at most 64 MiB (`MAX_RETAINED_WORDS`), two
/// such squares, which are exactly the bound.
#[test]
fn jbig2_regions_held_past_a_pages_bound_are_refused() {
    let stream = |regions: u32| {
        let mut stream = black_jbig2_page();
        for number in 1..=regions {
            jbig2_segment(&mut stream, number, 36, &[], &jbig2_white_region(16384, 16384));
        }
        stream
    };
    assert!(jbig2_image_draws(&stream(2)), "two such squares fit");
    assert!(!jbig2_image_draws(&stream(3)), "a third doesn't");
}

/// Huffman tables are held for later segments too, each taking some 586 bytes however small it
/// is, so 200,000 of them are past the bound, and they were held to it at 4 times that.
#[test]
fn jbig2_huffman_tables_count_towards_a_pages_bound() {
    let stream = |tables: u32| {
        // One-bit prefix and range lengths, values 0 to 1: a table line, then the lower range.
        let mut table = vec![0];
        table.extend_from_slice(&0i32.to_be_bytes());
        table.extend_from_slice(&1i32.to_be_bytes());
        table.push(0b1010_0000);
        let mut stream = black_jbig2_page();
        for number in 1..=tables {
            jbig2_segment(&mut stream, number, 53, &[], &table);
        }
        stream
    };
    assert!(jbig2_image_draws(&stream(1)), "one table fits");
    assert!(!jbig2_image_draws(&stream(200_000)), "200,000 don't");
}

/// Pattern dictionaries count towards the bound, with no shifted copies to do it for them: at 44
/// words a pattern, 6 of these are past it.
#[test]
fn jbig2_pattern_dictionaries_count_towards_a_pages_bound() {
    let stream = |dictionaries: u32| {
        let mut stream = black_jbig2_page();
        for number in 1..=dictionaries {
            jbig2_segment(&mut stream, number, 16, &[], &jbig2_pattern_dictionary(32, 65535));
        }
        stream
    };
    assert!(jbig2_image_draws(&stream(5)), "5 fit");
    assert!(!jbig2_image_draws(&stream(6)), "6 don't");
}

/// Shifted copies are only a speed-up, so they are never what gets an image refused: each of these
/// tables is within its own limit, and the fourth won't fit what the page has left, so it is left
/// out, where counting it refused the image.
#[test]
fn jbig2_shifted_patterns_never_refuse_an_image() {
    let mut stream = black_jbig2_page();
    for number in 1..=4 {
        jbig2_segment(&mut stream, number, 16, &[], &jbig2_pattern_dictionary(32, 2048));
    }
    assert!(jbig2_image_draws(&stream));
}

/// Ordinary globals still reach the decoder, with a filter on them or without: here they hold the
/// page information, so the image draws only if they are read.
#[test]
fn jbig2_globals_are_read() {
    let globals = black_jbig2_page();
    let hex: String = globals.iter().map(|b| format!("{b:02x}")).collect();
    let mut stream = Vec::new();
    jbig2_segment(&mut stream, 1, 62, &[], &[]); // an extension, which decoders skip
    for (filter, data) in [("", globals.clone()), ("/Filter /ASCIIHexDecode", hex.into_bytes())] {
        let mut objects = format!("6 0 obj << {filter} /Length {} >> stream\n", data.len()).into_bytes();
        objects.extend_from_slice(&data);
        objects.extend_from_slice(b"\nendstream endobj\n");
        assert!(jbig2_image_draws_with(&stream, "/DeviceGray", "/DecodeParms << /JBIG2Globals 6 0 R >>", &objects), "{filter}");
    }
}

/// Globals are raw segments, but a `/JBIG2Globals` stream could itself be JBIG2, naming the next
/// such stream, and each read decoded the next: 4,000 of them, here on a test thread's 2 MiB stack,
/// overflowed it, which aborts the process. Vendored hayro-syntax patch: such a stream reads as
/// globals that can't be decoded, so the image decodes without them.
#[test]
fn jbig2_globals_that_are_jbig2_themselves_are_not_decoded() {
    let links = 4000;
    let mut objects = Vec::new();
    for number in 0..links {
        let link = 6 + number;
        let next = link + 1;
        let parms = if number + 1 < links { format!("/DecodeParms << /JBIG2Globals {next} 0 R >>") } else { String::new() };
        objects.extend_from_slice(format!("{link} 0 obj << /Filter /JBIG2Decode {parms} /Length 0 >> stream\n\nendstream endobj\n").as_bytes());
    }
    assert!(jbig2_image_draws_with(&black_jbig2_page(), "/DeviceGray", "/DecodeParms << /JBIG2Globals 6 0 R >>", &objects));
}

/// Each item a JBIG2 stream decodes costs its work, and the stream may ask for 2^30: four of the
/// largest pages, some 6 s to 17 s. Each bitmap is bounded on its own, but nothing bounded how many
/// there were, so 1,140 bytes of generic regions took over 40 s, and a 795-byte PDF's one halftone
/// 265 s. Vendored hayro-jbig2 patch: `MAX_WORK`. A row costs 4 pixels, even in a bitmap of no
/// width, and a copy goes by the word and the row, so a tall thin one costs its rows. Here regions
/// of typical rows, cheap to decode though charged like any, spend all but exactly what the item
/// costs, so it draws with that left and is refused with one less, for each item at its own cost.
#[test]
fn jbig2_decoding_work_is_counted_item_by_item() {
    struct Item {
        what: &'static str,
        /// What comes first, and what it costs.
        before: Vec<(u8, Vec<u8>)>,
        spent: u64,
        kind: u8,
        refs: &'static [u8],
        data: Vec<u8>,
        cost: u64,
    }
    let stream = |item: &Item, left: u64| {
        let mut stream = black_jbig2_page();
        let mut number = 0;
        for (kind, data) in &item.before {
            number += 1;
            jbig2_segment(&mut stream, number, *kind, &[], data);
        }
        // A square costs 16,384 rows of 16,388, and a single row what it has and 4 more.
        let work = (1u64 << 30) - item.spent - left;
        let (row, square) = (16388u64, 16384 * 16388u64);
        let mut squares = work / square;
        let mut rest = work % square;
        if rest > 0 && rest < 5 {
            squares -= 1;
            rest += square;
        }
        let mut rows = rest / row;
        let mut last = rest % row;
        if last > 0 && last < 5 {
            rows -= 1;
            last += row;
        }
        let regions = std::iter::repeat_n((16384, 16384), usize::try_from(squares).unwrap())
            .chain((rows > 0).then_some((16384, rows)))
            .chain((last > 0).then_some((last - 4, 1)));
        for (width, height) in regions {
            number += 1;
            let region = jbig2_white_region(u32::try_from(width).unwrap(), u32::try_from(height).unwrap());
            jbig2_segment(&mut stream, number, 38, &[], &region); // immediate generic region
        }
        jbig2_segment(&mut stream, number + 1, item.kind, item.refs, &item.data);
        stream
    };
    let symbol = || vec![(0, zero_width_jbig2_dictionary(1, true))];
    let patterns = || vec![(16, jbig2_pattern_dictionary(1, 2))];
    let exporting_none = {
        let mut dictionary = vec![0x00, 0x01];
        dictionary.extend_from_slice(&[0; 8]); // exported, new
        let mut bits = Bits::default();
        bits.table_b1(1); // the first export run, not exported, is the one it refers to
        dictionary.extend_from_slice(&bits.bytes);
        dictionary
    };
    let zero = |height: u32| {
        let mut bits = Bits::default();
        bits.put(0b11111, 5); // height class delta, the upper line of table B.4
        bits.put(height - 76, 32);
        bits.put(0, 1); // width delta 0 (B.2)
        bits.put(0b111111, 6); // end of the class (B.2)
        bits.table_b1(0); // BMSIZE 0, stored (B.1)
        bits.align();
        bits.table_b1(1); // the first export run, not exported, is the symbol
        let mut dictionary = vec![0x00, 0x01];
        dictionary.extend_from_slice(&0u32.to_be_bytes()); // exported
        dictionary.extend_from_slice(&1u32.to_be_bytes()); // new
        dictionary.extend_from_slice(&bits.bytes);
        dictionary
    };
    // The cost of a pattern dictionary of two patterns: rows of them side by side, then each taken out.
    let two_patterns = |width: u64, height: u64| height * (2 * width + 4) + 2 * height * (width.div_ceil(32) + 1);
    let thin_region = |side: u32| {
        let mut region = jbig2_white_region(1, 1);
        region.splice(0..8, [0u32.to_be_bytes(), side.to_be_bytes()].concat());
        region
    };
    let items = vec![
        Item { what: "immediate generic", before: vec![], spent: 0, kind: 38, refs: &[], data: jbig2_white_region(1, 1), cost: 5 },
        Item { what: "intermediate generic", before: vec![], spent: 0, kind: 36, refs: &[], data: jbig2_white_region(1, 1), cost: 5 },
        Item { what: "a region of no width", before: vec![], spent: 0, kind: 38, refs: &[], data: thin_region(1000), cost: 4000 },
        Item { what: "immediate refinement", before: vec![], spent: 0, kind: 42, refs: &[], data: jbig2_refinement_region(), cost: 5 },
        Item { what: "intermediate refinement", before: vec![], spent: 0, kind: 40, refs: &[], data: jbig2_refinement_region(), cost: 5 },
        Item {
            what: "pattern dictionary",
            before: vec![],
            spent: 0,
            kind: 16,
            refs: &[],
            data: jbig2_pattern_dictionary(1, 2),
            cost: two_patterns(1, 1),
        },
        Item {
            what: "tall patterns",
            before: vec![],
            spent: 0,
            kind: 16,
            refs: &[],
            data: jbig2_pattern_dictionary(32, 2),
            cost: two_patterns(1, 32),
        },
        // What an item reads counts, at 38 an integer: two classes, five widths and an export run.
        Item { what: "symbols of no rows", before: vec![], spent: 0, kind: 0, refs: &[], data: no_row_jbig2_dictionary(5), cost: 304 },
        // Rows cost in a symbol of no pixels too, on top of a class, three widths and an export run.
        Item { what: "symbols without pixels", before: vec![], spent: 0, kind: 0, refs: &[], data: zero_width_jbig2_dictionary(3, false), cost: 202 },
        Item { what: "a tall symbol of no width", before: vec![], spent: 0, kind: 0, refs: &[], data: zero(1000), cost: 4114 },
        Item { what: "new symbols", before: vec![], spent: 0, kind: 0, refs: &[], data: square_jbig2_dictionary(80, false), cost: 6834 },
        Item { what: "referred symbols", before: symbol(), spent: 156, kind: 0, refs: &[1], data: exporting_none, cost: 39 },
        // Its symbol, and its one row and word; Huffman-coded, a table line for the symbol.
        Item { what: "immediate text", before: symbol(), spent: 156, kind: 6, refs: &[1], data: jbig2_text_region(1, 1, 0), cost: 13 },
        Item { what: "intermediate text", before: symbol(), spent: 156, kind: 4, refs: &[1], data: jbig2_text_region(1, 1, 0), cost: 13 },
        Item { what: "a text region's pixels", before: symbol(), spent: 156, kind: 6, refs: &[1], data: jbig2_text_region(32, 32, 0), cost: 75 },
        Item {
            what: "an intermediate text region's pixels",
            before: symbol(),
            spent: 156,
            kind: 4,
            refs: &[1],
            data: jbig2_text_region(32, 32, 0),
            cost: 75,
        },
        // The region's 13, a copy of the symbol's row, and the instance's 4 integers.
        Item { what: "an instance", before: symbol(), spent: 156, kind: 6, refs: &[1], data: jbig2_text_region(1, 1, 1), cost: 166 },
        // The region's 13, 80 rows of 4 words copied, and the instance's 4 integers.
        Item {
            what: "an instance of a large symbol",
            before: vec![(0, square_jbig2_dictionary(80, true))],
            spent: 6872,
            kind: 6,
            refs: &[1],
            data: jbig2_text_region(1, 1, 1),
            cost: 485,
        },
        // And decoded as well as copied, with the 4 integers that gave its size.
        Item {
            what: "a refined instance",
            before: vec![(0, square_jbig2_dictionary(80, true))],
            spent: 6872,
            kind: 6,
            refs: &[1],
            data: jbig2_refined_text_region(),
            cost: 7357,
        },
        // A bit plane, a cell's copy and the region's.
        Item {
            what: "immediate halftone",
            before: patterns(),
            spent: two_patterns(1, 1),
            kind: 22,
            refs: &[1],
            data: jbig2_halftone(1, 1, false),
            cost: 9,
        },
        Item {
            what: "intermediate halftone",
            before: patterns(),
            spent: two_patterns(1, 1),
            kind: 20,
            refs: &[1],
            data: jbig2_halftone(1, 1, false),
            cost: 9,
        },
        // A plane of 2 cells, each a copy of 32 rows of 2 words' cost, and the region's.
        Item {
            what: "a halftone's cells",
            before: vec![(16, jbig2_pattern_dictionary(32, 2))],
            spent: two_patterns(1, 32),
            kind: 22,
            refs: &[1],
            data: jbig2_halftone(2, 1, false),
            cost: 136,
        },
        Item {
            what: "a grid of no width",
            before: patterns(),
            spent: two_patterns(1, 1),
            kind: 22,
            refs: &[1],
            data: jbig2_halftone(0, 1000, false),
            cost: 4002,
        },
        Item {
            what: "a halftone's pixels",
            before: patterns(),
            spent: two_patterns(1, 1),
            kind: 22,
            refs: &[1],
            data: jbig2_halftone_of(32, 1, 1, false),
            cost: 71,
        },
    ];
    for item in &items {
        assert!(jbig2_image_draws(&stream(item, item.cost)), "{}: with its cost left it draws", item.what);
        assert!(!jbig2_image_draws(&stream(item, item.cost - 1)), "{}: with one less it's refused", item.what);
    }
}

/// An image's page header can claim any size, and the Indexed path reserves its output from it
/// before the page bitmap is sized: a 743-byte PDF asked for 137 GB, which aborts the process.
/// Vendored hayro-jbig2 patch: a page past the bounds is refused when the stream is opened.
#[test]
fn jbig2_pages_past_the_bounds_are_refused_before_anything_is_sized_from_them() {
    let indexed = "[/Indexed /DeviceGray 1 <00FF>]";
    assert!(jbig2_image_draws_in(&black_jbig2_page(), indexed), "a page within the bounds");
    let mut page = Vec::new();
    page.extend_from_slice(&(1u32 << 20).to_be_bytes());
    page.extend_from_slice(&(1u32 << 20).to_be_bytes());
    page.extend_from_slice(&[0; 11]); // resolution, flags, striping
    let mut stream = Vec::new();
    jbig2_segment(&mut stream, 0, 48, &[], &page);
    assert!(!jbig2_image_draws_in(&stream, indexed), "the page draws without it");
}

/// One custom Huffman table could grow without bound as it was read, before anything counted it:
/// a line takes 2 bits of input and 8 bytes here, so 250 MiB behind nested Flate, in a 1,297-byte
/// PDF, was killed at 8 GiB. Vendored hayro-jbig2 patch: at most 2^16 lines.
#[test]
fn jbig2_huffman_tables_of_too_many_lines_are_refused() {
    let stream = |lines: i32| {
        // One-bit prefix and range lengths, all zero: a line per value.
        let mut table = vec![0];
        table.extend_from_slice(&0i32.to_be_bytes());
        table.extend_from_slice(&lines.to_be_bytes());
        table.resize(table.len() + usize::try_from(lines).unwrap().div_ceil(4) + 1, 0);
        let mut stream = black_jbig2_page();
        jbig2_segment(&mut stream, 1, 53, &[], &table);
        stream
    };
    assert!(jbig2_image_draws(&stream(1 << 16)), "2^16 lines are allowed");
    assert!(!jbig2_image_draws(&stream((1 << 16) + 1)), "one more isn't");
}

/// A stream's segments are all parsed and sorted before the first is decoded: 11 bytes of input took
/// 64 here, so behind nested Flate a 4,765-byte PDF reached 5 GB, and failed only afterwards.
/// Vendored hayro-jbig2 patch: at most 2^20 segments.
#[test]
fn jbig2_streams_of_too_many_segments_are_refused() {
    let stream = |segments: u32| {
        let mut stream = black_jbig2_page();
        for number in 1..segments {
            jbig2_segment(&mut stream, number, 62, &[], &[]); // an extension, which decoders skip
        }
        stream
    };
    assert!(jbig2_image_draws(&stream(1 << 20)), "2^20 segments are allowed");
    assert!(!jbig2_image_draws(&stream((1 << 20) + 1)), "one more isn't");
}

/// References take 4 bytes each for 1 of input, a stream's total as much as a segment's.
/// Vendored hayro-jbig2 patch: at most 2^22 in a stream, which is 64 × 65,535 + 64.
#[test]
fn jbig2_streams_of_too_many_references_are_refused() {
    let stream = |last: usize| {
        let mut stream = black_jbig2_page();
        for number in 1..=64 {
            jbig2_segment(&mut stream, number, 62, &vec![0u8; 65535], &[]);
        }
        jbig2_segment(&mut stream, 65, 62, &vec![0u8; last], &[]);
        stream
    };
    assert!(jbig2_image_draws(&stream(64)), "2^22 references are allowed");
    assert!(!jbig2_image_draws(&stream(65)), "one more isn't");
}

/// A halftone grid takes a 4-byte value per cell while it decodes, so the bound of 2^28 cells let a
/// 98-byte segment take 1 GiB. Vendored hayro-jbig2 patch: at most 2^25 cells, however it's coded.
#[test]
fn jbig2_halftone_grids_past_their_bound_are_refused() {
    let stream = |width: u32, height: u32, mmr: bool| {
        let mut stream = black_jbig2_page();
        jbig2_segment(&mut stream, 1, 16, &[], &jbig2_pattern_dictionary(1, 2));
        jbig2_segment(&mut stream, 2, 22, &[1], &jbig2_halftone(width, height, mmr));
        stream
    };
    assert!(jbig2_image_draws(&stream(8192, 4096, false)), "2^25 cells are allowed");
    assert!(!jbig2_image_draws(&stream(8193, 4096, false)), "one more column isn't");
    assert!(!jbig2_image_draws(&stream(8193, 4096, true)), "nor when it is MMR-coded");
}

/// A pattern dictionary's shifted copies only speed up drawing, and 48 bytes could ask for 539 MB
/// of them, past what a page may hold. Vendored hayro-jbig2 patch: past 16 MiB they are left out,
/// so such a dictionary is drawn the slow way rather than refused.
#[test]
fn jbig2_pattern_dictionaries_too_large_to_shift_still_draw() {
    let mut stream = black_jbig2_page();
    jbig2_segment(&mut stream, 1, 16, &[], &jbig2_pattern_dictionary(32, 65535));
    jbig2_segment(&mut stream, 2, 22, &[1], &jbig2_halftone(1, 1, false));
    assert!(jbig2_image_draws(&stream));
}

/// A JBIG2 stream can put a region, a reference or a symbol at the very end of what an `i32` holds,
/// where adding to it overflowed: a panic wherever overflow is checked, a build's own tests included.
/// A region or a symbol out there is off the page, so nothing draws. Vendored hayro-jbig2 patch: the arithmetic wraps, as
/// a release build's did, or in `Bitmap::combine` saturates, which comes to the same. Three of the text
/// streams are arithmetic-coded: one symbol on a strip of -2^31 + 1, with its bottom left as the corner
/// placed, one on a strip of -2^31, and one refined by an offset of `i32::MIN`, which reads nothing of
/// the old symbol and still draws. Two are Huffman-coded, each with its first S at an offset of
/// 0x7FFFFFFF on a table's 32-bit range line, past what an `i32` holds, and are refused further on.
#[test]
fn jbig2_placements_at_the_end_of_an_i32_draw_nothing() {
    const FAR_CORNER: &str = "0000000030000100000013000000100000000c0000000000000000420000000000010000010000001e000003fffdff02fefefe00000001000000014fdc3ce0205df55c36bfffac00000002062001010000001f000000100000000c000000000000000004000000000001969747cbe88bffac";
    const STRIP: &str = "0000000030000100000013000000100000000c0000000000000000420000000000010000010000001e000003fffdff02fefefe00000001000000014fdda25e46956d3e0d3fffac00000002062001010000001f000000100000000c000000000000000004001000000001969747cbe5dbffac";
    const UPPER_LINE: &str = "0000000030000100000013000000100000000c0000000000000000420000000000010000010000001d000003fffdff02fefefe00000001000000014fdaea38c99641e0c8ffac000000020620010100000038000000100000000c00000000000000000400110000000000010100000000000000000000000000000000003f7fffffff0000000000000000";
    const LOWER_LINE: &str = "0000000030000100000013000000100000000c0000000000000000420000000000010000010000001d000003fffdff02fefefe00000001000000014fdaea38c99641e0c8ffac000000020620010100000038000000100000000c00000000000000000400110000000000010100000000000000000000000000000000003e7fffffff0000000000000000";
    const OFFSET: &str = "0000000030000100000013000000100000000c0000000000000000420000000000010000010000001e000003fffdff02fefefe00000001000000014fdda9172f614a037ddfffac0000000206200101000000260000000800000006000000000000000004801200000001a9695690b3e5f44a2f105e30d3ffac";
    let segment = |number: u32, kind: u8, data: &[u8]| {
        let mut out = number.to_be_bytes().to_vec();
        out.extend_from_slice(&[kind, 0, 1]);
        out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        out.extend_from_slice(data);
        out
    };
    let side = 8u32.to_be_bytes();
    let page = |width: u32| {
        let mut page = [width.to_be_bytes(), side].concat();
        page.extend_from_slice(&[0; 8]); // resolution
        page.extend_from_slice(&[0, 0, 0]); // flags, striping
        segment(0, 48, &page)
    };
    let region = |width: u32, kind: u8, x: u32, y: u32, header: &[u8]| {
        let mut region = [width.to_be_bytes(), side, x.to_be_bytes(), y.to_be_bytes()].concat();
        region.push(0); // combination operator
        region.extend_from_slice(header);
        region.extend_from_slice(&[0x5a; 64]);
        [page(width), segment(1, kind, &region)].concat()
    };
    let generic = |x, y| region(8, 38, x, y, &[0, 3, 0xff, 0xfd, 0xff, 2, 0xfe, 0xfe, 0xfe]); // template 0, AT pixels
    // Immediate refinements of the page: template 0 with its usual AT pixels, with others, with typical
    // prediction, and template 1.
    let refined = |width, x, y, form: usize| {
        region(width, 42, x, y, [&[0, 0xff, 0xff, 0xff, 0xff][..], &[0, 0xff, 0xff, 127, 127], &[2, 0xff, 0xff, 0xff, 0xff], &[1]][form])
    };
    let hex = |text: &str| (0..text.len() / 2).map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap()).collect::<Vec<u8>>();
    let ink = |jbig2: Vec<u8>, width: u32, height: u32| {
        let content = b"q 20 0 0 20 5 5 cm /Im1 Do Q";
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(b"\nendstream endobj\n");
        pdf.extend_from_slice(
            format!("5 0 obj << /Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode /Length {} >> stream\n", jbig2.len())
                .as_bytes(),
        );
        pdf.extend_from_slice(&jbig2);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{:?}", page.error);
        page.rgba.as_chunks::<4>().0.iter().filter(|p| p[0] < 128).count()
    };
    assert!(ink(generic(2, 0), 8, 8) > 0, "a region on the page draws");
    for form in 0..4 {
        assert!(ink(refined(8, 0, 0, form), 8, 8) > 0, "a refinement on the page draws: {form}");
    }
    let end = 0x7FFF_FFFFu32;
    for (x, y) in [(end, 0), (0, end), (end - 7, 0), (0, end - 7), (end - 129, 0), (0, end - 129)] {
        assert_eq!(ink(generic(x, y), 8, 8), 0, "generic at {x:#x}, {y:#x}");
        for form in 0..4 {
            assert_eq!(ink(refined(8, x, y, form), 8, 8), 0, "refinement {form} at {x:#x}, {y:#x}");
        }
    }
    // Past a 32-bit word of the row, where the reference is read again.
    assert_eq!(ink(refined(64, 0, end, 0), 64, 8), 0, "a wide refinement");
    assert_eq!(ink(hex(FAR_CORNER), 16, 12), 0, "a symbol's far side past the end");
    assert_eq!(ink(hex(STRIP), 16, 12), 0, "a strip of -2^31");
    assert!(ink(hex(OFFSET), 16, 12) > 0, "a symbol refined by an offset of i32::MIN");
    assert_eq!(ink(hex(UPPER_LINE), 16, 12), 0, "an upper range line past an i32");
    assert_eq!(ink(hex(LOWER_LINE), 16, 12), 0, "a lower range line past an i32");
}

/// The content stream is interpreted a window at a time. An inline image with more data than
/// a window is read whole, and what follows it is still drawn.
#[test]
fn inline_images_longer_than_a_window_are_read_whole() {
    let mut content = b"q 300 0 0 300 0 0 cm BI /W 300 /H 300 /BPC 8 /CS /G ID ".to_vec();
    content.extend(std::iter::repeat_n(0x80_u8, 300 * 300));
    content.extend_from_slice(b" EI Q 1 0 0 rg 0 0 4 4 re f");
    let pdf = one_page_pdf(&content, "");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("an inline image must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    let pixel = |x: u32, y: u32| {
        let offset = ((y * page.width + x) * 4) as usize;
        [page.rgba[offset], page.rgba[offset + 1], page.rgba[offset + 2], page.rgba[offset + 3]]
    };
    assert_eq!(pixel(1, 38), [255, 0, 0, 255], "the square after the image draws");
    let grey = pixel(30, 5);
    assert!(grey[0] == grey[1] && grey[1] == grey[2] && grey[0] < 255, "the image covers the page: {grey:?}");
}

/// From `cargo xtask fuzz`: an inline image claiming /W 4294967295 over four bytes of data
/// hung in resampling (vendored hayro patch: `MAX_IMAGE_PIXELS`).
#[test]
fn absurd_image_dimensions_are_skipped() {
    let content = "q 20 0 0 20 5 5 cm BI /W 4294967295 /H 2 /BPC 8 /CS /G ID \u{0}\u{ff}\u{ff}\u{0} EI Q 1 0 0 rg 0 0 4 4 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    );
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("an absurd image must not hang the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    // The rest of the page still draws: the red square at the bottom left (y-down: last rows).
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255]);
}

/// Issue #624: an image drawn below its source resolution was pre-resampled with Catmull-Rom
/// even when `/Interpolate` was false (or absent, whose PDF default is false). That blends
/// neighboring samples before the renderer's later non-interpolating image sampler sees them,
/// making scans, screenshots and rasterized text look soft.
#[test]
fn non_interpolated_images_are_not_smoothed_when_minified() {
    // Top band K W R G, bottom band B Y M C. Shrinking 8×4 → 4×2 averages each 2×2 block,
    // so every device pixel is one palette colour; Catmull-Rom blends across blocks.
    let palette: [[u8; 3]; 8] = [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0], [255, 0, 255], [0, 255, 255]];
    let rgb: Vec<u8> = block_source(palette).concat();
    let exact: Vec<[u8; 4]> = palette.iter().map(|c| [c[0], c[1], c[2], 255]).collect();
    let pixels = |p: &RenderedPage| p.rgba.as_chunks::<4>().0.to_vec();

    // `/Interpolate` defaults to false, and explicit false is equivalent.
    let omitted = draw_minified_image("DeviceRGB", (8, 4), None, &rgb, None, (4, 2));
    assert_eq!(pixels(&omitted), exact, "default interpolation");
    let disabled = draw_minified_image("DeviceRGB", (8, 4), Some(false), &rgb, None, (4, 2));
    assert_eq!(&omitted.rgba[..], &disabled.rgba[..], "/Interpolate false must match the default");

    // The fix must not disable interpolation: the same source asking for it blends blocks.
    let enabled = draw_minified_image("DeviceRGB", (8, 4), Some(true), &rgb, None, (4, 2));
    assert_ne!(pixels(&enabled), exact, "/Interpolate true should still blend");
    assert!(pixels(&enabled).iter().any(|px| px[..3].iter().any(|&c| (32..=223).contains(&c))), "/Interpolate true made no mid-tone");
}

/// A shrunk image whose edges fall between device pixels is snapped to whole pixels (shrunk
/// once to that size, drawn 1:1), interpolated or not. Before, the shrunk raster was sampled a
/// second time at the fractional offset, so every edge of a scan was a blended, soft pixel.
#[test]
fn minified_image_edges_snap_to_whole_pixels() {
    for interpolate in ["/Interpolate true ", ""] {
        let black = vec![0u8; 40 * 40];
        let content = "q 10 0 0 10 0.4 0.4 cm /Im0 Do Q";
        let image = hex(&black);
        let pdf = format!(
            "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 11 11] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             5 0 obj << /Type /XObject /Subtype /Image /Width 40 /Height 40 /ColorSpace /DeviceGray /BitsPerComponent 8 {interpolate}/Filter /ASCIIHexDecode /Length {} >> stream\n{image}>\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF\n",
            content.len(),
            image.len() + 1
        );
        let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
        assert!(page.error.is_none(), "{:?}", page.error);
        assert_eq!((page.width, page.height), (11, 11));
        let gray = |x: usize, y: usize| page.rgba[(y * 11 + x) * 4];
        // Device box 0.4..10.4 × 0.6..10.6 snaps to columns 0..10 and rows 1..11.
        for y in 1..11 {
            for x in 0..10 {
                assert_eq!(gray(x, y), 0, "{interpolate:?}: pixel ({x}, {y}) inside the snapped image");
            }
            assert_eq!(gray(10, y), 255, "{interpolate:?}: column 10 is outside the snapped image (row {y})");
        }
        for x in 0..11 {
            assert_eq!(gray(x, 0), 255, "{interpolate:?}: row 0 is outside the snapped image (column {x})");
        }
    }
}

/// A tile draws exactly the pixels of the whole page under it, also where a shrunk image's
/// edge falls on a half pixel. The edges were snapped by rounding halves away from zero, so
/// the tile at x = 5, which moves the left edge from 2.5 to -2.5, snapped it one pixel left of
/// where the whole page did and shifted every column of the image.
#[test]
fn a_tile_snaps_half_pixel_image_edges_as_the_whole_page_does() {
    for interpolate in ["/Interpolate true ", ""] {
        let ramp: Vec<u8> = (0..40 * 40).map(|i| (i % 40 * 6) as u8).collect();
        let content = "q 10 0 0 10 2.5 2.5 cm /Im0 Do Q";
        let image = hex(&ramp);
        let pdf = format!(
            "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             5 0 obj << /Type /XObject /Subtype /Image /Width 40 /Height 40 /ColorSpace /DeviceGray /BitsPerComponent 8 {interpolate}/Filter /ASCIIHexDecode /Length {} >> stream\n{image}>\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF\n",
            content.len(),
            image.len() + 1
        );
        let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let req = RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() };
        let full = renderer.render(req);
        let tile = Tile { x: 5, y: 5, w: 10, h: 10 };
        let part = renderer.render(RenderRequest { tile: Some(tile), ..req });
        assert!(full.error.is_none() && part.error.is_none(), "{:?} {:?}", full.error, part.error);
        assert_eq!((full.width, part.width, part.height), (20, 10, 10));
        for y in 0..10usize {
            for x in 0..10usize {
                let whole = full.rgba[((y + 5) * 20 + x + 5) * 4];
                assert_eq!(part.rgba[(y * 10 + x) * 4], whole, "{interpolate:?}: pixel ({x}, {y}) of the tile");
            }
        }
    }
}

/// #5530: an image placed turned or mirrored (by its own matrix or the page's `/Rotate`) snaps to
/// whole pixels just as an upright one does. Before, only upright images were snapped, so a turned
/// scan was resampled twice and every edge was a blended, soft pixel. This checks the edges, and
/// which way a mirrored image faces; `rotated_image_snap` in the integration tests checks which
/// way a turned page's image faces (`/Rotate` only turns, it never mirrors).
#[test]
fn a_turned_or_mirrored_minified_image_snaps_to_whole_pixels() {
    let black = vec![0u8; 40 * 40];
    let image = hex(&black);
    // Each matrix maps the image onto the user box 0.6..10.6 × 0.4..10.4, a different way round.
    for matrix in [
        "0 10 -10 0 10.6 0.4",   // a quarter turn
        "-10 0 0 -10 10.6 10.4", // a half turn
        "0 -10 10 0 0.6 10.4",   // three quarters
        "-10 0 0 10 10.6 0.4",   // mirrored left to right
    ] {
        let content = format!("q {matrix} cm /Im0 Do Q");
        let pdf = format!(
            "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 11 11] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj << /Type /XObject /Subtype /Image /Width 40 /Height 40 /ColorSpace /DeviceGray /BitsPerComponent 8 /Interpolate true /Filter /ASCIIHexDecode /Length {} >> stream\n{image}>\nendstream endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF\n",
            content.len(),
            image.len() + 1
        );
        let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
        assert!(page.error.is_none(), "{matrix}: {:?}", page.error);
        assert_eq!((page.width, page.height), (11, 11));
        let gray = |x: usize, y: usize| page.rgba[(y * 11 + x) * 4];
        // Device box 0.6..10.6 × 0.6..10.6 snaps to columns 1..11 and rows 1..11: no soft edge.
        for y in 0..11 {
            for x in 0..11 {
                let inside = (1..11).contains(&x) && (1..11).contains(&y);
                assert_eq!(gray(x, y), if inside { 0 } else { 255 }, "{matrix}: pixel ({x}, {y})");
            }
        }
    }

    // A uniform image looks the same mirrored, so mirror one whose left half (source columns
    // 0..20) is black: drawn left to right reversed, the black half is on the right.
    let halves: Vec<u8> = (0..40).flat_map(|_| (0..40).map(|x| if x < 20 { 0 } else { 255 })).collect();
    let halves = hex(&halves);
    let content = "q -10 0 0 10 10.6 0.4 cm /Im0 Do Q";
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 11 11] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             5 0 obj << /Type /XObject /Subtype /Image /Width 40 /Height 40 /ColorSpace /DeviceGray /BitsPerComponent 8 /Interpolate true /Filter /ASCIIHexDecode /Length {} >> stream\n{halves}>\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF\n",
        content.len(),
        halves.len() + 1
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    let gray = |x: usize, y: usize| page.rgba[(y * 11 + x) * 4];
    // The snapped box is columns 1..11; columns 1..3 and 8..11 are well clear of the change at 6.
    for y in 2..10 {
        for x in 1..4 {
            assert_eq!(gray(x, y), 255, "mirrored: the left of the box shows the image's right (white) half, pixel ({x}, {y})");
        }
        for x in 8..11 {
            assert_eq!(gray(x, y), 0, "mirrored: the right of the box shows the image's left (black) half, pixel ({x}, {y})");
        }
    }
}

#[test]
fn non_interpolated_gray_images_are_not_smoothed_when_minified() {
    let levels = [0u8, 255, 85, 170, 40, 200, 120, 230];
    let page = draw_minified_image("DeviceGray", (8, 4), None, &block_source(levels), None, (4, 2));
    let expected: Vec<[u8; 4]> = levels.iter().map(|&v| [v, v, v, 255]).collect();
    assert_eq!(page.rgba.as_chunks::<4>().0.to_vec(), expected);
}

#[test]
fn non_integer_minification_averages_colour_and_mask_together() {
    // Ten gray columns with a soft mask, drawn six pixels wide. Colours are averaged
    // premultiplied, over the same columns as the mask, and composited over the white page.
    // Pixel 0: 60% of column 0 (gray 10, opaque) and 40% of column 1 (transparent) is
    // premultiplied gray 6 at alpha 153, so 6 + 255 × (1 − 153/255) = 108. Pixels 1 and 4
    // cover only transparent columns and show the page.
    let ramp = [10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100];
    let mask = [255u8, 0, 0, 0, 255, 255, 0, 0, 0, 255];
    let page = draw_minified_image("DeviceGray", (10, 1), None, &ramp, Some(&mask), (6, 1));
    assert_eq!(
        page.rgba.as_chunks::<4>().0.to_vec(),
        vec![[108, 108, 108, 255], [255, 255, 255, 255], [132, 132, 132, 255], [138, 138, 138, 255], [255, 255, 255, 255], [162, 162, 162, 255]]
    );
}

/// A zoomed scan: an image of page-scan size drawn three times its resolution without
/// `/Interpolate`. Nearest-neighbour turned each sample into a 3 × 3 block, so the edges of
/// scanned text were staircases; it is smoothed (bilinearly) instead, as browsers draw it.
#[test]
fn large_non_interpolated_images_are_smoothed_when_enlarged() {
    let side = 512usize;
    let half: Vec<u8> = (0..side * side).map(|i| if i % side < side / 2 { 0 } else { 255 }).collect();
    let page = draw_minified_image("DeviceGray", (512, 512), None, &half, None, (1536, 1536));
    let row = 768 * 1536;
    let edge: Vec<u8> = (760..776).map(|x| page.rgba[(row + x) * 4]).collect();
    assert!(edge.iter().any(|v| (32..=223).contains(v)), "a hard edge, not a smoothed one: {edge:?}");
    assert_eq!((page.rgba[(row + 700) * 4], page.rgba[(row + 836) * 4]), (0, 255), "away from the edge");
}

/// Small images (icons, QR codes, pixel art) keep their hard pixels when enlarged.
#[test]
fn small_non_interpolated_images_keep_hard_pixels_when_enlarged() {
    let checker: Vec<u8> = (0..64).map(|i| if (i / 8 + i % 8) % 2 == 0 { 0 } else { 255 }).collect();
    let page = draw_minified_image("DeviceGray", (8, 8), None, &checker, None, (80, 80));
    assert!(page.rgba.as_chunks::<4>().0.iter().all(|px| px[0] == 0 || px[0] == 255), "a small image was smoothed");
}

/// An image shrunk across and stretched down (a 204 × 98 dpi fax shown at screen size): the
/// shrunk side is still averaged. The area shrink was asked to enlarge the other side too,
/// refused, and the image fell back to its source resolution and the nearest sampler, which
/// read single columns.
#[test]
fn an_image_shrunk_one_way_and_stretched_the_other_is_still_averaged() {
    let ramp: Vec<u8> = [10u8, 20, 30, 40, 50, 60, 70, 80].repeat(2);
    let page = draw_minified_image("DeviceGray", (8, 2), None, &ramp, None, (4, 4));
    let grays: Vec<u8> = page.rgba.as_chunks::<4>().0.iter().map(|px| px[0]).collect();
    assert_eq!(grays, [15, 35, 55, 75].repeat(4), "each pixel is the mean of the two columns it covers");
}

/// The same with a soft mask smaller than its image: red, red, blue, blue under a mask that is
/// opaque, then transparent, shrunk to one pixel, is half-covered red over the white page.
/// Colour and mask were averaged apart and multiplied, so the transparent blue came through
/// as purple (191, 127, 191).
#[test]
fn a_smaller_soft_mask_does_not_bleed_transparent_colour_when_minified() {
    let content = "q 1 0 0 1 0 0 cm /Im0 Do Q";
    let (image, mask) = ("FF0000FF00000000FF0000FF", "FF00");
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         5 0 obj << /Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 6 0 R /Filter /ASCIIHexDecode /Length {} >> stream\n{image}>\nendstream endobj\n\
         6 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >> stream\n{mask}>\nendstream endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF\n",
        content.len(),
        image.len() + 1,
        mask.len() + 1
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    let [r, g, b, _] = page.rgba.as_chunks::<4>().0.first().copied().unwrap_or_default();
    assert!(r >= 254 && g.abs_diff(128) <= 1 && b == g, "half-covered red over white, got ({r}, {g}, {b})");
}

/// A smaller soft mask that asks for `/Interpolate` stays smooth when it is sampled onto the grid
/// of an area-shrunk image. Here a 64 × 64 black image is drawn at 32 × 32 under a 2 × 2 mask,
/// opaque on the left and clear on the right: the mask is enlarged while the image shrinks, and
/// sampled nearest-neighbour onto the image's grid the edge became a hard black and white step.
#[test]
fn an_interpolated_smaller_soft_mask_stays_smooth_when_its_image_is_minified() {
    let content = "q 32 0 0 32 0 0 cm /Im0 Do Q";
    let (image, mask) = ("00".repeat(64 * 64), "FF00FF00");
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 32 32] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         5 0 obj << /Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 6 0 R /Filter /ASCIIHexDecode /Length {} >> stream\n{image}>\nendstream endobj\n\
         6 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Interpolate true /Filter /ASCIIHexDecode /Length {} >> stream\n{mask}>\nendstream endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF\n",
        content.len(),
        image.len() + 1,
        mask.len() + 1
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (32, 32));
    let row: Vec<u8> = page.rgba.as_chunks::<4>().0.iter().skip(16 * 32).take(32).map(|[r, ..]| *r).collect();
    let ramp = row.iter().filter(|v| (1..255).contains(*v)).count();
    assert!(ramp >= 8 && row.is_sorted() && row.first() == Some(&0) && row.last() == Some(&255), "a smooth black to white edge, got {row:?}");
}

#[test]
fn non_interpolated_alpha_images_keep_their_colours_and_mask_when_minified() {
    let palette: [[u8; 3]; 8] = [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0], [255, 0, 255], [0, 255, 255]];
    let rgb: Vec<u8> = block_source(palette).concat();
    let alpha = block_source([255u8, 0, 128, 255, 0, 255, 64, 128]);
    let page = draw_minified_image("DeviceRGB", (8, 4), None, &rgb, Some(&alpha), (4, 2));
    // Premultiplied colours composited over the white page: alpha 0 shows the page.
    let expected = vec![
        [0, 0, 0, 255],
        [255, 255, 255, 255],
        [255, 127, 127, 255],
        [0, 255, 0, 255],
        [255, 255, 255, 255],
        [255, 255, 0, 255],
        [255, 191, 255, 255],
        [127, 255, 255, 255],
    ];
    assert_eq!(page.rgba.as_chunks::<4>().0.to_vec(), expected);
}

/// Issue #1649: Word can save text as a tiny black image whose `/SMask` is a high-resolution
/// bitmap of the glyphs, so the mask alone carries the text. Shrinking that mask by
/// nearest-neighbour keeps one sample in N, and a stroke thinner than N mask pixels vanished:
/// the text came out broken and aliased. Here a one-column stroke of an 8-column mask is drawn
/// 4 pixels wide; nearest reads columns 1, 3, 5 and 7 and misses the stroke in column 2.
#[test]
fn shrunk_soft_mask_larger_than_its_image_keeps_thin_strokes() {
    let mask: [u8; 8] = [0, 0, 255, 0, 0, 0, 0, 0];
    let content = "q 4 0 0 1 0 0 cm /Im0 Do Q";
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 4 1] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 6 0 R /Filter /ASCIIHexDecode /Length 3 >> stream\n00>\nendstream endobj\n\
             6 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >> stream\n{}>\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF\n",
        content.len(),
        hex(&mask).len() + 1,
        hex(&mask)
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (4, 1));
    let grays: Vec<u8> = page.rgba.as_chunks::<4>().0.iter().map(|px| px[0]).collect();
    // The stroke covers half of device pixel 1, so it is a mid-tone; the far side stays white.
    assert!((64..=191).contains(&grays[1]), "the stroke is lost or not a mid-tone: {grays:?}");
    assert_eq!(grays[3], 255, "{grays:?}");
}

/// Issue #4800: scanners save the text of a page as a 1-bit `/ImageMask` stencil, painted in the
/// fill colour, and a stencil shrunk by nearest-neighbour lost the strokes thinner than the shrink
/// factor. Here a one-column red stroke of an 8-column stencil is drawn 4 pixels wide: nearest
/// reads columns 1, 3, 5 and 7 and misses it, while the area average makes it a half-covered red.
#[test]
fn a_shrunk_stencil_mask_keeps_thin_strokes() {
    // Sample 0 paints (the default `/Decode [0 1]`), so 0xDF is a stroke in column 2.
    let content = "q 1 0 0 rg 4 0 0 1 0 0 cm /Im0 Do Q";
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 4 1] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         5 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true /Filter /ASCIIHexDecode /Length 3 >> stream\nDF>\nendstream endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF\n",
        content.len()
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (4, 1));
    let px = page.rgba.as_chunks::<4>().0.to_vec();
    let [r, g, b, _] = px.get(1).copied().unwrap_or_default();
    assert!(r >= 254 && g.abs_diff(128) <= 1 && b == g, "half-covered red over white, got {px:?}");
    assert_eq!(px.get(3), Some(&[255, 255, 255, 255]), "{px:?}");
}

/// White-on-black: the page clears black, the black filled rectangle maps to the text colour,
/// and the image's pixels are byte-identical to the plain render — photos never pass through
/// the mapping, not even its white quadrant, which would map to black if they did.
#[test]
fn reading_colors_map_solid_paints_and_leave_images() {
    let content = "0 0 0 rg 10 10 30 20 re f\nq 20 0 0 10 60 20 cm /Im Do Q";
    let pdf = format!(
        "%PDF-1.4\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Contents 4 0 R /Resources << /XObject << /Im 6 0 R >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             6 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 25 >> stream\nFF000000FF00000000FFFFFFFF>\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        content.len()
    )
    .into_bytes();
    let req = RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 2.0, tag: 0, preview: false };
    let render = |reading_colors: ReadingColors| {
        let mut r = PageRenderer::new(Arc::new(pdf.clone()), RenderConfig { reading_colors, ..Default::default() });
        let page = r.render(req);
        assert!(page.error.is_none(), "{:?}", page.error);
        page
    };
    let off = render(ReadingColors::default());
    let on = render(ReadingColors::WHITE_ON_BLACK);
    assert_eq!((on.width, on.height), (200, 100));
    fn pixel(page: &RenderedPage, x: u32, y: u32) -> &[u8] {
        &page.rgba[((y * page.width + x) * 4) as usize..][..4]
    }

    // The page clears to the setting's background instead of white.
    assert_eq!(pixel(&off, 5, 5), &[255, 255, 255, 255]);
    assert_eq!(pixel(&on, 5, 5), &[0, 0, 0, 255]);
    // The black rectangle maps to the text colour.
    assert_eq!(pixel(&off, 50, 60), &[0, 0, 0, 255]);
    assert_eq!(pixel(&on, 50, 60), &[255, 255, 255, 255]);
    // The whole image area (the interior of device pixels 120..160 × 40..60) is untouched.
    for y in 44..56u32 {
        for x in 124..156u32 {
            assert_eq!(pixel(&on, x, y), pixel(&off, x, y), "image pixel {x},{y}");
        }
    }
    assert_eq!(pixel(&on, 150, 55), &[255, 255, 255, 255], "the image's white quadrant stays white");
}

/// #2975: a stencil mask (`/ImageMask true`) is painted in the fill colour at the fill
/// opacity, once: at `ca 0.5` it is as opaque as a rectangle filled at `ca 0.5` beside it
/// (it was a quarter as opaque, the opacity applied by both the image's group and its paint).
/// The same holds when the fill is a pattern, whose paint keeps the opacity in force when it
/// was set with `scn`: an uncoloured tiling pattern and a shading pattern.
#[test]
fn stencil_masks_are_drawn_at_the_fill_opacity_once() {
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..3].to_vec();
    let fills = [("colour", "0 0 1 rg"), ("uncoloured tiling pattern", "/CsP cs 0 0 1 /Tp scn"), ("shading pattern", "/Pattern cs /Sp scn")];
    for (fill_name, fill) in fills {
        for alpha in ["1", "0.5", "0.25"] {
            let content = format!("/A gs {fill} q 100 0 0 100 20 50 cm /Msk Do Q 160 50 100 100 re f");
            let tile = "0 0 10 10 re f";
            let pdf = format!(
                "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Resources << /ExtGState << /A << /ca {alpha} >> >> /XObject << /Msk 5 0 R >> /ColorSpace << /CsP [/Pattern /DeviceRGB] >> /Pattern << /Tp 6 0 R /Sp 7 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true /Length 2 >> stream
\0\0
endstream endobj
6 0 obj << /Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length {} >> stream
{tile}
endstream endobj
7 0 obj << /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 300 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [0 0 1] /N 1 >> >> >> endobj
trailer << /Root 1 0 R >>
%%EOF",
                content.len(),
                tile.len()
            );
            let p = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default()).render(RenderRequest {
                page: 0,
                kind: RequestKind::Pixels,
                tile: None,
                scale: 1.0,
                tag: 0,
                ..Default::default()
            });
            assert!(p.error.is_none(), "{fill_name}, ca {alpha}: {:?}", p.error);
            // Pixel rows run top down: PDF (70, 100) is in the mask, (210, 100) in the rectangle.
            let (mask, rect) = (px(&p, 70, 100), px(&p, 210, 100));
            assert!(rect != [255, 255, 255], "{fill_name}, ca {alpha}: the rectangle is painted");
            assert!(mask.iter().zip(&rect).all(|(m, r)| m.abs_diff(*r) <= 1), "{fill_name}, ca {alpha}: mask {mask:?}, rectangle {rect:?}");
        }
    }
}

/// A stencil mask filled with a pattern shows the pattern where the stencil inks and nothing
/// elsewhere: not in its unpainted samples, and not around it, also when it is drawn smaller
/// than its samples and lands on whole device pixels.
#[test]
fn a_patterned_stencil_mask_paints_only_where_it_inks() {
    // Pixel rows run top down: PDF (x, y) is pixel (x, 200 - y).
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[(((200 - y) * p.width + x) * 4) as usize..][..3].to_vec();
    let page = patterned_stencil_page((200, 200), "/Pattern cs /P scn q 40 0 0 40 20 20 cm /Msk Do Q q 3 0 0 3 100.4 100.4 cm /Msk Do Q");
    assert_eq!(px(&page, 25, 25), [255, 0, 0], "the ring is red");
    assert_eq!(px(&page, 40, 40), [255, 255, 255], "the stencil's unpainted centre stays white");
    for (x, y) in [(15, 40), (65, 40), (40, 15), (40, 65)] {
        assert_eq!(px(&page, x, y), [255, 255, 255], "outside the stencil at ({x}, {y})");
    }
    assert!((100..104).any(|x| px(&page, x, 101) != [255, 255, 255]), "the shrunk stencil is drawn");
    for edge in [97, 98, 106, 107] {
        for along in 97..=107 {
            assert_eq!(px(&page, edge, along), [255, 255, 255], "beside the shrunk stencil at ({edge}, {along})");
            assert_eq!(px(&page, along, edge), [255, 255, 255], "above or below the shrunk stencil at ({along}, {edge})");
        }
    }
}

/// A patterned stencil mask under a soft mask is drawn at the soft mask's opacity once, as a
/// rectangle filled with the pattern beside it is: the stencil's coverage, which cuts the pattern
/// to the stencil's shape, is not masked a second time.
#[test]
fn a_patterned_stencil_mask_under_a_soft_mask_is_masked_once() {
    let content = "/S gs /Pattern cs /P scn q 40 0 0 40 20 20 cm /Msk Do Q 120 20 40 40 re f";
    let tile = "1 0 0 rg 0 0 10 10 re f";
    let group = "0.5 g 0 0 200 200 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /XObject << /Msk 5 0 R >> /Pattern << /P 6 0 R >> /ExtGState << /S << /SMask << /S /Luminosity /G 7 0 R >> >> >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 4 /Height 4 /ImageMask true /Filter /ASCIIHexDecode /Length 9 >> stream
00606000>
endstream endobj
6 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length {} >> stream
{tile}
endstream endobj
7 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 200 200] /Group << /S /Transparency /CS /DeviceGray >> /Length {} >> stream
{group}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len(),
        tile.len(),
        group.len()
    );
    let page = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default()).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        scale: 1.0,
        ..Default::default()
    });
    assert!(page.error.is_none(), "{:?}", page.error);
    // Pixel rows run top down: PDF (x, y) is pixel (x, 200 - y).
    let px = |x: u32, y: u32| page.rgba[(((200 - y) * page.width + x) * 4) as usize..][..3].to_vec();
    let (ring, rect) = (px(25, 25), px(140, 40));
    assert!(rect != [255, 255, 255] && rect != [255, 0, 0], "the rectangle is half masked: {rect:?}");
    assert!(ring.iter().zip(&rect).all(|(a, b)| a.abs_diff(*b) <= 2), "stencil {ring:?}, rectangle {rect:?}");
    assert_eq!(px(40, 40), [255, 255, 255], "the stencil's unpainted centre stays white");
}

/// pdf.js issue 8078 paints 73,047 small stencil masks with one tiling pattern. Each was drawn
/// through a canvas-sized luminance mask (a full-page render and composite per stencil), which
/// took minutes for the page; a stencil now costs what its rectangle covers. Here 5,000
/// patterned stencils on a 1000 × 2000 page. What the page draws offscreen is counted (hayro
/// patch 30) rather than timed, so the check is the same on every machine: the one pattern cell,
/// and not a page-sized pixmap per stencil.
#[test]
fn many_patterned_stencil_masks_draw_no_page_sized_masks() {
    let mut content = String::from("/Pattern cs /P scn ");
    for i in 0..5000u32 {
        content.push_str(&format!("q 16 0 0 16 {} {} cm /Msk Do Q ", (i % 50) * 20, (i / 50) * 20));
    }
    let before = hayro::offscreen_draws();
    let page = patterned_stencil_page((1000, 2000), &content);
    let after = hayro::offscreen_draws();
    assert_eq!(after.tiling_cells - before.tiling_cells, 1, "one cell for the pattern's one setting");
    let pixels = after.pixels - before.pixels;
    assert!(pixels < 1000 * 2000, "5,000 patterned stencils drew {pixels} pixels offscreen");
    // The last stencil sits at (980, 1980): its ring is red, its centre white.
    let px = |x: u32, y: u32| page.rgba[(((2000 - y) * page.width + x) * 4) as usize..][..3].to_vec();
    assert_eq!(px(981, 1981), [255, 0, 0]);
    assert_eq!(px(988, 1988), [255, 255, 255]);
}

/// Previews skip images that would cover only a few device pixels (vendored patch (11)):
/// a tiny draw is missing from the preview but present in the final, while a large draw
/// is in both. Finals never set the flag, so they draw everything.
#[test]
fn preview_renders_skip_tiny_images_but_finals_draw_everything() {
    let content = "q 50 0 0 50 100 100 cm /Im0 Do Q
q 0.5 0 0 0.5 10 10 cm /Im0 Do Q";
    let pixels = "A".repeat(4 * 4 * 3);
    let pdf = format!(
        "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 240 240] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >> stream
{pixels}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len(),
        pixels.len()
    );
    let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let mut render = |preview| r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview });
    let first = render(false);
    let second = render(false);
    assert!(first.error.is_none(), "{:?}", first.error);
    assert_eq!(first.rgba, second.rgba, "finals are deterministic");
    let gray = first.rgba.as_chunks::<4>().0.iter().filter(|px| px[0] == 0x41 && px[1] == 0x41 && px[2] == 0x41).count();
    assert!(gray > 1000, "the large image draws {gray} pixels");
    let preview = render(true);
    assert!(preview.error.is_none(), "{:?}", preview.error);
    assert_ne!(preview.rgba, first.rgba, "the tiny image is skipped only in the preview");
}

/// Two images whose dictionaries are byte for byte the same (uncompressed, one size) but
/// whose pixels differ each draw their own: the decoded-image cache tells them apart by the
/// stream, not by the dictionary's bytes alone, in one render and across renders sharing a
/// cache, and previews never hand their entries to a final render.
#[test]
fn decoded_images_with_identical_dictionaries_keep_their_own_pixels() {
    let pdf = image_cache_pdf(
        // B over A at the same place and size (so one decode target): B must show. A alone
        // on the right, at a size of its own.
        "q 50 0 0 50 10 10 cm /A Do Q q 50 0 0 50 10 10 cm /B Do Q q 40 0 0 40 80 15 cm /A Do Q",
        "<< /XObject << /A 5 0 R /B 6 0 R >> >>",
        &[(ONE_PIXEL_RGB, b"\xff\x00\x00"), (ONE_PIXEL_RGB, b"\x00\x00\xff")],
    );
    let req = |preview| RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview };
    let mut r = PageRenderer::new(Arc::new(pdf.clone()), RenderConfig::default());
    let out = r.render(req(false));
    assert!(out.error.is_none(), "{:?}", out.error);
    let w = out.width as usize;
    assert_eq!(rgb_at(&out.rgba, w, 35, 35), [0, 0, 255], "the second image drew the first one's pixels");
    assert_eq!(rgb_at(&out.rgba, w, 100, 35), [255, 0, 0]);
    // One cache across a preview and then a final render, as a render worker keeps it.
    let pdf = parse(&Arc::new(pdf), None).expect("parses");
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    let preview = render_page(&pdf, &cache, &settings, &RenderConfig::default(), req(true)).expect("preview renders");
    let fin = render_page(&pdf, &cache, &settings, &RenderConfig::default(), req(false)).expect("final renders");
    let fresh = render_page(&pdf, &RenderCache::new(), &settings, &RenderConfig::default(), req(false)).expect("final renders");
    assert_eq!(rgb_at(&preview.rgba, w, 35, 35), [0, 0, 255]);
    assert_eq!(&fin.rgba[..], &fresh.rgba[..], "a final render after a preview matches one with a fresh cache");
}

/// An image drawn under a transfer function (`/TR`) is decoded with it, even when the same
/// image was drawn without one just before (and the other way round).
#[test]
fn decoded_images_under_a_transfer_function_are_not_shared() {
    let pdf = image_cache_pdf(
        // The image, then the same image at the same place under the inverting function
        // (one decode target), then the image alone on the right.
        "q 50 0 0 50 10 10 cm /A Do Q q /Inv gs 50 0 0 50 10 10 cm /A Do Q q 40 0 0 40 80 15 cm /A Do Q",
        "<< /XObject << /A 5 0 R >> /ExtGState << /Inv << /TR 6 0 R >> >> >>",
        &[(ONE_PIXEL_RGB, b"\xff\x00\x00"), ("<< /FunctionType 4 /Domain [0 1] /Range [0 1] /Length 14 >>", b"{ 1 exch sub }")],
    );
    let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let out = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(out.error.is_none(), "{:?}", out.error);
    let w = out.width as usize;
    assert_eq!(rgb_at(&out.rgba, w, 35, 35), [0, 255, 255], "the transfer function was not applied to a cached image");
    assert_eq!(rgb_at(&out.rgba, w, 100, 35), [255, 0, 0]);
}

/// Review on #3884: a colour-key `/Mask` (ISO 32000-2 §8.9.6.4) is matched against the decoded
/// samples, and a JPX image decoded at a reduced resolution has averaged ones, so keyed pixels
/// next to unkeyed ones turned opaque (or unkeyed averages fell in the key range). Such an
/// image is decoded at full size, like every other filter, and resampled with its mask; a
/// `/SMask`, which takes precedence over `/Mask`, keeps the reduced decode.
#[test]
fn jpx_with_a_colour_key_mask_is_decoded_at_full_size() {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, ImageData, InterpreterCache, Paint, PathDrawMode, SoftMask, TransformExt,
        interpret_page,
    };
    use kurbo::{Affine, BezPath, Rect};

    /// Asks for every raster image at 2x2 and records the size it was decoded at.
    #[derive(Default)]
    struct Decoded(Vec<(u32, u32)>);
    impl<'a> Device<'a> for Decoded {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'a>, _: &PathDrawMode) {}
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn draw_glyph(&mut self, _: &Glyph<'a>, _: Affine, _: Affine, _: &Paint<'a>, _: &GlyphDrawMode) {}
        fn draw_image(&mut self, image: Image<'a, '_>, _: Affine) {
            if let Image::Raster(r) = image {
                r.with_rgba(
                    |image, _| {
                        self.0.push(match image {
                            ImageData::Rgb(d) => (d.width, d.height),
                            ImageData::Luma(d) => (d.width, d.height),
                        })
                    },
                    Some((2, 2)),
                );
            }
        }
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }

    let codestream = jpx_one_level_codestream();
    let image = |extra: &str| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode {extra}/Length {} >>",
            codestream.len()
        )
    };
    let soft_mask = "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>";
    for (extra, expected) in [("", (2, 2)), ("/Mask [0 0] ", (4, 4)), ("/Mask [0 0] /SMask 6 0 R ", (2, 2))] {
        let bytes =
            image_cache_pdf("q 20 0 0 20 0 0 cm /A Do Q", "<< /XObject << /A 5 0 R >> >>", &[(&image(extra), &codestream), (soft_mask, b"\xff")]);
        let parsed = Pdf::new(Arc::new(bytes)).expect("parses");
        let page = &parsed.pages()[0];
        let cache = InterpreterCache::new();
        let initial = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(initial, Rect::new(0.0, 0.0, 40.0, 40.0), &cache, page.xref(), InterpreterSettings::default());
        let mut device = Decoded::default();
        interpret_page(page, &mut ctx, &mut device);
        assert_eq!(device.0, [expected], "{extra:?}");
    }
}

/// Review on #3884, as drawn: a 4x2 JPX checkerboard of samples 0 and 1 whose colour key
/// `/Mask [0 0]` hides the 0s, drawn over red at 2x1 pixels, where the size hint skips a
/// resolution level. Half of each pixel's samples are keyed, so the red shows through half of
/// it. Decoded at the reduced level, the samples were averages the key no longer matched, and
/// the image covered the red.
#[test]
fn jpx_colour_key_mask_keeps_its_transparency_when_drawn_small() {
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 4 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode /Mask [0 0] /Length {} >>",
        JPX_CHECKERBOARD.len()
    );
    let pdf = image_cache_pdf("1 0 0 rg 0 0 130 70 re f q 2 0 0 1 10 10 cm /A Do Q", "<< /XObject << /A 5 0 R >> >>", &[(&image, JPX_CHECKERBOARD)]);
    let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let out = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(out.error.is_none(), "{:?}", out.error);
    let w = out.width as usize;
    for x in [10, 11] {
        let [r, g, b] = rgb_at(&out.rgba, w, x, 59);
        assert!((100..=156).contains(&r) && g < 8 && b < 8, "half of pixel {x} shows the red under it: {:?}", [r, g, b]);
    }
    assert_eq!(rgb_at(&out.rgba, w, 9, 59), [255, 0, 0], "left of the image");
    assert_eq!(rgb_at(&out.rgba, w, 12, 59), [255, 0, 0], "right of the image");
}

/// The decoded-image cache keyed every decode by the size the image is drawn at, but only
/// a JPX stream decodes differently for a size: a scan was decoded again at every zoom step
/// and kept once per zoom level (vendored hayro-interpret patch 32). An image drawn at five
/// sizes is now decoded once, unless JPX decodes it or its soft mask.
#[test]
fn decoded_images_serve_every_size_they_are_drawn_at() {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, Paint, PathDrawMode, SoftMask, TransformExt, interpret_page,
    };
    use kurbo::{Affine, BezPath, Rect};
    use std::io::Write;

    /// Asks for every raster image at the size it is drawn at, as the renderer does, and
    /// counts the decoded images it was handed.
    #[derive(Default)]
    struct Draws(usize);
    impl<'a> Device<'a> for Draws {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'a>, _: &PathDrawMode) {}
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn draw_glyph(&mut self, _: &Glyph<'a>, _: Affine, _: Affine, _: &Paint<'a>, _: &GlyphDrawMode) {}
        fn draw_image(&mut self, image: Image<'a, '_>, transform: Affine) {
            let [a, b, c, d, ..] = transform.as_coeffs();
            let target = ((a.hypot(b) * f64::from(image.width())).ceil() as u32, (c.hypot(d) * f64::from(image.height())).ceil() as u32);
            if let Image::Raster(r) = image {
                r.with_rgba(|_, _| self.0 += 1, Some(target));
            }
        }
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }

    let flate = |data: &[u8]| {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(data).unwrap();
        z.finish().unwrap()
    };
    let pixels = flate(&(0..64 * 64 * 3).map(|i| (i % 251) as u8).collect::<Vec<_>>());
    let image = |extra: &str| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode {extra}/Length {} >>",
            pixels.len()
        )
    };
    let (plain, jpx_masked) = (image(""), image("/SMask 7 0 R "));
    let jpx_mask =
        "<< /Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /JPXDecode /Length 4 >>";
    // `name` drawn at five sizes, from 10 to 40 pt square.
    let decodes = |name: &str| {
        let content = [(10, 0, 0), (20, 12, 0), (30, 34, 0), (40, 66, 0), (25, 100, 40)]
            .map(|(s, x, y)| format!("q {s} 0 0 {s} {x} {y} cm /{name} Do Q"))
            .join(" ");
        let bytes = image_cache_pdf(
            &content,
            "<< /XObject << /A 5 0 R /B 6 0 R >> >>",
            &[(&plain, &pixels), (&jpx_masked, &pixels), (jpx_mask, b"\0\0\0\0")],
        );
        let parsed = Pdf::new(Arc::new(bytes)).expect("parses");
        let page = &parsed.pages()[0];
        let cache = InterpreterCache::new();
        let initial = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(initial, Rect::new(0.0, 0.0, 130.0, 70.0), &cache, page.xref(), InterpreterSettings::default());
        let mut device = Draws::default();
        interpret_page(page, &mut ctx, &mut device);
        assert_eq!(device.0, 5, "every draw of /{name} was handed its pixels");
        // (image decodes, mask decodes)
        let masks = cache.decoded_mask_decodes();
        (cache.decoded_image_decodes() - masks, masks)
    };
    assert_eq!(decodes("A"), (1, 0), "a Flate image decodes the same at every size");
    // The image decodes once for each of the five sizes, its JPX soft mask within it: only a mask
    // averaged down (hayro-interpret patch 82) has a cache entry of its own.
    assert_eq!(decodes("B"), (5, 0), "an image with a JPX soft mask decodes for the size it is drawn at");
}

/// A soft mask far larger than where its image is drawn is averaged down to that size and cached
/// there (vendored hayro-interpret patch 82): a 2 × 2 image whose mask is 34,862 × 4,332, drawn 40
/// times on one slide (pdf.js `issue16263.pdf`), was decoded and drawn at full size each time and
/// the page took minutes. Drawn ten times at one size, the mask is now decoded once and handed
/// over at that size rounded up to a power of two; a mask no larger than twice its drawn size
/// keeps its own.
#[test]
fn a_soft_mask_far_larger_than_where_it_is_drawn_is_shrunk_once() {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, Paint, PathDrawMode, SoftMask, TransformExt, interpret_page,
    };
    use kurbo::{Affine, BezPath, Rect};
    use std::io::Write;

    /// Asks for every raster image at the size it is drawn at, as the renderer does, and keeps
    /// the size of each alpha channel it was handed.
    #[derive(Default)]
    struct Draws(Vec<(u32, u32)>);
    impl<'a> Device<'a> for Draws {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'a>, _: &PathDrawMode) {}
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn draw_glyph(&mut self, _: &Glyph<'a>, _: Affine, _: Affine, _: &Paint<'a>, _: &GlyphDrawMode) {}
        fn draw_image(&mut self, image: Image<'a, '_>, transform: Affine) {
            let [a, b, c, d, ..] = transform.as_coeffs();
            let target = ((a.hypot(b) * f64::from(image.width())).ceil() as u32, (c.hypot(d) * f64::from(image.height())).ceil() as u32);
            if let Image::Raster(r) = image {
                r.with_rgba(|_, alpha| self.0.push(alpha.map_or((0, 0), |a| (a.width, a.height))), Some(target));
            }
        }
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }

    let flate = |data: &[u8]| {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(data).unwrap();
        z.finish().unwrap()
    };
    let rgb = flate(&[0u8; 2 * 2 * 3]);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /SMask 6 0 R /Length {} >>",
        rgb.len()
    );
    // `side` × `side` mask samples, drawn ten times at 20 × 20 points (device pixels at 72 dpi).
    let draws = |side: u32| {
        let alpha = flate(&(0..side * side).map(|i| (i % 256) as u8).collect::<Vec<_>>());
        let mask = format!(
            "<< /Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>",
            alpha.len()
        );
        let content = (0..10).map(|i| format!("q 20 0 0 20 {} 0 cm /A Do Q", i * 22)).collect::<Vec<_>>().join(" ");
        let bytes = image_cache_pdf(&content, "<< /XObject << /A 5 0 R >> >>", &[(&image, &rgb), (&mask, &alpha)]);
        let parsed = Pdf::new(Arc::new(bytes)).expect("parses");
        let page = &parsed.pages()[0];
        let cache = InterpreterCache::new();
        let initial = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(initial, Rect::new(0.0, 0.0, 230.0, 30.0), &cache, page.xref(), InterpreterSettings::default());
        let mut device = Draws::default();
        interpret_page(page, &mut ctx, &mut device);
        (device.0, cache.decoded_image_decodes())
    };
    let (alphas, decodes) = draws(1000);
    // Drawn 20 pixels square, averaged down to that rounded up to a power of two.
    assert_eq!(alphas, vec![(32, 32); 10], "averaged down to the size it is drawn at");
    // One decode for the image and one for its mask (here no larger than the intermediate the
    // averaged-down sizes are made from, so that is the mask itself), plus the averaged-down mask,
    // all shared by the ten draws.
    assert_eq!(decodes, 3, "decoded once");
    let (alphas, _) = draws(40);
    assert_eq!(alphas, vec![(40, 40); 10], "no more than twice the drawn size: kept as it is");
}

/// An averaged-down soft mask (vendored hayro-interpret patch 82):
/// - takes each source sample into the target sample its centre falls in: seven columns
///   `0 0 0 255 0 0 0`, drawn three wide and so averaged to four, give `0 0 127 0` (by left edges,
///   `0 127 0 0`);
/// - is never sized past the samples a truncated stream decodes: a mask that says it is 100 rows
///   but holds 10, drawn 20 high, is handed no rows that no sample covers;
/// - is cached per drawn size, rounded up to a power of two: the same image drawn 20 and then 200
///   points wide is handed its mask at 32 and then at its own 100, not the first draw's 32 again,
///   and drawn 20 and 21 wide it is handed one mask of 32 both times, whether the mask's
///   dimensions are under `/Width` and `/Height` or `/W` and `/H`;
/// - is made, at every size, from one intermediate mask at most 4096 on a side, so a mask wider
///   than that, drawn at four sizes, is decoded in full once and not four times.
#[test]
fn an_averaged_down_soft_mask_follows_its_samples_and_its_drawn_size() {
    let (handed, _) = soft_masks_handed(7, 1, &[0, 0, 0, 255, 0, 0, 0], &[(3, 1)]);
    assert_eq!(handed, vec![(4, 1, vec![0, 0, 127, 0])], "centres, not left edges");
    let (handed, _) = soft_masks_handed(100, 100, &[255; 100 * 10], &[(20, 20)]);
    // 32 wide (20 rounded up to a power of two), and 10 rows, the ones decoded, not 32: all opaque.
    assert_eq!(handed, vec![(32, 10, vec![255; 32 * 10])], "no uncovered rows");
    let sizes = |draws: &[(u32, u32)]| -> Vec<(u32, u32)> {
        soft_masks_handed(100, 100, &[255; 100 * 100], draws).0.iter().map(|(w, h, _)| (*w, *h)).collect()
    };
    assert_eq!(sizes(&[(20, 20), (200, 200)]), vec![(32, 32), (100, 100)], "each draw at its own size");
    assert_eq!(sizes(&[(20, 20), (21, 21)]), vec![(32, 32), (32, 32)], "draws a pixel apart share one");
    // The same with the mask's dimensions under the abbreviated `/W` and `/H`, which an image is
    // read with too.
    let (handed, _) = soft_masks_handed_keyed(100, 100, &[255; 100 * 100], &[(20, 20), (200, 200)], ("W", "H"));
    let abbreviated: Vec<(u32, u32)> = handed.iter().map(|(w, h, _)| (*w, *h)).collect();
    assert_eq!(abbreviated, vec![(32, 32), (100, 100)], "each draw at its own size, under /W and /H");
    // Columns alternating 0 and 255, so every averaged-down sample is about half: within 8, as a
    // sample covering 19 or 20 columns, say, holds 9 or 10 opaque ones.
    let wide: Vec<u8> = (0..5000 * 2).map(|i| if i % 2 == 0 { 0 } else { 255 }).collect();
    let (handed, decodes) = soft_masks_handed(5000, 2, &wide, &[(20, 1), (40, 1), (80, 1), (160, 1)]);
    let sizes: Vec<(u32, u32)> = handed.iter().map(|(w, h, _)| (*w, *h)).collect();
    assert_eq!(sizes, vec![(32, 1), (64, 1), (128, 1), (256, 1)]);
    assert!(handed.iter().all(|(_, _, data)| data.iter().all(|&a| a.abs_diff(127) <= 8)), "{handed:?}");
    // The image at each of the four sizes, the 4096-wide intermediate once, and the mask at each
    // of the four sizes made from it. Without the intermediate there are 8, each mask size a full
    // decode.
    assert_eq!(decodes, 9, "the full mask decoded once");
}

/// A spot-colour image runs its tint transform once per possible sample, not once per pixel
/// (vendored hayro-interpret patch 28). Fillable character sheets draw their background art
/// as an 8-bit DeviceN image whose tint transform is a PostScript calculator program: run for
/// each of a 3304 × 4105 background's pixels, every page took four seconds and 430 MB to
/// draw, again after each field was filled. This image (2048 × 2048, a 9,000-operator
/// program) took about 40 seconds that way; from a 256-entry table it takes milliseconds.
/// The runs are counted (patch 34) rather than timed: a deadline also failed when a slow,
/// busy CI machine took longer than it allowed, and the count is the same on every machine.
#[test]
fn spot_colour_images_run_their_tint_transform_once_per_sample_value() {
    const SIDE: usize = 2048;
    // 8,990 operators that change nothing (the calculator allows 10,000 a run), then
    // tint t → RGB (1 − t, t, 0).
    let program = format!("{{ {}dup 1 exch sub exch 0 }}", "dup pop ".repeat(4495));
    // Each row: tint 0 on the left half, tint 1 on the right.
    let row: Vec<u8> = [vec![0u8; SIDE / 2], vec![255u8; SIDE / 2]].concat();
    let data = row.repeat(SIDE);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} /ColorSpace [/Separation /Spot /DeviceRGB 6 0 R] /BitsPerComponent 8 /Length {} >>",
        data.len()
    );
    let function = format!("<< /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1] /Length {} >>", program.len());
    let pdf = image_cache_pdf("q 130 0 0 70 0 0 cm /A Do Q", "<< /XObject << /A 5 0 R >> >>", &[(&image, &data), (&function, program.as_bytes())]);
    // The count is per thread, and this render runs on this one.
    let before = hayro::hayro_interpret::color::tint_transform_runs();
    let out = render_first_page(pdf);
    let runs = hayro::hayro_interpret::color::tint_transform_runs() - before;
    assert_eq!(runs, 256, "the tint transform runs once per possible sample value, not once for each of the {} pixels", SIDE * SIDE);
    let w = out.width as usize;
    assert_eq!(rgb_at(&out.rgba, w, 10, 35), [255, 0, 0], "tint 0");
    assert_eq!(rgb_at(&out.rgba, w, 120, 35), [0, 255, 0], "tint 1");
}

/// Images converted through patch 28's table keep the colour of every sample: the samples of
/// a pixel in order, each through its own `/Decode` range, rows that end mid-byte, and an image
/// whose data stops part-way through a row (that row is padded with decoded zeros, as before).
#[test]
fn images_converted_through_a_table_keep_every_samples_colour() {
    let close = |got: [u8; 3], want: [u8; 3], at: (usize, usize)| {
        assert!(got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1), "pixel {at:?}: got {got:?}, want {want:?}");
    };
    // DeviceN of two inks at 4 bits (256 possible pixels) shown as RGB (a, b, 0), the first
    // ink's range reversed. 32 × 16 pixels, each drawn 4 pt square.
    let mut data = Vec::new();
    for y in 0..16 {
        for x in 0..32 {
            let (a, b) = (x % 16, (x / 16 + 2 * y) % 16);
            data.push(((a << 4) | b) as u8);
        }
    }
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 32 /Height 16 /ColorSpace [/DeviceN [/A /B] /DeviceRGB 6 0 R] /BitsPerComponent 4 /Decode [1 0 0 1] /Length {} >>",
        data.len()
    );
    let pdf = image_cache_pdf(
        "q 128 0 0 64 0 0 cm /A Do Q",
        "<< /XObject << /A 5 0 R >> >>",
        &[(&image, &data), ("<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1] /Length 5 >>", b"{ 0 }")],
    );
    let out = render_first_page(pdf);
    let w = out.width as usize;
    for y in 0..16 {
        for x in 0..32 {
            let (a, b) = (x % 16, (x / 16 + 2 * y) % 16);
            // The 64 pt image sits at the bottom of the 70 pt page.
            close(rgb_at(&out.rgba, w, 4 * x + 2, 6 + 4 * y + 2), [(255 - 17 * a) as u8, (17 * b) as u8, 0], (x, y));
        }
    }

    // DeviceGray at 2 bits, reversed: 31 pixels (62 bits, so each row ends mid-byte) by 6.
    let sample = |x: usize, y: usize| (x + y) % 4;
    let mut data = Vec::new();
    for y in 0..6 {
        let mut row = [0u8; 8];
        for x in 0..31 {
            row[x / 4] |= (sample(x, y) as u8) << (6 - 2 * (x % 4));
        }
        data.extend_from_slice(&row);
    }
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 31 /Height 6 /ColorSpace /DeviceGray /BitsPerComponent 2 /Decode [1 0] /Length {} >>",
        data.len()
    );
    let pdf = image_cache_pdf("q 124 0 0 60 0 0 cm /A Do Q", "<< /XObject << /A 5 0 R >> >>", &[(&image, &data)]);
    let out = render_first_page(pdf);
    let w = out.width as usize;
    for y in 0..6 {
        for x in 0..31 {
            // The 60 pt image at the bottom of the page: rows 10 pt high.
            close(rgb_at(&out.rgba, w, 4 * x + 2, 10 + 10 * y + 5), [(255 - 85 * sample(x, y)) as u8; 3], (x, y));
        }
    }

    // DeviceGray at 8 bits through the range [0.2 0.8] (so not drawn from the raw bytes):
    // 31 × 12 declared, data for 8 rows and the first 12 pixels of the 9th.
    let sample = |x: usize, y: usize| (x * 7 + y * 3) % 256;
    let mut data = Vec::new();
    for y in 0..9 {
        let row: Vec<u8> = (0..31).map(|x| sample(x, y) as u8).collect();
        data.extend_from_slice(if y < 8 { &row[..] } else { &row[..12] });
    }
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 31 /Height 12 /ColorSpace /DeviceGray /BitsPerComponent 8 /Decode [0.2 0.8] /Length {} >>",
        data.len()
    );
    let pdf = image_cache_pdf("q 124 0 0 60 0 0 cm /A Do Q", "<< /XObject << /A 5 0 R >> >>", &[(&image, &data)]);
    let out = render_first_page(pdf);
    let w = out.width as usize;
    for y in 0..9 {
        for x in 0..31 {
            // The rest of the 9th row is decoded zero (black), not sample 0 (0.2 under this range).
            let gray = if y < 8 || x < 12 { (51.0 + 0.6 * sample(x, y) as f64).round() as u8 } else { 0 };
            // The rows present keep the declared rows' height: 60 pt / 12.
            close(rgb_at(&out.rgba, w, 4 * x + 2, 10 + 5 * y + 2), [gray; 3], (x, y));
        }
    }
}

/// An alpha soft mask whose transparency group has no /CS (as Chrome writes gradient text)
/// must still mask. Regression test for the vendored hayro-interpret patch.
#[test]
fn soft_mask_without_group_colour_space_is_applied() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /ExtGState << /M 5 0 R >> >> >> endobj
4 0 obj << /Length 31 >> stream
/M gs 1 0 0 rg 0 0 100 100 re f
endstream endobj
5 0 obj << /Type /ExtGState /SMask << /Type /Mask /S /Alpha /G 6 0 R >> >> endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /I true >> /Length 20 >> stream
0 g 0 0 50 100 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut r = PageRenderer::new(Arc::new(pdf.to_vec()), RenderConfig::default());
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    assert_eq!(px(25, 50), vec![255, 0, 0, 255], "inside the mask");
    assert_eq!(px(75, 50), vec![255, 255, 255, 255], "outside the mask");
}

/// Issue #2128: PowerPoint fades a gradient fill (an axial shading pattern) through a soft
/// mask. vello_cpu 0.0.8 copies an opaque gradient straight over fully covered tiles,
/// skipping the mask, so the fade came out solid. Images get around that by declaring
/// transparency while a mask or blend mode is set; native gradients can't, so they are
/// sampled as a texture then.
#[test]
fn soft_mask_applies_to_a_shading_pattern_fill() {
    let content = "/Pattern cs /P0 scn /M gs 0 0 100 100 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /ExtGState << /M 5 0 R >> /Pattern << /P0 7 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /ExtGState /SMask << /Type /Mask /S /Alpha /G 6 0 R >> >> endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >> /Length 20 >> stream
0 g 0 0 50 100 re f
endstream endobj
7 0 obj << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [1 0 0] /N 1 >> >> >> endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    );
    let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    assert_eq!(px(25, 50), vec![255, 0, 0, 255], "inside the mask");
    assert_eq!(px(75, 50), vec![255, 255, 255, 255], "outside the mask");
}

/// Content after an inline image whose data holds `EI` is still read. This pins the property
/// but does **not** exercise the look-ahead gating added for #3636's review: accepting a false
/// `EI` truncates the image, while the text after the real one is read either way, and this
/// assertion passes with the gating removed. Showing the truncation needs valid ASCII85 data
/// that contains `EI`, which this fixture does not have.
#[test]
fn content_after_an_inline_image_holding_ei_is_still_read() {
    // An ASCII85 image whose data holds `EI\n`, then an `re` with three operands and twenty
    // `q`s -- enough steps to satisfy the look-ahead's counter if the bad `re` were skipped --
    // before the real `EI`. `AFTER` is drawn once the image is over.
    let stream = b"q 100 0 0 100 10 10 cm BI /W 4 /H 4 /CS /G /BPC 8 /F /A85 ID EI
20 10 10 re q q q q q q q q q q q q q q q q q q q q EI Q BT /F1 8 Tf 2 4 Td (AFTER) Tj ET"
        .to_vec();
    let mut pdf =
        b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 120 120] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >> endobj\n5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n"
            .to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", stream.len()).as_bytes());
    pdf.extend_from_slice(&stream);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");

    let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let text = renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() });
    assert!(text.error.is_none(), "{:?}", text.error);
    let page = text.text.expect("a text layer").plain_text();
    // The image ran to the real `EI`, so the text after it is the page's only text: the first
    // `EI` inside the data was not taken for the end.
    assert!(page.contains("AFTER"), "the content after the image was lost: {page:?}");
}
