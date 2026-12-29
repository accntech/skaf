use super::*;

/// A Pattern space's underlying space is any other, named or by reference as well as a direct array
/// (ISO 32000-2 §8.7.3.3). It was skipped when it was a name or a reference, so an uncoloured tiling
/// pattern took its components as RGB: a CMYK cyan drew red, and a grey of 0.5 dark red. Each is
/// compared with the same colour painted without the pattern.
#[test]
fn an_uncoloured_pattern_uses_its_underlying_space_in_every_form() {
    let render = |space: &str, content: &str| -> [u8; 4] {
        let pattern = "0 0 10 10 re f";
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << /C {space} >> /Pattern << /P 5 0 R >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj << /Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length {} >> stream\n{pattern}\nendstream endobj\n\
                 6 0 obj /DeviceCMYK endobj\n\
                 7 0 obj /DeviceGray endobj\n\
                 8 0 obj [/Indexed /DeviceRGB 1 <00FF00FF0000>] endobj\n\
                 9 0 obj [/Pattern /DeviceCMYK] endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            content.len(),
            pattern.len()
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
    let fill = "0 0 200 200 re f";
    let cyan = render("/DeviceCMYK", &format!("/DeviceCMYK cs 1 0 0 0 sc {fill}"));
    let grey = render("/DeviceGray", &format!("/DeviceGray cs 0.5 sc {fill}"));
    let green = render("8 0 R", &format!("/C cs 0 sc {fill}"));
    assert_ne!(cyan[0], 255, "cyan has no red");
    for (space, colour, want) in [
        ("[/Pattern /DeviceCMYK]", "1 0 0 0", cyan),
        ("[/Pattern 6 0 R]", "1 0 0 0", cyan),
        ("9 0 R", "1 0 0 0", cyan),
        ("[/Pattern /DeviceGray]", ".5", grey),
        ("[/Pattern 7 0 R]", ".5", grey),
        ("[/Pattern 8 0 R]", "0", green),
        ("[/Pattern [/Indexed /DeviceRGB 1 <00FF00FF0000>]]", "0", green),
    ] {
        assert_eq!(render(space, &format!("/C cs {colour} /P scn {fill}")), want, "{space}");
    }
}

/// A colour space's parts can refer back to the space, now that a Pattern's underlying space is
/// followed as an Indexed space's base always was. A file made so ends as a space that can't be
/// read, and the page draws what it can.
#[test]
fn a_colour_space_that_refers_to_itself_ends() {
    let content = "1 0 0 rg 0 0 100 100 re f /C cs 0 sc 100 100 100 100 re f";
    for (space, objects) in [
        ("5 0 R", "5 0 obj [/Pattern 5 0 R] endobj"),
        ("5 0 R", "5 0 obj [/Pattern 6 0 R] endobj 6 0 obj [/Pattern 5 0 R] endobj"),
        ("5 0 R", "5 0 obj [/Pattern 6 0 R] endobj 6 0 obj [/Indexed 5 0 R 1 <0011>] endobj"),
        ("5 0 R", "5 0 obj [/Indexed 5 0 R 1 <0011>] endobj"),
    ] {
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << /C {space} >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 {objects}\n\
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
        assert!(page.error.is_none(), "{objects}: {:?}", page.error);
        let start = ((150 * page.width as usize) + 50) * 4;
        assert_eq!(page.rgba.get(start..start + 4), Some(&[255, 0, 0, 255][..]), "{objects}: what comes before it drew");
    }
}

/// A chain of colour spaces repeats no object, so what ends a cycle lets it through. Each way one
/// space names another ends, at a depth that leaves room on the stack, and the page draws what it
/// can.
#[test]
fn a_chain_of_colour_spaces_ends() {
    const LINKS: u32 = 20_000;
    let content = "1 0 0 rg 0 0 100 100 re f /C cs 0 sc 100 100 100 100 re f";
    let link: [(&str, &dyn Fn(u32) -> String); 5] = [
        ("[/Pattern 10 0 R]", &|next| format!("[/Pattern {next} 0 R]")),
        ("10 0 R", &|next| format!("[/Indexed {next} 0 R 1 <0011>]")),
        ("10 0 R", &|next| format!("[/Separation /A {next} 0 R 5 0 R]")),
        ("10 0 R", &|next| format!("[/DeviceN [/A] {next} 0 R 5 0 R]")),
        ("[/ICCBased 10 0 R]", &|next| format!("<< /N 1 /Alternate [/ICCBased {next} 0 R] /Length 1 >> stream\nx\nendstream")),
    ];
    for (space, link) in link {
        let objects: String = (0..LINKS).map(|i| format!("{} 0 obj {} endobj\n", 10 + i, link(11 + i))).collect();
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << /C {space} >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [1] >> endobj\n\
                 {objects}{} 0 obj /DeviceGray endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            content.len(),
            10 + LINKS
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
        assert!(page.error.is_none(), "{}: {:?}", link(11), page.error);
        let start = ((150 * page.width as usize) + 50) * 4;
        assert_eq!(page.rgba.get(start..start + 4), Some(&[255, 0, 0, 255][..]), "{}: what comes before it drew", link(11));
    }
}

/// A file nests colour spaces five levels at most, and the limit is well past that: 31 spaces over
/// a device space are read and draw their colour, and with one more the space isn't read.
#[test]
fn colour_spaces_are_read_to_the_limit_of_their_nesting() {
    let content = "/C cs 1 scn 0 0 200 200 re f";
    let green = |levels: u32| {
        let objects: String = (0..levels - 1).map(|i| format!("{} 0 obj [/Separation /A {} 0 R 5 0 R] endobj\n", 10 + i, 11 + i)).collect();
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << /C 10 0 R >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [1] >> endobj\n\
                 6 0 obj << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1 1 1] /C1 [0 1 0] >> endobj\n\
                 {objects}{} 0 obj [/Separation /A /DeviceRGB 6 0 R] endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            content.len(),
            10 + levels - 1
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
        assert!(page.error.is_none(), "{levels}: {:?}", page.error);
        page.rgba.get(..4) == Some(&[0, 255, 0, 255][..])
    };
    assert!(green(1), "a space on its own");
    assert!(green(5), "as deep as a legal file goes");
    assert!(green(31), "the deepest that is read");
    assert!(!green(32), "one past it");
}

/// A profile met at the limit can't read its alternate there, which says nothing of a read nearer
/// the top: the space kept from the first read isn't what the second gets.
#[test]
fn a_profile_read_at_the_limit_keeps_its_alternate_for_a_read_nearer_the_top() {
    let chain: String = (0..31).map(|i| format!("{} 0 obj [/Separation /A {} 0 R 5 0 R] endobj\n", 10 + i, 11 + i)).collect();
    let objects = format!(
        "{chain}41 0 obj [/ICCBased 7 0 R] endobj\n\
         7 0 obj << /N 1 /Alternate [/Separation /A /DeviceRGB 6 0 R] /Length 1 >> stream\nx\nendstream endobj\n"
    );
    let page = page_with_colour_spaces("/Deep 10 0 R /Near 41 0 R", &objects, "/Deep cs /Near cs 1 scn 0 0 200 200 re f");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(page.rgba.get(..4), Some(&[0, 255, 0, 255][..]));
}

/// A source wider than the filter's 2^20-pixel side cap is shrunk by nearest-neighbour rather
/// than refused and skipped (the default, `/Interpolate` omitted, is nearest).
#[test]
fn wide_non_interpolated_sources_draw_after_shrinking() {
    let data = "7f".repeat(1_100_000);
    let pdf = strip_image_pdf(1_100_000, "q 16 0 0 1 2 2 cm /Im0 Do Q\n", "DeviceGray", &data, None);
    let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (20, 4));
    let pixel = |x: usize| &page.rgba[(20 + x) * 4..][..4];
    assert_eq!(pixel(1), &[255, 255, 255, 255]);
    assert_eq!(pixel(3), &[127, 127, 127, 255], "source image was not dropped");
    assert_eq!(pixel(17), &[127, 127, 127, 255]);
    assert_eq!(pixel(19), &[255, 255, 255, 255]);
}

/// ISO 32000-2 Table 167: Invisible hides an annotation of a type that isn't standard and
/// nothing else; §12.5.6.14: a popup has no appearance of its own, so its `/AP` isn't painted.
#[test]
fn invisible_unknown_annotations_and_popups_paint_nothing() {
    let annots = [
        "/Subtype /MyCustomType /F 0",
        "/Subtype /MyCustomType /F 1",
        "/Subtype /MyCustomType /F 5",
        "/F 1",
        "/Subtype /Square /F 1",
        "/Subtype /Popup /F 4 /Open true",
    ];
    let mut pdf = String::from("%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n");
    pdf.push_str("2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n");
    let refs: Vec<String> = (0..annots.len()).map(|i| format!("{} 0 R", 10 + i)).collect();
    pdf.push_str(&format!("3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 50] /Annots [{}] >> endobj\n", refs.join(" ")));
    pdf.push_str("4 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 30 30] /Length 24 >> stream\n0 1 0 rg 0 0 30 30 re f\nendstream endobj\n");
    for (i, a) in annots.iter().enumerate() {
        let x = 10 + 50 * i;
        pdf.push_str(&format!("{} 0 obj << /Type /Annot {a} /Rect [{x} 10 {} 40] /AP << /N 4 0 R >> >> endobj\n", 10 + i, x + 30));
    }
    pdf.push_str("trailer << /Root 1 0 R >>\n%%EOF");
    let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    let px = |x: u32| p.rgba[((25 * p.width + x) * 4) as usize..][..4].to_vec();
    let (green, white) = (vec![0, 255, 0, 255], vec![255, 255, 255, 255]);
    assert_eq!(px(25), green, "an unknown type without Invisible is drawn");
    assert_eq!(px(75), white, "Invisible hides an unknown type");
    assert_eq!(px(125), white, "even with the Print flag");
    assert_eq!(px(175), white, "no Subtype is no standard type");
    assert_eq!(px(225), green, "Invisible means nothing for a standard type");
    assert_eq!(px(275), white, "a popup's appearance is not painted on the page");
}

/// From `cargo xtask fuzz`: a tiling pattern with no /Resources inherits the page's, where
/// its own name points back at it. It painted itself until the stack overflowed (vendored
/// hayro-interpret patch: `MAX_PAINT_NESTING`). Ordinary patterns must still paint.
#[test]
fn self_referencing_tiling_pattern_terminates() {
    let pdf = |pattern_body: &str| {
        format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Pattern << /P1 5 0 R >> >> >> endobj
4 0 obj << /Length 30 >> stream
/Pattern cs /P1 scn 0 0 40 40 re f
endstream endobj
5 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Length {} >> stream
{pattern_body}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            pattern_body.len()
        )
    };
    let render = |doc: String| {
        let mut r = PageRenderer::new(Arc::new(doc.into_bytes()), RenderConfig::default());
        r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() })
    };
    let looped = render(pdf("/Pattern cs /P1 scn 0 0 10 10 re f"));
    assert_eq!((looped.width, looped.height), (40, 40));
    let red = render(pdf("1 0 0 rg 0 0 10 10 re f"));
    assert!(red.error.is_none(), "{:?}", red.error);
    assert_eq!(&red.rgba[((20 * 40 + 20) * 4)..][..4], &[255, 0, 0, 255], "a normal tiling pattern still paints");
}

