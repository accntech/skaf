use crate::{automation::document::assembly::Part, pdf};
use hayro::{RenderCache, hayro_syntax::Pdf};
use image::{DynamicImage, ImageFormat, RgbaImage, codecs::jpeg::JpegEncoder};
use lopdf::Document;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    Png,
    Jpeg,
    Tiff,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub(crate) doc: usize,
    pub(crate) folder: PathBuf,
    dpi: Option<f32>,
    pages: Option<Vec<u32>>,
    quality: Option<u8>,
    #[serde(default)]
    format: Format,
}

pub(crate) fn schema() -> Value {
    let positive = json!({"type":"integer","minimum":1});
    json!({"doc":positive,"folder":{"type":"string"},"pages":{"type":"array","minItems":1,"items":positive},
        "quality":{"type":"integer","minimum":1,"maximum":100},"dpi":{"type":"number","minimum":18,"maximum":1200},
        "format":{"type":"string","enum":["png","jpeg","tiff"]}})
}

impl Request {
    pub(crate) fn render(
        &self,
        doc: &Document,
        name: &str,
    ) -> Result<(Vec<Part>, Vec<usize>), String> {
        let dpi = self.dpi.unwrap_or(150.);
        let quality = self.quality.unwrap_or(85);
        if !(18.0..=1200.0).contains(&dpi) || !(1..=100).contains(&quality) {
            return Err("doc_export_images: invalid DPI or quality".into());
        }
        let stem = Path::new(name)
            .file_stem()
            .and_then(|v| v.to_str())
            .unwrap_or("Document");
        let ext = match self.format {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Tiff => "tif",
        };
        let mut snapshot = Vec::new();
        doc.clone()
            .save_to(&mut snapshot)
            .map_err(|e| e.to_string())?;
        let renderer = Pdf::new(Arc::new(snapshot)).map_err(|e| format!("render: {e:?}"))?;
        let count = renderer.pages().len() as u32;
        let selected = self.pages.clone().unwrap_or_else(|| (1..=count).collect());
        if selected.is_empty()
            || selected.len() > 10_000
            || selected.iter().any(|n| *n == 0 || *n > count)
        {
            return Err("doc_export_images needs between 1 and 10000 valid page numbers".into());
        }
        let cache = RenderCache::new();
        let mut parts = Vec::new();
        let mut indices = BTreeMap::new();
        let mut order = Vec::new();
        let mut remaining = 128 * 1024 * 1024usize;
        for number in selected {
            if let Some(index) = indices.get(&number) {
                order.push(*index);
                continue;
            }
            let page = renderer
                .pages()
                .get(number as usize - 1)
                .ok_or("missing page")?;
            let pixels = pdf::rasterize(page, dpi, &cache)?;
            let rgba = RgbaImage::from_raw(
                pixels.width().into(),
                pixels.height().into(),
                pixels.data_as_u8_slice().to_vec(),
            )
            .ok_or("invalid raster dimensions")?;
            let image = DynamicImage::ImageRgba8(rgba);
            let mut output = Cursor::new(Vec::new());
            match self.format {
                Format::Png => image.write_to(&mut output, ImageFormat::Png),
                Format::Tiff => image.write_to(&mut output, ImageFormat::Tiff),
                Format::Jpeg => JpegEncoder::new_with_quality(&mut output, quality)
                    .encode_image(&image.into_rgb8()),
            }
            .map_err(|e| e.to_string())?;
            let bytes = output.into_inner();
            remaining = remaining
                .checked_sub(bytes.len())
                .ok_or("export exceeds the session file budget")?;
            indices.insert(number, parts.len());
            order.push(parts.len());
            parts.push(Part {
                path: self.folder.join(format!("{stem}_page_{number}.{ext}")),
                bytes,
                metadata: Value::Null,
            });
        }
        Ok((parts, order))
    }
}
