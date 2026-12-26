use super::*;
use image::{GrayAlphaImage, Rgb, RgbImage, Rgba, RgbaImage};

const LIMIT: u64 = 1024 * 1024;

#[test]
fn public_encoders_and_draw_classification() {
    let rgb = DynamicImage::ImageRgb8(RgbImage::from_pixel(7, 5, Rgb([40, 100, 180])));
    for format in [ImageFormat::Png, ImageFormat::Gif, ImageFormat::WebP, ImageFormat::Bmp, ImageFormat::Tiff, ImageFormat::Jpeg] {
        let data = encode_format(&rgb, format).unwrap();
        assert_eq!(guess_format(&data), Some(format));
        assert_eq!(dimensions(&data), Some((7, 5)));
        assert_eq!(decode_memory(&data).unwrap().width(), 7);
        assert_eq!(check_for_drawing(&data, 7), Ok(()));
        assert_eq!(check_for_drawing(&data, 6), Err(DrawFailure::Undecodable));
    }
    assert!(encode_jpeg(&[0; 4], 1, 1, 100).is_err());
    let png = encode_png(&rgb).unwrap();
    assert_eq!(check_for_drawing(&png[..33], 7), Err(DrawFailure::Undecodable));
    for data in [&b""[..], b"not an image", b"\x89PNG"] {
        assert_eq!(check_for_drawing(data, 7), Err(DrawFailure::UnsupportedFormat));
    }
    assert_eq!(DrawFailure::Undecodable.label(), "undecodable");
}

fn png_part(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
    chunk.extend(kind);
    chunk.extend(data);
    let crc = chunk[4..]
        .iter()
        .fold(u32::MAX, |state, &byte| (0..8).fold(state ^ u32::from(byte), |word, _| (word >> 1) ^ (0u32.wrapping_sub(word & 1) & 0xedb8_8320)));
    chunk.extend((!crc).to_be_bytes());
    chunk
}

fn png_samples(width: u32, height: u32, depth: u8, model: u8) -> Vec<u8> {
    let mut ihdr = Vec::new();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([depth, model, 0, 0, 0]);
    [b"\x89PNG\r\n\x1a\n".as_slice(), &png_part(b"IHDR", &ihdr)].concat()
}

#[test]
fn png_measurement_ignores_decompression_and_checks_pixel_model() {
    for (model, depths, channels) in
        [(0, &[1, 2, 4, 8, 16][..], 1), (2, &[8, 16][..], 3), (3, &[1, 2, 4, 8][..], 3), (4, &[8, 16][..], 2), (6, &[8, 16][..], 4)]
    {
        for &depth in depths {
            for (transparent, bad_icc) in [(false, false), (true, false), (false, true), (true, true)] {
                let mut prefix = png_samples(9, 11, depth, model);
                if transparent {
                    prefix.extend(png_part(b"tRNS", &[0; 6]));
                }
                if bad_icc {
                    prefix.extend(png_part(b"iCCP", b"profile\0\0bad compressed data"));
                }
                assert_eq!(dimensions(&prefix), None);
                prefix.extend(png_part(b"IDAT", b"bad compressed pixels"));
                let expected_alpha = transparent || matches!(model, 4 | 6);
                let stored = (channels + u64::from(transparent && matches!(model, 0 | 2 | 3))) * if depth == 16 { 2 } else { 1 };
                let measure = probe(&prefix).unwrap();
                assert_eq!(dimensions(&prefix), Some((9, 11)));
                assert_eq!(header_has_alpha(&prefix), expected_alpha);
                assert_eq!(measure.has_alpha(), expected_alpha);
                assert_eq!(measure.peak_bytes(), 99 * (stored + 4).max(8));
                assert!(measure.decode(LIMIT).is_err());
            }
        }
    }

    for (w, h, bits, color) in
        [(0, 1, 8, 2), (1, 0, 8, 6), (1 << 31, 1, 8, 2), (1, u32::MAX, 8, 2), (1, 1, 3, 2), (1, 1, 16, 3), (1, 1, 4, 6), (1, 1, 8, 5)]
    {
        let mut bytes = png_samples(w, h, bits, color);
        bytes.extend(png_part(b"IDAT", &[]));
        assert!(matches!(probe(&bytes), Err(Refusal::Broken(_))));
        assert_eq!(dimensions(&bytes), None);
    }
    let mut bytes = png_samples(11, 9, 8, 2);
    let extra = png_part(b"tEXt", &[]);
    for _ in 0..70_000 {
        bytes.extend_from_slice(&extra);
    }
    bytes.extend(png_part(b"IDAT", &[]));
    assert!(probe(&bytes).is_err());
}