#[test]
fn tiling_pattern_form_cycles_are_bounded_and_finite_nesting_paints() {
    let cases = [
        ("self-cycle", "/Pattern cs /P1 scn 0 0 10 10 re f 0 0 1 rg 0 0 10 10 re f"),
        ("pattern-form-cycle", "/F Do 0 0 1 rg 0 0 10 10 re f"),
        ("finite-nesting", "/Pattern cs /P2 scn 0 0 10 10 re f"),
    ];
    let pattern_b = "0 0 1 rg 0 0 10 10 re f";
    let form = "/Pattern cs /P1 scn 0 0 10 10 re f";
    let page_content = "/Pattern cs /P1 scn 0 0 40 40 re f 1 0 0 rg 32 32 8 8 re f";
    for (case, pattern_a) in cases {
        let pdf = format!(
            "%PDF-1.7\n\
                 1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 40 40] >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Pattern << /P1 5 0 R /P2 6 0 R >> /XObject << /F 7 0 R >> >> >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{page_content}\nendstream endobj\n\
                 5 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << /Pattern << /P1 5 0 R /P2 6 0 R >> /XObject << /F 7 0 R >> >> /Length {} >> stream\n{pattern_a}\nendstream endobj\n\
                 6 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Length {} >> stream\n{pattern_b}\nendstream endobj\n\
                 7 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Length {} >> stream\n{form}\nendstream endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            page_content.len(),
            pattern_a.len(),
            pattern_b.len(),
            form.len()
        )
        .into_bytes();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
            let _ = tx.send(renderer.render(RenderRequest { page: 0, scale: 1.0, ..Default::default() }));
        });
        let page = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap_or_else(|_| panic!("{case}: render did not finish"));
        assert!(page.error.is_none(), "{case}: {:?}", page.error);
        assert_eq!((page.width, page.height), (40, 40), "{case}");
        let pixel = |x: u32, y: u32| {
            let offset = ((y * page.width + x) * 4) as usize;
            [page.rgba[offset], page.rgba[offset + 1], page.rgba[offset + 2], page.rgba[offset + 3]]
        };
        assert_eq!(pixel(1, 38), [0, 0, 255, 255], "{case}: nested pattern content paints");
        assert_eq!(pixel(35, 4), [255, 0, 0, 255], "{case}: page content after the pattern still paints");
    }
}

/// #3349: PowerPoint (PDFMaker) writes a picture fill as a tiling pattern drawn once, with
/// `/XStep 2147480100 /YStep 2147480100` and a matrix that flips y. Fitting such a step into
/// a cell pixmap shrank the picture below a pixel, so it vanished. The cell's `/BBox` is drawn
/// at full scale, once, filled or stroked: where it is it shows, and around it (left, right,
/// above, below) nothing repeats or smears.
#[test]
fn a_tiling_pattern_drawn_once_shows_its_cell() {
    let at = |px: &[u8], w: usize, x: usize, y: usize| px[(y * w + x) * 4..][..3].to_vec();
    let (blue, white) = (vec![0, 0, 255], vec![255, 255, 255]);
    // The cell at user x 10..20 and, flipped, y 10..20: device rows 20..30.
    let once = tiling_page(40, 40, "/Pattern cs /P1 scn 0 0 40 40 re f", "2147480100", "1 0 0 -1 10 20");
    assert_eq!(at(&once, 40, 15, 25), blue, "the cell");
    for (x, y, side) in [(5, 25, "left"), (25, 25, "right"), (15, 15, "above"), (15, 35, "below")] {
        assert_eq!(at(&once, 40, x, y), white, "nothing {side} of it");
    }
    // Stroked: a wide line across the cell shows it too.
    let stroked = tiling_page(40, 40, "/Pattern CS /P1 SCN 20 w 0 15 m 40 15 l S", "2147480100", "1 0 0 -1 10 20");
    assert_eq!(at(&stroked, 40, 15, 25), blue, "a stroke with the pattern");
    assert_eq!(at(&stroked, 40, 25, 25), white);
    // An ordinary step still tiles.
    let tiled = tiling_page(40, 40, "/Pattern cs /P1 scn 0 0 40 40 re f", "20", "1 0 0 1 0 0");
    assert_eq!(at(&tiled, 40, 25, 35), blue, "a step of 20 repeats the cell");
}

/// Review on #3184: a palette image whose indices are 1-bit samples (`ihdr` BPC 0, `Ssiz` 0)
/// and whose palette holds 8-bit colours. Its colours are decoded to 8 bits; rescaling them
/// to the indices' 1-bit precision kept only 0 or 255 per channel. Contributor-original:
/// one 1×1 tile with an empty packet, so its one sample is the 1-bit midpoint (index 1).
#[test]
fn a_jp2_palette_keeps_its_colours_whatever_the_index_precision() {
    let mut codestream = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0]; // SOC, SIZ (Lsiz 41), Rsiz.
    for value in [1_u32, 1, 0, 0, 1, 1, 0, 0] {
        codestream.extend_from_slice(&value.to_be_bytes());
    }
    codestream.extend_from_slice(&[0, 1, 0, 1, 1]); // One component: 1 bit, no subsampling.
    codestream.extend_from_slice(&[0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1]);
    codestream.extend_from_slice(&[0xff, 0x5c, 0, 4, 0x40, 0x40]);
    codestream.extend_from_slice(&[0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 15, 0, 1, 0xff, 0x93, 0]);
    codestream.extend_from_slice(&[0xff, 0xd9]);
    let jp2_box = |kind: &[u8], body: &[u8]| [&((8 + body.len()) as u32).to_be_bytes()[..], kind, body].concat();
    let ihdr = [&1_u32.to_be_bytes()[..], &1_u32.to_be_bytes(), &[0, 1, 0, 7, 0, 0]].concat();
    let colr = [&[1, 0, 0][..], &16_u32.to_be_bytes()].concat(); // sRGB
    // pclr: two entries, three 8-bit columns: red, then (64, 128, 192).
    let pclr = [0, 2, 3, 7, 7, 7, 255, 0, 0, 64, 128, 192];
    // cmap: channels 0..2 come from component 0 through palette columns 0..2.
    let cmap = [0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 2];
    let jp2 = [
        vec![0, 0, 0, 12, b'j', b'P', b' ', b' ', 0x0d, 0x0a, 0x87, 0x0a],
        jp2_box(b"ftyp", b"jp2 \0\0\0\0jp2 "),
        jp2_box(b"jp2h", &[jp2_box(b"ihdr", &ihdr), jp2_box(b"colr", &colr), jp2_box(b"pclr", &pclr), jp2_box(b"cmap", &cmap)].concat()),
        jp2_box(b"jp2c", &codestream),
    ]
    .concat();
    let content = "q 20 0 0 20 5 5 cm /Im1 Do Q";
    // No /ColorSpace (and no /BitsPerComponent): the JP2 header gives the colours, through its
    // palette (ISO 32000-2 §7.4.9). With an /Indexed space the image holds raw indices at
    // their own precision, so index 1 picks the space's entry 1, not entry 255.
    let lut = format!("FF00004080C0{}00FF00", "000000".repeat(253));
    for colour_space in [String::new(), format!("/ColorSpace [/Indexed /DeviceRGB 255 <{lut}>] ")] {
        let mut pdf = format!(
            "%PDF-1.7\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n\
4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 {colour_space}/Filter /JPXDecode /Length {} >> stream\n",
            content.len(),
            jp2.len()
        )
        .into_bytes();
        pdf.extend_from_slice(&jp2);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF");
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{:?}", page.error);
        let px = &page.rgba[((40 - 15) * 40 + 15) * 4..][..3];
        assert!(px.iter().zip([64u8, 128, 192]).all(|(a, b)| a.abs_diff(b) <= 2), "{colour_space:.30}: entry 1: {px:?}");
    }
}

/// From `cargo xtask fuzz`: an ExtGState `/D [[11] 0]` on a line that starts at x =
/// 92234775807 cut it into billions of dashes, and stroke expansion allocated more than
/// 5 GB. A tiny dash on an ordinary line does the same (`[0.000001] 0 d` on 20 pt passed
/// 10 GB), and so does a long pattern on many short subpaths, because every subpath restarts
/// it. Vendored hayro patch: a stroke whose dash pattern could cut it into more than
/// `MAX_DASHES_PER_STROKE` pieces is drawn solid.
#[test]
fn dash_patterns_that_cut_a_stroke_into_billions_of_pieces_render() {
    let red = [255, 0, 0, 255];
    // The fuzzed shape. A line that far out isn't drawn even undashed (its coordinates are
    // beyond the rasterizer's range), so this case only proves the page finishes and the
    // content after the stroke is drawn.
    let page = render_with_gs1("1 0 0 RG 4 w /GS1 gs 92234775807 20 m 30 20 l S 0 0 1 rg 0 0 4 4 re f", "<< /D [[11] 0] >>");
    assert_eq!(px40(&page, 1, 38), &[0, 0, 255, 255], "the square after the stroke is drawn");
    for (what, content, gs1) in [
        ("a tiny dash on an ordinary line", "1 0 0 RG 4 w [0.000001] 0 d 10 20 m 30 20 l S", "<< >>"),
        ("a tiny dash from an ExtGState", "1 0 0 RG 4 w /GS1 gs 10 20 m 30 20 l S", "<< /D [[0.000001] 0] >>"),
        (
            "a tiny dash under a shrinking matrix",
            "1 0 0 RG 0.0000001 0 0 0.0000001 0 0 cm 40000000 w [1] 0 d 100000000 200000000 m 300000000 200000000 l S",
            "<< >>",
        ),
    ] {
        let page = render_with_gs1(content, gs1);
        // Device row 20 is user y 20; the stroke covers x 10 to 30.
        for x in [12, 20, 28] {
            assert_eq!(px40(&page, x, 20), &red, "{what}: ({x}, 20) is drawn, solid");
        }
        assert_eq!(px40(&page, 35, 20), &[255, 255, 255, 255], "{what}: beyond the end of the line");
    }
    // A long pattern on many short subpaths: 9,999 tiny dashes, then a long one, restarted on
    // each of 10,000 subpaths 0.01 pt long, is 100 million pieces from a 300 KB stream.
    let mut many = String::from("1 0 0 RG 4 w [");
    many.push_str(&"0.000001 ".repeat(9_999));
    many.push_str("1000] 0 d ");
    many.push_str(&"10 20 m 10.01 20 l ".repeat(10_000));
    many.push_str("S 0 0 1 rg 0 0 4 4 re f");
    let page = render_with_gs1(&many, "<< >>");
    assert_eq!(px40(&page, 1, 38), &[0, 0, 255, 255], "a pattern restarted on many subpaths finishes");
    // A fine pattern below the cap still dashes: 200,000 pieces of 0.0001 pt cover about
    // half of each pixel, so the line is neither solid red nor missing.
    let page = render_with_gs1("1 0 0 RG 4 w [0.0001] 0 d 10 20 m 30 20 l S", "<< >>");
    let p = px40(&page, 20, 20);
    assert!(p[0] == 255 && (40..=215).contains(&p[1]), "a fine dash below the cap is drawn dashed: {p:?}");
    // An ordinary dash pattern still dashes: butt-capped 4 pt dashes from x 0.
    let page = render_with_gs1("1 0 0 RG 4 w [4 4] 0 d 0 20 m 40 20 l S", "<< >>");
    assert_eq!(px40(&page, 2, 20), &red, "inside the first dash");
    assert_eq!(px40(&page, 6, 20), &[255, 255, 255, 255], "inside the first gap");
    assert_eq!(px40(&page, 10, 20), &red, "inside the second dash");
}

