pub(crate) mod assembly;
pub(crate) mod audit;
pub(crate) mod batch;
mod summary;

pub(crate) use summary::Summary;

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::page::Page;
use hayro::vello_cpu::Pixmap;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{RenderCache, RenderSettings};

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

pub(crate) fn read_document(input: &str) -> Result<(Vec<u8>, lopdf::Document), String> {
    let explain = |error: &dyn std::fmt::Display| format!("{input}: {error}");
    let metadata = fs::metadata(input).map_err(|error| explain(&error))?;
    if !metadata.is_file() || metadata.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "{input}: expected a regular PDF file of at most 512 MiB"
        ));
    }
    let file = File::open(input).map_err(|error| explain(&error))?;
    let mut bytes = Vec::new();
    file.take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| explain(&error))?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(format!("{input}: input exceeds 512 MiB"));
    }
    let document = parse_unencrypted(&bytes, input)?;
    Ok((bytes, document))
}

pub(crate) fn parse_unencrypted(bytes: &[u8], input: &str) -> Result<lopdf::Document, String> {
    let document = lopdf::Document::load_mem(bytes).map_err(|error| format!("{input}: {error}"))?;
    if document.is_encrypted() || document.was_encrypted() {
        return Err(format!(
            "{input}: encrypted PDFs are unsupported by this feasibility build"
        ));
    }
    Ok(document)
}
