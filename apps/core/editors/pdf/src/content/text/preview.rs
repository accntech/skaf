use super::*;

pub(in crate::content) struct ParagraphResult {
    pub(in crate::content) edit: Edit,
    pub(super) prepared: PreparedParagraph,
    pub(in crate::content) after: PageAfterEdit,
    pub(in crate::content) bounds: Option<Rect>,
    pub(super) moved: Vec<usize>,
}

enum Validation {
    Unchanged,
    Checking {
        previous: Option<Box<ParagraphResult>>,
    },
    Ready(Box<ParagraphResult>),
    Overflow {
        result: Box<ParagraphResult>,
        error: String,
    },
    Failed {
        error: String,
        previous: Option<Box<ParagraphResult>>,
    },
}

impl Validation {
    fn into_previous(self) -> Option<Box<ParagraphResult>> {
        match self {
            Self::Unchanged => None,
            Self::Checking { previous } | Self::Failed { previous, .. } => previous,
            Self::Ready(result) | Self::Overflow { result, .. } => Some(result),
        }
    }
}

enum GlyphMapping {
    Awaiting,
    Mapped(String),
    GeometryChanged,
}

enum ParagraphPaint {
    Original {
        area: BoxFrame,
        text: Option<String>,
    },
    Raster {
        image: Arc<RenderImage>,
        area: BoxFrame,
        reflowed: bool,
        glyphs: GlyphMapping,
    },
}

pub(in crate::content) struct DraftPreview {
    paint: ParagraphPaint,
    validation: Validation,
}

impl DraftPreview {
    pub(super) fn original(area: BoxFrame, text: Option<String>) -> Self {
        Self {
            paint: ParagraphPaint::Original { area, text },
            validation: Validation::Unchanged,
        }
    }

    pub(in crate::content) fn checking(&self) -> bool {
        matches!(self.validation, Validation::Checking { .. })
    }

    pub(in crate::content) fn error(&self) -> Option<&String> {
        match &self.validation {
            Validation::Overflow { error, .. } | Validation::Failed { error, .. } => Some(error),
            _ => None,
        }
    }

    pub(in crate::content) fn ready(&self) -> bool {
        self.image().is_some() && matches!(self.validation, Validation::Ready(_))
    }

    pub(super) fn check(&mut self) {
        let previous =
            std::mem::replace(&mut self.validation, Validation::Unchanged).into_previous();
        self.validation = Validation::Checking { previous };
    }

    pub(in crate::content) fn fail(&mut self, error: String) {
        let previous =
            std::mem::replace(&mut self.validation, Validation::Unchanged).into_previous();
        self.validation = Validation::Failed { error, previous };
    }

    pub(super) fn resolve(&mut self, result: ParagraphResult, error: Option<String>) {
        let result = Box::new(result);
        self.validation = match error {
            Some(error) => Validation::Overflow { result, error },
            None => Validation::Ready(result),
        };
    }

    pub(in crate::content) fn result(&self) -> Option<&ParagraphResult> {
        match &self.validation {
            Validation::Ready(result) | Validation::Overflow { result, .. } => Some(result),
            _ => None,
        }
    }

    pub(in crate::content) fn take_ready(&mut self) -> Option<ParagraphResult> {
        if !self.ready() {
            return None;
        }
        match std::mem::replace(&mut self.validation, Validation::Unchanged) {
            Validation::Ready(result) => Some(*result),
            _ => None,
        }
    }

    pub(super) fn show_raster(&mut self, image: Arc<RenderImage>, area: BoxFrame, reflowed: bool) {
        self.paint = ParagraphPaint::Raster {
            image,
            area,
            reflowed,
            glyphs: GlyphMapping::Awaiting,
        };
    }

    pub(super) fn resolve_mapping(&mut self, mapping: Option<PaintedText<String>>) {
        if let ParagraphPaint::Raster { area, glyphs, .. } = &mut self.paint {
            *glyphs = if let Some(mapping) = mapping {
                *area = mapping.area;
                GlyphMapping::Mapped(mapping.value)
            } else {
                GlyphMapping::GeometryChanged
            };
        }
    }

    pub(in crate::content) fn image(&self) -> Option<&Arc<RenderImage>> {
        match &self.paint {
            ParagraphPaint::Raster { image, .. } => Some(image),
            ParagraphPaint::Original { .. } => None,
        }
    }

    pub(super) fn area(&self) -> BoxFrame {
        match self.paint {
            ParagraphPaint::Original { area, .. } | ParagraphPaint::Raster { area, .. } => area,
        }
    }

    pub(super) fn reflowed(&self) -> bool {
        matches!(self.paint, ParagraphPaint::Raster { reflowed: true, .. })
    }

    pub(super) fn painted_text(&self) -> Option<PaintedText<&str>> {
        let value = match &self.paint {
            ParagraphPaint::Original { text, .. } => text.as_deref()?,
            ParagraphPaint::Raster {
                glyphs: GlyphMapping::Mapped(text),
                ..
            } => text,
            ParagraphPaint::Raster { .. } => return None,
        };
        Some(PaintedText {
            value,
            area: self.area(),
        })
    }

    pub(in crate::content) fn moved(&self) -> &[usize] {
        let last = match &self.validation {
            Validation::Checking { previous } | Validation::Failed { previous, .. } => {
                previous.as_deref()
            }
            _ => self.result(),
        };
        last.map_or(&[], |result| &result.moved)
    }
}

#[cfg(test)]
mod tests {
    use super::{BoxFrame, DraftPreview, PaintedText, raster};

    #[test]
    fn new_paragraph_pixels_hide_the_old_glyph_mapping_until_it_resolves() {
        let area = BoxFrame::from_rect([0., 0., 10., 10.]);
        let mut preview = DraftPreview::original(area, Some("original".into()));
        preview.check();
        assert_eq!(preview.painted_text().unwrap().value, "original");

        preview.show_raster(raster(1, 1, vec![255; 4]).unwrap(), area, true);
        assert!(preview.reflowed());
        assert!(preview.painted_text().is_none());
        assert!(preview.checking());

        preview.resolve_mapping(None);
        assert!(preview.painted_text().is_none());

        preview.show_raster(raster(1, 1, vec![255; 4]).unwrap(), area, false);
        preview.resolve_mapping(Some(PaintedText {
            value: "edited".into(),
            area,
        }));
        assert_eq!(preview.painted_text().unwrap().value, "edited");
        assert!(!preview.reflowed());
    }
}
