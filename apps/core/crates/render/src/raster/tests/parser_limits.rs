use super::*;

#[test]
fn function_limits_idiv_zero_is_refused() {
    assert!(function_limits_calculator_eval("{ 1 0 idiv }").is_none());
}

#[test]
fn function_limits_idiv_overflow_is_refused() {
    assert!(function_limits_calculator_eval("{ -2147483648 -1 idiv }").is_none());
}

#[test]
fn function_limits_large_logical_shifts_discard_all_bits() {
    for shift in [32, -32, 2147483647, -2147483648] {
        assert_eq!(function_limits_calculator_eval(&format!("{{ 7 {shift} bitshift }}")), Some(vec![0.0]));
    }
    assert_eq!(function_limits_calculator_eval("{ 1073741824 1 bitshift }"), Some(vec![-2147483648.0]));
    assert_eq!(function_limits_calculator_eval("{ -2147483648 -1 bitshift }"), Some(vec![1073741824.0]));
}

#[test]
fn function_limits_rotation_accepts_the_most_negative_integer() {
    assert_eq!(function_limits_calculator_eval("{ 1 2 3 3 -2147483648 roll }"), Some(vec![3.0, 1.0, 2.0]));
}

#[test]
fn function_limits_large_indices_are_refused() {
    assert!(function_limits_calculator_eval("{ 1 4294967295 index }").is_none());
}

#[test]
fn function_limits_operand_stack_boundary() {
    assert_eq!(function_limits_calculator_eval(&format!("{{ 1 {} }}", "dup ".repeat(63))).unwrap().len(), 64);
    assert!(function_limits_calculator_eval(&format!("{{ 1 {} }}", "dup ".repeat(64))).is_none());
}

#[test]
fn function_limits_calculator_arithmetic_and_depth() {
    for (program, expected) in [
        ("{ -5 2 idiv }", vec![-2.0]),
        ("{ 7 3 bitshift }", vec![56.0]),
        ("{ 142 -3 bitshift }", vec![17.0]),
        ("{ 1 2 3 3 -1 roll }", vec![2.0, 3.0, 1.0]),
    ] {
        assert_eq!(function_limits_calculator_eval(program), Some(expected));
    }
    let mut program = "{ 0 }".to_owned();
    for _ in 1..64 {
        program = format!("{{ true {program} if }}");
    }
    assert_eq!(function_limits_calculator_eval(&program), Some(vec![0.0]));
    assert!(function_limits_calculator_eval(&format!("{{ true {program} if }}")).is_none());
}

#[test]
fn function_limits_calculator_work_boundary() {
    // With no loops, each admitted operator can execute at most once. The exact parse
    // boundary can be evaluated, while construction rejects the next operator.
    assert_eq!(function_limits_calculator_eval(&format!("{{ {} }}", "0 pop ".repeat(5000))), Some(vec![]));
    assert!(function_limits_calculator_eval(&format!("{{ {} 0 }}", "0 pop ".repeat(5000))).is_none());
}

#[test]
fn function_limits_calculator_work_counts_unselected_branches() {
    // 9,996 branch operators + two procedure openings + true + ifelse = 10,000 tokens.
    let branch = "0 pop ".repeat(2499);
    assert_eq!(function_limits_calculator_eval(&format!("{{ true {{ {branch} }} {{ {branch} }} ifelse }}")), Some(vec![]));
    assert!(function_limits_calculator_eval(&format!("{{ true {{ {branch} }} {{ {branch} 0 }} ifelse }}")).is_none());
}

#[test]
fn function_limits_public_construction_work_and_depth() {
    use hayro::hayro_interpret::Function;
    use hayro_syntax::object::{FromBytes, Object};

    let mut data = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_owned();
    for _ in 1..31 {
        data = format!("<< /FunctionType 3 /Domain [0 1] /Functions [{data}] /Bounds [] /Encode [0 1] >>");
    }
    let object = Object::from_bytes(data.as_bytes()).unwrap();
    assert_eq!(Function::new(&object).unwrap().eval([0.5].into_iter().collect()).unwrap().as_slice(), &[0.5]);
    let mut over = data;
    for _ in 0..2 {
        over = format!("<< /FunctionType 3 /Domain [0 1] /Functions [{over}] /Bounds [] /Encode [0 1] >>");
    }
    // Hayro caps direct container nesting at 64. The outer dictionary survives repair,
    // but the entire over-depth Functions array is absent, so construction still fails.
    let object = Object::from_bytes(over.as_bytes()).expect("the outer dictionary survives repair");
    let Object::Dict(dict) = &object else { panic!("expected a function dictionary") };
    assert!(!dict.contains_key("Functions"), "repair must omit the full over-depth array");
    assert!(Function::new(&object).is_none(), "an incomplete stitching function must be refused");

    // One root plus 10,000 leaves is one node past the common budget. This input remains
    // below a megabyte and does not attempt excessive recursion or an allocation failure.
    let leaf = "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> ";
    for children in [9999, 10_000] {
        let data = format!(
            "<< /FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}] >>",
            leaf.repeat(children),
            "0.5 ".repeat(children - 1),
            "0 1 ".repeat(children)
        );
        let object = Object::from_bytes(data.as_bytes()).unwrap();
        assert_eq!(Function::new(&object).is_some(), children == 9999);
    }
}

/// Stitching functions that each name the next through `N 0 R` nest no direct objects, so
/// the parser's nesting cap doesn't stop them and the function-depth guard does.
#[test]
fn function_limits_depth_guard_refuses_a_chain_of_references() {
    use hayro::hayro_interpret::Function;
    use hayro_syntax::object::{Object, ObjectIdentifier};
    for functions in [64, 65] {
        // Objects 4 onwards: each stitching function names the next one; the last is a leaf.
        let objects: String = (4..4 + functions)
            .map(|number| {
                let body = if number < 3 + functions {
                    format!("<< /FunctionType 3 /Domain [0 1] /Functions [{} 0 R] /Bounds [] /Encode [0 1] >>", number + 1)
                } else {
                    "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_owned()
                };
                format!("{number} 0 obj {body} endobj\n")
            })
            .collect();
        let parsed = hayro_syntax::Pdf::new(
            format!(
                "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                     2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                     3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] >> endobj\n\
                     {objects}trailer << /Root 1 0 R >>\n%%EOF"
            )
            .into_bytes(),
        )
        .unwrap();
        let object = parsed.xref().get::<Object<'_>>(ObjectIdentifier::new(4, 0)).unwrap();
        let function = Function::new(&object);
        if functions == 64 {
            assert_eq!(function.unwrap().eval([0.5].into_iter().collect()).unwrap().as_slice(), &[0.5]);
        } else {
            assert!(function.is_none(), "65 functions are one past the function-depth guard");
        }
    }
}

#[test]
fn function_limits_stitching_cycles_are_refused_and_shared_children_work() {
    use hayro::hayro_interpret::Function;
    use hayro_syntax::object::{Object, ObjectIdentifier};

    let pdf = |functions: &str| {
        hayro_syntax::Pdf::new(
            format!(
                "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] >> endobj\n\
             {functions}\ntrailer << /Root 1 0 R >>\n%%EOF"
            )
            .into_bytes(),
        )
        .unwrap()
    };
    for functions in [
        "4 0 obj << /FunctionType 3 /Domain [0 1] /Functions [4 0 R] /Bounds [] /Encode [0 1] >> endobj",
        "4 0 obj << /FunctionType 3 /Domain [0 1] /Functions [5 0 R] /Bounds [] /Encode [0 1] >> endobj\n5 0 obj << /FunctionType 3 /Domain [0 1] /Functions [4 0 R] /Bounds [] /Encode [0 1] >> endobj",
        "4 0 obj << /FunctionType 3 /Domain [0 1] /Functions [] /Bounds [] /Encode [] >> endobj",
        "4 0 obj << /FunctionType 3 /Domain [0 1] /Functions [99 0 R] /Bounds [] /Encode [0 1] >> endobj",
        "4 0 obj << /FunctionType 3 /Domain [0 1] /Functions [5 0 R 99 0 R] /Bounds [0.5] /Encode [0 1 0 1] >> endobj\n5 0 obj << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> endobj",
    ] {
        let parsed = pdf(functions);
        let object = parsed.xref().get::<Object<'_>>(ObjectIdentifier::new(4, 0)).unwrap();
        assert!(Function::new(&object).is_none(), "accepted invalid children: {functions}");
    }
    let parsed = pdf(
        "4 0 obj << /FunctionType 3 /Domain [0 1] /Functions [5 0 R 5 0 R] /Bounds [0.5] /Encode [0 1 0 1] >> endobj\n5 0 obj << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> endobj",
    );
    let object = parsed.xref().get::<Object<'_>>(ObjectIdentifier::new(4, 0)).unwrap();
    let function = Function::new(&object).unwrap();
    let output = function.eval([0.75].into_iter().collect()).unwrap();
    assert!((output[0] - 0.5).abs() < 0.001);
}

