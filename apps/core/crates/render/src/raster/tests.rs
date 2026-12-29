mod color_and_blending;
mod font_rendering;
mod images;
mod page_rendering;
mod parser_limits;
mod workers;

#[cfg(not(target_arch = "wasm32"))]
fn render_gate(page: usize, shared_generation: bool) -> super::RenderGate {
    let barrier = || std::sync::Arc::new(std::sync::Barrier::new(2));
    super::RenderGate {
        page,
        shared_generation,
        claimed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        entered: barrier(),
        release: barrier(),
        finished: barrier(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_gate() -> super::ParseGate {
    let barrier = || std::sync::Arc::new(std::sync::Barrier::new(2));
    super::ParseGate { entered: barrier(), release: barrier() }
}

#[cfg(not(target_arch = "wasm32"))]
fn receive_before_deadline(pool: &RenderPool) -> RenderedPage {
    // Generous: a loaded CI machine runs many render tests at once.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if let Some(page) = pool.try_recv() {
            return page;
        }
        assert!(std::time::Instant::now() < deadline, "no worker result");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Public-API regressions run in normal workspace CI; dependency unit tests do not.
fn function_limits_calculator_eval(program: &str) -> Option<Vec<f32>> {
    use hayro::hayro_interpret::Function;
    use hayro_syntax::object::{FromBytes, Object};
    let data = format!("<< /FunctionType 4 /Domain [] /Length {} >> stream\n{program}\nendstream", program.len());
    let object = Object::from_bytes(data.as_bytes()).unwrap();
    Function::new(&object)?.eval(Default::default()).map(|values| values.to_vec())
}

/// A page with the colour space resources `spaces` and the other objects `objects`, drawn with
/// `content`. Objects 5 and 6 are tint transforms: the tint itself, and paper to green.
fn page_with_colour_spaces(spaces: &str, objects: &str, content: &str) -> super::RenderedPage {
    use super::*;
    let bytes = format!(
        "%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /ColorSpace << {spaces} >> >> /Contents 4 0 R >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             5 0 obj << /FunctionType 2 /Domain [0 1] /N 1 /C0 [0] /C1 [1] >> endobj\n\
             6 0 obj << /FunctionType 2 /Domain [0 1] /N 1 /C0 [1 1 1] /C1 [0 1 0] >> endobj\n\
             {objects}\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        content.len()
    )
    .into_bytes();
    PageRenderer::new(Arc::new(bytes), RenderConfig::default()).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        tile: None,
        scale: 1.0,
        tag: 0,
        preview: false,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn check_cancelled_parse_request_requeue(renew_before_abort: bool) {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    let pool = RenderPool::new(Arc::new(ONE_PAGE_TWICE.to_vec()), 1, RenderConfig::default());
    let a = RenderRequest { page: 0, kind: RequestKind::Text, scale: 1.0, tag: 501, ..Default::default() };
    let b = RenderRequest { page: 1, scale: 1.0, tag: 502, ..Default::default() };
    let parse = parse_gate();
    *lock(&pool.shared.parse_gate) = Some(parse.clone());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *lock(&pool.shared.busy_publish_gate) = Some(BusyPublishGate { request: b, entered: entered_tx, release: Arc::new(Mutex::new(release_rx)) });

    pool.set_queue(vec![a]);
    parse.entered.wait();
    pool.set_queue(vec![b]);
    if renew_before_abort {
        // B stays first so the worker reaches its gate even when aborting A requeues it.
        pool.set_queue(vec![b, a]);
    }
    parse.release.wait();
    entered_rx.recv_timeout(Duration::from_secs(2)).expect("the worker finished aborting A and reached B");
    // The parse hook's lock can span its barrier waits; clear it only after parsing returned.
    *lock(&pool.shared.parse_gate) = None;
    if !renew_before_abort {
        pool.set_queue(vec![a]);
    }
    // B holds the sole worker, so this observes queue admission without racing a worker pop.
    let pending = pool.shared.queue.pop();
    if let Some(request) = pending {
        pool.shared.queue.retry(request);
    }
    pool.set_queue(vec![a]);
    // Release the worker before the regression assertion, including on the unfixed baseline.
    release_tx.send(()).unwrap();
    assert_eq!(pending, Some(a), "aborting a parse must release its active request identity");

    let page = receive_before_deadline(&pool);
    assert_eq!(page.request, a);
    assert!(page.error.is_none(), "renewed text request failed: {:?}", page.error);
    assert!(page.text.is_some(), "the exact cancelled text request completed");
}

use super::*;

fn strip_image_pdf(width: u32, body: &str, space: &str, encoded: &str, alpha: Option<&str>) -> Vec<u8> {
    let (mask_ref, mask_obj) = match alpha {
        Some(data) => (
            "/SMask 6 0 R",
            format!(
                "6 0 obj << /Type /XObject /Subtype /Image /Width {width} /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >> stream\n{data}>\nendstream endobj\n",
                data.len() + 1
            ),
        ),
        None => ("", String::new()),
    };
    format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 4] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >> endobj\n\
             4 0 obj << /Length {} >> stream\n{body}endstream endobj\n\
             5 0 obj << /Type /XObject /Subtype /Image /Width {width} /Height 1 /ColorSpace /{space} /BitsPerComponent 8 {mask_ref} /Filter /ASCIIHexDecode /Length {} >> stream\n{encoded}>\nendstream endobj\n\
             {mask_obj}trailer << /Root 1 0 R >>\n%%EOF", body.len(), encoded.len() + 1,
    ).into_bytes()
}

const ONE_PAGE: &[u8] = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Contents 4 0 R >> endobj
4 0 obj << /Length 35 >> stream
0 0 1 rg 10 10 30 20 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF";

const ONE_PAGE_TWICE: &[u8] = b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Contents 4 0 R >> endobj
4 0 obj << /Length 35 >> stream
0 0 1 rg 10 10 30 20 re f
endstream endobj
5 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 50] /Contents 4 0 R >> endobj
trailer << /Root 1 0 R >>
%%EOF";

fn heavy_vector_pdf(commands: usize, text_at_end: bool) -> Vec<u8> {
    let mut body = String::with_capacity(commands * 42 + 64);
    for i in 0..commands {
        let x = (i % 280) as u32;
        let y = ((i / 280) % 280) as u32;
        body.push_str(&format!("0 0 0 rg {x} {y} 1 1 re f\n"));
    }
    if text_at_end {
        body.push_str("BT /F1 18 Tf 20 280 Td (TRAILING_MARKER) Tj ET\n");
    }
    format!(
        "%PDF-1.4\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >> endobj\n\
             4 0 obj << /Length {} >> stream\n{body}endstream endobj\n\
             5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\n\
             trailer << /Root 1 0 R >>\n%%EOF",
        body.len()
    )
    .into_bytes()
}

fn allocation_budget_page(width: f32, height: f32, content: &str) -> Arc<Vec<u8>> {
    Arc::new(format!("%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Contents 4 0 R >> endobj\n4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF", content.len()).into_bytes())
}

/// A page whose red square is in group 5 0 R (`ocg` its dictionary), under the default
/// configuration `config`; `extra` adds objects from number 8.
fn auto_state_pdf(ocg: &str, config: &str, extra: &str) -> Vec<u8> {
    format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D {config} >> >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Properties << /L1 5 0 R >> >> >> endobj
4 0 obj << /Length 44 >> stream
/OC /L1 BDC 1 0 0 rg 0 0 100 100 re f EMC
endstream endobj
5 0 obj {ocg} endobj
{extra}
trailer << /Root 1 0 R >>
%%EOF"
    )
    .into_bytes()
}

/// Whether the red square in group 5 0 R draws.
fn auto_state_red(pdf: Vec<u8>, config: RenderConfig) -> bool {
    let mut r = PageRenderer::new(Arc::new(pdf), config);
    let p = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 0.5, tag: 0, ..Default::default() });
    p.rgba.get(..4) == Some(&[255, 0, 0, 255][..])
}

const VIEW_OFF: &str = "<< /Type /OCG /Name (A) /Usage << /View << /ViewState /OFF >> >> >>";
const VIEW_ON: &str = "<< /Type /OCG /Name (A) /Usage << /View << /ViewState /ON >> >> >>";
const AS_VIEW: &str = "/AS [<< /Event /View /Category [/View] /OCGs [5 0 R] >>]";

