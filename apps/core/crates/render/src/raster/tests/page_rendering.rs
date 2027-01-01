use super::*;

/// #1203: a /Lab colour space must honour its own /WhitePoint. The old path
/// fed every Lab value to the ICC transform as if the white point were D50,
/// shifting non-D50 pages several levels per channel (for example a D65
/// blue came out 45 levels too red). Conversion and expected values follow
/// ISO 32000-2 §8.6.5.4 with the space's own /WhitePoint [0.9505 1 1.089].
#[test]
fn lab_honours_the_space_white_point() {
    let render = |l: f32, a: f32, b: f32| -> [u8; 4] {
        let content = format!("/L cs {l} {a} {b} sc 0 0 200 200 re f");
        let bytes = format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << /L [/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>] >> >> /Contents 4 0 R >> endobj\n\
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
        assert!(page.error.is_none(), "Lab ({l} {a} {b}): {:?}", page.error);
        assert_eq!((page.width, page.height), (200, 200));
        page.rgba[(100 * page.width as usize + 100) * 4..][..4].try_into().unwrap()
    };

    for (l, a, b, expected) in [
        (40.0, 20.0, -60.0, [19, 90, 194, 255]),
        (70.0, -50.0, 30.0, [77, 193, 114, 255]),
        (60.0, 0.0, -40.0, [87, 148, 215, 255]),
        (50.0, 60.0, 40.0, [217, 61, 55, 255]),
        (30.0, 40.0, 20.0, [130, 37, 42, 255]),
    ] {
        let got = render(l, a, b);
        for (channel, (got, want)) in got.iter().zip(expected).enumerate() {
            assert!((*got).abs_diff(want) <= 2, "Lab ({l} {a} {b}) channel {channel}: got {got:?}, expected {expected:?}");
        }
    }
}

/// What an ICC profile reads as is kept. If what it falls back to were kept with it, a page
/// selecting the last of a chain first would build each space on the one before, and no read
/// would be deep: 20,000 levels past the limit, for whatever walks the space to paint with it.
#[test]
fn a_chain_built_on_spaces_already_read_ends() {
    const LINKS: u32 = 20_000;
    let selected: String = (0..LINKS).rev().map(|i| format!("/C{i} cs\n")).collect();
    let content = format!("1 0 0 rg 0 0 100 100 re f\n{selected}0 sc 100 100 100 100 re f");
    let spaces: String = (0..LINKS).map(|i| format!("/C{i} [/ICCBased {} 0 R] ", 10 + i)).collect();
    let around: [&dyn Fn(&str) -> String; 4] = [
        &|next| format!("[/Pattern {next}]"),
        &|next| format!("[/Indexed {next} 1 <0011>]"),
        &|next| format!("[/Separation /A {next} 5 0 R]"),
        &|next| format!("[/DeviceN [/A] {next} 5 0 R]"),
    ];
    for around in around {
        let mut objects: String = (0..LINKS)
            .map(|i| {
                let alternate = around(&format!("[/ICCBased {} 0 R]", 11 + i));
                format!("{} 0 obj << /N 1 /Alternate {alternate} /Length 1 >> stream\nx\nendstream endobj\n", 10 + i)
            })
            .collect();
        objects.push_str(&format!("{} 0 obj << /N 1 /Length 1 >> stream\nx\nendstream endobj\n", 10 + LINKS));
        let page = page_with_colour_spaces(&spaces, &objects, &content);
        assert!(page.error.is_none(), "{}: {:?}", around("next"), page.error);
        let start = ((150 * page.width as usize) + 50) * 4;
        assert_eq!(page.rgba.get(start..start + 4), Some(&[255, 0, 0, 255][..]), "{}: what comes before it drew", around("next"));
    }
}

/// An object that holds only a reference stands for what that names, stored on its own or in an
/// object stream. Read as a number it was the reference's own object number: here 8 names 7, 7
/// names 6 and 6 holds 1, and that read as 7, which drew white. A chain past the limit, and so a
/// cycle, reads as a missing object does.
#[test]
fn a_reference_to_a_reference_is_what_it_names() {
    let file = |decode: &str, objects: &str| -> Vec<u8> {
        let content = "1 0 0 rg 0 0 200 200 re f q 200 0 0 200 0 0 cm /Im Do Q";
        format!(
            "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im 5 0 R >> >> /Contents 4 0 R >> endobj\n\
                 4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
                 5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Decode {decode} /Filter /ASCIIHexDecode /Length 3 >> stream\n40>\nendstream endobj\n\
                 {objects}\n\
                 trailer << /Root 1 0 R >>\n%%EOF",
            content.len()
        )
        .into_bytes()
    };
    let draw = |bytes: Vec<u8>| -> [u8; 4] {
        let page = PageRenderer::new(Arc::new(bytes), RenderConfig::default()).render(RenderRequest {
            page: 0,
            kind: RequestKind::Pixels,
            tile: None,
            scale: 1.0,
            tag: 0,
            preview: false,
        });
        assert!(page.error.is_none(), "{:?}", page.error);
        let start = (100 * page.width as usize + 100) * 4;
        let mut pixel = [0; 4];
        pixel.copy_from_slice(page.rgba.get(start..start + 4).expect("centre pixel"));
        pixel
    };
    let grey = draw(file("[1 0]", ""));
    assert_eq!(grey, [191, 191, 191, 255]);

    let chain = "6 0 obj 1 endobj 7 0 obj 6 0 R endobj 8 0 obj 7 0 R endobj";
    assert_eq!(draw(file("[8 0 R 0]", chain)), grey, "stored on their own");
    let doc = craft_pdf::cos::Document::open(Arc::new(file("[8 0 R 0]", chain))).unwrap();
    let packed = craft_pdf::cos::write_full(&doc, &craft_pdf::cos::SaveOptions::default()).unwrap();
    assert!(packed.windows(7).any(|w| w == b"/ObjStm"), "the save packs them");
    assert_eq!(draw(packed), grey, "stored in an object stream");
    assert_eq!(draw(file("9 0 R", "9 0 obj 10 0 R endobj 10 0 obj [1 0] endobj")), grey, "not only numbers");
    let commented = "6 0 obj 1 endobj 7 0 obj 6 %c\n0 R endobj 8 0 obj 7 0 %c\nR endobj";
    assert_eq!(draw(file("[8 %c\n0 R 0]", commented)), grey, "a comment counts as white space");

    let links = |n: usize| -> String {
        let links: String = (0..n).map(|i| format!("{} 0 obj {} 0 R endobj\n", 10 + i, 11 + i)).collect();
        format!("{links}{} 0 obj 1 endobj", 10 + n)
    };
    let missing = draw(file("[99 0 R 0]", ""));
    assert_ne!(missing, grey);
    assert_eq!(draw(file("[10 0 R 0]", &links(32))), grey, "32 references are followed");
    assert_eq!(draw(file("[10 0 R 0]", &links(33))), missing, "33 aren't");
    assert_eq!(draw(file("[6 0 R 0]", "6 0 obj 6 0 R endobj")), missing, "nor is a cycle");
}

#[test]
fn watchdog_skips_a_stuck_page_and_keeps_rendering() {
    let mut pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    // Exercise the original private-worker replacement guarantee. Shared
    // contention gets one isolated attempt, covered by the tests above.
    *lock(&pool.shared.parser.state) = ParserState::Private;
    pool.shared.parser.valid.store(false, Ordering::Release);
    pool.set_stuck_after(std::time::Duration::ZERO);
    let gate = render_gate(0, false);
    *lock(&pool.shared.render_gates) = vec![gate.clone()];
    let req = |page| RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag: 0, ..Default::default() };
    pool.set_queue(vec![req(0)]);
    gate.entered.wait();
    let first = pool.try_recv().expect("the watchdog answers while the render is held");
    assert!(first.error.as_deref().is_some_and(|e| e.contains("took longer")), "{:?}", first.error);
    // A zero allowance would give up on the healthy page 2 as well.
    pool.set_stuck_after(std::time::Duration::from_secs(60));
    // The single worker is stuck, yet page 2 still renders (on the replacement worker).
    pool.set_queue(vec![req(1)]);
    let second = receive_before_deadline(&pool);
    assert!(second.error.is_none() && second.request.page == 1, "{:?}", second.error);
    // Asking for the stuck page again fails fast instead of trapping another worker.
    pool.set_queue(vec![req(0)]);
    let again = receive_before_deadline(&pool);
    assert!(again.error.as_deref().is_some_and(|e| e.contains("skipped earlier")), "{:?}", again.error);
    // The released worker notices its slot was cleared; its late result is dropped.
    gate.release.wait();
    gate.finished.wait();
    assert!(pool.try_recv().is_none());
}

#[test]
fn a_request_being_rendered_is_not_rendered_again() {
    let pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 2, RenderConfig::default());
    let gate = render_gate(0, true);
    *lock(&pool.shared.render_gates) = vec![gate.clone()];
    let req = |page| RenderRequest { page, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag: 0, ..Default::default() };
    pool.set_queue(vec![req(0)]);
    gate.entered.wait();
    // What the canvas sends next: the page it is still waiting for, then another one.
    pool.set_queue(vec![req(0), req(1)]);
    let other = receive_before_deadline(&pool);
    assert!(other.error.is_none(), "{:?}", other.error);
    assert_eq!(other.request.page, 1);
    // Page 2 went to the idle worker instead of waiting behind a second copy of page 1.
    assert_eq!(pool.shared.render_started.load(Ordering::Relaxed), 2, "each page rendered once");
    gate.release.wait();
    let first = receive_before_deadline(&pool);
    assert!(first.error.is_none(), "{:?}", first.error);
    assert_eq!(first.request.page, 0);
    assert_eq!(pool.shared.render_started.load(Ordering::Relaxed), 2, "each page rendered once");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn replacing_an_in_flight_request_does_not_delay_the_replacement() {
    use std::time::{Duration, Instant};

    let pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    let a = RenderRequest { page: 0, scale: 0.5, tag: 101, ..Default::default() };
    let b = RenderRequest { page: 1, scale: 0.5, tag: 102, ..Default::default() };
    *lock(&pool.shared.slow_page) = Some((a.page, Duration::from_secs(10)));
    pool.set_queue(vec![a]);

    let started = Instant::now();
    while pool.shared.render_started.load(Ordering::Relaxed) == 0 {
        assert!(started.elapsed() < Duration::from_secs(2), "request A never started");
        std::thread::sleep(Duration::from_millis(1));
    }

    let replaced = Instant::now();
    pool.set_queue(vec![b]);
    assert!(
        lock(&pool.shared.workers).iter().filter_map(|slot| slot.active()).any(|busy| busy.cancelled.load(Ordering::Acquire)),
        "request A was not cancelled"
    );
    let page = receive_before_deadline(&pool);
    assert_eq!(page.request, b);
    assert!(page.error.is_none(), "replacement request failed: {:?}", page.error);
    assert!(replaced.elapsed() < Duration::from_secs(3), "obsolete request A delayed B");

    let deadline = Instant::now() + Duration::from_millis(100);
    while Instant::now() < deadline {
        assert!(pool.try_recv().is_none(), "obsolete request produced a result");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn request_removed_before_busy_publication_skips_parser_acquisition() {
    use std::{sync::mpsc, time::Duration};

    let pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    let a = RenderRequest { page: 0, scale: 0.5, tag: 201, ..Default::default() };
    let b = RenderRequest { page: 1, scale: 0.5, tag: 202, ..Default::default() };
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *lock(&pool.shared.busy_publish_gate) = Some(BusyPublishGate { request: a, entered: entered_tx, release: Arc::new(Mutex::new(release_rx)) });

    pool.set_queue(vec![a]);
    entered_rx.recv_timeout(Duration::from_secs(2)).expect("request A passed its first obsolescence check");
    assert!(!lock(&pool.shared.workers).iter().filter_map(|slot| slot.active()).any(|busy| same_request(busy.request, a)));
    pool.set_queue(vec![b]);
    release_tx.send(()).unwrap();

    let page = receive_before_deadline(&pool);
    assert_eq!(page.request, b);
    assert!(page.error.is_none(), "replacement request failed: {:?}", page.error);
    assert_eq!(*lock(&pool.shared.parser_stage_entries), vec![b], "obsolete A must not enter parser acquisition");
    assert_eq!(pool.shared.render_started.load(Ordering::Relaxed), 1, "only replacement B is rasterized");
    assert!(pool.try_recv().is_none(), "obsolete request A did not publish a stale result");
}

#[test]
fn effective_scale_never_exceeds_the_caps() {
    for (w, h, s) in [(934_775_807.0, 792.0, 0.25), (612.0, 792.0, 0.0), (1.0e9, 1.0e9, 1.0), (612.0, 792.0, 2.0)] {
        let k = super::super::effective_scale(w, h, s);
        assert!(k > 0.0 && k.is_finite(), "{w}×{h} @ {s}: {k}");
        assert!(w * k <= super::super::MAX_SIDE + 1.0 && h * k <= super::super::MAX_SIDE + 1.0, "{w}×{h} @ {s}: {k}");
        assert!(w * k * h * k <= super::super::MAX_PIXELS * 1.01, "{w}×{h} @ {s}: {k}");
    }
    assert_eq!(super::super::effective_scale(612.0, 792.0, 2.0), 2.0);
}

#[test]
fn renders_a_blue_rectangle() {
    let pool = RenderPool::new(Arc::new(ONE_PAGE.to_vec()), 1, RenderConfig::default());
    pool.set_queue(vec![RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 7, ..Default::default() }]);
    let page = loop {
        if let Some(p) = pool.try_recv() {
            break p;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height, page.request.tag), (100, 50, 7));
    // Pixel (20, 30) in y-down device space is inside the rect drawn at y 10..30 (y-up).
    let px = |x: u32, y: u32| &page.rgba[((y * page.width + x) * 4) as usize..][..4];
    assert_eq!(px(20, 30), &[0, 0, 255, 255]);
    assert_eq!(px(80, 5), &[255, 255, 255, 255]);
}

#[test]
fn pixels_are_a_plain_renders_bytes_in_a_buffer_a_gui_can_take_over() {
    let mut r = PageRenderer::new(Arc::new(ONE_PAGE.to_vec()), RenderConfig::default());
    let out = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 2.0, tag: 0, ..Default::default() });
    assert!(out.error.is_none(), "{:?}", out.error);
    // The same bytes as hayro's own render to a pixmap, with the same settings.
    let pdf = Pdf::new(Arc::new(ONE_PAGE.to_vec())).expect("parses");
    let pages = pdf.pages();
    let page = pages.first().expect("a page");
    let rs = RenderSettings { x_scale: 2.0, y_scale: 2.0, width: Some(200), height: Some(100), bg_color: WHITE, ..Default::default() };
    let plain = hayro::render(page, &RenderCache::new(), &RenderConfig::default().settings(), &rs);
    assert_eq!((out.width, out.height), (200, 100));
    assert_eq!(&*out.rgba, plain.data_as_u8_slice());
    // Whole pixels, aligned, handed over without a copy.
    let at = out.rgba.as_ptr();
    assert_eq!(at as usize % 4, 0);
    let words = out.rgba.into_words();
    assert_eq!(words.as_ptr().cast::<u8>(), at);
}

