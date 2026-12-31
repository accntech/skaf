//! Read-only DeckCraft previews. Editing and saving stay with Skaf's package editor.

use std::panic::{AssertUnwindSafe, catch_unwind};

use deckcraft_engine::{model::Presentation, pdf, render};

use crate::MAX_PACKAGE_BYTES;

const MAX_PREVIEW_SIDE: u32 = 4096;

#[derive(Debug, thiserror::Error)]
pub enum DeckCraftPreviewError {
    #[error("The presentation exceeds the preview input limit.")]
    InputTooLarge,
    #[error("DeckCraft could not open the PowerPoint presentation: {0}")]
    Import(#[from] deckcraft_pptx::PptxError),
    #[error("DeckCraft could not read the presentation.")]
    Open,
    #[error("DeckCraft skipped {0} slide(s). The original slide order cannot be previewed.")]
    MissingSlides(usize),
    #[error("No slide at index {0}.")]
    SlideIndex(usize),
    #[error("The slide and preview must have positive dimensions.")]
    Dimensions,
    #[error("DeckCraft could not render the selected slide.")]
    Render,
    #[error("DeckCraft could not export the presentation: {0}")]
    Pdf(#[from] pdf::PdfError),
}

/// An imported PowerPoint snapshot, reusable across multiple preview requests.
pub struct DeckCraftPreview {
    deck: Presentation,
}

impl DeckCraftPreview {
    /// Import the slide model without touching the original package.
    pub fn open(bytes: &[u8]) -> Result<Self, DeckCraftPreviewError> {
        if bytes.len() > MAX_PACKAGE_BYTES {
            return Err(DeckCraftPreviewError::InputTooLarge);
        }
        let (deck, missing) = catch_unwind(|| deckcraft_pptx::import_checked(bytes))
            .map_err(|_| DeckCraftPreviewError::Open)??;
        if !missing.is_empty() {
            return Err(DeckCraftPreviewError::MissingSlides(missing.len()));
        }
        Ok(Self { deck })
    }

    pub fn slide_count(&self) -> usize {
        self.deck.slides.len()
    }

    /// Export visible slides at their presentation size, one slide per page.
    pub fn export_pdf(&self, title: String) -> Result<Vec<u8>, DeckCraftPreviewError> {
        Ok(pdf::export(
            &self.deck,
            &pdf::PdfOptions {
                title: Some(title),
                ..Default::default()
            },
        )?)
    }

    /// Render a zero-based slide at its aspect ratio. The returned PNG fits
    /// the requested bounds, with an additional 4096-pixel cap per side.
    pub fn render_png(
        &self,
        slide: usize,
        max_width: u32,
        max_height: u32,
    ) -> Result<Vec<u8>, DeckCraftPreviewError> {
        if slide >= self.slide_count() {
            return Err(DeckCraftPreviewError::SlideIndex(slide));
        }
        let width = self.deck.slide_size.width;
        let height = self.deck.slide_size.height;
        if max_width == 0
            || max_height == 0
            || !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
        {
            return Err(DeckCraftPreviewError::Dimensions);
        }
        let max_width = max_width.min(MAX_PREVIEW_SIDE);
        let max_height = max_height.min(MAX_PREVIEW_SIDE);
        let scale = (f64::from(max_width) / width).min(f64::from(max_height) / height);
        if !scale.is_finite() || scale <= 0.0 {
            return Err(DeckCraftPreviewError::Dimensions);
        }
        let size = (
            ((width * scale).round() as u32).clamp(1, max_width),
            ((height * scale).round() as u32).clamp(1, max_height),
        );
        let options = render::RenderOpts {
            scale,
            size: Some(size),
            ..Default::default()
        };
        catch_unwind(AssertUnwindSafe(|| {
            // The renderer reports a panic through this counter and returns a
            // blank fallback. Let Skaf use its own fallback in that case.
            let panics = render::panics_caught();
            let image = render::render_slide(&self.deck, slide, &options);
            if render::panics_caught() != panics || (image.width, image.height) != size {
                return Err(DeckCraftPreviewError::Render);
            }
            let png = image.to_png();
            if png.is_empty() {
                return Err(DeckCraftPreviewError::Render);
            }
            Ok(png)
        }))
        .map_err(|_| DeckCraftPreviewError::Render)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_existing_powerpoint_within_requested_bounds()
    -> Result<(), Box<dyn std::error::Error>> {
        let bytes = crate::new_presentation()?;
        let preview = DeckCraftPreview::open(&bytes)?;
        assert_eq!(preview.slide_count(), 1);
        let png = preview.render_png(0, 320, 250)?;
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(png.get(16..20), Some(320_u32.to_be_bytes().as_slice()));
        assert_eq!(png.get(20..24), Some(180_u32.to_be_bytes().as_slice()));
        assert!(matches!(
            preview.render_png(1, 320, 250),
            Err(DeckCraftPreviewError::SlideIndex(1))
        ));
        assert!(matches!(
            preview.render_png(0, 0, 250),
            Err(DeckCraftPreviewError::Dimensions)
        ));
        assert!(preview.export_pdf("Review".into())?.starts_with(b"%PDF-"));
        let mut editor = crate::PresentationEditor::open(&bytes)?;
        editor.execute(crate::SlideCommand::SetHidden {
            slide: 0,
            hidden: true,
        })?;
        let hidden = DeckCraftPreview::open(&editor.save_bytes()?)?;
        assert!(matches!(
            hidden.export_pdf("Review".into()),
            Err(DeckCraftPreviewError::Pdf(pdf::PdfError::NoPages))
        ));
        Ok(())
    }
}