#[test]
fn png_peak_is_checked_before_pixel_decode() {
    let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(11, 13, Rgba([1, 9, 200, 43])));
    let bytes = encode_png(&image).unwrap();
    let measure = probe(&bytes).unwrap();
    assert_eq!(measure.peak_bytes(), 11 * 13 * 8);
    assert!(measure.fits(measure.peak_bytes()));
    assert_eq!(measure.decode(measure.peak_bytes() - 1).unwrap_err(), Refusal::TooLarge { width: 11, height: 13 });
    assert_eq!(measure.decode(LIMIT).unwrap().into_rgba8().get_pixel(7, 7).0, [1, 9, 200, 43]);
    assert_eq!(peak_bytes(11, 13, 8, 0), Some(11 * 13 * 12));
    assert_eq!(peak_bytes(u32::MAX, u32::MAX, 8, 0), None);

    let mut huge = png_samples(52_000, 58_000, 8, 6);
    huge.extend(png_part(b"IDAT", &[]));
    assert_eq!(decode(&huge, crate::MAX_DECODED_BYTES).unwrap_err(), Refusal::TooLarge { width: 52_000, height: 58_000 });

    let rgb = encode_png(&DynamicImage::ImageRgb8(RgbImage::new(2, 2))).unwrap();
    let trns = [rgb[..33].to_vec(), png_part(b"tRNS", &[0; 6]), rgb[33..].to_vec()].concat();
    assert_eq!(decode(&trns, LIMIT).unwrap().into_rgba8().get_pixel(0, 0).0[3], 0);
    assert!(header_has_alpha(&encode_png(&DynamicImage::ImageLumaA8(GrayAlphaImage::new(3, 4))).unwrap()));
}

fn jpeg_segment(dest: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    dest.extend([0xff, marker]);
    dest.extend((payload.len() as u16 + 2).to_be_bytes());
    dest.extend(payload);
}

fn jpeg_frame(w: u16, h: u16, sof: u8, factors: &[u8], scan: Option<u8>) -> Vec<u8> {
    let mut jpeg = vec![0xff, 0xd8];
    jpeg_segment(&mut jpeg, 0xe1, b"metadata");
    let mut frame = vec![8];
    frame.extend(h.to_be_bytes());
    frame.extend(w.to_be_bytes());
    frame.push(factors.len() as u8);
    for (component, factor) in factors.iter().enumerate() {
        frame.extend([component as u8 + 1, *factor, 0]);
    }
    jpeg_segment(&mut jpeg, sof, &frame);
    if let Some(count) = scan {
        let mut scan = vec![count];
        for c in 1..=count {
            scan.extend([c, 0]);
        }
        scan.extend([0, 63, 0]);
        jpeg_segment(&mut jpeg, 0xda, &scan);
    }
    jpeg.extend([0xff, 0xd9]);
    jpeg
}