/// From `cargo xtask fuzz` triage: a dash array whose entries sum to less than zero made
/// kurbo's search for the starting dash loop for ever (`[-1 -1] 0 d` never finished).
/// ISO 32000-2 §8.4.3.6 requires nonnegative entries. Vendored hayro patch: a pattern with a
/// negative entry, or a period that isn't positive, is drawn solid.
#[test]
fn invalid_dash_patterns_terminate_and_are_drawn_solid() {
    for (what, content, gs1) in [
        ("[-1 -1]", "1 0 0 RG 4 w [-1 -1] 0 d 10 20 m 30 20 l S", "<< >>"),
        ("[-1] with a phase", "1 0 0 RG 4 w [-1] 5 d 10 20 m 30 20 l S", "<< >>"),
        ("[-2 -3] from an ExtGState", "1 0 0 RG 4 w /GS1 gs 10 20 m 30 20 l S", "<< /D [[-2 -3] 0] >>"),
        ("[-1 3], a negative entry in a positive period", "1 0 0 RG 4 w [-1 3] 0 d 10 20 m 30 20 l S", "<< >>"),
    ] {
        let page = render_with_gs1(content, gs1);
        for x in [12, 20, 28] {
            assert_eq!(px40(&page, x, 20), &[255, 0, 0, 255], "{what}: ({x}, 20) is drawn, solid");
        }
    }
}

/// A five-point open polyline is not a rectangle. `path_as_rect` took any five-element path
/// whose points covered the four corners of its bounding box for that box, and a `MoveTo` with
/// four `LineTo` is five elements, so an open zigzag stroked with `S` was painted as its
/// bounding rectangle: the peak between its ends vanished and the open side came out closed.
#[test]
fn a_five_point_polyline_is_not_painted_as_its_bounding_box() {
    // The ends and the points beside them sit on the four corners of the bounding box; the
    // peak at (20, 20) lies between them and is on no corner.
    let content = b"0 0 0 RG 2 w 30 30 m 30 10 l 20 20 l 10 10 l 10 30 l S".to_vec();
    let pdf = one_page_pdf(&content, "");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("the polyline must render");
    assert!(page.error.is_none(), "{:?}", page.error);
    // Device y counts down the 40 pt page, so the two ends at y = 30 are on row 10.
    let dark = |x: u32, y: u32| {
        let offset = ((y * page.width + x) * 4) as usize;
        page.rgba[offset] < 128
    };
    assert!((17..=23).any(|x| (17..=23).any(|y| dark(x, y))), "the peak between the ends draws");
    assert!(!(14..=26).any(|x| dark(x, 10)), "the side the path leaves open stays open");
}

/// A rectangle still takes the rectangle route, written either way: `m l l l` and closed, or
/// `m l l l l` back to its first corner.
#[test]
fn a_rectangle_is_still_painted_as_a_rectangle() {
    for content in [&b"0 0 0 rg 10 10 m 30 10 l 30 30 l 10 30 l f"[..], &b"0 0 0 rg 10 10 m 30 10 l 30 30 l 10 30 l 10 10 l f"[..]] {
        let pdf = one_page_pdf(content, "");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
            let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false }));
        });
        let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("the rectangle must render");
        assert!(page.error.is_none(), "{:?}", page.error);
        let pixel = |x: u32, y: u32| {
            let offset = ((y * page.width + x) * 4) as usize;
            page.rgba[offset]
        };
        assert!(pixel(20, 20) < 128, "the rectangle is filled");
        assert_eq!(pixel(5, 5), 255, "and nothing outside it is");
    }
}

#[test]
fn form_cycles_are_bounded_and_finite_nesting_paints() {
    let cases = [
        ("self-cycle", "/A Do 0 0 1 rg 0 0 8 8 re f", "0 0 1 rg 0 0 8 8 re f"),
        ("two-form-cycle", "/B Do 0 0 1 rg 0 0 8 8 re f", "/A Do 0 0 1 rg 0 0 8 8 re f"),
        ("finite-nesting", "/B Do", "0 0 1 rg 0 0 8 8 re f"),
    ];
    let page_content = "/A Do 1 0 0 rg 32 32 8 8 re f";
    for (case, form_a, form_b) in cases {
        let pdf = format!(
            "%PDF-1.7\n\
                 1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 40 40] >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /A 5 0 R /B 6 0 R >> >> >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{page_content}\nendstream endobj\n\
                 5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 40 40] /Length {} >> stream\n{form_a}\nendstream endobj\n\
                 6 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 40 40] /Length {} >> stream\n{form_b}\nendstream endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            page_content.len(),
            form_a.len(),
            form_b.len()
        )
        .into_bytes();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
            let _ = tx.send(renderer.render(RenderRequest { page: 0, scale: 1.0, ..Default::default() }));
        });
        let page = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap_or_else(|_| panic!("{case}: render did not finish"));
        assert!(page.error.is_none(), "{case}: {:?}", page.error);
        assert_eq!((page.width, page.height), (40, 40), "{case}");
        let pixel = |x: u32, y: u32| {
            let offset = ((y * page.width + x) * 4) as usize;
            [page.rgba[offset], page.rgba[offset + 1], page.rgba[offset + 2], page.rgba[offset + 3]]
        };
        assert_eq!(pixel(3, 35), [0, 0, 255, 255], "{case}: nested form content paints");
        assert_eq!(pixel(35, 4), [255, 0, 0, 255], "{case}: page content after the form still paints");
    }
}

/// The page content budget counts what is held at once, not everything decoded: a form
/// with 2 MiB of content painted three hundred times (600 MiB in all) draws every time.
#[test]
fn content_painted_again_and_again_keeps_drawing() {
    let mut content = b"1 0 0 rg 0 0 4 4 re f ".to_vec();
    content.resize(2 << 20, b' ');
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    std::io::Write::write_all(&mut z, &content).unwrap();
    let form = z.finish().unwrap();
    let mut page_content = "/Fm0 Do ".repeat(299);
    page_content.push_str("q 1 0 0 1 30 30 cm /Fm0 Do Q");
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Fm0 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n{page_content}\nendstream endobj\n", page_content.len()).as_bytes());
    pdf.extend_from_slice(
        format!("5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 40 40] /Filter /FlateDecode /Length {} >> stream\n", form.len()).as_bytes(),
    );
    pdf.extend_from_slice(&form);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    // The last paint is at user (30, 30)–(34, 34): device row 40 - 32 = 8.
    assert_eq!(&page.rgba[((8 * 40 + 32) * 4)..][..4], &[255, 0, 0, 255], "the 300th paint is drawn");
}

/// A sampled function kept its samples in a hash map keyed by each point of its grid, built
/// again every time a shading using it was painted (vendored hayro-interpret patch 31).
/// InDesign pages paint 4096-sample gradient ramps dozens of times, and `bug1721218` in the
/// pdf.js corpus spent most of its 1.5 s hashing them. The samples are now one flat array
/// indexed by strides: this page paints a 2,097,152-sample ramp (the most a table may hold)
/// 30 times, which took 38 seconds through the hash map.
///
/// The build each paint does is timed against reading the function's samples, the part of it
/// no table can skip, not against a deadline: through the hash map it took about a hundred
/// times as long as the read, through the flat array about as long. A deadline can't tell
/// them apart on every machine: the hash map's 30 paints took 14 s on one desktop, the flat
/// array's over 10 s on a busy FreeBSD VM in CI. No counter does either (both read every
/// sample on every build), so the test compares two times taken on this thread, the fastest
/// of several rounds of each: a stall from other work (other tests, swapping) would have to
/// slow every build and spare a read to fail it.
#[test]
fn shadings_with_large_sampled_functions_paint_quickly() {
    use hayro::hayro_interpret::Function;
    use hayro_syntax::bit_reader::BitReader;
    use hayro_syntax::object::{FromBytes, Object};
    use std::time::{Duration, Instant};

    const SAMPLES: usize = 1 << 21;
    let samples = zlib_zeros(SAMPLES);
    let function =
        format!("<< /FunctionType 0 /Domain [0 1] /Range [0 1] /Size [{SAMPLES}] /BitsPerSample 8 /Filter /FlateDecode /Length {} >>", samples.len());
    // Black ramp on the left half, 30 times over; a red square after it.
    let content = "q 0 0 20 40 re W n /Sh0 sh Q\n".repeat(30) + "1 0 0 rg 36 36 4 4 re f";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n", content.len()).as_bytes());
    pdf.extend_from_slice(b"5 0 obj << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 40 0] /Function 6 0 R >> endobj\n");
    pdf.extend_from_slice(format!("6 0 obj {function} stream\n").as_bytes());
    pdf.extend_from_slice(&samples);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let page = render_first_page(pdf);
    assert_eq!(rgb_at(&page.rgba, 40, 5, 20), [0, 0, 0], "the ramp is drawn");
    assert_eq!(rgb_at(&page.rgba, 40, 30, 20), [255, 255, 255], "outside the clip");
    assert_eq!(rgb_at(&page.rgba, 40, 38, 2), [255, 0, 0], "the rest of the page draws");

    // What each paint does: build the function from its stream. Timed against reading the
    // stream's samples, the part of the build no table can skip.
    let mut bytes = format!("{function} stream\n").into_bytes();
    bytes.extend_from_slice(&samples);
    bytes.extend_from_slice(b"\nendstream");
    let object = Object::from_bytes(&bytes).expect("a stream object");
    let Object::Stream(stream) = &object else { panic!("the function is a stream") };
    let (mut build, mut read) = (Duration::MAX, Duration::MAX);
    for _ in 0..8 {
        let started = Instant::now();
        let function = Function::new(&object);
        assert!(function.is_some(), "a sampled function");
        drop(function);
        build = build.min(started.elapsed());

        let started = Instant::now();
        let decoded = stream.decoded().expect("the samples decode");
        let mut reader = BitReader::new(&decoded);
        let mut values = Vec::new();
        while values.len() < SAMPLES
            && let Some(value) = reader.read(8)
        {
            values.push(value);
        }
        assert_eq!(std::hint::black_box(&values).len(), SAMPLES);
        drop(values);
        read = read.min(started.elapsed());
    }
    assert!(
        build < read * 10,
        "building a {SAMPLES}-sample function took {build:?}, over ten times the {read:?} reading its samples takes (a hash map took a hundred times)"
    );
}

