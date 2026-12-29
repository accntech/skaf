use super::*;

// GREEN-only integration: the original renderer would attempt GiB buffers. The source is
// only 96 KiB, and the fixed guard rejects the target before the resampling plan/allocation.
#[test]
fn resampling_fallback_preserves_original_geometry_and_pixels() {
    let data = "ff0000".repeat(32_767);
    let body = "q 16383.5 0 0 1000000000 2 2 cm /Im0 Do Q\n";
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >> endobj\n\
             4 0 obj << /Length {} >> stream\n{body}endstream endobj\n\
             5 0 obj << /Type /XObject /Subtype /Image /Width 32767 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Interpolate true /Filter /ASCIIHexDecode /Length {} >> stream\n{data}>\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        body.len(),
        data.len() + 1,
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (20, 20));
    let pixel = |x: usize, y: usize| &page.rgba[(y * 20 + x) * 4..][..4];
    assert_eq!(pixel(0, 5), &[255, 255, 255, 255]);
    assert_eq!(pixel(3, 5), &[255, 0, 0, 255]);
    assert_eq!(pixel(19, 5), &[255, 0, 0, 255]);
}

#[test]
fn heavy_vector_fixture_preserves_trailing_text_and_raster_output() {
    let mut renderer = PageRenderer::new(Arc::new(heavy_vector_pdf(5_000, true)), RenderConfig::default());
    let pixels = renderer.render(RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    assert!(pixels.error.is_none(), "heavy vector render failed: {:?}", pixels.error);
    assert!(pixels.rgba.as_chunks::<4>().0.iter().any(|pixel| *pixel != [255, 255, 255, 255]));
    let text = renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() });
    assert!(text.error.is_none(), "heavy vector text failed: {:?}", text.error);
    assert!(text.text.is_some_and(|page| page.plain_text().contains("TRAILING_MARKER")));
    assert_eq!(
        renderer.stats(),
        RenderStats { parser_builds: 1, page_interpretations: 1, render_requests: 2, tile_requests: 0, text_interpretations: 1, rasterizations: 1 }
    );
}

#[test]
fn large_resource_indexes_preserve_pixels_and_text() {
    // #307: opening pages used to retain a hash table for every large resource
    // dictionary on every page, even before rendering. The vendored lazy index
    // must still resolve late keys, inherited resources and repeated renders.
    fn fixture(large: bool) -> Vec<u8> {
        let mut fonts = String::new();
        let mut forms = String::new();
        if large {
            for i in 0..100 {
                fonts.push_str(&format!("/UnusedFont{i} 6 0 R "));
                forms.push_str(&format!("/UnusedForm{i} 7 0 R "));
            }
        }
        let body = "BT /F1 12 Tf 10 55 Td (Shared resources) Tj ET q 1 0 0 1 10 10 cm /Last Do Q";
        let form = "0 0 1 rg 0 0 30 20 re f";
        format!(
            "%PDF-1.7\n\
                 1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R 8 0 R] /Count 2 /MediaBox [0 0 150 100] /Resources 5 0 R >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{body}\nendstream endobj\n\
                 5 0 obj << /Font << {fonts}/F1 6 0 R >> /XObject << {forms}/Last 7 0 R >> >> endobj\n\
                 6 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n\
                 7 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 30 20] /Length {} >> stream\n{form}\nendstream endobj\n\
                 8 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources 5 0 R /Rotate 90 >> endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            body.len(),
            form.len()
        )
        .into_bytes()
    }
    let mut small = PageRenderer::new(Arc::new(fixture(false)), RenderConfig::default());
    let mut large = PageRenderer::new(Arc::new(fixture(true)), RenderConfig::default());
    for page in [0, 1, 0] {
        for scale in [1.0, 2.0] {
            let req = RenderRequest { page, scale, ..Default::default() };
            let (a, b) = (small.render(req), large.render(req));
            assert!(a.error.is_none() && b.error.is_none());
            assert_eq!((a.width, a.height, &a.rgba), (b.width, b.height, &b.rgba));
            assert!(b.rgba.as_chunks::<4>().0.contains(&[0, 0, 255, 255]));
        }
        let req = RenderRequest { page, kind: RequestKind::Text, ..Default::default() };
        let (a, b) = (small.render(req), large.render(req));
        assert!(a.error.is_none() && b.error.is_none());
        assert_eq!(a.text.as_ref().unwrap().plain_text(), b.text.as_ref().unwrap().plain_text());
        assert!(b.text.as_ref().unwrap().plain_text().contains("Shared resources"));
    }
}

#[test]
fn shared_form_xobject_uses_each_pages_resource_context() {
    let form = "/CS1 cs 0.5 0.5 0.5 sc 10 10 30 30 re f";
    let page_content = "/F Do";
    let pdf = format!(
        "%PDF-1.7\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 /MediaBox [0 0 50 50] >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /Resources << /XObject << /F 4 0 R >> /ColorSpace << /CS1 /DeviceRGB >> >> /Contents 5 0 R >> endobj\n\
             4 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 50 50] /Length {} >> stream\n{form}\nendstream endobj\n\
             5 0 obj << /Length {} >> stream\n{page_content}\nendstream endobj\n\
             6 0 obj << /Type /Page /Parent 2 0 R /Resources << /XObject << /F 4 0 R >> /ColorSpace << /CS1 [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2 2 2] /Matrix [1 0 0 0 1 0 0 0 1] >>] >> >> /Contents 7 0 R >> endobj\n\
             7 0 obj << /Length {} >> stream\n{page_content}\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        form.len(),
        page_content.len(),
        page_content.len()
    )
    .into_bytes();
    let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let first = renderer.render(RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    let second = renderer.render(RenderRequest { page: 1, scale: 1.0, ..Default::default() });
    assert!(first.error.is_none() && second.error.is_none(), "{:?} / {:?}", first.error, second.error);

    let pixel = |page: &RenderedPage| {
        let offset = ((20 * page.width + 20) * 4) as usize;
        [page.rgba[offset], page.rgba[offset + 1], page.rgba[offset + 2], page.rgba[offset + 3]]
    };
    let first_pixel = pixel(&first);
    let second_pixel = pixel(&second);
    assert_ne!(first_pixel, second_pixel, "the same Form XObject must resolve /CS1 in each page's resources");
    assert_ne!(first_pixel, [255, 255, 255, 255]);
    assert_ne!(second_pixel, [255, 255, 255, 255]);
}

#[test]
fn shared_soft_mask_uses_each_inherited_resource_context() {
    let page_body = "/A Do /B Do";
    let form_a = "/GS gs 1 0 0 rg 0 0 40 40 re f";
    let form_b = "/GS gs 0 0 1 rg 60 0 40 40 re f";
    let mask_body = "/FILL Do";
    let white = "1 g 0 0 100 100 re f";
    let black = "0 g 0 0 100 100 re f";
    let pdf = format!(
        "%PDF-1.7\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /Resources << /XObject << /A 4 0 R /B 5 0 R >> >> /Contents 6 0 R >> endobj\n\
             4 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /ExtGState << /GS 8 0 R >> /XObject << /FILL 9 0 R >> >> /Length {} >> stream\n{form_a}\nendstream endobj\n\
             5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /ExtGState << /GS 8 0 R >> /XObject << /FILL 10 0 R >> >> /Length {} >> stream\n{form_b}\nendstream endobj\n\
             6 0 obj << /Length {} >> stream\n{page_body}\nendstream endobj\n\
             8 0 obj << /Type /ExtGState /SMask 11 0 R >> endobj\n\
             9 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Length {} >> stream\n{white}\nendstream endobj\n\
             10 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Length {} >> stream\n{black}\nendstream endobj\n\
             11 0 obj << /Type /Mask /S /Luminosity /G 12 0 R >> endobj\n\
             12 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >> /Length {} >> stream\n{mask_body}\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        form_a.len(),
        form_b.len(),
        page_body.len(),
        white.len(),
        black.len(),
        mask_body.len()
    )
    .into_bytes();
    let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    let pixel = |x: u32, y: u32| {
        let offset = ((y * page.width + x) * 4) as usize;
        [page.rgba[offset], page.rgba[offset + 1], page.rgba[offset + 2], page.rgba[offset + 3]]
    };
    assert_eq!(pixel(20, 80), [255, 0, 0, 255], "the white inherited mask makes form A visible");
    assert_eq!(pixel(80, 80), [255, 255, 255, 255], "the black inherited mask must not reuse form A's cached pixels");
}

/// #3962: FrameMaker files distilled with Distiller 3 embed TrueType subsets that are symbolic,
/// with no `/Encoding` and no `/ToUnicode`, whose codes are glyph positions in the Macintosh
/// order, 29 below ASCII; the font's own `cmap` maps them to the right glyphs. Read as WinAnsi
/// the text came out shifted (`Solid` as `6ROLG`), in the editor and in Word export alike. The
/// `post` table names the glyph each code selects, which gives the text (vendored
/// hayro-interpret patch 79). A font with an `/Encoding` still reads its codes through it.
#[test]
fn a_symbolic_truetype_font_without_an_encoding_reads_its_glyph_names() {
    use skrifa::MetadataProvider;
    use skrifa::raw::TableProvider;
    const TEXT: &str = "Solid state";
    // Four more codes: 0x3D selects `W.cv07`, a variant whose suffix is dropped (`W`); 0x3E a
    // glyph named `uniXXXX`, that code point; 0x3F `EMquad`, a name with no text, so the code
    // reads as WinAnsi (`?`); 0x40 the ligature `less_equal.liga`, two characters (`<=`).
    const SUFFIXED: u16 = 0x3D;
    const UNI: u16 = 0x3E;
    const UNNAMED: u16 = 0x3F;
    const LIGATURE: u16 = 0x40;
    // 0x41 selects a glyph whose name is spelt `uni01cd`, lowercase: the glyph list
    // specification's hex digits are uppercase (ISO 32000-2 §9.10.2), so the name stands for no
    // text and the code reads as WinAnsi (`A`), not as U+01CD.
    const LOWERCASE: u16 = 0x41;
    let font = include_bytes!("../../../../../assets/fonts/JetBrainsMono-Regular.ttf");
    let face = skrifa::FontRef::new(font).expect("the test font parses");
    let charmap = face.charmap();
    let post = face.post().expect("the test font has a post table");
    let glyphs = face.maxp().expect("the test font has a maxp table").num_glyphs();
    let named = |name: &str| {
        (1..glyphs).find(|&g| post.glyph_name(skrifa::raw::types::GlyphId16::new(g)) == Some(name)).expect("the test font has the glyph")
    };
    let (uni, uni_char) = (1..glyphs)
        .find_map(|g| {
            let name = post.glyph_name(skrifa::raw::types::GlyphId16::new(g))?;
            let c = char::from_u32(u32::from_str_radix(name.strip_prefix("uni")?, 16).ok()?)?;
            (!c.is_control()).then_some((g, c))
        })
        .expect("the test font names a glyph uniXXXX");
    // Codes 29 below ASCII, mapped by a (3,0) symbol cmap at 0xF000 + code.
    let mut map: Vec<(u16, u16)> =
        TEXT.chars().map(|c| (0xF000 + c as u16 - 29, charmap.map(c).expect("the test font has the letter").to_u32() as u16)).collect();
    map.push((0xF000 + SUFFIXED, named("W.cv07")));
    map.push((0xF000 + UNI, uni));
    map.push((0xF000 + UNNAMED, named("EMquad")));
    map.push((0xF000 + LIGATURE, named("less_equal.liga")));
    let lowercase = named("uni01CD");
    assert_ne!(lowercase, uni, "the lowercased name is not the `uniXXXX` glyph read above");
    map.push((0xF000 + LOWERCASE, lowercase));
    map.sort_unstable();
    map.dedup();
    // A format 4 subtable: one segment per code, then the closing 0xFFFF segment.
    let segments: Vec<(u16, u16)> = map.iter().copied().chain([(0xFFFF, 0)]).collect();
    let n = segments.len() as u16;
    let mut sub = Vec::new();
    let words = |v: &mut Vec<u8>, w: &[u16]| w.iter().for_each(|w| v.extend_from_slice(&w.to_be_bytes()));
    words(&mut sub, &[4, 16 + 8 * n, 0, 2 * n, 2, 0, 2 * n - 2]);
    words(&mut sub, &segments.iter().map(|s| s.0).collect::<Vec<_>>());
    words(&mut sub, &[0]);
    words(&mut sub, &segments.iter().map(|s| s.0).collect::<Vec<_>>());
    words(&mut sub, &segments.iter().map(|&(code, gid)| if code == 0xFFFF { 1 } else { gid.wrapping_sub(code) }).collect::<Vec<_>>());
    words(&mut sub, &vec![0; segments.len()]);
    let mut cmap = Vec::new();
    words(&mut cmap, &[0, 1, 3, 0]);
    cmap.extend_from_slice(&12u32.to_be_bytes());
    cmap.extend(sub);
    // The new cmap goes at the end; the table directory's `cmap` entry points at it.
    let mut program = font.to_vec();
    while !program.len().is_multiple_of(4) {
        program.push(0);
    }
    let at = program.len();
    program.extend(&cmap);
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let entry = (0..tables).map(|i| 12 + 16 * i).find(|&e| &font[e..e + 4] == b"cmap").expect("the test font has a cmap");
    program[entry + 8..entry + 12].copy_from_slice(&(at as u32).to_be_bytes());
    program[entry + 12..entry + 16].copy_from_slice(&(cmap.len() as u32).to_be_bytes());
    // The `post` table's own spelling of the name, a Pascal string, lowercased in place.
    let spelt = b"\x07uni01CD";
    let spot = program.windows(spelt.len()).position(|w| w == spelt).expect("the post table spells the name");
    assert_eq!(program.windows(spelt.len()).filter(|w| w == spelt).count(), 1);
    program[spot..spot + spelt.len()].copy_from_slice(b"\x07uni01cd");

    let text_of = |encoding: &str| -> String {
        let codes: String = TEXT.chars().map(|c| format!("{:02X}", c as u8 - 29)).collect::<String>()
            + &format!("{SUFFIXED:02X}{UNI:02X}{UNNAMED:02X}{LIGATURE:02X}{LOWERCASE:02X}");
        let content = format!("BT /F1 14 Tf 10 40 Td <{codes}> Tj ET");
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 80] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()).into_bytes(),
            format!("<< /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+JetBrainsMono-Regular /FirstChar 0 /LastChar 255 /Widths [{}] /FontDescriptor 6 0 R {encoding}>>", vec!["600"; 256].join(" ")).into_bytes(),
            b"<< /Type /FontDescriptor /FontName /ABCDEF+JetBrainsMono-Regular /Flags 4 /FontBBox [-500 -300 1200 1000] /ItalicAngle 0 /Ascent 1020 /Descent -300 /CapHeight 730 /StemV 80 /FontFile2 7 0 R >>".to_vec(),
            [format!("<< /Length {} >>\nstream\n", program.len()).into_bytes(), program.clone(), b"\nendstream".to_vec()].concat(),
        ];
        let mut pdf = b"%PDF-1.3\n".to_vec();
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n", i + 1).into_bytes());
            pdf.extend(object);
            pdf.extend(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).into_bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").into_bytes());
        }
        pdf.extend(format!("trailer << /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).into_bytes());
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = r.filtered_text(0, crate::text::TextFilter::default()).expect("the page has text");
        page.glyphs.iter().map(|g| g.text.as_str()).collect()
    };
    assert_eq!(text_of(""), format!("Solid stateW{uni_char}?<=A"));
    // An encoding says what the codes are, so they read through it.
    assert_eq!(text_of("/Encoding /WinAnsiEncoding "), "6ROLGVWDWH=>?@A");
    // `/Differences` still names its code: 0x36 reads `A`, not the glyph's `S`.
    assert_eq!(text_of("/Encoding << /Differences [54 /A] >> "), format!("Aolid stateW{uni_char}?<=A"));
}