#[test]
fn jpeg_memory_matches_the_mcu_layout_and_first_scan() {
    for (sof, sampling, scan, expected) in [
        (0xc0, &[0x11; 3][..], Some(3), 0),
        (0xc0, &[0x11; 3][..], Some(1), 2 * 64 * 3 * 9),
        (0xc1, &[0x22, 0x11, 0x11][..], Some(2), 2 * 64 * 6 * 4),
        (0xc2, &[0x22, 0x11, 0x11][..], Some(3), 2 * 64 * 6 * 4),
        (0xc2, &[0xff; 3][..], None, 2 * 64 * 225 * 3),
        (0xc2, &[0, 0, 0][..], None, 2 * 64 * 3 * 9),
    ] {
        let source = jpeg_frame(17, 17, sof, sampling, scan);
        assert_eq!(headers::jpeg_markers(&source).1, expected, "SOF {sof:#x}, factors {sampling:?}");
    }
    for sof in [0xc2, 0xc6, 0xca, 0xce] {
        assert_eq!(headers::jpeg_markers(&jpeg_frame(1, 16, sof, &[0x22, 0x11, 0x11], None)).1, 6 * 128);
    }
    for (source, peak) in
        [(jpeg_frame(2048, 2048, 0xc2, &[0x11; 3], Some(2)), 2048 * 2048 * 9), (jpeg_frame(8000, 8000, 0xc0, &[0x11; 3], Some(1)), 8000 * 8000 * 9)]
    {
        let measured = probe(&source).unwrap();
        assert_eq!(measured.peak_bytes(), peak);
        assert!(!measured.fits(peak - 1));
    }
    let complete = jpeg_frame(635, 761, 0xc2, &[0x22, 0x11, 0x11], Some(1));
    let lower_bound = 40 * 48 * 128 * 6;
    for len in 0..=complete.len() {
        if dimensions(&complete[..len]).is_some() {
            assert!(headers::jpeg_markers(&complete[..len]).1 >= lower_bound);
        }
    }
}

#[test]
fn jpeg_cmyk_colors_and_budget_preserve_progressive_and_untagged_cases() {
    for (tagged, kind) in [(true, jpeg_encoder::ColorType::Cmyk), (true, jpeg_encoder::ColorType::CmykAsYcck), (false, jpeg_encoder::ColorType::Cmyk)]
    {
        let inputs = if tagged { [255, 0, 0, 0] } else { [0, 255, 255, 255] };
        let mut bytes = save_jpeg(&inputs.repeat(145 * 123), 145, 123, 100, kind).unwrap();
        if !tagged {
            let at = bytes.windows(9).position(|part| part.starts_with(&[0xff, 0xee]) && part.ends_with(b"Adobe")).unwrap();
            let n = u16::from_be_bytes(bytes[at + 2..at + 4].try_into().unwrap());
            bytes.drain(at..at + 2 + usize::from(n));
        }
        let picture = probe(&bytes).unwrap();
        assert!(picture.peak_bytes() > 145 * 123 * 8);
        let pixels = picture.decode(picture.peak_bytes()).unwrap().into_rgba8();
        for (x, y) in [(0, 0), (144, 122)] {
            let [r, g, b, a] = pixels.get_pixel(x, y).0;
            assert!(r < 18 && g > 238 && b > 238 && a == 255, "{r}, {g}, {b}, {a}");
        }
    }
    let source = jpeg_frame(1984, 1280, 0xc2, &[0x11; 4], Some(2));
    let peer_buffer = cmyk_conversion_bytes(1984, 1280).unwrap();
    let view = probe(&source).unwrap();
    assert_eq!(view.peak_bytes(), peer_buffer + 1984 * 1280 * 8);
    assert!(matches!(view.decode(peer_buffer), Err(Refusal::TooLarge { .. })));

    let source = jpeg_frame(8192, 8192, 0xc0, &[0x11; 4], Some(4));
    let view = probe(&source).unwrap();
    assert_eq!(dimensions(&source), Some((8192, 8192)));
    assert!(!view.fits(u64::MAX));
    assert!(matches!(decode_for_drawing(&source, u64::MAX, u32::MAX), Err(Refusal::TooLarge { .. })));
}