/// One page `w` × `h` points whose content `content` paints with pattern `/P1`: a 10 × 10 cell
/// of blue with `/XStep step /YStep step` and pattern matrix `matrix`. Its RGBA pixels.
fn tiling_page(w: usize, h: usize, content: &str, step: &str, matrix: &str) -> Vec<u8> {
    let cell = "0 0 1 rg 0 0 10 10 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents 4 0 R /Resources << /Pattern << /P1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 3 /BBox [0 0 10 10] /XStep {step} /YStep {step} /Matrix [{matrix}] /Length {} >> stream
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
    page.rgba.to_vec()
}

/// Contributor-original JPEG 2000: one unsigned 8-bit pixel per component, one tile,
/// no decomposition, reversible wavelet, and one empty packet per component. Empty
/// coefficients decode to the midpoint (128) after the unsigned DC level shift.
fn jpx_midpoint_pdf(bpc: u8, components: u16) -> Vec<u8> {
    let codestream = jpx_midpoint_codestream(components);
    let content = "q 20 0 0 20 5 5 cm /Im1 Do Q 1 0 0 rg 0 0 4 4 re f";
    let mut pdf = format!(
        "%PDF-1.7\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n\
4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent {bpc} /Filter /JPXDecode /Length {} >> stream\n",
        content.len(),
        codestream.len()
    )
    .into_bytes();
    pdf.extend_from_slice(&codestream);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF");
    pdf
}

/// [`jpx_midpoint_pdf`]'s one-pixel codestream on its own.
fn jpx_midpoint_codestream(components: u16) -> Vec<u8> {
    let mut codestream = vec![0xff, 0x4f, 0xff, 0x51]; // SOC, SIZ.
    codestream.extend_from_slice(&(38 + 3 * components).to_be_bytes());
    codestream.extend_from_slice(&0_u16.to_be_bytes()); // Rsiz.
    for value in [1_u32, 1, 0, 0, 1, 1, 0, 0] {
        codestream.extend_from_slice(&value.to_be_bytes());
    }
    codestream.extend_from_slice(&components.to_be_bytes());
    for _ in 0..components {
        codestream.extend_from_slice(&[7, 1, 1]); // Eight bits, no subsampling.
    }
    // COD: LRCP, one layer, no transform between components, 64x64 codeblocks,
    // zero decomposition levels, reversible wavelet. QCD: no quantization.
    codestream.extend_from_slice(&[0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 0, 4, 4, 0, 1]);
    codestream.extend_from_slice(&[0xff, 0x5c, 0, 4, 0x40, 0x40]);
    codestream.extend_from_slice(&[0xff, 0x90, 0, 10, 0, 0]); // SOT, tile zero.
    codestream.extend_from_slice(&(14 + u32::from(components)).to_be_bytes());
    codestream.extend_from_slice(&[0, 1, 0xff, 0x93]); // One tile part, SOD.
    codestream.extend(std::iter::repeat_n(0, usize::from(components)));
    codestream.extend_from_slice(&[0xff, 0xd9]); // EOC.
    codestream
}

/// [`jpx_midpoint_pdf`]'s codestream (every sample 128) wrapped in a JP2 file whose header
/// has a colour specification naming enumerated colour space `enumerated`.
fn jp2_midpoint_pdf(components: u16, enumerated: u32) -> Vec<u8> {
    let raw = jpx_midpoint_pdf(8, components);
    let start = raw.windows(4).position(|w| w == [0xff, 0x4f, 0xff, 0x51]).unwrap();
    let end = raw.windows(2).rposition(|w| w == [0xff, 0xd9]).unwrap() + 2;
    let codestream = &raw[start..end];
    let jp2_box = |kind: &[u8], body: &[u8]| [&((8 + body.len()) as u32).to_be_bytes()[..], kind, body].concat();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&1_u32.to_be_bytes()); // height
    ihdr.extend_from_slice(&1_u32.to_be_bytes()); // width
    ihdr.extend_from_slice(&components.to_be_bytes());
    ihdr.extend_from_slice(&[7, 7, 0, 0]); // 8 bits, wavelet, colour known, no IPR
    let colr = [&[1, 0, 0][..], &enumerated.to_be_bytes()].concat();
    let jp2 = [
        vec![0, 0, 0, 12, b'j', b'P', b' ', b' ', 0x0d, 0x0a, 0x87, 0x0a],
        jp2_box(b"ftyp", b"jp2 \0\0\0\0jp2 "),
        jp2_box(b"jp2h", &[jp2_box(b"ihdr", &ihdr), jp2_box(b"colr", &colr)].concat()),
        jp2_box(b"jp2c", codestream),
    ]
    .concat();
    let content = "q 20 0 0 20 5 5 cm /Im1 Do Q";
    let mut pdf = format!(
        "%PDF-1.7\n\
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n\
4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
5 0 obj << /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /Filter /JPXDecode /Length {} >> stream\n",
        content.len(),
        jp2.len()
    )
    .into_bytes();
    pdf.extend_from_slice(&jp2);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF");
    pdf
}

/// Render a 40 × 40 pt page at 1:1 on its own thread, with `/GS1` (from `gs1`) in its
/// resources, and fail instead of waiting when the renderer stalls.
fn render_with_gs1(content: &str, gs1: &str) -> RenderedPage {
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /ExtGState << /GS1 {gs1} >> >> >> endobj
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
    let page = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("must not stall the renderer");
    assert!(page.error.is_none(), "{:?}", page.error);
    page
}

/// The pixel at device (x, y), y down, of a 40-pixel-wide page.
fn px40(page: &RenderedPage, x: usize, y: usize) -> &[u8] {
    &page.rgba[((y * 40 + x) * 4)..][..4]
}

/// `depth` direct arrays (`array`), dictionaries with a key (`dict`) or both in turn (`mixed`)
/// around `null`.
fn nested(depth: usize, kind: &str) -> String {
    let is_dict = |level| kind == "dict" || (kind == "mixed" && level % 2 == 0);
    let mut value = String::new();
    for level in 0..depth {
        value.push_str(if is_dict(level) { "<< /N " } else { "[" });
    }
    value.push_str("null");
    for level in (0..depth).rev() {
        value.push_str(if is_dict(level) { " >>" } else { "]" });
    }
    value
}

/// `depth` dictionaries nested without keys (`<< << >> >>`), closed or not.
fn keyless(depth: usize, closed: bool) -> String {
    let mut value = "<< ".repeat(depth);
    if closed {
        value.push_str(&">> ".repeat(depth));
    }
    value
}