#[test]
fn function_limits_shared_references_count_toward_construction_work() {
    use hayro::hayro_interpret::Function;
    use hayro_syntax::object::{Object, ObjectIdentifier};
    for children in [9999, 10_000] {
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] >> endobj\n\
                 4 0 obj << /FunctionType 3 /Domain [0 1] /Functions [{}] /Bounds [{}] /Encode [{}] >> endobj\n\
                 5 0 obj << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> endobj\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            "5 0 R ".repeat(children),
            "0.5 ".repeat(children - 1),
            "0 1 ".repeat(children)
        )
        .into_bytes();
        let parsed = hayro_syntax::Pdf::new(bytes).unwrap();
        let object = parsed.xref().get::<Object<'_>>(ObjectIdentifier::new(4, 0)).unwrap();
        assert_eq!(Function::new(&object).is_some(), children == 9999);
    }
}

#[test]
fn function_limits_invalid_calculator_keeps_the_page_renderable() {
    let program = "{ pop 1 0 idiv }";
    let content = "/S sh 0 0 1 rg 0 0 20 20 re f";
    let bytes = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Resources << /Shading << /S 4 0 R >> >> /Contents 6 0 R >> endobj\n\
             4 0 obj << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 20 0] /Function 5 0 R >> endobj\n\
             5 0 obj << /FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1] /Length {} >> stream\n{program}\nendstream endobj\n\
             6 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        program.len(),
        content.len()
    )
    .into_bytes();
    let mut renderer = PageRenderer::new(Arc::new(bytes), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (20, 20));
    let (pixels, remainder) = page.rgba.as_chunks::<4>();
    assert!(remainder.is_empty());
    assert!(pixels.iter().all(|pixel| *pixel == [0, 0, 255, 255]));
}

/// A function's `/Encode`, `/Decode`, `/Domain` and `/Range` are read a pair at a time too, so they
/// lost a reference at the start of a pair the same way, and the array with it. Each form is compared
/// with the direct one, which differs from the identity so the array is shown to count.
#[test]
fn a_functions_arrays_can_start_with_a_reference() {
    let render = |function: String| -> [u8; 4] {
        let content = "/C cs 0.25 sc 0 0 200 200 re f";
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << /C [/Separation /X /DeviceRGB 9 0 R] >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj 1 endobj\n6 0 obj 0 endobj\n\
                 7 0 obj << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >> endobj\n\
                 8 0 obj << /FunctionType 2 /Domain [0 1] /C0 [0 1 0] /C1 [0 0 1] /N 1 >> endobj\n\
                 9 0 obj {function} endobj\n\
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
        assert!(page.error.is_none(), "{function}: {:?}", page.error);
        let start = (100 * page.width as usize + 100) * 4;
        let mut pixel = [0; 4];
        pixel.copy_from_slice(page.rgba.get(start..start + 4).expect("centre pixel"));
        pixel
    };
    let sampled = |encode: &str| {
        format!(
            "<< /FunctionType 0 /Size [2] /BitsPerSample 8 /Domain [0 1] /Range [0 1 0 1 0 1] /Encode {encode} /Filter /ASCIIHexDecode /Length 13 >> stream\n000000FF8040>\nendstream"
        )
    };
    let stitched = |encode: &str| format!("<< /FunctionType 3 /Domain [0 1] /Functions [7 0 R 8 0 R] /Bounds [.5] /Encode {encode} >>");
    assert_ne!(render(sampled("[1 0]")), render(sampled("[0 1]")), "/Encode counts");
    assert_eq!(render(sampled("[5 0 R 0]")), render(sampled("[1 0]")), "a sampled function");
    assert_ne!(render(stitched("[1 0 0 1]")), render(stitched("[0 1 0 1]")), "/Encode counts");
    assert_eq!(render(stitched("[5 0 R 0 0 1]")), render(stitched("[1 0 0 1]")), "a stitching function");
}

#[test]
fn strict_whole_page_render_refuses_cap_reduction_but_tiles_remain_available() {
    let pdf = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 14400 14400] /Contents 4 0 R >> endobj
4 0 obj << /Length 0 >> stream
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";
    let config = RenderConfig { reject_oversize: true, ..RenderConfig::default() };
    let mut renderer = PageRenderer::new(Arc::new(pdf.to_vec()), config);
    let whole = renderer.render(RenderRequest { page: 0, scale: 4.0, ..Default::default() });
    assert!(whole.error.as_deref().is_some_and(|error| error.contains("exceeds renderer limits")));
    let tile = renderer.render(RenderRequest { page: 0, tile: Some(Tile { x: 0, y: 0, w: 32, h: 32 }), scale: 4.0, ..Default::default() });
    assert!(tile.error.is_none(), "tiled rendering must remain available: {:?}", tile.error);
    assert_eq!((tile.width, tile.height), (32, 32));
}

#[test]
fn rounded_pixel_budget_rejects_before_actual_allocation() {
    use crate::pixels::allocation_probe::{Attempts, observe};
    for reject_oversize in [false, true] {
        let mut renderer = PageRenderer::new(allocation_budget_page(8000.5, 7999.5, ""), RenderConfig { reject_oversize, ..Default::default() });
        assert_eq!(renderer.page_count(), 1);
        let (out, attempts) = observe(|| renderer.render(RenderRequest { scale: 1.0, ..Default::default() }));
        assert_eq!(attempts, Attempts::default(), "rounded over-cap raster reached allocator; strict={reject_oversize}");
        assert_eq!(out.error.as_deref(), Some("page 1 raster size 8001x8000 exceeds renderer pixel limit"));
        assert_eq!((out.width, out.height), (0, 0));
        assert!(out.rgba.is_empty());
        assert_eq!(renderer.stats().parser_builds, 1, "normal rejection must not trigger panic recovery");
    }
}

#[test]
fn rounded_pixel_budget_allows_exact_cap_to_reach_allocator() {
    use crate::pixels::allocation_probe::{Attempts, observe};
    for reject_oversize in [false, true] {
        let mut renderer = PageRenderer::new(allocation_budget_page(8000.0, 8000.0, ""), RenderConfig { reject_oversize, ..Default::default() });
        let (out, attempts) = observe(|| renderer.render(RenderRequest { scale: 1.0, ..Default::default() }));
        assert_eq!(attempts, Attempts { calls: 1, first: Some((8000, 8000)) });
        // The test probe refuses the actual allocation: this is admission evidence,
        // not a successful giant-raster rendering or a 256MB test allocation.
        assert_eq!(out.error.as_deref(), Some("page 1 is too large to render"));
        assert_eq!((out.width, out.height), (0, 0));
        assert!(out.rgba.is_empty());
        assert_eq!(renderer.stats().parser_builds, 1);
    }
}

#[test]
fn rounded_pixel_budget_preserves_small_pixels_and_large_page_tiles() {
    let mut previous = None;
    for reject_oversize in [false, true] {
        let config = RenderConfig { reject_oversize, ..Default::default() };
        let mut small = PageRenderer::new(allocation_budget_page(16.0, 12.0, "0 0 1 rg 4 3 8 6 re f"), config.clone());
        let out = small.render(RenderRequest { scale: 1.0, ..Default::default() });
        assert!(out.error.is_none(), "{:?}", out.error);
        assert_eq!((out.width, out.height), (16, 12));
        let expected: Vec<u8> = (0..12)
            .flat_map(|y| {
                (0..16).flat_map(move |x| if (4..12).contains(&x) && (3..9).contains(&y) { [0, 0, 255, 255] } else { [255, 255, 255, 255] })
            })
            .collect();
        assert_eq!(&*out.rgba, expected.as_slice());
        if let Some(previous) = &previous {
            assert_eq!(previous, &out.rgba);
        }
        previous = Some(out.rgba);
        let mut large = PageRenderer::new(allocation_budget_page(8000.5, 7999.5, ""), config);
        let tile = large.render(RenderRequest { scale: 1.0, tile: Some(Tile { x: 0, y: 0, w: 32, h: 32 }), ..Default::default() });
        assert!(tile.error.is_none(), "{:?}", tile.error);
        assert_eq!((tile.width, tile.height), (32, 32));
        assert_eq!(&*tile.rgba, &[255; 32 * 32 * 4]);
        assert_eq!(large.stats().parser_builds, 1);
    }
}

#[test]
fn rounded_pixel_budget_invalid_requests_never_reach_allocator() {
    use crate::pixels::allocation_probe::{Attempts, observe};
    for reject_oversize in [false, true] {
        let mut renderer = PageRenderer::new(allocation_budget_page(16.0, 12.0, ""), RenderConfig { reject_oversize, ..Default::default() });
        let (out, attempts) = observe(|| renderer.render(RenderRequest { page: 1, scale: 1.0, ..Default::default() }));
        assert_eq!(attempts, Attempts::default());
        assert!(out.error.is_some());
        assert_eq!((out.width, out.height), (0, 0));
        assert!(out.rgba.is_empty());
        assert_eq!(renderer.stats().parser_builds, 1);
    }
    let mut renderer = PageRenderer::new(allocation_budget_page(16.0, 12.0, ""), RenderConfig { reject_oversize: true, ..Default::default() });
    for scale in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let (out, attempts) = observe(|| renderer.render(RenderRequest { scale, ..Default::default() }));
        assert_eq!(attempts, Attempts::default());
        assert!(out.error.as_deref().is_some_and(|error| error.contains("exceeds renderer limits")));
        assert_eq!((out.width, out.height), (0, 0));
        assert!(out.rgba.is_empty());
        assert_eq!(renderer.stats().parser_builds, 1);
    }
}