/// #1968: the highlight appearance other editors write, a transparency group whose content is
/// filled with `/BM /Multiply`, drew as an opaque block over the text. Every `/Group` form
/// got a layer of its own, so the Multiply blended with that layer's transparent backdrop
/// and the layer then covered the page. Vendored hayro-interpret patch: a group that is not
/// isolated (ISO 32000-2 §11.4.7: its elements composite with what is already on the page)
/// and is entered at full opacity, with no soft mask and Normal blending, has no backdrop of
/// its own to offer, so its content is drawn straight onto the page. An isolated group
/// (`/I true`) keeps its blank backdrop, and a group entered at partial opacity still gets
/// its layer so that opacity applies to the group as a whole.
#[test]
fn a_multiply_highlight_inside_a_transparency_group_keeps_the_text() {
    // `annots`: the form drawn as the highlight's appearance; `page`: drawn from the page
    // content instead, with the extra graphics state in front of the `Do`.
    let render = |group: &str, annots: &str, page: &str| {
        let content = format!("0 g 100 40 10 20 re f {page}");
        let form = "/GS0 gs 1 1 0 rg 15 35 105 30 re f";
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R {annots} /Resources << /XObject << /Fx 6 0 R >> /ExtGState << /Half << /ca 0.5 >> >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Annot /Subtype /Highlight /Rect [15 35 120 65] /QuadPoints [15 65 120 65 15 35 120 35] /C [1 1 0] /AP << /N 6 0 R >> >> endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [15 35 120 65] {group} /Resources << /ExtGState << /GS0 << /BM /Multiply /CA 1 /ca 1 >> >> >> /Length {} >> stream
{form}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len(),
            form.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{group}: {:?}", p.error);
        p
    };
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    let (white, black, yellow) = (vec![255, 255, 255, 255], vec![0, 0, 0, 255], vec![255, 255, 0, 255]);
    let annots = "/Annots [5 0 R]";
    let plain = "/Group << /S /Transparency /CS /DeviceRGB >>";
    let explicit = "/Group << /S /Transparency /CS /DeviceRGB /I false /K false >>";
    for group in [plain, explicit, ""] {
        for (annots, page) in [(annots, ""), ("", "/Fx Do")] {
            let p = render(group, annots, page);
            assert_eq!(px(&p, 30, 50), yellow, "{group} {page}: filled with the highlight colour");
            assert_eq!(px(&p, 105, 50), black, "{group} {page}: Multiply keeps the text underneath");
            assert_eq!(px(&p, 150, 50), white, "{group} {page}: outside the appearance");
        }
    }
    // Isolated: the group's own transparent backdrop is all the Multiply sees (§11.4.7).
    let p = render("/Group << /S /Transparency /CS /DeviceRGB /I true >>", annots, "");
    assert_eq!(px(&p, 105, 50), yellow, "an isolated group starts from a blank backdrop");
    // Entered at half opacity, the group is still composited as one: half yellow over white.
    let p = render(plain, "", "/Half gs /Fx Do");
    let half = px(&p, 30, 50);
    assert!(half[0] == 255 && half[1] == 255 && (120..=136).contains(&half[2]), "{half:?}");
    assert_eq!(px(&p, 150, 50), white);
}

