use super::{Appearance, Corner, Shadow, Stored};
use anyhow::{Context as _, Result, ensure};
use image::{
    ExtendedColorType, GrayImage, ImageEncoder as _, Luma, Rgba, RgbaImage, codecs::png::PngEncoder,
};

const MAX_PIXELS: u64 = 24_000_000;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const IHDR_END: usize = 33;
const APPEARANCE_CHUNK: &[u8; 4] = b"skAF";
const MAX_METADATA: usize = 64 * 1024;

pub(super) fn render(
    input: &[u8],
    state: &Stored,
    crop: [f32; 4],
) -> Result<(Vec<u8>, [u32; 4], Appearance)> {
    if state.legacy_preset.is_none() && state.appearance == Appearance::default() && has_ihdr(input)
    {
        // Bitmap adjustments already produced the file's pixels. Keep the full image available
        // for cropping and avoid decoding it again just to attach the original.
        return Ok((input.to_vec(), [0; 4], state.appearance));
    }
    let (width, height) =
        crate::render::image_size(input).context("The picture is not a readable bitmap.")?;
    check_size(width, height)?;
    let picture =
        crate::render::decode_pixmap(input).context("The picture could not be decoded.")?;
    ensure!(
        (u32::from(picture.width()), u32::from(picture.height())) == (width, height),
        "The picture dimensions changed while decoding."
    );
    let [left, top, visible_width, visible_height] = crate::layout::crop_window(crop);
    let axis = |size: u32, start: f64, span: f64| {
        let start_pixels = start * f64::from(size);
        let left = (start_pixels.floor() as u32).min(size - 1);
        let right = (start_pixels + span * f64::from(size)).ceil() as u32;
        (left, right.clamp(left + 1, size) - left)
    };
    let (x, w) = axis(width, left, visible_width);
    let (y, h) = axis(height, top, visible_height);
    let pixels = picture.data_as_u8_slice().as_chunks::<4>().0;
    let mut visible = Vec::new();
    let pixels = if (w, h) == (width, height) {
        pixels
    } else {
        visible.reserve_exact(w as usize * h as usize);
        for row in pixels
            .chunks_exact(width as usize)
            .skip(y as usize)
            .take(h as usize)
        {
            visible.extend_from_slice(&row[x as usize..(x + w) as usize]);
        }
        &visible
    };
    let mut appearance = state.appearance;
    let (styled, padding) = match state.legacy_preset.as_deref() {
        Some("rounded") => {
            appearance.radius = (w.min(h) as f32 * 0.12).round().clamp(1., 256.) as u16;
            paint(pixels, w, h, &appearance)?
        }
        Some(style) => paint_legacy_preset(pixels, w, h, style, &appearance)?,
        None => paint(pixels, w, h, &appearance)?,
    };
    let canvas = if (w, h) == (width, height) {
        styled
    } else {
        // Padding belongs around the crop, so a shadow never squeezes or stretches the photo.
        // The editable source is stored in the chunk. Transparent pixels beyond the styled crop
        // keep the original photo from bleeding into rounded corners when layout samples the edge.
        let full_width = width + padding[0] + padding[2];
        let full_height = height + padding[1] + padding[3];
        check_size(full_width, full_height)?;
        let mut canvas = RgbaImage::new(full_width, full_height);
        image::imageops::replace(&mut canvas, &styled, i64::from(x), i64::from(y));
        canvas
    };
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(
        canvas.as_raw(),
        canvas.width(),
        canvas.height(),
        ExtendedColorType::Rgba8,
    )?;
    Ok((png, padding, appearance))
}