#[test]
fn render_into_a_buffer_of_the_wrong_length_leaves_it_untouched() {
    let pdf = Pdf::new(Arc::new(ONE_PAGE.to_vec())).expect("parses");
    let pages = pdf.pages();
    let page = pages.first().expect("a page");
    let rs = RenderSettings { width: Some(10), height: Some(10), bg_color: WHITE, ..Default::default() };
    let settings = RenderConfig::default().settings();
    for len in [0, 399, 401, 4000] {
        let mut buf = vec![7u8; len];
        render_into(page, &RenderCache::new(), &settings, &rs, &mut buf);
        assert!(buf.iter().all(|&b| b == 7), "a {len}-byte buffer was written");
    }
}

#[test]
fn missing_page_and_garbage_input_fail_gracefully() {
    let mut r = PageRenderer::new(Arc::new(ONE_PAGE.to_vec()), RenderConfig::default());
    assert!(r.render(RenderRequest { page: 9, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }).error.is_some());
    let mut g = PageRenderer::new(Arc::new(b"not a pdf at all".to_vec()), RenderConfig::default());
    assert_eq!(g.page_count(), 0);
    assert!(g.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() }).error.is_some());
}

#[test]
fn scale_is_clamped_for_huge_pages() {
    // A 200-inch-square page at 4x would be 57,600 px per side.
    let s = effective_scale(14_400.0, 14_400.0, 4.0);
    assert!(14_400.0 * s <= MAX_SIDE + 0.5);
    assert!((14_400.0 * s).powi(2) <= MAX_PIXELS * 1.01);
}

/// Issue #102: an A4 page (595.28×841.89 pt) rendered 595×841 at 72 dpi, dropping the last
/// partial row and column. Like pdftoppm it is now 596×842, the edge pixels partly covered.
#[test]
fn fractional_page_sizes_round_up() {
    let pdf = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595.28 841.89] /Contents 4 0 R >> endobj
4 0 obj << /Length 31 >> stream
0 0 1 rg 0 0 595.28 841.89 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut r = PageRenderer::new(Arc::new(pdf.to_vec()), RenderConfig::default());
    let req = RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() };
    let p = r.render(req);
    assert!(p.error.is_none(), "{:?}", p.error);
    assert_eq!((p.width, p.height), (596, 842));
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    assert_eq!(px(594, 840), vec![0, 0, 255, 255]);
    // The partial column and row blend the fill into the white page.
    for (x, y) in [(595, 400), (300, 841), (595, 841)] {
        let c = px(x, y);
        assert!(c[0] < 255 && c[2] == 255, "({x}, {y}) is not partly covered: {c:?}");
    }
    assert_eq!(r.render(RenderRequest { scale: 300.0 / 72.0, ..req }).width, 2481);
    // A tile over the corner draws the same edge pixels.
    let t = r.render(RenderRequest { tile: Some(Tile { x: 594, y: 840, w: 2, h: 2 }), ..req });
    assert_eq!((t.width, t.height), (2, 2));
    assert_eq!(&t.rgba[12..16], &px(595, 841)[..]);
    // Float noise doesn't add a row: Letter at 150 dpi is 1275 px wide.
    assert_eq!((device_pixels(612.0, 150.0 / 72.0), device_pixels(0.2, 1.0), device_pixels(f32::NAN, 1.0)), (1275, 1, 1));
}

/// A checkbox whose `/AP /N` is a state dictionary must draw the `/AS` state; a NoView
/// annotation must not draw at all. (Regression test for the vendored hayro patch.)
#[test]
fn widget_appearance_states() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R 7 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /T (cb) /V /Yes /AS /Yes /Rect [10 10 30 30]
   /AP << /N << /Yes 5 0 R /Off 6 0 R >> >> >> endobj
5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Length 24 >> stream
1 0 0 rg 0 0 20 20 re f
endstream endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Length 24 >> stream
0 0 1 rg 0 0 20 20 re f
endstream endobj
7 0 obj << /Type /Annot /Subtype /Square /F 32 /Rect [60 60 90 90] /AP << /N 8 0 R >> >> endobj
8 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 30 30] /Length 24 >> stream
0 1 0 rg 0 0 30 30 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";
    let mut r = PageRenderer::new(Arc::new(pdf.to_vec()), RenderConfig::default());
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(p.error.is_none(), "{:?}", p.error);
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    assert_eq!(px(20, 80), vec![255, 0, 0, 255], "checkbox must show its /Yes state");
    assert_eq!(px(75, 25), vec![255, 255, 255, 255], "NoView annotation must not be drawn");
}

/// An appearance whose /BBox is a line or a point, or whose /Matrix collapses it to one, has
/// no mapping onto the annotation's /Rect: the scale (/Rect size over transformed box size)
/// divided by zero, and the infinite or NaN matrix reached the device with everything the
/// appearance drew. Vendored hayro-interpret patch: such appearances are skipped. Clipped to
/// their box they show nothing, and MuPDF and Poppler draw nothing for them either.
#[test]
fn degenerate_annotation_appearances_are_skipped() {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, Paint, PathDrawMode, SoftMask, TransformExt, interpret_page,
    };
    use kurbo::{Affine, BezPath, Rect};

    /// Counts the geometry that reaches a device, and how much of it is not finite.
    #[derive(Default)]
    struct Geometry {
        drawn: usize,
        non_finite: usize,
    }
    impl Geometry {
        fn see(&mut self, finite: bool) {
            self.drawn += 1;
            self.non_finite += usize::from(!finite);
        }
    }
    impl<'a> Device<'a> for Geometry {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: BlendMode) {}
        fn draw_path(&mut self, path: &BezPath, transform: Affine, _: &Paint<'a>, _: &PathDrawMode) {
            self.see(path.is_finite() && transform.is_finite());
        }
        fn push_clip_path(&mut self, clip: &ClipPath) {
            self.see(clip.path.is_finite());
        }
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
        fn draw_glyph(&mut self, _: &Glyph<'a>, transform: Affine, glyph_transform: Affine, _: &Paint<'a>, _: &GlyphDrawMode) {
            self.see(transform.is_finite() && glyph_transform.is_finite());
        }
        fn draw_image(&mut self, _: Image<'a, '_>, transform: Affine) {
            self.see(transform.is_finite());
        }
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }

    let pdf = |form: &str| {
        let content = "1 0 0 rg 0 0 20 20 re f BT /F1 12 Tf 2 5 Td (Hi) Tj ET";
        format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Square /Rect [10 10 60 40] /AP << /N 5 0 R >> >> endobj
5 0 obj << /Type /XObject /Subtype /Form {form} /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Length {} >> stream
{content}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        )
    };
    let geometry = |bytes: &[u8]| {
        let parsed = Pdf::new(Arc::new(bytes.to_vec())).expect("parses");
        let page = &parsed.pages()[0];
        let cache = InterpreterCache::new();
        let initial = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(initial, Rect::new(0.0, 0.0, 100.0, 100.0), &cache, page.xref(), InterpreterSettings::default());
        let mut device = Geometry::default();
        interpret_page(page, &mut ctx, &mut device);
        device
    };
    let render = |bytes: Vec<u8>| {
        let mut r = PageRenderer::new(Arc::new(bytes), RenderConfig::default());
        r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() })
    };
    for (case, form) in [
        ("zero-width /BBox", "/BBox [0 0 0 20]"),
        ("zero-height /BBox", "/BBox [0 0 20 0]"),
        ("point /BBox", "/BBox [5 5 5 5]"),
        ("/Matrix with a zero column", "/BBox [0 0 20 20] /Matrix [0 0 0 1 0 0]"),
        ("/Matrix with a zero row", "/BBox [0 0 20 20] /Matrix [1 0 0 0 0 0]"),
    ] {
        let bytes = pdf(form).into_bytes();
        let device = geometry(&bytes);
        assert_eq!(device.non_finite, 0, "{case}: {} of {} drawing calls were not finite", device.non_finite, device.drawn);
        let p = render(bytes);
        assert!(p.error.is_none(), "{case}: {:?}", p.error);
        assert!(p.rgba.as_chunks::<4>().0.iter().all(|c| *c == [255, 255, 255, 255]), "{case}: nothing is drawn");
    }

    // A valid appearance still reaches the device, and fills its /Rect and only its /Rect.
    let valid = pdf("/BBox [0 0 20 20]").into_bytes();
    let device = geometry(&valid);
    assert!(device.drawn >= 4 && device.non_finite == 0, "{} drawn, {} non-finite", device.drawn, device.non_finite);
    let p = render(valid);
    assert!(p.error.is_none(), "{:?}", p.error);
    let px = |x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    assert_eq!(px(11, 61), vec![255, 0, 0, 255]);
    assert_eq!(px(58, 88), vec![255, 0, 0, 255]);
    assert_eq!(px(61, 75), vec![255, 255, 255, 255], "right of /Rect");
    assert_eq!(px(30, 58), vec![255, 255, 255, 255], "above /Rect");
}

/// ISO 32000-2 §12.5.5: the transformed appearance box is scaled and translated so that its
/// lower-left and upper-right corners land on those of /Rect. The translation ignored the
/// scale, so a box that doesn't start at the origin and differs in size from /Rect was drawn
/// shifted, partly outside /Rect (vendored hayro-interpret patch). MuPDF, Poppler, PDFium and
/// pdf.js fill /Rect exactly for each of these.
#[test]
fn annotation_appearance_box_maps_onto_rect() {
    let filled = |form: &str, content: &str| {
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Square /Rect [10 10 60 40] /AP << /N 5 0 R >> >> endobj
5 0 obj << /Type /XObject /Subtype /Form {form} /Length {} >> stream
{content}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{form}: {:?}", p.error);
        // The bounding box of everything drawn, in device pixels.
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for y in 0..p.height {
            for x in 0..p.width {
                if p.rgba[((y * p.width + x) * 4) as usize..][..4] != [255, 255, 255, 255] {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                }
            }
        }
        (x0, y0, x1, y1)
    };
    // /Rect [10 10 60 40] is device x 10..=59, y 60..=89.
    let rect = (10, 60, 59, 89);
    for (form, content) in [
        ("/BBox [10 10 30 30]", "1 0 0 rg 10 10 20 20 re f"),
        ("/BBox [0 0 20 20] /Matrix [1 0 0 1 10 10]", "1 0 0 rg 0 0 20 20 re f"),
        ("/BBox [-20 -5 0 15]", "1 0 0 rg -20 -5 20 20 re f"),
        // Unchanged: a box at the origin, and an offset box as large as /Rect.
        ("/BBox [0 0 20 20]", "1 0 0 rg 0 0 20 20 re f"),
        ("/BBox [100 100 150 130]", "1 0 0 rg 100 100 50 30 re f"),
    ] {
        assert_eq!(filled(form, content), rect, "{form}");
    }
}

