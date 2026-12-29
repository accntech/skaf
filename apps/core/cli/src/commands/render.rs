use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use hayro::RenderCache;
use hayro::hayro_syntax::Pdf;
use image::{DynamicImage, ImageFormat, RgbaImage};

use crate::automation::protection::ReaderOperation;
use crate::pdf::{open_pdf, rasterize, same_output};
use crate::{Error, print_line};

pub(super) fn text(args: &[String]) -> Result<(), Error> {
    let options = parse_options("text", args, false)?;
    let pdf = open_pdf(options.input, options.password)?;
    pdf.require(ReaderOperation::Copy)?;
    let document = pdf.document;
    let pages = document.get_pages();
    let selected = match options.page {
        Some(page) if pages.contains_key(&page) => vec![page],
        Some(page) => return Err(format!("text: page {page} does not exist").into()),
        None => pages.keys().copied().collect(),
    };
    if selected.is_empty() {
        return Err(String::from("text: the PDF contains no pages").into());
    }
    for (index, page) in selected.into_iter().enumerate() {
        let content = document
            .extract_text(&[page])
            .map_err(|error| format!("text: page {page}: {error}"))?;
        if index > 0 {
            print_line(format_args!("\u{c}"))?;
        }
        print_line(format_args!("{}", content.trim_end_matches('\n')))?;
    }
    Ok(())
}

pub(super) fn render(args: &[String]) -> Result<(), Error> {
    let started = Instant::now();
    let options = parse_options("render", args, true)?;
    let page_number = options
        .page
        .ok_or("render: --page is required".to_owned())?;
    let output = Path::new(
        options
            .output
            .ok_or("render: --out is required".to_owned())?,
    );
    let input = Path::new(options.input);
    if same_output(input, output)? {
        return Err("render: output would replace the input PDF"
            .to_owned()
            .into());
    }
    let format = match output
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some(ImageFormat::Png),
        Some("jpg" | "jpeg") => Some(ImageFormat::Jpeg),
        Some("tif" | "tiff") => Some(ImageFormat::Tiff),
        Some("pam") => None,
        _ => {
            return Err("render: expected a PNG, JPEG, TIFF, or PAM output path"
                .to_owned()
                .into());
        }
    };
    let mut opened = open_pdf(options.input, options.password)?;
    opened.require(ReaderOperation::Copy)?;
    let bytes = if opened.protection.is_some() {
        drop(opened.bytes);
        crate::automation::document::assembly::encode(&mut opened.document)
            .map_err(|error| format!("render: {error}"))?
    } else {
        opened.bytes
    };
    drop(opened.document);
    let pdf = Pdf::new(Arc::new(bytes)).map_err(|error| format!("render: {error:?}"))?;
    let page = pdf
        .pages()
        .get(page_number as usize - 1)
        .ok_or_else(|| format!("render: page {page_number} does not exist"))?;
    let pixels = rasterize(page, options.dpi, &RenderCache::new())?;
    let (width, height) = (pixels.width(), pixels.height());
    let directory = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let write_failed = |error: &dyn std::fmt::Display| format!("{}: {error}", output.display());
    let mut file =
        tempfile::NamedTempFile::new_in(directory).map_err(|error| write_failed(&error))?;
    {
        let mut writer = BufWriter::new(file.as_file_mut());
        let rgba = pixels.data_as_u8_slice();
        if let Some(format) = format {
            let bitmap = RgbaImage::from_raw(u32::from(width), u32::from(height), rgba.to_vec())
                .ok_or_else(|| "render: unexpected pixel buffer size".to_owned())?;
            let mut image = DynamicImage::ImageRgba8(bitmap);
            if format == ImageFormat::Jpeg {
                image = DynamicImage::ImageRgb8(image.into_rgb8());
            }
            image
                .write_to(&mut writer, format)
                .map_err(|error| write_failed(&error))?;
        } else {
            write!(writer, "P7\nWIDTH {width}\nHEIGHT {height}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n")
                .and_then(|()| writer.write_all(rgba))
                .map_err(|error| write_failed(&error))?;
        }
        writer.flush().map_err(|error| write_failed(&error))?;
    }
    file.persist(output).map_err(|error| write_failed(&error))?;
    let _ = writeln!(
        std::io::stderr().lock(),
        "rendered page {page_number} at {} dpi: {width}×{height} px in {} ms",
        options.dpi,
        started.elapsed().as_millis()
    );
    Ok(())
}

struct Options<'a> {
    input: &'a str,
    page: Option<u32>,
    dpi: f32,
    output: Option<&'a str>,
    password: Option<&'a str>,
}

fn parse_options<'a>(
    command: &str,
    args: &'a [String],
    rendering: bool,
) -> Result<Options<'a>, String> {
    let mut input = None;
    let mut page = None;
    let mut dpi = None;
    let mut output = None;
    let mut password = None;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if matches!(arg, "--page" | "--password") || rendering && matches!(arg, "--dpi" | "--out") {
            let value = args
                .next()
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| format!("{command}: {arg} requires a value"))?;
            match arg {
                "--page" => {
                    let number =
                        value
                            .parse()
                            .ok()
                            .filter(|number| *number > 0)
                            .ok_or_else(|| {
                                format!("{command}: --page requires a positive page number")
                            })?;
                    page.get_or_insert(number);
                }
                "--dpi" => {
                    let value = value
                        .parse::<f32>()
                        .ok()
                        .filter(|value| value.is_finite() && *value > 0.0)
                        .ok_or_else(|| {
                            format!("{command}: --dpi requires a positive finite number")
                        })?;
                    dpi.get_or_insert(value);
                }
                "--out" => {
                    output.get_or_insert(value);
                }
                "--password" => {
                    password.get_or_insert(value);
                }
                _ => {}
            }
        } else if arg.starts_with('-') {
            return Err(format!("{command}: unknown option '{arg}'"));
        } else if input.replace(arg).is_some() {
            return Err(format!("{command}: expected a single input PDF"));
        }
    }
    Ok(Options {
        input: input.ok_or_else(|| format!("{command}: missing input PDF"))?,
        page,
        dpi: dpi.unwrap_or(96.0),
        output,
        password,
    })
}