/// From `cargo xtask fuzz`: a mesh shading whose points lie far off the page (a 147-byte
/// Coons patch stream decoded onto ±40000) was sampled pixel by pixel over its whole
/// bounding box, up to 65536 × 65536 entries: a synthetic page passed 6 GB in six seconds.
/// Vendored hayro-interpret patch: mesh shadings are sampled only where they are drawn,
/// within eight visits per pixel of that area plus four per triangle in it.
#[test]
fn mesh_shadings_far_off_the_page_render() {
    let render = |shading: Vec<u8>| {
        let content = b"/Sh0 sh 1 0 0 rg 0 0 4 4 re f";
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(b"\nendstream endobj\n5 0 obj ");
        pdf.extend_from_slice(&shading);
        pdf.extend_from_slice(b" endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
            let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
        });
        let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("a mesh shading must not stall the renderer");
        assert!(page.error.is_none(), "{:?}", page.error);
        page
    };
    let stream = |dict: &str, data: &[u8]| {
        let mut s = format!("<< {dict} /Length {} >> stream\n", data.len()).into_bytes();
        s.extend_from_slice(data);
        s.extend_from_slice(b"\nendstream");
        s
    };
    // One Coons patch (flag, 12 points, 4 colours) with 8-bit coordinates around its square.
    let mut coons = vec![0u8];
    for p in [(0, 0), (0, 85), (0, 170), (0, 255), (85, 255), (170, 255), (255, 255), (255, 170), (255, 85), (255, 0), (170, 0), (85, 0)] {
        coons.extend_from_slice(&[p.0, p.1]);
    }
    coons.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0]);
    // A free-form triangle mesh: three vertices (flag, x, y, colour).
    let triangles = [0u8, 0, 0, 255, 0, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 0, 0, 255];
    let mesh = "/ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8";
    let far = "/Decode [-40000 40000 -40000 40000 0 1 0 1 0 1]";
    for (what, shading) in [
        ("a Coons patch", stream(&format!("/ShadingType 6 {mesh} {far}"), &coons)),
        ("a triangle mesh", stream(&format!("/ShadingType 4 {mesh} {far}"), &triangles)),
    ] {
        let page = render(shading);
        assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "{what} far off the page: the rest of the page draws");
    }
    // A patch on the page, and the part of the huge one that covers it, are still shaded:
    // the centre is neither white nor transparent.
    for (what, decode) in [("on the page", "[0 40 0 40 0 1 0 1 0 1]"), ("covering the page", "[-40000 40000 -40000 40000 0 1 0 1 0 1]")] {
        let page = render(stream(&format!("/ShadingType 6 {mesh} /Decode {decode}"), &coons));
        let centre = &page.rgba[((20 * 40 + 20) * 4)..][..4];
        assert!(centre != [255, 255, 255, 255] && centre[3] == 255, "a patch {what} is shaded: {centre:?}");
    }
    // A patch filling a 4 × 4 pt rectangle as a pattern is 722 triangles of a fraction of a
    // pixel each: far more visits than its 16 pixels give, which the per-triangle allowance
    // covers. The rectangle's middle is shaded.
    let content = b"/Pattern cs /P0 scn 10 10 4 4 re f";
    let shading = stream(&format!("/ShadingType 6 {mesh} /Decode [10 14 10 14 0 1 0 1 0 1]"), &coons);
    let mut pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> >> >> endobj
".to_vec();
    pdf.extend_from_slice(
        format!(
            "4 0 obj << /Length {} >> stream
",
            content.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(content);
    pdf.extend_from_slice(
        b"
endstream endobj
5 0 obj ",
    );
    pdf.extend_from_slice(&shading);
    pdf.extend_from_slice(
        b" endobj
trailer << /Root 1 0 R >>
%%EOF
",
    );
    let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    let middle = &page.rgba[((28 * 40 + 12) * 4)..][..4];
    assert!(middle != [255, 255, 255, 255] && middle[3] == 255, "a small patch is shaded: {middle:?}");
}

/// Coons and tensor-product patches put each corner's colour at its corner and blend them
/// in between. Patch 33 interpolates each point of a patch's 20 × 20 triangle grid once
/// instead of once per cell touching it, and moves vertices instead of copying them; these
/// colours (taken before that change) pin that every vertex still gets its own point's colour.
#[test]
fn patch_meshes_keep_their_corner_colours() {
    // Points on a 4 × 4 grid over the 40 pt page, in stream order: the 12 boundary points
    // (both patch types), then a tensor patch's four interior ones.
    let grid = |x: u8, y: u8| [x * 85, y * 85];
    let boundary = [(0, 0), (0, 1), (0, 2), (0, 3), (1, 3), (2, 3), (3, 3), (3, 2), (3, 1), (3, 0), (2, 0), (1, 0)];
    let interior = [(1, 1), (1, 2), (2, 2), (2, 1)];
    let colours = [255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
    let patch = |points: &[(u8, u8)]| {
        let mut data = vec![0u8];
        data.extend(points.iter().flat_map(|(x, y)| grid(*x, *y)));
        data.extend_from_slice(&colours);
        data
    };
    let render = |shading_type: u8, data: Vec<u8>| {
        let content = b"/Sh0 sh";
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(format!("\nendstream endobj\n5 0 obj << /ShadingType {shading_type} /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 40 0 40 0 1 0 1 0 1] /Length {} >> stream\n", data.len()).as_bytes());
        pdf.extend_from_slice(&data);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        render_first_page(pdf)
    };
    let coons = render(6, patch(&boundary));
    let tensor = render(7, patch(&[&boundary[..], &interior[..]].concat()));
    // Near each corner (top-left, bottom-left, bottom-right, top-right in the raster), the
    // centre, and a point between them.
    let want = [
        ((5, 5), [32, 199, 28]),
        ((5, 34), [217, 61, 5]),
        ((34, 34), [217, 190, 32]),
        ((34, 5), [32, 61, 190]),
        ((20, 20), [127, 128, 64]),
        ((12, 27), [172, 110, 25]),
    ];
    for (what, page) in [("Coons", &coons), ("tensor", &tensor)] {
        for ((x, y), colour) in want {
            let got = rgb_at(&page.rgba, 40, x, y);
            assert!(got.iter().zip(colour).all(|(g, w)| g.abs_diff(w) <= 1), "{what} patch at ({x}, {y}): got {got:?}, want {colour:?}");
        }
    }
}

/// A rainbow of tensor-product patches (two quarter rings per band) painted as a pattern
/// through a rectangle that is just the rainbow's box. Every patch is 722 triangles, and
/// across a narrow curved band they are thin and lie at every angle, so their boxes hold
/// many times their area: walking those boxes spent the visit budget (eight per pixel of the
/// rectangle, four per triangle) before the last patches, and the inner bands were left white
/// (through the page-sized rectangle, or with `sh`, the same mesh drew whole). The sampler
/// now walks only the columns of each row a triangle can reach. Vendored hayro-interpret
/// patch 99.
#[test]
fn thin_patches_of_a_mesh_in_a_tight_path_are_all_painted() {
    const K: f64 = 0.5523; // a quarter circle's Bézier handles, as a fraction of the radius
    const BANDS: [[u8; 3]; 6] = [[255, 0, 0], [255, 128, 0], [255, 255, 0], [0, 200, 0], [0, 0, 255], [128, 0, 255]];
    // The stream order of a tensor patch's points (column i, row j), ISO 32000-2 8.7.4.5.8.
    const ORDER: [(usize, usize); 16] =
        [(0, 0), (0, 1), (0, 2), (0, 3), (1, 3), (2, 3), (3, 3), (3, 2), (3, 1), (3, 0), (2, 0), (1, 0), (1, 1), (1, 2), (2, 2), (2, 1)];
    // Bands 20/6 pt wide from radius 50 inwards, centred on (100, 100) by the pattern matrix;
    // 16-bit coordinates decoded onto -64..64.
    let width = 20.0 / BANDS.len() as f64;
    let mut data = Vec::new();
    for (band, colour) in BANDS.iter().enumerate() {
        let (outer, inner) = (50.0 - band as f64 * width, 50.0 - (band + 1) as f64 * width);
        for side in [1.0, -1.0] {
            data.push(0u8);
            for (i, j) in ORDER {
                let rho = inner + (outer - inner) * j as f64 / 3.0;
                let (x, y) = [(side * rho, 0.0), (side * rho, K * rho), (side * K * rho, rho), (0.0, rho)][i];
                for v in [x, y] {
                    data.extend_from_slice(&(((v + 64.0) / 128.0 * 65535.0).round() as u16).to_be_bytes());
                }
            }
            for _ in 0..4 {
                data.extend_from_slice(colour);
            }
        }
    }
    let render = |rect: &str| {
        let content = format!("/Pattern cs /P0 scn {rect} re f");
        let mut pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Pattern << /P0 6 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
6 0 obj << /Type /Pattern /PatternType 2 /Shading 5 0 R /Matrix [1 0 0 1 100 100] >> endobj
5 0 obj << /ShadingType 7 /ColorSpace /DeviceRGB /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [-64 64 -64 64 0 1 0 1 0 1] /Length {} >> stream
",
            content.len(),
            data.len()
        )
        .into_bytes();
        pdf.extend_from_slice(&data);
        pdf.extend_from_slice(
            b"
endstream endobj
trailer << /Root 1 0 R >>
%%EOF
",
        );
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.5, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{:?}", page.error);
        assert_eq!((page.width, page.height), (300, 300));
        page
    };
    // At 45° on either side, the middle of the outer and of the inner band, in device pixels
    // (scale 1.5, y down).
    let at = |rho: f64, side: f64| {
        let d = rho * std::f64::consts::FRAC_1_SQRT_2;
        (((100.0 + side * d) * 1.5) as usize, ((100.0 - d) * 1.5) as usize)
    };
    for (what, rect) in [("the rainbow's box", "50 100 100 50"), ("the page", "0 0 200 200")] {
        let page = render(rect);
        for (band, rho) in [(0, 50.0 - width / 2.0), (BANDS.len() - 1, 30.0 + width / 2.0)] {
            for side in [1.0, -1.0] {
                let (x, y) = at(rho, side);
                let got = rgb_at(&page.rgba, 300, x, y);
                let want = BANDS[band];
                assert!(
                    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 8),
                    "through {what}, band {band} at ({x}, {y}): got {got:?}, want {want:?}"
                );
            }
        }
    }
}