fn paint_legacy_preset(
    pixels: &[[u8; 4]],
    w: u32,
    h: u32,
    style: &str,
    appearance: &Appearance,
) -> Result<(RgbaImage, [u32; 4])> {
    use skaf_docs_engine::cmd::objects::{frame, picture_style};
    let core = RgbaImage::from_fn(w, h, |x, y| {
        straight_pixel(pixels[(y * w + x) as usize], 1.)
    });
    let width = u32::from(appearance.border_width);
    let [r, g, b] = appearance.border_color;
    let border = (width != 0).then_some([r, g, b, 255]);
    let bitmap = picture_style(core.into(), style, border)?;
    let pad_axis = |total, core| {
        let extra = total - core;
        if style == "shadow" {
            [0, extra]
        } else {
            [extra / 2; 2]
        }
    };
    let [l, r] = pad_axis(bitmap.width(), w);
    let [t, b] = pad_axis(bitmap.height(), h);
    let bitmap = if let Some(color) = border {
        frame(bitmap, width, color)?
    } else {
        bitmap
    };
    Ok((bitmap.into_rgba8(), [l, t, r, b].map(|pad| pad + width)))
}

fn paint(
    pixels: &[[u8; 4]],
    width: u32,
    height: u32,
    settings: &Appearance,
) -> Result<(RgbaImage, [u32; 4])> {
    let [left, top, right, bottom] = padding(&settings.outer);
    let (canvas_width, canvas_height) = (width + left + right, height + top + bottom);
    check_size(canvas_width, canvas_height)?;
    let radius = f32::from(settings.radius).min(width.min(height) as f32 / 2.);
    let shape = Contour {
        width: width as f32,
        height: height as f32,
        radius,
        corner: &settings.corner,
    };
    let border = f32::from(settings.border_width);
    let has_shadow = |shadow: &Shadow| shadow.enabled && shadow.opacity != 0;
    let alpha = (has_shadow(&settings.inner) || has_shadow(&settings.outer)).then(|| {
        GrayImage::from_fn(width, height, |x, y| {
            let (coverage, stroke) = shape.coverages(x, y, border);
            let source = f32::from(pixels[(y * width + x) as usize][3]) * (coverage - stroke);
            Luma([(source + 255. * stroke).round() as u8])
        })
    });

    let mut canvas = if let Some(alpha) = &alpha
        && has_shadow(&settings.outer)
    {
        let shadow = shadow_mask(alpha, &settings.outer)?;
        RgbaImage::from_fn(canvas_width, canvas_height, |x, y| {
            tint(
                &settings.outer,
                f32::from(shadow.get_pixel(x, y).0[0]) / 255.,
            )
        })
    } else {
        RgbaImage::new(canvas_width, canvas_height)
    };
    let inner = alpha
        .as_ref()
        .filter(|_| has_shadow(&settings.inner))
        .map(|alpha| shadow_mask(alpha, &settings.inner))
        .transpose()?;
    let [inner_left, inner_top, ..] = padding(&settings.inner);
    for (y, row) in pixels.chunks_exact(width as usize).enumerate() {
        for (x, premultiplied) in row.iter().enumerate() {
            let (x, y) = (x as u32, y as u32);
            let (coverage, stroke) = shape.coverages(x, y, border);
            let mut pixel = straight_pixel(*premultiplied, coverage - stroke);
            if let Some(shadow) = &inner
                && pixel.0[3] != 0
            {
                let coverage =
                    1. - f32::from(shadow.get_pixel(x + inner_left, y + inner_top).0[0]) / 255.;
                let mix = coverage * f32::from(settings.inner.opacity.min(100)) / 100.;
                for (channel, tint) in pixel.0[..3].iter_mut().zip(settings.inner.color) {
                    *channel =
                        (f32::from(*channel) * (1. - mix) + f32::from(tint) * mix).round() as u8;
                }
            }
            if stroke > 0. {
                let fill = f32::from(pixel.0[3]);
                let stroke = stroke * 255.;
                let alpha = fill + stroke;
                for (channel, border) in pixel.0[..3].iter_mut().zip(settings.border_color) {
                    *channel = ((f32::from(*channel) * fill + f32::from(border) * stroke) / alpha)
                        .round() as u8;
                }
                pixel.0[3] = alpha.round() as u8;
            }
            let target = canvas.get_pixel_mut(x + left, y + top);
            if target.0[3] == 0 {
                *target = pixel;
            } else {
                image::Pixel::blend(target, &pixel);
            }
        }
    }
    Ok((canvas, [left, top, right, bottom]))
}