#[test]
fn extracts_text_with_positions() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 60 >> stream
BT /F1 12 Tf 20 70 Td (Hello World) Tj 0 -30 Td (Second) Tj ET
endstream endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut r = PageRenderer::new(Arc::new(pdf.to_vec()), RenderConfig::default());
    let out = r.render(RenderRequest { page: 0, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(out.error.is_none(), "{:?}", out.error);
    let t = out.text.expect("text");
    assert_eq!(t.plain_text(), "Hello World\nSecond");
    // "H" sits at x=20, baseline y=70 (y-up) → view y ≈ 100-70 = 30 at the baseline.
    let h = &t.glyphs[0].rect;
    assert!((h[0] - 20.0).abs() < 0.5 && h[1] < 30.0 && h[3] > 30.0, "{h:?}");
    assert_eq!(t.find("world").len(), 1);
}

/// #2986: an optional content membership dictionary with a visibility expression (`/VE`,
/// ISO 32000-2 §8.11.2.2) shows its content only when the expression is true, and the
/// expression takes precedence over `/OCGs` and `/P`. It was ignored, so content under it
/// stayed visible when its layers were hidden. A malformed expression falls back to `/OCGs`.
#[test]
fn visibility_expressions_decide_what_a_membership_dictionary_shows() {
    let render = |ocmd: &str, off: &[i32]| {
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R 6 0 R] /D << /Order [5 0 R 6 0 R] >> >> >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Properties << /M1 7 0 R >> >> >> endobj
4 0 obj << /Length 44 >> stream
/OC /M1 BDC 1 0 0 rg 0 0 100 100 re f EMC
endstream endobj
5 0 obj << /Type /OCG /Name (A) >> endobj
6 0 obj << /Type /OCG /Name (B) >> endobj
7 0 obj {ocmd} endobj
trailer << /Root 1 0 R >>
%%EOF"
        );
        let layers = off.iter().map(|n| (*n, 0, false)).collect();
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig { layers: Arc::new(layers), ..Default::default() });
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag: 0, ..Default::default() });
        p.rgba[..4] == [255, 0, 0, 255]
    };
    let and = "<< /Type /OCMD /VE [/And 5 0 R 6 0 R] >>";
    assert!(render(and, &[]), "And: both on");
    assert!(!render(and, &[5]), "And: one off");
    let or = "<< /Type /OCMD /VE [/Or 5 0 R 6 0 R] >>";
    assert!(render(or, &[5]), "Or: one on");
    assert!(!render(or, &[5, 6]), "Or: both off");
    let not = "<< /Type /OCMD /VE [/Not 5 0 R] >>";
    assert!(!render(not, &[]), "Not: the group is on");
    assert!(render(not, &[5]), "Not: the group is off");
    let nested = "<< /Type /OCMD /VE [/And [/Not 5 0 R] 6 0 R] >>";
    assert!(render(nested, &[5]), "nested: A off, B on");
    assert!(!render(nested, &[]), "nested: A on");
    // /VE wins over /OCGs and /P.
    let both = "<< /Type /OCMD /OCGs [5 0 R] /P /AllOn /VE [/Not 5 0 R] >>";
    assert!(render(both, &[5]), "the expression, not /P, decides");
    // A malformed expression falls back to /OCGs and /P.
    // So is one naming an object that isn't a listed group: a missing one, or the page
    // (review on #2987).
    for bad in ["[/Xor 5 0 R]", "[/Not 5 0 R 6 0 R]", "[/And]", "[5 0 R]", "[/And (5)]", "[/Or 8 0 R]", "[/Or 3 0 R]"] {
        let ocmd = format!("<< /Type /OCMD /OCGs [5 0 R] /VE {bad} >>");
        assert!(render(&ocmd, &[]), "{bad}: /OCGs on");
        assert!(!render(&ocmd, &[5]), "{bad}: /OCGs off");
    }
    // Nesting past the limit is malformed too, and does not recurse without end.
    let deep = format!("<< /Type /OCMD /OCGs [5 0 R] /VE {}5 0 R{} >>", "[/Not ".repeat(41), "]".repeat(41));
    assert!(!render(&deep, &[5]), "too deep: /OCGs decides");
}

/// A shaded Type 3 glyph must use bounds in device coordinates at every position.
#[test]
fn shaded_type3_glyph_draws_at_multiple_positions() {
    let content = "BT /F 30 Tf 1 0 0 1 50 70 Tm (A) Tj 1 0 0 1 220 70 Tm (A) Tj ET";
    let glyph = "100 0 d0 0 0 100 100 re W n /S sh";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 150] /Resources << /Font << /F 5 0 R >> >> /Contents 4 0 R >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] /FontMatrix [0.01 0 0 0.01 0 0] /CharProcs << /A 6 0 R >> /Encoding << /Differences [65 /A] >> /FirstChar 65 /LastChar 65 /Widths [100] /Resources << /Shading << /S 7 0 R >> >> >> endobj
6 0 obj << /Length {} >> stream
{glyph}
endstream endobj
7 0 obj << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> /Extend [true true] >> endobj
trailer << /Root 1 0 R >>
%%EOF", content.len(), glyph.len()
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    for x in [65usize, 235] {
        let pixel = &page.rgba[(65 * 300 + x) * 4..][..4];
        assert!(pixel[0] < 240 && pixel[2] < 240 && pixel[1] < 10, "glyph at {x}: {pixel:?}");
    }
}

/// From `cargo xtask fuzz`: a Type 3 font without /Resources inherits the page's, where its
/// own name is defined, and its glyph shows text in itself (vendored patch:
/// `MAX_PAINT_NESTING`). Must terminate; a normal Type 3 glyph must still paint.
#[test]
fn self_referencing_type3_glyph_terminates() {
    let pdf = |proc_body: &str| {
        format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 31 >> stream
BT /F1 20 Tf 10 10 Td (A) Tj ET
endstream endobj
5 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /FirstChar 65 /LastChar 65 /Widths [1]
  /Encoding << /Differences [65 /a] >> /CharProcs << /a 6 0 R >> >> endobj
6 0 obj << /Length {} >> stream
{proc_body}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            proc_body.len()
        )
    };
    let render = |doc: String| {
        let mut r = PageRenderer::new(Arc::new(doc.into_bytes()), RenderConfig::default());
        r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() })
    };
    let looped = render(pdf("1 0 d0 BT /F1 1 Tf (A) Tj ET 0 0 1 1 re f"));
    assert_eq!((looped.width, looped.height), (40, 40));
    let plain = render(pdf("1 0 d0 0 0 1 1 re f"));
    assert!(plain.error.is_none(), "{:?}", plain.error);
    assert!(plain.rgba.as_chunks::<4>().0.iter().any(|p| p[0] < 128), "a normal Type 3 glyph still paints");
}

/// From the nightly `cargo xtask fuzz`: a Type 3 glyph that shows several glyphs of its own
/// font. The nesting cap bounds the depth but not the breadth: eight glyphs per glyph, sixteen
/// deep, is 8^16 paints. Vendored hayro-interpret patch: nested paints (forms, Type 3 glyphs,
/// tiling patterns inside one another) share a per-page budget.
#[test]
fn type3_glyphs_that_fan_out_into_themselves_finish() {
    let pdf = "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 53 >> stream
BT /F1 20 Tf 10 10 Td (A) Tj ET 1 0 0 rg 0 0 4 4 re f
endstream endobj
5 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /FirstChar 65 /LastChar 65 /Widths [1]
  /Encoding << /Differences [65 /a] >> /CharProcs << /a 6 0 R >> >> endobj
6 0 obj << /Length 48 >> stream
1 0 d0 BT /F1 1 Tf (AAAAAAAA) Tj ET 0 0 1 1 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf.as_bytes().to_vec()), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("a self-multiplying Type 3 glyph must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the rest of the page draws");
}

/// A symbol dictionary may hold as many pixels as the largest page bitmap. It was held to a
/// quarter of that, and the soft mask of a scanned drawing, one dictionary of 7,559 symbols, passed
/// it: refused, the mask left its picture drawn whole, which covered the page in noise (#6722).
#[test]
fn a_symbol_dictionary_holds_as_many_pixels_as_a_page() {
    let stream = |heights: &[u32]| {
        let mut stream = black_jbig2_page();
        jbig2_segment(&mut stream, 1, 0, &[], &wide_jbig2_dictionary(65535, heights));
        stream
    };
    assert!(jbig2_image_draws(&stream(&[1100])), "72,088,500 pixels, past 2^26");
    assert!(jbig2_image_draws(&stream(&[2047, 2048])), "268,365,825 pixels, within 2^28");
    assert!(!jbig2_image_draws(&stream(&[2048, 2049])), "268,496,895 pixels, past 2^28");
}

/// A symbol of width 0 holds no pixels, and still costs a bitmap's header: 5 KB of dictionaries of
/// them held 781 MB, with the bound counting pixels only.
#[test]
fn jbig2_symbols_without_pixels_count_towards_a_pages_bound() {
    let stream = |dictionaries: u32| {
        let mut stream = black_jbig2_page();
        let dictionary = zero_width_jbig2_dictionary(32767, true);
        for number in 1..=dictionaries {
            jbig2_segment(&mut stream, number, 0, &[], &dictionary);
        }
        stream
    };
    assert!(jbig2_image_draws(&stream(1)), "one dictionary fits");
    assert!(!jbig2_image_draws(&stream(44)), "44 × 32,767 headers are past the bound");
}

/// A symbol dictionary may retain its coding contexts for a later one, 73,728 bytes each time, and
/// 1.1 MB of dictionaries with no symbols, 103 KB behind Flate, held 2.89 GB.
#[test]
fn jbig2_retained_contexts_count_towards_a_pages_bound() {
    let stream = |dictionaries: u32| {
        let mut dictionary = vec![0x02, 0x00]; // arithmetic coding, contexts retained
        dictionary.extend_from_slice(&[3, 0xff, 0xfd, 0xff, 2, 0xfe, 0xfe, 0xfe]); // AT pixels
        dictionary.extend_from_slice(&[0; 8]); // exported, new
        let mut stream = black_jbig2_page();
        for number in 1..=dictionaries {
            jbig2_segment(&mut stream, number, 0, &[], &dictionary);
        }
        stream
    };
    assert!(jbig2_image_draws(&stream(1)), "one dictionary fits");
    assert!(!jbig2_image_draws(&stream(1000)), "a thousand don't");
}

/// New symbols count as they are decoded, whatever the dictionary exports: rows take a word at
/// least, so symbols of one column held 270 MiB within the bound on a dictionary's pixels, and
/// exporting none of them they were never counted at all.
#[test]
fn jbig2_new_symbols_count_towards_a_pages_bound() {
    let stream = |height: u32| {
        let mut stream = black_jbig2_page();
        jbig2_segment(&mut stream, 1, 0, &[], &narrow_jbig2_dictionary(65534, height));
        stream
    };
    assert!(jbig2_image_draws(&stream(100)), "65,534 symbols of 100 rows fit");
    assert!(!jbig2_image_draws(&stream(300)), "of 300 rows they don't");
}