/// A pixel whose corner is inside one triangle and whose centre is inside its neighbour
/// takes the colour at its corner, whichever triangle comes first (patch 36): the
/// centre-coverage pass only fills pixels no triangle has given a colour yet. Here the
/// shared diagonal lies at x + y = 50.25 in device space, so pixel (20, 30) has its corner
/// in the red triangle and its centre in the blue one.
#[test]
fn a_shared_edge_pixel_keeps_the_colour_at_its_corner() {
    let vertex = |x: u8, y: u8, rgb: [u8; 3]| [0, x, y, rgb[0], rgb[1], rgb[2]];
    let (lo, hi) = (10, 40);
    let (red, blue) = ([255, 0, 0], [0, 0, 255]);
    // In PDF space the red triangle is the square's upper left half, the blue one the lower
    // right; `cm` moves both down a quarter point.
    let red_triangle = [(lo, lo, red), (hi, hi, red), (lo, hi, red)];
    let blue_triangle = [(lo, lo, blue), (hi, lo, blue), (hi, hi, blue)];
    for (label, order) in [("red first", [red_triangle, blue_triangle]), ("blue first", [blue_triangle, red_triangle])] {
        let mut data = Vec::new();
        for triangle in order {
            for (x, y, rgb) in triangle {
                data.extend(vertex(x, y, rgb));
            }
        }
        let content = b"1 0 0 1 0 -0.25 cm /Sh0 sh";
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(format!("\nendstream endobj\n5 0 obj << /ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Length {} >> stream\n", data.len()).as_bytes());
        pdf.extend_from_slice(&data);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{label}: {:?}", page.error);
        let pixel = |x: usize, y: usize| page.rgba[(y * 50 + x) * 4..][..4].to_vec();
        assert_eq!(pixel(20, 30), [255, 0, 0, 255], "{label}: the corner of pixel (20, 30) is in the red triangle");
        // Controls: wholly inside one triangle or the other.
        assert_eq!(pixel(15, 20), [255, 0, 0, 255], "{label}");
        assert_eq!(pixel(35, 30), [0, 0, 255, 255], "{label}");
    }
}

/// Review of the mesh-shading patch: every patch was cut into 722 triangles before anything
/// limited them (about 150 KB per patch), and a lattice mesh with `/VerticesPerRow 0` pushed
/// empty rows for ever. Vendored hayro-interpret patch: patches are triangulated one at a
/// time, meshes hold at most `MAX_MESH_PATCHES` patches and `MAX_MESH_TRIANGLES` triangles,
/// and a lattice needs two vertices per row.
#[test]
fn mesh_shadings_with_many_patches_or_no_rows_finish() {
    let render = |shading: Vec<u8>| {
        let content = b"/Sh0 sh 1 0 0 rg 0 0 4 4 re f";
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(b"\nendstream endobj\n5 0 obj ");
        pdf.extend_from_slice(&shading);
        pdf.extend_from_slice(b" endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
            let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
        });
        let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("a mesh shading must not stall the renderer");
        assert!(page.error.is_none(), "{:?}", page.error);
        assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the rest of the page draws");
    };
    let stream = |dict: &str, data: &[u8]| {
        let mut s = format!("<< {dict} /Length {} >> stream\n", data.len()).into_bytes();
        s.extend_from_slice(data);
        s.extend_from_slice(b"\nendstream");
        s
    };
    let mesh = "/ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8";
    // Forty thousand Coons patches beside the page: 6 GB of triangles if collected first.
    let mut coons = vec![0u8];
    for p in [(0, 0), (0, 85), (0, 170), (0, 255), (85, 255), (170, 255), (255, 255), (255, 170), (255, 85), (255, 0), (170, 0), (85, 0)] {
        coons.extend_from_slice(&[p.0, p.1]);
    }
    coons.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0]);
    render(stream(&format!("/ShadingType 6 {mesh} /BitsPerFlag 8 /Decode [100 140 100 140 0 1 0 1 0 1]"), &coons.repeat(40_000)));
    // A lattice with no vertices per row.
    render(stream(&format!("/ShadingType 5 {mesh} /VerticesPerRow 0 /Decode [0 40 0 40 0 1 0 1 0 1]"), &[0u8; 64]));
}

/// Averaging straight colours would tint an opaque sample with the colour of a transparent
/// neighbour: white beside transparent black, shrunk to one pixel, came out gray over the white
/// page. Premultiplied, the transparent sample adds nothing but its transparency.
#[test]
fn non_interpolated_minification_does_not_bleed_transparent_colour() {
    let page = draw_minified_image("DeviceGray", (2, 1), None, &[255, 0], Some(&[255, 0]), (1, 1));
    assert_eq!(page.rgba.as_chunks::<4>().0.to_vec(), vec![[255, 255, 255, 255]]);
}

/// A coloured tiling pattern's cell is drawn once for all the fills of one setting (`scn`), as
/// counted by hayro patch 30: here 3,000 small squares filled with one pattern. Drawn again for
/// each fill, each cell was kept until the page was composited (pdf.js issue 8078 ran out of
/// memory that way, its 3.5 MB cell drawn for each of 73,047 stencils). The squares all show the
/// pattern in place. The same holds for a step so large that the fills show one cell, which is
/// drawn with a transparent border instead of repeated.
#[test]
fn fills_of_one_pattern_setting_share_its_cell() {
    let mut content = String::from("/Pattern cs /P scn ");
    for i in 0..3000u32 {
        content.push_str(&format!("{} {} 4 4 re f ", (i % 60) * 5, (i / 60) * 5));
    }
    // The cell is blue with a red lower-left quarter; at `/Matrix` scale 10 a cell is 100 units,
    // so with a step of 10 red shows where both coordinates, modulo 100, are below 50. With a
    // step of 100000 the one cell shows and nothing past it.
    let cell = "0 0 1 rg 0 0 10 10 re f 1 0 0 rg 0 0 5 5 re f";
    for (step, past_the_first_cell) in [("10", [0, 0, 255]), ("100000", [255, 255, 255])] {
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Pattern << /P 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep {step} /YStep {step} /Matrix [10 0 0 10 0 0] /Resources << >> /Length {} >> stream
{cell}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len(),
            cell.len()
        );
        let before = hayro::offscreen_draws();
        let page = render_first_page(pdf.into_bytes());
        let cells = hayro::offscreen_draws().tiling_cells - before.tiling_cells;
        assert_eq!(cells, 1, "step {step}: cells drawn for 3,000 fills of one setting");
        // Pixel rows run top down: PDF (x, y) is pixel (x, 300 - y).
        let px = |x: u32, y: u32| page.rgba[(((300 - y) * page.width + x) * 4) as usize..][..3].to_vec();
        // The first square, at (0, 0), and the last, at (295, 245).
        assert_eq!(px(1, 1), [255, 0, 0], "step {step}");
        assert_eq!(px(296, 246), past_the_first_cell, "step {step}");
    }
}

/// Fills interleaving the settings of two coloured patterns with cells of one size, and of one
/// of them at two cell scales, each show their own pattern in place: a cell kept for one setting
/// is not taken for another (hayro patch 30). `/P` is blue with a red lower-left quarter and `/Q`
/// green with a yellow one, both at `/Matrix` scale 10, so a cell is 100 units and its quarter
/// shows where both coordinates, modulo 100, are below 50. The form `/X`, drawn at scale 2, sets
/// `/P` in its own space, where a cell is 200 units, red where both page coordinates, modulo
/// 200, are below 100. Each of the six settings draws its cell once, for all its fills.
#[test]
fn fills_of_interleaved_pattern_settings_each_show_their_own_cell() {
    let content = "/Pattern cs /P scn 60 60 4 4 re f 10 10 4 4 re f q 2 0 0 2 0 0 cm /X Do Q \
                   /Q scn 110 10 4 4 re f 160 160 4 4 re f /P scn 210 210 4 4 re f q 2 0 0 2 0 0 cm /X Do Q \
                   /Q scn 260 260 4 4 re f 110 110 4 4 re f";
    // In page space, squares at (60, 260) and (260, 60), where `/P` at scale 1 is blue.
    let form = "/Pattern cs /P scn 30 130 2 2 re f 130 30 2 2 re f";
    let p = "0 0 1 rg 0 0 10 10 re f 1 0 0 rg 0 0 5 5 re f";
    let q = "0 1 0 rg 0 0 10 10 re f 1 1 0 rg 0 0 5 5 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Pattern << /P 5 0 R /Q 6 0 R >> /XObject << /X 7 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Matrix [10 0 0 10 0 0] /Resources << >> /Length {} >> stream
{p}
endstream endobj
6 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Matrix [10 0 0 10 0 0] /Resources << >> /Length {} >> stream
{q}
endstream endobj
7 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 150 150] /Resources << /Pattern << /P 5 0 R >> >> /Length {} >> stream
{form}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len(),
        p.len(),
        q.len(),
        form.len()
    );
    let before = hayro::offscreen_draws();
    let page = render_first_page(pdf.into_bytes());
    assert_eq!(hayro::offscreen_draws().tiling_cells - before.tiling_cells, 6, "one cell per setting");
    // The middle of the 4 × 4 square at PDF (x, y); pixel rows run top down.
    let px = |x: u32, y: u32| page.rgba[(((300 - 2 - y) * page.width + x + 2) * 4) as usize..][..3].to_vec();
    let (red, blue, green, yellow) = ([255, 0, 0], [0, 0, 255], [0, 255, 0], [255, 255, 0]);
    for (x, y, colour, what) in [
        (60, 60, blue, "/P"),
        (10, 10, red, "/P"),
        (60, 260, red, "/P at scale 2"),
        (260, 60, red, "/P at scale 2"),
        (110, 10, yellow, "/Q"),
        (160, 160, green, "/Q"),
        (210, 210, red, "/P set again"),
        (260, 260, green, "/Q set again"),
        (110, 110, yellow, "/Q set again"),
    ] {
        assert_eq!(px(x, y), colour, "{what} at ({x}, {y})");
    }
}

