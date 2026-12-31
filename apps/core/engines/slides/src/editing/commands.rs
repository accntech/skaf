use std::sync::Arc;

use super::PresentationEditor;
use crate::{Error, Geometry, PictureFormat, ShapeBounds, TextStyle, deck};

/// A document edit shared by the desktop and automation. Slide and paragraph indices are zero-based.
#[derive(Clone, Debug)]
pub enum SlideCommand {
    Add {
        after: usize,
        layout: Option<String>,
    },
    ApplyLayout {
        slide: usize,
        layout: String,
    },
    Duplicate {
        slide: usize,
    },
    Delete {
        slide: usize,
    },
    Move {
        from: usize,
        to: usize,
    },
    SetNotes {
        slide: usize,
        text: String,
    },
    SetHidden {
        slide: usize,
        hidden: bool,
    },
    SetParagraph {
        slide: usize,
        paragraph: usize,
        text: String,
    },
    InsertTextBox {
        slide: usize,
        bounds: ShapeBounds,
        text: String,
    },
    SetInsertedText {
        slide: usize,
        shape: u32,
        text: String,
    },
    SetBounds {
        slide: usize,
        shape: u32,
        bounds: ShapeBounds,
    },
    InsertShape {
        slide: usize,
        bounds: ShapeBounds,
        geometry: Geometry,
    },
    InsertPicture {
        slide: usize,
        bounds: ShapeBounds,
        format: PictureFormat,
        data: Arc<[u8]>,
    },
    MoveLayer {
        slide: usize,
        shape: u32,
        forward: bool,
    },
    SetTextStyle {
        slide: usize,
        shape: u32,
        style: TextStyle,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlideCommandResult {
    pub slide: usize,
    pub shape: Option<u32>,
}

impl PresentationEditor<'_> {
    /// Apply a document command to this session. Deck edits first incorporate staged slide edits.
    pub fn execute(&mut self, command: SlideCommand) -> Result<SlideCommandResult, Error> {
        let (slide, shape) = match command {
            SlideCommand::Add { after, layout } => {
                self.change_deck(|bytes| deck::add_slide(bytes, after, layout.as_deref()))?;
                (after + 1, None)
            }
            SlideCommand::ApplyLayout { slide, layout } => {
                self.change_deck(|bytes| deck::apply_slide_layout(bytes, slide, &layout))?;
                (slide, None)
            }
            SlideCommand::Duplicate { slide } => {
                self.change_deck(|bytes| deck::duplicate_slide(bytes, slide))?;
                (slide + 1, None)
            }
            SlideCommand::Delete { slide } => {
                self.change_deck(|bytes| deck::delete_slide(bytes, slide))?;
                (slide.min(self.presentation().slides().len() - 1), None)
            }
            SlideCommand::Move { from, to } => {
                self.change_deck(|bytes| deck::move_slide(bytes, from, to))?;
                (to, None)
            }
            SlideCommand::SetNotes { slide, text } => {
                self.change_deck(|bytes| deck::set_speaker_notes(bytes, slide, &text))?;
                (slide, None)
            }
            SlideCommand::SetHidden { slide, hidden } => {
                self.set_hidden(slide, hidden)?;
                (slide, None)
            }
            SlideCommand::SetParagraph {
                slide,
                paragraph,
                text,
            } => {
                self.set_paragraph(slide, paragraph, &text)?;
                (slide, None)
            }
            SlideCommand::InsertTextBox {
                slide,
                bounds,
                text,
            } => (slide, Some(self.insert_text_box(slide, bounds, &text)?)),
            SlideCommand::SetInsertedText { slide, shape, text } => {
                self.set_inserted_text(slide, shape, &text)?;
                (slide, Some(shape))
            }
            SlideCommand::SetBounds {
                slide,
                shape,
                bounds,
            } => {
                self.set_shape_bounds(slide, shape, bounds)?;
                (slide, Some(shape))
            }
            SlideCommand::InsertShape {
                slide,
                bounds,
                geometry,
            } => (slide, Some(self.insert_shape(slide, bounds, geometry)?)),
            SlideCommand::InsertPicture {
                slide,
                bounds,
                format,
                data,
            } => (
                slide,
                Some(self.insert_picture(slide, bounds, format, data)?),
            ),
            SlideCommand::MoveLayer {
                slide,
                shape,
                forward,
            } => {
                self.move_layer(slide, shape, forward)?;
                (slide, Some(shape))
            }
            SlideCommand::SetTextStyle {
                slide,
                shape,
                style,
            } => {
                self.set_text_style(slide, shape, style)?;
                (slide, Some(shape))
            }
        };
        Ok(SlideCommandResult { slide, shape })
    }

    fn change_deck(
        &mut self,
        edit: impl FnOnce(&[u8]) -> Result<Vec<u8>, Error>,
    ) -> Result<(), Error> {
        let bytes = if self.slides.is_empty() {
            edit(self.base_bytes())?
        } else {
            edit(&self.save_bytes()?)?
        };
        *self = Self::from_source(super::Source::Shared(bytes.into()))?;
        Ok(())
    }

    /// Package on which pending slide edits are based.
    pub fn base_bytes(&self) -> &[u8] {
        self.source.as_ref()
    }

    /// Materialize the session for recovery and refresh the inspected presentation.
    pub fn checkpoint(self) -> Result<Self, Error> {
        if self.slides.is_empty() {
            return Ok(self);
        }
        Self::from_source(super::Source::Shared(self.save_bytes()?.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deck_commands_preserve_staged_edits_and_report_selection() -> Result<(), Error> {
        let bytes = crate::new_presentation()?;
        let mut session = PresentationEditor::open(&bytes)?;
        session.execute(SlideCommand::SetParagraph {
            slide: 0,
            paragraph: 0,
            text: "Updated title".into(),
        })?;

        assert!(session.execute(SlideCommand::Delete { slide: 0 }).is_err());
        assert_eq!(session.presentation().slides().len(), 1);

        let duplicate = session.execute(SlideCommand::Duplicate { slide: 0 })?;
        assert_eq!(duplicate.slide, 1);
        assert_eq!(session.presentation().slides().len(), 2);
        assert!(
            session
                .presentation()
                .slides()
                .iter()
                .all(|slide| slide.paragraphs[0] == "Updated title")
        );

        let deleted = session.execute(SlideCommand::Delete {
            slide: duplicate.slide,
        })?;
        assert_eq!(deleted.slide, 0);
        assert_eq!(session.presentation().slides().len(), 1);
        assert_eq!(
            session.presentation().slides()[0].paragraphs[0],
            "Updated title"
        );
        Ok(())
    }
}