/// With a small document limit, intermediate regions and unexported symbols can exercise the
/// same remaining-memory check without allocating large bitmaps.
#[test]
fn jbig2_new_symbols_are_held_to_what_a_page_has_left() {
    use hayro_syntax::object::{ObjectIdentifier, Stream, stream::ImageDecodeParams};
    use hayro_syntax::{DecodeLimits, Pdf};

    let decodes = |dictionary: &[u8], retain_regions: bool| {
        let mut stream = black_jbig2_page();
        if retain_regions {
            // A width-one region takes a word per row. The page allowance is two
            // 512-word bitmaps with headers, so these regions leave 144 words.
            jbig2_segment(&mut stream, 1, 36, &[], &jbig2_white_region(1, 512));
            jbig2_segment(&mut stream, 2, 36, &[], &jbig2_white_region(1, 368));
        }
        jbig2_segment(&mut stream, 3, 0, &[], dictionary);
        let pdf = Pdf::new_with_limits(jbig2_pdf(&stream, "/DeviceGray", "", b""), DecodeLimits::default().with_max_image_pixels(512)).unwrap();
        let image = pdf.xref().get::<Stream<'_>>(ObjectIdentifier::new(5, 0)).unwrap();
        let params = ImageDecodeParams { width: 16, height: 2, ..Default::default() };
        image.decoded_image(&params).is_ok()
    };
    for (small, large) in [
        (narrow_jbig2_dictionary(1, 100), narrow_jbig2_dictionary(1, 200)),
        (zero_width_jbig2_dictionary(1, false), zero_width_jbig2_dictionary(50, false)),
    ] {
        assert!(decodes(&large, false), "the dictionary fits by itself");
        assert!(decodes(&small, true), "the small dictionary fits in the remaining allowance");
        assert!(!decodes(&large, true), "the larger dictionary exceeds the remaining allowance");
    }
}

/// A class of no symbols has nothing to cut from its bitmap, and rows are charged by the symbol, so
/// decoding one would be rows for nothing: a thousand classes of 65,000 rows take a second, from a
/// dictionary of 4 KB. It isn't decoded, however many there are, and the symbol after them shows that
/// its bytes are stepped over.
#[test]
fn jbig2_classes_of_no_symbols_decode_no_bitmap() {
    let mut stream = black_jbig2_page();
    for number in 0..1_000 {
        jbig2_segment(&mut stream, number + 1, 0, &[], &empty_class_jbig2_dictionary(1024, 65_000));
    }
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(jbig2_image_draws(&stream));
    });
    // This takes milliseconds now and took a quarter of an hour, so a margin this wide can't fail on
    // a busy machine.
    assert_eq!(finished.recv_timeout(std::time::Duration::from_secs(120)), Ok(true));
}

/// One segment may refer to the same dictionary again and again, and collecting its symbols took a
/// pointer each: 65,535 references to a dictionary of 32,767 symbols, in a 78 KB stream, asked for
/// 17 GB. Vendored hayro-jbig2 patch: at most 2^20 symbols per segment, and 32 × 32,767 + 32 is
/// exactly that. All three segment kinds that take symbols are held to it: the text regions, whether
/// immediate or intermediate, and a dictionary that refers to others.
#[test]
fn jbig2_segments_referring_to_too_many_symbols_are_refused() {
    let mut text = jbig2_region_info(1, 1);
    text.extend_from_slice(&[0, 0]); // arithmetic coding, no refinement
    text.extend_from_slice(&[0; 4]); // no instances
    // A dictionary of no symbols of its own, exporting none of those it refers to.
    let dictionary = |symbols: u32| {
        let mut dictionary = vec![0x00, 0x01]; // Huffman, tables B.4, B.2, B.1, B.1
        dictionary.extend_from_slice(&[0; 8]); // exported, new
        let mut bits = Bits::default();
        bits.table_b1(symbols); // the first export run, not exported, is all of them
        dictionary.extend_from_slice(&bits.bytes);
        dictionary
    };
    let stream = |kind: u8, small: usize, data: &[u8]| {
        let mut stream = black_jbig2_page();
        jbig2_segment(&mut stream, 1, 0, &[], &zero_width_jbig2_dictionary(32767, true));
        jbig2_segment(&mut stream, 2, 0, &[], &zero_width_jbig2_dictionary(32, true));
        let mut refs = vec![1u8; 32];
        refs.extend(std::iter::repeat_n(2u8, small));
        jbig2_segment(&mut stream, 3, kind, &refs, data);
        stream
    };
    let limit = 1 << 20;
    for (what, kind, allowed, past) in [
        ("immediate text region", 6, text.clone(), text.clone()),
        ("intermediate text region", 4, text.clone(), text.clone()),
        ("symbol dictionary", 0, dictionary(limit), dictionary(limit + 32)),
    ] {
        assert!(jbig2_image_draws(&stream(kind, 1, &allowed)), "{what}: 2^20 symbols are allowed");
        assert!(!jbig2_image_draws(&stream(kind, 2, &past)), "{what}: 32 more aren't");
    }
}

/// From `cargo xtask fuzz`: one changed byte in a symbol dictionary's arithmetic-coded data
/// hung the renderer. Two of its loops can stop advancing: an export run of length 0, and a
/// height class whose first width is already the end-of-class marker. Past the end of its
/// data the decoder can return those for ever. Vendored hayro-jbig2 patch: at most one height
/// class per new symbol and `2 × symbols + 1` export runs, each plus `EXTRA_EMPTY_STEPS`.
/// These synthetic dictionaries (two new symbols each, a few bytes of arbitrary data) decode
/// the same way. In the second every class after the first symbol adds 13 to the height, so it
/// only fails when the height overflows `u32`, after 330 million empty classes (about five
/// seconds; a delta of 0 would never end). The page draws it as twenty images, so that the
/// stall without the patch is well past the timeout on any machine.
#[test]
fn jbig2_symbol_dictionaries_that_never_advance_terminate() {
    for (what, data, copies) in
        [("zero-length export runs", &[0x05, 0x70, 0x05, 0x14, 0x02, 0x1d, 0x56, 0x3f][..], 1), ("empty height classes", &[0x06, 0x99][..], 20)]
    {
        // Embedded JBIG2 segments (ISO 14492 §7.2): page information, then a symbol dictionary.
        let mut jbig2 = Vec::new();
        let mut segment = |number: u32, kind: u8, data: &[u8]| {
            jbig2.extend_from_slice(&number.to_be_bytes());
            jbig2.extend_from_slice(&[kind, 0, 1]);
            jbig2.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
            jbig2.extend_from_slice(data);
        };
        let mut page = Vec::new();
        page.extend_from_slice(&8u32.to_be_bytes());
        page.extend_from_slice(&8u32.to_be_bytes());
        page.extend_from_slice(&[0; 8]); // resolution
        page.extend_from_slice(&[0, 0, 0]); // flags, striping
        segment(0, 48, &page);
        let mut dictionary = vec![0, 0]; // arithmetic coding, template 0, no refinement
        dictionary.extend_from_slice(&[3, 0xff, 0xfd, 0xff, 2, 0xfe, 0xfe, 0xfe]); // AT pixels
        dictionary.extend_from_slice(&1u32.to_be_bytes()); // exported symbols
        dictionary.extend_from_slice(&2u32.to_be_bytes()); // new symbols
        dictionary.extend_from_slice(data);
        segment(1, 0, &dictionary);
        // Each copy is its own image XObject (5, 6, …), all drawn by the page.
        let images: Vec<usize> = (5..5 + copies).collect();
        let mut content: String = images.iter().map(|n| format!("q 20 0 0 20 5 5 cm /Im{n} Do Q ")).collect();
        content.push_str("1 0 0 rg 0 0 4 4 re f");
        let names: String = images.iter().map(|n| format!("/Im{n} {n} 0 R ")).collect();
        let mut pdf = format!("%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << {names}>> >> >> endobj\n").into_bytes();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n", content.len()).as_bytes());
        for n in &images {
            pdf.extend_from_slice(
                format!("{n} 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 8 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode /Length {} >> stream\n", jbig2.len())
                    .as_bytes(),
            );
            pdf.extend_from_slice(&jbig2);
            pdf.extend_from_slice(b"\nendstream endobj\n");
        }
        pdf.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
            let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
        });
        let page = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("{what}: a JBIG2 symbol dictionary must not stall the renderer"));
        assert!(page.error.is_none(), "{what}: {:?}", page.error);
        assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "{what}: the rest of the page draws");
    }
}

/// #2946: ScanSoft PDF Create! writes the `post` table version of every font it embeds with
/// its 16-bit halves swapped (`00 00 00 03` for 3.0). Such a font must still be used, drawing
/// exactly as with a correct version; a version that is neither (9.0) is still refused and
/// drawn with a substitute, as before.
#[test]
fn a_font_whose_post_version_has_swapped_halves_is_still_used() {
    let font = include_bytes!("../../../../../assets/fonts/JetBrainsMono-Regular.ttf");
    // The `post` table's offset, from the table directory.
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let post = (0..tables)
        .map(|i| &font[12 + 16 * i..28 + 16 * i])
        .find(|e| &e[..4] == b"post")
        .map(|e| u32::from_be_bytes([e[8], e[9], e[10], e[11]]) as usize)
        .expect("the test font has a post table");
    let render_with = |version: [u8; 4], encoding: &str| -> Vec<u8> {
        let mut program = font.to_vec();
        program[post..post + 4].copy_from_slice(&version);
        let content = b"BT /F1 28 Tf 10 40 Td (Hamburg 0123) Tj ET";
        let widths = vec!["600"; 95].join(" ");
        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 80] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
            [format!("<< /Length {} >>\nstream\n", content.len()).into_bytes(), content.to_vec(), b"\nendstream".to_vec()].concat(),
            format!("<< /Type /Font /Subtype /TrueType /BaseFont /JetBrainsMono-Regular /FirstChar 32 /LastChar 126 /Widths [{widths}] /FontDescriptor 6 0 R /Encoding {encoding} >>").into_bytes(),
            b"<< /Type /FontDescriptor /FontName /JetBrainsMono-Regular /Flags 32 /FontBBox [-1000 -300 1000 1000] /ItalicAngle 0 /Ascent 1020 /Descent -300 /CapHeight 730 /StemV 80 /FontFile2 7 0 R >>".to_vec(),
            [format!("<< /Length {} >>\nstream\n", program.len()).into_bytes(), program, b"\nendstream".to_vec()].concat(),
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            pdf.extend_from_slice(o);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
        for o in offsets {
            pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
        let page = PageRenderer::new(Arc::new(pdf), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 2.0,
            tag: 0,
            preview: false,
        });
        assert!(page.error.is_none(), "{:?}", page.error);
        page.rgba.to_vec()
    };
    let render = |version: [u8; 4]| render_with(version, "/WinAnsiEncoding");
    let correct = render([0, 3, 0, 0]);
    assert_eq!(render([0, 0, 0, 3]), correct, "3.0 with swapped halves draws with the embedded font");
    assert_eq!(render([0, 0, 0, 2]), render([0, 2, 0, 0]), "2.0 with swapped halves too");
    assert_ne!(render([0, 9, 0, 0]), correct, "an unknown version is still refused");
    // A /Differences name only the font's own post table knows (W's alternate, `W.cv07`)
    // is found through a swapped 2.0 table too (review on #2949).
    let alternate = |version: [u8; 4]| render_with(version, "<< /BaseEncoding /WinAnsiEncoding /Differences [72 /W.cv07] >>");
    assert_ne!(alternate([0, 2, 0, 0]), render([0, 2, 0, 0]), "the alternate W draws instead of H");
    assert_eq!(alternate([0, 0, 0, 2]), alternate([0, 2, 0, 0]), "and also with swapped halves");
}