fn check_size(width: u32, height: u32) -> Result<()> {
    ensure!(
        width != 0 && height != 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "The picture is too large to render with these appearance settings."
    );
    Ok(())
}

struct Contour<'a> {
    width: f32,
    height: f32,
    radius: f32,
    corner: &'a Corner,
}

impl Contour<'_> {
    fn coverage(&self, x: f32, y: f32, inset: f32) -> f32 {
        let edge = x.min(self.width - x).min(y.min(self.height - y));
        let square = (0.5 + edge - inset).clamp(0., 1.);
        let radius = (self.radius - inset).max(0.);
        if square == 0. || radius == 0. {
            return square;
        }
        let dx = (radius + inset - x.min(self.width - x)).max(0.);
        let dy = (radius + inset - y.min(self.height - y)).max(0.);
        if dx == 0. || dy == 0. {
            return square;
        }
        let distance = match self.corner {
            Corner::Round => (dx * dx + dy * dy).sqrt(),
            Corner::Squircle => (dx.powi(4) + dy.powi(4)).sqrt().sqrt(),
        };
        (0.5 + radius - distance).clamp(0., square)
    }

    fn coverages(&self, x: u32, y: u32, border: f32) -> (f32, f32) {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let edge = x.min(self.width - x).min(y.min(self.height - y));
        if edge >= self.radius.max(border) {
            return (1., 0.);
        }
        let outer = self.coverage(x, y, 0.);
        let stroke = if border == 0. {
            0.
        } else {
            (outer - self.coverage(x, y, border)).max(0.)
        };
        (outer, stroke)
    }
}