/// #2583, #1869: a sticky note carries the NoRotate flag (`/F` bit 5), so on a page with
/// `/Rotate` its icon stays upright as displayed, turned about the upper-left corner of its
/// `/Rect`, which stays where it is on the page (ISO 32000-2 §12.5.3). It was drawn turned with
/// the page, in `/Rect` as displayed (vendored hayro-interpret patch 37). A note without the
/// flag still turns with the page. `Annotation::shown_rect` is where the UI hit-tests the
/// note, and must be where it is drawn.
#[test]
fn no_rotate_notes_stay_upright_at_their_corner_on_rotated_pages() {
    // A 30 × 20 appearance: red in its top-left quarter, blue elsewhere.
    let content = "0 0 1 rg 0 0 30 20 re f 1 0 0 rg 0 10 15 10 re f";
    for rotation in [0u16, 90, 180, 270] {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 140] /Rotate {rotation} /Annots [4 0 R 5 0 R] >>"),
            // NoRotate (and Print), as Skaf and Acrobat save notes.
            "<< /Type /Annot /Subtype /Text /F 20 /Rect [40 50 70 70] /AP << /N 6 0 R >> >>".to_string(),
            // The same appearance without the flag.
            "<< /Type /Annot /Subtype /Text /F 4 /Rect [120 50 150 70] /AP << /N 6 0 R >> >>".to_string(),
            format!("<< /Type /XObject /Subtype /Form /BBox [0 0 30 20] /Length {} >>\nstream\n{content}\nendstream", content.len()),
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
        let pdf = Arc::new(pdf);
        let info = crate::inspect(pdf.clone(), None).expect("opens");
        let page = &info.pages[0];
        assert_eq!(page.rotation, rotation);
        let mut r = PageRenderer::new(pdf, RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, scale: 1.0, ..Default::default() });
        assert!(p.error.is_none(), "{:?}", p.error);
        // Displayed-page points are device pixels at scale 1.
        let px = |x: f32, y: f32| -> [u8; 4] {
            let (x, y) = (x.clamp(0.0, p.width as f32 - 1.0) as u32, y.clamp(0.0, p.height as f32 - 1.0) as u32);
            p.rgba[((y * p.width + x) * 4) as usize..][..4].try_into().unwrap()
        };
        let red: fn([u8; 4]) -> bool = |c| c[0] > 200 && c[1] < 60 && c[2] < 60;
        let blue: fn([u8; 4]) -> bool = |c| c[2] > 200 && c[0] < 60 && c[1] < 60;
        let paper: fn([u8; 4]) -> bool = |c| c.iter().all(|v| *v > 240);

        // The NoRotate note: its upper-left corner (40, 70) is the top-left of an upright
        // 30 × 20 icon as displayed, red quarter top-left.
        let [cx, cy] = page.user_to_view(40.0, 70.0);
        for ((dx, dy), want, what) in [
            ((7.5, 5.0), red, "red top-left quarter"),
            ((22.5, 5.0), blue, "blue top-right"),
            ((7.5, 15.0), blue, "blue bottom-left"),
            ((22.5, 15.0), blue, "blue bottom-right"),
            ((-3.0, 10.0), paper, "paper left of the icon"),
            ((10.0, -3.0), paper, "paper above the icon"),
            ((33.0, 10.0), paper, "paper right of its 30 pt width"),
            ((10.0, 23.0), paper, "paper below its 20 pt height"),
        ] {
            let c = px(cx + dx, cy + dy);
            assert!(want(c), "rotation {rotation}: NoRotate note at corner + ({dx}, {dy}) is {c:?}, want {what}");
        }
        let note = info.annotations.iter().find(|a| a.no_rotate).expect("the NoRotate note is listed");
        let shown = note.shown_rect(rotation);
        let (a, b) = (page.user_to_view(shown[0], shown[1]), page.user_to_view(shown[2], shown[3]));
        let box_ = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
        let want = [cx, cy, cx + 30.0, cy + 20.0];
        assert!(box_.iter().zip(want).all(|(v, w)| (v - w).abs() < 0.01), "rotation {rotation}: shown {box_:?}, drawn {want:?}");

        // The note without the flag turns with the page: its red quarter stays at the
        // user-space top-left of /Rect, at the displayed top-left only when unturned.
        let plain = info.annotations.iter().find(|a| !a.no_rotate).expect("the plain note is listed");
        assert_eq!(plain.shown_rect(rotation), plain.rect);
        let [rx, ry] = page.user_to_view(127.5, 65.0);
        let [bx, by] = page.user_to_view(142.5, 55.0);
        assert!(red(px(rx, ry)) && blue(px(bx, by)), "rotation {rotation}: the plain note's appearance turns with the page");
        let (a, b) = (page.user_to_view(120.0, 50.0), page.user_to_view(150.0, 70.0));
        let corner = px(a[0].min(b[0]) + 4.0, a[1].min(b[1]) + 4.0);
        assert_eq!(red(corner), rotation == 0, "rotation {rotation}: displayed top-left of the plain note is {corner:?}");
    }
}

/// A Highlight annotation without an appearance stream (common in older and generated files)
/// was not drawn at all. Vendored hayro-interpret patch: its /QuadPoints are filled with /C at
/// /CA, blended with Multiply, as Skaf draws its own highlights (annot); MuPDF,
/// Poppler and PDFium draw these fixtures the same way. An /AP still wins, malformed
/// /QuadPoints or no /C draw nothing, and Hidden, NoView and "Hide all comments" still apply.
#[test]
fn highlights_without_an_appearance_are_drawn() {
    let render = |annot: &str, config: RenderConfig| {
        let content = "0 g 100 40 10 20 re f";
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Annots [5 0 R] >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Annot /Subtype /Highlight /Rect [15 35 120 65] {annot} >> endobj
6 0 obj << /Type /XObject /Subtype /Form /BBox [15 35 120 65] /Length 24 >> stream
0 0 1 rg 15 35 50 30 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), config);
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{annot}: {:?}", p.error);
        p
    };
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    let (white, black, yellow) = (vec![255, 255, 255, 255], vec![0, 0, 0, 255], vec![255, 255, 0, 255]);
    let quad = "/QuadPoints [15 65 120 65 15 35 120 35]";

    let p = render(&format!("{quad} /C [1 1 0]"), RenderConfig::default());
    assert_eq!(px(&p, 30, 50), yellow, "the quad is filled with /C");
    assert_eq!(px(&p, 105, 50), black, "Multiply keeps what is underneath");
    assert_eq!(px(&p, 150, 50), white, "outside the quad");
    assert_eq!(px(&p, 30, 30), white, "above the quad");

    // Two quads (one per line of text); the gap between them stays white.
    let p = render("/QuadPoints [15 65 60 65 15 50 60 50 70 50 120 50 70 35 120 35] /C [0 1 1]", RenderConfig::default());
    assert_eq!(px(&p, 30, 40), vec![0, 255, 255, 255]);
    assert_eq!(px(&p, 90, 60), vec![0, 255, 255, 255]);
    assert_eq!((px(&p, 90, 40), px(&p, 30, 60)), (white.clone(), white.clone()));

    // /CA and gray /C.
    let p = render(&format!("{quad} /C [1 0 0] /CA 0.5"), RenderConfig::default());
    let half = px(&p, 30, 50);
    assert!(half[0] == 255 && (126..=129).contains(&half[1]) && half[1] == half[2], "{half:?}");
    let p = render(&format!("{quad} /C [0.5]"), RenderConfig::default());
    let gray = px(&p, 30, 50);
    assert!((126..=129).contains(&gray[0]) && gray[0] == gray[1] && gray[1] == gray[2], "{gray:?}");

    // An appearance stream wins: the blue form, not a yellow highlight.
    let p = render(&format!("{quad} /C [1 1 0] /AP << /N 6 0 R >>"), RenderConfig::default());
    assert_eq!(px(&p, 30, 50), vec![0, 0, 255, 255]);
    assert_eq!(px(&p, 90, 50), white, "no highlight outside the appearance's own drawing");

    // Nothing is drawn for malformed geometry, no colour, or a hidden annotation.
    let hide = RenderConfig { hide_comments: true, ..RenderConfig::default() };
    for (annot, config) in [
        ("/QuadPoints [10 10 20] /C [1 1 0]", RenderConfig::default()),
        ("/QuadPoints [15 65 120 65 15 35 /x 35] /C [1 1 0]", RenderConfig::default()),
        ("/QuadPoints [] /C [1 1 0]", RenderConfig::default()),
        ("/QuadPoints 7 /C [1 1 0]", RenderConfig::default()),
        (quad, RenderConfig::default()),
        (&format!("{quad} /C []"), RenderConfig::default()),
        (&format!("{quad} /C [1 1]"), RenderConfig::default()),
        (&format!("{quad} /C [1 1 0] /F 2"), RenderConfig::default()),
        (&format!("{quad} /C [1 1 0] /F 32"), RenderConfig::default()),
        (&format!("{quad} /C [1 1 0]"), hide),
    ] {
        let p = render(annot, config);
        assert_eq!(px(&p, 30, 50), white, "{annot}");
        assert_eq!(px(&p, 105, 50), black, "{annot}");
    }
}

#[test]
fn hiding_comments_keeps_fields() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R 6 0 R] >> endobj
4 0 obj << /Type /Annot /Subtype /Widget /FT /Tx /T (t) /Rect [10 10 30 30] /AP << /N 5 0 R >> >> endobj
5 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Length 24 >> stream
1 0 0 rg 0 0 20 20 re f
endstream endobj
6 0 obj << /Type /Annot /Subtype /Square /F 4 /Rect [60 60 90 90] /AP << /N 7 0 R >> >> endobj
7 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 30 30] /Length 24 >> stream
0 1 0 rg 0 0 30 30 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";
    let render = |hide: bool| {
        let mut r = PageRenderer::new(Arc::new(pdf.to_vec()), RenderConfig { hide_comments: hide, ..RenderConfig::default() });
        r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() })
    };
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    let shown = render(false);
    assert_eq!(px(&shown, 75, 25), vec![0, 255, 0, 255], "the comment is drawn");
    let hidden = render(true);
    assert_eq!(px(&hidden, 75, 25), vec![255, 255, 255, 255], "Hide all comments");
    assert_eq!(px(&hidden, 20, 80), vec![255, 0, 0, 255], "fields stay");
}

/// The viewer's overrides (patches 105 and 106) show a hidden widget, hide a shown one and draw
/// one with another form, by object; an entry of `/Annots` that isn't a dictionary is skipped.
#[test]
fn annotation_and_appearance_overrides_change_only_the_view() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Annots [42 5 0 R 6 0 R] >> endobj
5 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (a) /F 2 /Rect [0 0 50 50] /AP << /N 7 0 R >> >> endobj
6 0 obj << /Type /Annot /Subtype /Widget /FT /Btn /Ff 65536 /T (b) /Rect [50 0 100 50] /AP << /N 8 0 R >> >> endobj
7 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 50 50] /Length 24 >> stream
1 0 0 rg 0 0 50 50 re f
endstream endobj
8 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 50 50] /Length 24 >> stream
0 0 1 rg 0 0 50 50 re f
endstream endobj
9 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Length 24 >> stream
0 1 0 rg 0 0 10 10 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";
    let render = |config: RenderConfig| {
        let mut r = PageRenderer::new(Arc::new(pdf.to_vec()), config);
        r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() })
    };
    let px = |p: &RenderedPage, x: u32, y: u32| p.rgba[((y * p.width + x) * 4) as usize..][..4].to_vec();
    let (white, red, blue, green) = (vec![255, 255, 255, 255], vec![255, 0, 0, 255], vec![0, 0, 255, 255], vec![0, 255, 0, 255]);
    let plain = render(RenderConfig::default());
    assert_eq!((px(&plain, 25, 25), px(&plain, 75, 25)), (white.clone(), blue), "the hidden widget isn't drawn");
    let flipped = render(RenderConfig { annotations: Arc::new(vec![(5, 0, true), (6, 0, false)]), ..RenderConfig::default() });
    assert_eq!((px(&flipped, 25, 25), px(&flipped, 75, 25)), (red, white.clone()), "shown and hidden by object");
    let face = render(RenderConfig { appearances: Arc::new(vec![(6, 0, 9, 0), (5, 0, 99, 0)]), ..RenderConfig::default() });
    assert_eq!((px(&face, 25, 25), px(&face, 75, 25)), (white.clone(), green), "drawn with the other form, scaled to its own rectangle");
    let cleared = render(RenderConfig { appearances: Arc::new(vec![(6, 0, 0, 0)]), ..RenderConfig::default() });
    assert_eq!(px(&cleared, 75, 25), white, "an override naming no form draws nothing (a cleared icon), not the button's own face");
    // A print preview draws the page as it prints, without what the scripts show.
    let config = RenderConfig {
        annotations: Arc::new(vec![(5, 0, true), (6, 0, false)]),
        appearances: Arc::new(vec![(6, 0, 9, 0)]),
        ..RenderConfig::default()
    };
    let preview = PageRenderer::new(Arc::new(pdf.to_vec()), config).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        tile: None,
        scale: 1.0,
        tag: PRINT_TAG,
        ..Default::default()
    });
    assert_eq!((px(&preview, 25, 25), px(&preview, 75, 25)), (vec![255, 255, 255, 255], vec![0, 0, 255, 255]), "the print preview");
}