fn tiff_file(photo: u16, width: u32, samples: u16, bits: u16, compression: u16, pixels: &[u8], colors: &[u16]) -> Vec<u8> {
    let n = 9 + u16::from(!colors.is_empty());
    let ifd_end = u32::from(n) * 12 + 14;
    let extra = if samples > 2 { u32::from(samples) * 2 } else { 0 };
    let bits_value = match samples {
        1 => u32::from(bits),
        2 => u32::from(bits) * 65_537,
        _ => ifd_end,
    };
    let map_at = ifd_end + extra;
    let data_at = map_at + 2 * colors.len() as u32;
    let mut contents = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
    contents.extend(n.to_le_bytes());
    let tags = [
        (256u16, 4u16, 1u32, width),
        (257, 4, 1, 1),
        (258, 3, u32::from(samples), bits_value),
        (259, 3, 1, u32::from(compression)),
        (262, 3, 1, u32::from(photo)),
        (273, 4, 1, data_at),
        (277, 3, 1, u32::from(samples)),
        (278, 4, 1, 1),
        (279, 4, 1, pixels.len() as u32),
    ];
    for (id, kind, n, value) in tags.into_iter().chain((!colors.is_empty()).then_some((320, 3, colors.len() as u32, map_at))) {
        contents.extend(id.to_le_bytes());
        contents.extend(kind.to_le_bytes());
        contents.extend(n.to_le_bytes());
        contents.extend(value.to_le_bytes());
    }
    contents.extend([0; 4]);
    if extra != 0 {
        contents.extend(std::iter::repeat_n(bits.to_le_bytes(), usize::from(samples)).flatten());
    }
    contents.extend(colors.iter().flat_map(|v| v.to_le_bytes()));
    contents.extend(pixels);
    contents
}

#[test]
fn tiff_uses_only_verified_first_image_compression() {
    for disallowed in [6, 7, 50000] {
        let bytes = tiff_file(2, 1, 3, 8, disallowed, &[0; 3], &[]);
        assert!(matches!(probe(&bytes), Err(Refusal::Unsupported(_))));
    }
    let mut duplicate = tiff_file(2, 1, 3, 8, 1, &[0; 3], &[]);
    duplicate[10 + 4 * 12..12 + 4 * 12].copy_from_slice(&259u16.to_le_bytes());
    assert!(matches!(probe(&duplicate), Err(Refusal::Unsupported(_))));
    let big_endian = b"MM\0*\0\0\0\x08\0\x01\x01\x03\0\x03\0\0\0\x01\0\x07\0\0";
    assert_eq!(tiff_compression(big_endian), Some(7));
    assert_eq!(tiff_compression(&big_endian[..12]), None);
}