/// Quartz writes `/AP /N` as an indirect dictionary of states, and the next object in
/// the file is often some other stream. That dictionary must not be read as that stream,
/// or the checkbox (whose real appearance is `/AS`) is skipped.
#[test]
fn indirect_appearance_state_dict_is_not_another_stream() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /T (cb) /V /Yes /AS /Yes /Rect [10 10 30 30]
   /AP 9 0 R >> endobj
9 0 obj << /N 10 0 R >> endobj
10 0 obj << /Yes 5 0 R /Off 6 0 R >> endobj
11 0 obj << /Length 24 >> stream
0 0 1 rg 0 0 20 20 re f
endstream
endobj
5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Length 24 >> stream
1 0 0 rg 0 0 20 20 re f
endstream
endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Length 24 >> stream
0 1 0 rg 0 0 20 20 re f
endstream
endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut r = PageRenderer::new(Arc::new(pdf.to_vec()), RenderConfig::default());
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(p.error.is_none(), "{:?}", p.error);
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    assert_eq!(px(20, 80), vec![255, 0, 0, 255], "checkbox must show the /Yes appearance, not the decoy stream");
}

/// Microsoft Reporting Services (bank statements, invoices) writes `stream \r\n`, a space
/// before the line break. The content stream was then taken to start at the space and the
/// page rendered blank, while Preview, Chrome and Poppler showed it. Vendored hayro-syntax
/// patch: spaces and tabs before the line break are skipped, with the right `/Length` and
/// with a wrong one. Spaces with no line break after them never start stream data.
#[test]
fn space_before_the_line_break_after_stream_still_renders() {
    let pdf = |eol: &str, length: u32| {
        format!(
            "%PDF-1.3\r\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\r\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\r\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >> endobj\r\n\
                 4 0 obj << /Length {length} >> stream{eol}0 0 0 rg 20 20 60 60 re f\r\nendstream\r\nendobj\r\n\
                 trailer << /Root 1 0 R >>\r\n%%EOF"
        )
        .into_bytes()
    };
    for (eol, length) in [(" \r\n", 25), (" \n", 25), ("\t \r", 25), (" \r\n", 999), ("\r\n", 25)] {
        let mut r = PageRenderer::new(Arc::new(pdf(eol, length)), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{eol:?}: {:?}", p.error);
        let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
        assert_eq!(px(50, 50), vec![0, 0, 0, 255], "stream{eol:?} (/Length {length}) must draw the square");
        assert_eq!(px(5, 5), vec![255, 255, 255, 255], "outside the square stays white");
    }
}

/// Malformed auto state is ignored without a panic, and the walk is bounded.
#[test]
fn malformed_view_auto_state_is_ignored() {
    let shown = |config: &str, extra: &str| auto_state_red(auto_state_pdf(VIEW_OFF, config, extra), RenderConfig::default());
    for config in [
        "<< /AS 5 >>",
        "<< /AS << /Event /View /Category [/View] /OCGs [5 0 R] >> >>",
        "<< /AS [1 null /x (s) [5 0 R]] >>",
        "<< /AS [<< /Event /View /Category [/View] >>] >>",
        "<< /AS [<< /Event /View /OCGs [5 0 R] >>] >>",
        "<< /AS [<< /Category [/View] /OCGs [5 0 R] >>] >>",
        "<< /AS [<< /Event (View) /Category [/View] /OCGs [5 0 R] >>] >>",
        "<< /AS [<< /Event /View /Category /View /OCGs [5 0 R] >>] >>",
        "<< /AS [<< /Event /View /Category [/View] /OCGs 5 0 R >>] >>",
        "<< /AS [<< /Event /View /Category [/View] /OCGs [(5) 5 /OCG] >>] >>",
    ] {
        assert!(shown(config, ""), "{config}: ignored");
    }
    let bad_state = |s: &str| {
        let ocg = format!("<< /Type /OCG /Name (A) /Usage << /View << /ViewState {s} >> >> >>");
        auto_state_red(auto_state_pdf(&ocg, &format!("<< {AS_VIEW} >>"), ""), RenderConfig::default())
    };
    for s in ["/Off", "(OFF)", "0", "null", "[/OFF]"] {
        assert!(bad_state(s), "ViewState {s}: no recommendation");
    }
    // Cyclic references: an /AS, an application and a usage that refer to themselves.
    assert!(shown("<< /AS 8 0 R >>", "8 0 obj 8 0 R endobj"), "self-referencing /AS");
    assert!(shown("<< /AS [8 0 R] >>", "8 0 obj 8 0 R endobj"), "self-referencing application");
    let cyclic = "<< /Type /OCG /Name (A) /Usage 8 0 R >>";
    assert!(auto_state_red(auto_state_pdf(cyclic, &format!("<< {AS_VIEW} >>"), "8 0 obj 8 0 R endobj"), RenderConfig::default()));
    // Huge arrays: the group listed after 4096 other entries is past the cap.
    let many = format!("<< /AS [<< /Event /View /Category [/View] /OCGs [{}5 0 R] >>] >>", "9 0 R ".repeat(4096));
    assert!(shown(&many, "9 0 obj << /Type /OCG /Name (B) >> endobj"), "past the cap: unchanged");
    let within = format!("<< /AS [<< /Event /View /Category [/View] /OCGs [{}5 0 R] >>] >>", "9 0 R ".repeat(4095));
    assert!(!shown(&within, "9 0 obj << /Type /OCG /Name (B) >> endobj"), "within the cap: applied");
    let apps = format!("<< /AS [{}<< /Event /View /Category [/View] /OCGs [5 0 R] >>] >>", "<< /Event /Print >> ".repeat(256));
    assert!(shown(&apps, ""), "past the application cap: unchanged");
}

/// Direct arrays and dictionaries used to recurse without a bound while skipping even
/// unused trailer values and content operands. Exercise the vendored patch in workspace CI.
#[test]
fn deeply_nested_direct_objects_do_not_overflow_the_stack() {
    use hayro_syntax::object::{FromBytes, Object};
    use hayro_syntax::reader::{Reader, ReaderExt};
    let pdf = |unused: &str, content: &str| nesting_pdf(&format!("/Unused {unused}"), content);
    let paint = "1 0 0 rg 0 0 4 4 re f";
    for kind in ["array", "dict", "mixed"] {
        // Run the crash reproducer first, so the unpatched red state is a stack overflow.
        let page = nesting_render(pdf(&nested(100_000, kind), paint));
        assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "{kind}: repaired trailer");
        for depth in [20, 64, 65] {
            let value = nested(depth, kind);
            let siblings = format!("{value} [] []");
            let mut reader = Reader::new(siblings.as_bytes());
            let within_limit = depth <= 64;
            let repairs_outer_dict = !within_limit && kind != "array";
            assert_eq!(reader.skip::<Object<'_>>(false).is_some(), within_limit || repairs_outer_dict, "{kind}: depth {depth}");
            if repairs_outer_dict {
                let Some(Object::Dict(dict)) = Object::from_bytes(value.as_bytes()) else { panic!("{kind}: outer dictionary should survive") };
                assert!(!dict.contains_key("N"), "{kind}: no partial nested value");
            } else if !within_limit {
                assert_eq!(reader.offset(), 0, "failed skips restore the offset");
                reader.jump(value.len());
            }
            // Either repair or refusal must unwind its depth before reading siblings.
            for _ in 0..2 {
                reader.skip_white_spaces();
                assert!(reader.skip::<Object<'_>>(false).is_some());
            }
            let page = nesting_render(pdf(&value, paint));
            assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "{kind}: depth {depth}");
        }
        // Many siblings exercise the offset constructor and ensure depth is per nesting.
        let siblings = "[] ".repeat(256);
        let mut reader = Reader::new_with(siblings.as_bytes(), 0);
        for _ in 0..256 {
            assert!(reader.skip::<Object<'_>>(false).is_some());
            reader.skip_white_spaces();
        }
    }
    // Content-stream arrays take the Object path, rather than MaybeRef<Object>.
    for depth in [100_000, 20, 64, 65] {
        let value = nested(depth, "array");
        let mut reader = Reader::new(value.as_bytes());
        assert_eq!(reader.skip::<Object<'_>>(true).is_some(), depth <= 64, "content: depth {depth}");
        let content = format!("{value} discard {paint}");
        let page = nesting_render(pdf("null", &content));
        if depth <= 64 {
            assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "content: depth {depth}");
        }
    }
}

/// A dictionary with an object where a key belongs is repaired by reading that object, not
/// skipping it, and that read recursed without a bound when the object was another such
/// dictionary: `<<` 100,000 times aborted the process. Here as a content-stream operand.
#[test]
fn dictionaries_nested_without_keys_in_content_do_not_overflow_the_stack() {
    for closed in [true, false] {
        let content = format!("1 0 0 rg 0 0 4 4 re f {} discard", keyless(100_000, closed));
        let page = nesting_render(nesting_pdf("", &content));
        assert_eq!(px40(&page, 1, 38), &[255, 0, 0, 255], "closed: {closed}");
    }
}

/// The same, where a key of the trailer belongs: the xref table can't be used, and repair
/// finds the catalog.
#[test]
fn dictionaries_nested_without_keys_in_the_trailer_do_not_overflow_the_stack() {
    for closed in [true, false] {
        let page = nesting_render(nesting_pdf(&keyless(100_000, closed), "1 0 0 rg 0 0 4 4 re f"));
        assert_eq!(px40(&page, 1, 38), &[255, 0, 0, 255], "closed: {closed}");
    }
}

/// The same as the properties of marked content (`/Tag <<<<<< … BDC`).
#[test]
fn dictionaries_nested_without_keys_as_marked_content_properties_do_not_overflow_the_stack() {
    for closed in [true, false] {
        let properties = if closed { "<<".repeat(100_000) + &">>".repeat(100_000) } else { "<<".repeat(100_000) };
        let content = format!("1 0 0 rg 0 0 4 4 re f /Tag {properties} BDC 0 0 1 rg 36 36 4 4 re f EMC");
        let page = nesting_render(nesting_pdf("", &content));
        assert_eq!(px40(&page, 1, 38), &[255, 0, 0, 255], "closed: {closed}");
    }
}

/// The cap must also fit small stacks: skip, read, iterate down with the array iterators and
/// format (`{:?}`) the deepest nesting it admits, of arrays, dictionaries, both and
/// dictionaries without keys, on a 512 KiB thread in a debug build. Measured when this was
/// written (macOS arm64, dev profile): at most about 100 KiB, for `{:?}` of 128 dictionaries.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn nesting_at_the_cap_fits_a_512_kib_stack() {
    use hayro_syntax::object::{FromBytes, Object};
    use hayro_syntax::reader::{Reader, ReaderExt};
    let worker = std::thread::Builder::new().stack_size(512 * 1024).spawn(|| {
        // (kind, arrays and dictionaries `{:?}` shows, levels walked down to the end)
        for (kind, arrays, dicts, levels) in [("array", 64, 0, 65), ("dict", 0, 64, 65), ("mixed", 32, 32, 65), ("keyless", 0, 1, 1)] {
            let value = if kind == "keyless" { keyless(64, true) } else { nested(64, kind) };
            assert!(Reader::new(value.as_bytes()).skip::<Object<'_>>(false).is_some(), "{kind}: skip");
            assert!(Reader::new(value.as_bytes()).skip::<Object<'_>>(true).is_some(), "{kind}: skip in content");
            assert!(Reader::new(value.as_bytes()).read_without_context::<Object<'_>>().is_some(), "{kind}: operand");
            let object = Object::from_bytes(value.as_bytes()).expect("the cap admits 64 levels");
            let shown = format!("{object:?}");
            assert_eq!((shown.matches("Array(").count(), shown.matches("Dict(").count()), (arrays, dicts), "{kind}: {{:?}}");
            let (mut walked, mut next) = (0, Some(object));
            while let Some(object) = next.take() {
                walked += 1;
                next = match object {
                    Object::Array(array) => {
                        assert_eq!(array.raw_iter().count(), 1, "{kind}: raw_iter");
                        assert!(array.flex_iter().next::<Object<'_>>().is_some(), "{kind}: flex_iter");
                        array.iter::<Object<'_>>().next()
                    }
                    Object::Dict(dict) => dict.get::<Object<'_>>("N"),
                    _ => None,
                };
            }
            assert_eq!(walked, levels, "{kind}: iterate");
        }
    });
    // A stack overflow aborts the process; a failed check is a panic, shown as it is.
    if let Err(panic) = worker.expect("spawn a 512 KiB thread").join() {
        std::panic::resume_unwind(panic);
    }
}

/// An object stream's index of `objnum offset` pairs is read once, not for every object
/// fetched from it (vendored hayro-syntax patch 22). Read again each time, all of a stream of
/// N objects took N² steps: a Firefox page keeping 65,542 objects in one stream took 37 s to
/// draw and 40 s to extract its text. These 40,000 pages in one stream took about a minute
/// to open that way; now a fraction of a second. The last page, at the end of the index,
/// still has its own size.
#[test]
fn objects_in_one_large_object_stream_are_read_in_linear_time() {
    const PAGES: usize = 40_000;
    let pdf = pages_in_one_object_stream(PAGES);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let first = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
        let last = r.render(RenderRequest { page: PAGES - 1, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
        let _ = tx.send((first, last));
    });
    let (first, last) =
        rx.recv_timeout(std::time::Duration::from_secs(20)).expect("reading every object of one object stream must not take quadratic time");
    assert!(first.error.is_none(), "{:?}", first.error);
    assert_eq!((first.width, first.height), (100, 100));
    assert_eq!(rgb_at(&first.rgba, first.width as usize, 50, 50), [0, 0, 255]);
    assert!(last.error.is_none(), "{:?}", last.error);
    assert_eq!((last.width, last.height), (50, 100), "the last page is read from its own offset");
}

/// A page whose content expands far beyond its compressed stream stops at the expansion budget,
/// which is 64 times the compressed size and at least `MAX_DECODED_STREAM`, and the page says so.
#[test]
fn content_bombs_stop_at_the_budget_and_say_so() {
    let bomb = zlib_zeros(hayro::hayro_syntax::MAX_DECODED_STREAM + (32 << 20));
    let pdf = one_page_pdf(&bomb, "/Filter /FlateDecode");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("a content bomb must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert!(page.warnings.contains(&RenderWarning::ContentTruncated), "the cut content is observable");
}

/// Found while triaging `cargo xtask fuzz` on Windows, by hand rather than by the fuzzer
/// (random mutations almost never make a high-ratio stream): a 2 MB page whose content
/// stream, or whose 8 × 8 image, inflated to 2 GB took the renderer past 3 GB in under a
/// second. Flate (through flate2 and through the fallback inflater), LZW, RunLength and ASCII85
/// (#1796: each `z` is four bytes, here after Flate) expand without limit. Vendored hayro-syntax patch: each stops at `MAX_DECODED_STREAM`, and an image
/// of known size at its own rows.
#[test]
fn decompression_bombs_stop_at_the_stream_limit() {
    use hayro::hayro_syntax::object::stream::ImageDecodeParams;
    use hayro::hayro_syntax::object::{Object, Stream};
    let limit = hayro::hayro_syntax::MAX_DECODED_STREAM;
    let big = limit + (32 << 20);
    let mut run_length = [0x81u8, 0].repeat(big / 128 + 1); // runs of 128 zeros
    run_length.push(128);
    let mut a85 = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    std::io::Write::write_all(&mut a85, &b"z".repeat(big / 4 + 1)).unwrap();
    let streams: [(&str, Vec<u8>); 5] = [
        ("/FlateDecode", zlib_zeros(big)),
        ("/FlateDecode", deflate_for_the_fallback(big)),
        ("/LZWDecode", lzw_zeros(big / 7_000_000 + 1)),
        ("/RunLengthDecode", run_length),
        ("[/FlateDecode /ASCII85Decode]", a85.finish().unwrap()),
    ];
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] >> endobj\n".to_vec();
    for (i, (filter, data)) in streams.iter().enumerate() {
        pdf.extend_from_slice(format!("{} 0 obj << /Filter {filter} /Length {} >> stream\n", i + 4, data.len()).as_bytes());
        pdf.extend_from_slice(data);
        pdf.extend_from_slice(b"\nendstream endobj\n");
    }
    pdf.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
    let doc = Pdf::new(pdf).expect("parses");
    let found: Vec<Stream<'_>> = doc.objects().into_iter().filter_map(|o| if let Object::Stream(s) = o { Some(s) } else { None }).collect();
    assert_eq!(found.len(), 5, "all five bomb streams are found");
    for stream in &found {
        let what = format!("{:?}", stream.filters());
        let decoded = stream.decoded().expect("a bomb still decodes, up to the limit");
        assert_eq!(decoded.len(), limit, "{what}: stops at MAX_DECODED_STREAM, not at {big} bytes");
        // An 8 × 8 one-byte grey image has 64 pixel bytes, plus at most a predictor tag byte
        // for each.
        let params = ImageDecodeParams { bpc: Some(8), num_components: Some(1), width: 8, height: 8, ..ImageDecodeParams::default() };
        let image = stream.decoded_image(&params).expect("decodes as an image");
        assert!(image.data.len() <= 128, "{what}: an 8 × 8 image decodes at most 128 bytes, not {}", image.data.len());
    }
}

/// Review of the decompression-bomb fix: one stream stopping at `MAX_DECODED_STREAM` isn't
/// enough when streams add up. A page's `/Contents` array can name the same bomb many times,
/// and a form that paints itself nests fifty deep, each level keeping its content while the
/// next runs. Vendored patches: a `/Contents` array shares one `MAX_DECODED_STREAM`
/// (hayro-syntax), and page contents, forms, tiling patterns and Type 3 glyphs share a
/// per-page budget (hayro-interpret `MAX_PAGE_CONTENT`).
#[test]
fn page_contents_and_nested_forms_share_one_budget() {
    let limit = hayro::hayro_syntax::MAX_DECODED_STREAM;
    let bomb = zlib_zeros(limit + (32 << 20));
    // Three references to one bomb in /Contents decode no more than one stream's worth.
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents [4 0 R 4 0 R 4 0 R] >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Filter /FlateDecode /Length {} >> stream\n", bomb.len()).as_bytes());
    pdf.extend_from_slice(&bomb);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let doc = Pdf::new(pdf).expect("parses");
    let page = doc.pages().first().expect("one page");
    let contents = page.page_stream().map_or(0, <[u8]>::len);
    assert!(contents <= limit + 3, "the /Contents array decodes {contents} bytes, over one stream's {limit}");

    // A form that paints itself before 256 MiB of spaces: every level would keep its content.
    let mut content = b"/Fm0 Do ".to_vec();
    content.resize(limit, b' ');
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    std::io::Write::write_all(&mut z, &content).unwrap();
    let form = z.finish().unwrap();
    drop(content);
    let page_content = b"/Fm0 Do 1 0 0 rg 0 0 4 4 re f";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Fm0 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", page_content.len()).as_bytes());
    pdf.extend_from_slice(page_content);
    pdf.extend_from_slice(b"\nendstream endobj\n");
    pdf.extend_from_slice(
        format!("5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << /XObject << /Fm0 5 0 R >> >> /Filter /FlateDecode /Length {} >> stream\n", form.len()).as_bytes(),
    );
    pdf.extend_from_slice(&form);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
    });
    // Only a guard against a hang: the shared budget is checked by the warnings below, which
    // come out the same on every machine. The render decodes and reads 512 MiB of content,
    // a third of a second on a desktop, and a busy FreeBSD VM in CI ran past the minute this
    // used to allow.
    let page = rx.recv_timeout(std::time::Duration::from_secs(600)).expect("a self-painting form must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert!(page.warnings.contains(&RenderWarning::ContentTruncated), "the skipped nested content is observable");
    assert_eq!(
        page.warnings.iter().filter(|w| **w == RenderWarning::ContentTruncated).count(),
        1,
        "reported once per page, not once per nested paint"
    );
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the rest of the page draws");
}

/// Review of the decompression-bomb fix: a Type 0 sampled function read every sample of its
/// stream into a 4-byte value, then a table entry each, so 256 MiB of 1-bit samples asked for
/// over 8 GB. Vendored hayro-interpret patch: at most `MAX_SAMPLE_VALUES` samples, read no
/// further than `/Size` asks.
#[test]
fn sampled_functions_with_billions_of_samples_are_refused() {
    let bomb = zlib_zeros(hayro::hayro_syntax::MAX_DECODED_STREAM + (32 << 20));
    let page_content = b"/Sh0 sh 1 0 0 rg 0 0 4 4 re f";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", page_content.len()).as_bytes());
    pdf.extend_from_slice(page_content);
    pdf.extend_from_slice(b"\nendstream endobj\n5 0 obj << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 40 0] /Function 6 0 R >> endobj\n");
    pdf.extend_from_slice(
        format!(
            "6 0 obj << /FunctionType 0 /Domain [0 1] /Range [0 1] /Size [1073741824] /BitsPerSample 1 /Filter /FlateDecode /Length {} >> stream\n",
            bomb.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(&bomb);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("a sampled-function bomb must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the rest of the page draws");
}

/// Patch 31's flat table gives every sampled function the values the hash map gave: points
/// on the grid, multilinear interpolation between them (first input varying fastest), and no
/// value where a sample the interpolation needs is missing from a short stream.
#[test]
fn sampled_functions_interpolate_their_grid_as_before() {
    use hayro::hayro_interpret::Function;
    use hayro_syntax::object::{FromBytes, Object};

    // Size [3 2], two outputs: out0 = 40 i + 60 j (linear), out1 = 100 i j (bilinear only).
    let mut samples = Vec::new();
    for j in 0..2u8 {
        for i in 0..3u8 {
            samples.extend_from_slice(&[40 * i + 60 * j, 100 * i * j]);
        }
    }
    let function = |data: &[u8]| {
        let mut bytes =
            format!("<< /FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1] /Size [3 2] /BitsPerSample 8 /Length {} >> stream\n", data.len())
                .into_bytes();
        bytes.extend_from_slice(data);
        bytes.extend_from_slice(b"\nendstream");
        bytes
    };
    let whole = function(&samples);
    let f = Function::new(&Object::from_bytes(&whole).expect("a stream object")).expect("a sampled function");
    for (x, y) in [(0.0, 0.0), (1.0, 1.0), (0.5, 0.0), (0.25, 0.5), (0.75, 0.25), (0.1, 0.9), (1.0, 0.3)] {
        let (gi, gj) = (2.0 * x, y);
        let got = f.eval([x, y].into_iter().collect()).expect("every sample is present");
        let want = [(40.0 * gi + 60.0 * gj) / 255.0, 100.0 * gi.min(1.0) * gj / 255.0 + 100.0 * (gi - 1.0).max(0.0) * gj / 255.0];
        assert!(got.len() == 2 && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-5), "({x}, {y}): got {got:?}, want {want:?}");
    }
    // Only the j = 0 row: points on it evaluate, points needing j = 1 have no value.
    let short = function(&samples[..6]);
    let f = Function::new(&Object::from_bytes(&short).expect("a stream object")).expect("a sampled function");
    assert_eq!(f.eval([0.5, 0.0].into_iter().collect()).map(|v| v.to_vec()), Some(vec![40.0 / 255.0, 0.0]));
    assert_eq!(f.eval([0.5, 0.5].into_iter().collect()), None);
}

/// PDFBOX-3934, PDFBOX-3787: the last incremental update was cut off after its cross-reference
/// rows, with no trailer, `startxref` or `%%EOF`, so the last `startxref` in the file is the
/// older revision's, more than the footer window (4 KiB) from the end, and objects follow it.
/// The update's objects are the latest revision (ISO 32000-2 §7.5.6); the document model rebuilds
/// the file from object headers and reads them. The renderer read the older table the last
/// `startxref` names instead and showed one page where the model has two. It now rebuilds too.
#[test]
fn an_update_cut_off_before_its_trailer_shows_its_pages_as_the_model_reads_them() {
    let file = with_update(&one_page_file(), 5000, false);
    assert_eq!(model_first_media_box(&file), [0.0, 0.0, 300.0, 150.0], "the model's first page is the update's");
    let ((count, size), model) = renderer_and_model_pages(file);
    assert_eq!(model, 2, "the model reads the update");
    assert_eq!(count, 2, "the renderer shows the update's page tree");
    assert_eq!(size, (300, 150), "and its new first page");
}

/// A file with data after `%%EOF` that holds no object header (a web page glued to a served file)
/// is read through its table by the renderer, as before: the file has a stale copy of its page that
/// only a rebuild would show. The model, finding no `startxref` in its footer window, rebuilds from
/// object headers and takes that stale 999 x 999 copy, so here the two still differ, as they did
/// before this change.
#[test]
fn trailing_data_without_objects_reads_as_before() {
    let mut junk = one_page_file_with(true);
    junk.extend_from_slice(b"<html><p>1 0 objection: 12 0 endobj, 3 0obj, 4 0 obj_name, 4294967296 0 obj</p>");
    junk.extend(std::iter::repeat_n(b' ', 5000));
    junk.extend_from_slice(b"</html>\n");
    assert_eq!(model_first_media_box(&junk), [0.0, 0.0, 999.0, 999.0], "the model's rebuilt page");
    let ((count, size), model) = renderer_and_model_pages(junk);
    assert_eq!((count, size, model), (1, (200, 100), 1));
}

/// A cut-off update whose object headers run straight into their dictionaries (`4 0 obj<<`) is
/// still found: a delimiter ends the keyword (ISO 32000-2 §7.2.3, Table 2), and the renderer
/// shows the update's new first page, as the model does.
#[test]
fn a_cut_off_update_with_obj_followed_by_a_delimiter_is_rebuilt() {
    let file = cut_off_update_with_headers("");
    assert_eq!(model_first_media_box(&file), [0.0, 0.0, 300.0, 150.0], "the model's first page is the update's");
    let ((count, size), model) = renderer_and_model_pages(file);
    assert_eq!((count, size, model), (2, (300, 150), 2));
}

/// A malformed token in a content stream used to end the stream there, so the renderer, text
/// extraction, Find and search-based redaction lost the rest of the page while the edit
/// reader, MuPDF and pdftotext read it (#3565, #3568). Each token below is now stepped over.
#[test]
fn a_malformed_token_does_not_end_the_content_stream() {
    // One token between two text objects. `BEFORE` is drawn before it, `AFTER` after.
    let page = |token: &str| {
        let stream = format!("BT /F1 8 Tf 2 30 Td (BEFORE) Tj ET {token} BT /F1 8 Tf 2 10 Td (AFTER) Tj ET");
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 60 40] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >> endobj\n5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", stream.len()).as_bytes());
        pdf.extend_from_slice(stream.as_bytes());
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let mut renderer = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let text = renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() });
        assert!(text.error.is_none(), "{token}: {:?}", text.error);
        text.text.expect("a text layer").plain_text()
    };

    for token in [
        // A `re` with three operands: the typed iterator used to abort on a path operator it
        // could not dispatch, which is what #3568 reports.
        "20 10 10 re",
        // Eleven operands: under the 256 the stack holds, so this one runs on its own last
        // operand. Past the limit is covered by
        // `an_operator_past_the_operand_limit_reads_its_own_operands` below.
        "0 0 0 0 0 0 0 0 0 0 0 g",
        // A stray delimiter: the lexer could not read an operator and jumped to the end.
        ")",
        // The same with no space after it. Stepping over the regular characters that follow a
        // delimiter ate the next operator, so the page lost its second text object
        // (#3636 review); only the delimiter is stepped over.
        ")BT ET",
        // A malformed `#` escape in a name, so neither an object nor an operator read.
        "/C#2 gs",
        // And the well-formed forms still work.
        "20 10 10 5 re n",
        "0.5 g",
    ] {
        let text = page(token);
        assert!(text.contains("BEFORE"), "{token}: {text:?}");
        assert!(text.contains("AFTER"), "{token}: the rest of the page was lost: {text:?}");
        assert!(text.find("BEFORE") < text.find("AFTER"), "{token}: the page is read in order: {text:?}");
    }
}

/// An operator preceded by more operands than the stack holds is applied to its own operands,
/// which are the ones nearest it, rather than to whichever of the strays survived. The parser
/// had a branch meant to drop such an instruction whole, dead because `Stack::push` always
/// reported success (noted in review of #3636); reviving it loses legitimate content, which
/// `an_operator_with_hundreds_of_operands_does_not_end_the_content` measures, so the dead branch
/// is gone and this pins what the ring buffer does instead.
#[test]
fn an_operator_past_the_operand_limit_reads_its_own_operands() {
    // The strays are `1` and the operator's own operand is `0`, so the two answers differ: white
    // if the operator read a stray, black if it read its own.
    let page = |strays: usize| {
        let stream = format!("{}0 g 0 0 20 20 re f", "1 ".repeat(strays));
        let pdf = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] /Contents 4 0 R >> endobj\n4 0 obj << /Length {} >> stream\n{stream}\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF",
            stream.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
        assert!(p.error.is_none(), "{strays} strays: {:?}", p.error);
        p.rgba.as_chunks::<4>().0.to_vec()
    };
    let all_black = |pixels: &[[u8; 4]]| pixels.iter().all(|p| *p == [0, 0, 0, 255]);

    // None, a few, the limit, and past it: the fill is the black the `g` asked for every time.
    for strays in [0, 5, 255, 256, 257, 600] {
        assert!(all_black(&page(strays)), "{strays} stray operands: the `g` reads its own operand");
    }
}

/// #5632 review: an `/RT` that isn't `/Group` reads as the default R, as the comment list reads
/// it, so a reply with an unknown name or a string there isn't drawn either. `/IRT` is a markup
/// annotation's entry: a form field carrying one still draws.
#[test]
fn an_unknown_or_malformed_rt_is_a_reply_and_a_widget_with_irt_still_draws() {
    let form = |rgb: &str| {
        let content = format!("{rgb} rg 0 0 20 18 re f");
        format!("<< /Type /XObject /Subtype /Form /BBox [0 0 20 18] /Length {} >>\nstream\n{content}\nendstream", content.len())
    };
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Annots [4 0 R 5 0 R 6 0 R 7 0 R] >>".to_string(),
        // The comment: blue.
        "<< /Type /Annot /Subtype /Text /F 28 /Rect [10 40 30 58] /AP << /N 8 0 R >> >>".to_string(),
        // Replies with an unknown /RT name and with a string there: red.
        "<< /Type /Annot /Subtype /Text /F 28 /IRT 4 0 R /RT /Answer /Rect [50 40 70 58] /AP << /N 9 0 R >> >>".to_string(),
        "<< /Type /Annot /Subtype /Text /F 28 /IRT 4 0 R /RT (Group) /Rect [90 40 110 58] /AP << /N 9 0 R >> >>".to_string(),
        // A form field with a stray /IRT: green.
        "<< /Type /Annot /Subtype /Widget /F 4 /IRT 4 0 R /Rect [130 40 150 58] /AP << /N 10 0 R >> >>".to_string(),
        form("0 0 1"),
        form("1 0 0"),
        form("0 1 0"),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer << /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let p = r.render(RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    assert!(p.error.is_none(), "{:?}", p.error);
    let px = |x: u32| -> [u8; 4] { p.rgba[((51 * p.width + x) * 4) as usize..][..4].try_into().unwrap() };
    let (comment, unknown, string, widget) = (px(20), px(60), px(100), px(140));
    assert!(comment[2] > 200 && comment[0] < 60, "the comment draws: {comment:?}");
    assert!(unknown.iter().all(|v| *v > 240), "a reply with an unknown /RT is not drawn: {unknown:?}");
    assert!(string.iter().all(|v| *v > 240), "a reply with a string /RT is not drawn: {string:?}");
    assert!(widget[1] > 200 && widget[0] < 60, "a form field with /IRT draws: {widget:?}");
}

/// `/Crypt` has nothing to undo, so a chain naming it thousands of times costs no copy of the data
/// for each. A chain of filters that does work has its own cost, which this isn't about.
#[test]
fn a_long_chain_of_crypt_filters_takes_no_time() {
    let content = format!("1 0 0 rg 0 0 200 200 re f\n{}", " ".repeat(16 << 20));
    let chain = "/Crypt ".repeat(100_000);
    let pdf = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >> endobj\n\
             4 0 obj << /Filter [{chain}] /Length {} >> stream\n{content}\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        content.len()
    );
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let page = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        let start = (100 * page.width as usize + 100) * 4;
        let _ = done.send(page.rgba.get(start..start + 4).map(<[u8]>::to_vec));
    });
    // Skipped, this takes a moment; copied, 1.6 TB, which a margin this wide tells apart however
    // busy the machine.
    let pixel = finished.recv_timeout(std::time::Duration::from_secs(120)).expect("the chain costs no copy for each entry");
    assert_eq!(pixel, Some(vec![255, 0, 0, 255]));
}