#[test]
fn the_watchdog_stops_the_render_it_gives_up_on() {
    let mut pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    // Private parsers: a shared render's first timeout is retried privately, which would
    // give up on (and stop) a second worker too.
    *lock(&pool.shared.parser.state) = ParserState::Private;
    pool.shared.parser.valid.store(false, Ordering::Release);
    pool.set_stuck_after(std::time::Duration::ZERO);
    let gate = render_gate(0, false);
    *lock(&pool.shared.render_gates) = vec![gate.clone()];
    pool.set_queue(vec![RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag: 0, ..Default::default() }]);
    gate.entered.wait();
    let first = pool.try_recv().expect("the watchdog answers for the held render");
    assert!(first.error.as_deref().is_some_and(|e| e.contains("took longer")), "{:?}", first.error);
    // The abandoned worker is told to stop at its next operator; its replacement isn't.
    let stop: Vec<bool> = lock(&pool.shared.workers).iter().map(|slot| slot.stop.load(std::sync::atomic::Ordering::Relaxed)).collect();
    assert_eq!(stop, vec![true, false]);
    gate.release.wait();
    gate.finished.wait();
    assert!(pool.try_recv().is_none(), "the abandoned render must not publish a late result");
}

#[test]
fn layer_override_hides_content() {
    let pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D << /Order [5 0 R] >> >> >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Properties << /L1 5 0 R >> >> >> endobj
4 0 obj << /Length 44 >> stream
/OC /L1 BDC 1 0 0 rg 0 0 100 100 re f EMC
endstream endobj
5 0 obj << /Type /OCG /Name (Red) >> endobj
trailer << /Root 1 0 R >>
%%EOF";
    let px = |cfg: RenderConfig| {
        let mut r = PageRenderer::new(Arc::new(pdf.to_vec()), cfg);
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag: 0, ..Default::default() });
        p.rgba[..4].to_vec()
    };
    assert_eq!(px(RenderConfig::default()), vec![255, 0, 0, 255], "layer is on by default");
    let off = RenderConfig { layers: Arc::new(vec![(5, 0, false)]), ..Default::default() };
    assert_eq!(px(off), vec![255, 255, 255, 255], "toggled-off layer must not draw");
}

/// ISO 32000-2 §8.11.4.4: the configuration's auto state (`/AS`) sets a group's state for
/// the View event from its usage, over `/BaseState`, `/ON` and `/OFF`. It was ignored, so a
/// group whose `/ViewState` is OFF still drew on screen.
#[test]
fn the_view_auto_state_sets_a_groups_state_on_screen() {
    let shown = |ocg: &str, config: &str| auto_state_red(auto_state_pdf(ocg, config, ""), RenderConfig::default());
    assert!(!shown(VIEW_OFF, &format!("<< {AS_VIEW} >>")), "ViewState OFF, managed: hidden");
    assert!(shown(VIEW_OFF, "<< >>"), "no /AS: the usage alone changes nothing");
    assert!(shown(VIEW_OFF, "<< /AS [<< /Event /View /Category [/View] /OCGs [] >>] >>"), "not listed in /OCGs");
    assert!(shown(VIEW_ON, &format!("<< /OFF [5 0 R] {AS_VIEW} >>")), "ViewState ON wins over /OFF");
    assert!(shown(VIEW_ON, &format!("<< /BaseState /OFF {AS_VIEW} >>")), "and over /BaseState /OFF");
    assert!(!shown(VIEW_ON, "<< /OFF [5 0 R] >>"), "without /AS, /OFF decides");
    // The View event only, and the View category only.
    assert!(shown(VIEW_OFF, "<< /AS [<< /Event /Print /Category [/View] /OCGs [5 0 R] >>] >>"), "Print event: not on screen");
    assert!(shown(VIEW_OFF, "<< /AS [<< /Event /Export /Category [/View] /OCGs [5 0 R] >>] >>"), "Export event: not on screen");
    assert!(shown(VIEW_OFF, "<< /AS [<< /Event /View /Category [/Print] /OCGs [5 0 R] >>] >>"), "a category without a View entry");
    // A category it cannot evaluate gives no recommendation; the View one still applies.
    assert!(!shown(VIEW_OFF, "<< /AS [<< /Event /View /Category [/Zoom /View] /OCGs [5 0 R] >>] >>"), "Zoom alongside View");
    let zoomed = "<< /Type /OCG /Name (A) /Usage << /Zoom << /min 4 >> >> >>";
    assert!(shown(zoomed, "<< /AS [<< /Event /View /Category [/Zoom] /OCGs [5 0 R] >>] >>"), "Zoom alone: unchanged");
    // Indirect applications, arrays and usage dictionaries are followed.
    let indirect = "<< /Type /OCG /Name (A) /Usage 10 0 R >>";
    let extra = "8 0 obj [9 0 R] endobj\n9 0 obj << /Event /View /Category [/View] /OCGs 11 0 R >> endobj\n10 0 obj << /View << /ViewState /OFF >> >> endobj\n11 0 obj [5 0 R] endobj";
    assert!(!auto_state_red(auto_state_pdf(indirect, "<< /AS 8 0 R >>", extra), RenderConfig::default()), "indirect");
}

/// The Layers panel's toggles still decide over the auto state, and a render for printing
/// does not apply it (printing is not the View event).
#[test]
fn layer_toggles_and_print_renders_are_not_the_view_auto_state() {
    let pdf = auto_state_pdf(VIEW_OFF, &format!("<< {AS_VIEW} >>"), "");
    let on = RenderConfig { layers: Arc::new(vec![(5, 0, true)]), ..Default::default() };
    assert!(auto_state_red(pdf.clone(), on), "toggled on in the Layers panel");
    assert!(auto_state_red(pdf.clone(), RenderConfig { for_print: true, ..Default::default() }), "printed: its configured state");
    assert!(!auto_state_red(pdf, RenderConfig::default()), "on screen: hidden");
}

/// A print preview ([`PRINT_TAG`], with or without the canvas's scale and grayscale bits)
/// shows what prints, so the View auto state is not applied to it either.
#[test]
fn print_previews_are_not_the_view_auto_state() {
    let pdf = Arc::new(auto_state_pdf(VIEW_OFF, &format!("<< {AS_VIEW} >>"), ""));
    let mut r = PageRenderer::new(pdf, RenderConfig::default());
    for tag in [PRINT_TAG, PRINT_TAG | 1 << 59 | 7] {
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag, ..Default::default() });
        assert_eq!(p.rgba.get(..4), Some(&[255, 0, 0, 255][..]), "tag {tag:#x}: printed state");
    }
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag: 7, ..Default::default() });
    assert_ne!(p.rgba.get(..4), Some(&[255, 0, 0, 255][..]), "on screen: hidden");
}

/// From `cargo xtask fuzz`: a tiling pattern whose /XStep and /YStep dwarf its /BBox got a
/// cell pixmap of `step × scale` pixels, bounded only by u16 (2 GB and more). The vendored
/// hayro patch `tiling_cell_scale` keeps the cell within 3000 pixels a side.
#[test]
fn tiling_cells_stay_small_whatever_the_step() {
    assert_eq!(hayro::tiling_cell_scale(2.0, 10.0, 3000.0), 2.0, "ordinary cells keep their scale");
    for step in [1.0e5f32, -1.0e5, 4.0e9] {
        let s = hayro::tiling_cell_scale(2.0, step, 3000.0);
        assert!(s * step.abs() <= 3000.5, "{step}: {s}");
    }
    assert_eq!(hayro::tiling_cell_scale(2.0, f32::INFINITY, 3000.0), 2.0);
    assert_eq!(hayro::tiling_cell_scale(2.0, 0.0, 3000.0), 2.0);
    // End to end: such a pattern renders, and the page's other content still draws.
    let content = "/Pattern cs /P1 scn 0 0 40 40 re f 1 0 0 rg 0 0 4 4 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Pattern << /P1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 100000 /YStep 100000 /Length 20 >> stream
0 0 1 rg 0 0 10 10 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    );
    let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255]);
}

/// #3356 review: a `/BBox` too thin to divide by (not zero, which is refused, but 1e-40
/// wide) makes the cell scale infinite; it keeps the old path, so no infinite or NaN
/// geometry reaches the cell renderer, the page renders and what follows still draws.
#[test]
fn a_tiling_cell_too_thin_to_scale_keeps_the_old_path() {
    assert!(hayro::usable_cell_scale(2.0, 1.0));
    for (xs, ys) in [(f32::INFINITY, 1.0), (1.0, f32::NAN), (0.0, 1.0), (1.0, -2.0)] {
        assert!(!hayro::usable_cell_scale(xs, ys), "{xs} {ys}");
    }
    let thin = "0.0000000000000000000000000000000000000001";
    let content = "/Pattern cs /P1 scn 0 0 40 40 re f 1 0 0 rg 0 0 4 4 re f";
    let cell = "0 0 1 rg 0 0 10 10 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Pattern << /P1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 3 /BBox [0 0 {thin} 10] /XStep 2147480100 /YStep 2147480100 /Length {} >> stream
{cell}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len(),
        cell.len()
    );
    let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "what follows still draws");
    assert_eq!(&page.rgba[((20 * 40 + 20) * 4)..][..3], &[255, 255, 255], "the degenerate cell draws nothing");
}

/// #3349: a step too large for a cell pixmap is drawn as one cell only when the painted area
/// can't reach another: a page wide (or tall) enough to show the next cell, or the one before,
/// still tiles them.
#[test]
fn a_large_step_still_tiles_where_the_next_cell_shows() {
    let at = |px: &[u8], w: usize, x: usize, y: usize| px[(y * w + x) * 4..][..3].to_vec();
    let blue = vec![0, 0, 255];
    // Steps of 3100 points: over 3000 pixels at this scale, so the cell is shrunk to fit,
    // by 3000/3100; a pixel 4 points into a cell is blue either way.
    let wide = "/Pattern cs /P1 scn 0 0 3200 20 re f";
    let next = tiling_page(3200, 20, wide, "3100", "1 0 0 1 0 0");
    assert_eq!(at(&next, 3200, 3104, 15), blue, "the cell to the right");
    let before = tiling_page(3200, 20, wide, "3100", "1 0 0 1 3100 0");
    assert_eq!(at(&before, 3200, 4, 15), blue, "the cell to the left");
    let tall = "/Pattern cs /P1 scn 0 0 20 3200 re f";
    let above = tiling_page(20, 3200, tall, "3100", "1 0 0 1 0 0");
    assert_eq!(at(&above, 20, 4, 3200 - 3104), blue, "the cell above");
    let below = tiling_page(20, 3200, tall, "3100", "1 0 0 1 0 3100");
    assert_eq!(at(&below, 20, 4, 3200 - 4), blue, "the cell below");
    // A stroke counts with its width: this line ends at x 3080, short of the next cell at
    // 3100, but its square cap reaches 3110.
    let stroked = tiling_page(3200, 20, "/Pattern CS /P1 SCN 60 w 2 J 0 10 m 3080 10 l S", "3100", "1 0 0 1 0 0");
    assert_eq!(at(&stroked, 3200, 3104, 15), blue, "the next cell, under the stroke's cap");
    // A miter reaches further than the line width (review on #3356): this join's vertex is
    // at x 3085, 15 short of the next cell with a 10-wide line, but its miter tip, 45 long
    // under the default limit of 10, reaches 3130.
    let mitered = tiling_page(3200, 20, "/Pattern CS /P1 SCN 10 w 0 j 3000 0 m 3085 10 l 3000 20 l S", "3100", "1 0 0 1 0 0");
    // The tip narrows to a point, so this pixel is partly covered: blue, not white.
    let tip = at(&mitered, 3200, 3104, 10);
    assert!(tip[0] < 160 && tip[1] < 160 && tip[2] > 200, "the next cell, under the miter's tip: {tip:?}");
    // Under a skew, a direction between the axes stretches more than either axis (review on
    // #3356). This join's vertex is at device x 2980 and its miter tip, along that direction,
    // at 3107: the larger axis stretch (1.118) put the reach at 3092, short of the next cell;
    // the most any direction stretches (1.461) puts it at 3126.
    let skewed = tiling_page(
        3200,
        20,
        "/Pattern CS /P1 SCN 1 0 1 0.5 0 0 cm 20 w 0 j 2783.936 -366.118 m 3033.6 -53.6 l 2721.082 -303.264 l S",
        "3100",
        "1 0 0 1 0 0",
    );
    // The tip narrows to a point, so its pixels are partly covered.
    let under_tip = (3100..3108).flat_map(|x| (10..20).map(move |y| (x, y))).map(|(x, y)| at(&skewed, 3200, x, y));
    assert!(
        under_tip.clone().any(|px| px[0] < 200 && px[1] < 200 && px[2] > 240),
        "the next cell, under the skewed miter's tip: {:?}",
        under_tip.collect::<Vec<_>>()
    );
}