/// A 40 × 40 page that runs `content`, with a correct xref table and `trailer` at the end
/// of a trailer that also points at an `/Info` title.
fn nesting_pdf(trailer: &str, content: &str) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![0];
    for (index, body) in [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << >> >>".to_string(),
        format!("<< /Length {} >> stream\n{content}\nendstream", content.len()),
        "<< /Title (Nested) >>".to_string(),
    ]
    .iter()
    .enumerate()
    {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
    }
    let xref = bytes.len();
    bytes.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
    for offset in &offsets[1..] {
        bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(format!("trailer << /Size 6 /Root 1 0 R /Info 5 0 R {trailer} >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    bytes
}

/// Opens `bytes` and renders its one page, which must render without an error.
fn nesting_render(bytes: Vec<u8>) -> RenderedPage {
    let parsed = Pdf::new(bytes.clone()).expect("xref repair can recover the catalog when the trailer is malformed");
    assert_eq!(parsed.pages().len(), 1);
    let mut renderer = PageRenderer::new(Arc::new(bytes), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), (40, 40));
    page
}

/// One embedded JBIG2 segment (ISO 14492 §7.2) of page 1. More than four references take the long
/// form, whose retention flags are left clear.
fn jbig2_segment(out: &mut Vec<u8>, number: u32, kind: u8, refs: &[u8], data: &[u8]) {
    out.extend_from_slice(&number.to_be_bytes());
    out.push(kind);
    if refs.len() <= 4 {
        out.push(u8::try_from(refs.len()).unwrap() << 5);
    } else {
        out.extend_from_slice(&(0xE000_0000u32 | u32::try_from(refs.len()).unwrap()).to_be_bytes());
        out.extend(std::iter::repeat_n(0u8, (refs.len() + 1).div_ceil(8)));
    }
    out.extend_from_slice(refs);
    out.push(1);
    out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
    out.extend_from_slice(data);
}

/// The page information of a 16 × 2 JBIG2 page whose default pixel is black, so that the image, if
/// it decodes, draws black whatever its other segments hold.
fn black_jbig2_page() -> Vec<u8> {
    black_jbig2_page_of(16, 2)
}

/// [`black_jbig2_page`], `width` × `height`.
fn black_jbig2_page_of(width: u32, height: u32) -> Vec<u8> {
    let mut page = Vec::new();
    page.extend_from_slice(&width.to_be_bytes());
    page.extend_from_slice(&height.to_be_bytes());
    page.extend_from_slice(&[0; 8]); // resolution
    page.extend_from_slice(&[4, 0, 0]); // flags (default pixel black), striping
    let mut stream = Vec::new();
    jbig2_segment(&mut stream, 0, 48, &[], &page);
    stream
}

/// A region's information field, at the page's corner.
fn jbig2_region_info(width: u32, height: u32) -> Vec<u8> {
    let mut region = Vec::new();
    region.extend_from_slice(&width.to_be_bytes());
    region.extend_from_slice(&height.to_be_bytes());
    region.extend_from_slice(&[0; 9]); // x, y, combination operator
    region
}

/// Whether a 16 × 2 JBIG2 image decodes: drawn at 5..25 both ways, it draws black, and refused it
/// leaves the page white. The red square beside it shows the rest of the page drew either way.
fn jbig2_image_draws(stream: &[u8]) -> bool {
    jbig2_image_draws_in(stream, "/DeviceGray")
}

/// [`jbig2_image_draws`], for an image in colour space `space`.
fn jbig2_image_draws_in(stream: &[u8], space: &str) -> bool {
    jbig2_image_draws_with(stream, space, "", b"")
}

/// [`jbig2_image_draws_in`], with entries for the image's dictionary and more objects, from 6 up.
fn jbig2_image_draws_with(stream: &[u8], space: &str, entries: &str, objects: &[u8]) -> bool {
    let pdf = jbig2_pdf(stream, space, entries, objects);
    // Isolate the image's own work limit from the cumulative page allowance.
    let config = RenderConfig { jbig2_work: Some(u64::MAX), ..RenderConfig::default() };
    let mut r = PageRenderer::new(Arc::new(pdf), config);
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!(&page.rgba[((38 * 40 + 1) * 4)..][..4], &[255, 0, 0, 255], "the rest of the page draws");
    // Inside the image: top-down rows 15..35.
    match &page.rgba[((25 * 40 + 15) * 4)..][..4] {
        [0, 0, 0, 255] => true,
        [255, 255, 255, 255] => false,
        other => panic!("neither the image nor the page: {other:?}"),
    }
}

fn jbig2_pdf(stream: &[u8], space: &str, entries: &str, objects: &[u8]) -> Vec<u8> {
    let content = b"q 20 0 0 20 5 5 cm /Im1 Do Q 1 0 0 rg 0 0 4 4 re f";
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", content.len()).as_bytes());
    pdf.extend_from_slice(content);
    pdf.extend_from_slice(b"\nendstream endobj\n");
    pdf.extend_from_slice(
        format!("5 0 obj << /Type /XObject /Subtype /Image /Width 16 /Height 2 /BitsPerComponent 1 /ColorSpace {space} {entries} /Filter /JBIG2Decode /Length {} >> stream\n", stream.len())
            .as_bytes(),
    );
    pdf.extend_from_slice(stream);
    pdf.extend_from_slice(b"\nendstream endobj\n");
    pdf.extend_from_slice(objects);
    pdf.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
    pdf
}

/// Bits written from the top of each byte, as JBIG2's Huffman-coded data is.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for i in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> i) & 1 != 0 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.used % 8);
            }
            self.used += 1;
        }
    }

    fn align(&mut self) {
        self.used = self.used.div_ceil(8) * 8;
    }

    /// `value` in table B.1 (ISO 14492 Annex B).
    fn table_b1(&mut self, value: u32) {
        match value {
            0..=15 => {
                self.put(0, 1);
                self.put(value, 4);
            }
            16..=271 => {
                self.put(0b10, 2);
                self.put(value - 16, 8);
            }
            272..=65807 => {
                self.put(0b110, 3);
                self.put(value - 272, 16);
            }
            _ => {
                self.put(0b111, 3);
                self.put(value - 65808, 32);
            }
        }
    }
}

/// A Huffman-coded symbol dictionary of `symbols` symbols of width 0 and height 1, exported or not:
/// each holds no pixels, and costs a bitmap's header all the same.
fn zero_width_jbig2_dictionary(symbols: u32, exported: bool) -> Vec<u8> {
    let mut dictionary = vec![0x00, 0x01]; // Huffman, tables B.4, B.2, B.1, B.1
    dictionary.extend_from_slice(&(if exported { symbols } else { 0 }).to_be_bytes());
    dictionary.extend_from_slice(&symbols.to_be_bytes()); // new
    let mut bits = Bits::default();
    bits.put(0, 1); // height class delta 1 (B.4)
    for _ in 0..symbols {
        bits.put(0, 1); // width delta 0 (B.2)
    }
    bits.put(0b111111, 6); // end of the class (B.2)
    bits.put(0, 5); // BMSIZE 0, uncompressed (B.1)
    bits.align();
    if exported {
        bits.table_b1(0); // the first export run isn't exported
    }
    bits.table_b1(symbols);
    dictionary.extend_from_slice(&bits.bytes);
    dictionary
}

/// A Huffman-coded symbol dictionary of `symbols` symbols of width 1 and no rows, none exported.
/// Only table B.5 has a negative height class delta, so it gets to no rows from one.
fn no_row_jbig2_dictionary(symbols: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.put(0, 1); // height class delta 1 (B.5), a class of no symbols
    bits.put(0b111111, 6); // end of the class (B.2)
    bits.put(0, 5); // BMSIZE 0, uncompressed (B.1)
    bits.align();
    bits.put(0b1111110, 7); // height class delta -1 (B.5): -255 and 254
    bits.put(254, 8);
    bits.put(0b10, 2); // width delta 1 (B.2)
    for _ in 1..symbols {
        bits.put(0, 1); // width delta 0 (B.2)
    }
    bits.put(0b111111, 6); // end of the class (B.2)
    bits.put(0, 5); // BMSIZE 0, uncompressed (B.1)
    bits.align();
    bits.table_b1(symbols); // the first export run, not exported, is all of them
    let mut dictionary = vec![0x00, 0x05]; // Huffman, tables B.5, B.2, B.1, B.1
    dictionary.extend_from_slice(&0u32.to_be_bytes()); // exported
    dictionary.extend_from_slice(&symbols.to_be_bytes()); // new
    dictionary.extend_from_slice(&bits.bytes);
    dictionary
}

/// A Huffman-coded symbol dictionary that climbs to `height`, stays about there for `classes`
/// classes of no symbols, each with a byte of MMR bitmap, and drops to one row for its one symbol,
/// not exported.
fn empty_class_jbig2_dictionary(classes: u32, height: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.put(0b111110, 6); // height class delta, the upper line of table B.5
    bits.put(height - 76, 32);
    let mut at = height;
    for class in 0..classes {
        // Table B.5 has no delta of 0, so it goes down one and up one.
        if class % 2 == 1 {
            bits.put(0b1111110, 7); // height class delta -1 (B.5): -255 and 254
            bits.put(254, 8);
            at -= 1;
        } else if class > 0 {
            bits.put(0, 1); // height class delta 1 (B.5)
            at += 1;
        }
        bits.put(0b111111, 6); // end of the class (B.2)
        bits.put(1, 5); // BMSIZE 1 (B.1)
        bits.align();
        bits.put(0xFF, 8);
    }
    bits.put(0b1111111, 7); // height class delta, the lower line of table B.5
    bits.put(at - 1 - 256, 32);
    bits.put(0b10, 2); // width delta 1 (B.2)
    bits.put(0b111111, 6); // end of the class (B.2)
    bits.put(0, 5); // BMSIZE 0, uncompressed (B.1)
    bits.align();
    bits.put(0, 8); // its row
    bits.table_b1(1); // the first export run, not exported, is all of them
    let mut dictionary = vec![0x00, 0x05]; // Huffman, tables B.5, B.2, B.1, B.1
    dictionary.extend_from_slice(&0u32.to_be_bytes()); // exported
    dictionary.extend_from_slice(&1u32.to_be_bytes()); // new
    dictionary.extend_from_slice(&bits.bytes);
    dictionary
}