/// A font dictionary whose `/Subtype` is missing or the empty name is read as a Type 1 font,
/// so its `/BaseFont` picks the face (vendored hayro-interpret patch 94). `/Subtype` is required
/// (ISO 32000-2 Table 109), but such a `/Courier-Bold` was drawn in the Helvetica fallback,
/// shifting its columns (PDFBOX-1988).
#[test]
fn a_font_without_a_subtype_is_drawn_by_its_base_font() {
    let render = |subtype: &str, base_font: &str| {
        let resources = format!("<< /Font << /F1 << /Type /Font {subtype} /BaseFont /{base_font} >> >> >>");
        render_first_page(image_cache_pdf("BT /F1 20 Tf 5 25 Td (iiiiii) Tj ET", &resources, &[])).rgba.to_vec()
    };
    let courier = render("/Subtype /Type1", "Courier-Bold");
    assert_ne!(courier, render("/Subtype /Type1", "Helvetica"), "Courier Bold and Helvetica differ");
    assert_eq!(render("/Subtype /", "Courier-Bold"), courier, "an empty /Subtype");
    assert_eq!(render("", "Courier-Bold"), courier, "no /Subtype");
}

/// An embedded CMap whose codes are all two bytes long (codespace `<0000> <FFFF>`) and whose
/// mappings are written as `bfchar` reads `<2041>` as the one code 0x2041 (ISO 32000-2
/// §9.7.6.2: the codespace ranges decide how many bytes form a code). It drew as two
/// glyphs: the lone first byte 0x20 matched the two-byte entry `<0020>` (PDFBOX-1282,
/// `Characters_Arial.pdf` page 3, codes 0x20AC to 0xFFFC). Vendored hayro-cmap patch 4.
#[test]
fn a_bfchar_cmap_reads_codes_of_its_codespace_length() {
    let font = include_bytes!("../../../../../assets/fonts/JetBrainsMono-Regular.ttf");
    let render = |encoding: &str, text: &str| -> Vec<u8> {
        let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap
/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def
/CMapName /Test-H def /CMapType 1 def
1 begincodespacerange <0000> <FFFF> endcodespacerange
3 beginbfchar <0020> <0005> <0041> <0006> <2041> <0024> endbfchar
endcmap CMapName currentdict /CMap defineresource pop end end";
        let resources = format!(
            "<< /Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /JetBrainsMono-Regular /Encoding {encoding}              /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /JetBrainsMono-Regular              /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 600 /CIDToGIDMap /Identity              /FontDescriptor << /Type /FontDescriptor /FontName /JetBrainsMono-Regular /Flags 4 /FontBBox [-1000 -300 1000 1000]              /ItalicAngle 0 /Ascent 1020 /Descent -300 /CapHeight 730 /StemV 80 /FontFile2 5 0 R >> >>] >> >> >>"
        );
        let content = format!("BT /F1 40 Tf 10 20 Td {text} Tj ET");
        let font_dict = format!("<< /Length {} >>", font.len());
        let cmap_dict = format!(
            "<< /Type /CMap /CMapName /Test-H /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /Length {} >>",
            cmap.len()
        );
        let page = render_first_page(image_cache_pdf(&content, &resources, &[(&font_dict, font), (&cmap_dict, cmap)]));
        page.rgba.to_vec()
    };
    let blank = render("/Identity-H", "<>");
    let reference = render("/Identity-H", "<0024>");
    assert_ne!(reference, blank, "the reference glyph draws");
    assert_eq!(render("6 0 R", "<2041>"), reference, "<2041> is one code, CID 0x24");
    assert_ne!(render("/Identity-H", "<00050006>"), reference, "the two-glyph misreading looks different");
}

/// The text of a cut page says so too (#623): what was extracted is incomplete, and a page
/// read whole is not marked.
#[test]
fn cut_content_marks_the_pages_text_incomplete() {
    let text_of = |pdf: Vec<u8>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
            let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false }));
        });
        rx.recv_timeout(std::time::Duration::from_secs(60)).expect("text extraction must not stall")
    };
    let bomb = zlib_zeros(hayro::hayro_syntax::MAX_DECODED_STREAM + (32 << 20));
    let page = text_of(one_page_pdf(&bomb, "/Filter /FlateDecode"));
    assert!(page.error.is_none(), "{:?}", page.error);
    assert!(page.text.as_ref().is_some_and(|t| t.truncated), "the text says it is incomplete");
    assert!(page.warnings.contains(&RenderWarning::ContentTruncated), "and the page says so");
    let page = text_of(one_page_pdf(b"1 0 0 rg 0 0 4 4 re f", ""));
    assert!(page.text.as_ref().is_some_and(|t| !t.truncated), "a page read whole is not marked");
    assert!(page.warnings.is_empty());
}

/// A form that reaches itself through a tiling pattern it fills with, or a Type 3 glyph it
/// shows, is not drawn inside itself either: the pattern cell or the glyph procedure is
/// interpreted in a context of its own, which still knows the form is being drawn. The form
/// paints a blue square, then fills a square 20 units to its right with the pattern, or shows
/// the glyph there, whose content draws the form. Vendored patch: hayro-interpret
/// `Context::enter_form` (89).
#[test]
fn a_form_that_reaches_itself_through_a_pattern_or_a_glyph_is_drawn_once() {
    let cell = "q 1 0 0 1 20 0 cm /X0 Do Q";
    let pattern = format!(
        "7 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 200 40] /XStep 200 /YStep 40 /Resources << /XObject << /X0 5 0 R >> >> /Length {} >> stream\n{cell}\nendstream endobj\n",
        cell.len()
    );
    let glyph = "0 0 d0 /X0 Do";
    let glyph = format!(
        "7 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 200 40] /FontMatrix [1 0 0 1 0 0] /CharProcs << /a 8 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [10] /Resources << /XObject << /X0 5 0 R >> >> >> endobj\n8 0 obj << /Length {} >> stream\n{glyph}\nendstream endobj\n",
        glyph.len()
    );
    let cases = [
        ("a tiling pattern", "/Resources << /Pattern << /P0 7 0 R >> >>", "0 0 1 rg 0 0 10 10 re f /Pattern cs /P0 scn 20 0 10 10 re f", pattern),
        ("a Type 3 glyph", "/Resources << /Font << /T3 7 0 R >> >>", "0 0 1 rg 0 0 10 10 re f BT /T3 1 Tf 20 0 Td (a) Tj ET", glyph),
    ];
    for (what, resources, draw, extra) in cases {
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 40] /Contents 4 0 R /Resources << /XObject << /X0 5 0 R >> >> >> endobj\n4 0 obj << /Length 7 >> stream\n/X0 Do\nendstream endobj\n".to_vec();
        pdf.extend_from_slice(
            format!(
                "5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 200 40] {resources} /Length {} >> stream\n{draw}\nendstream endobj\n",
                draw.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(extra.as_bytes());
        pdf.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{what}: {:?}", page.error);
        assert_eq!(rgb_at(&page.rgba, 200, 5, 35), [0, 0, 255], "{what}: the form draws");
        assert_eq!(rgb_at(&page.rgba, 200, 25, 35), [255, 255, 255], "{what}: the form is not drawn inside itself");
    }
}

/// From the nightly `cargo xtask fuzz`: an embedded Type 1 font program holding a long run of
/// integers. read-fonts 0.39 (through skrifa 0.42) looked ahead after every integer by
/// parsing the next token, which looked ahead again, recursing through the whole run: a long
/// run hung, and 20,000 numbers overflowed the stack and aborted the process. Fixed upstream:
/// the vendored hayro-interpret now uses skrifa 0.47 (read-fonts 0.44).
#[test]
fn type1_font_programs_with_long_runs_of_numbers_load_quickly() {
    let mut font = b"%!PS-AdobeFont-1.0: Fuzz 001\n/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n".to_vec();
    for _ in 0..20_000 {
        font.extend_from_slice(b"1 ");
    }
    let content = b"BT /F1 12 Tf 5 20 Td (Hi) Tj ET 1 0 0 rg 0 0 4 4 re f";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
    pdf.extend_from_slice(content);
    pdf.extend_from_slice(b"\nendstream endobj\n5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Fuzz /FontDescriptor 6 0 R >> endobj\n");
    pdf.extend_from_slice(b"6 0 obj << /Type /FontDescriptor /FontName /Fuzz /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /FontFile 7 0 R >> endobj\n");
    pdf.extend_from_slice(format!("7 0 obj << /Length {} /Length1 {} /Length2 0 /Length3 0 >> stream\n", font.len(), font.len()).as_bytes());
    pdf.extend_from_slice(&font);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("a Type 1 font must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the rest of the page draws");
}

/// Type 3 glyph images used to be sampled bicubically (`ImageQuality::High`) whatever their
/// `/Interpolate`, which blends the nearest pre-resize back in. The glyph is 4.6 × 2.3 pixels
/// and its image pre-resizes to 5 × 3, so the final draw samples fractionally and bicubic
/// filtering would blend palette colours. Interior pixels must stay palette colours unless the
/// image asks for interpolation.
#[test]
fn non_interpolated_type3_glyph_images_are_not_smoothed_when_minified() {
    let palette: [[u8; 3]; 8] = [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0], [255, 0, 255], [0, 255, 255]];
    let data = hex(&block_source(palette).concat());
    let render = |interp: &str| {
        let content = "BT /F1 1 Tf 0 0.7 Td (A) Tj ET";
        let glyph = "4.6 0 d0 q 4.6 0 0 2.3 0 0 cm /Im0 Do Q";
        let pdf = format!(
            "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 5 3] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [1 0 0 1 0 0] /FirstChar 65 /LastChar 65 /Widths [5] /Encoding << /Differences [65 /a] >> /CharProcs << /a 6 0 R >> /Resources << /XObject << /Im0 7 0 R >> >> >> endobj\n\
                 6 0 obj << /Length {} >> stream\n{glyph}\nendstream endobj\n\
                 7 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 {interp}/Filter /ASCIIHexDecode /Length {} >> stream\n{data}>\nendstream endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF\n",
            content.len(),
            glyph.len(),
            data.len() + 1
        );
        let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
        assert!(page.error.is_none(), "{:?}", page.error);
        assert_eq!((page.width, page.height), (5, 3));
        page
    };
    // The glyph fully covers columns 0–3 and rows 0–1.
    let interior = |p: &RenderedPage| -> Vec<[u8; 3]> {
        (0..2).flat_map(|y| (0..4).map(move |x| (y * 5 + x) * 4)).map(|i| [p.rgba[i], p.rgba[i + 1], p.rgba[i + 2]]).collect()
    };

    let omitted = render("");
    for px in interior(&omitted) {
        assert!(palette.contains(&px), "non-interpolated glyph image was smoothed to {px:?}");
    }
    let enabled = render("/Interpolate true ");
    assert!(interior(&enabled).iter().any(|px| !palette.contains(px)), "/Interpolate true glyph image should still be sampled bicubically");
}

