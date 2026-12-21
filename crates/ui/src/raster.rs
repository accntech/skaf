use anyhow::{Context, Result};
use gpui::RenderImage;
use std::sync::Arc;

/// GPUI expects BGRA. Swap channels in the owned buffer before handing it off.
pub fn raster(width: u32, height: u32, mut rgba: Vec<u8>) -> Result<Arc<RenderImage>> {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    raster_bgra(width, height, rgba)
}

/// Wrap the renderer's display buffer without a copy or a second channel swap.
pub fn raster_bgra(width: u32, height: u32, bgra: Vec<u8>) -> Result<Arc<RenderImage>> {
    let image = image::RgbaImage::from_raw(width, height, bgra)
        .context("The preview image could not be displayed.")?;
    Ok(Arc::new(RenderImage::new([image::Frame::new(image)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_red_and_blue_and_preserves_alpha() {
        let image = raster(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!(image.as_bytes(0).unwrap(), &[3, 2, 1, 4, 7, 6, 5, 8]);
        assert!(raster(2, 1, vec![0; 7]).is_err());
    }
}