/// A Huffman-coded symbol dictionary of `symbols` white symbols of width 1 and `height` rows, none
/// exported, for `height` from 76 up.
fn narrow_jbig2_dictionary(symbols: u32, height: u32) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.put(0b11111, 5); // height class delta, the upper line of table B.4
    bits.put(height - 76, 32);
    bits.put(0b10, 2); // width delta 1 (B.2)
    for _ in 1..symbols {
        bits.put(0, 1); // width delta 0 (B.2)
    }
    bits.put(0b111111, 6); // end of the class (B.2)
    let rows = height.div_ceil(8) + 1; // an MMR-coded white bitmap: one bit a row
    bits.table_b1(rows); // BMSIZE (B.1)
    bits.align();
    for _ in 0..rows {
        bits.put(0xFF, 8);
    }
    bits.table_b1(symbols); // the first export run, not exported, is all of them
    let mut dictionary = vec![0x00, 0x01]; // Huffman, tables B.4, B.2, B.1, B.1
    dictionary.extend_from_slice(&0u32.to_be_bytes()); // exported
    dictionary.extend_from_slice(&symbols.to_be_bytes()); // new
    dictionary.extend_from_slice(&bits.bytes);
    dictionary
}

/// A Huffman-coded symbol dictionary of one white symbol of `width` columns in each height class
/// of `heights` (rising), none exported: wide symbols hold many pixels in few retained words.
fn wide_jbig2_dictionary(width: u32, heights: &[u32]) -> Vec<u8> {
    let mut bits = Bits::default();
    let mut previous = 0;
    for &height in heights {
        match height - previous {
            // Height class delta (table B.4): 1, or the upper line.
            1 => bits.put(0, 1),
            delta => {
                bits.put(0b11111, 5);
                bits.put(delta - 76, 32);
            }
        }
        previous = height;
        bits.put(0b111110, 6); // width delta, the upper line of table B.2
        bits.put(width - 75, 32);
        bits.put(0b111111, 6); // end of the class (B.2)
        let rows = height.div_ceil(8) + 1; // an MMR-coded white bitmap: one bit a row
        bits.table_b1(rows); // BMSIZE (B.1)
        bits.align();
        for _ in 0..rows {
            bits.put(0xFF, 8);
        }
    }
    let symbols = u32::try_from(heights.len()).unwrap();
    bits.table_b1(symbols); // the first export run, not exported, is all of them
    let mut dictionary = vec![0x00, 0x01]; // Huffman, tables B.4, B.2, B.1, B.1
    dictionary.extend_from_slice(&0u32.to_be_bytes()); // exported
    dictionary.extend_from_slice(&symbols.to_be_bytes()); // new
    dictionary.extend_from_slice(&bits.bytes);
    dictionary
}

/// An intermediate generic region, white, every row typical: it decodes in a few bytes however
/// large it is.
fn jbig2_white_region(width: u32, height: u32) -> Vec<u8> {
    let mut region = jbig2_region_info(width, height);
    region.push(0x08); // arithmetic coding, template 0, typical prediction
    region.extend_from_slice(&[3, 0xff, 0xfd, 0xff, 2, 0xfe, 0xfe, 0xfe]); // AT pixels
    // Every row typical, the first white: craft-pdf' coding of a white 16,384 square.
    region.extend_from_slice(&[0xb6, 0xc2, 0x1f, 0xff, 0x7f, 0xff, 0xac]);
    region
}

/// A pattern dictionary of `patterns` patterns of width 1 and `height` rows, with nothing coded.
fn jbig2_pattern_dictionary(height: u8, patterns: u32) -> Vec<u8> {
    let mut dictionary = vec![0, 1, height];
    dictionary.extend_from_slice(&(patterns - 1).to_be_bytes());
    dictionary
}

/// A 1 × 1 halftone region over a grid of `width` × `height` cells, all at the region's corner,
/// coded by MMR or arithmetically.
fn jbig2_halftone(width: u32, height: u32, mmr: bool) -> Vec<u8> {
    jbig2_halftone_of(1, width, height, mmr)
}

/// [`jbig2_halftone`] for a square region of `side` pixels.
fn jbig2_halftone_of(side: u32, width: u32, height: u32, mmr: bool) -> Vec<u8> {
    let mut halftone = jbig2_region_info(side, side);
    halftone.push(u8::from(mmr)); // template 0
    halftone.extend_from_slice(&width.to_be_bytes());
    halftone.extend_from_slice(&height.to_be_bytes());
    halftone.extend_from_slice(&[0; 12]); // grid offset and vector
    halftone
}

/// A Huffman-coded symbol dictionary of one white symbol, `side` from 76 up, exported or not.
fn square_jbig2_dictionary(side: u32, exported: bool) -> Vec<u8> {
    let mut bits = Bits::default();
    bits.put(0b11111, 5); // height class delta, the upper line of table B.4
    bits.put(side - 76, 32);
    bits.put(0b111110, 6); // width delta, the upper line of table B.2
    bits.put(side - 75, 32);
    bits.put(0b111111, 6); // end of the class (B.2)
    let bytes = side.div_ceil(8) + 1; // an MMR-coded white bitmap: one bit a row
    bits.table_b1(bytes); // BMSIZE (B.1)
    bits.align();
    for _ in 0..bytes {
        bits.put(0xFF, 8);
    }
    if exported {
        bits.table_b1(0);
    }
    bits.table_b1(1);
    let mut dictionary = vec![0x00, 0x01]; // Huffman, tables B.4, B.2, B.1, B.1
    dictionary.extend_from_slice(&u32::from(exported).to_be_bytes());
    dictionary.extend_from_slice(&1u32.to_be_bytes()); // new
    dictionary.extend_from_slice(&bits.bytes);
    dictionary
}

/// A text region of `width` × `height` placing symbol 0 of one, Huffman-coded, `instances` of 0 or 1.
fn jbig2_text_region(width: u32, height: u32, instances: u32) -> Vec<u8> {
    let mut text = jbig2_region_info(width, height);
    text.extend_from_slice(&[0x00, 0x11, 0, 0]); // Huffman, top left; tables B.6, B.8, B.11
    text.extend_from_slice(&instances.to_be_bytes());
    let mut bits = Bits::default();
    for code in 0..35 {
        bits.put(u32::from(code == 1), 4); // only run code 1, one bit long
    }
    bits.put(0, 1); // symbol 0 is one bit long
    bits.align();
    bits.put(0, 1); // the first strip's T (B.11)
    if instances > 0 {
        bits.put(0, 1); // delta T 1 (B.11)
        bits.put(0, 9); // first S 0 (B.6)
        bits.put(0, 1); // symbol 0
        bits.put(0b01, 2); // end of the strip (B.8)
    }
    text.extend_from_slice(&bits.bytes);
    text
}

/// A 1 × 1 text region placing one instance of symbol 0 of one, refined, Huffman-coded.
fn jbig2_refined_text_region() -> Vec<u8> {
    let mut text = jbig2_region_info(1, 1);
    text.extend_from_slice(&[0x80, 0x13, 0, 0]); // Huffman, refined by template 1, top left
    text.extend_from_slice(&1u32.to_be_bytes());
    let mut bits = Bits::default();
    for code in 0..35 {
        bits.put(u32::from(code == 1), 4); // only run code 1, one bit long
    }
    bits.put(0, 1); // symbol 0 is one bit long
    bits.align();
    bits.put(0, 1); // the first strip's T (B.11)
    bits.put(0, 1); // delta T 1 (B.11)
    bits.put(0, 9); // first S 0 (B.6)
    bits.put(0, 1); // symbol 0
    bits.put(1, 1); // refined
    bits.put(0, 4); // no change of width, height or offset (B.14)
    bits.table_b1(0); // no refinement data (B.1)
    bits.align();
    bits.put(0b01, 2); // end of the strip (B.8)
    text.extend_from_slice(&bits.bytes);
    text
}