/// An uncoloured tiling pattern (`/PaintType 2`) takes the colour of each setting, so fills that
/// alternate red and green settings of it show both, each in place. Its cell also takes the
/// opacity the setting captured, which a patterned stencil mask's copy of the setting leaves out
/// (its transparency group applies it, hayro-interpret patch 46), so the cell drawn for one fill
/// of a setting is not the other's (hayro patch 30 keeps only coloured cells): a square and a
/// stencil painted with one half-opaque blue setting show the same half blue.
#[test]
fn an_uncoloured_pattern_shows_each_settings_colour() {
    let content = "/C cs 1 0 0 /U scn 10 10 20 20 re f 0 1 0 /U scn 40 10 20 20 re f \
                   1 0 0 /U scn 70 10 20 20 re f 0 1 0 /U scn 100 10 20 20 re f \
                   /H gs 0 0 1 /U scn 10 50 20 20 re f q 20 0 0 20 40 50 cm /Msk Do Q";
    let tile = "0 0 10 10 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 150 100] /Contents 4 0 R /Resources << /ColorSpace << /C [/Pattern /DeviceRGB] >> /Pattern << /U 6 0 R >> /XObject << /Msk 5 0 R >> /ExtGState << /H << /ca 0.5 >> >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 4 /Height 4 /ImageMask true /Filter /ASCIIHexDecode /Length 9 >> stream
00000000>
endstream endobj
6 0 obj << /Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length {} >> stream
{tile}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len(),
        tile.len()
    );
    let page = render_first_page(pdf.into_bytes());
    // Pixel rows run top down: PDF (x, y) is pixel (x, 100 - y).
    let px = |x: u32, y: u32| page.rgba[(((100 - y) * page.width + x) * 4) as usize..][..3].to_vec();
    for (x, colour) in [(20, [255, 0, 0]), (50, [0, 255, 0]), (80, [255, 0, 0]), (110, [0, 255, 0])] {
        assert_eq!(px(x, 20), colour, "the square at x {x}");
    }
    let (square, stencil) = (px(20, 60), px(50, 60));
    assert!(square[2] == 255 && square[0].abs_diff(128) <= 1 && square[1] == square[0], "half blue: {square:?}");
    assert!(square.iter().zip(&stencil).all(|(a, b)| a.abs_diff(*b) <= 2), "square {square:?}, stencil {stencil:?}");
}

/// #2971: in a knockout transparency group (`/K true`) each element composites with the
/// group's initial backdrop, not with the elements drawn before it in the group, over the
/// element's shape. A blue square at 50 % opacity over a red one at 50 % shows only the blue
/// where they overlap; without `/K` the two blend. The same holds for an image (its shape
/// is its rectangle; a soft-masked image's shape is its mask, so its transparent part leaves
/// what is under it) and for a nested group (its shape is the union of its elements'
/// shapes, while its own elements still blend with each other).
#[test]
fn knockout_groups_replace_what_their_elements_cover() {
    let render_as = |group: &str, form: &str, preview: bool| {
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Resources << /XObject << /Fm1 5 0 R >> /ExtGState << /G << /ca 0.5 >> >> >> >> endobj
4 0 obj << /Length 39 >> stream
/Fm1 Do /G gs 0 1 0 rg 10 10 30 30 re f
endstream endobj
5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency {group} >> /Resources << /ExtGState << /A << /ca 0.5 >> >> /XObject << /In 6 0 R /Msk 7 0 R /Neu 8 0 R /Img 9 0 R /Sm 10 0 R /Nimg 12 0 R /Deep 13 0 R /Shg 16 0 R /Big 17 0 R >> >> /Length {} >> stream
{form}
endstream endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency >> /Resources << /ExtGState << /A << /ca 0.5 >> >> >> /Length 34 >> stream
/A gs 0 0 1 rg 100 50 150 120 re f
endstream endobj
7 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true /Filter /ASCIIHexDecode /Length 5 >> stream
0000>
endstream endobj
8 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency >> /Resources << /ExtGState << /H << /ca 0.5 >> >> >> /Length 62 >> stream
/H gs 0 1 0 rg 80 40 100 100 re f 0 0 1 rg 130 80 100 100 re f
endstream endobj
9 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 7 >> stream
0000FF>
endstream endobj
10 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 11 0 R /Filter /ASCIIHexDecode /Length 13 >> stream
0000FF0000FF>
endstream endobj
11 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >> stream
00FF>
endstream endobj
12 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency >> /Resources << /ExtGState << /H << /ca 0.5 >> >> /XObject << /Img 9 0 R >> >> /Length 38 >> stream
/H gs q 160 0 0 100 60 50 cm /Img Do Q
endstream endobj
13 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency >> /Resources << /ExtGState << /H << /ca 0.5 >> >> /XObject << /In3 14 0 R >> >> /Length 13 >> stream
/H gs /In3 Do
endstream endobj
14 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency >> /Length 28 >> stream
0 0 1 rg 100 50 150 120 re f
endstream endobj
15 0 obj << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [0 0 1] /N 1 >> /Extend [true true] /BBox [100 50 140 170] >> >> endobj
16 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency >> /Resources << /Pattern << /P 15 0 R >> >> /Length 38 >> stream
/Pattern cs /P scn 100 50 150 120 re f
endstream endobj
17 0 obj << /Type /XObject /Subtype /Image /Width 20000 /Height 20000 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 7 >> stream
0000FF>
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            form.len()
        );
        let p = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview,
        });
        assert!(p.error.is_none(), "{group} {form}: {:?}", p.error);
        p
    };
    let render = |group: &str, form: &str| render_as(group, form, false);
    // Pixel rows run top down: PDF (x, y) is pixel (x, 200 - y).
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((200 - y) * p.width + x) as usize * 4..][..3].to_vec();
    let check = |p: &RenderedPage, x: u32, y: u32, want: [u8; 3], what: &str| {
        let got = px(p, x, y);
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2), "{what}: {got:?}, expected {want:?}");
    };
    let red = "/A gs 1 0 0 rg 20 20 150 150 re f ";
    let ko = "/I true /K true";

    let squares = render(ko, &format!("{red}0 0 1 rg 100 50 150 120 re f"));
    check(&squares, 130, 100, [128, 128, 255], "knocked out");
    check(&squares, 50, 40, [255, 128, 128], "red alone");
    check(&squares, 210, 100, [128, 128, 255], "blue alone");
    check(&squares, 280, 190, [255, 255, 255], "paper");
    // Page content after the group composites normally again: green at 50 % over the red.
    check(&squares, 30, 30, [128, 191, 64], "after the group");
    let plain = render("/I true", &format!("{red}0 0 1 rg 100 50 150 120 re f"));
    check(&plain, 130, 100, [128, 64, 191], "blended without /K");

    // An image at 50 % replaces the red under its rectangle.
    let image = render(ko, &format!("{red}q 160 0 0 100 60 50 cm /Img Do Q"));
    check(&image, 100, 100, [128, 128, 255], "image knocks out");
    check(&image, 40, 40, [255, 128, 128], "red beside the image");
    // A soft-masked image: its transparent left half leaves the red, its opaque half replaces it.
    let masked = render(ko, "1 0 0 rg 20 20 150 150 re f q 160 0 0 100 60 50 cm /Sm Do Q");
    check(&masked, 100, 100, [255, 0, 0], "under the transparent half");
    check(&masked, 155, 100, [0, 0, 255], "under the opaque half");

    // A nested group entered at 50 % (blue at 25 % in all) replaces the red under its shape.
    let nested = render(ko, &format!("{red}/In Do"));
    check(&nested, 130, 100, [191, 191, 255], "nested group knocks out");
    check(&nested, 50, 40, [255, 128, 128], "red beside the nested group");
    // A nested group at full opacity: it knocks out the red as a whole, and its own two
    // squares at 50 % still blend with each other where they overlap.
    let neutral = render(ko, "1 0 0 rg 20 20 150 150 re f /Neu Do");
    check(&neutral, 100, 60, [128, 255, 128], "green over the knocked-out red");
    check(&neutral, 150, 110, [64, 128, 191], "the nested squares blend");
    check(&neutral, 40, 40, [255, 0, 0], "red beside the nested group");

    // An image inside a nested group is drawn once (blue at 50 %), over the knocked-out red.
    let nested_image = render(ko, "1 0 0 rg 20 20 150 150 re f /Nimg Do");
    check(&nested_image, 100, 100, [128, 128, 255], "image in a nested group");
    // A group inside a nested group knocks out the red as well.
    let deep = render(ko, "1 0 0 rg 20 20 150 150 re f /Deep Do");
    check(&deep, 130, 100, [128, 128, 255], "group in a nested group");
    check(&deep, 40, 40, [255, 0, 0], "red beside it");

    // A stencil mask must not erase the red beside it.
    let stencil = render(ko, &format!("{red}0 0 1 rg q 150 0 0 120 100 50 cm /Msk Do Q"));
    check(&stencil, 50, 40, [255, 128, 128], "red beside a stencil");
    // Where the stencil paints (every sample 0), its blue is drawn (review on #2974: the check
    // above alone passed even if the stencil drew nothing). A stencil composites as it did
    // before rather than knocking the red out, and its exact colour also depends on #2975 (a
    // stencil's fill opacity applied twice), so only "blue was drawn here" is pinned.
    let under = px(&stencil, 130, 100);
    assert!(under != [255, 128, 128] && under[2] >= 150 && under[0] < 230, "stencil drew nothing: {under:?}");

    // A shading's /BBox clips it (ISO 32000-2 Table 77), so a shading fill's shape is its path
    // inside the box: the erase pass must clear only that, or the red outside the box but
    // inside the path stays erased (review on #2974).
    let shaded = render(ko, &format!("{red}/Shg Do"));
    check(&shaded, 120, 100, [128, 128, 255], "the shading inside its box");
    check(&shaded, 155, 100, [255, 128, 128], "red outside the shading's box");

    // An image that isn't decoded (here over the renderer's pixel limit) draws nothing, so it
    // must not clear what is under its rectangle either (review on #2974).
    let undecoded = render(ko, &format!("{red}q 160 0 0 100 60 50 cm /Big Do Q"));
    check(&undecoded, 100, 100, [255, 128, 128], "red under an image that isn't drawn");
    // Nor one a preview skips for covering only a few device pixels (review on #2974): the
    // red under a 3 x 3 image stays in a preview, and a final render knocks it out.
    let tiny = format!("{red}q 3 0 0 3 100 100 cm /Img Do Q");
    check(&render_as(ko, &tiny, true), 101, 101, [255, 128, 128], "red under a preview's skipped image");
    check(&render_as(ko, &tiny, false), 101, 101, [128, 128, 255], "the tiny image in a final render");
}

/// #2970: a page's objects composite with a transparent backdrop and the page group is then
/// put on the paper, so a separable blend mode only blends where something was drawn. A
/// green fill with `/BM /Screen` (or Lighten, Difference…) half over a red square is yellow
/// (or whatever the mode gives) over the red, and plain green over the empty page: blending
/// with the white paper made it white or magenta.
#[test]
fn blend_modes_over_an_empty_part_of_the_page_keep_their_colour() {
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    for (mode, over_red) in [
        ("Normal", Some([0, 255, 0])),
        ("Multiply", Some([0, 0, 0])),
        ("Screen", Some([255, 255, 0])),
        ("Lighten", Some([255, 255, 0])),
        ("Difference", Some([255, 255, 0])),
        ("Exclusion", Some([255, 255, 0])),
        ("ColorDodge", Some([255, 0, 0])),
        ("Overlay", Some([255, 0, 0])),
        // The non-separable modes mix hue, saturation and luminosity; over an empty part of
        // the page they too must keep the source colour.
        ("Hue", None),
        ("Saturation", None),
        ("Color", None),
        ("Luminosity", None),
    ] {
        let content = "1 0 0 rg 20 20 150 150 re f /G1 gs 0 1 0 rg 100 50 150 120 re f";
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Resources << /ExtGState << /G1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /ExtGState /BM /{mode} >> endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        );
        let p = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            ..Default::default()
        });
        assert!(p.error.is_none(), "{mode}: {:?}", p.error);
        // Pixel rows run top down: PDF (210, 100) and (130, 100) are rows 100 from the top.
        assert_eq!(px(&p, 210, 100), vec![0, 255, 0, 255], "{mode} over the empty page");
        if let Some(over_red) = over_red {
            assert_eq!(px(&p, 130, 100)[..3], over_red, "{mode} over the red square");
        }
        assert_eq!(px(&p, 280, 10), vec![255, 255, 255, 255], "{mode}: the paper stays white");
    }
}

