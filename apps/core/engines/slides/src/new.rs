use crate::{Error, PresentationEditor};
use export::{Block, Page};

/// A widescreen title slide. Use the export writer's master, layout and theme
/// so a new deck and an exported one have the same package structure.
pub fn new_presentation() -> Result<Vec<u8>, Error> {
    let block = |text: &str, y, size, bold| Block {
        text: text.into(),
        rect: [72., y, 850., y + size * 1.4],
        size,
        bold,
        italic: false,
        color: [0.12, 0.17, 0.24],
        rotation: 0.,
        space_around: [false; 2],
    };
    let page = Page {
        width: 960.,
        height: 540.,
        blocks: vec![
            block("Presentation title", 365., 36., true),
            block("Subtitle", 285., 22., false),
        ],
        images: vec![],
        background: None,
        rules: vec![],
    };
    let bytes = export::pptx(&[page], "Presentation");
    // Never hand an incomplete or non-editable archive to a new window.
    PresentationEditor::open(&bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_deck_has_two_editable_paragraphs() -> Result<(), Error> {
        let bytes = new_presentation()?;
        let mut deck = PresentationEditor::open(&bytes)?;
        assert_eq!(
            deck.presentation().slides()[0].paragraphs,
            ["Presentation title", "Subtitle"]
        );
        deck.set_paragraph(0, 0, "Demo")?;
        deck.set_paragraph(0, 1, "Introduction")?;
        let output = deck.save_bytes()?;
        assert_eq!(
            PresentationEditor::open(&output)?.presentation().slides()[0].paragraphs,
            ["Demo", "Introduction"]
        );
        Ok(())
    }
}