/// A generic refinement region of 1 × 1, with whatever its data decodes to.
fn jbig2_refinement_region() -> Vec<u8> {
    let mut region = jbig2_region_info(1, 1);
    region.push(1); // template 1, no typical prediction
    region.extend_from_slice(&[0; 4]);
    region
}

/// A one-page PDF whose content is the stream `stream`, with the entries `dict` in its
/// dictionary.
fn one_page_pdf(stream: &[u8], dict: &str) -> Vec<u8> {
    let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 40] /Contents 4 0 R >> endobj\n".to_vec();
    pdf.extend_from_slice(format!("4 0 obj << {dict} /Length {} >> stream\n", stream.len()).as_bytes());
    pdf.extend_from_slice(stream);
    pdf.extend_from_slice(b"\nendstream endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n");
    pdf
}

/// A document whose `pages` page dictionaries all live in one (uncompressed) object stream,
/// found through a cross-reference stream: every page shows the content `0 0 1 rg 10 10 80 80
/// re f` on a 100 pt square, except the last, which is 50 × 100 pt.
fn pages_in_one_object_stream(pages: usize) -> Vec<u8> {
    // 1 catalog, 2 page tree, 3 content, 4 the object stream, 5.. the pages, then the xref.
    let page = |n: usize| {
        let size = if n + 1 == pages { "50 100" } else { "100 100" };
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {size}] /Contents 3 0 R >>\n")
    };
    let (mut index, mut body) = (String::new(), String::new());
    for n in 0..pages {
        index.push_str(&format!("{} {} ", n + 5, body.len()));
        body.push_str(&page(n));
    }
    index.push('\n');
    let kids: Vec<String> = (0..pages).map(|n| format!("{} 0 R", n + 5)).collect();
    let content = "0 0 1 rg 10 10 80 80 re f";
    let mut pdf = b"%PDF-1.5\n".to_vec();
    let mut offsets = Vec::new();
    for (num, obj) in [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, format!("<< /Type /Pages /Kids [{}] /Count {pages} >>", kids.join(" "))),
        (3, format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len())),
        (4, format!("<< /Type /ObjStm /N {pages} /First {} /Length {} >>\nstream\n{index}{body}\nendstream", index.len(), index.len() + body.len())),
    ] {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{num} 0 obj\n{obj}\nendobj\n").as_bytes());
    }
    // Cross-reference stream rows of /W [1 4 4]: free 0, objects 1–4 in the file, the pages
    // at their index in object 4, and the cross-reference stream itself.
    let xref_num = pages + 5;
    let xref_at = pdf.len();
    let mut rows = vec![0u8, 0, 0, 0, 0, 0, 0, 0xff, 0xff];
    let row = |kind: u8, a: usize, b: usize| [[kind].as_slice(), &(a as u32).to_be_bytes(), &(b as u32).to_be_bytes()].concat();
    for at in &offsets {
        rows.extend(row(1, *at, 0));
    }
    for n in 0..pages {
        rows.extend(row(2, 4, n));
    }
    rows.extend(row(1, xref_at, 0));
    pdf.extend_from_slice(
        format!("{xref_num} 0 obj\n<< /Type /XRef /Size {} /W [1 4 4] /Root 1 0 R /Length {} >>\nstream\n", xref_num + 1, rows.len()).as_bytes(),
    );
    pdf.extend_from_slice(&rows);
    pdf.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
    pdf
}

/// Zlib data that inflates to `len` zero bytes.
fn zlib_zeros(len: usize) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let chunk = vec![0u8; 1 << 20];
    let mut left = len;
    while left > 0 {
        let n = left.min(chunk.len());
        z.write_all(&chunk[..n]).unwrap();
        left -= n;
    }
    z.finish().unwrap()
}

/// A raw deflate stream that flate2 rejects at once and the fallback inflater expands to at
/// least `len` zero bytes: a one-byte stored block whose length check is wrong (flate2 refuses
/// it, the fallback carries on), then a fixed-Huffman block of 258-byte copies.
fn deflate_for_the_fallback(len: usize) -> Vec<u8> {
    let mut out = vec![0b000]; // not final, stored; the rest of the byte is padding
    out.extend_from_slice(&[1, 0, 0, 0, 0]); // LEN 1, NLEN 0 (should be !1), the byte 0
    let (mut acc, mut bits) = (0u64, 0u32);
    // Deflate packs bits from the least significant end; Huffman codes go most significant
    // bit first.
    let mut put = |value: u32, n: u32, huffman: bool| {
        for i in 0..n {
            let bit = if huffman { (value >> (n - 1 - i)) & 1 } else { (value >> i) & 1 };
            acc |= u64::from(bit) << bits;
            bits += 1;
            if bits == 8 {
                out.push(acc as u8);
                (acc, bits) = (0, 0);
            }
        }
    };
    put(1, 1, false); // final block
    put(1, 2, false); // fixed Huffman codes
    for _ in 0..len / 258 + 1 {
        put(0b1100_0101, 8, true); // length code 285: 258 bytes
        put(0, 5, true); // distance code 0: 1 byte back
    }
    put(0, 7, true); // end of block
    put(0, 7, false); // flush
    out
}

/// LZW codes (MSB first, early change) for `fills` table fills of zero runs: after a clear,
/// code 0, then every code is the one being defined (the previous entry plus a zero), so
/// entry n holds n - 256 zeros. One fill is about 7 MB of output from 5 KB of codes.
fn lzw_zeros(fills: usize) -> Vec<u8> {
    let width = |size: usize| match size + 1 {
        2048.. => 12,
        1024.. => 11,
        512.. => 10,
        _ => 9,
    };
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u64, 0u32);
    let mut emit = |code: usize, w: u32| {
        acc = (acc << w) | code as u64;
        bits += w;
        while bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    };
    let mut size = 258;
    for _ in 0..fills {
        emit(256, width(size)); // clear
        size = 258;
        emit(0, width(size));
        for code in 258..4096 {
            emit(code, width(size));
            size = code + 1;
        }
    }
    emit(257, width(size)); // end of data
    emit(0, 7); // flush the last partial byte
    out
}

/// Hex-encodes `bytes` for an `/ASCIIHexDecode` stream.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// An 8×4 source of 2×2 blocks: block column `x / 2` and row `y / 2` takes `levels[(y / 2) * 4 + x / 2]`.
fn block_source<T: Copy>(levels: [T; 8]) -> Vec<T> {
    (0..32).map(|i| levels[(i / 16) * 4 + (i % 8) / 2]).collect()
}

/// Draws one `size` image of colour space `space` (`data` as raw samples, with an optional gray
/// `/SMask` of the same size) at 1:1 on a `device`-sized page, writing `/Interpolate` when given.
fn draw_minified_image(
    space: &str,
    size: (u32, u32),
    interpolate: Option<bool>,
    data: &[u8],
    alpha: Option<&[u8]>,
    device: (u32, u32),
) -> RenderedPage {
    let (width, height) = size;
    let interp = interpolate.map_or_else(String::new, |value| format!("/Interpolate {value} "));
    let (smask, mask) = match alpha {
        Some(alpha) => (
            "/SMask 6 0 R ",
            format!(
                "6 0 obj << /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length {} >> stream\n{}>\nendstream endobj\n",
                hex(alpha).len() + 1,
                hex(alpha)
            ),
        ),
        None => ("", String::new()),
    };
    let image = hex(data);
    let content = format!("q {} 0 0 {} 0 0 cm /Im0 Do Q", device.0, device.1);
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >> endobj\n\
             4 0 obj << /Length {} >> stream\n{content}\nendstream endobj\n\
             5 0 obj << /Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /{space} /BitsPerComponent 8 {interp}{smask}/Filter /ASCIIHexDecode /Length {} >> stream\n{image}>\nendstream endobj\n\
             {mask}trailer << /Root 1 0 R >>\n%%EOF\n",
        device.0,
        device.1,
        content.len(),
        image.len() + 1
    );
    let mut renderer = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, scale: 1.0, ..Default::default() });
    assert!(page.error.is_none(), "{:?}", page.error);
    assert_eq!((page.width, page.height), device);
    page
}