/// From `cargo xtask fuzz`: a CID font whose /W range spans every u32 inserted billions of
/// widths (vendored hayro-interpret patch: `MAX_CID`). Must finish quickly.
#[test]
fn huge_cid_width_ranges_terminate() {
    let pdf = "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 40] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 35 >> stream
BT /F1 12 Tf 10 10 Td <0041> Tj ET
endstream endobj
5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /Helvetica /Encoding /Identity-H /DescendantFonts [6 0 R] >> endobj
6 0 obj << /Type /Font /Subtype /CIDFontType2 /BaseFont /Helvetica /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>
  /FontDescriptor 7 0 R /W [0 4294967295 500] /W2 [0 4294967295 -1000 250 880] >> endobj
7 0 obj << /Type /FontDescriptor /FontName /Helvetica /Flags 32 /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf.as_bytes().to_vec()), RenderConfig::default());
        let px = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        let text = r.render(RenderRequest { page: 0, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        let _ = tx.send((px.error, text.error));
    });
    let (px, text) = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("rendering a huge /W range must not hang");
    assert!(px.is_none() && text.is_none(), "{px:?} {text:?}");
}

/// Simple-font widths (vendored hayro-interpret patch to `read_widths`): an entry of /Widths
/// that isn't a number ended the array, so every later code lost its width, and a /LastChar
/// below /FirstChar (or one that overflowed) made the whole font fail to load, replaced by a
/// standard font. MuPDF, Poppler, PDFium and pdf.js skip just that entry and keep the font.
#[test]
fn malformed_simple_font_widths_keep_later_widths_and_the_font() {
    let render = |widths: &str| {
        let mut r = PageRenderer::new(Arc::new(type3_boxes(widths)), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{widths}: {:?}", p.error);
        p
    };
    // Glyph boxes span x 22..28 plus 12 pt per advance, and y 46..60 (y down).
    let inked = |p: &RenderedPage, x: u32| (47..59).all(|y| p.rgba[((y * p.width + x) * 4) as usize] < 64);
    for widths in [
        "/FirstChar 65 /LastChar 66 /Widths [600 600]",
        "/FirstChar 65 /LastChar 66 /Widths [null 600]",
        "/FirstChar 65 /LastChar 66 /Widths [/W 600]",
    ] {
        let p = render(widths);
        assert!([25, 37, 49, 61].iter().all(|x| inked(&p, *x)), "{widths}: each B advances 600");
        assert!(!inked(&p, 31), "{widths}");
    }
    for widths in ["/FirstChar 66 /LastChar 65 /Widths [600 600]", "/FirstChar 4294967295 /LastChar 66 /Widths [600 600]"] {
        let p = render(widths);
        // The font's own box, drawn without advances (no width applies), not a stand-in font.
        assert!(inked(&p, 23) && inked(&p, 27), "{widths}: the Type 3 glyph is drawn");
        assert!(!inked(&p, 37), "{widths}: no width, no advance");
    }
}

/// Simple-font widths (vendored hayro-interpret patch to `read_widths`): /FirstChar sized an
/// allocation, one entry per code below it, before any width was read. 50,000,000 already
/// took 276 MB; 4294967295 asks for 34 GB. Codes of a simple font stop at 255.
#[test]
fn huge_simple_font_first_char_terminates() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(type3_boxes("/FirstChar 4294967295 /LastChar 4294967295 /Widths [600]")), RenderConfig::default());
        let px = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        let text = r.render(RenderRequest { page: 0, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        let _ = tx.send((px, text.error));
    });
    let (px, text) = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("a huge /FirstChar must not exhaust memory");
    assert!(px.error.is_none() && text.is_none(), "{:?} {text:?}", px.error);
    assert!(px.rgba[((50 * px.width + 25) * 4) as usize] < 64, "the glyph is drawn");
}

/// Comma-below letters in non-embedded standard fonts (vendored hayro-interpret patch to
/// `StandardKind`). The stand-ins have neither these letters nor a `commaaccent` to build
/// them from, so Romanian ș Ș (a form laid out from its XFA template names `/scommaaccent`)
/// and Latvian ķ ļ ņ ŗ Ģ drew nothing, and ț Ț drew a cedilla. Each is now its letter with a
/// comma under it, apart from the letter and inside the descender, whichever name the font
/// gives it: the glyph list calls the Latvian letters `/Kcedilla`…, and `uni` names say only
/// the code point.
#[test]
fn comma_below_letters_in_standard_fonts_draw_a_comma_under_the_letter() {
    let pairs = [
        ("s", "uni0219"),
        ("t", "uni021B"),
        ("T", "uni021A"),
        ("K", "uni0136"),
        ("k", "kcedilla"),
        ("G", "uni0122"),
        ("G", "Gcedilla"),
        ("R", "uni0156"),
        ("s", "scommaaccent"),
        ("S", "Scommaaccent"),
        ("t", "tcommaaccent"),
        ("T", "Tcommaaccent"),
        ("k", "kcommaaccent"),
        ("K", "Kcommaaccent"),
        ("l", "lcommaaccent"),
        ("L", "Lcommaaccent"),
        ("n", "ncommaaccent"),
        ("N", "Ncommaaccent"),
        ("r", "rcommaaccent"),
        ("R", "Rcommaaccent"),
        ("G", "Gcommaaccent"),
    ];
    let letters: Vec<&str> = pairs.iter().flat_map(|(base, accented)| [*base, *accented]).collect();
    let (size, baseline) = (40u32, 60u32);
    for font in ["Helvetica", "Times-Roman", "Courier", "Helvetica-BoldOblique"] {
        let mut content = String::new();
        for i in 0..letters.len() {
            content.push_str(&format!("BT /F1 {size} Tf {} {} Td <{:02X}> Tj ET\n", 10 + 40 * i, 80 - baseline, 1 + i));
        }
        let differences = letters.iter().map(|n| format!("/{n}")).collect::<Vec<_>>().join(" ");
        let pdf = format!(
            "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 {} 80] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}endstream endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /{font}
  /Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [1 {differences}] >> >> endobj
trailer << /Root 1 0 R >>
%%EOF",
            20 + 40 * letters.len(),
            content.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{font}: {:?}", p.error);
        // The rows (y down) of the i-th letter that have dark pixels.
        let ink_rows = |i: u32| -> Vec<u32> {
            (0..p.height).filter(|y| ((8 + 40 * i)..(48 + 40 * i).min(p.width)).any(|x| p.rgba[((y * p.width + x) * 4) as usize] < 128)).collect()
        };
        for (pair, (_, name)) in pairs.iter().enumerate() {
            let (base, accented) = (ink_rows(2 * pair as u32), ink_rows(2 * pair as u32 + 1));
            let (Some(&base_bottom), Some(&bottom)) = (base.last(), accented.last()) else {
                panic!("{font} {name}: draws nothing ({} rows of its base letter)", base.len());
            };
            assert!(bottom > base_bottom + 2, "{font} {name}: a mark hangs below the letter ({bottom} vs {base_bottom})");
            assert!(
                (base_bottom + 1..bottom).any(|y| !accented.contains(&y)),
                "{font} {name}: the mark is apart from the letter, a comma and not a cedilla"
            );
            assert!(bottom < baseline + size * 3 / 10, "{font} {name}: the comma stays within the descender ({bottom})");
        }
    }
}

#[test]
fn raw_crop_unit_floor_reciprocal_does_not_trigger_letter_fallback() {
    for unit in [1.0, 41.0, 47.0] {
        let bytes = raw_crop_unit_pdf(unit, 0, [0.0, 0.0, 0.01, 0.01], None);
        let pdf = Pdf::new(Arc::new(bytes.clone())).expect("ordinary small crop");
        let page = pdf.pages().first().expect("one page");
        let (width, height) = page.base_dimensions();
        // In f32, the nearest reciprocal of 41 or 47 multiplies back to 0.99999994.
        assert!(width * page.user_unit() >= 1.0 && height * page.user_unit() >= 1.0, "unit={unit}: floor must not round below one physical point");
        let info = crate::inspect(Arc::new(bytes), None).expect("inspect the same small crop");
        let page = &info.pages[0];
        assert!(
            (1.0..=1.000001).contains(&page.width) && (1.0..=1.000001).contains(&page.height),
            "unit={unit}: one-point floor must not become a Letter placeholder: {} by {}",
            page.width,
            page.height
        );
        assert!(info.warnings.is_empty(), "{:?}", info.warnings);
    }
}

#[test]
fn raw_crop_unit_floor_preserves_nearly_zero_fallback() {
    for unit in [1.0, 4096.0, 75000.0] {
        for side in [0.0, 0.0001] {
            let bytes = raw_crop_unit_pdf(unit, 0, [0.0, 0.0, side, side], None);
            let pdf = Pdf::new(Arc::new(bytes)).expect("existing degenerate-page fallback");
            let page = pdf.pages().first().expect("one page");
            // The raw fallback is US Letter (hayro-syntax patch 44), then scales by the page unit.
            let expected = (612.0, 792.0);
            assert_eq!(page.base_dimensions(), expected, "unit={unit}, raw side={side}");
            assert_eq!(page.render_dimensions(), (expected.0 * unit as f32, expected.1 * unit as f32));
        }
    }
}

/// A patterned stencil mask in a Type 3 glyph is shrunk by area averaging, as it is outside
/// one (#4800): the glyph's own image rules are for its images, not for the coverage that cuts
/// the pattern. Here a one-column stroke of an 8-column stencil, drawn 4 pixels wide, is a
/// half-covered red; nearest-neighbour would read columns 1, 3, 5 and 7 and miss it.
#[test]
fn a_patterned_stencil_mask_in_a_type3_glyph_keeps_thin_strokes() {
    let content = "BT /Pattern cs /P scn /T3 1 Tf 0 0 Td (a) Tj ET";
    let glyph = "400 0 0 0 400 100 d1 q 400 0 0 100 0 0 cm /Im0 Do Q";
    let tile = "1 0 0 rg 0 0 10 10 re f";
    let pdf = format!(
        "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 4 1] /Contents 4 0 R /Resources << /Font << /T3 6 0 R >> /Pattern << /P 8 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true /Filter /ASCIIHexDecode /Length 3 >> stream
DF>
endstream endobj
6 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 400 100] /FontMatrix [0.01 0 0 0.01 0 0] /CharProcs << /a 7 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [400] /Resources << /XObject << /Im0 5 0 R >> >> >> endobj
7 0 obj << /Length {} >> stream
{glyph}
endstream endobj
8 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length {} >> stream
{tile}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len(),
        glyph.len(),
        tile.len()
    );
    let page = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default()).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        scale: 1.0,
        ..Default::default()
    });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (4, 1));
    let px = page.rgba.as_chunks::<4>().0.to_vec();
    let [r, g, b, _] = px.get(1).copied().unwrap_or_default();
    assert!(r >= 254 && g.abs_diff(128) <= 1 && b == g, "half-covered red over white, got {px:?}");
    assert_eq!(px.get(3), Some(&[255, 255, 255, 255]), "{px:?}");
}