/// Through the same three paths, dictionaries without keys are read up to the nesting cap
/// (128 dictionaries in all) and refused one past it.
#[test]
fn dictionaries_nested_without_keys_are_read_up_to_the_nesting_cap() {
    use hayro_syntax::object::{FromBytes, Object};
    use hayro_syntax::reader::{Reader, ReaderExt};
    let (red, blue, white) = ([255, 0, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]);
    for depth in [64, 65] {
        let within = depth <= 64;
        let value = keyless(depth, true);
        assert_eq!(Object::from_bytes(value.as_bytes()).is_some(), within, "object: {depth}");
        assert_eq!(Reader::new(value.as_bytes()).read_without_context::<Object<'_>>().is_some(), within, "operand: {depth}");
        // Content reading stops at an operand it can't read, so the blue square is drawn
        // only when the dictionaries were read.
        let properties = "<<".repeat(depth) + &">>".repeat(depth);
        for (path, operand) in [("operand", format!("{value} discard")), ("BDC", format!("/Tag {properties} BDC"))] {
            let content = format!("1 0 0 rg 0 0 4 4 re f {operand} 0 0 1 rg 36 36 4 4 re f");
            let page = nesting_render(nesting_pdf("", &content));
            assert_eq!(px40(&page, 1, 38), &red, "{path}: {depth}");
            assert_eq!(px40(&page, 38, 1), if within { &blue } else { &white }, "{path}: {depth}");
        }
        // The trailer is the outermost dictionary. Within the cap it is read (with its
        // /Info); past it, repair recovers the catalog but not the trailer.
        let bytes = nesting_pdf(&keyless(depth - 1, true), "1 0 0 rg 0 0 4 4 re f");
        let parsed = Pdf::new(bytes.clone()).expect("the trailer or repair finds the catalog");
        assert_eq!(parsed.metadata().title, within.then(|| b"Nested".to_vec()), "trailer: {depth}");
        assert_eq!(px40(&nesting_render(bytes), 1, 38), &red, "trailer: {depth}");
    }
}

/// Item 1 of #623: a page's content used to be cut at `MAX_DECODED_STREAM`,
/// so everything after the cut was lost (the text and the title block of the A1 sample). Content
/// that expands by a few times over is read to its end, however large it is.
#[test]
fn page_content_past_the_old_cap_renders() {
    let limit = hayro::hayro_syntax::MAX_DECODED_STREAM;
    // Blocks of a comment and a run of blanks. Each compresses about thirty times over, well
    // within the budget that `ContentReader` allows.
    let mut content = Vec::with_capacity(limit + (8 << 20));
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    while content.len() < limit + (8 << 20) {
        content.push(b'%');
        for _ in 0..3 {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            content.push(b'a' + ((state >> 33) % 26) as u8);
        }
        content.push(b'\n');
        content.resize(content.len() + 128, b' ');
    }
    content.extend_from_slice(b"1 0 0 rg 0 0 4 4 re f");
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut z, &content).unwrap();
    let stream = z.finish().unwrap();
    assert!(content.len() < 64 * stream.len(), "the content expands by less than the budget allows");

    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Filter /FlateDecode /Length {} >> stream\n", stream.len()).as_bytes());
    pdf.extend_from_slice(&stream);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(120)).expect("a large page must render");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert!(!page.warnings.contains(&RenderWarning::ContentTruncated), "nothing was cut");
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the square after the old cap draws");
}

/// Five points all on the corners still need not trace the rectangle: three sides and a step
/// back along the third is such a path, and it was painted as the box -- drawing a fourth
/// side the path does not have (FredApps on #3327).
#[test]
fn a_path_that_visits_every_corner_out_of_order_is_not_a_rectangle() {
    // Bottom, right, top, then back along the top. The left side is never drawn.
    let content = b"0 0 0 RG 2 w 10 10 m 30 10 l 30 30 l 10 30 l 30 30 l S".to_vec();
    let pdf = one_page_pdf(&content, "");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("the path must render");
    assert!(page.error.is_none(), "{:?}", page.error);
    let dark = |x: u32, y: u32| {
        let offset = ((y * page.width + x) * 4) as usize;
        page.rgba[offset] < 128
    };
    // Device y counts down the 40 pt page: the bottom side at y = 10 is row 30.
    assert!((14..=26).any(|x| dark(x, 30)), "the sides the path does draw are drawn");
    assert!(!(14..=26).any(|y| dark(10, y)), "the left side it never draws is not drawn");
}

#[test]
fn display_bgra_matches_export_without_a_second_buffer() {
    let bytes = Arc::new(one_page_pdf(b"1 0 0 rg 0 0 25 40 re f", ""));
    let mut renderer = PageRenderer::new(bytes, RenderConfig { transparent: true, ..Default::default() });
    for tile in [None, Some(Tile { x: 3, y: 1, w: 32, h: 8 })] {
        let req = RenderRequest { scale: 1., tile, ..Default::default() };
        let normal = renderer.render(req);
        let display = renderer.render(RenderRequest { kind: RequestKind::Bgra, ..req });
        assert!(normal.error.is_none() && display.error.is_none());
        assert!(normal.bgra.is_empty() && display.rgba.is_empty());
        let mut expected = normal.rgba.to_vec();
        for pixel in expected.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        assert_eq!(&expected[..4], &[0, 0, 255, 255]);
        assert_eq!(display.bgra, expected);
    }
}

/// A page with no `/MediaBox`, its own or inherited, is US Letter (612 × 792 pt), as other
/// readers draw it and as the page model and inspector already sized it; it was A4 (vendored
/// hayro-syntax patch 44; ISO 32000-2 Table 31 makes the box required and gives no default;
/// PDFBOX-4001). A `/MediaBox` without area falls back to the same size.
#[test]
fn a_page_without_a_media_box_is_letter() {
    let page_pdf = |media: &str| {
        format!(
            "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R {media} /Contents 4 0 R >> endobj
4 0 obj << /Length 25 >> stream
0 0 1 rg 10 10 50 50 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF"
        )
        .into_bytes()
    };
    for media in ["", "/MediaBox [0 0 0 0]"] {
        let pdf = page_pdf(media);
        let page = render_first_page(pdf.clone());
        assert_eq!((page.width, page.height), (612, 792), "rendered size, {media:?}");
        let info = crate::inspect(Arc::new(pdf), None).expect("inspect");
        assert_eq!((info.pages[0].width, info.pages[0].height), (612.0, 792.0), "inspected size, {media:?}");
    }
    // The blue square sits at the bottom left of the Letter page, also when the box has no
    // area: the page is placed and clipped by the same Letter region it is sized by.
    for media in ["", "/MediaBox [0 0 0 0]"] {
        let page = render_first_page(page_pdf(media));
        assert_eq!(rgb_at(&page.rgba, page.width as usize, 30, 792 - 30), [0, 0, 255], "{media:?}");
    }
}

/// A page without a `/MediaBox` of its own inherits its `/Pages` parent's (ISO 32000-2 §7.7.3.4)
/// before any fallback: rendered and inspected at 300 × 400, not US Letter.
#[test]
fn a_page_inherits_its_parents_media_box_before_falling_back_to_letter() {
    let pdf = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj
4 0 obj << /Length 25 >> stream
0 0 1 rg 10 10 50 50 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF"
        .to_vec();
    let page = render_first_page(pdf.clone());
    assert_eq!((page.width, page.height), (300, 400), "rendered size");
    assert_eq!(rgb_at(&page.rgba, page.width as usize, 30, 400 - 30), [0, 0, 255]);
    let info = crate::inspect(Arc::new(pdf), None).expect("inspect");
    assert_eq!((info.pages[0].width, info.pages[0].height), (300.0, 400.0), "inspected size");
}

/// The same through a `/Pages` node without a box: the page takes its grandparent's `/MediaBox`.
#[test]
fn a_page_inherits_its_grandparents_media_box() {
    let pdf = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [5 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
5 0 obj << /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 5 0 R /Contents 4 0 R >> endobj
4 0 obj << /Length 25 >> stream
0 0 1 rg 10 10 50 50 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF"
        .to_vec();
    let page = render_first_page(pdf.clone());
    assert_eq!((page.width, page.height), (300, 400), "rendered size");
    let info = crate::inspect(Arc::new(pdf), None).expect("inspect");
    assert_eq!((info.pages[0].width, info.pages[0].height), (300.0, 400.0), "inspected size");
}

/// The nearest ancestor's `/MediaBox` wins: an intermediate `/Pages` node's box over the root's,
/// and a box whose origin isn't 0 0 keeps the content where the box puts it.
#[test]
fn a_page_inherits_its_nearest_ancestors_media_box_with_its_origin() {
    let pdf = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [5 0 R] /Count 1 /MediaBox [0 0 612 792] >> endobj
5 0 obj << /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /MediaBox [100 100 400 500] >> endobj
3 0 obj << /Type /Page /Parent 5 0 R /Contents 4 0 R >> endobj
4 0 obj << /Length 27 >> stream
0 0 1 rg 110 110 50 50 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF"
        .to_vec();
    let page = render_first_page(pdf.clone());
    assert_eq!((page.width, page.height), (300, 400), "the intermediate box, not the root's");
    // The square sits 10 pt in from the box's lower-left corner, at (100, 100).
    assert_eq!(rgb_at(&page.rgba, page.width as usize, 30, 400 - 30), [0, 0, 255], "placed by the box's origin");
    let info = crate::inspect(Arc::new(pdf), None).expect("inspect");
    assert_eq!((info.pages[0].width, info.pages[0].height), (300.0, 400.0), "inspected size");
}

/// A page's own `/MediaBox` wins over its parent's: rendered and inspected at the page's 200 × 100, the content placed by
/// the page box's origin.
#[test]
fn a_pages_own_media_box_wins_over_its_parents() {
    let pdf = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [50 50 250 150] /Contents 4 0 R >> endobj
4 0 obj << /Length 25 >> stream
0 0 1 rg 60 60 50 50 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF"
        .to_vec();
    let page = render_first_page(pdf.clone());
    assert_eq!((page.width, page.height), (200, 100), "the page's box, not its parent's");
    // The square sits 10 pt in from the page box's lower-left corner, at (50, 50).
    assert_eq!(rgb_at(&page.rgba, page.width as usize, 30, 100 - 30), [0, 0, 255], "placed by the page box's origin");
    let info = crate::inspect(Arc::new(pdf), None).expect("inspect");
    assert_eq!((info.pages[0].width, info.pages[0].height), (200.0, 100.0), "inspected size");
}

/// The nearest ancestor's `/MediaBox` is the inherited one even when it has no area: an intermediate `/Pages` node's
/// `[0 0 0 0]` gives US Letter, not the grandparent's 300 × 400 (ISO 32000-2 §7.7.3.4).
#[test]
fn a_nearest_media_box_without_area_gives_letter_not_a_further_ancestors() {
    let pdf = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [5 0 R] /Count 1 /MediaBox [0 0 300 400] >> endobj
5 0 obj << /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /MediaBox [0 0 0 0] >> endobj
3 0 obj << /Type /Page /Parent 5 0 R /Contents 4 0 R >> endobj
4 0 obj << /Length 25 >> stream
0 0 1 rg 10 10 50 50 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF"
        .to_vec();
    let page = render_first_page(pdf.clone());
    assert_eq!((page.width, page.height), (612, 792), "rendered size");
    let info = crate::inspect(Arc::new(pdf), None).expect("inspect");
    assert_eq!((info.pages[0].width, info.pages[0].height), (612.0, 792.0), "inspected size");
}

/// A stream read in pieces of any size gives the same bytes: stored and dynamic blocks, and in
/// a `/Contents` array a stream that is not Flate-coded, between two that are.
#[test]
fn content_reader_returns_the_same_bytes_in_any_pieces() {
    use hayro::hayro_syntax::Pdf;
    use std::io::Write;
    let mut plain = Vec::new();
    for i in 0..40_000_u32 {
        plain.extend_from_slice(format!("{} {} l\n", i % 977, i % 613).as_bytes());
    }
    let zlib = |data: &[u8], level| {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), level);
        z.write_all(data).unwrap();
        z.finish().unwrap()
    };
    let read = |pdf: Vec<u8>, piece: usize| {
        let doc = Pdf::new(pdf).expect("parses");
        let page = doc.pages().first().expect("one page");
        let mut content = page.content_reader();
        let mut out = Vec::new();
        while content.read_into(&mut out, piece) > 0 {}
        out
    };
    let pieces = [1, 3, 64, 4096, 65_536, 1_000_000];

    for level in [flate2::Compression::none(), flate2::Compression::best()] {
        let pdf = one_page_pdf(&zlib(&plain, level), "/Filter /FlateDecode");
        for piece in pieces {
            assert!(read(pdf.clone(), piece) == plain, "piece {piece}");
        }
    }

    // A `/Contents` array: Flate, then ASCIIHex (decoded whole), then Flate. As before, each
    // stream is followed by a space.
    let hex: String = plain[..100].iter().map(|b| format!("{b:02x}")).collect::<String>() + ">";
    let first = zlib(&plain, flate2::Compression::default());
    let last = zlib(&plain[..50], flate2::Compression::default());
    let mut expected = plain.clone();
    expected.push(b' ');
    expected.extend_from_slice(&plain[..100]);
    expected.push(b' ');
    expected.extend_from_slice(&plain[..50]);
    expected.push(b' ');
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents [4 0 R 5 0 R 6 0 R] >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Filter /FlateDecode /Length {} >> stream\n", first.len()).as_bytes());
    pdf.extend_from_slice(&first);
    pdf.extend_from_slice(format!("\nendstream endobj\n5 0 obj << /Filter /ASCIIHexDecode /Length {} >> stream\n", hex.len()).as_bytes());
    pdf.extend_from_slice(hex.as_bytes());
    pdf.extend_from_slice(format!("\nendstream endobj\n6 0 obj << /Filter /FlateDecode /Length {} >> stream\n", last.len()).as_bytes());
    pdf.extend_from_slice(&last);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    for piece in pieces {
        assert!(read(pdf.clone(), piece) == expected, "the array: piece {piece}");
    }
}