/// "BBBA" at 20 pt in a Type 3 font whose glyph (for both codes) is a solid 300 × 700 box,
/// with the given /FirstChar, /LastChar and /Widths. No font program is needed, and Type 3
/// widths are read like those of every other simple font.
fn type3_boxes(widths: &str) -> Vec<u8> {
    let content = "BT /F1 20 Tf 20 40 Td (BBBA) Tj ET";
    format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] {widths}
  /Encoding << /Differences [65 /a /a] >> /CharProcs << /a 6 0 R >> >> endobj
6 0 obj << /Length 27 >> stream
600 0 d0 100 0 400 700 re f
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    )
    .into_bytes()
}

// Contributor-original classic-xref vector fixtures; no embedded or external assets.
fn raw_crop_unit_pdf(unit: f64, rotation: i32, crop: [f64; 4], marker: Option<[f64; 4]>) -> Vec<u8> {
    let bounds = crop.map(|n| n.to_string()).join(" ");
    let body = marker.map(|rect| format!("0 0 0 rg {} re f\n", rect.map(|n| n.to_string()).join(" "))).unwrap_or_default();
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [{bounds}] /CropBox [{bounds}] /UserUnit {unit} /Rotate {rotation} /Resources << >> /Contents 4 0 R >>"
        ),
        format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len()),
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let xref = bytes.len();
    bytes.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
    for offset in offsets {
        bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(format!("trailer << /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    bytes
}

fn raw_crop_ink(page: &RenderedPage) -> ([u32; 4], usize) {
    let (mut left, mut top, mut right, mut bottom, mut count) = (page.width, page.height, 0, 0, 0);
    for (i, pixel) in page.rgba.as_chunks::<4>().0.iter().enumerate() {
        if pixel[0] < 128 && pixel[1] < 128 && pixel[2] < 128 {
            let (x, y) = (i as u32 % page.width, i as u32 / page.width);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
            count += 1;
        }
    }
    assert!(count > 0, "original vector marker must draw");
    ([left, top, right, bottom], count)
}

/// A page of `/ImageMask` stencils painted with a tiling pattern: the 4 × 4 stencil inks a ring
/// (its centre 2 × 2 samples are `1`, unpainted under the default `/Decode [0 1]`), filled with
/// a red coloured pattern.
fn patterned_stencil_page(media: (u32, u32), content: &str) -> RenderedPage {
    let tile = "1 0 0 rg 0 0 10 10 re f";
    let pdf = format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents 4 0 R /Resources << /XObject << /Msk 5 0 R >> /Pattern << /P 6 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /XObject /Subtype /Image /Width 4 /Height 4 /ImageMask true /Filter /ASCIIHexDecode /Length 9 >> stream
00606000>
endstream endobj
6 0 obj << /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >> /Length {} >> stream
{tile}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        media.0,
        media.1,
        content.len(),
        tile.len()
    );
    let page = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default()).render(RenderRequest {
        page: 0,
        kind: RequestKind::Pixels,
        scale: 1.0,
        ..Default::default()
    });
    assert!(page.error.is_none(), "{:?}", page.error);
    page
}

/// A page whose stream objects 5, 6, … are `objects` (dictionary, data), drawn by `content`
/// with `resources`, on a 130 × 70 pt page.
fn image_cache_pdf(content: &str, resources: &str, objects: &[(&str, &[u8])]) -> Vec<u8> {
    let mut pdf = format!(
        "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 130 70] /Contents 4 0 R /Resources {resources} >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
",
        content.len()
    )
    .into_bytes();
    for (i, (dict, data)) in objects.iter().enumerate() {
        pdf.extend(format!("{} 0 obj {dict} stream\n", i + 5).bytes());
        pdf.extend_from_slice(data);
        pdf.extend_from_slice(b"\nendstream endobj\n");
    }
    pdf.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF");
    pdf
}