/// A Japanese CID font that isn't embedded (Adobe-Japan1, as `HeiseiMin-W3` with
/// `UniJIS-UCS2-H` in #260's test file) drew nothing: hayro's substitutes for fonts that
/// aren't embedded are Latin-only. With craft-fonts (the build input release builds embed),
/// such text now draws in a Japanese face; without it, nothing changes.
#[test]
fn non_embedded_japanese_cid_fonts_draw_with_a_craft_fonts_face() {
    let pdf = |base_font: &str| {
        let content = "BT /F1 40 Tf 5 15 Td <65E5672C> Tj ET";
        format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /{base_font} /Encoding /UniJIS-UCS2-H /DescendantFonts [6 0 R] >> endobj
6 0 obj << /Type /Font /Subtype /CIDFontType0 /BaseFont /{base_font} /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >>
  /FontDescriptor 7 0 R /DW 1000 >> endobj
7 0 obj << /Type /FontDescriptor /FontName /{base_font} /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 700 /StemV 80 >> endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        )
    };
    for base_font in ["HeiseiMin-W3", "HeiseiKakuGo-W5"] {
        let mut r = PageRenderer::new(Arc::new(pdf(base_font).into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{base_font}: {:?}", p.error);
        let inked = p.rgba.as_chunks::<4>().0.iter().filter(|c| c[0] < 128).count();
        if fonts::document_japanese_font().is_none() {
            eprintln!("built without craft-fonts (CRAFT_FONTS_DIR unset): no Japanese face to check");
            continue;
        }
        // 日本 at 40 pt covers a few hundred dark pixels; a blank or missing-glyph run doesn't.
        assert!(inked > 300, "{base_font}: 日本 is drawn ({inked} dark pixels)");
    }
}

#[test]
fn japanese_substitute_spaces_keep_pdf_widths_and_unicode() {
    if fonts::document_japanese_font().is_none() {
        eprintln!("built without craft-fonts (CRAFT_FONTS_DIR unset): no Japanese face to check");
        return;
    }
    for (widths, second_x) in [("/W [231 [500]]", 50), ("", 70)] {
        let pdf = japanese_spacing_pdf("BT /F1 20 Tf 10 30 Td <65E500200020672C> Tj ET", widths);
        let out = render_first_page(pdf.clone());
        // 日 advances 20 pt; each space advances 10 pt (/W) or 20 pt (/DW).
        // A second independent text matrix pins 本 at the expected original PDF position.
        let reference = format!("BT /F1 20 Tf 1 0 0 1 10 30 Tm <65E5> Tj 1 0 0 1 {second_x} 30 Tm <672C> Tj ET");
        let expected = render_first_page(japanese_spacing_pdf(&reference, widths));
        assert!(expected.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[0] < 128), "the Japanese control must draw ink");
        assert!(out.rgba.as_ref() == expected.rgba.as_ref(), "spaces must be blank without changing {widths:?} advances");
        let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let text = renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() });
        assert!(text.error.is_none(), "{:?}", text.error);
        let glyphs: String = text.text.unwrap().glyphs.iter().map(|glyph| glyph.text.as_str()).collect();
        assert_eq!(glyphs, "日\u{2002}\u{2002}本", "glyph substitution must not rewrite Unicode");
    }
}

/// 𠮷 (U+20BB7, Adobe-Japan1 CID 13706) in a non-embedded Japanese font: neither craft-fonts
/// substitute has it, and hayro drew the substitute's glyph 13706 instead, which is
/// unrelated (in BIZ UDPGothic, "Ｑ"). It draws the substitute's .notdef now, while 吉, which
/// the substitutes have, still draws.
#[test]
fn cids_a_substitute_lacks_are_not_drawn_as_other_glyphs() {
    if fonts::document_japanese_font().is_none() {
        eprintln!("built without craft-fonts (CRAFT_FONTS_DIR unset): no Japanese face to check");
        return;
    }
    let render = |base_font: &str, encoding: &str, code: &str| {
        let content = format!("BT /F1 40 Tf 5 15 Td <{code}> Tj ET");
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 60 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /{base_font} /Encoding /{encoding} /DescendantFonts [6 0 R] >> endobj
6 0 obj << /Type /Font /Subtype /CIDFontType0 /BaseFont /{base_font} /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >>
  /FontDescriptor 7 0 R /DW 1000 >> endobj
7 0 obj << /Type /FontDescriptor /FontName /{base_font} /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 700 /StemV 80 >> endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{base_font} <{code}>: {:?}", p.error);
        p.rgba
    };
    let inked = |rgba: &[u8]| rgba.as_chunks::<4>().0.iter().filter(|c| c[0] < 128).count();
    for base_font in ["HeiseiMin-W3", "HeiseiKakuGo-W5"] {
        let notdef = render(base_font, "Identity-H", "0000");
        let missing = render(base_font, "UniJIS-UTF16-H", "D842DFB7");
        let covered = render(base_font, "UniJIS-UTF16-H", "5409");
        assert!(missing == notdef, "{base_font}: 𠮷 draws .notdef ({} dark pixels, .notdef {})", inked(&missing), inked(&notdef));
        assert!(inked(&covered) > 300 && covered != notdef, "{base_font}: 吉 is drawn ({} dark pixels)", inked(&covered));
    }
}

#[test]
fn japanese_font_names_pick_mincho_or_gothic() {
    use super::super::JapaneseFace::{Gothic, Mincho};
    for (name, serif, bold, face) in [
        ("HeiseiMin-W3", false, false, Mincho),
        ("KozMinPro-Regular", false, false, Mincho),
        ("Ryumin-Light", false, false, Mincho),
        ("MS-PMincho", false, false, Mincho),
        ("HiraMinProN-W3", false, false, Mincho),
        ("HeiseiKakuGo-W5", true, false, Gothic { bold: false }),
        ("KozGoPro-Bold", true, true, Gothic { bold: true }),
        ("GothicBBB-Medium", true, false, Gothic { bold: false }),
        ("MS-Gothic", false, false, Gothic { bold: false }),
        ("HiraKakuProN-W6", false, true, Gothic { bold: true }),
        ("Unknown-Japanese", true, false, Mincho),
        ("Unknown-Japanese", false, false, Gothic { bold: false }),
    ] {
        assert_eq!(super::super::japanese_face(name, serif, bold), face, "{name}");
    }
}

/// ISO 32000-2 §9.3.6: text in a Type 3 font is rendered from its glyph descriptions in every
/// text rendering mode but 3 and 7 (vendored hayro-interpret patches 42 and 64 in
/// `show_glyph`). Print-stream PDFs set `2 Tr` for Type 3 bitmap fonts, and the glyph
/// procedure ran twice (fill, then stroke), so its anti-aliased edges doubled up and the text
/// looked bold; under `1 Tr` an uncoloured glyph took the stroking colour. Modes 3 and 7
/// render nothing (`tests/it/type3_text_clip.rs` covers the clip). Both glyph kinds have
/// edges between pixels.
#[test]
fn rendering_modes_but_3_and_7_draw_type3_glyphs_as_filled() {
    let render = |glyph: &str, mode: u8| {
        let content = format!("BT 1 0 0 RG 6 w 0 g /F1 20 Tf {mode} Tr 10.3 10.3 Td (A) Tj ET");
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] /FirstChar 65 /LastChar 65 /Widths [1]
  /Encoding << /Differences [65 /a] >> /CharProcs << /a 6 0 R >> >> endobj
6 0 obj << /Length {} >> stream
{glyph}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len(),
            glyph.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{glyph} {mode} Tr: {:?}", p.error);
        p.rgba
    };
    for glyph in ["1 0 0 0 1 1 d1 0.12 0.12 0.71 0.71 re f", "1 0 d0 0.12 0.12 0.71 0.71 re f"] {
        let filled = render(glyph, 0);
        assert!(filled.as_chunks::<4>().0.iter().any(|p| p[0] < 128), "{glyph}: the glyph paints");
        for mode in [1, 2, 4, 5, 6, 7] {
            assert!(render(glyph, mode) == filled, "{glyph}: {mode} Tr draws as 0 Tr");
        }
        assert!(render(glyph, 3).as_chunks::<4>().0.iter().all(|p| p[..3] == [255, 255, 255]), "{glyph}: 3 Tr hides the glyph");
    }
}