/// A form XObject that draws itself (PDFBOX-5782, a fuzzed file whose form names a `/Pages`
/// dictionary as `/X0`, found the form again in the page's resources and spent 38 s drawing
/// itself until the page's nested-paint budget ran out) is drawn once: the drawing inside
/// itself is skipped and reported, as other readers draw it. Vendored patch: hayro-interpret
/// `Context::enter_form` (89).
#[test]
fn a_form_that_draws_itself_is_drawn_once() {
    // Each form paints a 10 x 10 square and draws `/X0` 20 units to its right.
    let draw = "0 0 1 rg 0 0 10 10 re f q 1 0 0 1 20 0 cm /X0 Do Q";
    // Two forms that draw each other: blue, then red, then blue again would follow.
    let other = "1 0 0 rg 0 0 10 10 re f q 1 0 0 1 20 0 cm /X0 Do Q";
    let other = format!(
        "6 0 obj << /Type /XObject /Subtype /Form /BBox [0 0 200 40] /Resources << /XObject << /X0 5 0 R >> >> /Length {} >> stream\n{other}\nendstream endobj\n",
        other.len()
    );
    let cases = [
        ("its own resources name it", "/Resources << /XObject << /X0 5 0 R >> >>", ""),
        ("it names a /Pages dictionary and the page's resources name it", "/Resources << /XObject << /X0 2 0 R >> >>", ""),
        ("it has no resources and the page's name it", "", ""),
        ("two forms draw each other", "/Resources << /XObject << /X0 6 0 R >> >>", other.as_str()),
    ];
    for (what, resources, extra) in cases {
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
        assert_eq!(page.width, 200, "{what}");
        assert_eq!(rgb_at(&page.rgba, 200, 5, 35), [0, 0, 255], "{what}: the form draws");
        let second = if extra.is_empty() { [255, 255, 255] } else { [255, 0, 0] };
        assert_eq!(rgb_at(&page.rgba, 200, 25, 35), second, "{what}: the form one level in");
        assert_eq!(rgb_at(&page.rgba, 200, 45, 35), [255, 255, 255], "{what}: the form is not drawn inside itself");
    }
}

/// The other half of the mesh-shading patch: ten thousand triangles that each cover half
/// of this 1000 × 1000 canvas walked their bounding boxes ten thousand times over (ten
/// billion visits). The visit budget stops that work at eight per pixel plus four per
/// triangle.
#[test]
fn many_overlapping_mesh_triangles_finish() {
    // Each triangle: three vertices of flag, x, y, red, green, blue; half of the page.
    let one = [0u8, 0, 0, 255, 0, 0, 0, 255, 0, 0, 255, 0, 0, 0, 255, 0, 0, 255];
    let triangles = one.repeat(10_000);
    let content = b"/Sh0 sh";
    let mut pdf = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj
"
    .to_vec();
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
        format!("
endstream endobj
5 0 obj << /ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 40 0 40 0 1 0 1 0 1] /Length {} >> stream
", triangles.len())
            .as_bytes(),
    );
    pdf.extend_from_slice(&triangles);
    pdf.extend_from_slice(
        b"
endstream endobj
trailer << /Root 1 0 R >>
%%EOF
",
    );
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let _ = tx.send(r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 25.0, tag: 0, ..Default::default() }));
    });
    let page = rx.recv_timeout(std::time::Duration::from_secs(60)).expect("overlapping mesh triangles must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (1000, 1000));
    // The triangles cover the lower left half: a pixel there is shaded.
    let p = &page.rgba[((900 * 1000 + 100) * 4)..][..4];
    assert!(p != [255, 255, 255, 255] && p[3] == 255, "the triangles are drawn: {p:?}");
}

/// Two triangles of a mesh that share an edge cover it together. The sampler tested each
/// pixel's corner, and only strictly inside a triangle, so the diagonal two triangles share
/// was left white wherever it ran through the samples, and so was a pixel row or column
/// along the mesh's own sides. Vendored hayro-interpret patch 36.
#[test]
fn mesh_triangles_sharing_an_edge_leave_no_seam() {
    // A red square from 10 to 40 on a 50 × 50 page, cut along its diagonal; in device space
    // the diagonal runs through pixel centres and corners alike.
    let vertex = |flag: u8, x: u8, y: u8| [flag, x, y, 255, 0, 0];
    let (lo, hi) = (10, 40);
    let mut triangles = Vec::new();
    for [a, b, c] in [[(lo, lo), (hi, lo), (hi, hi)], [(lo, lo), (hi, hi), (lo, hi)]] {
        for (x, y) in [a, b, c] {
            triangles.extend(vertex(0, x, y));
        }
    }
    // Each triangle as its own three vertices, and the second one as a strip (flag 1).
    let mut strip = Vec::new();
    for (flag, (x, y)) in [(0, (lo, lo)), (0, (hi, lo)), (0, (hi, hi)), (2, (lo, hi))] {
        strip.extend(vertex(flag, x, y));
    }
    for (label, data) in [("separate triangles", triangles), ("a strip", strip)] {
        let content = b"/Sh0 sh";
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj\n".to_vec();
        pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
        pdf.extend_from_slice(content);
        pdf.extend_from_slice(format!("\nendstream endobj\n5 0 obj << /ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Length {} >> stream\n", data.len()).as_bytes());
        pdf.extend_from_slice(&data);
        pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
        let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(page.error.is_none(), "{label}: {:?}", page.error);
        assert_eq!((page.width, page.height), (50, 50));
        let (mut white_inside, mut red_outside) = (Vec::new(), Vec::new());
        for y in 0..50_usize {
            for x in 0..50_usize {
                let p = &page.rgba[(y * 50 + x) * 4..][..4];
                let inside = (10..40).contains(&x) && (10..40).contains(&y);
                if inside && p != [255, 0, 0, 255] {
                    white_inside.push((x, y));
                } else if !inside && p != [255, 255, 255, 255] {
                    red_outside.push((x, y));
                }
            }
        }
        assert!(white_inside.is_empty(), "{label}: unshaded pixels inside the square: {white_inside:?}");
        assert!(red_outside.is_empty(), "{label}: shaded pixels outside the square: {red_outside:?}");
    }

    // One triangle alone, the square's upper left half: a pixel whose corner lies on its
    // diagonal is taken by its centre, so one wholly across the diagonal (x + y ≥ 50 in
    // device space) is not shaded, and one wholly inside is.
    let mut data = Vec::new();
    for (x, y) in [(lo, lo), (hi, hi), (lo, hi)] {
        data.extend(vertex(0, x, y));
    }
    let content = b"/Sh0 sh";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 4 0 R /Resources << /Shading << /Sh0 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
    pdf.extend_from_slice(content);
    pdf.extend_from_slice(format!("\nendstream endobj\n5 0 obj << /ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Length {} >> stream\n", data.len()).as_bytes());
    pdf.extend_from_slice(&data);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    let (mut spilled, mut missing) = (Vec::new(), Vec::new());
    for y in 10..40_usize {
        for x in 10..40_usize {
            let p = &page.rgba[(y * 50 + x) * 4..][..4];
            if x + y >= 50 && p == [255, 0, 0, 255] {
                spilled.push((x, y));
            } else if x + y + 2 <= 50 && p != [255, 0, 0, 255] {
                missing.push((x, y));
            }
        }
    }
    assert!(spilled.is_empty(), "shaded pixels wholly across the diagonal: {spilled:?}");
    assert!(missing.is_empty(), "unshaded pixels wholly inside the triangle: {missing:?}");
}

#[test]
fn non_integer_minification_averages_the_columns_each_pixel_covers() {
    // Ten columns drawn six pixels wide: each pixel covers 10/6 columns. Pixel 0 is 60% of
    // column 0 and 40% of column 1 (0.6 × 10 + 0.4 × 20 = 14), pixel 1 is 20% of column 1,
    // all of column 2's 60% and 20% of column 3 (30), and so on. Nearest-neighbour read whole
    // columns 0, 2, 4, 5, 7 and 9 instead, dropping the four others.
    let ramp = [10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100];
    let page = draw_minified_image("DeviceGray", (10, 1), None, &ramp, None, (6, 1));
    let grays: Vec<u8> = page.rgba.as_chunks::<4>().0.iter().map(|px| px[0]).collect();
    assert_eq!(grays, [14, 30, 46, 64, 80, 96]);
}

/// A scan shown at screen size: a stroke one sample wide in an image drawn at a third of its
/// resolution. Nearest-neighbour read columns 1, 4 and 7 and lost the stroke in column 3, which
/// is how the text of 300 dpi scans broke up at 100% zoom. Area averaging keeps it as the
/// third of pixel 1 it covers.
#[test]
fn non_interpolated_minification_keeps_thin_strokes() {
    let mut stroke = [255u8; 9];
    stroke[3] = 0;
    let page = draw_minified_image("DeviceGray", (9, 1), None, &stroke, None, (3, 1));
    let grays: Vec<u8> = page.rgba.as_chunks::<4>().0.iter().map(|px| px[0]).collect();
    assert_eq!(grays, [255, 170, 255]);
}

/// A scan shrunk across and stretched down (a fax shown at screen size, zoomed in): the shrunk
/// side is still averaged, and the stretched side is smoothed as a scan enlarged both ways
/// is. Shrinking one side kept the nearest sampler for the other, so its edges were staircases.
#[test]
fn a_scan_shrunk_one_way_is_smoothed_the_way_it_is_stretched() {
    // Top half black; bottom half columns alternating black and white, which averages to gray.
    let side = 512usize;
    let source: Vec<u8> = (0..side * side).map(|i| if i / side < side / 2 || i % 2 == 0 { 0 } else { 255 }).collect();
    let page = draw_minified_image("DeviceGray", (512, 512), None, &source, None, (256, 1536));
    let gray = |x: usize, y: usize| page.rgba[(y * 256 + x) * 4];
    let edge: Vec<u8> = (760..776).map(|y| gray(128, y)).collect();
    assert!(edge.iter().any(|v| (16..=112).contains(v)), "a hard edge down the stretched side: {edge:?}");
    assert_eq!(gray(128, 700), 0, "above the edge");
    assert!((0..256).all(|x| gray(x, 836).abs_diff(128) <= 1), "the shrunk side is averaged at 1:1");
}

/// A scan drawn at its own resolution keeps its hard pixels when its scale passes 1 only by
/// rounding: `x_scale` is an `f32`, and a 192 dpi scan on a 2× display at 100% can come out a
/// few ulps above 1. Smoothed bilinearly at a half-pixel offset, one-pixel stripes became gray.
/// Here `600.0001` (an `f32` of 600.00012) draws 600 samples 2·10⁻⁷ wider than 1:1.
#[test]
fn a_scan_drawn_a_rounding_error_above_its_resolution_stays_sharp() {
    let content = "q 600.0001 0 0 600 0.5 0 cm /Im0 Do Q";
    let image: String = (0..600 * 600).map(|i| if i % 2 == 0 { "00" } else { "FF" }).collect();
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 601 600] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
         4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
         5 0 obj << /Type /XObject /Subtype /Image /Width 600 /Height 600 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >> stream\n{image}>\nendstream endobj\n\
         trailer << /Root 1 0 R >>\n%%EOF\n",
        content.len(),
        image.len() + 1
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    let row: Vec<u8> = page.rgba.as_chunks::<4>().0.iter().skip(300 * page.width as usize).take(page.width as usize).map(|[r, ..]| *r).collect();
    let gray = row.iter().skip(10).take(580).filter(|v| (16..240).contains(*v)).count();
    assert_eq!(gray, 0, "one-pixel stripes were blurred: {:?}", row.get(10..30));
}