/// The RGB of the pixel at (`x`, `y`) (from the top left) of a `width`-pixel-wide RGBA raster.
fn rgb_at(rgba: &[u8], width: usize, x: usize, y: usize) -> [u8; 3] {
    let i = (y * width + x) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

const ONE_PIXEL_RGB: &str = "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length 3 >>";

/// A 4x4 one-component 8-bit JPX codestream with one decomposition level and an empty packet
/// per resolution (every sample 128), so a size hint of 2x2 decodes it at its reduced level.
fn jpx_one_level_codestream() -> Vec<u8> {
    let mut out = vec![0xff, 0x4f, 0xff, 0x51, 0, 41, 0, 0]; // SOC, SIZ, Lsiz, Rsiz.
    for value in [4_u32, 4, 0, 0, 4, 4, 0, 0] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    out.extend_from_slice(&[0, 1, 7, 1, 1]); // One component: eight bits, no subsampling.
    // COD: one decomposition level, reversible wavelet. QCD: no quantization, four subbands.
    out.extend_from_slice(&[0xff, 0x52, 0, 12, 0, 0, 0, 1, 0, 1, 4, 4, 0, 1]);
    out.extend_from_slice(&[0xff, 0x5c, 0, 7, 0x40, 0x40, 0x48, 0x48, 0x50]);
    // SOT for tile zero, one 16-byte tile part, SOD, two empty packets, EOC.
    out.extend_from_slice(&[0xff, 0x90, 0, 10, 0, 0, 0, 0, 0, 16, 0, 1, 0xff, 0x93, 0, 0, 0xff, 0xd9]);
    out
}

/// The codestream of the 4x2 JP2 in vendored hayro-syntax's `filter::jpx` tests (written for
/// them): one 8-bit component, one decomposition level, samples 0 1 0 1 / 1 0 1 0.
const JPX_CHECKERBOARD: &[u8] = &[
    0xff, 0x4f, 0xff, 0x51, 0x00, 0x29, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x07, 0x01, 0x01, 0xff, 0x52, 0x00,
    0x0c, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x04, 0x04, 0x00, 0x01, 0xff, 0x5c, 0x00, 0x07, 0x40, 0x40, 0x48, 0x48, 0x50, 0xff, 0x64, 0x00, 0x25,
    0x00, 0x01, 0x43, 0x72, 0x65, 0x61, 0x74, 0x65, 0x64, 0x20, 0x62, 0x79, 0x20, 0x4f, 0x70, 0x65, 0x6e, 0x4a, 0x50, 0x45, 0x47, 0x20, 0x76, 0x65,
    0x72, 0x73, 0x69, 0x6f, 0x6e, 0x20, 0x32, 0x2e, 0x35, 0x2e, 0x34, 0xff, 0x90, 0x00, 0x0a, 0x00, 0x00, 0x00, 0x00, 0x00, 0x17, 0x00, 0x01, 0xff,
    0x93, 0xcf, 0xb4, 0x08, 0x08, 0x67, 0x90, 0x07, 0x41, 0x08, 0xff, 0xd9,
];

/// The soft masks a small image is handed, drawn at each of `sizes` (width × height points at 72
/// dpi): its `mask` (`width`, `height`, 8-bit samples) is larger than the 2 × 1 image, so it may
/// be averaged down (vendored hayro-interpret patch 82). Each mask is given as its size and
/// samples.
fn soft_masks_handed(width: u32, height: u32, mask: &[u8], sizes: &[(u32, u32)]) -> (Vec<(u32, u32, Vec<u8>)>, usize) {
    soft_masks_handed_keyed(width, height, mask, sizes, ("Width", "Height"))
}

/// `soft_masks_handed`, with the mask's dimensions under `keys` (`/W` and `/H`, say).
fn soft_masks_handed_keyed(width: u32, height: u32, mask: &[u8], sizes: &[(u32, u32)], keys: (&str, &str)) -> (Vec<(u32, u32, Vec<u8>)>, usize) {
    use hayro::hayro_interpret::font::Glyph;
    use hayro::hayro_interpret::hayro_syntax::Pdf;
    use hayro::hayro_interpret::{
        BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, Paint, PathDrawMode, SoftMask, TransformExt, interpret_page,
    };
    use kurbo::{Affine, BezPath, Rect};
    use std::io::Write;

    #[derive(Default)]
    struct Draws(Vec<(u32, u32, Vec<u8>)>);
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
                r.with_rgba(|_, alpha| self.0.extend(alpha.map(|a| (a.width, a.height, a.data))), Some(target));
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
    let rgb = flate(&[0u8; 2 * 3]);
    let image = format!(
        "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /SMask 6 0 R /Length {} >>",
        rgb.len()
    );
    let alpha = flate(mask);
    let mask_dict = format!(
        "<< /Type /XObject /Subtype /Image /{} {width} /{} {height} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>",
        keys.0,
        keys.1,
        alpha.len()
    );
    let content = sizes.iter().map(|(w, h)| format!("q {w} 0 0 {h} 0 0 cm /A Do Q")).collect::<Vec<_>>().join(" ");
    let bytes = image_cache_pdf(&content, "<< /XObject << /A 5 0 R >> >>", &[(&image, &rgb), (&mask_dict, &alpha)]);
    let parsed = Pdf::new(Arc::new(bytes)).expect("parses");
    let page = &parsed.pages()[0];
    let cache = InterpreterCache::new();
    let initial = page.initial_transform(true).to_kurbo();
    let mut ctx = Context::new(initial, Rect::new(0.0, 0.0, 400.0, 400.0), &cache, page.xref(), InterpreterSettings::default());
    let mut device = Draws::default();
    interpret_page(page, &mut ctx, &mut device);
    (device.0, cache.decoded_image_decodes())
}

// ICC profiles whose stream dictionaries are the same (vendored hayro-interpret patch 48).
mod icc_profile_cache;

// An Indexed resource named by many inline images reads its lookup once (vendored
// hayro-interpret patch 80).
mod indexed_lookup_cache;

// A Type 3 glyph shown again decodes its procedure once (vendored hayro-interpret patch 87).
mod type3_proc_cache;

// A picture that doesn't decode is decoded once however often it is drawn (vendored
// hayro-interpret patch 91).
mod failed_image_decodes;

// A page past its rasterizer coverage leaves the rest out and says so (vendored vello_cpu patch 1).
mod coverage_budget;

// A symbolic TrueType font draws through its (3, 0) cmap subtable first (#4156).
mod symbolic_truetype_cmap;

// A TrueType font whose `head.indexToLocFormat` is out of range reads `loca` in the format its
// length gives (vendored hayro-interpret patch 83).
mod truetype_loca_format;

// An Arial (#5889) or Times New Roman (#6449) the PDF doesn't embed draws the glyphs its codes
// name.
mod non_embedded_arial;

// A Type 3 font without /Widths advances by its glyphs' d0/d1 widths (PDFBOX-2943).
mod type3_proc_widths;

// A symbolic TrueType font in the standard Macintosh glyph order reads its codes as Mac OS Roman
// (vendored hayro-interpret patch 101).
mod symbolic_truetype_mac_roman_text;

/// Render `pdf`'s first page at 72 dpi with no time limit beyond the test's own.
fn render_first_page(pdf: Vec<u8>) -> RenderedPage {
    let mut r = PageRenderer::new(Arc::new(pdf), RenderConfig::default());
    let out = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(out.error.is_none(), "{:?}", out.error);
    out
}

// #3601: UniJIS-UCS2-HW-H maps code 0x0020 to CID 231 / U+2002. The PDF's
// explicit 500-unit width must win over the substitute's ordinary-space width.
fn japanese_spacing_pdf(content: &str, widths: &str) -> Vec<u8> {
    format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 180 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /MS-Mincho /Encoding /UniJIS-UCS2-HW-H /DescendantFonts [6 0 R] >> endobj
6 0 obj << /Type /Font /Subtype /CIDFontType2 /BaseFont /MS-Mincho /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 4 >>
  /FontDescriptor 7 0 R /DW 1000 {widths} >> endobj
7 0 obj << /Type /FontDescriptor /FontName /MS-Mincho /Flags 6 /FontBBox [0 -141 1000 859] /ItalicAngle 0 /Ascent 859 /Descent -141 /CapHeight 700 /StemV 80 >> endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len()
    )
    .into_bytes()
}

/// One code, `<0010>`, in a Type 0 font named `base_font` that the PDF doesn't embed, with a
/// `/ToUnicode` that maps it to the UTF-16 `unicode`. 0x10 is the hyphen's glyph index in Arial,
/// and Identity-H with an identity `/CIDToGIDMap` makes the code that index, as Word writes it.
fn soft_hyphen_pdf(base_font: &str, unicode: &str) -> Vec<u8> {
    let content = "BT /F1 60 Tf 10 20 Td <0010> Tj ET";
    let cmap = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap
/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def
/CMapName /Adobe-Identity-UCS def /CMapType 2 def
1 begincodespacerange <0000> <FFFF> endcodespacerange
1 beginbfchar <0010> <{unicode}> endbfchar
endcmap CMapName currentdict /CMap defineresource pop end end"
    );
    format!(
        "%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 60 60] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length {} >> stream
{content}
endstream endobj
5 0 obj << /Type /Font /Subtype /Type0 /BaseFont /{base_font} /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 8 0 R >> endobj
6 0 obj << /Type /Font /Subtype /CIDFontType2 /BaseFont /{base_font} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>
  /FontDescriptor 7 0 R /CIDToGIDMap /Identity /DW 1000 /W [16 [333]] >> endobj
7 0 obj << /Type /FontDescriptor /FontName /{base_font} /Flags 32 /FontBBox [-665 -325 2000 1040] /ItalicAngle 0 /Ascent 728 /Descent -210 /CapHeight 716 /StemV 80 >> endobj
8 0 obj << /Length {} >> stream
{cmap}
endstream endobj
trailer << /Root 1 0 R >>
%%EOF",
        content.len(),
        cmap.len()
    )
    .into_bytes()
}

// #1201: /DefaultGray, /DefaultRGB and /DefaultCMYK (vendored hayro-interpret patch 38).
mod default_colour_spaces;

// #4260: DeviceN colours with many inks, and tint transforms that cannot be evaluated
// (vendored hayro-syntax patch 28, hayro-interpret patch 55).
mod devicen_inks;

// #5430: PNG-predicted Flate images are undone byte by byte (vendored hayro-syntax patch 35), and
// PDFBOX-3932: rows that carry no filter-type byte are read as samples (patch 40).
mod png_predicted_images;

// TIFF-predicted Flate images at 8 and 16 bits are undone byte by byte (vendored hayro-syntax
// patch 42).
mod tiff_predicted_images;

// #3776: isolated DeviceCMYK groups blend in CMYK (vendored hayro-interpret patch 70, hayro
// patch 27).
mod isolated_cmyk_groups;

/// The generation-0 stand-in a rebuilt table files an object under must not make the object a
/// second object: enumeration yielded it once per key, so a document recovered without a readable
/// page tree reported the page twice (noted in review of #5580).
///
/// And a later header for the same object number replaces the stand-in, so `N 0 R` cannot be left
/// pointing at a body the exact key no longer names.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn a_rebuilt_tables_generation_0_stand_in_is_not_a_second_object() {
    // No table, no `startxref`, and no readable page tree: the pages are recovered by looking for
    // objects that are pages, which is where a doubled object shows up as a doubled page.
    let pdf = "%PDF-1.4\n\
               1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
               3 99999 obj << /Type /Page /MediaBox [0 0 200 100] /Contents 4 0 R >> endobj\n\
               4 0 obj << /Length 0 >> stream\n\nendstream endobj\n\
               trailer << /Root 1 0 R >>\n\
               %%EOF\n";
    let mut r = PageRenderer::new(Arc::new(pdf.to_string().into_bytes()), RenderConfig::default());
    let first = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(first.error.is_none(), "the page is recovered: {:?}", first.error);
    let second = r.render(RenderRequest { page: 1, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(second.error.is_some(), "and it is one page, not two: page 2 must not exist");

    // Two headers for object 3, the second the one the exact key names: the stand-in follows it.
    // `(B)` is drawn by the later body, so the page that comes back says which one was read.
    let twice = "%PDF-1.4\n\
                 1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
                 2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
                 3 1 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 5 0 R >> endobj\n\
                 3 1 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 150] /Contents 5 0 R >> endobj\n\
                 5 0 obj << /Length 0 >> stream\n\nendstream endobj\n\
                 trailer << /Root 1 0 R >>\n\
                 %%EOF\n";
    let mut r = PageRenderer::new(Arc::new(twice.to_string().into_bytes()), RenderConfig::default());
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(page.error.is_none(), "the page is found: {:?}", page.error);
    assert_eq!((page.width, page.height), (300, 150), "`3 0 R` reads the later body, as `3 1` does");
}