/// A transparent page leaves what nothing paints see-through, so it can be laid over another
/// raster: with reading colours on, and in a tile, too. Painted pixels stay premultiplied.
#[test]
fn transparent_pages_paint_only_their_content() {
    let content = "0 0 1 rg 10 10 30 20 re f /GS gs 0.5 g 60 10 30 20 re f";
    let pdf = format!(
        "%PDF-1.4\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Contents 4 0 R /Resources << /ExtGState << /GS << /ca 0.5 >> >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        content.len()
    )
    .into_bytes();
    let pixel = |page: &RenderedPage, x: u32, y: u32| page.rgba[((y * page.width + x) * 4) as usize..][..4].to_vec();
    for reading_colors in [ReadingColors::default(), ReadingColors::WHITE_ON_BLACK] {
        let config = RenderConfig { transparent: true, reading_colors, ..Default::default() };
        let mut r = PageRenderer::new(Arc::new(pdf.clone()), config.clone());
        let page = r.render(RenderRequest { page: 0, scale: 2.0, ..Default::default() });
        assert!(page.error.is_none(), "{:?}", page.error);
        assert_eq!(pixel(&page, 5, 5), [0, 0, 0, 0], "{reading_colors:?}: nothing painted, nothing shown");
        assert_eq!(pixel(&page, 50, 60)[3], 255, "{reading_colors:?}: the opaque rectangle covers");
        assert_eq!(pixel(&page, 150, 60), [64, 64, 64, 128], "{reading_colors:?}: half-transparent grey, premultiplied");
        let tile = r.render(RenderRequest { page: 0, scale: 2.0, tile: Some(Tile { x: 0, y: 40, w: 100, h: 60 }), ..Default::default() });
        assert_eq!((pixel(&tile, 5, 5), pixel(&tile, 50, 20)), (pixel(&page, 5, 45), pixel(&page, 50, 60)), "{reading_colors:?}");
        let pool = RenderPool::new(Arc::new(pdf.clone()), 1, config);
        pool.set_queue(vec![RenderRequest { page: 0, scale: 2.0, ..Default::default() }]);
        let pooled = loop {
            if let Some(p) = pool.try_recv() {
                break p;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(pooled.rgba, page.rgba, "{reading_colors:?}: the pool renders the same");
    }
    let opaque = PageRenderer::new(Arc::new(pdf), RenderConfig::default()).render(RenderRequest { page: 0, scale: 2.0, ..Default::default() });
    assert_eq!(pixel(&opaque, 5, 5), [255, 255, 255, 255], "pages are still white by default");
}

/// Reading colours replace *document* colours, never annotation colours (issue #1548): a
/// highlight keeps its `/C`, so on a dark background the content under it shows through the
/// Multiply blend in the highlight's colour instead of being darkened into invisibility.
/// Both annotation paths are covered: the `/AP` appearance stream and the no-`/AP`
/// `/QuadPoints` fallback.
#[test]
fn reading_colors_keep_highlight_annotations_readable() {
    let content = "0 g 100 40 10 20 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Annots [5 0 R] >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Annot /Subtype /Highlight /Rect [15 35 120 65] /QuadPoints [15 65 120 65 15 35 120 35] /C [1 1 0] {{annot}} >> endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [15 35 120 65] /Length 24 >> stream
0 0 1 rg 15 35 50 30 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    );
    let render = |annot: &str| {
        let mut r = PageRenderer::new(
            Arc::new(pdf.replace("{annot}", annot).into_bytes()),
            RenderConfig { reading_colors: ReadingColors::WHITE_ON_BLACK, ..Default::default() },
        );
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{annot}: {:?}", p.error);
        p
    };
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();

    // No /AP: the page's black rectangle is remapped to white (document line art), the
    // yellow fill is not, so Multiply leaves the content under the quad yellow — readable.
    let p = render("");
    assert_eq!(px(&p, 5, 5), vec![0, 0, 0, 255], "the page clears to the background");
    assert_eq!(px(&p, 105, 50), vec![255, 255, 0, 255], "content under the quad shows through in the highlight's colour");
    assert_eq!(px(&p, 30, 50), vec![0, 0, 0, 255], "the band itself multiplies into the dark background, as in Acrobat");
    assert_eq!(px(&p, 150, 50), vec![0, 0, 0, 255], "outside the quad");

    // With /AP the appearance's blue is an annotation colour too and stays blue instead of
    // being remapped towards white by its luminance.
    let p = render("/AP << /N 6 0 R >>");
    assert_eq!(px(&p, 30, 50), vec![0, 0, 255, 255], "the appearance keeps its own colour");
    assert_eq!(px(&p, 90, 50), vec![0, 0, 0, 255], "outside the appearance's own drawing");
}

/// A print-preview request (`PRINT_TAG`) renders the document's true colours even though
/// the document's config carries reading colours: a preview's job is fidelity to the
/// printout, which is imposed from the uncoloured document. Covers both render paths —
/// the inline `PageRenderer` and a pool worker.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn print_preview_requests_render_with_reading_colors_off() {
    let content = "0 0 0 rg 10 10 30 20 re f";
    let pdf = Arc::new(
        format!(
            "%PDF-1.4\n\
                 1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 50] >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            content.len()
        )
        .into_bytes(),
    );
    fn px(page: &RenderedPage, x: u32, y: u32) -> &[u8] {
        &page.rgba[((y * page.width + x) * 4) as usize..][..4]
    }

    // The page and its black rectangle in their true colours.
    let mut plain = PageRenderer::new(pdf.clone(), RenderConfig::default());
    let truth = plain.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 2.0, tag: 0, preview: false });
    assert!(truth.error.is_none(), "{:?}", truth.error);
    assert_eq!(px(&truth, 5, 5), &[255, 255, 255, 255]);
    assert_eq!(px(&truth, 50, 60), &[0, 0, 0, 255]);

    let mut recoloured = PageRenderer::new(pdf.clone(), RenderConfig { reading_colors: ReadingColors::WHITE_ON_BLACK, ..Default::default() });
    // A plain request honours the setting: the page clears black, the rect maps white.
    let on = recoloured.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 2.0, tag: 0, preview: false });
    assert_eq!(px(&on, 5, 5), &[0, 0, 0, 255]);
    assert_eq!(px(&on, 50, 60), &[255, 255, 255, 255]);
    // A print-preview request ignores the setting and matches the true colours exactly.
    let preview = RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 2.0, tag: PRINT_TAG, preview: false };
    let off = recoloured.render(preview);
    assert_eq!(px(&off, 5, 5), &[255, 255, 255, 255]);
    assert_eq!(px(&off, 50, 60), &[0, 0, 0, 255]);
    assert_eq!(off.rgba, truth.rgba);

    // The same override on the worker path the print dialog's canvas renders through.
    let pool = RenderPool::new(pdf, 1, RenderConfig { reading_colors: ReadingColors::WHITE_ON_BLACK, ..Default::default() });
    pool.set_queue(vec![preview]);
    let worker = loop {
        if let Some(p) = pool.try_recv() {
            break p;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(worker.error.is_none(), "{:?}", worker.error);
    assert_eq!(worker.rgba, truth.rgba);
}

/// A recoloured tile must equal the crop of the recoloured full render, or zooming would
/// flash wrong colours at tile seams.
#[test]
fn reading_colors_tiles_match_full_render() {
    let mut r = PageRenderer::new(Arc::new(ONE_PAGE.to_vec()), RenderConfig { reading_colors: ReadingColors::WHITE_ON_BLACK, ..Default::default() });
    let full = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 2.0, tag: 0, preview: false });
    let tile = Tile { x: 30, y: 40, w: 50, h: 30 };
    let part = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: Some(tile), scale: 2.0, tag: 0, preview: false });
    assert!(full.error.is_none() && part.error.is_none(), "{:?} {:?}", full.error, part.error);
    assert_eq!((part.width, part.height), (50, 30));
    for y in 0..30u32 {
        for x in 0..50u32 {
            let a = &full.rgba[(((y + 40) * full.width + x + 30) * 4) as usize..][..4];
            let b = &part.rgba[((y * 50 + x) * 4) as usize..][..4];
            assert_eq!(a, b, "pixel {x},{y}");
        }
    }
    // The colours are really on: the page cleared black and the blue rectangle mapped towards
    // white (its luminance is 7.2%, so 255·(1−0.0722) ≈ 237).
    assert_eq!(&full.rgba[..4], &[0, 0, 0, 255]);
    assert_eq!(&full.rgba[((60 * full.width + 50) * 4) as usize..][..4], &[237, 237, 237, 255]);
}

/// Patch 28's table converts each entry on its own: a tint transform that gives the wrong
/// number of components for a sample value the image never uses leaves the colours of the
/// values it does use alone. Converted as one batch, the one component tint 0 gives here
/// shifted every later entry, and tint 1's red came out black (PR #1691 review).
#[test]
fn a_malformed_tint_for_an_unused_sample_keeps_the_used_colours() {
    // Tint 0 gives one component instead of the three `/Range` declares; any other tint red.
    let program = b"{ dup 0 eq { pop 0 } { pop 1 0 0 } ifelse }";
    // 32 × 32 = 1,024 pixels, more than the table's 256 entries, all sample 255 (tint 1).
    let data = [255u8; 32 * 32];
    let centre = |space: &str| {
        let image = format!(
            "<< /Type /XObject /Subtype /Image /Width 32 /Height 32 /ColorSpace [{space} /DeviceRGB 6 0 R] /BitsPerComponent 8 /Length {} >>",
            data.len()
        );
        let function = format!("<< /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1] /Length {} >>", program.len());
        let pdf = image_cache_pdf("q 130 0 0 70 0 0 cm /A Do Q", "<< /XObject << /A 5 0 R >> >>", &[(&image, &data), (&function, program)]);
        let out = render_first_page(pdf);
        rgb_at(&out.rgba, out.width as usize, 65, 35)
    };
    assert_eq!([centre("/Separation /Spot"), centre("/DeviceN [/Spot]")], [[255, 0, 0]; 2], "Separation, then one-ink DeviceN");
}