/// Accented letters in non-embedded fonts (vendored hayro-interpret patch to
/// `StandardKind`): the stand-ins for the standard fonts hold only the glyphs of the
/// Standard, WinAnsi and Mac Roman encodings, so a letter a font names beyond those in its
/// /Differences drew nothing. iText 2 writes Turkish this way (`/Gbreve`, `/Idotaccent`,
/// `/Scedilla`, `/gbreve`, `/scedilla` over Ð, Ý, Þ, ð, þ), and a Turkish letter had blanks
/// for Ğ, İ, Ş, ğ and ş. Each is now its base letter with the accent above or below it.
#[test]
fn accented_letters_the_standard_stand_ins_lack_are_built_from_their_parts() {
    let letters = ["G", "Gbreve", "S", "Scedilla", "I", "Idotaccent", "g", "gbreve", "s", "scedilla"];
    let mut content = String::new();
    for (i, _) in letters.iter().enumerate() {
        content.push_str(&format!("BT /F1 40 Tf {} 20 Td <{:02X}> Tj ET\n", 10 + 40 * i, 65 + i));
    }
    let differences = letters.iter().map(|n| format!("/{n}")).collect::<Vec<_>>().join(" ");
    let pdf = format!(
        "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 420 80] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}endstream endobj
5 0 obj << /Type /Font /Subtype /TrueType /BaseFont /TimesNewRomanPSMT /FirstChar 65 /LastChar 74
  /Widths [722 722 556 556 333 333 500 500 389 389] /FontDescriptor 6 0 R
  /Encoding << /Type /Encoding /Differences [65 {differences}] >> >> endobj
6 0 obj << /Type /FontDescriptor /FontName /TimesNewRomanPSMT /Flags 32 /FontBBox [-568 -306 2045 1039]
  /ItalicAngle 0 /Ascent 693 /Descent -215 /CapHeight 662 /StemV 80 >> endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    );
    let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(p.error.is_none(), "{:?}", p.error);
    // The dark pixels of the i-th letter: how many, and its top and bottom rows (y down).
    let ink = |i: u32| {
        let (mut count, mut top, mut bottom) = (0, u32::MAX, 0);
        for y in 0..p.height {
            for x in (8 + 40 * i)..(46 + 40 * i).min(p.width) {
                if p.rgba[((y * p.width + x) * 4) as usize] < 128 {
                    count += 1;
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
        }
        (count, top, bottom)
    };
    for (pair, above) in [(0, true), (1, false), (2, true), (3, true), (4, false)] {
        let (base, accented) = (ink(2 * pair), ink(2 * pair + 1));
        let name = letters[2 * pair as usize + 1];
        assert!(base.0 > 0, "{name}: the base letter draws");
        assert!(accented.0 > base.0, "{name} draws its letter and accent: {accented:?} vs {base:?}");
        if above {
            assert!(accented.1 + 2 < base.1, "{name}: the accent sits above the letter: {accented:?} vs {base:?}");
        } else {
            assert!(accented.2 > base.2 + 2, "{name}: the accent hangs below the letter: {accented:?} vs {base:?}");
        }
    }
}

#[test]
fn raw_crop_user_unit_inspection_keeps_observed_dimensions() {
    let bytes = raw_crop_unit_pdf(4096.0, 0, [0.0, 0.0, 0.1, 0.1], None);
    let info = crate::inspect(Arc::new(bytes), None).expect("original valid raw-0.1 PDF");
    assert_eq!(info.pages.len(), 1);
    assert!(info.warnings.is_empty(), "{:?}", info.warnings);
    let page = &info.pages[0];
    assert!(
        (page.width - 409.6).abs() < 0.0001 && (page.height - 409.6).abs() < 0.0001,
        "raw 0.1 at UserUnit4096 is 409.6 points, got {} by {}",
        page.width,
        page.height
    );
}

#[test]
fn raw_crop_unit_floor_corners_match_nonzero_origin_and_rotations() {
    use hayro::hayro_interpret::TransformExt;

    for (unit, width, height, dx, dy) in
        [(1.0, 1.0, 1.0, 0.125, 0.25), (4096.0, 512.0, 1024.0, 512.0, 1024.0), (75000.0, 9375.0, 18750.0, 9375.0, 18750.0)]
    {
        for rotation in [0, 90, 180, 270] {
            let bytes = raw_crop_unit_pdf(unit, rotation, [10.0, 20.0, 10.125, 20.25], None);
            let info = crate::inspect(Arc::new(bytes.clone()), None).expect("original valid offset crop");
            assert!(info.warnings.is_empty(), "{:?}", info.warnings);
            let dimensions = if rotation % 180 == 0 { (width as f32, height as f32) } else { (height as f32, width as f32) };
            assert_eq!((info.pages[0].width, info.pages[0].height), dimensions, "unit={unit}, rotation={rotation}");
            let pdf = Pdf::new(Arc::new(bytes)).expect("same PDF parser");
            let page = pdf.pages().first().expect("one page");
            assert_eq!(page.base_dimensions(), ((width / unit) as f32, (height / unit) as f32));
            let transform = page.initial_transform(true).to_kurbo();
            let (origin, opposite) = match rotation {
                0 => ([0.0, height], [dx, height - dy]),
                90 => ([0.0, 0.0], [dy, dx]),
                180 => ([width, 0.0], [width - dx, dy]),
                _ => ([height, width], [height - dy, width - dx]),
            };
            for (point, expected) in [(kurbo::Point::new(10.0, 20.0), origin), (kurbo::Point::new(10.125, 20.25), opposite)] {
                let actual = transform * point;
                assert!(
                    (actual.x - expected[0]).abs() < 1e-9 && (actual.y - expected[1]).abs() < 1e-9,
                    "unit={unit}, rotation={rotation}, point={point:?}: {actual:?} != {expected:?}"
                );
            }
        }
    }
}

#[test]
fn raw_crop_user_unit_vector_rasters_match_physical_controls() {
    for (unit, scale, width, height, physical_width, physical_height, rects) in [
        (
            4096.0,
            0.5,
            256,
            512,
            512.0,
            1024.0,
            [[32.0, 320.0, 96.0, 448.0], [64.0, 32.0, 192.0, 96.0], [160.0, 64.0, 224.0, 192.0], [320.0, 160.0, 448.0, 224.0]],
        ),
        (
            75000.0,
            0.04,
            375,
            750,
            9375.0,
            18750.0,
            [
                [46.875, 468.75, 140.625, 656.25],
                [93.75, 46.875, 281.25, 140.625],
                [234.375, 93.75, 328.125, 281.25],
                [468.75, 234.375, 656.25, 328.125],
            ],
        ),
    ] {
        for (index, rotation) in [0, 90, 180, 270].into_iter().enumerate() {
            let raw_crop = [10.0, 20.0, 10.125, 20.25];
            let raw_marker = [10.015625, 20.03125, 0.03125, 0.0625];
            let control_crop = raw_crop.map(|n| n * unit);
            let control_marker = raw_marker.map(|n| n * unit);
            let physical = if rotation % 180 == 0 { (physical_width, physical_height) } else { (physical_height, physical_width) };
            let pixels = if rotation % 180 == 0 { (width, height) } else { (height, width) };
            let render = |bytes: Vec<u8>| {
                let info = crate::inspect(Arc::new(bytes.clone()), None).expect("bounded original vector PDF");
                assert_eq!((info.pages[0].width, info.pages[0].height), physical, "check dimensions before any raster allocation");
                let mut renderer = PageRenderer::new(Arc::new(bytes), RenderConfig::default());
                let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale, ..Default::default() });
                assert!(page.error.is_none(), "{:?}", page.error);
                assert_eq!((page.width, page.height), pixels);
                page
            };
            let high = render(raw_crop_unit_pdf(unit, rotation, raw_crop, Some(raw_marker)));
            let control = render(raw_crop_unit_pdf(1.0, rotation, control_crop, Some(control_marker)));
            let (bbox, count) = raw_crop_ink(&high);
            for (actual, expected) in bbox.into_iter().zip(rects[index]) {
                assert!((f64::from(actual) - expected).abs() <= 1.0, "unit={unit}, rotation={rotation}: {bbox:?} != {:?}", rects[index]);
            }
            let (control_bbox, control_count) = raw_crop_ink(&control);
            assert_eq!(bbox, control_bbox, "unit={unit}, rotation={rotation}: marker placement");
            assert_eq!(count, control_count, "unit={unit}, rotation={rotation}: visible marker ink");
            assert!(high.rgba == control.rgba, "unit={unit}, rotation={rotation}: physically equivalent crops render identically");
        }
    }
}

/// A page's `/UserUnit` (the size of its unit in points) scales the page and everything on
/// it, after the crop box and before `/Rotate`, as Acrobat shows such pages: with
/// `/UserUnit 2`, scale 1 renders pixel for pixel what scale 2 renders without it. As in
/// Acrobat, values below 1, values that aren't numbers and a value on a parent `/Pages`
/// node count as 1, and values over 75,000 count as 75,000.
#[test]
fn user_unit_scales_the_page_and_everything_on_it() {
    let content = "1 0 0 rg 20 10 30 20 re f BT /F1 18 Tf 15 50 Td (Hg) Tj ET q 16 0 0 8 60 30 cm BI /W 2 /H 2 /CS /RGB /BPC 8 /F /AHx ID 0000FFFF000000FF00FFFF00> EI Q";
    let pdf = |page: &str, parent: &str| {
        format!(
            "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 {parent} >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 80] /CropBox [10 6 90 76] {page} /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
6 0 obj 2 endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len()
        )
        .into_bytes()
    };
    let render = |bytes: Vec<u8>, scale: f32| {
        let mut r = PageRenderer::new(Arc::new(bytes), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{:?}", p.error);
        p
    };
    let glyphs = |bytes: Vec<u8>| {
        let parsed = Pdf::new(Arc::new(bytes)).expect("parses");
        crate::text::extract_page(&parsed, 0, &InterpreterSettings::default()).expect("text").glyphs
    };
    let size = |bytes: Vec<u8>| {
        let p = &crate::inspect(Arc::new(bytes), None).expect("opens").pages[0];
        (p.width, p.height)
    };
    for rotate in [0, 90, 180, 270] {
        let turned = format!("/Rotate {rotate}");
        let (w, h) = if rotate % 180 == 0 { (80.0, 70.0) } else { (70.0, 80.0) };
        let plain = render(pdf(&turned, ""), 2.0);
        let one = render(pdf(&turned, ""), 1.0);
        let plain_glyphs = glyphs(pdf(&turned, ""));
        for unit in ["/UserUnit 2", "/UserUnit 6 0 R"] {
            let page = format!("{turned} {unit}");
            assert_eq!(size(pdf(&page, "")), (w * 2.0, h * 2.0), "{page}");
            let doubled = render(pdf(&page, ""), 1.0);
            assert_eq!((doubled.width, doubled.height), (plain.width, plain.height), "{page}");
            assert!(doubled.rgba == plain.rgba, "{page}: the page renders as at twice the scale");
            let doubled_glyphs = glyphs(pdf(&page, ""));
            assert_eq!(doubled_glyphs.len(), plain_glyphs.len(), "{page}");
            for (d, p) in doubled_glyphs.iter().zip(&plain_glyphs) {
                assert_eq!(d.rect, p.rect.map(|v| v * 2.0), "{page}: text layer");
            }
        }
        for unit in ["/UserUnit 1", "/UserUnit 0", "/UserUnit -1", "/UserUnit 0.5", "/UserUnit /Two", "/UserUnit (2)"] {
            let page = format!("{turned} {unit}");
            assert_eq!(size(pdf(&page, "")), (w, h), "{page}");
            assert!(render(pdf(&page, ""), 1.0).rgba == one.rgba, "{page} counts as 1");
        }
        assert_eq!(size(pdf(&turned, "/UserUnit 2")), (w, h), "not inherited from /Pages");
        assert!(render(pdf(&turned, "/UserUnit 2"), 1.0).rgba == one.rgba, "not inherited from /Pages");
        for unit in ["/UserUnit 75000", "/UserUnit 100000"] {
            assert_eq!(size(pdf(&format!("{turned} {unit}"), "")), (w * 75_000.0, h * 75_000.0), "{unit}");
        }
    }
}

#[test]
fn tiles_match_full_render() {
    let mut r = PageRenderer::new(Arc::new(ONE_PAGE.to_vec()), RenderConfig::default());
    let full = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 2.0, tag: 0, ..Default::default() });
    let tile = Tile { x: 30, y: 40, w: 50, h: 30 };
    let part = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: Some(tile), scale: 2.0, tag: 0, ..Default::default() });
    assert_eq!((part.width, part.height), (50, 30));
    for y in 0..30u32 {
        for x in 0..50u32 {
            let a = &full.rgba[(((y + 40) * full.width + x + 30) * 4) as usize..][..4];
            let b = &part.rgba[((y * 50 + x) * 4) as usize..][..4];
            assert_eq!(a, b, "pixel {x},{y}");
        }
    }
}