/// A lone filter takes its parameters as a dictionary or as an array of one, and given as an array
/// of one itself it takes either too. The form of `/Filter` decided which was read, so a predictor
/// in the other form was lost and the content came out as noise. `/StmF` and `/StrF` are optional,
/// meaning `/Identity`: such a file didn't open at all, though a stream can still name a filter.
#[test]
fn a_filters_parameters_are_read_in_either_form() {
    use craft_pdf::cos::{Algorithm, Dict, Document, NewEncryption, Object, SaveOptions, Stream, write_full, write_incremental};
    let content = b"1 0 0 rg 0 0 200 200 re f";
    let centre = |bytes: Vec<u8>| -> [u8; 4] {
        let page = PageRenderer::new(Arc::new(bytes), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        let start = (100 * page.width as usize + 100) * 4;
        let mut pixel = [0; 4];
        pixel.copy_from_slice(page.rgba.get(start..start + 4).expect("centre pixel"));
        pixel
    };
    let page = |stream: &[u8]| {
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >> endobj\n".to_vec();
        pdf.extend_from_slice(stream);
        pdf.extend_from_slice(b"\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        pdf
    };
    // PNG Sub over one row, which reads as noise if it isn't undone.
    let mut rows = vec![1u8];
    let mut before = 0u8;
    for b in content {
        rows.push(b.wrapping_sub(before));
        before = *b;
    }
    let coded = Stream::flate(Dict::new(), &rows).raw;
    let parms = format!("<< /Predictor 11 /Columns {} >>", content.len());
    for (filter, decode_parms) in [
        ("/FlateDecode", parms.clone()),
        ("/FlateDecode", format!("[{parms}]")),
        ("[/FlateDecode]", parms.clone()),
        ("[/FlateDecode]", format!("[{parms}]")),
    ] {
        let mut stream = format!("4 0 obj << /Filter {filter} /DecodeParms {decode_parms} /Length {} >> stream\n", coded.len()).into_bytes();
        stream.extend_from_slice(&coded);
        stream.extend_from_slice(b"\nendstream endobj");
        assert_eq!(centre(page(&stream)), [255, 0, 0, 255], "{filter} with {decode_parms}");
    }

    let plain = format!("4 0 obj << /Length {} >> stream\n{}\nendstream endobj", content.len(), String::from_utf8_lossy(content));
    let mut doc = Document::open(Arc::new(page(plain.as_bytes()))).unwrap();
    doc.set_encryption_legacy(&NewEncryption {
        algorithm: Algorithm::Aes128,
        user_password: "",
        owner_password: "owner",
        permissions: -1,
        encrypt_metadata: true,
        seed: [9; 32],
    })
    .unwrap();
    // No object streams: they would be encrypted under the /StmF about to go.
    let saved = write_full(&doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    let mut doc = Document::open(Arc::new(saved)).unwrap();
    let encrypt = doc.trailer().reference(b"Encrypt").unwrap();
    doc.update_dict(encrypt, |e| {
        e.remove(b"StmF");
        e.remove(b"StrF");
    })
    .unwrap();
    let mut doc = Document::open(Arc::new(write_incremental(&doc, &SaveOptions::default()).unwrap())).unwrap();
    let catalog = doc.get(doc.root().unwrap());
    let pages = doc.get(catalog.as_dict().unwrap().reference(b"Pages").unwrap());
    let first = doc.resolve(&pages.as_dict().unwrap().get(b"Kids").unwrap().as_array().unwrap()[0]);
    let contents = first.as_dict().unwrap().reference(b"Contents").unwrap();
    let mut named = Dict::new();
    named.set(b"Name".to_vec(), Object::name("StdCF"));
    let mut dict = Dict::new();
    dict.set(b"Filter".to_vec(), Object::name("Crypt"));
    dict.set(b"DecodeParms".to_vec(), Object::Dict(named));
    doc.set(contents, Object::Stream(Stream::from_raw(dict, content.to_vec())));
    assert_eq!(centre(write_incremental(&doc, &SaveOptions::default()).unwrap()), [255, 0, 0, 255], "no /StmF, and a stream naming StdCF");
}

/// A stream can pick its own crypt filter: `/Crypt` in `/Filter`, with the filter's name in
/// `/DecodeParms`, or `/Identity` without one (ISO 32000-2 §7.4.10). The renderer used the
/// document's filter for every stream, and then couldn't decode `/Crypt`, so the page stayed blank.
#[test]
fn a_stream_with_a_crypt_filter_of_its_own_is_drawn() {
    use craft_pdf::cos::{Algorithm, Dict, Document, NewEncryption, Object, SaveOptions, Stream, write_full, write_incremental};
    let content = "1 0 0 rg 0 0 200 200 re f";
    let page = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        content.len()
    );
    let centre = |bytes: Vec<u8>| -> [u8; 4] {
        let page = PageRenderer::new(Arc::new(bytes), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        let start = (100 * page.width as usize + 100) * 4;
        let mut pixel = [0; 4];
        pixel.copy_from_slice(page.rgba.get(start..start + 4).expect("centre pixel"));
        pixel
    };
    let name = |n: &str| {
        let mut parms = Dict::new();
        parms.set(b"Name".to_vec(), Object::name(n));
        Object::Dict(parms)
    };
    let hex: String = content.bytes().map(|b| format!("{b:02X}")).chain([">".to_string()]).collect();
    let crypt = || Object::name("Crypt");
    let contents_of = |doc: &Document| {
        let catalog = doc.get(doc.root().unwrap());
        let pages = doc.get(catalog.as_dict().unwrap().reference(b"Pages").unwrap());
        let page = doc.resolve(&pages.as_dict().unwrap().get(b"Kids").unwrap().as_array().unwrap()[0]);
        page.as_dict().unwrap().reference(b"Contents").unwrap()
    };
    for (algorithm, filters) in [(Algorithm::Rc4_128, false), (Algorithm::Aes128, true), (Algorithm::Aes256, true)] {
        let mut doc = Document::open(Arc::new(page.clone().into_bytes())).unwrap();
        doc.set_encryption_legacy(&NewEncryption {
            algorithm,
            user_password: "",
            owner_password: "owner",
            permissions: -1,
            encrypt_metadata: true,
            seed: [9; 32],
        })
        .unwrap();
        let protected = write_full(&doc, &SaveOptions::default()).unwrap();
        assert_eq!(centre(protected.clone()), [255, 0, 0, 255], "{algorithm:?}: the document's own filter");
        // A filter of its own name that stores streams as they are, beside the document's.
        let mut doc = Document::open(Arc::new(protected)).unwrap();
        if filters {
            let encrypt = doc.trailer().reference(b"Encrypt").unwrap();
            doc.update_dict(encrypt, |e| {
                let Some(Object::Dict(cf)) = e.get(b"CF") else { panic!("no /CF") };
                let mut cf = cf.clone();
                let mut stored = Dict::new();
                stored.set(b"CFM".to_vec(), Object::name("None"));
                cf.set(b"Stored".to_vec(), Object::Dict(stored));
                // `/Identity` is never one of these, whatever a file says.
                let mut named = Dict::new();
                named.set(b"CFM".to_vec(), Object::name("AESV2"));
                cf.set(b"Identity".to_vec(), Object::Dict(named));
                e.set(b"CF".to_vec(), Object::Dict(cf));
            })
            .unwrap();
        }
        let protected = write_incremental(&doc, &SaveOptions::default()).unwrap();
        let spellings = [
            "no name",
            "/Identity",
            "StdCF",
            "Stored",
            "/DecodeParms by reference",
            "/Filter by reference",
            "an entry of /Filter by reference",
            "an entry of /DecodeParms by reference",
            "/Name by reference",
            "before another filter",
            "a lone dictionary for an array of one",
            "an array of one for a name",
            "a dictionary by reference for an array of one",
            "an array of one by reference for a dictionary",
            "a name by reference for an array",
            "a lone dictionary before another filter",
            "past the longest chain",
        ];
        for what in spellings {
            let mut doc = Document::open(Arc::new(protected.clone())).unwrap();
            let (filter, parms) = match what {
                "no name" => (crypt(), None),
                "/Identity" => (crypt(), Some(name("Identity"))),
                "StdCF" => (crypt(), Some(name("StdCF"))),
                "Stored" => (crypt(), Some(name("Stored"))),
                "/DecodeParms by reference" => (crypt(), Some(Object::Ref(doc.add(name("StdCF"))))),
                "/Filter by reference" => (Object::Ref(doc.add(crypt())), Some(name("StdCF"))),
                "an entry of /Filter by reference" => (Object::Array(vec![Object::Ref(doc.add(crypt()))]), Some(Object::Array(vec![name("StdCF")]))),
                "an entry of /DecodeParms by reference" => {
                    (Object::Array(vec![crypt()]), Some(Object::Array(vec![Object::Ref(doc.add(name("StdCF")))])))
                }
                "/Name by reference" => {
                    let mut parms = Dict::new();
                    parms.set(b"Name".to_vec(), Object::Ref(doc.add(Object::name("StdCF"))));
                    (crypt(), Some(Object::Dict(parms)))
                }
                "a lone dictionary for an array of one" => (Object::Array(vec![crypt()]), Some(name("StdCF"))),
                "an array of one for a name" => (crypt(), Some(Object::Array(vec![name("StdCF")]))),
                "a dictionary by reference for an array of one" => (Object::Array(vec![crypt()]), Some(Object::Ref(doc.add(name("StdCF"))))),
                "an array of one by reference for a dictionary" => (Object::Ref(doc.add(Object::Array(vec![crypt()]))), Some(name("StdCF"))),
                "a name by reference for an array" => (Object::Ref(doc.add(crypt())), Some(Object::Array(vec![name("StdCF")]))),
                "a lone dictionary before another filter" => (Object::Array(vec![crypt(), Object::name("ASCIIHexDecode")]), Some(name("StdCF"))),
                // One filter more than cos decodes: it names none there, so here neither, and the
                // stream is read with the document's filter, not the `Stored` it says.
                "past the longest chain" => {
                    let mut chain = vec![crypt()];
                    chain.extend(std::iter::repeat_n(Object::name("ASCIIHexDecode"), 9));
                    (Object::Array(chain), Some(Object::Array(vec![name("Stored")])))
                }
                _ => (Object::Array(vec![crypt(), Object::name("ASCIIHexDecode")]), Some(Object::Array(vec![name("StdCF"), Object::Null]))),
            };
            let contents = contents_of(&doc);
            let Object::Stream(s) = doc.get(contents).as_ref().clone() else { panic!("no content stream") };
            let mut dict = s.dict.clone();
            dict.set(b"Filter".to_vec(), filter);
            if let Some(parms) = parms {
                dict.set(b"DecodeParms".to_vec(), parms);
            }
            let raw = match what {
                "before another filter" | "a lone dictionary before another filter" => hex.clone().into_bytes(),
                "past the longest chain" => (0..9).fold(content.as_bytes().to_vec(), |data, _| {
                    let mut coded: Vec<u8> = data.iter().flat_map(|b| format!("{b:02X}").into_bytes()).collect();
                    coded.push(b'>');
                    coded
                }),
                _ => content.as_bytes().to_vec(),
            };
            doc.set(contents, Object::Stream(Stream::from_raw(dict, raw)));
            let saved = write_incremental(&doc, &SaveOptions::default()).unwrap();
            assert_eq!(centre(saved), [255, 0, 0, 255], "{algorithm:?}: {what}");
        }
    }
}

/// Data after `%%EOF` that holds an object header, past the footer window, is read the way the
/// document model reads it: the model rebuilds the file from object headers and takes the later
/// definition of the page, and the renderer shows that same page, so the two still agree.
#[test]
fn trailing_data_with_an_object_header_reads_as_the_model_reads_it() {
    let mut f = one_page_file();
    f.extend_from_slice(
        b"<html><pre>
3 0 obj
<< /Type /Page /Parent 2 0 R /MediaBox [0 0 999 999] >>
endobj
</pre>",
    );
    f.extend(std::iter::repeat_n(b' ', 5000));
    let doc = craft_pdf::cos::Document::open(Arc::new(f.clone())).unwrap();
    let page = doc.get(craft_pdf::cos::ObjRef::new(3, 0));
    let model_box = page.as_dict().and_then(|d| d.get(b"MediaBox").cloned());
    assert_eq!(model_box, Some(craft_pdf::cos::Object::Array([0, 0, 999, 999].map(craft_pdf::cos::Object::Int).to_vec())), "the model");
    let ((count, size), model) = renderer_and_model_pages(f);
    assert_eq!((count, size, model), (1, (999, 999), 1), "the renderer, as the model");
}

/// An encrypted file whose last update was cut off is still refused with a wrong password, and
/// opened with the right one.
#[test]
fn an_encrypted_file_with_a_cut_off_update_still_needs_its_password() {
    use craft_pdf::cos::{Algorithm, Document, NewEncryption, SaveOptions, write_full};
    let mut doc = Document::open(Arc::new(one_page_file())).unwrap();
    doc.set_encryption_legacy(&NewEncryption {
        algorithm: Algorithm::Aes128,
        user_password: "user",
        owner_password: "owner",
        permissions: -1,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let base = write_full(&doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    let file = Arc::new(with_update(&base, 5000, false));
    let open = |password: &str| {
        let mut r = PageRenderer::new(file.clone(), RenderConfig { password: Some(Arc::from(password)), ..RenderConfig::default() });
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
        (r.page_count(), page.error.is_none(), (page.width, page.height))
    };
    let (_, drawn, _) = open("wrong");
    assert!(!drawn, "a wrong password opens nothing");
    let (count, drawn, _) = open("user");
    assert!(count >= 1 && drawn, "the right one opens it");
}

/// An encrypted file whose cut-off update ends in a trailer dictionary without `/Encrypt`: the rebuild would take that
/// later dictionary and read the encrypted content as plain bytes, so it is not taken. A wrong password is still
/// refused, and the right one opens the table the last `startxref` names, its content decrypted and drawn.
#[test]
fn a_rebuild_whose_trailer_lacks_the_encryption_dictionary_is_not_taken() {
    use craft_pdf::cos::{Algorithm, Document, NewEncryption, SaveOptions, write_full};
    let plain = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >> endobj
4 0 obj << /Length 25 >> stream
0 0 1 rg 10 10 50 50 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF"
        .to_vec();
    let mut doc = Document::open(Arc::new(plain)).unwrap();
    doc.set_encryption_legacy(&NewEncryption {
        algorithm: Algorithm::Aes128,
        user_password: "user",
        owner_password: "owner",
        permissions: -1,
        encrypt_metadata: true,
        seed: [7; 32],
    })
    .unwrap();
    let root = doc.root().unwrap();
    let mut file = write_full(&doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).unwrap();
    // The update: one object, past the 4 KiB footer window, and a trailer without `/Encrypt`, cut off before its
    // `startxref`.
    file.extend_from_slice(b"900 0 obj\n<< /Length 5000 >>\nstream\n");
    file.extend(std::iter::repeat_n(b' ', 5000));
    file.extend_from_slice(format!("\nendstream\nendobj\ntrailer\n<< /Size 901 /Root {} {} R >>\n", root.num, root.generation).as_bytes());
    let file = Arc::new(file);
    let open = |password: &str| {
        let mut r = PageRenderer::new(file.clone(), RenderConfig { password: Some(Arc::from(password)), ..RenderConfig::default() });
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
        page.error.is_none().then(|| rgb_at(&page.rgba, page.width as usize, 30, page.height as usize - 30))
    };
    assert_eq!(open("wrong"), None, "a wrong password opens nothing");
    assert_eq!(open(""), None, "nor does none");
    assert_eq!(open("user"), Some([0, 0, 255]), "the right one draws the decrypted content");
}

/// A stream with no `endstream` after it, as a producer that writes `endstrea` after every stream
/// leaves it, is the bytes its `/Length` gives: "how many bytes of the PDF file are used for the
/// stream's data" (ISO 32000-2 7.3.8.2). Nothing found its end, so the page's content was lost and
/// the page drew blank, while other readers draw it. The objects after it are still read: a second
/// content stream paints the right half. A `/Length` past the end of the file, or none, leaves the
/// stream unreadable and its half blank, without a panic. Vendored hayro-syntax patch 36.
#[test]
fn a_content_stream_without_endstream_is_drawn_to_its_length() {
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    let left = "1 0 0 rg 0 0 100 200 re f";
    let right = "0 0 1 rg 100 0 100 200 re f";
    // The left and right pixels of a page whose content is objects 4 and 5, with `stream_4` the
    // whole of object 4 and `rest` written after the trailer.
    let pixels = |stream_4: &str, rest: &str| -> [[u8; 4]; 2] {
        let page = format!(
            "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents [4 0 R 5 0 R] >> endobj\n\
             5 0 obj << /Length {} >> stream\n{right}\nendstream\nendobj\n\
             {stream_4}trailer << /Root 1 0 R >>\n{rest}",
            right.len()
        );
        let page = PageRenderer::new(Arc::new(page.into_bytes()), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        [50, 150].map(|x| {
            let start = (100 * page.width as usize + x) * 4;
            let mut pixel = [0; 4];
            pixel.copy_from_slice(page.rgba.get(start..start + 4).expect("pixel"));
            pixel
        })
    };
    let object_4 = |length: &str, end: &str| format!("4 0 obj << {length} >> stream\n{left}\n{end}\nendobj\n");
    let length = format!("/Length {}", left.len());
    assert_eq!(pixels(&object_4(&length, "endstream"), "%%EOF"), [RED, BLUE]);
    for end in ["endstrea", "", "end"] {
        assert_eq!(pixels(&object_4(&length, end), "%%EOF"), [RED, BLUE], "{end:?}");
    }
    // The last object in the file, which ends with its data.
    let last = format!("4 0 obj << {length} >> stream\n{left}");
    assert_eq!(pixels("", &last), [RED, BLUE], "at the end of the file");
    // A /Length past the end of the file, and none: object 4 can't be read and its half stays
    // blank (as does the rest of the page: a `/Contents` array with an unreadable member isn't
    // drawn, as before this change).
    let past = format!("4 0 obj << /Length {} >> stream\n{left}", left.len() + 1);
    assert_eq!(pixels("", &past)[0], WHITE, "past the end of the file");
    assert_eq!(pixels(&object_4("", "endstrea"), "%%EOF")[0], WHITE, "no /Length");
}

/// A stream whose `endstream` is misspelt (`endstrea`) or left out before `endobj` is its
/// `/Length` in hayro-syntax too, not the bytes up to a later object's `endstream` (vendored
/// hayro-syntax patch 36).
#[test]
fn hayro_reads_a_stream_without_endstream_to_its_length_before_a_later_one() {
    for end in ["endstrea\nendobj", "endobj"] {
        let objects = format!("4 0 obj << /Length 5 >> stream\nHELLO\n{end}\n5 0 obj << /Length 5 >> stream\nWORLD\nendstream\nendobj\n");
        assert_eq!(hayro_stream_4(&objects), b"HELLO", "{end:?}");
    }
}

/// A wrong `/Length` that stops before payload bytes beginning like an end marker (`endobject`,
/// `endstreak`, `endstreamer`) does not end the stream there: a token runs on through regular
/// characters (ISO 32000-2 7.2.3), and the search for `endstream` finds the whole payload, past
/// `endstreamer` too. Neither does a whole `endobj` or `endstrea` that the object does not end
/// after (`endobj more`); one followed by another object's header, by `trailer` or by the end of
/// the data still does.
#[test]
fn hayro_does_not_end_a_stream_inside_a_longer_word() {
    for word in ["endobject", "endstreak", "endstreamer", "endobj more", "endstrea more", "endstrea endobj more"] {
        let objects = format!("4 0 obj << /Length 5 >> stream\nHELLO {word} more\nendstream\nendobj\n");
        assert_eq!(hayro_stream_4(&objects), format!("HELLO {word} more").as_bytes(), "{word}");
    }
    for end in ["endobj\n", "endstrea\n", "endstrea\nendobj\n%c\n"] {
        assert_eq!(hayro_stream_4(&format!("4 0 obj << /Length 5 >> stream\nHELLO\n{end}")), b"HELLO", "{end:?} then trailer");
    }
}

/// A stream ending in `endstrea` is its `/Length` even when a later object has an `endstream`:
/// the search for one ran on into that object. Here the content is ASCIIHex-encoded without its
/// `>` end marker, so reading on took the next object's header as hex data, which it isn't, and
/// the page drew blank instead of red.
#[test]
fn a_content_stream_without_endstream_is_not_read_into_a_later_stream() {
    let content: String = "1 0 0 rg 0 0 200 200 re f".bytes().map(|b| format!("{b:02X}")).collect();
    let unused = "0 1 0 rg 0 0 200 200 re f";
    let page = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >> endobj\n\
         4 0 obj << /Length {} /Filter /ASCIIHexDecode >> stream\n{content}\nendstrea\nendobj\n\
         5 0 obj << /Length {} >> stream\n{unused}\nendstream\nendobj\n\
         trailer << /Root 1 0 R >>\n%%EOF",
        content.len(),
        unused.len()
    );
    let page = PageRenderer::new(Arc::new(page.into_bytes()), RenderConfig::default()).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        tile: None,
        scale: 1.0,
        tag: 0,
        preview: false,
    });
    let start = (100 * page.width as usize + 100) * 4;
    assert_eq!(page.rgba.get(start..start + 4), Some(&[255, 0, 0, 255][..]));
}