#[test]
fn tiff_pixel_layouts_follow_the_photometric_tag() {
    for (photo, samples, bits, source, output, color) in [
        (0, 2, 8, vec![17, 101], [238, 238, 238, 101], image::ColorType::La8),
        (1, 3, 8, vec![27, 83, 190], [27, 27, 27, 255], image::ColorType::L8),
        (1, 1, 32, 0x8000_0000u32.to_le_bytes().to_vec(), [128, 128, 128, 255], image::ColorType::Rgba8),
        (5, 5, 8, vec![10, 120, 220, 33, 101], [213, 118, 30, 101], image::ColorType::Rgba8),
        (8, 4, 8, vec![110, 0, 0, 99], [102, 102, 102, 99], image::ColorType::Rgba8),
        (9, 3, 8, vec![110, 128, 128], [102, 102, 102, 255], image::ColorType::Rgba8),
    ] {
        let bytes = tiff_file(photo, 1, samples, bits, 1, &source, &[]);
        let decoded = decode(&bytes, LIMIT).unwrap();
        assert_eq!(decoded.color(), color);
        assert_eq!(decoded.into_rgba8().get_pixel(0, 0).0, output);
    }
    let indexed = tiff_file(3, 2, 1, 1, 1, &[0x40], &[0, 65_535, 0, 10_280, 0, 0]);
    assert_eq!(decode(&indexed, LIMIT).unwrap().into_rgb8().as_raw(), &[0, 0, 0, 255, 40, 0]);
    let fax = tiff_file(0, 8, 1, 1, 4, &[0x80, 0x08, 0, 0x80], &[]);
    assert_eq!(decode(&fax, LIMIT).unwrap().into_luma8().as_raw(), &[255; 8]);

    for compression in [
        tiff::encoder::Compression::Lzw,
        tiff::encoder::Compression::Deflate(tiff::encoder::DeflateLevel::Fast),
        tiff::encoder::Compression::Packbits,
    ] {
        let mut dest = Cursor::new(Vec::new());
        tiff::encoder::TiffEncoder::new(&mut dest)
            .unwrap()
            .with_compression(compression)
            .write_image::<tiff::encoder::colortype::RGBA16>(2, 1, &[65535, 514, 0, 32768, 65535, 514, 0, 32768])
            .unwrap();
        let bytes = dest.into_inner();
        let picture = probe(&bytes).unwrap();
        assert_eq!(picture.peak_bytes(), 24);
        assert_eq!(picture.decode(LIMIT).unwrap().into_rgba8().get_pixel(1, 0).0, [255, 2, 0, 128]);
    }
}

fn clipboard_header(size: usize, width: i32, height: i32, bits: u16, compression: u32, alpha: bool) -> Vec<u8> {
    let mut data = vec![0; size];
    data[..4].copy_from_slice(&(size as u32).to_le_bytes());
    if size == 12 {
        data[4..6].copy_from_slice(&(width as u16).to_le_bytes());
        data[6..8].copy_from_slice(&(height as u16).to_le_bytes());
        data[8..10].copy_from_slice(&1u16.to_le_bytes());
        data[10..12].copy_from_slice(&bits.to_le_bytes());
    } else {
        data[4..8].copy_from_slice(&width.to_le_bytes());
        data[8..12].copy_from_slice(&height.to_le_bytes());
        data[12..14].copy_from_slice(&1u16.to_le_bytes());
        data[14..16].copy_from_slice(&bits.to_le_bytes());
        data[16..20].copy_from_slice(&compression.to_le_bytes());
        if size >= 52 {
            data[40..52].copy_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0]);
        }
        if size >= 56 && alpha {
            data[55] = 255;
        }
    }
    data
}

#[test]
fn clipboard_fields_preserve_alpha_and_pixel_start() {
    for (size, mode, alpha, duplicated) in [
        (52, 3, false, false),
        (56, 3, true, false),
        (108, 3, true, false),
        (124, 0, true, false),
        (124, 3, true, false),
        (124, 3, true, true),
        (124, 0, false, false),
    ] {
        let mut data = clipboard_header(size, 2, -1, 32, mode, alpha);
        if duplicated {
            let fields = data[40..52].to_vec();
            data.extend(fields);
        }
        data.extend([4, 15, 255, 108, 120, 50, 0, 255]);
        let view = probe_dib(data).unwrap();
        assert_eq!(view.has_alpha(), alpha);
        assert_eq!(view.decode(LIMIT).unwrap().into_rgba8().get_pixel(0, 0).0, [255, 15, 4, if alpha { 108 } else { 255 }]);
    }
    let mut equal = clipboard_header(124, 3, 2, 32, 3, true);
    let masks = equal[40..52].repeat(2);
    equal.extend(masks);
    assert_eq!(probe_dib(equal).unwrap().decode(LIMIT).unwrap().into_rgba8().get_pixel(0, 0).0, [255, 0, 0, 0]);

    let giant = clipboard_header(124, 60_000, 61_000, 32, 0, true);
    let view = probe_dib(giant).unwrap();
    assert_eq!((view.width, view.height), (60_000, 61_000));
    assert!(matches!(view.decode(LIMIT), Err(Refusal::TooLarge { .. })));
}