/// #3109 / #3116: clipping-only text (`7 Tr`) installs a clip for subsequent painting
/// but draws no pixels itself.
#[test]
fn test_clip_only_text_raster_preserves_clipping_without_painting() {
    let pdf_bytes = |content: &str| {
        Arc::new(
            format!(
                "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF",
                content.len()
            )
            .into_bytes(),
        )
    };
    let render = |content: &str| {
        let mut r = PageRenderer::new(pdf_bytes(content), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{content}: {:?}", p.error);
        p
    };
    let white = [255, 255, 255, 255];

    // The text alone paints nothing.
    let p = render("BT /F1 40 Tf 7 Tr 20 60 Td (Hi) Tj ET");
    assert!(p.rgba.as_chunks::<4>().0.iter().all(|c| *c == white), "7 Tr alone leaves the page blank");

    // A fill afterwards shows only through the text-shaped clip.
    let p = render("q BT /F1 40 Tf 7 Tr 20 60 Td (Hi) Tj ET 0 0 1 rg 0 0 200 100 re f Q");
    let pixels = p.rgba.as_chunks::<4>().0;
    assert!(pixels.contains(&[0, 0, 255, 255]), "fill shows through the 7 Tr clip");
    assert!(pixels.contains(&white), "the clip is text-shaped, not the whole page");
}

/// Chinese and Korean CID fonts that aren't embedded (Adobe-CNS1 `MSung-Light`, Adobe-GB1
/// `STSong-Light`, Adobe-Korea1 `HYGoThic-Medium`; Acrobat also writes Japanese `KozGoPr6N`
/// text boxes without the font) drew nothing, because craft-fonts has only Japanese faces.
/// They now draw in a face already installed on the machine, read at runtime. A machine
/// without such a face draws nothing, as before, so each check is skipped there.
#[test]
fn non_embedded_chinese_and_korean_cid_fonts_draw_with_an_installed_face() {
    use hayro::hayro_interpret::font::FallbackFontQuery;
    use hayro::hayro_interpret::hayro_cmap::CharacterCollection;
    // (base font, collection, ordering, encoding, encoded text, descendant subtype)
    let cases = [
        ("MSung-Light", CidFamily::AdobeCNS1, "CNS1", "UniCNS-UCS2-H", "7E419AD45B57", "CIDFontType0"), // 繁體字
        ("STSong-Light", CidFamily::AdobeGB1, "GB1", "UniGB-UCS2-H", "72698D448DF7", "CIDFontType0"),   // 物资跷
        ("HYGoThic-Medium", CidFamily::AdobeKorea1, "Korea1", "UniKS-UCS2-H", "D55CAE00", "CIDFontType0"), // 한글
        // The real Windows book uses non-embedded TrueType CID fonts and a legacy GBK CMap,
        // without ToUnicode. These bytes encode 中文; they are not Unicode code points.
        ("SimSun", CidFamily::AdobeGB1, "GB1", "GBK-EUC-H", "D6D0CEC4", "CIDFontType2"),
        ("SimHei", CidFamily::AdobeGB1, "GB1", "GBK-EUC-H", "D6D0CEC4", "CIDFontType2"),
        ("KaiTi", CidFamily::AdobeGB1, "GB1", "GBK-EUC-H", "D6D0CEC4", "CIDFontType2"),
        ("FangSong", CidFamily::AdobeGB1, "GB1", "GBK-EUC-H", "D6D0CEC4", "CIDFontType2"),
        ("ABCDEF+FZSSK--GBK1-0", CidFamily::AdobeGB1, "GB1", "GBK-EUC-H", "D6D0CEC4", "CIDFontType2"),
        ("ABCDEF+FZHTK--GBK1-0", CidFamily::AdobeGB1, "GB1", "GBK-EUC-H", "D6D0CEC4", "CIDFontType2"),
        ("ABCDEF+FZKTK--GBK1-0", CidFamily::AdobeGB1, "GB1", "GBK-EUC-H", "D6D0CEC4", "CIDFontType2"),
        ("ABCDEF+FZFSK--GBK1-0", CidFamily::AdobeGB1, "GB1", "GBK-EUC-H", "D6D0CEC4", "CIDFontType2"),
    ];
    for (base_font, family, ordering, encoding, code, subtype) in cases {
        let query = FontQuery::Fallback(FallbackFontQuery {
            post_script_name: Some(base_font.into()),
            character_collection: Some(CharacterCollection { family, supplement: 2 }),
            ..FallbackFontQuery::default()
        });
        if super::super::system_fallback(&query).is_none() {
            eprintln!("no installed face for {base_font} (or SKAF_SYSTEM_FONTS=0): skipped");
            continue;
        }
        let content = format!("BT /F1 40 Tf 5 15 Td <{code}> Tj ET");
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /{base_font} /Encoding /{encoding} /DescendantFonts [6 0 R] >> endobj
6 0 obj << /Type /Font /Subtype /{subtype} /BaseFont /{base_font} /CIDSystemInfo << /Registry (Adobe) /Ordering ({ordering}) /Supplement 2 >>
  /FontDescriptor 7 0 R /DW 1000 >> endobj
7 0 obj << /Type /FontDescriptor /FontName /{base_font} /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 700 /StemV 80 >> endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        );
        let pdf = Arc::new(pdf.into_bytes());
        let ink = |config: RenderConfig| {
            let mut r = PageRenderer::new(pdf.clone(), config);
            let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
            assert!(p.error.is_none(), "{base_font}: {:?}", p.error);
            p.rgba.as_chunks::<4>().0.iter().filter(|c| c[0] < 128).count()
        };
        // Two to four glyphs at 40 pt cover several hundred dark pixels; a blank run has none.
        let shown = ink(RenderConfig { system_fonts: true, ..RenderConfig::default() });
        assert!(shown > 300, "{base_font}: the text is drawn ({shown} dark pixels)");
        // Off by default: exports, printing and OCR render without an installed font, so
        // nothing drawn with one can be saved (licences.md; docs/development.md "Fonts and attribution").
        let saved = ink(RenderConfig::default());
        assert!(saved < 50, "{base_font}: not drawn without system_fonts ({saved} dark pixels)");
        if encoding == "GBK-EUC-H" {
            #[cfg(target_os = "windows")]
            gbk_glyphs::assert_expected_glyphs(&pdf, base_font);
            let mut renderer = PageRenderer::new(pdf, RenderConfig { system_fonts: true, ..Default::default() });
            let text = renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() });
            assert!(text.error.is_none(), "{base_font}: {:?}", text.error);
            assert_eq!(text.text.unwrap().plain_text().trim(), "中文", "the fallback preserves GBK text mapping");
        }
    }
}

/// A ToUnicode CMap with a token the scanner can't read before its mappings (a stray `>` after
/// a CMap name that holds one, as in pdf.js `issue11651.pdf`; a CMap name with spaces in it, as
/// in `issue7492.pdf`) still maps its codes (vendored hayro-cmap patch 3, hayro-postscript
/// patch 2): the scan stopped at that token, so the page's text could not be copied or found.
#[test]
fn a_to_unicode_cmap_reads_its_mappings_past_a_token_it_cannot_parse() {
    use hayro::hayro_interpret::hayro_cmap::{BfString, CMap};
    let body = "1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n2 beginbfchar\n<002B> <0048>\n<0048> <0065>\nendbfchar\n1 beginbfrange\n<0050> <0052> <0061>\nendbfrange\nendcmap\n";
    let stray = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n/CIDSystemInfo <</Registry (Adobe) /Ordering (UC>) /Supplement 0>> def\n/CMapName /Adobe-Identity-UC> def\n/CMapType 2 def\n{body}"
    );
    let spaced = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n/CMapName /-usr-share-fonts-Panton Family-Fontfabric - Panton.otf,000-UTF16 def\n/CMapType 2 def\n{body}"
    );
    for (what, data) in [("a stray >", stray), ("a name with spaces", spaced)] {
        let cmap = CMap::parse(data.as_bytes(), |_| None).unwrap_or_else(|| panic!("{what}: parsed"));
        assert_eq!(cmap.lookup_bf_string(0x2B), Some(BfString::Char('H')), "{what}");
        assert_eq!(cmap.lookup_bf_string(0x48), Some(BfString::Char('e')), "{what}");
        assert_eq!(cmap.lookup_bf_string(0x51), Some(BfString::Char('b')), "{what}: bfrange");
    }
    // Unreadable tokens are stepped over a bounded number of times (1,024 per CMap): a long run
    // of them ends the scan, and the mappings read before it are kept.
    let flood = format!("{body}{}", "-".repeat(1 << 16));
    assert!(CMap::parse(flood.as_bytes(), |_| None).is_some_and(|c| c.lookup_bf_string(0x2B).is_some()));
    // A run past the limit before the mappings ends the scan before them, and a CMap that read
    // no mappings, like one of unreadable tokens only, reports failure. (A run of `-` with
    // nothing between them is one token, as in PostScript, so these are spaced.)
    let flood_first = format!("{}\n{body}", "- ".repeat(1025));
    assert!(CMap::parse(flood_first.as_bytes(), |_| None).is_none());
    assert!(CMap::parse("-".repeat(1 << 16).as_bytes(), |_| None).is_none());
    // Unclosed strings after the mappings: the scan ends and keeps them. (That the first one,
    // which reads to the end of the data, is not read again for each `(` inside it is
    // hayro-postscript's `parse_object_or_skip_does_not_read_a_failed_read_again`.)
    let unclosed = format!("{body}{}{}", "(".repeat(4096), "x".repeat(1 << 16));
    assert!(CMap::parse(unclosed.as_bytes(), |_| None).is_some_and(|c| c.lookup_bf_string(0x48).is_some()));
}