#[test]
fn japanese_substitute_missing_spaces_draw_no_ink() {
    if fonts::document_japanese_font().is_none() {
        eprintln!("built without craft-fonts (CRAFT_FONTS_DIR unset): no Japanese face to check");
        return;
    }
    let out = render_first_page(japanese_spacing_pdf("BT /F1 20 Tf 10 30 Td <002000200020> Tj ET", "/W [231 [500]]"));
    assert!(out.rgba.as_chunks::<4>().0.iter().all(|pixel| *pixel == [255; 4]), "spacing glyphs must leave the page white");
}

/// InDesign fades are luminosity soft masks whose group is one extended axial `sh`: a
/// gradient over the whole page. hayro 0.7 sampled each one pixel by pixel through the
/// shading function, so a report page with 40 of them took 15 s at 144 dpi. Vendored hayro
/// patch (backport of hayro 0.8): axial and radial shadings that a native gradient can
/// represent exactly are drawn as one, with stops placed at stitching-function bounds.
#[test]
fn axial_and_radial_shadings_draw_as_native_gradients() {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf;
    use hayro::hayro_interpret::pattern::Pattern;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, Paint, PathDrawMode, SoftMask, TransformExt, interpret_page,
    };
    use kurbo::{Affine, BezPath, Rect, Shape};

    /// For every shading painted, the offsets of its native gradient stops, or `None` when
    /// it has to be sampled pixel by pixel.
    #[derive(Default)]
    struct Gradients(Vec<Option<Vec<f32>>>);
    impl<'a> Device<'a> for Gradients {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn draw_path(&mut self, path: &BezPath, transform: Affine, paint: &Paint<'a>, _: &PathDrawMode) {
            if let Paint::Pattern(pattern) = paint
                && let Pattern::Shading(s) = pattern.as_ref()
            {
                let bbox = (transform * path.clone()).bounding_box();
                let native = s.encode().as_svg_gradient(bbox, 0.01);
                self.0.push(native.map(|g| g.stops.iter().map(|stop| stop.offset).collect()));
            }
        }
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn draw_glyph(&mut self, _: &Glyph<'a>, _: Affine, _: Affine, _: &Paint<'a>, _: &GlyphDrawMode) {}
        fn draw_image(&mut self, _: Image<'a, '_>, _: Affine) {}
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }

    // A 40 × 20 pt page painting `/Sh0 sh`, with optional extra objects from 6 0 obj on.
    let pdf = |shading: &str, extra: &str| {
        let content = "/Sh0 sh";
        format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 20] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj {shading} endobj
{extra}trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        )
        .into_bytes()
    };
    let gradients = |bytes: &[u8]| {
        let parsed = Pdf::new(Arc::new(bytes.to_vec())).expect("parses");
        let page = &parsed.pages()[0];
        let cache = InterpreterCache::new();
        let initial = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(initial, Rect::new(0.0, 0.0, 40.0, 20.0), &cache, page.xref(), InterpreterSettings::default());
        let mut device = Gradients::default();
        interpret_page(page, &mut ctx, &mut device);
        device.0
    };
    let render = |bytes: Vec<u8>| {
        let mut r = PageRenderer::new(Arc::new(bytes), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
        assert!(p.error.is_none(), "{:?}", p.error);
        p
    };
    let grey = |p: &RenderedPage, x: u32| i32::from(p.rgba[((10 * p.width + x) * 4) as usize]);
    let ramp = "/FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1";
    // A function-based shading (always sampled) that draws the same picture is the reference;
    // its /Range clamps to 0..1.
    let sampled = |code: &str| {
        let extra =
            format!("6 0 obj << /FunctionType 4 /Domain [0 40 0 20] /Range [0 1] /Length {} >> stream\n{code}\nendstream endobj\n", code.len());
        pdf("<< /ShadingType 1 /ColorSpace /DeviceGray /Domain [0 40 0 20] /Function 6 0 R >>", &extra)
    };

    // A steep extended axial ramp, x 10 to 14: one stop at each end, drawn at pixel centres
    // (a half-pixel shift would move each pixel 32 levels) and padded on both sides.
    let axial = pdf(&format!("<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [10 0 14 0] /Extend [true true] /Function << {ramp} >> >>"), "");
    assert_eq!(gradients(&axial), vec![Some(vec![0.0, 1.0])], "an extended axial shading is a native gradient");
    let native = render(axial);
    let reference = render(sampled("{ pop 10 sub 4 div }"));
    for (x, expected) in [(2, 0), (9, 0), (10, 32), (11, 96), (12, 159), (13, 223), (14, 255), (30, 255)] {
        assert!((grey(&native, x) - expected).abs() <= 4, "axial, x {x}: {} instead of {expected}", grey(&native, x));
        assert!((grey(&native, x) - grey(&reference, x)).abs() <= 4, "axial, x {x}: native {} vs sampled {}", grey(&native, x), grey(&reference, x));
    }

    // An extended radial shading matches the sampled one everywhere.
    let radial =
        pdf(&format!("<< /ShadingType 3 /ColorSpace /DeviceGray /Coords [20 10 0 20 10 8] /Extend [true true] /Function << {ramp} >> >>"), "");
    assert!(matches!(gradients(&radial).as_slice(), [Some(_)]), "an extended radial shading is a native gradient");
    let native = render(radial);
    let reference = render(sampled("{ 10 sub dup mul exch 20 sub dup mul add sqrt 8 div }"));
    let worst = native.rgba.iter().zip(reference.rgba.iter()).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(worst.is_some_and(|d| d <= 4), "radial: native and sampled differ by {worst:?} levels");

    // A stitched function peaking at a quarter of the way gets a stop exactly at its bound.
    let stitched = pdf(
        "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 40 0] /Extend [true true] /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.25] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >> >>",
        "",
    );
    let stops = gradients(&stitched);
    assert!(matches!(stops.as_slice(), [Some(offsets)] if offsets.contains(&0.25)), "a stop at the stitching bound: {stops:?}");
    let native = render(stitched);
    for (x, expected) in [(0, 13), (9, 242), (10, 250), (39, 4)] {
        assert!((grey(&native, x) - expected).abs() <= 4, "stitched, x {x}: {} instead of {expected}", grey(&native, x));
    }

    // Without /Extend the area beyond the axis keeps the background, which a native gradient
    // can't leave out: still sampled. Function-based shadings are always sampled.
    let unextended = pdf(&format!("<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [10 0 14 0] /Function << {ramp} >> >>"), "");
    assert_eq!(gradients(&unextended), vec![None], "an axial shading without /Extend that covers more than its axis");
    assert_eq!(gradients(&sampled("{ pop pop 0.5 }")), vec![None], "a function-based shading");

    // The report's case: a luminosity soft mask whose group is one extended axial `sh` over
    // the page. Red through a mask fading in from x 0 to 40 over white: 255, 255 − t, 255 − t.
    let content = "/M gs 1 0 0 rg 0 0 40 20 re f";
    let masked = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 20] /Contents 4 0 R /Resources << /ExtGState << /M 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >> endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [-32768 -32768 32767 32767] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 40 0] /Extend [true true] /Function << {ramp} >> >> >> >> /Length 7 >> stream
/Sh0 sh
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    );
    let p = render(masked.into_bytes());
    for x in [2u32, 20, 37] {
        let px = &p.rgba[((10 * p.width + x) * 4) as usize..][..4];
        let faded = 255 - (255.0 * (f64::from(x) + 0.5) / 40.0).round() as i32;
        assert!(px[0] == 255 && (i32::from(px[1]) - faded).abs() <= 4 && px[1] == px[2], "masked, x {x}: {px:?}, green and blue {faded}");
    }
}

/// Issue #3176: `CA` / `ca` belong to the graphics state at paint time, so a `gs` after
/// `SCN` / `scn` still fades a shading pattern, and a stroke takes the stroke alpha. The
/// pattern took the fill alpha current at `scn`/`SCN`, so both shapes came out opaque.
#[test]
fn shading_pattern_uses_the_alpha_current_at_paint_time() {
    let content = "/Pattern CS /P0 SCN /S1 gs 10 w 0 75 m 100 75 l S /Pattern cs /P0 scn /F1 gs 0 0 100 50 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R
  /Resources << /ExtGState << /S1 << /CA 0.25 >> /F1 << /ca 0.25 >> >> /Pattern << /P0 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true true]
  /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [1 0 0] /N 1 >> >> >> endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    );
    let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(p.error.is_none(), "{:?}", p.error);
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    // Red at 25% over white is about (255, 191, 191); opaque red would be (255, 0, 0).
    for (what, x, y) in [("the stroke under /CA 0.25", 50, 25), ("the fill under /ca 0.25", 50, 75)] {
        let c = px(x, y);
        assert!(c[0] >= 250 && (185..=197).contains(&c[1]) && (185..=197).contains(&c[2]), "{what}: {c:?}");
    }
}

/// ISO 32000-2 §8.5.4: `W` / `W*` clip with the current path once whichever path-painting
/// operator ends it has painted it, `S`, `f` or `B` as much as `n`. The vendored interpreter
/// applied the clip only on `n`: after `re W* S` everything later painted outside the clip,
/// and the forgotten clip stayed pending, so a later `re n` (even after `Q`) clipped
/// content that should show. MuPDF, Poppler and PDFium clip in every case below.
#[test]
fn clipping_path_applies_after_any_painting_operator() {
    let render = |content: &str| {
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{content}: {:?}", p.error);
        p
    };
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    let red = vec![255, 0, 0, 255];
    // The clip is the square x 20..60, y 20..60 (device rows 40..80); then the page is filled red.
    for op in ["n", "S", "s", "f", "F", "f*", "B", "B*", "b", "b*"] {
        for clip in ["W", "W*"] {
            let p = render(&format!("q 0 0 1 RG 4 w 0.8 g 20 20 40 40 re {clip} {op} 1 0 0 rg 0 0 100 100 re f Q"));
            assert_eq!(px(&p, 40, 60), red, "{clip} {op}: inside the clip");
            assert_ne!(px(&p, 5, 5), red, "{clip} {op}: outside the clip");
            assert_ne!(px(&p, 95, 95), red, "{clip} {op}: outside the clip");
            // The operator that ends the path paints under the old clip: the outer half of
            // the 4 pt stroke (x 18..20) shows outside the new one.
            let stroked = !["n", "f", "F", "f*"].contains(&op);
            let edge = if stroked { vec![0, 0, 255, 255] } else { vec![255, 255, 255, 255] };
            assert_eq!(px(&p, 18, 60), edge, "{clip} {op}: just outside the clip");
        }
    }
    // A clip is used once: it doesn't linger for a later `n`, inside or outside `q`/`Q`.
    for content in [
        "q 0 0 1 RG 70 70 10 10 re W S Q q 10 10 20 20 re n 1 0 0 rg 0 0 100 100 re f Q",
        "q 0 0 1 RG 0 0 100 100 re W S 10 10 20 20 re n 1 0 0 rg 0 0 100 100 re f Q",
    ] {
        let p = render(content);
        assert!([(5, 5), (50, 50), (95, 95)].iter().all(|(x, y)| px(&p, *x, *y) == red), "{content}: no stray clip");
    }
}
