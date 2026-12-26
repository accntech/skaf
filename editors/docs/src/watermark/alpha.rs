//! VML picture watermarks use the alpha channel of their image. Only the save
//! copy gets a translucent PNG. A private PNG chunk keeps the source editable.
use super::*;
use crate::{layout::display::Draw, picture_appearance::bitmap, render};
use anyhow::{Context, Result, ensure};
use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};
use std::{borrow::Cow, collections::BTreeMap};

const TAG: &[u8; 4] = b"skWM";

fn pictures(doc: &Document) -> Vec<(Pos, String, i32)> {
    let mut found = Vec::new();
    for id in referenced_headers(doc)
        .into_iter()
        .filter(|id| is_header(doc, *id))
    {
        let story = StoryRef::part(id);
        for path in doc.para_paths(story) {
            let Some(para) = doc.para(story, &path) else {
                continue;
            };
            for (off, object) in para.objects_with_offsets() {
                if let InlineObject::Image {
                    media, fx, float, ..
                } = object
                    && is_picture_watermark(object)
                    && float.wrap == Wrap::BehindText
                    && !float.hidden
                    && float.h_align == Some(FloatAlign::Center)
                    && float.v_align == Some(FloatAlign::Center)
                    && matches!(float.h_rel, Anchor::Page | Anchor::Margin)
                    && matches!(float.v_rel, Anchor::Page | Anchor::Margin)
                    && para
                        .props_of_char(off)
                        .link
                        .as_deref()
                        .is_none_or(|link| link.is_empty() || link.starts_with('#'))
                {
                    found.push((
                        Pos::new(story, path.clone(), off),
                        media.clone(),
                        fx.transparency,
                    ));
                }
            }
        }
    }
    found
}

fn replace(doc: &mut Document, pos: Pos, key: &str, amount: i32) {
    if let Ok(para) = doc.para_mut(pos.story, &pos.path)
        && let Some(InlineObject::Image { media, fx, .. }) = para.object_at_mut(pos.off)
    {
        key.clone_into(media);
        fx.transparency = amount;
        para.touch();
    }
}

pub(crate) fn prepare(mut doc: Cow<'_, Document>) -> Result<Cow<'_, Document>> {
    let mut cache = BTreeMap::new();
    for (pos, key, amount) in pictures(&doc) {
        if amount == 0 {
            continue;
        }
        let derived = match cache.entry((key, amount)) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let png = preview(&doc, &entry.key().0, amount)?;
                entry.insert(doc.to_mut().add_media(png, "png"))
            }
        };
        replace(doc.to_mut(), pos, derived, 0);
    }
    Ok(doc)
}

fn preview(doc: &Document, key: &str, amount: i32) -> Result<Vec<u8>> {
    let source = doc.media.get(key).context("Missing watermark picture")?;
    let mut rgba = if let Some((w, h, _)) = metafile_size(source) {
        // Render a vector once without its crop, rotation or washout. Those
        // remain editable properties of the Word shape.
        let mut item = Draw::Image {
            rect: Default::default(),
            media: key.to_owned(),
            crop: [0.; 4],
            link: None,
            alpha: 1.,
            alt: String::new(),
            fx: PicFx::default(),
            decorative: true,
        };
        let Draw::Image { rect, .. } = &mut item else {
            unreachable!()
        };
        rect.w = w;
        rect.h = h;
        let area = *rect;
        let scale = (4096. / w.max(h)).min(3.);
        let raster = render::render_items(doc, &[item], area, scale, &Default::default());
        image::RgbaImage::from_raw(raster.width(), raster.height(), raster.to_straight())
            .context("Unable to render watermark")?
    } else {
        let (w, h) = image_size(source).context("Cannot read watermark dimensions")?;
        ensure!(
            u64::from(w) * u64::from(h) <= 64_000_000,
            "Watermark is too large to apply transparency"
        );
        image::load_from_memory(source)?.into_rgba8()
    };
    let opacity = (100_000 - amount.clamp(0, 100_000)) as u32;
    for pixel in rgba.pixels_mut() {
        pixel[3] = ((u32::from(pixel[3]) * opacity + 50_000) / 100_000) as u8;
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
        ExtendedColorType::Rgba8,
    )?;
    let mut metadata = vec![1];
    metadata.extend(amount.to_be_bytes());
    metadata.extend(crc32fast::hash(&png).to_be_bytes());
    bitmap::embed_chunk(TAG, png, &metadata, source, &[])
}

fn original(bytes: &[u8]) -> Option<(&[u8], &'static str, i32)> {
    let (meta, source) = bitmap::read_chunk(TAG, bytes)?;
    if meta.len() != 9 || meta[0] != 1 || source.len() as u64 > FILE_LIMIT {
        return None;
    }
    let amount = i32::from_be_bytes(meta[1..5].try_into().ok()?);
    if !(1..=100_000).contains(&amount) {
        return None;
    }
    // An external editor may have replaced the pixels but retained metadata.
    if bitmap::visible_crc(bytes, meta, source)? != u32::from_be_bytes(meta[5..].try_into().ok()?) {
        return None;
    }
    let (_, ext) = image_info(source)?;
    Some((source, ext, amount))
}

pub(super) fn restore(doc: &mut Document) {
    let mut cache = BTreeMap::new();
    for (pos, key, amount) in pictures(doc) {
        if amount != 0 {
            continue;
        }
        let restored = cache.entry(key.clone()).or_insert_with(|| {
            let (source, ext, transparency) = original(doc.media.get(&key)?)?;
            let id = doc.add_media(source.to_vec(), ext);
            Some((id, transparency))
        });
        if let Some((id, transparency)) = restored {
            replace(doc, pos, id, *transparency);
        }
    }
}
