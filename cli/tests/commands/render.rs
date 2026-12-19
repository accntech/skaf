use crate::support::{FixtureDirectory, describe, invoke, one_page_pdf, successful_stdout};

#[test]
fn backend_extracts_original_text_from_a_relative_pdf_path() {
    let directory = FixtureDirectory::new();
    std::fs::write(directory.path().join("sample.pdf"), one_page_pdf()).unwrap();

    let output = invoke(&["text", "sample.pdf", "--page", "1"], Some(&directory));
    let text = successful_stdout(&output);
    assert_eq!(
        text.trim_end(),
        "Independent sample",
        "{}",
        describe(&output)
    );
}

#[test]
fn backend_renders_a_png_at_the_requested_dpi() {
    let directory = FixtureDirectory::new();
    let input_path = directory.path().join("sample.pdf");
    let input = one_page_pdf();
    std::fs::write(&input_path, &input).unwrap();

    let output = invoke(
        &[
            "render",
            "sample.pdf",
            "--page",
            "1",
            "--dpi",
            "72",
            "--out",
            "sample.png",
        ],
        Some(&directory),
    );
    assert!(output.status.success(), "{}", describe(&output));
    assert!(output.stdout.is_empty(), "{}", describe(&output));
    let status = std::str::from_utf8(&output.stderr).unwrap();
    assert!(status.contains("72 dpi"), "{}", describe(&output));
    let png = std::fs::read(directory.path().join("sample.png")).unwrap();
    assert!(
        png.starts_with(b"\x89PNG\r\n\x1a\n"),
        "invalid PNG signature"
    );
    assert_eq!(png.get(12..16), Some(b"IHDR".as_slice()));
    let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
    assert_eq!((width, height), (180, 72));
    assert_eq!(std::fs::read(input_path).unwrap(), input);
}