// A tile seam must not change the raster when large-page work is stitched back together.
#[test]
fn stitched_render_partitions_match_a_whole_render() {
    let content =
        "0 0 1 rg 0 0 200 200 re f\n1 0 0 RG 2 w 0 100 m 200 100 l S\nBT /F1 18 Tf 20 150 Td (tile text) Tj ET\nq 40 0 0 40 100 100 cm /Im Do Q";
    let pdf = format!(
        "%PDF-1.4\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /XObject << /Im 6 0 R >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n\
             6 0 obj << /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 25 >> stream\nFF000000FF00000000FFFFFFFF>\nendstream endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        content.len()
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let request = RenderRequest { scale: 6.0, ..Default::default() };
    let whole = renderer.render(request);
    assert!(whole.error.is_none(), "{:?}", whole.error);
    assert_eq!((whole.width, whole.height), (1200, 1200));

    let mut assert_partition = |tile_width: u32, tile_height: u32| {
        let mut stitched = vec![0; whole.rgba.len()];
        for y in (0..whole.height).step_by(tile_height as usize) {
            for x in (0..whole.width).step_by(tile_width as usize) {
                let tile = Tile { x, y, w: tile_width.min(whole.width - x), h: tile_height.min(whole.height - y) };
                let part = renderer.render(RenderRequest { tile: Some(tile), ..request });
                assert!(part.error.is_none(), "tile {tile:?}: {:?}", part.error);
                assert_eq!((part.width, part.height), (tile.w, tile.h));
                for row in 0..tile.h {
                    let src = (row * tile.w * 4) as usize;
                    let dst = ((y + row) * whole.width * 4 + x * 4) as usize;
                    let len = (tile.w * 4) as usize;
                    stitched[dst..dst + len].copy_from_slice(&part.rgba[src..src + len]);
                }
            }
        }
        assert_eq!(stitched.as_slice(), whole.rgba.as_ref(), "partition {tile_width}×{tile_height}");
    };

    for bands in [2, 4, 8] {
        assert_partition(whole.width, whole.height.div_ceil(bands));
    }
    assert_partition(1024, 1024);
    assert_partition(127, 131);
}

/// hayro skips drawing a path that can't paint the canvas (vendored patch (9)), so a tile no
/// longer strokes every path of its page. Every tile, and the whole page, is byte for byte
/// what it was without skipping, where paint reaches past a path into the next tile: round
/// and square caps, a sharp miter, a rotated and a stretched matrix, a hairline, dashes, a
/// curve, text, and a page shown rotated.
///
/// Images are skipped the same way (vendored patch (11)): an image on a tile, one crossing
/// tile lines, and one fully off the page.
#[test]
fn skipping_paths_off_the_canvas_changes_no_pixel() {
    // Tiles of 80 device pixels at scale 2 meet every 40 pt; each mark crosses such a line
    // only with its stroke width, caps, miter or antialiasing. The last one is off the page.
    let content = "1 0 0 RG 20 w 1 J 10 30 m 35 30 l S
2 J 10 60 m 35 70 l S
0 J 0 j 10 M 8 w 100 50 m 118 60 l 100 70 S
q 0.7071 0.7071 -0.7071 0.7071 160 20 cm 15 w 1 J 0 0 m 20 0 l S Q
0 w 0 0 0 RG 79.9 100 m 79.9 140 l S
1 0 0 rg 80.3 150 20 20 re f
0 0 1 RG 6 w [8 4] 0 d 1 J 130 100 m 205 160 l S [] 0 d
0 1 0 RG 3 w 10 200 m 10 290 70 290 70 200 c S
BT /F1 30 Tf 70 205 Td (Hg) Tj ET
q 4 0 0 0.25 0 0 cm 12 w 1 J 2 500 m 8 500 l S Q
300 300 m 320 320 l S
q 10 0 0 10 5 5 cm /Im0 Do Q
q 30 0 0 30 100 100 cm /Im0 Do Q
q 5 0 0 5 500 500 cm /Im0 Do Q";
    // A 4x4 RGB image of plain `A` bytes (no `endstream` inside, so the raw stream parses).
    let pixels = "A".repeat(4 * 4 * 3);
    for rotate in [0, 90] {
        let pdf = format!(
            "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 240 240] /Rotate {rotate} /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /XObject << /Im0 6 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
6 0 obj << /Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >> stream
{pixels}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len(),
            pixels.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let mut both = |tile| {
            let req = RenderRequest { scale: 2.0, tile, ..Default::default() };
            let skipped = r.render(req);
            hayro::set_skip_offscreen_paths(false);
            let drawn = r.render(req);
            hayro::set_skip_offscreen_paths(true);
            assert!(skipped.error.is_none() && drawn.error.is_none(), "{:?}", skipped.error);
            assert!(skipped.rgba == drawn.rgba, "/Rotate {rotate}: {tile:?} changed");
        };
        both(None);
        for y in (0..480).step_by(80) {
            for x in (0..480).step_by(80) {
                both(Some(Tile { x, y, w: 80, h: 80 }));
            }
        }
    }
}

/// #5888: Windows exporters map the hyphen glyph of an Arial they don't embed to U+00AD. The
/// standard substitute has no soft hyphen, so code 0x0010 was taken as its glyph 16 and drew
/// `Ë` (`!` in bold). It draws the substitute's hyphen now, and the text keeps the soft hyphen.
#[test]
fn a_soft_hyphen_a_substitute_lacks_draws_its_hyphen() {
    for base_font in ["ArialMT", "Arial-BoldMT"] {
        let soft = soft_hyphen_pdf(base_font, "00AD");
        let out = render_first_page(soft.clone());
        let expected = render_first_page(soft_hyphen_pdf(base_font, "002D"));
        assert!(expected.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[0] < 128), "{base_font}: the hyphen control must draw ink");
        assert!(out.rgba.as_ref() == expected.rgba.as_ref(), "{base_font}: a soft hyphen draws as the substitute's hyphen");
        let mut renderer = PageRenderer::new(Arc::new(soft), RenderConfig::default());
        let text = renderer.render(RenderRequest { page: 0, kind: RequestKind::Text, ..Default::default() });
        assert!(text.error.is_none(), "{:?}", text.error);
        let glyphs: String = text.text.unwrap().glyphs.iter().map(|glyph| glyph.text.as_str()).collect();
        assert_eq!(glyphs, "\u{ad}", "{base_font}: drawing the hyphen must not rewrite Unicode");
    }
}

/// Half-width katakana are common in Japanese documents set in a non-embedded Mincho font
/// such as HeiseiMin-W3. The Mincho substitute must have those glyphs: one that lacks them
/// (Shippori Mincho) draws them as .notdef.
#[test]
fn mincho_substitute_covers_half_width_katakana() {
    use hayro::hayro_interpret::font::FallbackFontQuery;
    use hayro::hayro_interpret::hayro_cmap::CharacterCollection;
    use skrifa::MetadataProvider;
    let query = FontQuery::Fallback(FallbackFontQuery {
        post_script_name: Some("HeiseiMin-W3".into()),
        character_collection: Some(CharacterCollection { family: CidFamily::AdobeJapan1, supplement: 2 }),
        ..FallbackFontQuery::default()
    });
    let Some((data, index)) = super::super::japanese_fallback(&query) else {
        eprintln!("built without craft-fonts (CRAFT_FONTS_DIR unset): no Japanese face to check");
        return;
    };
    let font = skrifa::FontRef::from_index((*data).as_ref(), index).expect("a craft-fonts face parses");
    let charmap = font.charmap();
    let missing: Vec<char> = ('\u{FF61}'..='\u{FF9F}').chain(['日', '本']).filter(|&c| charmap.map(c).is_none()).collect();
    assert!(missing.is_empty(), "the Mincho substitute lacks {missing:?}");
}

/// Adobe-Japan1 maps the JIS X 0208 forms of the kanji that JIS X 0213:2004 redrew (噂, 逢,
/// 溢, …) to a variation sequence: CID 1247 is 噂 U+E0100. A non-embedded Japanese font drew
/// such a CID as an unrelated glyph, since the substitute has no glyph for a sequence. It
/// draws the substitute's glyph for that form now, and its 噂 for a form it doesn't have.
#[test]
fn variation_sequences_draw_their_kanji_in_a_substitute() {
    if fonts::document_japanese_font().is_none() {
        eprintln!("built without craft-fonts (CRAFT_FONTS_DIR unset): no Japanese face to check");
        return;
    }
    let render = |base_font: &str, encoding: &str, to_unicode: &str, code: &str| {
        let content = format!("BT /F1 40 Tf 5 15 Td <{code}> Tj ET");
        let cmap = format!(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Test def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfchar <0001> <{to_unicode}> endbfchar endcmap CMapName currentdict /CMap defineresource pop end end"
        );
        // Code <0001> through `/ToUnicode` when the encoding is Identity-H; otherwise no
        // `/ToUnicode`, so the CID goes through Adobe-Japan1-UCS2.
        let to_unicode = if encoding == "Identity-H" { "/ToUnicode 8 0 R" } else { "" };
        let pdf = format!(
            "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 60 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /{base_font} /Encoding /{encoding} /DescendantFonts [6 0 R] {to_unicode} >> endobj
6 0 obj << /Type /Font /Subtype /CIDFontType0 /BaseFont /{base_font} /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >>
  /FontDescriptor 7 0 R /DW 1000 >> endobj
7 0 obj << /Type /FontDescriptor /FontName /{base_font} /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 700 /StemV 80 >> endobj
8 0 obj << /Length {} >> stream
{cmap}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
            content.len(),
            cmap.len()
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
        assert!(p.error.is_none(), "{base_font} <{code}>: {:?}", p.error);
        p.rgba
    };
    let inked = |rgba: &[u8]| rgba.as_chunks::<4>().0.iter().filter(|c| c[0] < 128).count();
    for base_font in ["HeiseiMin-W3", "HeiseiKakuGo-W5"] {
        let collection = render(base_font, "UniJIS-UCS2-H", "", "5642");
        let form = render(base_font, "Identity-H", "5642DB40DD00", "0001");
        let character = render(base_font, "Identity-H", "5642", "0001");
        let unknown_form = render(base_font, "Identity-H", "5642DB40DD05", "0001");
        assert!(inked(&form) > 300, "{base_font}: 噂 U+E0100 is drawn ({} dark pixels)", inked(&form));
        assert!(collection == form, "{base_font}: CID 1247 draws 噂 U+E0100");
        assert!(form != character, "{base_font}: the form differs from the face's default 噂");
        assert!(unknown_form == character, "{base_font}: a form the face lacks draws its 噂");
    }
}

/// The same update with its footer is read through its table as before: renderer and model both
/// show its two pages.
#[test]
fn a_complete_update_reads_as_before() {
    let ((count, size), model) = renderer_and_model_pages(with_update(&one_page_file(), 5000, true));
    assert_eq!((count, size, model), (2, (300, 150), 2));
}

/// The same with a comment straight after the keyword (`4 0 obj%comment`): `%` is a delimiter
/// that starts a comment (ISO 32000-2 §7.2.3 Table 2, §7.2.4), so it ends the keyword too.
#[test]
fn a_cut_off_update_with_obj_followed_by_a_comment_is_rebuilt() {
    let file = cut_off_update_with_headers("%comment\n");
    assert_eq!(model_first_media_box(&file), [0.0, 0.0, 300.0, 150.0], "the model's first page is the update's");
    let ((count, size), model) = renderer_and_model_pages(file);
    assert_eq!((count, size, model), (2, (300, 150), 2));
}

/// A cut-off update that ends within the footer window leaves the older `startxref` near the end,
/// which the model reads too: both keep the older revision there.
#[test]
fn a_short_cut_off_update_reads_as_before() {
    let ((count, size), model) = renderer_and_model_pages(with_update(&one_page_file(), 100, false));
    assert_eq!((count, size, model), (1, (200, 100), 1));
}

/// A file cut short in the middle of its last update, whose new page tree names a page that is
/// not there: the rebuilt table finds no page, so the older table is read and the file still
/// opens with the page it had, rather than not at all.
#[test]
fn an_update_cut_off_before_its_new_pages_keeps_the_older_table() {
    let file = String::from_utf8(with_update(&one_page_file(), 5000, false)).unwrap().replace("4 0 obj", "9 0 obj").into_bytes();
    let mut r = PageRenderer::new(Arc::new(file), RenderConfig::default());
    assert_eq!(r.page_count(), 1);
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (200, 100));
}

/// #5631: a reply of type R (`/IRT`, no `/RT` or `/RT /R`) is not drawn on the page, whatever
/// its appearance: ISO 32000-2 Table 172, "shall not display replies to an annotation
/// individually". The comment it answers draws, and so does a `/RT /Group` member.
#[test]
fn replies_are_not_drawn_but_their_comment_and_group_members_are() {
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
        // A reply with no /RT, and one with /RT /R, to it and to that reply: red.
        "<< /Type /Annot /Subtype /Text /F 28 /IRT 4 0 R /Rect [50 40 70 58] /AP << /N 9 0 R >> >>".to_string(),
        "<< /Type /Annot /Subtype /Text /F 28 /IRT 5 0 R /RT /R /Rect [90 40 110 58] /AP << /N 9 0 R >> >>".to_string(),
        // A member of the comment's group: green.
        "<< /Type /Annot /Subtype /Square /F 4 /IRT 4 0 R /RT /Group /Rect [130 40 150 58] /AP << /N 10 0 R >> >>".to_string(),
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
    // The middle of each annotation, top-left based at scale 1.
    let px = |x: u32| -> [u8; 4] { p.rgba[((51 * p.width + x) * 4) as usize..][..4].try_into().unwrap() };
    let (comment, reply, reply_r, member) = (px(20), px(60), px(100), px(140));
    assert!(comment[2] > 200 && comment[0] < 60, "the comment draws: {comment:?}");
    assert!(reply.iter().all(|v| *v > 240), "a reply with no /RT is not drawn: {reply:?}");
    assert!(reply_r.iter().all(|v| *v > 240), "a reply with /RT /R is not drawn: {reply_r:?}");
    assert!(member[1] > 200 && member[0] < 60, "a group member draws: {member:?}");
}