fn straight_pixel([r, g, b, a]: [u8; 4], coverage: f32) -> Rgba<u8> {
    if a == 0 || coverage == 0. {
        return Rgba([0; 4]);
    }
    let alpha = if coverage == 1. {
        a
    } else {
        (f32::from(a) * coverage).round() as u8
    };
    if a == 255 {
        return Rgba([r, g, b, alpha]);
    }
    let straight =
        |channel| ((u32::from(channel) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
    Rgba([straight(r), straight(g), straight(b), alpha])
}

fn padding(shadow: &Shadow) -> [u32; 4] {
    if !shadow.enabled || shadow.opacity == 0 {
        return [0; 4];
    }
    let (x, y, blur) = (
        i32::from(shadow.x),
        i32::from(shadow.y),
        i32::from(shadow.blur),
    );
    [blur - x, blur - y, blur + x, blur + y].map(|value| value.max(0) as u32)
}

fn shadow_mask(alpha: &GrayImage, shadow: &Shadow) -> Result<GrayImage> {
    let [left, top, right, bottom] = padding(shadow);
    let (width, height) = (alpha.width() + left + right, alpha.height() + top + bottom);
    check_size(width, height)?;
    let x = left as i64 + i64::from(shadow.x);
    let y = top as i64 + i64::from(shadow.y);
    let mut mask = GrayImage::new(width, height);
    image::imageops::replace(&mut mask, alpha, x, y);
    if shadow.blur != 0 {
        mask = image::imageops::fast_blur(&mask, f32::from(shadow.blur) / 3.);
    }
    Ok(mask)
}

fn tint(shadow: &Shadow, coverage: f32) -> Rgba<u8> {
    let [r, g, b] = shadow.color;
    Rgba([
        r,
        g,
        b,
        (coverage * f32::from(shadow.opacity.min(100)) * 2.55).round() as u8,
    ])
}

fn has_ihdr(png: &[u8]) -> bool {
    png.starts_with(PNG_SIGNATURE)
        && png.get(8..16) == Some(b"\0\0\0\x0dIHDR")
        && png.len() >= IHDR_END
}

pub(super) fn embed(
    png: Vec<u8>,
    metadata: &[u8],
    source: &[u8],
    original: &[u8],
) -> Result<Vec<u8>> {
    embed_chunk(APPEARANCE_CHUNK, png, metadata, source, original)
}

pub(crate) fn embed_chunk(
    tag: &[u8; 4],
    png: Vec<u8>,
    metadata: &[u8],
    source: &[u8],
    original: &[u8],
) -> Result<Vec<u8>> {
    ensure!(has_ihdr(&png), "Appearance data requires a PNG image.");
    ensure!(
        !metadata.is_empty() && metadata.len() <= MAX_METADATA && !source.is_empty(),
        "Invalid picture appearance data."
    );
    let size = u32::try_from(4usize + metadata.len() + source.len() + original.len())
        .context("The picture appearance data is too large.")?;
    ensure!(
        size <= i32::MAX as u32,
        "The picture appearance data is too large."
    );
    let mut output = Vec::new();
    output.try_reserve_exact(png.len() + size as usize + 12)?;
    output.extend_from_slice(&png[..IHDR_END]);
    output.extend_from_slice(&size.to_be_bytes());
    output.extend_from_slice(tag);
    output.extend_from_slice(&(metadata.len() as u32).to_be_bytes());
    output.extend_from_slice(metadata);
    output.extend_from_slice(source);
    output.extend_from_slice(original);
    let crc = crc32fast::hash(&output[IHDR_END + 4..]);
    output.extend_from_slice(&crc.to_be_bytes());
    output.extend_from_slice(&png[IHDR_END..]);
    Ok(output)
}

pub(super) fn embedded(png: &[u8]) -> Option<(&[u8], &[u8])> {
    read_chunk(APPEARANCE_CHUNK, png)
}

pub(crate) fn read_chunk<'a>(tag: &[u8; 4], png: &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
    let (data, metadata, source) = application_chunk(tag, png)?;
    let end = IHDR_END + 8 + data.len();
    let stored = u32::from_be_bytes(png.get(end..end + 4)?.try_into().ok()?);
    (crc32fast::hash(&png[IHDR_END + 4..end]) == stored).then_some((metadata, source))
}

/// Check the rendered PNG independently of the private source chunk.
pub(crate) fn visible_crc(png: &[u8], metadata: &[u8], source: &[u8]) -> Option<u32> {
    let mut crc = crc32fast::Hasher::new();
    crc.update(png.get(..IHDR_END)?);
    crc.update(png.get(IHDR_END + 16 + metadata.len() + source.len()..)?);
    Some(crc.finalize())
}

/// Read panel settings without scanning the original bitmap embedded in the chunk.
pub(super) fn metadata(png: &[u8]) -> Option<&[u8]> {
    let (_, metadata, _) = application_chunk(APPEARANCE_CHUNK, png)?;
    Some(metadata)
}

fn application_chunk<'a>(tag: &[u8; 4], png: &'a [u8]) -> Option<(&'a [u8], &'a [u8], &'a [u8])> {
    if !has_ihdr(png) || png.get(IHDR_END + 4..IHDR_END + 8)? != tag {
        return None;
    }
    let length = u32::from_be_bytes(png.get(IHDR_END..IHDR_END + 4)?.try_into().ok()?);
    if length > i32::MAX as u32 {
        return None;
    }
    let end = IHDR_END + 8 + length as usize;
    let data = png.get(IHDR_END + 8..end)?;
    png.get(end..end + 4)?;
    let metadata_len = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let (metadata, source) = data.get(4..)?.split_at_checked(metadata_len)?;
    if metadata.is_empty() || metadata.len() > MAX_METADATA || source.is_empty() {
        return None;
    }
    Some((data, metadata, source))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_with_alpha(alpha: u8) -> Vec<u8> {
        let photo = RgbaImage::from_pixel(24, 24, Rgba([210, 180, 150, alpha]));
        let mut output = vec![];
        PngEncoder::new(&mut output)
            .write_image(photo.as_raw(), 24, 24, ExtendedColorType::Rgba8)
            .unwrap();
        output
    }

    #[test]
    fn application_chunk_preserves_the_visible_png() {
        let original = png_with_alpha(255);
        let saved = embed(original.clone(), b"{}", &original, &[]).unwrap();
        assert_eq!(embedded(&saved), Some((&b"{}"[..], original.as_slice())));
        assert_eq!(metadata(&saved), Some(&b"{}"[..]));
        let loaded = image::load_from_memory(&saved).unwrap().into_rgba8();
        assert_eq!(loaded.get_pixel(0, 0).0, [210, 180, 150, 255]);

        let mut corrupt = saved;
        corrupt[IHDR_END + 12] ^= 1;
        assert!(embedded(&corrupt).is_none());
        assert!(embedded(&corrupt[..IHDR_END + 10]).is_none());
        assert!(metadata(&corrupt[..IHDR_END + 10]).is_none());
    }

    #[test]
    fn renders_both_shadows_and_keeps_the_border_above_them() {
        let mut settings = Appearance {
            border_color: [16, 48, 160],
            border_width: 2,
            corner: Corner::Round,
            radius: 8,
            inner: Shadow {
                enabled: true,
                color: [0, 30, 0],
                opacity: 100,
                x: 0,
                y: 5,
                blur: 0,
            },
            outer: Shadow {
                enabled: true,
                color: [60, 20, 100],
                opacity: 100,
                x: 4,
                y: 0,
                blur: 0,
            },
        };
        let original = png_with_alpha(255);
        let (round, bounds, _) = render(
            &original,
            &Stored {
                appearance: settings,
                ..Stored::default()
            },
            [0.; 4],
        )
        .unwrap();
        assert_eq!(bounds, [0, 0, 4, 0]);
        let round = image::load_from_memory(&round).unwrap().into_rgba8();
        assert_eq!(round.dimensions(), (28, 24));
        assert_eq!(round.get_pixel(0, 0).0[3], 0);
        assert_eq!(round.get_pixel(12, 0).0, [16, 48, 160, 255]);
        assert_eq!(round.get_pixel(12, 3).0, [0, 30, 0, 255]);
        assert_eq!(round.get_pixel(26, 12).0, [60, 20, 100, 255]);
        assert_eq!(round.get_pixel(12, 12).0, [210, 180, 150, 255]);

        settings.corner = Corner::Squircle;
        let (squircle, bounds, _) = render(
            &original,
            &Stored {
                appearance: settings,
                ..Stored::default()
            },
            [0.; 4],
        )
        .unwrap();
        assert_eq!(bounds, [0, 0, 4, 0]);
        let squircle = image::load_from_memory(&squircle).unwrap().into_rgba8();
        assert!(squircle.get_pixel(2, 2).0[3] > round.get_pixel(2, 2).0[3]);

        settings.outer.blur = 6;
        let (blurred, bounds, _) = render(
            &original,
            &Stored {
                appearance: settings,
                ..Stored::default()
            },
            [0.; 4],
        )
        .unwrap();
        let blurred = image::load_from_memory(&blurred).unwrap().into_rgba8();
        assert_eq!(bounds, [2, 6, 10, 6]);
        assert!((1..255).contains(&blurred.get_pixel(30, 18).0[3]));

        settings.border_width = 0;
        settings.outer.enabled = false;
        let (translucent, bounds, _) = render(
            &png_with_alpha(64),
            &Stored {
                appearance: settings,
                ..Stored::default()
            },
            [0.; 4],
        )
        .unwrap();
        let translucent = image::load_from_memory(&translucent).unwrap().into_rgba8();
        assert_eq!(bounds, [0; 4]);
        assert_eq!(translucent.get_pixel(12, 12).0[3], 64);
    }
}