#[test]
fn clipboard_header_corpus_is_bounded_on_truncation_and_extremes() {
    fn check_prefix(data: &[u8]) {
        let Ok(view) = probe_dib(data.to_vec()) else { return };
        assert_eq!((view.width, view.height), (3, 2));
        assert_eq!(view.bytes.len(), data.len() + 14);
        if let Ok(image) = view.decode(2048) {
            assert_eq!((image.width(), image.height()), (3, 2));
        }
    }

    let variants = [1, 4, 8, 16, 24, 32]
        .into_iter()
        .flat_map(|depth| [0, 1, 2, 3, 6].into_iter().map(move |codec| (depth, codec)))
        .flat_map(|(depth, codec)| [false, true].map(|alpha| (depth, codec, alpha)));
    let mut tested = 0;
    for size in [12, 40, 52, 56, 64, 108, 124] {
        for (depth, codec, alpha) in variants.clone() {
            let mut bytes = clipboard_header(size, 3, 2, depth, codec, alpha);
            bytes.resize(size + 28, 0x55);
            let palette_counts: &[u32] = if size < 40 { &[0] } else { &[0, 2, 300, u32::MAX] };
            for used in palette_counts {
                if size >= 40 {
                    bytes[32..36].copy_from_slice(&used.to_le_bytes());
                }
                for len in 0..=bytes.len() {
                    check_prefix(&bytes[..len]);
                    tested += 1;
                }
            }
        }
    }
    assert!(tested > 100_000);
    for size in [0, 12, 20, 40, 52, 124, u32::MAX as usize] {
        for (w, h) in [(0, 0), (-1, 2), (i32::MAX, i32::MIN)] {
            let mut bytes = clipboard_header(124, w, h, 32, 3, true);
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            for end in 0..bytes.len() {
                let _ = dib::dimensions(&bytes[..end]);
            }
        }
    }
}

fn webp_riff(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
    let mut header = b"RIFF".to_vec();
    header.extend((12 + content.len() as u32).to_le_bytes());
    header.extend(b"WEBP");
    header.extend(kind);
    header.extend((content.len() as u32).to_le_bytes());
    header.extend(content);
    header
}

#[test]
fn webp_alpha_comes_from_the_extended_or_lossless_header() {
    for flags in [0, 0x10, 0x20, 0x30] {
        let data = webp_riff(b"VP8X", &[flags, 0, 0, 0, 5, 0, 0, 2, 0, 0]);
        assert_eq!(dimensions(&data), Some((6, 3)));
        assert_eq!(header_has_alpha(&data), flags & 0x10 != 0);
    }
    for used in [0, 0x10] {
        let data = webp_riff(b"VP8L", &[0x2f, 0, 0, 0, used]);
        assert_eq!(header_has_alpha(&data), used != 0);
        assert_eq!(dimensions(&data), Some((1, 1)));
    }
    let mut lossy = [0; 10];
    lossy[3..].copy_from_slice(&[0x9d, 1, 0x2a, 4, 0, 3, 0]);
    assert!(!header_has_alpha(&webp_riff(b"VP8 ", &lossy)));
    let native = DynamicImage::ImageRgba8(RgbaImage::from_pixel(2, 3, Rgba([4, 8, 255, 87])));
    let rgba = encode_format(&native, ImageFormat::WebP).unwrap();
    assert!(probe(&rgba).unwrap().has_alpha());
    assert_eq!(decode(&rgba, LIMIT).unwrap().into_rgba8().get_pixel(0, 0).0, [4, 8, 255, 87]);
    for bad in [&b""[..], b"RIFF", b"RIFF\0\0\0\0WEBPVP8L"] {
        assert!(!header_has_alpha(bad));
    }
}
