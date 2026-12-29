pub(crate) mod assembly;
pub(crate) mod audit;
pub(crate) mod batch;
mod selection;
mod summary;

pub(crate) use summary::Summary;

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::Path;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::page::Page;
use hayro::vello_cpu::Pixmap;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{RenderCache, RenderSettings};
use lopdf::{Document, LoadOptions};

use crate::automation::protection::{self, Opened, ReaderOperation};

const MAX_INPUT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RENDER_PIXELS: u64 = 16_000_000;

pub(crate) fn same_output(input: &Path, output: &Path) -> Result<bool, String> {
    if input == output {
        return Ok(true);
    }
    for path in [input, output] {
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
    same_file::is_same_file(input, output).map_err(|error| {
        format!(
            "cannot compare {} and {}: {error}",
            input.display(),
            output.display()
        )
    })
}

pub(crate) fn rasterize<'pdf>(
    page: &'pdf Page<'pdf>,
    dpi: f32,
    cache: &RenderCache<'pdf>,
) -> Result<Pixmap, String> {
    let scale = dpi / 72.0;
    let (width, height) = page.render_dimensions();
    let width = pixel_side(width * scale)?;
    let height = pixel_side(height * scale)?;
    if u64::from(width) * u64::from(height) > MAX_RENDER_PIXELS {
        return Err(format!(
            "render: the page exceeds the {MAX_RENDER_PIXELS}-pixel limit"
        ));
    }
    let settings = RenderSettings {
        x_scale: scale,
        y_scale: scale,
        width: Some(width),
        height: Some(height),
        bg_color: WHITE,
    };
    Ok(hayro::render(
        page,
        cache,
        &InterpreterSettings::default(),
        &settings,
    ))
}

fn pixel_side(size: f32) -> Result<u16, String> {
    let size = size.ceil();
    if !(1.0..=f32::from(u16::MAX)).contains(&size) {
        return Err("render: page dimensions exceed the feasibility build's limits".to_owned());
    }
    Ok(size as u16)
}

pub(crate) struct OpenPdf {
    pub bytes: Vec<u8>,
    pub document: Document,
    pub protection: Option<Opened>,
}

impl OpenPdf {
    pub fn require(&self, operation: ReaderOperation) -> Result<(), String> {
        if let Some(protection) = &self.protection {
            protection.require(operation)?;
        }
        Ok(())
    }
}

fn read_regular_file(input: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let explain = |error: &std::io::Error| format!("{}: {error}", input.display());
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(input).map_err(|error| explain(&error))?;
    let metadata = file.metadata().map_err(|error| explain(&error))?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(format!(
            "{}: expected a regular file of at most {limit} bytes",
            input.display()
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| explain(&error))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{}: input exceeds {limit} bytes", input.display()));
    }
    Ok(bytes)
}

pub(crate) fn read_document(input: &str) -> Result<(Vec<u8>, Document), String> {
    let bytes = read_regular_file(Path::new(input), MAX_INPUT_BYTES)?;
    let document = parse_unencrypted(&bytes, input)?;
    Ok((bytes, document))
}

pub(crate) fn open_pdf(input: &str, password: Option<&str>) -> Result<OpenPdf, String> {
    let bytes = read_regular_file(Path::new(input), MAX_INPUT_BYTES)?;
    let options = password.map_or_else(LoadOptions::default, LoadOptions::with_password);
    let document =
        Document::load_mem_with_options(&bytes, options).map_err(|error| match error {
            lopdf::Error::InvalidPassword => format!("{input}: the PDF password is incorrect"),
            error => format!("{input}: {error}"),
        })?;
    if document.is_encrypted() {
        return Err(format!("{input}: this PDF requires --password"));
    }
    let protection = protection::opened(&document, password)?;
    if document.was_encrypted() && protection.is_none() {
        return Err(format!("{input}: missing PDF security information"));
    }
    Ok(OpenPdf {
        bytes,
        document,
        protection,
    })
}

pub(crate) fn parse_unencrypted(bytes: &[u8], input: &str) -> Result<Document, String> {
    let document = Document::load_mem(bytes).map_err(|error| format!("{input}: {error}"))?;
    if document.is_encrypted() || document.was_encrypted() {
        return Err(format!(
            "{input}: encrypted PDFs are unsupported by this feasibility build"
        ));
    }
    Ok(document)
}