/// A file whose cross-reference table has to be rebuilt keeps an object whose header names a
/// generation the reference does not.
///
/// `poppler-85140-0.pdf` is 340 bytes with no table at all, and its one page's header reads
/// `3 18446744073709551616 obj` while the page tree points at `3 0 R`. Before #427 the digits
/// wrapped, and 2^64 wrapped to exactly 0, so the header read as `3 0 obj` and the file opened by
/// accident; once an overflowing integer became a real the object was unreachable and the file
/// stopped opening at all, which `cargo xtask check` reports as a regression (#5580).
///
/// A rebuilt table has no revision history to tell two generations of an object apart -- the scan
/// already files objects found in object streams under generation 0 -- so the object number is
/// what identifies one. A readable generation that simply is not the one referenced
/// (`3 99999 obj`) was lost the same way, and is covered here too.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn a_rebuilt_table_finds_an_object_whose_header_names_another_generation() {
    for generation in [
        // The generation the reference names, which always worked.
        "0",
        // One that reads as an integer but is not the one referenced.
        "99999",
        // And one no generation may be: 2^64, which is what the reported file carries. A
        // generation number is at most 65,535 (ISO 32000-2 §7.5.4).
        "18446744073709551616",
    ] {
        // No table and no `startxref`, so the objects are recovered by scanning the file.
        let pdf = format!(
            "%PDF-1.4\n\
             1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
             2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
             3 {generation} obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >> endobj\n\
             trailer << /Root 1 0 R >>\n\
             %%EOF\n"
        );
        let mut r = PageRenderer::new(Arc::new(pdf.into_bytes()), RenderConfig::default());
        let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
        assert!(page.error.is_none(), "generation {generation}: the page is found: {:?}", page.error);
        assert_eq!((page.width, page.height), (200, 100), "generation {generation}: and it is the page's own size");
    }

    // A stray number before a header (`42 3 0 obj`) is not a header, and must not cost the one
    // after it: the lenient read leaves the scan where it was when it fails (noted in review).
    let pdf = "%PDF-1.4\n\
               1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
               2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
               42 3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >> endobj\n\
               trailer << /Root 1 0 R >>\n\
               %%EOF\n";
    let mut r = PageRenderer::new(Arc::new(pdf.to_string().into_bytes()), RenderConfig::default());
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(page.error.is_none(), "the header after a stray number is found: {:?}", page.error);
    assert_eq!((page.width, page.height), (200, 100));
}

/// A one-page file: a 200 x 100 page, its offsets right.
fn one_page_file() -> Vec<u8> {
    one_page_file_with(false)
}

/// The same, and with `stale` a 999 x 999 copy of the page after it that the table does not
/// name: a file read through its table shows 200 x 100, one rebuilt from object headers 999 x 999.
fn one_page_file_with(stale: bool) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for body in
        ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >>"]
    {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", offsets.len()).as_bytes());
    }
    if stale {
        out.extend_from_slice(b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 999 999] >>\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

/// `base` with an incremental update appended: a new 300 x 150 first page whose content stream is
/// `padding` bytes long, and the page tree redefined to hold both pages. With `footer` the update
/// ends in its trailer, `startxref` and `%%EOF`; without, it stops after its cross-reference rows,
/// as a save cut short does.
fn with_update(base: &[u8], padding: usize, footer: bool) -> Vec<u8> {
    let prev = base
        .windows(9)
        .rposition(|w| w == b"startxref")
        .map(|p| String::from_utf8_lossy(&base[p + 9..]).split_whitespace().next().unwrap_or("").to_string())
        .unwrap();
    let mut out = base.to_vec();
    let mut offsets = vec![(4, out.len())];
    out.extend_from_slice(b"4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 150] /Contents 5 0 R >>\nendobj\n");
    offsets.push((5, out.len()));
    out.extend_from_slice(format!("5 0 obj\n<< /Length {padding} >>\nstream\n").as_bytes());
    out.extend(std::iter::repeat_n(b' ', padding));
    out.extend_from_slice(b"\nendstream\nendobj\n");
    offsets.push((2, out.len()));
    out.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [4 0 R 3 0 R] /Count 2 >>\nendobj\n");
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \n");
    for (num, o) in offsets {
        out.extend_from_slice(format!("{num} 1\n{o:010} 00000 n \n").as_bytes());
    }
    if footer {
        out.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    }
    out
}

/// What the renderer shows of `file` (page count and the first page's size) and what the
/// document model reads (the page tree's /Count), for comparing the two.
fn renderer_and_model_pages(file: Vec<u8>) -> ((usize, (u32, u32)), i64) {
    let bytes = Arc::new(file);
    let mut r = PageRenderer::new(bytes.clone(), RenderConfig::default());
    let count = r.page_count();
    let page = r.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(page.error.is_none(), "{:?}", page.error);
    let doc = craft_pdf::cos::Document::open(bytes).unwrap();
    let catalog = doc.get(doc.root().unwrap());
    let pages = doc.resolve(catalog.as_dict().unwrap().get(b"Pages").unwrap());
    let model = pages.as_dict().and_then(|d| d.int(b"Count")).unwrap();
    ((count, (page.width, page.height)), model)
}

/// The /MediaBox of the first page in the document model's page tree (its first /Kids entry).
fn model_first_media_box(file: &[u8]) -> Vec<f64> {
    let doc = craft_pdf::cos::Document::open(Arc::new(file.to_vec())).unwrap();
    let catalog = doc.get(doc.root().unwrap());
    let pages = doc.resolve(catalog.as_dict().unwrap().get(b"Pages").unwrap());
    let kid = doc.resolve(pages.as_dict().unwrap().get(b"Kids").unwrap().as_array().unwrap().first().unwrap());
    kid.as_dict().unwrap().get(b"MediaBox").unwrap().as_array().unwrap().iter().filter_map(|x| x.as_f64()).collect()
}

/// A cut-off update on `one_page_file` whose object headers are written `N G obj{after}<<` in place
/// of `N G obj\n<<`. Only the update is rewritten, so the base file's table stays at the offset
/// its `startxref` names and reading it raises no error that would rebuild the file anyway: the
/// update is found only if the header scan accepts what follows `obj`.
fn cut_off_update_with_headers(after: &str) -> Vec<u8> {
    let base = one_page_file();
    let mut file = with_update(&base, 5000, false);
    let update = String::from_utf8(file.split_off(base.len())).unwrap();
    assert_eq!(update.matches(" obj\n<<").count(), 3, "every updated header is rewritten");
    file.extend_from_slice(update.replace(" obj\n<<", &format!(" obj{after}<<")).as_bytes());
    file
}

#[cfg(target_os = "windows")]
mod gbk_glyphs;

/// The raw bytes hayro-syntax reads for object 4 of a file whose objects are `objects`.
fn hayro_stream_4(objects: &str) -> Vec<u8> {
    use hayro_syntax::object::{ObjectIdentifier, Stream};
    let pdf = format!(
        "%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 20] >> endobj\n\
         {objects}trailer << /Root 1 0 R >>\n%%EOF"
    );
    let parsed = hayro_syntax::Pdf::new(pdf.into_bytes()).unwrap();
    let stream = parsed.xref().get::<Stream<'_>>(ObjectIdentifier::new(4, 0)).expect("object 4 is a stream");
    stream.raw_data().to_vec()
}
